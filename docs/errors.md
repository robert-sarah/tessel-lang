# The 48 Tessel error codes (Phases 1→5)

Every error: code + location (file, line, column) + cause
+ conflict (expected/found) + hint(s). Rendered by `Diagnostics.render`:

```
error[E-MATCH-001]: non-exhaustive match
--> bad_match.tes:5:3
  |
5 |     match o {
  |     ^^^^^^^^
  = covered patterns: Some(_)
  = missing: None
  = hint: add `None => ...` or `_ => ...`
```

Exact count: **48 implemented codes** (47 in the OCaml frontend
`frontend/lib/error.ml`, `phase4_check.ml` and related modules, + 1 on the
Rust backend side, `E-GPU-005`). All can be checked with
`frontend/_build/default/bin/main.exe <file.tes> --check` except
E-GPU-005 (backend, GPU codegen error).

## Phase 1 — the 10 mandatory codes

| Code | Cause / message | Example |
|---|---|---|
| E-SHAPE-001 | incompatible shapes (matmul, add …) | invalid/bad_shape.tes |
| E-TYPE-001 | incompatible types | invalid/bad_type.tes |
| E-EFFECT-001 | missing effect (IO in a pure kernel) | invalid/bad_effect.tes |
| E-OWN-001 | use after move | invalid/bad_own.tes |
| E-OWN-002 | double borrow | ownership.ml (variant of bad_own) |
| E-SCHED-001 | invalid schedule | invalid/bad_sched.tes |
| E-FILE-001 | non-.tes extension | invalid/bad_ext.tessel |
| E-IMPORT-001 | imported module not found | invalid/bad_module.tes |
| E-IMPORT-002 | extension on a module (forbidden) | resolve.ml — `mod::extend` |
| E-PARSE-001 | syntax error (invalid token, unterminated string …) | `42 @ 7` |

## Phase 2 — shape / types / effects / ownership reinforcements

| Code | Cause / message | Example |
|---|---|---|
| E-SHAPE-002 | unknown dimension (unconstrained variable) | shape.ml — free variables |
| E-TYPE-002 | missing type (annotation required) | types.ml — literal without context |
| E-TYPE-003 | invalid conversion (extended `as`) | invalid/bad_string.tes |
| E-EFFECT-002 | effect forbidden in this context | invalid/bad_effect2.tes |
| E-OWN-003 | mutable borrow during an active borrow | invalid/bad_borrow.tes |
| E-OWN-004 | move during an active borrow | invalid/bad_move.tes |
| E-SCHED-002 | missing boundary (stencil without clamp/zero_pad) | schedule_check.ml — stencil |
| E-PIPE-001 | pipeline: shape mismatch between stages | invalid/bad_pipeline_shape.tes |
| E-PIPE-002 | pipeline: effect mismatch between stages | invalid/bad_pipeline_effect.tes |
| E-MATCH-001 | non-exhaustive match | invalid/bad_match.tes |

## Phase 3 — audit reinforcements (40-code goal)

| Code | Cause / message | Example |
|---|---|---|
| E-SHAPE-003 | incompatible broadcasting between explicit shapes | invalid/bad_shape2.tes |
| E-SHAPE-004 | tensor rank > limit (6D) | invalid/bad_shape3.tes |
| E-TYPE-004 | call with a wrong number of arguments (arity) | invalid/bad_type2.tes |
| E-TYPE-005 | return incompatible with the signature | invalid/bad_ret.tes |
| E-EFFECT-003 | handler for an effect not raised in the block | invalid/bad_handler2.tes |
| E-EFFECT-004 | resumption outside a handler | invalid/bad_resume.tes |
| E-OWN-005 | double mutable borrow in a single call | invalid/bad_own2.tes |
| E-SCHED-003 | tile > problem dimensions | invalid/bad_sched2.tes |
| E-PIPE-003 | pipeline stage without an output type | invalid/bad_pipeline_out.tes |
| E-MOD-001 | module visibility violated (call to a private fn) | invalid/bad_module2.tes |
| E-MOD-002 | call cycle between modules | module_check.ml (cross recursion) |
| E-THREAD-002 | join of a non-spawned thread / double join | invalid/bad_thread2.tes |
| E-ASYNC-003 | await outside async (kernel/device) | invalid/bad_async2.tes |
| E-ATTR-001 | unknown attribute (`#[...]`) | invalid/bad_attr.tes |

## Phase 4 — threads / async / macros / comptime / unsafe / wasm / gpu / traits

| Code | Cause / message | Example |
|---|---|---|
| E-THREAD-001 | thread::spawn of an unknown fn | invalid/bad_thread.tes |
| E-ASYNC-001 | `await` outside an asynchronous context (no spawned task) | invalid/bad_async.tes |
| E-ASYNC-002 | `send` without a channel declared in the fn | invalid/bad_send.tes |
| E-MACRO-001 | macro called with an arity different from the definition | invalid/bad_macro.tes |
| E-COMPTIME-001 | impure comptime fn (compile-time evaluation impossible) | invalid/bad_comptime.tes |
| E-UNSAFE-001 | empty `unsafe` block | invalid/bad_unsafe.tes |
| E-WASM-001 | impure `! {Wasm}` fn or non-scalar types | invalid/bad_wasm.tes |
| E-HANDLER-001 | malformed handler (invalid resumption branch) | invalid/bad_handler.tes |
| E-TRAIT-001 | trait not implemented for this type | invalid/bad_trait.tes |
| E-TRAIT-002 | trait bound not satisfied | invalid/bad_trait_bound.tes |
| E-GPU-001 | GPU stencil without boundary (clamp/zero_pad required) | invalid/bad_gpu_boundary.tes |
| E-GPU-002 | shared memory limit exceeded (48 KB per block) | invalid/bad_gpu_memory.tes |

## Phase 5 — perf / conditions

| Code | Cause / message | Example |
|---|---|---|
| E-PERF-001 | Perf: >= X promise not met by the schedule (estimated < promise); conditional: also triggered by `with_vectorize` without AVX2 (`TESSEL_FORCE_NOAVX2=1`) | examples/bad_perf.tes ; examples/perf_cond.tes + `TESSEL_FORCE_NOAVX2=1` |

## Backend (Rust GPU codegen)

| Code | Cause / message | Example |
|---|---|---|
| E-GPU-005 | stencil radius > ±1 (backend limit, 3×3 window) | backend/crates/tessel-codegen/src/gpu/mod.rs |

## Notes

- E-GPU-001/002 are checked twice: at the frontend check
  (phase4_check.ml) and at the backend codegen (gpu/mod.rs, spirv.rs) — defense
  in depth.
- E-PERF-001 is conditional: it is only triggered if the target /
  machine lacks the promised vectors (real AVX2 test via
  /proc/cpuinfo, or `TESSEL_FORCE_NOAVX2=1` to force
  "no AVX2" detection).
- Attributes supported by the frontend (phase4_check.check_attrs):
  `#[test]` (becomes fn `test__<name>`), `#[cfg(...)]` (removal from the TIR
  depending on the target), `#[deprecated]` (warning), plus the attributes recognized
  by the parser (`#[name]`, `#[name(args)]`). Any attribute outside the list →
  E-ATTR-001.
