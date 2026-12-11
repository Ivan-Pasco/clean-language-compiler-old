//! Name Resolver Implementation
//!
//! This module implements the name resolution algorithm that transforms HIR
//! into Resolved HIR by resolving all symbol references.

use super::*;
use crate::error::CompilerError;
use crate::hir::hir_builder::HirBuilder;

/// Name resolver that transforms HIR to Resolved HIR
pub struct NameResolver {
    symbol_table: GlobalSymbolTable,
    current_class: Option<SymbolId>,
    current_function: Option<SymbolId>,
    /// Return type of the function currently being resolved. Used to inject
    /// the synthetic `result` variable when resolving `ensure` postconditions.
    current_function_return_type: Option<HirType>,
    /// Name of the screen currently being resolved (for SCOPE005 enforcement).
    /// `None` when resolving code that is not inside a screen block.
    current_screen: Option<String>,
    /// Names of every screen in the program. Screen state and functions are
    /// registered under `Screen.name`; this list lets an unqualified access
    /// from outside a screen be reported as SCOPE005.
    screen_names: Vec<String>,
    /// class name → set of declared method names. Populated during
    /// `register_top_level_symbols` so `class_has_method` can answer
    /// "does this class declare this method?" during the FIRST pass of
    /// expression resolution — before `resolve_class` has had a chance to
    /// build the class's method-symbol list. Without this, every method
    /// call on a class receiver hit the same race the post-expansion shim
    /// pass for HYDRATE_AUTO Gap 2 surfaced: shim function bodies are
    /// resolved before class methods are registered, so the FUNC012
    /// receiver-type-first lookup couldn't find the matching method and
    /// raised the standalone-function error.
    class_method_names: std::collections::HashMap<String, std::collections::HashSet<String>>,
    /// class name → (class scope, field symbols in declaration order).
    /// Created by `register_class_fields` before any body is resolved, so a
    /// class sees the fields it inherits whatever order the classes are
    /// declared in.
    class_members: std::collections::HashMap<String, (ScopeId, Vec<SymbolId>)>,
    errors: Vec<CompilerError>,
    expression_recursion_depth: usize,
    /// Plugin bridge functions deferred until after `register_top_level_symbols` runs,
    /// so they are applied AFTER builtins and are never overwritten by them.
    pending_bridge_functions: Vec<crate::plugins::BridgeFunction>,
    /// Language-name aliases deferred alongside `pending_bridge_functions`.
    pending_language_aliases: std::collections::HashMap<String, String>,
    /// Language-name → plugin-emitted helper function aliases deferred
    /// alongside `pending_bridge_functions`. Populated from
    /// `PluginRegistry::language_to_helper_map()`. The helper functions
    /// themselves are registered as ordinary `hir.functions` symbols by
    /// `register_top_level_symbols` — this map installs the language-facing
    /// alias name (e.g. `auth.jwt.sign`) as a second symbol whose signature
    /// mirrors the helper's, so calls to either name resolve.
    pending_language_helper_aliases: std::collections::HashMap<String, String>,
    /// Language name -> the plugin that declares it with `maps_to_helper`
    /// (from `PluginRegistry::language_helper_owners()`), to name the plugin
    /// when its helper was not emitted.
    pending_language_helper_owners: std::collections::HashMap<String, String>,
    /// Optional language-function definitions (from plugin.toml `[language].functions`)
    /// used to override bridge return types and param lists for language aliases.
    pending_language_fn_defs:
        std::collections::HashMap<String, crate::plugins::plugin_abi::PluginFunctionDef>,
    /// Default argument values for language alias functions that have `param_defaults`.
    /// Keyed by language function name. Values are per-param default strings (empty = required).
    language_fn_defaults: std::collections::HashMap<String, Vec<String>>,
    /// Name a module is called through (its own name, or the alias of
    /// `import: Module as M`) → the module's name. `M.fn(args)` on such a
    /// name binds to the module's function `fn`.
    module_namespaces: std::collections::HashMap<String, String>,
    /// `import: Module.fn as alias` → `fn`: the name a single imported
    /// function is also called by.
    import_item_aliases: std::collections::HashMap<String, String>,
    /// The names `iterate` binds: read-only in the loop body (gap CF-06).
    loop_variables: std::collections::HashSet<SymbolId>,
}

impl NameResolver {
    /// Create a new name resolver
    pub fn new() -> Self {
        Self {
            symbol_table: GlobalSymbolTable::new(),
            current_class: None,
            current_function: None,
            current_function_return_type: None,
            current_screen: None,
            screen_names: Vec::new(),
            class_method_names: std::collections::HashMap::new(),
            class_members: std::collections::HashMap::new(),
            errors: Vec::new(),
            expression_recursion_depth: 0,
            pending_bridge_functions: Vec::new(),
            pending_language_aliases: std::collections::HashMap::new(),
            pending_language_helper_aliases: std::collections::HashMap::new(),
            pending_language_helper_owners: std::collections::HashMap::new(),
            pending_language_fn_defs: std::collections::HashMap::new(),
            language_fn_defaults: std::collections::HashMap::new(),
            module_namespaces: std::collections::HashMap::new(),
            import_item_aliases: std::collections::HashMap::new(),
            loop_variables: std::collections::HashSet::new(),
        }
    }

    /// Resolve names in a HIR program
    pub fn resolve(hir: HirProgram) -> Result<ResolutionResult, Vec<CompilerError>> {
        Self::resolve_with_bridge_aliases_fn_defs_and_helpers(
            hir,
            &[],
            &std::collections::HashMap::new(),
            std::collections::HashMap::new(),
            std::collections::HashMap::new(),
            std::collections::HashMap::new(),
        )
    }

    /// Resolve the entire HIR program
    fn resolve_program(&mut self, mut hir: HirProgram) -> Result<ResolvedHirProgram, ()> {
        // A class claiming a capability gets the capability's default bodies
        // it does not override as methods of its own.
        crate::hir::capability_defaults::inherit_defaults(&mut hir.classes, &hir.capabilities);

        // First pass: Register all top-level symbols (includes builtins)
        self.register_top_level_symbols(&hir)?;

        // Apply plugin bridge registrations AFTER builtins so plugin signatures
        // are never overwritten by hardcoded builtin entries.
        let pending_bridges = std::mem::take(&mut self.pending_bridge_functions);
        let pending_aliases = std::mem::take(&mut self.pending_language_aliases);
        let pending_helper_aliases = std::mem::take(&mut self.pending_language_helper_aliases);
        self.register_plugin_bridge_functions(&pending_bridges);
        if !pending_aliases.is_empty() {
            let bridge_by_name: std::collections::HashMap<&str, &crate::plugins::BridgeFunction> =
                pending_bridges
                    .iter()
                    .map(|bf| (bf.name.as_str(), bf))
                    .collect();
            self.register_language_function_aliases(&pending_aliases, &bridge_by_name);
        }
        if !pending_helper_aliases.is_empty() {
            self.register_language_helper_aliases(&pending_helper_aliases);
        }

        // Default bodies are checked once every top-level name is known.
        let is_top_level = |name: &str| self.symbol_table.lookup_symbol(name).is_some();
        if let Err(error) =
            crate::hir::capability_defaults::check_defaults(&hir.capabilities, &is_top_level)
        {
            self.errors.push(error);
            return Err(());
        }

        // Second pass: Resolve all symbol references
        let resolved_functions = self.resolve_functions(&hir.functions)?;
        let resolved_classes = self.resolve_classes(&hir.classes)?;

        let mut resolved_start_function = if let Some(start_fn) = hir.start_function {
            Some(self.resolve_function(start_fn)?)
        } else {
            None
        };
        let resolved_tests = self.resolve_tests(&hir.tests)?;

        // Resolve state block if present
        let mut resolved_state = if let Some(ref state_block) = hir.state {
            Some(self.resolve_state_block(state_block)?)
        } else {
            None
        };

        // Resolve top-level watch blocks.
        // Watch blocks reference state variables that must already be registered
        // in the global scope. Each body is resolved independently.
        let mut resolved_watch_blocks: Vec<crate::resolver::ResolvedHirWatchBlock> = Vec::new();
        for watch in &hir.watch_blocks {
            // Each target must name a `state:` variable (SCOPE004).
            let mut target_symbol_ids: Vec<SymbolId> = Vec::new();
            for target_name in &watch.targets {
                let state_symbol = self.symbol_table.lookup_symbol(target_name).filter(|&id| {
                    self.symbol_table
                        .get_symbol(id)
                        .is_some_and(|s| matches!(s.kind, SymbolKind::StateVariable { .. }))
                });
                match state_symbol {
                    Some(sid) => target_symbol_ids.push(sid),
                    None => self.error_with_code(
                        &format!("Watch target '{}' is not a state variable", target_name),
                        "SCOPE004",
                        watch.location.clone(),
                    ),
                }
            }

            let resolved_body = self.resolve_block(&watch.body)?;

            resolved_watch_blocks.push(crate::resolver::ResolvedHirWatchBlock {
                targets: watch.targets.clone(),
                target_symbol_ids,
                body: resolved_body,
                location: watch.location.clone(),
            });
        }

        // Resolve external functions (WASM imports)
        let resolved_externals = self.resolve_externals(&hir.externals)?;

        // Resolve screen blocks — each body is resolved with current_screen set so
        // that SCOPE005 access checks know they're inside the owning screen.
        //
        // A screen holds one copy of its state for the program's lifetime, so
        // its (qualified) state declarations join the program state block and
        // become globals with their declared initial values, and its watch
        // blocks join the program watch blocks. The screen's functions were
        // promoted to `hir.functions` as `Screen.fn` and are resolved there.
        let mut screen_state_init: Vec<ResolvedHirStatement> = Vec::new();
        for screen in &hir.screen_blocks {
            self.current_screen = Some(screen.name.clone());
            if let Some(ref screen_state) = screen.state {
                let mut qualified_state = screen_state.clone();
                for decl in qualified_state.declarations.iter_mut() {
                    decl.name = format!("{}.{}", screen.name, decl.name);
                }
                for computed in qualified_state.computed.iter_mut() {
                    computed.name = format!("{}.{}", screen.name, computed.name);
                }
                let resolved_screen_state = self.resolve_state_block(&qualified_state)?;
                // A computed initializer cannot live in the WASM global's
                // constant initializer; evaluate it at the top of start, the
                // same way app-level state is initialized. The initializer was
                // resolved inside the screen, so it may read the screen's own
                // state declared before it.
                screen_state_init.extend(
                    resolved_screen_state
                        .declarations
                        .iter()
                        .filter(|decl| {
                            !matches!(
                                &decl.initializer,
                                ResolvedHirExpression::Literal { value, .. }
                                    if HirBuilder::is_constant_state_value(value)
                            )
                        })
                        .map(|decl| ResolvedHirStatement::Assignment {
                            target: ResolvedHirLValue::Variable {
                                name: decl.name.clone(),
                                symbol_id: decl.symbol_id,
                                location: decl.location.clone(),
                            },
                            value: decl.initializer.clone(),
                            location: decl.location.clone(),
                        }),
                );
                // A list declared with a behavior modifier gets the behavior
                // once its list exists.
                for decl in &qualified_state.declarations {
                    if decl.list_behavior == crate::ast::ListBehavior::Default {
                        continue;
                    }
                    let set_flags = HirExpression::MethodCall {
                        argument_labels: Vec::new(),
                        receiver: Box::new(HirExpression::Variable {
                            name: decl.name.clone(),
                            location: decl.location.clone(),
                        }),
                        method: "setFlags".to_string(),
                        arguments: vec![HirExpression::Literal {
                            value: crate::ast::Value::Integer(i64::from(
                                decl.list_behavior.to_flags(),
                            )),
                            location: decl.location.clone(),
                        }],
                        location: decl.location.clone(),
                    };
                    screen_state_init.push(ResolvedHirStatement::Expression {
                        expression: self.resolve_expression(&set_flags)?,
                        location: decl.location.clone(),
                    });
                }
                match resolved_state {
                    Some(ref mut app_state) => {
                        app_state
                            .declarations
                            .extend(resolved_screen_state.declarations);
                        app_state.computed.extend(resolved_screen_state.computed);
                        app_state.rules.extend(resolved_screen_state.rules);
                    }
                    None => resolved_state = Some(resolved_screen_state),
                }
            }
            for watch in &screen.watch_blocks {
                let mut targets = Vec::new();
                let mut target_symbol_ids = Vec::new();
                for target in &watch.targets {
                    let qualified = format!("{}.{}", screen.name, target);
                    let (name, sid) = match self.symbol_table.lookup_symbol(&qualified) {
                        Some(sid) => (qualified, sid),
                        None => match self.symbol_table.lookup_symbol(target) {
                            Some(sid) => (target.clone(), sid),
                            None => {
                                self.error_with_code(
                                    &format!(
                                        "Watch target '{}' is not a state variable of screen '{}'",
                                        target, screen.name
                                    ),
                                    "SCOPE004",
                                    watch.location.clone(),
                                );
                                continue;
                            }
                        },
                    };
                    targets.push(name);
                    target_symbol_ids.push(sid);
                }
                let body = self.resolve_block(&watch.body)?;
                resolved_watch_blocks.push(crate::resolver::ResolvedHirWatchBlock {
                    targets,
                    target_symbol_ids,
                    body,
                    location: watch.location.clone(),
                });
            }
            self.current_screen = None;
        }
        if let Some(ref mut start_fn) = resolved_start_function {
            screen_state_init.append(&mut start_fn.body.statements);
            start_fn.body.statements = screen_state_init;
        }

        // Surface any SCOPE003 (max nesting depth exceeded) errors accumulated
        // during symbol lookups into the resolver error list.
        for msg in self.symbol_table.take_scope_depth_errors() {
            self.errors.push(CompilerError::Validation {
                context: Box::new(
                    crate::error::ErrorContext::new(
                        msg,
                        Some("Reduce block nesting depth — maximum is 50 levels.".to_string()),
                        crate::error::ErrorType::Validation,
                        None,
                    )
                    .with_error_code("SCOPE003"),
                ),
            });
        }

        // Stage 5a1 — Auto-forwarding synthesis for capability methods.
        // Before conformance validation runs, look for classes that claim a
        // capability but are missing a method whose implementation is trivially
        // derivable from a field's type. When class E has a field `<D> f` and
        // D provides `m(E, ...) -> R` matching the missing capability slot's
        // signature, synthesize `R m(...) return D.m(this, ...)` on E.
        //
        // Explicit override wins: if E already defines `m`, no synthesis fires
        // (find_class_method returns the user's version first).
        //
        // General over any capability — not hard-coded to `Persist`. Any
        // capability whose method shape lines up with a static forwarder on a
        // field's type qualifies.
        let mut resolved_classes = resolved_classes;
        self.synthesize_capability_forwarding_methods(&mut resolved_classes, &hir.capabilities);

        // Stage 5b — Capability conformance validation.
        // For every class that claims one or more capabilities, verify that each
        // capability method is implemented on the class (or has a default) with
        // a matching signature. Emits SEM011 (missing) / SEM013 (mismatch).
        // Also computes each class's transitive conformance closure and Stage 5c
        // vtable descriptors keyed by (class symbol id, capability symbol id).
        let vtable_descriptors =
            self.validate_and_build_capability_descriptors(&resolved_classes, &hir.capabilities);
        self.check_method_overrides(&resolved_classes);

        // Preserve HIR capability declarations as resolved capabilities so
        // codegen and IDE tooling can enumerate method-slot layouts.
        let mut resolved_capabilities: Vec<ResolvedHirCapability> =
            Vec::with_capacity(hir.capabilities.len());
        for cap in &hir.capabilities {
            let Some(cap_sym_id) = self.symbol_table.lookup_symbol(&cap.name) else {
                // Capability symbol registration failed earlier (e.g. name conflict).
                // Skip; the earlier error is already reported.
                continue;
            };
            resolved_capabilities.push(ResolvedHirCapability {
                name: cap.name.clone(),
                symbol_id: cap_sym_id,
                methods: cap
                    .methods
                    .iter()
                    .map(|m| ResolvedHirCapabilityMethod {
                        name: m.name.clone(),
                        parameters: m.parameters.clone(),
                        return_type: m.return_type.clone(),
                        default_body: m.default_body.clone(),
                        location: m.location.clone(),
                    })
                    .collect(),
                location: cap.location.clone(),
            });
        }

        // Surface capability-conformance errors (SEM011/SEM012/SEM013) as
        // hard compile failures. Unlike the pre-existing SEM003 accumulation
        // pattern that silently swallows some resolver diagnostics, the
        // capability rules from Clean Language Specification §Capabilities
        // are non-negotiable — a class that claims a capability MUST satisfy
        // its contract. Missing a required method or naming an undefined
        // capability must fail compilation.
        let has_capability_errors = self.errors.iter().any(|e| match e {
            CompilerError::Validation { context } => {
                matches!(
                    context.error_code.as_deref(),
                    Some("SEM011") | Some("SEM012") | Some("SEM013")
                )
            }
            _ => false,
        });
        if has_capability_errors {
            return Err(());
        }

        Ok(ResolvedHirProgram {
            functions: resolved_functions,
            classes: resolved_classes,
            start_function: resolved_start_function,
            tests: resolved_tests,
            state: resolved_state,
            watch_blocks: resolved_watch_blocks,
            symbol_table: self.symbol_table.clone(),
            location: hir.location,
            externals: resolved_externals,
            capabilities: resolved_capabilities,
            vtable_descriptors,
        })
    }

    /// Stage 5a1 — Auto-forwarding synthesis for capability methods.
    ///
    /// For each class that claims a capability, look for capability methods
    /// that (a) the class does not implement and (b) have no default body,
    /// then check whether the class has a field whose type is another class
    /// providing a matching forwarder — a method with the same name whose
    /// first parameter accepts the current class and whose remaining
    /// signature matches the capability slot. When exactly one field
    /// qualifies, synthesize:
    ///
    /// ```text
    /// R m(args...) return D.m(this, args...)
    /// ```
    ///
    /// on the class, add the method symbol to the class's method list, and
    /// let Stage 5b treat it like a user-authored method.
    ///
    /// Explicit override wins: `find_class_method` returns any user-written
    /// implementation first, so synthesis only runs when the slot would
    /// otherwise raise SEM011.
    ///
    /// General across capabilities: the pattern is not hard-coded to
    /// `Persist` — any capability where a field's class provides a matching
    /// static-style forwarder qualifies. Ambiguous cases (multiple fields
    /// match, or the signature doesn't line up) fall through to SEM011 so
    /// the user makes the choice explicitly.
    fn synthesize_capability_forwarding_methods(
        &mut self,
        classes: &mut [ResolvedHirClass],
        hir_capabilities: &[crate::hir::HirCapability],
    ) {
        use std::collections::HashMap;

        // Fast index: class name → symbol id, for resolving field type names
        // to class symbols so we can look up their methods on the symbol
        // table.
        let class_id_by_name: HashMap<String, SymbolId> = classes
            .iter()
            .map(|c| (c.name.clone(), c.symbol_id))
            .collect();

        // Capability declarations by name for slot enumeration.
        let cap_by_name: HashMap<&str, &crate::hir::HirCapability> = hir_capabilities
            .iter()
            .map(|c| (c.name.as_str(), c))
            .collect();

        // Collected synthesis actions: (class_symbol_id, ResolvedHirMethod).
        let mut synthesized: Vec<(SymbolId, ResolvedHirMethod)> = Vec::new();

        for class in classes.iter() {
            // Only classes that claim at least one capability need synthesis.
            if class.capabilities.is_empty() {
                continue;
            }

            // Transitive capability closure: own + ancestors'.
            let mut transitive: Vec<SymbolId> = class.capabilities.clone();
            let mut cursor = class.parent;
            while let Some(parent_id) = cursor {
                if let Some(parent_class) = classes.iter().find(|c| c.symbol_id == parent_id) {
                    for pc in &parent_class.capabilities {
                        if !transitive.contains(pc) {
                            transitive.push(*pc);
                        }
                    }
                    cursor = parent_class.parent;
                } else {
                    break;
                }
            }

            for cap_sym_id in &transitive {
                // Resolve capability name → HirCapability.
                let Some(cap_name) = self
                    .symbol_table
                    .get_symbol(*cap_sym_id)
                    .map(|s| s.name.clone())
                else {
                    continue;
                };
                let Some(cap_decl) = cap_by_name.get(cap_name.as_str()) else {
                    continue;
                };

                for cap_method in &cap_decl.methods {
                    // Skip if class or an ancestor already defines this method.
                    if self
                        .find_class_method(class, classes, &cap_method.name)
                        .is_some()
                    {
                        continue;
                    }
                    // Try to find a field of a user-class type whose class
                    // provides a matching forwarder `m(class_type, args...) -> R`.
                    let synthesized_method =
                        self.try_synthesize_forwarder(class, cap_method, &class_id_by_name);

                    if let Some(method) = synthesized_method {
                        synthesized.push((class.symbol_id, method));
                    }
                }
            }
        }

        // Apply synthesis: append to class.methods and update class symbol's
        // method list so downstream lookup_class_method sees them.
        for (class_id, method) in synthesized {
            let method_sym_id = method.symbol_id;
            if let Some(class) = classes.iter_mut().find(|c| c.symbol_id == class_id) {
                class.methods.push(method);
            }
            // Wire the method into the class symbol's method list.
            if let Some(class_symbol) = self.symbol_table.get_symbol_mut(class_id) {
                if let SymbolKind::Class { methods, .. } = &mut class_symbol.kind {
                    methods.push(method_sym_id);
                }
            }
        }
    }

    /// Attempt to synthesize a forwarding method for capability `cap_method`
    /// on `class`. Returns `Some(ResolvedHirMethod)` when exactly one field
    /// on the class qualifies, otherwise `None`.
    ///
    /// A field `<D> f` qualifies when D is a user-defined class that
    /// provides a method `m` (same name as `cap_method`) with:
    ///   - first parameter type = `class` (accepts an instance of E), and
    ///   - remaining parameter types = `cap_method.parameters`, and
    ///   - return type = `cap_method.return_type`.
    ///
    /// If multiple fields qualify, returns `None` (ambiguous — user must
    /// implement explicitly).
    fn try_synthesize_forwarder(
        &mut self,
        class: &ResolvedHirClass,
        cap_method: &crate::hir::HirCapabilityMethod,
        class_id_by_name: &std::collections::HashMap<String, SymbolId>,
    ) -> Option<ResolvedHirMethod> {
        // Enumerate candidate fields: only those whose type is a Named class.
        let cap_param_types: Vec<HirType> = cap_method
            .parameters
            .iter()
            .map(|p| p.param_type.clone())
            .collect();

        let mut candidates: Vec<(String, SymbolId, String)> = Vec::new(); // (field_name, field_class_id, field_class_name)
        for field in &class.fields {
            let field_class_name = match &field.field_type {
                HirType::Named { name, .. } => name.clone(),
                _ => continue,
            };
            let Some(&field_class_id) = class_id_by_name.get(&field_class_name) else {
                continue;
            };
            // Look up the forwarder method on the field's class via symbol table.
            let Some(forwarder_sym_id) = self
                .symbol_table
                .lookup_class_method(field_class_id, &cap_method.name)
            else {
                continue;
            };
            let Some(forwarder_sym) = self.symbol_table.get_symbol(forwarder_sym_id) else {
                continue;
            };
            let SymbolKind::Method {
                parameters: fwd_params,
                return_type: fwd_return,
                ..
            } = &forwarder_sym.kind
            else {
                continue;
            };
            // First param must accept `class`.
            let Some(first_param) = fwd_params.first() else {
                continue;
            };
            let first_param_ok = match first_param {
                HirType::Named { name, .. } => *name == class.name,
                _ => false,
            };
            if !first_param_ok {
                continue;
            }
            // Remaining params must match the capability method's params.
            if fwd_params.len() != cap_param_types.len() + 1 {
                continue;
            }
            let remaining_match = fwd_params[1..]
                .iter()
                .zip(cap_param_types.iter())
                .all(|(a, b)| a == b);
            if !remaining_match {
                continue;
            }
            // Return type must match.
            if fwd_return != &cap_method.return_type {
                continue;
            }
            candidates.push((field.name.clone(), field_class_id, field_class_name));
        }

        // Only synthesize when exactly one field qualifies.
        if candidates.len() != 1 {
            return None;
        }
        let (_field_name, field_class_id, field_class_name) =
            candidates.into_iter().next().unwrap();

        // Look up the forwarder method's symbol id (we know it exists from above).
        let Some(forwarder_sym_id) = self
            .symbol_table
            .lookup_class_method(field_class_id, &cap_method.name)
        else {
            return None;
        };

        // Register a new method symbol on the class.
        let synth_scope = self.symbol_table.current_scope_id();
        let method_symbol_id = self.symbol_table.create_symbol(
            cap_method.name.clone(),
            SymbolKind::Method {
                class_id: class.symbol_id,
                parameters: cap_param_types.clone(),
                return_type: cap_method.return_type.clone(),
            },
            synth_scope,
            class.location.clone(),
        );

        // Build the synthesized parameter list with fresh symbol ids.
        let mut resolved_parameters: Vec<ResolvedHirParameter> = Vec::new();
        let mut argument_exprs: Vec<ResolvedHirExpression> = Vec::new();
        for cap_param in &cap_method.parameters {
            let param_symbol_id = self.symbol_table.create_symbol(
                cap_param.name.clone(),
                SymbolKind::Parameter {
                    param_type: cap_param.param_type.clone(),
                },
                synth_scope,
                cap_param.location.clone(),
            );
            resolved_parameters.push(ResolvedHirParameter {
                name: cap_param.name.clone(),
                symbol_id: param_symbol_id,
                param_type: cap_param.param_type.clone(),
                default_value: None,
                list_behavior: cap_param.list_behavior,
                location: cap_param.location.clone(),
            });
            argument_exprs.push(ResolvedHirExpression::Variable {
                name: cap_param.name.clone(),
                symbol_id: param_symbol_id,
                location: cap_param.location.clone(),
            });
        }

        // First argument to the forwarder is `this`.
        let mut forwarder_args: Vec<ResolvedHirExpression> =
            Vec::with_capacity(argument_exprs.len() + 1);
        forwarder_args.push(ResolvedHirExpression::This {
            class_symbol_id: class.symbol_id,
            location: class.location.clone(),
        });
        forwarder_args.extend(argument_exprs);

        let call_expr = ResolvedHirExpression::StaticMethodCall {
            namespace: Vec::new(),
            class_name: field_class_name,
            class_symbol_id: field_class_id,
            method: cap_method.name.clone(),
            method_symbol_id: forwarder_sym_id,
            arguments: forwarder_args,
            location: class.location.clone(),
        };

        let return_stmt = ResolvedHirStatement::Return {
            value: Some(call_expr),
            location: class.location.clone(),
        };

        let body = ResolvedHirBlock {
            statements: vec![return_stmt],
            location: class.location.clone(),
        };

        Some(ResolvedHirMethod {
            name: cap_method.name.clone(),
            symbol_id: method_symbol_id,
            parameters: resolved_parameters,
            return_type: cap_method.return_type.clone(),
            body,
            location: class.location.clone(),
        })
    }

    /// A method that redefines a public method of an ancestor overrides it
    /// (15-classes-and-objects.md "Method Overriding"): it must take the same
    /// parameter types and return the same type, and be public too (SEM006).
    /// A private ancestor method is not inherited, so a method of the same
    /// name in a subclass is a new method.
    fn check_method_overrides(&mut self, classes: &[ResolvedHirClass]) {
        let is_private = |resolver: &Self, symbol: SymbolId| {
            resolver
                .symbol_table
                .get_symbol(symbol)
                .is_some_and(|s| s.is_private)
        };
        for class in classes {
            for method in &class.methods {
                let mut ancestor = class
                    .parent
                    .and_then(|p| classes.iter().find(|c| c.symbol_id == p));
                let mut overridden = None;
                while let Some(a) = ancestor {
                    if let Some(m) = a.methods.iter().find(|m| m.name == method.name) {
                        overridden = Some((a, m));
                        break;
                    }
                    ancestor = a
                        .parent
                        .and_then(|p| classes.iter().find(|c| c.symbol_id == p));
                }
                let Some((parent, parent_method)) = overridden else {
                    continue;
                };
                if is_private(self, parent_method.symbol_id) {
                    continue;
                }
                let signature = |m: &ResolvedHirMethod| {
                    format!(
                        "{}{}({})",
                        match &m.return_type {
                            crate::hir::HirType::Void => String::new(),
                            other => format!("{} ", hir_type_text(other)),
                        },
                        m.name,
                        m.parameters
                            .iter()
                            .map(|p| hir_type_text(&p.param_type))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                if signature(method) != signature(parent_method) {
                    self.error_with_help(
                        &format!(
                            "Method '{}' of class '{}' overrides '{}.{}' with a different signature",
                            method.name, class.name, parent.name, parent_method.name
                        ),
                        Some(format!(
                            "An override takes the same parameter types and returns the same type: declare it as `{}` (here it is `{}`), or give it another name",
                            signature(parent_method),
                            signature(method)
                        )),
                        method.location.clone(),
                        "CLASS013",
                    );
                } else if is_private(self, method.symbol_id) {
                    self.error_with_help(
                        &format!(
                            "Method '{}' of class '{}' overrides the public method '{}.{}' but is private",
                            method.name, class.name, parent.name, parent_method.name
                        ),
                        Some(format!(
                            "An override of a public method is public too: add '{}' under `public:` in the `functions:` block of '{}'",
                            method.name, class.name
                        )),
                        method.location.clone(),
                        "CLASS013",
                    );
                }
            }
        }
    }

    /// Stage 5b + 5c — Validate capability conformance for every class and
    /// build per-class vtable descriptors.
    ///
    /// For each class `C` and each capability `Cap` in `C.transitive_capabilities`:
    ///   for each method slot `s` in `Cap.methods` (source order):
    ///     - if `C` (or an ancestor) defines a method with the slot's name
    ///       AND parameters/return type match → record its SymbolId (a
    ///       default body the class inherits is one of its methods by now)
    ///     - else → emit SEM011 (missing method); leave the slot as `None`
    ///
    /// Signature mismatches emit SEM013. Missing capability names were
    /// already reported by `resolve_class` as SEM012.
    ///
    /// Clean Language Specification §Capabilities · semantic-rules.md
    /// SEM011/SEM013 · grammar.ebnf §6.4a.
    fn validate_and_build_capability_descriptors(
        &mut self,
        classes: &[ResolvedHirClass],
        hir_capabilities: &[crate::hir::HirCapability],
    ) -> std::collections::HashMap<(SymbolId, SymbolId), Vec<Option<SymbolId>>> {
        use std::collections::HashMap;

        // Fast index: capability name → its HIR declaration (for slot layouts).
        let cap_by_name: HashMap<&str, &crate::hir::HirCapability> = hir_capabilities
            .iter()
            .map(|c| (c.name.as_str(), c))
            .collect();

        let mut descriptors: HashMap<(SymbolId, SymbolId), Vec<Option<SymbolId>>> = HashMap::new();

        for class in classes {
            // Compute this class's transitive capability set: its own +
            // every ancestor's. Parent already went through resolve_class,
            // so its ResolvedHirClass.capabilities is authoritative.
            let mut transitive: Vec<SymbolId> = class.capabilities.clone();
            let mut cursor = class.parent;
            while let Some(parent_id) = cursor {
                if let Some(parent_class) = classes.iter().find(|c| c.symbol_id == parent_id) {
                    for pc in &parent_class.capabilities {
                        if !transitive.contains(pc) {
                            transitive.push(*pc);
                        }
                    }
                    cursor = parent_class.parent;
                } else {
                    break;
                }
            }

            // For each conformed capability, build a per-slot resolution vec.
            for cap_sym_id in &transitive {
                // Look up the capability's declared name via the symbol table.
                let Some(cap_name) = self
                    .symbol_table
                    .get_symbol(*cap_sym_id)
                    .map(|s| s.name.clone())
                else {
                    continue;
                };
                let Some(cap_decl) = cap_by_name.get(cap_name.as_str()) else {
                    // Capability symbol exists but no HIR declaration was
                    // registered — impossible unless the symbol table is out
                    // of sync. Skip silently; no user-facing error to emit.
                    continue;
                };

                let mut slots: Vec<Option<SymbolId>> = Vec::with_capacity(cap_decl.methods.len());
                for cap_method in &cap_decl.methods {
                    let matching = self.find_class_method(class, classes, &cap_method.name);
                    match matching {
                        // A capability method is called through the
                        // capability from anywhere, so it must be public.
                        Some((method_sym_id, _, _))
                            if self
                                .symbol_table
                                .get_symbol(method_sym_id)
                                .is_some_and(|s| s.is_private) =>
                        {
                            self.errors.push(CompilerError::Validation {
                                context: Box::new(
                                    crate::error::ErrorContext::new(
                                        format!(
                                            "Method '{}' on class '{}' fulfils capability '{}' but is private",
                                            cap_method.name, class.name, cap_name
                                        ),
                                        None,
                                        crate::error::ErrorType::Validation,
                                        Some(class.location.clone()),
                                    )
                                    .with_help("capability methods belong under `functions: public:`")
                                    .with_error_code("SEM011"),
                                ),
                            });
                            slots.push(None);
                        }
                        Some((method_sym_id, params, ret)) => {
                            // Signature check: parameter types (excluding
                            // implicit receiver) and return type must match
                            // the capability's declared signature.
                            let cap_param_types: Vec<crate::hir::HirType> = cap_method
                                .parameters
                                .iter()
                                .map(|p| p.param_type.clone())
                                .collect();
                            if params == cap_param_types && ret == cap_method.return_type {
                                slots.push(Some(method_sym_id));
                            } else {
                                self.error_with_code(
                                    &format!(
                                        "Method '{}' on class '{}' does not match capability '{}': signature mismatch",
                                        cap_method.name, class.name, cap_name
                                    ),
                                    "SEM013",
                                    class.location.clone(),
                                );
                                slots.push(None);
                            }
                        }
                        // A default body was already added to the class as a
                        // method (`capability_defaults::inherit_defaults`).
                        None => {
                            self.error_with_code(
                                &format!(
                                    "Class '{}' claims capability '{}' but does not implement required method '{}({})'",
                                    class.name,
                                    cap_name,
                                    cap_method.name,
                                    cap_method
                                        .parameters
                                        .iter()
                                        .map(|p| format!("{:?}", p.param_type))
                                        .collect::<Vec<_>>()
                                        .join(", "),
                                ),
                                "SEM011",
                                class.location.clone(),
                            );
                            slots.push(None);
                        }
                    }
                }

                descriptors.insert((class.symbol_id, *cap_sym_id), slots);
            }
        }

        descriptors
    }

    /// Walk the class's own methods and its ancestor chain looking for a
    /// method with the given name. Returns the method's symbol id plus its
    /// parameter and return types. First match wins (child overrides parent).
    fn find_class_method(
        &self,
        class: &ResolvedHirClass,
        all_classes: &[ResolvedHirClass],
        method_name: &str,
    ) -> Option<(SymbolId, Vec<crate::hir::HirType>, crate::hir::HirType)> {
        // Check this class's own methods first.
        for m in &class.methods {
            if m.name == method_name {
                let params = m.parameters.iter().map(|p| p.param_type.clone()).collect();
                return Some((m.symbol_id, params, m.return_type.clone()));
            }
        }
        // Then walk the parent chain.
        let mut cursor = class.parent;
        while let Some(parent_id) = cursor {
            if let Some(parent_class) = all_classes.iter().find(|c| c.symbol_id == parent_id) {
                for m in &parent_class.methods {
                    if m.name == method_name {
                        let params = m.parameters.iter().map(|p| p.param_type.clone()).collect();
                        return Some((m.symbol_id, params, m.return_type.clone()));
                    }
                }
                cursor = parent_class.parent;
            } else {
                break;
            }
        }
        None
    }

    /// First pass: Register all top-level symbols (functions, classes)
    fn register_top_level_symbols(&mut self, hir: &HirProgram) -> Result<(), ()> {
        // Register builtin functions so they pass validation
        self.register_builtin_functions();

        // Register functions
        for function in &hir.functions {
            // Check for duplicates BEFORE creating the symbol
            if self
                .symbol_table
                .has_symbol_in_current_scope(&function.name)
            {
                // SEM003: function name already declared in this scope.
                self.error_with_code(
                    &format!("Function '{}' is already defined", function.name),
                    "SEM003",
                    function.location.clone(),
                );
            } else {
                let symbol_id = self.symbol_table.create_symbol(
                    function.name.clone(),
                    SymbolKind::Function {
                        parameters: function
                            .parameters
                            .iter()
                            .map(|p| p.param_type.clone())
                            .collect(),
                        return_type: function.return_type.clone(),
                    },
                    self.symbol_table.current_scope_id(),
                    function.location.clone(),
                );
                // A declaration outside `public:` is private to its file
                // (SEM005). A screen's functions are its namespace, called
                // as `Screen.fn()` from anywhere (SCOPE005).
                if function.is_private && function.owner_screen.is_none() {
                    self.symbol_table
                        .mark_as_private(symbol_id, MODULE_OWNER.to_string());
                }
            }
        }

        // Register start function
        if let Some(start_fn) = &hir.start_function {
            // Check for duplicates BEFORE creating the symbol
            if self
                .symbol_table
                .has_symbol_in_current_scope(&start_fn.name)
            {
                self.error_with_code(
                    &format!("Function '{}' conflicts with start function", start_fn.name),
                    "SEM003",
                    start_fn.location.clone(),
                );
            } else {
                let _symbol_id = self.symbol_table.create_symbol(
                    start_fn.name.clone(),
                    SymbolKind::Function {
                        parameters: start_fn
                            .parameters
                            .iter()
                            .map(|p| p.param_type.clone())
                            .collect(),
                        return_type: start_fn.return_type.clone(),
                    },
                    self.symbol_table.current_scope_id(),
                    start_fn.location.clone(),
                );
            }
        }

        // Register classes
        for class in &hir.classes {
            // Check for duplicates BEFORE creating the symbol
            if self.symbol_table.has_symbol_in_current_scope(&class.name) {
                self.error_with_code(
                    &format!("Class '{}' is already defined", class.name),
                    "SEM003",
                    class.location.clone(),
                );
            } else {
                let class_symbol_id = self.symbol_table.create_symbol(
                    class.name.clone(),
                    SymbolKind::Class {
                        fields: Vec::new(),  // Will be filled in second pass
                        methods: Vec::new(), // Will be filled in second pass
                        parent: None,        // Will be resolved in second pass
                    },
                    self.symbol_table.current_scope_id(),
                    class.location.clone(),
                );

                // NOTE: Register constructor symbol in first pass
                // This allows global functions to reference constructors before classes are fully resolved
                let constructor_params = if let Some(constructor) = &class.constructor {
                    constructor
                        .parameters
                        .iter()
                        .map(|p| p.param_type.clone())
                        .collect()
                } else {
                    vec![] // Default constructor has no parameters
                };

                let _constructor_symbol_id = self.symbol_table.create_symbol(
                    format!("{}.constructor", class.name),
                    SymbolKind::Constructor {
                        class_id: class_symbol_id,
                        parameters: constructor_params,
                    },
                    self.symbol_table.current_scope_id(),
                    class.location.clone(),
                );

                // Pre-populate the class → method-names map so
                // `class_has_method` can answer the FUNC012 carve-out
                // during expression resolution of top-level functions.
                // resolve_class will register the actual method symbols and
                // wire them onto the class symbol in a later pass; this
                // map only carries the names.
                let method_set: std::collections::HashSet<String> =
                    class.methods.iter().map(|m| m.name.clone()).collect();
                self.class_method_names
                    .insert(class.name.clone(), method_set);
            }
        }

        self.register_class_fields(&hir.classes);

        // Register top-level capability declarations (`can Name:`).
        // Clean Language Specification §Capabilities · grammar.ebnf §6.4a.
        // Registered after classes so that a class body's method-name map is
        // already populated when conformance validation runs (Stage 5b).
        for cap in &hir.capabilities {
            if self.symbol_table.has_symbol_in_current_scope(&cap.name) {
                self.error_with_code(
                    &format!(
                        "Capability '{}' conflicts with an existing top-level name",
                        cap.name
                    ),
                    "SEM003",
                    cap.location.clone(),
                );
                continue;
            }
            let methods: Vec<crate::resolver::symbol_table::CapabilityMethodEntry> = cap
                .methods
                .iter()
                .map(|m| crate::resolver::symbol_table::CapabilityMethodEntry {
                    name: m.name.clone(),
                    parameters: m.parameters.iter().map(|p| p.param_type.clone()).collect(),
                    return_type: m.return_type.clone(),
                })
                .collect();
            let _cap_symbol_id = self.symbol_table.create_symbol(
                cap.name.clone(),
                SymbolKind::Capability { methods },
                self.symbol_table.current_scope_id(),
                cap.location.clone(),
            );
        }

        // Register state variables (global scope)
        if let Some(state_block) = &hir.state {
            for state_decl in &state_block.declarations {
                // Check for duplicates BEFORE creating the symbol
                if self
                    .symbol_table
                    .has_symbol_in_current_scope(&state_decl.name)
                {
                    self.error_with_code(
                        &format!(
                            "State variable '{}' conflicts with existing symbol",
                            state_decl.name
                        ),
                        "SEM003",
                        state_decl.location.clone(),
                    );
                } else {
                    let symbol_id = self.symbol_table.create_symbol(
                        state_decl.name.clone(),
                        SymbolKind::StateVariable {
                            var_type: state_decl.state_type.clone(),
                            scope: state_block.scope,
                            is_computed: false,
                            screen_name: None,
                        },
                        self.symbol_table.current_scope_id(),
                        state_decl.location.clone(),
                    );
                    // A declaration outside `public:` is private (SEM005).
                    if state_decl.is_private {
                        self.symbol_table
                            .mark_as_private(symbol_id, MODULE_OWNER.to_string());
                    }
                }
            }

            // Register computed state variables (read-only)
            for computed_decl in &state_block.computed {
                if self
                    .symbol_table
                    .has_symbol_in_current_scope(&computed_decl.name)
                {
                    self.error_with_code(
                        &format!(
                            "Computed state '{}' conflicts with existing symbol",
                            computed_decl.name
                        ),
                        "SEM003",
                        computed_decl.location.clone(),
                    );
                } else {
                    let _symbol_id = self.symbol_table.create_symbol(
                        computed_decl.name.clone(),
                        SymbolKind::StateVariable {
                            var_type: computed_decl.computed_type.clone(),
                            scope: state_block.scope,
                            is_computed: true, // Computed state is read-only (STATE004)
                            screen_name: None,
                        },
                        self.symbol_table.current_scope_id(),
                        computed_decl.location.clone(),
                    );
                }
            }
        }

        // Register imported modules as Namespace symbols in the global scope.
        // This must happen in the first pass so that `Module.function()` call
        // sites can be resolved regardless of where they appear in the source.
        // `import: Module as M` makes the module callable as `M` only.
        for import in &hir.imports {
            if let (Some(items), Some(alias)) = (&import.items, &import.alias) {
                if let [item] = items.as_slice() {
                    self.import_item_aliases.insert(alias.clone(), item.clone());
                }
            }
            let namespace_name = match (&import.items, &import.alias) {
                (None, Some(alias)) => alias.clone(),
                _ => import.module_name.clone(),
            };
            if !self
                .symbol_table
                .has_symbol_in_current_scope(&namespace_name)
            {
                self.symbol_table.create_symbol(
                    namespace_name.clone(),
                    SymbolKind::Namespace { functions: vec![] },
                    self.symbol_table.current_scope_id(),
                    import.location.clone(),
                );
                self.module_namespaces
                    .insert(namespace_name, import.module_name.clone());
            }
        }

        // Register external functions (WASM imports)
        // External functions are treated like builtins - they have no body in Clean code
        for external in &hir.externals {
            if self
                .symbol_table
                .has_symbol_in_current_scope(&external.name)
            {
                // If an external function declaration collides with a builtin (e.g. a
                // user-defined wrapper that shadows a builtin name), skip re-registration
                // rather than emitting a spurious conflict error.  Plugin bridge functions
                // are no longer hardcoded here — they are registered after builtins via
                // `pending_bridge_functions`, so there is no collision to defend against.
                if let Some(existing_symbol_id) = self.symbol_table.lookup_symbol(&external.name) {
                    if self.symbol_table.is_builtin(existing_symbol_id) {
                        tracing::debug!(
                            name = %external.name,
                            "External function matches existing builtin, skipping registration"
                        );
                        continue;
                    }
                }
                // Only error if it conflicts with a non-builtin symbol
                self.error_with_code(
                    &format!(
                        "External function '{}' conflicts with existing symbol",
                        external.name
                    ),
                    "SEM003",
                    external.location.clone(),
                );
            } else {
                let symbol_id = self.symbol_table.create_symbol(
                    external.name.clone(),
                    SymbolKind::Function {
                        parameters: external
                            .parameters
                            .iter()
                            .map(|p| p.param_type.clone())
                            .collect(),
                        return_type: Some(external.return_type.clone()),
                    },
                    self.symbol_table.current_scope_id(),
                    external.location.clone(),
                );
                // Mark as builtin so it doesn't require a body
                self.symbol_table.mark_as_builtin(symbol_id);
            }
        }

        // Register screen-local state variables (SCOPE005).
        // Each screen's state variables are registered globally so that the symbol table
        // can look them up, but they carry the owning screen name so that access from
        // outside that screen can be rejected at resolution time.
        //
        // Each screen is its own namespace: the screen name is registered as a
        // Namespace symbol (so `Screen.fn()` resolves through the namespace
        // call path) and every screen state variable is registered under its
        // qualified name `Screen.var`. Two screens may therefore declare the
        // same state or function names, and a screen variable never collides
        // with an app-level one (spec §23 "State in Screens").
        for screen in &hir.screen_blocks {
            if self.screen_names.contains(&screen.name) {
                self.error_coded(
                    "SEM003",
                    &format!("Screen '{}' is declared more than once", screen.name),
                    screen.location.clone(),
                );
                continue;
            }
            self.screen_names.push(screen.name.clone());
            if !self.symbol_table.has_symbol_in_current_scope(&screen.name) {
                self.symbol_table.create_symbol(
                    screen.name.clone(),
                    SymbolKind::Namespace { functions: vec![] },
                    self.symbol_table.current_scope_id(),
                    screen.location.clone(),
                );
            }
            if let Some(ref screen_state) = screen.state {
                let entries = screen_state
                    .declarations
                    .iter()
                    .map(|d| (&d.name, &d.state_type, false, &d.location))
                    .chain(
                        screen_state
                            .computed
                            .iter()
                            .map(|c| (&c.name, &c.computed_type, true, &c.location)),
                    );
                for (name, var_type, is_computed, location) in entries {
                    let qualified = format!("{}.{}", screen.name, name);
                    if self.symbol_table.has_symbol_in_current_scope(&qualified) {
                        self.error_coded(
                            "SCOPE002",
                            &format!(
                                "State variable '{}' is declared more than once in screen '{}'",
                                name, screen.name
                            ),
                            location.clone(),
                        );
                        continue;
                    }
                    self.symbol_table.create_symbol(
                        qualified,
                        SymbolKind::StateVariable {
                            var_type: var_type.clone(),
                            scope: crate::hir::HirStateScope::Screen,
                            is_computed,
                            screen_name: Some(screen.name.clone()),
                        },
                        self.symbol_table.current_scope_id(),
                        location.clone(),
                    );
                }
            }
        }

        if self.errors.is_empty() {
            Ok(())
        } else {
            Err(())
        }
    }

    /// Create each class's scope and field symbols, and link it to its
    /// parent, before any class body is resolved: a class declared before
    /// its parent still sees the fields it inherits. An unknown parent is
    /// left unlinked; `resolve_class` reports it.
    fn register_class_fields(&mut self, classes: &[HirClass]) {
        for class in classes {
            if self.class_members.contains_key(&class.name) {
                continue;
            }
            let Some(class_symbol_id) = self.symbol_table.lookup_symbol(&class.name) else {
                continue;
            };
            let parent_symbol_id = class
                .parent
                .as_ref()
                .and_then(|parent| self.symbol_table.lookup_symbol(parent));
            let class_scope = self.symbol_table.create_scope(None);
            let mut field_symbol_ids = Vec::with_capacity(class.fields.len());
            for field in &class.fields {
                let field_symbol_id = self.symbol_table.create_symbol(
                    field.name.clone(),
                    SymbolKind::Field {
                        class_id: class_symbol_id,
                        field_type: field.field_type.clone(),
                    },
                    class_scope,
                    field.location.clone(),
                );
                // A declaration outside `public:` is private (SEM005).
                if field.is_private {
                    self.symbol_table
                        .mark_as_private(field_symbol_id, class.name.clone());
                }
                field_symbol_ids.push(field_symbol_id);
            }
            if let Some(class_symbol) = self.symbol_table.get_symbol_mut(class_symbol_id) {
                if let SymbolKind::Class { fields, parent, .. } = &mut class_symbol.kind {
                    *fields = field_symbol_ids.clone();
                    *parent = parent_symbol_id;
                }
            }
            self.class_members
                .insert(class.name.clone(), (class_scope, field_symbol_ids));
        }
    }

    /// Resolve all functions
    fn resolve_functions(
        &mut self,
        functions: &[HirFunction],
    ) -> Result<Vec<ResolvedHirFunction>, ()> {
        let mut resolved_functions = Vec::new();

        for function in functions {
            resolved_functions.push(self.resolve_function(function.clone())?);
        }

        Ok(resolved_functions)
    }

    /// Resolve a single function
    fn resolve_function(&mut self, function: HirFunction) -> Result<ResolvedHirFunction, ()> {
        // Find function symbol
        let function_symbol_id =
            self.symbol_table
                .lookup_symbol(&function.name)
                .ok_or_else(|| {
                    self.error(
                        &format!("Function '{}' not found in symbol table", function.name),
                        function.location.clone(),
                    );
                })?;

        // Create function scope
        let function_scope = self.symbol_table.create_scope(None);
        self.symbol_table.enter_scope(function_scope);
        self.current_function = Some(function_symbol_id);
        let previous_return_type = self.current_function_return_type.clone();
        self.current_function_return_type = function.return_type.clone();

        let resolved_parameters =
            self.resolve_parameters(&function.parameters, function_scope, &function.location)?;

        // If this function belongs to a screen (owner_screen is set), temporarily
        // set current_screen so that SCOPE005 allows access to that screen's state.
        let previous_screen = self.current_screen.clone();
        if let Some(ref screen_name) = function.owner_screen {
            self.current_screen = Some(screen_name.clone());
        }

        // Resolve function body
        let resolved_body = self.resolve_block(&function.body)?;

        // Exit function scope
        self.symbol_table.exit_scope();
        self.current_function = None;
        self.current_function_return_type = previous_return_type;
        self.current_screen = previous_screen;

        Ok(ResolvedHirFunction {
            name: function.name,
            symbol_id: function_symbol_id,
            parameters: resolved_parameters,
            return_type: function.return_type,
            body: resolved_body,
            is_start: function.is_start,
            location: function.location,
        })
    }

    /// Declare `parameters` in `scope` and resolve their default values.
    /// Two parameters of one function sharing a name is SEM003; the error
    /// points at `owner` (the function), parameters carry no position.
    fn resolve_parameters(
        &mut self,
        parameters: &[HirParameter],
        scope: ScopeId,
        owner: &SourceLocation,
    ) -> Result<Vec<ResolvedHirParameter>, ()> {
        let mut resolved = Vec::with_capacity(parameters.len());
        for (index, param) in parameters.iter().enumerate() {
            if parameters[..index].iter().any(|p| p.name == param.name) {
                self.error_with_code(
                    &format!("Parameter '{}' is declared more than once", param.name),
                    "SEM003",
                    owner.clone(),
                );
                return Err(());
            }
            let symbol_id = self.symbol_table.create_symbol(
                param.name.clone(),
                SymbolKind::Parameter {
                    param_type: param.param_type.clone(),
                },
                scope,
                param.location.clone(),
            );
            let default_value = match &param.default_value {
                Some(default_expr) => Some(self.resolve_expression(default_expr)?),
                None => None,
            };
            resolved.push(ResolvedHirParameter {
                name: param.name.clone(),
                symbol_id,
                param_type: param.param_type.clone(),
                default_value,
                list_behavior: param.list_behavior,
                location: param.location.clone(),
            });
        }
        Ok(resolved)
    }

    /// Resolve all classes
    fn resolve_classes(&mut self, classes: &[HirClass]) -> Result<Vec<ResolvedHirClass>, ()> {
        let mut resolved_classes = Vec::new();

        for class in classes {
            let had_constructor = class.constructor.as_ref().is_some_and(|c| !c.is_automatic);
            let is_automatic = class.constructor.as_ref().is_some_and(|c| c.is_automatic);
            let mut class = Self::with_list_behavior_prologue(class, classes);
            if is_automatic {
                // The automatic constructor stores the parent's fields
                // itself (decision 2.10); the parent's is automatic too.
            } else if had_constructor {
                self.add_implicit_base_call(&mut class, classes);
            } else {
                self.require_constructor_for_parent(&class, classes);
            }
            resolved_classes.push(self.resolve_class(class)?);
        }

        Ok(resolved_classes)
    }

    /// A child of a parent with a written constructor declares its own
    /// constructor and calls `base(...)` there; without one the parent's
    /// constructor would never run (decision 2.11, CLS-06): CLASS011.
    fn require_constructor_for_parent(&mut self, class: &HirClass, classes: &[HirClass]) {
        let Some(parent_name) = class.parent.as_ref() else {
            return;
        };
        let Some(parent) = classes.iter().find(|k| &k.name == parent_name) else {
            return;
        };
        if parent.constructor.is_none() {
            return;
        }
        self.error_with_help(
            &format!(
                "Class '{}' must declare a constructor that calls base(...): '{}' has a constructor",
                class.name, parent.name
            ),
            Some(format!(
                "Add `constructor(...)` to '{}' and call `base(...)` with the arguments of the constructor of '{}'",
                class.name, parent.name
            )),
            class.location.clone(),
            "CLASS011",
        );
    }

    /// A child constructor runs its parent's constructor before its own code
    /// (15-classes-and-objects.md "Calling the Parent Constructor"). When the
    /// constructor does not call `base(...)` itself, the parent's constructor
    /// runs first, as if `base()` were the first statement; that needs the
    /// parent's constructor to take no required arguments, otherwise the
    /// compiler cannot supply them: CLASS011.
    fn add_implicit_base_call(&mut self, class: &mut HirClass, classes: &[HirClass]) {
        let Some(parent_name) = class.parent.as_ref() else {
            return;
        };
        let Some(parent) = classes.iter().find(|k| &k.name == parent_name) else {
            return;
        };
        let Some(constructor) = class.constructor.as_mut() else {
            return;
        };
        if Self::block_calls_base(&constructor.body) {
            return;
        }
        // A parent with no written constructor has the automatic one, which
        // only stores its arguments: the fields already hold their starting
        // values, so there is nothing to run (decision 2.10).
        if parent.constructor.as_ref().is_some_and(|c| c.is_automatic) {
            return;
        }
        if let Some(parent_constructor) = &parent.constructor {
            let required: Vec<String> = parent_constructor
                .parameters
                .iter()
                .filter(|p| p.default_value.is_none())
                .map(|p| format!("{} {}", hir_type_text(&p.param_type), p.name))
                .collect();
            if !required.is_empty() {
                self.error_with_code(
                    &format!(
                        "Constructor of '{}' must call base(...): the constructor of '{}' needs arguments ({})",
                        class.name,
                        parent.name,
                        required.join(", ")
                    ),
                    "CLASS011",
                    constructor.location.clone(),
                );
                return;
            }
        }
        // The parent's constructor is written: the child calls it with
        // `base(...)` itself (decision 2.11 of batch 2). The old form ran
        // it as if `base()` came first, which the rewrite writes in.
        if !constructor.body.statements.is_empty() {
            let at = SourceLocation {
                line: constructor.location.line + 1,
                column: 1,
                byte_start: None,
                byte_end: None,
                file: constructor.location.file.clone(),
            };
            if crate::migrate::collector::active() {
                crate::migrate::collector::record(
                    "base-call",
                    at,
                    crate::migrate::collector::SiteKind::LineBefore {
                        text: "base()".to_string(),
                    },
                );
            } else if crate::migrate::rules::enforced("base-call") {
                self.error_with_help(
                    &format!(
                        "Constructor of '{}' must call `base()` first: '{}' has a written constructor",
                        class.name, parent.name
                    ),
                    Some("constructor(integer a)\n\tbase()\n\tage = a".to_string()),
                    constructor.location.clone(),
                    "CLASS011",
                );
                return;
            }
        }
        let location = constructor.location.clone();
        constructor.body.statements.insert(
            0,
            HirStatement::Expression {
                expression: HirExpression::BaseCall {
                    arguments: Vec::new(),
                    location: location.clone(),
                },
                location,
            },
        );
    }

    /// Whether `block` calls `base(...)`, at any depth of its statements.
    fn block_calls_base(block: &HirBlock) -> bool {
        block.statements.iter().any(|statement| match statement {
            HirStatement::Expression {
                expression: HirExpression::BaseCall { .. },
                ..
            } => true,
            HirStatement::If {
                then_branch,
                else_branch,
                ..
            } => {
                Self::block_calls_base(then_branch)
                    || else_branch.as_ref().is_some_and(Self::block_calls_base)
            }
            HirStatement::For { body, .. } | HirStatement::While { body, .. } => {
                Self::block_calls_base(body)
            }
            _ => false,
        })
    }

    /// `class` with its constructor starting by giving every list field
    /// declared with a behavior modifier (`list<T>.unique items`), its own or
    /// inherited, that behavior: the field's list is created by the field
    /// initializer, the behavior lives in the list's header. A class without
    /// a constructor gets one holding only these statements.
    fn with_list_behavior_prologue(class: &HirClass, classes: &[HirClass]) -> HirClass {
        let mut prologue = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut current = Some(class);
        while let Some(c) = current {
            if !seen.insert(c.name.as_str()) {
                break;
            }
            for field in &c.fields {
                if field.list_behavior == crate::ast::ListBehavior::Default {
                    continue;
                }
                let loc = field.location.clone();
                let this_field = HirExpression::FieldAccess {
                    object: Box::new(HirExpression::Variable {
                        name: "this".to_string(),
                        location: loc.clone(),
                    }),
                    field: field.name.clone(),
                    location: loc.clone(),
                };
                prologue.push(HirStatement::Expression {
                    expression: HirExpression::MethodCall {
                        argument_labels: Vec::new(),
                        receiver: Box::new(this_field),
                        method: "setFlags".to_string(),
                        arguments: vec![HirExpression::Literal {
                            value: crate::ast::Value::Integer(i64::from(
                                field.list_behavior.to_flags(),
                            )),
                            location: loc.clone(),
                        }],
                        location: loc.clone(),
                    },
                    location: loc,
                });
            }
            current = c
                .parent
                .as_ref()
                .and_then(|parent| classes.iter().find(|k| &k.name == parent));
        }
        let mut class = class.clone();
        if prologue.is_empty() {
            return class;
        }
        let constructor = class.constructor.get_or_insert_with(|| HirConstructor {
            parameters: Vec::new(),
            body: HirBlock {
                statements: Vec::new(),
                location: class.location.clone(),
            },
            stores_parameters: false,
            is_automatic: false,
            location: class.location.clone(),
        });
        if constructor.is_automatic {
            // The automatic constructor first stores its arguments, which
            // replace the fields' lists; the behavior goes on the stored ones.
            constructor.body.statements.append(&mut prologue);
        } else {
            prologue.append(&mut constructor.body.statements);
            constructor.body.statements = prologue;
        }
        class
    }

    /// Resolve a single class
    fn resolve_class(&mut self, class: HirClass) -> Result<ResolvedHirClass, ()> {
        // Find class symbol
        let class_symbol_id = self
            .symbol_table
            .lookup_symbol(&class.name)
            .ok_or_else(|| {
                self.error(
                    &format!("Class '{}' not found in symbol table", class.name),
                    class.location.clone(),
                );
            })?;

        // Resolve parent class if exists
        let parent_symbol_id = if let Some(parent_name) = &class.parent {
            let parent_id = self
                .symbol_table
                .lookup_symbol(parent_name)
                .ok_or_else(|| {
                    self.error_coded(
                        "CLASS001",
                        &format!("Parent class '{}' not found", parent_name),
                        class.location.clone(),
                    );
                })?;
            Some(parent_id)
        } else {
            None
        };

        // Lookup constructor symbol - it was already created in the first pass (register_top_level_symbols)
        // This ensures constructors are available before global functions are resolved
        let constructor_name = format!("{}.constructor", class.name);
        let constructor_symbol_id = self
            .symbol_table
            .lookup_symbol(&constructor_name)
            .ok_or_else(|| {
                self.error(
                    &format!("Constructor symbol for class '{}' not found - this is an internal compiler error", class.name),
                    class.location.clone(),
                );
            })?;

        // The class scope and field symbols were created by
        // `register_class_fields`.
        let Some((class_scope, field_symbol_ids)) = self.class_members.get(&class.name).cloned()
        else {
            self.error(
                &format!(
                    "Fields of class '{}' were not registered - this is an internal compiler error",
                    class.name
                ),
                class.location.clone(),
            );
            return Err(());
        };
        self.symbol_table.enter_scope(class_scope);
        self.current_class = Some(class_symbol_id);

        // Resolve field initializers
        let mut resolved_fields = Vec::new();

        for (field, &field_symbol_id) in class.fields.iter().zip(field_symbol_ids.iter()) {
            let resolved_initializer = if let Some(init) = &field.initializer {
                Some(self.resolve_expression(init)?)
            } else {
                None
            };

            resolved_fields.push(ResolvedHirField {
                name: field.name.clone(),
                symbol_id: field_symbol_id,
                field_type: field.field_type.clone(),
                initializer: resolved_initializer,
                list_behavior: field.list_behavior,
                location: field.location.clone(),
            });
        }

        // Resolve methods — two-pass to allow mutual method references.
        // Pass 1: register all method symbols in class_scope so that any method
        //         body can call any other method (including private ones) by name.
        let mut resolved_methods = Vec::new();
        let mut method_symbol_ids = Vec::new();

        for method in &class.methods {
            let method_symbol_id = self.symbol_table.create_symbol(
                method.name.clone(),
                SymbolKind::Method {
                    class_id: class_symbol_id,
                    parameters: method
                        .parameters
                        .iter()
                        .map(|p| p.param_type.clone())
                        .collect(),
                    return_type: method.return_type.clone(),
                },
                class_scope,
                method.location.clone(),
            );
            if method.is_private {
                self.symbol_table
                    .mark_as_private(method_symbol_id, class.name.clone());
            }
            method_symbol_ids.push(method_symbol_id);
        }

        // Update class symbol with method IDs now so lookup_class_method works
        // during body resolution below.
        if let Some(class_symbol) = self.symbol_table.get_symbol_mut(class_symbol_id) {
            if let SymbolKind::Class { methods, .. } = &mut class_symbol.kind {
                *methods = method_symbol_ids.clone();
            }
        }

        // Resolve the constructor once the methods are registered, so a bare
        // call in its body names the class's own method (symbol was already
        // created in global scope).
        let resolved_constructor = if let Some(constructor) = &class.constructor {
            // Use explicit constructor
            Some(self.resolve_constructor(constructor, class_symbol_id, constructor_symbol_id)?)
        } else {
            // NOTE: Generate default constructor with empty body
            Some(ResolvedHirConstructor {
                symbol_id: constructor_symbol_id,
                parameters: vec![],
                body: ResolvedHirBlock {
                    statements: vec![], // Empty body for default constructor
                    location: class.location.clone(),
                },
                is_automatic: false,
                is_implicit: true,
                location: class.location.clone(),
            })
        };

        // Pass 2: resolve method bodies (all symbols are visible in class_scope).
        for (method, &method_symbol_id) in class.methods.iter().zip(method_symbol_ids.iter()) {
            let resolved_method =
                self.resolve_method(method.clone(), class_symbol_id, method_symbol_id)?;
            resolved_methods.push(resolved_method);
        }

        // Resolve always: block expressions in class scope (fields are visible here)
        let mut resolved_invariants = Vec::new();
        for invariant in &class.invariants {
            match self.resolve_expression(&invariant.condition) {
                Ok(resolved) => resolved_invariants.push(crate::ast::SourcedCondition {
                    condition: resolved,
                    text: invariant.text.clone(),
                    line: invariant.line,
                }),
                Err(()) => {
                    // Error already logged by resolve_expression; skip this condition
                }
            }
        }

        // Resolve capability names claimed via the class header's
        // `can C1, C2, ...` clause. SEM012 for unknown names or names that
        // resolve to something other than a capability. Full method-signature
        // validation runs later in `validate_class_capability_conformance`.
        let mut capability_ids: Vec<SymbolId> = Vec::new();
        for cap_name in &class.capabilities {
            match self.symbol_table.lookup_symbol(cap_name) {
                Some(sym_id) => {
                    let is_capability = matches!(
                        self.symbol_table.get_symbol(sym_id).map(|s| &s.kind),
                        Some(SymbolKind::Capability { .. })
                    );
                    if is_capability {
                        capability_ids.push(sym_id);
                    } else {
                        self.error_with_code(
                            &format!(
                                "'{}' is not a capability — class '{}' cannot claim it via `can`",
                                cap_name, class.name
                            ),
                            "SEM012",
                            class.location.clone(),
                        );
                    }
                }
                None => {
                    self.error_with_code(
                        &format!(
                            "Undefined capability '{}' in `can` clause of class '{}'",
                            cap_name, class.name
                        ),
                        "SEM012",
                        class.location.clone(),
                    );
                }
            }
        }

        // Exit class scope
        self.symbol_table.exit_scope();
        self.current_class = None;

        Ok(ResolvedHirClass {
            name: class.name,
            symbol_id: class_symbol_id,
            parent: parent_symbol_id,
            fields: resolved_fields,
            constructor: resolved_constructor,
            methods: resolved_methods,
            invariants: resolved_invariants,
            capabilities: capability_ids,
            location: class.location,
        })
    }

    /// Resolve a constructor
    fn resolve_constructor(
        &mut self,
        constructor: &HirConstructor,
        class_id: SymbolId,
        constructor_symbol_id: SymbolId,
    ) -> Result<ResolvedHirConstructor, ()> {
        // Create constructor scope
        let constructor_scope = self.symbol_table.create_scope(None);
        self.symbol_table.enter_scope(constructor_scope);

        // Set current class for implicit field access
        let previous_class = self.current_class;
        self.current_class = Some(class_id);

        let resolved_parameters = self.resolve_parameters(
            &constructor.parameters,
            constructor_scope,
            &constructor.location,
        )?;

        // Resolve body
        let resolved_body = self.resolve_block(&constructor.body)?;

        // Exit constructor scope and restore previous class context
        self.symbol_table.exit_scope();
        self.current_class = previous_class;

        Ok(ResolvedHirConstructor {
            symbol_id: constructor_symbol_id,
            parameters: resolved_parameters,
            body: resolved_body,
            is_automatic: constructor.is_automatic,
            is_implicit: false,
            location: constructor.location.clone(),
        })
    }

    /// Resolve a method
    fn resolve_method(
        &mut self,
        method: HirMethod,
        class_id: SymbolId,
        method_id: SymbolId,
    ) -> Result<ResolvedHirMethod, ()> {
        // Create method scope
        let method_scope = self.symbol_table.create_scope(None);
        self.symbol_table.enter_scope(method_scope);
        self.current_function = Some(method_id);

        // Set current class for implicit field access
        let previous_class = self.current_class;
        self.current_class = Some(class_id);
        let previous_return_type = self.current_function_return_type.clone();
        self.current_function_return_type = Some(method.return_type.clone());

        let resolved_parameters =
            self.resolve_parameters(&method.parameters, method_scope, &method.location)?;

        // Resolve body
        let resolved_body = self.resolve_block(&method.body)?;

        // Exit method scope and restore previous class context
        self.symbol_table.exit_scope();
        self.current_function = None;
        self.current_class = previous_class;
        self.current_function_return_type = previous_return_type;

        Ok(ResolvedHirMethod {
            name: method.name,
            symbol_id: method_id,
            parameters: resolved_parameters,
            return_type: method.return_type,
            body: resolved_body,
            location: method.location,
        })
    }

    /// Resolve tests
    fn resolve_tests(&mut self, tests: &[HirTest]) -> Result<Vec<ResolvedHirTest>, ()> {
        let mut resolved_tests = Vec::new();

        for test in tests {
            // Create test scope
            let test_scope = self.symbol_table.create_scope(None);
            self.symbol_table.enter_scope(test_scope);

            let resolved_body = self.resolve_block(&test.body)?;

            self.symbol_table.exit_scope();

            resolved_tests.push(ResolvedHirTest {
                name: test.name.clone(),
                description: test.description.clone(),
                body: resolved_body,
                is_endpoint: test.is_endpoint,
                location: test.location.clone(),
            });
        }

        Ok(resolved_tests)
    }

    /// Resolve external functions (WASM imports)
    fn resolve_externals(
        &mut self,
        externals: &[crate::hir::HirExternalFunction],
    ) -> Result<Vec<crate::resolver::ResolvedHirExternalFunction>, ()> {
        let mut resolved_externals = Vec::new();

        for external in externals {
            // External function parameters - convert to resolved parameters
            let resolved_parameters: Vec<ResolvedHirParameter> = external
                .parameters
                .iter()
                .enumerate()
                .map(|(idx, p)| ResolvedHirParameter {
                    name: p.name.clone(),
                    symbol_id: SymbolId(10000 + idx), // Synthetic ID for external params
                    param_type: p.param_type.clone(),
                    default_value: None,
                    list_behavior: p.list_behavior,
                    location: p.location.clone(),
                })
                .collect();

            resolved_externals.push(crate::resolver::ResolvedHirExternalFunction {
                name: external.name.clone(),
                parameters: resolved_parameters,
                return_type: external.return_type.clone(),
                module: external.module.clone(),
                location: external.location.clone(),
            });
        }

        Ok(resolved_externals)
    }

    /// Resolve state block
    fn resolve_state_block(
        &mut self,
        state_block: &HirStateBlock,
    ) -> Result<ResolvedHirStateBlock, ()> {
        let mut resolved_declarations = Vec::new();

        for decl in &state_block.declarations {
            // Look up symbol_id from symbol table
            let Some(symbol_id) = self
                .symbol_table
                .lookup_symbol_in_scope(&decl.name, ScopeId(0))
            else {
                self.error(
                    &format!(
                        "State variable '{}' was not registered - this is an internal compiler error",
                        decl.name
                    ),
                    decl.location.clone(),
                );
                return Err(());
            };

            // Resolve the initializer expression
            let resolved_initializer = self.resolve_expression(&decl.initializer)?;

            resolved_declarations.push(ResolvedHirStateDeclaration {
                symbol_id,
                name: decl.name.clone(),
                state_type: decl.state_type.clone(),
                initializer: resolved_initializer,
                location: decl.location.clone(),
            });
        }

        // Resolve computed state declarations.
        // Each computed declaration body is resolved in its own block scope so
        // that temporaries defined inside the body don't leak into the state scope.
        let mut resolved_computed: Vec<crate::resolver::ResolvedHirComputedDeclaration> =
            Vec::new();
        for comp in &state_block.computed {
            // The symbol was already registered in register_top_level_symbols; look it up.
            let Some(symbol_id) = self
                .symbol_table
                .lookup_symbol_in_scope(&comp.name, ScopeId(0))
            else {
                self.error(
                    &format!(
                        "Computed state '{}' was not registered - this is an internal compiler error",
                        comp.name
                    ),
                    comp.location.clone(),
                );
                return Err(());
            };

            let resolved_body = self.resolve_block(&comp.body)?;

            resolved_computed.push(crate::resolver::ResolvedHirComputedDeclaration {
                symbol_id,
                name: comp.name.clone(),
                computed_type: comp.computed_type.clone(),
                body: resolved_body,
                location: comp.location.clone(),
            });
        }

        // Resolve state invariant rules
        let mut resolved_rules = Vec::new();
        for rule in &state_block.rules {
            let resolved_rule = self.resolve_expression(&rule.condition)?;
            resolved_rules.push(crate::ast::SourcedCondition {
                condition: resolved_rule,
                text: rule.text.clone(),
                line: rule.line,
            });
        }

        Ok(ResolvedHirStateBlock {
            declarations: resolved_declarations,
            computed: resolved_computed,
            rules: resolved_rules,
            scope: state_block.scope,
            location: state_block.location.clone(),
        })
    }

    /// Resolve a block of statements
    fn resolve_block(&mut self, block: &HirBlock) -> Result<ResolvedHirBlock, ()> {
        // Create block scope
        let block_scope = self.symbol_table.create_scope(None);
        self.symbol_table.enter_scope(block_scope);

        let mut resolved_statements = Vec::new();
        for statement in &block.statements {
            resolved_statements.push(self.resolve_statement(statement)?);
        }

        self.symbol_table.exit_scope();

        Ok(ResolvedHirBlock {
            statements: resolved_statements,
            location: block.location.clone(),
        })
    }

    /// SCOPE002: a variable (or `later` name) declared again in the *same*
    /// scope. Shadowing a name from an outer scope is allowed.
    fn check_redeclaration(&mut self, name: &str, location: &SourceLocation) {
        let current_scope = self.symbol_table.current_scope_id();
        let redeclared = self
            .symbol_table
            .lookup_symbol_in_current_scope(name)
            .and_then(|id| self.symbol_table.get_symbol(id))
            .is_some_and(|existing| existing.scope_id == current_scope);
        if redeclared {
            self.error_with_code(
                &format!("Variable '{}' is already declared in this scope", name),
                "SCOPE002",
                location.clone(),
            );
        }
    }

    /// Resolve a statement
    fn resolve_statement(&mut self, statement: &HirStatement) -> Result<ResolvedHirStatement, ()> {
        match statement {
            HirStatement::VariableDeclaration {
                name,
                var_type,
                initializer,
                is_mutable,
                location,
            } => {
                let initializer_resolved = if let Some(init) = initializer {
                    Some(self.resolve_expression(init)?)
                } else {
                    None
                };

                let current_scope = self.symbol_table.current_scope_id();
                self.check_redeclaration(name, location);

                let symbol_id = self.symbol_table.create_symbol(
                    name.clone(),
                    SymbolKind::Variable {
                        var_type: var_type.clone(),
                        is_mutable: *is_mutable,
                    },
                    current_scope,
                    location.clone(),
                );

                Ok(ResolvedHirStatement::VariableDeclaration {
                    name: name.clone(),
                    symbol_id,
                    var_type: var_type.clone(),
                    initializer: initializer_resolved,
                    location: location.clone(),
                })
            }

            HirStatement::Assignment {
                target,
                value,
                location,
            } => {
                let resolved_target = self.resolve_lvalue(target)?;
                let resolved_value = self.resolve_expression(value)?;

                Ok(ResolvedHirStatement::Assignment {
                    target: resolved_target,
                    value: resolved_value,
                    location: location.clone(),
                })
            }

            HirStatement::Expression {
                expression,
                location,
            } => {
                let resolved_expression = self.resolve_expression(expression)?;

                Ok(ResolvedHirStatement::Expression {
                    expression: resolved_expression,
                    location: location.clone(),
                })
            }

            HirStatement::Return { value, location } => {
                let resolved_value = if let Some(val) = value {
                    Some(self.resolve_expression(val)?)
                } else {
                    None
                };

                Ok(ResolvedHirStatement::Return {
                    value: resolved_value,
                    location: location.clone(),
                })
            }

            HirStatement::If {
                condition,
                then_branch,
                else_branch,
                location,
            } => {
                let resolved_condition = self.resolve_expression(condition)?;
                let resolved_then = self.resolve_block(then_branch)?;
                let resolved_else = if let Some(else_block) = else_branch {
                    Some(self.resolve_block(else_block)?)
                } else {
                    None
                };

                Ok(ResolvedHirStatement::If {
                    condition: resolved_condition,
                    then_branch: resolved_then,
                    else_branch: resolved_else,
                    location: location.clone(),
                })
            }

            HirStatement::For {
                variable,
                iterable,
                body,
                location,
            } => {
                let resolved_iterable = self.resolve_expression(iterable)?;

                // Create new scope for loop variable
                let loop_scope = self.symbol_table.create_scope(None);
                self.symbol_table.enter_scope(loop_scope);

                let var_symbol_id = self.symbol_table.create_symbol(
                    variable.clone(),
                    SymbolKind::Variable {
                        var_type: HirType::Inferred {
                            id: 0,
                            location: location.clone(),
                        },
                        // The loop header sets the name; the body only
                        // reads it (SCOPE007, gap CF-06).
                        is_mutable: true,
                    },
                    loop_scope,
                    location.clone(),
                );
                self.loop_variables.insert(var_symbol_id);

                let resolved_body = self.resolve_block(body)?;

                self.symbol_table.exit_scope();

                Ok(ResolvedHirStatement::For {
                    variable: variable.clone(),
                    variable_symbol_id: var_symbol_id,
                    iterable: resolved_iterable,
                    body: resolved_body,
                    location: location.clone(),
                })
            }

            HirStatement::While {
                condition,
                body,
                location,
            } => {
                let resolved_condition = self.resolve_expression(condition)?;

                // Create new scope for while body
                let loop_scope = self.symbol_table.create_scope(None);
                self.symbol_table.enter_scope(loop_scope);

                let resolved_body = self.resolve_block(body)?;

                self.symbol_table.exit_scope();

                Ok(ResolvedHirStatement::While {
                    condition: resolved_condition,
                    body: resolved_body,
                    location: location.clone(),
                })
            }

            HirStatement::Print {
                expression,
                newline,
                location,
            } => {
                let resolved_expression = self.resolve_expression(expression)?;

                Ok(ResolvedHirStatement::Print {
                    expression: resolved_expression,
                    newline: *newline,
                    location: location.clone(),
                })
            }

            HirStatement::LaterAssignment {
                variable,
                declared_type,
                expression,
                location,
            } => {
                let resolved_expression = self.resolve_expression(expression)?;
                self.check_redeclaration(variable, location);

                // Create symbol for the variable being assigned
                let symbol_id = self.symbol_table.create_symbol(
                    variable.clone(),
                    SymbolKind::Variable {
                        var_type: HirType::Void, // Type will be inferred later
                        is_mutable: true,        // Later assignments make variables mutable
                    },
                    self.symbol_table.current_scope_id(),
                    location.clone(),
                );

                Ok(ResolvedHirStatement::LaterAssignment {
                    variable: variable.clone(),
                    symbol_id,
                    declared_type: declared_type.clone(),
                    expression: resolved_expression,
                    location: location.clone(),
                })
            }

            HirStatement::Background {
                expression,
                handler,
                location,
            } => {
                let resolved_expression = self.resolve_expression(expression)?;
                let handler = match handler {
                    Some(block) => {
                        let scope = self.symbol_table.create_scope(None);
                        self.symbol_table.enter_scope(scope);
                        let resolved = self.resolve_block(block);
                        self.symbol_table.exit_scope();
                        Some(resolved?)
                    }
                    None => None,
                };
                Ok(ResolvedHirStatement::Background {
                    expression: resolved_expression,
                    handler,
                    location: location.clone(),
                })
            }

            HirStatement::Break { location } => Ok(ResolvedHirStatement::Break {
                location: location.clone(),
            }),

            HirStatement::Continue { location } => Ok(ResolvedHirStatement::Continue {
                location: location.clone(),
            }),

            HirStatement::Require {
                condition,
                condition_text,
                location,
            } => {
                let resolved_condition = self.resolve_expression(condition)?;
                Ok(ResolvedHirStatement::Require {
                    condition: resolved_condition,
                    condition_text: condition_text.clone(),
                    location: location.clone(),
                })
            }

            HirStatement::Ensure {
                condition,
                condition_text,
                location,
            } => {
                // `result` in ensure conditions is a synthetic variable that refers to the
                // function's return value. It does not appear in the source — the MIR builder
                // captures the actual return value under this name just before evaluating
                // postconditions.
                //
                // To let the resolver accept `result` references without errors, we create a
                // temporary block scope and inject a `result` symbol with the enclosing
                // function's return type. The scope is exited immediately after the condition
                // is resolved, so `result` does not leak into the surrounding function scope.
                let ensure_scope = self.symbol_table.create_scope(None);
                self.symbol_table.enter_scope(ensure_scope);

                if let Some(return_type) = &self.current_function_return_type.clone() {
                    // Only inject `result` for non-void functions (ensure is a no-op for void).
                    if !matches!(return_type, HirType::Void) {
                        self.symbol_table.create_symbol(
                            "result".to_string(),
                            SymbolKind::Variable {
                                var_type: return_type.clone(),
                                is_mutable: false,
                            },
                            ensure_scope,
                            location.clone(),
                        );
                    }
                }

                let resolved_condition = self.resolve_expression(condition);

                self.symbol_table.exit_scope();

                Ok(ResolvedHirStatement::Ensure {
                    condition: resolved_condition?,
                    condition_text: condition_text.clone(),
                    location: location.clone(),
                })
            }
        }
    }

    /// Resolve an expression
    fn resolve_expression(
        &mut self,
        expression: &HirExpression,
    ) -> Result<ResolvedHirExpression, ()> {
        // Bound the recursion so a pathologically nested expression is an
        // error, not a stack overflow. The bound matches the type checker's
        // (`infer_expression`); a 1000-term `+` chain resolves well within
        // the main thread's stack.
        const MAX_EXPRESSION_RECURSION: usize = 1000;
        if self.expression_recursion_depth >= MAX_EXPRESSION_RECURSION {
            self.error_coded("SCOPE003", 
                &format!(
                    "Expression is nested too deeply (more than {} levels); split it into intermediate variables",
                    MAX_EXPRESSION_RECURSION
                ),
                expression.location().clone(),
            );
            return Err(());
        }

        // Increment recursion depth
        self.expression_recursion_depth += 1;

        let result = self.resolve_expression_internal(expression);

        // Decrement recursion depth
        self.expression_recursion_depth -= 1;

        result
    }

    /// Internal expression resolution logic — dispatches to per-kind helpers.
    fn resolve_expression_internal(
        &mut self,
        expression: &HirExpression,
    ) -> Result<ResolvedHirExpression, ()> {
        match expression {
            HirExpression::Literal { value, location } => {
                self.resolve_literal_expression(value, location)
            }
            HirExpression::Variable { name, location } => {
                self.resolve_variable_expression(name, location)
            }
            HirExpression::BinaryOp {
                left,
                op,
                right,
                location,
            } => self.resolve_binary_op_expression(left, op, right, location),
            HirExpression::UnaryOp {
                op,
                operand,
                location,
            } => self.resolve_unary_op_expression(op, operand, location),
            HirExpression::Call {
                function,
                arguments,
                location,
            } => self.resolve_call_expression(function, arguments, location),
            HirExpression::MethodCall {
                receiver,
                method,
                arguments,
                argument_labels,
                location,
            } => {
                let mut resolved =
                    self.resolve_method_call_expression(receiver, method, arguments, location)?;
                if argument_labels.is_empty() {
                    return Ok(resolved);
                }
                // Named arguments are matched to the parameters by the type
                // checker, which knows the receiver's class. A call the
                // resolver turns into anything but an instance method call
                // has no parameter list to match against.
                match &mut resolved {
                    ResolvedHirExpression::MethodCall {
                        argument_labels: labels,
                        ..
                    } => {
                        *labels = argument_labels.clone();
                        Ok(resolved)
                    }
                    _ => {
                        self.error_with_help(
                            &format!(
                                "FUNC008: named arguments are not supported for built-in or \
                                 namespace function `{}`; only user-defined functions and \
                                 methods with known parameter lists support named arguments",
                                method
                            ),
                            Some("Remove the named argument labels".to_string()),
                            location.clone(),
                            "FUNC008",
                        );
                        Err(())
                    }
                }
            }
            HirExpression::FieldAccess {
                object,
                field,
                location,
            } => self.resolve_field_access_expression(object, field, location),
            HirExpression::Index {
                array,
                index,
                location,
            } => self.resolve_index_expression(array, index, location),
            HirExpression::Array {
                elements,
                element_type,
                location,
            } => self.resolve_array_expression(elements, element_type, location),
            HirExpression::Constructor {
                class_name,
                arguments,
                location,
            } => self.resolve_constructor_expression(class_name, arguments, location),
            HirExpression::Cast {
                expression,
                target_type,
                location,
            } => self.resolve_cast_expression(expression, target_type, location),
            HirExpression::NamespaceCall {
                namespace,
                function,
                arguments,
                location,
            } => self.resolve_namespace_call_expression(namespace, function, arguments, location),
            HirExpression::StaticMethodCall {
                namespace,
                class_name,
                method,
                arguments,
                location,
            } => self.resolve_static_method_call_expression(
                namespace, class_name, method, arguments, location,
            ),
            HirExpression::OnError {
                expression,
                fallback,
                location,
            } => self.resolve_on_error_expression(expression, fallback, location),
            HirExpression::Conditional {
                condition,
                then_expr,
                else_expr,
                location,
            } => self.resolve_conditional_expression(condition, then_expr, else_expr, location),
            HirExpression::BaseCall {
                arguments,
                location,
            } => self.resolve_base_call_expression(arguments, location),
            HirExpression::Range {
                start,
                end,
                step,
                inclusive,
                location,
            } => self.resolve_range_expression(start, end, step, *inclusive, location),
            HirExpression::ObjectLiteral { fields, location } => {
                let mut resolved_fields = Vec::with_capacity(fields.len());
                for (key, value) in fields {
                    let resolved_value = self.resolve_expression(value)?;
                    resolved_fields.push((key.clone(), resolved_value));
                }
                Ok(ResolvedHirExpression::ObjectLiteral {
                    fields: resolved_fields,
                    location: location.clone(),
                })
            }
        }
    }

    // -----------------------------------------------------------------------
    // Per-expression-kind helpers
    // -----------------------------------------------------------------------

    /// Resolve a `Literal` expression — no name lookup required.
    fn resolve_literal_expression(
        &mut self,
        value: &crate::ast::Value,
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        Ok(ResolvedHirExpression::Literal {
            value: value.clone(),
            location: location.clone(),
        })
    }

    /// Resolve a `Variable` expression.
    ///
    /// Resolution order:
    /// 1. `this` keyword → `This` node when inside a class.
    /// 2. Local parameters / variables (shadow class fields).
    /// 3. Current-class fields (implicit `this.field` access).
    /// 4. Parent-class fields.
    /// 5. Normal scope lookup (SCOPE005 screen-local guard).
    /// 6. Error — variable not found (SCOPE001).
    fn resolve_variable_expression(
        &mut self,
        name: &str,
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        // Special case: `this` inside a class method resolves to the current instance
        if name == "this" {
            if let Some(current_class_id) = self.current_class {
                return Ok(ResolvedHirExpression::This {
                    class_symbol_id: current_class_id,
                    location: location.clone(),
                });
            }
            // `this` outside a class context is an error
            self.error_coded(
                "SEM002",
                "'this' can only be used inside a class method",
                location.clone(),
            );
            return Err(());
        }

        // IMPORTANT: Check for local variables/parameters FIRST before class fields
        // This follows standard variable shadowing rules:
        // - A local parameter shadows a field with the same name
        // - Use explicit `this.field` to access the field when shadowed
        // This enables patterns like: constructor(string name) { this.name = name }
        // where right-hand side `name` refers to the parameter
        if let Some(symbol_id) = self.symbol_table.lookup_symbol(name) {
            // Check if this is a parameter or local variable (not a field)
            if let Some(symbol) = self.symbol_table.get_symbol(symbol_id) {
                match &symbol.kind {
                    SymbolKind::Parameter { .. } | SymbolKind::Variable { .. } => {
                        // Found a local variable/parameter - use it (shadows any field)
                        return Ok(ResolvedHirExpression::Variable {
                            name: name.to_string(),
                            symbol_id,
                            location: location.clone(),
                        });
                    }
                    _ => {
                        // Not a local variable/parameter, continue to check fields
                    }
                }
            }
        }

        // If no local variable/parameter found, check for class fields (implicit
        // field access), including fields inherited from any ancestor.
        if let Some(current_class_id) = self.current_class {
            if let Some((field_id, _)) =
                self.symbol_table.lookup_class_field(current_class_id, name)
            {
                return Ok(ResolvedHirExpression::FieldAccess {
                    object: Box::new(ResolvedHirExpression::This {
                        class_symbol_id: current_class_id,
                        location: location.clone(),
                    }),
                    field: name.to_string(),
                    field_symbol_id: field_id,
                    location: location.clone(),
                });
            }
        }

        // Inside a screen, an unqualified name that is not a local variable or
        // parameter refers to the screen's own state first.
        if let Some((qualified, symbol_id)) = self.screen_scoped_symbol(name) {
            return Ok(ResolvedHirExpression::Variable {
                name: qualified,
                symbol_id,
                location: location.clone(),
            });
        }

        // Try to find the variable in normal scope (for non-shadowed cases)
        if let Some(symbol_id) = self.symbol_table.lookup_symbol(name) {
            // SCOPE005: Screen-local state cannot be accessed outside its screen.
            if let Some(symbol) = self.symbol_table.get_symbol(symbol_id) {
                if let SymbolKind::StateVariable {
                    screen_name: Some(ref owner_screen),
                    ..
                } = &symbol.kind
                {
                    let currently_in_owner = self
                        .current_screen
                        .as_deref()
                        .map(|s| s == owner_screen)
                        .unwrap_or(false);
                    if !currently_in_owner {
                        self.errors.push(CompilerError::Validation {
                            context: Box::new(
                                crate::error::ErrorContext::new(
                                    format!(
                                        "State variable '{}' is local to screen '{}' and cannot be accessed here",
                                        name, owner_screen
                                    ),
                                    Some(format!(
                                        "Screen-local state is private to its screen. \
                                         Access '{}' only from within screen '{}'.",
                                        name, owner_screen
                                    )),
                                    crate::error::ErrorType::Validation,
                                    Some(location.clone()),
                                )
                                .with_error_code("SCOPE005"),
                            ),
                        });
                        return Err(());
                    }
                }
            }

            return Ok(ResolvedHirExpression::Variable {
                name: name.to_string(),
                symbol_id,
                location: location.clone(),
            });
        }

        // SCOPE005: the name is another screen's state.
        if self.report_screen_state_access(name, location) {
            return Err(());
        }

        // If still not found, report error (SCOPE001: UseBeforeDeclaration)
        self.error_with_code(
            &format!("Variable '{}' not found", name),
            "SCOPE001",
            location.clone(),
        );
        Err(())
    }

    /// Inside a screen, resolve an unqualified name against the screen's own
    /// namespace (`Screen.name`). Local variables and parameters shadow the
    /// screen's state and functions, so a name that resolves to a symbol in a
    /// non-global scope is left alone.
    fn screen_scoped_symbol(&self, name: &str) -> Option<(String, SymbolId)> {
        let screen = self.current_screen.as_ref()?;
        if let Some(local_id) = self.symbol_table.lookup_symbol(name) {
            if let Some(local) = self.symbol_table.get_symbol(local_id) {
                if local.scope_id != ScopeId(0) {
                    return None;
                }
            }
        }
        let qualified = format!("{}.{}", screen, name);
        self.symbol_table
            .lookup_symbol(&qualified)
            .map(|sid| (qualified, sid))
    }

    /// Report SCOPE005 when `name` is not visible here but is a state variable
    /// of some screen other than the current one. Returns true when reported.
    fn report_screen_state_access(&mut self, name: &str, location: &SourceLocation) -> bool {
        let owner = self.screen_names.iter().find(|screen| {
            self.current_screen.as_deref() != Some(screen.as_str())
                && self
                    .symbol_table
                    .lookup_symbol(&format!("{}.{}", screen, name))
                    .and_then(|sid| self.symbol_table.get_symbol(sid))
                    .map(|sym| matches!(sym.kind, SymbolKind::StateVariable { .. }))
                    .unwrap_or(false)
        });
        let Some(owner) = owner.cloned() else {
            return false;
        };
        self.errors.push(CompilerError::Validation {
            context: Box::new(
                crate::error::ErrorContext::new(
                    format!(
                        "State variable '{}' is local to screen '{}' and cannot be accessed here",
                        name, owner
                    ),
                    Some(format!(
                        "Screen-local state is private to its screen. \
                         Access '{}' only from within screen '{}'.",
                        name, owner
                    )),
                    crate::error::ErrorType::Validation,
                    Some(location.clone()),
                )
                .with_error_code("SCOPE005"),
            ),
        });
        true
    }

    /// Resolve a `BinaryOp` expression.
    fn resolve_binary_op_expression(
        &mut self,
        left: &HirExpression,
        op: &HirBinaryOp,
        right: &HirExpression,
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        // `value is T`: a type test when the right side names a core type or
        // a class rather than a value (expressions.md, decision 1.3).
        if matches!(op, HirBinaryOp::Is) {
            if let HirExpression::Variable {
                name,
                location: type_location,
            } = right
            {
                if let Some(type_name) = self.type_test_target(name) {
                    let resolved_left = self.resolve_expression(left)?;
                    return Ok(ResolvedHirExpression::MethodCall {
                        receiver: Box::new(resolved_left),
                        method: crate::typechecker::tast::TYPE_TEST_METHOD.to_string(),
                        method_symbol_id: None,
                        arguments: vec![ResolvedHirExpression::Literal {
                            value: crate::ast::Value::String(type_name),
                            location: type_location.clone(),
                        }],
                        argument_labels: Vec::new(),
                        location: location.clone(),
                    });
                }
            }
        }

        let resolved_left = self.resolve_expression(left)?;
        let resolved_right = self.resolve_expression(right)?;

        Ok(ResolvedHirExpression::BinaryOp {
            left: Box::new(resolved_left),
            op: op.clone(),
            right: Box::new(resolved_right),
            location: location.clone(),
        })
    }

    /// The type a name on the right of `is` names, when it is not a value:
    /// a core type name or a class. A variable, parameter or field of that
    /// name is a value, compared by identity.
    fn type_test_target(&self, name: &str) -> Option<String> {
        if let Some(symbol_id) = self.symbol_table.lookup_symbol(name) {
            if let Some(symbol) = self.symbol_table.get_symbol(symbol_id) {
                match &symbol.kind {
                    SymbolKind::Class { .. } => return Some(name.to_string()),
                    SymbolKind::Parameter { .. }
                    | SymbolKind::Variable { .. }
                    | SymbolKind::StateVariable { .. } => return None,
                    _ => {}
                }
            }
        }
        if let Some(class_id) = self.current_class {
            if self
                .symbol_table
                .lookup_class_field(class_id, name)
                .is_some()
            {
                return None;
            }
        }
        crate::typechecker::tast::TYPE_TEST_CORE_TYPES
            .contains(&name)
            .then(|| name.to_string())
    }

    /// Resolve a `UnaryOp` expression.
    fn resolve_unary_op_expression(
        &mut self,
        op: &HirUnaryOp,
        operand: &HirExpression,
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        let resolved_operand = self.resolve_expression(operand)?;

        Ok(ResolvedHirExpression::UnaryOp {
            op: op.clone(),
            operand: Box::new(resolved_operand),
            location: location.clone(),
        })
    }

    /// Resolve a direct `Call` expression.
    ///
    /// Handles, in order:
    /// 1. Implicit method dispatch when inside a class whose method matches the name.
    /// 2. `html(…)` → `htmlResponse(…)` rewrite when `html` is not yet registered.
    /// 3. Default-argument injection for language-alias bridge functions.
    /// 4. Namespace rewrite shortcuts: `input(…)`, `json(…)`, `html(…)`.
    /// 5. Constructor dispatch when the name resolves to a class symbol.
    /// 6. Plain function call.
    fn resolve_call_expression(
        &mut self,
        function: &str,
        arguments: &[HirExpression],
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        // `import: Module.fn as alias` makes `alias(...)` call `fn`.
        let item_alias = self
            .import_item_aliases
            .get(function)
            .filter(|_| self.symbol_table.lookup_symbol(function).is_none())
            .cloned();
        let function: &str = item_alias.as_deref().unwrap_or(function);
        // `req.method.toString()` written as one dotted name: a method on a
        // plugin field.
        if let Some((prefix, method)) = function.rsplit_once('.') {
            if let Some(receiver) = self.plugin_field_receiver(prefix, location) {
                let mut resolved_arguments = Vec::new();
                for arg in arguments {
                    resolved_arguments.push(self.resolve_expression(arg)?);
                }
                return Ok(ResolvedHirExpression::MethodCall {
                    argument_labels: Vec::new(),
                    receiver: Box::new(receiver),
                    method: method.to_string(),
                    method_symbol_id: None,
                    arguments: resolved_arguments,
                    location: location.clone(),
                });
            }
        }
        // A name a plugin removed (frame.server's `httpError`), unless the
        // program declares a function by that name itself.
        if self
            .pending_language_fn_defs
            .get(function)
            .is_some_and(|def| def.removed.is_some())
            && self.symbol_table.lookup_symbol(function).is_none()
        {
            if let Some(err) = self.plugin_call_form_error(function, location) {
                return err;
            }
        }

        // Inside a screen, an unqualified call names the screen's own
        // function (`Screen.fn`) before any app-level function.
        let screen_function = self.screen_scoped_symbol(function);
        let function: &str = match screen_function {
            Some((ref qualified, _)) => qualified.as_str(),
            None => function,
        };

        // Lookup function in symbol table (includes builtin functions)
        let function_symbol_opt = self.symbol_table.lookup_symbol(function);

        // If we're inside a class, check whether the resolved symbol is a method of
        // the current class.  Methods need `this` as an implicit first argument, so
        // we emit MethodCall { receiver: This } rather than a bare Call.  This applies
        // whether the method was found through scope chain walking (two-pass registration)
        // or via the lookup_class_method fallback.
        if let Some(current_class_id) = self.current_class {
            let method_symbol_id_opt = function_symbol_opt
                .and_then(|sym_id| {
                    // Accept it only if it belongs to the current class.
                    if let Some(sym) = self.symbol_table.get_symbol(sym_id) {
                        if let crate::resolver::symbol_table::SymbolKind::Method {
                            class_id, ..
                        } = &sym.kind
                        {
                            if *class_id == current_class_id {
                                return Some(sym_id);
                            }
                        }
                    }
                    None
                })
                .or_else(|| {
                    // An inherited method, or one whose name a top-level
                    // function shares: the class's own method comes first.
                    self.symbol_table
                        .lookup_class_method(current_class_id, function)
                        .filter(|id| {
                            self.symbol_table
                                .get_symbol(*id)
                                .is_some_and(|s| matches!(s.kind, SymbolKind::Method { .. }))
                        })
                });

            if let Some(method_symbol_id) = method_symbol_id_opt {
                let mut resolved_arguments = Vec::new();
                for arg in arguments {
                    resolved_arguments.push(self.resolve_expression(arg)?);
                }
                return Ok(ResolvedHirExpression::MethodCall {
                    argument_labels: Vec::new(),
                    receiver: Box::new(ResolvedHirExpression::This {
                        class_symbol_id: current_class_id,
                        location: location.clone(),
                    }),
                    method: function.to_string(),
                    method_symbol_id: Some(method_symbol_id),
                    arguments: resolved_arguments,
                    location: location.clone(),
                });
            }
        }

        // If still not found, try response-helper rewrites before erroring.
        // html(content) is a frame.server response helper — rewrite to htmlResponse()
        // which is generated by the endpoints block expansion. This handles the case
        // where html is not yet registered as a namespace (frame.ui not loaded).
        let (function, function_symbol_opt) = if function_symbol_opt.is_none() && function == "html"
        {
            let resolved = self.symbol_table.lookup_symbol("htmlResponse");
            ("htmlResponse".to_string(), resolved)
        } else {
            (function.to_string(), function_symbol_opt)
        };

        // Last-resort registry consultation: some bridges (e.g. `_dev_snapshot`)
        // are declared only in `foundation/spec/platform/function-registry.toml`
        // and not in any plugin.toml `[bridge]` section — the framework fragment
        // calls them directly by their `_prefixed` name. Register the missing
        // bridge on demand from the embedded registry so the call resolves
        // cleanly and codegen emits the WASM import. Only widens resolution to
        // names actually present in the registry — unknown `_foo()` still fails
        // SEM007 below.
        let function_symbol_opt = if function_symbol_opt.is_none() {
            self.try_register_bridge_from_registry(&function)
        } else {
            function_symbol_opt
        };

        // If still not found, emit error with a did-you-mean hint when we can
        // suggest a canonical Clean name for a known misname (parseInt →
        // string.toInteger, etc.) or a Levenshtein-near existing symbol.
        // Mirrors the codegen-side hint in mir_codegen/instructions.rs so users
        // hitting the resolver-side SEM007 get the same actionable suggestion.
        let function_symbol_id = function_symbol_opt.ok_or_else(|| {
            // Private functions that several files declare get a
            // file-qualified internal name `<name>__<module>` before the
            // modules merge (hir::private_scope). A call to the bare name
            // from another file is then a private access (SEM005), not an
            // undeclared name.
            let renamed_prefix = format!("{}__", function);
            let mut private_owners: Vec<String> = self
                .symbol_table
                .all_symbols()
                .values()
                .filter(|s| s.is_private && matches!(s.kind, SymbolKind::Function { .. }))
                .filter_map(|s| s.name.strip_prefix(&renamed_prefix).map(str::to_string))
                .collect();
            if !private_owners.is_empty() {
                private_owners.sort();
                private_owners.dedup();
                let owners = private_owners
                    .iter()
                    .map(|m| format!("'{}'", m))
                    .collect::<Vec<_>>()
                    .join(" or ");
                self.error_with_help(
                    &format!(
                        "'{}' is private and cannot be accessed from outside {}",
                        function, owners
                    ),
                    Some(format!(
                        "Module functions are private to the file that declares them \
                         (semantic-rules.md §SEM005). To call `{}` from another file, move \
                         its declaration under the `public:` sub-section of the `functions:` \
                         block in the module that should provide it.",
                        function
                    )),
                    location.clone(),
                    "SEM005",
                );
                return;
            }
            let msg = format!("Function '{}' not found", function);
            let screen_owner = self
                .screen_names
                .iter()
                .find(|screen| {
                    self.symbol_table
                        .lookup_symbol(&format!("{}.{}", screen, function))
                        .is_some()
                })
                .cloned();
            let hint = match screen_owner {
                Some(screen) => Some(format!(
                    "'{}' is a function of screen '{}'; call it as {}.{}(...)",
                    function, screen, screen, function
                )),
                None => Some(
                    self.did_you_mean_function(&function)
                        .unwrap_or_else(|| Self::undeclared_function_hint(&function)),
                ),
            };
            // An undeclared class called like a constructor is SEM020, an
            // undeclared function FUNC001 (decision 1.10, gap ECR-06).
            if function
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_uppercase())
            {
                self.error_with_help(
                    &format!("Class '{}' is not declared", function),
                    Some(format!(
                        "Declare `class {}` in this file or import the file that declares it",
                        function
                    )),
                    location.clone(),
                    "SEM020",
                );
                return;
            }
            self.error_with_help(&msg, hint, location.clone(), "FUNC001");
        })?;

        let mut resolved_arguments = Vec::new();
        for arg in arguments {
            resolved_arguments.push(self.resolve_expression(arg)?);
        }

        self.inject_param_defaults(function.as_str(), &mut resolved_arguments, location);

        // Check if this is actually a namespace (cannot be called directly).
        //
        // Special case: `input(prompt)` is sugar for `input.string(prompt)` per
        // stdlib-reference.md §Console I/O.  The spec lists `input(prompt) → string`
        // as a valid call form even though `input` is registered as a namespace so
        // that `input.integer(...)` etc. also resolve.  Allow the direct call by
        // rewriting the function name to `input.string`.
        if let Some(symbol) = self.symbol_table.get_symbol(function_symbol_id) {
            if matches!(symbol.kind, SymbolKind::Namespace { .. }) {
                if function == "input" {
                    // `input(prompt)` was the text input; the one form is
                    // `input.text(prompt)` (decision 1.9, STM-11). Under
                    // `cln migrate` the site is recorded and the old
                    // meaning kept.
                    if crate::migrate::collector::active() {
                        crate::migrate::collector::record(
                            "input-text",
                            location.clone(),
                            crate::migrate::collector::SiteKind::Replace {
                                old: "input(".to_string(),
                                new: "input.text(".to_string(),
                            },
                        );
                    } else if crate::migrate::rules::enforced("input-text") {
                        self.error_with_help(
                            "`input(prompt)` was removed: read text with `input.text(prompt)`",
                            Some("string name = input.text(\"Name: \")".to_string()),
                            location.clone(),
                            "FUNC001",
                        );
                    }
                    // Keep the old meaning: the text input.
                    let input_string_id = self
                        .symbol_table
                        .lookup_symbol("input.string")
                        .or_else(|| self.symbol_table.lookup_symbol("input"));
                    let resolved_id = input_string_id.unwrap_or(function_symbol_id);
                    return Ok(ResolvedHirExpression::Call {
                        function: "input.string".to_string(),
                        function_symbol_id: resolved_id,
                        arguments: resolved_arguments,
                        location: location.clone(),
                    });
                }
                if (function == "json" || function == "html")
                    && self.symbol_table.lookup_symbol("server.json").is_some()
                {
                    // With the server library a response is written with
                    // the library name: `server.json(data, status)` and
                    // `server.html(text, status)` (decision 4.1).
                    self.error_with_help(
                        &format!(
                            "`{function}(...)` is not a response: answer with `server.{function}(...)`"
                        ),
                        Some(format!("return server.{function}(value)")),
                        location.clone(),
                        "FUNC001",
                    );
                    return Err(());
                }
                if function == "json" {
                    // Rewrite `json(value)` → `json.dataToText(value)`
                    // json is registered as a namespace (json.get, json.dataToText,
                    // etc.) but calling json(x) directly is valid shorthand for
                    // json.dataToText(x) — used by frame.server response helpers
                    // alongside frame.data/frame.ui.
                    let json_encode_id = self
                        .symbol_table
                        .lookup_symbol("json.dataToText")
                        .or_else(|| self.symbol_table.lookup_symbol("json"));
                    let resolved_id = json_encode_id.unwrap_or(function_symbol_id);
                    let encoded = ResolvedHirExpression::Call {
                        function: "json.dataToText".to_string(),
                        function_symbol_id: resolved_id,
                        arguments: resolved_arguments,
                        location: location.clone(),
                    };
                    // In a frame.server app `json(data)` is the response helper
                    // (frame-server-semantics.md SRV-R003, SRV-B…): encode the
                    // data and send it as application/json, the way `html(x)`
                    // becomes `htmlResponse(x)` below. Without frame.server it
                    // stays plain `json.encode`.
                    if let Some(json_response_id) = self.symbol_table.lookup_symbol("jsonResponse")
                    {
                        return Ok(ResolvedHirExpression::Call {
                            function: "jsonResponse".to_string(),
                            function_symbol_id: json_response_id,
                            arguments: vec![encoded],
                            location: location.clone(),
                        });
                    }
                    return Ok(encoded);
                }
                if function == "html" {
                    // Rewrite `html(content)` → `htmlResponse(content)`
                    // html is registered as a namespace (frame.ui html: blocks) but
                    // calling html(x) directly is valid shorthand for the htmlResponse()
                    // helper generated by frame.server's endpoints block expansion.
                    let html_response_id = self
                        .symbol_table
                        .lookup_symbol("htmlResponse")
                        .or_else(|| self.symbol_table.lookup_symbol("html"));
                    let resolved_id = html_response_id.unwrap_or(function_symbol_id);
                    return Ok(ResolvedHirExpression::Call {
                        function: "htmlResponse".to_string(),
                        function_symbol_id: resolved_id,
                        arguments: resolved_arguments,
                        location: location.clone(),
                    });
                }
                self.error_coded(
                    "FUNC003",
                    &format!(
                        "'{}' is a namespace, not a function — use '{}.function_name()' syntax",
                        function, function
                    ),
                    location.clone(),
                );
                return Err(());
            }
        }

        // Check if this is actually a constructor call (call to a class)
        if let Some(symbol) = self.symbol_table.get_symbol(function_symbol_id) {
            if matches!(symbol.kind, SymbolKind::Class { .. }) {
                // This is a constructor call, not a function call
                // Look up the constructor's SymbolId by name
                let constructor_name = format!("{}.constructor", function);
                let constructor_symbol_id = self
                    .symbol_table
                    .lookup_symbol(&constructor_name)
                    .ok_or_else(|| {
                        self.error_coded(
                            "SEM020",
                            &format!("Constructor for class '{}' not found", function),
                            location.clone(),
                        );
                    })?;

                return Ok(ResolvedHirExpression::Constructor {
                    class_name: function.clone(),
                    class_symbol_id: function_symbol_id,
                    constructor_symbol_id,
                    arguments: resolved_arguments,
                    location: location.clone(),
                });
            }
        }

        Ok(ResolvedHirExpression::Call {
            function: function.clone(),
            function_symbol_id,
            arguments: resolved_arguments,
            location: location.clone(),
        })
    }

    /// `base.method(args)` inside a class: the implementation of the nearest
    /// ancestor that defines `method`, run on the same object and never
    /// dispatched to an override. The receiver is `this` typed as the parent
    /// class; the MIR builder binds a call on such a receiver statically.
    fn resolve_base_method_call(
        &mut self,
        class_id: SymbolId,
        method: &str,
        arguments: &[HirExpression],
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        let class_symbol = self.symbol_table.get_symbol(class_id);
        let class_name = class_symbol.map(|s| s.name.clone()).unwrap_or_default();
        let parent_id = class_symbol.and_then(|s| match &s.kind {
            SymbolKind::Class { parent, .. } => *parent,
            _ => None,
        });
        let Some(parent_id) = parent_id else {
            self.error_with_help(
                &format!(
                    "'base.{}()' is used in class '{}', which has no parent class",
                    method, class_name
                ),
                Some("`base.method()` calls the parent class's method; declare the parent with `class Child is Parent`".to_string()),
                location.clone(),
                "SEM002",
            );
            return Err(());
        };
        let method_symbol = self
            .symbol_table
            .lookup_class_method(parent_id, method)
            .filter(|id| {
                self.symbol_table
                    .get_symbol(*id)
                    .is_some_and(|s| matches!(s.kind, SymbolKind::Method { .. }))
            });
        let Some(method_symbol) = method_symbol else {
            self.error_with_help(
                &format!(
                    "No parent class of '{}' defines a method '{}'",
                    class_name, method
                ),
                Some("`base.method()` runs the implementation a parent class defines".to_string()),
                location.clone(),
                "SEM002",
            );
            return Err(());
        };
        if self
            .symbol_table
            .get_symbol(method_symbol)
            .is_some_and(|s| s.is_private)
        {
            let owner = self
                .symbol_table
                .get_symbol(method_symbol)
                .and_then(|s| match &s.kind {
                    SymbolKind::Method { class_id, .. } => self.symbol_table.get_symbol(*class_id),
                    _ => None,
                })
                .map(|s| s.name.clone())
                .unwrap_or_default();
            self.error_with_help(
                &format!(
                    "'{}' is private and cannot be accessed from outside '{}'",
                    method, owner
                ),
                Some(format!(
                    "A subclass calls only public methods of its parents: move '{}' under `public:` in '{}'",
                    method, owner
                )),
                location.clone(),
                "SEM005",
            );
            return Err(());
        }
        let mut resolved_arguments = Vec::new();
        for arg in arguments {
            resolved_arguments.push(self.resolve_expression(arg)?);
        }
        Ok(ResolvedHirExpression::MethodCall {
            argument_labels: Vec::new(),
            receiver: Box::new(ResolvedHirExpression::This {
                class_symbol_id: parent_id,
                location: location.clone(),
            }),
            method: method.to_string(),
            method_symbol_id: Some(method_symbol),
            arguments: resolved_arguments,
            location: location.clone(),
        })
    }

    /// Resolve a `MethodCall` expression.
    ///
    /// Handles, in order:
    /// 1. Static method call when receiver is a class symbol.
    /// 2. Namespace function call when receiver is a namespace symbol.
    /// 3. Three-level call (namespace.class.method) via FieldAccess receiver.
    /// 4. FUNC012 guard — reject method-call syntax on user-defined functions.
    /// 5. Regular instance method call.
    ///
    /// A `base.method(args)` call is resolved first.
    /// `Entity.data.method(args)` when `Entity` names a class: the static
    /// call `EntityData.method(args)` on its data companion. `None` when
    /// `Entity` is not a class (a variable's `data` field is an ordinary
    /// field access).
    fn resolve_companion_call(
        &mut self,
        entity: &str,
        method: &str,
        arguments: &[HirExpression],
        location: &SourceLocation,
    ) -> Option<Result<ResolvedHirExpression, ()>> {
        let is_class = |this: &Self, name: &str| {
            this.symbol_table
                .lookup_symbol(name)
                .and_then(|id| this.symbol_table.get_symbol(id))
                .is_some_and(|s| matches!(s.kind, SymbolKind::Class { .. }))
        };
        if !is_class(self, entity) {
            return None;
        }
        let companion = format!("{entity}Data");
        if !is_class(self, &companion) {
            self.error_with_help(
                &format!(
                    "`{entity}.data.{method}(...)` calls a query of the data companion `{companion}`, which is not declared"
                ),
                Some(format!(
                    "Declare `data {companion}:` with a `queries:` block holding `{method}` (in a project: app/data/{companion}.cln)"
                )),
                location.clone(),
                "SEM001",
            );
            return Some(Err(()));
        }
        Some(self.resolve_namespace_call_expression(&companion, method, arguments, location))
    }

    fn resolve_method_call_expression(
        &mut self,
        receiver: &HirExpression,
        method: &str,
        arguments: &[HirExpression],
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        // `User.data.findByEmail(e)`: a query of the data companion
        // `UserData`, reached through the entity's name (decision CLS-09
        // keeps this one companion form, gap CLS-18; data.md §3.5).
        if let HirExpression::FieldAccess { object, field, .. } = receiver {
            if field == "data" {
                if let HirExpression::Variable { name, .. } = object.as_ref() {
                    if let Some(result) =
                        self.resolve_companion_call(name, method, arguments, location)
                    {
                        return result;
                    }
                }
            }
        }
        // A method on a plugin field (`"{req.method}"` lowers to
        // `req.method.toString()`): the field's value is the receiver.
        if let Some(dotted) = Self::field_chain_text(receiver) {
            if let Some(value) = self.plugin_field_receiver(&dotted, location) {
                let mut resolved_arguments = Vec::new();
                for arg in arguments {
                    resolved_arguments.push(self.resolve_expression(arg)?);
                }
                return Ok(ResolvedHirExpression::MethodCall {
                    argument_labels: Vec::new(),
                    receiver: Box::new(value),
                    method: method.to_string(),
                    method_symbol_id: None,
                    arguments: resolved_arguments,
                    location: location.clone(),
                });
            }
        }
        // A plugin name removed with its whole namespace (frame.jobs'
        // `schedule.cron`, decision JOB-13): no `schedule` is declared, so
        // name the form to write instead of an undefined variable.
        if let HirExpression::Variable { name, .. } = receiver {
            if self.symbol_table.lookup_symbol(name).is_none() {
                let qualified = format!("{name}.{method}");
                if let Some(err) = self.plugin_call_form_error(&qualified, location) {
                    return err;
                }
            }
        }
        if let (HirExpression::Variable { name, .. }, Some(class_id)) =
            (receiver, self.current_class)
        {
            if name == "base" && self.symbol_table.lookup_symbol("base").is_none() {
                return self.resolve_base_method_call(class_id, method, arguments, location);
            }
        }

        // Check if the receiver is a class name (for static method calls)
        if let HirExpression::Variable {
            name: class_name, ..
        } = receiver
        {
            // Check if this variable name is actually a class symbol
            if let Some(class_symbol_id) = self.symbol_table.lookup_symbol(class_name) {
                if let Some(class_symbol) = self.symbol_table.get_symbol(class_symbol_id) {
                    if let SymbolKind::Class { .. } = &class_symbol.kind {
                        // This is a static method call on a class
                        let mut resolved_arguments = Vec::new();
                        for arg in arguments {
                            resolved_arguments.push(self.resolve_expression(arg)?);
                        }

                        // Look up the static method in the class. The method may
                        // resolve to `SymbolId(0)` when called from inside another
                        // class whose body is resolved BEFORE the callee class's
                        // methods are registered (resolve_class processes classes
                        // sequentially: Class A's bodies run while Class B's
                        // methods list is still empty). The codegen-side fix
                        // — populating `function_return_types` by name upfront
                        // in mir_codegen — backstops void detection regardless
                        // of whether the method symbol resolved here.
                        let method_symbol_id = self
                            .symbol_table
                            .lookup_class_method(class_symbol_id, method)
                            .unwrap_or({
                                // Create a placeholder symbol for built-in static methods if not found
                                // This allows built-in static methods to work even if not explicitly defined
                                SymbolId(0)
                            });

                        return Ok(ResolvedHirExpression::StaticMethodCall {
                            namespace: vec![], // Two-level call
                            class_name: class_name.clone(),
                            class_symbol_id,
                            method: method.to_string(),
                            method_symbol_id,
                            arguments: resolved_arguments,
                            location: location.clone(),
                        });
                    } else if let SymbolKind::Namespace { .. } = &class_symbol.kind {
                        if let Some(result) = self
                            .resolve_module_function_call(class_name, method, arguments, location)
                        {
                            return result;
                        }
                        // This is a namespace function call (e.g., logical.and, conditional.integer, string.length)
                        // NOTE: Use dot notation to match stdlib function registration
                        let qualified_name = format!("{}.{}", class_name, method);
                        if let Some(err) = self.plugin_call_form_error(&qualified_name, location) {
                            return err;
                        }

                        // Try to look up the qualified function name in the symbol table
                        // CRITICAL: Stdlib functions (string.length, math.max, etc.) are NOT in the symbol table
                        // They're registered directly in MirCodeGenerator, so we use a placeholder SymbolId
                        let function_symbol_id =
                            self.symbol_table.lookup_symbol(&qualified_name).unwrap_or({
                                // Use SymbolId(0) as placeholder for stdlib namespace functions
                                // The actual function lookup will happen during code generation
                                SymbolId(0)
                            });

                        // Resolve all arguments
                        let mut resolved_arguments = Vec::new();
                        for arg in arguments {
                            resolved_arguments.push(self.resolve_expression(arg)?);
                        }
                        self.inject_param_defaults(
                            &qualified_name,
                            &mut resolved_arguments,
                            location,
                        );
                        self.encode_json_arguments(&qualified_name, &mut resolved_arguments);

                        // Return as a regular function call (namespace functions are just functions)
                        return Ok(ResolvedHirExpression::Call {
                            function: qualified_name,
                            function_symbol_id,
                            arguments: resolved_arguments,
                            location: location.clone(),
                        });
                    }
                }
            }

            // Registry-alias fallback: the receiver Variable name isn't yet a
            // symbol, but the canonical function-registry.toml declares
            // `<class_name>.<method>` as an alias for some `_bridge_name`
            // (e.g. `dev.snapshot` → `_dev_snapshot`). Route the call through
            // the on-demand bridge registration so codegen sees the canonical
            // import name. Mirrors the direct-call fallback in
            // resolve_call_expression.
            if self.symbol_table.lookup_symbol(class_name).is_none() {
                let alias = format!("{}.{}", class_name, method);
                if let Ok(idx) = crate::plugins::registry_loader::RegistryIndex::load() {
                    if let Some(reg_fn) = idx.lookup(&alias) {
                        let bridge_name = reg_fn.name.clone();
                        if let Some(fn_sym_id) =
                            self.try_register_bridge_from_registry(&bridge_name)
                        {
                            let mut resolved_arguments = Vec::new();
                            for arg in arguments {
                                resolved_arguments.push(self.resolve_expression(arg)?);
                            }
                            return Ok(ResolvedHirExpression::Call {
                                function: bridge_name,
                                function_symbol_id: fn_sym_id,
                                arguments: resolved_arguments,
                                location: location.clone(),
                            });
                        }
                    }
                }
            }
        }

        // NOTE: Check if receiver is a FieldAccess that represents a namespace path
        // This handles three-level calls like compare.integer.greaterThan()
        if let HirExpression::FieldAccess {
            object,
            field: class_part,
            ..
        } = receiver
        {
            if let HirExpression::Variable {
                name: namespace_part,
                ..
            } = object.as_ref()
            {
                // Check if namespace_part is a namespace
                if let Some(ns_symbol_id) = self.symbol_table.lookup_symbol(namespace_part) {
                    if let Some(ns_symbol) = self.symbol_table.get_symbol(ns_symbol_id) {
                        if matches!(ns_symbol.kind, SymbolKind::Namespace { .. }) {
                            // This is a three-level call: namespace.class.method()
                            // Resolve arguments
                            let mut resolved_arguments = Vec::new();
                            for arg in arguments {
                                resolved_arguments.push(self.resolve_expression(arg)?);
                            }

                            // A plugin language name backed by an emitted
                            // helper (`auth.jwt.issue`) is a call of that
                            // name, typed and checked like `auth.login`.
                            let full_name = format!("{}.{}.{}", namespace_part, class_part, method);
                            // A three-level name the plugin removed
                            // (`auth.jwt.signRefresh`) names its new form.
                            if let Some(err) = self.plugin_call_form_error(&full_name, location) {
                                return err;
                            }
                            if let Some(alias_id) = self.symbol_table.lookup_symbol(&full_name) {
                                let is_helper_alias =
                                    self.symbol_table.get_symbol(alias_id).is_some_and(|sym| {
                                        sym.location.file == "<plugin-language-helper>"
                                            && matches!(sym.kind, SymbolKind::Function { .. })
                                    });
                                if is_helper_alias {
                                    return Ok(ResolvedHirExpression::Call {
                                        function: full_name,
                                        function_symbol_id: alias_id,
                                        arguments: resolved_arguments,
                                        location: location.clone(),
                                    });
                                }
                            }

                            // Look up the full class name
                            let full_class_name = format!("{}.{}", namespace_part, class_part);
                            let class_symbol_id = self
                                .symbol_table
                                .lookup_symbol(&full_class_name)
                                .unwrap_or(SymbolId(0)); // Placeholder for built-in classes

                            let method_symbol_id = SymbolId(0); // Placeholder for built-in methods

                            return Ok(ResolvedHirExpression::StaticMethodCall {
                                namespace: vec![namespace_part.clone()],
                                class_name: class_part.clone(),
                                class_symbol_id,
                                method: method.to_string(),
                                method_symbol_id,
                                arguments: resolved_arguments,
                                location: location.clone(),
                            });
                        }
                    }
                }
            }
        }

        // FUNC012 — Reject method-style calls on user-defined standalone functions.
        //
        // At this point we have already ruled out class static calls and namespace
        // calls above. If `method` resolves to a SymbolKind::Function in the
        // symbol table AND the symbol is not a builtin, it is a user-defined
        // standalone function and the caller must use regular call syntax:
        // `functionName(value, args)`.
        //
        // Builtin functions like `toString` and `toInteger` are registered as
        // SymbolKind::Function but are valid as method-style calls (e.g.
        // `value.toString()`), so they are excluded from this check.
        //
        // Receiver-type-first lookup: when the receiver is a variable or
        // parameter whose declared type is a class, and that class declares a
        // method with the same name, that method wins over the top-level
        // function. Without this lookup, a top-level `functions: render(name)`
        // shadows every `Foo.render()` instance method in scope (the bug
        // frame.ui v2.12.3's `client_init` splice surfaced — the `__preamble`
        // SSR helper `render(string name)` was shadowing the component class's
        // `render()` method emitted by `expand_component`). Spec rule:
        // `instance.method()` binds to the method on the instance's class
        // before falling back to top-level symbols.
        //
        // The check only fires when the receiver's class is known statically
        // and declares no such method. A receiver of a built-in type (`list`,
        // `string`, ...) or of a type not known here has methods of its own
        // (`xs.length()` with a user `length(integer)` in scope); the type
        // checker decides those.
        if let Some(symbol_id) = self.symbol_table.lookup_symbol(method) {
            if let Some(symbol) = self.symbol_table.get_symbol(symbol_id) {
                if matches!(symbol.kind, SymbolKind::Function { .. })
                    && !self.symbol_table.is_builtin(symbol_id)
                    && self
                        .receiver_class_name(receiver)
                        .is_some_and(|class| !self.class_has_method(&class, method))
                {
                    self.errors
                        .push(CompilerError::method_call_on_standalone_function(
                            method,
                            location.clone(),
                        ));
                    return Err(());
                }
            }
        }

        // Regular instance method call
        let resolved_receiver = self.resolve_expression(receiver)?;

        let mut resolved_arguments = Vec::new();
        for arg in arguments {
            resolved_arguments.push(self.resolve_expression(arg)?);
        }

        // The method depends on the receiver's type: the type checker binds
        // it (class methods by name, built-in methods by receiver type).
        let method_symbol_id = None;

        Ok(ResolvedHirExpression::MethodCall {
            argument_labels: Vec::new(),
            receiver: Box::new(resolved_receiver),
            method: method.to_string(),
            method_symbol_id,
            arguments: resolved_arguments,
            location: location.clone(),
        })
    }

    /// The user class `receiver` is statically known to be an instance of:
    /// a variable, parameter or state variable declared with a class type,
    /// or a constructor call (`Page()`, `Page().render()`). `None` when the
    /// receiver's type is a built-in type or not known before type checking.
    fn receiver_class_name(&self, receiver: &HirExpression) -> Option<String> {
        let class_name = match receiver {
            HirExpression::Variable { name, .. } => {
                let var_symbol_id = self.symbol_table.lookup_symbol(name)?;
                match &self.symbol_table.get_symbol(var_symbol_id)?.kind {
                    SymbolKind::Variable {
                        var_type: HirType::Named { name, .. },
                        ..
                    }
                    | SymbolKind::Parameter {
                        param_type: HirType::Named { name, .. },
                    }
                    | SymbolKind::StateVariable {
                        var_type: HirType::Named { name, .. },
                        ..
                    } => name.clone(),
                    _ => return None,
                }
            }
            HirExpression::Constructor { class_name, .. } => class_name.clone(),
            // `Page()` before constructor resolution is a call named after
            // the class.
            HirExpression::Call { function, .. } => function.clone(),
            _ => return None,
        };
        let is_class = self.class_method_names.contains_key(class_name.as_str())
            || self
                .symbol_table
                .lookup_symbol(&class_name)
                .and_then(|id| self.symbol_table.get_symbol(id))
                .is_some_and(|sym| matches!(sym.kind, SymbolKind::Class { .. }));
        is_class.then_some(class_name)
    }

    /// Whether class `class_name` declares (or inherits) a method
    /// `method_name`. Prefers the map built in `register_top_level_symbols`,
    /// which is complete before any body is resolved (the HYDRATE_AUTO Gap 2
    /// shims call class methods from top-level functions resolved before
    /// the classes); the symbol table covers classes added after that pass
    /// (plugin module_helpers expansion) and inherited methods.
    fn class_has_method(&self, class_name: &str, method_name: &str) -> bool {
        if self
            .class_method_names
            .get(class_name)
            .is_some_and(|methods| methods.contains(method_name))
        {
            return true;
        }
        self.symbol_table
            .lookup_symbol(class_name)
            .filter(|&id| {
                self.symbol_table
                    .get_symbol(id)
                    .is_some_and(|sym| matches!(sym.kind, SymbolKind::Class { .. }))
            })
            .and_then(|id| self.symbol_table.lookup_class_method(id, method_name))
            .is_some()
    }

    /// Resolve a `FieldAccess` expression.
    ///
    /// When the object is a namespace variable the access is collapsed into a
    /// dotted `Variable` node so downstream can detect three-level calls.
    fn resolve_field_access_expression(
        &mut self,
        object: &HirExpression,
        field: &str,
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        if let Some(call) = self.plugin_field_call(object, field, location) {
            return call;
        }
        // NOTE: Check if object is a Variable that refers to a namespace
        // This handles cases like compare.integer where "compare" is a namespace, not a variable
        if let HirExpression::Variable { name: obj_name, .. } = object {
            if let Some(obj_symbol_id) = self.symbol_table.lookup_symbol(obj_name) {
                if let Some(obj_symbol) = self.symbol_table.get_symbol(obj_symbol_id) {
                    if matches!(obj_symbol.kind, SymbolKind::Namespace { .. }) {
                        // This is a namespace access (e.g., compare.integer)
                        // The field is either another namespace or a class within the namespace
                        // Don't resolve as a regular field access - return as a variable with dotted name
                        // This will be handled later when we encounter the method call

                        // For now, create a placeholder Variable with the full dotted path
                        // This is not ideal but allows the rest of the pipeline to work
                        let full_name = format!("{}.{}", obj_name, field);

                        // Check if this full name is a known symbol (namespace or class)
                        if let Some(full_symbol_id) = self.symbol_table.lookup_symbol(&full_name) {
                            return Ok(ResolvedHirExpression::Variable {
                                name: full_name,
                                symbol_id: full_symbol_id,
                                location: location.clone(),
                            });
                        }

                        // If not found as a single symbol, this might be part of a three-level call
                        // Create a placeholder symbol for namespace path
                        return Ok(ResolvedHirExpression::Variable {
                            name: full_name,
                            symbol_id: SymbolId(0), // Placeholder
                            location: location.clone(),
                        });
                    }
                }
            }
        }

        // Normal field access - resolve object first
        let resolved_object = self.resolve_expression(object)?;

        // Field resolution depends on object type - for now use placeholder
        let field_symbol_id = SymbolId(0);

        Ok(ResolvedHirExpression::FieldAccess {
            object: Box::new(resolved_object),
            field: field.to_string(),
            field_symbol_id,
            location: location.clone(),
        })
    }

    /// Encode the arguments a plugin language function declares in
    /// `json_args` as JSON text (`json.dataToText(value)`), so the helper
    /// behind it takes text while the caller passes any value.
    fn encode_json_arguments(&mut self, name: &str, arguments: &mut [ResolvedHirExpression]) {
        let Some(indices) = self
            .pending_language_fn_defs
            .get(name)
            .map(|def| def.json_args.clone())
        else {
            return;
        };
        if indices.is_empty() {
            return;
        }
        let encode_id = self
            .symbol_table
            .lookup_symbol("json.dataToText")
            .unwrap_or(SymbolId(0));
        for index in indices {
            if let Some(argument) = arguments.get_mut(index) {
                let location = argument.location().clone();
                let value = std::mem::replace(
                    argument,
                    ResolvedHirExpression::Literal {
                        value: crate::ast::Value::String(String::new()),
                        location: location.clone(),
                    },
                );
                *argument = ResolvedHirExpression::Call {
                    function: "json.dataToText".to_string(),
                    function_symbol_id: encode_id,
                    arguments: vec![value],
                    location,
                };
            }
        }
    }

    /// A call to a plugin language name the plugin removed, or to one read
    /// like a field (`req.body()` for `req.body`, `req.query("q")` for
    /// `req.query.q`): an error naming the form to write.
    fn plugin_call_form_error(
        &mut self,
        name: &str,
        location: &SourceLocation,
    ) -> Option<Result<ResolvedHirExpression, ()>> {
        let def = self.pending_language_fn_defs.get(name)?;
        let (message, help) = if let Some(instead) = def.removed.clone() {
            (
                format!("`{name}` was removed: write {instead} (cln migrate)"),
                instead,
            )
        } else {
            match def.field.as_deref() {
                Some("value") => (
                    format!("`{name}` is read like a field: write `{name}` without brackets"),
                    name.to_string(),
                ),
                Some("keyed") => (
                    format!(
                        "`{name}` is read like a field: write `{name}.<name>`, e.g. `{name}.id`"
                    ),
                    format!("{name}.id"),
                ),
                _ => return None,
            }
        };
        self.error_with_help(&message, Some(help), location.clone(), "FUNC001");
        Some(Err(()))
    }

    /// `a.b.c` for a chain of field reads on a name, `None` otherwise.
    fn field_chain_text(expr: &HirExpression) -> Option<String> {
        match expr {
            HirExpression::FieldAccess { object, field, .. } => {
                Some(format!("{}.{}", Self::field_chain_text(object)?, field))
            }
            HirExpression::Variable { name, .. } => Some(name.clone()),
            _ => None,
        }
    }

    /// `ns.field` or `ns.field.key` naming a plugin field (with `ns` a
    /// namespace, not a local name): the value it reads.
    fn plugin_field_receiver(
        &mut self,
        dotted: &str,
        location: &SourceLocation,
    ) -> Option<ResolvedHirExpression> {
        let parts: Vec<&str> = dotted.split('.').collect();
        if parts.len() < 2 || parts.len() > 3 {
            return None;
        }
        let id = self.symbol_table.lookup_symbol(parts[0])?;
        if !matches!(
            self.symbol_table.get_symbol(id)?.kind,
            SymbolKind::Namespace { .. }
        ) {
            return None;
        }
        let name = format!("{}.{}", parts[0], parts[1]);
        let kind = self.pending_language_fn_defs.get(&name)?.field.clone()?;
        match (kind.as_str(), parts.len()) {
            ("value", 2) => Some(self.plugin_field_value(&name, None, location)),
            ("keyed", 3) => Some(self.plugin_field_value(&name, Some(parts[2]), location)),
            _ => None,
        }
    }

    /// The call a plugin field reads: `name()`, or `name("key")` for a
    /// keyed field.
    fn plugin_field_value(
        &mut self,
        name: &str,
        key: Option<&str>,
        location: &SourceLocation,
    ) -> ResolvedHirExpression {
        let function_symbol_id = self.symbol_table.lookup_symbol(name).unwrap_or(SymbolId(0));
        let mut arguments: Vec<ResolvedHirExpression> = key
            .map(|k| ResolvedHirExpression::Literal {
                value: crate::ast::Value::String(k.to_string()),
                location: location.clone(),
            })
            .into_iter()
            .collect();
        self.inject_param_defaults(name, &mut arguments, location);
        ResolvedHirExpression::Call {
            function: name.to_string(),
            function_symbol_id,
            arguments,
            location: location.clone(),
        }
    }

    /// A plugin language name read like a field (`PluginFunctionDef::field`,
    /// decision SRV-06): `req.method` is the call `req.method()` and
    /// `req.query.q` the call `req.query("q")`. `None` when the access is
    /// not one (the namespace is shadowed by a local name, or the name is
    /// an ordinary function).
    fn plugin_field_call(
        &mut self,
        object: &HirExpression,
        field: &str,
        location: &SourceLocation,
    ) -> Option<Result<ResolvedHirExpression, ()>> {
        let namespace_name = |resolver: &Self, expr: &HirExpression| -> Option<String> {
            let HirExpression::Variable { name, .. } = expr else {
                return None;
            };
            let id = resolver.symbol_table.lookup_symbol(name)?;
            let symbol = resolver.symbol_table.get_symbol(id)?;
            matches!(symbol.kind, SymbolKind::Namespace { .. }).then(|| name.clone())
        };
        let kind_of = |resolver: &Self, name: &str| -> Option<String> {
            resolver
                .pending_language_fn_defs
                .get(name)
                .and_then(|def| def.field.clone())
        };
        // `ns.name`
        if let Some(ns) = namespace_name(self, object) {
            let full = format!("{}.{}", ns, field);
            match kind_of(self, &full).as_deref() {
                Some("value") => return Some(Ok(self.plugin_field_value(&full, None, location))),
                Some("keyed") => {
                    self.error_with_help(
                        &format!("`{full}` holds named values: read one with `{full}.<name>`"),
                        Some(format!("{full}.id")),
                        location.clone(),
                        "SEM004",
                    );
                    return Some(Err(()));
                }
                _ => return None,
            }
        }
        // `ns.name.key`
        if let HirExpression::FieldAccess {
            object: inner,
            field: keyed,
            ..
        } = object
        {
            if let Some(ns) = namespace_name(self, inner) {
                let full = format!("{}.{}", ns, keyed);
                if kind_of(self, &full).as_deref() == Some("keyed") {
                    return Some(Ok(self.plugin_field_value(&full, Some(field), location)));
                }
            }
        }
        None
    }

    /// Resolve an `Index` (array subscript) expression.
    fn resolve_index_expression(
        &mut self,
        array: &HirExpression,
        index: &HirExpression,
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        let resolved_array = self.resolve_expression(array)?;
        let resolved_index = self.resolve_expression(index)?;

        Ok(ResolvedHirExpression::Index {
            array: Box::new(resolved_array),
            index: Box::new(resolved_index),
            location: location.clone(),
        })
    }

    /// Resolve an `Array` literal expression.
    fn resolve_array_expression(
        &mut self,
        elements: &[HirExpression],
        element_type: &HirType,
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        let mut resolved_elements = Vec::new();
        for element in elements {
            resolved_elements.push(self.resolve_expression(element)?);
        }

        Ok(ResolvedHirExpression::Array {
            elements: resolved_elements,
            element_type: element_type.clone(),
            location: location.clone(),
        })
    }

    /// Resolve an explicit `Constructor` expression (e.g., `new Foo(…)`).
    fn resolve_constructor_expression(
        &mut self,
        class_name: &str,
        arguments: &[HirExpression],
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        let class_symbol_id = self.symbol_table.lookup_symbol(class_name).ok_or_else(|| {
            self.error_coded(
                "SEM020",
                &format!("Class '{}' not found", class_name),
                location.clone(),
            );
        })?;

        // Look up the constructor's SymbolId by name
        let constructor_name = format!("{}.constructor", class_name);
        let constructor_symbol_id = self
            .symbol_table
            .lookup_symbol(&constructor_name)
            .ok_or_else(|| {
                self.error_coded(
                    "SEM020",
                    &format!("Constructor for class '{}' not found", class_name),
                    location.clone(),
                );
            })?;

        let mut resolved_arguments = Vec::new();
        for arg in arguments {
            resolved_arguments.push(self.resolve_expression(arg)?);
        }

        Ok(ResolvedHirExpression::Constructor {
            class_name: class_name.to_string(),
            class_symbol_id,
            constructor_symbol_id,
            arguments: resolved_arguments,
            location: location.clone(),
        })
    }

    /// Resolve a `Cast` expression.
    fn resolve_cast_expression(
        &mut self,
        expression: &HirExpression,
        target_type: &HirType,
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        let resolved_expression = self.resolve_expression(expression)?;

        Ok(ResolvedHirExpression::Cast {
            expression: Box::new(resolved_expression),
            target_type: target_type.clone(),
            location: location.clone(),
        })
    }

    /// Fill trailing arguments a caller omitted with the `param_defaults`
    /// declared for a plugin language function (`[language].functions`).
    /// Integer defaults become integer literals, quoted defaults string
    /// literals of their content, anything else a string literal as written.
    /// An empty default marks a required parameter, so injection stops there
    /// and the type checker reports the missing argument.
    fn inject_param_defaults(
        &self,
        function: &str,
        resolved_arguments: &mut Vec<ResolvedHirExpression>,
        location: &SourceLocation,
    ) {
        let Some(defaults) = self.language_fn_defaults.get(function) else {
            return;
        };
        for default_str in defaults.iter().skip(resolved_arguments.len()) {
            if default_str.is_empty() {
                break;
            }
            // `{}`: an empty pairs (frame.locale's `t(key)`, frame.client's
            // headers).
            if default_str.trim() == "{}" {
                resolved_arguments.push(ResolvedHirExpression::ObjectLiteral {
                    fields: Vec::new(),
                    location: location.clone(),
                });
                continue;
            }
            let value = if let Ok(n) = default_str.parse::<i64>() {
                crate::ast::Value::Integer(n)
            } else if default_str.len() >= 2
                && default_str.starts_with('"')
                && default_str.ends_with('"')
            {
                // A quoted default is a string literal; this is how an
                // empty-string default is written, since a bare empty entry
                // marks the parameter as required.
                crate::ast::Value::String(default_str[1..default_str.len() - 1].to_string())
            } else {
                crate::ast::Value::String(default_str.clone())
            };
            resolved_arguments.push(ResolvedHirExpression::Literal {
                value,
                location: location.clone(),
            });
        }
    }

    /// Resolve a `NamespaceCall` expression (e.g., `math.sin(x)`).
    ///
    /// Handles, in order:
    /// 1. Dotted namespace that is actually a variable field-chain (e.g., `obj.field.method()`).
    /// 2. Class field method call (implicit `this.field.method()`).
    /// 3. Inherited-field method call.
    /// 4. Symbol-kind dispatch: namespace (fall-through), class (static call), variable (instance call).
    /// 5. True namespace call — qualified name lookup.
    fn resolve_namespace_call_expression(
        &mut self,
        namespace: &str,
        function: &str,
        arguments: &[HirExpression],
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        // `this.<method>()` inside a class method is a sibling-method call.
        // The Pest grammar's `namespace_function_call` rule matches
        // `identifier "." identifier "(" ... ")"` and wins over `method_call`
        // in the ordered choice at grammar.pest, so `this.foo()` arrives here
        // as NamespaceCall { namespace: "this", function: "foo" }. Rewrite it
        // to a proper MethodCall with `this` as the receiver so the MIR builder
        // pushes the receiver arg. Without this, the call is lowered as a plain
        // Call to a non-existent function named "this.foo" and the receiver is
        // dropped — producing WASM that calls the method with an empty stack.
        if namespace == "this" {
            if let Some(current_class_id) = self.current_class {
                let mut resolved_arguments = Vec::new();
                for arg in arguments {
                    resolved_arguments.push(self.resolve_expression(arg)?);
                }
                let method_symbol_id = self
                    .symbol_table
                    .lookup_class_method(current_class_id, function);
                return Ok(ResolvedHirExpression::MethodCall {
                    argument_labels: Vec::new(),
                    receiver: Box::new(ResolvedHirExpression::This {
                        class_symbol_id: current_class_id,
                        location: location.clone(),
                    }),
                    method: function.to_string(),
                    method_symbol_id,
                    arguments: resolved_arguments,
                    location: location.clone(),
                });
            }
            // `this.foo()` outside a class is a semantic error; fall through
            // and let downstream reporting flag it.
        }

        // A method on a plugin field (`req.method.toString()`,
        // `req.params.id.toInteger()`): the field's value is the receiver.
        if let Some(receiver) = self.plugin_field_receiver(namespace, location) {
            let mut resolved_arguments = Vec::new();
            for arg in arguments {
                resolved_arguments.push(self.resolve_expression(arg)?);
            }
            return Ok(ResolvedHirExpression::MethodCall {
                argument_labels: Vec::new(),
                receiver: Box::new(receiver),
                method: function.to_string(),
                method_symbol_id: None,
                arguments: resolved_arguments,
                location: location.clone(),
            });
        }

        // NOTE: Handle field access chains like test.flag.toString()
        // The namespace "test.flag" needs to be converted to a field access expression
        // BUT only if the first part is a variable, not a namespace
        if namespace.contains('.') {
            // Split the namespace into parts (e.g., "test.flag" -> ["test", "flag"])
            let parts: Vec<&str> = namespace.split('.').collect();
            let base_name = parts[0];

            // Check if the first part is a variable (not a namespace)
            if let Some(base_symbol_id) = self.symbol_table.lookup_symbol(base_name) {
                // Check if it's a namespace - if so, don't convert
                let is_namespace =
                    if let Some(symbol) = self.symbol_table.get_symbol(base_symbol_id) {
                        matches!(symbol.kind, SymbolKind::Namespace { .. })
                    } else {
                        false
                    };

                if !is_namespace {
                    // This is a variable with field accesses - convert to field access chain
                    let mut receiver = ResolvedHirExpression::Variable {
                        name: base_name.to_string(),
                        symbol_id: base_symbol_id,
                        location: location.clone(),
                    };

                    // Chain field accesses for remaining parts
                    for field_name in &parts[1..] {
                        receiver = ResolvedHirExpression::FieldAccess {
                            object: Box::new(receiver),
                            field: field_name.to_string(),
                            field_symbol_id: SymbolId(0), // Placeholder, will be resolved by type checker
                            location: location.clone(),
                        };
                    }

                    // Resolve arguments
                    let mut resolved_arguments = Vec::new();
                    for arg in arguments {
                        resolved_arguments.push(self.resolve_expression(arg)?);
                    }

                    // Return as a method call on the field access chain
                    return Ok(ResolvedHirExpression::MethodCall {
                        argument_labels: Vec::new(),
                        receiver: Box::new(receiver),
                        method: function.to_string(),
                        method_symbol_id: None, // Will be resolved based on receiver type
                        arguments: resolved_arguments,
                        location: location.clone(),
                    });
                }
            }
            // If base_name not found, continue with normal namespace processing below
        }

        // NOTE: Check if the "namespace" is actually a field (method call on field)
        // This handles cases like x.toString() where 'x' is a field, not a namespace
        if let Some(current_class_id) = self.current_class {
            if let Some((field_id, _)) = self
                .symbol_table
                .lookup_class_field(current_class_id, namespace)
            {
                let receiver = ResolvedHirExpression::FieldAccess {
                    object: Box::new(ResolvedHirExpression::This {
                        class_symbol_id: current_class_id,
                        location: location.clone(),
                    }),
                    field: namespace.to_string(),
                    field_symbol_id: field_id,
                    location: location.clone(),
                };
                let mut resolved_arguments = Vec::new();
                for arg in arguments {
                    resolved_arguments.push(self.resolve_expression(arg)?);
                }
                return Ok(ResolvedHirExpression::MethodCall {
                    argument_labels: Vec::new(),
                    receiver: Box::new(receiver),
                    method: function.to_string(),
                    method_symbol_id: None,
                    arguments: resolved_arguments,
                    location: location.clone(),
                });
            }
        }

        // NOTE: Check if the "namespace" is actually a variable (method call) or a static class method
        // This handles cases like value.toString() where 'value' is a variable, not a namespace
        // However, do NOT convert if it's a known namespace or a class (static method call)
        if let Some(symbol_id) = self.symbol_table.lookup_symbol(namespace) {
            // Check the symbol kind to determine if it's a true namespace or class
            let symbol_kind = self
                .symbol_table
                .get_symbol(symbol_id)
                .map(|symbol| symbol.kind.clone());

            match symbol_kind {
                Some(SymbolKind::Namespace { .. }) => {
                    if let Some(result) =
                        self.resolve_module_function_call(namespace, function, arguments, location)
                    {
                        return result;
                    }
                    // A built-in namespace: normal namespace processing below.
                }
                Some(SymbolKind::Class { methods, .. }) => {
                    // This is a static method call on a class (e.g., MathUtils.add(5, 3))
                    // Look for the method in the class
                    let method_symbol_id = methods
                        .iter()
                        .find_map(|&method_id| {
                            self.symbol_table
                                .get_symbol(method_id)
                                .filter(|s| s.name == function)
                                .map(|_| method_id)
                        })
                        // Top-level functions are resolved before classes, so a
                        // function calling `Database.save(x)` can run before the
                        // class's methods are registered (empty list). Use the
                        // same placeholder as resolve_method_call_expression;
                        // codegen binds the method by name.
                        .or_else(|| methods.is_empty().then_some(SymbolId(0)));

                    if let Some(method_id) = method_symbol_id {
                        // Resolve arguments
                        let mut resolved_arguments = Vec::new();
                        for arg in arguments {
                            resolved_arguments.push(self.resolve_expression(arg)?);
                        }

                        // Return as a static method call
                        return Ok(ResolvedHirExpression::StaticMethodCall {
                            namespace: vec![], // Two-level call
                            class_name: namespace.to_string(),
                            class_symbol_id: symbol_id,
                            method: function.to_string(),
                            method_symbol_id: method_id,
                            arguments: resolved_arguments,
                            location: location.clone(),
                        });
                    } else {
                        self.error_coded(
                            "SEM022",
                            &format!(
                                "Static method '{}' not found in class '{}'",
                                function, namespace
                            ),
                            location.clone(),
                        );
                        return Err(());
                    }
                }
                Some(_) => {
                    // This is actually a method call on a variable, not a namespace call
                    // Create a variable expression for the receiver
                    let receiver = ResolvedHirExpression::Variable {
                        name: namespace.to_string(),
                        symbol_id,
                        location: location.clone(),
                    };

                    // Resolve arguments
                    let mut resolved_arguments = Vec::new();
                    for arg in arguments {
                        resolved_arguments.push(self.resolve_expression(arg)?);
                    }

                    // Return as a method call
                    return Ok(ResolvedHirExpression::MethodCall {
                        argument_labels: Vec::new(),
                        receiver: Box::new(receiver),
                        method: function.to_string(),
                        method_symbol_id: None, // Will be resolved based on receiver type
                        arguments: resolved_arguments,
                        location: location.clone(),
                    });
                }
                None => {
                    // Symbol not found, continue to error handling below
                }
            }
        }

        // Original namespace call logic for true namespaces (like math.sin)
        // NOTE: Use dot notation to match stdlib function registration
        // stdlib registers as "string.length", not "string_length"
        let qualified_name = format!("{}.{}", namespace, function);

        // Try to look up the qualified function name in the symbol table
        // CRITICAL: Stdlib functions (string.length, math.max, etc.) are NOT in the symbol table
        // They're registered directly in MirCodeGenerator, so we use a placeholder SymbolId
        let function_symbol_id = self.symbol_table.lookup_symbol(&qualified_name).unwrap_or({
            // Use SymbolId(0) as placeholder for stdlib namespace functions
            // The actual function lookup will happen during code generation
            SymbolId(0)
        });

        // Resolve all arguments
        let mut resolved_arguments = Vec::new();
        for arg in arguments {
            resolved_arguments.push(self.resolve_expression(arg)?);
        }
        self.inject_param_defaults(&qualified_name, &mut resolved_arguments, location);

        // Return as a regular function call
        Ok(ResolvedHirExpression::Call {
            function: qualified_name,
            function_symbol_id,
            arguments: resolved_arguments,
            location: location.clone(),
        })
    }

    /// `Module.fn(args)` where `Module` names an imported module (or its
    /// `as` alias). The module's functions are part of the program, so the
    /// call binds to the program function `fn`. Returns `None` when
    /// `namespace` is not an imported module, or when `namespace.fn` is a
    /// declared namespace function, so the caller resolves it as a namespace
    /// call.
    fn resolve_module_function_call(
        &mut self,
        namespace: &str,
        function: &str,
        arguments: &[HirExpression],
        location: &SourceLocation,
    ) -> Option<Result<ResolvedHirExpression, ()>> {
        let module = self.module_namespaces.get(namespace)?.clone();
        let declared = self
            .symbol_table
            .lookup_symbol_in_scope(function, ScopeId(0))
            .filter(|&id| {
                !self.symbol_table.is_builtin(id)
                    && self
                        .symbol_table
                        .get_symbol(id)
                        .is_some_and(|s| matches!(s.kind, SymbolKind::Function { .. }))
            });
        let Some(function_symbol_id) = declared else {
            if self
                .symbol_table
                .lookup_symbol(&format!("{}.{}", namespace, function))
                .is_some()
            {
                return None;
            }
            self.error_with_code(
                &format!("Function '{}' not found in module '{}'", function, module),
                "FUNC001",
                location.clone(),
            );
            return Some(Err(()));
        };
        let mut resolved_arguments = Vec::with_capacity(arguments.len());
        for arg in arguments {
            match self.resolve_expression(arg) {
                Ok(resolved) => resolved_arguments.push(resolved),
                Err(()) => return Some(Err(())),
            }
        }
        self.inject_param_defaults(function, &mut resolved_arguments, location);
        Some(Ok(ResolvedHirExpression::Call {
            function: function.to_string(),
            function_symbol_id,
            arguments: resolved_arguments,
            location: location.clone(),
        }))
    }

    /// Resolve a `StaticMethodCall` expression (e.g., `compare.integer.greaterThan(…)`).
    fn resolve_static_method_call_expression(
        &mut self,
        namespace: &[String],
        class_name: &str,
        method: &str,
        arguments: &[HirExpression],
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        // A method on a plugin field (`req.method.toString()`,
        // `req.params.id.toInteger()`), parsed as a namespace-class-method
        // call.
        let dotted = namespace
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(class_name))
            .collect::<Vec<_>>()
            .join(".");
        if let Some(receiver) = self.plugin_field_receiver(&dotted, location) {
            let mut resolved_arguments = Vec::new();
            for arg in arguments {
                resolved_arguments.push(self.resolve_expression(arg)?);
            }
            return Ok(ResolvedHirExpression::MethodCall {
                argument_labels: Vec::new(),
                receiver: Box::new(receiver),
                method: method.to_string(),
                method_symbol_id: None,
                arguments: resolved_arguments,
                location: location.clone(),
            });
        }
        // Instance-method-on-field-access rescue path.
        //
        // The pest grammar's `three_level_method_call` rule
        // (grammar.pest:314) eagerly matches `identifier.identifier.name(...)`
        // as a namespace-class-method call — the shape intended for
        // `compare.integer.greaterThan(a, b)`. But the same shape also
        // matches `entity.id.toString()` where `entity` is a local variable
        // and `id` is one of its fields. The parser has no scope information
        // to distinguish these, so it always emits StaticMethodCall.
        //
        // When the first namespace segment resolves to a local variable
        // (or function parameter), we rewrite the whole call as
        //   MethodCall(FieldAccess(local, field), method, args)
        // so the typechecker and codegen see the instance-method shape.
        //
        // Reported as CODEGEN-METHOD-CALL-ON-PLUGIN-EMITTED-BODY-CONCRETE-
        // FIELD-ACCESS (fp ef89ed7c4daa, 0.33.108). Surfaced through the
        // frame.data v3.0.12 typed-emission path where a plugin-generated
        // method body `return "[" + entity.id.toString() + "]"` failed at
        // codegen with `Function 'entity.id.toString' not found in function
        // map`. Hand-written .cln with the same expression worked because
        // the surrounding lines/context steered pest to `method_call` on
        // `property_access` instead of `three_level_method_call`; the
        // plugin-emit path's single-statement wrapper hit the ambiguous
        // rule directly.
        if namespace.len() == 1 {
            if let Some(local_sym) = self.symbol_table.lookup_symbol(&namespace[0]) {
                if let Some(sym) = self.symbol_table.get_symbol(local_sym) {
                    let is_local_or_param = matches!(
                        sym.kind,
                        SymbolKind::Variable { .. } | SymbolKind::Parameter { .. }
                    );
                    if is_local_or_param {
                        // Build FieldAccess(namespace[0], class_name_here_is_actually_field_name)
                        // Then MethodCall(that, method, args).
                        let field_access_hir = HirExpression::FieldAccess {
                            object: Box::new(HirExpression::Variable {
                                name: namespace[0].clone(),
                                location: location.clone(),
                            }),
                            field: class_name.to_string(),
                            location: location.clone(),
                        };
                        let method_call_hir = HirExpression::MethodCall {
                            argument_labels: Vec::new(),
                            receiver: Box::new(field_access_hir),
                            method: method.to_string(),
                            arguments: arguments.to_vec(),
                            location: location.clone(),
                        };
                        return self.resolve_expression(&method_call_hir);
                    }
                }
            }
        }

        // Handle namespace.class.method() calls (e.g., compare.integer.greaterThan)
        let full_class_name = if !namespace.is_empty() {
            format!("{}.{}", namespace.join("."), class_name)
        } else {
            class_name.to_string()
        };

        // Look up the class symbol
        let class_symbol_id = self
            .symbol_table
            .lookup_symbol(&full_class_name)
            .unwrap_or(SymbolId(0)); // Placeholder for built-in classes

        // Resolve the method symbol against the class. For built-in namespaces
        // (`math`, `string`, …) the class lookup misses, `class_symbol_id`
        // stays `SymbolId(0)`, and we leave the method symbol as `SymbolId(0)`
        // so the typechecker / MIR builder route the call as a NamedFunction.
        // For user-defined classes we MUST resolve the real method symbol so
        // codegen can find the function signature by symbol; otherwise every
        // static call to a user-class method lowers as a NamedFunction with
        // SymbolId(0), `function_signatures` lookup misses, and void detection
        // falls through to a name-based WASM-level fallback that is incomplete
        // for MIR-emitted user functions. Concretely: a void user-class method
        // invoked as an expression-statement (e.g. `B.bar(s)` from inside
        // `A.foo`) would emit `call B.bar` followed by `drop` even though the
        // call pushes nothing — wasmparser reports "expected a type but
        // nothing on stack". See CODEGEN_STACK_REMAINING (dashboard fp
        // ab7f9b3f) for the full repro.
        let method_symbol_id = if class_symbol_id.0 != 0 {
            self.symbol_table
                .lookup_class_method(class_symbol_id, method)
                .unwrap_or(SymbolId(0))
        } else {
            SymbolId(0)
        };

        // Resolve arguments
        let mut resolved_arguments = Vec::new();
        for arg in arguments {
            resolved_arguments.push(self.resolve_expression(arg)?);
        }

        Ok(ResolvedHirExpression::StaticMethodCall {
            namespace: namespace.to_vec(),
            class_name: class_name.to_string(),
            class_symbol_id,
            method: method.to_string(),
            method_symbol_id,
            arguments: resolved_arguments,
            location: location.clone(),
        })
    }

    /// Resolve an `OnError` expression.
    fn resolve_on_error_expression(
        &mut self,
        expression: &HirExpression,
        fallback: &HirExpression,
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        let resolved_expression = self.resolve_expression(expression)?;
        let resolved_fallback = self.resolve_expression(fallback)?;

        Ok(ResolvedHirExpression::OnError {
            expression: Box::new(resolved_expression),
            fallback: Box::new(resolved_fallback),
            location: location.clone(),
        })
    }

    /// Resolve a `Conditional` (ternary) expression.
    fn resolve_conditional_expression(
        &mut self,
        condition: &HirExpression,
        then_expr: &HirExpression,
        else_expr: &HirExpression,
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        let resolved_condition = self.resolve_expression(condition)?;
        let resolved_then = self.resolve_expression(then_expr)?;
        let resolved_else = self.resolve_expression(else_expr)?;

        Ok(ResolvedHirExpression::Conditional {
            condition: Box::new(resolved_condition),
            then_expr: Box::new(resolved_then),
            else_expr: Box::new(resolved_else),
            location: location.clone(),
        })
    }

    /// Resolve a `BaseCall` expression (super-constructor call via `base(…)`).
    fn resolve_base_call_expression(
        &mut self,
        arguments: &[HirExpression],
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        // Resolve the parent class symbol from the current class
        let parent_class_symbol_id = if let Some(current_class_id) = self.current_class {
            if let Some(class_symbol) = self.symbol_table.get_symbol(current_class_id) {
                if let SymbolKind::Class { parent, .. } = &class_symbol.kind {
                    parent.ok_or_else(|| {
                        self.error_coded(
                            "CLASS014",
                            "base() can only be called in a derived class constructor",
                            location.clone(),
                        );
                    })?
                } else {
                    self.error_coded(
                        "CLASS014",
                        "base() can only be called inside a class",
                        location.clone(),
                    );
                    return Err(());
                }
            } else {
                self.error("Current class symbol not found", location.clone());
                return Err(());
            }
        } else {
            self.error_coded(
                "CLASS014",
                "base() can only be called inside a class constructor",
                location.clone(),
            );
            return Err(());
        };

        // Resolve arguments
        let mut resolved_arguments = Vec::new();
        for arg in arguments {
            resolved_arguments.push(self.resolve_expression(arg)?);
        }

        Ok(ResolvedHirExpression::BaseCall {
            parent_class_symbol_id,
            arguments: resolved_arguments,
            location: location.clone(),
        })
    }

    /// Resolve a `Range` expression.
    fn resolve_range_expression(
        &mut self,
        start: &HirExpression,
        end: &HirExpression,
        step: &Option<Box<HirExpression>>,
        inclusive: bool,
        location: &SourceLocation,
    ) -> Result<ResolvedHirExpression, ()> {
        // Resolve start and end expressions
        let resolved_start = Box::new(self.resolve_expression(start)?);
        let resolved_end = Box::new(self.resolve_expression(end)?);
        let resolved_step = if let Some(s) = step {
            Some(Box::new(self.resolve_expression(s)?))
        } else {
            None
        };

        Ok(ResolvedHirExpression::Range {
            start: resolved_start,
            end: resolved_end,
            step: resolved_step,
            inclusive,
            location: location.clone(),
        })
    }

    /// Resolve an L-value
    fn resolve_lvalue(&mut self, lvalue: &HirLValue) -> Result<ResolvedHirLValue, ()> {
        match lvalue {
            HirLValue::Variable { name, location } => {
                // A local variable shadows a field of the same name, for
                // writes exactly as for reads (see
                // `resolve_variable_expression`). A parameter named like a
                // field is outside the specification (15-classes-and-objects:
                // "Parameter names cannot match field names"); constructors
                // written `name = name` rely on such a write reaching the
                // field, so parameters do not shadow fields here.
                if let Some(symbol_id) = self.symbol_table.lookup_symbol(name) {
                    if self
                        .symbol_table
                        .get_symbol(symbol_id)
                        .is_some_and(|s| matches!(s.kind, SymbolKind::Variable { .. }))
                    {
                        // The loop name is set by the loop header alone
                        // (gap CF-06): SCOPE007.
                        if self.loop_variables.contains(&symbol_id) {
                            self.error_with_help(
                                &format!(
                                    "Cannot assign to the loop name '{}': the loop header sets it",
                                    name
                                ),
                                Some(
                                    "The loop counts by its header alone: use another variable \
                                     for a value that changes, or `while` for a loop that skips \
                                     values"
                                        .to_string(),
                                ),
                                location.clone(),
                                "SCOPE007",
                            );
                        }
                        // A `constant:` value is never assignable
                        // (decision 3.1, APB-06/07): SCOPE007.
                        if self.symbol_table.get_symbol(symbol_id).is_some_and(|s| {
                            matches!(
                                s.kind,
                                SymbolKind::Variable {
                                    is_mutable: false,
                                    ..
                                }
                            )
                        }) {
                            self.error_with_help(
                                &format!("Cannot assign to constant '{}'", name),
                                Some(
                                    "A constant keeps its value: declare a variable instead \
                                     if the value changes"
                                        .to_string(),
                                ),
                                location.clone(),
                                "SCOPE007",
                            );
                        }
                        return Ok(ResolvedHirLValue::Variable {
                            name: name.clone(),
                            symbol_id,
                            location: location.clone(),
                        });
                    }
                }

                // Otherwise, inside a class method, a field name is an
                // implicit field access.
                if let Some(current_class_id) = self.current_class {
                    if let Some((field_id, _)) =
                        self.symbol_table.lookup_class_field(current_class_id, name)
                    {
                        return Ok(ResolvedHirLValue::FieldAccess {
                            object: Box::new(ResolvedHirExpression::This {
                                class_symbol_id: current_class_id,
                                location: location.clone(),
                            }),
                            field: name.clone(),
                            field_symbol_id: field_id,
                            location: location.clone(),
                        });
                    }
                }

                // Inside a screen, assign to the screen's own state first.
                if let Some((qualified, symbol_id)) = self.screen_scoped_symbol(name) {
                    return Ok(ResolvedHirLValue::Variable {
                        name: qualified,
                        symbol_id,
                        location: location.clone(),
                    });
                }

                // If not a field, try to find the variable in normal scope
                if let Some(symbol_id) = self.symbol_table.lookup_symbol(name) {
                    return Ok(ResolvedHirLValue::Variable {
                        name: name.clone(),
                        symbol_id,
                        location: location.clone(),
                    });
                }

                if self.report_screen_state_access(name, location) {
                    return Err(());
                }

                // If still not found, report error (SCOPE001: UseBeforeDeclaration)
                self.error_with_code(
                    &format!("Variable '{}' not found", name),
                    "SCOPE001",
                    location.clone(),
                );
                Err(())
            }

            HirLValue::FieldAccess {
                object,
                field,
                location,
            } => {
                let resolved_object = self.resolve_expression(object)?;

                // A field of `this` is known here; any other object's field
                // is bound by the type checker from the object's type.
                let field_symbol_id = match &resolved_object {
                    ResolvedHirExpression::This {
                        class_symbol_id, ..
                    } => self
                        .symbol_table
                        .lookup_class_field(*class_symbol_id, field)
                        .map(|(id, _)| id)
                        .unwrap_or(SymbolId(0)),
                    _ => SymbolId(0),
                };

                Ok(ResolvedHirLValue::FieldAccess {
                    object: Box::new(resolved_object),
                    field: field.clone(),
                    field_symbol_id,
                    location: location.clone(),
                })
            }

            HirLValue::Index {
                array,
                index,
                location,
            } => {
                let resolved_array = self.resolve_expression(array)?;
                let resolved_index = self.resolve_expression(index)?;

                Ok(ResolvedHirLValue::Index {
                    array: Box::new(resolved_array),
                    index: Box::new(resolved_index),
                    location: location.clone(),
                })
            }
        }
    }

    /// Report an error
    fn error(&mut self, message: &str, location: SourceLocation) {
        self.errors
            .push(CompilerError::validation_error(message, location));
    }

    /// Report an error with its code first (`self.error_coded("SEM020", ...)`).
    fn error_coded(&mut self, code: &str, message: &str, location: SourceLocation) {
        self.error_with_code(message, code, location);
    }

    /// Report an error with a specific error code (e.g. "SCOPE001").
    fn error_with_code(&mut self, message: &str, code: &str, location: SourceLocation) {
        self.errors.push(CompilerError::Validation {
            context: Box::new(
                crate::error::ErrorContext::new(
                    message,
                    None,
                    crate::error::ErrorType::Validation,
                    Some(location),
                )
                .with_error_code(code),
            ),
        });
    }

    /// Report an error carrying an optional `help:` hint and an explicit error code.
    fn error_with_help(
        &mut self,
        message: &str,
        help: Option<String>,
        location: SourceLocation,
        code: &str,
    ) {
        self.errors.push(CompilerError::Validation {
            context: Box::new(
                crate::error::ErrorContext::new(
                    message,
                    None,
                    crate::error::ErrorType::Validation,
                    Some(location),
                )
                .with_error_code(code)
                .with_help_option(help),
            ),
        });
    }

    /// Hint for a call to a name nothing declares, when no near match
    /// exists: the three ways a function becomes callable.
    fn undeclared_function_hint(function: &str) -> String {
        format!(
            "Nothing declares '{}'. Define it in a `functions:` block, import the file \
             that defines it, or name the library that provides it in `libraries:`.",
            function
        )
    }

    /// Build a "did you mean?" hint for an unresolved function name.
    ///
    /// First tries a curated table of common legacy misnames (parseInt →
    /// string.toInteger, etc.); falls back to a Levenshtein-near neighbour
    /// search over the symbol table so the hint always names something that
    /// exists in the current build.
    ///
    /// Reported bugs this helps: ceb568e0aaa7, 8653d059d75d (`parseInt`
    /// at resolver stage), fd9d187c30a0 (function `t` not found).
    fn did_you_mean_function(&self, target: &str) -> Option<String> {
        // The canonical name (e.g. `string.toInteger`) may not be visible as
        // a symbol yet at resolver stage — dotted namespace methods resolve
        // via MethodCall dispatch — so the alias hint is returned as is.
        if let Some(hint) = crate::error::ErrorUtils::legacy_builtin_hint(target) {
            return Some(hint);
        }

        // Fuzzy match: collect symbol names from the table and rank by
        // Levenshtein distance. Only suggest when we have at least one strong
        // match — otherwise stay silent rather than pointing at unrelated code.
        let names: Vec<String> = self
            .symbol_table
            .all_symbols()
            .values()
            .map(|s| s.name.clone())
            .collect();
        let name_refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let suggestions = crate::error::ErrorUtils::suggest_similar_names(target, &name_refs, 3);
        if suggestions.is_empty() {
            None
        } else {
            Some(suggestions.join(" "))
        }
    }

    /// Register builtin functions in the symbol table to allow validation
    /// This is a simplified version that registers commonly used builtins
    /// Full validation is done in the semantic analyzer
    fn register_builtin_functions(&mut self) {
        // Create a dummy source location for builtin functions
        let builtin_location = SourceLocation {
            line: 0,
            column: 0,
            file: "<builtin>".to_string(),
            byte_start: None,
            byte_end: None,
        };

        // Common IO functions
        self.register_builtin_fn(
            "print",
            vec![HirType::String],
            Some(HirType::Void),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "println",
            vec![HirType::String],
            Some(HirType::Void),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "printl",
            vec![HirType::String],
            Some(HirType::Void),
            builtin_location.clone(),
        );

        // Conversion functions
        self.register_builtin_fn(
            "bool_to_string",
            vec![HirType::Boolean],
            Some(HirType::String),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "int_to_string",
            vec![HirType::Integer],
            Some(HirType::String),
            builtin_location.clone(),
        );
        // int64_to_string handles `integer:64`.toString() — distinct from int_to_string
        // because the WASM param is i64 not i32.
        self.register_builtin_fn(
            "int64_to_string",
            vec![HirType::Integer64],
            Some(HirType::String),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "float_to_string",
            vec![HirType::Number],
            Some(HirType::String),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "number_to_string",
            vec![HirType::Number],
            Some(HirType::String),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "to_number",
            vec![HirType::String],
            Some(HirType::Number),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "to_integer",
            vec![HirType::Number],
            Some(HirType::Integer),
            builtin_location.clone(),
        );

        // String-accumulator-loop helpers — emitted by the HIR-level
        // rewrite that resolves CMP-SSR-MALLOC-OOM-PAGE-RENDER. At the
        // WASM level the builder handle is an i32 pointer, but we declare
        // the signatures with `String` so the MIR-level
        // `body_is_iter_scope_safe` predicate treats writes to a
        // builder-typed outer variable as escape (an outer String IS an
        // arena-allocated type). Without this, the predicate marks the
        // rewritten loop body as scope-safe and the MIR builder emits
        // `mem_scope_push` / `mem_scope_pop` around each iteration —
        // which reclaims the very heap region the builder lives in,
        // corrupting the running accumulator. Treating the builder as
        // String suppresses that scope wrapper. The WASM-level i32
        // representation is unchanged.
        self.register_builtin_fn(
            "string_builder_new",
            vec![],
            Some(HirType::String),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "string_builder_append",
            vec![HirType::String, HirType::String],
            Some(HirType::String),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "string_builder_finalize",
            vec![HirType::String],
            Some(HirType::String),
            builtin_location.clone(),
        );
        // Transient arena (see native_stdlib::transient_arena): a
        // Cyclone-style nested region: outer-scope values stay on the
        // main heap, per-iteration intermediates flow through a separate
        // pool that gets reset at iteration boundaries. The HIR-level
        // accumulator-loop rewrite emits a
        //   __sb_N_tmark = transient_scope_enter()
        //   <body>
        //   transient_scope_exit(__sb_N_tmark)
        // wrapper around every rewritten loop body. Routing intra-body
        // string.concat results through transient_alloc lands in a
        // follow-up commit.
        self.register_builtin_fn(
            "transient_scope_enter",
            vec![],
            Some(HirType::Integer32),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "transient_scope_exit",
            vec![HirType::Integer32],
            Some(HirType::Void),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "transient_alloc",
            vec![HirType::Integer32],
            Some(HirType::Integer32),
            builtin_location.clone(),
        );
        // Transient variant of string.concat. Same shape (two string
        // pointers in, one string pointer out), but the result is
        // allocated through `__transient_alloc` instead of `__malloc`.
        // Emitted by the HIR-level accumulator-loop rewrite when an
        // assignment's LHS is provably body-local within a transient
        // scope, so the concat result lives no longer than the
        // surrounding iteration.
        self.register_builtin_fn(
            "string_concat_transient",
            vec![HirType::String, HirType::String],
            Some(HirType::String),
            builtin_location.clone(),
        );
        // Transient-arena variants of the string_builder trio. Used by the
        // HIR singleshot accumulator rewrite (`rewrite_string_accumulator_
        // singleshot`) to route every-call helper's builder growth stages
        // through the transient pool instead of the main bump heap. The
        // finalize_to_main variant memcpys the final bytes into a fresh
        // main-heap allocation so the returned pointer survives the
        // matching `transient_scope_exit`. Closes SSR-LOOP-CLASS-METHOD-
        // HTMLBLOCK-TRAP (fp `5f77eb36`) and SSR-TUTORIALS-WASM-TRAP-PARTIAL-
        // FIX-334 (fp `4c06a901`) which shared a root cause: every call to
        // a helper matching the singleshot shape stranded ~500 bytes of
        // doubling growth stages on the main heap, so N calls per request
        // leaked N × 500 bytes.
        self.register_builtin_fn(
            "string_builder_new_transient",
            vec![],
            Some(HirType::String),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "string_builder_append_transient",
            vec![HirType::String, HirType::String],
            Some(HirType::String),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "string_builder_finalize_to_main",
            vec![HirType::String],
            Some(HirType::String),
            builtin_location.clone(),
        );
        // Carryover slot copy (see native_stdlib::carryover). Two-slot
        // ping-pong pool used by the HIR accumulator-loop rewrite to
        // stop O(N) main-heap growth for an outer-scope string variable
        // that is reassigned once per iteration inside the loop (the
        // canonical `string item = json.get(arr, i.toString())` shape).
        // Signature: carryover_copy(str_ptr, slot, pool) -> str_ptr, where
        // pool comes from carryover_pool_new() (one pair per variable).
        self.register_builtin_fn(
            "carryover_pool_new",
            vec![],
            Some(HirType::Integer32),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "carryover_copy",
            vec![HirType::String, HirType::Integer32, HirType::Integer32],
            Some(HirType::String),
            builtin_location.clone(),
        );

        // Native main-heap scope push / scope_pop_keeping. Used by the HIR
        // outer accumulator-loop rewrite to bracket the loop with a
        // main-heap reclaim scope. The `keeping` variant preserves the
        // accumulator's final string by copying it below the saved mark
        // before resetting the heap pointer. Together these reclaim per-
        // iter builder growth stages and any per-iter helper strands
        // (e.g. `render()`'s `finalize_to_main` allocation) while keeping
        // the accumulator alive. Closes the residual SSR-LOOP-CLASS-METHOD-
        // HTMLBLOCK-TRAP leak on outer-scope accumulators (finishes the
        // fix started in 0.33.147 for singleshot helpers).
        //
        // Distinct from `_arena_scope_push` / `_arena_scope_pop` (which
        // operate on the host bridge's LP-string arena) and from
        // `transient_scope_enter` / `transient_scope_exit` (which operate
        // on the per-iter transient pool). `scope_push` reads the main
        // WASM heap pointer; `scope_pop_keeping` writes it back after
        // moving one region below the mark.
        self.register_builtin_fn(
            "scope_push",
            vec![],
            Some(HirType::Integer32),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "scope_pop_keeping",
            vec![HirType::Integer32, HirType::String],
            Some(HirType::String),
            builtin_location.clone(),
        );

        // Host bridge arena scope push/pop — used by the HIR dual-accumulator
        // rewrite (COMPILER-MEM-ALLOC-NO-GROW-RECURRENCE, fp b80c2f907c71).
        // _arena_scope_push() -> integer : saves the current host arena alloc_offset
        //   and returns a depth handle for the matching pop.
        // _arena_scope_pop(handle: integer) -> void : rewinds the host arena to the
        //   state before the matching push, reclaiming all LP-string intermediates
        //   made in between in O(1).
        // These are host bridge imports (env module), not native WASM stdlib.
        // The host implementation lives in src/plugins/wasm_adapter.rs.
        // Error-handling runtime (14-error-handling.md): `error(msg)` lowers
        // to `__err_raise(msg)`; an `onError` handler's region is bracketed
        // by `__err_region_begin()` / `__err_region_end()` and the handler
        // runs when `__err_take()` reports an error reached it, reading the
        // message (`error`) with `__err_message()`. Inserted by the HIR
        // builder; the MIR builder lowers the region markers.
        self.register_builtin_fn(
            "__err_raise",
            vec![HirType::String],
            Some(HirType::Void),
            builtin_location.clone(),
        );
        // `error(msg)` used as a value: raises like `__err_raise`.
        self.register_builtin_fn(
            "__err_raise_value",
            vec![HirType::String],
            Some(HirType::String),
            builtin_location.clone(),
        );
        for marker in ["__err_region_begin", "__err_region_end"] {
            self.register_builtin_fn(
                marker,
                vec![],
                Some(HirType::Void),
                builtin_location.clone(),
            );
        }
        self.register_builtin_fn(
            "__err_take",
            vec![],
            Some(HirType::Boolean),
            builtin_location.clone(),
        );
        // The last raised failure's message and code: `error.message` and
        // `error.code` in an `onError` handler (decisions ERR-04, ERR-05).
        self.register_builtin_fn(
            "__err_message",
            vec![],
            Some(HirType::String),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "__err_code",
            vec![],
            Some(HirType::Optional(Box::new(HirType::String))),
            builtin_location.clone(),
        );
        // A test's comparison and the text of its failure (TST-06): see
        // `crate::ast::TEST_EQUAL`.
        for comparison in [crate::ast::TEST_EQUAL, crate::ast::ASSERT_EQUAL] {
            self.register_builtin_fn(
                comparison,
                vec![HirType::Boolean],
                Some(HirType::Boolean),
                builtin_location.clone(),
            );
        }
        self.register_builtin_fn(
            crate::ast::TEST_DETAIL,
            vec![],
            Some(HirType::String),
            builtin_location.clone(),
        );

        self.register_builtin_fn(
            "_arena_scope_push",
            vec![],
            Some(HirType::Integer32),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "_arena_scope_pop",
            vec![HirType::Integer32],
            Some(HirType::Void),
            builtin_location.clone(),
        );

        // Testing functions
        self.register_builtin_fn(
            "mustBeTrue",
            vec![HirType::Boolean],
            Some(HirType::Void),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "mustBeFalse",
            vec![HirType::Boolean],
            Some(HirType::Void),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "assertEqual",
            vec![HirType::Integer, HirType::Integer],
            Some(HirType::Void),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "assertNotEqual",
            vec![HirType::Integer, HirType::Integer],
            Some(HirType::Void),
            builtin_location.clone(),
        );

        // State reset bridge functions — generated by HIR builder for `reset` statements
        self.register_builtin_fn(
            "_state_reset_all",
            vec![],
            Some(HirType::Void),
            builtin_location.clone(),
        );
        // _state_reset_named takes the variable name as a string argument (emitted as base ptr by codegen)
        self.register_builtin_fn(
            "_state_reset_named",
            vec![HirType::String],
            Some(HirType::Void),
            builtin_location.clone(),
        );

        // Endpoint test bridge functions — generated by HIR builder for `test "name" METHOD "path"` blocks.
        // Registered here so the resolver accepts the synthetic calls emitted by build_endpoint_test_body().
        self.register_builtin_fn(
            "_test_http_request_clean",
            vec![
                HirType::String, // method
                HirType::String, // path
                HirType::String, // body
                HirType::String, // header key
                HirType::String, // header value
            ],
            Some(HirType::Integer32), // returns opaque handle
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "_test_response_status",
            vec![HirType::Integer32], // handle
            Some(HirType::Integer),
            builtin_location.clone(),
        );
        self.register_builtin_fn(
            "_test_response_body",
            vec![HirType::Integer32], // handle
            Some(HirType::String),
            builtin_location.clone(),
        );
    }

    /// Helper to register a single builtin function
    fn register_builtin_fn(
        &mut self,
        name: &str,
        parameters: Vec<HirType>,
        return_type: Option<HirType>,
        location: SourceLocation,
    ) {
        let symbol_id = self.symbol_table.create_symbol(
            name.to_string(),
            SymbolKind::Function {
                parameters,
                return_type,
            },
            self.symbol_table.current_scope_id(),
            location,
        );
        // Mark the symbol as builtin so it gets registered in the type environment
        self.symbol_table.mark_as_builtin(symbol_id);
    }

    /// Register language-name aliases (dot-notation API names) as builtins.
    ///
    /// For each `(lang_name, bridge_name)` pair in `language_to_bridge`, looks
    /// up the bridge function's parameter/return types and registers `lang_name`
    /// as a builtin function with identical types.  This lets the resolver accept
    /// calls like `db.query(...)` without emitting "unknown function" errors.
    fn register_language_function_aliases(
        &mut self,
        language_to_bridge: &std::collections::HashMap<String, String>,
        bridge_by_name: &std::collections::HashMap<&str, &crate::plugins::BridgeFunction>,
    ) {
        use crate::builtins::registry::BuiltinType;

        let builtin_location = SourceLocation {
            line: 0,
            column: 0,
            file: "<plugin-language>".to_string(),
            byte_start: None,
            byte_end: None,
        };

        // Cache a synthesized BridgeFunction for any registry-only bridge names
        // we need to resolve here, so their references outlive this loop.
        let registry_bridges: Vec<crate::plugins::BridgeFunction> = language_to_bridge
            .values()
            .filter(|bn| !bridge_by_name.contains_key(bn.as_str()))
            .filter_map(|bn| Self::bridge_from_registry(bn))
            .collect();
        let mut effective_bridge_by_name = bridge_by_name.clone();
        for bf in &registry_bridges {
            effective_bridge_by_name.insert(bf.name.as_str(), bf);
        }

        for (lang_name, bridge_name) in language_to_bridge {
            if let Some(bf) = effective_bridge_by_name.get(bridge_name.as_str()) {
                let lang_def = self.pending_language_fn_defs.get(lang_name.as_str());
                let declares_params = lang_def.is_some_and(|def| def.params.is_some());
                let raw_ptr = bf.raw_ptr_param_positions();
                if !declares_params && !raw_ptr.is_empty() {
                    self.symbol_table
                        .raw_ptr_params
                        .insert(lang_name.clone(), raw_ptr);
                }

                // Use the language def's param types if declared, else bridge params
                let parameters: Vec<HirType> = if let Some(def) = lang_def {
                    if let Some(ref param_types) = def.params {
                        param_types
                            .iter()
                            .map(|s| Self::parse_bridge_hir_type(s))
                            .collect()
                    } else {
                        bf.get_language_param_types()
                            .iter()
                            .map(Self::builtin_type_to_hir_type)
                            .collect()
                    }
                } else {
                    bf.get_language_param_types()
                        .iter()
                        .map(Self::builtin_type_to_hir_type)
                        .collect()
                };

                // Use the language def's return type if declared, else bridge return
                let return_type = if let Some(def) = lang_def {
                    if let Some(ref ret_str) = def.returns {
                        let ht = Self::parse_bridge_hir_type(ret_str);
                        if matches!(ht, HirType::Void) {
                            None
                        } else {
                            Some(ht)
                        }
                    } else {
                        let ret = bf.get_return_type();
                        match ret {
                            BuiltinType::Void => None,
                            _ => Some(Self::builtin_type_to_hir_type(&ret)),
                        }
                    }
                } else {
                    let ret = bf.get_return_type();
                    match ret {
                        BuiltinType::Void => None,
                        _ => Some(Self::builtin_type_to_hir_type(&ret)),
                    }
                };

                // Extract param_defaults now while lang_def borrow is still live,
                // before the mutable borrow from register_builtin_fn.
                let param_defaults_opt: Option<Vec<String>> = lang_def
                    .filter(|def| !def.param_defaults.is_empty())
                    .map(|def| def.param_defaults.clone());

                // Skip if this name already refers to a builtin namespace.
                // A plugin language alias (e.g. frame.server's `json -> _res_json`) must
                // not overwrite the `json` built-in namespace — doing so would cause
                // `json.get(...)` calls in shared modules to be misresolved as method
                // calls on a variable instead of namespace calls (SEM001).
                // Direct `json(data)` calls still work through the call-site rewrite at
                // the `function == "json"` branch in the Call handler above.
                //
                // Also skip if the existing builtin function already has a more specific
                // return type than the plugin provides. Plugins often declare bridge
                // functions as returning `Any` because the raw host type is opaque, but
                // the compiler's built-in registry knows the precise language-level type
                // (e.g. `time.now` returns `integer`, not `any`). Overwriting with `Any`
                // causes the type-checker to treat the result as a boxed Any value and
                // the MIR builder to emit spurious UnboxAnyToI32 operations, resulting
                // in an unreachable trap at runtime (CODEGEN-TIME-NOW-DEREF).
                if let Some(existing_id) = self
                    .symbol_table
                    .lookup_symbol_in_scope(lang_name, ScopeId(0))
                {
                    if let Some(existing_sym) = self.symbol_table.get_symbol(existing_id) {
                        if matches!(existing_sym.kind, SymbolKind::Namespace { .. }) {
                            tracing::debug!(
                                lang_name = %lang_name,
                                bridge_name = %bridge_name,
                                "Skipping language alias — would shadow builtin namespace"
                            );
                            continue;
                        }

                        // If the existing builtin function has a specific return type and
                        // the plugin alias would degrade it to Any, keep the builtin type.
                        if let SymbolKind::Function {
                            return_type: Some(existing_return_type),
                            ..
                        } = &existing_sym.kind
                        {
                            let plugin_is_any = matches!(return_type, Some(HirType::Any) | None);
                            let builtin_is_specific = !matches!(existing_return_type, HirType::Any);
                            if plugin_is_any && builtin_is_specific {
                                tracing::debug!(
                                    lang_name = %lang_name,
                                    bridge_name = %bridge_name,
                                    existing_return = ?existing_return_type,
                                    "Skipping language alias — builtin has more specific return type than plugin"
                                );
                                continue;
                            }
                        }

                        // Symmetric guard on PARAMETERS: refuse to overwrite a
                        // builtin whose parameter list contains `Any` slots
                        // narrowed by the plugin to a concrete type. The
                        // MIR builder's `needs_boxing` check keys off the
                        // parameter type (see `mir_builder/expressions.rs`
                        // `needs_boxing = matches!(param_type_opt, Some(ConcreteType::Any))`),
                        // so replacing the builtin `Any` param with e.g.
                        // `String` disables the BoxAny emission at every
                        // call site. The receiving host then reads whatever
                        // was in that slot (a raw length-prefixed string
                        // pointer) as if it were a boxed Any struct — the
                        // failure mode reported as CODEGEN-STRING-ARG-ALIAS-JSONGET
                        // (fingerprint 3957fce4) on the frame.server `_json_get`
                        // bridge. A previous attempt at this guard (d3059176)
                        // was reverted (be27d07c) because the receiving host
                        // wrapper was itself string-typed and expected raw
                        // strings; the fix now ships alongside plugin.toml
                        // updates that declare `params=["any","string"]`
                        // (framework prompt 4de6f0df / 88d9c863), so both
                        // sides agree on the boxed-Any contract.
                        if let SymbolKind::Function {
                            parameters: existing_parameters,
                            ..
                        } = &existing_sym.kind
                        {
                            let any_param_narrowed = existing_parameters
                                .iter()
                                .zip(parameters.iter())
                                .any(|(existing, plugin)| {
                                    matches!(existing, HirType::Any)
                                        && !matches!(plugin, HirType::Any)
                                });
                            if any_param_narrowed {
                                tracing::debug!(
                                    lang_name = %lang_name,
                                    bridge_name = %bridge_name,
                                    existing_params = ?existing_parameters,
                                    plugin_params = ?parameters,
                                    "Skipping language alias — plugin narrows an Any param to a concrete type"
                                );
                                continue;
                            }
                        }
                    }
                }

                tracing::debug!(
                    lang_name = %lang_name,
                    bridge_name = %bridge_name,
                    params = ?parameters,
                    returns = ?return_type,
                    "Registering language-name alias in resolver"
                );

                self.register_builtin_fn(
                    lang_name,
                    parameters,
                    return_type,
                    builtin_location.clone(),
                );

                // Store param_defaults so call-site injection can fill in missing optional args.
                if let Some(defaults) = param_defaults_opt {
                    self.language_fn_defaults
                        .insert(lang_name.clone(), defaults);
                }
            }
        }

        // Register namespace identifiers for plugin dot-notation prefixes
        // e.g., if we have "req.query", "req.body", register "req" as a Namespace
        let mut namespace_functions: std::collections::HashMap<String, Vec<SymbolId>> =
            std::collections::HashMap::new();
        for lang_name in language_to_bridge.keys() {
            if let Some(dot_pos) = lang_name.find('.') {
                let ns_name = &lang_name[..dot_pos];
                if let Some(func_symbol_id) = self.symbol_table.lookup_symbol(lang_name) {
                    namespace_functions
                        .entry(ns_name.to_string())
                        .or_default()
                        .push(func_symbol_id);
                }
            }
        }

        for (ns_name, functions) in namespace_functions {
            // Skip if already registered as a builtin namespace
            if self
                .symbol_table
                .lookup_symbol_in_scope(&ns_name, ScopeId(0))
                .is_some()
            {
                continue;
            }

            let ns_id = self.symbol_table.create_symbol(
                ns_name.clone(),
                SymbolKind::Namespace { functions },
                ScopeId(0),
                builtin_location.clone(),
            );
            self.symbol_table.builtins.insert(ns_id);
            tracing::debug!(
                namespace = %ns_name,
                "Registered plugin namespace in resolver"
            );
        }
    }

    /// Register language-name aliases that map to plugin-emitted helper
    /// functions (rather than raw bridge imports).
    ///
    /// The helper functions themselves are added to `program.functions` during
    /// framework-block expansion (via `_batch_func` + `_emit_helpers_batch`, or
    /// direct `expansion.functions` contributions) and registered as ordinary
    /// symbols by `register_top_level_symbols`. This pass installs the
    /// language-facing name (e.g. `auth.jwt.sign`) as a second symbol whose
    /// parameter and return types are copied from the helper's declared
    /// signature, so `auth.jwt.sign(claims)` and `jwt_sign(claims)` are both
    /// callable.
    ///
    /// Also registers the leading dot-notation segment (`auth`) as a Namespace
    /// symbol so name resolution can walk `auth . jwt . sign` without emitting
    /// SEM001 on the receiver.
    ///
    /// Entries whose helper is not found in the symbol table are silently
    /// dropped — they may reference a helper that only exists in a different
    /// build variant (e.g. a client-only helper referenced by a server build).
    fn register_language_helper_aliases(
        &mut self,
        language_to_helper: &std::collections::HashMap<String, String>,
    ) {
        let builtin_location = SourceLocation {
            line: 0,
            column: 0,
            file: "<plugin-language-helper>".to_string(),
            byte_start: None,
            byte_end: None,
        };

        let mut namespace_functions: std::collections::HashMap<String, Vec<SymbolId>> =
            std::collections::HashMap::new();

        for (lang_name, helper_name) in language_to_helper {
            // A call that leaves out trailing arguments gets the declared
            // defaults (`server.json(data)` → status 200).
            if let Some(defaults) = self
                .pending_language_fn_defs
                .get(lang_name.as_str())
                .filter(|def| !def.param_defaults.is_empty())
                .map(|def| def.param_defaults.clone())
            {
                self.language_fn_defaults
                    .insert(lang_name.clone(), defaults);
            }
            // Look up the helper function that was registered by
            // `register_top_level_symbols` from `hir.functions`. If not
            // present the helper wasn't emitted for this build; skip.
            let helper_sym_id = match self.symbol_table.lookup_symbol(helper_name.as_str()) {
                Some(sid) => sid,
                None => {
                    tracing::debug!(
                        lang_name = %lang_name,
                        helper_name = %helper_name,
                        "Skipping language helper alias — helper not present in this build"
                    );
                    // A call to the language name cannot be compiled: record
                    // it so the type checker can say why (PLUGIN019).
                    let owner = self
                        .pending_language_helper_owners
                        .get(lang_name)
                        .cloned()
                        .unwrap_or_default();
                    self.symbol_table
                        .unemitted_plugin_helpers
                        .insert(lang_name.clone(), (helper_name.clone(), owner));
                    continue;
                }
            };

            // Copy the helper's parameter types and return type onto the
            // language alias so signatures line up at every call site.
            let (parameters, return_type) = match self.symbol_table.get_symbol(helper_sym_id) {
                Some(sym) => match &sym.kind {
                    SymbolKind::Function {
                        parameters,
                        return_type,
                    } => (parameters.clone(), return_type.clone()),
                    _ => {
                        tracing::debug!(
                            lang_name = %lang_name,
                            helper_name = %helper_name,
                            "Skipping language helper alias — helper symbol is not a function"
                        );
                        continue;
                    }
                },
                None => continue,
            };

            // If the language name already resolves to something (bridge alias,
            // conflicting user function, etc.) don't overwrite it — the
            // resolution precedence documented on
            // `PluginFunctionDef::maps_to_helper` is helper < maps_to.
            if self
                .symbol_table
                .lookup_symbol_in_scope(lang_name, ScopeId(0))
                .is_some()
            {
                continue;
            }

            let alias_sym_id = self.symbol_table.create_symbol(
                lang_name.clone(),
                SymbolKind::Function {
                    parameters,
                    return_type,
                },
                ScopeId(0),
                builtin_location.clone(),
            );
            self.symbol_table.builtins.insert(alias_sym_id);
            tracing::debug!(
                lang_name = %lang_name,
                helper_name = %helper_name,
                "Registered language-name → helper alias in resolver"
            );

            if let Some(dot_pos) = lang_name.find('.') {
                let ns_name = &lang_name[..dot_pos];
                namespace_functions
                    .entry(ns_name.to_string())
                    .or_default()
                    .push(alias_sym_id);
            }
        }

        for (ns_name, functions) in namespace_functions {
            if self
                .symbol_table
                .lookup_symbol_in_scope(&ns_name, ScopeId(0))
                .is_some()
            {
                continue;
            }
            let ns_id = self.symbol_table.create_symbol(
                ns_name.clone(),
                SymbolKind::Namespace { functions },
                ScopeId(0),
                builtin_location.clone(),
            );
            self.symbol_table.builtins.insert(ns_id);
        }
    }

    /// Register plugin bridge functions as builtins
    ///
    /// Bridge functions are declared in plugin.toml and provide runtime
    /// functionality that the compiler needs to recognize during name resolution.
    fn register_plugin_bridge_functions(
        &mut self,
        bridge_functions: &[crate::plugins::BridgeFunction],
    ) {
        use crate::builtins::registry::BuiltinType;

        let builtin_location = SourceLocation {
            line: 0,
            column: 0,
            file: "<plugin-bridge>".to_string(),
            byte_start: None,
            byte_end: None,
        };

        for func in bridge_functions {
            let raw_ptr = func.raw_ptr_param_positions();
            if !raw_ptr.is_empty() {
                self.symbol_table
                    .raw_ptr_params
                    .insert(func.name.clone(), raw_ptr);
            }
            // Convert BuiltinType to HirType for parameters
            let parameters: Vec<HirType> = func
                .get_language_param_types()
                .iter()
                .map(Self::builtin_type_to_hir_type)
                .collect();

            // Convert return type
            let return_type = {
                let ret = func.get_return_type();
                match ret {
                    BuiltinType::Void => None,
                    _ => Some(Self::builtin_type_to_hir_type(&ret)),
                }
            };

            // PLUGIN002: detect signature mismatch with an already-registered function.
            // When two plugins declare the same bridge name with different parameter
            // counts, the second registration would silently shadow the first. Emit an
            // error instead so the developer can reconcile the conflict.
            if let Some(existing_id) = self.symbol_table.lookup_symbol(&func.name) {
                if let Some(existing_sym) = self.symbol_table.get_symbol(existing_id) {
                    if let SymbolKind::Function {
                        parameters: ref existing_params,
                        ..
                    } = existing_sym.kind
                    {
                        if existing_params.len() != parameters.len() {
                            self.errors.push(CompilerError::Validation {
                                context: Box::new(
                                    crate::error::ErrorContext::new(
                                        format!(
                                            "PLUGIN002: Bridge function '{}' is declared with {} parameter(s) \
                                             in plugin.toml but a conflicting declaration with {} parameter(s) \
                                             is already registered. Reconcile the signatures.",
                                            func.name,
                                            parameters.len(),
                                            existing_params.len()
                                        ),
                                        Some(format!(
                                            "Check all plugin.toml [bridge] sections that declare '{}'",
                                            func.name
                                        )),
                                        crate::error::ErrorType::Validation,
                                        None,
                                    )
                                    .with_error_code("PLUGIN002"),
                                ),
                            });
                            continue;
                        }
                    }
                }
            }

            tracing::debug!(
                name = %func.name,
                params = ?parameters,
                returns = ?return_type,
                "Registering plugin bridge function in resolver"
            );

            self.register_builtin_fn(
                &func.name,
                parameters,
                return_type,
                builtin_location.clone(),
            );
        }
    }

    /// Synthesize a `BridgeFunction` from an entry in the embedded
    /// `foundation/spec/platform/function-registry.toml`. Returns
    /// `None` when the registry cannot be loaded or the name is unknown.
    ///
    /// Accepts either the canonical bridge name (`_dev_snapshot`) or a
    /// declared alias (`dev.snapshot`); in both cases the synthesized
    /// BridgeFunction carries the canonical name so the on-demand
    /// registration writes the bridge symbol under its real WASM import name.
    fn bridge_from_registry(name: &str) -> Option<crate::plugins::BridgeFunction> {
        let idx = crate::plugins::registry_loader::RegistryIndex::load().ok()?;
        let reg_fn = idx.lookup(name)?;
        Some(crate::plugins::BridgeFunction {
            name: reg_fn.name.clone(),
            params: reg_fn.params.clone(),
            returns: reg_fn.returns.clone(),
            module: if reg_fn.module.is_empty() {
                "env".to_string()
            } else {
                reg_fn.module.clone()
            },
            description: reg_fn.description.clone(),
            // Registry convention: `"string"` params expand to (ptr, len) at
            // the WASM level. Matches the shape used by `check_bridge` in
            // registry_loader.rs when comparing plugin declarations.
            expand_strings: true,
            hosts: if reg_fn.hosts.is_empty() {
                None
            } else {
                Some(reg_fn.hosts.clone())
            },
            ..Default::default()
        })
    }

    /// Direct-call fallback for the resolver's SEM007 path. When a bare
    /// `_bridge_name()` call misses in the symbol table, consult the
    /// embedded registry and register the bridge on demand so codegen emits
    /// the WASM import. Returns the newly registered SymbolId, or `None`
    /// when the name is not in the registry.
    ///
    /// Only widens resolution — unknown `_foo()` still falls through to
    /// SEM007. Restricted to `_`-prefixed names to avoid quietly resolving
    /// user identifiers that happen to collide with a registry alias.
    ///
    /// Registers into the GLOBAL scope regardless of the current scope at
    /// the call site: bridge symbols must be reachable from every function
    /// body, and the type inference initializer walks the global scope's
    /// symbol chain to seed the type environment
    /// (typechecker/type_inference.rs `initialize_builtins`).
    fn try_register_bridge_from_registry(&mut self, name: &str) -> Option<SymbolId> {
        if !name.starts_with('_') {
            return None;
        }
        let bf = Self::bridge_from_registry(name)?;
        let saved_scope = self.symbol_table.current_scope_id();
        self.symbol_table.enter_scope(ScopeId(0));
        self.register_plugin_bridge_functions(std::slice::from_ref(&bf));
        self.symbol_table.enter_scope(saved_scope);
        self.symbol_table.lookup_symbol(&bf.name)
    }

    /// Convert BuiltinType to HirType
    fn builtin_type_to_hir_type(bt: &crate::builtins::registry::BuiltinType) -> HirType {
        use crate::builtins::registry::BuiltinType;
        match bt {
            BuiltinType::Integer => HirType::Integer,
            BuiltinType::Number => HirType::Number,
            BuiltinType::String => HirType::String,
            BuiltinType::Bytes => HirType::Bytes,
            BuiltinType::Boolean => HirType::Boolean,
            BuiltinType::Void => HirType::Void,
            BuiltinType::List(inner) => {
                HirType::List(Box::new(Self::builtin_type_to_hir_type(inner)))
            }
            BuiltinType::Matrix(inner) => {
                HirType::Matrix(Box::new(Self::builtin_type_to_hir_type(inner)))
            }
            BuiltinType::Pairs(k, v) => HirType::Pairs(
                Box::new(Self::builtin_type_to_hir_type(k)),
                Box::new(Self::builtin_type_to_hir_type(v)),
            ),
            BuiltinType::Any => HirType::Any, // Any type for dynamic/JSON values
            BuiltinType::Handler => HirType::Handler,
        }
    }

    /// Parse a type string from plugin.toml into a `HirType`.
    fn parse_bridge_hir_type(s: &str) -> HirType {
        match s.to_lowercase().as_str() {
            "string" => HirType::String,
            "bytes" => HirType::Bytes,
            "integer" | "int" | "i32" | "i64" => HirType::Integer,
            "number" | "float" | "f64" | "f32" => HirType::Number,
            "boolean" | "bool" => HirType::Boolean,
            "void" | "()" => HirType::Void,
            "any" => HirType::Any,
            _ => HirType::Any,
        }
    }

    /// Full-fat resolver entry point: bridge aliases + language function defs +
    /// language-name → plugin-emitted-helper aliases (Plugin Contracts:
    /// `maps_to_helper` field). Closes FRAME-AUTH-JWT-HELPERS-UNREACHABLE — the
    /// helper name (e.g. `jwt_sign`) is already registered via
    /// `hir.functions`; this adds the language-facing name (e.g. `auth.jwt.sign`)
    /// as an alias so both call sites resolve.
    pub fn resolve_with_bridge_aliases_fn_defs_and_helpers(
        hir: crate::hir::HirProgram,
        bridge_functions: &[crate::plugins::BridgeFunction],
        language_to_bridge: &std::collections::HashMap<String, String>,
        language_fn_defs: std::collections::HashMap<
            String,
            crate::plugins::plugin_abi::PluginFunctionDef,
        >,
        language_to_helper: std::collections::HashMap<String, String>,
        language_helper_owners: std::collections::HashMap<String, String>,
    ) -> Result<ResolutionResult, Vec<CompilerError>> {
        let mut resolver = Self::new();
        resolver.pending_language_helper_owners = language_helper_owners;
        resolver.pending_bridge_functions = bridge_functions.to_vec();
        resolver.pending_language_aliases = language_to_bridge.clone();
        resolver.pending_language_helper_aliases = language_to_helper;
        resolver.pending_language_fn_defs = language_fn_defs;

        // Every error recorded while resolving fails the resolution, also
        // when the pass itself ran to the end: an error inside an `always:`
        // invariant or a watch target must not compile into a program that
        // silently lacks the invariant.
        match resolver.resolve_program(hir) {
            Ok(resolved_hir) if resolver.errors.is_empty() => Ok(ResolutionResult { resolved_hir }),
            _ => Err(resolver.errors),
        }
    }
}

impl Default for NameResolver {
    fn default() -> Self {
        Self::new()
    }
}

/// A type as written in source, for comparing and naming method signatures
/// (`HirType::Named` carries the location of each mention).
fn hir_type_text(hir_type: &crate::hir::HirType) -> String {
    use crate::hir::HirType;
    match hir_type {
        HirType::Integer => "integer".to_string(),
        HirType::Number => "number".to_string(),
        HirType::String => "string".to_string(),
        HirType::Bytes => "bytes".to_string(),
        HirType::Boolean => "boolean".to_string(),
        HirType::Void => "void".to_string(),
        HirType::Integer8 => "integer:8".to_string(),
        HirType::Integer8u => "integer:8u".to_string(),
        HirType::Integer16 => "integer:16".to_string(),
        HirType::Integer16u => "integer:16u".to_string(),
        HirType::Integer32 => "integer:32".to_string(),
        HirType::Integer32u => "integer:32u".to_string(),
        HirType::Integer64 => "integer:64".to_string(),
        HirType::Integer64u => "integer:64u".to_string(),
        HirType::Number32 => "number:32".to_string(),
        HirType::Number64 => "number:64".to_string(),
        HirType::List(inner) => format!("list<{}>", hir_type_text(inner)),
        HirType::Matrix(inner) => format!("matrix<{}>", hir_type_text(inner)),
        HirType::Pairs(key, value) => {
            format!("pairs<{}, {}>", hir_type_text(key), hir_type_text(value))
        }
        HirType::Named { name, .. } => name.clone(),
        HirType::Inferred { id, .. } => format!("<inferred {}>", id),
        HirType::Any => "any".to_string(),
        HirType::Handler => "handler".to_string(),
        HirType::Optional(inner) => format!("{}?", hir_type_text(inner)),
    }
}

#[cfg(test)]
mod scope_tests {
    use super::*;

    fn loc() -> SourceLocation {
        SourceLocation {
            line: 1,
            column: 1,
            file: "<test>".to_string(),
            byte_start: None,
            byte_end: None,
        }
    }

    fn empty_block() -> HirBlock {
        HirBlock {
            statements: vec![],
            location: loc(),
        }
    }

    /// Build a minimal HirProgram with one screen block containing a state variable,
    /// and a start function that tries to reference that state variable.
    /// Resolution should fail with SCOPE005.
    fn make_scope005_program(access_in_start: bool) -> HirProgram {
        let screen_state = HirStateBlock {
            declarations: vec![HirStateDeclaration {
                name: "homeCount".to_string(),
                state_type: HirType::Integer,
                initializer: HirExpression::Literal {
                    value: crate::ast::Value::Integer(0),
                    location: loc(),
                },
                is_private: false,
                list_behavior: crate::ast::ListBehavior::Default,
                location: loc(),
            }],
            computed: vec![],
            rules: vec![],
            scope: HirStateScope::Screen,
            location: loc(),
        };

        let screen = HirScreenBlock {
            name: "Home".to_string(),
            state: Some(screen_state),
            watch_blocks: vec![],
            location: loc(),
        };

        // The start function body: if access_in_start is true, it references homeCount.
        let start_body = if access_in_start {
            HirBlock {
                statements: vec![HirStatement::VariableDeclaration {
                    name: "x".to_string(),
                    var_type: HirType::Integer,
                    initializer: Some(HirExpression::Variable {
                        name: "homeCount".to_string(),
                        location: loc(),
                    }),
                    is_mutable: true,
                    location: loc(),
                }],
                location: loc(),
            }
        } else {
            empty_block()
        };

        HirProgram {
            strip_checks: false,
            functions: vec![],
            classes: vec![],
            start_function: Some(HirFunction {
                name: "start".to_string(),
                parameters: vec![],
                return_type: None,
                body: start_body,
                is_start: true,
                is_private: false,
                owner_screen: None,
                location: loc(),
            }),
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![screen],
            location: loc(),
        }
    }

    #[test]
    fn scope005_rejects_screen_state_access_from_start() {
        let hir = make_scope005_program(true);
        let result = NameResolver::resolve(hir);
        assert!(
            result.is_err(),
            "Expected SCOPE005 error but resolution succeeded"
        );
        let errors = result.unwrap_err();
        let has_scope005 = errors.iter().any(|e| {
            e.message().contains("homeCount")
                && (e.message().contains("local to screen") || e.message().contains("Home"))
        });
        assert!(has_scope005, "Expected SCOPE005 message, got: {:?}", errors);
    }

    #[test]
    fn scope005_allows_empty_start_with_screen_state() {
        let hir = make_scope005_program(false);
        let result = NameResolver::resolve(hir);
        assert!(
            result.is_ok(),
            "Unexpected errors: {:?}",
            result.unwrap_err()
        );
    }

    /// FRAME-AUTH-JWT-HELPERS-UNREACHABLE regression: when a plugin declares a
    /// language function like `auth.jwt.sign` that maps to a plugin-emitted
    /// helper `jwt_sign` (added to `hir.functions` during framework-block
    /// expansion), the resolver must register the language-facing name as an
    /// alias with the same signature so `auth.jwt.sign(claims)` resolves.
    #[test]
    fn maps_to_helper_registers_language_alias_for_plugin_helper() {
        let helper_fn = HirFunction {
            name: "jwt_sign".to_string(),
            parameters: vec![crate::hir::HirParameter {
                name: "claims".to_string(),
                param_type: HirType::String,
                default_value: None,
                list_behavior: crate::ast::ListBehavior::Default,
                location: loc(),
            }],
            return_type: Some(HirType::String),
            body: empty_block(),
            is_start: false,
            is_private: false,
            owner_screen: None,
            location: loc(),
        };

        let hir = HirProgram {
            strip_checks: false,
            functions: vec![helper_fn],
            classes: vec![],
            start_function: Some(HirFunction {
                name: "start".to_string(),
                parameters: vec![],
                return_type: None,
                body: empty_block(),
                is_start: true,
                is_private: false,
                owner_screen: None,
                location: loc(),
            }),
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: loc(),
        };

        let mut helper_map = std::collections::HashMap::new();
        helper_map.insert("auth.jwt.sign".to_string(), "jwt_sign".to_string());

        let result = NameResolver::resolve_with_bridge_aliases_fn_defs_and_helpers(
            hir,
            &[],
            &std::collections::HashMap::new(),
            std::collections::HashMap::new(),
            helper_map,
            std::collections::HashMap::new(),
        );
        assert!(
            result.is_ok(),
            "Resolution failed: {:?}",
            result.err().unwrap()
        );
        let resolved = result.unwrap().resolved_hir;

        // Both names must resolve — the raw helper (registered via hir.functions)
        // and the language-facing alias (registered by
        // register_language_helper_aliases).
        assert!(
            resolved.symbol_table.lookup_symbol("jwt_sign").is_some(),
            "jwt_sign should be in symbol table (registered via hir.functions)"
        );
        assert!(
            resolved
                .symbol_table
                .lookup_symbol("auth.jwt.sign")
                .is_some(),
            "auth.jwt.sign alias should be in symbol table (registered via maps_to_helper)"
        );
        // The `auth` namespace should also be registered so parser splits work.
        assert!(
            resolved.symbol_table.lookup_symbol("auth").is_some(),
            "auth namespace should be registered when a language-helper alias uses dot notation"
        );
    }

    /// Missing helper (e.g. wrong build variant) must not error the resolver —
    /// the entry silently drops, matching the LSP-only fallback for
    /// unresolved language function names.
    #[test]
    fn maps_to_helper_missing_helper_silently_drops() {
        let hir = HirProgram {
            strip_checks: false,
            functions: vec![],
            classes: vec![],
            start_function: Some(HirFunction {
                name: "start".to_string(),
                parameters: vec![],
                return_type: None,
                body: empty_block(),
                is_start: true,
                is_private: false,
                owner_screen: None,
                location: loc(),
            }),
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: loc(),
        };

        let mut helper_map = std::collections::HashMap::new();
        helper_map.insert("auth.jwt.sign".to_string(), "jwt_sign".to_string());

        let result = NameResolver::resolve_with_bridge_aliases_fn_defs_and_helpers(
            hir,
            &[],
            &std::collections::HashMap::new(),
            std::collections::HashMap::new(),
            helper_map,
            std::collections::HashMap::new(),
        );
        assert!(
            result.is_ok(),
            "Resolver should not error on missing helper"
        );
        let resolved = result.unwrap().resolved_hir;
        assert!(
            resolved
                .symbol_table
                .lookup_symbol("auth.jwt.sign")
                .is_none(),
            "alias should not be registered when helper is missing"
        );
        // The type checker reports a call to it as PLUGIN019 (compiler-old #140).
        assert_eq!(
            resolved
                .symbol_table
                .unemitted_plugin_helpers
                .get("auth.jwt.sign")
                .map(|(helper, _)| helper.as_str()),
            Some("jwt_sign")
        );
    }
}
