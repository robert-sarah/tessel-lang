# Programming Tessel — Chapter 4: Tensors and shapes

The central type is `Tensor<T, [D1, D2, ...]>`: an N-D array of f32, f64, i32, u32, u8 or bool scalars, with dimensions named via `where ... : Nat`.

```tessel
kernel grayscale(img: borrow Tensor<u8, [H, W, 3]>) -> owned Tensor<f32, [H, W]>
where H, W : Nat
{
    out[i, j] = (img[i, j, 0] as f32 + img[i, j, 1] as f32 + img[i, j, 2] as f32) / (3 as f32)
}
```

Shapes are unified at compile time. `matmul([3,4], [4,5])` produces `[3,5]`; `matmul([3,4], [7,5])` fails:

```
error[E-SHAPE-001]: incompatible tensor shapes in 'matmul'
  = expected  'K = 4' (from 'a' : Tensor<f32, [3, 4]>)
  = found     'K = 7' (from 'b' : Tensor<f32, [7, 5]>)
```

Literals are adaptive: `x[i] * 2.0` on an f32 tensor stays f32, while `(2 as f32)` forces the type. Potentially out-of-bounds accesses (a stencil such as `img[i-1, j]`) require a `boundary: clamp|zero_pad` policy in the schedule — otherwise E-SCHED-001. Reductions are written with `sum(... for k in 0..K)`.
