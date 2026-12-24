//! A plugin that refuses a block with `error(message)` stops the build with
//! PLUGIN003 carrying that message (plugin-contract.md §5.3, "Refusing a
//! block"). Compiled code raises through the exported `__raised_error`
//! global and traps; the sandbox reads the message from it (issue #239).

use std::path::Path;
use std::process::Command;

use tempfile::TempDir;

fn cln() -> &'static str {
    env!("CARGO_BIN_EXE_cln")
}

const PLUGIN_SOURCE: &str = "functions:\n\
\tstring expand(string blockName, string attributes, string body)\n\
\t\tstring name = body.trim()\n\
\t\tif name == \"\" or name.contains(\"\\\"\")\n\
\t\t\terror(\"greet: write one name, without quotes, inside the block\")\n\
\t\treturn \"print(\\\"Hello, \" + name + \"!\\\")\"\n";

const MANIFEST: &str = "[plugin]\nname = \"acme.greet\"\nversion = \"1.0.0\"\n\n\
[compatibility]\nmin_compiler_version = \"0.33.0\"\n\n\
[handles]\nblocks = [\"greet\"]\n\n\
[exports]\nexpand = \"expand\"\n\n\
[lifecycle]\nmodule_helpers_are_roots = true\n";

/// Build the plugin and install it under `home/.cleen/plugins/acme.greet`.
fn install_plugin(home: &Path) {
    let build = TempDir::new().unwrap();
    std::fs::write(build.path().join("plugin.cln"), PLUGIN_SOURCE).unwrap();
    std::fs::write(build.path().join("plugin.toml"), MANIFEST).unwrap();
    let out = Command::new(cln())
        .args([
            "compile",
            "plugin.cln",
            "-o",
            "plugin.wasm",
            "--target=plugin",
        ])
        .current_dir(build.path())
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "plugin must compile: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let dir = home.join(".cleen/plugins/acme.greet");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(build.path().join("plugin.wasm"), dir.join("plugin.wasm")).unwrap();
    std::fs::write(dir.join("plugin.toml"), MANIFEST).unwrap();
}

fn compile_app(home: &Path, body: &str) -> (bool, String) {
    let app = TempDir::new().unwrap();
    let source = format!("libraries: acme.greet\n\nstart:\n\tgreet:\n\t\t{body}\n");
    std::fs::write(app.path().join("app.cln"), source).unwrap();
    let out = Command::new(cln())
        .args(["compile", "app.cln", "-o", "app.wasm"])
        .current_dir(app.path())
        .env("HOME", home)
        .output()
        .unwrap();
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), text)
}

#[test]
fn plugin_error_message_is_the_plugin003_text() {
    let home = TempDir::new().unwrap();
    install_plugin(home.path());
    let (ok, out) = compile_app(home.path(), "say \"hi\"");
    assert!(!ok, "a refused block stops the build: {out}");
    let diagnostic = out
        .lines()
        .find(|l| l.contains("PLUGIN003"))
        .unwrap_or_else(|| panic!("PLUGIN003 expected: {out}"));
    assert!(
        diagnostic.contains("greet: write one name, without quotes, inside the block"),
        "{diagnostic}"
    );
    assert!(!out.contains("unreachable"), "no raw wasm trap: {out}");
}

#[test]
fn plugin_that_accepts_the_block_still_expands() {
    let home = TempDir::new().unwrap();
    install_plugin(home.path());
    let (ok, out) = compile_app(home.path(), "World");
    assert!(ok, "{out}");
}
