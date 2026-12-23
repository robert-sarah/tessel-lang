# Backend status — updated

## Phase 1: DONE AND VALIDATED

- `cargo build --release -p tessel-cli`: OK (inkwell 0.11 / LLVM 19.1.7,
  dynamic linking, `LLVM_LINK_SHARED=1`).
- e2e tests: `bash tests/e2e.sh` → **E2E: ALL OK** (all 8 end-criterion
  commands: 6 invalid → correct codes; matmul and blur compile, run and
  pass --test at all 3 sizes).
- Benchmarks: `bench/run_suite.sh` — matmul 1024² ≈ 1.8× faster than
  naive -O3 C; blur 1024²×3 on par (2.0 vs 1.96 ms). Details and
  optimizations: see BENCHMARKS.md.
- Key fixes made: restored corrupted strings, inkwell 0.11 adaptation
  (fallible builder, build_store(ptr, val), fn_type via
  BasicMetadataTypeEnum), .tir parser (brackets, version string, dims
  `[M K]`), sum bounds in i64, interior/boundary clamp (specialization),
  allocas hoisted to entry, pthread_join by value, variadic printf,
  unrolling of small literal loops.

## Phase 2: compiler core IMPLEMENTED AND VALIDATED (13/14 e2e)

### Working end to end
- **OCaml frontend v0.2**: full grammar (pipeline, struct, enum, match,
  while/loop/for-in, let mut, String/Vec/Option/Result, char, ?, bitwise
  operators, **, methods, String::from, std::), extended typechecker
  (ty_of_val over full `t`, std methods, extended `as` conversions
  E-TYPE-003), pipeline_check (E-PIPE-001/002 + synthesized effects),
  match_check (E-MATCH-001), fn ownership (E-OWN-003/004), fn effects
  (E-EFFECT-001), desugaring of "{v}" interpolation.
- **Rust backend v0.2**: .tir v0.2 parsing (typed fns + pipelines),
  codegen for imperative fns (String {ptr,len}, Vec, Result {tag,payload},
  match, if, for-in), LLVM runtime helpers (tessel_str_upper,
  tessel_str_cat, tessel_str_split, tessel_f32_str), pipeline codegen
  (stage chaining, per-stage naive fallback).
- **Measured results**: `string_ops` → "HELLO WORLD / hello / world";
  `result_demo` → "result: 5.0"; the 6 bad_*.tes → their 6 new error
  codes with hints; `tesselc run` and `tesselc fmt` ✔.
- Tests: `bash tests/e2e_phase2.sh` → 13 ok / 1 pending.
- Phase 1 intact: `bash tests/e2e.sh` → E2E: ALL OK.

### Pending (1 item)
- `pipeline --test`: stage chaining is generated but the harness crashes
  (malloc corruption on intermediate buffers) — stage calls must allocate
  buffers according to each stage's output types (f32 [H,W] vs u8 [H,W,3]);
  targeted fix in crates/tessel-codegen/src/user.rs::emit_pipeline_main.

## Phase 3 — algebraic effects + traits + modules + GPU (session in progress)

### PDF CRITERIA VALIDATED (measured, real runs)
- `effects.tes` → **[LOG] hello Tessel** ✓ (exact criterion)
- `retry.tes` → **retry 1 / giving up / error: timeout** ✓ (exact criterion)
- `pipeline --test` → **edge_detect [8,8] : OK / [1024,1024] : OK** ✓ (f32 ×4 buffer fix validated)

### What works (backend tessel-codegen up to date)
- Frontend v0.3: full grammar (trait/impl/mod/pub/effect/handle/use/
  structs/EStructLit/EField/generic bounds/collections/GPU schedules).
- Lowering: handlers → Effect__op fns (resume/abort → return, recursive);
  static dispatch; monomorphization (print_area__Circle etc.); implicit
  returns; env.fns re-injected.
- Backend: tir v0.3 (structs, owned/borrow unwrapped, u32→I32); direct
  scalar returns (i32/f64) vs sret (complex); caller_sret convention
  (flag defined, to be enabled at the 2 `if tir.ret.is_some()` sites,
  ~lines 744/792 of user.rs — LAST STEP in progress); generic
  comparisons + arith; to_string Int/Flt; 24-byte sret copy; layout
  Result<String> ptr@8 len@16 (overlap fix); if with Return in branches
  (no br after ret); parse (return expr) + empty ().
- Link via gcc (clang absent).

### PHASE 4 (in progress, Dec 20 session)
- Frontend: macro_expand.ml ✓ written (hygienic expansion + bind_result
  + stringify), comptime_eval.ml ✓ written (int interpreter, recursive
  fib, run_consts + substitution of consts in fn bodies).
- Lexer/Parser: macro/comptime/unsafe tokens + MACRO/COMPTIME fn/UNSAFE
  fn/const comptime/closure OROR/SUnsafe (unsafe block)/EStringify
  ("stringify(") rules. const_decl: ccomptime field ✓; fn: fcomptime
  field ✓ (initialized everywhere: parser, resolve, phase3_lower).
- Lowering: thread::spawn(|| f(args)) -> tessel_thread_spawn f args;
  thread::join -> tessel_thread_join; panic -> tessel_panic.
- Compilation: ~95% — a few non-exhaustive clauses remain (warning 8) in
  types.ml: ty_of_expr ~line 876 direct `ret void` added ✓ but the
  non-exhaustive SUnsafe comes from ANOTHER stmt match in types.ml (site
  to locate via grep '| SReturn' outside check_val_stmt); emit_ir/tests
  OK. After: dune build → test examples/macros.tes (min: 10),
  comptime.tes (FIB_20 = 6765), threads.tes (r1/r2 via pthread),
  unsafe.tes (42).
- Backend: caller_sret enabled ✓ but the internal__helper call still
  passes an sret (see below) — the compute fn returns void inside a
  fn i32.
- Next Phase 4: examples/wasm.tes + WASM codegen (simple WAT/binary for
  kernel add + Node execution), phase4_check.ml (E-MACRO-001,
  E-COMPTIME-001, E-UNSAFE-001, E-WASM-001), e2e_phase4.sh, tpm/lsp/repl/
  fmt (stubs), docs spec/async.md etc.

### Immediate remainder (resume HERE)
1. caller_sret ENABLED (2 sites user.rs ~744/796), backend compiles ✓.
   Remaining GLITCH: in modules.ll, `call i32 @internal__helper(ptr %sret)`
   still passes a caller-allocated sret although internal__helper returns
   i32 directly → caller_sret wrongly true OR the called tir differs.
   Debug: TESSEL_DEBUG in the generic call at user.rs:744 prints the name
   + tir.ret. Fixed → ./modules = 3 / 42; ./traits = area 78.5 / 12.0.
2. GPU driver --target=vulkan (log [1/4..4/4], SPIR-V via llc) — not wired.
3. phase3_check.ml (E-HANDLER-001, E-TRAIT-001/002, E-GPU-002) — not written.
4. tests/e2e_phase3.sh: re-run after 1-3.

### Environment rebuilt after recycle (Dec 20)
- crates.io 403: $CARGO_HOME/config.toml → [source.vendored]
  directory = registry/src/index.crates.io-1949cf8c6b5b557f with
  regenerated .cargo-checksum.json (package = sha256 of the .crate,
  files = real sha256s). Crates re-extracted from registry/cache/*.crate
  (static.crates.io reachable if needed).
- llvm-19 reinstalled: apt-get download llvm-19 llvm-19-dev libllvm19 →
  dpkg -x into .toolchain/root; symlinks: lib/libLLVM-19.so.1 →
  libLLVM.so.19.1; build: LLVM_SYS_191_PREFIX + LLVM_LINK_SHARED=1 +
  llvm-config on PATH.

## Phase 3 details (session log)

### Working (measured, e2e_phase3.sh: 4/12 ok, rest wired)
- **Frontend v0.3 full grammar**: trait/impl/mod/pub/effect/
  handle...with{...}in{...}/use/schedule closures (CPU { tile: ... })/
  struct literals/fields/generics with bounds/collections
  (HashMap, BTreeMap, HashSet, BTreeSet, VecDeque, Path, Duration,
  Instant, Channel)/effect operators Effect::op.
- **Lowering phase3_lower.ml**: handlers -> Effect__op fns with
  resume/abort -> return; EOpCall -> handler call; static trait dispatch
  (Type__method); monomorphization of generic fns
  (print_area<T:Shape> -> print_area__Circle); fields -> typed EGetField;
  inline modules -> mangled names (internal__helper); imports collected
  in env.items (imported fns are compiled).
- **Measured results**: effects.tes and retry.tes emit .tir v0.3 with
  desugared handlers; the 5 examples + modules.tes pass the frontend;
  bad_effect → E-EFFECT, bad_gpu_boundary → E-GPU-001 (missing boundary),
  bad_module → E-MOD/IMPORT.
- **Backend**: .tir v0.3 (structs, GPU schedule, version 0.3) parsed;
  struct codegen (StructLit -> uniform f64 alloca, getfield -> load);
  trait methods = ordinary mangled fns (static dispatch ✓).

### Remaining (resume from this file, in order)
1. traits.tes: parsing `print_area(&c)` (ERef as generic call argument)
   — error at traits.tes:34; temporarily use `borrow c` or fix the
   ident_suffix/EOpCall production.
2. modules.tes: lowering rewrites internal::helper → internal__helper
   correctly (debug [lower]: true) but Effects still raises E-EFFECT-002
   — check the Effects.run / hoist_mod order (imported math.tes).
3. GPU: wire `tesselc build --target=vulkan` (driver [1/4..4/4], SPIR-V
   via llc -march=spirv64 if available, else documented CPU fallback)
   + E-GPU-002 (shared memory > 48 KiB).
4. bad_handler (E-HANDLER-001), bad_trait (E-TRAIT-001/002): write
   phase3_check.ml (module planned, not yet coded).
5. CPU benchmarks matmul/blur unchanged (Phase 1 ✓).

### Build requirements
- LLVM 19 with dynamic linking (`LLVM_SYS_191_PREFIX` + `LLVM_LINK_SHARED=1`).
- Rust (inkwell 0.11 pins llvm-sys 191).
- OCaml + dune for the frontend (menhir, sedlex).
