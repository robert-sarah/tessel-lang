# Tutorial 16 — Minimal unsafe

`unsafe fn f(...) { // SAFETY: ... }` + `unsafe { ... }` at the call site. Empty block -> E-UNSAFE-001. No raw pointers or FFI in 1.0. The SAFETY comment is checked; document the invariant.
