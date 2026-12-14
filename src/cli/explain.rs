//! `cln explain <CODE>`: describe an error code.

use crate::cli::output::OutputConfig;

pub(crate) fn handle_explain(
    code: &str,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    use clean_language_compiler::error::catalog;

    let Some(entry) = catalog::lookup(code) else {
        let known: Vec<&str> = catalog::all().iter().map(|e| e.code.as_str()).collect();
        let message = format!(
            "Unknown error code '{}'. Known codes: {}",
            code.trim(),
            known.join(", ")
        );
        if output_config.json_mode {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "success": false,
                    "code": code.trim().to_uppercase(),
                    "error": message,
                }))?
            );
        }
        return Err(message.into());
    };

    if output_config.json_mode {
        let json = serde_json::json!({
            "success": true,
            "code": entry.code,
            "name": entry.name,
            "family": entry.family,
            "category": entry.category,
            "severity": entry.severity,
            "phase": entry.phase,
            "summary": entry.summary,
            "title": entry.title,
            "details": entry.details,
        });
        println!("{}", serde_json::to_string_pretty(&json)?);
        return Ok(());
    }

    let bold = output_config.paint("\x1b[1m");
    let cyan = output_config.paint("\x1b[36m");
    let reset = output_config.paint("\x1b[0m");
    let title = entry.title.as_deref().unwrap_or(&entry.name);
    println!();
    let severity = if entry.severity.is_empty() {
        "retired".to_string()
    } else {
        entry.severity.to_lowercase()
    };
    println!("{bold}{}[{}]{reset}: {}", severity, entry.code, title);
    println!();
    println!("{cyan}Category:{reset} {}", entry.category);
    println!("{cyan}Name:{reset}     {}", entry.name);
    println!();
    println!("{}", entry.summary);
    if let Some(details) = &entry.details {
        if !details.is_empty() {
            println!();
            println!("{details}");
        }
    }
    println!();
    Ok(())
}
