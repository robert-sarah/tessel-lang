# spec/comptime.md — compile-time evaluation (Phase 4, frozen 1.0)

## Syntax

```tessel
comptime fn fib(n: i32) -> i32 {
    if n < 2 { n } else { fib(n-1) + fib(n-2) }
}

const FIB_20: i32 = comptime fib(20)

fn main() ! {IO} {
    println("FIB_20 = " + FIB_20.to_string())   // FIB_20 = 6765
}
```

## Implemented semantics (`frontend/lib/comptime_eval.ml`)

- Runs **after macro_expand, before resolve**: `Comptime_eval.run_consts`
  evaluates each `const x = comptime f(...)` with an interpreter of the
  pure subset of the language (literals, arithmetic, comparisons,
  if, recursive calls of comptime fns).
- **Purity required**: a comptime fn cannot read I/O, time,
  randomness, or call a non-pure fn → **E-COMPTIME-001**
  (examples/invalid/bad_comptime.tes).
- **Result baked into the binary**: the evaluated value replaces the call
  in the AST; the tir keeps the trace `(const :i32FIB_20 (call fib 20))`
  (build/comptime.tir) and the binary prints the literal constant
  `FIB_20 = 6765`.
- **No I/O in comptime**: no `! {IO}` fn nor `panic` in a
  comptime context.
- **Time limit**: the frontend is guarded by a 60 s driver-side timeout
  (`E-TIMEOUT`) — a non-terminating comptime loop kills the
  frontend; the failure behavior is documented.

## Recommended usage

Table constants, derived tile sizes, factorials/Fibonacci for sizing.
Pure `! {Wasm}` fns are comptime-compatible (same subset).

## Diagnostics

| Code | Cause |
|---|---|
| E-COMPTIME-001 | impure comptime fn (I/O, effects) |

## References

examples/comptime.tes, examples/invalid/bad_comptime.tes,
build/comptime.tir, frontend/lib/comptime_eval.ml.
