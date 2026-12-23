# Tutorial 05 — Building a pipeline

Declare each stage as a kernel, then `pipeline edge_detect : Tensor<u8,[H,W,3]> -> Tensor<f32,[H,W]> where H, W : Nat { grayscale |> blur_f32 |> sobel }`. Shapes and effects are verified (E-PIPE-001/002). Test: `tesselc build examples/pipeline.tes -o build/pipeline && ./build/pipeline --test` -> edge_detect [8,8,3] OK.
