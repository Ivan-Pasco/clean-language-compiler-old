//! `cln serve` and `cln watch`.

use crate::cli::{
    compile::{handle_compile, CompileRequest},
    output::OutputConfig,
    tools::find_clean_server,
};
use std::io::IsTerminal;

pub(crate) async fn handle_serve(
    input: String,
    port: u16,
    host: String,
    debug: bool,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let green = output_config.paint("\x1b[32m");
    let cyan = output_config.paint("\x1b[36m");
    let reset = output_config.paint("\x1b[0m");

    // Locate the server before compiling so a missing install fails fast.
    let server_path = find_clean_server()?;

    // Step 1: Compile into a private build directory. It holds the WASM, the
    // build manifest and any plugin artifacts, and is removed when this
    // function returns on every path (success, compile failure, server exit).
    let build_dir = tempfile::Builder::new().prefix("cln-serve-").tempdir()?;
    let wasm_output = build_dir.path().join("app.wasm");

    if output_config.shows_progress() {
        println!("{}Compiling{} {} to WASM...", cyan, reset, input);
    }

    // Compile for the server target (plugins load from the source's `plugins:` block)
    handle_compile(
        CompileRequest {
            input,
            output: wasm_output.to_string_lossy().into_owned(),
            opt_level: 2,
            target: "server".to_string(),
            memory_tier: None,
            release: false,
            emit_heap_probes: false,
            emit_bridge_probes: false,
            plugin_override: Vec::new(),
        },
        output_config,
    )
    .await?;

    if output_config.shows_progress() {
        println!(
            "{}Starting server{} on http://{}:{}",
            green, reset, host, port
        );
    }

    // Step 2: Run clean-server with the compiled WASM
    let mut cmd = std::process::Command::new(&server_path);
    cmd.arg(&wasm_output)
        .arg("--port")
        .arg(port.to_string())
        .arg("--host")
        .arg(&host);

    if debug {
        cmd.arg("--verbose");
    }

    let status = cmd
        .status()
        .map_err(|e| format!("Failed to launch {}: {}", server_path.display(), e))?;
    if !status.success() {
        return Err(format!("Server exited with status: {}", status).into());
    }

    Ok(())
}

pub(crate) async fn handle_watch(
    path: String,
    json_stream: bool,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
    use std::sync::mpsc;

    let watch_path = std::path::Path::new(&path);
    if !watch_path.exists() {
        return Err(format!("Path does not exist: {}", path).into());
    }

    if !json_stream && !output_config.quiet {
        eprintln!("Watching {} for .cln file changes...", path);
        eprintln!("Press Ctrl+C to stop.");
    }

    let (tx, rx) = mpsc::channel::<notify::Result<Event>>();

    let mut watcher = RecommendedWatcher::new(tx, Config::default())?;
    watcher.watch(watch_path.as_ref(), RecursiveMode::Recursive)?;

    // Type-check a single .cln file and output result
    let check_file = |file_path: &std::path::Path| {
        let file_str = file_path.to_string_lossy().to_string();
        let source = match std::fs::read_to_string(file_path) {
            Ok(s) => s,
            Err(e) => {
                if json_stream {
                    println!(
                        "{}",
                        serde_json::json!({
                            "event": "error",
                            "file": file_str,
                            "message": format!("Failed to read: {}", e)
                        })
                    );
                } else {
                    eprintln!("Error reading {}: {}", file_str, e);
                }
                return;
            }
        };

        let start = std::time::Instant::now();
        match clean_language_compiler::type_check_with_external_plugins(&source, &file_str) {
            Ok(result) => {
                let duration_ms = start.elapsed().as_millis() as u64;
                if json_stream {
                    println!(
                        "{}",
                        serde_json::json!({
                            "event": "check",
                            "file": file_str,
                            "success": true,
                            "functions": result.function_count,
                            "types": result.type_count,
                            "duration_ms": duration_ms,
                            "diagnostics": result
                                .diagnostics
                                .iter()
                                .map(|w| output_config.diagnostic_to_json(w, "warning"))
                                .collect::<Vec<_>>()
                        })
                    );
                } else if !output_config.quiet {
                    for warning in &result.diagnostics {
                        if let Some(text) = clean_language_compiler::render_warning(warning) {
                            eprintln!("{text}");
                        }
                    }
                    // This status line goes to stderr, so color only a terminal there.
                    let (green, reset) =
                        if output_config.colors_allowed && std::io::stderr().is_terminal() {
                            ("\x1b[32m", "\x1b[0m")
                        } else {
                            ("", "")
                        };
                    eprintln!("{}OK{} {} ({}ms)", green, reset, file_str, duration_ms);
                }
            }
            Err(errors) => {
                let duration_ms = start.elapsed().as_millis() as u64;
                if json_stream {
                    let diagnostics: Vec<serde_json::Value> = errors
                        .iter()
                        .map(|e| output_config.error_to_json(e))
                        .collect();
                    println!(
                        "{}",
                        serde_json::json!({
                            "event": "check",
                            "file": file_str,
                            "success": false,
                            "duration_ms": duration_ms,
                            "diagnostics": diagnostics
                        })
                    );
                } else {
                    output_config.report_errors(&errors, Some(&source));
                }
            }
        }
    };

    // One save sends several file events (write, metadata, rename, ...).
    // The events of one burst are grouped: after the first, events keep
    // being collected until none arrives for a short pause, then each
    // changed file is checked once.
    const QUIET: std::time::Duration = std::time::Duration::from_millis(150);
    let changed_cln = |event: &notify::Event| -> Vec<std::path::PathBuf> {
        if matches!(event.kind, EventKind::Modify(_) | EventKind::Create(_)) {
            event
                .paths
                .iter()
                .filter(|p| p.extension().is_some_and(|ext| ext == "cln"))
                .cloned()
                .collect()
        } else {
            Vec::new()
        }
    };
    let report_watch_error = |e: &notify::Error| {
        if json_stream {
            println!(
                "{}",
                serde_json::json!({
                    "event": "error",
                    "message": format!("Watch error: {}", e)
                })
            );
        } else {
            eprintln!("Watch error: {}", e);
        }
    };
    loop {
        match rx.recv() {
            Ok(Ok(event)) => {
                let mut burst: Vec<std::path::PathBuf> = Vec::new();
                let mut add = |paths: Vec<std::path::PathBuf>| {
                    for path in paths {
                        if !burst.contains(&path) {
                            burst.push(path);
                        }
                    }
                };
                add(changed_cln(&event));
                while let Ok(next) = rx.recv_timeout(QUIET) {
                    match next {
                        Ok(event) => add(changed_cln(&event)),
                        Err(e) => report_watch_error(&e),
                    }
                }
                for path in &burst {
                    check_file(path);
                }
            }
            Ok(Err(e)) => report_watch_error(&e),
            Err(e) => {
                return Err(format!("Channel error: {}", e).into());
            }
        }
    }
}
