//! tessel-codegen: generates the LLVM IR via inkwell for the kernels +
//! schedules (harness --test/--bench included). Fusion is Phase 2.

pub mod kernel;
pub mod user;
pub mod stdlib;
pub mod llvm;
pub mod schedule;
pub mod wasm;
pub mod gpu;

use std::collections::HashMap;

use inkwell::context::Context;
use inkwell::types::BasicTypeEnum;
use inkwell::values::FunctionValue;

use tessel_ir::{Module, TirError};

/// Generates the textual LLVM IR (.ll) of the module.
pub fn generate_ll(module: &Module) -> Result<String, CodegenError> {
    let ctx = Context::create();
    let llvm_module = ctx.create_module("tessel");

    for k in &module.kernels {
        let mut env = tessel_ir::types::TyEnv::for_kernel(k, module);
        env.check_kernel(k)?;
    }

    let builder = ctx.create_builder();
    let ex = llvm::Externs::declare(&llvm_module, &ctx);

    let all_kernels: HashMap<String, tessel_ir::Kernel> = module
        .kernels
        .iter()
        .map(|k| (k.name.clone(), k.clone()))
        .collect();

    let order_perm_of = |sch: &tessel_schedule::AppliedSchedule, rank: usize| match sch.order {
        tessel_schedule::Order::RowMajor => (0..rank).collect::<Vec<usize>>(),
        tessel_schedule::Order::ColumnMajor => {
            let mut p: Vec<usize> = (0..rank).collect();
            if rank >= 2 {
                p.swap(0, 1);
            }
            p
        }
    };

    // 1) naive variant of each kernel (--test/--bench reference)
    for k in &module.kernels {
        let rank = k.ret.dims.len();
        let schedule = match module.schedule_for(&k.name) {
            Some(_) => tessel_schedule::apply(module, &k.name)?,
            None => tessel_schedule::AppliedSchedule {
                tile: vec![1; rank],
                order: tessel_schedule::Order::RowMajor,
                vectorize: tessel_schedule::VectorizeCfg { width: 0 },
                parallelize: false,
                boundary: tessel_ir::Boundary::Clamp,
            },
        };
        let tile_plan = tessel_schedule::TilePlan::new(vec![1; rank], rank)?;
        let order_perm: Vec<usize> = (0..rank).collect();
        let fn_value = make_kernel_fn(&llvm_module, &ctx, k, &format!("tessel_naive_{}", k.name));
        kernel::gen_kernel_body(
            &ctx, &builder, &llvm_module, &ex, k, &schedule, &tile_plan, &order_perm,
            fn_value, &all_kernels, false,
        )?;
    }

    // 2) tiled kernels (kernels with a schedule)
    let mut scheduled: Vec<(_, _, _, _)> = Vec::new();
    for s in &module.schedules {
        let k = module
            .kernel(&s.name)
            .ok_or_else(|| CodegenError(format!("schedule `{}`: unknown kernel", s.name)))?;
        let schedule = tessel_schedule::apply(module, &k.name)?;
        let rank = k.ret.dims.len();
        let tile_plan = tessel_schedule::TilePlan::new(schedule.tile.clone(), rank)?;
        let order_perm = order_perm_of(&schedule, rank);
        let fn_value = make_kernel_fn(&llvm_module, &ctx, k, &format!("tessel_kernel_{}_range", k.name));
        kernel::gen_kernel_body(
            &ctx, &builder, &llvm_module, &ex, k, &schedule, &tile_plan, &order_perm,
            fn_value, &all_kernels, true,
        )?;
        let naive_fn = llvm_module
            .get_function(&format!("tessel_naive_{}", k.name))
            .expect("naive");
        scheduled.push((k.clone(), schedule, fn_value, naive_fn));
    }

    // 3) execution wrappers (serial or pthreads)
    let mut wrapped: Vec<(_, _, _, _, _)> = Vec::new();
    for (k, sch, sched_fn, naive_fn) in &scheduled {
        let order_perm = order_perm_of(sch, k.ret.dims.len());
        let run_fn =
            schedule::emit_run_wrapper(&ctx, &llvm_module, &builder, &ex, k, sch, &order_perm, *sched_fn);
        wrapped.push((k.clone(), sch.clone(), *sched_fn, *naive_fn, run_fn));
    }

    // 4) harness --test / --bench
    // 4.5) v0.2 imperative fns coexisting with kernels (Phase 5):
    // the harness main calls tessel_user_main in no-argument mode
    if !module.fns.is_empty() && !wrapped.is_empty() {
        user::compile_fns(&ctx, &llvm_module, &builder, &ex, &module.fns, &module.structs)?;
    }
    if !module.pipelines.is_empty() {
        // Phase 2 pipelines: main = stage verification harness
        let pipeline = &module.pipelines[0];
        user::emit_pipeline_main(&ctx, &llvm_module, &builder, &ex, pipeline, &module.kernels)?;
    } else if wrapped.is_empty() && !module.fns.is_empty() {
        // purely imperative module (string_ops, result_demo):
        // compiles the v0.2 fns and main calls tessel_user_main
        user::compile_fns(&ctx, &llvm_module, &builder, &ex, &module.fns, &module.structs)?;
        let i32t = ctx.i32_type();
        let p = llvm::ptr(&ctx);
        let main_fn =
            llvm::get_or_add_fn(&llvm_module, "main", i32t.fn_type(&[i32t.into(), p.into()], false));
        let entry = ctx.append_basic_block(main_fn, "entry");
        builder.position_at_end(entry);
        let um = llvm_module.get_function("tessel_user_main").expect("user main");
        let _ = builder.build_call(um, &[], "um");
        builder.build_return(Some(&i32t.const_int(0, false))).expect("ret");
    } else if wrapped.is_empty() {
        if !module.fns.is_empty() {
            user::compile_fns(&ctx, &llvm_module, &builder, &ex, &module.fns, &module.structs)?;
            let i32t = ctx.i32_type();
            let p = llvm::ptr(&ctx);
            let main_fn = llvm::get_or_add_fn(
                &llvm_module,
                "main",
                i32t.fn_type(&[i32t.into(), p.into()], false),
            );
            let entry = ctx.append_basic_block(main_fn, "entry");
            builder.position_at_end(entry);
            if let Some(um) = llvm_module.get_function("tessel_user_main") {
                let _ = builder
                    .build_call(um, &[], "um");
            }
            builder.build_return(Some(&i32t.const_int(0, false))).expect("ret");
        } else {
            return Err(CodegenError(
                "E-SCHED-001: no scheduled kernel in the module".into(),
            ));
        }
    } else {
        let mut name_strs = HashMap::new();
        for (k, _, _, _, _) in &wrapped {
            let g = llvm::global_str(&builder, &llvm_module, &ctx, &k.name, &format!("kname_{}", k.name));
            name_strs.insert(k.name.clone(), g);
        }
        schedule::emit_main(&ctx, &llvm_module, &ex, &wrapped, &name_strs);
    }

    // 5) verification then textual emission
    if let Err(e) = llvm_module.verify() {
        // tolerant mode: emit anyway for inspection/debug
        eprintln!("warning: LLVM verification: {}", e);
    }
    let text = llvm_module.print_to_string().to_string();
    Ok(crate::stdlib::assemble_helpers(&text))
}

fn make_kernel_fn<'ctx>(
    module: &inkwell::module::Module<'ctx>,
    ctx: &'ctx Context,
    k: &tessel_ir::Kernel,
    name: &str,
) -> FunctionValue<'ctx> {
    if let Some(f) = module.get_function(name) {
        return f;
    }
    let i64t = ctx.i64_type();
    let p = llvm::ptr(ctx);
    let mut args: Vec<BasicTypeEnum<'ctx>> = vec![p.into()];
    for _ in &k.params {
        args.push(p.into());
    }
    for _ in &k.where_vars {
        args.push(i64t.into());
    }
    args.push(i64t.into());
    args.push(i64t.into());
    module.add_function(
        name,
        ctx.void_type().fn_type(
            &args.iter().map(|t| inkwell::types::BasicMetadataTypeEnum::from(*t)).collect::<Vec<_>>(),
            false,
        ),
        None,
    )
}

/// Codegen errors.
#[derive(Debug)]
pub struct CodegenError(pub String);

impl std::fmt::Display for CodegenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for CodegenError {}

impl From<TirError> for CodegenError {
    fn from(e: TirError) -> CodegenError {
        CodegenError(e.0)
    }
}
