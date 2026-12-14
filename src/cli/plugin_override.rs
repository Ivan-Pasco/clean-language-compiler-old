//! `--plugin-override <name>=<path>`: build against a local plugin copy.

use std::path::PathBuf;

/// Parsed `--plugin-override <name>=<path>` entry with the on-disk directory
/// already resolved (relative to `$PWD`, dir-or-.wasm handled) and validated.
struct ResolvedPluginOverride {
    name: String,
    dir: PathBuf,
    /// `[package].version` from the override's sibling `plugin.toml`.
    /// Cached so the banner doesn't re-read the file.
    version: Option<String>,
}

/// Parse a single `<name>=<path>` argument. Returns `Err(String)` with the
/// full user-facing message when the shape is wrong or the target is bad.
///
/// Validates:
///   - `<name>=<path>` shape.
///   - If `<path>` is a directory, `plugin.wasm` + `plugin.toml` exist inside.
///   - If `<path>` is a `.wasm` file, sibling `plugin.toml` exists.
///   - `plugin.toml` parses.
///
/// Does NOT check that `<name>` matches a plugin in the compilation — that
/// check happens in `apply_plugin_overrides` after all overrides are parsed.
fn parse_plugin_override(arg: &str) -> Result<ResolvedPluginOverride, String> {
    let Some((name, raw_path)) = arg.split_once('=') else {
        return Err(format!(
            "--plugin-override expects `<name>=<path>`, got `{}`",
            arg
        ));
    };
    let name = name.trim();
    let raw_path = raw_path.trim();
    if name.is_empty() || raw_path.is_empty() {
        return Err(format!(
            "--plugin-override expects `<name>=<path>`, got `{}`",
            arg
        ));
    }

    let path = PathBuf::from(raw_path);
    let (dir, wasm_path) = if path.is_dir() {
        (path.clone(), path.join("plugin.wasm"))
    } else if raw_path.ends_with(".wasm") || path.is_file() {
        let dir = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        (dir, path.clone())
    } else {
        return Err(format!(
            "--plugin-override {}={} — path is neither a directory nor a .wasm file",
            name, raw_path
        ));
    };

    if !wasm_path.exists() {
        return Err(format!(
            "--plugin-override {}={} — plugin.wasm not found at {}",
            name,
            raw_path,
            wasm_path.display()
        ));
    }

    let toml_path = dir.join("plugin.toml");
    if !toml_path.exists() {
        return Err(format!(
            "--plugin-override {}={} — sibling plugin.toml not found at {}",
            name,
            raw_path,
            toml_path.display()
        ));
    }

    // Parse plugin.toml to catch malformed manifests before compile starts and
    // to extract the version for the banner. We deliberately don't verify the
    // manifest's [package].name matches `<name>` — the CLI override is the
    // authoritative binding; a mismatch would only surface as a downstream
    // load error and we prefer the direct hard-error path there.
    let toml_text = std::fs::read_to_string(&toml_path).map_err(|e| {
        format!(
            "--plugin-override {}={} — failed to read {}: {}",
            name,
            raw_path,
            toml_path.display(),
            e
        )
    })?;
    let parsed: toml::Value = toml::from_str(&toml_text).map_err(|e| {
        format!(
            "PLUGIN025: --plugin-override {}={} — malformed plugin.toml at {}: {}",
            name,
            raw_path,
            toml_path.display(),
            e
        )
    })?;
    // Version key: Clean plugins use `[plugin].version`. `[package].version`
    // is checked as a fallback for parity with the Cargo convention that
    // occasionally appears in scaffolding tools.
    let version = parsed
        .get("plugin")
        .or_else(|| parsed.get("package"))
        .and_then(|t| t.get("version"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    Ok(ResolvedPluginOverride {
        name: name.to_string(),
        dir,
        version,
    })
}

/// Parse every `--plugin-override` arg, verify each one names a plugin loaded
/// by the compilation, install them into the thread-local override map, and
/// print the one-line banner per override.
///
/// The `sources` slice contains `(file_path, source_text)` pairs for every
/// entry point the caller will feed the compiler — `handle_lint` may pass
/// several `.cln` files, `handle_check` and `handle_compile` pass one. The
/// union of plugins declared across all sources is the "loaded set" checked
/// against the override names.
///
/// Returns `Err` with a fully-formatted message on any failure (shape, bad
/// path, unmatched name). Caller should print and exit with non-zero.
pub(crate) fn apply_plugin_overrides(
    raw_args: &[String],
    sources: &[(String, String)],
    quiet: bool,
) -> Result<(), String> {
    if raw_args.is_empty() {
        clean_language_compiler::set_plugin_overrides(std::collections::HashMap::new());
        return Ok(());
    }

    // Parse every override up-front so we surface every bad arg, not just the
    // first. The banner is only printed once all validations pass.
    let mut parsed = Vec::with_capacity(raw_args.len());
    for a in raw_args {
        parsed.push(parse_plugin_override(a)?);
    }

    // Discover the union of plugins loaded across every source. If a source
    // fails to read, the compile stage will fail with its own error — we
    // just skip it for override matching. If no source declares plugins at
    // all, an override cannot possibly match and we surface the whole
    // known set (empty) so the user sees the actual state.
    let mut loaded: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (_, src) in sources {
        for p in clean_language_compiler::extract_plugins(src) {
            loaded.insert(p);
        }
    }

    for r in &parsed {
        if !loaded.contains(&r.name) {
            let loaded_list = if loaded.is_empty() {
                "<none>".to_string()
            } else {
                loaded.iter().cloned().collect::<Vec<_>>().join(", ")
            };
            return Err(format!(
                "--plugin-override {}=... but no file loads plugin '{}'. \
                 Plugins loaded by this project: {}.",
                r.name, r.name, loaded_list
            ));
        }
    }

    let mut map = std::collections::HashMap::with_capacity(parsed.len());
    for r in &parsed {
        map.insert(r.name.clone(), r.dir.clone());
    }
    clean_language_compiler::set_plugin_overrides(map);

    if !quiet {
        for r in &parsed {
            let version = r
                .version
                .as_deref()
                .map(|v| format!(" (v{})", v))
                .unwrap_or_default();
            println!(
                "Plugin override: {} → {}{}",
                r.name,
                r.dir.display(),
                version
            );
        }
    }

    Ok(())
}
