//! `cln test`: build files with their `tests:` blocks and run them.

use crate::cli::{output::OutputConfig, tools::find_wasmtime_runner};
use std::fs;
use std::path::Path;

/// Add the `.cln` test files `arg` names to `out`: the file itself, or the
/// `.cln` files directly inside a directory (sorted).
fn collect_test_files(arg: &str, out: &mut Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    let p = Path::new(arg);
    if p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("cln") {
        out.push(arg.to_string());
    } else if p.is_dir() {
        let mut found: Vec<String> = fs::read_dir(p)?
            .flatten()
            .map(|entry| entry.path())
            .filter(|ep| ep.is_file() && ep.extension().and_then(|s| s.to_str()) == Some("cln"))
            .filter_map(|ep| ep.to_str().map(str::to_string))
            .collect();
        found.sort();
        out.extend(found);
    } else if !p.exists() {
        return Err(format!("'{arg}' does not exist").into());
    } else {
        return Err(format!("'{arg}' is not a .cln file or a directory").into());
    }
    Ok(())
}

/// Split `cln test` arguments into test files and the optional name filter
/// (TST-05): a last positional argument that is neither a `.cln` file nor a
/// directory is the filter.
fn split_test_arguments(
    files: &[String],
    dirs: &[String],
) -> Result<(Vec<String>, Option<String>), Box<dyn std::error::Error>> {
    let mut paths: Vec<&String> = files.iter().collect();
    let filter = match paths.last() {
        Some(last) if paths.len() > 1 || !dirs.is_empty() => {
            let path = Path::new(last.as_str());
            let is_test_path = path.is_dir()
                || (path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("cln"));
            if is_test_path || last.ends_with(".cln") {
                None
            } else {
                paths.pop().cloned()
            }
        }
        _ => None,
    };
    let mut cln_files: Vec<String> = Vec::new();
    for arg in paths.into_iter().chain(dirs.iter()) {
        collect_test_files(arg, &mut cln_files)?;
    }
    Ok((cln_files, filter))
}

/// Whether a test build exports any test (`_test:<n>:<name>`).
fn exports_tests(wasm: &[u8]) -> bool {
    wasmparser::Parser::new(0)
        .parse_all(wasm)
        .filter_map(Result::ok)
        .any(|payload| match payload {
            wasmparser::Payload::ExportSection(exports) => exports
                .into_iter()
                .filter_map(Result::ok)
                .any(|export| export.name.starts_with("_test:")),
            _ => false,
        })
}

/// `cln test <FILE|DIR>... [<filter>]` (testing.md "Test Execution"): build
/// each file with its `tests:` block (TST-03) and run its tests, one line
/// per test and a `Test Results:` line per file (TST-06); `start:` does not
/// run (TST-08).
pub(crate) async fn handle_test(
    dirs: Vec<String>,
    files: Vec<String>,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let (cln_files, filter) = split_test_arguments(&files, &dirs)?;

    if cln_files.is_empty() {
        return Err("no test files given. Usage: cln test <FILE.cln|DIR>... [<filter>]".into());
    }

    // Only wasmtime_runner runs a test build, so there is no fallback to
    // another runner: a run that cannot see failures must not pass.
    let runner = find_wasmtime_runner()?;

    // Under --quiet and --json the runner's output is captured: --quiet shows
    // it only for files that failed, --json reports it in the summary.
    let capture = !output_config.shows_progress();

    // Compiled test modules live in a private directory removed on return.
    let work_dir = tempfile::Builder::new().prefix("cln-test-").tempdir()?;
    let mut any_failed = false;
    let mut json_results: Vec<serde_json::Value> = Vec::new();
    for (index, cln_path) in cln_files.iter().enumerate() {
        if output_config.shows_progress() {
            if index > 0 {
                println!();
            }
            println!("Running tests for {cln_path}...");
            println!();
        }
        let source = match fs::read_to_string(cln_path) {
            Ok(s) => s,
            Err(e) => {
                any_failed = true;
                if output_config.json_mode {
                    json_results.push(serde_json::json!({
                        "file": cln_path,
                        "passed": false,
                        "error": format!("cannot read '{cln_path}': {e}"),
                    }));
                } else {
                    eprintln!("  Cannot read '{cln_path}': {e}");
                }
                continue;
            }
        };

        let compiled = clean_language_compiler::with_tests(|| {
            clean_language_compiler::compile_with_file(&source, cln_path)
        });
        let wasm_binary = match compiled {
            Ok(b) => b,
            Err(errors) => {
                any_failed = true;
                if output_config.json_mode {
                    json_results.push(serde_json::json!({
                        "file": cln_path,
                        "passed": false,
                        "diagnostics": errors
                            .iter()
                            .map(|e| output_config.error_to_json(e))
                            .collect::<Vec<_>>(),
                    }));
                } else {
                    output_config.report_errors(&errors, Some(&source));
                }
                continue;
            }
        };

        // A file without tests is reported, not failed or run.
        if !exports_tests(&wasm_binary) {
            if output_config.json_mode {
                json_results.push(serde_json::json!({
                    "file": cln_path,
                    "passed": true,
                    "output": ["no tests found"],
                }));
            } else if output_config.shows_progress() {
                println!("no tests found");
            }
            continue;
        }

        let temp_wasm = work_dir.path().join(format!("test_{index}.wasm"));
        fs::write(&temp_wasm, &wasm_binary)?;
        let mut command = std::process::Command::new(&runner);
        command.arg("--tests");
        if let Some(filter) = &filter {
            command.arg("--filter").arg(filter);
        }
        command.arg(&temp_wasm);
        let launch_error = |e: std::io::Error| {
            format!(
                "Failed to launch wasmtime_runner '{}': {e}",
                runner.display()
            )
        };

        if !capture {
            let status = command.status().map_err(launch_error)?;
            any_failed |= !status.success();
            continue;
        }

        let output = command.output().map_err(launch_error)?;
        let passed = output.status.success();
        any_failed |= !passed;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output_config.json_mode {
            let mut entry = serde_json::json!({
                "file": cln_path,
                "passed": passed,
                "output": stdout.lines().collect::<Vec<_>>(),
            });
            if !passed && !stderr.trim().is_empty() {
                entry["error"] = serde_json::json!(stderr.trim_end());
            }
            json_results.push(entry);
        } else if !passed {
            eprintln!("Tests failed in: {cln_path}");
            print!("{stdout}");
            eprint!("{stderr}");
        }
    }

    if output_config.json_mode {
        let summary = serde_json::json!({
            "success": !any_failed,
            "files": json_results,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        );
    }

    if any_failed {
        Err("One or more test files had failures".into())
    } else {
        Ok(())
    }
}
