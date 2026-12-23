# Programming Tessel — Chapter 8: Effects and handlers

Every fn declares its effects: `fn main() ! {IO} {...}`. Predefined effects: Pure, Panic, IO, Alloc, FS, Random, Timeout, Net, GPU, Threads/thread, Async, Wasm, Fail<E> — plus custom algebraic effects:

```tessel
effect Log {
    fn log(msg: String) -> ()
}

fn greet(name: String) -> () ! {Log} {
    Log::log("hello " + name)
}

fn main() ! {IO} {
    handle greet("Tessel") with {
        Log => fn(msg, resume) {
            println("[LOG] " + msg)
            resume(())
        }
    } in {
        greet("Tessel")
    }
}
```

`resume(v)` continues execution, `abort(v)` ends the handler with a value (final position: resumption tail). The desugaring is static: `Log::log(...)` becomes a call to `Log__log` generated from the handler body, and the covered caller is exempted from declaring the effect. Without a handler: E-EFFECT-001 (missing effect); invalid handler: E-HANDLER-001. Reference examples: `examples/effects.tes` (prints `[LOG] hello Tessel`) and `examples/retry.tes` (retry 1 / giving up / error: timeout).
