#!/bin/sh
# install.sh — installs the tesselc driver into /usr/local/bin
# Prerequisites: LLVM 19 (llc, clang), OCaml/dune or a pre-built frontend,
# a pre-built Rust backend (cargo build --release).
set -e
PREFIX="${PREFIX:-/usr/local/bin}"
HERE="$(cd "$(dirname "$0")" && pwd)"

# tesselc driver
cp "$HERE/tools/tesselc" "$PREFIX/tesselc"
chmod +x "$PREFIX/tesselc"

# backend, if present
if [ -x "$HERE/backend/target/release/tesselc-backend" ]; then
  cp "$HERE/backend/target/release/tesselc-backend" "$PREFIX/tesselc-backend"
fi

# frontend, if present (compiled binary)
FB="$HERE/frontend/_build/default/bin/main.exe"
if [ -f "$FB" ]; then
  mkdir -p "$PREFIX/../lib/tessel"
  cp "$FB" "$PREFIX/../lib/tessel/tessel-frontend"
fi

echo "tesselc installed in $PREFIX"
echo "verify with: tesselc tpm (usage) ; tesselc build examples/matmul.tes"
