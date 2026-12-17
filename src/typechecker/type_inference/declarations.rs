//! Functions, constructors, methods, classes and `state:` blocks.

use super::TypeInference;
use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::hir::HirType;
use crate::resolver::{
    ResolvedHirClass, ResolvedHirFunction, ResolvedHirMethod, ResolvedHirStateBlock, SymbolId,
    SymbolKind,
};
use crate::typechecker::constraint_solver::ConstraintSolver;
use crate::typechecker::tast::{
    AssignRole, ConcreteType, TastBlock, TastClass, TastComputedDeclaration, TastExpression,
    TastExpressionKind, TastField, TastFunction, TastParameter, TastStateBlock,
    TastStateDeclaration, TastStatement, Visibility,
};

impl<'a> TypeInference<'a> {
    /// Infer types for a function
    pub(super) fn infer_function(
        &mut self,
        function: &ResolvedHirFunction,
    ) -> Result<TastFunction, CompilerError> {
        self.current_function = Some(function.symbol_id);

        // Set current return type for constraint generation within the function.
        // A function with no return type is `void` (the HIR builder lowers
        // `void` to `None`, and so is `start:`): a `return <value>` in it is
        // reported by the `Return` statement, as it is for a `void` method.
        self.current_return_type = Some(
            function
                .return_type
                .as_ref()
                .map_or(ConcreteType::Null, |return_type| {
                    self.hir_type_to_concrete(return_type)
                }),
        );
        self.current_return_hir_type = function.return_type.clone();

        // Add parameters to type environment
        let mut tast_parameters = Vec::new();
        for (index, param) in function.parameters.iter().enumerate() {
            let param_type = self.hir_type_to_concrete(&param.param_type);
            self.type_env.insert(param.symbol_id, param_type.clone());
            self.list_behaviors
                .insert(param.symbol_id, param.list_behavior);

            tast_parameters.push(TastParameter {
                symbol_id: param.symbol_id,
                name: param.name.clone(),
                param_type,
                default_value: self.parameter_default(function.symbol_id, index),
                is_variadic: false,
                location: param.location.clone(),
            });
        }

        // Count required parameters (those without defaults) for validation
        let required_param_count = function
            .parameters
            .iter()
            .filter(|p| p.default_value.is_none())
            .count();
        self.required_param_counts
            .insert(function.symbol_id, required_param_count);

        // Infer function body
        let mut tast_body = self.infer_block(&function.body)?;
        if let Some(declared) = function.return_type.clone() {
            self.check_automatic_return(&mut tast_body, &declared);
        }

        // Check return type consistency
        let inferred_return_type = tast_body.return_type.clone();
        let declared_return_type = if let Some(ref return_type) = function.return_type {
            // Explicit return type declared: every `return` was checked
            // against it while the body was inferred.
            self.hir_type_to_concrete(return_type)
        } else {
            // No return type declared - use inferred type
            // This allows functions to have their return type inferred from their body
            // Update current return type for any remaining processing
            self.current_return_type = Some(inferred_return_type.clone());
            inferred_return_type.clone()
        };

        if function.return_type.is_some() {
            let error_location =
                self.function_error_location(&function.name, &function.location, &tast_body);
            self.check_missing_return(
                "Function",
                &function.name,
                &declared_return_type,
                &tast_body,
                &error_location,
            );
        }

        // A function without a declared return type that returns none on
        // some paths and a value on others returns a `T?`. A declared return
        // type is the function's type: `return none` from a plain `T` was
        // reported where it stands (type-system.md §8).
        let final_return_type = if function.return_type.is_none()
            && Self::block_has_none_return(&tast_body)
            && Self::block_has_non_none_return(&tast_body)
        {
            match &declared_return_type {
                ConcreteType::Optional(_) => declared_return_type.clone(),
                ConcreteType::Null | ConcreteType::Undefined | ConcreteType::Unknown => {
                    ConcreteType::Optional(Box::new(ConcreteType::Unknown))
                }
                other => ConcreteType::Optional(Box::new(other.clone())),
            }
        } else {
            declared_return_type
        };

        self.current_function = None;
        self.current_return_type = None;
        self.current_return_hir_type = None;

        let return_debug = format!("{:?}", final_return_type);
        if return_debug.contains("Pairs") || return_debug.contains("Matrix") {
            tracing::trace!(
                "[DEBUG infer_function END] Function '{}' final TastFunction.return_type:",
                function.name
            );
            tracing::trace!("  {:?}", final_return_type);
        }

        Ok(TastFunction {
            symbol_id: function.symbol_id,
            name: function.name.clone(),
            parameters: tast_parameters,
            return_type: final_return_type,
            body: tast_body,
            generic_params: Vec::new(), // Would handle generics here
            constraints: Vec::new(),
            is_background: false,
            is_static: false, // Top-level functions are not static methods
            visibility: self.visibility_of(function.symbol_id),
            location: function.location.clone(),
        })
    }

    /// Infer types for a method (similar to function but handles methods)
    pub(super) fn infer_constructor(
        &mut self,
        constructor: &crate::resolver::ResolvedHirConstructor,
        class_symbol_id: SymbolId,
    ) -> Result<TastFunction, CompilerError> {
        self.current_function = Some(constructor.symbol_id);

        // Constructor returns an instance of the class
        let return_type = ConcreteType::Class {
            symbol_id: class_symbol_id,
            type_args: Vec::new(),
        };
        self.current_return_type = Some(return_type.clone());
        self.current_return_hir_type = None;

        // Add parameters to type environment
        let mut tast_parameters = Vec::new();
        for (index, param) in constructor.parameters.iter().enumerate() {
            let param_type = self.hir_type_to_concrete(&param.param_type);
            self.type_env.insert(param.symbol_id, param_type.clone());
            self.list_behaviors
                .insert(param.symbol_id, param.list_behavior);

            tast_parameters.push(TastParameter {
                symbol_id: param.symbol_id,
                name: param.name.clone(),
                param_type,
                default_value: self.parameter_default(constructor.symbol_id, index),
                is_variadic: false,
                location: param.location.clone(),
            });
        }

        // Infer body
        let tast_body = self.infer_block(&constructor.body)?;

        Ok(TastFunction {
            symbol_id: constructor.symbol_id,
            name: "constructor".to_string(), // Constructors are named "constructor"
            parameters: tast_parameters,
            return_type,
            body: tast_body,
            generic_params: Vec::new(),
            constraints: Vec::new(),
            is_background: false,
            is_static: false, // Constructors are never static
            visibility: Visibility::Public,
            location: constructor.location.clone(),
        })
    }

    pub(super) fn infer_method(
        &mut self,
        method: &ResolvedHirMethod,
        has_parent: bool,
        has_fields: bool,
        has_capabilities: bool,
    ) -> Result<TastFunction, CompilerError> {
        self.current_function = Some(method.symbol_id);
        self.current_return_type = Some(self.hir_type_to_concrete(&method.return_type));
        self.current_return_hir_type = Some(method.return_type.clone());

        // Add parameters to type environment
        let mut tast_parameters = Vec::new();
        for (index, param) in method.parameters.iter().enumerate() {
            let param_type = self.hir_type_to_concrete(&param.param_type);
            self.type_env.insert(param.symbol_id, param_type.clone());
            self.list_behaviors
                .insert(param.symbol_id, param.list_behavior);

            tast_parameters.push(TastParameter {
                symbol_id: param.symbol_id,
                name: param.name.clone(),
                param_type,
                default_value: self.parameter_default(method.symbol_id, index),
                is_variadic: false,
                location: param.location.clone(),
            });
        }

        // Infer body
        let mut tast_body = self.infer_block(&method.body)?;
        if method.name != "constructor" {
            self.check_automatic_return(&mut tast_body, &method.return_type);
        }

        let declared_return_type = self.hir_type_to_concrete(&method.return_type);
        self.check_missing_return(
            "Method",
            &method.name,
            &declared_return_type,
            &tast_body,
            &method.location,
        );

        // Determine if method should be static based on class context.
        // For classes with inheritance OR instance fields OR declared capabilities:
        //   Always use instance methods.
        // - Inheritance: method signatures must match across the hierarchy.
        // - Fields: there is state for `this` to point at.
        // - Capabilities: `CallCapability` dispatch always passes a receiver as
        //   the first argument, so any method that might participate in a
        //   capability vtable slot must accept `this`. Marking such a method
        //   static drops the `this` parameter from the WASM signature; the
        //   dispatcher then leaves `this` unconsumed on the stack, breaking
        //   the `if (Result T)` block's stack invariant (COM001 fingerprints
        //   93df7710de8f / 40d63810 / f9b020dc / 8d4f74b1, 2026-07-19).
        //
        // For utility classes with no state and no capability role:
        //   Methods are static. This preserves the earlier fix for the
        //   body_uses_this() false-positive on sibling calls
        //   (CODEGEN_STACK_REMAINING fp df5b8c9b1021).
        //
        // `toString()` describes an object and is always an instance method:
        // `__instance_to_string` calls it on an instance of any class.
        let is_static =
            !(has_parent || has_fields || has_capabilities) && method.name != "toString";

        Ok(TastFunction {
            symbol_id: method.symbol_id,
            name: method.name.clone(),
            parameters: tast_parameters,
            return_type: declared_return_type,
            body: tast_body,
            generic_params: Vec::new(), // Would handle generics here
            constraints: Vec::new(),
            is_background: false, // Methods are typically not async
            is_static,
            visibility: self.visibility_of(method.symbol_id),
            location: method.location.clone(),
        })
    }

    /// A declaration outside a `public:` sub-section is private.
    pub(super) fn visibility_of(&self, symbol_id: SymbolId) -> Visibility {
        match self.symbol_table.get_symbol(symbol_id) {
            Some(symbol) if symbol.is_private => Visibility::Private,
            _ => Visibility::Public,
        }
    }

    /// A body whose last statement is an expression returns that value
    /// (automatic return, functions.md): it is checked against the declared
    /// return type exactly like `return <value>`, so `integer f()` ending in
    /// `"text"` is an error instead of a silent conversion.
    pub(super) fn check_automatic_return(&mut self, body: &mut TastBlock, declared: &HirType) {
        let declared_type = self.hir_type_to_concrete(declared);
        if matches!(declared_type, ConcreteType::Null | ConcreteType::Undefined) {
            return;
        }
        let Some(TastStatement::Expression {
            expression,
            location,
        }) = body.statements.last_mut()
        else {
            return;
        };
        if Self::is_runtime_call(expression, "__err_raise")
            || Self::is_runtime_call(expression, "__err_region_end")
        {
            return;
        }
        let line_location = location.clone();
        let location = Self::located_value(&expression.location, location);
        let role = self.return_role();
        self.require_assignable_as(expression, &declared_type, &location, role);
        self.fit_into_sized_integer(expression, declared);
        // Automatic return was removed (decision 2.5 of batch 2). A call of
        // a function the compiler or a plugin made (`__later_1_body()`, a
        // name users cannot write) ends code the compiler built itself.
        // The `api.*` call that ends a function split at a `later` is the
        // compiler's own too (later_cps.rs): users write it only as a
        // `later` value.
        let generated_call = match &expression.kind {
            TastExpressionKind::FunctionCall { function, .. } => matches!(
                &function.kind,
                TastExpressionKind::Variable { name, .. }
                    if name.starts_with('_') || name.starts_with("api.")
            ),
            TastExpressionKind::StaticMethodCall { class_name, .. } => class_name == "api",
            _ => false,
        };
        if !generated_call
            && !matches!(
                expression.expr_type,
                ConcreteType::Null | ConcreteType::Undefined
            )
        {
            let line_location = if line_location.line == 0 {
                location
            } else {
                line_location
            };
            self.report_automatic_return(&line_location);
        }
    }

    /// FUNC004: a non-void function or method must return a value on every
    /// path (semantic-rules.md §FUNC004, an error).
    pub(super) fn check_missing_return(
        &mut self,
        kind: &str,
        name: &str,
        declared_return_type: &ConcreteType,
        body: &TastBlock,
        location: &SourceLocation,
    ) {
        let is_void_return = matches!(
            declared_return_type,
            ConcreteType::Null | ConcreteType::Undefined
        );
        if is_void_return || Self::body_always_returns(body) {
            return;
        }
        self.errors.push(CompilerError::Validation {
            context: Box::new(
                crate::error::ErrorContext::new(
                    format!("{kind} '{name}' does not return a value on every path"),
                    Some(
                        "End every path with a return statement (or a final expression), or raise an error with error(...)"
                            .to_string(),
                    ),
                    crate::error::ErrorType::Validation,
                    Some(location.clone()),
                )
                .with_error_code("FUNC004"),
            ),
        });
    }

    /// Infer types for a class
    pub(super) fn infer_class(
        &mut self,
        class: &ResolvedHirClass,
    ) -> Result<TastClass, CompilerError> {
        self.current_class = Some(class.symbol_id);

        // Convert fields
        let mut tast_fields = Vec::new();
        for field in &class.fields {
            let field_type = self.hir_type_to_concrete(&field.field_type);

            let default_value = if let Some(init_expr) = &field.initializer {
                if let Some(empty) =
                    self.empty_collection_literal(init_expr, &field_type, &field.location)
                {
                    Some(empty)
                } else {
                    // The initializer is stored into the field like an
                    // assignment: none only into a `T?` field
                    // (type-system.md §8).
                    let mut value = self.infer_expression(init_expr)?;
                    let location = field.location.clone();
                    self.require_assignable_as(
                        &mut value,
                        &field_type,
                        &location,
                        AssignRole::Assignment {
                            name: Some(field.name.clone()),
                        },
                    );
                    // A constant must fit the field's sized integer type
                    // (type-system.md, "A value must fit its integer type").
                    self.fit_into_sized_integer(&mut value, &field.field_type);
                    Some(value)
                }
            } else {
                None
            };

            tast_fields.push(TastField {
                symbol_id: field.symbol_id,
                name: field.name.clone(),
                field_type,
                default_value,
                is_static: false, // ResolvedHirField doesn't have is_static field
                visibility: self.visibility_of(field.symbol_id),
                location: field.location.clone(),
            });
        }

        // Convert constructors — errors propagate like a method's do.
        let mut tast_constructors = Vec::new();
        if let Some(constructor) = &class.constructor {
            tast_constructors.push(self.infer_constructor(constructor, class.symbol_id)?);
        }

        // Convert methods — propagate errors so codegen never sees a missing method body.
        let mut tast_methods = Vec::new();
        // A class with subclasses passes `this` like its subclasses do: a
        // call bound to its method may run an override (`CallVirtual`).
        let in_hierarchy = class.parent.is_some()
            || self.symbol_table.all_symbols().values().any(|symbol| {
                matches!(symbol.kind, SymbolKind::Class { parent: Some(p), .. } if p == class.symbol_id)
            });
        let has_fields = !class.fields.is_empty();
        let has_capabilities = !class.capabilities.is_empty();
        for method in &class.methods {
            match self.infer_method(method, in_hierarchy, has_fields, has_capabilities) {
                Ok(tast_method) => tast_methods.push(tast_method),
                Err(e) => {
                    tracing::warn!(
                        class = %class.name,
                        method = %method.name,
                        error = ?e,
                        "Method type inference failed — propagating error"
                    );
                    return Err(e);
                }
            }
        }

        // Type-check always: block expressions — each must be boolean.
        // Re-enter the class scope so field names are visible.
        self.current_class = Some(class.symbol_id);
        let mut tast_invariants: Vec<crate::ast::SourcedCondition<TastExpression>> = Vec::new();
        for invariant in &class.invariants {
            match self.infer_expression(&invariant.condition) {
                Ok(tast_expr) => {
                    if tast_expr.expr_type != ConcreteType::Boolean
                        && tast_expr.expr_type != ConcreteType::Unknown
                    {
                        return Err(CompilerError::Type {
                            context: Box::new(
                                crate::error::ErrorContext::new(
                                    format!(
                                        "always: condition must be boolean, found {}",
                                        tast_expr.expr_type
                                    ),
                                    None,
                                    crate::error::ErrorType::Type,
                                    Some(class.location.clone()),
                                )
                                .with_error_code("CLASS006"),
                            ),
                        });
                    }
                    tast_invariants.push(crate::ast::SourcedCondition {
                        condition: tast_expr,
                        text: invariant.text.clone(),
                        line: invariant.line,
                    });
                }
                Err(e) => return Err(e),
            }
        }

        self.current_class = None;

        Ok(TastClass {
            symbol_id: class.symbol_id,
            name: class.name.clone(),
            fields: tast_fields,
            methods: tast_methods,
            constructors: tast_constructors, // Now properly populated
            parent_class: class.parent,
            // Classes carry no visibility; their members do.
            visibility: Visibility::Public,
            invariants: tast_invariants,
            location: class.location.clone(),
        })
    }

    /// Type-check state block and all its declarations
    pub(super) fn infer_state_block(
        &mut self,
        state_block: &ResolvedHirStateBlock,
    ) -> Result<TastStateBlock, CompilerError> {
        let mut tast_declarations = Vec::new();

        for decl in &state_block.declarations {
            // Symbol ID already resolved
            let symbol_id = decl.symbol_id;

            // Convert HIR type to concrete type
            let state_type = self.hir_type_to_concrete(&decl.state_type);

            // Type-check the initializer expression
            let mut initializer = self.infer_expression(&decl.initializer)?;

            // none only initializes a `T?` state variable (type-system.md §8).
            if initializer.expr_type == ConcreteType::Null
                && !ConstraintSolver::accepts_none(&state_type)
            {
                return Err(ConstraintSolver::none_into_plain(
                    &state_type.source_name(Some(self.symbol_table)),
                    &decl.location,
                ));
            }

            // Verify initializer type matches declared type
            if !initializer.expr_type.is_assignable_to(&state_type) {
                return Err(CompilerError::type_error_with_code(
                    format!(
                        "Type mismatch in state variable '{}': expected {}, found {}",
                        decl.name, state_type, initializer.expr_type
                    ),
                    Some(format!(
                        "Consider changing the initializer to match type {}",
                        state_type
                    )),
                    Some(decl.location.clone()),
                    "SEM017",
                ));
            }
            // A constant must fit the state variable's sized integer type
            // (type-system.md, "A value must fit its integer type").
            if initializer.location.line == 0 {
                initializer.location = decl.location.clone();
            }
            self.fit_into_sized_integer(&mut initializer, &decl.state_type);

            tast_declarations.push(TastStateDeclaration {
                symbol_id,
                name: decl.name.clone(),
                state_type,
                initializer,
                location: decl.location.clone(),
            });
        }

        // STATE003 — Circular dependency detection (spec/semantic-rules.md STATE003).
        // Build a dependency graph: computed symbol_id → set of computed symbol_ids
        // referenced in its body. Then run DFS cycle detection.
        {
            use std::collections::{HashMap, HashSet};

            // Map computed symbol_id → name (for error messages)
            let id_to_name: HashMap<SymbolId, &str> = state_block
                .computed
                .iter()
                .map(|c| (c.symbol_id, c.name.as_str()))
                .collect();

            let computed_ids: HashSet<SymbolId> =
                state_block.computed.iter().map(|c| c.symbol_id).collect();

            // Collect all symbol IDs referenced in a block (recursive helper via closure)
            fn collect_refs_expr(
                expr: &crate::resolver::ResolvedHirExpression,
                out: &mut std::collections::HashSet<SymbolId>,
            ) {
                use crate::resolver::ResolvedHirExpression::*;
                match expr {
                    Variable { symbol_id, .. } => {
                        out.insert(*symbol_id);
                    }
                    BinaryOp { left, right, .. } => {
                        collect_refs_expr(left, out);
                        collect_refs_expr(right, out);
                    }
                    UnaryOp { operand, .. } => {
                        collect_refs_expr(operand, out);
                    }
                    Call { arguments, .. } => {
                        for a in arguments {
                            collect_refs_expr(a, out);
                        }
                    }
                    MethodCall {
                        receiver,
                        arguments,
                        ..
                    } => {
                        collect_refs_expr(receiver, out);
                        for a in arguments {
                            collect_refs_expr(a, out);
                        }
                    }
                    StaticMethodCall { arguments, .. } => {
                        for a in arguments {
                            collect_refs_expr(a, out);
                        }
                    }
                    FieldAccess { object, .. } => {
                        collect_refs_expr(object, out);
                    }
                    Index { array, index, .. } => {
                        collect_refs_expr(array, out);
                        collect_refs_expr(index, out);
                    }
                    Conditional {
                        condition,
                        then_expr,
                        else_expr,
                        ..
                    } => {
                        collect_refs_expr(condition, out);
                        collect_refs_expr(then_expr, out);
                        collect_refs_expr(else_expr, out);
                    }
                    Array { elements, .. } => {
                        for e in elements {
                            collect_refs_expr(e, out);
                        }
                    }
                    Constructor { arguments, .. } => {
                        for a in arguments {
                            collect_refs_expr(a, out);
                        }
                    }
                    OnError {
                        expression,
                        fallback,
                        ..
                    } => {
                        collect_refs_expr(expression, out);
                        collect_refs_expr(fallback, out);
                    }
                    Cast { expression, .. } => collect_refs_expr(expression, out),
                    Range {
                        start, end, step, ..
                    } => {
                        collect_refs_expr(start, out);
                        collect_refs_expr(end, out);
                        if let Some(s) = step {
                            collect_refs_expr(s, out);
                        }
                    }
                    BaseCall { arguments, .. } => {
                        for a in arguments {
                            collect_refs_expr(a, out);
                        }
                    }
                    _ => {}
                }
            }

            fn collect_refs_block(
                block: &crate::resolver::ResolvedHirBlock,
                out: &mut std::collections::HashSet<SymbolId>,
            ) {
                use crate::resolver::ResolvedHirStatement::*;
                for stmt in &block.statements {
                    match stmt {
                        Expression { expression, .. } => collect_refs_expr(expression, out),
                        Assignment { value, .. } => collect_refs_expr(value, out),
                        Return { value: Some(v), .. } => collect_refs_expr(v, out),
                        Return { value: None, .. } => {}
                        If {
                            condition,
                            then_branch,
                            else_branch,
                            ..
                        } => {
                            collect_refs_expr(condition, out);
                            collect_refs_block(then_branch, out);
                            if let Some(b) = else_branch {
                                collect_refs_block(b, out);
                            }
                        }
                        For { iterable, body, .. } => {
                            collect_refs_expr(iterable, out);
                            collect_refs_block(body, out);
                        }
                        While {
                            condition, body, ..
                        } => {
                            collect_refs_expr(condition, out);
                            collect_refs_block(body, out);
                        }
                        Print { expression, .. } => collect_refs_expr(expression, out),
                        VariableDeclaration {
                            initializer: Some(init),
                            ..
                        } => collect_refs_expr(init, out),
                        LaterAssignment { expression, .. } => collect_refs_expr(expression, out),
                        Background { expression, .. } => collect_refs_expr(expression, out),
                        Require { condition, .. } => collect_refs_expr(condition, out),
                        _ => {}
                    }
                }
            }

            // Build dependency edges: only edges to other computed state symbols
            let mut deps: HashMap<SymbolId, HashSet<SymbolId>> = HashMap::new();
            for comp in &state_block.computed {
                let mut refs = HashSet::new();
                collect_refs_block(&comp.body, &mut refs);
                let computed_deps: HashSet<SymbolId> =
                    refs.intersection(&computed_ids).cloned().collect();
                deps.insert(comp.symbol_id, computed_deps);
            }

            // DFS cycle detection with full cycle path tracking.
            // Uses the standard 3-color algorithm:
            //   white (not in map) = unvisited
            //   grey  (1)          = on the current DFS recursion stack
            //   black (2)          = fully explored
            //
            // When a back-edge is found (grey → grey), we extract the cycle by
            // finding the slice of `path` from the repeated node to the current
            // position.  This gives the complete cycle for the error message, e.g.
            // "a → b → c → a".
            let mut color: HashMap<SymbolId, u8> = HashMap::new();
            // Records the full cycle path when one is found (the cycle slice is
            // inclusive of the starting node at both ends).
            let mut cycle_path: Option<Vec<SymbolId>> = None;

            fn dfs_with_path(
                node: SymbolId,
                deps: &HashMap<SymbolId, HashSet<SymbolId>>,
                color: &mut HashMap<SymbolId, u8>,
                path: &mut Vec<SymbolId>,
                cycle_path: &mut Option<Vec<SymbolId>>,
            ) {
                if color.get(&node) == Some(&2) {
                    // Already fully explored — no cycle via this node.
                    return;
                }
                if color.get(&node) == Some(&1) {
                    // Back-edge: `node` is already on the current recursion stack.
                    // Extract the cycle from `path`.
                    if cycle_path.is_none() {
                        if let Some(start_pos) = path.iter().position(|&id| id == node) {
                            let mut cycle = path[start_pos..].to_vec();
                            cycle.push(node); // close the cycle: a → b → ... → a
                            *cycle_path = Some(cycle);
                        }
                    }
                    return;
                }
                color.insert(node, 1); // mark grey
                path.push(node);
                if let Some(children) = deps.get(&node) {
                    // Sort children for deterministic error messages.
                    let mut sorted_children: Vec<SymbolId> = children.iter().cloned().collect();
                    sorted_children.sort_by_key(|id| id.0);
                    for child in sorted_children {
                        if cycle_path.is_some() {
                            break;
                        }
                        dfs_with_path(child, deps, color, path, cycle_path);
                    }
                }
                path.pop();
                color.insert(node, 2); // mark black
            }

            let mut path: Vec<SymbolId> = Vec::new();
            for comp in &state_block.computed {
                if color.get(&comp.symbol_id) != Some(&2) {
                    dfs_with_path(
                        comp.symbol_id,
                        &deps,
                        &mut color,
                        &mut path,
                        &mut cycle_path,
                    );
                }
                if cycle_path.is_some() {
                    break;
                }
            }

            if let Some(cycle) = cycle_path {
                // Build the human-readable path string: "a → b → c → a"
                let path_str = cycle
                    .iter()
                    .map(|id| id_to_name.get(id).copied().unwrap_or("unknown").to_string())
                    .collect::<Vec<_>>()
                    .join(" → ");

                let first_id = cycle[0];
                let location = state_block
                    .computed
                    .iter()
                    .find(|c| c.symbol_id == first_id)
                    .map(|c| c.location.clone());

                self.errors.push(CompilerError::Validation {
                    context: Box::new(
                        crate::error::ErrorContext::new(
                            // Wording of decision 1.10 (STA-15); the chain
                            // stays in the help.
                            format!(
                                "Circular dependency in computed state: '{}' depends on itself",
                                id_to_name.get(&first_id).copied().unwrap_or("unknown")
                            ),
                            Some(format!(
                                "the chain is {}; computed state variables cannot form dependency cycles",
                                path_str
                            )),
                            crate::error::ErrorType::Validation,
                            location,
                        )
                        .with_severity(crate::error::ErrorSeverity::Error)
                        .with_error_code("STATE003"),
                    ),
                });
            }
        }

        // Type-check computed state declarations.
        //
        // For each computed declaration we open a fresh block scope, infer the
        // body statements, and then verify that the final return statement (if
        // explicitly present) matches the declared computed type.
        let mut tast_computed: Vec<TastComputedDeclaration> = Vec::new();
        for comp in &state_block.computed {
            let computed_type = self.hir_type_to_concrete(&comp.computed_type);

            // Make the computed type visible so that return-type checking inside
            // the body has a target to validate against.
            self.type_env.insert(comp.symbol_id, computed_type.clone());

            // Infer the body in a fresh scope.
            let tast_body = self.infer_block_with_expected_return(
                &comp.body,
                Some(&computed_type),
                &comp.name,
                &comp.location,
            )?;

            self.check_computed_changes_no_state(&comp.name, &tast_body.statements);

            tast_computed.push(TastComputedDeclaration {
                symbol_id: comp.symbol_id,
                name: comp.name.clone(),
                computed_type,
                body: tast_body,
                location: comp.location.clone(),
            });
        }

        // Type-check the state's `always:` invariants (decision 3.4)
        let mut tast_rules = Vec::new();
        for sourced_rule in &state_block.rules {
            let rule = self.infer_expression(&sourced_rule.condition)?;

            // Each condition must be a boolean expression (semantic-rules.md
            // STATE005).
            if rule.expr_type != ConcreteType::Boolean
                && rule.expr_type != ConcreteType::Unknown
                && rule.expr_type != ConcreteType::Any
            {
                self.errors.push(CompilerError::Validation {
                    context: Box::new(
                        crate::error::ErrorContext::new(
                            format!(
                                "A state `always:` condition must be true or false, found {}",
                                rule.expr_type
                            ),
                            Some(
                                "Each line of the state's always: block is a condition".to_string(),
                            ),
                            crate::error::ErrorType::Validation,
                            Some(rule.location.clone()),
                        )
                        .with_severity(crate::error::ErrorSeverity::Error)
                        .with_error_code("STATE008"),
                    ),
                });
            }

            tast_rules.push(crate::ast::SourcedCondition {
                condition: rule,
                text: sourced_rule.text.clone(),
                line: sourced_rule.line,
            });
        }

        Ok(TastStateBlock {
            declarations: tast_declarations,
            computed: tast_computed,
            rules: tast_rules,
            location: state_block.location.clone(),
        })
    }
}
