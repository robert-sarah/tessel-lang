//! Phase 3 GPU codegen: SPIR-V (vulkan), PTX (cuda), MSL (metal).
//!
//! The execution plan is extracted from the .tir (kernel + GPU schedule)
//! then each target emits its artifact:
//!   - vulkan -> binary SPIR-V (.spv)
//!   - cuda   -> PTX text (.ptx)
//!   - metal  -> Metal Shading Language (.metal)
//!
//! Real scope (documented): f32 tensor kernels of <= 3 dimensions,
//! body `out[...] = <f32 arithmetic expr over tensor accesses>`,
//! ±1 stencil (clamp / zero_pad). Beyond that: explicit E-GPU-005 error.

mod metal;
mod ptx;
pub mod spirv;

use tessel_ir::{Boundary, Dim, Expr, Idx, Kernel, Lit as TirLit, Module, Schedule, TileVal};

/// Requested GPU target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Vulkan,
    Cuda,
    Metal,
}

impl Target {
    pub fn from_name(s: &str) -> Option<Target> {
        match s {
            "vulkan" | "spirv" => Some(Target::Vulkan),
            "cuda" | "ptx" => Some(Target::Cuda),
            "metal" => Some(Target::Metal),
            _ => None,
        }
    }
    pub fn ext(self) -> &'static str {
        match self {
            Target::Vulkan => "spv",
            Target::Cuda => "ptx",
            Target::Metal => "metal",
        }
    }
}

/// GPU artifact emitted for a target.
#[derive(Debug)]
pub struct GpuArtifact {
    pub target: Target,
    pub kernel: String,
    pub ext: &'static str,
    pub bytes: Vec<u8>,
}

/// Tensor dimension: runtime var (index in the wheres) or literal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DimRef {
    Var(usize),
    Lit(i64),
}

#[derive(Clone, Debug)]
pub struct TensorInfo {
    pub name: String,
    pub dims: Vec<DimRef>,
}

/// Resolved index of a tensor access: grid axis (+stencil delta)
/// or constant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GIdx {
    Axis(usize, i64),
    Const(i64),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GBinOp {
    Add,
    Sub,
    Mul,
    Div,
}

/// f32 scalar expression translated from the TIR body.
#[derive(Clone, Debug)]
pub enum GExpr {
    FConst(f64),
    Load(usize, Vec<GIdx>),
    Bin(GBinOp, Box<GExpr>, Box<GExpr>),
}

/// Full GPU plan of a kernel.
pub struct GpuPlan {
    pub kernel_name: String,
    pub target: Target,
    pub local: [u32; 3],
    pub shared: bool,
    pub boundary: Boundary,
    /// input tensors (Tensor params, in order)
    pub tensors: Vec<TensorInfo>,
    /// output tensor
    pub out: TensorInfo,
    /// runtime dimension names (where), in order -> params
    pub where_names: Vec<String>,
    /// stores to emit (one per body Out stmt)
    pub stores: Vec<GExpr>,
}

impl GpuPlan {
    /// Number of dimensions of the output tensor.
    pub fn rank(&self) -> usize {
        self.out.dims.len()
    }
}

/// GPU codegen error (E-GPU-xxx codes of the Phase 3 spec).
pub fn gpu_err(code: &str, msg: &str) -> String {
    format!("E-GPU-{}: {}", code, msg)
}

fn dim_ref(d: &Dim, where_names: &[String]) -> Result<DimRef, String> {
    match d {
        Dim::Lit(v) => Ok(DimRef::Lit(*v)),
        Dim::Var(name) => where_names
            .iter()
            .position(|w| w == name)
            .map(DimRef::Var)
            .ok_or_else(|| {
                gpu_err(
                    "003",
                    &format!("dimension `{}` missing from the kernel `where`", name),
                )
            }),
    }
}

fn tensor_info(name: &str, ty: &tessel_ir::TensorTy, where_names: &[String]) -> Result<TensorInfo, String> {
    if ty.elem != tessel_ir::Scalar::F32 {
        return Err(gpu_err(
            "003",
            &format!(
                "tensor `{}`: only f32 is supported by the GPU codegen (element = {})",
                name,
                ty.elem.name()
            ),
        ));
    }
    if ty.dims.is_empty() || ty.dims.len() > 3 {
        return Err(gpu_err(
            "003",
            &format!("tensor `{}`: supported rank 1..=3, found {}", name, ty.dims.len()),
        ));
    }
    let dims = ty
        .dims
        .iter()
        .map(|d| dim_ref(d, where_names))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(TensorInfo { name: name.to_string(), dims })
}

/// Translates a TIR idx (i, 0, i-1, i+1, j*2 ...) -> GIdx.
fn translate_idx(idx: &Idx, loop_axes: &[(String, usize)]) -> Result<GIdx, String> {
    match idx {
        Idx::Lit(v) => Ok(GIdx::Const(*v)),
        Idx::Var(v) => {
            let found = loop_axes.iter().find(|(n, _)| n == v).ok_or_else(|| {
                gpu_err(
                    "005",
                    &format!(
                        "index `{}`: unknown index variable (expected: variables of out[...])",
                        v
                    ),
                )
            })?;
            Ok(GIdx::Axis(found.1, 0))
        }
        Idx::Bin(op, a, b) => {
            // supported forms: Var ± Lit (stencil)
            if !matches!(op, tessel_ir::BinOp::Add | tessel_ir::BinOp::Sub) {
                return Err(gpu_err("005", "index: only +/- is supported in a GPU access"));
            }
            let (var, delta) = match (a.as_ref(), b.as_ref()) {
                (Idx::Var(v), Idx::Lit(k)) => (v, *k),
                (Idx::Lit(k), Idx::Var(v)) => (v, *k),
                _ => {
                    return Err(gpu_err(
                        "005",
                        "index: only the (var ± literal) form is supported on GPU",
                    ))
                }
            };
            let found = loop_axes.iter().find(|(n, _)| n == var).ok_or_else(|| {
                gpu_err("005", &format!("index `{}`: unknown variable", var))
            })?;
            let signed = if matches!(op, tessel_ir::BinOp::Add) { delta } else { -delta };
            Ok(GIdx::Axis(found.1, signed))
        }
    }
}

fn lit_f32(l: &TirLit) -> Result<Option<f64>, String> {
    match l {
        TirLit::Float(v) => Ok(Some(*v)),
        TirLit::Int(v) => Ok(Some(*v as f64)),
        TirLit::Bool(_) => Err(gpu_err("005", "boolean literal in a GPU expression")),
    }
}

/// Translates the TIR body into a GPU execution plan.
pub fn build_plan(module: &Module, target: Target) -> Result<GpuPlan, String> {
    // 1) GPU schedule: first GPU-target schedule of the module
    let sch: &Schedule = module
        .schedules
        .iter()
        .find(|s| Target::from_name(&s.target) == Some(target))
        .ok_or_else(|| {
            gpu_err(
                "001",
                &format!(
                    "no schedule of target `{}` in the module (targets found: {})",
                    match target {
                        Target::Vulkan => "vulkan",
                        Target::Cuda => "cuda",
                        Target::Metal => "metal",
                    },
                    module
                        .schedules
                        .iter()
                        .map(|s| s.target.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            )
        })?;
    let kernel: &Kernel = module
        .kernel(&sch.name)
        .ok_or_else(|| gpu_err("001", &format!("schedule `{}`: unknown kernel", sch.name)))?;

    // 2) tile
    let tile = match &sch.tile {
        TileVal::Lit(v) if !v.is_empty() => v.clone(),
        TileVal::Lit(_) => return Err(gpu_err("001", "empty tile")),
        TileVal::Ref(_) => {
            return Err(gpu_err(
                "001",
                "by-reference tile unresolved in the .tir (resolved on the frontend side)",
            ))
        }
    };
    let tx = tile[0].max(1) as u32;
    let ty = tile.get(1).copied().unwrap_or(1).max(1) as u32;
    let tz = tile.get(2).copied().unwrap_or(1).max(1) as u32;
    let local = [tx, ty, tz];

    // 3) shared memory limit: 48 KiB per block (E-GPU-002)
    //    halo tile: (tx+2) x (ty+2) x f32
    if sch.shared {
        let bytes = (tx as u64 + 2) * (ty as u64 + 2) * 4;
        if bytes > 48 * 1024 {
            return Err(gpu_err(
                "002",
                &format!(
                    "shared memory {} bytes > 48 KiB (tile {}x{})",
                    bytes, tx, ty
                ),
            ));
        }
    }

    let where_names = kernel.where_vars.clone();
    let boundary = sch.boundary.unwrap_or(Boundary::Clamp);

    // 4) tensors: params + ret
    let mut tensors = Vec::new();
    for (name, pty) in &kernel.params {
        tensors.push(tensor_info(name, pty.tensor(), &where_names)?);
    }
    let out = tensor_info("out", &kernel.ret, &where_names)?;

    // 5) body: Out stmts -> stores; out[...] variables = grid axes
    let mut stores = Vec::new();
    for stmt in &kernel.body {
        match stmt {
            tessel_ir::Stmt::Out(idxs, expr) => {
                if idxs.len() != out.dims.len() {
                    return Err(gpu_err(
                        "003",
                        &format!(
                            "out[...]: {} indices for a rank-{} tensor",
                            idxs.len(),
                            out.dims.len()
                        ),
                    ));
                }
                let mut loop_axes = Vec::new();
                for (k, idx) in idxs.iter().enumerate() {
                    match idx {
                        Idx::Var(v) => loop_axes.push((v.clone(), k)),
                        _ => {
                            return Err(gpu_err(
                                "003",
                                "out[...]: the output indices must be variables",
                            ))
                        }
                    }
                }
                let g = translate_expr(expr, &tensors, &loop_axes)?;
                // boundary required for a stencil (E-GPU-001)
                let stencil = expr_has_stencil(&g);
                if stencil && sch.boundary.is_none() {
                    return Err(gpu_err(
                        "001",
                        "stencil detected without `boundary` in the GPU schedule",
                    ));
                }
                stores.push(g);
            }
            _ => {
                return Err(gpu_err(
                    "005",
                    "GPU body: only `out[...] = ...` stmts are supported",
                ))
            }
        }
    }
    if stores.is_empty() {
        return Err(gpu_err("003", "kernel without an out[...] stmt"));
    }

    Ok(GpuPlan {
        kernel_name: kernel.name.clone(),
        target,
        local,
        shared: sch.shared,
        boundary,
        tensors,
        out,
        where_names,
        stores,
    })
}

fn expr_has_stencil(g: &GExpr) -> bool {
    match g {
        GExpr::FConst(_) => false,
        GExpr::Load(_, idxs) => idxs.iter().any(|i| matches!(i, GIdx::Axis(_, d) if *d != 0)),
        GExpr::Bin(_, a, b) => expr_has_stencil(a) || expr_has_stencil(b),
    }
}

fn translate_expr(
    e: &Expr,
    tensors: &[TensorInfo],
    loop_axes: &[(String, usize)],
) -> Result<GExpr, String> {
    match e {
        Expr::Lit(l) => Ok(lit_f32(l)?
            .map(GExpr::FConst)
            .ok_or_else(|| gpu_err("005", "invalid GPU literal"))?),
        Expr::Index(name, idxs) => {
            let ti = tensors
                .iter()
                .position(|t| t.name == *name)
                .ok_or_else(|| gpu_err("003", &format!("access to an unknown tensor `{}`", name)))?;
            if idxs.len() != tensors[ti].dims.len() {
                return Err(gpu_err(
                    "003",
                    &format!(
                        "access `{}`: {} indices for a rank-{} tensor",
                        name,
                        idxs.len(),
                        tensors[ti].dims.len()
                    ),
                ));
            }
            let mut gidxs = Vec::new();
            for idx in idxs {
                gidxs.push(translate_idx(idx, loop_axes)?);
            }
            // stencil ±1 max (shared path); clamp/zero-pad handles the rest
            Ok(GExpr::Load(ti, gidxs))
        }
        Expr::Bin(op, a, b) => {
            let gop = match op {
                tessel_ir::BinOp::Add => GBinOp::Add,
                tessel_ir::BinOp::Sub => GBinOp::Sub,
                tessel_ir::BinOp::Mul => GBinOp::Mul,
                tessel_ir::BinOp::Div => GBinOp::Div,
                other => {
                    return Err(gpu_err(
                        "005",
                        &format!("operator `{}` not supported in a GPU expression", other.sym()),
                    ))
                }
            };
            Ok(GExpr::Bin(
                gop,
                Box::new(translate_expr(a, tensors, loop_axes)?),
                Box::new(translate_expr(b, tensors, loop_axes)?),
            ))
        }
        Expr::Cast(sc, inner) => {
            if *sc != tessel_ir::Scalar::F32 {
                return Err(gpu_err("005", "GPU cast: only (as f32 ...) is supported"));
            }
            // (as f32 4) etc.: integer literal -> f32 constant
            match inner.as_ref() {
                Expr::Lit(l) => Ok(lit_f32(l)?
                    .map(GExpr::FConst)
                    .ok_or_else(|| gpu_err("005", "invalid GPU literal"))?),
                _ => Err(gpu_err("005", "GPU cast: only the (as f32 <literal>) form is supported")),
            }
        }
        other => Err(gpu_err(
            "005",
            &format!(
                "unsupported GPU expression: {:?} (supported GPU kernels: f32 arithmetic over tensor accesses)",
                short_form(other)
            ),
        )),
    }
}

fn short_form(e: &Expr) -> String {
    match e {
        Expr::Lit(l) => format!("{:?}", l),
        Expr::Var(v) => v.clone(),
        Expr::Index(n, _) => format!("{}[...]", n),
        Expr::Bin(op, _, _) => format!("(... {} ...)", op.sym()),
        Expr::Un(op, _) => format!("({} ...)", match op { tessel_ir::UnOp::Neg => "-", tessel_ir::UnOp::Not => "!" }),
        Expr::Sum { .. } => "(sum ...)".to_string(),
        Expr::Call(f, _) => format!("{}(...)", f),
        Expr::Cast(s, _) => format!("(as {} ...)", s.name()),
        Expr::Panic(_) => "(panic ...)".to_string(),
        Expr::Tiles(_, _) => "(tiles ...)".to_string(),
    }
}

/// stencil allowed for the shared-memory path: ±1 on the cached
/// axes (0 and 1), delta 0 on the axes beyond the tile (same channel).
pub(crate) fn check_stencil(gidxs: &[GIdx], cached: usize) -> Result<(), String> {
    for (k, g) in gidxs.iter().enumerate() {
        match (k < cached, g) {
            (true, GIdx::Axis(_, d)) if d.abs() > 1 => {
                return Err(gpu_err(
                    "004",
                    &format!(
                        "stencil ±{} on axis {}: the shared path only supports ±1",
                        d, k
                    ),
                ))
            }
            (false, GIdx::Axis(_, 0)) | (true, _) => {}
            (false, GIdx::Axis(_, d)) => {
                return Err(gpu_err(
                    "004",
                    &format!("delta {} on axis {} beyond the tile unsupported in shared", d, k),
                ))
            }
            (false, GIdx::Const(_)) => {
                return Err(gpu_err(
                    "004",
                    "constant access beyond the tile unsupported in shared (the cache only holds the workgroup channel)",
                ))
            }
        }
    }
    Ok(())
}

/// GPU codegen entry point.
pub fn generate(module: &Module, target: Target) -> Result<GpuArtifact, String> {
    let plan = build_plan(module, target)?;
    let bytes: Vec<u8> = match target {
        Target::Vulkan => spirv::emit_module(&plan)?,
        Target::Cuda => ptx::emit(&plan)?.into_bytes(),
        Target::Metal => metal::emit(&plan)?.into_bytes(),
    };
    Ok(GpuArtifact {
        target,
        kernel: plan.kernel_name.clone(),
        ext: target.ext(),
        bytes,
    })
}
