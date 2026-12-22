//! Type inference engine for Clean Language
//!
//! Generates type constraints from resolved HIR and performs type inference
//! using constraint-based approach with Hindley-Milner algorithm.

use super::constraint_solver::ConstraintSolver;
use super::tast::{
    ConcreteType, TastBlock, TastExpression, TastExpressionKind, TastFunction, TastLiteral,
    TastProgram, TastStatement, TypeConstraint,
};
use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::hir::HirType;
use crate::resolver::{
    GlobalSymbolTable, ResolvedHirFunction, ResolvedHirParameter, ResolvedHirProgram, SymbolId,
    SymbolKind,
};
use std::collections::HashMap;

mod access;
mod builtins;
mod bytes;
mod calls;
mod conversions;
mod declarations;
mod expressions;
mod fitting;
mod generics;
mod literals;
mod methods;
mod old_forms;
mod operators;
mod program;
mod signatures;
mod statements;
mod types;

/// Type inference engine
#[derive(Debug)]
pub struct TypeInference<'a> {
    /// Current type environment mapping symbols to types
    type_env: HashMap<SymbolId, ConcreteType>,

    /// Generated type constraints
    constraints: Vec<TypeConstraint>,

    /// Symbol table from resolution phase
    symbol_table: &'a GlobalSymbolTable,

    /// Map from function SymbolId to minimum required parameter count
    /// (parameters without defaults)
    required_param_counts: HashMap<SymbolId, usize>,

    /// Typed default value of each parameter of a function, method or
    /// constructor (None for a required parameter), keyed by its symbol.
    param_defaults: HashMap<SymbolId, Vec<Option<TastExpression>>>,
    /// The declared parameter names of each method, for matching named arguments.
    param_names: HashMap<SymbolId, Vec<String>>,
    /// The type each type parameter stands for while an instance of a
    /// generic function is checked (FUN-03); empty otherwise, when a type
    /// parameter is an opaque `Generic` type.
    type_param_bindings: HashMap<String, ConcreteType>,
    /// The generic functions of the program, by symbol.
    generic_functions: HashMap<SymbolId, ResolvedHirFunction>,
    /// The instance made for each generic function and binding: its symbol
    /// and name.
    generic_instances: HashMap<String, (SymbolId, String)>,
    /// Instances called for and not yet checked.
    pending_instances: Vec<generics::PendingInstance>,
    /// The generic function each instance was made from.
    instance_generic: HashMap<SymbolId, SymbolId>,

    /// The explicit constructor (with parameters) of each class, for
    /// checking `base(...)` calls against the parent's constructor.
    class_constructors: HashMap<SymbolId, SymbolId>,
    /// Automatic constructors (decision 2.10): `Class()` with no arguments
    /// is still accepted for them.
    automatic_constructors: std::collections::HashSet<SymbolId>,
    /// Classes with a constructor (written, automatic or the old body-less
    /// one). `Class(args)` of any other class passes arguments nothing takes
    /// (compiler-old #153).
    classes_with_constructor: std::collections::HashSet<SymbolId>,

    /// Capability conformance closure per class, derived from the resolver's
    /// vtable_descriptors. `class_conformance[class_sym]` is the full set of
    /// capabilities that class satisfies (its own declared `can C1, C2, ...`
    /// plus every ancestor's). Consulted by the constraint solver's
    /// Class → Interface unification rule.
    class_conformance: HashMap<SymbolId, std::collections::HashSet<SymbolId>>,

    /// Variables narrowed by the condition of the branch being checked
    /// (expressions.md, decisions 1.3 / 1.4): a `T?` after `isnt none` reads
    /// as `T`, an `any` after `is T` reads as `T`.
    narrowed: HashMap<SymbolId, ConcreteType>,

    /// Files of plugin-injected modules; their code may call private
    /// functions of user modules (SEM005).
    plugin_generated_files: std::collections::HashSet<String>,

    /// Plugin-emitted function -> header of the user's block that emitted it.
    plugin_function_blocks: HashMap<String, SourceLocation>,

    /// Current context for inference
    current_function: Option<SymbolId>,
    current_class: Option<SymbolId>,
    current_return_type: Option<ConcreteType>,
    /// The declared return type of the function being checked, for the
    /// sized-integer check of returned values (`fit_into_sized_integer`).
    current_return_hir_type: Option<HirType>,

    /// The type a list literal about to be inferred is stored into, when
    /// the statement declares it (`list<any> items = [1, "four"]`). Taken by
    /// `infer_array_expression`, so it applies to that literal only.
    list_literal_target: Option<ConcreteType>,

    /// Errors encountered during inference
    errors: Vec<CompilerError>,
    warnings: Vec<CompilerError>,

    /// Recursion depth counter to prevent stack overflow
    recursion_depth: usize,

    /// Location of the statement being inferred. Some expressions (operators,
    /// literals) carry no position of their own; their diagnostics point at
    /// the statement instead of `:0:0`.
    statement_location: Option<SourceLocation>,

    /// The `.line` / `.pile` / `.unique` behavior written in the declared
    /// type of each list variable, parameter and field (TYP-21, TYP-22):
    /// part of the type, so `.peek()` / `remove()` know which end they use
    /// and a list cannot move to a variable of another behavior.
    list_behaviors: HashMap<SymbolId, crate::ast::ListBehavior>,

    /// The behavior of the list variable the next declaration declares
    /// (the HIR builder writes it as a `setFlags` call after it).
    pending_list_behavior: Option<crate::ast::ListBehavior>,
}

/// A built-in method's signature (see `TypeInference::builtin_method_signature`).
struct BuiltinMethod {
    params: Vec<ConcreteType>,
    /// The first `required` parameters must be passed; the rest are optional.
    required: usize,
    return_type: ConcreteType,
}

/// Result of type inference
#[derive(Debug)]
pub struct InferenceResult {
    pub tast: TastProgram,
    pub errors: Vec<CompilerError>,
    pub warnings: Vec<CompilerError>,
}

impl<'a> TypeInference<'a> {
    /// Create a new type inference engine
    pub fn new(symbol_table: &'a GlobalSymbolTable) -> Self {
        Self {
            type_env: HashMap::new(),
            constraints: Vec::new(),
            symbol_table,
            required_param_counts: HashMap::new(),
            param_defaults: HashMap::new(),
            param_names: HashMap::new(),
            type_param_bindings: HashMap::new(),
            generic_functions: HashMap::new(),
            generic_instances: HashMap::new(),
            pending_instances: Vec::new(),
            instance_generic: HashMap::new(),
            class_constructors: HashMap::new(),
            automatic_constructors: std::collections::HashSet::new(),
            classes_with_constructor: std::collections::HashSet::new(),
            class_conformance: HashMap::new(),
            plugin_generated_files: std::collections::HashSet::new(),
            plugin_function_blocks: HashMap::new(),
            current_function: None,
            current_class: None,
            current_return_type: None,
            current_return_hir_type: None,
            list_literal_target: None,
            errors: Vec::new(),
            warnings: Vec::new(),
            recursion_depth: 0,
            narrowed: HashMap::new(),
            statement_location: None,
            list_behaviors: HashMap::new(),
            pending_list_behavior: None,
        }
    }

    /// Pre-seed required parameter counts for functions that are known to have
    /// optional parameters (e.g. language alias bridge functions with param_defaults).
    pub fn seed_required_param_counts(&mut self, counts: HashMap<SymbolId, usize>) {
        for (id, count) in counts {
            self.required_param_counts.insert(id, count);
        }
    }

    /// Name the user block each plugin-emitted function came from.
    pub fn set_plugin_function_blocks(&mut self, blocks: HashMap<String, SourceLocation>) {
        self.plugin_function_blocks = blocks;
    }

    /// Where an error about the function `name` is reported. A function the
    /// user wrote keeps its own location. One a plugin emitted for a block
    /// has none in the user's file: use the line of the last statement of its
    /// body that is relocated to the user's file (where a path falls
    /// through), else the header of the block it came from.
    fn function_error_location(
        &self,
        name: &str,
        declared: &SourceLocation,
        body: &TastBlock,
    ) -> SourceLocation {
        if crate::ast::is_user_source_location(declared) {
            return declared.clone();
        }
        body.statements
            .iter()
            .rev()
            .map(|statement| statement.location())
            .find(|location| crate::ast::is_user_source_location(location))
            .cloned()
            .or_else(|| self.plugin_function_blocks.get(name).cloned())
            .unwrap_or_else(|| declared.clone())
    }

    /// Name the files of plugin-injected modules (see `plugin_generated_files`).
    pub fn set_plugin_generated_files(&mut self, files: std::collections::HashSet<String>) {
        self.plugin_generated_files = files;
    }

    /// Perform type inference on a resolved HIR program
    pub fn infer_types(mut self, program: ResolvedHirProgram) -> InferenceResult {
        // Initialize built-in types in type environment
        self.initialize_builtins();

        // Register state variables from symbol table
        self.register_state_variables();

        // Derive per-class capability conformance closure from the resolver's
        // vtable_descriptors. Keys of that map are already (class_sym, cap_sym)
        // pairs where the class transitively conforms to the capability, so
        // one grouping pass gives us the class → set-of-capabilities lookup
        // the constraint solver uses for Class → Interface unification.
        for (class_sym, cap_sym) in program.vtable_descriptors.keys() {
            self.class_conformance
                .entry(*class_sym)
                .or_default()
                .insert(*cap_sym);
        }
        // Infer types for all program elements
        let tast_program = self.infer_program(&program);

        // Solve the generated constraints. The conformance map lets the
        // solver validate Class → Interface (capability) unifications.
        let mut solver = ConstraintSolver::with_symbol_table(self.symbol_table);
        solver.set_class_conformance(std::mem::take(&mut self.class_conformance));
        solver.add_constraints(std::mem::take(&mut self.constraints));
        let solver_result = solver.solve();

        // Collect errors
        self.errors.extend(solver_result.errors);
        self.errors
            .extend(super::instance_calls::check(&tast_program));
        self.errors
            .extend(super::contract_effects::check(&tast_program));
        self.errors.extend(super::any_strict::check(&tast_program));
        self.errors
            .extend(super::definite_assignment::check(&tast_program));

        // `T?` is checked; from here on it is stored as `T`.
        let mut tast_program = tast_program;
        super::erase_optional::erase_optional(&mut tast_program);

        InferenceResult {
            tast: tast_program,
            errors: self.errors,
            warnings: self.warnings,
        }
    }
}
