//! `cln lint`.

use crate::cli::{output::OutputConfig, plugin_override::apply_plugin_overrides};
use clean_language_compiler::compile_with_file;
use clean_language_compiler::debug::DebugUtils;
use std::fs;
use std::path::Path;

pub(crate) async fn handle_lint(
    input: String,
    errors_only: bool,
    plugin_override: Vec<String>,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let progress = output_config.shows_progress();
    if progress {
        println!("🧹 Linting: {input}");
    }

    let path = Path::new(&input);
    let files_to_lint = if path.is_file() {
        vec![input.clone()]
    } else if path.is_dir() {
        let mut clean_files = Vec::new();
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                if let Some(ext) = entry.path().extension() {
                    if ext == "cln" {
                        if let Some(path_str) = entry.path().to_str() {
                            clean_files.push(path_str.to_string());
                        }
                    }
                }
            }
        }
        clean_files.sort();
        clean_files
    } else {
        return Err(format!("'{input}' is not a valid file or directory").into());
    };

    if files_to_lint.is_empty() {
        if output_config.json_mode {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "success": true,
                    "files": [],
                }))
                .unwrap_or_default()
            );
        } else if progress {
            println!("No Clean Language files found to lint");
        }
        return Ok(());
    }

    // Read every file up-front so --plugin-override validation sees the union
    // of `plugins:` blocks across the whole lint set. A read error here is
    // treated as an empty source for override matching — the individual file
    // lint step below will surface the read error with its own message.
    if !plugin_override.is_empty() {
        let sources: Vec<(String, String)> = files_to_lint
            .iter()
            .map(|f| {
                let src = fs::read_to_string(f).unwrap_or_default();
                (f.clone(), src)
            })
            .collect();
        apply_plugin_overrides(&plugin_override, &sources, !progress)?;
    } else {
        clean_language_compiler::set_plugin_overrides(std::collections::HashMap::new());
    }

    let mut total_errors = 0;
    let mut unreadable_files = 0;
    let mut json_files: Vec<serde_json::Value> = Vec::new();

    for file_path in &files_to_lint {
        if progress {
            println!("\n📄 Linting: {file_path}");
        }

        let source = match fs::read_to_string(file_path) {
            Ok(content) => content,
            Err(e) => {
                unreadable_files += 1;
                if output_config.json_mode {
                    json_files.push(serde_json::json!({
                        "file": file_path,
                        "error": format!("cannot read '{file_path}': {e}"),
                    }));
                } else {
                    eprintln!("  ❌ Error reading file: {e}");
                }
                continue;
            }
        };

        // Use 7-stage pipeline for linting
        let diagnostics = match compile_with_file(&source, file_path) {
            Ok(_) => {
                if progress {
                    println!("  ✅ No compilation errors found");
                }
                Vec::new()
            }
            Err(errors) => {
                total_errors += errors.len();
                if output_config.json_mode {
                    errors
                        .iter()
                        .map(|e| output_config.error_to_json(e))
                        .collect()
                } else {
                    output_config.report_errors(&errors, Some(&source));
                    Vec::new()
                }
            }
        };

        let style_issues = if errors_only {
            Vec::new()
        } else {
            DebugUtils::validate_style(&source)
        };

        // Contract 5 Phase B: run the plugin lint pass on this file.
        // Non-blocking per spec §5.
        if output_config.json_mode {
            json_files.push(serde_json::json!({
                "file": file_path,
                "diagnostics": diagnostics,
                "style_issues": style_issues,
                "lint": contract5_lint_json(&source, file_path),
            }));
        } else {
            for issue in &style_issues {
                println!("  ⚠️  {issue}");
            }
            run_contract5_lint(&source, file_path);
        }
    }

    if output_config.json_mode {
        let json = serde_json::json!({
            "success": total_errors == 0 && unreadable_files == 0,
            "files_checked": files_to_lint.len(),
            "compilation_errors": total_errors,
            "files": json_files,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&json).unwrap_or_default()
        );
    } else if progress {
        println!("\n=== Lint Summary ===");
        println!("Files checked: {}", files_to_lint.len());
        println!("Compilation errors: {total_errors}");
    }

    if unreadable_files > 0 {
        return Err(format!("{unreadable_files} file(s) could not be read").into());
    }
    if total_errors > 0 {
        return Err(format!("Lint found {total_errors} compilation error(s)").into());
    }
    Ok(())
}

/// The Contract 5 Phase B plugin lint results for `--json` output: the
/// same diagnostics [`run_contract5_lint`] prints, one JSON object each.
pub(crate) fn contract5_lint_json(source: &str, file_path: &str) -> Vec<serde_json::Value> {
    use clean_language_compiler::plugins::lint::{LintSeverity, PluginLintReport};

    let compiler_entry = |code: &str, plugin: Option<&str>, message: String| {
        serde_json::json!({
            "source": "compiler",
            "severity": "warning",
            "code": code,
            "plugin": plugin,
            "message": message,
        })
    };

    let reports = match clean_language_compiler::lint_source(source, file_path, "warning") {
        Ok(reports) => reports,
        Err(errors) => {
            return errors
                .iter()
                .map(|e| {
                    compiler_entry(
                        "LINT001",
                        None,
                        format!("plugin-lint pass could not run: {}", e.message()),
                    )
                })
                .collect();
        }
    };

    let mut entries = Vec::new();
    for report in &reports {
        match report {
            PluginLintReport::Ok {
                plugin_name,
                diagnostics,
                invalid_summary,
                raw_json: _,
            } => {
                for d in diagnostics {
                    entries.push(serde_json::json!({
                        "source": plugin_name,
                        "severity": match d.severity {
                            LintSeverity::Error => "error",
                            LintSeverity::Warning => "warning",
                            LintSeverity::Info => "info",
                        },
                        "code": d.code,
                        "file": d.location.file,
                        "line": d.location.line,
                        "column": d.location.column,
                        "message": d.message,
                        "hint": d.hint,
                    }));
                }
                for reason in invalid_summary {
                    entries.push(compiler_entry(
                        "LINT002",
                        Some(plugin_name),
                        format!("diagnostic entry dropped during parsing: {reason}"),
                    ));
                }
            }
            PluginLintReport::Failed {
                plugin_name,
                message,
            } => entries.push(compiler_entry("LINT001", Some(plugin_name), message.clone())),
            PluginLintReport::CodeCollision {
                plugin_name,
                conflicting_code,
                first_seen_from,
            } => entries.push(compiler_entry(
                "LINT003",
                Some(plugin_name),
                format!(
                    "diagnostic code `{conflicting_code}` already claimed by plugin `{first_seen_from}`"
                ),
            )),
        }
    }
    entries
}

/// Contract 5 Phase B lint pass.
///
/// Called from `handle_lint` and (after a successful typecheck) from
/// `handle_check`. Renders structured diagnostics from every participating
/// plugin, plus any LINT001/LINT002/LINT003 diagnostics that arose during
/// the pass. Non-blocking per spec §5 — no matter what plugins report,
/// this function does not fail the caller.
pub(crate) fn run_contract5_lint(source: &str, file_path: &str) {
    use clean_language_compiler::plugins::lint::{LintSeverity, PluginLintReport};

    // Phase B default: config_level = "warning". A `--lint-level` flag
    // that surfaces the choice on the CLI is a Phase D+ addition.
    match clean_language_compiler::lint_source(source, file_path, "warning") {
        Ok(reports) if reports.is_empty() => {
            // No plugins declared, or none had a lint hook — silent success.
        }
        Ok(reports) => {
            for report in &reports {
                match report {
                    PluginLintReport::Ok {
                        plugin_name,
                        diagnostics,
                        invalid_summary,
                        raw_json: _,
                    } => {
                        for d in diagnostics {
                            render_lint_diagnostic(plugin_name, d);
                        }
                        if !invalid_summary.is_empty() {
                            // LINT002 per spec §5: some entries were dropped
                            // during parsing. Render as one warning-level line
                            // per dropped entry so plugin authors can see what
                            // was wrong.
                            eprintln!(
                                "[LINT002] {}: {} diagnostic entr{} dropped during parsing",
                                plugin_name,
                                invalid_summary.len(),
                                if invalid_summary.len() == 1 {
                                    "y"
                                } else {
                                    "ies"
                                }
                            );
                            for reason in invalid_summary {
                                eprintln!("    · {}", reason);
                            }
                        }
                    }
                    PluginLintReport::Failed {
                        plugin_name,
                        message,
                    } => {
                        eprintln!("[LINT001] {}: {}", plugin_name, message);
                    }
                    PluginLintReport::CodeCollision {
                        plugin_name,
                        conflicting_code,
                        first_seen_from,
                    } => {
                        // LINT003 per spec §5: emitted against the SECOND
                        // plugin only. The first plugin's diagnostic is
                        // still rendered normally above.
                        eprintln!(
                            "[LINT003] {}: diagnostic code `{}` already claimed by plugin `{}`",
                            plugin_name, conflicting_code, first_seen_from
                        );
                    }
                }
            }
        }
        Err(errors) => {
            // Plugin loader / parser failed — surface as LINT001 so callers
            // see a plugin-scoped message. The primary compile/check pass
            // above has already surfaced typecheck errors on the same source.
            for e in &errors {
                eprintln!("[LINT001] plugin-lint pass could not run: {}", e.message());
            }
        }
    }

    // Local helper — kept inside run_contract5_lint so the LintSeverity
    // import stays scoped. Renders in a compiler-diagnostic-alike format:
    //   [SOURCE][CODE] file:line:col — message
    //       hint: <optional hint>
    // Errors go to stderr; warnings and info to stdout so the CLI is
    // pipe-friendly for the common "run and grep errors" pattern.
    fn render_lint_diagnostic(
        source: &str,
        d: &clean_language_compiler::plugins::lint::LintDiagnostic,
    ) {
        let severity = match d.severity {
            LintSeverity::Error => "error",
            LintSeverity::Warning => "warning",
            LintSeverity::Info => "info",
        };
        // Format: `[plugin][severity][CODE] file:line:col — message`
        let line = format!(
            "[{}][{}][{}] {}:{}:{} — {}",
            source,
            severity,
            d.code,
            d.location.file,
            d.location.line,
            d.location.column,
            d.message
        );
        match d.severity {
            LintSeverity::Error => eprintln!("{}", line),
            _ => println!("{}", line),
        }
        if let Some(hint) = &d.hint {
            match d.severity {
                LintSeverity::Error => eprintln!("    hint: {}", hint),
                _ => println!("    hint: {}", hint),
            }
        }
    }
}
