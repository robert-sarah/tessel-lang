# CONTRIBUTING
- frontend: OCaml/dune (`cd frontend && dune build && dune runtest`)
- backend: Rust (`cd backend && cargo build --release`)
- driver: tools/tesselc (Python)
- every PR must pass e2e_phase4.sh + e2e_phase5.sh
- diagnostics must follow docs/errors.md (code + educational hint)
