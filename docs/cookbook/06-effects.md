# Tessel Cookbook — effects and handlers

Recipes: problem -> .tes code -> explanation. Every
construct used is parsed and compiled (see spec/grammar.md).


## 1. Custom effect

**Problem.** Declare an algebraic effect.

```tessel
effect Log { fn log(msg: String) -> () }
```

**Explanation.** Typed operations; the TIR emits Log__log fns.


## 2. Declaring the effect

**Problem.** Raise the effect.

```tessel
fn greet(name: String) -> () ! {Log} { Log::log("hello " + name) }
```

**Explanation.** The Log::log call declares the effect in the clause.


## 3. Simple handler

**Problem.** Intercept.

```tessel
handle greet("Tessel") with {
    Log => fn(msg, resume) { println("[LOG] " + msg); resume(()) }
} in { greet("Tessel") }
```

**Explanation.** resume(v) continues; the expected output is [LOG] hello Tessel.


## 4. Handler with abort

**Problem.** Give up.

```tessel
Retry => fn(attempt, err, resume) {
    if attempt < 3 { resume(Ok(())) } else { abort(Err(err)) }
}
```

**Explanation.** abort(v) ends the handler with v (final position).


## 5. Caller exemption

**Problem.** Avoid redeclaring Log.

```tessel
fn main() ! {IO} { handle greet("Tessel") with {...} in { greet("Tessel") } }
```

**Explanation.** A caller covered by a handler is statically exempted.


## 6. Predefined effects

**Problem.** IO and Alloc.

```tessel
fn main() ! {IO, Alloc} { ... }
```

**Explanation.** Pure, Panic, IO, Alloc, FS, Random, Timeout, Net, GPU, Threads, Async, Wasm, Fail<E>.


## 7. Pure kernel

**Problem.** Effect-free kernel.

```tessel
kernel k(...) -> ... { out[i] = ... }   // ! {} implicit
```

**Explanation.** panic() in a pure kernel -> E-EFFECT-001.


## 8. Panic

**Problem.** Immediate abort.

```tessel
panic("assertion failed")
```

**Explanation.** The Panic effect; in a kernel -> declare ! {Panic}.


## 9. Missing effect

**Problem.** Diagnosing.

```tessel
# tesselc check examples/invalid/bad_effect.tes -> E-EFFECT-001
```

**Explanation.** An effect raised without a clause -> E-EFFECT-001; the bad_effect2 variant -> E-EFFECT-002.


## 10. Invalid handler

**Problem.** Uncovered operation.

```tessel
# tesselc check examples/invalid/bad_handler.tes -> E-HANDLER-001
```

**Explanation.** The handler must cover every raised op (arity is checked).
