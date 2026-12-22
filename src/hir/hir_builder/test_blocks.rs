//! Lowering `tests:` blocks: each test becomes a function that checks its
//! expected value or expected error.

use super::*;
use crate::ast::SourceLocation;
use crate::ast::{Expression, Statement, Value};
use crate::error::CompilerError;

impl HirBuilder {
    pub(super) fn test_variable(name: &str, loc: &SourceLocation) -> HirExpression {
        HirExpression::Variable {
            name: name.to_string(),
            location: loc.clone(),
        }
    }

    pub(super) fn test_assign(
        name: &str,
        value: HirExpression,
        loc: &SourceLocation,
    ) -> HirStatement {
        HirStatement::Assignment {
            target: HirLValue::Variable {
                name: name.to_string(),
                location: loc.clone(),
            },
            value,
            location: loc.clone(),
        }
    }

    pub(super) fn test_declare(
        name: &str,
        var_type: HirType,
        value: Value,
        loc: &SourceLocation,
    ) -> HirStatement {
        HirStatement::VariableDeclaration {
            name: name.to_string(),
            var_type,
            initializer: Some(HirExpression::Literal {
                value,
                location: loc.clone(),
            }),
            is_mutable: true,
            location: loc.clone(),
        }
    }

    pub(super) fn test_text(text: &str, loc: &SourceLocation) -> HirExpression {
        HirExpression::Literal {
            value: Value::String(text.to_string()),
            location: loc.clone(),
        }
    }

    /// `parts[0] + parts[1] + ...` (string concatenation).
    pub(super) fn test_concat(parts: Vec<HirExpression>, loc: &SourceLocation) -> HirExpression {
        let mut parts = parts.into_iter();
        let first = parts.next().unwrap_or_else(|| Self::test_text("", loc));
        parts.fold(first, |acc, part| HirExpression::BinaryOp {
            left: Box::new(acc),
            op: HirBinaryOp::Add,
            right: Box::new(part),
            location: loc.clone(),
        })
    }

    pub(super) fn test_call(
        function: &str,
        arguments: Vec<HirExpression>,
        loc: &SourceLocation,
    ) -> HirExpression {
        HirExpression::Call {
            function: function.to_string(),
            arguments,
            location: loc.clone(),
        }
    }

    pub(super) fn test_not(operand: HirExpression, loc: &SourceLocation) -> HirExpression {
        HirExpression::UnaryOp {
            op: HirUnaryOp::Not,
            operand: Box::new(operand),
            location: loc.clone(),
        }
    }

    pub(super) fn test_if(
        condition: HirExpression,
        statements: Vec<HirStatement>,
        loc: &SourceLocation,
    ) -> HirStatement {
        HirStatement::If {
            condition,
            then_branch: HirBlock {
                statements,
                location: loc.clone(),
            },
            else_branch: None,
            location: loc.clone(),
        }
    }

    /// `error "<message>"`: how a failure the test did not expect is shown.
    pub(super) fn unexpected_error_text(loc: &SourceLocation) -> HirExpression {
        Self::test_concat(
            vec![
                Self::test_text("error \"", loc),
                Self::test_call("__err_message", Vec::new(), loc),
                Self::test_text("\"", loc),
            ],
            loc,
        )
    }

    /// The `error("message")` an expected-failure test or assert compares
    /// with: its message, or `None` when the expected side is a value.
    pub(super) fn expected_error_message<'e>(
        expected: &'e Expression,
        what: &str,
        hint: &str,
        loc: &SourceLocation,
    ) -> Result<Option<&'e Expression>, CompilerError> {
        let Expression::Call(name, arguments, ..) = expected else {
            return Ok(None);
        };
        if name != "error" {
            return Ok(None);
        }
        let [message] = arguments.as_slice() else {
            return Err(CompilerError::semantic_error_with_code(
                format!("error(...) in {what} expects exactly one message"),
                Some(hint.to_string()),
                Some(loc.clone()),
                "SEM002",
            ));
        };
        Ok(Some(message))
    }

    /// Run `tested` in an error region and set `fail` to why it did not
    /// fail with `expected_message`, prefixed by `prefix`:
    ///
    /// ```text
    /// boolean <raised> = false
    /// string <message> = ""
    /// __err_region_begin()
    /// tested
    /// __err_region_end()
    /// if __err_take():
    ///     <raised> = true
    ///     <message> = __err_message()
    /// string <expected> = expected_message
    /// if not <raised>:
    ///     fail = prefix + "expected error \"" + <expected> + "\", got no error"
    /// if <raised> and <message> != <expected>:
    ///     fail = prefix + "expected error \"" + <expected> + "\", got error \"" + <message> + "\""
    /// ```
    pub(super) fn build_expected_error_check(
        &mut self,
        tested: &Expression,
        expected_message: &Expression,
        prefix: &str,
        loc: &SourceLocation,
    ) -> Result<Vec<HirStatement>, CompilerError> {
        let id = self.error_handler_counter;
        self.error_handler_counter += 1;
        let raised = format!("__test_raised_{id}");
        let message = format!("__test_message_{id}");
        let expected = format!("__test_expected_{id}");
        let tested = self.build_expression(tested)?;
        let expected_message = self.build_expression(expected_message)?;
        let handler = HirBlock {
            statements: vec![
                Self::test_assign(
                    &raised,
                    HirExpression::Literal {
                        value: Value::Boolean(true),
                        location: loc.clone(),
                    },
                    loc,
                ),
                Self::test_assign(
                    &message,
                    Self::test_call("__err_message", Vec::new(), loc),
                    loc,
                ),
            ],
            location: loc.clone(),
        };
        let wanted = |rest: Vec<HirExpression>| {
            let mut parts = vec![
                Self::test_text(&format!("{prefix}expected error \""), loc),
                Self::test_variable(&expected, loc),
            ];
            parts.extend(rest);
            Self::test_concat(parts, loc)
        };
        Ok(vec![
            Self::test_declare(&raised, HirType::Boolean, Value::Boolean(false), loc),
            Self::test_declare(&message, HirType::String, Value::String(String::new()), loc),
            Self::error_runtime_call("__err_region_begin", Vec::new(), loc),
            HirStatement::Expression {
                expression: tested,
                location: loc.clone(),
            },
            Self::error_runtime_call("__err_region_end", Vec::new(), loc),
            Self::error_handler_if(handler, loc),
            HirStatement::VariableDeclaration {
                name: expected.clone(),
                var_type: HirType::String,
                initializer: Some(expected_message),
                is_mutable: false,
                location: loc.clone(),
            },
            Self::test_if(
                Self::test_not(Self::test_variable(&raised, loc), loc),
                vec![Self::test_assign(
                    Self::TEST_FAIL,
                    wanted(vec![Self::test_text("\", got no error", loc)]),
                    loc,
                )],
                loc,
            ),
            Self::test_if(
                HirExpression::BinaryOp {
                    left: Box::new(Self::test_variable(&raised, loc)),
                    op: HirBinaryOp::And,
                    right: Box::new(HirExpression::BinaryOp {
                        left: Box::new(Self::test_variable(&message, loc)),
                        op: HirBinaryOp::NotEqual,
                        right: Box::new(Self::test_variable(&expected, loc)),
                        location: loc.clone(),
                    }),
                    location: loc.clone(),
                },
                vec![Self::test_assign(
                    Self::TEST_FAIL,
                    wanted(vec![
                        Self::test_text("\", got error \"", loc),
                        Self::test_variable(&message, loc),
                        Self::test_text("\"", loc),
                    ]),
                    loc,
                )],
                loc,
            ),
        ])
    }

    /// Build the body of an `expr == expected` test (testing.md). The
    /// test's function returns `""` when it passes and the reason it failed
    /// otherwise (TST-06):
    ///
    /// ```text
    /// string __test_fail = ""
    /// __err_region_begin()
    /// if not __test_equal(expr == expected)
    ///     __test_fail = __test_detail()      // "expected 16, got 8"
    /// __err_region_end()
    /// if __err_take():
    ///     __test_fail = "error \"" + __err_message() + "\""
    /// return __test_fail
    /// ```
    ///
    /// For `expr == error("message")` the test passes when `expr` raises an
    /// error with exactly that message (`build_expected_error_check`).
    pub(super) fn build_expression_test_body(
        &mut self,
        test_expression: &Expression,
        expected_value: &Expression,
        loc: SourceLocation,
    ) -> Result<HirBlock, CompilerError> {
        // A one-line test is not a statement, so an expression node without
        // a span of its own (a call) takes the test's line as its location.
        let outer = self.statement_location.replace(loc.clone());
        let body = self.build_expression_test_body_inner(test_expression, expected_value, loc);
        self.statement_location = outer;
        body
    }

    pub(super) fn build_expression_test_body_inner(
        &mut self,
        test_expression: &Expression,
        expected_value: &Expression,
        loc: SourceLocation,
    ) -> Result<HirBlock, CompilerError> {
        let mut statements = vec![Self::test_declare(
            Self::TEST_FAIL,
            HirType::String,
            Value::String(String::new()),
            &loc,
        )];

        if let Some(message) = Self::expected_error_message(
            expected_value,
            "a test",
            "Write `expr == error(\"message\")`",
            &loc,
        )? {
            statements.extend(self.build_expected_error_check(
                test_expression,
                message,
                "",
                &loc,
            )?);
            statements.push(HirStatement::Return {
                value: Some(Self::test_variable(Self::TEST_FAIL, &loc)),
                location: loc.clone(),
            });
            return Ok(HirBlock {
                statements,
                location: loc,
            });
        }

        let lhs = self.build_expression(test_expression)?;
        let rhs = self.build_expression(expected_value)?;
        statements.push(Self::error_runtime_call(
            "__err_region_begin",
            Vec::new(),
            &loc,
        ));
        statements.push(Self::test_if(
            Self::test_not(
                Self::test_call(
                    crate::ast::TEST_EQUAL,
                    vec![HirExpression::BinaryOp {
                        left: Box::new(lhs),
                        op: HirBinaryOp::Equal,
                        right: Box::new(rhs),
                        location: loc.clone(),
                    }],
                    &loc,
                ),
                &loc,
            ),
            vec![Self::test_assign(
                Self::TEST_FAIL,
                Self::test_call(crate::ast::TEST_DETAIL, Vec::new(), &loc),
                &loc,
            )],
            &loc,
        ));
        let handler = HirBlock {
            statements: vec![Self::test_assign(
                Self::TEST_FAIL,
                Self::unexpected_error_text(&loc),
                &loc,
            )],
            location: loc.clone(),
        };
        Ok(Self::finish_test_body(
            &mut statements,
            handler,
            Self::test_variable(Self::TEST_FAIL, &loc),
            &loc,
        ))
    }

    /// The message an `assert` line that does not hold raises inside its
    /// test: the test's error region catches it and the test fails with
    /// the reason the assert set in `__test_fail`.
    const ASSERT_FAILED_MESSAGE: &'static str = "assert failed";

    /// Lower `assert condition` in a test body (testing.md, TST-02 / TST-10):
    /// a false condition sets `__test_fail` to `assert <condition>` (plus
    /// `: expected X, got Y` for a `==` comparison) and raises inside the
    /// test's error region, so the rest of the body does not run and the
    /// test fails. `assert expression == error("m")` holds when the
    /// expression fails with exactly that message.
    pub(super) fn build_assert(
        &mut self,
        condition: &Expression,
        text: &str,
        loc: &SourceLocation,
    ) -> Result<Vec<HirStatement>, CompilerError> {
        let raise = || {
            Self::error_runtime_call(
                "__err_raise",
                vec![Self::test_text(Self::ASSERT_FAILED_MESSAGE, loc)],
                loc,
            )
        };
        let prefix = format!("assert {text}");

        if let Expression::Binary(tested, crate::ast::BinaryOperator::Equal, expected, ..) =
            condition
        {
            if let Some(message) = Self::expected_error_message(
                expected,
                "an assert",
                "Write `assert expression == error(\"message\")`",
                loc,
            )? {
                let mut statements =
                    self.build_expected_error_check(tested, message, &format!("{prefix}: "), loc)?;
                statements.push(Self::test_if(
                    HirExpression::BinaryOp {
                        left: Box::new(Self::test_variable(Self::TEST_FAIL, loc)),
                        op: HirBinaryOp::NotEqual,
                        right: Box::new(Self::test_text("", loc)),
                        location: loc.clone(),
                    },
                    vec![raise()],
                    loc,
                ));
                return Ok(statements);
            }
            let lhs = self.build_expression(tested)?;
            let rhs = self.build_expression(expected)?;
            return Ok(vec![Self::test_if(
                Self::test_not(
                    Self::test_call(
                        crate::ast::ASSERT_EQUAL,
                        vec![HirExpression::BinaryOp {
                            left: Box::new(lhs),
                            op: HirBinaryOp::Equal,
                            right: Box::new(rhs),
                            location: loc.clone(),
                        }],
                        loc,
                    ),
                    loc,
                ),
                vec![
                    Self::test_assign(
                        Self::TEST_FAIL,
                        Self::test_concat(
                            vec![
                                Self::test_text(&format!("{prefix}: "), loc),
                                Self::test_call(crate::ast::TEST_DETAIL, Vec::new(), loc),
                            ],
                            loc,
                        ),
                        loc,
                    ),
                    raise(),
                ],
                loc,
            )]);
        }
        let holds = self.build_expression(condition)?;
        Ok(vec![Self::test_if(
            Self::test_not(holds, loc),
            vec![
                Self::test_assign(Self::TEST_FAIL, Self::test_text(&prefix, loc), loc),
                raise(),
            ],
            loc,
        )])
    }

    /// The body of a body-form test: its statements inside the test's error
    /// region. An `assert` that does not hold sets `__test_fail` and raises;
    /// any other failure reaches the handler with `__test_fail` still empty
    /// and is shown as `error "<message>"`. Reaching the end passes.
    pub(super) fn build_body_test(
        &mut self,
        statements: &[Statement],
        loc: SourceLocation,
    ) -> Result<HirBlock, CompilerError> {
        let outer = self.in_test_body;
        self.in_test_body = true;
        let body = self.build_block(statements);
        self.in_test_body = outer;
        let body = body?;
        let mut lowered = vec![
            Self::test_declare(
                Self::TEST_FAIL,
                HirType::String,
                Value::String(String::new()),
                &loc,
            ),
            Self::error_runtime_call("__err_region_begin", Vec::new(), &loc),
        ];
        lowered.extend(body.statements);
        let handler = HirBlock {
            statements: vec![Self::test_if(
                HirExpression::BinaryOp {
                    left: Box::new(Self::test_variable(Self::TEST_FAIL, &loc)),
                    op: HirBinaryOp::Equal,
                    right: Box::new(Self::test_text("", &loc)),
                    location: loc.clone(),
                },
                vec![Self::test_assign(
                    Self::TEST_FAIL,
                    Self::unexpected_error_text(&loc),
                    &loc,
                )],
                &loc,
            )],
            location: loc.clone(),
        };
        Ok(Self::finish_test_body(
            &mut lowered,
            handler,
            Self::test_variable(Self::TEST_FAIL, &loc),
            &loc,
        ))
    }

    /// Close a test's error region, run `handler` when an error reached it
    /// and return `result`.
    pub(super) fn finish_test_body(
        statements: &mut Vec<HirStatement>,
        handler: HirBlock,
        result: HirExpression,
        loc: &SourceLocation,
    ) -> HirBlock {
        statements.push(Self::error_runtime_call(
            "__err_region_end",
            Vec::new(),
            loc,
        ));
        statements.push(Self::error_handler_if(handler, loc));
        statements.push(HirStatement::Return {
            value: Some(result),
            location: loc.clone(),
        });
        HirBlock {
            statements: std::mem::take(statements),
            location: loc.clone(),
        }
    }
}
