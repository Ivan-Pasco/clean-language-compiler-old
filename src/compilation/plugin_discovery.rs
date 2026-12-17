//! Finding the plugins a program uses: its `plugins:` block, the
//! `package:` manifest, plugin manifests on disk and the bridge functions
//! they declare.

use crate::error::CompilerError;
use crate::{build_manifest, compilation, parser, plugins};

/// The message for a plugin that failed to load: the code the registry gave
/// the failure (PLUGIN002 when two plugins conflict, plugin-contract.md §1.2
/// rules 5 and 6; PLUGIN024 for a reserved block name), PLUGIN001 otherwise.
pub(crate) fn plugin_load_failure(error: &anyhow::Error) -> String {
    let text = error.to_string();
    let code = crate::error::plugin_message_code(&text).unwrap_or("PLUGIN001");
    let text = text.replacen(&format!("{code}: "), "", 1);
    format!("[{}] Failed to load plugins: {}", code, text)
}

/// Load the named plugins from the installed plugin directory (or a
/// `--plugin-override`) into a registry.
pub(crate) fn load_plugin_registry(
    plugin_names: &[String],
) -> Result<plugins::PluginRegistry, Vec<CompilerError>> {
    let mut loader = plugins::WasmPluginLoader::new().map_err(|e| {
        vec![CompilerError::PluginError {
            message: format!("Failed to create plugin loader: {}", e),
            location: None,
        }]
    })?;
    loader.load_plugins(plugin_names).map_err(|e| {
        vec![CompilerError::PluginError {
            message: plugin_load_failure(&e),
            location: None,
        }]
    })
}

/// When `source` is a package manifest (starts with `package:`), return the path of
/// the entry `.cln` file declared under the first `entry:` key.
fn extract_manifest_entry(
    source: &str,
    manifest_dir: &std::path::Path,
) -> Option<std::path::PathBuf> {
    for line in source.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("entry:") {
            let p = rest.trim().trim_matches('"');
            if !p.is_empty() {
                return Some(manifest_dir.join(p));
            }
        }
    }
    None
}

/// Extracts plugin names from `plugins:` blocks in source code
///
/// # Format
/// ```clean
/// plugins:
///     frame.web
///     frame.data
/// ```
///
/// # Returns
/// Vector of plugin names (e.g., ["frame.web", "frame.data"])
///
/// `//` comments (whole-line or trailing) are ignored.
pub fn extract_plugins(source: &str) -> Vec<String> {
    let mut plugins = Vec::new();
    let mut in_plugins_block = false;
    let mut plugins_indent: usize = 0;

    for line in source.lines() {
        // Plugin names never contain `//`, so everything after it is a comment.
        let line = line.split("//").next().unwrap_or_default();
        let trimmed = line.trim();
        let indent = line.len() - line.trim_start().len();

        // The one-line `libraries: server, data` section (decision 2.2).
        if indent == 0 {
            if let Some(rest) = trimmed.strip_prefix("libraries:") {
                in_plugins_block = false;
                for name in rest.split(',') {
                    let name = name.trim();
                    if !name.is_empty() {
                        let plugin = if name.contains('.') {
                            name.to_string()
                        } else {
                            parser::token_parser::old_forms::library_plugin_name(name)
                        };
                        if !plugins.contains(&plugin) {
                            plugins.push(plugin);
                        }
                    }
                }
                continue;
            }
        }

        // Handle inline list syntax at any indentation: `plugins: [frame.ui, frame.server]`
        if let Some(rest) = trimmed.strip_prefix("plugins:") {
            let rest = rest.trim();
            if rest.starts_with('[') {
                let end = rest.find(']').unwrap_or(rest.len());
                let inner = &rest[1..end];
                for name in inner.split(',') {
                    let name = name.trim();
                    if !name.is_empty() && !name.starts_with('#') {
                        plugins.push(name.to_string());
                    }
                }
                continue;
            }

            // Multi-line block: `plugins:` alone (at any indentation)
            if rest.is_empty() {
                in_plugins_block = true;
                plugins_indent = indent;
                continue;
            }
        }

        // Collect multi-line plugin entries
        if in_plugins_block {
            if trimmed.is_empty() {
                continue;
            }
            // A line at the same or lesser indentation as the plugins: header ends the block
            if indent <= plugins_indent && trimmed.ends_with(':') {
                in_plugins_block = false;
                continue;
            }
            // Lines indented deeper than the plugins: header are entries
            if indent > plugins_indent {
                if !trimmed.starts_with('#') {
                    plugins.push(trimmed.to_string());
                }
            } else {
                in_plugins_block = false;
            }
        }
    }

    plugins
}

/// Plugin names required by the package rooted at `entry_path` (see
/// [`collect_package_plugins`]); empty when the entry cannot be read.
fn entry_plugin_names(entry_path: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(entry_path)
        .map(|source| collect_package_plugins(entry_path, &source))
        .unwrap_or_default()
}

/// Load the plugins required by the package rooted at `entry_path`. `None`
/// when it declares none or loading fails; the compile pass reports loading
/// errors itself, so the discovery helpers below degrade to "nothing found".
fn load_entry_plugin_registry(entry_path: &std::path::Path) -> Option<plugins::PluginRegistry> {
    let plugin_names = entry_plugin_names(entry_path);
    if plugin_names.is_empty() {
        return None;
    }
    plugins::WasmPluginLoader::new()
        .ok()?
        .load_plugins(&plugin_names)
        .ok()
}

/// Plugin Contracts v2 — discover plugins for the given entry file, load
/// their manifests, and return resolved callback contracts.
///
/// Used by the build flow (`cln compile`, `cln build`) to populate the
/// `callbacks` field in `dist/build-manifest.json` so hosts can read the
/// dispatch contracts (e.g. `_ui_render_page` → `component_tag_render`)
/// without re-parsing every plugin.toml. Validation per
/// `foundation/spec/framework/contracts/bridge-host-classes.md` §4 already
/// happens at registry build; this helper just extracts the resolved set.
///
/// Returns an empty Vec when:
/// - the entry file declares no plugins,
/// - no loaded plugin declares any `[bridge.functions.callback]` blocks,
/// - plugin loading itself fails (the caller's normal compile pass will
///   surface that error — this helper degrades to "no callbacks" rather
///   than blocking manifest emission).
pub fn discover_callback_contracts<P: AsRef<std::path::Path>>(
    entry_path: P,
) -> Vec<build_manifest::CallbackContract> {
    load_entry_plugin_registry(entry_path.as_ref())
        .map(|registry| registry.callback_contracts())
        .unwrap_or_default()
}

/// Plugin Contracts v2 — discover plugins for the given entry file, load
/// their manifests, and return the full set keyed by plugin name. Used by
/// the build flow to orchestrate `[[artifacts]]` emission per
/// `foundation/spec/framework/contracts/artifacts.md` §7.
///
/// The map is in plugin-load order. Returns an empty map on any error so the
/// legacy emission path can gracefully take over.
pub fn discover_plugin_manifests<P: AsRef<std::path::Path>>(
    entry_path: P,
) -> indexmap::IndexMap<String, plugins::PluginManifest> {
    load_entry_plugin_registry(entry_path.as_ref())
        .map(|registry| registry.loaded_manifests().clone())
        .unwrap_or_default()
}

/// Plugin Contracts v2 — discover the on-disk installed directory for each
/// loaded plugin keyed by plugin name. Pairs with `discover_plugin_manifests`
/// for static-path artifact resolution per `artifacts.md` §2/§6.
///
/// Returns an empty map on any error (no plugins, loader failure, etc.) so
/// callers can degrade gracefully — a missing entry surfaces as a per-artifact
/// warning rather than a hard build failure.
pub fn discover_plugin_dirs<P: AsRef<std::path::Path>>(
    entry_path: P,
) -> std::collections::HashMap<String, std::path::PathBuf> {
    let plugin_names = entry_plugin_names(entry_path.as_ref());
    if plugin_names.is_empty() {
        return std::collections::HashMap::new();
    }
    let Ok(loader) = plugins::WasmPluginLoader::new() else {
        return std::collections::HashMap::new();
    };
    plugin_names
        .into_iter()
        .filter_map(|name| loader.plugin_dir(&name).ok().map(|dir| (name, dir)))
        .collect()
}

/// Plugin Contracts v2 Phase B — resolve the Clean Runtime ABI version to
/// stamp into a plugin WASM build. Reads `[compatibility].abi_version` from
/// the sibling `plugin.toml` (searched at the same locations as
/// `extend_with_source_plugin_bridges`), falling back to
/// `DEFAULT_RUNTIME_ABI_VERSION` when the manifest is absent, unparseable, or
/// omits the field. Returns the string the codegen will write verbatim into
/// the `clean.abi_version` custom section.
/// See `foundation/spec/framework/contracts/runtime-abi.md` §4–§5.
pub fn resolve_plugin_abi_version_for_path(entry_path: &std::path::Path) -> String {
    use plugins::plugin_abi::DEFAULT_RUNTIME_ABI_VERSION;

    match find_source_plugin_manifest(entry_path) {
        Some((_, Ok(manifest))) => manifest
            .compatibility
            .abi_version
            .unwrap_or_else(|| DEFAULT_RUNTIME_ABI_VERSION.to_string()),
        _ => DEFAULT_RUNTIME_ABI_VERSION.to_string(),
    }
}

/// Locate and parse the source `plugin.toml` of a plugin being built: next
/// to the entry file, or one level up when the entry sits in `src/` (the
/// framework layout `plugins/<name>/src/main.cln`). Returns `None` when there
/// is no such file or it cannot be read.
fn find_source_plugin_manifest(
    entry_path: &std::path::Path,
) -> Option<(
    std::path::PathBuf,
    Result<plugins::plugin_abi::PluginManifest, toml::de::Error>,
)> {
    let parent = entry_path.parent()?;
    let mut candidates = vec![parent.join("plugin.toml")];
    if parent.file_name().and_then(|n| n.to_str()) == Some("src") {
        if let Some(grand) = parent.parent() {
            candidates.push(grand.join("plugin.toml"));
        }
    }
    let manifest_path = candidates.into_iter().find(|p| p.is_file())?;
    let source = std::fs::read_to_string(&manifest_path).ok()?;
    let manifest = toml::from_str(&source);
    Some((manifest_path, manifest))
}

/// Extend the resolver's bridge-function set with declarations from the
/// source plugin manifest when one is being built.
///
/// PLUGIN-BUILD-STATE-CROSS-PLUGIN-BOOTSTRAP-BLOCKED: the per-plugin
/// `PluginRegistry` is loaded from `~/.cleen/plugins/<name>/plugin.toml`
/// — the previously installed copy. When a plugin author adds a new
/// `[bridge].functions` entry and immediately calls it from
/// `src/main.cln`, the resolver looks the call up against the stale
/// installed manifest and SEM007s on the new function name. The plugin
/// cannot be rebuilt in a single commit, because the rebuild needs the
/// new bridge to be visible AT BUILD TIME, but only the rebuild can
/// install it.
///
/// Resolution: when the entry being compiled lives next to (or one
/// `src/` level below) a `plugin.toml`, parse THAT manifest and append
/// its bridge declarations to the resolver's bridge_functions set. The
/// installed-registry path stays canonical for everyone else; the
/// source-manifest path only fires when the directory layout matches
/// the framework's plugin source convention. Bridges already known by
/// canonical name are not duplicated.
///
/// The detection is conservative on purpose:
/// 1. `<entry>.parent()/plugin.toml`  — top-level layout (rare).
/// 2. `<entry>.parent().parent()/plugin.toml` ONLY IF `<entry>.parent()`
///    is named `src` — the standard framework layout (`plugins/<name>/src/main.cln`).
///
/// If a regular user project happens to have `plugin.toml` two levels
/// above its entry but no `src/` segment between them, nothing
/// happens — the function bails out silently. The framework's pattern
/// is the only one this fires on.
pub(crate) fn extend_with_source_plugin_bridges(
    entry_path: &std::path::Path,
    bridge_functions: &mut Vec<plugins::BridgeFunction>,
) {
    let (manifest_path, manifest) = match find_source_plugin_manifest(entry_path) {
        Some((path, Ok(manifest))) => (path, manifest),
        Some((path, Err(e))) => {
            tracing::warn!(
                path = %path.display(),
                error = %e,
                "source plugin.toml \
                 found but failed to parse — falling back to installed-registry bridges only"
            );
            return;
        }
        None => return,
    };

    let already: std::collections::HashSet<String> =
        bridge_functions.iter().map(|bf| bf.name.clone()).collect();

    let added: usize = manifest
        .bridge
        .functions
        .into_iter()
        .filter(|bf| !already.contains(&bf.name))
        .map(|bf| bridge_functions.push(bf))
        .count();

    if added > 0 {
        tracing::info!(
            plugin = %manifest.plugin.name,
            path = %manifest_path.display(),
            added = added,
            "Source plugin.toml found — extended bridge set with declarations not yet \
             present in the installed registry"
        );
    }
}

/// Extend `bridge_functions` with any registry entries not already declared
/// by a loaded plugin manifest.
///
/// Some Layer-3 bridges (e.g. `_dev_snapshot`) are declared only in the
/// canonical `foundation/spec/platform/function-registry.toml` and
/// never in a plugin.toml `[bridge]` section — the framework calls them
/// directly by their `_prefixed` name. Codegen only emits WASM imports for
/// bridges present in `bridge_functions`, and codegen already filters that
/// list by `used_bridge_function_names`, so injecting every registry entry
/// here is safe: only entries actually referenced by user code produce an
/// import. Unused registry entries are dropped by
/// `register_plugin_bridge_imports` (see codegen/mir_codegen/utilities.rs).
///
/// Complements the resolver-side on-demand registration in
/// `resolver_impl.rs::try_register_bridge_from_registry` — the resolver
/// makes the call resolve, this makes codegen emit the import.
pub(crate) fn extend_with_registry_bridges(bridge_functions: &mut Vec<plugins::BridgeFunction>) {
    let idx = match plugins::registry_loader::RegistryIndex::load() {
        Ok(i) => i,
        Err(e) => {
            tracing::warn!(error = %e, "Failed to load function-registry.toml — skipping registry-only bridge extension");
            return;
        }
    };

    let already: std::collections::HashSet<String> =
        bridge_functions.iter().map(|bf| bf.name.clone()).collect();

    let mut added = 0usize;
    for reg_fn in idx.functions() {
        if already.contains(&reg_fn.name) {
            continue;
        }
        // Only inject bridge-convention names (leading underscore). Registry
        // entries WITHOUT the underscore (e.g. `http_get`, `http_post`,
        // `string_split`) are already registered by the compiler's built-in
        // importers (`register_http_imports`, `register_string_split_import`,
        // etc.) with specific WASM shapes. Adding them here as generic
        // `expand_strings=true` bridges causes the HTTP importer's skip
        // filter (mir_codegen/mod.rs `skip_http_functions`) to drop them,
        // leaving downstream codegen unable to find them in `function_map`.
        // Registry-only bridges that the resolver needs to resolve on demand
        // are all `_prefixed` — `_dev_snapshot` and its Layer 3 peers.
        if !reg_fn.name.starts_with('_') {
            continue;
        }
        bridge_functions.push(plugins::BridgeFunction {
            name: reg_fn.name.clone(),
            params: reg_fn.params.clone(),
            returns: reg_fn.returns.clone(),
            module: if reg_fn.module.is_empty() {
                "env".to_string()
            } else {
                reg_fn.module.clone()
            },
            description: reg_fn.description.clone(),
            // Registry convention: `"string"` params expand to (ptr, len) at
            // the WASM level by default. Individual entries opt out via
            // `expand_strings = false` in the toml when the canonical plugin
            // ships bare length-prefixed pointers, so such a param can be
            // declared as `"string"` (language level) and resolved to
            // HirType::String while still matching the plugin's ABI. Propagating that flag here also keeps codegen import shape
            // aligned.
            expand_strings: reg_fn.expand_strings,
            hosts: if reg_fn.hosts.is_empty() {
                None
            } else {
                Some(reg_fn.hosts.clone())
            },
            ..Default::default()
        });
        added += 1;
    }

    if added > 0 {
        tracing::debug!(
            added = added,
            "Extended bridge set with registry-only entries; codegen will emit imports only for those actually used"
        );
    }
}

/// Collect every loaded bridge that declares `registers_handler_at_arg`
/// on its plugin.toml `[[bridge]]` entry, returning
/// `(bridge_name, handler_arg_index)` pairs. Used by
/// `HirValidator::validate_with_handler_bridges` to recognize plugin-emitted
/// route handlers as legitimate request-context sites (CONC002).
/// Mirrors `PluginRegistry::handler_registering_bridges()` but works off a
/// raw slice — the multi-file paths compute bridge_functions inline before
/// they have a full registry handle.
///
/// Fixes ARCH-CONC002-HARDCODES-HTTP-ROUTE (fp 12ce9f522815).
pub(crate) fn handler_bridges_from_slice(
    bridges: &[plugins::BridgeFunction],
) -> Vec<(String, usize)> {
    bridges
        .iter()
        .filter_map(|bf| {
            bf.registers_handler_at_arg
                .map(|idx| (bf.name.clone(), idx))
        })
        .collect()
}

/// Collect all plugin names required by a package.
///
/// For a single-file build: returns plugins declared in that file.
/// For a package manifest (starts with `package:`): reads the declared entry
/// file AND recursively scans every `.cln` file in every `shared:` folder,
/// merging all unique plugin names.  This ensures that plugins declared only
/// in shared source files (e.g. `frame.server` in routes.cln) are loaded into
/// the registry even when the manifest entry file does not re-declare them.
pub(crate) fn collect_package_plugins(
    entry_path: &std::path::Path,
    entry_source: &str,
) -> Vec<String> {
    let mut plugins: Vec<String> = extract_plugins(entry_source);

    if !compilation::MultiFileCompiler::is_manifest_file(entry_source) {
        return plugins;
    }

    let manifest_dir = match entry_path.parent() {
        Some(d) => d,
        None => return plugins,
    };

    // Read plugins from the declared entry .cln file (may differ from manifest).
    if let Some(actual_entry) = extract_manifest_entry(entry_source, manifest_dir) {
        if let Ok(src) = std::fs::read_to_string(&actual_entry) {
            for p in extract_plugins(&src) {
                if !plugins.contains(&p) {
                    plugins.push(p);
                }
            }
        }
    }

    // Scan all .cln files in every shared: folder.
    fn scan_cln_dir(dir: &std::path::Path, out: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_dir() {
                scan_cln_dir(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("cln") {
                if let Ok(src) = std::fs::read_to_string(&path) {
                    for p in extract_plugins(&src) {
                        if !out.contains(&p) {
                            out.push(p);
                        }
                    }
                }
            }
        }
    }

    // Parse shared: [...] from manifest
    for line in entry_source.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("shared:") {
            let rest = rest.trim();
            if rest.starts_with('[') {
                let end = rest.find(']').unwrap_or(rest.len());
                for path_str in rest[1..end].split(',') {
                    let p = path_str.trim().trim_matches('"');
                    if !p.is_empty() {
                        scan_cln_dir(&manifest_dir.join(p), &mut plugins);
                    }
                }
            }
        }
    }

    plugins
}

/// Extract the `target:` value from a `package:` block in the entry source, if
/// present. Returns e.g. `Some("browser")` for a manifest like:
///
/// ```clean
/// package: MyApp
///     version: "1.0.0"
///     target: browser
///         plugins: [frame.data, frame.ui]
///         entry: app.cln
/// ```
///
/// Returns `None` when the file does not start with `package:` OR when no
/// `target:` line is present in the package block. This mirrors the parser
/// convention: the package block content is raw text; the compiler scans it
/// for the declarations it needs (plugins:, shared:, target:, entry:).
///
/// Fixes ac38e3d2 BRIDGE-HOST-MISMATCH: without this, a manifest declaring
/// `target: browser` fell through to the codegen inference path, which
/// defaulted to `server` when no browser-only bridges were reachable — so
/// server-only bridges like `_db_query` were silently emitted into a
/// browser-target build instead of surfacing a hard compile error.
pub(crate) fn extract_package_target(entry_source: &str) -> Option<String> {
    // Find the `package:` declaration. Framework repros commonly ship with a
    // multi-line comment header describing the file, so `.trim_start()` is
    // not enough — we scan line-by-line and skip blank lines + `//` comments.
    // Fixes framework prompt b6d79783: `cln build` on
    // examples/bug-repro-db-in-browser/main.cln (10 lines of comment header
    // before `package:`) missed the target derivation and shipped
    // `_db_query` into a browser build without erroring.
    let mut lines = entry_source.lines();
    let mut in_package = false;
    for line in lines.by_ref() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        if trimmed.starts_with("package:") {
            in_package = true;
            break;
        }
        // First non-comment / non-blank line was NOT `package:`. This isn't
        // a manifest file; nothing to extract.
        return None;
    }
    if !in_package {
        return None;
    }
    // Now scan the remainder of the source for a `target: <value>` line that
    // is indented into the package block. Anything not indented ends the
    // package block scan (subsequent top-level declarations).
    for line in lines {
        let indented = line.starts_with('\t') || line.starts_with("    ");
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        if !indented {
            // Left the package block without finding target:.
            return None;
        }
        if let Some(rest) = trimmed.strip_prefix("target:") {
            let value = rest.trim().trim_matches('"');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target_to_host_class;

    #[test]
    fn test_extract_plugins_libraries_line() {
        // Decision 2.2: one line of short names, the file's first section.
        let source = "libraries: server, data\n\nstart:\n\tprint(1)\n";
        assert_eq!(extract_plugins(source), vec!["frame.server", "frame.data"]);
    }

    #[test]
    fn test_extract_plugins_multiline() {
        // The removed `plugins:` block is still read, so `cln migrate` can
        // compile an old file (decision 2.2).
        let source = "plugins:\n\tframe.server\n\tframe.ui\n";
        let plugins = extract_plugins(source);
        assert_eq!(plugins, vec!["frame.server", "frame.ui"]);
    }

    #[test]
    fn test_extract_plugins_inline_list() {
        let source = "package: Test\n\ttarget: web\n\t\tplugins: [frame.ui, frame.server]\n\t\tentry: app/main.cln\n";
        let plugins = extract_plugins(source);
        assert_eq!(plugins, vec!["frame.ui", "frame.server"]);
    }

    #[test]
    fn manifest_web_target_is_browser_only() {
        // bridge-host-classes.md §6: `target: web` means browser only; a
        // project with a server part declares `target: server`.
        let web =
            "package: Test\n\ttarget: web\n\t\tplugins: [frame.ui]\n\t\tentry: app/main.cln\n";
        let target = extract_package_target(web).expect("target: web");
        assert_eq!(target_to_host_class(&target), Some("browser"));
        let server = "package: Test\n\ttarget: server\n\t\tplugins: [frame.ui, frame.server]\n\t\tentry: app/main.cln\n";
        let target = extract_package_target(server).expect("target: server");
        assert_eq!(target_to_host_class(&target), Some("server"));
    }

    #[test]
    fn test_extract_plugins_inline_top_level() {
        let source = "plugins: [frame.data, frame.auth]\n\nstart:\n\tprint(\"hello\")\n";
        let plugins = extract_plugins(source);
        assert_eq!(plugins, vec!["frame.data", "frame.auth"]);
    }
}
