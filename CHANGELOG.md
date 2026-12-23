# CHANGELOG

## [1.3.1] — 2026-12-22 "Generality test: 4 bugs fixed"

Following the test of 3 general-purpose programs (http_server, json_parser,
generalist_test):

- **`?` on Result<i32,_> returned garbage**: Ok_ did not store
  Int/Bool payloads — fixed; the payload type of the Result block is now
  tracked (V::Res with kind) in Ok_/Err_/?/match/return.
- **Counter mutated in for-in did not persist**: loop_slots (allocas,
  already used by while) applied to ForIn.
- **str::len / json::get / app::arg / http::get11 typed TUnit**:
  `str::len(x)` is parsed as an EOpCall of a module-qualified effect — the
  std table is now consulted (std_ty + mod__fn fallback), and
  std modules are exempt from the E-EFFECT-001 check.
- **String.parse not implemented in the codegen**: implemented (strtol on
  a NUL-terminated buffer + endptr) → Result<i32, String>.
- **fs::read / json::get / app::arg returned Handles**:
  converted to V::Str (strlen).
- **Match Ok(v) always read as f64**: binding by kind.
- Verified: cargo 45 tests green, e2e 22/22 + 23/23, json_parser and
  http_server (keep-alive) complete through the pipeline.

### v1.3 limitations revealed by the test (grammar, not bugs)
No structs/enums/traits/impl/closures/HashMap/indexable Vec/tuples/
String match/\ escaping; no http::Server (TCP server API).
`let e = a - b`: unparenthesized subtraction mislowered (workaround
`(a - b)`); generalist_test: remaining backend panic on a fn with for-in +
a String parameter called from another fn (to be debugged).
