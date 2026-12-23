#!/bin/bash
# e2e_phase4.sh: full Phase 4 pipeline (macros, comptime, unsafe,
# threads, wasm) + error diagnostics (bad_*.tes).
#
# Prerequisites: frontend dune build, backend cargo build --release.
# Usage: ./e2e_phase4.sh
set -u
cd "$(dirname "$0")"

FE=frontend/_build/default/bin/main.exe
BE=${TESSEL_BACKEND:-$( [ -x backend/target/release/tesselc-backend ] && echo backend/target/release/tesselc-backend || echo backend/target/release/tessel-cli )}
LLC=${LLC_BIN:-$(command -v llc || echo /home/z/my-project/.toolchain/root/usr/lib/llvm-19/bin/llc)}
mkdir -p build

PASS=0; FAIL=0
ok()   { echo "  PASS : $1"; PASS=$((PASS+1)); }
bad()  { echo "  FAIL : $1"; FAIL=$((FAIL+1)); }

expect_contains() { # $1 label, $2 output, $3 expected
  if echo "$2" | grep -qF "$3"; then ok "$1"; else bad "$1 (expected: $3, got: $2)"; fi
}

echo "== 1. check (--check) of the 8 valid examples =="
for n in macros comptime unsafe threads effects retry pipeline wasm; do
  if $FE examples/$n.tes --check >/dev/null 2>&1; then ok "check $n"; else bad "check $n"; fi
done

echo "== 2. tir -> LLVM -> native execution =="
for n in macros comptime unsafe threads effects retry pipeline; do
  if ! $FE examples/$n.tes -o build/$n.tir >/dev/null 2>&1; then bad "tir $n"; continue; fi
  if ! $BE build/$n.tir -o build/$n.ll >/dev/null 2>&1; then bad "llvm $n"; continue; fi
  if ! $LLC -O3 -filetype=obj build/$n.ll -o build/$n.o >/dev/null 2>&1; then bad "obj $n"; continue; fi
  if ! gcc build/$n.o -o build/$n -O3 -no-pie -lm -lpthread >/dev/null 2>&1; then bad "link $n"; continue; fi
  out=$(timeout 30 ./build/$n 2>&1 | tr '\n' ' ')
  case $n in
    macros)   expect_contains "run macros   [$out]" "$out" "min: 10" ;;
    comptime) expect_contains "run comptime [$out]" "$out" "FIB_20 = 6765" ;;
    unsafe)   expect_contains "run unsafe   [$out]" "$out" "42" ;;
    threads)  expect_contains "run threads  [$out]" "$out" "r1: 4950" ; expect_contains "run threads2 [$out]" "$out" "r2: 19900" ;;
    effects)  expect_contains "run effects  [$out]" "$out" "[LOG] hello Tessel" ;;
    retry)    expect_contains "run retry    [$out]" "$out" "giving up" ;;
    pipeline) expect_contains "run pipeline [$out]" "$out" "OK" ;;
  esac
done

echo "== 3. WASM target (binary module run by Node) =="
if $FE examples/wasm.tes -o build/wasm.tir >/dev/null 2>&1 \
   && $BE build/wasm.tir -o build/wasm.wasm --wasm >/dev/null 2>&1; then
  cp tests/test_wasm.js build/test_wasm.js
  out=$(node build/test_wasm.js 2>&1 | tr '\n' ' ')
  expect_contains "wasm fib(10) [$out]" "$out" "fib(10)=55"
  expect_contains "wasm fib(20) [$out]" "$out" "fib(20)=6765"
else
  bad "wasm generation"
fi

echo "== 4. Phase 4 diagnostics (bad_*.tes must fail) =="
declare -A WANT=( [bad_macro]=E-MACRO-001 [bad_comptime]=E-COMPTIME-001 \
                  [bad_unsafe]=E-UNSAFE-001 [bad_wasm]=E-WASM-001 )
for b in bad_macro bad_comptime bad_unsafe bad_wasm; do
  out=$($FE examples/invalid/$b.tes --check 2>&1)
  expect_contains "diag $b" "$out" "${WANT[$b]}"
done

echo ""
echo "== summary : $PASS pass, $FAIL fail =="
[ "$FAIL" -eq 0 ]
