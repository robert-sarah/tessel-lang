# Programming Tessel — Chapter 24: Benchmarks and perf promises (R2)

Every scheduled kernel embeds a harness: `--test` (correctness) and `--bench` (3 runs, minimum, vs the embedded naive variant, monotonic clock_gettime).

```bash
./build/matmul --bench
# matmul [1024, 1024] : 4208.00 ms (vs 6018.00 ms naive) -> 1.43x
```

External comparison: `bench/naive_matmul.c` and `naive_blur.c` compiled at -O3, same LCG generator — results in BENCHMARKS.md (matmul 1.8x, blur at parity).

Phase 5 adds the **promise in the type** (R2):

```tessel
kernel matmul(...) -> owned Tensor<f32, [M, N]>
where M, K, N : Nat
  Perf: >= 100 GFLOPS (CPU, x86_64, AVX2)
```

- at compile time, `perf_estimator.ml` checks the default schedule against the promise (failure -> E-PERF-001 with suggested alternatives);
- `tesselc build f.tes --perf-check` measures for real and compares;
- `tesselc bench f.tes --perf-bench` performs 5 runs, median ± spread;
- conditional: `Perf: >= 100 GFLOPS (CPU) where cpu.has_avx2`;
- calibration: `build/.perf-calib.json` learns the backend's measured/theoretical ratio.
