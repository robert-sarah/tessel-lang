# Tessel — modules and imports

Three mechanisms: inline `mod`, `pub` (visibility), `import "path.tes"
as alias`. Code: `frontend/lib/resolve.ml` (import fusion,
`env.aliases`), `frontend/lib/module_check.ml` (E-MOD-001/002),
`phase3_lower.ml` (mangling).

## 1. Syntax (grammar: mod_def, use_decl)

```tessel
// examples/math.tes — imported module
pub fn add(a: i32, b: i32) -> i32 { a + b }
mod internal { pub fn helper() -> i32 { 42 } }
pub fn compute() -> i32 { internal::helper() }

// examples/modules.tes — importer
import "./math.tes" as math
use math::add
fn main() ! {IO} {
    println(add(1, 2).to_string())        // `use`: unqualified call
    println(math::compute().to_string())  // qualified via the alias
}
```

`import "./x.tes" as m` parses the file (via `Parse_driver.parse_file`) and
merges its items; the alias is recorded in `env.aliases` (alias →
path of the `.tes`). `use m::f`: shortcut for an unqualified call. `mod
internal { ... }`: inline module. Without `pub`: private.

## 2. Resolution and mangling

Module fns are mangled `mod__fn` (phase3_lower.ml, header
"modules -> mangled names"). Qualified calls go through:
`EOpCall(m, f, ...)` (AST form of `m::f`), rewritten as `ECall("m__f",
args)`, or a literal `ECall("m::f")` split by `split_qualified`
(`String.split_on_char ':'`); `has_fn` looks at `env.Resolve.fns` **and**
the `FItem`s of `env.items` ("for mangled imports");
`is_std_prefix` — std prefixes (`io`, `fs`, `math`, `str`, `http`,
`net`, `json`, `collections`, `thread`, `async`, `Mutex`, `BTreeMap`…)
are never user modules: `math::sqrt` remains a std call
typed by `std_ty`. Caution: `m::f` is also the syntax of effect
operations (`Log::log`); a qualified call that is neither std nor a module
falls into the effect path (E-EFFECT-002 if the effect is missing).

## 3. module_check.ml — the two checks

Hooked from `Phase4_check.run` (no change to the driver
`bin/main.ml`).

**E-MOD-001 — visibility violated.** `import_tables` re-parses each imported
file (alias ≠ "main", path resolved from the directory of the main
file, `Resolve.norm_path`) and builds `alias -> [(fn, pub)]`.
`check_visibility` walks the expressions: a call `m::f` where `f` is
present with `pub = false` in `m` →

```
error[E-MOD-001]: visibility violated: `math::secret` is a private fn of module `math`
  = expected: public fn (called from another module)
  = found: private fn (`fn secret` without `pub` in math.tes)
  = hint: mark `pub fn secret` in math.tes, or call a public fn
```

Counter-example: `examples/invalid/bad_module2.tes` (+ `privlib.tes`,
`modlib.tes`). E-IMPORT-001: imported module not found
(invalid/bad_module.tes); E-IMPORT-002: extension on the path
(`resolve.ml`, `mod::extend` forbidden).

**E-MOD-002 — call cycle between modules.** Detects two fns of different
modules calling each other (`a::f -> b::g -> a::f`).

## 4. Limitations

The E-MOD-001 check only looks at the fns (`FItem`) of the imported
`.tes` files, not structs/impls; names containing `_` (mangled) are
excluded; imports are resolved relative to the directory of the main file
(`Resolve.dir_of`) — no package directory (packaging goes through
`tpm`, spec/tpm.md).

## 5. Verification

```sh
# (requires dune, cargo and LLVM 19 tools on PATH)
cd frontend && dune build @default && cd ..
./tools/tesselc build examples/modules.tes && ./build/modules   # 3 then 42
./tools/tesselc check examples/invalid/bad_module2.tes  # E-MOD-001
./tools/tesselc check examples/invalid/bad_module.tes   # E-IMPORT-001
```
