//! Harness generated per kernel: parallel wrapper (pthreads when
//! parallelize: threads), deterministic fill (LCG), comparison
//! against the naive variant, --test and --bench modes.

use std::collections::HashMap;

use inkwell::values::AsValueRef;

use inkwell::builder::Builder;
use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::types::BasicTypeEnum;
use inkwell::values::{BasicValueEnum, FunctionValue, IntValue, PointerValue};
use inkwell::values::InstructionOpcode;
use inkwell::IntPredicate as IPred;

use tessel_ir::{Kernel, Scalar};
use tessel_schedule::AppliedSchedule;

use crate::llvm::{self, Externs};

/// Test dimensions per rank: matmul 4x4, 32x32, 1024x1024; blur
/// 8x8x3 then 1024x1024x3; 1D: 16 then 1024.
pub fn test_sizes(rank: usize) -> Vec<Vec<i64>> {
    match rank {
        1 => vec![vec![16], vec![1024]],
        3 => vec![vec![8, 8, 3], vec![1024, 1024, 3]],
        _ => vec![vec![4, 4], vec![32, 32], vec![1024, 1024]],
    }
}

fn elem_suffix(s: Scalar) -> &'static str {
    match s {
        Scalar::F32 => "f32",
        Scalar::F64 => "f64",
        Scalar::U8 => "u8",
        Scalar::I32 => "i32",
        Scalar::U32 => "u32",
        Scalar::Bool => "bool",
        Scalar::Nat | Scalar::Usize => "u64",
    }
}

// ---- runtime: fill, timing, comparison ------------------------------

/// Emits `tessel_fill_<elem>(ptr, count)`: deterministic LCG.
pub fn emit_fill<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    ex: &Externs<'ctx>,
    elem: Scalar,
) -> FunctionValue<'ctx> {
    let name = format!("tessel_fill_{}", elem_suffix(elem));
    if let Some(f) = module.get_function(&name) {
        return f;
    }
    let elem_ty = llvm::scalar_basic_type(ctx, elem);
    let i64t = ctx.i64_type();
    let p = llvm::ptr(ctx);
    let f = module.add_function(&name, ctx.void_type().fn_type(&[p.into(), i64t.into()], false), None);
    let entry = ctx.append_basic_block(f, "entry");
    let builder = ctx.create_builder();
    builder.position_at_end(entry);
    let args = f.get_params().to_vec();
    let base = args[0].into_pointer_value();
    let count = args[1].into_int_value();
    let i_addr = builder.build_alloca(i64t, "i_addr").expect("i_addr");
    builder.build_store(i_addr, i64t.const_int(0, false)).expect("store_i");
    let cond = ctx.append_basic_block(f, "fill_cond");
    let body = ctx.append_basic_block(f, "fill_body");
    let end = ctx.append_basic_block(f, "fill_end");
    builder.build_unconditional_branch(cond).expect("call");
    builder.position_at_end(cond);
    let i = builder.build_load(i64t, i_addr, "i").expect("load");
    let cont = builder.build_int_compare(IPred::SLT, i.into_int_value(), count, "cont").expect("call");
    builder.build_conditional_branch(cont, body, end).expect("call");
    builder.position_at_end(body);
    // deterministic value: v = lcg_next(i) % 1024; f32/f64: / 64.0
    let seed = i.into_int_value();
    let lcg = builder
        .build_call(ex.lcg_next, &[seed.into()], "lcg")
        .expect("lcg")
        .try_as_basic_value().expect_basic("call")
        .into_int_value();
    let m1024 = builder
        .build_int_signed_rem(lcg, i64t.const_int(1024, false), "rem1024")
        .expect("rem1024");
    let val: BasicValueEnum = match elem {
        Scalar::F32 => builder
            .build_cast(InstructionOpcode::SIToFP, m1024, ctx.f32_type(), "tof32").expect("tof32")
            .into(),
        Scalar::F64 => builder
            .build_cast(InstructionOpcode::SIToFP, m1024, ctx.f64_type(), "tof64").expect("tof64")
            .into(),
        Scalar::U8 => builder
            .build_int_truncate(m1024, ctx.i8_type(), "tou8")
            .expect("tou8")
            .into(),
        _ => builder
            .build_int_truncate(m1024, ctx.i32_type(), "toi32")
            .expect("toi32")
            .into(),
    };
    let addr = unsafe {
        builder
            .build_in_bounds_gep(elem_ty, base, &[i.into_int_value()], "fill_gep")
            .expect("gep")
    };
    builder.build_store(addr, val).expect("store_val");
    let inext = builder
        .build_int_add(i.into_int_value(), i64t.const_int(1, false), "inext")
        .expect("inext");
    builder.build_store(i_addr, inext).expect("store_i");
    builder.build_unconditional_branch(cond).expect("call");
    builder.position_at_end(end);
    builder.build_return(None).expect("ret");
    f
}

/// Emits `tessel_now_ms() -> f64` via clock_gettime(CLOCK_MONOTONIC).
pub fn emit_now_ms<'ctx>(ctx: &'ctx Context, module: &Module<'ctx>, ex: &Externs<'ctx>) -> FunctionValue<'ctx> {
    let name = "tessel_now_ms";
    if let Some(f) = module.get_function(name) {
        return f;
    }
    let f = module.add_function(name, ctx.f64_type().fn_type(&[], false), None);
    let entry = ctx.append_basic_block(f, "entry");
    let builder = ctx.create_builder();
    builder.position_at_end(entry);
    let ts_ty = ctx.struct_type(&[ctx.i64_type().into(), ctx.i64_type().into()], false);
    let ts = builder.build_alloca(ts_ty, "ts").expect("ts");
    builder
        .build_call(ex.clock_gettime, &[llvm::const_i32(ctx, 1).into(), ts.into()], "clock_gettime")
        .expect("clock_gettime");
    let sec = builder
        .build_load(ctx.i64_type(), ts, "sec")
        .expect("load")
        .into_int_value();
    let nsec_ptr = unsafe {
        builder
            .build_struct_gep(ts_ty, ts, 1, "nsec_ptr")
            .expect("gep")
    };
    let nsec = builder
        .build_load(ctx.i64_type(), nsec_ptr, "nsec")
        .expect("load")
        .into_int_value();
    let secf = builder.build_cast(InstructionOpcode::SIToFP, sec, ctx.f64_type(), "secf").expect("secf").into_float_value();
    let nsecf = builder.build_cast(InstructionOpcode::SIToFP, nsec, ctx.f64_type(), "nsecf").expect("nsecf").into_float_value();
    let ms = builder
        .build_float_mul(secf, llvm::const_f64(ctx, 1000.0).into_float_value(), "sec_ms")
        .expect("sec_ms");
    let nms = builder
        .build_float_mul(nsecf, llvm::const_f64(ctx, 1e-6).into_float_value(), "ns_us")
        .expect("ns_us");
    let total = builder.build_float_add(ms, nms, "ms").expect("ms");
    builder.build_return(Some(&total)).expect("ret");
    f
}

/// Emits `tessel_cmp_<elem>(a, b, n) -> i1`: exact for integers,
/// relative tolerance 1e-3 for f32 (1e-9 for f64).
pub fn emit_cmp<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    elem: Scalar,
) -> FunctionValue<'ctx> {
    let name = format!("tessel_cmp_{}", elem_suffix(elem));
    if let Some(f) = module.get_function(&name) {
        return f;
    }
    let elem_ty = llvm::scalar_basic_type(ctx, elem);
    let i64t = ctx.i64_type();
    let i1t = ctx.bool_type();
    let p = llvm::ptr(ctx);
    let f = module.add_function(&name, i1t.fn_type(&[p.into(), p.into(), i64t.into()], false), None);
    let entry = ctx.append_basic_block(f, "entry");
    let builder = ctx.create_builder();
    builder.position_at_end(entry);
    let args = f.get_params().to_vec();
    let (a_base, b_base, count) = (args[0].into_pointer_value(), args[1].into_pointer_value(), args[2].into_int_value());
    let i_addr = builder.build_alloca(i64t, "i_addr").expect("i_addr");
    builder.build_store(i_addr, i64t.const_int(0, false)).expect("store_i");
    let ok_addr = builder.build_alloca(i1t, "ok").expect("ok");
    builder.build_store(ok_addr, i1t.const_int(1, false)).expect("store_ok");
    let cond = ctx.append_basic_block(f, "cmp_cond");
    let body = ctx.append_basic_block(f, "cmp_body");
    let check = ctx.append_basic_block(f, "cmp_check");
    let mismatch = ctx.append_basic_block(f, "cmp_mismatch");
    let next = ctx.append_basic_block(f, "cmp_next");
    let end = ctx.append_basic_block(f, "cmp_end");
    builder.build_unconditional_branch(cond).expect("call");
    builder.position_at_end(cond);
    let i = builder.build_load(i64t, i_addr, "i").expect("load");
    let cont = builder.build_int_compare(IPred::SLT, i.into_int_value(), count, "cont").expect("call");
    builder.build_conditional_branch(cont, body, end).expect("call");
    builder.position_at_end(body);
    let addr_a = unsafe { builder.build_in_bounds_gep(elem_ty, a_base, &[i.into_int_value()], "a").expect("a") };
    let addr_b = unsafe { builder.build_in_bounds_gep(elem_ty, b_base, &[i.into_int_value()], "b").expect("b") };
    let va = builder.build_load(elem_ty, addr_a, "va").expect("va");
    let vb = builder.build_load(elem_ty, addr_b, "vb").expect("vb");
    builder.build_unconditional_branch(check).expect("call");
    builder.position_at_end(check);
    let eq = match elem {
        Scalar::F32 | Scalar::F64 => {
            let tol = if elem == Scalar::F32 {
                llvm::const_f64(ctx, 1e-3).into_float_value()
            } else {
                llvm::const_f64(ctx, 1e-9).into_float_value()
            };
            let fa = builder.build_float_ext(va.into_float_value(), ctx.f64_type(), "a64").expect("a64");
            let fb = builder.build_float_ext(vb.into_float_value(), ctx.f64_type(), "b64").expect("b64");
            let d = builder.build_float_sub(fa, fb, "d").expect("d");
            let fabs_fn = llvm::declare_extern(module, ctx, "fabs", Some(ctx.f64_type().into()), &[ctx.f64_type().into()]);
            let dabs = builder
                .build_call(fabs_fn, &[d.into()], "fabs")
                .expect("fabs")
                .try_as_basic_value().expect_basic("call")
                .into_float_value();
            // tolerance relative to |ref|: (|fb| + 1.0) * tol (negatives included)
            let fb_abs = builder
                .build_call(fabs_fn, &[fb.into()], "fbabs")
                .expect("fbabs")
                .try_as_basic_value().expect_basic("call")
                .into_float_value();
            let ref64 = builder.build_float_add(fb_abs, llvm::const_f64(ctx, 1.0).into_float_value(), "b1").expect("b1");
            let tol_scaled = builder.build_float_mul(ref64, tol, "tol").expect("tol");
            builder.build_float_compare(inkwell::FloatPredicate::OLE, dabs, tol_scaled, "ole").expect("call")
        }
        _ => builder.build_int_compare(IPred::EQ, va.into_int_value(), vb.into_int_value(), "eq").expect("call"),
    };
    builder.build_conditional_branch(eq, next, mismatch).expect("call");
    builder.position_at_end(mismatch);
    builder.build_store(ok_addr, i1t.const_int(0, false)).expect("store_bad");
    builder.build_unconditional_branch(end).expect("call");
    builder.position_at_end(next);
    let inext = builder
        .build_int_add(i.into_int_value(), i64t.const_int(1, false), "inext")
        .expect("inext");
    builder.build_store(i_addr, inext).expect("store_i");
    builder.build_unconditional_branch(cond).expect("call");
    builder.position_at_end(end);
    let ok = builder.build_load(i1t, ok_addr, "ok").expect("load");
    builder.build_return(Some(&ok)).expect("ret");
    f
}

// ---- parallel wrapper -------------------------------------------------------

/// Emits `tessel_run_<name>`: calls the tiled kernel, possibly
/// distributed over pthreads (parallelize: threads) in slices of the
/// outermost loop.
#[allow(clippy::too_many_arguments)]
pub fn emit_run_wrapper<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    builder: &Builder<'ctx>,
    ex: &Externs<'ctx>,
    kernel: &Kernel,
    schedule: &AppliedSchedule,
    order_perm: &[usize],
    sched_fn: FunctionValue<'ctx>,
) -> FunctionValue<'ctx> {
    let name = format!("tessel_run_{}", kernel.name);
    if let Some(f) = module.get_function(&name) {
        return f;
    }
    let p = llvm::ptr(ctx);
    let i64t = ctx.i64_type();
    let nparams = kernel.params.len();
    let ndims = kernel.where_vars.len();
    let mut arg_types: Vec<BasicTypeEnum> = vec![p.into()];
    for _ in 0..nparams {
        arg_types.push(p.into());
    }
    for _ in 0..ndims {
        arg_types.push(i64t.into());
    }
    let f = module.add_function(
        &name,
        ctx.void_type().fn_type(
            &arg_types.iter().map(|t| inkwell::types::BasicMetadataTypeEnum::from(*t)).collect::<Vec<_>>(),
            false,
        ),
        None,
    );

    let entry = ctx.append_basic_block(f, "entry");
    builder.position_at_end(entry);
    let args = f.get_params().to_vec();
    let d0_pos = order_perm[0];
    let d0 = args[1 + nparams + d0_pos].into_int_value();

    let call_range = |builder: &Builder<'ctx>, lo: IntValue<'ctx>, hi: IntValue<'ctx>| {
        let mut cargs: Vec<BasicValueEnum<'ctx>> = Vec::new();
        for (i, a) in args.iter().enumerate() {
            if i >= 1 + nparams + ndims {
                break;
            }
            cargs.push(*a);
        }
        cargs.push(lo.into());
        cargs.push(hi.into());
        builder
            .build_call(sched_fn, &cargs.iter().map(|v| (*v).into()).collect::<Vec<_>>(), "call_range")
            .expect("call_range");
    };

    if !schedule.parallelize {
        call_range(builder, i64t.const_int(0, false), d0);
        builder.build_return(None).expect("ret");
        return f;
    }

    // --- version pthreads ---
    let ncpu = builder
        .build_call(ex.sysconf, &[llvm::const_i32(ctx, 84).into()], "sysconf")
        .expect("sysconf")
        .try_as_basic_value().expect_basic("call")
        .into_int_value();
    // T = clamp(min(ncpu, d0), 1, 16)
    let one = i64t.const_int(1, false);
    let cap = i64t.const_int(16, false);
    let t1 = builder.build_int_compare(IPred::SLT, ncpu, d0, "lt").expect("call");
    let tmin = builder.build_select(t1, ncpu, d0, "sel_min0").expect("sel_min0").into_int_value();
    let t2 = builder.build_int_compare(IPred::SLT, tmin, one, "lt1").expect("call");
    let tmin = builder.build_select(t2, one, tmin, "sel_min1").expect("sel_min1").into_int_value();
    let t3 = builder.build_int_compare(IPred::SGT, tmin, cap, "gt_cap").expect("call");
    let threads = builder.build_select(t3, cap, tmin, "sel_threads").expect("sel_threads").into_int_value();

    // if T <= 1: serial path
    let serial_bb = ctx.append_basic_block(f, "serial");
    let par_bb = ctx.append_basic_block(f, "par");
    let end_bb = ctx.append_basic_block(f, "run_end");
    let is_one = builder.build_int_compare(IPred::SLE, threads, one, "is_one").expect("call");
    builder.build_conditional_branch(is_one, serial_bb, par_bb).expect("call");
    builder.position_at_end(serial_bb);
    call_range(builder, i64t.const_int(0, false), d0);
    builder.build_unconditional_branch(end_bb).expect("call");

    // --- parallel path ---
    builder.position_at_end(par_bb);
    // argument struct: { ptr out, ptr params[n], i64 dims[n], i64 lo, i64 hi }
    let mut fields: Vec<BasicTypeEnum> = vec![p.into()];
    for _ in 0..nparams {
        fields.push(p.into());
    }
    for _ in 0..ndims {
        fields.push(i64t.into());
    }
    fields.push(i64t.into());
    fields.push(i64t.into());
    let arg_struct = ctx.struct_type(&fields, false);

    let max_t = 16usize;
    let tid_arr = builder
        .build_array_alloca(ctx.i64_type(), llvm::const_i64(ctx, max_t as i64).into_int_value(), "tid_arr")
        .expect("tid_arr");
    let args_arr = builder
        .build_array_alloca(arg_struct, llvm::const_i64(ctx, max_t as i64).into_int_value(), "args_arr")
        .expect("args_arr");
    let trampoline = emit_trampoline(ctx, module, &name, arg_struct, sched_fn, nparams);

    let i_addr = builder.build_alloca(i64t, "i_addr").expect("i_addr");
    builder.build_store(i_addr, i64t.const_int(1, false)).expect("store_i");
    let spawn_cond = ctx.append_basic_block(f, "spawn_cond");
    let spawn_body = ctx.append_basic_block(f, "spawn_body");
    let spawn_end = ctx.append_basic_block(f, "spawn_end");
    builder.build_unconditional_branch(spawn_cond).expect("call");
    builder.position_at_end(spawn_cond);
    let i = builder.build_load(i64t, i_addr, "i").expect("load");
    let cont = builder.build_int_compare(IPred::SLT, i.into_int_value(), threads, "cont").expect("call");
    builder.build_conditional_branch(cont, spawn_body, spawn_end).expect("call");
    builder.position_at_end(spawn_body);
    // fill the struct: slice i -> [i*d0/T, (i+1)*d0/T).expect("alloca")
    let iv = i.into_int_value();
    let chunk = builder.build_int_signed_div(d0, threads, "chunk").expect("chunk");
    let lo_i = builder.build_int_mul(iv, chunk, "lo").expect("lo");
    let lo_p1 = builder.build_int_add(iv, one, "lo_p1").expect("call");
    let hi_mul = builder.build_int_mul(lo_p1, chunk, "hi").expect("hi");
    let hi_i = builder.build_select(
        builder.build_int_compare(IPred::SGT, hi_mul, d0, "over").expect("call"),
        d0,
        hi_mul,
        "hi_cap",
    ).expect("call")
    .into_int_value();
    let slot = unsafe {
        builder
            .build_in_bounds_gep(arg_struct, args_arr, &[iv], "slot")
            .expect("slot")
    };
    for (k, a) in args.iter().enumerate() {
        if k >= 1 + nparams + ndims {
            break;
        }
        let fp = unsafe {
            builder
                .build_struct_gep(arg_struct, slot, k as u32, "fp")
                .expect("fp")
        };
        builder.build_store(fp, *a).expect("store_arg");
    }
    let lo_f = 1 + nparams + ndims;
    let fp_lo = unsafe { builder.build_struct_gep(arg_struct, slot, lo_f as u32, "flo").expect("flo") };
    builder.build_store(fp_lo, lo_i).expect("store_lo");
    let fp_hi = unsafe { builder.build_struct_gep(arg_struct, slot, (lo_f + 1) as u32, "fhi").expect("fhi") };
    builder.build_store(fp_hi, hi_i).expect("store_hi");
    // pthread_create(&tid[i], NULL, trampoline, slot)
    let tid_slot = unsafe {
        builder
            .build_in_bounds_gep(ctx.i64_type(), tid_arr, &[iv], "tid_slot")
            .expect("tid_slot")
    };
    builder
        .build_call(
            ex.pthread_create,
            &[
                tid_slot.into(),
                llvm::ptr(ctx).const_null().into(),
                trampoline.as_global_value().as_pointer_value().into(),
                slot.into(),
            ],
            "pthread_create",
        )
        .expect("pthread_create");
    let inext = builder.build_int_add(iv, one, "i1").expect("i1");
    builder.build_store(i_addr, inext).expect("store_i");
    builder.build_unconditional_branch(spawn_cond).expect("call");
    builder.position_at_end(spawn_end);
    // slice 0 inlined: [0, d0/T).expect("div")
    let chunk0 = builder.build_int_signed_div(d0, threads, "chunk0").expect("chunk0");
    call_range(builder, i64t.const_int(0, false), chunk0);
    // join
    builder.build_store(i_addr, i64t.const_int(1, false)).expect("store_i");
    let join_cond = ctx.append_basic_block(f, "join_cond");
    let join_body = ctx.append_basic_block(f, "join_body");
    let join_end = ctx.append_basic_block(f, "join_end");
    builder.build_unconditional_branch(join_cond).expect("call");
    builder.position_at_end(join_cond);
    let j = builder.build_load(i64t, i_addr, "j").expect("load");
    let cont = builder.build_int_compare(IPred::SLT, j.into_int_value(), threads, "cont").expect("call");
    builder.build_conditional_branch(cont, join_body, join_end).expect("call");
    builder.position_at_end(join_body);
    let jv = j.into_int_value();
    let tid_slot = unsafe {
        builder
            .build_in_bounds_gep(ctx.i64_type(), tid_arr, &[jv], "tid_slot")
            .expect("tid_slot")
    };
    let tid = builder
        .build_load(ctx.i64_type(), tid_slot, "tid")
        .expect("tid");
    builder
        .build_call(ex.pthread_join, &[tid.into(), llvm::ptr(ctx).const_null().into()], "pthread_join")
        .expect("pthread_join");
    let jnext = builder.build_int_add(jv, one, "j1").expect("j1");
    builder.build_store(i_addr, jnext).expect("store_j");
    builder.build_unconditional_branch(join_cond).expect("call");
    builder.position_at_end(join_end);
    builder.build_unconditional_branch(end_bb).expect("call");
    builder.position_at_end(end_bb);
    builder.build_return(None).expect("ret");
    f
}

/// Emits the pthread trampoline: unpacks the struct -> calls the kernel.
fn emit_trampoline<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    wrapper_name: &str,
    arg_struct: inkwell::types::StructType<'ctx>,
    sched_fn: FunctionValue<'ctx>,
    nparams: usize,
) -> FunctionValue<'ctx> {
    let name = format!("{}_tramp", wrapper_name);
    if let Some(f) = module.get_function(&name) {
        return f;
    }
    let p = llvm::ptr(ctx);
    let i64t = ctx.i64_type();
    let f = module.add_function(&name, p.fn_type(&[p.into()], false), None);
    let entry = ctx.append_basic_block(f, "entry");
    let builder = ctx.create_builder();
    builder.position_at_end(entry);
    let arg = f.get_first_param().unwrap().into_pointer_value();
    let nfields = arg_struct.count_fields() as u32;
    let mut cargs: Vec<BasicValueEnum<'ctx>> = Vec::new();
    for k in 0..nfields - 2 {
        let fp = unsafe { builder.build_struct_gep(arg_struct, arg, k, "f").expect("f") };
        let ty: BasicTypeEnum<'ctx> = if (k as usize) <= nparams { p.into() } else { i64t.into() };
        let v = builder.build_load(ty, fp, "load").expect("load");
        cargs.push(v);
    }
    let flo = unsafe {
        builder
            .build_struct_gep(arg_struct, arg, nfields - 2, "flo")
            .expect("gep")
    };
    let fhi = unsafe {
        builder
            .build_struct_gep(arg_struct, arg, nfields - 1, "fhi")
            .expect("gep")
    };
    let lo = builder.build_load(i64t, flo, "lo").expect("lo");
    let hi = builder.build_load(i64t, fhi, "hi").expect("hi");
    cargs.push(lo);
    cargs.push(hi);
    builder
        .build_call(sched_fn, &cargs.iter().map(|v| (*v).into()).collect::<Vec<_>>(), "call_tramp")
        .expect("call_tramp");
    builder
        .build_return(Some(&llvm::ptr(ctx).const_null()))
        .expect("ret");
    f
}

// ---- harness main ------------------------------------------------------------

/// Emits `main`: --test (correctness vs naive) and --bench (timing vs naive).
pub fn emit_main<'ctx>(
    ctx: &'ctx Context,
    module: &Module<'ctx>,
    ex: &Externs<'ctx>,
    scheduled: &[(Kernel, AppliedSchedule, FunctionValue<'ctx>, FunctionValue<'ctx>, FunctionValue<'ctx>)],
    name_strs: &HashMap<String, PointerValue<'ctx>>,
) -> FunctionValue<'ctx> {
    let i32t = ctx.i32_type();
    let i64t = ctx.i64_type();
    let p = llvm::ptr(ctx);
    let main_fn = llvm::get_or_add_fn(module, "main", i32t.fn_type(&[i32t.into(), p.into()], false));
    let entry = ctx.append_basic_block(main_fn, "entry");
    let builder = ctx.create_builder();
    builder.position_at_end(entry);

    // argc <= 1: no argv[1] -> run the user program
    // (tessel_user_main of the v0.2 fns) then exit, without touching argv[1]
    let args_bb = ctx.append_basic_block(main_fn, "with_args");
    let plain_bb = ctx.append_basic_block(main_fn, "plain");
    let argc = main_fn.get_nth_param(0).unwrap().into_int_value();
    let has_args = builder
        .build_int_compare(IPred::SGT, argc, i32t.const_int(1, false), "has_args")
        .expect("cmp");
    builder
        .build_conditional_branch(has_args, args_bb, plain_bb)
        .expect("br");
    builder.position_at_end(args_bb);

    let (mode_test, mode_bench) = {
        // strcmp(argv[1], "--test") == 0 / "--bench"
        let strcmp = llvm::declare_extern(module, ctx, "strcmp", Some(i32t.into()), &[p.into(), p.into()]);
        let args = main_fn.get_params().to_vec();
        let argv = args[1].into_pointer_value();
        let a1 = unsafe {
            builder
                .build_in_bounds_gep(p, argv, &[i64t.const_int(1, false)], "a1")
                .expect("a1")
        };
        let s1 = builder.build_load(p, a1, "s1").expect("s1");
        let s_test = llvm::global_str(&builder, module, ctx, "--test", "s_test");
        let s_bench = llvm::global_str(&builder, module, ctx, "--bench", "s_bench");
        let rt = builder
            .build_call(strcmp, &[s1.into(), s_test.into()], "strcmp_t")
            .expect("strcmp_t")
            .try_as_basic_value().expect_basic("call")
            .into_int_value();
        let rb = builder
            .build_call(strcmp, &[s1.into(), s_bench.into()], "strcmp_b")
            .expect("strcmp_b")
            .try_as_basic_value().expect_basic("call")
            .into_int_value();
        let z = i32t.const_int(0, false);
        (
            builder.build_int_compare(IPred::EQ, rt, z, "is_test").expect("call"),
            builder.build_int_compare(IPred::EQ, rb, z, "is_bench").expect("call"),
        )
    };

    let no_args_bb = ctx.append_basic_block(main_fn, "no_args");
    let test_bb = ctx.append_basic_block(main_fn, "test_mode");
    let bench_bb = ctx.append_basic_block(main_fn, "bench_mode");
    let end_bb = ctx.append_basic_block(main_fn, "main_end");
    builder.build_conditional_branch(mode_test, test_bb, no_args_bb).expect("call");
    builder.position_at_end(no_args_bb);
    builder.build_conditional_branch(mode_bench, bench_bb, test_bb).expect("call");
    builder.position_at_end(test_bb);

    for (kernel, schedule, sched_fn, naive_fn, run_fn) in scheduled {
        gen_test_sequence(ctx, &builder, module, ex, kernel, schedule, *sched_fn, *naive_fn, *run_fn, name_strs)
            .expect("gen_test_sequence");
    }
    builder
        .build_return(Some(&i32t.const_int(0, false)))
        .expect("ret");

    builder.position_at_end(bench_bb);
    for (kernel, schedule, sched_fn, naive_fn, run_fn) in scheduled {
        gen_bench_sequence(ctx, &builder, module, ex, kernel, schedule, *sched_fn, *naive_fn, *run_fn, name_strs)
            .expect("gen_bench_sequence");
    }
    builder
        .build_return(Some(&i32t.const_int(0, false)))
        .expect("ret");

    builder.position_at_end(end_bb);
    builder
        .build_return(Some(&i32t.const_int(0, false)))
        .expect("ret");

    // sans argument : le programme utilisateur s'il existe
    builder.position_at_end(plain_bb);
    if let Some(um) = module.get_function("tessel_user_main") {
        builder.build_call(um, &[], "um").expect("call");
    }
    builder
        .build_return(Some(&i32t.const_int(0, false)))
        .expect("ret");
    main_fn
}

#[allow(clippy::too_many_arguments)]
fn gen_test_sequence<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    module: &Module<'ctx>,
    ex: &Externs<'ctx>,
    kernel: &Kernel,
    _schedule: &AppliedSchedule,
    _sched_fn: FunctionValue<'ctx>,
    naive_fn: FunctionValue<'ctx>,
    run_fn: FunctionValue<'ctx>,
    name_strs: &HashMap<String, PointerValue<'ctx>>,
) -> Result<(), crate::CodegenError> {
    let i32t = ctx.i32_type();
    let i64t = ctx.i64_type();
    let p = llvm::ptr(ctx);
    let rank = kernel.ret.dims.len();
    let elem = kernel.ret.elem;
    let fill_fn = emit_fill(ctx, module, ex, elem);
    let cmp_fn = emit_cmp(ctx, module, elem);
    let kname = name_strs
        .get(&kernel.name)
        .copied()
        .expect("kname");

    for dims in test_sizes(rank) {
        // n = prod(dims)
        let mut n: IntValue<'ctx> = i64t.const_int(1, false);
        for d in &dims {
            n = builder.build_int_mul(n, i64t.const_int(*d as u64, false), "nmul").expect("nmul");
        }
        let bytes = builder
            .build_int_mul(n, i64t.const_int(llvm::elem_size(elem) as u64, false), "bytes")
            .expect("bytes");
        let out_buf = builder.build_call(ex.malloc, &[bytes.into()], "out_buf").expect("out_buf").try_as_basic_value().expect_basic("call").into_pointer_value();
        let ref_buf = builder.build_call(ex.malloc, &[bytes.into()], "ref_buf").expect("ref_buf").try_as_basic_value().expect_basic("call").into_pointer_value();
        let _ = n;

        // input buffers filled deterministically
        let mut in_bufs: Vec<PointerValue<'ctx>> = Vec::new();
        for (pi, (_, pt)) in kernel.params.iter().enumerate() {
            let t = pt.tensor();
            // number of elements of the input buffer
            let mut ne: IntValue<'ctx> = i64t.const_int(1, false);
            for d in &t.dims {
                match d {
                    tessel_ir::Dim::Lit(l) => {
                        ne = builder.build_int_mul(ne, i64t.const_int(*l as u64, false), "ne").expect("ne");
                    }
                    tessel_ir::Dim::Var(v) => {
                        let dv = kernel_ret_dim_index(kernel, rank, v)
                            .and_then(|i| dims.get(i).copied())
                            .unwrap_or(dims[0]);
                        ne = builder.build_int_mul(ne, i64t.const_int(dv as u64, false), "ne").expect("ne");
                    }
                }
            }
            let nb = builder
                .build_int_mul(ne, i64t.const_int(llvm::elem_size(t.elem) as u64, false), "nb")
                .expect("nb");
            let buf = builder.build_call(ex.malloc, &[nb.into()], &format!("in{}", pi)).expect("malloc").try_as_basic_value().expect_basic("call").into_pointer_value();
            builder
                .build_call(fill_fn, &[buf.into(), ne.into()], "fill")
                .expect("fill");
            in_bufs.push(buf);
        }
        // also fill out/ref (deterministic) before the computation
        builder.build_call(fill_fn, &[out_buf.into(), n.into()], "fill_out").expect("fill_out");
        builder.build_call(fill_fn, &[ref_buf.into(), n.into()], "fill_ref").expect("fill_ref");

        // dims -> i64 values (resolution: ret Var v -> dims[index])
        let mut cargs: Vec<BasicValueEnum<'ctx>> = Vec::new();
        for (i, buf) in in_bufs.iter().enumerate() {
            cargs.push((*buf).into());
            let _ = i;
        }
        for v in &kernel.where_vars {
            let idx = kernel_ret_dim_index(kernel, rank, v);
            let dv = idx
                .and_then(|i| dims.get(i).copied())
                .unwrap_or(dims[0]);
            cargs.push(i64t.const_int(dv as u64, false).into());
        }
        let lo = i64t.const_int(0, false);
        let d0 = i64t.const_int(dims[0] as u64, false);

        // kernel scheduled via wrapper (out, params..., dims...) - no lo/hi
        let mut rcargs = cargs.clone();
        rcargs.insert(0, out_buf.into());
        builder
            .build_call(run_fn, &rcargs.iter().map(|v| (*v).into()).collect::<Vec<_>>(), "run_call")
            .expect("run_call");
        // naive -> ref: (out, params..., dims..., 0, dims[0])
        let mut ncargs = cargs.clone();
        ncargs.insert(0, ref_buf.into());
        ncargs.push(lo.into());
        ncargs.push(d0.into());
        builder
            .build_call(naive_fn, &ncargs.iter().map(|v| (*v).into()).collect::<Vec<_>>(), "naive_call")
            .expect("naive_call");

        let nelem = builder
            .build_int_mul(n, i64t.const_int(1, false), "nelem")
            .expect("nelem");
        let ok = builder
            .build_call(cmp_fn, &[out_buf.into(), ref_buf.into(), nelem.into()], "cmp")
            .expect("cmp")
            .try_as_basic_value().expect_basic("call")
            .into_int_value();

        // printf("OK <name> [dims]") or MISMATCH
        let fmt_ok = llvm::global_str(
            builder, module, ctx,
            &format!("%s [{}] : OK\n", dims_fmt(kernel)),
            &format!("fmt_ok_{}", kernel.name),
        );
        let fmt_bad = llvm::global_str(
            builder, module, ctx,
            &format!("%s [{}] : MISMATCH\n", dims_fmt(kernel)),
            &format!("fmt_bad_{}", kernel.name),
        );
        let bad_bb = ctx.append_basic_block(main_fn_of(builder), "bad");
        let good_bb = ctx.append_basic_block(main_fn_of(builder), "good");
        builder.build_conditional_branch(ok.into(), good_bb, bad_bb).expect("call");
        builder.position_at_end(bad_bb);
        let mut pargs: Vec<BasicValueEnum<'ctx>> = vec![fmt_bad.into(), kname.into()];
        for d in &kernel.ret.dims {
            if let tessel_ir::Dim::Var(v) = d {
                let idx = kernel_ret_dim_index(kernel, rank, v);
                let dv = idx.and_then(|i| dims.get(i).copied()).unwrap_or(dims[0]);
                pargs.push(i64t.const_int(dv as u64, false).into());
            }
        }
        builder
            .build_call(ex.printf, &pargs.iter().map(|v| (*v).into()).collect::<Vec<_>>(), "printf")
            .expect("printf");
        let exit_fn = llvm::declare_extern(module, ctx, "exit", None, &[i32t.into()]);
        builder
            .build_call(exit_fn, &[i32t.const_int(1, false).into()], "exit")
            .expect("exit");
        builder.build_unreachable();
        builder.position_at_end(good_bb);
        let mut pargs: Vec<BasicValueEnum<'ctx>> = vec![fmt_ok.into(), kname.into()];
        for d in &kernel.ret.dims {
            if let tessel_ir::Dim::Var(v) = d {
                let idx = kernel_ret_dim_index(kernel, rank, v);
                let dv = idx.and_then(|i| dims.get(i).copied()).unwrap_or(dims[0]);
                pargs.push(i64t.const_int(dv as u64, false).into());
            }
        }
        builder
            .build_call(ex.printf, &pargs.iter().map(|v| (*v).into()).collect::<Vec<_>>(), "printf")
            .expect("printf");
    }
    Ok(())
}

/// Value of dims[0] as an LLVM i64 (bounds of the naive variant).
fn d0v_naive<'ctx>(ctx: &'ctx Context, _builder: &Builder<'ctx>, dims: &[i64]) -> BasicValueEnum<'ctx> {
    llvm::const_i64(ctx, dims[0])
}

fn main_fn_of<'ctx>(builder: &Builder<'ctx>) -> FunctionValue<'ctx> {
    builder.get_insert_block().and_then(|bb| bb.get_parent()).expect("main_fn")
}

fn dims_fmt(kernel: &Kernel) -> String {
    // literal dims hardcoded, variables as %lld (passed as varargs)
    kernel
        .ret
        .dims
        .iter()
        .map(|d| match d {
            tessel_ir::Dim::Lit(n) => n.to_string(),
            tessel_ir::Dim::Var(_) => "%lld".to_string(),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Index in the test dims of a `where` variable, based on the ret.
fn kernel_ret_dim_index(kernel: &Kernel, _rank: usize, var: &str) -> Option<usize> {
    kernel.ret.dims.iter().position(|d| matches!(d, tessel_ir::Dim::Var(v) if v == var))
}

#[allow(clippy::too_many_arguments)]
fn gen_bench_sequence<'ctx>(
    ctx: &'ctx Context,
    builder: &Builder<'ctx>,
    module: &Module<'ctx>,
    ex: &Externs<'ctx>,
    kernel: &Kernel,
    _schedule: &AppliedSchedule,
    _sched_fn: FunctionValue<'ctx>,
    naive_fn: FunctionValue<'ctx>,
    run_fn: FunctionValue<'ctx>,
    name_strs: &HashMap<String, PointerValue<'ctx>>,
) -> Result<(), crate::CodegenError> {
    let i32t = ctx.i32_type();
    let i64t = ctx.i64_type();
    let rank = kernel.ret.dims.len();
    let elem = kernel.ret.elem;
    let fill_fn = emit_fill(ctx, module, ex, elem);
    let now_ms = emit_now_ms(ctx, module, ex);
    let kname = name_strs.get(&kernel.name).copied().expect("kname");

    let dims = test_sizes(rank).last().cloned().expect("dims");
    let mut n: IntValue<'ctx> = i64t.const_int(1, false);
    for d in &dims {
        n = builder.build_int_mul(n, i64t.const_int(*d as u64, false), "nmul").expect("nmul");
    }
    let bytes = builder
        .build_int_mul(n, i64t.const_int(llvm::elem_size(elem) as u64, false), "bytes")
        .expect("bytes");
    let out_buf = builder.build_call(ex.malloc, &[bytes.into()], "out_buf").expect("out_buf").try_as_basic_value().expect_basic("call").into_pointer_value();
    let mut in_bufs: Vec<PointerValue<'ctx>> = Vec::new();
    for (pi, (_, pt)) in kernel.params.iter().enumerate() {
        let t = pt.tensor();
        let mut ne: IntValue<'ctx> = i64t.const_int(1, false);
        for d in &t.dims {
            match d {
                tessel_ir::Dim::Lit(l) => {
                    ne = builder.build_int_mul(ne, i64t.const_int(*l as u64, false), "ne").expect("ne");
                }
                tessel_ir::Dim::Var(v) => {
                    let dv = kernel_ret_dim_index(kernel, rank, v).and_then(|i| dims.get(i).copied()).unwrap_or(dims[0]);
                    ne = builder.build_int_mul(ne, i64t.const_int(dv as u64, false), "ne").expect("ne");
                }
            }
        }
        let nb = builder
            .build_int_mul(ne, i64t.const_int(llvm::elem_size(t.elem) as u64, false), "nb")
            .expect("nb");
        let buf = builder.build_call(ex.malloc, &[nb.into()], &format!("in{}", pi)).expect("malloc").try_as_basic_value().expect_basic("call").into_pointer_value();
        builder.build_call(fill_fn, &[buf.into(), ne.into()], "fill").expect("fill");
        in_bufs.push(buf);
    }
    builder.build_call(fill_fn, &[out_buf.into(), n.into()], "fill_out").expect("fill_out");

    let mut base_cargs: Vec<BasicValueEnum<'ctx>> = Vec::new();
    for buf in &in_bufs {
        base_cargs.push((*buf).into());
    }
    for v in &kernel.where_vars {
        let idx = kernel_ret_dim_index(kernel, rank, v);
        let dv = idx.and_then(|i| dims.get(i).copied()).unwrap_or(dims[0]);
        base_cargs.push(i64t.const_int(dv as u64, false).into());
    }
    let lo = i64t.const_int(0, false);
    // dims[0] is always a test constant (test_sizes): no fragile indexing
    let d0v: BasicValueEnum<'ctx> = i64t.const_int(dims[0] as u64, false).into();

    // timing: warm-up + 3 measurements, minimum kept
    let reps = 3u64;
    let best_sched_addr = builder.build_alloca(i64t, "best_sched").expect("best_sched");
    let best_naive_addr = builder.build_alloca(i64t, "best_naive").expect("best_naive");
    builder.build_store(best_sched_addr, i64t.const_int(i64::MAX as u64, false)).expect("store_max");
    builder.build_store(best_naive_addr, i64t.const_int(i64::MAX as u64, false)).expect("store_max");

    let cur_fn = main_fn_of(builder);
    let warm = ctx.append_basic_block(cur_fn, "warm");
    let warm_end = ctx.append_basic_block(cur_fn, "warm_end");
    builder.build_unconditional_branch(warm).expect("call");
    builder.position_at_end(warm);
    let mut rcargs = base_cargs.clone();
    rcargs.insert(0, out_buf.into());
    builder.build_call(run_fn, &rcargs.iter().map(|v| (*v).into()).collect::<Vec<_>>(), "warm_call").expect("warm_call");
    builder.build_unconditional_branch(warm_end).expect("call");
    builder.position_at_end(warm_end);

    for (best_addr, callee) in [(best_sched_addr, run_fn), (best_naive_addr, naive_fn)] {
        let i_addr = builder.build_alloca(i64t, "i_addr").expect("i_addr");
        builder.build_store(i_addr, i64t.const_int(0, false)).expect("store_i");
        let cond = ctx.append_basic_block(cur_fn, "bench_cond");
        let body = ctx.append_basic_block(cur_fn, "bench_body");
        let end = ctx.append_basic_block(cur_fn, "bench_end");
        builder.build_unconditional_branch(cond).expect("call");
        builder.position_at_end(cond);
        let i = builder.build_load(i64t, i_addr, "i").expect("load");
        let cont = builder.build_int_compare(IPred::SLT, i.into_int_value(), i64t.const_int(reps, false), "cont").expect("call");
        builder.build_conditional_branch(cont, body, end).expect("call");
        builder.position_at_end(body);
        let t0 = builder.build_call(now_ms, &[], "t0").expect("t0").try_as_basic_value().expect_basic("call").into_float_value();
        let mut cargs = base_cargs.clone();
        cargs.insert(0, out_buf.into());
        if std::ptr::eq(callee.as_value_ref(), naive_fn.as_value_ref()) {
            // the naive variant expects (lo, hi); the wrapper does not
            cargs.push(lo.into());
            cargs.push(d0v_naive(ctx, builder, &dims));
        }
        builder.build_call(callee, &cargs.iter().map(|v| (*v).into()).collect::<Vec<_>>(), "bench_call").expect("bench_call");
        let t1 = builder.build_call(now_ms, &[], "t1").expect("t1").try_as_basic_value().expect_basic("call").into_float_value();
        let dt = builder.build_float_sub(t1, t0, "dt").expect("dt");
        // now_ms already returns milliseconds: no re-conversion
        let dms_i = builder.build_cast(InstructionOpcode::FPToSI, dt, i64t, "dti").expect("dti").into_int_value();
        let best = builder.build_load(i64t, best_addr, "best").expect("best").into_int_value();
        let better = builder.build_int_compare(IPred::SLT, dms_i, best, "better").expect("call");
        let nb = builder.build_select(better, dms_i, best, "nb").expect("call");
        builder.build_store(best_addr, nb).expect("store_best");
        let inext = builder.build_int_add(i.into_int_value(), i64t.const_int(1, false), "i1").expect("i1");
        builder.build_store(i_addr, inext).expect("store_i");
        builder.build_unconditional_branch(cond).expect("call");
        builder.position_at_end(end);
    }

    // bench result printf
    let bs = builder.build_load(i64t, best_sched_addr, "bs").expect("bs");
    let bn = builder.build_load(i64t, best_naive_addr, "bn").expect("bn");
    let bsf = builder.build_cast(InstructionOpcode::SIToFP, bs, ctx.f64_type(), "bsf").expect("bsf").into_float_value();
    let bnf = builder.build_cast(InstructionOpcode::SIToFP, bn, ctx.f64_type(), "bnf").expect("bnf").into_float_value();
    let speed = builder.build_float_div(bnf, bsf, "speed").expect("speed");
    // integer: x100 for 2 decimals, then /100 at display time via %.2f
    let speed100 = builder.build_float_mul(speed, llvm::const_f64(ctx, 100.0).into_float_value(), "s100").expect("s100");
    let speed100i = builder.build_cast(InstructionOpcode::FPToSI, speed100, i64t, "speed100i").expect("speed100i").into_int_value();
    let speed2 = builder.build_cast(InstructionOpcode::SIToFP, speed100i, ctx.f64_type(), "s2").expect("s2").into_float_value();
    let speed = builder.build_float_div(speed2, llvm::const_f64(ctx, 100.0).into_float_value(), "s").expect("s");

    let fmt_ok = llvm::global_str(
        builder, module, ctx,
        &format!("%s [{}] : %.2f ms (vs %.2f ms naive) -> %.2fx\n", dims_fmt(kernel)),
        &format!("fmt_bench_{}", kernel.name),
    );
    let fmt_slow = llvm::global_str(
        builder, module, ctx,
        &format!("%s [{}] : %.2f ms (vs %.2f ms naive) -> %.2fx (SLOWER)\n", dims_fmt(kernel)),
        &format!("fmt_slow_{}", kernel.name),
    );
    let faster = builder.build_float_compare(inkwell::FloatPredicate::OGE, speed, llvm::const_f64(ctx, 1.0).into_float_value(), "ge1").expect("call");
    let fmt = builder
        .build_select(faster, BasicValueEnum::from(fmt_ok), BasicValueEnum::from(fmt_slow), "sel_fmt")
        .expect("sel_fmt")
        .into_pointer_value();
    let mut pargs: Vec<BasicValueEnum<'ctx>> = vec![fmt.into(), kname.into()];
    for d in &kernel.ret.dims {
        if let tessel_ir::Dim::Var(v) = d {
            let idx = kernel_ret_dim_index(kernel, rank, v);
            let dv = idx.and_then(|i| dims.get(i).copied()).unwrap_or(dims[0]);
            pargs.push(i64t.const_int(dv as u64, false).into());
        }
    }
    pargs.push(bsf.into());
    pargs.push(bnf.into());
    pargs.push(speed.into());
    builder
        .build_call(ex.printf, &pargs.iter().map(|v| (*v).into()).collect::<Vec<_>>(), "printf")
        .expect("printf");
    Ok(())
}