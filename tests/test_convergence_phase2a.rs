//! Convergence phase 2A: language additions whose behavior needs a host the
//! regression pins (`tests/cln/bugfixes/`, run by `wasmtime_runner`) do not
//! have, and the `tests:` forms that only `cln test` runs.
//!
//! - `text.encodeUrl()` / `text.decodeUrl()` call the http module's URL
//!   host functions (decision 3.7).
//! - `http.get/post/put/patch/delete` take an optional `headers` argument
//!   and call the `*_with_headers` host function of their verb (3.7).
//! - `time.unixSeconds()` reads `_time_now` (STD-33).
//! - One-line tests compare with `==`; body tests run statements with
//!   `assert` lines; `assert x == error("m")` expects a failure (TST-01,
//!   TST-02, TST-10).

use std::path::Path;
use std::process::{Command, Output};
use wasmparser::{Parser as WasmParser, Payload};

fn imports_of(source: &str) -> Vec<String> {
    let wasm = clean_language_compiler::compile(source).expect("compilation should succeed");
    let mut names = Vec::new();
    for payload in WasmParser::new(0).parse_all(&wasm) {
        if let Ok(Payload::ImportSection(reader)) = payload {
            for import in reader {
                names.push(import.expect("valid import").name.to_string());
            }
        }
    }
    names
}

fn compile_error(source: &str) -> String {
    match clean_language_compiler::compile(source) {
        Ok(_) => panic!("compilation should fail:\n{source}"),
        Err(errors) => errors
            .iter()
            .map(|e| format!("{e:?} {e}"))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

#[test]
fn url_encoding_methods_call_the_url_host_functions() {
    let imports = imports_of(
        "start:\n\tstring e = \"a b\".encodeUrl()\n\tprint(e)\n\tprint(e.decodeUrl())\n",
    );
    assert!(
        imports.iter().any(|i| i == "http_encode_url"),
        "{imports:?}"
    );
    assert!(
        imports.iter().any(|i| i == "http_decode_url"),
        "{imports:?}"
    );
}

#[test]
fn http_headers_argument_calls_the_with_headers_host_functions() {
    let source = "start:\n\
        \tpairs<string, string> h = {Authorization: \"Bearer x\"}\n\
        \tprint(http.get(\"https://example.com\", h))\n\
        \tprint(http.post(\"https://example.com\", \"b\", h))\n\
        \tprint(http.put(\"https://example.com\", \"b\", h))\n\
        \tprint(http.patch(\"https://example.com\", \"b\", h))\n\
        \tprint(http.delete(\"https://example.com\", h))\n";
    let imports = imports_of(source);
    for host in [
        "http_get_with_headers",
        "http_post_with_headers",
        "http_put_with_headers",
        "http_patch_with_headers",
        "http_delete_with_headers",
    ] {
        assert!(imports.iter().any(|i| i == host), "{host} in {imports:?}");
    }
    // Without headers the plain verbs are called.
    let imports = imports_of("start:\n\tprint(http.get(\"https://example.com\"))\n");
    assert!(imports.iter().any(|i| i == "http_get"), "{imports:?}");
    assert!(
        !imports.iter().any(|i| i == "http_get_with_headers"),
        "{imports:?}"
    );
}

#[test]
fn http_headers_must_be_pairs_of_text() {
    let error = compile_error("start:\n\tprint(http.get(\"https://example.com\", 5))\n");
    assert!(
        // Updated: convergence decision 01-core-syntax.md 1.10 — an argument is SEM016.
        error.contains("SEM016") || error.contains("cannot be used"),
        "{error}"
    );
}

#[test]
fn time_unix_seconds_reads_the_host_clock() {
    let imports = imports_of("start:\n\tinteger t = time.unixSeconds()\n\tprint(t)\n");
    assert!(imports.iter().any(|i| i == "_time_now"), "{imports:?}");
}

#[test]
fn one_line_test_with_single_equals_is_rejected() {
    let error = compile_error(
        "functions:\n\tinteger add(integer a, integer b)\n\t\treturn a + b\n\ntests:\n\t\"adds\": add(1, 2) = 3\n",
    );
    assert!(error.contains("compares with `==`"), "{error}");
}

#[test]
fn assert_outside_a_test_body_is_rejected() {
    let error = compile_error("start:\n\tinteger x = 1\n\tassert x == 1\n");
    assert!(
        error.contains("`assert` stands only in the body of a test"),
        "{error}"
    );
}

fn cln(args: &[&str], cwd: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cln"))
        .args(args)
        .current_dir(cwd)
        .env("HOME", cwd)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .expect("cln runs")
}

const BODY_TESTS: &str = "functions:\n\
\tinteger add(integer a, integer b)\n\
\t\treturn a + b\n\
\n\
\tinteger safeDivide(integer a, integer b)\n\
\t\tif b == 0\n\
\t\t\terror(\"Division by zero\")\n\
\t\treturn a / b\n\
\n\
tests:\n\
\t\"one line\": add(2, 3) == 5\n\
\t\"one line fails\": add(2, 3) == 6\n\
\t\"expected failure\": safeDivide(1, 0) == error(\"Division by zero\")\n\
\t\"body passes\":\n\
\t\tlist<integer> xs = [1, 2]\n\
\t\txs.add(3)\n\
\t\tassert xs.length() == 3\n\
\t\tassert xs == [1, 2, 3]\n\
\t\titerate x in xs\n\
\t\t\tassert x > 0\n\
\t\"body fails at its assert\":\n\
\t\tinteger n = add(1, 1)\n\
\t\tassert n == 3\n\
\t\tprint(\"not reached\")\n\
\t\"body expects a failure\":\n\
\t\tassert safeDivide(1, 0) == error(\"Division by zero\")\n\
\t\tassert safeDivide(4, 2) == 2\n\
\t\"body expected failure does not happen\":\n\
\t\tassert safeDivide(1, 1) == error(\"Division by zero\")\n\
\t\"after\": add(0, 0) == 0\n";

#[test]
fn body_tests_run_their_asserts() {
    let tmp = tempfile::TempDir::new().unwrap();
    std::fs::write(tmp.path().join("t.cln"), BODY_TESTS).unwrap();
    let out = cln(&["test", "t.cln"], tmp.path());
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(!out.status.success(), "{stdout}{stderr}");
    // Updated: convergence decision 03-stdlib-state-async-testing TST-06
    // (label, test text, expected and actual values, a total line).
    for line in [
        "✅ one line: add(2, 3) == 5 (PASS)",
        "❌ one line fails: add(2, 3) == 6 (FAIL: expected 6, got 5)",
        "✅ expected failure: safeDivide(1, 0) == error(\"Division by zero\") (PASS)",
        "✅ body passes (PASS)",
        "❌ body fails at its assert (FAIL: assert n == 3: expected 3, got 2)",
        "✅ body expects a failure (PASS)",
        "❌ body expected failure does not happen (FAIL: assert safeDivide(1, 1) == error(\"Division by zero\"): expected error \"Division by zero\", got no error)",
        "✅ after: add(0, 0) == 0 (PASS)",
        "Test Results: 5 passed, 3 failed, 8 total",
    ] {
        assert!(stdout.contains(line), "{line}\n{stdout}{stderr}");
    }
    assert!(!stdout.contains("not reached"), "{stdout}");
}
