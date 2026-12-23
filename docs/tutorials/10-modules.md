# Tutorial 10 — Organizing into modules

`mod internal { pub fn helper() -> i32 { 42 } }` (mangling `internal__helper`), `import "./math.tes" as math` + `use math::add`, qualified calls `math::compute()`. Without `pub` -> private (E-MOD-001). The `.tes` extension is mandatory (otherwise E-IMPORT-002).
