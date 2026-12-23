# Tessel Cookbook — CPU schedules

Recipes: problem -> .tes code -> explanation. Every
construct used is parsed and compiled (see spec/grammar.md).


## 1. Standard tiling

**Problem.** The default tuning.

```tessel
schedule matmul = CPU { tile: (32, 32) }
```

**Explanation.** 32x32 f32 = 4 KB: fits in L1 cache.


## 2. AVX-256 vectorization

**Problem.** Exploit AVX-256.

```tessel
schedule k = CPU { tile: (32, 32), vectorize: 8 }
```

**Explanation.** 8 f32 per vector; llvm.loop.vectorize metadata on the inner loop.


## 3. Parallelize

**Problem.** Multicore.

```tessel
schedule k = CPU { tile: (32, 32), vectorize: 8, parallelize: threads }
```

**Explanation.** pthreads over the outer-loop slices, capped at 16 threads.


## 4. Column major

**Problem.** Contiguous column accesses.

```tessel
schedule k = CPU { tile: (32, 32), order: column_major }
```

**Explanation.** Permutation of the loop nest; useful for transposed copies.


## 5. Zero padding

**Problem.** Stencil with zeroed borders.

```tessel
schedule k = CPU { tile: (32, 32), boundary: zero_pad }
```

**Explanation.** Alternative to clamp; the borders read 0.


## 6. Tile 64

**Problem.** Larger tiles.

```tessel
schedule k = CPU { tile: (64, 64), vectorize: 16 }
```

**Explanation.** 16 KB of f32: L1/L2 cache depending on the CPU; vectorize 16 = AVX-512 if available.


## 7. No parallelism

**Problem.** Force single-core.

```tessel
schedule k = CPU { tile: (32, 32), parallelize: none }
```

**Explanation.** Useful for --bench comparisons: naive vs threads.


## 8. GPU vulkan schedule

**Problem.** Target Vulkan.

```tessel
schedule blur = GPU { tile: (32, 32), shared: true, target: vulkan, boundary: clamp }
```

**Explanation.** Emits a real GLCompute SPIR-V module; shared -> Workgroup array + OpControlBarrier.


## 9. GPU cuda schedule

**Problem.** Target NVIDIA PTX.

```tessel
schedule blur = GPU { tile: (32, 32), target: cuda, boundary: clamp }
```

**Explanation.** Emits textual sm_70 PTX (.ptx).


## 10. WASM schedule

**Problem.** Target the browser.

```tessel
schedule add = WASM { tile: (16, 16), vectorize: 4, parallelize: none }
```

**Explanation.** Pure fns go to 32-bit WASM; no WASM threads in 1.0.


## 11. Declared tile

**Problem.** Reuse a tile.

```tessel
tile T32 = (32, 32)

schedule k = CPU { tile: T32, vectorize: 8 }
```

**Explanation.** The named tile declaration is factored out across schedules.


## 12. Order for matmul

**Problem.** Full Phase 1 configuration.

```tessel
schedule matmul = CPU { tile: (32, 32), order: row_major, vectorize: 8, parallelize: threads }
```

**Explanation.** This is the schedule of examples/matmul.tes, 1.8x vs naive C at -O3.
