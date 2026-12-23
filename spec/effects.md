# Tessel — the effects system

Static tracking of effects, the `! { ... }` clause, algebraic effects and
handlers. Code: `frontend/lib/effects.ml` (synthesis/union),
`phase3_lower.ml` (handler desugaring), `phase4_check.ml` (E-HANDLER-001);
grammar: `effect_def`, `handle_expr`, keywords
`effect, handle, with, resume, abort`.

## 1. Built-in effects

In `ast.ml`, printed by `effects.ml string_of_eff`: `Pure`, `Panic`,
`IO`, `Alloc`, `FS`, `Random`, `Timeout`, `Fail`, plus `Custom s` (any
name outside the list). Std calls impose their effects via the
`std_effects` table of `types.ml`: `println`/`io::println` → IO;
`io::read_image`/`write_image` → IO+FS+Alloc; `fs::read`/`write` →
FS+Alloc; `fs::exists`/`size` → FS; `String::from`, `str::upper|lower|
reverse|repeat|concat|replace|split_get`, `json::get` → Alloc;
`str::len|contains|starts|ends`, `math::*`, `random::*`,
`time::now/unix_ms` → pure; `time::sleep_ms`, `app::*`, `canvas::*`,
`http::get11` → IO; `thread::spawn/join` and `.join()` → Custom effect
`Threads` (hard-coded in `expr_effs`); `panic(...)` → Panic (desugared
into `tessel_panic`).

## 2. The `! { ... }` clause and checking

A fn without a clause is pure (`feffects = [Pure]`). `check_fn_effects`
synthesizes the effects of the body (`stmt_effs`/`expr_effs`, sorted
deduplicated union) and compares them to the clause:

```
error: missing effect: IO
  = expected: IO, ... (effects clause of the fn)
  = found: IO (effect required by the body)
  = hint: declare `fn main ! { ..., IO }`
```

E-EFFECT-001 (missing effect: `panic` in a pure kernel,
invalid/bad_effect.tes), E-EFFECT-002 (forbidden effect); if the effect comes
from a pipeline, the emitted code is E-PIPE-002 ("pipeline: missing effect `X`
(synthesized by the stages)"). Generated fns (handlers, impls,
monomorphized `x__y`) are excluded from the check: they inherit the
context of their caller.

## 3. Custom effects: `effect Name { op }`

```tessel
effect Log { fn log(msg: String) -> () }
fn greet(name: String) -> () ! {Log} { Log::log("hello " + name) }
```

The call `Log::log` is an `EOpCall(Log, log, args)` (Ast) — it requires
the `Log` effect in the clause of the enclosing fn.

## 4. Handlers: `handle ... with ... in`

Arms `IDENT => fn(params, resume) block` (grammar `handle_arm`). Two
resumptions: `resume(v)` (continues after the operation) and `abort(v)`
(result of the handle). examples/retry.tes shows both:

```tessel
Retry => fn(attempt, err, resume) {
    if attempt < 3 { resume(Ok(())) } else { abort(Err(err)) }
}
```

**Desugaring** (`phase3_lower.ml collect_handlers`): each operation of the
`effect_decl` gives a mangled fn `Effect__op` (e.g. `Log__log`,
`Retry__on_fail`) inserted into `env.fns` and `env.items`; the params of the
handler fn are the `eoparams` of the operation; `resume(v)`/`abort(v)` are
rewritten as `SReturn v` (recursively in if/while/loop/match/handle/
unsafe); on the expression side, `EOpCall(eff, op, ...)` becomes
`ECall(eff ^ "__" ^ op, args)` when the mangled fn exists. Errors:
E-HANDLER-001 (malformed handler, invalid resumption branch),
E-EFFECT-003 (handler for an effect never raised, invalid/bad_handler2.tes),
E-EFFECT-004 (`resume` outside a handler, invalid/bad_resume.tes).

## 5. Schedule-as-effect and polymorphism

The grammar also accepts `handle expr with <sched_lit> in block`
(`SSchedHandle { hscrut; hsched; hin; hloc }` in ast.ml) — a schedule
"manipulates" execution the way a handler manipulates an effect; `effects.ml`
traverses it like a `SHandle` and `handled_effects` records no
effect for it. No effect variables in the Koka sense; the practical
polymorphism comes from: (1) `expr_effs`, which lifts the effects of the
called fns (`env.fns → f.feffects`), so a generic fn inherits the
effects of its instantiation; (2) the union of effects (`eff_union`) over
`EBin/EPow/EPipe` and the `if/match/while` branches. `fail(expr)`/`Fail`
exist in the grammar; `Random`/`Timeout` are declarable but not
synthesized by the current std table.

## 6. Verification

```sh
# (requires dune, cargo and LLVM 19 tools on PATH)
cd frontend && dune build @default && cd ..
frontend/_build/default/bin/main.exe examples/effects.tes --check
./tools/tesselc build examples/retry.tes && ./build/retry
./tools/tesselc check examples/invalid/bad_resume.tes   # E-EFFECT-004
./tools/tesselc check examples/invalid/bad_handler.tes  # E-HANDLER-001
```
