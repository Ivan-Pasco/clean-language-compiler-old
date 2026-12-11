//! What a test reports when it fails (testing.md "Test Output Format",
//! decision TST-06).
//!
//! The HIR lowers a one-line test `tested == expected` (and an
//! `assert tested == expected` line) to
//!
//! ```text
//! if not __test_equal(tested == expected)
//!     __test_fail = __test_detail()
//! ```
//!
//! [`TEST_EQUAL`] / [`ASSERT_EQUAL`] evaluate each side once, keep the two
//! values, and compare them with the ordinary `==`. [`TEST_DETAIL`] turns
//! the kept values into `expected <expected>, got <tested>`: a string is
//! shown quoted, a list or pairs map as its JSON text, an instance as its
//! `toString()`, an absent optional as `none`.
//!
//! [`TEST_EQUAL`]: crate::ast::TEST_EQUAL
//! [`ASSERT_EQUAL`]: crate::ast::ASSERT_EQUAL
//! [`TEST_DETAIL`]: crate::ast::TEST_DETAIL

use super::*;

impl MirBuilder {
    /// A read of `value_id` under a fresh name, typed `expr_type`: lets an
    /// already computed value take part in a lowering built from TAST.
    fn bind_test_value(
        context: &mut FunctionBuildContext,
        value_id: ValueId,
        expr_type: &ConcreteType,
        location: &SourceLocation,
    ) -> TastExpression {
        let name = format!("<test {}>", value_id.0);
        if let Some(scope) = context.scope_stack.first_mut() {
            scope.insert(name.clone(), value_id);
        }
        TastExpression {
            kind: TastExpressionKind::Variable {
                symbol_id: SymbolId(0),
                name,
            },
            expr_type: expr_type.clone(),
            location: location.clone(),
        }
    }

    /// `__test_equal(tested == expected)` / `__assert_equal(...)`: compare
    /// the two sides and keep them for the `__test_detail()` that follows.
    pub(super) fn build_test_equal(
        &mut self,
        context: &mut FunctionBuildContext,
        arguments: &[TastExpression],
        location: &SourceLocation,
    ) -> Result<ValueId, Vec<CompilerError>> {
        let [comparison] = arguments else {
            return Err(vec![CompilerError::codegen_error(
                "a test comparison takes one `==` expression".to_string(),
                None,
                Some(location.clone()),
            )]);
        };
        let TastExpressionKind::BinaryOperation {
            operator: BinaryOperator::Equal,
            left,
            right,
        } = &comparison.kind
        else {
            return Err(vec![CompilerError::codegen_error(
                "a test comparison takes one `==` expression".to_string(),
                None,
                Some(location.clone()),
            )]);
        };

        // A literal side is kept as written (the comparison lowerings look
        // for `none` and other literals); any other side is evaluated once,
        // left first, and read back from its value.
        let keep = |builder: &mut Self,
                    context: &mut FunctionBuildContext,
                    side: &TastExpression|
         -> Result<TastExpression, Vec<CompilerError>> {
            if matches!(side.kind, TastExpressionKind::Literal { .. }) {
                return Ok(side.clone());
            }
            let value = builder.build_expression(context, side)?;
            Ok(Self::bind_test_value(
                context,
                value,
                &side.expr_type,
                &side.location,
            ))
        };
        let tested = keep(self, context, left)?;
        let expected = keep(self, context, right)?;

        let equal = TastExpression {
            kind: TastExpressionKind::BinaryOperation {
                operator: BinaryOperator::Equal,
                left: Box::new(tested.clone()),
                right: Box::new(expected.clone()),
            },
            ..comparison.clone()
        };
        let result = self.build_expression(context, &equal)?;
        context.test_comparison = Some((tested, expected));
        Ok(result)
    }

    /// `__test_detail()`: `expected <expected>, got <tested>` for the last
    /// test comparison.
    pub(super) fn build_test_detail(
        &mut self,
        context: &mut FunctionBuildContext,
        location: &SourceLocation,
    ) -> Result<ValueId, Vec<CompilerError>> {
        let Some((tested, expected)) = context.test_comparison.clone() else {
            return Err(vec![CompilerError::codegen_error(
                "`__test_detail()` without a test comparison before it".to_string(),
                None,
                Some(location.clone()),
            )]);
        };
        let expected_text = self.build_test_display(context, &expected)?;
        let tested_text = self.build_test_display(context, &tested)?;
        let text = |value: &str| TastExpression {
            kind: TastExpressionKind::Literal {
                value: TastLiteral::String(value.to_string()),
            },
            expr_type: ConcreteType::String,
            location: location.clone(),
        };
        let concat = |left: TastExpression, right: TastExpression| TastExpression {
            kind: TastExpressionKind::BinaryOperation {
                operator: BinaryOperator::Add,
                left: Box::new(left),
                right: Box::new(right),
            },
            expr_type: ConcreteType::String,
            location: location.clone(),
        };
        let expected_text =
            Self::bind_test_value(context, expected_text, &ConcreteType::String, location);
        let tested_text =
            Self::bind_test_value(context, tested_text, &ConcreteType::String, location);
        let detail = concat(
            concat(concat(text("expected "), expected_text), text(", got ")),
            tested_text,
        );
        self.build_expression(context, &detail)
    }

    /// The text a failed test shows for one side of its comparison.
    fn build_test_display(
        &mut self,
        context: &mut FunctionBuildContext,
        side: &TastExpression,
    ) -> Result<ValueId, Vec<CompilerError>> {
        let location = &side.location;
        if let TastExpressionKind::Literal {
            value: TastLiteral::Null,
        } = side.kind
        {
            return self.build_test_text(context, "none", location);
        }
        let value = self.build_expression(context, side)?;
        match &side.expr_type {
            ConcreteType::Integer
            | ConcreteType::IntegerSized { .. }
            | ConcreteType::Number
            | ConcreteType::NumberSized { .. }
            | ConcreteType::Boolean
            | ConcreteType::Class { .. }
            | ConcreteType::Interface { .. } => {
                self.convert_value_to_string(context, value, &side.expr_type, location)
            }
            ConcreteType::Optional(_) => {
                // `none`, or the value's text.
                let shown = self.emit_value_text(context, value, &side.expr_type, location);
                let none = self.build_test_text(context, "none", location)?;
                let read = Self::bind_test_value(context, value, &side.expr_type, location);
                let is_none = TastExpression {
                    kind: TastExpressionKind::BinaryOperation {
                        operator: BinaryOperator::Equal,
                        left: Box::new(read),
                        right: Box::new(TastExpression {
                            kind: TastExpressionKind::Literal {
                                value: TastLiteral::Null,
                            },
                            expr_type: side.expr_type.clone(),
                            location: location.clone(),
                        }),
                    },
                    expr_type: ConcreteType::Boolean,
                    location: location.clone(),
                };
                let is_none = self.build_expression(context, &is_none)?;
                let result = ValueId(context.function.next_value_id);
                context.function.next_value_id += 1;
                self.register_temp_local(
                    context,
                    result,
                    MirType::Ptr(Box::new(MirType::U8)),
                    location.clone(),
                );
                self.add_instruction(
                    context,
                    MirInstruction {
                        dest: Some(result),
                        operation: MirOperation::Select {
                            condition: MirOperand::Value(is_none),
                            true_value: MirOperand::Value(none),
                            false_value: MirOperand::Value(shown),
                        },
                        location: location.clone(),
                    },
                );
                Ok(result)
            }
            // Text quoted, lists and pairs as JSON, `any` by what it holds.
            _ => Ok(self.emit_value_text(context, value, &side.expr_type, location)),
        }
    }

    fn build_test_text(
        &mut self,
        context: &mut FunctionBuildContext,
        text: &str,
        location: &SourceLocation,
    ) -> Result<ValueId, Vec<CompilerError>> {
        self.build_expression(
            context,
            &TastExpression {
                kind: TastExpressionKind::Literal {
                    value: TastLiteral::String(text.to_string()),
                },
                expr_type: ConcreteType::String,
                location: location.clone(),
            },
        )
    }
}
