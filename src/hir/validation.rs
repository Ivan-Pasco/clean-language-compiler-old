//! HIR Validation - Semantic consistency validation for HIR
//!
//! This module validates the HIR for semantic consistency without performing type checking.
//! Type checking is handled in Stage 5. This validation ensures:
//! - All referenced symbols are defined
//! - Control flow is valid (returns in functions, etc.)
//! - Method/field access is structurally valid
//! - Constructor calls are valid
//! - Inheritance relationships are valid

use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::hir::*;
use std::collections::{HashMap, HashSet};

/// HIR validation context that tracks defined symbols
#[derive(Debug)]
pub struct ValidationContext {
    /// Functions available in the current scope
    pub functions: HashMap<String, HirFunction>,

    /// Classes available in the current scope
    pub classes: HashMap<String, HirClass>,

    /// Names of capabilities (`can Name:`) declared in the program.
    /// Used by `validate_type` so that capability names are accepted as valid
    /// types anywhere a named type is expected (parameters, return types,
    /// variable declarations, generic type args).
    /// See Clean Language Specification §Capabilities.
    pub capabilities: HashSet<String>,

    /// Method names of each capability, so a class's own methods include the
    /// ones its capabilities give it.
    pub capability_methods: HashMap<String, Vec<String>>,

    /// Variables in the current scope stack
    pub variables: Vec<HashMap<String, HirType>>,

    /// Current class being validated (for 'this' references)
    pub current_class: Option<String>,

    /// Current function return type (for return validation)
    pub current_return_type: Option<HirType>,

    /// The type parameters of the function being validated
    /// (functions.md "Generic Functions"): the one-letter type names its
    /// parameter types use.
    pub type_params: Vec<String>,

    /// Plugin-registered namespace prefixes (e.g. "req", "db") derived from
    /// external functions whose names contain a dot (e.g. "req.query").
    /// These are valid as method-call receivers without being declared variables.
    pub plugin_namespaces: HashSet<String>,

    /// Set to `true` while validating a function that is a request handler.
    /// Request handlers are identified by: a parameter named `req` or `request`,
    /// a parameter whose type is named `Request`, a function whose name starts
    /// with `__route_handler_` (the compiler-generated route handler prefix), or
    /// a function a plugin's handler-registering bridge names (see
    /// `handler_bridges`).
    /// Any use of request-context builtins (req.*, session.*, res.*) outside a
    /// request handler triggers CONC002.
    pub inside_request_handler: bool,

    /// Function names that are registered as request handlers by a call to a
    /// handler-registering bridge anywhere in the program. Populated in a pre-pass before validation
    /// so that both user-written and plugin-emitted handlers are recognised.
    pub plugin_registered_handlers: HashSet<String>,

    /// Plugin-declared bridges whose calls register a request handler at a
    /// specific argument position. Each `(bridge_name, handler_arg_index)`
    /// pair comes from a plugin.toml `[[bridge]]` entry with
    /// `registers_handler_at_arg = <n>`. Empty when no loaded plugin declares
    /// any. See
    /// [`HirValidator::validate_with_handler_bridges`].
    pub handler_bridges: Vec<(String, usize)>,

    /// `registered_literal` rules of the loaded plugins: the names a rule
    /// checks (language name and helper) with the rule (issue #135).
    pub literal_rules: Vec<(Vec<String>, crate::plugins::RegisteredLiteralRule)>,
    /// The literals each registering bridge was called with.
    registered_literals: HashMap<String, HashSet<String>>,
    /// Checked literal arguments: rule index, the literal, where.
    literal_uses: Vec<(usize, String, SourceLocation)>,

    /// Validation errors and warnings
    pub errors: Vec<CompilerError>,
    pub warnings: Vec<CompilerError>,

    /// Undefined-variable errors (SEM002) of the function being validated:
    /// the name and the index of its error. A later declaration of the name
    /// turns the error into SCOPE001 (used before its declaration).
    pub undefined_uses: Vec<(String, usize)>,

    /// Loops around the statement being validated in the current function:
    /// `break` / `continue` with none is SEM027, the same check code
    /// generation makes, so `cln check` reports it too.
    pub loop_depth: usize,

    /// Blocks open around the statement being validated (a function body
    /// is the first). More than `MAX_BLOCK_NESTING` nested blocks is SCOPE003.
    pub block_depth: usize,
}

/// The deepest block nesting a function may use (SCOPE003): a function
/// body holds at most this many blocks inside one another.
pub const MAX_BLOCK_NESTING: usize = 50;

impl Default for ValidationContext {
    fn default() -> Self {
        Self::new()
    }
}

impl ValidationContext {
    pub fn new() -> Self {
        Self {
            functions: HashMap::new(),
            classes: HashMap::new(),
            capabilities: HashSet::new(),
            capability_methods: HashMap::new(),
            variables: vec![HashMap::new()], // Global scope
            current_class: None,
            current_return_type: None,
            type_params: Vec::new(),
            plugin_namespaces: HashSet::new(),
            inside_request_handler: false,
            plugin_registered_handlers: HashSet::new(),
            handler_bridges: Vec::new(),
            literal_rules: Vec::new(),
            registered_literals: HashMap::new(),
            literal_uses: Vec::new(),
            errors: Vec::new(),
            undefined_uses: Vec::new(),
            loop_depth: 0,
            block_depth: 0,
            warnings: Vec::new(),
        }
    }

    /// Push a new variable scope
    pub fn push_scope(&mut self) {
        self.variables.push(HashMap::new());
    }

    /// Pop the current variable scope
    pub fn pop_scope(&mut self) {
        if self.variables.len() > 1 {
            self.variables.pop();
        }
    }

    /// Add a variable to the current scope
    pub fn declare_variable(&mut self, name: String, var_type: HirType) {
        if let Some(current_scope) = self.variables.last_mut() {
            current_scope.insert(name, var_type);
        }
    }

    /// Look up a variable in all scopes
    pub fn lookup_variable(&self, name: &str) -> Option<&HirType> {
        for scope in self.variables.iter().rev() {
            if let Some(var_type) = scope.get(name) {
                return Some(var_type);
            }
        }
        None
    }

    /// Determine whether `function` qualifies as a request handler for CONC002 purposes,
    /// using only the function's own signature and name.
    ///
    /// A function is a request handler when ANY of the following hold:
    /// - Its name starts with `__route_handler_` (compiler-generated route wrapper)
    /// - It has a parameter named exactly `req` or `request`
    /// - It has a parameter whose type is `HirType::Named { name: "Request", .. }`
    ///
    /// Note: this static form does NOT know about plugin-emitted `_http_route`
    /// registrations. Callers that have a `ValidationContext` should prefer
    /// [`Self::is_request_handler`] which also consults the plugin-registered set.
    pub fn function_is_request_handler(function: &HirFunction) -> bool {
        if function.name.starts_with("__route_handler_") {
            return true;
        }
        for param in &function.parameters {
            if param.name == "req" || param.name == "request" {
                return true;
            }
            if let HirType::Named { ref name, .. } = param.param_type {
                if name == "Request" {
                    return true;
                }
            }
        }
        false
    }

    /// Determine whether `function` qualifies as a request handler for CONC002 purposes,
    /// consulting both the function's own signature and the set of plugin-registered
    /// handlers collected in the pre-pass (`_http_route` third-arg).
    pub fn is_request_handler(&self, function: &HirFunction) -> bool {
        if Self::function_is_request_handler(function) {
            return true;
        }
        self.plugin_registered_handlers.contains(&function.name)
    }

    /// Add an error
    pub fn error(&mut self, message: &str, location: SourceLocation) {
        self.errors
            .push(CompilerError::validation_error(message, location));
    }

    /// Add an error with a spec error code (e.g. "FUNC006")
    pub fn error_with_code(&mut self, message: &str, location: SourceLocation, code: &str) {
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

    /// Add a warning
    pub fn warning(&mut self, message: &str, location: SourceLocation) {
        self.warnings
            .push(CompilerError::validation_warning(message, location));
    }

    /// Add a warning with a spec error code (e.g. "FUNC005")
    pub fn warning_with_code(&mut self, message: &str, location: SourceLocation, code: &str) {
        self.warnings.push(CompilerError::Validation {
            context: Box::new(
                crate::error::ErrorContext::new(
                    message,
                    None,
                    crate::error::ErrorType::Validation,
                    Some(location),
                )
                .with_severity(crate::error::ErrorSeverity::Warning)
                .with_error_code(code),
            ),
        });
    }
}

/// HIR Validator - performs semantic validation on HIR
pub struct HirValidator;

impl HirValidator {
    /// Validate a complete HIR program.
    ///
    /// No bridge registers request handlers. Use
    /// [`validate_with_handler_bridges`] when the plugin registry is
    /// available so every plugin declaring `registers_handler_at_arg` in
    /// plugin.toml is honored.
    ///
    /// On success returns the warnings found (FUNC005, ...);
    /// on failure returns the errors.
    pub fn validate(hir: &HirProgram) -> Result<Vec<CompilerError>, Vec<CompilerError>> {
        Self::validate_with_handler_bridges(hir, &[])
    }

    /// Same as [`validate`] but consults the list of handler-registering
    /// bridges the loaded plugins declare.
    ///
    /// `extra_handler_bridges` comes from
    /// `PluginRegistry::handler_registering_bridges()` — each entry is a
    /// `(bridge_name, handler_arg_index)` pair sourced from a plugin's
    /// `[[bridge]]` entry whose `registers_handler_at_arg = <n>` field is
    /// set. Any function name appearing at that argument position in a
    /// call to one of these bridges is registered as a request handler
    /// (CONC002 legitimate site), same as `_http_route(_, _, handler)`.
    ///
    /// Fixes ARCH-CONC002-HARDCODES-HTTP-ROUTE (dashboard fp 12ce9f522815).
    pub fn validate_with_handler_bridges(
        hir: &HirProgram,
        extra_handler_bridges: &[(String, usize)],
    ) -> Result<Vec<CompilerError>, Vec<CompilerError>> {
        Self::validate_with_plugin_rules(
            hir,
            extra_handler_bridges,
            &[],
            &HashSet::new(),
            &HashSet::new(),
        )
    }

    /// Same as [`validate_with_handler_bridges`], also given the plugins'
    /// `registered_literal` rules and the namespaces of the language names
    /// the plugins removed (`schedule` of `schedule.cron`): a call there is
    /// left to the resolver, which names the form to write.
    pub fn validate_with_plugin_rules(
        hir: &HirProgram,
        extra_handler_bridges: &[(String, usize)],
        literal_rules: &[(Vec<String>, crate::plugins::RegisteredLiteralRule)],
        removed_namespaces: &HashSet<String>,
        plugin_request_handlers: &HashSet<String>,
    ) -> Result<Vec<CompilerError>, Vec<CompilerError>> {
        let mut context = ValidationContext::new();
        context.handler_bridges = extra_handler_bridges.to_vec();
        // Functions a plugin emitted with the request-handler flag
        // (`_emit_function` flag 16, plugin-contract.md) are handlers too.
        context
            .plugin_registered_handlers
            .extend(plugin_request_handlers.iter().cloned());
        context
            .plugin_namespaces
            .extend(removed_namespaces.iter().cloned());
        context.literal_rules = literal_rules.to_vec();

        // Derive plugin-registered namespace prefixes from externals whose names
        // contain a dot (e.g. "req.query" → namespace "req", "db.query" → "db").
        // These must be accepted as valid method-call receivers without being
        // declared as local variables — the resolver wires them up in stage 4.
        for external in &hir.externals {
            if let Some(dot_pos) = external.name.find('.') {
                let ns = &external.name[..dot_pos];
                if !ns.is_empty() {
                    context.plugin_namespaces.insert(ns.to_string());
                }
            }
        }

        // First pass: collect all function and class definitions
        Self::collect_definitions(&mut context, hir);

        // Pre-pass for CONC002: walk every function body (plus start, screen
        // functions, class methods, and tests) looking for calls to the
        // handler-registering bridges the plugins declare
        // (`registers_handler_at_arg`). Any function named at the declared
        // argument is a plugin-registered request handler. This is how framework plugins
        // (frame.server, frame.pages, …) attach handlers at compile time;
        // without walking these calls, plugin-emitted handlers appear to the
        // validator as ordinary functions and every `req.*` call inside them
        // raises a spurious CONC002.
        Self::collect_plugin_registered_handlers(&mut context, hir);
        Self::check_registered_literals(&mut context);

        // Second pass: validate all constructs
        Self::validate_program(&mut context, hir);

        // Return errors if any, otherwise the warnings
        if context.errors.is_empty() {
            Ok(context.warnings)
        } else {
            Err(context.errors)
        }
    }

    /// Collect all top-level definitions (functions and classes)
    fn collect_definitions(context: &mut ValidationContext, hir: &HirProgram) {
        // Collect functions
        for function in &hir.functions {
            if context.functions.contains_key(&function.name) {
                // SEM003: symbol declared more than once in the same scope.
                context.error_with_code(
                    &format!("Function '{}' is already defined", function.name),
                    function.location.clone(),
                    "SEM003",
                );
            } else {
                context
                    .functions
                    .insert(function.name.clone(), function.clone());
            }
        }

        // Collect start function if present
        if let Some(start_func) = &hir.start_function {
            if context.functions.contains_key(&start_func.name) {
                // SEM003: `start` cannot share a name with an existing function.
                context.error_with_code(
                    &format!(
                        "Function '{}' conflicts with start function",
                        start_func.name
                    ),
                    start_func.location.clone(),
                    "SEM003",
                );
            } else {
                context
                    .functions
                    .insert(start_func.name.clone(), start_func.clone());
            }
        }

        // Collect classes
        for class in &hir.classes {
            if let Some(existing) = context.classes.get(&class.name) {
                let first_file = existing.location.file.clone();
                let this_file = class.location.file.clone();
                if !first_file.is_empty() && !this_file.is_empty() && first_file != this_file {
                    // IMPORT005: two files of the program declare the same
                    // class name (decision MOD-17).
                    context.error_with_code(
                        &format!(
                            "'{}' is declared in both '{}' and '{}'",
                            class.name, first_file, this_file
                        ),
                        class.location.clone(),
                        "IMPORT005",
                    );
                } else {
                    // SEM003: class declared more than once in one file.
                    context.error_with_code(
                        &format!("Class '{}' is already defined", class.name),
                        class.location.clone(),
                        "SEM003",
                    );
                }
            } else {
                context.classes.insert(class.name.clone(), class.clone());
            }
        }

        // Collect capability names so `validate_type` accepts them as valid
        // named types wherever a class name would be valid. Actual conformance
        // validation runs in the resolver (Stage 5, SEM011–SEM014); this only
        // teaches the HIR validator that `Draw` is a real type.
        for cap in &hir.capabilities {
            context.capabilities.insert(cap.name.clone());
            context.capability_methods.insert(
                cap.name.clone(),
                cap.methods.iter().map(|m| m.name.clone()).collect(),
            );
        }

        // Collect top-level state variables into global scope so expressions
        // referencing them do not produce spurious "Undefined variable" errors.
        // (SCOPE005 enforcement is handled later by the resolver.)
        if let Some(ref state_block) = hir.state {
            for decl in &state_block.declarations {
                context.declare_variable(decl.name.clone(), decl.state_type.clone());
            }
        }

        // Collect computed: state variables into global scope so `area = width * height`
        // computed declarations do not produce spurious "Undefined variable" errors.
        if let Some(ref state_block) = hir.state {
            for computed in &state_block.computed {
                context.declare_variable(computed.name.clone(), computed.computed_type.clone());
            }
        }

        // Collect screen-local state variables into global scope.
        // The validator cannot enforce SCOPE005 (that requires symbol table metadata);
        // we simply make the names known so the validator does not reject them.
        // The resolver will emit SCOPE005 when a screen-local variable is accessed
        // outside its owning screen.
        for screen in &hir.screen_blocks {
            // A screen is a namespace: its functions are called as `Screen.fn()`.
            context.plugin_namespaces.insert(screen.name.clone());
            if let Some(ref screen_state) = screen.state {
                for decl in &screen_state.declarations {
                    context.declare_variable(decl.name.clone(), decl.state_type.clone());
                }
                for computed in &screen_state.computed {
                    context.declare_variable(computed.name.clone(), computed.computed_type.clone());
                }
            }
        }

        // Register imported module names as valid namespaces so `MathUtils.square(5)`
        // is not rejected as "Undefined variable 'MathUtils'" before the resolver runs.
        // `import: Utils as U` is called through `U` (`U.square(5)`).
        for import in &hir.imports {
            if !import.module_name.is_empty() {
                context.plugin_namespaces.insert(import.module_name.clone());
            }
            if let (None, Some(alias)) = (&import.items, &import.alias) {
                context.plugin_namespaces.insert(alias.clone());
            }
        }
    }

    /// Walk every block in the program looking for calls to the declared
    /// handler-registering bridges, and add the function named at the
    /// declared argument to `context.plugin_registered_handlers`.
    ///
    /// That argument is expected to be either:
    /// - `HirExpression::Variable { name, .. }` — the typed-emission bridge form
    ///   (see `src/plugins/typed_emission/bridges.rs::_emit_route`), or
    /// - `HirExpression::Literal { value: Value::String(name), .. }` — the
    ///   textual-assembler form (see `src/plugins/builtin_assemblers.rs`).
    ///
    /// Anything else (dynamic dispatch, computed handler names) is not
    /// currently supported and simply won't be added — those handlers would
    /// need to declare a `req`/`request`/`Request` parameter to be recognised.
    fn collect_plugin_registered_handlers(context: &mut ValidationContext, hir: &HirProgram) {
        for function in &hir.functions {
            Self::scan_block_for_route_registrations(context, &function.body);
        }
        if let Some(start_func) = &hir.start_function {
            Self::scan_block_for_route_registrations(context, &start_func.body);
        }
        for class in &hir.classes {
            if let Some(constructor) = &class.constructor {
                Self::scan_block_for_route_registrations(context, &constructor.body);
            }
            for method in &class.methods {
                Self::scan_block_for_route_registrations(context, &method.body);
            }
        }
        for test in &hir.tests {
            Self::scan_block_for_route_registrations(context, &test.body);
        }
    }

    fn scan_block_for_route_registrations(context: &mut ValidationContext, block: &HirBlock) {
        for stmt in &block.statements {
            Self::scan_stmt_for_route_registrations(context, stmt);
        }
    }

    fn scan_stmt_for_route_registrations(context: &mut ValidationContext, stmt: &HirStatement) {
        match stmt {
            HirStatement::VariableDeclaration { initializer, .. } => {
                if let Some(expr) = initializer {
                    Self::scan_expr_for_route_registrations(context, expr);
                }
            }
            HirStatement::Assignment { value, .. } => {
                Self::scan_expr_for_route_registrations(context, value);
            }
            HirStatement::Expression { expression, .. } => {
                Self::scan_expr_for_route_registrations(context, expression);
            }
            HirStatement::Return { value, .. } => {
                if let Some(expr) = value {
                    Self::scan_expr_for_route_registrations(context, expr);
                }
            }
            HirStatement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                Self::scan_expr_for_route_registrations(context, condition);
                Self::scan_block_for_route_registrations(context, then_branch);
                if let Some(else_block) = else_branch {
                    Self::scan_block_for_route_registrations(context, else_block);
                }
            }
            HirStatement::For { iterable, body, .. } => {
                Self::scan_expr_for_route_registrations(context, iterable);
                Self::scan_block_for_route_registrations(context, body);
            }
            HirStatement::While {
                condition, body, ..
            } => {
                Self::scan_expr_for_route_registrations(context, condition);
                Self::scan_block_for_route_registrations(context, body);
            }
            HirStatement::Print { expression, .. } => {
                Self::scan_expr_for_route_registrations(context, expression);
            }
            HirStatement::LaterAssignment { expression, .. } => {
                Self::scan_expr_for_route_registrations(context, expression);
            }
            HirStatement::Background { expression, .. } => {
                Self::scan_expr_for_route_registrations(context, expression);
            }
            HirStatement::Require { condition, .. } => {
                Self::scan_expr_for_route_registrations(context, condition);
            }
            HirStatement::Ensure { condition, .. } => {
                Self::scan_expr_for_route_registrations(context, condition);
            }
            HirStatement::Break { .. } | HirStatement::Continue { .. } => {}
        }
    }

    /// The string literal an argument is, if it is one.
    fn string_literal(expr: &HirExpression) -> Option<&str> {
        match expr {
            HirExpression::Literal {
                value: crate::ast::Value::String(text),
                ..
            } => Some(text.as_str()),
            _ => None,
        }
    }

    /// Record the literals of `registered_literal` rules: a registering
    /// bridge call's name argument, and a checked call's literal argument.
    fn note_registered_literals(context: &mut ValidationContext, expr: &HirExpression) {
        if context.literal_rules.is_empty() {
            return;
        }
        let (arguments, location) = match expr {
            HirExpression::Call {
                arguments,
                location,
                ..
            }
            | HirExpression::NamespaceCall {
                arguments,
                location,
                ..
            }
            | HirExpression::StaticMethodCall {
                arguments,
                location,
                ..
            }
            | HirExpression::MethodCall {
                arguments,
                location,
                ..
            } => (arguments, location),
            _ => return,
        };
        let Some(name) = Self::called_name(expr) else {
            return;
        };
        for index in 0..context.literal_rules.len() {
            let (names, rule) = &context.literal_rules[index];
            if !rule.registered_by.is_empty() && name == rule.registered_by {
                if let Some(value) = arguments
                    .get(rule.registered_arg)
                    .and_then(Self::string_literal)
                {
                    context
                        .registered_literals
                        .entry(rule.registered_by.clone())
                        .or_default()
                        .insert(value.to_string());
                }
            }
            if names.contains(&name) {
                if let Some(value) = arguments.get(rule.arg).and_then(Self::string_literal) {
                    let location = arguments
                        .get(rule.arg)
                        .map(|a| a.location().clone())
                        .unwrap_or_else(|| location.clone());
                    context
                        .literal_uses
                        .push((index, value.to_string(), location));
                }
            }
        }
    }

    /// A checked literal no registering call registers is a compile error
    /// (decision JOB-10, issue #135).
    fn check_registered_literals(context: &mut ValidationContext) {
        let uses = std::mem::take(&mut context.literal_uses);
        for (index, value, location) in uses {
            let rule = &context.literal_rules[index].1;
            let registered = if value.is_empty() && rule.names_function {
                // `""` is "no handler" where a function takes one
                // (`ui.clipboardWrite(text, "", "")`).
                true
            } else if let Some(prefix) = &rule.prefix {
                value.starts_with(prefix.as_str())
            } else if rule.names_function {
                context.functions.contains_key(&value)
                    || context
                        .classes
                        .values()
                        .any(|c| c.methods.iter().any(|m| m.name == value))
            } else {
                context
                    .registered_literals
                    .get(&rule.registered_by)
                    .is_some_and(|values| values.contains(&value))
            };
            if !registered {
                let message = rule.message.replace("{value}", &value);
                context.errors.push(CompilerError::semantic_error_with_code(
                    message,
                    None,
                    Some(location),
                    "SEM002",
                ));
            }
        }
    }

    fn scan_expr_for_route_registrations(context: &mut ValidationContext, expr: &HirExpression) {
        Self::note_registered_literals(context, expr);
        match expr {
            HirExpression::Call {
                function,
                arguments,
                ..
            } => {
                // A bridge a loaded plugin declares with
                // `registers_handler_at_arg = <n>` registers the function
                // named at that argument as a request handler. Only the
                // plugins' declarations count (plugin-contract.md §3.6).
                let declared = context
                    .handler_bridges
                    .iter()
                    .find(|(bridge_name, _)| function == bridge_name)
                    .map(|(_, arg_index)| *arg_index);
                if let Some(name) = declared
                    .and_then(|index| arguments.get(index))
                    .and_then(Self::handler_name_from_expr)
                {
                    context.plugin_registered_handlers.insert(name);
                }
                for arg in arguments {
                    Self::scan_expr_for_route_registrations(context, arg);
                }
            }
            HirExpression::BinaryOp { left, right, .. } => {
                Self::scan_expr_for_route_registrations(context, left);
                Self::scan_expr_for_route_registrations(context, right);
            }
            HirExpression::UnaryOp { operand, .. } => {
                Self::scan_expr_for_route_registrations(context, operand);
            }
            HirExpression::MethodCall {
                receiver,
                arguments,
                ..
            } => {
                Self::scan_expr_for_route_registrations(context, receiver);
                for arg in arguments {
                    Self::scan_expr_for_route_registrations(context, arg);
                }
            }
            HirExpression::FieldAccess { object, .. } => {
                Self::scan_expr_for_route_registrations(context, object);
            }
            HirExpression::Index { array, index, .. } => {
                Self::scan_expr_for_route_registrations(context, array);
                Self::scan_expr_for_route_registrations(context, index);
            }
            HirExpression::Array { elements, .. } => {
                for el in elements {
                    Self::scan_expr_for_route_registrations(context, el);
                }
            }
            HirExpression::Constructor { arguments, .. } => {
                for arg in arguments {
                    Self::scan_expr_for_route_registrations(context, arg);
                }
            }
            HirExpression::Cast { expression, .. } => {
                Self::scan_expr_for_route_registrations(context, expression);
            }
            HirExpression::NamespaceCall { arguments, .. } => {
                for arg in arguments {
                    Self::scan_expr_for_route_registrations(context, arg);
                }
            }
            HirExpression::StaticMethodCall { arguments, .. } => {
                for arg in arguments {
                    Self::scan_expr_for_route_registrations(context, arg);
                }
            }
            HirExpression::OnError {
                expression,
                fallback,
                ..
            } => {
                Self::scan_expr_for_route_registrations(context, expression);
                Self::scan_expr_for_route_registrations(context, fallback);
            }
            HirExpression::Conditional {
                condition,
                then_expr,
                else_expr,
                ..
            } => {
                Self::scan_expr_for_route_registrations(context, condition);
                Self::scan_expr_for_route_registrations(context, then_expr);
                Self::scan_expr_for_route_registrations(context, else_expr);
            }
            HirExpression::BaseCall { arguments, .. } => {
                for arg in arguments {
                    Self::scan_expr_for_route_registrations(context, arg);
                }
            }
            HirExpression::Range {
                start, end, step, ..
            } => {
                Self::scan_expr_for_route_registrations(context, start);
                Self::scan_expr_for_route_registrations(context, end);
                if let Some(step_expr) = step {
                    Self::scan_expr_for_route_registrations(context, step_expr);
                }
            }
            HirExpression::ObjectLiteral { fields, .. } => {
                for (_, value_expr) in fields {
                    Self::scan_expr_for_route_registrations(context, value_expr);
                }
            }
            HirExpression::Literal { .. } | HirExpression::Variable { .. } => {}
        }
    }

    /// Extract a handler function name from the third argument of an
    /// `_http_route(...)` call. Supports the variable form (typed-emission) and
    /// the string-literal form (textual assemblers).
    fn handler_name_from_expr(expr: &HirExpression) -> Option<String> {
        match expr {
            HirExpression::Variable { name, .. } => Some(name.clone()),
            HirExpression::Literal {
                value: Value::String(s),
                ..
            } => Some(s.clone()),
            _ => None,
        }
    }

    /// Validate the entire program structure
    fn validate_program(context: &mut ValidationContext, hir: &HirProgram) {
        // Validate imports (basic structure check)
        for import in &hir.imports {
            Self::validate_import(context, import);
        }

        // Validate all functions
        for function in &hir.functions {
            Self::validate_function(context, function);
        }

        // Validate start function
        if let Some(start_func) = &hir.start_function {
            Self::validate_start_function(context, start_func);
        }

        // Validate all classes
        for class in &hir.classes {
            Self::validate_class(context, class);
        }

        // Validate tests
        for test in &hir.tests {
            Self::validate_test(context, test);
        }
    }

    /// Validate an import statement
    fn validate_import(context: &mut ValidationContext, import: &HirImport) {
        // Basic validation - ensure module name is not empty
        if import.module_name.is_empty() {
            context.error_with_code(
                "Import module name cannot be empty",
                import.location.clone(),
                "SYN005",
            );
        }

        // Validate specific items if present
        if let Some(items) = &import.items {
            if items.is_empty() {
                context.warning(
                    "Empty import list - consider importing entire module",
                    import.location.clone(),
                );
            }

            // Check for duplicates
            let mut seen = HashSet::new();
            for item in items {
                if !seen.insert(item) {
                    context.error_with_code(
                        &format!("Duplicate import item '{}'", item),
                        import.location.clone(),
                        "IMPORT004",
                    );
                }
            }
        }
    }

    /// FUNC001: a removed `db.*` function form written in user code
    /// (data.md §3.7, decisions DAT-26, DAT-27, DAT-36). Each names the
    /// block or query to write. The code frame.data generates calls the
    /// `_db_*` bridges, never these names. `cln migrate` rewrites them on
    /// the text (rule data-model), so it reads the old program unchanged.
    fn check_removed_db_form(context: &mut ValidationContext, expression: &HirExpression) {
        let location = match expression {
            HirExpression::Call { location, .. }
            | HirExpression::NamespaceCall { location, .. }
            | HirExpression::StaticMethodCall { location, .. }
            | HirExpression::MethodCall { location, .. } => location,
            _ => return,
        };
        let Some(name) = Self::called_name(expression) else {
            return;
        };
        let Some((message, help)) = removed_db_form(&name) else {
            return;
        };
        if crate::migrate::collector::active()
            || !crate::ast::is_user_source_location(location)
            || context.lookup_variable("db").is_some()
        {
            return;
        }
        context.errors.push(CompilerError::semantic_error_with_code(
            message,
            Some(help.to_string()),
            Some(location.clone()),
            "FUNC001",
        ));
    }

    /// The name of the function a call expression calls, as the plugin
    /// maps it (`storage.write`).
    fn called_name(expression: &HirExpression) -> Option<String> {
        match expression {
            HirExpression::Call { function, .. } => Some(function.clone()),
            HirExpression::NamespaceCall {
                namespace,
                function,
                ..
            } => Some(format!("{namespace}.{function}")),
            HirExpression::StaticMethodCall {
                class_name, method, ..
            } => Some(format!("{class_name}.{method}")),
            HirExpression::MethodCall {
                receiver, method, ..
            } => match receiver.as_ref() {
                HirExpression::Variable { name, .. } => Some(format!("{name}.{method}")),
                _ => None,
            },
            _ => None,
        }
    }

    /// Validate a function
    fn validate_function(context: &mut ValidationContext, function: &HirFunction) {
        context.undefined_uses.clear();
        context.loop_depth = 0;
        // Set return type context
        let old_return_type = context.current_return_type.clone();
        context.current_return_type = function.return_type.clone();

        // CONC002: track whether we are inside a request handler so that uses of
        // request-context builtins (req.*, session.*, res.*) are only allowed in
        // handler bodies.
        let old_inside_handler = context.inside_request_handler;
        if context.is_request_handler(function) {
            context.inside_request_handler = true;
        }

        // Create new scope for function parameters and body
        context.push_scope();

        Self::check_default_order(context, &function.parameters);
        let old_type_params = std::mem::take(&mut context.type_params);
        Self::enter_type_parameters(
            context,
            &function.parameters,
            function.return_type.as_ref(),
            &function.location,
        );
        // compiler-old #157: the return type names a type that exists.
        if let Some(return_type) = &function.return_type {
            Self::validate_type(context, return_type, &function.location);
        }
        // Add parameters to scope
        for param in &function.parameters {
            Self::validate_parameter(context, param);
            context.declare_variable(param.name.clone(), param.param_type.clone());
        }

        // Validate function body. Missing-return analysis (FUNC004) is done
        // by the type checker on the typed body.
        Self::validate_block(context, &function.body);

        // Restore context
        context.pop_scope();
        context.current_return_type = old_return_type;
        context.inside_request_handler = old_inside_handler;
        context.type_params = old_type_params;
    }

    /// The type parameters of a function: the one-letter type
    /// names of its parameter types (functions.md "Generic Functions",
    /// decision FUN-03). One that appears only in the return type has
    /// nothing to take its type from: SEM007.
    fn enter_type_parameters(
        context: &mut ValidationContext,
        parameters: &[HirParameter],
        return_type: Option<&HirType>,
        location: &SourceLocation,
    ) {
        let mut names = Vec::new();
        for param in parameters {
            param.param_type.collect_type_parameters(&mut names);
        }
        if let Some(return_type) = return_type {
            let mut returned = Vec::new();
            return_type.collect_type_parameters(&mut returned);
            for name in returned {
                if !names.contains(&name) && !context.classes.contains_key(&name) {
                    context.error_with_code(
                        &format!("type parameter `{name}` has no parameter to take its type from"),
                        location.clone(),
                        "SEM007",
                    );
                    // Reported once: the return type is not also SEM009.
                    names.push(name);
                }
            }
        }
        context.type_params = names;
    }

    /// Validate the start function
    fn validate_start_function(context: &mut ValidationContext, function: &HirFunction) {
        context.undefined_uses.clear();
        context.loop_depth = 0;
        // Start function must have no parameters
        if !function.parameters.is_empty() {
            context.error_with_code(
                "Start function cannot have parameters",
                function.location.clone(),
                "FUNC006",
            );
        }

        // Validate the body
        let old_return_type = context.current_return_type.clone();
        context.current_return_type = Some(HirType::Void);
        context.push_scope();

        Self::validate_block(context, &function.body);

        context.pop_scope();
        context.current_return_type = old_return_type;
    }

    /// Validate a class
    fn validate_class(context: &mut ValidationContext, class: &HirClass) {
        let old_class = context.current_class.clone();
        context.current_class = Some(class.name.clone());

        // SEM025 (CLS-04): a one-letter type name is a type parameter, so a
        // class name has at least two characters.
        if class.name.chars().count() == 1 {
            context.error_with_code(
                &format!(
                    "class name `{}` is one letter; a one-letter type name is a type parameter: class names have at least two characters",
                    class.name
                ),
                class.location.clone(),
                "SEM025",
            );
        }

        // Validate parent class exists if specified
        if let Some(parent_name) = &class.parent {
            if !context.classes.contains_key(parent_name) {
                // CLASS001: parent class not found
                context.error_with_code(
                    &format!("Parent class '{}' is not defined", parent_name),
                    class.location.clone(),
                    "CLASS001",
                );
            }

            // SEM008: direct or indirect circular inheritance.
            if Self::has_circular_inheritance(&context.classes, &class.name, parent_name) {
                context.error_with_code(
                    &format!("Circular inheritance detected for class '{}'", class.name),
                    class.location.clone(),
                    "SEM008",
                );
            }
        }

        // Validate fields
        let mut field_names = HashSet::new();
        for field in &class.fields {
            if !field_names.insert(&field.name) {
                // CLASS002: duplicate field in class
                context.error_with_code(
                    &format!("Duplicate field '{}' in class '{}'", field.name, class.name),
                    field.location.clone(),
                    "CLASS002",
                );
            }

            Self::validate_field(context, field);
        }

        // CLASS008: a parameter must not take the name of a field of the
        // class (inherited ones included), except in a constructor without
        // a body, whose parameters name the fields they set.
        let all_fields = Self::field_names_with_inherited(&context.classes, class);
        // Parameters carry no position of their own: report at the
        // constructor or method.
        let mut shadowing = Vec::new();
        if let Some(constructor) = class.constructor.as_ref().filter(|c| !c.stores_parameters) {
            shadowing.extend(
                constructor
                    .parameters
                    .iter()
                    .map(|p| ("constructor", p, &constructor.location)),
            );
        }
        for method in &class.methods {
            shadowing.extend(
                method
                    .parameters
                    .iter()
                    .map(|p| (method.name.as_str(), p, &method.location)),
            );
        }
        for (owner, param, location) in shadowing {
            if all_fields.contains(&param.name) {
                context.error_with_code(
                    &format!(
                        "Parameter '{}' of '{}' has the name of a field of class '{}'",
                        param.name, owner, class.name
                    ),
                    location.clone(),
                    "CLASS008",
                );
            }
        }

        // Validate constructor
        // Every class has a constructor, its own or the automatic one, also
        // when its parent is in another file (decision 2.10): the old
        // CLASS004 warning is retired.
        if let Some(constructor) = &class.constructor {
            Self::validate_constructor(context, constructor, &class.name);
        }

        // CLASS003 (CLS-15): a field and a method may not share a name; a
        // plain name inside the class means one thing.
        let field_names = Self::field_names_with_inherited(&context.classes, class);
        let mut reported_shared = HashSet::new();
        for method in &class.methods {
            if field_names.contains(&method.name) && reported_shared.insert(method.name.clone()) {
                context.error_with_code(
                    &format!(
                        "'{}' in class '{}' names both a field and a method: give one of them another name",
                        method.name, class.name
                    ),
                    method.location.clone(),
                    "CLASS003",
                );
            }
        }

        // SEM006 (STM-09, decision 1.9): a `toString()` override replaces a
        // built-in method any code can call, so it is public too.
        for method in &class.methods {
            if method.name == "toString" && method.parameters.is_empty() && method.is_private {
                context.error_with_code(
                    &format!(
                        "Method 'toString' of class '{}' overrides the built-in public `toString()` but is private: add it under `public:` in the `functions:` block",
                        class.name
                    ),
                    method.location.clone(),
                    "CLASS013",
                );
            }
        }

        // Validate methods
        let mut method_names = HashSet::new();
        for method in &class.methods {
            if !method_names.insert(&method.name) {
                // CLASS003: duplicate method in class
                context.error_with_code(
                    &format!(
                        "Duplicate method '{}' in class '{}'",
                        method.name, class.name
                    ),
                    method.location.clone(),
                    "CLASS003",
                );
            }

            Self::validate_method(context, method);
        }

        context.current_class = old_class;
    }

    /// The field names of `class` and of every class it inherits from.
    fn field_names_with_inherited(
        classes: &HashMap<String, HirClass>,
        class: &HirClass,
    ) -> HashSet<String> {
        let mut names: HashSet<String> = class.fields.iter().map(|f| f.name.clone()).collect();
        let mut visited: HashSet<&str> = HashSet::from([class.name.as_str()]);
        let mut parent = class.parent.as_deref();
        while let Some(parent_name) = parent {
            if !visited.insert(parent_name) {
                break;
            }
            let Some(parent_class) = classes.get(parent_name) else {
                break;
            };
            names.extend(parent_class.fields.iter().map(|f| f.name.clone()));
            parent = parent_class.parent.as_deref();
        }
        names
    }

    /// True when following the parent chain from `start_class`'s parent never
    /// ends: it reaches `start_class` again or enters a cycle further up
    /// (A is B, B is C, C is B). Each class is visited at most once, so the
    /// walk terminates on any input.
    fn has_circular_inheritance(
        classes: &HashMap<String, HirClass>,
        start_class: &str,
        parent: &str,
    ) -> bool {
        let mut visited: HashSet<&str> = HashSet::from([start_class]);
        let mut current = parent;
        loop {
            if !visited.insert(current) {
                return true;
            }
            match classes.get(current).and_then(|c| c.parent.as_deref()) {
                Some(next) => current = next,
                None => return false,
            }
        }
    }

    /// Validate a field
    fn validate_field(context: &mut ValidationContext, field: &HirField) {
        Self::validate_type(context, &field.field_type, &field.location);

        if let Some(initializer) = &field.initializer {
            Self::validate_expression(context, initializer);
        }
    }

    /// Validate a constructor
    fn validate_constructor(
        context: &mut ValidationContext,
        constructor: &HirConstructor,
        _class_name: &str,
    ) {
        context.push_scope();

        // `this` is available inside constructors for field assignments.
        context.declare_variable("this".to_string(), HirType::Any);

        // The automatic constructor takes the fields in order; only the
        // parameters a programmer writes follow the default order (FUN-09).
        if !constructor.is_automatic {
            Self::check_default_order(context, &constructor.parameters);
        }
        // Add constructor parameters to scope
        for param in &constructor.parameters {
            Self::validate_parameter(context, param);
            context.declare_variable(param.name.clone(), param.param_type.clone());
        }

        // Validate constructor body
        Self::validate_block(context, &constructor.body);

        context.pop_scope();
    }

    /// Validate a method
    fn validate_method(context: &mut ValidationContext, method: &HirMethod) {
        context.undefined_uses.clear();
        context.loop_depth = 0;
        let old_return_type = context.current_return_type.clone();
        context.current_return_type = Some(method.return_type.clone());

        context.push_scope();

        // `this` is implicitly available inside every class method; inject it so
        // explicit `this.field` access does not produce "Undefined variable 'this'".
        context.declare_variable("this".to_string(), HirType::Any);

        Self::check_default_order(context, &method.parameters);
        // Only a function is generic (classes.md "There are no generic
        // classes"): a method's one-letter type name names no type.
        let old_type_params = std::mem::take(&mut context.type_params);
        Self::validate_type(context, &method.return_type, &method.location);
        // Add method parameters to scope
        for param in &method.parameters {
            Self::validate_parameter(context, param);
            context.declare_variable(param.name.clone(), param.param_type.clone());
        }

        // Validate method body. Missing-return analysis (FUNC004) is done
        // by the type checker on the typed body.
        Self::validate_block(context, &method.body);

        context.pop_scope();
        context.current_return_type = old_return_type;
        context.type_params = old_type_params;
    }

    /// FUNC013 (FUN-09): a parameter with a default comes after every
    /// parameter without one.
    fn check_default_order(context: &mut ValidationContext, parameters: &[HirParameter]) {
        for (index, param) in parameters.iter().enumerate() {
            if param.default_value.is_none() {
                continue;
            }
            if let Some(next) = parameters[index + 1..]
                .iter()
                .find(|p| p.default_value.is_none())
            {
                context.error_with_code(
                    &format!(
                        "parameter `{}` has a default, but `{}` after it does not: parameters with defaults come last",
                        param.name, next.name
                    ),
                    param.location.clone(),
                    "FUNC013",
                );
                return;
            }
        }
    }

    /// Validate a parameter
    fn validate_parameter(context: &mut ValidationContext, param: &HirParameter) {
        Self::validate_type(context, &param.param_type, &param.location);
    }

    /// Validate a test
    fn validate_test(context: &mut ValidationContext, test: &HirTest) {
        context.push_scope();
        Self::validate_block(context, &test.body);
        context.pop_scope();
    }

    /// Validate a block of statements
    fn validate_block(context: &mut ValidationContext, block: &HirBlock) {
        // The function body is depth 1; each block inside it one more.
        if context.block_depth > MAX_BLOCK_NESTING {
            context.error_with_code(
                &format!(
                    "Blocks are nested more than {MAX_BLOCK_NESTING} levels deep; \
                     move the inner part into a function"
                ),
                block.location.clone(),
                "SCOPE003",
            );
            return;
        }
        context.block_depth += 1;
        Self::validate_block_statements(context, block);
        context.block_depth -= 1;
    }

    fn validate_block_statements(context: &mut ValidationContext, block: &HirBlock) {
        // CLASS005: `ensure` must appear before any non-require/non-ensure logic.
        // Track whether we have seen a statement that is neither `require` nor `ensure`.
        let mut seen_non_contract = false;
        for statement in &block.statements {
            match statement {
                HirStatement::Require { .. } => {
                    // `require` may appear anywhere before other logic — no ordering constraint here.
                }
                HirStatement::Ensure { location, .. } => {
                    if seen_non_contract {
                        context.error_with_code(
                            "`ensure` must appear before other statements in the function body",
                            location.clone(),
                            "CLASS005",
                        );
                    }
                }
                _ => {
                    seen_non_contract = true;
                }
            }
        }

        for statement in &block.statements {
            Self::validate_statement(context, statement);
        }
    }

    /// Validate a statement
    /// `name` is declared here: an earlier "Undefined variable" for it in the
    /// same function was a use before its declaration (SCOPE001, decision
    /// 1.10).
    fn mark_used_before_declaration(context: &mut ValidationContext, name: &str) {
        let uses: Vec<usize> = context
            .undefined_uses
            .iter()
            .filter(|(used, _)| used == name)
            .map(|(_, index)| *index)
            .collect();
        context.undefined_uses.retain(|(used, _)| used != name);
        for index in uses {
            if let Some(CompilerError::Validation { context: error }) =
                context.errors.get_mut(index)
            {
                error.message = format!("Variable '{name}' is used before its declaration");
                error.help = Some(format!("Declare `{name}` before the line that uses it"));
                error.error_code = Some("SCOPE001".to_string());
            }
        }
    }

    fn validate_statement(context: &mut ValidationContext, statement: &HirStatement) {
        match statement {
            HirStatement::VariableDeclaration {
                name,
                var_type,
                initializer,
                is_mutable: _,
                location,
            } => {
                Self::validate_type(context, var_type, location);

                if let Some(init_expr) = initializer {
                    Self::validate_expression(context, init_expr);
                }

                // Check for redeclaration in current scope
                if let Some(current_scope) = context.variables.last() {
                    if current_scope.contains_key(name) {
                        context.error_with_code(
                            &format!("Variable '{}' is already declared in this scope", name),
                            location.clone(),
                            "SCOPE002",
                        );
                    }
                }

                Self::mark_used_before_declaration(context, name);
                context.declare_variable(name.clone(), var_type.clone());
            }

            HirStatement::Assignment {
                target,
                value,
                location: _,
            } => {
                Self::validate_lvalue(context, target);
                Self::validate_expression(context, value);
            }

            HirStatement::Expression { expression, .. } => {
                Self::validate_expression(context, expression);
            }

            HirStatement::Return { value, location } => {
                if let Some(return_expr) = value {
                    Self::validate_expression(context, return_expr);
                } else if let Some(expected_type) = &context.current_return_type {
                    if *expected_type != HirType::Void {
                        // FUNC005 (FUN-13): a bare `return` in a non-void
                        // function is an error; a missing value never
                        // becomes a silent zero.
                        context.error_with_code(
                            "this function returns a value; this `return` gives no value",
                            location.clone(),
                            "FUNC005",
                        );
                    }
                }
            }

            HirStatement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                Self::validate_expression(context, condition);

                context.push_scope();
                Self::validate_block(context, then_branch);
                context.pop_scope();

                if let Some(else_block) = else_branch {
                    context.push_scope();
                    Self::validate_block(context, else_block);
                    context.pop_scope();
                }
            }

            HirStatement::For {
                variable,
                iterable,
                body,
                ..
            } => {
                Self::validate_expression(context, iterable);

                context.push_scope();
                // Add loop variable (type will be inferred later)
                context.declare_variable(
                    variable.clone(),
                    HirType::Inferred {
                        id: 0,
                        location: body.location.clone(),
                    },
                );
                context.loop_depth += 1;
                Self::validate_block(context, body);
                context.loop_depth -= 1;
                context.pop_scope();
            }

            HirStatement::While {
                condition, body, ..
            } => {
                Self::validate_expression(context, condition);

                context.push_scope();
                context.loop_depth += 1;
                Self::validate_block(context, body);
                context.loop_depth -= 1;
                context.pop_scope();
            }

            HirStatement::Print { expression, .. } => {
                Self::validate_expression(context, expression);
            }

            HirStatement::LaterAssignment {
                variable,
                declared_type,
                expression,
                location: _,
            } => {
                Self::validate_expression(context, expression);
                // Declare the variable for later use (async context)
                let inferred_type = declared_type.clone().unwrap_or(HirType::Inferred {
                    id: 0,
                    location: expression.location().clone(),
                });
                context.declare_variable(variable.clone(), inferred_type);
            }

            HirStatement::Background {
                expression,
                handler,
                location,
            } => {
                // State variables may be used in `background` lines: the call
                // runs later, one task at a time (spec 19), with the values
                // taken where the line stands.
                Self::validate_expression(context, expression);
                if let Some(handler) = handler {
                    context.push_scope();
                    Self::validate_block(context, handler);
                    context.pop_scope();
                }
                let _ = location;
            }

            HirStatement::Break { location } | HirStatement::Continue { location }
                if context.loop_depth == 0 =>
            {
                let keyword = if matches!(statement, HirStatement::Break { .. }) {
                    "break"
                } else {
                    "continue"
                };
                context.errors.push(CompilerError::semantic_error_with_code(
                    format!("`{keyword}` is outside a loop"),
                    Some(if keyword == "break" {
                        "there is no loop here to leave; `return` ends the function".to_string()
                    } else {
                        "there is no loop here to continue; `return` ends the function".to_string()
                    }),
                    Some(location.clone()),
                    "SEM027",
                ));
            }

            HirStatement::Break { .. } | HirStatement::Continue { .. } => {}

            HirStatement::Require { condition, .. } => {
                // Validate the condition expression
                Self::validate_expression(context, condition);
            }

            HirStatement::Ensure { condition, .. } => {
                // `result` is the synthetic postcondition binding for the function's return
                // value. Inject it into a temporary scope so the expression validator does
                // not emit "Undefined variable 'result'". The resolver resolves it properly
                // during MIR lowering.
                context.push_scope();
                context.declare_variable("result".to_string(), HirType::Any);
                Self::validate_expression(context, condition);
                context.pop_scope();
            }
        }
    }

    /// Validate an expression
    fn validate_expression(context: &mut ValidationContext, expression: &HirExpression) {
        Self::check_removed_db_form(context, expression);
        match expression {
            HirExpression::Literal { .. } => {
                // Literals are always valid
            }

            HirExpression::Variable { name, location } => {
                // Check if it's a variable or a function reference.
                // Builtin namespaces (string, list, math, etc.) are valid as receiver
                // expressions in method calls even though they are not declared as local
                // variables.  The resolver converts these to qualified namespace calls in
                // stage 4; at the HIR validation stage we simply skip the undefined-variable
                // check for known namespace names.
                const BUILTIN_NAMESPACES: &[&str] = &[
                    // Core language namespaces
                    "string",
                    "list",
                    "math",
                    "http",
                    "file",
                    "json",
                    "input",
                    "validator",
                    "compare",
                    "logical",
                    "conditional",
                    "integer",
                    "number",
                    "boolean",
                    // Layer 2 host bridge namespaces (registered in symbol_table.rs builtins).
                    // These are available without a plugin declaration because they are part
                    // of the host bridge contract, not plugin-specific DSL.
                    "db",
                    "crypto",
                    "jwt",
                    "env",
                    "time",
                    // fs — bytes-safe filesystem bridges (opaque handle
                    // convention). See foundation/spec/type-system.md §9b
                    // and foundation/spec/plugins/frame-server.ebnf
                    // `fs_expression`.
                    "fs",
                    // The constructor of the `bytes` type, bytes.fromList
                    // (decision TYP-02).
                    "bytes",
                    // Layer 3 server namespaces (registered in symbol_table.rs builtins).
                    // These are server-only but still declared as builtins so the resolver
                    // can validate them; the host enforces server-context restrictions at runtime.
                    "req",
                    "auth",
                    "session",
                    "server",
                ];
                // Inside a class constructor or method, unqualified field names are valid
                // as expressions (the resolver adds implicit `this.` in stage 4). Walk
                // the full inheritance hierarchy so parent-class fields are accepted too.
                let is_class_field = context
                    .current_class
                    .as_deref()
                    .map(|cn| Self::class_has_field_in_hierarchy(&context.classes, cn, name))
                    .unwrap_or(false);
                if context.lookup_variable(name).is_none()
                    && !context.functions.contains_key(name)
                    && !BUILTIN_NAMESPACES.contains(&name.as_str())
                    && !context.plugin_namespaces.contains(name.as_str())
                    && !context.classes.contains_key(name)
                    && !is_class_field
                    && !Self::is_registry_alias_namespace(name)
                {
                    // SEM002 (decision 1.10, gap ECR-08): a context-aware
                    // message for well-known plugin-injected implicit
                    // variables so developers get actionable guidance.
                    const SERVER_IMPLICIT_VARS: &[&str] = &["req", "res", "session"];
                    if SERVER_IMPLICIT_VARS.contains(&name.as_str()) {
                        context.error_with_code(
                            &format!(
                                "Undefined variable '{}' — '{}' is provided by the \
                                 frame.server plugin and is only available inside \
                                 endpoint handler bodies (e.g. `GET /path:`, \
                                 `POST /path:`). Make sure frame.server is loaded \
                                 and that you are inside a route handler.",
                                name, name
                            ),
                            location.clone(),
                            "SEM002",
                        );
                    } else {
                        context.error_with_code(
                            &format!("Undefined variable '{}'", name),
                            location.clone(),
                            "SEM002",
                        );
                        let index = context.errors.len() - 1;
                        context.undefined_uses.push((name.clone(), index));
                    }
                }
            }

            HirExpression::BinaryOp {
                left, op, right, ..
            } => {
                Self::validate_expression(context, left);
                // `value is pairs`: a core type name on the right of `is` is a
                // type test (expressions.md, decision 1.3), not a variable.
                let type_test = matches!(op, crate::hir::HirBinaryOp::Is)
                    && matches!(
                        &**right,
                        HirExpression::Variable { name, .. }
                            if context.lookup_variable(name).is_none()
                                && crate::typechecker::tast::TYPE_TEST_CORE_TYPES
                                    .contains(&name.as_str())
                    );
                if !type_test {
                    Self::validate_expression(context, right);
                }
            }

            HirExpression::UnaryOp { operand, .. } => {
                Self::validate_expression(context, operand);
            }

            HirExpression::Call {
                function,
                arguments,
                location,
            } => {
                if context.lookup_variable(function).is_some()
                    && !context.functions.contains_key(function)
                    && !context.classes.contains_key(function)
                {
                    // FUNC003: identifier is a variable, not a callable function
                    context.error_with_code(
                        &format!("'{}' is not a function and cannot be called", function),
                        location.clone(),
                        "FUNC003",
                    );
                }
                // NOTE: FUNC001 (undefined function) is intentionally NOT checked here.
                // The HIR validator runs before name resolution (stage 4) and does not
                // have access to builtin functions, bridge functions, or class constructors.
                // The resolver and type-checker catch undefined function calls with full
                // context.  Emitting FUNC001 here would produce false positives for every
                // builtin (print, math.*, string.*, input, etc.) and class constructor call.
                // Inside a class a bare call names the class's own method
                // before a top-level function of the same name.
                let is_own_method = context
                    .current_class
                    .as_deref()
                    .is_some_and(|cn| Self::class_has_method_in_hierarchy(context, cn, function));
                if let Some(func_def) = context
                    .functions
                    .get(function)
                    .filter(|_| !is_own_method)
                    .cloned()
                {
                    // FUNC002: argument count must be within [required, max] where required
                    // is the number of parameters without defaults and max is all parameters.
                    let required = func_def
                        .parameters
                        .iter()
                        .filter(|p| p.default_value.is_none())
                        .count();
                    let max_params = func_def.parameters.len();
                    let actual = arguments.len();
                    if actual < required || actual > max_params {
                        let expected_msg = if required == max_params {
                            format!("{}", required)
                        } else {
                            format!("{}-{}", required, max_params)
                        };
                        context.error_with_code(
                            &format!(
                                "Function '{}' expects {} argument(s) but {} were provided",
                                function, expected_msg, actual
                            ),
                            location.clone(),
                            "FUNC002",
                        );
                    }
                }

                for arg in arguments {
                    Self::validate_expression(context, arg);
                }
            }

            HirExpression::MethodCall {
                receiver,
                method,
                arguments,
                location,
                ..
            } => {
                // CONC002: detect `req.method(...)`, `session.method(...)`, etc. expressed
                // as MethodCall nodes (some parser paths produce these instead of NamespaceCall).
                // Inspect the receiver: if it is a plain variable reference whose name is a
                // request-context namespace and we are outside a request handler, emit CONC002.
                if !context.inside_request_handler {
                    if let HirExpression::Variable {
                        name: recv_name, ..
                    } = receiver.as_ref()
                    {
                        // A local variable of that name shadows the namespace.
                        if Self::is_request_context_call(recv_name, method)
                            && context.lookup_variable(recv_name).is_none()
                        {
                            context.error_with_code(
                                &format!(
                                    "Request-context builtin '{}.{}' is used outside a request \
                                     handler. Request-context values are only available \
                                     inside endpoint handler functions (e.g. `GET /path:`, \
                                     `POST /path:`, or functions that receive a `Request` \
                                     parameter). Move this call into a handler or pass the needed \
                                     value as a parameter.",
                                    recv_name, method
                                ),
                                location.clone(),
                                "CONC002",
                            );
                        }
                    }
                }

                // `base.method()` inside a class calls a parent's method; the
                // resolver checks that a parent defines it.
                let is_base_call = matches!(
                    receiver.as_ref(),
                    HirExpression::Variable { name, .. } if name == "base"
                ) && context.lookup_variable("base").is_none()
                    && context.lookup_variable("this").is_some();
                if !is_base_call {
                    Self::validate_expression(context, receiver);
                }

                for arg in arguments {
                    Self::validate_expression(context, arg);
                }

                // Basic method name validation (detailed type checking in Stage 5)
                if method.is_empty() {
                    context.error_with_code(
                        "Method name cannot be empty",
                        location.clone(),
                        "SYN005",
                    );
                }
            }

            HirExpression::FieldAccess {
                object,
                field,
                location,
            } => {
                // CONC002 also covers request data read as a field
                // (`req.path`, `req.params.id`), not only calls.
                if !context.inside_request_handler {
                    if let HirExpression::Variable {
                        name: recv_name, ..
                    } = object.as_ref()
                    {
                        let is_class_field = context
                            .current_class
                            .as_deref()
                            .map(|cn| {
                                Self::class_has_field_in_hierarchy(&context.classes, cn, recv_name)
                            })
                            .unwrap_or(false);
                        if Self::is_request_context_call(recv_name, field)
                            && context.lookup_variable(recv_name).is_none()
                            && !is_class_field
                        {
                            context.error_with_code(
                                &format!(
                                    "Request-context value '{}.{}' is used outside a request \
                                     handler. Request-context values are only available \
                                     inside endpoint handler functions. Move this read into a \
                                     handler or pass the needed value as a parameter.",
                                    recv_name, field
                                ),
                                location.clone(),
                                "CONC002",
                            );
                        }
                    }
                }
                Self::validate_expression(context, object);

                if field.is_empty() {
                    context.error_with_code(
                        "Field name cannot be empty",
                        location.clone(),
                        "SYN005",
                    );
                }
            }

            HirExpression::Index { array, index, .. } => {
                Self::validate_expression(context, array);
                Self::validate_expression(context, index);
            }

            HirExpression::Array {
                elements,
                element_type,
                location,
            } => {
                Self::validate_type(context, element_type, location);

                for element in elements {
                    Self::validate_expression(context, element);
                }
            }

            HirExpression::Constructor {
                class_name,
                arguments,
                location,
            } => {
                if !context.classes.contains_key(class_name) {
                    context.error_with_code(
                        &format!("Undefined class '{}'", class_name),
                        location.clone(),
                        "SEM002",
                    );
                }

                for arg in arguments {
                    Self::validate_expression(context, arg);
                }
            }

            HirExpression::Cast {
                expression,
                target_type,
                location,
            } => {
                Self::validate_expression(context, expression);
                Self::validate_type(context, target_type, location);
            }

            HirExpression::NamespaceCall {
                namespace,
                function,
                arguments,
                location,
            } => {
                // CONC002: request-context builtins (req.*, session.*, res.*) are only
                // valid inside a request handler function.  Calling them from non-handler
                // functions (e.g. utility functions, start:, tests) produces undefined
                // behaviour at runtime because no request is active in those contexts.
                if !context.inside_request_handler
                    && Self::is_request_context_call(namespace, function)
                    && context.lookup_variable(namespace).is_none()
                {
                    context.error_with_code(
                        &format!(
                            "Request-context builtin '{}.{}' is used outside a request handler. \
                             Request-context values are only available inside \
                             endpoint handler functions (e.g. `GET /path:`, `POST /path:`, or \
                             functions that receive a `Request` parameter). Move this call into \
                             a handler or pass the needed value as a parameter.",
                            namespace, function
                        ),
                        location.clone(),
                        "CONC002",
                    );
                }
                for arg in arguments {
                    Self::validate_expression(context, arg);
                }
            }

            HirExpression::StaticMethodCall { arguments, .. } => {
                for arg in arguments {
                    Self::validate_expression(context, arg);
                }
            }

            HirExpression::OnError {
                expression,
                fallback,
                ..
            } => {
                Self::validate_expression(context, expression);
                Self::validate_expression(context, fallback);
            }

            HirExpression::Conditional {
                condition,
                then_expr,
                else_expr,
                ..
            } => {
                Self::validate_expression(context, condition);
                Self::validate_expression(context, then_expr);
                Self::validate_expression(context, else_expr);
            }

            HirExpression::BaseCall { arguments, .. } => {
                // Validate arguments
                for arg in arguments {
                    Self::validate_expression(context, arg);
                }
                // Note: Validation of whether base() is used in proper context (constructor of derived class)
                // is done during resolution phase, not here
            }

            HirExpression::Range { start, end, .. } => {
                // Validate start and end expressions
                Self::validate_expression(context, start);
                Self::validate_expression(context, end);
            }

            HirExpression::ObjectLiteral { fields, .. } => {
                // Validate each field value expression. Keys are static literal
                // `Value`s (string or integer) per the grammar — no validation needed.
                for (_key, value) in fields {
                    Self::validate_expression(context, value);
                }
            }
        }
    }

    /// Validate an L-value (assignment target)
    fn validate_lvalue(context: &mut ValidationContext, lvalue: &HirLValue) {
        match lvalue {
            HirLValue::Variable { name, location } => {
                // Inside a class constructor or method, unqualified field names are valid
                // assignment targets even though they are not in the variable scope.  The
                // resolver adds the implicit `this.` prefix in stage 4; at the HIR validation
                // stage we accept any name that belongs to the current class's fields.
                let is_class_field = context
                    .current_class
                    .as_deref()
                    .map(|cn| Self::class_has_field_in_hierarchy(&context.classes, cn, name))
                    .unwrap_or(false);

                if context.lookup_variable(name).is_none() && !is_class_field {
                    context.error_with_code(
                        &format!("Undefined variable '{}'", name),
                        location.clone(),
                        "SEM002",
                    );
                    let index = context.errors.len() - 1;
                    context.undefined_uses.push((name.clone(), index));
                }
            }

            HirLValue::FieldAccess {
                object,
                field,
                location,
            } => {
                Self::validate_expression(context, object);

                if field.is_empty() {
                    context.error_with_code(
                        "Field name cannot be empty",
                        location.clone(),
                        "SYN005",
                    );
                }
            }

            HirLValue::Index { array, index, .. } => {
                Self::validate_expression(context, array);
                Self::validate_expression(context, index);
            }
        }
    }

    /// Validate a type reference
    fn validate_type(
        context: &mut ValidationContext,
        hir_type: &HirType,
        location: &SourceLocation,
    ) {
        match hir_type {
            HirType::Named { name, .. }
                if crate::hir::is_type_parameter_name(name)
                    && context.type_params.contains(name) => {}
            HirType::Named { name, .. }
                if !context.classes.contains_key(name) && !context.capabilities.contains(name) =>
            {
                let message = if crate::hir::is_type_parameter_name(name) {
                    // A one-letter type outside a function's signature: only
                    // a function in a `functions:` block is generic.
                    format!(
                        "Undefined type '{name}': a one-letter type is a type parameter, \
                         and only a function declared in a `functions:` block has type parameters"
                    )
                } else {
                    format!("Undefined type '{}'", name)
                };
                context.error_with_code(&message, location.clone(), "SEM009");
            }
            HirType::Named { .. } => {}

            HirType::List(element_type)
            | HirType::Matrix(element_type)
            | HirType::Optional(element_type) => {
                Self::validate_type(context, element_type, location);
            }

            // IDX003 (TYP-08, decision 2.9): a pairs key is a `string`.
            HirType::Pairs(key_type, value_type) => {
                if !matches!(
                    key_type.as_ref(),
                    HirType::String | HirType::Inferred { .. }
                ) {
                    context.error_with_code(
                        "a pairs key must be a `string`: write `pairs<string, V>`",
                        location.clone(),
                        "IDX003",
                    );
                }
                Self::validate_type(context, value_type, location);
            }

            // Primitive types and inferred types are always valid
            _ => {}
        }
    }

    /// Return `true` when `namespace` is a request-context namespace.
    ///
    /// These namespaces (`req`, `res`, `session`, `auth`) provide access to live
    /// HTTP request/response objects and are only valid inside a request handler.
    /// Using them elsewhere (start:, utility functions, background tasks, tests) is
    /// a CONC002 violation: no active request context exists at those call sites.
    fn is_request_context_namespace(namespace: &str) -> bool {
        matches!(namespace, "req" | "res" | "session" | "auth")
    }

    /// A call that needs the live request: a request-context namespace,
    /// except the auth functions that take no request — `auth.hashPassword`,
    /// `auth.verifyPassword` (issue #120), `auth.hasPermission` (policy
    /// functions take an `Identity`, decision AUT-35), `auth.createResetToken`
    /// and `auth.consumeResetToken` — which work anywhere, and the
    /// response builders `res.text` and `res.header`, which a helper may call
    /// for its handler like `server.json` (they replace `http.respond` and
    /// `httpHeader`, decision 4.1).
    fn is_request_context_call(namespace: &str, function: &str) -> bool {
        Self::is_request_context_namespace(namespace)
            && !(namespace == "auth"
                && matches!(
                    function,
                    "hashPassword"
                        | "verifyPassword"
                        | "hasPermission"
                        | "createResetToken"
                        | "consumeResetToken"
                ))
            && !(namespace == "res" && matches!(function, "text" | "header"))
    }

    /// Check whether `namespace` is the receiver-prefix of a registry-declared
    /// bridge alias (e.g. `dev` from `_dev_snapshot`'s `aliases = ["dev.snapshot"]`).
    /// Used at validation time so that a namespace call like `dev.snapshot()`
    /// reaches the resolver instead of being rejected as an undefined
    /// variable — the resolver then registers the bridge on demand.
    ///
    /// Consults the embedded `function-registry.toml`. Load failures return
    /// false: a missing registry surfaces separately through the
    /// registry-loader validation path, and this check is only a permissive
    /// gate before the resolver runs.
    fn is_registry_alias_namespace(namespace: &str) -> bool {
        static CACHE: std::sync::OnceLock<std::collections::HashSet<String>> =
            std::sync::OnceLock::new();
        let prefixes = CACHE.get_or_init(|| {
            let mut set = std::collections::HashSet::new();
            if let Ok(idx) = crate::plugins::registry_loader::RegistryIndex::load() {
                for reg_fn in idx.functions() {
                    for alias in &reg_fn.aliases {
                        if let Some(dot_pos) = alias.find('.') {
                            set.insert(alias[..dot_pos].to_string());
                        }
                    }
                }
            }
            set
        });
        prefixes.contains(namespace)
    }

    /// Walk the class inheritance chain to check whether `field_name` is declared
    /// in `class_name` or any of its ancestors. Guards against inheritance cycles.
    /// Whether `class_name`, a parent of it, or a capability one of them
    /// claims declares a method `method_name`.
    fn class_has_method_in_hierarchy(
        context: &ValidationContext,
        class_name: &str,
        method_name: &str,
    ) -> bool {
        let mut current = Some(class_name);
        let mut visited = HashSet::new();
        while let Some(name) = current.filter(|name| visited.insert(*name)) {
            let Some(class_def) = context.classes.get(name) else {
                break;
            };
            let from_capability = class_def.capabilities.iter().any(|cap| {
                context
                    .capability_methods
                    .get(cap)
                    .is_some_and(|methods| methods.iter().any(|m| m == method_name))
            });
            if from_capability || class_def.methods.iter().any(|m| m.name == method_name) {
                return true;
            }
            current = class_def.parent.as_deref();
        }
        false
    }

    fn class_has_field_in_hierarchy(
        classes: &HashMap<String, HirClass>,
        class_name: &str,
        field_name: &str,
    ) -> bool {
        let mut current = class_name.to_string();
        let mut visited = HashSet::new();
        loop {
            if !visited.insert(current.clone()) {
                break; // cycle guard
            }
            if let Some(class_def) = classes.get(&current) {
                if class_def.fields.iter().any(|f| f.name == field_name) {
                    return true;
                }
                match class_def.parent.clone() {
                    Some(parent) => current = parent,
                    None => break,
                }
            } else {
                break;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper to create a test location
    fn test_location() -> SourceLocation {
        SourceLocation {
            file: "test.cln".to_string(),
            line: 1,
            column: 1,
            byte_start: None,
            byte_end: None,
        }
    }

    #[test]
    fn test_valid_program() {
        let program = HirProgram {
            strip_checks: false,
            functions: vec![HirFunction {
                name: "add".to_string(),
                parameters: vec![
                    HirParameter {
                        name: "a".to_string(),
                        param_type: HirType::Integer,
                        default_value: None,
                        list_behavior: crate::ast::ListBehavior::Default,
                        location: test_location(),
                    },
                    HirParameter {
                        name: "b".to_string(),
                        param_type: HirType::Integer,
                        default_value: None,
                        list_behavior: crate::ast::ListBehavior::Default,
                        location: test_location(),
                    },
                ],
                return_type: Some(HirType::Integer),
                body: HirBlock {
                    statements: vec![HirStatement::Return {
                        value: Some(HirExpression::BinaryOp {
                            left: Box::new(HirExpression::Variable {
                                name: "a".to_string(),
                                location: test_location(),
                            }),
                            op: HirBinaryOp::Add,
                            right: Box::new(HirExpression::Variable {
                                name: "b".to_string(),
                                location: test_location(),
                            }),
                            location: test_location(),
                        }),
                        location: test_location(),
                    }],
                    location: test_location(),
                },
                is_start: false,
                is_private: false,
                owner_screen: None,
                location: test_location(),
            }],
            classes: vec![],
            start_function: None,
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: test_location(),
        };

        let result = HirValidator::validate(&program);
        assert!(result.is_ok(), "Valid program should pass validation");
    }

    #[test]
    fn test_undefined_variable() {
        let program = HirProgram {
            strip_checks: false,
            functions: vec![HirFunction {
                name: "test".to_string(),
                parameters: vec![],
                return_type: Some(HirType::Integer),
                body: HirBlock {
                    statements: vec![HirStatement::Return {
                        value: Some(HirExpression::Variable {
                            name: "undefined_var".to_string(),
                            location: test_location(),
                        }),
                        location: test_location(),
                    }],
                    location: test_location(),
                },
                is_start: false,
                is_private: false,
                owner_screen: None,
                location: test_location(),
            }],
            classes: vec![],
            start_function: None,
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: test_location(),
        };

        let result = HirValidator::validate(&program);
        assert!(
            result.is_err(),
            "Program with undefined variable should fail"
        );

        let errors = result.unwrap_err();
        assert!(!errors.is_empty());
        assert!(errors[0]
            .message()
            .contains("Undefined variable 'undefined_var'"));
    }

    #[test]
    fn test_duplicate_function() {
        let program = HirProgram {
            strip_checks: false,
            functions: vec![
                HirFunction {
                    name: "duplicate".to_string(),
                    parameters: vec![],
                    return_type: Some(HirType::Void),
                    body: HirBlock {
                        statements: vec![],
                        location: test_location(),
                    },
                    is_start: false,
                    is_private: false,
                    owner_screen: None,
                    location: test_location(),
                },
                HirFunction {
                    name: "duplicate".to_string(),
                    parameters: vec![],
                    return_type: Some(HirType::Integer),
                    body: HirBlock {
                        statements: vec![],
                        location: test_location(),
                    },
                    is_start: false,
                    is_private: false,
                    owner_screen: None,
                    location: test_location(),
                },
            ],
            classes: vec![],
            start_function: None,
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: test_location(),
        };

        let result = HirValidator::validate(&program);
        assert!(
            result.is_err(),
            "Program with duplicate function should fail"
        );

        let errors = result.unwrap_err();
        assert!(!errors.is_empty());
        assert!(errors[0].message().contains("already defined"));
    }

    #[test]
    fn test_class_inheritance() {
        let program = HirProgram {
            strip_checks: false,
            functions: vec![],
            classes: vec![
                HirClass {
                    name: "Parent".to_string(),
                    parent: None,
                    fields: vec![],
                    constructor: None,
                    methods: vec![],
                    invariants: vec![],
                    capabilities: vec![],
                    type_parameters: vec![],
                    location: test_location(),
                },
                HirClass {
                    name: "Child".to_string(),
                    parent: Some("Parent".to_string()),
                    fields: vec![],
                    constructor: None,
                    methods: vec![],
                    invariants: vec![],
                    capabilities: vec![],
                    type_parameters: vec![],
                    location: test_location(),
                },
            ],
            start_function: None,
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: test_location(),
        };

        let result = HirValidator::validate(&program);
        assert!(result.is_ok(), "Valid inheritance should pass validation");
    }

    #[test]
    fn test_circular_inheritance() {
        let program = HirProgram {
            strip_checks: false,
            functions: vec![],
            classes: vec![
                HirClass {
                    name: "A".to_string(),
                    parent: Some("B".to_string()),
                    fields: vec![],
                    constructor: None,
                    methods: vec![],
                    invariants: vec![],
                    capabilities: vec![],
                    type_parameters: vec![],
                    location: test_location(),
                },
                HirClass {
                    name: "B".to_string(),
                    parent: Some("A".to_string()),
                    fields: vec![],
                    constructor: None,
                    methods: vec![],
                    invariants: vec![],
                    capabilities: vec![],
                    type_parameters: vec![],
                    location: test_location(),
                },
            ],
            start_function: None,
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: test_location(),
        };

        let result = HirValidator::validate(&program);
        assert!(
            result.is_err(),
            "Circular inheritance should fail validation"
        );

        let errors = result.unwrap_err();
        assert!(errors
            .iter()
            .any(|e| e.message().contains("Circular inheritance")));
    }
}

#[cfg(test)]
mod class005_tests {
    use super::*;
    use crate::hir::hir_builder::HirBuilder;
    use crate::lexer::specification_lexer::{SourceCode, SpecificationLexer};
    use crate::parser::SpecificationParser;

    fn build_hir(source: &str) -> crate::hir::HirProgram {
        let source_code = SourceCode::new(source.to_string(), "test.cln".to_string());
        let mut lexer = SpecificationLexer::new(&source_code);
        let tokens = lexer.tokenize().expect("lex failed");
        let mut parser = SpecificationParser::new(tokens);
        let ast = parser.parse_program().expect("parse failed");
        let mut hir_builder = HirBuilder::new();
        hir_builder.build_hir(ast).expect("hir build failed").hir
    }

    /// CLASS005: an `after:` block appearing after non-contract logic must be
    /// rejected.
    // Updated: convergence decision 02-types-functions-modules 2.8 (`require`
    // and `ensure` lines were removed; the contracts are `before:` / `after:`
    // blocks, and a misplaced block is CLASS005 when the body is parsed).
    #[test]
    fn test_class005_ensure_after_logic_is_error() {
        let source = concat!(
            "start:\n",
            "\tprint(divide(10, 2).toString())\n",
            "\nfunctions:\n",
            "\tinteger divide(integer a, integer b)\n",
            "\t\tbefore:\n",
            "\t\t\tb != 0\n",
            "\t\tinteger quotient = a / b\n",
            "\t\tafter:\n",
            "\t\t\tresult * b == a\n",
            "\t\treturn quotient\n",
        );
        let source_code = SourceCode::new(source.to_string(), "test.cln".to_string());
        let tokens = SpecificationLexer::new(&source_code)
            .tokenize()
            .expect("lex failed");
        let errors = match SpecificationParser::new(tokens).parse_program() {
            Ok(ast) => match HirBuilder::new().build_hir(ast) {
                Ok(built) => HirValidator::validate(&built.hir).err().unwrap_or_default(),
                Err(e) => vec![e],
            },
            Err(e) => vec![e],
        };
        assert!(
            errors
                .iter()
                .any(|e| e.to_string().contains("CLASS005")
                    || e.to_string().contains("out of place")),
            "Expected CLASS005 error, got: {:?}",
            errors
        );
    }

    /// CLASS005 negative: `ensure` before any logic is valid.
    #[test]
    fn test_class005_ensure_at_top_is_valid() {
        let source = concat!(
            "start:\n",
            "\tprint(\"ok\")\n",
            "\nfunctions:\n",
            "\tinteger double(integer x)\n",
            // Updated: convergence decision 02 2.8 (before:/after: blocks).
            "\t\tbefore:\n",
            "\t\t\tx >= 0\n",
            "\t\tafter:\n",
            "\t\t\tresult > 0\n",
            "\t\treturn x * 2\n",
        );
        let hir = build_hir(source);
        // ensure comes before the return statement — this is valid ordering
        let result = HirValidator::validate(&hir);
        // The result may fail for other reasons (undefined 'result' variable) but
        // must NOT fail specifically because of CLASS005 ensure ordering.
        if let Err(ref errors) = result {
            for e in errors {
                assert!(
                    !e.to_string().contains("CLASS005"),
                    "Unexpected CLASS005 error when ensure is correctly placed: {:?}",
                    e
                );
            }
        }
    }
}

/// Unit tests for background state access and
/// CONC002 (request-context builtins used outside a request handler).
#[cfg(test)]
mod concurrency_tests {
    // Updated: convergence decision 01-core-syntax.md 1.10 — the code is no
    // longer repeated in the message text, so the tests read `e.code()`.
    use super::*;

    fn loc() -> SourceLocation {
        SourceLocation {
            file: "test.cln".to_string(),
            line: 1,
            column: 1,
            byte_start: None,
            byte_end: None,
        }
    }

    /// Build the minimal HirProgram structure shared across tests:
    /// a program with one module-level state variable `counter` of type `integer`.
    fn program_with_state(functions: Vec<HirFunction>, start: Option<HirFunction>) -> HirProgram {
        HirProgram {
            strip_checks: false,
            functions,
            classes: vec![],
            start_function: start,
            imports: vec![],
            tests: vec![],
            state: Some(HirStateBlock {
                declarations: vec![HirStateDeclaration {
                    name: "counter".to_string(),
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
                scope: HirStateScope::App,
                location: loc(),
            }),
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: loc(),
        }
    }

    /// A `background` line may read a state variable (spec decision 2026-11-27, round 5).
    #[test]
    fn test_background_reads_state_var_is_allowed() {
        // Simulate: background someFunc(counter)
        // `counter` is a state variable — reading it inside background is allowed.
        let bg_stmt = HirStatement::Background {
            handler: None,
            expression: HirExpression::Call {
                function: "someFunc".to_string(),
                arguments: vec![HirExpression::Variable {
                    name: "counter".to_string(),
                    location: loc(),
                }],
                location: loc(),
            },
            location: loc(),
        };

        // Register someFunc so it is known and doesn't produce FUNC002 noise.
        let some_func = HirFunction {
            name: "someFunc".to_string(),
            parameters: vec![HirParameter {
                name: "x".to_string(),
                param_type: HirType::Integer,
                default_value: None,
                list_behavior: crate::ast::ListBehavior::Default,
                location: loc(),
            }],
            return_type: Some(HirType::Void),
            body: HirBlock {
                statements: vec![],
                location: loc(),
            },
            is_start: false,
            is_private: false,
            owner_screen: None,
            location: loc(),
        };

        let start = HirFunction {
            name: "__start".to_string(),
            parameters: vec![],
            return_type: Some(HirType::Void),
            body: HirBlock {
                statements: vec![bg_stmt],
                location: loc(),
            },
            is_start: true,
            is_private: false,
            owner_screen: None,
            location: loc(),
        };

        let program = program_with_state(vec![some_func], Some(start));
        let result = HirValidator::validate(&program);
        if let Err(errors) = result {
            panic!("background reading a state variable must be valid: {errors:?}");
        }
    }

    /// CONC002 positive: a `NamespaceCall` on `req` outside a request handler must
    /// be rejected with a CONC002 error.
    #[test]
    fn test_conc002_req_namespace_call_outside_handler() {
        // Simulate: req.param("id") inside a regular (non-handler) function.
        let req_call = HirExpression::NamespaceCall {
            namespace: "req".to_string(),
            function: "param".to_string(),
            arguments: vec![HirExpression::Literal {
                value: crate::ast::Value::String("id".to_string()),
                location: loc(),
            }],
            location: loc(),
        };

        let utility_fn = HirFunction {
            name: "utilFn".to_string(),
            parameters: vec![],
            return_type: Some(HirType::String),
            body: HirBlock {
                statements: vec![HirStatement::Return {
                    value: Some(req_call),
                    location: loc(),
                }],
                location: loc(),
            },
            is_start: false,
            is_private: false,
            owner_screen: None,
            location: loc(),
        };

        let program = HirProgram {
            strip_checks: false,
            functions: vec![utility_fn],
            classes: vec![],
            start_function: None,
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: loc(),
        };
        let result = HirValidator::validate(&program);
        assert!(
            result.is_err(),
            "CONC002: req call outside handler should fail"
        );
        let errors = result.unwrap_err();
        assert!(
            errors
                .iter()
                .any(|e| e.code().as_deref() == Some("CONC002")),
            "Expected CONC002 error, got: {:?}",
            errors
        );
    }

    /// CONC002 negative: a `NamespaceCall` on `req` inside a function identified as a
    /// request handler (has a parameter named `req`) must NOT produce a CONC002 error.
    #[test]
    fn test_conc002_req_call_inside_handler_is_valid() {
        // A function with a parameter named `req` is a request handler.
        let req_call = HirExpression::NamespaceCall {
            namespace: "req".to_string(),
            function: "param".to_string(),
            arguments: vec![HirExpression::Literal {
                value: crate::ast::Value::String("id".to_string()),
                location: loc(),
            }],
            location: loc(),
        };

        let handler_fn = HirFunction {
            name: "handleRequest".to_string(),
            parameters: vec![HirParameter {
                name: "req".to_string(),
                param_type: HirType::Any,
                default_value: None,
                list_behavior: crate::ast::ListBehavior::Default,
                location: loc(),
            }],
            return_type: Some(HirType::String),
            body: HirBlock {
                statements: vec![HirStatement::Return {
                    value: Some(req_call),
                    location: loc(),
                }],
                location: loc(),
            },
            is_start: false,
            is_private: false,
            owner_screen: None,
            location: loc(),
        };

        let program = HirProgram {
            strip_checks: false,
            functions: vec![handler_fn],
            classes: vec![],
            start_function: None,
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: loc(),
        };
        let result = HirValidator::validate(&program);
        if let Err(ref errors) = result {
            assert!(
                !errors
                    .iter()
                    .any(|e| e.code().as_deref() == Some("CONC002")),
                "Unexpected CONC002 inside a legitimate request handler: {:?}",
                errors
            );
        }
    }

    /// CONC002 negative: a function whose name starts with `__route_handler_` is
    /// automatically identified as a request handler.
    #[test]
    fn test_conc002_route_handler_prefix_is_valid() {
        let session_call = HirExpression::NamespaceCall {
            namespace: "session".to_string(),
            function: "get".to_string(),
            arguments: vec![],
            location: loc(),
        };

        let route_handler = HirFunction {
            name: "__route_handler_0".to_string(),
            parameters: vec![],
            return_type: Some(HirType::String),
            body: HirBlock {
                statements: vec![HirStatement::Return {
                    value: Some(session_call),
                    location: loc(),
                }],
                location: loc(),
            },
            is_start: false,
            is_private: false,
            owner_screen: None,
            location: loc(),
        };

        let program = HirProgram {
            strip_checks: false,
            functions: vec![route_handler],
            classes: vec![],
            start_function: None,
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: loc(),
        };
        let result = HirValidator::validate(&program);
        if let Err(ref errors) = result {
            assert!(
                !errors
                    .iter()
                    .any(|e| e.code().as_deref() == Some("CONC002")),
                "Unexpected CONC002 inside a route handler: {:?}",
                errors
            );
        }
    }

    /// Verify the helper `function_is_request_handler` for all three detection paths.
    #[test]
    fn test_function_is_request_handler_detection() {
        let route_fn = HirFunction {
            name: "__route_handler_5".to_string(),
            parameters: vec![],
            return_type: None,
            body: HirBlock {
                statements: vec![],
                location: loc(),
            },
            is_start: false,
            is_private: false,
            owner_screen: None,
            location: loc(),
        };
        assert!(
            ValidationContext::function_is_request_handler(&route_fn),
            "Route handler prefix must be detected"
        );

        let req_param_fn = HirFunction {
            name: "myHandler".to_string(),
            parameters: vec![HirParameter {
                name: "req".to_string(),
                param_type: HirType::Any,
                default_value: None,
                list_behavior: crate::ast::ListBehavior::Default,
                location: loc(),
            }],
            return_type: None,
            body: HirBlock {
                statements: vec![],
                location: loc(),
            },
            is_start: false,
            is_private: false,
            owner_screen: None,
            location: loc(),
        };
        assert!(
            ValidationContext::function_is_request_handler(&req_param_fn),
            "Parameter named 'req' must be detected"
        );

        let request_type_fn = HirFunction {
            name: "anotherHandler".to_string(),
            parameters: vec![HirParameter {
                name: "r".to_string(),
                param_type: HirType::Named {
                    name: "Request".to_string(),
                    location: loc(),
                },
                list_behavior: crate::ast::ListBehavior::Default,
                default_value: None,
                location: loc(),
            }],
            return_type: None,
            body: HirBlock {
                statements: vec![],
                location: loc(),
            },
            is_start: false,
            is_private: false,
            owner_screen: None,
            location: loc(),
        };
        assert!(
            ValidationContext::function_is_request_handler(&request_type_fn),
            "Parameter of type 'Request' must be detected"
        );

        let non_handler = HirFunction {
            name: "utilityFn".to_string(),
            parameters: vec![HirParameter {
                name: "x".to_string(),
                param_type: HirType::Integer,
                default_value: None,
                list_behavior: crate::ast::ListBehavior::Default,
                location: loc(),
            }],
            return_type: None,
            body: HirBlock {
                statements: vec![],
                location: loc(),
            },
            is_start: false,
            is_private: false,
            owner_screen: None,
            location: loc(),
        };
        assert!(
            !ValidationContext::function_is_request_handler(&non_handler),
            "Regular function must NOT be detected as handler"
        );
    }

    // --- CONC002: plugin-emitted `_http_route` handler recognition ---------
    //
    // These tests cover the false-positive filed against cln 0.33.71: a
    // function registered by a plugin via `_http_route(method, path, handler)`
    // is a legitimate request-context site, so `req.*`, `session.*`, `res.*`
    // calls inside it must not raise CONC002. Prior to the fix,
    // `function_is_request_handler` only looked at parameter names / types /
    // `__route_handler_` prefix, so plugin-emitted handlers (which carry
    // plugin-chosen names like `__debug_capture_handler` and no `req` param)
    // were rejected.

    /// Build a `start:` function that contains a single `_http_route` call
    /// registering `handler_name` for `GET "/path"`.
    /// A `_http_route` call registers nothing unless a plugin declares the
    /// bridge with `registers_handler_at_arg`: the compiler has no built-in
    /// list of handler-registering bridges.
    #[test]
    fn test_conc002_undeclared_route_bridge_registers_no_handler() {
        let handler = handler_returning_namespace_call("__debug_capture_handler", "req", "param");
        let start = start_registering_route("__debug_capture_handler", false);
        let program = HirProgram {
            strip_checks: false,
            functions: vec![handler],
            classes: vec![],
            start_function: Some(start),
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: loc(),
        };
        let errors = HirValidator::validate(&program)
            .expect_err("an undeclared bridge must not register a request handler");
        assert!(
            errors
                .iter()
                .any(|e| e.code().as_deref() == Some("CONC002")),
            "Expected CONC002, got: {:?}",
            errors
        );
    }

    /// frame.server's handler-registering bridges as its plugin.toml declares
    /// them (`registers_handler_at_arg = 2`).
    fn route_bridges() -> Vec<(String, usize)> {
        vec![
            ("_http_route".to_string(), 2),
            ("_http_route_protected".to_string(), 2),
        ]
    }

    fn start_registering_route(handler_name: &str, protected: bool) -> HirFunction {
        let mut args = vec![
            HirExpression::Literal {
                value: crate::ast::Value::String("GET".to_string()),
                location: loc(),
            },
            HirExpression::Literal {
                value: crate::ast::Value::String("/path".to_string()),
                location: loc(),
            },
            HirExpression::Variable {
                name: handler_name.to_string(),
                location: loc(),
            },
        ];
        if protected {
            args.push(HirExpression::Literal {
                value: crate::ast::Value::String("admin".to_string()),
                location: loc(),
            });
        }
        let route_call = HirStatement::Expression {
            expression: HirExpression::Call {
                function: if protected {
                    "_http_route_protected".to_string()
                } else {
                    "_http_route".to_string()
                },
                arguments: args,
                location: loc(),
            },
            location: loc(),
        };
        HirFunction {
            name: "__start".to_string(),
            parameters: vec![],
            return_type: Some(HirType::Void),
            body: HirBlock {
                statements: vec![route_call],
                location: loc(),
            },
            is_start: true,
            is_private: false,
            owner_screen: None,
            location: loc(),
        }
    }

    /// Build a function whose body returns `namespace.method("id")`.
    /// Used to fabricate plugin-emitted handlers with a chosen name.
    fn handler_returning_namespace_call(name: &str, namespace: &str, method: &str) -> HirFunction {
        HirFunction {
            name: name.to_string(),
            parameters: vec![],
            return_type: Some(HirType::String),
            body: HirBlock {
                statements: vec![HirStatement::Return {
                    value: Some(HirExpression::NamespaceCall {
                        namespace: namespace.to_string(),
                        function: method.to_string(),
                        arguments: vec![HirExpression::Literal {
                            value: crate::ast::Value::String("id".to_string()),
                            location: loc(),
                        }],
                        location: loc(),
                    }),
                    location: loc(),
                }],
                location: loc(),
            },
            is_start: false,
            is_private: false,
            owner_screen: None,
            location: loc(),
        }
    }

    /// CONC002 negative: a plugin-emitted handler `__debug_capture_handler`
    /// registered via `_http_route("GET", "/path", __debug_capture_handler)`
    /// is recognised as a request-context site.
    /// `req.param(...)` inside it must NOT raise CONC002.
    #[test]
    fn test_conc002_plugin_registered_handler_variable_form() {
        let handler = handler_returning_namespace_call("__debug_capture_handler", "req", "param");
        let start = start_registering_route("__debug_capture_handler", false);

        let program = HirProgram {
            strip_checks: false,
            functions: vec![handler],
            classes: vec![],
            start_function: Some(start),
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: loc(),
        };
        let result = HirValidator::validate_with_handler_bridges(&program, &route_bridges());
        if let Err(ref errors) = result {
            assert!(
                !errors
                    .iter()
                    .any(|e| e.code().as_deref() == Some("CONC002")),
                "Unexpected CONC002 inside a plugin-registered handler: {:?}",
                errors
            );
        }
    }

    /// CONC002 negative: same as above but with `_http_route_protected` and
    /// a handler using `req.body`, `req.header`, and `req.method`.
    #[test]
    fn test_conc002_plugin_registered_handler_protected_various_builtins() {
        // Handler body: return req.body(); ignoring header/method by
        // constructing individual test functions instead of chaining, to keep
        // the HIR simple.
        for method in ["body", "header", "method"] {
            let handler = handler_returning_namespace_call("__protected_handler", "req", method);
            let start = start_registering_route("__protected_handler", true);
            let program = HirProgram {
                strip_checks: false,
                functions: vec![handler],
                classes: vec![],
                start_function: Some(start),
                imports: vec![],
                tests: vec![],
                state: None,
                watch_blocks: vec![],
                externals: vec![],
                capabilities: vec![],
                screen_blocks: vec![],
                location: loc(),
            };
            let result = HirValidator::validate_with_handler_bridges(&program, &route_bridges());
            if let Err(ref errors) = result {
                assert!(
                    !errors
                        .iter()
                        .any(|e| e.code().as_deref() == Some("CONC002")),
                    "Unexpected CONC002 for req.{} inside protected handler: {:?}",
                    method,
                    errors
                );
            }
        }
    }

    /// CONC002 negative: the string-literal form used by textual assemblers
    /// (`_http_route("GET", "/path", "handlerName")`) also registers the
    /// handler correctly.
    #[test]
    fn test_conc002_plugin_registered_handler_string_literal_form() {
        let handler = handler_returning_namespace_call("__page_handler_home", "req", "param");

        // start: registers the handler by string-literal name
        let route_call = HirStatement::Expression {
            expression: HirExpression::Call {
                function: "_http_route".to_string(),
                arguments: vec![
                    HirExpression::Literal {
                        value: crate::ast::Value::String("GET".to_string()),
                        location: loc(),
                    },
                    HirExpression::Literal {
                        value: crate::ast::Value::String("/".to_string()),
                        location: loc(),
                    },
                    HirExpression::Literal {
                        value: crate::ast::Value::String("__page_handler_home".to_string()),
                        location: loc(),
                    },
                ],
                location: loc(),
            },
            location: loc(),
        };
        let start = HirFunction {
            name: "__start".to_string(),
            parameters: vec![],
            return_type: Some(HirType::Void),
            body: HirBlock {
                statements: vec![route_call],
                location: loc(),
            },
            is_start: true,
            is_private: false,
            owner_screen: None,
            location: loc(),
        };

        let program = HirProgram {
            strip_checks: false,
            functions: vec![handler],
            classes: vec![],
            start_function: Some(start),
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: loc(),
        };
        let result = HirValidator::validate_with_handler_bridges(&program, &route_bridges());
        if let Err(ref errors) = result {
            assert!(
                !errors
                    .iter()
                    .any(|e| e.code().as_deref() == Some("CONC002")),
                "Unexpected CONC002 inside string-literal-registered handler: {:?}",
                errors
            );
        }
    }

    /// CONC002 positive regression: an unrelated function that uses
    /// `req.param` but is NOT registered by any `_http_route` call must still
    /// raise CONC002. This protects against turning the check off wholesale.
    #[test]
    fn test_conc002_unregistered_function_still_rejected() {
        let bogus = handler_returning_namespace_call("randomUtility", "req", "param");
        // A `_http_route` call registers a DIFFERENT function; `randomUtility`
        // is not the third arg anywhere.
        let start = start_registering_route("__actual_handler", false);
        let real_handler = handler_returning_namespace_call("__actual_handler", "req", "param");
        let program = HirProgram {
            strip_checks: false,
            functions: vec![bogus, real_handler],
            classes: vec![],
            start_function: Some(start),
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: loc(),
        };
        let result = HirValidator::validate_with_handler_bridges(&program, &route_bridges());
        assert!(
            result.is_err(),
            "CONC002 must still reject req.param inside an unregistered function"
        );
        let errors = result.unwrap_err();
        assert!(
            errors
                .iter()
                .any(|e| e.code().as_deref() == Some("CONC002")),
            "Expected CONC002 error on the unregistered function, got: {:?}",
            errors
        );
    }

    /// A function a plugin emitted with the request-handler flag
    /// (`_emit_function` flag 16, e.g. a `middleware Name` step a route
    /// calls) may read request data such as `req.path`; the same function
    /// without the flag is CONC002.
    #[test]
    fn test_conc002_plugin_flagged_request_handler_reads_fields() {
        let reads_path = |name: &str| HirFunction {
            name: name.to_string(),
            parameters: vec![],
            return_type: Some(HirType::String),
            body: HirBlock {
                statements: vec![HirStatement::Return {
                    value: Some(HirExpression::FieldAccess {
                        object: Box::new(HirExpression::Variable {
                            name: "req".to_string(),
                            location: loc(),
                        }),
                        field: "path".to_string(),
                        location: loc(),
                    }),
                    location: loc(),
                }],
                location: loc(),
            },
            is_start: false,
            is_private: false,
            owner_screen: None,
            location: loc(),
        };
        let program = |name: &str| HirProgram {
            strip_checks: false,
            functions: vec![reads_path(name)],
            classes: vec![],
            start_function: None,
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: loc(),
        };
        let flagged: HashSet<String> = ["__middleware_Inspect".to_string()].into();
        let result = HirValidator::validate_with_plugin_rules(
            &program("__middleware_Inspect"),
            &[],
            &[],
            &HashSet::new(),
            &flagged,
        );
        assert!(
            !matches!(&result, Err(errors) if errors.iter().any(|e| e.code().as_deref() == Some("CONC002"))),
            "a flagged plugin request handler may read req.path, got: {:?}",
            result.err()
        );
        let result = HirValidator::validate_with_plugin_rules(
            &program("__helper"),
            &[],
            &[],
            &HashSet::new(),
            &flagged,
        );
        assert!(
            matches!(&result, Err(errors) if errors.iter().any(|e| e.code().as_deref() == Some("CONC002"))),
            "an unflagged function reading req.path is CONC002, got: {:?}",
            result
        );
    }

    /// ARCH-CONC002-HARDCODES-HTTP-ROUTE (dashboard fp 12ce9f522815).
    ///
    /// A plugin can declare `registers_handler_at_arg = <n>` on any
    /// `[[bridge]]` entry to mark it as a handler-registering call. The
    /// HIR validator's CONC002 pre-pass consults only that list.
    /// This test exercises a fabricated bridge named `_ws_on_message`
    /// (WebSocket) with the handler at arg index 1, proving that no
    /// compiler change is needed to teach the CONC002 check about new
    /// route-like registrations — a plugin.toml opt-in is enough.
    #[test]
    fn test_conc002_recognises_plugin_declared_handler_bridge() {
        // Handler body: return req.body() — request-context builtin.
        let handler = handler_returning_namespace_call("__ws_message_handler", "req", "body");

        // start: _ws_on_message("chatroom", __ws_message_handler)
        //   arg 0 = channel name
        //   arg 1 = handler variable   ← registers_handler_at_arg = 1
        let route_call = HirStatement::Expression {
            expression: HirExpression::Call {
                function: "_ws_on_message".to_string(),
                arguments: vec![
                    HirExpression::Literal {
                        value: crate::ast::Value::String("chatroom".to_string()),
                        location: loc(),
                    },
                    HirExpression::Variable {
                        name: "__ws_message_handler".to_string(),
                        location: loc(),
                    },
                ],
                location: loc(),
            },
            location: loc(),
        };
        let start = HirFunction {
            name: "__start".to_string(),
            parameters: vec![],
            return_type: Some(HirType::Void),
            body: HirBlock {
                statements: vec![route_call],
                location: loc(),
            },
            is_start: true,
            is_private: false,
            owner_screen: None,
            location: loc(),
        };

        let program = HirProgram {
            strip_checks: false,
            functions: vec![handler],
            classes: vec![],
            start_function: Some(start),
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: loc(),
        };

        // With no plugin-declared bridge, __ws_message_handler is NOT a
        // known request-context site, so req.body() raises CONC002.
        let baseline = HirValidator::validate(&program);
        assert!(
            baseline.is_err(),
            "Without plugin registration, __ws_message_handler should be an unknown \
             request handler and req.body must raise CONC002 — baseline sanity check"
        );
        assert!(
            baseline
                .unwrap_err()
                .iter()
                .any(|e| e.code().as_deref() == Some("CONC002")),
            "Baseline: expected CONC002 for the unregistered handler"
        );

        // With `_ws_on_message` declared as a handler-registering bridge
        // (handler at arg index 1), the pre-pass extracts the handler
        // name and marks __ws_message_handler as a request handler — no
        // CONC002 fires.
        let extra = vec![("_ws_on_message".to_string(), 1usize)];
        let recognised = HirValidator::validate_with_handler_bridges(&program, &extra);
        if let Err(ref errors) = recognised {
            assert!(
                !errors
                    .iter()
                    .any(|e| e.code().as_deref() == Some("CONC002")),
                "With plugin-declared handler bridge, req.body inside the \
                 registered handler must NOT raise CONC002. Got errors: {:?}",
                errors
            );
        }
    }
}

#[cfg(test)]
mod literal_rule_tests {
    use super::*;
    use crate::plugins::RegisteredLiteralRule;

    fn loc() -> SourceLocation {
        SourceLocation {
            file: "test.cln".to_string(),
            line: 1,
            column: 1,
            byte_start: None,
            byte_end: None,
        }
    }

    fn text(s: &str) -> HirExpression {
        HirExpression::Literal {
            value: crate::ast::Value::String(s.to_string()),
            location: loc(),
        }
    }

    fn call(function: &str, arguments: Vec<HirExpression>) -> HirStatement {
        HirStatement::Expression {
            expression: HirExpression::Call {
                function: function.to_string(),
                arguments,
                location: loc(),
            },
            location: loc(),
        }
    }

    fn function(name: &str, statements: Vec<HirStatement>, is_start: bool) -> HirFunction {
        HirFunction {
            name: name.to_string(),
            parameters: vec![],
            return_type: Some(HirType::Void),
            body: HirBlock {
                statements,
                location: loc(),
            },
            is_start,
            is_private: false,
            owner_screen: None,
            location: loc(),
        }
    }

    fn program(statements: Vec<HirStatement>) -> HirProgram {
        HirProgram {
            strip_checks: false,
            functions: vec![function("tick", vec![], false)],
            classes: vec![],
            start_function: Some(function("__start", statements, true)),
            imports: vec![],
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            externals: vec![],
            capabilities: vec![],
            screen_blocks: vec![],
            location: loc(),
        }
    }

    fn rules() -> Vec<(Vec<String>, RegisteredLiteralRule)> {
        vec![
            (
                vec!["setVar".to_string()],
                RegisteredLiteralRule {
                    arg: 0,
                    registered_by: String::new(),
                    registered_arg: 0,
                    prefix: Some("--".to_string()),
                    names_function: false,
                    message: "\"{value}\" is not a CSS custom property".to_string(),
                },
            ),
            (
                vec!["later".to_string()],
                RegisteredLiteralRule {
                    arg: 0,
                    registered_by: String::new(),
                    registered_arg: 0,
                    prefix: None,
                    names_function: true,
                    message: "no function \"{value}\"".to_string(),
                },
            ),
        ]
    }

    fn errors(statements: Vec<HirStatement>) -> Vec<String> {
        match HirValidator::validate_with_plugin_rules(
            &program(statements),
            &[],
            &rules(),
            &HashSet::new(),
            &HashSet::new(),
        ) {
            Ok(_) => vec![],
            Err(errors) => errors.iter().map(|e| e.to_string()).collect(),
        }
    }

    /// Gap UI-54: a CSS custom property name literal must start with `--`.
    #[test]
    fn prefix_rule_checks_the_literal() {
        assert!(errors(vec![call("setVar", vec![text("--brand")])]).is_empty());
        let found = errors(vec![call("setVar", vec![text("brand")])]);
        assert!(
            found
                .iter()
                .any(|e| e.contains("\"brand\" is not a CSS custom property")),
            "{found:?}"
        );
    }

    /// Gaps UI-42, UI-60: a handler name literal must name a function.
    #[test]
    fn names_function_rule_checks_the_literal() {
        assert!(errors(vec![call("later", vec![text("tick")])]).is_empty());
        assert!(errors(vec![call("later", vec![text("")])]).is_empty());
        let found = errors(vec![call("later", vec![text("tock")])]);
        assert!(
            found.iter().any(|e| e.contains("no function \"tock\"")),
            "{found:?}"
        );
    }
}

/// The message and an example of the form to write for a removed `db.*`
/// function form (data.md §3.7).
pub fn removed_db_form(name: &str) -> Option<(String, &'static str)> {
    const TRANSACTION: &str = "transaction:\n\tDatabase.save(order)\n\tDatabase.save(line)";
    let (message, help) = match name {
        "db.query" => (
            "`db.query(sql, params)` was removed: write a `db.query:` block with `sql:` and `params:`, which gives the rows as list<pairs<string, any>> (libraries: data)".to_string(),
            "list<pairs<string, any>> rows = db.query:\n\tsql: \"SELECT id FROM users WHERE email = $1\"\n\tparams: [email]",
        ),
        "db.execute" => (
            "`db.execute(sql, params)` was removed: write a `db.execute:` block with `sql:` and `params:`; it returns nothing and raises on failure (libraries: data)".to_string(),
            "db.execute:\n\tsql: \"DELETE FROM sessions WHERE userId = $1\"\n\tparams: [userId]",
        ),
        "db.begin" | "db.commit" | "db.rollback" => (
            format!(
                "`{name}()` was removed: put the writes in a `transaction:` block, which commits at its end and rolls back on an error (libraries: data)"
            ),
            TRANSACTION,
        ),
        "db.paginate" => (
            "`db.paginate(...)` was removed: write an `<Entity>.paginate:` query with `page:` and `perPage:` (libraries: data)".to_string(),
            "PagedResult<User> result = User.paginate:\n\tpage: 1\n\tperPage: 20",
        ),
        "db.cursorPage" => (
            "`db.cursorPage(...)` was removed: write an `<Entity>.cursor:` query with `after:`, `perPage:` and `by:` (libraries: data)".to_string(),
            "CursorResult<User> page = User.cursor:\n\tafter: lastId\n\tperPage: 20\n\tby: id",
        ),
        _ => return None,
    };
    Some((message, help))
}
