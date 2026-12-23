# Tessel Cookbook — threads

Recipes: problem -> .tes code -> explanation. Every
construct used is parsed and compiled (see spec/grammar.md).


## 1. Simple spawn

**Problem.** Launch and wait.

```tessel
let h = thread::spawn(|| compute(100))
let r = h.join()?
```

**Explanation.** A real pthread; tagged result [value, tag].


## 2. Two threads

**Problem.** Parallelize.

```tessel
let h1 = thread::spawn(|| compute(100))
let h2 = thread::spawn(|| compute(200))
```

**Explanation.** Each spawn creates a thread; independent joins.


## 3. Passing a struct

**Problem.** Struct marshaling.

```tessel
let h = thread::spawn(|| work(c, 10))
```

**Explanation.** The StructPtr is copied into the heap buffer (threads_struct.tes).


## 4. Passing f64

**Problem.** Floating scalar.

```tessel
fn work(x: f64) -> f64 { x * 2.0 }
let h = thread::spawn(|| work(2.5))
```

**Explanation.** Bits are copied into the 8-byte slot.


## 5. Required effects

**Problem.** Declaring Threads.

```tessel
fn main() ! {IO, Threads, thread} { ... }
```

**Explanation.** phase4_check requires Threads + thread.


## 6. Unknown spawn

**Problem.** Non-existent fn.

```tessel
# tesselc check examples/invalid/bad_thread.tes -> E-THREAD-001
```

**Explanation.** The fn in the closure must exist at check time.


## 7. Isolated panic

**Problem.** Recover from a panic.

```tessel
let r = h.join()   // tag != 0 on panic
```

**Explanation.** The buffer's tag propagates the panic without killing the process.


## 8. Ownership and threads

**Problem.** Do not share an owned.

```tessel
let out = blur(img)   // owned before spawn
```

**Explanation.** An owned transferred before spawn forbids parent use (E-OWN-001).
