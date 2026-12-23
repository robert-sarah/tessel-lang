# Tessel Cookbook — macros and comptime

Recipes: problem -> .tes code -> explanation. Every
construct used is parsed and compiled (see spec/grammar.md).


## 1. assert macro

**Problem.** Debug assertion.

```tessel
macro assert(cond) {
    if !cond { panic("assertion failed: " + stringify(cond)) }
}

assert(1 + 1 == 2)
```

**Explanation.** Hygienic expansion at parse time; stringify captures the source.


## 2. min macro

**Problem.** Generic min.

```tessel
macro min(a, b) { if a < b { a } else { b } }

let m = min(10, 20)
```

**Explanation.** Tree-to-tree substitution; no trace in the TIR.


## 3. Macro with an effect

**Problem.** Panicking.

```tessel
macro check(x) { if x < 0 { panic("negative") } }
```

**Explanation.** The macro may raise effects if the call site declares them.


## 4. Comptime fib

**Problem.** Compile-time function.

```tessel
comptime fn fib(n: i32) -> i32 {
    if n < 2 { n } else { fib(n-1) + fib(n-2) }
}
```

**Explanation.** Interpreter of the pure subset (comptime_eval.ml).


## 5. Comptime const

**Problem.** Computed constant.

```tessel
const FIB_20: i32 = comptime fib(20)
```

**Explanation.** 6765 baked into the binary; trace (const :i32FIB_20 ...) in the TIR.


## 6. Comptime table

**Problem.** Derived tables.

```tessel
comptime fn sq(n: i32) -> i32 { n * n }
const SQ16: i32 = comptime sq(16)
```

**Explanation.** Ideal for tile sizes, dimensions.


## 7. Impurity rejected

**Problem.** Purity.

```tessel
# bad_comptime.tes -> E-COMPTIME-001
```

**Explanation.** I/O, time and randomness are forbidden in comptime.


## 8. Macro arity

**Problem.** Arity error.

```tessel
# bad_macro.tes -> E-MACRO-001
```

**Explanation.** Number of arguments != definition.


## 9. Comptime + Wasm

**Problem.** WASM sizing.

```tessel
const LIMIT: i32 = comptime fib(10)   // 55
```

**Explanation.** Pure `! {Wasm}` fns are comptime-compatible.


## 10. Hygiene

**Problem.** No capture.

```tessel
macro m(x) { let y = x + 1
y }
let y = 10
let r = m(5)   // r = 6, the outer y is untouched
```

**Explanation.** The body's identifiers stay in the definition scope.
