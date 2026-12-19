//! Blocks and statements.

use super::*;
use crate::ast::SourceLocation;
use crate::ast::{AssignmentTarget, Expression, ListBehavior, ResetTarget, Statement, Type, Value};
use crate::error::CompilerError;

impl HirBuilder {
    /// Convert statements to HIR block
    pub(super) fn build_block(
        &mut self,
        statements: &[Statement],
    ) -> Result<HirBlock, CompilerError> {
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

    pub(super) fn build_block_inner(
        &mut self,
        statements: &[Statement],
    ) -> Result<HirBlock, CompilerError> {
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
    pub(super) fn file_result_used(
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
    pub(super) fn loop_exit_outside_loop(statements: &[Statement]) -> Option<SourceLocation> {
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

    pub(super) fn statements_can_fall_through(statements: &[Statement]) -> bool {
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
            // `process.exit(code)` ends the program: nothing after it runs
            // (decision 06, "Nothing after it runs").
            Statement::Expression { expr, .. } if Self::is_process_exit(expr) => false,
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

    /// True for the call `process.exit(code)`, however the parser shaped it.
    fn is_process_exit(expression: &Expression) -> bool {
        match expression {
            Expression::NamespaceCall {
                namespace,
                function,
                ..
            } => namespace == "process" && function == "exit",
            Expression::StaticMethodCall {
                namespace,
                class_name,
                method,
                ..
            } => namespace.is_empty() && class_name == "process" && method == "exit",
            Expression::MethodCall { object, method, .. } => {
                method == "exit"
                    && matches!(&**object, Expression::Variable(name) if name == "process")
            }
            Expression::Call(name, _) => name == "process.exit",
            _ => false,
        }
    }

    /// A declaration or assignment whose value is `expression onError:` +
    /// block, split into the declaration without its initializer (for a
    /// declaration), the assignment of `expression`, and the handler block.
    pub(super) fn split_on_error_block_value(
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
    pub(super) fn build_statement(
        &mut self,
        stmt: &Statement,
    ) -> Result<HirStatement, CompilerError> {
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
    pub(super) fn enclosing_statement_location(&self) -> SourceLocation {
        self.statement_location.clone().unwrap_or_default()
    }

    pub(super) fn build_statement_inner(
        &mut self,
        stmt: &Statement,
    ) -> Result<HirStatement, CompilerError> {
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
    pub(super) fn statement_kind_name(stmt: &Statement) -> &'static str {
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
    pub(super) fn build_expression_statement(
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
    pub(super) fn set_start_function(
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
    pub(super) fn lower_reset(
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
    pub(super) fn first_known_location(exprs: &[&HirExpression]) -> SourceLocation {
        let unknown = SourceLocation::default();
        exprs
            .iter()
            .map(|e| e.location())
            .find(|loc| **loc != unknown)
            .cloned()
            .unwrap_or(unknown)
    }
}
