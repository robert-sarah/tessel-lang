# spec/wasm.md — WebAssembly target (Phase 4/5, frozen 1.0)

## Direct emitter, without LLVM

`backend/crates/tessel-codegen/src/wasm.rs` emits **32-bit** WebAssembly
directly from the tir (the backend does not call LLVM for this target).

## Real features

- Types: **i32, f32, f64, bool, u8** (WTy encoded 0x7F/0x7E/0x7D/0x7C),
  type inference per expression, context-typed literals;
- arithmetic, comparisons, `if` in value position, `while`,
  return-tail, recursive calls, `as` casts with real conversions
  (`f64.convert_i32_s`, `f32.demote_f64`, `i32.wrap_i64`, …);
- multiple exports: `--wasm` without a name exports **all** the
  `! {Wasm}` fns; `--wasm name` exports a single fn.

## Usage

```bash
tesselc build examples/wasm.tes --target=wasm32-unknown-unknown -o build/wasm
# -> build/wasm.wasm ; Node test: build/test_wasm.js
node build/test_wasm.js     # fib 55/6765, f64 mean 5.5, f32 hypotenuse 25
```

## Constraints (E-WASM-001)

A `! {Wasm}` fn must be **pure and scalar-typed**: no IO,
no tensors, no String/Vec as parameter or return
(examples/invalid/bad_wasm.tes). `thread::spawn` is not available
under WASM.

## Honest limitations

- No 64-bit WASM, no WASM threads, no 128-bit SIMD
  (planned Phase 5+, never promised in 1.0);
- no generated JavaScript interop (wasm-bindgen-like reserved): the
  Node test loads the module via the standard WebAssembly API;
- scheduled pipelines/kernels are not exported (kernels
  remain native programs); WASM targets pure utility fns.

## Diagnostics

| Code | Cause |
|---|---|
| E-WASM-001 | impure `! {Wasm}` fn or non-scalar types |

## References

examples/wasm.tes, examples/invalid/bad_wasm.tes, build/wasm.tir
(`(effects Wasm)`), backend/crates/tessel-codegen/src/wasm.rs,
build/test_wasm.js.
