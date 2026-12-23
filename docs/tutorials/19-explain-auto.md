# Tutorial 19 — explain and auto-scheduling

`tesselc explain examples/matmul.tes`: shape inference, schedule reasons (L1 cache, AVX-256), optimizations, estimation, rejected alternatives. Options `--why "vectorize: 8"`, `--json`, `--diff`. Kernels without a schedule: `tesselc build f.tes --auto` (+ `--auto-search=10s`, `--auto-profile`, cache `build/schedule-cache/`).
