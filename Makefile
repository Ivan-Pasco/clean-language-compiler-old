.PHONY: build test regressions run clean test-parser test-semantic test-compilation test-fuzz

# Build the compiler
build:
	cargo build

# What the CI test job runs (.github/workflows/test-suite.yml)
test:
	cargo fmt --all -- --check
	cargo clippy --all-targets --all-features -- -D warnings
	cargo test

# Every tests/cln file, run at -O0 and -O2, and the error-code coverage
# check (.github/workflows/regressions.yml)
regressions:
	cargo build --release --bin cln --bin wasmtime_runner
	python3 scripts/check_regressions.py --all --opt-levels 0,2 --quiet
	python3 scripts/check_error_codes.py

# Compile a Clean Language program:
# make run INPUT=examples/hello.cln OUTPUT=examples/hello.wasm
run:
	cargo run --bin cln -- compile $(INPUT) -o $(OUTPUT)

# Clean build artifacts
clean:
	cargo clean

# Parser tests only
test-parser:
	cargo test --lib parser::

# Name resolution and type checking tests only
test-semantic:
	cargo test --lib resolver::
	cargo test --lib typechecker::

# Code generation tests only
test-compilation:
	cargo test codegen::

# Fuzz the parser (requires cargo-fuzz and a nightly toolchain)
test-fuzz:
	cargo +nightly fuzz run parser_random_input
