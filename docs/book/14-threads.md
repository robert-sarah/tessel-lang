# Programming Tessel — Chapter 14: Threads

`std::thread` exposes native pthreads with full marshaling:

```tessel
use std::thread

fn compute(n: usize) -> usize {
    let mut s = 0
    let mut i = 0
    while i < n { s = s + i; i = i + 1 }
    s
}

fn main() ! {IO, Threads, thread} {
    let h1 = thread::spawn(|| compute(100))
    let h2 = thread::spawn(|| compute(200))
    let r1 = h1.join()?
    let r2 = h2.join()?
    println("r1: " + r1.to_string())
}
```

Under the hood (`backend/crates/tessel-codegen/src/user.rs`): the arguments (i32/bool/u8, f32/f64, structs, Vec/String) are marshaled into a heap buffer with one 8-byte slot per argument, a generic pthread thunk runs the fn, and the result is written into a tagged `[value i64, tag i64]` buffer read by `join()`. A panic in a thread is propagated to the join without killing the process. The calling fn must declare `Threads` and `thread`; spawning an unknown fn -> E-THREAD-001. Ownership guarantees the absence of data races (chapter 7).
