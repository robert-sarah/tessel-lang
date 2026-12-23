# Programming Tessel — Chapter 6: Pipelines

A pipeline chains kernels whose shapes and effects are verified:

```tessel
pipeline edge_detect : Tensor<u8, [H, W, 3]> -> Tensor<f32, [H, W]>
where H, W : Nat
{
    grayscale |> blur_f32 |> sobel
}
```

The compiler checks that the output of each stage matches the input of the next exactly: `Tensor<u8,[H,W,3]> -> Tensor<f32,[H,W]> -> Tensor<f32,[H,W]>` — a discontinuity yields E-PIPE-001, an effect mismatch yields E-PIPE-002. The pipeline's effects are the union of the stages' effects plus Alloc (intermediate buffers).

In the TIR, the pipeline appears verbatim:

```lisp
(pipeline edge_detect
  (in (Tensor u8 [H W 3]))
  (out (Tensor f32 [H W]))
  (where (H Nat) (W Nat))
  (stages grayscale blur_f32 sobel))
```

Try it with `tesselc build examples/pipeline.tes -o build/pipeline && ./build/pipeline --test`: the harness runs `edge_detect` on `[8,8,3]` and `[1024,1024,3]` and prints `OK`. Automatic fusion of kernels within a pipeline remains a dedicated pass (stages stay separate kernels in 1.0).
