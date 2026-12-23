# Tessel Cookbook — basic kernels

Recipes: problem -> .tes code -> explanation. Every
construct used is parsed and compiled (see spec/grammar.md).


## 1. 1D scaling

**Problem.** Multiply every element of a vector.

```tessel
kernel scale(x: borrow Tensor<f32, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{ out[i] = x[i] * 2.0 }

schedule scale = CPU { tile: (256,), vectorize: 8 }
```

**Explanation.** 1D tile (256,), the trailing comma is accepted; vectorize 8 targets AVX-256.


## 2. Matmul

**Problem.** Matrix product with unified shapes.

```tessel
kernel matmul(
    A: borrow Tensor<f32, [M, K]>,
    B: borrow Tensor<f32, [K, N]>,
) -> owned Tensor<f32, [M, N]>
where M, K, N : Nat
{ out[i, j] = sum(A[i, k] * B[k, j] for k in 0..K) }
```

**Explanation.** The where clause binds K on both inputs: [3,4]x[4,5] -> [3,5], otherwise E-SHAPE-001.


## 3. u8 stencil blur

**Problem.** 3x3 blur on an RGB image.

```tessel
kernel blur(
    img: borrow Tensor<u8, [H, W, 3]>,
) -> owned Tensor<u8, [H, W, 3]>
where H, W : Nat
{
    out[i, j, c] = (img[i-1,j,c] + img[i+1,j,c] + img[i,j-1,c] + img[i,j+1,c]) / 4
}
```

**Explanation.** i±1 accesses -> boundary: clamp is mandatory in the schedule; the codegen specializes interior/edges.


## 4. Grayscale

**Problem.** RGB u8 -> f32 grayscale.

```tessel
kernel grayscale(img: borrow Tensor<u8, [H, W, 3]>) -> owned Tensor<f32, [H, W]>
where H, W : Nat
{ out[i, j] = (img[i, j, 0] as f32 + img[i, j, 1] as f32 + img[i, j, 2] as f32) / (3 as f32) }
```

**Explanation.** The as f32 casts avoid u8 overflow; literals are adaptive.


## 5. Sobel

**Problem.** Horizontal Sobel gradient.

```tessel
kernel sobel(img: borrow Tensor<f32, [H, W]>) -> owned Tensor<f32, [H, W]>
where H, W : Nat
{ out[i, j] = (img[i-1,j-1] + (2 as f32) * img[i-1,j] + img[i-1,j+1] - (img[i+1,j-1] + (2 as f32) * img[i+1,j] + img[i+1,j+1])) as f32 }
```

**Explanation.** Literal weights cast to f32; ±1 stencil on i and j.


## 6. Column sum

**Problem.** Reduce over columns.

```tessel
kernel colsum(x: borrow Tensor<f32, [M, N]>) -> owned Tensor<f32, [M]>
where M, N : Nat
{ out[i] = sum(x[i, j] for j in 0..N) }
```

**Explanation.** sum(...) with for j in 0..N: the reduction becomes the inner loop.


## 7. Scaled weights

**Problem.** Scale by a runtime parameter.

```tessel
kernel scale2(x: borrow Tensor<f32, [N]>, k: f32) -> owned Tensor<f32, [N]>
where N : Nat
{ out[i] = x[i] * k }
```

**Explanation.** A non-tensor scalar parameter is passed like any ordinary argument.


## 8. Index transposition

**Problem.** Transposed copy.

```tessel
kernel copy(a: borrow Tensor<f32, [M, N]>) -> owned Tensor<f32, [N, M]>
where M, N : Nat
{ out[j, i] = a[i, j] }
```

**Explanation.** The out indices may swap dimensions; order: column_major helps with contiguity.


## 9. Central difference

**Problem.** Numerical derivative.

```tessel
kernel diff(x: borrow Tensor<f32, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{ out[i] = (x[i+1] - x[i-1]) / (2 as f32) }
```

**Explanation.** ±1 stencil in 1D; boundary clamp.


## 10. Pure boolean kernel

**Problem.** Binary mask.

```tessel
kernel mask(x: borrow Tensor<f32, [N]>) -> owned Tensor<u8, [N]>
where N : Nat
{ out[i] = (x[i] > 0.5) as u8 }
```

**Explanation.** Compare, then cast to u8 (0/1).
