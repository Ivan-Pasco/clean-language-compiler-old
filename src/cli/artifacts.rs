//! Plugin artifacts and the build manifest written next to a build.

use std::fs;
use std::path::{Path, PathBuf};

/// Plugin Contracts v2 — orchestrate `[[artifacts]]` emission for the build.
///
/// Discovers loaded plugins and runs the declarative artifact orchestrator
/// (predicate-driven, per `contracts/artifacts.md` §7) for plugins that
/// declare `[[artifacts]]`.
///
/// Called from BOTH `handle_build` and `handle_compile`. Prior to this
/// extraction the orchestrator ran only in `handle_build`, so `cln compile`
/// silently dropped declared artifacts (e.g. frame.ui's `frontend.wasm`)
/// even when the manifest's `required_when` predicate matched. See
/// `compiler-build-state-bridge-runtime-trap.md` — second lead.
#[allow(clippy::type_complexity)]
pub(crate) fn orchestrate_artifacts(
    input: &str,
    output_file: &str,
    opt_level: u8,
    quiet: bool,
    build_state: &std::collections::BTreeMap<String, String>,
) -> Result<
    Vec<(
        String,
        String,
        &'static str,
        bool,
        &'static str,
        Vec<u8>,
        Option<String>,
    )>,
    Box<dyn std::error::Error>,
> {
    let mut extra_artifacts: Vec<(
        String,
        String,
        &'static str,
        bool,
        &'static str,
        Vec<u8>,
        Option<String>,
    )> = Vec::new();

    let loaded_manifests = clean_language_compiler::discover_plugin_manifests(input);
    let any_plugin_declares_artifacts = loaded_manifests.values().any(|m| !m.artifacts.is_empty());

    if any_plugin_declares_artifacts {
        let main_wasm_path = PathBuf::from(output_file);
        let output_dir = main_wasm_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));

        // build_state is the snapshot returned by the compile pass — it
        // contains every `_build_state_set` write made by plugins during
        // `expand_block`. Cloning is cheap (small BTreeMap) and lets us hand
        // ownership to EmitContext while keeping the caller's reference live
        // for the manifest writer downstream.
        let ctx = clean_language_compiler::plugin_artifacts::EmitContext {
            entry_path: Path::new(input),
            output_dir: &output_dir,
            opt_level,
            in_nested_build: false,
            build_state: build_state.clone(),
            plugin_dirs: clean_language_compiler::discover_plugin_dirs(input),
        };

        match clean_language_compiler::plugin_artifacts::orchestrate(&loaded_manifests, &ctx) {
            Ok((emitted, warnings)) => {
                for w in warnings {
                    if !quiet {
                        eprintln!("warning: {}", w);
                    }
                }
                for art in emitted {
                    let resolved =
                        clean_language_compiler::plugin_artifacts::resolve_output_relative(
                            &format!("{{output_dir}}/{}", art.path_relative),
                            &output_dir,
                        );
                    if let Some(parent) = resolved.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(&resolved, &art.bytes)?;
                    if !quiet {
                        println!(
                            "Artifact `{}` produced by `{}` → {} ({} bytes)",
                            art.name,
                            art.source_plugin,
                            resolved.display(),
                            art.bytes.len()
                        );
                    }
                    extra_artifacts.push((
                        art.name,
                        art.path_relative,
                        Box::leak(art.purpose.into_boxed_str()),
                        art.public,
                        Box::leak(art.content_type.into_boxed_str()),
                        art.bytes,
                        Some(art.source_plugin),
                    ));
                }
            }
            Err(e) => {
                eprintln!("error: artifact orchestration failed: {}", e);
                return Err(Box::new(std::io::Error::other(format!(
                    "artifact orchestration failed: {}",
                    e
                ))));
            }
        }
    }

    Ok(extra_artifacts)
}

/// Build a manifest describing every artifact this build produced and write
/// it as a sibling of `main_wasm_path`. Plugin Contracts v2 —
/// `foundation/spec/framework/contracts/artifacts.md` §5. Emits unconditionally
/// so hosts can consume the manifest before any plugin opts into v2.
///
/// `extra_artifacts` carries additional artifacts emitted alongside the main
/// WASM (e.g. `frontend.wasm`) as `(name, path_relative, purpose, public,
/// content_type, bytes, source_plugin)` tuples.
///
/// `entry_path` is the .cln file the build was invoked on; it's used to
/// re-discover plugins and extract their callback contracts for the
/// `callbacks` field per contracts/bridge-host-classes.md §4.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(crate) fn write_build_manifest(
    main_wasm_path: &Path,
    main_wasm_bytes: &[u8],
    extra_artifacts: Vec<(
        String,
        String,
        &'static str,
        bool,
        &'static str,
        Vec<u8>,
        Option<String>,
    )>,
    entry_path: Option<&Path>,
    quiet: bool,
    build_state: &std::collections::BTreeMap<String, String>,
) {
    let mut manifest =
        clean_language_compiler::build_manifest::BuildManifest::new(env!("CARGO_PKG_VERSION"));
    let main_name = main_wasm_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("app.wasm")
        .to_string();
    manifest.add_artifact(
        main_name.clone(),
        main_name,
        "main_module",
        false,
        "application/wasm",
        main_wasm_bytes,
        None,
    );
    for (name, path_relative, purpose, public, content_type, bytes, source_plugin) in
        extra_artifacts
    {
        manifest.add_artifact(
            name,
            path_relative,
            purpose,
            public,
            content_type,
            &bytes,
            source_plugin,
        );
    }
    // Resolve callback contracts so hosts can read the dispatch mapping
    // (e.g. `_ui_render_page` → component_tag_render → frame.ui)
    // without re-parsing every plugin.toml. Empty when no plugin declares
    // callbacks; the plugin validation already ran in the compile path.
    if let Some(entry) = entry_path {
        for cb in clean_language_compiler::discover_callback_contracts(entry) {
            manifest.add_callback(cb);
        }
    }
    // Plugin Contracts v2 §2.5 — snapshot the per-build state for hosts.
    // `build_state` was extracted from the in-flight registry by the compile
    // pass and threaded into this function, so it reflects every
    // `_build_state_set` write made during plugin `expand_block`. Always
    // populate it (even when `entry_path` is None) so the manifest field is
    // never silently missing.
    manifest.set_build_state(build_state.clone());
    match manifest.write_alongside(main_wasm_path) {
        Ok(path) => {
            if !quiet {
                println!("Build manifest: {}", path.display());
            }
        }
        Err(e) => {
            // Manifest emission must not fail the build; clean-server gracefully
            // falls back to the v1 path-probing behavior when the manifest is
            // absent (contracts/migration.md §4 phase B).
            eprintln!("warning: failed to write build manifest: {}", e);
        }
    }
}
