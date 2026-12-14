//! The compile API stays at the crate root.
//!
//! The library's compile functions, build targets and per-thread build
//! options live in `compilation/`, `target.rs` and `build_options.rs`, and
//! are re-exported from the crate root. The CLI, the extra binaries, the
//! integration tests and other components call them as
//! `clean_language_compiler::<name>`; this file fails to build if one of
//! those names stops being reachable there, and checks that the
//! re-exported items still behave as their callers expect.

#[allow(unused_imports)]
use clean_language_compiler::{
    any_probe_flag_active, compile, compile_for_plugin, compile_multi_file_client_mode,
    compile_multi_file_release, compile_multi_file_with_memory_tier,
    compile_with_external_plugins_and_opt_level, compile_with_file, compile_with_plugins,
    compile_with_plugins_and_opt_level, compile_with_target, diagnose_source,
    discover_callback_contracts, discover_plugin_dirs, discover_plugin_manifests,
    emit_bridge_probes_override, emit_heap_probes_override, extract_plugins, lint_source,
    parse_to_ast, plugin_abi_version_override, plugin_override_dir, render_warning,
    resolve_plugin_abi_version_for_path, set_emit_bridge_probes_override,
    set_emit_heap_probes_override, set_heap_probe_callsites, set_plugin_abi_version_override,
    set_plugin_overrides, set_strict_hosts_override, set_target_host_class_override,
    strict_hosts_override, take_heap_probe_callsites, target_host_class_override,
    target_to_host_class, tests_included, type_check_project, type_check_with_external_plugins,
    with_tests, CompilationTarget, MemoryTier, SourceDiagnostics, TypeCheckResult, VERSION,
};

#[test]
fn compile_from_the_crate_root_builds_a_module() {
    let source = "start:\n\tinteger x = 42\n\tprint(x)\n";
    let wasm = compile(source).expect("a minimal program compiles");
    assert_eq!(&wasm[..4], b"\0asm", "the output is a WASM module");
}

#[test]
fn parse_to_ast_from_the_crate_root_reads_the_start_block() {
    let program =
        parse_to_ast("start:\n\tprint(\"hi\")\n", "main.cln").expect("a minimal program parses");
    assert!(program.start_function.is_some());
}

#[test]
fn build_targets_and_memory_tiers_keep_their_names() {
    assert_eq!(
        CompilationTarget::from_str("plugin"),
        Some(CompilationTarget::Plugin)
    );
    assert_eq!(MemoryTier::from_str("canvas"), Some(MemoryTier::Canvas));
    assert_eq!(MemoryTier::default_for_target("native"), MemoryTier::Heavy);
    assert_eq!(target_to_host_class("browser"), Some("browser"));
    assert_eq!(target_to_host_class("auto"), None);
}

#[test]
fn build_options_are_per_thread_and_restorable() {
    assert_eq!(target_host_class_override(), None);
    set_target_host_class_override(Some("browser".to_string()));
    assert_eq!(target_host_class_override().as_deref(), Some("browser"));
    set_target_host_class_override(None);
    assert_eq!(target_host_class_override(), None);

    assert!(!tests_included());
    assert!(
        with_tests(tests_included),
        "inside with_tests the tests are built"
    );
    assert!(!tests_included(), "with_tests restores the outer setting");
}

#[test]
fn version_is_the_crate_version() {
    assert_eq!(VERSION, env!("CARGO_PKG_VERSION"));
}
