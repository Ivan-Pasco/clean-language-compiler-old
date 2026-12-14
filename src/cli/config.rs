//! `cln config` and `cln mcp-config`.

use crate::cli::{args::ConfigCommands, output::OutputConfig};

pub(crate) fn handle_mcp_config(format: &str) -> Result<(), Box<dyn std::error::Error>> {
    // Find the cln binary path
    let cln_path = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "cln".to_string());

    match format {
        "claude-desktop" | "claude" => {
            let config = serde_json::json!({
                "mcpServers": {
                    "clean-language": {
                        "command": cln_path,
                        "args": ["mcp-server"]
                    }
                }
            });
            println!("{}", serde_json::to_string_pretty(&config)?);
            eprintln!();
            eprintln!("Add the JSON above to your claude_desktop_config.json file.");
            eprintln!("Location: ~/Library/Application Support/Claude/claude_desktop_config.json");
        }
        "vscode" | "cursor" => {
            let config = serde_json::json!({
                "mcp": {
                    "servers": {
                        "clean-language": {
                            "command": cln_path,
                            "args": ["mcp-server"]
                        }
                    }
                }
            });
            println!("{}", serde_json::to_string_pretty(&config)?);
            eprintln!();
            eprintln!(
                "Add the JSON above to your VS Code/Cursor settings.json or .vscode/mcp.json"
            );
        }
        "claude-code" => {
            let config = serde_json::json!({
                "mcpServers": {
                    "clean-language": {
                        "command": cln_path,
                        "args": ["mcp-server"]
                    }
                }
            });
            println!("{}", serde_json::to_string_pretty(&config)?);
            eprintln!();
            eprintln!(
                "Add the JSON above to your .claude/settings.json or project .mcp.json file."
            );
        }
        _ => {
            // Generic format with full instructions
            let config = serde_json::json!({
                "server": {
                    "name": "clean-language",
                    "command": cln_path,
                    "args": ["mcp-server"],
                    "transport": "stdio"
                },
                "instructions": {
                    "step_1": "Start the MCP server: cln mcp-server",
                    "step_2": "The server reads JSON-RPC from stdin, writes to stdout",
                    "step_3": "First call: tools/call get_quick_reference to learn the language",
                    "step_4": "Use 'check' for fast type-checking, 'compile' for WASM output"
                },
                "available_tools": [
                    "get_quick_reference", "check", "compile", "parse",
                    "diagnostics", "explain_error", "list_functions",
                    "list_types", "list_builtins", "get_specification",
                    "list_error_codes", "list_plugins"
                ]
            });
            println!("{}", serde_json::to_string_pretty(&config)?);
            eprintln!();
            eprintln!("Formats: cln mcp-config --format claude-desktop|vscode|claude-code|generic");
        }
    }

    Ok(())
}

// ============================================================================
// Config, dev-queue and report command handlers
// ============================================================================

pub(crate) fn handle_config(
    cmd: ConfigCommands,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    use clean_language_compiler::telemetry::TelemetryConfig;

    // Keys and values are restricted by clap (`telemetry`, `on`/`off`).
    match cmd {
        ConfigCommands::Get { .. } => {
            let config = TelemetryConfig::load();
            if output_config.json_mode {
                println!("{}", serde_json::json!({ "telemetry": config.enabled }));
            } else {
                println!("Telemetry: {}", if config.enabled { "on" } else { "off" });
                println!(
                    "When on, a failed compile caused by a toolchain bug is recorded in the local dev queue or answered with the GitHub issue command to report it. Nothing is sent over the network."
                );
            }
        }
        ConfigCommands::Set { value, .. } => {
            let mut config = TelemetryConfig::load();
            config.enabled = value == "on";
            config.save()?;
            if output_config.shows_progress() {
                println!(
                    "Telemetry {}",
                    if config.enabled {
                        "enabled"
                    } else {
                        "disabled"
                    }
                );
            }
        }
    }
    Ok(())
}
