# Tutorial 06 — Ownership in practice

`borrow` = read, `owned` = transfer, `mut` = mutation, `clone` = explicit copy. Replay the errors: `tesselc check examples/invalid/bad_own.tes` (E-OWN-001), bad_borrow (E-OWN-003), bad_move (E-OWN-004). Simple rule: what you pass as owned no longer belongs to you.
