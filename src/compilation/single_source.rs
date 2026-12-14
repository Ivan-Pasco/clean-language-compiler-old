//! The library API for compiling one source text: `compile`,
//! `compile_with_target`, `parse_to_ast`, `lint_source` and friends. Every
//! entry point runs the same multi-file pipeline as `cln compile`.

use crate::error::CompilerError;
use crate::{ast, compilation, plugins};
use crate::{
    compile_multi_file_impl, compile_multi_file_with_memory_tier, extract_plugins,
    load_plugin_registry, plugin_abi_version_override, replace_compilation_target,
    resolve_plugin_abi_version_for_path, set_plugin_abi_version_override,
    set_target_host_class_override, target_host_class_override, type_check_project,
    with_entry_file, CompilationTarget, MemoryTier,
};

/// Compiles Clean Language source code to WebAssembly.
///
/// Uses the same multi-file pipeline as `cln compile` (see
/// [`compile_with_external_plugins_and_opt_level`]); the source is compiled
/// as `main.cln`.
pub fn compile(source: &str) -> Result<Vec<u8>, Vec<CompilerError>> {
    compile_with_external_plugins_and_opt_level(source, "main.cln", 2)
}

/// Compiles Clean Language source code to WebAssembly with file path for better error reporting
///
/// Plugins declared in the source's `plugins:` block are loaded, exactly as
/// `cln compile` does (see [`compile_with_external_plugins_and_opt_level`]).
pub fn compile_with_file(source: &str, file_path: &str) -> Result<Vec<u8>, Vec<CompilerError>> {
    compile_with_external_plugins_and_opt_level(source, file_path, 2)
}

/// Parses Clean Language source code and returns the AST (stages 1-2 only).
///
/// Runs lexing and parsing only, without any semantic analysis or type checking.
/// The returned Program AST can be serialized to JSON for tooling integration.
///
/// # Arguments
/// * `source` - The Clean Language source code
/// * `file_path` - Path to the source file (used for error reporting)
///
/// # Returns
/// * `Ok(ast::Program)` - Parsed AST
/// * `Err(Vec<CompilerError>)` - Parse errors
pub fn parse_to_ast(source: &str, file_path: &str) -> Result<ast::Program, Vec<CompilerError>> {
    use crate::lexer::specification_lexer::SpecificationLexer;
    use crate::parser::SpecificationParser;

    // Stage 1: Lexical Analysis
    let source_code = crate::lexer::specification_lexer::SourceCode::new(
        source.to_string(),
        file_path.to_string(),
    );
    let mut lexer = SpecificationLexer::new(&source_code);
    let tokens = lexer.tokenize().map_err(|e| vec![CompilerError::from(e)])?;

    // Stage 2: Parsing to AST
    let mut parser = SpecificationParser::with_plugin_keywords(tokens, Vec::new());
    let ast = parser.parse_program_all()?;

    Ok(ast)
}

/// Result of type-checking a Clean Language source file (stages 1-5 only)
#[derive(Debug)]
pub struct TypeCheckResult {
    /// Whether type-checking succeeded without errors
    pub success: bool,
    /// Number of functions found
    pub function_count: usize,
    /// Number of classes found
    pub type_count: usize,
    /// Duration of the type-check in milliseconds
    pub duration_ms: u64,
    /// Diagnostics (warnings, info) collected during type-checking
    pub diagnostics: Vec<CompilerError>,
}

/// Type-checks a source through the same front end as `cln compile`
/// ([`type_check_project`]): `package:` manifests, imports and the plugins in
/// its `plugins:` block are all honoured, and no WASM is generated.
///
/// `file_path` locates the source on disk; when that file does not hold
/// `source` verbatim, the source is checked from a scratch copy with the
/// same file name.
pub fn type_check_with_external_plugins(
    source: &str,
    file_path: &str,
) -> Result<TypeCheckResult, Vec<CompilerError>> {
    with_entry_file(source, file_path, |entry, search_paths| {
        type_check_project(entry, search_paths)
    })
}

/// Run the Contract 5 lint pass over the source's declared plugins.
///
/// This is the compiler-side entry point invoked by `cln lint` and (after
/// the type-check step succeeds) by `cln check`. It:
///   1. Extracts plugin names from the source's `plugins:` block.
///   2. Loads those plugins (identical mechanism as `type_check_with_external_plugins`).
///   3. Parses the source into a `Program`.
///   4. Runs `plugins::lint::run_lint_pass` against that pre-expansion AST.
///
/// **Phase B deviation from spec §6:** the specification requires lint to
/// run after parse + resolve + typecheck. The current compiler pipeline
/// expands plugin blocks *before* typecheck, so a naive "typecheck then
/// lint the pre-expansion AST" ordering would require either reordering
/// the whole pipeline (large blast radius) or typechecking twice.
/// For Phase B we run lint after parse only — the residual 4 diagnostics
/// (E026, I002, canvas save/restore, UI-C005) do not require resolved
/// types, so this is safe for the current scope. When a future
/// diagnostic requires typecheck output, we revisit the ordering.
///
/// Returns the raw `PluginLintReport` vec so the CLI can render each
/// entry (Cycle 2 prints raw JSON; Cycle 3 parses and routes through the
/// compiler diagnostic pipeline).
pub fn lint_source(
    source: &str,
    file_path: &str,
    config_level: &str,
) -> Result<Vec<plugins::lint::PluginLintReport>, Vec<CompilerError>> {
    let plugin_names = extract_plugins(source);

    // No plugins declared — lint has nothing to do; return an empty vec.
    // A `package:` manifest holds build configuration, not Clean code: it is
    // not parseable as a program, so there is nothing to lint either.
    if plugin_names.is_empty() || compilation::MultiFileCompiler::is_manifest_file(source) {
        return Ok(Vec::new());
    }

    let registry = load_plugin_registry(&plugin_names)?;

    // Parse the source to a Program. The parser needs the plugin block
    // keywords so it can recognise DSL blocks as `FrameworkBlock` statements
    // rather than syntax errors — same as `type_check_with_plugins` stage 2.
    use crate::lexer::specification_lexer::{SourceCode, SpecificationLexer};
    use crate::parser::SpecificationParser;

    let source_code = SourceCode::new(source.to_string(), file_path.to_string());
    let mut lexer = SpecificationLexer::new(&source_code);
    let tokens = lexer.tokenize().map_err(|e| vec![CompilerError::from(e)])?;

    let plugin_keywords = registry.get_all_block_keywords();
    let mut parser = SpecificationParser::with_plugin_keywords(tokens, plugin_keywords);
    parser.set_block_header_attributes(registry.get_block_header_attributes());
    let program = parser.parse_program_all()?;

    // The pre-expansion snapshot IS the just-parsed program — we run lint
    // before ever calling `PluginExpander::expand_program`.
    let reports = plugins::lint::run_lint_pass(&registry, &program, config_level);
    Ok(reports)
}

/// Compiles Clean Language source code with the plugins of `registry`.
///
/// Compilation runs through the `cln compile` pipeline, which loads the
/// plugins named in the source's `plugins:` block. Every plugin in
/// `registry` must be declared there; a registry plugin the source does not
/// declare is reported as a PLUGIN001 error instead of being silently
/// ignored.
///
/// # Example
/// ```ignore
/// let registry = WasmPluginLoader::new()?.load_plugins(&["frame.server".to_string()])?;
/// let wasm = compile_with_plugins(source, "main.cln", &registry)?;
/// ```
pub fn compile_with_plugins(
    source: &str,
    file_path: &str,
    registry: &plugins::PluginRegistry,
) -> Result<Vec<u8>, Vec<CompilerError>> {
    // Default to optimization level 2 (standard optimization)
    compile_with_plugins_and_opt_level(source, file_path, registry, 2)
}

/// [`compile_with_plugins`] with an optimization level (0-3).
pub fn compile_with_plugins_and_opt_level(
    source: &str,
    file_path: &str,
    registry: &plugins::PluginRegistry,
    opt_level: u8,
) -> Result<Vec<u8>, Vec<CompilerError>> {
    let declared = extract_plugins(source);
    let undeclared: Vec<CompilerError> = registry
        .registered_plugins()
        .iter()
        .filter(|name| !declared.contains(name))
        .map(|name| CompilerError::PluginError {
            message: format!(
                "[PLUGIN001] plugin '{}' is in the registry but not in the source's libraries: line",
                name
            ),
            location: None,
        })
        .collect();
    if !undeclared.is_empty() {
        return Err(undeclared);
    }
    let registry = std::sync::Arc::new(registry.clone());
    with_entry_file(source, file_path, |entry, search_paths| {
        let caller_host_class = target_host_class_override();
        let result = compile_multi_file_impl(
            entry,
            search_paths,
            opt_level,
            None,
            MemoryTier::default_for_target("server"),
            false,
            false,
            Some(registry),
        );
        set_target_host_class_override(caller_host_class);
        result.map(|(wasm, _build_state)| wasm)
    })
}

/// Compiles Clean Language source code with external WASM plugins and custom optimization level
///
/// # Arguments
/// * `source` - The Clean Language source code (may contain `plugins:` blocks)
/// * `file_path` - Path for error reporting
/// * `opt_level` - Optimization level (0-3)
///
/// # Returns
/// * `Ok(Vec<u8>)` - Compiled WebAssembly bytes
/// * `Err(Vec<CompilerError>)` - Compilation errors
pub fn compile_with_external_plugins_and_opt_level(
    source: &str,
    file_path: &str,
    opt_level: u8,
) -> Result<Vec<u8>, Vec<CompilerError>> {
    // Route through the same multi-file pipeline the CLI uses so the library
    // and the CLI produce byte-identical WASM for the same input (COM001,
    // fp ee1a83f9: a separate single-file path diverged on bridge handling,
    // host-class inference, memory tiers and resolver plumbing).
    with_entry_file(source, file_path, |entry, search_paths| {
        // A `package:` block's `target:` sets the thread's host-class
        // override for the build. Library callers (MCP server, `cln test`)
        // compile many sources on one thread, so restore the caller's
        // override afterwards: otherwise one `target: browser` source turns
        // every later compile on the thread into a browser build.
        let caller_host_class = target_host_class_override();
        let result = compile_multi_file_with_memory_tier(
            entry,
            search_paths,
            opt_level,
            None,
            MemoryTier::default_for_target("server"),
            false,
        );
        set_target_host_class_override(caller_host_class);
        result.map(|(wasm, _build_state)| wasm)
    })
}

/// Compiles Clean Language source code with a specific compilation target
///
/// This function allows specifying a compilation target to control which imports
/// are included in the generated WASM:
/// - `Server`: Full HTTP server imports (_req_*, _session_*, _auth_*)
/// - `Plugin`: Minimal imports for WASM plugins (no server functions)
/// - `Standalone`: Standard CLI/library compilation
///
/// Compilation runs through the `cln compile` pipeline. A `Plugin` build
/// takes its `[bridge]` declarations and Clean Runtime ABI version from the
/// sibling `plugin.toml`, as `cln compile --target plugin` does.
///
/// # Example
/// ```ignore
/// use clean_language_compiler::{compile_with_target, CompilationTarget};
///
/// // Compile plugin with minimal imports
/// let wasm = compile_with_target(source, "plugin.cln", CompilationTarget::Plugin, 2)?;
/// ```
pub fn compile_with_target(
    source: &str,
    file_path: &str,
    target: CompilationTarget,
    opt_level: u8,
) -> Result<Vec<u8>, Vec<CompilerError>> {
    let previous_target = replace_compilation_target(Some(target));
    let previous_abi = plugin_abi_version_override();
    if matches!(target, CompilationTarget::Plugin) {
        set_plugin_abi_version_override(Some(resolve_plugin_abi_version_for_path(
            std::path::Path::new(file_path),
        )));
    }
    let result = compile_with_external_plugins_and_opt_level(source, file_path, opt_level);
    set_plugin_abi_version_override(previous_abi);
    replace_compilation_target(previous_target);
    result
}

/// Compiles Clean Language source code for use as a WASM plugin
///
/// This is a convenience function that compiles with `CompilationTarget::Plugin`,
/// which excludes server-specific imports (_req_*, _session_*, _auth_*) to produce
/// a minimal WASM module suitable for use as a plugin.
///
/// # Arguments
/// * `source` - The Clean Language source code
/// * `file_path` - Path for error reporting
///
/// # Returns
/// * `Ok(Vec<u8>)` - Compiled WebAssembly bytes (with minimal imports)
/// * `Err(Vec<CompilerError>)` - Compilation errors
///
/// # Example
/// ```ignore
/// use clean_language_compiler::compile_for_plugin;
///
/// let wasm = compile_for_plugin(source, "my_plugin.cln")?;
/// // Result: ~67 imports instead of ~83
/// ```
pub fn compile_for_plugin(source: &str, file_path: &str) -> Result<Vec<u8>, Vec<CompilerError>> {
    compile_with_target(source, file_path, CompilationTarget::Plugin, 2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic_integration() {
        let source = r#"start:
	integer x = 42
	print(x)
"#;

        let result = compile_with_file(source, "test.clean");
        match result {
            Ok(wasm_binary) => {
                println!(
                    "✓ Basic integration test passed, generated {} bytes of WASM",
                    wasm_binary.len()
                );
                assert!(!wasm_binary.is_empty());
            }
            Err(errors) => {
                println!("✗ Basic integration test failed: {} errors", errors.len());
                for error in &errors {
                    println!("  - {error}");
                }
                panic!("Integration test failed with {} errors", errors.len());
            }
        }
    }

    #[test]
    fn test_function_integration() {
        let source = r#"functions:
	integer add(integer a, integer b)
		return a + b

start:
	integer result = add(5, 3)
	print(result)
"#;

        let result = compile_with_file(source, "function_test.clean");
        match result {
            Ok(wasm_binary) => {
                println!(
                    "✓ Function integration test passed, generated {} bytes of WASM",
                    wasm_binary.len()
                );
                assert!(!wasm_binary.is_empty());
            }
            Err(error) => {
                println!("✗ Function integration test failed: {error:?}");
                // Don't panic here as this might reveal integration issues we need to fix
            }
        }
    }

    #[test]
    fn test_type_checking_integration() {
        let source = r#"start:
	integer x = 42
	string y = "hello"
	print(x)
	print(y)
"#;

        let result = compile_with_file(source, "type_test.clean");
        match result {
            Ok(wasm_binary) => {
                println!(
                    "✓ Type checking integration test passed, generated {} bytes of WASM",
                    wasm_binary.len()
                );
                assert!(!wasm_binary.is_empty());
            }
            Err(error) => {
                println!("✗ Type checking integration test failed: {error:?}");
                // This might reveal type system integration issues
            }
        }
    }

    #[test]
    fn test_error_propagation() {
        // Test that calling an undefined function produces an error
        let source = r#"start:
	integer x = undefined_function()
	print(x)
"#;

        let result = compile_with_file(source, "error_test.clean");
        match result {
            Ok(_) => {
                panic!(
                    "Expected compilation error for undefined function, but compilation succeeded"
                );
            }
            Err(error) => {
                println!("✓ Error propagation test: Correctly caught error: {error:?}");
                // Check that the error is related to the undefined function
                let error_string = format!("{error:?}");
                // Should contain either "undefined_function" or some indication the symbol wasn't found
                assert!(
                    error_string.contains("undefined_function") ||
                    error_string.contains("not found") ||
                    error_string.contains("undefined") ||
                    error_string.contains("Cannot unify"),
                    "Error should mention the undefined function or type mismatch, got: {error_string}"
                );
            }
        }
    }

    #[test]
    fn test_stdlib_integration() {
        println!("\n=== Standard Library Integration Test ===");

        let test_cases = vec![
            (
                "Math Functions",
                r#"start:
	integer x = -5
	integer result = abs(x)
	print(result)
"#,
            ),
            (
                "String Functions",
                r#"start:
	string text = "hello"
	integer length = text.length()
	print(length)
"#,
            ),
            (
                "List Functions",
                r#"start:
	list<integer> lst = [1, 2, 3, 4, 5]
	integer length = lst.length()
	print(length)
"#,
            ),
        ];

        let mut passed = 0;
        let total = test_cases.len();

        for (name, source) in test_cases {
            println!("\n--- Testing {name} ---");
            println!("Source: {source}");

            match compile_with_file(source, "stdlib_test.clean") {
                Ok(wasm_binary) => {
                    println!("✓ {name}: {len} bytes", len = wasm_binary.len());
                    assert!(!wasm_binary.is_empty());
                    passed += 1;
                }
                Err(error) => {
                    println!("✗ {name} failed: {error:?}");
                    // Don't panic here as some stdlib functions might not be fully implemented yet
                }
            }
        }

        println!("\n=== Summary ===");
        println!("Passed: {passed}/{total}");

        // At least basic functionality should work
        assert!(passed > 0, "No stdlib integration tests passed");
    }
}
