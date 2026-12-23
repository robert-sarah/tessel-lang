//! Metal Shading Language emitter (.metal source) for the Tessel GPU kernels.
//!
//! Produces a real MSL compute kernel: `kernel void <name>(device const
//! float* img [[buffer(0)]], device float* out [[buffer(1)]], constant int&
//! H ..., uint3 gid [[thread_position_in_grid]])`, with the same stencil as
//! the TIR kernel; in `shared` mode, a `threadgroup` array + a
//! `threadgroup_barrier(mem_flags::mem_threadgroup)`.

use super::{Boundary, GBinOp, GExpr, GIdx, GpuPlan};

struct Msl<'a> {
    plan: &'a GpuPlan,
    out: String,
}

impl<'a> Msl<'a> {
    /// clamp i32
    fn clamp_expr(dim_hi: &str, raw: &str) -> String {
        format!("tclamp({}, {})", raw, dim_hi)
    }
    /// raw index of a GIdx (MSL int expression)
    fn raw_expr(&self, g: GIdx, axes: &[&str]) -> String {
        match g {
            GIdx::Const(v) => v.to_string(),
            GIdx::Axis(k, 0) => axes[k].to_string(),
            GIdx::Axis(k, d) => format!("({} {} {})", axes[k], if d < 0 { '-' } else { '+' }, d.abs()),
        }
    }
    /// global load (clamp / zero_pad)
    fn load(&self, tensor: &str, dims: &[super::DimRef], gidxs: &[GIdx], axes: &[&str], dim_names: &[String]) -> String {
        let mut clamped = Vec::new();
        let mut valids = Vec::new();
        for (k, g) in gidxs.iter().enumerate() {
            let raw = self.raw_expr(*g, axes);
            let hi = match dims[k] {
                super::DimRef::Lit(v) => format!("{}", v - 1),
                super::DimRef::Var(_) => format!("{} - 1", dim_names[k]),
            };
            let dim_expr = match dims[k] {
                super::DimRef::Lit(v) => v.to_string(),
                super::DimRef::Var(_) => dim_names[k].to_string(),
            };
            if self.plan.boundary == Boundary::ZeroPad {
                valids.push(format!("({} >= 0 && {} < {})", raw, raw, dim_expr));
            }
            clamped.push(Self::clamp_expr(&hi, &raw));
        }
        // offset row-major
        let mut off = clamped[0].clone();
        for k in 1..dims.len() {
            let dk = match dims[k] {
                super::DimRef::Lit(v) => v.to_string(),
                super::DimRef::Var(_) => dim_names[k].to_string(),
            };
            off = format!("(({}) * {} + ({}))", off, dk, clamped[k]);
        }
        let load = format!("{}[{}]", tensor, off);
        if self.plan.boundary == Boundary::ZeroPad {
            let mut cond = valids.join(" && ");
            if cond.is_empty() {
                cond = "true".to_string();
            }
            return format!("({} ? {} : 0.0f)", cond, load);
        }
        load
    }
    /// evaluates a GExpr -> MSL expression
    fn eval(&self, g: &GExpr, tensors: &[&str], axes: &[&str], dim_names: &[String]) -> String {
        match g {
            GExpr::FConst(v) => format!("{:?}f", *v as f32),
            GExpr::Load(ti, idxs) => {
                if self.plan.shared {
                    // cache read: (li+1+delta) per cached axis
                    let cached = self.plan.rank().min(2);
                    let stride = if self.plan.rank() >= 2 {
                        self.plan.local[1] as i64 + 2
                    } else {
                        1
                    };
                    let mut off = String::new();
                    for k in 0..cached {
                        let d = match idxs[k] {
                            GIdx::Axis(_, d) => d,
                            GIdx::Const(_) => unreachable!("rejected by check_stencil"),
                        };
                        let cell = format!("(l{} + {})", k, 1 + d);
                        if stride == 1 {
                            off = cell;
                        } else {
                            off = if off.is_empty() {
                                format!("({} * {})", cell, stride)
                            } else {
                                format!("({} + ({}))", off, cell)
                            };
                        }
                    }
                    format!("cache[{}]", off)
                } else {
                    self.load(&tensors[*ti], &self.plan.tensors[*ti].dims.clone(), idxs, axes, dim_names)
                }
            }
            GExpr::Bin(op, a, b) => {
                let va = self.eval(a, tensors, axes, dim_names);
                let vb = self.eval(b, tensors, axes, dim_names);
                let o = match op {
                    GBinOp::Add => "+",
                    GBinOp::Sub => "-",
                    GBinOp::Mul => "*",
                    GBinOp::Div => "/",
                };
                format!("({} {} {})", va, o, vb)
            }
        }
    }
}

/// collects the unique tensor accesses (own cells)
fn collect_loads(g: &GExpr) -> Vec<(usize, Vec<GIdx>)> {
    match g {
        GExpr::FConst(_) => vec![],
        GExpr::Load(ti, idxs) => vec![(*ti, idxs.clone())],
        GExpr::Bin(_, a, b) => {
            let mut v = collect_loads(a);
            v.extend(collect_loads(b));
            v
        }
    }
}

pub fn emit(plan: &GpuPlan) -> Result<String, String> {
    let m = Msl { plan, out: String::new() };
    let mut o = String::new();
    o.push_str(&format!(
        "//\n// Generated by tesselc-backend (Phase 3 GPU) — kernel {}\n// schedule: tile ({}, {}), shared={}, boundary={}\n//\n",
        plan.kernel_name,
        plan.local[0],
        plan.local[1],
        plan.shared,
        match plan.boundary {
            Boundary::Clamp => "clamp",
            Boundary::ZeroPad => "zero_pad",
        }
    ));
    o.push_str("#include <metal_stdlib>\nusing namespace metal;\n\n");
    o.push_str("static inline int tclamp(int x, int hi) {\n    return x < 0 ? 0 : (x > hi ? hi : x);\n}\n\n");

    // signature: tensor buffers + out + runtime dims
    let mut params = String::new();
    let mut idx = 0u32;
    for t in &plan.tensors {
        params.push_str(&format!("    device const float* {} [[buffer({})]],\n", t.name, idx));
        idx += 1;
    }
    params.push_str(&format!("    device float* out [[buffer({})]],\n", idx));
    idx += 1;
    for w in &plan.where_names {
        params.push_str(&format!("    constant int& {} [[buffer({})]],\n", w, idx));
        idx += 1;
    }
    let rank = plan.rank();
    if plan.shared {
        o.push_str(&format!(
            "kernel void {}(\n{}    uint3 gid [[thread_position_in_grid]],\n    uint3 lid [[thread_position_in_threadgroup]]) {{\n",
            plan.kernel_name, params
        ));
    } else {
        o.push_str(&format!(
            "kernel void {}(\n{}    uint3 gid [[thread_position_in_grid]]) {{\n",
            plan.kernel_name, params
        ));
    }

    // axis variables
    let axes: Vec<String> = (0..rank).map(|k| format!("i{}", k)).collect();
    let axes_ref: Vec<&str> = axes.iter().map(|s| s.as_str()).collect();
    let axis_decls: Vec<String> = (0..rank).map(|k| format!("int i{} = (int)gid.{};", k, ['x', 'y', 'z'][k.min(2)])).collect();
    o.push_str(&format!("    {}\n", axis_decls.join(" ")));

    // runtime / literal dims
    let mut where_idx = 0usize;
    let mut dim_ref_names: Vec<String> = Vec::new();
    for d in &plan.out.dims {
        match d {
            super::DimRef::Lit(v) => dim_ref_names.push(v.to_string()),
            super::DimRef::Var(_) => {
                dim_ref_names.push(plan.where_names[where_idx].clone());
                where_idx += 1;
            }
        }
    }

    if plan.shared {
        let cached = rank.min(2);
        let n = if cached >= 2 {
            (plan.local[0] as i64 + 2) * (plan.local[1] as i64 + 2)
        } else {
            plan.local[0] as i64 + 2
        };
        if n * 4 > 48 * 1024 {
            return Err(super::gpu_err(
                "002",
                &format!("shared memory {} bytes > 48 KiB (tile {}x{})", n * 4, plan.local[0], plan.local[1]),
            ));
        }
        o.push_str(&format!("    threadgroup float cache[{}];\n", n));
        let laxes: Vec<String> = (0..cached).map(|k| format!("int l{} = (int)lid.{};", k, ['x', 'y', 'z'][k.min(2)])).collect();
        o.push_str(&format!("    {}\n", laxes.join(" ")));
        // own cells
        let tensors: Vec<String> = plan.tensors.iter().map(|t| t.name.clone()).collect();
        let tensors_ref: Vec<&str> = tensors.iter().map(|s| s.as_str()).collect();
        let mut done: Vec<(usize, Vec<GIdx>)> = Vec::new();
        for s in &plan.stores {
            for (ti, gidxs) in collect_loads(s) {
                let mut own = gidxs.clone();
                for k in 0..own.len().min(cached) {
                    own[k] = GIdx::Axis(k, 0);
                }
                if done.contains(&(ti, own.clone())) {
                    continue;
                }
                done.push((ti, own.clone()));
                let v = m.load(&tensors_ref[ti], &plan.tensors[ti].dims, &own, &axes_ref, &dim_ref_names);
                let cell = cache_index_msl(&own, cached, plan.local[1] as i64 + 2);
                o.push_str(&format!("    cache[{}] = {};\n", cell, v));
            }
        }
        // halos
        for k in 0..cached {
            let hi = if k == 0 { plan.local[0] as i64 } else { plan.local[1] as i64 } - 1;
            for (edge, delta) in [(0i64, -1i64), (hi, 1i64)] {
                o.push_str(&format!("    if (l{} == {}) {{\n", k, edge));
                let mut done: Vec<(usize, Vec<GIdx>)> = Vec::new();
                for s in &plan.stores {
                    for (ti, gidxs) in collect_loads(s) {
                        let mut halo = gidxs.clone();
                        for kk in 0..halo.len().min(cached) {
                            halo[kk] = GIdx::Axis(kk, if kk == k { delta } else { 0 });
                        }
                        if done.contains(&(ti, halo.clone())) {
                            continue;
                        }
                        done.push((ti, halo.clone()));
                        let v = m.load(&tensors_ref[ti], &plan.tensors[ti].dims, &halo, &axes_ref, &dim_ref_names);
                        let cell = cache_index_msl(&halo, cached, plan.local[1] as i64 + 2);
                        o.push_str(&format!("        cache[{}] = {};\n", cell, v));
                    }
                }
                o.push_str("    }\n");
            }
        }
        o.push_str("    threadgroup_barrier(mem_flags::mem_threadgroup);\n");
    }

    // stencil validation of the cache reads (shared path)
    if plan.shared {
        let cached = rank.min(2);
        for s in &plan.stores {
            for (_ti, gidxs) in collect_loads(s) {
                super::check_stencil(&gidxs, cached)?;
            }
        }
    }

    // grid guard
    let conds: Vec<String> = (0..rank)
        .map(|k| {
            let dim = &dim_ref_names[k];
            format!("i{} >= {}", k, dim)
        })
        .collect();
    o.push_str(&format!("    if ({}) return;\n", conds.join(" || ")));

    // stores
    let tensors: Vec<String> = plan.tensors.iter().map(|t| t.name.clone()).collect();
    let tensors_ref: Vec<&str> = tensors.iter().map(|s| s.as_str()).collect();
    for s in &plan.stores {
        let v = m.eval(s, &tensors_ref, &axes_ref, &dim_ref_names);
        // output offset
        let mut off = format!("i0");
        for k in 1..rank {
            let dk = &dim_ref_names[k];
            off = format!("(({}) * {} + i{})", off, dk, k);
        }
        o.push_str(&format!("    out[{}] = {};\n", off, v));
    }
    o.push_str("}\n");
    Ok(o)
}

fn cache_index_msl(gidxs: &[GIdx], cached: usize, stride: i64) -> String {
    let mut off = String::new();
    for k in 0..cached {
        let d = match gidxs[k] {
            GIdx::Axis(_, d) => d,
            GIdx::Const(_) => unreachable!(),
        };
        let cell = format!("(l{} + {})", k, 1 + d);
        if stride == 1 {
            off = cell;
        } else if off.is_empty() {
            off = format!("({} * {})", cell, stride);
        } else {
            off = format!("({} + ({}))", off, cell);
        }
    }
    off
}
