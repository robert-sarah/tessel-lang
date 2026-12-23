# Tessel — build and test targets
# Requires: OCaml 5.3 + dune (frontend), Rust + inkwell/LLVM 19 (backend),
# llc/clang from LLVM 19 on PATH (or set LLVM_SYS_191_PREFIX).

FRONTEND := frontend/_build/default/bin/main.exe
BACKEND   := backend/target/release/tesselc-backend
LLC       ?= llc
CLANG     ?= clang

SRC := examples/matmul.tes
TIR := build/matmul.tir
LL  := build/matmul.ll
BIN := build/matmul

frontend:
	cd frontend && dune build

backend:
	cd backend && cargo build --release
	cp backend/target/release/tessel-cli $(BACKEND)

$(TIR): $(SRC) frontend
	mkdir -p build && $(FRONTEND) $< -o $@

$(LL): $(TIR) backend
	$(BACKEND) $< -o $@

$(BIN): $(LL)
	$(LLC) -O3 -filetype=obj $< -o $(BIN).o && $(CLANG) $(BIN).o -o $(BIN) -O3 -no-pie -lm

build: $(BIN)

test: $(BIN)
	./$(BIN) --test

bench: $(BIN)
	./$(BIN) --bench

check: frontend
	for f in examples/*.tes; do $(FRONTEND) $$f --check; done

ir: frontend
	$(FRONTEND) $(SRC) -o -

frontend-tests: frontend
	cd frontend && dune runtest --force

e2e: frontend backend
	bash tests/e2e.sh

release: frontend backend
	cd frontend && dune runtest --force
	cd backend && cargo test --release
	./e2e_phase4.sh
	./e2e_phase5.sh
	node tests/test_wasm.js
	@echo "=== RELEASE OK: all suites green ==="

clean:
	rm -rf build frontend/_build backend/target

.PHONY: frontend backend build test bench check ir frontend-tests e2e release clean
