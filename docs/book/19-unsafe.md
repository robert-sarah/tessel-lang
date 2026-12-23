# Programming Tessel — Chapter 19: Unsafe

`unsafe` delimits the low-level zones, with two obligations:

```tessel
unsafe fn deref_raw(v: i32) -> i32 {
    // SAFETY: valid value, integer control preserved
    v
}

fn main() ! {IO} {
    let x = 42
    unsafe {
        let y = deref_raw(x)
        println(y.to_string())
    }
}
```

1. an **empty** `unsafe { }` block is an error (E-UNSAFE-001, `bad_unsafe.tes`);
2. every `unsafe fn` must carry a `// SAFETY: ...` comment justifying the invariant.

Allowed in 1.0: calling `unsafe fn`s from an unsafe block; escaping the borrow checker within the limits of the generated operations. Not exposed: raw pointers `*const T`/`*mut T` (the grammar does not produce them), external FFI, inline assembly — these items from the original plan are reserved. The stdlib contains no unsafe source: the pthread marshaling of chapter 14 is backend-generated code, invisible from Tessel.
