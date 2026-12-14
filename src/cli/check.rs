//! `cln check`: type-check a file or project without building WASM.

use crate::cli::{
    inspect::read_source,
    lint::{contract5_lint_json, run_contract5_lint},
    output::OutputConfig,
    plugin_override::apply_plugin_overrides,
};

pub(crate) async fn handle_check(
    input: String,
    plugin_override: Vec<String>,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let source = read_source(&input)?;

    apply_plugin_overrides(
        &plugin_override,
        &[(input.clone(), source.clone())],
        !output_config.shows_progress(),
    )?;

    let start_time = std::time::Instant::now();

    match clean_language_compiler::type_check_with_external_plugins(&source, &input) {
        Ok(result) => {
            let duration = start_time.elapsed();

            if output_config.json_mode {
                let json = serde_json::json!({
                    "success": result.success,
                    "file": input,
                    "functions": result.function_count,
                    "types": result.type_count,
                    "duration_ms": duration.as_millis() as u64,
                    "diagnostics": result
                        .diagnostics
                        .iter()
                        .map(|w| output_config.diagnostic_to_json(w, "warning"))
                        .collect::<Vec<_>>(),
                    "lint": contract5_lint_json(&source, &input),
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json).unwrap_or_default()
                );
            } else if !output_config.quiet {
                for warning in &result.diagnostics {
                    if let Some(text) = clean_language_compiler::render_warning(warning) {
                        eprintln!("{text}");
                    }
                }
                let green = output_config.paint("\x1b[32m");
                let reset = output_config.paint("\x1b[0m");
                println!(
                    "{}OK{} {} ({} functions, {} types, {}ms)",
                    green,
                    reset,
                    input,
                    result.function_count,
                    result.type_count,
                    duration.as_millis()
                );
            }

            // Contract 5 Phase B: after typecheck succeeds, run the plugin
            // lint pass. Non-blocking per spec §5 — lint diagnostics are
            // printed but do not cause `handle_check` to fail. Under --json
            // they are part of the JSON document above.
            if !output_config.json_mode {
                run_contract5_lint(&source, &input);
            }
        }
        Err(errors) => {
            if output_config.json_mode {
                let diagnostics: Vec<serde_json::Value> = errors
                    .iter()
                    .map(|e| output_config.error_to_json(e))
                    .collect();
                let json = serde_json::json!({
                    "success": false,
                    "file": input,
                    "diagnostics": diagnostics,
                    "duration_ms": start_time.elapsed().as_millis() as u64,
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json).unwrap_or_default()
                );
            } else {
                output_config.report_errors(&errors, Some(&source));
            }
            return Err(format!(
                "Type check failed with {} error{}",
                errors.len(),
                if errors.len() == 1 { "" } else { "s" }
            )
            .into());
        }
    }

    Ok(())
}
