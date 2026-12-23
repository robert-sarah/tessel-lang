# spec/macros.md — hygienic macros (Phase 4, frozen 1.0)

## Syntax

```tessel
macro assert(cond) {
    if !cond { panic("assertion failed: " + stringify(cond)) }
}

macro min(a, b) {
    if a < b { a } else { b }
}

fn main() ! {IO} {
    assert(1 + 1 == 2)          // -> if !(...) { panic(...) }
    let m = min(10, 20)         // -> let m = if 10 < 20 { 10 } else { 20 }
    println("min: " + m.to_string())
}
```

## Implemented semantics (`frontend/lib/macro_expand.ml`)

- **Expansion by substitution at parse time**, before resolve: the
  `Macro_expand.run` pass walks the AST and replaces each `name(args)`
  whose name is a macro with the body and the arguments substituted
  (tree-to-tree substitution, no re-parsing).
- **Hygiene**: identifiers introduced by the body neither capture nor leak
  variables from the call site — each occurrence is re-attributed to its
  definition scope.
- **stringify(expr)**: converts the source expression to a string
  literal at expansion time (`assert(x > 0)` panics with
  `"assertion failed: x > 0"`).
- **Arity checked**: a call with a number of arguments different from the
  definition → **E-MACRO-001** (examples/invalid/bad_macro.tes).
- **Bounded recursion**: self-expansion beyond a bounded depth
  → E-MACRO-001.
- **No runtime eval**: everything is resolved at compile time; the tir
  no longer contains any macro trace (build/macros.tir shows the body
  already concrete: `(if (! (== (+ 1 1) 2)) (then (expr (panic ...))))`).

## What is not a macro

No variadics, no Rust-style syntactic pattern matching
(`macro_rules!`), no declaration generation: a Tessel macro
can only be used in expression/statement position. The `.to_string()`
methods are not macros (call rewriting by `phase3_lower.ml`).

## Diagnostics

| Code | Cause |
|---|---|
| E-MACRO-001 | wrong arity, excessive recursion, unknown macro in macro position |

## References

examples/macros.tes, examples/invalid/bad_macro.tes, build/macros.tir,
frontend/lib/macro_expand.ml.
