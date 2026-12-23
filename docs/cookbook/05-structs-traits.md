# Tessel Cookbook — structs and traits

Recipes: problem -> .tes code -> explanation. Every
construct used is parsed and compiled (see spec/grammar.md).


## 1. Struct

**Problem.** Declaration.

```tessel
struct Circle { radius: f32 }
```

**Explanation.** Named fields; the TIR emits (struct Circle (field radius f32)).


## 2. Multi-field struct

**Problem.** Two fields.

```tessel
struct Rectangle { width: f32, height: f32 }
```

**Explanation.** (field width f32) (field height f32) in the TIR.


## 3. Field access

**Problem.** Reading self.

```tessel
3.14159 * self.radius * self.radius
```

**Explanation.** The TIR emits (getfield Circle radius self).


## 4. Trait impl

**Problem.** Implementation.

```tessel
impl Shape for Circle {
    fn area(&self) -> f32 { 3.14159 * self.radius * self.radius }
}
```

**Explanation.** Hoisted into fn Circle__area (static dispatch, no vtable).


## 5. Trait with signature

**Problem.** Interface.

```tessel
trait Shape { fn area(&self) -> f32 }
```

**Explanation.** Optional body: a pure declaration is also accepted.


## 6. Bounded generic fn

**Problem.** Generic.

```tessel
fn print_area<T: Shape>(shape: borrow T) {
    println("area: " + shape.area().to_string())
}
```

**Explanation.** Monomorphization per call site: print_area__Circle, etc.


## 7. Call with borrow

**Problem.** Pass by reference.

```tessel
print_area(&c)
```

**Explanation.** The TIR emits (& c); borrow = read-only.


## 8. Multiple bounds

**Problem.** Two bounds.

```tessel
fn f<T: Hash + Eq>(x: T) -> u64 { x.hash() }
```

**Explanation.** Syntax T: Hash + Eq; E-TRAIT-002 if unsatisfied.


## 9. Trait without impl

**Problem.** Pure contract.

```tessel
trait Hash { fn hash(&self) -> u64 }
```

**Explanation.** Declaring a trait without an impl is legal (for future use).


## 10. Structs in threads

**Problem.** Struct marshaling.

```tessel
let h = thread::spawn(|| work(c, 10))
```

**Explanation.** examples/threads_struct.tes: struct Cfg f32x2 + i32 -> r: 20.
