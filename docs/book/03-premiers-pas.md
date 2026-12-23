# Programming Tessel — Chapter 3: First steps

The classic first Tessel program: a 1D scaling (`examples/hello.tes`).

```tessel
kernel scale(x: borrow Tensor<f32, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{
    out[i] = x[i] * 2.0
}

schedule scale = CPU {
    tile: (256,)
    vectorize: 8
}
```

Three things to note. First, `out[i] = ...`: the kernel defines each output element, and the compiler generates the loops. Next, `borrow`: the input tensor is borrowed for reading, never copied. Finally, the schedule: here a 1D tile of 256 and an explicit vectorization.

Building and running:

```bash
tesselc build examples/hello.tes -o build/hello
[1/3] frontend: parsing hello ........... OK
[2/3] backend:  applying schedule CPU ........ OK
[3/3] llvm:     generating native code ....... OK
./build/hello --test      # built-in test harness
./build/hello --bench     # vs the built-in naive variant
```

The resulting binary contains three symbols: `tessel_kernel_scale_range` (the scheduled version), `tessel_naive_scale` (the reference) and the `--test`/`--bench` harness.
