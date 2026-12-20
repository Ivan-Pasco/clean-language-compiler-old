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
 * The editor's keywords, completions and hover text for a plugin come from
 * the `[language]` section of its `plugin.toml` (`LanguageRegistry`); the
 * language server does not load plugin WASM.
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
};
pub use registry::{PluginError, PluginRegistry, PluginRegistryBuilder};
pub use wasm_adapter::WasmPluginAdapter;
pub use wasm_loader::{AbiStampOutcome, WasmPluginLoader};
// Typed-emission op-code lookup tables (public surface for integration tests and tooling).
// These mirror `foundation/spec/framework/contracts/typed-emission-ops.toml §3.9–3.10`.
pub use typed_emission::ops::{binop_from_code, unop_from_code, BINOP_MAX_CODE, UNOP_MAX_CODE};

use crate::ast::Statement;

/// Result type for plugin operations
pub type PluginResult<T> = Result<T, PluginError>;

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
    /// code. See `foundation/spec/framework/contracts/lifecycle.md` §2, §3.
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

    #[test]
    fn test_plugin_trait() {
        let plugin = MockPlugin;
        assert_eq!(plugin.name(), "test.mock");
        assert_eq!(plugin.handles(), &["mock"]);
    }
}
