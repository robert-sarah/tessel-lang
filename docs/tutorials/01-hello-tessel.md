# Tutorial 01 — Hello Tessel

1. `kernel scale(x: borrow Tensor<f32, [N]>) -> owned Tensor<f32, [N]> where N : Nat { out[i] = x[i] * 2.0 }`
2. `schedule scale = CPU { tile: (256,), vectorize: 8 }`
3. `tesselc build examples/hello.tes -o build/hello` -> [1/3][2/3][3/3] OK
4. `./build/hello --test` then `./build/hello --bench`.
The binary embeds `tessel_kernel_scale_range` (scheduled) and `tessel_naive_scale` (reference).
