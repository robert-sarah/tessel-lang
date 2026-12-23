# Programming Tessel — Chapter 10: Modules and imports

Three mechanisms make up Tessel modules:

```tessel
// math.tes
pub fn add(a: i32, b: i32) -> i32 { a + b }
mod internal {
    pub fn helper() -> i32 { 42 }
}
pub fn compute() -> i32 { internal::helper() }

// main.tes
import "./math.tes" as math
use math::add

fn main() ! {IO} {
    println(add(1, 2).to_string())
    println(math::compute().to_string())
}
```

- `pub` exports; without `pub`, the member is private to the module (external call -> E-MOD-001);
- `mod name { ... }` inline: members are hoisted with mangling (`internal__helper`);
- `import "./f.tes" as m` compiles the imported file, `use m::add` creates an alias to the bare name;
- qualified calls `math::compute()` resolve to the imported fn.

Errors: E-IMPORT-001 (import not found), E-IMPORT-002 (wrong module extension — Tessel modules end in `.tes`). See `examples/modules.tes` + `examples/math.tes`: the TIR contains the hoisted `internal__helper`.
