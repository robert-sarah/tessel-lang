#!/bin/bash
# tests/e2e.sh: Phase 1 end-to-end test, called by `make e2e`.
#   1. build + run of the valid examples (matmul, blur, hello)
#   2. error diagnostics on the invalid examples (expected E-* codes)
# Prerequisites: frontend dune build, backend cargo build --release.
# Usage: bash tests/e2e.sh   (from the project root)
set -u
cd "$(dirname "$0")/.."

TC=/home/z/my-project/.toolchain
export PATH="$TC/root/usr/lib/llvm-19/bin:$TC/root/usr/bin:$TC/cargo/bin:$PATH"
DRIVER=./tools/tesselc
FE=frontend/_build/default/bin/main.exe
mkdir -p build

PASS=0; FAIL=0
ok()  { echo "  PASS : $1"; PASS=$((PASS+1)); }
bad() { echo "  FAIL : $1"; FAIL=$((FAIL+1)); }
expect_contains() { # $1 label, $2 output, $3 expected
  if echo "$2" | grep -qF "$3"; then ok "$1"; else bad "$1 (expected: $3, got: $(echo "$2" | tail -1))"; fi
}

echo "== 1. build (tesselc -> tir -> LLVM -> native binary) =="
for n in matmul blur hello; do
  out=$($DRIVER build examples/$n.tes 2>&1)
  if [ -x build/$n ]; then ok "build $n"; else bad "build $n ($(echo "$out" | tail -1))"; fi
done

echo "== 2. run of the valid examples =="
if [ -x build/matmul ]; then
  out=$(timeout 120 ./build/matmul --test 2>&1 | tr '\n' ' ')
  expect_contains "run matmul --test [$out]" "$out" "OK"
else
  bad "run matmul: binary missing"
fi
if [ -x build/blur ]; then
  out=$(timeout 120 ./build/blur --test 2>&1 | tr '\n' ' ')
  expect_contains "run blur --test [$out]" "$out" "OK"
else
  bad "run blur: binary missing"
fi
if [ -x build/hello ]; then
  out=$(timeout 30 ./build/hello 2>&1 | tr '\n' ' ')
  expect_contains "run hello [$out]" "$out" "hello tessel"
else
  bad "run hello: binary missing"
fi

echo "== 3. error diagnostics (invalid examples) =="
chkerr() { # $1 label, $2 expected error code, $3 file
  local out; out=$($DRIVER check "$3" 2>&1)
  expect_contains "diag $1" "$out" "$2"
}
chkerr bad_shape   E-SHAPE-001 examples/invalid/bad_shape.tes
chkerr bad_type    E-TYPE-001  examples/invalid/bad_type.tes
chkerr bad_own     E-OWN-001   examples/invalid/bad_own.tes
chkerr bad_match   E-MATCH-001 examples/invalid/bad_match.tes
chkerr bad_ext     E-FILE-001  examples/invalid/bad_ext.tessel

echo ""
echo "== summary : $PASS pass, $FAIL fail =="
[ "$FAIL" -eq 0 ]
