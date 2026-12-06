//! Statement lowering — lowers TAST statements to MIR instructions.

use super::*;

impl MirBuilder {
    /// Lower a statement list. After a statement that ends control flow
    /// (`ends_control_flow`, or an `if` whose arms all return) the following
    /// statements are unreachable and
    /// are skipped — lowering them would emit their side effects into the
    /// block before its terminator runs — up to the next `onError` region
    /// end (`is_error_region_end`), whose exit the region's error checks
    /// make reachable again.
    pub(super) fn build_statement_list(
        &mut self,
        context: &mut FunctionBuildContext,
        statements: &[TastStatement],
    ) -> Result<(), Vec<CompilerError>> {
        let mut reachable = true;
        for stmt in statements {
            if !reachable && !Self::is_error_region_end(stmt) {
                continue;
            }
            self.build_statement(context, stmt)?;
            // An `if` whose arms all return leaves no current block.
            reachable = !Self::ends_control_flow(stmt) && self.current_block.is_some();
        }
        Ok(())
    }

    /// Lower the statements of an `if` / `else` arm or a `while` body: the
    /// variables they declare are bound in a scope of their own, so a
    /// declaration that shadows an outer variable does not replace it.
    pub(super) fn build_scoped_statement_list(
        &mut self,
        context: &mut FunctionBuildContext,
        statements: &[TastStatement],
    ) -> Result<(), Vec<CompilerError>> {
        context.scope_stack.push(HashMap::new());
        let built = self.build_statement_list(context, statements);
        context.scope_stack.pop();
        built
    }

    /// A statement after which the rest of its statement list is unreachable.
    pub(super) fn ends_control_flow(statement: &TastStatement) -> bool {
        matches!(
            statement,
            TastStatement::Return { .. }
                | TastStatement::Break { .. }
                | TastStatement::Continue { .. }
        )
    }

    /// The HIR builder's marker for the end of an `onError` region.
    pub(super) fn is_error_region_end(statement: &TastStatement) -> bool {
        matches!(
            statement,
            TastStatement::Expression {
                expression: TastExpression {
                    kind: TastExpressionKind::FunctionCall { function, .. },
                    ..
                },
                ..
            } if matches!(
                &function.kind,
                TastExpressionKind::Variable { name, .. } if name == "__err_region_end"
            )
        )
    }

    /// The state variable `expression` names, when it is a plain read of
    /// one that no local of the function shadows.
    pub(super) fn state_variable_target(
        &self,
        context: &FunctionBuildContext,
        expression: &TastExpression,
    ) -> Option<String> {
        let TastExpressionKind::Variable { name, .. } = &expression.kind else {
            return None;
        };
        let shadowed = context
            .scope_stack
            .iter()
            .any(|scope| scope.contains_key(name));
        (!shadowed && self.state_variables.contains_key(name)).then(|| name.clone())
    }

    /// Call the watch handlers of state variable `name` after a change.
    /// Handlers take no arguments and return nothing; they read the new
    /// value from the global. A change made inside a watch queues them.
    pub(super) fn emit_watch_calls(
        &mut self,
        context: &mut FunctionBuildContext,
        name: &str,
        location: &SourceLocation,
    ) {
        let handlers: Vec<SymbolId> = self.watch_handlers.get(name).cloned().unwrap_or_default();
        for handler_symbol_id in handlers {
            trace!(
                var_name = %name,
                handler_symbol_id = handler_symbol_id.0,
                "Emitting watch handler call after state change"
            );
            // `__watch_notify` runs the handler now, or queues it when the
            // change is made inside a watch (decision STA-11).
            let slot = ValueId(context.function.next_value_id);
            context.function.next_value_id += 1;
            self.register_temp_local(context, slot, MirType::I32, location.clone());
            self.add_instruction(
                context,
                MirInstruction {
                    dest: Some(slot),
                    operation: MirOperation::Copy {
                        source: MirOperand::Function(handler_symbol_id),
                    },
                    location: location.clone(),
                },
            );
            self.add_instruction(
                context,
                MirInstruction {
                    dest: None,
                    operation: MirOperation::Call {
                        function: MirOperand::NamedFunction {
                            name: "__watch_notify".to_string(),
                            symbol_id: SymbolId(0),
                        },
                        arguments: vec![MirOperand::Value(slot)],
                    },
                    location: location.clone(),
                },
            );
        }
    }

    pub(super) fn build_statement(
        &mut self,
        context: &mut FunctionBuildContext,
        statement: &TastStatement,
    ) -> Result<(), Vec<CompilerError>> {
        match statement {
            TastStatement::VariableDeclaration {
                symbol_id: _,
                name,
                var_type,
                initializer,
                is_mutable: _,
                location,
            } => {
                let value_id = if let Some(init_expr) = initializer {
                    // Type propagation: when the declared type is `Pairs<K, V>` and the
                    // initializer is an object literal (or list literal), the typechecker
                    // labels the literal's `expr_type` as `Any` rather than `Pairs<>`.
                    // Without propagating the declared type, ObjectLiteral codegen would
                    // produce the JSON-object layout (4-byte header) instead of the
                    // pairs layout (8-byte header with capacity), and `pairs.get/set`
                    // would scan the wrong offsets. Materialize a re-typed copy of the
                    // initializer so the literal codegen takes the typed-collection path.
                    let propagated;
                    let init_for_build =
                        if let Some(literal) = Self::list_literal_as(init_expr, var_type) {
                            propagated = literal;
                            &propagated
                        } else if matches!(var_type, ConcreteType::Pairs(_, _))
                            && matches!(
                                init_expr.kind,
                                TastExpressionKind::ObjectLiteral { .. }
                                    | TastExpressionKind::ArrayLiteral { .. }
                            )
                            && !matches!(init_expr.expr_type, ConcreteType::Pairs(_, _))
                        {
                            propagated = TastExpression {
                                kind: init_expr.kind.clone(),
                                expr_type: var_type.clone(),
                                location: init_expr.location.clone(),
                            };
                            &propagated
                        } else {
                            init_expr
                        };

                    // Build initializer expression
                    let init_value_id = self.build_expression(context, init_for_build)?;

                    // NOTE: Check the ACTUAL MIR type of the initialized value,
                    // not just the typechecker's type. This is important because MIR builder
                    // may infer different types (e.g., list.get on Any receiver returns Any).
                    let actual_mir_type = context
                        .function
                        .locals
                        .get(&init_value_id)
                        .map(|local| local.local_type.clone());

                    // If the actual MIR type is Any, don't try to box - it's already Any format
                    let init_is_actually_any = matches!(actual_mir_type, Some(MirType::Any));

                    // Check if we need to unbox: initializer type is Any but variable type is not.
                    // After propagation above, `init_for_build.expr_type` may now match `var_type`
                    // (e.g. typed-pairs literal path) — in that case we have a raw value, not a
                    // boxed Any, so skip unboxing.
                    // An optional primitive variable holds the box itself:
                    // `__optional_box` converted the value already.
                    let needs_unboxing = (matches!(init_for_build.expr_type, ConcreteType::Any)
                        || init_is_actually_any)
                        && !matches!(var_type, ConcreteType::Any)
                        && var_type.optional_primitive().is_none();

                    // Check if we need to box: variable type is Any but initializer is not Any
                    // NOTE: Also check actual MIR type - if already Any, no boxing needed
                    // NOTE 2: Don't box if init_expr.expr_type is Unknown and MIR type is Any
                    // This handles cases like json.tryTextToData() where TAST type may be Unknown
                    // but the actual function returns a boxed Any value
                    let needs_boxing = matches!(var_type, ConcreteType::Any)
                        && !matches!(
                            init_for_build.expr_type,
                            ConcreteType::Any | ConcreteType::Unknown
                        )
                        && !init_is_actually_any;

                    if needs_unboxing {
                        trace!(
                            var_name = %name,
                            init_type = ?init_expr.expr_type,
                            var_type = ?var_type,
                            "Unboxing any value to target type"
                        );
                        self.emit_unbox_any(context, init_value_id, var_type, location)
                    } else if needs_boxing {
                        trace!(
                            var_name = %name,
                            init_type = ?init_expr.expr_type,
                            var_type = ?var_type,
                            "Boxing value for any variable declaration"
                        );
                        self.emit_box_any(context, init_value_id, &init_expr.expr_type, location)
                    } else {
                        // NOTE: Check if we need type conversion between numeric types
                        // This handles cases like: integer y = math.abs(x) where math.abs returns f64
                        // but y is declared as integer (i32)
                        let declared_mir_type = self.convert_concrete_type(var_type);
                        let init_mir_type = actual_mir_type
                            .clone()
                            .unwrap_or_else(|| declared_mir_type.clone());

                        // Check if types differ and we need conversion
                        let needs_type_conversion = matches!(
                            (&init_mir_type, &declared_mir_type),
                            (MirType::F64, MirType::I32)
                                | (MirType::I32, MirType::F64)
                                | (MirType::I32 | MirType::Bool, MirType::I64 | MirType::U64)
                                | (MirType::I64 | MirType::U64, MirType::I32 | MirType::F64)
                                | (MirType::F64, MirType::I64 | MirType::U64)
                        );

                        if needs_type_conversion {
                            trace!(
                                var_name = %name,
                                init_mir_type = ?init_mir_type,
                                declared_mir_type = ?declared_mir_type,
                                "Emitting type conversion for variable declaration"
                            );

                            // Create a new ValueId for the converted value
                            let converted_id = ValueId(context.function.next_value_id);
                            context.function.next_value_id += 1;

                            // Register the converted value with the DECLARED type
                            self.register_temp_local(
                                context,
                                converted_id,
                                declared_mir_type.clone(),
                                location.clone(),
                            );

                            // Emit Cast instruction for type conversion
                            let convert_instruction = MirInstruction {
                                dest: Some(converted_id),
                                operation: MirOperation::Cast {
                                    value: MirOperand::Value(init_value_id),
                                    target_type: declared_mir_type,
                                },
                                location: location.clone(),
                            };
                            self.add_instruction(context, convert_instruction);

                            converted_id
                        } else {
                            // NOTE: If the initializer ValueId is already in use as a
                            // parameter or another local variable, we must allocate a fresh
                            // ValueId for this new variable and emit a Copy instruction.
                            //
                            // Without this fix, `string remaining = content` would map `remaining`
                            // and `content` to the same ValueId → same WASM local. Then mutations
                            // to `remaining` would corrupt `content`, and `remaining = content`
                            // later becomes a no-op (same ValueId, self-copy is skipped).
                            let init_already_allocated =
                                context.function.locals.contains_key(&init_value_id)
                                    || context
                                        .function
                                        .parameters
                                        .iter()
                                        .any(|p| p.value_id == init_value_id);

                            if init_already_allocated {
                                // Allocate a fresh ValueId for the new variable
                                let copy_id = ValueId(context.function.next_value_id);
                                context.function.next_value_id += 1;

                                // Determine the type for the new local
                                let copy_type = actual_mir_type
                                    .clone()
                                    .unwrap_or_else(|| self.convert_concrete_type(var_type));

                                // Register the new local
                                let local = MirLocal {
                                    name: Some(name.clone()),
                                    local_type: copy_type,
                                    is_mutable: true,
                                    location: location.clone(),
                                };
                                context.function.locals.insert(copy_id, local);

                                // Emit Copy instruction so the new local gets the value
                                let copy_instruction = MirInstruction {
                                    dest: Some(copy_id),
                                    operation: MirOperation::Copy {
                                        source: MirOperand::Value(init_value_id),
                                    },
                                    location: location.clone(),
                                };
                                self.add_instruction(context, copy_instruction);

                                copy_id
                            } else {
                                init_value_id
                            }
                        }
                    }
                } else {
                    // Check if this is an Array type (list) - if so, allocate an empty list
                    match var_type {
                        ConcreteType::Array(_) => {
                            // Allocate an empty list using list.allocate
                            let result_id = ValueId(context.function.next_value_id);
                            context.function.next_value_id += 1;

                            // Create local for the list pointer
                            let local = MirLocal {
                                name: Some(name.clone()),
                                local_type: MirType::I32, // Lists are pointers
                                is_mutable: true,
                                location: location.clone(),
                            };
                            context.function.locals.insert(result_id, local);

                            // Create size argument (0 for empty list)
                            let size_id = ValueId(context.function.next_value_id);
                            context.function.next_value_id += 1;

                            let size_local = MirLocal {
                                name: None,
                                local_type: MirType::I32,
                                is_mutable: false,
                                location: location.clone(),
                            };
                            context.function.locals.insert(size_id, size_local);

                            // Create size constant with default capacity of 8
                            // NOTE: Allocating with capacity 0 causes memory corruption
                            // because list.push writes beyond allocated space, and subsequent
                            // allocations overwrite the list elements.
                            let size_instruction = MirInstruction {
                                dest: Some(size_id),
                                operation: MirOperation::Copy {
                                    source: MirOperand::Constant(MirConstant::Integer(8)),
                                },
                                location: location.clone(),
                            };
                            self.add_instruction(context, size_instruction);

                            // Call list.allocate(8) via the synthetic builtin symbol.
                            let call_instruction = MirInstruction {
                                dest: Some(result_id),
                                operation: MirOperation::Call {
                                    function: MirOperand::Function(SYM_BUILTIN_LIST_ALLOCATE),
                                    arguments: vec![MirOperand::Value(size_id)],
                                },
                                location: location.clone(),
                            };
                            self.add_instruction(context, call_instruction);

                            result_id
                        }
                        _ => {
                            // Create uninitialized value for non-list types
                            let value_id = ValueId(context.function.next_value_id);
                            context.function.next_value_id += 1;

                            // Add undefined constant instruction
                            let instruction = MirInstruction {
                                dest: Some(value_id),
                                operation: MirOperation::Copy {
                                    source: MirOperand::Constant(MirConstant::Undefined),
                                },
                                location: location.clone(),
                            };

                            self.add_instruction(context, instruction);
                            value_id
                        }
                    }
                };

                // Add to current scope
                if let Some(current_scope) = context.scope_stack.last_mut() {
                    current_scope.insert(name.clone(), value_id);
                }

                // Create local variable entry (skip for Array without initializer - already created)
                // NOTE: Don't overwrite if local already exists from initializer expression
                // The initializer's type may be more specific (e.g., F64 for float literals)
                let should_create_local =
                    !(initializer.is_none() && matches!(var_type, ConcreteType::Array(_)));
                if should_create_local && !context.function.locals.contains_key(&value_id) {
                    let local = MirLocal {
                        name: Some(name.clone()),
                        local_type: self.convert_concrete_type(var_type),
                        is_mutable: true, // All Clean Language variables are mutable by default
                        location: location.clone(),
                    };

                    context.function.locals.insert(value_id, local);
                } else if should_create_local {
                    // Local already exists from initializer - just update the name and mutability
                    if let Some(local) = context.function.locals.get_mut(&value_id) {
                        local.name = Some(name.clone());
                        local.is_mutable = true;
                    }
                }
            }

            TastStatement::Assignment {
                target,
                value,
                location,
            } => {
                // A list literal is built as the list type of the target
                // (`xs = [instance]` into a `list<any>` boxes the instance).
                let retyped = Self::list_literal_as(value, &target.expr_type);
                let value = retyped.as_ref().unwrap_or(value);
                // Build value expression
                let value_id = self.build_expression(context, value)?;

                // Assignment target: a variable, a property or a list element
                match &target.kind {
                    TastExpressionKind::Variable { symbol_id: _, name } => {
                        // NOTE: Check the ACTUAL MIR type of the value,
                        // not just the typechecker's type. This is important because MIR builder
                        // may infer different types (e.g., list.get on Any receiver returns Any).
                        let actual_mir_type = context
                            .function
                            .locals
                            .get(&value_id)
                            .map(|local| local.local_type.clone());

                        // If the actual MIR type is Any, don't try to box - it's already Any format
                        let value_is_actually_any = matches!(actual_mir_type, Some(MirType::Any));

                        // Mirror the VariableDeclaration logic above: check both directions —
                        // boxing (target Any, value non-Any) and unboxing (target non-Any, value Any).
                        // The original code only handled boxing. Without unboxing here,
                        // `c = json.get(...)` where `c: string` writes the raw Any wrapper pointer
                        // (`[tag=4, inner_string_ptr, 0]`) into `c` instead of the inner string.
                        // Downstream `string_compare`/`string.length` then read the wrapper's
                        // tag byte (`04 00 00 00`) as a length-4 string — the surface symptom of
                        // CMP-SSR-MALLOC-OOM-PAGE-RENDER (the re-assigned outer-scope
                        // `c = json.get(...)` inside a `while c != ""` loop reads garbage
                        // length+content and exits one iter early when the wrapper bytes happen
                        // to encode as `""`).
                        let needs_unboxing = (matches!(value.expr_type, ConcreteType::Any)
                            || value_is_actually_any)
                            && !matches!(target.expr_type, ConcreteType::Any);
                        let needs_boxing = matches!(target.expr_type, ConcreteType::Any)
                            && !matches!(value.expr_type, ConcreteType::Any)
                            && !value_is_actually_any;

                        let final_value_id = if needs_unboxing {
                            trace!(
                                var_name = %name,
                                value_type = ?value.expr_type,
                                target_type = ?target.expr_type,
                                "Unboxing any value for variable assignment"
                            );
                            self.emit_unbox_any(
                                context,
                                value_id,
                                &target.expr_type,
                                &value.location,
                            )
                        } else if needs_boxing {
                            trace!(
                                var_name = %name,
                                value_type = ?value.expr_type,
                                target_type = ?target.expr_type,
                                "Boxing value for any variable assignment"
                            );
                            self.emit_box_any(context, value_id, &value.expr_type, &value.location)
                        } else {
                            value_id
                        };

                        // Check if this is a state variable assignment - emit GlobalStore
                        // A local declared in this function shadows a state
                        // variable of the same name: assigning it writes the
                        // local (the read path already resolves locals first).
                        let shadowing_local = context
                            .scope_stack
                            .iter()
                            .rev()
                            .any(|scope| scope.contains_key(name));
                        let state_target = if shadowing_local {
                            None
                        } else {
                            self.state_variables.get(name).cloned()
                        };
                        if let Some((symbol_id, mir_type)) = state_target {
                            // Inject guard check before the assignment if this variable has a guard
                            if let Some((guard_condition, _value_symbol_id, guard_message)) =
                                self.state_guards.get(name).cloned()
                            {
                                trace!(
                                    var_name = %name,
                                    "Injecting guard check before state variable assignment"
                                );
                                // Bind the proposed new value as 'value' in a new scope
                                let mut guard_scope = HashMap::new();
                                guard_scope.insert("value".to_string(), final_value_id);
                                context.scope_stack.push(guard_scope);

                                // Evaluate the guard condition
                                let condition_value =
                                    self.build_expression(context, &guard_condition)?;

                                // Remove the guard scope
                                context.scope_stack.pop();

                                // A false guard rejects the update: the variable keeps
                                // its value and the error "State update rejected: <message>"
                                // is raised (STATE002), which `onError` catches. Uncaught,
                                // it stops the program like `error(...)`.
                                let rejected = ValueId(context.function.next_value_id);
                                context.function.next_value_id += 1;
                                self.register_temp_local(
                                    context,
                                    rejected,
                                    MirType::I32,
                                    location.clone(),
                                );
                                self.add_instruction(
                                    context,
                                    MirInstruction {
                                        dest: Some(rejected),
                                        operation: MirOperation::UnaryOp {
                                            op: MirUnaryOp::Not,
                                            operand: MirOperand::Value(condition_value),
                                        },
                                        location: location.clone(),
                                    },
                                );
                                let base_block_id = context.function.next_block_id;
                                let reject_block_id = BasicBlockId(base_block_id);
                                let merge_block_id = BasicBlockId(base_block_id + 1);
                                context.function.next_block_id = base_block_id + 2;
                                for (id, label) in [
                                    (reject_block_id, format!("guard_{}_reject", name)),
                                    (merge_block_id, format!("guard_{}_continue", name)),
                                ] {
                                    context.function.blocks.insert(
                                        id,
                                        MirBasicBlock {
                                            id,
                                            label: Some(label),
                                            instructions: Vec::new(),
                                            terminator: MirTerminator::Unreachable,
                                            location: location.clone(),
                                        },
                                    );
                                }
                                if let Some(branch_block) = self.current_block {
                                    context
                                        .function
                                        .if_merges
                                        .insert(branch_block, merge_block_id);
                                }
                                self.set_block_terminator(
                                    context,
                                    MirTerminator::Branch {
                                        condition: MirOperand::Value(rejected),
                                        true_block: reject_block_id,
                                        false_block: merge_block_id,
                                    },
                                );
                                self.current_block = Some(reject_block_id);
                                let text = self.get_string_index(format!(
                                    "State update rejected: {}",
                                    guard_message
                                ));
                                self.add_instruction(
                                    context,
                                    MirInstruction {
                                        dest: None,
                                        operation: MirOperation::Call {
                                            function: MirOperand::NamedFunction {
                                                name: "__err_raise".to_string(),
                                                symbol_id: SymbolId(0),
                                            },
                                            arguments: vec![MirOperand::Constant(
                                                MirConstant::String(text),
                                            )],
                                        },
                                        location: location.clone(),
                                    },
                                );
                                self.set_block_terminator(
                                    context,
                                    MirTerminator::Jump {
                                        target: merge_block_id,
                                    },
                                );

                                // The update goes on only when the guard held.
                                self.current_block = Some(merge_block_id);
                            }

                            trace!(
                                var_name = %name,
                                symbol_id = ?symbol_id,
                                mir_type = ?mir_type,
                                "Emitting GlobalStore for state variable assignment"
                            );
                            let store_instruction = MirInstruction {
                                dest: None,
                                operation: MirOperation::GlobalStore {
                                    global_id: symbol_id,
                                    value: MirOperand::Value(final_value_id),
                                    global_type: mir_type,
                                },
                                location: location.clone(),
                            };
                            self.add_instruction(context, store_instruction);

                            // After the store, call any watch handlers registered for this
                            // state variable. Setting the declared starting value (the
                            // state initialization at the top of `start:`) is not a change.
                            let is_initialization = self
                                .state_declaration_locations
                                .get(name)
                                .is_some_and(|declared| declared == location);
                            if !is_initialization {
                                self.emit_watch_calls(context, name, location);
                            }
                        } else {
                            // NOTE: For re-assignment of existing local variables, we need to emit
                            // a Copy instruction to actually update the variable's value in the WASM local.
                            // Look up the original ValueId for this variable and emit a Copy to it.
                            let original_value_id = context
                                .scope_stack
                                .iter()
                                .rev()
                                .find_map(|scope| scope.get(name).copied());

                            if let Some((orig_id, binding)) = original_value_id
                                .and_then(|id| Self::later_binding(context, id).map(|b| (id, b)))
                            {
                                // A `later` variable: the value lives in its
                                // task's result cell.
                                self.emit_later_write(
                                    context,
                                    orig_id,
                                    &binding,
                                    final_value_id,
                                    location,
                                );
                            } else if let Some(orig_id) = original_value_id {
                                // This is a re-assignment - emit Copy instruction to update the variable
                                // Only if the value IDs are different (avoid self-copy)
                                if orig_id != final_value_id {
                                    trace!(
                                        var_name = %name,
                                        orig_id = orig_id.0,
                                        new_value_id = final_value_id.0,
                                        "Emitting Copy for variable re-assignment"
                                    );
                                    let copy_instruction = MirInstruction {
                                        dest: Some(orig_id),
                                        operation: MirOperation::Copy {
                                            source: MirOperand::Value(final_value_id),
                                        },
                                        location: location.clone(),
                                    };
                                    self.add_instruction(context, copy_instruction);
                                }
                            }

                            // Update variable in current scope (for SSA-style tracking)
                            // Keep the original ValueId since we're copying to it
                            // This ensures subsequent uses of 'name' still refer to the original local
                            // (which now has the updated value)
                        }
                    }
                    TastExpressionKind::PropertyAccess {
                        object,
                        property_name,
                        property_symbol,
                    } => {
                        // Handle field assignments like obj.field = value or this.field = value
                        // Build the object expression first
                        let object_id = self.build_expression(context, object)?;

                        // Check if field type is 'any' and value type is not 'any' - need boxing
                        // The target.expr_type tells us the field type
                        // Unboxing mirrors the variable-assignment path: `obj.f = json.get(...)`
                        // with a non-Any field must store the inner value, not the Any wrapper.
                        let final_value_id = if matches!(target.expr_type, ConcreteType::Any)
                            && !matches!(value.expr_type, ConcreteType::Any)
                        {
                            // Box the value before storing
                            self.emit_box_any(context, value_id, &value.expr_type, &value.location)
                        } else if (matches!(value.expr_type, ConcreteType::Any)
                            || matches!(
                                context
                                    .function
                                    .locals
                                    .get(&value_id)
                                    .map(|l| &l.local_type),
                                Some(MirType::Any)
                            ))
                            && !matches!(
                                target.expr_type,
                                ConcreteType::Any | ConcreteType::Unknown
                            )
                        {
                            self.emit_unbox_any(
                                context,
                                value_id,
                                &target.expr_type,
                                &value.location,
                            )
                        } else {
                            value_id
                        };

                        // Get the class from the object's type
                        let object_class_symbol = match &object.expr_type {
                            ConcreteType::Class { symbol_id, .. } => Some(*symbol_id),
                            _ => None,
                        };

                        // Find the byte offset of the field in the class hierarchy
                        let field_byte_offset = if let Some(class_symbol) = object_class_symbol {
                            // Calculate byte offset accounting for different field sizes
                            self.calculate_field_byte_offset(context, class_symbol, property_symbol)
                                .ok_or_else(|| {
                                    vec![CompilerError::validation_error(
                                        format!(
                                            "Field '{}' not found in class or parent classes",
                                            property_name
                                        ),
                                        target.location.clone(),
                                    )]
                                })? as i64
                        } else {
                            // Object doesn't have a class type - this shouldn't happen for field access
                            return Err(vec![CompilerError::validation_error(
                                format!(
                                    "Cannot assign to field '{}' on non-class type: {:?}",
                                    property_name, object.expr_type
                                ),
                                target.location.clone(),
                            )]);
                        };

                        // Generate GetElementPtr to get the field address
                        let field_ptr_id = ValueId(context.function.next_value_id);
                        context.function.next_value_id += 1;

                        // Add GetElementPtr result to locals
                        let gep_local = MirLocal {
                            name: None,               // Temporary value
                            local_type: MirType::I32, // Pointer type
                            is_mutable: false,
                            location: target.location.clone(),
                        };
                        context.function.locals.insert(field_ptr_id, gep_local);

                        let field_offset =
                            MirOperand::Constant(MirConstant::Integer(field_byte_offset));
                        let gep_instruction = MirInstruction {
                            dest: Some(field_ptr_id),
                            operation: MirOperation::GetElementPtr {
                                base: MirOperand::Value(object_id),
                                indices: vec![field_offset],
                                is_array: false, // Class field access - byte offset, no header
                            },
                            location: target.location.clone(),
                        };
                        self.add_instruction(context, gep_instruction);

                        // Store with the width of the field, not of the value.
                        let declared_type = object_class_symbol.and_then(|class_symbol| {
                            self.field_declared_type(context, class_symbol, property_symbol)
                        });
                        let field_mir_type = self.convert_concrete_type(
                            declared_type.as_ref().unwrap_or(&target.expr_type),
                        );
                        let final_value_id = self.coerce_to_slot_type(
                            context,
                            final_value_id,
                            &field_mir_type,
                            &target.location,
                        );

                        // Generate Store instruction to write the value to the field
                        let store_instruction = MirInstruction {
                            dest: None, // Store doesn't produce a value
                            operation: MirOperation::Store {
                                destination: MirOperand::Value(field_ptr_id),
                                value: MirOperand::Value(final_value_id),
                            },
                            location: target.location.clone(),
                        };
                        self.add_instruction(context, store_instruction);
                        // The store changes only the field. The scope stack holds locals
                        // and parameters, so the bare field name must not be bound here:
                        // it would shadow a same-named local or parameter.
                    }
                    TastExpressionKind::ArrayAccess { array, index } => {
                        // `list[i] = v` is `list.set(i, v)` and `map[k] = v` is
                        // `map.set(k, v)` (07-statements.md "List element
                        // assignment"). Both were previously evaluated and then
                        // dropped, so the element never changed.
                        // An element write changes a state list or pairs in
                        // place: it runs the variable's watches after the
                        // write (decision STA-10).
                        let changed_state = self.state_variable_target(context, array);
                        let array_id = self.build_expression(context, array)?;
                        let index_id = self.build_expression(context, index)?;
                        match &array.expr_type {
                            ConcreteType::Array(element_type) => {
                                let element_type = (**element_type).clone();
                                let value_id = self.unbox_any_argument(
                                    context,
                                    value_id,
                                    &value.expr_type,
                                    Some(&element_type),
                                    location,
                                );
                                let value_id = self.coerce_list_element_arg(
                                    context,
                                    value_id,
                                    &value.expr_type,
                                    &element_type,
                                    location,
                                );
                                let function_name = Self::list_method_variant("set", &element_type)
                                    .expect("list.set has a variant for every element type");
                                self.add_instruction(
                                    context,
                                    MirInstruction {
                                        dest: None,
                                        operation: MirOperation::Call {
                                            function: MirOperand::NamedFunction {
                                                name: function_name,
                                                symbol_id: SymbolId(0),
                                            },
                                            arguments: vec![
                                                MirOperand::Value(array_id),
                                                MirOperand::Value(index_id),
                                                MirOperand::Value(value_id),
                                            ],
                                        },
                                        location: location.clone(),
                                    },
                                );
                            }
                            ConcreteType::Pairs(_, value_type) => {
                                let value_type = (**value_type).clone();
                                let index_id =
                                    self.pairs_key(context, index_id, &index.expr_type, location)?;
                                let value_id = self.unbox_any_argument(
                                    context,
                                    value_id,
                                    &value.expr_type,
                                    Some(&value_type),
                                    location,
                                );
                                let value_id = self.pairs_store_value(
                                    context,
                                    value_id,
                                    &value.expr_type,
                                    &value_type,
                                    location,
                                );
                                self.emit_pairs_set(
                                    context, array, array_id, index_id, value_id, location,
                                )?;
                            }
                            other => {
                                return Err(vec![CompilerError::validation_error(
                                    format!(
                                        "Index assignment is not supported on a value of type {:?}; \
                                         only list and pairs elements can be assigned",
                                        other
                                    ),
                                    target.location.clone(),
                                )]);
                            }
                        }
                        if let Some(name) = changed_state {
                            self.emit_watch_calls(context, &name, location);
                        }
                    }
                    _ => {
                        return Err(vec![CompilerError::validation_error(
                            "Only a variable, a field or an indexed element can be assigned to",
                            target.location.clone(),
                        )]);
                    }
                }
            }

            TastStatement::Expression {
                expression:
                    TastExpression {
                        kind: TastExpressionKind::FunctionCall { function, .. },
                        location,
                        ..
                    },
                ..
            } if matches!(
                &function.kind,
                TastExpressionKind::Variable { name, .. }
                    if name == "__err_region_begin" || name == "__err_region_end"
            ) =>
            {
                // `onError` region markers inserted by the HIR builder.
                if matches!(
                    &function.kind,
                    TastExpressionKind::Variable { name, .. } if name == "__err_region_begin"
                ) {
                    self.begin_error_region(context, location);
                } else {
                    self.end_error_region(context, location)?;
                }
            }

            TastStatement::Expression {
                expression,
                location,
            } => {
                // Build expression for side effects
                // For void expressions, the ValueId won't be used, but we still need to
                // generate the instructions for side effects (like method calls)

                let _value_id = self.build_expression(context, expression)?;

                // `items.add(x)` on a state variable changes it in place: it
                // runs the variable's watches (decision STA-10).
                if let TastExpressionKind::MethodCall {
                    receiver,
                    method_name,
                    ..
                } = &expression.kind
                {
                    if crate::typechecker::tast::is_in_place_method(method_name) {
                        if let Some(name) = self.state_variable_target(context, receiver) {
                            self.emit_watch_calls(context, &name, location);
                        }
                    }
                }

                // Note: For void expressions (ConcreteType::Null), the ValueId is created
                // but never registered in function.locals or used. This is intentional -
                // the expression is executed for its side effects only.
            }

            TastStatement::Return {
                value,
                return_type: _,
                location,
            } => {
                trace!(
                    function_name = %context.function.name,
                    current_block = ?self.current_block,
                    "Processing return statement"
                );

                // Return type validation already done in type checking phase
                let return_value = if let Some(expr) = value {
                    let mut value_id = self.build_expression(context, expr)?;
                    trace!(value_id = ?value_id, "Built return expression");

                    // If the function returns `any` but the expression has a
                    // concrete type, box the value with the appropriate type
                    // tag. Mirrors the local-assignment path (`any v = expr`)
                    // so that `json.encode`, `any_to_string`, and the rest of
                    // the runtime see a tagged box rather than a raw pointer.
                    //
                    // Note: the `return_type` field on TastStatement::Return is
                    // the *expression*'s type (per type_inference.rs:2557), not
                    // the function's declared return type. The function's
                    // declared return type lives on `context.function.return_type`.
                    //
                    // `null` is excluded from boxing: the language contract is
                    // that `null` round-trips as a raw 0 at the WASM boundary
                    // so callers can write `if value != 0` against an any-
                    // returning function. Boxing null produced a non-zero
                    // heap pointer and silently broke every auto-generated
                    // guard handler in frame.ui (page-render returned 200 +
                    // empty body — CODEGEN-ANY-RETURN-NULL-BOXED-AS-NONZERO-BREAKS-GUARD-CHECK).
                    if matches!(context.function.return_type, MirType::Any)
                        && !matches!(expr.expr_type, ConcreteType::Any | ConcreteType::Null)
                    {
                        value_id =
                            self.emit_box_any(context, value_id, &expr.expr_type, &expr.location);
                    }

                    // Opposite case: function returns a concrete type but the
                    // expression evaluates to `any` (typically a json.get,
                    // pairs.get, or similar call that returns a boxed Any).
                    // Without unboxing here, `return json.get(...)` from a
                    // `string`-returning method returns the raw boxed-Any
                    // wrapper pointer to the caller. The caller treats those
                    // bytes as a length-prefixed Clean string, reading the
                    // type-tag word (e.g. 4 for String) as the string length
                    // and the inner-pointer word as the first 4 bytes of
                    // string content — producing nonsensical garbage like
                    // "H  " for a "Basics" result.
                    //
                    // Mirrors the `needs_unboxing` check in the
                    // VariableDeclaration branch above. Surfaced as a
                    // production SSR-empty-content failure when
                    // 0.30.379's StringBuilder rewrite stopped masking it
                    // behind the prior CMP-SSR-MALLOC-OOM-PAGE-RENDER.
                    let return_type_is_concrete = !matches!(
                        context.function.return_type,
                        MirType::Any | MirType::Void | MirType::Ptr(_)
                    ) || matches!(
                        context.function.return_type,
                        MirType::Ptr(ref inner)
                            if matches!(**inner, MirType::I8 | MirType::U8)
                    );
                    let expr_is_any = matches!(expr.expr_type, ConcreteType::Any)
                        || context
                            .function
                            .locals
                            .get(&value_id)
                            .map(|local| matches!(local.local_type, MirType::Any))
                            .unwrap_or(false);
                    if (return_type_is_concrete
                        || Self::is_any_conversion_target(&context.return_type))
                        && expr_is_any
                        && !matches!(expr.expr_type, ConcreteType::Null)
                    {
                        trace!(
                            function_name = %context.function.name,
                            return_type = ?context.function.return_type,
                            expr_type = ?expr.expr_type,
                            "Unboxing any return value to function's concrete return type"
                        );
                        // The declared return type when it is one an `any`
                        // converts to; otherwise the function's MirType
                        // return mapped back to a ConcreteType for
                        // emit_unbox_any (which dispatches on ConcreteType).
                        let declared = context.return_type.clone();
                        let target_concrete = match &context.function.return_type {
                            _ if Self::is_any_conversion_target(&declared) => declared,
                            MirType::Ptr(inner) if matches!(**inner, MirType::I8 | MirType::U8) => {
                                ConcreteType::String
                            }
                            MirType::I32 => ConcreteType::Integer,
                            MirType::F64 => ConcreteType::Number,
                            MirType::Bool => ConcreteType::Boolean,
                            _ => ConcreteType::String,
                        };
                        value_id = self.emit_unbox_any(
                            context,
                            value_id,
                            &target_concrete,
                            &expr.location,
                        );
                    }

                    Some(MirOperand::Value(value_id))
                } else {
                    trace!("Void return (no value)");
                    None
                };

                // A `return` inside `onError` regions leaves them.
                self.leave_error_regions(context, None, location);

                // `ensure` postconditions and `always:` invariants are checked
                // before the function returns (11-contracts.md).
                let returned = match &return_value {
                    Some(MirOperand::Value(id)) => Some(*id),
                    _ => None,
                };
                self.emit_return_contract_checks(context, returned, location)?;

                // Create return terminator
                let terminator = MirTerminator::Return {
                    value: return_value.clone(),
                };
                trace!(terminator = ?terminator, "Setting return terminator");
                self.set_block_terminator(context, terminator);
                trace!(current_block = ?self.current_block, "After return terminator");
            }

            // Ensure statement — collect postcondition for injection before returns.
            // The actual condition evaluation happens inside the Return handler above.
            // This statement simply records the condition for deferred checking.
            TastStatement::Ensure {
                condition,
                condition_text,
                location,
            } => {
                context.ensure_conditions.push(ContractCheck {
                    condition: condition.clone(),
                    message: contract_violation_message(
                        "ensure",
                        &context.function.name,
                        location.line,
                        condition_text,
                    ),
                });
            }

            TastStatement::Print {
                expression,
                newline,
                location,
            } => {
                // Build the expression to print
                let value_id = self.build_expression(context, expression)?;

                // AUTO-CONVERSION: non-string values are converted the same way
                // as `print(...)` call arguments (including `integer:64`).
                let string_value_id = self.convert_value_to_string(
                    context,
                    value_id,
                    &expression.expr_type,
                    location,
                )?;

                // NOTE: Use correct function based on newline flag
                // SymbolId(0) = print (no newline), SymbolId(1) = printl (with newline)
                let function_symbol = if *newline {
                    SymbolId(1) // printl
                } else {
                    SymbolId(0) // print
                };

                let instruction = MirInstruction {
                    dest: None, // Print doesn't return a value
                    operation: MirOperation::Call {
                        function: MirOperand::Function(function_symbol),
                        arguments: vec![MirOperand::Value(string_value_id)],
                    },
                    location: location.clone(),
                };

                self.add_instruction(context, instruction);
            }

            TastStatement::If {
                condition,
                then_block,
                else_block,
                result_type: _,
                location,
            } => {
                // Build condition expression
                let condition_id = self.build_expression(context, condition)?;

                // NOTE: Use next_block_id counter instead of blocks.len()
                // This prevents block ID collisions when nested statements create new blocks.
                // The issue is that blocks.len() can be incorrect when blocks are pre-allocated
                // (like the continue block) and nested control flow tries to allocate more blocks.
                let base_block_id = context.function.next_block_id;
                let then_block_id = BasicBlockId(base_block_id);
                let else_block_id = if else_block.is_some() {
                    Some(BasicBlockId(base_block_id + 1))
                } else {
                    None
                };
                let continue_block_id =
                    BasicBlockId(base_block_id + if else_block.is_some() { 2 } else { 1 });
                // Update the counter to reserve all these block IDs
                context.function.next_block_id =
                    base_block_id + if else_block.is_some() { 3 } else { 2 };

                // Pre-allocate continue block to reserve its ID
                context.function.blocks.insert(
                    continue_block_id,
                    MirBasicBlock {
                        id: continue_block_id,
                        label: Some("continue".to_string()),
                        instructions: Vec::new(),
                        terminator: MirTerminator::Unreachable, // Will be replaced
                        location: location.clone(),
                    },
                );

                // Create conditional branch in current block
                let branch = if let Some(else_id) = else_block_id {
                    MirTerminator::Branch {
                        condition: MirOperand::Value(condition_id),
                        true_block: then_block_id,
                        false_block: else_id,
                    }
                } else {
                    MirTerminator::Branch {
                        condition: MirOperand::Value(condition_id),
                        true_block: then_block_id,
                        false_block: continue_block_id,
                    }
                };
                if let Some(branch_block) = self.current_block {
                    context
                        .function
                        .if_merges
                        .insert(branch_block, continue_block_id);
                }
                self.set_block_terminator(context, branch);

                // Build then block
                context.function.blocks.insert(
                    then_block_id,
                    MirBasicBlock {
                        id: then_block_id,
                        label: Some("then".to_string()),
                        instructions: Vec::new(),
                        terminator: MirTerminator::Unreachable, // Will be replaced
                        location: location.clone(),
                    },
                );
                self.current_block = Some(then_block_id);

                // Process then block statements
                self.build_scoped_statement_list(context, &then_block.statements)?;

                // NOTE: Check the THEN BLOCK's terminator, not current_block
                // After processing nested statements (like nested If), current_block may point
                // to a different block. We need to check the then block we just built.
                let then_terminator = context
                    .function
                    .blocks
                    .get(&then_block_id)
                    .map(|b| &b.terminator);

                trace!(
                    then_block_id = ?then_block_id,
                    terminator = ?then_terminator,
                    "Then block check"
                );

                // FIX: Check if block effectively returns (direct Return OR Branch where both branches return)
                // Unreachable here is just a placeholder that should be replaced with Jump
                let has_return = self.block_effectively_returns(context, then_block_id);
                trace!(
                    then_block_id = ?then_block_id,
                    has_return = has_return,
                    "Then block effective return check"
                );

                // NOTE: Handle Jump to continuation for nested control flow.
                //
                // Two cases to handle:
                // 1. Simple then block (no nested control flow): then_block_id needs Jump if it doesn't return
                // 2. Nested control flow: current_block after processing is NOT then_block_id, and THAT
                //    block needs Jump to the OUTER continuation
                //
                // We need to add Jump on blocks that have Unreachable placeholder terminators.
                // We should NOT overwrite meaningful terminators (Branch, Return, Jump).

                // Check if then_block_id itself needs a Jump (simple case, no nested control flow)
                let then_has_meaningful_terminator = context
                    .function
                    .blocks
                    .get(&then_block_id)
                    .map(|b| {
                        matches!(
                            b.terminator,
                            MirTerminator::Return { .. }
                                | MirTerminator::Branch { .. }
                                | MirTerminator::Jump { .. }
                        )
                    })
                    .unwrap_or(false);

                // Get the actual exit block (might be different from then_block_id if nested control flow)
                let actual_exit_block = self.current_block;

                if !has_return {
                    // Need to ensure proper control flow to continuation

                    // Case 1: Simple then block - add Jump on then_block_id
                    if !then_has_meaningful_terminator {
                        trace!("Adding Jump to continue block from then branch (simple case)");
                        let saved_current = self.current_block;
                        self.current_block = Some(then_block_id);
                        self.set_block_terminator(
                            context,
                            MirTerminator::Jump {
                                target: continue_block_id,
                            },
                        );
                        self.current_block = saved_current;
                    }

                    // Case 2: Nested control flow - add Jump on the exit block if it needs one
                    if let Some(exit_block_id) = actual_exit_block {
                        if exit_block_id != then_block_id {
                            // Nested control flow happened - check if exit block needs Jump
                            let exit_has_meaningful_terminator = context
                                .function
                                .blocks
                                .get(&exit_block_id)
                                .map(|b| {
                                    matches!(
                                        b.terminator,
                                        MirTerminator::Return { .. }
                                            | MirTerminator::Branch { .. }
                                            | MirTerminator::Jump { .. }
                                    )
                                })
                                .unwrap_or(false);

                            if !exit_has_meaningful_terminator {
                                trace!(
                                    exit_block_id = ?exit_block_id,
                                    "Adding Jump to continue block from nested control flow exit"
                                );
                                self.current_block = Some(exit_block_id);
                                self.set_block_terminator(
                                    context,
                                    MirTerminator::Jump {
                                        target: continue_block_id,
                                    },
                                );
                            }
                        }
                    }
                } else {
                    trace!(
                        then_block_id = ?then_block_id,
                        has_return = has_return,
                        "Then branch effectively returns, no Jump needed"
                    );
                }

                // Track whether the else branch returns (all paths)
                let else_returns_all_paths = if let Some(else_stmt_block) = else_block {
                    // Safe: else_block_id is always Some when else_block is Some (set together above)
                    let else_id =
                        else_block_id.expect("else_block_id must be set when else_block exists");
                    context.function.blocks.insert(
                        else_id,
                        MirBasicBlock {
                            id: else_id,
                            label: Some("else".to_string()),
                            instructions: Vec::new(),
                            terminator: MirTerminator::Unreachable, // Will be replaced
                            location: location.clone(),
                        },
                    );
                    self.current_block = Some(else_id);

                    // Save current_block before processing else block
                    let before_else = self.current_block;

                    // Process else block statements
                    self.build_scoped_statement_list(context, &else_stmt_block.statements)?;

                    // NOTE: Check if current_block is None after processing else block
                    // If current_block is None, it means all paths in the else block returned
                    // This handles nested if-else-if chains correctly
                    let after_else = self.current_block;

                    // Check if all paths return:
                    // 1. current_block is None (nested if set it to None because both branches returned)
                    // 2. OR current_block points to a block with a Return terminator
                    // FIX: Only Return counts, Unreachable is just a placeholder
                    let else_returns = if after_else.is_none() {
                        true
                    } else if let Some(final_block_id) = after_else {
                        context
                            .function
                            .blocks
                            .get(&final_block_id)
                            .map(|b| matches!(b.terminator, MirTerminator::Return { .. }))
                            .unwrap_or(false)
                    } else {
                        false
                    };

                    trace!(
                        before_else = ?before_else,
                        after_else = ?after_else,
                        else_returns = else_returns,
                        "Else return check"
                    );

                    if !else_returns {
                        // At least one path doesn't return - add jump to continuation
                        // BUT: Only if the block doesn't already have a meaningful terminator
                        let saved_current = self.current_block;
                        if let Some(curr) = saved_current {
                            // NOTE: Check if the block already has a meaningful terminator
                            // Include Jump in the check - an existing Jump is meaningful
                            let has_meaningful_terminator = context
                                .function
                                .blocks
                                .get(&curr)
                                .map(|b| {
                                    matches!(
                                        b.terminator,
                                        MirTerminator::Return { .. }
                                            | MirTerminator::Branch { .. }
                                            | MirTerminator::Jump { .. }
                                    )
                                })
                                .unwrap_or(false);

                            if !has_meaningful_terminator {
                                self.current_block = Some(curr);
                                self.set_block_terminator(
                                    context,
                                    MirTerminator::Jump {
                                        target: continue_block_id,
                                    },
                                );
                            } else {
                                trace!(
                                    block_id = ?curr,
                                    "Else block already has proper terminator, skipping Jump"
                                );
                            }
                        }
                        self.current_block = saved_current;
                    } else {
                        trace!("Else branch: all paths return");
                    }

                    else_returns
                } else {
                    false
                };

                // Continue block was already created above to reserve its ID
                // No need to create it again here

                // Check if both branches have return terminators
                let then_has_return = context
                    .function
                    .blocks
                    .get(&then_block_id)
                    .map(|b| matches!(b.terminator, MirTerminator::Return { .. }))
                    .unwrap_or(false);

                trace!(
                    then_has_return = then_has_return,
                    else_returns_all_paths = else_returns_all_paths,
                    current_block = ?self.current_block,
                    "If statement final check"
                );

                // NOTE: Handle continue block based on whether branches return
                // Use else_returns_all_paths instead of checking the else block's entry terminator
                if then_has_return && else_returns_all_paths && else_block.is_some() {
                    // Both branches return - continue block is truly unreachable
                    // Set current_block to None to prevent ensure_function_termination from adding a return
                    trace!("Both branches return, setting current_block to None (unreachable)");
                    self.current_block = None;
                } else {
                    // At least one branch doesn't return - continue block is reachable
                    // Set current_block to continue block so execution can proceed
                    trace!(continue_block_id = ?continue_block_id, "At least one branch continues");
                    self.current_block = Some(continue_block_id);
                }
            }

            TastStatement::For {
                iterator: _,
                iterator_name,
                iterable,
                body,
                location,
            } => {
                // OPTIMIZATION: Check if iterable is a Range expression
                // If so, generate optimized loop code directly instead of building an array
                if let TastExpressionKind::Range {
                    start,
                    end,
                    step,
                    inclusive,
                } = &iterable.kind
                {
                    trace!("Detected Range expression in For loop, generating optimized code");

                    // Generate optimized range loop directly
                    return self.build_range_for_loop(
                        context,
                        iterator_name,
                        start,
                        end,
                        step.as_deref(),
                        *inclusive,
                        body,
                        location,
                    );
                }

                // Build the iterable expression (e.g., array, range). An
                // `any` holding a string walks its characters, one holding a
                // JSON array its elements (`__any_iterable`).
                let iterable_value = self.build_expression(context, iterable)?;
                let iterable_is_any = matches!(iterable.expr_type, ConcreteType::Any);
                // A string is walked byte by byte, like `.length()` and
                // `.charAt(i)` count it: its length sits at offset 0 like a
                // list's, and each step binds `string.charAt(text, i)`.
                let iterable_is_string = matches!(iterable.expr_type, ConcreteType::String);
                let iterable_value = if iterable_is_any {
                    let list_type = self
                        .convert_concrete_type(&ConcreteType::Array(Box::new(ConcreteType::Any)));
                    self.emit_named_call(
                        context,
                        crate::stdlib::json_class::ANY_ITERABLE,
                        vec![MirOperand::Value(iterable_value)],
                        list_type,
                        location,
                    )
                } else {
                    iterable_value
                };

                // Create loop blocks
                // NOTE: Use next_block_id counter instead of blocks.len() to prevent
                // block ID collisions when nested control flow creates its own blocks.
                let base_block_id = context.function.next_block_id;
                let header_block_id = BasicBlockId(base_block_id);
                let body_block_id = BasicBlockId(base_block_id + 1);
                let increment_block_id = BasicBlockId(base_block_id + 2);
                let exit_block_id = BasicBlockId(base_block_id + 3);
                // Reserve all 4 block IDs
                context.function.next_block_id = base_block_id + 4;

                // CRITICAL: Pre-insert placeholder blocks to reserve their IDs
                // This prevents nested IF statements from creating blocks with the same IDs
                for (block_id, label) in [
                    (header_block_id, "for_header"),
                    (body_block_id, "for_body"),
                    (increment_block_id, "for_increment"),
                    (exit_block_id, "for_exit"),
                ] {
                    context.function.blocks.insert(
                        block_id,
                        MirBasicBlock {
                            id: block_id,
                            label: Some(label.to_string()),
                            instructions: Vec::new(),
                            terminator: MirTerminator::Unreachable, // Will be replaced
                            location: location.clone(),
                        },
                    );
                }

                // Create iterator index variable (starts at 0)
                let index_value_id = ValueId(context.function.next_value_id);
                context.function.next_value_id += 1;

                // NOTE: Register index ValueId as a local
                self.register_temp_local(context, index_value_id, MirType::I32, location.clone());

                // Initialize index to 0
                let init_instruction = MirInstruction {
                    dest: Some(index_value_id),
                    operation: MirOperation::Copy {
                        source: MirOperand::Constant(MirConstant::Integer(0)),
                    },
                    location: location.clone(),
                };
                self.add_instruction(context, init_instruction);

                // Save the init block ID (current block) for Phi node
                let init_block_id = self.current_block.expect("No current block for loop init");

                // We'll create current_index_value_id here so we can set it in init block
                // (before creating header block)
                let current_index_value_id = ValueId(context.function.next_value_id);
                context.function.next_value_id += 1;
                self.register_temp_local(
                    context,
                    current_index_value_id,
                    MirType::I32,
                    location.clone(),
                );

                // Set current_index to initial value (0) in init block
                let init_current_instruction = MirInstruction {
                    dest: Some(current_index_value_id),
                    operation: MirOperation::Copy {
                        source: MirOperand::Value(index_value_id),
                    },
                    location: location.clone(),
                };
                self.add_instruction(context, init_current_instruction);

                // Create iterator value variable for current element
                let iterator_value_id = ValueId(context.function.next_value_id);
                context.function.next_value_id += 1;

                // The loop variable and the body's declarations are bound in
                // a scope of their own, so they do not replace an outer
                // variable of the same name.
                context
                    .scope_stack
                    .push(HashMap::from([(iterator_name.clone(), iterator_value_id)]));

                // Create local for iterator variable.
                //
                // Derive the MIR type from the iterable's element type. The element is
                // loaded out of the list and bound to this local; downstream codegen
                // (e.g. print, method dispatch) reads the local's type to pick the
                // right runtime path. Hardcoding I32 here breaks list<string> iteration
                // because the string-pointer element ends up routed through the integer
                // print path (RUNTIME_ITERATE_LIST_STRING_CRASH).
                use crate::typechecker::tast::ConcreteType;
                let element_mir_type = match &iterable.expr_type {
                    ConcreteType::Array(elem) => MirType::from_concrete_type(elem),
                    ConcreteType::Any | ConcreteType::String => {
                        MirType::from_concrete_type(&iterable.expr_type)
                    }
                    _ => MirType::I32,
                };
                let iterator_local = MirLocal {
                    name: Some(iterator_name.clone()),
                    local_type: element_mir_type.clone(),
                    is_mutable: false,
                    location: location.clone(),
                };
                context
                    .function
                    .locals
                    .insert(iterator_value_id, iterator_local);

                // Jump to header block
                self.set_block_terminator(
                    context,
                    MirTerminator::Jump {
                        target: header_block_id,
                    },
                );

                // Switch to header block (already pre-allocated)
                self.current_block = Some(header_block_id);

                // SSA FIX: Create Phi node to merge index values from different predecessors
                // - From init block: initial 0
                // - From body block: incremented value
                // current_index_value_id was already created and set in init block
                // Create Phi node with init block predecessor
                // Body block predecessor will be added later after we know the incremented ValueId
                let phi_instruction = MirInstruction {
                    dest: Some(current_index_value_id),
                    operation: MirOperation::Phi {
                        incoming: vec![(init_block_id, MirOperand::Value(index_value_id))],
                    },
                    location: location.clone(),
                };
                self.add_instruction(context, phi_instruction);

                // Get array length (for bounds checking)
                let length_value_id = ValueId(context.function.next_value_id);
                context.function.next_value_id += 1;

                // NOTE: Register length ValueId as a local
                self.register_temp_local(context, length_value_id, MirType::I32, location.clone());

                // Load array length directly from memory (length is at offset 0)
                let length_instruction = MirInstruction {
                    dest: Some(length_value_id),
                    operation: MirOperation::Load {
                        source: MirOperand::Value(iterable_value),
                    },
                    location: location.clone(),
                };
                self.add_instruction(context, length_instruction);

                // Compare index < length (use the reloaded current_index_value_id)
                let condition_value_id = ValueId(context.function.next_value_id);
                context.function.next_value_id += 1;

                // NOTE: Register condition ValueId as a local
                self.register_temp_local(
                    context,
                    condition_value_id,
                    MirType::I32, // Boolean represented as I32
                    location.clone(),
                );

                let compare_instruction = MirInstruction {
                    dest: Some(condition_value_id),
                    operation: MirOperation::BinaryOp {
                        op: MirBinaryOp::Lt,
                        left: MirOperand::Value(current_index_value_id),
                        right: MirOperand::Value(length_value_id),
                    },
                    location: location.clone(),
                };
                self.add_instruction(context, compare_instruction);

                // Conditional branch: if index < length goto body else goto exit
                self.set_block_terminator(
                    context,
                    MirTerminator::Branch {
                        condition: MirOperand::Value(condition_value_id),
                        true_block: body_block_id,
                        false_block: exit_block_id,
                    },
                );

                // Switch to body block (already pre-allocated)
                self.current_block = Some(body_block_id);

                // MEMORY MANAGEMENT: per-iteration `mem_scope_push`/`pop`
                // is sound (and necessary for long-running handlers that
                // walk data with `iterate` + `string.split` + `string.trim`
                // chains — see
                // COMPILER-NO-PER-ITERATION-SCOPE-POP-LEAKS-INTRA-REQUEST-HEAP)
                // ONLY when the body cannot leak a pointer into outer
                // scope across the pop. `body_is_iter_scope_safe` enforces
                // that — see its doc comment for the exact disqualifiers.
                //
                // Skipping per-iter scope on unsafe loops preserves the
                // fix for RUNTIME-CONSECUTIVE-IF-ITERATE-DROPPED (the
                // `errs = add_err(errs, ...)` accumulator shape).
                // Mirrors the while-loop pattern introduced in a3a8e521.
                let has_iter_scope = self.body_is_iter_scope_safe(body);

                // Push loop context so break/continue can emit the
                // matching `mem_scope_pop` when `has_iter_scope` is set.
                context.loop_stack.push(LoopContext {
                    continue_block: increment_block_id,
                    break_block: exit_block_id,
                    has_iter_scope,
                });

                if has_iter_scope {
                    self.emit_mem_scope_push(context, location.clone());
                }

                if iterable_is_string {
                    let char_at = self.builtin_symbol("string.charAt", location)?;
                    self.add_instruction(
                        context,
                        MirInstruction {
                            dest: Some(iterator_value_id),
                            operation: MirOperation::Call {
                                function: MirOperand::Function(char_at),
                                arguments: vec![
                                    MirOperand::Value(iterable_value),
                                    MirOperand::Value(current_index_value_id),
                                ],
                            },
                            location: location.clone(),
                        },
                    );
                } else {
                    // NOTE: Get the address of the element, then LOAD the value
                    // GetElementPtr returns a pointer, not the value itself!

                    // Step 1: Get element pointer.
                    // The pointer carries the element MIR type as its inner T — GEP codegen
                    // reads it to pick the right per-element stride (4 bytes for i32-class,
                    // 8 bytes for f64/i64). Hardcoding Ptr<I32> here made list<number>
                    // iteration decode every element after the first as garbage
                    // (RUNTIME_ITERATE_LIST_NUMBER_WRONG_LOAD).
                    let element_ptr_value_id = ValueId(context.function.next_value_id);
                    context.function.next_value_id += 1;
                    self.register_temp_local(
                        context,
                        element_ptr_value_id,
                        MirType::Ptr(Box::new(element_mir_type.clone())),
                        location.clone(),
                    );

                    trace!(current_block = ?self.current_block, "Before GetElementPtr");
                    let get_ptr_instruction = MirInstruction {
                        dest: Some(element_ptr_value_id),
                        operation: MirOperation::GetElementPtr {
                            base: MirOperand::Value(iterable_value),
                            indices: vec![MirOperand::Value(current_index_value_id)],
                            is_array: true, // Array iteration - needs header offset
                        },
                        location: location.clone(),
                    };
                    self.add_instruction(context, get_ptr_instruction);
                    trace!(
                        instruction_count = context
                            .function
                            .blocks
                            .get(&body_block_id)
                            .map(|b| b.instructions.len())
                            .unwrap_or(0),
                        "After GetElementPtr"
                    );

                    // Step 2: Load the actual value from that pointer
                    let load_element_instruction = MirInstruction {
                        dest: Some(iterator_value_id),
                        operation: MirOperation::Load {
                            source: MirOperand::Value(element_ptr_value_id),
                        },
                        location: location.clone(),
                    };
                    self.add_instruction(context, load_element_instruction);
                }

                trace!(
                    function_name = %context.function.name,
                    instruction_count = context.function.blocks.get(&body_block_id).map(|b| b.instructions.len()).unwrap_or(0),
                    "Before processing iterate body statements"
                );

                // Process loop body statements
                self.build_statement_list(context, &body.statements)?;
                context.scope_stack.pop();

                trace!(
                    instruction_count = context
                        .function
                        .blocks
                        .get(&body_block_id)
                        .map(|b| b.instructions.len())
                        .unwrap_or(0),
                    "After processing iterate body statements"
                );

                // Pop loop context now that body statements are done.
                context.loop_stack.pop();

                // After the body, the block control ended in (which differs
                // from the body's first block when the body has nested
                // control flow) continues with the increment block unless it
                // already ends in a return, break or continue. Break and
                // continue emit their own `mem_scope_pop`, so the closing pop
                // of the entry `mem_scope_push` belongs only to the
                // fall-through path.
                if !self.current_block_terminated(context) {
                    if has_iter_scope {
                        self.emit_mem_scope_pop(context, location.clone());
                    }
                    self.set_block_terminator(
                        context,
                        MirTerminator::Jump {
                            target: increment_block_id,
                        },
                    );
                }

                // Switch to increment block (already pre-allocated)
                self.current_block = Some(increment_block_id);

                // Increment index: index = index + 1
                let incremented_value_id = ValueId(context.function.next_value_id);
                context.function.next_value_id += 1;

                // NOTE: Register incremented ValueId as a local
                self.register_temp_local(
                    context,
                    incremented_value_id,
                    MirType::I32,
                    location.clone(),
                );

                let increment_instruction = MirInstruction {
                    dest: Some(incremented_value_id),
                    operation: MirOperation::BinaryOp {
                        op: MirBinaryOp::Add,
                        left: MirOperand::Value(current_index_value_id),
                        right: MirOperand::Constant(MirConstant::Integer(1)),
                    },
                    location: location.clone(),
                };
                self.add_instruction(context, increment_instruction);

                // SSA FIX: Copy the incremented value to the Phi result local
                // This ensures the Phi node sees the updated value on the next iteration
                let update_phi_instruction = MirInstruction {
                    dest: Some(current_index_value_id),
                    operation: MirOperation::Copy {
                        source: MirOperand::Value(incremented_value_id),
                    },
                    location: location.clone(),
                };
                self.add_instruction(context, update_phi_instruction);

                // SSA FIX: Update the Phi node in the header block with the INCREMENT BLOCK's incremented value
                // The Phi node merges:
                // - init_block → index_value_id (0)
                // - increment_block → incremented_value_id (updated counter)
                if let Some(header_block) = context.function.blocks.get_mut(&header_block_id) {
                    if let Some(first_instr) = header_block.instructions.first_mut() {
                        if let MirOperation::Phi { incoming } = &mut first_instr.operation {
                            incoming.push((
                                increment_block_id,
                                MirOperand::Value(incremented_value_id),
                            ));
                        }
                    }
                }

                // Jump back to header from increment block
                self.set_block_terminator(
                    context,
                    MirTerminator::Jump {
                        target: header_block_id,
                    },
                );

                // Switch to exit block (already pre-allocated)
                self.current_block = Some(exit_block_id);
            }

            TastStatement::While {
                condition,
                body,
                location,
            } => {
                // While loop structure:
                // entry block -> header (condition check) -> body -> header
                //                                        -> exit

                // NOTE: Use next_block_id counter instead of blocks.len() to prevent
                // block ID collisions when nested control flow creates its own blocks.
                let base_block_id = context.function.next_block_id;
                let header_block_id = BasicBlockId(base_block_id);
                let body_block_id = BasicBlockId(base_block_id + 1);
                let exit_block_id = BasicBlockId(base_block_id + 2);
                // Reserve all 3 block IDs
                context.function.next_block_id = base_block_id + 3;

                // Pre-insert placeholder blocks to reserve their IDs
                for (block_id, label) in [
                    (header_block_id, "while_header"),
                    (body_block_id, "while_body"),
                    (exit_block_id, "while_exit"),
                ] {
                    context.function.blocks.insert(
                        block_id,
                        MirBasicBlock {
                            id: block_id,
                            label: Some(label.to_string()),
                            instructions: Vec::new(),
                            terminator: MirTerminator::Unreachable, // Will be replaced
                            location: location.clone(),
                        },
                    );
                }

                // Jump from current (entry) block to header
                self.set_block_terminator(
                    context,
                    MirTerminator::Jump {
                        target: header_block_id,
                    },
                );

                // Switch to header block (condition check)
                self.current_block = Some(header_block_id);

                // Build the condition into a scratch block first. A condition
                // that makes blocks of its own (if-then-else, onError, `and` /
                // `or` with such a right side) ends in a different block than
                // the one it started in, and the terminator of the header
                // would then be the condition's internal branch, not the
                // loop test the codegen expects there.
                let cond_block_id = BasicBlockId(context.function.next_block_id);
                context.function.next_block_id += 1;
                context.function.blocks.insert(
                    cond_block_id,
                    MirBasicBlock {
                        id: cond_block_id,
                        label: Some("while_cond".to_string()),
                        instructions: Vec::new(),
                        terminator: MirTerminator::Unreachable,
                        location: location.clone(),
                    },
                );
                self.current_block = Some(cond_block_id);
                let condition_id = self.build_expression(context, condition)?;

                let loop_test = MirTerminator::Branch {
                    condition: MirOperand::Value(condition_id),
                    true_block: body_block_id,
                    false_block: exit_block_id,
                };
                if self.current_block == Some(cond_block_id) {
                    // Straight-line condition: it is the header's own test.
                    if let Some(cond_block) = context.function.blocks.remove(&cond_block_id) {
                        if let Some(header) = context.function.blocks.get_mut(&header_block_id) {
                            header.instructions.extend(cond_block.instructions);
                        }
                    }
                    self.current_block = Some(header_block_id);
                    self.set_block_terminator(context, loop_test);
                } else {
                    // The condition spans several blocks. The header stays the
                    // loop's entry and `continue` target and always enters the
                    // condition; the block the condition ends in makes the
                    // real body/exit decision.
                    self.set_block_terminator(context, loop_test);
                    if let Some(header) = context.function.blocks.get_mut(&header_block_id) {
                        header.terminator = MirTerminator::Branch {
                            condition: MirOperand::Constant(MirConstant::Boolean(true)),
                            true_block: cond_block_id,
                            false_block: exit_block_id,
                        };
                    }
                }

                // Switch to body block
                self.current_block = Some(body_block_id);

                // MEMORY MANAGEMENT: per-iteration `mem_scope_push`/`pop`
                // is sound (and necessary for long-running loops with many
                // transient string allocations — e.g. frame.ui's
                // `find_unescaped_quote` substring-per-iter scanner) ONLY
                // when the body cannot leak a pointer into outer scope
                // across the pop. `body_is_iter_scope_safe` enforces that
                // — see its doc comment for the exact disqualifiers.
                //
                // Skipping per-iter scope on unsafe loops preserves the
                // fix for RUNTIME-CONSECUTIVE-IF-ITERATE-DROPPED. Emitting
                // it on safe loops restores the memory hygiene
                // `8c25d971` over-corrected away
                // (FRAME-UI-ASSEMBLE-PAGE-COMPANION-NO-ROUTES-MOUNTED).
                let has_iter_scope = self.body_is_iter_scope_safe(body);

                // Push loop context for break/continue statements
                context.loop_stack.push(LoopContext {
                    continue_block: header_block_id,
                    break_block: exit_block_id,
                    has_iter_scope,
                });

                if has_iter_scope {
                    self.emit_mem_scope_push(context, location.clone());
                }

                // Process body statements
                self.build_scoped_statement_list(context, &body.statements)?;

                // Pop loop context after processing body
                context.loop_stack.pop();

                // A body that falls through closes the entry
                // `mem_scope_push` and jumps back to the header; break and
                // continue emitted their own pop and jump already.
                if !self.current_block_terminated(context) {
                    if has_iter_scope {
                        self.emit_mem_scope_pop(context, location.clone());
                    }
                    self.set_block_terminator(
                        context,
                        MirTerminator::Jump {
                            target: header_block_id,
                        },
                    );
                }

                // Switch to exit block for subsequent statements
                self.current_block = Some(exit_block_id);
            }

            TastStatement::LaterAssignment {
                variable,
                symbol_id: _,
                expression,
                location,
            } => {
                // `later name = start f(...)` (19-async.md): a call is
                // deferred to a task and `name` is bound to its environment
                // block; reading `name` awaits the task (`async_tasks.rs`).
                // Any other expression has its value already, so the binding
                // is a copy.
                let variable_value_id = if Self::is_deferrable_call(expression) {
                    let (env, binding) =
                        self.emit_async_task(context, expression, true, location)?;
                    context.later_bindings.insert(env, binding);
                    env
                } else {
                    let variable_value_id = ValueId(context.function.next_value_id);
                    context.function.next_value_id += 1;
                    let mir_type = self.convert_concrete_type(&expression.expr_type);
                    self.register_temp_local(
                        context,
                        variable_value_id,
                        mir_type,
                        location.clone(),
                    );
                    let value_id = self.build_expression(context, expression)?;
                    self.add_instruction(
                        context,
                        MirInstruction {
                            dest: Some(variable_value_id),
                            operation: MirOperation::AsyncAssign {
                                source: MirOperand::Value(value_id),
                            },
                            location: location.clone(),
                        },
                    );
                    variable_value_id
                };

                if let Some(current_scope) = context.scope_stack.last_mut() {
                    current_scope.insert(variable.clone(), variable_value_id);
                }
            }

            TastStatement::Background {
                expression,
                location,
            } => {
                // `background f(...)` (19-async.md): a call is deferred to a
                // task whose result is discarded (`async_tasks.rs`). Any
                // other expression has no call to defer and is evaluated
                // where it stands.
                if Self::is_deferrable_call(expression) {
                    self.emit_async_task(context, expression, false, location)?;
                } else {
                    self.build_expression(context, expression)?;
                }
            }

            TastStatement::Break { location } => {
                // Break jumps to the exit block of the innermost loop.
                // When that loop wraps its body in a per-iteration
                // `mem_scope_push`/`pop` pair (LoopContext::has_iter_scope),
                // we MUST emit the matching `mem_scope_pop` here — the
                // natural body-end pop is skipped by the jump, and leaving
                // it unpaired would put a stale mark on the host's scope
                // stack and leak the entry frame on every break exit.
                let loop_info = context
                    .loop_stack
                    .last()
                    .map(|ctx| (ctx.break_block, ctx.has_iter_scope));

                // Leave the `onError` regions entered inside this loop.
                let loop_depth = context.loop_stack.len();
                self.leave_error_regions(context, Some(loop_depth), location);

                if let Some((target_block, has_iter_scope)) = loop_info {
                    if has_iter_scope {
                        self.emit_mem_scope_pop(context, location.clone());
                    }
                    self.set_block_terminator(
                        context,
                        MirTerminator::Jump {
                            target: target_block,
                        },
                    );
                } else {
                    return Err(vec![CompilerError::validation_error(
                        "break statement used outside of a loop",
                        location.clone(),
                    )]);
                }
            }

            TastStatement::Continue { location } => {
                // Continue jumps to the header block of the innermost loop.
                // Same `has_iter_scope` invariant as Break above: when the
                // body is wrapped in per-iter push/pop, the natural pop
                // sits at the body end; jumping back to the header would
                // skip it and unbalance the host's scope stack.
                let loop_info = context
                    .loop_stack
                    .last()
                    .map(|ctx| (ctx.continue_block, ctx.has_iter_scope));

                // Leave the `onError` regions entered inside this loop.
                let loop_depth = context.loop_stack.len();
                self.leave_error_regions(context, Some(loop_depth), location);

                if let Some((target_block, has_iter_scope)) = loop_info {
                    if has_iter_scope {
                        self.emit_mem_scope_pop(context, location.clone());
                    }
                    self.set_block_terminator(
                        context,
                        MirTerminator::Jump {
                            target: target_block,
                        },
                    );
                } else {
                    return Err(vec![CompilerError::validation_error(
                        "continue statement used outside of a loop",
                        location.clone(),
                    )]);
                }
            }

            TastStatement::Require {
                condition,
                condition_text,
                location,
            } => {
                // `require <condition>`: checked when the function is called.
                // A false condition prints the contract violation and stops
                // (11-contracts.md "Error on violation"; RUN005).
                let condition_value = self.build_expression(context, condition)?;
                let message = contract_violation_message(
                    "require",
                    &context.function.name,
                    location.line,
                    condition_text,
                );
                self.emit_fatal_check(
                    context,
                    condition_value,
                    "require",
                    FatalReport::Text(message),
                    location,
                )?;
            }
        }

        Ok(())
    }
    pub(super) fn build_range_for_loop(
        &mut self,
        context: &mut FunctionBuildContext,
        iterator_name: &str,
        start: &TastExpression,
        end: &TastExpression,
        step: Option<&TastExpression>,
        inclusive: bool,
        body: &TastBlock,
        location: &SourceLocation,
    ) -> Result<(), Vec<CompilerError>> {
        trace!(
            iterator_name = %iterator_name,
            inclusive = inclusive,
            has_step = step.is_some(),
            "Building optimized range for loop"
        );

        // Evaluate start, end, and optionally step expressions
        let start_value_id = self.build_expression(context, start)?;
        let end_value_id = self.build_expression(context, end)?;
        let step_value_id = match step {
            Some(step_expr) => Some(self.build_expression(context, step_expr)?),
            None => None,
        };

        // The counter is an `integer:64` when a bound or the step is one
        // (the type checker types the loop variable the same way), otherwise
        // an `integer`; the other values are widened to it.
        let is_int64 = |context: &FunctionBuildContext, id: ValueId| {
            context
                .function
                .locals
                .get(&id)
                .is_some_and(|l| matches!(l.local_type, MirType::I64 | MirType::U64))
        };
        let counter_type = if [Some(start_value_id), Some(end_value_id), step_value_id]
            .into_iter()
            .flatten()
            .any(|id| is_int64(context, id))
        {
            MirType::I64
        } else {
            MirType::I32
        };
        let counter_constant = |value: i64| match counter_type {
            MirType::I64 => MirConstant::Integer64(value),
            _ => MirConstant::Integer(value),
        };
        let start_value_id = self.widen_range_value(context, start_value_id, &counter_type);
        let end_value_id = self.widen_range_value(context, end_value_id, &counter_type);
        let step_value_id = match step_value_id {
            Some(id) => self.widen_range_value(context, id, &counter_type),
            None => {
                // Default step is 1
                let default_step_id = ValueId(context.function.next_value_id);
                context.function.next_value_id += 1;
                self.register_temp_local(
                    context,
                    default_step_id,
                    counter_type.clone(),
                    location.clone(),
                );
                let default_step_instruction = MirInstruction {
                    dest: Some(default_step_id),
                    operation: MirOperation::Copy {
                        source: MirOperand::Constant(counter_constant(1)),
                    },
                    location: location.clone(),
                };
                self.add_instruction(context, default_step_instruction);
                default_step_id
            }
        };

        // Determine if we're counting down (negative step)
        // We'll detect this at runtime by checking if step < 0
        let is_negative_step_id = ValueId(context.function.next_value_id);
        context.function.next_value_id += 1;
        self.register_temp_local(context, is_negative_step_id, MirType::I32, location.clone());
        let zero_id = ValueId(context.function.next_value_id);
        context.function.next_value_id += 1;
        self.register_temp_local(context, zero_id, counter_type.clone(), location.clone());
        let zero_instruction = MirInstruction {
            dest: Some(zero_id),
            operation: MirOperation::Copy {
                source: MirOperand::Constant(counter_constant(0)),
            },
            location: location.clone(),
        };
        self.add_instruction(context, zero_instruction);
        let is_negative_instruction = MirInstruction {
            dest: Some(is_negative_step_id),
            operation: MirOperation::BinaryOp {
                op: MirBinaryOp::Lt, // step < 0
                left: MirOperand::Value(step_value_id),
                right: MirOperand::Value(zero_id),
            },
            location: location.clone(),
        };
        self.add_instruction(context, is_negative_instruction);

        // NOTE: Use next_block_id counter instead of blocks.len() to prevent
        // block ID collisions when nested control flow creates its own blocks.
        let base_block_id = context.function.next_block_id;
        let header_block_id = BasicBlockId(base_block_id);
        let body_block_id = BasicBlockId(base_block_id + 1);
        let increment_block_id = BasicBlockId(base_block_id + 2);
        let exit_block_id = BasicBlockId(base_block_id + 3);
        // Reserve all 4 block IDs
        context.function.next_block_id = base_block_id + 4;

        // Pre-insert placeholder blocks to reserve their IDs
        // This prevents nested IF statements from creating blocks with the same IDs
        for (block_id, label) in [
            (header_block_id, "range_for_header"),
            (body_block_id, "range_for_body"),
            (increment_block_id, "range_for_increment"),
            (exit_block_id, "range_for_exit"),
        ] {
            context.function.blocks.insert(
                block_id,
                MirBasicBlock {
                    id: block_id,
                    label: Some(label.to_string()),
                    instructions: Vec::new(),
                    terminator: MirTerminator::Unreachable, // Will be replaced
                    location: location.clone(),
                },
            );
        }

        // Create iterator variable (this is the loop counter, starts at start value)
        let iterator_value_id = ValueId(context.function.next_value_id);
        context.function.next_value_id += 1;

        // Register iterator as local
        self.register_temp_local(
            context,
            iterator_value_id,
            counter_type.clone(),
            location.clone(),
        );

        // Initialize iterator to start value
        let init_instruction = MirInstruction {
            dest: Some(iterator_value_id),
            operation: MirOperation::Copy {
                source: MirOperand::Value(start_value_id),
            },
            location: location.clone(),
        };
        self.add_instruction(context, init_instruction);

        // Create local for iterator variable
        let iterator_local = MirLocal {
            name: Some(iterator_name.to_string()),
            local_type: counter_type.clone(),
            is_mutable: true, // Mutable because it gets incremented
            location: location.clone(),
        };
        context
            .function
            .locals
            .insert(iterator_value_id, iterator_local);

        // Save init block ID for Phi node
        let init_block_id = self
            .current_block
            .expect("No current block for range loop init");

        // Create current_iterator for SSA Phi node
        let current_iterator_value_id = ValueId(context.function.next_value_id);
        context.function.next_value_id += 1;
        self.register_temp_local(
            context,
            current_iterator_value_id,
            counter_type.clone(),
            location.clone(),
        );

        // Set when adding the step wrapped past the end of the counter's
        // range: the true next value lies beyond every possible end, so the
        // loop stops (a range ending at the largest integer terminates).
        let wrapped_value_id = ValueId(context.function.next_value_id);
        context.function.next_value_id += 1;
        self.register_temp_local(context, wrapped_value_id, MirType::I32, location.clone());
        self.add_instruction(
            context,
            MirInstruction {
                dest: Some(wrapped_value_id),
                operation: MirOperation::Copy {
                    source: MirOperand::Constant(MirConstant::Boolean(false)),
                },
                location: location.clone(),
            },
        );

        // Set current_iterator to initial value in init block
        let init_current_instruction = MirInstruction {
            dest: Some(current_iterator_value_id),
            operation: MirOperation::Copy {
                source: MirOperand::Value(iterator_value_id),
            },
            location: location.clone(),
        };
        self.add_instruction(context, init_current_instruction);

        // Jump to header block
        self.set_block_terminator(
            context,
            MirTerminator::Jump {
                target: header_block_id,
            },
        );

        // Switch to header block (already pre-allocated)
        self.current_block = Some(header_block_id);

        // SSA Phi node to merge iterator values
        let phi_instruction = MirInstruction {
            dest: Some(current_iterator_value_id),
            operation: MirOperation::Phi {
                incoming: vec![(init_block_id, MirOperand::Value(iterator_value_id))],
            },
            location: location.clone(),
        };
        self.add_instruction(context, phi_instruction);

        // Compare: For direction-aware comparison, we need to handle both positive and negative steps
        // Positive step: iterator <= end (or < end if not inclusive)
        // Negative step: iterator >= end (or > end if not inclusive)
        //
        // Runtime logic: condition = (is_negative_step AND (iter >= end)) OR (!is_negative_step AND (iter <= end))
        // For simplicity, we generate both comparisons and select using the is_negative flag

        // Positive comparison: iter <= end (or < end)
        let pos_cond_value_id = ValueId(context.function.next_value_id);
        context.function.next_value_id += 1;
        self.register_temp_local(context, pos_cond_value_id, MirType::I32, location.clone());
        let pos_comparison_op = if inclusive {
            MirBinaryOp::Le
        } else {
            MirBinaryOp::Lt
        };
        let pos_compare_instruction = MirInstruction {
            dest: Some(pos_cond_value_id),
            operation: MirOperation::BinaryOp {
                op: pos_comparison_op,
                left: MirOperand::Value(current_iterator_value_id),
                right: MirOperand::Value(end_value_id),
            },
            location: location.clone(),
        };
        self.add_instruction(context, pos_compare_instruction);

        // Negative comparison: iter >= end (or > end)
        let neg_cond_value_id = ValueId(context.function.next_value_id);
        context.function.next_value_id += 1;
        self.register_temp_local(context, neg_cond_value_id, MirType::I32, location.clone());
        let neg_comparison_op = if inclusive {
            MirBinaryOp::Ge
        } else {
            MirBinaryOp::Gt
        };
        let neg_compare_instruction = MirInstruction {
            dest: Some(neg_cond_value_id),
            operation: MirOperation::BinaryOp {
                op: neg_comparison_op,
                left: MirOperand::Value(current_iterator_value_id),
                right: MirOperand::Value(end_value_id),
            },
            location: location.clone(),
        };
        self.add_instruction(context, neg_compare_instruction);

        // Select condition based on step direction
        // in_range = is_negative ? neg_cond : pos_cond
        let in_range_value_id = ValueId(context.function.next_value_id);
        context.function.next_value_id += 1;
        self.register_temp_local(context, in_range_value_id, MirType::I32, location.clone());
        let select_instruction = MirInstruction {
            dest: Some(in_range_value_id),
            operation: MirOperation::Select {
                condition: MirOperand::Value(is_negative_step_id),
                true_value: MirOperand::Value(neg_cond_value_id),
                false_value: MirOperand::Value(pos_cond_value_id),
            },
            location: location.clone(),
        };
        self.add_instruction(context, select_instruction);

        // condition = in_range and not wrapped
        let not_wrapped_value_id = ValueId(context.function.next_value_id);
        let condition_value_id = ValueId(context.function.next_value_id + 1);
        context.function.next_value_id += 2;
        for id in [not_wrapped_value_id, condition_value_id] {
            self.register_temp_local(context, id, MirType::I32, location.clone());
        }
        self.add_instruction(
            context,
            MirInstruction {
                dest: Some(not_wrapped_value_id),
                operation: MirOperation::BinaryOp {
                    op: MirBinaryOp::Eq,
                    left: MirOperand::Value(wrapped_value_id),
                    right: MirOperand::Constant(MirConstant::Integer(0)),
                },
                location: location.clone(),
            },
        );
        self.add_instruction(
            context,
            MirInstruction {
                dest: Some(condition_value_id),
                operation: MirOperation::BinaryOp {
                    op: MirBinaryOp::And,
                    left: MirOperand::Value(in_range_value_id),
                    right: MirOperand::Value(not_wrapped_value_id),
                },
                location: location.clone(),
            },
        );

        // NOTE: We'll set the header's terminator later (exit_block_id is now pre-allocated)

        // Switch to body block (already pre-allocated)
        self.current_block = Some(body_block_id);

        // MEMORY MANAGEMENT: per-iteration `mem_scope_push`/`pop` is
        // sound (and necessary for long-running range loops with many
        // transient string allocations) ONLY when the body cannot leak
        // a pointer into outer scope across the pop.
        // `body_is_iter_scope_safe` enforces that — see its doc comment
        // for the exact disqualifiers. Mirrors the iterate / while loop
        // pattern; preserves the fix for
        // RUNTIME-CONSECUTIVE-IF-ITERATE-DROPPED on accumulator shapes
        // and restores per-iter hygiene for the
        // COMPILER-NO-PER-ITERATION-SCOPE-POP-LEAKS-INTRA-REQUEST-HEAP
        // family of leaks.
        let has_iter_scope = self.body_is_iter_scope_safe(body);

        // Push loop context so break/continue inside this range loop
        // can target our exit/increment blocks and emit the matching
        // `mem_scope_pop` when `has_iter_scope` is set.
        context.loop_stack.push(LoopContext {
            continue_block: increment_block_id,
            break_block: exit_block_id,
            has_iter_scope,
        });

        if has_iter_scope {
            self.emit_mem_scope_push(context, location.clone());
        }

        // Push a new scope for the loop body
        context.scope_stack.push(HashMap::new());

        // Update the scope's iterator variable to point to current_iterator_value_id
        // so the body uses the Phi-merged value
        if let Some(current_scope) = context.scope_stack.last_mut() {
            current_scope.insert(iterator_name.to_string(), current_iterator_value_id);
        }

        // Build loop body
        trace!(
            statement_count = body.statements.len(),
            current_block = ?self.current_block,
            "Building range for loop body"
        );
        self.build_statement_list(context, &body.statements)?;
        trace!(current_block = ?self.current_block, "After all range for body statements");

        // Pop the loop body scope
        context.scope_stack.pop();

        // Pop loop context now that body statements are done.
        context.loop_stack.pop();

        // NOTE: increment_block_id and exit_block_id were pre-allocated at the start
        // of this function to prevent block ID collisions with nested control flow.
        trace!(
            increment_block_id = ?increment_block_id,
            exit_block_id = ?exit_block_id,
            "Using pre-allocated increment and exit block IDs"
        );

        // Now set the header block's terminator with the correct exit_block_id
        if let Some(header_block) = context.function.blocks.get_mut(&header_block_id) {
            header_block.terminator = MirTerminator::Branch {
                condition: MirOperand::Value(condition_value_id),
                true_block: body_block_id,
                false_block: exit_block_id,
            };
        }

        // A body that falls through (its last block may be an `if`'s merge
        // block) closes the entry `mem_scope_push` and jumps to the
        // increment block; break and continue emitted their own pop and jump.
        if !self.current_block_terminated(context) {
            if has_iter_scope {
                self.emit_mem_scope_pop(context, location.clone());
            }
            self.set_block_terminator(
                context,
                MirTerminator::Jump {
                    target: increment_block_id,
                },
            );
        } else {
            trace!("Current block already has terminator, skipping jump to increment");
        }

        // Switch to increment block (already pre-allocated)
        self.current_block = Some(increment_block_id);

        // Increment: next = iterator + step; the addition wrapped when the
        // counter moved against the step's direction. Then iterator = next.
        // NOTE: Write the result to current_iterator_value_id
        // Since Phi nodes are NO-OPs in WASM, we must update the variable that
        // the condition check uses directly. Otherwise the loop counter never changes.
        let next_value_id = ValueId(context.function.next_value_id);
        let up_wrapped_id = ValueId(context.function.next_value_id + 1);
        let down_wrapped_id = ValueId(context.function.next_value_id + 2);
        context.function.next_value_id += 3;
        self.register_temp_local(
            context,
            next_value_id,
            counter_type.clone(),
            location.clone(),
        );
        for id in [up_wrapped_id, down_wrapped_id] {
            self.register_temp_local(context, id, MirType::I32, location.clone());
        }
        let binary =
            |dest: ValueId, op: MirBinaryOp, left: ValueId, right: ValueId| MirInstruction {
                dest: Some(dest),
                operation: MirOperation::BinaryOp {
                    op,
                    left: MirOperand::Value(left),
                    right: MirOperand::Value(right),
                },
                location: location.clone(),
            };
        for instruction in [
            binary(
                next_value_id,
                MirBinaryOp::Add,
                current_iterator_value_id,
                step_value_id,
            ),
            binary(
                up_wrapped_id,
                MirBinaryOp::Lt,
                next_value_id,
                current_iterator_value_id,
            ),
            binary(
                down_wrapped_id,
                MirBinaryOp::Gt,
                next_value_id,
                current_iterator_value_id,
            ),
            MirInstruction {
                dest: Some(wrapped_value_id),
                operation: MirOperation::Select {
                    condition: MirOperand::Value(is_negative_step_id),
                    true_value: MirOperand::Value(down_wrapped_id),
                    false_value: MirOperand::Value(up_wrapped_id),
                },
                location: location.clone(),
            },
            MirInstruction {
                dest: Some(current_iterator_value_id),
                operation: MirOperation::Copy {
                    source: MirOperand::Value(next_value_id),
                },
                location: location.clone(),
            },
        ] {
            self.add_instruction(context, instruction);
        }

        // Update Phi node with increment block predecessor
        // Note: Phi is NO-OP in WASM, but we update it for IR correctness
        if let Some(header_block) = context.function.blocks.get_mut(&header_block_id) {
            if let Some(phi_instr) = header_block.instructions.first_mut() {
                if let MirOperation::Phi { incoming } = &mut phi_instr.operation {
                    incoming.push((
                        increment_block_id,
                        MirOperand::Value(current_iterator_value_id),
                    ));
                }
            }
        }

        // Jump back to header
        self.set_block_terminator(
            context,
            MirTerminator::Jump {
                target: header_block_id,
            },
        );

        // Switch to exit block (already pre-allocated)
        trace!(exit_block_id = ?exit_block_id, "Setting current_block to exit_block");
        self.current_block = Some(exit_block_id);

        trace!(current_block = ?self.current_block, "Range for loop completed");
        Ok(())
    }

    /// Widen a range bound or step to the counter type (`integer` →
    /// `integer:64`); a value of that type is returned unchanged.
    fn widen_range_value(
        &mut self,
        context: &mut FunctionBuildContext,
        value_id: ValueId,
        counter_type: &MirType,
    ) -> ValueId {
        let Some(local) = context.function.locals.get(&value_id) else {
            return value_id;
        };
        if local.local_type == *counter_type || *counter_type != MirType::I64 {
            return value_id;
        }
        let location = local.location.clone();
        let widened = ValueId(context.function.next_value_id);
        context.function.next_value_id += 1;
        self.register_temp_local(context, widened, counter_type.clone(), location.clone());
        self.add_instruction(
            context,
            MirInstruction {
                dest: Some(widened),
                operation: MirOperation::Cast {
                    value: MirOperand::Value(value_id),
                    target_type: counter_type.clone(),
                },
                location,
            },
        );
        widened
    }
}
