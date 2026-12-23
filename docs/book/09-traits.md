# Programming Tessel — Chapter 9: Traits and monomorphization

Traits define statically resolved interfaces:

```tessel
trait Shape {
    fn area(&self) -> f32
}

struct Circle { radius: f32 }
struct Rectangle { width: f32, height: f32 }

impl Shape for Circle {
    fn area(&self) -> f32 { 3.14159 * self.radius * self.radius }
}

fn print_area<T: Shape>(shape: borrow T) {
    println("area: " + shape.area().to_string())
}
```

No vtables: monomorphization instantiates `print_area` per call site (`print_area__Circle`, `print_area__Rectangle`), and `shape.area()` is rewritten to `Circle__area(shape)` by the lowering pass (`frontend/lib/phase3_lower.ml`) according to the static type of the receiver. Associated types (`type Item`) and generic impls (`impl<T: Hash> Hash for Vec<T>`) are supported by the grammar; their extended monomorphization remains partial (see spec/traits.md). Errors: E-TRAIT-001 (incomplete impl), E-TRAIT-002 (unsatisfied bound). See `examples/traits.tes`: the TIR contains `Circle__area`, `Rectangle__area` and the structs.
