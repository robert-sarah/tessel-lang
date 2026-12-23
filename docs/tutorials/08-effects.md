# Tutorial 08 — Your first algebraic effects

Declare `effect Log { fn log(msg: String) -> () }`, call `Log::log(...)`, handle with `handle f() with { Log => fn(msg, resume) { ... resume(()) } } in { ... }`. The covered caller no longer needs to declare the effect. Reference: examples/effects.tes -> `[LOG] hello Tessel`.
