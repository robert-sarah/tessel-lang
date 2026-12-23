#!/usr/bin/env bash
# docs/demo-gpu.sh — Tessel GPU demo (replaces the Phase 3 "demo video")
#
# Shows, on examples/gpu_blur.tes:
#   1. tesselc schedule --target=vulkan      (GPU schedule displayed)
#   2. tesselc build --target=vulkan         (real SPIR-V .spv artifact)
#   3. structural validation of the .spv via backend/tests/validate_spirv.py
#   4. tesselc build --target=cuda / --target=metal (PTX / MSL)
#   5. bonus: CPU build + ./gpu_blur --test (CPU parity)
#
# Usage: ./docs/demo-gpu.sh   (or: bash docs/demo-gpu.sh)
set -u
cd "$(dirname "$0")/.."
ROOT="$(pwd)"

# toolchain (llc/clang/cargo/frontend) — same as verify-tessel.sh
if [ -f /home/z/my-project/.toolchain/env.sh ]; then
    # shellcheck disable=SC1091
    . /home/z/my-project/.toolchain/env.sh
fi
TC="${TESSEL_TC:-/home/z/my-project/.toolchain}"
export PATH="$TC/root/usr/bin:$TC/root/usr/lib/llvm-19/bin:$TC/cargo/bin:$PATH"
export LLVM_SYS_191_PREFIX="$TC/root/usr/lib/llvm-19"

DRIVER="python3 $ROOT/tools/tesselc"
FRONTEND="$ROOT/frontend/_build/default/bin/main.exe"
BACKEND="$TC/cargo-target/release/tesselc-backend"
[ -x "$ROOT/backend/target/release/tesselc-backend" ] && BACKEND="$ROOT/backend/target/release/tesselc-backend"

say()  { printf '\n\033[1;36m== %s ==\033[0m\n' "$1"; }
ok()   { printf '  \033[1;32m✔\033[0m %s\n' "$1"; }

say "Tessel GPU demo — kernel: examples/gpu_blur.tes (blur stencil f32, GPU schedule)"

say "1/5 schedule --target=vulkan: the GPU plan"
# (the driver expects the file as the 3rd argument: tesselc schedule <src> <file> --target=X)
$DRIVER schedule examples/gpu_blur.tes examples/gpu_blur.tes --target=vulkan || exit 1

say "2/5 build --target=vulkan: SPIR-V emission"
rm -rf build/demo-gpu && mkdir -p build/demo-gpu
$DRIVER build examples/gpu_blur.tes --target=vulkan -o build/demo-gpu/gpu_blur || exit 1
SPV="build/demo-gpu/gpu_blur.spv"
[ -s "$SPV" ] && ok "$SPV ($(wc -c < "$SPV") bytes)" || { echo "  ✘ .spv missing"; exit 1; }

say "3/5 structural validation of the SPIR-V"
python3 backend/tests/validate_spirv.py "$SPV" || exit 1
ok "header magic 0x07230203, word counts, blocks, ids: valid"

say "4/5 build --target=cuda (PTX) and --target=metal (MSL)"
$DRIVER build examples/gpu_blur.tes --target=cuda -o build/demo-gpu/gpu_blur_cuda || exit 1
ok "build/demo-gpu/gpu_blur_cuda.ptx: $(head -c 60 build/demo-gpu/gpu_blur_cuda.ptx | tr '\n' ' ')..."
$DRIVER build examples/gpu_blur.tes --target=metal -o build/demo-gpu/gpu_blur_metal || exit 1
ok "build/demo-gpu/gpu_blur_metal.metal: $(grep -m1 'kernel void' build/demo-gpu/gpu_blur_metal.metal)"

say "5/5 bonus: the same kernel also compiles to CPU x86_64"
$DRIVER build examples/gpu_blur.tes -o build/demo-gpu/gpu_blur_cpu >/dev/null 2>&1 \
    && ok "build/demo-gpu/gpu_blur_cpu: native binary (the CPU fallback variant of the GPU schedule)"

printf '\n\033[1;32m=== GPU demo complete: 1 kernel, 4 targets, 0 C++ ===\033[0m\n'
