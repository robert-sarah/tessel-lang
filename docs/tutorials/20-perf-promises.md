# Tutorial 20 — Performance promises (R2)

Add `Perf: >= 100 GFLOPS (CPU, x86_64, AVX2)` to the kernel's where clause. Compilation: perf_estimator checks it (otherwise E-PERF-001 + alternatives). Measurement: `tesselc build f.tes --perf-check`, `tesselc bench f.tes --perf-bench` (5 runs, median). Conditional: `where cpu.has_avx2`.
