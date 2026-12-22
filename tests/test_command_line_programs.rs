//! Command-line programs (convergence decision 06):
//!
//! - the package manifest's `commands:` list (grammar: `commands_setting`,
//!   modules.md "Command-Line Programs") and the `clean:commands` custom
//!   section of every program build (contract C1);
//! - BLD015 for bad entries, BLD016 for a literal command name that is not
//!   listed, BLD017 for `env.args` / `process.*` in a program with
//!   `endpoints:` (semantics.md §12);
//! - the folder functions `file.list`, `file.isFolder`, `file.makeFolder`,
//!   `file.copy`, `file.size` and their BLD012 / BLD013 checks;
//! - the host imports `_env_args`, `_process_run`, `_process_last_error`,
//!   `_process_exit`, imported only when used;
//! - `cln run <input> [WORDS...]` passes the words and the exit status.

use std::path::Path;
use std::process::{Command, Output};

fn cln(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cln"))
        .args(args)
        .current_dir(dir)
        .env("HOME", dir)
        .output()
        .expect("cln runs")
}

fn compile_in(dir: &Path, source: &str, manifest: &str) -> Output {
    std::fs::write(dir.join("app.cln"), source).unwrap();
    if !manifest.is_empty() {
        std::fs::write(dir.join("main.cln"), manifest).unwrap();
    }
    cln(dir, &["compile", "app.cln", "-o", "app.wasm"])
}

fn manifest(settings: &str) -> String {
    format!("package: App\n\tentry: app.cln\n{settings}")
}

fn commands(list: &str) -> String {
    manifest(&format!("\tcommands:\n{list}"))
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

fn frame_server_installed() -> bool {
    std::env::var_os("HOME")
        .map(|home| {
            Path::new(&home)
                .join(".cleen/plugins/frame.server")
                .exists()
        })
        .unwrap_or(false)
}

const PLAIN: &str = "start:\n\tprint(1)\n";

// ---- the manifest list and the section -------------------------------------

#[test]
fn a_program_without_a_manifest_has_an_empty_command_list() {
    let dir = tempfile::tempdir().unwrap();
    let out = compile_in(dir.path(), PLAIN, "");
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        section(dir.path(), "clean:commands").as_deref(),
        Some("{\"version\":1,\"commands\":[]}")
    );
}

#[test]
fn a_manifest_without_the_list_has_an_empty_command_list() {
    let dir = tempfile::tempdir().unwrap();
    let out = compile_in(dir.path(), PLAIN, &manifest(""));
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        section(dir.path(), "clean:commands").as_deref(),
        Some("{\"version\":1,\"commands\":[]}")
    );
}

#[test]
fn the_manifest_list_is_written_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let list = "\t\tgit: \"git\"\n\t\tbuild: \"cargo\" // the build tool\n";
    let out = compile_in(dir.path(), PLAIN, &commands(list));
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        section(dir.path(), "clean:commands").as_deref(),
        Some("{\"version\":1,\"commands\":[{\"name\":\"git\",\"program\":\"git\"},{\"name\":\"build\",\"program\":\"cargo\"}]}")
    );
}

#[test]
fn the_commands_list_and_the_folders_list_can_both_be_given() {
    let dir = tempfile::tempdir().unwrap();
    let settings = "\tfolders:\n\t\there: \".\"\n\tcommands:\n\t\tgit: \"git\"\n";
    let out = compile_in(dir.path(), PLAIN, &manifest(settings));
    assert!(out.status.success(), "{}", text(&out));
    assert!(section(dir.path(), "clean:folders")
        .unwrap()
        .contains("\"name\":\"here\""));
    assert!(section(dir.path(), "clean:commands")
        .unwrap()
        .contains("\"name\":\"git\""));
}

#[test]
fn plugin_builds_carry_no_commands_section() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.cln"), PLAIN).unwrap();
    let out = cln(
        dir.path(),
        &["compile", "app.cln", "--target=plugin", "-o", "app.wasm"],
    );
    assert!(out.status.success(), "{}", text(&out));
    assert!(section(dir.path(), "clean:commands").is_none());
}

#[test]
fn bad_command_entries_are_bld015() {
    let cases = [
        (
            "\t\tGit: \"git\"\n",
            "Invalid command `Git` in `commands:`: the name must be one lowercase word",
        ),
        (
            "\t\ta: \"x\"\n\t\ta: \"y\"\n",
            "Invalid command `a` in `commands:`: the name is listed twice",
        ),
        (
            "\t\ta: \"\"\n",
            "Invalid command `a` in `commands:`: the program is empty",
        ),
        (
            "\t\ta: \"git status\"\n",
            "Invalid command `a` in `commands:`: the program must not contain a space",
        ),
        (
            "\t\ta \"x\"\n",
            "in `commands:`: write the line as `name: \"program\"`",
        ),
        (
            "\t\ta: x\n",
            "in `commands:`: write the line as `name: \"program\"`",
        ),
    ];
    for (list, expected) in cases {
        let dir = tempfile::tempdir().unwrap();
        let out = compile_in(dir.path(), PLAIN, &commands(list));
        let shown = text(&out);
        assert!(!out.status.success(), "{list}: {shown}");
        assert!(shown.contains("BLD015"), "{list}: {shown}");
        assert!(shown.contains(expected), "{list}: {shown}");
    }
}

// ---- BLD016 ------------------------------------------------------------------

#[test]
fn a_literal_name_that_is_not_listed_is_bld016() {
    let expected = "`rm` is not a listed command: add it to `commands:` in the package manifest";
    for call in [
        "process.run(\"rm\", [\"x\"])",
        "process.run(\"rm\", [\"x\"], \"data\")",
        "process.runFor(5, \"rm\", [\"x\"])",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let source = format!("start:\n\tProcessResult r = {call}\n\tprint(r.code)\n");
        let out = compile_in(dir.path(), &source, &commands("\t\tgit: \"git\"\n"));
        let shown = text(&out);
        assert!(!out.status.success(), "{call}: {shown}");
        assert!(shown.contains("BLD016"), "{call}: {shown}");
        assert!(shown.contains(expected), "{call}: {shown}");
    }
}

#[test]
fn no_list_means_no_command_can_be_named() {
    let dir = tempfile::tempdir().unwrap();
    let source = "start:\n\tProcessResult r = process.run(\"git\", [])\n";
    let out = compile_in(dir.path(), source, "");
    assert!(text(&out).contains("BLD016"), "{}", text(&out));
}

#[test]
fn listed_and_run_time_names_compile() {
    let dir = tempfile::tempdir().unwrap();
    let source = "start:\n\tstring other = \"made-at-run-time\"\n\tProcessResult a = process.run(\"git\", [\"status\"])\n\tProcessResult b = process.runFor(10, \"git\", [\"log\"])\n\tProcessResult c = process.run(other, [])\n\tprint(a.output + b.errors)\n\tprint(c.code)\n";
    let out = compile_in(dir.path(), source, &commands("\t\tgit: \"git\"\n"));
    assert!(out.status.success(), "{}", text(&out));
}

// ---- BLD017 ------------------------------------------------------------------

#[test]
fn command_line_calls_in_a_program_with_endpoints_are_bld017() {
    if !frame_server_installed() {
        eprintln!("skipping: frame.server plugin not installed");
        return;
    }
    for call in [
        "list<string> w = env.args()",
        "ProcessResult r = process.run(\"git\", [])",
        "ProcessResult r = process.runFor(3, \"git\", [])",
        "process.exit(1)",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let source = format!(
            "libraries: server\n\nendpoints:\n\tGET \"/hello\":\n\t\treturn res.text(\"hi\", \"text/plain\", 200)\n\nstart:\n\t{call}\n"
        );
        // The real home: the `server` library is an installed plugin.
        std::fs::write(dir.path().join("app.cln"), &source).unwrap();
        std::fs::write(dir.path().join("main.cln"), commands("\t\tgit: \"git\"\n")).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_cln"))
            .args(["compile", "app.cln", "-o", "app.wasm"])
            .current_dir(dir.path())
            .output()
            .expect("cln runs");
        let shown = text(&out);
        assert!(!out.status.success(), "{call}: {shown}");
        assert!(shown.contains("BLD017"), "{call}: {shown}");
        assert!(
            shown.contains("is only for command-line programs: this program has `endpoints:`"),
            "{call}: {shown}"
        );
    }
}

#[test]
fn command_line_calls_in_browser_code_are_bld017() {
    for call in [
        "list<string> w = env.args()",
        "ProcessResult r = process.run(\"git\", [])",
        "process.exit(1)",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let entry = dir.path().join("app.cln");
        // A client build drops `start:`; the calls are in a function.
        std::fs::write(
            &entry,
            format!("start:\n\tprint(1)\n\nfunctions:\n\tvoid helper()\n\t\t{call}\n"),
        )
        .unwrap();
        std::fs::write(dir.path().join("main.cln"), commands("\t\tgit: \"git\"\n")).unwrap();
        let errors = match clean_language_compiler::compile_multi_file_client_mode(
            &entry,
            vec![dir.path().to_path_buf()],
            0,
        ) {
            Ok(_) => panic!("{call}: browser code must not compile"),
            Err(errors) => errors,
        };
        let shown: Vec<String> = errors.iter().map(|e| format!("{e:?} {e}")).collect();
        let shown = shown.join("\n");
        assert!(shown.contains("BLD017"), "{call}: {shown}");
        assert!(
            shown.contains("is only for command-line programs: this is browser code"),
            "{call}: {shown}"
        );
    }
}

#[test]
fn a_command_line_program_has_no_bld017() {
    let dir = tempfile::tempdir().unwrap();
    let source = "start:\n\tlist<string> words = env.args()\n\tif words.length() == 0\n\t\tprocess.exit(2)\n\tprint(words.length())\n";
    let out = compile_in(dir.path(), source, "");
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn a_function_named_process_still_compiles() {
    // `process` was an ordinary name before the namespace existed.
    let dir = tempfile::tempdir().unwrap();
    let source = "start:\n\tprint(process(\"a\"))\n\nfunctions:\n\tstring process(string value)\n\t\treturn value\n";
    let out = compile_in(dir.path(), source, "");
    assert!(out.status.success(), "{}", text(&out));
}

// ---- process.exit ends the program -------------------------------------------------

#[test]
fn process_exit_ends_an_on_error_block() {
    // Nothing falls through the block, so `r` is always set after it.
    let dir = tempfile::tempdir().unwrap();
    let source = "start:\n\tProcessResult r = process.run(\"git\", [\"status\"]) onError:\n\t\tprint(\"git did not run: \" + error.message)\n\t\tprocess.exit(1)\n\tprint(r.output)\n";
    let out = compile_in(dir.path(), source, &commands("\t\tgit: \"git\"\n"));
    assert!(out.status.success(), "{}", text(&out));
}

// ---- the folder functions ---------------------------------------------------------

#[test]
fn folder_functions_accept_the_bare_folder_name() {
    let dir = tempfile::tempdir().unwrap();
    let source = "start:\n\tlist<string> a = file.list(\"data\")\n\tprint(file.isFolder(\"data\"))\n\tfile.makeFolder(\"data\")\n\tprint(a.length())\n";
    let out = compile_in(dir.path(), source, "");
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn read_functions_do_not_accept_the_bare_folder_name() {
    for call in [
        "file.read(\"data\")",
        "file.size(\"data\")",
        "file.exists(\"data\")",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let out = compile_in(dir.path(), &format!("start:\n\t{call}\n"), "");
        assert!(text(&out).contains("BLD012"), "{call}: {}", text(&out));
    }
}

#[test]
fn every_folder_function_checks_its_literal_path() {
    for call in [
        "file.list(\"x\")",
        "file.isFolder(\"x\")",
        "file.makeFolder(\"x\")",
        "file.size(\"x.txt\")",
        "file.copy(\"x.txt\", \"data/b.txt\")",
        "file.copy(\"data/a.txt\", \"x.txt\")",
    ] {
        let dir = tempfile::tempdir().unwrap();
        let out = compile_in(dir.path(), &format!("start:\n\t{call}\n"), "");
        let shown = text(&out);
        assert!(!out.status.success(), "{call}: {shown}");
        assert!(shown.contains("BLD012"), "{call}: {shown}");
    }
}

#[test]
fn make_folder_and_the_copy_target_are_writes() {
    let list = "\tfolders:\n\t\tconfig: \"config\" read-only\n\t\tdata: \"data\"\n";
    for call in [
        "file.makeFolder(\"config\")",
        "file.makeFolder(\"config/sub\")",
        "file.copy(\"data/a.txt\", \"config/a.txt\")",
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
fn reads_of_a_read_only_folder_compile() {
    let list = "\tfolders:\n\t\tconfig: \"config\" read-only\n\t\tdata: \"data\"\n";
    let source = "start:\n\tprint(file.list(\"config\").length())\n\tprint(file.isFolder(\"config\"))\n\tprint(file.size(\"config/a.txt\"))\n\tfile.copy(\"config/a.txt\", \"data/a.txt\")\n";
    let dir = tempfile::tempdir().unwrap();
    let out = compile_in(dir.path(), source, &manifest(list));
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn folder_function_paths_built_at_run_time_are_left_to_the_host() {
    let dir = tempfile::tempdir().unwrap();
    let source = "start:\n\tstring p = \"../../x\"\n\tprint(file.list(p).length())\n\tfile.makeFolder(p)\n\tfile.copy(p, p)\n\tprint(file.size(p))\n\tprint(file.isFolder(p))\n";
    let out = compile_in(dir.path(), source, "");
    assert!(out.status.success(), "{}", text(&out));
}

// ---- host imports -----------------------------------------------------------------

#[test]
fn folder_functions_import_their_host_functions() {
    let dir = tempfile::tempdir().unwrap();
    let source = "start:\n\tprint(file.list(\"data\").length())\n\tprint(file.isFolder(\"data\"))\n\tfile.makeFolder(\"data/x\")\n\tfile.copy(\"data/a\", \"data/b\")\n\tprint(file.size(\"data/a\"))\n";
    let out = compile_in(dir.path(), source, "");
    assert!(out.status.success(), "{}", text(&out));
    let names = imports(dir.path());
    for wanted in [
        "file_list_dir",
        "file_is_directory",
        "file_mkdir",
        "file_copy",
        "file_size",
        "file_last_error",
    ] {
        assert!(names.contains(&wanted.to_string()), "{wanted} in {names:?}");
    }
    assert!(
        names
            .iter()
            .all(|n| n != "_env_args" && !n.starts_with("_process_")),
        "{names:?}"
    );
}

#[test]
fn each_folder_function_imports_only_its_own_host_function() {
    let cases = [
        ("print(file.size(\"data/a\"))", "file_size", "file_mkdir"),
        ("file.makeFolder(\"data/x\")", "file_mkdir", "file_copy"),
        (
            "file.copy(\"data/a\", \"data/b\")",
            "file_copy",
            "file_size",
        ),
        (
            "print(file.isFolder(\"data\"))",
            "file_is_directory",
            "file_list_dir",
        ),
        (
            "print(file.list(\"data\").length())",
            "file_list_dir",
            "file_is_directory",
        ),
    ];
    for (call, wanted, unwanted) in cases {
        let dir = tempfile::tempdir().unwrap();
        let out = compile_in(dir.path(), &format!("start:\n\t{call}\n"), "");
        assert!(out.status.success(), "{call}: {}", text(&out));
        let names = imports(dir.path());
        assert!(names.contains(&wanted.to_string()), "{call}: {names:?}");
        assert!(!names.contains(&unwanted.to_string()), "{call}: {names:?}");
    }
}

#[test]
fn env_args_imports_only_the_words_function() {
    let dir = tempfile::tempdir().unwrap();
    let out = compile_in(dir.path(), "start:\n\tprint(env.args().length())\n", "");
    assert!(out.status.success(), "{}", text(&out));
    let names = imports(dir.path());
    assert!(names.contains(&"_env_args".to_string()), "{names:?}");
    assert!(
        names.iter().all(|n| !n.starts_with("_process_")),
        "{names:?}"
    );
}

#[test]
fn process_functions_import_the_run_and_exit_functions() {
    let dir = tempfile::tempdir().unwrap();
    let source = "start:\n\tProcessResult r = process.run(\"git\", [])\n\tprocess.exit(r.code)\n";
    let out = compile_in(dir.path(), source, &commands("\t\tgit: \"git\"\n"));
    assert!(out.status.success(), "{}", text(&out));
    let names = imports(dir.path());
    for wanted in ["_process_run", "_process_last_error", "_process_exit"] {
        assert!(names.contains(&wanted.to_string()), "{wanted} in {names:?}");
    }
    assert!(!names.contains(&"_env_args".to_string()), "{names:?}");
}

/// #235: `env.get` is documented for every program (core.md "Env"), so a
/// command-line program (one that calls `env.args`, so its host class is
/// `native`) reads a variable without PLUGIN026.
#[test]
fn a_command_line_program_reads_an_environment_variable() {
    let dir = tempfile::tempdir().unwrap();
    let source = "start:\n\tstring home = env.get(\"HOME\") default \"none\"\n\tprint(home)\n\tprint(env.args().length())\n";
    let out = compile_in(
        dir.path(),
        source,
        &manifest("\tfolders:\n\t\there: \".\"\n"),
    );
    assert!(out.status.success(), "{}", text(&out));
    assert!(imports(dir.path()).contains(&"_env_get".to_string()));
}

#[test]
fn a_program_without_command_line_calls_imports_none() {
    let dir = tempfile::tempdir().unwrap();
    let out = compile_in(dir.path(), PLAIN, "");
    assert!(out.status.success(), "{}", text(&out));
    assert!(imports(dir.path())
        .iter()
        .all(|n| n != "_env_args" && !n.starts_with("_process_")));
}

#[test]
fn failure_messages_carry_the_prefix() {
    // The strings the wrappers build from (core.md "File", "Process").
    let dir = tempfile::tempdir().unwrap();
    let source = "start:\n\tprint(file.list(\"data\").length())\n\tprint(file.isFolder(\"data\"))\n\tfile.makeFolder(\"data/x\")\n\tfile.copy(\"data/a\", \"data/b\")\n\tprint(file.size(\"data/a\"))\n\tProcessResult r = process.run(\"git\", [])\n";
    let out = compile_in(dir.path(), source, &commands("\t\tgit: \"git\"\n"));
    assert!(out.status.success(), "{}", text(&out));
    let wasm = std::fs::read(dir.path().join("app.wasm")).unwrap();
    let hay = String::from_utf8_lossy(&wasm);
    for prefix in [
        "cannot list the folder ",
        "cannot check the folder ",
        "cannot create the folder ",
        "cannot copy the file ",
        "cannot check the file ",
        "cannot run ",
    ] {
        assert!(hay.contains(prefix), "missing `{prefix}`");
    }
}

// ---- cln run -------------------------------------------------------------------------

/// A runner that prints the words it got and ends with status 42.
#[cfg(unix)]
fn fake_runner(home: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let folder = home.join(".cleen/clean-runner/9.9.9");
    std::fs::create_dir_all(&folder).unwrap();
    let runner = folder.join("clean-runner");
    std::fs::write(
        &runner,
        "#!/bin/sh\nshift\nfor word in \"$@\"; do echo \"word:$word\"; done\nexit 42\n",
    )
    .unwrap();
    std::fs::set_permissions(&runner, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[test]
fn run_passes_the_words_and_the_exit_status_through() {
    let dir = tempfile::tempdir().unwrap();
    fake_runner(dir.path());
    std::fs::write(dir.path().join("app.cln"), PLAIN).unwrap();
    let out = cln(dir.path(), &["run", "app.cln", "status", "--short", "a b"]);
    let shown = text(&out);
    assert_eq!(out.status.code(), Some(42), "{shown}");
    assert!(shown.contains("word:status\n"), "{shown}");
    assert!(shown.contains("word:--short\n"), "{shown}");
    assert!(shown.contains("word:a b\n"), "{shown}");
    // The runner has said what happened; `cln` adds no error line.
    assert!(!shown.contains("error:"), "{shown}");
}

#[cfg(unix)]
#[test]
fn run_of_a_module_passes_the_words() {
    let dir = tempfile::tempdir().unwrap();
    fake_runner(dir.path());
    std::fs::write(dir.path().join("app.cln"), PLAIN).unwrap();
    let compiled = cln(dir.path(), &["compile", "app.cln", "-o", "app.wasm"]);
    assert!(compiled.status.success(), "{}", text(&compiled));
    let out = cln(dir.path(), &["run", "app.wasm", "one", "two"]);
    let shown = text(&out);
    assert_eq!(out.status.code(), Some(42), "{shown}");
    assert!(
        shown.contains("word:one\n") && shown.contains("word:two\n"),
        "{shown}"
    );
}

#[cfg(unix)]
#[test]
fn run_without_words_and_a_zero_status_succeeds() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join(".cleen/clean-runner/9.9.9");
    std::fs::create_dir_all(&folder).unwrap();
    let runner = folder.join("clean-runner");
    std::fs::write(&runner, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&runner, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.path().join("app.cln"), PLAIN).unwrap();
    let out = cln(dir.path(), &["run", "app.cln"]);
    assert!(out.status.success(), "{}", text(&out));
}
