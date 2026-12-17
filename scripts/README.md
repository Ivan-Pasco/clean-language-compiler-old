# Clean Language Compiler Scripts

Scripts for testing and CI. Run them from the
compiler crate root (the scripts `cd` there themselves where needed).

## Checks (used by git hooks and CI)

- **check_regressions.py**: Compiles and runs the `tests/cln/bugfixes/` pins and compares the output with each file's `// Expected output:` (or `// Expected error:`) header. With `--all` it checks every such file under `tests/cln/` and fails when more files lack a header than `tests/.regression_unchecked_max` allows.
- **check_test_quality.py**: Rejects vacuous or placeholder tests (rules R1–R4, C1–C3).
- **wasm_determinism.py**: Checks that compiling the corpus in `wasm_determinism_corpus.txt` twice yields identical WASM (`wasm_determinism_allowlist.txt` lists known exceptions). A corpus entry that does not compile fails the check.
- **framework_gate.sh**: Rebuilds the framework plugins with this compiler and runs the framework suites (the `Framework gate` workflow).

## Manual tools

- **spec_coverage.py**: Reports which grammar productions and semantic rules are cited by a test. No workflow runs it.

## Setup

- **install-hooks.sh**: Points git at the repo-tracked hooks in `.githooks/`.

## Workflows

- **CI_CD_WORKFLOW.md**: The `comita` release workflow.
