# Testing Strategy — Clean Language Compiler (old toolchain)

This is the one strategy document for the compiler's tests: what each kind of
test proves, which gate runs it, and how to add a test. Folder layout and
counts are in [`README.md`](./README.md); scripts in
[`../scripts/README.md`](../scripts/README.md).

## 1. What "production ready" means here

A release is production ready when all of these hold, and each one is checked
by a machine, not by a person:

| Property | Checked by |
|---|---|
| Every program in `tests/cln/` compiles to a **valid** WebAssembly module, or is rejected with the right error code | `.cln` corpus (§3.3) |
| Every program with an expected output prints exactly that, and **ends the way it should** (normally, or stopped by its run-time error) | `.cln` corpus |
| The output is the **same at `-O0` and `-O2`**: the optimiser never changes behaviour | `.cln` corpus, `--opt-levels 0,2` |
| The compiler **never crashes** (panic, signal) on any input, good or bad | `.cln` corpus, fuzzing (§3.6) |
| Every error code the compiler can report is **asserted by a test** | `check_error_codes.py` (§3.4) |
| Every rule of `semantics.md` is cited by a test | `spec_coverage.py` |
| Building the same file twice gives the **same bytes** | `wasm_determinism.py` |
| The framework plugins, built by this compiler, pass their own suites | framework gate (§3.7) |
| No previously fixed bug comes back | bugfix pins in `tests/cln/bugfixes/` |

## 2. Principles

1. **The spec is the oracle.** Expected outputs and errors come from
   `foundation/docs/language/` and `grammar.ebnf`, never from what the
   compiler happens to print today.
2. **Never change a test to make it pass.** Fix the compiler. The only
   exception is a test that contradicts the spec: fix the test and leave a
   `// Fixed: was X, spec requires Y` comment naming the spec page.
3. **A bug fix starts with a failing test** in `tests/cln/bugfixes/`, seen to
   fail on the released compiler, committed with the fix.
4. **Every check states its oracle.** A test that only "compiles without
   error" proves little; it is counted and that count may only go down.
5. **Ratchets, not wishes.** Known debt sits in a committed list or number
   (§6). CI fails when the debt grows and says so when it shrinks.
6. **Fast where it runs often.** Commit hooks take seconds, push hooks under
   two minutes warm; expensive checks run nightly.

## 3. The test layers

### 3.1 Unit tests (`src/**`, `cargo test --lib`)

About 900 tests next to the code. They check one stage in isolation: lexer
tokens, parser trees, resolver scopes, type rules, MIR passes, codegen
helpers. Use them for logic that a `.cln` program cannot reach directly
(internal invariants, error paths of the code generator).

### 3.2 Rust integration tests (`tests/*.rs`)

About 680 tests in 185 files. They drive the public API or the `cln` binary
and inspect what a `.cln` file cannot show: emitted WASM imports and exports,
CLI exit codes and JSON output, MCP protocol messages, LSP behaviour, plugin
contracts, memory layout. Use them when the oracle is the *shape* of the
output, not the program's behaviour.

### 3.3 The `.cln` corpus (`tests/cln/`, `scripts/check_regressions.py`)

The main end-to-end suite: about 1,500 Clean programs. Every file is compiled
(a crash of the compiler fails it, whatever the file expects), and its header
says what else must hold:

| Header | Kind | What must hold |
|---|---|---|
| `// Expected output:` + lines | run | Compiled at every level of `--opt-levels`, run in `wasmtime_runner`: stdout equals the lines, and the program ends normally (exit 0) |
| same, with an `error[RUNxxx]: ...` line, or `// Expected exit: error` | run (stops) | Same output, and the program **stops** there (non-zero exit). `Expected exit: error` is for stops the spec prints without a code (`range step is 0`) |
| same, file has a `tests:` block | tests | The output of `cln test` equals the lines |
| `// Expected error:` + lines | error | The compile fails with a diagnostic (exit 1, not a crash) and prints every line (`error[CODE]`, `file.cln:LINE:`, message text) |
| `// Expected compile: success` | compile | Compiles and the module is valid WebAssembly; for server code the plain runner has no host for |
| none | smoke | Compiles to a valid module. Counted, see §6 |

A file whose `libraries:` names a plugin that is not installed is skipped,
so the corpus also runs on a machine with no plugins. `future/` (features not
built yet) and `canaries/` (programs that need a real host) are left out.

`--opt-levels 0,2` is a differential test: the same program at two
optimisation levels must print the same thing. It catches optimiser bugs
(dead-code elimination removing a trap, constant folding that disagrees with
the run-time result) without anyone writing an expected output for them.

### 3.4 Error-code coverage (`scripts/check_error_codes.py`)

Every code in the registry (`docs/platform/error-codes.md`, section 5) that
the compiler can report must be **asserted**: printed in a `.cln` file's
`// Expected error:` / `// Expected output:` block, or named in a string in a
Rust test. Mentioning it in a comment does not count. A new code without a
test fails CI. Codes not tested yet are listed in
`tests/.error_codes_unasserted.txt`.

`scripts/spec_coverage.py` is the weaker, complementary check: every rule of
`semantics.md` is *cited* by some test header.

### 3.5 Determinism (`scripts/wasm_determinism.py`, nightly)

Compiles the corpus in `wasm_determinism_corpus.txt` twice at every
optimisation level and compares the bytes. Known drift is listed in
`wasm_determinism_allowlist.txt`; new drift fails.

### 3.6 Fuzzing and property tests (nightly)

| Target | What it proves |
|---|---|
| `fuzz/parser_random_input` | The parser never panics or hangs on any UTF-8 |
| `fuzz/json_textToData` | The front end survives adversarial JSON literals |
| `fuzz/compile_pipeline` | The **whole compiler** never panics, and every module it emits is valid. Seeded with the corpus (`fuzz/seed_corpus.sh`) so the mutations reach the type checker and code generator |
| `tests/test_json_property.rs` | Generated `json.*` programs round-trip (runs on JSON/codegen changes and nightly) |

A crash found by fuzzing becomes a bugfix pin: reduce it with
`cargo fuzz tmin`, write it as a `.cln` file with the expected error or
output, then fix.

### 3.7 Framework gate (`scripts/framework_gate.sh`)

The framework plugins are Clean programs built by this compiler. The gate
rebuilds them with the compiler under test, runs the framework's suites and
smoke examples, and runs the corpus again with the plugins installed. A
codegen bug that only shows inside a plugin fails here, before a release.

### 3.8 Coverage (nightly report)

`nightly.yml → coverage` measures line coverage of `src/` by the unit tests
**plus** the whole `.cln` corpus (the corpus runs the instrumented `cln`).
It is a report, not a gate: use it to find code no test reaches. Baseline
(compiler 0.33.263): 79 % of lines with the corpus, 57 % with unit tests
alone. `src/mir/` is 83 % with the corpus but 11 % with unit tests alone:
the optimiser is tested almost only end to end.

## 4. Which gate runs what

| Gate | When | Runs | Time |
|---|---|---|---|
| `.githooks/pre-commit` | each commit touching tests | test-quality guard on staged files (`check_test_quality.py --strict`) | seconds |
| `.githooks/pre-push` | each push | quality guard (baseline), `cargo test --lib`, rebuild release `cln`, corpus at `-O0,2`, error-code coverage | ~1–2 min warm |
| `ci.yml` → test suite | push / PR | fmt, clippy `-D warnings`, `cargo test` (unit + integration), build on 4 targets, plugin registry contract, dashboard canary | ~20 min |
| `regressions.yml` | push / PR | corpus at `-O0,2`, error-code coverage, spec-rule citation coverage | ~5 min |
| `architecture-guards.yml` | push / PR | boundary test, test-quality guard | ~5 min |
| `framework-gate.yml` | push to main, release | bugfix pins, plugins rebuilt, framework suites, corpus with plugins | ~30 min |
| `nightly.yml` | 03:47 UTC | full `cargo test`, determinism at all levels, coverage report | ~1 h |
| `fuzz.yml` | 03:17 UTC | three fuzz targets, 5 min each | ~25 min |
| `release.yml` | tag | test suite, regressions, architecture guards and framework gate must pass first | |

Install the hooks once per clone: `bash scripts/install-hooks.sh`.

## 5. Writing a test

1. **Search first.** `grep -rl "<feature>" tests/cln` — extend or reuse a
   file before adding one.
2. **Pick the layer.** Behaviour of a program → `.cln` run file. A rejected
   program → `.cln` error file. The shape of the WASM, the CLI, the LSP or a
   plugin contract → Rust integration test. An internal invariant → unit test.
3. **Pick the folder.** Bug fixes go in `tests/cln/bugfixes/`; spec coverage
   in `tests/cln/spec_compliance/<area>/`; library functions in
   `tests/cln/stdlib/<module>/`; rejected programs by code in
   `tests/cln/validation/`.
4. **Write the header** (bugfix files need all of it; `check_test_quality.py`
   enforces it):

   ```
   // Test: <folder>/<name>
   // Grammar: <production from grammar.ebnf>
   // Semantic: <error code or rule from semantics.md>
   // Fixed in: compiler X.Y.Z            (bugfixes/ only)
   // Expected output:
   //   <exact line 1>
   //   <exact line 2>
   ```

   For a rejected program, leave `// Expected output:` empty and add
   `// Expected error:` with the lines the compile must print. For a program
   that is meant to stop at run time, end the expected output with the
   `error[RUNxxx]: ...` line it prints (add `// Expected exit: error` if the
   spec gives that stop no code).
5. **Keep it small and deterministic.** No plugins unless the bug needs them;
   no time, random numbers or host I/O in an expected output.
6. **See it fail** on the released compiler (for a bug), then see it pass.
7. Run `make regressions` before pushing.

## 6. Ratchets (debt that may only shrink)

| File | Holds | Today |
|---|---|---|
| `tests/.regression_unchecked_max` | corpus files with no expected output (smoke only) | 40 |
| `tests/.error_codes_unasserted.txt` | error codes no test asserts | 11 |
| `tests/.test_quality_baseline.txt` | legacy test files that break the header/quality rules | 16 |
| `scripts/wasm_determinism_allowlist.txt` | files with known byte drift | |

When a check reports that a number went down, lower the number (or delete
the line) in the same commit, so the gain is kept. Never raise a number or
add a line to make CI pass.

## 7. Known gaps and the plan for them

In order of value:

1. **Smoke-only files (40).** 415 of the former 455 got an expected output
   (each checked against the spec first) or a compile-only marker in
   compiler 0.33.265. The 40 left print blank lines or control bytes the
   header cannot hold, print random values, depend on the file system, or
   show open bugs (#233, #234). Give them a header when their issue is
   fixed.
2. **185 Rust test binaries.** Each `tests/*.rs` file links the whole
   compiler and wasmtime: CI needs disk tricks and most of `cargo test` time
   is linking. Merge them into one test crate (`tests/it/main.rs` with one
   module per file) so it links once.
3. **MIR unit tests.** Unit tests alone reach about 11 % of `src/mir/` (the
   corpus reaches 83 %), so an optimiser bug shows up far from its cause. Add pass-level
   unit tests (input MIR → output MIR) for each optimisation, starting with
   the passes that have had bugs (dead-code elimination, constant folding).
4. **Untested error codes (11).** Plugin-loader codes need a fixture plugin
   (`tests/plugin_fixture/`); internal codegen codes need unit tests that
   drive the code generator into the failure.
5. **Performance.** `benches/compiler_benchmarks.rs` exists but no gate runs
   it. Add a nightly run that records compile time and module size of a fixed
   corpus and flags a jump.
6. **Mutation testing.** Run `cargo mutants` on `src/typechecker/` and
   `src/mir/` once a quarter; a surviving mutant is a missing test.

## 8. Commands

```bash
# Everything the push hook runs (build first)
cargo build --release --bin cln --bin wasmtime_runner
python3 scripts/check_regressions.py --all --opt-levels 0,2 --quiet
python3 scripts/check_error_codes.py
python3 scripts/spec_coverage.py

# Only the bugfix pins
python3 scripts/check_regressions.py

# Files that are smoke-only, and codes that have no test
python3 scripts/check_regressions.py --all --list-unchecked --quiet
python3 scripts/check_error_codes.py --report --list

# Unit and integration tests
cargo test --lib
cargo test --test <file-stem>

# Fuzz one target (nightly Rust)
bash fuzz/seed_corpus.sh
cd fuzz && cargo +nightly fuzz run compile_pipeline
```

When asked to "test": build, run the commands in the first block above and
`cargo test`, and report each failure as a GitHub issue (label
`compiler-old`) unless it is fixed in the same session.
