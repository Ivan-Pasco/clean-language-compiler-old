//! BRIDGE-HOST-MISMATCH (`PLUGIN026`) gating.
//!
//! A build that calls a bridge function whose declared `hosts` excludes the
//! active host class fails with `PLUGIN026`. The error does not depend on
//! `--strict-hosts`: that flag is a hidden no-op kept for old scripts.
//!
//!   - target=browser, with or without `--strict-hosts` → compile fails.
//!   - target=server → compile succeeds (the bridge is declared for it).
//!
//! The fixture declares `_db_query` with `hosts = ["server"]` in
//! `tests/cln/plugins/host_class_warning/plugin.toml`; the compiler reads
//! the sibling plugin.toml, so the call from main.cln is checked against
//! the declared host class.

// Updated: convergence decision 01-core-syntax.md 1.10 — BRIDGE-HOST-MISMATCH is PLUGIN026.
use std::path::PathBuf;
use std::process::{Command, Output};

fn cln_binary() -> &'static str {
    env!("CARGO_BIN_EXE_cln")
}

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/cln/plugins/host_class_warning")
}

fn run_compile(target: &str, strict: bool) -> Output {
    let tmp = tempfile::TempDir::new().unwrap();
    let src = fixture_dir();
    // Copy the fixture into a temp dir so each test run gets a clean output
    // tree and so the compiler's plugin.toml resolver finds the sibling
    // declaration without our test polluting the source fixture.
    for name in ["main.cln", "plugin.toml"] {
        std::fs::copy(src.join(name), tmp.path().join(name))
            .unwrap_or_else(|e| panic!("copy {} failed: {}", name, e));
    }
    let mut args = vec![
        "compile".to_string(),
        "main.cln".to_string(),
        "-o".to_string(),
        "out.wasm".to_string(),
        format!("--target={}", target),
    ];
    if strict {
        args.push("--strict-hosts".to_string());
    }
    Command::new(cln_binary())
        .args(&args)
        .current_dir(tmp.path())
        .output()
        .expect("cln runs")
}

#[test]
fn server_bridge_in_browser_build_with_strict_mode_fails_with_bridge_host_mismatch() {
    let out = run_compile("browser", true);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    let combined = format!("{}\n{}", stderr, stdout);

    assert!(
        !out.status.success(),
        "strict-mode browser build calling server-only bridge must FAIL.\n\
         stdout=\n{}\nstderr=\n{}",
        stdout,
        stderr
    );
    assert!(
        combined.contains("PLUGIN026"),
        "diagnostic must carry error code PLUGIN026.\n{}",
        combined
    );
    assert!(
        combined.contains("_db_query"),
        "diagnostic must name the offending bridge: {}",
        combined
    );
    assert!(
        combined.contains("browser"),
        "diagnostic must cite the active host class (browser): {}",
        combined
    );
    assert!(
        combined.contains("server"),
        "diagnostic must cite the declared host class (server): {}",
        combined
    );
}

// Fixed: was asserting that a non-strict browser build succeeds with a
// warning only. The mismatch is always an error (cli-reference.md,
// `--strict-hosts` has no effect), so the build must fail here too.
#[test]
fn server_bridge_in_browser_build_without_strict_mode_also_fails() {
    let out = run_compile("browser", false);
    let combined = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(
        !out.status.success(),
        "browser build calling a server-only bridge must fail without --strict-hosts.\n{}",
        combined
    );
    assert!(
        combined.contains("PLUGIN026"),
        "diagnostic must carry error code PLUGIN026.\n{}",
        combined
    );
}

#[test]
fn server_bridge_in_server_build_with_strict_mode_succeeds() {
    // Validator must gate correctly — same source, target=server, no
    // mismatch, strict mode is irrelevant because there's nothing to
    // promote.
    let out = run_compile("server", true);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "server-target build of server-only bridge must NOT trip BRIDGE-HOST-MISMATCH.\n\
         stderr=\n{}",
        stderr
    );
    assert!(
        !stderr.contains("PLUGIN026"),
        "no BRIDGE-HOST-MISMATCH expected for matching host class: {}",
        stderr
    );
}
