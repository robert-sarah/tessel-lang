//! Extended stdlib runtime (Phase 5): signatures declared via inkwell
//! for the codegen calls, bodies emitted as text IR appended to the .ll
//! (see `HELPERS_IR`). All helpers are prefixed `tessel_` and only use
//! libc (LIBC available: binary linked with clang).
//!
//! Modules covered:
//! - std::collections::HashMap / BTreeMap (malloced open-addressing table,
//!   String keys, i32 values — BTreeMap = same table, sorted iteration
//!   NOT implemented: emulated, documented)
//! - std::collections::HashSet (same table, value = 1)
//! - std::collections::VecDeque (malloced i32 ring buffer) + Channel
//! - std::time::Instant (clock_gettime CLOCK_MONOTONIC)
//! - std::path (join / basename / dirname)
//! - std::env (getenv), std::process (getpid)
//! - std::log ([INFO]/[WARN]/[ERROR], info to stdout, warn/error to stderr)
//! - std::net::http::get (real socket gethostbyname/connect/send/recv,
//!   emulated response on failure), Mutex/AtomicI32/Barrier/RwLock (pthread /
//!   atomicrmw)

use inkwell::context::Context;
use inkwell::module::Module;
use inkwell::types::{BasicMetadataTypeEnum, BasicType, BasicTypeEnum};
use inkwell::values::FunctionValue;

use crate::llvm;

/// Names whose inkwell-printed declaration must be stripped from the .ll
/// (the canonical definitions/declarations are re-emitted in HELPERS_IR).
const STRIP: &[&str] = &[
    // internal helpers
    "tessel_i32_str", "tessel_f32_str", "tessel_hash", "tessel_map_find", "tessel_hashmap_new",
    "tessel_hashmap_insert", "tessel_hashmap_get", "tessel_hashmap_get_or",
    "tessel_hashmap_len", "tessel_hashset_new", "tessel_hashset_insert",
    "tessel_hashset_contains", "tessel_hashset_len", "tessel_btreemap_new",
    "tessel_btreemap_insert", "tessel_btreemap_get", "tessel_btreemap_get_or",
    "tessel_btreemap_len", "tessel_btreemap_keys", "tessel_btreemap_keys_str",
    "tessel_async_init", "tessel_async_spawn", "tessel_async_await",
    "tessel_async_yield", "tessel_async_spawn_await", "tessel_sched_run",
    "tessel_task_body", "tessel_async_set_ret",
    // stdlib v1.2
    "tessel_fs_read", "tessel_fs_write", "tessel_fs_exists", "tessel_fs_size",
    "tessel_str_len", "tessel_str_case", "tessel_str_upper", "tessel_str_lower",
    "tessel_str_concat", "tessel_str_contains", "tessel_str_starts",
    "tessel_str_ends", "tessel_str_replace", "tessel_str_split_get",
    "tessel_str_repeat", "tessel_str_reverse",
    "tessel_math_abs", "tessel_math_min", "tessel_math_max", "tessel_math_powi",
    "tessel_math_sqrt", "tessel_math_sin", "tessel_math_cos",
    "tessel_math_floor", "tessel_math_ceil",
    "tessel_time_unix_ms", "tessel_time_sleep_ms",
    "tessel_random_seed", "tessel_random_next", "tessel_random_range",
    "tessel_app_load", "tessel_cmdline_count", "tessel_app_args_count",
    "tessel_app_arg", "tessel_app_exit",
    "tessel_json_get",
    "tessel_canvas_new", "tessel_canvas_w", "tessel_canvas_h", "tessel_canvas_px",
    "tessel_canvas_set_pixel", "tessel_canvas_fill", "tessel_canvas_fill_rect",
    "tessel_canvas_line", "tessel_canvas_render_ansi", "tessel_canvas_render_html",
    "tessel_canvas_text", "tessel_canvas_circle", "tessel_canvas_fill_circle",
    "tessel_canvas_stroke_rect", "tessel_font_glyph", "tessel_isqrt",
    "tessel_vd_new", "tessel_vd_push_back",
    "tessel_vd_pop_front", "tessel_vd_len", "tessel_instant_now",
    "tessel_instant_elapsed_ms", "tessel_path_join", "tessel_path_basename",
    // stdlib tensors: Vec<f32> {ptr, len, cap}
    "tessel_tensor_zeros", "tessel_tensor_ones", "tessel_tensor_from_slice",
    "tessel_path_dirname", "tessel_env_var", "tessel_env_var_or",
    "tessel_process_id", "tessel_log_info", "tessel_log_warn",
    "tessel_log_error", "tessel_http_get", "tessel_http_get11", "tessel_mutex_new",    "tessel_mutex_lock", "tessel_mutex_unlock", "tessel_atomic_new",
    "tessel_atomic_add", "tessel_atomic_load", "tessel_barrier_new",
    "tessel_barrier_wait", "tessel_channel_new", "tessel_channel_send",
    "tessel_channel_recv", "tessel_rwlock_new", "tessel_rwlock_read",
    "tessel_rwlock_write", "tessel_rwlock_unlock",
    // libc externals re-emitted canonically
    "malloc", "free", "printf", "strlen", "memcmp", "memcpy", "snprintf",
    "strcmp", "exit",
    "getenv", "getpid", "fprintf", "gethostbyname", "socket", "connect",
    "send", "recv", "close", "setsockopt", "clock_gettime",
    "pthread_mutex_init", "pthread_mutex_lock", "pthread_mutex_unlock",
    "pthread_barrier_init", "pthread_barrier_wait", "pthread_rwlock_init",
    "pthread_rwlock_rdlock", "pthread_rwlock_wrlock", "pthread_rwlock_unlock",
];

/// Strips the printed `declare`s for the STRIP symbols then appends
/// the helpers' IR text (declarations + definitions).
pub fn assemble_helpers(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + HELPERS_IR.len());
    for line in text.lines() {
        if line.starts_with("declare ")
            && STRIP.iter().any(|n| {
                let pat = format!("@{}(", n);
                line.contains(&pat)
            })
        {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.push_str(HELPERS_IR);
    out
}

fn bt<'ctx>(ctx: &'ctx Context, c: u8) -> BasicTypeEnum<'ctx> {
    match c {
        0 => llvm::ptr(ctx).into(),
        1 => ctx.i32_type().into(),
        2 => ctx.i64_type().into(),
        _ => ctx.f64_type().into(),
    }
}

/// (param codes, return code) — 0=ptr, 1=i32, 2=i64, 3=void, 4=f64
fn sig_of(name: &str) -> Option<(&'static [u8], u8)> {
    Some(match name {
        "tessel_hashmap_new" | "tessel_hashset_new" | "tessel_btreemap_new"
        | "tessel_vd_new" | "tessel_instant_now" | "tessel_mutex_new"
        | "tessel_channel_new" | "tessel_rwlock_new" => (&[], 0),
        "tessel_atomic_new" => (&[1], 0),
        "tessel_barrier_new" => (&[1], 0),
        "tessel_process_id" => (&[], 1),
        "tessel_hashmap_insert" | "tessel_btreemap_insert" => (&[0, 0, 1, 1], 3),
        "tessel_vd_push_back" => (&[0, 1], 3),
        "tessel_hashmap_get" | "tessel_btreemap_get" | "tessel_hashset_insert"
        | "tessel_hashset_contains" => (&[0, 0, 1], 1),
        "tessel_hashmap_get_or" | "tessel_btreemap_get_or" => (&[0, 0, 1, 1], 1),
        "tessel_hashmap_len" | "tessel_hashset_len" | "tessel_btreemap_len"
        | "tessel_vd_pop_front" | "tessel_vd_len" | "tessel_instant_elapsed_ms"
        | "tessel_atomic_load" | "tessel_barrier_wait"
        | "tessel_channel_recv" => (&[0], 1),
        "tessel_btreemap_keys" => (&[0], 0),
        "tessel_btreemap_keys_str" => (&[0, 1], 0),
        "tessel_async_init" | "tessel_sched_run" | "tessel_async_yield"
        | "tessel_task_body" => (&[], 3),
        "tessel_async_spawn" => (&[0, 2], 1),
        "tessel_async_await" => (&[1], 1),
        "tessel_async_spawn_await" => (&[0, 2], 1),
        "tessel_async_set_ret" => (&[1], 3),
        // stdlib v1.2
        "tessel_fs_read" => (&[0], 0),
        "tessel_fs_write" => (&[0, 0], 1),
        "tessel_fs_exists" | "tessel_fs_size" => (&[0], 1),
        "tessel_str_len" => (&[0], 1),
        "tessel_str_case" => (&[0, 1], 0),
        "tessel_str_upper" | "tessel_str_lower" | "tessel_str_reverse" => (&[0], 0),
        "tessel_str_repeat" => (&[0, 1], 0),
        "tessel_str_concat" => (&[0, 0], 0),
        "tessel_str_contains" | "tessel_str_starts" | "tessel_str_ends" => (&[0, 0], 1),
        "tessel_str_replace" => (&[0, 0, 0], 0),
        "tessel_str_split_get" => (&[0, 1, 1], 0),
        "tessel_math_abs" => (&[1], 1),
        "tessel_math_min" | "tessel_math_max" | "tessel_math_powi" => (&[1, 1], 1),
        "tessel_math_sqrt" | "tessel_math_sin" | "tessel_math_cos"
        | "tessel_math_floor" | "tessel_math_ceil" => (&[3], 4),
        "tessel_time_unix_ms" => (&[], 2),
        "tessel_time_sleep_ms" => (&[1], 3),
        // tensors: Vec<f32> returned as a heap struct {ptr, len, cap}
        "tessel_tensor_zeros" => (&[1], 0),
        "tessel_tensor_ones" => (&[1], 0),
        "tessel_tensor_from_slice" => (&[0, 1], 0),
        "tessel_random_seed" => (&[2], 3),
        "tessel_random_next" => (&[], 1),
        "tessel_random_range" => (&[1, 1], 1),
        "tessel_app_args_count" => (&[], 1),
        "tessel_app_arg" => (&[1], 0),
        "tessel_app_exit" => (&[1], 3),
        "tessel_app_load" => (&[], 3),
        "tessel_cmdline_count" => (&[0], 1),
        "tessel_json_get" => (&[0, 0], 0),
        "tessel_canvas_new" => (&[1, 1], 0),
        "tessel_canvas_w" | "tessel_canvas_h" => (&[0], 1),
        "tessel_canvas_px" => (&[0, 1, 1], 0),
        "tessel_canvas_set_pixel" => (&[0, 1, 1, 1], 3),
        "tessel_canvas_fill" => (&[0, 1], 3),
        "tessel_canvas_fill_rect" | "tessel_canvas_line" => (&[0, 1, 1, 1, 1, 1], 3),
        "tessel_canvas_render_ansi" => (&[0], 3),
        "tessel_canvas_render_html" => (&[0, 0], 3),
        "tessel_canvas_text" => (&[0, 1, 1, 0, 1], 3),
        "tessel_canvas_circle" | "tessel_canvas_fill_circle" => (&[0, 1, 1, 1, 1], 3),
        "tessel_canvas_stroke_rect" => (&[0, 1, 1, 1, 1, 1], 3),
        "tessel_font_glyph" => (&[1], 0),
        "tessel_isqrt" => (&[1], 1),
        "tessel_atomic_add" => (&[0, 1], 1),
        "tessel_hashset_contains2" => (&[0, 0, 1], 1),
        "tessel_path_join" => (&[0, 0, 1, 0, 1], 3),
        "tessel_path_basename" | "tessel_path_dirname" | "tessel_env_var" => (&[0, 0, 1], 3),
        "tessel_log_info" | "tessel_log_warn" | "tessel_log_error" => (&[0, 1], 3),
        "tessel_env_var_or" => (&[0, 0, 1, 0, 1], 3),
        "tessel_http_get" => (&[0, 0, 1], 3),
        "tessel_http_get11" => (&[0, 0, 1], 3),
        "tessel_mutex_lock" | "tessel_mutex_unlock" | "tessel_rwlock_read"
        | "tessel_rwlock_write" | "tessel_rwlock_unlock" => (&[0], 3),
        "tessel_channel_send" => (&[0, 1], 1),
        "tessel_atomic_new" => (&[1], 0),
        "tessel_f32_str" => (&[0, 4], 3),
        "tessel_i32_str" => (&[0, 1], 3),
        _ => return None,
    })
}

/// Declares (once) the `name` helper in the module and returns its fn.
pub fn get_or_declare<'ctx>(
    module: &Module<'ctx>,
    ctx: &'ctx Context,
    name: &str,
) -> FunctionValue<'ctx> {
    if let Some(f) = module.get_function(name) {
        return f;
    }
    let (ps, ret) = sig_of(name).unwrap_or_else(|| panic!("unknown stdlib helper: {}", name));
    let pty: Vec<BasicMetadataTypeEnum<'ctx>> = ps.iter().map(|c| bt(ctx, *c).into()).collect();
    let fnty = if ret == 3 {
        ctx.void_type().fn_type(&pty, false)
    } else {
        bt(ctx, ret).fn_type(&pty, false)
    };
    module.add_function(name, fnty, None)
}

pub const HELPERS_IR: &str = r#"
; ===== Tessel stdlib runtime (appended by tesselc-backend) ==================
declare ptr @malloc(i64)
declare void @free(ptr)
declare i32 @printf(ptr, ...)
declare i64 @strlen(ptr)
declare i32 @memcmp(ptr, ptr, i64)
declare i32 @strcmp(ptr, ptr)
declare ptr @memcpy(ptr, ptr, i64)
declare i32 @snprintf(ptr, i64, ptr, ...)
declare ptr @getenv(ptr)
declare i32 @getpid()
declare i32 @fprintf(ptr, ptr, ...)
declare ptr @gethostbyname(ptr)
declare i32 @socket(i32, i32, i32)
declare i32 @connect(i32, ptr, i32)
declare i64 @send(i32, ptr, i64, i32)
declare i64 @recv(i32, ptr, i64, i32)
declare i32 @close(i32)
declare i32 @setsockopt(i32, i32, i32, ptr, i32)
declare i32 @clock_gettime(i32, ptr)
declare i32 @pthread_mutex_init(ptr, ptr)
declare i32 @pthread_mutex_lock(ptr)
declare i32 @pthread_mutex_unlock(ptr)
declare i32 @pthread_barrier_init(ptr, ptr, i32)
declare i32 @pthread_barrier_wait(ptr)
declare i32 @pthread_rwlock_init(ptr, ptr)
declare i32 @pthread_rwlock_rdlock(ptr)
declare i32 @pthread_rwlock_wrlock(ptr)
declare i32 @pthread_rwlock_unlock(ptr)
@stderr = external global ptr

; ---- i32 -> String -----------------------------------------------------------
@.t.fmt.d = private unnamed_addr constant [3 x i8] c"%d\00"
define void @tessel_i32_str(ptr %sret, i32 %v) {
entry:
  %buf = call ptr @malloc(i64 16)
  %n = call i32 (ptr, i64, ptr, ...) @snprintf(ptr %buf, i64 16, ptr @.t.fmt.d, i32 %v)
  %len = call i64 @strlen(ptr %buf)
  %l32 = trunc i64 %len to i32
  store ptr %buf, ptr %sret
  %s8 = getelementptr inbounds i8, ptr %sret, i64 8
  store i32 %l32, ptr %s8
  ret void
}

; ---- f32 -> String: "%.2f" then trim of zeros (>= 1 decimal) -------------
@.t.fmt.f2 = private unnamed_addr constant [5 x i8] c"%.2f\00"
define void @tessel_f32_str(ptr %sret, double %v) {
entry:
  %buf = call ptr @malloc(i64 64)
  %n = call i32 (ptr, i64, ptr, ...) @snprintf(ptr %buf, i64 64, ptr @.t.fmt.f2, double %v)
  %len = call i64 @strlen(ptr %buf)
  br label %find
find:
  %i = phi i64 [ 0, %entry ], [ %i2, %notdot ]
  %atend = icmp uge i64 %i, %len
  br i1 %atend, label %end, label %chk
chk:
  %p = getelementptr inbounds i8, ptr %buf, i64 %i
  %c = load i8, ptr %p
  %isd = icmp eq i8 %c, 46
  br i1 %isd, label %dot, label %notdot
notdot:
  %i2 = add i64 %i, 1
  br label %find
dot:
  %i1 = add i64 %i, 1
  %len0 = sub i64 %len, 1
  br label %trim
trim:
  %p1 = phi i64 [ %len0, %dot ], [ %p2, %dec ]
  %cond = icmp ugt i64 %p1, %i1
  br i1 %cond, label %chk0, label %done
chk0:
  %dp = getelementptr inbounds i8, ptr %buf, i64 %p1
  %dc = load i8, ptr %dp
  %is0 = icmp eq i8 %dc, 48
  br i1 %is0, label %dec, label %done
dec:
  %p2 = sub i64 %p1, 1
  br label %trim
done:
  %newlen = add i64 %p1, 1
  %nl32 = trunc i64 %newlen to i32
  store ptr %buf, ptr %sret
  %s8 = getelementptr inbounds i8, ptr %sret, i64 8
  store i32 %nl32, ptr %s8
  ret void
end:
  %l32 = trunc i64 %len to i32
  store ptr %buf, ptr %sret
  %s8e = getelementptr inbounds i8, ptr %sret, i64 8
  store i32 %l32, ptr %s8e
  ret void
}

; ---- FNV-1a -----------------------------------------------------------------
define private i64 @tessel_hash(ptr %k, i32 %len) {
entry:
  %len64 = sext i32 %len to i64
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i.next, %body ]
  %h = phi i64 [ 14695981039346656037, %entry ], [ %h.next, %body ]
  %cont = icmp slt i64 %i, %len64
  br i1 %cont, label %body, label %done
body:
  %p = getelementptr inbounds i8, ptr %k, i64 %i
  %c = load i8, ptr %p
  %cx = zext i8 %c to i64
  %hx = xor i64 %h, %cx
  %h.next = mul i64 %hx, 1099511628211
  %i.next = add i64 %i, 1
  br label %loop
done:
  ret i64 %h
}

; ---- open-addressing table: 24-byte entries {ptr, i32 klen, i32 val} --
define private ptr @tessel_map_find(ptr %entries, i64 %cap, ptr %kp, i32 %kl) {
entry:
  %h = call i64 @tessel_hash(ptr %kp, i32 %kl)
  %idx0 = urem i64 %h, %cap
  br label %loop
loop:
  %idx = phi i64 [ %idx0, %entry ], [ %idx.next, %probe ]
  %off = mul i64 %idx, 24
  %ep = getelementptr inbounds i8, ptr %entries, i64 %off
  %kp2 = load ptr, ptr %ep
  %isnull = icmp eq ptr %kp2, null
  br i1 %isnull, label %ret, label %check
check:
  %lenp = getelementptr inbounds i8, ptr %ep, i64 8
  %kl2 = load i32, ptr %lenp
  %lenok = icmp eq i32 %kl2, %kl
  br i1 %lenok, label %cmp, label %probe
cmp:
  %kl64 = sext i32 %kl to i64
  %r = call i32 @memcmp(ptr %kp2, ptr %kp, i64 %kl64)
  %eq = icmp eq i32 %r, 0
  br i1 %eq, label %ret, label %probe
probe:
  %idx1 = add i64 %idx, 1
  %idx.next = urem i64 %idx1, %cap
  br label %loop
ret:
  ret ptr %ep
}

define ptr @tessel_hashmap_new() {
entry:
  %h = call ptr @malloc(i64 24)
  %e = call ptr @malloc(i64 192)
  call void @llvm.memset.p0.i64(ptr %e, i8 0, i64 192, i1 false)
  store i64 8, ptr %h
  %h8 = getelementptr inbounds i8, ptr %h, i64 8
  store i64 0, ptr %h8
  %h16 = getelementptr inbounds i8, ptr %h, i64 16
  store ptr %e, ptr %h16
  ret ptr %h
}

define void @tessel_hashmap_insert(ptr %h, ptr %kp, i32 %kl, i32 %val) {
entry:
  %cap = load i64, ptr %h
  %h8 = getelementptr inbounds i8, ptr %h, i64 8
  %size = load i64, ptr %h8
  %h16 = getelementptr inbounds i8, ptr %h, i64 16
  %entries = load ptr, ptr %h16
  %e = call ptr @tessel_map_find(ptr %entries, i64 %cap, ptr %kp, i32 %kl)
  %ep0 = load ptr, ptr %e
  %isnull = icmp eq ptr %ep0, null
  br i1 %isnull, label %new, label %write
new:
  store ptr %kp, ptr %e
  %e8 = getelementptr inbounds i8, ptr %e, i64 8
  store i32 %kl, ptr %e8
  %size1 = add i64 %size, 1
  store i64 %size1, ptr %h8
  br label %write
write:
  %e16 = getelementptr inbounds i8, ptr %e, i64 16
  store i32 %val, ptr %e16
  %size2 = load i64, ptr %h8
  %sz2 = mul i64 %size2, 2
  %need = icmp uge i64 %sz2, %cap
  br i1 %need, label %grow, label %done
grow:
  %cap2 = mul i64 %cap, 2
  %bytes = mul i64 %cap2, 24
  %e2 = call ptr @malloc(i64 %bytes)
  call void @llvm.memset.p0.i64(ptr %e2, i8 0, i64 %bytes, i1 false)
  br label %rehash
rehash:
  %i = phi i64 [ 0, %grow ], [ %i2, %skip ]
  %eo = getelementptr inbounds i8, ptr %entries, i64 %i
  %k2 = load ptr, ptr %eo
  %knull = icmp eq ptr %k2, null
  br i1 %knull, label %skip, label %ins
ins:
  %l2 = getelementptr inbounds i8, ptr %eo, i64 8
  %len2 = load i32, ptr %l2
  %v2 = getelementptr inbounds i8, ptr %eo, i64 16
  %val2 = load i32, ptr %v2
  %e3 = call ptr @tessel_map_find(ptr %e2, i64 %cap2, ptr %k2, i32 %len2)
  store ptr %k2, ptr %e3
  %e3b = getelementptr inbounds i8, ptr %e3, i64 8
  store i32 %len2, ptr %e3b
  %e3c = getelementptr inbounds i8, ptr %e3, i64 16
  store i32 %val2, ptr %e3c
  br label %skip
skip:
  %i2 = add i64 %i, 24
  %bytecap = mul i64 %cap, 24
  %cont = icmp ult i64 %i2, %bytecap
  br i1 %cont, label %rehash, label %endgrow
endgrow:
  call void @free(ptr %entries)
  store i64 %cap2, ptr %h
  store ptr %e2, ptr %h16
  br label %done
done:
  ret void
}

define i32 @tessel_hashmap_get(ptr %h, ptr %kp, i32 %kl) {
entry:
  %cap = load i64, ptr %h
  %h16 = getelementptr inbounds i8, ptr %h, i64 16
  %entries = load ptr, ptr %h16
  %e = call ptr @tessel_map_find(ptr %entries, i64 %cap, ptr %kp, i32 %kl)
  %k2 = load ptr, ptr %e
  %isnull = icmp eq ptr %k2, null
  br i1 %isnull, label %miss, label %hit
hit:
  %v = getelementptr inbounds i8, ptr %e, i64 16
  %val = load i32, ptr %v
  ret i32 %val
miss:
  ret i32 -2147483648
}

define i32 @tessel_hashmap_get_or(ptr %h, ptr %kp, i32 %kl, i32 %def) {
entry:
  %v = call i32 @tessel_hashmap_get(ptr %h, ptr %kp, i32 %kl)
  %miss = icmp eq i32 %v, -2147483648
  %r = select i1 %miss, i32 %def, i32 %v
  ret i32 %r
}

define i32 @tessel_hashmap_len(ptr %h) {
entry:
  %h8 = getelementptr inbounds i8, ptr %h, i64 8
  %size = load i64, ptr %h8
  %r = trunc i64 %size to i32
  ret i32 %r
}

define ptr @tessel_hashset_new() {
entry:
  %r = call ptr @tessel_hashmap_new()
  ret ptr %r
}

define i32 @tessel_hashset_insert(ptr %h, ptr %kp, i32 %kl) {
entry:
  %cap = load i64, ptr %h
  %h16 = getelementptr inbounds i8, ptr %h, i64 16
  %entries = load ptr, ptr %h16
  %e = call ptr @tessel_map_find(ptr %entries, i64 %cap, ptr %kp, i32 %kl)
  %k2 = load ptr, ptr %e
  %isnull = icmp eq ptr %k2, null
  br i1 %isnull, label %do, label %old
do:
  call void @tessel_hashmap_insert(ptr %h, ptr %kp, i32 %kl, i32 1)
  ret i32 1
old:
  ret i32 0
}

define i32 @tessel_hashset_contains(ptr %h, ptr %kp, i32 %kl) {
entry:
  %v = call i32 @tessel_hashmap_get(ptr %h, ptr %kp, i32 %kl)
  %miss = icmp eq i32 %v, -2147483648
  %r = select i1 %miss, i32 0, i32 1
  ret i32 %r
}

define i32 @tessel_hashset_len(ptr %h) {
entry:
  %r = call i32 @tessel_hashmap_len(ptr %h)
  ret i32 %r
}

; BTreeMap: same hash table (amortized O(1) ops) + real SORTED
; iteration via tessel_btreemap_keys (strcmp sort of the keys)
define ptr @tessel_btreemap_new() {
entry:
  %r = call ptr @tessel_hashmap_new()
  ret ptr %r
}
define void @tessel_btreemap_insert(ptr %h, ptr %kp, i32 %kl, i32 %val) {
entry:
  call void @tessel_hashmap_insert(ptr %h, ptr %kp, i32 %kl, i32 %val)
  ret void
}
define i32 @tessel_btreemap_get(ptr %h, ptr %kp, i32 %kl) {
entry:
  %r = call i32 @tessel_hashmap_get(ptr %h, ptr %kp, i32 %kl)
  ret i32 %r
}
define i32 @tessel_btreemap_get_or(ptr %h, ptr %kp, i32 %kl, i32 %def) {
entry:
  %r = call i32 @tessel_hashmap_get_or(ptr %h, ptr %kp, i32 %kl, i32 %def)
  ret i32 %r
}
define i32 @tessel_btreemap_len(ptr %h) {
entry:
  %r = call i32 @tessel_hashmap_len(ptr %h)
  ret i32 %r
}

; real SORTED iteration: malloc array of n ptrs to the keys, strcmp
; insertion sort (O(n²) on the sort, correct); n = len(h).
define ptr @tessel_btreemap_keys(ptr %h) {
entry:
  %cap = load i64, ptr %h
  %h8 = getelementptr inbounds i8, ptr %h, i64 8
  %size = load i64, ptr %h8
  %n = add i64 %size, 0
  %h16 = getelementptr inbounds i8, ptr %h, i64 16
  %entries = load ptr, ptr %h16
  %ab = mul i64 %size, 8
  %arr = call ptr @malloc(i64 %ab)
  br label %collect
collect:
  %ci = phi i64 [ 0, %entry ], [ %ci2, %cskip ]
  %cn = phi i64 [ 0, %entry ], [ %cn2, %cskip ]
  %ccont = icmp ult i64 %ci, %cap
  br i1 %ccont, label %cchk, label %colend
cchk:
  %cslot = getelementptr inbounds i8, ptr %entries, i64 %ci
  %slot24 = mul i64 %ci, 24
  %cslot2 = getelementptr inbounds i8, ptr %entries, i64 %slot24
  %ck = load ptr, ptr %cslot2
  %cnull = icmp eq ptr %ck, null
  br i1 %cnull, label %cskip, label %cadd
cadd:
  %cdst = getelementptr inbounds i8, ptr %arr, i64 %cn
  %cdst8 = mul i64 %cn, 8
  %cdst2 = getelementptr inbounds i8, ptr %arr, i64 %cdst8
  store ptr %ck, ptr %cdst2
  %cn1 = add i64 %cn, 1
  br label %cskip
cskip:
  %cn2 = phi i64 [ %cn, %cchk ], [ %cn1, %cadd ]
  %ci2 = add i64 %ci, 1
  br label %collect
colend:
  %ncnt = phi i64 [ %cn, %collect ]
  ; merge sort O(n log n) (strcmp), in-place via a temp buffer
  %ms = call ptr @tessel_ptr_msort(ptr %arr, i64 %ncnt)
  ret ptr %arr
}

; merge of one pass: arr[lo..mid) + arr[mid..hi) -> tmp then copy back
define void @tessel_msort_merge(ptr %arr, ptr %tmp, i64 %lo, i64 %mid, i64 %hi) {
entry:
  br label %mloop
mloop:
  %i = phi i64 [ %lo, %entry ], [ %i2, %take_i ], [ %i, %take_j ]
  %j = phi i64 [ %mid, %entry ], [ %j, %take_i ], [ %j2, %take_j ]
  %k = phi i64 [ %lo, %entry ], [ %k2, %take_i ], [ %k3, %take_j ]
  %iok = icmp ult i64 %i, %mid
  %jok = icmp ult i64 %j, %hi
  %both = and i1 %iok, %jok
  br i1 %both, label %cmp, label %drain
cmp:
  %pim = mul i64 %i, 8
  %pi = getelementptr inbounds i8, ptr %arr, i64 %pim
  %ai = load ptr, ptr %pi
  %pjm = mul i64 %j, 8
  %pj = getelementptr inbounds i8, ptr %arr, i64 %pjm
  %bj = load ptr, ptr %pj
  %c = call i32 @strcmp(ptr %ai, ptr %bj)
  %le = icmp sle i32 %c, 0
  br i1 %le, label %take_i, label %take_j
take_i:
  %tkm = mul i64 %k, 8
  %tk = getelementptr inbounds i8, ptr %tmp, i64 %tkm
  store ptr %ai, ptr %tk
  %k2 = add i64 %k, 1
  %i2 = add i64 %i, 1
  br label %mloop
take_j:
  %tjm = mul i64 %k, 8
  %tj = getelementptr inbounds i8, ptr %tmp, i64 %tjm
  store ptr %bj, ptr %tj
  %k3 = add i64 %k, 1
  %j2 = add i64 %j, 1
  br label %mloop
drain:
  ; remainder of the left half
  br label %d1
d1:
  %di = phi i64 [ %i, %drain ], [ %di2, %d1b ]
  %dk = phi i64 [ %k, %drain ], [ %dk2, %d1b ]
  %d1ok = icmp ult i64 %di, %mid
  br i1 %d1ok, label %d1b, label %d2
d1b:
  %d1m = mul i64 %di, 8
  %d1s = getelementptr inbounds i8, ptr %arr, i64 %d1m
  %d1v = load ptr, ptr %d1s
  %d1t = mul i64 %dk, 8
  %d1d = getelementptr inbounds i8, ptr %tmp, i64 %d1t
  store ptr %d1v, ptr %d1d
  %di2 = add i64 %di, 1
  %dk2 = add i64 %dk, 1
  br label %d1
d2:
  ; remainder of the right half (%dk final de d1)
  %dj = phi i64 [ %j, %d1 ], [ %dj2, %d2b ]
  %dkj = phi i64 [ %dk, %d1 ], [ %dkj2, %d2b ]
  %d2ok = icmp ult i64 %dj, %hi
  br i1 %d2ok, label %d2b, label %copyback
d2b:
  %d2m = mul i64 %dj, 8
  %d2s = getelementptr inbounds i8, ptr %arr, i64 %d2m
  %d2v = load ptr, ptr %d2s
  %d2t = mul i64 %dkj, 8
  %d2d = getelementptr inbounds i8, ptr %tmp, i64 %d2t
  store ptr %d2v, ptr %d2d
  %dj2 = add i64 %dj, 1
  %dkj2 = add i64 %dkj, 1
  br label %d2
copyback:
  br label %cloop
cloop:
  %cx = phi i64 [ %lo, %copyback ], [ %cx2, %cn ]
  %cok = icmp ult i64 %cx, %hi
  br i1 %cok, label %cb, label %mexit
cb:
  %csm = mul i64 %cx, 8
  %csr = getelementptr inbounds i8, ptr %arr, i64 %csm
  %cvm = mul i64 %cx, 8
  %csv = getelementptr inbounds i8, ptr %tmp, i64 %cvm
  %cv = load ptr, ptr %csv
  store ptr %cv, ptr %csr
  %cx2 = add i64 %cx, 1
  br label %cn
cn:
  br label %cloop
mexit:
  ret void
}

; bottom-up merge sort over an array of pointers (C strings)
define ptr @tessel_ptr_msort(ptr %arr, i64 %n) {
entry:
  %nb = mul i64 %n, 8
  %tmp = call ptr @malloc(i64 %nb)
  br label %wloop
wloop:
  %w = phi i64 [ 1, %entry ], [ %w2, %wnext ]
  %wok = icmp ult i64 %w, %n
  br i1 %wok, label %iloop, label %fin
iloop:
  %i = phi i64 [ 0, %wloop ], [ %istep2, %inext ]
  %iok = icmp ult i64 %i, %n
  br i1 %iok, label %docall, label %wnext
docall:
  %iw = add i64 %i, %w
  %midgt = icmp sgt i64 %iw, %n
  %mid = select i1 %midgt, i64 %n, i64 %iw
  %i2w = add i64 %iw, %w
  %higt = icmp sgt i64 %i2w, %n
  %hi = select i1 %higt, i64 %n, i64 %i2w
  call void @tessel_msort_merge(ptr %arr, ptr %tmp, i64 %i, i64 %mid, i64 %hi)
  %istep1 = add i64 %i, %w
  %istep2 = add i64 %istep1, %w
  br label %inext
inext:
  br label %iloop
wnext:
  %w2 = mul i64 %w, 2
  br label %wloop
fin:
  ret ptr %arr
}

; i-th sorted key (bounds check); out of bounds -> empty string
@.t.empty = private unnamed_addr constant [1 x i8] c"\00"
define ptr @tessel_btreemap_keys_str(ptr %h, i32 %idx) {
entry:
  %h8 = getelementptr inbounds i8, ptr %h, i64 8
  %size = load i64, ptr %h8
  %n = add i64 %size, 0
  %i64 = sext i32 %idx to i64
  %ok = icmp ult i64 %i64, %n
  br i1 %ok, label %in, label %empty
in:
  %h16 = getelementptr inbounds i8, ptr %h, i64 16
  %entries = load ptr, ptr %h16
  %keys = call ptr @tessel_btreemap_keys(ptr %h)
  %off = mul i64 %i64, 8
  %slot = getelementptr inbounds i8, ptr %keys, i64 %off
  %k = load ptr, ptr %slot
  ret ptr %k
empty:
  ret ptr @.t.empty
}

; ---- VecDeque<i32>: header {buf, cap, head, len} (i64) ---------------------
define ptr @tessel_vd_new() {
entry:
  %h = call ptr @malloc(i64 32)
  %buf = call ptr @malloc(i64 32)
  store ptr %buf, ptr %h
  %p8 = getelementptr inbounds i8, ptr %h, i64 8
  store i64 8, ptr %p8
  %p16 = getelementptr inbounds i8, ptr %h, i64 16
  store i64 0, ptr %p16
  %p24 = getelementptr inbounds i8, ptr %h, i64 24
  store i64 0, ptr %p24
  ret ptr %h
}

define void @tessel_vd_push_back(ptr %h, i32 %v) {
entry:
  %buf = load ptr, ptr %h
  %p8 = getelementptr inbounds i8, ptr %h, i64 8
  %cap = load i64, ptr %p8
  %p16 = getelementptr inbounds i8, ptr %h, i64 16
  %head = load i64, ptr %p16
  %p24 = getelementptr inbounds i8, ptr %h, i64 24
  %len = load i64, ptr %p24
  %full = icmp eq i64 %len, %cap
  br i1 %full, label %grow, label %put
grow:
  %cap2 = mul i64 %cap, 2
  %bytes = mul i64 %cap2, 4
  %buf2 = call ptr @malloc(i64 %bytes)
  br label %copy
copy:
  %i = phi i64 [ 0, %grow ], [ %i2, %cp ]
  %cont = icmp ult i64 %i, %len
  br i1 %cont, label %cp, label %copied
cp:
  %raw = add i64 %head, %i
  %srci = urem i64 %raw, %cap
  %soff = mul i64 %srci, 4
  %src = getelementptr inbounds i8, ptr %buf, i64 %soff
  %el = load i32, ptr %src
  %doff = mul i64 %i, 4
  %dst = getelementptr inbounds i8, ptr %buf2, i64 %doff
  store i32 %el, ptr %dst
  %i2 = add i64 %i, 1
  br label %copy
copied:
  call void @free(ptr %buf)
  store ptr %buf2, ptr %h
  store i64 %cap2, ptr %p8
  store i64 0, ptr %p16
  br label %put
put:
  %buf.p = phi ptr [ %buf, %entry ], [ %buf2, %copied ]
  %head.p = phi i64 [ %head, %entry ], [ 0, %copied ]
  %cap.p = phi i64 [ %cap, %entry ], [ %cap2, %copied ]
  %len.p = phi i64 [ %len, %entry ], [ %len, %copied ]
  %p8b = getelementptr inbounds i8, ptr %h, i64 8
  %p16b = getelementptr inbounds i8, ptr %h, i64 16
  %slot = add i64 %head.p, %len.p
  %slot2 = urem i64 %slot, %cap.p
  %off = mul i64 %slot2, 4
  %dst2 = getelementptr inbounds i8, ptr %buf.p, i64 %off
  store i32 %v, ptr %dst2
  %len2 = add i64 %len.p, 1
  %p24b = getelementptr inbounds i8, ptr %h, i64 24
  store i64 %len2, ptr %p24b
  ret void
}

define i32 @tessel_vd_pop_front(ptr %h) {
entry:
  %buf = load ptr, ptr %h
  %p8 = getelementptr inbounds i8, ptr %h, i64 8
  %cap = load i64, ptr %p8
  %p16 = getelementptr inbounds i8, ptr %h, i64 16
  %head = load i64, ptr %p16
  %p24 = getelementptr inbounds i8, ptr %h, i64 24
  %len = load i64, ptr %p24
  %vd_isempty = icmp eq i64 %len, 0
  br i1 %vd_isempty, label %vd_empty, label %pop
vd_empty:
  ret i32 -2147483648
pop:
  %off = mul i64 %head, 4
  %src = getelementptr inbounds i8, ptr %buf, i64 %off
  %v = load i32, ptr %src
  %head2 = add i64 %head, 1
  %head3 = urem i64 %head2, %cap
  store i64 %head3, ptr %p16
  %len2 = sub i64 %len, 1
  store i64 %len2, ptr %p24
  ret i32 %v
}

define i32 @tessel_vd_len(ptr %h) {
entry:
  %p24 = getelementptr inbounds i8, ptr %h, i64 24
  %len = load i64, ptr %p24
  %r = trunc i64 %len to i32
  ret i32 %r
}

; ---- std::time::Instant ------------------------------------------------------
define ptr @tessel_instant_now() {
entry:
  %h = call ptr @malloc(i64 8)
  %ts = alloca i8, i64 16
  %r = call i32 @clock_gettime(i32 1, ptr %ts)
  %sec = load i64, ptr %ts
  %nsp = getelementptr inbounds i8, ptr %ts, i64 8
  %ns = load i64, ptr %nsp
  %sec9 = mul i64 %sec, 1000000000
  %total = add i64 %sec9, %ns
  store i64 %total, ptr %h
  ret ptr %h
}

define i32 @tessel_instant_elapsed_ms(ptr %h) {
entry:
  %t0 = load i64, ptr %h
  %ts = alloca i8, i64 16
  %r = call i32 @clock_gettime(i32 1, ptr %ts)
  %sec = load i64, ptr %ts
  %nsp = getelementptr inbounds i8, ptr %ts, i64 8
  %ns = load i64, ptr %nsp
  %sec9 = mul i64 %sec, 1000000000
  %now = add i64 %sec9, %ns
  %d = sub i64 %now, %t0
  %ms = sdiv i64 %d, 1000000
  %ms32 = trunc i64 %ms to i32
  ret i32 %ms32
}

; ---- std::path ----------------------------------------------------------------
define void @tessel_path_join(ptr %sret, ptr %ap, i32 %al, ptr %bp, i32 %bl) {
entry:
  %al64 = sext i32 %al to i64
  %bl64 = sext i32 %bl to i64
  %has_a = icmp sgt i32 %al, 0
  %has_b = icmp sgt i32 %bl, 0
  %both = and i1 %has_a, %has_b
  br i1 %both, label %chk, label %nosep
chk:
  %aend = getelementptr inbounds i8, ptr %ap, i64 %al64
  %aendm = getelementptr inbounds i8, ptr %aend, i64 -1
  %c1 = load i8, ptr %aendm
  %sa = icmp eq i8 %c1, 47
  %c2 = load i8, ptr %bp
  %sb = icmp eq i8 %c2, 47
  %any = or i1 %sa, %sb
  br i1 %any, label %nosep, label %withsep
withsep:
  br label %alloc
nosep:
  br label %alloc
alloc:
  %sep = phi i64 [ 1, %withsep ], [ 0, %nosep ]
  %base = add i64 %al64, %bl64
  %total = add i64 %base, %sep
  %buf = call ptr @malloc(i64 %total)
  %c1r = call ptr @memcpy(ptr %buf, ptr %ap, i64 %al64)
  %hassep = icmp eq i64 %sep, 1
  br i1 %hassep, label %wrsep, label %cpb
wrsep:
  %mid = getelementptr inbounds i8, ptr %buf, i64 %al64
  store i8 47, ptr %mid
  br label %cpb
cpb:
  %dst = getelementptr inbounds i8, ptr %buf, i64 %al64
  %dst2 = getelementptr inbounds i8, ptr %dst, i64 %sep
  %c2r = call ptr @memcpy(ptr %dst2, ptr %bp, i64 %bl64)
  %tl = trunc i64 %total to i32
  store ptr %buf, ptr %sret
  %s8 = getelementptr inbounds i8, ptr %sret, i64 8
  store i32 %tl, ptr %s8
  ret void
}

define void @tessel_path_basename(ptr %sret, ptr %sp, i32 %sl) {
entry:
  %sl64 = sext i32 %sl to i64
  br label %scan
scan:
  %i = phi i64 [ 0, %entry ], [ %i2, %next ]
  %last = phi i64 [ -1, %entry ], [ %last2, %next ]
  %cont = icmp slt i64 %i, %sl64
  br i1 %cont, label %chk, label %after
chk:
  %p = getelementptr inbounds i8, ptr %sp, i64 %i
  %c = load i8, ptr %p
  %iss = icmp eq i8 %c, 47
  %last2 = select i1 %iss, i64 %i, i64 %last
  br label %next
next:
  %i2 = add i64 %i, 1
  br label %scan
after:
  %start = add i64 %last, 1
  %newlen = sub i64 %sl64, %start
  %buf = call ptr @malloc(i64 %newlen)
  %src = getelementptr inbounds i8, ptr %sp, i64 %start
  %r = call ptr @memcpy(ptr %buf, ptr %src, i64 %newlen)
  %nl = trunc i64 %newlen to i32
  store ptr %buf, ptr %sret
  %s8 = getelementptr inbounds i8, ptr %sret, i64 8
  store i32 %nl, ptr %s8
  ret void
}

define void @tessel_path_dirname(ptr %sret, ptr %sp, i32 %sl) {
entry:
  %sl64 = sext i32 %sl to i64
  br label %scan
scan:
  %i = phi i64 [ 0, %entry ], [ %i2, %next ]
  %last = phi i64 [ -1, %entry ], [ %last2, %next ]
  %cont = icmp slt i64 %i, %sl64
  br i1 %cont, label %chk, label %after
chk:
  %p = getelementptr inbounds i8, ptr %sp, i64 %i
  %c = load i8, ptr %p
  %iss = icmp eq i8 %c, 47
  %last2 = select i1 %iss, i64 %i, i64 %last
  br label %next
next:
  %i2 = add i64 %i, 1
  br label %scan
after:
  %none = icmp eq i64 %last, -1
  br i1 %none, label %dot, label %cut
dot:
  %b1 = call ptr @malloc(i64 1)
  %d = getelementptr inbounds i8, ptr %b1, i64 0
  store i8 46, ptr %d
  store ptr %b1, ptr %sret
  %s8a = getelementptr inbounds i8, ptr %sret, i64 8
  store i32 1, ptr %s8a
  ret void
cut:
  %buf = call ptr @malloc(i64 %last)
  %r = call ptr @memcpy(ptr %buf, ptr %sp, i64 %last)
  %nl = trunc i64 %last to i32
  store ptr %buf, ptr %sret
  %s8 = getelementptr inbounds i8, ptr %sret, i64 8
  store i32 %nl, ptr %s8
  ret void
}

; ---- std::env / std::process ---------------------------------------------------
define void @tessel_env_var(ptr %sret, ptr %np, i32 %nl) {
entry:
  %nl64 = sext i32 %nl to i64
  %nz = call ptr @malloc(i64 %nl64)
  %nzb = getelementptr inbounds i8, ptr %nz, i64 %nl64
  %nzb1 = getelementptr inbounds i8, ptr %nzb, i64 1
  %r = call ptr @memcpy(ptr %nz, ptr %np, i64 %nl64)
  store i8 0, ptr %nzb
  %v = call ptr @getenv(ptr %nz)
  %isnull = icmp eq ptr %v, null
  br i1 %isnull, label %empty, label %have
empty:
  %b = call ptr @malloc(i64 1)
  store ptr %b, ptr %sret
  %s8a = getelementptr inbounds i8, ptr %sret, i64 8
  store i32 0, ptr %s8a
  ret void
have:
  %l = call i64 @strlen(ptr %v)
  %b2 = call ptr @malloc(i64 %l)
  %r2 = call ptr @memcpy(ptr %b2, ptr %v, i64 %l)
  %l32 = trunc i64 %l to i32
  store ptr %b2, ptr %sret
  %s8 = getelementptr inbounds i8, ptr %sret, i64 8
  store i32 %l32, ptr %s8
  ret void
}

define void @tessel_env_var_or(ptr %sret, ptr %np, i32 %nl, ptr %dp, i32 %dl) {
entry:
  call void @tessel_env_var(ptr %sret, ptr %np, i32 %nl)
  %s8 = getelementptr inbounds i8, ptr %sret, i64 8
  %l = load i32, ptr %s8
  %isempty = icmp eq i32 %l, 0
  br i1 %isempty, label %def, label %done
def:
  %dl64 = sext i32 %dl to i64
  %buf = call ptr @malloc(i64 %dl64)
  %r = call ptr @memcpy(ptr %buf, ptr %dp, i64 %dl64)
  store ptr %buf, ptr %sret
  store i32 %dl, ptr %s8
  ret void
done:
  ret void
}

define i32 @tessel_process_id() {
entry:
  %r = call i32 @getpid()
  ret i32 %r
}

; ---- std::log -------------------------------------------------------------------
@.t.fmt.info = private unnamed_addr constant [13 x i8] c"[INFO] %.*s\0A\00"
@.t.fmt.warn = private unnamed_addr constant [13 x i8] c"[WARN] %.*s\0A\00"
@.t.fmt.error = private unnamed_addr constant [14 x i8] c"[ERROR] %.*s\0A\00"
define void @tessel_log_info(ptr %m, i32 %l) {
entry:
  %r = call i32 (ptr, ...) @printf(ptr @.t.fmt.info, i32 %l, ptr %m)
  ret void
}
define void @tessel_log_warn(ptr %m, i32 %l) {
entry:
  %s = load ptr, ptr @stderr
  %r = call i32 (ptr, ...) @fprintf(ptr %s, ptr @.t.fmt.warn, i32 %l, ptr %m)
  ret void
}
define void @tessel_log_error(ptr %m, i32 %l) {
entry:
  %s = load ptr, ptr @stderr
  %r = call i32 (ptr, ...) @fprintf(ptr %s, ptr @.t.fmt.error, i32 %l, ptr %m)
  ret void
}

; ---- std::net::http::get ---------------------------------------------------------
; real socket (gethostbyname/connect/send/recv, 2s timeout); on
; failure (no network), documented emulated response.
@.t.emul = private unnamed_addr constant [36 x i8] c"HTTP/1.1 200 OK (emulated, offline)\00"
@.t.fmt.req = private unnamed_addr constant [30 x i8] c"GET %s HTTP/1.0\0D\0AHost: %s\0D\0A\0D\0A\00"
@.t.scheme = private unnamed_addr constant [8 x i8] c"http://\00"
define void @tessel_http_get(ptr %sret, ptr %up, i32 %ul) {
entry:
  %ul64 = sext i32 %ul to i64
  ; skip the "http://" scheme (7 bytes) if present
  %sm = call i32 @memcmp(ptr %up, ptr @.t.scheme, i64 7)
  %hass = icmp eq i32 %sm, 0
  %base = select i1 %hass, i64 7, i64 0
  br label %scan
scan:
  %i = phi i64 [ %base, %entry ], [ %i2, %adv ]
  %cont = icmp slt i64 %i, %ul64
  br i1 %cont, label %chk, label %hostdone
chk:
  %p = getelementptr inbounds i8, ptr %up, i64 %i
  %c = load i8, ptr %p
  %isslash = icmp eq i8 %c, 47
  %iscolon = icmp eq i8 %c, 58
  %stop = or i1 %isslash, %iscolon
  br i1 %stop, label %hostdone, label %adv
adv:
  %i2 = add i64 %i, 1
  br label %scan
hostdone:
  %hostlen = sub i64 %i, %base
  %hostlen1 = add i64 %hostlen, 1
  %hostz = call ptr @malloc(i64 %hostlen1)
  %hostz1 = getelementptr inbounds i8, ptr %hostz, i64 %hostlen
  %hp = getelementptr inbounds i8, ptr %up, i64 %base
  %r0 = call ptr @memcpy(ptr %hostz, ptr %hp, i64 %hostlen)
  store i8 0, ptr %hostz1
  ; path: from the first '/' after the host (or "/" at the end)
  ; port: if the host is followed by ':', decimal digits -> htons; else 80
  %colonp = getelementptr inbounds i8, ptr %up, i64 %i
  %colc = load i8, ptr %colonp
  %iscolon2 = icmp eq i8 %colc, 58
  br i1 %iscolon2, label %portscan, label %portdef
portdef:
  br label %portok
portscan:
  %pv = phi i32 [ 0, %hostdone ], [ %pv2, %dnext ]
  %k = phi i64 [ %i, %hostdone ], [ %k2, %dnext ]
  ; next character (after ':' or after the previous digit)
  %kp1 = add i64 %k, 1
  %dgt = getelementptr inbounds i8, ptr %up, i64 %kp1
  %dc = load i8, ptr %dgt
  %dlo = icmp uge i8 %dc, 48
  %dhi = icmp ule i8 %dc, 57
  %ddig = and i1 %dlo, %dhi
  br i1 %ddig, label %dacc, label %portend
dacc:
  %pvx = mul i32 %pv, 10
  %dci = zext i8 %dc to i32
  %pv2r = add i32 %pvx, %dci
  %pv2 = sub i32 %pv2r, 48
  br label %dnext
dnext:
  %k2 = add i64 %k, 1
  br label %portscan
portend:
  ; port done: %k points at '/' or end; big-endian conversion
  %pvf = phi i32 [ %pv, %portscan ]
  %pk = phi i64 [ %k, %portscan ]
  %plo = and i32 %pvf, 255
  %plo8 = shl i32 %plo, 8
  %phi8 = lshr i32 %pvf, 8
  %phi8m = and i32 %phi8, 255
  %pbe = or i32 %plo8, %phi8m
  %pbe16 = trunc i32 %pbe to i16
  br label %portok
portok:
  ; network port: 80 by default (20480 = htons(80)), else parsed value
  %portbe = phi i16 [ 20480, %portdef ], [ %pbe16, %portend ]
  ; path start: after ':'+digits if port, else %i
  %pi = phi i64 [ %i, %portdef ], [ %pk, %portend ]
  br label %pscan
pscan:
  %j = phi i64 [ %pi, %portok ], [ %j2, %padv ]
  %pcont = icmp slt i64 %j, %ul64
  br i1 %pcont, label %pchk, label %pdone
pchk:
  %pp = getelementptr inbounds i8, ptr %up, i64 %j
  %pc = load i8, ptr %pp
  %pisslash = icmp eq i8 %pc, 47
  br i1 %pisslash, label %pdone, label %padv
padv:
  %j2 = add i64 %j, 1
  br label %pscan
pdone:
  %haspath = icmp ult i64 %j, %ul64
  %pl64 = select i1 %haspath, i64 %ul64, i64 %j
  %plen = sub i64 %pl64, %j
  %plen.min = select i1 %haspath, i64 %plen, i64 1
  %plen.alloc = add i64 %plen.min, 1
  %pathz = call ptr @malloc(i64 %plen.alloc)
  %pathz1 = getelementptr inbounds i8, ptr %pathz, i64 %plen.min
  %haspath2 = icmp eq i1 %haspath, true
  br i1 %haspath, label %copypath, label %rootpath
copypath:
  %psrc = getelementptr inbounds i8, ptr %up, i64 %j
  %r1 = call ptr @memcpy(ptr %pathz, ptr %psrc, i64 %plen)
  br label %pathok
rootpath:
  %rp = getelementptr inbounds i8, ptr %pathz, i64 0
  store i8 47, ptr %rp
  br label %pathok
pathok:
  store i8 0, ptr %pathz1
  %hh = call ptr @gethostbyname(ptr %hostz)
  %hhnull = icmp eq ptr %hh, null
  br i1 %hhnull, label %fail, label %gotalias
gotalias:
  %addrs = getelementptr inbounds i8, ptr %hh, i64 24
  %alist = load ptr, ptr %addrs
  %anull = icmp eq ptr %alist, null
  br i1 %anull, label %fail, label %gotaddr
gotaddr:
  %addr = load ptr, ptr %alist
  %anull2 = icmp eq ptr %addr, null
  br i1 %anull2, label %fail, label %dosocket
dosocket:
  %fd = call i32 @socket(i32 2, i32 1, i32 0)
  %fdok = icmp sgt i32 %fd, -1
  br i1 %fdok, label %sockok, label %fail
sockok:
  %tv = alloca i8, i64 16
  call void @llvm.memset.p0.i64(ptr %tv, i8 0, i64 16, i1 false)
  %tv8 = getelementptr inbounds i8, ptr %tv, i64 8
  store i64 2, ptr %tv
  store i64 0, ptr %tv8
  %so1 = call i32 @setsockopt(i32 %fd, i32 1, i32 20, ptr %tv, i32 16)
  %so2 = call i32 @setsockopt(i32 %fd, i32 1, i32 21, ptr %tv, i32 16)
  %sa = alloca i8, i64 16
  call void @llvm.memset.p0.i64(ptr %sa, i8 0, i64 16, i1 false)
  %saf = getelementptr inbounds i8, ptr %sa, i64 0
  %sap = getelementptr inbounds i8, ptr %sa, i64 2
  %saad = getelementptr inbounds i8, ptr %sa, i64 4
  %fam16 = trunc i32 2 to i16
  store i16 %fam16, ptr %saf
  store i16 %portbe, ptr %sap
  %ad = load i32, ptr %addr
  store i32 %ad, ptr %saad
  %cr = call i32 @connect(i32 %fd, ptr %sa, i32 16)
  %crok = icmp eq i32 %cr, 0
  br i1 %crok, label %connected, label %failclose
connected:
  %req = call ptr @malloc(i64 4096)
  %rn = call i32 (ptr, i64, ptr, ...) @snprintf(ptr %req, i64 4096, ptr @.t.fmt.req, ptr %pathz, ptr %hostz)
  %rn64 = sext i32 %rn to i64
  %sr = call i64 @send(i32 %fd, ptr %req, i64 %rn64, i32 0)
  %buf = call ptr @malloc(i64 8192)
  br label %rxloop
rxloop:
  %total = phi i64 [ 0, %connected ], [ %total2, %rxgot ]
  %avail = sub i64 8192, %total
  %off = getelementptr inbounds i8, ptr %buf, i64 %total
  %rr = call i64 @recv(i32 %fd, ptr %off, i64 %avail, i32 0)
  %rpos = icmp sgt i64 %rr, 0
  br i1 %rpos, label %rxgot, label %rxdone
rxgot:
  %total2 = add i64 %total, %rr
  %full = icmp uge i64 %total2, 8192
  br i1 %full, label %rxdone, label %rxloop
rxdone:
  %cl = call i32 @close(i32 %fd)
  %tl = trunc i64 %total to i32
  store ptr %buf, ptr %sret
  %s8 = getelementptr inbounds i8, ptr %sret, i64 8
  store i32 %tl, ptr %s8
  ret void
failclose:
  %cl2 = call i32 @close(i32 %fd)
  br label %fail
fail:
  %b = call ptr @malloc(i64 36)
  %r9 = call ptr @memcpy(ptr %b, ptr @.t.emul, i64 35)
  store ptr %b, ptr %sret
  %s8b = getelementptr inbounds i8, ptr %sret, i64 8
  store i32 34, ptr %s8b
  ret void
}

; ---- std::net::http v1.3: HTTP/1.1 + keep-alive ---------------------------
; persistent socket reused between calls (same host); response
; framed by end of headers + Content-Length; TLS unsupported (see doc)
@.t.fmt.req11 = private unnamed_addr constant [54 x i8] c"GET %s HTTP/1.1\0D\0AHost: %s\0D\0AConnection: keep-alive\0D\0A\0D\0A\00"
@.t.http_fd = global i32 -1
@.t.http_host = global ptr null
@.s.crlf2 = private unnamed_addr constant [5 x i8] c"\0D\0A\0D\0A\00"
@.s.clen = private unnamed_addr constant [16 x i8] c"Content-Length:\00"
declare i64 @strtoul(ptr, ptr, i32)

define void @tessel_http_get11(ptr %sret, ptr %up, i32 %ul) {
entry:
  %ul64 = sext i32 %ul to i64
  %sm = call i32 @memcmp(ptr %up, ptr @.t.scheme, i64 7)
  %hass = icmp eq i32 %sm, 0
  %base = select i1 %hass, i64 7, i64 0
  br label %scan
scan:
  %i = phi i64 [ %base, %entry ], [ %i2, %adv ]
  %cont = icmp slt i64 %i, %ul64
  br i1 %cont, label %chk, label %hostdone
chk:
  %p = getelementptr inbounds i8, ptr %up, i64 %i
  %c = load i8, ptr %p
  %isslash = icmp eq i8 %c, 47
  %iscolon = icmp eq i8 %c, 58
  %stop = or i1 %isslash, %iscolon
  br i1 %stop, label %hostdone, label %adv
adv:
  %i2 = add i64 %i, 1
  br label %scan
hostdone:
  %hostlen = sub i64 %i, %base
  %hostlen1 = add i64 %hostlen, 1
  %hostz = call ptr @malloc(i64 %hostlen1)
  %hostz1 = getelementptr inbounds i8, ptr %hostz, i64 %hostlen
  %hp = getelementptr inbounds i8, ptr %up, i64 %base
  %r0 = call ptr @memcpy(ptr %hostz, ptr %hp, i64 %hostlen)
  store i8 0, ptr %hostz1
  %colonp = getelementptr inbounds i8, ptr %up, i64 %i
  %colc = load i8, ptr %colonp
  %iscolon2 = icmp eq i8 %colc, 58
  br i1 %iscolon2, label %portscan, label %portdef
portdef:
  br label %portok
portscan:
  %pv = phi i32 [ 0, %hostdone ], [ %pv2, %dnext ]
  %k = phi i64 [ %i, %hostdone ], [ %k2, %dnext ]
  %kp1 = add i64 %k, 1
  %dgt = getelementptr inbounds i8, ptr %up, i64 %kp1
  %dc = load i8, ptr %dgt
  %dlo = icmp uge i8 %dc, 48
  %dhi = icmp ule i8 %dc, 57
  %ddig = and i1 %dlo, %dhi
  br i1 %ddig, label %dacc, label %portend
dacc:
  %pvx = mul i32 %pv, 10
  %dci = zext i8 %dc to i32
  %pv2r = add i32 %pvx, %dci
  %pv2 = sub i32 %pv2r, 48
  br label %dnext
dnext:
  %k2 = add i64 %k, 1
  br label %portscan
portend:
  %pvf = phi i32 [ %pv, %portscan ]
  %pk = phi i64 [ %k, %portscan ]
  %plo = and i32 %pvf, 255
  %plo8 = shl i32 %plo, 8
  %phi8 = lshr i32 %pvf, 8
  %phi8m = and i32 %phi8, 255
  %pbe = or i32 %plo8, %phi8m
  %pbe16 = trunc i32 %pbe to i16
  br label %portok
portok:
  %portbe = phi i16 [ 20480, %portdef ], [ %pbe16, %portend ]
  %pi = phi i64 [ %i, %portdef ], [ %pk, %portend ]
  br label %pscan
pscan:
  %j = phi i64 [ %pi, %portok ], [ %j2, %padv ]
  %pcont = icmp slt i64 %j, %ul64
  br i1 %pcont, label %pchk, label %pdone
pchk:
  %pp = getelementptr inbounds i8, ptr %up, i64 %j
  %pc = load i8, ptr %pp
  %pisslash = icmp eq i8 %pc, 47
  br i1 %pisslash, label %pdone, label %padv
padv:
  %j2 = add i64 %j, 1
  br label %pscan
pdone:
  %haspath = icmp ult i64 %j, %ul64
  %pl64 = select i1 %haspath, i64 %ul64, i64 %j
  %plen = sub i64 %pl64, %j
  %plen.min = select i1 %haspath, i64 %plen, i64 1
  %plen.alloc = add i64 %plen.min, 1
  %pathz = call ptr @malloc(i64 %plen.alloc)
  %pathz1 = getelementptr inbounds i8, ptr %pathz, i64 %plen.min
  br i1 %haspath, label %copypath, label %rootpath
copypath:
  %psrc = getelementptr inbounds i8, ptr %up, i64 %j
  %r1 = call ptr @memcpy(ptr %pathz, ptr %psrc, i64 %plen)
  br label %pathok
rootpath:
  %rp = getelementptr inbounds i8, ptr %pathz, i64 0
  store i8 47, ptr %rp
  br label %pathok
pathok:
  store i8 0, ptr %pathz1
  ; reuse: fd open AND same host
  %cfd = load i32, ptr @.t.http_fd
  %fdopen = icmp sgt i32 %cfd, -1
  %ch = load ptr, ptr @.t.http_host
  %hasch = icmp ne ptr %ch, null
  %cand = and i1 %fdopen, %hasch
  br i1 %cand, label %hcmp, label %newsock
hcmp:
  %hm = call i32 @strcmp(ptr %ch, ptr %hostz)
  %hmz = icmp eq i32 %hm, 0
  br i1 %hmz, label %reuse, label %closeold
closeold:
  %cl0 = call i32 @close(i32 %cfd)
  store i32 -1, ptr @.t.http_fd
  br label %newsock
reuse:
  %fdr = phi i32 [ %cfd, %hcmp ]
  br label %sendreq
newsock:
  %hh = call ptr @gethostbyname(ptr %hostz)
  %hhnull = icmp eq ptr %hh, null
  br i1 %hhnull, label %fail, label %gotalias
gotalias:
  %addrs = getelementptr inbounds i8, ptr %hh, i64 24
  %alist = load ptr, ptr %addrs
  %anull = icmp eq ptr %alist, null
  br i1 %anull, label %fail, label %gotaddr
gotaddr:
  %addr = load ptr, ptr %alist
  %anull2 = icmp eq ptr %addr, null
  br i1 %anull2, label %fail, label %dosocket
dosocket:
  %fd = call i32 @socket(i32 2, i32 1, i32 0)
  %fdok = icmp sgt i32 %fd, -1
  br i1 %fdok, label %sockok, label %fail
sockok:
  %tv = alloca i8, i64 16
  call void @llvm.memset.p0.i64(ptr %tv, i8 0, i64 16, i1 false)
  %tv8 = getelementptr inbounds i8, ptr %tv, i64 8
  store i64 2, ptr %tv
  store i64 0, ptr %tv8
  %so1 = call i32 @setsockopt(i32 %fd, i32 1, i32 20, ptr %tv, i32 16)
  %so2 = call i32 @setsockopt(i32 %fd, i32 1, i32 21, ptr %tv, i32 16)
  %sa = alloca i8, i64 16
  call void @llvm.memset.p0.i64(ptr %sa, i8 0, i64 16, i1 false)
  %sap = getelementptr inbounds i8, ptr %sa, i64 2
  %saad = getelementptr inbounds i8, ptr %sa, i64 4
  %fam16 = trunc i32 2 to i16
  store i16 %fam16, ptr %sa
  store i16 %portbe, ptr %sap
  %ad = load i32, ptr %addr
  store i32 %ad, ptr %saad
  %cr = call i32 @connect(i32 %fd, ptr %sa, i32 16)
  %crok = icmp eq i32 %cr, 0
  br i1 %crok, label %connected, label %failclose
connected:
  store i32 %fd, ptr @.t.http_fd
  store ptr %hostz, ptr @.t.http_host
  br label %sendreq
sendreq:
  %fdv = phi i32 [ %fdr, %reuse ], [ %fd, %connected ]
  %req = call ptr @malloc(i64 4096)
  %rn = call i32 (ptr, i64, ptr, ...) @snprintf(ptr %req, i64 4096, ptr @.t.fmt.req11, ptr %pathz, ptr %hostz)
  %rn64 = sext i32 %rn to i64
  %sr = call i64 @send(i32 %fdv, ptr %req, i64 %rn64, i32 0)
  %buf = call ptr @malloc(i64 16384)
  br label %rxloop
rxloop:
  %total = phi i64 [ 0, %sendreq ], [ %total2, %rxmore ]
  %avail = sub i64 16384, %total
  %off = getelementptr inbounds i8, ptr %buf, i64 %total
  %rr = call i64 @recv(i32 %fdv, ptr %off, i64 %avail, i32 0)
  %rpos = icmp sgt i64 %rr, 0
  br i1 %rpos, label %rxgot, label %rxdone
rxgot:
  %total2 = add i64 %total, %rr
  ; end of headers present?
  %hdr = call ptr @strstr(ptr %buf, ptr @.s.crlf2)
  %hasout = icmp ne ptr %hdr, null
  br i1 %hasout, label %clen, label %chkfull
chkfull:
  %full0 = icmp uge i64 %total2, 16384
  br i1 %full0, label %rxdone, label %rxmore
rxmore:
  br label %rxloop
clen:
  ; header_end = (hdr+4) - buf
  %hep = getelementptr inbounds i8, ptr %hdr, i64 4
  %bint = ptrtoint ptr %buf to i64
  %heint = ptrtoint ptr %hep to i64
  %he = sub i64 %heint, %bint
  %clp = call ptr @strstr(ptr %buf, ptr @.s.clen)
  %hascl = icmp ne ptr %clp, null
  br i1 %hascl, label %clparse, label %nocl
clparse:
  %clv = getelementptr inbounds i8, ptr %clp, i64 15
  %cln = call i64 @strtoul(ptr %clv, ptr null, i32 10)
  %need = add i64 %he, %cln
  %enough = icmp uge i64 %total2, %need
  br i1 %enough, label %rxdone, label %chkfull2
chkfull2:
  %full1 = icmp uge i64 %total2, 16384
  br i1 %full1, label %rxdone, label %rxmore
nocl:
  ; no Content-Length: return what we have and close (v1)
  %clx = call i32 @close(i32 %fdv)
  store i32 -1, ptr @.t.http_fd
  br label %rxdone
rxdone:
  %tfinal = phi i64 [ %total, %rxloop ], [ %total2, %chkfull ], [ %total2, %clparse ], [ %total2, %chkfull2 ], [ %total2, %nocl ]
  ; the connection stays OPEN (keep-alive) if framed by Content-Length
  %tl = trunc i64 %tfinal to i32
  store ptr %buf, ptr %sret
  %s8 = getelementptr inbounds i8, ptr %sret, i64 8
  store i32 %tl, ptr %s8
  ret void
failclose:
  %cl2 = call i32 @close(i32 %fd)
  store i32 -1, ptr @.t.http_fd
  br label %fail
fail:
  %b = call ptr @malloc(i64 36)
  %r9 = call ptr @memcpy(ptr %b, ptr @.t.emul, i64 35)
  store ptr %b, ptr %sret
  %s8b = getelementptr inbounds i8, ptr %sret, i64 8
  store i32 34, ptr %s8b
  ret void
}

; ---- std::sync --------------------------------------------------------------------
define ptr @tessel_mutex_new() {
entry:
  %m = call ptr @malloc(i64 40)
  %r = call i32 @pthread_mutex_init(ptr %m, ptr null)
  ret ptr %m
}
define void @tessel_mutex_lock(ptr %m) {
entry:
  %r = call i32 @pthread_mutex_lock(ptr %m)
  ret void
}
define void @tessel_mutex_unlock(ptr %m) {
entry:
  %r = call i32 @pthread_mutex_unlock(ptr %m)
  ret void
}
define ptr @tessel_atomic_new(i32 %v) {
entry:
  %p = call ptr @malloc(i64 4)
  store i32 %v, ptr %p
  ret ptr %p
}
define i32 @tessel_atomic_add(ptr %p, i32 %d) {
entry:
  %old = atomicrmw add ptr %p, i32 %d seq_cst
  ret i32 %old
}
define i32 @tessel_atomic_load(ptr %p) {
entry:
  %v = load atomic i32, ptr %p seq_cst, align 4
  ret i32 %v
}
define ptr @tessel_barrier_new(i32 %n) {
entry:
  %b = call ptr @malloc(i64 32)
  %r = call i32 @pthread_barrier_init(ptr %b, ptr null, i32 %n)
  ret ptr %b
}
define i32 @tessel_barrier_wait(ptr %b) {
entry:
  %r = call i32 @pthread_barrier_wait(ptr %b)
  ret i32 %r
}
define ptr @tessel_channel_new() {
entry:
  %r = call ptr @tessel_vd_new()
  ret ptr %r
}
define i32 @tessel_channel_send(ptr %h, i32 %v) {
entry:
  call void @tessel_vd_push_back(ptr %h, i32 %v)
  ret i32 0
}
define i32 @tessel_channel_recv(ptr %h) {
entry:
  %r = call i32 @tessel_vd_pop_front(ptr %h)
  ret i32 %r
}
define ptr @tessel_rwlock_new() {
entry:
  %m = call ptr @malloc(i64 56)
  %r = call i32 @pthread_rwlock_init(ptr %m, ptr null)
  ret ptr %m
}
define void @tessel_rwlock_read(ptr %m) {
entry:
  %r = call i32 @pthread_rwlock_rdlock(ptr %m)
  ret void
}
define void @tessel_rwlock_write(ptr %m) {
entry:
  %r = call i32 @pthread_rwlock_wrlock(ptr %m)
  ret void
}
define void @tessel_rwlock_unlock(ptr %m) {
entry:
  %r = call i32 @pthread_rwlock_unlock(ptr %m)
  ret void
}

; ---- real async scheduler: ucontext coroutines --------------------------
; tasks: global table of 16 slots {fn, arg, done, ret, state, ctx, stack}
; state: 0 = ready, 1 = done, 2 = waiting on another slot
@.t.task_fn = global [16 x i64] zeroinitializer
@.t.task_arg = global [16 x i64] zeroinitializer
@.t.task_done = global [16 x i32] zeroinitializer
@.t.task_wait = global [16 x i32] zeroinitializer
@.t.task_ctx = global [16 x ptr] zeroinitializer
@.t.task_stack = global [16 x ptr] zeroinitializer
@.t.task_ret_g = global [16 x i32] zeroinitializer
@.t.task_resume = global [16 x ptr] zeroinitializer
@.t.caller_ctx = global ptr null
@.t.sched_ctx = global ptr null
@.t.task_cur = global i32 0
@.t.ntasks = global i32 0
@.t.stack_sz = global i64 65536
declare i32 @getcontext(ptr)
declare i32 @makecontext(ptr, ptr, i32, ...)
declare i32 @swapcontext(ptr, ptr)

; task body: calls fn(arg) then marks done and yields
define void @tessel_task_body() {
entry:
  %cur = load i32, ptr @.t.task_cur
  %cur64 = sext i32 %cur to i64
  %fnp = getelementptr inbounds [16 x i64], ptr @.t.task_fn, i64 0, i64 %cur64
  %fn = load i64, ptr %fnp
  %argp = getelementptr inbounds [16 x i64], ptr @.t.task_arg, i64 0, i64 %cur64
  %arg = load i64, ptr %argp
  %f = inttoptr i64 %fn to ptr
  call void %f(i64 %arg)
  %dp = getelementptr inbounds [16 x i32], ptr @.t.task_done, i64 0, i64 %cur64
  store i32 1, ptr %dp
  ; resume: the context that woke this task (scheduler or
  ; spawn_await); failing that, the scheduler
  %ctxp = getelementptr inbounds [16 x ptr], ptr @.t.task_ctx, i64 0, i64 %cur64
  %c = load ptr, ptr %ctxp
  %rsp = getelementptr inbounds [16 x ptr], ptr @.t.task_resume, i64 0, i64 %cur64
  %rs = load ptr, ptr %rsp
  %rsnull = icmp eq ptr %rs, null
  %rsel = select i1 %rsnull, ptr @.t.sched_ctx, ptr %rs
  %sw = call i32 @swapcontext(ptr %c, ptr %rsel)
  ret void
}

; initialization: scheduler context (0 tasks)
define void @tessel_async_init() {
entry:
  store i32 0, ptr @.t.ntasks
  store i32 0, ptr @.t.task_cur
  %sc = call ptr @malloc(i64 4096)
  call void @llvm.memset.p0.i64(ptr %sc, i8 0, i64 4096, i1 false)
  store ptr %sc, ptr @.t.sched_ctx
  %g = call i32 @getcontext(ptr %sc)
  ret void
}

; spawn(fn_ptr, arg) -> task index; 64 KiB malloced stack
define i32 @tessel_async_spawn(ptr %fn, i64 %arg) {
entry:
  %n = load i32, ptr @.t.ntasks
  %n64 = sext i32 %n to i64
  %n1 = add i32 %n, 1
  store i32 %n1, ptr @.t.ntasks
  %fnp = getelementptr inbounds [16 x i64], ptr @.t.task_fn, i64 0, i64 %n64
  %fnaddr = ptrtoint ptr %fn to i64
  store i64 %fnaddr, ptr %fnp
  %argp = getelementptr inbounds [16 x i64], ptr @.t.task_arg, i64 0, i64 %n64
  store i64 %arg, ptr %argp
  %dp = getelementptr inbounds [16 x i32], ptr @.t.task_done, i64 0, i64 %n64
  store i32 0, ptr %dp
  %wp = getelementptr inbounds [16 x i32], ptr @.t.task_wait, i64 0, i64 %n64
  store i32 0, ptr %wp
  %stk = call ptr @malloc(i64 65536)
  %stkp = getelementptr inbounds [16 x ptr], ptr @.t.task_stack, i64 0, i64 %n64
  store ptr %stk, ptr %stkp
  %ctx = call ptr @malloc(i64 4096)
  call void @llvm.memset.p0.i64(ptr %ctx, i8 0, i64 4096, i1 false)
  %ctxp = getelementptr inbounds [16 x ptr], ptr @.t.task_ctx, i64 0, i64 %n64
  store ptr %ctx, ptr %ctxp
  %g = call i32 @getcontext(ptr %ctx)
  ; uc_link (off 8) = sched_ctx; uc_stack.ss_sp (off 16) = stk;
  ; ss_flags (off 24) = 0; ss_size (off 32) = 65536
  %scp = load ptr, ptr @.t.sched_ctx
  %link = getelementptr inbounds i8, ptr %ctx, i64 8
  store ptr %scp, ptr %link
  %sssp = getelementptr inbounds i8, ptr %ctx, i64 16
  store ptr %stk, ptr %sssp
  %ssf = getelementptr inbounds i8, ptr %ctx, i64 24
  store i32 0, ptr %ssf
  %sss = getelementptr inbounds i8, ptr %ctx, i64 32
  store i64 65536, ptr %sss
  %mk = call i32 (ptr, ptr, i32, ...) @makecontext(ptr %ctx, ptr @tessel_task_body, i32 0)
  ret i32 %n
}

; the scheduler picks the next ready or unblocked task
@.t.sched_i = global i32 0
define void @tessel_sched_run() {
entry:
  store i32 0, ptr @.t.sched_i
  br label %loop
loop:
  %n = load i32, ptr @.t.ntasks
  %n64 = sext i32 %n to i64
  %i32 = load i32, ptr @.t.sched_i
  %i.cmp = sext i32 %i32 to i64
  %cont = icmp slt i64 %i.cmp, %n64
  br i1 %cont, label %chk, label %none
chk:
  %dp = getelementptr inbounds [16 x i32], ptr @.t.task_done, i64 0, i64 %i.cmp
  %d = load i32, ptr %dp
  %isdone = icmp eq i32 %d, 1
  br i1 %isdone, label %next, label %chkwait
chkwait:
  %wp = getelementptr inbounds [16 x i32], ptr @.t.task_wait, i64 0, i64 %i.cmp
  %w = load i32, ptr %wp
  %isready = icmp eq i32 %w, 0
  br i1 %isready, label %run, label %chkdep
chkdep:
  ; waiting on slot w: ready if w is done
  %w64 = sext i32 %w to i64
  %wdp = getelementptr inbounds [16 x i32], ptr @.t.task_done, i64 0, i64 %w64
  %wd = load i32, ptr %wdp
  %ready2 = icmp eq i32 %wd, 1
  br i1 %ready2, label %clearw, label %next
clearw:
  %wp2 = getelementptr inbounds [16 x i32], ptr @.t.task_wait, i64 0, i64 %i.cmp
  store i32 0, ptr %wp2
  br label %run
run:
  %curv = trunc i64 %i.cmp to i32
  store i32 %curv, ptr @.t.task_cur
  %ctxp = getelementptr inbounds [16 x ptr], ptr @.t.task_ctx, i64 0, i64 %i.cmp
  %c = load ptr, ptr %ctxp
  %sc = load ptr, ptr @.t.sched_ctx
  ; the task will resume to the scheduler at its end/yield
  %rsp = getelementptr inbounds [16 x ptr], ptr @.t.task_resume, i64 0, i64 %i.cmp
  store ptr %sc, ptr %rsp
  %sw = call i32 @swapcontext(ptr %sc, ptr %c)
  ; resume: restart the scan from the beginning
  store i32 0, ptr @.t.sched_i
  br label %loop
next:
  %i2 = add i32 %i32, 1
  store i32 %i2, ptr @.t.sched_i
  br label %loop
none:
  ret void
}

; await(idx) from a task or main: switch to the scheduler until
; task idx is done; returns its return value (i32, 0 otherwise).
; spawn + blocking wait: creates the coroutine, switches to it
; (direct resumption to the caller at each yield point), until
; it finishes; uses the frontend lowering `await f(args)`. The i32
; return value of the task is set by the thunk via tessel_async_set_ret.
define i32 @tessel_async_spawn_await(ptr %fn, i64 %arg) {
entry:
  store i32 0, ptr @.t.task_last_ret
  %cc = call ptr @malloc(i64 4096)
  call void @llvm.memset.p0.i64(ptr %cc, i8 0, i64 4096, i1 false)
  store ptr %cc, ptr @.t.caller_ctx
  %g = call i32 @getcontext(ptr %cc)
  %idx = call i32 @tessel_async_spawn(ptr %fn, i64 %arg)
  %idx64 = sext i32 %idx to i64
  ; the coroutine will resume to the caller (this context)
  %rsp = getelementptr inbounds [16 x ptr], ptr @.t.task_resume, i64 0, i64 %idx64
  store ptr %cc, ptr %rsp
  br label %check
check:
  %dp = getelementptr inbounds [16 x i32], ptr @.t.task_done, i64 0, i64 %idx64
  %d = load i32, ptr %dp
  %done = icmp eq i32 %d, 1
  br i1 %done, label %getret, label %block
block:
  %ctxp = getelementptr inbounds [16 x ptr], ptr @.t.task_ctx, i64 0, i64 %idx64
  %tc = load ptr, ptr %ctxp
  %sw = call i32 @swapcontext(ptr %cc, ptr %tc)
  br label %check
getret:
  %r = load i32, ptr @.t.task_last_ret
  ret i32 %r
}

; return slot of the last awaited coroutine (spawn_await is
; blocking: a single active task per call, no race)
@.t.task_last_ret = global i32 0
define void @tessel_async_set_ret(i32 %r) {
entry:
  store i32 %r, ptr @.t.task_last_ret
  ret void
}

define i32 @tessel_async_await(i32 %idx) {
entry:
  %idx64 = sext i32 %idx to i64
  br label %check
check:
  %dp = getelementptr inbounds [16 x i32], ptr @.t.task_done, i64 0, i64 %idx64
  %d = load i32, ptr %dp
  %done = icmp eq i32 %d, 1
  br i1 %done, label %getret, label %block
block:
  %cur = load i32, ptr @.t.task_cur
  %cur64 = sext i32 %cur to i64
  %wp = getelementptr inbounds [16 x i32], ptr @.t.task_wait, i64 0, i64 %cur64
  store i32 %idx, ptr %wp
  %ctxp = getelementptr inbounds [16 x ptr], ptr @.t.task_ctx, i64 0, i64 %cur64
  %c = load ptr, ptr %ctxp
  %sc = load ptr, ptr @.t.sched_ctx
  %sw = call i32 @swapcontext(ptr %c, ptr %sc)
  br label %check
getret:
  %rp = getelementptr inbounds [16 x i32], ptr @.t.task_ret_g, i64 0, i64 %idx64
  %r = load i32, ptr %rp
  ret i32 %r
}

; cooperative yield: hands control back to the scheduler then resumes
define void @tessel_async_yield() {
entry:
  %cur = load i32, ptr @.t.task_cur
  %cur64 = sext i32 %cur to i64
  %ctxp = getelementptr inbounds [16 x ptr], ptr @.t.task_ctx, i64 0, i64 %cur64
  %c = load ptr, ptr %ctxp
  %sc = load ptr, ptr @.t.sched_ctx
  %sw = call i32 @swapcontext(ptr %c, ptr %sc)
  ret void
}

; ---- stdlib v1.2 : fs, str, math, time, random, app, json -----------------
declare ptr @fopen(ptr, ptr)
declare i64 @fread(ptr, i64, i64, ptr)
declare i64 @fwrite(ptr, i64, i64, ptr)
declare i32 @fseek(ptr, i64, i32)
declare i64 @ftell(ptr)
declare i32 @fclose(ptr)
declare ptr @strstr(ptr, ptr)
declare i32 @nanosleep(ptr, ptr)
declare void @exit(i32)

; ---- fs -------------------------------------------------------------------
; reads the whole file (binary mode) -> malloced NUL-terminated ptr; null on failure
define ptr @tessel_fs_read(ptr %path) {
entry:
  %f = call ptr @fopen(ptr %path, ptr @.fmt.rb)
  %isnull = icmp eq ptr %f, null
  br i1 %isnull, label %fail, label %go
go:
  %s1 = call i32 @fseek(ptr %f, i64 0, i32 2)
  %sz = call i64 @ftell(ptr %f)
  %s2 = call i32 @fseek(ptr %f, i64 0, i32 0)
  ; /proc|sys files: size 0 -> read into a fixed buffer
  %zero = icmp sle i64 %sz, 0
  br i1 %zero, label %procpath, label %normal
procpath:
  %pbuf = call ptr @malloc(i64 4096)
  call void @llvm.memset.p0.i64(ptr %pbuf, i8 0, i64 4096, i1 false)
  %prd = call i64 @fread(ptr %pbuf, i64 1, i64 4095, ptr %f)
  %pcl = call i32 @fclose(ptr %f)
  ret ptr %pbuf
normal:
  %buf = call ptr @malloc(i64 %sz)
  %buf1 = getelementptr inbounds i8, ptr %buf, i64 %sz
  store i8 0, ptr %buf1
  %rd = call i64 @fread(ptr %buf, i64 1, i64 %sz, ptr %f)
  %cl = call i32 @fclose(ptr %f)
  ret ptr %buf
fail:
  ret ptr null
}

; writes data (NUL-terminated, strlen used) to the file; 0 = ok
define i32 @tessel_fs_write(ptr %path, ptr %data) {
entry:
  %f = call ptr @fopen(ptr %path, ptr @.fmt.wb)
  %isnull = icmp eq ptr %f, null
  br i1 %isnull, label %fail, label %go
go:
  %len = call i64 @strlen(ptr %data)
  %wr = call i64 @fwrite(ptr %data, i64 1, i64 %len, ptr %f)
  %cl = call i32 @fclose(ptr %f)
  ret i32 0
fail:
  ret i32 -1
}

define i32 @tessel_fs_exists(ptr %path) {
entry:
  %f = call ptr @fopen(ptr %path, ptr @.fmt.rb)
  %isnull = icmp eq ptr %f, null
  %r = select i1 %isnull, i32 0, i32 1
  br i1 %isnull, label %fail, label %closeit
closeit:
  %cl = call i32 @fclose(ptr %f)
  br label %ret
ret:
  ret i32 %r
fail:
  ret i32 %r
}

define i32 @tessel_fs_size(ptr %path) {
entry:
  %f = call ptr @fopen(ptr %path, ptr @.fmt.rb)
  %isnull = icmp eq ptr %f, null
  br i1 %isnull, label %fail, label %go
go:
  %s1 = call i32 @fseek(ptr %f, i64 0, i32 2)
  %sz = call i64 @ftell(ptr %f)
  %cl = call i32 @fclose(ptr %f)
  %r = trunc i64 %sz to i32
  ret i32 %r
fail:
  ret i32 -1
}

; ---- str ------------------------------------------------------------------
define i32 @tessel_str_len(ptr %s) {
entry:
  %n = call i64 @strlen(ptr %s)
  %r = trunc i64 %n to i32
  ret i32 %r
}

; transformed copy (ASCII): mode 0 = upper, 1 = lower
define ptr @tessel_str_case(ptr %s, i32 %mode) {
entry:
  %n = call i64 @strlen(ptr %s)
  %n1 = add i64 %n, 1
  %buf = call ptr @malloc(i64 %n1)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %next ]
  %cont = icmp ult i64 %i, %n
  br i1 %cont, label %body, label %done
body:
  %p = getelementptr inbounds i8, ptr %s, i64 %i
  %c = load i8, ptr %p
  %islo = icmp uge i8 %c, 97
  %isz = icmp ule i8 %c, 122
  %islower = and i1 %islo, %isz
  %isup = icmp uge i8 %c, 65
  %isuz = icmp ule i8 %c, 90
  %isupper = and i1 %isup, %isuz
  %modeb = icmp ne i32 %mode, 0
  br i1 %modeb, label %lowermode, label %uppermode
lowermode:
  %lo2 = icmp eq i1 %isupper, true
  %d1 = select i1 %lo2, i8 32, i8 0
  %c1 = add i8 %c, %d1
  br label %store
uppermode:
  %up2 = icmp eq i1 %islower, true
  %d2 = select i1 %up2, i8 -32, i8 0
  %c2 = add i8 %c, %d2
  br label %store
store:
  %cv = phi i8 [ %c1, %lowermode ], [ %c2, %uppermode ]
  %q = getelementptr inbounds i8, ptr %buf, i64 %i
  store i8 %cv, ptr %q
  br label %next
next:
  %i2 = add i64 %i, 1
  br label %loop
done:
  %qz = getelementptr inbounds i8, ptr %buf, i64 %n
  store i8 0, ptr %qz
  ret ptr %buf
}

define ptr @tessel_str_upper(ptr %s) {
entry:
  %r = call ptr @tessel_str_case(ptr %s, i32 0)
  ret ptr %r
}

define ptr @tessel_str_lower(ptr %s) {
entry:
  %r = call ptr @tessel_str_case(ptr %s, i32 1)
  ret ptr %r
}

; concat a+b -> malloc
define ptr @tessel_str_concat(ptr %a, ptr %b) {
entry:
  %la = call i64 @strlen(ptr %a)
  %lb = call i64 @strlen(ptr %b)
  %lt = add i64 %la, %lb
  %lt1 = add i64 %lt, 1
  %buf = call ptr @malloc(i64 %lt1)
  %r0 = call ptr @memcpy(ptr %buf, ptr %a, i64 %la)
  %mid = getelementptr inbounds i8, ptr %buf, i64 %la
  %r1 = call ptr @memcpy(ptr %mid, ptr %b, i64 %lb)
  %end = getelementptr inbounds i8, ptr %buf, i64 %lt
  store i8 0, ptr %end
  ret ptr %buf
}

define i32 @tessel_str_contains(ptr %s, ptr %sub) {
entry:
  %r = call ptr @strstr(ptr %s, ptr %sub)
  %isnull = icmp eq ptr %r, null
  %v = select i1 %isnull, i32 0, i32 1
  ret i32 %v
}

define i32 @tessel_str_starts(ptr %s, ptr %p) {
entry:
  %lp = call i64 @strlen(ptr %p)
  %r = call i32 @memcmp(ptr %s, ptr %p, i64 %lp)
  %z = icmp eq i32 %r, 0
  %v = zext i1 %z to i32
  ret i32 %v
}

define i32 @tessel_str_ends(ptr %s, ptr %p) {
entry:
  %ls = call i64 @strlen(ptr %s)
  %lp = call i64 @strlen(ptr %p)
  %ok = icmp uge i64 %ls, %lp
  br i1 %ok, label %cmp, label %no
cmp:
  %off = sub i64 %ls, %lp
  %q = getelementptr inbounds i8, ptr %s, i64 %off
  %r = call i32 @memcmp(ptr %q, ptr %p, i64 %lp)
  %z = icmp eq i32 %r, 0
  %v = zext i1 %z to i32
  ret i32 %v
no:
  ret i32 0
}

; replaces ALL occurrences of a with b
define ptr @tessel_str_replace(ptr %s, ptr %a, ptr %b) {
entry:
  %ls = call i64 @strlen(ptr %s)
  %la = call i64 @strlen(ptr %a)
  %lb = call i64 @strlen(ptr %b)
  ; counts the occurrences
  br label %cnt
cnt:
  %ci = phi i64 [ 0, %entry ], [ %ci2, %cntnext ]
  %cn = phi i64 [ 0, %entry ], [ %cn2, %cntnext ]
  %cpos = phi ptr [ %s, %entry ], [ %cpos2, %cntnext ]
  %cf = call ptr @strstr(ptr %cpos, ptr %a)
  %cnull = icmp eq ptr %cf, null
  br i1 %cnull, label %cntend, label %cntmore
cntmore:
  %cn1 = add i64 %cn, 1
  %cpos1 = getelementptr inbounds i8, ptr %cf, i64 %la
  br label %cntnext
cntnext:
  %cn2 = phi i64 [ %cn1, %cntmore ]
  %cpos2 = phi ptr [ %cpos1, %cntmore ]
  %ci2 = add i64 %ci, 1
  br label %cnt
cntend:
  ; taille = ls + n*(lb-la) + 1
  %d = sub i64 %lb, %la
  %dd = mul i64 %d, %cn
  %sz = add i64 %ls, %dd
  %sz1 = add i64 %sz, 1
  %buf = call ptr @malloc(i64 %sz1)
  br label %wloop
wloop:
  %wi = phi i64 [ 0, %cntend ], [ %wi2, %wnext ]
  %wp = phi ptr [ %s, %cntend ], [ %wp2, %wnext ]
  %wo = phi i64 [ 0, %cntend ], [ %wo2, %wnext ]
  %wcont = icmp ult i64 %wi, %ls
  br i1 %wcont, label %wchk, label %wdone
wchk:
  %wf = call ptr @strstr(ptr %wp, ptr %a)
  %wfhere = icmp eq ptr %wf, %wp
  br i1 %wfhere, label %wreplace, label %wcopy
wreplace:
  %wq = getelementptr inbounds i8, ptr %buf, i64 %wo
  %rb = call ptr @memcpy(ptr %wq, ptr %b, i64 %lb)
  %wo1 = add i64 %wo, %lb
  %wp1 = getelementptr inbounds i8, ptr %wp, i64 %la
  br label %wnext
wcopy:
  %cp = getelementptr inbounds i8, ptr %wp, i64 0
  %cq = getelementptr inbounds i8, ptr %buf, i64 %wo
  %cc = load i8, ptr %cp
  store i8 %cc, ptr %cq
  %wo0 = add i64 %wo, 1
  %wp0 = getelementptr inbounds i8, ptr %wp, i64 1
  br label %wnext
wnext:
  %wo2 = phi i64 [ %wo1, %wreplace ], [ %wo0, %wcopy ]
  %wp2 = phi ptr [ %wp1, %wreplace ], [ %wp0, %wcopy ]
  %wi2 = add i64 %wi, 1
  br label %wloop
wdone:
  %qz = getelementptr inbounds i8, ptr %buf, i64 %wo
  store i8 0, ptr %qz
  ret ptr %buf
}

; i-th field split by the sep (i32) character; "" if out of bounds
define ptr @tessel_str_split_get(ptr %s, i32 %sep, i32 %idx) {
entry:
  %buf = call ptr @malloc(i64 4096)
  %cse = trunc i32 %sep to i8
  br label %scan
scan:
  ; advance to the start of field idx (or end of string)
  %i = phi i64 [ 0, %entry ], [ %i1s, %sepstep ], [ %i1c, %charstep ]
  %fi = phi i32 [ 0, %entry ], [ %fi1s, %sepstep ], [ %fi, %charstep ]
  %p = getelementptr inbounds i8, ptr %s, i64 %i
  %c = load i8, ptr %p
  %isnul = icmp eq i8 %c, 0
  %issep = icmp eq i8 %c, %cse
  %atfield = icmp eq i32 %fi, %idx
  br i1 %atfield, label %copystart, label %advance
advance:
  br i1 %isnul, label %nofield, label %notnul
notnul:
  br i1 %issep, label %sepstep, label %charstep
sepstep:
  %fi1s = add i32 %fi, 1
  %i1s = add i64 %i, 1
  br label %scan
charstep:
  %i1c = add i64 %i, 1
  br label %scan
copystart:
  br label %copy
copy:
  %ci = phi i64 [ %i, %copystart ], [ %ci2, %cpnext ]
  %j = phi i64 [ 0, %copystart ], [ %j2, %cpnext ]
  %cp = getelementptr inbounds i8, ptr %s, i64 %ci
  %cc = load i8, ptr %cp
  %ccsep = icmp eq i8 %cc, %cse
  %ccnul = icmp eq i8 %cc, 0
  %cstop = or i1 %ccsep, %ccnul
  br i1 %cstop, label %cpdone, label %cpok
cpok:
  %dq = getelementptr inbounds i8, ptr %buf, i64 %j
  store i8 %cc, ptr %dq
  %j2 = add i64 %j, 1
  %ci2 = add i64 %ci, 1
  br label %cpnext
cpnext:
  br label %copy
cpdone:
  %qz = getelementptr inbounds i8, ptr %buf, i64 %j
  store i8 0, ptr %qz
  ret ptr %buf
nofield:
  ret ptr @.s.empty
}

define ptr @tessel_str_repeat(ptr %s, i32 %n) {
entry:
  %ls = call i64 @strlen(ptr %s)
  %n64 = sext i32 %n to i64
  %tot = mul i64 %ls, %n64
  %tot1 = add i64 %tot, 1
  %buf = call ptr @malloc(i64 %tot1)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %next ]
  %cont = icmp ult i64 %i, %n64
  br i1 %cont, label %copy, label %done
copy:
  %off = mul i64 %i, %ls
  %q = getelementptr inbounds i8, ptr %buf, i64 %off
  %r = call ptr @memcpy(ptr %q, ptr %s, i64 %ls)
  br label %next
next:
  %i2 = add i64 %i, 1
  br label %loop
done:
  %qz = getelementptr inbounds i8, ptr %buf, i64 %tot
  store i8 0, ptr %qz
  ret ptr %buf
}

define ptr @tessel_str_reverse(ptr %s) {
entry:
  %ls = call i64 @strlen(ptr %s)
  %ls1 = add i64 %ls, 1
  %buf = call ptr @malloc(i64 %ls1)
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %next ]
  %cont = icmp ult i64 %i, %ls
  br i1 %cont, label %copy, label %done
copy:
  %j = sub i64 %ls, %i
  %j1 = sub i64 %j, 1
  %src = getelementptr inbounds i8, ptr %s, i64 %j1
  %dst = getelementptr inbounds i8, ptr %buf, i64 %i
  %c = load i8, ptr %src
  store i8 %c, ptr %dst
  br label %next
next:
  %i2 = add i64 %i, 1
  br label %loop
done:
  %qz = getelementptr inbounds i8, ptr %buf, i64 %ls
  store i8 0, ptr %qz
  ret ptr %buf
}

; ---- math -----------------------------------------------------------------
define i32 @tessel_math_abs(i32 %v) {
entry:
  %n = sub i32 0, %v
  %lt = icmp slt i32 %v, 0
  %res = select i1 %lt, i32 %n, i32 %v
  ret i32 %res
}

define i32 @tessel_math_min(i32 %a, i32 %b) {
entry:
  %lt = icmp slt i32 %a, %b
  %r = select i1 %lt, i32 %a, i32 %b
  ret i32 %r
}

define i32 @tessel_math_max(i32 %a, i32 %b) {
entry:
  %gt = icmp sgt i32 %a, %b
  %r = select i1 %gt, i32 %a, i32 %b
  ret i32 %r
}

define i32 @tessel_math_powi(i32 %b, i32 %e) {
entry:
  br label %loop
loop:
  %r = phi i32 [ 1, %entry ], [ %r2, %next ]
  %i = phi i32 [ 0, %entry ], [ %i2, %next ]
  %cont = icmp slt i32 %i, %e
  br i1 %cont, label %mul, label %done
mul:
  %r1 = mul i32 %r, %b
  br label %next
next:
  %r2 = phi i32 [ %r1, %mul ]
  %i2 = add i32 %i, 1
  br label %loop
done:
  ret i32 %r
}

declare double @llvm.sqrt.f64(double)
declare double @llvm.sin.f64(double)
declare double @llvm.cos.f64(double)
declare double @llvm.floor.f64(double)
declare double @llvm.ceil.f64(double)

define double @tessel_math_sqrt(double %v) {
entry:
  %r = call double @llvm.sqrt.f64(double %v)
  ret double %r
}
define double @tessel_math_sin(double %v) {
entry:
  %r = call double @llvm.sin.f64(double %v)
  ret double %r
}
define double @tessel_math_cos(double %v) {
entry:
  %r = call double @llvm.cos.f64(double %v)
  ret double %r
}
define double @tessel_math_floor(double %v) {
entry:
  %r = call double @llvm.floor.f64(double %v)
  ret double %r
}
define double @tessel_math_ceil(double %v) {
entry:
  %r = call double @llvm.ceil.f64(double %v)
  ret double %r
}

; ---- time -----------------------------------------------------------------
; ms epoch (CLOCK_REALTIME = 0)
define i64 @tessel_time_unix_ms() {
entry:
  %ts = alloca i8, i64 16
  call void @llvm.memset.p0.i64(ptr %ts, i8 0, i64 16, i1 false)
  %g = call i32 @clock_gettime(i32 0, ptr %ts)
  %sec = load i64, ptr %ts
  %nsp = getelementptr inbounds i8, ptr %ts, i64 8
  %ns = load i64, ptr %nsp
  %secms = mul i64 %sec, 1000
  %nsms = sdiv i64 %ns, 1000000
  %r = add i64 %secms, %nsms
  ret i64 %r
}

define void @tessel_time_sleep_ms(i32 %ms) {
entry:
  %ts = alloca i8, i64 16
  call void @llvm.memset.p0.i64(ptr %ts, i8 0, i64 16, i1 false)
  %m64 = sext i32 %ms to i64
  %sec = sdiv i64 %m64, 1000
  %rem = srem i64 %m64, 1000
  %remns = mul i64 %rem, 1000000
  store i64 %sec, ptr %ts
  %nsp = getelementptr inbounds i8, ptr %ts, i64 8
  store i64 %remns, ptr %nsp
  %r = call i32 @nanosleep(ptr %ts, ptr %ts)
  ret void
}

; ---- random ---------------------------------------------------------------
@.t.rand_state = global i64 42
define void @tessel_random_seed(i64 %s) {
entry:
  store i64 %s, ptr @.t.rand_state
  ret void
}
define i32 @tessel_random_next() {
entry:
  %s = load i64, ptr @.t.rand_state
  %m = mul i64 %s, 6364136223846793005
  %s2 = add i64 %m, 1442695040888963407
  store i64 %s2, ptr @.t.rand_state
  %sh = lshr i64 %s2, 33
  %r = trunc i64 %sh to i32
  ret i32 %r
}
define i32 @tessel_random_range(i32 %lo, i32 %hi) {
entry:
  %n = call i32 @tessel_random_next()
  ; n mod (hi-lo) + lo (n treated as unsigned)
  %d = sub i32 %hi, %lo
  %du = icmp sle i32 %d, 0
  %r0 = urem i32 %n, %d
  %r1 = add i32 %r0, %lo
  %r = select i1 %du, i32 %lo, i32 %r1
  ret i32 %r
}

; ---- app ------------------------------------------------------------------
@.t.cmdline = global ptr null
@.t.cmdline_len = global i32 0
; reads /proc/self/cmdline (the binary's real arguments) once
define void @tessel_app_load() {
entry:
  %cl = call ptr @tessel_fs_read(ptr @.s.cmdline)
  %isnull = icmp eq ptr %cl, null
  br i1 %isnull, label %fail, label %ok
ok:
  store ptr %cl, ptr @.t.cmdline
  %n = call i32 @tessel_cmdline_count(ptr %cl)
  store i32 %n, ptr @.t.cmdline_len
  ret void
fail:
  ret void
}

; counts the NUL-separated tokens
define i32 @tessel_cmdline_count(ptr %buf) {
entry:
  br label %loop
loop:
  %i = phi i64 [ 0, %entry ], [ %i2, %next ]
  %n = phi i32 [ 0, %entry ], [ %n2, %next ]
  %p = getelementptr inbounds i8, ptr %buf, i64 %i
  %c = load i8, ptr %p
  %isnul = icmp eq i8 %c, 0
  br i1 %isnul, label %done, label %tok
tok:
  ; look for the end of the token
  br label %skip
skip:
  %si = phi i64 [ %i, %tok ], [ %si2, %sknext ]
  %sp = getelementptr inbounds i8, ptr %buf, i64 %si
  %sc = load i8, ptr %sp
  %snul = icmp eq i8 %sc, 0
  br i1 %snul, label %skend, label %sknext
sknext:
  %si2 = add i64 %si, 1
  br label %skip
skend:
  %i1 = add i64 %si, 1
  %n1 = add i32 %n, 1
  br label %next
next:
  %i2 = phi i64 [ %i1, %skend ]
  %n2 = phi i32 [ %n1, %skend ]
  br label %loop
done:
  ret i32 %n
}

define i32 @tessel_app_args_count() {
entry:
  %loaded = load ptr, ptr @.t.cmdline
  %isnull = icmp eq ptr %loaded, null
  br i1 %isnull, label %load, label %go
load:
  call void @tessel_app_load()
  br label %go
go:
  %n = load i32, ptr @.t.cmdline_len
  ret i32 %n
}

define ptr @tessel_app_arg(i32 %idx) {
entry:
  %loaded = load ptr, ptr @.t.cmdline
  %isnull = icmp eq ptr %loaded, null
  br i1 %isnull, label %load, label %go
load:
  call void @tessel_app_load()
  br label %go
go:
  %buf = load ptr, ptr @.t.cmdline
  br label %loop
loop:
  %i = phi i64 [ 0, %go ], [ %i2, %skipend ]
  %fi = phi i32 [ 0, %go ], [ %fi2, %skipend ]
  %eq = icmp eq i32 %fi, %idx
  br i1 %eq, label %hit, label %skip0
hit:
  %q = getelementptr inbounds i8, ptr %buf, i64 %i
  ret ptr %q
skip0:
  br label %skip
skip:
  %si = phi i64 [ %i, %skip0 ], [ %si2, %sknext ]
  %sp = getelementptr inbounds i8, ptr %buf, i64 %si
  %sc = load i8, ptr %sp
  %snul = icmp eq i8 %sc, 0
  br i1 %snul, label %skipend, label %sknext
sknext:
  %si2 = add i64 %si, 1
  br label %skip
skipend:
  %i2 = add i64 %si, 1
  %fi2 = add i32 %fi, 1
  br label %loop
}

define void @tessel_app_exit(i32 %code) {
entry:
  call void @exit(i32 %code)
  ret void
}

; ---- json -----------------------------------------------------------------
; naive extraction: "key" -> value (quoted string or raw token)
@.fmt.rb = private unnamed_addr constant [3 x i8] c"rb\00"
@.fmt.wb = private unnamed_addr constant [3 x i8] c"wb\00"
@.s.cmdline = private unnamed_addr constant [19 x i8] c"/proc/self/cmdline\00"
@.s.quote = private unnamed_addr constant [2 x i8] c"\22\00"
@.s.colon = private unnamed_addr constant [2 x i8] c":\00"
@.s.comma = private unnamed_addr constant [2 x i8] c",\00"
@.s.brace = private unnamed_addr constant [2 x i8] c"}\00"
@.s.empty = private unnamed_addr constant [1 x i8] c"\00"
define ptr @tessel_json_get(ptr %json, ptr %key) {
entry:
  ; find "key" (with quotes)
  %qk = call ptr @tessel_str_concat(ptr @.s.quote, ptr %key)
  %qk2 = call ptr @tessel_str_concat(ptr %qk, ptr @.s.quote)
  %hit = call ptr @strstr(ptr %json, ptr %qk2)
  %isnull = icmp eq ptr %hit, null
  br i1 %isnull, label %fail, label %go
go:
  ; advance to the ':' then skip spaces
  %kp = call ptr @strstr(ptr %hit, ptr @.s.colon)
  %kpnull = icmp eq ptr %kp, null
  br i1 %kpnull, label %fail, label %colon
colon:
  %p0 = getelementptr inbounds i8, ptr %kp, i64 1
  br label %skipsp
skipsp:
  %p = phi ptr [ %p0, %colon ], [ %p2, %spnext ]
  %c = load i8, ptr %p
  %issp = icmp eq i8 %c, 32
  br i1 %issp, label %spnext, label %chkq
spnext:
  %p2 = getelementptr inbounds i8, ptr %p, i64 1
  br label %skipsp
chkq:
  %isq = icmp eq i8 %c, 34
  br i1 %isq, label %str, label %raw
str:
  ; string: from p+1 up to the next '"'
  %p1 = getelementptr inbounds i8, ptr %p, i64 1
  %buf = call ptr @malloc(i64 4096)
  br label %scopy
scopy:
  %si = phi i64 [ 0, %str ], [ %si2, %scnext ]
  %sp = getelementptr inbounds i8, ptr %p1, i64 %si
  %sc = load i8, ptr %sp
  %sqq = icmp eq i8 %sc, 34
  br i1 %sqq, label %scend, label %scok
scok:
  %dq = getelementptr inbounds i8, ptr %buf, i64 %si
  store i8 %sc, ptr %dq
  br label %scnext
scnext:
  %si2 = add i64 %si, 1
  br label %scopy
scend:
  %qz = getelementptr inbounds i8, ptr %buf, i64 %si
  store i8 0, ptr %qz
  ret ptr %buf
raw:
  ; number/bool: up to ',' or '}'
  %buf2 = call ptr @malloc(i64 64)
  br label %rcopy
rcopy:
  %ri = phi i64 [ 0, %raw ], [ %ri2, %rcnext ]
  %rp = getelementptr inbounds i8, ptr %p, i64 %ri
  %rc = load i8, ptr %rp
  %rc1 = icmp eq i8 %rc, 44
  %rc2 = icmp eq i8 %rc, 125
  %rstop = or i1 %rc1, %rc2
  %rnul = icmp eq i8 %rc, 0
  %rfin = or i1 %rstop, %rnul
  br i1 %rfin, label %rend, label %rok
rok:
  %rq = getelementptr inbounds i8, ptr %buf2, i64 %ri
  store i8 %rc, ptr %rq
  br label %rcnext
rcnext:
  %ri2 = add i64 %ri, 1
  br label %rcopy
rend:
  %rqz = getelementptr inbounds i8, ptr %buf2, i64 %ri
  store i8 0, ptr %rqz
  ret ptr %buf2
fail:
  ret ptr @.s.empty
}

; ---- gui: RGBA canvas (v1: headless, ANSI truecolor + HTML/SVG rendering) ----
; canvas layout: {i32 w, i32 h, ptr px} = 16 bytes; px = w*h*4 bytes
@.fmt.ansi_px = private unnamed_addr constant [18 x i8] c"\1B[48;2;%d;%d;%dm \00"
@.fmt.ansi_row = private unnamed_addr constant [6 x i8] c"\1B[0m\0A\00"
@.s.html_head = private unnamed_addr constant [92 x i8] c"<!DOCTYPE html><html><head><meta charset=\22utf-8\22></head><body><svg width=\22%d\22 height=\22%d\22>\0A\00"
@.fmt.rect = private unnamed_addr constant [65 x i8] c"<rect x=\22%d\22 y=\22%d\22 width=\221\22 height=\221\22 fill=\22rgb(%d,%d,%d)\22/>\0A\00"
@.s.html_tail = private unnamed_addr constant [22 x i8] c"</svg></body></html>\0A\00"

define ptr @tessel_canvas_new(i32 %w, i32 %h) {
entry:
  %cv = call ptr @malloc(i64 16)
  store i32 %w, ptr %cv
  %cv8 = getelementptr inbounds i8, ptr %cv, i64 8
  store i32 %h, ptr %cv8
  %w64 = sext i32 %w to i64
  %h64 = sext i32 %h to i64
  %np = mul i64 %w64, %h64
  %bytes = mul i64 %np, 4
  %px = call ptr @malloc(i64 %bytes)
  call void @llvm.memset.p0.i64(ptr %px, i8 255, i64 %bytes, i1 false)
  %cv16 = getelementptr inbounds i8, ptr %cv, i64 16
  store ptr %px, ptr %cv16
  ret ptr %cv
}

define i32 @tessel_canvas_w(ptr %cv) {
entry:
  %w = load i32, ptr %cv
  ret i32 %w
}

define i32 @tessel_canvas_h(ptr %cv) {
entry:
  %cv8 = getelementptr inbounds i8, ptr %cv, i64 8
  %h = load i32, ptr %cv8
  ret i32 %h
}

; pixel (x,y) -> buffer offset; returns the pixel ptr (null if out of bounds)
define ptr @tessel_canvas_px(ptr %cv, i32 %x, i32 %y) {
entry:
  %w = load i32, ptr %cv
  %cv8 = getelementptr inbounds i8, ptr %cv, i64 8
  %h = load i32, ptr %cv8
  %xok = icmp sge i32 %x, 0
  %xok2 = icmp slt i32 %x, %w
  %yok = icmp sge i32 %y, 0
  %yok2 = icmp slt i32 %y, %h
  %in = and i1 %xok, %xok2
  %in2 = and i1 %in, %yok
  %in3 = and i1 %in2, %yok2
  br i1 %in3, label %ok, label %bad
ok:
  %cv16 = getelementptr inbounds i8, ptr %cv, i64 16
  %px = load ptr, ptr %cv16
  %x64 = sext i32 %x to i64
  %y64 = sext i32 %y to i64
  %w64 = sext i32 %w to i64
  %row = mul i64 %y64, %w64
  %idx = add i64 %row, %x64
  %off = mul i64 %idx, 4
  %p = getelementptr inbounds i8, ptr %px, i64 %off
  ret ptr %p
bad:
  ret ptr null
}

define void @tessel_canvas_set_pixel(ptr %cv, i32 %x, i32 %y, i32 %rgb) {
entry:
  %p = call ptr @tessel_canvas_px(ptr %cv, i32 %x, i32 %y)
  %isnull = icmp eq ptr %p, null
  br i1 %isnull, label %ret, label %write
write:
  %rs = lshr i32 %rgb, 16
  %r8v = trunc i32 %rs to i8
  %gs = lshr i32 %rgb, 8
  %g8v = trunc i32 %gs to i8
  %b8v = trunc i32 %rgb to i8
  store i8 %r8v, ptr %p
  %p1 = getelementptr inbounds i8, ptr %p, i64 1
  store i8 %g8v, ptr %p1
  %p2 = getelementptr inbounds i8, ptr %p, i64 2
  store i8 %b8v, ptr %p2
  %p3 = getelementptr inbounds i8, ptr %p, i64 3
  store i8 -1, ptr %p3
  br label %ret
ret:
  ret void
}

define void @tessel_canvas_fill(ptr %cv, i32 %rgb) {
entry:
  %w = load i32, ptr %cv
  %cv8 = getelementptr inbounds i8, ptr %cv, i64 8
  %h = load i32, ptr %cv8
  br label %yloop
yloop:
  %y = phi i32 [ 0, %entry ], [ %y2, %ynext ]
  %yc = icmp slt i32 %y, %h
  br i1 %yc, label %xloop, label %done
xloop:
  %x = phi i32 [ 0, %yloop ], [ %x2, %xnext ]
  %xc = icmp slt i32 %x, %w
  br i1 %xc, label %setp, label %ynext
setp:
  call void @tessel_canvas_set_pixel(ptr %cv, i32 %x, i32 %y, i32 %rgb)
  br label %xnext
xnext:
  %x2 = add i32 %x, 1
  br label %xloop
ynext:
  %y2 = add i32 %y, 1
  br label %yloop
done:
  ret void
}

define void @tessel_canvas_fill_rect(ptr %cv, i32 %rx, i32 %ry, i32 %rw, i32 %rh, i32 %rgb) {
entry:
  %cv8 = getelementptr inbounds i8, ptr %cv, i64 8
  %h = load i32, ptr %cv8
  %y0 = call i32 @tessel_math_max(i32 %ry, i32 0)
  %ymax = call i32 @tessel_math_min(i32 %rh, i32 %h)
  br label %yloop
yloop:
  %y = phi i32 [ %y0, %entry ], [ %y2, %ynext ]
  %yc = icmp slt i32 %y, %ymax
  br i1 %yc, label %xloop, label %done
xloop:
  %x = phi i32 [ %rx, %yloop ], [ %x2, %xnext ]
  call void @tessel_canvas_set_pixel(ptr %cv, i32 %x, i32 %y, i32 %rgb)
  br label %xnext
xnext:
  %x2 = add i32 %x, 1
  %xmax = add i32 %rx, %rw
  %xc = icmp slt i32 %x2, %xmax
  br i1 %xc, label %xloop, label %ynext
ynext:
  %y2 = add i32 %y, 1
  br label %yloop
done:
  ret void
}

; Bresenham line (with selects — no multi-branch phis)
define void @tessel_canvas_line(ptr %cv, i32 %x0, i32 %y0, i32 %x1, i32 %y1, i32 %rgb) {
entry:
  %dxr = sub i32 %x1, %x0
  %dxa = call i32 @tessel_math_abs(i32 %dxr)
  %dyr = sub i32 %y1, %y0
  %dya = call i32 @tessel_math_abs(i32 %dyr)
  %sxneg = icmp slt i32 %dxr, 0
  %sx = select i1 %sxneg, i32 -1, i32 1
  %syneg = icmp slt i32 %dyr, 0
  %sy = select i1 %syneg, i32 -1, i32 1
  %err0 = sub i32 %dxa, %dya
  %ndya = sub i32 0, %dya
  br label %loop
loop:
  %x = phi i32 [ %x0, %entry ], [ %x2, %advance ]
  %y = phi i32 [ %y0, %entry ], [ %y2, %advance ]
  %err = phi i32 [ %err0, %entry ], [ %err2, %advance ]
  call void @tessel_canvas_set_pixel(ptr %cv, i32 %x, i32 %y, i32 %rgb)
  %xfin = icmp eq i32 %x, %x1
  %yfin = icmp eq i32 %y, %y1
  %stop = and i1 %xfin, %yfin
  br i1 %stop, label %done, label %advance
advance:
  %e2 = mul i32 %err, 2
  %dox = icmp sge i32 %e2, %ndya
  %errx = sub i32 %err, %dya
  %err1v = select i1 %dox, i32 %errx, i32 %err
  %x2v = add i32 %x, %sx
  %x2 = select i1 %dox, i32 %x2v, i32 %x
  %doy = icmp sle i32 %e2, %dxa
  %erry = add i32 %err1v, %dxa
  %err2 = select i1 %doy, i32 %erry, i32 %err1v
  %y2v = add i32 %y, %sy
  %y2 = select i1 %doy, i32 %y2v, i32 %y
  br label %loop
done:
  ret void
}

; ANSI truecolor rendering to stdout (terminal preview)
define void @tessel_canvas_render_ansi(ptr %cv) {
entry:
  %w = load i32, ptr %cv
  %cv8 = getelementptr inbounds i8, ptr %cv, i64 8
  %h = load i32, ptr %cv8
  %printf_decl = alloca i8, i64 1
  br label %yloop
yloop:
  %y = phi i32 [ 0, %entry ], [ %y2, %rowend ]
  %yc = icmp slt i32 %y, %h
  br i1 %yc, label %xloop, label %done
xloop:
  %x = phi i32 [ 0, %yloop ], [ %x2, %xnext ]
  %xc = icmp slt i32 %x, %w
  br i1 %xc, label %px, label %rowend
px:
  %p = call ptr @tessel_canvas_px(ptr %cv, i32 %x, i32 %y)
  %r8 = load i8, ptr %p
  %r = zext i8 %r8 to i32
  %p1 = getelementptr inbounds i8, ptr %p, i64 1
  %g8 = load i8, ptr %p1
  %g = zext i8 %g8 to i32
  %p2 = getelementptr inbounds i8, ptr %p, i64 2
  %b8 = load i8, ptr %p2
  %b = zext i8 %b8 to i32
  %c1 = call i32 (ptr, ...) @printf(ptr @.fmt.ansi_px, i32 %r, i32 %g, i32 %b)
  br label %xnext
xnext:
  %x2 = add i32 %x, 1
  br label %xloop
rowend:
  %c2 = call i32 (ptr, ...) @printf(ptr @.fmt.ansi_row)
  %y2 = add i32 %y, 1
  br label %yloop
done:
  ret void
}

; HTML/SVG export (one rect per pixel)
define void @tessel_canvas_render_html(ptr %cv, ptr %path) {
entry:
  %w = load i32, ptr %cv
  %cv8 = getelementptr inbounds i8, ptr %cv, i64 8
  %h = load i32, ptr %cv8
  %f = call ptr @fopen(ptr %path, ptr @.fmt.w)
  %isnull = icmp eq ptr %f, null
  br i1 %isnull, label %ret, label %go
go:
  %h1 = call i32 (ptr, ptr, ...) @fprintf(ptr %f, ptr @.s.html_head, i32 %w, i32 %h)
  br label %yloop
yloop:
  %y = phi i32 [ 0, %go ], [ %y2, %ynext ]
  %yc = icmp slt i32 %y, %h
  br i1 %yc, label %xloop, label %tail
xloop:
  %x = phi i32 [ 0, %yloop ], [ %x2, %xnext ]
  %xc = icmp slt i32 %x, %w
  br i1 %xc, label %px, label %ynext
px:
  %p = call ptr @tessel_canvas_px(ptr %cv, i32 %x, i32 %y)
  %r8 = load i8, ptr %p
  %r = zext i8 %r8 to i32
  %p1 = getelementptr inbounds i8, ptr %p, i64 1
  %g8 = load i8, ptr %p1
  %g = zext i8 %g8 to i32
  %p2 = getelementptr inbounds i8, ptr %p, i64 2
  %b8 = load i8, ptr %p2
  %b = zext i8 %b8 to i32
  %c1 = call i32 (ptr, ptr, ...) @fprintf(ptr %f, ptr @.fmt.rect, i32 %x, i32 %y, i32 %r, i32 %g, i32 %b)
  br label %xnext
xnext:
  %x2 = add i32 %x, 1
  br label %xloop
ynext:
  %y2 = add i32 %y, 1
  br label %yloop
tail:
  %t = call i64 @fwrite(ptr @.s.html_tail, i64 1, i64 21, ptr %f)
  %cl = call i32 @fclose(ptr %f)
  br label %ret
ret:
  ret void
}

@.fmt.w = private unnamed_addr constant [2 x i8] c"w\00"
@.s.nl_dummy = private unnamed_addr constant [1 x i8] c"\00"

; ---- gui v1.3: 5x7 font, circle, stroke_rect -----------------------------
@.t.font57 = global [200 x i8] [
  i8 0, i8 0, i8 0, i8 0, i8 0, i8 8, i8 8, i8 8, i8 8, i8 8, i8 0, i8 96,
  i8 96, i8 0, i8 0, i8 62, i8 81, i8 73, i8 69, i8 62, i8 0, i8 66, i8 127, i8 64,
  i8 0, i8 66, i8 97, i8 81, i8 73, i8 70, i8 33, i8 65, i8 69, i8 75, i8 49, i8 24,
  i8 20, i8 18, i8 127, i8 16, i8 39, i8 69, i8 69, i8 69, i8 57, i8 60, i8 74, i8 73,
  i8 73, i8 48, i8 1, i8 113, i8 9, i8 5, i8 3, i8 54, i8 73, i8 73, i8 73, i8 54,
  i8 6, i8 73, i8 73, i8 41, i8 30, i8 0, i8 54, i8 54, i8 0, i8 0, i8 126, i8 17,
  i8 17, i8 17, i8 126, i8 127, i8 73, i8 73, i8 73, i8 54, i8 62, i8 65, i8 65, i8 65,
  i8 34, i8 127, i8 65, i8 65, i8 34, i8 28, i8 127, i8 73, i8 73, i8 73, i8 65, i8 127,
  i8 9, i8 9, i8 1, i8 1, i8 62, i8 65, i8 73, i8 73, i8 122, i8 127, i8 8, i8 8,
  i8 8, i8 127, i8 0, i8 65, i8 127, i8 65, i8 0, i8 32, i8 64, i8 65, i8 63, i8 1,
  i8 127, i8 8, i8 20, i8 34, i8 65, i8 127, i8 64, i8 64, i8 64, i8 64, i8 127, i8 2,
  i8 12, i8 2, i8 127, i8 127, i8 4, i8 8, i8 16, i8 127, i8 62, i8 65, i8 65, i8 65,
  i8 62, i8 127, i8 9, i8 9, i8 9, i8 6, i8 62, i8 65, i8 81, i8 33, i8 94, i8 127,
  i8 9, i8 25, i8 41, i8 70, i8 70, i8 73, i8 73, i8 73, i8 49, i8 1, i8 1, i8 127,
  i8 1, i8 1, i8 63, i8 64, i8 64, i8 64, i8 63, i8 31, i8 32, i8 64, i8 32, i8 31,
  i8 63, i8 64, i8 56, i8 64, i8 63, i8 99, i8 20, i8 8, i8 20, i8 99, i8 7, i8 8,
  i8 112, i8 8, i8 7, i8 97, i8 81, i8 73, i8 69, i8 67
]


; ptr of the 5-column glyph of a character (i32); unknown -> space
define ptr @tessel_font_glyph(i32 %ch) {
entry:
  %cspace = icmp eq i32 %ch, 32
  %cdash = icmp eq i32 %ch, 45
  %cdot = icmp eq i32 %ch, 46
  %cd0 = icmp uge i32 %ch, 48
  %cd9 = icmp ule i32 %ch, 57
  %cdig = and i1 %cd0, %cd9
  %ccol = icmp eq i32 %ch, 58
  %ca0 = icmp uge i32 %ch, 65
  %caz = icmp ule i32 %ch, 90
  %cal = and i1 %ca0, %caz
  %i0 = select i1 %cspace, i32 0, i32 -1
  %i1 = select i1 %cdash, i32 1, i32 %i0
  %i2 = select i1 %cdot, i32 2, i32 %i1
  %i3a = sub i32 %ch, 45
  %i3 = select i1 %cdig, i32 %i3a, i32 %i2
  %i4 = select i1 %ccol, i32 13, i32 %i3
  %i5a = sub i32 %ch, 51
  %i5 = select i1 %cal, i32 %i5a, i32 %i4
  %neg = icmp slt i32 %i5, 0
  %idx = select i1 %neg, i32 0, i32 %i5
  %gp = getelementptr inbounds [200 x i8], ptr @.t.font57, i64 0, i32 %idx
  ret ptr %gp
}

; 5x7 text: 6 px per character (5 + 1 spacing)
define void @tessel_canvas_text(ptr %cv, i32 %x, i32 %y, ptr %s, i32 %rgb) {
entry:
  br label %cloop
cloop:
  %ci = phi i64 [ 0, %entry ], [ %ci2, %cnext ]
  %cx = phi i32 [ %x, %entry ], [ %cx2, %cnext ]
  %cp = getelementptr inbounds i8, ptr %s, i64 %ci
  %cc = load i8, ptr %cp
  %isnul = icmp eq i8 %cc, 0
  br i1 %isnul, label %done, label %glyph
glyph:
  %chi = zext i8 %cc to i32
  %g = call ptr @tessel_font_glyph(i32 %chi)
  br label %colloop
colloop:
  %col = phi i64 [ 0, %glyph ], [ %col2, %colnext ]
  %colok = icmp ult i64 %col, 5
  br i1 %colok, label %rowloop, label %colend
rowloop:
  %row = phi i64 [ 0, %colloop ], [ %row2, %rownext ]
  %rowok = icmp ult i64 %row, 7
  br i1 %rowok, label %rowbody, label %rowdone
rowbody:
  %gp = getelementptr inbounds i8, ptr %g, i64 %col
  %b = load i8, ptr %gp
  %rb = trunc i64 %row to i32
  %mask = shl i32 1, %rb
  %bm = zext i8 %b to i32
  %and = and i32 %bm, %mask
  %hit = icmp ne i32 %and, 0
  br i1 %hit, label %plot, label %rownext
plot:
  %cxw = sext i32 %cx to i64
  %px64 = add i64 %cxw, %col
  %pxi = trunc i64 %px64 to i32
  %py64 = sext i32 %y to i64
  %pyoff = add i64 %py64, %row
  %pyi = trunc i64 %pyoff to i32
  call void @tessel_canvas_set_pixel(ptr %cv, i32 %pxi, i32 %pyi, i32 %rgb)
  br label %rownext
rownext:
  %row2 = add i64 %row, 1
  br label %rowloop
rowdone:
  br label %colnext
colnext:
  %col2 = add i64 %col, 1
  br label %colloop
colend:
  %cx2 = add i32 %cx, 6
  %ci2 = add i64 %ci, 1
  br label %cnext
cnext:
  br label %cloop
done:
  ret void
}

; integer root (Newton) for the midpoint circle
define i32 @tessel_isqrt(i32 %v) {
entry:
  br label %loop
loop:
  %r = phi i32 [ %v, %entry ], [ %r2, %next ]
  %r0 = icmp ugt i32 %r, 1
  br i1 %r0, label %iter, label %fin
iter:
  %div = udiv i32 %v, %r
  %avg = add i32 %r, %div
  %r2 = udiv i32 %avg, 2
  %better = icmp ult i32 %r2, %r
  br i1 %better, label %next, label %fin
next:
  br label %loop
fin:
  %rf = phi i32 [ %r, %loop ], [ %r, %iter ]
  ret i32 %rf
}

; circle (outline): 4 points per dx via isqrt
define void @tessel_canvas_circle(ptr %cv, i32 %cx, i32 %cy, i32 %r, i32 %rgb) {
entry:
  %rneg = icmp sle i32 %r, 0
  br i1 %rneg, label %ret0, label %go
ret0:
  ret void
go:
  %r64 = sext i32 %r to i64
  %rr = mul i64 %r64, %r64
  br label %loop
loop:
  %dx = phi i32 [ 0, %go ], [ %dx2, %next ]
  %dxok = icmp sle i32 %dx, %r
  br i1 %dxok, label %body, label %done
body:
  %dx64 = sext i32 %dx to i64
  %dx2s = mul i64 %dx64, %dx64
  %rem = sub i64 %rr, %dx2s
  %remi = trunc i64 %rem to i32
  %dy = call i32 @tessel_isqrt(i32 %remi)
  ; 4 symmetric points: (cx+dx, cy+dy) (cx+dx, cy-dy) (cx+dy, cy+dx) (cx+dy, cy-dx)
  %x1 = add i32 %cx, %dx
  %x2 = add i32 %cx, %dy
  %y1p = add i32 %cy, %dy
  %y1n = sub i32 %cy, %dy
  %y2p = add i32 %cy, %dx
  %y2n = sub i32 %cy, %dx
  call void @tessel_canvas_set_pixel(ptr %cv, i32 %x1, i32 %y1p, i32 %rgb)
  call void @tessel_canvas_set_pixel(ptr %cv, i32 %x1, i32 %y1n, i32 %rgb)
  call void @tessel_canvas_set_pixel(ptr %cv, i32 %x2, i32 %y2p, i32 %rgb)
  call void @tessel_canvas_set_pixel(ptr %cv, i32 %x2, i32 %y2n, i32 %rgb)
  br label %next
next:
  %dx2 = add i32 %dx, 1
  br label %loop
done:
  ret void
}

; filled circle
define void @tessel_canvas_fill_circle(ptr %cv, i32 %cx, i32 %cy, i32 %r, i32 %rgb) {
entry:
  %r64 = sext i32 %r to i64
  %rr = mul i64 %r64, %r64
  %x0 = sub i32 %cx, %r
  %x1 = add i32 %cx, %r
  br label %xloop
xloop:
  %x = phi i32 [ %x0, %entry ], [ %x2, %xnext ]
  %xok = icmp sle i32 %x, %x1
  br i1 %xok, label %xbody, label %done
xbody:
  %dxa = sub i32 %x, %cx
  %dx64 = sext i32 %dxa to i64
  %dxs = mul i64 %dx64, %dx64
  %yrem = sub i64 %rr, %dxs
  %remneg = icmp slt i64 %yrem, 0
  br i1 %remneg, label %xnext, label %ygo
ygo:
  %yremi = trunc i64 %yrem to i32
  %dy = call i32 @tessel_isqrt(i32 %yremi)
  %y0 = sub i32 %cy, %dy
  %y1 = add i32 %cy, %dy
  %h = add i32 %dy, 1
  %h2 = add i32 %h, %dy
  call void @tessel_canvas_fill_rect(ptr %cv, i32 %x, i32 %y0, i32 1, i32 %h2, i32 %rgb)
  br label %xnext
xnext:
  %x2 = add i32 %x, 1
  br label %xloop
done:
  ret void
}

; rectangle outline (4 1px strokes)
define void @tessel_canvas_stroke_rect(ptr %cv, i32 %x, i32 %y, i32 %w, i32 %h, i32 %rgb) {
entry:
  %xw = add i32 %x, %w
  %xw1 = sub i32 %xw, 1
  %yh = add i32 %y, %h
  %yh1 = sub i32 %yh, 1
  call void @tessel_canvas_fill_rect(ptr %cv, i32 %x, i32 %y, i32 %w, i32 1, i32 %rgb)
  call void @tessel_canvas_fill_rect(ptr %cv, i32 %x, i32 %yh1, i32 %w, i32 1, i32 %rgb)
  %h2 = sub i32 %h, 2
  %interior = icmp sgt i32 %h2, 0
  br i1 %interior, label %sides, label %ret
sides:
  call void @tessel_canvas_fill_rect(ptr %cv, i32 %x, i32 %y, i32 1, i32 %h, i32 %rgb)
  call void @tessel_canvas_fill_rect(ptr %cv, i32 %xw1, i32 %y, i32 1, i32 %h, i32 %rgb)
  br label %ret
ret:
  ret void
}

; ---- tensor: Vec<f32> {ptr, len, cap} (24-byte heap struct) ---------------
declare ptr @calloc(i64, i64)
declare double @strtod(ptr, ptr)

define ptr @tessel_tensor_zeros(i32 %n) {
entry:
  %n64 = sext i32 %n to i64
  %arr = call ptr @calloc(i64 %n64, i64 4)
  %st = call ptr @malloc(i64 24)
  store ptr %arr, ptr %st
  %p8 = getelementptr inbounds i8, ptr %st, i64 8
  store i64 %n64, ptr %p8
  %p16 = getelementptr inbounds i8, ptr %st, i64 16
  store i64 %n64, ptr %p16
  ret ptr %st
}

define ptr @tessel_tensor_ones(i32 %n) {
entry:
  %n64 = sext i32 %n to i64
  %bytes = mul i64 %n64, 4
  %arr = call ptr @malloc(i64 %bytes)
  %i.addr = alloca i64
  store i64 0, ptr %i.addr
  br label %loop
loop:
  %i = load i64, ptr %i.addr
  %cont = icmp slt i64 %i, %n64
  br i1 %cont, label %body, label %done
body:
  %off = mul i64 %i, 4
  %slot = getelementptr inbounds i8, ptr %arr, i64 %off
  store float 1.000000e+00, ptr %slot
  %i2 = add i64 %i, 1
  store i64 %i2, ptr %i.addr
  br label %loop
done:
  %st = call ptr @malloc(i64 24)
  store ptr %arr, ptr %st
  %p8 = getelementptr inbounds i8, ptr %st, i64 8
  store i64 %n64, ptr %p8
  %p16 = getelementptr inbounds i8, ptr %st, i64 16
  store i64 %n64, ptr %p16
  ret ptr %st
}

; parse "v0,v1,v2" (strtod, ',' separator) -> Vec<f32>
define ptr @tessel_tensor_from_slice(ptr %sp, i32 %len) {
entry:
  %len64 = sext i32 %len to i64
  %end = getelementptr inbounds i8, ptr %sp, i64 %len64
  ; pre-pass: capacity = comma count + 1 (upper bound of the element count)
  %c.addr = alloca i64
  %cp.addr = alloca ptr
  store i64 1, ptr %c.addr
  store ptr %sp, ptr %cp.addr
  br label %cloop
cloop:
  %cp = load ptr, ptr %cp.addr
  %cmore = icmp ult ptr %cp, %end
  br i1 %cmore, label %cbody, label %cdone
cbody:
  %ch = load i8, ptr %cp
  %iscomma = icmp eq i8 %ch, 44
  %cinc = zext i1 %iscomma to i64
  %cnt = load i64, ptr %c.addr
  %cnt2 = add i64 %cnt, %cinc
  store i64 %cnt2, ptr %c.addr
  %cp2 = getelementptr inbounds i8, ptr %cp, i64 1
  store ptr %cp2, ptr %cp.addr
  br label %cloop
cdone:
  %cap = load i64, ptr %c.addr
  %bytes = mul i64 %cap, 4
  %arr = call ptr @malloc(i64 %bytes)
  %n.addr = alloca i64
  %p.addr = alloca ptr
  %endp.slot = alloca ptr
  store i64 0, ptr %n.addr
  store ptr %sp, ptr %p.addr
  br label %ploop
ploop:
  %p = load ptr, ptr %p.addr
  %more = icmp ult ptr %p, %end
  br i1 %more, label %pbody, label %pdone
pbody:
  %v = call double @strtod(ptr %p, ptr %endp.slot)
  %ep = load ptr, ptr %endp.slot
  %moved = icmp ne ptr %ep, %p
  br i1 %moved, label %storeit, label %skip
skip:
  %p1 = getelementptr inbounds i8, ptr %p, i64 1
  store ptr %p1, ptr %p.addr
  br label %ploop
storeit:
  %n = load i64, ptr %n.addr
  %off = mul i64 %n, 4
  %slot = getelementptr inbounds i8, ptr %arr, i64 %off
  %vf = fptrunc double %v to float
  store float %vf, ptr %slot
  %n2 = add i64 %n, 1
  store i64 %n2, ptr %n.addr
  store ptr %ep, ptr %p.addr
  br label %ploop
pdone:
  %nelems = load i64, ptr %n.addr
  %st = call ptr @malloc(i64 24)
  store ptr %arr, ptr %st
  %p8 = getelementptr inbounds i8, ptr %st, i64 8
  store i64 %nelems, ptr %p8
  %p16 = getelementptr inbounds i8, ptr %st, i64 16
  store i64 %cap, ptr %p16
  ret ptr %st
}

"#;
