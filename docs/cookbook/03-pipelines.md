# Tessel Cookbook — pipelines

Recipes: problem -> .tes code -> explanation. Every
construct used is parsed and compiled (see spec/grammar.md).


## 1. Edge detect

**Problem.** Chain 3 kernels.

```tessel
pipeline edge_detect : Tensor<u8, [H, W, 3]> -> Tensor<f32, [H, W]>
where H, W : Nat
{ grayscale |> blur_f32 |> sobel }
```

**Explanation.** Shapes verified stage by stage (E-PIPE-001).


## 2. Single-stage pipeline

**Problem.** A single step.

```tessel
pipeline smooth : Tensor<f32, [H, W, 3]> -> Tensor<f32, [H, W, 3]>
where H, W : Nat
{ blur }
```

**Explanation.** examples/gpu_blur.tes: pipeline smooth { blur } for the GPU target.


## 3. f32->f32 stage

**Problem.** Compose stencils.

```tessel
pipeline p : Tensor<f32, [H, W]> -> Tensor<f32, [H, W]>
where H, W : Nat
{ blur_f32 }
```

**Explanation.** The input/output type is checked literally.


## 4. Stage schedule

**Problem.** Schedule one specific stage.

```tessel
schedule blur_f32 = CPU { tile: (32, 32), boundary: clamp, vectorize: 8, parallelize: threads }
```

**Explanation.** Only blur_f32 is scheduled; the others take the default.


## 5. Pipeline effects

**Problem.** Main of a pipeline.

```tessel
fn main() ! {IO, Alloc} { println("pipeline edge_detect : use --test") }
```

**Explanation.** The intermediate buffers add Alloc to the stages' effects.


## 6. Pipeline test

**Problem.** Verify execution.

```tessel
# tesselc build examples/pipeline.tes -o build/pipeline && ./build/pipeline --test
```

**Explanation.** The --test harness runs edge_detect on [8,8,3] and [1024,1024,3].


## 7. Pipeline in the TIR

**Problem.** Inspect the chaining.

```tessel
# grep -A5 '(pipeline' build/pipeline.tir
```

**Explanation.** (stages grayscale blur_f32 sobel) appears verbatim in the TIR.


## 8. GPU pipeline stage

**Problem.** GPU pipeline.

```tessel
schedule blur = GPU { tile: (32, 32), shared: true, target: vulkan, boundary: clamp }
```

**Explanation.** The blur stage goes to SPIR-V; stage fusion remains a CPU-side pass.


## 9. Type conversion in the chain

**Problem.** Adapt types between stages.

```tessel
kernel up(x: borrow Tensor<u8, [N]>) -> owned Tensor<f32, [N]>
where N : Nat
{ out[i] = x[i] as f32 }
```

**Explanation.** The explicit cast guarantees the u8 -> f32 continuity.


## 10. Naming stages

**Problem.** Suffix by type.

```tessel
kernel blur_f32(img: borrow Tensor<f32, [H, W]>) -> owned Tensor<f32, [H, W]>
where H, W : Nat
{ out[i, j] = (img[i-1,j] + img[i+1,j] + img[i,j-1] + img[i,j+1]) / (4 as f32) }
```

**Explanation.** blur (u8) and blur_f32 coexist: names must be unique.
