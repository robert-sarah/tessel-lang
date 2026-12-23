# Tessel — traits and monomorphization

Static dispatch: no vtables; each call site instantiates the generic fn
and each method call is resolved to `Type__method`.
Code: `frontend/lib/phase4_check.ml` (E-TRAIT-001/002),
`frontend/lib/phase3_lower.ml` (monomorphization), `frontend/lib/resolve.ml`
(trait/impl/`method_map`).

## 1. Syntax (grammar: trait_def / impl_def)

```tessel
// examples/traits.tes — attested output STATUS.md: area: 78.54 / area: 12.0
trait Shape { fn area(&self) -> f32 }
struct Circle { radius: f32 }
struct Rectangle { width: f32, height: f32 }
impl Shape for Circle {
    fn area(&self) -> f32 { 3.14159 * self.radius * self.radius }
}
impl Shape for Rectangle {
    fn area(&self) -> f32 { self.width * self.height }
}
fn print_area<T: Shape>(shape: borrow T) {
    println("area: " + shape.area().to_string())
}
fn main() ! {IO} {
    let c = Circle { radius: 5.0 }
    let r = Rectangle { width: 3.0, height: 4.0 }
    print_area(&c)
    print_area(&r)
}
```

## 2. Where it is implemented — phase3_lower.ml

1. `collect_slet_types`: `let c = Circle { radius: 5.0 }` (dedicated menhir
   rule `cpu_gpu_sched` — the struct-lit is NOT transformed into a schedule)
   is recorded as `(c, TNamed "Circle")` in the inference env;
   this is what makes static dispatch possible;
2. `mono_name`: at each call of a generic fn, the concrete type of the
   arguments (via `infer`, including through `ERef`/borrow) gives the
   suffix: `print_area` + `Circle` → `print_area__Circle`. The specialized
   copy (params rewritten by `sub_ty`, substitution of generics)
   is added to `env.items` DURING the rewriting and memoized in
   `mono_done` (one copy per instantiation); empty suffix (unknown type)
   → the call is left as is rather than producing a broken `f__`;
3. `EMethod(recv, m, ...)`: `env.method_map (TName, m)` (filled by
   Resolve) returns the mangled name → `ECall("Circle__area", recv :: args)`;
   fallback `tn ^ "__" ^ m`.

Generic fns that are **not instantiated are no longer emitted** into the tir.

## 3. Checks — phase4_check.ml

`check_impls` (E-TRAIT-001): for each `ImItem` (impl), the present methods
are compared to the trait's `trmethods`:

```
error[E-TRAIT-001]: impl Shape for Triangle incomplete: area missing
  = hint: implement `area` in the impl of Triangle
```

`check_trait_bounds` (E-TRAIT-002): every fn with bounded generics
(non-empty `fgenerics`) is recorded; a call with an int literal:

```
error[E-TRAIT-002]: bound not satisfied: `print_area` requires a type
implementing the trait (int literal provided)
  = hint: pass a value of a type that implements the trait
```

## 4. Bounds and interactions

Only bounded form: `fn f<T: Trait>(x: borrow T)`; checked at the call site
by E-TRAIT-002. No where-clauses on traits and no `dyn` — static dispatch
only. Monomorphized copies and impl fns (names `x__y`) are
excluded from `check_fn_effects` in `effects.ml`. On the backend side,
`Type__method`/`f__Type` arrive as ordinary fns of the tir.

## 5. Verification

```sh
# (requires dune, cargo and LLVM 19 tools on PATH)
cd frontend && dune build @default && cd ..
./tools/tesselc build examples/traits.tes && ./build/traits
# area: 78.54
# area: 12.0
./tools/tesselc check examples/invalid/bad_trait.tes       # E-TRAIT-001
./tools/tesselc check examples/invalid/bad_trait_bound.tes # E-TRAIT-002
```
