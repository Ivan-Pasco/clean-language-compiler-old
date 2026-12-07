//! Multi-file import diagnostics.
//!
//! * Two files joined into one namespace (file-path imports)
//!   that define a function with the same name are a SEM003 redefinition;
//!   modules imported by name may each declare the same public name. The merge used to keep whichever came first
//!   (HashMap order), so one module silently called the other's function.
//! * An import cycle names the modules and points at the import that closes
//!   the cycle, instead of printing `CompilationModuleId(1) -> ...` at 1:1.

use clean_language_compiler::{compile_multi_file_with_memory_tier, MemoryTier};
use std::path::Path;

fn compile_errors(dir: &Path, entry: &str) -> Vec<String> {
    let errors = compile_multi_file_with_memory_tier(
        dir.join(entry),
        vec![dir.to_path_buf()],
        0,
        None,
        MemoryTier::Standard,
        false,
    )
    .expect_err("the project must not compile");
    errors
        .iter()
        .map(|e| {
            let loc = e
                .context()
                .and_then(|c| c.location.as_ref())
                .map(|l| format!(" @{}:{}", l.line, l.column))
                .unwrap_or_default();
            format!("{}{}", e, loc)
        })
        .collect()
}

#[test]
fn same_function_in_two_imported_modules_coexist() {
    // Fixed: this test expected SEM003. Spec decision 2026-11-27 (same public
    // name in two imported modules): modules imported by name are separate
    // namespaces, so `greetings.message()` and `farewells.message()` coexist.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("main.cln"),
        "import:\n\tgreetings\n\tfarewells\n\nstart:\n\tprint(greetings.message())\n\tprint(farewells.message())\n",
    )
    .unwrap();
    for (module, text) in [("greetings", "hello"), ("farewells", "bye")] {
        std::fs::write(
            dir.path().join(format!("{module}.cln")),
            format!("functions:\n\tpublic:\n\t\tstring message()\n\t\t\treturn \"{text}\"\n"),
        )
        .unwrap();
    }
    let (wasm, _) = compile_multi_file_with_memory_tier(
        dir.path().join("main.cln"),
        vec![dir.path().to_path_buf()],
        0,
        None,
        MemoryTier::Standard,
        false,
    )
    .expect("both modules' message() must compile side by side");
    // Each qualified call reaches its own module's string literal.
    let has = |needle: &[u8]| wasm.windows(needle.len()).any(|w| w == needle);
    assert!(has(b"hello") && has(b"bye"));
}

#[test]
fn same_function_in_two_file_path_imports_is_sem003() {
    // Updated: convergence decision 2.3 (batch 2) — quoted file-path imports
    // (which joined files into one namespace) were removed: each quoted line
    // is rejected with the path to write instead.
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("main.cln"),
        "import:\n\t\"greetings.cln\"\n\t\"farewells.cln\"\n\nstart:\n\tprint(message())\n",
    )
    .unwrap();
    for (module, text) in [("greetings", "hello"), ("farewells", "bye")] {
        std::fs::write(
            dir.path().join(format!("{module}.cln")),
            format!("functions:\n\tpublic:\n\t\tstring message()\n\t\t\treturn \"{text}\"\n"),
        )
        .unwrap();
    }
    let errors = compile_errors(dir.path(), "main.cln");
    let joined = errors.join("\n");
    assert!(
        joined.contains(
            "Import paths are written without quotes, from the project root: write `greetings`"
        ),
        "{joined}"
    );
    assert!(joined.contains("write `farewells`"), "{joined}");
}

#[test]
fn private_function_of_two_imported_modules_is_sem005() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("main.cln"),
        "import:\n\tgreetings\n\tfarewells\n\nstart:\n\tprint(message())\n",
    )
    .unwrap();
    for (module, text) in [("greetings", "hello"), ("farewells", "bye")] {
        std::fs::write(
            dir.path().join(format!("{module}.cln")),
            format!("functions:\n\tstring message()\n\t\treturn \"{text}\"\n"),
        )
        .unwrap();
    }
    let errors = compile_errors(dir.path(), "main.cln");
    let joined = errors.join("\n");
    assert!(
        joined.contains("'message' is private and cannot be accessed from outside"),
        "{joined}"
    );
    assert!(
        joined.contains("'greetings'") && joined.contains("'farewells'"),
        "{joined}"
    );
}

#[test]
fn import_cycle_names_modules_and_import_location() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("main.cln"),
        "import:\n\tparts\n\nstart:\n\tprint(\"x\")\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("parts.cln"),
        "import:\n\tpieces\n\nfunctions:\n\tinteger one()\n\t\treturn 1\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("pieces.cln"),
        "import:\n\tparts\n\nfunctions:\n\tinteger two()\n\t\treturn 2\n",
    )
    .unwrap();
    let errors = compile_errors(dir.path(), "main.cln");
    let joined = errors.join("\n");
    assert!(joined.contains("Circular dependency detected"), "{joined}");
    assert!(!joined.contains("CompilationModuleId"), "{joined}");
    assert!(
        joined.contains("parts (") && joined.contains("pieces ("),
        "{joined}"
    );
    // The import that closes the cycle is on line 2 of its file.
    assert!(joined.contains("@2:2"), "{joined}");
}

/// A package manifest with `app/lib` as a `shared:` folder and
/// `app/server/main.cln` as the entry; `files` are written under the root.
fn shared_project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("app/lib")).unwrap();
    std::fs::create_dir_all(dir.path().join("app/server")).unwrap();
    std::fs::write(
        dir.path().join("main.cln"),
        "package: Demo\n\tversion: \"1.0.0\"\n\tshared: [app/lib]\n\ttarget: server\n\t\tentry: app/server/main.cln\n",
    )
    .unwrap();
    for (path, text) in files {
        std::fs::write(dir.path().join(path), text).unwrap();
    }
    dir
}

const TRIPLE: &str = "functions:\n\tpublic:\n\t\tinteger triple(integer x)\n\t\t\treturn x * 3\n";
const BOX: &str =
    "class Box\n\tinteger v\n\tfunctions:\n\t\tpublic:\n\t\t\tinteger get()\n\t\t\t\treturn v\n";

/// MOD-19: a `shared:` folder only says which folders are compiled; a file
/// that uses a function or class of one of its files imports it.
#[test]
fn shared_folder_names_need_an_import() {
    let dir = shared_project(&[
        ("app/lib/math3.cln", TRIPLE),
        ("app/lib/Box.cln", BOX),
        (
            "app/server/main.cln",
            "start:\n\tprint(triple(5))\n\tBox b = Box(2)\n\tprint(b.get())\n",
        ),
    ]);
    let errors = compile_errors(dir.path(), "main.cln").join("\n");
    assert!(
        errors.contains("'triple' is declared in app/lib/math3, which this file does not import"),
        "{errors}"
    );
    assert!(
        errors.contains("Class 'Box' is declared in app/lib/Box, which this file does not import"),
        "{errors}"
    );
}

#[test]
fn shared_folder_names_work_when_imported() {
    let dir = shared_project(&[
        ("app/lib/math3.cln", TRIPLE),
        ("app/lib/Box.cln", BOX),
        (
            "app/server/main.cln",
            "import:\n\tapp/lib/math3\n\tapp/lib/Box\n\nstart:\n\tprint(math3.triple(5))\n\tBox b = Box(2)\n\tprint(b.get())\n",
        ),
    ]);
    compile_multi_file_with_memory_tier(
        dir.path().join("main.cln"),
        vec![dir.path().to_path_buf()],
        0,
        None,
        MemoryTier::Standard,
        false,
    )
    .expect("imported shared-folder names compile");
}

/// MOD-19 with decision 2.4 of batch 2: only the entry file has `start:`,
/// files of `shared:` folders included.
#[test]
fn start_in_a_shared_folder_file_is_import006() {
    let dir = shared_project(&[
        ("app/lib/setup.cln", "start:\n\tprint(\"setup\")\n"),
        ("app/server/main.cln", "start:\n\tprint(\"main\")\n"),
    ]);
    let errors = compile_errors(dir.path(), "main.cln").join("\n");
    assert!(
        errors.contains("IMPORT006")
            || errors.contains("Only the program's entry file has `start:`"),
        "{errors}"
    );
}
