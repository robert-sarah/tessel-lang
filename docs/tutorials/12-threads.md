# Tutorial 12 — Parallelizing with threads

`use std::thread`, `let h = thread::spawn(|| compute(100))`, `let r = h.join()?`. Required effects `! {IO, Threads, thread}`. Structs and f32/f64 are marshaled (examples/threads_struct.tes -> r: 20). Panics are isolated per thread. Spawning an unknown fn -> E-THREAD-001.
