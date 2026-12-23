//! Phase 2 codegen: imperative fns (String, Vec, Option, Result, match,
//! println) + pipeline `--test` harness (stage chaining with
//! intermediate buffers, comparison against the naive chain).

use std::collections::HashMap;

use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, FunctionValue, IntValue, PointerValue};
use inkwell::AddressSpace;
use inkwell::builder::Builder;
use inkwell::FloatPredicate as FPred;
use inkwell::IntPredicate as IPred;

use tessel_ir::{Scalar, TirFn, TirPipeline, TExpr, TPat, TStmt, TirTy};

use crate::llvm::{self, Externs};

/// Runtime representations:
/// - String   : {i8* ptr, i32 len} (16 bytes, return by value)
/// - Vec<T>   : {ptr, i64 len, i64 cap} (24 bytes, by value)
/// - Result<T, E> / Option<T> : 24-byte sret memory:
///   i8 tag @0 ; payload T @4 (scalar) or {ptr,len} @8 (String)
///   ; pipelines: kernel chaining via malloc buffers.

fn ptr<'ctx>(ctx: &'ctx Context) -> inkwell::types::PointerType<'ctx> {
    ctx.ptr_type(AddressSpace::from(0u16))
}

fn i32_ty<'ctx>(ctx: &'ctx Context) -> inkwell::types::IntType<'ctx> {
    ctx.i32_type()
}

fn i64_ty<'ctx>(ctx: &'ctx Context) -> inkwell::types::IntType<'ctx> {
    ctx.i64_type()
}

// payload type of a Result drawn from a TirTy (0=i32 1=Str 2=f64 3=f32 4=bool)
fn res_kind_of(ty: &TirTy) -> u8 {
    match ty {
        TirTy::I32 | TirTy::U8 | TirTy::Unit => 0,
        TirTy::Str => 1,
        TirTy::F64 => 2,
        TirTy::F32 => 3,
        TirTy::Bool => 4,
        _ => 0,
    }
}

fn const_str<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    b: &Builder<'ctx>,
    name: &str,
    value: &str,
) -> PointerValue<'ctx> {
    let _ = name;
    // unique name derived from the content (tmp counters are local to each caller)
    let mut h: u64 = 0xcbf29ce484222325;
    for byte in value.bytes() {
        h ^= byte as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    let gname = format!("s_{:x}", h);
    if let Some(g) = module.get_global(&gname) {
        return g.as_pointer_value();
    }
    let arr = ctx.const_string(value.as_bytes(), true);
    let g = module.add_global(arr.get_type(), Some(AddressSpace::from(0u16)), &gname);
    g.set_initializer(&arr);
    g.set_constant(true);
    let _ = b;
    g.as_pointer_value()
}

/// Representation of a compiled tir v0.2 value.
#[derive(Clone, Copy)]
enum V<'ctx> {
    Str(PointerValue<'ctx>, IntValue<'ctx>), // ptr, len
    Flt(inkwell::values::FloatValue<'ctx>),
    Int(IntValue<'ctx>),
    Bool(IntValue<'ctx>),
    Vec(PointerValue<'ctx>, IntValue<'ctx>), // Vec struct by reference
    Res(PointerValue<'ctx>, u8), // 24-byte sret block; payload kind:
    // 0=i32, 1=String, 2=f64, 3=f32, 4=bool
    StructPtr(PointerValue<'ctx>),           // allocated struct (Phase 3)
    Unit,
    /// opaque handle of a stdlib runtime resource (HashMap, ring buffer,
    /// Mutex, Instant, ...): raw malloced pointer
    Handle(PointerValue<'ctx>),
}

struct UserGen<'a, 'ctx> {
    ctx: &'ctx Context,
    module: &'a Module<'ctx>,
    builder: &'a Builder<'ctx>,
    ex: &'a Externs<'ctx>,
    vars: HashMap<String, V<'ctx>>,
    fns: &'a HashMap<String, TirFn>,
    helpers: HashMap<String, FunctionValue<'ctx>>,
    tmp_counter: std::cell::Cell<usize>,
    struct_fields: &'a HashMap<String, HashMap<String, u64>>,
    /// destination of the current fn result (sret): the Ok_/Err_
    /// write into it instead of a local allocation
    /// does the current fn return via sret (complex types)?
    complex_ret: bool,
    ret_dest: Option<PointerValue<'ctx>>,
    /// slots (allocas) of the variables mutated by the current while loop
    loop_slots: HashMap<String, PointerValue<'ctx>>,
}

impl<'a, 'ctx> UserGen<'a, 'ctx> {
    #[allow(dead_code)]
    fn into_handle_ptr(&self, v: V<'ctx>) -> inkwell::values::PointerValue<'ctx> {
        match v {
            V::Handle(p) => p,
            V::Str(p, _) => p,
            _ => panic!("expected a handle pointer"),
        }
    }

    fn tmp(&self, prefix: &str) -> String {
        let n = self.tmp_counter.get();
        self.tmp_counter.set(n + 1);
        format!("{}_{}", prefix, n)
    }

    // ---- runtime helpers emitted once per module --------------------------

    fn get_or_emit_fn(
        &mut self,
        name: &str,
        build: &dyn Fn(&'ctx Context, &Module<'ctx>) -> FunctionValue<'ctx>,
    ) -> FunctionValue<'ctx> {
        if let Some(f) = self.module.get_function(name) {
            return f;
        }
        let f = build(self.ctx, self.module);
        self.helpers.insert(name.to_string(), f);
        f
    }

    /// tessel_str_upper(sret, ptr, len): ASCII copy uppercased
    fn emit_str_upper(&mut self) -> FunctionValue<'ctx> {
        self.get_or_emit_fn("tessel_str_upper_m", &|ctx, module| {
            let p = ptr(ctx);
            let i32t = i32_ty(ctx);
            let f = module.add_function(
                "tessel_str_upper_m",
                ctx.void_type()
                    .fn_type(&[p.into(), p.into(), i32t.into()], false),
                None,
            );
            let entry = ctx.append_basic_block(f, "entry");
            let b = ctx.create_builder();
            b.position_at_end(entry);
            let args = f.get_params().to_vec();
            let sret = args[0].into_pointer_value();
            let src = args[1].into_pointer_value();
            let len = args[2].into_int_value();
            let malloc = module.get_function("malloc").expect("malloc");
            let n64 = b
                .build_int_cast_sign_flag(len, i64_ty(ctx), false, "n64")
                .expect("cast");
            let buf = b
                .build_call(malloc, &[n64.into()], "buf")
                .expect("call")
                .try_as_basic_value()
                .expect_basic("buf")
                .into_pointer_value();
            let i_addr = b.build_alloca(i32_ty(ctx), "i").expect("i");
            b.build_store(i_addr, i32_ty(ctx).const_int(0, false)).expect("st");
            let cond = ctx.append_basic_block(f, "cond");
            let body = ctx.append_basic_block(f, "body");
            let end = ctx.append_basic_block(f, "end");
            b.build_unconditional_branch(cond).expect("br");
            b.position_at_end(cond);
            let i = b.build_load(i32_ty(ctx), i_addr, "iv").expect("ld").into_int_value();
            let cont = b.build_int_compare(IPred::SLT, i, len, "c").expect("c");
            b.build_conditional_branch(cont, body, end).expect("br");
            b.position_at_end(body);
            let gep = unsafe { b.build_in_bounds_gep(ctx.i8_type(), src, &[i.into()], "sp") }.expect("gep");
            let ch = b.build_load(ctx.i8_type(), gep, "ch").expect("ld").into_int_value();
            // uppercase if 'a'..'z'
            let is_lower = b
                .build_int_compare(
                    IPred::UGE,
                    ch,
                    ctx.i8_type().const_int(97, false),
                    "lo",
                )
                .expect("cmp");
            let is_le = b
                .build_int_compare(
                    IPred::ULE,
                    ch,
                    ctx.i8_type().const_int(122, false),
                    "hi",
                )
                .expect("cmp");
            let in_range = b.build_and(is_lower, is_le, "in").expect("and");
            let lowered = b
                .build_int_add(ch, ctx.i8_type().const_int(224, false), "up")
                .expect("add");
            let out = b
                .build_select(in_range, lowered, ch, "out")
                .expect("sel")
                .into_int_value();
            let dgep = unsafe { b.build_in_bounds_gep(ctx.i8_type(), buf, &[i.into()], "dp") }.expect("gep");
            b.build_store(dgep, out).expect("st");
            let i1 = b
                .build_int_add(i, i32_ty(ctx).const_int(1, false), "i1")
                .expect("add");
            b.build_store(i_addr, i1).expect("st");
            b.build_unconditional_branch(cond).expect("br");
            b.position_at_end(end);
            // write the String {ptr, len} into sret
            let s_ty = ctx.struct_type(&[p.into(), i32t.into()], false);
            let sp = unsafe { b.build_struct_gep(s_ty, sret, 0, "sret_p") }.expect("gep");
            b.build_store(sp, buf).expect("st");
            let sl = unsafe { b.build_struct_gep(s_ty, sret, 1, "sret_l") }.expect("gep");
            b.build_store(sl, len).expect("st");
            if b.get_insert_block().map_or(false, |blk| blk.get_terminator().is_none()) { b.build_return(None).expect("ret"); }
            f
        })
    }

    /// tessel_str_cat(sret, ap, al, bp, bl): malloced concatenation
    fn emit_str_cat(&mut self) -> FunctionValue<'ctx> {
        self.get_or_emit_fn("tessel_str_cat", &|ctx, module| {
            let p = ptr(ctx);
            let i32t = i32_ty(ctx);
            let i64t = i64_ty(ctx);
            let f = module.add_function(
                "tessel_str_cat",
                ctx.void_type()
                    .fn_type(&[p.into(), p.into(), i32t.into(), p.into(), i32t.into()], false),
                None,
            );
            let entry = ctx.append_basic_block(f, "entry");
            let b = ctx.create_builder();
            b.position_at_end(entry);
            let args = f.get_params().to_vec();
            let sret = args[0].into_pointer_value();
            let (ap, al, bp, bl) = (
                args[1].into_pointer_value(),
                args[2].into_int_value(),
                args[3].into_pointer_value(),
                args[4].into_int_value(),
            );
            let total32 = b
                .build_int_add(al, bl, "total")
                .expect("add");
            let total64 = b
                .build_int_cast_sign_flag(total32, i64t, false, "total64")
                .expect("cast");
            let malloc = module.get_function("malloc").expect("malloc");
            let buf = b
                .build_call(malloc, &[total64.into()], "buf")
                .expect("call")
                .try_as_basic_value()
                .expect_basic("buf")
                .into_pointer_value();
            // memcpy(buf, ap, al) ; memcpy(buf+al, bp, bl)
            let memcpy = module.get_function("memcpy").unwrap_or_else(|| {
                llvm::declare_extern(module, ctx, "memcpy", Some(p.into()), &[p.into(), p.into(), i64t.into()])
            });
            let al64 = b.build_int_cast_sign_flag(al, i64t, false, "al64").expect("c");
            let _ = b.build_call(memcpy, &[buf.into(), ap.into(), al64.into()], "cpy1");
            let mid = unsafe {
                b.build_in_bounds_gep(ctx.i8_type(), buf, &[al64.into()], "mid")
            }
            .expect("gep");
            let bl64 = b.build_int_cast_sign_flag(bl, i64t, false, "bl64").expect("c");
            let _ = b.build_call(memcpy, &[mid.into(), bp.into(), bl64.into()], "cpy2");
            let s_ty = ctx.struct_type(&[p.into(), i32t.into()], false);
            let sp = unsafe { b.build_struct_gep(s_ty, sret, 0, "sp") }.expect("gep");
            b.build_store(sp, buf).expect("st");
            let sl = unsafe { b.build_struct_gep(s_ty, sret, 1, "sl") }.expect("gep");
            b.build_store(sl, total32).expect("st");
            if b.get_insert_block().map_or(false, |blk| blk.get_terminator().is_none()) { b.build_return(None).expect("ret"); }
            f
        })
    }

    /// tessel_str_split(sret Vec, sp, sl, sepp, sepl): Vec<String>.
    /// 1-byte separator (the examples' case); otherwise a single segment.
    fn emit_str_split(&mut self) -> FunctionValue<'ctx> {
        self.get_or_emit_fn("tessel_str_split", &|ctx, module| {
            let p = ptr(ctx);
            let i32t = i32_ty(ctx);
            let i64t = i64_ty(ctx);
            let f = module.add_function(
                "tessel_str_split",
                ctx.void_type()
                    .fn_type(&[p.into(), p.into(), i32t.into(), p.into(), i32t.into()], false),
                None,
            );
            let entry = ctx.append_basic_block(f, "entry");
            let b = ctx.create_builder();
            b.position_at_end(entry);
            let args = f.get_params().to_vec();
            let sret = args[0].into_pointer_value();
            let (sp, sl, sepp, sepl) = (
                args[1].into_pointer_value(),
                args[2].into_int_value(),
                args[3].into_pointer_value(),
                args[4].into_int_value(),
            );
            let malloc = module.get_function("malloc").expect("malloc");
            // ---- pass 1: count the segments --------------------------------
            let count_addr = b.build_alloca(i32t, "count").expect("count");
            b.build_store(count_addr, i32t.const_int(1, false)).expect("st");
            let i_addr = b.build_alloca(i32t, "i").expect("i");
            b.build_store(i_addr, i32t.const_int(0, false)).expect("st");
            let sep_gep = unsafe {
                b.build_in_bounds_gep(ctx.i8_type(), sepp, &[i64t.const_int(0, false).into()], "kp")
            }
            .expect("gep");
            let cond = ctx.append_basic_block(f, "c1");
            let body = ctx.append_basic_block(f, "b1");
            let end = ctx.append_basic_block(f, "e1");
            b.build_unconditional_branch(cond).expect("br");
            b.position_at_end(cond);
            let i = b
                .build_load(i32t, i_addr, "iv")
                .expect("ld")
                .into_int_value();
            let lim = b
                .build_int_sub(sl, i32t.const_int(1, false), "lim")
                .expect("sub");
            let cont = b
                .build_int_compare(IPred::SLT, i, lim, "c")
                .expect("cmp");
            b.build_conditional_branch(cont, body, end).expect("br");
            b.position_at_end(body);
            let sgep = unsafe {
                b.build_in_bounds_gep(ctx.i8_type(), sp, &[i.into()], "sp")
            }
            .expect("gep");
            let sc = b
                .build_load(ctx.i8_type(), sgep, "sc")
                .expect("ld")
                .into_int_value();
            let kc = b
                .build_load(ctx.i8_type(), sep_gep, "kc")
                .expect("ld")
                .into_int_value();
            let is_sep = b
                .build_int_compare(IPred::EQ, sc, kc, "ek")
                .expect("cmp");
            let count1 = b
                .build_load(i32t, count_addr, "cnt")
                .expect("ld")
                .into_int_value();
            let c1 = b
                .build_select(
                    is_sep,
                    b.build_int_add(count1, i32t.const_int(1, false), "c1").expect("add"),
                    count1,
                    "sel",
                )
                .expect("sel")
                .into_int_value();
            b.build_store(count_addr, c1).expect("st");
            let i1 = b
                .build_int_add(i, i32t.const_int(1, false), "i1")
                .expect("add");
            b.build_store(i_addr, i1).expect("st");
            b.build_unconditional_branch(cond).expect("br");
            b.position_at_end(end);
            let count = b
                .build_load(i32t, count_addr, "count")
                .expect("ld")
                .into_int_value();
            // ---- element array {ptr, len} (16 bytes each) --------------
            let count64 = b
                .build_int_cast_sign_flag(count, i64t, false, "c64")
                .expect("c");
            let bytes = b
                .build_int_mul(count64, i64t.const_int(16, false), "bytes")
                .expect("mul");
            let arr = b
                .build_call(malloc, &[bytes.into()], "arr")
                .expect("call")
                .try_as_basic_value()
                .expect_basic("arr")
                .into_pointer_value();
            // ---- pass 2: fill the segments --------------------------------
            let seg_addr = b.build_alloca(i32t, "seg").expect("seg");
            b.build_store(seg_addr, i32t.const_int(0, false)).expect("st");
            let start_addr = b.build_alloca(i32t, "start").expect("start");
            b.build_store(start_addr, i32t.const_int(0, false)).expect("st");
            let i2_addr = b.build_alloca(i32t, "i2").expect("i2");
            b.build_store(i2_addr, i32t.const_int(0, false)).expect("st");
            let cond2 = ctx.append_basic_block(f, "c2");
            let body2 = ctx.append_basic_block(f, "b2");
            let end2 = ctx.append_basic_block(f, "e2");
            b.build_unconditional_branch(cond2).expect("br");
            b.position_at_end(cond2);
            let i2 = b
                .build_load(i32t, i2_addr, "i2v")
                .expect("ld")
                .into_int_value();
            let cont2 = b
                .build_int_compare(IPred::SLE, i2, sl, "c2")
                .expect("cmp");
            b.build_conditional_branch(cont2, body2, end2).expect("br");
            b.position_at_end(body2);
            // separator at i2? (or end of string)
            let at_end = b
                .build_int_compare(IPred::EQ, i2, sl, "ae")
                .expect("cmp");
            let is_sep2 = b
                .build_int_compare(
                    IPred::SLT,
                    i2,
                    b.build_int_sub(sl, i32t.const_int(1, false), "l2").expect("sub"),
                    "lt",
                )
                .expect("cmp");
            let sgep2 = unsafe {
                b.build_in_bounds_gep(ctx.i8_type(), sp, &[i2.into()], "sp2")
            }
            .expect("gep");
            let sc2 = b
                .build_load(ctx.i8_type(), sgep2, "sc2")
                .expect("ld")
                .into_int_value();
            let kc2 = b
                .build_load(ctx.i8_type(), sep_gep, "kc2")
                .expect("ld")
                .into_int_value();
            let ek2 = b
                .build_int_compare(IPred::EQ, sc2, kc2, "ek2")
                .expect("cmp");
            let sep_hit = b.build_and(is_sep2, ek2, "sh").expect("and");
            let cut = b.build_or(at_end, sep_hit, "cut").expect("or");
            let cur_fn2 = f;
            let do_seg = ctx.append_basic_block(cur_fn2, "doseg");
            let next2 = ctx.append_basic_block(cur_fn2, "next2");
            b.build_conditional_branch(cut, do_seg, next2).expect("br");
            b.position_at_end(do_seg);
            // write the segment [start, i2) into arr + seg*16
            let seg = b
                .build_load(i32t, seg_addr, "segv")
                .expect("ld")
                .into_int_value();
            let seg64 = b
                .build_int_cast_sign_flag(seg, i64t, false, "seg64")
                .expect("c");
            let base = b
                .build_int_mul(seg64, i64t.const_int(16, false), "base")
                .expect("mul");
            let ep = unsafe {
                b.build_in_bounds_gep(ctx.i8_type(), arr, &[base.into()], "ep")
            }
            .expect("gep");
            let start = b
                .build_load(i32t, start_addr, "startv")
                .expect("ld")
                .into_int_value();
            let seg_len = b
                .build_int_sub(i2, start, "seglen")
                .expect("sub");
            let start64 = b
                .build_int_cast_sign_flag(start, i64t, false, "st64")
                .expect("c");
            let sp2 = unsafe {
                b.build_in_bounds_gep(ctx.i8_type(), sp, &[start64.into()], "sp3")
            }
            .expect("gep");
            let epp = b
                .build_pointer_cast(ep, p, "epp")
                .expect("pc");
            b.build_store(epp, sp2).expect("st");
            let base8 = b
                .build_int_add(base, i64t.const_int(8, false), "base8")
                .expect("add");
            let elp = unsafe {
                b.build_in_bounds_gep(ctx.i8_type(), arr, &[base8.into()], "elp")
            }
            .expect("gep");
            let elpv = b
                .build_pointer_cast(elp, i32t.ptr_type(AddressSpace::from(0u16)), "elpv")
                .expect("pc");
            b.build_store(elpv, seg_len).expect("st");
            // seg++ ; start = i2 + 1
            let seg1 = b
                .build_int_add(seg, i32t.const_int(1, false), "seg1")
                .expect("add");
            b.build_store(seg_addr, seg1).expect("st");
            let start1 = b
                .build_int_add(i2, i32t.const_int(1, false), "start1")
                .expect("add");
            b.build_store(start_addr, start1).expect("st");
            b.build_unconditional_branch(next2).expect("br");
            b.position_at_end(next2);
            let i3 = b
                .build_int_add(i2, i32t.const_int(1, false), "i3")
                .expect("add");
            b.build_store(i2_addr, i3).expect("st");
            b.build_unconditional_branch(cond2).expect("br");
            b.position_at_end(end2);
            // ---- write the Vec {arr, count, count} -----------------------------
            let v_ty = ctx.struct_type(&[p.into(), i64t.into(), i64t.into()], false);
            let vp = unsafe { b.build_struct_gep(v_ty, sret, 0, "vp") }.expect("gep");
            b.build_store(vp, arr).expect("st");
            let vl = unsafe { b.build_struct_gep(v_ty, sret, 1, "vl") }.expect("gep");
            b.build_store(vl, count64).expect("st");
            let vc = unsafe { b.build_struct_gep(v_ty, sret, 2, "vc") }.expect("gep");
            b.build_store(vc, count64).expect("st");
            if b.get_insert_block().map_or(false, |blk| blk.get_terminator().is_none()) { b.build_return(None).expect("ret"); }
            f
        })
    }

    fn emit_f32_str(&mut self) -> FunctionValue<'ctx> {
        // f32 checklist: "%.2f" then trim of zeros (>= 1 decimal);
        // the body is emitted as text IR by stdlib::HELPERS_IR
        crate::stdlib::get_or_declare(self.module, self.ctx, "tessel_f32_str")
    }

    fn emit_i32_str_h(&mut self) -> FunctionValue<'ctx> {
        // Int::to_string: snprintf "%d", body as text IR by stdlib::HELPERS_IR
        crate::stdlib::get_or_declare(self.module, self.ctx, "tessel_i32_str")
    }

    fn field_index(&self, tname: &str, fname: &str) -> u64 {
        // Module.structs is not accessible here: field order by name.
        // simple convention: the order is resolved by the frontend; we use
        // a table passed to the constructor (struct_fields)
        *self
            .struct_fields
            .get(tname)
            .and_then(|m| m.get(fname))
            .unwrap_or(&0)
    }

    // ---- expression codegen -------------------------------------------

    fn ty_str_is(&self, t: &TirTy) -> bool {
        matches!(t, TirTy::Str)
    }

    fn to_string_of(&mut self, v: V<'ctx>) -> V<'ctx> {
        match v {
            V::Str(p, l) => V::Str(p, l),
            V::Flt(f) => {
                let h = self.emit_f32_str();
                let sret = self
                    .builder
                    .build_alloca(
                        self.ctx.struct_type(
                            &[ptr(self.ctx).into(), i32_ty(self.ctx).into()],
                            false,
                        ),
                        "s",
                    )
                    .expect("alloca");
                self.builder
                    .build_call(h, &[sret.into(), f.into()], "call")
                    .expect("call");
                let s_ty = self.ctx.struct_type(&[ptr(self.ctx).into(), i32_ty(self.ctx).into()], false);
                let p = unsafe {
                    self.builder
                        .build_struct_gep(s_ty, sret, 0, "p")
                        .expect("gep")
                };
                let lp = unsafe {
                    self.builder
                        .build_struct_gep(s_ty, sret, 1, "l")
                        .expect("gep")
                };
                let pv = self.builder.build_load(ptr(self.ctx), p, "p").expect("ld").into_pointer_value();
                let lv = self.builder.build_load(i32_ty(self.ctx), lp, "l").expect("ld").into_int_value();
                V::Str(pv, lv)
            }
            _ => V::Str(
                const_str(self.ctx, self.module, self.builder, "q", "?"),
                i32_ty(self.ctx).const_int(1, false),
            ),
        }
    }

    fn compile_texpr(&mut self, e: &TExpr) -> V<'ctx> {
        match e {
            TExpr::Str(s) => {
                let name = self.tmp("lit");
                let p = const_str(self.ctx, self.module, self.builder, &name, s);
                V::Str(p, i32_ty(self.ctx).const_int(s.len() as u64, false))
            }
            TExpr::Flt(f) => V::Flt(self.ctx.f64_type().const_float(*f)),
            TExpr::Int(n) => V::Int(i32_ty(self.ctx).const_int(*n as u64, false)),
            TExpr::Bool(b) => V::Bool(self.ctx.bool_type().const_int(*b as u64, false)),
            TExpr::Var(x) => *self
                .vars
                .get(x)
                .unwrap_or_else(|| panic!("unknown variable in fn: `{}`", x)),
            TExpr::Call(name, args) => {
                // Phase 4: native threads (pthread)
                if name == "Async::spawn" {
                    if args.len() == 1 {
                        if let TExpr::Call(fname, fargs) = &args[0] {
                            return self.gen_thread_spawn(fname, fargs);
                        }
                    }
                    panic!("Async::spawn: expected (call f args...)");
                }
                if name == "Async::spawn_await" {
                    // lowering of await f(args): real ucontext coroutine
                    if args.len() == 1 {
                        if let TExpr::Call(fname, fargs) = &args[0] {
                            return self.gen_async_spawn_await(fname, fargs);
                        }
                    }
                    panic!("Async::spawn_await: expected (call f args...)");
                }
                if name == "Async::await" {
                    let hv = self.compile_texpr(
                        args.first().expect("Async::await: expected a handle"),
                    );
                    return self.gen_thread_join(hv);
                }
                if name == "thread::spawn" {
                    if args.len() == 1 {
                        if let TExpr::Call(fname, fargs) = &args[0] {
                            return self.gen_thread_spawn(fname, fargs);
                        }
                    }
                    panic!("thread::spawn: expected (call f args...)");
                }
                if name == "tessel_thread_join" {
                    let hv = self.compile_texpr(
                        args.first().expect("join: expected a handle"),
                    );
                    return self.gen_thread_join(hv);
                }
                let argv: Vec<V<'ctx>> = args.iter().map(|a| self.compile_texpr(a)).collect();
                // extended stdlib (HashMap/VecDeque/Instant/env/log/net/...)
                if let Some(v) = self.call_stdlib(name, &argv) {
                    return v;
                }
                match name.as_str() {
                    "println" => {
                        let fmt = const_str(self.ctx, self.module, self.builder, "nl", "%.*s\n");
                        let printf = self.module.get_function("printf").expect("printf");
                        match &argv[0] {
                            V::Str(p, l) => {
                                let _ = self.builder.build_call(
                                    printf,
                                    &[fmt.into(), (*l).into(), (*p).into()],
                                    "pr",
                                );
                                V::Unit
                            }
                            V::Handle(p) => {
                                // C string ptr returned by a helper:
                                // length via strlen then printf %.*s
                                let strlen = llvm::declare_extern(
                                    self.module,
                                    self.ctx,
                                    "strlen",
                                    Some(self.ctx.i64_type().into()),
                                    &[ptr(self.ctx).into()],
                                );
                                let sl = self
                                    .builder
                                    .build_call(strlen, &[(*p).into()], "sl")
                                    .expect("call")
                                    .try_as_basic_value()
                                    .expect_basic("sl");
                                let sl32 = self
                                    .builder
                                    .build_int_truncate(
                                        sl.into_int_value(),
                                        self.ctx.i32_type(),
                                        "sl32",
                                    )
                                    .expect("trunc");
                                let _ = self.builder.build_call(
                                    printf,
                                    &[fmt.into(), sl32.into(), (*p).into()],
                                    "pr",
                                );
                                V::Unit
                            }
                            _ => V::Unit,
                        }
                    }
                    "panic" => {
                        // panic: print the message then exit(1)
                        let fmt = const_str(self.ctx, self.module, self.builder, "pf", "%.*s\n");
                        let printf = self.module.get_function("printf").expect("printf");
                        if let V::Str(pp, ll) = &argv[0] {
                            let _ = self.builder.build_call(
                                printf,
                                &[fmt.into(), (*ll).into(), (*pp).into()],
                                "pr",
                            );
                        }
                        let exit = self.module.get_function("exit").unwrap_or_else(|| {
                            llvm::declare_extern(
                                self.module,
                                self.ctx,
                                "exit",
                                None,
                                &[i32_ty(self.ctx).into()],
                            )
                        });
                        let _ = self.builder.build_call(
                            exit,
                            &[i32_ty(self.ctx).const_int(1, false).into()],
                            "ex",
                        );
                        self.builder.build_unreachable().expect("unreach");
                        V::Unit
                    }
                    "String::from" => match &argv[0] {
                        V::Str(p, l) => V::Str(*p, *l),
                        _ => V::Unit,
                    },
                    "math::sqrt" => match &argv[0] {
                        V::Flt(f) => {
                            let sqrt = self.module.get_function("sqrt").unwrap_or_else(|| {
                                llvm::declare_extern(
                                    self.module,
                                    self.ctx,
                                    "sqrt",
                                    Some(BasicTypeEnum::FloatType(self.ctx.f64_type())),
                                    &[BasicTypeEnum::FloatType(self.ctx.f64_type())],
                                )
                            });
                            let r = self
                                .builder
                                .build_call(sqrt, &[(*f).into()], "sqrt")
                                .expect("call")
                                .try_as_basic_value()
                                .expect_basic("r")
                                .into_float_value();
                            V::Flt(r)
                        }
                        _ => V::Unit,
                    },
                    other => {
                        // fn defined in the unit (sret if Result/Vec/String);
                        // Phase 3: `mod::fn` may designate the imported
                        // `fn` (imported file) — fallback to the simple name
                        let resolved = match self.module.get_function(other) {
                            Some(f) => f,
                            None => {
                                let bare = other
                                    .rsplit("::")
                                    .next()
                                    .unwrap_or(other);
                                self.module.get_function(bare).unwrap_or_else(|| {
                                    panic!("unknown fn at codegen: `{}`", other)
                                })
                            }
                        };
                        let tir_name: String = if self.fns.contains_key(other) {
                            other.to_string()
                        } else {
                            let bare = other.rsplit("::").next().unwrap_or(other);
                            if self.fns.contains_key(bare) {
                                bare.to_string()
                            } else {
                                other.to_string()
                            }
                        };
                        let f = resolved;
                        let tir = self.fns.get(&tir_name).expect("tir");
                        // sret only for complex returns
                        let caller_sret = !matches!(
                            tir.ret,
                            None | Some(TirTy::Unit) | Some(TirTy::I32)
                                | Some(TirTy::Bool) | Some(TirTy::U8)
                                | Some(TirTy::F32) | Some(TirTy::F64)
                        );
                        let mut cargs: Vec<BasicValueEnum<'ctx>> = Vec::new();
                        if caller_sret {
                            let sret = self
                                .builder
                                .build_alloca(
                                    self.ctx.i8_type().array_type(24),
                                    "sret",
                                )
                                .expect("alloca");
                            cargs.push(sret.into());
                        }
                        for a in &argv {
                            cargs.push(match a {
                                V::Flt(f) => (*f).into(),
                                V::Int(i) => (*i).into(),
                                V::Str(p, l) => {
                                    // pass the String by copy
                                    let st = self
                                        .builder
                                        .build_alloca(
                                            self.ctx.struct_type(
                                                &[ptr(self.ctx).into(), i32_ty(self.ctx).into()],
                                                false,
                                            ),
                                            "arg",
                                        )
                                        .expect("alloca");
                                    let arg_ty: BasicTypeEnum = self
                                        .ctx
                                        .struct_type(&[ptr(self.ctx).into(), i32_ty(self.ctx).into()], false)
                                        .into();
                                    let p1 = unsafe {
                                        self.builder.build_struct_gep(arg_ty, st, 0, "p")
                                    }
                                    .expect("gep");
                                    let l1 = unsafe {
                                        self.builder
                                            .build_struct_gep(arg_ty, st, 1, "l")
                                    }
                                    .expect("gep");
                                    self.builder.build_store(p1, *p).expect("st");
                                    self.builder.build_store(l1, *l).expect("st");
                                    st.into()
                                }
                                V::StructPtr(pv) => (*pv).into(),
                                other => {
                            let kn = match &other {
                                V::Str(_, _) => "Str",
                                V::Int(_) => "Int",
                                V::Flt(_) => "Flt",
                                V::Bool(_) => "Bool",
                                V::Unit => "Unit",
                                V::Vec(_, _) => "Vec",
                                V::Res(_, _) => "Res",
                                V::StructPtr(_) => "StructPtr",
                                V::Handle(_) => "Handle",
                            };
                            panic!("unsupported argument in v0.2 codegen (call `{}`, kind={})", tir_name, kn)
                        }
                            });
                        }
                        let call_res = self.builder.build_call(f, &cargs.iter().map(|v| (*v).into()).collect::<Vec<_>>(), "call").expect("call");
                        if caller_sret {
                            let k = tir
                                .ret
                                .as_ref()
                                .and_then(|t| match t {
                                    TirTy::ResultOf(a, _) => Some(res_kind_of(a)),
                                    _ => None,
                                })
                                .unwrap_or(0u8);
                            V::Res(cargs[0].into_pointer_value(), k)
                        } else if tir.ret.is_some() {
                            match call_res.try_as_basic_value() {
                                inkwell::values::ValueKind::Basic(b) => {
                                    if b.is_int_value() {
                                        V::Int(b.into_int_value())
                                    } else if b.is_float_value() {
                                        V::Flt(b.into_float_value())
                                    } else {
                                        V::Unit
                                    }
                                }
                                _ => V::Unit,
                            }
                        } else {
                            V::Unit
                        }
                    }
                }
            }
            TExpr::Method(recv, name, args) => {
                let rv = self.compile_texpr(recv);
                if std::env::var("TESSEL_DEBUG").is_ok() {
                    eprintln!("[cg] method {} rv_kind={}", name, match &rv {
                        V::Int(_) => "Int", V::Flt(_) => "Flt", V::Str(_, _) => "Str",
                        V::Bool(_) => "Bool", V::Unit => "Unit", _ => "other",
                    });
                }
                let argv: Vec<V<'ctx>> = args.iter().map(|a| self.compile_texpr(a)).collect();
                match (rv, name.as_str()) {
                    (V::Str(p, l), "parse") => {
                        // s.parse() -> Result<i32, String> via strtol + endptr
                        // (Tessel Strings are not NUL-terminated:
                        //  copy into a NUL-terminated buffer first)
                        let l64 = self
                            .builder
                            .build_int_cast_sign_flag(l, i64_ty(self.ctx), false, "l64")
                            .expect("cast");
                        let one = i64_ty(self.ctx).const_int(1, false);
                        let sz = self
                            .builder
                            .build_int_add(l64, one, "sz")
                            .expect("add");
                        let malloc = llvm::declare_extern(
                            self.module,
                            self.ctx,
                            "malloc",
                            Some(ptr(self.ctx).into()),
                            &[i64_ty(self.ctx).into()],
                        );
                        let buf = self
                            .builder
                            .build_call(malloc, &[sz.into()], "buf")
                            .expect("call")
                            .try_as_basic_value()
                            .basic()
                            .unwrap()
                            .into_pointer_value();
                        let memcpy = llvm::declare_extern(
                            self.module,
                            self.ctx,
                            "memcpy",
                            Some(ptr(self.ctx).into()),
                            &[ptr(self.ctx).into(), ptr(self.ctx).into(), i64_ty(self.ctx).into()],
                        );
                        let _ = self
                            .builder
                            .build_call(memcpy, &[buf.into(), p.into(), l64.into()], "mc")
                            .expect("call");
                        let last = unsafe {
                            self.builder.build_in_bounds_gep(
                                self.ctx.i8_type(),
                                buf,
                                &[l64.into()],
                                "last",
                            )
                        }
                        .expect("gep");
                        self.builder
                            .build_store(last, self.ctx.i8_type().const_int(0, false))
                            .expect("st");
                        let strtol = llvm::declare_extern(
                            self.module,
                            self.ctx,
                            "strtol",
                            Some(i64_ty(self.ctx).into()),
                            &[
                                ptr(self.ctx).into(),
                                ptr(self.ctx).into(),
                                i32_ty(self.ctx).into(),
                            ],
                        );
                        let endp = self
                            .builder
                            .build_alloca(ptr(self.ctx), "endp")
                            .expect("alloca");
                        let sv = self
                            .builder
                            .build_call(
                                strtol,
                                &[
                                    buf.into(),
                                    endp.into(),
                                    i32_ty(self.ctx).const_int(10, false).into(),
                                ],
                                "sv",
                            )
                            .expect("call")
                            .try_as_basic_value()
                            .basic()
                            .unwrap()
                            .into_int_value();
                        let iv = self
                            .builder
                            .build_int_truncate(sv, i32_ty(self.ctx), "iv")
                            .expect("trunc");
                        let endv = self
                            .builder
                            .build_load(ptr(self.ctx), endp, "endv")
                            .expect("ld")
                            .into_pointer_value();
                        let endc = self
                            .builder
                            .build_load(self.ctx.i8_type(), endv, "ec")
                            .expect("ld")
                            .into_int_value();
                        let nul = self.ctx.i8_type().const_int(0, false);
                        let is_nul = self
                            .builder
                            .build_int_compare(IPred::EQ, endc, nul, "isnul")
                            .expect("cmp");
                        let st = match self.ret_dest {
                            Some(d) => d,
                            None => self
                                .builder
                                .build_alloca(self.ctx.i8_type().array_type(24), "resv")
                                .expect("alloca"),
                        };
                        let cur_fn = self
                            .builder
                            .get_insert_block()
                            .and_then(|bb| bb.get_parent())
                            .expect("fn");
                        let ok_bb = self.ctx.append_basic_block(cur_fn, "p_ok");
                        let err_bb = self.ctx.append_basic_block(cur_fn, "p_err");
                        let end_bb = self.ctx.append_basic_block(cur_fn, "p_end");
                        self.builder
                            .build_conditional_branch(is_nul, ok_bb, err_bb)
                            .expect("br");
                        self.builder.position_at_end(ok_bb);
                        let tagp = unsafe {
                            self.builder.build_in_bounds_gep(
                                self.ctx.i8_type(),
                                st,
                                &[i64_ty(self.ctx).const_int(0, false).into()],
                                "tag",
                            )
                        }
                        .expect("gep");
                        self.builder
                            .build_store(tagp, self.ctx.i8_type().const_int(0, false))
                            .expect("st");
                        let vp = unsafe {
                            self.builder.build_in_bounds_gep(
                                self.ctx.i8_type(),
                                st,
                                &[i64_ty(self.ctx).const_int(8, false).into()],
                                "vp",
                            )
                        }
                        .expect("gep");
                        let vpi = self
                            .builder
                            .build_pointer_cast(
                                vp,
                                i32_ty(self.ctx).ptr_type(AddressSpace::from(0u16)),
                                "vpi",
                            )
                            .expect("pc");
                        self.builder.build_store(vpi, iv).expect("st");
                        self.builder
                            .build_unconditional_branch(end_bb)
                            .expect("br");
                        self.builder.position_at_end(err_bb);
                        let tagp2 = unsafe {
                            self.builder.build_in_bounds_gep(
                                self.ctx.i8_type(),
                                st,
                                &[i64_ty(self.ctx).const_int(0, false).into()],
                                "tag2",
                            )
                        }
                        .expect("gep");
                        self.builder
                            .build_store(tagp2, self.ctx.i8_type().const_int(1, false))
                            .expect("st");
                        let ep = const_str(
                            self.ctx,
                            self.module,
                            self.builder,
                            "perr",
                            "parse error",
                        );
                        let pp8 = unsafe {
                            self.builder.build_in_bounds_gep(
                                self.ctx.i8_type(),
                                st,
                                &[i64_ty(self.ctx).const_int(8, false).into()],
                                "pp8",
                            )
                        }
                        .expect("gep");
                        let ppc = self
                            .builder
                            .build_pointer_cast(pp8, ptr(self.ctx), "ppc")
                            .expect("pc");
                        self.builder.build_store(ppc, ep).expect("st");
                        let lp16 = unsafe {
                            self.builder.build_in_bounds_gep(
                                self.ctx.i8_type(),
                                st,
                                &[i64_ty(self.ctx).const_int(16, false).into()],
                                "lp16",
                            )
                        }
                        .expect("gep");
                        let lpc = self
                            .builder
                            .build_pointer_cast(
                                lp16,
                                i32_ty(self.ctx).ptr_type(AddressSpace::from(0u16)),
                                "lpc",
                            )
                            .expect("pc");
                        self.builder
                            .build_store(lpc, i32_ty(self.ctx).const_int(11, false))
                            .expect("st");
                        self.builder
                            .build_unconditional_branch(end_bb)
                            .expect("br");
                        self.builder.position_at_end(end_bb);
                        V::Res(st, 0u8)
                    }
                    (V::Str(p, l), "to_uppercase") => {
                        let h = self.emit_str_upper();
                        let st = self
                            .builder
                            .build_alloca(
                                self.ctx
                                    .struct_type(&[ptr(self.ctx).into(), i32_ty(self.ctx).into()], false),
                                "sret",
                            )
                            .expect("alloca");
                        self.builder
                            .build_call(h, &[st.into(), p.into(), l.into()], "call")
                            .expect("call");
                        let s_ty = self
                            .ctx
                            .struct_type(&[ptr(self.ctx).into(), i32_ty(self.ctx).into()], false);
                        let pv = unsafe {
                            self.builder.build_struct_gep(s_ty, st, 0, "p")
                        }
                        .expect("gep");
                        let lv = unsafe {
                            self.builder.build_struct_gep(s_ty, st, 1, "l")
                        }
                        .expect("gep");
                        V::Str(
                            self.builder.build_load(ptr(self.ctx), pv, "p").expect("ld").into_pointer_value(),
                            self.builder.build_load(i32_ty(self.ctx), lv, "l").expect("ld").into_int_value(),
                        )
                    }
                    (V::Str(p, l), "split") => {
                        let h = self.emit_str_split();
                        let st = self
                            .builder
                            .build_alloca(
                                self.ctx.struct_type(
                                    &[ptr(self.ctx).into(), i64_ty(self.ctx).into(), i64_ty(self.ctx).into()],
                                    false,
                                ),
                                "vret",
                            )
                            .expect("alloca");
                        let (sp, sl) = match argv.first() {
                            Some(V::Str(sp, sl)) => (*sp, *sl),
                            _ => (p, l),
                        };
                        self.builder
                            .build_call(h, &[st.into(), p.into(), l.into(), sp.into(), sl.into()], "call")
                            .expect("call");
                        V::Vec(st, i64_ty(self.ctx).const_int(0, false))
                    }
                    (V::Str(_, _), "to_string") => rv,
                    (V::Flt(_), "to_string") => self.to_string_of(rv),
                    // bool.to_string: constant select between "true" and "false"
                    (V::Bool(_), "to_string") => {
                        if let V::Bool(bv) = rv {
                            let tp =
                                const_str(self.ctx, self.module, self.builder, "bs_t", "true");
                            let fp =
                                const_str(self.ctx, self.module, self.builder, "bs_f", "false");
                            let tl = i32_ty(self.ctx).const_int(4, false);
                            let fl = i32_ty(self.ctx).const_int(5, false);
                            let p = self
                                .builder
                                .build_select(bv, tp, fp, "bs")
                                .expect("sel")
                                .into_pointer_value();
                            let l = self
                                .builder
                                .build_select(bv, tl, fl, "bl")
                                .expect("sel")
                                .into_int_value();
                            V::Str(p, l)
                        } else {
                            V::Unit
                        }
                    }
                    (V::Int(_), "to_string") => {
                        let h = self.emit_i32_str_h();
                        let sret = self
                            .builder
                            .build_alloca(
                                self.ctx.struct_type(
                                    &[ptr(self.ctx).into(), i32_ty(self.ctx).into()],
                                    false,
                                ),
                                "s",
                            )
                            .expect("alloca");
                        if let V::Int(iv) = rv {
                            self.builder
                                .build_call(h, &[sret.into(), iv.into()], "call")
                                .expect("call");
                        }
                        let s_ty = self.ctx.struct_type(&[ptr(self.ctx).into(), i32_ty(self.ctx).into()], false);
                        let p = unsafe {
                            self.builder.build_struct_gep(s_ty, sret, 0, "p").expect("gep")
                        };
                        let lp = unsafe {
                            self.builder.build_struct_gep(s_ty, sret, 1, "l").expect("gep")
                        };
                        let pv = self.builder.build_load(ptr(self.ctx), p, "p").expect("ld").into_pointer_value();
                        let lv = self.builder.build_load(i32_ty(self.ctx), lp, "l").expect("ld").into_int_value();
                        V::Str(pv, lv)
                    }
                    (V::Vec(st, _tag), "len") => {
                        // Vec {ptr, len, cap} by reference: field 1 (i64)
                        let v_ty = self.ctx.struct_type(
                            &[ptr(self.ctx).into(), i64_ty(self.ctx).into(), i64_ty(self.ctx).into()],
                            false,
                        );
                        let lp = unsafe {
                            self.builder.build_struct_gep(v_ty, st, 1, "vlp")
                        }
                        .expect("gep");
                        let lv = self
                            .builder
                            .build_load(i64_ty(self.ctx), lp, "vl")
                            .expect("ld")
                            .into_int_value();
                        let l32 = self
                            .builder
                            .build_int_truncate(lv, i32_ty(self.ctx), "vl32")
                            .expect("trunc");
                        V::Int(l32)
                    }
                    // no-op: identity iterator (for-in iterates the Vec directly)
                    (v @ V::Vec(_, _), "iter") => v,
                    // opaque Instant (malloced ptr): .elapsed_ms() -> i32
                    (V::Handle(h), "elapsed_ms") => {
                        self.ir_call("tessel_instant_elapsed_ms", &[h.into()])
                    }
                    _ => {
                        eprintln!(
                            "warning: method `{}` not supported at codegen, result ignored",
                            name
                        );
                        V::Unit
                    }
                }
            }
            TExpr::Bin(op, a, b) => {
                let (av, bv) = (self.compile_texpr(a), self.compile_texpr(b));
                // Int→Flt coercion when the other side is floating
                let (av, bv) = match (&av, &bv) {
                    (V::Int(_), V::Flt(_)) => (self.int_to_flt(av), bv),
                    (V::Flt(_), V::Int(_)) => (av, self.int_to_flt(bv)),
                    _ => (av, bv),
                };
                match (op.as_str(), av, bv) {
                    ("+", V::Str(ap, al), V::Str(bp, bl)) => {
                        let h = self.emit_str_cat();
                        let st = self
                            .builder
                            .build_alloca(
                                self.ctx
                                    .struct_type(&[ptr(self.ctx).into(), i32_ty(self.ctx).into()], false),
                                "cret",
                            )
                            .expect("alloca");
                        self.builder
                            .build_call(h, &[st.into(), ap.into(), al.into(), bp.into(), bl.into()], "call")
                            .expect("call");
                        let s_ty = self
                            .ctx
                            .struct_type(&[ptr(self.ctx).into(), i32_ty(self.ctx).into()], false);
                        let pv = unsafe {
                            self.builder.build_struct_gep(s_ty, st, 0, "p")
                        }
                        .expect("gep");
                        let lv = unsafe {
                            self.builder.build_struct_gep(s_ty, st, 1, "l")
                        }
                        .expect("gep");
                        V::Str(
                            self.builder.build_load(ptr(self.ctx), pv, "p").expect("ld").into_pointer_value(),
                            self.builder.build_load(i32_ty(self.ctx), lv, "l").expect("ld").into_int_value(),
                        )
                    }
                    ("+", V::Flt(x), V::Flt(y)) => V::Flt(
                        self.builder
                            .build_float_add(x, y, "fadd")
                            .expect("add"),
                    ),
                    ("+", V::Int(x), V::Int(y)) => V::Int(
                        self.builder
                            .build_int_add(x, y, "iadd")
                            .expect("add"),
                    ),
                    ("-", V::Flt(x), V::Flt(y)) => V::Flt(
                        self.builder.build_float_sub(x, y, "fsub").expect("sub"),
                    ),
                    ("*", V::Flt(x), V::Flt(y)) => V::Flt(
                        self.builder.build_float_mul(x, y, "fmul").expect("mul"),
                    ),
                    ("/", V::Flt(x), V::Flt(y)) => V::Flt(
                        self.builder.build_float_div(x, y, "fdiv").expect("div"),
                    ),
                    ("==", V::Flt(x), V::Flt(y)) => V::Bool(
                        self.builder
                            .build_float_compare(FPred::OEQ, x, y, "feq")
                            .expect("cmp"),
                    ),
                    ("==", V::Int(x), V::Int(y)) => V::Bool(
                        self.builder
                            .build_int_compare(IPred::EQ, x, y, "ieq")
                            .expect("cmp"),
                    ),
                    ("==", V::Str(xp, xl), V::Str(yp, yl)) => {
                        let strcmp = self.module.get_function("strcmp").unwrap_or_else(|| {
                            llvm::declare_extern(
                                self.module,
                                self.ctx,
                                "strcmp",
                                Some(BasicTypeEnum::IntType(i32_ty(self.ctx))),
                                &[ptr(self.ctx).into(), ptr(self.ctx).into()],
                            )
                        });
                        let r = self
                            .builder
                            .build_call(strcmp, &[xp.into(), yp.into()], "sc")
                            .expect("call")
                            .try_as_basic_value()
                            .expect_basic("r")
                            .into_int_value();
                        V::Bool(
                            self.builder
                                .build_int_compare(IPred::EQ, r, i32_ty(self.ctx).const_int(0, false), "eq")
                                .expect("cmp"),
                        )
                    }
                    // generic arithmetic (Phase 3: impl bodies, etc.)
                    ("+" | "-" | "*" | "/" | "%", V::Flt(af), V::Flt(bf)) => {
                        let v = match op.as_str() {
                            "+" => self.builder.build_float_add(af, bf, "fa").expect("fadd"),
                            "-" => self.builder.build_float_sub(af, bf, "fs").expect("fsub"),
                            "*" => self.builder.build_float_mul(af, bf, "fm").expect("fmul"),
                            "/" => self.builder.build_float_div(af, bf, "fd").expect("fdiv"),
                            _ => self.builder.build_float_div(af, bf, "fd").expect("fdiv"),
                        };
                        V::Flt(v)
                    }
                    ("+" | "-" | "*" | "/" | "%", V::Int(ai), V::Int(bi)) => {
                        let v = match op.as_str() {
                            "+" => self.builder.build_int_add(ai, bi, "ia").expect("iadd"),
                            "-" => self.builder.build_int_sub(ai, bi, "is").expect("isub"),
                            "*" => self.builder.build_int_mul(ai, bi, "im").expect("imul"),
                            "/" => self
                                .builder
                                .build_int_signed_div(ai, bi, "id")
                                .expect("idiv"),
                            _ => self
                                .builder
                                .build_int_signed_rem(ai, bi, "ir")
                                .expect("irem"),
                        };
                        V::Int(v)
                    }
                    // comparisons (Phase 3: handlers with if attempt < 3 ...)
                    (o @ ("<" | ">" | "<=" | ">=" | "==" | "!="), V::Int(ai), V::Int(bi)) => {
                        let pred = match o {
                            "<" => IPred::SLT,
                            ">" => IPred::SGT,
                            "<=" => IPred::SLE,
                            ">=" => IPred::SGE,
                            "==" => IPred::EQ,
                            _ => IPred::NE,
                        };
                        V::Bool(
                            self.builder
                                .build_int_compare(pred, ai, bi, "cmp")
                                .expect("cmp"),
                        )
                    }
                    (o @ ("<" | ">" | "<=" | ">=" | "==" | "!="), V::Flt(af), V::Flt(bf)) => {
                        let pred = match o {
                            "<" => FPred::OLT,
                            ">" => FPred::OGT,
                            "<=" => FPred::OLE,
                            ">=" => FPred::OGE,
                            "==" => FPred::OEQ,
                            _ => FPred::ONE,
                        };
                        V::Bool(
                            self.builder
                                .build_float_compare(pred, af, bf, "fcmp")
                                .expect("fcmp"),
                        )
                    }
                    (other, _, _) => panic!("unsupported v0.2 operation: `{}`", other),
                }
            }
            TExpr::Ok_(inner) => {
                let v = self.compile_texpr(inner);
                let st = match self.ret_dest {
                    Some(d) => d,
                    None => self
                        .builder
                        .build_alloca(self.ctx.i8_type().array_type(24), "okv")
                        .expect("alloca"),
                };
                let okkind = match v {
                    V::Int(_) => 0u8,
                    V::Bool(_) => 4u8,
                    V::Flt(_) => 2u8,
                    V::Str(_, _) => 1u8,
                    _ => 0u8,
                };
                let tagp = unsafe {
                    self.builder
                        .build_in_bounds_gep(self.ctx.i8_type(), st, &[i64_ty(self.ctx).const_int(0, false).into()], "tag")
                }
                .expect("gep");
                self.builder
                    .build_store(tagp, self.ctx.i8_type().const_int(0, false))
                    .expect("st");
                match v {
                    V::Int(i) => {
                        let off8 = unsafe {
                            self.builder
                                .build_in_bounds_gep(self.ctx.i8_type(), st, &[i64_ty(self.ctx).const_int(8, false).into()], "p8")
                        }
                        .expect("gep");
                        let ip = self
                            .builder
                            .build_pointer_cast(off8, self.ctx.i32_type().ptr_type(AddressSpace::from(0u16)), "ip").expect("pc");
                        self.builder.build_store(ip, i).expect("st");
                    }
                    V::Bool(b) => {
                        let off8 = unsafe {
                            self.builder
                                .build_in_bounds_gep(self.ctx.i8_type(), st, &[i64_ty(self.ctx).const_int(8, false).into()], "p8")
                        }
                        .expect("gep");
                        let bp = self
                            .builder
                            .build_pointer_cast(off8, self.ctx.bool_type().ptr_type(AddressSpace::from(0u16)), "bp").expect("pc");
                        self.builder.build_store(bp, b).expect("st");
                    }
                    V::Flt(f) => {
                        let off8 = unsafe {
                            self.builder
                                .build_in_bounds_gep(self.ctx.i8_type(), st, &[i64_ty(self.ctx).const_int(8, false).into()], "p8")
                        }
                        .expect("gep");
                        let f64p = self
                            .builder
                            .build_pointer_cast(off8, self.ctx.f64_type().ptr_type(AddressSpace::from(0u16)), "f64p").expect("pc");
                        self.builder.build_store(f64p, f).expect("st");
                    }
                    V::Str(p, l) => {
                        let off8 = unsafe {
                            self.builder
                                .build_in_bounds_gep(self.ctx.i8_type(), st, &[i64_ty(self.ctx).const_int(8, false).into()], "p8")
                        }
                        .expect("gep");
                        let pp = self.builder.build_pointer_cast(off8, ptr(self.ctx), "pp").expect("pc");
                        self.builder.build_store(pp, p).expect("st");
                        let lp = unsafe {
                            self.builder
                                .build_in_bounds_gep(self.ctx.i8_type(), st, &[i64_ty(self.ctx).const_int(16, false).into()], "p16")
                        }
                        .expect("gep");
                        let lpv = self
                            .builder
                            .build_pointer_cast(lp, self.ctx.i32_type().ptr_type(AddressSpace::from(0u16)), "lpv").expect("pc");
                        self.builder.build_store(lpv, l).expect("st");
                    }
                    _ => {}
                }
                V::Res(st, okkind)
            }
            TExpr::Err_(inner) => {
                let v = self.compile_texpr(inner);
                let st = match self.ret_dest {
                    Some(d) => d,
                    None => self
                        .builder
                        .build_alloca(self.ctx.i8_type().array_type(24), "errv")
                        .expect("alloca"),
                };
                let tagp = unsafe {
                    self.builder
                        .build_in_bounds_gep(self.ctx.i8_type(), st, &[i64_ty(self.ctx).const_int(0, false).into()], "tag")
                }
                .expect("gep");
                self.builder
                    .build_store(tagp, self.ctx.i8_type().const_int(1, false))
                    .expect("st");
                if let V::Str(p, l) = v {
                    let off8 = unsafe {
                        self.builder
                            .build_in_bounds_gep(self.ctx.i8_type(), st, &[i64_ty(self.ctx).const_int(8, false).into()], "p8")
                    }
                    .expect("gep");
                    let pp = self
                        .builder
                        .build_pointer_cast(off8, ptr(self.ctx), "pp").expect("pc");
                    self.builder.build_store(pp, p).expect("st");
                    let lp = unsafe {
                        self.builder
                            .build_in_bounds_gep(self.ctx.i8_type(), st, &[i64_ty(self.ctx).const_int(16, false).into()], "p16")
                    }
                    .expect("gep");
                    let lpv = self
                        .builder
                        .build_pointer_cast(lp, self.ctx.i32_type().ptr_type(AddressSpace::from(0u16)), "lpv").expect("pc");
                    self.builder.build_store(lpv, l).expect("st");
                }
                V::Res(st, 1u8)
            }
            TExpr::Match(scrut, arms) => {
                if std::env::var("TESSEL_DEBUG").is_ok() {
                    eprintln!("[cg] match arms={} scrut_compiled", arms.len());
                }
                let sv = self.compile_texpr(scrut);
                match sv {
                    V::Res(res, rkind) => {
                        let tagp = unsafe {
                            self.builder
                                .build_in_bounds_gep(self.ctx.i8_type(), res, &[i64_ty(self.ctx).const_int(0, false).into()], "tag")
                        }
                        .expect("gep");
                        let tag = self
                            .builder
                            .build_load(self.ctx.i8_type(), tagp, "tag")
                            .expect("ld")
                            .into_int_value();
                        let cur_fn = self
                            .builder
                            .get_insert_block()
                            .and_then(|bb| bb.get_parent())
                            .expect("fn");
                        let end = self.ctx.append_basic_block(cur_fn, "match_end");
                        let mut value_phis: Vec<BasicValueEnum<'ctx>> = Vec::new();
                        let mut first = true;
                        let mut prev_end: Option<inkwell::basic_block::BasicBlock<'ctx>> = None;
                        for (pat, body) in arms {
                            let pat_c = pat.clone();
                            let cond = match &pat_c {
                                TPat::Ok_(_) => self
                                    .builder
                                    .build_int_compare(IPred::EQ, tag, self.ctx.i8_type().const_int(0, false), "c")
                                    .expect("cmp"),
                                TPat::Err_(_) => self
                                    .builder
                                    .build_int_compare(IPred::EQ, tag, self.ctx.i8_type().const_int(1, false), "c")
                                    .expect("cmp"),
                                TPat::Some_(_) => self
                                    .builder
                                    .build_int_compare(IPred::EQ, tag, self.ctx.i8_type().const_int(0, false), "c")
                                    .expect("cmp"),
                                TPat::None_ => self
                                    .builder
                                    .build_int_compare(IPred::EQ, tag, self.ctx.i8_type().const_int(1, false), "c")
                                    .expect("cmp"),
                                _ => self.ctx.bool_type().const_int(1, false),
                            };
                            let arm_bb = self.ctx.append_basic_block(cur_fn, "arm");
                            let next = self.ctx.append_basic_block(cur_fn, "next_arm");
                            self.builder
                                .build_conditional_branch(cond, arm_bb, next)
                                .expect("br");
                            self.builder.position_at_end(arm_bb);
                            // bind the payload
                            match &pat_c {
                                TPat::Ok_(box_v) if matches!(&**box_v, TPat::Bind(_)) => {
                                    let off8 = unsafe {
                                        self.builder.build_in_bounds_gep(
                                            self.ctx.i8_type(),
                                            res,
                                            &[i64_ty(self.ctx).const_int(8, false).into()],
                                            "p8",
                                        )
                                    }
                                    .expect("gep");
                                    if let TPat::Bind(v) = &**box_v {
                                        match rkind {
                                            0u8 => {
                                                let ip = self.builder
                                                    .build_pointer_cast(off8, i32_ty(self.ctx).ptr_type(AddressSpace::from(0u16)), "ip")
                                                    .expect("pc");
                                                let iv = self.builder
                                                    .build_load(i32_ty(self.ctx), ip, "iv")
                                                    .expect("ld")
                                                    .into_int_value();
                                                self.vars.insert(v.clone(), V::Int(iv));
                                            }
                                            1u8 => {
                                                let pp = self.builder
                                                    .build_pointer_cast(off8, ptr(self.ctx), "pp")
                                                    .expect("pc");
                                                let pv = self.builder
                                                    .build_load(ptr(self.ctx), pp, "pv")
                                                    .expect("ld")
                                                    .into_pointer_value();
                                                let off16 = unsafe {
                                                    self.builder.build_in_bounds_gep(
                                                        self.ctx.i8_type(),
                                                        res,
                                                        &[i64_ty(self.ctx).const_int(16, false).into()],
                                                        "p16",
                                                    )
                                                }
                                                .expect("gep");
                                                let lp = self.builder
                                                    .build_pointer_cast(off16, i32_ty(self.ctx).ptr_type(AddressSpace::from(0u16)), "lp")
                                                    .expect("pc");
                                                let lv = self.builder
                                                    .build_load(i32_ty(self.ctx), lp, "lv")
                                                    .expect("ld")
                                                    .into_int_value();
                                                self.vars.insert(v.clone(), V::Str(pv, lv));
                                            }
                                            4u8 => {
                                                let bp = self.builder
                                                    .build_pointer_cast(off8, self.ctx.bool_type().ptr_type(AddressSpace::from(0u16)), "bp")
                                                    .expect("pc");
                                                let bv = self.builder
                                                    .build_load(self.ctx.bool_type(), bp, "bv")
                                                    .expect("ld")
                                                    .into_int_value();
                                                self.vars.insert(v.clone(), V::Bool(bv));
                                            }
                                            // NB: kind 3 (f32) is stored by Ok_ as f64 like
                                            // kind 2 (float = double convention in LLVM, see
                                            // ensure_signature / tessel_f32_str) -> read f64
                                            // too, otherwise the payload truncates to 0 (result_demo bug).
                                            _ => {
                                                let f64p = self.builder
                                                    .build_pointer_cast(off8, self.ctx.f64_type().ptr_type(AddressSpace::from(0u16)), "f64p")
                                                    .expect("pc");
                                                let f64v = self.builder
                                                    .build_load(self.ctx.f64_type(), f64p, "v")
                                                    .expect("ld")
                                                    .into_float_value();
                                                self.vars.insert(v.clone(), V::Flt(f64v));
                                            }
                                        }
                                    }
                                }
                                TPat::Err_(box_v) if matches!(&**box_v, TPat::Bind(_)) => {
                                    let off8 = unsafe {
                                        self.builder.build_in_bounds_gep(
                                            self.ctx.i8_type(),
                                            res,
                                            &[i64_ty(self.ctx).const_int(8, false).into()],
                                            "p8",
                                        )
                                    }
                                    .expect("gep");
                                    let pp = self
                                        .builder
                                        .build_pointer_cast(off8, ptr(self.ctx), "pp")
                                        .expect("pc");
                                    let p = self
                                        .builder
                                        .build_load(ptr(self.ctx), pp, "p")
                                        .expect("ld")
                                        .into_pointer_value();
                                    let off12 = unsafe {
                                        self.builder.build_in_bounds_gep(
                                            self.ctx.i8_type(),
                                            res,
                                            &[i64_ty(self.ctx).const_int(16, false).into()],
                                            "p12",
                                        )
                                    }
                                    .expect("gep");
                                    let lpv = self
                                        .builder
                                        .build_pointer_cast(off12, self.ctx.i32_type().ptr_type(AddressSpace::from(0u16)), "lpv")
                                        .expect("pc");
                                    let l = self
                                        .builder
                                        .build_load(self.ctx.i32_type(), lpv, "l")
                                        .expect("ld")
                                        .into_int_value();
                                    if let TPat::Bind(v) = &**box_v {
                                        self.vars.insert(v.clone(), V::Str(p, l));
                                    }
                                }
                                TPat::Some_(box_v) if matches!(&**box_v, TPat::Bind(_)) => {
                                    if let TPat::Bind(v) = &**box_v {
                                        self.vars.insert(v.clone(), V::Res(res, rkind));
                                    }
                                }
                                TPat::Bind(v) => {
                                    self.vars.insert(v.clone(), sv);
                                }
                                _ => {}
                            }
                            let rv = self.compile_texpr(body);
                            match rv {
                                V::Str(p, l) => {
                                    value_phis.push(p.into());
                                    value_phis.push(l.into());
                                }
                                V::Flt(f) => value_phis.push(f.into()),
                                _ => {}
                            }
                            let _ = first;
                            first = false;
                            self.builder.build_unconditional_branch(end).expect("br");
                            prev_end = Some(end);
                            self.builder.position_at_end(next);
                        }
                        // end with no arm taken: unreachable
                        if let Some(_) = prev_end {
                            let _ = prev_end;
                        }
                        self.builder.build_unreachable().expect("unreach");
                        self.builder.position_at_end(end);
                        V::Unit
                    }
                    _ => V::Unit,
                }
            }
            TExpr::Unit => V::Unit,
            TExpr::Ref(inner) => self.compile_texpr(inner),
            TExpr::StructLit(name, fields) => {
                // fields stored uniformly as f64 (8 bytes/field)
                let n = fields.len().max(1) as u64;
                let st = self
                    .builder
                    .build_array_alloca(self.ctx.f64_type(), i64_ty(self.ctx).const_int(n, false), "st")
                    .expect("alloca");
                for (i, (_f, e)) in fields.iter().enumerate() {
                    let v = self.compile_texpr(e);
                    if let V::Flt(fv) = v {
                        let off = unsafe {
                            self.builder
                                .build_in_bounds_gep(self.ctx.f64_type(), st, &[i64_ty(self.ctx).const_int(i as u64, false).into()], "off")
                        }
                        .expect("gep");
                        self.builder.build_store(off, fv).expect("st");
                    }
                }
                V::StructPtr(st)
            }
            TExpr::Field(tname, fname, recv) => {
                let rv = self.compile_texpr(recv);
                if let V::StructPtr(ptr) = rv {
                    let idx = self.field_index(tname, fname);
                    let off = unsafe {
                        self.builder
                            .build_in_bounds_gep(self.ctx.f64_type(), ptr, &[i64_ty(self.ctx).const_int(idx, false).into()], "off")
                    }
                    .expect("gep");
                    let v = self
                        .builder
                        .build_load(self.ctx.f64_type(), off, fname)
                        .expect("ld")
                        .into_float_value();
                    V::Flt(v)
                } else {
                    V::Flt(self.ctx.f64_type().const_zero())
                }
            }
            TExpr::Not(inner) => {
                let v = self.compile_texpr(inner);
                match v {
                    V::Bool(b) => {
                        V::Bool(self.builder.build_not(b, "not").expect("not"))
                    }
                    _ => panic!("`!`: expected a boolean"),
                }
            }
            TExpr::Cast(ty, inner) => {
                let v = self.compile_texpr(inner);
                match (ty.as_str(), v) {
                    ("i32" | "usize" | "u8" | "bool" | "i64", V::Flt(f)) => {
                        let i = self
                            .builder
                            .build_cast(inkwell::values::InstructionOpcode::FPToSI, f, i32_ty(self.ctx), "f2i")
                            .expect("f2i");
                        V::Int(i.into_int_value())
                    }
                    ("f32" | "f64", V::Int(i)) => {
                        let f = self
                            .builder
                            .build_cast(inkwell::values::InstructionOpcode::SIToFP, i, self.ctx.f64_type(), "i2f")
                            .expect("i2f");
                        V::Flt(f.into_float_value())
                    }
                    (_, other) => other,
                }
            }
            TExpr::Question(inner) => {
                // `?`: scalar -> direct; Result (sret block) -> Err => exit
                let v = self.compile_texpr(inner);
                match v {
                    V::Res(res, qkind) => {
                        let tagp = unsafe {
                            self.builder
                                .build_in_bounds_gep(self.ctx.i8_type(), res, &[i64_ty(self.ctx).const_int(0, false).into()], "qtag")
                        }
                        .expect("gep");
                        let tag = self
                            .builder
                            .build_load(self.ctx.i8_type(), tagp, "qtagl")
                            .expect("ld")
                            .into_int_value();
                        let is_err = self
                            .builder
                            .build_int_compare(
                                IPred::NE,
                                tag,
                                self.ctx.i8_type().const_int(0, false),
                                "qerr",
                            )
                            .expect("cmp");
                        let cur_fn = self
                            .builder
                            .get_insert_block()
                            .and_then(|bb| bb.get_parent())
                            .expect("fn");
                        let ok_bb = self.ctx.append_basic_block(cur_fn, "q_ok");
                        let err_bb = self.ctx.append_basic_block(cur_fn, "q_err");
                        let end_bb = self.ctx.append_basic_block(cur_fn, "q_end");
                        self.builder
                            .build_conditional_branch(is_err, err_bb, ok_bb)
                            .expect("br");
                        self.builder.position_at_end(err_bb);
                        let exit = self.module.get_function("exit").unwrap_or_else(|| {
                            llvm::declare_extern(
                                self.module,
                                self.ctx,
                                "exit",
                                None,
                                &[i32_ty(self.ctx).into()],
                            )
                        });
                        let _ = self.builder.build_call(
                            exit,
                            &[i32_ty(self.ctx).const_int(1, false).into()],
                            "ex",
                        );
                        self.builder.build_unreachable().expect("unreachable");
                        self.builder.position_at_end(ok_bb);
                        // Ok(v): payload at offset 8, type per kind
                        let vp = unsafe {
                            self.builder
                                .build_in_bounds_gep(self.ctx.i8_type(), res, &[i64_ty(self.ctx).const_int(8, false).into()], "qv")
                        }
                        .expect("gep");
                        self.builder.build_unconditional_branch(end_bb).expect("br");
                        self.builder.position_at_end(end_bb);
                        match qkind {
                            1u8 => {
                                let pp = self.builder
                                    .build_pointer_cast(vp, ptr(self.ctx), "qpp")
                                    .expect("pc");
                                let pv = self.builder
                                    .build_load(ptr(self.ctx), pp, "qpv")
                                    .expect("ld")
                                    .into_pointer_value();
                                let off16 = unsafe {
                                    self.builder.build_in_bounds_gep(self.ctx.i8_type(), res, &[i64_ty(self.ctx).const_int(16, false).into()], "qoff16")
                                }
                                .expect("gep");
                                let lp = self.builder
                                    .build_pointer_cast(off16, i32_ty(self.ctx).ptr_type(AddressSpace::from(0u16)), "qlp")
                                    .expect("pc");
                                let lv = self.builder
                                    .build_load(i32_ty(self.ctx), lp, "qlv")
                                    .expect("ld")
                                    .into_int_value();
                                V::Str(pv, lv)
                            }
                            2u8 | 3u8 => {
                                let fp = self.builder
                                    .build_pointer_cast(vp, self.ctx.f64_type().ptr_type(AddressSpace::from(0u16)), "qfp")
                                    .expect("pc");
                                let fv = self.builder
                                    .build_load(self.ctx.f64_type(), fp, "qfv")
                                    .expect("ld")
                                    .into_float_value();
                                V::Flt(fv)
                            }
                            4u8 => {
                                let bp = self.builder
                                    .build_pointer_cast(vp, self.ctx.bool_type().ptr_type(AddressSpace::from(0u16)), "qbp")
                                    .expect("pc");
                                let bv = self.builder
                                    .build_load(self.ctx.bool_type(), bp, "qbv")
                                    .expect("ld")
                                    .into_int_value();
                                V::Bool(bv)
                            }
                            _ => {
                                let vpi = self.builder
                                    .build_pointer_cast(vp, i32_ty(self.ctx).ptr_type(AddressSpace::from(0u16)), "qvpi")
                                    .expect("pc");
                                let vi = self.builder
                                    .build_load(i32_ty(self.ctx), vpi, "qvl")
                                    .expect("ld")
                                    .into_int_value();
                                V::Int(vi)
                            }
                        }
                    }
                    other => other,
                }
            }
        }
    }

    /// reload the current values of the loop slots into self.vars
    fn reload_loop_slots(&mut self) {
        let slots: Vec<(String, PointerValue<'ctx>)> = self
            .loop_slots
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        for (n, p) in slots {
            let iv = self
                .builder
                .build_load(i32_ty(self.ctx), p, "ls")
                .expect("ld");
            self.vars.insert(n, V::Int(iv.into_int_value()));
        }
    }

    /// Phase 4/5: pthread_create of a thunk that calls `fname(*fargs)`.
    /// Arguments captured in a heap buffer (1 slot of 8 bytes/arg, GEP
    /// typed i64/f64/ptr): i32/bool/u8, f32/f64, pointers (String, struct,
    /// Vec — alive during the join). Result: [value, tag] buffer.
    /// lowering of `await f(args)`: real ucontext coroutine. Generates a
    /// void(i64) thunk that truncates and calls f, then calls
    /// tessel_async_spawn_await(thunk, arg) (direct resumption to
    /// the caller at each yield point).
    fn gen_async_spawn_await(&mut self, fname: &str, fargs: &[TExpr]) -> V<'ctx> {
        let target = self
            .module
            .get_function(fname)
            .unwrap_or_else(|| panic!("Async::spawn_await: fn '{}' not found", fname));
        let nparams = self.fns.get(fname).map(|t| t.params.len()).unwrap_or(0);
        // v1 coroutines: integer scalar parameters, any count
        if let Some(tir) = self.fns.get(fname) {
            for (i, (pn, pt)) in tir.params.iter().enumerate() {
                if !matches!(pt, TirTy::I32 | TirTy::Bool | TirTy::U8) {
                    panic!(
                        "Async::spawn_await: parameter '{}' (#{} of '{}') must be i32 (v1 coroutines)",
                        pn,
                        i + 1,
                        fname
                    );
                }
            }
        }
        if fargs.len() != nparams {
            panic!(
                "Async::spawn_await: '{}' expects {} parameters, {} given",
                fname,
                nparams,
                fargs.len()
            );
        }
        // thunk void(i64 argbuf): unpacks the i32s and calls f, then sets
        // the return value via tessel_async_set_ret
        let i64t = i64_ty(self.ctx);
        let thunk_ty = self.ctx.void_type().fn_type(&[i64t.into()], false);
        let tname = format!("__coro_thunk_{}", fname);
        let thunk = self
            .module
            .get_function(&tname)
            .unwrap_or_else(|| self.module.add_function(&tname, thunk_ty, None));
        if thunk.get_first_basic_block().is_none() {
            let bb = self.ctx.append_basic_block(thunk, "entry");
            let tb = self.ctx.create_builder();
            tb.position_at_end(bb);
            let set_ret =
                crate::stdlib::get_or_declare(self.module, self.ctx, "tessel_async_set_ret");
            let p64 = thunk.get_nth_param(0).unwrap().into_int_value();
            let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> = Vec::new();
            for i in 0..nparams {
                let pptr = tb
                    .build_int_to_ptr(p64, ptr(self.ctx), "pptr")
                    .expect("inttoptr thunk");
                let off = self.ctx.i32_type().const_int((i * 4) as u64, false);
                let slot = unsafe {
                    tb.build_in_bounds_gep(self.ctx.i32_type(), pptr, &[off.into()], "slot")
                }
                .expect("gep thunk");
                let v = tb
                    .build_load(self.ctx.i32_type(), slot, "pv")
                    .expect("load thunk");
                cargs.push(v.into());
            }
            let cs = tb.build_call(target, cargs.as_slice(), "c").expect("call thunk");
            if let Some(r) = cs.try_as_basic_value().basic() {
                if r.is_int_value() {
                    let _ = tb.build_call(set_ret, &[r.into()], "sr").expect("setret");
                }
            }
            tb.build_return(None);
        }
        // caller: packs the args (i32) into a malloced buffer
        let arg64 = if nparams == 0 {
            i64t.const_int(0, false)
        } else {
            let bytes = (nparams * 4) as u64;
            let buf = self
                .builder
                .build_call(
                    crate::stdlib::get_or_declare(self.module, self.ctx, "malloc"),
                    &[i64t.const_int(bytes, false).into()],
                    "argbuf",
                )
                .expect("malloc argbuf")
                .try_as_basic_value()
                .basic()
                .unwrap()
                .into_pointer_value();
            for (i, a) in fargs.iter().enumerate() {
                let v = self.compile_texpr(a);
                let iv = match v {
                    V::Int(x) => x,
                    _ => panic!("Async::spawn_await: expected an i32 parameter"),
                };
                let off = self.ctx.i32_type().const_int((i * 4) as u64, false);
                let slot = unsafe {
                    self.builder
                        .build_in_bounds_gep(self.ctx.i32_type(), buf, &[off.into()], "slot")
                }
                .expect("gep arg");
                let v32 = self
                    .builder
                    .build_int_cast_sign_flag(iv, self.ctx.i32_type(), true, "arg32")
                    .expect("trunc arg");
                let _ = self.builder.build_store(slot, v32).expect("store arg");
            }
            self.builder
                .build_ptr_to_int(buf, i64t, "argi64")
                .expect("ptrtoint arg")
        };
        let tp = thunk.as_global_value().as_pointer_value();
        self.ir_call("tessel_async_spawn_await", &[tp.into(), arg64.into()])
    }

    fn gen_thread_spawn(&mut self, fname: &str, fargs: &[TExpr]) -> V<'ctx> {
        let target = self
            .module
            .get_function(fname)
            .unwrap_or_else(|| panic!("thread::spawn: fn '{}' not found", fname));
        #[derive(Clone, Copy, PartialEq)]
        enum PKind {
            Int,
            Flt,
            Ptr,
        }
        let param_kinds: Vec<PKind> = match self.fns.get(fname) {
            Some(tir) => tir
                .params
                .iter()
                .map(|(_, t)| match t {
                    TirTy::I32 | TirTy::Bool | TirTy::U8 => PKind::Int,
                    TirTy::F32 | TirTy::F64 => PKind::Flt,
                    _ => PKind::Ptr,
                })
                .collect(),
            None => Vec::new(),
        };
        let vals: Vec<V<'ctx>> = fargs.iter().map(|a| self.compile_texpr(a)).collect();
        if vals.len() != param_kinds.len() {
            panic!(
                "thread::spawn: {} argument(s) for {} parameter(s) of `{}`",
                vals.len(),
                param_kinds.len(),
                fname
            );
        }
        let i64t = i64_ty(self.ctx);
        let f64t = self.ctx.f64_type();
        let p8 = ptr(self.ctx);
        let malloc = self.module.get_function("malloc").unwrap_or_else(|| {
            llvm::declare_extern(
                self.module,
                self.ctx,
                "malloc",
                Some(BasicTypeEnum::PointerType(p8)),
                &[i64t.into()],
            )
        });
        let n_args = vals.len() as u64;
        let buf = self
            .builder
            .build_call(malloc, &[i64t.const_int(n_args * 8, false).into()], "cap")
            .expect("call")
            .try_as_basic_value()
            .expect_basic("cap")
            .into_pointer_value();
        // store each arg: slot i per the parameter kind
        for (i, (k, v)) in param_kinds.iter().zip(vals.iter()).enumerate() {
            match (k, v) {
                (PKind::Flt, V::Flt(f)) => {
                    let slot = unsafe {
                        self.builder
                            .build_in_bounds_gep(f64t, buf, &[i64t.const_int(i as u64, false).into()], "off")
                    }
                    .expect("gep");
                    self.builder.build_store(slot, *f).expect("st");
                }
                (PKind::Ptr, V::StructPtr(p)) | (PKind::Ptr, V::Vec(p, _)) | (PKind::Ptr, V::Str(p, _)) => {
                    let slot = unsafe {
                        self.builder
                            .build_in_bounds_gep(p8, buf, &[i64t.const_int(i as u64, false).into()], "off")
                    }
                    .expect("gep");
                    self.builder.build_store(slot, *p).expect("st");
                }
                (PKind::Ptr, _) => {
                    let slot = unsafe {
                        self.builder
                            .build_in_bounds_gep(p8, buf, &[i64t.const_int(i as u64, false).into()], "off")
                    }
                    .expect("gep");
                    self.builder.build_store(slot, p8.const_null()).expect("st");
                }
                (_, V::Int(iv)) | (_, V::Bool(iv)) => {
                    let slot = unsafe {
                        self.builder
                            .build_in_bounds_gep(i64t, buf, &[i64t.const_int(i as u64, false).into()], "off")
                    }
                    .expect("gep");
                    let v64 = self
                        .builder
                        .build_int_cast_sign_flag(*iv, i64t, false, "v64")
                        .expect("cast");
                    self.builder.build_store(slot, v64).expect("st");
                }
                (_, V::Flt(f)) => {
                    let slot = unsafe {
                        self.builder
                            .build_in_bounds_gep(f64t, buf, &[i64t.const_int(i as u64, false).into()], "off")
                    }
                    .expect("gep");
                    self.builder.build_store(slot, *f).expect("st");
                }
                _ => panic!("thread::spawn: non-marshalable argument"),
            }
        }
        // thunk : void* thunk(void* buf)
        let thunk_ty = p8.fn_type(&[p8.into()], false);
        let thunk_name = self.tmp("thunk");
        let th = self.module.add_function(&thunk_name, thunk_ty, None);
        let entry = self.ctx.append_basic_block(th, "entry");
        let cur_bb = self.builder.get_insert_block();
        self.builder.position_at_end(entry);
        let buf_p = th.get_nth_param(0).expect("buf").into_pointer_value();
        let mut cargs: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> = Vec::new();
        for (i, k) in param_kinds.iter().enumerate() {
            let idx = i64t.const_int(i as u64, false);
            let av: inkwell::values::BasicValueEnum<'ctx> = match k {
                PKind::Flt => {
                    let slot = unsafe {
                        self.builder
                            .build_in_bounds_gep(f64t, buf_p, &[idx], "toff")
                    }
                    .expect("gep");
                    self.builder.build_load(f64t, slot, "ta").expect("ld").into()
                }
                PKind::Ptr => {
                    let slot = unsafe {
                        self.builder
                            .build_in_bounds_gep(p8, buf_p, &[idx], "toff")
                    }
                    .expect("gep");
                    self.builder.build_load(p8, slot, "ta").expect("ld").into()
                }
                PKind::Int => {
                    let slot = unsafe {
                        self.builder
                            .build_in_bounds_gep(i64t, buf_p, &[idx], "toff")
                    }
                    .expect("gep");
                    let v64 = self
                        .builder
                        .build_load(i64t, slot, "ta")
                        .expect("ld")
                        .into_int_value();
                    self.builder
                        .build_int_truncate(v64, i32_ty(self.ctx), "ta32")
                        .expect("tr")
                        .into()
                }
            };
            cargs.push(av.into());
        }
        let call_r = self
            .builder
            .build_call(target, &cargs, "tr")
            .expect("call")
            .try_as_basic_value();
        // 16-byte result buffer: [raw value, tag] (0=int, 1=f64)
        let rbuf = self
            .builder
            .build_call(malloc, &[i64t.const_int(16, false).into()], "rbuf")
            .expect("call")
            .try_as_basic_value()
            .expect_basic("rbuf")
            .into_pointer_value();
        let tag: u64 = match call_r {
            inkwell::values::ValueKind::Basic(b) if b.is_float_value() => 1,
            _ => 0,
        };
        match call_r {
            inkwell::values::ValueKind::Basic(b) if b.is_float_value() => {
                let slot = unsafe {
                    self.builder
                        .build_in_bounds_gep(f64t, rbuf, &[i64t.const_int(0, false).into()], "vp")
                }
                .expect("gep");
                self.builder.build_store(slot, b.into_float_value()).expect("st");
            }
            inkwell::values::ValueKind::Basic(b) if b.is_int_value() => {
                let slot = unsafe {
                    self.builder
                        .build_in_bounds_gep(i64t, rbuf, &[i64t.const_int(0, false).into()], "vp")
                }
                .expect("gep");
                let v64 = self
                    .builder
                    .build_int_cast_sign_flag(b.into_int_value(), i64t, false, "rv64")
                    .expect("cast");
                self.builder.build_store(slot, v64).expect("st");
            }
            _ => {
                let slot = unsafe {
                    self.builder
                        .build_in_bounds_gep(i64t, rbuf, &[i64t.const_int(0, false).into()], "vp")
                }
                .expect("gep");
                self.builder
                    .build_store(slot, i64t.const_int(0, false))
                    .expect("st");
            }
        }
        let tslot = unsafe {
            self.builder
                .build_in_bounds_gep(i64t, rbuf, &[i64t.const_int(1, false).into()], "tp")
        }
        .expect("gep");
        self.builder
            .build_store(tslot, i64t.const_int(tag, false))
            .expect("st");
        let rbuf_val: inkwell::values::BasicValueEnum<'ctx> = rbuf.into();
        self.builder.build_return(Some(&rbuf_val)).expect("ret");
        if let Some(b) = cur_bb {
            self.builder.position_at_end(b);
        }
        // pthread_create(&tid, NULL, thunk, buf): buf = thunk context
        let pcreate = self.module.get_function("pthread_create").unwrap_or_else(|| {
            llvm::declare_extern(
                self.module,
                self.ctx,
                "pthread_create",
                Some(BasicTypeEnum::IntType(i32_ty(self.ctx))),
                &[p8.into(), p8.into(), p8.into(), p8.into()],
            )
        });
        let tid_ptr = self.builder.build_alloca(i64t, "tid").expect("alloca");
        let null = p8.const_null();
        let thunk_ptr = th.as_global_value().as_pointer_value();
        let _ = self.builder.build_call(
            pcreate,
            &[tid_ptr.into(), null.into(), thunk_ptr.into(), buf.into()],
            "pc",
        );
        let tid = self
            .builder
            .build_load(i64t, tid_ptr, "tid")
            .expect("ld")
            .into_int_value();
        V::Int(tid)
    }

    /// Phase 4/5: pthread_join -> thread result (raw i64 -> i32; the
    /// tag at buffer offset 8 documents the actual type 0=int, 1=f64)
    fn gen_thread_join(&mut self, h: V<'ctx>) -> V<'ctx> {
        let tid = match h {
            V::Int(i) => i,
            _ => panic!("tessel_thread_join: expected a handle"),
        };
        let i64t = i64_ty(self.ctx);
        let p8 = ptr(self.ctx);
        let pjoin = self.module.get_function("pthread_join").unwrap_or_else(|| {
            llvm::declare_extern(
                self.module,
                self.ctx,
                "pthread_join",
                Some(BasicTypeEnum::IntType(i32_ty(self.ctx))),
                &[i64t.into(), p8.into()],
            )
        });
        let ret_slot = self.builder.build_alloca(p8, "jret").expect("alloca");
        let _ = self
            .builder
            .build_call(pjoin, &[tid.into(), ret_slot.into()], "pj");
        let rbuf = self
            .builder
            .build_load(p8, ret_slot, "jptr")
            .expect("ld")
            .into_pointer_value();
        let vslot = unsafe {
            self.builder
                .build_in_bounds_gep(i64t, rbuf, &[i64t.const_int(0, false).into()], "vp")
        }
        .expect("gep");
        let raw = self
            .builder
            .build_load(i64t, vslot, "raw")
            .expect("ld")
            .into_int_value();
        let r32 = self
            .builder
            .build_int_truncate(raw, i32_ty(self.ctx), "r32")
            .expect("tr");
        V::Int(r32)
    }

    fn arg_i32(&self, v: &V<'ctx>) -> IntValue<'ctx> {
        match v {
            V::Int(i) => *i,
            _ => i32_ty(self.ctx).const_int(0, false),
        }
    }

    fn arg_i64(&self, v: &V<'ctx>) -> IntValue<'ctx> {
        match v {
            V::Int(i) => {
                // i32 -> i64 if needed
                self.builder
                    .build_int_cast_sign_flag(*i, i64_ty(self.ctx), true, "argi64")
                    .expect("cast i64")
            }
            _ => i64_ty(self.ctx).const_int(0, false),
        }
    }

    fn arg_f64(&self, v: &V<'ctx>) -> inkwell::values::FloatValue<'ctx> {
        match v {
            V::Flt(f) => *f,
            V::Int(i) => self
                .builder
                .build_signed_int_to_float(*i, self.ctx.f64_type(), "f64")
                .expect("i2f"),
            _ => self.ctx.f64_type().const_float(0.0),
        }
    }

    fn arg_str(&self, v: &V<'ctx>) -> (PointerValue<'ctx>, IntValue<'ctx>) {
        match v {
            V::Str(p, l) => (*p, *l),
            _ => (ptr(self.ctx).const_null(), i32_ty(self.ctx).const_int(0, false)),
        }
    }

    fn arg_ptr(&self, v: &V<'ctx>) -> PointerValue<'ctx> {
        match v {
            V::Handle(p) => *p,
            V::Str(p, _) => *p,
            V::StructPtr(p) => *p,
            _ => ptr(self.ctx).const_null(),
        }
    }

    /// calls an IR runtime helper (stdlib), scalar/handle result
    fn ir_call(&mut self, fname: &str, args: &[BasicValueEnum<'ctx>]) -> V<'ctx> {
        let f = crate::stdlib::get_or_declare(self.module, self.ctx, fname);
        let margs: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
            args.iter().map(|a| (*a).into()).collect();
        let r = self
            .builder
            .build_call(f, &margs, "sc")
            .expect("call")
            .try_as_basic_value();
        match r {
            inkwell::values::ValueKind::Basic(b) => {
                if b.is_int_value() {
                    V::Int(b.into_int_value())
                } else if b.is_float_value() {
                    V::Flt(b.into_float_value())
                } else if b.is_pointer_value() {
                    V::Handle(b.into_pointer_value())
                } else {
                    V::Unit
                }
            }
            _ => V::Unit,
        }
    }

    /// calls an IR runtime helper with a String sret as first parameter
    fn ir_call_str(&mut self, fname: &str, args: &[BasicValueEnum<'ctx>]) -> V<'ctx> {
        let f = crate::stdlib::get_or_declare(self.module, self.ctx, fname);
        let st = self
            .builder
            .build_alloca(
                self.ctx
                    .struct_type(&[ptr(self.ctx).into(), i32_ty(self.ctx).into()], false),
                "sret",
            )
            .expect("alloca");
        let mut cargs = vec![st.into()];
        cargs.extend_from_slice(args);
        let mcargs: Vec<inkwell::values::BasicMetadataValueEnum<'ctx>> =
            cargs.iter().map(|a| (*a).into()).collect();
        self.builder.build_call(f, &mcargs, "sc").expect("call");
        let st_ty: BasicTypeEnum = self
            .ctx
            .struct_type(&[ptr(self.ctx).into(), i32_ty(self.ctx).into()], false)
            .into();
        let p = unsafe { self.builder.build_struct_gep(st_ty, st, 0, "p") }.expect("gep");
        let l = unsafe { self.builder.build_struct_gep(st_ty, st, 1, "l") }.expect("gep");
        V::Str(
            self.builder
                .build_load(ptr(self.ctx), p, "p")
                .expect("ld")
                .into_pointer_value(),
            self.builder
                .build_load(i32_ty(self.ctx), l, "l")
                .expect("ld")
                .into_int_value(),
        )
    }

    /// extended stdlib: dispatch of the (call Mod::fn ...) emitted by the
    /// frontend for the std modules (the Mod effect is declared in the .tes fn).
    fn call_stdlib(&mut self, name: &str, argv: &[V<'ctx>]) -> Option<V<'ctx>> {
        let g = |a: usize| argv.get(a);
        let res = match name {
            "HashMap::new" => self.ir_call("tessel_hashmap_new", &[]),
            "BTreeMap::new" => self.ir_call("tessel_btreemap_new", &[]),
            "HashSet::new" => self.ir_call("tessel_hashset_new", &[]),
            "VecDeque::new" => self.ir_call("tessel_vd_new", &[]),
            "Channel::new" => self.ir_call("tessel_channel_new", &[]),
            "Mutex::new" => self.ir_call("tessel_mutex_new", &[]),
            "RwLock::new" => self.ir_call("tessel_rwlock_new", &[]),
            "Instant::now" => self.ir_call("tessel_instant_now", &[]),
            "process::id" => self.ir_call("tessel_process_id", &[]),
            "HashMap::insert" | "BTreeMap::insert" => {
                let h = self.arg_ptr(g(0)?);
                let (kp, kl) = self.arg_str(g(1)?);
                let v = self.arg_i32(g(2)?);
                let (fnm, h) = if name.starts_with("BTreeMap") {
                    ("tessel_btreemap_insert", h)
                } else {
                    ("tessel_hashmap_insert", h)
                };
                self.ir_call(fnm, &[h.into(), kp.into(), kl.into(), v.into()])
            }
            "HashMap::get" | "BTreeMap::get" => {
                let h = self.arg_ptr(g(0)?);
                let (kp, kl) = self.arg_str(g(1)?);
                let (fnm, h) = if name.starts_with("BTreeMap") {
                    ("tessel_btreemap_get", h)
                } else {
                    ("tessel_hashmap_get", h)
                };
                self.ir_call(fnm, &[h.into(), kp.into(), kl.into()])
            }
            "HashMap::get_or" | "BTreeMap::get_or" => {
                let h = self.arg_ptr(g(0)?);
                let (kp, kl) = self.arg_str(g(1)?);
                let d = self.arg_i32(g(2)?);
                let (fnm, h) = if name.starts_with("BTreeMap") {
                    ("tessel_btreemap_get_or", h)
                } else {
                    ("tessel_hashmap_get_or", h)
                };
                self.ir_call(fnm, &[h.into(), kp.into(), kl.into(), d.into()])
            }
            "HashMap::len" | "BTreeMap::len" => {
                let h = self.arg_ptr(g(0)?);
                let fnm = if name.starts_with("BTreeMap") {
                    "tessel_btreemap_len"
                } else {
                    "tessel_hashmap_len"
                };
                self.ir_call(fnm, &[h.into()])
            }
            "BTreeMap::keys" => {
                let h = self.arg_ptr(g(0)?);
                self.ir_call("tessel_btreemap_keys", &[h.into()])
            }
            "BTreeMap::keys_str" => {
                let h = self.arg_ptr(g(0)?);
                let i = self.arg_i32(g(1)?);
                self.ir_call("tessel_btreemap_keys_str", &[h.into(), i.into()])
            }
            "Async::init" => self.ir_call("tessel_async_init", &[]),
            "Async::sched_run" => self.ir_call("tessel_sched_run", &[]),
            "Async::coro_yield" => self.ir_call("tessel_async_yield", &[]),
            // ---- stdlib v1.2 : fs / str / math / time / random / app / json
            "fs::read" => {
                // tessel_fs_read returns a NUL-terminated ptr: strlen -> V::Str
                let p = self.arg_ptr(g(0)?);
                let buf = match self.ir_call("tessel_fs_read", &[p.into()]) {
                    V::Handle(pp) => pp,
                    _ => panic!("fs::read: expected a pointer"),
                };
                let strlen = llvm::declare_extern(
                    self.module,
                    self.ctx,
                    "strlen",
                    Some(i64_ty(self.ctx).into()),
                    &[ptr(self.ctx).into()],
                );
                let len = self
                    .builder
                    .build_call(strlen, &[buf.into()], "slen")
                    .expect("call")
                    .try_as_basic_value()
                    .basic()
                    .unwrap()
                    .into_int_value();
                let len32 = self
                    .builder
                    .build_int_truncate(len, i32_ty(self.ctx), "slen32")
                    .expect("trunc");
                V::Str(buf, len32)
            }
            "fs::write" => {
                let p = self.arg_ptr(g(0)?);
                let d = self.arg_ptr(g(1)?);
                self.ir_call("tessel_fs_write", &[p.into(), d.into()])
            }
            "fs::exists" => {
                let p = self.arg_ptr(g(0)?);
                self.ir_call("tessel_fs_exists", &[p.into()])
            }
            "fs::size" => {
                let p = self.arg_ptr(g(0)?);
                self.ir_call("tessel_fs_size", &[p.into()])
            }
            "str::len" => {
                let p = self.arg_ptr(g(0)?);
                self.ir_call("tessel_str_len", &[p.into()])
            }
            "str::upper" => {
                let p = self.arg_ptr(g(0)?);
                self.ir_call("tessel_str_upper", &[p.into()])
            }
            "str::lower" => {
                let p = self.arg_ptr(g(0)?);
                self.ir_call("tessel_str_lower", &[p.into()])
            }
            "str::reverse" => {
                let p = self.arg_ptr(g(0)?);
                self.ir_call("tessel_str_reverse", &[p.into()])
            }
            "str::repeat" => {
                let p = self.arg_ptr(g(0)?);
                let n = self.arg_i32(g(1)?);
                self.ir_call("tessel_str_repeat", &[p.into(), n.into()])
            }
            "str::concat" => {
                let a = self.arg_ptr(g(0)?);
                let b = self.arg_ptr(g(1)?);
                self.ir_call("tessel_str_concat", &[a.into(), b.into()])
            }
            "str::contains" => {
                let a = self.arg_ptr(g(0)?);
                let b = self.arg_ptr(g(1)?);
                self.ir_call("tessel_str_contains", &[a.into(), b.into()])
            }
            "str::starts" => {
                let a = self.arg_ptr(g(0)?);
                let b = self.arg_ptr(g(1)?);
                self.ir_call("tessel_str_starts", &[a.into(), b.into()])
            }
            "str::ends" => {
                let a = self.arg_ptr(g(0)?);
                let b = self.arg_ptr(g(1)?);
                self.ir_call("tessel_str_ends", &[a.into(), b.into()])
            }
            "str::replace" => {
                let a = self.arg_ptr(g(0)?);
                let b = self.arg_ptr(g(1)?);
                let c = self.arg_ptr(g(2)?);
                self.ir_call("tessel_str_replace", &[a.into(), b.into(), c.into()])
            }
            "str::split_get" => {
                let a = self.arg_ptr(g(0)?);
                let s = self.arg_i32(g(1)?);
                let i = self.arg_i32(g(2)?);
                self.ir_call("tessel_str_split_get", &[a.into(), s.into(), i.into()])
            }
            "math::abs" => {
                let a = self.arg_i32(g(0)?);
                self.ir_call("tessel_math_abs", &[a.into()])
            }
            "math::min" | "math::max" => {
                let a = self.arg_i32(g(0)?);
                let b = self.arg_i32(g(1)?);
                let f = if name == "math::min" {
                    "tessel_math_min"
                } else {
                    "tessel_math_max"
                };
                self.ir_call(f, &[a.into(), b.into()])
            }
            "math::powi" => {
                let a = self.arg_i32(g(0)?);
                let b = self.arg_i32(g(1)?);
                self.ir_call("tessel_math_powi", &[a.into(), b.into()])
            }
            "math::sqrt" | "math::sin" | "math::cos" | "math::floor"
            | "math::ceil" => {
                let a = self.arg_f64(g(0)?);
                let f = match name {
                    "math::sqrt" => "tessel_math_sqrt",
                    "math::sin" => "tessel_math_sin",
                    "math::cos" => "tessel_math_cos",
                    "math::floor" => "tessel_math_floor",
                    _ => "tessel_math_ceil",
                };
                self.ir_call(f, &[a.into()])
            }
            "time::unix_ms" => self.ir_call("tessel_time_unix_ms", &[]),
            // ---- tensors: Vec<f32> {ptr, len, cap} (tag=1 => f32 elements)
            "tensor::zeros" => {
                let n = self.arg_i32(g(0)?);
                match self.ir_call("tessel_tensor_zeros", &[n.into()]) {
                    V::Handle(st) => V::Vec(st, i64_ty(self.ctx).const_int(1, false)),
                    _ => panic!("tensor::zeros: expected a Vec struct"),
                }
            }
            "tensor::ones" => {
                let n = self.arg_i32(g(0)?);
                match self.ir_call("tessel_tensor_ones", &[n.into()]) {
                    V::Handle(st) => V::Vec(st, i64_ty(self.ctx).const_int(1, false)),
                    _ => panic!("tensor::ones: expected a Vec struct"),
                }
            }
            "tensor::from_slice" => {
                let (sp, sl) = self.arg_str(g(0)?);
                match self.ir_call("tessel_tensor_from_slice", &[sp.into(), sl.into()]) {
                    V::Handle(st) => V::Vec(st, i64_ty(self.ctx).const_int(1, false)),
                    _ => panic!("tensor::from_slice: expected a Vec struct"),
                }
            }
            // ---- time: opaque Instant (malloced ptr) + elapsed_ms
            "time::instant_now" => self.ir_call("tessel_instant_now", &[]),
            "time::instant_elapsed_ms" => {
                let h = self.arg_ptr(g(0)?);
                self.ir_call("tessel_instant_elapsed_ms", &[h.into()])
            }
            "time::sleep_ms" => {
                let ms = self.arg_i32(g(0)?);
                self.ir_call("tessel_time_sleep_ms", &[ms.into()])
            }
            "random::seed" => {
                let s = self.arg_i64(g(0)?);
                self.ir_call("tessel_random_seed", &[s.into()])
            }
            "random::next" => self.ir_call("tessel_random_next", &[]),
            "random::range" => {
                let lo = self.arg_i32(g(0)?);
                let hi = self.arg_i32(g(1)?);
                self.ir_call("tessel_random_range", &[lo.into(), hi.into()])
            }
            "app::args_count" => self.ir_call("tessel_app_args_count", &[]),
            "app::arg" => {
                // NUL-terminated ptr -> strlen -> V::Str
                let i = self.arg_i32(g(0)?);
                let buf = match self.ir_call("tessel_app_arg", &[i.into()]) {
                    V::Handle(pp) => pp,
                    _ => panic!("app::arg: expected a pointer"),
                };
                let strlen = llvm::declare_extern(
                    self.module,
                    self.ctx,
                    "strlen",
                    Some(i64_ty(self.ctx).into()),
                    &[ptr(self.ctx).into()],
                );
                let len = self
                    .builder
                    .build_call(strlen, &[buf.into()], "alen")
                    .expect("call")
                    .try_as_basic_value()
                    .basic()
                    .unwrap()
                    .into_int_value();
                let len32 = self
                    .builder
                    .build_int_truncate(len, i32_ty(self.ctx), "alen32")
                    .expect("trunc");
                V::Str(buf, len32)
            }
            "app::exit" => {
                let c = self.arg_i32(g(0)?);
                self.ir_call("tessel_app_exit", &[c.into()])
            }
            "json::get" => {
                let j = self.arg_ptr(g(0)?);
                let k = self.arg_ptr(g(1)?);
                let buf = match self.ir_call("tessel_json_get", &[j.into(), k.into()]) {
                    V::Handle(pp) => pp,
                    _ => panic!("json::get: expected a pointer"),
                };
                let strlen = llvm::declare_extern(
                    self.module,
                    self.ctx,
                    "strlen",
                    Some(i64_ty(self.ctx).into()),
                    &[ptr(self.ctx).into()],
                );
                let len = self
                    .builder
                    .build_call(strlen, &[buf.into()], "jlen")
                    .expect("call")
                    .try_as_basic_value()
                    .basic()
                    .unwrap()
                    .into_int_value();
                let len32 = self
                    .builder
                    .build_int_truncate(len, i32_ty(self.ctx), "jlen32")
                    .expect("trunc");
                V::Str(buf, len32)
            }
            // ---- gui : canvas
            "canvas::new" => {
                let w = self.arg_i32(g(0)?);
                let h = self.arg_i32(g(1)?);
                self.ir_call("tessel_canvas_new", &[w.into(), h.into()])
            }
            "canvas::w" => {
                let c = self.arg_ptr(g(0)?);
                self.ir_call("tessel_canvas_w", &[c.into()])
            }
            "canvas::h" => {
                let c = self.arg_ptr(g(0)?);
                self.ir_call("tessel_canvas_h", &[c.into()])
            }
            "canvas::set_pixel" => {
                let c = self.arg_ptr(g(0)?);
                let x = self.arg_i32(g(1)?);
                let y = self.arg_i32(g(2)?);
                let rgb = self.arg_i32(g(3)?);
                self.ir_call(
                    "tessel_canvas_set_pixel",
                    &[c.into(), x.into(), y.into(), rgb.into()],
                )
            }
            "canvas::fill" => {
                let c = self.arg_ptr(g(0)?);
                let rgb = self.arg_i32(g(1)?);
                self.ir_call("tessel_canvas_fill", &[c.into(), rgb.into()])
            }
            "canvas::fill_rect" => {
                let c = self.arg_ptr(g(0)?);
                let x = self.arg_i32(g(1)?);
                let y = self.arg_i32(g(2)?);
                let w = self.arg_i32(g(3)?);
                let h = self.arg_i32(g(4)?);
                let rgb = self.arg_i32(g(5)?);
                self.ir_call(
                    "tessel_canvas_fill_rect",
                    &[c.into(), x.into(), y.into(), w.into(), h.into(), rgb.into()],
                )
            }
            "canvas::line" => {
                let c = self.arg_ptr(g(0)?);
                let x0 = self.arg_i32(g(1)?);
                let y0 = self.arg_i32(g(2)?);
                let x1 = self.arg_i32(g(3)?);
                let y1 = self.arg_i32(g(4)?);
                let rgb = self.arg_i32(g(5)?);
                self.ir_call(
                    "tessel_canvas_line",
                    &[c.into(), x0.into(), y0.into(), x1.into(), y1.into(), rgb.into()],
                )
            }
            "canvas::render_ansi" => {
                let c = self.arg_ptr(g(0)?);
                self.ir_call("tessel_canvas_render_ansi", &[c.into()])
            }
            "canvas::render_html" => {
                let c = self.arg_ptr(g(0)?);
                let p = self.arg_ptr(g(1)?);
                self.ir_call("tessel_canvas_render_html", &[c.into(), p.into()])
            }
            "canvas::text" => {
                let c = self.arg_ptr(g(0)?);
                let x = self.arg_i32(g(1)?);
                let y = self.arg_i32(g(2)?);
                let s = self.arg_ptr(g(3)?);
                let rgb = self.arg_i32(g(4)?);
                self.ir_call(
                    "tessel_canvas_text",
                    &[c.into(), x.into(), y.into(), s.into(), rgb.into()],
                )
            }
            "canvas::circle" | "canvas::fill_circle" => {
                let c = self.arg_ptr(g(0)?);
                let x = self.arg_i32(g(1)?);
                let y = self.arg_i32(g(2)?);
                let r = self.arg_i32(g(3)?);
                let rgb = self.arg_i32(g(4)?);
                let f = if name == "canvas::circle" {
                    "tessel_canvas_circle"
                } else {
                    "tessel_canvas_fill_circle"
                };
                self.ir_call(f, &[c.into(), x.into(), y.into(), r.into(), rgb.into()])
            }
            "canvas::stroke_rect" => {
                let c = self.arg_ptr(g(0)?);
                let x = self.arg_i32(g(1)?);
                let y = self.arg_i32(g(2)?);
                let w = self.arg_i32(g(3)?);
                let h = self.arg_i32(g(4)?);
                let rgb = self.arg_i32(g(5)?);
                self.ir_call(
                    "tessel_canvas_stroke_rect",
                    &[c.into(), x.into(), y.into(), w.into(), h.into(), rgb.into()],
                )
            }
            "HashSet::insert" => {
                let h = self.arg_ptr(g(0)?);
                let (kp, kl) = self.arg_str(g(1)?);
                self.ir_call("tessel_hashset_insert", &[h.into(), kp.into(), kl.into()])
            }
            "HashSet::contains" => {
                let h = self.arg_ptr(g(0)?);
                let (kp, kl) = self.arg_str(g(1)?);
                self.ir_call("tessel_hashset_contains", &[h.into(), kp.into(), kl.into()])
            }
            "HashSet::len" => {
                let h = self.arg_ptr(g(0)?);
                self.ir_call("tessel_hashset_len", &[h.into()])
            }
            "VecDeque::push_back" => {
                let h = self.arg_ptr(g(0)?);
                let v = self.arg_i32(g(1)?);
                self.ir_call("tessel_vd_push_back", &[h.into(), v.into()])
            }
            "VecDeque::pop_front" | "VecDeque::len" => {
                let h = self.arg_ptr(g(0)?);
                let fnm = if name.ends_with("pop_front") {
                    "tessel_vd_pop_front"
                } else {
                    "tessel_vd_len"
                };
                self.ir_call(fnm, &[h.into()])
            }
            "Channel::send" => {
                let h = self.arg_ptr(g(0)?);
                let v = self.arg_i32(g(1)?);
                self.ir_call("tessel_channel_send", &[h.into(), v.into()])
            }
            "Channel::recv" => {
                let h = self.arg_ptr(g(0)?);
                self.ir_call("tessel_channel_recv", &[h.into()])
            }
            "Instant::elapsed_ms" => {
                let h = self.arg_ptr(g(0)?);
                self.ir_call("tessel_instant_elapsed_ms", &[h.into()])
            }
            "path::join" => {
                let (ap, al) = self.arg_str(g(0)?);
                let (bp, bl) = self.arg_str(g(1)?);
                self.ir_call_str(
                    "tessel_path_join",
                    &[ap.into(), al.into(), bp.into(), bl.into()],
                )
            }
            "path::basename" => {
                let (sp, sl) = self.arg_str(g(0)?);
                self.ir_call_str("tessel_path_basename", &[sp.into(), sl.into()])
            }
            "path::dirname" => {
                let (sp, sl) = self.arg_str(g(0)?);
                self.ir_call_str("tessel_path_dirname", &[sp.into(), sl.into()])
            }
            "env::var" => {
                let (np, nl) = self.arg_str(g(0)?);
                self.ir_call_str("tessel_env_var", &[np.into(), nl.into()])
            }
            "env::var_or" => {
                let (np, nl) = self.arg_str(g(0)?);
                let (dp, dl) = self.arg_str(g(1)?);
                self.ir_call_str("tessel_env_var_or", &[np.into(), nl.into(), dp.into(), dl.into()])
            }
            "log::info" => {
                let (mp, ml) = self.arg_str(g(0)?);
                self.ir_call("tessel_log_info", &[mp.into(), ml.into()])
            }
            "log::warn" => {
                let (mp, ml) = self.arg_str(g(0)?);
                self.ir_call("tessel_log_warn", &[mp.into(), ml.into()])
            }
            "log::error" => {
                let (mp, ml) = self.arg_str(g(0)?);
                self.ir_call("tessel_log_error", &[mp.into(), ml.into()])
            }
            "http::get" | "net::http_get" => {
                let (up, ul) = self.arg_str(g(0)?);
                self.ir_call_str("tessel_http_get", &[up.into(), ul.into()])
            }
            "http::get11" => {
                let (up, ul) = self.arg_str(g(0)?);
                self.ir_call_str("tessel_http_get11", &[up.into(), ul.into()])
            }
            "Mutex::lock" => {
                let h = self.arg_ptr(g(0)?);
                self.ir_call("tessel_mutex_lock", &[h.into()])
            }
            "Mutex::unlock" => {
                let h = self.arg_ptr(g(0)?);
                self.ir_call("tessel_mutex_unlock", &[h.into()])
            }
            "AtomicI32::new" => {
                let v = self.arg_i32(g(0)?);
                self.ir_call("tessel_atomic_new", &[v.into()])
            }
            "AtomicI32::add" => {
                let h = self.arg_ptr(g(0)?);
                let d = self.arg_i32(g(1)?);
                self.ir_call("tessel_atomic_add", &[h.into(), d.into()])
            }
            "AtomicI32::load" => {
                let h = self.arg_ptr(g(0)?);
                self.ir_call("tessel_atomic_load", &[h.into()])
            }
            "Barrier::new" => {
                let n = self.arg_i32(g(0)?);
                self.ir_call("tessel_barrier_new", &[n.into()])
            }
            "Barrier::wait" => {
                let h = self.arg_ptr(g(0)?);
                self.ir_call("tessel_barrier_wait", &[h.into()])
            }
            "RwLock::read" => {
                let h = self.arg_ptr(g(0)?);
                self.ir_call("tessel_rwlock_read", &[h.into()])
            }
            "RwLock::write" => {
                let h = self.arg_ptr(g(0)?);
                self.ir_call("tessel_rwlock_write", &[h.into()])
            }
            "RwLock::unlock" => {
                let h = self.arg_ptr(g(0)?);
                self.ir_call("tessel_rwlock_unlock", &[h.into()])
            }
            _ => return None,
        };
        Some(res)
    }

    /// tail-position if (v0.2 fns): both branches end with
    /// an expression -> if value merged by a PHI
    fn compile_tail_if(
        &mut self,
        cond: &TExpr,
        then_s: &[TStmt],
        else_s: &[TStmt],
    ) -> Option<inkwell::values::BasicValueEnum<'ctx>> {
        let cv = self.compile_texpr(cond);
        let cond_v = match cv {
            V::Bool(c) => c,
            _ => return None,
        };
        fn last_expr(sts: &[TStmt]) -> Option<&TExpr> {
            match sts.last() {
                Some(TStmt::Expr(e)) => Some(e),
                _ => None,
            }
        }
        let te = last_expr(then_s)?;
        let ee = last_expr(else_s)?;
        let cur_fn = self
            .builder
            .get_insert_block()
            .and_then(|bb| bb.get_parent())
            .expect("fn");
        let then_bb = self.ctx.append_basic_block(cur_fn, "tail_then");
        let else_bb = self.ctx.append_basic_block(cur_fn, "tail_else");
        let end_bb = self.ctx.append_basic_block(cur_fn, "tail_end");
        self.builder
            .build_conditional_branch(cond_v, then_bb, else_bb)
            .expect("br");
        self.builder.position_at_end(then_bb);
        for st in &then_s[..then_s.len() - 1] {
            self.compile_tstmt(st);
        }
        let tv = match self.compile_texpr(te) {
            V::Int(i) => i.into(),
            V::Flt(f) => f.into(),
            _ => return None,
        };
        self.builder.build_unconditional_branch(end_bb).expect("br");
        let then_end = self.builder.get_insert_block();
        self.builder.position_at_end(else_bb);
        for st in &else_s[..else_s.len() - 1] {
            self.compile_tstmt(st);
        }
        let ev = match self.compile_texpr(ee) {
            V::Int(i) => i.into(),
            V::Flt(f) => f.into(),
            _ => return None,
        };
        self.builder.build_unconditional_branch(end_bb).expect("br");
        let else_end = self.builder.get_insert_block();
        self.builder.position_at_end(end_bb);
        match (tv, ev) {
            (
                inkwell::values::BasicValueEnum::IntValue(a),
                inkwell::values::BasicValueEnum::IntValue(b),
            ) => {
                let phi = self.builder.build_phi(a.get_type(), "tail").expect("phi");
                let av: &dyn inkwell::values::BasicValue<'ctx> = &a;
                let bv: &dyn inkwell::values::BasicValue<'ctx> = &b;
                phi.add_incoming(&[(av, then_end?), (bv, else_end?)]);
                Some(phi.as_basic_value())
            }
            (
                inkwell::values::BasicValueEnum::FloatValue(a),
                inkwell::values::BasicValueEnum::FloatValue(b),
            ) => {
                let phi = self.builder.build_phi(a.get_type(), "tail").expect("phi");
                let av: &dyn inkwell::values::BasicValue<'ctx> = &a;
                let bv: &dyn inkwell::values::BasicValue<'ctx> = &b;
                phi.add_incoming(&[(av, then_end?), (bv, else_end?)]);
                Some(phi.as_basic_value())
            }
            _ => None,
        }
    }

    /// Int→Flt coercion (Phase 5 mixed arithmetic)
    fn int_to_flt(&self, v: V<'ctx>) -> V<'ctx> {
        match v {
            V::Int(i) => {
                let f = self
                    .builder
                    .build_cast(inkwell::values::InstructionOpcode::SIToFP, i, self.ctx.f64_type(), "itof")
                    .expect("itof");
                V::Flt(f.into_float_value())
            }
            other => other,
        }
    }

    fn compile_tstmt(&mut self, s: &TStmt) {
        match s {
            TStmt::Let(name, _, e) => {
                let v = self.compile_texpr(e);
                self.vars.insert(name.clone(), v);
            }
            TStmt::Expr(e) => {
                let _ = self.compile_texpr(e);
            }
            TStmt::If(cond, then_s, else_s) => {
                let cv = self.compile_texpr(cond);
                let cond_v = match cv {
                    V::Bool(c) => c,
                    _ => self.ctx.bool_type().const_int(1, false),
                };
                let cur_fn = self
                    .builder
                    .get_insert_block()
                    .and_then(|bb| bb.get_parent())
                    .expect("fn");
                let then_bb = self.ctx.append_basic_block(cur_fn, "if_then");
                let else_bb = self.ctx.append_basic_block(cur_fn, "if_else");
                let end_bb = self.ctx.append_basic_block(cur_fn, "if_end");
                self.builder
                    .build_conditional_branch(cond_v, then_bb, else_bb)
                    .expect("br");
                // variables bound in the branches: merged by PHI in end_bb
                fn collect_bound(sts: &[TStmt], out: &mut Vec<String>) {
                    for st in sts {
                        match st {
                            TStmt::Let(n, _, _) | TStmt::Assign(n, _) => {
                                if !out.contains(n) {
                                    out.push(n.clone())
                                }
                            }
                            TStmt::If(_, a, b) => {
                                collect_bound(a, out);
                                collect_bound(b, out);
                            }
                            TStmt::While(_, b2) => collect_bound(b2, out),
                            TStmt::ForIn(_, _, b2) => collect_bound(b2, out),
                            _ => {}
                        }
                    }
                }
                let mut bound: Vec<String> = Vec::new();
                collect_bound(then_s, &mut bound);
                collect_bound(else_s, &mut bound);
                let pre_vals: Vec<(String, Option<V<'ctx>>)> = bound
                    .iter()
                    .map(|n| (n.clone(), self.vars.get(n).copied()))
                    .collect();
                self.builder.position_at_end(then_bb);
                for st in then_s {
                    self.compile_tstmt(st);
                }
                // a Return in the branch: the block is already terminated
                if self
                    .builder
                    .get_insert_block()
                    .and_then(|bb| bb.get_terminator())
                    .is_none()
                {
                    self.builder.build_unconditional_branch(end_bb).expect("br");
                }
                let then_end = self.builder.get_insert_block();
                let then_vals: Vec<(String, Option<V<'ctx>>)> = bound
                    .iter()
                    .map(|n| (n.clone(), self.vars.get(n).copied()))
                    .collect();
                self.builder.position_at_end(else_bb);
                for st in else_s {
                    self.compile_tstmt(st);
                }
                if self
                    .builder
                    .get_insert_block()
                    .and_then(|bb| bb.get_terminator())
                    .is_none()
                {
                    self.builder.build_unconditional_branch(end_bb).expect("br");
                }
                let else_end = self.builder.get_insert_block();
                let else_vals: Vec<(String, Option<V<'ctx>>)> = bound
                    .iter()
                    .map(|n| (n.clone(), self.vars.get(n).copied()))
                    .collect();
                self.builder.position_at_end(end_bb);
                // PHI only if both branches join end_bb with a
                // branch (not a return) and the types agree
                let joins = |bb: Option<inkwell::basic_block::BasicBlock<'ctx>>| {
                    bb.and_then(|b| b.get_terminator())
                        .map(|t| {
                            t.get_opcode() == inkwell::values::InstructionOpcode::Br
                        })
                        .unwrap_or(false)
                };
                if joins(then_end) && joins(else_end) {
                    for (n, pre) in &pre_vals {
                        let tv = then_vals
                            .iter()
                            .find(|(bn, _)| bn == n)
                            .and_then(|(_, v)| *v);
                        let ev = else_vals
                            .iter()
                            .find(|(bn, _)| bn == n)
                            .and_then(|(_, v)| *v);
                        match (tv, ev) {
                            (Some(V::Int(a)), Some(V::Int(b))) => {
                                let phi = self
                                    .builder
                                    .build_phi(i32_ty(self.ctx), n)
                                    .expect("phi");
                                let av: &dyn inkwell::values::BasicValue<'ctx> = &a;
                                let bv: &dyn inkwell::values::BasicValue<'ctx> = &b;
                                phi.add_incoming(&[
                                    (av, then_end.unwrap()),
                                    (bv, else_end.unwrap()),
                                ]);
                                self.vars
                                    .insert(n.clone(), V::Int(phi.as_basic_value().into_int_value()));
                            }
                            (Some(V::Flt(a)), Some(V::Flt(b))) => {
                                let phi = self
                                    .builder
                                    .build_phi(self.ctx.f64_type(), n)
                                    .expect("phi");
                                let av: &dyn inkwell::values::BasicValue<'ctx> = &a;
                                let bv: &dyn inkwell::values::BasicValue<'ctx> = &b;
                                phi.add_incoming(&[
                                    (av, then_end.unwrap()),
                                    (bv, else_end.unwrap()),
                                ]);
                                self.vars
                                    .insert(n.clone(), V::Flt(phi.as_basic_value().into_float_value()));
                            }
                            _ => {
                                if let Some(v) = pre {
                                    self.vars.insert(n.clone(), *v);
                                }
                            }
                        }
                    }
                } else {
                    for (n, pre) in &pre_vals {
                        if let Some(v) = pre {
                            self.vars.insert(n.clone(), *v);
                        }
                    }
                }
            }
            TStmt::Assign(name, e) => {
                let v = self.compile_texpr(e);
                if let Some(p) = self.loop_slots.get(name) {
                    match v {
                        V::Int(i) => {
                            let _ = self.builder.build_store(*p, i);
                        }
                        V::Flt(f) => {
                            let _ = self.builder.build_store(*p, f);
                        }
                        _ => {}
                    }
                }
                self.vars.insert(name.clone(), v);
            }
            TStmt::While(cond, body) => {
                // variables mutated in the body -> allocas (loop values)
                fn collect_assigned(sts: &[TStmt], out: &mut Vec<String>) {
                    for st in sts {
                        match st {
                            TStmt::Assign(n, _) => {
                                if !out.contains(n) {
                                    out.push(n.clone())
                                }
                            }
                            TStmt::If(_, a, b) => {
                                collect_assigned(a, out);
                                collect_assigned(b, out);
                            }
                            TStmt::While(_, c) => collect_assigned(c, out),
                            TStmt::ForIn(_, _, c) => collect_assigned(c, out),
                            _ => {}
                        }
                    }
                }
                let mut assigned: Vec<String> = Vec::new();
                collect_assigned(body, &mut assigned);
                for n in &assigned {
                    if let Some(v) = self.vars.get(n) {
                        match v {
                            V::Int(iv) => {
                                let p = self
                                    .builder
                                    .build_alloca(i32_ty(self.ctx), n)
                                    .expect("alloca");
                                self.builder.build_store(p, *iv).expect("st");
                                self.loop_slots.insert(n.clone(), p);
                            }
                            V::Flt(fv) => {
                                let p = self
                                    .builder
                                    .build_alloca(self.ctx.f64_type(), n)
                                    .expect("alloca");
                                self.builder.build_store(p, *fv).expect("st");
                                self.loop_slots.insert(n.clone(), p);
                            }
                            _ => {}
                        }
                    }
                }
                let cur_fn = self
                    .builder
                    .get_insert_block()
                    .and_then(|bb| bb.get_parent())
                    .expect("fn");
                let cond_bb = self.ctx.append_basic_block(cur_fn, "while_cond");
                let body_bb = self.ctx.append_basic_block(cur_fn, "while_body");
                let end_bb = self.ctx.append_basic_block(cur_fn, "while_end");
                self.builder.build_unconditional_branch(cond_bb).expect("br");
                self.builder.position_at_end(cond_bb);
                // reload the slots: the condition reads the current value
                self.reload_loop_slots();
                let cv = self.compile_texpr(cond);
                let cond_v = match cv {
                    V::Bool(c) => c,
                    _ => self.ctx.bool_type().const_int(1, false),
                };
                self.builder
                    .build_conditional_branch(cond_v, body_bb, end_bb)
                    .expect("br");
                self.builder.position_at_end(body_bb);
                for st in body {
                    self.reload_loop_slots();
                    self.compile_tstmt(st);
                }
                if self
                    .builder
                    .get_insert_block()
                    .and_then(|bb| bb.get_terminator())
                    .is_none()
                {
                    self.builder.build_unconditional_branch(cond_bb).expect("br");
                }
                self.builder.position_at_end(end_bb);
                self.reload_loop_slots();
                self.loop_slots.clear();
            }
            TStmt::ForIn(var, col, body) => {
                // variables mutated in the body -> allocas (like While)
                fn collect_assigned_fi(sts: &[TStmt], out: &mut Vec<String>) {
                    for st in sts {
                        match st {
                            TStmt::Assign(n, _) => {
                                if !out.contains(n) {
                                    out.push(n.clone())
                                }
                            }
                            TStmt::If(_, a, b) => {
                                collect_assigned_fi(a, out);
                                collect_assigned_fi(b, out);
                            }
                            TStmt::While(_, c) => collect_assigned_fi(c, out),
                            TStmt::ForIn(_, _, c) => collect_assigned_fi(c, out),
                            _ => {}
                        }
                    }
                }
                let mut assigned_fi: Vec<String> = Vec::new();
                collect_assigned_fi(body, &mut assigned_fi);
                for n in &assigned_fi {
                    if let Some(v) = self.vars.get(n) {
                        match v {
                            V::Int(iv) => {
                                let p = self
                                    .builder
                                    .build_alloca(i32_ty(self.ctx), n)
                                    .expect("alloca");
                                self.builder.build_store(p, *iv).expect("st");
                                self.loop_slots.insert(n.clone(), p);
                            }
                            V::Flt(fv) => {
                                let p = self
                                    .builder
                                    .build_alloca(self.ctx.f64_type(), n)
                                    .expect("alloca");
                                self.builder.build_store(p, *fv).expect("st");
                                self.loop_slots.insert(n.clone(), p);
                            }
                            _ => {}
                        }
                    }
                }
                let cv = self.compile_texpr(col);
                // tag=1 => Vec of f32 scalars (tensor::zeros/ones/from_slice),
                // otherwise Vec of Strings {ptr, len} (split)
                let (arr, len, scalar_elems) = match cv {
                    V::Vec(st, tag) => {
                        let v_ty = self.ctx.struct_type(
                            &[ptr(self.ctx).into(), i64_ty(self.ctx).into(), i64_ty(self.ctx).into()],
                            false,
                        );
                        let p1 = unsafe {
                            self.builder
                                .build_struct_gep(v_ty, st, 0, "ap")
                        }
                        .expect("gep");
                        let l1 = unsafe {
                            self.builder
                                .build_struct_gep(v_ty, st, 1, "al")
                        }
                        .expect("gep");
                        let arr = self
                            .builder
                            .build_load(ptr(self.ctx), p1, "arr")
                            .expect("ld")
                            .into_pointer_value();
                        let len = self
                            .builder
                            .build_load(i64_ty(self.ctx), l1, "len")
                            .expect("ld")
                            .into_int_value();
                        let scalar_elems = tag.get_zero_extended_constant() == Some(1);
                        (arr, len, scalar_elems)
                    }
                    _ => (
                        ptr(self.ctx).const_null(),
                        i64_ty(self.ctx).const_int(0, false),
                        false,
                    ),
                };
                let cur_fn = self
                    .builder
                    .get_insert_block()
                    .and_then(|bb| bb.get_parent())
                    .expect("fn");
                let i_addr = self
                    .builder
                    .build_alloca(i64_ty(self.ctx), "fi")
                    .expect("alloca");
                self.builder
                    .build_store(i_addr, i64_ty(self.ctx).const_int(0, false))
                    .expect("st");
                let cond_bb = self.ctx.append_basic_block(cur_fn, "for_cond");
                let body_bb = self.ctx.append_basic_block(cur_fn, "for_body");
                let end_bb = self.ctx.append_basic_block(cur_fn, "for_end");
                self.builder.build_unconditional_branch(cond_bb).expect("br");
                self.builder.position_at_end(cond_bb);
                let i = self
                    .builder
                    .build_load(i64_ty(self.ctx), i_addr, "iv")
                    .expect("ld")
                    .into_int_value();
                let cont = self
                    .builder
                    .build_int_compare(IPred::SLT, i, len, "cont")
                    .expect("cmp");
                self.builder
                    .build_conditional_branch(cont, body_bb, end_bb)
                    .expect("br");
                self.builder.position_at_end(body_bb);
                if scalar_elems {
                    // element i: f32 at arr + i*4 (tensor Vec tag=1) -> V::Flt
                    let offf = self
                        .builder
                        .build_int_mul(i, i64_ty(self.ctx).const_int(4, false), "offf")
                        .expect("mul");
                    let eptrf = unsafe {
                        self.builder
                            .build_in_bounds_gep(self.ctx.i8_type(), arr, &[offf.into()], "epf")
                    }
                    .expect("gep");
                    let f32v = self
                        .builder
                        .build_load(self.ctx.f32_type(), eptrf, "f32v")
                        .expect("ld")
                        .into_float_value();
                    let f64v = self
                        .builder
                        .build_float_ext(f32v, self.ctx.f64_type(), "f64v")
                        .expect("ext");
                    self.vars.insert(var.clone(), V::Flt(f64v));
                } else {
                // element i: {ptr, len} at arr + i*16
                let off = self
                    .builder
                    .build_int_mul(i, i64_ty(self.ctx).const_int(16, false), "off")
                    .expect("mul");
                let eptr = unsafe {
                    self.builder
                        .build_in_bounds_gep(self.ctx.i8_type(), arr, &[off.into()], "ep")
                }
                .expect("gep");
                let pp = self
                    .builder
                    .build_pointer_cast(eptr, ptr(self.ctx), "pp")
                    .expect("pc");
                let p = self
                    .builder
                    .build_load(ptr(self.ctx), pp, "p")
                    .expect("ld")
                    .into_pointer_value();
                let off8 = self
                    .builder
                    .build_int_add(off, i64_ty(self.ctx).const_int(8, false), "off8")
                    .expect("add");
                let lptr = unsafe {
                    self.builder
                        .build_in_bounds_gep(self.ctx.i8_type(), arr, &[off8.into()], "lp")
                }
                .expect("gep");
                let lpv = self
                    .builder
                    .build_pointer_cast(lptr, self.ctx.i32_type().ptr_type(AddressSpace::from(0u16)), "lpv")
                    .expect("pc");
                let l = self
                    .builder
                    .build_load(self.ctx.i32_type(), lpv, "l")
                    .expect("ld")
                    .into_int_value();
                self.vars.insert(var.clone(), V::Str(p, l));
                }
                for st in body {
                    self.reload_loop_slots();
                    self.compile_tstmt(st);
                }
                let i1 = self
                    .builder
                    .build_int_add(i, i64_ty(self.ctx).const_int(1, false), "i1")
                    .expect("add");
                self.builder.build_store(i_addr, i1).expect("st");
                self.builder.build_unconditional_branch(cond_bb).expect("br");
                self.builder.position_at_end(end_bb);
                self.reload_loop_slots();
                self.loop_slots.clear();
            }
            TStmt::Return(None) => {
                if self.builder.get_insert_block().map_or(false, |blk| blk.get_terminator().is_none()) { let _ = self.builder.build_return(None).expect("ret"); }
            }
            TStmt::Return(Some(e)) => {
                if std::env::var("TESSEL_DEBUG").is_ok() {
                    eprintln!("[cg] return stmt reached");
                }
                // complex return: Ok_/Err_ write into the current sret;
                // if the expr produces its own local block (V::Res), copy it
                let v = self.compile_texpr(e);
                match (v, self.ret_dest) {
                    (V::Res(src, _), Some(d)) => {
                        for off in [0i64, 8, 16] {
                            let sp = unsafe {
                                self.builder.build_in_bounds_gep(
                                    self.ctx.i8_type(),
                                    src,
                                    &[i64_ty(self.ctx).const_int(off as u64, false).into()],
                                    "sp",
                                )
                            }
                            .expect("gep");
                            let sv = self
                                .builder
                                .build_load(self.ctx.i64_type(), sp, "sv")
                                .expect("ld");
                            let dp = unsafe {
                                self.builder.build_in_bounds_gep(
                                    self.ctx.i8_type(),
                                    d,
                                    &[i64_ty(self.ctx).const_int(off as u64, false).into()],
                                    "dp",
                                )
                            }
                            .expect("gep");
                            self.builder.build_store(dp, sv).expect("st");
                        }
                    }
                    (V::Flt(f), _) => {
                        let _ = self.builder.build_return(Some(&f)).expect("ret");
                    }
                    (V::Int(i), _) => {
                        let _ = self.builder.build_return(Some(&i)).expect("ret");
                    }
                    _ => {}
                }
                if self.builder.get_insert_block().map_or(false, |blk| blk.get_terminator().is_none()) { let _ = self.builder.build_return(None).expect("ret"); }
            }
        }
    }

    /// compiles a tir v0.2 fn: sret if the ret is String/Result/Vec
    fn ensure_signature(&mut self, f: &TirFn) {
        if self.module.get_function(&f.name).is_some() {
            return;
        }
        let p = ptr(self.ctx);
        // complex return -> sret; scalar return -> direct value
        self.complex_ret = matches!(
            f.ret,
            Some(TirTy::Str) | Some(TirTy::VecOf(_)) | Some(TirTy::ResultOf(_, _))
                | Some(TirTy::Named(_)) | Some(TirTy::OptionOf(_))
        );
        let has_ret = self.complex_ret;
        let mut args: Vec<BasicTypeEnum<'ctx>> = Vec::new();
        if has_ret {
            args.push(p.into());
        }
        for (_n, t) in &f.params {
            match t {
                TirTy::F32 | TirTy::F64 => args.push(self.ctx.f64_type().into()),
                TirTy::I32 | TirTy::Bool | TirTy::U8 => args.push(i32_ty(self.ctx).into()),
                TirTy::Named(_) => args.push(ptr(self.ctx).into()),
                TirTy::Str => args.push(ptr(self.ctx).into()),
                _ => panic!("unsupported parameter type"),
            }
        }
        use inkwell::types::BasicType;
        let meta: Vec<inkwell::types::BasicMetadataTypeEnum> = args
            .iter()
            .map(|t| inkwell::types::BasicMetadataTypeEnum::from(*t))
            .collect();
        let fnty = match f.ret {
            Some(TirTy::I32) | Some(TirTy::Bool) | Some(TirTy::U8) => {
                i32_ty(self.ctx).fn_type(&meta, false)
            }
            Some(TirTy::F32) | Some(TirTy::F64) => {
                self.ctx.f64_type().fn_type(&meta, false)
            }
            _ => self.ctx.void_type().fn_type(&meta, false),
        };
        self.module.add_function(&f.name, fnty, None);
    }

    fn compile_user_fn(&mut self, f: &TirFn) {
        if std::env::var("TESSEL_DEBUG").is_ok() {
            eprintln!("[cg] fn {} ret={:?} body={}", f.name, f.ret, f.body.len());
        }
        self.ensure_signature(f);
        let fv = self.module.get_function(&f.name).expect("fn declared");
        if std::env::var("TESSEL_DEBUG").is_ok() {
            eprintln!("[cg] fn {} tir_params={} llvm_params={}", f.name, f.params.len(), fv.get_params().len());
        }
        let has_ret = self.complex_ret;
        let entry = self.ctx.append_basic_block(fv, "entry");
        self.builder.position_at_end(entry);
        // bind the parameters
        let params = fv.get_params().to_vec();
        let saved_dest = self.ret_dest;
        if has_ret {
            self.ret_dest = Some(params[0].into_pointer_value());
        }
        let mut i = if has_ret { 1 } else { 0 };
        for (n, t) in &f.params {
            match t {
                TirTy::F32 | TirTy::F64 => {
                    self.vars.insert(n.clone(), V::Flt(params[i].into_float_value()));
                }
                TirTy::I32 | TirTy::Bool | TirTy::U8 => {
                    self.vars.insert(n.clone(), V::Int(params[i].into_int_value()));
                }
                TirTy::Named(_) => {
                    self.vars
                        .insert(n.clone(), V::StructPtr(params[i].into_pointer_value()));
                }
                TirTy::Str => {
                    // unwrap the {ptr, len} struct passed by the caller
                    let sp = params[i].into_pointer_value();
                    let st_ty: BasicTypeEnum = self
                        .ctx
                        .struct_type(&[ptr(self.ctx).into(), i32_ty(self.ctx).into()], false)
                        .into();
                    let p1 = unsafe {
                        self.builder.build_struct_gep(st_ty, sp, 0, "sp")
                    }
                    .expect("gep");
                    let l1 = unsafe {
                        self.builder.build_struct_gep(st_ty, sp, 1, "sl")
                    }
                    .expect("gep");
                    let p = self
                        .builder
                        .build_load(ptr(self.ctx), p1, "sp_v")
                        .expect("ld")
                        .into_pointer_value();
                    let l = self
                        .builder
                        .build_load(i32_ty(self.ctx), l1, "sl_v")
                        .expect("ld")
                        .into_int_value();
                    self.vars.insert(n.clone(), V::Str(p, l));
                }
                _ => {}
            }
            i += 1;
        }
        // the Ok_/Err_ write into the sret via ret_dest
        // scalar return: the value of the last expr is returned
        let mut scalar_ret: Option<inkwell::values::BasicValueEnum<'ctx>> = None;
        let n = f.body.len();
        for (i, s) in f.body.iter().enumerate() {
            if i + 1 == n && !self.complex_ret && f.ret.is_some() {
                if let TStmt::Expr(e) = s {
                    let sv = self.compile_texpr(e);
                    scalar_ret = Some(match sv {
                        V::Flt(f) => f.into(),
                        V::Int(i) => i.into(),
                        _ => continue,
                    });
                    continue;
                }
                // tail-position if: branch values merged
                if let TStmt::If(cond, then_s, else_s) = s {
                    if let Some(v) = self.compile_tail_if(cond, then_s, else_s) {
                        scalar_ret = Some(v);
                        continue;
                    }
                }
            }
            self.compile_tstmt(s);
        }
        if std::env::var("TESSEL_DEBUG").is_ok() {
            eprintln!("[cg] fn {} body done", f.name);
        }
        self.ret_dest = saved_dest;
        if let Some(v) = scalar_ret {
            let _ = self.builder.build_return(Some(&v)).expect("ret");
        } else {
            // no explicit return: typed zero for scalar fns
            if self
                .builder
                .get_insert_block()
                .map_or(false, |blk| blk.get_terminator().is_none())
            {
                match f.ret {
                    Some(TirTy::I32) | Some(TirTy::Bool) | Some(TirTy::U8) => {
                        let _ = self
                            .builder
                            .build_return(Some(
                                &i32_ty(self.ctx).const_int(0, false),
                            ))
                            .expect("ret");
                    }
                    Some(TirTy::F32) | Some(TirTy::F64) => {
                        let _ = self
                            .builder
                            .build_return(Some(&self.ctx.f64_type().const_float(0.0)))
                            .expect("ret");
                    }
                    _ => {
                        let _ = self.builder.build_return(None).expect("ret");
                    }
                }
            }
        }
    }

    fn write_result_to(&mut self, sret: PointerValue<'ctx>, tag: u64, v: V<'ctx>) {
        let b = self.builder;
        let tagp = unsafe {
            b.build_in_bounds_gep(
                self.ctx.i8_type(),
                sret,
                &[i64_ty(self.ctx).const_int(0, false).into()],
                "tag",
            )
        }
        .expect("gep");
        b.build_store(tagp, self.ctx.i8_type().const_int(tag, false)).expect("st");
        match v {
            V::Flt(f) => {
                let off8 = unsafe {
                    b.build_in_bounds_gep(
                        self.ctx.i8_type(),
                        sret,
                        &[i64_ty(self.ctx).const_int(8, false).into()],
                        "p8",
                    )
                }
                .expect("gep");
                let f64p = b.build_pointer_cast(off8, self.ctx.f64_type().ptr_type(AddressSpace::from(0u16)), "f64p").expect("pc");
                b.build_store(f64p, f).expect("st");
            }
            V::Str(p, l) => {
                let off8 = unsafe {
                    b.build_in_bounds_gep(
                        self.ctx.i8_type(),
                        sret,
                        &[i64_ty(self.ctx).const_int(8, false).into()],
                        "p8",
                    )
                }
                .expect("gep");
                let pp = b.build_pointer_cast(off8, ptr(self.ctx), "pp").expect("pc");
                b.build_store(pp, p).expect("st");
                let lp = unsafe {
                    b.build_in_bounds_gep(
                        self.ctx.i8_type(),
                        sret,
                        &[i64_ty(self.ctx).const_int(16, false).into()],
                        "p12",
                    )
                }
                .expect("gep");
                let lpv = b
                    .build_pointer_cast(lp, self.ctx.i32_type().ptr_type(AddressSpace::from(0u16)), "lpv")
                    .expect("pc");
                b.build_store(lpv, l).expect("st");
            }
            _ => {}
        }
    }
}

/// Compiles all v0.2 fns and generates a `tessel_user_main`.
pub fn compile_fns<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    ex: &Externs<'ctx>,
    fns: &[TirFn],
    structs: &[tessel_ir::StructDef],
) -> Result<(), crate::CodegenError> {
    let mut struct_fields: HashMap<String, HashMap<String, u64>> = HashMap::new();
    for sd in structs {
        let mut m = HashMap::new();
        for (i, (fname, _)) in sd.fields.iter().enumerate() {
            m.insert(fname.clone(), i as u64);
        }
        struct_fields.insert(sd.name.clone(), m);
    }
    let tir: HashMap<String, TirFn> = fns.iter().map(|f| (f.name.clone(), f.clone())).collect();
    let mut gen = UserGen {
        ctx,
        module,
        builder,
        ex,
        vars: HashMap::new(),
        fns: &tir,
        helpers: HashMap::new(),
        tmp_counter: std::cell::Cell::new(0),
        struct_fields: &struct_fields,
        complex_ret: false,
        ret_dest: None,
        loop_slots: HashMap::new(),
    };
    for f in fns {
        // the tir main is wrapped by lib.rs (i32 signature): no
        // pre-declaration here
        if f.name != "main" {
            gen.ensure_signature(f);
        }
    }
    for f in fns {
        if f.name != "main" {
            gen.compile_user_fn(f);
        }
    }

    if let Some(main) = tir.get("main") {
        let p = ptr(ctx);
        let fv = llvm::get_or_add_fn(module, "tessel_user_main", ctx.void_type().fn_type(&[], false));
        let entry = ctx.append_basic_block(fv, "entry");
        builder.position_at_end(entry);
        let mut gen = UserGen {
            ctx,
            module,
            builder,
            ex,
            vars: HashMap::new(),
            fns: &tir,
            helpers: HashMap::new(),
            tmp_counter: std::cell::Cell::new(0),
            struct_fields: &struct_fields,
            complex_ret: false,
            ret_dest: None,
            loop_slots: HashMap::new(),
        };
        for s in &main.body {
            gen.compile_tstmt(s);
        }
        builder.build_return(None).expect("ret");
    }
    Ok(())
}

/// TirTy -> Scalar conversion for pipeline types (F32 fallback).
fn tir_scalar(t: &TirTy) -> Scalar {
    match t {
        TirTy::F32 => Scalar::F32,
        TirTy::F64 => Scalar::F64,
        TirTy::I32 => Scalar::I32,
        TirTy::U8 => Scalar::U8,
        _ => Scalar::F32,
    }
}

/// Pipeline `--test` harness: chained stages (tiled
/// version) vs naive chain, f32 comparison, printf of the result.
pub fn emit_pipeline_main<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    ex: &Externs<'ctx>,
    pipeline: &TirPipeline,
    kernels: &[tessel_ir::Kernel],
) -> Result<(), crate::CodegenError> {
    use tessel_ir::Kernel;
    let rank_out = 2; // the example pipelines produce [H, W] or [H, W, 3]
    let sizes: Vec<Vec<i64>> = vec![vec![8, 8], vec![1024, 1024]];
    let sched_fns: Vec<FunctionValue<'ctx>> = pipeline
        .stages
        .iter()
        .map(|s| {
            // scheduled kernel if possible, otherwise the naive variant
            module
                .get_function(&format!("tessel_kernel_{}_range", s))
                .or_else(|| module.get_function(&format!("tessel_naive_{}", s)))
                .expect("stage sched fn")
        })
        .collect();
    let naive_fns: Vec<FunctionValue<'ctx>> = pipeline
        .stages
        .iter()
        .map(|s| module.get_function(&format!("tessel_naive_{}", s)).expect("stage naive fn"))
        .collect();
    let main_fn = llvm::get_or_add_fn(module, "main", ctx.i32_type().fn_type(&[ctx.i32_type().into(), ptr(ctx).into()], false));
    let entry = ctx.append_basic_block(main_fn, "entry");
    builder.position_at_end(entry);
    let b = builder;
    let i32t = ctx.i32_type();
    let i64t = ctx.i64_type();
    let _ft = ctx.f32_type();
    // --test / --bench: both run the correctness test
    let kname = const_str(ctx, module, builder, "kname", &pipeline.name);
    // stage types: kernel if found (real elem + dims), otherwise inferred
    // from the pipeline (elem from output/input, dims [H, W])
    let stage_out_ty = |name: &str| -> (Scalar, Vec<tessel_ir::Dim>) {
        match kernels.iter().find(|k| k.name == name) {
            Some(k) => (k.ret.elem, k.ret.dims.clone()),
            None => (
                tir_scalar(&pipeline.output),
                vec![tessel_ir::Dim::Var("H".into()), tessel_ir::Dim::Var("W".into())],
            ),
        }
    };
    let stage_in_ty = |name: &str| -> (Scalar, Vec<tessel_ir::Dim>) {
        match kernels.iter().find(|k| k.name == name) {
            Some(k) => {
                let t = k.params[0].1.tensor();
                (t.elem, t.dims.clone())
            }
            None => (
                tir_scalar(&pipeline.input),
                vec![tessel_ir::Dim::Var("H".into()), tessel_ir::Dim::Var("W".into())],
            ),
        }
    };
    // dim resolution: 1st variable -> h, following -> w
    let nelem_of = |dims: &[tessel_ir::Dim], h: i64, w: i64| -> i64 {
        let mut nvars = 0usize;
        dims.iter()
            .map(|d| match d {
                tessel_ir::Dim::Lit(l) => *l,
                tessel_ir::Dim::Var(_) => {
                    nvars += 1;
                    if nvars == 1 { h } else { w }
                }
            })
            .product()
    };

    for dims in &sizes {
        let (h, w) = (dims[0], dims[1]);
        let malloc = module.get_function("malloc").expect("malloc");
        let malloc_bytes = |v: u64| -> PointerValue<'ctx> {
            b.build_call(malloc, &[i64t.const_int(v, false).into()], "buf")
                .expect("call")
                .try_as_basic_value()
                .expect_basic("buf")
                .into_pointer_value()
        };
        // input buffer of the real type of the 1st stage (u8 or f32, [H,W] or [H,W,3])
        let (in_elem, in_dims) = stage_in_ty(&pipeline.stages[0]);
        let nelem_in = nelem_of(&in_dims, h, w);
        let fill_in = crate::schedule::emit_fill(ctx, module, ex, in_elem);
        let img = malloc_bytes((llvm::elem_size(in_elem) * nelem_in) as u64);
        b.build_call(fill_in, &[img.into(), i64t.const_int(nelem_in as u64, false).into()], "filli")
            .expect("call");
        // one buffer per stage per chain, of the stage's real output type
        let mut sched_bufs: Vec<PointerValue<'ctx>> = Vec::new();
        let mut naive_bufs: Vec<PointerValue<'ctx>> = Vec::new();
        for s in &pipeline.stages {
            let (elem, rdims) = stage_out_ty(s);
            let ne = nelem_of(&rdims, h, w);
            let fill = crate::schedule::emit_fill(ctx, module, ex, elem);
            let bytes = (llvm::elem_size(elem) * ne) as u64;
            for bufs in [&mut sched_bufs, &mut naive_bufs] {
                let buf = malloc_bytes(bytes);
                b.build_call(fill, &[buf.into(), i64t.const_int(ne as u64, false).into()], "fillb")
                    .expect("call");
                bufs.push(buf);
            }
        }
        // tiled chain: img -> sched_bufs[k] (the last one is the output)
        let mut src = img;
        for (k, f) in sched_fns.iter().enumerate() {
            let dst = sched_bufs[k];
            b.build_call(*f, &[dst.into(), src.into(), i64t.const_int(h as u64, false).into(), i64t.const_int(w as u64, false).into(), i64t.const_int(0, false).into(), i64t.const_int(h as u64, false).into()], "st")
                .expect("call");
            src = dst;
        }
        let out_s = sched_bufs[sched_bufs.len() - 1];
        // naive chain
        let mut src = img;
        for (k, f) in naive_fns.iter().enumerate() {
            let dst = naive_bufs[k];
            b.build_call(*f, &[dst.into(), src.into(), i64t.const_int(h as u64, false).into(), i64t.const_int(w as u64, false).into(), i64t.const_int(0, false).into(), i64t.const_int(h as u64, false).into()], "nv")
                .expect("call");
            src = dst;
        }
        let out_n = naive_bufs[naive_bufs.len() - 1];
        let (out_elem, out_dims) = stage_out_ty(pipeline.stages.last().expect("stage"));
        let n = b
            .build_int_mul(
                i64t.const_int(nelem_of(&out_dims, h, w) as u64, false),
                i64t.const_int(1, false),
                "n",
            )
            .expect("mul");
        let cmp = crate::schedule::emit_cmp(ctx, module, out_elem);
        let ok = b
            .build_call(cmp, &[out_s.into(), out_n.into(), n.into()], "cmp")
            .expect("call")
            .try_as_basic_value()
            .expect_basic("ok")
            .into_int_value();
        let fmt_ok = const_str(
            ctx,
            module,
            builder,
            "pok",
            &format!("{} [%d, %d] : OK\n", pipeline.name),
        );
        let fmt_bad = const_str(
            ctx,
            module,
            builder,
            "pbad",
            &format!("{} [%d, %d] : MISMATCH\n", pipeline.name),
        );
        let cur_fn = main_fn;
        let good = ctx.append_basic_block(cur_fn, "good");
        let bad = ctx.append_basic_block(cur_fn, "bad");
        b.build_conditional_branch(ok, good, bad).expect("br");
        b.position_at_end(bad);
        b.build_call(
            ex.printf,
            &[fmt_bad.into(), i64t.const_int(h as u64, false).into(), i64t.const_int(w as u64, false).into()],
            "pr",
        )
        .expect("call");
        let exit_fn = llvm::declare_extern(module, ctx, "exit", None, &[i32t.into()]);
        b.build_call(exit_fn, &[i32t.const_int(1, false).into()], "ex").expect("call");
        b.build_unreachable().expect("unreach");
        b.position_at_end(good);
        b.build_call(
            ex.printf,
            &[fmt_ok.into(), i64t.const_int(h as u64, false).into(), i64t.const_int(w as u64, false).into()],
            "pr",
        )
        .expect("call");
    }
    // user main fn if present (no arguments): called at the end
    if module.get_function("tessel_user_main").is_some() {
        let um = module.get_function("tessel_user_main").unwrap();
        b.build_call(um, &[], "um").expect("call");
    }
    b.build_return(Some(&i32t.const_int(0, false))).expect("ret");
    let _ = (rank_out, kname);
    Ok(())
}

