# Tessel Cookbook — async and WASM

Recipes: problem -> .tes code -> explanation. Every
construct used is parsed and compiled (see spec/grammar.md).


## 1. Async task

**Problem.** Emulated async.

```tessel
let h = thread::spawn(|| fetch(url))
let code = h.join()
```

**Explanation.** Task = thread; no cooperative scheduler in 1.0.


## 2. Contextual await

**Problem.** Protected await.

```tessel
# bad_async.tes -> E-ASYNC-001 (await outside context)
```

**Explanation.** .await requires a spawned task inside the fn.


## 3. Channel

**Problem.** Controlled send.

```tessel
# bad_send.tes -> E-ASYNC-002 (send without channel)
```

**Explanation.** send requires a channel declared inside the fn.


## 4. Emulated HTTP

**Problem.** Simulated response.

```tessel
fn fetch(url: String) -> i32 ! {Pure} { 200 }
```

**Explanation.** std::net::http is an emulation: no socket in 1.0.


## 5. Wasm fn

**Problem.** Browser target.

```tessel
fn fib(n: i32) -> i32 ! {Wasm} { if n < 2 { n } else { fib(n-1) + fib(n-2) } }
```

**Explanation.** Pure + scalars; a direct emitter without LLVM.


## 6. Multi-exports

**Problem.** Export everything.

```tessel
tesselc build examples/wasm.tes --target=wasm32-unknown-unknown -o build/wasm
```

**Explanation.** --wasm without a name = all the `! {Wasm}` fns.


## 7. Named export

**Problem.** A single fn.

```tessel
tesselc build examples/wasm.tes --wasm fib
```

**Explanation.** Minimal export for the JS bundle.


## 8. Node test

**Problem.** Verify.

```tessel
node build/test_wasm.js
```

**Explanation.** fib 55/6765, f64 average 5.5, f32 hypotenuse 25.


## 9. f64 in WASM

**Problem.** Floats.

```tessel
fn average(a: f64, b: f64) -> f64 ! {Wasm} { (a + b) / 2.0 }
```

**Explanation.** Real conversions: f64.convert_i32_s, f32.demote_f64.


## 10. Wasm forbidden

**Problem.** No tensors.

```tessel
fn f(x: Tensor<f32, [N]>) -> f32 ! {Wasm} { ... }   // E-WASM-001
```

**Explanation.** Non-scalar types or impurity -> E-WASM-001.
