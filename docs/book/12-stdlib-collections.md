# Programming Tessel — Chapter 12: Stdlib: collections

Collections are parsed and typed on the frontend side; the runtime representations live in `backend/crates/tessel-stdlib`:

| Type | Representation | Module |
|---|---|---|
| Vec<T> | `{ptr, len i64, cap i64}` | std::vec (push, pop, len, iter) |
| String | `{ptr u8, len i32}` UTF-8 | std::string (len, split, trim, parse, to_uppercase) |
| Option<T> | `{tag i8, payload}` | std::option (is_some, unwrap_or) |
| Result<T,E> | `{tag i8, payload 24 B}` | std::result (is_ok, unwrap_or) |
| HashMap<K,V> | hash table | std::collections (Phase 3) |
| BTreeMap/HashSet/BTreeSet/VecDeque | — | std::collections (Phase 3) |

```tessel
fn main() ! {IO, Alloc} {
    let s = "hello world"
    println(s.to_uppercase())          // HELLO WORLD
    let parts = s.split(" ")
    for p in parts { println(p) }      // hello / world
}
```

Handled errors go through Result + exhaustive match (E-MATCH-001) and `?` propagation. The pattern match must cover all constructors: `Ok(v) => ..., Err(e) => ...`, otherwise the compiler offers a hint.
