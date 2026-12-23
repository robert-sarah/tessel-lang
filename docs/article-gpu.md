# Tessel GPU (Phase 3): real SPIR-V from a kernel that stays a loop

*Technical article — Tessel's GPU, without CUDA C and without an
execution runtime.*

## The goal

Phase 3 gives Tessel a third target: the GPU. The pitch's promise is
unchanged: compute is written like a loop, and the compiler decides how
to execute it. On the GPU, this means emitting real compute shaders for
three ecosystems:

- **vulkan → binary SPIR-V** (portable);
- **cuda → PTX** (NVIDIA, textual ISA);
- **metal → MSL** (Apple).

Not a single line of CUDA C, no runtime: the backend at
`backend/crates/tessel-codegen/src/gpu/` emits each artifact itself from
the `.tir`.

## Writing the kernel

The kernel stays identical to the CPU version; only the schedule
changes:

```tessel
kernel blur(
    img: borrow Tensor<f32, [H, W, 3]>,
) -> owned Tensor<f32, [H, W, 3]>
where H, W : Nat
{
    out[i, j, c] = (img[i-1,j,c] + img[i+1,j,c]
                  + img[i,j-1,c] + img[i,j+1,c]) / (4 as f32)
}

schedule blur = GPU {
    tile: (32, 32)
    shared: true
    target: vulkan
    boundary: clamp
}
```

The compiler checks at compile time: a boundary declared for ± accesses
(otherwise E-GPU-001), shared memory ≤ 48 KB per block (E-GPU-002),
GPU-compatible types, no IO in a GPU kernel.

## What the emitted SPIR-V contains

`spirv.rs` produces a **real binary** SPIR-V 1.0 module (magic
`0x07230203`), checked against Khronos `spirv.h`: OpCapability Shader,
OpMemoryModel Logical GLSL450, an OpEntryPoint GLCompute with
LocalSize = the schedule's tile, the Block/ArrayStride/Offset/BuiltIn
GlobalInvocationId/DescriptorSet/Binding decorations, the types
(OpTypeInt 32, OpTypeFloat 32, OpTypeStruct, OpTypePointer
StorageBuffer/PushConstant/Workgroup), and the kernel function as
OpLoad/OpFAdd/OpFDiv/OpAccessChain/OpStore — with, if the schedule sets
`shared: true`, a Workgroup array + OpControlBarrier.

Validation is structural and runs in CI:
`backend/tests/validate_spirv.py` parses the binary and checks the
header, the word counts of each instruction, the block structure
(OpFunction ... OpLabel ... OpFunctionEnd), id uniqueness and the
OpEntryPoint.

## PTX and Metal

`ptx.rs` emits a real textual PTX module (`.version 7.0`,
`.target sm_70`, `.visible .entry blur(.param .u64 ...)`) with
ld.global.f32, fma.rn.f32, bar.sync in shared mode. Power-of-two
scalings are rewritten as an exact FMA chain (IEEE-754), consistent
with the kernel's `(4 as f32)`. `metal.rs` emits MSL: `kernel void
blur(device const float* img [[buffer(0)]], ..., uint3 gid
[[thread_position_in_grid]])` with `threadgroup_barrier` in shared
mode.

## The demo

The "demo video" required by the Phase 3 spec is an executable,
reproducible script: `docs/demo-gpu.sh`. It shows, on
`examples/gpu_blur.tes`:

1. `tesselc schedule examples/gpu_blur.tes --target=vulkan` — the GPU
   schedule displayed;
2. `tesselc build examples/gpu_blur.tes --target=vulkan -o build/gpu_blur`
   — emission of the `.spv`;
3. structural validation of the `.spv` via `validate_spirv.py`;
4. `--target=cuda` (PTX) and `--target=metal` (MSL) — same kernels,
   other ISAs.

## Limitations, honestly

- **Scope**: f32 tensor kernels of ≤ 3 dimensions, arithmetic bodies
  over tensor accesses, ±1 stencil (clamp/zero_pad). Beyond that, the
  backend answers E-GPU-005 — explicit rather than incorrect;
- **no GPU execution in the sandbox**: the artifacts are real and
  structurally validated, but the sandbox has neither Vulkan, nor CUDA,
  nor Metal; the "blur SPIR-V ≥ 60% of native Vulkan" criteria are
  measured on a properly equipped machine;
- GPU schedules do not yet fuse the kernels of a pipeline (fusion is a
  CPU-side pass);
- `hilbert`/`morton` and `order: (block, thread)` are parsed but not
  generated on CPU.

## What it changes

The same kernel that beat naive C at -O3 (BENCHMARKS.md) now compiles
to x86_64, SPIR-V, PTX and MSL, with shapes still proven at compile
time. Next up (Phase 4) is WASM — four targets for a single codebase,
with no runtime and no C++ in the project.
