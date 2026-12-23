# Tessel

[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)
[![CI](https://img.shields.io/badge/CI-dune%20%2B%20cargo%20%2B%20e2e-brightgreen)](.github/workflows/ci.yml)
[![OCaml](https://img.shields.io/badge/frontend-OCaml%205.3-orange)](frontend/)
[![Rust](https://img.shields.io/badge/backend-Rust%20%2B%20LLVM%2019-dea584)](backend/)

Tessel is a **kernels-first** programming language: the heart of your code is a
`kernel` (tensor math with shapes checked at compile time, `Tensor<f32, [M, K]>`),
and **optimization lives separately from the code** in declarative
`schedules` (`tile`, `order`, `vectorize`, `parallelize`, `shared`,
`boundary`). Schedules are first-class composable values
(`CPU.default() |> with_vectorize(16)`, `fn run_with(sched: Schedule)`).

Around kernels, the language offers:

- **algebraic effects** with static tracking (`fn ... ! {IO}`) and
  **first-class handling** (`effect Log { ... }` + `handle ... with { Log => ... } in
  { ... }`, with `resume` / `abort`);
- **traits** with static dispatch via monomorphization
  (`impl Shape for Circle` → `Circle__area`);
- inline **modules** and imports (`import "./math.tes" as math`,
  `use math::add`, `pub fn`, `mod internal { ... }`);
- three real **GPU** targets: SPIR-V binary (Vulkan), PTX (CUDA) and
  Metal Shading Language;
- a **WASM** target with SIMD (`f32x4`);
- threads (`std::thread`), `async/await` coroutines (ucontext), comptime,
  macros, `unsafe`, and a performance-promise tool
  (`Perf: >= X` → E-PERF-001).

## A taste of Tessel (examples/matmul.tes)

```tessel
kernel matmul(
    A: borrow Tensor<f32, [M, K]>,
    B: borrow Tensor<f32, [K, N]>,
) -> owned Tensor<f32, [M, N]>
where M, K, N: Nat
{
    out[i, j] = sum(A[i, k] * B[k, j] for k in 0..K)
}

schedule matmul = CPU {
    tile: (32, 32)
    order: row_major
    vectorize: 8
    parallelize: threads
}
```

`out[i, j] = sum(... for k in 0..K)` is the only line that describes the
computation: the codegen emits the vectorized/tiled code from the schedule.
On 1024x1024 matmul, the generated binary measures ≈ 1.4–2.0× the naive
C -O3 baseline (see BENCHMARKS.md).

## Why Tessel?

Today you choose between writing tensor math by hand, embedding a heavy
runtime, or annotating loops with pragmas. Tessel makes the hot loop a
first-class `kernel` whose **shapes are checked at compile time**, and moves
all tuning into a **separate, composable schedule** — the same kernel source
runs scalar, vectorized (AVX-256/512), tiled with shared memory, or
multi-threaded without touching a single line of the math. The compiler is a
small, readable stack you can actually study: a 25-chapter book, per-phase
specs, and ~120 tests with honest benchmarking (naive C baselines in `bench/`).

## Build

Requires the local toolchain (OCaml 5.3 + dune, Rust + inkwell/LLVM 19,
llc/clang 19):

```sh
cd frontend && dune build @default && cd ..
cd backend && cargo build --release && cd ..
./tools/tesselc build examples/matmul.tes   # -> build/matmul (+ .tir/.ll)
./build/matmul --test                        # kernel test harness
```

The `build` pipeline: OCaml frontend (sedlex + menhir → passes → `.tir`)
→ Rust backend (inkwell: `.tir` → LLVM IR) → `llc -O3` + `clang -O3`.

## CLI — `./tools/tesselc`

Python driver (see the header of `tools/tesselc`):

| Command | Purpose |
|---|---|
| `build file.tes [-o out] [--target=vulkan\|spirv\|cuda\|ptx\|metal]` | compile (`.spv`/`.ptx`/`.metal` artifact for GPU targets); Phase 5 flags: `--auto`, `--auto-search`, `--auto-profile`, `--schedule-file`, `--perf-check`, `--perf-bench` |
| `check file.tes` | frontend checks only (exit code + diagnostics) |
| `ir file.tes` | print the generated `.tir` |
| `bench file.tes` | N runs, mean/min/max/σ + variance %; `--target=vulkan` → GPU artifact + wall-clock measurement honestly labeled "emulated" |
| `run file.tes [args]` | compile then run directly |
| `fmt file.tes [--check] [--config=…]` | idempotent formatter |
| `schedule file.tes [--target=cpu\|gpu\|vulkan\|cuda\|metal\|spirv]` | print the effective schedule of the `.tir`; GPU target required if `--target` is a GPU one |
| `explain file.tes [--why/--json/--diff]` | explain the compiler's decisions (performance, effects) |
| `test` | run `e2e_phase4.sh` + `e2e_phase5.sh` (22/22 and 23/23 PASS) |
| `doc [--json|--html]` | per-example documentation |
| `repl` | real evaluator (`:check :run :type :shape :effects :load :reset :help`) |
| `lsp` | JSON-RPC 2.0 server (diagnostics, hover, completion, definition, rename, references, inlayHint, codeAction) |
| `tpm <init|add|build|test|publish|search|update|remove>` | package manager (JSON registry, sha256, Tessel.lock) |

## Repository layout

```
frontend/      OCaml compiler (sedlex/menhir → passes → .tir)
  lib/         lexer, parser, resolve, types, effects, phase3_lower,
               phase4_check, module_check, schedules (compose/infer/check),
               comptime_eval, macro_expand, emit_ir, perf
backend/       Rust crates: tessel-ir (.tir parser), tessel-schedule,
               tessel-codegen (llvm.rs, kernel.rs, stdlib.rs, wasm.rs,
               gpu/{spirv,ptx,metal}.rs), tessel-cli
tools/tesselc  CLI driver (build/check/ir/bench/…/lsp/tpm)
examples/      ~35 .tes examples + examples/invalid/ (38 error codes)
spec/          phase specs (phase1..5, grammar, ir, stdlib, effects…)
docs/          25-chapter book, errors.md, tutorials, cookbook
bench/         naive C baselines (naive_matmul.c, naive_blur.c)
e2e_phase4.sh  e2e_phase5.sh  end-to-end tests for phases 4 and 5
```

Status: Phases 1→5 complete (STATUS.md) — `dune runtest` OK, 72/72 Rust
tests, 11/11 + 22/22 + 23/23 e2e, 9/9 Node WASM tests.

## Documentation

- **Book** — 25 chapters, from installing to GPU schedules:
  [docs/book/01-introduction.md](docs/book/01-introduction.md) → `25-conclusion.md`
- **Tutorials** (20) — [docs/tutorials/](docs/tutorials/),
  **Cookbook** (12 recipes) — [docs/cookbook/](docs/cookbook/)
- **Error codes** — [docs/errors.md](docs/errors.md) (E-SHAPE-001, E-PERF-001, …)
- **Specs** — [spec/](spec/) (grammar, IR, ABI, effects, GPU, phases 1→5)
- **Benchmark methodology & results** — [BENCHMARKS.md](BENCHMARKS.md)

## Roadmap

- [x] Phases 1–5: kernels + schedules, effects/traits/modules, GPU (SPIR-V/PTX/Metal), WASM SIMD, perf promises, auto schedules, tpm/LSP/REPL
- [ ] GPU codegen beyond the driver path (real device runtimes: Vulkan/CUDA/Metal)
- [ ] Autotuning cache sharing (`build/.perf-calib.json` → project-level profiles)
- [ ] Incremental compilation + build artifacts caching in `tpm`
- [ ] Editor integrations (VS Code extension over the built-in LSP)
