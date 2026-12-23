# Tessel Cookbook — fns and control flow

Recipes: problem -> .tes code -> explanation. Every
construct used is parsed and compiled (see spec/grammar.md).


## 1. Simple fn

**Problem.** Addition.

```tessel
fn add(a: i32, b: i32) -> i32 { a + b }
```

**Explanation.** Implicit return = last expression; an explicit return is also possible.


## 2. Fn with effects

**Problem.** Entry point.

```tessel
fn main() ! {IO} { println("hi") }
```

**Explanation.** The ! {IO} clause declares the effect; without it, E-EFFECT-001.


## 3. If/else

**Problem.** Branch.

```tessel
fn abs(x: i32) -> i32 { if x < 0 { -x } else { x } }
```

**Explanation.** if works in both expression and statement position.


## 4. While

**Problem.** Conditional loop.

```tessel
fn sum_to(n: usize) -> usize {
    let mut s = 0
    let mut i = 0
    while i < n { s = s + i; i = i + 1 }
    s
}
```

**Explanation.** let mut + assign; the TIR emits (while (< i n) (assign s ...) ...)


## 5. For in

**Problem.** Iterate over a collection.

```tessel
fn main() ! {IO, Alloc} {
    let parts = "a b c".split(" ")
    for p in parts { println(p) }
}
```

**Explanation.** for x in vec iterates over Vec / String parts.


## 6. Match Result

**Problem.** Handle an error.

```tessel
match divide(10.0, 2.0) {
    Ok(v) => println("result: {v}"),
    Err(e) => println("error: {e}"),
}
```

**Explanation.** Exhaustive match is mandatory (E-MATCH-001); {v} interpolation.


## 7. Match Option

**Problem.** Option.

```tessel
match o { Some(v) => println(v.to_string()), None => println("none") }
```

**Explanation.** None must be covered, otherwise E-MATCH-001 + hint.


## 8. ? propagation

**Problem.** Propagate an error.

```tessel
let r1 = h1.join()?
```

**Explanation.** ? unwraps and propagates; the TIR emits (? (call ...)).


## 9. Closures

**Problem.** Zero-argument closure.

```tessel
let h = thread::spawn(|| compute(100))
```

**Explanation.** || closure || expr: used by thread::spawn.


## 10. as cast

**Problem.** Explicit conversion.

```tessel
let f = x as f32
```

**Explanation.** as f32/i32/u8...; the TIR emits (as f32 e).


## 11. Bitwise

**Problem.** Bit operations.

```tessel
let m = (a & 0xFF) | (b << 2)
```

**Explanation.** & | ^ ~ << >> are supported in fns.


## 12. Power

**Problem.** Exponentiation.

```tessel
let p = 2 ** 10
```

**Explanation.** The ** operator (math).


## 13. fail/unreachable

**Problem.** Constructor errors.

```tessel
fn f() -> Result<i32, String> ! {} { fail("boom") }
```

**Explanation.** fail(err), unreachable(), todo(); no exceptions.


## 14. Struct literal

**Problem.** Instantiate.

```tessel
let c = Circle { radius: 5.0 }
```

**Explanation.** The TIR emits (structlit Circle (radius 5.0)).


## 15. Method

**Problem.** Call a method.

```tessel
let s = 42.to_string()
```

**Explanation.** Rewritten to a call by the lowering pass; to_string on i32/f32/f64.
