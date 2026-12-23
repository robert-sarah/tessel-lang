# Tessel Phase 2 — spec (implemented)

Phase 2 = reinforcements of the Phase 1 MVP: real base types, complete
control flow, pipelines, and the jump from 10 to **20 error codes**.
Traits, algebraic effects and GPU come in Phase 3 (spec/phase3.md).

## 1. Added types

`String`, `Vec<T>`, `Option<T>`, `Result<T, E>` (`frontend/lib/types.ml`:
`TString`, `TVec`, `TOption`, `TResult`); `let mut x` + reassignment
(examples/scope.tes); tuples (`ETuple`/`EVed` in ast.ml); extended `as`
conversions (`(img[i,j,0] as f32)`). Real example:

```tessel
// examples/string_ops.tes
fn main() ! {IO, Alloc} {
    let s = "hello world"
    println(s.to_uppercase())
    let parts = s.split(" ")
    for p in parts { println(p) }
}
```

Std methods typed by the `method_sig` table of `types.ml`:
`to_uppercase`, `trim`, `len`, `split` (→ Vec<String>), `parse` (→
Result<i32,String>), `to_string`, `push`, `pop` (→ Option<T>), `is_some`,
`unwrap_or`, `is_ok`. Unknown method → E-TYPE-001 with the list in the hint.

## 2. Control flow

Exhaustive `match` (`match_check.ml`: covered/missing patterns),
`for x in vec`, `while`, `loop`, `break/continue`, interpolation
`"result: {v}"`, the `?` operator (Ok/Err payload tracked by kind — bug
fixed, CHANGELOG 1.3.1).

```tessel
// examples/result_demo.tes
fn divide(a: f32, b: f32) -> Result<f32, String> ! {} {
    if b == 0.0 { Err("division by zero") } else { Ok(a / b) }
}
fn main() ! {IO} {
    match divide(10.0, 2.0) {
        Ok(v) => println("result: {v}"),
        Err(e) => println("error: {e}"),
    }
}
```

## 3. Pipelines (`pipeline_check.ml`)

```tessel
// examples/pipeline.tes
pipeline edge_detect : Tensor<u8, [H, W, 3]> -> Tensor<f32, [H, W]>
where H, W : Nat { grayscale |> blur_f32 |> sobel }
```

E-PIPE-001 shape mismatch between stages, E-PIPE-002 effect mismatch (the
effects synthesized by the stages are computed in `pipeline_check.ml`
and reported by `effects.ml`), E-PIPE-003 (Phase 3) stage with no output.

## 4. Ownership reinforcements (`ownership.ml`)

E-OWN-003 mutable borrow during an active borrow (invalid/bad_borrow.tes),
E-OWN-004 move during an active borrow (invalid/bad_move.tes).

## 5. Phase 2 error codes (10 new — docs/errors.md)

| Code | Cause | Counter-example |
|---|---|---|
| E-SHAPE-002 | unknown dimension (unconstrained var) | shape.ml |
| E-TYPE-002 | missing type (annotation required) | types.ml |
| E-TYPE-003 | invalid `as` conversion | invalid/bad_string.tes |
| E-EFFECT-002 | effect forbidden in this context | invalid/bad_effect2.tes |
| E-OWN-003 | mutable borrow during an active borrow | invalid/bad_borrow.tes |
| E-OWN-004 | move during an active borrow | invalid/bad_move.tes |
| E-SCHED-002 | missing boundary (stencil without clamp/zero_pad) | schedule_check.ml |
| E-PIPE-001 | shape mismatch between stages | invalid/bad_pipeline_shape.tes |
| E-PIPE-002 | effect mismatch between stages | invalid/bad_pipeline_effect.tes |
| E-MATCH-001 | non-exhaustive match | invalid/bad_match.tes |

Total: **20 codes** after Phase 2 (Phase 1: E-SHAPE-001, E-TYPE-001,
E-EFFECT-001, E-OWN-001/002, E-SCHED-001, E-FILE-001, E-IMPORT-001/002,
E-PARSE-001).

## 6. Verification

```sh
# (requires dune, cargo and LLVM 19 tools on PATH)
cd frontend && dune build @default && cd ..
frontend/_build/default/bin/main.exe examples/string_ops.tes --check
./tools/tesselc build examples/result_demo.tes && ./build/result_demo
./tools/tesselc check examples/invalid/bad_match.tes   # E-MATCH-001
```
