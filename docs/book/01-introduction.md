# Programming Tessel — Chapter 1: Introduction

Tessel is a compiled parallel-compute DSL: kernels are written like indexed loops, schedules decide how they execute, and shapes are proven at compile time. The project's pitch: "parallel compute is written like a loop; the compiler takes care of the rest — and proves that it's correct."

A Tessel kernel:

```tessel
kernel matmul(
    A: borrow Tensor<f32, [M, K]>,
    B: borrow Tensor<f32, [K, N]>,
) -> owned Tensor<f32, [M, N]>
where M, K, N : Nat
{
    out[i, j] = sum(A[i, k] * B[k, j] for k in 0..K)
}
```

The same kernel compiles to x86_64 (LLVM, beating naive C at -O3 by 1.8x on 1024x1024 matmul), to SPIR-V/PTX/Metal (GPU), and pure fns compile to WASM. Around the kernels, Tessel offers a general-purpose language: structs, traits, algebraic effects with handlers, pthreads threads, macros, comptime, and a package manager (tpm).

This book is organized in four parts: the basics (chapters 2-6), the core of the language (7-13), concurrency and targets (14-19), and metaprogramming plus the ecosystem (17-25). Every chapter contains tested code — the examples in the `examples/` repository actually compile.
