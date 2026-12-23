//! inkwell wrappers: LLVM types, external functions, format
//! strings, panic runtime. All low-level LLVM adaptations live here;
//! kernel.rs / tensor.rs / schedule.rs stay readable.

use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::types::{BasicTypeEnum, IntType};
use inkwell::values::{BasicValueEnum, FunctionValue, PointerValue};
use inkwell::AddressSpace;

use tessel_ir::{Scalar, TirError};

/// LLVM type of a Tessel scalar.
pub fn scalar_basic_type<'ctx>(ctx: &'ctx Context, s: Scalar) -> BasicTypeEnum<'ctx> {
    match s {
        Scalar::F32 => ctx.f32_type().into(),
        Scalar::F64 => ctx.f64_type().into(),
        Scalar::I32 | Scalar::U32 => ctx.i32_type().into(),
        Scalar::U8 => ctx.i8_type().into(),
        Scalar::Bool => ctx.bool_type().into(),
        Scalar::Nat | Scalar::Usize => ctx.i64_type().into(),
    }
}

/// Integer type (i64) used for dimensions and indices.
pub fn dim_int_type<'ctx>(ctx: &'ctx Context) -> IntType<'ctx> {
    ctx.i64_type()
}

/// Pointeur opaque (LLVM 15+).
pub fn ptr<'ctx>(ctx: &'ctx Context) -> inkwell::types::PointerType<'ctx> {
    ctx.ptr_type(AddressSpace::from(0u16))
}

/// Declares an external function (malloc, printf, clock_gettime, ...).
pub fn declare_extern<'ctx>(
    module: &Module<'ctx>,
    ctx: &'ctx Context,
    name: &str,
    ret: Option<BasicTypeEnum<'ctx>>,
    params: &[BasicTypeEnum<'ctx>],
) -> FunctionValue<'ctx> {
    if let Some(f) = module.get_function(name) {
        return f;
    }
    let params_md: Vec<inkwell::types::BasicMetadataTypeEnum<'ctx>> =
        params.iter().map(|t| (*t).into()).collect();
    let fn_type = match ret {
        Some(r) => match r {
            BasicTypeEnum::ArrayType(t) => t.fn_type(&params_md, false),
            BasicTypeEnum::FloatType(t) => t.fn_type(&params_md, false),
            BasicTypeEnum::IntType(t) => t.fn_type(&params_md, false),
            BasicTypeEnum::PointerType(t) => t.fn_type(&params_md, false),
            BasicTypeEnum::StructType(t) => t.fn_type(&params_md, false),
            BasicTypeEnum::VectorType(t) => t.fn_type(&params_md, false),
            BasicTypeEnum::ScalableVectorType(t) => t.fn_type(&params_md, false),
            BasicTypeEnum::ScalableVectorType(t) => t.fn_type(&params_md, false),
        },
        None => ctx.void_type().fn_type(&params_md, false),
    };
    module.add_function(name, fn_type, None)
}

/// Internal function of the module (create or fetch).
pub fn get_or_add_fn<'ctx>(
    module: &Module<'ctx>,
    name: &str,
    fn_type: inkwell::types::FunctionType<'ctx>,
) -> FunctionValue<'ctx> {
    module
        .get_function(name)
        .unwrap_or_else(|| module.add_function(name, fn_type, None))
}

/// Global constant string, returns pointer to it (i8*).
pub fn global_str<'ctx>(
    builder: &inkwell::builder::Builder<'ctx>,
    module: &Module<'ctx>,
    ctx: &'ctx Context,
    value: &str,
    name: &str,
) -> PointerValue<'ctx> {
    if let Some(g) = module.get_global(name) {
        return g.as_pointer_value();
    }
    let g = builder
        .build_global_string_ptr(value, name)
        .expect("global string");
    g.set_initializer(&ctx.const_string(value.as_bytes(), true));
    g.as_pointer_value()
}

/// libc externals used by the harness.
pub struct Externs<'ctx> {
    pub malloc: FunctionValue<'ctx>,
    pub free: FunctionValue<'ctx>,
    pub printf: FunctionValue<'ctx>,
    pub puts: FunctionValue<'ctx>,
    pub clock_gettime: FunctionValue<'ctx>,
    pub sysconf: FunctionValue<'ctx>,
    pub pthread_create: FunctionValue<'ctx>,
    pub pthread_join: FunctionValue<'ctx>,
    pub lcg_next: FunctionValue<'ctx>,
    pub panic_fn: FunctionValue<'ctx>,
}

impl<'ctx> Externs<'ctx> {
    pub fn declare(module: &Module<'ctx>, ctx: &'ctx Context) -> Externs<'ctx> {
        let p = ptr(ctx);
        let i32t = ctx.i32_type();
        let i64t = ctx.i64_type();
        let i8t = ctx.i8_type();
        let malloc = declare_extern(module, ctx, "malloc", Some(p.into()), &[i64t.into()]);
        let free = declare_extern(module, ctx, "free", None, &[p.into()]);
        let printf = get_or_add_fn(module, "printf", i32t.fn_type(&[p.into()], true));
        let puts = declare_extern(module, ctx, "puts", Some(i32t.into()), &[p.into()]);
        let timespec = ctx.struct_type(&[i64t.into(), i64t.into()], false);
        let clock_gettime = declare_extern(
            module,
            ctx,
            "clock_gettime",
            Some(i32t.into()),
            &[i32t.into(), timespec.ptr_type(AddressSpace::from(0u16)).into()],
        );
        let sysconf = declare_extern(module, ctx, "sysconf", Some(i64t.into()), &[i32t.into()]);
        let pthread_t = ctx.i64_type();
        let pthread_create = declare_extern(
            module,
            ctx,
            "pthread_create",
            Some(i32t.into()),
            &[
                pthread_t.ptr_type(AddressSpace::from(0u16)).into(),
                p.into(),
                p.into(),
                p.into(),
            ],
        );
        let pthread_join = declare_extern(
            module,
            ctx,
            "pthread_join",
            Some(i32t.into()),
            &[pthread_t.into(), p.into()],
        );
        // internal runtime: deterministic LCG to fill the buffers
        let lcg_next = get_or_add_fn(
            module,
            "tessel_lcg_next",
            i64t.fn_type(&[i64t.into()], false),
        );
        if lcg_next.get_first_basic_block().is_none() {
            // x' = x * 6364136223846793005 + 1442695040888963407 (modulo 2^64)
            let bb = ctx.append_basic_block(lcg_next, "entry");
            let b = ctx.create_builder();
            b.position_at_end(bb);
            let seed = lcg_next.get_nth_param(0).expect("seed").into_int_value();
            let a = i64t.const_int(6364136223846793005, false);
            let c = i64t.const_int(1442695040888963407, false);
            let m = b.build_int_mul(seed, a, "lcg_mul").expect("lcg_mul");
            let r = b.build_int_add(m, c, "lcg_add").expect("lcg_add");
            b.build_return(Some(&r)).expect("lcg_ret");
        }
        // panic("msg"): prints and aborts (noreturn)
        let panic_fn = get_or_add_fn(
            module,
            "tessel_panic",
            ctx.void_type().fn_type(&[p.into()], false),
        );
        Externs {
            malloc,
            free,
            printf,
            puts,
            clock_gettime,
            sysconf,
            pthread_create,
            pthread_join,
            lcg_next,
            panic_fn,
        }
    }
}

/// i64 constant conversion.
pub fn const_i64<'ctx>(ctx: &'ctx Context, v: i64) -> BasicValueEnum<'ctx> {
    ctx.i64_type().const_int(v as u64, false).into()
}

/// f32 constant conversion.
pub fn const_f32<'ctx>(ctx: &'ctx Context, v: f32) -> BasicValueEnum<'ctx> {
    ctx.f32_type().const_float(v as f64).into()
}

/// f64 constant conversion.
pub fn const_f64<'ctx>(ctx: &'ctx Context, v: f64) -> BasicValueEnum<'ctx> {
    ctx.f64_type().const_float(v as f64).into()
}

/// i32 constant conversion.
pub fn const_i32<'ctx>(ctx: &'ctx Context, v: i32) -> BasicValueEnum<'ctx> {
    ctx.i32_type().const_int(v as u64, false).into()
}

/// Size in bytes of an element.
pub fn elem_size(s: Scalar) -> i64 {
    match s {
        Scalar::F32 => 4,
        Scalar::F64 => 8,
        Scalar::I32 | Scalar::U32 => 4,
        Scalar::U8 => 1,
        Scalar::Bool => 1,
        Scalar::Nat | Scalar::Usize => 8,
    }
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
