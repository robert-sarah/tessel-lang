# spec/compat.md — compatibility and 1.0 stability

## Stable IR

The tir **"0.2"** is the stable representation of the compiler: v0.1
(Phase 1) remains parseable (read backward compatibility), and all
Phase 2→5 outputs (kernels, pipelines, traits, threads, WASM, comptime)
emit "0.2". The parse → emit → parse round-trip is tested on the
OCaml and Rust sides. Version 1.0 of the language does NOT change the tir
format: IR breaking changes would go through a "0.3" version and a major
bump, never in 1.0.x.

## Source compatibility

- Phase 1-3 programs compile unchanged in 1.0
  (verified: `e2e_phase4.sh` 22/22 PASS includes the examples of the
  previous phases);
- Phase 5 is a superset: sources accept the unicode `≥`
  (normalized to `>=` before lexing, see STATUS) and the composable
  schedules `CPU { ... } |> with_vectorize(16)` (R3) are
  backward compatible with the declarative `schedule name = CPU { ... }` —
  the two coexist; the resolved schedule wins over the declarative one,
  which wins over the auto-generated one;
- kernels without a schedule use auto-scheduling (R4) without breaking
  programs that declare one.

## 1.0.x guarantees (semver)

- No removal or re-semantization of the constructs of
  grammar.md v1.0;
- the 10 schedule fields remain optional with their defaults;
- error codes keep their number (a message may be reworded, never the code);
- the C ABI of the `tessel_kernel_*` / `tessel_naive_*` /
  `tessel_user_main` symbols is stable (see spec/abi.md);
- `Tessel.toml` / `Tessel.lock` keep their schema.

## Frozen emulated behaviors (documented)

- async on the threads runtime (spec/async.md);
- local tpm registry (spec/tpm.md);
- emulated http (spec/stdlib.md);
- GPU: real SPIR-V/PTX/MSL artifacts, scope of f32 kernels ≤ 3D
  (spec/gpu.md, E-GPU-005 out of scope).

These behaviors do not change in 1.0.x: replacing them with real
implementations (cooperative scheduler, network registry) is a
minor-compatible evolution as long as the observable semantics of
programs is preserved.

## Migration

MIGRATION.md covers the v0.x → 1.0 transitions; no changes required
for the examples in this repo.
