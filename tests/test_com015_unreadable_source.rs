//! COM015 — Source File Unreadable (docs/language/semantics.md).
//!
//! The entry file named on the command line, or in the package manifest's
//! `entry:`, cannot be read: the build stops with `error[COM015]` and a
//! non-zero exit code. Both forms are checked through the real `cln` binary.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("cln-com015-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn compile_in(dir: &PathBuf, file: &str) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_cln"))
        .current_dir(dir)
        .args(["compile", file, "-o", "out.wasm"])
        .output()
        .expect("run cln");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

#[test]
fn missing_entry_file_on_the_command_line_is_com015() {
    let dir = scratch_dir("cli");
    let (ok, text) = compile_in(&dir, "nothere.cln");
    assert!(
        !ok,
        "compiling a file that does not exist must fail:\n{}",
        text
    );
    assert!(
        text.contains("error[COM015]"),
        "expected error[COM015]:\n{}",
        text
    );
    assert!(
        text.contains("Failed to read entry file"),
        "expected the spec message:\n{}",
        text
    );
    assert!(!dir.join("out.wasm").exists(), "no output is written");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn missing_package_entry_is_com015() {
    let dir = scratch_dir("manifest");
    fs::write(
        dir.join("main.cln"),
        "package: MyApp\n\tentry: app/nothere.cln\n",
    )
    .unwrap();
    let (ok, text) = compile_in(&dir, "main.cln");
    assert!(
        !ok,
        "a manifest whose entry does not exist must fail:\n{}",
        text
    );
    assert!(
        text.contains("error[COM015]"),
        "expected error[COM015]:\n{}",
        text
    );
    assert!(
        text.contains("Package entry"),
        "expected the spec message:\n{}",
        text
    );
    assert!(!dir.join("out.wasm").exists(), "no output is written");
    let _ = fs::remove_dir_all(&dir);
}
