//! `stripChecks` removes the `after` and `always` contract checks from a
//! build, never `before` (decision 2.8, CON-12; contracts.md §6.2). It is set
//! by `build: stripChecks = true` in the entry file or by
//! `cln compile --release`:
//!
//! | `build:`              | development build | `--release` build |
//! |-----------------------|-------------------|-------------------|
//! | none                  | checked           | stripped          |
//! | `stripChecks = false` | checked           | stripped          |
//! | `stripChecks = true`  | stripped          | stripped          |
//!
//! Grammar: grammar.ebnf `build_block`, `build_field`, `contract_header`.
//!
//! Updated: convergence decision 02 2.8 / 03 3.4 — this file tested
//! `build: rules = ...` for state `rules:`; both were replaced (state
//! `always:` is checked after every change and stripped by `stripChecks`).

use std::path::Path;
use std::process::{Command, Output};

/// A program whose `after:` condition and class and state `always:`
/// conditions are false; `setting` is the `build:` block (or empty).
fn program(build: &str) -> String {
    format!(
        "{build}start:\n\tprint(f(2))\n\tBox b = Box(1)\n\tb.drop()\n\tcount = -5\n\
         \tprint(\"end of start\")\n\n\
         state:\n\tinteger count = 0\n\n\talways:\n\t\tcount >= 0\n\n\
         class Box\n\talways:\n\t\tsize >= 0\n\n\tpublic:\n\t\tinteger size\n\n\
         \tfunctions:\n\t\tpublic:\n\t\t\tvoid drop()\n\t\t\t\tsize = size - 5\n\n\
         functions:\n\tinteger f(integer n)\n\t\tbefore:\n\t\t\tn > 0\n\t\tafter:\n\
         \t\t\tresult < 0\n\t\treturn n\n"
    )
}

fn compile(dir: &Path, source: &str, release: bool) -> Output {
    let input = dir.join("app.cln");
    std::fs::write(&input, source).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_cln"));
    command
        .args(["compile", "app.cln", "-o", "app.wasm"])
        .current_dir(dir)
        .env("HOME", dir);
    if release {
        command.arg("--release");
    }
    command.output().expect("cln runs")
}

/// Compile `source` and run it: its standard output.
fn run(source: &str, release: bool) -> String {
    let dir = tempfile::tempdir().unwrap();
    let compiled = compile(dir.path(), source, release);
    assert!(
        compiled.status.success(),
        "compile failed:\n{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    let run = Command::new(env!("CARGO_BIN_EXE_wasmtime_runner"))
        .arg(dir.path().join("app.wasm"))
        .output()
        .expect("wasmtime_runner runs");
    String::from_utf8_lossy(&run.stdout).to_string()
}

/// True when the `after:` check stopped the program.
fn checked(build: &str, release: bool) -> bool {
    let stdout = run(&program(build), release);
    if stdout.contains("Contract violation: after failed at f:") {
        assert!(!stdout.contains("end of start"), "stdout:\n{stdout}");
        return true;
    }
    assert!(
        stdout.contains("end of start") && !stdout.contains("Contract violation"),
        "a stripped build runs to the end with no check; stdout:\n{stdout}"
    );
    false
}

#[test]
fn no_build_block_checks_except_in_a_release_build() {
    assert!(checked("", false));
    assert!(!checked("", true));
}

#[test]
fn strip_checks_false_checks_except_in_a_release_build() {
    let build = "build:\n\tstripChecks = false\n\n";
    assert!(checked(build, false));
    assert!(!checked(build, true));
}

#[test]
fn strip_checks_true_never_checks_after_and_always() {
    let build = "build:\n\tstripChecks = true\n\n";
    assert!(!checked(build, false));
    assert!(!checked(build, true));
}

#[test]
fn before_is_checked_in_a_stripped_build() {
    let source = program("build:\n\tstripChecks = true\n\n").replace("print(f(2))", "print(f(0))");
    for release in [false, true] {
        let stdout = run(&source, release);
        assert!(
            stdout.contains("Contract violation: before failed at f:"),
            "stdout:\n{stdout}"
        );
    }
}
