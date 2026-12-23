# Programming Tessel — Chapter 15: Async (emulated)

Tessel's async runtime is **emulated on top of the threads runtime**: an async task is a spawned thread whose handle exposes `.join()`. There is no cooperative scheduler, no Future/Waker, no non-blocking I/O in 1.0 — this is documented as such (spec/async.md).

```tessel
fn fetch(url: String) -> i32 ! {Pure} { 200 }

fn main() ! {IO, Threads, thread} {
    let h = thread::spawn(|| fetch("https://api.tessel.dev/ping"))
    let code = h.join()
    println("response: HTTP/1.1 " + code.to_string() + " OK")
}
```

Two static rules protect your code: `.await` outside any async context -> E-ASYNC-001 (`bad_async.tes`); `send` without a declared channel -> E-ASYNC-002 (`bad_send.tes`). A panic in a task is propagated via the result's tag to the join (isolation). Post-1.0 evolution (real futures, timers, epoll) is listed in the spec — do not rely on it in 1.0.x.
