# Tutorial 02 — Your first matmul kernel

Copy examples/matmul.tes: parameters `borrow Tensor<f32, [M, K]>`, return `owned Tensor<f32, [M, N]>`, body `out[i, j] = sum(A[i, k] * B[k, j] for k in 0..K)`, clause `where M, K, N : Nat`. The schedule `tile: (32, 32), vectorize: 8, parallelize: threads` enables tiling + AVX + pthreads. Test: `./build/matmul --test` prints correct for [4,4], [32,32], [1024,1024].
