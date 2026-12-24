//! Plugin error codes that must reach the user (docs/platform/error-codes.md,
//! docs/language/semantics.md §10). One test per code:
//!
//! - PLUGIN004 `ArtifactBuildCycle` — contracts/artifacts.md §6
//! - PLUGIN009 `PluginTrapDuringTypedEmission` — contracts/typed-emission.md
//! - PLUGIN010 `LegacyV1PluginRejected` — contracts/lifecycle.md §6
//! - PLUGIN013 `InvalidBatchSpec` — contracts/typed-emission.md §3.12
//! - PLUGIN024 `ReservedBlockName` — semantics.md §10.2
//! - PLUGIN027 `ArtifactEmissionFailed` — contracts/artifacts.md §2/§6
//!
//! Every code except PLUGIN004 is driven through the real `cln` binary with a
//! throwaway `$HOME/.cleen/plugins`. PLUGIN004 can only arise inside a nested
//! build, which the CLI never starts with artifact orchestration, so it is
//! driven through the public `plugin_artifacts::orchestrate` API.

mod plugin_fixture;

use clean_language_compiler::plugin_artifacts::{orchestrate, ArtifactError, EmitContext};
use clean_language_compiler::plugins::plugin_abi::{PluginManifest, EMISSION_OPS_HASH};
use plugin_fixture::{install_plugin, install_plugin_raw, lp_data, text, Project};
use std::path::Path;

/// `plugin.toml` for a typed-emission (expansion_version 3.0.0) plugin
/// handling `block`.
fn typed_manifest(name: &str, block: &str) -> String {
    format!(
        "[plugin]\nname = \"{name}\"\nversion = \"1.0.0\"\ndescription = \"test\"\nauthor = \"test\"\n\n\
         [compatibility]\nexpansion_version = \"3.0.0\"\nemission_ops_hash = \"{hash}\"\n\n\
         [handles]\nblocks = [\"{block}\"]\n\n[exports]\nexpand = \"expand_block_typed\"\n\n\
         [lifecycle]\nmodule_helpers_are_roots = true\n\n\
         [build]\nbuilt_with_compiler = \"{ver}\"\n",
        hash = EMISSION_OPS_HASH,
        ver = env!("CARGO_PKG_VERSION"),
    )
}

/// Compile `libraries: <lib>` + a `<block>:` block and return the failing
/// output. Panics if the compile succeeds.
fn compile_block_expect_failure(p: &Project, lib: &str, block: &str) -> String {
    p.write(
        "app.cln",
        &format!("libraries: {lib}\n\nstart:\n\t{block}:\n\t\thello\n"),
    );
    let out = p.compile("app.cln");
    let all = text(&out);
    assert!(!out.status.success(), "compile must fail:\n{}", all);
    assert!(
        !p.work.path().join("out.wasm").exists(),
        "no output is written:\n{}",
        all
    );
    all
}

#[test]
fn plugin004_client_build_inside_nested_build_is_a_cycle() {
    let manifest: PluginManifest = toml::from_str(
        "[plugin]\nname = \"acme.cycle\"\nversion = \"1.0.0\"\n[handles]\nblocks = []\n\
         [[artifacts]]\nname = \"frontend.wasm\"\npurpose = \"client_hydration\"\n\
         emit = { from_module = \"client_only_build\" }\n\
         output_relative = \"{output_dir}/frontend.wasm\"\nrequired_when = \"always\"\n",
    )
    .expect("manifest parses");
    let mut manifests = indexmap::IndexMap::new();
    manifests.insert("acme.cycle".to_string(), manifest);

    let work = tempfile::TempDir::new().unwrap();
    let entry = work.path().join("app.cln");
    std::fs::write(&entry, "start:\n\tprint(\"x\")\n").unwrap();

    // Outside a nested build the same artifact is produced: the cycle check is
    // what refuses it, not a broken entry file.
    let outer = EmitContext {
        entry_path: &entry,
        opt_level: 0,
        in_nested_build: false,
        build_state: Default::default(),
        plugin_dirs: Default::default(),
    };
    let (emitted, _) = orchestrate(&manifests, &outer).expect("top-level build emits");
    assert_eq!(emitted.len(), 1);
    assert_eq!(emitted[0].name, "frontend.wasm");
    assert!(emitted[0].bytes.starts_with(b"\0asm"), "a WASM module");

    let nested = EmitContext {
        entry_path: &entry,
        opt_level: 0,
        in_nested_build: true,
        build_state: Default::default(),
        plugin_dirs: Default::default(),
    };
    let err = orchestrate(&manifests, &nested)
        .err()
        .expect("a nested client build is refused");
    assert!(
        matches!(&err, ArtifactError::BuildCycle { artifact } if artifact == "frontend.wasm"),
        "{:?}",
        err
    );
    let msg = err.to_string();
    assert!(msg.contains("PLUGIN004"), "{}", msg);
    assert!(msg.contains("frontend.wasm"), "{}", msg);
}

#[test]
fn plugin009_trap_in_expand_block_typed_is_reported() {
    let p = Project::new();
    install_plugin_raw(
        p.home.path(),
        "acme.trap",
        &typed_manifest("acme.trap", "boom"),
        Some(
            r#"(module
  (memory (export "memory") 1)
  (global (export "__heap_ptr") (mut i32) (i32.const 4096))
  (func (export "expand_block_typed") (param i32 i32 i32 i32) (result i32)
    unreachable))"#,
        ),
    );
    let all = compile_block_expect_failure(&p, "acme.trap", "boom");
    assert!(all.contains("PLUGIN009"), "expected PLUGIN009:\n{}", all);
    assert!(all.contains("acme.trap"), "names the plugin:\n{}", all);
    assert!(
        !all.contains("typed typed"),
        "no doubled word in the message:\n{}",
        all
    );
}

#[test]
fn plugin010_wasm_plugin_without_lifecycle_is_rejected() {
    let p = Project::new();
    install_plugin_raw(
        p.home.path(),
        "acme.legacy",
        &format!(
            "[plugin]\nname = \"acme.legacy\"\nversion = \"1.0.0\"\ndescription = \"test\"\n\
             author = \"test\"\n\n[handles]\nblocks = [\"greet\"]\n\n\
             [exports]\nexpand = \"expand_block\"\n\n[build]\nbuilt_with_compiler = \"{}\"\n",
            env!("CARGO_PKG_VERSION")
        ),
        Some(&plugin_fixture::plugin_wat("print(\"hi\")")),
    );
    let all = compile_block_expect_failure(&p, "acme.legacy", "greet");
    assert!(all.contains("PLUGIN010"), "expected PLUGIN010:\n{}", all);
    assert!(all.contains("acme.legacy"), "names the plugin:\n{}", all);
    assert!(
        all.contains("[lifecycle]"),
        "names the missing section:\n{}",
        all
    );

    // The same plugin with a `[lifecycle]` section loads and expands.
    let ok = Project::new();
    install_plugin(
        ok.home.path(),
        "acme.legacy",
        &["greet"],
        "print(\"hi\")",
        "",
    );
    ok.write(
        "app.cln",
        "libraries: acme.legacy\n\nstart:\n\tgreet:\n\t\thello\n",
    );
    let out = ok.compile("app.cln");
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(ok.run(), "hi\n");
}

#[test]
fn plugin013_malformed_batch_spec_fails_the_expansion() {
    let p = Project::new();
    install_plugin_raw(
        p.home.path(),
        "acme.batch",
        &typed_manifest("acme.batch", "helpers"),
        Some(&format!(
            r#"(module
  (import "env" "_emit_helpers_batch" (func $batch (param i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (global (export "__heap_ptr") (mut i32) (i32.const 4096))
  (data (i32.const 80) "{spec}")
  (func (export "expand_block_typed") (param $ctx i32) (param i32 i32 i32) (result i32)
    local.get $ctx
    i32.const 80
    i32.const 0
    call $batch
    drop
    i32.const 0))"#,
            spec = lp_data(r#"{"functions": [ { "name": "broken" ]}"#)
        )),
    );
    let all = compile_block_expect_failure(&p, "acme.batch", "helpers");
    assert!(all.contains("PLUGIN013"), "expected PLUGIN013:\n{}", all);
    assert!(all.contains("InvalidBatchSpec"), "{}", all);
    assert!(all.contains("acme.batch"), "names the plugin:\n{}", all);
}

#[test]
fn plugin024_plugin_registering_a_reserved_block_name_is_rejected() {
    for reserved in ["state", "integer", "if"] {
        let p = Project::new();
        install_plugin(
            p.home.path(),
            "acme.reserved",
            &[reserved],
            "print(\"x\")",
            "",
        );
        p.write(
            "app.cln",
            "libraries: acme.reserved\n\nstart:\n\tprint(\"x\")\n",
        );
        let out = p.compile("app.cln");
        let all = text(&out);
        assert!(!out.status.success(), "{}: {}", reserved, all);
        assert!(
            all.contains("PLUGIN024"),
            "{}: expected PLUGIN024:\n{}",
            reserved,
            all
        );
        assert!(
            all.contains("acme.reserved") && all.contains(&format!("'{}:'", reserved)),
            "{}: names the plugin and block:\n{}",
            reserved,
            all
        );
    }
}

#[test]
fn plugin027_static_path_artifact_with_missing_file_fails_the_build() {
    let p = Project::new();
    let toml = |static_path: &str| {
        format!(
            "[plugin]\nname = \"acme.assets\"\nversion = \"1.0.0\"\ndescription = \"test\"\n\
             author = \"test\"\n\n[handles]\nblocks = [\"greet\"]\n\n\
             [exports]\nexpand = \"expand_block\"\n\n\
             [lifecycle]\nmodule_helpers_are_roots = true\n\n\
             [build]\nbuilt_with_compiler = \"{ver}\"\n\n\
             [[artifacts]]\nname = \"theme.css\"\npurpose = \"static_asset\"\n\
             static_path = \"{static_path}\"\noutput_relative = \"{{output_dir}}/theme.css\"\n\
             required_when = \"always\"\npublic = true\n",
            ver = env!("CARGO_PKG_VERSION"),
        )
    };
    let dir = install_plugin_raw(
        p.home.path(),
        "acme.assets",
        &toml("missing.css"),
        Some(&plugin_fixture::plugin_wat("print(\"hi\")")),
    );
    p.write(
        "app.cln",
        "libraries: acme.assets\n\nstart:\n\tgreet:\n\t\thello\n",
    );
    let out = p.compile("app.cln");
    let all = text(&out);
    assert!(!out.status.success(), "{}", all);
    assert!(all.contains("PLUGIN027"), "expected PLUGIN027:\n{}", all);
    assert!(
        all.contains("theme.css") && all.contains("missing.css"),
        "names the artifact and the missing file:\n{}",
        all
    );
    assert!(
        !p.work.path().join("theme.css").exists(),
        "no empty artifact is written"
    );

    // With the file shipped in the plugin directory the artifact is copied.
    std::fs::write(dir.join("present.css"), "body{}").unwrap();
    std::fs::write(dir.join("plugin.toml"), toml("present.css")).unwrap();
    let out = p.compile("app.cln");
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        std::fs::read_to_string(Path::new(p.work.path()).join("theme.css")).unwrap(),
        "body{}"
    );
}

/// Decision 8.4 (#218): a [bridge] function no host provides is refused when
/// the plugin loads, and no environment variable turns the check off.
#[test]
fn unlisted_bridge_function_is_refused_even_with_the_old_switch() {
    let p = Project::new();
    install_plugin(
        p.home.path(),
        "acme.ping",
        &["ping"],
        "print(\"hi\")",
        r#"  { name = "_acme_ping", params = [], returns = "void" },"#,
    );
    p.write(
        "app.cln",
        "libraries: acme.ping\n\nstart:\n\tping:\n\t\thello\n",
    );
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_cln"))
        .args(["compile", "app.cln", "-o", "out.wasm"])
        .current_dir(p.work.path())
        .env("HOME", p.home.path())
        .env("CLEAN_PLUGIN_REGISTRY_VALIDATION", "off")
        .output()
        .expect("cln runs");
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("acme.ping/_acme_ping: no host provides this function"),
        "{}",
        text(&out)
    );
}

fn manifest_toml(name: &str, expand: &str) -> String {
    format!(
        "[plugin]\nname = \"{name}\"\nversion = \"1.0.0\"\n\n\
         [handles]\nblocks = [\"greet\"]\n\n[exports]\nexpand = \"{expand}\"\n\n\
         [lifecycle]\nmodule_helpers_are_roots = true\n\n\
         [build]\nbuilt_with_compiler = \"{ver}\"\n",
        ver = env!("CARGO_PKG_VERSION"),
    )
}

/// #218 L-9: `[plugin] name` must be a plugin identifier
/// (plugin-contract.md §6.1); `Acme_Greet` is a broken manifest, PLUGIN025.
#[test]
fn plugin_name_outside_the_identifier_rule_is_refused() {
    let p = Project::new();
    install_plugin_raw(
        p.home.path(),
        "acme.greet",
        &manifest_toml("Acme_Greet", "expand_block"),
        Some(&plugin_fixture::plugin_wat("print(\"hi\")")),
    );
    p.write(
        "app.cln",
        "libraries: acme.greet\n\nstart:\n\tgreet:\n\t\thello\n",
    );
    let out = p.compile("app.cln");
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("error[PLUGIN025]")
            && text(&out).contains("`[plugin] name = \"Acme_Greet\"` is not a plugin name"),
        "{}",
        text(&out)
    );
}

/// #218 L-9: an `[exports] expand` that plugin.wasm does not export is
/// refused when the plugin loads (plugin-contract.md §1.2 rule 4).
#[test]
fn expand_export_missing_from_the_wasm_is_refused_at_load() {
    let p = Project::new();
    install_plugin_raw(
        p.home.path(),
        "acme.greet",
        &manifest_toml("acme.greet", "expand_nothing"),
        Some(&plugin_fixture::plugin_wat("print(\"hi\")")),
    );
    // No block in the program: the check runs when the plugin loads.
    p.write(
        "app.cln",
        "libraries: acme.greet\n\nstart:\n\tprint(\"x\")\n",
    );
    let out = p.compile("app.cln");
    assert!(!out.status.success(), "{}", text(&out));
    assert!(
        text(&out).contains("error[PLUGIN025]")
            && text(&out).contains("block `greet:` is expanded by `expand_nothing`"),
        "{}",
        text(&out)
    );
}

/// A plugin that follows both rules still loads and expands its block.
#[test]
fn plugin_with_a_valid_name_and_export_loads() {
    let p = Project::new();
    install_plugin_raw(
        p.home.path(),
        "acme.greet",
        &manifest_toml("acme.greet", "expand_block"),
        Some(&plugin_fixture::plugin_wat("print(\"hi\")")),
    );
    p.write(
        "app.cln",
        "libraries: acme.greet\n\nstart:\n\tgreet:\n\t\thello\n",
    );
    let out = p.compile("app.cln");
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(p.run().trim(), "hi");
}
