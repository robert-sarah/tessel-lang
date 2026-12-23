//! Binary SPIR-V emitter (Vulkan compute shader) for the Tessel GPU kernels.
//!
//! Produces a real SPIR-V 1.0 module: header (magic 0x07230203), OpCapability
//! Shader, OpMemoryModel Logical GLSL450, OpEntryPoint GLCompute, OpExecutionMode
//! LocalSize (schedule tile), decorations (Block, ArrayStride, Offset,
//! BuiltIn GlobalInvocationId, DescriptorSet, Binding), types (OpTypeInt 32,
//! OpTypeFloat 32, OpTypeVector, OpTypeStruct, OpTypePointer StorageBuffer /
//! PushConstant / Workgroup / Input, OpTypeArray, OpTypeRuntimeArray,
//! OpTypeFunction), variables (OpVariable) and the kernel function
//! (OpFunction/OpLabel/OpReturn/OpFunctionEnd) with loads (OpLoad),
//! arithmetic (OpIAdd/OpIMul/OpFAdd/OpFMul/OpFDiv/OpSDiv), selection
//! (OpSelect), access chains (OpAccessChain), stores (OpStore) and, if the
//! schedule carries `shared`, a Workgroup array + OpControlBarrier.
//!
//! A structural validator (`validate_module`) parses the emitted binary:
//! magic/version/bound, word counts of each instruction, block structure
//! (labels, branches, function end), id definition/use.

use std::collections::HashMap;

use super::{gpu_err, Boundary, DimRef, GBinOp, GExpr, GIdx, GpuPlan};

// ---- SPIR-V binary constants (checked against Khronos spirv.h, unified1) ----

const MAGIC: u32 = 0x0723_0203;
const VERSION_1_0: u32 = 0x0001_0000;
const GENERATOR: u32 = 0x0008_0000; // fixed generator id (Tessel module)

const OP_SOURCE: u16 = 3;
const OP_NAME: u16 = 5;
const OP_MEMORY_MODEL: u16 = 14;
const OP_ENTRY_POINT: u16 = 15;
const OP_EXECUTION_MODE: u16 = 16;
const OP_CAPABILITY: u16 = 17;
const OP_TYPE_VOID: u16 = 19;
const OP_TYPE_BOOL: u16 = 20;
const OP_TYPE_INT: u16 = 21;
const OP_TYPE_FLOAT: u16 = 22;
const OP_TYPE_VECTOR: u16 = 23;
const OP_TYPE_ARRAY: u16 = 28;
const OP_TYPE_RUNTIME_ARRAY: u16 = 29;
const OP_TYPE_STRUCT: u16 = 30;
const OP_TYPE_POINTER: u16 = 32;
const OP_TYPE_FUNCTION: u16 = 33;
const OP_CONSTANT: u16 = 43;
const OP_CONSTANT_TRUE: u16 = 41;
const OP_FUNCTION: u16 = 54;
const OP_FUNCTION_END: u16 = 56;
const OP_VARIABLE: u16 = 59;
const OP_LOAD: u16 = 61;
const OP_STORE: u16 = 62;
const OP_ACCESS_CHAIN: u16 = 65;
const OP_DECORATE: u16 = 71;
const OP_MEMBER_DECORATE: u16 = 72;
const OP_BITCAST: u16 = 124;
const OP_SNEGATE: u16 = 126;
const OP_FNEGATE: u16 = 127;
const OP_IADD: u16 = 128;
const OP_FADD: u16 = 129;
const OP_ISUB: u16 = 130;
const OP_FSUB: u16 = 131;
const OP_IMUL: u16 = 132;
const OP_FMUL: u16 = 133;
const OP_SDIV: u16 = 135;
const OP_FDIV: u16 = 136;
const OP_SREM: u16 = 138;
const OP_LOGICAL_OR: u16 = 166;
const OP_LOGICAL_AND: u16 = 167;
const OP_LOGICAL_NOT: u16 = 168;
const OP_SELECT: u16 = 169;
const OP_I_EQUAL: u16 = 170;
const OP_S_GREATER_THAN: u16 = 173;
const OP_S_GREATER_THAN_EQUAL: u16 = 175;
const OP_S_LESS_THAN: u16 = 177;
const OP_S_LESS_THAN_EQUAL: u16 = 179;
const OP_COMPOSITE_CONSTRUCT: u16 = 80;
const OP_COMPOSITE_EXTRACT: u16 = 81;
const OP_CONTROL_BARRIER: u16 = 224;
const OP_LABEL: u16 = 248;
const OP_BRANCH: u16 = 249;
const OP_BRANCH_CONDITIONAL: u16 = 250;
const OP_SELECTION_MERGE: u16 = 247;
const OP_RETURN: u16 = 253;

const CAP_SHADER: u32 = 1;
const ADDR_LOGICAL: u32 = 0;
const MEM_GLSL450: u32 = 1;
const EXEC_GL_COMPUTE: u32 = 5;
const MODE_LOCAL_SIZE: u32 = 17;
const SC_INPUT: u32 = 1;
const SC_WORKGROUP: u32 = 4;
const SC_PUSH_CONSTANT: u32 = 9;
const SC_STORAGE_BUFFER: u32 = 12;
const DEC_BLOCK: u32 = 2;
const DEC_ARRAY_STRIDE: u32 = 6;
const DEC_BUILTIN: u32 = 11;
const DEC_BINDING: u32 = 33;
const DEC_DESCRIPTOR_SET: u32 = 34;
const DEC_OFFSET: u32 = 35;
const BUILTIN_GLOBAL_INVOCATION_ID: u32 = 28;
const BUILTIN_LOCAL_INVOCATION_ID: u32 = 27;
const SRC_GLSL: u32 = 2;
const SCOPE_WORKGROUP: u32 = 2;
const SEM_ACQ_REL_WG: u32 = 0x0000_0108; // AcquireRelease | WorkgroupMemory

/// Emits an instruction (word count + opcode first).
fn emit(buf: &mut Vec<u32>, op: u16, operands: &[u32]) {
    buf.push(((operands.len() as u32 + 1) << 16) | op as u32);
    buf.extend_from_slice(operands);
}

fn str_words(s: &str) -> Vec<u32> {
    let mut b = s.as_bytes().to_vec();
    b.push(0);
    while b.len() % 4 != 0 {
        b.push(0);
    }
    b.chunks(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

// ---- module builder ----

struct Mod {
    /// sections in the logical SPIR-V layout order
    head: Vec<u32>,    // capabilities, memory model, entry point, exec modes, debug
    deco: Vec<u32>,    // annotations
    tyconst: Vec<u32>, // types + constants (creation order = dependency order)
    vars: Vec<u32>,    // variables module-scope
    bound: u32,
    types: HashMap<String, u32>,
    ci32: HashMap<i64, u32>,
    cf32: HashMap<u32, u32>,
    ctrue: Option<u32>,
}

impl Mod {
    fn new() -> Mod {
        Mod {
            head: vec![],
            deco: vec![],
            tyconst: vec![],
            vars: vec![],
            bound: 0,
            types: HashMap::new(),
            ci32: HashMap::new(),
            cf32: HashMap::new(),
            ctrue: None,
        }
    }
    fn nid(&mut self) -> u32 {
        self.bound += 1;
        self.bound
    }

    // ---- types (memoized) ----
    fn t_void(&mut self) -> u32 {
        self.types.get("void").copied().unwrap_or_else(|| {
            let id = self.nid();
            emit(&mut self.tyconst, OP_TYPE_VOID, &[id]);
            self.types.insert("void".into(), id);
            id
        })
    }
    fn t_bool(&mut self) -> u32 {
        self.types.get("bool").copied().unwrap_or_else(|| {
            let id = self.nid();
            emit(&mut self.tyconst, OP_TYPE_BOOL, &[id]);
            self.types.insert("bool".into(), id);
            id
        })
    }
    fn t_int(&mut self, key: &str, signed: u32) -> u32 {
        if let Some(id) = self.types.get(key) {
            return *id;
        }
        let id = self.nid();
        emit(&mut self.tyconst, OP_TYPE_INT, &[id, 32, signed]);
        self.types.insert(key.to_string(), id);
        id
    }
    fn t_i32(&mut self) -> u32 {
        self.t_int("i32", 1)
    }
    fn t_u32(&mut self) -> u32 {
        self.t_int("u32", 0)
    }
    fn t_f32(&mut self) -> u32 {
        if let Some(id) = self.types.get("f32") {
            return *id;
        }
        let id = self.nid();
        emit(&mut self.tyconst, OP_TYPE_FLOAT, &[id, 32]);
        self.types.insert("f32".into(), id);
        id
    }
    fn t_vec3u32(&mut self) -> u32 {
        if let Some(id) = self.types.get("v3u32") {
            return *id;
        }
        let u = self.t_u32();
        let id = self.nid();
        emit(&mut self.tyconst, OP_TYPE_VECTOR, &[id, u, 3]);
        self.types.insert("v3u32".into(), id);
        id
    }
    fn t_rta_f32(&mut self) -> u32 {
        if let Some(id) = self.types.get("rta") {
            return *id;
        }
        let f = self.t_f32();
        let id = self.nid();
        emit(&mut self.tyconst, OP_TYPE_RUNTIME_ARRAY, &[id, f]);
        emit(&mut self.deco, OP_DECORATE, &[id, DEC_ARRAY_STRIDE, 4]);
        self.types.insert("rta".into(), id);
        id
    }
    fn t_arr_f32(&mut self, n: i64) -> u32 {
        let key = format!("arr:{}", n);
        if let Some(id) = self.types.get(&key) {
            return *id;
        }
        let f = self.t_f32();
        let cn = self.c_i32(n);
        let id = self.nid();
        emit(&mut self.tyconst, OP_TYPE_ARRAY, &[id, f, cn]);
        self.types.insert(key, id);
        id
    }
    fn t_buf_struct(&mut self) -> u32 {
        if let Some(id) = self.types.get("buf_struct") {
            return *id;
        }
        let rta = self.t_rta_f32();
        let id = self.nid();
        emit(&mut self.tyconst, OP_TYPE_STRUCT, &[id, rta]);
        emit(&mut self.deco, OP_DECORATE, &[id, DEC_BLOCK]);
        emit(&mut self.deco, OP_MEMBER_DECORATE, &[id, 0, DEC_OFFSET, 0]);
        self.types.insert("buf_struct".into(), id);
        id
    }
    fn t_pc_struct(&mut self, nfields: usize) -> u32 {
        let key = format!("pc_struct:{}", nfields);
        if let Some(id) = self.types.get(&key) {
            return *id;
        }
        let i = self.t_i32();
        let id = self.nid();
        let mut fields = vec![id];
        for k in 0..nfields {
            fields.push(i);
            emit(&mut self.deco, OP_MEMBER_DECORATE, &[id, k as u32, DEC_OFFSET, (k as u32) * 4]);
        }
        emit(&mut self.tyconst, OP_TYPE_STRUCT, &fields);
        emit(&mut self.deco, OP_DECORATE, &[id, DEC_BLOCK]);
        self.types.insert(key, id);
        id
    }
    fn t_ptr(&mut self, sc: u32, pointee_key: &str, pointee: u32) -> u32 {
        let key = format!("ptr:{}:{}", sc, pointee_key);
        if let Some(id) = self.types.get(&key) {
            return *id;
        }
        let id = self.nid();
        emit(&mut self.tyconst, OP_TYPE_POINTER, &[id, sc, pointee]);
        self.types.insert(key, id);
        id
    }
    fn t_fn_void(&mut self) -> u32 {
        if let Some(id) = self.types.get("fn_void") {
            return *id;
        }
        let v = self.t_void();
        let id = self.nid();
        emit(&mut self.tyconst, OP_TYPE_FUNCTION, &[id, v]);
        self.types.insert("fn_void".into(), id);
        id
    }

    // ---- constants (memoized) ----
    fn c_i32(&mut self, v: i64) -> u32 {
        if let Some(id) = self.ci32.get(&v) {
            return *id;
        }
        let t = self.t_i32();
        let id = self.nid();
        emit(&mut self.tyconst, OP_CONSTANT, &[t, id, v as i32 as u32]);
        self.ci32.insert(v, id);
        id
    }
    fn c_f32(&mut self, v: f64) -> u32 {
        let bits = (v as f32).to_bits();
        if let Some(id) = self.cf32.get(&bits) {
            return *id;
        }
        let t = self.t_f32();
        let id = self.nid();
        emit(&mut self.tyconst, OP_CONSTANT, &[t, id, bits]);
        self.cf32.insert(bits, id);
        id
    }
    fn c_true(&mut self) -> u32 {
        if let Some(id) = self.ctrue {
            return id;
        }
        let t = self.t_bool();
        let id = self.nid();
        emit(&mut self.tyconst, OP_CONSTANT_TRUE, &[t, id]);
        self.ctrue = Some(id);
        id
    }

    // ---- variables module-scope ----
    fn var(&mut self, ptr_ty: u32, sc: u32) -> u32 {
        let id = self.nid();
        emit(&mut self.vars, OP_VARIABLE, &[ptr_ty, id, sc]);
        id
    }
}

/// Function-body emission state.
struct Body<'a> {
    m: Mod,
    plan: &'a GpuPlan,
    cur: Vec<u32>, // function instructions
    gid_var: u32,
    lid_var: Option<u32>,
    cache_var: Option<u32>,
    tensor_vars: Vec<u32>,
    out_var: u32,
    pc_var: u32,
    ptr_ssbo_f32: u32,
    ptr_wg_f32: u32,
    ptr_pc_i32: u32,
    axis: HashMap<usize, u32>,
    laxis: HashMap<usize, u32>,
    dims: HashMap<DimRef, u32>,
}

impl<'a> Body<'a> {
    fn op(&mut self, opcode: u16, operands: &[u32]) {
        emit(&mut self.cur, opcode, operands);
    }
    /// typed instruction: [result_type, result_id, operands...]
    fn res(&mut self, opcode: u16, ty: u32, operands: &[u32]) -> u32 {
        let id = self.m.nid();
        let mut w: Vec<u32> = Vec::with_capacity(operands.len() + 2);
        w.push(ty);
        w.push(id);
        w.extend_from_slice(operands);
        emit(&mut self.cur, opcode, &w);
        id
    }
    fn label(&mut self, id: u32) {
        self.op(OP_LABEL, &[id]);
    }

    fn axis_val(&mut self, k: usize) -> u32 {
        if let Some(id) = self.axis.get(&k) {
            return *id;
        }
        let u = self.m.t_u32();
        let raw = self.res(OP_COMPOSITE_EXTRACT, u, &[self.gid_var, k as u32]);
        let i = self.m.t_i32();
        let val = self.res(OP_BITCAST, i, &[raw]);
        self.axis.insert(k, val);
        val
    }
    fn local_axis(&mut self, k: usize) -> u32 {
        if let Some(id) = self.laxis.get(&k) {
            return *id;
        }
        let lid = self.lid_var.expect("lid variable (shared mode)");
        let u = self.m.t_u32();
        let raw = self.res(OP_COMPOSITE_EXTRACT, u, &[lid, k as u32]);
        let i = self.m.t_i32();
        let val = self.res(OP_BITCAST, i, &[raw]);
        self.laxis.insert(k, val);
        val
    }
    fn dim_val(&mut self, d: DimRef) -> u32 {
        if let Some(id) = self.dims.get(&d) {
            return *id;
        }
        let val = match d {
            DimRef::Lit(v) => self.m.c_i32(v),
            DimRef::Var(k) => {
                let i = self.m.t_i32();
                let pc_idx = self.m.c_i32(k as i64);
                let ptr = self.res(OP_ACCESS_CHAIN, self.ptr_pc_i32, &[self.pc_var, pc_idx]);
                self.res(OP_LOAD, i, &[ptr])
            }
        };
        self.dims.insert(d, val);
        val
    }
    fn iadd(&mut self, a: u32, b: u32) -> u32 {
        let i = self.m.t_i32();
        self.res(OP_IADD, i, &[a, b])
    }
    fn imul(&mut self, a: u32, b: u32) -> u32 {
        let i = self.m.t_i32();
        self.res(OP_IMUL, i, &[a, b])
    }
    fn fbin(&mut self, op: GBinOp, a: u32, b: u32) -> u32 {
        let f = self.m.t_f32();
        let opc = match op {
            GBinOp::Add => OP_FADD,
            GBinOp::Sub => OP_FSUB,
            GBinOp::Mul => OP_FMUL,
            GBinOp::Div => OP_FDIV,
        };
        self.res(opc, f, &[a, b])
    }
    /// clamp i32 within [0, dim-1] (OpSelect, no GLSL extension)
    fn clamp(&mut self, x: u32, dim: u32) -> u32 {
        let b = self.m.t_bool();
        let i = self.m.t_i32();
        let zero = self.m.c_i32(0);
        let cm1 = self.m.c_i32(-1);
        let dm1 = self.iadd(dim, cm1);
        let neg = self.res(OP_S_LESS_THAN, b, &[x, zero]);
        let s0 = self.res(OP_SELECT, i, &[neg, zero, x]);
        let over = self.res(OP_S_GREATER_THAN, b, &[s0, dm1]);
        self.res(OP_SELECT, i, &[over, dm1, s0])
    }
    /// validity (0 <= x < dim) for zero_pad
    fn in_range(&mut self, x: u32, dim: u32) -> u32 {
        let b = self.m.t_bool();
        let zero = self.m.c_i32(0);
        let ge = self.res(OP_S_GREATER_THAN_EQUAL, b, &[x, zero]);
        let lt = self.res(OP_S_LESS_THAN, b, &[x, dim]);
        self.res(OP_LOGICAL_AND, b, &[ge, lt])
    }
    /// raw signed index of a GIdx
    fn raw_idx(&mut self, g: GIdx) -> Result<u32, String> {
        match g {
            GIdx::Const(v) => Ok(self.m.c_i32(v)),
            GIdx::Axis(k, 0) => Ok(self.axis_val(k)),
            GIdx::Axis(k, d) => {
                let av = self.axis_val(k);
                let cd = self.m.c_i32(d);
                Ok(self.iadd(av, cd))
            }
        }
    }
    /// row-major linear offset of a tensor access
    fn linear_offset(&mut self, idxs: &[u32], dims: &[DimRef]) -> u32 {
        let mut acc = idxs[0];
        for k in 1..dims.len() {
            let dk = self.dim_val(dims[k]);
            let prod = self.imul(acc, dk);
            acc = self.iadd(prod, idxs[k]);
        }
        acc
    }
    /// global (SSBO) load of a tensor access, boundary applied
    fn ssbo_load(&mut self, ti: usize, gidxs: &[GIdx]) -> Result<u32, String> {
        let dims = self.plan.tensors[ti].dims.clone();
        let mut raws = Vec::new();
        let mut valids = Vec::new();
        for (k, g) in gidxs.iter().enumerate() {
            let raw = self.raw_idx(*g)?;
            if self.plan.boundary == Boundary::ZeroPad {
                let dv = self.dim_val(dims[k]);
                valids.push(self.in_range(raw, dv));
            }
            raws.push(raw);
        }
        let mut clamped = Vec::new();
        for (k, r) in raws.iter().enumerate() {
            let dv = self.dim_val(dims[k]);
            clamped.push(self.clamp(*r, dv));
        }
        let off = self.linear_offset(&clamped, &dims);
        let zero = self.m.c_i32(0);
        let ptr = self.res(OP_ACCESS_CHAIN, self.ptr_ssbo_f32, &[self.tensor_vars[ti], zero, off]);
        let f = self.m.t_f32();
        let val = self.res(OP_LOAD, f, &[ptr]);
        if self.plan.boundary == Boundary::ZeroPad {
            let b = self.m.t_bool();
            let mut all_valid = self.m.c_true();
            for v in &valids {
                all_valid = self.res(OP_LOGICAL_AND, b, &[all_valid, *v]);
            }
            let cz = self.m.c_f32(0.0);
            return Ok(self.res(OP_SELECT, f, &[all_valid, val, cz]));
        }
        Ok(val)
    }

    /// structured `if (cond) { ... }` selection (correct merge)
    fn if_then(
        &mut self,
        cond: u32,
        body: impl FnOnce(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        let then_l = self.m.nid();
        let end_l = self.m.nid();
        self.op(OP_SELECTION_MERGE, &[end_l, 0]);
        self.op(OP_BRANCH_CONDITIONAL, &[cond, then_l, end_l]);
        self.label(then_l);
        body(self)?;
        self.op(OP_BRANCH, &[end_l]);
        self.label(end_l);
        Ok(())
    }
    /// guard: if !cond_ok -> early return (merge = rest of the code)
    fn guard(&mut self, cond_ok: u32) {
        let oob = self.m.nid();
        let merge = self.m.nid();
        self.op(OP_SELECTION_MERGE, &[merge, 0]);
        self.op(OP_BRANCH_CONDITIONAL, &[cond_ok, merge, oob]);
        self.label(oob);
        self.op(OP_RETURN, &[]);
        self.label(merge);
    }

    /// grid guard: axis_k < out_dim_k for each axis
    fn emit_grid_guard(&mut self) {
        let dims = self.plan.out.dims.clone();
        let boolt = self.m.t_bool();
        let mut cond: Option<u32> = None;
        for k in 0..dims.len() {
            let av = self.axis_val(k);
            let dv = self.dim_val(dims[k]);
            let c = self.res(OP_S_LESS_THAN, boolt, &[av, dv]);
            cond = Some(match cond {
                None => c,
                Some(prev) => self.res(OP_LOGICAL_AND, boolt, &[prev, c]),
            });
        }
        self.guard(cond.expect("rang >= 1"));
    }

    /// f32 value of a GExpr
    fn eval(&mut self, g: &GExpr) -> Result<u32, String> {
        match g {
            GExpr::FConst(v) => Ok(self.m.c_f32(*v)),
            GExpr::Load(ti, idxs) => {
                if self.plan.shared {
                    self.cache_load(*ti, idxs)
                } else {
                    self.ssbo_load(*ti, idxs)
                }
            }
            GExpr::Bin(op, a, b) => {
                let va = self.eval(a)?;
                if *op == GBinOp::Div {
                    // division by a power of two -> OpFMul by 1/c (exact in IEEE-754)
                    if let GExpr::FConst(c) = b.as_ref() {
                        let cf = *c as f32;
                        if cf > 0.0 && (cf.log2() - cf.log2().round()).abs() < 1e-9 {
                            let vb = self.m.c_f32(1.0 / (cf as f64));
                            let f = self.m.t_f32();
                            return Ok(self.res(OP_FMUL, f, &[va, vb]));
                        }
                    }
                }
                let vb = self.eval(b)?;
                Ok(self.fbin(*op, va, vb))
            }
        }
    }

    /// result store: out[axes] = val (row-major offset, grid axes)
    fn out_store(&mut self, val: u32) -> Result<(), String> {
        let dims = self.plan.out.dims.clone();
        let mut idxs = Vec::new();
        for k in 0..dims.len() {
            idxs.push(self.axis_val(k));
        }
        let off = self.linear_offset(&idxs, &dims);
        let zero = self.m.c_i32(0);
        let ptr = self.res(OP_ACCESS_CHAIN, self.ptr_ssbo_f32, &[self.out_var, zero, off]);
        self.op(OP_STORE, &[ptr, val]);
        Ok(())
    }

    // ---- shared memory path ----

    /// number of cached axes (tile axes 0 and 1)
    fn cached_axes(&self) -> usize {
        self.plan.rank().min(2)
    }
    fn tile_dim(&self, k: usize) -> u32 {
        self.plan.local[k]
    }
    fn cache_stride(&self) -> i64 {
        // axis 0 stride = (ty + 2); for rank 1, stride = 1
        if self.cached_axes() >= 2 {
            (self.tile_dim(1) as i64) + 2
        } else {
            1
        }
    }
    /// flat cache index for an access (li+1+delta per cached axis)
    fn cache_idx(&mut self, gidxs: &[GIdx]) -> Result<u32, String> {
        let cached = self.cached_axes();
        super::check_stencil(gidxs, cached)?;
        let stride = self.cache_stride();
        let mut acc: Option<u32> = None;
        for k in 0..cached {
            let d = match gidxs[k] {
                GIdx::Axis(_, d) => d,
                GIdx::Const(_) => {
                    return Err(gpu_err(
                        "004",
                        "constant access within the shared tile unsupported",
                    ))
                }
            };
            let li = self.local_axis(k);
            let c1d = self.m.c_i32(1 + d);
            let cell = self.iadd(li, c1d);
            acc = Some(match acc {
                None => {
                    if stride == 1 {
                        cell
                    } else {
                        let cs = self.m.c_i32(stride);
                        self.imul(cell, cs)
                    }
                }
                Some(a) => self.iadd(a, cell),
            });
        }
        Ok(acc.expect("at least one cached axis"))
    }
    fn cache_store(&mut self, idx: u32, val: u32) {
        let ptr = self.res(OP_ACCESS_CHAIN, self.ptr_wg_f32, &[self.cache_var.unwrap(), idx]);
        self.op(OP_STORE, &[ptr, val]);
    }
    /// load from the cache (shared path)
    fn cache_load(&mut self, ti: usize, gidxs: &[GIdx]) -> Result<u32, String> {
        let _ = ti;
        let idx = self.cache_idx(gidxs)?;
        let f = self.m.t_f32();
        let ptr = self.res(OP_ACCESS_CHAIN, self.ptr_wg_f32, &[self.cache_var.unwrap(), idx]);
        Ok(self.res(OP_LOAD, f, &[ptr]))
    }
    /// cache fill: own cells + tile-edge halos
    /// (global indices are clamped: the image edge is correct)
    fn fill_cache(&mut self) -> Result<(), String> {
        let stores = self.plan.stores.clone();
        let cached = self.cached_axes();

        // own cells (deduplicated): all cached axes at delta 0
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
                let v = self.ssbo_load(ti, &own)?;
                let idx = self.cache_idx(&own)?;
                self.cache_store(idx, v);
            }
        }
        // halos: for each cached axis, tile bottom / top edge
        for k in 0..cached {
            for (edge, delta) in [(0u32, -1i64), (self.tile_dim(k) - 1, 1i64)] {
                let li = self.local_axis(k);
                let b = self.m.t_bool();
                let ce = self.m.c_i32(edge as i64);
                let cond = self.res(OP_I_EQUAL, b, &[li, ce]);
                let stores = stores.clone();
                self.if_then(cond, move |slf| {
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
                            let v = slf.ssbo_load(ti, &halo)?;
                            let idx = slf.cache_idx(&halo)?;
                            slf.cache_store(idx, v);
                        }
                    }
                    Ok(())
                })?;
            }
        }
        Ok(())
    }
}

/// collects the tensor accesses (ti, gidxs) of an expression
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

// ---- full module emission ----

pub fn emit_module(plan: &GpuPlan) -> Result<Vec<u8>, String> {
    let mut b = Body {
        m: Mod::new(),
        plan,
        cur: vec![],
        gid_var: 0,
        lid_var: None,
        cache_var: None,
        tensor_vars: vec![],
        out_var: 0,
        pc_var: 0,
        ptr_ssbo_f32: 0,
        ptr_wg_f32: 0,
        ptr_pc_i32: 0,
        axis: HashMap::new(),
        laxis: HashMap::new(),
        dims: HashMap::new(),
    };

    let tx = plan.local[0];
    let ty = plan.local[1];
    let tz = plan.local[2];

    // logical header: capability + memory model first in the layout
    emit(&mut b.m.head, OP_CAPABILITY, &[CAP_SHADER]);
    emit(&mut b.m.head, OP_MEMORY_MODEL, &[ADDR_LOGICAL, MEM_GLSL450]);

    // shared pointer types
    let f32t = b.m.t_f32();
    let i32t = b.m.t_i32();
    b.ptr_ssbo_f32 = b.m.t_ptr(SC_STORAGE_BUFFER, "f32", f32t);
    b.ptr_pc_i32 = b.m.t_ptr(SC_PUSH_CONSTANT, "i32", i32t);
    if plan.shared {
        b.ptr_wg_f32 = b.m.t_ptr(SC_WORKGROUP, "f32", f32t);
    }

    // one SSBO per tensor + output
    let buf_struct = b.m.t_buf_struct();
    let ptr_buf = b.m.t_ptr(SC_STORAGE_BUFFER, "buf_struct", buf_struct);
    for ti in 0..plan.tensors.len() {
        let v = b.m.var(ptr_buf, SC_STORAGE_BUFFER);
        emit(&mut b.m.deco, OP_DECORATE, &[v, DEC_DESCRIPTOR_SET, 0]);
        emit(&mut b.m.deco, OP_DECORATE, &[v, DEC_BINDING, ti as u32]);
        b.tensor_vars.push(v);
    }
    b.out_var = b.m.var(ptr_buf, SC_STORAGE_BUFFER);
    let ob = plan.tensors.len() as u32;
    emit(&mut b.m.deco, OP_DECORATE, &[b.out_var, DEC_DESCRIPTOR_SET, 0]);
    emit(&mut b.m.deco, OP_DECORATE, &[b.out_var, DEC_BINDING, ob]);

    // push constants (runtime dims)
    {
        let pc_struct = b.m.t_pc_struct(plan.where_names.len());
        let ptr_pc = b.m.t_ptr(SC_PUSH_CONSTANT, "pc_struct", pc_struct);
        b.pc_var = b.m.var(ptr_pc, SC_PUSH_CONSTANT);
    }

    // gid (+ lid in shared)
    {
        let v3 = b.m.t_vec3u32();
        let ptr_in_v3 = b.m.t_ptr(SC_INPUT, "v3u32", v3);
        b.gid_var = b.m.var(ptr_in_v3, SC_INPUT);
        emit(
            &mut b.m.deco,
            OP_DECORATE,
            &[b.gid_var, DEC_BUILTIN, BUILTIN_GLOBAL_INVOCATION_ID],
        );
        if plan.shared {
            b.lid_var = Some(b.m.var(ptr_in_v3, SC_INPUT));
            emit(
                &mut b.m.deco,
                OP_DECORATE,
                &[b.lid_var.unwrap(), DEC_BUILTIN, BUILTIN_LOCAL_INVOCATION_ID],
            );
        }
    }

    // shared cache
    if plan.shared {
        let cached = plan.rank().min(2);
        let n = if cached >= 2 {
            (plan.local[0] as i64 + 2) * (plan.local[1] as i64 + 2)
        } else {
            plan.local[0] as i64 + 2
        };
        // 48 KiB limit re-checked on the backend side (E-GPU-002)
        if n * 4 > 48 * 1024 {
            return Err(gpu_err(
                "002",
                &format!("shared memory {} bytes > 48 KiB (tile {}x{})", n * 4, tx, ty),
            ));
        }
        let arr = b.m.t_arr_f32(n);
        let ptr_wg_arr = b.m.t_ptr(SC_WORKGROUP, "arr", arr);
        b.cache_var = Some(b.m.var(ptr_wg_arr, SC_WORKGROUP));
    }

    // function + entry point
    let fn_id = b.m.nid();
    let fn_ty = b.m.t_fn_void();
    let void = b.m.t_void();
    {
        let name_words = str_words(&plan.kernel_name);
        let ep_wc = 3 + name_words.len(); // opcode + model + fn + string
        b.m.head.push(((ep_wc as u32) << 16) | OP_ENTRY_POINT as u32);
        b.m.head.push(EXEC_GL_COMPUTE);
        b.m.head.push(fn_id);
        b.m.head.extend(name_words);
        emit(&mut b.m.head, OP_EXECUTION_MODE, &[fn_id, MODE_LOCAL_SIZE, tx, ty, tz]);
        emit(&mut b.m.head, OP_SOURCE, &[SRC_GLSL, 450]);
        let nw = str_words(&plan.kernel_name);
        let wc = 2 + nw.len();
        b.m.head.push(((wc as u32) << 16) | OP_NAME as u32);
        b.m.head.push(fn_id);
        b.m.head.extend(nw);
    }

    // body
    b.op(OP_FUNCTION, &[void, fn_id, 0, fn_ty]);
    let entry = b.m.nid();
    b.label(entry);

    if plan.shared {
        b.fill_cache()?;
        b.op(OP_CONTROL_BARRIER, &[SCOPE_WORKGROUP, SCOPE_WORKGROUP, SEM_ACQ_REL_WG]);
    }
    b.emit_grid_guard();
    for s in &plan.stores {
        let v = b.eval(s)?;
        b.out_store(v)?;
    }
    b.op(OP_RETURN, &[]);
    b.op(OP_FUNCTION_END, &[]);

    // merge: header + annotations + types/consts + variables + function
    let mut words = vec![MAGIC, VERSION_1_0, GENERATOR, b.m.bound + 1, 0];
    words.extend_from_slice(&b.m.head);
    words.extend_from_slice(&b.m.deco);
    words.extend_from_slice(&b.m.tyconst);
    words.extend_from_slice(&b.m.vars);
    words.extend_from_slice(&b.cur);

    validate_module(&words)?;
    let mut bytes = Vec::with_capacity(words.len() * 4);
    for w in &words {
        bytes.extend_from_slice(&w.to_le_bytes());
    }
    Ok(bytes)
}

// ---- structural validator ----

/// position of the result id in the instruction body (None = no result id)
fn res_position(op: u16) -> Option<usize> {
    match op {
        OP_TYPE_VOID | OP_TYPE_BOOL | OP_TYPE_INT | OP_TYPE_FLOAT | OP_TYPE_VECTOR
        | OP_TYPE_ARRAY | OP_TYPE_RUNTIME_ARRAY | OP_TYPE_STRUCT | OP_TYPE_POINTER
        | OP_TYPE_FUNCTION | OP_LABEL => Some(0),
        OP_CONSTANT | OP_CONSTANT_TRUE | OP_FUNCTION | OP_VARIABLE | OP_LOAD | OP_ACCESS_CHAIN
        | OP_SELECT | OP_I_EQUAL | OP_S_LESS_THAN | OP_S_GREATER_THAN
        | OP_S_GREATER_THAN_EQUAL | OP_S_LESS_THAN_EQUAL | OP_LOGICAL_AND | OP_LOGICAL_OR
        | OP_LOGICAL_NOT | OP_BITCAST | OP_IADD | OP_FADD | OP_ISUB | OP_FSUB | OP_IMUL
        | OP_FMUL | OP_SDIV | OP_FDIV | OP_SREM | OP_SNEGATE | OP_FNEGATE
        | OP_COMPOSITE_EXTRACT | OP_COMPOSITE_CONSTRUCT => Some(1),
        _ => None,
    }
}

/// positions of the operands that are ids (0 = first operand after the opcode)
fn id_positions(op: u16, n: usize) -> Vec<usize> {
    let all_but = |skip: &[usize]| (0..n).filter(|k| !skip.contains(k)).collect();
    match op {
        OP_TYPE_VOID | OP_TYPE_BOOL => vec![0],
        OP_TYPE_INT | OP_TYPE_FLOAT => vec![0], // width/sign = literals
        OP_TYPE_VECTOR => vec![0, 1],
        OP_TYPE_ARRAY | OP_TYPE_RUNTIME_ARRAY => vec![0, 1],
        OP_TYPE_STRUCT => all_but(&[]), // all members are ids
        OP_TYPE_POINTER => vec![0, 2],  // 1 = storage class (literal)
        OP_TYPE_FUNCTION => all_but(&[]),
        OP_CONSTANT => vec![0], // value = literal
        OP_CONSTANT_TRUE => vec![0],
        OP_FUNCTION => vec![0, 3], // 1 = result (res), 2 = control (literal)
        OP_VARIABLE => vec![0],    // 2 = storage class (literal)
        OP_LOAD => vec![0, 2],
        OP_STORE => vec![0, 1],
        OP_ACCESS_CHAIN => all_but(&[1]), // all but the result: base + indices (ids)
        OP_SELECT => vec![0, 2, 3, 4],
        OP_I_EQUAL | OP_S_LESS_THAN | OP_S_GREATER_THAN | OP_S_GREATER_THAN_EQUAL
        | OP_S_LESS_THAN_EQUAL | OP_LOGICAL_AND | OP_LOGICAL_OR | OP_LOGICAL_NOT | OP_BITCAST
        | OP_IADD | OP_FADD | OP_ISUB | OP_FSUB | OP_IMUL | OP_FMUL | OP_SDIV | OP_FDIV
        | OP_SREM | OP_SNEGATE | OP_FNEGATE => vec![0, 2, 3],
        OP_COMPOSITE_EXTRACT => vec![0, 2], // tail = literals (indices)
        OP_COMPOSITE_CONSTRUCT => all_but(&[1]),
        OP_ENTRY_POINT => vec![1], // 2.. = name (literals); forward ref allowed
        OP_EXECUTION_MODE => vec![0], // forward reference allowed
        OP_NAME => vec![0],        // forward reference allowed
        OP_DECORATE | OP_MEMBER_DECORATE => vec![0], // forward reference allowed
        OP_CONTROL_BARRIER => vec![], // all literals (scopes/semantics)
        OP_LABEL => vec![0],
        OP_BRANCH => vec![0],                // label (forward ok)
        OP_BRANCH_CONDITIONAL => vec![0, 1, 2], // condition + labels
        OP_SELECTION_MERGE => vec![0],       // label (forward ok)
        OP_RETURN | OP_FUNCTION_END | OP_CAPABILITY | OP_MEMORY_MODEL | OP_SOURCE => vec![],
        _ => vec![],
    }
}

/// opcodes whose label references may be forward (control flow)
fn forward_allowed(op: u16) -> bool {
    matches!(
        op,
        OP_BRANCH | OP_BRANCH_CONDITIONAL | OP_SELECTION_MERGE | OP_ENTRY_POINT
            | OP_EXECUTION_MODE | OP_NAME | OP_DECORATE | OP_MEMBER_DECORATE
    )
}

/// Validates the structure of a binary SPIR-V module: header, word counts,
/// known opcodes, ids defined before use (except control-flow forward refs
/// and annotations), well-formed blocks (labels + terminator), functions
/// closed by OpFunctionEnd, resolved entry point.
pub fn validate_module(words: &[u32]) -> Result<(), String> {
    if words.len() < 5 {
        return Err("module too short (< 5 header words)".into());
    }
    if words[0] != MAGIC {
        return Err(format!("invalid magic: {:#x} (expected 0x07230203)", words[0]));
    }
    if (words[1] >> 16) != 1 {
        return Err(format!("invalid major version: {:#x}", words[1]));
    }
    let bound = words[3];
    if words[4] != 0 {
        return Err(format!("schema != 0: {}", words[4]));
    }

    let mut defined = vec![false; (bound as usize).saturating_add(1)];
    let mut defined_count = 0u32;
    let mut in_function = false;
    let mut block_open = false;
    let mut saw_function_end = false;
    let mut entry_points: Vec<u32> = vec![];
    let mut n_inst = 0u32;
    let mut i = 5usize;
    while i < words.len() {
        let w = words[i];
        let wc = (w >> 16) as usize;
        let op = (w & 0xffff) as u16;
        if wc == 0 {
            return Err(format!("null word count at offset {}", i));
        }
        let end = i + wc;
        if end > words.len() {
            return Err(format!(
                "instruction at offset {} overflows the module (wc={}, end {} > {})",
                i,
                wc,
                end,
                words.len()
            ));
        }
        let body = &words[i + 1..end];
        let rpos = res_position(op);
        // check of the referenced ids (the result id itself is excluded)
        if !forward_allowed(op) {
            for k in id_positions(op, body.len()).into_iter().filter(|k| Some(*k) != rpos) {
                if k >= body.len() {
                    continue; // instruction form shorter than the table (e.g. OpBitcast)
                }
                let v = body[k] as usize;
                if v == 0 || v > bound as usize {
                    return Err(format!("op {}: id {} out of bound {} (offset {})", op, v, bound, i));
                }
                if !defined[v] {
                    return Err(format!(
                        "id {} used before definition (op {}, offset {})",
                        v, op, i
                    ));
                }
            }
        } else {
            for k in id_positions(op, body.len()) {
                let v = body[k] as usize;
                if v != 0 && v > bound as usize {
                    return Err(format!("op {}: id {} out of bound {}", op, v, bound));
                }
            }
        }
        if let Some(p) = res_position(op) {
            if p >= body.len() {
                return Err(format!("op {}: missing result id", op));
            }
            let rid = body[p] as usize;
            if rid == 0 || rid > bound as usize {
                return Err(format!("op {}: result id {} out of bound {}", op, rid, bound));
            }
            if defined[rid] {
                return Err(format!("id {} defined twice (offset {})", rid, i));
            }
            defined[rid] = true;
            defined_count += 1;
        }
        match op {
            OP_ENTRY_POINT => {
                if body.len() < 3 {
                    return Err("OpEntryPoint too short".into());
                }
                entry_points.push(body[1]);
            }
            OP_FUNCTION => {
                if in_function {
                    return Err("nested OpFunction".into());
                }
                if block_open {
                    return Err("block not terminated before OpFunction".into());
                }
                in_function = true;
            }
            OP_LABEL => {
                if !in_function {
                    return Err("OpLabel outside a function".into());
                }
                if block_open {
                    return Err("block not terminated by a terminator".into());
                }
                block_open = true;
            }
            OP_BRANCH | OP_BRANCH_CONDITIONAL | OP_RETURN => {
                if !block_open {
                    return Err(format!("terminator op {} outside a block", op));
                }
                block_open = false;
            }
            OP_FUNCTION_END => {
                if !in_function {
                    return Err("OpFunctionEnd without OpFunction".into());
                }
                if block_open {
                    return Err("block not terminated before OpFunctionEnd".into());
                }
                in_function = false;
                saw_function_end = true;
            }
            _ => {}
        }
        i = end;
        n_inst += 1;
    }
    if in_function {
        return Err("function not terminated (missing OpFunctionEnd)".into());
    }
    if !saw_function_end {
        return Err("no complete function emitted".into());
    }
    for ep in &entry_points {
        if *ep as usize >= defined.len() || !defined[*ep as usize] {
            return Err(format!("OpEntryPoint references an undefined function ({})", ep));
        }
    }
    if defined_count == 0 {
        return Err("module without ids".into());
    }
    let _ = n_inst;
    Ok(())
}

// ---- tests unitaires ----

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpu::Target;

    const BLUR_TIR: &str = r#"(module tessel
  (version "0.3")
  (kernel blur
    (params (img (borrow Tensor f32 [H W 3])))
    (where (H Nat) (W Nat))
    (ret (owned Tensor f32 [H W 3]))
    (effects)
    (body
      (out [i j c]
        (/ (+ (+ (+ (img (- i 1) j c) (img (+ i 1) j c)) (img i (- j 1) c)) (img i (+ j 1) c)) (as f32 4)))
    )
  )
  (schedule blur
    (target vulkan)
    (tile 32 32)
    (boundary clamp)
    (shared true)
  )
)
"#;

    fn parse(src: &str) -> tessel_ir::Module {
        tessel_ir::parse_module(src).expect("parse ok")
    }

    fn to_words(bytes: &[u8]) -> Vec<u32> {
        bytes
            .chunks(4)
            .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect()
    }

    #[test]
    fn spirv_header_and_structure() {
        let module = parse(BLUR_TIR);
        let art = crate::gpu::generate(&module, Target::Vulkan).expect("emit ok");
        let words = to_words(&art.bytes);
        assert_eq!(words[0], 0x0723_0203, "magic SPIR-V");
        assert_eq!(words[1] >> 16, 1, "major version 1");
        assert_eq!(words[4], 0, "schema 0");
        validate_module(&words).expect("structurally valid module");
    }

    #[test]
    fn spirv_contains_key_opcodes() {
        let module = parse(BLUR_TIR);
        let art = crate::gpu::generate(&module, Target::Vulkan).expect("emit ok");
        let words = to_words(&art.bytes);
        let mut present = std::collections::HashSet::new();
        let mut i = 5;
        while i < words.len() {
            let w = words[i];
            let wc = (w >> 16) as usize;
            present.insert(w & 0xffff);
            i += wc.max(1);
        }
        for (name, opc) in [
            ("OpCapability", OP_CAPABILITY as u32),
            ("OpMemoryModel", OP_MEMORY_MODEL as u32),
            ("OpEntryPoint", OP_ENTRY_POINT as u32),
            ("OpExecutionMode", OP_EXECUTION_MODE as u32),
            ("OpTypeInt", OP_TYPE_INT as u32),
            ("OpTypeFloat", OP_TYPE_FLOAT as u32),
            ("OpTypeVector", OP_TYPE_VECTOR as u32),
            ("OpTypeStruct", OP_TYPE_STRUCT as u32),
            ("OpTypePointer", OP_TYPE_POINTER as u32),
            ("OpTypeFunction", OP_TYPE_FUNCTION as u32),
            ("OpConstant", OP_CONSTANT as u32),
            ("OpVariable", OP_VARIABLE as u32),
            ("OpFunction", OP_FUNCTION as u32),
            ("OpFunctionEnd", OP_FUNCTION_END as u32),
            ("OpLabel", OP_LABEL as u32),
            ("OpLoad", OP_LOAD as u32),
            ("OpStore", OP_STORE as u32),
            ("OpAccessChain", OP_ACCESS_CHAIN as u32),
            ("OpDecorate", OP_DECORATE as u32),
            ("OpMemberDecorate", OP_MEMBER_DECORATE as u32),
            ("OpIAdd", OP_IADD as u32),
            ("OpIMul", OP_IMUL as u32),
            ("OpFAdd", OP_FADD as u32),
            ("OpFMul", OP_FMUL as u32),
            ("OpBitcast", OP_BITCAST as u32),
            ("OpSelect", OP_SELECT as u32),
            ("OpControlBarrier", OP_CONTROL_BARRIER as u32),
            ("OpReturn", OP_RETURN as u32),
        ] {
            assert!(present.contains(&opc), "opcode {} missing from the module; present = {:?}", name, {
                let mut v: Vec<u32> = present.iter().copied().collect();
                v.sort();
                v
            });
        }
    }

    #[test]
    fn spirv_word_counts_consistent() {
        let module = parse(BLUR_TIR);
        let art = crate::gpu::generate(&module, Target::Vulkan).expect("emit ok");
        let words = to_words(&art.bytes);
        let mut i = 5;
        let mut n = 0;
        while i < words.len() {
            let wc = (words[i] >> 16) as usize;
            assert!(wc >= 1);
            assert!(i + wc <= words.len(), "instruction overflows");
            i += wc;
            n += 1;
        }
        assert!(n > 40, "module too small: {} instructions", n);
        assert_eq!(i, words.len(), "total size consistent with the word counts");
    }

    #[test]
    fn spirv_entry_point_named_blur() {
        let module = parse(BLUR_TIR);
        let art = crate::gpu::generate(&module, Target::Vulkan).expect("emit ok");
        let words = to_words(&art.bytes);
        let mut i = 5;
        let mut found = false;
        while i < words.len() {
            let w = words[i];
            let wc = (w >> 16) as usize;
            if (w & 0xffff) as u16 == OP_ENTRY_POINT {
                let name_bytes: Vec<u8> = words[i + 3..i + wc]
                    .iter()
                    .flat_map(|x| x.to_le_bytes())
                    .take_while(|&b| b != 0)
                    .collect();
                assert_eq!(String::from_utf8_lossy(&name_bytes), "blur");
                found = true;
            }
            i += wc;
        }
        assert!(found, "OpEntryPoint GLCompute not found");
    }

    #[test]
    fn spirv_local_size_from_schedule() {
        let module = parse(BLUR_TIR);
        let art = crate::gpu::generate(&module, Target::Vulkan).expect("emit ok");
        let words = to_words(&art.bytes);
        let mut i = 5;
        let mut found = false;
        while i < words.len() {
            let w = words[i];
            let wc = (w >> 16) as usize;
            if (w & 0xffff) as u16 == OP_EXECUTION_MODE
                && wc >= 5
                && words[i + 2] == MODE_LOCAL_SIZE
            {
                assert_eq!(&words[i + 3..i + 6], &[32, 32, 1], "LocalSize = schedule tile");
                found = true;
            }
            i += wc;
        }
        assert!(found, "OpExecutionMode LocalSize not found");
    }

    #[test]
    fn spirv_shared_over_48k_rejected() {
        let src = BLUR_TIR.replace("(tile 32 32)", "(tile 128 128)");
        let module = parse(&src);
        let err = crate::gpu::generate(&module, Target::Vulkan).unwrap_err();
        assert!(err.contains("E-GPU-002"), "expected E-GPU-002, got: {}", err);
    }

    #[test]
    fn spirv_no_shared_has_no_workgroup_variable() {
        let src = BLUR_TIR.replace("(shared true)\n", "");
        let module = parse(&src);
        let art = crate::gpu::generate(&module, Target::Vulkan).expect("emit ok");
        let words = to_words(&art.bytes);
        let mut i = 5;
        while i < words.len() {
            let w = words[i];
            let wc = (w >> 16) as usize;
            if (w & 0xffff) as u16 == OP_VARIABLE {
                assert_ne!(words[i + 3], SC_WORKGROUP, "unexpected Workgroup variable");
            }
            i += wc;
        }
        validate_module(&words).expect("valid module without shared");
    }

    #[test]
    fn validator_rejects_broken_word_count() {
        let mut words = vec![MAGIC, VERSION_1_0, GENERATOR, 8, 0];
        words.push((2 << 16) | OP_CAPABILITY as u32);
        words.push(CAP_SHADER);
        words.push((5 << 16) | OP_CAPABILITY as u32); // lying wc
        words.push(CAP_SHADER);
        words.push(0);
        assert!(validate_module(&words).is_err(), "lying word count must fail");
    }

    #[test]
    fn validator_rejects_bad_magic() {
        let words = vec![0xDEAD_BEEF, VERSION_1_0, 0, 5, 0];
        assert!(validate_module(&words).is_err());
    }

    #[test]
    fn validator_rejects_use_before_def() {
        // OpCapability then OpVariable referencing a never-defined pointer type
        let mut words = vec![MAGIC, VERSION_1_0, GENERATOR, 8, 0];
        words.push((2 << 16) | OP_CAPABILITY as u32);
        words.push(CAP_SHADER);
        words.push((4 << 16) | OP_VARIABLE as u32);
        words.push(9); // pointer type 9 never defined
        words.push(1);
        words.push(SC_INPUT);
        assert!(validate_module(&words).is_err(), "use before definition must fail");
    }
}
