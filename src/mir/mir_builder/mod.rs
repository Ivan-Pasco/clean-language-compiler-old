//! MIR Builder - Lowering from TAST to MIR
//!
//! This module implements the transformation from TAST (Typed Abstract Syntax Tree)
//! to MIR (Medium-level Intermediate Representation). The builder converts high-level
//! typed constructs into optimization-friendly SSA form with explicit control flow.

use crate::ast::SourceLocation;
use crate::codegen::const_eval::{try_const_eval_tast, ConstValue};
use crate::error::CompilerError;
use crate::mir::mir_types::{
    AnyTypeTag, BasicBlockId, MirBasicBlock, MirBinaryOp, MirConstant, MirFunction,
    MirFunctionAttributes, MirGlobal, MirInstruction, MirLocal, MirOperand, MirOperation,
    MirParameter, MirProgram, MirTerminator, MirType, MirUnaryOp, ValueId,
};
use crate::resolver::symbol_table::{
    SYM_ASYNC_TASK_BASE, SYM_BUILTIN_LIST_ADD, SYM_BUILTIN_LIST_ADD_BOXED,
    SYM_BUILTIN_LIST_ADD_F64, SYM_BUILTIN_LIST_ADD_I64, SYM_BUILTIN_LIST_ADD_STRING,
    SYM_BUILTIN_LIST_ALLOCATE, SYM_BUILTIN_LIST_PUSH, SYM_BUILTIN_LIST_PUSH_F64,
    SYM_BUILTIN_LIST_SIZE, SYM_BUILTIN_MATH_POW_F64, SYM_BUILTIN_MATH_POW_I32,
    SYM_BUILTIN_MATH_POW_I64, SYM_BUILTIN_MATH_POW_U32, SYM_BUILTIN_MATH_POW_U64,
    SYM_BUILTIN_STRING_CONCAT, SYM_BUILTIN_STRING_CONCAT_TRANSIENT, SYM_CLASS_SERIALIZER_BASE,
    SYM_COMPUTED_GETTER_BASE, SYM_WATCH_HANDLER_BASE,
};
use crate::resolver::SymbolId;
use crate::typechecker::tast::{
    BinaryOperator, ConcreteType, TastBlock, TastClass, TastExpression, TastExpressionKind,
    TastFunction, TastLiteral, TastProgram, TastStatement, UnaryOperator, Visibility,
};
use std::collections::{HashMap, HashSet};
use tracing::{debug, trace, warn};

mod any_methods;
mod async_tasks;
mod command_line;
mod expressions;
mod from_data;
mod functions;
mod helpers;
mod optional;
mod statements;
mod test_results;
mod types;

use helpers::{BranchArm, FatalReport};

/// A condition checked when a function returns: an `ensure` of the function
/// or an `always:` invariant of its class. `message` is the report printed
/// when it is false (11-contracts.md "Error on violation").
#[derive(Debug, Clone)]
pub(super) struct ContractCheck {
    pub(super) condition: TastExpression,
    pub(super) message: String,
}

/// The report of a broken `before` / `after` contract:
/// `Contract violation: before failed at divide:12` (the function and the
/// file line of the condition) and, on the next line, the condition as
/// written (decision 1.10, CON-03).
pub(super) fn contract_violation_message(
    kind: &str,
    owner: &str,
    line: usize,
    condition_text: &str,
) -> String {
    format!("error[RUN005]: Contract violation: {kind} failed at {owner}:{line}\n  Expression: {condition_text}")
}

/// The report of a broken `always:` invariant of a class: `Contract
/// violation: always failed in Account after withdraw` (or `before
/// withdraw` on entry, `after constructor`), then the condition as written
/// (decision 1.10, CON-04).
pub(super) fn invariant_violation_message(
    class_name: &str,
    when: &str,
    method: &str,
    condition_text: &str,
) -> String {
    format!(
        "error[RUN005]: Contract violation: always failed in {class_name} {when} {method}\n  Expression: {condition_text}"
    )
}

/// MIR builder - converts TAST to MIR
#[derive(Debug)]
pub struct MirBuilder {
    /// Current basic block being built
    pub(super) current_block: Option<BasicBlockId>,

    /// String literals pool
    pub(super) string_pool: Vec<String>,

    /// String literal to pool index mapping
    pub(super) string_indices: HashMap<String, usize>,

    /// Symbol table for looking up constructors, methods, etc.
    pub(super) symbol_table: std::sync::Arc<crate::resolver::GlobalSymbolTable>,

    /// All classes in the program for inheritance lookups
    pub(super) all_classes: Vec<TastClass>,

    /// All functions in the program for default parameter lookups
    pub(super) all_functions: Vec<TastFunction>,

    /// State variables with their SymbolIds and types for global variable generation
    /// Maps variable name -> (SymbolId, MirType)
    pub(super) state_variables: HashMap<String, (SymbolId, MirType)>,

    /// The state's `always:` invariants, checked after every change to the
    /// state (decision 3.4).
    pub(super) state_rules: Vec<crate::ast::SourcedCondition<TastExpression>>,

    /// Watch block handlers: state variable name → list of watch function SymbolIds.
    ///
    /// When a state variable is mutated, a call is emitted for every SymbolId registered
    /// under that variable's name.  Watch functions are given synthetic SymbolIds starting
    /// at 2000 to avoid clashing with user-defined symbols (1–999) and the MIR-internal
    /// synthetic builtins (1000–1011).
    pub(super) watch_handlers: HashMap<String, Vec<SymbolId>>,

    /// Where each state variable is declared. The assignment the HIR adds at
    /// the top of `start:` to set a declared starting value carries this
    /// location; it is not a change, so it runs no watch.
    pub(super) state_declaration_locations: HashMap<String, SourceLocation>,

    /// Counter for allocating synthetic SymbolIds for watch handler functions.
    pub(super) next_watch_symbol_id: usize,

    /// Computed property name → (SymbolId, return MirType) mapping.
    ///
    /// Populated during `build()` when computed declarations are lowered into
    /// `__computed_{name}` getter functions.  At variable-read sites, if the
    /// variable name is present in this map, a Call instruction to the getter
    /// function is emitted instead of a GlobalLoad.
    ///
    /// Synthetic SymbolIds for computed getters start at 3000 to avoid
    /// clashing with builtins (1000–1011) and watch handlers (2000+).
    pub(super) computed_properties: HashMap<String, (SymbolId, MirType)>,

    /// Counter for allocating synthetic SymbolIds for computed getter functions.
    pub(super) next_computed_symbol_id: usize,

    /// Maps class name → synthetic SymbolId for its JSON serializer function.
    pub(super) class_json_tree_ids: HashMap<String, SymbolId>,

    /// Maps class name → synthetic SymbolId of `__json_tree_list_ClassName`,
    /// the JSON array builder of a `list<ClassName>`.
    pub(super) class_json_list_ids: HashMap<String, SymbolId>,

    /// Counter for synthetic SymbolIds for class serializer functions (starts at 5000).
    pub(super) next_serializer_symbol_id: usize,

    /// Class name → SymbolId of its `__from_data_ClassName` function
    /// (`ClassName.fromData`, from_data.rs), registered on first use.
    pub(super) from_data_ids: HashMap<String, SymbolId>,

    /// `fromData` functions registered but not yet built.
    pub(super) from_data_pending: Vec<String>,

    /// Runtime class-id assigned to each user class. Written into every
    /// instance's object header at construction, and used by dynamic
    /// dispatch on capability-typed receivers to look up the correct
    /// method implementation via the per-class vtable.
    ///
    /// Numbering starts at 1 (0 is reserved for "unset / not a class
    /// instance") and increments in the order classes are seen by the
    /// MIR builder's Phase 0. See `foundation/docs/Clean Language
    /// Specification.md` §Capabilities.
    pub(super) class_ids: HashMap<SymbolId, u32>,

    /// Counter for the next available runtime class-id.
    pub(super) next_class_id: u32,

    /// Class always: condition expressions to be injected before every return in the
    /// currently-being-built class method.  Set by `build_class` before calling
    /// `build_function_with_class_context` and cleared afterwards.
    pub(super) pending_class_invariants: Vec<ContractCheck>,

    /// The `always:` invariants a public method checks on entry, set by
    /// `build_class` for the method being built.
    pub(super) pending_entry_invariants: Vec<ContractCheck>,

    /// When true, `always:` invariant checks are stripped from the output.
    /// Set via the `--release` CLI flag.  In release mode `pending_class_invariants`
    /// is cleared immediately after being set so no invariant WASM is emitted.
    pub(super) release_mode: bool,

    /// Whether the program has an `onError` region. Without one every
    /// `error(...)` traps on the spot, so the unwinding checks emitted after
    /// calls are removed when the program is built.
    pub(super) uses_error_regions: bool,

    /// `any` values converted to a type no conversion exists for
    /// (`emit_unbox_any`), reported when the program is built.
    pub(super) any_conversion_errors: Vec<CompilerError>,

    /// The name of each capability and the classes conforming to it (from
    /// the type checker's vtable descriptors), for `any` → capability
    /// conversions.
    pub(super) capability_classes: HashMap<SymbolId, (String, Vec<SymbolId>)>,

    /// The `any` → class conversions the program calls
    /// (`MirProgram::instance_conversions`).
    pub(super) instance_conversions:
        std::collections::BTreeMap<String, crate::mir::mir_types::InstanceConversion>,

    /// Task functions of `background` / `later` call sites, built once the
    /// functions that contain them are done (`async_tasks.rs`).
    pub(super) pending_async_tasks: Vec<async_tasks::AsyncTaskSpec>,

    /// Counter for the synthetic SymbolIds of async task functions.
    pub(super) next_async_task_symbol_id: usize,
}

/// Context for building a single function
#[derive(Debug)]
pub(super) struct FunctionBuildContext {
    /// Function being built
    pub(super) function: MirFunction,

    /// Stack of scopes for variable resolution
    pub(super) scope_stack: Vec<HashMap<String, ValueId>>,

    /// Loop context stack for break/continue
    pub(super) loop_stack: Vec<LoopContext>,

    /// Class context for field access (if this is a class method)
    pub(super) class_context: Option<TastClass>,

    /// All classes in the program for inheritance lookups
    pub(super) all_classes: Vec<TastClass>,

    /// All functions in the program for default parameter lookups
    pub(super) all_functions: Vec<TastFunction>,

    /// Pending ensure postcondition expressions collected during statement lowering.
    /// These are evaluated just before every `return` in the function body:
    ///   1. The return value is stored in a `result` local.
    ///   2. Each ensure condition is evaluated (with `result` in scope).
    ///   3. If any condition is false the function traps.
    ///   4. The stored `result` value is returned.
    ///
    /// Only populated in debug / `--contracts` builds; empty in release builds.
    pub(super) ensure_conditions: Vec<ContractCheck>,

    /// `onError` regions being built in this function, innermost last.
    pub(super) error_regions: Vec<ErrorRegion>,

    /// The declared return type: what a returned `any` is converted to.
    pub(super) return_type: ConcreteType,

    /// `later` bindings of this function: the local holding the task's
    /// environment block → the task. Reading the variable awaits the task
    /// (`async_tasks.rs`).
    pub(super) later_bindings: HashMap<ValueId, async_tasks::LaterBinding>,

    /// While the `onError` handler of a `background` call is built into its
    /// task function: where a `return` in the handler goes (the handler
    /// ends, the task finishes; ERR-18, ASY-04).
    pub(super) task_handler_exit: Option<BasicBlockId>,

    /// The two sides of the last `__test_equal` / `__assert_equal`
    /// comparison, as expressions reading the values it computed: the
    /// `__test_detail()` that follows it shows them (TST-06).
    pub(super) test_comparison: Option<(TastExpression, TastExpression)>,
}

/// An `onError` region of the function being built: the protected
/// statements run inside a loop that executes once, so an error check can
/// leave the region with a branch to the loop exit (`exit_block`).
#[derive(Debug, Clone, Copy)]
pub(super) struct ErrorRegion {
    /// Where the region's statements end, normally or by an error.
    pub(super) exit_block: BasicBlockId,
    /// `loop_stack.len()` when the region started: a `break` / `continue`
    /// of a loop entered before the region leaves the region.
    pub(super) loop_depth: usize,
}

/// Loop context for break/continue statements
#[derive(Debug)]
pub(super) struct LoopContext {
    /// Basic block to jump to on continue
    pub(super) continue_block: BasicBlockId,

    /// Basic block to jump to on break
    pub(super) break_block: BasicBlockId,

    /// True if the loop body is wrapped in a per-iteration
    /// `mem_scope_push`/`mem_scope_pop` pair. When set, `break` and
    /// `continue` must emit a matching `mem_scope_pop` BEFORE jumping out
    /// of the body so the per-iteration mark stays paired (otherwise the
    /// jump targets execute with a stale mark and the next iteration's
    /// allocator overlaps the previous frame).
    ///
    /// Default `false`: tracks the conservative no-scope behavior from
    /// `8c25d971` (RUNTIME-CONSECUTIVE-IF-ITERATE-DROPPED) for loops
    /// whose body may escape pointers via outer-scope reference
    /// assignment. See `body_is_iter_scope_safe` for the disqualifiers.
    pub(super) has_iter_scope: bool,
}

impl MirBuilder {
    /// Create a new MIR builder
    pub fn new(symbol_table: std::sync::Arc<crate::resolver::GlobalSymbolTable>) -> Self {
        // Scan symbol table for state variables and store their SymbolIds for global variable generation
        let mut state_variables = HashMap::new();

        let all_symbols: Vec<_> = symbol_table.accessible_symbols();
        for symbol_id in all_symbols {
            if let Some(symbol) = symbol_table.get_symbol(symbol_id) {
                if let crate::resolver::SymbolKind::StateVariable { var_type, .. } = &symbol.kind {
                    let mir_type = match var_type.without_optional() {
                        _ if var_type.is_optional_primitive() => MirType::Any,
                        crate::hir::HirType::Integer => MirType::I64,
                        crate::hir::HirType::Number => MirType::F64,
                        crate::hir::HirType::String => MirType::I32, // String pointer
                        crate::hir::HirType::Boolean => MirType::I32,
                        _ => MirType::I32, // Default to i32 for other types
                    };
                    state_variables.insert(symbol.name.clone(), (symbol_id, mir_type.clone()));
                    tracing::trace!(
                        "Registered state variable '{}' with SymbolId {:?}, type {:?}",
                        symbol.name,
                        symbol_id,
                        mir_type
                    );
                }
            }
        }

        Self {
            current_block: None,
            string_pool: Vec::new(),
            string_indices: HashMap::new(),
            symbol_table,
            all_classes: Vec::new(),
            all_functions: Vec::new(),
            state_variables,
            state_rules: Vec::new(),
            watch_handlers: HashMap::new(),
            state_declaration_locations: HashMap::new(),
            next_watch_symbol_id: SYM_WATCH_HANDLER_BASE,
            computed_properties: HashMap::new(),
            next_computed_symbol_id: SYM_COMPUTED_GETTER_BASE,
            class_json_tree_ids: HashMap::new(),
            class_json_list_ids: HashMap::new(),
            next_serializer_symbol_id: SYM_CLASS_SERIALIZER_BASE,
            from_data_ids: HashMap::new(),
            from_data_pending: Vec::new(),
            class_ids: HashMap::new(),
            next_class_id: 1, // 0 reserved for "unset"
            pending_class_invariants: Vec::new(),
            pending_entry_invariants: Vec::new(),
            release_mode: false,
            uses_error_regions: false,
            any_conversion_errors: Vec::new(),
            capability_classes: HashMap::new(),
            instance_conversions: std::collections::BTreeMap::new(),
            pending_async_tasks: Vec::new(),
            next_async_task_symbol_id: SYM_ASYNC_TASK_BASE,
        }
    }

    /// A class without a `toString()` of its own or of an ancestor converts
    /// to its class name (07-statements.md "Default Class Behavior"). In a
    /// class hierarchy that name is the object's own class, also through a
    /// parent-typed value, so every such class gets a compiler-generated
    /// `toString()` returning its name; a call bound to it dispatches like
    /// any overridden method. `__instance_to_string` (the text of an
    /// instance in `print`, interpolation and collection text) calls the
    /// `toString()` of every class, so classes outside a hierarchy get one
    /// too.
    fn add_default_to_string_methods(&mut self, classes: &mut [TastClass]) {
        let declares = |classes: &[TastClass], id: SymbolId| {
            classes
                .iter()
                .find(|c| c.symbol_id == id)
                .is_some_and(|c| c.methods.iter().any(|m| m.name == "toString"))
        };
        let mut missing = Vec::new();
        for class in classes.iter() {
            let mut current = Some(class.symbol_id);
            let mut inherits = false;
            while let Some(id) = current {
                if declares(classes, id) {
                    inherits = true;
                    break;
                }
                current = classes
                    .iter()
                    .find(|c| c.symbol_id == id)
                    .and_then(|c| c.parent_class);
            }
            if !inherits {
                missing.push(class.symbol_id);
            }
        }
        for class in classes.iter_mut() {
            if !missing.contains(&class.symbol_id) {
                continue;
            }
            let symbol_id = SymbolId(self.next_serializer_symbol_id);
            self.next_serializer_symbol_id += 1;
            let location = class.location.clone();
            let name = TastExpression {
                kind: TastExpressionKind::Literal {
                    value: TastLiteral::String(class.name.clone()),
                },
                expr_type: ConcreteType::String,
                location: location.clone(),
            };
            class.methods.push(TastFunction {
                symbol_id,
                name: "toString".to_string(),
                parameters: Vec::new(),
                return_type: ConcreteType::String,
                body: TastBlock {
                    statements: vec![TastStatement::Return {
                        value: Some(name),
                        return_type: ConcreteType::String,
                        location: location.clone(),
                    }],
                    scope_id: crate::resolver::symbol_table::ScopeId(0),
                    return_type: ConcreteType::String,
                    location: location.clone(),
                },
                is_background: false,
                is_static: false,
                visibility: Visibility::Public,
                location,
            });
        }
    }

    /// Build MIR from TAST program
    /// The state variables a computed value reads, directly or through other
    /// computed values. A body that calls a function of the program may read
    /// any state, so it depends on all of them.
    fn computed_dependencies(
        &self,
        state: &crate::typechecker::tast::TastStateBlock,
        computed: &str,
    ) -> Vec<String> {
        let mut visited: Vec<String> = Vec::new();
        let mut pending = vec![computed.to_string()];
        let mut names: Vec<String> = Vec::new();
        let state_names: Vec<String> = state.declarations.iter().map(|d| d.name.clone()).collect();
        let function_names: Vec<String> =
            self.all_functions.iter().map(|f| f.name.clone()).collect();
        while let Some(current) = pending.pop() {
            if visited.contains(&current) {
                continue;
            }
            visited.push(current.clone());
            let Some(declaration) = state.computed.iter().find(|c| c.name == current) else {
                continue;
            };
            let reads = |name: &str| {
                Self::statements_expr_any(
                    &declaration.body.statements,
                    &|e| matches!(&e.kind, TastExpressionKind::Variable { name: n, .. } if n == name),
                )
            };
            let calls_program_function =
                Self::statements_expr_any(&declaration.body.statements, &|e| {
                    matches!(&e.kind, TastExpressionKind::FunctionCall { function, .. }
                        if matches!(&function.kind, TastExpressionKind::Variable { name, .. }
                            if function_names.contains(name)))
                });
            if calls_program_function {
                return state_names;
            }
            for name in &state_names {
                if !names.contains(name) && reads(name) {
                    names.push(name.clone());
                }
            }
            for other in &state.computed {
                if other.name != current && reads(&other.name) {
                    pending.push(other.name.clone());
                }
            }
        }
        names
    }

    pub fn build(&mut self, mut tast: TastProgram) -> Result<MirProgram, Vec<CompilerError>> {
        self.add_default_to_string_methods(&mut tast.classes);
        // Store all classes for inheritance lookups
        self.all_classes = tast.classes.clone();
        for (class_sym, cap_sym) in tast.vtable_descriptors.keys() {
            let name = tast
                .symbol_table
                .all_symbols()
                .get(cap_sym)
                .map(|symbol| symbol.name.clone())
                .unwrap_or_default();
            self.capability_classes
                .entry(*cap_sym)
                .or_insert_with(|| (name, Vec::new()))
                .1
                .push(*class_sym);
        }

        // Phase 0: Pre-register class serializer SymbolIds so forward references work when
        // a nested class field is serialized before its own serializer is built.
        // Also assign each class a runtime class-id used by dynamic dispatch on
        // capability-typed receivers.
        for class in &tast.classes {
            let sym_id = SymbolId(self.next_serializer_symbol_id);
            self.next_serializer_symbol_id += 1;
            self.class_json_tree_ids.insert(class.name.clone(), sym_id);
            let list_sym_id = SymbolId(self.next_serializer_symbol_id);
            self.next_serializer_symbol_id += 1;
            self.class_json_list_ids
                .insert(class.name.clone(), list_sym_id);

            let class_id = self.next_class_id;
            if class_id > crate::mir::mir_types::MAX_CLASS_ID {
                return Err(vec![CompilerError::validation_error_with_code(
                    format!(
                        "Too many classes: a program can declare at most {} classes",
                        crate::mir::mir_types::MAX_CLASS_ID
                    ),
                    SourceLocation::default(),
                    "COM003",
                )]);
            }
            self.next_class_id += 1;
            self.class_ids.insert(class.symbol_id, class_id);
            debug!(
                class_name = %class.name,
                symbol_id = sym_id.0,
                class_id = class_id,
                "Pre-registered class serializer SymbolId + runtime class-id"
            );
        }

        // Store all functions for default parameter lookups
        self.all_functions = tast.functions.clone();

        // Store the state variables and the state's `always:` invariants
        if let Some(ref state_block) = tast.state {
            // Loads and stores of a state variable must use the type of its
            // global (built from the same declaration below), so `print(name)`
            // on a `string` state prints the text, not the pointer.
            for decl in &state_block.declarations {
                self.state_variables.insert(
                    decl.name.clone(),
                    (
                        decl.symbol_id,
                        MirType::from_concrete_type(&decl.state_type),
                    ),
                );
                self.state_declaration_locations
                    .insert(decl.name.clone(), decl.location.clone());
            }
            // Checked after every change to the state (decision 3.4); a
            // `stripChecks` build emits none (CON-12).
            if !self.release_mode {
                self.state_rules = state_block.rules.clone();
            }
        }

        // Pre-register watch handler SymbolIds BEFORE building any functions.
        //
        // This two-phase approach is required: function bodies (start:, frame:, etc.) are built
        // first and may contain state mutations.  For the GlobalStore injection to emit calls to
        // watch handlers, `self.watch_handlers` must already be populated at that point.
        //
        // Phase 1 (here): allocate a SymbolId for every (target, watch_block) pair and record
        //   the mapping so the injection code in `build_statement` can look up the handler IDs.
        // Phase 2 (after class lowering): actually build the handler function bodies and insert
        //   them into the MIR program.
        //
        // We store (target_name, fn_name, symbol_id, watch_block_index) for phase 2.
        let mut watch_block_registrations: Vec<(String, String, SymbolId, usize)> = Vec::new();
        for (block_idx, watch_block) in tast.watch_blocks.iter().enumerate() {
            for target_name in &watch_block.targets {
                let symbol_id = SymbolId(self.next_watch_symbol_id);
                self.next_watch_symbol_id += 1;
                let fn_name = format!("__watch_{}", target_name);
                // A computed value changes when a state it reads changes:
                // its watch runs after a change to any of them (decision
                // STA-12).
                let changed_by = match tast.state.as_ref() {
                    Some(state) if state.computed.iter().any(|c| &c.name == target_name) => {
                        self.computed_dependencies(state, target_name)
                    }
                    _ => vec![target_name.clone()],
                };
                for changed in changed_by {
                    self.watch_handlers
                        .entry(changed)
                        .or_default()
                        .push(symbol_id);
                }
                watch_block_registrations.push((
                    target_name.clone(),
                    fn_name,
                    symbol_id,
                    block_idx,
                ));
                debug!(
                    target = %target_name,
                    symbol_id = symbol_id.0,
                    "Pre-registered watch handler SymbolId (phase 1)"
                );
            }
        }

        // Pre-register computed property getter SymbolIds BEFORE building any functions.
        //
        // This is the same two-phase approach used for watch handlers.  Function bodies
        // (start:, frame:, etc.) are built first.  If they read a computed property, the
        // Variable expression builder must already know to emit a Call rather than a
        // GlobalLoad.  We achieve this by populating `self.computed_properties` here, so
        // variable reads during function body building resolve correctly.
        //
        // Phase 1 (here): allocate SymbolIds, populate `self.computed_properties`.
        // Phase 2 (after watch-block lowering): build the actual getter function bodies.
        //
        // We store (computed_name, fn_name, symbol_id) for phase 2.
        let mut computed_registrations: Vec<(String, String, SymbolId)> = Vec::new();
        if let Some(ref state_block) = tast.state {
            for comp_decl in &state_block.computed {
                let symbol_id = SymbolId(self.next_computed_symbol_id);
                self.next_computed_symbol_id += 1;
                let fn_name = format!("__computed_{}", comp_decl.name);
                let return_mir_type = MirType::from_concrete_type(&comp_decl.computed_type);
                // Populate the map so Variable expression builds will see it.
                self.computed_properties
                    .insert(comp_decl.name.clone(), (symbol_id, return_mir_type));
                computed_registrations.push((comp_decl.name.clone(), fn_name, symbol_id));
                debug!(
                    computed_name = %comp_decl.name,
                    symbol_id = symbol_id.0,
                    "Pre-registered computed getter SymbolId (phase 1)"
                );
            }
        }

        // Initialize program structure. BTreeMap keeps iteration order
        // deterministic (sorted by SymbolId); see MirProgram doc for the
        // wider incident this prevents.
        use std::collections::BTreeMap;
        let mut mir_program = MirProgram {
            functions: BTreeMap::new(),
            globals: BTreeMap::new(),
            string_pool: Vec::new(),
            entry_point: None,
            symbol_name_map: BTreeMap::new(),
            externals: Vec::new(),
            test_functions: Vec::new(),
            // Built from tast.vtable_descriptors below.
            capability_dispatch: BTreeMap::new(),
            // Filled once the class JSON builders exist (below).
            class_json_trees: BTreeMap::new(),
            instance_conversions: BTreeMap::new(),
        };

        // Build the runtime capability dispatch table from the resolver's
        // per-(class, capability) vtable descriptors. Grouped by (capability,
        // slot) so that a `CallCapability` at codegen time can look up all
        // conforming classes in one pass.
        for ((class_sym, cap_sym), slots) in &tast.vtable_descriptors {
            let Some(&class_id) = self.class_ids.get(class_sym) else {
                continue;
            };
            for (slot_index, method_opt) in slots.iter().enumerate() {
                if let Some(method_sym) = method_opt {
                    mir_program
                        .capability_dispatch
                        .entry((*cap_sym, slot_index))
                        .or_default()
                        .push((class_id, *method_sym));
                }
            }
        }
        // Sort each entry by class_id so codegen emits the switch in a
        // deterministic order.
        for entries in mir_program.capability_dispatch.values_mut() {
            entries.sort_by_key(|(cid, _)| *cid);
        }

        // NOTE: Populate symbol_name_map from SymbolTable for dynamic resolution
        // This captures ALL symbols: builtins (print, math.*, string.*, etc.) AND user-defined
        debug!(
            symbol_count = tast.symbol_table.all_symbols().len(),
            "Populating symbol_name_map from SymbolTable"
        );
        for (symbol_id, symbol) in tast.symbol_table.all_symbols() {
            // NOTE: For Method symbols, construct fully qualified name (e.g., "math.min")
            let full_name =
                if let crate::resolver::SymbolKind::Method { class_id, .. } = &symbol.kind {
                    // Get the class name for this method
                    if let Some(class_symbol) = tast.symbol_table.all_symbols().get(class_id) {
                        format!("{}.{}", class_symbol.name.to_lowercase(), symbol.name)
                    } else {
                        symbol.name.clone()
                    }
                } else {
                    symbol.name.clone()
                };

            mir_program
                .symbol_name_map
                .insert(*symbol_id, full_name.clone());
            trace!(symbol_id = symbol_id.0, name = %full_name, "Registered symbol");
        }
        debug!(
            entry_count = mir_program.symbol_name_map.len(),
            "symbol_name_map populated"
        );

        // NOTE: Add synthetic SymbolIds for MIR-generated built-in functions
        // These are created during MIR building for string concatenation and power operations
        // Map them to existing WASM builtin functions.
        //
        // These IDs use the SYM_BUILTIN_* range defined in `resolver::symbol_table`
        // (0x4000_0000+). That base is far above any resolver-allocated SymbolId,
        // so synthetic builtins can never collide with a user function ID.  Prior
        // versions used SymbolId(1000..1011); once a project loaded enough plugin
        // bridge functions to push the resolver past 1000 the resolver-assigned
        // ID overwrote `symbol_name_map[1011]` and class serializers ended up
        // calling whatever user function landed on SymbolId(1011) instead of
        // `__json_quote_string` (CODEGEN_F64 / CG-LOCAL29 root cause).
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_STRING_CONCAT, "string.concat".to_string());
        // Transient variant — same shape as string.concat, but its result
        // is allocated through __transient_alloc instead of __malloc. The
        // MIR builder emits this symbol when a concat's result will be
        // consumed inside an accumulator-rewritten loop body's transient
        // scope. See `src/codegen/codegen_registration.rs` for the
        // matching `__string_concat_transient` native function.
        mir_program.symbol_name_map.insert(
            SYM_BUILTIN_STRING_CONCAT_TRANSIENT,
            "string_concat_transient".to_string(),
        );
        // `^`: `number` operands use the host `math.pow`; integer operands
        // the exact native integer powers.
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_MATH_POW_F64, "math.pow".to_string());
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_MATH_POW_I32, "math.pow.i32".to_string());
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_MATH_POW_I64, "math.pow.i64".to_string());
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_MATH_POW_U32, "math.pow.u32".to_string());
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_MATH_POW_U64, "math.pow.u64".to_string());
        // list.allocate and list.push for array literal creation
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_LIST_ALLOCATE, "list.allocate".to_string());
        // NOTE: Use names matching stdlib function registration
        // list_push uses underscore (from list_ops.rs line 112)
        // list.size uses dot (from list_behavior.rs line 96)
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_LIST_PUSH, "list_push".to_string());
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_LIST_PUSH_F64, "list_push_f64".to_string());
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_LIST_SIZE, "list.size".to_string());
        // CRITICAL: list.add (in-place modification) vs list_push (creates new list)
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_LIST_ADD, "list.add".to_string());
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_LIST_ADD_F64, "list.add_f64".to_string());
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_LIST_ADD_I64, "list.add_i64".to_string());
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_LIST_ADD_STRING, "list.add.string".to_string());
        mir_program
            .symbol_name_map
            .insert(SYM_BUILTIN_LIST_ADD_BOXED, "list.add.boxed".to_string());

        // NOTE: Add common name variations for builtin functions
        // Check symbol_name_map for variations and add correct WASM names
        let mut fixes_needed = Vec::new();
        for (symbol_id, name) in mir_program.symbol_name_map.iter() {
            match name.as_str() {
                "println" => fixes_needed.push((*symbol_id, "printl".to_string())),
                // Map underscore naming to dot naming for list operations
                "list_push_f64" => fixes_needed.push((*symbol_id, "list.push_f64".to_string())),
                "list_push" => fixes_needed.push((*symbol_id, "list.push".to_string())),
                _ => {}
            }
        }
        for (symbol_id, corrected_name) in fixes_needed {
            trace!(
                symbol_id = symbol_id.0,
                from = %mir_program.symbol_name_map.get(&symbol_id).expect("invariant: symbol_id came from this map"),
                to = %corrected_name,
                "Correcting symbol name"
            );
            mir_program
                .symbol_name_map
                .insert(symbol_id, corrected_name);
        }

        debug!(
            final_count = mir_program.symbol_name_map.len(),
            "MIR symbol_name_map ready (includes synthetic SymbolIds for builtins, list ops, and serializers)"
        );

        // Every function that fails to lower makes the whole build fail; the
        // errors of all functions are reported together.
        let mut lowering_errors: Vec<CompilerError> = Vec::new();

        // Lower all functions
        for function in tast.functions {
            let symbol_id = function.symbol_id;
            let name = function.name.clone();

            match self.build_function(function) {
                Ok(mir_function) => {
                    if mir_function.attributes.entry_point {
                        mir_program.entry_point = Some(mir_function.symbol_id);
                    }
                    // NOTE: Add function name to symbol map for dynamic resolution
                    mir_program.symbol_name_map.insert(symbol_id, name);
                    mir_program
                        .functions
                        .insert(mir_function.symbol_id, mir_function);
                }
                Err(errors) => {
                    lowering_errors.extend(errors);
                }
            }
        }

        // NOTE: Lower the start function if it exists
        if let Some(start_function) = tast.start_function {
            let symbol_id = start_function.symbol_id;
            let name = start_function.name.clone();

            match self.build_function(start_function) {
                Ok(mir_function) => {
                    // Mark the start function as the entry point
                    mir_program.entry_point = Some(mir_function.symbol_id);
                    // NOTE: Add start function name to symbol map
                    mir_program.symbol_name_map.insert(symbol_id, name);
                    mir_program
                        .functions
                        .insert(mir_function.symbol_id, mir_function);
                }
                Err(errors) => {
                    lowering_errors.extend(errors);
                }
            }
        }

        // Lower all classes (as constructor functions and method functions)
        let mut class_errors: Vec<CompilerError> = Vec::new();
        for class in tast.classes {
            let class_name = class.name.clone();
            match self.build_class(class) {
                Ok(class_functions) => {
                    for mut function in class_functions {
                        // Members are named after their class, so a method and
                        // a top-level function of the same name stay distinct.
                        function.name =
                            crate::mir::mir_types::class_member_name(&class_name, &function.name);
                        mir_program
                            .symbol_name_map
                            .insert(function.symbol_id, function.name.clone());
                        mir_program.functions.insert(function.symbol_id, function);
                    }
                }
                Err(errors) => {
                    // NOTE: Class lowering failures must be fatal errors, not warnings.
                    // Silent swallowing leads to confusing downstream codegen errors when
                    // methods of the failed class are called ("Function not found in function map").
                    tracing::error!(
                        class_name = %class_name,
                        error_count = errors.len(),
                        "Class lowering failed — propagating as fatal errors"
                    );
                    class_errors.extend(errors);
                }
            }
        }
        if !class_errors.is_empty() {
            lowering_errors.extend(class_errors);
            return Err(lowering_errors);
        }

        // Generate the JSON object builder of every class.
        // These synthetic `__json_tree_ClassName(this: i32) -> any` functions are emitted
        // for every class so that `json.encode(classInstance)` and class arguments
        // passed for strings can hand the object to the JSON bridges.
        let all_classes_snapshot = self.all_classes.clone();
        for class in &all_classes_snapshot {
            if let Some(&sym_id) = self.class_json_tree_ids.get(&class.name) {
                let mir_fn = self.build_class_json_tree(sym_id, class, &all_classes_snapshot);
                debug!(
                    class_name = %class.name,
                    symbol_id = sym_id.0,
                    fn_name = %mir_fn.name,
                    "Generated JSON serializer function for class"
                );
                mir_program
                    .symbol_name_map
                    .insert(sym_id, mir_fn.name.clone());
                mir_program.functions.insert(sym_id, mir_fn);
                if let Some(&class_id) = self.class_ids.get(&class.symbol_id) {
                    mir_program.class_json_trees.insert(class_id, sym_id);
                }
                if let Some(&list_sym_id) = self.class_json_list_ids.get(&class.name) {
                    let list_fn = Self::build_class_json_list(list_sym_id, &class.name);
                    mir_program
                        .symbol_name_map
                        .insert(list_sym_id, list_fn.name.clone());
                    mir_program.functions.insert(list_sym_id, list_fn);
                }
            }
        }

        // The `toString()` of an instance of any class, run for the
        // instance's own class (`print`, interpolation, collection text).
        let mut to_strings: Vec<(SymbolId, Vec<u32>)> = Vec::new();
        for class in &all_classes_snapshot {
            let (Some(method), Some(&class_id)) = (
                self.class_method_by_name(class.symbol_id, "toString"),
                self.class_ids.get(&class.symbol_id),
            ) else {
                continue;
            };
            match to_strings.iter_mut().find(|(m, _)| *m == method) {
                Some((_, ids)) => ids.push(class_id),
                None => to_strings.push((method, vec![class_id])),
            }
        }
        let null_text = self.get_string_index("null".to_string());
        let to_string_symbol = SymbolId(self.next_serializer_symbol_id);
        if let Some(function) =
            Self::build_instance_to_string(to_string_symbol, to_strings, null_text)
        {
            self.next_serializer_symbol_id += 1;
            mir_program
                .symbol_name_map
                .insert(to_string_symbol, function.name.clone());
            mir_program.functions.insert(to_string_symbol, function);
        }

        // Phase 2: build the watch handler function bodies using the registrations
        // created in phase 1.  Because `self.watch_handlers` is already populated,
        // any recursive state mutation inside a watch body would also trigger the
        // appropriate handlers (depth-first, in declaration order).
        for (target_name, fn_name, symbol_id, block_idx) in &watch_block_registrations {
            let watch_block = &tast.watch_blocks[*block_idx];

            debug!(
                target = %target_name,
                symbol_id = symbol_id.0,
                fn_name = %fn_name,
                "Lowering watch block body to MIR function (phase 2)"
            );

            // Construct a synthetic TastFunction wrapping the watch body.
            let synthetic_function = TastFunction {
                symbol_id: *symbol_id,
                name: fn_name.clone(),
                parameters: Vec::new(),
                return_type: ConcreteType::Undefined,
                body: watch_block.body.clone(),
                is_background: false,
                is_static: false,
                visibility: crate::typechecker::tast::Visibility::Private,
                location: watch_block.location.clone(),
            };

            match self.build_function(synthetic_function) {
                Ok(mir_function) => {
                    mir_program
                        .symbol_name_map
                        .insert(*symbol_id, fn_name.clone());
                    mir_program.functions.insert(*symbol_id, mir_function);
                    debug!(
                        target = %target_name,
                        symbol_id = symbol_id.0,
                        "Watch handler function built and registered"
                    );
                }
                Err(errors) => {
                    warn!(
                        target = %target_name,
                        error_count = errors.len(),
                        "Failed to lower watch block body"
                    );
                    lowering_errors.extend(errors);
                }
            }
        }

        // Lower computed state property getter functions (Phase 2).
        //
        // SymbolIds and the `self.computed_properties` map were pre-registered in Phase 1
        // above (before function building).  Here we build the actual getter function bodies
        // using the pre-allocated SymbolIds so the symbol_name_map and function table stay
        // consistent.
        if let Some(ref state_block) = tast.state {
            // Clone the computed declarations to release the borrow on `tast.state`
            // before calling `self.build_function()`.
            let computed_decls = state_block.computed.clone();
            for ((comp_name, fn_name, symbol_id), comp_decl) in
                computed_registrations.iter().zip(computed_decls.iter())
            {
                debug!(
                    computed_name = %comp_name,
                    fn_name = %fn_name,
                    symbol_id = symbol_id.0,
                    return_type = ?comp_decl.computed_type,
                    "Lowering computed property to MIR getter function (phase 2)"
                );

                // Build a synthetic TastFunction wrapping the computed body.
                let synthetic_function = TastFunction {
                    symbol_id: *symbol_id,
                    name: fn_name.clone(),
                    parameters: Vec::new(),
                    return_type: comp_decl.computed_type.clone(),
                    body: comp_decl.body.clone(),
                    is_background: false,
                    is_static: false,
                    visibility: Visibility::Private,
                    location: comp_decl.location.clone(),
                };

                match self.build_function(synthetic_function) {
                    Ok(mir_function) => {
                        mir_program
                            .symbol_name_map
                            .insert(*symbol_id, fn_name.clone());
                        mir_program.functions.insert(*symbol_id, mir_function);

                        debug!(
                            computed_name = %comp_name,
                            symbol_id = symbol_id.0,
                            "Computed getter function built and registered"
                        );
                    }
                    Err(errors) => {
                        warn!(
                            computed_name = %comp_name,
                            error_count = errors.len(),
                            "Failed to lower computed property body"
                        );
                        lowering_errors.extend(errors);
                    }
                }
            }
        }

        // Lower test functions.
        //
        // Each TastTest is lowered into a synthetic TastFunction named `__test_{name}`
        // returning a string: `""` when the test passes, the reason it failed
        // otherwise (HIR test lowering). Codegen exports each one as
        // `_test:<n>:<name>`; the runner calls them one by one.
        let mut test_symbol_ids: Vec<(SymbolId, String)> = Vec::new();
        // Synthetic SymbolIds for test functions start at 4000 to avoid clashing with
        // builtins (1000–1011), watch handlers (2000+), and computed getters (3000+).
        // Only a test build (`cln test`) contains them (TST-03); every
        // build has checked them by now.
        let tast_tests = if crate::tests_included() {
            tast.tests.clone()
        } else {
            Vec::new()
        };
        for (test_idx, test) in tast_tests.iter().enumerate() {
            let symbol_id = SymbolId(4000 + test_idx);
            // Sanitize the test name for use as a function name identifier.
            let safe_name: String = test
                .name
                .chars()
                .map(|c| {
                    if c.is_alphanumeric() || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            let fn_name = format!("__test_{}", safe_name);

            debug!(
                test_name = %test.name,
                fn_name = %fn_name,
                symbol_id = symbol_id.0,
                "Lowering test to MIR function"
            );

            let synthetic_function = TastFunction {
                symbol_id,
                name: fn_name.clone(),
                parameters: Vec::new(),
                // `""` when the test passes, why it failed otherwise (TST-06).
                return_type: ConcreteType::String,
                body: test.body.clone(),
                is_background: false,
                is_static: false,
                visibility: Visibility::Private,
                location: test.location.clone(),
            };

            match self.build_function(synthetic_function) {
                Ok(mir_function) => {
                    mir_program
                        .symbol_name_map
                        .insert(symbol_id, fn_name.clone());
                    mir_program.functions.insert(symbol_id, mir_function);
                    // An endpoint test is compiled, but gets no `_test:`
                    // export, so `cln test` does not run it (testing.md).
                    if !test.is_endpoint {
                        test_symbol_ids.push((symbol_id, test.name.clone()));
                    }
                    debug!(
                        test_name = %test.name,
                        symbol_id = symbol_id.0,
                        "Test function built and registered"
                    );
                }
                Err(errors) => {
                    warn!(
                        test_name = %test.name,
                        error_count = errors.len(),
                        "Failed to lower test function"
                    );
                    lowering_errors.extend(errors);
                }
            }
        }

        // Store test symbol IDs for the codegen phase's `_test:` exports.
        mir_program.test_functions = test_symbol_ids;

        // Add state variables to MirProgram.globals
        // If TAST has state declarations, use them with const evaluation
        // Otherwise fall back to pre-registered state variables
        if let Some(ref state_block) = tast.state {
            for decl in &state_block.declarations {
                let mir_type = MirType::from_concrete_type(&decl.state_type);

                // Try to evaluate the initializer at compile time
                let const_val = try_const_eval_tast(&decl.initializer);

                // Convert ConstValue to MirConstant, or use default if not const-evaluable
                // Note: MirConstant::Integer takes i64, codegen handles i32 truncation
                let initializer = match (&const_val, &mir_type) {
                    (ConstValue::Integer(n), MirType::I32) => Some(MirConstant::Integer(*n)),
                    (ConstValue::Integer(n), MirType::I64 | MirType::U64) => {
                        Some(MirConstant::Integer64(*n))
                    }
                    (ConstValue::Integer(n), MirType::F64) => Some(MirConstant::Float(*n as f64)),
                    (ConstValue::Float(f), MirType::F64) => Some(MirConstant::Float(*f)),
                    (ConstValue::Float(f), MirType::I32) => Some(MirConstant::Integer(*f as i64)),
                    (ConstValue::Boolean(b), MirType::I32 | MirType::Bool) => {
                        Some(MirConstant::Integer(if *b { 1 } else { 0 }))
                    }
                    // A constant string lives in the data section; the global
                    // starts out pointing at it (resolved to an offset in codegen).
                    (ConstValue::String(text), _) => {
                        Some(MirConstant::String(self.get_string_index(text.clone())))
                    }
                    // Non-const expressions need runtime init - use default zero
                    (ConstValue::NotConst, MirType::I32 | MirType::Bool) => {
                        Some(MirConstant::Integer(0))
                    }
                    (ConstValue::NotConst, MirType::F64) => Some(MirConstant::Float(0.0)),
                    (ConstValue::NotConst, MirType::I64 | MirType::U64) => {
                        Some(MirConstant::Integer64(0))
                    }
                    // Default case (strings as Ptr, etc)
                    _ => Some(MirConstant::Integer(0)),
                };

                let is_const = const_val.is_const() && !matches!(const_val, ConstValue::NotConst);

                let global = MirGlobal {
                    name: decl.name.clone(),
                    global_type: mir_type.clone(),
                    initializer,
                };
                mir_program.globals.insert(decl.symbol_id, global);

                trace!(
                    name = %decl.name,
                    symbol_id = ?decl.symbol_id,
                    mir_type = ?mir_type,
                    const_evaluated = is_const,
                    "Added state variable to MirProgram.globals with const evaluation"
                );
            }
        } else {
            // Fallback: use pre-registered state variables (legacy path)
            for (name, (symbol_id, mir_type)) in &self.state_variables {
                let global = MirGlobal {
                    name: name.clone(),
                    global_type: mir_type.clone(),
                    initializer: match mir_type {
                        MirType::I32 => Some(MirConstant::Integer(0)),
                        MirType::F64 => Some(MirConstant::Float(0.0)),
                        _ => Some(MirConstant::Integer(0)),
                    },
                };
                mir_program.globals.insert(*symbol_id, global);
                trace!(
                    name = %name,
                    symbol_id = ?symbol_id,
                    mir_type = ?mir_type,
                    "Added state variable to MirProgram.globals (legacy path)"
                );
            }
        }

        // The `ClassName.fromData` functions the code above calls.
        self.build_pending_from_data(&mut mir_program, &mut lowering_errors);

        // Build the task functions of the `background` / `later` call sites
        // lowered above. They are built after every other function (their
        // call sites are in those functions) and before the `onError` checks
        // are removed below: a task runs its call inside an error region.
        while let Some(spec) = self.pending_async_tasks.pop() {
            let symbol_id = spec.symbol_id;
            match self.build_async_task_function(spec) {
                Ok(function) => {
                    mir_program
                        .symbol_name_map
                        .insert(symbol_id, function.name.clone());
                    mir_program.functions.insert(symbol_id, function);
                }
                Err(errors) => lowering_errors.extend(errors),
            }
        }

        // Without an `onError` region every `error(...)` traps where it is
        // raised, so no call needs an unwinding check.
        if !self.uses_error_regions {
            for function in mir_program.functions.values_mut() {
                for block in function.blocks.values_mut() {
                    block
                        .instructions
                        .retain(|i| !matches!(i.operation, MirOperation::ErrorCheck { .. }));
                }
            }
        }

        // Transfer string pool (after the state globals, whose string
        // initializers are interned above).
        mir_program.string_pool = self.string_pool.clone();

        lowering_errors.append(&mut self.any_conversion_errors);
        if !lowering_errors.is_empty() {
            return Err(lowering_errors);
        }

        // Convert external functions (WASM imports)
        mir_program.externals = tast
            .externals
            .iter()
            .enumerate()
            .map(
                |(ext_idx, ext)| crate::mir::mir_types::MirExternalFunction {
                    name: ext.name.clone(),
                    parameters: ext
                        .parameters
                        .iter()
                        .enumerate()
                        .map(|(param_idx, p)| MirParameter {
                            value_id: ValueId(10000 + ext_idx * 100 + param_idx),
                            name: p.name.clone(),
                            param_type: MirType::from_concrete_type(&p.param_type),
                        })
                        .collect(),
                    return_type: MirType::from_concrete_type(&ext.return_type),
                    module: ext.module.clone(),
                },
            )
            .collect();

        mir_program.instance_conversions = std::mem::take(&mut self.instance_conversions);
        Ok(mir_program)
    }
}

impl Default for MirBuilder {
    fn default() -> Self {
        // Create empty symbol table for default initialization
        let empty_symbol_table = std::sync::Arc::new(crate::resolver::GlobalSymbolTable::new());
        Self::new(empty_symbol_table)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::typechecker::tast::{TastClass, TastProgram, Visibility};

    fn class(symbol: usize, name: &str) -> TastClass {
        TastClass {
            symbol_id: SymbolId(symbol),
            name: name.to_string(),
            fields: Vec::new(),
            methods: Vec::new(),
            constructors: Vec::new(),
            parent_class: None,
            visibility: Visibility::Public,
            invariants: Vec::new(),
            location: SourceLocation::default(),
        }
    }

    /// Runtime class ids are 16-bit: one class past the last id is COM003
    /// (MemoryLayoutError), not a silently wrapped id that would dispatch to
    /// the wrong class. A real program would need 65,536 classes, so the
    /// counter starts at the last id.
    #[test]
    fn a_class_past_the_last_runtime_class_id_is_com003() {
        let symbol_table = std::sync::Arc::new(crate::resolver::GlobalSymbolTable::new());
        let program = TastProgram {
            functions: Vec::new(),
            classes: vec![class(900, "Last"), class(901, "OneTooMany")],
            start_function: None,
            tests: Vec::new(),
            state: None,
            watch_blocks: Vec::new(),
            type_env: HashMap::new(),
            symbol_table: symbol_table.clone(),
            externals: Vec::new(),
            vtable_descriptors: HashMap::new(),
        };
        let mut builder = MirBuilder::new(symbol_table);
        builder.next_class_id = crate::mir::mir_types::MAX_CLASS_ID;
        let errors = builder
            .build(program)
            .expect_err("a class past the last class id must fail the build");
        assert_eq!(errors.len(), 1, "{errors:?}");
        let error = &errors[0];
        assert_eq!(error.code().as_deref(), Some("COM003"), "{error:?}");
        assert!(error.to_string().contains("Too many classes"), "{error}");
    }
}
