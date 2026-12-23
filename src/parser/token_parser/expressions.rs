//! Expression parsing methods for the token-driven parser.
//!
//! This module contains all expression-related parsing for `TokenParser`:
//! - Primary expressions (literals, variables, array/pairs literals, conditionals)
//! - Operator precedence chain: on_error → default → logical_or → logical_and →
//!   comparison → term → factor → power → unary → postfix → primary
//! - String interpolation

use super::TokenParser;
use crate::ast::{BinaryOperator, Expression, OpLocation, SourceLocation, StringPart, Value};
use crate::error::CompilerError;
use crate::lexer::specification_token::TokenKind;

impl TokenParser {
    pub(super) fn parse_expression(&mut self) -> Result<Expression, CompilerError> {
        self.parse_on_error()
    }

    // Parse onError expressions: expr onError fallback
    // OnError has lowest precedence (below default/null-coalescing)
    // Supports chaining: a onError b onError c = (a onError b) onError c (left-associative)
    pub(super) fn parse_on_error(&mut self) -> Result<Expression, CompilerError> {
        let mut expr = self.parse_default()?;

        // Support chained onError expressions with a while loop
        while self.check(&TokenKind::OnError) {
            // Peek ahead to see if this is onError: (block) or onError expr
            let saved_cursor = self.cursor;
            self.bump(); // consume onError
            self.skip_whitespace();

            // `onError:` + block and `onError <statement>` are handled at
            // statement level (grammar.ebnf on_error_block,
            // on_error_statement): back up and stop here.
            if self.check(&TokenKind::Colon) || self.at_on_error_handler_statement() {
                self.cursor = saved_cursor; // restore cursor to before onError
                break;
            }

            // Otherwise, parse fallback expression
            let fallback = self.parse_default()?;
            let location = self.current().location.clone();

            expr = Expression::OnError {
                expression: Box::new(expr),
                fallback: Box::new(fallback),
                location,
            };
        }

        Ok(expr)
    }

    /// Whether the token after `onError` starts a handler statement
    /// (grammar.ebnf `on_error_handler_statement`) rather than a fallback
    /// value. `error(...)` raises; a bare `error` is the raised message,
    /// a fallback value (`x onError error`).
    pub(super) fn at_on_error_handler_statement(&self) -> bool {
        match self.current_kind() {
            TokenKind::Print | TokenKind::Return | TokenKind::Break | TokenKind::Continue => true,
            TokenKind::Error => matches!(self.peek_kind(), Some(TokenKind::LeftParen)),
            _ => false,
        }
    }

    // Parse default (null-coalescing) expressions: lhs default rhs
    // Priority: level 1 (spec grammar.ebnf line 214)
    // Sits between onError (lowest) and logical_or.
    // Left-associative: a default b default c = (a default b) default c
    pub(super) fn parse_default(&mut self) -> Result<Expression, CompilerError> {
        let mut expr = self.parse_logical_or()?;

        while self.check(&TokenKind::Default) {
            let op_token = self.bump(); // consume "default"
            self.skip_whitespace();
            let right = self.parse_logical_or()?;
            expr = Expression::Binary(
                Box::new(expr),
                BinaryOperator::Default,
                Box::new(right),
                OpLocation::at(op_token.location),
            );
        }

        Ok(expr)
    }

    // NOTE: Add logical OR operator support (lowest precedence)
    pub(super) fn parse_logical_or(&mut self) -> Result<Expression, CompilerError> {
        let mut expr = self.parse_logical_and()?;

        while self.check(&TokenKind::Or) {
            let op_token = self.bump();
            self.skip_whitespace();
            let right = self.parse_logical_and()?;
            expr = Expression::Binary(
                Box::new(expr),
                BinaryOperator::Or,
                Box::new(right),
                OpLocation::at(op_token.location),
            );
        }

        Ok(expr)
    }

    // NOTE: Add logical AND operator support
    pub(super) fn parse_logical_and(&mut self) -> Result<Expression, CompilerError> {
        let mut expr = self.parse_comparison()?;

        while self.check(&TokenKind::And) {
            let op_token = self.bump();
            self.skip_whitespace();
            let right = self.parse_comparison()?;
            expr = Expression::Binary(
                Box::new(expr),
                BinaryOperator::And,
                Box::new(right),
                OpLocation::at(op_token.location),
            );
        }

        Ok(expr)
    }

    /// Equality: `==`, `!=`, `is`, `isnt`. One level below the ordering
    /// comparisons, so `a == b < c` is `a == (b < c)` (decision 1.2, EXP-02).
    pub(super) fn parse_comparison(&mut self) -> Result<Expression, CompilerError> {
        let mut expr = self.parse_relational()?;

        while matches!(
            self.current_kind(),
            TokenKind::Equal | TokenKind::NotEqual | TokenKind::Is | TokenKind::Isnt
        ) {
            let op_token = self.bump();
            self.skip_whitespace();

            // grammar.ebnf `comparison_op` has `is` and `isnt` but no `is not`.
            // Reject the pair instead of reading it as `x is (not y)`, which
            // is almost never what was meant.
            if op_token.kind == TokenKind::Is && self.check(&TokenKind::Not) {
                return Err(self.unsupported_syntax_error(
                    "`is not` is not a Clean Language operator: write `x isnt y` \
                     (or `x is (not y)` to compare with a negated value)"
                        .to_string(),
                    "if value isnt none\n\tprint(\"present\")",
                ));
            }

            // `a isnt b` is `not (a is b)` (expressions.md, decision 1.3):
            // the same identity comparison or type test, negated.
            if op_token.kind == TokenKind::Isnt {
                let right = self.parse_relational()?;
                expr = Expression::Unary(
                    crate::ast::UnaryOperator::Not,
                    Box::new(Expression::Binary(
                        Box::new(expr),
                        BinaryOperator::Is,
                        Box::new(right),
                        OpLocation::at(op_token.location.clone()),
                    )),
                );
                continue;
            }

            let op = match &op_token.kind {
                TokenKind::Equal => BinaryOperator::Equal,
                TokenKind::NotEqual => BinaryOperator::NotEqual,
                TokenKind::Is => BinaryOperator::Is,
                _ => unreachable!(),
            };

            let right = self.parse_relational()?;
            if matches!(op, BinaryOperator::Equal | BinaryOperator::NotEqual) {
                self.check_none_comparison(
                    &expr,
                    &right,
                    matches!(op, BinaryOperator::Equal),
                    &op_token.location,
                )?;
            }
            expr = Expression::Binary(
                Box::new(expr),
                op,
                Box::new(right),
                OpLocation::at(op_token.location.clone()),
            );
        }

        Ok(expr)
    }

    /// Ordering comparisons: `<`, `>`, `<=`, `>=` (one level above equality).
    fn parse_relational(&mut self) -> Result<Expression, CompilerError> {
        let mut expr = self.parse_term()?;

        while matches!(
            self.current_kind(),
            TokenKind::Less | TokenKind::Greater | TokenKind::LessEqual | TokenKind::GreaterEqual
        ) {
            let op_token = self.bump();
            self.skip_whitespace();
            let op = match &op_token.kind {
                TokenKind::Less => BinaryOperator::Less,
                TokenKind::Greater => BinaryOperator::Greater,
                TokenKind::LessEqual => BinaryOperator::LessEqual,
                TokenKind::GreaterEqual => BinaryOperator::GreaterEqual,
                _ => unreachable!(),
            };
            let right = self.parse_term()?;
            expr = Expression::Binary(
                Box::new(expr),
                op,
                Box::new(right),
                OpLocation::at(op_token.location.clone()),
            );
        }

        Ok(expr)
    }

    pub(super) fn parse_term(&mut self) -> Result<Expression, CompilerError> {
        let mut expr = self.parse_factor()?;

        while matches!(self.current_kind(), TokenKind::Plus | TokenKind::Minus) {
            let op_token = self.bump();
            self.skip_whitespace();
            let right = self.parse_factor()?;

            let op = match &op_token.kind {
                TokenKind::Plus => BinaryOperator::Add,
                TokenKind::Minus => BinaryOperator::Subtract,
                _ => unreachable!(),
            };

            expr = Expression::Binary(
                Box::new(expr),
                op,
                Box::new(right),
                OpLocation::at(op_token.location.clone()),
            );
        }

        Ok(expr)
    }

    pub(super) fn parse_factor(&mut self) -> Result<Expression, CompilerError> {
        let mut expr = self.parse_unary()?;

        while matches!(
            self.current_kind(),
            TokenKind::Multiply | TokenKind::Divide | TokenKind::Modulo
        ) {
            let op_token = self.bump();
            self.skip_whitespace();
            let right = self.parse_unary()?;

            let op = match &op_token.kind {
                TokenKind::Multiply => BinaryOperator::Multiply,
                TokenKind::Divide => BinaryOperator::Divide,
                TokenKind::Modulo => BinaryOperator::Modulo,
                _ => unreachable!(),
            };

            expr = Expression::Binary(
                Box::new(expr),
                op,
                Box::new(right),
                OpLocation::at(op_token.location.clone()),
            );
        }

        Ok(expr)
    }

    /// `^` binds tighter than unary minus and `not`: `-2 ^ 2` is `-(2 ^ 2)`,
    /// -4 (decision 1.1, EXP-01). Right associative; the exponent may itself
    /// be negated (`2 ^ -1`).
    pub(super) fn parse_power(&mut self) -> Result<Expression, CompilerError> {
        let expr = self.parse_postfix()?;

        if self.check(&TokenKind::Power) {
            let op_token = self.bump();
            self.skip_whitespace();
            // Right associative - recursively parse the right side
            let right = self.parse_unary()?;
            return Ok(Expression::Binary(
                Box::new(expr),
                BinaryOperator::Power,
                Box::new(right),
                OpLocation::at(op_token.location),
            ));
        }

        Ok(expr)
    }

    // NOTE: Add unary operator support (not, unary -)
    pub(super) fn parse_unary(&mut self) -> Result<Expression, CompilerError> {
        match self.current_kind() {
            TokenKind::Not => {
                let _op_token = self.bump();
                self.skip_whitespace();
                let operand = self.parse_unary()?; // Right-recursive for multiple unary ops
                Ok(Expression::Unary(
                    crate::ast::UnaryOperator::Not,
                    Box::new(operand),
                ))
            }
            TokenKind::Minus => {
                let _op_token = self.bump();
                self.skip_whitespace();
                // `-9223372036854775808`: the lexer reads the magnitude 2^63
                // as i64::MIN, which is the value of the whole literal.
                if matches!(self.current_kind(), TokenKind::IntegerLiteral(i64::MIN))
                    && !matches!(
                        self.peek_kind(),
                        Some(
                            TokenKind::Dot
                                | TokenKind::LeftParen
                                | TokenKind::LeftBracket
                                | TokenKind::Bang
                                | TokenKind::Power
                        )
                    )
                {
                    self.bump();
                    return Ok(Expression::Literal(Value::Integer(i64::MIN)));
                }
                let operand = self.parse_unary()?;
                Ok(Expression::Unary(
                    crate::ast::UnaryOperator::Negate,
                    Box::new(operand),
                ))
            }
            TokenKind::Plus => {
                // 06-expressions.md §Operator Precedence: there is no unary
                // plus (grammar.ebnf unary_op is `not` and `-`); spec
                // decision C4.
                use crate::error::ErrorContext;
                Err(CompilerError::Syntax {
                    context: Box::new(
                        ErrorContext::new(
                            "There is no unary plus: `+x` is not an expression".to_string(),
                            Some("Write `x` instead of `+x`".to_string()),
                            Some(self.current().location.clone()),
                        )
                        .with_error_code("SYN002"),
                    ),
                })
            }
            _ => self.parse_power(),
        }
    }

    /// Check whether the current position looks like the start of a named argument:
    /// `identifier ":"` where the colon is NOT followed by another colon (`::` is a
    /// different construct).  Must only be called while inside call parentheses
    /// (`paren_depth > 0`).
    fn is_named_arg_start(&self) -> bool {
        // Current token must be an identifier or a contextual keyword that is allowed
        // as a parameter name.
        let is_name = matches!(self.current_kind(), TokenKind::Identifier(_))
            || Self::is_contextual_name(self.current_kind());
        if !is_name {
            return false;
        }

        // The very next token (no whitespace between `name` and `:`) must be Colon.
        // We use look_ahead(1) because the lexer does not emit whitespace tokens on
        // a single line — there is nothing between `name` and `:`.
        let next = self.look_ahead(1);
        matches!(next.kind, TokenKind::Colon)
    }

    /// Parse a single call argument, producing either a plain expression or a
    /// `NamedArgBinding { label, value }` when the argument uses the `label: expr`
    /// syntax (grammar.ebnf: `named_argument`).
    fn parse_call_argument(&mut self) -> Result<Expression, CompilerError> {
        if self.is_named_arg_start() {
            // Consume the label identifier.
            let label_token = self.bump();
            let label = label_token.text.clone();
            let location: SourceLocation = label_token.location.clone();

            // Consume the colon.
            self.expect(&TokenKind::Colon)?;
            self.skip_whitespace();

            // Parse the argument value expression.
            let value = self.parse_expression()?;

            Ok(Expression::NamedArgBinding {
                label,
                value: Box::new(value),
                location,
            })
        } else {
            self.parse_expression()
        }
    }

    pub(super) fn parse_postfix(&mut self) -> Result<Expression, CompilerError> {
        let primary_location = self.current().location.clone();
        let mut expr = self.parse_primary()?;

        // Handle postfix operations: function calls and member access
        loop {
            self.skip_whitespace();

            match self.current_kind() {
                TokenKind::LeftParen => {
                    // Function call: identifier(args) or method call: expr.method(args)
                    let call_location = self.current().location.clone();
                    self.bump(); // consume (
                    self.paren_depth += 1; // Track that we're inside call parentheses
                    self.skip_whitespace();

                    let mut arguments = Vec::new();
                    if !self.check(&TokenKind::RightParen) {
                        loop {
                            arguments.push(self.parse_call_argument()?);
                            self.skip_whitespace();

                            if !self.eat(&TokenKind::Comma) {
                                break;
                            }
                            self.skip_whitespace();
                        }
                    }

                    self.expect_closing(&TokenKind::RightParen, &call_location)?;
                    self.paren_depth -= 1; // Exit call parentheses

                    // Convert expression to function call or method call
                    expr = match expr {
                        Expression::Variable(name, written) => {
                            // Special case: base() calls in constructors
                            if name == "base" {
                                Expression::BaseCall {
                                    arguments,
                                    location: call_location.clone(),
                                }
                            } else {
                                self.check_print_alias(&name, arguments.len(), &primary_location)?;
                                Expression::Call(name, arguments, written)
                            }
                        }
                        Expression::PropertyAccess {
                            object,
                            property,
                            location,
                        } => {
                            // `math.pi()`: a constant is a value, `math.pi`
                            // (decision STD-01).
                            if arguments.is_empty()
                                && matches!(object.as_ref(), Expression::Variable(n, ..) if n == "math")
                                && matches!(property.as_str(), "pi" | "e" | "tau")
                            {
                                self.check_math_constant_call(&property, &location)?;
                            }
                            // Method call: object.method(args)
                            Expression::MethodCall {
                                object,
                                method: property,
                                arguments,
                                location,
                            }
                        }
                        _ => {
                            return Err(CompilerError::parse_error(
                                "Function calls must be on identifiers or property access"
                                    .to_string(),
                                Some(call_location),
                                None,
                            ))
                        }
                    };
                }
                TokenKind::Dot => {
                    // Member access: expr.property (might be followed by () for method call)
                    // Any keyword is a property/method name after `.`
                    // (grammar.ebnf `member_name`: `logical.and`, `x.require()`).
                    let dot_location = self.current().location.clone();
                    self.bump(); // consume .
                    self.skip_whitespace();

                    let property_token = self.expect_member_name()?;
                    let property = property_token.text.clone();

                    // Create PropertyAccess for now
                    // If next token is (, it will be converted to MethodCall in next iteration
                    expr = Expression::PropertyAccess {
                        object: Box::new(expr),
                        property,
                        location: dot_location,
                    };
                }
                TokenKind::LeftBracket => {
                    // Array/List indexing: expr[index]
                    let open = self.current().location.clone();
                    self.bump(); // consume [
                    self.skip_whitespace();

                    let index = self.parse_expression()?;
                    self.skip_whitespace();

                    self.expect_closing(&TokenKind::RightBracket, &open)?;

                    expr = Expression::ListAccess(Box::new(expr), Box::new(index));
                }
                TokenKind::Bang => {
                    // Postfix `!` (required / non-null assertion) — spec grammar.ebnf line 235.
                    // `value!` traps at runtime if value is null; otherwise returns value unchanged.
                    self.bump(); // consume !
                    expr = Expression::Unary(
                        crate::ast::UnaryOperator::RequiredAssert,
                        Box::new(expr),
                    );
                }
                TokenKind::Colon => {
                    // Detect ORM block form: `Model.verb:` followed by an indented body of
                    // sub-clauses (`join:`, `where:`, `order:`, ...).
                    //
                    // This arm only fires when the current expression is a `PropertyAccess`
                    // whose object is a plain `Variable` (i.e., exactly `Identifier.identifier:`).
                    // In all other contexts (named-arg labels, type annotations, etc.) the `:` is
                    // NOT consumed here — we break out of the postfix loop so the outer parser
                    // can handle it.
                    //
                    // Look ahead past the `:` to decide whether a block follows:
                    let is_block_form = {
                        let mut idx = self.cursor + 1; // token after ':'
                        let len = self.tokens.len();
                        while idx < len
                            && matches!(
                                self.tokens[idx].kind,
                                TokenKind::Newline
                                    | TokenKind::Comment(_)
                                    | TokenKind::BlockComment(_)
                            )
                        {
                            idx += 1;
                        }
                        idx < len && matches!(self.tokens[idx].kind, TokenKind::Indent(_))
                    };

                    if is_block_form {
                        // Only handle the simple `Variable.property:` form — anything more
                        // complex is left for the outer statement parser.
                        // `Variable.property:` (`User.find:`, `db.query:`) and the
                        // call form `Variable.method(Type, ...):` whose arguments
                        // are type names (`db.queryAs(Item):`, frame-data.ebnf §8);
                        // the call form's verb keeps its arguments:
                        // `queryAs(Item)`.
                        let orm_query = match &expr {
                            Expression::PropertyAccess {
                                object,
                                property,
                                location,
                            } => match object.as_ref() {
                                Expression::Variable(model_name, ..) => {
                                    Some((model_name.clone(), property.clone(), location.clone()))
                                }
                                _ => None,
                            },
                            Expression::MethodCall {
                                object,
                                method,
                                arguments,
                                location,
                            } => {
                                let type_names: Option<Vec<&str>> = arguments
                                    .iter()
                                    .map(|a| match a {
                                        Expression::Variable(name, ..) => Some(name.as_str()),
                                        _ => None,
                                    })
                                    .collect();
                                match (object.as_ref(), type_names) {
                                    (Expression::Variable(model_name, ..), Some(names))
                                        if !names.is_empty() =>
                                    {
                                        Some((
                                            model_name.clone(),
                                            format!("{}({})", method, names.join(", ")),
                                            location.clone(),
                                        ))
                                    }
                                    _ => None,
                                }
                            }
                            _ => None,
                        };

                        if let Some((model, verb, loc)) = orm_query {
                            self.bump(); // consume ':'
                            self.eat(&TokenKind::Newline);
                            self.skip_whitespace();

                            let block_indent_level = self.current_indent_level_or(1);

                            let content = self.extract_block_content_raw(block_indent_level);

                            expr = Expression::OrmQuery {
                                model,
                                verb,
                                content,
                                location: loc,
                            };
                            break; // ORM block fully consumed — exit postfix loop
                        }
                    }
                    // Not an ORM block form (or complex receiver) — leave ':' unconsumed
                    // so the outer context (named-arg list, variable decl, etc.) can handle it.
                    break;
                }
                _ => break,
            }
        }

        Ok(expr)
    }

    pub(super) fn parse_primary(&mut self) -> Result<Expression, CompilerError> {
        match self.current_kind() {
            // `-9223372036854775808` is handled in parse_unary; the bare
            // magnitude 2^63 is above i64::MAX, an `integer:64u` literal.
            TokenKind::IntegerLiteral(i64::MIN) => {
                self.bump();
                Ok(Expression::Literal(Value::UnsignedInteger(1u64 << 63)))
            }
            TokenKind::UnsignedIntegerLiteral(n) => {
                let value = *n;
                self.bump();
                Ok(Expression::Literal(Value::UnsignedInteger(value)))
            }
            TokenKind::IntegerLiteral(n) => {
                let value = *n;
                self.bump();
                Ok(Expression::Literal(Value::Integer(value)))
            }
            TokenKind::NumberLiteral(n) => {
                let value = *n;
                self.bump();
                Ok(Expression::Literal(Value::Number(value)))
            }
            TokenKind::StringLiteral(s) => {
                let value = s.clone();
                let token = self.bump();
                self.check_literal_braces(&token.location)?;
                Ok(Expression::Literal(Value::String(value)))
            }
            TokenKind::InterpolationStart => {
                // Parse string interpolation: "Hello {name}!"
                let location = self.current().location.clone();
                self.check_literal_braces(&location)?;
                self.parse_string_interpolation()
            }
            TokenKind::True => {
                self.bump();
                Ok(Expression::Literal(Value::Boolean(true)))
            }
            TokenKind::False => {
                self.bump();
                Ok(Expression::Literal(Value::Boolean(false)))
            }
            // null-support - None literal parsing
            TokenKind::None => {
                let token = self.bump();
                self.check_null_spelling(&token.text, &token.location)?;
                Ok(Expression::Literal(Value::None))
            }
            TokenKind::Identifier(_) => {
                let name_token = self.expect_identifier()?;
                let name = name_token.text.clone();
                Ok(Expression::variable_at(name, name_token.location))
            }
            // A class member named `start` read by its plain name
            // (decision 2.12, batch 2): `start` not followed by a call.
            TokenKind::Start
                if !matches!(self.peek_kind(), Some(TokenKind::Identifier(_)))
                    && !self.peek_kind().is_some_and(Self::is_contextual_name) =>
            {
                let token = self.bump();
                Ok(Expression::variable_at(token.text, token.location))
            }
            TokenKind::Start => {
                // `start f()` is only the value of a `later` declaration
                // (ASY-08), which reads it itself; anywhere else it is the
                // old form and the call runs right away.
                let location = self.current().location.clone();
                self.bump(); // consume 'start'
                self.skip_whitespace();
                let expression = Box::new(self.parse_expression()?);
                // Reported once the value parsed: a plugin's own statement
                // that starts with the word (frame.canvas `start animState
                // "fly"`) is not this form.
                if matches!(
                    expression.as_ref(),
                    Expression::Call(..)
                        | Expression::MethodCall { .. }
                        | Expression::NamespaceCall { .. }
                ) {
                    self.check_start_outside_later(&location);
                }
                Ok(Expression::StartExpression {
                    expression,
                    location,
                })
            }
            // `later` only starts a statement (grammar.ebnf `later_assignment`).
            TokenKind::Later => Err(self.unsupported_syntax_error(
                "`later` is not an expression: declare the deferred value with \
                 `later name = start f()`"
                    .to_string(),
                "later result = start fetch()\nprint(result)",
            )),
            // `error` as a value: the failure in an `onError` handler (its
            // location lets `cln migrate` rewrite `error` → `error.message`).
            // (`error(...)` is the raise call, parsed with the names below.)
            TokenKind::Error if !matches!(self.peek_kind(), Some(TokenKind::LeftParen)) => {
                let token = self.bump();
                Ok(Expression::ErrorVariable {
                    location: token.location,
                })
            }
            // Contextual keywords used as names (variables, class/type names).
            kind if Self::is_contextual_name(kind) => {
                let token = self.bump();
                // Keep the token text so `Test` stays `Test`, not `test`.
                Ok(Expression::variable_at(token.text, token.location))
            }
            // `this` is reserved and unused (grammar.ebnf): members are named
            // directly.
            TokenKind::This => Err(self.unsupported_syntax_error(
                crate::parser::THIS_NOT_USED_MESSAGE.to_string(),
                crate::parser::THIS_NOT_USED_HELP,
            )),
            TokenKind::LeftParen => {
                let open = self.current().location.clone();
                self.bump();
                self.paren_depth += 1; // Track that we're inside parentheses
                self.skip_whitespace();
                let expr = self.parse_expression()?;
                self.skip_whitespace();
                self.expect_closing(&TokenKind::RightParen, &open)?;
                self.paren_depth -= 1; // Exit parentheses
                Ok(expr)
            }
            TokenKind::LeftBracket => {
                // grammar.ebnf 1.4.0: line breaks are allowed inside [ ]. Layout
                // tokens are skipped while the literal is open, like ( ) and { }.
                self.brace_depth += 1;
                let list = self.parse_list_literal();
                self.brace_depth -= 1;
                list
            }
            TokenKind::If => {
                // Parse conditional expression: if condition then value else value
                let if_token = self.bump(); // consume 'if'
                let mut location = if_token.location.clone();
                // Decision 1.7: `if` is a statement only. Under `cln migrate`
                // the location links the expression to its type.
                let error = super::old_forms::old_form_error(
                    "SYN002",
                    "`if c then a else b` is not an expression: set a variable in an `if` statement"
                        .to_string(),
                    "string label\nif done\n\tlabel = \"yes\"\nelse\n\tlabel = \"no\"",
                    location.clone(),
                );
                if !crate::migrate::collector::active()
                    && crate::migrate::rules::enforced("if-expression")
                {
                    return Err(error);
                }
                let id = crate::migrate::collector::next_id();
                crate::migrate::collector::record(
                    "if-expression",
                    location.clone(),
                    crate::migrate::collector::SiteKind::IfExpression { id },
                );
                if crate::migrate::collector::active() {
                    location = SourceLocation {
                        line: id,
                        column: 0,
                        file: super::old_forms::MIGRATE_IF_FILE.to_string(),
                        byte_start: None,
                        byte_end: None,
                    };
                }
                self.skip_whitespace();

                // Parse condition - use comparison level to avoid parsing "then" as part of condition
                let condition = Box::new(self.parse_comparison()?);
                self.skip_whitespace();

                // Expect 'then' keyword (identifier)
                if let TokenKind::Identifier(id) = self.current_kind() {
                    if id != "then" {
                        return Err(CompilerError::parse_error(
                            format!("Expected 'then' after if condition, found '{}'", id),
                            Some(self.current().location.clone()),
                            None,
                        ));
                    }
                    self.bump(); // consume 'then'
                } else {
                    return Err(CompilerError::parse_error(
                        format!(
                            "Expected 'then' after if condition, found {:?}",
                            self.current_kind()
                        ),
                        Some(self.current().location.clone()),
                        None,
                    ));
                }
                self.skip_whitespace();

                // Parse then expression - use comparison level to avoid parsing "else" as part of then expression
                let then_expr = Box::new(self.parse_comparison()?);
                self.skip_whitespace();

                // Expect 'else' keyword (TokenKind::Else)
                if !self.check(&TokenKind::Else) {
                    return Err(CompilerError::parse_error(
                        format!(
                            "Expected 'else' after then expression, found {:?}",
                            self.current_kind()
                        ),
                        Some(self.current().location.clone()),
                        None,
                    ));
                }
                self.bump(); // consume 'else'
                self.skip_whitespace();

                // Parse else expression - can be full expression since this is the last part
                let else_expr = Box::new(self.parse_comparison()?);

                Ok(Expression::Conditional {
                    condition,
                    then_expr,
                    else_expr,
                    location,
                })
            }
            TokenKind::LeftBrace => {
                // Parse object literal: { key: expr, key2: expr2 } (identifier or string keys).
                // Field values are preserved as full Expression nodes — variables, calls,
                // binary ops, etc. — instead of being stringified.
                // See ANON-OBJ-LITERAL-NOT-EVALUATED.
                let literal_location = self.current().location.clone();
                self.bump(); // consume '{'
                self.brace_depth += 1;
                self.skip_whitespace();

                let mut fields: Vec<(Value, Expression)> = Vec::new();

                // Check for empty object literal
                if matches!(self.current_kind(), TokenKind::RightBrace) {
                    self.bump(); // consume '}'
                    self.brace_depth -= 1;
                    return Ok(Expression::ObjectLiteral {
                        fields,
                        location: literal_location,
                    });
                }

                // Parse key-value pairs
                loop {
                    // A key is a bare name, or quoted text when it is not a
                    // valid name (decision 2.9).
                    if let Some(key) = self.check_pairs_key()? {
                        fields.push((Value::String(key), {
                            self.skip_whitespace();
                            self.expect(&TokenKind::Colon)?;
                            self.skip_whitespace();
                            self.parse_expression()?
                        }));
                        self.skip_whitespace();
                        if matches!(self.current_kind(), TokenKind::Comma) {
                            self.bump();
                            self.skip_whitespace();
                            continue;
                        }
                        break;
                    }
                    // Parse key — a quoted text or a bare name
                    let key_expr = self.parse_expression()?;
                    let key = match key_expr {
                        Expression::Literal(val) => val,
                        // Identifier keys (bare names like `page_title:`) become string keys
                        Expression::Variable(name, ..) => Value::String(name),
                        _ => {
                            return Err(CompilerError::parse_error(
                                "A pairs key is a name, or quoted text when it is not a valid name"
                                    .to_string(),
                                Some(self.current().location.clone()),
                                None,
                            ));
                        }
                    };

                    self.skip_whitespace();

                    // Expect colon
                    self.expect(&TokenKind::Colon)?;
                    self.skip_whitespace();

                    // Parse value — any expression (variable, literal, call, binary, etc.)
                    let value_expr = self.parse_expression()?;

                    fields.push((key, value_expr));
                    self.skip_whitespace();

                    if matches!(self.current_kind(), TokenKind::Comma) {
                        self.bump(); // consume ','
                        self.skip_whitespace();
                    } else {
                        break;
                    }
                }

                self.expect_closing(&TokenKind::RightBrace, &literal_location)?;
                self.brace_depth -= 1;
                Ok(Expression::ObjectLiteral {
                    fields,
                    location: literal_location,
                })
            }
            // A line break that changes the indentation inside an expression
            // that is not wrapped in ( ), [ ] or { } (spec 06-expressions).
            TokenKind::Indent(_) | TokenKind::Dedent(_) => {
                // Decision 1.10 (EXP-03): a line break outside brackets is SYN002.
                // The error points at the last token of the broken line (the
                // `+` of `return v +`), and the cursor goes back to just after
                // it, so the line break and the block's layout stay for the
                // enclosing block: the next declaration is not read as part
                // of this expression (#203).
                let location = match self.rewind_to_last_significant() {
                    Some(location) => location,
                    None => self.current().location.clone(),
                };
                Err(CompilerError::syntax_error_with_code(
                    "The expression continues on the next line: a multi-line expression must be wrapped in parentheses",
                    Some("Wrap the whole expression in ( ), for example `integer x = (a +\n\t\t2)`.".to_string()),
                    Some(location),
                    "SYN002",
                ))
            }
            // Another keyword read as a value: a class member named with it
            // (decision 2.12, batch 2), never a value or operator word.
            _ if self.at_keyword_member_name() => {
                let token = self.bump();
                Ok(Expression::variable_at(token.text, token.location))
            }
            _ => {
                let token = self.current();
                Err(CompilerError::parse_error(
                    format!("Unexpected token in expression: {:?}", token.kind),
                    Some(token.location.clone()),
                    None,
                ))
            }
        }
    }

    /// A minus sign directly applied to a numeric literal is part of the
    /// literal (grammar.ebnf `decimal_integer = [ "-" ] , DIGIT , ...`), so
    /// `[1, -2, 3]` is a list of literals.
    fn fold_signed_literal(expr: Expression) -> Expression {
        match expr {
            Expression::Unary(crate::ast::UnaryOperator::Negate, operand) => match *operand {
                Expression::Literal(Value::Integer(n)) => {
                    Expression::Literal(Value::Integer(n.wrapping_neg()))
                }
                Expression::Literal(Value::Number(n)) => Expression::Literal(Value::Number(-n)),
                other => Expression::Unary(crate::ast::UnaryOperator::Negate, Box::new(other)),
            },
            other => other,
        }
    }

    pub(super) fn parse_string_interpolation(&mut self) -> Result<Expression, CompilerError> {
        let mut parts = Vec::new();

        // Handle InterpolationStart - token text contains the literal string part before first {
        if let TokenKind::InterpolationStart = self.current_kind() {
            let token = self.bump();
            // Add text part if present
            if !token.text.is_empty() {
                parts.push(StringPart::Text(token.text.clone()));
            }

            // Parse the expression inside {}
            let location = self.current().location.clone();
            let expr = self.parse_expression()?;
            let expr = self.check_placeholder(expr, &location)?;
            parts.push(StringPart::Interpolation(expr));

            // Handle InterpolationMid tokens - text between } and next {
            while matches!(self.current_kind(), TokenKind::InterpolationMid) {
                let token = self.bump();
                // Add text part if present
                if !token.text.is_empty() {
                    parts.push(StringPart::Text(token.text.clone()));
                }

                // Parse next expression
                let location = self.current().location.clone();
                let expr = self.parse_expression()?;
                let expr = self.check_placeholder(expr, &location)?;
                parts.push(StringPart::Interpolation(expr));
            }

            // Handle InterpolationEnd - token text contains the literal string part after last }
            if let TokenKind::InterpolationEnd = self.current_kind() {
                let token = self.bump();
                // Add final text part if present
                if !token.text.is_empty() {
                    parts.push(StringPart::Text(token.text.clone()));
                }
            } else {
                return Err(CompilerError::parse_error(
                    "Expected end of string interpolation".to_string(),
                    Some(self.current().location.clone()),
                    None,
                ));
            }
        }

        Ok(Expression::StringInterpolation(parts))
    }
}

impl TokenParser {
    /// Parse a list literal `[a, b, ...]` (the cursor is on `[`). The caller
    /// keeps `brace_depth` raised while the literal is open.
    fn parse_list_literal(&mut self) -> Result<Expression, CompilerError> {
        // Parse array/list literal: [elem1, elem2, ...]
        let open = self.current().location.clone();
        self.bump(); // consume '['
        self.skip_whitespace();

        let mut elements = Vec::new();

        // Check for empty array
        if matches!(self.current_kind(), TokenKind::RightBracket) {
            self.bump(); // consume ']'
            return Ok(Expression::Literal(Value::List(elements)));
        }

        // Parse array elements. A list of constants stays a literal
        // value; any other element makes it a ListLiteral whose
        // elements are evaluated at runtime.
        // grammar.ebnf list_element: any expression (decision EXP-15).
        let mut exprs = Vec::new();
        loop {
            let starts_parenthesized = matches!(self.current_kind(), TokenKind::LeftParen);
            let element = self.parse_expression()?;
            // Only a bare `-2` is a signed literal; `(-2)` stays the
            // parenthesized expression it was written as.
            let element = if starts_parenthesized {
                element
            } else {
                Self::fold_signed_literal(element)
            };
            exprs.push(element);
            self.skip_whitespace();

            if matches!(self.current_kind(), TokenKind::Comma) {
                self.bump(); // consume ','
                self.skip_whitespace();
            } else {
                break;
            }
        }

        self.expect_closing(&TokenKind::RightBracket, &open)?;
        if exprs.iter().all(|e| matches!(e, Expression::Literal(_))) {
            for e in exprs {
                if let Expression::Literal(v) = e {
                    elements.push(v);
                }
            }
            Ok(Expression::Literal(Value::List(elements)))
        } else {
            Ok(Expression::ListLiteral(exprs))
        }
    }
}
