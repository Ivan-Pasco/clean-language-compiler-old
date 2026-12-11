//! `cln test` runs `tests:` blocks with `wasmtime_runner` and fails when a
//! test fails.
//!
//! - The runner is found next to the real `cln` binary when `cln` is a
//!   symlink (`~/.cleen/bin/cln` -> `~/.cleen/versions/<v>/cln`).
//! - Without a runner that reports failures, `cln test` is an error instead
//!   of passing through a runner that cannot see them.
//! - Directory arguments run the `.cln` files inside them.
//! - Tests of a file without `start:` run once.
//! - `--json` writes one JSON document to stdout.
//! - A test that traps fails on its own; the tests after it still run and
//!   the summary is printed (decision TST-11).
//! - Only `cln test` builds a file with its tests (TST-03); a last argument
//!   that is not a file is a name filter (TST-05); a normal build leaves
//!   the tests out.

use std::path::Path;
use std::process::{Command, Output};

const FAILING_TESTS: &str = "functions:\n\tinteger add(integer a, integer b)\n\t\treturn a + b\n\ntests:\n\t\"wrong\": add(1, 2) == 4\n\t\"right\": add(1, 2) == 3\n";
const TRAPPING_TEST: &str = "functions:\n\tinteger unwrap(integer? v)\n\t\treturn v!\n\ntests:\n\t\"trap\": unwrap(none) == 1\n\t\"after trap\": 1 == 1\n";
const PASSING_TESTS: &str = "functions:\n\tinteger add(integer a, integer b)\n\t\treturn a + b\n\ntests:\n\t\"right\": add(1, 2) == 3\n";

fn run(cln: &Path, args: &[&str], cwd: &Path) -> Output {
    Command::new(cln)
        .args(args)
        .current_dir(cwd)
        .env("HOME", cwd)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("cln runs")
}

fn cln(args: &[&str], cwd: &Path) -> Output {
    run(Path::new(env!("CARGO_BIN_EXE_cln")), args, cwd)
}

fn text(out: &Output) -> (String, String) {
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[cfg(unix)]
#[test]
fn failing_tests_fail_through_a_symlinked_cln() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("bin")).unwrap();
    let link = tmp.path().join("bin/cln");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_cln"), &link).unwrap();
    std::fs::write(tmp.path().join("t.cln"), FAILING_TESTS).unwrap();

    let out = run(&link, &["test", "t.cln"], tmp.path());
    let (stdout, stderr) = text(&out);
    assert!(!out.status.success(), "{stdout}{stderr}");
    // Updated: convergence decision 03-stdlib-state-async-testing TST-06
    // (the run ends with a `Test Results:` total line).
    assert!(
        stdout.contains("Test Results: 1 passed, 1 failed, 2 total"),
        "{stdout}{stderr}"
    );
}

#[cfg(unix)]
#[test]
fn without_wasmtime_runner_cln_test_is_an_error() {
    use std::os::unix::fs::PermissionsExt;

    // A copy of cln with no runner beside it or on PATH, and a clean-runner
    // that exits 0 whatever happens: the run must not pass through it.
    let tmp = tempfile::TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    std::fs::create_dir(tmp.path().join("bin")).unwrap();
    let alone = tmp.path().join("bin/cln");
    if std::fs::hard_link(env!("CARGO_BIN_EXE_cln"), &alone).is_err() {
        std::fs::copy(env!("CARGO_BIN_EXE_cln"), &alone).unwrap();
    }
    let fake_dir = tmp.path().join(".cleen/clean-runner/9.9.9");
    std::fs::create_dir_all(&fake_dir).unwrap();
    let fake = fake_dir.join("clean-runner");
    std::fs::write(&fake, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(tmp.path().join("t.cln"), FAILING_TESTS).unwrap();

    let out = run(&alone, &["test", "t.cln"], tmp.path());
    let (stdout, stderr) = text(&out);
    assert!(!out.status.success(), "{stdout}{stderr}");
    assert!(stderr.contains("wasmtime_runner not found"), "{stderr}");
}

#[test]
fn directory_argument_runs_its_test_files() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::create_dir(tmp.path().join("suite")).unwrap();
    std::fs::write(tmp.path().join("suite/a.cln"), PASSING_TESTS).unwrap();

    let out = cln(&["test", "suite"], tmp.path());
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stdout}{stderr}");
    // Updated: convergence decision 03-stdlib-state-async-testing TST-06.
    assert!(
        stdout.contains("✅ right: add(1, 2) == 3 (PASS)"),
        "{stdout}"
    );

    std::fs::write(tmp.path().join("suite/b.cln"), FAILING_TESTS).unwrap();
    let out = cln(&["test", "suite"], tmp.path());
    assert!(
        !out.status.success(),
        "a failing file in the directory fails the run"
    );
}

#[test]
fn tests_of_a_file_without_start_run_once() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(tmp.path().join("t.cln"), PASSING_TESTS).unwrap();
    let out = cln(&["test", "t.cln"], tmp.path());
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stdout}{stderr}");
    // Updated: convergence decision 03-stdlib-state-async-testing TST-06.
    assert_eq!(
        stdout.matches("right: add(1, 2) == 3 (PASS)").count(),
        1,
        "{stdout}"
    );
}

#[test]
fn json_test_output_is_one_json_document() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(tmp.path().join("t.cln"), FAILING_TESTS).unwrap();
    let out = cln(&["--json", "test", "t.cln"], tmp.path());
    let (stdout, stderr) = text(&out);
    assert!(!out.status.success());
    let json: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}):\n{stdout}\nstderr:\n{stderr}"));
    assert_eq!(json["success"], false);
    let file = &json["files"][0];
    assert_eq!(file["file"], "t.cln");
    assert_eq!(file["passed"], false);
    // Updated: convergence decision 03-stdlib-state-async-testing TST-06
    // (one line per test with the expected and actual values, then the
    // total).
    assert_eq!(
        file["output"],
        serde_json::json!([
            "❌ wrong: add(1, 2) == 4 (FAIL: expected 4, got 3)",
            "✅ right: add(1, 2) == 3 (PASS)",
            "",
            "Test Results: 1 passed, 1 failed, 2 total"
        ])
    );
}

#[test]
fn a_trapping_test_fails_alone_and_the_others_still_run() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(tmp.path().join("t.cln"), TRAPPING_TEST).unwrap();
    let out = cln(&["test", "t.cln"], tmp.path());
    let (stdout, stderr) = text(&out);
    assert!(!out.status.success(), "{stdout}{stderr}");
    // Updated: convergence decision 03-stdlib-state-async-testing TST-06.
    assert!(
        stdout.contains("❌ trap: unwrap(none) == 1 (FAIL: stopped: "),
        "{stdout}{stderr}"
    );
    assert!(
        stdout.contains("✅ after trap: 1 == 1 (PASS)"),
        "{stdout}{stderr}"
    );
    assert!(
        stdout.contains("Test Results: 1 passed, 1 failed, 2 total"),
        "{stdout}{stderr}"
    );
}

#[test]
fn a_name_filter_runs_only_the_matching_tests() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(tmp.path().join("t.cln"), FAILING_TESTS).unwrap();
    let out = cln(&["test", "t.cln", "righ"], tmp.path());
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stdout}{stderr}");
    assert!(
        stdout.contains("✅ right: add(1, 2) == 3 (PASS)"),
        "{stdout}"
    );
    assert!(!stdout.contains("wrong"), "{stdout}");
    assert!(
        stdout.contains("Test Results: 1 passed, 0 failed, 1 total"),
        "{stdout}"
    );

    let out = cln(&["test", "t.cln", "nothing"], tmp.path());
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stdout}{stderr}");
    assert!(stdout.contains("no tests match 'nothing'"), "{stdout}");
}

#[test]
fn an_anonymous_test_is_named_by_its_text() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("t.cln"),
        "tests:\n\t\"hi\".toUpperCase() == \"Hi\"\n\t[1, 2].length() == 2\n",
    )
    .unwrap();
    let out = cln(&["test", "t.cln"], tmp.path());
    let (stdout, _) = text(&out);
    assert!(!out.status.success(), "{stdout}");
    assert!(
        stdout.contains("❌ \"hi\".toUpperCase() == \"Hi\" (FAIL: expected \"Hi\", got \"HI\")"),
        "{stdout}"
    );
    assert!(
        stdout.contains("✅ [1, 2].length() == 2 (PASS)"),
        "{stdout}"
    );

    // The filter matches an anonymous test by its text.
    let out = cln(&["test", "t.cln", "length"], tmp.path());
    let (stdout, _) = text(&out);
    assert!(out.status.success(), "{stdout}");
}

#[test]
fn a_test_run_does_not_run_start() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(
        tmp.path().join("t.cln"),
        "start:\n\tprint(\"start ran\")\n\ntests:\n\t1 + 1 == 2\n",
    )
    .unwrap();
    let out = cln(&["test", "t.cln"], tmp.path());
    let (stdout, stderr) = text(&out);
    assert!(out.status.success(), "{stdout}{stderr}");
    assert!(!stdout.contains("start ran"), "{stdout}");
    assert!(stdout.contains("✅ 1 + 1 == 2 (PASS)"), "{stdout}");
}

#[test]
fn a_normal_build_leaves_the_tests_out() {
    let wasm =
        clean_language_compiler::compile_with_file(PASSING_TESTS, "t.cln").expect("compiles");
    let exports: Vec<String> = wasmparser::Parser::new(0)
        .parse_all(&wasm)
        .filter_map(Result::ok)
        .filter_map(|payload| match payload {
            wasmparser::Payload::ExportSection(section) => Some(
                section
                    .into_iter()
                    .filter_map(Result::ok)
                    .map(|export| export.name.to_string())
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .flatten()
        .collect();
    assert!(
        !exports
            .iter()
            .any(|name| name.starts_with("_test:") || name == "_run_tests"),
        "{exports:?}"
    );

    let test_build = clean_language_compiler::with_tests(|| {
        clean_language_compiler::compile_with_file(PASSING_TESTS, "t.cln")
    })
    .expect("compiles");
    assert!(test_build.len() > wasm.len());

    // A test with a type error is reported by a normal build too.
    let errors =
        clean_language_compiler::compile_with_file("tests:\n\t\"bad\": 1 + 1 == \"2\"\n", "t.cln")
            .expect_err("the test does not type-check");
    assert!(!errors.is_empty());
}
