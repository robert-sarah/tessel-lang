# The .tir format — v1.0 reference (version "0.2", frozen)

Versioned S-expressions, emitted by `frontend/lib/emit_ir.ml`, parsed
by `backend/crates/tessel-ir/src/parser.rs`. The header version is
**"0.2"** for the whole Phase 2→5 pipeline (v0.1 remains readable); this
representation is frozen in 1.0 (see spec/compat.md). Round-trip
parse → emit → parse is stable, tested on both sides.

Every form below is attested by a real tir from `build/`.

## Module

```lisp
(module tessel
  (version "0.2")
  ...items...)
```

Possible items: `(kernel ...)`, `(schedule ...)`, `(fn ...)`,
`(struct ...)`, `(pipeline ...)`, `(const ...)`. One kernel/schedule/
fn per semantic block; stable round-trip.

## Kernel (scheduled kernels)

```lisp
(kernel matmul
  (params
    (A (borrow Tensor f32 [M K]))
    (B (borrow Tensor f32 [K N])))
  (where (M Nat) (K Nat) (N Nat))
  (ret (owned Tensor f32 [M N]))
  (effects)                      ; or (effects Panic) etc.
  (body
    (out [i j]
      (sum (* (A i k) (B k j)) (for k (0 K))))))
```

## Schedule

Fields emitted per the declaration (all optional except target):

```lisp
(schedule matmul
  (target CPU)                   ; CPU | vulkan | cuda | metal
  (tile 32 32)                   ; 1D: (tile 256); 2D: (tile 32 32)
  (order row_major)              ; row_major | column_major
  (vectorize 8)
  (parallelize threads)          ; threads | none
  (boundary clamp))              ; clamp | zero_pad
```

GPU schedule (`build/gpu_blur.tir`):

```lisp
(schedule blur
  (target vulkan)
  (tile 32 32)
  (boundary clamp)
  (shared true))
```

## Pipeline (build/pipeline.tir)

```lisp
(pipeline edge_detect
  (in (Tensor u8 [H W 3]))
  (out (Tensor f32 [H W]))
  (where (H Nat) (W Nat))
  (stages grayscale blur_f32 sobel))
```

## Fn (v0.2 fns — coexist with kernels)

```lisp
(fn main (params) (ret unit) (effects IO)
  (body
    (expr (call println (+ "area: " (method (call Circle__area shape).to_string))))))
```

- `(params (x i32) (msg (owned String)))`; `self` is an ordinary
  parameter (`(self Circle)`);
- `(ret unit)` / `(ret i32)` / `(ret (owned f32))`;
- `(effects IO)` / `(effects Pure)` / `(effects Log)` / `(effects Wasm)` /
  `(effects IO Threads thread)` — effects after handler lowering.

## Body: statements

```lisp
(let x 42)                       ; immutable let
(let mut s 0)                    ; mutable let
(assign s (+ s i))               ; s = s + i
(while (< i n) (assign s ...) (assign i ...))
(if (< n 2) (then (expr n)) (else (expr (+ ...))))   ; if-statement
(if c (then ...) (else))         ; empty else allowed
(return v)                       ; return; (return ()) for unit
(expr e)                         ; expression statement
(let h (call thread::spawn (call compute 100)))
(? (call tessel_thread_join h1)) ; ? = propagation (tagged unwrap)
```

## Body: expressions

```lisp
(+ a b) (- a b) (* a b) (/ a b) (% a b)   ; arithmetic
(== a b) (!= a b) (< a b) (<= a b) (>= a b)
(&& a b) (|| a b) (! a)
(A i k)                          ; tensor access (indices)
(img (- i 1) j c)                ; relative indices (+ i n)/(- i n)
(sum (* (A i k) (B k j)) (for k (0 K)))   ; reduction
(as f32 x)                       ; adaptive cast
(panic "msg")
(tiles a b)
(call f args...)                 ; direct call, including hoisted fns
(method e.to_string)             ; method (rewritten by phase3_lower)
(& x)                            ; borrow
(structlit Circle (radius 5.0))  ; struct literal
(getfield Circle radius self)    ; field access
(math::compute)                  ; qualified module/import call
(thread::spawn e)                ; spawn (special call)
```

## Comptime const (build/comptime.tir)

```lisp
(const :i32FIB_20 (call fib 20))     ; value evaluated at compile time
```

## Traits after lowering (build/traits.tir)

Traits/impls do not appear as such: the lowering
monomorphizes — `trait Shape` + `impl Shape for Circle` becomes the fn
`Circle__area`, `print_area<T: Shape>` becomes `print_area__Circle`,
and the structs remain:

```lisp
(struct Circle (field radius f32))
(struct Rectangle (field width f32) (field height f32))
```

## Handlers after lowering (build/effects.tir)

`effect`/`handle` are desugared: `Log::log(...)` becomes
`(call Log__log ...)` and the fn `greet` carries `(effects Log)` (the
effect left uncovered). The caller covered by a handler is exempted.

## Schedule values (pure compile-time)

The expressions `CPU { ... } |> with_vectorize(16)`, `CPU.default()`,
`compose(s1, s2)`, `fallback(s1, s2)` live in the AST but are
**stripped before emit** (strip ESched* in main.ml) — or resolved into a
concrete `(schedule ...)` by `schedule_infer.ml` (build/compose.tir:
`(schedule matmul (target CPU) (vectorize 16))`).

## Rules

- Mandatory version in the header; one kernel/schedule/fn per block;
- OCaml ↔ Rust round-trip tested (`read_sexp(emit p) == sexp_of p`);
- no fusion or optimization in the format: the IR describes the
  program, the codegen applies the schedule.
