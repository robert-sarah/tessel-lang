# Tessel 1.0 — the frozen spec

Tessel 1.0 is the freeze milestone (Phase 4/5). This spec describes the language
as it is actually implemented and fixes the evolutions forbidden in
1.0.x. Constituent files: spec/grammar.md (EBNF v1.0), spec/ir.md
(frozen tir "0.2"), spec/architecture.md, spec/phase1..4.md, spec/abi.md,
spec/compat.md, spec/threads.md, spec/async.md, spec/macros.md,
spec/comptime.md, spec/unsafe.md, spec/wasm.md, spec/tpm.md,
spec/gpu.md, spec/effects.md, spec/traits.md, spec/modules.md,
spec/stdlib.md.

## 1. The language in a nutshell

Tessel is a parallel-compute DSL: kernels are written like
loops, schedules decide how to execute them, and shapes are
proven at compile time.

```tessel
kernel matmul(
    A: borrow Tensor<f32, [M, K]>,
    B: borrow Tensor<f32, [K, N]>,
) -> owned Tensor<f32, [M, N]>
where M, K, N : Nat
{
    out[i, j] = sum(A[i, k] * B[k, j] for k in 0..K)
}

schedule matmul = CPU { tile: (32, 32), vectorize: 8, parallelize: threads }
```

Around the kernels: general v0.2 fns (match, while/for, structs,
enums, traits, algebraic effects with handlers, modules, String/Vec/
Option/Result), native pthread threads, WASM for pure fns,
macros/comptime for compile-time metaprogramming, minimal `unsafe`,
tpm for packages.

## 2. Frozen semantics

### Ownership
- `borrow T` read-only, `owned T` transfer, `mut T` explicit
  mutation, explicit `clone`;
- E-OWN-001 use-after-move, E-OWN-002 double borrow, E-OWN-003 mutable
  borrow during a borrow, E-OWN-004 move during a borrow;
- never explicit lifetimes, never Rc/Arc in 1.0.

### Shapes
- named dimensions via `where H, W : Nat`, unification at
  compile time (shape.ml): `matmul([3,4],[4,5]) -> [3,5]`,
  `[3,4]×[7,5]` → E-SHAPE-001; pipelines verify the chaining
  (E-PIPE-001) and the effects (E-PIPE-002).

### Effects
- mandatory-explicit `! { ... }` clause: Pure, Panic, IO, Alloc, FS,
  Random, Timeout, Net (emulated), GPU, Threads/thread, Async, Wasm,
  Fail<E>, custom effects `effect Log { ... }`;
- algebraic effects: `handle expr with { Eff => fn(args, resume) {...} }
  in { ... }`, `resume(v)` / `abort(v)` in tail position (resumption
  tail), static desugaring into `Effect__op` fns, exemption of the caller
  covered; E-EFFECT-001 (missing), E-EFFECT-002 (forbidden),
  E-HANDLER-001 (invalid handler).

### Scheduling
- fields: tile, order (row_major/column_major), vectorize,
  parallelize (threads/none), target (CPU/vulkan/cuda/metal/WASM),
  boundary (clamp/zero_pad), shared, memory;
- composable schedules (R3): `CPU.default() |> with_vectorize(16)`,
  `compose`, `fallback`, `handle kernel(...) with s in {...}`;
- auto-scheduling (R4): kernels without a schedule → search over
  tile×vectorize×threads + cache `build/schedule-cache/*.json`;
- perf promises (R2): `Perf: >= 100 GFLOPS (CPU, x86_64, AVX2)`
  verified at compile time (E-PERF-001) and measurable
  (`--perf-check`, `--perf-bench`, calibration `build/.perf-calib.json`).

## 3. Guarantees

- **Shape-safe**: no execution of a kernel with incompatible shapes;
- **race-free by construction**: threads receive copies/read pointers,
  ownership forbids leaking a movable tensor;
- **effect-safe**: no undeclared effect (the caller of an operation covered
  by a handler is statically exempted);
- **0 crashes / 0 leaks / 0 UB** on the test suite (valgrind/ASAN/Miri,
  verification criterion).

## 4. Error codes — frozen version

The format is frozen: code + location + cause + conflict + hints
(`Diagnostics.render`). The numbers are final in 1.0.x. The
**actually implemented and documented** list (source: grep of the frontend +
backend gpu, docs/errors.md) — **35 codes**:

- Shapes (2): E-SHAPE-001, E-SHAPE-002;
- Types (3): E-TYPE-001, E-TYPE-002, E-TYPE-003;
- Effects (2): E-EFFECT-001, E-EFFECT-002;
- Ownership (4): E-OWN-001, E-OWN-002, E-OWN-003, E-OWN-004;
- Schedules (2): E-SCHED-001, E-SCHED-002;
- Pipelines (2): E-PIPE-001, E-PIPE-002;
- File/imports/syntax (4): E-FILE-001, E-IMPORT-001, E-IMPORT-002,
  E-PARSE-001;
- Match (1): E-MATCH-001;
- Phase 3 (7): E-HANDLER-001, E-TRAIT-001, E-TRAIT-002, E-MOD-001
  (reserved, partial module_check), E-GPU-001, E-GPU-002, E-GPU-005
  (GPU body outside the f32 ≤ 3D scope);
- Phase 4 (7): E-THREAD-001, E-ASYNC-001, E-ASYNC-002, E-MACRO-001,
  E-COMPTIME-001, E-UNSAFE-001, E-WASM-001;
- Phase 5 (1): E-PERF-001.

Honest note: the Phase 4 PDF announces 40 codes; docs/errors.md
documents 28 today and the compiler emits 35 (the 5 missing are
reserved for the attributes E-ATTR-001, driver-side timeout E-TIMEOUT,
and not-yet-emitted diagnostics). No code will be renumbered: the
free slots (E-SHAPE-003…, E-GPU-003/004…) are reserved.

## 5. Frozen 1.0 tools

`tesselc build|check|ir|bench|run|fmt|schedule|explain|test|doc|repl|lsp|tpm`
(+ `--auto*`, `--perf-*`, `--why/--json/--diff`, `--target=...`);
frontends `tesselc-frontend` (OCaml) and `tesselc-backend` (Rust/inkwell);
`validate_spirv.py`; `verify-tessel.sh` (Phases 1→5 checklist).

## 6. Evolutions forbidden in 1.0.x

- Any modification of spec/grammar.md v1.0 (new keyword, new
  expression form);
- any change to the tir format (version, field order, removal
  of a form);
- re-semantization of ownership, effects, or the schedule model;
- renumbering or removal of error codes;
- change of the C ABI (symbols `tessel_kernel_*`, `tessel_naive_*`,
  `tessel_user_main`, threads buffer `[value, tag]`);
- change of the Tessel.toml / Tessel.lock schema.

Allowed (patch): bug fixes, new hints, new optimization passes
**below** the tir, message improvements without changing the codes,
adding real implementations behind emulated behaviors **without**
changing the observable semantics.

## 7. Documented emulated behaviors (frozen as such)

Cooperative async emulated on threads (spec/async.md); local tpm registry
(spec/tpm.md); emulated http (spec/stdlib.md); real GPU artifacts in
the f32 ≤ 3D scope (spec/gpu.md). Replacing them is a major
evolution, not a 1.0.x patch.
