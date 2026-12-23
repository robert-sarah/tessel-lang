//! Kernel codegen: tiled loops (tile), row/column_major order,
//! boundary clamp/zero_pad, explicit vectorization (llvm.loop
//! metadata on the innermost loop), and the naive reference
//! variant. Kernel fusion is out of scope (Phase 1).

use std::collections::HashMap;

use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, FunctionValue, IntValue, PointerValue};
use inkwell::values::InstructionOpcode;
use inkwell::IntPredicate as IPred;
use inkwell::FloatPredicate as FPred;

use tessel_ir::{BinOp, Boundary, Dim, Expr, Idx, Kernel, Lit, Scalar, Stmt, TensorTy, UnOp};

use crate::llvm::{self, Externs};
use tessel_schedule::{AppliedSchedule, TilePlan};

pub type BasicMetadata<'ctx> = inkwell::values::BasicMetadataValueEnum<'ctx>;

#[derive(Clone, Debug)]
pub enum VarVal<'ctx> {
    Index(BasicValueEnum<'ctx>),
    Scalar(BasicValueEnum<'ctx>, Scalar),
    Tensor(PointerValue<'ctx>, TensorTy),
}

/// Tensor access mode: clamped (clamp), masked (zero_pad) or
/// proven in-bounds (Exact, interior sections).
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AccessMode {
    Clamp,
    ZeroPad,
    Exact,
}

pub struct KernelGen<'a, 'ctx> {
    pub ctx: &'ctx Context,
    pub builder: &'a Builder<'ctx>,
    /// builder positioned at the entry block: ALL allocas go there
    /// (an alloca inside a loop body stacks up on every iteration).
    pub ab: &'a Builder<'ctx>,
    pub module: &'a Module<'ctx>,
    pub ex: &'a Externs<'ctx>,
    pub kernel: &'a Kernel,
    pub all_kernels: &'a HashMap<String, Kernel>,
    /// runtime values of the `where` variables (i64)
    pub dim_values: HashMap<String, BasicValueEnum<'ctx>>,
    pub vars: HashMap<String, VarVal<'ctx>>,
    /// true inside an interior section: accesses are proven in-bounds,
    /// no clamp nor mask (interior/edges specialization).
    pub no_clamp: bool,
}

impl<'a, 'ctx> KernelGen<'a, 'ctx> {
    pub fn new(
        ctx: &'ctx Context,
        builder: &'a Builder<'ctx>,
        ab: &'a Builder<'ctx>,
        module: &'a Module<'ctx>,
        ex: &'a Externs<'ctx>,
        kernel: &'a Kernel,
        all_kernels: &'a HashMap<String, Kernel>,
        fn_value: FunctionValue<'ctx>,
    ) -> KernelGen<'a, 'ctx> {
        // out + params + dims from the LLVM arguments
        let mut vars = HashMap::new();
        let mut dim_values = HashMap::new();
        let params: Vec<BasicValueEnum<'ctx>> = fn_value.get_params().to_vec();
        let mut idx = 1;
        for (pn, pt) in &kernel.params {
            let t = pt.tensor().clone();
            vars.insert(pn.clone(), VarVal::Tensor(params[idx].into_pointer_value(), t));
            idx += 1;
        }
        for w in &kernel.where_vars {
            dim_values.insert(w.clone(), params[idx]);
            idx += 1;
        }
        KernelGen {
            ctx,
            builder,
            ab,
            module,
            ex,
            kernel,
            all_kernels,
            dim_values,
            vars,
            no_clamp: false,
        }
    }

    // ---- basic helpers ---------------------------------------------------

    pub fn dim_value(&self, d: &Dim) -> BasicValueEnum<'ctx> {
        match d {
            Dim::Var(v) => *self
                .dim_values
                .get(v)
                .unwrap_or_else(|| panic!("missing runtime dimension: {}", v)),
            Dim::Lit(n) => llvm::const_i64(self.ctx, *n),
        }
    }

    fn dim_value_int(&self, d: &Dim) -> IntValue<'ctx> {
        self.dim_value(d).into_int_value()
    }

fn cast_to(&self, v: BasicValueEnum<'ctx>, from: Scalar, to: Scalar) -> BasicValueEnum<'ctx> {
        if from == to {
            return v;
        }
        let b = self.builder;
        let int_cast = |v: BasicValueEnum<'ctx>, ty: inkwell::types::IntType<'ctx>, signed| {
            b.build_int_cast_sign_flag(v.into_int_value(), ty, signed, "icast")
                .expect("icast")
                .into()
        };
        match (from, to) {
            (Scalar::Bool, _) => int_cast(v, self.ctx.i32_type(), false),
            (_, Scalar::Bool) => v,
            (_, Scalar::F32) | (_, Scalar::F64) => {
                let ft = if to == Scalar::F32 { self.ctx.f32_type() } else { self.ctx.f64_type() };
                match from {
                    Scalar::F32 | Scalar::F64 => {
                        if to == Scalar::F32 {
                            b.build_float_trunc(v.into_float_value(), ft, "ftrunc").expect("ftrunc").into()
                        } else {
                            b.build_float_ext(v.into_float_value(), ft, "fext").expect("fext").into()
                        }
                    }
                    _ => b.build_cast(InstructionOpcode::SIToFP, v.into_int_value(), ft, "sitofp").expect("sitofp"),
                }
            }
            (_, Scalar::U8) => int_cast(v, self.ctx.i8_type(), false),
            (_, Scalar::I32) | (_, Scalar::U32) => int_cast(v, self.ctx.i32_type(), false),
            _ => int_cast(v, self.ctx.i64_type(), true),
        }
    }

    
    fn zero_of(&self, s: Scalar) -> BasicValueEnum<'ctx> {
        match s {
            Scalar::F32 => llvm::const_f32(self.ctx, 0.0),
            Scalar::F64 => llvm::const_f64(self.ctx, 0.0),
            Scalar::Bool => self.ctx.bool_type().const_int(0, false).into(),
            _ => llvm::const_i32(self.ctx, 0),
        }
    }

    /// Alloca in the entry block (inserted before the terminator if
    /// any): an alloca emitted inside a loop body would stack up on
    /// every iteration and overflow the stack.
    fn entry_alloca(&self, ty: impl inkwell::types::BasicType<'ctx>, name: &str) -> PointerValue<'ctx> {
        if let Some(bb) = self.ab.get_insert_block() {
            if let Some(term) = bb.get_terminator() {
                self.ab.position_before(&term);
            }
        }
        self.ab.build_alloca(ty, name).expect(name)
    }

    fn current_fn(&self) -> FunctionValue<'ctx> {
        self.builder
            .get_insert_block()
            .and_then(|bb| bb.get_parent())
            .expect("current_fn")
    }

    // ---- tensor access with boundary -------------------------------------

    fn idx_value(&self, idx: &Idx) -> Result<BasicValueEnum<'ctx>, crate::CodegenError> {
        match idx {
            Idx::Lit(n) => Ok(llvm::const_i64(self.ctx, *n)),
            Idx::Var(v) => {
                if let Some(VarVal::Index(x)) = self.vars.get(v) {
                    return Ok(*x);
                }
                if let Some(d) = self.dim_values.get(v) {
                    return Ok(*d);
                }
                if let Some(VarVal::Scalar(x, s)) = self.vars.get(v) {
                    return Ok(self.cast_to(*x, *s, Scalar::Nat));
                }
                Err(crate::CodegenError(format!("unknown index: {}", v)))
            }
            Idx::Bin(op, a, c) => {
                let ia = self.idx_value(a)?.into_int_value();
                let ic = self.idx_value(c)?.into_int_value();
                let b = self.builder;
                let r = match op {
                    BinOp::Add => b.build_int_add(ia, ic, "idxadd").expect("idxadd"),
                    BinOp::Sub => b.build_int_sub(ia, ic, "idxsub").expect("idxsub"),
                    _ => return Err(crate::CodegenError(format!("unsupported index operator: {}", op.sym()))),
                };
                Ok(r.into())
            }
        }
    }

    fn load_access(
        &self,
        name: &str,
        idxs: &[Idx],
        tensor: &TensorTy,
        base: PointerValue<'ctx>,
        mode: AccessMode,
    ) -> Result<BasicValueEnum<'ctx>, crate::CodegenError> {
        let b = self.builder;
        let i64t = self.ctx.i64_type();
        let rank = tensor.dims.len();
        if idxs.len() > rank {
            return Err(crate::CodegenError(format!("too many indices in '{}'", name)));
        }
        let mut offset: IntValue<'ctx> = i64t.const_int(0, false);
        let mut in_bounds: IntValue<'ctx> = i64t.const_int(1, false);
        let one = i64t.const_int(1, false);
        let zero = i64t.const_int(0, false);
        for (k, idx) in idxs.iter().enumerate() {
            let raw = self.idx_value(idx)?.into_int_value();
            let dk = self.dim_value_int(&tensor.dims[k]);
            // effective index: raw (Exact), clamped (Clamp/ZeroPad)
            let use_idx = match mode {
                AccessMode::Exact => raw,
                AccessMode::Clamp | AccessMode::ZeroPad => {
                    let neg = b.build_int_compare(IPred::SLT, raw, zero, "neg").expect("call");
                    let clamped0 = b.build_select(neg, zero, raw, "max0").expect("max0").into_int_value();
                    let over = b.build_int_compare(IPred::SGE, raw, dk, "over").expect("call");
                    let dk_m1 = b.build_int_sub(dk, one, "dkm1").expect("call");
                    let clamped = b.build_select(over, dk_m1, clamped0, "clamp").expect("clamp").into_int_value();
                    if mode == AccessMode::ZeroPad {
                        let ok = b.build_and(
                            b.build_int_compare(IPred::SLT, raw, dk, "lt_dk").expect("call"),
                            b.build_int_compare(IPred::SGE, raw, zero, "ge_zero").expect("call"),
                            "zpad_ok",
                        ).expect("call");
                        in_bounds = b.build_and(in_bounds, ok, "and_ib").expect("call");
                    }
                    clamped
                }
            };
            offset = b.build_int_mul(offset, dk, "offdk").expect("offdk");
            offset = b.build_int_add(offset, use_idx, "offidx").expect("offidx");
        }
        let elem_ty = llvm::scalar_basic_type(self.ctx, tensor.elem);
        let addr = unsafe {
            b.build_in_bounds_gep(elem_ty, base, &[offset], &format!("{}.gep", name))
        }
        .map_err(|e| crate::CodegenError(format!("gep: {}", e)))?;
        let loaded = b
            .build_load(elem_ty, addr, &format!("{}.load", name))
            .map_err(|e| crate::CodegenError(format!("load: {}", e)))?;
        Ok(match mode {
            AccessMode::ZeroPad => {
                let mask = b.build_int_compare(IPred::NE, in_bounds, zero, "ib_mask").expect("call");
                b.build_select(mask, loaded, self.zero_of(tensor.elem), "zpad_sel").expect("call")
            }
            _ => loaded,
        })
    }

    // ---- expressions --------------------------------------------------------

    pub fn gen_expr(
        &mut self,
        e: &Expr,
        schedule: &AppliedSchedule,
    ) -> Result<(BasicValueEnum<'ctx>, Scalar), crate::CodegenError> {
        match e {
            Expr::Lit(Lit::Int(n)) => Ok((llvm::const_i32(self.ctx, *n as i32), Scalar::I32)),
            Expr::Lit(Lit::Float(f)) => Ok((llvm::const_f64(self.ctx, *f), Scalar::F64)),
            Expr::Lit(Lit::Bool(v)) => Ok((
                self.ctx.bool_type().const_int(*v as u64, false).into(),
                Scalar::Bool,
            )),
            Expr::Var(v) => match self.vars.get(v) {
                Some(VarVal::Index(x)) => Ok((*x, Scalar::Nat)),
                Some(VarVal::Scalar(x, s)) => Ok((*x, *s)),
                Some(VarVal::Tensor(_, _)) => {
                    Err(crate::CodegenError(format!("'{}' is a tensor (index it)", v)))
                }
                None => match self.dim_values.get(v) {
                    Some(d) => Ok((*d, Scalar::Nat)),
                    None => Err(crate::CodegenError(format!("unknown variable '{}'", v))),
                },
            },
            Expr::Index(name, idxs) => {
                let (base, tensor) = match self.vars.get(name) {
                    Some(VarVal::Tensor(p, t)) => (*p, t.clone()),
                    _ => return Err(crate::CodegenError(format!("'{}' is not an indexable tensor", name))),
                };
                let mode = if self.no_clamp {
                    AccessMode::Exact
                } else {
                    match schedule.boundary {
                        Boundary::Clamp => AccessMode::Clamp,
                        Boundary::ZeroPad => AccessMode::ZeroPad,
                    }
                };
                let v = self.load_access(name, idxs, &tensor, base, mode)?;
                Ok((v, tensor.elem))
            }
            Expr::Bin(op, a, c) => {
                let (va, sa) = self.gen_expr(a, schedule)?;
                let (vc, sc) = self.gen_expr(c, schedule)?;
                self.gen_binop(*op, va, sa, vc, sc)
            }
            Expr::Un(UnOp::Not, a) => {
                let (va, sa) = self.gen_expr(a, schedule)?;
                if sa != Scalar::Bool {
                    return Err(crate::CodegenError("!: the operand must be boolean".into()));
                }
                let r = self
                    .builder
                    .build_xor(va.into_int_value(), self.ctx.bool_type().const_int(1, false), "not")
                    .expect("not");
                Ok((r.into(), Scalar::Bool))
            }
            Expr::Un(UnOp::Neg, a) => {
                let (va, sa) = self.gen_expr(a, schedule)?;
                let r: BasicValueEnum<'ctx> = match sa {
                    Scalar::F32 | Scalar::F64 => self
                        .builder
                        .build_float_neg(va.into_float_value(), "fneg")
                        .expect("fneg").into(),
                    _ => self
                        .builder
                        .build_int_sub(self.zero_of(sa).into_int_value(), va.into_int_value(), "ineg")
                        .expect("ineg").into(),
                };
                Ok((r.into(), sa))
            }
            Expr::Cast(s, a) => {
                let (va, sa) = self.gen_expr(a, schedule)?;
                let r = self.cast_to(va, sa, *s);
                Ok((r, *s))
            }
            Expr::Panic(msg) => {
                let g = llvm::global_str(self.builder, self.module, self.ctx, msg, &format!("panic.{}", self.hash(msg)));
                self.builder
                    .build_call(self.ex.panic_fn, &[g.into()], "panic_call")
                    .map_err(|e| crate::CodegenError(format!("panic: {}", e)))?;
                Ok((self.zero_of(Scalar::Bool), Scalar::Bool))
            }
            Expr::Tiles(a, c) => {
                let (va, _) = self.gen_expr(a, schedule)?;
                let (vc, _) = self.gen_expr(c, schedule)?;
                let b = self.builder;
                let i32t = self.ctx.i32_type();
                let va = va.into_int_value();
                let vc = vc.into_int_value();
                let m1 = b.build_int_add(va, i32t.const_int(1, false), "a1").expect("a1");
                let m2 = b.build_int_sub(m1, vc, "am1").expect("am1");
                let r = b.build_int_signed_div(m2, vc, "tiles").expect("tiles");
                Ok((r.into(), Scalar::I32))
            }
            Expr::Sum { body, var, lo, hi } => {
                let (vlo_raw, tlo) = self.gen_expr(lo, schedule)?;
                let (vhi_raw, thi) = self.gen_expr(hi, schedule)?;
                // bounds normalized to i64 (Lit::Int is emitted as i32)
                let vlo = self.cast_to(vlo_raw, tlo, Scalar::Nat).into_int_value();
                let vhi = self.cast_to(vhi_raw, thi, Scalar::Nat).into_int_value();
                let bt = self.expr_scalar_type(body)?;
                let acc_ty = llvm::scalar_basic_type(self.ctx, bt);
                let acc_addr = self.entry_alloca(acc_ty, "sum_acc");
                self.builder
                    .build_store(acc_addr, self.zero_of(bt))
                    .map_err(|e| crate::CodegenError(format!("store: {}", e)))?;
                self.sum_loop(var, vlo, vhi, body, acc_addr, bt, schedule)?;
                let acc = self
                    .builder
                    .build_load(acc_ty, acc_addr, "sum_load")
                    .map_err(|e| crate::CodegenError(format!("load: {}", e)))?;
                Ok((acc, bt))
            }
            Expr::Call(name, args) => {
                let ptr = self.gen_call_ptr(name, args, schedule)?;
                let ret = self
                    .all_kernels
                    .get(name)
                    .map(|k| k.ret.clone())
                    .ok_or_else(|| crate::CodegenError(format!("unknown kernel '{}'", name)))?;
                Ok((ptr.into(), ret.elem))
            }
        }
    }

    fn hash(&self, s: &str) -> u64 {
        let mut h: u64 = 0xcbf29ce484222325;
        for b in s.bytes() {
            h ^= b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
        h
    }

    fn expr_scalar_type(&self, e: &Expr) -> Result<Scalar, crate::CodegenError> {
        match e {
            Expr::Lit(Lit::Int(_)) => Ok(Scalar::I32),
            Expr::Lit(Lit::Float(_)) => Ok(Scalar::F64),
            Expr::Lit(Lit::Bool(_)) => Ok(Scalar::Bool),
            Expr::Var(v) => match self.vars.get(v) {
                Some(VarVal::Scalar(_, s)) => Ok(*s),
                Some(VarVal::Index(_)) => Ok(Scalar::Nat),
                Some(VarVal::Tensor(_, _)) => {
                    Err(crate::CodegenError(format!("'{}' is a tensor (index it)", v)))
                }
                None => {
                    if self.dim_values.contains_key(v) {
                        Ok(Scalar::Nat)
                    } else {
                        Err(crate::CodegenError(format!("unknown variable '{}'", v)))
                    }
                }
            },
            Expr::Index(name, _) => match self.vars.get(name) {
                Some(VarVal::Tensor(_, t)) => Ok(t.elem),
                _ => Err(crate::CodegenError(format!("unknown tensor '{}'", name))),
            },
            Expr::Cast(s, _) => Ok(*s),
            Expr::Panic(_) => Ok(Scalar::Bool),
            Expr::Tiles(_, _) => Ok(Scalar::I32),
            Expr::Sum { body, .. } => self.expr_scalar_type(body),
            Expr::Call(name, _) => self
                .all_kernels
                .get(name)
                .map(|k| k.ret.elem)
                .ok_or_else(|| crate::CodegenError(format!("unknown kernel '{}'", name))),
            Expr::Bin(op, a, c) => match op {
                BinOp::And | BinOp::Or | BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le
                | BinOp::Gt | BinOp::Ge => Ok(Scalar::Bool),
                _ => {
                    let sa = self.expr_scalar_type(a)?;
                    let sc = self.expr_scalar_type(c)?;
                    let f = |s: Scalar| matches!(s, Scalar::F32 | Scalar::F64);
                    if f(sa) || f(sc) {
                        if sa == Scalar::F32 || sc == Scalar::F32 {
                            Ok(Scalar::F32)
                        } else {
                            Ok(Scalar::F64)
                        }
                    } else if sa == Scalar::Usize || sc == Scalar::Usize {
                        Ok(Scalar::Usize)
                    } else {
                        Ok(Scalar::I32)
                    }
                }
            },
            Expr::Un(_, a) => self.expr_scalar_type(a),
        }
    }

    fn sum_loop(
        &mut self,
        var: &str,
        lo: IntValue<'ctx>,
        hi: IntValue<'ctx>,
        body: &Expr,
        acc_addr: PointerValue<'ctx>,
        acc_ty: Scalar,
        schedule: &AppliedSchedule,
    ) -> Result<(), crate::CodegenError> {
        let b = self.builder;
        let i64t = self.ctx.i64_type();
        let k_addr = self.entry_alloca(i64t, "k_addr");
        b.build_store(k_addr, lo).map_err(|e| crate::CodegenError(format!("store: {}", e)))?;
        let cur_fn = self.current_fn();
        let cond_bb = self.ctx.append_basic_block(cur_fn, "sum_cond");
        let body_bb = self.ctx.append_basic_block(cur_fn, "sum_body");
        let end_bb = self.ctx.append_basic_block(cur_fn, "sum_end");
        b.build_unconditional_branch(cond_bb).expect("call");
        b.position_at_end(cond_bb);
        let k = b.build_load(i64t, k_addr, "k").map_err(|e| crate::CodegenError(format!("load: {}", e)))?;
        let cont = b.build_int_compare(IPred::SLT, k.into_int_value(), hi, "cont").expect("call");
        b.build_conditional_branch(cont, body_bb, end_bb).expect("call");
        b.position_at_end(body_bb);
        self.vars.insert(var.to_string(), VarVal::Index(k));
        let (v, t) = self.gen_expr(body, schedule)?;
        let vt = self.cast_to(v, t, acc_ty);
        let acc_ty_llvm = llvm::scalar_basic_type(self.ctx, acc_ty);
        let acc = b.build_load(acc_ty_llvm, acc_addr, "acc").map_err(|e| crate::CodegenError(format!("load: {}", e)))?;
        let next = self.bin_arith(BinOp::Add, acc, acc_ty, vt, acc_ty)?;
        b.build_store(acc_addr, next).map_err(|e| crate::CodegenError(format!("store: {}", e)))?;
        self.vars.remove(var);
        let kn = b.build_int_add(k.into_int_value(), i64t.const_int(1, false), "k1").expect("k1");
        b.build_store(k_addr, kn).map_err(|e| crate::CodegenError(format!("store: {}", e)))?;
        b.build_unconditional_branch(cond_bb).expect("call");
        b.position_at_end(end_bb);
        Ok(())
    }

    fn bin_arith(
        &self,
        op: BinOp,
        va: BasicValueEnum<'ctx>,
        sa: Scalar,
        vc: BasicValueEnum<'ctx>,
        sc: Scalar,
    ) -> Result<BasicValueEnum<'ctx>, crate::CodegenError> {
        let b = self.builder;
        let f = |s: Scalar| matches!(s, Scalar::F32 | Scalar::F64);
        let t = common_type(sa, sc);
        let a = self.cast_to(va, sa, t);
        let c = self.cast_to(vc, sc, t);
        let r = match t {
            Scalar::F32 | Scalar::F64 => {
                let (a, c) = (a.into_float_value(), c.into_float_value());
                let r = match op {
                    BinOp::Add => b.build_float_add(a, c, "fadd").expect("call"),
                    BinOp::Sub => b.build_float_sub(a, c, "fsub").expect("call"),
                    BinOp::Mul => b.build_float_mul(a, c, "fmul").expect("call"),
                    BinOp::Div => b.build_float_div(a, c, "fdiv").expect("call"),
                    _ => return Err(crate::CodegenError(format!("unsupported float operation: {}", op.sym()))),
                };
                r.into()
            }
            _ => {
                let (a, c) = (a.into_int_value(), c.into_int_value());
                let r = match op {
                    BinOp::Add => b.build_int_add(a, c, "iadd").expect("call"),
                    BinOp::Sub => b.build_int_sub(a, c, "isub").expect("call"),
                    BinOp::Mul => b.build_int_mul(a, c, "imul").expect("call"),
                    BinOp::Div => b.build_int_signed_div(a, c, "sdiv").expect("call"),
                    BinOp::Mod => b.build_int_signed_rem(a, c, "srem").expect("call"),
                    _ => return Err(crate::CodegenError(format!("unsupported integer operation: {}", op.sym()))),
                };
                r.into()
            }
        };
        Ok(r)
    }

    fn gen_binop(
        &mut self,
        op: BinOp,
        va: BasicValueEnum<'ctx>,
        sa: Scalar,
        vc: BasicValueEnum<'ctx>,
        sc: Scalar,
    ) -> Result<(BasicValueEnum<'ctx>, Scalar), crate::CodegenError> {
        let b = self.builder;
        match op {
            BinOp::And | BinOp::Or => {
                if sa != Scalar::Bool || sc != Scalar::Bool {
                    return Err(crate::CodegenError(format!("expected &&/||, found: {}", op.sym())));
                }
                let r = match op {
                    BinOp::And => b.build_and(va.into_int_value(), vc.into_int_value(), "and").expect("call"),
                    _ => b.build_or(va.into_int_value(), vc.into_int_value(), "or").expect("call"),
                };
                Ok((r.into(), Scalar::Bool))
            }
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
                let t = common_type(sa, sc);
                let a = self.cast_to(va, sa, t);
                let c = self.cast_to(vc, sc, t);
                let f = |s: Scalar| matches!(s, Scalar::F32 | Scalar::F64);
                let r = if f(t) {
                    let (a, c) = (a.into_float_value(), c.into_float_value());
                    let p = match op {
                        BinOp::Eq => FPred::OEQ,
                        BinOp::Ne => FPred::UNE,
                        BinOp::Lt => FPred::OLT,
                        BinOp::Le => FPred::OLE,
                        BinOp::Gt => FPred::OGT,
                        _ => FPred::OGE,
                    };
                    b.build_float_compare(p, a, c, "fcmp").expect("fcmp")
                } else {
                    let (a, c) = (a.into_int_value(), c.into_int_value());
                    let p = match op {
                        BinOp::Eq => IPred::EQ,
                        BinOp::Ne => IPred::NE,
                        BinOp::Lt => IPred::SLT,
                        BinOp::Le => IPred::SLE,
                        BinOp::Gt => IPred::SGT,
                        _ => IPred::SGE,
                    };
                    b.build_int_compare(p, a, c, "icmp").expect("call")
                };
                Ok((r.into(), Scalar::Bool))
            }
            _ => {
                let t = common_type(sa, sc);
                let r = self.bin_arith(op, va, sa, vc, sc)?;
                Ok((r, t))
            }
        }
    }

    fn gen_call_ptr(
        &mut self,
        name: &str,
        args: &[Expr],
        schedule: &AppliedSchedule,
    ) -> Result<PointerValue<'ctx>, crate::CodegenError> {
        let callee = self
            .module
            .get_function(&format!("tessel_kernel_{}_range", name))
            .or_else(|| self.module.get_function(&format!("tessel_naive_{}", name)))
            .ok_or_else(|| {
                crate::CodegenError(format!(
                    "kernel '{}' not found for the call (scheduled or naive)",
                    name
                ))
            })?;
        let callee_ir = self
            .all_kernels
            .get(name)
            .ok_or_else(|| crate::CodegenError(format!("unknown kernel '{}'", name)))?
            .clone();
        let bytes = self.total_bytes(&callee_ir.ret);
        let out_ptr = self.alloc_buf(bytes, "call_out")?;
        let mut cargs: Vec<BasicMetadata<'ctx>> = Vec::new();
        cargs.push(out_ptr.into());
        for a in args {
            match a {
                Expr::Var(v) => match self.vars.get(v) {
                    Some(VarVal::Tensor(p, _)) => cargs.push((*p).into()),
                    _ => {
                        return Err(crate::CodegenError(format!(
                            "argument '{}' is not a tensor",
                            v
                        )))
                    }
                },
                _ => {
                    return Err(crate::CodegenError(
                        "call arguments must be tensor variables".into(),
                    ))
                }
            }
        }
        for w in &callee_ir.where_vars {
            let d = *self
                .dim_values
                .get(w)
                .ok_or_else(|| crate::CodegenError(format!("unknown dimension '{}'", w)))?;
            cargs.push(d.into());
        }
        let d0 = *self
            .dim_values
            .get(&callee_ir.where_vars[0])
            .ok_or_else(|| crate::CodegenError(format!("unknown dimension '{}'", callee_ir.where_vars[0])))?;
        cargs.push(llvm::const_i64(self.ctx, 0).into());
        cargs.push(d0.into());
        self.builder
            .build_call(callee, &cargs, "call")
            .map_err(|e| crate::CodegenError(format!("call: {}", e)))?;
        Ok(out_ptr)
    }

    fn total_bytes(&self, t: &TensorTy) -> BasicValueEnum<'ctx> {
        let mut n = llvm::const_i64(self.ctx, llvm::elem_size(t.elem)).into_int_value();
        for d in &t.dims {
            let dv = self.dim_value_int(d);
            n = self.builder.build_int_mul(n, dv, "nbd").expect("nbd");
        }
        n.into()
    }

    fn alloc_buf(&self, bytes: BasicValueEnum<'ctx>, name: &str) -> Result<PointerValue<'ctx>, crate::CodegenError> {
        let r = self
            .builder
            .build_call(self.ex.malloc, &[bytes.into()], name)
            .map_err(|e| crate::CodegenError(format!("e: {}", e)))?;
        let v = r.try_as_basic_value().basic().ok_or_else(|| {
            crate::CodegenError("malloc failed".into())
        })?;
        Ok(v.into_pointer_value())
    }

    // ---- statements --------------------------------------------------------

    pub fn gen_stmts(
        &mut self,
        stmts: &[Stmt],
        schedule: &AppliedSchedule,
    ) -> Result<(), crate::CodegenError> {
        for s in stmts {
            self.gen_stmt(s, schedule)?;
        }
        Ok(())
    }

    /// out[i, j] = expr: compute + store into the output tensor.
    fn gen_out(&mut self, idxs: &[Idx], e: &Expr, schedule: &AppliedSchedule) -> Result<(), crate::CodegenError> {
        let (out_ptr, ret) = match self.vars.get("out") {
            Some(VarVal::Tensor(p, t)) => (*p, t.clone()),
            _ => return Err(crate::CodegenError("tensor 'out' not found".into())),
        };
        let rank = ret.dims.len();
        if idxs.len() != rank {
            return Err(crate::CodegenError(format!(
                "'out': {} indices for rank {}",
                idxs.len(),
                rank
            )));
        }
        let (v, t) = self.gen_expr(e, schedule)?;
        let val = self.cast_to(v, t, ret.elem);
        let b = self.builder;
        let i64t = self.ctx.i64_type();
        let mut offset: IntValue<'ctx> = i64t.const_int(0, false);
        for (k, idx) in idxs.iter().enumerate() {
            let iv = self.idx_value(idx)?.into_int_value();
            let dk = self.dim_value_int(&ret.dims[k]);
            offset = b.build_int_mul(offset, dk, "outdk").expect("outdk");
            offset = b.build_int_add(offset, iv, "outidx").expect("outidx");
        }
        let elem_ty = llvm::scalar_basic_type(self.ctx, ret.elem);
        let addr = unsafe { b.build_in_bounds_gep(elem_ty, out_ptr, &[offset], "out_gep") }
            .map_err(|e| crate::CodegenError(format!("gep: {}", e)))?;
        b.build_store(addr, val).map_err(|e| crate::CodegenError(format!("store: {}", e)))?;
        Ok(())
    }

    fn gen_stmt(&mut self, s: &Stmt, schedule: &AppliedSchedule) -> Result<(), crate::CodegenError> {
        match s {
            Stmt::While(_, _) => Ok(()),
            Stmt::Out(idxs, e) => self.gen_out(idxs, e, schedule),
            Stmt::While(_, _) => Ok(()),
            Stmt::Let(x, e) => {
                if let Expr::Call(name, args) = e {
                    let ptr = self.gen_call_ptr(name, args, schedule)?;
                    let t = self
                        .all_kernels
                        .get(name)
                        .map(|k| k.ret.clone())
                        .ok_or_else(|| crate::CodegenError(format!("unknown kernel '{}'", name)))?;
                    self.vars.insert(x.clone(), VarVal::Tensor(ptr, t));
                    Ok(())
                } else {
                    let (v, t) = self.gen_expr(e, schedule)?;
                    self.vars.insert(x.clone(), VarVal::Scalar(v, t));
                    Ok(())
                }
            }
            Stmt::If(c, a, b) => {
                let (vc, sc) = self.gen_expr(c, schedule)?;
                if sc != Scalar::Bool {
                    return Err(crate::CodegenError("if condition must be boolean".into()));
                }
                let cur_fn = self.current_fn();
                let then_bb = self.ctx.append_basic_block(cur_fn, "if_then");
                let else_bb = self.ctx.append_basic_block(cur_fn, "if_else");
                let end_bb = self.ctx.append_basic_block(cur_fn, "if_end");
                self.builder
                    .build_conditional_branch(vc.into_int_value(), then_bb, else_bb).expect("call");
                self.builder.position_at_end(then_bb);
                self.gen_stmts(a, schedule)?;
                self.builder.build_unconditional_branch(end_bb).expect("call");
                self.builder.position_at_end(else_bb);
                self.gen_stmts(b, schedule)?;
                self.builder.build_unconditional_branch(end_bb).expect("call");
                self.builder.position_at_end(end_bb);
                Ok(())
            }
        }
    }
}

fn common_type(a: Scalar, c: Scalar) -> Scalar {
    let f = |s: Scalar| matches!(s, Scalar::F32 | Scalar::F64);
    if f(a) || f(c) {
        if a == Scalar::F32 || c == Scalar::F32 {
            Scalar::F32
        } else {
            Scalar::F64
        }
    } else if a == Scalar::Usize || c == Scalar::Usize {
        Scalar::Usize
    } else {
        Scalar::I32
    }
}

// ---- loops and functions ---------------------------------------------------

/// Generates the full body of a kernel: loop nest over the output
/// indices (order + tiles), then the body statements.
#[allow(clippy::too_many_arguments)]
pub fn gen_kernel_body<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    module: &Module<'ctx>,
    ex: &Externs<'ctx>,
    kernel: &Kernel,
    schedule: &AppliedSchedule,
    tile_plan: &TilePlan,
    order_perm: &[usize],
    fn_value: FunctionValue<'ctx>,
    all_kernels: &HashMap<String, Kernel>,
    with_schedule: bool,
) -> Result<(), crate::CodegenError> {
    let rank = kernel.ret.dims.len();
    // inkwell 0.11: the builder must be positioned before any build
    let entry = ctx.append_basic_block(fn_value, "entry");
    builder.position_at_end(entry);
    let ab = ctx.create_builder();
    ab.position_at_end(entry);
    let mut gen = KernelGen::new(ctx, builder, &ab, module, ex, kernel, all_kernels, fn_value);

    // output tensor: first argument
    let out_ptr = fn_value.get_first_param().expect("out_ptr").into_pointer_value();
    gen.vars.insert("out".into(), VarVal::Tensor(out_ptr, kernel.ret.clone()));

    // loop nest: position p in order_perm -> dimension d
    let dims: Vec<BasicValueEnum<'ctx>> =
        kernel.ret.dims.iter().map(|d| gen.dim_value(d)).collect();

    // index variables of the primary output
    let out_idx_vars = primary_out_vars(&kernel.body, rank)?;

    let base = 1 + kernel.params.len() + kernel.where_vars.len();
    let lo = fn_value.get_nth_param(base as u32).expect("lo").into_int_value();
    let hi = fn_value.get_nth_param((base + 1) as u32).expect("hi").into_int_value();

    let devs = boundary_deviations(kernel, &out_idx_vars, rank);
    build_nest(
        ctx, builder, &mut gen, schedule, tile_plan, order_perm, &dims, &out_idx_vars,
        &devs, lo, hi, 0, with_schedule, false,
    )?;
    builder.build_return(None).map_err(|e| crate::CodegenError(format!("ret: {}", e)))?;
    Ok(())
}

fn primary_out_vars(body: &[Stmt], rank: usize) -> Result<Vec<String>, crate::CodegenError> {
    fn find(stmts: &[Stmt], rank: usize) -> Option<Vec<String>> {
        for s in stmts {
            match s {
                Stmt::While(_, _) => {}
                Stmt::Out(idxs, _) => {
                    let mut names = Vec::new();
                    for i in idxs {
                        match i {
                            Idx::Var(v) => names.push(v.clone()),
                            _ => return None,
                        }
                    }
                    if names.len() == rank {
                        return Some(names);
                    }
                }
                Stmt::Let(_, _) => {}
                Stmt::If(_, a, b) => {
                    if let Some(n) = find(a, rank) {
                        return Some(n);
                    }
                    if let Some(n) = find(b, rank) {
                        return Some(n);
                    }
                }
            }
        }
        None
    }
    find(body, rank).ok_or_else(|| {
        crate::CodegenError("no 'out' output with all-variable indices".into())
    })
}

/// Builds the loop nest recursively; at the bottom, generates the body.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn build_nest<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    gen: &mut KernelGen<'_, 'ctx>,
    schedule: &AppliedSchedule,
    tile_plan: &TilePlan,
    order_perm: &[usize],
    dims: &[BasicValueEnum<'ctx>],
    out_idx_vars: &[String],
    devs: &[Option<(i64, i64)>],
    lo: IntValue<'ctx>,
    hi: IntValue<'ctx>,
    depth: usize,
    with_schedule: bool,
    interior: bool,
) -> Result<(), crate::CodegenError> {
    if depth == order_perm.len() {
        // at the bottom of the nest: index variables are bound by the loops
        gen.no_clamp = interior;
        let body = gen.kernel.body.clone();
        gen.gen_stmts(&body, schedule)?;
        gen.no_clamp = false;
        return Ok(());
    }
    let d = order_perm[depth];
    let b = builder;
    let i64t = ctx.i64_type();

    // dimension range: [lo, hi) for the outermost loop
    let (start, end) = if depth == 0 { (lo, hi) } else {
        (i64t.const_int(0, false), dims[d].into_int_value())
    };

    // interior/edges specialization (boundary clamp only): if some
    // accesses may overshoot by (dlo, dhi) on this dimension, split
    // [start, end) into 3 sections; only the central section is exact.
    let mut sections: Vec<(IntValue<'ctx>, IntValue<'ctx>, bool)> = vec![(start, end, interior)];
    if with_schedule && schedule.boundary == Boundary::Clamp {
        if let Some((dlo, dhi)) = devs[d] {
            if dlo < 0 || dhi > 0 {
                // dlo <= 0: the interior starts at start + |dlo|
                let mid_lo = b
                    .build_int_add(start, i64t.const_int((-(dlo)) as u64, false), "int_lo")
                    .expect("int_lo");
                let mid_hi = b
                    .build_int_sub(end, i64t.const_int(dhi as u64, false), "int_hi")
                    .expect("int_hi");
                // the center is interior only if the current path already is
                sections = vec![
                    (start, mid_lo, false),
                    (mid_lo, mid_hi, interior),
                    (mid_hi, end, false),
                ];
            }
        }
    }

    if sections.len() == 1 {
        let (s, e, flag) = sections[0];
        return emit_dim_loop(ctx, builder, gen, schedule, tile_plan, order_perm, dims, out_idx_vars, devs, lo, hi, s, e, depth, with_schedule, flag);
    }

    // several sections: runtime guards `s < e`, exclusive execution
    let cur_fn = builder
        .get_insert_block()
        .and_then(|bb| bb.get_parent())
        .expect("nest_fn");
    let join_bb = ctx.append_basic_block(cur_fn, "nest_join");
    let mut from_bb = builder.get_insert_block().expect("nest_from");
    let n = sections.len();
    for (i, (s, e, flag)) in sections.iter().enumerate() {
        builder.position_at_end(from_bb);
        let guard = b
            .build_int_compare(IPred::SLT, *s, *e, "sec_ok")
            .expect("sec_ok");
        let sec_bb = ctx.append_basic_block(cur_fn, "nest_sec");
        let next_bb = if i + 1 < n { ctx.append_basic_block(cur_fn, "nest_next") } else { join_bb };
        b.build_conditional_branch(guard, sec_bb, next_bb).expect("sec_br");
        builder.position_at_end(sec_bb);
        emit_dim_loop(ctx, builder, gen, schedule, tile_plan, order_perm, dims, out_idx_vars, devs, lo, hi, *s, *e, depth, with_schedule, *flag)?;
        b.build_unconditional_branch(next_bb).expect("sec_join");
        from_bb = next_bb;
    }
    builder.position_at_end(join_bb);
    Ok(())
}

/// Emits the (tiled or scalar) loop of one dimension for a given range.
#[allow(clippy::too_many_arguments)]
fn emit_dim_loop<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    gen: &mut KernelGen<'_, 'ctx>,
    schedule: &AppliedSchedule,
    tile_plan: &TilePlan,
    order_perm: &[usize],
    dims: &[BasicValueEnum<'ctx>],
    out_idx_vars: &[String],
    devs: &[Option<(i64, i64)>],
    olo: IntValue<'ctx>,
    ohi: IntValue<'ctx>,
    start: IntValue<'ctx>,
    end: IntValue<'ctx>,
    depth: usize,
    with_schedule: bool,
    interior: bool,
) -> Result<(), crate::CodegenError> {
    let d = order_perm[depth];
    let b = builder;
    let i64t = ctx.i64_type();
    let one = i64t.const_int(1, false);

    let var_name = out_idx_vars
        .get(d)
        .cloned()
        .unwrap_or_else(|| format!("i{}", d));

    // unroll of the innermost loop when its size is a small
    // constant (e.g. channels dimension = 3): indices become
    // constants, offsets shrink, the parent loop gets lighter.
    if depth + 1 == order_perm.len() {
        if let Some(n) = end.get_zero_extended_constant() {
            if n >= 1 && n <= 16 {
                for cc in 0..n {
                    gen.vars.insert(
                        var_name.clone(),
                        VarVal::Index(llvm::const_i64(ctx, cc as i64)),
                    );
                    build_nest(ctx, builder, gen, schedule, tile_plan, order_perm, dims, out_idx_vars, devs, olo, ohi, depth + 1, with_schedule, interior)?;
                }
                gen.vars.remove(&var_name);
                return Ok(());
            }
        }
    }

    if with_schedule && (d as usize) < tile_plan.rank() {
        // tile loop: t in [start, end) step T; then i in [t, min(t+T, end))
        let t_size = i64t.const_int(tile_plan.sizes[d] as u64, false);
        let t_addr = gen.entry_alloca(i64t, "t_addr");
        b.build_store(t_addr, start).expect("store_t");
        let cur_fn = gen.current_fn();
        let tcond = ctx.append_basic_block(cur_fn, "tile_cond");
        let tbody = ctx.append_basic_block(cur_fn, "tile_body");
        let tend = ctx.append_basic_block(cur_fn, "tile_end");
        b.build_unconditional_branch(tcond).expect("call");
        b.position_at_end(tcond);
        let t = b.build_load(i64t, t_addr, "t").expect("load");
        let cont = b.build_int_compare(IPred::SLT, t.into_int_value(), end, "tcont").expect("call");
        b.build_conditional_branch(cont, tbody, tend).expect("call");
        b.position_at_end(tbody);
        // inner loop [t, min(t+T, end))
        let i_addr = gen.entry_alloca(i64t, "i_addr");
        b.build_store(i_addr, t).expect("store_i");
        let icond = ctx.append_basic_block(cur_fn, "tilei_cond");
        let ibody = ctx.append_basic_block(cur_fn, "tilei_body");
        let iend = ctx.append_basic_block(cur_fn, "tilei_end");
        b.build_unconditional_branch(icond).expect("call");
        b.position_at_end(icond);
        let i = b.build_load(i64t, i_addr, "i").expect("load");
        let t_end = b.build_int_add(t.into_int_value(), t_size, "t_end").expect("call");
        let capped = b.build_select(
            b.build_int_compare(IPred::SGT, t_end, end, "over").expect("call"),
            end,
            t_end,
            "min_end",
        ).expect("call")
        .into_int_value();
        let cont = b.build_int_compare(IPred::SLT, i.into_int_value(), capped, "icont").expect("call");
        b.build_conditional_branch(cont, ibody, iend).expect("call");
        b.position_at_end(ibody);
        gen.vars.insert(var_name.clone(), VarVal::Index(i));
        build_nest(ctx, builder, gen, schedule, tile_plan, order_perm, dims, out_idx_vars, devs, olo, ohi, depth + 1, with_schedule, interior)?;
        let i_next = b.build_int_add(i.into_int_value(), one, "i_next").expect("call");
        b.build_store(i_addr, i_next).expect("store_i");
        let latch = b.build_unconditional_branch(icond).expect("branch");
        if depth + 1 == order_perm.len() && schedule.vectorize.enabled()
            && vectorize_applies(end, schedule)
        {
            attach_vectorize_md(ctx, latch, schedule);
        }
        b.position_at_end(iend);
        let t_next = b.build_int_add(t.into_int_value(), t_size, "t_next").expect("call");
        b.build_store(t_addr, t_next).expect("store_t");
        b.build_unconditional_branch(tcond).expect("call");
        b.position_at_end(tend);
        Ok(())
    } else {
        // scalar loop: i in [start, end)
        let i_addr = gen.entry_alloca(i64t, "i_addr");
        b.build_store(i_addr, start).expect("store_i");
        let cur_fn = gen.current_fn();
        let icond = ctx.append_basic_block(cur_fn, "loop_cond");
        let ibody = ctx.append_basic_block(cur_fn, "loop_body");
        let iend = ctx.append_basic_block(cur_fn, "loop_end");
        b.build_unconditional_branch(icond).expect("call");
        b.position_at_end(icond);
        let i = b.build_load(i64t, i_addr, "i").expect("load");
        let cont = b.build_int_compare(IPred::SLT, i.into_int_value(), end, "cont").expect("call");
        b.build_conditional_branch(cont, ibody, iend).expect("call");
        b.position_at_end(ibody);
        gen.vars.insert(var_name.clone(), VarVal::Index(i));
        build_nest(ctx, builder, gen, schedule, tile_plan, order_perm, dims, out_idx_vars, devs, olo, ohi, depth + 1, with_schedule, interior)?;
        let i_next = b.build_int_add(i.into_int_value(), one, "i_next").expect("i_next");
        b.build_store(i_addr, i_next).expect("store_i");
        let latch = b.build_unconditional_branch(icond).expect("e");
        if depth + 1 == order_perm.len() && schedule.vectorize.enabled()
            && vectorize_applies(end, schedule)
        {
            attach_vectorize_md(ctx, latch, schedule);
        }
        b.position_at_end(iend);
        Ok(())
    }
}

/// The vectorization metadata only makes sense if the inner loop bound
/// is unknown or large enough: on a literal dimension smaller than the
/// width (e.g. channels = 3), it forces runtime checks that cost more
/// than they gain.
fn vectorize_applies(end: IntValue<'_>, schedule: &AppliedSchedule) -> bool {
    match end.get_zero_extended_constant() {
        Some(c) => (c as i64) >= schedule.vectorize.width as i64,
        None => true,
    }
}

/// Maximal overshoot (low, high) per output dimension, inferred from
/// the tensor accesses of the body. `None` = undetermined (no specialization).
fn boundary_deviations(
    kernel: &Kernel,
    out_idx_vars: &[String],
    rank: usize,
) -> Vec<Option<(i64, i64)>> {
    let mut dev: Vec<Option<(i64, i64)>> = vec![Some((0, 0)); rank];
    let ret_dims = &kernel.ret.dims;
    fn idx_dev(idx: &Idx, out_var: &str) -> Option<(i64, i64)> {
        match idx {
            Idx::Var(x) if x == out_var => Some((0, 0)),
            Idx::Bin(op, a, b) => match (op, a.as_ref(), b.as_ref()) {
                (BinOp::Add, Idx::Var(x), Idx::Lit(n)) if x == out_var => Some((0, *n)),
                (BinOp::Sub, Idx::Var(x), Idx::Lit(n)) if x == out_var => Some((-(*n), 0)),
                _ => None,
            },
            _ => None,
        }
    }
    fn walk(e: &Expr, kernel: &Kernel, out_idx_vars: &[String], ret_dims: &[Dim], dev: &mut Vec<Option<(i64, i64)>>) {
        let params: HashMap<&str, &TensorTy> = kernel
            .params
            .iter()
            .map(|(n, pt)| (n.as_str(), pt.tensor()))
            .collect();
        match e {
            Expr::Index(name, idxs) => {
                if let Some(t) = params.get(name.as_str()) {
                    for (kk, idx) in idxs.iter().enumerate() {
                        if let Some(Dim::Var(w)) = t.dims.get(kk) {
                            for d in 0..ret_dims.len() {
                                if ret_dims[d] == Dim::Var(w.clone()) {
                                    let out_var = out_idx_vars.get(d).map(|s| s.as_str()).unwrap_or("");
                                    if let Some((lo, hi)) = idx_dev(idx, out_var) {
                                        if let Some((cl, ch)) = dev[d] {
                                            dev[d] = Some((cl.min(lo), ch.max(hi)));
                                        }
                                    } else {
                                        dev[d] = None;
                                    }
                                }
                            }
                        }
                    }
                }
            }
            Expr::Bin(_, a, b) => { walk(a, kernel, out_idx_vars, ret_dims, dev); walk(b, kernel, out_idx_vars, ret_dims, dev); }
            Expr::Un(_, a) => walk(a, kernel, out_idx_vars, ret_dims, dev),
            Expr::Cast(_, a) => walk(a, kernel, out_idx_vars, ret_dims, dev),
            Expr::Tiles(a, b) => { walk(a, kernel, out_idx_vars, ret_dims, dev); walk(b, kernel, out_idx_vars, ret_dims, dev); }
            Expr::Sum { body, .. } => walk(body, kernel, out_idx_vars, ret_dims, dev),
            _ => {}
        }
    }
    for s in &kernel.body {
        match s {
            Stmt::While(_, _) => {}
            Stmt::Out(_, e) => walk(e, kernel, out_idx_vars, ret_dims, &mut dev),
            Stmt::Let(_, e) => walk(e, kernel, out_idx_vars, ret_dims, &mut dev),
            Stmt::If(c, a, b) => {
                walk(c, kernel, out_idx_vars, ret_dims, &mut dev);
                for st in a { match st { Stmt::While(_, _) => {}, Stmt::Out(_, e) => walk(e, kernel, out_idx_vars, ret_dims, &mut dev), Stmt::Let(_, e) => walk(e, kernel, out_idx_vars, ret_dims, &mut dev), Stmt::If(_, _, _) => {} } }
                for st in b { match st { Stmt::While(_, _) => {}, Stmt::Out(_, e) => walk(e, kernel, out_idx_vars, ret_dims, &mut dev), Stmt::Let(_, e) => walk(e, kernel, out_idx_vars, ret_dims, &mut dev), Stmt::If(_, _, _) => {} } }
            }
        }
    }
    dev
}

/// Vectorization metadata on the latch of the innermost loop.
fn attach_vectorize_md<'ctx>(
    ctx: &'ctx Context,
    term: inkwell::values::InstructionValue<'ctx>,
    schedule: &AppliedSchedule,
) {
    let width_node = ctx.metadata_node(&[
        ctx.metadata_string("llvm.loop.vectorize.width").into(),
        ctx.i32_type().const_int(schedule.vectorize.width as u64, false).into(),
    ]);
    let enable_node = ctx.metadata_node(&[
        ctx.metadata_string("llvm.loop.vectorize.enable").into(),
        ctx.bool_type().const_int(1, false).into(),
    ]);
    let loop_md = ctx.metadata_node(&[width_node.into(), enable_node.into()]);
    let _ = term.set_metadata(loop_md, ctx.get_kind_id("llvm.loop"));
}