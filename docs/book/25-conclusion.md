# Programming Tessel — Chapter 25: Conclusion and what's next

What you can do now: write indexed kernels proven at compile time, choose a schedule (or leave it to auto-scheduling), compose pipelines, manage ownership without lifetimes, manipulate algebraic effects with handlers, parallelize with safe pthreads threads, export WASM, emit SPIR-V/PTX/Metal, and package with tpm.

The four reinforcements (Phase 5) complete the superpower: **visible** (R1 explain), **credible** (R2 Perf: >= X in the type), **programmable** (R3 composable schedules), **automatic** (R4 auto-scheduling with cache).

The honest limitations of 1.0, to keep in mind: async emulated on threads, local tpm registry, emulated http, GPU limited to f32 <= 3D with no sandboxed execution, unimplemented attributes, partial monomorphization with intermediate let. All documented in spec/*.md — the project prefers an explicit `E-GPU-005` to a silently wrong result.

To contribute: CONTRIBUTING.md, rfcs/process.md, GOVERNANCE.md. The full Phases 1-5 checklist is `verify-tessel.sh` — if all 23+22 lines pass, the compiler is complete.
