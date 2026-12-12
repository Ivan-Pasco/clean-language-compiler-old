//! `cln migrate` rules (foundation/convergence/PHASE4_PLAN.md, "The rewrite
//! tool"). Every case in `tests/migrate/<rule>/` is a program written with
//! the old form (`<case>.cln.old`, a name the `.cln` sweeps skip) and, when
//! the rule can rewrite it, the expected result (`<case>.cln`).
//!
//! For each case:
//! - `cln migrate --write` turns the old program into exactly the expected
//!   file (or exits 2 and prints the `// Expected todo:` text when no safe
//!   rewrite exists, leaving the file as it was);
//! - the rewritten program compiles and prints the `// Expected output:`
//!   lines of the old program (what the old form printed);
//! - `cln migrate --check` finds nothing left in the expected file.

use std::path::{Path, PathBuf};
use std::process::Command;

fn cases() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/migrate");
    let mut out = Vec::new();
    for rule in std::fs::read_dir(&root).expect("tests/migrate exists") {
        let rule = rule.unwrap().path();
        if !rule.is_dir() {
            continue;
        }
        for case in std::fs::read_dir(&rule).unwrap() {
            let case = case.unwrap().path();
            if case.to_string_lossy().ends_with(".cln.old") {
                out.push(case);
            }
        }
    }
    out.sort();
    assert!(!out.is_empty(), "no migrate cases found");
    out
}

/// The text of a `// Name:` header block (one line, or the `//   ` lines
/// that follow it).
fn header(source: &str, name: &str) -> Option<Vec<String>> {
    let mut lines = source.lines();
    while let Some(line) = lines.next() {
        if let Some(rest) = line.strip_prefix(&format!("// {name}:")) {
            if !rest.trim().is_empty() {
                return Some(vec![rest.trim().to_string()]);
            }
            let mut block = Vec::new();
            for next in lines.by_ref() {
                match next.strip_prefix("//") {
                    Some(text) if text.starts_with("   ") => block.push(text[3..].to_string()),
                    Some(text) if text.trim().is_empty() && next.len() == 2 => {
                        block.push(String::new())
                    }
                    _ => break,
                }
            }
            return Some(block);
        }
    }
    None
}

fn run_program(cln_file: &Path) -> String {
    let wasm = cln_file.with_extension("wasm");
    let compile = Command::new(env!("CARGO_BIN_EXE_cln"))
        .arg("compile")
        .arg(cln_file)
        .arg("-o")
        .arg(&wasm)
        .current_dir(cln_file.parent().unwrap())
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{} does not compile:\n{}{}",
        cln_file.display(),
        String::from_utf8_lossy(&compile.stdout),
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new(env!("CARGO_BIN_EXE_wasmtime_runner"))
        .arg(&wasm)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout).to_string();
    let start = stdout.find("--- Output ---\n").map(|i| i + 15).unwrap_or(0);
    let end = stdout.find("--- End Output ---").unwrap_or(stdout.len());
    stdout[start..end].to_string()
}

fn copy_dir(from: &Path, to: &Path) {
    for entry in std::fs::read_dir(from).unwrap() {
        let path = entry.unwrap().path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() {
            std::fs::create_dir_all(&target).unwrap();
            copy_dir(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap();
        }
    }
}

fn migrate(args: &[&str], file: &Path) -> (i32, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_cln"))
        .arg("migrate")
        .args(args)
        .arg(file.file_name().unwrap())
        .current_dir(file.parent().unwrap())
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

#[test]
fn every_migrate_case_rewrites_to_its_expected_program() {
    let mut failures = Vec::new();
    for case in cases() {
        let old = std::fs::read_to_string(&case).unwrap();
        let name = case
            .file_name()
            .unwrap()
            .to_string_lossy()
            .replace(".cln.old", ".cln");
        let dir = tempfile::tempdir().unwrap();
        // A case may bring the other files of its program (modules it
        // imports) in `<case>.files/`.
        let companions = case.with_file_name(name.replace(".cln", ".files"));
        if companions.is_dir() {
            copy_dir(&companions, dir.path());
        }
        let work = dir.path().join(&name);
        std::fs::write(&work, &old).unwrap();
        let (code, report) = migrate(&["--write"], &work);
        let migrated = std::fs::read_to_string(&work).unwrap();

        if let Some(todo) = header(&old, "Expected todo") {
            let wanted = &todo[0];
            if code != 2 || !report.contains("TODO") || !report.contains(wanted.as_str()) {
                failures.push(format!(
                    "{}: expected exit 2 and a TODO with `{wanted}`, got exit {code}:\n{report}",
                    case.display()
                ));
            }
            if migrated != old {
                failures.push(format!(
                    "{}: a to-do case must stay as it was",
                    case.display()
                ));
            }
            continue;
        }

        let expected_file = case.with_file_name(&name);
        let expected = std::fs::read_to_string(&expected_file)
            .unwrap_or_else(|_| panic!("missing {}", expected_file.display()));
        if code != 0 {
            failures.push(format!("{}: exit {code}:\n{report}", case.display()));
        }
        if migrated != expected {
            failures.push(format!(
                "{}: rewrite differs\n--- got ---\n{migrated}\n--- expected ---\n{expected}",
                case.display()
            ));
            continue;
        }
        let wanted: Vec<String> = header(&old, "Expected output").unwrap_or_default();
        let output = run_program(&work);
        let got: Vec<&str> = output.lines().collect();
        if got != wanted.iter().map(String::as_str).collect::<Vec<_>>() {
            failures.push(format!(
                "{}: output differs\n--- got ---\n{output}\n--- expected ---\n{}",
                case.display(),
                wanted.join("\n")
            ));
        }
        let (check, report) = migrate(&["--check"], &work);
        if check != 0 {
            failures.push(format!(
                "{}: --check still finds something after the rewrite:\n{report}",
                case.display()
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn list_rules_names_every_rule() {
    let out = Command::new(env!("CARGO_BIN_EXE_cln"))
        .args(["migrate", "--list-rules"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    for rule in clean_language_compiler::migrate::rules::RULES {
        assert!(text.contains(rule.id), "{} missing from:\n{text}", rule.id);
    }
}

#[test]
fn unknown_rule_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.cln");
    std::fs::write(&file, "start:\n\tprint(\"a\")\n").unwrap();
    let (code, report) = migrate(&["--rule", "no-such-rule"], &file);
    assert_eq!(code, 2, "{report}");
    assert!(report.contains("unknown rule"), "{report}");
}

#[test]
fn markdown_code_blocks_are_migrated() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("doc.md");
    std::fs::write(
        &file,
        "# Title\n\nText with null in prose.\n\n```clean\ninteger? n = null\nprintl(\"x\")\n```\n\n```text\nprintl(\"not code\")\n```\n",
    )
    .unwrap();
    let (code, report) = migrate(&["--write"], &file);
    assert_eq!(code, 0, "{report}");
    let text = std::fs::read_to_string(&file).unwrap();
    assert_eq!(
        text,
        "# Title\n\nText with null in prose.\n\n```clean\ninteger? n = none\nprint(\"x\")\n```\n\n```text\nprintl(\"not code\")\n```\n"
    );
}

#[test]
fn check_lists_changes_and_exits_one_without_writing() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.cln");
    let source = "start:\n\tinteger? n = null\n\tprint(\"x\")\n";
    std::fs::write(&file, source).unwrap();
    let (code, report) = migrate(&["--check"], &file);
    assert_eq!(code, 1, "{report}");
    assert!(
        report.contains("a.cln:2: [none-word] integer? n = null → integer? n = none"),
        "{report}"
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), source);
}

#[test]
fn a_file_marked_keep_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.cln");
    let source =
        "// cln migrate: keep (checks that null is rejected)\nstart:\n\tinteger? n = null\n";
    std::fs::write(&file, source).unwrap();
    let (code, report) = migrate(&["--check"], &file);
    assert_eq!(code, 0, "{report}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), source);
}

/// The raw-SQL functions of the data library (`tests/migrate_data/`): the
/// rewrite is exactly the expected program, nothing is left for `--check`,
/// and the program compiles when frame.data is installed. It is not run:
/// the runner has no database (the same class was run on clean-server with
/// SQLite; see the case's header).
#[test]
fn raw_sql_functions_rewrite_to_blocks_that_compile() {
    let dir_in = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/migrate_data");
    let old = std::fs::read_to_string(dir_in.join("raw_sql_blocks.cln.old")).unwrap();
    let expected = std::fs::read_to_string(dir_in.join("raw_sql_blocks.cln")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("raw_sql_blocks.cln");
    std::fs::write(&work, &old).unwrap();
    let (code, report) = migrate(&["--write"], &work);
    assert_eq!(code, 0, "{report}");
    assert_eq!(std::fs::read_to_string(&work).unwrap(), expected);
    let (check, report) = migrate(&["--check"], &work);
    assert_eq!(check, 0, "{report}");
    // Compiling needs the installed data library (the CI test job has no
    // ~/.cleen/plugins; the release and framework-gate jobs build it).
    let plugin = std::env::var_os("HOME")
        .map(|h| Path::new(&h).join(".cleen/plugins/frame.data"))
        .filter(|p| p.is_dir());
    if plugin.is_none() {
        eprintln!("skipped compile: frame.data is not installed in ~/.cleen/plugins");
        return;
    }
    let compile = Command::new(env!("CARGO_BIN_EXE_cln"))
        .arg("compile")
        .arg(&work)
        .arg("-o")
        .arg(work.with_extension("wasm"))
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}{}",
        String::from_utf8_lossy(&compile.stdout),
        String::from_utf8_lossy(&compile.stderr)
    );
}

/// A reserved name used as a parameter in `html:` blocks of two functions in
/// a row (`tests/migrate_ui/`): each function's uses are renamed, including
/// the second function's placeholder. The scope of a function ended on the
/// next function's header line (the dedents after an `html:` block sit
/// there), so the first rename took the second parameter and left its
/// `{unit}` placeholder behind. Needs the installed frame.ui: without it
/// the file does not compile and migrate rewrites nothing. Not run: the
/// runner has no `_html_escape`.
#[test]
fn a_reserved_parameter_in_html_blocks_is_renamed_in_each_function() {
    let ui = std::env::var_os("HOME")
        .map(|h| Path::new(&h).join(".cleen/plugins/frame.ui"))
        .filter(|p| p.is_dir());
    if ui.is_none() {
        eprintln!("skipped: frame.ui is not installed in ~/.cleen/plugins");
        return;
    }
    let dir_in = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/migrate_ui");
    let old = std::fs::read_to_string(dir_in.join("html_params.cln.old")).unwrap();
    let expected = std::fs::read_to_string(dir_in.join("html_params.cln")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().join("html_params.cln");
    std::fs::write(&work, &old).unwrap();
    let (code, report) = migrate(&["--write"], &work);
    assert_eq!(code, 0, "{report}");
    assert_eq!(std::fs::read_to_string(&work).unwrap(), expected);
    let (check, report) = migrate(&["--check"], &work);
    assert_eq!(check, 0, "{report}");
    let compile = Command::new(env!("CARGO_BIN_EXE_cln"))
        .arg("compile")
        .arg(&work)
        .arg("-o")
        .arg(work.with_extension("wasm"))
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "{}{}",
        String::from_utf8_lossy(&compile.stdout),
        String::from_utf8_lossy(&compile.stderr)
    );
}
