//! Blocks and statements.

use super::TypeInference;
use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::hir::HirType;
use crate::resolver::{
    ResolvedHirBlock, ResolvedHirExpression, ResolvedHirLValue, ResolvedHirStatement, SymbolId,
    SymbolKind,
};
use crate::typechecker::tast::{
    AssignRole, ConcreteType, TastBlock, TastExpression, TastExpressionKind, TastStatement,
    TypeConstraint,
};

impl<'a> TypeInference<'a> {
    /// Infer types for a block
    pub(super) fn infer_block(
        &mut self,
        block: &ResolvedHirBlock,
    ) -> Result<TastBlock, CompilerError> {
        let mut tast_statements = Vec::new();
        // Start with Undefined return type (void blocks)
        // Only the last expression statement will update this
        let mut block_return_type = ConcreteType::Undefined;

        let statement_count = block.statements.len();
        for (i, statement) in block.statements.iter().enumerate() {
            self.pending_list_behavior =
                Self::declared_list_behavior(statement, block.statements.get(i + 1));
            let tast_statement = self.infer_statement(statement)?;
            let is_last_statement = i == statement_count - 1;

            // Update block return type based on statement
            match &tast_statement {
                TastStatement::Return { return_type, .. } => {
                    block_return_type = return_type.clone();
                }
                TastStatement::Expression { expression, .. }
                    // Only the LAST expression statement becomes the block's return type
                    // Other expression statements are discarded (will need DROP in codegen)
                    if is_last_statement =>
                {
                    block_return_type = expression.expr_type.clone();
                }
                TastStatement::If {
                    result_type,
                    then_block,
                    else_block,
                    ..
                } => {
                    // If statement can produce a value when both branches return
                    // Check if the branches contain return statements
                    let then_returns = !matches!(then_block.return_type, ConcreteType::Undefined);
                    let else_returns = else_block
                        .as_ref()
                        .map(|b| !matches!(b.return_type, ConcreteType::Undefined))
                        .unwrap_or(false);

                    // If both branches return, use the result_type
                    // If only one branch returns, use that branch's return type
                    // Null/Undefined/Unknown result_type means one or both branches are void
                    // (bare return or no value). Fall through to per-branch logic so we don't
                    // incorrectly infer a non-void return type for a void function.
                    if then_returns || else_returns {
                        if !matches!(
                            result_type,
                            ConcreteType::Null | ConcreteType::Undefined | ConcreteType::Unknown
                        ) {
                            block_return_type = result_type.clone();
                        } else if then_returns {
                            block_return_type = then_block.return_type.clone();
                        } else if else_returns {
                            // Safe: else_returns is only true when else_block is Some
                            block_return_type = else_block
                                .as_ref()
                                .expect("else_block must exist when else_returns is true")
                                .return_type
                                .clone();
                        }
                    }
                }
                _ => {}
            }

            tast_statements.push(tast_statement);
        }

        Ok(TastBlock {
            statements: tast_statements,
            scope_id: crate::resolver::symbol_table::ScopeId(0), // ResolvedHirBlock doesn't track scope_id
            return_type: block_return_type,
            location: block.location.clone(),
        })
    }

    /// The state variable `expression` names, if it is a plain state read.
    pub(super) fn state_variable_name(&self, expression: &TastExpression) -> Option<String> {
        let TastExpressionKind::Variable { symbol_id, name } = &expression.kind else {
            return None;
        };
        matches!(
            self.symbol_table.get_symbol(*symbol_id).map(|s| &s.kind),
            Some(SymbolKind::StateVariable { .. })
        )
        .then(|| name.clone())
    }

    /// STATE006: reading a computed value never changes the program, so its
    /// body may not assign, reset or change state in place (decision
    /// STA-14).
    pub(super) fn check_computed_changes_no_state(
        &mut self,
        computed: &str,
        statements: &[TastStatement],
    ) {
        for statement in statements {
            let change = match statement {
                TastStatement::Assignment {
                    target, location, ..
                } => {
                    let base = match &target.kind {
                        TastExpressionKind::ArrayAccess { array, .. } => array.as_ref(),
                        TastExpressionKind::PropertyAccess { object, .. } => object.as_ref(),
                        _ => target,
                    };
                    self.state_variable_name(base)
                        .map(|name| (name, location.clone()))
                }
                TastStatement::Expression {
                    expression,
                    location,
                } => match &expression.kind {
                    TastExpressionKind::MethodCall {
                        receiver,
                        method_name,
                        ..
                    } if crate::typechecker::tast::is_in_place_method(method_name) => self
                        .state_variable_name(receiver)
                        .map(|name| (name, location.clone())),
                    _ => None,
                },
                TastStatement::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    self.check_computed_changes_no_state(computed, &then_block.statements);
                    if let Some(else_block) = else_block {
                        self.check_computed_changes_no_state(computed, &else_block.statements);
                    }
                    None
                }
                TastStatement::For { body, .. } | TastStatement::While { body, .. } => {
                    self.check_computed_changes_no_state(computed, &body.statements);
                    None
                }
                _ => None,
            };
            if let Some((name, location)) = change {
                self.errors.push(CompilerError::semantic_error_with_code(
                    format!(
                        "Computed state '{}' changes state variable '{}'",
                        computed, name
                    ),
                    Some(
                        "A computed value only reads state: change the state in a function \
                         and let the computed value read it"
                            .to_string(),
                    ),
                    Some(location),
                    "STATE009",
                ));
            }
        }
    }

    /// Where a computed body gives its value: its last `return` (or final
    /// expression), else the computed declaration.
    pub(super) fn computed_result_location(
        body: &TastBlock,
        declaration: &SourceLocation,
    ) -> SourceLocation {
        let result = body
            .statements
            .iter()
            .rev()
            .find_map(|statement| match statement {
                TastStatement::Return {
                    value, location, ..
                } => Some(
                    value
                        .as_ref()
                        .map(|value| Self::located_value(&value.location, location))
                        .unwrap_or_else(|| location.clone()),
                ),
                TastStatement::Expression {
                    expression,
                    location,
                } => Some(Self::located_value(&expression.location, location)),
                _ => None,
            });
        match result {
            Some(location) if location.line != 0 => location,
            _ => declaration.clone(),
        }
    }

    /// Infer types for a block while checking that explicit `return` statements
    /// match the expected return type `expected`.
    ///
    /// This is used for computed state bodies where the declared type must be
    /// consistent with every `return` in the body.  When `expected` is `None`
    /// the check is skipped (behaves identically to `infer_block`).
    pub(super) fn infer_block_with_expected_return(
        &mut self,
        block: &ResolvedHirBlock,
        expected: Option<&ConcreteType>,
        context_name: &str,
        declaration: &SourceLocation,
    ) -> Result<TastBlock, CompilerError> {
        let tast_block = self.infer_block(block)?;

        // A computed body gives its value with `return` like a function
        // (decision 2.5 of batch 2, STA-13): a last line that is a value is
        // the old automatic return.
        if expected.is_some() {
            if let Some(TastStatement::Expression {
                expression,
                location,
            }) = tast_block.statements.last()
            {
                if !matches!(
                    expression.expr_type,
                    ConcreteType::Null | ConcreteType::Undefined
                ) {
                    let at = if location.line == 0 {
                        expression.location.clone()
                    } else {
                        location.clone()
                    };
                    self.report_automatic_return(&at);
                }
            }
        }

        // Validate that every explicit return inside the block is compatible with
        // the expected type.  We only need to check the top-level return_type
        // recorded on the block itself because `infer_block` propagates the last
        // return upward.
        if let Some(expected_ty) = expected {
            let actual = &tast_block.return_type;
            // Undefined means the block has no return statement at all — skip check
            // so the rest of the pipeline proceeds.
            // STATE003: Computed state return type must match declared type.
            // spec/semantic-rules.md STATE003: "The last expression (or explicit return)
            // in a computed state body must be assignable to the computed variable's
            // declared type." This is a compile-time error.
            if *actual != ConcreteType::Undefined
                && *actual != ConcreteType::Unknown
                && *actual != ConcreteType::Any
                && !actual.is_assignable_to(expected_ty)
            {
                self.errors.push(CompilerError::Validation {
                    context: Box::new(
                        crate::error::ErrorContext::new(
                            format!(
                                "Computed state '{}' body returns {}, expected {}",
                                context_name, actual, expected_ty
                            ),
                            Some(format!(
                                "Change the return expression to match the declared type {}",
                                expected_ty
                            )),
                            Some(Self::computed_result_location(&tast_block, declaration)),
                        )
                        .with_severity(crate::error::ErrorSeverity::Error)
                        .with_error_code("STATE003"),
                    ),
                });
            }
        }

        Ok(tast_block)
    }

    /// Infer types for a statement
    pub(super) fn infer_statement(
        &mut self,
        statement: &ResolvedHirStatement,
    ) -> Result<TastStatement, CompilerError> {
        // Recursion depth guard to prevent stack overflow
        if self.recursion_depth > 1000 {
            return Err(CompilerError::type_error(
                "Maximum recursion depth exceeded in statement inference",
                Some("This might indicate a circular dependency".to_string()),
                None,
            ));
        }

        self.recursion_depth += 1;
        let saved_statement_location = self.statement_location.clone();
        if let Some(location) = Self::statement_location_of(statement) {
            if location.line != 0 {
                self.statement_location = Some(location.clone());
            }
        }
        let result = self.infer_statement_kind(statement);
        self.statement_location = saved_statement_location;
        self.recursion_depth -= 1;
        result
    }

    /// The source location of a statement.
    pub(super) fn statement_location_of(
        statement: &ResolvedHirStatement,
    ) -> Option<&SourceLocation> {
        match statement {
            ResolvedHirStatement::VariableDeclaration { location, .. }
            | ResolvedHirStatement::Assignment { location, .. }
            | ResolvedHirStatement::Expression { location, .. }
            | ResolvedHirStatement::Return { location, .. }
            | ResolvedHirStatement::If { location, .. }
            | ResolvedHirStatement::For { location, .. }
            | ResolvedHirStatement::While { location, .. }
            | ResolvedHirStatement::Break { location }
            | ResolvedHirStatement::Continue { location }
            | ResolvedHirStatement::Print { location, .. }
            | ResolvedHirStatement::LaterAssignment { location, .. }
            | ResolvedHirStatement::Background { location, .. }
            | ResolvedHirStatement::Require { location, .. }
            | ResolvedHirStatement::Ensure { location, .. } => Some(location),
        }
    }

    /// `location`, or the enclosing statement's location when `location`
    /// carries no position.
    pub(super) fn located(&self, location: &SourceLocation) -> SourceLocation {
        match &self.statement_location {
            Some(statement) if location.line == 0 => statement.clone(),
            _ => location.clone(),
        }
    }

    /// Infer one statement (see `infer_statement`).
    pub(super) fn infer_statement_kind(
        &mut self,
        statement: &ResolvedHirStatement,
    ) -> Result<TastStatement, CompilerError> {
        match statement {
            ResolvedHirStatement::Expression {
                expression,
                location,
            } => self.infer_expression_statement(expression, location),

            ResolvedHirStatement::VariableDeclaration {
                symbol_id,
                name,
                var_type,
                initializer,
                location,
            } => self.infer_variable_declaration(symbol_id, name, var_type, initializer, location),

            ResolvedHirStatement::Return { value, location } => self.infer_return(value, location),

            ResolvedHirStatement::Print {
                expression,
                newline,
                location,
            } => self.infer_print(expression, newline, location),

            ResolvedHirStatement::If {
                condition,
                then_branch,
                else_branch,
                location,
            } => self.infer_if(condition, then_branch, else_branch, location),

            ResolvedHirStatement::For {
                variable,
                variable_symbol_id,
                iterable,
                body,
                location,
            } => self.infer_for(variable, variable_symbol_id, iterable, body, location),

            ResolvedHirStatement::While {
                condition,
                body,
                location,
            } => self.infer_while(condition, body, location),

            ResolvedHirStatement::Assignment {
                target,
                value,
                location,
            } => self.infer_assignment(target, value, location),

            ResolvedHirStatement::LaterAssignment {
                variable,
                symbol_id,
                declared_type,
                expression,
                location,
            } => self.infer_later_assignment(
                variable,
                symbol_id,
                declared_type,
                expression,
                location,
            ),

            ResolvedHirStatement::Background {
                expression,
                handler,
                location,
            } => self.infer_background(expression, handler, location),

            ResolvedHirStatement::Break { location } => Ok(TastStatement::Break {
                location: location.clone(),
            }),

            ResolvedHirStatement::Continue { location } => Ok(TastStatement::Continue {
                location: location.clone(),
            }),

            ResolvedHirStatement::Require {
                condition,
                condition_text,
                location,
            } => self.infer_require(condition, condition_text, location),

            ResolvedHirStatement::Ensure {
                condition,
                condition_text,
                location,
            } => self.infer_ensure(condition, condition_text, location),
        }
    }

    /// An expression used as a statement.
    fn infer_expression_statement(
        &mut self,
        expression: &ResolvedHirExpression,
        location: &SourceLocation,
    ) -> Result<TastStatement, CompilerError> {
        let tast_expression = self.infer_expression(expression)?;
        // APB-01 (batch 3, Third way): only a target with no result
        // heads an apply block; a dropped result is a mistake.
        if let Some(target) = crate::hir::apply_block_sites::target_at(location) {
            if !matches!(
                tast_expression.expr_type,
                ConcreteType::Null | ConcreteType::Undefined | ConcreteType::Unknown
            ) {
                self.errors.push(CompilerError::type_error_with_code(
                    format!(
                        "`{}:` returns {}, so it cannot head an apply block: each result would be dropped",
                        target,
                        tast_expression.expr_type.source_name(Some(self.symbol_table))
                    ),
                    Some(format!(
                        "call `{}(...)` where its result is used, one call per value",
                        target
                    )),
                    Some(location.clone()),
                    "SEM001",
                ));
            }
        }
        Ok(TastStatement::Expression {
            expression: tast_expression,
            location: location.clone(),
        })
    }

    /// `T name = value`: the initializer is checked against the declared type.
    fn infer_variable_declaration(
        &mut self,
        symbol_id: &SymbolId,
        name: &str,
        var_type: &HirType,
        initializer: &Option<ResolvedHirExpression>,
        location: &SourceLocation,
    ) -> Result<TastStatement, CompilerError> {
        let declared_type = self.hir_type_to_concrete(var_type);
        let tast_initializer = if let Some(init_expr) = initializer {
            // none (alias null) initializes only a `T?` or an `any`
            // (type-system.md §8); `require_assignable` below reports
            // `string s = none`.
            let tast_init = if let Some(empty) =
                self.empty_collection_literal(init_expr, &declared_type, location)
            {
                empty
            } else {
                // Normal inference for non-empty literals
                self.expect_list_literal_target(init_expr, &declared_type);
                let mut tast_init = self.infer_expression(init_expr)?;

                // Widen literal type to match a sized integer destination so the MIR
                // builder emits the correct constant width. Without this, an
                // `integer:64 x = 9223372036854775807` literal keeps the typechecker's
                // default `ConcreteType::Integer` tag and codegen narrows it to i32 in
                // `load_constant`, truncating the high bits.
                Self::widen_literal_to_declared_type(&mut tast_init, &declared_type);
                self.fit_to_expected_type(&mut tast_init, &declared_type);

                // Add constraint that initializer type matches declared type.
                // SEM004: If a declared type annotation is provably incompatible
                // with the inferred type (e.g. integer x = "hello"), emit SEM004.
                // Unknown/Any/Undefined types are excluded because they participate
                // in error-recovery and late-binding paths.
                tracing::debug!(
                    "DEBUG CONSTRAINT: VariableDecl '{}' at line {} - left={:?}, right={:?}",
                    name,
                    location.line,
                    tast_init.expr_type,
                    declared_type
                );
                let init_ty = &tast_init.expr_type;
                let declared_ty = &declared_type;
                // A `T?` initializer is reported by the assignability
                // check below (it may be none), not as SEM004.
                let types_are_concrete = !matches!(
                    init_ty,
                    ConcreteType::Unknown
                        | ConcreteType::Undefined
                        | ConcreteType::Any
                        | ConcreteType::Generic { .. }
                        | ConcreteType::Optional(_)
                ) && !matches!(
                    declared_ty,
                    ConcreteType::Unknown
                        | ConcreteType::Undefined
                        | ConcreteType::Any
                        | ConcreteType::Generic { .. }
                        | ConcreteType::Optional(_)
                );
                // For class types, also allow subclass → parent assignment
                // (polymorphism), also as the element type of a list
                // (`list<Dog>` → `list<Animal>`, type-system.md §10).
                let class_subtype_ok = self.class_subtype_assignable(init_ty, declared_ty);
                // An integer constant stored into a sized integer is
                // range-checked instead ("... does not fit in ...",
                // `fit_into_sized_integer`).
                let integer_constant_into_sized = Self::integer_constant(&tast_init).is_some()
                    && Self::integer_range(var_type).is_some();
                if types_are_concrete
                    && !init_ty.is_assignable_to(declared_ty)
                    && !class_subtype_ok
                    && !integer_constant_into_sized
                {
                    // SEM001: the initializer's type is not assignable to
                    // the declared type (semantic-rules.md SEM001,
                    // "Variable assignment"). Types are named as the
                    // source writes them, never by internal symbol id.
                    let declared_name = declared_ty.source_name(Some(self.symbol_table));
                    let init_name = init_ty.source_name(Some(self.symbol_table));
                    self.errors.push(CompilerError::Validation {
                        context: Box::new(
                            crate::error::ErrorContext::new(
                                format!(
                                    "Type annotation '{}' contradicts the inferred type '{}' for variable '{}'",
                                    declared_name, init_name, name
                                ),
                                Some(format!(
                                    "Change the type annotation to '{}' or change the initializer to produce a '{}'",
                                    init_name, declared_name
                                )),
                                Some(location.clone()),
                            )
                            .with_error_code("SEM001"),
                        ),
                    });
                } else {
                    self.require_assignable_as(
                        &mut tast_init,
                        &declared_type,
                        location,
                        AssignRole::Assignment {
                            name: Some(name.to_string()),
                        },
                    );
                    self.fit_into_sized_integer(&mut tast_init, var_type);
                }

                tast_init
            };

            Some(tast_init)
        } else {
            None
        };

        // The variable has its declared type: a `T?` initializer
        // stored into a plain `T` was reported above.
        let effective_type = declared_type;

        // Add variable to type environment
        self.type_env.insert(*symbol_id, effective_type.clone());
        if let Some(declared) = self.pending_list_behavior.take() {
            self.list_behaviors.insert(*symbol_id, declared);
            if let Some(init) = &tast_initializer {
                self.check_list_behavior_store(declared, init, location);
            }
        }

        Ok(TastStatement::VariableDeclaration {
            symbol_id: *symbol_id,
            name: name.to_string(),
            var_type: effective_type,
            initializer: tast_initializer,
            is_mutable: false, // ResolvedHirStatement doesn't track mutability
            location: location.clone(),
        })
    }

    /// `return` with or without a value, checked against the declared return type.
    fn infer_return(
        &mut self,
        value: &Option<ResolvedHirExpression>,
        location: &SourceLocation,
    ) -> Result<TastStatement, CompilerError> {
        // An empty `[]` / `{}` takes the declared return type, as in a
        // declaration.
        let empty_literal = match (value, self.current_return_type.clone()) {
            (Some(_), Some(ConcreteType::Null | ConcreteType::Undefined)) => None,
            (Some(return_expr), Some(expected)) => {
                self.empty_collection_literal(return_expr, &expected, location)
            }
            _ => None,
        };
        let return_type = if let Some(empty) = empty_literal {
            Some(empty)
        } else if let Some(return_expr) = value {
            let mut tast_expr = self.infer_expression(return_expr)?;

            // The returned value must be assignable to the declared
            // return type; a `void` method returns no value.
            match self.current_return_type.clone() {
                Some(ConcreteType::Null | ConcreteType::Undefined)
                    if !matches!(
                        tast_expr.expr_type,
                        ConcreteType::Null | ConcreteType::Undefined | ConcreteType::Unknown
                    ) =>
                {
                    let in_start = matches!(
                        self.return_role(),
                        AssignRole::Return { ref function } if function == "start"
                    );
                    if in_start {
                        // FUNC007 (decision 1.10, FUN-01): `start:`
                        // returns no value; a bare `return` ends it.
                        self.errors.push(CompilerError::type_error_with_code(
                            "`start:` returns no value",
                            Some(
                                "this return gives a value: write `return` without one".to_string(),
                            ),
                            Some(location.clone()),
                            "FUNC007",
                        ));
                    } else {
                        self.errors.push(CompilerError::type_error(
                            format!(
                                "A void function cannot return a value (got {})",
                                tast_expr.expr_type.source_name(Some(self.symbol_table))
                            ),
                            Some(
                                "Declare the return type, or write `return` without a value"
                                    .to_string(),
                            ),
                            Some(location.clone()),
                        ));
                    }
                }
                Some(expected_return_type) => {
                    let role = self.return_role();
                    self.require_assignable_as(
                        &mut tast_expr,
                        &expected_return_type,
                        location,
                        role,
                    );
                    if let Some(declared) = self.current_return_hir_type.clone() {
                        self.fit_into_sized_integer(&mut tast_expr, &declared);
                    }
                }
                None => {}
            }

            Some(tast_expr)
        } else {
            // Void return
            if let Some(expected_return_type) = &self.current_return_type {
                self.add_constraint(TypeConstraint::Equality {
                    left: ConcreteType::Null,
                    right: expected_return_type.clone(),
                    location: location.clone(),
                });
            }
            None
        };

        let return_expr_type = return_type
            .as_ref()
            .map(|e| e.expr_type.clone())
            .unwrap_or(ConcreteType::Null);

        Ok(TastStatement::Return {
            value: return_type,
            return_type: return_expr_type,
            location: location.clone(),
        })
    }

    /// `print` / `printl`: any value but `bytes` prints.
    fn infer_print(
        &mut self,
        expression: &ResolvedHirExpression,
        newline: &bool,
        location: &SourceLocation,
    ) -> Result<TastStatement, CompilerError> {
        let tast_expression = self.infer_expression(expression)?;
        if tast_expression.expr_type == ConcreteType::Bytes {
            return Err(self.bytes_have_no_text(location));
        }

        // Print statements should work with any type
        Ok(TastStatement::Print {
            expression: tast_expression,
            newline: *newline,
            location: location.clone(),
        })
    }

    /// `if` / `else`, with the narrowing a type test or `isnt none` gives each branch.
    fn infer_if(
        &mut self,
        condition: &ResolvedHirExpression,
        then_branch: &ResolvedHirBlock,
        else_branch: &Option<ResolvedHirBlock>,
        location: &SourceLocation,
    ) -> Result<TastStatement, CompilerError> {
        // Infer condition type and ensure it's boolean
        let tast_condition = self.infer_expression(condition)?;
        self.require_condition("if", &tast_condition, location);

        // A branch where a type test or `isnt none` holds reads the
        // tested variable as the narrower type, unless the branch
        // assigns the variable (decisions 1.3 / 1.4).
        let saved_narrowed = self.narrowed.clone();
        let then_narrowed = self.condition_narrowings(condition, true);
        self.apply_narrowings(then_narrowed, then_branch);

        // Infer then branch
        let then_result = self.infer_block(then_branch);
        self.narrowed = saved_narrowed.clone();
        let tast_then_block = then_result?;

        // Infer else branch if present
        let tast_else_block = if let Some(else_block) = else_branch {
            let else_narrowed = self.condition_narrowings(condition, false);
            self.apply_narrowings(else_narrowed, else_block);
            let else_result = self.infer_block(else_block);
            self.narrowed = saved_narrowed;
            Some(else_result?)
        } else {
            None
        };

        // Determine result type - if both branches exist, find common type.
        // If either branch is void (Null/Undefined — bare `return` or no-value block),
        // the if-statement itself doesn't produce a value. Guard against
        // find_common_type(Null, Integer) = Integer (due to Null.is_assignable_to(Integer))
        // incorrectly typing a void function as returning Integer.
        let result_type = if let Some(else_tast) = &tast_else_block {
            if matches!(
                tast_then_block.return_type,
                ConcreteType::Null | ConcreteType::Undefined
            ) || matches!(
                else_tast.return_type,
                ConcreteType::Null | ConcreteType::Undefined
            ) {
                ConcreteType::Null
            } else {
                self.find_common_type(&tast_then_block.return_type, &else_tast.return_type)
            }
        } else {
            ConcreteType::Null
        };

        Ok(TastStatement::If {
            condition: tast_condition,
            then_block: tast_then_block,
            else_block: tast_else_block,
            result_type,
            location: location.clone(),
        })
    }

    /// `iterate x in items`: the loop variable has the element type.
    fn infer_for(
        &mut self,
        variable: &str,
        variable_symbol_id: &SymbolId,
        iterable: &ResolvedHirExpression,
        body: &ResolvedHirBlock,
        location: &SourceLocation,
    ) -> Result<TastStatement, CompilerError> {
        // Infer iterable type
        self.reject_untyped_empty_literal(iterable);
        let tast_iterable = self.infer_expression(iterable)?;

        // `iterate x in items` walks a list (a range is a list of
        // integers); the loop variable has the element type. A
        // string is walked one character at a time, each a
        // one-character `string` (control-flow spec, `iterate ch in
        // "Clean"`). An `any` is not type-checked (type-system.md
        // §9): it is walked as the `list<any>` a JSON array is
        // (stdlib-reference.md §8), and a value that is not a list
        // raises at run time.
        let element_type = match &tast_iterable.expr_type {
            ConcreteType::Array(element_type) => (**element_type).clone(),
            ConcreteType::String => ConcreteType::String,
            ConcreteType::Any => ConcreteType::Any,
            // Already reported where the type became unknown.
            ConcreteType::Unknown => ConcreteType::Unknown,
            other => {
                return Err(CompilerError::semantic_error_with_code(
                    format!("Cannot iterate over a value of type {}", other),
                    Some(
                        "`iterate` walks the elements of a list, the characters of a string or a range (`iterate i in 1 to 10`)"
                            .to_string(),
                    ),
                    Some(tast_iterable.location.clone()),
                    "SEM004",
                ));
            }
        };

        // Add loop variable to type environment
        self.type_env.insert(*variable_symbol_id, element_type);

        // Infer body
        let tast_body = self.infer_block(body)?;

        Ok(TastStatement::For {
            iterator: *variable_symbol_id,
            iterator_name: variable.to_string(),
            iterable: tast_iterable,
            body: tast_body,
            location: location.clone(),
        })
    }

    /// `while`: the condition must be boolean.
    fn infer_while(
        &mut self,
        condition: &ResolvedHirExpression,
        body: &ResolvedHirBlock,
        location: &SourceLocation,
    ) -> Result<TastStatement, CompilerError> {
        // Infer condition type - must be boolean
        let tast_condition = self.infer_expression(condition)?;

        // Ensure condition is boolean
        self.require_condition("while", &tast_condition, location);

        // Infer body
        let tast_body = self.infer_block(body)?;

        Ok(TastStatement::While {
            condition: tast_condition,
            body: tast_body,
            location: location.clone(),
        })
    }

    /// `target = value` for a variable, a field or an index.
    fn infer_assignment(
        &mut self,
        target: &ResolvedHirLValue,
        value: &ResolvedHirExpression,
        location: &SourceLocation,
    ) -> Result<TastStatement, CompilerError> {
        let assign_role = AssignRole::Assignment {
            name: match target {
                ResolvedHirLValue::Variable { name, .. } => Some(name.clone()),
                ResolvedHirLValue::FieldAccess { field, .. } => Some(field.clone()),
                ResolvedHirLValue::Index { .. } => None,
            },
        };
        // The target type comes first so an empty `[]` / `{}` takes it when
        // it is known.
        let target_type = self.assignment_target_type(target);
        let empty_literal = if matches!(target_type, ConcreteType::Unknown) {
            None
        } else {
            self.empty_collection_literal(value, &target_type, location)
        };
        let is_empty_literal = empty_literal.is_some();
        let mut value = match empty_literal {
            Some(empty) => empty,
            None => {
                self.expect_list_literal_target(value, &target_type);
                self.infer_expression(value)?
            }
        };
        let store = AssignmentStore {
            target_type,
            is_empty_literal,
            location,
            role: assign_role,
        };
        let target = match target {
            ResolvedHirLValue::Variable {
                name,
                symbol_id,
                location: var_location,
            } => self.assign_to_variable(name, *symbol_id, var_location, &mut value, store),
            ResolvedHirLValue::FieldAccess {
                object,
                field,
                field_symbol_id,
                location: field_location,
            } => self.assign_to_field(
                object,
                field,
                *field_symbol_id,
                field_location,
                &mut value,
                store,
            )?,
            ResolvedHirLValue::Index {
                array,
                index,
                location: index_location,
            } => self.assign_to_index(array, index, index_location, &mut value, store)?,
        };
        Ok(TastStatement::Assignment {
            target,
            value,
            location: location.clone(),
        })
    }

    /// The declared type of an assignment's target: a variable's or a
    /// field's. An element's type is found with the target expressions
    /// ([`assign_to_index`](Self::assign_to_index)).
    fn assignment_target_type(&self, target: &ResolvedHirLValue) -> ConcreteType {
        match target {
            ResolvedHirLValue::Variable { symbol_id, .. } => self
                .type_env
                .get(symbol_id)
                .cloned()
                .unwrap_or(ConcreteType::Unknown),
            ResolvedHirLValue::FieldAccess {
                field_symbol_id, ..
            } => match self
                .symbol_table
                .get_symbol(*field_symbol_id)
                .map(|s| &s.kind)
            {
                Some(SymbolKind::Field { field_type, .. }) => self.hir_type_to_concrete(field_type),
                _ => ConcreteType::Unknown,
            },
            ResolvedHirLValue::Index { .. } => ConcreteType::Unknown,
        }
    }

    /// `name = value`: computed state is read-only (STATE004), private state
    /// stays in its file, and the value must be assignable.
    fn assign_to_variable(
        &mut self,
        name: &str,
        symbol_id: SymbolId,
        var_location: &SourceLocation,
        tast_value: &mut TastExpression,
        store: AssignmentStore<'_>,
    ) -> TastExpression {
        let AssignmentStore {
            target_type,
            is_empty_literal,
            location,
            role: assign_role,
        } = store;
        // STATE004: Assignment to a computed state variable is a compile error.
        // spec/semantic-rules.md STATE004: "Computed state is read-only. Any
        // assignment statement whose left-hand side is a computed state variable
        // is rejected at compile time."
        if let Some(symbol) = self.symbol_table.get_symbol(symbol_id) {
            if let SymbolKind::StateVariable {
                is_computed: true, ..
            } = &symbol.kind
            {
                self.errors.push(CompilerError::Validation {
                    context: Box::new(
                        crate::error::ErrorContext::new(
                            format!(
                                "Cannot assign to computed state variable '{}': it is read-only",
                                name
                            ),
                            Some(
                                "Computed state variables are derived values; they cannot be assigned directly".to_string(),
                            ),
                            Some(var_location.clone()),
                        )
                        .with_severity(crate::error::ErrorSeverity::Error)
                        .with_error_code("STATE004"),
                    ),
                });
            }
        }

        self.check_private_state_access(symbol_id, name, var_location);

        // Only add constraint if not an empty literal (already handled)
        if !is_empty_literal {
            self.require_assignable_as(tast_value, &target_type, location, assign_role.clone());
        }
        if let Some(&declared) = self.list_behaviors.get(&symbol_id) {
            self.check_list_behavior_store(declared, tast_value, location);
            self.give_list_behavior(declared, tast_value);
        }
        if let Some(declared) = self.declared_hir_type(symbol_id) {
            self.fit_into_sized_integer(tast_value, &declared);
        }

        TastExpression {
            kind: TastExpressionKind::Variable {
                symbol_id,
                name: name.to_string(),
            },
            expr_type: target_type,
            location: var_location.clone(),
        }
    }

    /// `object.field = value`. A list has no assignable properties (SEM004);
    /// a private field is written only inside its class (SEM005).
    fn assign_to_field(
        &mut self,
        object: &ResolvedHirExpression,
        field: &str,
        field_symbol_id: SymbolId,
        field_location: &SourceLocation,
        tast_value: &mut TastExpression,
        store: AssignmentStore<'_>,
    ) -> Result<TastExpression, CompilerError> {
        let AssignmentStore {
            target_type,
            is_empty_literal,
            location,
            role: assign_role,
        } = store;
        // Handle field assignments like obj.field = value
        let tast_object = self.infer_expression(object)?;

        // SEM004: a list has no assignable properties. Its behavior
        // (`.line`, `.pile`, `.unique`) is part of the type, declared
        // with the variable (type-system: "Behavior Declaration").
        if let ConcreteType::Array(element_type) = &tast_object.expr_type {
            return Err(CompilerError::Type {
                context: Box::new(
                    crate::error::ErrorContext::new(
                        format!("Cannot assign to '{}' on a list", field),
                        Some(format!(
                            "List behavior is part of the type: declare the list as `list<{}>.unique name = []` (or `.line`, `.pile`)",
                            element_type
                        )),
                        Some(field_location.clone()),
                    )
                    .with_error_code("SEM004"),
                ),
            });
        }

        // The resolver leaves `obj.field` l-values unbound
        // (SymbolId(0)) because the field depends on the
        // object's type; bind it here the same way field reads
        // are bound.
        let (target_type, field_symbol_id) = if field_symbol_id == SymbolId(0) {
            match self.infer_field_type_and_symbol(&tast_object.expr_type, field, field_location) {
                Ok(found) => found,
                Err(error) => {
                    self.errors.push(error);
                    (ConcreteType::Unknown, field_symbol_id)
                }
            }
        } else {
            (target_type, field_symbol_id)
        };

        // SEM005: a private field is written only inside its class.
        if field_symbol_id.0 != 0 {
            self.check_private_member_access(field_symbol_id, field, None, field_location);
        }

        // Only add constraint if not an empty literal (already handled)
        if !is_empty_literal {
            self.require_assignable_as(tast_value, &target_type, location, assign_role.clone());
        }
        if let Some(&declared) = self.list_behaviors.get(&field_symbol_id) {
            self.check_list_behavior_store(declared, tast_value, location);
            self.give_list_behavior(declared, tast_value);
        }
        if let Some(declared) = self.declared_hir_type(field_symbol_id) {
            self.fit_into_sized_integer(tast_value, &declared);
        }

        Ok(TastExpression {
            kind: TastExpressionKind::PropertyAccess {
                object: Box::new(tast_object),
                property_name: field.to_string(),
                property_symbol: field_symbol_id,
            },
            expr_type: target_type,
            location: field_location.clone(),
        })
    }

    /// `list[i] = value`, `pairs[key] = value`: the same container and index
    /// checks as a read, and the value must be assignable to the element
    /// type. `bytes` has no element assignment.
    fn assign_to_index(
        &mut self,
        array: &ResolvedHirExpression,
        index: &ResolvedHirExpression,
        index_location: &SourceLocation,
        tast_value: &mut TastExpression,
        store: AssignmentStore<'_>,
    ) -> Result<TastExpression, CompilerError> {
        let AssignmentStore {
            location,
            role: assign_role,
            ..
        } = store;
        // `list[i] = v`, `pairs[key] = v`: the same container and
        // index checks as a read, and the value must be
        // assignable to the element type.
        let tast_array = self.infer_expression(array)?;
        let tast_index = self.infer_expression(index)?;
        self.check_capability_list_write(&tast_array, "`[i] = value`", index_location);
        // `bytes` has no mutating operation (decision TYP-02).
        if tast_array.expr_type == ConcreteType::Bytes {
            return Err(CompilerError::type_error_with_code(
                "`bytes` cannot be changed: it has no element assignment".to_string(),
                Some(
                    "Build new data instead: data.slice(start, end), or \
                     bytes.fromList(list) from a changed data.toList()"
                        .to_string(),
                ),
                Some(self.located(index_location)),
                "SEM004",
            ));
        }
        let element_type =
            self.index_element_type(&tast_array.expr_type, &tast_index.expr_type, index_location);
        self.require_assignable_as(tast_value, &element_type, location, assign_role.clone());
        // A value stored into a sized-integer element must
        // fit, as for `add` and `insert` (type-system.md §6):
        // `items[i] = x` is the one way to write an element
        // (decision TYP-07).
        let declared_element = Self::value_source_symbol(&tast_array)
            .and_then(|id| self.declared_hir_type(id))
            .and_then(|declared| match declared {
                HirType::List(element) => Some(*element),
                HirType::Pairs(_, value) => Some(*value),
                _ => None,
            });
        if let Some(element) = declared_element {
            self.fit_into_sized_integer(tast_value, &element);
        }

        Ok(TastExpression {
            kind: TastExpressionKind::ArrayAccess {
                array: Box::new(tast_array),
                index: Box::new(tast_index),
            },
            expr_type: element_type,
            location: index_location.clone(),
        })
    }

    /// `later T x = start f()`.
    fn infer_later_assignment(
        &mut self,
        variable: &str,
        symbol_id: &SymbolId,
        declared_type: &Option<HirType>,
        expression: &ResolvedHirExpression,
        location: &SourceLocation,
    ) -> Result<TastStatement, CompilerError> {
        let mut tast_expression = self.infer_expression(expression)?;

        // ASY-10 (batch 3): a future of nothing cannot be read; the
        // call is a `background` call.
        let void_declared = matches!(declared_type, Some(crate::hir::HirType::Void));
        if void_declared
            || matches!(
                tast_expression.expr_type,
                ConcreteType::Null | ConcreteType::Undefined
            )
        {
            self.errors.push(CompilerError::type_error_with_code(
                format!(
                    "`later {}` needs a value, but this call returns nothing",
                    variable
                ),
                Some("run a call with no result with `background f()`".to_string()),
                Some(location.clone()),
                "SEM001",
            ));
        }

        // `later T x = start f()` (ASY-01): the value is checked
        // against the written type like any declaration. The old
        // form without a type takes the call's type; `cln migrate`
        // writes it in.
        let variable_type = match declared_type {
            Some(declared) => {
                let declared_type = self.hir_type_to_concrete(declared);
                let value_location = Self::located_value(&tast_expression.location, location);
                self.require_assignable(&mut tast_expression, &declared_type, &value_location);
                declared_type
            }
            None => {
                self.record_later_type(variable, &tast_expression.expr_type, location);
                tast_expression.expr_type.clone()
            }
        };
        self.type_env.insert(*symbol_id, variable_type);

        Ok(TastStatement::LaterAssignment {
            variable: variable.to_string(),
            symbol_id: *symbol_id,
            expression: tast_expression,
            location: location.clone(),
        })
    }

    /// `background f()` and its handler, which gives no value.
    fn infer_background(
        &mut self,
        expression: &ResolvedHirExpression,
        handler: &Option<ResolvedHirBlock>,
        location: &SourceLocation,
    ) -> Result<TastStatement, CompilerError> {
        let tast_expression = self.infer_expression(expression)?;
        // The handler runs in the task, a function of its own that
        // gives no value: `return` there ends the handler.
        let handler = match handler {
            Some(block) => {
                let outer = self.current_return_type.replace(ConcreteType::Null);
                let outer_hir = self.current_return_hir_type.take();
                let inferred = self.infer_block(block);
                self.current_return_type = outer;
                self.current_return_hir_type = outer_hir;
                Some(inferred?)
            }
            None => None,
        };
        Ok(TastStatement::Background {
            expression: tast_expression,
            handler,
            location: location.clone(),
        })
    }

    /// A `before:` condition, which must be boolean.
    fn infer_require(
        &mut self,
        condition: &ResolvedHirExpression,
        condition_text: &str,
        location: &SourceLocation,
    ) -> Result<TastStatement, CompilerError> {
        let tast_condition = self.infer_expression(condition)?;

        // Verify the condition is boolean
        if tast_condition.expr_type != ConcreteType::Boolean {
            return Err(CompilerError::type_error_with_code(
                format!(
                    "before: condition must be boolean, found {}",
                    tast_condition.expr_type
                ),
                None,
                Some(location.clone()),
                "CLASS006",
            ));
        }

        Ok(TastStatement::Require {
            condition: tast_condition,
            condition_text: condition_text.to_string(),
            location: location.clone(),
        })
    }

    /// An `after:` condition, which must be boolean. It may read `result`.
    fn infer_ensure(
        &mut self,
        condition: &ResolvedHirExpression,
        condition_text: &str,
        location: &SourceLocation,
    ) -> Result<TastStatement, CompilerError> {
        // `result` in an ensure condition is a synthetic variable whose SymbolId
        // was injected by the resolver but whose type was never added to `type_env`
        // (because the MIR builder, not the type checker, introduces it at runtime).
        //
        // Before type-checking the condition we scan for any `Variable { name: "result" }`
        // nodes and populate their entries in `type_env` using the enclosing function's
        // known return type.  This lets the type checker resolve `result > 0` correctly
        // without treating `result` as Unknown.
        if let Some(result_type) = self.current_return_type.clone() {
            self.inject_result_symbol_type(condition, &result_type);
        }

        let tast_condition = self.infer_expression(condition)?;

        if tast_condition.expr_type != ConcreteType::Boolean
            && tast_condition.expr_type != ConcreteType::Unknown
        {
            return Err(CompilerError::type_error_with_code(
                format!(
                    "after: condition must be boolean, found {}",
                    tast_condition.expr_type
                ),
                None,
                Some(location.clone()),
                "CLASS006",
            ));
        }

        Ok(TastStatement::Ensure {
            condition: tast_condition,
            condition_text: condition_text.to_string(),
            location: location.clone(),
        })
    }

    /// Walk a resolved expression and, for every `Variable { name: "result" }` node found,
    /// inject the given type into `type_env`.  Used to pre-populate the synthetic `result`
    /// variable that the MIR builder introduces for `ensure` postcondition checking.
    pub(super) fn inject_result_symbol_type(
        &mut self,
        expression: &ResolvedHirExpression,
        result_type: &ConcreteType,
    ) {
        match expression {
            ResolvedHirExpression::Variable {
                name, symbol_id, ..
            } if name == "result" => {
                self.type_env.insert(*symbol_id, result_type.clone());
            }
            ResolvedHirExpression::BinaryOp { left, right, .. } => {
                self.inject_result_symbol_type(left, result_type);
                self.inject_result_symbol_type(right, result_type);
            }
            ResolvedHirExpression::UnaryOp { operand, .. } => {
                self.inject_result_symbol_type(operand, result_type);
            }
            ResolvedHirExpression::MethodCall {
                receiver,
                arguments,
                ..
            } => {
                self.inject_result_symbol_type(receiver, result_type);
                for arg in arguments {
                    self.inject_result_symbol_type(arg, result_type);
                }
            }
            ResolvedHirExpression::Call { arguments, .. } => {
                for arg in arguments {
                    self.inject_result_symbol_type(arg, result_type);
                }
            }
            ResolvedHirExpression::Index { array, index, .. } => {
                self.inject_result_symbol_type(array, result_type);
                self.inject_result_symbol_type(index, result_type);
            }
            // Other expression kinds (Literal, This, Constructor, Cast, etc.) do not
            // typically contain `result` references in postconditions.
            _ => {}
        }
    }
}

/// What every kind of assignment target needs to check the stored value.
struct AssignmentStore<'l> {
    /// The target's declared type, when known before the target is checked.
    target_type: ConcreteType,
    /// The value is an empty `[]` / `{}` already typed from the target.
    is_empty_literal: bool,
    /// The assignment statement.
    location: &'l SourceLocation,
    role: AssignRole,
}
