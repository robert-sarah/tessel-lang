# Programming Tessel — Chapter 18: Comptime

`comptime` runs Tessel code at compile time:

```tessel
comptime fn fib(n: i32) -> i32 {
    if n < 2 { n } else { fib(n-1) + fib(n-2) }
}

const FIB_20: i32 = comptime fib(20)

fn main() ! {IO} {
    println("FIB_20 = " + FIB_20.to_string())   // FIB_20 = 6765
}
```

The `comptime_eval.ml` pass interprets the pure subset (literals, arithmetic, comparisons, if, recursion) after macro_expand and before resolve. Rules: purity is mandatory (I/O, time, randomness forbidden -> E-COMPTIME-001), the result is baked into the binary (the TIR keeps `(const :i32FIB_20 (call fib 20))` as a trace), and the driver imposes a 60 s frontend timeout (E-TIMEOUT) for a non-terminating loop. Uses: constant tables, derived tile sizes, sizing. Pure `! {Wasm}` fns are comptime-compatible.
