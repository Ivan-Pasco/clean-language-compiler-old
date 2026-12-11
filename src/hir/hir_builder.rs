//! HIR Builder - converts AST to HIR (High-level Intermediate Representation)
//!
//! This module implements the transformation from AST to HIR, which includes:
//! - Desugaring syntactic constructs into normalized forms
//! - Validating semantic consistency (but not type checking)
//! - Converting implicit operations to explicit ones
//! - Maintaining source location information for error reporting
//!
//! # String-accumulator rewrite pipeline
//!
//! `build_block` runs five HIR-level rewrites on every lowered block, all
//! guarding the same underlying failure: the compiler's bump allocator has
//! no per-block reclaim, so repeated `string.concat` calls on the same
//! variable strand O(N²) bytes on the main heap and trip
//! `CMP-SSR-MALLOC-OOM-PAGE-RENDER`. Each rewrite converts a specific
//! syntactic shape into `string_builder_*` calls (see
//! `codegen/native_stdlib/string_builder.rs`) that grow geometrically.
//!
//! Pipeline order is fixed and load-bearing — see `build_block` for the
//! call site and the note explaining why dual must run before single.
//!
//! | # | Pass                                                    | Shape                                                    | Fingerprint |
//! |---|---------------------------------------------------------|----------------------------------------------------------|-------------|
//! | 1 | `rewrite_dual_accumulator_loops`                        | Two accumulators appended in the same loop               | `b80c2f907c71` |
//! | 2 | `rewrite_string_accumulator_loops`                      | Canonical `string a = ""; while … a = a + …`             | (main SSR)  |
//! | 3 | `rewrite_string_accumulator_singleshot`                 | Loop-free chained self-appends inside a helper           | `6fca1073d4bd` |
//! | 4 | `rewrite_return_concat_chain_to_singleshot_builder`     | `return e1 + e2 + … + eN`  (N ≥ 3, ≥1 literal leaf)      | `1f824643b07b` |
//! | 5 | `apply_outer_string_carryover_rewrite` (called by #2)   | `string x = call()` reassigned once per iter             | `88dc6aeb0f8e` |
//!
//! # Supporting arenas
//!
//! * `native_stdlib::memory` — main bump heap (`__malloc`, no reclaim).
//! * `native_stdlib::transient_arena` — per-iter helper concats. Enter/exit
//!   the pool at the boundaries of a rewritten loop body; per-iter concats
//!   are freed in one `TRANSIENT_PTR` reset.
//! * `native_stdlib::carryover` — two-slot ping-pong for a single outer
//!   string reassigned per iter (`json.get(...)` shape). Writes alternate
//!   slots so the previous iter's value stays live until the next read.
//!
//! # Rolled-back reclaim
//!
//! `string_builder_reclaim` (0.30.373) tried to end-of-body punch a hole
//! at `max(init_mark, builder_end)`. It corrupted any live pointer above
//! the new `HEAP_PTR` (surfaced as `CMP-SSR-RECLAIM-FREES-LIVE-POINTER`,
//! fingerprint `7fc4f890aab9…`) and was removed in 0.30.375, helper
//! included. The transient arena is the replacement mechanism.
//! See `native_stdlib::transient_arena` for the Cyclone-region invariant
//! that makes it safe where end-of-body reclaim was not, and
//! `native_stdlib::carryover` for the failure mode that ruled out routing
//! outer-scope reassigns through the transient pool.
//!
//! Regression tests pinning each rewrite live in `tests/cln/bugfixes/`:
//! `ssr_reclaim_no_live_pointer_corruption.cln`,
//! `codegen_string_accum_non_empty_init_leak.cln`,
//! `loop_outer_string_reassign_no_leak.cln`, and siblings.

use crate::ast::SourceLocation;
use crate::ast::{
    AssignmentTarget, BinaryOperator, Class, Constructor, Expression, Function, ListBehavior,
    Parameter, Program, ResetTarget, Statement, StringPart, Type, UnaryOperator, Value,
};
use crate::error::CompilerError;
use crate::hir::named_args::{match_arguments, CallArgument, CalleeParameters};
use crate::hir::*;
use std::collections::{HashMap, HashSet};

/// A plugin language function backed by an emitted helper (see
/// `PluginRegistry::language_helper_calls`).
#[derive(Debug, Clone, Default)]
pub struct LanguageHelperCall {
    /// The helper function the plugin emits.
    pub helper: String,
    /// The first argument is the request (`auth.logout(req)`, AUT-04).
    pub request: bool,
    /// Defaults for the helper's parameters (plugin.toml `param_defaults`):
    /// `""` = required, otherwise an integer, a quoted string, `[]`, `{}`,
    /// `true`, `false` or `none`.
    pub param_defaults: Vec<String>,
    /// The helper's parameter names (plugin.toml `param_names`), used when
    /// the helper is emitted in another module of the program.
    pub param_names: Vec<String>,
}

/// Registry entry for a callable's parameter list, used for named-argument resolution
/// (FUNC008–FUNC011 per foundation/spec/semantic-rules.md).
#[derive(Debug, Clone)]
pub struct CallableSignature {
    /// Ordered list of parameter names exactly as declared.
    param_names: Vec<String>,
    /// The default value of each parameter, `None` for a required one.
    param_defaults: Vec<Option<Expression>>,
}

impl CallableSignature {
    fn from_parameters(params: &[Parameter]) -> Self {
        Self {
            param_names: params.iter().map(|p| p.name.clone()).collect(),
            param_defaults: params.iter().map(|p| p.default_value.clone()).collect(),
        }
    }
}

/// Accumulator analysis result — populated by walking a loop body to decide
/// whether the string-accumulator-loop rewrite is safe to apply.
#[derive(Debug, Default)]
struct AccumulatorAnalysis {
    /// Number of canonical self-appends (`acc = acc + …`) seen.
    self_appends: u32,
    /// Number of reads of `acc` outside the canonical self-append's LHS slot.
    reads: u32,
    /// Set to true if any disqualifier is observed (early return,
    /// suspension point, prepend, write to `acc` from a non-canonical
    /// site, etc.). Short-circuits the walk.
    disqualified: bool,
}

impl AccumulatorAnalysis {
    fn is_rewritable(&self) -> bool {
        !self.disqualified && self.self_appends == 1 && self.reads == 0
    }
}

/// Result of a successful accumulator-pattern match. Constructed by
/// `try_match_accumulator_pair` and consumed by
/// `rewrite_string_accumulator_loops` to splice the rewrite into the
/// caller's statement vector.
///
/// Historical note: an earlier revision carried a `mark_decl: Option<HirStatement>`
/// that captured `HEAP_PTR` right after builder construction so a per-iter
/// `string_builder_reclaim(__sb, __mark)` call could reset the bump pointer
/// at end-of-body. That mechanism shipped in 0.30.373, corrupted any live
/// pointer sitting above the post-reclaim mark (surfaced as
/// CMP-SSR-RECLAIM-FREES-LIVE-POINTER, fingerprint `7fc4f890aab9…`), and was
/// removed in 0.30.375 together with the reclaim helper. The transient arena
/// (`transient_arena.rs`) is the replacement for per-iter reclamation.
struct AccumulatorRewrite {
    /// Replaces the original `string acc = "..."` decl with the builder init.
    decl_replacement: HirStatement,
    /// Seeds the builder with the accumulator's initial string literal when
    /// that literal is non-empty (e.g. `string result = "["`). Inserted
    /// immediately after `decl_replacement`. Shape:
    ///   `__sb_N = string_builder_append(__sb_N, "<literal>")`
    /// `None` when the decl was `string acc = ""` — the builder starts
    /// empty and no seed is needed. Resolves
    /// CODEGEN-STRING-ACCUM-NON-EMPTY-INIT-LEAK (fingerprint 6fca1073d4bd).
    seed_append: Option<HirStatement>,
    /// Replaces the original `while`/`for` with the same loop whose body
    /// has the self-append rewritten to `string_builder_append` and whose
    /// body is wrapped in `__transient_scope_enter` / `__transient_scope_exit`
    /// so per-iter helper string concats route through the transient pool.
    replacement_loop: HirStatement,
    /// Inserted immediately after the loop: rebinds `acc` to the
    /// finalized string so any downstream reader sees a normal string.
    finalize_decl: HirStatement,
    /// When `Some`, wrap the [decl, seed, loop, finalize] block in a
    /// main-heap scope: `mem_scope_push()` immediately before the decl,
    /// and `acc = scope_pop_keeping(mark, acc)` immediately after the
    /// finalize. Reclaims every per-iteration main-heap allocation
    /// (builder growth stages and any `finalize_to_main` strands from
    /// per-iter helper calls) while preserving only the accumulator's
    /// final content. See `is_body_mem_scope_safe` for the predicate and
    /// `native_stdlib::memory::gen_scope_pop_keeping` for the runtime
    /// helper. Resolves SSR-LOOP-CLASS-METHOD-HTMLBLOCK-TRAP
    /// (fingerprint 5f77eb36) and SSR-TUTORIALS-WASM-TRAP-PARTIAL-FIX-334
    /// (fingerprint 4c06a901).
    ///
    /// The field is the name of the mark local (e.g. `__sb_N_mmark`);
    /// caller emits `integer <mark_name> = scope_push()` before the decl
    /// and `<acc_name> = scope_pop_keeping(<mark_name>, <acc_name>)`
    /// after the finalize.
    mem_scope_mark: Option<String>,
}

/// HIR Builder - constructs HIR from AST
pub struct HirBuilder {
    type_inference_counter: usize,
    warnings: Vec<CompilerError>,
    constant_bindings: std::collections::HashSet<String>,
    /// The file's top-level `constant:` values by name (decision 3.1).
    file_constants: HashMap<String, Value>,
    /// The automatic constructor of each class that declares none
    /// (decision 2.10), by class name.
    automatic_constructors: std::collections::HashMap<String, Constructor>,
    /// Classes declared in the other files of the build, by name: a child
    /// whose parent is in another file gets its automatic constructor from
    /// the whole chain (decision 2.10).
    external_classes: std::collections::HashMap<String, crate::ast::Class>,
    /// Nesting depth: 0 = top-level, >0 = inside a function/block.
    /// Used to enforce that apply blocks and import statements may only
    /// appear at the top level of a program.
    scope_depth: usize,
    /// Registry of callable signatures populated during the pre-scan pass.
    /// Keys are function names (for free functions) or `ClassName` (for constructors)
    /// or `ClassName::method` (for methods).
    named_arg_registry: std::collections::HashMap<String, CallableSignature>,
    /// The `onError` handlers being lowered, innermost last.
    error_message_scopes: Vec<ErrorMessageScope>,
    /// Counter for naming each handler's message variable.
    error_handler_counter: usize,
    /// Whether the statements being built are the body of a body-form test,
    /// the only place an `assert` line may stand (testing.md, TST-02).
    in_test_body: bool,
    /// The field names of each `validator` block of the file, when they are
    /// known at compile time: `Rules.checkField("name", value)` with a
    /// field the block does not name is VAL005 (gap F-5).
    validator_fields: std::collections::HashMap<String, Vec<String>>,
    /// Declarations of the top-level `state:` block in source order.
    /// Pre-scanned in `build_hir` before functions are lowered so `reset`
    /// expands inline to assignments of the declared initial values.
    state_decls: Vec<StateDeclInfo>,
    /// The same for each screen's own `state:` block, keyed by screen name.
    screen_state_decls: std::collections::HashMap<String, Vec<StateDeclInfo>>,
    /// Screen whose functions are being lowered (`reset` inside a screen
    /// targets the screen's own state).
    current_screen: Option<String>,
    /// Monotonic counter used to name temporaries introduced by the
    /// string-accumulator-loop rewrite that resolves
    /// CMP-SSR-MALLOC-OOM-PAGE-RENDER. Each rewritten loop gets a unique
    /// `__sb_N` local. Never reset, so a single
    /// build never produces colliding names.
    string_builder_counter: usize,
    /// Monotonic counter used to name temporaries introduced by the
    /// outer-scope-string-reassign carryover rewrite (resolves
    /// CODEGEN-LOOP-OUTER-STRING-REASSIGN-LEAK, fingerprint 88dc6aeb0f8e).
    /// Each rewritten outer variable gets a unique `__carryover_N_parity`
    /// integer local. Kept separate from `string_builder_counter` so the
    /// two rewrites can interleave freely.
    carryover_counter: usize,
    /// Plugin generic shorthand (plugin-contract.md §4.5): plugin type name →
    /// `instance_class` template. `Name<Arg>` lowers to the class the template
    /// names with `{T}` replaced by `Arg`.
    generic_instance_classes: std::collections::HashMap<String, String>,
    /// Plugin language functions backed by an emitted helper, by language
    /// name (`auth.login`).
    language_helper_calls: std::collections::HashMap<String, LanguageHelperCall>,
    /// Location of the statement currently being lowered. The AST `Call`
    /// node carries no span of its own, so a call takes its statement's
    /// line; without it, errors such as an unknown function (SEM007)
    /// pointed at 0:0.
    statement_location: Option<SourceLocation>,
    /// True for `cln compile --release` (`stripChecks`).
    release_mode: bool,
    /// The return type of the function or method being lowered, for
    /// `return f() onError:` + block (ERR-10).
    current_return_type: Option<Type>,
    /// Counter for the variables `return f() onError:` lowers into.
    return_on_error_counter: usize,
}

/// One `state:` declaration as `reset` needs it: name, initializer and the
/// list behavior of its declared type.
/// Where `error` (the raised message, 14-error-handling.md) is read from
/// while an `onError` handler is lowered.
#[derive(Debug)]
enum ErrorMessageScope {
    /// An `onError:` block: the message and the code are copied into
    /// `variable` / `code_variable` when the handler starts (`used` /
    /// `code_used` once the body reads `error.message` / `error.code`), so
    /// an error raised and handled inside the handler does not change them.
    Handler {
        variable: String,
        used: bool,
        code_variable: String,
        code_used: bool,
    },
    /// The fallback of `expr onError fallback`: reads the message directly.
    Fallback,
}

#[derive(Debug, Clone)]
struct StateDeclInfo {
    name: String,
    initializer: Expression,
    list_behavior: ListBehavior,
}

/// The behavior modifier (`.line`, `.pile`, `.unique`) of a declared list
/// type; `Default` for every other type.
fn list_behavior_of(type_: &Type) -> ListBehavior {
    match type_ {
        Type::List(_, behavior) => *behavior,
        _ => ListBehavior::Default,
    }
}

impl HirBuilder {
    /// Create a new HIR builder
    pub fn new() -> Self {
        // named_arg_registry is populated lazily via prescan_signatures()

        Self {
            type_inference_counter: 0,
            warnings: Vec::new(),
            constant_bindings: std::collections::HashSet::new(),
            file_constants: std::collections::HashMap::new(),
            automatic_constructors: std::collections::HashMap::new(),
            external_classes: std::collections::HashMap::new(),
            scope_depth: 0,
            named_arg_registry: std::collections::HashMap::new(),
            validator_fields: std::collections::HashMap::new(),
            error_message_scopes: Vec::new(),
            error_handler_counter: 0,
            in_test_body: false,
            state_decls: Vec::new(),
            screen_state_decls: std::collections::HashMap::new(),
            current_screen: None,
            string_builder_counter: 0,
            carryover_counter: 0,
            generic_instance_classes: std::collections::HashMap::new(),
            language_helper_calls: std::collections::HashMap::new(),
            statement_location: None,
            release_mode: false,
            current_return_type: None,
            return_on_error_counter: 0,
        }
    }

    /// Build for `cln compile --release`: `build: rules = "development"`
    /// then turns the state rules off.
    pub fn with_release_mode(mut self, release: bool) -> Self {
        self.release_mode = release;
        self
    }

    /// The callable signatures (free functions, constructors and methods)
    /// declared in `program`, for named arguments in calls from other files
    /// of the same build.
    pub fn collect_signatures(
        program: &Program,
        external_classes: &std::collections::HashMap<String, crate::ast::Class>,
    ) -> std::collections::HashMap<String, CallableSignature> {
        let mut builder = HirBuilder::new().with_external_classes(external_classes.clone());
        let _ = builder.collect_automatic_constructors(program);
        builder.prescan_signatures(program);
        builder.named_arg_registry
    }

    /// Signatures declared in the other files of the build: a call with
    /// named arguments to a function or class of another file reorders
    /// them like a call in the same file. The file's own declarations win.
    /// Install the classes of the other files of the build (see
    /// `external_classes`).
    pub fn with_external_classes(
        mut self,
        classes: std::collections::HashMap<String, crate::ast::Class>,
    ) -> Self {
        self.external_classes = classes;
        self
    }

    pub fn with_external_signatures(
        mut self,
        signatures: std::collections::HashMap<String, CallableSignature>,
    ) -> Self {
        self.named_arg_registry = signatures;
        self
    }

    /// Install the plugin generic shorthand table (plugin-contract.md §4.5),
    /// usually `PluginRegistry::generic_instance_classes()`.
    pub fn with_generic_instance_classes(
        mut self,
        table: std::collections::HashMap<String, String>,
    ) -> Self {
        self.generic_instance_classes = table;
        self
    }

    /// Install the plugin language functions backed by emitted helpers,
    /// usually `PluginRegistry::language_helper_calls()`. A call to one of
    /// them takes the request first when the plugin says so, named
    /// arguments matched to the helper's parameters, and the plugin's
    /// defaults (FUNC008–FUNC011).
    pub fn with_language_helper_calls(
        mut self,
        table: std::collections::HashMap<String, LanguageHelperCall>,
    ) -> Self {
        self.language_helper_calls = table;
        self
    }

    /// The dotted name a call expression calls (`auth.login`,
    /// `auth.jwt.refresh`) and its arguments, for the call forms the parser
    /// produces for namespace calls.
    fn dotted_call(expr: &Expression) -> Option<(String, &[Expression])> {
        fn chain(e: &Expression) -> Option<String> {
            match e {
                Expression::Variable(n) => Some(n.clone()),
                Expression::PropertyAccess {
                    object, property, ..
                } => Some(format!("{}.{}", chain(object)?, property)),
                _ => None,
            }
        }
        match expr {
            Expression::NamespaceCall {
                namespace,
                function,
                arguments,
                ..
            } => Some((format!("{namespace}.{function}"), arguments)),
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => Some((format!("{}.{}", chain(object)?, method), arguments)),
            Expression::StaticMethodCall {
                namespace,
                class_name,
                method,
                arguments,
                ..
            } => {
                let mut parts = namespace.clone();
                parts.push(class_name.clone());
                parts.push(method.clone());
                Some((parts.join("."), arguments))
            }
            _ => None,
        }
    }

    /// The same call expression with other arguments.
    fn with_call_arguments(expr: &Expression, arguments: Vec<Expression>) -> Expression {
        let mut out = expr.clone();
        match &mut out {
            Expression::NamespaceCall { arguments: a, .. }
            | Expression::MethodCall { arguments: a, .. }
            | Expression::StaticMethodCall { arguments: a, .. } => *a = arguments,
            _ => {}
        }
        out
    }

    /// A plugin default (`LanguageHelperCall::param_defaults`) as an
    /// expression; `None` for a required parameter. Besides literals, a
    /// default may be a call with no arguments, `name()` or `ns.name()`,
    /// made where the argument is left out (frame.locale: the tag defaults
    /// to `locale.current()`, gap LOC-17).
    fn plugin_default_expression(text: &str) -> Option<Expression> {
        let text = text.trim();
        if let Some(callee) = text.strip_suffix("()") {
            let parts: Vec<&str> = callee.split('.').collect();
            let is_name = |p: &str| {
                !p.is_empty()
                    && p.chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            };
            if parts.iter().all(|p| is_name(p)) {
                return Some(match parts.as_slice() {
                    [name] => Expression::Call(name.to_string(), Vec::new()),
                    [namespace, function] => Expression::NamespaceCall {
                        namespace: namespace.to_string(),
                        function: function.to_string(),
                        arguments: Vec::new(),
                        location: SourceLocation::default(),
                    },
                    _ => Expression::Literal(Value::String(text.to_string())),
                });
            }
        }
        Some(match text {
            "" => return None,
            "[]" => Expression::Literal(Value::List(Vec::new())),
            "{}" => Expression::ObjectLiteral {
                fields: Vec::new(),
                location: SourceLocation::default(),
            },
            "true" => Expression::Literal(Value::Boolean(true)),
            "false" => Expression::Literal(Value::Boolean(false)),
            "none" => Expression::Literal(Value::None),
            _ if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') => {
                Expression::Literal(Value::String(text[1..text.len() - 1].to_string()))
            }
            _ => match text.parse::<i64>() {
                Ok(n) => Expression::Literal(Value::Integer(n)),
                Err(_) => Expression::Literal(Value::String(text.to_string())),
            },
        })
    }

    /// A call to a plugin language function backed by an emitted helper,
    /// rewritten to the helper's positional argument list: the request
    /// argument (`req`) of a `request` function checked and dropped, named
    /// arguments matched to the helper's parameters, and left-out parameters
    /// given the plugin's defaults. `None` when `expr` is not such a call.
    fn rewrite_language_helper_call(
        &self,
        expr: &Expression,
    ) -> Result<Option<Expression>, CompilerError> {
        let Some((name, arguments)) = Self::dotted_call(expr) else {
            return Ok(None);
        };
        let Some(call) = self.language_helper_calls.get(&name) else {
            return Ok(None);
        };
        let location = match expr {
            Expression::NamespaceCall { location, .. }
            | Expression::MethodCall { location, .. }
            | Expression::StaticMethodCall { location, .. } => location.clone(),
            _ => self.enclosing_statement_location(),
        };
        let mut arguments: Vec<Expression> = arguments.to_vec();
        if call.request {
            let first_is_req =
                matches!(arguments.first(), Some(Expression::Variable(v)) if v == "req");
            if !first_is_req {
                let takes_more = self
                    .named_arg_registry
                    .get(&call.helper)
                    .is_some_and(|sig| !sig.param_names.is_empty());
                let form = if takes_more {
                    format!("{name}(req, ...)")
                } else {
                    format!("{name}(req)")
                };
                return Err(CompilerError::semantic_error_with_code(
                    format!("{name} takes the request first: write {form}"),
                    Some(form),
                    Some(location),
                    "FUNC011",
                ));
            }
            arguments.remove(0);
        }
        // The helper's parameter names with the plugin's defaults: from the
        // helper when this file holds it, else from the manifest (the helper
        // is emitted in another module of the program).
        let from_manifest;
        let helper_sig = match self.named_arg_registry.get(&call.helper) {
            Some(sig) => sig,
            None if !call.param_names.is_empty() => {
                from_manifest = CallableSignature {
                    param_names: call.param_names.clone(),
                    param_defaults: vec![None; call.param_names.len()],
                };
                &from_manifest
            }
            // The helper is not emitted in this build: the resolver reports
            // the call (PLUGIN019).
            None => return Ok(Some(Self::with_call_arguments(expr, arguments))),
        };
        let sig = CallableSignature {
            param_names: helper_sig.param_names.clone(),
            param_defaults: helper_sig
                .param_names
                .iter()
                .enumerate()
                .map(|(i, _)| {
                    helper_sig.param_defaults[i].clone().or_else(|| {
                        call.param_defaults
                            .get(i)
                            .and_then(|d| Self::plugin_default_expression(d))
                    })
                })
                .collect(),
        };
        let ordered: Vec<Expression> = if Self::has_named_args(&arguments) {
            Self::resolve_named_args(&name, &sig, &arguments, &location)?
                .into_iter()
                .map(|e| match e {
                    Expression::NamedArgBinding { value, .. } => value.as_ref().clone(),
                    other => other.clone(),
                })
                .collect()
        } else {
            arguments
        };
        let mut ordered = ordered;
        // Trailing parameters the call leaves out take their defaults.
        while ordered.len() < sig.param_names.len() {
            match &sig.param_defaults[ordered.len()] {
                Some(default) => ordered.push(default.clone()),
                None => break,
            }
        }
        Ok(Some(Self::with_call_arguments(expr, ordered)))
    }

    /// Concrete class named by the plugin generic shorthand `base<args>`, if
    /// `base` is a plugin type with an `instance_class` template and the single
    /// type argument is a class or core type name.
    fn generic_instance_class(&self, base: &Type, args: &[Type]) -> Option<String> {
        let Type::Object(base_name) = base else {
            return None;
        };
        let template = self.generic_instance_classes.get(base_name)?;
        let [arg] = args else {
            return None;
        };
        let arg_name = match arg {
            Type::Object(name) | Type::Class { name, .. } => name.clone(),
            Type::Integer => "integer".to_string(),
            Type::Number => "number".to_string(),
            Type::String => "string".to_string(),
            Type::Bytes => "bytes".to_string(),
            Type::Boolean => "boolean".to_string(),
            _ => return None,
        };
        Some(template.replace("{T}", &arg_name))
    }

    // =========================================================================
    // Named-argument resolution (FUNC008–FUNC011)
    // =========================================================================

    /// Pre-scan phase: walk the raw AST `Program` and populate `named_arg_registry`
    /// with all user-defined function signatures, constructor signatures, and method
    /// signatures.  This must be called before `build_hir` processes any expressions.
    fn prescan_signatures(&mut self, program: &Program) {
        // Free functions from program.functions
        for func in &program.functions {
            self.register_function_signature(&func.name, &func.parameters);
        }

        // start function
        if let Some(start) = &program.start_function {
            self.register_function_signature("start", &start.parameters);
        }

        // Classes from program.classes
        for class in &program.classes {
            self.register_class_signatures(class);
        }
    }

    /// Register a free function's parameter list under its name.
    fn register_function_signature(&mut self, name: &str, params: &[Parameter]) {
        self.named_arg_registry
            .insert(name.to_string(), CallableSignature::from_parameters(params));
    }

    /// Register a class constructor and all method signatures.
    fn register_class_signatures(&mut self, class: &Class) {
        // Constructor is registered under the class name itself.
        if let Some(ctor) = class
            .constructor
            .as_ref()
            .or_else(|| self.automatic_constructors.get(&class.name))
        {
            let ctor = ctor.clone();
            let ctor = &ctor;
            self.named_arg_registry.insert(
                class.name.clone(),
                CallableSignature::from_parameters(&ctor.parameters),
            );
        }

        // Each method is registered under `ClassName::methodName`.
        for method in &class.methods {
            let key = format!("{}::{}", class.name, method.name);
            self.named_arg_registry
                .insert(key, CallableSignature::from_parameters(&method.parameters));
        }
    }

    /// Check whether `args` contains any `NamedArgBinding` expressions.
    fn has_named_args(args: &[Expression]) -> bool {
        args.iter()
            .any(|a| matches!(a, Expression::NamedArgBinding { .. }))
    }

    /// Resolve a mix of positional and named arguments into canonical positional
    /// order, enforcing FUNC008–FUNC011.
    ///
    /// # Arguments
    /// * `callee` — human-readable name of the callee for error messages
    /// * `sig`    — ordered parameter names of the callee
    /// * `args`   — raw argument list from the AST (may contain NamedArgBinding nodes)
    /// * `location` — source location for error reporting
    fn resolve_named_args<'a>(
        callee: &str,
        sig: &'a CallableSignature,
        args: &'a [Expression],
        location: &SourceLocation,
    ) -> Result<Vec<&'a Expression>, CompilerError> {
        let call_arguments: Vec<CallArgument<'_>> = args
            .iter()
            .map(|arg| match arg {
                Expression::NamedArgBinding {
                    label,
                    location: arg_location,
                    ..
                } => CallArgument {
                    label: Some(label.as_str()),
                    location: arg_location,
                },
                _ => CallArgument {
                    label: None,
                    location,
                },
            })
            .collect();
        let has_default: Vec<bool> = sig.param_defaults.iter().map(Option::is_some).collect();
        let slots = match_arguments(
            callee,
            &CalleeParameters {
                names: &sig.param_names,
                has_default: &has_default,
            },
            &call_arguments,
            location,
        )?;

        // A parameter the call leaves out takes its default; trailing ones
        // are dropped so the type checker appends the typed default.
        let used = slots.iter().rposition(Option::is_some).map_or(0, |i| i + 1);
        let mut result = Vec::with_capacity(used);
        for (i, slot) in slots.iter().take(used).enumerate() {
            match (slot, &sig.param_defaults[i]) {
                (Some(arg_index), _) => result.push(&args[*arg_index]),
                (None, Some(default)) => result.push(default),
                (None, None) => unreachable!(
                    "invariant: match_arguments rejects an uncovered required parameter"
                ),
            }
        }
        Ok(result)
    }

    /// Build HIR expressions from a raw argument list, resolving named arguments
    /// to positional order when the signature is known.
    ///
    /// When the signature is `None` (unknown callee — e.g., an imported function or
    /// a built-in), named arguments are not allowed and we emit a FUNC008 error if
    /// any are present.
    fn build_call_args(
        &mut self,
        callee: &str,
        args: &[Expression],
        location: &SourceLocation,
    ) -> Result<Vec<HirExpression>, CompilerError> {
        if !Self::has_named_args(args) {
            // Fast path: no named args; build directly.
            return args
                .iter()
                .map(|a| self.build_expression(a))
                .collect::<Result<Vec<_>, _>>();
        }

        // Look up the callee's signature.
        let sig = self.named_arg_registry.get(callee).cloned();
        match sig {
            None => {
                // Unknown callee — named args not supported (FUNC008).
                Err(CompilerError::semantic_error_with_code(
                    format!(
                        "named arguments are not supported for unknown or built-in \
                         function `{}`; only user-defined functions with known parameter lists \
                         support named arguments",
                        callee
                    ),
                    Some("Remove the named argument labels".to_string()),
                    Some(location.clone()),
                    "FUNC008",
                ))
            }
            Some(sig_owned) => {
                // Resolve to positional order.
                let ordered = Self::resolve_named_args(callee, &sig_owned, args, location)?;
                // Now build each expression in canonical order.
                ordered
                    .iter()
                    .map(|expr| {
                        // Unwrap NamedArgBinding to get the inner value expression.
                        let inner = if let Expression::NamedArgBinding { value, .. } = expr {
                            value.as_ref()
                        } else {
                            *expr
                        };
                        self.build_expression(inner)
                    })
                    .collect::<Result<Vec<_>, _>>()
            }
        }
    }

    // =========================================================================
    // Automatic constructor (decision 2.10, CLS-01..03)
    // =========================================================================

    /// A class that declares no constructor gets one taking its fields in
    /// order, its parent's fields first, under their own names; a field's
    /// starting value is the parameter's default, and a call may name the
    /// arguments. The constructor stores each argument in its field.
    ///
    /// Not built when the class's parent declares a constructor (the child
    /// must declare one and call `base(...)`, CLASS011), when the parent is
    /// not declared in this file, or when the class has no fields.
    fn collect_automatic_constructors(&mut self, program: &Program) -> Result<(), CompilerError> {
        let external = std::mem::take(&mut self.external_classes);
        let result = self.collect_automatic_constructors_with(program, &external);
        self.external_classes = external;
        result
    }

    fn collect_automatic_constructors_with(
        &mut self,
        program: &Program,
        external: &std::collections::HashMap<String, crate::ast::Class>,
    ) -> Result<(), CompilerError> {
        // The file's own classes win over another file's of the same name.
        let mut classes: HashMap<&str, &Class> = external
            .iter()
            .map(|(name, c)| (name.as_str(), c))
            .collect();
        classes.extend(program.classes.iter().map(|c| (c.name.as_str(), c)));
        for class in &program.classes {
            if let Some(constructor) = &class.constructor {
                if constructor.body.is_empty() {
                    self.report_bodyless_constructor(class, constructor, &classes)?;
                }
                continue;
            }
            let Some(fields) = Self::automatic_constructor_fields(class, &classes) else {
                continue;
            };
            if fields.is_empty() {
                continue;
            }
            let parameters = fields
                .iter()
                .map(|field| Parameter {
                    name: field.name.clone(),
                    type_: field.type_.clone(),
                    // An optional field without a starting value holds
                    // `none` (type-system.md §8), so its argument may be
                    // left out.
                    default_value: field.default_value.clone().or_else(|| {
                        matches!(field.type_, crate::ast::Type::Nullable(_))
                            .then(|| crate::ast::Expression::Literal(crate::ast::Value::None))
                    }),
                    default_location: class.location.clone(),
                })
                .collect();
            self.automatic_constructors.insert(
                class.name.clone(),
                Constructor {
                    parameters,
                    body: Vec::new(),
                    location: class.location.clone(),
                },
            );
        }
        Ok(())
    }

    /// A body-less `constructor(...)` (decision 2.10 of batch 2) is the
    /// old form: the automatic constructor stores the fields. The rewrite
    /// removes it when the automatic constructor takes the same arguments,
    /// and otherwise writes the constructor with a body that does what the
    /// old form did (each parameter named like a field stored in it, other
    /// fields at their old zero value).
    fn report_bodyless_constructor(
        &mut self,
        class: &Class,
        constructor: &Constructor,
        classes: &HashMap<&str, &Class>,
    ) -> Result<(), CompilerError> {
        let Some(location) = constructor.location.clone() else {
            return Ok(());
        };
        let kind = Self::bodyless_constructor_rewrite(class, constructor, classes);
        let error = CompilerError::semantic_error_with_code(
            "A constructor without a body was removed: the automatic constructor takes the \
             fields, or write a body"
                .to_string(),
            Some(
                "Remove the line (the automatic constructor takes every field), or write \
                 `constructor(integer startX)` with a body that sets the fields"
                    .to_string(),
            ),
            Some(location.clone()),
            "SYN002",
        );
        if crate::migrate::collector::active() {
            crate::migrate::collector::record("constructor-body", location, kind);
        } else if crate::migrate::rules::enforced("constructor-body") {
            return Err(error);
        }
        Ok(())
    }

    fn bodyless_constructor_rewrite(
        class: &Class,
        constructor: &Constructor,
        classes: &HashMap<&str, &Class>,
    ) -> crate::migrate::collector::SiteKind {
        use crate::migrate::collector::SiteKind;
        let todo = |message: &str| SiteKind::Todo {
            message: message.to_string(),
        };
        if constructor
            .parameters
            .iter()
            .any(|p| p.default_value.is_some())
        {
            return todo("give this constructor a body that sets the fields (its parameters have default values)");
        }
        let params = &constructor.parameters;
        if let Some(fields) = Self::automatic_constructor_fields(class, classes) {
            let same_prefix = params.len() <= fields.len()
                && params
                    .iter()
                    .zip(&fields)
                    .all(|(p, f)| p.name == f.name && p.type_ == f.type_);
            let rest_have_values = fields
                .iter()
                .skip(params.len())
                .all(|f| f.default_value.is_some());
            if same_prefix && rest_have_values {
                return SiteKind::DeleteLine;
            }
        }
        if class.base_class.is_some() {
            return todo(
                "write this constructor with a body that calls `base(...)` and sets the fields",
            );
        }
        let field_names: HashSet<&str> = class.fields.iter().map(|f| f.name.as_str()).collect();
        let param_name = |name: &str| {
            if field_names.contains(name) {
                format!("{name}Value")
            } else {
                name.to_string()
            }
        };
        let header = format!(
            "constructor({})",
            params
                .iter()
                .map(|p| format!("{} {}", p.type_, param_name(&p.name)))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let mut lines = vec![header];
        for param in params {
            if field_names.contains(param.name.as_str()) {
                lines.push(format!("\t{} = {}", param.name, param_name(&param.name)));
            }
        }
        for field in &class.fields {
            if field.is_static
                || field.default_value.is_some()
                || params.iter().any(|p| p.name == field.name)
            {
                continue;
            }
            let zero = match &field.type_ {
                Type::Integer | Type::IntegerSized { .. } => "0".to_string(),
                Type::Number | Type::NumberSized { .. } => "0.0".to_string(),
                Type::String => "\"\"".to_string(),
                Type::Boolean => "false".to_string(),
                Type::List(..) => "[]".to_string(),
                Type::Pairs(..) => "{}".to_string(),
                Type::Nullable(_) => "none".to_string(),
                _ => {
                    return todo(&format!(
                        "write this constructor with a body that sets `{}`",
                        field.name
                    ))
                }
            };
            lines.push(format!("\t{} = {zero}", field.name));
        }
        if lines.len() == 1 {
            return SiteKind::DeleteLine;
        }
        SiteKind::ReplaceLine { lines }
    }

    /// The fields an automatic constructor of `class` takes, parent's
    /// first; `None` when the class gets no automatic constructor.
    fn automatic_constructor_fields(
        class: &Class,
        classes: &HashMap<&str, &Class>,
    ) -> Option<Vec<crate::ast::Field>> {
        let mut chain = vec![class];
        let mut current = class;
        while let Some(parent_name) = &current.base_class {
            let parent = classes.get(parent_name.as_str())?;
            if parent.constructor.is_some() || chain.iter().any(|c| c.name == parent.name) {
                return None;
            }
            chain.push(parent);
            current = parent;
        }
        Some(
            chain
                .iter()
                .rev()
                .flat_map(|c| c.fields.iter().filter(|f| !f.is_static).cloned())
                .collect(),
        )
    }

    /// CLASS012: a written constructor sets every field of its class that
    /// has no starting value, on every path through its body (decision
    /// 2.10, CLS-03). A path that ends with `error(...)` sets nothing.
    fn check_constructor_sets_fields(
        &self,
        class: &Class,
        constructor: &Constructor,
    ) -> Result<(), CompilerError> {
        let required: Vec<&str> = class
            .fields
            .iter()
            .filter(|f| {
                !f.is_static
                    && f.default_value.is_none()
                    && list_behavior_of(&f.type_) == ListBehavior::Default
            })
            .map(|f| f.name.as_str())
            .collect();
        if required.is_empty() || constructor.body.is_empty() {
            return Ok(());
        }
        let mut missing: Vec<&str> = Vec::new();
        let set = Self::fields_set_by(&constructor.body, &required, HashSet::new(), &mut missing);
        if let FieldsSet::Set(set) = set {
            missing.extend(required.iter().filter(|f| !set.contains(**f)).copied());
        }
        let Some(first) = required.iter().find(|f| missing.contains(f)) else {
            return Ok(());
        };
        Err(CompilerError::semantic_error_with_code(
            format!(
                "The constructor of '{}' does not set field '{}' on every path",
                class.name, first
            ),
            Some(format!(
                "Set `{first}` in every branch of the constructor, or give the field a starting \
                 value (`{} {first} = ...`)",
                class
                    .fields
                    .iter()
                    .find(|f| f.name == *first)
                    .map(|f| f.type_.to_string())
                    .unwrap_or_default()
            )),
            constructor
                .location
                .clone()
                .or_else(|| class.location.clone()),
            "CLASS012",
        ))
    }

    /// The `required` fields set after `statements` run, starting from
    /// `set`. A `return` that leaves a field unset adds it to `missing`.
    fn fields_set_by<'f>(
        statements: &[Statement],
        required: &[&'f str],
        mut set: HashSet<&'f str>,
        missing: &mut Vec<&'f str>,
    ) -> FieldsSet<'f> {
        let mut shadowed: HashSet<&str> = HashSet::new();
        for statement in statements {
            match statement {
                Statement::VariableDecl { name, .. } => {
                    shadowed.insert(name.as_str());
                }
                Statement::Assignment { target, .. } => {
                    let field = match target {
                        AssignmentTarget::Variable(name) if !shadowed.contains(name.as_str()) => {
                            Some(name.as_str())
                        }
                        AssignmentTarget::Property { object, path }
                            if object == "this" && path.len() == 1 =>
                        {
                            Some(path[0].as_str())
                        }
                        _ => None,
                    };
                    if let Some(field) = field.and_then(|f| required.iter().find(|r| **r == f)) {
                        set.insert(field);
                    }
                }
                Statement::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    let then_set = Self::fields_set_by(then_branch, required, set.clone(), missing);
                    let else_set = match else_branch {
                        Some(branch) => Self::fields_set_by(branch, required, set.clone(), missing),
                        None => FieldsSet::Set(set.clone()),
                    };
                    set = match (then_set, else_set) {
                        (FieldsSet::Ends, FieldsSet::Ends) => return FieldsSet::Ends,
                        (FieldsSet::Ends, FieldsSet::Set(s))
                        | (FieldsSet::Set(s), FieldsSet::Ends) => s,
                        (FieldsSet::Set(a), FieldsSet::Set(b)) => {
                            a.intersection(&b).copied().collect()
                        }
                    };
                }
                Statement::Return { .. } => {
                    missing.extend(required.iter().filter(|f| !set.contains(**f)).copied());
                    return FieldsSet::Ends;
                }
                Statement::Error { .. } => return FieldsSet::Ends,
                _ => {}
            }
        }
        FieldsSet::Set(set)
    }

    // =========================================================================
    // The file's `constant:` section (decision 3.1, APB-07, FS-04)
    // =========================================================================

    /// Work out the file's top-level `constant:` values. Each is fixed at
    /// build time: its value uses only literals, operators and the constants
    /// above it (SEM029 otherwise). A constant holds an `integer`, `number`,
    /// `string` or `boolean`. A read of the constant is replaced by its value.
    fn collect_file_constants(&mut self, program: &Program) -> Result<(), CompilerError> {
        let sections = program.statements.iter().filter_map(|s| match s {
            Statement::ConstantApplyBlock {
                constants,
                location,
            } => Some((constants, location)),
            _ => None,
        });
        for (constants, location) in sections {
            for constant in constants {
                let location = location.clone();
                let not_fixed = |detail: String| {
                    CompilerError::semantic_error_with_code(
                        format!(
                            "Constant '{}' must be fixed at build time: {}",
                            constant.name, detail
                        ),
                        Some(
                            "A constant's value uses only literals, operators and the constants \
                             above it. Use a state variable or a function for a value known \
                             only when the program runs."
                                .to_string(),
                        ),
                        location.clone(),
                        "SEM029",
                    )
                };
                if self.file_constants.contains_key(&constant.name) {
                    return Err(CompilerError::semantic_error_with_code(
                        format!("Constant '{}' is declared twice", constant.name),
                        None,
                        location,
                        "SEM003",
                    ));
                }
                let value = match self.constant_value(&constant.value) {
                    Ok(value) => value,
                    Err(detail) => return Err(not_fixed(detail)),
                };
                let value = match (&constant.type_, value) {
                    (Type::Integer, v @ Value::Integer(_))
                    | (Type::Number, v @ Value::Number(_))
                    | (Type::String, v @ Value::String(_))
                    | (Type::Boolean, v @ Value::Boolean(_)) => v,
                    (Type::Number, Value::Integer(n)) => Value::Number(n as f64),
                    (Type::Integer | Type::Number | Type::String | Type::Boolean, other) => {
                        return Err(CompilerError::semantic_error_with_code(
                            format!(
                                "Constant '{}' is declared {} but its value is {}",
                                constant.name,
                                constant.type_,
                                Self::constant_value_type(&other)
                            ),
                            None,
                            location,
                            "SEM001",
                        ));
                    }
                    (other, _) => {
                        return Err(not_fixed(format!(
                            "a constant holds an integer, number, string or boolean, not {other}"
                        )))
                    }
                };
                self.file_constants.insert(constant.name.clone(), value);
            }
        }
        Ok(())
    }

    fn constant_value_type(value: &Value) -> &'static str {
        match value {
            Value::Integer(_) | Value::UnsignedInteger(_) => "an integer",
            Value::Number(_) => "a number",
            Value::String(_) => "a string",
            Value::Boolean(_) => "a boolean",
            _ => "not a single value",
        }
    }

    /// The build-time value of a constant's expression, or why it has none.
    fn constant_value(&self, expression: &Expression) -> Result<Value, String> {
        match expression {
            Expression::Literal(
                value @ (Value::Integer(_)
                | Value::Number(_)
                | Value::String(_)
                | Value::Boolean(_)),
            ) => Ok(value.clone()),
            Expression::Variable(name) => self
                .file_constants
                .get(name)
                .cloned()
                .ok_or_else(|| format!("'{name}' is not a constant declared above it")),
            Expression::Unary(UnaryOperator::Negate, operand) => {
                match self.constant_value(operand)? {
                    Value::Integer(n) => n
                        .checked_neg()
                        .map(Value::Integer)
                        .ok_or_else(|| "the value does not fit in an integer".to_string()),
                    Value::Number(n) => Ok(Value::Number(-n)),
                    _ => Err("`-` needs a number".to_string()),
                }
            }
            Expression::Unary(UnaryOperator::Not, operand) => match self.constant_value(operand)? {
                Value::Boolean(b) => Ok(Value::Boolean(!b)),
                _ => Err("`not` needs a boolean".to_string()),
            },
            Expression::Binary(left, operator, right, ..) => {
                let left = self.constant_value(left)?;
                let right = self.constant_value(right)?;
                Self::fold_constant(left, operator, right)
            }
            _ => Err("it is computed when the program runs".to_string()),
        }
    }

    fn fold_constant(
        left: Value,
        operator: &BinaryOperator,
        right: Value,
    ) -> Result<Value, String> {
        use BinaryOperator as Op;
        let overflow = || "the value does not fit in an integer".to_string();
        Ok(match (left, right) {
            (Value::Integer(a), Value::Integer(b)) => match operator {
                Op::Add => Value::Integer(a.checked_add(b).ok_or_else(overflow)?),
                Op::Subtract => Value::Integer(a.checked_sub(b).ok_or_else(overflow)?),
                Op::Multiply => Value::Integer(a.checked_mul(b).ok_or_else(overflow)?),
                Op::Divide | Op::Modulo if b == 0 => return Err("it divides by zero".to_string()),
                Op::Divide => Value::Integer(a.checked_div(b).ok_or_else(overflow)?),
                Op::Modulo => Value::Integer(a.checked_rem(b).ok_or_else(overflow)?),
                Op::Power => {
                    let exponent = u32::try_from(b)
                        .map_err(|_| "an integer power needs a whole exponent of 0 or more")?;
                    Value::Integer(a.checked_pow(exponent).ok_or_else(overflow)?)
                }
                Op::Equal => Value::Boolean(a == b),
                Op::NotEqual => Value::Boolean(a != b),
                Op::Less => Value::Boolean(a < b),
                Op::Greater => Value::Boolean(a > b),
                Op::LessEqual => Value::Boolean(a <= b),
                Op::GreaterEqual => Value::Boolean(a >= b),
                _ => return Err("the operator does not apply to integers".to_string()),
            },
            (Value::Integer(a), Value::Number(b)) => {
                return Self::fold_constant(Value::Number(a as f64), operator, Value::Number(b))
            }
            (Value::Number(a), Value::Integer(b)) => {
                return Self::fold_constant(Value::Number(a), operator, Value::Number(b as f64))
            }
            (Value::Number(a), Value::Number(b)) => match operator {
                Op::Add => Value::Number(a + b),
                Op::Subtract => Value::Number(a - b),
                Op::Multiply => Value::Number(a * b),
                Op::Divide => Value::Number(a / b),
                Op::Modulo => Value::Number(a % b),
                Op::Power => Value::Number(a.powf(b)),
                Op::Equal => Value::Boolean(a == b),
                Op::NotEqual => Value::Boolean(a != b),
                Op::Less => Value::Boolean(a < b),
                Op::Greater => Value::Boolean(a > b),
                Op::LessEqual => Value::Boolean(a <= b),
                Op::GreaterEqual => Value::Boolean(a >= b),
                _ => return Err("the operator does not apply to numbers".to_string()),
            },
            (Value::String(a), Value::String(b)) => match operator {
                Op::Add => Value::String(a + &b),
                Op::Equal => Value::Boolean(a == b),
                Op::NotEqual => Value::Boolean(a != b),
                _ => return Err("the operator does not apply to text".to_string()),
            },
            (Value::Boolean(a), Value::Boolean(b)) => match operator {
                Op::And => Value::Boolean(a && b),
                Op::Or => Value::Boolean(a || b),
                Op::Equal => Value::Boolean(a == b),
                Op::NotEqual => Value::Boolean(a != b),
                _ => return Err("the operator does not apply to booleans".to_string()),
            },
            _ => return Err("the operator does not apply to these values".to_string()),
        })
    }

    /// SEM003: `name` is declared again in the file that has a constant of
    /// that name. A read of a constant is its value, so the name has one
    /// meaning in the whole file.
    fn check_not_constant_name(
        &self,
        name: &str,
        what: &str,
        location: Option<SourceLocation>,
    ) -> Result<(), CompilerError> {
        if !self.file_constants.contains_key(name) {
            return Ok(());
        }
        Err(CompilerError::semantic_error_with_code(
            format!("{what} '{name}' has the name of a constant of this file"),
            Some("Choose another name; the constant keeps its name in the whole file.".to_string()),
            location,
            "SEM003",
        ))
    }

    /// Read the file's `build:` block: whether `stripChecks = true` removes
    /// the `after` and `always` contract checks (decision 2.8, CON-12).
    /// `build:` appears at most once, before `start:`.
    fn resolve_build_setting(&self, program: &Program) -> Result<bool, CompilerError> {
        let mut builds = program.statements.iter().filter_map(|s| match s {
            Statement::BuildBlock {
                strip_checks,
                location,
            } => Some((*strip_checks, location)),
            _ => None,
        });
        let first = builds.next();
        if let Some((_, location)) = builds.next() {
            return Err(CompilerError::syntax_error_with_code(
                "A file has at most one `build:` block",
                Some("Merge the settings into the first `build:` block.".to_string()),
                location.clone(),
                "SYN007",
            ));
        }
        let Some((strip_checks, build_location)) = first else {
            return Ok(false);
        };

        if let (Some(start), Some(build)) = (
            program
                .start_function
                .as_ref()
                .and_then(|f| f.location.as_ref()),
            build_location.as_ref(),
        ) {
            if build.file == start.file && build.line > start.line {
                return Err(CompilerError::syntax_error_with_code(
                    "`build:` must appear before `start:`",
                    Some("Move the `build:` block above `start:`.".to_string()),
                    build_location.clone(),
                    "SYN007",
                ));
            }
        }
        Ok(strip_checks)
    }

    /// Validate that the five core program sections appear in the required order:
    /// import → start → state → class → functions.
    ///
    /// Auxiliary items (watch, screen, framework, apply, private) are exempt from
    /// this ordering rule, as defined by foundation/spec/grammar.ebnf §6 "TOP-LEVEL DECLARATIONS".
    ///
    /// Returns `Err` with a descriptive `CompilerError` if a core section appears
    /// before a section that is supposed to precede it.
    fn validate_section_order(program: &Program) -> Result<(), CompilerError> {
        /// Numeric rank for the five ordered sections.  Auxiliary sections
        /// return `None` and are skipped during the scan.
        fn section_rank(stmt: &Statement) -> Option<(u8, &'static str, Option<SourceLocation>)> {
            match stmt {
                Statement::Import { location, .. } => Some((0, "import", location.clone())),
                // Auxiliary — exempt from ordering.
                Statement::ScreenBlockStmt { .. } | Statement::FrameworkBlock { .. } => None,
                _ => None,
            }
        }

        let mut highest_rank_seen: i8 = -1;
        let mut highest_name_seen: &'static str = "";

        for stmt in &program.statements {
            if let Some((rank, name, loc)) = section_rank(stmt) {
                if (rank as i8) < highest_rank_seen {
                    // This section appears after a section with a higher rank — violation.
                    let order_str = "import → start → state → class → functions";
                    return Err(CompilerError::syntax_error(
                        format!(
                            "'{name}' section must appear before '{highest_name_seen}' section \
                             (spec requires: {order_str})"
                        ),
                        Some(format!(
                            "Move the '{name}:' block so it appears before '{highest_name_seen}:'"
                        )),
                        loc,
                    ));
                }
                if (rank as i8) > highest_rank_seen {
                    highest_rank_seen = rank as i8;
                    highest_name_seen = name;
                }
            }
        }

        Ok(())
    }

    /// A state initializer the WASM global section can hold directly: a
    /// numeric, boolean or string literal (strings point into the data section).
    fn is_constant_state_initializer(init: &Expression) -> bool {
        matches!(init, Expression::Literal(value) if Self::is_constant_state_value(value))
    }

    /// A literal value a WASM global can be initialized with directly.
    pub(crate) fn is_constant_state_value(value: &Value) -> bool {
        matches!(
            value,
            Value::Integer(_) | Value::Number(_) | Value::Boolean(_) | Value::String(_)
        )
    }

    /// Lower one `import:` item. File path imports (`"./module.cln"`) are
    /// resolved by the multi-file compiler before HIR is built, so they yield
    /// nothing here.
    ///
    ///   `Math`              → module `Math`, every item
    ///   `math.sqrt`         → module `math`, item `sqrt`
    ///   `Utils as U`        → module `Utils` called as `U`
    ///   `Json.decode as jd` → item `decode` of `Json`, also called as `jd`
    fn build_import(item: &crate::ast::ImportItem, location: &SourceLocation) -> Option<HirImport> {
        if item.is_file_import {
            return None;
        }
        let (module_name, items) = match item.name.split_once('.') {
            Some((module, symbol)) => (module.to_string(), Some(vec![symbol.to_string()])),
            None => (item.name.clone(), None),
        };
        Some(HirImport {
            module_name,
            items,
            alias: item.alias.clone(),
            location: location.clone(),
        })
    }

    /// Build HIR from an AST program
    pub fn build_hir(&mut self, program: Program) -> Result<HirValidationResult, CompilerError> {
        // `later r = api.*(...)`: split the functions at each `later` (later_cps.rs).
        let mut program = program;
        // `validator` blocks become classes (libraries/validator.md).
        self.validator_fields = super::validator_gen::expand(&mut program)?;
        super::later_cps::transform_program(&mut program)?;
        // Enforce the spec-mandated section ordering before any other processing.
        Self::validate_section_order(&program)?;
        let strip_checks = self.resolve_build_setting(&program)? || self.release_mode;
        self.collect_file_constants(&program)?;
        self.collect_automatic_constructors(&program)?;

        // Pre-scan phase: populate the named-argument signature registry so that
        // named args can be validated and reordered when expressions are lowered.
        self.prescan_signatures(&program);

        // Pre-scan state declarations so that `reset` statements lowered later
        // can expand inline to assignments of the declared initial values
        // (grammar.ebnf reset_statement = "reset" , ( "state" | identifier )).
        let state_decl_infos = |block: &crate::ast::StateBlock| -> Vec<StateDeclInfo> {
            block
                .declarations
                .iter()
                .map(|decl| StateDeclInfo {
                    name: decl.name.clone(),
                    initializer: decl.initializer.clone(),
                    list_behavior: list_behavior_of(&decl.type_),
                })
                .collect()
        };
        if let Some(state_block) = &program.state {
            self.state_decls = state_decl_infos(state_block);
        }
        for stmt in &program.screen_blocks {
            if let Statement::ScreenBlockStmt {
                name,
                state: Some(screen_state),
                ..
            } = stmt
            {
                self.screen_state_decls
                    .insert(name.clone(), state_decl_infos(screen_state));
            }
        }

        let mut functions = Vec::new();
        let mut classes = Vec::new();
        let mut start_function = None;
        let mut imports = Vec::new();
        let mut tests: Vec<HirTest> = Vec::new();
        // Process top-level statements
        for statement in &program.statements {
            match statement {
                Statement::Import {
                    imports: import_list,
                    location,
                } => {
                    let loc = location.clone().unwrap_or_default();
                    imports.extend(
                        import_list
                            .iter()
                            .filter_map(|item| Self::build_import(item, &loc)),
                    );
                }
                // A `validator` block became its class before the build
                // (`super::validator_gen`).
                Statement::ValidatorDeclaration { .. } => {}
                Statement::FrameworkBlock { name, location, .. } => {
                    // COMPILER-IMPLICIT-PLUGIN-ACTIVATION (dashboard fp 73cfeba24d14).
                    // A FrameworkBlock reaching HIR construction means the expander was
                    // skipped (no plugin_registry — i.e. no `plugins:` declaration) or
                    // an installed plugin didn't claim the block. Either way, no
                    // downstream stage handles it, so we must fail here instead of
                    // silently dropping the block and compiling a program that's
                    // missing the feature the author asked for.
                    //
                    // Some names are common typos or aliases users try when they mean
                    // `plugins:`. Give a targeted hint instead of the generic message
                    // so `target:\n\tframe.server` (PLUGIN-DISCOVERY-TARGET-BLOCK,
                    // fp 590e61575e58) points the author at the real declaration form.
                    //
                    // A block named after one of the file's functions is a function
                    // apply block, a statement (grammar.ebnf `function_apply_block`).
                    // The parser rejects every other apply block form at the top level.
                    if program.functions.iter().any(|f| f.name == *name) {
                        return Err(CompilerError::syntax_error_with_code(
                            format!(
                                "An apply block like `{name}:` must be inside `start:` or \
                                 a function body"
                            ),
                            Some(format!(
                                "Move the `{name}:` block into the body that uses the values."
                            )),
                            location.clone(),
                            "SYN002",
                        ));
                    }
                    let looks_like_plugins_alias = matches!(
                        name.as_str(),
                        "target" | "targets" | "plugin" | "uses" | "requires"
                    );
                    let (msg, help) = if looks_like_plugins_alias {
                        (
                            format!(
                                "'{name}:' is not a Clean Language block header. \
                                 The libraries a file uses are named on one line, \
                                 `libraries: server, data`, as its first section.",
                            ),
                            format!(
                                "Replace `{name}:` with `libraries:` and list the library \
                                 names on the same line, separated by commas.",
                            ),
                        )
                    } else {
                        (
                            format!(
                                "No library handles block '{name}:'. Name the owning \
                                 library in the file's `libraries:` line (e.g. \
                                 `libraries: canvas`) or remove the block.",
                            ),
                            format!(
                                "Add a `libraries:` line, the file's first section, naming \
                                 the library that owns '{name}:'.",
                            ),
                        )
                    };
                    // A block no library handles is PLUGIN023 (gap BH-04);
                    // a misspelled `libraries:` header is a syntax error.
                    return Err(CompilerError::syntax_error_with_code(
                        msg,
                        Some(help),
                        location.clone(),
                        if looks_like_plugins_alias {
                            "SYN002"
                        } else {
                            "PLUGIN023"
                        },
                    ));
                }
                // `build: stripChecks = ...` is read by `resolve_build_setting`,
                // the `constant:` section by `collect_file_constants`.
                Statement::BuildBlock { .. } | Statement::ConstantApplyBlock { .. } => {}
                other => {
                    return Err(CompilerError::syntax_error(
                        format!(
                            "{} is not allowed at the top level of a program",
                            Self::statement_kind_name(other)
                        ),
                        None,
                        other.location().cloned(),
                    ));
                }
            }
        }

        // Process imports from program.imports (top-level import declarations)
        // The parser stores `import:` blocks in program.imports, not in statements.
        // The items carry no source position of their own.
        let unknown = SourceLocation::default();
        imports.extend(
            program
                .imports
                .iter()
                .filter_map(|item| Self::build_import(item, &unknown)),
        );

        // Process standalone functions from program.functions
        for func in &program.functions {
            let hir_func = self.build_function(func)?;
            if func.name == "start" {
                Self::set_start_function(&mut start_function, hir_func)?;
            } else {
                functions.push(hir_func);
            }
        }

        // Process classes from program.classes
        for class in &program.classes {
            classes.push(self.build_class(class)?);
        }

        // Lower top-level capability declarations (`can Name:`).
        // See Clean Language Specification §Capabilities and grammar.ebnf §6.4a.
        let mut capabilities: Vec<HirCapability> = Vec::new();
        for cap in &program.capabilities {
            capabilities.push(self.build_capability(cap)?);
        }

        // Handle the start function if it exists
        if let Some(start_func) = &program.start_function {
            let hir_func = self.build_function(start_func)?;
            Self::set_start_function(&mut start_function, hir_func)?;
        }

        // Process test cases from program.tests (parser stores them directly, not in statements).
        // Each TestCase becomes a HirTest whose body is a single Return(lhs == rhs).
        for (idx, test_case) in program.tests.iter().enumerate() {
            let test_loc = test_case.location.clone().unwrap_or_default();
            match &test_case.kind {
                crate::ast::TestCaseKind::Expression {
                    test_expression,
                    expected_value,
                    text,
                } => {
                    let body = self.build_expression_test_body(
                        test_expression,
                        expected_value,
                        test_loc.clone(),
                    )?;
                    // A test's name is its description, or the test as
                    // written when it has none; a named one-line test is
                    // shown as `description: test` (TST-06). The name a
                    // `cln test` filter matches and the label shown are
                    // kept apart by TEST_LABEL_SEPARATOR.
                    let name = match &test_case.description {
                        Some(description) => format!(
                            "{description}{}{description}: {text}",
                            crate::ast::TEST_LABEL_SEPARATOR
                        ),
                        None => text.clone(),
                    };
                    tests.push(HirTest {
                        name,
                        description: test_case.description.clone(),
                        body,
                        is_endpoint: false,
                        location: test_loc,
                    });
                }
                crate::ast::TestCaseKind::Body { statements } => {
                    let body = self.build_body_test(statements, test_loc.clone())?;
                    let name = test_case
                        .description
                        .clone()
                        .unwrap_or_else(|| format!("test_{idx}"));
                    tests.push(HirTest {
                        name,
                        description: test_case.description.clone(),
                        body,
                        is_endpoint: false,
                        location: test_loc,
                    });
                }
                // An endpoint test (TST-07) was removed: the parser reports
                // it (a to-do under `cln migrate`), so it builds no test.
                crate::ast::TestCaseKind::Endpoint(_) => {}
            }
        }

        // Process state block if present
        let state = if let Some(ast_state) = &program.state {
            Some(self.build_state_block(ast_state)?)
        } else {
            None
        };

        // Process watch blocks
        let watch_blocks = program
            .watch_blocks
            .iter()
            .map(|wb| self.build_watch_block(wb))
            .collect::<Result<Vec<_>, _>>()?;

        // Process external functions (WASM imports)
        let externals = program
            .externals
            .iter()
            .map(|ext| self.build_external_function(ext))
            .collect::<Result<Vec<_>, _>>()?;

        // Process screen blocks (each has its own local state scope for SCOPE005)
        let mut screen_blocks: Vec<crate::hir::HirScreenBlock> = Vec::new();
        for stmt in &program.screen_blocks {
            if let crate::ast::Statement::ScreenBlockStmt {
                name,
                state: screen_state,
                watch_blocks: screen_watches,
                functions: screen_fns,
                location,
            } = stmt
            {
                let hir_state = if let Some(ast_state) = screen_state {
                    Some(self.build_state_block(ast_state)?)
                } else {
                    None
                };
                let hir_watches = screen_watches
                    .iter()
                    .map(|wb| self.build_watch_block(wb))
                    .collect::<Result<Vec<_>, _>>()?;
                // A screen's functions live in the screen's own namespace
                // (`Screen.fn`), so two screens may both declare `render()`.
                // owner_screen lets the resolver enforce SCOPE005 and resolve
                // unqualified names inside the body against the screen first.
                // The functions join the global function list so they are
                // compiled and callable as `Screen.fn(...)`.
                for screen_fn in screen_fns {
                    self.current_screen = Some(name.clone());
                    let built = self.build_function(screen_fn);
                    self.current_screen = None;
                    let mut hir_fn = built?;
                    hir_fn.name = format!("{}.{}", name, hir_fn.name);
                    hir_fn.owner_screen = Some(name.clone());
                    functions.push(hir_fn);
                }
                screen_blocks.push(crate::hir::HirScreenBlock {
                    name: name.clone(),
                    state: hir_state,
                    watch_blocks: hir_watches,
                    location: location.clone().unwrap_or_default(),
                });
            }
        }

        // A state initializer that is not a scalar or string literal (a call,
        // a list, an expression over other values) cannot be encoded in the
        // WASM global's constant initializer. Evaluate it at the top of start
        // so the variable holds its declared value before any other code runs.
        // A file without `start:` (a component file whose state a plugin
        // emitted, a module of shared state) gets a start of its own holding
        // only these statements; the multi-file build calls it from the
        // entry's start, also in a browser build (`state_init_prefix`).
        // Before, such state stayed 0 and was used as an object at address 0.
        let needs_state_init = program.state.as_ref().is_some_and(|state| {
            state
                .declarations
                .iter()
                .any(|decl| !Self::is_constant_state_initializer(&decl.initializer))
        });
        if needs_state_init && start_function.is_none() {
            start_function = Some(HirFunction {
                name: "start".to_string(),
                parameters: Vec::new(),
                return_type: None,
                body: HirBlock {
                    statements: Vec::new(),
                    location: SourceLocation::default(),
                },
                is_start: true,
                is_private: false,
                owner_screen: None,
                location: SourceLocation::default(),
            });
        }
        if let (Some(ast_state), Some(ref mut start_fn)) = (&program.state, &mut start_function) {
            let mut state_init = Vec::new();
            for decl in &ast_state.declarations {
                if Self::is_constant_state_initializer(&decl.initializer) {
                    continue;
                }
                let loc = decl.location.clone().unwrap_or_default();
                state_init.push(HirStatement::Assignment {
                    target: HirLValue::Variable {
                        name: decl.name.clone(),
                        location: loc.clone(),
                    },
                    value: self.build_expression(&decl.initializer)?,
                    location: loc.clone(),
                });
                let behavior = list_behavior_of(&decl.type_);
                if behavior != ListBehavior::Default {
                    state_init.push(self.make_set_behavior_stmt(&decl.name, behavior, loc));
                }
            }
            state_init.append(&mut start_fn.body.statements);
            start_fn.body.statements = state_init;
        }

        let hir_program = HirProgram {
            functions,
            classes,
            start_function,
            imports,
            tests,
            state,
            watch_blocks,
            externals,
            screen_blocks,
            capabilities,
            strip_checks,
            location: program.location.unwrap_or_default(),
        };

        Ok(HirValidationResult {
            hir: hir_program,
            warnings: self.warnings.clone(),
            type_inference_count: self.type_inference_counter,
        })
    }

    /// Convert AST function to HIR function
    fn build_function(&mut self, func: &Function) -> Result<HirFunction, CompilerError> {
        let mut parameters = func
            .parameters
            .iter()
            .map(|param| self.build_parameter(param))
            .collect::<Result<Vec<_>, _>>()?;
        // A parameter without a location of its own is reported at its
        // function (compiler-old #158).
        Self::locate_parameters(&mut parameters, func.location.as_ref());

        let return_type = if func.return_type == Type::Void {
            None
        } else {
            Some(self.build_type(&func.return_type)?)
        };

        let outer_return = self.current_return_type.replace(func.return_type.clone());
        let body = self.build_block(&func.body);
        self.current_return_type = outer_return;
        let body = body?;

        Ok(HirFunction {
            name: func.name.clone(),
            parameters,
            return_type,
            body,
            is_start: func.name == "start",
            is_private: func.visibility == crate::ast::Visibility::Private,
            owner_screen: None, // Set to Some(screen_name) when building screen functions
            location: func.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST external function to HIR external function
    fn build_external_function(
        &mut self,
        ext: &crate::ast::ExternalFunction,
    ) -> Result<HirExternalFunction, CompilerError> {
        let mut parameters = ext
            .parameters
            .iter()
            .map(|param| self.build_parameter(param))
            .collect::<Result<Vec<_>, _>>()?;
        // A parameter without a location of its own is reported at its
        // function (compiler-old #158).
        Self::locate_parameters(&mut parameters, ext.location.as_ref());

        let return_type = self.build_type(&ext.return_type)?;

        Ok(HirExternalFunction {
            name: ext.name.clone(),
            parameters,
            return_type,
            module: ext.module.clone(),
            location: ext.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST class to HIR class
    fn build_class(&mut self, class: &Class) -> Result<HirClass, CompilerError> {
        // Field initializers and `always:` conditions carry no position of
        // their own; they report at the class declaration.
        let outer_location = self.statement_location.clone();
        if let Some(loc) = class
            .location
            .as_ref()
            .filter(|loc| loc.line > 0 && !loc.file.starts_with('<'))
        {
            self.statement_location = Some(loc.clone());
        }
        let result = self.build_class_inner(class);
        self.statement_location = outer_location;
        result
    }

    fn build_class_inner(&mut self, class: &Class) -> Result<HirClass, CompilerError> {
        let class_location = class.location.clone().unwrap_or_default();
        let fields = class
            .fields
            .iter()
            .map(|field| self.build_field(field, &class_location))
            .collect::<Result<Vec<_>, _>>()?;

        let constructor = if let Some(ctor) = &class.constructor {
            self.check_constructor_sets_fields(class, ctor)?;
            Some(self.build_constructor(ctor, &class.fields)?)
        } else if let Some(ctor) = self.automatic_constructors.get(&class.name).cloned() {
            // The automatic constructor stores its own fields and hands the
            // parent's to the parent's automatic constructor, which may
            // set private fields the child cannot reach.
            let mut constructor = self.build_constructor(&ctor, &class.fields)?;
            let own = class.fields.iter().filter(|f| !f.is_static).count();
            let inherited = ctor.parameters.len() - own;
            if class.base_class.is_some() && inherited > 0 {
                let location = constructor.location.clone();
                let arguments = ctor.parameters[..inherited]
                    .iter()
                    .map(|p| HirExpression::Variable {
                        name: p.name.clone(),
                        location: location.clone(),
                    })
                    .collect();
                constructor.body.statements.insert(
                    0,
                    HirStatement::Expression {
                        expression: HirExpression::BaseCall {
                            arguments,
                            location: location.clone(),
                        },
                        location,
                    },
                );
            }
            constructor.is_automatic = true;
            Some(constructor)
        } else {
            None
        };

        let methods = class
            .methods
            .iter()
            .map(|method| self.build_method(method))
            .collect::<Result<Vec<_>, _>>()?;

        // Build class always: block expressions
        let invariants = class
            .invariants
            .iter()
            .map(|invariant| -> Result<_, CompilerError> {
                Ok(crate::ast::SourcedCondition {
                    condition: self.build_expression(&invariant.condition)?,
                    text: invariant.text.clone(),
                    line: invariant.line,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;

        Ok(HirClass {
            name: class.name.clone(),
            // Populate generic type parameters from the AST class definition
            type_parameters: class.type_parameters.clone(),
            parent: class.base_class.clone(),
            fields,
            constructor,
            methods,
            invariants,
            capabilities: class.capabilities.clone(),
            location: class.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST field to HIR field
    fn build_field(
        &mut self,
        field: &crate::ast::Field,
        location: &SourceLocation,
    ) -> Result<HirField, CompilerError> {
        self.check_not_constant_name(&field.name, "Field", Some(location.clone()))?;
        let field_type = self.build_type(&field.type_)?;
        let list_behavior = list_behavior_of(&field.type_);
        let initializer = match &field.default_value {
            Some(init) => Some(self.build_expression(init)?),
            // A behavior modifier lives in the list's header, so the field
            // needs a list from construction on: it starts empty.
            None if list_behavior != ListBehavior::Default => Some(HirExpression::Array {
                elements: Vec::new(),
                element_type: HirType::Void,
                location: location.clone(),
            }),
            None => None,
        };

        Ok(HirField {
            name: field.name.clone(),
            field_type,
            initializer,
            is_private: field.visibility == crate::ast::Visibility::Private,
            list_behavior,
            location: location.clone(),
        })
    }

    /// Convert AST constructor to HIR constructor
    fn build_constructor(
        &mut self,
        ctor: &Constructor,
        class_fields: &[crate::ast::Field],
    ) -> Result<HirConstructor, CompilerError> {
        let mut parameters = ctor
            .parameters
            .iter()
            .map(|param| self.build_parameter(param))
            .collect::<Result<Vec<_>, _>>()?;
        // A parameter without a location of its own is reported at its
        // function (compiler-old #158).
        Self::locate_parameters(&mut parameters, ctor.location.as_ref());

        let mut body = self.build_block(&ctor.body)?;

        // A constructor without a body stores each parameter named like a
        // field in that field (15-classes-and-objects.md:
        // `constructor(integer x, integer y)`).
        let stores_parameters = ctor.body.is_empty();
        if stores_parameters {
            let mut auto_assignments = Vec::new();

            for param in &ctor.parameters {
                // Check if there's a field with matching name
                if let Some(_field) = class_fields.iter().find(|f| f.name == param.name) {
                    // Generate: this.field = parameter (the parameter shadows
                    // the field by name)
                    let assignment = HirStatement::Assignment {
                        target: HirLValue::FieldAccess {
                            object: Box::new(HirExpression::Variable {
                                name: "this".to_string(),
                                location: SourceLocation::default(),
                            }),
                            field: param.name.clone(),
                            location: SourceLocation::default(),
                        },
                        value: HirExpression::Variable {
                            name: param.name.clone(),
                            location: SourceLocation::default(),
                        },
                        location: SourceLocation::default(),
                    };
                    auto_assignments.push(assignment);
                }
            }

            body.statements = auto_assignments;
        }

        Ok(HirConstructor {
            parameters,
            body,
            stores_parameters,
            is_automatic: false,
            location: ctor.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST method to HIR method  
    fn build_method(&mut self, method: &Function) -> Result<HirMethod, CompilerError> {
        let mut parameters = method
            .parameters
            .iter()
            .map(|param| self.build_parameter(param))
            .collect::<Result<Vec<_>, _>>()?;
        // A parameter without a location of its own is reported at its
        // function (compiler-old #158).
        Self::locate_parameters(&mut parameters, method.location.as_ref());

        let return_type = self.build_type(&method.return_type)?;
        let outer_return = self.current_return_type.replace(method.return_type.clone());
        let body = self.build_block(&method.body);
        self.current_return_type = outer_return;
        let body = body?;

        Ok(HirMethod {
            name: method.name.clone(),
            parameters,
            return_type,
            body,
            is_private: method.visibility == crate::ast::Visibility::Private,
            location: method.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST capability declaration to HIR capability.
    /// See Clean Language Specification §Capabilities and grammar.ebnf §6.4a.
    fn build_capability(
        &mut self,
        cap: &crate::ast::Capability,
    ) -> Result<HirCapability, CompilerError> {
        let mut methods = Vec::with_capacity(cap.methods.len());
        for m in &cap.methods {
            let parameters = m
                .parameters
                .iter()
                .map(|p| self.build_parameter(p))
                .collect::<Result<Vec<_>, _>>()?;
            let return_type = self.build_type(&m.return_type)?;
            let default_body = if let Some(body) = &m.default_body {
                Some(self.build_block(body)?)
            } else {
                None
            };
            methods.push(HirCapabilityMethod {
                name: m.name.clone(),
                parameters,
                return_type,
                default_body,
                location: m.location.clone().unwrap_or_default(),
            });
        }
        Ok(HirCapability {
            name: cap.name.clone(),
            methods,
            location: cap.location.clone().unwrap_or_default(),
        })
    }

    /// Give every parameter without a location of its own the location of
    /// the function, constructor or method that declares it.
    fn locate_parameters(parameters: &mut [HirParameter], owner: Option<&SourceLocation>) {
        let Some(owner) = owner else {
            return;
        };
        for parameter in parameters {
            if parameter.location == SourceLocation::default() {
                parameter.location = owner.clone();
            }
        }
    }

    /// Convert AST parameter to HIR parameter
    fn build_parameter(&mut self, param: &Parameter) -> Result<HirParameter, CompilerError> {
        self.check_not_constant_name(&param.name, "Parameter", self.statement_location.clone())?;
        let param_type = self.build_type(&param.type_)?;
        let default_value = if let Some(default_expr) = &param.default_value {
            Some(self.build_expression(default_expr)?)
        } else {
            None
        };

        // A parameter has no location of its own; errors about its default
        // value point at the value (`integer a = "x"`).
        let location = param.default_location.clone().unwrap_or_default();
        Ok(HirParameter {
            name: param.name.clone(),
            param_type,
            list_behavior: list_behavior_of(&param.type_),
            default_value,
            location,
        })
    }

    /// Convert AST type to HIR type
    /// Parse a type written as Clean source (`"string"`, `"integer:64"`,
    /// `"list<Item>"`, `"RequestAuth"`) into a `HirType`, with the same rules
    /// as a type annotation in a source file. Plugin manifests declare the
    /// field types of their `types` this way.
    pub fn type_from_source(source: &str) -> Result<HirType, CompilerError> {
        let source = source.trim();
        let invalid = |reason: String| {
            CompilerError::syntax_error(
                format!("'{source}' is not a valid type ({reason})"),
                Some("Write the type as it appears in a Clean declaration, such as `string`, `string?`, `integer:64`, `list<Item>` or a class name".to_string()),
                None,
            )
        };
        let ast_type = crate::parser::specification_parser::parse_type_source(source)
            .map_err(|e| invalid(e.message().to_string()))?;
        HirBuilder::new().build_type(&ast_type)
    }

    fn build_type(&mut self, ast_type: &Type) -> Result<HirType, CompilerError> {
        match ast_type {
            Type::Boolean => Ok(HirType::Boolean),
            Type::Integer => Ok(HirType::Integer),
            Type::Number => Ok(HirType::Number),
            Type::String => Ok(HirType::String),
            Type::Bytes => Ok(HirType::Bytes),
            Type::Void => Ok(HirType::Void),
            Type::IntegerSized { bits, unsigned } => match (bits, unsigned) {
                (8, false) => Ok(HirType::Integer8),
                (8, true) => Ok(HirType::Integer8u),
                (16, false) => Ok(HirType::Integer16),
                (16, true) => Ok(HirType::Integer16u),
                (32, false) => Ok(HirType::Integer32),
                (32, true) => Ok(HirType::Integer32u),
                (64, false) => Ok(HirType::Integer64),
                (64, true) => Ok(HirType::Integer64u),
                _ => Err(CompilerError::syntax_error(
                    format!("Unsupported integer size: {bits} bits, unsigned: {unsigned}"),
                    Some("Only 8, 16, 32, and 64 bit integers are supported".to_string()),
                    None,
                )),
            },
            Type::NumberSized { bits } => match bits {
                32 => Ok(HirType::Number32),
                64 => Ok(HirType::Number64),
                _ => Err(CompilerError::syntax_error(
                    format!("Unsupported number size: {bits} bits"),
                    Some("Only 32 and 64 bit numbers are supported".to_string()),
                    None,
                )),
            },
            Type::List(inner, _behavior) => {
                // Behaviour is carried separately on `HirStatement::VariableDeclaration`
                // (set when the var-decl path lowers the AST type). HirType itself
                // is intentionally behaviour-free so list values flowing through the
                // type system don't need to track it everywhere.
                let inner_type = self.build_type(inner)?;
                Ok(HirType::List(Box::new(inner_type)))
            }
            Type::Matrix(inner) => {
                let inner_type = self.build_type(inner)?;
                Ok(HirType::Matrix(Box::new(inner_type)))
            }
            Type::Pairs(key_type, value_type) => {
                let key_hir_type = self.build_type(key_type)?;
                let value_hir_type = self.build_type(value_type)?;
                Ok(HirType::Pairs(
                    Box::new(key_hir_type),
                    Box::new(value_hir_type),
                ))
            }
            // The built-in `bytes` type named by a plugin
            // (`_type_class_ref(ctx, "bytes")`, decision TYP-02).
            Type::Object(name) if name == "bytes" => Ok(HirType::Bytes),
            Type::Object(name) | Type::Class { name, .. } => Ok(HirType::Named {
                name: name.clone(),
                location: SourceLocation::default(),
            }),
            Type::Generic(base, args) if self.generic_instance_class(base, args).is_some() => {
                Ok(HirType::Named {
                    name: self.generic_instance_class(base, args).unwrap_or_default(),
                    location: SourceLocation::default(),
                })
            }
            Type::Nullable(inner) => {
                // Spec 04-type-system.md §"Nullable Types": only `T?` holds
                // none; every plain type rejects it (type-system.md §8). The
                // type checker tells `T?` from `T` by this wrapper. `T?`
                // shares the WASM representation of `T` (none is the zero
                // value / null pointer, which `!`, `default` and `== none`
                // test). `any` already holds none, so `any?` is `any`.
                let inner = self.build_type(inner)?;
                match inner {
                    HirType::Any | HirType::Optional(_) | HirType::Inferred { .. } => Ok(inner),
                    inner => Ok(HirType::Optional(Box::new(inner))),
                }
            }
            Type::None => {
                // `none` is the type of the `null` literal. It shares
                // representation with Any (both are pointer-shaped at
                // WASM level; the compiler skips full checking).
                Ok(HirType::Any)
            }
            Type::Any => {
                // 'any' is the top type — compatible with all other types.
                // Map to HirType::Any so the type checker accepts it everywhere,
                // and so HirValidator::validate_type does not reject it as an
                // unknown Named type (it falls through to the _ arm → valid).
                Ok(HirType::Any)
            }
            Type::Handler => Ok(HirType::Handler),
            // A generic type without a plugin instance template
            // (`Box<Item>`): the type checker infers the concrete type from
            // the value.
            Type::Generic(..) => {
                self.type_inference_counter += 1;
                Ok(HirType::Inferred {
                    id: self.type_inference_counter,
                    location: SourceLocation::default(),
                })
            }
            Type::TypeParameter(_) => Err(CompilerError::syntax_error(
                format!("Type '{}' is not supported here", ast_type),
                None,
                self.statement_location.clone(),
            )),
        }
    }

    /// Convert statements to HIR block
    fn build_block(&mut self, statements: &[Statement]) -> Result<HirBlock, CompilerError> {
        // Enter a nested scope: apply blocks and imports are now forbidden.
        self.scope_depth += 1;
        let mut result = self.build_block_inner(statements);
        self.scope_depth -= 1;

        // String-accumulator rewrite pipeline. See the module-level doc for
        // the full catalogue and rationale.
        //
        // Order is load-bearing: dual MUST run before single. When one of
        // the two accumulators has an empty-string initializer, the single-
        // acc pass would eagerly rewrite it into `__sb_N_*` before the dual
        // matcher can see the paired pattern. Running dual first gives it
        // first pick; any remaining lone accumulator is then handled by
        // the single pass. Ordering of singleshot and return-concat is
        // independent — they match disjoint syntactic shapes.
        //
        // Recurses via `build_block` for function bodies, method bodies,
        // loop bodies, and if branches — so an outer accumulator loop
        // containing an inner accumulator loop gets both rewritten.
        if let Ok(block) = &mut result {
            self.rewrite_dual_accumulator_loops(&mut block.statements);
            self.rewrite_string_accumulator_loops(&mut block.statements);
            self.rewrite_string_accumulator_singleshot(&mut block.statements);
            self.rewrite_return_concat_chain_to_singleshot_builder(&mut block.statements);
        }
        result
    }

    /// Inner implementation of build_block, called after scope_depth has been incremented.
    /// A statement calling one of the error-handling runtime functions
    /// (`__err_raise`, `__err_region_begin`, `__err_region_end`).
    fn error_runtime_call(
        function: &str,
        arguments: Vec<HirExpression>,
        location: &SourceLocation,
    ) -> HirStatement {
        HirStatement::Expression {
            expression: HirExpression::Call {
                function: function.to_string(),
                arguments,
                location: location.clone(),
            },
            location: location.clone(),
        }
    }

    /// Lower the body of an `onError:` handler. When the body reads
    /// `error`, the handler starts by copying the raised message into a
    /// variable of its own.
    fn build_error_handler(
        &mut self,
        body: &[Statement],
        location: &SourceLocation,
    ) -> Result<HirBlock, CompilerError> {
        let variable = format!("__onerror_message_{}", self.error_handler_counter);
        let code_variable = format!("__onerror_code_{}", self.error_handler_counter);
        self.error_handler_counter += 1;
        self.error_message_scopes.push(ErrorMessageScope::Handler {
            variable: variable.clone(),
            used: false,
            code_variable: code_variable.clone(),
            code_used: false,
        });
        let handler = self.build_block(body);
        let scope = self.error_message_scopes.pop();
        let mut handler = handler?;
        if let Some(ErrorMessageScope::Handler {
            used, code_used, ..
        }) = scope
        {
            // The code first, then the message: both read the failure that
            // reached this handler before the body runs.
            for (wanted, name, var_type, function) in [
                (used, variable, HirType::String, "__err_message"),
                (
                    code_used,
                    code_variable,
                    HirType::Optional(Box::new(HirType::String)),
                    "__err_code",
                ),
            ] {
                if wanted {
                    handler.statements.insert(
                        0,
                        HirStatement::VariableDeclaration {
                            name,
                            var_type,
                            initializer: Some(HirExpression::Call {
                                function: function.to_string(),
                                arguments: Vec::new(),
                                location: location.clone(),
                            }),
                            is_mutable: false,
                            location: location.clone(),
                        },
                    );
                }
            }
        }
        Ok(handler)
    }

    /// `error` alone in an `onError` handler: the failure is a value with
    /// two fields (decision ERR-04), so its text is `error.message`.
    fn error_message(&mut self, location: &SourceLocation) -> Result<HirExpression, CompilerError> {
        if self.error_message_scopes.is_empty() {
            // Outside a handler `error` is an ordinary name: a class field
            // may be called `error` (decision 2.12); anything else is an
            // undefined name.
            return Ok(HirExpression::Variable {
                name: "error".to_string(),
                location: location.clone(),
            });
        }
        // `cln migrate`: `error` → `error.message` (rule error-fields).
        if crate::migrate::collector::active() {
            crate::migrate::collector::record(
                "error-fields",
                location.clone(),
                crate::migrate::collector::SiteKind::Replace {
                    old: "error".to_string(),
                    new: "error.message".to_string(),
                },
            );
            return self.error_field("message", location);
        }
        Err(CompilerError::semantic_error_with_code(
            "`error` is the failure, a value with the fields `message` and `code`: read its text with `error.message`".to_string(),
            Some(
                "Write `error.message` for the failure's message and `error.code` for its code (`none` for a failure raised by `error(...)`); `cln migrate --write` rewrites the old form"
                    .to_string(),
            ),
            Some(location.clone()),
            "SEM001",
        ))
    }

    fn error_outside_handler(location: &SourceLocation) -> CompilerError {
        CompilerError::semantic_error_with_code(
            "`error` is only available inside an onError handler".to_string(),
            Some(
                "Read the failure in the handler: `value = risky() onError:` then `print(error.message)`"
                    .to_string(),
            ),
            Some(location.clone()),
            "SEM002",
        )
    }

    /// `error.message` / `error.code` in an `onError` handler (decisions
    /// ERR-04, ERR-05): the failure's message (`string`) and its registered
    /// code (`string?`, none for `error(...)`).
    fn error_field(
        &mut self,
        field: &str,
        location: &SourceLocation,
    ) -> Result<HirExpression, CompilerError> {
        let function = match field {
            "message" => "__err_message",
            "code" => "__err_code",
            other => {
                return Err(CompilerError::semantic_error_with_code(
                    format!("the failure `error` has no field `{other}`"),
                    Some("Its fields are `error.message` and `error.code`".to_string()),
                    Some(location.clone()),
                    "SEM004",
                ))
            }
        };
        match self.error_message_scopes.last_mut() {
            Some(ErrorMessageScope::Handler {
                variable,
                used,
                code_variable,
                code_used,
            }) => {
                let name = if field == "message" {
                    *used = true;
                    variable.clone()
                } else {
                    *code_used = true;
                    code_variable.clone()
                };
                Ok(HirExpression::Variable {
                    name,
                    location: location.clone(),
                })
            }
            Some(ErrorMessageScope::Fallback) => Ok(HirExpression::Call {
                function: function.to_string(),
                arguments: Vec::new(),
                location: location.clone(),
            }),
            None => Err(Self::error_outside_handler(location)),
        }
    }

    /// `if __err_take(): <handler>` — runs an `onError` handler when an
    /// error reached the region that just ended.
    fn error_handler_if(handler: HirBlock, location: &SourceLocation) -> HirStatement {
        HirStatement::If {
            condition: HirExpression::Call {
                function: "__err_take".to_string(),
                arguments: Vec::new(),
                location: location.clone(),
            },
            then_branch: handler,
            else_branch: None,
            location: location.clone(),
        }
    }

    fn build_block_inner(&mut self, statements: &[Statement]) -> Result<HirBlock, CompilerError> {
        let mut hir_statements = Vec::new();
        let mut stmt_idx = 0;
        // Start (in `hir_statements`) of the statements a standalone
        // `onError:` handler covers: those since the block start or the
        // previous standalone handler.
        let mut error_region_start = 0;

        while stmt_idx < statements.len() {
            let stmt = &statements[stmt_idx];

            // Validate that imports do not appear inside nested scopes.
            // Apply blocks (type, constant, function, method) are valid inside function bodies per the spec
            // (grammar.ebnf line ~426: statement includes apply_block).
            if let Statement::Import { location, .. } = stmt {
                let loc = location.clone().unwrap_or_default();
                return Err(CompilerError::validation_error_with_code(
                    "import statements must appear at the top level of a program, not inside a function or block",
                    loc, "SYN002"));
            }

            // Special handling for TypeApplyBlock - expand into multiple statements
            if let Statement::TypeApplyBlock {
                type_,
                assignments,
                location,
            } = stmt
            {
                tracing::debug!(
                    type_ = ?type_,
                    assignments_count = assignments.len(),
                    "Expanding TypeApplyBlock into variable declarations"
                );
                // Convert each assignment in the apply block to a variable declaration
                for assignment in assignments {
                    let var_type = self.build_type(type_)?;
                    let init_expr = if let Some(init) = &assignment.initializer {
                        Some(self.build_expression(init)?)
                    } else {
                        None
                    };

                    tracing::debug!(
                        variable_name = %assignment.name,
                        var_type = ?var_type,
                        "Created VariableDeclaration from TypeApplyBlock"
                    );

                    let decl_loc = location.clone().unwrap_or_default();
                    hir_statements.push(HirStatement::VariableDeclaration {
                        name: assignment.name.clone(),
                        var_type,
                        initializer: init_expr,
                        is_mutable: true, // Apply blocks create mutable variables
                        location: decl_loc.clone(),
                    });
                    // Inject behavior flags for list type apply blocks with non-Default behavior.
                    if let Type::List(_, behavior) = type_ {
                        if *behavior != ListBehavior::Default {
                            hir_statements.push(self.make_set_behavior_stmt(
                                &assignment.name,
                                *behavior,
                                decl_loc,
                            ));
                        }
                    }
                }
            } else if let Statement::ConstantApplyBlock {
                constants,
                location,
            } = stmt
            {
                // Convert each constant in the apply block to a variable declaration
                // Constants are treated as immutable variables in HIR
                for constant in constants {
                    self.check_not_constant_name(&constant.name, "Constant", location.clone())?;
                    let var_type = self.build_type(&constant.type_)?;
                    let init_expr = Some(self.build_expression(&constant.value)?);

                    // Track this as a constant binding for resolver
                    self.constant_bindings.insert(constant.name.clone());

                    hir_statements.push(HirStatement::VariableDeclaration {
                        name: constant.name.clone(),
                        var_type,
                        initializer: init_expr,
                        is_mutable: false, // Constant apply blocks create immutable variables
                        location: location.clone().unwrap_or_default(),
                    });
                }
            } else if let Statement::Expression {
                expr: Expression::Call(name, arguments),
                location,
            } = stmt
            {
                if name != crate::ast::ASSERT_CALL {
                    hir_statements.push(self.build_statement(stmt)?);
                    stmt_idx += 1;
                    continue;
                }
                let loc = location.clone().unwrap_or_default();
                if !self.in_test_body {
                    return Err(CompilerError::syntax_error_with_code(
                        "`assert` stands only in the body of a test",
                        Some(
                            "Write the check in a `tests:` block: `\"name\":` followed by an \
                             indented body with `assert` lines"
                                .to_string(),
                        ),
                        Some(loc),
                        "SYN002",
                    ));
                }
                let (condition, text) = match arguments.as_slice() {
                    [condition, Expression::Literal(Value::String(text))] => {
                        (condition, text.as_str())
                    }
                    _ => {
                        return Err(CompilerError::syntax_error_with_code(
                            "`assert` takes one expression",
                            None,
                            Some(loc),
                            "SYN002",
                        ));
                    }
                };
                let mut lowered = self.build_assert(condition, text, &loc)?;
                hir_statements.append(&mut lowered);
            } else if let Statement::Error { message, location } = stmt {
                // Desugar `error("msg")` into a print-then-trap pair so:
                //   1. The message string literal is embedded in the data
                //      section (would otherwise vanish under DCE).
                //   2. The message is observable on the host's stdout
                //      before the trap fires.
                //   3. `require false` produces the unconditional WASM
                //      trap that callers of `error()` expect.
                //
                // Pre-fix `Statement::Error` fell through the wildcard
                // `_ => Ok(HirStatement::Expression { Void })` arm in
                // `build_statement`, silently becoming a no-op — every
                // `error("...")` call disappeared, its argument string
                // vanished from the binary, and execution continued past
                // the would-be trap. Reported as
                // COMPILER-SYNTHETIC-MODULE-START-BLOCK-DROPPED (the
                // dropped synthetic module's start: body was just
                // `error("diagnostic fired!")`, which lowered to nothing).
                //
                // `error("msg")` is `__err_raise("msg")`: outside every
                // `onError` region it prints the message and traps; inside
                // one the error unwinds to the region's handler
                // (14-error-handling.md).
                let loc = location.clone().unwrap_or_default();
                let message_expr = self.build_expression(message)?;
                hir_statements.push(Self::error_runtime_call(
                    "__err_raise",
                    vec![message_expr],
                    &loc,
                ));
            } else if let Statement::ErrorRegionStart { .. } = stmt {
                // The next `onError:` handles only the block expression
                // that follows (ERR-11).
                error_region_start = hir_statements.len();
            } else if let Statement::StandaloneErrorHandler { body, location } = stmt {
                // `onError:` after statements handles an error raised by any
                // of them (those since the block start or the previous
                // standalone handler).
                let loc = location.clone().unwrap_or_default();
                hir_statements.insert(
                    error_region_start,
                    Self::error_runtime_call("__err_region_begin", Vec::new(), &loc),
                );
                hir_statements.push(Self::error_runtime_call(
                    "__err_region_end",
                    Vec::new(),
                    &loc,
                ));
                let handler = self.build_error_handler(body, &loc)?;
                hir_statements.push(Self::error_handler_if(handler, &loc));
                error_region_start = hir_statements.len();
            } else if let Statement::OnErrorBlock {
                expression,
                error_block,
                location,
            } = stmt
            {
                // `expression onError:` + block: the block handles an error
                // raised while evaluating the expression.
                let loc = location.clone().unwrap_or_default();
                let expression = self.build_expression(expression)?;
                hir_statements.push(Self::error_runtime_call(
                    "__err_region_begin",
                    Vec::new(),
                    &loc,
                ));
                hir_statements.push(HirStatement::Expression {
                    expression,
                    location: loc.clone(),
                });
                hir_statements.push(Self::error_runtime_call(
                    "__err_region_end",
                    Vec::new(),
                    &loc,
                ));
                let handler = self.build_error_handler(error_block, &loc)?;
                hir_statements.push(Self::error_handler_if(handler, &loc));
            } else if let Statement::LaterAssignment {
                variable,
                declared_type: Some(declared_type),
                expression:
                    Expression::OnErrorBlock {
                        expression,
                        error_handler,
                        location: value_location,
                    },
                location,
            } = stmt
            {
                // ASY-05: `later T x = start f() onError:` + block. The block
                // must end the flow where the `later` line is (SEM024), so
                // the call is waited for on that line: the line is the
                // declaration `T x = f() onError:` + block.
                let call = match expression.as_ref() {
                    Expression::StartExpression { expression, .. } => expression.as_ref(),
                    other => other,
                };
                let lowered = [Statement::VariableDecl {
                    name: variable.clone(),
                    type_: declared_type.clone(),
                    initializer: Some(Expression::OnErrorBlock {
                        expression: Box::new(call.clone()),
                        error_handler: error_handler.clone(),
                        location: value_location.clone(),
                    }),
                    location: location.clone(),
                }];
                let mut block = self.build_block_inner(&lowered)?;
                hir_statements.append(&mut block.statements);
            } else if let Statement::Return {
                value:
                    Some(Expression::OnErrorBlock {
                        expression,
                        error_handler,
                        location: value_location,
                    }),
                location,
            } = stmt
            {
                // ERR-10: `return f() onError:` + block. The value goes into
                // a variable of the function's return type inside the error
                // region; the block ends the flow itself (SEM024).
                let loc = location.clone().unwrap_or_else(|| value_location.clone());
                let return_type = self.current_return_type.clone().unwrap_or(Type::Void);
                let name = format!("__return_on_error_{}", self.return_on_error_counter);
                self.return_on_error_counter += 1;
                let lowered = [
                    Statement::VariableDecl {
                        name: name.clone(),
                        type_: return_type,
                        initializer: Some(Expression::OnErrorBlock {
                            expression: expression.clone(),
                            error_handler: error_handler.clone(),
                            location: value_location.clone(),
                        }),
                        location: Some(loc.clone()),
                    },
                    Statement::Return {
                        value: Some(Expression::Variable(name)),
                        location: Some(loc),
                    },
                ];
                let mut block = self.build_block_inner(&lowered)?;
                hir_statements.append(&mut block.statements);
            } else if let Some((declaration, assignment, error_handler, loc)) =
                Self::split_on_error_block_value(stmt)
            {
                // SEM024 (ERR-06, ERR-09): the value is used, so the block
                // must end every path with `return`, `break`, `continue` or
                // `error(...)`: after a failure there is no value to use.
                if Self::statements_can_fall_through(error_handler) {
                    return Err(CompilerError::semantic_error_with_code(
                        "this `onError` block can reach its end, but the value it guards is used",
                        Some(
                            "end the block with `return`, `break`, `continue` or `error(...)`; or give a fallback value, `x onError 0`"
                                .to_string(),
                        ),
                        Some(loc.clone()),
                        "SEM024",
                    ));
                }
                // `T x = expression onError:` + block, `x = expression
                // onError:` + block: the variable is declared first (with
                // its zero value), then assigned inside an error region the
                // block handles, so the variable keeps that value when the
                // expression raises.
                if let Some(declaration) = declaration {
                    hir_statements.push(self.build_statement(&declaration)?);
                }
                hir_statements.push(Self::error_runtime_call(
                    "__err_region_begin",
                    Vec::new(),
                    &loc,
                ));
                hir_statements.push(self.build_statement(&assignment)?);
                hir_statements.push(Self::error_runtime_call(
                    "__err_region_end",
                    Vec::new(),
                    &loc,
                ));
                let handler = self.build_error_handler(error_handler, &loc)?;
                hir_statements.push(Self::error_handler_if(handler, &loc));
            } else if let Statement::FunctionApplyBlock {
                function_name,
                expressions,
                location,
            } = stmt
            {
                // `fn:` + indented items calls `fn(item)` once per item
                // (grammar.ebnf §6.12 function_apply_block).
                let loc = location.clone().unwrap_or_default();
                crate::hir::apply_block_sites::record(&loc, function_name);
                for item in expressions {
                    let call = Expression::Call(function_name.clone(), vec![item.clone()]);
                    hir_statements.push(self.build_expression_statement(&call, &loc)?);
                }
            } else if let Statement::MethodApplyBlock {
                object_name,
                method_chain,
                expressions,
                location,
            } = stmt
            {
                // `obj.a.method:` + indented items calls `obj.a.method(item)`
                // once per item (grammar.ebnf §6.12 method_apply_block).
                let loc = location.clone().unwrap_or_default();
                let Some((method, fields)) = method_chain.split_last() else {
                    return Err(CompilerError::syntax_error(
                        format!("Apply block on '{}' names no method", object_name),
                        None,
                        Some(loc),
                    ));
                };
                let receiver = fields.iter().fold(
                    Expression::Variable(object_name.clone()),
                    |object, field| Expression::PropertyAccess {
                        object: Box::new(object),
                        property: field.clone(),
                        location: loc.clone(),
                    },
                );
                crate::hir::apply_block_sites::record(
                    &loc,
                    &format!("{}.{}", object_name, method_chain.join(".")),
                );
                for item in expressions {
                    let call = Expression::MethodCall {
                        object: Box::new(receiver.clone()),
                        method: method.clone(),
                        arguments: vec![item.clone()],
                        location: loc.clone(),
                    };
                    hir_statements.push(self.build_expression_statement(&call, &loc)?);
                }
            } else if let Statement::ResetStmt { target, location } = stmt {
                let loc = location.clone().unwrap_or_default();
                let mut expanded = self.lower_reset(target, &loc)?;
                hir_statements.append(&mut expanded);
            } else if matches!(
                stmt,
                Statement::Description { .. } | Statement::Spec { .. } | Statement::Intent { .. }
            ) {
                // Documentation and AI metadata: no runtime effect.
            } else if let Statement::PrintBlock {
                expressions,
                newline,
                location,
            } = stmt
            {
                // Expand `print:` into one print per indented expression
                // (stdlib-reference.md §`print:` Block). Pre-fix the variant
                // fell through the wildcard arm of `build_statement` and the
                // whole block lowered to a discarded void literal.
                let loc = location.clone().unwrap_or_default();
                for expression in expressions {
                    let hir_expr = self.build_expression(expression)?;
                    hir_statements.push(HirStatement::Print {
                        expression: hir_expr,
                        newline: *newline,
                        location: loc.clone(),
                    });
                }
            } else {
                // Regular statement processing
                hir_statements.push(self.build_statement(stmt)?);
                // Inject behavior flags for list declarations with non-Default behavior.
                if let Statement::VariableDecl {
                    name,
                    type_: Type::List(_, behavior),
                    location,
                    ..
                } = stmt
                {
                    if *behavior != ListBehavior::Default {
                        let loc = location.clone().unwrap_or_default();
                        hir_statements.push(self.make_set_behavior_stmt(name, *behavior, loc));
                    }
                }
            }

            stmt_idx += 1;
        }

        Ok(HirBlock {
            statements: hir_statements,
            location: SourceLocation::default(),
        })
    }

    /// Whether control can reach the end of `statements`: the last one is
    /// not `return`, `break`, `continue` or `error(...)`, nor an `if` /
    /// `else` whose every branch ends that way (SEM024).
    /// `boolean ok = file.write(...)`: write, append and delete give no
    /// value; a failure raises (decision STD-24). `cln migrate` lists the
    /// line as a to-do (rule file-result).
    fn file_result_used(
        method: &str,
        location: &Option<SourceLocation>,
    ) -> Result<(), CompilerError> {
        let location = location.clone().unwrap_or_default();
        if crate::migrate::collector::active() {
            crate::migrate::collector::record(
                "file-result",
                location,
                crate::migrate::collector::SiteKind::Todo {
                    message: format!(
                        "`file.{method}` gives no value now: call it on a line of its own and handle a failure with `onError`, `file.{method}(...) onError:`"
                    ),
                },
            );
            return Ok(());
        }
        Err(CompilerError::semantic_error_with_code(
            format!("`file.{method}` gives no value: a failure raises, so there is no boolean to keep"),
            Some(format!(
                "Call it on a line of its own and handle a failure with `onError`: `file.{method}(path, text) onError:`"
            )),
            Some(location),
            "SEM001",
        ))
    }

    /// The first `break` / `continue` in `statements` that is not inside a
    /// loop of its own.
    fn loop_exit_outside_loop(statements: &[Statement]) -> Option<SourceLocation> {
        statements.iter().find_map(|statement| match statement {
            Statement::Break { location } | Statement::Continue { location } => {
                Some(location.clone().unwrap_or_default())
            }
            Statement::If {
                then_branch,
                else_branch,
                ..
            } => Self::loop_exit_outside_loop(then_branch).or_else(|| {
                else_branch
                    .as_deref()
                    .and_then(Self::loop_exit_outside_loop)
            }),
            Statement::OnErrorBlock { error_block, .. } => {
                Self::loop_exit_outside_loop(error_block)
            }
            _ => None,
        })
    }

    fn statements_can_fall_through(statements: &[Statement]) -> bool {
        let Some(last) = statements.iter().rev().find(|s| {
            !matches!(
                s,
                Statement::Description { .. } | Statement::Spec { .. } | Statement::Intent { .. }
            )
        }) else {
            return true;
        };
        match last {
            Statement::Return { .. }
            | Statement::Break { .. }
            | Statement::Continue { .. }
            | Statement::Error { .. } => false,
            Statement::If {
                then_branch,
                else_branch: Some(else_branch),
                ..
            } => {
                Self::statements_can_fall_through(then_branch)
                    || Self::statements_can_fall_through(else_branch)
            }
            _ => true,
        }
    }

    /// A declaration or assignment whose value is `expression onError:` +
    /// block, split into the declaration without its initializer (for a
    /// declaration), the assignment of `expression`, and the handler block.
    fn split_on_error_block_value(
        stmt: &Statement,
    ) -> Option<(Option<Statement>, Statement, &[Statement], SourceLocation)> {
        match stmt {
            Statement::VariableDecl {
                name,
                type_,
                initializer:
                    Some(Expression::OnErrorBlock {
                        expression,
                        error_handler,
                        location: value_location,
                    }),
                location,
            } => {
                let loc = location.clone().unwrap_or_else(|| value_location.clone());
                Some((
                    Some(Statement::VariableDecl {
                        name: name.clone(),
                        type_: type_.clone(),
                        initializer: None,
                        location: location.clone(),
                    }),
                    Statement::Assignment {
                        target: AssignmentTarget::Variable(name.clone()),
                        value: (**expression).clone(),
                        location: location.clone(),
                    },
                    error_handler,
                    loc,
                ))
            }
            Statement::Assignment {
                target,
                value:
                    Expression::OnErrorBlock {
                        expression,
                        error_handler,
                        location: value_location,
                    },
                location,
            } => Some((
                None,
                Statement::Assignment {
                    target: target.clone(),
                    value: (**expression).clone(),
                    location: location.clone(),
                },
                error_handler,
                location.clone().unwrap_or_else(|| value_location.clone()),
            )),
            _ => None,
        }
    }

    /// Convert AST statement to HIR statement
    fn build_statement(&mut self, stmt: &Statement) -> Result<HirStatement, CompilerError> {
        // Only real source positions are inherited. Plugin-expanded code
        // carries `<plugin-…>` markers whose lines are relative to a
        // generated fragment and would point at the wrong user line.
        // A statement without any location inherits the enclosing one.
        let outer = match stmt.location() {
            Some(loc) if loc.file.starts_with('<') => self.statement_location.take(),
            Some(loc) if loc.line > 0 => self.statement_location.replace(loc.clone()),
            _ => self.statement_location.clone(),
        };
        let result = self.build_statement_inner(stmt);
        self.statement_location = outer;
        result
    }

    /// Location for an expression node whose AST form has no span: the
    /// enclosing statement's location, or unknown.
    fn enclosing_statement_location(&self) -> SourceLocation {
        self.statement_location.clone().unwrap_or_default()
    }

    fn build_statement_inner(&mut self, stmt: &Statement) -> Result<HirStatement, CompilerError> {
        match stmt {
            Statement::VariableDecl {
                name,
                type_,
                initializer,
                location,
            } => {
                self.check_not_constant_name(name, "Variable", location.clone())?;
                if let Some(Expression::MethodCall { object, method, .. }) = initializer {
                    if matches!(object.as_ref(), Expression::Variable(n) if n == "file")
                        && matches!(method.as_str(), "write" | "append" | "delete")
                    {
                        Self::file_result_used(method, location)?;
                    }
                }
                let var_type = self.build_type(type_)?;
                let init_expr = if let Some(init) = initializer {
                    Some(self.build_expression(init)?)
                } else {
                    None
                };

                Ok(HirStatement::VariableDeclaration {
                    name: name.clone(),
                    var_type,
                    initializer: init_expr,
                    is_mutable: true, // Regular variable declarations are mutable by default
                    location: location.clone().unwrap_or_default(),
                })
            }

            Statement::Assignment {
                target,
                value,
                location,
            } => {
                let loc = location.clone().unwrap_or_default();
                if let AssignmentTarget::Variable(name) = target {
                    if self.file_constants.contains_key(name) {
                        return Err(CompilerError::semantic_error_with_code(
                            format!("Cannot assign to constant '{}'", name),
                            Some(
                                "A constant keeps its value: declare a variable instead if the \
                                 value changes"
                                    .to_string(),
                            ),
                            Some(loc),
                            "SCOPE007",
                        ));
                    }
                }
                let lvalue = match target {
                    AssignmentTarget::Variable(name) => HirLValue::Variable {
                        name: name.clone(),
                        location: loc.clone(),
                    },
                    AssignmentTarget::Index {
                        collection,
                        path,
                        index,
                    } => {
                        // `obj.items[i] = x`: the indexed collection is the
                        // field the path reaches (issue #151).
                        let base = HirExpression::Variable {
                            name: collection.clone(),
                            location: loc.clone(),
                        };
                        let array_expr =
                            path.iter()
                                .fold(base, |acc, seg| HirExpression::FieldAccess {
                                    object: Box::new(acc),
                                    field: seg.clone(),
                                    location: loc.clone(),
                                });
                        let index_expr = self.build_expression(index)?;
                        HirLValue::Index {
                            array: Box::new(array_expr),
                            index: Box::new(index_expr),
                            location: loc.clone(),
                        }
                    }
                    AssignmentTarget::Property { object, path } => {
                        // Build a chain of FieldAccess expressions for nested paths.
                        // For a single-element path `obj.field`, there is exactly one field.
                        // For `obj.a.b`, we nest: FieldAccess(FieldAccess(Variable(obj), a), b).
                        let base = HirExpression::Variable {
                            name: object.clone(),
                            location: loc.clone(),
                        };
                        let (last_field, prefix) = path.split_last().expect(
                            "AssignmentTarget::Property requires at least one path element",
                        );
                        let inner =
                            prefix
                                .iter()
                                .fold(base, |acc, seg| HirExpression::FieldAccess {
                                    object: Box::new(acc),
                                    field: seg.clone(),
                                    location: loc.clone(),
                                });
                        HirLValue::FieldAccess {
                            object: Box::new(inner),
                            field: last_field.clone(),
                            location: loc.clone(),
                        }
                    }
                };
                let hir_value = self.build_expression(value)?;

                Ok(HirStatement::Assignment {
                    target: lvalue,
                    value: hir_value,
                    location: loc,
                })
            }

            Statement::Print {
                expression,
                newline,
                location,
            } => {
                let hir_expr = self.build_expression(expression)?;
                Ok(HirStatement::Print {
                    expression: hir_expr,
                    newline: *newline,
                    location: location.clone().unwrap_or_default(),
                })
            }

            Statement::Return { value, location } => {
                let return_value = if let Some(expr) = value {
                    Some(self.build_expression(expr)?)
                } else {
                    None
                };

                Ok(HirStatement::Return {
                    value: return_value,
                    location: location.clone().unwrap_or_default(),
                })
            }

            Statement::If {
                condition,
                then_branch,
                else_branch,
                location,
            } => {
                let hir_condition = self.build_expression(condition)?;
                let hir_then = self.build_block(then_branch)?;
                let hir_else = if let Some(else_stmts) = else_branch {
                    Some(self.build_block(else_stmts)?)
                } else {
                    None
                };

                Ok(HirStatement::If {
                    condition: hir_condition,
                    then_branch: hir_then,
                    else_branch: hir_else,
                    location: location.clone().unwrap_or_default(),
                })
            }

            Statement::Iterate {
                iterator,
                collection,
                body,
                location,
            } => {
                self.check_not_constant_name(iterator, "Loop variable", location.clone())?;
                let hir_iterable = self.build_expression(collection)?;
                let hir_body = self.build_block(body)?;

                Ok(HirStatement::For {
                    variable: iterator.clone(),
                    iterable: hir_iterable,
                    body: hir_body,
                    location: location.clone().unwrap_or_default(),
                })
            }

            Statement::RangeIterate {
                iterator,
                start,
                end,
                step,
                body,
                location,
            } => {
                self.check_not_constant_name(iterator, "Loop variable", location.clone())?;
                // Convert RangeIterate to For with a Range expression as the iterable
                let hir_start = self.build_expression(start)?;
                let hir_end = self.build_expression(end)?;
                let hir_step = if let Some(s) = step {
                    Some(Box::new(self.build_expression(s)?))
                } else {
                    None
                };

                let range_expr = HirExpression::Range {
                    start: Box::new(hir_start),
                    end: Box::new(hir_end),
                    step: hir_step,
                    // `iterate i in a to b` includes `b` (the optional
                    // `inclusive` keyword is only for readability).
                    inclusive: true,
                    location: location.clone().unwrap_or_default(),
                };

                let hir_body = self.build_block(body)?;

                Ok(HirStatement::For {
                    variable: iterator.clone(),
                    iterable: range_expr,
                    body: hir_body,
                    location: location.clone().unwrap_or_default(),
                })
            }

            Statement::While {
                condition,
                body,
                location,
            } => {
                let hir_condition = self.build_expression(condition)?;
                let hir_body = self.build_block(body)?;

                Ok(HirStatement::While {
                    condition: hir_condition,
                    body: hir_body,
                    location: location.clone().unwrap_or_default(),
                })
            }

            Statement::Expression { expr, location } => {
                // ERR-08: a fallback value where no value is used does
                // nothing; the handler is a statement.
                if let Expression::OnError { location: at, .. } = expr {
                    return Err(CompilerError::syntax_error_with_code(
                        "a fallback value after `onError` does nothing here: the value of this call is not used",
                        Some(
                            "write a statement after `onError` (`save() onError print(error.message)`), or an `onError:` block"
                                .to_string(),
                        ),
                        Some(location.clone().unwrap_or_else(|| at.clone())),
                        "SYN002",
                    ));
                }
                let hir_expr = self.build_expression(expr)?;
                Ok(HirStatement::Expression {
                    expression: hir_expr,
                    location: location.clone().unwrap_or_default(),
                })
            }

            Statement::LaterAssignment {
                variable,
                declared_type,
                expression,
                location,
            } => {
                // `later T x = start f() onError:` + block is lowered in
                // `build_block_inner` (ASY-05); reaching it here means the
                // type is missing.
                if let Expression::OnErrorBlock { location: at, .. } = expression {
                    return Err(CompilerError::semantic_error_with_code(
                        "a `later` line with an `onError:` block needs its type: `later integer n = start f() onError:`".to_string(),
                        None,
                        Some(at.clone()),
                        "SYN005",
                    ));
                }
                let hir_expr = self.build_expression(expression)?;
                let declared_type = match declared_type {
                    Some(t) => Some(self.build_type(t)?),
                    None => None,
                };
                Ok(HirStatement::LaterAssignment {
                    variable: variable.clone(),
                    declared_type,
                    expression: hir_expr,
                    location: location.clone().unwrap_or_default(),
                })
            }

            Statement::Background {
                expression,
                location,
            } => {
                // `background f() onError ...` (ERR-18, ASY-04): the handler
                // runs in the task when the call fails.
                let (call, handler) = match expression {
                    Expression::OnErrorBlock {
                        expression: call,
                        error_handler,
                        location: at,
                    } => {
                        if let Some(at) = Self::loop_exit_outside_loop(error_handler) {
                            return Err(CompilerError::semantic_error_with_code(
                                "`break` and `continue` cannot leave the `onError` handler of a `background` call: it runs in the task, outside every loop".to_string(),
                                Some("End the handler with `return`, or let it reach its end".to_string()),
                                Some(at),
                                "SEM024",
                            ));
                        }
                        let loc = location.clone().unwrap_or_else(|| at.clone());
                        (
                            call.as_ref(),
                            Some(self.build_error_handler(error_handler, &loc)?),
                        )
                    }
                    other => (other, None),
                };
                let hir_expr = self.build_expression(call)?;
                Ok(HirStatement::Background {
                    expression: hir_expr,
                    handler,
                    location: location.clone().unwrap_or_default(),
                })
            }

            Statement::Break { location } => Ok(HirStatement::Break {
                location: location.clone().unwrap_or_default(),
            }),

            Statement::Continue { location } => Ok(HirStatement::Continue {
                location: location.clone().unwrap_or_default(),
            }),

            Statement::Require {
                condition,
                condition_text,
                location,
            } => {
                let hir_condition = self.build_expression(condition)?;
                Ok(HirStatement::Require {
                    condition: hir_condition,
                    condition_text: condition_text.clone(),
                    location: location.clone().unwrap_or_default(),
                })
            }

            Statement::Ensure {
                condition,
                condition_text,
                location,
            } => {
                let hir_condition = self.build_expression(condition)?;
                Ok(HirStatement::Ensure {
                    condition: hir_condition,
                    condition_text: condition_text.clone(),
                    location: location.clone().unwrap_or_default(),
                })
            }

            // Apply blocks, `reset`, `error(...)`, `onError`, `print:` and
            // the validate forms expand to several statements and are lowered
            // in `build_block_inner`; declarations and blocks that belong at
            // the top level cannot appear inside a body.
            other => Err(CompilerError::syntax_error(
                format!(
                    "{} is not allowed inside a function or block",
                    Self::statement_kind_name(other)
                ),
                None,
                other.location().cloned(),
            )),
        }
    }

    /// Human-readable name of a statement kind, for diagnostics.
    fn statement_kind_name(stmt: &Statement) -> &'static str {
        match stmt {
            Statement::Require { .. } => "'require'",
            Statement::Ensure { .. } => "'ensure'",
            Statement::VariableDecl { .. } => "A variable declaration",
            Statement::TypeApplyBlock { .. }
            | Statement::FunctionApplyBlock { .. }
            | Statement::MethodApplyBlock { .. }
            | Statement::ConstantApplyBlock { .. } => "An apply block",
            Statement::Assignment { .. } => "An assignment",
            Statement::Print { .. } | Statement::PrintBlock { .. } => "'print'",
            Statement::Return { .. } => "'return'",
            Statement::Break { .. } => "'break'",
            Statement::Continue { .. } => "'continue'",
            Statement::If { .. } => "'if'",
            Statement::Iterate { .. } | Statement::RangeIterate { .. } => "'iterate'",
            Statement::While { .. } => "'while'",
            Statement::Test { .. } => "A 'test' block (tests belong in a 'tests:' block)",
            Statement::Expression { .. } => "An expression statement",
            Statement::Error { .. } => "'error(...)'",
            Statement::Import { .. } => "An 'import:' block",
            Statement::LaterAssignment { .. } => "'later'",
            Statement::Background { .. } => "'background'",
            Statement::OnErrorBlock { .. }
            | Statement::StandaloneErrorHandler { .. }
            | Statement::ErrorRegionStart { .. } => "'onError'",
            Statement::Description { .. } => "'description'",
            Statement::Spec { .. } => "'spec'",
            Statement::Intent { .. } => "'intent'",
            Statement::SourceBlock { .. } => "A 'source:' block",
            Statement::BuildBlock { .. } => "A 'build:' block",
            Statement::FrameworkBlock { .. } => "A plugin block",
            Statement::ResetStmt { .. } => "'reset'",
            Statement::ScreenBlockStmt { .. } => "A 'screen' block",
            Statement::ValidatorDeclaration { .. } => "A 'validator' block",
        }
    }

    /// An expression statement for `expr`, located at `location`.
    fn build_expression_statement(
        &mut self,
        expr: &Expression,
        location: &SourceLocation,
    ) -> Result<HirStatement, CompilerError> {
        let outer = self.statement_location.replace(location.clone());
        let expression = self.build_expression(expr);
        self.statement_location = outer;
        Ok(HirStatement::Expression {
            expression: expression?,
            location: location.clone(),
        })
    }

    /// Record `function` as the program's `start:` block. A second, distinct
    /// `start:` block is SEM003 (the same block may arrive through more than
    /// one AST list, with the same location).
    fn set_start_function(
        slot: &mut Option<HirFunction>,
        function: HirFunction,
    ) -> Result<(), CompilerError> {
        if let Some(existing) = slot {
            if existing.location != function.location {
                return Err(CompilerError::semantic_error_with_code(
                    format!(
                        "A program has one 'start:' block; the first is declared at line {}",
                        existing.location.line
                    ),
                    Some("Merge the statements into a single 'start:' block".to_string()),
                    Some(function.location),
                    // Decision 1.10 (FS-07).
                    "SYN012",
                ));
            }
        }
        *slot = Some(function);
        Ok(())
    }

    /// Lower `reset name` / `reset state` to assignments of the declared
    /// initial values. Inside a screen, `reset state` resets the screen's own
    /// state and `reset name` looks at the screen's state first. A list with
    /// a behavior modifier gets its behavior back after the assignment.
    fn lower_reset(
        &mut self,
        target: &ResetTarget,
        location: &SourceLocation,
    ) -> Result<Vec<HirStatement>, CompilerError> {
        let screen_decls = self
            .current_screen
            .as_ref()
            .and_then(|screen| self.screen_state_decls.get(screen))
            .cloned();
        let targets: Vec<StateDeclInfo> = match target {
            ResetTarget::AllState => screen_decls.unwrap_or_else(|| self.state_decls.clone()),
            ResetTarget::Variable(name) => {
                let found = screen_decls
                    .iter()
                    .flatten()
                    .chain(self.state_decls.iter())
                    .find(|decl| decl.name == *name)
                    .cloned();
                match found {
                    Some(decl) => vec![decl],
                    None => {
                        return Err(CompilerError::semantic_error_with_code(
                            format!(
                                "'reset {}' names no state variable; '{}' is not declared in a 'state:' block",
                                name, name
                            ),
                            Some("Only variables declared in 'state:' can be reset".to_string()),
                            Some(location.clone()),
                            "SEM002",
                        ));
                    }
                }
            }
        };
        let mut statements = Vec::new();
        for decl in targets {
            let value = self.build_expression(&decl.initializer)?;
            statements.push(HirStatement::Assignment {
                target: HirLValue::Variable {
                    name: decl.name.clone(),
                    location: location.clone(),
                },
                value,
                location: location.clone(),
            });
            if decl.list_behavior != ListBehavior::Default {
                statements.push(self.make_set_behavior_stmt(
                    &decl.name,
                    decl.list_behavior,
                    location.clone(),
                ));
            }
        }
        Ok(statements)
    }

    /// Convert AST expression to HIR expression
    /// Location of the first expression whose location is known (non-default),
    /// or the default location when none is.
    fn first_known_location(exprs: &[&HirExpression]) -> SourceLocation {
        let unknown = SourceLocation::default();
        exprs
            .iter()
            .map(|e| e.location())
            .find(|loc| **loc != unknown)
            .cloned()
            .unwrap_or(unknown)
    }

    fn build_expression(&mut self, expr: &Expression) -> Result<HirExpression, CompilerError> {
        if let Some(rewritten) = self.rewrite_language_helper_call(expr)? {
            return self.build_expression_inner(&rewritten);
        }
        self.build_expression_inner(expr)
    }

    fn build_expression_inner(
        &mut self,
        expr: &Expression,
    ) -> Result<HirExpression, CompilerError> {
        match expr {
            Expression::ListLiteral(elements) => {
                // `[title, "x"]`: elements evaluated at runtime. The element
                // type is taken from the first element by the type checker.
                let mut hir_elements = Vec::with_capacity(elements.len());
                for elem in elements {
                    hir_elements.push(self.build_expression(elem)?);
                }
                Ok(HirExpression::Array {
                    elements: hir_elements,
                    element_type: HirType::Void,
                    location: self.enclosing_statement_location(),
                })
            }
            Expression::Literal(value) => {
                // NOTE: Array literals must be converted to HirExpression::Array
                // not HirExpression::Literal, otherwise they get converted to Null in type inference
                match value {
                    Value::List(elements) => {
                        // Convert list literal to Array expression
                        let mut hir_elements = Vec::new();
                        for elem in elements {
                            hir_elements
                                .push(self.build_expression(&Expression::Literal(elem.clone()))?);
                        }

                        // Infer element type from first element, or use Void for empty lists
                        let element_type = if let Some(first_elem) = elements.first() {
                            self.value_to_hir_type(first_elem)
                        } else {
                            HirType::Void // Will be inferred from context in type checker
                        };

                        Ok(HirExpression::Array {
                            elements: hir_elements,
                            element_type,
                            location: self.enclosing_statement_location(),
                        })
                    }
                    _ => Ok(HirExpression::Literal {
                        value: value.clone(),
                        location: self.enclosing_statement_location(),
                    }),
                }
            }

            // `error` is a contextual keyword: a variable outside a handler,
            // the raised message inside one.
            Expression::Variable(name) => {
                let location = self.enclosing_statement_location();
                if name == "error" && !self.error_message_scopes.is_empty() {
                    return self.error_message(&location);
                }
                if let Some(value) = self.file_constants.get(name) {
                    return Ok(HirExpression::Literal {
                        value: value.clone(),
                        location,
                    });
                }
                Ok(HirExpression::Variable {
                    name: name.clone(),
                    location,
                })
            }

            Expression::Binary(left, op, right, op_location) => {
                let hir_left = self.build_expression(left)?;
                let hir_right = self.build_expression(right)?;
                let hir_op = self.convert_binary_op(op);
                // Type errors on the operator point at the operator; a node
                // built without one borrows the first operand location that
                // is known, so it does not point at 0:0.
                let location = op_location
                    .0
                    .clone()
                    .unwrap_or_else(|| Self::first_known_location(&[&hir_left, &hir_right]));

                Ok(HirExpression::BinaryOp {
                    left: Box::new(hir_left),
                    op: hir_op,
                    right: Box::new(hir_right),
                    location,
                })
            }

            Expression::Unary(op, operand) => {
                let hir_operand = self.build_expression(operand)?;
                let hir_op = self.convert_unary_op(op);
                let location = Self::first_known_location(&[&hir_operand]);

                Ok(HirExpression::UnaryOp {
                    op: hir_op,
                    operand: Box::new(hir_operand),
                    location,
                })
            }

            Expression::Call(name, args) => {
                // NOTE: Detect base() calls for parent constructor invocation
                // base() is a special function call that invokes the parent class constructor
                if name == "base" {
                    let hir_args =
                        self.build_call_args("base", args, &SourceLocation::default())?;
                    Ok(HirExpression::BaseCall {
                        arguments: hir_args,
                        location: SourceLocation::default(),
                    })
                } else {
                    let location = self.enclosing_statement_location();
                    let hir_args = self.build_call_args(name, args, &location)?;
                    // `error(message)` in an expression raises like the
                    // statement form (14-error-handling.md): `onError` on
                    // the expression gives its fallback or runs its block.
                    // `__err_raise_value` raises and, if the error is
                    // handled, unwinds before the value is used.
                    let function = if name == "error" && hir_args.len() == 1 {
                        "__err_raise_value".to_string()
                    } else {
                        name.clone()
                    };
                    Ok(HirExpression::Call {
                        function,
                        arguments: hir_args,
                        location,
                    })
                }
            }

            Expression::MethodCall {
                object,
                method,
                arguments,
                location,
            } => {
                // `Rules.checkField("name", value)` names a field of the
                // block (gap F-5).
                if let (Expression::Variable(class), "checkField") =
                    (object.as_ref(), method.as_str())
                {
                    if let (Some(fields), Some(Expression::Literal(Value::String(field)))) =
                        (self.validator_fields.get(class), arguments.first())
                    {
                        if !fields.contains(field) {
                            return Err(CompilerError::semantic_error_with_code(
                                format!("validator {class} has no field {field}"),
                                Some(format!("The fields of {class} are {}", fields.join(", "))),
                                Some(location.clone()),
                                "VAL005",
                            ));
                        }
                    }
                }

                let hir_object = self.build_expression(object)?;

                // The receiver's class is not known here, so a call with named
                // arguments keeps them in the order written together with their
                // labels; the type checker matches them to the parameters of the
                // receiver's own method (FUNC008-FUNC011).
                let mut argument_labels: Vec<Option<String>> = Vec::new();
                let mut hir_args = Vec::with_capacity(arguments.len());
                let named = Self::has_named_args(arguments);
                for argument in arguments {
                    if let Expression::NamedArgBinding { label, value, .. } = argument {
                        argument_labels.push(Some(label.clone()));
                        hir_args.push(self.build_expression(value)?);
                    } else {
                        if named {
                            argument_labels.push(None);
                        }
                        hir_args.push(self.build_expression(argument)?);
                    }
                }

                Ok(HirExpression::MethodCall {
                    receiver: Box::new(hir_object),
                    method: method.clone(),
                    arguments: hir_args,
                    argument_labels,
                    location: location.clone(),
                })
            }

            Expression::PropertyAccess {
                object,
                property,
                location,
            } if matches!(object.as_ref(), Expression::Variable(n) if n == "math")
                && matches!(property.as_str(), "pi" | "e" | "tau") =>
            {
                // `math.pi`, `math.e`, `math.tau`: the constants are values
                // (decision STD-01); they read the same as the call.
                self.build_expression(&Expression::MethodCall {
                    object: object.clone(),
                    method: property.clone(),
                    arguments: Vec::new(),
                    location: location.clone(),
                })
            }

            // `error.message` / `error.code` inside an `onError` handler.
            Expression::PropertyAccess {
                object,
                property,
                location,
            } if !self.error_message_scopes.is_empty()
                && match object.as_ref() {
                    Expression::ErrorVariable { .. } => true,
                    Expression::Variable(n) => n == "error",
                    _ => false,
                } =>
            {
                self.error_field(property, location)
            }

            Expression::PropertyAccess {
                object,
                property,
                location,
            } => {
                let hir_object = self.build_expression(object)?;

                Ok(HirExpression::FieldAccess {
                    object: Box::new(hir_object),
                    field: property.clone(),
                    location: location.clone(),
                })
            }

            Expression::ListAccess(array, index) => {
                let hir_array = self.build_expression(array)?;
                let hir_index = self.build_expression(index)?;

                Ok(HirExpression::Index {
                    array: Box::new(hir_array),
                    index: Box::new(hir_index),
                    location: self.enclosing_statement_location(),
                })
            }

            Expression::ObjectCreation {
                class_name,
                arguments,
                location,
            } => {
                // The constructor signature is registered under the class name.
                let hir_args = self.build_call_args(class_name, arguments, location)?;

                Ok(HirExpression::Constructor {
                    class_name: class_name.clone(),
                    arguments: hir_args,
                    location: location.clone(),
                })
            }

            Expression::NamespaceCall {
                namespace,
                function,
                arguments,
                location,
            } => {
                let hir_args = arguments
                    .iter()
                    .map(|arg| self.build_expression(arg))
                    .collect::<Result<Vec<_>, _>>()?;

                Ok(HirExpression::NamespaceCall {
                    namespace: namespace.clone(),
                    function: function.clone(),
                    arguments: hir_args,
                    location: location.clone(),
                })
            }

            Expression::StaticMethodCall {
                namespace,
                class_name,
                method,
                arguments,
                location,
            } => {
                let hir_args = arguments
                    .iter()
                    .map(|arg| self.build_expression(arg))
                    .collect::<Result<Vec<_>, _>>()?;

                Ok(HirExpression::StaticMethodCall {
                    namespace: namespace.clone(),
                    class_name: class_name.clone(),
                    method: method.clone(),
                    arguments: hir_args,
                    location: location.clone(),
                })
            }

            Expression::OnError {
                expression,
                fallback,
                location,
            } => {
                let hir_expression = self.build_expression(expression)?;
                self.error_message_scopes.push(ErrorMessageScope::Fallback);
                let hir_fallback = self.build_expression(fallback);
                self.error_message_scopes.pop();
                let hir_fallback = hir_fallback?;

                Ok(HirExpression::OnError {
                    expression: Box::new(hir_expression),
                    fallback: Box::new(hir_fallback),
                    location: location.clone(),
                })
            }

            Expression::Conditional {
                condition,
                then_expr,
                else_expr,
                location,
            } => {
                let hir_condition = self.build_expression(condition)?;
                let hir_then = self.build_expression(then_expr)?;
                let hir_else = self.build_expression(else_expr)?;

                Ok(HirExpression::Conditional {
                    condition: Box::new(hir_condition),
                    then_expr: Box::new(hir_then),
                    else_expr: Box::new(hir_else),
                    location: location.clone(),
                })
            }

            // NOTE: Handle base() calls from AST
            // The parser creates Expression::BaseCall, so we must handle it here
            Expression::BaseCall {
                arguments,
                location,
            } => {
                // For `base()`, we look up the parent class constructor.
                // At this point we don't know the parent class name, so we use "base"
                // as the registry key and fall back to positional if not found.
                let hir_args = self.build_call_args("base", arguments, location)?;

                Ok(HirExpression::BaseCall {
                    arguments: hir_args,
                    location: location.clone(),
                })
            }

            Expression::ObjectLiteral { fields, location } => {
                let mut hir_fields = Vec::with_capacity(fields.len());
                for (key, value) in fields {
                    let hir_value = self.build_expression(value)?;
                    hir_fields.push((key.clone(), hir_value));
                }
                Ok(HirExpression::ObjectLiteral {
                    fields: hir_fields,
                    location: location.clone(),
                })
            }

            // `start expr` — async launch marker; strip the wrapper and build the inner call.
            // The async dispatch is handled at statement level (LaterAssignment / Background).
            Expression::StartExpression { expression, .. } => self.build_expression(expression),

            // NamedArgBinding is consumed entirely within build_call_args.
            // If we reach here it means the parser emitted a NamedArgBinding in a
            // position that is not a call argument list (e.g. a standalone expression).
            // Emit a clear semantic error rather than silently producing garbage code.
            Expression::NamedArgBinding {
                label, location, ..
            } => Err(CompilerError::semantic_error_with_code(
                format!(
                    "named argument `{}:` used outside of a function call argument list",
                    label
                ),
                Some(
                    "Named argument syntax `label: value` is only valid inside call parentheses"
                        .to_string(),
                ),
                Some(location.clone()),
                "FUNC008",
            )),

            Expression::StringInterpolation(parts) => {
                // Lower `"hello {x}"` to a left-folded string concatenation:
                //   "hello " + x.toString()
                //
                // **Why this needs its own arm**: the catch-all below converts
                // any unmatched expression into `HirExpression::Literal { Value::Void }`,
                // which means before this fix a string literal with interpolation
                // silently became an empty string at runtime — no compile error
                // even when the interpolated identifier was undefined. The Void
                // literal also bypassed the resolver entirely, so the user got
                // no diagnostic. That is dashboard fp 224922a73397
                // (SEM-INTERP-UNDEFINED). The fix: build a proper HIR expression
                // so the resolver visits each interpolated subexpression like any
                // other use, emitting SEM006/SEM007 for undefined identifiers in
                // exactly the same way it would for `print(undefined_x)`.
                //
                // Wrapping every interpolation in `.toString()` mirrors what the
                // user would write by hand and forces the unified-type concat
                // contract. Calling `.toString()` on a value that's already a
                // string is harmless (string has an identity `toString`); calling
                // it on a value that has no `toString` produces a clear SEM007
                // pointing at the interpolation site rather than silently dropping
                // the result.
                let loc = SourceLocation::default();
                if parts.is_empty() {
                    return Ok(HirExpression::Literal {
                        value: Value::String(String::new()),
                        location: loc,
                    });
                }

                let mut acc: Option<HirExpression> = None;
                for part in parts {
                    let piece = match part {
                        StringPart::Text(text) => HirExpression::Literal {
                            value: Value::String(text.clone()),
                            location: loc.clone(),
                        },
                        StringPart::Interpolation(inner_expr) => {
                            let inner_hir = self.build_expression(inner_expr)?;
                            HirExpression::MethodCall {
                                argument_labels: Vec::new(),
                                receiver: Box::new(inner_hir),
                                method: "toString".to_string(),
                                arguments: vec![],
                                location: loc.clone(),
                            }
                        }
                    };
                    acc = Some(match acc {
                        None => piece,
                        Some(prev) => HirExpression::BinaryOp {
                            left: Box::new(prev),
                            op: HirBinaryOp::Add,
                            right: Box::new(piece),
                            location: loc.clone(),
                        },
                    });
                }

                Ok(acc.expect("non-empty parts already produced acc above"))
            }

            // SEM001: an `OrmQuery` reaching the HIR builder means no plugin claimed
            // the `Model.<verb>:` pattern. The most common cause is a typo in the
            // verb name (`User.fnd:` instead of `User.find:`) or a verb that no
            // installed plugin handles. Surface this as a hard error instead of
            // silently lowering to void — see bug SILENT-DROP.
            Expression::OrmQuery {
                model,
                verb,
                location,
                ..
            } => Err(CompilerError::semantic_error_with_code(
                format!(
                    "SEM001: unknown ORM verb `{}.{}:` — no installed plugin handles this expression block",
                    model, verb
                ),
                Some(
                    "Check the verb spelling (e.g. `find`, `first`, `insert`, `insert_id`, \
                     `update`, `upsert`, `delete`, `count`, `exists`, `paginate`, `cursor`) \
                     and ensure the library that owns this verb is named in `libraries:`."
                        .to_string(),
                ),
                Some(location.clone()),
                "SEM001",
            )),

            // `error` in an `onError` handler is the raised message
            // (14-error-handling.md).
            Expression::ErrorVariable { location } => self.error_message(location),

            // An `expr onError:` block is a statement form, lowered in
            // `build_block_inner`; in expression position it has no lowering.
            Expression::OnErrorBlock { location, .. } => Err(CompilerError::syntax_error(
                "This expression form is not supported here".to_string(),
                None,
                Some(location.clone()),
            )),
        }
    }

    /// Convert AST binary operator to HIR binary operator
    fn convert_binary_op(&self, op: &BinaryOperator) -> HirBinaryOp {
        match op {
            BinaryOperator::Add => HirBinaryOp::Add,
            BinaryOperator::Subtract => HirBinaryOp::Subtract,
            BinaryOperator::Multiply => HirBinaryOp::Multiply,
            BinaryOperator::Divide => HirBinaryOp::Divide,
            BinaryOperator::Modulo => HirBinaryOp::Modulo,
            BinaryOperator::Power => HirBinaryOp::Power,
            BinaryOperator::Equal => HirBinaryOp::Equal,
            BinaryOperator::NotEqual => HirBinaryOp::NotEqual,
            BinaryOperator::Less => HirBinaryOp::Less,
            BinaryOperator::Greater => HirBinaryOp::Greater,
            BinaryOperator::LessEqual => HirBinaryOp::LessEqual,
            BinaryOperator::GreaterEqual => HirBinaryOp::GreaterEqual,
            BinaryOperator::Is => HirBinaryOp::Is,
            BinaryOperator::And => HirBinaryOp::And,
            BinaryOperator::Or => HirBinaryOp::Or,
            BinaryOperator::Default => HirBinaryOp::NullCoalesce,
        }
    }

    /// Convert AST unary operator to HIR unary operator
    fn convert_unary_op(&self, op: &UnaryOperator) -> HirUnaryOp {
        match op {
            UnaryOperator::Negate => HirUnaryOp::Negate,
            UnaryOperator::Not => HirUnaryOp::Not,
            UnaryOperator::RequiredAssert => HirUnaryOp::Required,
        }
    }

    fn value_to_hir_type(&self, value: &Value) -> HirType {
        match value {
            Value::Integer(_) => HirType::Integer,
            Value::UnsignedInteger(_) => HirType::Integer64u,
            Value::Number(_) => HirType::Number,
            Value::String(_) => HirType::String,
            Value::Boolean(_) => HirType::Boolean,
            Value::List(elements) => {
                let element_type = if let Some(first) = elements.first() {
                    Box::new(self.value_to_hir_type(first))
                } else {
                    // Empty list - use Void as placeholder, will be inferred from context
                    Box::new(HirType::Void)
                };
                HirType::List(element_type)
            }
            Value::Matrix(_) => {
                // Matrix type will be inferred properly in type checker
                HirType::Matrix(Box::new(HirType::Number))
            }
            Value::None => HirType::Void,
        }
    }

    /// Convert AST state block to HIR state block
    fn build_state_block(
        &mut self,
        state_block: &crate::ast::StateBlock,
    ) -> Result<HirStateBlock, CompilerError> {
        let declarations = state_block
            .declarations
            .iter()
            .map(|decl| self.build_state_declaration(decl))
            .collect::<Result<Vec<_>, _>>()?;

        let computed = state_block
            .computed
            .iter()
            .map(|comp| self.build_computed_declaration(comp))
            .collect::<Result<Vec<_>, _>>()?;

        // The state's `always:` invariants (decision 3.4)
        let rules = if let Some(rules_block) = &state_block.rules {
            rules_block
                .rules
                .iter()
                .map(|rule| -> Result<_, CompilerError> {
                    Ok(crate::ast::SourcedCondition {
                        condition: self.build_expression(&rule.condition)?,
                        text: rule.text.clone(),
                        line: rule.line,
                    })
                })
                .collect::<Result<Vec<_>, _>>()?
        } else {
            Vec::new()
        };

        let scope = match state_block.scope {
            crate::ast::StateScope::App => HirStateScope::App,
            crate::ast::StateScope::Screen => HirStateScope::Screen,
        };

        Ok(HirStateBlock {
            declarations,
            computed,
            rules,
            scope,
            location: state_block.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST state declaration to HIR state declaration
    fn build_state_declaration(
        &mut self,
        decl: &crate::ast::StateDeclaration,
    ) -> Result<HirStateDeclaration, CompilerError> {
        self.check_not_constant_name(&decl.name, "State variable", decl.location.clone())?;
        let state_type = self.build_type(&decl.type_)?;
        let initializer = self.build_expression(&decl.initializer)?;

        Ok(HirStateDeclaration {
            name: decl.name.clone(),
            state_type,
            initializer,
            is_private: decl.is_private,
            list_behavior: list_behavior_of(&decl.type_),
            location: decl.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST computed declaration to HIR computed declaration
    fn build_computed_declaration(
        &mut self,
        comp: &crate::ast::ComputedDeclaration,
    ) -> Result<HirComputedDeclaration, CompilerError> {
        let computed_type = self.build_type(&comp.type_)?;
        let body = self.build_block(&comp.body)?;

        Ok(HirComputedDeclaration {
            name: comp.name.clone(),
            computed_type,
            body,
            location: comp.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST watch block to HIR watch block
    fn build_watch_block(
        &mut self,
        watch: &crate::ast::WatchBlock,
    ) -> Result<HirWatchBlock, CompilerError> {
        let body = self.build_block(&watch.body)?;

        Ok(HirWatchBlock {
            targets: watch.targets.clone(),
            body,
            location: watch.location.clone().unwrap_or_default(),
        })
    }

    // =========================================================================
    // String-accumulator-loop rewrite (CMP-SSR-MALLOC-OOM-PAGE-RENDER)
    //
    // Detects:
    //     string acc = ""
    //     while <cond>             // or `for` over a range
    //         …
    //         acc = acc + <expr>   // exactly one self-append, anywhere in body
    //         …
    //
    // and rewrites it to:
    //
    //     integer __sb_N = string_builder_new()
    //     while <cond>
    //         …
    //         __sb_N = string_builder_append(__sb_N, <expr>)
    //         …
    //     string acc = string_builder_finalize(__sb_N)
    //
    // Disqualifiers (any one falls back to the slow path):
    //   - The initializer isn't a literal "" empty string.
    //   - `acc` is read anywhere in the loop body other than as the LHS of the
    //     unique self-append (e.g. `print(acc)`, `acc.length()`, `other = acc`).
    //   - `acc` is written anywhere else in the body.
    //   - The body contains an early `return` (would observe partial state).
    //   - The body contains a `LaterAssignment` or `Background` (suspension
    //     points could observe `acc`).
    //   - The body contains a `break` (would leave the builder unfinalized
    //     in a way that exposes `acc` mid-flight).
    //   - `acc = expr + acc` (prepend) — design is append-only.
    //
    // The rewrite is bottom-up because `build_block` runs this pass at the
    // tail of every recursive call, so nested accumulator loops are
    // rewritten before their enclosing ones.
    // =========================================================================

    /// Walk the block's statements looking for `string acc = ""` declarations
    /// and a downstream loop that uses `acc` in the accumulator pattern.
    /// Rewrite each match in place.
    ///
    /// Adjacency rule: the decl does NOT have to be immediately before the
    /// loop. The original sketch required strict adjacency, but the
    /// canonical SSR repro intersperses an `integer i = 0` between
    /// `string acc = ""` and `while`, so strict adjacency would never
    /// fire on the very pattern the rewrite exists to handle. We instead
    /// scan forward from each candidate decl, verifying no intervening
    /// statement reads or writes `acc`, until we hit either:
    ///   - a matching loop (rewrite),
    ///   - a statement that observes `acc` (give up on this decl),
    ///   - the end of the block (give up).
    fn rewrite_string_accumulator_loops(&mut self, stmts: &mut Vec<HirStatement>) {
        let mut i = 0;
        while i + 1 < stmts.len() {
            // Quick filter: this position must hold `string <name> = ""`.
            let Some(acc_name) = Self::accumulator_decl_name(&stmts[i]) else {
                i += 1;
                continue;
            };

            // Scan forward for the loop that consumes this accumulator,
            // bailing if any intervening statement touches `acc`.
            let mut scan = i + 1;
            let mut matched_loop_idx: Option<usize> = None;
            while scan < stmts.len() {
                if Self::stmt_is_accumulator_loop(&stmts[scan], &acc_name) {
                    matched_loop_idx = Some(scan);
                    break;
                }
                // Intervening statement — verify it doesn't touch `acc`.
                let mut probe = AccumulatorAnalysis::default();
                Self::analyze_stmt_for_accumulator(&stmts[scan], &acc_name, &mut probe);
                if probe.disqualified || probe.reads > 0 || probe.self_appends > 0 {
                    break;
                }
                scan += 1;
            }

            let Some(loop_idx) = matched_loop_idx else {
                i += 1;
                continue;
            };

            // Pattern is committed; clone the decl + loop, run the
            // full rewrite, splice the result back in.
            let decl_clone = stmts[i].clone();
            let loop_clone = stmts[loop_idx].clone();
            let outer_scalars = Self::scalar_decl_names(&stmts[..loop_idx]);
            let Some(rewrite) =
                self.try_match_accumulator_pair(&decl_clone, &loop_clone, &outer_scalars)
            else {
                i += 1;
                continue;
            };

            // Extract acc_name + decl_loc from the ORIGINAL decl before we
            // replace it — needed if we emit the mem-scope wrap below.
            let (orig_acc_name, orig_decl_loc) = match &stmts[i] {
                HirStatement::VariableDeclaration { name, location, .. } => {
                    (name.clone(), location.clone())
                }
                _ => unreachable!("accumulator_decl_name pre-validated shape"),
            };

            // Splice the rewrite:
            //   - optionally emit mem_scope_push BEFORE the decl (only when
            //     rewrite.mem_scope_mark is Some — the body-safety predicate
            //     fired). This shifts every subsequent index by +1.
            //   - replace decl at i (or i+1 if push was inserted) with
            //     decl_replacement,
            //   - optionally insert seed_append (seeds the builder with the
            //     accumulator's initial non-empty literal; resolves
            //     CODEGEN-STRING-ACCUM-NON-EMPTY-INIT-LEAK),
            //   - replace the (now-shifted) loop with replacement_loop,
            //   - insert finalize_decl after the loop,
            //   - optionally emit `acc = scope_pop_keeping(mark, acc)`
            //     immediately after the finalize.
            let mut cursor = i;
            let scope_wrap = rewrite.mem_scope_mark.clone();
            if let Some(mark_name) = &scope_wrap {
                let push_decl = HirStatement::VariableDeclaration {
                    name: mark_name.clone(),
                    var_type: HirType::Integer32,
                    initializer: Some(HirExpression::Call {
                        function: "scope_push".to_string(),
                        arguments: vec![],
                        location: orig_decl_loc.clone(),
                    }),
                    is_mutable: false,
                    location: orig_decl_loc.clone(),
                };
                stmts.insert(cursor, push_decl);
                cursor += 1;
            }
            stmts[cursor] = rewrite.decl_replacement;
            let mut shifted_loop_idx = if scope_wrap.is_some() {
                loop_idx + 1
            } else {
                loop_idx
            };
            let insert_at = cursor + 1;
            if let Some(seed_append) = rewrite.seed_append {
                stmts.insert(insert_at, seed_append);
                shifted_loop_idx += 1;
            }
            stmts[shifted_loop_idx] = rewrite.replacement_loop;
            stmts.insert(shifted_loop_idx + 1, rewrite.finalize_decl);
            // Emit `acc = scope_pop_keeping(mark, acc)` after the finalize
            // if wrapping. Rebinds acc to the moved-below-mark pointer so
            // downstream readers see a valid string.
            let mut post_finalize_extra = 0usize;
            if let Some(mark_name) = &scope_wrap {
                let pop_assign = HirStatement::Assignment {
                    target: HirLValue::Variable {
                        name: orig_acc_name.clone(),
                        location: orig_decl_loc.clone(),
                    },
                    value: HirExpression::Call {
                        function: "scope_pop_keeping".to_string(),
                        arguments: vec![
                            HirExpression::Variable {
                                name: mark_name.clone(),
                                location: orig_decl_loc.clone(),
                            },
                            HirExpression::Variable {
                                name: orig_acc_name.clone(),
                                location: orig_decl_loc.clone(),
                            },
                        ],
                        location: orig_decl_loc.clone(),
                    },
                    location: orig_decl_loc.clone(),
                };
                stmts.insert(shifted_loop_idx + 2, pop_assign);
                post_finalize_extra += 1;
            }

            // Post-splice: try the outer-scope-string-reassign carryover
            // rewrite for any string variable declared BETWEEN the
            // accumulator decl and the loop, that is:
            //   - initialized from a call returning a string,
            //   - read in the loop's condition,
            //   - reassigned exactly once inside the loop body via a call
            //     returning a string,
            //   - not captured into an outer-scope collection or returned,
            //   - has no other write inside the loop.
            //
            // The rewrite wraps both writes in `carryover_copy(<call>, s)`
            // and threads a parity local so successive writes alternate
            // between slot 0 and slot 1. See
            // `src/codegen/native_stdlib/carryover.rs` for the pool
            // layout and the ping-pong safety invariant. Resolves
            // CODEGEN-LOOP-OUTER-STRING-REASSIGN-LEAK (88dc6aeb0f8e).
            // Carryover pass runs on the region between the (post-wrap)
            // decl and the loop. When we inserted a push_decl, the builder
            // decl now sits at `cursor` = i + 1, so scan from cursor + 1.
            let carryover_start = cursor + 1;
            let added =
                self.apply_outer_string_carryover_rewrite(stmts, carryover_start, shifted_loop_idx);

            // Resume scanning after the newly inserted finalize (and any
            // parity decls the carryover pass inserted before the loop),
            // plus any post-finalize extras (scope_pop_keeping assignment).
            i = shifted_loop_idx + 2 + added + post_finalize_extra;
        }
    }

    /// Detect and rewrite the outer-scope-string-reassign leak pattern
    /// for the accumulator-rewritten loop at `stmts[loop_idx]`. Scans
    /// `stmts[start_idx..loop_idx]` for a candidate `string X = <call>`
    /// decl and, on match, rewrites both the initial decl and the
    /// in-loop assignment to route through `carryover_copy`. Returns
    /// the number of statements inserted BEFORE `loop_idx` so the
    /// caller can shift its cursor.
    ///
    /// Returns 0 (and leaves `stmts` unchanged) when no candidate is
    /// found or the safety invariants aren't met. Multiple candidates
    /// are handled in one call: each qualifying decl in the search
    /// range gets its own rewrite with its own parity local.
    fn apply_outer_string_carryover_rewrite(
        &mut self,
        stmts: &mut Vec<HirStatement>,
        start_idx: usize,
        loop_idx: usize,
    ) -> usize {
        let mut inserted = 0usize;
        let mut cursor = start_idx;
        while cursor < loop_idx + inserted {
            // Candidate must be `string <name> = <call-returning-string>`.
            let Some((x_name, x_call, decl_loc)) =
                Self::extract_outer_string_reassign_candidate(&stmts[cursor])
            else {
                cursor += 1;
                continue;
            };

            // The loop (now at loop_idx + inserted) must:
            //   1. Read `x_name` in its condition (a plain read, not a
            //      write — the loop is a `While` after the accumulator
            //      rewrite).
            //   2. Contain exactly one `x_name = <call-returning-string>`
            //      assignment inside its body.
            //   3. Contain no other write to `x_name`.
            //   4. Not escape `x_name` via any storing call
            //      (list.push, pairs.set, ...) inside the body.
            let loop_stmt_idx = loop_idx + inserted;
            let HirStatement::While {
                condition,
                body,
                location: loop_loc,
            } = &stmts[loop_stmt_idx]
            else {
                // Only While loops are rewritten by the accumulator
                // pass; a For loop here means the pattern doesn't
                // match. Bail on this candidate.
                cursor += 1;
                continue;
            };
            if !Self::expr_reads_variable(condition, &x_name) {
                cursor += 1;
                continue;
            }
            let Some(_new_call_expr) = Self::find_unique_reassign_call(body, &x_name) else {
                cursor += 1;
                continue;
            };
            let mut escaping = std::collections::HashSet::new();
            Self::collect_escaping_body_local_names(body, &mut escaping);
            if escaping.contains(&x_name) {
                cursor += 1;
                continue;
            }
            // Reject if `x_name` is returned or otherwise escapes the
            // block AFTER the loop. Simplest safe rule: bail if any
            // statement after the loop's finalize reads `x_name`.
            // Reads of `x_name` after the loop observe the last-iter
            // slot content — which stays valid until this HIR-level
            // scope exits, because we never call the carryover helper
            // again. That's OK. But a `return x` from an outer
            // function would keep the pointer live past the scope
            // exit; we conservatively reject.
            let post_start = loop_stmt_idx + 1;
            if Self::any_stmt_stores_or_returns_variable(&stmts[post_start..], &x_name) {
                cursor += 1;
                continue;
            }

            // All invariants met. Emit the rewrite.
            let carryover_id = self.carryover_counter;
            self.carryover_counter += 1;
            let parity_name = format!("__carryover_{carryover_id}_parity");
            let pool_name = format!("__carryover_{carryover_id}_pool");
            let loc = decl_loc.clone();
            let loop_loc = loop_loc.clone();
            let _ = x_call; // decl's initializer is left in place.

            // 1. Leave the initial `string X = <call>` decl UNCHANGED so the
            //    resolver's Any→String coercion still runs on the call
            //    result (needed when the call returns Any, e.g. `json.get`).
            //    Immediately after, insert `X = carryover_copy(X, 0)` so the
            //    coerced string pointer gets copied into pool slot 0 and
            //    `X` is re-bound to point at that slot.
            //
            // 2. Then insert `integer __carryover_N_parity = 0`.
            let initial_wrap = HirStatement::Assignment {
                target: HirLValue::Variable {
                    name: x_name.clone(),
                    location: loc.clone(),
                },
                value: Self::make_carryover_copy_call(
                    HirExpression::Variable {
                        name: x_name.clone(),
                        location: loc.clone(),
                    },
                    0,
                    &pool_name,
                    &loc,
                ),
                location: loc.clone(),
            };
            let parity_decl = HirStatement::VariableDeclaration {
                name: parity_name.clone(),
                var_type: HirType::Integer32,
                initializer: Some(HirExpression::Literal {
                    value: Value::Integer(0),
                    location: loc.clone(),
                }),
                is_mutable: true,
                location: loc.clone(),
            };
            // This variable's own pool pair. Allocated here, before the
            // loop, so a loop running inside another loop's iteration gets
            // a fresh pair instead of overwriting the outer loop's slots.
            let pool_decl = HirStatement::VariableDeclaration {
                name: pool_name.clone(),
                var_type: HirType::Integer32,
                initializer: Some(HirExpression::Call {
                    function: "carryover_pool_new".to_string(),
                    arguments: vec![],
                    location: loc.clone(),
                }),
                is_mutable: false,
                location: loc.clone(),
            };
            stmts.insert(cursor + 1, pool_decl);
            stmts.insert(cursor + 2, initial_wrap);
            stmts.insert(cursor + 3, parity_decl);
            inserted += 3;
            let loop_stmt_idx_after = loop_stmt_idx + 3;

            // 3. Inside the loop body, replace the assignment
            //    `X = <call>` with three statements:
            //       X = <call>                                (unchanged; keeps coercion)
            //       __carryover_N_parity = 1 - __carryover_N_parity
            //       X = carryover_copy(X, __carryover_N_parity)
            if let HirStatement::While { body, .. } = &mut stmts[loop_stmt_idx_after] {
                Self::rewrite_carryover_reassign_in_block(
                    body,
                    &x_name,
                    &parity_name,
                    &pool_name,
                    &loop_loc,
                );
            }

            cursor += 4; // advance past decl, pool_decl, initial_wrap, parity_decl.
        }
        inserted
    }

    /// Return Some((name, call_expr, decl_location)) when `stmt` is a
    /// `string <name> = <Call | NamespaceCall | MethodCall>` — the
    /// candidate shape for the outer-scope carryover rewrite. The
    /// call's return type is not verified here (we rely on the
    /// declaration's `HirType::String` annotation as the type-check
    /// witness). Non-string decls and decls whose initializer is not
    /// a call are rejected.
    fn extract_outer_string_reassign_candidate(
        stmt: &HirStatement,
    ) -> Option<(String, HirExpression, SourceLocation)> {
        let HirStatement::VariableDeclaration {
            name,
            var_type,
            initializer: Some(init),
            location,
            ..
        } = stmt
        else {
            return None;
        };
        if !matches!(var_type, HirType::String) {
            return None;
        }
        if !Self::is_string_returning_call(init) {
            return None;
        }
        Some((name.clone(), init.clone(), location.clone()))
    }

    /// True when `expr` is a call form whose result is a string. We
    /// accept `Call`, `NamespaceCall`, `MethodCall`, and
    /// `StaticMethodCall` here — the resolver has already type-checked
    /// the enclosing `string X = ...` decl, so the call's return type
    /// is guaranteed to be String. Rejecting non-call shapes (variable
    /// reads, literals, concat chains) matches the design invariant
    /// that the rewrite is only useful when the initializer produces
    /// a fresh heap allocation per call.
    fn is_string_returning_call(expr: &HirExpression) -> bool {
        matches!(
            expr,
            HirExpression::Call { .. }
                | HirExpression::NamespaceCall { .. }
                | HirExpression::MethodCall { .. }
                | HirExpression::StaticMethodCall { .. }
        )
    }

    /// Walk `body` looking for the unique `<name> = <call>` assignment
    /// (any depth). Returns Some(the call expression) only when:
    ///   - exactly one such assignment exists,
    ///   - no other write to `<name>` exists,
    ///   - the RHS is a string-returning call.
    fn find_unique_reassign_call(body: &HirBlock, name: &str) -> Option<HirExpression> {
        let mut found: Option<HirExpression> = None;
        let mut disqualified = false;
        Self::scan_reassigns_in_block(body, name, &mut found, &mut disqualified);
        if disqualified {
            None
        } else {
            found
        }
    }

    fn scan_reassigns_in_block(
        block: &HirBlock,
        name: &str,
        found: &mut Option<HirExpression>,
        disqualified: &mut bool,
    ) {
        for stmt in &block.statements {
            if *disqualified {
                return;
            }
            Self::scan_reassigns_in_stmt(stmt, name, found, disqualified);
        }
    }

    fn scan_reassigns_in_stmt(
        stmt: &HirStatement,
        name: &str,
        found: &mut Option<HirExpression>,
        disqualified: &mut bool,
    ) {
        match stmt {
            HirStatement::Assignment {
                target: HirLValue::Variable { name: lhs_name, .. },
                value,
                ..
            } if lhs_name == name => {
                if !Self::is_string_returning_call(value) {
                    // Assignment shape doesn't match — e.g.
                    // `X = other_string + suffix`. Bail so the
                    // caller doesn't rewrite anything.
                    *disqualified = true;
                    return;
                }
                if found.is_some() {
                    // Second reassign — pattern rejects.
                    *disqualified = true;
                    return;
                }
                *found = Some(value.clone());
            }
            HirStatement::Assignment { .. } => {}
            HirStatement::VariableDeclaration { name: n, .. } => {
                if n == name {
                    // A nested re-declaration would shadow the outer
                    // variable — safest to bail rather than reason
                    // about scoping.
                    *disqualified = true;
                }
            }
            HirStatement::If {
                then_branch,
                else_branch,
                ..
            } => {
                Self::scan_reassigns_in_block(then_branch, name, found, disqualified);
                if let Some(eb) = else_branch {
                    Self::scan_reassigns_in_block(eb, name, found, disqualified);
                }
            }
            HirStatement::While { body, .. } | HirStatement::For { body, .. } => {
                // A nested loop reassigning `X` is beyond the pattern
                // scope — bail to keep safety analysis simple.
                let mut inner = None;
                let mut inner_disq = false;
                Self::scan_reassigns_in_block(body, name, &mut inner, &mut inner_disq);
                if inner.is_some() || inner_disq {
                    *disqualified = true;
                }
            }
            _ => {}
        }
    }

    /// For the single `<name> = <call>` assignment inside `block` (recursing
    /// into if/else), leave it in place and append two statements after
    /// it so the sequence becomes:
    ///     <name> = <call>                              (unchanged;
    ///                                                   keeps the resolver's
    ///                                                   Any→String coercion
    ///                                                   on the call result)
    ///     __parity = 1 - __parity
    ///     <name> = carryover_copy(<name>, __parity)
    ///
    /// Precondition: `find_unique_reassign_call` returned Some for this
    /// (block, name) pair.
    fn rewrite_carryover_reassign_in_block(
        block: &mut HirBlock,
        x_name: &str,
        parity_name: &str,
        pool_name: &str,
        loc: &SourceLocation,
    ) {
        let mut i = 0;
        while i < block.statements.len() {
            let is_target = matches!(
                &block.statements[i],
                HirStatement::Assignment {
                    target: HirLValue::Variable { name, .. },
                    value,
                    ..
                } if name == x_name && Self::is_string_returning_call(value)
            );

            if is_target {
                let assign_loc =
                    if let HirStatement::Assignment { location, .. } = &block.statements[i] {
                        location.clone()
                    } else {
                        unreachable!("matched Assignment above");
                    };

                let flip = HirStatement::Assignment {
                    target: HirLValue::Variable {
                        name: parity_name.to_string(),
                        location: assign_loc.clone(),
                    },
                    value: HirExpression::BinaryOp {
                        op: HirBinaryOp::Subtract,
                        left: Box::new(HirExpression::Literal {
                            value: Value::Integer(1),
                            location: assign_loc.clone(),
                        }),
                        right: Box::new(HirExpression::Variable {
                            name: parity_name.to_string(),
                            location: assign_loc.clone(),
                        }),
                        location: assign_loc.clone(),
                    },
                    location: assign_loc.clone(),
                };
                let wrapped = HirStatement::Assignment {
                    target: HirLValue::Variable {
                        name: x_name.to_string(),
                        location: assign_loc.clone(),
                    },
                    value: Self::make_carryover_copy_call_with_parity(
                        HirExpression::Variable {
                            name: x_name.to_string(),
                            location: assign_loc.clone(),
                        },
                        parity_name,
                        pool_name,
                        &assign_loc,
                    ),
                    location: assign_loc,
                };
                block.statements.insert(i + 1, flip);
                block.statements.insert(i + 2, wrapped);
                i += 3;
                continue;
            }

            if let HirStatement::If {
                then_branch,
                else_branch,
                ..
            } = &mut block.statements[i]
            {
                Self::rewrite_carryover_reassign_in_block(
                    then_branch,
                    x_name,
                    parity_name,
                    pool_name,
                    loc,
                );
                if let Some(eb) = else_branch {
                    Self::rewrite_carryover_reassign_in_block(
                        eb,
                        x_name,
                        parity_name,
                        pool_name,
                        loc,
                    );
                }
            }
            i += 1;
        }
    }

    /// Build a `carryover_copy(<call>, <slot literal>)` expression.
    fn make_carryover_copy_call(
        call_expr: HirExpression,
        slot: i64,
        pool_name: &str,
        loc: &SourceLocation,
    ) -> HirExpression {
        HirExpression::Call {
            function: "carryover_copy".to_string(),
            arguments: vec![
                call_expr,
                HirExpression::Literal {
                    value: Value::Integer(slot),
                    location: loc.clone(),
                },
                HirExpression::Variable {
                    name: pool_name.to_string(),
                    location: loc.clone(),
                },
            ],
            location: loc.clone(),
        }
    }

    /// Build a `carryover_copy(<call>, <parity variable>)` expression.
    fn make_carryover_copy_call_with_parity(
        call_expr: HirExpression,
        parity_name: &str,
        pool_name: &str,
        loc: &SourceLocation,
    ) -> HirExpression {
        HirExpression::Call {
            function: "carryover_copy".to_string(),
            arguments: vec![
                call_expr,
                HirExpression::Variable {
                    name: parity_name.to_string(),
                    location: loc.clone(),
                },
                HirExpression::Variable {
                    name: pool_name.to_string(),
                    location: loc.clone(),
                },
            ],
            location: loc.clone(),
        }
    }

    /// True when any subexpression of `expr` is a `Variable { name }`.
    /// Used to verify that the loop condition reads `x_name` before
    /// applying the carryover rewrite.
    fn expr_reads_variable(expr: &HirExpression, name: &str) -> bool {
        match expr {
            HirExpression::Variable { name: n, .. } => n == name,
            HirExpression::BinaryOp { left, right, .. } => {
                Self::expr_reads_variable(left, name) || Self::expr_reads_variable(right, name)
            }
            HirExpression::UnaryOp { operand, .. } => Self::expr_reads_variable(operand, name),
            HirExpression::Call { arguments, .. }
            | HirExpression::NamespaceCall { arguments, .. }
            | HirExpression::StaticMethodCall { arguments, .. } => {
                arguments.iter().any(|a| Self::expr_reads_variable(a, name))
            }
            HirExpression::MethodCall {
                receiver,
                arguments,
                ..
            } => {
                Self::expr_reads_variable(receiver, name)
                    || arguments.iter().any(|a| Self::expr_reads_variable(a, name))
            }
            HirExpression::FieldAccess { object, .. } => Self::expr_reads_variable(object, name),
            HirExpression::Index { array, index, .. } => {
                Self::expr_reads_variable(array, name) || Self::expr_reads_variable(index, name)
            }
            HirExpression::Cast { expression, .. } => Self::expr_reads_variable(expression, name),
            HirExpression::Constructor { arguments, .. } => {
                arguments.iter().any(|a| Self::expr_reads_variable(a, name))
            }
            HirExpression::Array { elements, .. } => {
                elements.iter().any(|e| Self::expr_reads_variable(e, name))
            }
            _ => false,
        }
    }

    /// True when any statement in `stmts` stores `name` into a
    /// collection (list.push / pairs.set / ...) or returns it — those
    /// exits keep the pointer live past the enclosing scope, which
    /// would dangle once the carryover pool is overwritten (or the
    /// function frame exits). Reads that just observe the value
    /// (`print(x)`, `y = x + z`) are NOT rejected — they only need
    /// the last-iter slot to survive until control leaves the scope,
    /// which it does (the pool is a `__malloc`-allocated block that
    /// lives on the main heap).
    fn any_stmt_stores_or_returns_variable(stmts: &[HirStatement], name: &str) -> bool {
        let mut escaping = std::collections::HashSet::new();
        for stmt in stmts {
            Self::collect_escapes_in_statement(stmt, &mut escaping);
            if let HirStatement::Return {
                value: Some(HirExpression::Variable { name: n, .. }),
                ..
            } = stmt
            {
                if n == name {
                    return true;
                }
            }
        }
        escaping.contains(name)
    }

    /// Single-shot (loop-free) accumulator rewrite. Catches the pattern
    ///
    ///   string acc = ""
    ///   acc = acc + e1 + e2 + ... + eN     [+ further chained appends]
    ///   <any non-write use of acc, or end of block>
    ///
    /// and rewrites it to
    ///
    ///   string __sb_M = string_builder_new()
    ///   __sb_M = string_builder_append(__sb_M, e1)
    ///   __sb_M = string_builder_append(__sb_M, e2)
    ///   ...
    ///   __sb_M = string_builder_append(__sb_M, eN)
    ///   string acc = string_builder_finalize(__sb_M)
    ///   <any non-write use of acc — unchanged because `acc` is rebound
    ///    by the finalize, so downstream readers see a normal string>
    ///
    /// This mirrors what javac/Kotlin/Go do for chained concatenation
    /// outside loops: turn N+1 separate allocations (N concat results,
    /// each stranded on the bump heap, plus the final acc) into one
    /// builder + N appends + one finalize.
    ///
    /// Why a separate pass from `rewrite_string_accumulator_loops`:
    /// the loop matcher requires a `while`/`for` to follow the decl
    /// and runs `try_match_accumulator_pair` which does loop-specific
    /// work (transient-scope wrap, conditional-helper routing). The
    /// single-shot case has none of that — no scope, no helpers, just
    /// a linear sequence of statements producing the final string. We
    /// deliberately do NOT thread the transient arena into this path:
    /// the StringBuilder lives in the function's frame and gets
    /// finalized into a normal __malloc-allocated string before any
    /// caller sees it. The intermediate fragments (`e1..eN`) are local
    /// temporaries the host reclaims on per-request `scope_pop`.
    ///
    /// Plugin emission shape this catches (canonical case for the
    /// outstanding /syntax + /tutorials OOM as of v0.30.378):
    /// `frame.ui` 2.12.x's expand_html_block emits exactly the
    /// chained-RHS shape above for every html: block, and the helpers
    /// it wraps (renderCard, tutorialCard, renderCodeWindow, etc.) get
    /// called from inside SSR loops in the page file. The single-shot
    /// rewrite turns each helper call from ~20 stranded main-heap
    /// allocations into 1.
    fn rewrite_string_accumulator_singleshot(&mut self, stmts: &mut Vec<HirStatement>) {
        let mut i = 0;
        while i + 1 < stmts.len() {
            // Quick filter: this position must hold `string <name> = ""`.
            let Some(acc_name) = Self::accumulator_decl_name(&stmts[i]) else {
                i += 1;
                continue;
            };

            // Scan forward collecting consecutive chained-RHS self-appends.
            // Stop at the first statement that is NOT a self-append (a tail
            // use of `acc` is allowed but does not extend the chain).
            //
            // An intervening statement that reads `acc` outside the LHS slot
            // disqualifies the match — the rewrite invariant requires that
            // `acc` is never observed in its intermediate (pre-finalize)
            // shape, because between the new `__sb_M` decl and the inserted
            // `string acc = string_builder_finalize(__sb_M)` there is no
            // binding named `acc` at all.
            let mut last_append_idx: Option<usize> = None;
            let mut scan = i + 1;
            let mut window_disqualified = false;
            while scan < stmts.len() {
                if Self::stmt_is_chained_self_append(&stmts[scan], &acc_name) {
                    last_append_idx = Some(scan);
                    scan += 1;
                    continue;
                }
                // Not a self-append. Check that it doesn't write `acc`
                // in a disqualifying way. Reads, returns, and other
                // statements are allowed here — they just stop the
                // append window.
                //
                // NOTE: We deliberately do NOT use the full
                // `analyze_stmt_for_accumulator` here — that analyzer
                // treats `return acc` as a disqualifying "early return"
                // because it was designed for the loop case. In the
                // single-shot case, `return acc` is the canonical tail
                // use (every plugin-emitted html: block ends with
                // `return __html`) and must be allowed. The
                // `stmt_writes_acc` predicate only checks for writes.
                if Self::stmt_writes_acc(&stmts[scan], &acc_name) {
                    window_disqualified = true;
                    break;
                }
                // Tail use: end the append window, continue to tail-check.
                break;
            }

            let Some(last_append) = last_append_idx else {
                i += 1;
                continue;
            };

            if window_disqualified {
                i = scan + 1;
                continue;
            }

            // Now verify the rest of the block (after the last append) does
            // not contain a non-canonical write to `acc`. Tail reads are
            // fine (they see the post-finalize string). Tail writes would
            // observe the pre-rewrite shape and break.
            //
            // The rewrite inserts `string acc = string_builder_finalize(__sb)`
            // right after the appends, so all downstream readers see a
            // normal string. We disqualify only on tail writes to `acc`
            // that are not themselves chained-self-appends.
            let mut tail_write_violation = false;
            for stmt in &stmts[last_append + 1..] {
                if Self::stmt_writes_acc(stmt, &acc_name) {
                    tail_write_violation = true;
                    break;
                }
            }
            if tail_write_violation {
                i += 1;
                continue;
            }

            // Commit. Allocate a fresh builder name.
            let sb_name = format!("__sb_{}", self.string_builder_counter);
            let tmark_name = format!("__sb_{}_tmark", self.string_builder_counter);
            self.string_builder_counter += 1;
            // Extract the initial literal from the decl. `accumulator_decl_name`
            // already verified `stmts[i]` is `string <acc> = <string literal>`, so
            // pattern-matching the initializer is guaranteed to succeed.
            let (decl_loc, init_literal) = match &stmts[i] {
                HirStatement::VariableDeclaration {
                    location,
                    initializer:
                        Some(HirExpression::Literal {
                            value: Value::String(s),
                            ..
                        }),
                    ..
                } => (location.clone(), s.clone()),
                _ => {
                    unreachable!("accumulator_decl_name pre-validated this is VariableDeclaration with string-literal initializer")
                }
            };

            // Build the replacement statements. The singleshot rewrite routes
            // the builder through the transient arena (via the `_transient`
            // variants of new/append and the `_to_main` finalize) so that per-
            // call helpers matching this shape (e.g. `render()` returning an
            // html:-block) don't strand their ~500 bytes of doubling growth
            // stages on the main heap on every invocation. Closes
            // SSR-LOOP-CLASS-METHOD-HTMLBLOCK-TRAP (fp `5f77eb36`) and
            // SSR-TUTORIALS-WASM-TRAP-PARTIAL-FIX-334 (fp `4c06a901`).
            //
            //   - tmark_decl:       `integer __sb_M_tmark = transient_scope_enter()`
            //   - decl_replacement: `string __sb_M = string_builder_new_transient()`
            //   - seed_append (optional): `__sb_M = string_builder_append_transient(__sb_M, "<init_literal>")`
            //     emitted only when the original decl had a non-empty literal
            //     initializer (e.g. `string src = "L0\n"`). Without this seed
            //     the initial content is silently dropped — same shape as
            //     the loop-version fix (CODEGEN-STRING-ACCUM-NON-EMPTY-INIT-LEAK,
            //     fingerprint 6fca1073d4bd). Also resolves
            //     SEM007-PLUGIN-EMITTED-FSTR-PARAMS-UNRESOLVED (fp da29eb806cc8).
            //   - flattened appends:   one statement per fragment, replacing
            //                          the N chained self-append statements
            //   - finalize_decl:    `string acc = string_builder_finalize_to_main(__sb_M)`
            //                       — memcpys the finalized bytes into a fresh
            //                       main-heap alloc so the returned pointer
            //                       survives the upcoming scope_exit.
            //   - tmark_exit:       `transient_scope_exit(__sb_M_tmark)` —
            //                       reclaims every builder growth stage +
            //                       any transient body-local strings allocated
            //                       during append-fragment evaluation.
            let tmark_decl = HirStatement::VariableDeclaration {
                name: tmark_name.clone(),
                var_type: HirType::Integer32,
                initializer: Some(HirExpression::Call {
                    function: "transient_scope_enter".to_string(),
                    arguments: vec![],
                    location: decl_loc.clone(),
                }),
                is_mutable: false,
                location: decl_loc.clone(),
            };
            let decl_replacement = HirStatement::VariableDeclaration {
                name: sb_name.clone(),
                var_type: HirType::String,
                initializer: Some(HirExpression::Call {
                    function: "string_builder_new_transient".to_string(),
                    arguments: vec![],
                    location: decl_loc.clone(),
                }),
                is_mutable: true,
                location: decl_loc.clone(),
            };
            let seed_append = if init_literal.is_empty() {
                None
            } else {
                Some(HirStatement::Assignment {
                    target: HirLValue::Variable {
                        name: sb_name.clone(),
                        location: decl_loc.clone(),
                    },
                    value: HirExpression::Call {
                        function: "string_builder_append_transient".to_string(),
                        arguments: vec![
                            HirExpression::Variable {
                                name: sb_name.clone(),
                                location: decl_loc.clone(),
                            },
                            HirExpression::Literal {
                                value: Value::String(init_literal.clone()),
                                location: decl_loc.clone(),
                            },
                        ],
                        location: decl_loc.clone(),
                    },
                    location: decl_loc.clone(),
                })
            };
            let finalize_decl = HirStatement::VariableDeclaration {
                name: acc_name.clone(),
                var_type: HirType::String,
                initializer: Some(HirExpression::Call {
                    function: "string_builder_finalize_to_main".to_string(),
                    arguments: vec![HirExpression::Variable {
                        name: sb_name.clone(),
                        location: decl_loc.clone(),
                    }],
                    location: decl_loc.clone(),
                }),
                is_mutable: true,
                location: decl_loc.clone(),
            };
            let tmark_exit = HirStatement::Expression {
                expression: HirExpression::Call {
                    function: "transient_scope_exit".to_string(),
                    arguments: vec![HirExpression::Variable {
                        name: tmark_name.clone(),
                        location: decl_loc.clone(),
                    }],
                    location: decl_loc.clone(),
                },
                location: decl_loc.clone(),
            };

            // Drain the chained self-append window (i+1..=last_append) and
            // flatten each into per-fragment
            // `__sb = string_builder_append_transient(__sb, eK)` statements
            // via the existing `rewrite_self_append_collect` machinery.
            let mut flattened_appends: Vec<HirStatement> = Vec::new();
            let mut per_call_wrap_counter: usize = 0;
            let drained: Vec<HirStatement> = stmts.drain(i + 1..=last_append).collect();
            for stmt in drained {
                Self::rewrite_self_append_collect(
                    stmt,
                    &acc_name,
                    &sb_name,
                    "string_builder_append_transient",
                    &mut per_call_wrap_counter,
                    &mut flattened_appends,
                );
            }

            // Splice in the rewrite output:
            //   - replace stmts[i] with tmark_decl (the enter)
            //   - insert decl_replacement + (seed_append?) + flattened_appends
            //     + finalize_decl + tmark_exit right after it
            stmts[i] = tmark_decl;
            let mut to_insert: Vec<HirStatement> = Vec::new();
            to_insert.push(decl_replacement);
            if let Some(seed) = seed_append {
                to_insert.push(seed);
            }
            to_insert.extend(flattened_appends);
            to_insert.push(finalize_decl);
            to_insert.push(tmark_exit);
            let new_segment_len = to_insert.len();
            stmts.splice(i + 1..i + 1, to_insert);
            // Resume scanning after the newly inserted scope_exit.
            // i (tmark_decl) + 1 + new_segment_len = next index
            i = i + 1 + new_segment_len;
        }
    }

    /// Return-concat rewrite (STATE C fix, fingerprint
    /// CODEGEN-CONCAT-CHAIN-IN-RETURN-NOT-REWRITTEN #1f824643b07b).
    ///
    /// Catches:
    ///
    /// ```text
    /// return (e1 + e2 + ... + eN)     // N >= 3 operands
    /// ```
    ///
    /// where the chain is a `BinaryOp::Add` / `StringConcat` left-fold and
    /// at least one leaf is a string literal (so we can prove it's a
    /// string chain and not integer addition). Rewrites the return to:
    ///
    /// ```text
    /// string __sb_N = string_builder_new()
    /// __sb_N = string_builder_append(__sb_N, e1)
    /// __sb_N = string_builder_append(__sb_N, e2)
    /// ...
    /// __sb_N = string_builder_append(__sb_N, eN)
    /// return string_builder_finalize(__sb_N)
    /// ```
    ///
    /// Why: without this rewrite, the emitted chain becomes N-1 back-to-
    /// back `string.concat` calls. Each intermediate concat allocates a
    /// new bump-heap block whose size is the sum of the two operands. For
    /// a chain of length N producing a final string of L bytes, the
    /// intermediates strand O(N × L) bytes on the main heap. Called from
    /// inside an SSR loop with ~3000 iterations, this blows past the
    /// 32 MB Standard tier cap and traps at `out of bounds memory access`.
    ///
    /// Safety: the builder lives in the function's frame. `finalize` runs
    /// before any caller sees the return value, so what the caller
    /// receives is a normal `__malloc`-allocated string. The intermediate
    /// operand strings are local temporaries the host reclaims on the
    /// per-request `scope_pop`. Same invariants as `rewrite_string_
    /// accumulator_singleshot` — this is just the accumulator-less
    /// entry point into the same emission shape.
    ///
    /// Threshold: only rewrite when the chain has >= 3 operands
    /// (i.e. >= 2 `+` operators). At chain length 2 the naive path (one
    /// concat call) is already optimal and the rewrite would pessimize.
    ///
    /// Recursion: descends into `If`, `While`, `For` bodies so nested
    /// returns are caught too.
    fn rewrite_return_concat_chain_to_singleshot_builder(&mut self, stmts: &mut Vec<HirStatement>) {
        for stmt in stmts.iter_mut() {
            // Descend into nested blocks first so inner returns get rewritten
            // before we mutate the enclosing statement (avoids re-visiting).
            match stmt {
                HirStatement::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    self.rewrite_return_concat_chain_to_singleshot_builder(
                        &mut then_branch.statements,
                    );
                    if let Some(eb) = else_branch {
                        self.rewrite_return_concat_chain_to_singleshot_builder(&mut eb.statements);
                    }
                }
                HirStatement::While { body, .. } | HirStatement::For { body, .. } => {
                    self.rewrite_return_concat_chain_to_singleshot_builder(&mut body.statements);
                }
                _ => {}
            }
        }

        // Now handle Return statements at THIS level. Two-pass because a
        // rewrite expands a single Return into (1 + N + 1) statements
        // (decl + N appends + return-of-finalize), and we want them
        // spliced back into the same block position.
        let mut i = 0;
        while i < stmts.len() {
            let should_rewrite = matches!(
                &stmts[i],
                HirStatement::Return { value: Some(expr), .. }
                    if Self::should_rewrite_return_chain(expr)
            );
            if !should_rewrite {
                i += 1;
                continue;
            }

            // Extract the chain fragments in source order.
            let HirStatement::Return {
                value: Some(chain),
                location,
            } = stmts.remove(i)
            else {
                unreachable!("just checked matches! above");
            };

            let fragments = Self::flatten_concat_chain_fragments(chain);
            debug_assert!(
                fragments.len() >= 3,
                "should_rewrite_return_chain guarantees >= 3 operands"
            );

            // Allocate a fresh builder name and build the replacement sequence.
            let sb_name = format!("__sb_{}", self.string_builder_counter);
            self.string_builder_counter += 1;

            let mut inserted: Vec<HirStatement> = Vec::with_capacity(fragments.len() + 2);
            // string __sb_N = string_builder_new()
            inserted.push(HirStatement::VariableDeclaration {
                name: sb_name.clone(),
                var_type: HirType::String,
                initializer: Some(HirExpression::Call {
                    function: "string_builder_new".to_string(),
                    arguments: vec![],
                    location: location.clone(),
                }),
                is_mutable: true,
                location: location.clone(),
            });
            // One assignment per fragment.
            for frag in fragments {
                inserted.push(HirStatement::Assignment {
                    target: HirLValue::Variable {
                        name: sb_name.clone(),
                        location: location.clone(),
                    },
                    value: HirExpression::Call {
                        function: "string_builder_append".to_string(),
                        arguments: vec![
                            HirExpression::Variable {
                                name: sb_name.clone(),
                                location: location.clone(),
                            },
                            frag,
                        ],
                        location: location.clone(),
                    },
                    location: location.clone(),
                });
            }
            // return string_builder_finalize(__sb_N)
            inserted.push(HirStatement::Return {
                value: Some(HirExpression::Call {
                    function: "string_builder_finalize".to_string(),
                    arguments: vec![HirExpression::Variable {
                        name: sb_name.clone(),
                        location: location.clone(),
                    }],
                    location: location.clone(),
                }),
                location: location.clone(),
            });

            let inserted_len = inserted.len();
            stmts.splice(i..i, inserted);
            // Skip past the newly inserted statements (all are safe;
            // the final Return has no chain to re-rewrite).
            i += inserted_len;
        }
    }

    /// Predicate for `rewrite_return_concat_chain_to_singleshot_builder`:
    /// is this expression a left-folded chain of `+` / `StringConcat`
    /// with at least 3 operands AND at least one string-literal leaf?
    ///
    /// The literal-leaf requirement mirrors `is_provably_string_concat_chain`
    /// — it's the cheapest way to prove the chain is string-typed without
    /// consulting the typechecker (which hasn't run yet at HIR-build time).
    /// A rewrite of an integer chain into `string_builder_*` calls would
    /// produce SEM001 type errors, so false positives here are a
    /// correctness bug.
    fn should_rewrite_return_chain(expr: &HirExpression) -> bool {
        if !Self::is_string_concat_chain(expr) {
            return false;
        }
        if !Self::chain_contains_string_literal_leaf(expr) {
            return false;
        }
        // The chain is split into one append per operand, which is only
        // equivalent when every `+` on the spine is a string concatenation.
        if !Self::chain_decomposes_safely(expr) {
            return false;
        }
        // Count operands: at least 3 means at least 2 `+` operators.
        Self::count_chain_operands(expr) >= 3
    }

    /// True when splitting the `+` chain `expr` into one operation per
    /// operand preserves its meaning. Every `+` node on the left spine must
    /// be provably a string concatenation (it contains a string literal
    /// leaf, or is an explicit `StringConcat`); otherwise a spine node such
    /// as `i + 10` in `i + 10 + " items"` is integer addition and must stay
    /// one operand. A right operand that is itself a `+` node must be
    /// provably a string for the same reason (`"Sum: " + (a + b) + "!"`
    /// keeps `(a + b)` as an integer sum). Right operands are never split.
    fn chain_decomposes_safely(expr: &HirExpression) -> bool {
        let is_concat_node = |e: &HirExpression| {
            matches!(
                e,
                HirExpression::BinaryOp {
                    op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                    ..
                }
            )
        };
        let provably_string = |e: &HirExpression| {
            matches!(
                e,
                HirExpression::BinaryOp {
                    op: HirBinaryOp::StringConcat,
                    ..
                }
            ) || Self::chain_contains_string_literal_leaf(e)
        };
        let mut cur = expr;
        while let HirExpression::BinaryOp {
            left, op, right, ..
        } = cur
        {
            if !matches!(op, HirBinaryOp::Add | HirBinaryOp::StringConcat) {
                break;
            }
            if !provably_string(cur) {
                return false;
            }
            if is_concat_node(right) && !provably_string(right) {
                return false;
            }
            cur = left.as_ref();
        }
        true
    }

    /// Count the operand leaves of a left-folded `+` / `StringConcat`
    /// chain. Non-chain expressions count as 1 (a single leaf).
    fn count_chain_operands(expr: &HirExpression) -> usize {
        match expr {
            HirExpression::BinaryOp {
                left,
                op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                right,
                ..
            } => {
                // A left-fold `((a + b) + c) + d` has one RHS per node;
                // the leftmost leaf is the base. Recurse on `left` only: a
                // bracketed right operand is one operand (see
                // `flatten_concat_chain_fragments`).
                let _ = right;
                Self::count_chain_operands(left) + 1
            }
            _ => 1,
        }
    }

    /// Walk a left-folded `+` / `StringConcat` chain and collect the
    /// leaves in source order. `((a + b) + c) + d` yields `[a, b, c, d]`.
    /// Non-chain inputs are returned as a single-element vector.
    ///
    /// Consumes the input to avoid a clone of what may be a very large
    /// tree of expressions.
    fn flatten_concat_chain_fragments(expr: HirExpression) -> Vec<HirExpression> {
        // Walk down the left spine collecting each node's right operand
        // (kept whole: a bracketed `(a + b)` is a single operand), then
        // append the leftmost leaf and reverse into source order.
        let mut rights: Vec<HirExpression> = Vec::new();
        let mut cur = expr;
        loop {
            match cur {
                HirExpression::BinaryOp {
                    left,
                    op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                    right,
                    ..
                } => {
                    rights.push(*right);
                    cur = *left;
                }
                other => {
                    let mut out = vec![other];
                    out.extend(rights.into_iter().rev());
                    return out;
                }
            }
        }
    }

    /// True iff `stmt` is `acc = acc + e1 + e2 + ... + eN` (a chained
    /// self-append on `acc_name`). Mirrors the predicate used inside
    /// `analyze_stmt_for_accumulator`, exposed as a top-level filter for
    /// the single-shot matcher's window scan.
    fn stmt_is_chained_self_append(stmt: &HirStatement, acc_name: &str) -> bool {
        match stmt {
            HirStatement::Assignment {
                target: HirLValue::Variable { name, .. },
                value,
                ..
            } if name == acc_name => {
                // The rewrite removes the `acc` binding between the builder
                // declaration and the finalize, so a right operand that
                // reads `acc` (`s = s + "-" + s.length().toString()`) would
                // resolve to nothing or to an outer variable. Such chains
                // are not rewritten.
                Self::is_chained_self_append(value, acc_name)
                    && !Self::chain_right_operands_read_variable(value, acc_name)
            }
            _ => false,
        }
    }

    /// True when any right operand of the left-folded `+` chain `expr`
    /// reads `name`.
    fn chain_right_operands_read_variable(expr: &HirExpression, name: &str) -> bool {
        let mut analysis = AccumulatorAnalysis::default();
        Self::analyze_chain_right_operands_for_accumulator(expr, name, &mut analysis);
        analysis.reads > 0 || analysis.disqualified
    }

    /// True iff `stmt` (or any nested statement inside it) writes the
    /// variable named `acc_name`. Used by the single-shot matcher to
    /// reject tail statements that would re-assign the accumulator
    /// after the chained-RHS window closes — those would observe the
    /// pre-rewrite shape and break.
    ///
    /// Reads of `acc_name` are NOT rejected: the rewrite inserts a
    /// `string acc = string_builder_finalize(__sb)` right after the
    /// last append, so all downstream readers see a normal post-rewrite
    /// string with the original name. `return acc`, `printl(acc)`,
    /// `someFunc(acc)` etc. are all safe tail uses.
    fn stmt_writes_acc(stmt: &HirStatement, acc_name: &str) -> bool {
        match stmt {
            HirStatement::Assignment {
                target: HirLValue::Variable { name, .. },
                ..
            } => name == acc_name,
            HirStatement::VariableDeclaration { name, .. } if name == acc_name => {
                // Shadowing inside an inner scope (e.g. an `if` branch)
                // would not reach here because nested statements are
                // wrapped in If/While/For. A top-level redecl of `acc`
                // would mean two `string acc = ...` decls in the same
                // block — illegal in Clean, but treat as a write to be
                // safe.
                true
            }
            HirStatement::If {
                then_branch,
                else_branch,
                ..
            } => {
                if then_branch
                    .statements
                    .iter()
                    .any(|s| Self::stmt_writes_acc(s, acc_name))
                {
                    return true;
                }
                if let Some(eb) = else_branch {
                    if eb
                        .statements
                        .iter()
                        .any(|s| Self::stmt_writes_acc(s, acc_name))
                    {
                        return true;
                    }
                }
                false
            }
            HirStatement::While { body, .. } | HirStatement::For { body, .. } => body
                .statements
                .iter()
                .any(|s| Self::stmt_writes_acc(s, acc_name)),
            _ => false,
        }
    }

    /// Cheap filter: is this statement `string <name> = ""`?
    /// Returns the variable name when it matches, `None` otherwise.
    fn accumulator_decl_name(stmt: &HirStatement) -> Option<String> {
        let HirStatement::VariableDeclaration {
            name,
            var_type,
            initializer,
            ..
        } = stmt
        else {
            return None;
        };
        if !matches!(var_type, HirType::String) {
            return None;
        }
        // Accept ANY string literal initializer, empty or not. When
        // non-empty, `try_match_accumulator_pair` seeds the builder with
        // a single `string_builder_append(__sb_N, <literal>)` immediately
        // after `string_builder_new` so downstream self-appends see the
        // correct starting content. Resolves
        // CODEGEN-STRING-ACCUM-NON-EMPTY-INIT-LEAK (fingerprint
        // 6fca1073d4bd) — before this relaxation, `string result = "["`
        // fell through to the raw string.concat path and every
        // `result = result + ...` in the loop leaked the previous value
        // onto the main heap (O(N²)).
        match initializer {
            Some(HirExpression::Literal {
                value: Value::String(_),
                ..
            }) => Some(name.clone()),
            _ => None,
        }
    }

    /// Is this statement a `while`/`for` whose body contains the canonical
    /// self-append on `acc_name` (and is otherwise rewrite-safe)?
    /// Used as the candidate-loop predicate while scanning forward from a
    /// matched decl.
    fn stmt_is_accumulator_loop(stmt: &HirStatement, acc_name: &str) -> bool {
        let body = match stmt {
            HirStatement::While { body, .. } | HirStatement::For { body, .. } => body,
            _ => return false,
        };
        // The loop header (while condition / for iterable) is evaluated
        // outside the body, where the rewrite has replaced `acc` with the
        // builder. A header that reads `acc` would resolve to nothing (or to
        // an outer variable of the same name), so such loops keep their
        // plain string semantics.
        if Self::loop_header_touches_variable(stmt, acc_name) {
            return false;
        }
        let mut analysis = AccumulatorAnalysis::default();
        Self::analyze_block_for_accumulator(body, acc_name, &mut analysis);
        analysis.is_rewritable()
    }

    /// True when the loop header of `stmt` (the `while` condition or the
    /// `for` iterable) reads `name`, or contains a construct the
    /// accumulator analysis treats as disqualifying.
    fn loop_header_touches_variable(stmt: &HirStatement, name: &str) -> bool {
        let header = match stmt {
            HirStatement::While { condition, .. } => condition,
            HirStatement::For { iterable, .. } => iterable,
            _ => return false,
        };
        let mut analysis = AccumulatorAnalysis::default();
        Self::analyze_expr_for_accumulator(header, name, &mut analysis);
        analysis.reads > 0 || analysis.disqualified
    }

    /// If `(decl, loop_stmt)` matches the accumulator pattern, mutate the
    /// loop body in place (replacing the self-append) and return the
    /// replacement declarations. Returns `None` otherwise (and leaves the
    /// loop body untouched).
    fn try_match_accumulator_pair(
        &mut self,
        decl: &HirStatement,
        loop_stmt: &HirStatement,
        outer_scalars: &std::collections::HashSet<String>,
    ) -> Option<AccumulatorRewrite> {
        // -- Step 1: decl must be `string <name> = <string literal>`.
        // The initial literal may be empty ("") or non-empty ("[",
        // "functions:\n", etc.); when non-empty we seed the builder in
        // Step 4b. Resolves CODEGEN-STRING-ACCUM-NON-EMPTY-INIT-LEAK
        // (fingerprint 6fca1073d4bd) — before this, only the empty
        // initializer matched and every other initializer left the
        // accumulator on the leaking raw-concat path.
        let (acc_name, init_literal, decl_loc) = match decl {
            HirStatement::VariableDeclaration {
                name,
                var_type,
                initializer,
                location,
                ..
            } => {
                if !matches!(var_type, HirType::String) {
                    return None;
                }
                match initializer {
                    Some(HirExpression::Literal {
                        value: Value::String(s),
                        ..
                    }) => (name.clone(), s.clone(), location.clone()),
                    _ => return None,
                }
            }
            _ => return None,
        };

        // -- Step 2: loop_stmt must be a While or For; clone its body so we
        // can decide whether to commit before mutating the caller's slice.
        let mut new_body = match loop_stmt {
            HirStatement::While { body, .. } | HirStatement::For { body, .. } => body.clone(),
            _ => return None,
        };

        // -- Step 3: scan the body for exactly one canonical self-append and
        // verify `acc` is not touched anywhere else, including the loop
        // header (see `stmt_is_accumulator_loop`).
        if Self::loop_header_touches_variable(loop_stmt, &acc_name) {
            return None;
        }
        let mut analysis = AccumulatorAnalysis::default();
        Self::analyze_block_for_accumulator(&new_body, &acc_name, &mut analysis);
        if !analysis.is_rewritable() {
            return None;
        }

        // -- Step 4: commit. Allocate a fresh builder name and mutate the
        // body in place, replacing the self-append.
        let sb_name = format!("__sb_{}", self.string_builder_counter);
        let tmark_name = format!("__sb_{}_tmark", self.string_builder_counter);
        self.string_builder_counter += 1;

        let mut per_call_wrap_counter: usize = 0;
        Self::rewrite_self_append_in_block(
            &mut new_body,
            &acc_name,
            &sb_name,
            "string_builder_append",
            &mut per_call_wrap_counter,
        );

        // Step 4-post: hoist the per-call `scope_push` above any body-local
        // declaration whose RHS is an allocating call (Constructor /
        // MethodCall) and whose local is used only inside the immediately
        // following wrap. Reclaims the class-shell + intermediate
        // allocations of the decl at the same `scope_pop_keeping` that
        // reclaims the call fragment's own intermediates. Without this
        // hoist, `Payload p = Payload(); acc = acc + p.tag()` leaks the
        // `Payload` shell per iter on the main heap and OOMs high-iter
        // accumulator loops (see codegen-body-local-alloc-leak-in-accum-loop,
        // fingerprint 69a07166cc59 — refinement of #8c113611781e).
        Self::hoist_scope_push_above_body_local_alloc_decls(&mut new_body);

        // Step 4a-pre: route body-local string-concat results through the
        // transient arena. After `rewrite_self_append_in_block` has
        // converted the accumulator's self-append into
        // `string_builder_append` calls, the remaining `BinaryOp::Add`
        // chains in the body are conditional helpers like
        //   string headHtml = ""
        //   if head != ""
        //       headHtml = "<h2>" + head + "</h2>"
        // The `headHtml` LHS is declared inside the body (we verified
        // this via `collect_body_local_string_names`) so its concat
        // result's lifetime is bounded by the iteration. Rewriting the
        // chain to `string_concat_transient` calls lands the result in
        // the transient pool, which is reset at end-of-iter by the
        // `__transient_scope_exit` appended below.
        //
        // Names declared OUTSIDE the loop (the canonical
        // `head = json.get(...)` shape that broke
        // CMP-SSR-RECLAIM-FREES-LIVE-POINTER) are NOT in the body-local
        // set and are NOT rewritten. Their concat results continue to
        // allocate via `__malloc`, live on the main heap, and survive
        // the per-iter transient reset. That's the Cyclone region
        // invariant that makes this routing safe where end-of-body
        // reclaim was not.
        let mut body_local_string_names = std::collections::HashSet::new();
        Self::collect_body_local_string_names(&new_body, &mut body_local_string_names);
        // Exclude names that escape the iteration via being stored in
        // an outer-scope collection (list.push / pairs.set / etc.) —
        // those pointers outlive the `__transient_scope_exit` at the
        // end of the iteration and would dangle in the collection. See
        // CODEGEN000, fingerprint 74837f51f68b, for the failure mode.
        let mut escaping_names = std::collections::HashSet::new();
        Self::collect_escaping_body_local_names(&new_body, &mut escaping_names);
        for name in &escaping_names {
            body_local_string_names.remove(name);
        }
        Self::rewrite_body_local_helpers_to_transient(&mut new_body, &body_local_string_names);

        // Step 4a: wrap the body with transient-arena enter / exit.
        //
        //   __sb_N_tmark = __transient_scope_enter()
        //   <body>
        //   __transient_scope_exit(__sb_N_tmark)
        //
        // See `src/codegen/native_stdlib/transient_arena.rs` for the pool
        // layout and Cyclone-region invariant. Body-local concat routing
        // is wired above via `rewrite_body_local_helpers_to_transient`.
        let tmark_init = HirExpression::Call {
            function: "transient_scope_enter".to_string(),
            arguments: vec![],
            location: decl_loc.clone(),
        };
        let tmark_decl = HirStatement::VariableDeclaration {
            name: tmark_name.clone(),
            var_type: HirType::Integer32,
            initializer: Some(tmark_init),
            is_mutable: false,
            location: decl_loc.clone(),
        };
        let tmark_exit = HirStatement::Expression {
            expression: HirExpression::Call {
                function: "transient_scope_exit".to_string(),
                arguments: vec![HirExpression::Variable {
                    name: tmark_name.clone(),
                    location: decl_loc.clone(),
                }],
                location: decl_loc.clone(),
            },
            location: decl_loc.clone(),
        };
        new_body.statements.insert(0, tmark_decl);
        new_body.statements.push(tmark_exit);

        // Stitch the (now-rewritten) body back into the loop statement.
        let new_loop = match loop_stmt {
            HirStatement::While {
                condition,
                location,
                ..
            } => HirStatement::While {
                condition: condition.clone(),
                body: new_body,
                location: location.clone(),
            },
            HirStatement::For {
                variable,
                iterable,
                location,
                ..
            } => HirStatement::For {
                variable: variable.clone(),
                iterable: iterable.clone(),
                body: new_body,
                location: location.clone(),
            },
            _ => unreachable!("Step 2 above narrows loop_stmt to While or For"),
        };

        // Step 4b: emit the builder-init decl. At the WASM level the
        // builder handle is an i32 pointer, but we declare it as
        // `String` so the MIR-level `body_is_iter_scope_safe` predicate
        // sees writes to `__sb_N` from inside the loop body as an
        // outer-scope assignment of an arena-allocated type — which
        // suppresses the per-iteration `mem_scope_push` / `mem_scope_pop`
        // pair. Without that suppression, scope_pop reclaims the heap
        // region the builder lives in and the next iter's appends
        // overwrite it. The String shape is purely a marker; the WASM
        // representation (i32 ptr) is unchanged.
        let decl_replacement = HirStatement::VariableDeclaration {
            name: sb_name.clone(),
            var_type: HirType::String,
            initializer: Some(HirExpression::Call {
                function: "string_builder_new".to_string(),
                arguments: vec![],
                location: decl_loc.clone(),
            }),
            is_mutable: true,
            location: decl_loc.clone(),
        };

        // Step 4b-seed: if the accumulator was declared with a non-empty
        // literal (e.g. `string result = "["`), seed the builder with a
        // single `__sb_N = string_builder_append(__sb_N, "<literal>")`
        // call. Without this seed, the finalize step would produce a
        // string missing the leading literal. Resolves
        // CODEGEN-STRING-ACCUM-NON-EMPTY-INIT-LEAK (fingerprint
        // 6fca1073d4bd). The empty-literal case emits no seed — the
        // builder starts empty which is what `""` means.
        let seed_append = if init_literal.is_empty() {
            None
        } else {
            Some(HirStatement::Assignment {
                target: HirLValue::Variable {
                    name: sb_name.clone(),
                    location: decl_loc.clone(),
                },
                value: HirExpression::Call {
                    function: "string_builder_append".to_string(),
                    arguments: vec![
                        HirExpression::Variable {
                            name: sb_name.clone(),
                            location: decl_loc.clone(),
                        },
                        HirExpression::Literal {
                            value: Value::String(init_literal.clone()),
                            location: decl_loc.clone(),
                        },
                    ],
                    location: decl_loc.clone(),
                },
                location: decl_loc.clone(),
            })
        };

        // Step 4c: emit the post-loop finalize decl. This re-binds the
        // original `acc` name to a real Clean string for any downstream
        // reader. The original decl was `is_mutable: true` by spec for
        // assignments to work; we preserve that.
        let finalize_decl = HirStatement::VariableDeclaration {
            name: acc_name.clone(),
            var_type: HirType::String,
            initializer: Some(HirExpression::Call {
                function: "string_builder_finalize".to_string(),
                arguments: vec![HirExpression::Variable {
                    name: sb_name.clone(),
                    location: decl_loc.clone(),
                }],
                location: decl_loc.clone(),
            }),
            is_mutable: true,
            location: decl_loc.clone(),
        };

        // Compute the mem-scope wrap decision. Fires when the loop body's
        // main-heap allocations are safe to reclaim wholesale — i.e., no
        // pointer escapes via list.push/pairs.set, no returns, no throws.
        // The wrap reclaims per-iter builder growth stages and any
        // `finalize_to_main` strands from body helper calls, dropping
        // peak main-heap footprint from O(N × iter_alloc) to O(final_acc).
        //
        // Extract the (post-rewrite) body from the replacement loop for
        // the safety check. new_loop's body has already had the self-append
        // rewritten and transient scope enter/exit inserted; those helper
        // stmts are safe under the predicate (transient scope calls don't
        // escape, and the rewritten self-append targets __sb_N which is
        // the scope's keeper).
        let mem_scope_mark = {
            let body_ref = match &new_loop {
                HirStatement::While { body, .. } | HirStatement::For { body, .. } => body,
                _ => unreachable!("new_loop constructed above is While or For"),
            };
            let builder_name = format!("__sb_{}", self.string_builder_counter - 1);
            if Self::is_body_mem_scope_safe(body_ref, &builder_name, outer_scalars) {
                Some(format!("{}_mmark", builder_name))
            } else {
                None
            }
        };

        // Note: the *loop* in the caller's slice is still the original
        // statement at `stmts[i+1]`. We need to overwrite it. Return the
        // replacement loop in a side channel.
        Some(AccumulatorRewrite {
            decl_replacement,
            seed_append,
            finalize_decl,
            replacement_loop: new_loop,
            mem_scope_mark,
        })
    }

    // =========================================================================
    // Dual-accumulator-loop rewrite (COMPILER-MEM-ALLOC-NO-GROW-RECURRENCE,
    // fingerprint b80c2f907c71)
    //
    // Detects the `expand_endpoints` shape:
    //
    //   string A = <literal>    // may be non-empty (e.g. "functions:\n")
    //   string B = ""           // or any literal
    //   while <cond>
    //       ... body with multiple `A = A + <chain>` and `B = B + <chain>` ...
    //
    // and rewrites EACH ITERATION to:
    //
    //   while <cond>
    //       integer __da_N_atmark = _arena_scope_push()
    //       ... body with `A = A + <chain>` and `B = B + <chain>` intact ...
    //       _arena_scope_pop(__da_N_atmark)
    //
    // The CRITICAL difference from the single-accumulator rewrite: the final
    // `A = A + chunk` and `B = B + chunk` assignments in each branch stay
    // in place but are moved BEFORE the _arena_scope_pop. The pop reclaims
    // only the per-iteration intermediates (substrings, helper strings) that
    // accumulate on the host arena between the push and the pop.
    //
    // Wait — that's incorrect. If `A = A + chunk` is inside the scope, the
    // new `A` pointer (allocated by `string.concat`) is in the scope region
    // and gets reclaimed by the pop. The CORRECT shape is:
    //
    //   __da_N_atmark = _arena_scope_push()
    //   ... body, EXCEPT the outer-scope self-appends on A and B ...
    //   ... replace each `A = A + <chain>` with a local:
    //       string __da_N_chunkA = <chain>   (just the chain, not prefixed with A)
    //   ... replace each `B = B + <chain>` with a local:
    //       string __da_N_chunkB = <chain>
    //   _arena_scope_pop(__da_N_atmark)
    //   A = A + __da_N_chunkA
    //   B = B + __da_N_chunkB
    //
    // The chunk locals land IN the scope region and get reclaimed on pop;
    // the final `A + chunk_A` concat lands OUTSIDE the scope region and
    // survives. This matches the design doc §3.3.2 invariant.
    //
    // SIMPLIFICATION for robustness: rather than trying to split each
    // conditional branch's multiple appends into a single chunk per branch,
    // we only fire when the loop body has AT MOST one `A = A + chain` path
    // and AT MOST one `B = B + chain` path through any given if/else branch
    // (the "flat body" predicate). This avoids the thorny multi-append
    // coalescing needed for the LIVE branch's 3+ result appends. The
    // flat-body predicate conservatively rejects bodies that don't meet
    // this criterion, leaving them on the slow path. That's acceptable for
    // now — the dominant OOM cause is the triangular sum across N iterations,
    // not within one iteration.
    //
    // Disqualifiers:
    //   - The body contains early `return` or suspension points.
    //   - Either accumulator has reads outside the canonical self-append.
    //   - The total self-append count for either accumulator is > 1 when
    //     considering all branches jointly (conservative flat-body check).
    //   - The single-accumulator rewrite already fired on one of the decls
    //     (i.e. the decl was replaced by `string_builder_new`; we'd detect
    //     this via the function name in the initializer — but we simply
    //     verify `accumulator_decl_name` still returns the name, which fails
    //     on already-rewritten decls).
    //
    // This rewrite DOES NOT use string_builder_new/append/finalize. It only
    // injects _arena_scope_push/_arena_scope_pop calls. The accumulators
    // stay as ordinary strings — the push/pop just reduces the host arena
    // pressure by reclaiming per-iteration intermediates before the next
    // iteration allocates its own batch.
    // =========================================================================

    /// Walk the block's statements looking for two `string A = <lit>` and
    /// `string B = <lit>` declarations (possibly with non-string intervening
    /// statements) followed by a loop that appends to BOTH accumulators.
    /// Rewrite the loop body to bracket each iteration with host arena
    /// scope push/pop so per-iteration intermediate strings are reclaimed.
    ///
    /// The second accumulator decl does NOT need to be immediately after the
    /// first — it can have up to `MAX_DUAL_ACC_SCAN` intervening statements
    /// that don't touch either accumulator. This mirrors the single-accumulator
    /// detector's forward-scan policy.
    fn rewrite_dual_accumulator_loops(&mut self, stmts: &mut [HirStatement]) {
        // Maximum number of intervening statements to scan over when looking
        // for the second accumulator decl or the loop.
        const MAX_DUAL_ACC_SCAN: usize = 16;

        let mut i = 0;
        while i + 2 < stmts.len() {
            // Quick filter: position i must hold `string <nameA> = <literal>`.
            let Some(name_a) = Self::accumulator_decl_name_any_literal(&stmts[i]) else {
                i += 1;
                continue;
            };

            // Scan forward from i+1 for `string <nameB> = <literal>` (a
            // different name) with at most MAX_DUAL_ACC_SCAN intervening
            // statements that don't touch name_a.
            let mut name_b: Option<String> = None;
            let mut scan_b = i + 1;
            let mut scan_limit = scan_b + MAX_DUAL_ACC_SCAN;
            while scan_b < stmts.len().min(scan_limit) {
                if let Some(cand_b) = Self::accumulator_decl_name_any_literal(&stmts[scan_b]) {
                    if cand_b != name_a {
                        name_b = Some(cand_b);
                        break;
                    }
                }
                // Intervening statement — bail if it touches name_a.
                let mut probe = AccumulatorAnalysis::default();
                Self::analyze_stmt_for_accumulator(&stmts[scan_b], &name_a, &mut probe);
                if probe.disqualified || probe.reads > 0 || probe.self_appends > 0 {
                    break;
                }
                scan_b += 1;
            }
            let Some(name_b) = name_b else {
                i += 1;
                continue;
            };

            // Scan forward from scan_b+1 for a loop that appends to BOTH A and B.
            let mut scan_loop = scan_b + 1;
            scan_limit = scan_loop + MAX_DUAL_ACC_SCAN;
            let mut matched_loop_idx: Option<usize> = None;
            while scan_loop < stmts.len().min(scan_limit) {
                if Self::stmt_is_dual_accumulator_loop(&stmts[scan_loop], &name_a, &name_b) {
                    matched_loop_idx = Some(scan_loop);
                    break;
                }
                // Intervening statement — verify it doesn't touch either acc.
                let mut probe_a = AccumulatorAnalysis::default();
                let mut probe_b = AccumulatorAnalysis::default();
                Self::analyze_stmt_for_accumulator(&stmts[scan_loop], &name_a, &mut probe_a);
                Self::analyze_stmt_for_accumulator(&stmts[scan_loop], &name_b, &mut probe_b);
                if probe_a.disqualified
                    || probe_a.reads > 0
                    || probe_a.self_appends > 0
                    || probe_b.disqualified
                    || probe_b.reads > 0
                    || probe_b.self_appends > 0
                {
                    break;
                }
                scan_loop += 1;
            }

            let Some(loop_idx) = matched_loop_idx else {
                i += 1;
                continue;
            };

            // Commit to the rewrite.
            let loop_clone = stmts[loop_idx].clone();
            let decl_a_loc: SourceLocation = match &stmts[i] {
                HirStatement::VariableDeclaration { location, .. } => location.clone(),
                _ => unreachable!(),
            };
            let Some(rewritten_loop) =
                self.try_rewrite_dual_accumulator_loop(&loop_clone, &name_a, &name_b, &decl_a_loc)
            else {
                i += 1;
                continue;
            };

            stmts[loop_idx] = rewritten_loop;
            // Resume scanning after the rewritten loop.
            i = loop_idx + 1;
        }
    }

    /// Variant of `accumulator_decl_name` that accepts ANY string literal
    /// as the initializer, not just the empty string. Needed because
    /// `result` is initialized to `"functions:\n"` in `expand_endpoints`.
    fn accumulator_decl_name_any_literal(stmt: &HirStatement) -> Option<String> {
        let HirStatement::VariableDeclaration {
            name,
            var_type,
            initializer,
            ..
        } = stmt
        else {
            return None;
        };
        if !matches!(var_type, HirType::String) {
            return None;
        }
        match initializer {
            Some(HirExpression::Literal {
                value: Value::String(_),
                ..
            }) => Some(name.clone()),
            _ => None,
        }
    }

    /// Returns true when `stmt` is a while/for loop whose body:
    ///   - contains at least one self-append on `name_a` AND one on `name_b`
    ///   - has no disqualifiers (early return, suspension, etc.)
    ///   - neither accumulator is read outside the LHS of a self-append
    ///   - no THIRD string variable has self-appends in the loop body
    ///     (a third accumulator would have its intermediate strings freed by
    ///     the arena scope pairs inserted for A and B, corrupting its value)
    fn stmt_is_dual_accumulator_loop(stmt: &HirStatement, name_a: &str, name_b: &str) -> bool {
        let body = match stmt {
            HirStatement::While { body, .. } | HirStatement::For { body, .. } => body,
            _ => return false,
        };

        if Self::loop_header_touches_variable(stmt, name_a)
            || Self::loop_header_touches_variable(stmt, name_b)
        {
            return false;
        }

        let mut analysis_a = AccumulatorAnalysis::default();
        let mut analysis_b = AccumulatorAnalysis::default();

        // We use the existing single-accumulator block analysis for each
        // accumulator independently. For the dual case both must be
        // individually rewritable, with the relaxation that `self_appends`
        // may be > 1 (one per conditional branch) — so we DON'T call
        // `is_rewritable()` which requires exactly 1 self_append.
        Self::analyze_block_for_dual_accumulator(body, name_a, &mut analysis_a);
        Self::analyze_block_for_dual_accumulator(body, name_b, &mut analysis_b);

        if analysis_a.disqualified
            || analysis_a.self_appends < 1
            || analysis_a.reads != 0
            || analysis_b.disqualified
            || analysis_b.self_appends < 1
            || analysis_b.reads != 0
        {
            return false;
        }

        // Reject the rewrite if any THIRD variable also has self-appends in
        // the loop body. The arena scope pairs inserted for A and B would free
        // intermediate host-arena strings belonging to the third accumulator,
        // corrupting its value. This is the root cause of the frame.data upsert
        // SQL-generation bug (fingerprint 541bb3dd20f9): three accumulators
        // (update_set, insert_cols, insert_vals) in the same while loop, where
        // only insert_cols + insert_vals qualified as the A/B pair but the
        // arena scoping clobbered update_set's intermediate strings.
        !Self::loop_body_has_self_appends_on_other_variable(body, name_a, name_b)
    }

    /// Returns true if any variable OTHER than `name_a` or `name_b` has at
    /// least one self-append (`x = x + ...`) anywhere in `block` (including
    /// inside if/else branches and nested loops).
    fn loop_body_has_self_appends_on_other_variable(
        block: &HirBlock,
        name_a: &str,
        name_b: &str,
    ) -> bool {
        for stmt in &block.statements {
            if Self::stmt_has_self_append_on_other(stmt, name_a, name_b) {
                return true;
            }
        }
        false
    }

    fn stmt_has_self_append_on_other(stmt: &HirStatement, name_a: &str, name_b: &str) -> bool {
        match stmt {
            HirStatement::Assignment { target, value, .. } => {
                if let HirLValue::Variable { name, .. } = target {
                    if name != name_a
                        && name != name_b
                        && Self::is_chained_self_append(value, name)
                        && Self::chain_right_spine_has_string_content(value)
                    {
                        return true;
                    }
                }
                false
            }
            HirStatement::If {
                then_branch,
                else_branch,
                ..
            } => {
                if Self::loop_body_has_self_appends_on_other_variable(then_branch, name_a, name_b) {
                    return true;
                }
                if let Some(eb) = else_branch {
                    return Self::loop_body_has_self_appends_on_other_variable(eb, name_a, name_b);
                }
                false
            }
            HirStatement::While { body, .. } | HirStatement::For { body, .. } => {
                Self::loop_body_has_self_appends_on_other_variable(body, name_a, name_b)
            }
            _ => false,
        }
    }

    /// Returns true when the right-spine fragments of a self-append chain
    /// contain at least one string literal or one `MethodCall` / `NamespaceCall`
    /// (which indicates a string-typed return value such as `.toString()`).
    ///
    /// This distinguishes string accumulator appends (`s = s + ", "`) from
    /// integer-counter increments (`idx = idx + 1`), which only contain
    /// integer literals in their right-spine. Without this check,
    /// `loop_body_has_self_appends_on_other_variable` would incorrectly
    /// reject any loop that increments an integer counter alongside the two
    /// string accumulators.
    fn chain_right_spine_has_string_content(expr: &HirExpression) -> bool {
        let mut cur = expr;
        loop {
            match cur {
                HirExpression::BinaryOp {
                    left,
                    op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                    right,
                    ..
                } => {
                    if Self::expr_is_string_content(right) {
                        return true;
                    }
                    cur = left.as_ref();
                }
                _ => return false,
            }
        }
    }

    /// Returns true when `expr` is evidence of a string value: a string literal,
    /// a MethodCall, or a NamespaceCall (both typically return strings in
    /// concatenation chains — e.g. `idx.toString()`, `string.concat(...)`).
    fn expr_is_string_content(expr: &HirExpression) -> bool {
        matches!(
            expr,
            HirExpression::Literal {
                value: Value::String(_),
                ..
            } | HirExpression::MethodCall { .. }
                | HirExpression::NamespaceCall { .. }
        )
    }

    /// Like `analyze_block_for_accumulator` but with the relaxed rule that
    /// `acc = acc + ...` may appear more than once (one per branch).
    /// "Reads" of the accumulator as the LEFT-SPINE of a self-append are
    /// NOT counted as external reads (the existing analysis already handles
    /// this correctly — reads are only counted from non-self-append positions).
    fn analyze_block_for_dual_accumulator(
        block: &HirBlock,
        acc_name: &str,
        out: &mut AccumulatorAnalysis,
    ) {
        for stmt in &block.statements {
            Self::analyze_stmt_for_dual_accumulator(stmt, acc_name, out);
            if out.disqualified {
                return;
            }
        }
    }

    /// Like `analyze_stmt_for_accumulator` but counts ALL self-appends
    /// (even multiple per body) and uses the same disqualifier rules.
    fn analyze_stmt_for_dual_accumulator(
        stmt: &HirStatement,
        acc_name: &str,
        out: &mut AccumulatorAnalysis,
    ) {
        match stmt {
            HirStatement::Assignment { target, value, .. } => {
                let HirLValue::Variable { name: lhs_name, .. } = target else {
                    Self::analyze_lvalue_for_accumulator(target, acc_name, out);
                    Self::analyze_expr_for_accumulator(value, acc_name, out);
                    return;
                };
                let is_self_append = Self::is_chained_self_append(value, acc_name);
                if is_self_append {
                    let mut rhs_out = AccumulatorAnalysis::default();
                    Self::analyze_chain_right_operands_for_accumulator(
                        value,
                        acc_name,
                        &mut rhs_out,
                    );
                    if rhs_out.reads > 0 || rhs_out.disqualified {
                        out.disqualified = true;
                        return;
                    }
                    // Count it (may exceed 1 — that's fine for the dual path).
                    out.self_appends += 1;
                } else if lhs_name == acc_name {
                    // Non-canonical write (e.g. `acc = "literal"` in a branch).
                    out.disqualified = true;
                } else {
                    Self::analyze_expr_for_accumulator(value, acc_name, out);
                }
            }
            HirStatement::VariableDeclaration { initializer, .. } => {
                if let Some(init) = initializer {
                    Self::analyze_expr_for_accumulator(init, acc_name, out);
                }
            }
            HirStatement::Expression { expression, .. } => {
                Self::analyze_expr_for_accumulator(expression, acc_name, out);
            }
            HirStatement::Print { expression, .. } => {
                Self::analyze_expr_for_accumulator(expression, acc_name, out);
            }
            HirStatement::Return { .. } => {
                out.disqualified = true;
            }
            HirStatement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                Self::analyze_expr_for_accumulator(condition, acc_name, out);
                if !out.disqualified {
                    Self::analyze_block_for_dual_accumulator(then_branch, acc_name, out);
                }
                if !out.disqualified {
                    if let Some(else_b) = else_branch {
                        Self::analyze_block_for_dual_accumulator(else_b, acc_name, out);
                    }
                }
            }
            HirStatement::While {
                condition, body, ..
            } => {
                Self::analyze_expr_for_accumulator(condition, acc_name, out);
                if !out.disqualified {
                    Self::analyze_block_for_dual_accumulator(body, acc_name, out);
                }
            }
            HirStatement::For { iterable, body, .. } => {
                Self::analyze_expr_for_accumulator(iterable, acc_name, out);
                if !out.disqualified {
                    Self::analyze_block_for_dual_accumulator(body, acc_name, out);
                }
            }
            HirStatement::Break { .. } | HirStatement::Continue { .. } => {}
            HirStatement::LaterAssignment { expression, .. }
            | HirStatement::Background { expression, .. } => {
                out.disqualified = true;
                Self::analyze_expr_for_accumulator(expression, acc_name, out);
            }
            HirStatement::Require { condition, .. } | HirStatement::Ensure { condition, .. } => {
                Self::analyze_expr_for_accumulator(condition, acc_name, out);
            }
        }
    }

    /// Rewrite a single while/for loop's body to bracket each iteration
    /// with `_arena_scope_push` / `_arena_scope_pop`, reclaiming per-iteration
    /// intermediate LP-strings from the host bump arena in O(1).
    ///
    /// Two rewrite shapes are supported:
    ///
    /// **Flat-body shape** (all self-appends at the loop body's top level):
    ///
    /// ```text
    /// while cond
    ///     ...
    ///     A = A + chain_a_0            →  integer __da_N_atmark = _arena_scope_push()
    ///     A = A + chain_a_1               ...
    ///     B = B + chain_b_0               string __da_N_chunkA_0 = chain_a_0
    ///                                      string __da_N_chunkA_1 = chain_a_1
    ///                                      string __da_N_chunkB_0 = chain_b_0
    ///                                      _arena_scope_pop(__da_N_atmark)
    ///                                      A = A + __da_N_chunkA_0 + __da_N_chunkA_1
    ///                                      B = B + __da_N_chunkB_0
    /// ```
    ///
    /// **Branch-nested shape** (self-appends inside if/else arms):
    ///
    /// ```text
    /// while cond
    ///     if condition
    ///         A = A + chain_a_0        →  if condition
    ///         B = B + chain_b_0               integer __da_M_atmark = _arena_scope_push()
    ///     else                                 string __da_M_chunkA_0 = chain_a_0
    ///         A = A + chain_a_1               string __da_M_chunkB_0 = chain_b_0
    ///         B = B + chain_b_1               _arena_scope_pop(__da_M_atmark)
    ///                                          A = A + __da_M_chunkA_0
    ///                                          B = B + __da_M_chunkB_0
    ///                                      else
    ///                                          integer __da_K_atmark = _arena_scope_push()
    ///                                          string __da_K_chunkA_0 = chain_a_1
    ///                                          string __da_K_chunkB_0 = chain_b_1
    ///                                          _arena_scope_pop(__da_K_atmark)
    ///                                          A = A + __da_K_chunkA_0
    ///                                          B = B + __da_K_chunkB_0
    /// ```
    ///
    /// Each branch arm gets its OWN scope (different counter N). Sibling arms
    /// never share a scope — the push/pop pair is always inside the arm that
    /// actually runs in a given iteration.  Statements that do not touch A or
    /// B are left in their original position, inside or outside the scope as
    /// appropriate (inside the branch, outside the chunk/pop/accumulate tail).
    ///
    /// The recursive worker `apply_dual_scope_rewrite` handles both levels:
    /// top-level appends → chunk extraction (returned to caller for outer scope
    /// wrap), branch-nested appends → inline scope wrap inside the branch body.
    fn try_rewrite_dual_accumulator_loop(
        &mut self,
        loop_stmt: &HirStatement,
        name_a: &str,
        name_b: &str,
        loc: &SourceLocation,
    ) -> Option<HirStatement> {
        let orig_body = match loop_stmt {
            HirStatement::While { body, .. } | HirStatement::For { body, .. } => body.clone(),
            _ => return None,
        };

        // Use the recursive worker.  Top-level chunks from the loop body itself
        // are returned to us; branch-nested chunks are handled inline by the worker.
        let (rewritten_stmts, top_chunks_a, top_chunks_b) = Self::apply_dual_scope_rewrite(
            orig_body.statements,
            name_a,
            name_b,
            &mut self.string_builder_counter,
            loc,
        )?;

        // If neither accumulator has top-level chunks, the branch-level rewrites
        // inside the body were sufficient — no outer scope wrap needed.
        let new_body_stmts = if top_chunks_a.is_empty() && top_chunks_b.is_empty() {
            rewritten_stmts
        } else {
            // Wrap the loop body with a single outer push/pop for the top-level chunks.
            let n = self.string_builder_counter;
            self.string_builder_counter += 1;
            let atmark_name = format!("__da_{}_atmark", n);

            let atmark_decl = HirStatement::VariableDeclaration {
                name: atmark_name.clone(),
                var_type: HirType::Integer32,
                initializer: Some(HirExpression::Call {
                    function: "_arena_scope_push".to_string(),
                    arguments: vec![],
                    location: loc.clone(),
                }),
                is_mutable: false,
                location: loc.clone(),
            };

            let pop_stmt = HirStatement::Expression {
                expression: HirExpression::Call {
                    function: "_arena_scope_pop".to_string(),
                    arguments: vec![HirExpression::Variable {
                        name: atmark_name.clone(),
                        location: loc.clone(),
                    }],
                    location: loc.clone(),
                },
                location: loc.clone(),
            };

            let mut body_stmts = rewritten_stmts;
            body_stmts.insert(0, atmark_decl);
            body_stmts.push(pop_stmt);

            // Post-pop accumulation for both A and B (using outer arena).
            if let Some(acc_a) = Self::build_accumulate_stmt(name_a, &top_chunks_a, loc) {
                body_stmts.push(acc_a);
            }
            if let Some(acc_b) = Self::build_accumulate_stmt(name_b, &top_chunks_b, loc) {
                body_stmts.push(acc_b);
            }

            body_stmts
        };

        // Wrap the loop body with a transient arena scope so that body-local
        // string operations (handler_name, path, chunk declarations) route
        // through the WASM transient pool rather than the host arena.
        //
        // This is critical for correctness: the chunk variables (e.g.
        // `__da_N_chunkA_0`) are declared inside branch arms within the loop
        // body and are therefore body-local.  Without the transient scope,
        // their string.concat results land in the HOST arena and are freed
        // by `_arena_scope_pop`, making their pointers dangle before the
        // post-pop accumulation step can read them.
        //
        // With the transient scope, body-local concat results go to the WASM
        // transient pool (call 174), which is independent of the host arena
        // and is NOT reset by `_arena_scope_pop`.  The post-pop accumulation
        // `result = result + chunk` then uses HOST string.concat (call 14) to
        // produce a new host-arena LP-string for the long-lived accumulator.
        // The transient pool is flushed by `transient_scope_exit` at the end
        // of each loop iteration.
        let mut new_body = HirBlock {
            statements: new_body_stmts,
            location: orig_body.location.clone(),
        };
        let mut body_local_string_names = std::collections::HashSet::new();
        Self::collect_body_local_string_names(&new_body, &mut body_local_string_names);
        // Exclude names that escape the iteration via being stored in
        // an outer-scope collection (list.push / pairs.set / etc.) —
        // those pointers outlive the `__transient_scope_exit` at the
        // end of the iteration and would dangle in the collection. See
        // CODEGEN000, fingerprint 74837f51f68b, for the failure mode.
        let mut escaping_names = std::collections::HashSet::new();
        Self::collect_escaping_body_local_names(&new_body, &mut escaping_names);
        for name in &escaping_names {
            body_local_string_names.remove(name);
        }
        Self::rewrite_body_local_helpers_to_transient(&mut new_body, &body_local_string_names);

        // Add transient_scope_enter at the start and transient_scope_exit at the end.
        let tmark_name = format!("__da_{}_tmark", self.string_builder_counter);
        self.string_builder_counter += 1;
        let tmark_decl = HirStatement::VariableDeclaration {
            name: tmark_name.clone(),
            var_type: HirType::Integer32,
            initializer: Some(HirExpression::Call {
                function: "transient_scope_enter".to_string(),
                arguments: vec![],
                location: loc.clone(),
            }),
            is_mutable: false,
            location: loc.clone(),
        };
        let tmark_exit = HirStatement::Expression {
            expression: HirExpression::Call {
                function: "transient_scope_exit".to_string(),
                arguments: vec![HirExpression::Variable {
                    name: tmark_name.clone(),
                    location: loc.clone(),
                }],
                location: loc.clone(),
            },
            location: loc.clone(),
        };
        new_body.statements.insert(0, tmark_decl);
        new_body.statements.push(tmark_exit);

        Some(match loop_stmt {
            HirStatement::While {
                condition,
                location,
                ..
            } => HirStatement::While {
                condition: condition.clone(),
                body: new_body,
                location: location.clone(),
            },
            HirStatement::For {
                variable,
                iterable,
                location,
                ..
            } => HirStatement::For {
                variable: variable.clone(),
                iterable: iterable.clone(),
                body: new_body,
                location: location.clone(),
            },
            _ => return None,
        })
    }

    /// Recursive worker for the dual-accumulator scope rewrite.
    ///
    /// Processes a flat list of HIR statements, replacing top-level self-appends
    /// and recursing into if/else branches.
    ///
    /// Returns `(rewritten_stmts, top_chunk_names_a, top_chunk_names_b)` where:
    /// - `rewritten_stmts`: the transformed statement list.
    /// - `top_chunk_names_a/b`: chunk variable names for appends that were
    ///   at the TOP LEVEL of this list (the caller is responsible for wrapping
    ///   with push/pop/accumulate).
    ///
    /// For if/else branches that contain appends, the branch body is rewritten
    /// in-place: the self-appends become chunk declarations, a push/pop scope
    /// wraps them, and the accumulation assignments follow the pop — all INSIDE
    /// the branch body.  The outer caller sees no chunks for these appends (they
    /// are fully resolved inside the branch).
    ///
    /// Returns `None` if any chain-strip operation fails (malformed HIR), which
    /// causes the entire rewrite to be aborted.
    fn apply_dual_scope_rewrite(
        stmts: Vec<HirStatement>,
        name_a: &str,
        name_b: &str,
        counter: &mut usize,
        loc: &SourceLocation,
    ) -> Option<(Vec<HirStatement>, Vec<String>, Vec<String>)> {
        let mut out: Vec<HirStatement> = Vec::with_capacity(stmts.len());
        let mut top_chunk_names_a: Vec<String> = Vec::new();
        let mut top_chunk_names_b: Vec<String> = Vec::new();

        for stmt in stmts {
            match stmt {
                // ── Top-level self-append on A or B ──────────────────────────
                HirStatement::Assignment {
                    ref target,
                    ref value,
                    ref location,
                } if matches!(
                    target,
                    HirLValue::Variable { name, .. } if (name == name_a || name == name_b)
                ) && {
                    let lhs_name = match target {
                        HirLValue::Variable { name, .. } => name.as_str(),
                        _ => "",
                    };
                    Self::is_chained_self_append(value, lhs_name)
                } =>
                {
                    let lhs_name = match target {
                        HirLValue::Variable { name, .. } => name.as_str(),
                        _ => unreachable!(),
                    };
                    let n = *counter;
                    *counter += 1;

                    let (chunk_name, chunk_list) = if lhs_name == name_a {
                        let idx = top_chunk_names_a.len();
                        let name = format!("__da_{}_chunkA_{}", n, idx);
                        top_chunk_names_a.push(name.clone());
                        (name, &mut top_chunk_names_a)
                    } else {
                        let idx = top_chunk_names_b.len();
                        let name = format!("__da_{}_chunkB_{}", n, idx);
                        top_chunk_names_b.push(name.clone());
                        (name, &mut top_chunk_names_b)
                    };
                    // `chunk_list` borrow ends here (used only for push above).
                    let _ = chunk_list;

                    let chain_without_acc = Self::strip_leftmost_variable_from_chain(value)?;

                    out.push(HirStatement::VariableDeclaration {
                        name: chunk_name,
                        var_type: HirType::String,
                        initializer: Some(chain_without_acc),
                        is_mutable: false,
                        location: location.clone(),
                    });
                }

                // ── If/else statement: recurse into each branch ───────────────
                HirStatement::If {
                    condition,
                    then_branch,
                    else_branch,
                    location: if_loc,
                } => {
                    // Check whether this if/else touches A or B at all.
                    let branch_has_append = |blk: &HirBlock| {
                        let mut a = AccumulatorAnalysis::default();
                        let mut b = AccumulatorAnalysis::default();
                        Self::analyze_block_for_dual_accumulator(blk, name_a, &mut a);
                        Self::analyze_block_for_dual_accumulator(blk, name_b, &mut b);
                        a.self_appends > 0 || b.self_appends > 0
                    };

                    let then_has = branch_has_append(&then_branch);
                    let else_has = else_branch.as_ref().map(branch_has_append).unwrap_or(false);

                    if !then_has && !else_has {
                        // No appends anywhere in this if/else — pass through unchanged.
                        out.push(HirStatement::If {
                            condition,
                            then_branch,
                            else_branch,
                            location: if_loc,
                        });
                        continue;
                    }

                    // Rewrite the then-branch.
                    let new_then_branch = if then_has {
                        Self::rewrite_branch_with_scope(then_branch, name_a, name_b, counter, loc)?
                    } else {
                        then_branch
                    };

                    // Rewrite the else-branch (if present and if it has appends).
                    let new_else_branch = match else_branch {
                        Some(blk) if else_has => Some(Self::rewrite_branch_with_scope(
                            blk, name_a, name_b, counter, loc,
                        )?),
                        other => other,
                    };

                    out.push(HirStatement::If {
                        condition,
                        then_branch: new_then_branch,
                        else_branch: new_else_branch,
                        location: if_loc,
                    });
                }

                // ── All other statements pass through unchanged ────────────────
                other => {
                    out.push(other);
                }
            }
        }

        Some((out, top_chunk_names_a, top_chunk_names_b))
    }

    /// Rewrite a single branch body (an if/else arm) so that all self-appends
    /// to `name_a` and `name_b` within it are wrapped in their own arena scope.
    ///
    /// The transformed branch body has the shape:
    /// ```text
    ///   <non-append stmts before first append, unchanged>
    ///   integer __da_N_atmark = _arena_scope_push()
    ///   string __da_N_chunkA_0 = chain_a_0     -- extracted from A = A + chain_a_0
    ///   string __da_N_chunkB_0 = chain_b_0     -- extracted from B = B + chain_b_0
    ///   <non-append stmts that were between appends, unchanged>
    ///   _arena_scope_pop(__da_N_atmark)
    ///   A = A + __da_N_chunkA_0                -- post-pop accumulation
    ///   B = B + __da_N_chunkB_0
    /// ```
    ///
    /// This is done by recursively calling `apply_dual_scope_rewrite` on the
    /// branch's statements to extract the chunks, then wrapping with push/pop and
    /// the post-pop accumulation.  Sub-branches (nested if/else inside this arm)
    /// are handled by `apply_dual_scope_rewrite` recursively.
    fn rewrite_branch_with_scope(
        branch: HirBlock,
        name_a: &str,
        name_b: &str,
        counter: &mut usize,
        loc: &SourceLocation,
    ) -> Option<HirBlock> {
        let branch_loc = branch.location.clone();

        // Recursively apply the rewrite to the branch's statements.
        // The returned top_chunks are the appends that were at the branch's top level;
        // any deeper nesting is already handled inline by apply_dual_scope_rewrite.
        let (branch_stmts, branch_chunks_a, branch_chunks_b) =
            Self::apply_dual_scope_rewrite(branch.statements, name_a, name_b, counter, loc)?;

        // If neither A nor B had any top-level appends in this branch body,
        // the sub-branch rewrites (if any) already handled everything inline.
        // No scope wrap needed at this level.
        if branch_chunks_a.is_empty() && branch_chunks_b.is_empty() {
            return Some(HirBlock {
                statements: branch_stmts,
                location: branch_loc,
            });
        }

        // Wrap the branch body with its own push/pop scope.
        let n = *counter;
        *counter += 1;
        let atmark_name = format!("__da_{}_atmark", n);

        let atmark_decl = HirStatement::VariableDeclaration {
            name: atmark_name.clone(),
            var_type: HirType::Integer32,
            initializer: Some(HirExpression::Call {
                function: "_arena_scope_push".to_string(),
                arguments: vec![],
                location: loc.clone(),
            }),
            is_mutable: false,
            location: loc.clone(),
        };

        let pop_stmt = HirStatement::Expression {
            expression: HirExpression::Call {
                function: "_arena_scope_pop".to_string(),
                arguments: vec![HirExpression::Variable {
                    name: atmark_name.clone(),
                    location: loc.clone(),
                }],
                location: loc.clone(),
            },
            location: loc.clone(),
        };

        let mut new_branch_stmts = branch_stmts;
        new_branch_stmts.insert(0, atmark_decl);
        new_branch_stmts.push(pop_stmt);

        if let Some(acc_a) = Self::build_accumulate_stmt(name_a, &branch_chunks_a, loc) {
            new_branch_stmts.push(acc_a);
        }
        if let Some(acc_b) = Self::build_accumulate_stmt(name_b, &branch_chunks_b, loc) {
            new_branch_stmts.push(acc_b);
        }

        Some(HirBlock {
            statements: new_branch_stmts,
            location: branch_loc,
        })
    }

    /// Build `acc_name = acc_name + chunk_0 + chunk_1 + ...` as a left-folded
    /// `HirStatement::Assignment`.  Returns `None` if `chunk_names` is empty.
    fn build_accumulate_stmt(
        acc_name: &str,
        chunk_names: &[String],
        loc: &SourceLocation,
    ) -> Option<HirStatement> {
        if chunk_names.is_empty() {
            return None;
        }
        let mut expr = HirExpression::Variable {
            name: acc_name.to_string(),
            location: loc.clone(),
        };
        for chunk_name in chunk_names {
            expr = HirExpression::BinaryOp {
                left: Box::new(expr),
                op: HirBinaryOp::Add,
                right: Box::new(HirExpression::Variable {
                    name: chunk_name.clone(),
                    location: loc.clone(),
                }),
                location: loc.clone(),
            };
        }
        Some(HirStatement::Assignment {
            target: HirLValue::Variable {
                name: acc_name.to_string(),
                location: loc.clone(),
            },
            value: expr,
            location: loc.clone(),
        })
    }

    /// Strip the leftmost variable atom from a left-folded `+` chain.
    ///
    /// For `acc + e1 + e2 + e3` (parsed as `((acc + e1) + e2) + e3`),
    /// returns `e1 + e2 + e3` (i.e., drops the `acc` and rebuilds the chain
    /// from its right-spine fragments in left-fold order).
    ///
    /// Returns `None` if the expression is not a chained self-append.
    fn strip_leftmost_variable_from_chain(expr: &HirExpression) -> Option<HirExpression> {
        // Collect right-spine fragments in reverse order (rightmost first).
        let mut fragments: Vec<HirExpression> = Vec::new();
        let mut cur = expr;
        loop {
            match cur {
                HirExpression::BinaryOp {
                    left,
                    op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                    right,
                    ..
                } => {
                    fragments.push(*right.clone());
                    cur = left.as_ref();
                }
                HirExpression::Variable { .. } => {
                    // Reached the leftmost variable — stop.
                    break;
                }
                _ => return None,
            }
        }

        if fragments.is_empty() {
            // `acc + nothing` — shouldn't happen since is_chained_self_append
            // requires at least one right operand.
            return None;
        }

        // Fragments are in reverse order; reverse to get source order.
        fragments.reverse();

        // Rebuild as a left-folded chain.
        let mut result = fragments.remove(0);
        for frag in fragments {
            result = HirExpression::BinaryOp {
                left: Box::new(result),
                op: HirBinaryOp::Add,
                right: Box::new(frag),
                location: SourceLocation::default(),
            };
        }
        Some(result)
    }

    /// Walk every statement and every expression in the block, accumulating
    /// info about how `acc_name` is touched.
    fn analyze_block_for_accumulator(
        block: &HirBlock,
        acc_name: &str,
        out: &mut AccumulatorAnalysis,
    ) {
        for stmt in &block.statements {
            Self::analyze_stmt_for_accumulator(stmt, acc_name, out);
            if out.disqualified {
                return;
            }
        }
    }

    fn analyze_stmt_for_accumulator(
        stmt: &HirStatement,
        acc_name: &str,
        out: &mut AccumulatorAnalysis,
    ) {
        match stmt {
            HirStatement::Assignment { target, value, .. } => {
                // Is this the canonical self-append?
                let HirLValue::Variable { name: lhs_name, .. } = target else {
                    // Field/index assignment — recurse into LHS object/index expressions.
                    Self::analyze_lvalue_for_accumulator(target, acc_name, out);
                    Self::analyze_expr_for_accumulator(value, acc_name, out);
                    return;
                };
                // Single-RHS form: `acc = acc + e`.
                // Chained-RHS form: `acc = acc + e1 + e2 + … + eN` which parses
                // as `((acc + e1) + e2) + … + eN`. The leftmost atom of the
                // left-spine must be `Variable(acc)`; no intermediate node may
                // read `acc` in its right operand.
                let is_chained_self_append = Self::is_chained_self_append(value, acc_name);
                if is_chained_self_append {
                    // Every right operand of the left-spine must not read `acc`.
                    let mut rhs_out = AccumulatorAnalysis::default();
                    Self::analyze_chain_right_operands_for_accumulator(
                        value,
                        acc_name,
                        &mut rhs_out,
                    );
                    if rhs_out.reads > 0 || rhs_out.disqualified {
                        // e.g. `acc = acc + acc + x` — a chain RHS reads acc.
                        out.disqualified = true;
                        return;
                    }
                    out.self_appends += 1;
                } else if lhs_name == acc_name {
                    // Some other write to acc (e.g. `acc = "literal"` or
                    // `acc = other + acc` prepend). Disqualified.
                    out.disqualified = true;
                } else {
                    // Unrelated assignment — but its RHS might still read acc.
                    Self::analyze_expr_for_accumulator(value, acc_name, out);
                }
            }
            HirStatement::VariableDeclaration { initializer, .. } => {
                if let Some(init) = initializer {
                    Self::analyze_expr_for_accumulator(init, acc_name, out);
                }
            }
            HirStatement::Expression { expression, .. } => {
                Self::analyze_expr_for_accumulator(expression, acc_name, out);
            }
            HirStatement::Print { expression, .. } => {
                Self::analyze_expr_for_accumulator(expression, acc_name, out);
            }
            HirStatement::Return { value, .. } => {
                // An early return inside the loop body is an escape — even if
                // it doesn't reference `acc` directly, the user might
                // depend on `acc` having been observable. Bail.
                out.disqualified = true;
                if let Some(v) = value {
                    Self::analyze_expr_for_accumulator(v, acc_name, out);
                }
            }
            HirStatement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                Self::analyze_expr_for_accumulator(condition, acc_name, out);
                Self::analyze_block_for_accumulator(then_branch, acc_name, out);
                if let Some(else_b) = else_branch {
                    Self::analyze_block_for_accumulator(else_b, acc_name, out);
                }
            }
            HirStatement::While {
                condition, body, ..
            } => {
                Self::analyze_expr_for_accumulator(condition, acc_name, out);
                Self::analyze_block_for_accumulator(body, acc_name, out);
            }
            HirStatement::For { iterable, body, .. } => {
                Self::analyze_expr_for_accumulator(iterable, acc_name, out);
                Self::analyze_block_for_accumulator(body, acc_name, out);
            }
            HirStatement::Break { .. } => {
                // A break leaves the builder in a state where the rebound
                // `acc = finalize(...)` after the loop would still execute,
                // but mixing partial state with the original semantics is
                // risky enough to bail on. Most break-using loops are not
                // simple accumulators anyway.
                out.disqualified = true;
            }
            HirStatement::Continue { .. } => {
                // Continue is fine — it just skips the remainder of this
                // iteration. No bail needed.
            }
            HirStatement::LaterAssignment { expression, .. }
            | HirStatement::Background { expression, .. } => {
                // Suspension points could observe `acc` from elsewhere.
                out.disqualified = true;
                Self::analyze_expr_for_accumulator(expression, acc_name, out);
            }
            HirStatement::Require { condition, .. } | HirStatement::Ensure { condition, .. } => {
                Self::analyze_expr_for_accumulator(condition, acc_name, out);
            }
        }
    }

    /// True when `expr` is a left-folded chain of `+`/`StringConcat` whose
    /// leftmost atom is `Variable(acc_name)`. Examples that return true:
    ///   `acc + e`                       (depth 1, single-RHS)
    ///   `(acc + e1) + e2`               (depth 2)
    ///   `((acc + e1) + e2) + e3`        (depth 3, three-fragment chain)
    /// Returns false if the leftmost atom is anything else, or if any node
    /// uses a non-concatenating operator.
    fn is_chained_self_append(expr: &HirExpression, acc_name: &str) -> bool {
        let mut cur = expr;
        loop {
            match cur {
                HirExpression::BinaryOp {
                    left,
                    op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                    ..
                } => {
                    cur = left.as_ref();
                }
                HirExpression::Variable { name, .. } => return name == acc_name,
                _ => return false,
            }
        }
    }

    /// Walk the right operands of a left-folded `+` chain rooted at `expr`
    /// (whose leftmost atom is `acc_name`) and accumulate reads/disqualifiers.
    /// Called by `analyze_stmt_for_accumulator` to verify the chain's RHS
    /// fragments don't read `acc` (which would break the rewrite invariant).
    fn analyze_chain_right_operands_for_accumulator(
        expr: &HirExpression,
        acc_name: &str,
        out: &mut AccumulatorAnalysis,
    ) {
        let mut cur = expr;
        loop {
            match cur {
                HirExpression::BinaryOp {
                    left,
                    op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                    right,
                    ..
                } => {
                    Self::analyze_expr_for_accumulator(right, acc_name, out);
                    if out.disqualified {
                        return;
                    }
                    cur = left.as_ref();
                }
                _ => return,
            }
        }
    }

    fn analyze_lvalue_for_accumulator(
        lvalue: &HirLValue,
        acc_name: &str,
        out: &mut AccumulatorAnalysis,
    ) {
        match lvalue {
            HirLValue::Variable { .. } => {
                // Handled by the caller (this is for non-Variable lvalues only).
            }
            HirLValue::FieldAccess { object, .. } => {
                Self::analyze_expr_for_accumulator(object, acc_name, out);
            }
            HirLValue::Index { array, index, .. } => {
                Self::analyze_expr_for_accumulator(array, acc_name, out);
                Self::analyze_expr_for_accumulator(index, acc_name, out);
            }
        }
    }

    fn analyze_expr_for_accumulator(
        expr: &HirExpression,
        acc_name: &str,
        out: &mut AccumulatorAnalysis,
    ) {
        match expr {
            HirExpression::Variable { name, .. } => {
                if name == acc_name {
                    out.reads += 1;
                }
            }
            HirExpression::Literal { .. } => {}
            HirExpression::BinaryOp { left, right, .. } => {
                Self::analyze_expr_for_accumulator(left, acc_name, out);
                Self::analyze_expr_for_accumulator(right, acc_name, out);
            }
            HirExpression::UnaryOp { operand, .. } => {
                Self::analyze_expr_for_accumulator(operand, acc_name, out);
            }
            HirExpression::Call { arguments, .. } => {
                for arg in arguments {
                    Self::analyze_expr_for_accumulator(arg, acc_name, out);
                }
            }
            HirExpression::MethodCall {
                receiver,
                arguments,
                ..
            } => {
                Self::analyze_expr_for_accumulator(receiver, acc_name, out);
                for arg in arguments {
                    Self::analyze_expr_for_accumulator(arg, acc_name, out);
                }
            }
            HirExpression::FieldAccess { object, .. } => {
                Self::analyze_expr_for_accumulator(object, acc_name, out);
            }
            HirExpression::Index { array, index, .. } => {
                Self::analyze_expr_for_accumulator(array, acc_name, out);
                Self::analyze_expr_for_accumulator(index, acc_name, out);
            }
            HirExpression::Array { elements, .. } => {
                for e in elements {
                    Self::analyze_expr_for_accumulator(e, acc_name, out);
                }
            }
            HirExpression::Constructor { arguments, .. } => {
                for arg in arguments {
                    Self::analyze_expr_for_accumulator(arg, acc_name, out);
                }
            }
            HirExpression::Cast { expression, .. } => {
                Self::analyze_expr_for_accumulator(expression, acc_name, out);
            }
            HirExpression::NamespaceCall { arguments, .. } => {
                for arg in arguments {
                    Self::analyze_expr_for_accumulator(arg, acc_name, out);
                }
            }
            HirExpression::StaticMethodCall { arguments, .. } => {
                for arg in arguments {
                    Self::analyze_expr_for_accumulator(arg, acc_name, out);
                }
            }
            HirExpression::OnError {
                expression,
                fallback,
                ..
            } => {
                Self::analyze_expr_for_accumulator(expression, acc_name, out);
                Self::analyze_expr_for_accumulator(fallback, acc_name, out);
            }
            HirExpression::Conditional {
                condition,
                then_expr,
                else_expr,
                ..
            } => {
                Self::analyze_expr_for_accumulator(condition, acc_name, out);
                Self::analyze_expr_for_accumulator(then_expr, acc_name, out);
                Self::analyze_expr_for_accumulator(else_expr, acc_name, out);
            }
            HirExpression::BaseCall { arguments, .. } => {
                for arg in arguments {
                    Self::analyze_expr_for_accumulator(arg, acc_name, out);
                }
            }
            HirExpression::Range {
                start, end, step, ..
            } => {
                Self::analyze_expr_for_accumulator(start, acc_name, out);
                Self::analyze_expr_for_accumulator(end, acc_name, out);
                if let Some(s) = step {
                    Self::analyze_expr_for_accumulator(s, acc_name, out);
                }
            }
            HirExpression::ObjectLiteral { fields, .. } => {
                for (_, value) in fields {
                    Self::analyze_expr_for_accumulator(value, acc_name, out);
                }
            }
        }
    }

    /// After analysis confirms the body is rewritable, walk it again to
    /// replace the single canonical self-append statement.
    ///
    /// `append_fn` selects the builder-append helper to emit:
    ///   * `"string_builder_append"` — main-heap builder, used by the loop
    ///     rewrite where the builder must survive across iterations.
    ///   * `"string_builder_append_transient"` — transient-arena builder,
    ///     used by the singleshot rewrite where the builder is bracketed
    ///     by a `__transient_scope_enter` / `__transient_scope_exit` pair
    ///     inside a single function body. The final string is memcpy'd to
    ///     the main heap via `__string_builder_finalize_to_main` before
    ///     the scope exit.
    fn rewrite_self_append_in_block(
        block: &mut HirBlock,
        acc_name: &str,
        sb_name: &str,
        append_fn: &str,
        per_call_wrap_counter: &mut usize,
    ) {
        // Two-pass walk because chained-RHS rewrites turn a single
        // assignment into N sequential statements. Pass 1 transforms each
        // statement *in place* into a possibly-Vec-valued replacement;
        // Pass 2 flattens the Vec back into the block.
        let mut new_stmts: Vec<HirStatement> = Vec::with_capacity(block.statements.len());
        for stmt in std::mem::take(&mut block.statements).into_iter() {
            Self::rewrite_self_append_collect(
                stmt,
                acc_name,
                sb_name,
                append_fn,
                per_call_wrap_counter,
                &mut new_stmts,
            );
        }
        block.statements = new_stmts;
    }

    /// Lower one input statement into 1+ output statements, appending them
    /// to `out`. The chained-RHS case is the only one that produces more
    /// than one output: `acc = acc + e1 + e2 + e3` becomes three
    /// `sb = <append_fn>(sb, eK)` statements in source order.
    ///
    /// See `rewrite_self_append_in_block` for the meaning of `append_fn`.
    fn rewrite_self_append_collect(
        stmt: HirStatement,
        acc_name: &str,
        sb_name: &str,
        append_fn: &str,
        per_call_wrap_counter: &mut usize,
        out: &mut Vec<HirStatement>,
    ) {
        match stmt {
            HirStatement::Assignment {
                target: HirLValue::Variable { name: lhs_name, .. },
                value,
                location,
            } if lhs_name == acc_name && Self::is_chained_self_append(&value, acc_name) => {
                // Flatten the left-folded chain into source-order RHS
                // fragments. For `((acc + e1) + e2) + e3`, the walk yields
                // `[e3, e2, e1]` (because we descend `left` while
                // collecting `right`), so we reverse before emitting.
                let mut fragments: Vec<HirExpression> = Vec::new();
                let mut cur = value;
                while let HirExpression::BinaryOp {
                    left,
                    op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                    right,
                    ..
                } = cur
                {
                    fragments.push(*right);
                    cur = *left;
                }
                fragments.reverse();

                for frag in fragments {
                    Self::emit_append_maybe_wrapped(
                        frag,
                        sb_name,
                        append_fn,
                        &location,
                        per_call_wrap_counter,
                        out,
                    );
                }
            }
            HirStatement::Assignment { .. } => {
                // Other assignments — including non-Variable lvalues — are not
                // the canonical self-append. The accumulator analysis pass has
                // already verified `acc_name` is not touched here.
                out.push(stmt);
            }
            HirStatement::If {
                condition,
                mut then_branch,
                mut else_branch,
                location,
            } => {
                Self::rewrite_self_append_in_block(
                    &mut then_branch,
                    acc_name,
                    sb_name,
                    append_fn,
                    per_call_wrap_counter,
                );
                if let Some(eb) = else_branch.as_mut() {
                    Self::rewrite_self_append_in_block(
                        eb,
                        acc_name,
                        sb_name,
                        append_fn,
                        per_call_wrap_counter,
                    );
                }
                out.push(HirStatement::If {
                    condition,
                    then_branch,
                    else_branch,
                    location,
                });
            }
            HirStatement::While {
                condition,
                mut body,
                location,
            } => {
                Self::rewrite_self_append_in_block(
                    &mut body,
                    acc_name,
                    sb_name,
                    append_fn,
                    per_call_wrap_counter,
                );
                out.push(HirStatement::While {
                    condition,
                    body,
                    location,
                });
            }
            HirStatement::For {
                variable,
                iterable,
                mut body,
                location,
            } => {
                Self::rewrite_self_append_in_block(
                    &mut body,
                    acc_name,
                    sb_name,
                    append_fn,
                    per_call_wrap_counter,
                );
                out.push(HirStatement::For {
                    variable,
                    iterable,
                    body,
                    location,
                });
            }
            other => out.push(other),
        }
    }

    /// Emit the `sb = string_builder_append(sb, frag)` statement for one
    /// fragment of a self-append RHS, optionally wrapping the fragment in a
    /// per-call `scope_push` / `scope_pop_keeping` pair so any intra-call
    /// main-heap allocations (typically the callee's own string_builder
    /// growth stages) are reclaimed before the next iteration runs.
    ///
    /// Wrapping is applied when `frag` is a call-like expression that could
    /// allocate on the main heap while producing a Clean string:
    ///   - `MethodCall` — e.g. `r.render()`, `x.toString()`
    ///   - `Call` — e.g. `buildChunk(i)`, EXCEPT for known non-allocating
    ///     or already-lifetime-managed builtins (`string_builder_*`,
    ///     `string_concat_transient`, `scope_*`, `__transient_scope_*`,
    ///     `_arena_scope_*`, `carryover_copy`). Wrapping any of those would
    ///     be a no-op at best and a double-free / lifetime-collision at
    ///     worst.
    ///
    /// Non-call fragments (`Literal`, `Variable`, `BinaryOp`, etc.) are
    /// emitted directly with no wrap — they don't allocate a returned
    /// string that could pin intermediates on the main heap.
    ///
    /// The wrap shape emitted:
    ///   ```clean
    ///   integer __sb_N_ppmark_K = scope_push()
    ///   string  __sb_N_ptmp_K   = <frag>
    ///   __sb_N_ptmp_K = scope_pop_keeping(__sb_N_ppmark_K, __sb_N_ptmp_K)
    ///   __sb_N = string_builder_append(__sb_N, __sb_N_ptmp_K)
    ///   ```
    /// `scope_pop_keeping` copies the returned string below the mark and
    /// resets `__heap_ptr` past it — every allocation `<frag>` made after
    /// the push (builder growth stages, per-call helper temps) is
    /// reclaimed, and only the final string bytes survive. The rebind of
    /// `__tmp` is required because the original pointer is stale after the
    /// pop (see `native_stdlib::memory::gen_scope_pop_keeping`).
    ///
    /// **Ordering invariant:** the pop MUST happen BEFORE the
    /// `string_builder_append`. If the append runs first and triggers the
    /// builder's doubling-and-relocate path, the reallocated builder
    /// region sits above the mark. The subsequent `scope_pop_keeping`
    /// would then reset `__heap_ptr` back below that region, leaving
    /// `__sb_N` pointing at soon-to-be-overwritten memory. Popping first
    /// puts `__tmp` at the mark; the append then relocates the builder
    /// (if needed) above the pop's final `__heap_ptr`, which is stable.
    ///
    /// Resolves SSR-METHOD-CALL-IN-ACCUM-LEAKS-INTRA-METHOD-STAGES
    /// (fingerprint 0e49479a7e76) — refinement of #8c113611781e. The outer
    /// `mem_scope_mark` wrap in `try_match_accumulator_pair` already
    /// reclaims per-iter allocations declared OUTSIDE any call, but the
    /// intra-method builder growth stages of `r.render()` remain live on
    /// the main heap until end-of-loop. On the reported 12-iteration SSR
    /// payload that pushed peak main-heap past the server's 128 MB cap.
    fn emit_append_maybe_wrapped(
        frag: HirExpression,
        sb_name: &str,
        append_fn: &str,
        location: &SourceLocation,
        per_call_wrap_counter: &mut usize,
        out: &mut Vec<HirStatement>,
    ) {
        if !Self::fragment_should_be_scope_wrapped(&frag) {
            out.push(HirStatement::Assignment {
                target: HirLValue::Variable {
                    name: sb_name.to_string(),
                    location: location.clone(),
                },
                value: HirExpression::Call {
                    function: append_fn.to_string(),
                    arguments: vec![
                        HirExpression::Variable {
                            name: sb_name.to_string(),
                            location: location.clone(),
                        },
                        frag,
                    ],
                    location: location.clone(),
                },
                location: location.clone(),
            });
            return;
        }

        let k = *per_call_wrap_counter;
        *per_call_wrap_counter += 1;
        let mark_name = format!("{}_ppmark_{}", sb_name, k);
        let tmp_name = format!("{}_ptmp_{}", sb_name, k);

        // integer <mark> = scope_push()
        out.push(HirStatement::VariableDeclaration {
            name: mark_name.clone(),
            var_type: HirType::Integer32,
            initializer: Some(HirExpression::Call {
                function: "scope_push".to_string(),
                arguments: vec![],
                location: location.clone(),
            }),
            is_mutable: false,
            location: location.clone(),
        });

        // string <tmp> = <frag>
        out.push(HirStatement::VariableDeclaration {
            name: tmp_name.clone(),
            var_type: HirType::String,
            initializer: Some(frag),
            is_mutable: true,
            location: location.clone(),
        });

        // <tmp> = scope_pop_keeping(<mark>, <tmp>)
        //
        // MUST run before the append. See the ordering-invariant note in
        // this fn's doc comment.
        out.push(HirStatement::Assignment {
            target: HirLValue::Variable {
                name: tmp_name.clone(),
                location: location.clone(),
            },
            value: HirExpression::Call {
                function: "scope_pop_keeping".to_string(),
                arguments: vec![
                    HirExpression::Variable {
                        name: mark_name.clone(),
                        location: location.clone(),
                    },
                    HirExpression::Variable {
                        name: tmp_name.clone(),
                        location: location.clone(),
                    },
                ],
                location: location.clone(),
            },
            location: location.clone(),
        });

        // sb = string_builder_append(sb, <tmp>)
        out.push(HirStatement::Assignment {
            target: HirLValue::Variable {
                name: sb_name.to_string(),
                location: location.clone(),
            },
            value: HirExpression::Call {
                function: append_fn.to_string(),
                arguments: vec![
                    HirExpression::Variable {
                        name: sb_name.to_string(),
                        location: location.clone(),
                    },
                    HirExpression::Variable {
                        name: tmp_name.clone(),
                        location: location.clone(),
                    },
                ],
                location: location.clone(),
            },
            location: location.clone(),
        });
    }

    /// Post-pass that extends the `emit_append_maybe_wrapped` scope wrap
    /// backwards to subsume a body-local declaration whose RHS is an
    /// allocating expression (Constructor or MethodCall on a non-string
    /// receiver), when that local is used only inside the immediately
    /// following wrap's tmp-decl initializer.
    ///
    /// After `rewrite_self_append_in_block` runs, a body-local shape
    ///
    /// ```text
    /// Payload p = Payload()
    /// acc = acc + p.tag()
    /// ```
    ///
    /// has been lowered to
    ///
    /// ```text
    /// Payload p = Payload()                          (D)
    /// integer __sb_N_ppmark_K = scope_push()         (M)
    /// string  __sb_N_ptmp_K   = p.tag()              (T)
    /// __sb_N_ptmp_K = scope_pop_keeping(M, T)        (POP)
    /// __sb_N = string_builder_append(__sb_N, T)      (APP)
    /// ```
    ///
    /// `p` was allocated by `Payload()` BEFORE the scope_push in (M), so
    /// its class shell (plus any fields the constructor allocated) sits
    /// under the mark and is NOT reclaimed by (POP). Across N iters this
    /// leaks O(N × instance_size) on the main heap and trips the 128 MB
    /// WASM cap on high-iter accumulator loops (see
    /// codegen-body-local-alloc-leak-in-accum-loop, fingerprint
    /// 69a07166cc59 — refinement of #8c113611781e after commit a4a6ecd2).
    ///
    /// This pass detects the (D)(M)(T)(POP)(APP) shape and reorders it to
    ///
    /// ```text
    /// integer __sb_N_ppmark_K = scope_push()         (M)
    /// Payload p = Payload()                          (D)   -- now above the mark
    /// string  __sb_N_ptmp_K   = p.tag()              (T)
    /// __sb_N_ptmp_K = scope_pop_keeping(M, T)        (POP) -- reclaims p + T's intermediates
    /// __sb_N = string_builder_append(__sb_N, T)      (APP)
    /// ```
    ///
    /// Since `p` was declared inside the loop body and its only reader is
    /// the tmp-decl initializer (T), reclaiming its memory at (POP) is
    /// safe — nothing else holds a live pointer once T's returned Clean
    /// string is copied below the mark.
    ///
    /// Safety conditions (all must hold; otherwise leave the shape
    /// untouched):
    ///   * (D)'s declared type is NOT `HirType::String`. Strings are
    ///     already routed through the transient arena by
    ///     `rewrite_body_local_helpers_to_transient` — hoisting them
    ///     above a `scope_push` would either double-manage the lifetime
    ///     or reclaim the wrong region.
    ///   * (D)'s initializer is a Constructor or MethodCall. Other
    ///     allocating shapes (NamespaceCall / non-managed Call) are
    ///     conservatively skipped in this initial pass; false negatives
    ///     are acceptable.
    ///   * (M) is `integer <name> = scope_push()` — the marker synthesized
    ///     by `emit_append_maybe_wrapped`. Matched by the `_ppmark_`
    ///     substring in the name.
    ///   * (T) is `string <ptmp> = <expr>` where `<expr>` reads (D)'s
    ///     name.
    ///   * (POP) and (APP) match `emit_append_maybe_wrapped`'s canonical
    ///     shape (assignment to `<ptmp>` from `scope_pop_keeping`, then
    ///     assignment to some builder from `string_builder_append` with
    ///     `<ptmp>` as the second argument).
    ///   * (D)'s local name is NOT read anywhere else in the block after
    ///     the (APP) statement (single-use invariant). This includes
    ///     nested statements — we recursively check.
    ///   * (D)'s local name is NOT in the block's escape set
    ///     (collect_escaping_body_local_names). Storing the local into an
    ///     outer collection or returning it would leave a dangling
    ///     pointer after reclaim.
    ///   * (D)'s local name is NOT reassigned anywhere in the block.
    ///
    /// Only reorders statements — never deletes, never rewrites
    /// expressions. If any condition fails, the group is left as-is and
    /// the accumulator's outer `mem_scope_mark` wrap (fired by
    /// `is_body_mem_scope_safe`) still reclaims (D)'s allocation at
    /// end-of-loop; the leak just persists intra-loop.
    fn hoist_scope_push_above_body_local_alloc_decls(block: &mut HirBlock) {
        // Escape set is computed once for the whole block — we exclude
        // any local that leaves the iteration.
        let mut escapes = std::collections::HashSet::new();
        Self::collect_escaping_body_local_names(block, &mut escapes);

        let stmts = &mut block.statements;

        // Also recurse into nested blocks first so inner opportunities
        // are captured. Mirrors the walk pattern in
        // `rewrite_self_append_in_block`.
        for stmt in stmts.iter_mut() {
            match stmt {
                HirStatement::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    Self::hoist_scope_push_above_body_local_alloc_decls(then_branch);
                    if let Some(eb) = else_branch {
                        Self::hoist_scope_push_above_body_local_alloc_decls(eb);
                    }
                }
                HirStatement::While { body, .. } | HirStatement::For { body, .. } => {
                    Self::hoist_scope_push_above_body_local_alloc_decls(body);
                }
                _ => {}
            }
        }

        // Sweep the flat statement list. Each match consumes 5
        // statements (D, M, T, POP, APP) and swaps D with M in place.
        let mut i = 0;
        while i + 4 < stmts.len() {
            let matched_name: Option<String> = Self::match_hoistable_group(&stmts[i..i + 5]);
            let Some(name) = matched_name else {
                i += 1;
                continue;
            };
            // Reject if name escapes.
            if escapes.contains(&name) {
                i += 1;
                continue;
            }
            // Reject if name is read in any statement AFTER the APP row
            // (index i + 4), or reassigned anywhere else in the block.
            let mut violates = false;
            for (j, other) in stmts.iter().enumerate() {
                if j >= i && j <= i + 4 {
                    continue;
                }
                if Self::stmt_reads_or_writes_name(other, &name) {
                    violates = true;
                    break;
                }
            }
            if violates {
                i += 1;
                continue;
            }
            // Swap D (at i) with M (at i + 1).
            stmts.swap(i, i + 1);
            // Advance past the 5-statement group. Nothing else in this
            // group can be a hoist candidate.
            i += 5;
        }
    }

    /// If the 5-statement window matches the (D)(M)(T)(POP)(APP) shape
    /// documented on `hoist_scope_push_above_body_local_alloc_decls`,
    /// return the name of the body-local declared at (D). Otherwise
    /// return `None`.
    fn match_hoistable_group(window: &[HirStatement]) -> Option<String> {
        if window.len() < 5 {
            return None;
        }

        // (D): non-string body-local decl with allocating initializer.
        let (d_name, _d_type) = match &window[0] {
            HirStatement::VariableDeclaration {
                name,
                var_type,
                initializer: Some(init),
                ..
            } if !matches!(var_type, HirType::String)
                && Self::is_hoistable_allocating_initializer(init) =>
            {
                (name.clone(), var_type.clone())
            }
            _ => return None,
        };

        // (M): integer <m_name> = scope_push() where m_name contains "_ppmark_".
        let m_name = match &window[1] {
            HirStatement::VariableDeclaration {
                name,
                var_type: HirType::Integer32,
                initializer:
                    Some(HirExpression::Call {
                        function,
                        arguments,
                        ..
                    }),
                ..
            } if function == "scope_push" && arguments.is_empty() && name.contains("_ppmark_") => {
                name.clone()
            }
            _ => return None,
        };

        // (T): string <t_name> = <expr reading d_name>, t_name contains "_ptmp_".
        let t_name = match &window[2] {
            HirStatement::VariableDeclaration {
                name,
                var_type: HirType::String,
                initializer: Some(init),
                ..
            } if name.contains("_ptmp_") && Self::expr_reads_variable(init, &d_name) => {
                name.clone()
            }
            _ => return None,
        };

        // (POP): <t_name> = scope_pop_keeping(<m_name>, <t_name>).
        let pop_ok = match &window[3] {
            HirStatement::Assignment {
                target: HirLValue::Variable { name: lhs, .. },
                value:
                    HirExpression::Call {
                        function,
                        arguments,
                        ..
                    },
                ..
            } => {
                lhs == &t_name
                    && function == "scope_pop_keeping"
                    && arguments.len() == 2
                    && matches!(
                        &arguments[0],
                        HirExpression::Variable { name: n, .. } if n == &m_name
                    )
                    && matches!(
                        &arguments[1],
                        HirExpression::Variable { name: n, .. } if n == &t_name
                    )
            }
            _ => false,
        };
        if !pop_ok {
            return None;
        }

        // (APP): <sb> = string_builder_append(<sb>, <t_name>).
        let app_ok = match &window[4] {
            HirStatement::Assignment {
                target: HirLValue::Variable { name: sb_lhs, .. },
                value:
                    HirExpression::Call {
                        function,
                        arguments,
                        ..
                    },
                ..
            } => {
                function == "string_builder_append"
                    && arguments.len() == 2
                    && matches!(
                        &arguments[0],
                        HirExpression::Variable { name: n, .. } if n == sb_lhs
                    )
                    && matches!(
                        &arguments[1],
                        HirExpression::Variable { name: n, .. } if n == &t_name
                    )
            }
            _ => false,
        };
        if !app_ok {
            return None;
        }

        Some(d_name)
    }

    /// True when `init` is an expression whose evaluation is safe to
    /// hoist above a `scope_push` — i.e. its allocations belong on the
    /// main heap and should be reclaimed by the per-call
    /// `scope_pop_keeping`.
    ///
    /// Accepts: Constructor, MethodCall, and plain `Call` (which is
    /// how the HIR builder currently represents constructor invocations
    /// like `Payload()` — surfaced as `Call { function: "Payload" }`
    /// rather than the `Constructor` variant, at least for the shapes
    /// that reach this pass). Rejects `NamespaceCall` and
    /// `StaticMethodCall` because their return-value layout might not
    /// carry the length prefix `scope_pop_keeping`'s keeper argument
    /// expects — see the comment on `fragment_should_be_scope_wrapped`.
    ///
    /// Excludes calls to already-lifetime-managed helpers
    /// (`string_builder_*`, `scope_*`, `__transient_scope_*`, etc.) via
    /// `is_non_allocating_or_managed_builtin` — hoisting above a mark
    /// they participate in would double-manage the lifetime.
    ///
    /// False negatives are acceptable (a missed hoist reverts to the
    /// pre-pass behaviour, where the outer end-of-loop `mem_scope_mark`
    /// still reclaims the allocation — just later). False positives on
    /// pure calls are also safe: the surrounding `scope_push` /
    /// `scope_pop_keeping` pair becomes a no-op wrap around a
    /// zero-allocation region, at the cost of a few extra WASM locals.
    fn is_hoistable_allocating_initializer(init: &HirExpression) -> bool {
        match init {
            HirExpression::Constructor { .. } | HirExpression::MethodCall { .. } => true,
            HirExpression::Call { function, .. } => {
                !Self::is_non_allocating_or_managed_builtin(function)
            }
            _ => false,
        }
    }

    /// True when `stmt` (or any statement nested inside it) either reads
    /// `name` in a non-lvalue position, or assigns to a variable named
    /// `name`. Used to enforce the single-use / no-reassign invariant of
    /// `hoist_scope_push_above_body_local_alloc_decls`.
    fn stmt_reads_or_writes_name(stmt: &HirStatement, name: &str) -> bool {
        match stmt {
            HirStatement::Expression { expression, .. } => {
                Self::expr_reads_variable(expression, name)
            }
            HirStatement::Assignment { target, value, .. } => {
                if let HirLValue::Variable { name: lhs, .. } = target {
                    if lhs == name {
                        return true;
                    }
                }
                Self::expr_reads_variable(value, name)
            }
            HirStatement::VariableDeclaration {
                name: decl_name,
                initializer,
                ..
            } => {
                if decl_name == name {
                    // A redeclaration shadows the outer local; we
                    // conservatively reject the hoist for the earlier
                    // decl by treating the shadowing decl as a write.
                    return true;
                }
                initializer
                    .as_ref()
                    .is_some_and(|e| Self::expr_reads_variable(e, name))
            }
            HirStatement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                if Self::expr_reads_variable(condition, name) {
                    return true;
                }
                if then_branch
                    .statements
                    .iter()
                    .any(|s| Self::stmt_reads_or_writes_name(s, name))
                {
                    return true;
                }
                if let Some(eb) = else_branch {
                    if eb
                        .statements
                        .iter()
                        .any(|s| Self::stmt_reads_or_writes_name(s, name))
                    {
                        return true;
                    }
                }
                false
            }
            HirStatement::While {
                condition, body, ..
            } => {
                Self::expr_reads_variable(condition, name)
                    || body
                        .statements
                        .iter()
                        .any(|s| Self::stmt_reads_or_writes_name(s, name))
            }
            HirStatement::For { body, .. } => body
                .statements
                .iter()
                .any(|s| Self::stmt_reads_or_writes_name(s, name)),
            HirStatement::Return {
                value: Some(expr), ..
            } => Self::expr_reads_variable(expr, name),
            _ => false,
        }
    }

    /// Predicate for `emit_append_maybe_wrapped`: is `frag` a call-like
    /// expression whose evaluation may leave main-heap allocations behind
    /// the returned Clean string? Only MethodCall and non-builtin Call
    /// fragments qualify. Fragments in the internal-lowering namespace
    /// (`string_builder_*`, `string_concat_transient`, `scope_*`,
    /// `__transient_scope_*`, `_arena_scope_*`, `carryover_copy`) are
    /// excluded because their lifetime is either already scoped by an
    /// outer arena/scope or they don't return a Clean string at all.
    /// `NamespaceCall` / `StaticMethodCall` fragments are excluded because
    /// most such builtins (e.g. `Math.abs`) return non-string values whose
    /// bits do not carry a length prefix — feeding them to
    /// `scope_pop_keeping` would read a garbage length and corrupt memory.
    fn fragment_should_be_scope_wrapped(frag: &HirExpression) -> bool {
        match frag {
            HirExpression::MethodCall { .. } => true,
            HirExpression::Call { function, .. } => {
                !Self::is_non_allocating_or_managed_builtin(function)
            }
            _ => false,
        }
    }

    /// Function names that must NOT be wrapped by the per-call scope
    /// (`scope_push` / `scope_pop_keeping`) pair emitted by
    /// `emit_append_maybe_wrapped`. See `fragment_should_be_scope_wrapped`
    /// for why.
    fn is_non_allocating_or_managed_builtin(function: &str) -> bool {
        // Builder ops — return non-Clean-string builder pointers, or are
        // themselves the target of the scope wrap.
        if function.starts_with("string_builder_") {
            return true;
        }
        // Transient / arena scope helpers — already lifetime-managed by
        // the enclosing `__transient_scope_enter` / `_arena_scope_push`
        // pair. Wrapping them again is a no-op that just adds locals.
        if function.starts_with("__transient_scope_")
            || function.starts_with("transient_scope_")
            || function.starts_with("_arena_scope_")
            || function.starts_with("scope_")
        {
            return true;
        }
        // Explicit blocklist for the transient-arena concat helper and
        // the carryover ping-pong copy — both return strings whose
        // lifetime is bounded by an outer scope reset that the per-call
        // wrap would interfere with. The carryover pool allocator returns
        // a pool that must outlive its loop, so a per-call wrap would free
        // it immediately.
        matches!(
            function,
            "string_concat_transient" | "carryover_copy" | "carryover_pool_new"
        )
    }

    /// Collect every body-local string-typed local declared anywhere
    /// inside `block` (descending into nested blocks). Used to determine
    /// which named locals are safe transient-arena targets in
    /// `rewrite_body_local_helpers_to_transient`.
    ///
    /// "Body-local" here means "declared inside the rewritten loop
    /// body's HirBlock or one of its nested blocks." A declaration
    /// captured by this walk will be torn down (the local goes out of
    /// scope and any pointer it holds is unreachable) at the end of
    /// each iteration, which is exactly when the matching
    /// `__transient_scope_exit` resets the transient pool. So routing
    /// the local's allocation through `__transient_alloc` is
    /// lifetime-safe by construction.
    ///
    /// Names declared in the OUTER scope (above the rewritten loop) are
    /// NOT captured — those continue to allocate via `__malloc` and
    /// live on the main heap. That is the invariant that prevents
    /// CMP-SSR-RECLAIM-FREES-LIVE-POINTER from reappearing: a
    /// `head = json.get(...)` reassignment at the bottom of the body,
    /// where `head` was declared OUTSIDE the loop, never ends up in
    /// `body_local_string_names`, so its concat-shaped initializer (if
    /// any) stays on the main heap.
    fn collect_body_local_string_names(
        block: &HirBlock,
        out: &mut std::collections::HashSet<String>,
    ) {
        for stmt in &block.statements {
            match stmt {
                HirStatement::VariableDeclaration {
                    name,
                    var_type: HirType::String,
                    ..
                } => {
                    out.insert(name.clone());
                }
                HirStatement::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    Self::collect_body_local_string_names(then_branch, out);
                    if let Some(eb) = else_branch {
                        Self::collect_body_local_string_names(eb, out);
                    }
                }
                HirStatement::While { body, .. } | HirStatement::For { body, .. } => {
                    Self::collect_body_local_string_names(body, out);
                }
                _ => {}
            }
        }
    }

    /// Collect names of body-local strings that ESCAPE the loop's
    /// iteration scope via being stored into an outer-scope collection
    /// (list.push/add/insert/set/unshift/fill, pairs.set). These names
    /// must NOT be routed through the transient arena — the transient
    /// pool is reset at every `__transient_scope_exit`, so the pointer
    /// held by the collection dangles and reads from any earlier index
    /// return whatever the arena reused that slot for.
    ///
    /// Concrete failure (CODEGEN000, fingerprint 74837f51f68b):
    ///   ```text
    ///   while ...
    ///       string module_name = file_path.substring(...)
    ///       names.push(module_name + "_render")
    ///       string body_source = ""
    ///       body_source = body_source + "\tany __rd = ..."
    ///       bodies.push(body_source)
    ///   ```
    ///   Both `module_name + "_render"` (a stored concat chain) and
    ///   `body_source` (a body-local that later gets stored) leaked
    ///   into the outer collections. After the loop, every list slot
    ///   pointed at the last-iter's transient bytes; downstream
    ///   `.substring(start, end)` on those bytes read past the arena
    ///   end and trapped.
    ///
    /// The escape set is computed BEFORE `rewrite_body_local_helpers_to_transient`
    /// runs and subtracted from `body_local_string_names`, so escaping
    /// names keep their main-heap allocation path.
    fn collect_escaping_body_local_names(
        block: &HirBlock,
        out: &mut std::collections::HashSet<String>,
    ) {
        for stmt in &block.statements {
            Self::collect_escapes_in_statement(stmt, out);
        }
    }

    /// Predicate: is the loop body's main-heap allocation set safe to
    /// reclaim wholesale via `scope_pop_keeping` at end-of-loop?
    ///
    /// Safe means: every main-heap allocation made during the loop is
    /// either (a) the outer accumulator builder itself (preserved by
    /// scope_pop_keeping's keeper argument), or (b) an intermediate whose
    /// pointer never escapes the iteration. Unsafe patterns:
    ///
    ///   - `Return` inside the body: exits the enclosing function without
    ///     going through the post-loop scope_pop_keeping, so the returned
    ///     pointer would live in the still-live scope (fine) but the
    ///     scope is never popped (leak) — the wrapping's whole point is
    ///     lost.
    ///   - Explicit `Throw` / error-propagation that unwinds past the
    ///     post-loop pop: same concern.
    ///   - Writes to outer-scope collections (list.push, pairs.set) whose
    ///     stored pointers would dangle after the pop. This is caught by
    ///     `collect_escaping_body_local_names` — the escaping set MUST be
    ///     empty.
    ///
    /// The conservative check refuses to wrap when any of these appears.
    /// A false negative (missing an opportunity) is acceptable; a false
    /// positive (wrapping unsafe code) corrupts the returned string.
    ///
    /// Intentionally does NOT check for calls to unknown functions: a
    /// standard bridge/library call returns a main-heap string whose
    /// lifetime is bounded by the caller's next reclaim. Every such
    /// intermediate is reclaimable by the pop; the accumulator preserves
    /// only what's been appended into it (which is copied into the
    /// builder's own region — outside the intermediates).
    fn is_body_mem_scope_safe(
        body: &HirBlock,
        builder_name: &str,
        outer_scalars: &std::collections::HashSet<String>,
    ) -> bool {
        let mut escapes = std::collections::HashSet::new();
        Self::collect_escaping_body_local_names(body, &mut escapes);
        if !escapes.is_empty() {
            return false;
        }
        if Self::block_contains_return_or_throw(body) {
            return false;
        }
        let mut body_locals = std::collections::HashSet::new();
        Self::collect_body_declared_names(body, &mut body_locals);
        !Self::block_assigns_outer_pointer(body, builder_name, outer_scalars, &body_locals)
    }

    /// Names declared with a scalar type (no heap allocation behind the
    /// value) by the statements of an enclosing block. Assigning one of
    /// these inside a scope-wrapped loop cannot leave a dangling pointer.
    fn scalar_decl_names(stmts: &[HirStatement]) -> std::collections::HashSet<String> {
        stmts
            .iter()
            .filter_map(|stmt| match stmt {
                HirStatement::VariableDeclaration { name, var_type, .. }
                    if Self::is_scalar_hir_type(var_type) =>
                {
                    Some(name.clone())
                }
                _ => None,
            })
            .collect()
    }

    fn is_scalar_hir_type(t: &HirType) -> bool {
        matches!(
            t,
            HirType::Integer
                | HirType::Number
                | HirType::Boolean
                | HirType::Integer8
                | HirType::Integer8u
                | HirType::Integer16
                | HirType::Integer16u
                | HirType::Integer32
                | HirType::Integer32u
                | HirType::Integer64
                | HirType::Integer64u
                | HirType::Number32
                | HirType::Number64
        )
    }

    fn collect_body_declared_names(block: &HirBlock, out: &mut std::collections::HashSet<String>) {
        for stmt in &block.statements {
            match stmt {
                HirStatement::VariableDeclaration { name, .. } => {
                    out.insert(name.clone());
                }
                HirStatement::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    Self::collect_body_declared_names(then_branch, out);
                    if let Some(eb) = else_branch {
                        Self::collect_body_declared_names(eb, out);
                    }
                }
                HirStatement::While { body, .. } => {
                    Self::collect_body_declared_names(body, out);
                }
                HirStatement::For { variable, body, .. } => {
                    out.insert(variable.clone());
                    Self::collect_body_declared_names(body, out);
                }
                _ => {}
            }
        }
    }

    /// True when the loop body stores a value into state that outlives the
    /// iteration and may hold a main-heap pointer: a variable declared
    /// outside the loop (other than the scope's keeper builder and
    /// variables known to be scalar), a field, or an index. The post-loop
    /// `scope_pop_keeping` rewinds `__heap_ptr` to the mark taken before
    /// the loop, so such a pointer would dangle and the next allocation
    /// would overwrite the string it refers to.
    fn block_assigns_outer_pointer(
        block: &HirBlock,
        builder_name: &str,
        outer_scalars: &std::collections::HashSet<String>,
        body_locals: &std::collections::HashSet<String>,
    ) -> bool {
        block.statements.iter().any(|stmt| match stmt {
            HirStatement::Assignment { target, .. } => match target {
                HirLValue::Variable { name, .. } => {
                    name != builder_name
                        && !body_locals.contains(name)
                        && !outer_scalars.contains(name)
                }
                HirLValue::FieldAccess { .. } | HirLValue::Index { .. } => true,
            },
            HirStatement::LaterAssignment { .. } => true,
            HirStatement::If {
                then_branch,
                else_branch,
                ..
            } => {
                Self::block_assigns_outer_pointer(
                    then_branch,
                    builder_name,
                    outer_scalars,
                    body_locals,
                ) || else_branch.as_ref().is_some_and(|eb| {
                    Self::block_assigns_outer_pointer(eb, builder_name, outer_scalars, body_locals)
                })
            }
            HirStatement::While { body, .. } | HirStatement::For { body, .. } => {
                Self::block_assigns_outer_pointer(body, builder_name, outer_scalars, body_locals)
            }
            _ => false,
        })
    }

    fn block_contains_return_or_throw(block: &HirBlock) -> bool {
        block
            .statements
            .iter()
            .any(Self::stmt_contains_return_or_throw)
    }

    fn stmt_contains_return_or_throw(stmt: &HirStatement) -> bool {
        match stmt {
            HirStatement::Return { .. } => true,
            HirStatement::If {
                then_branch,
                else_branch,
                ..
            } => {
                Self::block_contains_return_or_throw(then_branch)
                    || else_branch
                        .as_ref()
                        .is_some_and(Self::block_contains_return_or_throw)
            }
            HirStatement::While { body, .. } | HirStatement::For { body, .. } => {
                Self::block_contains_return_or_throw(body)
            }
            _ => false,
        }
    }

    fn collect_escapes_in_statement(
        stmt: &HirStatement,
        out: &mut std::collections::HashSet<String>,
    ) {
        match stmt {
            HirStatement::Expression { expression, .. } => {
                Self::collect_escapes_in_expression(expression, out);
            }
            HirStatement::Assignment { value, .. } => {
                Self::collect_escapes_in_expression(value, out);
            }
            HirStatement::VariableDeclaration {
                initializer: Some(init),
                ..
            } => {
                Self::collect_escapes_in_expression(init, out);
            }
            HirStatement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                Self::collect_escapes_in_expression(condition, out);
                Self::collect_escaping_body_local_names(then_branch, out);
                if let Some(eb) = else_branch {
                    Self::collect_escaping_body_local_names(eb, out);
                }
            }
            HirStatement::While {
                condition, body, ..
            } => {
                Self::collect_escapes_in_expression(condition, out);
                Self::collect_escaping_body_local_names(body, out);
            }
            HirStatement::For { body, .. } => {
                Self::collect_escaping_body_local_names(body, out);
            }
            HirStatement::Return {
                value: Some(expr), ..
            } => {
                // A body-local string returned from a helper function
                // escapes to the caller — but we're only rewriting
                // inside a loop body here, so returns already exit the
                // scope. Still record variables that appear in a
                // returned position to be safe.
                if let HirExpression::Variable { name, .. } = expr {
                    out.insert(name.clone());
                }
                Self::collect_escapes_in_expression(expr, out);
            }
            _ => {}
        }
    }

    fn collect_escapes_in_expression(
        expr: &HirExpression,
        out: &mut std::collections::HashSet<String>,
    ) {
        match expr {
            HirExpression::MethodCall {
                receiver,
                method,
                arguments,
                ..
            } => {
                Self::collect_escapes_in_expression(receiver, out);
                if Self::method_stores_argument(method) {
                    for arg in arguments {
                        Self::record_variable_leaf(arg, out);
                    }
                }
                for arg in arguments {
                    Self::collect_escapes_in_expression(arg, out);
                }
            }
            HirExpression::NamespaceCall {
                namespace,
                function,
                arguments,
                ..
            } => {
                if Self::namespace_call_stores_argument(namespace, function) {
                    for arg in arguments {
                        Self::record_variable_leaf(arg, out);
                    }
                }
                for arg in arguments {
                    Self::collect_escapes_in_expression(arg, out);
                }
            }
            HirExpression::Call {
                function,
                arguments,
                ..
            } => {
                if Self::function_name_stores_argument(function) {
                    for arg in arguments {
                        Self::record_variable_leaf(arg, out);
                    }
                }
                for arg in arguments {
                    Self::collect_escapes_in_expression(arg, out);
                }
            }
            HirExpression::Constructor { arguments, .. } => {
                // Constructor arguments become field values on the newly
                // built instance and outlive the call.
                for arg in arguments {
                    Self::record_variable_leaf(arg, out);
                    Self::collect_escapes_in_expression(arg, out);
                }
            }
            HirExpression::StaticMethodCall { arguments, .. } => {
                for arg in arguments {
                    Self::collect_escapes_in_expression(arg, out);
                }
            }
            HirExpression::Index { array, index, .. } => {
                Self::collect_escapes_in_expression(array, out);
                Self::collect_escapes_in_expression(index, out);
            }
            HirExpression::Array { elements, .. } => {
                // Elements pushed into an array literal ARE stored —
                // same lifetime hazard as list.push.
                for elem in elements {
                    Self::record_variable_leaf(elem, out);
                    Self::collect_escapes_in_expression(elem, out);
                }
            }
            HirExpression::Cast { expression, .. } => {
                Self::collect_escapes_in_expression(expression, out);
            }
            HirExpression::BinaryOp { left, right, .. } => {
                Self::collect_escapes_in_expression(left, out);
                Self::collect_escapes_in_expression(right, out);
            }
            HirExpression::UnaryOp { operand, .. } => {
                Self::collect_escapes_in_expression(operand, out);
            }
            HirExpression::FieldAccess { object, .. } => {
                Self::collect_escapes_in_expression(object, out);
            }
            _ => {}
        }
    }

    /// If `expr` is (or a concat chain contains) a `Variable` leaf,
    /// record the variable's name as escaping. Used for the storing
    /// argument positions.
    fn record_variable_leaf(expr: &HirExpression, out: &mut std::collections::HashSet<String>) {
        match expr {
            HirExpression::Variable { name, .. } => {
                out.insert(name.clone());
            }
            HirExpression::BinaryOp { left, right, .. } => {
                // For a stored concat chain like `names.push(a + b + "_x")`
                // every Variable leaf in the chain flows into the
                // resulting stored string, so all such names need to
                // survive the scope reset.
                Self::record_variable_leaf(left, out);
                Self::record_variable_leaf(right, out);
            }
            HirExpression::Cast { expression, .. } => {
                Self::record_variable_leaf(expression, out);
            }
            _ => {}
        }
    }

    /// Walk `block` (descending into nested blocks). For every
    /// `Assignment` whose LHS variable is in `body_local_string_names`
    /// and whose RHS is a `BinaryOp::Add` / `StringConcat` chain,
    /// rewrite the chain into a left-folded sequence of
    /// `Call { function: "string_concat_transient", arguments: [acc, frag] }`
    /// expressions. The result is allocated through `__transient_alloc`
    /// (see `src/codegen/native_stdlib/transient_arena.rs`) and is
    /// reclaimed at the end of the iteration by the
    /// `__transient_scope_exit` call appended in Step 4a of
    /// `try_match_accumulator_pair`.
    ///
    /// Caller invariant: `block` MUST already be wrapped by a matching
    /// `__transient_scope_enter` / `__transient_scope_exit` pair (that
    /// is, this method is only safe to call from within
    /// `try_match_accumulator_pair`, after `rewrite_self_append_in_block`
    /// has run and before the enter/exit pair is inserted). Calling
    /// from any other context produces transient allocations that
    /// outlive their scope and dangle.
    ///
    /// The chain unfolding mirrors `rewrite_self_append_collect`'s
    /// left-spine walk: `((a + b) + c) + d` becomes
    /// `concat(concat(concat(a, b), c), d)` so that source-order is
    /// preserved.
    ///
    /// Why this is safe even for nested HIR shapes (e.g. an
    /// assignment inside an `if`): the recursive walk visits every
    /// statement in the body, but `body_local_string_names` was
    /// collected from the ENTIRE body before this walk began. A name
    /// declared in one branch and assigned in another is still
    /// body-local — its lifetime ends at the same iteration boundary
    /// regardless of which branch the assignment occurred in. The
    /// transient pool reset at end-of-iter applies uniformly.
    fn rewrite_body_local_helpers_to_transient(
        block: &mut HirBlock,
        body_local_string_names: &std::collections::HashSet<String>,
    ) {
        for stmt in &mut block.statements {
            match stmt {
                HirStatement::Assignment {
                    target: HirLValue::Variable { name, .. },
                    value,
                    ..
                } if body_local_string_names.contains(name) => {
                    if Self::is_string_concat_chain(value) {
                        let owned_value =
                            std::mem::replace(value, Self::placeholder_void_expression());
                        *value = Self::fold_concat_chain_to_transient_calls(owned_value);
                    } else {
                        // Even when the top-level RHS isn't a concat chain
                        // (e.g. `acc = someFunc(x + y)`), nested concats inside
                        // function-call arguments are still transient-safe —
                        // see `rewrite_call_arg_concats_in_expression` for the
                        // safety argument.
                        Self::rewrite_call_arg_concats_in_expression(value);
                    }
                }
                HirStatement::VariableDeclaration {
                    name,
                    var_type: HirType::String,
                    initializer: Some(init),
                    ..
                } if body_local_string_names.contains(name) => {
                    if Self::is_string_concat_chain(init) {
                        let owned_init =
                            std::mem::replace(init, Self::placeholder_void_expression());
                        *init = Self::fold_concat_chain_to_transient_calls(owned_init);
                    } else {
                        Self::rewrite_call_arg_concats_in_expression(init);
                    }
                }
                HirStatement::Assignment { value, .. } => {
                    // Assignment to a non-body-local LHS (e.g. an outer-scope
                    // variable, a field, or a list element). The assignment's
                    // top-level result MUST stay on the main heap, but concat
                    // chains nested inside function-call arguments within the
                    // RHS are still transient-safe — their lifetime ends at
                    // the call's return, well before the iteration boundary.
                    Self::rewrite_call_arg_concats_in_expression(value);
                }
                HirStatement::VariableDeclaration {
                    initializer: Some(init),
                    ..
                } => {
                    Self::rewrite_call_arg_concats_in_expression(init);
                }
                HirStatement::Expression { expression, .. } => {
                    // Expression statements (typically void calls like
                    // `printl(idx + ".preamble")`) — the call consumes its
                    // arguments and produces no value the surrounding scope
                    // can hold. Concat chains in the args are safe to route.
                    Self::rewrite_call_arg_concats_in_expression(expression);
                }
                HirStatement::If {
                    condition,
                    then_branch,
                    else_branch,
                    ..
                } => {
                    Self::rewrite_call_arg_concats_in_expression(condition);
                    Self::rewrite_body_local_helpers_to_transient(
                        then_branch,
                        body_local_string_names,
                    );
                    if let Some(eb) = else_branch {
                        Self::rewrite_body_local_helpers_to_transient(eb, body_local_string_names);
                    }
                }
                HirStatement::While {
                    condition, body, ..
                } => {
                    Self::rewrite_call_arg_concats_in_expression(condition);
                    Self::rewrite_body_local_helpers_to_transient(body, body_local_string_names);
                }
                HirStatement::For { body, .. } => {
                    Self::rewrite_body_local_helpers_to_transient(body, body_local_string_names);
                }
                _ => {}
            }
        }
    }

    /// Walk `expr` recursively and rewrite every `BinaryOp::Add` /
    /// `StringConcat` chain found inside a `Call` or `MethodCall`
    /// argument list to use `string_concat_transient`.
    ///
    /// Safety argument: a value produced as a function-call argument is
    /// consumed by the call. Its lifetime ends at the call's return —
    /// strictly before the surrounding iteration boundary, regardless
    /// of where the call's *result* flows. So routing the arg's
    /// allocation through `__transient_alloc` cannot dangle anything.
    ///
    /// Concrete repro shape (`buildExamples` in
    /// `app/ui/web/pages/tutorials/[id].cln` on Web Site Clean):
    ///   `json.get(examplesJson, idx + ".preamble")`
    /// The `idx + ".preamble"` concat was allocating ~50 bytes per call
    /// × 4 paths (.code, .preamble, .output, .explanation) × ~50 iters
    /// × ~30 tutorials, and the doubling-StringBuilder accumulator did
    /// not catch it because the concat result is a call argument, not
    /// an assignment target. Step 3 (commit `42c63311`) routed the
    /// `headHtml = ...` shape but missed this one.
    ///
    /// The walker descends through:
    ///   - `Call` / `MethodCall` argument lists (the transient sites)
    ///   - `BinaryOp` operands (concats inside operands)
    ///   - `If` / parenthesized / unary wrappers
    ///   - `FieldAccess` receivers
    ///
    /// It does NOT descend into already-rewritten
    /// `Call { function: "string_concat_transient" }` arguments to
    /// avoid double-rewrite churn (no correctness impact; just
    /// pointless work).
    fn rewrite_call_arg_concats_in_expression(expr: &mut HirExpression) {
        match expr {
            HirExpression::Call {
                function,
                arguments,
                ..
            } => {
                let already_transient = function == "string_concat_transient";
                // Some builtins are called through the Call arm with
                // dotted names (`list.push`) or snake_case aliases
                // (`list_push`) — see the exported functions list. If
                // any resolve to a storing operation, their value
                // argument outlives the call and cannot go through the
                // transient arena.
                let stores_argument = Self::function_name_stores_argument(function);
                for arg in arguments.iter_mut() {
                    // Recurse into the arg's sub-structure first so any
                    // nested calls inside it get rewritten too.
                    Self::rewrite_call_arg_concats_in_expression(arg);
                    if !already_transient
                        && !stores_argument
                        && Self::is_provably_string_concat_chain(arg)
                    {
                        let owned = std::mem::replace(arg, Self::placeholder_void_expression());
                        *arg = Self::fold_concat_chain_to_transient_calls(owned);
                    }
                }
            }
            HirExpression::MethodCall {
                receiver,
                method,
                arguments,
                ..
            } => {
                Self::rewrite_call_arg_concats_in_expression(receiver);
                // Also rewrite the receiver itself if it is a concat
                // chain with at least one string literal. Strings are
                // immutable in Clean Language, so a string-typed
                // receiver value cannot be stored beyond the call by a
                // method invocation — its lifetime ends at the
                // method's return, same guarantee as a call-arg.
                // Concrete shape: `("[" + idx + "]").length()` — the
                // concat is the receiver of `length`, dies at length's
                // return, transient-safe.
                if Self::is_provably_string_concat_chain(receiver) {
                    let owned =
                        std::mem::replace(receiver.as_mut(), Self::placeholder_void_expression());
                    *receiver.as_mut() = Self::fold_concat_chain_to_transient_calls(owned);
                }
                // Skip transient routing when the method STORES an argument
                // into the receiver (list.push/add/insert/set/unshift/fill,
                // pairs.set). Routing would produce a transient pointer that
                // dangles at the next `__transient_scope_exit`, so subsequent
                // reads of the collection return whatever the arena reused
                // that slot for. Concrete failure (CODEGEN000, fingerprint
                // 74837f51f68b): `names.push(module_name + "_render")` where
                // `module_name` is body-local; the routed concat gets a
                // transient ptr that's reset each iter, so every list entry
                // ends up pointing at the last iter's content — with the
                // arena bump also happening to satisfy `.substring(start,end)`
                // in a later re-iteration with start > end once the arena
                // wraps into an unrelated region.
                //
                // Descend into args to catch nested consumers (e.g. a Call
                // whose argument is a concat chain), but do NOT rewrite the
                // top-level arg itself.
                let stores_argument = Self::method_stores_argument(method);
                for arg in arguments.iter_mut() {
                    Self::rewrite_call_arg_concats_in_expression(arg);
                    if !stores_argument && Self::is_provably_string_concat_chain(arg) {
                        let owned = std::mem::replace(arg, Self::placeholder_void_expression());
                        *arg = Self::fold_concat_chain_to_transient_calls(owned);
                    }
                }
            }
            HirExpression::NamespaceCall {
                namespace,
                function,
                arguments,
                ..
            } => {
                // A namespace call like `pairs.set(m, k, x)` stores `x`
                // into `names` — same lifetime hazard as the MethodCall
                // arm above. Constructor args are similarly stored in
                // the new instance's fields (below).
                let stores_argument = Self::namespace_call_stores_argument(namespace, function);
                for arg in arguments.iter_mut() {
                    Self::rewrite_call_arg_concats_in_expression(arg);
                    if !stores_argument && Self::is_provably_string_concat_chain(arg) {
                        let owned = std::mem::replace(arg, Self::placeholder_void_expression());
                        *arg = Self::fold_concat_chain_to_transient_calls(owned);
                    }
                }
            }
            HirExpression::StaticMethodCall { arguments, .. } => {
                for arg in arguments.iter_mut() {
                    Self::rewrite_call_arg_concats_in_expression(arg);
                    if Self::is_provably_string_concat_chain(arg) {
                        let owned = std::mem::replace(arg, Self::placeholder_void_expression());
                        *arg = Self::fold_concat_chain_to_transient_calls(owned);
                    }
                }
            }
            HirExpression::Constructor { arguments, .. } => {
                // Constructor arguments become field values on the newly
                // built instance and outlive the call. Do NOT route
                // concat chains through the transient arena here — the
                // failure mode is identical to list.push (see MethodCall
                // arm): the instance holds a pointer that dangles at
                // the next scope reset. Still recurse to catch nested
                // consumers whose *arguments* are safe.
                for arg in arguments.iter_mut() {
                    Self::rewrite_call_arg_concats_in_expression(arg);
                }
            }
            HirExpression::Index { array, index, .. } => {
                // `list[idx + "x"]` — the index value is consumed by the
                // subscript operation; same lifetime guarantee as a
                // function-call argument.
                Self::rewrite_call_arg_concats_in_expression(array);
                Self::rewrite_call_arg_concats_in_expression(index);
                if Self::is_provably_string_concat_chain(index) {
                    let owned =
                        std::mem::replace(index.as_mut(), Self::placeholder_void_expression());
                    *index.as_mut() = Self::fold_concat_chain_to_transient_calls(owned);
                }
            }
            HirExpression::Array { elements, .. } => {
                // Array literal elements are NOT consumed-then-discarded
                // — they live as long as the array does. Only descend to
                // find nested call-arg concats; do NOT rewrite the
                // element itself even if it is a concat chain.
                for elem in elements.iter_mut() {
                    Self::rewrite_call_arg_concats_in_expression(elem);
                }
            }
            HirExpression::Cast { expression, .. } => {
                Self::rewrite_call_arg_concats_in_expression(expression);
            }
            HirExpression::BinaryOp { left, right, .. } => {
                Self::rewrite_call_arg_concats_in_expression(left);
                Self::rewrite_call_arg_concats_in_expression(right);
            }
            HirExpression::UnaryOp { operand, .. } => {
                Self::rewrite_call_arg_concats_in_expression(operand);
            }
            HirExpression::FieldAccess { object, .. } => {
                Self::rewrite_call_arg_concats_in_expression(object);
            }
            // Leaves: Literal, Variable, etc. — nothing to rewrite.
            _ => {}
        }
    }

    /// Does the given method name (as it appears in `HirExpression::MethodCall.method`)
    /// STORE at least one argument into the receiver so that the
    /// argument's lifetime extends beyond the call?
    ///
    /// When true, the transient-arena rewrite in
    /// `rewrite_call_arg_concats_in_expression` must skip its
    /// value arguments — routing them through `string_concat_transient`
    /// would give the receiver a pointer into the per-iteration pool,
    /// which is reset at the next `__transient_scope_exit` (see
    /// CODEGEN000 fingerprint 74837f51f68b for the failure mode: all
    /// list entries end up pointing at the last iter's content, then
    /// downstream `.substring(...)` calls trap when the arena wraps).
    ///
    /// Coverage rationale: the exported functions list of every
    /// compiled module includes storing operations on the two mutable
    /// collection types — the list methods push/add/insert/set/unshift/fill
    /// and `pairs.set`. The namespace forms (`list.fill`, `pairs.set`) are
    /// handled by `namespace_call_stores_argument` and
    /// `function_name_stores_argument`.
    fn method_stores_argument(method: &str) -> bool {
        matches!(
            method,
            "push" | "add" | "insert" | "set" | "unshift" | "fill"
        )
    }

    /// NamespaceCall equivalent of `method_stores_argument`.
    ///
    /// Called for expressions like `list.fill(size, value)` /
    /// `pairs.set(m, k, v)` where the receiver is the first positional
    /// argument. Return true when any positional argument gets stored
    /// into the receiver.
    fn namespace_call_stores_argument(namespace: &str, function: &str) -> bool {
        matches!((namespace, function), ("list", "fill") | ("pairs", "set"))
    }

    /// `Call` equivalent of `method_stores_argument`: the dotted
    /// (`list.fill`) surface form of the storing operations.
    fn function_name_stores_argument(function: &str) -> bool {
        matches!(function, "list.fill" | "pairs.set")
    }

    /// Is this expression a (possibly chained) `BinaryOp::Add` /
    /// `StringConcat`? Used as the predicate for transient-routing the
    /// RHS of a body-local string-typed assignment.
    ///
    /// NOTE: This predicate is intentionally type-blind because the
    /// Step 3 call sites pre-gate on the LHS being a body-local
    /// `string`, which guarantees the chain is on strings. For
    /// call-arg and method-receiver routing (Step 3.5), use
    /// `is_provably_string_concat_chain` — at those sites we have NO
    /// type information about the operands and must conservatively
    /// avoid rewriting integer addition into a string concat call,
    /// which would produce SEM001 "Cannot unify types: integer and
    /// string" errors at typecheck time.
    fn is_string_concat_chain(expr: &HirExpression) -> bool {
        matches!(
            expr,
            HirExpression::BinaryOp {
                op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                ..
            }
        )
    }

    /// Stricter version of `is_string_concat_chain` for use at call-arg
    /// and method-receiver sites where we have no surrounding type
    /// information.
    ///
    /// A chain qualifies as "provably string concat" only if at least
    /// one leaf operand is a string literal. The Step 3.5 production
    /// shapes all satisfy this:
    ///   - `idx + ".preamble"` — leaf `".preamble"` is a string literal
    ///   - `"[" + idx + "]"` — leaves `"["` and `"]"` are literals
    ///   - `"<h2>" + head + "</h2>"` — multiple literal leaves
    ///
    /// Integer chains like `i + 1`, `count + offset`, or chains where
    /// every leaf is a Variable / Call / Index / FieldAccess are
    /// rejected. The leaves COULD be string-typed at runtime, but
    /// without explicit type information we cannot know — and
    /// rewriting an integer Add into `string_concat_transient` (whose
    /// signature is `(string, string) -> string`) produces a
    /// typecheck failure.
    ///
    /// False negatives (provably string but predicate says no) are
    /// fine: those concats just stay on the main heap, same as
    /// pre-Step-3.5 behavior. False positives (predicate says yes but
    /// chain is integer) would be CORRECTNESS bugs producing SEM001 —
    /// must be impossible.
    fn is_provably_string_concat_chain(expr: &HirExpression) -> bool {
        if !Self::is_string_concat_chain(expr) {
            return false;
        }
        Self::chain_contains_string_literal_leaf(expr)
    }

    /// Walk a `BinaryOp::Add` chain's leaves looking for a string
    /// literal. Returns true if any leaf is a `Literal(String(_))`.
    /// Non-chain expressions are inspected as a single leaf.
    fn chain_contains_string_literal_leaf(expr: &HirExpression) -> bool {
        match expr {
            HirExpression::BinaryOp {
                left,
                op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                right,
                ..
            } => {
                Self::chain_contains_string_literal_leaf(left)
                    || Self::chain_contains_string_literal_leaf(right)
            }
            HirExpression::Literal {
                value: Value::String(_),
                ..
            } => true,
            _ => false,
        }
    }

    /// Left-fold a `BinaryOp::Add` chain into a sequence of
    /// `Call { function: "string_concat_transient" }` expressions.
    ///
    /// Input: `((a + b) + c) + d` (left-folded `BinaryOp::Add` shape)
    /// Output: `concat(concat(concat(a, b), c), d)` (left-folded Calls)
    ///
    /// Non-chain inputs are returned unchanged.
    fn fold_concat_chain_to_transient_calls(expr: HirExpression) -> HirExpression {
        // Only fold a chain whose every spine `+` is a string concatenation;
        // `i + 10 + " items"` must keep `i + 10` as integer addition.
        if !Self::chain_decomposes_safely(&expr) {
            return expr;
        }
        Self::fold_concat_chain_nodes(expr)
    }

    fn fold_concat_chain_nodes(expr: HirExpression) -> HirExpression {
        match expr {
            HirExpression::BinaryOp {
                left,
                op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                right,
                location,
            } => {
                let folded_left = Self::fold_concat_chain_nodes(*left);
                let folded_right = *right;
                HirExpression::Call {
                    function: "string_concat_transient".to_string(),
                    arguments: vec![folded_left, folded_right],
                    location,
                }
            }
            other => other,
        }
    }

    /// A void-typed sentinel expression used to satisfy
    /// `mem::replace`'s "need an owned T" requirement when rewriting
    /// in-place. Never reaches the typechecker — the caller immediately
    /// overwrites it with the rewrite output.
    fn placeholder_void_expression() -> HirExpression {
        HirExpression::Literal {
            value: Value::String(String::new()),
            location: SourceLocation::default(),
        }
    }

    /// Build a `name.setFlags(flags)` method call statement.
    /// Emitted after a list variable declaration when the type has a non-Default behavior.
    fn make_set_behavior_stmt(
        &self,
        name: &str,
        behavior: ListBehavior,
        loc: SourceLocation,
    ) -> HirStatement {
        let flags = behavior.to_flags();
        HirStatement::Expression {
            expression: HirExpression::MethodCall {
                argument_labels: Vec::new(),
                receiver: Box::new(HirExpression::Variable {
                    name: name.to_string(),
                    location: loc.clone(),
                }),
                method: "setFlags".to_string(),
                arguments: vec![HirExpression::Literal {
                    value: Value::Integer(flags as i64),
                    location: loc.clone(),
                }],
                location: loc.clone(),
            },
            location: loc,
        }
    }
}

impl Default for HirBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl HirBuilder {
    /// The local a test's function returns: `""` when the test passes, the
    /// reason it failed otherwise (testing.md "Test Output Format", TST-06).
    const TEST_FAIL: &'static str = "__test_fail";

    fn test_variable(name: &str, loc: &SourceLocation) -> HirExpression {
        HirExpression::Variable {
            name: name.to_string(),
            location: loc.clone(),
        }
    }

    fn test_assign(name: &str, value: HirExpression, loc: &SourceLocation) -> HirStatement {
        HirStatement::Assignment {
            target: HirLValue::Variable {
                name: name.to_string(),
                location: loc.clone(),
            },
            value,
            location: loc.clone(),
        }
    }

    fn test_declare(
        name: &str,
        var_type: HirType,
        value: Value,
        loc: &SourceLocation,
    ) -> HirStatement {
        HirStatement::VariableDeclaration {
            name: name.to_string(),
            var_type,
            initializer: Some(HirExpression::Literal {
                value,
                location: loc.clone(),
            }),
            is_mutable: true,
            location: loc.clone(),
        }
    }

    fn test_text(text: &str, loc: &SourceLocation) -> HirExpression {
        HirExpression::Literal {
            value: Value::String(text.to_string()),
            location: loc.clone(),
        }
    }

    /// `parts[0] + parts[1] + ...` (string concatenation).
    fn test_concat(parts: Vec<HirExpression>, loc: &SourceLocation) -> HirExpression {
        let mut parts = parts.into_iter();
        let first = parts.next().unwrap_or_else(|| Self::test_text("", loc));
        parts.fold(first, |acc, part| HirExpression::BinaryOp {
            left: Box::new(acc),
            op: HirBinaryOp::Add,
            right: Box::new(part),
            location: loc.clone(),
        })
    }

    fn test_call(
        function: &str,
        arguments: Vec<HirExpression>,
        loc: &SourceLocation,
    ) -> HirExpression {
        HirExpression::Call {
            function: function.to_string(),
            arguments,
            location: loc.clone(),
        }
    }

    fn test_not(operand: HirExpression, loc: &SourceLocation) -> HirExpression {
        HirExpression::UnaryOp {
            op: HirUnaryOp::Not,
            operand: Box::new(operand),
            location: loc.clone(),
        }
    }

    fn test_if(
        condition: HirExpression,
        statements: Vec<HirStatement>,
        loc: &SourceLocation,
    ) -> HirStatement {
        HirStatement::If {
            condition,
            then_branch: HirBlock {
                statements,
                location: loc.clone(),
            },
            else_branch: None,
            location: loc.clone(),
        }
    }

    /// `error "<message>"`: how a failure the test did not expect is shown.
    fn unexpected_error_text(loc: &SourceLocation) -> HirExpression {
        Self::test_concat(
            vec![
                Self::test_text("error \"", loc),
                Self::test_call("__err_message", Vec::new(), loc),
                Self::test_text("\"", loc),
            ],
            loc,
        )
    }

    /// The `error("message")` an expected-failure test or assert compares
    /// with: its message, or `None` when the expected side is a value.
    fn expected_error_message<'e>(
        expected: &'e Expression,
        what: &str,
        hint: &str,
        loc: &SourceLocation,
    ) -> Result<Option<&'e Expression>, CompilerError> {
        let Expression::Call(name, arguments) = expected else {
            return Ok(None);
        };
        if name != "error" {
            return Ok(None);
        }
        let [message] = arguments.as_slice() else {
            return Err(CompilerError::semantic_error_with_code(
                format!("error(...) in {what} expects exactly one message"),
                Some(hint.to_string()),
                Some(loc.clone()),
                "SEM002",
            ));
        };
        Ok(Some(message))
    }

    /// Run `tested` in an error region and set `fail` to why it did not
    /// fail with `expected_message`, prefixed by `prefix`:
    ///
    /// ```text
    /// boolean <raised> = false
    /// string <message> = ""
    /// __err_region_begin()
    /// tested
    /// __err_region_end()
    /// if __err_take():
    ///     <raised> = true
    ///     <message> = __err_message()
    /// string <expected> = expected_message
    /// if not <raised>:
    ///     fail = prefix + "expected error \"" + <expected> + "\", got no error"
    /// if <raised> and <message> != <expected>:
    ///     fail = prefix + "expected error \"" + <expected> + "\", got error \"" + <message> + "\""
    /// ```
    fn build_expected_error_check(
        &mut self,
        tested: &Expression,
        expected_message: &Expression,
        prefix: &str,
        loc: &SourceLocation,
    ) -> Result<Vec<HirStatement>, CompilerError> {
        let id = self.error_handler_counter;
        self.error_handler_counter += 1;
        let raised = format!("__test_raised_{id}");
        let message = format!("__test_message_{id}");
        let expected = format!("__test_expected_{id}");
        let tested = self.build_expression(tested)?;
        let expected_message = self.build_expression(expected_message)?;
        let handler = HirBlock {
            statements: vec![
                Self::test_assign(
                    &raised,
                    HirExpression::Literal {
                        value: Value::Boolean(true),
                        location: loc.clone(),
                    },
                    loc,
                ),
                Self::test_assign(
                    &message,
                    Self::test_call("__err_message", Vec::new(), loc),
                    loc,
                ),
            ],
            location: loc.clone(),
        };
        let wanted = |rest: Vec<HirExpression>| {
            let mut parts = vec![
                Self::test_text(&format!("{prefix}expected error \""), loc),
                Self::test_variable(&expected, loc),
            ];
            parts.extend(rest);
            Self::test_concat(parts, loc)
        };
        Ok(vec![
            Self::test_declare(&raised, HirType::Boolean, Value::Boolean(false), loc),
            Self::test_declare(&message, HirType::String, Value::String(String::new()), loc),
            Self::error_runtime_call("__err_region_begin", Vec::new(), loc),
            HirStatement::Expression {
                expression: tested,
                location: loc.clone(),
            },
            Self::error_runtime_call("__err_region_end", Vec::new(), loc),
            Self::error_handler_if(handler, loc),
            HirStatement::VariableDeclaration {
                name: expected.clone(),
                var_type: HirType::String,
                initializer: Some(expected_message),
                is_mutable: false,
                location: loc.clone(),
            },
            Self::test_if(
                Self::test_not(Self::test_variable(&raised, loc), loc),
                vec![Self::test_assign(
                    Self::TEST_FAIL,
                    wanted(vec![Self::test_text("\", got no error", loc)]),
                    loc,
                )],
                loc,
            ),
            Self::test_if(
                HirExpression::BinaryOp {
                    left: Box::new(Self::test_variable(&raised, loc)),
                    op: HirBinaryOp::And,
                    right: Box::new(HirExpression::BinaryOp {
                        left: Box::new(Self::test_variable(&message, loc)),
                        op: HirBinaryOp::NotEqual,
                        right: Box::new(Self::test_variable(&expected, loc)),
                        location: loc.clone(),
                    }),
                    location: loc.clone(),
                },
                vec![Self::test_assign(
                    Self::TEST_FAIL,
                    wanted(vec![
                        Self::test_text("\", got error \"", loc),
                        Self::test_variable(&message, loc),
                        Self::test_text("\"", loc),
                    ]),
                    loc,
                )],
                loc,
            ),
        ])
    }

    /// Build the body of an `expr == expected` test (testing.md). The
    /// test's function returns `""` when it passes and the reason it failed
    /// otherwise (TST-06):
    ///
    /// ```text
    /// string __test_fail = ""
    /// __err_region_begin()
    /// if not __test_equal(expr == expected)
    ///     __test_fail = __test_detail()      // "expected 16, got 8"
    /// __err_region_end()
    /// if __err_take():
    ///     __test_fail = "error \"" + __err_message() + "\""
    /// return __test_fail
    /// ```
    ///
    /// For `expr == error("message")` the test passes when `expr` raises an
    /// error with exactly that message (`build_expected_error_check`).
    fn build_expression_test_body(
        &mut self,
        test_expression: &Expression,
        expected_value: &Expression,
        loc: SourceLocation,
    ) -> Result<HirBlock, CompilerError> {
        // A one-line test is not a statement, so an expression node without
        // a span of its own (a call) takes the test's line as its location.
        let outer = self.statement_location.replace(loc.clone());
        let body = self.build_expression_test_body_inner(test_expression, expected_value, loc);
        self.statement_location = outer;
        body
    }

    fn build_expression_test_body_inner(
        &mut self,
        test_expression: &Expression,
        expected_value: &Expression,
        loc: SourceLocation,
    ) -> Result<HirBlock, CompilerError> {
        let mut statements = vec![Self::test_declare(
            Self::TEST_FAIL,
            HirType::String,
            Value::String(String::new()),
            &loc,
        )];

        if let Some(message) = Self::expected_error_message(
            expected_value,
            "a test",
            "Write `expr == error(\"message\")`",
            &loc,
        )? {
            statements.extend(self.build_expected_error_check(
                test_expression,
                message,
                "",
                &loc,
            )?);
            statements.push(HirStatement::Return {
                value: Some(Self::test_variable(Self::TEST_FAIL, &loc)),
                location: loc.clone(),
            });
            return Ok(HirBlock {
                statements,
                location: loc,
            });
        }

        let lhs = self.build_expression(test_expression)?;
        let rhs = self.build_expression(expected_value)?;
        statements.push(Self::error_runtime_call(
            "__err_region_begin",
            Vec::new(),
            &loc,
        ));
        statements.push(Self::test_if(
            Self::test_not(
                Self::test_call(
                    crate::ast::TEST_EQUAL,
                    vec![HirExpression::BinaryOp {
                        left: Box::new(lhs),
                        op: HirBinaryOp::Equal,
                        right: Box::new(rhs),
                        location: loc.clone(),
                    }],
                    &loc,
                ),
                &loc,
            ),
            vec![Self::test_assign(
                Self::TEST_FAIL,
                Self::test_call(crate::ast::TEST_DETAIL, Vec::new(), &loc),
                &loc,
            )],
            &loc,
        ));
        let handler = HirBlock {
            statements: vec![Self::test_assign(
                Self::TEST_FAIL,
                Self::unexpected_error_text(&loc),
                &loc,
            )],
            location: loc.clone(),
        };
        Ok(Self::finish_test_body(
            &mut statements,
            handler,
            Self::test_variable(Self::TEST_FAIL, &loc),
            &loc,
        ))
    }

    /// The message an `assert` line that does not hold raises inside its
    /// test: the test's error region catches it and the test fails with
    /// the reason the assert set in `__test_fail`.
    const ASSERT_FAILED_MESSAGE: &'static str = "assert failed";

    /// Lower `assert condition` in a test body (testing.md, TST-02 / TST-10):
    /// a false condition sets `__test_fail` to `assert <condition>` (plus
    /// `: expected X, got Y` for a `==` comparison) and raises inside the
    /// test's error region, so the rest of the body does not run and the
    /// test fails. `assert expression == error("m")` holds when the
    /// expression fails with exactly that message.
    fn build_assert(
        &mut self,
        condition: &Expression,
        text: &str,
        loc: &SourceLocation,
    ) -> Result<Vec<HirStatement>, CompilerError> {
        let raise = || {
            Self::error_runtime_call(
                "__err_raise",
                vec![Self::test_text(Self::ASSERT_FAILED_MESSAGE, loc)],
                loc,
            )
        };
        let prefix = format!("assert {text}");

        if let Expression::Binary(tested, crate::ast::BinaryOperator::Equal, expected, ..) =
            condition
        {
            if let Some(message) = Self::expected_error_message(
                expected,
                "an assert",
                "Write `assert expression == error(\"message\")`",
                loc,
            )? {
                let mut statements =
                    self.build_expected_error_check(tested, message, &format!("{prefix}: "), loc)?;
                statements.push(Self::test_if(
                    HirExpression::BinaryOp {
                        left: Box::new(Self::test_variable(Self::TEST_FAIL, loc)),
                        op: HirBinaryOp::NotEqual,
                        right: Box::new(Self::test_text("", loc)),
                        location: loc.clone(),
                    },
                    vec![raise()],
                    loc,
                ));
                return Ok(statements);
            }
            let lhs = self.build_expression(tested)?;
            let rhs = self.build_expression(expected)?;
            return Ok(vec![Self::test_if(
                Self::test_not(
                    Self::test_call(
                        crate::ast::ASSERT_EQUAL,
                        vec![HirExpression::BinaryOp {
                            left: Box::new(lhs),
                            op: HirBinaryOp::Equal,
                            right: Box::new(rhs),
                            location: loc.clone(),
                        }],
                        loc,
                    ),
                    loc,
                ),
                vec![
                    Self::test_assign(
                        Self::TEST_FAIL,
                        Self::test_concat(
                            vec![
                                Self::test_text(&format!("{prefix}: "), loc),
                                Self::test_call(crate::ast::TEST_DETAIL, Vec::new(), loc),
                            ],
                            loc,
                        ),
                        loc,
                    ),
                    raise(),
                ],
                loc,
            )]);
        }
        let holds = self.build_expression(condition)?;
        Ok(vec![Self::test_if(
            Self::test_not(holds, loc),
            vec![
                Self::test_assign(Self::TEST_FAIL, Self::test_text(&prefix, loc), loc),
                raise(),
            ],
            loc,
        )])
    }

    /// The body of a body-form test: its statements inside the test's error
    /// region. An `assert` that does not hold sets `__test_fail` and raises;
    /// any other failure reaches the handler with `__test_fail` still empty
    /// and is shown as `error "<message>"`. Reaching the end passes.
    fn build_body_test(
        &mut self,
        statements: &[Statement],
        loc: SourceLocation,
    ) -> Result<HirBlock, CompilerError> {
        let outer = self.in_test_body;
        self.in_test_body = true;
        let body = self.build_block(statements);
        self.in_test_body = outer;
        let body = body?;
        let mut lowered = vec![
            Self::test_declare(
                Self::TEST_FAIL,
                HirType::String,
                Value::String(String::new()),
                &loc,
            ),
            Self::error_runtime_call("__err_region_begin", Vec::new(), &loc),
        ];
        lowered.extend(body.statements);
        let handler = HirBlock {
            statements: vec![Self::test_if(
                HirExpression::BinaryOp {
                    left: Box::new(Self::test_variable(Self::TEST_FAIL, &loc)),
                    op: HirBinaryOp::Equal,
                    right: Box::new(Self::test_text("", &loc)),
                    location: loc.clone(),
                },
                vec![Self::test_assign(
                    Self::TEST_FAIL,
                    Self::unexpected_error_text(&loc),
                    &loc,
                )],
                &loc,
            )],
            location: loc.clone(),
        };
        Ok(Self::finish_test_body(
            &mut lowered,
            handler,
            Self::test_variable(Self::TEST_FAIL, &loc),
            &loc,
        ))
    }

    /// Close a test's error region, run `handler` when an error reached it
    /// and return `result`.
    fn finish_test_body(
        statements: &mut Vec<HirStatement>,
        handler: HirBlock,
        result: HirExpression,
        loc: &SourceLocation,
    ) -> HirBlock {
        statements.push(Self::error_runtime_call(
            "__err_region_end",
            Vec::new(),
            loc,
        ));
        statements.push(Self::error_handler_if(handler, loc));
        statements.push(HirStatement::Return {
            value: Some(result),
            location: loc.clone(),
        });
        HirBlock {
            statements: std::mem::take(statements),
            location: loc.clone(),
        }
    }
}

/// The fields a constructor body has set at a point, or `Ends` when every
/// path to the point has left the constructor (`return`, `error(...)`).
enum FieldsSet<'f> {
    Set(HashSet<&'f str>),
    Ends,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{FrameworkAttribute, Program};

    #[test]
    fn plugin_defaults_may_be_calls_without_arguments() {
        // frame.locale: a left-out tag is the active locale (gap LOC-17).
        match HirBuilder::plugin_default_expression("locale.current()") {
            Some(Expression::NamespaceCall {
                namespace,
                function,
                arguments,
                ..
            }) => {
                assert_eq!(namespace, "locale");
                assert_eq!(function, "current");
                assert!(arguments.is_empty());
            }
            other => panic!("expected a namespace call, got {other:?}"),
        }
        assert!(matches!(
            HirBuilder::plugin_default_expression("now()"),
            Some(Expression::Call(name, args)) if name == "now" && args.is_empty()
        ));
        assert!(matches!(
            HirBuilder::plugin_default_expression("{}"),
            Some(Expression::ObjectLiteral { fields, .. }) if fields.is_empty()
        ));
        assert!(matches!(
            HirBuilder::plugin_default_expression("\"x()\""),
            Some(Expression::Literal(Value::String(s))) if s == "x()"
        ));
        assert!(HirBuilder::plugin_default_expression("").is_none());
    }

    fn empty_program_with(stmt: Statement) -> Program {
        Program {
            statements: vec![stmt],
            functions: vec![],
            classes: vec![],
            imports: vec![],
            plugins: vec![],
            start_function: None,
            tests: vec![],
            state: None,
            watch_blocks: Vec::new(),
            screen_blocks: Vec::new(),
            externals: Vec::new(),
            capabilities: Vec::new(),
            source_block: None,
            location: None,
        }
    }

    fn framework_block(name: &str) -> Statement {
        Statement::FrameworkBlock {
            name: name.to_string(),
            content: String::new(),
            attributes: Vec::<FrameworkAttribute>::new(),
            location: None,
            body_location: None,
        }
    }

    /// PLUGIN-DISCOVERY-TARGET-BLOCK (dashboard fp 590e61575e58).
    /// `target:\n\tframe.server` used to compile silently to a WASM
    /// with zero plugin expansion. 0.33.80 made it a hard error;
    /// 0.33.84 improved the error message from the generic "declare
    /// the owning plugin" wording to a targeted "you meant plugins:".
    #[test]
    fn framework_block_named_target_gets_plugins_alias_hint() {
        let mut builder = HirBuilder::new();
        let program = empty_program_with(framework_block("target"));
        let err = builder
            .build_hir(program)
            .expect_err("unknown block must be a hard error");
        let msg = err.to_string();
        assert!(
            msg.contains("'target:' is not a Clean Language block header"),
            "expected alias-specific message, got: {msg}"
        );
        assert!(
            msg.contains("libraries:"),
            "expected the corrected form to be named in the message, got: {msg}"
        );
    }

    /// plugin-contract.md §4.5 / type-system.md §10 "Plugin Generic
    /// Shorthand": `Name<Arg>` for a plugin type with an `instance_class`
    /// template lowers to the concrete class the template names.
    #[test]
    fn plugin_generic_shorthand_lowers_to_instance_class() {
        let mut table = std::collections::HashMap::new();
        table.insert("PagedResult".to_string(), "PagedResult_{T}".to_string());
        let mut builder = HirBuilder::new().with_generic_instance_classes(table);
        let shorthand = Type::Generic(
            Box::new(Type::Object("PagedResult".to_string())),
            vec![Type::Object("Item".to_string())],
        );
        match builder.build_type(&shorthand).expect("lowers") {
            HirType::Named { name, .. } => assert_eq!(name, "PagedResult_Item"),
            other => panic!("expected the instance class, got {other:?}"),
        }
        // A generic type whose base declares no template is left alone.
        let other = Type::Generic(
            Box::new(Type::Object("Box".to_string())),
            vec![Type::Object("Item".to_string())],
        );
        assert!(!matches!(
            builder.build_type(&other).expect("lowers"),
            HirType::Named { .. }
        ));
        // Two type arguments never match the single-placeholder template.
        let two_args = Type::Generic(
            Box::new(Type::Object("PagedResult".to_string())),
            vec![Type::Object("A".to_string()), Type::Object("B".to_string())],
        );
        assert!(!matches!(
            builder.build_type(&two_args).expect("lowers"),
            HirType::Named { .. }
        ));
    }

    #[test]
    fn framework_block_unknown_name_gets_generic_hint() {
        let mut builder = HirBuilder::new();
        let program = empty_program_with(framework_block("canvasScene"));
        let err = builder
            .build_hir(program)
            .expect_err("unknown block must be a hard error");
        let msg = err.to_string();
        // Updated: convergence decision 2.2 — the message names `libraries:`.
        assert!(
            msg.contains("No library handles block 'canvasScene:'"),
            "expected generic message for non-alias block, got: {msg}"
        );
    }

    // ========================================================================
    // String-accumulator shape predicates
    //
    // These tests pin the invariants of the five HIR-level rewrite passes
    // documented at the top of this file. A failure here means the
    // shape-detection has drifted and one of the SSR rewrites is either
    // over-firing (semantic bug) or under-firing (perf regression).
    // ========================================================================

    fn loc() -> SourceLocation {
        SourceLocation::default()
    }

    fn lit_str(s: &str) -> HirExpression {
        HirExpression::Literal {
            value: Value::String(s.to_string()),
            location: loc(),
        }
    }

    fn lit_int(n: i64) -> HirExpression {
        HirExpression::Literal {
            value: Value::Integer(n),
            location: loc(),
        }
    }

    fn var(name: &str) -> HirExpression {
        HirExpression::Variable {
            name: name.to_string(),
            location: loc(),
        }
    }

    fn add(left: HirExpression, right: HirExpression) -> HirExpression {
        HirExpression::BinaryOp {
            left: Box::new(left),
            op: HirBinaryOp::Add,
            right: Box::new(right),
            location: loc(),
        }
    }

    fn concat(left: HirExpression, right: HirExpression) -> HirExpression {
        HirExpression::BinaryOp {
            left: Box::new(left),
            op: HirBinaryOp::StringConcat,
            right: Box::new(right),
            location: loc(),
        }
    }

    fn string_decl(name: &str, init: &str) -> HirStatement {
        HirStatement::VariableDeclaration {
            name: name.to_string(),
            var_type: HirType::String,
            initializer: Some(lit_str(init)),
            is_mutable: true,
            location: loc(),
        }
    }

    // ---- accumulator_decl_name --------------------------------------------

    #[test]
    fn accumulator_decl_name_matches_empty_string_init() {
        let stmt = string_decl("acc", "");
        assert_eq!(
            HirBuilder::accumulator_decl_name(&stmt).as_deref(),
            Some("acc")
        );
    }

    /// Non-empty initializers are accepted (relaxation from
    /// `CODEGEN-STRING-ACCUM-NON-EMPTY-INIT-LEAK`, fingerprint 6fca1073d4bd);
    /// pass 2's seed_append handles the leading literal.
    #[test]
    fn accumulator_decl_name_matches_non_empty_string_init() {
        let stmt = string_decl("result", "[");
        assert_eq!(
            HirBuilder::accumulator_decl_name(&stmt).as_deref(),
            Some("result")
        );
    }

    #[test]
    fn accumulator_decl_name_rejects_non_string_type() {
        let stmt = HirStatement::VariableDeclaration {
            name: "n".to_string(),
            var_type: HirType::Integer,
            initializer: Some(lit_int(0)),
            is_mutable: true,
            location: loc(),
        };
        assert!(HirBuilder::accumulator_decl_name(&stmt).is_none());
    }

    #[test]
    fn accumulator_decl_name_rejects_non_literal_initializer() {
        let stmt = HirStatement::VariableDeclaration {
            name: "s".to_string(),
            var_type: HirType::String,
            initializer: Some(HirExpression::Call {
                function: "foo".to_string(),
                arguments: vec![],
                location: loc(),
            }),
            is_mutable: true,
            location: loc(),
        };
        assert!(HirBuilder::accumulator_decl_name(&stmt).is_none());
    }

    #[test]
    fn accumulator_decl_name_rejects_missing_initializer() {
        let stmt = HirStatement::VariableDeclaration {
            name: "s".to_string(),
            var_type: HirType::String,
            initializer: None,
            is_mutable: true,
            location: loc(),
        };
        assert!(HirBuilder::accumulator_decl_name(&stmt).is_none());
    }

    // ---- is_string_concat_chain --------------------------------------------

    #[test]
    fn is_string_concat_chain_accepts_plus_and_string_concat_variants() {
        assert!(HirBuilder::is_string_concat_chain(&add(
            lit_str("a"),
            lit_str("b")
        )));
        assert!(HirBuilder::is_string_concat_chain(&concat(
            lit_str("a"),
            lit_str("b")
        )));
    }

    #[test]
    fn is_string_concat_chain_rejects_non_chain_leaves() {
        assert!(!HirBuilder::is_string_concat_chain(&lit_str("hello")));
        assert!(!HirBuilder::is_string_concat_chain(&var("x")));
    }

    // ---- chain_contains_string_literal_leaf --------------------------------

    /// The literal-leaf gate is the *safety* invariant that keeps the
    /// return-concat rewrite from rewriting an integer addition chain
    /// (which would produce SEM001 type errors downstream).
    #[test]
    fn chain_contains_string_literal_leaf_finds_deep_leaf() {
        // (((var + var) + "x") + var) — literal buried at depth 2.
        let chain = add(add(add(var("a"), var("b")), lit_str("x")), var("c"));
        assert!(HirBuilder::chain_contains_string_literal_leaf(&chain));
    }

    #[test]
    fn chain_contains_string_literal_leaf_rejects_all_variable_chain() {
        let chain = add(add(var("a"), var("b")), var("c"));
        assert!(!HirBuilder::chain_contains_string_literal_leaf(&chain));
    }

    // ---- count_chain_operands ----------------------------------------------

    #[test]
    fn count_chain_operands_counts_left_folded_chain() {
        // ((a + b) + c) + d  →  4 operands
        let chain = add(add(add(var("a"), var("b")), var("c")), var("d"));
        assert_eq!(HirBuilder::count_chain_operands(&chain), 4);
    }

    #[test]
    fn count_chain_operands_counts_single_leaf_as_one() {
        assert_eq!(HirBuilder::count_chain_operands(&var("a")), 1);
        assert_eq!(HirBuilder::count_chain_operands(&lit_str("hi")), 1);
    }

    // ---- flatten_concat_chain_fragments ------------------------------------

    #[test]
    fn flatten_concat_chain_fragments_preserves_source_order() {
        // ((a + b) + c) + d  →  [a, b, c, d]
        let chain = add(add(add(var("a"), var("b")), var("c")), var("d"));
        let frags = HirBuilder::flatten_concat_chain_fragments(chain);
        let names: Vec<&str> = frags
            .iter()
            .map(|f| match f {
                HirExpression::Variable { name, .. } => name.as_str(),
                _ => panic!("expected variable leaf"),
            })
            .collect();
        assert_eq!(names, vec!["a", "b", "c", "d"]);
    }

    #[test]
    fn flatten_concat_chain_fragments_of_leaf_is_single_element() {
        let frags = HirBuilder::flatten_concat_chain_fragments(var("only"));
        assert_eq!(frags.len(), 1);
    }

    // ---- should_rewrite_return_chain ---------------------------------------

    /// Composite gate: pass 4 fires iff the return expression is a
    /// concat chain, has a string-literal leaf, AND has ≥ 3 operands.
    /// At length 2 the naive `string.concat` path is already optimal;
    /// rewriting would pessimize.
    #[test]
    fn should_rewrite_return_chain_fires_at_three_operands_with_literal() {
        let expr = add(add(lit_str("a"), var("b")), var("c"));
        assert!(HirBuilder::should_rewrite_return_chain(&expr));
    }

    #[test]
    fn should_rewrite_return_chain_declines_at_two_operands() {
        let expr = add(lit_str("a"), var("b"));
        assert!(!HirBuilder::should_rewrite_return_chain(&expr));
    }

    #[test]
    fn should_rewrite_return_chain_declines_without_string_literal_leaf() {
        // Three operands, but no literal leaf — could be integer chain.
        let expr = add(add(var("a"), var("b")), var("c"));
        assert!(!HirBuilder::should_rewrite_return_chain(&expr));
    }

    #[test]
    fn should_rewrite_return_chain_declines_bare_leaf() {
        assert!(!HirBuilder::should_rewrite_return_chain(&lit_str("hi")));
    }

    // ---- stmt_is_chained_self_append ---------------------------------------

    /// Pass 3's window scanner: `acc = acc + ...` is a chained self-append.
    #[test]
    fn stmt_is_chained_self_append_matches_acc_plus_expr() {
        let stmt = HirStatement::Assignment {
            target: HirLValue::Variable {
                name: "acc".to_string(),
                location: loc(),
            },
            value: add(var("acc"), lit_str("x")),
            location: loc(),
        };
        assert!(HirBuilder::stmt_is_chained_self_append(&stmt, "acc"));
    }

    #[test]
    fn stmt_is_chained_self_append_rejects_assignment_to_other_variable() {
        let stmt = HirStatement::Assignment {
            target: HirLValue::Variable {
                name: "other".to_string(),
                location: loc(),
            },
            value: add(var("acc"), lit_str("x")),
            location: loc(),
        };
        assert!(!HirBuilder::stmt_is_chained_self_append(&stmt, "acc"));
    }

    #[test]
    fn stmt_is_chained_self_append_rejects_non_self_rhs() {
        // `acc = "other" + ...` — RHS doesn't start with `acc`.
        let stmt = HirStatement::Assignment {
            target: HirLValue::Variable {
                name: "acc".to_string(),
                location: loc(),
            },
            value: add(lit_str("other"), lit_str("x")),
            location: loc(),
        };
        assert!(!HirBuilder::stmt_is_chained_self_append(&stmt, "acc"));
    }
    // ---- chain_decomposes_safely / header and RHS guards (#48) -------------

    #[test]
    fn chain_decomposes_safely_declines_integer_sum_on_the_spine() {
        // (i + 10) + " items": the spine's inner `+` is integer addition.
        let expr = add(add(var("i"), lit_int(10)), lit_str(" items"));
        assert!(!HirBuilder::chain_decomposes_safely(&expr));
    }

    #[test]
    fn chain_decomposes_safely_declines_bracketed_integer_sum() {
        // ("Sum: " + (a + b)) + "!": (a + b) is a right operand without a literal.
        let expr = add(add(lit_str("Sum: "), add(var("a"), var("b"))), lit_str("!"));
        assert!(!HirBuilder::chain_decomposes_safely(&expr));
        assert!(!HirBuilder::should_rewrite_return_chain(&expr));
    }

    #[test]
    fn chain_decomposes_safely_accepts_literal_led_chain() {
        let expr = add(add(lit_str("<b>"), var("x")), lit_str("</b>"));
        assert!(HirBuilder::chain_decomposes_safely(&expr));
    }

    #[test]
    fn flatten_keeps_bracketed_right_operand_whole() {
        let expr = add(add(lit_str("a"), add(lit_str("b"), var("c"))), lit_str("d"));
        let frags = HirBuilder::flatten_concat_chain_fragments(expr);
        assert_eq!(frags.len(), 3);
    }

    #[test]
    fn self_append_whose_rhs_reads_acc_is_not_chained() {
        let stmt = HirStatement::Assignment {
            target: HirLValue::Variable {
                name: "s".to_string(),
                location: loc(),
            },
            value: add(add(var("s"), lit_str("-")), var("s")),
            location: loc(),
        };
        assert!(!HirBuilder::stmt_is_chained_self_append(&stmt, "s"));
    }

    #[test]
    fn loop_whose_condition_reads_acc_is_not_an_accumulator_loop() {
        let body = HirBlock {
            statements: vec![HirStatement::Assignment {
                target: HirLValue::Variable {
                    name: "acc".to_string(),
                    location: loc(),
                },
                value: add(var("acc"), lit_str("x")),
                location: loc(),
            }],
            location: loc(),
        };
        let stmt = HirStatement::While {
            condition: var("acc"),
            body,
            location: loc(),
        };
        assert!(!HirBuilder::stmt_is_accumulator_loop(&stmt, "acc"));
    }
}
