//! `cln debug`, `cln parse` and `cln ast-json`: look inside a source file.

use crate::cli::output::OutputConfig;
use clean_language_compiler::compile_with_file;
use clean_language_compiler::debug::DebugUtils;
use std::fs;

/// Read a source file, turning an I/O failure into a command error so the
/// CLI exits non-zero.
pub(crate) fn read_source(path: &str) -> Result<String, Box<dyn std::error::Error>> {
    fs::read_to_string(path).map_err(|e| format!("COM015: Failed to read '{}': {}", path, e).into())
}

/// Print the parsed AST of `source`, or report its parse errors.
fn print_parsed_ast(
    source: &str,
    input: &str,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    match clean_language_compiler::parse_to_ast(source, input) {
        Ok(ast) => {
            DebugUtils::print_ast(&ast);
            Ok(())
        }
        Err(errors) => {
            output_config.report_errors(&errors, Some(source));
            Err(format!("Parse failed with {} error(s)", errors.len()).into())
        }
    }
}

pub(crate) async fn handle_debug(
    input: String,
    show_ast: bool,
    check_style: bool,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    if output_config.shows_progress() {
        println!("🔍 Debugging Clean Language file: {input}\n");
    }

    let source = read_source(&input)?;

    if show_ast && !output_config.json_mode {
        print_parsed_ast(&source, &input, output_config)?;
    }

    let compile_result = compile_with_file(&source, &input);
    let style_issues = if check_style {
        DebugUtils::validate_style(&source)
    } else {
        Vec::new()
    };

    if output_config.json_mode {
        let mut json = serde_json::json!({
            "success": compile_result.is_ok(),
            "file": input,
            "diagnostics": match &compile_result {
                Ok(_) => Vec::new(),
                Err(errors) => errors.iter().map(|e| output_config.error_to_json(e)).collect(),
            },
        });
        if let Ok(wasm_binary) = &compile_result {
            json["wasm_size_bytes"] = serde_json::json!(wasm_binary.len());
        }
        if check_style {
            json["style_issues"] = serde_json::json!(style_issues);
        }
        if show_ast {
            // Parse errors are already in `diagnostics` from the compile.
            if let Ok(ast) = clean_language_compiler::parse_to_ast(&source, &input) {
                json["ast"] = serde_json::to_value(&ast).unwrap_or_default();
            }
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&json).unwrap_or_default()
        );
    } else {
        match &compile_result {
            Ok(wasm_binary) => {
                if output_config.shows_progress() {
                    println!(
                        "✅ Compilation successful: {} bytes of WASM generated",
                        wasm_binary.len()
                    );
                }
            }
            Err(errors) => {
                output_config.report_errors(errors, Some(&source));
            }
        }

        if check_style {
            // Style issues are the output asked for, so --quiet keeps them.
            if output_config.shows_progress() {
                println!("\n=== Style Validation ===");
                if style_issues.is_empty() {
                    println!("✅ No style issues found");
                } else {
                    println!("🎨 Style Issues Found:");
                }
            }
            for issue in &style_issues {
                println!("  {issue}");
            }
        }
    }

    match compile_result {
        Ok(_) => Ok(()),
        Err(errors) => Err(format!("Compilation failed with {} errors", errors.len()).into()),
    }
}

pub(crate) async fn handle_ast_json(
    input: String,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let source = read_source(&input)?;

    match clean_language_compiler::parse_to_ast(&source, &input) {
        Ok(ast) => {
            println!("{}", serde_json::to_string_pretty(&ast).unwrap_or_default());
        }
        Err(errors) => {
            output_config.report_errors(&errors, Some(&source));
            return Err(format!(
                "Parse failed with {} error{}",
                errors.len(),
                if errors.len() == 1 { "" } else { "s" }
            )
            .into());
        }
    }

    Ok(())
}

pub(crate) async fn handle_parse(
    input: String,
    show_tree: bool,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let source = read_source(&input)?;

    // Lexing and parsing only (stages 1-2): no type checking, no codegen.
    let parsed = clean_language_compiler::parse_to_ast(&source, &input);
    if output_config.json_mode {
        // The same shape as `check --json`: one object, success or not.
        let json = match &parsed {
            Ok(ast) => {
                let mut json = serde_json::json!({
                    "success": true,
                    "file": input,
                    "imports": ast.imports.len(),
                    "functions": ast.functions.len(),
                    "classes": ast.classes.len(),
                    "start": ast.start_function.is_some(),
                    "diagnostics": [],
                });
                if show_tree {
                    json["ast"] = serde_json::to_value(ast)?;
                }
                json
            }
            Err(errors) => serde_json::json!({
                "success": false,
                "file": input,
                "diagnostics": errors
                    .iter()
                    .map(|e| output_config.error_to_json(e))
                    .collect::<Vec<_>>(),
            }),
        };
        println!("{}", serde_json::to_string_pretty(&json)?);
    }
    let ast = match parsed {
        Ok(ast) => ast,
        Err(errors) => {
            if !output_config.json_mode {
                output_config.report_errors(&errors, Some(&source));
            }
            return Err(format!(
                "Parsing failed with {} error{}",
                errors.len(),
                if errors.len() == 1 { "" } else { "s" }
            )
            .into());
        }
    };

    if show_tree && !output_config.json_mode {
        DebugUtils::print_ast(&ast);
    }
    if output_config.shows_progress() {
        println!(
            "Parsed {input}: {} imports, {} functions, {} classes{}",
            ast.imports.len(),
            ast.functions.len(),
            ast.classes.len(),
            if ast.start_function.is_some() {
                ", start block"
            } else {
                ""
            }
        );
    }
    Ok(())
}
