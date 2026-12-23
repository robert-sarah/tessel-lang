# Tessel Phase 3 — spec (implemented)

Phase 3 = audit: algebraic effects + handlers, traits, inline modules,
3 GPU targets, extension of the `.tir`. Lowering: `frontend/lib/phase3_lower.ml`
("desugaring to the .tir v0.3"); checks in `phase4_check.ml` and
`module_check.ml`. Note: the `.tir` header emitted by `emit_ir.ml` remains
`(version "0.2")` — see spec/ir.md v1.0.

## 1. Algebraic effects + handlers

```tessel
effect Log { fn log(msg: String) -> () }
fn greet(name: String) -> () ! {Log} { Log::log("hello " + name) }
fn main() ! {IO} {
    handle greet("Tessel") with {
        Log => fn(msg, resume) { println("[LOG] " + msg); resume(()) }
    } in { greet("Tessel") }
}
```

(examples/effects.tes). `Log::log` is an effect `EOpCall`, rewritten by
`phase3_lower.ml` into a call to the mangled fn `Log__log` generated from the
handler (`collect_handlers`: `resume(v)`/`abort(v)` → `SReturn v`).
Handler with abort (examples/retry.tes):

```tessel
Retry => fn(attempt, err, resume) {
    if attempt < 3 { resume(Ok(())) } else { abort(Err(err)) }
}
```

Schedule-as-effect: `handle expr with <sched_lit> in block` accepted by the
grammar (`handle_expr`). Details: spec/effects.md.

## 2. Traits (static dispatch via monomorphization)

```tessel
trait Shape { fn area(&self) -> f32 }
impl Shape for Circle { fn area(&self) -> f32 { 3.14159 * self.radius * self.radius } }
fn print_area<T: Shape>(shape: borrow T) { println("area: " + shape.area().to_string()) }
```

(examples/traits.tes → `area: 78.54` / `area: 12.0`). `method_map` resolves
`shape.area()` to `Circle__area`/`Rectangle__area`; `mono_name` copies
the generic fns per call site (`print_area__Circle`) and instantiated but
uncalled fns are not emitted. Details: spec/traits.md.

## 3. Inline modules + imports

```tessel
import "./math.tes" as math
use math::add
fn main() ! {IO} { println(add(1, 2).to_string()); println(math::compute().to_string()) }
```

(examples/modules.tes + math.tes: `pub fn add`, `mod internal { pub fn
helper() }`). Mangling `mod__fn`, checks E-MOD-001/002 in
`module_check.ml` (re-parse of the imported file, pub/priv table). Details:
spec/modules.md.

## 4. GPU — 3 real artifact targets

```tessel
schedule blur = GPU { tile: (32, 32)  shared: true  target: vulkan  boundary: clamp }
```

(examples/gpu_blur.tes). `./tools/tesselc build --target=vulkan|cuda|metal`
emits a **SPIR-V binary module** (header 0x07230203, OpEntryPoint
GLCompute, LocalSize, OpControlBarrier in shared; validated by
`backend/tests/validate_spirv.py`: 1266 words, 277 instructions), a
**PTX** (`.target sm_70`, `bar.sync`, `ld/st.shared`) and **MSL**
(`threadgroup_barrier`). `(shared true)` emitted by `emit_ir.ml`. Device
execution emulated (no GPU in the sandbox, documented). Details: spec/gpu.md.

## 5. Structs and `&self`

Structs arrive with traits (examples/traits.tes: `struct Circle
{ radius: f32 }`, the literal `Circle { radius: 5.0 }` transformed by the
dedicated menhir rule `cpu_gpu_sched` into a typed `let`, feeding
`collect_slet_types` for static dispatch). Enums limited in v1.3
(CHANGELOG 1.3.1).

## 6. Phase 3 error codes (docs/errors.md)

14 new codes, audit target; the "30 codes" of the PDF is reached by
totaling 10+10+14 (Phases 1+2+3) with the co-verified codes E-HANDLER-001,
E-TRAIT-001/002, E-GPU-001/002; STATUS.md attests **38 codes** validated one
by one against examples/invalid/ (docs/errors.md: 47 frontend + E-GPU-005).

| Code | Cause | Counter-example |
|---|---|---|
| E-SHAPE-003 | incompatible broadcasting | invalid/bad_shape2.tes |
| E-SHAPE-004 | tensor rank > 6D | invalid/bad_shape3.tes |
| E-TYPE-004 | call arity | invalid/bad_type2.tes |
| E-TYPE-005 | incompatible return | invalid/bad_ret.tes |
| E-EFFECT-003 | handler for an effect never raised | invalid/bad_handler2.tes |
| E-EFFECT-004 | resumption outside a handler | invalid/bad_resume.tes |
| E-OWN-005 | double `&mut` in the same call | invalid/bad_own2.tes |
| E-SCHED-003 | tile larger than dimensions | invalid/bad_sched2.tes |
| E-PIPE-003 | stage without output type | invalid/bad_pipeline_out.tes |
| E-MOD-001 | visibility violated | invalid/bad_module2.tes |
| E-MOD-002 | call cycle between modules | module_check.ml |
| E-THREAD-002 | join without spawn / double join | invalid/bad_thread2.tes |
| E-ASYNC-003 | await outside async | invalid/bad_async2.tes |
| E-ATTR-001 | unknown `#[...]` attribute | invalid/bad_attr.tes |

## 7. Verification

```sh
# (requires dune, cargo and LLVM 19 tools on PATH)
cd frontend && dune build @default && cd ..
frontend/_build/default/bin/main.exe examples/effects.tes --check
./tools/tesselc build examples/traits.tes && ./build/traits
./tools/tesselc build examples/gpu_blur.tes --target=vulkan   # build/gpu_blur.spv
python3 backend/tests/validate_spirv.py build/gpu_blur.spv
```
