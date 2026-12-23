# Programming Tessel — Chapter 2: Installation

Tessel is built from source: an OCaml frontend (dune) and a Rust backend (cargo) connected by the Python driver `tools/tesselc`.

Prerequisites: OCaml 5 + dune, stable Rust, LLVM 19 (`llc`, `clang`), Python 3.12.

```bash
# frontend
cd frontend && dune build && dune runtest

# backend
cd backend && cargo build --release

# the driver expects:
#   frontend/_build/default/bin/main.exe   (tesselc-frontend)
#   backend/target/release/tesselc-backend (or .toolchain/cargo-target/release/)
```

The `TESSEL_TC` variable points to the toolchain if LLVM is not on the standard PATH (see `tools/tesselc`, section `_toolchain_env`). To verify everything:

```bash
./verify-tessel.sh          # full checklist Phases 1-5 -> build/verify-result.log
./e2e_phase4.sh             # 22/22 PASS expected
./e2e_phase5.sh             # 23/23 PASS expected
```

If a line fails, the script points you back to the relevant phase. The Makefile contains the usual shortcuts (`make matmul`, `make bench`).
