# Programming Tessel — Chapter 16: WASM

Pure fns compile to 32-bit WebAssembly directly from the TIR, without LLVM (`backend/crates/tessel-codegen/src/wasm.rs`):

```tessel
fn fib(n: i32) -> i32 ! {Wasm} {
    if n < 2 { n } else { fib(n - 1) + fib(n - 2) }
}
fn average(a: f64, b: f64) -> f64 ! {Wasm} { (a + b) / 2.0 }
fn hypotenuse(x: f32, y: f32) -> f32 ! {Wasm} { x * x + y * y }
```

```bash
tesselc build examples/wasm.tes --target=wasm32-unknown-unknown -o build/wasm
node build/test_wasm.js   # fib 55/6765, f64 average 5.5, f32 hypotenuse 25
```

Supported types: i32, f32, f64, bool, u8 (WTy encoding 0x7F/0x7E/0x7D/0x7C), arithmetic, comparisons, `if` in value position, while, `as` casts with real conversions. Exports: `--wasm` exports all `! {Wasm}` fns, `--wasm name` exports a single one. Constraints: the fn must be pure and scalar-typed (otherwise E-WASM-001); no threads or WASM SIMD in 1.0; no generated JS interop (the standard WebAssembly API is enough for the Node test).
