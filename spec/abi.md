# spec/abi.md — Native ABI and generated symbols (Phase 4, frozen 1.0)

## Calling convention

All codegen goes through the **LLVM C ABI** (inkwell): fns and
kernels are C-ABI functions, linked with `clang -O3 -no-pie -lm`.

## Symbols generated per scheduled kernel

| Symbol | Purpose |
|---|---|
| `tessel_kernel_<name>_range(lo, hi, ...)` | tiled/vectorized/parallel variant of the schedule |
| `tessel_naive_<name>(...)` | reference naive variant (no tiling) |
| `tessel_user_main` | `fn main` of the program (no-argument mode of the harness) |

The harness embedded in every kernel binary:
- `--test`: runs the kernel on the validation sizes
  ([4,4]×[4,4], [32,32]×[32,32], [1024,1024]×[1024,1024] for matmul)
  and prints `correct`;
- `--bench`: times (monotonic clock_gettime) 3 executions of the
  scheduled kernel vs the built-in naive variant at the largest size,
  keeps the minimum, prints `-> X.XXx`;
- no-argument mode: calls `tessel_user_main` (the v0.2 fns and the
  kernels coexist in a single binary).

## Threads ABI

- Heap argument buffer: **one 8-byte slot per argument** (i32/bool/u8
  widened to i64; f32/f64 by bits; struct by StructPtr pointer;
  Vec/String by header pointer);
- thread result: a **tagged `[i64 value, i64 tag]`** buffer read by
  `tessel_thread_join` (tag 0 = value, ≠ 0 = propagated panic).

## Runtime representations (tessel-stdlib)

- String: `{ptr u8, len i32}` (UTF-8 bytes, LLVM `tessel_str_*` helpers);
- Vec<T>: `{ptr T, len i64, cap i64}`;
- Option<T>: `{tag i8, payload T}`;
- Result<T, E>: `{tag i8, 24-byte aligned payload}`.

## FFI boundary

The generated symbols are C-ABI: a C program can call
`tessel_kernel_matmul_range` directly (that is how the
`bench/naive_*.c` harness is compared symmetrically). No complex
struct passing: tensors go through `{ptr, dims...}`.

## References

backend/crates/tessel-codegen/src/lib.rs, kernel.rs, schedule.rs,
user.rs; spec/threads.md (marshaling); BENCHMARKS.md (methodology).
