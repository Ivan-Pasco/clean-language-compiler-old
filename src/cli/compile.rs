//! `cln compile` and `cln build`: compile an entry file and write the
//! WASM module and its side files.

use crate::cli::{
    artifacts::{orchestrate_artifacts, write_build_manifest},
    output::{opt_level_description, OutputConfig},
    plugin_override::apply_plugin_overrides,
};
use std::fs;
use std::path::{Path, PathBuf};

/// Options of one `cln compile` invocation (also used by `cln serve`).
pub(crate) struct CompileRequest {
    pub(crate) input: String,
    pub(crate) output: String,
    pub(crate) opt_level: u8,
    pub(crate) target: String,
    pub(crate) memory_tier: Option<String>,
    pub(crate) release: bool,
    pub(crate) strict_hosts: bool,
    pub(crate) emit_heap_probes: bool,
    pub(crate) emit_bridge_probes: bool,
    pub(crate) plugin_override: Vec<String>,
}

pub(crate) async fn handle_compile(
    request: CompileRequest,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let CompileRequest {
        input,
        output,
        opt_level,
        target,
        memory_tier: memory_tier_str,
        release,
        strict_hosts,
        emit_heap_probes,
        emit_bridge_probes,
        plugin_override,
    } = request;

    // --plugin-override validation runs before any codegen setup so a bad flag
    // fails fast without side effects on the compile pipeline overrides below.
    if !plugin_override.is_empty() {
        let source_for_check = std::fs::read_to_string(&input).map_err(|e| {
            format!(
                "Failed to read '{}' for --plugin-override validation: {}",
                input, e
            )
        })?;
        apply_plugin_overrides(
            &plugin_override,
            &[(input.clone(), source_for_check)],
            !output_config.shows_progress(),
        )?;
    } else {
        clean_language_compiler::set_plugin_overrides(std::collections::HashMap::new());
    }

    // Plugin Contracts v2 — thread `--target` and `--strict-hosts` into the
    // compile pipeline via thread-local overrides so the codegen bridge-host
    // validator uses the right host class (browser/server). Without this the
    // validator silently defaulted to "server" and replaced every
    // browser-only bridge call with a `0`-returning stub.
    // See bridge-host-classes.md §6 and `set_target_host_class_override`.
    clean_language_compiler::set_target_host_class_override(
        clean_language_compiler::target_to_host_class(&target).map(str::to_string),
    );
    clean_language_compiler::set_strict_hosts_override(strict_hosts);
    // STATE-A heap-probe hunt — thread --emit-heap-probes and its
    // bridge-scoped superset --emit-bridge-probes. Both feed the same
    // callsite table + `.probes.json` sidecar.
    clean_language_compiler::set_emit_heap_probes_override(emit_heap_probes);
    clean_language_compiler::set_emit_bridge_probes_override(emit_bridge_probes);

    // Plugin Contracts v2 Phase B — when building a plugin, resolve the
    // Clean Runtime ABI version from the sibling plugin.toml's
    // [compatibility].abi_version (default 1.0.0) and stash it for the
    // codegen stage to stamp into the WASM as a `clean.abi_version` custom
    // section. Cleared for every other target so user-code builds carry no
    // stamp per foundation/spec/plugins/contracts/runtime-abi.md §4
    // ("user code doesn't get the stamp — it's plugin-specific").
    if target == "plugin" {
        let abi = clean_language_compiler::resolve_plugin_abi_version_for_path(Path::new(&input));
        clean_language_compiler::set_plugin_abi_version_override(Some(abi));
    } else {
        clean_language_compiler::set_plugin_abi_version_override(None);
    }
    if output_config.shows_progress() {
        let target_info = if target != "server" {
            format!(" [target: {}]", target)
        } else {
            String::new()
        };
        println!(
            "Compiling {input} to {output} (optimization: -O{opt_level} {}){target_info}",
            opt_level_description(opt_level)
        );
    }

    // The input file's directory is the module search path.
    let search_paths = match Path::new(&input).parent() {
        Some(parent) if !parent.as_os_str().is_empty() => vec![parent.to_path_buf()],
        _ => vec![PathBuf::from(".")],
    };

    tracing::debug!(
        input = %input,
        opt_level = opt_level,
        target = %target,
        search_paths = ?search_paths,
        "Starting multi-file compilation"
    );

    // Parse explicit CLI tier (if any) and compute target default
    let explicit_tier = parse_memory_tier_flag(memory_tier_str.as_deref())?;
    let target_default = clean_language_compiler::MemoryTier::default_for_target(&target);

    // Multi-file compilation resolves `import "path/to/file.cln"` as well as
    // module imports like `import Math`.
    let (wasm_binary, build_state) = compile_entry(
        &input,
        search_paths,
        opt_level,
        explicit_tier,
        target_default,
        release,
        output_config,
    )?;

    // Plugin Contracts v2 — the orchestrator runs for `cln compile` as well
    // as `cln build`, so plugin-declared [[artifacts]] (e.g. frame.ui's
    // frontend.wasm with required_when = "has_client_init") are produced and
    // recorded in the build manifest.
    write_build_outputs(
        &input,
        &output,
        &wasm_binary,
        &build_state,
        opt_level,
        output_config,
    )?;

    // STATE-A heap-probe hunt — when `--emit-heap-probes` is on, drain the
    // callsite list captured during codegen and write it to a
    // `<output>.probes.json` sidecar. The sidecar maps `callsite_id` back to
    // caller + source location so node-server's `_probe_ptr_dump` output
    // can be correlated with the source `.cln` that produced it.
    if emit_heap_probes || emit_bridge_probes {
        let callsites = clean_language_compiler::take_heap_probe_callsites();
        let module_name = Path::new(&output)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "output.wasm".to_string());
        let sidecar = serde_json::json!({
            "version": 1,
            "module": module_name,
            "callsites": callsites,
        });
        let sidecar_path = format!("{}.probes.json", output);
        fs::write(&sidecar_path, serde_json::to_vec_pretty(&sidecar)?)?;
        if output_config.shows_progress() {
            println!(
                "Wrote heap-probe sidecar: {} ({} callsites)",
                sidecar_path,
                callsites.len()
            );
        }
    }

    if output_config.json_mode {
        print_success_json(&input, &output, &wasm_binary);
    } else if output_config.shows_progress() {
        println!("Successfully compiled to {output}");
    }

    // PLUGIN-BUILD-STAMP — stamp `built_with_compiler` into an adjacent
    // plugin.toml so wasm_loader's check_plugin_build_compatibility recognises
    // freshly-rebuilt plugins. Without the stamp every load emits a "plugin
    // has no build stamp" warning even on a fresh rebuild, and the warning's
    // "rebuild with build.sh" hint becomes a misleading feedback loop.
    //
    // No target gate: presence of plugin.toml next to the output WASM is the
    // signal. Framework build.sh scripts are inconsistent about passing
    // --target=plugin (frame.auth/canvas/data don't), so gating on the flag
    // would silently skip half the plugins. The stamp itself is meta-info
    // that affects nothing except plugin loading — a false positive on a
    // non-plugin compile that happens to live next to a plugin.toml is harmless.
    stamp_plugin_toml_if_present(&output, output_config);

    Ok(())
}

pub(crate) async fn handle_build(
    input: String,
    output: Option<String>,
    lib_paths: Vec<PathBuf>,
    opt_level: u8,
    memory_tier_str: Option<String>,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    // Determine output filename
    let output_file = output.unwrap_or_else(|| {
        Path::new(&input)
            .file_stem()
            .map(|s| format!("{}.wasm", s.to_string_lossy()))
            .unwrap_or_else(|| "output.wasm".to_string())
    });

    if output_config.shows_progress() {
        println!(
            "Building {input} -> {output_file} (optimization: -O{opt_level} {})",
            opt_level_description(opt_level)
        );

        if !lib_paths.is_empty() {
            println!("Library paths: {:?}", lib_paths);
        }
    }

    let explicit_tier = parse_memory_tier_flag(memory_tier_str.as_deref())?;
    let target_default = clean_language_compiler::MemoryTier::default_for_target("auto");

    let (wasm_binary, build_state) = compile_entry(
        &input,
        lib_paths,
        opt_level,
        explicit_tier,
        target_default,
        false,
        output_config,
    )?;

    write_build_outputs(
        &input,
        &output_file,
        &wasm_binary,
        &build_state,
        opt_level,
        output_config,
    )?;

    if output_config.json_mode {
        print_success_json(&input, &output_file, &wasm_binary);
    } else if output_config.shows_progress() {
        println!("Build successful! Generated {output_file}");
    }

    Ok(())
}

/// Plugin build state captured during compilation (`_build_state_set`).
type BuildStateSnapshot = std::collections::BTreeMap<String, String>;

/// Compile `input` through the multi-file pipeline shared by `build`,
/// `compile` and `serve`. On failure the errors are reported once, with the
/// entry source for context, and a short summary error is returned.
///
/// The second element of the result is the build_state snapshot populated by
/// plugin `_build_state_set` calls during `expand_block`; it feeds the
/// artifact orchestrator and the build manifest so `has_build_state.*`
/// predicates and the manifest's `build_state` field reflect compile-time
/// writes (PLUGIN_BUILD_STATE_NOT_PERSISTED).
fn compile_entry(
    input: &str,
    search_paths: Vec<PathBuf>,
    opt_level: u8,
    explicit_tier: Option<clean_language_compiler::MemoryTier>,
    target_default: clean_language_compiler::MemoryTier,
    release: bool,
    output_config: &OutputConfig,
) -> Result<(Vec<u8>, BuildStateSnapshot), Box<dyn std::error::Error>> {
    let result = if release {
        clean_language_compiler::compile_multi_file_release(
            input,
            search_paths,
            opt_level,
            explicit_tier,
            target_default,
        )
    } else {
        clean_language_compiler::compile_multi_file_with_memory_tier(
            input,
            search_paths,
            opt_level,
            explicit_tier,
            target_default,
            false,
        )
    };
    result.map_err(|errors| {
        let source = fs::read_to_string(input).ok();
        output_config.report_errors(&errors, source.as_deref());
        clean_language_compiler::telemetry::report_compile_failure(
            &errors,
            input,
            source.as_deref(),
        );
        format!(
            "Compilation failed with {} error{}",
            errors.len(),
            if errors.len() == 1 { "" } else { "s" }
        )
        .into()
    })
}

/// Write the main WASM, any plugin-declared `[[artifacts]]` and the build
/// manifest next to `output`.
fn write_build_outputs(
    input: &str,
    output: &str,
    wasm_binary: &[u8],
    build_state: &BuildStateSnapshot,
    opt_level: u8,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(parent) = Path::new(output)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(output, wasm_binary)?;

    let quiet = !output_config.shows_progress();
    // Plugin Contracts v2 — declarative artifact orchestration. Loaded
    // plugins that declare `[[artifacts]]` entries in their plugin.toml drive
    // the artifact pass. See contracts/artifacts.md §7.
    let extra_artifacts = orchestrate_artifacts(input, output, opt_level, quiet, build_state)?;

    // Plugin Contracts v2 — emit build-manifest.json alongside the WASM so
    // hosts can locate artifacts by purpose rather than path coincidence.
    // See foundation/spec/plugins/contracts/artifacts.md §5.
    write_build_manifest(
        Path::new(output),
        wasm_binary,
        extra_artifacts,
        Some(Path::new(input)),
        quiet,
        build_state,
    );
    Ok(())
}

/// `--json` success result for `build` and `compile`.
fn print_success_json(input: &str, output: &str, wasm_binary: &[u8]) {
    let json = serde_json::json!({
        "success": true,
        "file": input,
        "output": output,
        "bytes": wasm_binary.len(),
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&json).unwrap_or_default()
    );
}

/// Parse `--memory-tier` CLI flag value into `Option<MemoryTier>`.
///
/// Returns `Ok(Some(tier))` if explicitly provided, `Ok(None)` if absent,
/// or `Err` if the provided string is not a valid tier name.
fn parse_memory_tier_flag(
    tier_str: Option<&str>,
) -> Result<Option<clean_language_compiler::MemoryTier>, Box<dyn std::error::Error>> {
    match tier_str {
        Some(s) => {
            let tier = clean_language_compiler::MemoryTier::from_str(s).ok_or_else(|| {
                format!(
                    "Unknown memory tier '{}'. Valid values: embedded, minimal, standard, heavy, canvas",
                    s
                )
            })?;
            Ok(Some(tier))
        }
        None => Ok(None),
    }
}

/// After a successful plugin compile, stamp the adjacent plugin.toml's
/// `[build] built_with_compiler` field so wasm_loader's compatibility check
/// can recognise the build. Scans the output file's parent and grandparent
/// for a plugin.toml — matches the cleen layout where build.sh writes the
/// WASM alongside or one directory below the manifest.
fn stamp_plugin_toml_if_present(output_file: &str, output_config: &OutputConfig) {
    let out_path = Path::new(output_file);
    let candidates = [
        out_path.parent().map(|p| p.join("plugin.toml")),
        out_path
            .parent()
            .and_then(|p| p.parent())
            .map(|p| p.join("plugin.toml")),
    ];

    for candidate in candidates.iter().flatten() {
        if candidate.exists() {
            if let Err(e) = write_build_stamp(candidate) {
                eprintln!("warning: could not stamp {}: {}", candidate.display(), e);
            } else if output_config.shows_progress() {
                eprintln!(
                    "[Plugin Build] Stamped {} with compiler {}",
                    candidate.display(),
                    env!("CARGO_PKG_VERSION")
                );
            }
            return;
        }
    }
}

/// Writes or replaces `built_with_compiler = "<ver>"` inside the [build]
/// section of a plugin.toml without disturbing other content or comments.
fn write_build_stamp(toml_path: &Path) -> std::io::Result<()> {
    let content = fs::read_to_string(toml_path)?;
    fs::write(
        toml_path,
        stamp_build_section(&content, env!("CARGO_PKG_VERSION")),
    )
}

/// `content` with `[build].built_with_compiler` set to `version`: the key's
/// line is replaced when `[build]` already has it, inserted after the
/// `[build]` header when it does not, and a `[build]` section is appended
/// when there is none. Mentions of the key in comments or other sections are
/// left alone, and a trailing newline is kept.
fn stamp_build_section(content: &str, version: &str) -> String {
    let stamp_line = format!("built_with_compiler = \"{}\"", version);
    let is_stamp_key = |line: &str| {
        line.trim_start()
            .strip_prefix("built_with_compiler")
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    };
    let section_of = |line: &str| {
        let t = line.trim();
        (t.starts_with('[') && !t.starts_with("[["))
            .then(|| t.trim_matches(|c| c == '[' || c == ']').trim().to_string())
    };

    let lines: Vec<&str> = content.lines().collect();
    let mut section = String::new();
    let mut build_header: Option<usize> = None;
    let mut existing_key: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        if let Some(name) = section_of(line) {
            section = name;
            if section == "build" && build_header.is_none() {
                build_header = Some(i);
            }
        } else if section == "build" && existing_key.is_none() && is_stamp_key(line) {
            existing_key = Some(i);
        }
    }

    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    match (existing_key, build_header) {
        (Some(i), _) => out[i] = stamp_line,
        (None, Some(h)) => out.insert(h + 1, stamp_line),
        (None, None) => {
            while out.last().is_some_and(|l| l.trim().is_empty()) {
                out.pop();
            }
            if !out.is_empty() {
                out.push(String::new());
            }
            out.push("[build]".to_string());
            out.push(stamp_line);
            return out.join("\n") + "\n";
        }
    }
    let mut joined = out.join("\n");
    if content.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_appends_build_section_with_trailing_newline() {
        let out = stamp_build_section("[plugin]\nname = \"p\"\n", "1.2.3");
        assert_eq!(
            out,
            "[plugin]\nname = \"p\"\n\n[build]\nbuilt_with_compiler = \"1.2.3\"\n"
        );
    }

    #[test]
    fn stamp_replaces_existing_key_and_keeps_trailing_newline() {
        let toml = "[plugin]\nname = \"p\"\n\n[build]\nbuilt_with_compiler = \"0.0.1\"\n";
        assert_eq!(
            stamp_build_section(toml, "1.2.3"),
            "[plugin]\nname = \"p\"\n\n[build]\nbuilt_with_compiler = \"1.2.3\"\n"
        );
    }

    #[test]
    fn stamp_ignores_the_key_in_comments_and_other_sections() {
        // Only a comment mentions the key: the stamp must still be written.
        let toml =
            "# built_with_compiler is set by cln\n[plugin]\nname = \"p\"\n[build]\nnote = \"x\"\n";
        let out = stamp_build_section(toml, "1.2.3");
        assert!(out.contains("# built_with_compiler is set by cln\n"));
        assert!(out.contains("[build]\nbuilt_with_compiler = \"1.2.3\"\nnote = \"x\"\n"));
        assert!(out.ends_with('\n'));

        // A same-named key in another table is not the build stamp.
        let other = "[plugin]\nbuilt_with_compiler = \"keep\"\n";
        let out = stamp_build_section(other, "1.2.3");
        assert!(out.contains("[plugin]\nbuilt_with_compiler = \"keep\"\n"));
        assert!(out.ends_with("[build]\nbuilt_with_compiler = \"1.2.3\"\n"));
    }
}
