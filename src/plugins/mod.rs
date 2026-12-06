/*!
 * Clean Language Compiler - Plugin System
 *
 * This module provides the framework plugin architecture for Clean Frame
 * and other DSL extensions. Plugins transform framework-specific DSL blocks
 * (like `endpoints:`, `data`, `component`) into standard Clean Language AST
 * before the HIR transformation stage.
 *
 * ## Important: Plugins vs Imports
 *
 * **Plugins are NOT imported in source files.** Plugins are declared at the
 * project level in `configuration.cln`:
 *
 * ```clean
 * // configuration.cln - Project configuration file
 * plugins:
 *     frame.web
 *     frame.ui
 *     frame.data
 * ```
 *
 * The `import:` statement is **exclusively for Clean Language modules** (.cln files).
 * If a plugin provides runtime helpers, those helpers may be imported, but the
 * plugin itself is not imported.
 *
 * ## Architecture
 *
 * ```text
 * configuration.cln → [Plugin Loading] → Source → Lexer → Parser → [Plugin Expansion] → HIR → ...
 *                          ↑                                              ↑
 *                   Plugins declared here                          Plugins transform here
 * ```
 *
 * ## Language Server Integration
 *
 * Plugins can provide IDE support by implementing the optional LSP methods:
 *
 * ```text
 * ┌──────────────────────────────────────────────────────────────────┐
 * │                    PLUGIN-AWARE LANGUAGE SERVER                   │
 * ├──────────────────────────────────────────────────────────────────┤
 * │   ┌──────────────┐         ┌──────────────────────┐              │
 * │   │   Plugins    │────────▶│   PluginRegistry     │              │
 * │   │              │         │   - handles: [...]    │              │
 * │   │ - endpoints: │         │   - completions       │              │
 * │   │ - data:      │         │   - hover docs        │              │
 * │   └──────────────┘         └───────────┬──────────┘              │
 * │                                        │                          │
 * │                                        ▼                          │
 * │   ┌────────────────────────────────────────────────────────────┐ │
 * │   │                  Language Server                            │ │
 * │   │   CompletionProvider  ◀──── registry.get_completions()     │ │
 * │   │   HoverProvider       ◀──── registry.get_hover_info()      │ │
 * │   │   SemanticTokens      ◀──── registry.get_keywords()        │ │
 * │   └────────────────────────────────────────────────────────────┘ │
 * └──────────────────────────────────────────────────────────────────┘
 * ```
 *
 * ## Usage
 *
 * Plugins are loaded from `configuration.cln` at the project level:
 *
 * ```ignore
 * use clean_language_compiler::plugins::{PluginRegistry, WasmPluginLoader};
 *
 * // Load plugins from configuration.cln
 * let mut loader = WasmPluginLoader::new()?;
 * let plugin_names = read_plugins_from_config("configuration.cln")?;
 * let registry = loader.load_plugins(&plugin_names)?;
 *
 * // Compile with plugins
 * compile_with_plugins(source, file_path, &registry)?;
 * ```
 */

mod bridge_stubs;
pub mod builtin_assemblers;
mod discovery;
pub mod enforcement;
pub mod expander;
pub mod host_conformance;
pub mod language_registry;
pub mod lint;
pub mod plugin_abi;
mod registry;
pub mod registry_loader;
mod runtime_abi_schema;
pub mod typed_emission;
pub(crate) mod wasm_adapter;
mod wasm_loader;

pub use discovery::{DiscoveryError, PluginDiscovery};
pub use expander::PluginExpander;
pub use language_registry::{
    BlockInfo, CompletionSnippet, FunctionInfo, KeywordInfo, LanguageRegistry, TypeInfo,
};
pub use plugin_abi::{new_build_state, BuildContext, BuildContextArtifact, BuildState};
pub use plugin_abi::{
    AssembleInput, AssembleOutput, AssembleSourceFile, InjectedSource, TransformedSource,
};
pub use plugin_abi::{
    BridgeFunction, PluginBridge, PluginCompletionDef, PluginFunctionDef, PluginKeyword,
    PluginLanguage, PluginManifest, PluginTypeDef, PluginTypeField, RegisteredLiteralRule,
    PLUGIN_ABI_VERSION,
};
pub use registry::{PluginError, PluginRegistry, PluginRegistryBuilder};
pub use wasm_adapter::WasmPluginAdapter;
pub use wasm_loader::{AbiStampOutcome, WasmPluginLoader};
// Typed-emission op-code lookup tables (public surface for integration tests and tooling).
// These mirror `foundation/spec/plugins/contracts/typed-emission-ops.toml §3.9–3.10`.
pub use typed_emission::ops::{binop_from_code, unop_from_code, BINOP_MAX_CODE, UNOP_MAX_CODE};

use crate::ast::{SourceLocation, Statement};

/// Result type for plugin operations
pub type PluginResult<T> = Result<T, PluginError>;

// ============================================================================
// Language Server Protocol (LSP) Integration Types
// ============================================================================

/// Completion item provided by a plugin for IDE autocomplete
#[derive(Debug, Clone)]
pub struct PluginCompletionItem {
    /// The label shown in the completion list
    pub label: String,
    /// The kind of completion (keyword, function, snippet, etc.)
    pub kind: PluginCompletionKind,
    /// Short description shown alongside the label
    pub detail: Option<String>,
    /// Full documentation (supports markdown)
    pub documentation: Option<String>,
    /// Text to insert when completion is accepted (supports snippets with ${1:placeholder})
    pub insert_text: Option<String>,
    /// Whether insert_text is a snippet with placeholders
    pub is_snippet: bool,
}

/// The kind of completion item
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginCompletionKind {
    /// A keyword (e.g., `endpoints`, `GET`, `POST`)
    Keyword,
    /// A function or method
    Function,
    /// A code snippet template
    Snippet,
    /// A type or class
    Type,
    /// A property or field
    Property,
    /// A variable
    Variable,
    /// An operator
    Operator,
}

/// Hover information provided by a plugin
#[derive(Debug, Clone)]
pub struct PluginHoverInfo {
    /// The content to display (supports markdown)
    pub content: String,
}

/// Diagnostic/error information provided by a plugin
#[derive(Debug, Clone)]
pub struct PluginDiagnostic {
    /// Error message
    pub message: String,
    /// Severity level
    pub severity: PluginDiagnosticSeverity,
    /// Line number (1-based)
    pub line: usize,
    /// Column number (1-based)
    pub column: usize,
    /// Length of the problematic text
    pub length: usize,
}

/// Severity of a diagnostic
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginDiagnosticSeverity {
    /// Error - prevents compilation
    Error,
    /// Warning - may indicate a problem
    Warning,
    /// Information - general message
    Info,
    /// Hint - suggestion for improvement
    Hint,
}

/// Context information passed to plugins for LSP operations
#[derive(Debug, Clone)]
pub struct PluginLspContext<'a> {
    /// The block name being edited (e.g., "endpoints")
    pub block_name: &'a str,
    /// Content inside the block
    pub block_content: &'a str,
    /// Current line within the block (0-based)
    pub line: usize,
    /// Current column within the line (0-based)
    pub column: usize,
    /// The word being typed (for completion filtering)
    pub prefix: &'a str,
    /// Stack of nested blocks (innermost last)
    /// E.g., ["data", "User", "validations"] for a nested structure
    pub block_stack: Vec<&'a str>,
    /// File path being edited (for path-based plugin activation)
    pub file_path: Option<&'a std::path::Path>,
    /// The plugin that owns this file/context (if determined)
    pub owning_plugin: Option<&'a str>,
}

impl<'a> PluginLspContext<'a> {
    /// Create a new context with minimal required fields
    pub fn new(block_name: &'a str, block_content: &'a str, prefix: &'a str) -> Self {
        Self {
            block_name,
            block_content,
            line: 0,
            column: 0,
            prefix,
            block_stack: Vec::new(),
            file_path: None,
            owning_plugin: None,
        }
    }

    /// Set the position within the block
    pub fn at_position(mut self, line: usize, column: usize) -> Self {
        self.line = line;
        self.column = column;
        self
    }
}

/// Trait for framework plugins that expand DSL blocks into Clean AST
///
/// Plugins register themselves with the compiler and are invoked when
/// their handled block types are encountered during parsing.
///
/// ## Core Methods (Required)
///
/// - `name()` - Plugin identifier
/// - `handles()` - Block types this plugin handles
/// - `expand()` - Transform DSL block to Clean AST
///
/// ## Language Server Methods (Optional)
///
/// Plugins can provide IDE support by implementing these methods:
///
/// - `get_keywords()` - Keywords for syntax highlighting
/// - `get_completions()` - Autocomplete suggestions
/// - `get_hover_info()` - Hover documentation
/// - `get_diagnostics()` - Real-time error checking
///
/// ## Example Implementation
///
/// ```ignore
/// struct MyFrameworkPlugin;
///
/// impl FrameworkPlugin for MyFrameworkPlugin {
///     fn name(&self) -> &'static str {
///         "my.framework"
///     }
///
///     fn handles(&self) -> &'static [&'static str] {
///         &["myblock"]
///     }
///
///     fn expand(&self, block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
///         // Parse DSL block content and generate Clean AST
///         // ...
///     }
///
///     // Optional: Provide IDE support
///     fn get_keywords(&self) -> &'static [&'static str] {
///         &["myblock", "option1", "option2"]
///     }
///
///     fn get_completions(&self, ctx: &PluginLspContext) -> Vec<PluginCompletionItem> {
///         vec![
///             PluginCompletionItem {
///                 label: "option1".to_string(),
///                 kind: PluginCompletionKind::Keyword,
///                 detail: Some("First option".to_string()),
///                 documentation: Some("Detailed description...".to_string()),
///                 insert_text: Some("option1 ${1:value}".to_string()),
///                 is_snippet: true,
///             }
///         ]
///     }
/// }
/// ```
pub trait FrameworkPlugin: Send + Sync {
    // ========================================================================
    // Core Methods (Required)
    // ========================================================================

    /// Returns the plugin name (e.g., "frame.web", "frame.data")
    fn name(&self) -> &'static str;

    /// Returns the block identifiers this plugin handles (e.g., ["endpoints"])
    fn handles(&self) -> &'static [&'static str];

    /// Expands a framework block into standard Clean Language statements
    ///
    /// # Arguments
    /// * `block` - The framework block to expand
    ///
    /// # Returns
    /// * `Ok(Vec<Statement>)` - The expanded Clean Language statements
    /// * `Err(PluginError)` - If expansion fails
    fn expand(&self, block: &FrameworkBlock) -> PluginResult<Vec<Statement>>;

    /// Expands a framework block into a full plugin expansion result
    ///
    /// This method allows plugins to generate not just statements, but also
    /// functions and the start function. The default implementation calls
    /// `expand()` and wraps the result.
    ///
    /// # Arguments
    /// * `block` - The framework block to expand
    ///
    /// # Returns
    /// * `Ok(PluginExpansion)` - The expanded code including statements and functions
    /// * `Err(PluginError)` - If expansion fails
    fn expand_full(&self, block: &FrameworkBlock) -> PluginResult<PluginExpansion> {
        Ok(PluginExpansion {
            statements: self.expand(block)?,
            ..PluginExpansion::default()
        })
    }

    /// Plugin Contracts v2 — invoke a lifecycle slot and return the contributed
    /// code. See `foundation/spec/plugins/contracts/lifecycle.md` §2, §3.
    ///
    /// `slot_name` is one of: `"module_helpers"`, `"program_init"`,
    /// `"client_init"`, `"server_init"`.
    /// `context` is the build context JSON (lifecycle.md §2.1) passed to the
    /// plugin export — target, paths, prior artifacts, and a snapshot of the
    /// per-build state populated through the `_build_state_set` bridge.
    /// Plugins return an expansion containing statements (spliced into the
    /// target entry point) and optionally functions, classes, externals.
    ///
    /// The default implementation returns an empty expansion — every plugin
    /// that does not opt into v2 lifecycle dispatch passes through silently.
    fn invoke_lifecycle_slot(
        &self,
        slot_name: &str,
        context: &BuildContext,
    ) -> PluginResult<PluginExpansion> {
        let _ = (slot_name, context);
        Ok(PluginExpansion::default())
    }

    // ========================================================================
    // Validation Methods (Optional)
    // ========================================================================

    /// Optional: Validate block content before expansion
    fn validate(&self, block: &FrameworkBlock) -> PluginResult<()> {
        let _ = block;
        Ok(())
    }

    /// Optional: Process an HTML page entry into the entry module.
    ///
    /// Called by the compiler when a manifest's `entry:` resolves to a file
    /// whose extension is listed in this plugin's `[html].extensions`.
    /// Default returns `None` — the compiler treats that as "this plugin
    /// does not process HTML entries" and tries the next plugin.
    ///
    /// The inputs are the raw HTML content, the file path relative to the
    /// project root, a JSON registry of registered components, and a JSON
    /// descriptor of any companion `.cln` file (or `""` if none). A v1
    /// plugin returns Clean source (`HtmlEntryOutput::Source`), which the
    /// compiler parses as the entry module; a typed-emission plugin returns
    /// the emitted AST (`HtmlEntryOutput::Expansion`), which the compiler
    /// merges into the entry module during plugin expansion.
    fn process_html(
        &self,
        html: &str,
        path: &str,
        registry_json: &str,
        companion_json: &str,
    ) -> PluginResult<Option<HtmlEntryOutput>> {
        let _ = (html, path, registry_json, companion_json);
        Ok(None)
    }

    /// Optional: Plugin version for compatibility checks
    fn version(&self) -> &'static str {
        "1.0.0"
    }

    // ========================================================================
    // Language Server Protocol (LSP) Methods (Optional)
    // ========================================================================

    /// Returns keywords for syntax highlighting
    ///
    /// These keywords will be highlighted in the IDE when used inside
    /// blocks handled by this plugin.
    ///
    /// # Example
    /// ```ignore
    /// fn get_keywords(&self) -> &'static [&'static str] {
    ///     &["GET", "POST", "PUT", "DELETE", "PATCH"]
    /// }
    /// ```
    fn get_keywords(&self) -> &'static [&'static str] {
        &[]
    }

    /// Returns completion items for autocomplete
    ///
    /// Called when the user triggers autocomplete inside a block
    /// handled by this plugin.
    ///
    /// # Arguments
    /// * `ctx` - Context about the current editing position
    ///
    /// # Returns
    /// List of completion suggestions
    fn get_completions(&self, ctx: &PluginLspContext) -> Vec<PluginCompletionItem> {
        let _ = ctx;
        Vec::new()
    }

    /// Returns hover information for a keyword
    ///
    /// Called when the user hovers over text inside a block
    /// handled by this plugin.
    ///
    /// # Arguments
    /// * `keyword` - The word being hovered over
    ///
    /// # Returns
    /// Optional hover information with markdown content
    fn get_hover_info(&self, keyword: &str) -> Option<PluginHoverInfo> {
        let _ = keyword;
        None
    }

    /// Returns diagnostics for real-time error checking
    ///
    /// Called to validate block content and provide error/warning markers
    /// in the IDE without running full compilation.
    ///
    /// # Arguments
    /// * `content` - The content inside the block
    ///
    /// # Returns
    /// List of diagnostics (errors, warnings, info, hints)
    fn get_diagnostics(&self, content: &str) -> Vec<PluginDiagnostic> {
        let _ = content;
        Vec::new()
    }

    /// Returns a description of this plugin for documentation
    ///
    /// Used to generate help text and documentation.
    fn description(&self) -> &'static str {
        "A Clean Language plugin"
    }

    /// Returns ORM-style expression patterns this plugin handles.
    ///
    /// Patterns follow the form `"*.verb:"` where `*` matches any model identifier.
    /// For example, `"*.find:"` matches `User.find:`, `Order.find:`, etc.
    ///
    /// The default implementation returns an empty slice (no expression patterns).
    /// Plugins loaded from WASM manifests override this via `[handles] expressions`.
    fn expression_patterns(&self) -> &[String] {
        &[]
    }

    /// Header attributes `block_name` accepts before its colon
    /// (`[blocks.<name>].attributes` in plugin.toml). Empty by default.
    fn block_header_attributes(&self, _block_name: &str) -> &[String] {
        &[]
    }

    /// Contract 5 lint hook.
    ///
    /// Called by `cln lint` / `cln check` (and Phase D+, `cln compile`) once
    /// per plugin per project, after parse + resolve + typecheck and before
    /// block expansion. See
    /// `foundation/spec/framework/contracts/lint-extension.md` §6 for the
    /// full contract.
    ///
    /// - `program` — the fully-parsed AST before plugin block expansion.
    ///   `_ast_list_blocks` reads this snapshot; typecheck is not required
    ///   for the current 4-diagnostic scope, but a future accessor may add
    ///   resolved types.
    /// - `config_level` — `"error"`, `"warning"`, or `"info"`. Plugins may
    ///   skip generating below-threshold diagnostics as an optimisation;
    ///   the compiler filters again on the return path.
    ///
    /// Return semantics:
    /// - `Ok(None)` — this plugin declares no `[exports].lint`; skip.
    /// - `Ok(Some(json))` — plugin ran; JSON string is either the diagnostic
    ///   array (§3.2) or the plugin-error object (§3.3). The caller parses
    ///   and routes.
    /// - `Err(PluginError)` — a WASM-side failure (trap, timeout, memory
    ///   grow refusal). The caller emits LINT001 naming the plugin and
    ///   continues with other plugins — the build is never blocked.
    ///
    /// The default implementation returns `Ok(None)` — plugins without a
    /// lint hook contribute no diagnostics, matching the "opt-in" stance
    /// of the contract's §2.
    fn lint_project(
        &self,
        program: &crate::ast::Program,
        config_level: &str,
    ) -> PluginResult<Option<String>> {
        let _ = (program, config_level);
        Ok(None)
    }

    /// Compile-time source assembly hook.
    ///
    /// Called once per compilation after all source files are discovered but
    /// before any parsing. A plugin may inspect the file list and return:
    /// - `injected_sources`: synthetic `.cln` files to add to the compilation unit
    /// - `transformed_sources`: modified content for existing files
    ///
    /// The default implementation is a no-op (returns empty output).
    fn assemble(
        &self,
        _input: &crate::plugins::plugin_abi::AssembleInput,
    ) -> PluginResult<crate::plugins::plugin_abi::AssembleOutput> {
        Ok(crate::plugins::plugin_abi::AssembleOutput::default())
    }
}

/// Helper struct for creating framework blocks programmatically
#[derive(Debug, Clone)]
pub struct FrameworkBlockBuilder {
    name: String,
    content: String,
    attributes: Vec<FrameworkAttribute>,
    location: Option<SourceLocation>,
}

impl FrameworkBlockBuilder {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            content: String::new(),
            attributes: Vec::new(),
            location: None,
        }
    }

    pub fn content(mut self, content: impl Into<String>) -> Self {
        self.content = content.into();
        self
    }

    pub fn attribute(mut self, name: impl Into<String>, value: Option<String>) -> Self {
        self.attributes.push(FrameworkAttribute {
            name: name.into(),
            value,
            location: None,
        });
        self
    }

    pub fn location(mut self, loc: SourceLocation) -> Self {
        self.location = Some(loc);
        self
    }

    pub fn build(self) -> FrameworkBlock {
        FrameworkBlock {
            name: self.name,
            content: self.content,
            attributes: self.attributes,
            location: self.location,
            body_location: None,
        }
    }
}

/// Re-export FrameworkBlock from AST for convenience
pub use crate::ast::{FrameworkAttribute, FrameworkBlock};

/// What a plugin's `process_html` produced for an HTML page entry.
#[derive(Debug, Clone)]
pub enum HtmlEntryOutput {
    /// Clean Language source for the entry module (v1 string ABI).
    Source(String),
    /// AST emitted through the typed-emission bridges (v3 ABI). The
    /// compiler absorbs it into the entry module the same way it absorbs a
    /// top-level framework block expansion.
    Expansion(PluginExpansion),
}

/// Result of expanding a framework block
///
/// Plugins can return statements that replace the block inline,
/// and/or a start function that gets added to the program.
#[derive(Debug, Clone, Default)]
pub struct PluginExpansion {
    /// Statements to insert where the framework block was
    pub statements: Vec<Statement>,
    /// Optional start function generated by the plugin
    pub start_function: Option<crate::ast::Function>,
    /// Optional functions to add to the program
    pub functions: Vec<crate::ast::Function>,
    /// Class definitions generated by the plugin (e.g., ORM models)
    pub classes: Vec<crate::ast::Class>,
    /// Top-level `can` capability declarations emitted by the plugin via the
    /// `_emit_capability` bridge (typed-emission §3.18 / Amendment 13).
    /// Merged into `program.capabilities` by the expander with name-based
    /// dedup: identical declarations across plugins/files are silently
    /// coalesced; signature conflicts produce PLUGIN002.
    pub capabilities: Vec<crate::ast::Capability>,
    /// External functions (WASM imports) declared by the plugin
    pub externals: Vec<crate::ast::ExternalFunction>,
    /// Top-level `state:` block emitted by the plugin. Required for the
    /// frame.ui v2.12.3 hydration pattern, where `expand_component` emits a
    /// module-level instance global (`state: <Class> instance_<tag> =
    /// <Class>()`) that the `client_init` lifecycle splice then dispatches
    /// through. Without this field the plugin's state block was parsed and
    /// silently dropped, causing the splice's `instance_<tag>` reference to
    /// resolve as Undefined variable. Merge semantics in the expander:
    /// plugin declarations come before user declarations; computed values
    /// concatenate; only one rules block is allowed across the whole program.
    pub state: Option<crate::ast::StateBlock>,
    /// Statements that run after the user's `start:` body
    /// (`_emit_statement_after_start`, typed-emission §3.5.2): a plugin's
    /// blocking run loop. Statements in `start_function` run before it.
    pub after_start: Vec<Statement>,
}

impl PluginExpansion {
    /// The statements this expansion contributes at the block's splice point
    /// when the block is used inline (inside a function body, a control-flow
    /// branch, or as an expression): the top-level statements followed by the
    /// start-function body. Functions, classes, capabilities, externals and
    /// state are discarded — callers that need them must consume the whole
    /// expansion.
    pub fn into_inline_statements(self) -> Vec<Statement> {
        let mut statements = self.statements;
        if let Some(start_fn) = self.start_function {
            statements.extend(start_fn.body);
        }
        statements
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockPlugin;

    impl FrameworkPlugin for MockPlugin {
        fn name(&self) -> &'static str {
            "test.mock"
        }

        fn handles(&self) -> &'static [&'static str] {
            &["mock"]
        }

        fn expand(&self, _block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
            Ok(vec![])
        }
    }

    /// Mock plugin that provides full LSP support for testing
    struct MockLspPlugin;

    impl FrameworkPlugin for MockLspPlugin {
        fn name(&self) -> &'static str {
            "test.lsp"
        }

        fn handles(&self) -> &'static [&'static str] {
            &["testblock"]
        }

        fn expand(&self, _block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
            Ok(vec![])
        }

        fn get_keywords(&self) -> &'static [&'static str] {
            &["KEYWORD1", "KEYWORD2", "KEYWORD3"]
        }

        fn get_completions(&self, ctx: &PluginLspContext) -> Vec<PluginCompletionItem> {
            vec![PluginCompletionItem {
                label: "KEYWORD1".to_string(),
                kind: PluginCompletionKind::Keyword,
                detail: Some("First keyword".to_string()),
                documentation: Some("Documentation for KEYWORD1".to_string()),
                insert_text: Some(format!("KEYWORD1 {}", ctx.prefix)),
                is_snippet: false,
            }]
        }

        fn get_hover_info(&self, keyword: &str) -> Option<PluginHoverInfo> {
            match keyword {
                "KEYWORD1" => Some(PluginHoverInfo {
                    content: "**KEYWORD1**\n\nThis is the first keyword.".to_string(),
                }),
                _ => None,
            }
        }

        fn get_diagnostics(&self, content: &str) -> Vec<PluginDiagnostic> {
            if content.contains("ERROR") {
                vec![PluginDiagnostic {
                    message: "Found ERROR in content".to_string(),
                    severity: PluginDiagnosticSeverity::Error,
                    line: 1,
                    column: 1,
                    length: 5,
                }]
            } else {
                vec![]
            }
        }

        fn description(&self) -> &'static str {
            "A test plugin with full LSP support"
        }
    }

    #[test]
    fn test_plugin_trait() {
        let plugin = MockPlugin;
        assert_eq!(plugin.name(), "test.mock");
        assert_eq!(plugin.handles(), &["mock"]);
        assert_eq!(plugin.version(), "1.0.0");
        // Default LSP methods should return empty
        assert!(plugin.get_keywords().is_empty());
        assert!(plugin.get_hover_info("test").is_none());
    }

    #[test]
    fn test_plugin_lsp_methods() {
        let plugin = MockLspPlugin;

        // Test keywords
        assert_eq!(plugin.get_keywords(), &["KEYWORD1", "KEYWORD2", "KEYWORD3"]);

        // Test completions
        let ctx = PluginLspContext::new("testblock", "", "test");
        let completions = plugin.get_completions(&ctx);
        assert_eq!(completions.len(), 1);
        assert_eq!(completions[0].label, "KEYWORD1");
        assert_eq!(completions[0].kind, PluginCompletionKind::Keyword);

        // Test hover
        let hover = plugin.get_hover_info("KEYWORD1");
        assert!(hover.is_some());
        assert!(hover.unwrap().content.contains("KEYWORD1"));

        // Test diagnostics
        let diags = plugin.get_diagnostics("This has ERROR in it");
        assert_eq!(diags.len(), 1);
        assert_eq!(diags[0].severity, PluginDiagnosticSeverity::Error);

        let no_diags = plugin.get_diagnostics("This is fine");
        assert!(no_diags.is_empty());

        // Test description
        assert!(plugin.description().contains("LSP"));
    }

    #[test]
    fn test_framework_block_builder() {
        let block = FrameworkBlockBuilder::new("endpoints")
            .content("GET /users -> listUsers")
            .attribute("version", Some("v1".to_string()))
            .build();

        assert_eq!(block.name, "endpoints");
        assert_eq!(block.content, "GET /users -> listUsers");
        assert_eq!(block.attributes.len(), 1);
    }
}
