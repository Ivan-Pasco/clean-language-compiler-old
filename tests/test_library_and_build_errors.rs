//! Must-fail checks for library (plugin) and build codes that only show
//! through the real `cln` binary (docs/language/semantics.md):
//! Semantic: LIB001 (PLUGIN001), LIB004 (PLUGIN025), BLD010, COM009

mod plugin_fixture;

use plugin_fixture::{install_plugin, text, Project};
use std::process::Command;

#[test]
fn lib001_library_not_installed_is_plugin001() {
    // The spec's failing example: a `libraries:` name with no installed plugin.
    let p = Project::new();
    p.write(
        "nosuch.cln",
        "libraries: nosuch\n\nstart:\n\tprint(\"x\")\n",
    );
    let out = p.compile("nosuch.cln");
    let all = text(&out);
    assert!(!out.status.success(), "{}", all);
    assert!(all.contains("PLUGIN001"), "expected PLUGIN001:\n{}", all);
    assert!(
        all.contains("frame.nosuch") && all.contains("not found"),
        "expected the spec message naming the plugin:\n{}",
        all
    );
    assert!(
        !p.work.path().join("out.wasm").exists(),
        "no output is written"
    );
}

#[test]
fn lib004_malformed_override_manifest_is_plugin025() {
    let p = Project::new();
    let bad = p.work.path().join("badplugin");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::write(bad.join("plugin.wasm"), wat::parse_str("(module)").unwrap()).unwrap();
    std::fs::write(bad.join("plugin.toml"), "[plugin\nname = \"acme.bad\"\n").unwrap();
    p.write("ok.cln", "start:\n\tprint(\"x\")\n");
    let out = Command::new(env!("CARGO_BIN_EXE_cln"))
        .args([
            "compile",
            "ok.cln",
            "-o",
            "out.wasm",
            "--plugin-override",
            &format!("acme.bad={}", bad.display()),
        ])
        .current_dir(p.work.path())
        .env("HOME", p.home.path())
        .output()
        .expect("cln runs");
    let all = text(&out);
    assert!(!out.status.success(), "{}", all);
    assert!(all.contains("PLUGIN025"), "expected PLUGIN025:\n{}", all);
    assert!(
        all.contains("malformed plugin.toml"),
        "expected the spec message:\n{}",
        all
    );
    assert!(
        !p.work.path().join("out.wasm").exists(),
        "no output is written"
    );
}

#[test]
fn bld010_old_app_web_layout_is_rejected() {
    // A plugin that owns `app/ui/web` (as frame.ui does) and a project that
    // still keeps its pages under `app/web/pages/`.
    let p = Project::new();
    install_plugin(p.home.path(), "acme.layout", &["layoutblock"], "", "");
    let toml = p.home.path().join(".cleen/plugins/acme.layout/plugin.toml");
    let mut manifest = std::fs::read_to_string(&toml).unwrap();
    manifest.push_str("\n[paths]\nowns = [\"app/ui/web\"]\n");
    std::fs::write(&toml, manifest).unwrap();

    std::fs::create_dir_all(p.work.path().join("app/web/pages")).unwrap();
    p.write("app/main.cln", "start:\n\tprint(\"x\")\n");
    p.write(
        "main.cln",
        "package: MyApp\n\tentry: app/main.cln\n\tplugins: [acme.layout]\n",
    );
    let out = p.compile("main.cln");
    let all = text(&out);
    assert!(!out.status.success(), "{}", all);
    assert!(all.contains("BLD010"), "expected BLD010:\n{}", all);
    assert!(
        all.contains("Folder layout out of date"),
        "expected the spec message:\n{}",
        all
    );
}

#[test]
fn bld010_is_not_raised_for_the_current_layout() {
    let p = Project::new();
    install_plugin(p.home.path(), "acme.layout", &["layoutblock"], "", "");
    let toml = p.home.path().join(".cleen/plugins/acme.layout/plugin.toml");
    let mut manifest = std::fs::read_to_string(&toml).unwrap();
    manifest.push_str("\n[paths]\nowns = [\"app/ui/web\"]\n");
    std::fs::write(&toml, manifest).unwrap();

    std::fs::create_dir_all(p.work.path().join("app/ui/web/pages")).unwrap();
    p.write("app/main.cln", "start:\n\tprint(\"x\")\n");
    p.write(
        "main.cln",
        "package: MyApp\n\tentry: app/main.cln\n\tplugins: [acme.layout]\n",
    );
    let out = p.compile("main.cln");
    let all = text(&out);
    assert!(!all.contains("BLD010"), "{}", all);
}

#[test]
fn com009_marks_a_failed_internal_check() {
    // COM009 cannot be reached from correct source: it is the code of the
    // compiler's checks on itself. The helper that every such check uses
    // must carry it.
    use clean_language_compiler::error::CompilerError;
    let err = CompilerError::validation_error(
        "internal invariant failed",
        clean_language_compiler::ast::SourceLocation::default(),
    );
    let shown = format!("{}", err);
    assert!(
        shown.contains("COM009") || format!("{:?}", err).contains("COM009"),
        "{}",
        shown
    );
}
