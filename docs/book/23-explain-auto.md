# Programming Tessel — Chapter 23: explain and auto-scheduling (R1/R4)

**explain (R1)** renders every compiler decision:

```bash
tesselc explain examples/matmul.tes
# shape inference, schedule (tile 32x32: 32x32 = 1024 f32 = 4 KB L1 cache;
# vectorize 8: AVX-256; parallelize threads: 32x32 > threshold), optimizations,
# estimation (GFLOP, GB/s), rejected alternatives
tesselc explain examples/matmul.tes --why "vectorize: 8"
tesselc explain examples/matmul.tes --json      # machine-readable
tesselc explain examples/matmul.tes --diff      # vs the last compilation
```

**auto-scheduling (R4)**: kernels without a schedule receive an automatic plan — analysis (sum -> matmul, i±1 accesses -> stencil), search over tile {16,32,64,128} x vectorize {4,8,16} x threads, selection by the analytical model, cache `build/schedule-cache/<kernel>-<size>-avx2.json` (overridable via TESSEL_CACHE_DIR).

```bash
tesselc build examples/auto_matmul.tes --auto            # prints + builds
tesselc build examples/auto_matmul.tes --auto-search=10s
tesselc build examples/auto_matmul.tes --auto-profile
tesselc build examples/auto_matmul.tes --schedule-file=f.sched
```

An explicit schedule always wins over auto: the resolved R3 overrides the declarative one, which overrides the auto-generated one.
