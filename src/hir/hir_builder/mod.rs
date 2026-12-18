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
use crate::ast::{Constructor, Expression, ListBehavior, Parameter, Program, Type, Value};
use crate::error::CompilerError;
use crate::hir::*;
use std::collections::{HashMap, HashSet};

mod calls;
mod constants;
mod constructors;
mod declarations;
mod errors;
mod expressions;
mod program;
mod state;
mod statements;
mod string_carryover;
mod string_dual;
mod string_loops;
mod string_mem_scope;
mod string_self_append;
mod string_singleshot;
mod string_transient;
mod test_blocks;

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
    use crate::ast::{FrameworkAttribute, Program, Statement};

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
        // A generic type whose base declares no template names no class:
        // it keeps its written form, which the validator reports as SEM009.
        // Fixed: was expecting an inferred type; grammar.ebnf ("Angle
        // brackets belong to the built-in containers only") makes it an
        // undefined type (#227).
        let other = Type::Generic(
            Box::new(Type::Object("Box".to_string())),
            vec![Type::Object("Item".to_string())],
        );
        match builder.build_type(&other).expect("lowers") {
            HirType::Named { name, .. } => assert_eq!(name, other.to_string()),
            other => panic!("expected an unknown named type, got {other:?}"),
        }
        // Two type arguments never match the single-placeholder template.
        let two_args = Type::Generic(
            Box::new(Type::Object("PagedResult".to_string())),
            vec![Type::Object("A".to_string()), Type::Object("B".to_string())],
        );
        match builder.build_type(&two_args).expect("lowers") {
            HirType::Named { name, .. } => assert_eq!(name, two_args.to_string()),
            other => panic!("expected an unknown named type, got {other:?}"),
        }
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
