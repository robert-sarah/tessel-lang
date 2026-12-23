# Tessel Phase 4 — spec v1.0 (implemented)

Goal of the PDF: frozen spec, threads/async + WASM + tpm + REPL/LSP +
macros/comptime + unsafe, extended errors. This spec describes the state
actually shipped (verified by `e2e_phase4.sh`: 22/22 PASS).

## 1. Threads (real runtime, pthreads)

`thread::spawn(|| f(args)) -> handle` + `handle.join()`:

- **Complete marshaling** (STATUS, Phase 4 fix): i32/bool/u8 arguments,
  f32/f64, struct (StructPtr), Vec/String (header pointer) captured
  into a heap buffer (1 8-byte slot per argument, typed GEP); generic
  `pthread_create` thunk with a context; result in a tagged
  `[i64 value, i64 tag]` buffer read by `join()` (see spec/abi.md);
- effects required in the calling fn: `! {IO, Threads, thread}`;
- diagnostic **E-THREAD-001** (spawning an unknown fn);
- examples: `examples/threads.tes` (r1: 4950 / r2: 19900),
  `examples/threads_struct.tes` (struct Cfg f32×2 + i32 → r: 20).

Structured concurrency: the real desugaring of the examples (`scope.tes`) is
a mutation across scopes; `spawn`/`scope` in the Go sense remain
sugar on top of spawn/join.

## 2. Async (emulated, documented honestly)

Tessel's async runtime is **implemented on top of the threads runtime**:
an async task = a thread spawned via `thread::spawn(|| f(args))`,
whose handle exposes `.join()`. No cooperative scheduler, no real
non-blocking I/O, no multi-threaded tokio-like typed executor.
Diagnostics: **E-ASYNC-001** (await outside an async context),
**E-ASYNC-002** (send with no channel). Example: `examples/async.tes`
(HTTP 200 response via the threads runtime). See spec/async.md.

## 3. WASM (direct emitter, without LLVM)

`wasm.rs` emits 32-bit WebAssembly from the tir: types **f32, f64,
bool, u8, i32** (WTy encoded 0x7F/0x7D/0x7C…), type inference per
expression, conversions (`f64.convert_i32_s`, `f32.demote_f64`, …), `as`
casts, `if` in value position, `while`, return-tail, recursive calls.
Exports: `tesselc build f.tes --target=wasm32-unknown-unknown`
(alias `--wasm`, all `! {Wasm}` fns, or `--wasm name`). Diagnostic
**E-WASM-001** (impure fn or non-scalar types). Node test:
`build/test_wasm.js` (fib 55/6765, f64 mean 5.5, f32 hypotenuse 25).
No WASM threads or 128-bit SIMD (Phase 5+/never, see wasm.md).

## 4. Hygienic macros

`macro name(a, b) { ... }` — expansion by substitution at parse time via
`macro_expand.ml` (before resolve): hygiene (introduced variables do not
leak), `stringify(expr)`, bounded recursion, arity checked
(**E-MACRO-001**). Example: `examples/macros.tes`
(`assert(1 + 1 == 2)`, `min(10, 20)` → `min: 10`). The tir no longer
contains the macros: they are expanded before emit.

## 5. Comptime

`comptime fn f(...) -> T { ... }` + `const X: T = comptime f(...)`:
evaluated at compile time by `comptime_eval.ml` (interpreter of the pure
subset), purity required (**E-COMPTIME-001**), result baked into the
binary. Example: `examples/comptime.tes` → `FIB_20 = 6765` computed at
compile time (the tir contains `(const :i32FIB_20 (call fib 20))`, the
binary prints the constant). No I/O in comptime; 60 s frontend
time limit (E-TIMEOUT driver).

## 6. Minimal unsafe

`unsafe fn` / `unsafe { ... }` — low-level block; `unsafe_check.ml`
requires non-empty content (**E-UNSAFE-001** for an empty block) and a
documented `// SAFETY: ...` justification. Example:
`examples/unsafe.tes`. Operations actually allowed in 1.0:
calling `unsafe fn`s; the raw pointers `*const T` of the PDF are not
exposed by the grammar (reserved).

## 7. Attributes

The lexer tokenizes `#[...]` (`%token <string> ATTR`) but **no
parser production consumes them**: the attributes `#[inline]`,
`#[deprecated]`, `#[test]`, `#[bench]` of the PDF are not implemented in
1.0 (reserved; E-ATTR-001 diagnostic planned). Documented honestly here.

## 8. Complete stdlib (1.0 target)

`backend/crates/tessel-stdlib`: runtime representations of the types
(String `{ptr, len}`, Vec `{ptr, len, cap}`, tagged Option/Result),
LLVM `tessel_str_*` helpers, to_string on i32/f32/f64. Modules resolved
on the frontend side (`resolve.ml`, stdlib_resolve): std::io (println,
read/write_image), std::fs, std::string (len/split/trim/parse/to_uppercase),
std::vec, std::option, std::result, std::math, std::time, std::tensor,
std::collections (Phase 3: HashMap/BTreeMap/HashSet/BTreeSet/VecDeque),
std::net (Phase 3: TcpListener/TcpStream/http — **http emulated**, see
spec/wasm.md and examples/async.tes), std::thread (spawn/join),
std::sync (Mutex/RwLock/Atomic/Barrier/Channel — skeleton),
std::process/env (skeleton). See spec/stdlib.md.

## 9. 1.0 tools

- `tesselc build --target=wasm32-unknown-unknown`;
- `tesselc test` (phase 4 + 5 e2e); `tesselc doc` (build/doc/);
- real **REPL** (`tesselc repl`): interactive evaluation, `:type`,
  `:shape`, `:effects`, `:run`, `:load`, `:reset`, autocompletion,
  history;
- **LSP** (`tesselc lsp --stdio`): JSON-RPC 2.0, real diagnostics,
  hover (type/shape/effect), completion, definition, formatting;
- complete `tesselc fmt`: idempotent formatter (`fmt(fmt(x)) == fmt(x)`),
  string placeholders protected;
- **tpm**: init/add/remove/build/test/publish (dry-run)/search/update
  (spec/tpm.md).

## 10. Error codes added in Phase 4 (7 real)

E-THREAD-001, E-ASYNC-001, E-ASYNC-002, E-MACRO-001, E-COMPTIME-001,
E-UNSAFE-001, E-WASM-001. The corresponding invalid programs:
`examples/invalid/bad_thread.tes`, `bad_async.tes`, `bad_send.tes`,
`bad_macro.tes`, `bad_comptime.tes`, `bad_unsafe.tes`, `bad_wasm.tes`.

## 11. Frozen spec

The composition of the frozen 1.0 spec is described in spec/tessel-1.0.md:
grammar.md v1.0, ir.md (stable tir "0.2"), async/threads/macros/comptime/
unsafe/wasm/tpm/abi/compat.md. No more breaking changes after the freeze:
the evolutions (R1-R4 of Phase 5) build on it without breaking it.
