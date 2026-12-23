# Tessel Cookbook — unsafe and attributes

Recipes: problem -> .tes code -> explanation. Every
construct used is parsed and compiled (see spec/grammar.md).


## 1. unsafe fn

**Problem.** Low-level fn.

```tessel
unsafe fn deref_raw(v: i32) -> i32 {
    // SAFETY: valid value, integer control preserved
    v
}
```

**Explanation.** The SAFETY comment is required (justification of the invariant).


## 2. Unsafe block

**Problem.** Delimited zone.

```tessel
unsafe {
    let y = deref_raw(x)
    println(y.to_string())
}
```

**Explanation.** Allows calling unsafe fns without contaminating the enclosing fn.


## 3. Empty block rejected

**Problem.** No decorative unsafe.

```tessel
# bad_unsafe.tes -> E-UNSAFE-001
```

**Explanation.** An unsafe without any operation is an error.


## 4. Mandatory SAFETY

**Problem.** Documenting.

```tessel
// SAFETY: ptr aligned, non-null
```

**Explanation.** unsafe_check requires the justification; otherwise E-UNSAFE-001.


## 5. No raw pointers

**Problem.** Limitation.

```tessel
// *const T does not exist in 1.0
```

**Explanation.** The grammar does not produce *const/*mut: reserved.


## 6. No FFI

**Problem.** Limitation.

```tessel
// extern C not exposed in 1.0
```

**Explanation.** External FFI and inline assembly are reserved.


## 7. Attribute not consumed

**Problem.** Actual state.

```tessel
// #[inline] tokenized but not parsed -> E-PARSE-001
```

**Explanation.** ATTR is lexed, no production consumes it; alternative: LLVM -O3.


## 8. Built-in benchmark

**Problem.** Instead of #[bench].

```tessel
./build/matmul --bench
```

**Explanation.** The embedded harness measures scheduled vs naive.


## 9. Built-in test

**Problem.** Instead of #[test].

```tessel
./build/matmul --test
```

**Explanation.** The --test harness checks the canonical sizes.


## 10. e2e suite

**Problem.** Instead of a global #[test].

```tessel
tesselc test
```

**Explanation.** Runs e2e_phase4.sh + e2e_phase5.sh.
