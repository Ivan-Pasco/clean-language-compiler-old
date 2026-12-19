//! `cln run`: compile and execute a file.

use crate::cli::{inspect::read_source, output::OutputConfig, tools::execute_via_clean_runner};
use clean_language_compiler::compile_with_file;
use std::fs;
use std::path::Path;

pub(crate) async fn handle_run(
    input: String,
    debug: bool,
    words: Vec<String>,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    if !Path::new(&input).exists() {
        return Err(format!("File '{input}' not found").into());
    }

    let input_path = Path::new(&input);
    match input_path.extension().and_then(|s| s.to_str()) {
        Some("cln") => {
            if output_config.shows_progress() {
                println!("🔧 Compiling Clean Language file: {input}");
            }

            let source = read_source(&input)?;
            if debug {
                eprintln!("[debug] source: {input} ({} bytes)", source.len());
            }
            let wasm_binary = match compile_with_file(&source, &input) {
                Ok(binary) => binary,
                Err(compile_errors) => {
                    output_config.report_errors(&compile_errors, Some(&source));
                    return Err(
                        format!("Compilation failed with {} errors", compile_errors.len()).into(),
                    );
                }
            };
            if debug {
                eprintln!("[debug] compiled: {} bytes of WASM", wasm_binary.len());
            }

            // Hand the module to clean-runner from a private directory that
            // is removed when this function returns.
            let work_dir = tempfile::Builder::new().prefix("cln-run-").tempdir()?;
            let temp_wasm = work_dir.path().join("app.wasm");
            fs::write(&temp_wasm, &wasm_binary)?;
            if output_config.shows_progress() {
                println!("🚀 Running compiled WebAssembly...");
            }
            execute_via_clean_runner(&temp_wasm.to_string_lossy(), &words, debug)
        }
        Some("wasm") => {
            if debug {
                eprintln!("[debug] module: {input}");
            }
            execute_via_clean_runner(&input, &words, debug)
        }
        Some(ext) => Err(format!(
            "Unsupported file extension '.{ext}'. Supported formats: .cln (Clean Language source), .wasm (WebAssembly binary)"
        )
        .into()),
        None => Err(
            "File has no extension. Supported formats: .cln (Clean Language source), .wasm (WebAssembly binary)"
                .into(),
        ),
    }
}
