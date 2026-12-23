# Programming Tessel — Chapter 22: REPL, LSP, fmt, doc

Four real interactive tools, driven by the `tools/tesselc` driver:

- **REPL** (`tesselc repl`): a real evaluator (compiles + runs every expression), commands `:type e`, `:shape e`, `:effects e`, `:run`, `:load file.tes`, `:reset`, `:check`, `:buffer`, completion and history;
- **LSP** (`tesselc lsp --stdio`): JSON-RPC 2.0 server — real diagnostics via the frontend, hover (type/shape/effect), completion, definition, references, rename, formatting;
- **fmt** (`tesselc fmt file.tes`): idempotent formatter (`fmt(fmt(x)) == fmt(x)`), protects strings and comments, `--check` for CI;
- **doc** (`tesselc doc`): generated reference in `build/doc/`.

LSP diagnostics reuse the compiler's pedagogical format (`error[E-CODE]: ...` + `--> file:line:col` + expected/found + hints), parsed by the driver's `parse_diagnostics`. A typical workflow: `repl` to explore, `fmt` to normalize, `lsp` in the editor, `doc` to publish.
