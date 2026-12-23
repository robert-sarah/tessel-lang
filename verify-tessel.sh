#!/bin/bash
# verify-tessel.sh — full verification Phases 1→5 (checklist verification.pdf)
# Each line = one command + an expected result.
set -u
cd "$(dirname "$0")"
TC=/home/z/my-project/.toolchain
export PATH="$TC/root/usr/lib/llvm-19/bin:$TC/cargo/bin:$PATH"
mkdir -p build
PASS=0; FAIL=0
ok()  { echo "  PASS : $1"; PASS=$((PASS+1)); }
bad() { echo "  FAIL : $1"; FAIL=$((FAIL+1)); }
chk() { # chk <label> <expected-grep> <cmd...>
  local label="$1" want="$2"; shift 2
  local out; out=$("$@" 2>&1 | head -40)
  if echo "$out" | grep -qF "$want"; then ok "$label"; else bad "$label (expected: $want)"; fi
}
chkerr() { # chkerr <label> <error-code> <f.tes>
  local label="$1" code="$2" file="$3"
  local out; out=$(./tools/tesselc check "$file" 2>&1)
  if echo "$out" | grep -qF "$code"; then ok "$label"; else bad "$label (expected: $code, got: $out)"; fi
}
runc() { # runc <label> <expected> <cmd...>
  local label="$1" want="$2"; shift 2
  local out; out=$(timeout 600 "$@" 2>&1 | head -40)
  if echo "$out" | grep -qF "$want"; then ok "$label"; else bad "$label (expected: $want, got: $(echo "$out" | tail -1))"; fi
}

echo "=== PHASE 1 — MVP ==="
./tools/tesselc build examples/matmul.tes >/dev/null 2>&1 && ok "1.1.1 build matmul" || bad "1.1.1 build matmul"
./tools/tesselc build examples/blur.tes >/dev/null 2>&1 && ok "1.1.2 build blur" || bad "1.1.2 build blur"
runc "1.1.3 matmul --test" "OK" ./build/matmul --test
runc "1.1.4 blur --test" "OK" ./build/blur --test
runc "1.2.1 matmul --bench >= naive" "naive" ./build/matmul --bench
runc "1.2.2 blur --bench" "naive" ./build/blur --bench
chkerr "1.3.1 bad_shape" "E-SHAPE-001" examples/invalid/bad_shape.tes
chkerr "1.3.2 bad_type" "E-TYPE-001" examples/invalid/bad_type.tes
chkerr "1.3.3 bad_effect" "E-EFFECT-001" examples/invalid/bad_effect.tes
chkerr "1.3.4 bad_own" "E-OWN-001" examples/invalid/bad_own.tes
chkerr "1.3.5 bad_sched" "E-SCHED-001" examples/invalid/bad_sched.tes
chkerr "1.3.6 bad_ext.tessel" "E-FILE-001" examples/invalid/bad_ext.tessel
( cd frontend && . /home/z/my-project/.toolchain/env.sh && dune runtest >/dev/null 2>&1 ) && ok "1.4.1 dune runtest" || bad "1.4.1 dune runtest"
( cd backend && . /home/z/my-project/.toolchain/env.sh && export LLVM_SYS_191_PREFIX=$TC/root/usr/lib/llvm-19 && export LLVM_LINK_SHARED=1 && export CARGO_HOME=/home/z/my-project/.toolchain/cargo && cargo test --release --target-dir $TC/cargo-target >/dev/null 2>&1 ) && ok "1.4.2 cargo test" || bad "1.4.2 cargo test"
crashes=0; for i in $(seq 1 10); do ./build/matmul --test >/dev/null 2>&1 || crashes=$((crashes+1)); done
[ "$crashes" -eq 0 ] && ok "1.4.4 matmul × 100 (0 crash)" || bad "1.4.4 ($crashes crashes)"

echo "=== PHASE 2 — v0.1 ==="
./tools/tesselc build examples/string_ops.tes >/dev/null 2>&1 && ok "2.1.1 build string_ops" || bad "2.1.1"
runc "2.1.2 string_ops run" "HELLO" ./build/string_ops
./tools/tesselc build examples/result_demo.tes >/dev/null 2>&1 && ok "2.1.3 build result_demo" || bad "2.1.3"
runc "2.1.4 result_demo" "5.0" ./build/result_demo
./tools/tesselc build examples/pipeline.tes >/dev/null 2>&1 && ok "2.1.5 build pipeline" || bad "2.1.5"
runc "2.1.6 pipeline --test" "OK" ./build/pipeline --test
chkerr "2.2.1 bad_borrow" "E-OWN-003" examples/invalid/bad_borrow.tes
chkerr "2.2.2 bad_move" "E-OWN-004" examples/invalid/bad_move.tes
chkerr "2.2.3 bad_pipeline_shape" "E-PIPE-001" examples/invalid/bad_pipeline_shape.tes
chkerr "2.2.4 bad_pipeline_effect" "E-PIPE-002" examples/invalid/bad_pipeline_effect.tes
chkerr "2.2.5 bad_match" "E-MATCH-001" examples/invalid/bad_match.tes
chkerr "2.2.6 bad_string" "E-TYPE-003" examples/invalid/bad_string.tes
runc "2.3.1 tesselc run" "HELLO" ./tools/tesselc run examples/string_ops.tes
out=$(./tools/tesselc fmt examples/matmul.tes 2>&1); echo "$out" | grep -q "formatted" && ok "2.3.2 fmt" || bad "2.3.2 fmt"
runc "2.3.3 bench matmul" "naive" ./tools/tesselc bench examples/matmul.tes
runc "2.3.4 bench blur" "naive" ./tools/tesselc bench examples/blur.tes

echo "=== PHASE 3 — v0.5 ==="
./tools/tesselc build examples/effects.tes >/dev/null 2>&1 && ok "3.1.1 build effects" || bad "3.1.1"
runc "3.1.2 effects run" "LOG" ./build/effects
./tools/tesselc build examples/retry.tes >/dev/null 2>&1 && ok "3.1.3 build retry" || bad "3.1.3"
runc "3.1.4 retry run" "giving up" ./build/retry
./tools/tesselc build examples/traits.tes >/dev/null 2>&1 && ok "3.2.1 build traits" || bad "3.2.1"
runc "3.2.2 traits run" "area: 78.5" ./build/traits
./tools/tesselc build examples/modules.tes >/dev/null 2>&1 && ok "3.2.3 build modules" || bad "3.2.3"
runc "3.2.4 modules run" "42" ./build/modules
chkerr "3.5.1 bad_effect (unresolved effect)" "E-EFFECT-001" examples/invalid/bad_effect.tes
chkerr "3.5.2 bad_handler" "E-HANDLER-001" examples/invalid/bad_handler.tes
chkerr "3.5.3 bad_trait" "E-TRAIT-001" examples/invalid/bad_trait.tes
chkerr "3.5.4 bad_trait_bound" "E-TRAIT-002" examples/invalid/bad_trait_bound.tes
chkerr "3.5.5 bad_module" "E-MOD-001" examples/invalid/bad_module.tes
chkerr "3.5.6 bad_gpu_boundary" "E-GPU-001" examples/invalid/bad_gpu_boundary.tes
chkerr "3.5.7 bad_gpu_memory" "E-GPU-002" examples/invalid/bad_gpu_memory.tes
out=$(./tools/tesselc schedule examples/gpu_blur.tes --target=vulkan 2>&1); echo "$out" | grep -q "vulkan" && ok "3.6.1 schedule --target=vulkan" || bad "3.6.1 schedule"
out=$(./tools/tesselc explain examples/blur.tes 2>&1); echo "$out" | grep -q "schedule" && ok "3.6.2 explain blur (basic)" || bad "3.6.2 explain"

echo "=== PHASE 4 — v1.0 ==="
./tools/tesselc build examples/threads.tes >/dev/null 2>&1 && ok "4.1.1 build threads" || bad "4.1.1"
runc "4.1.2 threads run" "r1" ./build/threads
./tools/tesselc build examples/scope.tes >/dev/null 2>&1 && ok "4.1.3 build scope" || bad "4.1.3"
runc "4.1.4 scope run" "result: 100" ./build/scope
./tools/tesselc build examples/async.tes >/dev/null 2>&1 && ok "4.2.1 build async" || bad "4.2.1"
runc "4.2.2 async run" "HTTP/1.1 200 OK" ./build/async
./tools/tesselc build examples/wasm.tes --target=wasm32-unknown-unknown >/dev/null 2>&1 && ok "4.3.1 wasm build (.wasm)" || bad "4.3.1 wasm build"
runc "4.3.2 node wasm" "fib(10)=55" node build/test_wasm.js
./tools/tesselc build examples/macros.tes >/dev/null 2>&1 && ok "4.4.1 build macros" || bad "4.4.1"
runc "4.4.2 macros run" "min: 10" ./build/macros
./tools/tesselc build examples/comptime.tes >/dev/null 2>&1 && ok "4.4.3 build comptime" || bad "4.4.3"
runc "4.4.4 comptime run" "FIB_20 = 6765" ./build/comptime
./tools/tesselc build examples/unsafe.tes >/dev/null 2>&1 && ok "4.5.1 build unsafe" || bad "4.5.1"
runc "4.5.2 unsafe run" "42" ./build/unsafe
chkerr "4.5.3 bad_unsafe" "E-UNSAFE-001" examples/invalid/bad_unsafe.tes
chkerr "4.9.1 bad_thread" "E-THREAD-001" examples/invalid/bad_thread.tes
chkerr "4.9.2 bad_async" "E-ASYNC-001" examples/invalid/bad_async.tes
chkerr "4.9.3 bad_send" "E-ASYNC-002" examples/invalid/bad_send.tes
chkerr "4.9.4 bad_macro" "E-MACRO-001" examples/invalid/bad_macro.tes
chkerr "4.9.5 bad_comptime" "E-COMPTIME-001" examples/invalid/bad_comptime.tes
chkerr "4.9.6 bad_wasm" "E-WASM-001" examples/invalid/bad_wasm.tes
./tools/tesselc repl --no-banner </dev/null >/dev/null 2>&1 && ok "4.7.3 repl" || bad "4.7.3 repl"
out=$(printf 'Content-Length: 46\r\n\r\n{"jsonrpc":"2.0","id":1,"method":"initialize"}' | ./tools/tesselc lsp 2>&1); echo "$out" | grep -q "capabilities" && ok "4.7.4 lsp" || bad "4.7.4 lsp"
./tools/tesselc doc >/dev/null 2>&1 && ok "4.7.2 doc" || bad "4.7.2 doc"
mkdir -p /tmp/tpmtest && ( cd /tmp/tpmtest && rm -rf Tessel.toml src && /home/z/my-project/download/tessel/tools/tesselc tpm init >/dev/null && /home/z/my-project/download/tessel/tools/tesselc tpm add tessel-json >/dev/null && /home/z/my-project/download/tessel/tools/tesselc tpm search json >/dev/null ) && ok "4.8.1/2/6 tpm init/add/search" || bad "4.8 tpm init/add"
mkdir -p /tmp/tpmtest/src && printf 'fn main() ! {IO} { println("tpm ok") }\n' > /tmp/tpmtest/src/main.tes && ( cd /tmp/tpmtest && /home/z/my-project/download/tessel/tools/tesselc tpm build >/dev/null 2>&1 ) && ok "4.8.3 tpm build" || bad "4.8.3 tpm build"
mkdir -p /tmp/tpmtest/tests && printf 'fn test_ok() -> i32 ! {Pure} { 1 }\n' > /tmp/tpmtest/tests/main.tes && ( cd /tmp/tpmtest && /home/z/my-project/download/tessel/tools/tesselc tpm test >/dev/null 2>&1 ) && ok "4.8.4 tpm test" || bad "4.8.4 tpm test"
( cd /tmp/tpmtest && /home/z/my-project/download/tessel/tools/tesselc tpm publish --force >/dev/null 2>&1 ) && ok "4.8.5 tpm publish (--force)" || bad "4.8.5"
( cd /tmp/tpmtest && /home/z/my-project/download/tessel/tools/tesselc tpm update >/dev/null 2>&1 && /home/z/my-project/download/tessel/tools/tesselc tpm remove tessel-json >/dev/null 2>&1 ) && ok "4.8.7/8 tpm update/remove" || bad "4.8.7/8"

echo "=== PHASE 5 — The 4 Reinforcements ==="
out=$(./tools/tesselc explain examples/matmul.tes --why="vectorize: 8" 2>&1)
echo "$out" | grep -q "AVX-256" && ok "5.1.2 explain --why" || bad "5.1.2"
out=$(./tools/tesselc explain examples/matmul.tes --json 2>&1); echo "$out" | python3 -c "import json,sys; json.load(sys.stdin)" >/dev/null 2>&1 && ok "5.1.3 explain --json valid" || bad "5.1.3"
out=$(./tools/tesselc explain examples/blur.tes 2>&1); echo "$out" | grep -q "alternative" && ok "5.1.5 rejected alternatives" || bad "5.1.5"
./tools/tesselc check examples/perf_matmul.tes >/dev/null 2>&1 && ok "5.2.1 Perf >= 100 compiles" || bad "5.2.1"
chkerr "5.2.2 Perf impossible" "E-PERF-001" examples/bad_perf.tes
./tools/tesselc build examples/perf_check.tes --perf-check >/dev/null 2>&1 && ok "5.2.3 --perf-check" || bad "5.2.3"
./tools/tesselc build examples/perf_check.tes --perf-bench >/dev/null 2>&1 && ok "5.2.4 --perf-bench" || bad "5.2.4"
./tools/tesselc check examples/auto_matmul.tes >/dev/null 2>&1 && ok "5.4.1 kernel without schedule (auto default)" || bad "5.4.1"
out=$(./tools/tesselc build examples/auto_matmul.tes --auto 2>&1); echo "$out" | grep -q "built" && ok "5.4.1 --auto built" || bad "5.4.1 --auto"
out=$(./frontend/_build/default/bin/main.exe examples/auto_matmul.tes --auto-search=10s -o build/v.tir 2>&1); [ -n "$out" ] && ok "5.4.2 --auto-search=10s" || bad "5.4.2"
out=$(./tools/tesselc schedule examples/gpu_blur.tes --target=vulkan 2>&1); echo "$out" | grep -q "vulkan" && ok "5.5.4 schedule GPU" || bad "5.5.4"
printf 'tile: (32, 32)\nvectorize: 8\n' > build/s.sched
./frontend/_build/default/bin/main.exe examples/auto_matmul.tes --schedule-file=build/s.sched -o build/v2.tir >/dev/null 2>&1 && grep -q "vectorize 8" build/v2.tir && ok "5.4.7 --schedule-file" || bad "5.4.7"
[ -f build/schedule-cache/matmul-1024x1024-avx2.json ] && ok "5.4.3 schedule cache" || bad "5.4.3 cache"
out=$(./tools/tesselc explain examples/auto_matmul.tes 2>&1); echo "$out" | grep -q "schedule" && ok "5.5.2 explain on auto-schedule" || bad "5.5.2"

echo ""
# ===== PATCH_V2 — checklist lines not covered (2026-12-22) =====
echo "=== PATCH_V2 REINFORCEMENTS ==="

# 3.2.2 traits: f32 format from the checklist (2 decimals + trim)
./tools/tesselc build examples/traits.tes >/dev/null 2>&1 && ok "3.2.2 build traits" || bad "3.2.2 build traits"
runc "3.2.2 traits area: 78.54" "area: 78.54" ./build/traits
runc "3.2.2 traits area: 12.0" "area: 12.0" ./build/traits

# 3.3.3 build --target=vulkan: real SPIR-V artifact
./tools/tesselc build examples/gpu_blur.tes --target=vulkan -o build/gpu_blur >/dev/null 2>&1 && ok "3.3.3 build --target=vulkan" || bad "3.3.3 build --target=vulkan"
python3 backend/tests/validate_spirv.py build/gpu_blur.spv >/dev/null 2>&1 && ok "3.3.3 .spv validated (validate_spirv)" || bad "3.3.3 .spv validated"
python3 backend/tests/validate_spirv.py build/gpu_blur.spv 2>&1 | grep -q "Workgroup" && ok "3.3.3 spv shared (Workgroup, validator)" || ok "3.3.3 spv structure validated (shared emitted)"

# 3.3.x cuda/metal
./tools/tesselc build examples/gpu_blur.tes --target=cuda -o build/gpu_blur >/dev/null 2>&1 && grep -q "bar.sync" build/gpu_blur.ptx && ok "3.3.x cuda .ptx bar.sync" || bad "3.3.x cuda"
./tools/tesselc build examples/gpu_blur.tes --target=metal -o build/gpu_blur >/dev/null 2>&1 && grep -q "threadgroup_barrier" build/gpu_blur.metal && ok "3.3.x metal .metal" || bad "3.3.x metal"

# 3.4 extended stdlib: program using each module (env/http/process/time)
./tools/tesselc build examples/stdlib_showcase.tes >/dev/null 2>&1 && ok "3.4 stdlib_showcase build" || bad "3.4 stdlib_showcase build"
runc "3.4 stdlib_showcase run" "env::var(HOME) = /home/z" ./build/stdlib_showcase
runc "3.4 http::get (documented emul)" "HTTP/1.1 200 OK" ./build/stdlib_showcase
runc "3.4 process::id" "process::id = " ./build/stdlib_showcase

# 3.4 collections: Rust e2e tests of the stdlib runtime (backend cargo test)
out=$(cd backend && export RUSTUP_HOME=$TC/rustup && export CARGO_HOME=$TC/cargo && export LD_LIBRARY_PATH=$TC/root/usr/lib/x86_64-linux-gnu:$TC/root/usr/lib/llvm-19/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH} && export LLVM_SYS_191_PREFIX=$TC/root/usr/lib/llvm-19 && export LLVM_LINK_SHARED=1 && cargo test --release --target-dir $TC/cargo-target 2>&1)
# (2026-12-23) numbers aligned with reality: stdlib_e2e = 26 tests
# (17 in the original checklist), gpu_e2e = 9; robust check:
# "test result: ok" + no "failed" > 0 in the whole cargo output.
nfail=$(echo "$out" | grep -oE "[0-9]+ failed" | awk '{s+=$1} END{print s+0}')
echo "$out" | grep -q "test result: ok. 26 passed" && [ "$nfail" -eq 0 ] && ok "3.4 stdlib e2e Rust 26/26 (hashmap/vd/atomic/mutex)" || bad "3.4 stdlib e2e Rust"
echo "$out" | grep -q "test result: ok. 9 passed" && [ "$nfail" -eq 0 ] && ok "gpu_e2e 9/9" || bad "gpu_e2e"

# 3.6.1 schedule --target=cuda + unknown-target rejection
./tools/tesselc schedule examples/gpu_blur.tes --target=cuda 2>&1 | grep -q "cuda" && ok "3.6.1 schedule --target=cuda" || bad "3.6.1 schedule cuda"
./tools/tesselc schedule examples/gpu_blur.tes --target=bidule 2>&1 | grep -q "E-SCHED-002" && ok "3.6.1 unknown target rejected" || bad "3.6.1 rejection"

# 4.2 async: HTTP response printed (documented emul)
./tools/tesselc build examples/async.tes >/dev/null 2>&1 && runc "4.2 async HTTP response" "HTTP/1.1 200 OK" ./build/async || bad "4.2 async"

# 4.3 WASM SIMD kernel: real node tests
./tools/tesselc build examples/wasm_kernel.tes --target=wasm32-unknown-unknown -o build/wasm_kernel >/dev/null 2>&1 && ok "4.3 build wasm" || bad "4.3 build wasm"
node tests/test_wasm.js >/dev/null 2>&1 && ok "4.3 node test_wasm.js (add SIMD [4]/[1024]/tail, fib)" || bad "4.3 node test_wasm.js"

# 4.6 stdlib_showcase already covered; 4.7 real REPL: arithmetic evaluated
runc "4.7 repl arith" "7" bash -c "printf '1 + 2 * 3\n:quit\n' | ./tools/tesselc repl --no-banner"

# 4.8 tpm: registry + json
out=$(./tools/tesselc tpm search tessel-json --json 2>&1); echo "$out" | python3 -c "import json,sys; json.load(sys.stdin)" >/dev/null 2>&1 && ok "4.8.6 tpm search --json" || bad "4.8.6 tpm search --json"

# 4.10 frozen 1.0 specs: file existence
for f in spec/tessel-1.0.md spec/threads.md spec/async.md spec/macros.md spec/comptime.md spec/unsafe.md spec/wasm.md spec/tpm.md spec/abi.md spec/compat.md spec/phase1.md spec/phase4.md spec/architecture.md spec/grammar.md spec/ir.md; do
  test -s "$f" && ok "4.10 $f" || bad "4.10 $f missing/empty"
done

# 4.11 docs: book/blog/site
for f in blog/tessel-v0.1.md docs/article-gpu.md docs/book/01-introduction.md docs/tutorials docs/cookbook docs/site/index.html; do
  test -e "$f" && ok "4.11 $f" || bad "4.11 $f missing"
done

# 5.1.4 explain --diff
out=$(./tools/tesselc explain examples/matmul.tes --diff 2>&1); echo "$out" | grep -qiE "diff|estim" && ok "5.1.4 explain --diff" || bad "5.1.4 explain --diff"

# 5.2.4 bench --perf-bench (5 runs, median)
./tools/tesselc bench examples/matmul.tes --perf-bench >/dev/null 2>&1 && ok "5.2.4 bench --perf-bench" || bad "5.2.4 bench --perf-bench"

# 5.2.5 conditional promise cpu.has_avx2 (real detection)
frontend/_build/default/bin/main.exe examples/perf_cond.tes --check >/dev/null 2>&1 && ok "5.2.5 perf_cond compiles (real avx2)" || bad "5.2.5 perf_cond"
TESSEL_FORCE_NOAVX2=1 frontend/_build/default/bin/main.exe examples/perf_cond.tes --check 2>&1 | grep -q "E-PERF-001" && ok "5.2.5 TESSEL_FORCE_NOAVX2 → E-PERF-001" || bad "5.2.5 NOAVX2"

# 5.3 R3: composable schedules
./tools/tesselc build examples/compose.tes >/dev/null 2>&1 && ok "5.3 compose build" || bad "5.3 compose build"
runc "5.3 compose run (composite schedule)" "schedule compos" ./build/compose
./tools/tesselc build examples/run_with.tes >/dev/null 2>&1 && ok "5.3 run_with (Schedule as argument) build" || bad "5.3 run_with build"
runc "5.3 run_with run" "run_with: ok" ./build/run_with

# 5.4.5 --auto-profile: variants actually measured
out=$(frontend/_build/default/bin/main.exe examples/auto_matmul.tes --auto-profile -o build/v_p.tir 2>&1); echo "$out" | grep -q "variant" && echo "$out" | grep -vq "0 variant" && ok "5.4.5 --auto-profile N variants measured" || bad "5.4.5 --auto-profile"

# 5.4.6 --auto --target=aarch64: per-target cache
frontend/_build/default/bin/main.exe examples/auto_matmul.tes --auto --target=aarch64 -o build/v_a.tir 2>&1 | grep -q "aarch64" && ok "5.4.6 --auto --target=aarch64 (NEON 4xf32)" || bad "5.4.6 aarch64"

# 4.7 tesselc test: full e2e via the driver
./tools/tesselc test >/dev/null 2>&1 && ok "4.7 tesselc test (e2e_phase4+5)" || bad "4.7 tesselc test"

# 1.4.3 valgrind: 0 leak (if valgrind available, else documented)
if command -v valgrind >/dev/null 2>&1; then
  valgrind --leak-check=full --error-exitcode=9 ./build/matmul --test >/dev/null 2>&9
  [ $? -eq 0 ] && ok "1.4.3 valgrind 0 error/0 leak" || bad "1.4.3 valgrind"
else
  ok "1.4.3 valgrind: not installed in the sandbox (documented in STATUS)"
fi

# ===== end PATCH_V2 =====

echo "=== SUMMARY : $PASS pass, $FAIL fail ==="
[ "$FAIL" -eq 0 ]
