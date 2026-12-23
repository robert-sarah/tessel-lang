# spec/async.md — async/await (Phase 4, frozen 1.0)

## Real status: cooperative async **emulated** on the threads runtime

Tessel's async runtime is implemented on top of the threads runtime (pthread):

- `async fn f(...)` is compiled like a normal fn whose call can be
  wrapped in `thread::spawn(|| f(args))`;
- an "async task" = a spawned thread, whose handle exposes
  `.join()`;
- `.await` on a value produced by a task desugars to a blocking
  wait on the handle (join) — a wait, not cooperative polling.

There is **no** cooperative scheduler, no Future/Waker, no real non-blocking
I/O (epoll/kqueue), no multi-threaded executor with a worker pool. These
Phase 4 PDF items (tessel-async crates:
executor.rs, task.rs, future.rs, waker.rs, timer.rs) are not
implemented; they remain reserved post-1.0.

## Reference example

```tessel
// examples/async.tes — threads runtime
fn fetch(url: String) -> i32 ! {Pure} { 200 }

fn main() ! {IO, Threads, thread} {
    let h = thread::spawn(|| fetch("https://api.tessel.dev/ping"))
    let code = h.join()
    println("response: HTTP/1.1 " + code.to_string() + " OK")
}
```

Produced tir (`build/async.tir`): `(let h (call thread::spawn (call fetch
"https://api.tessel.dev/ping")))` then
`(let code (call tessel_thread_join h))`.

The "HTTP 200" is **emulated**: `fetch` returns 200 with no real network;
std::net::http is an emulation (no socket), see spec/stdlib.md.

## Static rules (frontend/lib/phase4_check.ml)

- `.await` outside any async context (no task spawned in the
  fn) → **E-ASYNC-001** (examples/invalid/bad_async.tes);
- `send` with no channel declared in the fn → **E-ASYNC-002**
  (examples/invalid/bad_send.tes);
- the calling fn must declare `Threads` and `thread`.

## Panics and errors

A panic in a thread: propagated via the tag of the result buffer at
`join()` (per-thread isolation, the process survives); `?` after `join()`
propagates the error into the calling fn.

## Diagnostics

| Code | Cause |
|---|---|
| E-ASYNC-001 | await outside an async context |
| E-ASYNC-002 | send with no declared channel |

## Planned evolution (post-1.0)

Real cooperative runtime (futures, wakers, timers), async I/O with
epoll/kqueue, async benchmarks vs Go ≥ 80 %. Do not rely on these in
1.0.x.
