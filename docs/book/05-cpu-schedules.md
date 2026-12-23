# Programming Tessel — Chapter 5: CPU schedules

A schedule separates the computation from the execution strategy:

```tessel
schedule matmul = CPU {
    tile: (32, 32)          # 32x32 tiling, L1 cache
    order: row_major        # iteration order
    vectorize: 8            # AVX-256: 8 f32 per vector
    parallelize: threads    # pthreads on the outer loop
    boundary: clamp         # edge policy (stencils)
}
```

What the codegen does (`backend/crates/tessel-codegen/src/schedule.rs`):

1. **tiling**: a t/i loop nest bounded by `min(t+T, end)`;
2. **order**: permutation of the nest (row_major/column_major);
3. **explicit vectorization**: `llvm.loop.vectorize.width` metadata on the inner loop;
4. **pthreads**: slices of the outermost loop, capped at 16 threads;
5. **interior/edge specialization**: the clamp is applied only at the edges;
6. **unrolling** of the literal inner loop (<= 16 iterations).

Measured results (BENCHMARKS.md): 1024x1024 matmul is 1.8x faster than naive C at -O3; blur is at parity (memory-bandwidth bound).

Schedules are also values: `let s = CPU { vectorize: 8 } |> with_vectorize(16)` (chapter 23), and kernels without a schedule receive an auto-generated, cached schedule.
