#!/bin/bash
# e2e_phase5.sh: the 4 reinforcements — Phase 5 validation criteria.
#   R1: tesselc explain (+ --why/--json/--diff)
#   R2: Perf: >= X in the type, checked at compile time, measured at run time
#   R3: composable schedules (values, |> combinators, handle ... with)
#   R4: build --auto picks the schedule with no intervention
# Prerequisites: frontend dune build, backend cargo build --release.
set -u
cd "$(dirname "$0")"

FE=frontend/_build/default/bin/main.exe
BE=${TESSEL_BACKEND:-$( [ -x backend/target/release/tesselc-backend ] && echo backend/target/release/tesselc-backend || echo backend/target/release/tessel-cli )}
LLC=${LLC_BIN:-$(command -v llc || echo /home/z/my-project/.toolchain/root/usr/lib/llvm-19/bin/llc)}
TC=/home/z/my-project/.toolchain
export PATH="$TC/root/usr/lib/llvm-19/bin:$TC/cargo/bin:$PATH"
mkdir -p build

PASS=0; FAIL=0
ok()  { echo "  PASS : $1"; PASS=$((PASS+1)); }
bad() { echo "  FAIL : $1"; FAIL=$((FAIL+1)); }
expect_contains() {
  if echo "$2" | grep -qF "$3"; then ok "$1"; else bad "$1 (expected: $3, got: $2)"; fi
}

echo "== R1 : tesselc explain =="
out=$(./tools/tesselc explain examples/matmul.tes 2>&1)
expect_contains "explain text" "$out" "├─ shape inference"
expect_contains "explain schedule" "$out" "vectorize"
expect_contains "explain estimated" "$out" "estim"
expect_contains "explain alternatives" "$out" "alternative"
out=$(./tools/tesselc explain examples/matmul.tes --why="vectorize: 8" 2>&1)
expect_contains "explain --why" "$out" "AVX-256"
out=$(./tools/tesselc explain examples/matmul.tes --json 2>&1)
expect_contains "explain --json" "$out" "\"gflops_est\""
expect_contains "explain --json promises" "$out" "\"promises\""
out=$(./tools/tesselc explain examples/perf_check.tes --diff 2>&1)
expect_contains "explain --diff" "$out" "estim"

echo "== R2 : Perf: >= X in the type =="
out=$(./tools/tesselc check examples/perf_matmul.tes 2>&1)
if [ -z "$out" ]; then ok "perf_matmul: promise kept at compile time"; else bad "perf_matmul : $out"; fi
out=$(./tools/tesselc check examples/bad_perf.tes 2>&1)
expect_contains "bad_perf : E-PERF-001" "$out" "E-PERF-001"
expect_contains "bad_perf : hint alternatives" "$out" "hint: try"
./tools/tesselc build examples/perf_check.tes --perf-check >/tmp/p5pc.log 2>&1
out=$(tail -1 /tmp/p5pc.log)
expect_contains "perf-check measured" "$out" "GFLOPS"
if grep -q "✔" /tmp/p5pc.log; then ok "perf-check: promise kept at run time"; else bad "perf-check : $out"; fi
./tools/tesselc build examples/perf_check.tes --perf-bench >/tmp/p5pb.log 2>&1
out=$(tail -1 /tmp/p5pb.log)
expect_contains "perf-bench median" "$out" "runs]"

echo "== R3 : composable schedules =="
out=$(./tools/tesselc build examples/compose.tes 2>&1 | tail -1)
expect_contains "compose built" "$out" "built"
expect_contains "compose tir schedule resolved" "$(grep -A2 '(schedule' build/compose.tir)" "vectorize 16"
out=$(timeout 60 ./build/compose 2>&1)
expect_contains "compose execution" "$out" "schedule compos"
out=$(./tools/tesselc check examples/compose.tes 2>&1)
if [ -z "$out" ]; then ok "compose --check"; else bad "compose --check : $out"; fi

echo "== R4 : auto-scheduling =="
out=$(./tools/tesselc build examples/auto_matmul.tes --auto 2>&1 | tail -2)
expect_contains "auto : built" "$out" "built"
grep -q "auto-generated schedule" build/auto_matmul.tir 2>/dev/null
# the auto schedule is emitted in the tir:
out=$(./frontend/_build/default/bin/main.exe examples/auto_matmul.tes --auto -o build/automatmul.tir 2>&1)
expect_contains "auto : schedule printed" "$out" "auto-generated schedule"
out=$(./frontend/_build/default/bin/main.exe examples/auto_matmul.tes --auto-search=10s -o build/automatmul.tir 2>&1)
if [ -z "$out" ] || echo "$out" | grep -q "schedule"; then ok "auto-search=10s"; else bad "auto-search : $out"; fi
printf 'kernel: matmul\ntile: (32, 32)\nvectorize: 8\nparallelize: threads\n' > build/matmul.sched
out=$(./frontend/_build/default/bin/main.exe examples/auto_matmul.tes --schedule-file=build/matmul.sched -o build/automatmul2.tir 2>&1)
if grep -q "vectorize 8" build/automatmul2.tir && grep -q "tile 32 32" build/automatmul2.tir; then
  ok "schedule-file: schedule loaded from file"
else
  bad "schedule-file : $(grep -A4 '(schedule' build/automatmul2.tir | head -5)"
fi
ls build/schedule-cache/matmul-1024x1024-avx2.json >/dev/null 2>&1 && ok "schedule cache" || bad "schedule cache"

echo ""
echo "== summary : $PASS pass, $FAIL fail =="
[ "$FAIL" -eq 0 ]
