# Programming Tessel — Chapter 7: Ownership

Tessel borrows Rust's discipline without the lifetimes: `borrow T` (read), `owned T` (transfer), `mut T` (explicit mutation), explicit `clone`. The lifetime is the scope.

Four errors, four stable codes:

- **E-OWN-001** use-after-move: using a tensor after an `owned` transfer;
- **E-OWN-002** double borrow: passing the same tensor twice for reading in a call;
- **E-OWN-003** mutable borrow during borrow (`bad_borrow.tes`);
- **E-OWN-004** move during borrow (`bad_move.tes`).

```tessel
fn main() ! {IO, Alloc} {
    let img = ...               // owned
    let out = blur(img)         // img is transferred
    let out2 = blur(img)        // E-OWN-001: img has moved
}
```

For threads, the same discipline guarantees the absence of data races: a `borrow` tensor passed to a thread cannot be mutated, and an `owned` tensor transferred before `spawn` forbids use on the parent side. There are never explicit lifetimes, never Rc/Arc in 1.0: the checker (`frontend/lib/ownership.ml`) works on the scopes of the body.
