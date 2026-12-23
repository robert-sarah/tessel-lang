# Tessel — Real architecture (Phases 1→5)

This document describes the pipeline **as it is implemented** in this repo,
not as the spec PDFs originally described it. Sources:
`frontend/bin/main.ml` (real pass order), `frontend/lib/*.ml`,
`backend/crates/*/src/*.rs`, `tools/tesselc` (Python driver).

## 1. Overview

```
prog.tes
  │  [1/3] OCaml frontend  — tesselc-frontend (dune, menhir + sedlex)
  ▼
prog.tir                     — versioned S-expressions ("0.2")
  │  [2/3] Rust backend      — tesselc-backend (inkwell)
  ▼
prog.ll                      — LLVM IR
  │  [3/3] llc -O3 + clang -O3 -no-pie -lm
  ▼
x86_64 native binary (embedded --test / --bench)
```

Not a single line of C++ in the project: LLVM is called from Rust via
inkwell (the `llvm-sys`/`inkwell` crates), and from the command line via
`llc`/`clang` (LLVM 19).

## 2. OCaml frontend pipeline (`frontend/`)

Exact order chained by `frontend/bin/main.ml` (`compile`), with the
modules of `frontend/lib/`:

1. **lexing** — `lexer.ml` (sedlex); prior UTF-8 normalization of the
   source (`≥` → `>=`, see STATUS);
2. **parsing** — `parser.mly` (menhir) → AST (`ast.ml`);
3. **macro_expand.ml** — macro expansion by substitution (arity
   checked, E-MACRO-001);
4. **comptime_eval.ml** — evaluation of `const x = comptime f(...)` at
   compile time (purity required, E-COMPTIME-001);
5. **resolve.ml** — name resolution, imports, `use`, stdlib `std::*`;
6. **shape.ml** — unification of dimensions (`where`, `sum` bounds);
7. **types.ml** — bidirectional typechecker, promotions (u8/i32…),
   adaptive literals;
8. **pipeline_check.ml** — shapes/effects of `|>` pipelines (E-PIPE-001/002);
9. **match_check.ml** — match exhaustiveness (E-MATCH-001);
10. **phase4_check.ml** — threads (E-THREAD-001), async (E-ASYNC-001/002),
    unsafe (E-UNSAFE-001), wasm (E-WASM-001), traits/modules/handlers
    (E-TRAIT-001/002, E-HANDLER-001, E-GPU-001/002);
11. schedules: `--schedule-file` → `schedule_value.ml`; R3:
    `schedule_infer.ml` (resolution of `handle k(...) with s in {...}`),
    `schedule_compose.ml` (the right schedule overrides the left), dedup
    (a single schedule per kernel);
12. **auto_schedule.ml** (R4) — kernel analysis (sum → matmul,
    i±1 → stencil), tile×vectorize×threads search, analytical model,
    JSON cache `build/schedule-cache/<kernel>-<size>-avx2.json`;
13. **phase3_lower.ml** — monomorphization per call site
    (`print_area__Circle`), hoisting of impl methods
    (`Circle__area`), module mangling (`internal__helper`),
    handler desugaring into `Effect__op` fns;
14. **effects.ml** — effect tracking (caller exemption when
    the effect is covered by a handler);
15. **ownership.ml** — use-after-move (E-OWN-001), double borrow
    (E-OWN-002), borrow during a borrow (E-OWN-003), move during a
    borrow (E-OWN-004);
16. **schedule_check.ml** — schedule validation (mandatory boundary
    for stencils, known target, E-SCHED-001/002);
17. **perf_check.ml** (R2) — verification of `Perf: >= X` promises
    via `perf_estimator.ml` (analytical model calibrated by
    `build/.perf-calib.json`), failure → E-PERF-001 with alternatives;
18. **explain.ml** (R1, optional) — text/JSON explanation of decisions
    (`explain_format.ml`, `explain_reasons.ml`, `explain_diff.ml`);
19. stripping of schedule values (pure compile-time) then
    **emit_ir.ml** → `.tir`.

Frontend tools: `tesselc-frontend file.tes -o file.tir | --check`; the
`tools/tesselc` driver chains the rest.

## 3. The .tir format

Versioned S-expressions — the stable version is `"0.2"` (backward
compatible with v0.1); see spec/ir.md for the complete form reference.
Round-trip parse → emit → parse tested on the OCaml and Rust sides.

## 4. Rust backend (`backend/crates/`)

| Crate | Role |
|---|---|
| `tessel-ir` | .tir parsing (`parser.rs`), typed internal IR (`ast.rs`, `types.rs`), emitter (`emit.rs`) |
| `tessel-schedule` | plan application: `tile.rs`, `order.rs`, `vectorize.rs` |
| `tessel-codegen` | LLVM IR via inkwell (`llvm.rs`), kernel codegen (`kernel.rs`), schedules (`schedule.rs`), v0.2 fns (`user.rs`), WASM (`wasm.rs`), GPU (`gpu/{mod,spirv,ptx,metal}.rs`) |
| `tessel-stdlib` | runtime representations (String/Vec/Option/Result), LLVM helpers |
| `tessel-cli` | `tesselc-backend` binary: `build file.tir -o file.ll` + `gpu` mode |

The codegen applies the schedule: tiling (t/i nest bounded by
`min(t+T, end)`), row/column_major ordering,
`llvm.loop.vectorize.width/enable` metadata on the inner loop, pthread
parallelization over slices of the outer loop (cap 16), interior/edge
specialization (clamp only on the edges), unrolling of the literal inner
loop (≤ 16 iterations). Each scheduled kernel produces three
symbols: `tessel_kernel_<name>_range` (tiled), `tessel_naive_<name>`
(reference), and the harness `main` that calls `tessel_user_main` when the
program defines a `fn main`.

### GPU target (backend `gpu`)

`tesselc build f.tes --target=vulkan|cuda|metal` switches the backend to
GPU mode: the plan is extracted from the .tir (kernel + GPU schedule) and the
target emits its artifact — `spirv.rs` (real binary SPIR-V 1.0 module:
OpEntryPoint GLCompute, LocalSize from the schedule, decorations, OpControlBarrier
if `shared`), `ptx.rs` (`.visible .entry`, PTX sm_70 text),
`metal.rs` (MSL `kernel void ... [[buffer(0)]]`). Real scope: f32 tensor
kernels ≤ 3D, arithmetic body over tensor accesses, ±1 stencil;
beyond → E-GPU-005. Structural validation: `backend/tests/validate_spirv.py`.

### WASM target

`wasm.rs` emits 32-bit WebAssembly directly from the tir (without LLVM)
for the `! {Wasm}` fns: i32/f32/f64/bool/u8, arithmetic, comparisons,
if in value position, while, `as` casts, recursive calls. Node test:
`build/test_wasm.js`.

## 5. Driver and tools (`tools/tesselc`, Python)

`tools/tesselc` orchestrates frontend + backend + llc + clang and provides:

- `build|check|ir|bench|run|fmt|schedule|explain` (+ Phase 5 flags:
  `--auto`, `--auto-search=Ns`, `--auto-profile`, `--schedule-file`,
  `--perf-check`, `--perf-bench`, `--why`, `--json`, `--diff`,
  `--target=vulkan|cuda|metal|wasm32-unknown-unknown`);
- `repl` — real evaluator (compiles + executes each expression),
  `:type`, `:shape`, `:effects`, `:run`, `:load`, `:reset`;
- `lsp` — JSON-RPC 2.0 server over stdio: real diagnostics via the
  frontend, hover (type/shape/effect), completion, definition,
  formatting;
- `doc` — generated reference in `build/doc/`;
- `test` — runs `e2e_phase4.sh` + `e2e_phase5.sh`;
- `tpm` — package manager: `init|add|remove|build|test|publish|search|update`,
  manifest `Tessel.toml`, lock `Tessel.lock`, persistent local JSON registry
  (seeded with `tessel-json`, `tessel-math`), tarballs signed sha256.

## 6. What is emulated / minimal (documented honestly)

- **async**: cooperative emulated on the threads runtime (`thread::spawn` +
  `join`), no scheduler or non-blocking I/O (spec/async.md);
- **tpm**: local registry, publish as a dry-run outside the networked sandbox
  (spec/tpm.md);
- **GPU**: real artifacts (SPIR-V/PTX/MSL) but scope of f32 kernels
  ≤ 3D, no GPU execution in the sandbox (structural validation);
- **REPL/LSP**: real but based on frontend invocations at
  each interaction.

## 7. Tests

- frontend: `cd frontend && dune runtest` (5 suites: lexer, parser,
  shape, types, emit_ir);
- backend: `cd backend && cargo test`;
- end-to-end: `./e2e_phase4.sh` (22/22), `./e2e_phase5.sh` (23/23),
  `./verify-tessel.sh` (complete Phases 1→5 checklist →
  `build/verify-result.log`).
