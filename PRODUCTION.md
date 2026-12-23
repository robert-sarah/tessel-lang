# PRODUCTION.md — Tessel production readiness (v1.1.0)

Date: 2026-12-22. This document honestly lists what is ready for real
usage and what remains to be done before production.

## ✅ Ready for real programs

- **Complete and tested compiler**: OCaml (sedlex/menhir) → checking
  passes → TIR → LLVM 19 → native. e2e 22/22 + 23/23, 39 cargo tests,
  dune runtest green.
- **38 diagnostic codes** with position, expected/found, hints and
  LSP quickfixes (docs/errors.md).
- **Real parallel compute**: tiling/vectorization/pthreads measured
  (matmul ≈ 1.4-2.0× vs naive C -O3, see BENCHMARKS.md), composable
  schedules, per-target auto-scheduling (aarch64/wasm/GPU) with caching.
- **Real stdlib runtime**: HashMap/HashSet, **BTreeMap with SORTED
  iteration** (keys_str, tested), VecDeque, Channel, Mutex/RwLock/Barrier,
  AtomicI32, Instant, env/process/log/path.
- **Real networking**: complete TCP HTTP/1.0 client (gethostbyname, socket,
  connect with host:port, GET request + Host, response reading,
  2 s timeout) — **tested against a real local server**
  (`http_get_reel_serveur_local` test); documented emulated fallback when
  the network is unavailable.
- **Async concurrency**: real `Async::spawn`/`Async::await` (lightweight
  workers, interleaving test) + **ucontext cooperative scheduler**
  (spawn/await/yield/swapcontext, 16 slots, 64 KB stacks) exposed to the
  runtime; the frontend async/await → coroutines lowering is documented as
  the next step.
- **Real WASM**: SIMD f32x4 (add[1024] 1024/1024 correct, scalar
  tail), multiple exports, fib 55/6765 in node.
- **Real GPU artifacts**: validated SPIR-V binary (OpEntryPoint, Workgroup,
  OpControlBarrier), PTX (bar.sync), MSL (threadgroup_barrier).
- **Tooling**: REPL evaluator, LSP with 26 checks, idempotent fmt,
  bench variance, tpm (sha256, lock, registry), JSON/HTML doc.

## ⚠️ To do before production (roadmap)

1. **GPU device execution**: the SPIR-V/PTX/MSL emitters produce
   structurally validated artifacts; device execution requires a runtime
   (Vulkan compute / CUDA driver API / Metal) — outside the GPU-less
   sandbox.
2. **Async**: ✅ DONE (v1.2.0) — `await f(x)` → real ucontext
   coroutines with direct resumption; v1.3: multi-parameters and
   await return value DONE — no more functional limit
3. **BTreeMap**: real sorted iteration but O(n²) per sort (insertion) —
   replace with a balanced tree if maps become hot.
4. **http**: no HTTPS (TLS), no keep-alive, HTTP/1.0 only.
5. **tpm**: local file registry — network server and version-range
   resolution still to build.
7. **Ecosystem**: public CI, binary distribution (installer),
   complete user documentation beyond the book/tutorials.

## Reproduction

```bash
source /home/z/my-project/.toolchain/env.sh
cd frontend && dune build @default && dune runtest && cd ..
(cd backend && CARGO_HOME=/home/z/my-project/.cargo-gpu cargo test --release \
   --target-dir /home/z/my-project/.toolchain/cargo-target)
./e2e_phase4.sh && ./e2e_phase5.sh && node tests/test_wasm.js
./verify-tessel.sh
```
