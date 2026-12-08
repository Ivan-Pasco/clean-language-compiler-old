//! type-system.md §9b: a `ptr` bridge parameter takes a string or an opaque
//! byte handle (the integer `req.body_bytes()` returns), passed unboxed.
//! `fs.write_bytes(path, bytes)` maps to `_fs_write_bytes` (params
//! ["string", "ptr"]); frame.storage's `storage.write(path, content)` maps to
//! its `__storage_write` helper, which passes its text to that bridge.
//! Skipped when frame.storage is not installed.
//!
//! Updated: convergence decision lib-storage STO-02 — storage.write returns
//! nothing and raises on failure (it was `integer`), and its content is text;
//! the byte-handle path is `fs.write_bytes`.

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

#[test]
fn storage_write_accepts_text_and_byte_handle() {
    if !installed("frame.storage") {
        eprintln!("Skipping: frame.storage not installed");
        return;
    }
    let source = "\
libraries: storage

start:
\tstorage.write(\"a.txt\", \"text\")
\tstring read = storage.read(\"a.txt\")
\tstorage.write(\"b.txt\", read)
\tinteger handle = 0
\tinteger c = fs.write_bytes(\"c.txt\", handle)
\tinteger d = fs.write_bytes(\"d.txt\", read)
\tprint((c + d).toString())
";
    let wasm = compile_with_external_plugins_and_opt_level(source, "storage_ptr.cln", 0)
        .unwrap_or_else(|errors| {
            panic!(
                "a string and an integer handle must both type-check for a ptr parameter: {:?}",
                errors.iter().map(|e| e.to_string()).collect::<Vec<_>>()
            )
        });
    assert!(wasm.starts_with(b"\0asm"));
}
