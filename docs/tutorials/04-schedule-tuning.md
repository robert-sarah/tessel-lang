# Tutorial 04 — Tuning a schedule

Start from `tile: (32, 32)` (4 KB of f32, L1 cache). Vectorize 8 = AVX-256 (8 f32 per vector). `parallelize: threads` if the tile covers more than 1024 elements. Stencil -> `boundary: clamp` is mandatory (otherwise E-SCHED-001). Use `tesselc explain examples/blur.tes` to see the reason for each field, then `--diff` after every change.
