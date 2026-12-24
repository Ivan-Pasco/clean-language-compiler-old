//! Calls of functions: the callee's return type and the argument checks.

use super::TypeInference;
use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::resolver::{ResolvedHirExpression, SymbolId, SymbolKind};
use crate::typechecker::tast::{AssignRole, ConcreteType, TastExpression, TastExpressionKind};

impl<'a> TypeInference<'a> {
    /// Helper: infer a `Call` (free function call) expression.
    pub(super) fn infer_call_expression(
        &mut self,
        function: &str,
        function_symbol_id: &SymbolId,
        arguments: &[ResolvedHirExpression],
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        let mut tast_arguments = Vec::new();
        for arg in arguments {
            tast_arguments.push(self.infer_expression(arg)?);
        }

        let is_builtin =
            function_symbol_id.0 == 0 || self.symbol_table.is_builtin(*function_symbol_id);
        if is_builtin {
            self.check_one_name_function(function, location);
            if function == "json.get" {
                self.check_json_get(&tast_arguments, location);
            }
        }
        if let Some(list_fn) = function.strip_prefix("list.").filter(|_| is_builtin) {
            if !matches!(list_fn, "concat" | "range" | "fill" | "join") {
                return Err(Self::list_namespace_error(list_fn, location));
            }
        }
        if let Some(list_fn) = function
            .strip_prefix("list.")
            .or_else(|| function.strip_prefix("list_"))
            .filter(|_| is_builtin)
        {
            self.check_list_namespace_arguments(list_fn, &mut tast_arguments, location);
        }

        // Get the function type and add parameter type constraints.
        // Skip constraint check for namespace symbols — these resolve by name
        // in infer_function_return_type, not by symbol type. A plugin
        // language name backed by an emitted helper (`auth.login`) has the
        // helper's parameter types: its arguments are fitted to them like a
        // user function's (an inline `{...}` claims literal is a
        // `pairs<string, string>`, decision AUT-24).
        // A generic function (FUN-03): the call goes to the instance for
        // the argument types.
        let generic_call =
            self.resolve_generic_call(*function_symbol_id, &tast_arguments, location);
        let function_type = if let Some(call) = &generic_call {
            Some(call.function_type.clone())
        } else {
            self.type_env.get(function_symbol_id).cloned()
        };
        let function_type = function_type.or_else(|| {
            let id = self.symbol_table.lookup_symbol(function)?;
            let symbol = self.symbol_table.get_symbol(id)?;
            if symbol.location.file != "<plugin-language-helper>" {
                return None;
            }
            match &symbol.kind {
                SymbolKind::Function {
                    parameters,
                    return_type,
                } => Some(ConcreteType::Function {
                    parameters: parameters
                        .iter()
                        .map(|t| self.hir_type_to_concrete(t))
                        .collect(),
                    return_type: Box::new(
                        return_type
                            .as_ref()
                            .map(|t| self.hir_type_to_concrete(t))
                            .unwrap_or(ConcreteType::Null),
                    ),
                    is_background: false,
                }),
                _ => None,
            }
        });
        if let Some(function_type) = function_type {
            if matches!(function_type, ConcreteType::Namespace) {
                return Err(CompilerError::type_error(
                    format!(
                        "'{}' is a namespace, not a function — use '{}.function_name()' syntax",
                        function, function
                    ),
                    None,
                    Some(location.clone()),
                ));
            }
            let _constraint_check = self.infer_function_call(
                &function_type,
                &mut tast_arguments,
                *function_symbol_id,
                location,
            )?;
        }

        // SEM005: a private function or method is called only from its owner.
        if function_symbol_id.0 != 0 && !is_builtin {
            self.check_private_member_access(*function_symbol_id, function, None, location);
        }

        // Look up function type and determine return type
        let return_type = match &generic_call {
            Some(call) => call.return_type.clone(),
            None => self.infer_function_return_type(
                *function_symbol_id,
                function,
                &tast_arguments,
                location,
            )?,
        };

        // Use SymbolId(0) for namespace functions (string.*, math.*, req.*, etc.)
        // This ensures MIR builder creates NamedFunction operands for proper symbol resolution
        // Any dotted function name is a namespace function (no hardcoded list needed)
        let is_namespace_function = function.contains('.');

        let resolved_symbol_id = if is_namespace_function {
            tracing::trace!(
                "DEBUG CALL: Using SymbolId(0) for namespace function '{}'",
                function
            );
            crate::resolver::symbol_table::SymbolId(0)
        } else {
            *function_symbol_id
        };
        let (resolved_symbol_id, called_name) = match generic_call {
            Some(call) => (call.symbol_id, call.name),
            None => (resolved_symbol_id, function.to_string()),
        };

        Ok((
            TastExpressionKind::FunctionCall {
                function: Box::new(TastExpression {
                    kind: TastExpressionKind::Variable {
                        symbol_id: resolved_symbol_id,
                        name: called_name,
                    },
                    expr_type: ConcreteType::Function {
                        parameters: tast_arguments.iter().map(|a| a.expr_type.clone()).collect(),
                        return_type: Box::new(return_type.clone()),
                        is_background: false,
                    },
                    location: location.clone(),
                }),
                arguments: tast_arguments,
                type_args: Vec::new(),
            },
            return_type,
            location.clone(),
        ))
    }

    /// Infer return type of function call
    pub(super) fn infer_function_call(
        &mut self,
        function_type: &ConcreteType,
        arguments: &mut [TastExpression],
        function_symbol_id: SymbolId,
        location: &SourceLocation,
    ) -> Result<ConcreteType, CompilerError> {
        // Check if this is a generic list function that should skip type checking
        // These functions accept lists of any element type, so we can't validate
        // parameter types with the fixed type signatures we registered
        let is_generic_list_fn =
            if let Some(symbol) = self.symbol_table.get_symbol(function_symbol_id) {
                matches!(
                    symbol.name.as_str(),
                    "list.fill" | "list.concat" | "list.join" | "list.range"
                )
            } else {
                false
            };

        // Check if this is a variadic print function that accepts any number of arguments
        let is_variadic_print_fn =
            if let Some(symbol) = self.symbol_table.get_symbol(function_symbol_id) {
                matches!(symbol.name.as_str(), "print" | "println" | "printl")
            } else {
                false
            };

        match function_type {
            ConcreteType::Function {
                parameters,
                return_type,
                ..
            } => {
                let declared_count = parameters.len();
                // `http.get/post/put/patch/delete` take an optional last
                // `headers` argument (stdlib core.md, decision 3.7).
                let with_headers;
                let parameters = if self
                    .symbol_table
                    .get_symbol(function_symbol_id)
                    .is_some_and(|s| Self::is_http_verb(&s.name))
                {
                    with_headers = parameters
                        .iter()
                        .cloned()
                        .chain(std::iter::once(ConcreteType::Pairs(
                            Box::new(ConcreteType::String),
                            Box::new(ConcreteType::String),
                        )))
                        .collect::<Vec<_>>();
                    &with_headers
                } else {
                    parameters
                };
                // Check if function has default parameters
                let required_count = self
                    .required_param_counts
                    .get(&function_symbol_id)
                    .copied()
                    .unwrap_or(declared_count);

                // Validate argument count against required parameters (not total parameters)
                let called = self
                    .symbol_table
                    .get_symbol(function_symbol_id)
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                if arguments.len() < required_count {
                    let expected = if required_count == parameters.len() {
                        required_count.to_string()
                    } else {
                        format!("at least {}", required_count)
                    };
                    return Err(CompilerError::semantic_error_with_code(
                        format!(
                            "{}() expects {} argument(s), but {} were provided",
                            called,
                            expected,
                            arguments.len()
                        ),
                        None,
                        Some(location.clone()),
                        "FUNC002",
                    ));
                }

                // Skip argument count check for variadic print functions
                if !is_variadic_print_fn && arguments.len() > parameters.len() {
                    return Err(CompilerError::semantic_error_with_code(
                        format!(
                            "{}() expects at most {} argument(s), but {} were provided",
                            called,
                            parameters.len(),
                            arguments.len()
                        ),
                        None,
                        Some(location.clone()),
                        "FUNC002",
                    ));
                }

                // Check argument types match parameters (only for provided arguments)
                // Skip type checking for generic list functions and variadic print functions
                // `toString(value)` converts any number: the MIR builder sends a
                // `number` argument to `float_to_string` instead of the
                // registered `(integer) -> string` built-in.
                let is_to_string = self
                    .symbol_table
                    .get_symbol(function_symbol_id)
                    .is_some_and(|s| s.name == "toString");
                if is_generic_list_fn {
                    // The element type is generic, so the registered
                    // `list<number>` placeholder is not checked; every other
                    // parameter is (stdlib-reference.md §5).
                    let list_fn = self
                        .symbol_table
                        .get_symbol(function_symbol_id)
                        .map(|s| s.name.clone())
                        .unwrap_or_default();
                    self.check_generic_list_fn_arguments(&list_fn, arguments, location);
                }
                if !is_generic_list_fn && !is_variadic_print_fn {
                    let function = self
                        .symbol_table
                        .get_symbol(function_symbol_id)
                        .map(|s| s.name.clone())
                        .unwrap_or_default();
                    let parameter_names = self.parameter_names(function_symbol_id);
                    for (index, (param_type, arg)) in
                        parameters.iter().zip(arguments.iter_mut()).enumerate()
                    {
                        if is_to_string && arg.expr_type.is_numeric() {
                            continue;
                        }
                        let role = AssignRole::Argument {
                            function: function.clone(),
                            index: index + 1,
                            parameter: parameter_names.get(index).cloned(),
                        };
                        self.require_assignable_as(arg, param_type, location, role);
                    }
                }
                if !is_generic_list_fn && !is_variadic_print_fn {
                    let name = self
                        .symbol_table
                        .get_symbol(function_symbol_id)
                        .map(|s| s.name.clone())
                        .unwrap_or_default();
                    self.check_sized_arguments(function_symbol_id, arguments);
                    self.check_byte_arguments(&name, arguments, location);
                }

                Ok((**return_type).clone())
            }

            // FUNC003: the name is a value (a local variable, a parameter,
            // state), not a function (semantics.md).
            _ => {
                let name = self
                    .symbol_table
                    .get_symbol(function_symbol_id)
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| function_type.to_string());
                Err(CompilerError::type_error_with_code(
                    format!("'{}' is not a function and cannot be called", name),
                    Some(format!(
                        "'{}' holds a value of type {}; a name used as a value hides a function of the same name",
                        name, function_type
                    )),
                    Some(location.clone()),
                    "FUNC003",
                ))
            }
        }
    }

    /// The http request functions that take an optional `headers` argument.
    pub(crate) fn is_http_verb(name: &str) -> bool {
        matches!(
            name,
            "http.get" | "http.post" | "http.put" | "http.patch" | "http.delete"
        )
    }

    /// Argument checks for the `list.` namespace functions whose element type
    /// is generic (stdlib-reference.md §5): `range` takes two integers, `fill`
    /// takes an integer size, `join` takes a `list<string>` and a string
    /// (the same operation as `string.join`).
    pub(super) fn check_generic_list_fn_arguments(
        &mut self,
        function_name: &str,
        arguments: &mut [TastExpression],
        location: &SourceLocation,
    ) {
        let expected: Vec<Option<ConcreteType>> = match function_name {
            "list.range" => vec![Some(ConcreteType::Integer), Some(ConcreteType::Integer)],
            "list.fill" => vec![Some(ConcreteType::Integer), None],
            "list.join" => vec![
                Some(ConcreteType::Array(Box::new(ConcreteType::String))),
                Some(ConcreteType::String),
            ],
            _ => return,
        };
        for (index, (target, arg)) in expected.iter().zip(arguments.iter_mut()).enumerate() {
            if let Some(target) = target {
                let role = AssignRole::Argument {
                    function: function_name.to_string(),
                    index: index + 1,
                    parameter: None,
                };
                self.require_assignable_as(arg, target, location, role);
            }
        }
    }

    /// Get function return type from symbol table
    pub(super) fn infer_function_return_type(
        &self,
        function_symbol_id: SymbolId,
        function_name: &str,
        arguments: &[TastExpression],
        location: &SourceLocation,
    ) -> Result<ConcreteType, CompilerError> {
        // Numeric-polymorphic math functions: preserve the argument type so that
        // `integer x = math.abs(integer_val)` does not produce a false SEM004 error.
        // These checks MUST run before the type_env lookup which would return Number.
        if function_name == "math.abs" || function_name == "math_abs" {
            let arg_type = arguments.first().map(|a| a.expr_type.clone());
            return Ok(match arg_type.as_ref() {
                Some(ConcreteType::Integer) => ConcreteType::Integer,
                Some(t) if t.is_integer64() => ConcreteType::INTEGER,
                _ => ConcreteType::Number,
            });
        }
        if function_name == "math.max"
            || function_name == "math_max"
            || function_name == "math.min"
            || function_name == "math_min"
        {
            let both_int = arguments
                .iter()
                .all(|a| matches!(a.expr_type, ConcreteType::Integer));
            let both_integer = arguments.iter().all(|a| a.expr_type.is_signed_integer());
            return Ok(if both_int {
                ConcreteType::Integer
            } else if both_integer {
                ConcreteType::INTEGER
            } else {
                ConcreteType::Number
            });
        }

        // `list.<fn>(items, ...)` (and its `list_<fn>` alias): one set of
        // return-type rules, shared with the `list.` namespace call form.
        if let Some(list_fn) = function_name
            .strip_prefix("list.")
            .or_else(|| function_name.strip_prefix("list_"))
        {
            if Self::is_typed_list_namespace_function(list_fn) {
                return self.infer_static_method_return_type("list", list_fn, arguments, location);
            }
        }

        // time.now (frame.server / frame.auth alias) returns a Unix timestamp.
        // The typechecker needs to know this returns Integer (not Unknown/Any)
        // so `integer now = time.now()` doesn't unbox the raw i32 as a
        // pointer and OOB on the toString path. Fingerprints 95c8a7cd
        // (TIME-TOSTRING-001), ba77c082 (CODEGEN-I64-TOSTRING-OOB),
        // 97d07985 (COD001).
        if function_name == "time.now"
            || function_name == "time.unixSeconds"
            || function_name == "time_now"
            || function_name == "now"
        {
            // A plain (64-bit) `integer` (decision 2.9).
            return Ok(ConcreteType::INTEGER);
        }

        // Bridge functions that always return String (length-prefixed pointer).
        // Without a typechecker entry, these fall through to Unknown → MirType::Any
        // in the MIR builder. Downstream operations (string concat, .length(),
        // toString) then emit AnyToString / UnboxAny tag-dispatch codegen that
        // reads the length prefix as a type tag → produces garbage output or
        // memory OOB. Fingerprints c2a2285c (ENV-GET-NULL-STRING-001),
        // eb2b423c (HTTP-GET-RESP-HEADERS-CORRUPTED-001), d45f7c28
        // (CODEGEN-BRIDGE-PTR-LENGTH-CONSTANT-4 — length side of same bug).
        //
        // NOTE: json.get / json_get is INTENTIONALLY excluded here because it
        // returns a boxed Any pointer (tag byte + inner pointer, from
        // `__json_get_path`), NOT a raw length-prefixed string. Typing it as
        // String would tell the concat/length paths to read `mem[ptr+0]` as
        // length — that reads the type tag byte instead, producing garbage
        // output (`name:P` for "Alice"). The correct typing is Any, so the
        // AnyToString runtime dispatch reads the tag and unwraps to the inner
        // string. Fingerprint a89cf930 (COD002).
        if function_name == "env.get"
            || function_name == "env_get"
            || function_name == "http.getResponseHeaders"
            || function_name == "http_get_response_headers"
            || function_name == "http.getResponseBody"
            || function_name == "http_get_response_body"
            || function_name == "http.responseBody"
            || function_name == "http.responseHeaders"
        {
            return Ok(ConcreteType::String);
        }

        // Look up function type from symbol table
        if let Some(function_type) = self.type_env.get(&function_symbol_id) {
            match function_type {
                ConcreteType::Function { return_type, .. } => Ok((**return_type).clone()),
                _ => Err(CompilerError::type_error(
                    "Symbol is not a function",
                    None,
                    None,
                )),
            }
        } else {
            // FALLBACK: Check if this might be a static method call that wasn't resolved properly
            // NOTE: Handle SymbolId(0) for stdlib namespace functions
            // SymbolId(0) is a placeholder used for stdlib functions like string.length, math.max
            // These are registered in MirCodeGenerator, not in the symbol table
            if function_symbol_id == SymbolId(0) {
                // Use function_name parameter directly (e.g., "string.length")
                if let Some(dot_pos) = function_name.find('.') {
                    let class_name = &function_name[..dot_pos];
                    let method_name = &function_name[dot_pos + 1..];
                    return self.infer_static_method_return_type(
                        class_name,
                        method_name,
                        arguments,
                        location,
                    );
                }
            }

            // Look up the symbol in the symbol table to get its name
            if let Some(symbol) = self.symbol_table.get_symbol(function_symbol_id) {
                let function_name = &symbol.name;

                // A `Class.method` name is typed as a static method call,
                // with its own errors (FUNC001 / FUNC002).
                if let Some(dot_pos) = function_name.find('.') {
                    let class_name = &function_name[..dot_pos];
                    let method_name = &function_name[dot_pos + 1..];
                    return self.infer_static_method_return_type(
                        class_name,
                        method_name,
                        arguments,
                        location,
                    );
                }
            }

            Err(CompilerError::semantic_error_with_code(
                format!("Function '{}' not found", function_name),
                None,
                Some(location.clone()),
                "FUNC001",
            ))
        }
    }

    /// `list.` namespace functions whose result type depends on their list
    /// argument (see the `("list", _)` arms of `infer_static_method_return_type`).
    pub(super) fn is_typed_list_namespace_function(name: &str) -> bool {
        matches!(name, "concat" | "fill" | "range")
    }

    /// Get the builtin type name for method lookups (e.g., "string", "integer", "list")
    /// Returns None for complex types that don't have built-in methods
    pub(super) fn get_builtin_type_name(concrete_type: &ConcreteType) -> Option<String> {
        match concrete_type {
            ConcreteType::Integer => Some("integer".to_string()),
            t if t.is_integer64() => Some("integer".to_string()),
            ConcreteType::Number => Some("number".to_string()),
            ConcreteType::String => Some("string".to_string()),
            ConcreteType::Boolean => Some("boolean".to_string()),
            ConcreteType::Array(_) => Some("list".to_string()), // Fixed: list is the correct type name in Clean Language
            ConcreteType::Matrix(_) => Some("matrix".to_string()),
            ConcreteType::Pairs(_, _) => Some("pairs".to_string()),
            // Any type for generic/dynamic values
            ConcreteType::Any => Some("any".to_string()),
            // Class, Interface, Function, Tuple, Union, etc. are not primitive types
            _ => None,
        }
    }
}
