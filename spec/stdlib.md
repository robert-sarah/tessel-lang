# Tessel stdlib — real modules

Two levels: (1) a **std table** on the frontend side (`frontend/lib/types.ml`,
functions `std_ty`/`std_effects`: type and effects of each call
`module::fn`, consulted first before `env.fns`); (2) an **LLVM IR runtime**
on the backend side (`backend/crates/tessel-codegen/src/stdlib.rs`,
~2900 lines, `@tessel_*` helpers in assembled LLVM IR + libc: malloc,
getenv, socket, clock_gettime, pthread, atomicrmw).

## Modules and main signatures (`std_ty` table)

| Module | Fns (return type) | Effects | Backend helpers |
|---|---|---|---|
| `io` | `io::println` (unit), `io::read_image` (Result<Image,String>), `io::write_image` (Result<()>) | IO (+FS, Alloc image) | — |
| `fs` | `fs::read` (String), `fs::write` (i32), `fs::exists`/`fs::size` (i32) | FS (+Alloc read/write) | `tessel_fs_read/write/exists/size` |
| `math` | `math::sqrt/abs/pow/sin/cos/floor/ceil` (f64), `math::powi/min/max` (i32), `tessel_isqrt` | pure | `tessel_math_*`, `tessel_isqrt` |
| `str` | `str::upper/lower/reverse/repeat/concat/replace/split_get` (String), `str::len/contains/starts/ends` (i32) | Alloc for String returns | `tessel_str_*`, `tessel_str_case` |
| `time` | `time::now` (f64), `time::unix_ms` (i64), `time::sleep_ms` (unit) | sleep: IO | `tessel_time_unix_ms`, `tessel_time_sleep_ms`, `tessel_instant_now/elapsed_ms` |
| `random` | `random::seed` (unit), `random::next` (i32), `random::range` (i32) | pure | `tessel_random_next/range/seed` |
| `app` | `app::args_count` (i32), `app::arg` (String), `app::exit` (unit) | IO | `tessel_app_args_count/arg/exit`, `tessel_cmdline_count` |
| `json` | `json::get` (String) | Alloc | `tessel_json_get` |
| `canvas` | `canvas::new/w/h/px/set_pixel/fill/fill_rect/fill_circle/circle/stroke_rect/line/text/render_ansi/render_html` | IO, Alloc | `tessel_canvas_*`, `tessel_font_glyph` |
| `http` | `http::get` (String), `http::get11` (String) | IO | `tessel_http_get` (libc socket), `tessel_http_get11` |
| `net` | `net::http_get` (String) | IO | same as http |
| `collections` | `HashMap/BTreeMap` (`new/get/get_or/insert/len/keys/keys_str`), `HashSet` (`new/insert/contains/len`), `VecDeque` (`new/push_back/pop_front/len`), `Channel` (`new/send/recv`) | — | open addressing malloc, FNV-1a, rehash; ring buffer |
| `path` | `path::join` (String), `path::basename`/`dirname` (String) | — | `tessel_path_join/basename/dirname` |
| `log` | `log::info/warn/error` (unit) | IO | `tessel_log_info/warn/error` (`[INFO]`/`[WARN]`/`[ERROR]`) |
| `env` | `env::var` (String), `env::var_or` (String) | IO | `tessel_env_var/var_or` (getenv) |
| `process` | `process::id` (i32) | IO | `tessel_process_id` (getpid) |
| `thread` | `thread::spawn`/`thread::join` | Threads (Custom) | `tessel_thread_spawn/join` (llvm.rs) |
| `async` | `async::spawn/spawn_await/yield/await` | — | `tessel_async_*` + ucontext (v1.2 coroutines) |
| `sync` | `Mutex/RwLock` (`new/lock/unlock/read/write`), `Barrier` (`new/wait`), `AtomicI32` (`new/load/add`) | — | pthread + atomicrmw |

Exempt from the E-EFFECT-001 check: the std modules (CHANGELOG 1.3.1 —
`str::len` etc. were parsed as `EOpCall` of an effect and typed TUnit;
the `std_ty` table is now consulted first).

## Real usage examples

examples/stdlib_showcase.tes (executed, see STATUS.md):

```tessel
use std::env
use std::net::http
use std::process
use std::time

fn main() ! {IO, env, http, process, Instant} {
    let home = env::var("HOME")
    println("env::var(HOME) = " + home)
    let tz = env::var_or("TESSEL_TZ", "UTC")
    let rsp = http::get("http://localhost/x")
    let pid = process::id()
    let t = Instant::now()
    let acc2 = Instant::elapsed_ms(t)
}
```

Other usages: `use std::thread` + spawn/join (examples/threads.tes);
ANSI truecolor canvas + HTML/SVG export (examples/showcase_v12.tes);
5×7 text canvas, circle, stroke_rect + HTTP/1.1 keep-alive
(examples/showcase_v13.tes, http_server.tes).

Receiver methods (`method_sig` table of types.ml): `s.to_uppercase()`,
`s.trim()`, `s.len()`, `s.split(sep)`, `s.parse()`, `v.to_string()`,
`vec.push(x)`, `vec.pop()`, `vec.len()`, `opt.is_some()`,
`opt.unwrap_or(x)`, `res.is_ok()`, `res.unwrap_or(x)`.

## Verification

```sh
# (requires dune, cargo and LLVM 19 tools on PATH)
./tools/tesselc build examples/stdlib_showcase.tes && ./build/stdlib_showcase
cd backend && cargo test --release   # 36 tests, of which stdlib_e2e.rs: 17
```

`stdlib_e2e.rs` compiles the `.tir` → clang → runs it: 17 real e2e tests
of the collections/fs/path/log/sync/env/process/http/Instant modules.
