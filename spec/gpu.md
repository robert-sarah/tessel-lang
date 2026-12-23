# Tessel — the GPU pipeline

Goal: emit real GPU artifacts from the `.tir` — SPIR-V binary
(Vulkan), PTX (CUDA), Metal Shading Language — with no GPU available
(emulated device execution, documented in STATUS.md). Code:
`backend/crates/tessel-codegen/src/gpu/{mod,spirv,ptx,metal}.rs`, driver
`tools/tesselc`, frontend `emit_ir.ml` (`(shared true)`) and
`phase4_check.ml` (E-GPU-001/002).

## 1. GPU schedule (source of the plan)

```tessel
// examples/gpu_blur.tes
schedule blur = GPU {
    tile: (32, 32)
    shared: true
    target: vulkan
    boundary: clamp
}
```

Fields consumed by `GpuPlan` (gpu/mod.rs): `tile` (LocalSize / block
dims), `shared` (threadgroup cache), `target` (vulkan/cuda/metal),
`boundary` (clamp or zero_pad — mandatory for a stencil).

## 2. Command and routing

`tools/tesselc`: a `--target=` in `vulkan|spirv|cuda|ptx|metal` switches
the build to GPU mode (`spirv`→`vulkan`, `ptx`→`cuda`):

```sh
./tools/tesselc build examples/gpu_blur.tes --target=vulkan
# [2/3] backend:  emitting GPU artifact (vulkan -> .spv) ...
# ✔ built build/gpu_blur.spv
./tools/tesselc build examples/gpu_blur.tes --target=cuda    # .ptx
./tools/tesselc build examples/gpu_blur.tes --target=metal   # .metal
./tools/tesselc schedule examples/gpu_blur.tes --target=vulkan
```

The other targets (absent, wasm, cross-compilation via `llc`) follow the
usual LLVM pipeline. `schedule --target=` validates against
`cpu|gpu|vulkan|cuda|metal|spirv` (`gpu` remapped to vulkan); unknown target →
E-SCHED-002; tir with no GPU schedule → E-GPU-001. `bench --target=vulkan`
emits the artifact + a wall-clock measurement labeled "emulated".

## 3. SPIR-V (gpu/spirv.rs, 1299 lines)

**Binary** SPIR-V 1.0 emitter (constants checked against the Khronos
unified1 spirv.h): header magic `0x07230203`, `OpCapability Shader`,
`OpMemoryModel Logical GLSL450`, `OpEntryPoint GLCompute` +
`OpExecutionMode LocalSize (tile)`, decorations (Block, ArrayStride,
Offset, BuiltIn GlobalInvocationId, DescriptorSet, Binding), types
(`OpTypePointer StorageBuffer/PushConstant/Workgroup/Input`,
`OpTypeRuntimeArray`), the kernel function with `OpLoad/OpStore/
OpAccessChain/OpIAdd/OpFAdd/OpFDiv/OpSelect` and, if `shared: true`, a
`Workgroup` array + `OpControlBarrier`. Attested: 1266 words, 277
instructions for gpu_blur (STATUS.md).

Validation: `backend/tests/validate_spirv.py` checks the header
(magic/version/bound/schema), the word counts of each instruction, the
block structure (OpFunction…OpFunctionEnd), unique ids < bound referenced
after definition, and that OpEntryPoint is defined. The spirv.rs file also
embeds an internal `validate_module` validator:

```sh
python3 backend/tests/validate_spirv.py build/gpu_blur.spv
```

## 4. PTX (gpu/ptx.rs, 575 lines)

Real PTX text: `.version 7.0`, `.target sm_70`, `.visible .entry
<kernel>(.param .u64 ...)`, body `ld.param`, `mad.lo.s32`,
`ld.global.f32`, `fma.rn.f32`, `st.global.f32`, `bar.sync`, `ret`; shared
mode: `cvta.to.shared` + local `tid` regs. Division by a power of
two is rewritten as an fma chain `k = 1/2^n` (exact in IEEE-754, consistent
with the `(as f32 4)` of blur).

## 5. Metal (gpu/metal.rs, 307 lines)

MSL source: `kernel void <name>(device const float* img [[buffer(0)]],
device float* out [[buffer(1)]], constant int& H ..., uint3 gid
[[thread_position_in_grid]])`, same stencil as the tir; shared mode:
`threadgroup` array +
`threadgroup_barrier(mem_flags::mem_threadgroup)`; clamp via `tclamp`.

## 6. GPU checks

- **E-GPU-001** stencil without boundary (clamp/zero_pad required) — checked
  twice (defense in depth): frontend `phase4_check.ml`
  (invalid/bad_gpu_boundary.tes) and backend gpu/mod.rs; also emitted by
  `tesselc schedule` with no GPU schedule for a GPU target;
- **E-GPU-002** shared memory > 48 KB per block — gpu/mod.rs computes the
  `bytes` of the tile if `sch.shared` and compares against `48 * 1024`
  (invalid/bad_gpu_memory.tes);
- **E-GPU-005** (backend) stencil radius > ±1: the shared path only
  supports a 3×3 window.

## 7. End-to-end verification

```sh
# (requires dune, cargo and LLVM 19 tools on PATH)
./tools/tesselc check examples/invalid/bad_gpu_boundary.tes  # E-GPU-001
./tools/tesselc check examples/invalid/bad_gpu_memory.tes    # E-GPU-002
./tools/tesselc build examples/gpu_blur.tes --target=vulkan && \
  python3 backend/tests/validate_spirv.py build/gpu_blur.spv
./tools/tesselc build examples/gpu_blur.tes --target=cuda    # PTX sm_70
./tools/tesselc bench examples/gpu_blur.tes --target=vulkan  # "emulated" measurement
```

`docs/demo-gpu.sh` (executed successfully, exit 0 — STATUS.md) runs the
full demo; computation details in docs/article-gpu.md.
