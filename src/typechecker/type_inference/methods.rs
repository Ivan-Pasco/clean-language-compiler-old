//! Method calls: instance, static and namespace methods and their return
//! types.

use super::TypeInference;
use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::hir::named_args::{match_arguments, CallArgument, CalleeParameters};
use crate::resolver::{ResolvedHirExpression, SymbolId, SymbolKind};
use crate::typechecker::tast::{ConcreteType, TastExpression, TastExpressionKind, TastLiteral};

impl<'a> TypeInference<'a> {
    /// Methods every value answers regardless of its class declaration.
    pub(super) fn is_universal_method(method: &str) -> bool {
        matches!(method, "toString")
    }

    /// Names of every method declared by `class_id` or one of its ancestors.
    pub(super) fn class_method_names(&self, class_id: SymbolId) -> Vec<String> {
        use crate::resolver::symbol_table::SymbolKind;
        let mut names = Vec::new();
        let mut visited = std::collections::HashSet::new();
        let mut current = Some(class_id);
        while let Some(cid) = current {
            if !visited.insert(cid) {
                break;
            }
            current = None;
            if let Some(SymbolKind::Class {
                methods, parent, ..
            }) = self.symbol_table.get_symbol(cid).map(|s| &s.kind)
            {
                for method_id in methods {
                    if let Some(m) = self.symbol_table.get_symbol(*method_id) {
                        if !names.contains(&m.name) {
                            names.push(m.name.clone());
                        }
                    }
                }
                current = *parent;
            }
        }
        names
    }

    /// FUNC001 error for a method that `class_id`'s hierarchy does not declare,
    /// with a did-you-mean suggestion when a similarly named method exists.
    pub(super) fn unknown_class_method_error(
        &self,
        class_id: SymbolId,
        method: &str,
        location: &SourceLocation,
    ) -> CompilerError {
        let class_name = self
            .symbol_table
            .get_symbol(class_id)
            .map(|s| s.name.clone())
            .unwrap_or_else(|| "<unknown>".to_string());
        let candidates = self.class_method_names(class_id);
        let candidate_refs: Vec<&str> = candidates.iter().map(String::as_str).collect();
        let suggestions =
            crate::error::ErrorUtils::suggest_similar_names(method, &candidate_refs, 3);
        CompilerError::Type {
            context: Box::new(
                crate::error::ErrorContext::new(
                    format!("Method '{}' not found on class '{}'", method, class_name),
                    Some(format!(
                        "Declare `{method}` in the `functions:` block of `{class_name}` or one of its parent classes"
                    )),
                    Some(location.clone()),
                )
                .with_suggestions(suggestions)
                .with_error_code("SEM022"),
            ),
        }
    }

    /// Helper: infer a `MethodCall` (instance method call) expression.
    pub(super) fn infer_method_call_expression(
        &mut self,
        receiver: &ResolvedHirExpression,
        method: &str,
        method_symbol_id: &Option<SymbolId>,
        arguments: &[ResolvedHirExpression],
        argument_labels: &[Option<String>],
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        if method == crate::typechecker::tast::TYPE_TEST_METHOD {
            return self.infer_type_test_expression(receiver, arguments, location);
        }
        self.reject_untyped_empty_literal(receiver);
        let tast_receiver = self.infer_expression(receiver)?;
        self.note_migrate_type(location, &tast_receiver.expr_type);
        self.reject_optional_receiver(
            &tast_receiver.expr_type,
            &format!("calling its method '{}'", method),
            location,
        )?;

        let mut tast_arguments = Vec::new();
        for arg in arguments {
            tast_arguments.push(self.infer_expression(arg)?);
        }

        // The `bytes` type has exactly the operations of type-system.md
        // "The bytes type" (decision TYP-02), and a string becomes bytes
        // only through `toBytes()`.
        if tast_receiver.expr_type == ConcreteType::Bytes {
            return self.infer_bytes_method(tast_receiver, method, tast_arguments, location);
        }
        if tast_receiver.expr_type == ConcreteType::String && method == "toBytes" {
            self.expect_bytes_arguments("toBytes()", &tast_arguments, 0, location)?;
            return Ok(Self::bytes_call(
                crate::typechecker::tast::BYTES_OF_TEXT,
                vec![tast_receiver],
                ConcreteType::Bytes,
                location,
            ));
        }

        // SEM010: string.matches() argument must be a known pattern name literal
        // (semantic-rules.md §SEM010). The table is shared with the MIR builder.
        if method == "matches" && matches!(tast_receiver.expr_type, ConcreteType::String) {
            let message = match tast_arguments.first().map(|a| &a.kind) {
                Some(TastExpressionKind::Literal {
                    value: TastLiteral::String(pattern_name),
                }) => crate::typechecker::tast::string_match_pattern_id(pattern_name)
                    .is_none()
                    .then(|| crate::typechecker::tast::string_match_pattern_error(pattern_name)),
                Some(_) => {
                    Some("string.matches() takes the pattern name as a string literal".to_string())
                }
                None => Some(crate::typechecker::tast::string_match_pattern_error("")),
            };
            if let Some(message) = message {
                self.errors.push(CompilerError::Validation {
                    context: Box::new(
                        crate::error::ErrorContext::new(message, None, Some(location.clone()))
                            .with_error_code("SEM010"),
                    ),
                });
            }
        }

        let resolved_receiver_type = tast_receiver.expr_type.clone();

        // Use resolved type for method resolution
        let return_type = self.infer_method_return_type(method, &resolved_receiver_type)?;

        // NOTE: Resolve method symbol from receiver's class type or primitive type
        // The resolver sets method_symbol_id = None because it doesn't have type info
        // Now we have the receiver's type, so we can look up the method
        let resolved_method_symbol = method_symbol_id
            .or_else(|| {
                match &resolved_receiver_type {
                    ConcreteType::Class { symbol_id, .. } => {
                        if let Some(method_sym) =
                            self.symbol_table.lookup_class_method(*symbol_id, method)
                        {
                            tracing::debug!(
                                class_symbol = symbol_id.0,
                                method = %method,
                                method_symbol = method_sym.0,
                                "Resolved instance method symbol from class type"
                            );
                            Some(method_sym)
                        } else {
                            None
                        }
                    }
                    _ => {
                        // Not a class type - might be built-in method on primitive type
                        let type_name = Self::get_builtin_type_name(&resolved_receiver_type);
                        if let Some(type_name) = type_name {
                            let builtin_method_name = format!("{}.{}", type_name, method);
                            if let Some(method_sym) =
                                self.symbol_table.lookup_symbol(&builtin_method_name)
                            {
                                tracing::debug!(
                                    type_name = %type_name,
                                    method = %method,
                                    builtin_name = %builtin_method_name,
                                    method_symbol = method_sym.0,
                                    "Resolved built-in method symbol from primitive type"
                                );
                                Some(method_sym)
                            } else {
                                // NOTE: Built-in methods like integer.toString, boolean.toString, etc.
                                // are not registered in the symbol table - they're resolved at codegen time
                                // via the function_map. Using SymbolId(0) is expected for these methods.
                                tracing::debug!(
                                    type_name = %type_name,
                                    method = %method,
                                    builtin_name = %builtin_method_name,
                                    "Built-in method resolved at codegen time - using SymbolId(0)"
                                );
                                None
                            }
                        } else {
                            // Complex type without built-in methods
                            None
                        }
                    }
                }
            })
            .unwrap_or(crate::resolver::symbol_table::SymbolId(0)); // SymbolId(0) for built-in methods

        // Capability-typed receivers dispatch dynamically. The MIR builder
        // emits `MirOperation::CallCapability` for these, which codegen
        // lowers to a runtime class-id switch. No compile-time error needed.

        // FUNC001: a method called on a class instance must be declared by the
        // class or one of its ancestors. Without this check the call compiled
        // against the SymbolId(0) placeholder and dispatched to an unrelated
        // function at runtime.
        if method_symbol_id.is_none() && resolved_method_symbol.0 == 0 {
            if let ConcreteType::Class { symbol_id, .. } = &resolved_receiver_type {
                if !Self::is_universal_method(method) {
                    let error = self.unknown_class_method_error(*symbol_id, method, location);
                    self.errors.push(error);
                }
            }
        }

        if !argument_labels.is_empty() {
            tast_arguments = self.match_named_method_arguments(
                &resolved_receiver_type,
                resolved_method_symbol,
                method,
                tast_arguments,
                argument_labels,
                location,
            )?;
        }

        self.check_one_name_method(
            &resolved_receiver_type,
            method,
            tast_arguments.len(),
            location,
        );
        self.check_list_next(&tast_receiver, method, &tast_arguments, location);
        self.check_builtin_method_call(
            &resolved_receiver_type,
            method,
            &mut tast_arguments,
            location,
        );
        self.fit_element_arguments(&tast_receiver, method, &mut tast_arguments);
        if matches!(method, "add" | "push" | "insert") {
            self.check_capability_list_write(&tast_receiver, &format!("`{method}`"), location);
        }
        if matches!(resolved_receiver_type, ConcreteType::Any) {
            self.check_any_method_call(method, tast_arguments.len(), location);
        }

        // FUNC002 / SEM001: a class method's arguments must match its parameters.
        if matches!(resolved_receiver_type, ConcreteType::Class { .. })
            && matches!(
                self.symbol_table
                    .get_symbol(resolved_method_symbol)
                    .map(|s| &s.kind),
                Some(SymbolKind::Method { .. })
            )
        {
            self.check_call_arguments(
                resolved_method_symbol,
                method,
                &mut tast_arguments,
                location,
            );
            self.append_default_arguments(resolved_method_symbol, &mut tast_arguments);
        }

        // SEM005: Private method access check.
        if resolved_method_symbol.0 != 0 {
            self.check_private_member_access(
                resolved_method_symbol,
                method,
                Some(&resolved_receiver_type),
                location,
            );
        }

        Ok((
            TastExpressionKind::MethodCall {
                receiver: Box::new(tast_receiver),
                method_name: method.to_string(),
                method_symbol: resolved_method_symbol,
                arguments: tast_arguments,
                type_args: Vec::new(),
            },
            return_type,
            location.clone(),
        ))
    }

    /// Put the arguments of a method call written with named arguments into
    /// the parameter order of the receiver's own method (FUNC008-FUNC011). A
    /// parameter the call leaves out in the middle takes its typed default;
    /// trailing ones are appended by `append_default_arguments`.
    pub(super) fn match_named_method_arguments(
        &self,
        receiver_type: &ConcreteType,
        method_symbol: SymbolId,
        method: &str,
        arguments: Vec<TastExpression>,
        labels: &[Option<String>],
        location: &SourceLocation,
    ) -> Result<Vec<TastExpression>, CompilerError> {
        let is_class_method = matches!(receiver_type, ConcreteType::Class { .. })
            && matches!(
                self.symbol_table.get_symbol(method_symbol).map(|s| &s.kind),
                Some(SymbolKind::Method { .. })
            );
        let names = self
            .param_names
            .get(&method_symbol)
            .filter(|_| is_class_method);
        let Some(names) = names else {
            return Err(CompilerError::semantic_error_with_code(
                format!(
                    "named arguments are not supported for built-in method `.{}()`; \
                     only user-defined methods with known parameter lists support named \
                     arguments",
                    method
                ),
                Some("Remove the named argument labels".to_string()),
                Some(location.clone()),
                "FUNC008",
            ));
        };
        let defaults = self.param_defaults.get(&method_symbol);
        let has_default: Vec<bool> = (0..names.len())
            .map(|i| defaults.and_then(|d| d.get(i)).is_some_and(Option::is_some))
            .collect();
        let call_arguments: Vec<CallArgument<'_>> = arguments
            .iter()
            .enumerate()
            .map(|(i, argument)| CallArgument {
                label: labels.get(i).and_then(|l| l.as_deref()),
                location: &argument.location,
            })
            .collect();
        let slots = match_arguments(
            method,
            &CalleeParameters {
                names,
                has_default: &has_default,
            },
            &call_arguments,
            location,
        )?;
        let used = slots.iter().rposition(Option::is_some).map_or(0, |i| i + 1);
        let mut arguments: Vec<Option<TastExpression>> = arguments.into_iter().map(Some).collect();
        let mut ordered = Vec::with_capacity(used);
        for (i, slot) in slots.iter().take(used).enumerate() {
            let value = match slot {
                Some(arg_index) => arguments[*arg_index].take(),
                None => self.parameter_default(method_symbol, i),
            };
            ordered.push(value.ok_or_else(|| {
                CompilerError::semantic_error_with_code(
                    format!(
                        "parameter `{}` (position {}) is not covered in call to `{}`",
                        names[i], i, method
                    ),
                    None,
                    Some(location.clone()),
                    "FUNC011",
                )
            })?);
        }
        Ok(ordered)
    }

    /// Helper: infer a `StaticMethodCall` expression.
    pub(super) fn infer_static_method_call_expression(
        &mut self,
        namespace: &[String],
        class_name: &str,
        method: &str,
        method_symbol_id: &SymbolId,
        arguments: &[ResolvedHirExpression],
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        tracing::debug!(
            "DEBUG STATIC METHOD CALL: class_name='{}', method='{}', method_symbol_id=SymbolId({})",
            class_name,
            method,
            method_symbol_id.0
        );

        let mut tast_arguments = Vec::new();
        for arg in arguments {
            tast_arguments.push(self.infer_expression(arg)?);
        }

        // `ClassName.fromData(value)`: every class converts a whole `any`
        // object into an instance (type-system.md "Whole objects:
        // `fromData`", TYP-18 / CLS-10), unless it declares its own
        // `fromData`.
        if namespace.is_empty() && method == "fromData" {
            let class_id = self.symbol_table.lookup_symbol(class_name).filter(|id| {
                matches!(
                    self.symbol_table.get_symbol(*id).map(|s| &s.kind),
                    Some(SymbolKind::Class { .. })
                )
            });
            if let Some(class_id) = class_id.filter(|id| {
                self.symbol_table
                    .lookup_class_method(*id, "fromData")
                    .is_none()
            }) {
                if tast_arguments.len() != 1 {
                    return Err(CompilerError::semantic_error_with_code(
                        format!(
                            "{}.fromData takes one value, got {} arguments",
                            class_name,
                            tast_arguments.len()
                        ),
                        Some(format!("Write `{}.fromData(value)`", class_name)),
                        Some(location.clone()),
                        "FUNC002",
                    ));
                }
                return Ok((
                    TastExpressionKind::StaticMethodCall {
                        class_name: class_name.to_string(),
                        method_name: method.to_string(),
                        method_symbol: SymbolId(0),
                        arguments: tast_arguments,
                        type_args: Vec::new(),
                    },
                    ConcreteType::Class {
                        symbol_id: class_id,
                        type_args: Vec::new(),
                    },
                    location.clone(),
                ));
            }
        }

        // Handle namespace.class.method() calls
        let full_class_name = if !namespace.is_empty() {
            format!("{}.{}", namespace.join("."), class_name)
        } else {
            class_name.to_string()
        };

        tracing::debug!(
            "DEBUG TypeChecker: Calling infer_static_method_return_type for {}.{} with {} args",
            full_class_name,
            method,
            tast_arguments.len()
        );
        let return_type = self.infer_static_method_return_type(
            &full_class_name,
            method,
            &tast_arguments,
            location,
        )?;

        // Emit argument-vs-parameter type constraints for user-defined static
        // methods so the constraint solver can reject non-conforming classes
        // when a parameter is capability-typed (SEM011) and enforce ordinary
        // type equality on all other parameters. Without this, invalid calls
        // like `Registry.save(NonPersist())` compiled and only trapped at
        // codegen with "no class conforms to capability" — see fingerprint
        // #838c14541ba7 (0.33.86).
        // The resolver leaves the method unbound (SymbolId(0)) when the class
        // is declared after the caller; find it by class and name.
        let checked_method_symbol = if method_symbol_id.0 != 0 {
            Some(*method_symbol_id)
        } else {
            self.symbol_table
                .lookup_symbol(&full_class_name)
                .filter(|id| {
                    matches!(
                        self.symbol_table.get_symbol(*id).map(|s| &s.kind),
                        Some(SymbolKind::Class { .. })
                    )
                })
                .and_then(|class_id| self.symbol_table.lookup_class_method(class_id, method))
        };
        if full_class_name == "list" {
            self.check_list_namespace_arguments(method, &mut tast_arguments, location);
        }

        // FUNC002 / SEM001: the arguments must match the method's parameters;
        // left-out trailing parameters take their defaults.
        if let Some(method_symbol) = checked_method_symbol.filter(|id| {
            matches!(
                self.symbol_table.get_symbol(*id).map(|s| &s.kind),
                Some(SymbolKind::Method { .. })
            )
        }) {
            self.check_call_arguments(method_symbol, method, &mut tast_arguments, location);
            self.append_default_arguments(method_symbol, &mut tast_arguments);
            // SEM005: `Class.method()` reaches a private method only inside `Class`.
            self.check_private_member_access(method_symbol, method, None, location);
        }

        // NOTE: Use SymbolId(0) for built-in namespace methods
        // (string.*, math.*, list.*, etc.) so MIR builder creates NamedFunction operands
        // For user-defined static methods, keep the actual method_symbol_id
        let is_builtin_namespace = Self::is_builtin_namespace(&full_class_name);

        tracing::debug!(
            "DEBUG TYPE INF STATIC: full_class_name='{}', method='{}', is_builtin={}, method_symbol_id=SymbolId({})",
            full_class_name,
            method,
            is_builtin_namespace,
            method_symbol_id.0
        );

        let resolved_method_symbol = if is_builtin_namespace {
            tracing::trace!(
                "DEBUG TYPE INF STATIC: Setting SymbolId(0) for namespace method {}.{}",
                full_class_name,
                method
            );
            crate::resolver::symbol_table::SymbolId(0) // Force NamedFunction in MIR
        } else {
            tracing::debug!(
                "DEBUG TYPE INF STATIC: Keeping SymbolId({}) for user-defined static method",
                method_symbol_id.0
            );
            *method_symbol_id // Use actual symbol for user-defined static methods
        };

        Ok((
            TastExpressionKind::StaticMethodCall {
                class_name: full_class_name,
                method_name: method.to_string(),
                method_symbol: resolved_method_symbol,
                arguments: tast_arguments,
                type_args: Vec::new(),
            },
            return_type,
            location.clone(),
        ))
    }

    /// Infer return type of method call
    pub(super) fn infer_method_return_type(
        &self,
        method_name: &str,
        receiver_type: &ConcreteType,
    ) -> Result<ConcreteType, CompilerError> {
        if let Some(signature) = Self::builtin_method_signature(receiver_type, method_name) {
            return Ok(signature.return_type);
        }
        match (receiver_type, method_name) {
            // `any` converts to text (type-system.md §9).
            (ConcreteType::Any, "toString") => Ok(ConcreteType::String),
            // The length of the array, object or string the `any` holds,
            // and a member or element, as an `any` (type-system.md §9).
            (ConcreteType::Any, "length" | "get") => Ok(ConcreteType::Any),
            // The explicit conversions give their output type
            // (type-system.md §7).
            (ConcreteType::Any, "toInteger") => Ok(ConcreteType::INTEGER),
            (ConcreteType::Any, "toNumber") => Ok(ConcreteType::Number),
            (ConcreteType::Any, "toBoolean") => Ok(ConcreteType::Boolean),
            (ConcreteType::Any, "isDefined" | "isNotDefined" | "isEmpty" | "isNotEmpty") => {
                Ok(ConcreteType::Boolean)
            }
            // The type tag as text and the conversions out of `any`
            // (type-system.md "The `any` type", TYP-14 / TYP-17).
            (ConcreteType::Any, "typeName") => Ok(ConcreteType::String),
            (ConcreteType::Any, "asInteger") => Ok(ConcreteType::INTEGER),
            (ConcreteType::Any, "asNumber") => Ok(ConcreteType::Number),
            (ConcreteType::Any, "asString") => Ok(ConcreteType::String),
            (ConcreteType::Any, "asBytes") => Ok(ConcreteType::Bytes),
            (ConcreteType::Any, "asBoolean") => Ok(ConcreteType::Boolean),
            (ConcreteType::Any, "asList") => Ok(ConcreteType::Array(Box::new(ConcreteType::Any))),
            (ConcreteType::Any, "asPairs") => Ok(ConcreteType::Pairs(
                Box::new(ConcreteType::String),
                Box::new(ConcreteType::Any),
            )),

            // Capability-typed receiver (`Draw thing; thing.draw()`).
            // Method resolution goes through the capability's method contract,
            // not any concrete class — dispatch is dynamic and codegen will
            // vtable-lookup the actual implementation at runtime.
            // See Clean Language Specification §Capabilities.
            (ConcreteType::Interface { symbol_id, .. }, _) => {
                if let Some(cap_sym) = self.symbol_table.get_symbol(*symbol_id) {
                    if let crate::resolver::symbol_table::SymbolKind::Capability { methods } =
                        &cap_sym.kind
                    {
                        if let Some(m) = methods.iter().find(|m| m.name == method_name) {
                            // HirType::Void → ConcreteType::Undefined so the
                            // auto-return path in MIR treats void-method calls
                            // as truly void (no local push before return);
                            // hir_type_to_concrete maps Void to Null, which
                            // triggers a spurious implicit-return-value branch.
                            let ret = match &m.return_type {
                                crate::hir::HirType::Void => ConcreteType::Undefined,
                                other => self.hir_type_to_concrete(other),
                            };
                            return Ok(ret);
                        }
                        // Named method is not part of this capability's contract.
                        return Err(CompilerError::type_error(
                            format!(
                                "Capability '{}' has no method '{}'",
                                cap_sym.name, method_name
                            ),
                            None,
                            None,
                        ));
                    }
                }
                Ok(ConcreteType::Unknown)
            }

            // Class instance methods - look up in symbol table
            (ConcreteType::Class { symbol_id, .. }, _) => {
                // Look up the method in the class's symbol table
                if let Some(method_symbol) = self
                    .symbol_table
                    .lookup_class_method(*symbol_id, method_name)
                {
                    // Get the method info from the symbol table
                    if let Some(symbol) = self.symbol_table.get_symbol(method_symbol) {
                        if let crate::resolver::symbol_table::SymbolKind::Method {
                            return_type,
                            ..
                        } = &symbol.kind
                        {
                            // Convert HirType to ConcreteType
                            let concrete_type = self.hir_type_to_concrete(return_type);
                            tracing::debug!(
                                class_symbol = symbol_id.0,
                                method_name = %method_name,
                                method_symbol = method_symbol.0,
                                return_type = ?concrete_type,
                                "Resolved class method return type from symbol table"
                            );
                            return Ok(concrete_type);
                        }
                    }
                }

                // Method not found: infer_method_call_expression reports FUNC001
                tracing::debug!(
                    class_symbol = symbol_id.0,
                    method_name = %method_name,
                    "Method not found in class or invalid method info - returning Unknown"
                );
                Ok(ConcreteType::Unknown)
            }

            // For unknown method/type combinations, return Unknown
            _ => Ok(ConcreteType::Unknown),
        }
    }

    /// Infer return type for static method calls
    pub(super) fn infer_static_method_return_type(
        &self,
        class_name: &str,
        method_name: &str,
        arguments: &[TastExpression],
        location: &SourceLocation,
    ) -> Result<ConcreteType, CompilerError> {
        // Helper to validate argument count
        let validate_arg_count =
            |expected: usize, actual: usize, method_full_name: &str| -> Result<(), CompilerError> {
                tracing::trace!(
                    "DEBUG validate_arg_count: {} expects {}, got {}",
                    method_full_name,
                    expected,
                    actual
                );
                if actual != expected {
                    tracing::debug!("DEBUG: ARGUMENT COUNT MISMATCH - RETURNING ERROR!");
                    let error = CompilerError::semantic_error_with_code(
                        format!(
                            "{}() expects {} argument(s), but {} were provided",
                            method_full_name, expected, actual
                        ),
                        Some(format!("Provide exactly {} argument(s)", expected)),
                        Some(location.clone()),
                        "FUNC002",
                    );
                    tracing::debug!("DEBUG: Created error: {:?}", error);
                    return Err(error);
                }
                Ok(())
            };

        // Implement basic built-in static method type inference with argument validation
        let arg_count = arguments.len();
        let full_method_name = format!("{}.{}", class_name, method_name);
        tracing::trace!(
            "DEBUG infer_static_method_return_type: class_name={}, method_name={}, arg_count={}",
            class_name,
            method_name,
            arg_count
        );

        match (class_name, method_name) {
            // Math static methods (lowercase to match actual namespace usage)
            // abs is numeric-polymorphic: integer in → integer out, number in → number out.
            ("math", "abs") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                let arg_type = arguments.first().map(|a| &a.expr_type);
                Ok(match arg_type {
                    Some(ConcreteType::Integer) => ConcreteType::Integer,
                    Some(t) if t.is_integer64() => ConcreteType::INTEGER,
                    _ => ConcreteType::Number,
                })
            }
            ("math", "floor") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::Integer)
            }
            ("math", "ceil") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::Integer)
            }
            ("math", "round") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::Integer)
            }
            ("math", "sqrt") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::Number)
            }
            ("math", "pow") => {
                validate_arg_count(2, arg_count, &full_method_name)?;
                Ok(ConcreteType::Number)
            }
            ("math", "sin") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::Number)
            }
            ("math", "cos") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::Number)
            }
            ("math", "tan") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::Number)
            }
            ("math", "max") => {
                validate_arg_count(2, arg_count, &full_method_name)?;
                let both_int = arguments
                    .iter()
                    .all(|a| matches!(a.expr_type, ConcreteType::Integer));
                let both_integer = arguments.iter().all(|a| a.expr_type.is_signed_integer());
                Ok(if both_int {
                    ConcreteType::Integer
                } else if both_integer {
                    ConcreteType::INTEGER
                } else {
                    ConcreteType::Number
                })
            }
            ("math", "min") => {
                validate_arg_count(2, arg_count, &full_method_name)?;
                let both_int = arguments
                    .iter()
                    .all(|a| matches!(a.expr_type, ConcreteType::Integer));
                let both_integer = arguments.iter().all(|a| a.expr_type.is_signed_integer());
                Ok(if both_int {
                    ConcreteType::Integer
                } else if both_integer {
                    ConcreteType::INTEGER
                } else {
                    ConcreteType::Number
                })
            }

            // String static methods
            ("String", "fromCharCode") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::String)
            }
            ("String", "isEmpty") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::Boolean)
            }

            // Number static methods
            ("Number", "parse") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::Number)
            }
            ("Number", "toString") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::String)
            }

            // The `list.` namespace functions (stdlib-reference.md §5).
            ("list", "fill") => {
                validate_arg_count(2, arg_count, &full_method_name)?;
                // Returns list<T> - creates a new list
                // list.fill(integer, T) -> list<T>
                if arguments.len() >= 2 {
                    Ok(ConcreteType::Array(Box::new(
                        arguments[1].expr_type.clone(),
                    )))
                } else {
                    Ok(ConcreteType::Unknown)
                }
            }
            ("list", "range") => {
                validate_arg_count(2, arg_count, &full_method_name)?;
                // Returns list<integer> - creates a new list with integer range
                // list.range(integer, integer) -> list<integer>
                Ok(ConcreteType::Array(Box::new(ConcreteType::Integer)))
            }
            ("list", "concat") => {
                validate_arg_count(2, arg_count, &full_method_name)?;
                // Returns list<T> - a new list containing elements from both lists
                // list.concat(list<T>, list<T>) -> list<T>
                if !arguments.is_empty() {
                    Ok(arguments[0].expr_type.clone())
                } else {
                    Ok(ConcreteType::Unknown)
                }
            }
            ("list", "join") => {
                validate_arg_count(2, arg_count, &full_method_name)?;
                // Returns string - joined elements
                // list.join(list<T>, string) -> string
                Ok(ConcreteType::String)
            }

            // Input static methods
            // input.integer(prompt) -> integer (64-bit, decision 2.9: the
            // host returns i64; `ConcreteType::Integer` is the 32-bit form)
            // input.text(prompt) -> string: the text input (decision 1.9).
            // Every input call takes a prompt (STD-36).
            ("input", "text") | ("input", "string") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::String)
            }
            ("input", "integer") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::INTEGER)
            }
            ("input", "float") | ("input", "number") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::Number)
            }
            ("input", "yesNo") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::Boolean)
            }
            // input.range(prompt, min, max) -> integer (64-bit, decision 2.9)
            ("input", "range") => {
                validate_arg_count(3, arg_count, &full_method_name)?;
                Ok(ConcreteType::INTEGER)
            }

            // JSON static methods
            ("json", "textToData") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                // Returns Any - parsed JSON value
                // json.textToData(string) -> any
                Ok(ConcreteType::Any)
            }
            ("json", "tryTextToData") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                // Returns Any - parsed JSON value or null on error
                // json.tryTextToData(string) -> any
                Ok(ConcreteType::Any)
            }
            ("json", "dataToText") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                // Returns string - JSON text representation
                // json.dataToText(any) -> string
                Ok(ConcreteType::String)
            }
            ("json", "prettyDataToText") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                // Returns string - formatted JSON text representation
                // json.prettyDataToText(any) -> string
                Ok(ConcreteType::String)
            }
            ("json", "encode") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::String)
            }
            ("json", "decode") => {
                validate_arg_count(1, arg_count, &full_method_name)?;
                Ok(ConcreteType::Any)
            }
            ("json", "get") => {
                validate_arg_count(2, arg_count, &full_method_name)?;
                Ok(ConcreteType::Any)
            }

            // User-defined classes: look up the method's declared return type
            // from the symbol table. Without this, every `ClassName.method(...)`
            // call on a user-defined class reported `Unknown` as its result
            // type, which the codegen then treated as a boxed `any` value —
            // dereferencing the actual i32 result as a pointer and reading
            // garbage memory. See CODEGEN_STACK_REMAINING (fp df5b8c9b1021).
            _ => {
                let class_symbol_id = self.symbol_table.lookup_symbol(class_name).filter(|id| {
                    matches!(
                        self.symbol_table.get_symbol(*id).map(|s| &s.kind),
                        Some(SymbolKind::Class { .. })
                    )
                });
                if let Some(class_symbol_id) = class_symbol_id {
                    if let Some(method_symbol_id) = self
                        .symbol_table
                        .lookup_class_method(class_symbol_id, method_name)
                    {
                        if let Some(method_symbol) = self.symbol_table.get_symbol(method_symbol_id)
                        {
                            if let SymbolKind::Method { return_type, .. } = &method_symbol.kind {
                                return Ok(self.hir_type_to_concrete(return_type));
                            }
                        }
                    }
                    // Every class has `toString()` without declaring it,
                    // and it always needs an object (CLASS009).
                    if Self::is_universal_method(method_name) {
                        return Err(crate::typechecker::instance_calls::needs_an_object(
                            class_name,
                            method_name,
                            location,
                        ));
                    }
                    return Err(self.unknown_class_method_error(
                        class_symbol_id,
                        method_name,
                        location,
                    ));
                }
                // A dotted plugin language function (`auth.csrf.generate`) is
                // registered under its full name; use its declared return type.
                if let Some(function_symbol) = self
                    .symbol_table
                    .lookup_symbol(&full_method_name)
                    .and_then(|id| self.symbol_table.get_symbol(id))
                {
                    if let SymbolKind::Function { return_type, .. } = &function_symbol.kind {
                        return Ok(match return_type {
                            Some(t) => self.hir_type_to_concrete(t),
                            None => ConcreteType::Null,
                        });
                    }
                }
                // `string.f(text, args…)` is the namespace form of the method
                // call `text.f(args…)` and has the same result type. Without
                // this, a `string.` function missing from the symbol table
                // (e.g. `string.size`) typed as unknown and its integer
                // result was unboxed as if it were an `any` pointer.
                if class_name == "string" {
                    let method = arguments.first().and_then(|receiver| {
                        Self::builtin_method_signature(&receiver.expr_type, method_name)
                    });
                    return match method {
                        Some(method) => {
                            validate_arg_count(
                                arg_count.clamp(method.required + 1, method.params.len() + 1),
                                arg_count,
                                &full_method_name,
                            )?;
                            Ok(method.return_type)
                        }
                        None => Err(CompilerError::semantic_error_with_code(
                            format!("Function '{}' not found", full_method_name),
                            Some(
                                "See the `string.` functions in the standard library reference"
                                    .to_string(),
                            ),
                            Some(location.clone()),
                            "FUNC001",
                        )),
                    };
                }
                // The `json.` namespace has exactly the functions above
                // (stdlib-reference.md §8), `math.` / `list.` the ones above
                // and in the symbol table, and `validator.` none (its
                // functions were removed, VAL-05). `file.`, `http.` and `crypto.` have the
                // functions in the symbol table (the built-ins and the ones
                // the loaded plugins declare); `http.` and `input.`
                // additionally have the functions the code generator
                // provides by name. A name in none of those has no
                // implementation anywhere.
                if let Some(error) = self
                    .symbol_table
                    .unemitted_helper_error(&full_method_name, location)
                {
                    return Err(error);
                }
                let is_codegen_function = match class_name {
                    "input" => matches!(
                        method_name,
                        "text" | "string" | "integer" | "float" | "number" | "yesNo" | "range"
                    ),
                    "http" => crate::stdlib::http_class::HTTP_CLIENT_CODEGEN_FUNCTIONS
                        .contains(&method_name),
                    _ => false,
                };
                if !is_codegen_function
                    && matches!(
                        class_name,
                        "json"
                            | "math"
                            | "list"
                            | "validator"
                            | "file"
                            | "http"
                            | "crypto"
                            | "input"
                            // The request and response namespaces have only
                            // the functions the server plugin declares
                            // (`req.param`, `res.redirect`, ...).
                            | "req"
                            | "res"
                    )
                {
                    let help = if class_name == "validator" {
                        "The validator.* functions were removed (decision VAL-05): declare a \
                         `validator Name:` block and call `Name.check(input)`"
                            .to_string()
                    } else if matches!(class_name, "req" | "res") {
                        format!(
                            "See the `{}.` functions the frame.server plugin declares",
                            class_name
                        )
                    } else {
                        format!(
                            "See the `{}.` functions in the standard library reference",
                            class_name
                        )
                    };
                    return Err(CompilerError::semantic_error_with_code(
                        format!("Function '{}' not found", full_method_name),
                        Some(help),
                        Some(location.clone()),
                        "FUNC001",
                    ));
                }
                // Any other namespace (`time.`, `auth.`, `ui.`, `api.`, ...)
                // has the functions the built-ins and the loaded plugins
                // declare: a name none of them declares has no
                // implementation, so it is FUNC001 here instead of a
                // code-generation failure (issue #121).
                let listed_builtin = crate::resolver::symbol_table::BUILTIN_NAMESPACES
                    .iter()
                    .any(|(_, functions)| functions.contains(&full_method_name.as_str()));
                if !is_codegen_function && !listed_builtin {
                    let prefix = format!("{}.", class_name);
                    let namespace_known = self
                        .symbol_table
                        .accessible_symbols()
                        .into_iter()
                        .filter_map(|id| self.symbol_table.get_symbol(id))
                        .any(|symbol| symbol.name.starts_with(&prefix));
                    let help = if namespace_known {
                        format!(
                            "The `{}.` namespace has no function '{}'; see the functions \
                             the standard library and the loaded plugins declare",
                            class_name, method_name
                        )
                    } else {
                        format!(
                            "No built-in and no library in `libraries:` provides the `{}.` \
                             namespace; add the library that declares it",
                            class_name
                        )
                    };
                    return Err(CompilerError::semantic_error_with_code(
                        format!("Function '{}' not found", full_method_name),
                        Some(help),
                        Some(location.clone()),
                        "FUNC001",
                    ));
                }
                Ok(ConcreteType::Unknown)
            }
        }
    }
}
