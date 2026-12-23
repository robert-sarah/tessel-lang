# Tutorial 07 — Result, Option and match

`fn divide(a: f32, b: f32) -> Result<f32, String> ! {} { if b == 0.0 { Err("division by zero") } else { Ok(a / b) } }`. Consume with an exhaustive match (`Ok(v) => ..., Err(e) => ...`) or `?`. A non-exhaustive match -> E-MATCH-001 with the missing pattern. Interpolation: `println("result: {v}")`.
