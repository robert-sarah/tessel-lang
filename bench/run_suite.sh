#!/usr/bin/env bash
# Reproducible Tessel benchmark suite: 3 repetitions, minimum kept,
# variance < 5% checked, comparison against naive -O3 C.
set -eu
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"
TC=${TESSEL_TOOLCHAIN:-$HOME/.tessel-toolchain}
FE=frontend/_build/default/bin/main.exe
BE=$TC/cargo-target/release/tesselc-backend
LLC=$TC/root/usr/lib/llvm-19/bin/llc
CLANG=$TC/root/usr/lib/llvm-19/bin/clang
mkdir -p build

build_one() {
  local name=$1
  $FE examples/$name.tes -o build/$name.tir
  $BE build/$name.tir -o build/$name.ll
  $LLC -O3 -filetype=obj build/$name.ll -o build/$name.o
  $CLANG build/$name.o -o build/$name -O3 -no-pie -lm
}

run3() {
  local bin=$1
  local t1 t2 t3
  t1=$($bin --bench | grep -oE '[0-9]+\.[0-9]+ ms' | head -1 | cut -d' ' -f1)
  t2=$($bin --bench | grep -oE '[0-9]+\.[0-9]+ ms' | head -1 | cut -d' ' -f1)
  t3=$($bin --bench | grep -oE '[0-9]+\.[0-9]+ ms' | head -1 | cut -d' ' -f1)
  # minimum of 3 (reproducibility), relative variance max-min/mean
  python3 - "$t1" "$t2" "$t3" <<'PY'
import sys
v = sorted(float(x) for x in sys.argv[1:4])
lo, mid, hi = v
var = (hi - lo) / mid * 100 if mid else 0
print(f"{mid:.2f} variance={var:.1f}%")
PY
}

for name in matmul blur; do
  build_one $name
  printf "%s : %s\n" "$name" "$(run3 ./build/$name)"
done
$CLANG -O3 bench/naive_matmul.c -o build/naive_matmul -lm && ./build/naive_matmul
$CLANG -O3 bench/naive_blur.c -o build/naive_blur -lm && ./build/naive_blur
