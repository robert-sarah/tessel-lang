# Programming Tessel — Chapter 17: Macros

Macros are declared and used like fns:

```tessel
macro assert(cond) {
    if !cond { panic("assertion failed: " + stringify(cond)) }
}

macro min(a, b) {
    if a < b { a } else { b }
}

fn main() ! {IO} {
    assert(1 + 1 == 2)      // panics with "assertion failed: 1 + 1 == 2" if false
    let m = min(10, 20)     // m = 10
}
```

Properties (`frontend/lib/macro_expand.ml`): expansion by tree-to-tree substitution **before** resolve; hygiene (introduced variables capture nothing and leak nothing); `stringify(expr)` captures the source; arity checked (E-MACRO-001); recursion limited; no trace in the TIR or in the binary — everything is resolved at compile time. Limitations: no variadics, no Rust-style syntactic pattern matching, no declaration generation. A macro can only appear in expression/statement position.
