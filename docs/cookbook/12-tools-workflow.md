# Tessel Cookbook — tools and workflow

Recipes: problem -> .tes code -> explanation. Every
construct used is parsed and compiled (see spec/grammar.md).


## 1. Verbose build

**Problem.** Compile.

```tessel
tesselc build examples/matmul.tes -o build/matmul
```

**Explanation.** [1/3] frontend, [2/3] backend schedule, [3/3] llvm.


## 2. Quick check

**Problem.** Without emitting.

```tessel
tesselc check file.tes
```

**Explanation.** --check: all the passes without a .tir.


## 3. View the TIR

**Problem.** Textual IR.

```tessel
tesselc ir examples/matmul.tes
```

**Explanation.** Prints the TIR to stdout (frontend -o -).


## 4. Bench

**Problem.** Measure.

```tessel
tesselc bench examples/matmul.tes
```

**Explanation.** Runs --bench on the binary (min of 3 runs).


## 5. Run

**Problem.** Compile + execute.

```tessel
tesselc run examples/string_ops.tes
```

**Explanation.** A single step for v0.2 fns.


## 6. Fmt

**Problem.** Normalize.

```tessel
tesselc fmt examples/matmul.tes
```

**Explanation.** Idempotent: fmt(fmt(x)) == fmt(x).


## 7. Schedule display

**Problem.** Show the plan.

```tessel
tesselc schedule examples/gpu_blur.tes examples/gpu_blur.tes --target=vulkan
```

**Explanation.** The driver expects the file as the 3rd argument (current quirk).


## 8. Explain

**Problem.** R1.

```tessel
tesselc explain examples/matmul.tes
```

**Explanation.** Decision tree + reasons + rejected alternatives.


## 9. Explain why

**Problem.** Targeted question.

```tessel
tesselc explain examples/matmul.tes --why "vectorize: 8"
```

**Explanation.** Answers the reason (AVX-256 = 8 f32 per vector).


## 10. Explain json/diff

**Problem.** Machine / comparison.

```tessel
tesselc explain examples/matmul.tes --json

tesselc explain examples/matmul.tes --diff
```

**Explanation.** JSON for third-party tools; diff vs build/.explain-last.json.


## 11. Auto

**Problem.** R4.

```tessel
tesselc build examples/auto_matmul.tes --auto
```

**Explanation.** Auto-generated schedule is displayed; cache in build/schedule-cache/.


## 12. Auto search/profile

**Problem.** Search.

```tessel
tesselc build examples/auto_matmul.tes --auto-search=10s

tesselc build examples/auto_matmul.tes --auto-profile
```

**Explanation.** Time budget; real profiling of variants.


## 13. Perf check

**Problem.** Measured R2.

```tessel
tesselc build examples/perf_check.tes --perf-check
```

**Explanation.** Real measurement vs the Perf: >= X promise; calibration in .perf-calib.json.


## 14. Perf bench

**Problem.** 5 runs.

```tessel
tesselc bench examples/perf_check.tes --perf-bench
```

**Explanation.** Median ± spread compared against the promise.


## 15. Doc

**Problem.** Reference.

```tessel
tesselc doc
```

**Explanation.** Generates build/doc/.


## 16. Repl

**Problem.** Interactive.

```tessel
tesselc repl
```

**Explanation.** :type, :shape, :effects, :run, :load, :reset, :quit.


## 17. LSP

**Problem.** Editor.

```tessel
tesselc lsp --stdio
```

**Explanation.** JSON-RPC: diagnostics, hover, completion, definition, rename.


## 18. tpm

**Problem.** Packages.

```tessel
tesselc tpm init && tesselc tpm add tessel-json && tesselc tpm build
```

**Explanation.** Tessel.toml + Tessel.lock; local registry, publish is a dry-run.


## 19. Global verify

**Problem.** Full checklist.

```tessel
./verify-tessel.sh
```

**Explanation.** Phases 1-5, results in build/verify-result.log.


## 20. Validate SPIR-V

**Problem.** GPU check.

```tessel
python3 backend/tests/validate_spirv.py build/gpu_blur.spv
```

**Explanation.** Header, word counts, blocks, ids, entry point.
