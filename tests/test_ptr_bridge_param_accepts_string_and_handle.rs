//! Byte-data parameters of plugin functions (type-system.md §9b).
//!
//! frame.storage's `storage.write(path, content)` maps to its
//! `__storage_write` helper, which passes the content to `_fs_write_bytes`;
//! `storage.read(path)` gives the file's bytes. The byte data a library
//! function takes is checked: the values that are byte data pass, and a
//! value that is not (text, a number, a boolean, an integer) is SEM001
//! instead of being read as a memory address (issue #124: an empty file was
//! written). Skipped when frame.storage is not installed.
//!
//! Updated: convergence decision TYP-02/STO-01 — byte data is the `bytes`
//! type. The opaque integer handle and text passed as byte data (the old
//! `ptr` parameter, which took both) are gone: `storage.read` returns
//! `bytes`, `storage.write` and `fs.write_bytes` take `bytes`, and text
//! becomes bytes with `text.toBytes()` (issue #154).

use clean_language_compiler::compile_with_external_plugins_and_opt_level;

fn installed(plugin: &str) -> bool {
    std::env::var_os("HOME")
        .map(|home| {
            std::path::Path::new(&home)
                .join(".cleen/plugins")
                .join(plugin)
                .join("plugin.toml")
                .exists()
        })
        .unwrap_or(false)
}

fn compile(source: &str) -> Result<Vec<u8>, Vec<String>> {
    compile_with_external_plugins_and_opt_level(source, "storage_bytes.cln", 0)
        .map_err(|errors| errors.iter().map(|e| e.to_string()).collect())
}

#[test]
fn storage_write_accepts_bytes_from_every_source() {
    if !installed("frame.storage") {
        eprintln!("Skipping: frame.storage not installed");
        return;
    }
    let source = "\
libraries: storage

start:
\tstorage.write(\"a.txt\", \"text\".toBytes())
\tbytes read = storage.read(\"a.txt\")
\tstorage.write(\"b.txt\", read)
\tinteger c = fs.write_bytes(\"c.txt\", read)
\tprint(read.toText() + c.toString())
";
    let wasm = compile(source)
        .unwrap_or_else(|errors| panic!("bytes must type-check for a bytes parameter: {errors:?}"));
    assert!(wasm.starts_with(b"\0asm"));
}

/// The values the old `ptr` parameter took — text and an integer handle —
/// and the ones it already rejected (issue #124) are not byte data.
#[test]
fn storage_write_rejects_values_that_are_not_bytes() {
    if !installed("frame.storage") {
        eprintln!("Skipping: frame.storage not installed");
        return;
    }
    for (value, setup) in [
        ("\"text\"", ""),
        ("handle", "\tinteger handle = 0\n"),
        ("5", ""),
        ("true", ""),
        ("1.5", ""),
    ] {
        let source =
            format!("libraries: storage\n\nstart:\n{setup}\tstorage.write(\"a.txt\", {value})\n");
        let errors = match compile(&source) {
            Ok(_) => panic!("storage.write(\"a.txt\", {value}) must not compile: it is not bytes"),
            Err(errors) => errors,
        };
        assert!(
            errors.iter().any(|e| e.contains("cannot be used as bytes")),
            "storage.write(\"a.txt\", {value}) must be SEM001, got {errors:?}"
        );
    }
}
