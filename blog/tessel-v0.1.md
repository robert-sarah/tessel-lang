# Tessel v0.1: parallel compute is written like a loop

*Technical article — v0.1 announcement (Phase 2 of the Tessel plan).*

## Why a new language?

Writing fast parallel code today means choosing between two dead ends:
libraries (cuBLAS, OpenBLAS) are fast but frozen — as soon as your
computation leaves the catalog, you fall back to hand-written
CUDA/OpenMP; compiler frameworks (Halide, TVM) automate everything but
add heavy build chains and execution runtimes.

Tessel offers a third way: **a compiled DSL, with no runtime**, where
the computation is written like a loop and the compiler takes care of
the rest — and proves that it is correct. A Tessel kernel is an indexed
equation:

```tessel
kernel matmul(
    A: borrow Tensor<f32, [M, K]>,
    B: borrow Tensor<f32, [K, N]>,
) -> owned Tensor<f32, [M, N]>
where M, K, N : Nat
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

The line `out[i, j] = ...` is the mathematical definition. The `schedule`
is the execution strategy, separate from the computation: it is the
Halide lesson, without its infrastructure.

## The pipeline: three tools, zero C++

The compiler is split into two executables and one driver:

1. **tesselc-frontend** (OCaml, menhir + sedlex): lexing, parsing,
   resolution, shape unification, bidirectional typechecker,
   effect tracking, ownership, schedule validation — then emission
   of the `.tir`, a textual IR of versioned S-expressions;
2. **tesselc-backend** (Rust, inkwell): .tir parsing, application of the
   schedule (tiling, ordering, vectorization, parallelization), emission
   of LLVM IR;
3. **llc + clang**: LLVM -O3 optimization and linking. LLVM's C++
   never appears in our code.

The Python driver `tesselc` chains it all: `tesselc build
examples/matmul.tes -o matmul` prints the three steps
`[1/3] frontend ... [2/3] backend ... [3/3] llvm ...` and produces a
native binary with embedded `--test` and `--bench`.

## Shapes proven at compile time

The most visible feature of v0.1: it is impossible to compile a
matmul on incompatible shapes. Dimension unification
(`where M, K, N : Nat`) rejects `matmul([3,4], [7,5])` with an
educational diagnostic:

```
error[E-SHAPE-001]: incompatible tensor shapes in 'matmul'
  = expected  'K = 4' (from 'a' : Tensor<f32, [3, 4]>)
  = found     'K = 7' (from 'b' : Tensor<f32, [7, 5]>)
  = hint: 'a' and 'b' must share dimension K
```

The same mechanism checks ownership (use-after-move → E-OWN-001,
double borrow → E-OWN-002) and effects (a `panic` in a pure kernel
→ E-EFFECT-001). These errors are stable codes — `E-SHAPE-001` —
localized, with cause, conflict and hint: ten codes for all of v0.1,
each covered by an executable invalid program in
`examples/invalid/`.

## Ownership without lifetimes

Tessel borrows the discipline from Rust (borrow = read, owned =
transfer) but refuses explicit lifetimes: the lifetime is the
scope, period. For a compute DSL, this is the right trade-off — the
data are tensors, their home is the kernel, and nobody
writes self-referential structures.

## First real benchmarks

The v0.1 criterion is strict: **at least as fast as naive C
compiled -O3**. Measured results (Linux x86_64 sandbox, 2 cores,
LLVM 19.1.7, LCG methodology identical between Tessel and C, 3 runs,
minimum kept — see BENCHMARKS.md):

| Kernel | Size | Tessel | Naive C -O3 | Gap |
|---|---|---|---|---|
| matmul | 1024×1024 | 4043–4642 ms | 7972–8402 ms | **1.8× faster** |
| blur | 1024×1024×3 | 2.0 ms | 1.96 ms | parity |

The matmul wins through the combination of 32×32 tiling + explicit
vectorization (`llvm.loop.vectorize.width` metadata on the inner
loop) + pthreads over the slices of the outer loop. The blur is
memory-bandwidth bound: parity is the right result, obtained through
the interior/edge specialization (the clamp is applied only to the
edge rows).

## What v0.1 is not

No GPU (Phase 3), no composable pipelines (Phase 2, in progress),
no explicit threads (Phase 4), no traits or algebraic
effects (Phase 3). The spec is written so that each phase adds on
without breaking the previous one: the ten v0.1 error codes will be
exactly the same in the frozen 1.0 spec.

## Try it

```bash
tesselc build examples/matmul.tes -o matmul
./matmul --test     # [4,4] ... [1024,1024] : correct
./matmul --bench    # matmul [1024, 1024] : 4208.00 ms (vs 6018.00 ms naive) -> 1.43x
```

Parallel compute is written like a loop. The compiler takes care of
the rest — and proves that it is correct.
