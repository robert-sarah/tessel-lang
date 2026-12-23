//! Minimal WebAssembly emitter (Phase 4/5): pure scalar fns.
//!
//! Emits a wasm32 binary directly from the tir v0.2 (without LLVM):
//! i32/f32/f64 arithmetic, comparisons, if/else in value position,
//! while, let mut, `as` casts, calls (recursion included). Exports one
//! or more fns by name. Phase 5: f32/f64/bool/u8 types (not just i32).

use tessel_ir::{Module, TExpr, TStmt, TirFn, TirTy};

// ---- wasm types --------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum WTy {
    I32,
    F32,
    F64,
}

impl WTy {
    fn enc(self) -> u8 {
        match self {
            WTy::I32 => 0x7F,
            WTy::F32 => 0x7D,
            WTy::F64 => 0x7C,
        }
    }
}

fn wasm_ty(t: &TirTy) -> Result<WTy, String> {
    match t {
        TirTy::I32 | TirTy::Bool | TirTy::U8 => Ok(WTy::I32),
        TirTy::F32 => Ok(WTy::F32),
        TirTy::F64 => Ok(WTy::F64),
        other => Err(format!("wasm: unsupported type {:?}", other)),
    }
}

// ---- LEB128 encoding / sections -----------------------------------------------

fn uleb(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            break;
        }
        out.push(b | 0x80);
    }
}

fn sleb(mut v: i64, out: &mut Vec<u8>) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        let sign = b & 0x40 != 0;
        if (v == 0 && !sign) || (v == -1 && sign) {
            out.push(b);
            break;
        }
        out.push(b | 0x80);
    }
}

fn section(id: u8, payload: &[u8], out: &mut Vec<u8>) {
    out.push(id);
    uleb(payload.len() as u64, out);
    out.extend_from_slice(payload);
}

// ---- fn context -----------------------------------------------------------

struct FnCtx {
    /// name -> (local index, type)
    locals: std::collections::HashMap<String, (u32, WTy)>,
    /// name -> (fn index, return type)
    fns: std::collections::HashMap<String, (u32, Option<WTy>)>,
    /// name -> parameter types (to type the call arguments)
    arg_types: std::collections::HashMap<String, Vec<WTy>>,
    /// return type of the current fn
    ret: Option<WTy>,
}

fn parse_ty_name(name: &str) -> Result<WTy, String> {
    match name {
        "i32" | "usize" | "u8" | "bool" | "u32" | "i64" => Ok(WTy::I32),
        "f32" => Ok(WTy::F32),
        "f64" => Ok(WTy::F64),
        other => Err(format!("wasm: unsupported type `{}`", other)),
    }
}

/// inferred type of a tir expression
fn type_of(e: &TExpr, ctx: &FnCtx) -> Result<WTy, String> {
    match e {
        TExpr::Int(_) => Ok(WTy::I32),
        TExpr::Flt(_) => Ok(WTy::F64),
        TExpr::Var(x) => ctx
            .locals
            .get(x)
            .map(|(_, t)| *t)
            .ok_or_else(|| format!("wasm: unknown variable `{}`", x)),
        TExpr::Bin(_, a, _) => type_of(a, ctx),
        TExpr::Cast(ty, _) => parse_ty_name(ty),
        TExpr::Not(_) => Ok(WTy::I32),
        TExpr::Call(name, _) => ctx
            .fns
            .get(name)
            .map(|(_, r)| r.unwrap_or(WTy::I32))
            .ok_or_else(|| format!("wasm: fn `{}` not found", name)),
        TExpr::Question(inner) => type_of(inner, ctx),
        other => Err(format!("wasm: type of {:?} not inferable", other)),
    }
}

/// wasm conversion of a value to the wanted type (no-op if identical)
fn emit_convert(have: WTy, want: WTy, out: &mut Vec<u8>) -> Result<(), String> {
    if have == want {
        return Ok(());
    }
    let code = match (have, want) {
        (WTy::I32, WTy::I32) | (WTy::F32, WTy::F32) | (WTy::F64, WTy::F64) => {
            return Ok(());
        }
        (WTy::I32, WTy::F64) => 0xB7, // f64.convert_i32_s
        (WTy::I32, WTy::F32) => 0xB2, // f32.convert_i32_s
        (WTy::F64, WTy::F32) => 0xB6, // f32.demote_f64
        (WTy::F32, WTy::F64) => 0xB4, // f64.promote_f32
        (WTy::F64, WTy::I32) => 0xAA, // i32.trunc_f64_s
        (WTy::F32, WTy::I32) => 0x8E, // i32.trunc_f32_s
    };
    out.push(code);
    Ok(())
}

// ---- body compilation ------------------------------------------------------

fn compile_expr_t(e: &TExpr, want: WTy, ctx: &FnCtx, out: &mut Vec<u8>) -> Result<(), String> {
    match e {
        TExpr::Int(n) => match want {
            WTy::I32 => {
                out.push(0x41); // i32.const
                sleb(*n as i64, out);
            }
            WTy::F64 => {
                out.push(0x44); // f64.const
                out.extend_from_slice(&(*n as f64).to_bits().to_le_bytes());
            }
            WTy::F32 => {
                out.push(0x43); // f32.const
                out.extend_from_slice(&(*n as f32).to_bits().to_le_bytes());
            }
        },
        TExpr::Flt(f) => match want {
            WTy::F64 => {
                out.push(0x44); // f64.const
                out.extend_from_slice(&f.to_bits().to_le_bytes());
            }
            WTy::F32 => {
                out.push(0x43); // f32.const
                out.extend_from_slice(&(*f as f32).to_bits().to_le_bytes());
            }
            WTy::I32 => {
                out.push(0x41);
                sleb(*f as i64, out);
            }
        },
        TExpr::Var(x) => {
            let (idx, t) = ctx
                .locals
                .get(x)
                .copied()
                .ok_or_else(|| format!("wasm: unknown variable `{}`", x))?;
            out.push(0x20); // local.get
            uleb(idx as u64, out);
            emit_convert(t, want, out)?;
        }
        TExpr::Bin(op, a, b) => {
            let t = type_of(a, ctx)?;
            compile_expr_t(a, t, ctx, out)?;
            compile_expr_t(b, t, ctx, out)?;
            let code: u8 = match (t, op.as_str()) {
                (WTy::I32, "+") => 0x6A,
                (WTy::I32, "-") => 0x6B,
                (WTy::I32, "*") => 0x6C,
                (WTy::I32, "/") => 0x6D,
                (WTy::I32, "%") => 0x6F,
                (WTy::I32, "==") => 0x46,
                (WTy::I32, "!=") => 0x47,
                (WTy::I32, "<") => 0x48,
                (WTy::I32, ">") => 0x4A,
                (WTy::I32, "<=") => 0x4C,
                (WTy::I32, ">=") => 0x4E,
                (WTy::F64, "+") => 0xA0,
                (WTy::F64, "-") => 0xA1,
                (WTy::F64, "*") => 0xA2,
                (WTy::F64, "/") => 0xA3,
                (WTy::F64, "==") => 0x61,
                (WTy::F64, "!=") => 0x62,
                (WTy::F64, "<") => 0x63,
                (WTy::F64, ">") => 0x64,
                (WTy::F64, "<=") => 0x65,
                (WTy::F64, ">=") => 0x66,
                (WTy::F32, "+") => 0x92,
                (WTy::F32, "-") => 0x93,
                (WTy::F32, "*") => 0x94,
                (WTy::F32, "/") => 0x95,
                (WTy::F32, "==") => 0x5B,
                (WTy::F32, "!=") => 0x5C,
                (WTy::F32, "<") => 0x5D,
                (WTy::F32, ">") => 0x5E,
                (WTy::F32, "<=") => 0x5F,
                (WTy::F32, ">=") => 0x60,
                (t, o) => {
                    return Err(format!("wasm: operator `{}` unsupported in {:?}", o, t))
                }
            };
            out.push(code);
            // the result of a comparison is i32; otherwise the operand type
            let res = if matches!(op.as_str(), "==" | "!=" | "<" | ">" | "<=" | ">=") {
                WTy::I32
            } else {
                t
            };
            emit_convert(res, want, out)?;
        }
        TExpr::Not(inner) => {
            compile_expr_t(inner, WTy::I32, ctx, out)?;
            out.push(0x45); // i32.eqz
            emit_convert(WTy::I32, want, out)?;
        }
        TExpr::Cast(ty, inner) => {
            let target = parse_ty_name(ty)?;
            let src = type_of(inner, ctx)?;
            if src == target {
                compile_expr_t(inner, target, ctx, out)?;
            } else {
                compile_expr_t(inner, src, ctx, out)?;
                emit_convert(src, target, out)?;
            }
            emit_convert(target, want, out)?;
        }
        TExpr::Call(name, args) => {
            let (idx, ret) = ctx
                .fns
                .get(name)
                .copied()
                .ok_or_else(|| format!("wasm: fn `{}` not found", name))?;
            let sigs = ctx
                .arg_types
                .get(name)
                .cloned()
                .unwrap_or_else(|| vec![WTy::I32; args.len()]);
            for (a, t) in args.iter().zip(sigs.iter()) {
                compile_expr_t(a, *t, ctx, out)?;
            }
            out.push(0x10); // call
            uleb(idx as u64, out);
            emit_convert(ret.unwrap_or(WTy::I32), want, out)?;
        }
        TExpr::Question(inner) => {
            compile_expr_t(inner, want, ctx, out)?;
        }
        other => return Err(format!("wasm: unsupported expression {:?}", other)),
    };
    Ok(())
}

/// last value-producing stmt? (Expr, or If with expr tails)
fn tail_is_value(stmts: &[TStmt]) -> bool {
    match stmts.last() {
        Some(TStmt::Expr(_)) => true,
        Some(TStmt::Return(Some(_))) => true,
        Some(TStmt::If(_, t, e)) => tail_is_value(t) && tail_is_value(e),
        _ => false,
    }
}

fn compile_stmts(
    stmts: &[TStmt],
    want_value: Option<WTy>,
    ctx: &FnCtx,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    if want_value.is_some() && !tail_is_value(stmts) {
        return Err("wasm: the fn must end with an expression".into());
    }
    let n = stmts.len();
    for (i, s) in stmts.iter().enumerate() {
        let last = i + 1 == n;
        compile_stmt(s, if last { want_value } else { None }, ctx, out)?;
    }
    Ok(())
}

fn compile_stmt(
    s: &TStmt,
    want_value: Option<WTy>,
    ctx: &FnCtx,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    match s {
        TStmt::Expr(e) => match want_value {
            Some(w) => compile_expr_t(e, w, ctx, out)?,
            None => {
                let t = type_of(e, ctx).unwrap_or(WTy::I32);
                compile_expr_t(e, t, ctx, out)?;
                out.push(0x1A); // drop
            }
        },
        TStmt::If(cond, then_s, else_s) => match want_value {
            Some(w) => {
                compile_expr_t(cond, WTy::I32, ctx, out)?;
                out.push(0x04); // if (result w)
                out.push(w.enc());
                compile_stmts(then_s, Some(w), ctx, out)?;
                out.push(0x05); // else
                if else_s.is_empty() {
                    // empty else: neutral value of the wanted type
                    match w {
                        WTy::I32 => {
                            out.push(0x41);
                            sleb(0, out);
                        }
                        WTy::F64 => {
                            out.push(0x44);
                            out.extend_from_slice(&0f64.to_bits().to_le_bytes());
                        }
                        WTy::F32 => {
                            out.push(0x43);
                            out.extend_from_slice(&0f32.to_bits().to_le_bytes());
                        }
                    }
                } else {
                    compile_stmts(else_s, Some(w), ctx, out)?;
                }
                out.push(0x0B); // end
            }
            None => {
                compile_expr_t(cond, WTy::I32, ctx, out)?;
                out.push(0x04);
                out.push(0x40); // blocktype void
                compile_stmts(then_s, None, ctx, out)?;
                out.push(0x05); // else
                compile_stmts(else_s, None, ctx, out)?;
                out.push(0x0B); // end
            }
        },
        TStmt::Let(name, _, e) | TStmt::Assign(name, e) => {
            let (idx, t) = ctx
                .locals
                .get(name)
                .copied()
                .ok_or_else(|| format!("wasm: undeclared local `{}`", name))?;
            compile_expr_t(e, t, ctx, out)?;
            out.push(0x21); // local.set
            uleb(idx as u64, out);
        }
        TStmt::While(cond, body) => {
            // block { loop { cond; eqz; br_if 1; body; br 0 } }
            out.push(0x02); // block
            out.push(0x40);
            out.push(0x03); // loop
            out.push(0x40);
            compile_expr_t(cond, WTy::I32, ctx, out)?;
            out.push(0x45); // i32.eqz
            out.push(0x0D); // br_if (exit of the block)
            uleb(1, out);
            compile_stmts(body, None, ctx, out)?;
            out.push(0x0C); // br (continuation)
            uleb(0, out);
            out.push(0x0B); // end loop
            out.push(0x0B); // end block
        }
        TStmt::Return(Some(e)) => {
            let t = ctx.ret.unwrap_or_else(|| type_of(e, ctx).unwrap_or(WTy::I32));
            compile_expr_t(e, t, ctx, out)?;
            out.push(0x0F); // return
        }
        TStmt::Return(None) => out.push(0x0F),
        TStmt::ForIn(_, _, _) => return Err("wasm: for..in unsupported".into()),
    }
    Ok(())
}


/// detected elementary f32 kernel: out[i] = a[i] OP b[i] -> scalar opcode
fn kernel_elementwise(k: &tessel_ir::Kernel) -> Option<u8> {
    if k.ret.elem != tessel_ir::Scalar::F32 || k.params.len() != 2 || k.body.len() != 1 {
        return None;
    }
    let tessel_ir::Stmt::Out(idxs, e) = &k.body[0] else { return None };
    if idxs.len() != 1 {
        return None;
    }
    let tessel_ir::Idx::Var(vi) = &idxs[0] else { return None };
    let tessel_ir::Expr::Bin(op, a, b) = &*e else { return None };
    let tessel_ir::Expr::Index(an, ia) = &**a else { return None };
    let tessel_ir::Expr::Index(bn, ib) = &**b else { return None };
    if ia.len() != 1 || ib.len() != 1 {
        return None;
    }
    let tessel_ir::Idx::Var(via) = &ia[0] else { return None };
    let tessel_ir::Idx::Var(vib) = &ib[0] else { return None };
    if !(via == vi && vib == vi && *an == k.params[0].0 && *bn == k.params[1].0) {
        return None;
    }
    match op {
        tessel_ir::BinOp::Add => Some(0x92),
        tessel_ir::BinOp::Sub => Some(0x93),
        tessel_ir::BinOp::Mul => Some(0x94),
        _ => None,
    }
}

fn vec_off(out: &mut Vec<u8>, p: u32) {
    out.push(0x20); // local.get ptr
    uleb(p as u64, out);
    out.push(0x20); // local.get i
    uleb(4, out);
    out.push(0x41); // i32.const 2
    sleb(2, out);
    out.push(0x74); // i32.shl
    out.push(0x6A); // i32.add
}

fn load_vec(out: &mut Vec<u8>, p: u32) {
    vec_off(out, p);
    out.push(0xFD); // v128.load : opcode 0
    uleb(0, out);
    out.push(0x04); // memarg align = 2^4 = 16 (natural v128 alignment)
    out.push(0x00); // memarg offset = 0
}

fn store_vec(out: &mut Vec<u8>, _p: u32) {
    // the output address must already be stacked UNDER the v128 value
    // (operand order of v128.store: addr i32, then v128 value)
    out.push(0xFD); // v128.store : opcode 11
    uleb(11, out);
    out.push(0x04); // memarg align = 16
    out.push(0x00); // memarg offset = 0
}

fn load_f32(out: &mut Vec<u8>, p: u32) {
    vec_off(out, p);
    out.push(0x2A); // f32.load
    out.push(0x02); // memarg align = 4 (natural f32 alignment)
    out.push(0x00); // memarg offset = 0
}

fn store_f32(out: &mut Vec<u8>, _p: u32) {
    // the output address must already be stacked UNDER the f32 value
    // (operand order of f32.store: addr i32, then f32 value)
    out.push(0x38); // f32.store
    out.push(0x02); // memarg align = 4
    out.push(0x00); // memarg offset = 0
}

/// wasm kernel body: f32x4 SIMD loop (4 lanes/iteration) + scalar
/// tail; params (ptr_a, ptr_b, ptr_out, n), local 4 = i
fn compile_kernel(op: u8, simd_op: u64, out: &mut Vec<u8>) {
    out.push(0x41); // i = 0
    sleb(0, out);
    out.push(0x21);
    uleb(4, out);
    out.push(0x02); // block
    out.push(0x40);
    out.push(0x03); // loop
    out.push(0x40);
    out.push(0x20); // local.get i
    uleb(4, out);
    out.push(0x20); // local.get n
    uleb(3, out);
    out.push(0x20); // local.get i
    uleb(4, out);
    out.push(0x75); // i32.sub -> n - i
    out.push(0x41); // i32.const 4
    sleb(4, out);
    out.push(0x49); // i32.lt_s : (n - i) < 4 -> break
    out.push(0x0D); // br_if 1
    uleb(1, out);
    vec_off(out, 2); // out address at the bottom: [addr_out]
    load_vec(out, 0);
    load_vec(out, 1);
    out.push(0xFD); // f32x4.add/sub/mul -> [addr_out, vadd]
    uleb(simd_op, out);
    store_vec(out, 2);
    out.push(0x20); // i += 4
    uleb(4, out);
    out.push(0x41);
    sleb(4, out);
    out.push(0x6A);
    out.push(0x21);
    uleb(4, out);
    out.push(0x0C); // br 0
    uleb(0, out);
    out.push(0x0B); // end loop
    out.push(0x0B); // end block
    // scalar tail (n % 4 elements)
    out.push(0x02);
    out.push(0x40);
    out.push(0x03);
    out.push(0x40);
    out.push(0x20);
    uleb(4, out);
    out.push(0x20);
    uleb(3, out);
    out.push(0x4E);
    out.push(0x0D);
    uleb(1, out);
    vec_off(out, 2); // out address at the bottom: [addr_out]
    load_f32(out, 0);
    load_f32(out, 1);
    out.push(op); // f32.add/sub/mul -> [addr_out, fsum]
    store_f32(out, 2);
    out.push(0x20); // i += 1
    uleb(4, out);
    out.push(0x41);
    sleb(1, out);
    out.push(0x6A);
    out.push(0x21);
    uleb(4, out);
    out.push(0x0C);
    uleb(0, out);
    out.push(0x0B);
    out.push(0x0B);
}

// ---- module ---------------------------------------------------------------------

/// emits a minimal wasm32 module exporting the given fns
pub fn generate_wasm(module: &Module, exports: &[String]) -> Result<Vec<u8>, String> {
    let fns: Vec<&TirFn> = module.fns.iter().filter(|f| f.name != "main").collect();
    // elementary f32 kernels (out[i] = a[i] op b[i]) -> wasm fns over
    // linear memory, f32x4 SIMD loop + scalar tail
    let kernels: Vec<(&tessel_ir::Kernel, u8, u64)> = module
        .kernels
        .iter()
        .filter_map(|k| {
            kernel_elementwise(k).map(|op| {
                let simd = match op {
                    0x93 => 229,
                    0x94 => 230,
                    _ => 228,
                };
                (k, op, simd)
            })
        })
        .collect();
    let n_scalar = fns.len();
    if fns.is_empty() && kernels.is_empty() {
        return Err("wasm: no pure fn to export".into());
    }
    let export_idx: Vec<usize> = if exports.is_empty() {
        // default: all fns + elementary kernels
        (0..n_scalar + kernels.len()).collect()
    } else {
        exports
            .iter()
            .map(|e| {
                fns.iter()
                    .position(|f| *f.name == *e)
                    .ok_or_else(|| format!("wasm: fn `{}` not found in the tir", e))
            })
            .collect::<Result<Vec<_>, _>>()?
    };
    // wasm types of each fn
    let mut sigs: Vec<(Vec<WTy>, Option<WTy>)> = Vec::new();
    for f in &fns {
        let mut ps = Vec::new();
        for (pn, t) in &f.params {
            ps.push(wasm_ty(t).map_err(|e| format!("wasm fn {} param {}: {}", f.name, pn, e))?);
        }
        let r = match &f.ret {
            Some(r) => Some(wasm_ty(r).map_err(|e| format!("wasm fn {} ret: {}", f.name, e))?),
            None => None,
        };
        sigs.push((ps, r));
    }
    // kernels: signature (ptr, ptr, ptr, n) -> ()
    for _ in &kernels {
        sigs.push((vec![WTy::I32, WTy::I32, WTy::I32, WTy::I32], None));
    }
    let mut fn_idx = std::collections::HashMap::new();
    for (i, f) in fns.iter().enumerate() {
        let (_, ret) = &sigs[i];
        fn_idx.insert(f.name.clone(), (i as u32, *ret));
    }
    let mut arg_types: std::collections::HashMap<String, Vec<WTy>> =
        std::collections::HashMap::new();
    for (i, f) in fns.iter().enumerate() {
        arg_types.insert(f.name.clone(), sigs[i].0.clone());
    }
    let mut bodies: Vec<Vec<u8>> = Vec::new();
    for (i, f) in fns.iter().enumerate() {
        let mut locals = std::collections::HashMap::new();
        let mut extra: Vec<(String, WTy)> = Vec::new();
        for (j, (pn, _)) in f.params.iter().enumerate() {
            locals.insert(pn.clone(), (j as u32, sigs[i].0[j]));
        }
        // let as an extra local: type = type of the rhs (recursive if/while)
        fn collect_lets(sts: &[TStmt], out: &mut Vec<(String, WTy)>) {
            for st in sts {
                match st {
                    TStmt::Let(n, _, e) => {
                        if !out.iter().any(|(m, _)| m == n) {
                            let t = match e {
                                TExpr::Int(_) => WTy::I32,
                                TExpr::Flt(_) => WTy::F64,
                                TExpr::Cast(ty, _) => parse_ty_name(ty).unwrap_or(WTy::I32),
                                _ => WTy::I32,
                            };
                            out.push((n.clone(), t));
                        }
                    }
                    TStmt::If(_, a, b) => {
                        collect_lets(a, out);
                        collect_lets(b, out);
                    }
                    TStmt::While(_, b2) => collect_lets(b2, out),
                    TStmt::ForIn(_, _, b2) => collect_lets(b2, out),
                    _ => {}
                }
            }
        }
        collect_lets(&f.body, &mut extra);
        let n_params = f.params.len() as u32;
        for (j, (n, t)) in extra.iter().enumerate() {
            locals.insert(n.clone(), (n_params + j as u32, *t));
        }
        let ctx = FnCtx {
            locals,
            fns: fn_idx.clone(),
            arg_types: arg_types.clone(),
            ret: sigs[i].1,
        };
        let mut body = Vec::new();
        // declaration of the extra locals: one group per local
        uleb(
            if extra.is_empty() { 0 } else { extra.len() as u64 },
            &mut body,
        );
        for (_, t) in &extra {
            uleb(1, &mut body);
            body.push(t.enc());
        }
        compile_stmts(&f.body, sigs[i].1, &ctx, &mut body)
            .map_err(|e| format!("wasm fn `{}` : {}", f.name, e))?;
        body.push(0x0B); // end of the fn
        bodies.push(body);
    }
    // bodies of the elementary kernels (f32x4 SIMD + scalar tail)
    for (k, op, simd) in &kernels {
        let mut body = Vec::new();
        uleb(1, &mut body); // 1 groupe de locaux
        uleb(1, &mut body);
        body.push(WTy::I32.enc()); // local i
        compile_kernel(*op, *simd, &mut body);
        body.push(0x0B); // end of the fn
        bodies.push(body);
    }
    // module assembly
    let mut m = Vec::new();
    m.extend_from_slice(&[0x00, 0x61, 0x73, 0x6D]); // magic
    m.extend_from_slice(&[0x01, 0x00, 0x00, 0x00]); // version
    // type section: one type per signature (simplified: 1/fn)
    let mut ty = Vec::new();
    uleb(sigs.len() as u64, &mut ty);
    for (ps, r) in &sigs {
        ty.push(0x60);
        uleb(ps.len() as u64, &mut ty);
        for t in ps {
            ty.push(t.enc());
        }
        uleb(if r.is_some() { 1 } else { 0 }, &mut ty);
        if let Some(r) = r {
            ty.push(r.enc());
        }
    }
    section(1, &ty, &mut m);
    // function section: one entry per fn + kernel (typeidx = sig order)
    let mut fs = Vec::new();
    let n_total = n_scalar + kernels.len();
    uleb(n_total as u64, &mut fs);
    for i in 0..n_total {
        uleb(i as u64, &mut fs); // typeidx
    }
    section(3, &fs, &mut m);
    // linear memory (1 page = 64 KiB) exported for the kernels
    let mut mem = Vec::new();
    uleb(1, &mut mem);
    mem.push(0x00); // limits: min only
    uleb(1, &mut mem);
    section(5, &mem, &mut m);
    // export section
    let mut ex = Vec::new();
    let uniq: Vec<usize> = {
        let mut seen = std::collections::HashSet::new();
        export_idx.into_iter().filter(|i| seen.insert(*i)).collect()
    };
    // function-space names: user fns then kernels (same
    // order as the bodies in the code section)
    let all_names: Vec<String> = fns
        .iter()
        .map(|f| f.name.clone())
        .chain(kernels.iter().map(|(k, _, _)| k.name.clone()))
        .collect();
    // +1: the "memory" export below must be counted in the section
    uleb((uniq.len() + 1) as u64, &mut ex);
    for idx in &uniq {
        let name = &all_names[*idx];
        uleb(name.len() as u64, &mut ex);
        ex.extend_from_slice(name.as_bytes());
        ex.push(0x00); // kind: func
        uleb(*idx as u64, &mut ex);
    }
    // export "memory"
    uleb(6, &mut ex);
    ex.extend_from_slice(b"memory");
    ex.push(0x02); // kind: memory
    uleb(0, &mut ex);
    section(7, &ex, &mut m);
    // code section
    let mut code = Vec::new();
    uleb(bodies.len() as u64, &mut code);
    for b in &bodies {
        uleb(b.len() as u64, &mut code);
        code.extend_from_slice(b);
    }
    section(10, &code, &mut m);
    Ok(m)
}
