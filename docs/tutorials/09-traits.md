# Tutorial 09 — Traits and static dispatch

`trait Shape { fn area(&self) -> f32 }`, two impls (Circle, Rectangle), a generic fn `fn print_area<T: Shape>(shape: borrow T)`. Monomorphization produces `print_area__Circle` / `print_area__Rectangle`. Check in the TIR: `grep Circle__area build/traits.tir`. Missing bound -> E-TRAIT-002.
