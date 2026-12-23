# Programming Tessel — Chapter 11: GPU: SPIR-V, PTX, Metal

The same CPU kernel becomes a shader when the schedule changes:

```tessel
schedule blur = GPU {
    tile: (32, 32)
    shared: true
    target: vulkan
    boundary: clamp
}
```

Three targets, three real emitters (`backend/crates/tessel-codegen/src/gpu/`):

- **vulkan**: binary SPIR-V 1.0 module (OpEntryPoint GLCompute, LocalSize from the schedule, decorations, OpControlBarrier if `shared`);
- **cuda**: textual PTX (`.visible .entry`, ld.global.f32, fma.rn.f32, bar.sync);
- **metal**: MSL (`kernel void blur(... [[buffer(0)]], uint3 gid [[thread_position_in_grid]])`).

```bash
tesselc schedule examples/gpu_blur.tes examples/gpu_blur.tes --target=vulkan
tesselc build examples/gpu_blur.tes --target=vulkan -o build/gpu_blur   # .spv
python3 backend/tests/validate_spirv.py build/gpu_blur.spv
tesselc build examples/gpu_blur.tes --target=cuda    # .ptx
tesselc build examples/gpu_blur.tes --target=metal   # .metal
```

The compiler verifies boundary (E-GPU-001), shared memory <= 48 KB (E-GPU-002), and no IO. Honest limitations: f32 kernels <= 3D, arithmetic bodies, ±1 stencil — beyond that, E-GPU-005. The full demo is `docs/demo-gpu.sh`; details in `docs/article-gpu.md`.
