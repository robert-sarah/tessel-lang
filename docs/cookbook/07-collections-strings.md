# Tessel Cookbook — collections and strings

Recipes: problem -> .tes code -> explanation. Every
construct used is parsed and compiled (see spec/grammar.md).


## 1. Split

**Problem.** Split.

```tessel
let parts = s.split(" ")
```

**Explanation.** Returns Vec<String>; iterable with for in.


## 2. Uppercase

**Problem.** Normalize.

```tessel
println(s.to_uppercase())
```

**Explanation.** std::string; {v} interpolation available.


## 3. Vec push/pop

**Problem.** Stack.

```tessel
let mut v = vec[]
v.push(x)
let top = v.pop()
```

**Explanation.** std::vec; Option<T> on pop.


## 4. len

**Problem.** Size.

```tessel
let n = s.len()
```

**Explanation.** String.len() in UTF-8 bytes.


## 5. HashMap

**Problem.** Hash table.

```tessel
use std::collections::HashMap
let m = HashMap::new()
```

**Explanation.** Parsed and typed in Phase 3; the runtime is a skeleton, avoid it in 1.0 production.


## 6. VecDeque

**Problem.** Double-ended queue.

```tessel
let q = VecDeque::new()
```

**Explanation.** std::collections; parsed on the frontend side.


## 7. Option unwrap_or

**Problem.** Default value.

```tessel
let v = o.unwrap_or(0)
```

**Explanation.** std::option; is_some/unwrap_or.


## 8. Result unwrap_or

**Problem.** Error default.

```tessel
let v = r.unwrap_or(0)
```

**Explanation.** std::result; is_ok/unwrap_or.


## 9. Interpolation

**Problem.** Format.

```tessel
println("r1: {r1}")
```

**Explanation.** {expr} interpolated inside strings; or concatenate with +.


## 10. char

**Problem.** Character.

```tessel
let c = 'a'
```

**Explanation.** 'c' literal; the char type.
