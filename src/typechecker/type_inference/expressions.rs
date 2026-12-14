//! Expressions: variables, literals, type tests and narrowing, indexing,
//! field access, constructors, casts, conditionals and ranges.

use super::TypeInference;
use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::hir::{HirBinaryOp, HirType, HirUnaryOp};
use crate::resolver::{
    ResolvedHirBlock, ResolvedHirExpression, ResolvedHirLValue, ResolvedHirStatement, SymbolId,
    SymbolKind,
};
use crate::typechecker::tast::{
    BinaryOperator, ConcreteType, TastExpression, TastExpressionKind, TastLiteral, TastObjectField,
    TypeConstraint, UnaryOperator,
};

impl<'a> TypeInference<'a> {
    /// Infer types for an expression
    pub(super) fn infer_expression(
        &mut self,
        expression: &ResolvedHirExpression,
    ) -> Result<TastExpression, CompilerError> {
        // Recursion depth guard to prevent stack overflow
        if self.recursion_depth > 1000 {
            return Err(CompilerError::type_error(
                "Maximum recursion depth exceeded in type inference",
                Some("This might indicate a circular type dependency".to_string()),
                None,
            ));
        }

        self.recursion_depth += 1;
        let (kind, expr_type, location) = match expression {
            ResolvedHirExpression::Literal { value, location } => {
                self.infer_literal_expression(value, location)?
            }
            ResolvedHirExpression::Variable {
                symbol_id,
                name,
                location,
            } => self.infer_variable_expression(symbol_id, name, location)?,
            ResolvedHirExpression::BinaryOp {
                left,
                op,
                right,
                location,
            } => self.infer_binary_op_expression(left, op, right, location)?,
            ResolvedHirExpression::Call {
                function,
                function_symbol_id,
                arguments,
                location,
            } => self.infer_call_expression(function, function_symbol_id, arguments, location)?,
            ResolvedHirExpression::Index {
                array,
                index,
                location,
            } => self.infer_index_expression(array, index, location)?,
            ResolvedHirExpression::MethodCall {
                receiver,
                method,
                method_symbol_id,
                arguments,
                argument_labels,
                location,
            } => self.infer_method_call_expression(
                receiver,
                method,
                method_symbol_id,
                arguments,
                argument_labels,
                location,
            )?,
            ResolvedHirExpression::StaticMethodCall {
                namespace,
                class_name,
                class_symbol_id: _,
                method,
                method_symbol_id,
                arguments,
                location,
            } => self.infer_static_method_call_expression(
                namespace,
                class_name,
                method,
                method_symbol_id,
                arguments,
                location,
            )?,
            ResolvedHirExpression::FieldAccess {
                object,
                field,
                field_symbol_id: _hir_field_symbol_id,
                location,
            } => self.infer_field_access_expression(object, field, location)?,
            ResolvedHirExpression::Array {
                elements,
                element_type,
                location,
            } => self.infer_array_expression(elements, element_type, location)?,
            ResolvedHirExpression::UnaryOp {
                op,
                operand,
                location,
            } => self.infer_unary_op_expression(op, operand, location)?,
            ResolvedHirExpression::Constructor {
                class_name,
                class_symbol_id,
                constructor_symbol_id,
                arguments,
                location,
            } => self.infer_constructor_expression(
                class_name,
                class_symbol_id,
                constructor_symbol_id,
                arguments,
                location,
            )?,
            ResolvedHirExpression::This {
                class_symbol_id,
                location,
            } => self.infer_this_expression(class_symbol_id, location)?,
            ResolvedHirExpression::Cast {
                expression,
                target_type,
                location,
            } => self.infer_cast_expression(expression, target_type, location)?,
            ResolvedHirExpression::OnError {
                expression,
                fallback,
                location,
            } => self.infer_on_error_expression(expression, fallback, location)?,
            ResolvedHirExpression::Conditional {
                condition,
                then_expr,
                else_expr,
                location,
            } => self.infer_conditional_expression(condition, then_expr, else_expr, location)?,
            ResolvedHirExpression::BaseCall {
                parent_class_symbol_id,
                arguments,
                location,
            } => self.infer_base_call_expression(parent_class_symbol_id, arguments, location)?,
            ResolvedHirExpression::Range {
                start,
                end,
                step,
                inclusive,
                location,
            } => self.infer_range_expression(start, end, step, inclusive, location)?,
            ResolvedHirExpression::ObjectLiteral { fields, location } => {
                self.infer_object_literal_expression(fields, location)?
            }
        };

        self.recursion_depth -= 1;
        if matches!(expression, ResolvedHirExpression::Conditional { .. }) {
            self.note_migrate_type(&location, &expr_type);
        }
        let expression = TastExpression {
            kind,
            expr_type,
            location: self.located(&location),
        };
        self.check_constant_overflow(&expression);
        Ok(expression)
    }

    /// The value of a constant integer expression (literals combined with
    /// `+`, `-`, `*`, `^` and unary `-`), or None when it is not constant or an
    /// operand already overflowed (reported there).
    pub(super) fn constant_integer_value(expression: &TastExpression) -> Option<i128> {
        let value = match &expression.kind {
            TastExpressionKind::Literal {
                value: TastLiteral::Integer(n),
            } => return Some(Self::literal_value(*n, &expression.expr_type)),
            TastExpressionKind::UnaryOperation {
                operator: UnaryOperator::Negate,
                operand,
            } => -Self::constant_integer_value(operand)?,
            TastExpressionKind::BinaryOperation {
                operator,
                left,
                right,
            } => {
                let (a, b) = (
                    Self::constant_integer_value(left)?,
                    Self::constant_integer_value(right)?,
                );
                match operator {
                    BinaryOperator::Add => a + b,
                    BinaryOperator::Subtract => a - b,
                    BinaryOperator::Multiply => a.checked_mul(b)?,
                    // A negative exponent is not a constant integer power.
                    BinaryOperator::Power => a.checked_pow(u32::try_from(b).ok()?)?,
                    _ => return None,
                }
            }
            _ => return None,
        };
        let (min, max) = Self::integer_type_bounds(&expression.expr_type)?;
        (min..=max).contains(&value).then_some(value)
    }

    /// The range of `integer` (32-bit), `integer:32u`, `integer:64` and
    /// `integer:64u`.
    pub(super) fn integer_type_bounds(ty: &ConcreteType) -> Option<(i128, i128)> {
        match ty {
            ConcreteType::Integer | ConcreteType::IntegerSized { bits: 32 | 64, .. } => {
                Self::concrete_integer_range(ty)
            }
            _ => None,
        }
    }

    /// A constant integer expression whose value is outside its type is a
    /// compile-time error (at run time the same arithmetic raises "integer
    /// overflow").
    pub(super) fn check_constant_overflow(&mut self, expression: &TastExpression) {
        let operands_constant = match &expression.kind {
            TastExpressionKind::UnaryOperation {
                operator: UnaryOperator::Negate,
                operand,
            } => Self::constant_integer_value(operand).is_some(),
            TastExpressionKind::BinaryOperation {
                operator: BinaryOperator::Add | BinaryOperator::Subtract | BinaryOperator::Multiply,
                left,
                right,
            } => {
                Self::constant_integer_value(left).is_some()
                    && Self::constant_integer_value(right).is_some()
            }
            // `a ^ b` with a non-negative constant exponent (a negative one
            // is not an integer power of constants).
            TastExpressionKind::BinaryOperation {
                operator: BinaryOperator::Power,
                left,
                right,
            } => {
                Self::constant_integer_value(left).is_some()
                    && Self::constant_integer_value(right).is_some_and(|exponent| exponent >= 0)
            }
            _ => false,
        };
        let Some((min, max)) = Self::integer_type_bounds(&expression.expr_type) else {
            return;
        };
        if operands_constant && Self::constant_integer_value(expression).is_none() {
            self.errors.push(CompilerError::type_error(
                format!(
                    "integer overflow: this constant expression is outside {} ({min} to {max})",
                    expression.expr_type
                ),
                Some("Use integer:64 for larger values, or change the constants".to_string()),
                Some(expression.location.clone()),
            ));
        }
    }

    // -------------------------------------------------------------------------
    // Per-expression-kind inference helpers
    // -------------------------------------------------------------------------

    /// Helper: infer a `Literal` expression.
    pub(super) fn infer_literal_expression(
        &mut self,
        value: &crate::ast::Value,
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        // List literals embedded inside an object literal (or any other literal
        // context) must produce `ArrayLiteral` with each element preserved as
        // its own TastExpression. The same `infer_literal_expression` recursion
        // handles arbitrarily-nested lists and lists-of-objects.
        if let crate::ast::Value::List(elements) = value {
            let mut tast_elements = Vec::with_capacity(elements.len());
            let mut elem_type = ConcreteType::Unknown;
            for elem in elements {
                let (kind, ty, loc) = self.infer_literal_expression(elem, location)?;
                if matches!(elem_type, ConcreteType::Unknown) {
                    elem_type = ty.clone();
                }
                tast_elements.push(TastExpression {
                    kind,
                    expr_type: ty,
                    location: loc,
                });
            }
            return Ok((
                TastExpressionKind::ArrayLiteral {
                    elements: tast_elements,
                    element_type: elem_type.clone(),
                },
                ConcreteType::Array(Box::new(elem_type)),
                location.clone(),
            ));
        }
        let (tast_literal, literal_type) = self.infer_literal(value);
        Ok((
            TastExpressionKind::Literal {
                value: tast_literal,
            },
            literal_type,
            location.clone(),
        ))
    }

    /// Helper: infer an `ObjectLiteral` expression — `{ key: expr, ... }`.
    /// Mirrors the `Value::Pairs` branch in `infer_literal_expression` but
    /// recurses on `ResolvedHirExpression` for each field value (so variables,
    /// calls, binary ops are inferred and pass through to MIR as proper
    /// expressions instead of being stringified).
    pub(super) fn infer_object_literal_expression(
        &mut self,
        fields: &[(crate::ast::Value, ResolvedHirExpression)],
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        let mut tast_fields = Vec::with_capacity(fields.len());
        let mut seen_keys = std::collections::HashSet::new();
        for (key_val, value_expr) in fields {
            let key = match key_val {
                crate::ast::Value::String(s) => s.clone(),
                other => format!("{}", other),
            };
            // A key written twice in one literal (expressions.md "Pairs
            // Literals", EXP-13).
            if !seen_keys.insert(key.clone()) {
                self.errors.push(CompilerError::semantic_error_with_code(
                    format!("The key '{}' is written twice in this pairs literal", key),
                    Some(
                        "Each key appears once in a pairs literal; remove the repeated one"
                            .to_string(),
                    ),
                    Some(value_expr.location().clone()),
                    "SEM003",
                ));
            }
            let value_tast = self.infer_expression(value_expr)?;
            tast_fields.push(TastObjectField {
                key,
                value: value_tast,
                location: location.clone(),
            });
        }
        Ok((
            TastExpressionKind::ObjectLiteral {
                fields: tast_fields,
            },
            ConcreteType::Any,
            location.clone(),
        ))
    }

    /// The variables `condition` narrows when it is `when_true`
    /// (decisions 1.3 / 1.4): `x isnt none` narrows a `T?` variable to `T`,
    /// `x is T` an `any` variable to `T`; `not` flips, `and` (true) and `or`
    /// (false) combine both sides.
    pub(super) fn condition_narrowings(
        &self,
        condition: &ResolvedHirExpression,
        when_true: bool,
    ) -> Vec<(SymbolId, ConcreteType)> {
        match condition {
            ResolvedHirExpression::UnaryOp {
                op: HirUnaryOp::Not,
                operand,
                ..
            } => self.condition_narrowings(operand, !when_true),
            ResolvedHirExpression::BinaryOp {
                left,
                op: HirBinaryOp::And,
                right,
                ..
            } if when_true => {
                let mut out = self.condition_narrowings(left, true);
                out.extend(self.condition_narrowings(right, true));
                out
            }
            ResolvedHirExpression::BinaryOp {
                left,
                op: HirBinaryOp::Or,
                right,
                ..
            } if !when_true => {
                let mut out = self.condition_narrowings(left, false);
                out.extend(self.condition_narrowings(right, false));
                out
            }
            ResolvedHirExpression::BinaryOp {
                left,
                op: HirBinaryOp::Is,
                right,
                ..
            } if !when_true => {
                let (
                    ResolvedHirExpression::Variable { symbol_id, .. },
                    ResolvedHirExpression::Literal {
                        value: crate::ast::Value::None,
                        ..
                    },
                ) = (&**left, &**right)
                else {
                    return Vec::new();
                };
                if self.narrowed.contains_key(symbol_id) {
                    return Vec::new();
                }
                match self.type_env.get(symbol_id) {
                    Some(ConcreteType::Optional(inner)) => vec![(*symbol_id, (**inner).clone())],
                    _ => Vec::new(),
                }
            }
            ResolvedHirExpression::MethodCall {
                receiver,
                method,
                arguments,
                ..
            } if when_true && method == crate::typechecker::tast::TYPE_TEST_METHOD => {
                let (
                    ResolvedHirExpression::Variable { symbol_id, .. },
                    Some(ResolvedHirExpression::Literal {
                        value: crate::ast::Value::String(type_name),
                        ..
                    }),
                ) = (&**receiver, arguments.first())
                else {
                    return Vec::new();
                };
                if self.narrowed.contains_key(symbol_id)
                    || !matches!(self.type_env.get(symbol_id), Some(ConcreteType::Any))
                {
                    return Vec::new();
                }
                self.type_test_type(type_name)
                    .map(|t| vec![(*symbol_id, t)])
                    .unwrap_or_default()
            }
            _ => Vec::new(),
        }
    }

    /// Narrow the variables of `narrowings` for `block`, except a variable
    /// the block assigns (narrowing lasts only while the variable keeps the
    /// tested value).
    pub(super) fn apply_narrowings(
        &mut self,
        narrowings: Vec<(SymbolId, ConcreteType)>,
        block: &ResolvedHirBlock,
    ) {
        for (symbol_id, narrow_type) in narrowings {
            if !Self::block_assigns(&block.statements, symbol_id) {
                self.narrowed.insert(symbol_id, narrow_type);
            }
        }
    }

    /// Whether any statement in `statements`, at any depth, assigns the
    /// variable `symbol_id`.
    pub(super) fn block_assigns(statements: &[ResolvedHirStatement], symbol_id: SymbolId) -> bool {
        statements.iter().any(|statement| match statement {
            ResolvedHirStatement::Assignment {
                target: ResolvedHirLValue::Variable { symbol_id: id, .. },
                ..
            }
            | ResolvedHirStatement::LaterAssignment { symbol_id: id, .. } => *id == symbol_id,
            ResolvedHirStatement::If {
                then_branch,
                else_branch,
                ..
            } => {
                Self::block_assigns(&then_branch.statements, symbol_id)
                    || else_branch
                        .as_ref()
                        .is_some_and(|b| Self::block_assigns(&b.statements, symbol_id))
            }
            ResolvedHirStatement::For { body, .. } | ResolvedHirStatement::While { body, .. } => {
                Self::block_assigns(&body.statements, symbol_id)
            }
            _ => false,
        })
    }

    /// The type a type test names: a core type or a class.
    pub(super) fn type_test_type(&self, type_name: &str) -> Option<ConcreteType> {
        Some(match type_name {
            "integer" => ConcreteType::INTEGER,
            "number" => ConcreteType::Number,
            "string" => ConcreteType::String,
            "bytes" => ConcreteType::Bytes,
            "boolean" => ConcreteType::Boolean,
            "list" => ConcreteType::Array(Box::new(ConcreteType::Any)),
            "pairs" => {
                ConcreteType::Pairs(Box::new(ConcreteType::String), Box::new(ConcreteType::Any))
            }
            class_name => {
                let symbol_id = self.symbol_table.lookup_symbol(class_name)?;
                let symbol = self.symbol_table.get_symbol(symbol_id)?;
                if !matches!(symbol.kind, SymbolKind::Class { .. }) {
                    return None;
                }
                ConcreteType::Class {
                    symbol_id,
                    type_args: Vec::new(),
                }
            }
        })
    }

    /// `value is T` (expressions.md, decision 1.3): a type test on an `any`
    /// value. An optional value is tested only against `none` (`is none`,
    /// a value comparison); any other value has a fixed type (SEM004).
    pub(super) fn infer_type_test_expression(
        &mut self,
        receiver: &ResolvedHirExpression,
        arguments: &[ResolvedHirExpression],
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        let tast_receiver = self.infer_expression(receiver)?;
        let type_name = match arguments.first() {
            Some(ResolvedHirExpression::Literal {
                value: crate::ast::Value::String(name),
                ..
            }) => name.clone(),
            _ => String::new(),
        };
        match &tast_receiver.expr_type {
            ConcreteType::Any | ConcreteType::Unknown => {}
            ConcreteType::Optional(_) => {
                self.errors.push(CompilerError::semantic_error_with_code(
                    format!(
                        "An optional value can only be tested with `is none` or `isnt none`, not `is {}`",
                        type_name
                    ),
                    Some("Test `value isnt none`; inside that branch the value is its plain type".to_string()),
                    Some(location.clone()),
                    "SEM004",
                ));
            }
            other => {
                self.errors.push(CompilerError::semantic_error_with_code(
                    format!(
                        "Only an `any` value or an optional value can be type-tested; this value is always {}",
                        other.source_name(Some(self.symbol_table))
                    ),
                    Some("A typed value's type is known at compile time: remove the test".to_string()),
                    Some(location.clone()),
                    "SEM004",
                ));
            }
        }
        Ok((
            TastExpressionKind::MethodCall {
                receiver: Box::new(tast_receiver),
                method_name: crate::typechecker::tast::TYPE_TEST_METHOD.to_string(),
                method_symbol: SymbolId(0),
                arguments: vec![TastExpression {
                    kind: TastExpressionKind::Literal {
                        value: TastLiteral::String(type_name),
                    },
                    expr_type: ConcreteType::String,
                    location: location.clone(),
                }],
                type_args: Vec::new(),
            },
            ConcreteType::Boolean,
            location.clone(),
        ))
    }

    /// Helper: infer a `Variable` expression.
    pub(super) fn infer_variable_expression(
        &mut self,
        symbol_id: &SymbolId,
        name: &str,
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        self.check_private_state_access(*symbol_id, name, location);
        let var_type = self.type_env.get(symbol_id).cloned().unwrap_or_else(|| {
            self.errors.push(CompilerError::type_error(
                format!("Variable {} not found in type environment", name),
                None,
                Some(location.clone()),
            ));
            ConcreteType::Unknown
        });

        // A narrowed variable reads as its narrower type: a `T?` through
        // `!` (it is not none here), an `any` through the conversion its
        // type test proved will succeed.
        if let Some(narrow_type) = self.narrowed.get(symbol_id).cloned() {
            let variable = TastExpression {
                kind: TastExpressionKind::Variable {
                    symbol_id: *symbol_id,
                    name: name.to_string(),
                },
                expr_type: var_type.clone(),
                location: location.clone(),
            };
            let kind = if matches!(var_type, ConcreteType::Optional(_)) {
                TastExpressionKind::UnaryOperation {
                    operator: UnaryOperator::Required,
                    operand: Box::new(variable),
                }
            } else {
                TastExpressionKind::MethodCall {
                    receiver: Box::new(variable),
                    method_name: crate::typechecker::tast::NARROW_METHOD.to_string(),
                    method_symbol: SymbolId(0),
                    arguments: Vec::new(),
                    type_args: Vec::new(),
                }
            };
            return Ok((kind, narrow_type, location.clone()));
        }

        Ok((
            TastExpressionKind::Variable {
                symbol_id: *symbol_id,
                name: name.to_string(),
            },
            var_type,
            location.clone(),
        ))
    }

    /// `literal` is an integer literal and `other` is `integer:32u` or
    /// `integer:64u`: when the literal is in the unsigned type's range it
    /// takes that type (type-system.md §2, literals fit any integer type
    /// that holds their value).
    pub(super) fn retype_literal_beside_unsigned(
        other: &TastExpression,
        literal: &mut TastExpression,
    ) {
        let ConcreteType::IntegerSized {
            bits: 32 | 64,
            unsigned: true,
        } = other.expr_type
        else {
            return;
        };
        let TastExpressionKind::Literal {
            value: TastLiteral::Integer(value),
        } = literal.kind
        else {
            return;
        };
        if Self::concrete_integer_range(&other.expr_type).is_some_and(|(min, max)| {
            (min..=max).contains(&Self::literal_value(value, &literal.expr_type))
        }) {
            literal.expr_type = other.expr_type.clone();
        }
    }

    /// Helper: infer a `BinaryOp` expression.
    pub(super) fn infer_binary_op_expression(
        &mut self,
        left: &ResolvedHirExpression,
        op: &HirBinaryOp,
        right: &ResolvedHirExpression,
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        let mut tast_left = self.infer_expression(left)?;
        // The right side of `and` runs only when the left is true, the right
        // side of `or` only when it is false: it sees the left side's
        // narrowing (`x isnt none and x > 3`).
        let narrowings = match op {
            HirBinaryOp::And => self.condition_narrowings(left, true),
            HirBinaryOp::Or => self.condition_narrowings(left, false),
            _ => Vec::new(),
        };
        let saved_narrowed = (!narrowings.is_empty()).then(|| self.narrowed.clone());
        self.narrowed.extend(narrowings);
        let right_result = self.infer_expression(right);
        if let Some(saved) = saved_narrowed {
            self.narrowed = saved;
        }
        let mut tast_right = right_result?;

        // An integer literal beside an unsigned operand takes the operand's
        // type when it fits (`u > 3000000000` with `integer:32u u`), as a
        // literal assigned to an unsigned variable does.
        Self::retype_literal_beside_unsigned(&tast_left, &mut tast_right);
        Self::retype_literal_beside_unsigned(&tast_right, &mut tast_left);

        let resolved_left_type = tast_left.expr_type.clone();
        let resolved_right_type = tast_right.expr_type.clone();
        if (resolved_left_type == ConcreteType::Bytes || resolved_right_type == ConcreteType::Bytes)
            && !matches!(op, HirBinaryOp::NullCoalesce)
        {
            if let Some(result) = self.infer_bytes_operator(op, tast_left, tast_right, location)? {
                return Ok(result);
            }
            unreachable!("infer_bytes_operator returns a result or an error");
        }
        if matches!(op, HirBinaryOp::Add) {
            self.check_text_join(&resolved_left_type, &resolved_right_type, location);
        }

        let result_type =
            self.infer_binary_operation(op, &resolved_left_type, &resolved_right_type, location)?;

        Ok((
            TastExpressionKind::BinaryOperation {
                operator: self.convert_binary_operator(op),
                left: Box::new(tast_left),
                right: Box::new(tast_right),
            },
            result_type,
            location.clone(),
        ))
    }

    /// Helper: infer an `Index` (bracket access) expression.
    pub(super) fn infer_index_expression(
        &mut self,
        array: &ResolvedHirExpression,
        index: &ResolvedHirExpression,
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        self.reject_untyped_empty_literal(array);
        let tast_array = self.infer_expression(array)?;
        let tast_index = self.infer_expression(index)?;
        // IDX005 (decision 1.10, gap TYP-11): bracket access on a value
        // that may be none.
        if let ConcreteType::Optional(inner) = &tast_array.expr_type {
            let receiver = match &tast_array.kind {
                TastExpressionKind::Variable { name, .. } => name.clone(),
                TastExpressionKind::PropertyAccess { property_name, .. } => property_name.clone(),
                _ => "value".to_string(),
            };
            let name = format!("{}?", inner.source_name(Some(self.symbol_table)));
            return Err(CompilerError::type_error_with_code(
                format!(
                    "cannot index `{receiver}` because it may be `none`: receiver has type \
                     `{name}` and may be `none` here"
                ),
                Some(format!(
                    "Test it first with `if {receiver} isnt none`, or write `{receiver}!` when \
                     it cannot be none there"
                )),
                Some(self.located(location)),
                "IDX005",
            ));
        }

        // `data[i]` on bytes: the octet at `i` (0 to 255), an `integer`; an
        // index outside the data is the trap RUN022 (decision TYP-02).
        if tast_array.expr_type == ConcreteType::Bytes {
            let mut tast_index = tast_index;
            let at = tast_index.location.clone();
            if !tast_index.expr_type.is_signed_integer() {
                self.report_index_diagnostic(
                    Self::is_definite_index_type(&tast_index.expr_type),
                    "IDX001",
                    format!(
                        "A bytes index must be integer, found {}",
                        tast_index.expr_type
                    ),
                    "Use an integer expression to read an octet: data[0]",
                    location,
                );
            } else {
                self.require_assignable(&mut tast_index, &ConcreteType::INTEGER, &at);
            }
            return Ok(Self::bytes_call(
                crate::typechecker::tast::BYTES_AT,
                vec![tast_array, tast_index],
                ConcreteType::INTEGER,
                location,
            ));
        }

        let element_type =
            self.index_element_type(&tast_array.expr_type, &tast_index.expr_type, location);

        Ok((
            TastExpressionKind::ArrayAccess {
                array: Box::new(tast_array),
                index: Box::new(tast_index),
            },
            element_type,
            location.clone(),
        ))
    }

    /// The element type of `container[index]` (list, matrix, pairs or any),
    /// reporting IDX001–IDX004 when the container cannot be indexed or the
    /// index has the wrong type. Shared by reads and bracket assignments.
    pub(super) fn index_element_type(
        &mut self,
        container_type: &ConcreteType,
        index_type: &ConcreteType,
        location: &SourceLocation,
    ) -> ConcreteType {
        // IDX001–IDX004 are errors (error-codes.md) when both sides have a
        // definite type; when either side is still unresolved (Unknown, Any,
        // generic, union, optional, sized integer) the mismatch cannot be
        // proven and is reported as a warning instead.
        let index_is_definite = Self::is_definite_index_type(index_type);
        match container_type {
            // Any type supports both string (object access) and integer (array access)
            ConcreteType::Any => {
                if !matches!(index_type, ConcreteType::String) && !index_type.is_signed_integer() {
                    self.report_index_diagnostic(
                        false,
                        "IDX004",
                        format!(
                            "Index type {} is unusual for Any: expected string (object access) or integer (array access)",
                            index_type
                        ),
                        "Use data[\"field\"] for object access or data[0] for array access",
                        location,
                    );
                }
                ConcreteType::Any
            }
            // Array requires integer index (IDX001)
            ConcreteType::Array(element_type) => {
                if !index_type.is_signed_integer() {
                    self.report_index_diagnostic(
                        index_is_definite,
                        "IDX001",
                        format!("List index must be integer, found {}", index_type),
                        "Use an integer expression to index into a list",
                        location,
                    );
                }
                (**element_type).clone()
            }
            // Matrix indexing: matrix<T>[i] returns Array<T> (IDX002)
            ConcreteType::Matrix(element_type) => {
                if !index_type.is_signed_integer() {
                    self.report_index_diagnostic(
                        index_is_definite,
                        "IDX002",
                        format!("Matrix index must be integer, found {}", index_type),
                        "Use an integer expression to index into a matrix",
                        location,
                    );
                }
                ConcreteType::Array(Box::new((**element_type).clone()))
            }
            // Pairs bracket access uses the declared key type (IDX003)
            ConcreteType::Pairs(key_type, value_type) => {
                if !index_type.is_assignable_to(key_type) {
                    self.report_index_diagnostic(
                        index_is_definite && Self::is_definite_index_type(key_type),
                        "IDX003",
                        format!("Pairs key must be {}, found {}", key_type, index_type),
                        "Use a key of the type the pairs declares, e.g. pairs[\"key\"] for pairs<string, V>",
                        location,
                    );
                }
                (**value_type).clone()
            }
            other_type => {
                // IDX004: indexing into a non-indexable type
                let receiver_is_definite = Self::is_definite_index_type(other_type);
                self.report_index_diagnostic(
                    receiver_is_definite,
                    "IDX004",
                    format!("Cannot index into type: {}", other_type),
                    "Bracket access is only supported on list, matrix, pairs, or any types",
                    location,
                );
                ConcreteType::Unknown
            }
        }
    }

    /// True when `t` is a fully-known type, so an index-type mismatch
    /// involving it is certain rather than an artefact of unfinished inference.
    pub(super) fn is_definite_index_type(t: &ConcreteType) -> bool {
        // Plain `integer` (64-bit) is as definite as the 32-bit form.
        t.is_integer64()
            || matches!(
                t,
                ConcreteType::Integer
                    | ConcreteType::Number
                    | ConcreteType::NumberSized { .. }
                    | ConcreteType::String
                    | ConcreteType::Boolean
                    | ConcreteType::Array(_)
                    | ConcreteType::Matrix(_)
                    | ConcreteType::Pairs(_, _)
                    | ConcreteType::Class { .. }
                    | ConcreteType::Interface { .. }
                    | ConcreteType::Function { .. }
            )
    }

    /// A fully-known scalar or string type: two such types that are not
    /// assignable either way can never hold the same value.
    pub(super) fn is_primitive_value_type(t: &ConcreteType) -> bool {
        matches!(
            t,
            ConcreteType::Integer
                | ConcreteType::Number
                | ConcreteType::IntegerSized { .. }
                | ConcreteType::NumberSized { .. }
                | ConcreteType::String
                | ConcreteType::Boolean
        )
    }

    /// Record an IDX00x diagnostic: an error when the mismatch is certain,
    /// a warning otherwise.
    pub(super) fn report_index_diagnostic(
        &mut self,
        is_error: bool,
        code: &str,
        message: String,
        help: &str,
        location: &SourceLocation,
    ) {
        let mut context = crate::error::ErrorContext::new(
            message,
            Some(help.to_string()),
            crate::error::ErrorType::Validation,
            Some(self.located(location)),
        )
        .with_error_code(code);
        if is_error {
            self.errors.push(CompilerError::Validation {
                context: Box::new(context),
            });
        } else {
            context = context.with_severity(crate::error::ErrorSeverity::Warning);
            self.warnings.push(CompilerError::Validation {
                context: Box::new(context),
            });
        }
    }

    /// Helper: infer a `FieldAccess` expression.
    pub(super) fn infer_field_access_expression(
        &mut self,
        object: &ResolvedHirExpression,
        field: &str,
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        let tast_object = self.infer_expression(object)?;
        self.reject_optional_receiver(
            &tast_object.expr_type,
            &format!("reading its field '{}'", field),
            location,
        )?;

        // NOTE: Resolve the field type AND symbol ID based on the object's actual type
        // This enables inherited field access - we look up the field in the object's class hierarchy
        let (field_type, resolved_field_symbol_id) =
            self.infer_field_type_and_symbol(&tast_object.expr_type, field, location)?;

        // SEM005: Private field access check.
        if resolved_field_symbol_id.0 != 0 {
            self.check_private_member_access(resolved_field_symbol_id, field, None, location);
        }

        Ok((
            TastExpressionKind::PropertyAccess {
                object: Box::new(tast_object),
                property_name: field.to_string(),
                property_symbol: resolved_field_symbol_id,
            },
            field_type,
            location.clone(),
        ))
    }

    /// Helper: infer a `UnaryOp` expression.
    pub(super) fn infer_unary_op_expression(
        &mut self,
        op: &HirUnaryOp,
        operand: &ResolvedHirExpression,
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        let tast_operand = self.infer_expression(operand)?;
        let result_type = self.infer_unary_operation(op, &tast_operand.expr_type, location)?;

        Ok((
            TastExpressionKind::UnaryOperation {
                operator: self.convert_unary_operator(op),
                operand: Box::new(tast_operand),
            },
            result_type,
            location.clone(),
        ))
    }

    /// Helper: infer a `Constructor` expression.
    pub(super) fn infer_constructor_expression(
        &mut self,
        class_name: &str,
        class_symbol_id: &SymbolId,
        constructor_symbol_id: &SymbolId,
        arguments: &[ResolvedHirExpression],
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        let mut tast_arguments = Vec::new();
        for arg in arguments {
            tast_arguments.push(self.infer_expression(arg)?);
        }
        // FUNC002: arguments to a class without a constructor were dropped
        // without a word (compiler-old #153). A type a library declares has
        // none: its values come from the library's functions.
        if !arguments.is_empty() && !self.classes_with_constructor.contains(class_symbol_id) {
            let reason = match self.symbol_table.plugin_types.get(class_name) {
                Some(origin) => origin.clone(),
                None => "it declares no constructor and gets no automatic one".to_string(),
            };
            self.errors.push(CompilerError::semantic_error_with_code(
                format!(
                    "'{}' takes no constructor arguments, got {}: {}",
                    class_name,
                    arguments.len(),
                    reason
                ),
                None,
                Some(location.clone()),
                "FUNC002",
            ));
        }
        self.check_call_arguments(
            *constructor_symbol_id,
            class_name,
            &mut tast_arguments,
            location,
        );
        self.append_default_arguments(*constructor_symbol_id, &mut tast_arguments);

        // The constructor returns an instance of the class
        let instance_type = ConcreteType::Class {
            symbol_id: *class_symbol_id,
            type_args: Vec::new(),
        };

        // Represent constructor calls as function calls
        Ok((
            TastExpressionKind::FunctionCall {
                function: Box::new(TastExpression {
                    kind: TastExpressionKind::Variable {
                        symbol_id: *constructor_symbol_id, // Use constructor's SymbolId, not class's
                        name: format!("{}.constructor", class_name),
                    },
                    expr_type: ConcreteType::Function {
                        parameters: tast_arguments.iter().map(|a| a.expr_type.clone()).collect(),
                        return_type: Box::new(instance_type.clone()),
                        is_background: false,
                    },
                    location: location.clone(),
                }),
                arguments: tast_arguments,
                type_args: Vec::new(),
            },
            instance_type,
            location.clone(),
        ))
    }

    /// Helper: infer a `This` expression.
    pub(super) fn infer_this_expression(
        &mut self,
        class_symbol_id: &SymbolId,
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        // `this` refers to the current instance of the class
        let instance_type = ConcreteType::Class {
            symbol_id: *class_symbol_id,
            type_args: Vec::new(),
        };

        Ok((
            TastExpressionKind::Variable {
                symbol_id: *class_symbol_id,
                name: "this".to_string(),
            },
            instance_type,
            location.clone(),
        ))
    }

    /// Helper: infer a `Cast` expression.
    pub(super) fn infer_cast_expression(
        &mut self,
        expression: &ResolvedHirExpression,
        target_type: &HirType,
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        let tast_expression = self.infer_expression(expression)?;
        let target_concrete_type = self.hir_type_to_concrete(target_type);

        // A cast is lowered as a call to `cast_to_<type>`; the result has
        // the target type.
        Ok((
            TastExpressionKind::FunctionCall {
                function: Box::new(TastExpression {
                    kind: TastExpressionKind::Variable {
                        symbol_id: crate::resolver::symbol_table::SymbolId(0), // Dummy symbol
                        name: format!("cast_to_{:?}", target_concrete_type),
                    },
                    expr_type: ConcreteType::Function {
                        parameters: vec![tast_expression.expr_type.clone()],
                        return_type: Box::new(target_concrete_type.clone()),
                        is_background: false,
                    },
                    location: location.clone(),
                }),
                arguments: vec![tast_expression],
                type_args: Vec::new(),
            },
            target_concrete_type,
            location.clone(),
        ))
    }

    /// Helper: infer an `OnError` expression.
    pub(super) fn infer_on_error_expression(
        &mut self,
        expression: &ResolvedHirExpression,
        fallback: &ResolvedHirExpression,
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        // Infer types for both the expression and fallback
        let tast_expression = self.infer_expression(expression)?;
        let tast_fallback = self.infer_expression(fallback)?;

        // The onError expression returns the type of the main expression
        // The fallback should be compatible with the expression type
        self.add_constraint(TypeConstraint::Equality {
            left: tast_expression.expr_type.clone(),
            right: tast_fallback.expr_type.clone(),
            location: location.clone(),
        });

        let result_type = tast_expression.expr_type.clone();

        Ok((
            TastExpressionKind::OnError {
                expression: Box::new(tast_expression),
                fallback: Box::new(tast_fallback),
            },
            result_type,
            location.clone(),
        ))
    }

    /// Helper: infer a `Conditional` (ternary) expression.
    pub(super) fn infer_conditional_expression(
        &mut self,
        condition: &ResolvedHirExpression,
        then_expr: &ResolvedHirExpression,
        else_expr: &ResolvedHirExpression,
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        // Infer condition type and ensure it's boolean
        let tast_condition = self.infer_expression(condition)?;
        self.add_constraint(TypeConstraint::Equality {
            left: tast_condition.expr_type.clone(),
            right: ConcreteType::Boolean,
            location: location.clone(),
        });

        // Infer types for both branches
        let tast_then = self.infer_expression(then_expr)?;
        let tast_else = self.infer_expression(else_expr)?;

        // Both branches must have compatible types
        self.add_constraint(TypeConstraint::Equality {
            left: tast_then.expr_type.clone(),
            right: tast_else.expr_type.clone(),
            location: location.clone(),
        });

        // The value has the common type of both branches (`if c then 1 else
        // 2.5` is a number); the MIR builder widens the narrower branch.
        let result_type = self.find_common_type(&tast_then.expr_type, &tast_else.expr_type);

        Ok((
            TastExpressionKind::Conditional {
                condition: Box::new(tast_condition),
                then_expr: Box::new(tast_then),
                else_expr: Box::new(tast_else),
            },
            result_type,
            location.clone(),
        ))
    }

    /// Helper: infer a `BaseCall` expression.
    pub(super) fn infer_base_call_expression(
        &mut self,
        parent_class_symbol_id: &SymbolId,
        arguments: &[ResolvedHirExpression],
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        let mut tast_arguments = Vec::new();
        for arg in arguments {
            let tast_arg = self.infer_expression(arg)?;
            tast_arguments.push(tast_arg);
        }

        // FUNC002 / SEM001: `base(...)` calls the parent's constructor.
        if let Some(constructor) = self.class_constructors.get(parent_class_symbol_id).copied() {
            let parent_name = self
                .symbol_table
                .get_symbol(*parent_class_symbol_id)
                .map(|s| s.name.clone())
                .unwrap_or_else(|| "the parent class".to_string());
            self.check_call_arguments(
                constructor,
                &format!("base ({} constructor)", parent_name),
                &mut tast_arguments,
                location,
            );
            self.append_default_arguments(constructor, &mut tast_arguments);
        }

        // BaseCall returns null/void (it's a statement-like expression)
        Ok((
            TastExpressionKind::BaseCall {
                parent_class_symbol_id: *parent_class_symbol_id,
                arguments: tast_arguments,
            },
            ConcreteType::Null,
            location.clone(),
        ))
    }

    /// Helper: infer a `Range` expression.
    pub(super) fn infer_range_expression(
        &mut self,
        start: &ResolvedHirExpression,
        end: &ResolvedHirExpression,
        step: &Option<Box<ResolvedHirExpression>>,
        inclusive: &bool,
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        // Infer types for start, end, and optionally step
        let tast_start = self.infer_expression(start)?;
        let tast_end = self.infer_expression(end)?;
        let tast_step = if let Some(s) = step {
            Some(Box::new(self.infer_expression(s)?))
        } else {
            None
        };

        // SEM001: a range counts in integers, so its bounds and step are
        // integers (an `any` is SEM023, reported by `any_strict`).
        let bounds = [("start", Some(&tast_start)), ("end", Some(&tast_end))]
            .into_iter()
            .chain(std::iter::once(("step", tast_step.as_deref())));
        let mut errors = Vec::new();
        for (role, bound) in bounds {
            let Some(bound) = bound else { continue };
            if !matches!(
                bound.expr_type,
                ConcreteType::Integer
                    | ConcreteType::IntegerSized { .. }
                    | ConcreteType::Any
                    | ConcreteType::Unknown
                    | ConcreteType::Generic { .. }
            ) {
                errors.push(CompilerError::type_error(
                    format!(
                        "The {} of a range must be an integer, not {}",
                        role,
                        bound.expr_type.source_name(Some(self.symbol_table))
                    ),
                    Some(
                        "A range counts in integers: `iterate i in 1 to 10 step 2`; convert a value with `.toInteger()`"
                            .to_string(),
                    ),
                    Some(self.located(&Self::argument_location(bound, location))),
                ));
            }
        }
        // SEM004: a literal step of 0 never reaches the end (gap CF-05); a
        // step that is 0 at run time stops the program.
        if let Some(step) = tast_step.as_deref() {
            let literal_zero = match &step.kind {
                TastExpressionKind::Literal {
                    value: TastLiteral::Integer(0),
                } => true,
                TastExpressionKind::UnaryOperation {
                    operator: UnaryOperator::Negate,
                    operand,
                } => matches!(
                    operand.kind,
                    TastExpressionKind::Literal {
                        value: TastLiteral::Integer(0)
                    }
                ),
                _ => false,
            };
            if literal_zero {
                errors.push(CompilerError::Validation {
                    context: Box::new(
                        crate::error::ErrorContext::new(
                            "A range step cannot be 0: the loop would never reach its end"
                                .to_string(),
                            Some(
                                "Use a positive step to count up (`step 2`) or a negative one \
                                 to count down (`step -1`)"
                                    .to_string(),
                            ),
                            crate::error::ErrorType::Validation,
                            Some(self.located(&Self::argument_location(step, location))),
                        )
                        .with_severity(crate::error::ErrorSeverity::Error)
                        .with_error_code("SEM004"),
                    ),
                });
            }
        }
        self.errors.extend(errors);

        // The range is typed as a list of integers (of `integer:64` when a
        // bound or the step is one, so the loop variable holds every value);
        // the MIR/codegen generates actual range values
        // The loop variable is a plain `integer` (64-bit, decision 2.9).
        let element_type = ConcreteType::INTEGER;
        Ok((
            TastExpressionKind::Range {
                start: Box::new(tast_start),
                end: Box::new(tast_end),
                step: tast_step,
                inclusive: *inclusive,
            },
            ConcreteType::Array(Box::new(element_type)),
            location.clone(),
        ))
    }
}
