//! Expressions and operators.

use super::*;
use crate::ast::SourceLocation;
use crate::ast::{BinaryOperator, Expression, StringPart, UnaryOperator, Value};
use crate::error::CompilerError;

impl HirBuilder {
    pub(super) fn build_expression(
        &mut self,
        expr: &Expression,
    ) -> Result<HirExpression, CompilerError> {
        if let Some(rewritten) = self.rewrite_language_helper_call(expr)? {
            return self.build_expression_inner(&rewritten);
        }
        self.build_expression_inner(expr)
    }

    pub(super) fn build_expression_inner(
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
            Expression::Literal(value) => self.build_literal(value),
            Expression::Variable(name, written) => self.build_variable(name, written.0.as_ref()),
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
            Expression::Call(name, args, written) => {
                self.build_call(name, args, written.0.as_ref())
            }
            Expression::MethodCall {
                object,
                method,
                arguments,
                location,
            } => self.build_method_call(object, method, arguments, location),
            Expression::PropertyAccess {
                object,
                property,
                location,
            } => self.build_property_access(object, property, location),
            Expression::ListAccess(array, index) => {
                let hir_array = self.build_expression(array)?;
                let hir_index = self.build_expression(index)?;

                Ok(HirExpression::Index {
                    array: Box::new(hir_array),
                    index: Box::new(hir_index),
                    location: self.enclosing_statement_location(),
                })
            }

            Expression::NamespaceCall {
                namespace,
                function,
                arguments,
                location,
            } => Ok(HirExpression::NamespaceCall {
                namespace: namespace.clone(),
                function: function.clone(),
                arguments: self.build_expressions(arguments)?,
                location: location.clone(),
            }),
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
            // NamedArgBinding is consumed entirely within build_call_args;
            // reaching it here means the parser emitted one outside a call
            // argument list (e.g. a standalone expression).
            Expression::NamedArgBinding {
                label, location, ..
            } => Err(Self::named_argument_outside_call(label, location)),
            Expression::StringInterpolation(parts) => self.build_string_interpolation(parts),
            Expression::OrmQuery {
                model,
                verb,
                location,
                ..
            } => Err(Self::unclaimed_orm_query(model, verb, location)),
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
    /// The expressions of an argument list, in order.
    fn build_expressions(
        &mut self,
        expressions: &[Expression],
    ) -> Result<Vec<HirExpression>, CompilerError> {
        expressions
            .iter()
            .map(|expression| self.build_expression(expression))
            .collect()
    }

    /// A literal value. A list literal becomes an `Array` expression, not a
    /// `Literal`: a list `Literal` would become `Null` in type inference.
    fn build_literal(&mut self, value: &Value) -> Result<HirExpression, CompilerError> {
        match value {
            Value::List(elements) => {
                // Convert list literal to Array expression
                let mut hir_elements = Vec::new();
                for elem in elements {
                    hir_elements.push(self.build_expression(&Expression::Literal(elem.clone()))?);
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

    /// A name. `error` is a contextual keyword: a variable outside a
    /// handler, the raised message inside one. A file constant is replaced
    /// by its value.
    /// A name. `written` is where the parser saw it; a name the compiler
    /// built itself has none and borrows its statement's location.
    fn build_variable(
        &mut self,
        name: &str,
        written: Option<&SourceLocation>,
    ) -> Result<HirExpression, CompilerError> {
        let location = written
            .cloned()
            .unwrap_or_else(|| self.enclosing_statement_location());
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
            name: name.to_string(),
            location,
        })
    }

    /// `f(args)`. `base(args)` calls the parent class constructor.
    fn build_call(
        &mut self,
        name: &str,
        args: &[Expression],
        written: Option<&SourceLocation>,
    ) -> Result<HirExpression, CompilerError> {
        if name == "base" {
            let hir_args = self.build_call_args("base", args, &SourceLocation::default())?;
            Ok(HirExpression::BaseCall {
                arguments: hir_args,
                location: SourceLocation::default(),
            })
        } else {
            // Where the function name was written; a call the compiler
            // built itself borrows its statement's location.
            let location = written
                .cloned()
                .unwrap_or_else(|| self.enclosing_statement_location());
            // The compiler's own helpers are not callable from source
            // (#212); the HIR rewrites build their calls directly.
            if crate::hir::is_internal_helper(name) {
                return Err(CompilerError::semantic_error_with_code(
                    format!("Function '{name}' not found"),
                    Some(format!(
                        "Nothing declares '{name}'. Define it in a `functions:` block, import \
                         the file that defines it, or name the library that provides it in \
                         `libraries:`."
                    )),
                    Some(location),
                    "FUNC001",
                ));
            }
            let hir_args = self.build_call_args(name, args, &location)?;
            // `error(message)` in an expression raises like the
            // statement form (14-error-handling.md): `onError` on
            // the expression gives its fallback or runs its block.
            // `__err_raise_value` raises and, if the error is
            // handled, unwinds before the value is used.
            let function = if name == "error" && hir_args.len() == 1 {
                "__err_raise_value".to_string()
            } else {
                name.to_string()
            };
            Ok(HirExpression::Call {
                function,
                arguments: hir_args,
                location,
            })
        }
    }

    /// `object.method(args)`.
    fn build_method_call(
        &mut self,
        object: &Expression,
        method: &str,
        arguments: &[Expression],
        location: &SourceLocation,
    ) -> Result<HirExpression, CompilerError> {
        // `Rules.checkField("name", value)` names a field of the
        // block (gap F-5).
        if let (Expression::Variable(class, ..), "checkField") = (object, method) {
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
            method: method.to_string(),
            arguments: hir_args,
            argument_labels,
            location: location.clone(),
        })
    }

    /// `object.property`.
    fn build_property_access(
        &mut self,
        object: &Expression,
        property: &str,
        location: &SourceLocation,
    ) -> Result<HirExpression, CompilerError> {
        // `math.pi`, `math.e`, `math.tau`: the constants are values
        // (decision STD-01); they read the same as the call.
        if matches!(object, Expression::Variable(n, ..) if n == "math")
            && matches!(property, "pi" | "e" | "tau")
        {
            return self.build_expression(&Expression::MethodCall {
                object: Box::new(object.clone()),
                method: property.to_string(),
                arguments: Vec::new(),
                location: location.clone(),
            });
        }
        // `error.message` / `error.code` inside an `onError` handler.
        let names_error = match object {
            Expression::ErrorVariable { .. } => true,
            Expression::Variable(n, ..) => n == "error",
            _ => false,
        };
        if names_error && !self.error_message_scopes.is_empty() {
            return self.error_field(property, location);
        }
        let hir_object = self.build_expression(object)?;
        Ok(HirExpression::FieldAccess {
            object: Box::new(hir_object),
            field: property.to_string(),
            location: location.clone(),
        })
    }

    /// `"hello {x}"`.
    fn build_string_interpolation(
        &mut self,
        parts: &[StringPart],
    ) -> Result<HirExpression, CompilerError> {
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

    /// FUNC008: `label: value` outside a call's argument list.
    fn named_argument_outside_call(label: &str, location: &SourceLocation) -> CompilerError {
        CompilerError::semantic_error_with_code(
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
        )
    }

    /// SEM001: an `OrmQuery` reaching the HIR builder means no plugin claimed
    /// the `Model.<verb>:` pattern, most often a typo in the verb
    /// (`User.fnd:`) or a verb no installed plugin handles. It is an error,
    /// not a silent void (bug SILENT-DROP).
    fn unclaimed_orm_query(model: &str, verb: &str, location: &SourceLocation) -> CompilerError {
        CompilerError::semantic_error_with_code(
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
        )
    }

    /// Convert AST binary operator to HIR binary operator
    pub(super) fn convert_binary_op(&self, op: &BinaryOperator) -> HirBinaryOp {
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
    pub(super) fn convert_unary_op(&self, op: &UnaryOperator) -> HirUnaryOp {
        match op {
            UnaryOperator::Negate => HirUnaryOp::Negate,
            UnaryOperator::Not => HirUnaryOp::Not,
            UnaryOperator::RequiredAssert => HirUnaryOp::Required,
        }
    }

    pub(super) fn value_to_hir_type(&self, value: &Value) -> HirType {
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
            Value::None => HirType::Void,
        }
    }
}
