//! Named folders (convergence decision 05, "file access"):
//!
//! - the package manifest's `folders:` list (grammar: `folders_setting`,
//!   modules.md "The manifest's `folders:` list");
//! - the `clean:folders` custom section of every program build (contract C1);
//! - BLD012 / BLD013 for literal `file.*` paths, BLD014 for bad entries
//!   (semantics.md §12);
//! - `file.readBytes` / `file.writeBytes` and `file_last_error` imports, and
//!   the failure messages (contract C4).

use std::path::Path;
use std::process::{Command, Output};

fn compile_in(dir: &Path, source: &str, manifest: &str) -> Output {
    std::fs::write(dir.join("app.cln"), source).unwrap();
    if !manifest.is_empty() {
        std::fs::write(dir.join("main.cln"), manifest).unwrap();
    }
    Command::new(env!("CARGO_BIN_EXE_cln"))
        .args(["compile", "app.cln", "-o", "app.wasm"])
        .current_dir(dir)
        .env("HOME", dir)
        .output()
        .expect("cln runs")
}

fn manifest(folders: &str) -> String {
    format!("package: App\n\tentry: app.cln\n\tfolders:\n{folders}")
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// The payload of the named custom section of the compiled program.
fn section(dir: &Path, name: &str) -> Option<String> {
    let bytes = std::fs::read(dir.join("app.wasm")).unwrap();
    for payload in wasmparser::Parser::new(0).parse_all(&bytes) {
        if let wasmparser::Payload::CustomSection(reader) = payload.unwrap() {
            if reader.name() == name {
                return Some(String::from_utf8(reader.data().to_vec()).unwrap());
            }
        }
    }
    None
}

fn imports(dir: &Path) -> Vec<String> {
    let bytes = std::fs::read(dir.join("app.wasm")).unwrap();
    let mut names = Vec::new();
    for payload in wasmparser::Parser::new(0).parse_all(&bytes) {
        if let wasmparser::Payload::ImportSection(reader) = payload.unwrap() {
            for import in reader {
                names.push(import.unwrap().name.to_string());
            }
        }
    }
    names
}

const READ: &str = "start:\n\tprint(file.read(\"data/a.txt\"))\n";

#[test]
fn program_without_manifest_gets_the_default_data_folder() {
    let dir = tempfile::tempdir().unwrap();
    let out = compile_in(dir.path(), READ, "");
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        section(dir.path(), "clean:folders").as_deref(),
        Some("{\"version\":1,\"folders\":[{\"name\":\"data\",\"path\":\"data\",\"readOnly\":false}]}")
    );
}

#[test]
fn manifest_without_a_list_gets_the_default_data_folder() {
    let dir = tempfile::tempdir().unwrap();
    let out = compile_in(dir.path(), READ, "package: App\n\tentry: app.cln\n");
    assert!(out.status.success(), "{}", text(&out));
    assert!(section(dir.path(), "clean:folders")
        .unwrap()
        .contains("\"name\":\"data\""));
}

#[test]
fn manifest_list_replaces_the_default() {
    let dir = tempfile::tempdir().unwrap();
    let list = "\t\tuploads: \"data/uploads\"\n\t\tconfig: \"config\" read-only\n";
    let source =
        "start:\n\tprint(file.read(\"uploads/a.txt\"))\n\tprint(file.read(\"config/x.txt\"))\n";
    let out = compile_in(dir.path(), source, &manifest(list));
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        section(dir.path(), "clean:folders").as_deref(),
        Some("{\"version\":1,\"folders\":[{\"name\":\"uploads\",\"path\":\"data/uploads\",\"readOnly\":false},{\"name\":\"config\",\"path\":\"config\",\"readOnly\":true}]}")
    );
}

#[test]
fn data_is_only_there_when_listed() {
    let dir = tempfile::tempdir().unwrap();
    let out = compile_in(dir.path(), READ, &manifest("\t\tuploads: \"up\"\n"));
    assert!(!out.status.success());
    assert!(text(&out).contains("BLD012"), "{}", text(&out));
}

#[test]
fn literal_path_outside_the_folders_is_bld012() {
    let expected = "`out.txt` is not inside a named folder: start it with one of `data` (folders are listed in the package manifest)";
    for path in ["out.txt", "../x/y.txt", "/etc/passwd", "data/../../x"] {
        let dir = tempfile::tempdir().unwrap();
        let source = format!("start:\n\tprint(file.read(\"{path}\"))\n");
        let out = compile_in(dir.path(), &source, "");
        let shown = text(&out);
        assert!(!out.status.success(), "{path}: {shown}");
        assert!(shown.contains("BLD012"), "{path}: {shown}");
        if path == "out.txt" {
            assert!(shown.contains(expected), "{shown}");
        }
    }
}

#[test]
fn every_file_function_checks_its_literal_path() {
    for call in [
        "file.write(\"x.txt\", \"a\")",
        "file.append(\"x.txt\", \"a\")",
        "file.delete(\"x.txt\")",
        "file.exists(\"x.txt\")",
        "file.lines(\"x.txt\")",
        "file.readBytes(\"x.txt\")",
        "file.writeBytes(\"x.txt\", bytes.fromList([1]))",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let out = compile_in(dir.path(), &format!("start:\n\t{call}\n"), "");
        assert!(text(&out).contains("BLD012"), "{call}: {}", text(&out));
    }
}

#[test]
fn write_to_a_read_only_folder_is_bld013() {
    let list = "\t\tconfig: \"config\" read-only\n";
    for call in [
        "file.write(\"config/x.txt\", \"a\")",
        "file.append(\"config/x.txt\", \"a\")",
        "file.delete(\"config/x.txt\")",
        "file.writeBytes(\"config/x.bin\", bytes.fromList([1]))",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let out = compile_in(dir.path(), &format!("start:\n\t{call}\n"), &manifest(list));
        let shown = text(&out);
        assert!(!out.status.success(), "{call}: {shown}");
        assert!(
            shown.contains("BLD013") && shown.contains("is in the read-only folder `config`"),
            "{call}: {shown}"
        );
    }
}

#[test]
fn reads_from_a_read_only_folder_compile() {
    let dir = tempfile::tempdir().unwrap();
    let list = "\t\tconfig: \"config\" read-only\n";
    let source = "start:\n\tprint(file.read(\"config/a.txt\"))\n\tprint(file.exists(\"config/a.txt\"))\n\tbytes b = file.readBytes(\"config/a.bin\")\n";
    let out = compile_in(dir.path(), source, &manifest(list));
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn non_literal_paths_are_left_to_run_time() {
    let dir = tempfile::tempdir().unwrap();
    let source = "start:\n\tstring name = \"../../.env\"\n\tprint(file.exists(\"data/\" + name))\n\tprint(file.exists(name))\n";
    let out = compile_in(dir.path(), source, "");
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn bad_folder_entries_are_bld014() {
    let cases = [
        (
            "\t\tUp: \"x\"\n",
            "Invalid folder `Up` in `folders:`: the name must be one lowercase word",
        ),
        (
            "\t\ta: \"x\"\n\t\ta: \"y\"\n",
            "Invalid folder `a` in `folders:`: the name is listed twice",
        ),
        (
            "\t\ta: \"\"\n",
            "Invalid folder `a` in `folders:`: the path is empty",
        ),
        (
            "\t\ta: \"/etc\"\n",
            "Invalid folder `a` in `folders:`: the path must be relative",
        ),
        (
            "\t\ta: \"../x\"\n",
            "Invalid folder `a` in `folders:`: the path must not contain `..`",
        ),
        (
            "\t\ta \"x\"\n",
            "in `folders:`: write the line as `name: \"path\"`",
        ),
    ];
    for (list, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        let out = compile_in(dir.path(), READ, &manifest(list));
        let shown = text(&out);
        assert!(!out.status.success(), "{list}: {shown}");
        assert!(shown.contains("BLD014"), "{list}: {shown}");
        assert!(shown.contains(expected), "{list}: {shown}");
    }
}

#[test]
fn file_calls_import_the_failure_reason_and_bytes_functions() {
    let dir = tempfile::tempdir().unwrap();
    let source = "start:\n\tprint(file.read(\"data/a\"))\n\tbytes b = file.readBytes(\"data/a\")\n\tfile.writeBytes(\"data/b\", b)\n";
    let out = compile_in(dir.path(), source, "");
    assert!(out.status.success(), "{}", text(&out));
    let names = imports(dir.path());
    for wanted in [
        "file_read",
        "file_read_bytes",
        "file_write_bytes",
        "file_last_error",
    ] {
        assert!(names.contains(&wanted.to_string()), "{wanted} in {names:?}");
    }
}

#[test]
fn a_program_without_file_calls_imports_no_file_function() {
    let dir = tempfile::tempdir().unwrap();
    let out = compile_in(dir.path(), "start:\n\tprint(1)\n", "");
    assert!(out.status.success(), "{}", text(&out));
    assert!(imports(dir.path()).iter().all(|n| !n.starts_with("file_")));
    assert!(section(dir.path(), "clean:folders").is_some());
}

#[test]
fn failure_messages_carry_the_prefix_the_path_and_the_reason() {
    // The strings the wrappers build from (contract C4).
    let dir = tempfile::tempdir().unwrap();
    let source = "start:\n\tfile.write(\"data/a\", \"x\")\n\tfile.append(\"data/a\", \"x\")\n\tfile.delete(\"data/a\")\n\tprint(file.read(\"data/a\"))\n\tprint(file.exists(\"data/a\"))\n\tbytes b = file.readBytes(\"data/a\")\n\tfile.writeBytes(\"data/a\", b)\n";
    let out = compile_in(dir.path(), source, "");
    assert!(out.status.success(), "{}", text(&out));
    let wasm = std::fs::read(dir.path().join("app.wasm")).unwrap();
    let hay = String::from_utf8_lossy(&wasm);
    for prefix in [
        "cannot read the file ",
        "cannot write the file ",
        "cannot append to the file ",
        "cannot delete the file ",
        "cannot check the file ",
        "cannot read the bytes of ",
        "cannot write the bytes of ",
    ] {
        assert!(hay.contains(prefix), "missing `{prefix}`");
    }
}

#[test]
fn plugin_builds_carry_no_folders_section() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.cln"), "start:\n\tprint(1)\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_cln"))
        .args(["compile", "app.cln", "--target=plugin", "-o", "app.wasm"])
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .output()
        .expect("cln runs");
    assert!(out.status.success(), "{}", text(&out));
    assert!(section(dir.path(), "clean.abi_version").is_some());
    assert!(section(dir.path(), "clean:folders").is_none());
}

/// Compile `source` in a fresh folder and run it there; its standard output.
fn run(source: &str) -> String {
    let dir = tempfile::tempdir().unwrap();
    let out = compile_in(dir.path(), source, "");
    assert!(out.status.success(), "{}", text(&out));
    let run = Command::new(env!("CARGO_BIN_EXE_wasmtime_runner"))
        .arg(dir.path().join("app.wasm"))
        .current_dir(dir.path())
        .output()
        .expect("wasmtime_runner runs");
    let stdout = String::from_utf8_lossy(&run.stdout).to_string();
    let start = stdout.find("--- Output ---\n").map(|i| i + 15).unwrap_or(0);
    let end = stdout.find("--- End Output ---").unwrap_or(stdout.len());
    stdout[start..end].to_string()
}

#[test]
fn a_failed_write_names_the_path_and_the_reason() {
    // Fixed: was a write into the missing folder `data/nodir/`, expected to
    // fail with `no file`; stdlib/core.md says a writable folder is created
    // on the first write (issue #234), so that write succeeds. A parent that
    // is a file still fails, with the reason `not a folder`.
    let out = run("start:\n\tfile.write(\"data/f.txt\", \"a\")\n\tfile.write(\"data/f.txt/x.txt\", \"a\") onError print(error.message)\n");
    assert_eq!(
        out.trim(),
        "cannot write the file data/f.txt/x.txt: not a folder"
    );
}

#[test]
fn a_write_creates_the_missing_folders() {
    let out = run("start:\n\tfile.write(\"data/nodir/x.txt\", \"a\")\n\tprint(file.exists(\"data/nodir/x.txt\"))\n");
    assert_eq!(out.trim(), "true");
}

#[test]
fn a_failed_delete_names_the_path_and_the_reason() {
    // Fixed: was a delete of the missing file `data/none.txt`, expected to
    // fail with `no file`; stdlib/core.md says deleting a file that is not
    // there does nothing (and file_delete returns 1 then). A path built at
    // run time that names no folder still fails.
    let out = run("start:\n\tstring p = \"out\" + \"/none.txt\"\n\tfile.delete(p) onError print(error.message)\n\tfile.delete(\"data/none.txt\")\n\tprint(\"gone\")\n");
    assert_eq!(
        out.trim(),
        "cannot delete the file out/none.txt: not inside a named folder\ngone"
    );
}

#[test]
fn a_failure_without_a_reason_has_only_the_path() {
    // `file.exists` of a missing file is a plain false and raises nothing.
    let out = run("start:\n\tprint(file.exists(\"data/none.txt\"))\n");
    assert_eq!(out.trim(), "false");
}

/// Write `files` and `source` (and the manifest, when given) into a fresh
/// folder and run `cln test` there; its standard output.
fn test_in(source: &str, manifest: &str, files: &[(&str, &str)]) -> String {
    let dir = tempfile::tempdir().unwrap();
    for (path, content) in files {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    std::fs::write(dir.path().join("app.cln"), source).unwrap();
    if !manifest.is_empty() {
        std::fs::write(dir.path().join("main.cln"), manifest).unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_cln"))
        .args(["test", "app.cln"])
        .current_dir(dir.path())
        .env("HOME", dir.path())
        .output()
        .expect("cln test runs");
    text(&out)
}

#[test]
fn a_test_reads_a_file_of_the_default_folder() {
    // #236: `file.read` in a test trapped instead of reading the file.
    let out = test_in(
        "tests:\n\t\"default folder\": (file.read(\"data/y.txt\") onError \"e\") == \"hi\\n\"\n",
        "",
        &[("data/y.txt", "hi\n")],
    );
    assert!(out.contains("1 passed, 0 failed"), "{out}");
}

#[test]
fn a_test_reads_a_file_of_a_named_folder() {
    let out = test_in(
        "tests:\n\t\"named folder\": (file.read(\"here/x.txt\") onError \"e\") == \"hello\"\n",
        &manifest("\t\there: \".\"\n"),
        &[("x.txt", "hello")],
    );
    assert!(out.contains("1 passed, 0 failed"), "{out}");
}

#[test]
fn a_missing_file_raises_in_a_test() {
    let out = test_in(
        "tests:\n\t\"missing\": (file.read(\"data/none.txt\") onError \"fallback\") == \"fallback\"\n",
        "",
        &[],
    );
    assert!(out.contains("1 passed, 0 failed"), "{out}");
}

#[test]
fn run_time_paths_stay_inside_the_named_folders() {
    // A path built at run time is checked when the call runs: a folder the
    // manifest does not list, a `..` that climbs out, and a write to a
    // read-only folder all raise with their reason.
    let source = "functions:\n\tstring readOf(string path)\n\t\treturn file.read(path) onError error.message\n\tstring writeTo(string path)\n\t\tfile.write(path, \"x\") onError:\n\t\t\treturn error.message\n\t\treturn \"written\"\n\ntests:\n\t\"no folder\": readOf(\"data/\" + \"a.txt\") == \"cannot read the file data/a.txt: not inside a named folder\"\n\t\"climbs out\": readOf(\"conf/\" + \"../x.txt\") == \"cannot read the file conf/../x.txt: not inside a named folder\"\n\t\"read-only\": writeTo(\"conf/\" + \"b.txt\") == \"cannot write the file conf/b.txt: folder conf is read-only\"\n\t\"readable\": readOf(\"conf/\" + \"a.txt\") == \"one\"\n";
    let out = test_in(
        source,
        &manifest("\t\tconf: \"settings\" read-only\n"),
        &[("settings/a.txt", "one"), ("x.txt", "outside")],
    );
    assert!(out.contains("4 passed, 0 failed"), "{out}");
}
