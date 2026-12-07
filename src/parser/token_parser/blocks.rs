//! Block parsing methods for the token-driven parser.
//!
//! This module contains all block-level constructs for `TokenParser`:
//! - TypeApplyBlock, ConstantApplyBlock, FunctionApplyBlock, MethodApplyBlock
//! - Framework blocks and plugin declarations
//! - Tests block
//! - State, computed, rules, watch blocks
//! - Build and source top-level blocks
//! - Spec and intent metadata statements
//! - Plugins block
//! - External function declarations

use super::TokenParser;
use crate::ast::{
    BinaryOperator, ConstantAssignment, EndpointTest, Expression, FrameworkAttribute,
    HttpComparisonOp, HttpMethod, HttpTestAssertion, HttpTestRequest, Statement, TestCase,
    TestCaseKind, Type, VariableAssignment,
};
use crate::error::{CompilerError, ErrorContext, ErrorType};
use crate::lexer::specification_token::TokenKind;
use tracing::{debug, trace};

/// The rule words of a validate field line (grammar.ebnf §7).
const VALIDATE_RULES_HELP: &str = "A validate field line is `name: type rules...`; the rules are \
     required, trim, length: a to b, min: n, max: n, match: pattern, oneOf: values, custom: function";

impl TokenParser {
    /// The rest of a typed block whose head type is already parsed: the
    /// `:` and one `name = value` line per variable.
    pub(super) fn parse_type_apply_block_of(
        &mut self,
        type_: Type,
        location: crate::ast::SourceLocation,
    ) -> Result<Statement, CompilerError> {
        // Expect ':'
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        let assignments = self.parse_type_block_assignments()?;

        tracing::debug!(
            type_ = ?type_,
            assignments_count = assignments.len(),
            "Parser created TypeApplyBlock statement"
        );

        Ok(Statement::TypeApplyBlock {
            type_,
            assignments,
            location: Some(location),
        })
    }

    /// The indented `name = value` lines of a type block, from the newline
    /// after its `TYPE:` header.
    fn parse_type_block_assignments(&mut self) -> Result<Vec<VariableAssignment>, CompilerError> {
        // Skip newline after colon
        self.eat(&TokenKind::Newline);
        self.skip_whitespace();

        // Parse indented assignments
        let mut assignments = Vec::new();

        // Determine the apply block's indentation level
        let block_level = self.current_indent_level_or(1);

        while !self.is_at_end() {
            tracing::debug!(
                before_skip_ws = ?self.current_kind(),
                "BEFORE skip_whitespace in TypeApplyBlock loop"
            );

            self.skip_whitespace();

            tracing::debug!(
                after_skip_ws = ?self.current_kind(),
                "AFTER skip_whitespace in TypeApplyBlock loop"
            );

            if self.is_at_end() {
                break;
            }

            tracing::debug!(
                current_token = ?self.current_kind(),
                block_level = block_level,
                "TypeApplyBlock loop iteration"
            );

            // Consume Dedent tokens - exit when we see one below our level
            while let TokenKind::Dedent(dedent_level) = self.current_kind() {
                let level = *dedent_level;
                self.bump();
                self.skip_whitespace();
                tracing::debug!(
                    dedent_level = level,
                    block_level = block_level,
                    "Consumed Dedent token"
                );
                if level < block_level {
                    // Exited the apply block
                    tracing::debug!("Exiting TypeApplyBlock - dedent below block level");
                    break;
                }
            }

            if self.is_at_end() {
                break;
            }

            // Check for Indent at our level
            if matches!(self.current_kind(), TokenKind::Indent(level) if *level == block_level) {
                tracing::debug!("Found Indent at block level, parsing assignment");
                self.bump(); // consume Indent
                self.skip_whitespace();

                // Parse assignment: name = value
                if let TokenKind::Identifier(var_name) = self.current_kind() {
                    let var_name = var_name.clone();
                    tracing::debug!(var_name = %var_name, "Parsing assignment");
                    self.bump();
                    self.skip_whitespace();

                    // Expect '='
                    self.expect(&TokenKind::Assign)?;
                    self.skip_whitespace();

                    // Parse the initializer expression
                    let initializer = self.parse_expression()?;

                    tracing::debug!(
                        var_name = %var_name,
                        after_parse_expr = ?self.current_kind(),
                        "After parsing expression"
                    );

                    assignments.push(VariableAssignment {
                        name: var_name.clone(),
                        initializer: Some(initializer),
                    });
                    tracing::debug!(
                        var_name = %var_name,
                        current_token_after_push = ?self.current_kind(),
                        "Successfully parsed assignment"
                    );
                } else {
                    // Not an assignment, exit block
                    tracing::debug!("Not an identifier, exiting TypeApplyBlock");
                    break;
                }
            } else {
                // No indentation or wrong level - exit block
                tracing::debug!(current_token = ?self.current_kind(), "No indent at block level, exiting TypeApplyBlock");
                break;
            }
        }

        Ok(assignments)
    }

    /// Parse a constant apply block: constant:\n\tTYPE NAME = value\n\tTYPE NAME2 = value2
    /// Example: constant:\n\tinteger MAX_USERS = 1000\n\tstring API_VERSION = "v2.1"
    pub(super) fn parse_constant_apply_block(&mut self) -> Result<Statement, CompilerError> {
        let location = self.current().location.clone();

        // Consume "constant" keyword
        self.expect(&TokenKind::Constant)?;
        self.skip_whitespace();

        // Expect ':'
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        // Skip newline after colon
        self.eat(&TokenKind::Newline);
        self.skip_whitespace();

        // Parse indented constant declarations
        let mut constants = Vec::new();

        // Determine the apply block's indentation level
        let block_level = self.current_indent_level_or(1);

        while !self.is_at_end() {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // Consume Dedent tokens - exit when we see one below our level
            while let TokenKind::Dedent(dedent_level) = self.current_kind() {
                let level = *dedent_level;
                self.bump();
                self.skip_whitespace();
                if level < block_level {
                    // Exited the apply block
                    break;
                }
            }

            if self.is_at_end() {
                break;
            }

            // Check for Indent at our level
            if matches!(self.current_kind(), TokenKind::Indent(level) if *level == block_level) {
                self.bump(); // consume Indent
                self.skip_whitespace();

                // Parse constant declaration: TYPE NAME = value
                // First token is the type
                let type_identifier = self.expect_identifier()?;
                let const_type = match type_identifier.text.as_str() {
                    "integer" => Type::Integer,
                    "number" => Type::Number,
                    "string" => Type::String,
                    "boolean" => Type::Boolean,
                    other => Type::Object(other.to_string()),
                };

                self.skip_whitespace();

                // Second token is the constant name
                let name_token = self.expect_identifier()?;
                let const_name = name_token.text.clone();
                self.check_declared_name(
                    &const_name,
                    &name_token.location,
                    crate::migrate::collector::NameRole::Value,
                )?;

                self.skip_whitespace();

                // Expect '='
                self.expect(&TokenKind::Assign)?;
                self.skip_whitespace();

                // Parse the value expression
                let value = self.parse_expression()?;

                constants.push(ConstantAssignment {
                    type_: const_type,
                    name: const_name,
                    value,
                });
            } else {
                // No indentation or wrong level - exit block
                break;
            }
        }

        Ok(Statement::ConstantApplyBlock {
            constants,
            location: Some(location),
        })
    }

    /// Parse a function apply block: FUNCTION:\n\targ1\n\targ2
    /// Example: print:\n\t"Hello"\n\t"World"
    /// Equivalent to: print("Hello"), print("World")
    pub(super) fn parse_function_apply_block(&mut self) -> Result<Statement, CompilerError> {
        let location = self.current().location.clone();

        // Parse the function name (could be identifier or keyword like print/println)
        let function_name = match self.current_kind() {
            TokenKind::Identifier(_) => {
                let token = self.bump();
                token.text.clone()
            }
            TokenKind::Print => {
                self.bump();
                "print".to_string()
            }
            _ => {
                return Err(CompilerError::parse_error(
                    format!(
                        "Expected function name for apply block, found {:?}",
                        self.current_kind()
                    ),
                    Some(self.current().location.clone()),
                    None,
                ));
            }
        };
        self.skip_whitespace();

        // Expect ':'
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        // Skip newline after colon
        self.eat(&TokenKind::Newline);
        self.skip_whitespace();

        // Parse indented expressions
        let mut expressions = Vec::new();

        // Determine the apply block's indentation level
        let block_level = self.current_indent_level_or(1);

        while !self.is_at_end() {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // Consume Dedent tokens - exit when we see one below our level
            while let TokenKind::Dedent(dedent_level) = self.current_kind() {
                let level = *dedent_level;
                self.bump();
                self.skip_whitespace();
                if level < block_level {
                    // Exited the apply block
                    break;
                }
            }

            if self.is_at_end() {
                break;
            }

            // Check for Indent at our level
            if matches!(self.current_kind(), TokenKind::Indent(level) if *level == block_level) {
                self.bump(); // consume Indent
                self.skip_whitespace();

                // Parse expression
                let expr = self.parse_expression()?;
                expressions.push(expr);
            } else {
                // No indentation or wrong level - exit block
                break;
            }
        }

        Ok(Statement::FunctionApplyBlock {
            function_name,
            expressions,
            location: Some(location),
        })
    }

    /// Parse a print block statement: print:\n\texpr1\n\texpr2
    ///
    /// Each indented expression is printed on its own line (equivalent to
    /// `print(expr)` for each line).  The parser cursor must be positioned
    /// at the `print` token on entry.
    pub(super) fn parse_print_block(&mut self) -> Result<Statement, CompilerError> {
        let location = self.current().location.clone();

        let header_level = self.get_current_indent_level();
        let empty_block_error =
            |location: crate::ast::SourceLocation, message: &str| CompilerError::Syntax {
                context: Box::new(
                    ErrorContext::new(
                        message,
                        Some(
                            "Write one value per line inside the print: block, \
                             e.g. `print:` then an indented `total`"
                                .to_string(),
                        ),
                        ErrorType::Syntax,
                        Some(location),
                    )
                    .with_error_code("SYN008"),
                ),
            };

        // Consume the `print` keyword.
        self.expect(&TokenKind::Print)?;
        self.skip_whitespace();

        // Consume the `:` colon.
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        // Skip the newline after the colon.
        self.eat(&TokenKind::Newline);
        self.skip_whitespace();

        // The block's lines are indented deeper than the `print:` line; a
        // next line at the same level (or only a comment) leaves it empty.
        let block_level = match self.current_kind() {
            TokenKind::Indent(level) if *level > header_level => *level,
            _ => {
                return Err(empty_block_error(
                    location,
                    "print: block must contain at least one expression",
                ))
            }
        };

        let mut expressions = Vec::new();

        while !self.is_at_end() {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // Consume Dedent tokens — exit when we encounter a dedent that
            // falls below our block's indentation level.
            while let TokenKind::Dedent(dedent_level) = self.current_kind() {
                let level = *dedent_level;
                self.bump();
                self.skip_whitespace();
                if level < block_level {
                    break;
                }
            }

            if self.is_at_end() {
                break;
            }

            // A line at the correct indentation level is a print expression.
            if matches!(self.current_kind(), TokenKind::Indent(level) if *level == block_level) {
                self.bump(); // consume Indent token
                self.skip_whitespace();

                // Each item is a value to print, never a statement.
                let item_location = self.current().location.clone();
                if matches!(
                    self.current_kind(),
                    TokenKind::If
                        | TokenKind::While
                        | TokenKind::For
                        | TokenKind::Iterate
                        | TokenKind::Return
                        | TokenKind::Print
                ) {
                    return Err(empty_block_error(
                        item_location,
                        "print: block items must be expressions, not statements",
                    ));
                }
                let expr = self.parse_expression()?;
                if matches!(self.current_kind(), TokenKind::Assign) {
                    return Err(empty_block_error(
                        item_location,
                        "print: block items must be expressions, not statements",
                    ));
                }
                expressions.push(expr);
            } else {
                // Wrong indentation level or no indentation — exit the block.
                break;
            }
        }

        // SYN008: A print: block with no expressions is a compile-time error.
        if expressions.is_empty() {
            return Err(CompilerError::Syntax {
                context: Box::new(
                    ErrorContext::new(
                        "print: block must contain at least one expression",
                        Some("Add at least one expression inside the print: block".to_string()),
                        ErrorType::Syntax,
                        Some(location),
                    )
                    .with_error_code("SYN008"),
                ),
            });
        }

        Ok(Statement::PrintBlock {
            expressions,
            newline: true,
            location: Some(location),
        })
    }

    /// Advance `idx` past any run of Newline, Comment, or BlockComment tokens.
    ///
    /// This is a pure look-ahead helper — no parser state is mutated.
    fn peek_advance_past_whitespace(&self, mut idx: usize, len: usize) -> usize {
        while idx < len
            && matches!(
                self.tokens[idx].kind,
                TokenKind::Newline | TokenKind::Comment(_) | TokenKind::BlockComment(_)
            )
        {
            idx += 1;
        }
        idx
    }

    /// Return `Some(idx + 1)` when an `Indent` token sits at position `idx`,
    /// or `None` when no `Indent` is present.
    ///
    /// This is a pure look-ahead helper — no parser state is mutated.
    fn peek_advance_past_indent(&self, idx: usize, len: usize) -> Option<usize> {
        if idx < len && matches!(self.tokens[idx].kind, TokenKind::Indent(_)) {
            Some(idx + 1)
        } else {
            None
        }
    }

    /// Return `true` when the tokens starting at `idx` look like a sub-clause keyword:
    /// an `Identifier` optionally followed by whitespace trivia and then a `Colon`.
    ///
    /// Examples that match: `join:`, `where :`, `order:`, `limit:`.
    ///
    /// This is a pure look-ahead helper — no parser state is mutated.
    fn peek_has_identifier_then_colon(&self, idx: usize, len: usize) -> bool {
        if idx >= len || !matches!(self.tokens[idx].kind, TokenKind::Identifier(_)) {
            return false;
        }
        let after_ident = self.peek_advance_past_whitespace(idx + 1, len);
        after_ident < len && matches!(self.tokens[after_ident].kind, TokenKind::Colon)
    }

    /// Returns `true` when the tokens at `idx` look like `Identifier =` (an ORM field
    /// assignment such as `name = "Alice"` or `count = 0`).
    fn peek_has_identifier_then_assign(&self, idx: usize, len: usize) -> bool {
        if idx >= len || !matches!(self.tokens[idx].kind, TokenKind::Identifier(_)) {
            return false;
        }
        let after_ident = self.peek_advance_past_whitespace(idx + 1, len);
        after_ident < len && matches!(self.tokens[after_ident].kind, TokenKind::Assign)
    }

    /// Returns `true` when the tokens starting at `self.cursor` look like an ORM-style
    /// indented block.  Two patterns are detected:
    ///
    /// 1. Sub-clause blocks (SELECT/UPDATE/DELETE): first indented line starts with
    ///    `Identifier :` (e.g. `set:`, `where:`, `join:`, `order:`, `limit:`).
    ///
    /// 2. Field-assignment blocks (INSERT): first indented line starts with
    ///    `Identifier =` (e.g. `name = "Alice"`, `count = 0`).
    ///
    /// This is a pure look-ahead — no tokens are consumed.
    fn peek_has_orm_subclauses(&self) -> bool {
        let len = self.tokens.len();

        // Skip optional whitespace before the indent token.
        let idx = self.peek_advance_past_whitespace(self.cursor, len);

        // Expect an Indent token; advance past it.
        let idx = match self.peek_advance_past_indent(idx, len) {
            Some(next) => next,
            None => return false,
        };

        // Skip optional whitespace inside the indented block.
        let idx = self.peek_advance_past_whitespace(idx, len);

        // Expect an Identifier followed (after optional trivia) by a Colon (sub-clause)
        // OR by an Assign (field-assignment, e.g. ORM insert).
        self.peek_has_identifier_then_colon(idx, len)
            || self.peek_has_identifier_then_assign(idx, len)
    }

    /// Parse a method apply block: OBJECT.METHOD:\n\targ1\n\targ2
    /// Example: list.push:\n\titem1\n\titem2
    /// Equivalent to: list.push(item1), list.push(item2)
    ///
    /// When the indented body starts with ORM-style sub-clauses (`join:`, `where:`, etc.),
    /// the block is captured as raw content and returned as a `FrameworkBlock` for plugin
    /// expansion, rather than being parsed as a sequence of expressions.
    pub(super) fn parse_method_apply_block(&mut self) -> Result<Statement, CompilerError> {
        let location = self.current().location.clone();

        // Parse the object name
        let object_name = self.expect_identifier()?.text.clone();
        self.skip_whitespace();

        // Parse method chain (object.method1.method2...)
        let mut method_chain = Vec::new();
        while self.eat(&TokenKind::Dot) {
            self.skip_whitespace();
            method_chain.push(self.expect_member_name()?.text.clone());
            self.skip_whitespace();
        }

        // Expect ':'
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        // Skip newline after colon
        self.eat(&TokenKind::Newline);
        self.skip_whitespace();

        // Check whether the indented body starts with ORM-style sub-clauses.
        // If so, capture the block as raw content for the frame.data plugin expander.
        if self.peek_has_orm_subclauses() {
            let block_indent_level = self.current_indent_level_or(1);
            let body_location = self.block_body_location(block_indent_level);
            let content = self.extract_block_content_raw(block_indent_level);
            // Construct the block name as "Object.method" (or "Object" when no chain)
            let block_name = if method_chain.is_empty() {
                object_name.clone()
            } else {
                format!("{}.{}", object_name, method_chain.join("."))
            };
            return Ok(Statement::FrameworkBlock {
                name: block_name,
                content,
                attributes: Vec::new(),
                location: Some(location),
                body_location: Some(body_location),
            });
        }

        // Standard method-apply-block: parse indented expressions
        let mut expressions = Vec::new();

        // Determine the apply block's indentation level
        let block_level = self.current_indent_level_or(1);

        while !self.is_at_end() {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // Consume Dedent tokens - exit when we see one below our level
            while let TokenKind::Dedent(dedent_level) = self.current_kind() {
                let level = *dedent_level;
                self.bump();
                self.skip_whitespace();
                if level < block_level {
                    // Exited the apply block
                    break;
                }
            }

            if self.is_at_end() {
                break;
            }

            // Check for Indent at our level
            if matches!(self.current_kind(), TokenKind::Indent(level) if *level == block_level) {
                self.bump(); // consume Indent
                self.skip_whitespace();

                // Parse expression
                let expr = self.parse_expression()?;
                expressions.push(expr);
            } else {
                // No indentation or wrong level - exit block
                break;
            }
        }

        Ok(Statement::MethodApplyBlock {
            object_name,
            method_chain,
            expressions,
            location: Some(location),
        })
    }

    /// Where the content `extract_block_content_raw(block_indent_level)`
    /// returns starts in the source: the line of the current token (the
    /// block's first content line) and the column its stripped indentation
    /// ends at. Call it right before extracting the content.
    pub(super) fn block_body_location(
        &self,
        block_indent_level: usize,
    ) -> crate::ast::SourceLocation {
        let mut location = self.current().location.clone();
        location.column = block_indent_level + 1;
        location.byte_start = None;
        location.byte_end = None;
        location
    }

    /// The indentation level of a framework block's body. The cursor is at
    /// the block's first content token: the Indent opening the body, or text
    /// left on the header line after the `:` (which stays in the body for
    /// the plugin to read). In the second case the body level is that of the
    /// Indent opening the next line, so a block inside a function body ends
    /// where its indentation does instead of taking the statements after it.
    pub(super) fn framework_block_body_level(&self) -> usize {
        let mut idx = self.cursor;
        while idx < self.tokens.len()
            && !matches!(
                self.tokens[idx].kind,
                TokenKind::Indent(_) | TokenKind::Newline | TokenKind::Eof
            )
        {
            idx += 1;
        }
        while idx < self.tokens.len()
            && matches!(
                self.tokens[idx].kind,
                TokenKind::Newline | TokenKind::Comment(_) | TokenKind::BlockComment(_)
            )
        {
            idx += 1;
        }
        match self.tokens.get(idx).map(|t| &t.kind) {
            Some(TokenKind::Indent(level)) => *level,
            _ => 1,
        }
    }

    /// Extract raw block content from source text using byte positions.
    ///
    /// Instead of reconstructing text from individual tokens (which destroys HTML/template formatting),
    /// this method uses the original source text and byte positions to extract content verbatim.
    /// It strips the block-level indentation (tabs) from each line.
    pub(super) fn extract_block_content_raw(&mut self, block_indent_level: usize) -> String {
        // Record byte position of first content token
        let content_start_byte = self.current().location.byte_start;

        // Track the byte_start of the token immediately AFTER the last content-bearing
        // token we consumed inside the block. Using the byte_start of whatever
        // `self.current()` happens to point at when the loop exits would over-capture:
        // `skip_whitespace` silently consumes Newline/Comment/BlockComment tokens, so
        // when the loop breaks on a Dedent the byte cursor has already moved past any
        // lower-indented comment lines between the block and the next sibling
        // construct. Those comment bytes would then leak into the extracted body and
        // get handed to the plugin as if they were block content. See bug SYN001.
        let mut content_end_byte: Option<usize> = None;
        // Use the byte_start of the next token as the exclusive end of the span we
        // just consumed. This is only correct when the consumed token was genuine
        // block content (not a Newline/Comment that skip_whitespace would have
        // stripped) — call this only after bumping a known content / newline token.
        fn update_end(parser: &TokenParser, end_byte: &mut Option<usize>) {
            if let Some(next) = parser.tokens.get(parser.cursor) {
                if let Some(start) = next.location.byte_start {
                    *end_byte = Some(start);
                }
            }
        }

        // Skip through all tokens in the block using the same Indent/Dedent boundary logic
        while !self.is_at_end() {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // Check for dedent that exits the block
            if let TokenKind::Dedent(dedent_level) = self.current_kind() {
                if *dedent_level < block_indent_level {
                    // Block ended, don't consume the dedent
                    break;
                } else {
                    // Dedent within the block, consume it
                    self.bump();
                    continue;
                }
            }

            // Check for indent at lower level than block
            if let TokenKind::Indent(indent_level) = self.current_kind() {
                if *indent_level < block_indent_level {
                    // Not part of this block
                    break;
                }
                self.bump(); // Consume indent
            }

            // Consume all tokens on the line, advancing the end marker as we go.
            while !self.is_at_end()
                && !matches!(
                    self.current_kind(),
                    TokenKind::Newline | TokenKind::Dedent(_)
                )
            {
                self.bump();
                update_end(self, &mut content_end_byte);
            }

            // Consume the trailing newline (and capture it in the span — newlines
            // between content lines are part of the block body).
            if matches!(self.current_kind(), TokenKind::Newline) {
                self.bump();
                update_end(self, &mut content_end_byte);
            }
        }

        // Extract raw text from source using the bounds of the last real content token,
        // not the position of the token after skip_whitespace ran past trailing
        // comments at a lower indent level.
        let raw_content = match (content_start_byte, content_end_byte) {
            (Some(start), Some(end)) if start < end && end <= self.source_content.len() => {
                self.raw_spans.push((start, end));
                self.source_content[start..end].to_string()
            }
            _ => String::new(),
        };

        // Strip block-level indentation from each line and clean up
        let mut content_lines = Vec::new();
        for line in raw_content.lines() {
            // Strip exactly block_indent_level tabs from the start of each line
            let mut stripped = line;
            for _ in 0..block_indent_level {
                stripped = stripped.strip_prefix('\t').unwrap_or(stripped);
            }
            content_lines.push(stripped);
        }

        // Join and trim trailing whitespace
        let content = content_lines.join("\n");
        content.trim_end().to_string()
    }

    /// Parse a framework block or plugin declaration
    ///
    /// Framework blocks use colon: "identifier:", "identifier string:", "identifier identifier:"
    /// Plugin declarations don't require colon: "data User" (when "data" is a plugin keyword)
    pub(super) fn parse_framework_block_or_plugin(
        &mut self,
        is_plugin_keyword: bool,
    ) -> Result<Statement, CompilerError> {
        if !is_plugin_keyword {
            // Standard framework block with colon
            return self.parse_framework_block();
        }

        // `@attr` prefixes in front of a plugin keyword block: collect them,
        // parse the block that follows, and put them first in its attributes.
        if matches!(self.current_kind(), TokenKind::At) {
            let prefix_attrs = self.parse_framework_attributes()?;
            let mut stmt = self.parse_framework_block_or_plugin(true)?;
            if let Statement::FrameworkBlock { attributes, .. } = &mut stmt {
                let mut merged = prefix_attrs;
                merged.append(attributes);
                *attributes = merged;
            }
            return Ok(stmt);
        }

        // Plugin keyword with colon syntax (e.g., "component:" or "html:")
        // should use the standard framework block parser, not the plugin path.
        // The plugin path expects "keyword identifier" (e.g., "data User").
        if self.peek_kind() == Some(&TokenKind::Colon) {
            return self.parse_framework_block();
        }
        // `html var="card":` — header attributes right after the keyword.
        if let TokenKind::Identifier(keyword) = self.current_kind() {
            let keyword = keyword.clone();
            let saved = self.cursor;
            self.bump();
            let has_header_attribute = self.at_block_header_attribute(&keyword);
            self.cursor = saved;
            if has_header_attribute {
                return self.parse_framework_block();
            }
        }

        // Plugin keyword without colon (e.g., "data User")
        let start_location = self.current().location.clone();

        // Get the plugin keyword (first identifier, e.g., "data")
        let keyword = if let TokenKind::Identifier(name) = self.current_kind() {
            name.clone()
        } else {
            return Err(CompilerError::parse_error(
                "Expected plugin keyword".to_string(),
                Some(start_location),
                None,
            ));
        };

        self.bump(); // Consume keyword
        self.skip_whitespace();

        // Get the declaration name (e.g., "User" in "data User")
        let decl_name = match self.current_kind() {
            TokenKind::Identifier(name) => {
                let n = name.clone();
                self.bump();
                n
            }
            TokenKind::StringLiteral(s) => {
                let n = s.clone();
                self.bump();
                n
            }
            _ => {
                return Err(CompilerError::parse_error(
                    format!("Expected identifier after plugin keyword '{}'", keyword),
                    Some(self.current().location.clone()),
                    Some(format!(
                        "Plugin keyword '{}' should be followed by an identifier",
                        keyword
                    )),
                ));
            }
        };

        // Keep keyword as name, put decl_name in attributes.
        //
        // Register as `model_name` (not as a keyless flag `{name: decl_name,
        // value: None}`) so plugin's extract_attr("model_name") can find it.
        // Before this fix, `data Todo` serialized to attrs_json `"Todo":true`,
        // plugin's extract_attr("model_name") returned empty, and it hit the
        // "no model_name → config block, return 0" branch — silently emitting
        // nothing. See sister fix in parse_framework_block below.
        //
        // Fixes CODEGEN-PLUGIN-EMITTED-HELPER-BRIDGE-DROP (fp c2c6e33d).
        let block_name = keyword.clone();
        let attributes = vec![FrameworkAttribute {
            name: "model_name".to_string(),
            value: Some(decl_name),
            location: Some(start_location.clone()),
        }];

        self.skip_whitespace();

        // Optional colon (some plugin declarations might still use it)
        if matches!(self.current_kind(), TokenKind::Colon) {
            self.bump();
            self.skip_whitespace();
        }

        // Expect newline
        self.eat(&TokenKind::Newline);
        self.skip_whitespace();

        let block_indent_level = self.framework_block_body_level();

        // Extract raw content from source using byte positions
        let body_location = self.block_body_location(block_indent_level);
        let content = self.extract_block_content_raw(block_indent_level);

        debug!(
            block_name = %block_name,
            content_len = content.len(),
            "Parsed plugin declaration block"
        );

        Ok(Statement::FrameworkBlock {
            name: block_name,
            content,
            attributes,
            location: Some(start_location),
            body_location: Some(body_location),
        })
    }

    /// Parse zero or more `@attribute` prefixes (`@auth`, `@version("v2")`,
    /// `@cache(ttl: 300)`) in front of a framework block.
    /// grammar.ebnf: `framework_block = { framework_attribute , NEWLINE } , ...`
    /// and `framework_attribute = "@" , identifier , [ "(" , attribute_arg_list , ")" ]`.
    /// Attributes are collected generically (name plus the raw argument text
    /// as written in the source) for the owning plugin to interpret.
    pub(super) fn parse_framework_attributes(
        &mut self,
    ) -> Result<Vec<FrameworkAttribute>, CompilerError> {
        let mut prefix_attrs: Vec<FrameworkAttribute> = Vec::new();
        while matches!(self.current_kind(), TokenKind::At) {
            let attr_location = self.current().location.clone();
            self.bump(); // consume @
            let attr_name = if let TokenKind::Identifier(name) = self.current_kind() {
                let n = name.clone();
                self.bump();
                n
            } else {
                return Err(CompilerError::parse_error(
                    "Expected identifier after '@' in framework attribute".to_string(),
                    Some(attr_location),
                    None,
                ));
            };
            let attr_value = if matches!(self.current_kind(), TokenKind::LeftParen) {
                self.bump(); // consume (
                let args_start = self.current().location.byte_start;
                let mut depth = 1i32;
                let mut args_end = args_start;
                let mut token_text = String::new();
                while depth > 0 {
                    match self.current_kind() {
                        TokenKind::LeftParen => depth += 1,
                        TokenKind::RightParen => {
                            depth -= 1;
                            if depth == 0 {
                                args_end = self.current().location.byte_start;
                                break;
                            }
                        }
                        TokenKind::Eof => {
                            return Err(CompilerError::parse_error(
                                format!(
                                    "Unterminated argument list for attribute '@{}'",
                                    attr_name
                                ),
                                Some(attr_location),
                                Some("Close the attribute arguments with ')'".to_string()),
                            ));
                        }
                        _ => {}
                    }
                    token_text.push_str(&format!("{}", self.current_kind()));
                    self.bump();
                }
                self.bump(); // consume the closing )
                match (args_start, args_end) {
                    (Some(start), Some(end))
                        if start <= end && end <= self.source_content.len() =>
                    {
                        Some(self.source_content[start..end].trim().to_string())
                    }
                    _ => Some(token_text),
                }
            } else {
                None
            };
            prefix_attrs.push(FrameworkAttribute {
                name: attr_name,
                value: attr_value,
                location: Some(attr_location),
            });
            self.skip_whitespace();
            // Inside a body the next line starts with an Indent token at
            // the attribute's own level; the attribute and the block it
            // prefixes share that level.
            if matches!(self.current_kind(), TokenKind::Indent(_))
                && matches!(
                    self.peek_kind(),
                    Some(TokenKind::At) | Some(TokenKind::Identifier(_))
                )
            {
                self.bump();
            }
        }
        Ok(prefix_attrs)
    }

    /// Parse a framework block (e.g., endpoints:, data, component, screen "Name":)
    /// Supports patterns: "identifier:", "identifier string:", "identifier identifier:"
    /// These are captured as raw text for plugin expansion
    pub(super) fn parse_framework_block(&mut self) -> Result<Statement, CompilerError> {
        let start_location = self.current().location.clone();

        // Collect zero or more @attribute prefixes before the block name.
        let prefix_attrs = self.parse_framework_attributes()?;

        // Get the block name (first identifier)
        let block_name = if let TokenKind::Identifier(name) = self.current_kind() {
            name.clone()
        } else {
            return Err(CompilerError::parse_error(
                "Expected identifier for framework block name".to_string(),
                Some(start_location),
                None,
            ));
        };

        self.bump(); // Consume first identifier
        self.skip_whitespace();

        // Check for optional second part (string or identifier) before colon
        // This handles patterns like "screen Counter:" or "screen \"Name\":"
        let block_arg = match self.current_kind() {
            TokenKind::StringLiteral(s) => {
                let arg = s.clone();
                self.bump();
                self.skip_whitespace();
                Some(arg)
            }
            TokenKind::Identifier(id) if self.peek_kind() == Some(&TokenKind::Colon) => {
                let arg = id.clone();
                self.bump();
                self.skip_whitespace();
                Some(arg)
            }
            _ => None,
        };

        // Merge prefix @attributes with the optional block_arg attribute.
        // prefix_attrs come first, then the block_arg (if any).
        //
        // Block argument (the identifier or string between block name and `:`,
        // e.g. `Todo` in `data Todo:` or `Counter` in `screen "Counter":`) is
        // registered as `model_name` — the canonical key plugins already use
        // (frame.data's expand_block_typed does `extract_attr(attrs_json,
        // "model_name")`). Before this fix, the argument was pushed as
        // `{name: "Todo", value: None}`, which serialized to `"Todo":true`
        // in the attrs_json handed to the plugin. The plugin's
        // `extract_attr("model_name")` then returned empty, hit its "no
        // model_name → treat as config block, return 0" branch, and
        // __<Model>_exists / __<Model>_count helpers were silently never
        // emitted. Same shape for endpoints/component/screen.
        //
        // Fixes CODEGEN-PLUGIN-EMITTED-HELPER-BRIDGE-DROP (fp c2c6e33d) — the
        // "silent drop" was neither in codegen nor in the plugin's emit path;
        // it was here at the parser boundary, upstream of everything.
        let mut attributes = prefix_attrs;
        if let Some(arg) = block_arg {
            attributes.push(FrameworkAttribute {
                name: "model_name".to_string(),
                value: Some(arg),
                location: Some(start_location.clone()),
            });
        }
        attributes.extend(self.parse_block_header_attributes(&block_name)?);

        // Expect colon
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        // Expect newline after colon
        self.eat(&TokenKind::Newline);
        self.skip_whitespace();

        let block_indent_level = self.framework_block_body_level();

        // Extract raw content from source using byte positions
        let body_location = self.block_body_location(block_indent_level);
        let content = self.extract_block_content_raw(block_indent_level);

        debug!(
            block_name = %block_name,
            content_len = content.len(),
            "Parsed framework block"
        );
        trace!(content = %content, "Framework block content");

        Ok(Statement::FrameworkBlock {
            name: block_name,
            content,
            attributes,
            location: Some(start_location),
            body_location: Some(body_location),
        })
    }

    /// True when the cursor is at the header attributes of a plugin block:
    /// `name =` where `name` is a header attribute `block_name` declares
    /// (`[blocks.<name>].attributes` in plugin.toml), or where the rest of
    /// the line has the shape of a block header (`name="value"` pairs ending
    /// in `:`), so an attribute the block does not declare reaches
    /// `parse_block_header_attributes` and is reported there as SYN002
    /// instead of failing later as a malformed assignment.
    pub(super) fn at_block_header_attribute(&self, block_name: &str) -> bool {
        let TokenKind::Identifier(name) = self.current_kind() else {
            return false;
        };
        if self.peek_kind() != Some(&TokenKind::Assign) {
            return false;
        }
        if self
            .block_header_attributes
            .get(block_name)
            .is_some_and(|declared| declared.contains(name))
        {
            return true;
        }
        // `(name = "value")+ :` — only a block header looks like this.
        let mut at = self.cursor;
        let mut pairs = 0;
        while matches!(
            (
                self.tokens.get(at).map(|t| &t.kind),
                self.tokens.get(at + 1).map(|t| &t.kind),
                self.tokens.get(at + 2).map(|t| &t.kind),
            ),
            (
                Some(TokenKind::Identifier(_)),
                Some(TokenKind::Assign),
                Some(TokenKind::StringLiteral(_)),
            )
        ) {
            pairs += 1;
            at += 3;
        }
        pairs > 0 && self.tokens.get(at).map(|t| &t.kind) == Some(&TokenKind::Colon)
    }

    /// The `name="value"` header attributes between a plugin block's name
    /// and its colon (`html var="card":`). Only attributes the block declares
    /// are accepted; any other `name=` there is SYN002.
    fn parse_block_header_attributes(
        &mut self,
        block_name: &str,
    ) -> Result<Vec<FrameworkAttribute>, CompilerError> {
        let mut attributes = Vec::new();
        while let TokenKind::Identifier(name) = self.current_kind() {
            if self.peek_kind() != Some(&TokenKind::Assign) {
                break;
            }
            let name = name.clone();
            let location = self.current().location.clone();
            if attributes
                .iter()
                .any(|a: &FrameworkAttribute| a.name == name)
            {
                return Err(CompilerError::syntax_error_with_code(
                    format!(
                        "`{}` is given twice in the header of the `{}` block",
                        name, block_name
                    ),
                    Some(format!("Remove one of the `{}=\"...\"` attributes", name)),
                    Some(location),
                    "SYN002",
                ));
            }
            let declared = self
                .block_header_attributes
                .get(block_name)
                .cloned()
                .unwrap_or_default();
            if !declared.contains(&name) {
                let help = if declared.is_empty() {
                    format!("The `{}` block takes no header attributes", block_name)
                } else {
                    format!(
                        "The `{}` block accepts: {}",
                        block_name,
                        declared
                            .iter()
                            .map(|d| format!("{}=\"...\"", d))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                };
                return Err(CompilerError::syntax_error_with_code(
                    format!(
                        "`{}` is not a header attribute of the `{}` block",
                        name, block_name
                    ),
                    Some(help),
                    Some(location),
                    "SYN002",
                ));
            }
            self.bump(); // name
            self.bump(); // =
            let TokenKind::StringLiteral(value) = self.current_kind() else {
                return Err(CompilerError::syntax_error_with_code(
                    format!(
                        "The `{}` header attribute of the `{}` block needs a string value",
                        name, block_name
                    ),
                    Some(format!("Write `{} {}=\"...\":`", block_name, name)),
                    Some(self.current().location.clone()),
                    "SYN002",
                ));
            };
            attributes.push(FrameworkAttribute {
                name,
                value: Some(value.clone()),
                location: Some(location),
            });
            self.bump(); // value
        }
        Ok(attributes)
    }

    pub(super) fn parse_tests_block(&mut self) -> Result<Vec<TestCase>, CompilerError> {
        trace!(cursor = self.cursor, token = ?self.current_kind(), "Starting tests block parse");

        self.expect(&TokenKind::Tests)?;
        self.skip_whitespace();

        trace!(cursor = self.cursor, token = ?self.current_kind(), "After Tests token");

        // Expect colon after tests keyword
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        trace!(cursor = self.cursor, token = ?self.current_kind(), "After colon");

        let mut tests = Vec::new();

        // Determine the tests block's indentation level
        let tests_indent_level = self.current_indent_level_or(1);

        trace!(
            indent_level = tests_indent_level,
            "Tests block indent level"
        );

        // Parse test cases until we hit a dedent or EOF
        while !self.is_at_end() {
            trace!(cursor = self.cursor, token = ?self.current_kind(), "Tests block iteration");

            self.skip_whitespace();

            if self.is_at_end() {
                trace!("At end after whitespace");
                break;
            }

            // Check for Dedent that exits the tests block
            if let TokenKind::Dedent(dedent_level) = self.current_kind() {
                trace!(dedent_level, tests_indent_level, "Found Dedent");
                if *dedent_level < tests_indent_level {
                    // This Dedent exits the tests block - DON'T consume it
                    trace!("Dedent exits tests block");
                    break;
                }
                // Dedent at our level or higher - consume it and continue
                trace!("Consuming dedent and continuing");
                self.bump();
                self.skip_whitespace();
            }

            // Skip Indent tokens at our level
            if matches!(self.current_kind(), TokenKind::Indent(level) if *level == tests_indent_level)
            {
                trace!("Skipping Indent at tests level");
                self.bump();
                self.skip_whitespace();
            }

            if self.is_at_end() {
                trace!("At end after indent handling");
                break;
            }

            // Check for end of tests block (top-level declarations or dedent below our level)
            if matches!(
                self.current_kind(),
                TokenKind::Start | TokenKind::Functions | TokenKind::Class | TokenKind::Import
            ) {
                trace!(token = ?self.current_kind(), "Found top-level keyword, exiting tests block");
                break;
            }

            // Check again for dedent that exits the block (can appear after consuming previous dedent)
            if let TokenKind::Dedent(dedent_level) = self.current_kind() {
                if *dedent_level < tests_indent_level {
                    trace!(dedent_level, tests_indent_level, "Dedent exits block");
                    break;
                }
            }

            trace!(token = ?self.current_kind(), "About to parse test");

            // Parse test case using the "description": expr == expected format
            // A line that is not a test is an error: dropping it would
            // silently leave a test the author wrote out of the run.
            let test = self.parse_test_case_in_block(tests_indent_level)?;
            trace!(description = ?test.description, "Parsed test case");
            tests.push(test);
        }

        debug!(test_count = tests.len(), "Finished parsing tests block");
        Ok(tests)
    }

    /// Parse a test case in a `tests:` block (testing.md "Test Syntax
    /// Rules").
    ///
    /// Supports four formats:
    /// - Endpoint:  `test "name"\n    METHOD "path"\n    assertions…`
    /// - Named:     `"description": expr == expected`
    /// - Anonymous: `expr == expected`
    /// - Body:      `"description":` + an indented body with `assert` lines
    pub(super) fn parse_test_case_in_block(
        &mut self,
        tests_indent_level: usize,
    ) -> Result<TestCase, CompilerError> {
        let start_location = self.current().location.clone();

        // If the line starts with `test`, parse as an endpoint test.
        if self.check(&TokenKind::Test) {
            return self.parse_endpoint_test();
        }

        // Attempt to parse an optional description string followed by ':'
        let description = if let TokenKind::StringLiteral(desc) = self.current_kind() {
            let desc_text = desc.clone();
            let saved = self.cursor;
            self.bump(); // consume the string literal
            self.skip_whitespace();

            if self.check(&TokenKind::Colon) {
                self.bump(); // consume ':'
                self.skip_whitespace();
                Some(desc_text)
            } else {
                // No colon — restore and parse the whole line as an anonymous test.
                self.cursor = saved;
                None
            }
        } else {
            None
        };

        // The body form: the description, then an indented block.
        if description.is_some()
            && matches!(self.current_kind(), TokenKind::Indent(level) if *level > tests_indent_level)
        {
            let statements = self.parse_block(tests_indent_level)?;
            return Ok(TestCase {
                description,
                kind: TestCaseKind::Body { statements },
                location: Some(start_location),
            });
        }

        // The one-line form: `expression == expected`, split at the
        // outermost `==` (testing.md, TST-01).
        let line = self.parse_expression()?;
        self.skip_whitespace();

        if self.check(&TokenKind::Assign) {
            return Err(CompilerError::syntax_error_with_code(
                "A one-line test compares with `==`, not `=`",
                Some("Write `expression == expected`, e.g. `\"adds\": add(2, 3) == 5`".to_string()),
                Some(start_location),
                "SYN002",
            ));
        }
        let Expression::Binary(test_expression, BinaryOperator::Equal, expected_value, ..) = line
        else {
            return Err(CompilerError::syntax_error_with_code(
                "A one-line test is `expression == expected`",
                Some(
                    "Compare the tested expression with its expected value: `add(2, 3) == 5`; \
                     a test with setup or several checks uses the body form with `assert` lines"
                        .to_string(),
                ),
                Some(start_location),
                "SYN002",
            ));
        };
        let (test_expression, expected_value) = (*test_expression, *expected_value);

        Ok(TestCase {
            description,
            kind: TestCaseKind::Expression {
                test_expression,
                expected_value,
            },
            location: Some(start_location),
        })
    }

    /// Parse an endpoint test:
    ///
    /// ```text
    /// test "name"
    ///     METHOD "path" [json(...)] [header(...)]
    ///     status = N
    ///     json.field = value
    ///     json.field != null
    /// ```
    fn parse_endpoint_test(&mut self) -> Result<TestCase, CompilerError> {
        let start_location = self.current().location.clone();
        self.check_endpoint_test(&start_location);
        self.bump(); // consume `test`
        self.skip_whitespace();

        // Test name (string literal)
        let name = match self.current_kind() {
            TokenKind::StringLiteral(s) => {
                let s = s.clone();
                self.bump();
                s
            }
            _ => {
                return Err(CompilerError::syntax_error_with_code(
                    "Expected string literal after `test` in endpoint test",
                    Some("Use: test \"name\"".to_string()),
                    Some(self.current().location.clone()),
                    "SYN002",
                ));
            }
        };

        // Consume newline after the test name
        self.skip_whitespace();
        self.eat(&TokenKind::Newline);

        // Skip blank lines and indents to reach the HTTP request line
        while matches!(self.current_kind(), TokenKind::Newline) {
            self.bump();
        }
        while matches!(self.current_kind(), TokenKind::Indent(_)) {
            self.bump();
        }
        self.skip_whitespace();

        let request = self.parse_http_test_request()?;

        let mut assertions = Vec::new();

        // Parse zero or more assertion lines. Each one starts on a line of
        // its own after the request (or the previous assertion).
        loop {
            let saved = self.cursor;
            // An assertion starts a line of its own: the request (or the
            // previous assertion) has ended at a line break, or at the
            // indentation of the next line when the request parser already
            // skipped the break.
            if !matches!(
                self.current_kind(),
                TokenKind::Newline
                    | TokenKind::Indent(_)
                    | TokenKind::Comment(_)
                    | TokenKind::BlockComment(_)
            ) {
                break;
            }
            self.skip_whitespace();
            while matches!(self.current_kind(), TokenKind::Indent(_)) {
                self.bump();
            }

            // The next line is not an assertion: it is the next test case or
            // the end of the tests block. Put the cursor back before its
            // newline; `parse_tests_block` re-synchronises on it.
            if !self.is_http_assertion_start() {
                self.cursor = saved;
                break;
            }

            // A line that starts like an assertion but does not parse is an
            // error: dropping it would leave the test passing without
            // checking what the author wrote.
            assertions.push(self.parse_http_test_assertion()?);
        }

        let endpoint = EndpointTest {
            name: name.clone(),
            request,
            assertions,
            location: Some(start_location.clone()),
        };

        Ok(TestCase {
            description: Some(name),
            kind: TestCaseKind::Endpoint(endpoint),
            location: Some(start_location),
        })
    }

    /// Return true if the current token can start an HTTP test assertion
    /// (`status` identifier or `json` identifier).
    fn is_http_assertion_start(&self) -> bool {
        match self.current_kind() {
            TokenKind::Identifier(name) => name == "status" || name == "json",
            _ => false,
        }
    }

    /// Parse a single HTTP test request line:
    /// `METHOD "path" [json(...)] [header(...)]`
    ///
    /// HTTP methods are uppercase identifiers — they are NOT global reserved words.
    fn parse_http_test_request(&mut self) -> Result<HttpTestRequest, CompilerError> {
        let method = match self.current_kind() {
            TokenKind::Identifier(name) => {
                let m = match name.as_str() {
                    "GET" => HttpMethod::Get,
                    "POST" => HttpMethod::Post,
                    "PUT" => HttpMethod::Put,
                    "DELETE" => HttpMethod::Delete,
                    "PATCH" => HttpMethod::Patch,
                    other => {
                        return Err(CompilerError::syntax_error_with_code(
                            format!("Unknown HTTP method '{}' in endpoint test", other),
                            Some("Valid methods: GET POST PUT DELETE PATCH".to_string()),
                            Some(self.current().location.clone()),
                            "SYN002",
                        ));
                    }
                };
                self.bump();
                m
            }
            _ => {
                return Err(CompilerError::syntax_error_with_code(
                    "Expected HTTP method (GET POST PUT DELETE PATCH) in endpoint test",
                    None,
                    Some(self.current().location.clone()),
                    "SYN002",
                ));
            }
        };

        self.skip_whitespace();

        let path = match self.current_kind() {
            TokenKind::StringLiteral(s) => {
                let s = s.clone();
                self.bump();
                s
            }
            _ => {
                return Err(CompilerError::syntax_error_with_code(
                    "Expected path string after HTTP method",
                    None,
                    Some(self.current().location.clone()),
                    "SYN002",
                ));
            }
        };

        self.skip_whitespace();

        // Optional body: json(key: value, ...)
        let body = if let TokenKind::Identifier(name) = self.current_kind() {
            if name == "json" {
                self.bump(); // consume `json`
                self.skip_whitespace();
                self.expect(&TokenKind::LeftParen)?;
                self.skip_whitespace();

                let mut fields: Vec<(String, Expression)> = Vec::new();
                while !self.check(&TokenKind::RightParen) && !self.is_at_end() {
                    self.skip_whitespace();
                    let key = match self.current_kind() {
                        TokenKind::Identifier(k) => {
                            let k = k.clone();
                            self.bump();
                            k
                        }
                        _ => break,
                    };
                    self.skip_whitespace();
                    self.expect(&TokenKind::Colon)?;
                    self.skip_whitespace();
                    let val = self.parse_expression()?;
                    fields.push((key, val));
                    self.skip_whitespace();
                    if self.check(&TokenKind::Comma) {
                        self.bump();
                    }
                }
                self.expect(&TokenKind::RightParen)?;
                self.skip_whitespace();
                Some(fields)
            } else {
                None
            }
        } else {
            None
        };

        // Optional header: header("key": "value")
        let header = if let TokenKind::Identifier(name) = self.current_kind() {
            if name == "header" {
                self.bump(); // consume `header`
                self.skip_whitespace();
                self.expect(&TokenKind::LeftParen)?;
                self.skip_whitespace();
                let key = match self.current_kind() {
                    TokenKind::StringLiteral(k) => {
                        let k = k.clone();
                        self.bump();
                        k
                    }
                    _ => {
                        return Err(CompilerError::syntax_error_with_code(
                            "Expected string key in header(...)",
                            None,
                            Some(self.current().location.clone()),
                            "SYN002",
                        ));
                    }
                };
                self.skip_whitespace();
                self.expect(&TokenKind::Colon)?;
                self.skip_whitespace();
                let value = match self.current_kind() {
                    TokenKind::StringLiteral(v) => {
                        let v = v.clone();
                        self.bump();
                        v
                    }
                    _ => {
                        return Err(CompilerError::syntax_error_with_code(
                            "Expected string value in header(...)",
                            None,
                            Some(self.current().location.clone()),
                            "SYN002",
                        ));
                    }
                };
                self.skip_whitespace();
                self.expect(&TokenKind::RightParen)?;
                Some((key, value))
            } else {
                None
            }
        } else {
            None
        };

        Ok(HttpTestRequest {
            method,
            path,
            body,
            header,
        })
    }

    /// Parse a single HTTP test assertion line:
    /// - `status = N`
    /// - `json.field = value`
    /// - `json.field != null`
    /// - `json.field > N`
    fn parse_http_test_assertion(&mut self) -> Result<HttpTestAssertion, CompilerError> {
        let ident = match self.current_kind() {
            TokenKind::Identifier(name) => {
                let name = name.clone();
                self.bump();
                name
            }
            _ => {
                return Err(CompilerError::syntax_error_with_code(
                    "Expected assertion keyword (status or json)",
                    None,
                    Some(self.current().location.clone()),
                    "SYN002",
                ));
            }
        };

        match ident.as_str() {
            "status" => {
                self.skip_whitespace();
                let op = self.parse_http_comparison_op()?;
                self.skip_whitespace();
                let value = match self.current_kind() {
                    TokenKind::IntegerLiteral(n) => {
                        let n = *n;
                        self.bump();
                        n
                    }
                    _ => {
                        return Err(CompilerError::syntax_error_with_code(
                            "Expected integer status code after comparison operator",
                            None,
                            Some(self.current().location.clone()),
                            "SYN002",
                        ));
                    }
                };
                Ok(HttpTestAssertion::Status { op, value })
            }
            "json" => {
                // Parse dot-separated path: json.field  or  json.nested.field
                let mut path = Vec::new();
                while self.check(&TokenKind::Dot) {
                    self.bump(); // consume '.'
                                 // A segment is a field name, so a contextual keyword such
                                 // as `error` (`json.error`) is a valid segment.
                    match self.try_extract_var_name() {
                        Some(segment) => {
                            path.push(segment);
                            self.bump();
                        }
                        None => break,
                    }
                }

                self.skip_whitespace();

                // `!= null` shorthand
                if self.check(&TokenKind::NotEqual) {
                    self.bump(); // consume `!=`
                    self.skip_whitespace();
                    if let TokenKind::Identifier(kw) = self.current_kind() {
                        if kw == "null" || kw == "none" {
                            self.bump();
                            return Ok(HttpTestAssertion::JsonFieldNotNull { path });
                        }
                    }
                    if matches!(self.current_kind(), TokenKind::None) {
                        self.bump();
                        return Ok(HttpTestAssertion::JsonFieldNotNull { path });
                    }
                    // Fall through: treat as a regular comparison
                    let value = self.parse_expression()?;
                    return Ok(HttpTestAssertion::JsonField {
                        path,
                        op: HttpComparisonOp::NotEqual,
                        value,
                    });
                }

                let op = self.parse_http_comparison_op()?;
                self.skip_whitespace();

                // Check for `null` / `none` literal on the right side
                let is_null = match self.current_kind() {
                    TokenKind::Identifier(kw) => kw == "null" || kw == "none",
                    TokenKind::None => true,
                    _ => false,
                };

                if is_null && matches!(op, HttpComparisonOp::Equal) {
                    self.bump();
                    // json.field = null means "field must be null" — expressed as equality
                    let null_expr = Expression::Literal(crate::ast::Value::None);
                    return Ok(HttpTestAssertion::JsonField {
                        path,
                        op: HttpComparisonOp::Equal,
                        value: null_expr,
                    });
                }

                let value = self.parse_expression()?;
                Ok(HttpTestAssertion::JsonField { path, op, value })
            }
            other => Err(CompilerError::syntax_error_with_code(
                format!("Unknown assertion keyword '{}' in endpoint test", other),
                Some("Valid keywords: status, json".to_string()),
                Some(self.current().location.clone()),
                "SYN002",
            )),
        }
    }

    /// Parse a comparison operator token for endpoint test assertions.
    fn parse_http_comparison_op(&mut self) -> Result<HttpComparisonOp, CompilerError> {
        let op = match self.current_kind() {
            TokenKind::Assign => HttpComparisonOp::Equal,
            TokenKind::Equal => HttpComparisonOp::Equal,
            TokenKind::NotEqual => HttpComparisonOp::NotEqual,
            TokenKind::Less => HttpComparisonOp::Less,
            TokenKind::Greater => HttpComparisonOp::Greater,
            TokenKind::LessEqual => HttpComparisonOp::LessEqual,
            TokenKind::GreaterEqual => HttpComparisonOp::GreaterEqual,
            _ => {
                return Err(CompilerError::syntax_error_with_code(
                    "Expected comparison operator (= != < > <= >=) in assertion",
                    None,
                    Some(self.current().location.clone()),
                    "SYN002",
                ));
            }
        };
        self.bump();
        Ok(op)
    }

    /// Parse spec statement: spec "path/to/spec"
    /// AI metadata that links a function to its specification document
    pub(super) fn parse_spec(&mut self) -> Result<Statement, CompilerError> {
        let in_header = self.in_spec_header;
        let spec_token = self.expect(&TokenKind::Spec)?;
        self.skip_whitespace();

        if let TokenKind::StringLiteral(path) = self.current_kind() {
            let path = path.clone();
            self.bump();
            self.check_spec_line(&spec_token.location, &path, in_header);
            return Ok(Statement::Spec {
                path,
                location: Some(spec_token.location),
            });
        }

        Err(CompilerError::Syntax {
            context: Box::new(crate::error::ErrorContext {
                message: "Expected string literal after 'spec'".to_string(),
                location: Some(self.current().location.clone()),
                error_code: Some("SYN100".to_string()),
                severity: crate::error::ErrorSeverity::Error,
                ..Default::default()
            }),
        })
    }

    /// Parse intent statement: intent "description of purpose"
    /// AI metadata that describes a function's purpose in natural language
    pub(super) fn parse_intent(&mut self) -> Result<Statement, CompilerError> {
        let first_line = self.in_spec_header && self.header_first_line;
        let intent_token = self.expect(&TokenKind::Intent)?;
        self.check_intent(&intent_token.location, first_line);
        self.skip_whitespace();

        if let TokenKind::StringLiteral(desc) = self.current_kind() {
            let description = desc.clone();
            self.bump();
            return Ok(Statement::Intent {
                description,
                location: Some(intent_token.location),
            });
        }

        Err(CompilerError::Syntax {
            context: Box::new(crate::error::ErrorContext {
                message: "Expected string literal after 'intent'".to_string(),
                location: Some(self.current().location.clone()),
                error_code: Some("SYN101".to_string()),
                severity: crate::error::ErrorSeverity::Error,
                ..Default::default()
            }),
        })
    }

    /// Parse a build: top-level block that configures compiler behaviour.
    ///
    /// ```text
    /// build:
    ///     stripChecks = true
    /// ```
    ///
    /// `stripChecks` (`true` / `false`, default `false`) removes the `after`
    /// and `always` contract checks from the build, never `before`
    /// (decision 2.8, CON-12) — the same as `cln compile --release`.
    pub(super) fn parse_build_block(&mut self) -> Result<Statement, CompilerError> {
        let build_token = self.current().clone();
        let location = build_token.location.clone();

        // Consume the 'build' keyword
        self.bump();
        self.skip_whitespace();

        // Expect a colon after 'build'
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        // Skip optional newline between 'build:' and the indented body
        if matches!(self.current_kind(), TokenKind::Newline) {
            self.bump();
        }

        // Determine the indent level of the block body
        let block_level = self.current_indent_level_or(1);

        // Consume the opening indent token
        if matches!(self.current_kind(), TokenKind::Indent(_)) {
            self.bump();
        }

        // Default: every contract check is kept
        let mut strip_checks = false;

        // Parse key = value assignments inside the build block
        loop {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // A Dedent back to (or past) the enclosing level ends the block
            if let TokenKind::Dedent(level) = self.current_kind() {
                if *level < block_level {
                    self.bump();
                    break;
                }
            }

            // Any top-level keyword also signals the end of the build block
            if matches!(
                self.current_kind(),
                TokenKind::Functions
                    | TokenKind::Class
                    | TokenKind::Start
                    | TokenKind::Tests
                    | TokenKind::Import
                    | TokenKind::State
                    | TokenKind::Plugins
                    | TokenKind::Source
            ) {
                break;
            }

            match self.current_kind() {
                TokenKind::Identifier(key) if key == "stripChecks" => {
                    self.bump(); // consume 'stripChecks'
                    self.skip_whitespace();
                    self.expect(&TokenKind::Assign)?; // consume '='
                    self.skip_whitespace();
                    strip_checks = match self.current_kind() {
                        TokenKind::True => true,
                        TokenKind::False => false,
                        _ => {
                            let token = self.current().clone();
                            return Err(CompilerError::syntax_error_with_code(
                                format!(
                                    "Expected true or false for 'stripChecks', found '{}'",
                                    token.text
                                ),
                                Some(
                                    "Use `stripChecks = true` or `stripChecks = false`."
                                        .to_string(),
                                ),
                                Some(token.location.clone()),
                                "BLD001",
                            ));
                        }
                    };
                    self.bump();
                }
                // State `rules:` and their `build:` setting were replaced by
                // `always:` in `state:`, which is always checked (decision 3.4).
                TokenKind::Rules => {
                    let token = self.current().clone();
                    return Err(CompilerError::syntax_error_with_code(
                        "The `rules` build setting was removed with state `rules:`",
                        Some(
                            "State invariants are now an `always:` block in `state:`, checked \
                             after every change; `stripChecks = true` removes them from a build."
                                .to_string(),
                        ),
                        Some(token.location.clone()),
                        "BLD001",
                    ));
                }
                TokenKind::Indent(_) | TokenKind::Newline => {
                    self.bump();
                }
                _ => {
                    // grammar.ebnf `build_field = "stripChecks" , "=" , boolean`
                    let token = self.current();
                    return Err(CompilerError::parse_error(
                        format!("Unknown key '{}' in build: block", token.text),
                        Some(token.location.clone()),
                        Some(
                            "The only build: setting is `stripChecks = true | false`.".to_string(),
                        ),
                    ));
                }
            }
        }

        Ok(Statement::BuildBlock {
            strip_checks,
            location: Some(location),
        })
    }

    /// Parse a source: top-level block with spec and version fields
    /// ```text
    /// source:
    ///     spec "pricing/discount-rules"
    ///     version "abc123"
    /// ```
    pub(super) fn parse_source_block(&mut self) -> Result<Statement, CompilerError> {
        let source_token = self.expect(&TokenKind::Source)?;
        self.skip_whitespace();

        // Expect colon after "source"
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        let mut spec_path = String::new();
        let mut version: Option<String> = None;

        // Skip newline if present
        if matches!(self.current_kind(), TokenKind::Newline) {
            self.bump();
        }

        // Get the indent level
        let block_level = self.current_indent_level_or(1);

        // Consume the initial indent
        if matches!(self.current_kind(), TokenKind::Indent(_)) {
            self.bump();
        }

        // Parse key-value pairs inside the block
        loop {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // Check for dedent (end of block)
            if let TokenKind::Dedent(level) = self.current_kind() {
                if *level < block_level {
                    self.bump();
                    break;
                }
            }

            // Check for top-level keywords that end the source block
            if matches!(
                self.current_kind(),
                TokenKind::Functions
                    | TokenKind::Class
                    | TokenKind::Start
                    | TokenKind::Tests
                    | TokenKind::Import
                    | TokenKind::State
                    | TokenKind::Plugins
            ) {
                break;
            }

            match self.current_kind() {
                TokenKind::Spec => spec_path = self.parse_source_field_value("spec")?,
                TokenKind::Identifier(name) if name == "version" => {
                    version = Some(self.parse_source_field_value("version")?);
                }
                TokenKind::Indent(_) => {
                    self.bump();
                }
                TokenKind::Newline => {
                    self.bump();
                }
                _ => {
                    let token = self.current();
                    return Err(CompilerError::parse_error(
                        format!("Unknown key '{}' in source: block", token.text),
                        Some(token.location.clone()),
                        Some(
                            "A source: block holds `spec: \"path\"` and `version: \"id\"`."
                                .to_string(),
                        ),
                    ));
                }
            }
        }

        // AI-04: both keys, neither empty.
        let missing: Vec<&str> = [
            ("spec", spec_path.is_empty()),
            ("version", version.as_deref().is_none_or(str::is_empty)),
        ]
        .iter()
        .filter(|(_, missing)| *missing)
        .map(|(key, _)| *key)
        .collect();
        if !missing.is_empty() {
            let message = format!(
                "A `source:` block names both `spec` and `version`, neither empty: add {}",
                missing
                    .iter()
                    .map(|k| format!("`{k}: \"...\"`"))
                    .collect::<Vec<_>>()
                    .join(" and ")
            );
            let error = super::old_forms::old_form_error(
                "SYN002",
                message.clone(),
                "source:\n\tspec: \"docs/specs/pricing.md\"\n\tversion: \"v2.1.0\"",
                source_token.location.clone(),
            );
            if let Err(error) = self.old_form(
                "source-block",
                source_token.location.clone(),
                crate::migrate::collector::SiteKind::Todo { message },
                error,
            ) {
                self.errors.push(error);
            }
        }

        Ok(Statement::SourceBlock {
            spec_path,
            version,
            location: Some(source_token.location),
        })
    }

    /// The value of a `source:` field: `key "text"` or `key: "text"`
    /// (specification 1.0 §21 writes the colon form). The cursor is at the
    /// key.
    fn parse_source_field_value(&mut self, key: &str) -> Result<String, CompilerError> {
        let key_token = self.bump(); // consume the key
        self.skip_whitespace();
        // AI-05: one key form, `key: "text"`.
        if !self.eat(&TokenKind::Colon) {
            let error = super::old_forms::old_form_error(
                "SYN002",
                format!("Write the key with a colon: `{key}: \"...\"`"),
                "source:\n\tspec: \"docs/specs/pricing.md\"\n\tversion: \"v2.1.0\"",
                key_token.location.clone(),
            );
            if let Err(error) = self.old_form(
                "source-block",
                key_token.location.clone(),
                crate::migrate::collector::SiteKind::Replace {
                    old: key.to_string(),
                    new: format!("{key}:"),
                },
                error,
            ) {
                self.errors.push(error);
            }
        }
        self.skip_whitespace();
        if let TokenKind::StringLiteral(value) = self.current_kind() {
            let value = value.clone();
            self.bump();
            return Ok(value);
        }
        let token = self.current();
        Err(CompilerError::parse_error(
            format!(
                "Expected a string after '{}' in source: block, found {:?}",
                key, token.kind
            ),
            Some(token.location.clone()),
            None,
        ))
    }

    /// Parse a state: block containing state variable declarations
    pub(super) fn parse_state_block(&mut self) -> Result<crate::ast::StateBlock, CompilerError> {
        use crate::ast::{StateBlock, StateDeclaration, StateScope};

        // Consume "state" keyword
        self.expect(&TokenKind::State)?;
        self.skip_whitespace();

        // Consume ":"
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        let mut declarations: Vec<StateDeclaration> = Vec::new();
        let mut computed: Vec<crate::ast::ComputedDeclaration> = Vec::new(); // Populated when computed: blocks are parsed
        let mut seen_public = false;

        // Expect indentation for block body
        if !matches!(self.current_kind(), TokenKind::Indent(_))
            && !matches!(self.current_kind(), TokenKind::Newline)
        {
            return Err(CompilerError::parse_error(
                "Expected indented state declarations after 'state:'".to_string(),
                Some(self.current().location.clone()),
                Some("State declarations must be indented".to_string()),
            ));
        }

        // Skip newline if present
        if matches!(self.current_kind(), TokenKind::Newline) {
            self.bump();
        }

        // Get the indent level
        let block_level = self.current_indent_level_or(1);

        // Consume the initial indent
        if matches!(self.current_kind(), TokenKind::Indent(_)) {
            self.bump();
        }

        // Parse state declarations until we see a dedent or different token
        loop {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // Check for dedent (end of block)
            if let TokenKind::Dedent(level) = self.current_kind() {
                if *level < block_level {
                    self.bump();
                    break;
                }
            }

            // Check for other top-level keywords that end the state block
            if matches!(
                self.current_kind(),
                TokenKind::Functions
                    | TokenKind::Class
                    | TokenKind::Start
                    | TokenKind::Tests
                    | TokenKind::Import
                    | TokenKind::State
            ) {
                break;
            }

            // Parse a state declaration: type name = value
            // Look for a type identifier (integer, string, number, boolean, etc.)
            //
            // State declarations are private by default per the 2026-06-25 visibility flip.
            // A declaration becomes public only when it appears inside a `public:`
            // sub-section (parse_public_state_section).
            match self.current_kind() {
                TokenKind::Identifier(_) => {
                    if let Some(decls) = self.try_parse_state_type_block(true)? {
                        declarations.extend(decls);
                        continue;
                    }
                    let decl = self.parse_one_state_declaration(true, block_level, "state")?;
                    declarations.push(decl);

                    // Skip newline after declaration (if guard didn't consume it)
                    if matches!(self.current_kind(), TokenKind::Newline) {
                        self.bump();
                    }

                    // Check for next indent token
                    if let TokenKind::Indent(level) = self.current_kind() {
                        if *level == block_level {
                            self.bump(); // Continue parsing next declaration
                        } else if *level < block_level {
                            // End of block
                            break;
                        }
                    }
                }
                TokenKind::Newline => {
                    self.bump();
                }
                TokenKind::Indent(_) => {
                    self.bump();
                }
                // A dedent back to the state body level closes a nested
                // section (`public:`, `computed:`); the block continues.
                TokenKind::Dedent(_) => {
                    self.bump();
                }
                TokenKind::Computed => {
                    // Parse computed: block for derived state values
                    let computed_decls = self.parse_computed_block(block_level)?;
                    computed.extend(computed_decls);
                }
                // `rules:` and `guard` were replaced by `always:` (decision 3.4).
                TokenKind::Rules if matches!(self.peek_kind(), Some(TokenKind::Colon)) => {
                    return Err(self.unsupported_syntax_error(
                        "State `rules:` were replaced by an `always:` block in `state:`"
                            .to_string(),
                        "Write the conditions under `always:` at the end of `state:`; they are checked after every change to the state.",
                    ));
                }
                TokenKind::Always => {
                    // The state's invariants, checked after every change.
                    let rules_block = self.parse_state_always_block(block_level)?;
                    return Ok(StateBlock {
                        declarations,
                        computed,
                        rules: Some(rules_block),
                        scope: StateScope::App,
                        location: None,
                    });
                }
                // `watch` stands at the top level of the file, after
                // `state:` (grammar.ebnf `watch_block`), never inside it.
                TokenKind::Watch if self.get_current_indent_level() > 0 => {
                    return Err(self.unsupported_syntax_error(
                        "A `watch` block cannot be inside `state:`".to_string(),
                        "Move the `watch` block to the top level of the file, after `state:`.",
                    ));
                }
                TokenKind::Public if seen_public => {
                    return Err(self.unsupported_syntax_error(
                        "A `state:` block has at most one `public:` section".to_string(),
                        "Put every public state variable under the first `public:`.",
                    ));
                }
                TokenKind::Public => {
                    seen_public = true;
                    // Inline public: sub-section inside a state: block.
                    // Grammar (foundation/spec/grammar/grammar.ebnf §6.8a):
                    //   public_state_section = "public" ":" NEWLINE
                    //                          INDENT+ state_declaration
                    //                          { NEWLINE { empty_line } INDENT+ state_declaration }
                    // All state declarations inside this sub-section are public
                    // (visible to importing modules). State declarations outside
                    // this section default to private (SEM005).
                    let public_decls = self.parse_public_state_section(block_level)?;
                    declarations.extend(public_decls);
                }
                _ => {
                    // Unknown token, skip and continue
                    break;
                }
            }
        }

        Ok(StateBlock {
            declarations,
            computed,
            rules: None,            // No rules block present
            scope: StateScope::App, // Default to App scope for top-level state
            location: None,
        })
    }

    /// Parse one state declaration of the form `type_name var_name = initializer [guard]`.
    ///
    /// The caller must ensure that the current token is `TokenKind::Identifier(type_name)`.
    /// After this call the parser cursor is positioned immediately after the initializer
    /// expression (and optional guard clause); any trailing newline / indent tokens are
    /// left for the caller to handle as required by its loop invariant.
    ///
    /// # Parameters
    /// * `is_private`     – set on the returned `StateDeclaration::is_private` field
    /// * `guard_level`    – indent level of the declaration (see `reject_guard_clause`)
    /// * `context_label`  – human-readable label used in the "expected variable name"
    ///   error message (e.g. `"state"` or `"private state"`)
    fn parse_one_state_declaration(
        &mut self,
        is_private: bool,
        guard_level: usize,
        context_label: &str,
    ) -> Result<crate::ast::StateDeclaration, CompilerError> {
        use crate::ast::StateDeclaration;

        let location = self.current().location.clone();
        if !matches!(self.current_kind(), TokenKind::Identifier(_)) {
            return Err(CompilerError::parse_error(
                format!("Expected type identifier in {} declaration", context_label),
                Some(self.current().location.clone()),
                None,
            ));
        }
        // grammar.ebnf: state_declaration = type , identifier , "=" , ...
        // The full `type` production: `list<string>`, `integer:64`, `T?`, ...
        let type_ = self.parse_type()?;
        self.skip_whitespace();

        let var_name = if let TokenKind::Identifier(name) = self.current_kind() {
            let name = name.clone();
            let name_location = self.current().location.clone();
            self.check_declared_name(
                &name,
                &name_location,
                crate::migrate::collector::NameRole::Value,
            )?;
            self.bump();
            name
        } else {
            return Err(CompilerError::parse_error(
                format!("Expected variable name in {} declaration", context_label),
                Some(self.current().location.clone()),
                Some("State declarations must have format: type name = value".to_string()),
            ));
        };

        self.skip_whitespace();
        self.expect(&TokenKind::Assign)?;
        self.skip_whitespace();

        let initializer = self.parse_expression()?;
        self.reject_guard_clause(guard_level)?;

        Ok(StateDeclaration {
            name: var_name,
            type_,
            initializer,
            is_private,
            location: Some(location),
        })
    }

    /// A type block inside `state:` (`integer:` with indented `count = 0`
    /// lines) declares one state variable per line, all of the block's type
    /// (specification 1.0 §08: type blocks belong inside `start:`, `state:`
    /// or a function body). `None`, with nothing consumed, when the cursor
    /// is not at a `TYPE:` header.
    fn try_parse_state_type_block(
        &mut self,
        is_private: bool,
    ) -> Result<Option<Vec<crate::ast::StateDeclaration>>, CompilerError> {
        let start = self.cursor;
        let location = self.current().location.clone();
        let type_ = match self.parse_type() {
            Ok(type_) => type_,
            Err(_) => {
                // Not a type: the declaration parser reports the error.
                self.cursor = start;
                return Ok(None);
            }
        };
        let header_ends = self.check(&TokenKind::Colon)
            && matches!(
                self.look_ahead(1).kind,
                TokenKind::Newline | TokenKind::Comment(_) | TokenKind::Eof
            );
        if !header_ends {
            self.cursor = start;
            return Ok(None);
        }
        self.bump(); // ':'
        let assignments = self.parse_type_block_assignments()?;
        if assignments.is_empty() {
            return Err(CompilerError::parse_error(
                "Expected `name = value` lines in the type block".to_string(),
                Some(location),
                Some(
                    "Indent one `name = value` line per state variable below the type".to_string(),
                ),
            ));
        }
        assignments
            .into_iter()
            .map(|assignment| match assignment.initializer {
                Some(initializer) => Ok(crate::ast::StateDeclaration {
                    name: assignment.name,
                    type_: type_.clone(),
                    initializer,
                    is_private,
                    location: Some(location.clone()),
                }),
                None => Err(CompilerError::parse_error(
                    format!(
                        "Expected `= value` after state variable '{}'",
                        assignment.name
                    ),
                    Some(location.clone()),
                    None,
                )),
            })
            .collect::<Result<Vec<_>, _>>()
            .map(Some)
    }

    /// Parse an inline `public:` sub-section inside a `state:` block.
    ///
    /// Called when `TokenKind::Public` is encountered while parsing state declarations.
    /// Parses `public` `:` NEWLINE then each state declaration within it, marking
    /// all declarations `is_private: false` so that importing modules can read/write
    /// them (SEM005). Declarations outside this section default to `is_private: true`
    /// per the 2026-06-25 visibility flip.
    ///
    /// Grammar (foundation/spec/grammar/grammar.ebnf §6.8a):
    ///   public_state_section = "public" ":" NEWLINE
    ///                          INDENT+ state_declaration
    ///                          { NEWLINE { empty_line } INDENT+ state_declaration }
    fn parse_public_state_section(
        &mut self,
        parent_block_level: usize,
    ) -> Result<Vec<crate::ast::StateDeclaration>, CompilerError> {
        use crate::ast::StateDeclaration;

        // Consume "public"
        self.expect(&TokenKind::Public)?;
        self.skip_whitespace();

        // Consume ":"
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        // Consume trailing newline
        if matches!(self.current_kind(), TokenKind::Newline) {
            self.bump();
        }

        let mut public_decls: Vec<StateDeclaration> = Vec::new();

        loop {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // A dedent at or below the parent block level ends the public section.
            if let TokenKind::Dedent(level) = self.current_kind() {
                if *level <= parent_block_level {
                    break;
                }
                self.bump();
                continue;
            }

            // Top-level keywords exit the public section.
            if matches!(
                self.current_kind(),
                TokenKind::Functions
                    | TokenKind::Class
                    | TokenKind::Start
                    | TokenKind::Tests
                    | TokenKind::Import
                    | TokenKind::State
                    | TokenKind::Computed
                    | TokenKind::Rules
                    | TokenKind::Always
            ) {
                break;
            }

            // An indent at or below parent level signals the public section is over.
            if let TokenKind::Indent(level) = self.current_kind() {
                let lvl = *level;
                if lvl <= parent_block_level {
                    break;
                }
                self.bump(); // consume deeper indent
                self.skip_whitespace();
            }

            if self.is_at_end() {
                break;
            }

            // Parse a state declaration: type name = value [guard]
            match self.current_kind() {
                TokenKind::Identifier(_) => {
                    if let Some(decls) = self.try_parse_state_type_block(false)? {
                        public_decls.extend(decls);
                        continue;
                    }
                    let decl = self.parse_one_state_declaration(
                        false,
                        parent_block_level + 1,
                        "public state",
                    )?;
                    public_decls.push(decl);

                    // Consume trailing newline and check next indent.
                    if matches!(self.current_kind(), TokenKind::Newline) {
                        self.bump();
                    }

                    if let TokenKind::Indent(level) = self.current_kind() {
                        let lvl = *level;
                        if lvl <= parent_block_level {
                            break;
                        }
                        // Stay in the loop — next iteration consumes the indent.
                    }
                }
                TokenKind::Newline => {
                    self.bump();
                }
                TokenKind::Indent(_) => {
                    self.bump();
                }
                TokenKind::Dedent(_) => {
                    break;
                }
                _ => {
                    break;
                }
            }
        }

        Ok(public_decls)
    }

    /// Parse the `always:` block of a `state:` block: the state's
    /// invariants, one condition per line (decision 3.4).
    pub(super) fn parse_state_always_block(
        &mut self,
        parent_block_level: usize,
    ) -> Result<crate::ast::RulesBlock, CompilerError> {
        let location = Some(self.current().location.clone());

        // Consume "always" keyword
        self.expect(&TokenKind::Always)?;
        self.skip_whitespace();

        // Consume ":"
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        let mut rules = Vec::new();

        // Skip newline if present
        if matches!(self.current_kind(), TokenKind::Newline) {
            self.bump();
        }

        // Get the indent level for rules (should be deeper than parent block)
        let rules_level = self.current_indent_level_or(parent_block_level + 1);

        // Parse rule expressions until we leave this indent level
        loop {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // Skip any initial indent
            if let TokenKind::Indent(level) = self.current_kind() {
                if *level >= rules_level {
                    self.bump();
                } else {
                    break; // Dedent past rules block
                }
            }

            // Check for dedent (end of rules block)
            if let TokenKind::Dedent(level) = self.current_kind() {
                if *level < rules_level {
                    self.bump();
                    break;
                }
            }

            // Check for top-level keywords that end the rules block
            if matches!(
                self.current_kind(),
                TokenKind::Functions
                    | TokenKind::Class
                    | TokenKind::Start
                    | TokenKind::Tests
                    | TokenKind::Import
                    | TokenKind::State
            ) {
                break;
            }

            // Skip newlines between rules
            if matches!(self.current_kind(), TokenKind::Newline) {
                self.bump();
                continue;
            }

            // Parse a rule expression (must be boolean)
            if !matches!(
                self.current_kind(),
                TokenKind::Newline | TokenKind::Indent(_) | TokenKind::Dedent(_)
            ) {
                let rule = self.parse_expression_with_text()?;
                rules.push(rule);
            }

            // Skip trailing newline
            if matches!(self.current_kind(), TokenKind::Newline) {
                self.bump();
            }

            // Check for next line indent
            if let TokenKind::Indent(level) = self.current_kind() {
                if *level < rules_level {
                    break; // End of rules block
                }
            }
        }

        Ok(crate::ast::RulesBlock { rules, location })
    }

    /// Parse a computed: block inside a state block.
    ///
    /// Syntax:
    /// ```text
    /// computed:
    ///     string fullName
    ///         return firstName + " " + lastName
    /// ```
    ///
    /// Each computed declaration consists of:
    /// - A type keyword (integer, string, number, boolean, or a class name)
    /// - A name identifier
    /// - An indented body containing statements (must end with a `return`)
    pub(super) fn parse_computed_block(
        &mut self,
        parent_block_level: usize,
    ) -> Result<Vec<crate::ast::ComputedDeclaration>, CompilerError> {
        // Consume "computed" keyword
        self.expect(&TokenKind::Computed)?;
        self.skip_whitespace();

        // Consume ":"
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        let mut declarations: Vec<crate::ast::ComputedDeclaration> = Vec::new();

        // Skip newline if present
        if matches!(self.current_kind(), TokenKind::Newline) {
            self.bump();
        }

        // Determine the indent level for computed declarations
        // (should be one level deeper than the parent state block)
        let computed_level = self.current_indent_level_or(parent_block_level + 1);

        loop {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // Consume matching indent tokens
            if let TokenKind::Indent(level) = self.current_kind() {
                if *level >= computed_level {
                    self.bump();
                } else {
                    break;
                }
            }

            // Dedent handling: exit the block only if level drops below computed_level.
            // A Dedent at or above computed_level means a body block just ended —
            // consume it and continue to the next declaration.
            if let TokenKind::Dedent(level) = self.current_kind() {
                let level = *level;
                self.bump();
                if level < computed_level {
                    break;
                }
                continue;
            }

            // Top-level section keywords end the computed block
            if matches!(
                self.current_kind(),
                TokenKind::Functions
                    | TokenKind::Class
                    | TokenKind::Start
                    | TokenKind::Tests
                    | TokenKind::Import
                    | TokenKind::State
                    | TokenKind::Rules
            ) {
                break;
            }

            // Skip blank lines
            if matches!(self.current_kind(), TokenKind::Newline) {
                self.bump();
                continue;
            }

            // Parse the type name: integer | string | number | boolean | <Identifier>
            let header_level = self.get_current_indent_level();
            let decl_location = self.current().location.clone();
            let type_str = match self.current_kind() {
                TokenKind::Identifier(name) => {
                    let s = name.clone();
                    self.bump();
                    s
                }
                _ => {
                    // Not a type declaration — stop parsing computed block
                    break;
                }
            };

            self.skip_whitespace();

            // Parse the computed value name
            let var_name = match self.current_kind() {
                TokenKind::Identifier(name) => {
                    let n = name.clone();
                    self.bump();
                    n
                }
                _ => {
                    return Err(CompilerError::parse_error(
                        "Expected computed value name after type in computed: block".to_string(),
                        Some(self.current().location.clone()),
                        Some(
                            "Computed declarations must have format: <type> <name> (with indented body)"
                                .to_string(),
                        ),
                    ));
                }
            };

            // Convert type string to AST Type
            let type_ = match type_str.as_str() {
                "integer" => crate::ast::Type::Integer,
                "number" => crate::ast::Type::Number,
                "string" => crate::ast::Type::String,
                "boolean" => crate::ast::Type::Boolean,
                other => crate::ast::Type::Object(other.to_string()),
            };

            // Skip newline before the indented body
            if matches!(self.current_kind(), TokenKind::Newline) {
                self.bump();
            }

            let body = self.parse_block(header_level)?;

            if body.is_empty() {
                return Err(CompilerError::parse_error(
                    format!(
                        "Computed value '{}' has an empty body — it must contain a return statement",
                        var_name
                    ),
                    Some(decl_location.clone()),
                    Some("Add a return statement: `return <expression>`".to_string()),
                ));
            }

            declarations.push(crate::ast::ComputedDeclaration {
                name: var_name,
                type_,
                body,
                location: Some(decl_location),
            });

            // Skip trailing newline after each declaration
            if matches!(self.current_kind(), TokenKind::Newline) {
                self.bump();
            }

            // Check for indent continuing at same computed level
            if let TokenKind::Indent(level) = self.current_kind() {
                if *level < computed_level {
                    break;
                }
            }
        }

        Ok(declarations)
    }

    /// Parse a top-level `watch` block for reactive state observation.
    ///
    /// Syntax:
    /// ```text
    /// watch count:
    ///     print("Count changed")
    ///
    /// watch (firstName, lastName):
    ///     print("Name changed")
    /// ```
    ///
    /// The `watch` keyword is followed by one state variable name, or a
    /// parenthesised list of them, and then a colon. The indented body is executed whenever any of the named
    /// state variables change.
    pub(super) fn parse_watch_block(&mut self) -> Result<crate::ast::WatchBlock, CompilerError> {
        let header_level = self.get_current_indent_level();
        let location = Some(self.current().location.clone());

        // Consume "watch" keyword
        self.expect(&TokenKind::Watch)?;
        self.skip_whitespace();

        // One target (`watch count:`, `watch cart.count:`) or a list in
        // parentheses (`watch (firstName, lastName):`), decisions STA-06
        // and STA-09.
        let mut targets: Vec<String> = Vec::new();
        if self.eat(&TokenKind::LeftParen) {
            loop {
                self.skip_whitespace();
                targets.push(self.parse_watch_target()?);
                self.skip_whitespace();
                if self.eat(&TokenKind::Comma) {
                    continue;
                }
                self.expect(&TokenKind::RightParen)?;
                break;
            }
            self.skip_whitespace();
        } else {
            targets.push(self.parse_watch_target()?);
            self.skip_whitespace();
        }
        if !self.check(&TokenKind::Colon) {
            return Err(CompilerError::parse_error(
                format!(
                    "Expected ':' after the watch target, found {:?}",
                    self.current_kind()
                ),
                Some(self.current().location.clone()),
                Some(
                    "Watch one state variable (`watch count:`) or a list in parentheses \
                     (`watch (firstName, lastName):`)"
                        .to_string(),
                ),
            ));
        }

        // Consume ":"
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        // Skip newline before the body
        if matches!(self.current_kind(), TokenKind::Newline) {
            self.bump();
        }

        let body = self.parse_block(header_level)?;

        if body.is_empty() {
            return Err(CompilerError::parse_error(
                format!("Watch block for '{}' has an empty body", targets.join(", ")),
                location.clone(),
                Some("Add at least one statement to the watch block body".to_string()),
            ));
        }

        Ok(crate::ast::WatchBlock {
            targets,
            body,
            location,
        })
    }

    /// One watch target: a state name, or `module.name` for the state of a
    /// module imported by name.
    fn parse_watch_target(&mut self) -> Result<String, CompilerError> {
        let TokenKind::Identifier(name) = self.current_kind() else {
            return Err(CompilerError::parse_error(
                format!(
                    "Expected a state variable name in watch block, found {:?}",
                    self.current_kind()
                ),
                Some(self.current().location.clone()),
                Some(
                    "Watch one state variable (`watch count:`) or a list in parentheses \
                     (`watch (firstName, lastName):`)"
                        .to_string(),
                ),
            ));
        };
        let mut target = name.clone();
        self.bump();
        if self.check(&TokenKind::Dot) {
            self.bump();
            let member = self.expect_name()?;
            target.push('.');
            target.push_str(&member.text);
        }
        Ok(target)
    }

    /// `guard <condition> else "message"` under a state declaration was
    /// replaced by the `always:` block of `state:` (decision 3.4): an error
    /// pointing there. Nothing is consumed when the next line is not one.
    fn reject_guard_clause(&mut self, declaration_level: usize) -> Result<(), CompilerError> {
        let mut index = self.cursor;
        while matches!(
            self.tokens.get(index).map(|t| &t.kind),
            Some(TokenKind::Newline | TokenKind::Comment(_))
        ) {
            index += 1;
        }
        let deeper = matches!(
            self.tokens.get(index).map(|t| &t.kind),
            Some(TokenKind::Indent(level)) if *level > declaration_level
        );
        let is_guard = matches!(
            self.tokens.get(index + 1).map(|t| &t.kind),
            Some(TokenKind::Identifier(word)) if word == "guard"
        );
        if !(deeper && is_guard) {
            return Ok(());
        }
        Err(CompilerError::syntax_error_with_code(
            "`guard` was replaced by an `always:` block in `state:`",
            Some(
                "Write the condition under `always:` at the end of `state:`, using the \
                 state's name instead of `value`; it is checked after every change."
                    .to_string(),
            ),
            Some(self.tokens[index + 1].location.clone()),
            "SYN002",
        ))
    }

    /// Parse the one-line `libraries:` section (decision 2.2):
    /// `libraries: server, data`. Each short name is a library of the
    /// toolchain (`server` is the plugin `frame.server`).
    pub(super) fn parse_libraries_line(&mut self) -> Result<Vec<String>, CompilerError> {
        let header = self.bump(); // `libraries`
        self.expect(&TokenKind::Colon)?;
        let mut names = Vec::new();
        let example = "libraries: server, data";
        loop {
            match self.current_kind().clone() {
                TokenKind::Identifier(name) => {
                    let location = self.current().location.clone();
                    self.bump();
                    if matches!(self.current_kind(), TokenKind::Dot) {
                        self.bump();
                        let rest = self.expect_identifier()?;
                        let full = format!("{}.{}", name, rest.text);
                        if name != "frame" {
                            // A plugin outside the toolchain's libraries
                            // (`acme.greet`) keeps its full name.
                            names.push(full);
                            if matches!(self.current_kind(), TokenKind::Comma) {
                                self.bump();
                                continue;
                            }
                            break;
                        }
                        // `frame.server`: the library is named by its short name.
                        return Err(super::old_forms::old_form_error(
                            "SYN002",
                            format!(
                                "a library is named by its short name: write `{}`, not `{}`",
                                super::old_forms::library_short_name(&full),
                                full
                            ),
                            example,
                            location,
                        ));
                    }
                    names.push(super::old_forms::library_plugin_name(&name));
                }
                TokenKind::Newline | TokenKind::Eof | TokenKind::Comment(_) => break,
                _ => {
                    return Err(super::old_forms::old_form_error(
                        "SYN002",
                        "`libraries:` lists library names on one line, separated by commas"
                            .to_string(),
                        example,
                        self.current().location.clone(),
                    ));
                }
            }
            if matches!(self.current_kind(), TokenKind::Comma) {
                self.bump();
                continue;
            }
            match self.current_kind() {
                TokenKind::Newline | TokenKind::Eof | TokenKind::Comment(_) => break,
                _ => {
                    return Err(super::old_forms::old_form_error(
                        "SYN002",
                        "`libraries:` lists library names on one line, separated by commas"
                            .to_string(),
                        example,
                        self.current().location.clone(),
                    ));
                }
            }
        }
        if names.is_empty() {
            return Err(super::old_forms::old_form_error(
                "SYN002",
                "`libraries:` names at least one library".to_string(),
                example,
                header.location,
            ));
        }
        Ok(names)
    }

    /// Parse a plugins: block containing plugin names
    ///
    /// Syntax:
    /// ```text
    /// plugins:
    ///     frame.ui
    ///     frame.data
    /// ```
    pub(super) fn parse_plugins_block(&mut self) -> Result<Vec<String>, CompilerError> {
        // Consume "plugins" keyword
        self.expect(&TokenKind::Plugins)?;
        self.skip_whitespace();

        // Consume ":"
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        let mut plugin_names: Vec<String> = Vec::new();

        // Expect indentation for block body
        if !matches!(self.current_kind(), TokenKind::Indent(_))
            && !matches!(self.current_kind(), TokenKind::Newline)
        {
            return Err(CompilerError::parse_error(
                "Expected indented plugin names after 'plugins:'".to_string(),
                Some(self.current().location.clone()),
                Some("Plugin names must be indented. Example:\nlibraries: ui\n".to_string()),
            ));
        }

        // Skip newline if present
        if matches!(self.current_kind(), TokenKind::Newline) {
            self.bump();
        }

        // Get the indent level
        let block_level = self.current_indent_level_or(1);

        // Consume the initial indent
        if matches!(self.current_kind(), TokenKind::Indent(_)) {
            self.bump();
        }

        // Parse plugin names until we see a dedent or different token
        loop {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // Check for dedent (end of block)
            if let TokenKind::Dedent(level) = self.current_kind() {
                if *level < block_level {
                    self.bump();
                    break;
                }
            }

            // Check for other top-level keywords that end the plugins block
            if matches!(
                self.current_kind(),
                TokenKind::Functions
                    | TokenKind::Class
                    | TokenKind::Start
                    | TokenKind::Tests
                    | TokenKind::Import
                    | TokenKind::State
                    | TokenKind::Plugins
            ) {
                break;
            }

            // Parse a plugin name: identifier.identifier (e.g., frame.ui)
            match self.current_kind() {
                TokenKind::Identifier(first_part) => {
                    let mut plugin_name = first_part.clone();
                    self.bump();
                    self.skip_whitespace();

                    // Check for dot notation (plugin names must have dots)
                    if self.eat(&TokenKind::Dot) {
                        self.skip_whitespace();
                        let second_part = self.expect_identifier()?;
                        plugin_name.push('.');
                        plugin_name.push_str(&second_part.text);
                    }

                    debug!(plugin_name = %plugin_name, "Parsed plugin name");
                    plugin_names.push(plugin_name);
                }
                TokenKind::Newline => {
                    self.bump();
                }
                TokenKind::Indent(_) => {
                    self.bump();
                }
                TokenKind::Dedent(_) => {
                    break;
                }
                _ => {
                    // Unknown token, end the block
                    break;
                }
            }
        }

        Ok(plugin_names)
    }

    /// Parse an external function block
    ///
    /// External blocks declare WASM imports (functions provided by the host runtime).
    ///
    /// Syntax:
    /// ```clean
    /// external:
    ///     return_type function_name(params)
    ///
    /// external "module_name":
    ///     return_type function_name(params)
    /// ```
    pub(super) fn parse_external_block(
        &mut self,
    ) -> Result<Vec<crate::ast::ExternalFunction>, CompilerError> {
        let start_location = self.current().location.clone();

        // Consume "external" keyword
        self.bump();
        self.skip_whitespace();

        // Optional module name: external "http":
        let module = if let TokenKind::StringLiteral(s) = self.current_kind() {
            let m = s.clone();
            self.bump();
            self.skip_whitespace();
            m
        } else {
            "env".to_string() // Default WASM import module
        };

        // Consume ":"
        if !self.eat(&TokenKind::Colon) {
            return Err(CompilerError::parse_error(
                "Expected ':' after 'external' or 'external \"module\"'".to_string(),
                Some(self.current().location.clone()),
                Some("External blocks must end with a colon. Example:\nexternal:\n    string get_value()".to_string()),
            ));
        }
        self.skip_whitespace();

        let mut externals: Vec<crate::ast::ExternalFunction> = Vec::new();

        // Expect indentation for block body
        if !matches!(self.current_kind(), TokenKind::Indent(_))
            && !matches!(self.current_kind(), TokenKind::Newline)
        {
            return Err(CompilerError::parse_error(
                "Expected indented function declarations after 'external:'".to_string(),
                Some(self.current().location.clone()),
                Some("External function declarations must be indented. Example:\nexternal:\n    string get_value()".to_string()),
            ));
        }

        // Skip newline if present
        if matches!(self.current_kind(), TokenKind::Newline) {
            self.bump();
        }

        // Get the indent level
        let block_level = self.current_indent_level_or(1);

        // Consume the initial indent
        if matches!(self.current_kind(), TokenKind::Indent(_)) {
            self.bump();
        }

        // Parse external function declarations until we see a dedent or different token
        loop {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // Check for dedent (end of block)
            if let TokenKind::Dedent(level) = self.current_kind() {
                if *level < block_level {
                    self.bump();
                    break;
                }
            }

            // Check for other top-level keywords that end the external block
            if matches!(
                self.current_kind(),
                TokenKind::Functions
                    | TokenKind::Class
                    | TokenKind::Start
                    | TokenKind::Tests
                    | TokenKind::Import
                    | TokenKind::State
                    | TokenKind::Plugins
            ) {
                break;
            }

            // Check for another identifier at top level (might be start of next block)
            if let TokenKind::Identifier(name) = self.current_kind() {
                // A sized return type (`integer:32 f(...)`, grammar
                // `external_return_type = type`) is not a block header.
                let sized_type = matches!(name.as_str(), "integer" | "number")
                    && matches!(
                        self.tokens.get(self.cursor + 2).map(|t| &t.kind),
                        Some(TokenKind::IntegerLiteral(_) | TokenKind::Identifier(_))
                    );
                // Check if it's followed by a colon or is a known top-level pattern
                if (matches!(self.peek_kind(), Some(&TokenKind::Colon)) && !sized_type)
                    || name == "external"
                    || name == "start"
                {
                    break;
                }
            }

            // Parse an external function declaration: return_type name(params)
            match self.current_kind() {
                TokenKind::Identifier(type_name) => {
                    let return_type_location = self.current().location.clone();
                    // Check if this is "void" return type
                    let return_type = if type_name == "void" {
                        self.bump();
                        crate::ast::Type::Void
                    } else {
                        self.parse_type()?
                    };
                    Self::reject_handler_return_type(&return_type, &return_type_location)?;

                    self.skip_whitespace();

                    // Get function name
                    let func_name = self.expect_identifier()?.text.clone();
                    self.skip_whitespace();

                    // Parse parameters using external format: type name (not name: type)
                    self.expect(&TokenKind::LeftParen)?;
                    let parameters = self.parse_external_parameter_list()?;

                    debug!(
                        func_name = %func_name,
                        return_type = ?return_type,
                        param_count = parameters.len(),
                        module = %module,
                        "Parsed external function declaration"
                    );

                    externals.push(crate::ast::ExternalFunction {
                        name: func_name,
                        parameters,
                        return_type,
                        module: module.clone(),
                        location: Some(start_location.clone()),
                    });
                }
                TokenKind::Newline => {
                    self.bump();
                }
                TokenKind::Indent(_) => {
                    self.bump();
                }
                TokenKind::Dedent(_) => {
                    break;
                }
                _ => {
                    // Unknown token, end the block
                    break;
                }
            }
        }

        debug!(
            external_count = externals.len(),
            module = %module,
            "Finished parsing external block"
        );

        Ok(externals)
    }

    /// Parse external function parameter list
    ///
    /// External functions use the C-style format: `type name`, not Clean's `name: type`.
    /// Example: `string field_name, integer count` not `field_name: string, count: integer`
    pub(super) fn parse_external_parameter_list(
        &mut self,
    ) -> Result<Vec<crate::ast::Parameter>, CompilerError> {
        let mut parameters = Vec::new();

        self.skip_whitespace();

        while !self.check(&TokenKind::RightParen) && !self.is_at_end() {
            parameters.push(self.parse_external_parameter()?);
            self.skip_whitespace();

            if !self.eat(&TokenKind::Comma) {
                break;
            }
            self.skip_whitespace();
        }

        self.expect(&TokenKind::RightParen)?;

        Ok(parameters)
    }

    /// Parse a single external function parameter: `type name`
    pub(super) fn parse_external_parameter(
        &mut self,
    ) -> Result<crate::ast::Parameter, CompilerError> {
        // Parse type first
        let type_ = self.parse_type()?;
        self.skip_whitespace();

        // Parse parameter name
        let name_token = self.expect_identifier()?;
        let name = name_token.text.clone();

        Ok(crate::ast::Parameter {
            name,
            type_,
            default_value: None,
            default_location: None,
        })
    }

    // =========================================================================
    // VALIDATE BLOCK PARSING — Token-driven implementation
    //
    // Parses `validate schemaName:` top-level declarations and desugars them
    // into `Statement::ValidateDeclaration` nodes for the HIR to lower.
    // =========================================================================

    /// Parse a top-level `validate schemaName:` block.
    ///
    /// ```text
    /// validate userSchema:
    ///     name: string required length: 1 to 50
    ///     email: string required match: email
    ///     age: integer required min: 13 max: 120
    ///
    ///     messages:
    ///         default: "Invalid"
    ///         email: "Bad email"
    /// ```
    pub(super) fn parse_validate_block(&mut self) -> Result<Statement, CompilerError> {
        use crate::ast::{ValidateBlock, ValidateMessages};

        let location = Some(self.current().location.clone());
        // The level of the `validate` line: 0 at the top level, the body's
        // level as a statement.
        let header_level = self.get_current_indent_level();

        // Consume "validate" keyword (Identifier token)
        self.bump();
        self.skip_whitespace();

        // Schema name
        let name_tok = self.expect_identifier()?;
        let schema_name = name_tok.text.clone();

        self.skip_whitespace();
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();
        self.eat(&TokenKind::Newline);

        // Parse fields (indented lines until de-indent or messages:)
        let mut fields: Vec<crate::ast::ValidateField> = Vec::new();
        let mut messages: Option<ValidateMessages> = None;

        // Determine indentation level of the first field
        let indent_level = self.current_indent_level_or(1);

        loop {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // Consume indentation tokens at the start of each line
            if let TokenKind::Indent(_) = self.current_kind() {
                self.bump();
                self.skip_whitespace();
            }

            if self.is_at_end() {
                break;
            }

            // Exit if we've de-dented below the block level
            if let TokenKind::Dedent(level) = self.current_kind() {
                if *level < indent_level {
                    self.consume_dedents_to(header_level);
                    break;
                }
                self.bump();
                self.skip_whitespace();
                continue;
            }

            // Check if this is the `messages:` sub-block (identifier "messages" followed by colon)
            if let TokenKind::Identifier(name) = self.current_kind() {
                let name_clone = name.clone();
                if name_clone == "messages" {
                    // Peek to check for colon
                    if matches!(self.peek_kind(), Some(TokenKind::Colon)) {
                        messages = Some(self.parse_validate_messages_block()?);
                        self.consume_dedents_to(header_level);
                        break;
                    }
                }

                // Otherwise parse a field declaration
                // A bad field line is an error, never dropped (issue #115).
                // The rest of the block is skipped so the error is reported
                // once, not as a cascade of top-level errors.
                match self.parse_validate_field() {
                    Ok(field) => fields.push(field),
                    Err(error) => {
                        while !self.is_at_end() {
                            if let TokenKind::Dedent(level) = self.current_kind() {
                                if *level < indent_level {
                                    break;
                                }
                            }
                            self.bump();
                        }
                        self.consume_dedents_to(header_level);
                        return Err(error);
                    }
                }
            } else if matches!(self.current_kind(), TokenKind::Newline) {
                self.bump();
            } else {
                // Unknown token — stop parsing validate block
                break;
            }
        }

        Ok(Statement::ValidateDeclaration {
            schema: ValidateBlock {
                name: schema_name,
                fields,
                messages,
            },
            location,
        })
    }

    /// Parse a single `fieldName: type constraint...` line inside a validate block.
    /// A line that is not `name: type rules...` is an error (issue #115).
    fn parse_validate_field(&mut self) -> Result<crate::ast::ValidateField, CompilerError> {
        use crate::ast::{ValidateConstraint, ValidateField, ValidateFieldType};

        // Field name
        let name_tok = self.expect_identifier()?;
        let field_line = name_tok.location.line;
        let field_name = name_tok.text.clone();

        self.skip_whitespace();
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        // Field type keyword
        let type_tok = self.expect_identifier()?;
        let field_type = match type_tok.text.as_str() {
            "string" => ValidateFieldType::String,
            "integer" => ValidateFieldType::Integer,
            "number" => ValidateFieldType::Number,
            "boolean" => ValidateFieldType::Boolean,
            other => return Err(CompilerError::parse_error(
                format!(
                    "unsupported validate field type '{}' for field '{}'; expected string, integer, number, or boolean",
                    other, field_name
                ),
                Some(type_tok.location.clone()),
                Some(
                    "A validate block checks string, integer, number and boolean fields; \
                     check lists and nested objects with validator.each and validator.shape"
                        .to_string(),
                ),
            )),
        };

        // Constraints (zero or more, inline on the same line)
        let mut constraints: Vec<ValidateConstraint> = Vec::new();

        loop {
            while matches!(
                self.current_kind(),
                TokenKind::Comment(_) | TokenKind::BlockComment(_)
            ) {
                self.bump();
            }

            // Stop at the end of the line or of the file
            if self.is_at_end()
                || matches!(
                    self.current_kind(),
                    TokenKind::Newline | TokenKind::Dedent(_) | TokenKind::Indent(_)
                )
                || self.current().location.line != field_line
            {
                if matches!(self.current_kind(), TokenKind::Newline) {
                    self.bump();
                }
                break;
            }

            // Each constraint starts with a keyword identifier
            match self.current_kind() {
                TokenKind::Identifier(kw) => {
                    let kw_clone = kw.clone();
                    match kw_clone.as_str() {
                        "required" => {
                            self.bump();
                            constraints.push(ValidateConstraint::Required);
                        }
                        "trim" => {
                            self.bump();
                            constraints.push(ValidateConstraint::Trim);
                        }
                        "length" => {
                            self.bump();
                            self.skip_whitespace();
                            self.expect(&TokenKind::Colon)?;
                            self.skip_whitespace();
                            let min_expr = self.parse_expression()?;
                            self.skip_whitespace();
                            // Consume `to` keyword
                            match self.current_kind() {
                                TokenKind::To | TokenKind::Identifier(_) => {
                                    self.bump();
                                }
                                _ => {}
                            }
                            self.skip_whitespace();
                            let max_expr = self.parse_expression()?;
                            constraints.push(ValidateConstraint::Length {
                                min: Box::new(min_expr),
                                max: Box::new(max_expr),
                            });
                        }
                        "min" => {
                            self.bump();
                            self.skip_whitespace();
                            self.expect(&TokenKind::Colon)?;
                            self.skip_whitespace();
                            let expr = self.parse_expression()?;
                            constraints.push(ValidateConstraint::Min(Box::new(expr)));
                        }
                        "max" => {
                            self.bump();
                            self.skip_whitespace();
                            self.expect(&TokenKind::Colon)?;
                            self.skip_whitespace();
                            let expr = self.parse_expression()?;
                            constraints.push(ValidateConstraint::Max(Box::new(expr)));
                        }
                        "match" => {
                            self.bump();
                            self.skip_whitespace();
                            self.expect(&TokenKind::Colon)?;
                            self.skip_whitespace();
                            let pattern_tok = self.expect_identifier()?;
                            constraints.push(ValidateConstraint::Match(pattern_tok.text.clone()));
                        }
                        "oneOf" => {
                            self.bump();
                            self.skip_whitespace();
                            self.expect(&TokenKind::Colon)?;
                            self.skip_whitespace();
                            let mut values = Vec::new();
                            loop {
                                self.skip_whitespace();
                                let val_expr = self.parse_expression()?;
                                values.push(val_expr);
                                self.skip_whitespace();
                                if self.eat(&TokenKind::Comma) {
                                    // continue to next value
                                } else {
                                    break;
                                }
                            }
                            constraints.push(ValidateConstraint::OneOf(values));
                        }
                        "custom" => {
                            self.bump();
                            self.skip_whitespace();
                            self.expect(&TokenKind::Colon)?;
                            self.skip_whitespace();
                            let fn_tok = self.expect_identifier()?;
                            constraints.push(ValidateConstraint::Custom(fn_tok.text.clone()));
                        }
                        other => {
                            // An unknown rule word is an error, never ignored (issue #114).
                            return Err(CompilerError::parse_error(
                                format!(
                                    "unknown validate rule '{}' for field '{}'",
                                    other, field_name
                                ),
                                Some(self.current().location.clone()),
                                Some(VALIDATE_RULES_HELP.to_string()),
                            ));
                        }
                    }
                }
                _ => {
                    return Err(CompilerError::parse_error(
                        format!(
                            "unexpected '{}' in the rules of validate field '{}'",
                            self.current().text,
                            field_name
                        ),
                        Some(self.current().location.clone()),
                        Some(VALIDATE_RULES_HELP.to_string()),
                    ));
                }
            }
        }

        Ok(ValidateField {
            name: field_name,
            field_type,
            constraints,
        })
    }

    /// Parse the `messages:` sub-block inside a validate block.
    ///
    /// ```text
    ///     messages:
    ///         default: "Invalid"
    ///         email: "Bad email"
    /// ```
    fn parse_validate_messages_block(
        &mut self,
    ) -> Result<crate::ast::ValidateMessages, CompilerError> {
        use crate::ast::ValidateMessages;

        // Consume "messages"
        self.bump();
        self.skip_whitespace();
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();
        self.eat(&TokenKind::Newline);

        let mut default_message: Option<String> = None;
        let mut field_messages: Vec<(String, String)> = Vec::new();

        // Determine indentation level of the message entries
        let indent_level = self.current_indent_level_or(2);

        loop {
            self.skip_whitespace();
            if self.is_at_end() {
                break;
            }

            // Consume indentation tokens at the start of each message line
            if let TokenKind::Indent(_) = self.current_kind() {
                self.bump();
                self.skip_whitespace();
            }

            if self.is_at_end() {
                break;
            }

            if let TokenKind::Dedent(level) = self.current_kind() {
                if *level < indent_level {
                    self.bump();
                    break;
                }
                self.bump();
                self.skip_whitespace();
                continue;
            }

            if matches!(self.current_kind(), TokenKind::Newline) {
                self.bump();
                continue;
            }

            // Key: either "default" or an identifier
            let key = match self.current_kind() {
                TokenKind::Identifier(k) => k.clone(),
                // `default` is a keyword (grammar.ebnf §8.9 `validate_message_entry`)
                TokenKind::Default => "default".to_string(),
                _ => break,
            };
            self.bump();
            self.skip_whitespace();
            self.expect(&TokenKind::Colon)?;
            self.skip_whitespace();

            // Value: string literal
            let msg_text = match self.current_kind() {
                TokenKind::StringLiteral(s) => {
                    let text = s.clone();
                    self.bump();
                    text
                }
                _ => {
                    let loc = Some(self.current().location.clone());
                    return Err(CompilerError::parse_error(
                        format!(
                            "expected string literal for validate message '{}': key",
                            key
                        ),
                        loc,
                        None,
                    ));
                }
            };

            self.skip_whitespace();
            self.eat(&TokenKind::Newline);

            if key == "default" {
                default_message = Some(msg_text);
            } else {
                field_messages.push((key, msg_text));
            }
        }

        Ok(ValidateMessages {
            default_message,
            field_messages,
        })
    }

    /// Parse a `schemaName.check expr:` statement inside a function body.
    ///
    /// ```text
    /// userSchema.check formData:
    ///     ok: print "valid"
    ///     error: print errors[0]
    /// ```
    ///
    /// Called from statement parsing when `identifier ~ "." ~ Identifier("check")` is detected.
    pub(super) fn parse_validate_check_stmt(
        &mut self,
        schema_name: String,
        location: crate::ast::SourceLocation,
    ) -> Result<Statement, CompilerError> {
        use crate::ast::ValidateCheckBlock;

        // "check" has already been identified as the next identifier after ".".
        // Consume the "check" identifier.
        self.bump();
        self.skip_whitespace();

        // Parse the input expression (everything up to the colon)
        let input = self.parse_expression()?;
        self.skip_whitespace();
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();
        self.eat(&TokenKind::Newline);

        // Parse the ok: branch
        let ok_branch = self.parse_validate_check_branch("ok")?;

        // Parse the error: branch
        let error_branch = self.parse_validate_check_branch("error")?;

        Ok(Statement::ValidateCheck {
            check: ValidateCheckBlock {
                schema_name,
                input: Box::new(input),
                ok_branch,
                error_branch,
            },
            location: Some(location),
        })
    }

    /// Parse a single labelled branch (`ok:` or `error:`) inside a `.check` block.
    ///
    /// Supports both inline style:  `ok: print "valid"`
    /// and block style:
    ///   ```text
    ///   ok:
    ///       print "valid"
    ///       print "done"
    ///   ```
    fn parse_validate_check_branch(
        &mut self,
        branch_name: &str,
    ) -> Result<Vec<Statement>, CompilerError> {
        // Consume indentation before the branch label
        self.skip_whitespace();
        while let TokenKind::Indent(_) = self.current_kind() {
            self.bump();
            self.skip_whitespace();
        }
        let header_level = self.get_current_indent_level();

        // Expect the branch label identifier ("ok" or "error").
        // "error" lexes as TokenKind::Error (a keyword), so accept both Identifier and Error tokens.
        let label_tok = match self.current_kind() {
            TokenKind::Identifier(_) => self.bump(),
            TokenKind::Error => self.bump(),
            _ => {
                let token = self.current();
                return Err(CompilerError::parse_error(
                    format!(
                        "expected '{}:' in validate check block, found {:?}",
                        branch_name, token.kind
                    ),
                    Some(token.location.clone()),
                    None,
                ));
            }
        };
        // Normalise the text for the Error keyword token
        let label_text = match &label_tok.kind {
            TokenKind::Error => "error".to_string(),
            _ => label_tok.text.clone(),
        };
        if label_text != branch_name {
            return Err(CompilerError::parse_error(
                format!(
                    "expected '{}:' in validate check block, found '{}'",
                    branch_name, label_text
                ),
                Some(label_tok.location.clone()),
                None,
            ));
        }
        self.skip_whitespace();
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        let mut body: Vec<Statement> = Vec::new();

        // A deeper indent (`skip_whitespace` consumed the newline) starts a
        // block-style branch: the body on the following lines.
        if matches!(self.current_kind(), TokenKind::Indent(level) if *level > header_level) {
            body = self.parse_block(header_level)?;
            // The block ends at the Dedent that returns to the label's own
            // level. That Dedent belongs to this branch: leaving it in place
            // hides the sibling label (`error:`) that follows.
            if matches!(self.current_kind(), TokenKind::Dedent(level) if *level == header_level) {
                self.bump();
            }
        } else {
            // Inline style: the one statement on the label's line. (A
            // statement may consume its own newline, so the next line — the
            // `error:` label — must not be read as part of this branch.)
            body.push(self.parse_statement()?);
            self.skip_whitespace();
            self.eat(&TokenKind::Newline);
        }

        Ok(body)
    }

    /// Parse a `screen Name:` block.
    ///
    /// Syntax:
    /// ```text
    /// screen Home:
    ///     state:
    ///         integer count = 0
    ///     watch count:
    ///         print("changed")
    ///     functions:
    ///         void show()
    ///             print(count)
    /// ```
    ///
    /// Returns a `Statement::ScreenBlockStmt` which is then pushed into
    /// `Program::screen_blocks` by the caller in `parse_program`.
    pub(super) fn parse_screen_block(&mut self) -> Result<crate::ast::Statement, CompilerError> {
        let location = Some(self.current().location.clone());

        // Consume "screen" keyword
        self.expect(&TokenKind::Screen)?;
        self.skip_whitespace();

        // grammar.ebnf §6.10: screen_block = "screen" , identifier , ":" ...
        if matches!(self.current_kind(), TokenKind::Colon) {
            return Err(self.unsupported_syntax_error(
                "a `screen` block needs a name".to_string(),
                "screen Home:\n\tstate:\n\t\tinteger count = 0",
            ));
        }
        let name = self.expect_name()?.text.clone();
        self.skip_whitespace();

        // Consume ":"
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        // Skip newline before the indented body
        if matches!(self.current_kind(), TokenKind::Newline) {
            self.bump();
        }

        let mut state: Option<crate::ast::StateBlock> = None;
        let mut watch_blocks: Vec<crate::ast::WatchBlock> = Vec::new();
        let mut functions: Vec<crate::ast::Function> = Vec::new();
        let mut body_level: Option<usize> = None;

        // Parse indented body items until we dedent back to top level.
        while !self.is_at_end() {
            self.skip_whitespace();
            // Skip empty lines
            while matches!(self.current_kind(), TokenKind::Newline) {
                self.bump();
                self.skip_whitespace();
            }

            if self.is_at_end() {
                break;
            }

            // A Dedent below the screen body's own indentation means we've
            // exited the screen. A Dedent back to the body level only closes
            // a nested block (a `watch` body, say) and the screen continues.
            if let TokenKind::Dedent(level) = self.current_kind() {
                let level = *level;
                self.bump();
                if body_level.is_some_and(|body| level >= body) {
                    continue;
                }
                break;
            }

            // Skip over Indent tokens entering the screen body
            if let TokenKind::Indent(level) = self.current_kind() {
                body_level.get_or_insert(*level);
                self.bump();
                self.skip_whitespace();
                if self.is_at_end() {
                    break;
                }
            }

            match self.current_kind() {
                TokenKind::State => match self.parse_state_block() {
                    Ok(mut sb) => {
                        sb.scope = crate::ast::StateScope::Screen;
                        state = Some(sb);
                    }
                    Err(e) => return Err(e),
                },
                TokenKind::Watch => match self.parse_watch_block() {
                    Ok(wb) => watch_blocks.push(wb),
                    Err(e) => return Err(e),
                },
                TokenKind::Functions => match self.parse_functions_block() {
                    Ok(mut fns) => functions.append(&mut fns),
                    Err(e) => return Err(e),
                },
                // Any top-level keyword (class, start, screen) means we've
                // left the screen body even without an explicit Dedent.
                TokenKind::Class | TokenKind::Function | TokenKind::Start | TokenKind::Screen => {
                    break;
                }
                _ => {
                    // Unknown token inside screen body — skip and continue
                    let token = self.current();
                    self.errors.push(CompilerError::parse_error(
                        format!(
                            "Unexpected token inside screen '{}' body: {:?}",
                            name, token.kind
                        ),
                        Some(token.location.clone()),
                        Some(
                            "Screen body may contain: state:, watch <name>:, functions:"
                                .to_string(),
                        ),
                    ));
                    self.bump();
                }
            }
        }

        Ok(crate::ast::Statement::ScreenBlockStmt {
            name,
            state,
            watch_blocks,
            functions,
            location,
        })
    }
}
