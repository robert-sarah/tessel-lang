# MIGRATION
- v0.1 → v0.5: pipelines/structs/traits remain compatible.
- v0.5 → v1.0: `thread::spawn(|| f(x))` unchanged; WASM: `--wasm` now exports
  all `! {Wasm}` fns (previously a single one via --wasm name).
- Phase 5: declarative `schedule`s remain valid; kernels without a schedule
  are auto-scheduled; `Perf: >= X` is optional.
