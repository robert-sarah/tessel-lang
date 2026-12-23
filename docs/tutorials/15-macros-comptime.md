# Tutorial 15 — Macros and comptime

`macro assert(cond) { if !cond { panic("assertion failed: " + stringify(cond)) } }` — hygienic expansion before resolve. `comptime fn fib(...) + const FIB_20: i32 = comptime fib(20)` -> 6765 at compile time. Errors: E-MACRO-001 (arity), E-COMPTIME-001 (impurity).
