//! The `bytes` type (convergence decision 02 TYP-02, type-system.md "The
//! bytes type"): a checked type for binary data with exactly the operations
//! the specification lists, and no implicit mixing with text.
//!
//! `tests/cln/bugfixes/bytes_*.cln` pin the behaviour of whole programs;
//! the compiler stops at the first errors of a function, so each rejected
//! form is checked here in a program of its own.

use std::path::Path;
use std::process::Command;

/// Compile `source`; `Ok(())` or `Err(compiler output)`.
fn compile(dir: &Path, name: &str, source: &str) -> Result<(), String> {
    let file = dir.join(format!("{name}.cln"));
    let wasm = dir.join(format!("{name}.wasm"));
    std::fs::write(&file, source).expect("write source");
    let out = Command::new(env!("CARGO_BIN_EXE_cln"))
        .arg("compile")
        .arg(&file)
        .arg("-o")
        .arg(&wasm)
        .env("CLEAN_PLUGIN_REGISTRY_VALIDATION", "off")
        .output()
        .expect("run cln");
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// `body` (lines of `start:`) is rejected with `code` and `message`.
fn rejects(name: &str, body: &str, code: &str, message: &str) {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = format!("start:\n\tbytes data = \"ab\".toBytes()\n{body}\n");
    let err = compile(dir.path(), name, &source).expect_err(&format!("`{body}` must not compile"));
    assert!(
        err.contains(code) && err.contains(message),
        "`{body}`: expected {code} \"{message}\", got:\n{err}"
    );
}

#[test]
fn text_is_not_bytes_and_bytes_are_not_text() {
    rejects(
        "text_into_bytes",
        "\tbytes other = \"x\"",
        "SEM001",
        "contradicts the inferred type 'string'",
    );
    rejects(
        "bytes_into_text",
        "\tstring s = data",
        "SEM001",
        "contradicts the inferred type 'bytes'",
    );
    rejects(
        "text_argument",
        "\ttake(\"x\")\n\nfunctions:\n\tvoid take(bytes value)\n\t\tprint(value.length())",
        // Updated: convergence decision 01-core-syntax.md 1.10 — an argument is SEM016.
        "SEM016",
        "A value of type string cannot be used as bytes",
    );
    rejects(
        "integer_into_bytes",
        "\tinteger n = data",
        "SEM001",
        "bytes",
    );
}

#[test]
fn only_equality_operators() {
    rejects(
        "plus",
        "\tbytes joined = data + data",
        "SEM004",
        "This operator is not defined for bytes",
    );
    rejects(
        "less",
        "\tboolean smaller = data < data",
        "SEM004",
        "This operator is not defined for bytes",
    );
    rejects(
        "compare_with_text",
        "\tboolean same = data == \"ab\"",
        "SEM004",
        "A bytes value is compared only with bytes, not with string",
    );
}

#[test]
fn no_text_form() {
    rejects(
        "print",
        "\tprint(data)",
        "SEM004",
        "A bytes value has no text form",
    );
    rejects(
        "placeholder",
        "\tstring s = \"{data}\"",
        "SEM004",
        "A bytes value has no text form",
    );
}

#[test]
fn no_mutation_and_no_other_methods() {
    rejects(
        "element_write",
        "\tdata[0] = 1",
        "SEM004",
        "`bytes` cannot be changed",
    );
    rejects(
        "size",
        "\tinteger n = data.size()",
        "FUNC001",
        "`bytes` has no method 'size'",
    );
    rejects(
        "slice_arguments",
        "\tbytes part = data.slice(1)",
        "FUNC002",
        "`slice()` takes 2 arguments, found 1",
    );
    rejects(
        "index_type",
        "\tinteger o = data[\"a\"]",
        "IDX001",
        "A bytes index must be integer",
    );
}

#[test]
fn the_operations_compile() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = "start:\n\
        \tbytes data = bytes.fromList([1, 2, 3])\n\
        \tinteger first = data[0]\n\
        \tinteger size = data.length()\n\
        \tbytes part = data.slice(0, 2)\n\
        \tlist<integer> octets = data.toList()\n\
        \tstring text = data.toText() onError \"\"\n\
        \tboolean same = part == data\n\
        \tboolean other = part != data\n\
        \tany boxed = data\n\
        \tbytes back = boxed.asBytes() onError data\n\
        \tboolean tagged = boxed is bytes\n";
    compile(dir.path(), "ops", source).expect("every bytes operation compiles");
}
