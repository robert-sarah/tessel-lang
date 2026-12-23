# Tutorial 14 — Exporting to WASM

Mark your pure fns `! {Wasm}` (i32/f32/f64/bool/u8), then `tesselc build examples/wasm.tes --target=wasm32-unknown-unknown -o build/wasm` and `node build/test_wasm.js`. `--wasm name` exports a single fn. Non-scalar types or impurity -> E-WASM-001.
