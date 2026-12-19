/*!
 * Plugin Registry - Manages framework plugin registration and dispatch
 */

use indexmap::IndexMap;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use super::{
    FrameworkBlock, FrameworkPlugin, PluginCompletionItem, PluginDiagnostic, PluginHoverInfo,
    PluginLspContext,
};
use crate::ast::SourceLocation;
use crate::plugins::plugin_abi::{BridgeFunction, PluginManifest};

/// Error type for plugin operations
#[derive(Debug, Clone)]
pub enum PluginError {
    /// No plugin registered for the given block type
    UnknownBlockType {
        block_name: String,
        location: Option<SourceLocation>,
    },
    /// Plugin expansion failed
    ExpansionFailed {
        plugin_name: String,
        block_name: String,
        message: String,
        location: Option<SourceLocation>,
    },
    /// Plugin validation failed
    ValidationFailed {
        plugin_name: String,
        message: String,
        location: Option<SourceLocation>,
    },
    /// A plugin registers a block name the language reserves (PLUGIN024,
    /// plugin-contract.md §6.4, gap BH-06).
    ReservedBlockName {
        block_name: String,
        plugin_name: String,
    },
    /// Plugin registration conflict
    RegistrationConflict {
        block_name: String,
        existing_plugin: String,
        new_plugin: String,
    },
    /// A function a plugin emitted for a block has the name of a top-level
    /// function of the user's file (SEM003).
    DuplicateFunction {
        name: String,
        plugin_name: String,
        block_name: String,
        block_location: Option<SourceLocation>,
        user_location: SourceLocation,
    },
    /// A block keeps expanding into further framework blocks past the
    /// pass limit (plugin-contract.md 5.5), e.g. a plugin that re-emits its
    /// own block on every pass (PLUGIN011).
    ExpansionCycle {
        plugin_name: String,
        block_name: String,
        passes: usize,
        location: Option<SourceLocation>,
    },
    /// Statements follow a nested block whose expansion returns (an
    /// `html:` block without `var=`): they would never run (SEM028).
    CodeAfterReturningBlock {
        block_name: String,
        location: Option<SourceLocation>,
    },
    /// Parse error in DSL content
    ParseError {
        message: String,
        line: usize,
        column: usize,
        location: Option<SourceLocation>,
    },
}

/// Names a plugin may not register as a block (plugin-contract.md §6.4):
/// the core sections, the keywords and the core type names.
pub fn is_reserved_block_name(name: &str) -> bool {
    const SECTIONS: &[&str] = &[
        "import",
        "start",
        "state",
        "functions",
        "tests",
        "constant",
        "private",
        "external",
        "watch",
        "screen",
        "class",
        "build",
        "source",
        "print",
        "libraries",
        "plugins",
    ];
    const TYPES: &[&str] = &[
        "boolean", "integer", "number", "string", "void", "any", "null", "handler", "list",
        "matrix", "pairs", "future", "bytes",
    ];
    SECTIONS.contains(&name)
        || TYPES.contains(&name)
        || crate::lexer::Keywords::lookup(name).is_some()
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PluginError::UnknownBlockType {
                block_name,
                location,
            } => {
                // One code and one message for a block no library handles,
                // with or without a `libraries:` line (PLUGIN023, gap BH-04).
                write!(
                    f,
                    "PLUGIN023: No library handles block '{}:'. Name the owning library in \
                     the file's `libraries:` line or remove the block",
                    block_name
                )?;
                if let Some(loc) = location {
                    write!(f, " at {}", loc)?;
                }
                Ok(())
            }
            PluginError::ExpansionFailed {
                plugin_name,
                block_name,
                message,
                location,
            } => {
                write!(
                    f,
                    "Plugin '{}' failed to expand '{}:': {}",
                    plugin_name, block_name, message
                )?;
                if let Some(loc) = location {
                    write!(f, " at {}", loc)?;
                }
                Ok(())
            }
            PluginError::ValidationFailed {
                plugin_name,
                message,
                location,
            } => {
                write!(f, "Plugin '{}' validation failed: {}", plugin_name, message)?;
                if let Some(loc) = location {
                    write!(f, " at {}", loc)?;
                }
                Ok(())
            }
            PluginError::ReservedBlockName {
                block_name,
                plugin_name,
            } => write!(
                f,
                "PLUGIN024: Plugin '{}' registers the block name '{}:', which the language reserves",
                plugin_name, block_name
            ),
            PluginError::RegistrationConflict {
                block_name,
                existing_plugin,
                new_plugin,
            } => {
                write!(
                    f,
                    "PLUGIN002: Registration conflict for '{}:': already handled by '{}', cannot register '{}'",
                    block_name, existing_plugin, new_plugin
                )
            }
            PluginError::DuplicateFunction {
                name,
                plugin_name,
                block_name,
                block_location,
                user_location,
            } => {
                write!(
                    f,
                    "Function '{}' is already defined at {}; plugin '{}' also emits a function '{}' for the '{}:' block",
                    name, user_location, plugin_name, name, block_name
                )?;
                if let Some(loc) = block_location {
                    write!(f, " at {}", loc)?;
                }
                Ok(())
            }
            PluginError::ExpansionCycle {
                plugin_name,
                block_name,
                passes,
                location,
            } => {
                write!(
                    f,
                    "PLUGIN011: plugin '{}' keeps producing framework blocks: the '{}:' block was still being expanded after {} passes (a plugin must not re-emit its own block)",
                    plugin_name, block_name, passes
                )?;
                if let Some(loc) = location {
                    write!(f, " at {}", loc)?;
                }
                Ok(())
            }
            PluginError::CodeAfterReturningBlock {
                block_name,
                location,
            } => {
                write!(
                    f,
                    "This code never runs: the '{}:' block before it returns from the function",
                    block_name
                )?;
                if let Some(loc) = location {
                    write!(f, " at {}", loc)?;
                }
                Ok(())
            }
            PluginError::ParseError {
                message,
                line,
                column,
                location,
            } => {
                write!(
                    f,
                    "Parse error in DSL content at {}:{}: {}",
                    line, column, message
                )?;
                if let Some(loc) = location {
                    write!(f, " (block at {})", loc)?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for PluginError {}

/// Registry for framework plugins
///
/// Maintains a mapping from block identifiers to plugin handlers.
/// When a FrameworkBlock is encountered, the registry dispatches
/// to the appropriate plugin for expansion.
///
/// **Immutable after creation** - plugins cannot be added/removed after building.
/// This prevents plugin injection mid-compilation.
///
/// # Example
///
/// ```ignore
/// use my_framework_plugins::MyPlugin;
///
/// let registry = PluginRegistry::builder()
///     .add(MyPlugin::new())
///     .build()
///     .expect("Failed to build registry");
/// ```
#[derive(Clone)]
pub struct PluginRegistry {
    /// Map from block identifier (e.g., "endpoints") to plugin
    handlers: HashMap<String, Arc<dyn FrameworkPlugin>>,
    /// Map from ORM expression pattern (e.g., "*.find:") to the plugin that handles it.
    ///
    /// Patterns come from `[handles] expressions` in plugin.toml.  A leading `*`
    /// acts as a wildcard matching any identifier before the `.`.
    expression_handlers: HashMap<String, Arc<dyn FrameworkPlugin>>,
    /// Plugin names in load order
    registered_plugins: Vec<String>,
    /// Every registered plugin, once, in load order. Passes that call every
    /// plugin (assemble hooks, lifecycle slots, lint) walk this list so their
    /// output order is deterministic and plugins that register only
    /// expression patterns are included.
    plugins: Vec<Arc<dyn FrameworkPlugin>>,
    /// Bridge functions from all loaded plugins
    /// These are functions that plugins expect the runtime to provide (e.g., _db_query)
    bridge_functions: Vec<BridgeFunction>,
    /// Full plugin manifests for enforcement rules and path detection
    manifests: IndexMap<String, PluginManifest>,
    /// Plugin name → set of bridge function names that plugin is allowed to call.
    ///
    /// Populated from each plugin's `[bridge] functions` declarations.  A plugin
    /// that declares no bridge functions will have an empty set here, meaning it
    /// may not call any bridge function.  Plugins registered without a
    /// manifest are absent from this map and likewise may call no bridge
    /// function (`validate_plugin_permissions` treats a missing entry as an
    /// empty allowlist).
    plugin_permissions: HashMap<String, HashSet<String>>,
    /// Plugin Contracts v2 — shared per-build keystore. Bridge stubs in the
    /// loaded plugins' WASM sandboxes mutate this store; the build orchestrator
    /// snapshots it into `dist/build-manifest.json` at end of build.
    /// See `contracts/lifecycle.md` §2.5.
    build_state: super::BuildState,
}

impl Default for PluginRegistry {
    fn default() -> Self {
        Self::builder()
            .build()
            .expect("Default registry should build")
    }
}

/// Convert a snake_case string to camelCase.
/// e.g. "get_session" → "getSession", "has_any_role" → "hasAnyRole"
fn snake_to_camel(s: &str) -> String {
    let mut result = String::new();
    let mut capitalize_next = false;
    for ch in s.chars() {
        if ch == '_' {
            capitalize_next = true;
        } else if capitalize_next {
            result.extend(ch.to_uppercase());
            capitalize_next = false;
        } else {
            result.push(ch);
        }
    }
    result
}

impl PluginRegistry {
    /// Create a new empty plugin registry
    #[deprecated(note = "Use PluginRegistry::builder() instead")]
    pub fn new() -> Self {
        #[allow(deprecated)]
        Self {
            handlers: HashMap::new(),
            expression_handlers: HashMap::new(),
            registered_plugins: Vec::new(),
            plugins: Vec::new(),
            bridge_functions: Vec::new(),
            manifests: IndexMap::new(),
            plugin_permissions: HashMap::new(),
            build_state: super::new_build_state(),
        }
    }

    /// Create a builder for constructing an immutable plugin registry
    ///
    /// # Example
    ///
    /// ```ignore
    /// use my_framework_plugins::MyPlugin;
    ///
    /// let registry = PluginRegistry::builder()
    ///     .add(MyPlugin::new())
    ///     .build()?;
    /// ```
    pub fn builder() -> PluginRegistryBuilder {
        PluginRegistryBuilder::new()
    }

    /// Check if a block type is handled by a registered plugin.
    ///
    /// Extracts the block type (first word) from names like `"screen RegistrationForm"`
    /// before checking the handler registry.  Also checks ORM expression patterns so
    /// that `FrameworkBlock` nodes produced by the ORM path are correctly dispatched.
    pub fn handles(&self, block_name: &str) -> bool {
        // Extract block type (first word) from names like "screen RegistrationForm"
        let block_type = block_name.split_whitespace().next().unwrap_or(block_name);
        self.handlers.contains_key(block_type) || self.handles_as_expression(block_name)
    }

    /// Check whether a dotted name like `"User.find"` is handled by any plugin's
    /// ORM expression pattern (e.g., `"*.find:"`).
    ///
    /// Pattern matching rules:
    /// - Exact match: `"User.find:"` matches pattern `"User.find:"`
    /// - Glob match: pattern starting with `"*"` matches any identifier before the `.`
    ///   e.g., pattern `"*.find:"` matches `"User.find"`, `"Order.find"`, etc.
    ///
    /// Both the name and pattern may optionally include a trailing `:`.
    /// The name an expression block is matched under: without the trailing
    /// `:`, and for the call form (`db.queryAs(Item)`) without its argument
    /// list, so a plugin declaring `db.queryAs` handles `db.queryAs(Item):`.
    fn expression_pattern_name(name: &str) -> &str {
        let name = name.trim_end_matches(':');
        match name.find('(') {
            Some(open) if name.ends_with(')') => &name[..open],
            _ => name,
        }
    }

    pub fn handles_as_expression(&self, name: &str) -> bool {
        let name_clean = Self::expression_pattern_name(name);

        // Exact match (strip trailing colon from both sides)
        if self
            .expression_handlers
            .keys()
            .any(|p| p.trim_end_matches(':') == name_clean)
        {
            return true;
        }

        // Glob match: pattern starting with '*'
        for pattern in self.expression_handlers.keys() {
            let pat = pattern.trim_end_matches(':');
            if let Some(suffix) = pat.strip_prefix('*') {
                if name_clean.ends_with(suffix) {
                    return true;
                }
            }
        }

        false
    }

    /// Return the plugin that handles an ORM expression name (e.g., `"User.find"`),
    /// or `None` if no plugin claims it.
    ///
    /// Uses the same pattern-matching rules as [`handles_as_expression`].
    pub fn get_expression_handler(&self, name: &str) -> Option<&Arc<dyn FrameworkPlugin>> {
        let name_clean = Self::expression_pattern_name(name);

        // Exact match first
        for (pattern, handler) in &self.expression_handlers {
            if pattern.trim_end_matches(':') == name_clean {
                return Some(handler);
            }
        }

        // Glob match
        for (pattern, handler) in &self.expression_handlers {
            let pat = pattern.trim_end_matches(':');
            if let Some(suffix) = pat.strip_prefix('*') {
                if name_clean.ends_with(suffix) {
                    return Some(handler);
                }
            }
        }

        None
    }

    /// Get the plugin that handles a specific block type
    ///
    /// Extracts the block type (first word) from names like "screen RegistrationForm"
    /// before looking up the handler.
    pub fn get_handler(&self, block_name: &str) -> Option<&Arc<dyn FrameworkPlugin>> {
        let block_type = block_name.split_whitespace().next().unwrap_or(block_name);
        self.handlers.get(block_type)
    }

    /// Expand a framework block using the appropriate plugin (full version)
    ///
    /// Returns a PluginExpansion that can include start functions and other definitions.
    pub fn expand_full(
        &self,
        block: &FrameworkBlock,
    ) -> Result<super::PluginExpansion, PluginError> {
        // Extract block type (first word) from names like "screen RegistrationForm"
        let block_type = block.name.split_whitespace().next().unwrap_or(&block.name);
        let handler = self
            .handlers
            .get(block_type)
            .or_else(|| self.get_expression_handler(&block.name))
            .ok_or_else(|| PluginError::UnknownBlockType {
                block_name: block.name.clone(),
                location: block.location.clone(),
            })?;

        // Validate first
        handler.validate(block).map_err(|e| match e {
            // Already names the plugin and location.
            PluginError::ValidationFailed { .. } => e,
            other => PluginError::ValidationFailed {
                plugin_name: handler.name().to_string(),
                message: other.to_string(),
                location: block.location.clone(),
            },
        })?;

        // Then expand with full result
        handler.expand_full(block).map_err(|e| match e {
            // Already names the plugin, block and location.
            PluginError::ExpansionFailed { .. } => e,
            other => PluginError::ExpansionFailed {
                plugin_name: handler.name().to_string(),
                block_name: block.name.clone(),
                message: other.to_string(),
                location: block.location.clone(),
            },
        })
    }

    /// Get list of registered plugin names
    pub fn registered_plugins(&self) -> &[String] {
        &self.registered_plugins
    }

    /// Iterate every registered plugin once, in load order.
    pub fn iter_unique_plugins(&self) -> impl Iterator<Item = &Arc<dyn FrameworkPlugin>> {
        self.plugins.iter()
    }

    /// Check if the registry has any plugins registered
    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }

    /// Get all bridge functions from loaded plugins
    ///
    /// Bridge functions are runtime-provided functions declared in plugin.toml [bridge] sections.
    /// These functions (e.g., _db_query, _db_execute) need to be registered with the compiler
    /// so that code calling them can be type-checked and compiled correctly.
    ///
    /// # Example
    /// ```ignore
    /// let registry = loader.load_plugins(&["frame.data"])?;
    /// for func in registry.bridge_functions() {
    ///     // Register _db_query, _db_execute, etc.
    ///     builtin_registry.register_bridge_function(func);
    /// }
    /// ```
    pub fn bridge_functions(&self) -> &[BridgeFunction] {
        &self.bridge_functions
    }

    /// Check if a function name is a bridge function
    pub fn is_bridge_function(&self, name: &str) -> bool {
        self.bridge_functions.iter().any(|f| f.name == name)
    }

    /// Get a bridge function by name (unit-test seam)
    #[cfg(test)]
    pub fn get_bridge_function(&self, name: &str) -> Option<&BridgeFunction> {
        self.bridge_functions.iter().find(|f| f.name == name)
    }

    /// Enumerate every loaded bridge function that registers a request-handler
    /// at call time — one whose plugin.toml entry sets
    /// `registers_handler_at_arg = <n>`.
    ///
    /// Returns pairs `(bridge_name, handler_arg_index)` used by
    /// `hir::validation::ValidationContext::collect_plugin_registered_handlers`
    /// to recognize plugin-emitted route handlers as legitimate
    /// request-context sites (CONC002). Empty when no loaded plugin declares
    /// any such bridge.
    ///
    /// Fixes ARCH-CONC002-HARDCODES-HTTP-ROUTE (dashboard fp 12ce9f522815).
    pub fn handler_registering_bridges(&self) -> Vec<(String, usize)> {
        self.bridge_functions
            .iter()
            .filter_map(|bf| {
                bf.registers_handler_at_arg
                    .map(|idx| (bf.name.clone(), idx))
            })
            .collect()
    }

    /// Run every loaded plugin's `assemble` hook, in load order, and merge
    /// the outputs. Called once per compilation after source discovery but
    /// before parsing. Injected sources are appended; transformed sources are
    /// merged (the later-loaded plugin wins for duplicate paths).
    ///
    /// Returns `(combined_output, errors)`:
    /// - `combined_output` aggregates successful plugins' contributions so a
    ///   single broken plugin does not erase work from the rest.
    /// - `errors` carries every per-plugin `Err` so the caller can decide
    ///   whether to fail the build (default) or downgrade to a diagnostic.
    ///
    /// Prior behaviour silently discarded `Err` results, producing builds
    /// that "succeeded" with empty injected_sources / transformed_sources —
    /// the failure mode tracked as COMPILER-ASSEMBLE-ERROR-SWALLOWED. Every
    /// caller MUST inspect the returned error vec.
    pub fn run_assemble_hooks(
        &self,
        input: &crate::plugins::plugin_abi::AssembleInput,
    ) -> (
        crate::plugins::plugin_abi::AssembleOutput,
        Vec<(String, PluginError)>,
    ) {
        use crate::plugins::plugin_abi::AssembleOutput;

        let mut combined = AssembleOutput::default();
        let mut errors: Vec<(String, PluginError)> = Vec::new();
        for plugin in &self.plugins {
            let plugin_name = plugin.name().to_string();
            match plugin.assemble(input) {
                Ok(output) => {
                    tracing::debug!(
                        plugin = %plugin_name,
                        injected = output.injected_sources.len(),
                        transformed = output.transformed_sources.len(),
                        "plugin assemble produced",
                    );
                    combined.injected_sources.extend(output.injected_sources);
                    combined
                        .transformed_sources
                        .extend(output.transformed_sources);
                }
                Err(e) => {
                    tracing::error!(
                        plugin = %plugin_name,
                        error = %e,
                        "plugin assemble failed; the build will surface this as a compile error",
                    );
                    errors.push((plugin_name, e));
                }
            }
        }
        (combined, errors)
    }

    /// Plugin Contracts v2 — replace the registry's per-build state container.
    /// Called by `WasmPluginLoader::load_plugins_with_build_state` after
    /// every adapter has been wired so the registry can hand the same `Arc`
    /// to the build orchestrator at end of build.
    /// See `contracts/lifecycle.md` §2.5.
    pub fn set_build_state(&mut self, state: super::BuildState) {
        self.build_state = state;
    }

    /// Plugin Contracts v2 — borrow the shared per-build state for snapshotting
    /// into the build context or `build-manifest.json`.
    pub fn build_state(&self) -> &super::BuildState {
        &self.build_state
    }

    /// Plugin Contracts v2 — true when any loaded plugin's manifest declares
    /// the given lifecycle slot. Used by the build orchestration to decide
    /// whether a slot's downstream effects should fire (e.g. preserving the
    /// expander's client_init contribution instead of clearing client _start).
    /// See contracts/lifecycle.md §3.
    pub fn any_plugin_declares_lifecycle_slot(&self, slot_name: &str) -> bool {
        self.manifests
            .values()
            .any(|m| m.lifecycle.slot_export(slot_name).is_some())
    }

    /// Plugin Contracts v2 — invoke a lifecycle slot across every registered
    /// plugin in load order and return the contributed code per plugin.
    /// See foundation/spec/framework/contracts/lifecycle.md §2, §3.
    ///
    /// Each plugin sees a fresh snapshot of the shared per-build state taken
    /// just before dispatch, so reads of `frame.ui:components` etc. reflect
    /// writes performed earlier in this build (the per-file `expand_block`
    /// pass that populates the keystore via `_build_state_set`). The
    /// caller's `context` is cloned and the snapshot is stamped into the
    /// clone — the caller's context is never mutated.
    ///
    /// Plugins that have not declared the slot in their manifest are skipped.
    /// A failing slot fails the build: dropping its contribution would leave
    /// the program without helpers or init code the plugin's other output
    /// depends on.
    pub fn invoke_lifecycle_slot(
        &self,
        slot_name: &str,
        context: &super::BuildContext,
    ) -> Result<Vec<super::PluginExpansion>, PluginError> {
        Ok(self
            .invoke_lifecycle_slot_by_plugin(slot_name, context)?
            .into_iter()
            .map(|(_, expansion)| expansion)
            .collect())
    }

    /// `invoke_lifecycle_slot`, with each contribution paired with the name
    /// of the plugin that produced it (so its output can be checked against
    /// that plugin's declared bridge functions).
    pub fn invoke_lifecycle_slot_by_plugin(
        &self,
        slot_name: &str,
        context: &super::BuildContext,
    ) -> Result<Vec<(String, super::PluginExpansion)>, PluginError> {
        // Take a fresh snapshot of the build state into a per-dispatch
        // context clone. Without this, `context.build_state` stays as
        // whatever the caller passed in (typically an empty map from
        // `BuildContext::new()`), and slots like `emit_ui_client_init`
        // that read `build_state.frame.ui:components` see nothing —
        // even though `_build_state_set` writes performed during the
        // earlier per-file expand pass have populated the shared Arc.
        // That gap is the root cause of HYDRATE_AUTO.
        let mut snapshotted = context.clone();
        snapshotted.snapshot_build_state(&self.build_state);

        let mut results = Vec::new();
        for plugin in &self.plugins {
            // Skip plugins that did not declare the slot. Avoids spinning up
            // a wasmtime instance for every (plugin, slot) pair.
            let declared = self
                .manifests
                .get(plugin.name())
                .is_some_and(|m| m.lifecycle.slot_export(slot_name).is_some());
            if !declared {
                continue;
            }
            results.push((
                plugin.name().to_string(),
                plugin.invoke_lifecycle_slot(slot_name, &snapshotted)?,
            ));
        }
        Ok(results)
    }

    /// Plugin Contracts v2 — return resolved callback contracts from every
    /// loaded plugin's `[bridge.functions.callback]` blocks. Used to populate
    /// the `callbacks` field in `build-manifest.json` so hosts can read the
    /// dispatch contract without re-parsing every plugin.toml.
    /// See foundation/spec/framework/contracts/bridge-host-classes.md §4.
    pub fn callback_contracts(&self) -> Vec<crate::build_manifest::CallbackContract> {
        let mut out = Vec::new();
        for (declaring_plugin, manifest) in &self.manifests {
            for bridge in &manifest.bridge.functions {
                let Some(cb) = &bridge.callback else {
                    continue;
                };
                out.push(crate::build_manifest::CallbackContract {
                    bridge: bridge.name.clone(),
                    purpose: cb.purpose.clone(),
                    plugin_target: cb.plugin_target.clone(),
                    discovery: cb.discovery.clone(),
                    export_pattern: cb.export_pattern.clone(),
                    fallback: cb.fallback.clone(),
                    declared_by_plugin: declaring_plugin.clone(),
                });
            }
        }
        out
    }

    /// Generic shorthand table (plugin-contract.md §4.5): type name →
    /// `instance_class` template for every loaded plugin type that declares
    /// one. `Name<Arg>` resolves to the template with `{T}` set to `Arg`.
    pub fn generic_instance_classes(&self) -> std::collections::HashMap<String, String> {
        self.loaded_manifests()
            .values()
            .flat_map(|m| m.language.types.iter())
            .filter_map(|t| {
                t.instance_class
                    .as_ref()
                    .map(|template| (t.name.clone(), template.clone()))
            })
            .collect()
    }

    /// The plugin language functions backed by an emitted helper
    /// (`maps_to_helper`, no `maps_to`), with what a call needs before the
    /// helper's own parameter list applies: whether the first argument is
    /// the request (`request = true`) and the declared defaults.
    pub fn language_helper_calls(
        &self,
    ) -> std::collections::HashMap<String, crate::hir::hir_builder::LanguageHelperCall> {
        let mut map = std::collections::HashMap::new();
        for manifest in self.loaded_manifests().values() {
            for func in &manifest.language.functions {
                if func.maps_to.is_some() || func.removed.is_some() {
                    continue;
                }
                if let Some(helper) = &func.maps_to_helper {
                    map.insert(
                        func.name.clone(),
                        crate::hir::hir_builder::LanguageHelperCall {
                            helper: helper.clone(),
                            request: func.request,
                            param_defaults: func.param_defaults.clone(),
                            param_names: func.param_names.clone(),
                        },
                    );
                }
            }
        }
        map
    }

    /// Every loaded plugin manifest keyed by plugin name, in plugin-load
    /// order (the order of the `plugins:` declaration). Order-sensitive
    /// consumers such as artifact orchestration rely on this.
    pub fn loaded_manifests(&self) -> &IndexMap<String, PluginManifest> {
        &self.manifests
    }

    /// Find a registered plugin that declares `[exports].process_html` in its
    /// manifest. Returned plugin can be asked to convert a raw HTML page into
    /// Clean Language source via `FrameworkPlugin::process_html`.
    ///
    /// Returns `None` if no loaded plugin processes HTML — the compiler then
    /// reports a configuration error rather than silently feeding raw HTML
    /// into the Clean parser (which produced `SYN001` historically).
    pub fn find_html_processor(&self) -> Option<&Arc<dyn FrameworkPlugin>> {
        // First plugin, in load order, whose manifest declares the export. A
        // plugin registered without a manifest declares no exports.
        self.plugins.iter().find(|p| {
            self.manifests
                .get(p.name())
                .is_some_and(|m| m.exports.process_html.is_some())
        })
    }

    /// Resolve the highest memory tier declared by any active plugin.
    ///
    /// Returns `Ok(Some(tier))` if at least one plugin declares a `[memory] tier`,
    /// `Ok(None)` if no plugin declares one, or `Err` if a plugin declares an
    /// unknown tier string (build-time error per MEMORY_POLICY.md §3.1 rule 3).
    pub fn resolve_plugin_memory_tier(
        &self,
    ) -> Result<Option<crate::MemoryTier>, crate::error::CompilerError> {
        let mut max_tier: Option<crate::MemoryTier> = None;

        for (plugin_name, manifest) in &self.manifests {
            if let Some(ref tier_str) = manifest.memory.tier {
                let tier = crate::MemoryTier::from_str(tier_str).ok_or_else(|| {
                    crate::error::CompilerError::PluginError {
                        message: format!(
                            "Plugin '{}' declares unknown memory tier '{}'. \
                                 Valid values: embedded, minimal, standard, heavy, canvas",
                            plugin_name, tier_str
                        ),
                        location: None,
                    }
                })?;
                tracing::debug!(
                    plugin = %plugin_name,
                    tier = %tier,
                    "Plugin declares memory tier"
                );
                max_tier = Some(max_tier.map_or(tier, |prev| std::cmp::max(prev, tier)));
            }
        }

        Ok(max_tier)
    }

    // ========================================================================
    // Permission Enforcement Methods
    // ========================================================================

    /// Get the set of bridge function names that a plugin is allowed to call.
    ///
    /// Returns `None` when the plugin is not registered, or `Some(&HashSet<String>)`
    /// with the declared bridge function names.
    pub fn plugin_allowed_functions(&self, plugin_name: &str) -> Option<&HashSet<String>> {
        self.plugin_permissions.get(plugin_name)
    }

    /// Build a mapping from language function names to bridge function names.
    ///
    /// Each entry maps a dot-notation language API name (e.g. `"db.query"`,
    /// `"req.param"`) to the underscore-prefixed WASM bridge name
    /// (e.g. `"_db_query"`, `"_req_param"`).
    ///
    /// The mapping is derived in priority order:
    /// 1. Explicit `maps_to` field on the `[[language.functions]]` entry.
    /// 2. Convention: replace `.` with `_` and prepend `_`
    ///    (`req.param` → `_req_param`).  Only accepted when the derived name
    ///    is declared in the same plugin's `[bridge]` section.
    /// 3. The plugin's `[aliases]` section (`clean_name` → `bridge_name`),
    ///    for names no convention derives. Fills gaps only.
    /// 4. Explicit `aliases = [...]` list on the canonical
    ///    `foundation/spec/platform/function-registry.toml` entry.
    ///    This covers bridges that the compiler registers directly (e.g. via
    ///    `codegen_module_builder.rs`) without a matching plugin manifest
    ///    entry, and lets new byte-safe bridges add their language surface by
    ///    editing only the registry (no codegen changes required).
    ///
    /// Language functions that cannot be resolved to a bridge function are
    /// silently omitted — they are treated as LSP-only (hover, completions).
    /// The `registered_literal` rules of the loaded plugins' language
    /// functions, each with the names a call to the function goes by (the
    /// language name and its `maps_to_helper`).
    pub fn registered_literal_rules(
        &self,
    ) -> Vec<(
        Vec<String>,
        crate::plugins::plugin_abi::RegisteredLiteralRule,
    )> {
        let mut rules = Vec::new();
        for manifest in self.manifests.values() {
            for func in &manifest.language.functions {
                if let Some(rule) = &func.registered_literal {
                    let mut names = vec![func.name.clone()];
                    names.extend(func.maps_to_helper.clone());
                    rules.push((names, rule.clone()));
                }
            }
        }
        rules
    }

    pub fn language_to_bridge_map(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        // Names some plugin mapped with an explicit `maps_to`. A
        // convention-derived mapping from another plugin never replaces one
        // of these: frame.server's `feed.close` → `_sse_close` must not be
        // overridden by frame.client's convention `feed.close` →
        // `_feed_close`, whichever manifest happens to be visited last.
        let mut explicit: HashSet<String> = HashSet::new();

        for manifest in self.manifests.values() {
            // Build the set of bridge function names declared by this plugin
            let bridge_names: HashSet<&str> = manifest
                .bridge
                .functions
                .iter()
                .map(|f| f.name.as_str())
                .collect();

            // Phase 1: Explicit [language].functions entries (highest priority)
            for func in &manifest.language.functions {
                if func.removed.is_some() || func.maps_to_helper.is_some() && func.maps_to.is_none()
                {
                    // A removed name gets no alias, and a helper-backed name
                    // reaches its helper (`language_to_helper_map`), never a
                    // bridge that happens to share its spelling.
                    explicit.insert(func.name.clone());
                    continue;
                }
                if let Some(ref bridge_name) = func.maps_to {
                    // Explicit override always wins
                    map.insert(func.name.clone(), bridge_name.clone());
                    explicit.insert(func.name.clone());
                } else {
                    // Convention: "req.param" → "_req_param"
                    let conventional = format!("_{}", func.name.replace('.', "_"));
                    if bridge_names.contains(conventional.as_str())
                        && !explicit.contains(&func.name)
                    {
                        map.insert(func.name.clone(), conventional);
                    }
                }
            }

            // Phase 2: Auto-derive dot-notation aliases from ALL bridge functions
            // whose names follow the "_namespace_method" convention.
            // e.g. "_http_respond" → "http.respond"
            // Also generate camelCase variants: "_auth_get_session" → "auth.getSession"
            // Skip if already mapped in phase 1.
            for bf in &manifest.bridge.functions {
                if let Some(stripped) = bf.name.strip_prefix('_') {
                    if let Some(underscore_pos) = stripped.find('_') {
                        let namespace = &stripped[..underscore_pos];
                        let method = &stripped[underscore_pos + 1..];
                        // snake_case variant: "auth.get_session"
                        let dot_name = format!("{}.{}", namespace, method);
                        map.entry(dot_name).or_insert_with(|| bf.name.clone());
                        // camelCase variant: "auth.getSession"
                        if method.contains('_') {
                            let camel_method = snake_to_camel(method);
                            let camel_dot_name = format!("{}.{}", namespace, camel_method);
                            map.entry(camel_dot_name).or_insert_with(|| bf.name.clone());
                        }
                    }
                }
            }
        }

        // Phase 2b: the plugin's `[aliases]` section. It names language calls
        // that no convention derives (frame.locale's `locale.current` →
        // `_i18n_locale`), so without it those call sites never reach their
        // bridge import. Entries fill gaps only: an explicit `maps_to` or a
        // convention mapping from phases 1-2 keeps its target, which leaves
        // cross-plugin precedence (frame.server's `live.send` → `_ws_send`
        // over frame.client's `_live_send`) as it was.
        for manifest in self.manifests.values() {
            for alias in &manifest.aliases.functions {
                map.entry(alias.clean_name.clone())
                    .or_insert_with(|| alias.bridge_name.clone());
            }
        }

        // Phase 3: Registry-level aliases.
        //
        // The canonical function-registry.toml lists dot-notation aliases on
        // every bridge that has one. Some bridges (e.g. `_req_body_bytes`,
        // `_fs_write_bytes`) are registered directly by the compiler in
        // `codegen_module_builder.rs` and never appear in a plugin manifest's
        // `[bridge]` section — Phase 2 therefore can't see them. Consult the
        // registry so those aliases still reach the codegen resolver.
        //
        // We use `or_insert_with` so plugin-declared mappings win over the
        // registry copy (the plugin manifest is authoritative for anything it
        // covers). Load failures are silently ignored — a missing registry is
        // reported through the separate validation path.
        if let Ok(idx) = crate::plugins::registry_loader::RegistryIndex::load() {
            for reg_fn in idx.functions() {
                for alias in &reg_fn.aliases {
                    map.entry(alias.clone())
                        .or_insert_with(|| reg_fn.name.clone());
                }
            }
        }

        // Names a plugin removed or backs with a helper never take an alias
        // from phases 2-3.
        let reserved: HashSet<String> = self
            .manifests
            .values()
            .flat_map(|m| m.language.functions.iter())
            .filter(|f| f.removed.is_some() || f.maps_to_helper.is_some() && f.maps_to.is_none())
            .map(|f| f.name.clone())
            .collect();
        map.retain(|name, _| !reserved.contains(name));

        map
    }

    /// Returns all `[[language.functions]]` entries across loaded plugins,
    /// keyed by the language function name.  Used by the compiler to apply
    /// `params`, `returns`, and `param_defaults` overrides when registering
    /// language-alias external functions.
    pub fn language_function_defs(&self) -> HashMap<String, &crate::plugins::PluginFunctionDef> {
        let mut map = HashMap::new();
        for manifest in self.manifests.values() {
            for func in &manifest.language.functions {
                map.entry(func.name.clone()).or_insert(func);
            }
        }
        map
    }

    /// Build a mapping from language function names to plugin-emitted helper
    /// function names for `[[language.functions]]` entries that declare
    /// `maps_to_helper`.
    ///
    /// This resolves the "third path" for language APIs whose implementation is
    /// a Clean-language wrapper the plugin generates during framework-block
    /// expansion (via `_batch_func` + `_emit_helpers_batch`, or by pushing onto
    /// `expansion.functions`), rather than a direct bridge call.
    ///
    /// Example: `auth.jwt.sign` → `jwt_sign` — the plugin emits `jwt_sign` as a
    /// user-level function that reads `__jwt_secret` / `__jwt_alg` before
    /// delegating to `_jwt_sign`; without this mapping the language name is
    /// dropped as "LSP-only" and the call site fails with SEM007 in the
    /// resolver / "not found in function map" in codegen.
    pub fn language_to_helper_map(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        for manifest in self.manifests.values() {
            for func in &manifest.language.functions {
                if let Some(ref helper) = func.maps_to_helper {
                    // Explicit `maps_to` always wins — don't shadow a real
                    // bridge alias with a helper hop.
                    if func.maps_to.is_some() {
                        continue;
                    }
                    map.insert(func.name.clone(), helper.clone());
                }
            }
        }
        map
    }

    /// The namespaces of the language names a plugin removed (`schedule` of
    /// frame.jobs' `schedule.cron`, decision JOB-13), so a call there reaches
    /// the resolver, which names the form to write.
    pub fn removed_language_namespaces(&self) -> HashSet<String> {
        self.manifests
            .values()
            .flat_map(|manifest| manifest.language.functions.iter())
            .filter(|func| func.removed.is_some())
            .filter_map(|func| func.name.split_once('.').map(|(ns, _)| ns.to_string()))
            .collect()
    }

    /// The plugin that declares each `maps_to_helper` language function
    /// (language name -> plugin name), so a call whose helper the plugin did
    /// not emit can name the plugin in its diagnostic.
    pub fn language_helper_owners(&self) -> HashMap<String, String> {
        let mut map = HashMap::new();
        for (plugin_name, manifest) in &self.manifests {
            for func in &manifest.language.functions {
                if func.maps_to_helper.is_some() && func.maps_to.is_none() {
                    map.insert(func.name.clone(), plugin_name.clone());
                }
            }
        }
        map
    }

    /// Look up which plugin declared ownership of a given bridge function.
    ///
    /// Scans all manifests and returns the first plugin name whose `[bridge]`
    /// section lists a function with the given name.  Returns `None` if no
    /// manifest claims the function.
    pub fn bridge_function_owner(&self, function_name: &str) -> Option<&str> {
        for (plugin_name, allowed) in &self.plugin_permissions {
            if allowed.contains(function_name) {
                return Some(plugin_name.as_str());
            }
        }
        None
    }

    // ========================================================================
    // Language Server Protocol (LSP) Aggregation Methods
    // ========================================================================

    /// Get all block keywords that plugins handle
    ///
    /// Returns just the block handler names (e.g., "data", "endpoints", "screen")
    /// without the additional DSL keywords. This is used by the parser to recognize
    /// plugin-defined keywords that don't require colons.
    ///
    /// # Returns
    /// A vector of block keyword strings that plugins handle
    ///
    /// # Example
    /// ```ignore
    /// let registry = PluginRegistry::builder()
    ///     .add(DataPlugin::new())  // Handles "data"
    ///     .add(HttpPlugin::new())  // Handles "endpoints"
    ///     .build()?;
    ///
    /// let keywords = registry.get_all_block_keywords();
    /// // Returns: ["data", "endpoints"]
    /// ```
    pub fn get_all_block_keywords(&self) -> Vec<String> {
        let mut keywords: Vec<String> = self.handlers.keys().cloned().collect();
        // Statement-level expression blocks claimed by name (e.g. frame.data's
        // `transaction:`) open a plugin block inside a function body just like
        // a block keyword. Wildcard (`*.find:`) and dotted (`db.query:`)
        // patterns are recognized by their own syntax and are not keywords.
        for pattern in self.expression_handlers.keys() {
            let name = pattern.trim_end_matches(':');
            if !name.is_empty()
                && !name.contains('*')
                && !name.contains('.')
                && !keywords.iter().any(|k| k == name)
            {
                keywords.push(name.to_string());
            }
        }
        // Plugin fragments parsed by `_emit_stmt_from_source` (endpoint
        // handler bodies) must see the same block keywords as source files.
        crate::parser::fragment::register_fragment_block_keywords(&keywords);
        keywords
    }

    /// The header attributes each plugin block accepts before its colon
    /// (`[blocks.<name>].attributes`), keyed by block name. Blocks without
    /// header attributes are left out.
    pub fn get_block_header_attributes(&self) -> HashMap<String, Vec<String>> {
        let mut attributes = HashMap::new();
        for (block_name, plugin) in &self.handlers {
            let names = plugin.block_header_attributes(block_name);
            if !names.is_empty() {
                attributes.insert(block_name.clone(), names.to_vec());
            }
        }
        crate::parser::fragment::register_fragment_block_header_attributes(&attributes);
        attributes
    }

    /// Get completions for a specific block type
    ///
    /// Delegates to the plugin that handles the given block type.
    ///
    /// # Arguments
    /// * `block_name` - The block type (e.g., "endpoints")
    /// * `ctx` - Context about the current editing position
    ///
    /// # Returns
    /// List of completion items, or empty if no plugin handles the block
    pub fn get_completions(
        &self,
        block_name: &str,
        ctx: &PluginLspContext,
    ) -> Vec<PluginCompletionItem> {
        if let Some(plugin) = self.handlers.get(block_name) {
            plugin.get_completions(ctx)
        } else {
            Vec::new()
        }
    }

    /// Get completions for all plugins (for top-level completion)
    ///
    /// Returns block-level completions (the block names themselves).
    ///
    /// # Returns
    /// Completion items for all registered block types
    pub fn get_block_completions(&self) -> Vec<PluginCompletionItem> {
        let mut completions = Vec::new();
        let mut seen_plugins = std::collections::HashSet::new();

        for (block_name, plugin) in &self.handlers {
            if seen_plugins.insert(plugin.name()) {
                completions.push(PluginCompletionItem {
                    label: format!("{}:", block_name),
                    kind: super::PluginCompletionKind::Keyword,
                    detail: Some(format!("Plugin: {}", plugin.name())),
                    documentation: Some(plugin.description().to_string()),
                    insert_text: Some(format!("{}:\n\t${{1:content}}", block_name)),
                    is_snippet: true,
                });
            }
        }

        completions
    }

    /// Get hover information for a keyword
    ///
    /// First checks if the keyword is a block name, then delegates to plugins.
    ///
    /// # Arguments
    /// * `keyword` - The word being hovered over
    /// * `block_name` - Optional: the block type context
    ///
    /// # Returns
    /// Hover information if found
    pub fn get_hover_info(
        &self,
        keyword: &str,
        block_name: Option<&str>,
    ) -> Option<PluginHoverInfo> {
        // Check if hovering over a block name
        if let Some(plugin) = self.handlers.get(keyword) {
            return Some(PluginHoverInfo {
                content: format!(
                    "**{}:** Block\n\n{}\n\n*Plugin: {} v{}*",
                    keyword,
                    plugin.description(),
                    plugin.name(),
                    plugin.version()
                ),
            });
        }

        // If we're inside a block, delegate to that plugin
        if let Some(block) = block_name {
            if let Some(plugin) = self.handlers.get(block) {
                return plugin.get_hover_info(keyword);
            }
        }

        // Try all plugins (for keywords that might appear outside their blocks)
        for plugin in self.handlers.values() {
            if let Some(info) = plugin.get_hover_info(keyword) {
                return Some(info);
            }
        }

        None
    }

    /// Get diagnostics for a block's content
    ///
    /// Delegates to the plugin that handles the given block type.
    ///
    /// # Arguments
    /// * `block_name` - The block type (e.g., "endpoints")
    /// * `content` - The content inside the block
    ///
    /// # Returns
    /// List of diagnostics (errors, warnings, etc.)
    pub fn get_diagnostics(&self, block_name: &str, content: &str) -> Vec<PluginDiagnostic> {
        if let Some(plugin) = self.handlers.get(block_name) {
            plugin.get_diagnostics(content)
        } else {
            Vec::new()
        }
    }
}

impl fmt::Debug for PluginRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PluginRegistry")
            .field("registered_plugins", &self.registered_plugins)
            .field("handlers", &self.handlers.keys().collect::<Vec<_>>())
            .finish()
    }
}

/// Builder for creating an immutable PluginRegistry
///
/// This builder allows plugins to be added fluently, then builds
/// an immutable registry that cannot be modified after creation.
///
/// # Example
///
/// ```ignore
/// use my_framework_plugins::MyPlugin;
///
/// let registry = PluginRegistryBuilder::new()
///     .add(MyPlugin::new())
///     .build()?;
/// ```
pub struct PluginRegistryBuilder {
    plugins: Vec<Arc<dyn FrameworkPlugin>>,
    bridge_functions: Vec<BridgeFunction>,
    manifests: IndexMap<String, PluginManifest>,
    /// Accumulated permission allowlists (plugin name → allowed bridge function names)
    plugin_permissions: HashMap<String, HashSet<String>>,
    /// Override for the registry-conformance validation policy. `None` means
    /// fall back to `ValidationPolicy::from_env()` at `build()` time.
    validation_policy: Option<crate::plugins::registry_loader::ValidationPolicy>,
}

impl PluginRegistryBuilder {
    /// Create a new empty builder
    pub fn new() -> Self {
        Self {
            plugins: Vec::new(),
            bridge_functions: Vec::new(),
            manifests: IndexMap::new(),
            plugin_permissions: HashMap::new(),
            validation_policy: None,
        }
    }

    /// Override the registry-conformance validation policy for this build.
    /// Primarily for tests; production callers should use the
    /// `CLEAN_PLUGIN_REGISTRY_VALIDATION` env var.
    pub fn with_validation_policy(
        mut self,
        policy: crate::plugins::registry_loader::ValidationPolicy,
    ) -> Self {
        self.validation_policy = Some(policy);
        self
    }

    /// Add a plugin to the registry
    ///
    /// Plugins are validated for conflicts when `build()` is called.
    ///
    /// # Arguments
    /// * `plugin` - The plugin to add
    ///
    /// # Returns
    /// Self for method chaining
    pub fn add(mut self, plugin: impl FrameworkPlugin + 'static) -> Self {
        self.plugins.push(Arc::new(plugin));
        self
    }

    /// Add bridge functions from a plugin manifest
    ///
    /// Bridge functions are runtime-provided functions declared in plugin.toml [bridge] sections.
    ///
    /// # Arguments
    /// * `bridge` - The bridge section from a plugin manifest
    ///
    /// # Returns
    /// Self for method chaining
    pub fn add_bridge_functions(
        mut self,
        bridge: &crate::plugins::plugin_abi::PluginBridge,
    ) -> Self {
        self.bridge_functions.extend(bridge.functions.clone());
        self
    }

    /// Add a full plugin manifest for enforcement and path detection.
    ///
    /// In addition to storing the manifest this also builds the permission
    /// allowlist for the plugin from its `[bridge] functions` declarations.
    /// Plugins that declare no bridge functions receive an empty set, which
    /// means they are not permitted to call any bridge function.
    ///
    /// # Arguments
    /// * `name` - Plugin name
    /// * `manifest` - The full plugin manifest
    ///
    /// # Returns
    /// Self for method chaining
    pub fn add_manifest(mut self, name: String, manifest: PluginManifest) -> Self {
        // Build the permission allowlist from the manifest's bridge declarations.
        let allowed: HashSet<String> = manifest
            .bridge
            .functions
            .iter()
            .map(|f| f.name.clone())
            .collect();
        self.plugin_permissions.insert(name.clone(), allowed);
        self.manifests.insert(name, manifest);
        self
    }

    /// Build the immutable plugin registry
    ///
    /// This validates that there are no block type conflicts between plugins.
    ///
    /// # Returns
    /// * `Ok(PluginRegistry)` - The immutable registry
    /// * `Err(PluginError::RegistrationConflict)` - If plugins conflict
    ///
    /// # Example
    ///
    /// ```ignore
    /// use my_framework_plugins::MyPlugin;
    ///
    /// let registry = PluginRegistry::builder()
    ///     .add(MyPlugin::new())
    ///     .build()?;
    /// ```
    pub fn build(self) -> Result<PluginRegistry, PluginError> {
        let mut handlers = HashMap::new();
        let mut expression_handlers: HashMap<String, Arc<dyn FrameworkPlugin>> = HashMap::new();
        let mut registered_plugins = Vec::new();
        let mut plugins: Vec<Arc<dyn FrameworkPlugin>> = Vec::new();

        // Validate and register all plugins
        for plugin in self.plugins {
            let plugin_name = plugin.name().to_string();

            // A reserved name can never be a library block (PLUGIN024).
            if let Some(block_name) = plugin
                .handles()
                .iter()
                .find(|name| is_reserved_block_name(name))
            {
                return Err(PluginError::ReservedBlockName {
                    block_name: block_name.to_string(),
                    plugin_name,
                });
            }

            // Check for conflicts first
            for block_name in plugin.handles() {
                if let Some(existing) = handlers.get(*block_name) {
                    let existing_plugin: &Arc<dyn FrameworkPlugin> = existing;
                    return Err(PluginError::RegistrationConflict {
                        block_name: block_name.to_string(),
                        existing_plugin: existing_plugin.name().to_string(),
                        new_plugin: plugin_name,
                    });
                }
            }

            for pattern in plugin.expression_patterns() {
                if let Some(existing) = expression_handlers.get(pattern) {
                    return Err(PluginError::RegistrationConflict {
                        block_name: pattern.clone(),
                        existing_plugin: existing.name().to_string(),
                        new_plugin: plugin_name,
                    });
                }
            }

            for block_name in plugin.handles() {
                handlers.insert(block_name.to_string(), Arc::clone(&plugin));
            }
            for pattern in plugin.expression_patterns() {
                expression_handlers.insert(pattern.clone(), Arc::clone(&plugin));
            }

            registered_plugins.push(plugin_name);
            plugins.push(plugin);
        }

        // plugin-contract.md §1.2 rule 6: a bridge function name declared by
        // two plugins must carry one signature. Differing signatures make the
        // type checker and the code generator pick different declarations and
        // produce invalid WASM, so the build stops here, naming both plugins.
        // Identical redeclarations (the shipped frame.* plugins share several
        // host functions such as `_env_get`) stay accepted.
        let mut declared_by: HashMap<&str, (&String, &BridgeFunction)> = HashMap::new();
        for (declaring_plugin, manifest) in &self.manifests {
            for bridge in &manifest.bridge.functions {
                let Some((first_plugin, first)) = declared_by.get(bridge.name.as_str()) else {
                    declared_by.insert(bridge.name.as_str(), (declaring_plugin, bridge));
                    continue;
                };
                // Compare the WASM-level shape, not the spelling: `string`
                // and `ptr` (and `any`) are the same i32 pointer, so
                // frame.server's `_req_cookie -> string` and frame.auth's
                // `_req_cookie -> ptr` import the same function.
                use crate::plugins::registry_loader::{normalize_return, params_to_wasm_shape};
                let shape = |f: &BridgeFunction| {
                    (
                        params_to_wasm_shape(&f.params, f.expand_strings),
                        normalize_return(&f.returns),
                    )
                };
                if shape(first) != shape(bridge) {
                    let describe = |f: &BridgeFunction| {
                        format!(
                            "({}) -> {}{}",
                            f.params.join(", "),
                            f.returns,
                            if f.expand_strings {
                                " [expand_strings]"
                            } else {
                                ""
                            }
                        )
                    };
                    return Err(PluginError::ValidationFailed {
                        plugin_name: declaring_plugin.clone(),
                        message: format!(
                            "PLUGIN002: bridge function `{}` is declared by both `{}` {} and `{}` {} with incompatible signatures. Plugins may share a bridge function only when its WASM signature is the same (`string`, `ptr` and `any` are the same pointer).",
                            bridge.name,
                            first_plugin,
                            describe(first),
                            declaring_plugin,
                            describe(bridge),
                        ),
                        location: None,
                    });
                }
            }
        }

        // Plugin Contracts v2 — validate callback contracts.
        // For each [bridge.functions.callback] block:
        //   1. plugin_target must reference a loaded plugin (PLUGIN021).
        //   2. (bridge_function, purpose) must not collide across plugins (PLUGIN022).
        // See foundation/spec/framework/contracts/bridge-host-classes.md §4.
        //
        // "Loaded" includes plugins that supplied a manifest via `add_manifest`
        // even without a corresponding FrameworkPlugin object. The production
        // path through WasmPluginLoader populates both sets in lockstep, but
        // manifest-only setups (tests, lifecycle slot exploration) must still
        // pass validation.
        let loaded_names: std::collections::HashSet<&str> = registered_plugins
            .iter()
            .map(|s| s.as_str())
            .chain(self.manifests.keys().map(|s| s.as_str()))
            .collect();
        let mut seen_callbacks: HashMap<(String, String), String> = HashMap::new();
        for (declaring_plugin, manifest) in &self.manifests {
            for bridge in &manifest.bridge.functions {
                let Some(cb) = &bridge.callback else {
                    continue;
                };
                // §4 #1 — target plugin must be loaded.
                if !loaded_names.contains(cb.plugin_target.as_str()) {
                    return Err(PluginError::ValidationFailed {
                        plugin_name: declaring_plugin.clone(),
                        message: format!(
                            "PLUGIN021: bridge `{}` declares callback with plugin_target = `{}`, but that plugin is not loaded. Add it to plugins: in app.cln or remove the callback declaration.",
                            bridge.name, cb.plugin_target
                        ),
                        location: None,
                    });
                }
                // §4 #3 — no two callbacks may share (bridge, purpose).
                let key = (bridge.name.clone(), cb.purpose.clone());
                if let Some(prior) = seen_callbacks.get(&key) {
                    return Err(PluginError::ValidationFailed {
                        plugin_name: declaring_plugin.clone(),
                        message: format!(
                            "PLUGIN022: bridge `{}` purpose `{}` is declared by both `{}` and `{}`. A given (bridge, purpose) pair may have at most one callback contract.",
                            bridge.name, cb.purpose, prior, declaring_plugin
                        ),
                        location: None,
                    });
                }
                seen_callbacks.insert(key, declaring_plugin.clone());
            }
        }

        // Registry conformance validation — gated per-plugin via the
        // CLEAN_PLUGIN_REGISTRY_VALIDATION env var. Default (unset) is `all`:
        // every plugin manifest must match foundation/spec/platform/
        // function-registry.toml at WASM-shape level.
        //
        // Set explicitly to `"off"` for emergency triage when a brand-new
        // plugin/registry edit is mid-flight, or to a comma-separated allowlist
        // (e.g. `frame.data,frame.auth`) to narrow the scope. See
        // `registry_loader::ValidationPolicy` for the grammar.
        let policy = self
            .validation_policy
            .clone()
            .unwrap_or_else(crate::plugins::registry_loader::ValidationPolicy::from_env);
        if policy.is_active() {
            match crate::plugins::registry_loader::RegistryIndex::load() {
                Ok(idx) => {
                    let mut all_issues: Vec<String> = Vec::new();
                    let mut sorted_manifests: Vec<(&String, &PluginManifest)> =
                        self.manifests.iter().collect();
                    sorted_manifests.sort_by(|a, b| a.0.cmp(b.0));
                    for (plugin_name, manifest) in sorted_manifests {
                        if !policy.includes(plugin_name) {
                            continue;
                        }
                        for decl in &manifest.bridge.functions {
                            all_issues.extend(idx.check_bridge(plugin_name, decl));
                        }
                    }
                    if !all_issues.is_empty() {
                        return Err(PluginError::ValidationFailed {
                            plugin_name: "(registry)".to_string(),
                            message: format!(
                                "PLUGIN-REGISTRY-DRIFT: {} bridge function declaration(s) \
do not match foundation/spec/platform/function-registry.toml. \
Fix the plugin.toml entries or update the registry (with developer approval). \
To exclude a plugin from this check temporarily, narrow the \
CLEAN_PLUGIN_REGISTRY_VALIDATION allowlist:\n{}",
                                all_issues.len(),
                                all_issues.join("\n"),
                            ),
                            location: None,
                        });
                    }
                }
                Err(e) => {
                    return Err(PluginError::ValidationFailed {
                        plugin_name: "(registry)".to_string(),
                        message: format!(
                            "failed to load function-registry.toml: {e}. \
This is a compiler build issue, not a plugin issue."
                        ),
                        location: None,
                    });
                }
            }
        }

        Ok(PluginRegistry {
            handlers,
            expression_handlers,
            registered_plugins,
            plugins,
            bridge_functions: self.bridge_functions,
            manifests: self.manifests,
            build_state: super::new_build_state(),
            plugin_permissions: self.plugin_permissions,
        })
    }
}

impl Default for PluginRegistryBuilder {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::Statement;

    /// A plugin declaring the expression `db.queryAs` handles the call form
    /// `db.queryAs(Item):` (frame-data.ebnf §8 `typed_raw_query`).
    #[test]
    fn expression_pattern_name_drops_call_arguments() {
        assert_eq!(
            PluginRegistry::expression_pattern_name("db.queryAs(Item):"),
            "db.queryAs"
        );
        assert_eq!(
            PluginRegistry::expression_pattern_name("db.query:"),
            "db.query"
        );
        assert_eq!(
            PluginRegistry::expression_pattern_name("User.find"),
            "User.find"
        );
    }
    use crate::plugins::PluginResult;

    struct TestPlugin {
        name: &'static str,
        handles: &'static [&'static str],
    }

    impl FrameworkPlugin for TestPlugin {
        fn name(&self) -> &'static str {
            self.name
        }

        fn handles(&self) -> &'static [&'static str] {
            self.handles
        }

        fn expand(&self, block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
            // Simple test: return empty expansion
            let _ = block;
            Ok(vec![])
        }
    }

    // Updated: convergence decision 01-core-syntax.md 1.10 (PLUGIN024) — `test`
    // is a keyword, so a plugin may not register it; the fixtures use `greeting`.
    #[test]
    fn test_register_plugin() {
        let registry = PluginRegistry::builder()
            .add(TestPlugin {
                name: "test.plugin",
                handles: &["greeting"],
            })
            .build()
            .expect("a single plugin registers");

        assert!(registry.handles("greeting"));
        assert!(!registry.handles("unknown"));
    }

    #[test]
    fn test_registration_conflict() {
        let result = PluginRegistry::builder()
            .add(TestPlugin {
                name: "plugin1",
                handles: &["greeting"],
            })
            .add(TestPlugin {
                name: "plugin2",
                handles: &["greeting"],
            })
            .build();
        assert!(matches!(
            result,
            Err(PluginError::RegistrationConflict { .. })
        ));
    }

    #[test]
    fn test_expand_unknown_block() {
        let registry = PluginRegistry::builder().build().unwrap();
        let block = FrameworkBlock {
            name: "unknown".to_string(),
            content: "content".to_string(),
            attributes: vec![],
            location: None,
            body_location: None,
        };

        let result = registry.expand_full(&block);
        assert!(matches!(result, Err(PluginError::UnknownBlockType { .. })));
    }

    /// A plugin's expansion error already names the plugin, block and
    /// location; the registry passes it on instead of wrapping it again.
    #[test]
    fn test_expansion_error_is_wrapped_once() {
        struct FailingPlugin;
        impl FrameworkPlugin for FailingPlugin {
            fn name(&self) -> &'static str {
                "test.failing"
            }
            fn handles(&self) -> &'static [&'static str] {
                &["fail"]
            }
            fn expand(&self, block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
                Err(PluginError::ExpansionFailed {
                    plugin_name: "test.failing".to_string(),
                    block_name: block.name.clone(),
                    message: "boom".to_string(),
                    location: block.location.clone(),
                })
            }
        }
        let registry = PluginRegistry::builder()
            .add(FailingPlugin)
            .build()
            .unwrap();
        let block = FrameworkBlock {
            name: "fail".to_string(),
            content: String::new(),
            attributes: vec![],
            location: None,
            body_location: None,
        };
        let message = registry.expand_full(&block).unwrap_err().to_string();
        assert_eq!(
            message,
            "Plugin 'test.failing' failed to expand 'fail:': boom"
        );
    }

    #[test]
    fn test_bridge_function_registration() {
        use crate::plugins::plugin_abi::{BridgeFunction, PluginBridge};

        // Create bridge functions like they would come from plugin.toml
        let bridge = PluginBridge {
            functions: vec![
                BridgeFunction {
                    name: "_db_query".to_string(),
                    params: vec!["string".to_string(), "string".to_string()],
                    returns: "string".to_string(),
                    module: "env".to_string(),
                    description: Some("Execute SELECT query".to_string()),
                    expand_strings: true,
                    ..Default::default()
                },
                BridgeFunction {
                    name: "_db_execute".to_string(),
                    params: vec!["string".to_string(), "string".to_string()],
                    returns: "i32".to_string(),
                    module: "env".to_string(),
                    description: Some("Execute INSERT/UPDATE/DELETE".to_string()),
                    expand_strings: true,
                    ..Default::default()
                },
            ],
        };

        // Build registry with bridge functions
        let registry = PluginRegistryBuilder::new()
            .add_bridge_functions(&bridge)
            .build()
            .expect("Failed to build registry");

        // Verify bridge functions are registered
        assert_eq!(registry.bridge_functions().len(), 2);
        assert!(registry.is_bridge_function("_db_query"));
        assert!(registry.is_bridge_function("_db_execute"));
        assert!(!registry.is_bridge_function("_unknown"));

        // Verify the function properties
        let db_query = registry.get_bridge_function("_db_query").unwrap();
        assert_eq!(db_query.name, "_db_query");
        assert_eq!(db_query.params.len(), 2);
        assert_eq!(db_query.returns, "string");
        assert!(db_query.expand_strings);
    }

    #[test]
    fn test_language_to_bridge_map_convention() {
        use crate::plugins::plugin_abi::{
            BridgeFunction, PluginBridge, PluginCompatibility, PluginExports, PluginFunctionDef,
            PluginHandles, PluginInfo, PluginLanguage, PluginManifest,
        };

        // Build a manifest with bridge functions and matching language functions
        let manifest = PluginManifest {
            plugin: PluginInfo {
                name: "frame.data".to_string(),
                version: "1.0.0".to_string(),
                description: "Data plugin".to_string(),
                author: "Test".to_string(),
            },
            compatibility: PluginCompatibility::default(),
            handles: PluginHandles {
                blocks: vec!["data".to_string()],
                expressions: Vec::new(),
            },
            exports: PluginExports::default(),
            bridge: PluginBridge {
                functions: vec![
                    BridgeFunction {
                        name: "_db_query".to_string(),
                        params: vec!["string".to_string(), "string".to_string()],
                        returns: "string".to_string(),
                        module: "env".to_string(),
                        description: None,
                        expand_strings: true,
                        ..Default::default()
                    },
                    BridgeFunction {
                        name: "_db_execute".to_string(),
                        params: vec!["string".to_string(), "string".to_string()],
                        returns: "i32".to_string(),
                        module: "env".to_string(),
                        description: None,
                        expand_strings: true,
                        ..Default::default()
                    },
                ],
            },
            language: PluginLanguage {
                blocks: vec!["data".to_string()],
                keywords: vec![],
                types: vec![],
                functions: vec![
                    // Convention-based: "db.query" -> "_db_query"
                    PluginFunctionDef {
                        name: "db.query".to_string(),
                        signature: "db.query(sql, params) -> string".to_string(),
                        description: "Execute SELECT query".to_string(),
                        maps_to: None,
                        maps_to_helper: None,
                        params: None,
                        returns: None,
                        param_defaults: vec![],
                        registered_literal: None,
                        field: None,
                        json_args: vec![],
                        removed: None,
                        request: false,
                        param_names: vec![],
                    },
                    // Explicit override: "db.run" -> "_db_execute"
                    PluginFunctionDef {
                        name: "db.run".to_string(),
                        signature: "db.run(sql, params) -> integer".to_string(),
                        description: "Execute INSERT/UPDATE/DELETE".to_string(),
                        maps_to: Some("_db_execute".to_string()),
                        maps_to_helper: None,
                        params: None,
                        returns: None,
                        param_defaults: vec![],
                        registered_literal: None,
                        field: None,
                        json_args: vec![],
                        removed: None,
                        request: false,
                        param_names: vec![],
                    },
                    // No matching bridge: should not appear in the map
                    PluginFunctionDef {
                        name: "db.nonexistent".to_string(),
                        signature: "db.nonexistent() -> void".to_string(),
                        description: "No bridge counterpart".to_string(),
                        maps_to: None,
                        maps_to_helper: None,
                        params: None,
                        returns: None,
                        param_defaults: vec![],
                        registered_literal: None,
                        field: None,
                        json_args: vec![],
                        removed: None,
                        request: false,
                        param_names: vec![],
                    },
                ],
                completions: vec![],
                owns_paths: vec![],
            },
            ai: Default::default(),
            paths: Default::default(),
            enforcement: Default::default(),
            memory: Default::default(),
            build: Default::default(),
            lifecycle: Default::default(),
            artifacts: Vec::new(),
            aliases: Default::default(),
            blocks: Default::default(),
        };

        let registry = PluginRegistryBuilder::new()
            .with_validation_policy(crate::plugins::registry_loader::ValidationPolicy::Off)
            .add_manifest("frame.data".to_string(), manifest)
            .build()
            .expect("Failed to build registry");

        let map = registry.language_to_bridge_map();

        // Convention-derived mapping (phase 1)
        assert_eq!(map.get("db.query"), Some(&"_db_query".to_string()));
        // Explicit override (phase 1)
        assert_eq!(map.get("db.run"), Some(&"_db_execute".to_string()));
        // Auto-derived from bridge "_db_execute" (phase 2)
        assert_eq!(map.get("db.execute"), Some(&"_db_execute".to_string()));
        // Convention name that isn't a real bridge — must NOT appear.
        // (Registry-level aliases from the canonical function-registry.toml
        // also contribute mappings via phase 3, so we no longer assert on
        // the total size — the phase 1/2 entries above are what this test
        // guards.)
        assert!(!map.contains_key("db.nonexistent"));
    }

    #[test]
    fn test_language_to_bridge_map_routes_json_names_to_bridges() {
        // JSON is Layer 2 (stdlib-reference §8): `json.encode` and the other
        // JSON names auto-derive onto their `_json_*` bridges like every
        // other `_namespace_method` bridge — there is no pure-WASM path to
        // exclude them for.
        use crate::plugins::plugin_abi::{
            BridgeFunction, PluginBridge, PluginCompatibility, PluginExports, PluginHandles,
            PluginInfo, PluginLanguage, PluginManifest,
        };

        let manifest = PluginManifest {
            plugin: PluginInfo {
                name: "frame.server".to_string(),
                version: "1.0.0".to_string(),
                description: "Server plugin".to_string(),
                author: "Test".to_string(),
            },
            compatibility: PluginCompatibility::default(),
            handles: PluginHandles {
                blocks: vec!["server".to_string()],
                expressions: Vec::new(),
            },
            exports: PluginExports::default(),
            bridge: PluginBridge {
                functions: vec![
                    // JSON stdlib migration [P2-cont-2b] (compiler 0.33.138+):
                    // frame.server 2.9.7+ declares BOTH the pre-migration
                    // `_json_encode` shape (params=["string"] returns="string",
                    // expand_strings=true, for 2.9.5 backward compat) AND the
                    // Delivery-2 `_json_encode_v2` shape (params=["any"]
                    // returns="ptr"/"string"). The compiler-embedded registry
                    // lists both entries; the drift check exemption at
                    // registry_loader.rs:170 covers the legacy pair.
                    BridgeFunction {
                        name: "_json_encode".to_string(),
                        params: vec!["string".to_string()],
                        returns: "string".to_string(),
                        module: "env".to_string(),
                        description: None,
                        expand_strings: true,
                        ..Default::default()
                    },
                    BridgeFunction {
                        name: "_json_encode_v2".to_string(),
                        params: vec!["any".to_string()],
                        returns: "string".to_string(),
                        module: "env".to_string(),
                        description: None,
                        expand_strings: false,
                        ..Default::default()
                    },
                    BridgeFunction {
                        name: "_req_body".to_string(),
                        params: vec![],
                        returns: "string".to_string(),
                        module: "env".to_string(),
                        description: None,
                        expand_strings: false,
                        ..Default::default()
                    },
                ],
            },
            language: PluginLanguage {
                blocks: vec!["server".to_string()],
                keywords: vec![],
                types: vec![],
                functions: vec![],
                completions: vec![],
                owns_paths: vec![],
            },
            ai: Default::default(),
            paths: Default::default(),
            enforcement: Default::default(),
            memory: Default::default(),
            build: Default::default(),
            lifecycle: Default::default(),
            artifacts: Vec::new(),
            aliases: Default::default(),
            blocks: Default::default(),
        };

        let registry = PluginRegistryBuilder::new()
            .add_manifest("frame.server".to_string(), manifest)
            .build()
            .expect("Failed to build registry");

        let map_bridge = registry.language_to_bridge_map();

        // _req_body auto-derives unchanged.
        assert_eq!(map_bridge.get("req.body"), Some(&"_req_body".to_string()));
        // The JSON encode/decode names map to the bridge. Since [P2-cont-2b] the primary emission target
        // is the Delivery-2 `_json_encode_v2` bridge. The manifest declares
        // both `_json_encode` (legacy, for 2.9.5 back-compat) and
        // `_json_encode_v2` (Delivery-2). The embedded registry's Phase-3
        // alias resolves `json.encode` → `_json_encode_v2` (from the
        // `aliases = ["json.encode"]` on the v2 entry). Phase-2 auto-derive
        // from `_json_encode` also would resolve `json.encode` → `_json_encode`,
        // but Phase-3 or Phase-2 order is stable across builds — either
        // outcome is a valid v2-migration state so we accept both.
        let json_encode_target = map_bridge
            .get("json.encode")
            .expect("json.encode must resolve to a JSON bridge");
        assert!(
            json_encode_target == "_json_encode_v2" || json_encode_target == "_json_encode",
            "json.encode must map to _json_encode_v2 (preferred) or _json_encode (legacy); got {json_encode_target:?}"
        );
        // Note: `json.dataToText` and `json.prettyDataToText` don't auto-derive
        // from `_json_encode` alone (they aren't `_json_dataToText` /
        // `_json_prettyDataToText`) — they get their bridge assignment via the
        // registry-level alias phase (Phase 3) that reads
        // function-registry.toml's `aliases = ["json.dataToText"]` entries.
        // This test uses a minimal manifest so Phase 3 aliases aren't
        // exercised here; a separate integration test covers the full path.
    }

    /// FRAME-AUTH-JWT-HELPERS-UNREACHABLE regression: a `[[language.functions]]`
    /// entry with `maps_to_helper` (and no `maps_to`) must appear in the
    /// language-to-helper map so the resolver and codegen can route calls to the
    /// plugin-emitted helper function.
    #[test]
    fn test_language_to_helper_map_registers_maps_to_helper_entries() {
        use crate::plugins::plugin_abi::{
            BridgeFunction, PluginBridge, PluginCompatibility, PluginExports, PluginFunctionDef,
            PluginHandles, PluginInfo, PluginLanguage, PluginManifest,
        };

        let manifest = PluginManifest {
            plugin: PluginInfo {
                name: "frame.auth".to_string(),
                version: "2.4.0".to_string(),
                description: "Auth plugin".to_string(),
                author: "Test".to_string(),
            },
            compatibility: PluginCompatibility::default(),
            handles: PluginHandles {
                blocks: vec!["auth".to_string()],
                expressions: Vec::new(),
            },
            exports: PluginExports::default(),
            bridge: PluginBridge {
                functions: vec![BridgeFunction {
                    name: "_jwt_sign".to_string(),
                    params: vec![
                        "string".to_string(),
                        "string".to_string(),
                        "string".to_string(),
                    ],
                    returns: "string".to_string(),
                    module: "env".to_string(),
                    description: None,
                    expand_strings: true,
                    ..Default::default()
                }],
            },
            language: PluginLanguage {
                blocks: vec!["auth".to_string()],
                keywords: vec![],
                types: vec![],
                functions: vec![
                    // auth.jwt.sign delegates to the plugin-emitted `jwt_sign`
                    // helper (added to program.functions during auth: expansion).
                    PluginFunctionDef {
                        name: "auth.jwt.sign".to_string(),
                        signature: "auth.jwt.sign(claims)".to_string(),
                        description: "Sign JWT with configured secret".to_string(),
                        maps_to: None,
                        maps_to_helper: Some("jwt_sign".to_string()),
                        params: None,
                        returns: None,
                        param_defaults: vec![],
                        registered_literal: None,
                        field: None,
                        json_args: vec![],
                        removed: None,
                        request: false,
                        param_names: vec![],
                    },
                    // Explicit maps_to always wins over maps_to_helper.
                    PluginFunctionDef {
                        name: "jwt.sign".to_string(),
                        signature: "jwt.sign(payload, secret, algo)".to_string(),
                        description: "Raw JWT sign".to_string(),
                        maps_to: Some("_jwt_sign".to_string()),
                        maps_to_helper: Some("jwt_sign_should_be_ignored".to_string()),
                        params: None,
                        returns: None,
                        param_defaults: vec![],
                        registered_literal: None,
                        field: None,
                        json_args: vec![],
                        removed: None,
                        request: false,
                        param_names: vec![],
                    },
                    // Entries with neither maps_to nor maps_to_helper stay LSP-only.
                    PluginFunctionDef {
                        name: "auth.jwt.verify".to_string(),
                        signature: "auth.jwt.verify(token)".to_string(),
                        description: "Verify JWT".to_string(),
                        maps_to: None,
                        maps_to_helper: None,
                        params: None,
                        returns: None,
                        param_defaults: vec![],
                        registered_literal: None,
                        field: None,
                        json_args: vec![],
                        removed: None,
                        request: false,
                        param_names: vec![],
                    },
                ],
                completions: vec![],
                owns_paths: vec![],
            },
            ai: Default::default(),
            paths: Default::default(),
            enforcement: Default::default(),
            memory: Default::default(),
            build: Default::default(),
            lifecycle: Default::default(),
            artifacts: Vec::new(),
            aliases: Default::default(),
            blocks: Default::default(),
        };

        let registry = PluginRegistryBuilder::new()
            .with_validation_policy(crate::plugins::registry_loader::ValidationPolicy::Off)
            .add_manifest("frame.auth".to_string(), manifest)
            .build()
            .expect("Failed to build registry");

        let helper_map = registry.language_to_helper_map();
        assert_eq!(
            helper_map.get("auth.jwt.sign"),
            Some(&"jwt_sign".to_string()),
            "auth.jwt.sign must map to the plugin-emitted jwt_sign helper"
        );
        // Explicit maps_to takes precedence — the entry stays out of the helper map.
        assert!(
            !helper_map.contains_key("jwt.sign"),
            "explicit maps_to must win over maps_to_helper"
        );
        // No mapping declared → not in helper map (stays LSP-only).
        assert!(!helper_map.contains_key("auth.jwt.verify"));

        // The bridge alias for jwt.sign still resolves through the ordinary path.
        let bridge_map = registry.language_to_bridge_map();
        assert_eq!(bridge_map.get("jwt.sign"), Some(&"_jwt_sign".to_string()));
    }

    /// Helpers shared across the v2 callback validation tests below.
    mod v2_callback_helpers {
        use crate::plugins::plugin_abi::{
            BridgeCallback, BridgeFunction, PluginBridge, PluginCompatibility, PluginExports,
            PluginHandles, PluginInfo, PluginLanguage, PluginManifest,
        };

        pub(super) fn manifest_with_callback(
            plugin_name: &str,
            bridge_name: &str,
            callback: Option<BridgeCallback>,
        ) -> PluginManifest {
            PluginManifest {
                plugin: PluginInfo {
                    name: plugin_name.to_string(),
                    version: "1.0.0".to_string(),
                    description: String::new(),
                    author: String::new(),
                },
                compatibility: PluginCompatibility::default(),
                handles: PluginHandles {
                    blocks: vec![plugin_name.replace('.', "_")],
                    expressions: Vec::new(),
                },
                exports: PluginExports::default(),
                bridge: PluginBridge {
                    functions: vec![BridgeFunction {
                        name: bridge_name.to_string(),
                        params: vec!["string".to_string()],
                        returns: "string".to_string(),
                        module: "env".to_string(),
                        description: None,
                        expand_strings: true,
                        callback,
                        ..Default::default()
                    }],
                },
                language: PluginLanguage::default(),
                ai: Default::default(),
                paths: Default::default(),
                enforcement: Default::default(),
                memory: Default::default(),
                build: Default::default(),
                lifecycle: Default::default(),
                artifacts: Vec::new(),
                aliases: Default::default(),
                blocks: Default::default(),
            }
        }
    }

    #[test]
    fn test_v2_callback_validation_accepts_loaded_plugin_target() {
        use crate::plugins::plugin_abi::BridgeCallback;
        use v2_callback_helpers::manifest_with_callback;

        let frame_server = manifest_with_callback(
            "frame.server",
            "_ui_render_page",
            Some(BridgeCallback {
                purpose: "component_tag_render".to_string(),
                plugin_target: "frame.ui".to_string(),
                discovery: "exports_matching".to_string(),
                export_pattern: Some("{tagname}_render".to_string()),
                fallback: "passthrough".to_string(),
            }),
        );
        let frame_ui = manifest_with_callback("frame.ui", "_ui_event", None);

        let result = PluginRegistryBuilder::new()
            .with_validation_policy(crate::plugins::registry_loader::ValidationPolicy::Off)
            .add_manifest("frame.server".to_string(), frame_server)
            .add_manifest("frame.ui".to_string(), frame_ui)
            .build();

        assert!(result.is_ok(), "valid callback target must build cleanly");
    }

    #[test]
    fn test_v2_callback_validation_rejects_missing_plugin_target() {
        use crate::plugins::plugin_abi::BridgeCallback;
        use v2_callback_helpers::manifest_with_callback;

        let frame_server = manifest_with_callback(
            "frame.server",
            "_ui_render_page",
            Some(BridgeCallback {
                purpose: "component_tag_render".to_string(),
                plugin_target: "frame.does_not_exist".to_string(),
                discovery: "exports_matching".to_string(),
                export_pattern: Some("{tagname}_render".to_string()),
                fallback: "passthrough".to_string(),
            }),
        );

        let err = PluginRegistryBuilder::new()
            .add_manifest("frame.server".to_string(), frame_server)
            .build()
            .expect_err("missing plugin_target must fail to build");

        let msg = format!("{}", err);
        assert!(
            msg.contains("PLUGIN021"),
            "diagnostic must cite the error code; got: {}",
            msg
        );
        assert!(msg.contains("frame.does_not_exist"));
    }

    #[test]
    fn test_v2_callback_validation_rejects_conflict_across_plugins() {
        use crate::plugins::plugin_abi::BridgeCallback;
        use v2_callback_helpers::manifest_with_callback;

        let cb = BridgeCallback {
            purpose: "component_tag_render".to_string(),
            plugin_target: "frame.ui".to_string(),
            discovery: "exports_matching".to_string(),
            export_pattern: Some("{tagname}_render".to_string()),
            fallback: "passthrough".to_string(),
        };
        let plugin_a = manifest_with_callback("plugin.a", "_shared_bridge", Some(cb.clone()));
        let plugin_b = manifest_with_callback("plugin.b", "_shared_bridge", Some(cb));
        let frame_ui = manifest_with_callback("frame.ui", "_ui_event", None);

        let err = PluginRegistryBuilder::new()
            .add_manifest("plugin.a".to_string(), plugin_a)
            .add_manifest("plugin.b".to_string(), plugin_b)
            .add_manifest("frame.ui".to_string(), frame_ui)
            .build()
            .expect_err("conflicting (bridge, purpose) must fail to build");

        let msg = format!("{}", err);
        assert!(msg.contains("PLUGIN022"));
        assert!(msg.contains("_shared_bridge"));
        assert!(msg.contains("component_tag_render"));
    }

    #[test]
    fn test_v2_callback_contracts_accessor_returns_resolved_set() {
        use crate::plugins::plugin_abi::BridgeCallback;
        use v2_callback_helpers::manifest_with_callback;

        let frame_server = manifest_with_callback(
            "frame.server",
            "_ui_render_page",
            Some(BridgeCallback {
                purpose: "component_tag_render".to_string(),
                plugin_target: "frame.ui".to_string(),
                discovery: "exports_matching".to_string(),
                export_pattern: Some("{tagname}_render".to_string()),
                fallback: "passthrough".to_string(),
            }),
        );
        let frame_ui = manifest_with_callback("frame.ui", "_ui_event", None);

        let registry = PluginRegistryBuilder::new()
            .with_validation_policy(crate::plugins::registry_loader::ValidationPolicy::Off)
            .add_manifest("frame.server".to_string(), frame_server)
            .add_manifest("frame.ui".to_string(), frame_ui)
            .build()
            .expect("build should succeed");

        let callbacks = registry.callback_contracts();
        assert_eq!(callbacks.len(), 1);
        assert_eq!(callbacks[0].bridge, "_ui_render_page");
        assert_eq!(callbacks[0].purpose, "component_tag_render");
        assert_eq!(callbacks[0].plugin_target, "frame.ui");
        assert_eq!(callbacks[0].declared_by_plugin, "frame.server");
        assert_eq!(callbacks[0].discovery, "exports_matching");
        assert_eq!(
            callbacks[0].export_pattern.as_deref(),
            Some("{tagname}_render")
        );
        assert_eq!(callbacks[0].fallback, "passthrough");
    }

    /// A plugin registered without a manifest (no exports) ahead of the
    /// HTML processor must not hide it: the lookup used to return `None` on
    /// the first plugin it found no manifest for.
    #[test]
    fn find_html_processor_skips_plugins_without_a_manifest() {
        use v2_callback_helpers::manifest_with_callback;

        let mut html_manifest = manifest_with_callback("test.html", "_html_probe", None);
        html_manifest.exports.process_html = Some("process_html".to_string());

        let registry = PluginRegistryBuilder::new()
            .with_validation_policy(crate::plugins::registry_loader::ValidationPolicy::Off)
            .add(TestPlugin {
                name: "test.plain",
                handles: &["plain"],
            })
            .add(TestPlugin {
                name: "test.html",
                handles: &["test_html"],
            })
            .add_manifest("test.html".to_string(), html_manifest)
            .build()
            .expect("registry builds");

        let processor = registry
            .find_html_processor()
            .expect("the HTML processor is found past the manifest-less plugin");
        assert_eq!(processor.name(), "test.html");
    }

    /// A plugin with expression patterns and a `program_init` slot whose
    /// result (or failure) is configurable.
    struct SlotPlugin {
        name: &'static str,
        patterns: Vec<String>,
        fail_slot: bool,
    }

    impl FrameworkPlugin for SlotPlugin {
        fn name(&self) -> &'static str {
            self.name
        }

        fn handles(&self) -> &'static [&'static str] {
            &[]
        }

        fn expand(&self, _block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
            Ok(vec![])
        }

        fn expression_patterns(&self) -> &[String] {
            &self.patterns
        }

        fn invoke_lifecycle_slot(
            &self,
            slot_name: &str,
            _context: &crate::plugins::BuildContext,
        ) -> PluginResult<crate::plugins::PluginExpansion> {
            if self.fail_slot {
                return Err(PluginError::ExpansionFailed {
                    plugin_name: self.name.to_string(),
                    block_name: slot_name.to_string(),
                    message: "slot failed".to_string(),
                    location: None,
                });
            }
            let func = crate::ast::Function::new(
                self.name.to_string(),
                Vec::new(),
                crate::ast::Type::Void,
                Vec::new(),
                None,
            );
            Ok(crate::plugins::PluginExpansion {
                functions: vec![func],
                ..Default::default()
            })
        }
    }

    fn slot_registry(plugins: Vec<SlotPlugin>) -> Result<PluginRegistry, PluginError> {
        use v2_callback_helpers::manifest_with_callback;
        let mut builder = PluginRegistryBuilder::new()
            .with_validation_policy(crate::plugins::registry_loader::ValidationPolicy::Off);
        for plugin in plugins {
            let mut manifest = manifest_with_callback(plugin.name, "_probe", None);
            manifest.lifecycle.program_init = Some("emit_init".to_string());
            builder = builder
                .add_manifest(plugin.name.to_string(), manifest)
                .add(plugin);
        }
        builder.build()
    }

    /// Lifecycle slots run in load order, including plugins that register
    /// only expression patterns (no block handlers).
    #[test]
    fn lifecycle_slots_run_in_load_order_for_pattern_only_plugins() {
        let names = ["p.zeta", "p.alpha", "p.mid", "p.beta"];
        let registry = slot_registry(
            names
                .iter()
                .map(|n| SlotPlugin {
                    name: n,
                    patterns: vec![format!("{n}.find")],
                    fail_slot: false,
                })
                .collect(),
        )
        .expect("registry builds");

        let order: Vec<String> = registry
            .invoke_lifecycle_slot("program_init", &crate::plugins::BuildContext::new())
            .expect("slots succeed")
            .into_iter()
            .map(|e| e.functions[0].name.clone())
            .collect();
        assert_eq!(order, names);
        let walked: Vec<&str> = registry.iter_unique_plugins().map(|p| p.name()).collect();
        assert_eq!(walked, names);
    }

    /// A failing lifecycle slot is an error, not a silently empty contribution.
    #[test]
    fn failing_lifecycle_slot_is_an_error() {
        let registry = slot_registry(vec![SlotPlugin {
            name: "p.broken",
            patterns: Vec::new(),
            fail_slot: true,
        }])
        .expect("registry builds");
        let err = registry
            .invoke_lifecycle_slot("program_init", &crate::plugins::BuildContext::new())
            .expect_err("slot failure propagates");
        assert!(err.to_string().contains("slot failed"), "got: {err}");
    }

    /// Two plugins claiming the same expression pattern conflict, like two
    /// plugins claiming the same block name.
    #[test]
    fn duplicate_expression_pattern_is_a_conflict() {
        let result = slot_registry(vec![
            SlotPlugin {
                name: "p.one",
                patterns: vec!["*.find".to_string()],
                fail_slot: false,
            },
            SlotPlugin {
                name: "p.two",
                patterns: vec!["*.find".to_string()],
                fail_slot: false,
            },
        ]);
        match result {
            Err(PluginError::RegistrationConflict {
                block_name,
                existing_plugin,
                new_plugin,
            }) => {
                assert_eq!(block_name, "*.find");
                assert_eq!(existing_plugin, "p.one");
                assert_eq!(new_plugin, "p.two");
            }
            Err(other) => panic!("expected a registration conflict, got {other}"),
            Ok(_) => panic!("expected a registration conflict, registry built"),
        }
    }
}
