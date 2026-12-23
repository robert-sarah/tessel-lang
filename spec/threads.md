# spec/threads.md — threads (Phase 4, frozen 1.0)

## API

```tessel
use std::thread

fn main() ! {IO, Threads, thread} {
    let h1 = thread::spawn(|| compute(100))
    let h2 = thread::spawn(|| compute(200))
    let r1 = h1.join()?
    let r2 = h2.join()?
    println("r1: " + r1.to_string())
}
```

- `thread::spawn(|| f(args))` returns a **handle**;
- `handle.join()` returns the return value of `f` (error propagation
  via `?`; without `?`, the tagged value is returned as is —
  `examples/threads_struct.tes` prints `r: 20` without `?`).

## Implemented semantics (backend `tessel-codegen/src/user.rs`)

1. **Argument marshaling** — each closure argument is encoded into an
   allocated heap buffer, 1 8-byte slot per argument:
   - i32/bool/u8 scalars: value widened to i64;
   - f32/f64: bits copied into the slot;
   - struct: pointer to the copy (StructPtr);
   - Vec/String: header pointer (buffer shared for reading).
   The context pointer is read by the thunk via typed GEP.
2. **Generic pthread thunk** — one C-ABI fn per spawn site, launched
   by `pthread_create`/`pthread_join`, which decodes the context, calls
   `f`, and writes the result into a **tagged `[i64 value, i64 tag]`** buffer.
3. **join()** — waits for the thread and reads the tagged buffer: tag 0 = value,
   tag ≠ 0 = propagated panic (isolation: a threaded panic does not take down the
   process).
4. **Effects** — the calling fn must declare `Threads` and `thread` in
   its `! {...}` clause (checked by `phase4_check.ml`). Spawning an unknown
   fn → **E-THREAD-001** (examples/invalid/bad_thread.tes).

## Cross-compilation

Not applicable: native pthreads. The WASM target does not expose
`thread::spawn` (E-WASM-001 if a `! {Wasm}` fn spawns).

## Honest guarantees and limitations

- Guaranteed: no data races via ownership — `borrow` tensors cannot
  be mutated by the thread; an `owned` transfer before spawn
  forbids use on the parent side (E-OWN-001).
- Limitations: no real typed `Channel<T>` channels (parsed type, skeleton
  runtime), no real Mutex/RwLock (skeleton std::sync), no Go-style
  `scope { spawn ... }`. Reserved post-1.0.

## References

examples/threads.tes, examples/threads_struct.tes, build/threads.tir
(`(call thread::spawn ...)`, `(? (call tessel_thread_join h1))`),
backend/crates/tessel-codegen/src/user.rs, docs/errors.md (E-THREAD-001).
