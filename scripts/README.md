# Clean Language Compiler Scripts

Scripts for testing and CI. Run them from the
compiler crate root (the scripts `cd` there themselves where needed).

## Checks (used by git hooks and CI)

- **check_regressions.py**: The `.cln` corpus check. Compiles every file and checks it against its header: expected output and a normal end (or the expected run-time stop), expected error, or a valid module. A compiler crash always fails. Without flags it checks the `tests/cln/bugfixes/` pins; `--all` checks all of `tests/cln/` (header-less files must compile to a valid module, and their number may not exceed `tests/.regression_unchecked_max`); `--opt-levels 0,2` runs every program at each level; `-j` sets parallelism.
- **check_error_codes.py**: Every error code the compiler can report must be asserted by a test (a `.cln` expected block or a Rust test string). Codes without one are listed in `tests/.error_codes_unasserted.txt`, which may only shrink.
- **check_test_quality.py**: Rejects vacuous or placeholder tests (rules R1–R4, C1–C3).
- **wasm_determinism.py**: Checks that compiling the corpus in `wasm_determinism_corpus.txt` twice yields identical WASM (`wasm_determinism_allowlist.txt` lists known exceptions). A corpus entry that does not compile fails the check.
- **framework_gate.sh**: Rebuilds the framework plugins with this compiler and runs the framework suites (the `Framework gate` workflow).

## Reports

- **spec_coverage.py**: Checks that every rule of `semantics.md` is cited by a test header. `regressions.yml` runs it on the vendored copy (`--spec src/error/spec/semantics.md`).

## Setup

- **install-hooks.sh**: Points git at the repo-tracked hooks in `.githooks/`.

## Workflows

- **CI_CD_WORKFLOW.md**: The `comita` release workflow.
