//! PTX emitter (text, NVIDIA ISA) for the Tessel GPU kernels.
//!
//! Produces a real PTX module: `.version 7.0`, `.target sm_70`,
//! `.visible .entry <kernel>(.param .u64 ...)` with the body
//! (ld.param, mad.lo.s32, ld.global.f32, fma.rn.f32, st.global.f32,
//! bar.sync, ret, cvta.to.shared in shared mode).
//!
//! Division by a power of two: rewritten as an fma chain
//! `(t0*k + fma(t1, k, ...))` with k = 1/2^n — exact transformation
//! (scalings by 2^n are exact in IEEE-754), consistent with the
//! `(as f32 4)` of the blur kernel.

use super::{gpu_err, Boundary, DimRef, GBinOp, GExpr, GIdx, GpuPlan};

const MAX_R: usize = 512;
const MAX_F: usize = 128;
const MAX_RD: usize = 128;
const MAX_P: usize = 64;

struct Ptx<'a> {
    plan: &'a GpuPlan,
    out: String,
    nr: usize,
    nf: usize,
    nrd: usize,
    np: usize,
    axis: Vec<String>,          // regs i,j,c (gid)
    laxis: Vec<String>,         // tid regs (local, shared mode)
    dims: Vec<Option<String>>,  // runtime dims regs (index = where_names)
    ptrs: Vec<String>,          // param pointer regs (tensors + out)
    cache_base: Option<String>,
    indent: String,
}

impl<'a> Ptx<'a> {
    fn new(plan: &'a GpuPlan) -> Ptx<'a> {
        let rank = plan.rank();
        Ptx {
            plan,
            out: String::new(),
            nr: 0,
            nf: 0,
            nrd: 0,
            np: 0,
            axis: vec![String::new(); rank],
            laxis: vec![String::new(); rank.min(2)],
            dims: vec![None; plan.where_names.len()],
            ptrs: vec![String::new(); plan.tensors.len() + 1],
            cache_base: None,
            indent: "    ".to_string(),
        }
    }
    fn line(&mut self, s: &str) {
        self.out.push_str(&self.indent);
        self.out.push_str(s);
        self.out.push('\n');
    }
    fn pline(&mut self, pred: &Option<String>, s: &str) {
        match pred {
            None => self.line(s),
            Some(p) => self.line(&format!("@{} {}", p, s)),
        }
    }
    fn ri(&mut self) -> String {
        if self.nr >= MAX_R {
            panic!("{}", gpu_err("006", "too many .b32 PTX registers"));
        }
        let r = format!("%r{}", self.nr);
        self.nr += 1;
        r
    }
    fn rf(&mut self) -> String {
        if self.nf >= MAX_F {
            panic!("{}", gpu_err("006", "too many .f32 PTX registers"));
        }
        let r = format!("%f{}", self.nf);
        self.nf += 1;
        r
    }
    fn rrd(&mut self) -> String {
        if self.nrd >= MAX_RD {
            panic!("{}", gpu_err("006", "too many .b64 PTX registers"));
        }
        let r = format!("%rd{}", self.nrd);
        self.nrd += 1;
        r
    }
    fn rp(&mut self) -> String {
        if self.np >= MAX_P {
            panic!("{}", gpu_err("006", "too many .pred PTX registers"));
        }
        let r = format!("%p{}", self.np);
        self.np += 1;
        r
    }
    fn f_imm(v: f64) -> String {
        format!("0f{:08X}", (v as f32).to_bits())
    }

    /// value of a dimension (reg .b32, memoized)
    fn dim_reg(&mut self, d: DimRef) -> String {
        match d {
            DimRef::Lit(v) => {
                let r = self.ri();
                self.line(&format!("mov.u32 {}, {};", r, v));
                r
            }
            DimRef::Var(k) => {
                if let Some(r) = &self.dims[k] {
                    return r.clone();
                }
                let r = self.ri();
                let pidx = self.plan.tensors.len() + 1 + k;
                self.line(&format!("ld.param.u32 {}, [{}_param_{}];", r, self.plan.kernel_name, pidx));
                self.dims[k] = Some(r.clone());
                r
            }
        }
    }
    fn axis_reg(&mut self, k: usize) -> String {
        if !self.axis[k].is_empty() {
            return self.axis[k].clone();
        }
        let base = self.ri();
        let nt = self.ri();
        let tid = self.ri();
        let sfx = [".x", ".y", ".z"][k.min(2)];
        self.line(&format!("mov.u32 {}, %ctaid{};", base, sfx));
        self.line(&format!("mov.u32 {}, %ntid{};", nt, sfx));
        self.line(&format!("mov.u32 {}, %tid{};", tid, sfx));
        let r = self.ri();
        self.line(&format!("mad.lo.s32 {}, {}, {}, {};", r, nt, base, tid));
        self.axis[k] = r.clone();
        r
    }
    fn local_reg(&mut self, k: usize) -> String {
        if !self.laxis[k].is_empty() {
            return self.laxis[k].clone();
        }
        let r = self.ri();
        let td = [".x", ".y", ".z"][k.min(2)];
        self.line(&format!("mov.u32 {}, %tid{};", r, td));
        self.laxis[k] = r.clone();
        r
    }
    fn ptr_reg(&mut self, ti: usize) -> String {
        if !self.ptrs[ti].is_empty() {
            return self.ptrs[ti].clone();
        }
        let r = self.rrd();
        self.line(&format!("ld.param.u64 {}, [{}_param_{}];", r, self.plan.kernel_name, ti));
        self.ptrs[ti] = r.clone();
        r
    }
    /// clamp i32 within [0, dim-1]
    fn clamp_idx(&mut self, raw: &str, dim: &str) -> String {
        let lo = self.ri();
        self.line(&format!("max.s32 {}, {}, 0;", lo, raw));
        let dm1 = self.dim_minus_1(dim);
        let r = self.ri();
        self.line(&format!("min.s32 {}, {}, {};", r, lo, dm1));
        r
    }
    fn dim_minus_1(&mut self, dim: &str) -> String {
        let r = self.ri();
        self.line(&format!("add.s32 {}, {}, -1;", r, dim));
        r
    }
    /// row-major linear offset (cascaded mad.lo.s32)
    fn linear_offset(&mut self, idxs: &[String], dims: &[DimRef]) -> String {
        let mut acc = idxs[0].clone();
        for k in 1..dims.len() {
            let dk = self.dim_reg(dims[k]);
            let r = self.ri();
            self.line(&format!("mad.lo.s32 {}, {}, {}, {};", r, acc, dk, idxs[k]));
            acc = r;
        }
        acc
    }
    /// global f32 load of an access (clamp/zero_pad applied)
    fn load_global(&mut self, ti: usize, gidxs: &[GIdx], pred: &Option<String>) -> Result<String, String> {
        let dims = self.plan.tensors[ti].dims.clone();
        let mut raws = Vec::new();
        let mut valid_pred: Option<String> = None;
        for (k, g) in gidxs.iter().enumerate() {
            let raw = self.raw_idx(*g)?;
            if self.plan.boundary == Boundary::ZeroPad {
                let dv = self.dim_reg(dims[k]);
                let ge = self.rp();
                self.pline(pred, &format!("setp.ge.s32 {}, {}, 0;", ge, raw));
                let lt = self.rp();
                self.pline(pred, &format!("setp.lt.s32 {}, {}, {};", lt, raw, dv));
                let p = self.rp();
                self.pline(pred, &format!("and.b32 {}, {}, {};", p, ge, lt));
                valid_pred = Some(match valid_pred {
                    None => p,
                    Some(prev) => {
                        let p2 = self.rp();
                        self.pline(pred, &format!("and.b32 {}, {}, {};", p2, prev, p));
                        p2
                    }
                });
            }
            raws.push(raw);
        }
        let mut clamped = Vec::new();
        for (k, r) in raws.iter().enumerate() {
            let dv = self.dim_reg(dims[k]);
            clamped.push(self.clamp_idx(r, &dv));
        }
        let off = self.linear_offset(&clamped, &dims);
        let b32 = self.ri();
        self.pline(pred, &format!("shl.b32 {}, {}, 2;", b32, off));
        let b64 = self.rrd();
        self.pline(pred, &format!("cvt.u64.u32 {}, {};", b64, b32));
        let addr = self.rrd();
        let ptr = self.ptr_reg(ti);
        self.pline(pred, &format!("add.s64 {}, {}, {};", addr, ptr, b64));
        let f = self.rf();
        self.pline(pred, &format!("ld.global.f32 {}, [{}];", f, addr));
        if let Some(p) = valid_pred {
            let f2 = self.rf();
            self.pline(
                pred,
                &format!("selp.f32 {}, {}, 0f00000000, {};", f2, f, p),
            );
            return Ok(f2);
        }
        Ok(f)
    }
    fn raw_idx(&mut self, g: GIdx) -> Result<String, String> {
        match g {
            GIdx::Const(v) => {
                let r = self.ri();
                self.line(&format!("mov.u32 {}, {};", r, v));
                Ok(r)
            }
            GIdx::Axis(k, 0) => Ok(self.axis_reg(k)),
            GIdx::Axis(k, d) => {
                let av = self.axis_reg(k);
                let r = self.ri();
                self.line(&format!("add.s32 {}, {}, {};", r, av, d));
                Ok(r)
            }
        }
    }

    // ---- shared path ----

    fn cache_stride(&self) -> i64 {
        if self.plan.rank() >= 2 {
            self.plan.local[1] as i64 + 2
        } else {
            1
        }
    }
    fn cache_idx(&mut self, gidxs: &[GIdx], pred: &Option<String>) -> Result<String, String> {
        let cached = self.plan.rank().min(2);
        super::check_stencil(gidxs, cached)?;
        let stride = self.cache_stride();
        let mut row: Option<String> = None;
        for k in 0..cached {
            let d = match gidxs[k] {
                GIdx::Axis(_, d) => d,
                GIdx::Const(_) => {
                    return Err(gpu_err("004", "constant access within the shared tile unsupported"))
                }
            };
            let li = self.local_reg(k);
            let cell = self.ri();
            self.pline(pred, &format!("add.s32 {}, {}, {};", cell, li, 1 + d));
            row = Some(match row {
                None => {
                    if stride == 1 {
                        cell
                    } else {
                        let r = self.ri();
                        self.pline(pred, &format!("mul.lo.s32 {}, {}, {};", r, cell, stride));
                        r
                    }
                }
                Some(prev) => {
                    let r = self.ri();
                    self.pline(pred, &format!("add.s32 {}, {}, {};", r, prev, cell));
                    r
                }
            });
        }
        Ok(row.expect("at least one cached axis"))
    }
    fn cache_store(&mut self, idx: &str, val: &str, pred: &Option<String>) {
        let b32 = self.ri();
        self.pline(pred, &format!("shl.b32 {}, {}, 2;", b32, idx));
        let b64 = self.rrd();
        self.pline(pred, &format!("cvt.u64.u32 {}, {};", b64, b32));
        let addr = self.rrd();
        let base = self.cache_base.clone().expect("cache base");
        self.pline(pred, &format!("add.s64 {}, {}, {};", addr, base, b64));
        self.pline(pred, &format!("st.shared.f32 [{}], {};", addr, val));
    }
    fn cache_load(&mut self, ti: usize, gidxs: &[GIdx]) -> Result<String, String> {
        let _ = ti;
        let idx = self.cache_idx(gidxs, &None)?;
        let b32 = self.ri();
        self.line(&format!("shl.b32 {}, {}, 2;", b32, idx));
        let b64 = self.rrd();
        self.line(&format!("cvt.u64.u32 {}, {};", b64, b32));
        let addr = self.rrd();
        let base = self.cache_base.clone().expect("cache base");
        self.line(&format!("add.s64 {}, {}, {};", addr, base, b64));
        let f = self.rf();
        self.line(&format!("ld.shared.f32 {}, [{}];", f, addr));
        Ok(f)
    }
    /// cache fill (own cells + predicated halos) then bar.sync
    fn fill_cache(&mut self) -> Result<(), String> {
        let stores = self.plan.stores.clone();
        let cached = self.plan.rank().min(2);
        let tx = self.plan.local[0] as i64;
        let ty = self.plan.local[1] as i64;

        // own cells (deduplicated)
        let mut done: Vec<(usize, Vec<GIdx>)> = Vec::new();
        for s in &stores {
            for (ti, gidxs) in collect_loads(s) {
                let mut own = gidxs.clone();
                for k in 0..own.len().min(cached) {
                    own[k] = GIdx::Axis(k, 0);
                }
                if done.contains(&(ti, own.clone())) {
                    continue;
                }
                done.push((ti, own.clone()));
                let v = self.load_global(ti, &own, &None)?;
                let idx = self.cache_idx(&own, &None)?;
                self.cache_store(&idx, &v, &None);
            }
        }
        // predicated halos
        for k in 0..cached {
            let hi = if k == 0 { tx } else { ty } - 1;
            for (edge, delta) in [(0i64, -1i64), (hi, 1i64)] {
                let li = self.local_reg(k);
                let p = self.rp();
                self.line(&format!("setp.eq.s32 {}, {}, {};", p, li, edge));
                let pred = Some(p);
                let mut done: Vec<(usize, Vec<GIdx>)> = Vec::new();
                for s in &stores {
                    for (ti, gidxs) in collect_loads(s) {
                        let mut halo = gidxs.clone();
                        for kk in 0..halo.len().min(cached) {
                            halo[kk] = GIdx::Axis(kk, if kk == k { delta } else { 0 });
                        }
                        if done.contains(&(ti, halo.clone())) {
                            continue;
                        }
                        done.push((ti, halo.clone()));
                        let v = self.load_global(ti, &halo, &pred)?;
                        let idx = self.cache_idx(&halo, &pred)?;
                        self.cache_store(&idx, &v, &pred);
                    }
                }
            }
        }
        self.line("bar.sync 0;");
        Ok(())
    }

    // ---- expression evaluation ----

    fn eval(&mut self, g: &GExpr) -> Result<String, String> {
        match g {
            GExpr::FConst(v) => {
                let f = self.rf();
                self.line(&format!("mov.f32 {}, {};", f, Self::f_imm(*v)));
                Ok(f)
            }
            GExpr::Load(ti, idxs) => {
                if self.plan.shared {
                    self.cache_load(*ti, idxs)
                } else {
                    self.load_global(*ti, idxs, &None)
                }
            }
            GExpr::Bin(op, a, b) => {
                let va = self.eval(a)?;
                let vb = self.eval(b)?;
                let f = self.rf();
                let ins = match op {
                    GBinOp::Add => "add.f32",
                    GBinOp::Sub => "sub.f32",
                    GBinOp::Mul => "mul.f32",
                    GBinOp::Div => "div.rn.f32",
                };
                self.line(&format!("{} {}, {}, {};", ins, f, va, vb));
                Ok(f)
            }
        }
    }
    /// tries the fma rewrite of `sum / 2^n` (exact); returns None otherwise
    fn fma_chain(&mut self, g: &GExpr) -> Result<Option<String>, String> {
        if let GExpr::Bin(GBinOp::Div, s, box_div) = g {
            if let GExpr::FConst(c) = box_div.as_ref() {
                let k = (*c as f32).recip(); // 1/c
                let cf = *c as f32;
                if cf > 0.0 && (cf.log2() - cf.log2().round()).abs() < 1e-9 {
                    // c is a power of two; k = 1/c is exact
                    let mut terms = Vec::new();
                    if flatten_add(s, &mut terms) && terms.len() >= 2 {
                        let acc0 = self.eval(&terms[0])?;
                        let acc = self.rf();
                        self.line(&format!("mul.f32 {}, {}, {};", acc, acc0, Self::f_imm(k as f64)));
                        let mut cur = acc;
                        for t in &terms[1..] {
                            let tv = self.eval(t)?;
                            let nx = self.rf();
                            self.line(&format!("fma.rn.f32 {}, {}, {}, {};", nx, tv, Self::f_imm(k as f64), cur));
                            cur = nx;
                        }
                        return Ok(Some(cur));
                    }
                }
            }
        }
        Ok(None)
    }
    fn out_store(&mut self, val: &str) -> Result<(), String> {
        let dims = self.plan.out.dims.clone();
        let mut idxs = Vec::new();
        for k in 0..dims.len() {
            idxs.push(self.axis_reg(k));
        }
        let off = self.linear_offset(&idxs, &dims);
        let b32 = self.ri();
        self.line(&format!("shl.b32 {}, {}, 2;", b32, off));
        let b64 = self.rrd();
        self.line(&format!("cvt.u64.u32 {}, {};", b64, b32));
        let addr = self.rrd();
        let out_ptr_idx = self.plan.tensors.len();
        let ptr = self.ptr_reg(out_ptr_idx);
        self.line(&format!("add.s64 {}, {}, {};", addr, ptr, b64));
        self.line(&format!("st.global.f32 [{}], {};", addr, val));
        Ok(())
    }
}

/// flattens an Add chain (no Sub) into terms; false if the expression
/// contains anything but Add/FConst/Load as leaves
fn flatten_add(g: &GExpr, terms: &mut Vec<GExpr>) -> bool {
    match g {
        GExpr::Bin(GBinOp::Add, a, b) => flatten_add(a, terms) && flatten_add(b, terms),
        GExpr::Bin(..) => false,
        other => {
            terms.push(other.clone());
            true
        }
    }
}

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
    let mut p = Ptx::new(plan);
    let k = &plan.kernel_name;
    p.out.push_str(&format!(
        "//\n// Generated by tesselc-backend (Phase 3 GPU) — kernel {}\n// schedule: tile ({}, {}), shared={}, boundary={}\n//\n",
        k,
        plan.local[0],
        plan.local[1],
        plan.shared,
        match plan.boundary {
            Boundary::Clamp => "clamp",
            Boundary::ZeroPad => "zero_pad",
        }
    ));
    p.out.push_str(".version 7.0\n");
    p.out.push_str(".target sm_70\n");
    p.out.push_str(".address_size 64\n\n");

    // signature: n_tensors pointers + output + runtime dims
    let mut params: Vec<String> = Vec::new();
    for i in 0..plan.tensors.len() + 1 {
        params.push(format!(".param .u64 {}_param_{}", k, i));
    }
    for i in 0..plan.where_names.len() {
        params.push(format!(".param .u32 {}_param_{}", k, plan.tensors.len() + 1 + i));
    }
    p.out.push_str(&format!(".visible .entry {}(\n", k));
    for (i, pr) in params.iter().enumerate() {
        p.out.push_str(&format!("    {}", pr));
        if i + 1 < params.len() {
            p.out.push(',');
        }
        p.out.push('\n');
    }
    p.out.push_str(")\n{\n");

    // declarations
    p.out.push_str(&format!("    .reg .b32 %r<{}>;\n", MAX_R));
    p.out.push_str(&format!("    .reg .f32 %f<{}>;\n", MAX_F));
    p.out.push_str(&format!("    .reg .b64 %rd<{}>;\n", MAX_RD));
    p.out.push_str(&format!("    .reg .pred %p<{}>;\n", MAX_P));

    // shared memory
    if plan.shared {
        let cached = plan.rank().min(2);
        let n = if cached >= 2 {
            (plan.local[0] as i64 + 2) * (plan.local[1] as i64 + 2)
        } else {
            plan.local[0] as i64 + 2
        };
        if n * 4 > 48 * 1024 {
            return Err(gpu_err(
                "002",
                &format!(
                    "shared memory {} bytes > 48 KiB (tile {}x{})",
                    n * 4,
                    plan.local[0],
                    plan.local[1]
                ),
            ));
        }
        p.out.push_str(&format!(
            "    .shared .align 4 .b8 cache[{}];\n",
            n * 4
        ));
        let base = p.rrd();
        p.line(&format!("mov.u64 {}, cache;", base));
        let cv = p.rrd();
        p.line(&format!("cvta.to.shared.u64 {}, {};", cv, base));
        p.cache_base = Some(cv);
        p.fill_cache()?;
    }

    // grid guard
    {
        let mut cond: Option<String> = None;
        for kk in 0..plan.rank() {
            let av = p.axis_reg(kk);
            let dv = p.dim_reg(plan.out.dims[kk]);
            let pr = p.rp();
            p.line(&format!("setp.lt.s32 {}, {}, {};", pr, av, dv));
            cond = Some(match cond {
                None => pr,
                Some(prev) => {
                    let p2 = p.rp();
                    p.line(&format!("and.b32 {}, {}, {};", p2, prev, pr));
                    p2
                }
            });
        }
        p.line(&format!("@!{} bra EXIT;", cond.expect("rank >= 1")));
    }

    // body + stores
    for s in &plan.stores {
        let v = match p.fma_chain(s)? {
            Some(v) => v,
            None => p.eval(s)?,
        };
        p.out_store(&v)?;
    }
    p.out.push_str("EXIT:\n    ret;\n}\n");
    Ok(p.out)
}
