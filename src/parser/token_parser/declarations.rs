//! Declaration parsing methods for the token-driven parser.
//!
//! This module handles all declaration-level constructs for `TokenParser`:
//! - `parse_start_function` / `parse_functions_block`
//! - `parse_function_in_block` — function inside `functions:` block
//! - `parse_class` / `parse_class_body` / `parse_field` / `parse_constructor`
//! - `parse_import` / `parse_import_item`
//! - `parse_type`
//! - `parse_block` — the indentation-aware statement block
//! - `expect_identifier` / `expect_name` — token utilities

use super::TokenParser;
use crate::ast::{
    Capability, CapabilityMethod, Class, Constructor, Expression, Field, Function,
    FunctionModifier, ImportItem, ListBehavior, Parameter, SourceLocation, Statement, Type,
    Visibility,
};
use crate::error::CompilerError;
use crate::lexer::specification_token::{Token, TokenKind};

impl TokenParser {
    /// Parse start: block (entry point)
    /// Example: start:
    ///             print("Hello")
    pub(super) fn parse_start_function(&mut self) -> Result<Function, CompilerError> {
        let header_level = self.get_current_indent_level();
        let start_token = self.expect(&TokenKind::Start)?;
        let location = start_token.location.clone();

        self.skip_whitespace();

        // FUNC006 (decision 1.10, FUN-01): `start:` takes no parameters.
        if self.check(&TokenKind::LeftParen) {
            self.errors.push(CompilerError::syntax_error_with_code(
                "`start:` takes no parameters",
                Some("remove these parameters: write `start:`".to_string()),
                Some(self.current().location.clone()),
                "FUNC006",
            ));
            // Skip the parameter list and go on with the block.
            while !matches!(
                self.current_kind(),
                TokenKind::Colon | TokenKind::Newline | TokenKind::Eof
            ) {
                self.bump();
            }
        }

        // Expect colon for block syntax
        self.expect(&TokenKind::Colon)?;

        self.skip_whitespace();
        let mark = crate::migrate::collector::mark();
        let body = self.parse_block(header_level)?;
        crate::migrate::collector::scope_values_since(
            mark,
            location.line,
            self.last_content_line(),
        );

        Ok(Function {
            name: "start".to_string(),
            type_parameters: Vec::new(),
            type_constraints: Vec::new(),
            parameters: Vec::new(), // start: has no parameters
            return_type: Type::Void,
            body,
            description: None,
            visibility: Visibility::Public,
            modifier: FunctionModifier::None,
            location: Some(location),
        })
    }

    /// Parse a functions: block containing multiple function definitions
    pub(super) fn parse_functions_block(&mut self) -> Result<Vec<Function>, CompilerError> {
        // Consume "functions" keyword
        self.expect(&TokenKind::Functions)?;
        self.skip_whitespace();

        // Consume ":"
        self.expect(&TokenKind::Colon)?;
        // grammar.ebnf `functions_block`: "functions" ":" NEWLINE.
        self.expect_header_line_end("`functions:`", "functions:\n\tinteger f()\n\t\treturn 1")?;
        self.skip_whitespace();

        // Skip newline after colon
        self.eat(&TokenKind::Newline);
        self.skip_whitespace();

        let mut functions = Vec::new();
        let mut public_sections = 0;

        // Determine the functions block's indentation level
        // Functions should be indented one level from the "functions:" line (which is at level 0)
        let functions_block_level = self.current_indent_level_or(1);

        // Parse functions until we hit a dedent or EOF
        // Functions in a functions: block are indented relative to the "functions:" line
        let mut break_outer = false;
        while !self.is_at_end() {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // Consume Dedent tokens within the functions block
            // When we see a Dedent that exits the functions block (goes below our level),
            // DO NOT consume it - let the parent handle it
            while let TokenKind::Dedent(dedent_level) = self.current_kind() {
                let level = *dedent_level;
                if level < functions_block_level {
                    // This Dedent exits the functions block - DON'T consume it
                    // Set flag to break from outer loop
                    break_outer = true;
                    break;
                }
                self.bump(); // Only consume dedents at or above our level
                self.skip_whitespace();
            }

            if break_outer || self.is_at_end() {
                break;
            }

            // CRITICAL: Check if we're at a top-level construct (end of functions block)
            // This must happen BEFORE trying to parse as a function
            // Note: Start is not included here because it can be used as a method name
            if matches!(
                self.current_kind(),
                TokenKind::Class | TokenKind::Functions | TokenKind::Tests | TokenKind::Import
            ) {
                break;
            }

            // Check if Start is followed by Colon (top-level start: block, not a method name)
            if matches!(self.current_kind(), TokenKind::Start) {
                let saved = self.cursor;
                self.bump();
                self.skip_whitespace();
                let is_block = self.check(&TokenKind::Colon);
                self.cursor = saved;
                if is_block {
                    break;
                }
            }

            // Also check if we see a Dedent that would exit the block
            if let TokenKind::Dedent(dedent_level) = self.current_kind() {
                if *dedent_level < functions_block_level {
                    // We're at a Dedent that exits the functions block
                    break;
                }
            }

            // Check if we're still in the functions block (indented content)
            // If we hit a non-indented line or EOF, we're done
            match self.current_kind() {
                TokenKind::Indent(_) => {
                    // Still in the block, parse the next function
                    self.skip_indentation();

                    // Check for inline public: sub-section
                    // Grammar (foundation/spec/grammar/grammar.ebnf §6.2a):
                    //   public_functions_section = INDENT+ "public" ":" NEWLINE function_declaration_line+
                    if matches!(self.current_kind(), TokenKind::Public) {
                        self.count_public_section(&mut public_sections, "a `functions:` block")?;
                        let public_funcs =
                            self.parse_public_functions_section(functions_block_level, false)?;
                        functions.extend(public_funcs);
                        continue;
                    }

                    // Check if this line starts a function signature
                    // Functions can optionally start with a return type or keyword that can be used as a name
                    match self.current_kind() {
                        kind if Self::starts_function_line(kind)
                            || matches!(kind, TokenKind::Start) =>
                        {
                            functions.push(self.parse_function_in_block()?)
                        }
                        _ => {
                            // Not a function, might be end of block
                            break;
                        }
                    }
                }
                // A `public:` section after a private function: the dedent
                // that closed the previous body leaves no Indent token here.
                TokenKind::Public => {
                    self.count_public_section(&mut public_sections, "a `functions:` block")?;
                    let public_funcs =
                        self.parse_public_functions_section(functions_block_level, false)?;
                    functions.extend(public_funcs);
                }
                // Direct identifier or keyword without Indent token - still in functions block
                // This happens when functions are at the same indentation level
                kind if Self::starts_function_line(kind) || matches!(kind, TokenKind::Start) => {
                    functions.push(self.parse_function_in_block()?)
                }
                _ => {
                    // No indentation = end of functions block
                    break;
                }
            }
        }

        // DON'T consume trailing Dedents - let parse_program handle them
        Ok(functions)
    }

    /// A class body and a `functions:` block have one `public:` section
    /// (decision CLS-12): a second one is SYN002.
    fn count_public_section(&self, count: &mut usize, place: &str) -> Result<(), CompilerError> {
        *count += 1;
        if *count < 2 {
            return Ok(());
        }
        use crate::error::{ErrorContext, ErrorType};
        Err(CompilerError::Syntax {
            context: Box::new(
                ErrorContext::new(
                    format!("{place} has one `public:` section: this is a second one"),
                    Some("Move these members into the first `public:` section".to_string()),
                    ErrorType::Syntax,
                    Some(self.current().location.clone()),
                )
                .with_error_code("SYN002"),
            ),
        })
    }

    /// Parse an inline `public:` sub-section inside a `functions:` block.
    ///
    /// Called after the leading indent and the `public` keyword have been detected.
    /// Consumes `public` `:` NEWLINE then parses each function inside the section,
    /// setting `visibility: Visibility::Public` on each one before returning them.
    /// Functions outside this section remain `Visibility::Private` (the new default
    /// per the 2026-06-25 visibility flip).
    ///
    /// Grammar (foundation/spec/grammar/grammar.ebnf §6.2a):
    ///   public_functions_section = INDENT+ "public" ":" NEWLINE
    ///                              function_declaration_line
    ///                              { NEWLINE { empty_line } function_declaration_line }
    fn parse_public_functions_section(
        &mut self,
        parent_block_level: usize,
        member: bool,
    ) -> Result<Vec<Function>, CompilerError> {
        // Consume "public"
        self.expect(&TokenKind::Public)?;
        self.skip_whitespace();

        // Consume ":"
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        // Consume trailing newline
        self.eat(&TokenKind::Newline);
        self.skip_whitespace();

        let mut public_functions: Vec<Function> = Vec::new();

        // The public functions are indented one level deeper than the parent block.
        // We parse them in the same manner as regular functions in a functions: block,
        // but mark each one public after parsing (overriding the new Private default).
        loop {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }

            // A dedent at or below the parent block level exits the public section.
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
                TokenKind::Class
                    | TokenKind::Functions
                    | TokenKind::Tests
                    | TokenKind::Import
                    | TokenKind::State
                    | TokenKind::Start
            ) {
                break;
            }

            // An indent token that brings us to the functions block level or higher:
            // the public sub-section ends when indentation drops back to parent level.
            if let TokenKind::Indent(level) = self.current_kind() {
                let lvl = *level;
                if lvl <= parent_block_level {
                    // Back to parent level - public section is over.
                    break;
                }
                // Consume the deeper indent and continue parsing.
                self.bump();
                self.skip_whitespace();
            }

            if self.is_at_end() {
                break;
            }

            // Check if we're still inside the public section by peeking at what follows.
            match self.current_kind() {
                kind if Self::starts_function_line(kind) => {
                    self.member_names = member;
                    let mut func = self.parse_function_in_block()?;
                    func.visibility = Visibility::Public;
                    public_functions.push(func);
                }
                TokenKind::Newline => {
                    self.bump();
                }
                _ => {
                    // Nothing more belongs to this public section.
                    break;
                }
            }
        }

        Ok(public_functions)
    }

    /// Parse a single function within a functions: block
    /// Functions in a block have the format: [return_type] name(params)
    pub(super) fn parse_function_in_block(&mut self) -> Result<Function, CompilerError> {
        let header_level = self.get_current_indent_level();
        let start_location = self.current().location.clone();
        let member = std::mem::replace(&mut self.member_names, false);
        let name_role = if member {
            crate::migrate::collector::NameRole::Member
        } else {
            crate::migrate::collector::NameRole::Function
        };

        // Save position in case we need to backtrack
        let saved_cursor = self.cursor;

        // grammar.ebnf `function_in_block` has no modifier slot. `async`
        // followed by more of a header (`async string f()`) is a leftover
        // modifier from other languages; a function named `async()` is fine.
        if matches!(self.current_kind(), TokenKind::Identifier(name) if name == "async")
            && !matches!(self.peek_kind(), Some(TokenKind::LeftParen))
        {
            return Err(self.unsupported_syntax_error(
                "`async` is not a Clean Language function modifier: declare the function \
                 without it and run it asynchronously at the call site with \
                 `later name = start f()` or `background f()`"
                    .to_string(),
                "functions:\n\tstring fetch()\n\t\treturn \"done\"\n\nstart:\n\tlater result = start fetch()",
            ));
        }

        // Try to parse as type (which handles precision modifiers like number:64)
        let (return_type, func_name) = match self.parse_type() {
            Ok(typ) => {
                self.skip_whitespace();
                // Check if this is actually a parameterless void function
                // (e.g., "first()" where "first" was parsed as Type::Object)
                if matches!(typ, Type::Object(_)) && self.check(&TokenKind::LeftParen) {
                    // This is a function name, not a type
                    // Extract the name from Type::Object
                    let name = if let Type::Object(n) = typ {
                        n
                    } else {
                        unreachable!()
                    };
                    self.check_declared_name(&name, &start_location, name_role)?;
                    self.check_return_type_written(&start_location, &name);
                    (Type::Void, name)
                } else {
                    // Successfully parsed a type, expect function name next
                    Self::reject_handler_return_type(&typ, &start_location)?;
                    let name_token = if member {
                        self.expect_member_declaration_name()?
                    } else {
                        self.expect_function_name()?
                    };
                    self.check_declared_name(&name_token.text, &name_token.location, name_role)?;
                    (typ, name_token.text.clone())
                }
            }
            Err(_) => {
                // Failed to parse as type, backtrack and try as function name
                self.cursor = saved_cursor;
                let first_token = if member {
                    self.expect_member_declaration_name()?
                } else {
                    self.expect_function_name()?
                };
                let first_name = first_token.text.clone();
                self.skip_whitespace();

                // Check if this is a parameterless function (name followed by '(')
                if self.check(&TokenKind::LeftParen) {
                    // No return type, first token is function name
                    self.check_declared_name(&first_name, &first_token.location, name_role)?;
                    self.check_return_type_written(&first_token.location, &first_name);
                    (Type::Void, first_name)
                } else {
                    // This shouldn't happen since parse_type should have worked
                    // but handle it anyway - treat first token as return type
                    let return_type = match first_name.as_str() {
                        "void" => Type::Void,
                        "integer" => Type::Integer,
                        "number" => Type::Number,
                        "string" => Type::String,
                        "bytes" => Type::Bytes,
                        "boolean" => Type::Boolean,
                        _ => Type::Object(first_name.clone()),
                    };
                    let name_token = if member {
                        self.expect_member_declaration_name()?
                    } else {
                        self.expect_function_name()?
                    };
                    self.check_declared_name(&name_token.text, &name_token.location, name_role)?;
                    (return_type, name_token.text.clone())
                }
            }
        };

        self.skip_whitespace();
        let mark = crate::migrate::collector::mark();

        // Parse parameters: (param1, param2, ...)
        self.expect(&TokenKind::LeftParen)?;
        self.skip_whitespace();

        let mut parameters = Vec::new();
        if !self.check(&TokenKind::RightParen) {
            loop {
                // Parse parameter: type name [= defaultValue]
                // Use parse_type() to handle precision modifiers like integer:8, number:32
                let param_type = self.parse_type()?;

                self.skip_whitespace();
                let name_token = self.expect_name()?;
                let param_name = name_token.text.clone();
                self.check_declared_name(
                    &param_name,
                    &name_token.location,
                    crate::migrate::collector::NameRole::Value,
                )?;

                self.skip_whitespace();

                // Check for default value (e.g., name = defaultValue)
                let mut default_location = None;
                let default_value = if self.eat(&TokenKind::Assign) {
                    self.skip_whitespace();
                    default_location = Some(self.current().location.clone());
                    Some(self.parse_expression()?)
                } else {
                    None
                };

                parameters.push(Parameter {
                    name: param_name,
                    type_: param_type,
                    default_value,
                    default_location,
                });

                self.skip_whitespace();

                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                self.skip_whitespace();
            }
        }

        self.expect(&TokenKind::RightParen)?;
        self.skip_whitespace();

        let mut inputs = InputCollector::new(parameters);
        let (body, description) = self.parse_function_body(header_level, &mut inputs)?;
        let parameters = inputs.parameters;
        crate::migrate::collector::scope_values_since(
            mark,
            start_location.line,
            self.last_content_line(),
        );

        Ok(Function {
            name: func_name,
            type_parameters: Vec::new(),
            type_constraints: Vec::new(),
            parameters,
            return_type,
            body,
            description,
            // Private by default per the 2026-06-25 visibility flip;
            // a function becomes Public only when it appears inside a
            // `public:` sub-section (parse_public_functions_section).
            visibility: Visibility::Private,
            modifier: FunctionModifier::None,
            location: Some(start_location),
        })
    }

    /// A function body: an optional setup block (grammar.ebnf §6.2b
    /// `setup_block`: `description "..."` and/or an `input` block of
    /// parameter declarations), then the statements. Input declarations
    /// extend or complete the header's parameter list in `inputs`.
    fn parse_function_body(
        &mut self,
        header_level: usize,
        inputs: &mut InputCollector,
    ) -> Result<(Vec<Statement>, Option<String>), CompilerError> {
        let level = match self.current_kind() {
            TokenKind::Indent(level) if *level > header_level => *level,
            _ => return Ok((self.parse_block(header_level)?, None)),
        };
        let mut description = None;
        let mut setup = self.setup_item_after_indent();
        self.bump(); // the body's first Indent
        if setup == SetupItem::Description {
            self.bump(); // 'description'
            self.skip_whitespace();
            match self.current_kind() {
                TokenKind::StringLiteral(text) => {
                    description = Some(text.clone());
                    self.bump();
                }
                _ => {
                    return Err(CompilerError::parse_error(
                        "Expected string literal after 'description'".to_string(),
                        Some(self.current().location.clone()),
                        None,
                    ))
                }
            }
            self.skip_whitespace();
            // The input block, if any, is on the next line.
            setup = SetupItem::None;
            if matches!(self.current_kind(), TokenKind::Indent(l) if *l == level)
                && self.setup_item_after_indent() == SetupItem::InputBlock
            {
                self.bump(); // the input line's Indent
                setup = SetupItem::InputBlock;
            }
        }
        if setup == SetupItem::InputBlock {
            let location = self.current().location.clone();
            self.check_input_block(&location);
            self.parse_input_block(level, inputs)?;
        }
        self.header_has_description = description.is_some();
        let (mut body, has_after) = self.parse_contract_header(level)?;
        self.header_has_description = false;
        body.extend(self.parse_block_statements(level, Some(inputs))?);
        if has_after {
            Self::check_result_name_free(&inputs.parameters, &body)?;
        }
        Ok((body, description))
    }

    /// The `before:` and `after:` blocks at the top of a function body
    /// (decision 2.8, CON-01/05): `before:` first, then `after:`, both
    /// before the code, each line one condition. A `before:` line becomes a
    /// precondition checked on entry, an `after:` line a postcondition
    /// checked on every return. Returns the contract statements and whether
    /// the function has an `after:` block.
    fn parse_contract_header(
        &mut self,
        body_level: usize,
    ) -> Result<(Vec<Statement>, bool), CompilerError> {
        let mut statements = Vec::new();
        let mut seen_before = false;
        let mut seen_after = false;
        // `spec "..."` header lines come before the contracts (header
        // order: description, spec, before:, after:). `spec` is only valid
        // here (AI-02); `intent` was removed (AI-07).
        let mut first = true;
        while let Some(index) = self.header_line_ahead(body_level) {
            self.cursor = index;
            self.in_spec_header = true;
            self.header_first_line = first && !self.header_has_description;
            let statement = self.parse_statement();
            self.in_spec_header = false;
            self.header_first_line = false;
            statements.push(statement?);
            first = false;
        }
        while let Some(index) = self.contract_block_ahead(body_level) {
            self.cursor = index;
            let keyword = self.current().clone();
            let is_before = keyword.text == "before";
            if (is_before && (seen_before || seen_after)) || (!is_before && seen_after) {
                return Err(self.reject_contract_block());
            }
            for condition in self.parse_contract_block(body_level)? {
                let location = Some(SourceLocation {
                    line: condition.line,
                    ..keyword.location.clone()
                });
                statements.push(if is_before {
                    Statement::Require {
                        condition: condition.condition,
                        condition_text: condition.text,
                        location,
                    }
                } else {
                    Statement::Ensure {
                        condition: condition.condition,
                        condition_text: condition.text,
                        location,
                    }
                });
            }
            seen_before |= is_before;
            seen_after |= !is_before;
        }
        Ok((statements, seen_after))
    }

    /// The index of the `before` / `after` keyword when the next line of a
    /// body at `body_level` opens a contract block (`before:` followed by
    /// the end of the line).
    fn contract_block_ahead(&self, body_level: usize) -> Option<usize> {
        let index = self.next_line_start(self.cursor, body_level);
        Self::opens_contract_block(&self.tokens, index).then_some(index)
    }

    /// The index of a `spec` / `intent` header line that a `before:` /
    /// `after:` block follows.
    fn header_line_ahead(&self, body_level: usize) -> Option<usize> {
        let index = self.next_line_start(self.cursor, body_level);
        if !matches!(
            self.tokens.get(index).map(|t| &t.kind),
            Some(TokenKind::Spec | TokenKind::Intent)
        ) {
            return None;
        }
        // A `spec` line stays a header line wherever the code follows.
        Some(index)
    }

    /// The first token of the next line of a body at `body_level`, from `index`.
    fn next_line_start(&self, mut index: usize, body_level: usize) -> usize {
        while let Some(token) = self.tokens.get(index) {
            match &token.kind {
                TokenKind::Newline | TokenKind::Comment(_) | TokenKind::BlockComment(_) => {}
                TokenKind::Indent(level) | TokenKind::Dedent(level) if *level == body_level => {}
                _ => break,
            }
            index += 1;
        }
        index
    }

    /// Whether `tokens[index]` starts a `before:` / `after:` block line.
    pub(super) fn opens_contract_block(tokens: &[Token], index: usize) -> bool {
        matches!(
            tokens.get(index).map(|t| &t.kind),
            Some(TokenKind::Identifier(word)) if word == "before" || word == "after"
        ) && matches!(
            tokens.get(index + 1).map(|t| &t.kind),
            Some(TokenKind::Colon)
        ) && matches!(
            tokens.get(index + 2).map(|t| &t.kind),
            Some(TokenKind::Newline | TokenKind::Comment(_) | TokenKind::Indent(_))
        )
    }

    /// CLASS005 for the `before:` / `after:` block at the cursor, which is
    /// not in its place at the top of a function body. The block is
    /// consumed so parsing goes on after it.
    pub(super) fn reject_contract_block(&mut self) -> CompilerError {
        let keyword = self.current().clone();
        let level = self.get_current_indent_level();
        let error = Self::misplaced_contract_block(&keyword);
        if let Err(block_error) = self.parse_contract_block(level) {
            self.errors.push(block_error);
        }
        error
    }

    fn misplaced_contract_block(keyword: &Token) -> CompilerError {
        CompilerError::syntax_error_with_code(
            format!(
                "`{}:` is out of place: a function's `before:` and `after:` blocks come first in its body, `before:` then `after:`, before any code",
                keyword.text
            ),
            Some(
                "Move the block to the top of the function body. Contracts belong to \
                 functions and methods; inside `start:` or a test use `if` with `error(...)`."
                    .to_string(),
            ),
            Some(keyword.location.clone()),
            "CLASS005",
        )
    }

    /// One `before:` / `after:` block: the cursor is at the keyword; each
    /// line of the indented block below is one condition.
    fn parse_contract_block(
        &mut self,
        body_level: usize,
    ) -> Result<Vec<crate::ast::SourcedCondition<Expression>>, CompilerError> {
        let keyword = self.bump(); // 'before' / 'after'
        self.expect(&TokenKind::Colon)?;
        while matches!(
            self.current_kind(),
            TokenKind::Newline | TokenKind::Comment(_) | TokenKind::BlockComment(_)
        ) {
            self.bump();
        }
        let block_level = match self.current_kind() {
            TokenKind::Indent(level) if *level > body_level => *level,
            _ => {
                return Err(CompilerError::syntax_error_with_code(
                    format!("`{}:` needs at least one condition", keyword.text),
                    Some(format!(
                        "Write each condition on its own line, indented under `{}:`.",
                        keyword.text
                    )),
                    Some(keyword.location.clone()),
                    "SYN005",
                ))
            }
        };
        let mut conditions = Vec::new();
        while matches!(self.current_kind(), TokenKind::Indent(level) if *level == block_level) {
            self.bump();
            if matches!(
                self.current_kind(),
                TokenKind::Comment(_) | TokenKind::BlockComment(_) | TokenKind::Newline
            ) {
                self.bump();
                continue;
            }
            conditions.push(self.parse_expression_with_text()?);
            while matches!(
                self.current_kind(),
                TokenKind::Newline | TokenKind::Comment(_) | TokenKind::BlockComment(_)
            ) {
                self.bump();
            }
            if matches!(self.current_kind(), TokenKind::Indent(level) if *level > block_level) {
                return Err(CompilerError::syntax_error_with_code(
                    format!("Each line of `{}:` is one condition", keyword.text),
                    Some("Write the condition on one line.".to_string()),
                    Some(self.current().location.clone()),
                    "SYN002",
                ));
            }
        }
        Ok(conditions)
    }

    /// CLASS007: in a function with an `after:` block, `result` is the
    /// return value, so no parameter or variable takes that name
    /// (decision 2.8, CON-07).
    fn check_result_name_free(
        parameters: &[Parameter],
        body: &[Statement],
    ) -> Result<(), CompilerError> {
        let error = |location: Option<SourceLocation>| {
            CompilerError::syntax_error_with_code(
                "`result` is the return value in a function with `after:`; choose another name",
                Some("Rename the variable or parameter, for example to `value`.".to_string()),
                location,
                "CLASS007",
            )
        };
        if parameters.iter().any(|p| p.name == "result") {
            return Err(error(None));
        }
        let mut found = None;
        crate::ast::walk_statements(body, &mut |statement| {
            if found.is_none() {
                if let Statement::VariableDecl { name, location, .. } = statement {
                    if name == "result" {
                        found = Some(location.clone());
                    }
                }
            }
        });
        match found {
            Some(location) => Err(error(location)),
            None => Ok(()),
        }
    }

    /// Classifies the line after the Indent token at the cursor.
    fn setup_item_after_indent(&self) -> SetupItem {
        let mut next = self.cursor + 1;
        match self.tokens.get(next).map(|t| &t.kind) {
            // `description` is a soft keyword: it opens the setup block only
            // when a text follows it, so a variable or parameter named
            // `description` can still be used on the first body line.
            Some(TokenKind::Description)
                if matches!(
                    self.tokens.get(next + 1).map(|t| &t.kind),
                    Some(TokenKind::StringLiteral(_))
                ) =>
            {
                SetupItem::Description
            }
            Some(TokenKind::Input) => {
                next += 1;
                while matches!(
                    self.tokens.get(next).map(|t| &t.kind),
                    Some(TokenKind::Comment(_) | TokenKind::BlockComment(_))
                ) {
                    next += 1;
                }
                if matches!(
                    self.tokens.get(next).map(|t| &t.kind),
                    Some(TokenKind::Newline | TokenKind::Indent(_) | TokenKind::Dedent(_))
                ) {
                    SetupItem::InputBlock
                } else {
                    SetupItem::None
                }
            }
            _ => SetupItem::None,
        }
    }

    /// `input_block`: the cursor is at `input`; each following deeper line is
    /// one `type name [= default]` declaration.
    fn parse_input_block(
        &mut self,
        body_level: usize,
        inputs: &mut InputCollector,
    ) -> Result<(), CompilerError> {
        let input_token = self.bump(); // 'input'
        self.skip_whitespace();
        let declaration_level = match self.current_kind() {
            TokenKind::Indent(level) if *level > body_level => *level,
            _ => {
                return Err(CompilerError::parse_error(
                    "Expected at least one declaration under 'input'".to_string(),
                    Some(input_token.location.clone()),
                    Some(
                        "Indent each declaration one level deeper: `integer width = 10`."
                            .to_string(),
                    ),
                ))
            }
        };
        while matches!(self.current_kind(), TokenKind::Indent(l) if *l == declaration_level) {
            self.bump();
            self.skip_whitespace();
            let (name, type_, default_value, location) = self.parse_input_declaration()?;
            inputs.declare(name, type_, default_value, location)?;
            self.skip_whitespace();
        }
        Ok(())
    }

    /// `input_declaration`: `type name [= expression]`.
    fn parse_input_declaration(
        &mut self,
    ) -> Result<(String, Type, Option<Expression>, SourceLocation), CompilerError> {
        let type_ = self.parse_type()?;
        self.skip_whitespace();
        let name_token = self.expect_name()?;
        let location = name_token.location.clone();
        self.check_declared_name(
            &name_token.text,
            &location,
            crate::migrate::collector::NameRole::Value,
        )?;
        self.skip_whitespace();
        let default_value = if self.eat(&TokenKind::Assign) {
            self.skip_whitespace();
            Some(self.parse_expression()?)
        } else {
            None
        };
        Ok((name_token.text.clone(), type_, default_value, location))
    }

    /// `input` followed by a type: a one-line input declaration, as opposed
    /// to the `input(...)` call.
    fn at_standalone_input_declaration(&self) -> bool {
        matches!(self.current_kind(), TokenKind::Input)
            && !matches!(
                self.peek_kind(),
                None | Some(
                    TokenKind::LeftParen
                        | TokenKind::Dot
                        | TokenKind::Assign
                        | TokenKind::Newline
                        | TokenKind::Indent(_)
                        | TokenKind::Dedent(_)
                        | TokenKind::Eof
                )
            )
    }

    fn parse_standalone_input_declaration(
        &mut self,
        inputs: &mut InputCollector,
    ) -> Result<(), CompilerError> {
        let input_location = self.current().location.clone();
        self.check_input_block(&input_location);
        self.bump(); // 'input'
        self.skip_whitespace();
        let (name, type_, default_value, location) = self.parse_input_declaration()?;
        inputs.declare(name, type_, default_value, location)
    }

    /// A block header (`class Name ...`, `functions:`) ends its line: the
    /// next token must start a new line (or be a comment or the file's end).
    fn expect_header_line_end(&self, header: &str, example: &str) -> Result<(), CompilerError> {
        match self.current_kind() {
            TokenKind::Newline
            | TokenKind::Comment(_)
            | TokenKind::BlockComment(_)
            | TokenKind::Indent(_)
            | TokenKind::Dedent(_)
            | TokenKind::Eof => Ok(()),
            _ => {
                let token = self.current();
                Err(CompilerError::parse_error(
                    format!("Expected a new line after {header}, found `{}`", token.text),
                    Some(token.location.clone()),
                    Some(format!(
                        "Start the block's contents on the next line:\n{example}"
                    )),
                ))
            }
        }
    }

    pub(super) fn parse_class(&mut self) -> Result<Class, CompilerError> {
        self.expect(&TokenKind::Class)?;
        self.skip_whitespace();

        let name_token = self.expect_name()?;
        let name = name_token.text.clone();
        let location = name_token.location.clone();
        self.check_declared_name(&name, &location, crate::migrate::collector::NameRole::Type)?;

        // Base class (optional, using "is" keyword)
        let base_class = if self.eat(&TokenKind::Is) {
            let parent_token = self.expect_identifier()?;
            Some(parent_token.text.clone())
        } else {
            None
        };

        // Capability conformance clause (optional): `can C1, C2, ...`
        // Grammar: can_clause = "can", identifier, { ",", identifier }
        // Order rule: `is` must precede `can` — this placement enforces it naturally.
        let mut class_capabilities: Vec<String> = Vec::new();
        if self.eat(&TokenKind::Can) {
            self.skip_whitespace();
            let first_cap = self.expect_identifier()?;
            class_capabilities.push(first_cap.text.clone());
            while self.eat(&TokenKind::Comma) {
                self.skip_whitespace();
                let cap_token = self.expect_identifier()?;
                class_capabilities.push(cap_token.text.clone());
            }
        }

        // grammar.ebnf `class_declaration`: the header ends with NEWLINE.
        self.expect_header_line_end("the class header", "class Point\n\tinteger x\n\tinteger y")?;
        self.skip_whitespace();

        // DON'T skip indentation here - let parse_class_body handle it

        // Record how many synthetic classes exist before parsing this class body.
        // Any new ones added are from this class's sub-sections.
        let synthetic_count_before = self.pending_synthetic_classes.len();

        // Class body
        let (mut fields, methods, constructor, invariants) = self.parse_class_body()?;

        // Rename any `Inputs` synthetic class created for this class to `<Name>Inputs`
        // so that multiple components in the same file don't collide on the type name.
        // Also update the corresponding `Inputs inputs` field type in this class.
        for synthetic in self.pending_synthetic_classes[synthetic_count_before..].iter_mut() {
            let unique_name = format!("{}Inputs", name);
            if synthetic.name == "Inputs" {
                synthetic.name = unique_name.clone();
                // Update the matching field in the parent class (Type::Object("Inputs") → unique)
                for field in fields.iter_mut() {
                    if field.type_ == Type::Object("Inputs".to_string()) {
                        field.type_ = Type::Object(unique_name.clone());
                    }
                }
            }
        }

        Ok(Class {
            name,
            type_parameters: Vec::new(),
            description: None,
            base_class,
            base_class_type_args: Vec::new(),
            fields,
            methods,
            constructor,
            invariants,
            capabilities: class_capabilities,
            location: Some(location),
        })
    }

    pub(super) fn parse_class_body(
        &mut self,
    ) -> Result<
        (
            Vec<Field>,
            Vec<Function>,
            Option<Constructor>,
            Vec<crate::ast::SourcedCondition<Expression>>,
        ),
        CompilerError,
    > {
        let mut fields = Vec::new();
        let mut public_field_sections = 0;
        let mut methods = Vec::new();
        let mut constructor = None;
        let mut invariants: Vec<crate::ast::SourcedCondition<Expression>> = Vec::new();

        while !self.is_at_end()
            && !matches!(
                self.current_kind(),
                TokenKind::Class | TokenKind::Function | TokenKind::Start | TokenKind::Can
            )
        {
            self.skip_whitespace();
            self.skip_indentation();

            if self.is_at_end() {
                break;
            }

            // Check what comes next in the class body
            match self.current_kind() {
                TokenKind::Constructor => {
                    // One constructor per class; optional arguments come from
                    // default parameter values (decision CLS-14).
                    if constructor.is_some() {
                        use crate::error::{ErrorContext, ErrorType};
                        return Err(CompilerError::Validation {
                            context: Box::new(
                                ErrorContext::new(
                                    "A class has only one constructor: this is a second one"
                                        .to_string(),
                                    Some(
                                        "A class has one constructor: give its parameters \
                                         default values for the optional arguments"
                                            .to_string(),
                                    ),
                                    ErrorType::Validation,
                                    Some(self.current().location.clone()),
                                )
                                .with_error_code("CLASS003"),
                            ),
                        });
                    }
                    constructor = Some(self.parse_constructor()?);
                }
                TokenKind::Functions => {
                    // Parse functions: block
                    self.bump(); // consume 'functions'
                    self.skip_whitespace();
                    self.expect(&TokenKind::Colon)?;
                    self.skip_whitespace();

                    // Determine the functions block indentation level
                    let functions_indent_level = self.current_indent_level_or(1);
                    let mut public_method_sections = 0;

                    // Parse methods in the functions block
                    while !self.is_at_end() {
                        self.skip_whitespace();

                        if self.is_at_end() {
                            break;
                        }

                        // Check for Dedent that exits the functions block
                        if let TokenKind::Dedent(dedent_level) = self.current_kind() {
                            if *dedent_level < functions_indent_level {
                                // This Dedent exits the functions block - DON'T consume it
                                break;
                            }
                            // Dedent at our level or higher - consume it and continue
                            self.bump();
                            self.skip_whitespace();
                        }

                        // Skip Indent tokens at our level
                        self.skip_indentation();

                        if self.is_at_end() {
                            break;
                        }

                        // Check for end of functions block (top-level declarations).
                        // `can` at top level terminates the class body.
                        if matches!(
                            self.current_kind(),
                            TokenKind::Class
                                | TokenKind::Start
                                | TokenKind::Function
                                | TokenKind::Tests
                                | TokenKind::Can
                        ) {
                            break;
                        }

                        // Check for inline public: sub-section inside class functions: block
                        // Grammar (foundation/spec/grammar/grammar.ebnf §6.4b):
                        //   public_class_methods_section = INDENT+ "public" ":" NEWLINE
                        //                                  { class_function_line | empty_line }
                        if matches!(self.current_kind(), TokenKind::Public) {
                            self.count_public_section(
                                &mut public_method_sections,
                                "a class's `functions:` block",
                            )?;
                            let public_methods =
                                self.parse_public_functions_section(functions_indent_level, true)?;
                            methods.extend(public_methods);
                            continue;
                        }

                        // Parse method (return_type name(params))
                        if Self::starts_function_line(self.current_kind()) {
                            self.member_names = true;
                            methods.push(self.parse_function_in_block()?);
                        } else {
                            // No more methods to parse
                            break;
                        }
                    }
                }
                TokenKind::Always => {
                    // Parse always: block
                    // always:
                    //     balance >= 0.0
                    //     balance <= 1000000.0
                    // CON-09: `always:` comes first in the class body, before
                    // the fields, the constructor and the methods.
                    if !fields.is_empty() || constructor.is_some() || !methods.is_empty() {
                        let location = self.current().location.clone();
                        let message = "`always:` comes first in a class body: move it before the fields, the constructor and the methods".to_string();
                        let error = super::old_forms::old_form_error(
                            "SYN002",
                            message.clone(),
                            "class Account\n\talways:\n\t\tbalance >= 0\n\tinteger balance = 0",
                            location.clone(),
                        );
                        if let Err(error) = self.old_form(
                            "always-place",
                            location,
                            crate::migrate::collector::SiteKind::Todo { message },
                            error,
                        ) {
                            self.errors.push(error);
                        }
                    }
                    let parsed = self.parse_invariant_block()?;
                    invariants.extend(parsed);
                }
                TokenKind::Public => {
                    // Inline public: sub-section inside a class body.
                    // Handles public class fields (grammar §6.4a public_class_fields_section).
                    // A public: sub-section at the top of the class body (not inside functions:)
                    // contains field declarations that are visible from outside the class.
                    // Fields outside this section default to Private (SEM005).
                    self.count_public_section(&mut public_field_sections, "a class body")?;
                    self.bump(); // consume 'public'
                    self.skip_whitespace();
                    self.expect(&TokenKind::Colon)?;
                    self.skip_whitespace();
                    // Parse indented field declarations
                    if let TokenKind::Newline = self.current_kind() {
                        self.bump();
                    }
                    // Consume the indent that opens the public block
                    let public_indent_level = if matches!(self.current_kind(), TokenKind::Indent(_))
                    {
                        if let TokenKind::Indent(level) = self.current_kind() {
                            let level = *level;
                            self.bump();
                            level
                        } else {
                            1
                        }
                    } else {
                        1
                    };

                    loop {
                        self.skip_whitespace();
                        if self.is_at_end() {
                            break;
                        }
                        // Dedent exits public block
                        if let TokenKind::Dedent(dedent_level) = self.current_kind() {
                            if *dedent_level < public_indent_level {
                                break;
                            }
                            self.bump();
                            self.skip_whitespace();
                            continue;
                        }
                        // Skip continuation indent tokens
                        if let TokenKind::Indent(indent_level) = self.current_kind() {
                            if *indent_level < public_indent_level {
                                break;
                            }
                            self.bump();
                        }
                        self.skip_whitespace();
                        if self.is_at_end() {
                            break;
                        }
                        // Stop at any class-level section keyword
                        if matches!(
                            self.current_kind(),
                            TokenKind::Functions
                                | TokenKind::Constructor
                                | TokenKind::Always
                                | TokenKind::Class
                                | TokenKind::Start
                                | TokenKind::Can
                                | TokenKind::Dedent(_)
                        ) {
                            break;
                        }
                        if matches!(self.current_kind(), TokenKind::Identifier(_)) {
                            self.member_names = true;
                            let mut field = self.parse_field()?;
                            // Fields in a public: sub-section are public (SEM005).
                            field.visibility = Visibility::Public;
                            fields.push(field);
                        } else {
                            break;
                        }
                    }
                }
                TokenKind::Identifier(_) => {
                    // There is no `private:` section: members outside
                    // `public:` are private already (decision CLS-13).
                    if matches!(self.current_kind(), TokenKind::Identifier(name) if name == "private")
                        && matches!(self.look_ahead(1).kind, TokenKind::Colon)
                    {
                        use crate::error::{ErrorContext, ErrorType};
                        return Err(CompilerError::Syntax {
                            context: Box::new(
                                ErrorContext::new(
                                    "`private:` is not a class section".to_string(),
                                    Some(
                                        "Members outside `public:` are private already: \
                                         remove the `private:` line and un-indent its members"
                                            .to_string(),
                                    ),
                                    ErrorType::Syntax,
                                    Some(self.current().location.clone()),
                                )
                                .with_error_code("SYN002"),
                            ),
                        });
                    }
                    // `events:` belongs to frame.ui `component:` blocks
                    // (frame-ui.ebnf events_section); a plain class has no
                    // such section (grammar.ebnf class_body_item).
                    if matches!(self.current_kind(), TokenKind::Identifier(name) if name == "events")
                        && matches!(self.look_ahead(1).kind, TokenKind::Colon)
                    {
                        use crate::error::{ErrorContext, ErrorType};
                        return Err(CompilerError::Syntax {
                            context: Box::new(
                                ErrorContext::new(
                                    "`events:` is not a class section: event handlers belong \
                                     in a frame.ui `component:` block"
                                        .to_string(),
                                    Some(
                                        "Declare the handlers in a `component:` block's \
                                         `events:` section, or make them methods in the \
                                         class's `functions:` section"
                                            .to_string(),
                                    ),
                                    ErrorType::Syntax,
                                    Some(self.current().location.clone()),
                                )
                                .with_error_code("SYN002"),
                            ),
                        });
                    }
                    // Look ahead to distinguish three cases:
                    //   1. `identifier ":" newline/indent`  → plugin-injected sub-section header
                    //      (e.g. `inputs:`, `state:` from frame.ui).
                    //      Consume the header and parse the indented field block beneath it.
                    //   2. `identifier ":" type-token`  → name-colon-type field
                    //      (e.g. `id: integer`, `email: string` as emitted by some plugin expanders).
                    //      Parse as a reversed field declaration.
                    //   3. Otherwise → normal `type name` field — delegate to parse_field().
                    if matches!(self.look_ahead(1).kind, TokenKind::Colon) {
                        let token_after_colon = &self.look_ahead(2).kind;
                        if matches!(
                            token_after_colon,
                            TokenKind::Newline | TokenKind::Indent(_) | TokenKind::Eof
                        ) {
                            // Case 1: plugin-injected sub-section header like `inputs:`
                            // These are generated by plugins (e.g. frame.ui) to declare a
                            // named-type field group. For example:
                            //   Inputs inputs        ← field of type Inputs
                            //   inputs:              ← sub-section defining Inputs fields
                            //       string title
                            // We synthesize a standalone `Inputs` class from the sub-section
                            // fields so that `inputs.title` resolves correctly in methods.
                            let section_name =
                                if let TokenKind::Identifier(name) = self.current_kind() {
                                    name.clone()
                                } else {
                                    String::new()
                                };
                            let section_location = self.current().location.clone();
                            self.bump(); // consume identifier (section name)
                            self.bump(); // consume ':'
                                         // Consume optional trailing newline after the colon
                            if matches!(self.current_kind(), TokenKind::Newline) {
                                self.bump();
                            }
                            // Consume the opening Indent token and record the section's indent level
                            let section_indent_level =
                                if let TokenKind::Indent(level) = self.current_kind() {
                                    let level = *level;
                                    self.bump();
                                    level
                                } else {
                                    1
                                };
                            // Parse field declarations inside the sub-section block into a
                            // temporary vector — these become fields of the synthetic class.
                            let mut sub_fields: Vec<Field> = Vec::new();
                            loop {
                                self.skip_whitespace();
                                if self.is_at_end() {
                                    break;
                                }
                                if let TokenKind::Dedent(dedent_level) = self.current_kind() {
                                    if *dedent_level < section_indent_level {
                                        break;
                                    }
                                    self.bump();
                                    self.skip_whitespace();
                                    continue;
                                }
                                if let TokenKind::Indent(indent_level) = self.current_kind() {
                                    if *indent_level < section_indent_level {
                                        break;
                                    }
                                    self.bump();
                                }
                                self.skip_whitespace();
                                if self.is_at_end() {
                                    break;
                                }
                                // Stop at class-level section keywords or top-level declarations.
                                // `can` is a top-level declaration — stop if encountered here.
                                if matches!(
                                    self.current_kind(),
                                    TokenKind::Functions
                                        | TokenKind::Constructor
                                        | TokenKind::Always
                                        | TokenKind::Public
                                        | TokenKind::Class
                                        | TokenKind::Start
                                        | TokenKind::Can
                                        | TokenKind::Dedent(_)
                                ) {
                                    break;
                                }
                                if matches!(self.current_kind(), TokenKind::Identifier(_)) {
                                    self.member_names = true;
                                    sub_fields.push(self.parse_field()?);
                                } else {
                                    break;
                                }
                            }
                            // Synthesize a class from the sub-section if it has fields.
                            // e.g. `inputs:` + [string title] → class Inputs { string title }
                            //
                            // VISIBILITY-FLIP (spec change 2026-06-25): fields default to
                            // Private under the new model. A plugin sub-section like
                            // `inputs:` defines a component's external interface — the
                            // framework reads these fields via `inputs.<field>` from
                            // outside the synthesized class, so they must be Public or
                            // every component using `inputs:` trips SEM007.
                            if !section_name.is_empty() && !sub_fields.is_empty() {
                                let mut synthetic_name = section_name.clone();
                                if let Some(first) = synthetic_name.get_mut(0..1) {
                                    first.make_ascii_uppercase();
                                }
                                for field in sub_fields.iter_mut() {
                                    field.visibility = Visibility::Public;
                                }
                                self.pending_synthetic_classes.push(Class {
                                    name: synthetic_name,
                                    type_parameters: Vec::new(),
                                    description: None,
                                    base_class: None,
                                    base_class_type_args: Vec::new(),
                                    fields: sub_fields,
                                    methods: Vec::new(),
                                    constructor: None,
                                    invariants: Vec::new(),
                                    capabilities: Vec::new(),
                                    location: Some(section_location),
                                });
                            }
                        } else if matches!(token_after_colon, TokenKind::IntegerLiteral(_)) {
                            // Case 3: type-first field with a precision modifier (e.g. `number:64 area`).
                            // The `:` here is a size specifier, not a field-name separator.
                            self.member_names = true;
                            fields.push(self.parse_field()?);
                        } else {
                            // Case 2: name-colon-type field declaration (e.g. `id: integer`)
                            fields.push(self.parse_field_name_colon_type()?);
                        }
                    } else {
                        // Case 3: normal type-first field declaration (e.g. `integer id`)
                        self.member_names = true;
                        fields.push(self.parse_field()?);
                    }
                }
                TokenKind::Dedent(level) => {
                    // Dedent within the class body - consume it and continue
                    // Only exit if we dedent to level 0 or below (exiting the class)
                    if *level == 0 {
                        break; // Exit class body
                    }
                    // Otherwise, consume the Dedent and continue parsing the class body
                    self.bump();
                }
                _ => {
                    // Unknown token, exit class body
                    break;
                }
            }
        }

        Ok((fields, methods, constructor, invariants))
    }

    /// Parse always: block — returns a list of boolean expressions.
    ///
    /// Grammar:
    ///   always_block = "always" ":" newline indent { expression newline } dedent
    pub(super) fn parse_invariant_block(
        &mut self,
    ) -> Result<Vec<crate::ast::SourcedCondition<Expression>>, CompilerError> {
        self.expect(&TokenKind::Always)?;
        self.skip_whitespace();
        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        // Consume optional leading newline
        if let TokenKind::Newline = self.current_kind() {
            self.bump();
        }

        // Consume opening indent
        let invariant_indent_level = if matches!(self.current_kind(), TokenKind::Indent(_)) {
            if let TokenKind::Indent(level) = self.current_kind() {
                let level = *level;
                self.bump();
                level
            } else {
                1
            }
        } else {
            1
        };

        let mut conditions: Vec<crate::ast::SourcedCondition<Expression>> = Vec::new();

        loop {
            self.skip_whitespace();
            if self.is_at_end() {
                break;
            }

            // A dedent at or below our level means we leave the block
            if let TokenKind::Dedent(dedent_level) = self.current_kind() {
                if *dedent_level < invariant_indent_level {
                    break;
                }
                self.bump();
                continue;
            }

            // Continuation indent token at our level
            if let TokenKind::Indent(indent_level) = self.current_kind() {
                if *indent_level < invariant_indent_level {
                    break;
                }
                self.bump();
            }

            self.skip_whitespace();
            if self.is_at_end() {
                break;
            }

            // Stop at class-section keywords, top-level declarations, or EOF.
            // `can` is a top-level declaration — it must not appear inside a class body.
            if matches!(
                self.current_kind(),
                TokenKind::Functions
                    | TokenKind::Constructor
                    | TokenKind::Public
                    | TokenKind::Always
                    | TokenKind::Class
                    | TokenKind::Start
                    | TokenKind::Can
                    | TokenKind::Dedent(_)
                    | TokenKind::Eof
            ) {
                break;
            }

            // Parse the always: condition expression
            let condition = self.parse_expression_with_text()?;
            conditions.push(condition);

            // Consume trailing newline after expression
            if let TokenKind::Newline = self.current_kind() {
                self.bump();
            }
        }

        Ok(conditions)
    }

    /// Parse a top-level `can Name:` block into a [`Capability`].
    ///
    /// Grammar (foundation/spec/grammar/grammar.ebnf §6.4 and §6.4a):
    /// ```text
    /// can_declaration = "can", identifier, ":", NEWLINE,
    ///                   { empty_line },
    ///                   INDENT, { INDENT }, can_body_item,
    ///                   { NEWLINE, { empty_line }, INDENT, { INDENT }, can_body_item } ;
    ///
    /// can_body_item = can_method_signature, [ can_default_body ] ;
    ///
    /// can_method_signature = [ return_type ], identifier, "(", [ parameter_list ], ")" ;
    ///
    /// can_default_body = NEWLINE, INDENT, INDENT, statement, { NEWLINE, INDENT, INDENT, statement } ;
    /// ```
    ///
    /// A method without a default body is "required" (class must implement it).
    /// A method with an indented default body is "default" (class inherits or overrides).
    pub(super) fn parse_can_declaration(&mut self) -> Result<Capability, CompilerError> {
        let can_token = self.expect(&TokenKind::Can)?;
        let location = can_token.location.clone();
        self.skip_whitespace();

        let name_token = self.expect_identifier()?;
        let name = name_token.text.clone();
        self.skip_whitespace();

        self.expect(&TokenKind::Colon)?;
        self.skip_whitespace();

        // Consume optional leading newline after the colon
        if matches!(self.current_kind(), TokenKind::Newline) {
            self.bump();
        }

        // Consume the opening Indent token and record the capability body's indent level.
        // Method signatures sit at this level; default bodies are one level deeper.
        let body_indent_level = if let TokenKind::Indent(level) = self.current_kind() {
            let level = *level;
            self.bump();
            level
        } else {
            1
        };

        let mut methods: Vec<CapabilityMethod> = Vec::new();

        loop {
            self.skip_whitespace();
            if self.is_at_end() {
                break;
            }

            // A Dedent below our level exits the can body.
            if let TokenKind::Dedent(dedent_level) = self.current_kind() {
                if *dedent_level < body_indent_level {
                    break;
                }
                self.bump();
                self.skip_whitespace();
                continue;
            }

            // Continuation Indent tokens at our level.
            if let TokenKind::Indent(indent_level) = self.current_kind() {
                if *indent_level < body_indent_level {
                    break;
                }
                self.bump();
            }

            self.skip_whitespace();
            if self.is_at_end() {
                break;
            }

            // Top-level declarations terminate the can body.
            if matches!(
                self.current_kind(),
                TokenKind::Class
                    | TokenKind::Function
                    | TokenKind::Start
                    | TokenKind::Can
                    | TokenKind::Functions
                    | TokenKind::Import
                    | TokenKind::State
                    | TokenKind::Eof
            ) {
                break;
            }

            // Each line in the body is a can_body_item: method signature with optional default body.
            // Signature format: [return_type] name(params)
            // This mirrors parse_function_in_block's optional-return-type / parameter-list logic.
            let method_location = self.current().location.clone();
            let saved_cursor = self.cursor;

            // Parse [return_type] name — same optional-leading-type logic as parse_function_in_block.
            let (return_type, method_name) = match self.parse_type() {
                Ok(typ) => {
                    self.skip_whitespace();
                    if matches!(typ, Type::Object(_)) && self.check(&TokenKind::LeftParen) {
                        // The identifier was parsed as Type::Object but it's really the method name
                        // (void method, no return type prefix).
                        let name = if let Type::Object(n) = typ {
                            n
                        } else {
                            unreachable!()
                        };
                        self.check_return_type_written(&method_location, &name);
                        (Type::Void, name)
                    } else {
                        // Parsed a real return type; next token is the method name.
                        Self::reject_handler_return_type(&typ, &method_location)?;
                        let name_token = self.expect_name()?;
                        (typ, name_token.text.clone())
                    }
                }
                Err(_) => {
                    // parse_type failed — backtrack and treat the first token as the method name.
                    self.cursor = saved_cursor;
                    let first_token = self.expect_name()?;
                    self.check_return_type_written(&first_token.location, &first_token.text);
                    (Type::Void, first_token.text.clone())
                }
            };

            self.skip_whitespace();

            // Parse parameter list: (type name, ...)
            self.expect(&TokenKind::LeftParen)?;
            self.skip_whitespace();

            let mut parameters: Vec<Parameter> = Vec::new();
            if !self.check(&TokenKind::RightParen) {
                loop {
                    let param_type = self.parse_type()?;
                    self.skip_whitespace();
                    let param_name_token = self.expect_name()?;
                    let param_name = param_name_token.text.clone();
                    self.skip_whitespace();

                    let mut default_location = None;
                    let default_value = if self.eat(&TokenKind::Assign) {
                        self.skip_whitespace();
                        default_location = Some(self.current().location.clone());
                        Some(self.parse_expression()?)
                    } else {
                        None
                    };

                    parameters.push(Parameter {
                        name: param_name,
                        type_: param_type,
                        default_value,
                        default_location,
                    });

                    self.skip_whitespace();
                    if !self.eat(&TokenKind::Comma) {
                        break;
                    }
                    self.skip_whitespace();
                }
            }

            self.expect(&TokenKind::RightParen)?;

            // Decide whether there is a default body.
            // A default body starts with NEWLINE then an Indent token at a level
            // strictly deeper than the method signature's indent level (body_indent_level).
            // If the next Newline is followed by an Indent at our same level or a Dedent,
            // the next token is another method signature — no default body.
            let default_body: Option<Vec<Statement>> =
                if matches!(self.current_kind(), TokenKind::Newline) {
                    // Peek ahead past the newline to see the indent level.
                    let mut peek_offset = 1;
                    let next_indent_level = loop {
                        let tok = self.look_ahead(peek_offset);
                        match &tok.kind {
                            TokenKind::Indent(level) => break Some(*level),
                            TokenKind::Newline => {
                                peek_offset += 1;
                            }
                            _ => break None,
                        }
                    };

                    if matches!(next_indent_level, Some(level) if level > body_indent_level) {
                        // CLS-07: a capability lists signatures only.
                        self.check_capability_body(&method_location, &method_name);
                        // Consume the newline; parse_block will consume the Indent.
                        self.bump(); // consume Newline
                        Some(self.parse_block(body_indent_level)?)
                    } else {
                        // No default body — consume just the newline to advance.
                        self.bump();
                        None
                    }
                } else {
                    // No newline after `)` — no default body.
                    None
                };

            methods.push(CapabilityMethod {
                name: method_name,
                parameters,
                return_type,
                default_body,
                location: Some(method_location),
            });
        }

        Ok(Capability {
            name,
            methods,
            location: Some(location),
        })
    }

    pub(super) fn parse_field(&mut self) -> Result<Field, CompilerError> {
        // Parse type first (e.g., "string", "integer", "list<integer>")
        let type_ = self.parse_type()?;

        self.skip_whitespace();

        // Parse field name: a class member may be named with a keyword
        // (decision 2.12, batch 2).
        let member = std::mem::replace(&mut self.member_names, false);
        let name_token = if member {
            self.expect_member_declaration_name()?
        } else {
            self.expect_identifier()?
        };
        let name = name_token.text.clone();
        self.check_declared_name(
            &name,
            &name_token.location,
            if member {
                crate::migrate::collector::NameRole::Member
            } else {
                crate::migrate::collector::NameRole::Value
            },
        )?;

        self.skip_whitespace();

        // Optional default value
        let default_value = if self.eat(&TokenKind::Assign) {
            self.skip_whitespace();
            Some(self.parse_expression()?)
        } else {
            None
        };

        Ok(Field {
            name,
            type_,
            // Private by default per the 2026-06-25 visibility flip;
            // a field becomes Public only when it appears inside the
            // class's `public:` sub-section (parse_class_body handler).
            visibility: Visibility::Private,
            is_static: false,
            default_value,
        })
    }

    /// Parse a field declaration in `name: type` format.
    ///
    /// This handles plugin-generated code where the field name comes first and the
    /// type follows after a colon (e.g. `id: integer`, `email: string`).
    /// The frame.ui plugin emits this format for `inputs:` sub-section fields.
    ///
    /// Grammar (plugin extension):
    ///   name_colon_type_field = identifier ":" type [ "=" expression ]
    pub(super) fn parse_field_name_colon_type(&mut self) -> Result<Field, CompilerError> {
        // Parse field name
        let name_token = self.expect_identifier()?;
        let name = name_token.text.clone();

        self.skip_whitespace();

        // Consume ':'
        self.expect(&TokenKind::Colon)?;

        self.skip_whitespace();

        // Parse type (e.g., "string", "integer", "list<integer>")
        let type_ = self.parse_type()?;

        self.skip_whitespace();

        // Optional default value
        let default_value = if self.eat(&TokenKind::Assign) {
            self.skip_whitespace();
            Some(self.parse_expression()?)
        } else {
            None
        };

        Ok(Field {
            name,
            type_,
            // Private by default per the 2026-06-25 visibility flip;
            // a field becomes Public only when it appears inside the
            // class's `public:` sub-section (parse_class_body handler).
            visibility: Visibility::Private,
            is_static: false,
            default_value,
        })
    }

    pub(super) fn parse_constructor(&mut self) -> Result<Constructor, CompilerError> {
        let header_level = self.get_current_indent_level();
        let constructor_token = self.expect(&TokenKind::Constructor)?;
        let location = constructor_token.location.clone();
        let mark = crate::migrate::collector::mark();

        self.skip_whitespace();

        // Parse parameter list (type name syntax, like functions: block)
        self.expect(&TokenKind::LeftParen)?;
        self.skip_whitespace();

        let mut parameters = Vec::new();
        if !self.check(&TokenKind::RightParen) {
            loop {
                // Parse parameter: type name [= defaultValue]
                // Use parse_type() to handle precision modifiers like integer:8, number:32
                let param_type = self.parse_type()?;

                self.skip_whitespace();
                let name_token = self.expect_name()?;
                let param_name = name_token.text.clone();
                self.check_declared_name(
                    &param_name,
                    &name_token.location,
                    crate::migrate::collector::NameRole::Value,
                )?;

                self.skip_whitespace();

                // Check for default value (e.g., name = defaultValue)
                let mut default_location = None;
                let default_value = if self.eat(&TokenKind::Assign) {
                    self.skip_whitespace();
                    default_location = Some(self.current().location.clone());
                    Some(self.parse_expression()?)
                } else {
                    None
                };

                parameters.push(Parameter {
                    name: param_name,
                    type_: param_type,
                    default_value,
                    default_location,
                });

                self.skip_whitespace();

                if !self.eat(&TokenKind::Comma) {
                    break;
                }
                self.skip_whitespace();
            }
        }

        self.expect(&TokenKind::RightParen)?;
        self.skip_whitespace();
        // A constructor without a body (`constructor(integer x, integer y)`,
        // grammar.ebnf `constructor` with no `constructor_block`) is
        // followed by a line at its own indentation or less, e.g. the
        // class's `functions:`.
        let body = match self.current_kind() {
            // A constructor may open with `before:` / `after:` like a
            // function (decision 2.8).
            TokenKind::Indent(level) if *level > header_level => {
                let level = *level;
                self.bump();
                let (mut body, _) = self.parse_contract_header(level)?;
                body.extend(self.parse_block_statements(level, None)?);
                body
            }
            _ => Vec::new(),
        };
        crate::migrate::collector::scope_values_since(
            mark,
            location.line,
            self.last_content_line(),
        );

        Ok(Constructor {
            parameters,
            body,
            location: Some(location),
        })
    }

    pub(super) fn parse_import(&mut self) -> Result<Vec<ImportItem>, CompilerError> {
        self.expect(&TokenKind::Import)?;
        self.skip_whitespace();

        let mut import_items = Vec::new();

        // Only the block form is supported: import:\n\tmodule\n\t...
        // The inline form `import module` is not part of the specification.
        if !self.eat(&TokenKind::Colon) {
            return Err(CompilerError::parse_error(
                "Expected ':' after 'import'. Use the block form:\n  import:\n      module_name",
                Some(self.current().location.clone()),
                Some("Inline import syntax is not supported. Use 'import:' followed by an indented block of module names.".to_string()),
            ));
        }

        self.skip_whitespace();

        // Parse indented import items
        while !self.is_at_end() {
            self.skip_whitespace();

            // Check for indentation or end of block
            if matches!(self.current_kind(), TokenKind::Indent(_)) {
                self.skip_indentation();

                // Parse import item
                let item_location = self.current().location.clone();
                let item = self.parse_import_item()?;
                // IMPORT004: the same item (same name, same alias) twice.
                if import_items
                    .iter()
                    .any(|seen: &ImportItem| seen.name == item.name && seen.alias == item.alias)
                {
                    return Err(CompilerError::import_duplicate_item(
                        &item.name,
                        Some(item_location),
                    ));
                }
                import_items.push(item);
                self.skip_whitespace();
            } else if matches!(self.current_kind(), TokenKind::Dedent(_)) {
                // End of import block
                break;
            } else if matches!(
                self.current_kind(),
                TokenKind::Functions
                    | TokenKind::Class
                    | TokenKind::Start
                    | TokenKind::Tests
                    | TokenKind::Public
            ) {
                // Hit next top-level block
                break;
            } else {
                // Not indented and not a dedent = end of block
                break;
            }
        }

        Ok(import_items)
    }

    /// One folder or file name of an import path: a name, which may be
    /// spelled like a keyword (`app/tests/helpers`).
    fn expect_import_segment(
        &mut self,
    ) -> Result<crate::lexer::specification_token::Token, CompilerError> {
        let token = self.current().clone();
        let is_word = token
            .text
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
            && token
                .text
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_');
        if is_word {
            self.bump();
            Ok(token)
        } else {
            self.expect_identifier()
        }
    }

    /// Parse a single import item with support for "Module.symbol" syntax and file paths
    /// Examples:
    ///   Math → whole module
    ///   math.sqrt → specific symbol
    ///   Utils as U → module alias
    ///   Json.decode as jd → symbol alias
    ///   "path/to/file.cln" → file path import
    pub(super) fn parse_import_item(&mut self) -> Result<ImportItem, CompilerError> {
        // Check for file path import (string literal)
        if let TokenKind::StringLiteral(path) = self.current_kind() {
            let file_path = path.clone();
            self.bump(); // consume string literal
            return Ok(ImportItem {
                name: file_path,
                alias: None,
                is_file_import: true,
            });
        }

        let mut name = String::new();

        // A path from the project root: `app/utils`, `app/utils.cln`
        // (decision 2.3). The old dotted forms (`data.models`, `utils.add`)
        // are still read, so the import check can name the new form.
        let first_token = self.expect_import_segment()?;
        name.push_str(&first_token.text);

        loop {
            if matches!(self.current_kind(), TokenKind::Divide) {
                self.bump();
                let segment = self.expect_import_segment()?;
                name.push('/');
                name.push_str(&segment.text);
            } else if matches!(self.current_kind(), TokenKind::Dot) {
                self.bump();
                let segment = self.expect_identifier()?;
                if segment.text == "cln"
                    && !matches!(self.current_kind(), TokenKind::Dot | TokenKind::Divide)
                {
                    // The `.cln` ending is optional.
                    break;
                }
                name.push('.');
                name.push_str(&segment.text);
            } else {
                break;
            }
        }
        self.skip_whitespace();

        // Check for alias (as ...)
        let alias = if let TokenKind::Identifier(id) = self.current_kind() {
            if id == "as" {
                self.bump(); // consume 'as'
                self.skip_whitespace();
                let alias_token = self.expect_identifier()?;
                Some(alias_token.text.clone())
            } else {
                None
            }
        } else {
            None
        };

        Ok(ImportItem {
            name,
            alias,
            is_file_import: false,
        })
    }

    /// SYN002 when `return_type`, written at `location`, is `handler`:
    /// grammar.ebnf `function_return_type` and `external_return_type` do not
    /// include `handler_type` (type-system.md §"The `handler` Type").
    pub(super) fn reject_handler_return_type(
        return_type: &Type,
        location: &crate::ast::SourceLocation,
    ) -> Result<(), CompilerError> {
        if !matches!(return_type, Type::Handler) {
            return Ok(());
        }
        use crate::error::{ErrorContext, ErrorType};
        Err(CompilerError::Syntax {
            context: Box::new(
                ErrorContext::new(
                    "`handler` cannot be a function's return type: a handler is a variable \
                     or parameter type only"
                        .to_string(),
                    Some(
                        "Return the value the handler would produce, or pass the function \
                         itself as a `handler` parameter"
                            .to_string(),
                    ),
                    ErrorType::Syntax,
                    Some(location.clone()),
                )
                .with_error_code("SYN002"),
            ),
        })
    }

    pub(super) fn parse_type(&mut self) -> Result<Type, CompilerError> {
        let type_token = self.expect_identifier()?;

        // Check for generic type parameters (e.g., list<integer>, matrix<number>)
        // and precision modifiers (e.g., integer:8, number:32)
        let base_type = match type_token.text.as_str() {
            "integer" => Type::Integer,
            "number" => Type::Number,
            "string" => Type::String,
            "bytes" => Type::Bytes,
            "boolean" => Type::Boolean,
            "void" => Type::Void,
            "any" => Type::Any,
            // `none` is not accepted as a type annotation here: the lexer
            // maps `none` to TokenKind::None (a value literal, like
            // `null`), not an identifier, so it can't reach this match.
            // The type `none` exists in the spec for `null`'s inferred
            // type — user code should write `T?` for nullable variables,
            // not declare `none foo`. See spec 04-type-system.md
            // §"Nullable Types".
            "list" => {
                // Expect list<Type> [ list_behavior ]
                // spec/grammar.ebnf: list_type = "list" , "<" , type , ">" , [ list_behavior ] ;
                // list_behavior = "." , ( "line" | "pile" | "unique" | combinations )
                self.skip_whitespace();
                if matches!(self.current_kind(), TokenKind::Less) {
                    self.bump(); // consume '<'
                    self.skip_whitespace();
                    let inner_type = self.parse_type()?;
                    self.skip_whitespace();
                    self.expect(&TokenKind::Greater)?; // expect '>'
                                                       // Consume optional list_behavior suffix: any order,
                                                       // each modifier at most once (grammar.ebnf list_behavior).
                    let mut has_line = false;
                    let mut has_unique = false;
                    let mut has_pile = false;
                    loop {
                        if !matches!(self.current_kind(), TokenKind::Dot) {
                            break;
                        }
                        let saved = self.cursor;
                        self.bump(); // consume '.'
                        if let TokenKind::Identifier(kw) = self.current_kind() {
                            let kw = kw.clone();
                            let seen = match kw.as_str() {
                                "line" => &mut has_line,
                                "unique" => &mut has_unique,
                                "pile" => &mut has_pile,
                                _ => {
                                    // Not a behavior keyword — restore cursor (method call follows)
                                    self.cursor = saved;
                                    break;
                                }
                            };
                            if *seen {
                                return Err(CompilerError::parse_error(
                                    format!(
                                        "List behavior modifier '.{}' appears more than once",
                                        kw
                                    ),
                                    Some(self.current().location.clone()),
                                    Some(
                                        "Each of .line, .unique and .pile may appear at most once"
                                            .to_string(),
                                    ),
                                ));
                            }
                            *seen = true;
                            self.bump(); // consume the behavior keyword
                        } else {
                            self.cursor = saved;
                            break;
                        }
                    }
                    // A queue (.line) and a stack (.pile) are opposite
                    // behaviours; a list cannot be both (spec decision
                    // 2026-11-27, round 4).
                    let behavior = match (has_line, has_pile, has_unique) {
                        (true, true, _) => {
                            return Err(CompilerError::parse_error(
                                "A list cannot be both .line and .pile".to_string(),
                                Some(self.current().location.clone()),
                                Some(
                                    "Use .line for a queue or .pile for a stack, not both; \
                                     .unique can be combined with either"
                                        .to_string(),
                                ),
                            ));
                        }
                        (false, false, false) => ListBehavior::Default,
                        (true, false, false) => ListBehavior::Line,
                        (false, true, false) => ListBehavior::Pile,
                        (false, false, true) => ListBehavior::Unique,
                        (true, false, true) => ListBehavior::LineUnique,
                        (false, true, true) => ListBehavior::PileUnique,
                    };
                    Type::List(Box::new(inner_type), behavior)
                } else {
                    // Bare `list` meant `list<any>`: the type arguments are
                    // written (decision TYP-09).
                    self.check_bare_generic(&type_token, "list<any>")?;
                    Type::List(Box::new(Type::Any), ListBehavior::Default)
                }
            }
            "matrix" => {
                // Expect matrix<Type> — or bare `matrix` = `matrix<any>` per
                // root spec 04-type-system.md §"Bare Generic Type Shorthand".
                self.skip_whitespace();
                if matches!(self.current_kind(), TokenKind::Less) {
                    self.bump(); // consume '<'
                    self.skip_whitespace();
                    let inner_type = self.parse_type()?;
                    self.skip_whitespace();
                    self.expect(&TokenKind::Greater)?; // expect '>'
                    Type::Matrix(Box::new(inner_type))
                } else {
                    self.check_bare_generic(&type_token, "matrix<any>")?;
                    Type::Matrix(Box::new(Type::Any))
                }
            }
            "pairs" => {
                // Expect pairs<Type, Type> — or bare `pairs` = `pairs<string, any>`
                // per root spec 04-type-system.md §"Bare Generic Type Shorthand".
                self.skip_whitespace();
                if matches!(self.current_kind(), TokenKind::Less) {
                    self.bump(); // consume '<'
                    self.skip_whitespace();
                    let first_type = self.parse_type()?;
                    self.skip_whitespace();
                    self.expect(&TokenKind::Comma)?; // expect ','
                    self.skip_whitespace();
                    let second_type = self.parse_type()?;
                    self.skip_whitespace();
                    self.expect(&TokenKind::Greater)?; // expect '>'
                    Type::Pairs(Box::new(first_type), Box::new(second_type))
                } else {
                    self.check_bare_generic(&type_token, "pairs<string, any>")?;
                    Type::Pairs(Box::new(Type::String), Box::new(Type::Any))
                }
            }
            // handler — first-class function reference (WASM i32 table index)
            // grammar.ebnf: sized_type alternatives include handler
            "handler" => {
                self.check_handler_type(&type_token.location);
                Type::Handler
            }
            // Generic class type (grammar.ebnf `type`): `PagedResult<Item>`,
            // the same Type::Generic node the pest type parser builds.
            other if matches!(self.current_kind(), TokenKind::Less) => {
                self.bump(); // consume '<'
                self.skip_whitespace();
                let mut type_args = vec![self.parse_type()?];
                self.skip_whitespace();
                while self.eat(&TokenKind::Comma) {
                    self.skip_whitespace();
                    type_args.push(self.parse_type()?);
                    self.skip_whitespace();
                }
                self.expect(&TokenKind::Greater)?;
                Type::Generic(Box::new(Type::Object(other.to_string())), type_args)
            }
            other => Type::Object(other.to_string()),
        };

        // Check for precision modifiers (e.g., integer:8, number:32u)
        // Lookahead: only treat colon as precision modifier if followed by an integer literal.
        // Without this guard, `field: type` patterns (where colon is a field separator, not a
        // precision modifier) would be consumed and then fail on the identifier that follows.
        let sized_type = if self.check(&TokenKind::Colon) {
            let saved_cursor = self.cursor;
            self.bump(); // tentatively consume ':'

            if let TokenKind::IntegerLiteral(size) = self.current_kind() {
                let size = *size;
                let size_location = self.current().location.clone();
                let size_end_column = size_location.column + self.current().text.chars().count();
                self.bump(); // consume the size

                // Check for 'u' suffix for unsigned. The suffix is part of
                // the size_specifier (`":" DIGIT+ ["u"]`), so it must touch
                // the digits: in `integer:64 u` the `u` is a variable name.
                let unsigned = if let TokenKind::Identifier(suffix) = self.current_kind() {
                    let suffix_location = &self.current().location;
                    let adjacent = suffix_location.line == size_location.line
                        && suffix_location.column == size_end_column;
                    if suffix == "u" && adjacent {
                        self.bump(); // consume 'u'
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };

                // Widths from foundation/spec/type-system.md §2 "Precision Modifiers".
                let valid = match base_type {
                    Type::Integer => matches!(size, 8 | 16 | 32 | 64),
                    Type::Number => matches!(size, 32 | 64) && !unsigned,
                    _ => {
                        return Err(CompilerError::parse_error(
                            format!("Precision modifiers are only supported for integer and number types, not {:?}", base_type),
                            Some(size_location),
                            Some("Use :bits syntax only with integer or number types".to_string()),
                        ))
                    }
                };
                if !valid {
                    let base = if matches!(base_type, Type::Integer) {
                        "integer"
                    } else {
                        "number"
                    };
                    return Err(CompilerError::parse_error(
                        format!(
                            "Invalid precision '{}:{}{}'",
                            base,
                            size,
                            if unsigned { "u" } else { "" }
                        ),
                        Some(size_location),
                        Some(if base == "integer" {
                            "integer supports :8, :16, :32 and :64, each optionally followed by u"
                                .to_string()
                        } else {
                            "number supports :32 and :64".to_string()
                        }),
                    ));
                }
                // In range: 8..=64.
                let bits = size as u8;
                match base_type {
                    Type::Integer => Type::IntegerSized { bits, unsigned },
                    _ => Type::NumberSized { bits },
                }
            } else {
                // Not a precision modifier — restore cursor so the colon stays for the caller
                self.cursor = saved_cursor;
                base_type
            }
        } else {
            base_type
        };

        // Nullable-type suffix: trailing `?` wraps in Type::Nullable.
        // Spec 04-type-system.md §"Nullable Types" and EBNF `type = base_type , [ "?" ]`.
        if matches!(self.current_kind(), TokenKind::Question) {
            let question = self.bump(); // consume `?`
            if matches!(sized_type, Type::Any | Type::Void) {
                // `any` already holds none and `void` has no value (TYP-10).
                self.check_optional_any(&type_token.text, &question.location)?;
                return Ok(sized_type);
            }
            Ok(Type::Nullable(Box::new(sized_type)))
        } else {
            Ok(sized_type)
        }
    }

    /// Parse an indented block (grammar.ebnf `indented_block`): the body of
    /// a construct whose header line sits at indentation `header_level`.
    /// The body must start on a following line indented deeper than the
    /// header. Returns at the Dedent that leaves the block.
    pub(super) fn parse_block(
        &mut self,
        header_level: usize,
    ) -> Result<Vec<Statement>, CompilerError> {
        let statements = Vec::new();

        let block_indent_level = match self.current_kind() {
            TokenKind::Indent(level) if *level > header_level => {
                let level = *level;
                self.bump();
                level
            }
            // A header with nothing under it (`start:` holding only a
            // comment, before the next top-level section or the end of the
            // file) has an empty body: no following line could be mistaken
            // for its body.
            TokenKind::Eof => return Ok(statements),
            TokenKind::Dedent(level) if *level <= header_level => return Ok(statements),
            kind if header_level == 0
                && !matches!(kind, TokenKind::Indent(_))
                && self.current().location.column == 1 =>
            {
                return Ok(statements)
            }
            // `void f() background` (decision 2.7 of batch 2): there is
            // no background mark on a function.
            TokenKind::Background => {
                return Err(self.reject_background_mark(&self.current().location.clone()));
            }
            _ => {
                let token = self.current();
                return Err(CompilerError::parse_error(
                    match token.kind {
                        TokenKind::Indent(_) | TokenKind::Dedent(_) | TokenKind::Eof => {
                            "Expected an indented block: the next line must be indented deeper than the line that opens the block".to_string()
                        }
                        _ => format!(
                            "Expected an indented block on the next line, found {:?}",
                            token.kind
                        ),
                    },
                    Some(token.location.clone()),
                    Some(
                        "Put the body on the next line, indented one tab deeper than the line that opens it."
                            .to_string(),
                    ),
                ));
            }
        };

        self.parse_block_statements(block_indent_level, None)
    }

    /// The statements of a block whose lines sit at `block_indent_level`
    /// (the cursor is past the block's first Indent token). `inputs` is
    /// `Some` only for a function body, where a one-line
    /// `input type name [= default]` (grammar.ebnf
    /// `standalone_input_declaration`) declares a parameter.
    fn parse_block_statements(
        &mut self,
        block_indent_level: usize,
        mut inputs: Option<&mut InputCollector>,
    ) -> Result<Vec<Statement>, CompilerError> {
        let mut statements = Vec::new();
        // First and last line of each statement (ERR-11).
        let mut spans: Vec<(usize, usize)> = Vec::new();

        while !self.is_at_end() {
            self.skip_whitespace();

            // Skip any Indent tokens at our level (from line beginnings)
            // These indicate continued statements at the same indentation level
            while matches!(self.current_kind(), TokenKind::Indent(level) if *level == block_indent_level)
            {
                self.bump();
                self.skip_whitespace();
            }

            // Check for block terminators
            if self.is_at_end() {
                break;
            }

            // Check if we've encountered a Dedent token
            // A Dedent(N) token means "we're now at indentation level N"
            // We should exit this block if the dedent takes us BELOW our level
            if let TokenKind::Dedent(dedent_level) = self.current_kind() {
                if *dedent_level < block_indent_level {
                    // We've exited this block's scope - DON'T consume the Dedent
                    // Let the parent handle it
                    break;
                }
                // Dedent at our level or higher - consume it and continue
                // (This shouldn't happen in practice, but handle it gracefully)
                self.bump();
                continue;
            }

            // Top-level declarations end the current block
            // Note: TokenKind::Test is NOT included here because "test" can be used as a
            // function name inside blocks (e.g., calling a function named "test()")
            if matches!(
                self.current_kind(),
                TokenKind::Function | TokenKind::Class | TokenKind::Functions
            ) {
                // A declaration must start its own line. `test(car)class V`
                // used to end the block silently and start a class.
                let keyword = self.current().clone();
                let previous_on_same_line = self.tokens[..self.cursor.min(self.tokens.len())]
                    .iter()
                    .next_back()
                    .is_some_and(|t| {
                        !matches!(
                            t.kind,
                            TokenKind::Newline | TokenKind::Indent(_) | TokenKind::Dedent(_)
                        ) && t.location.line == keyword.location.line
                    });
                if previous_on_same_line {
                    return Err(CompilerError::parse_error(
                        format!("'{}' must start on its own line", keyword.text),
                        Some(keyword.location.clone()),
                        Some("Put a line break before the declaration.".to_string()),
                    ));
                }
                break;
            }

            if let Some(collector) = inputs.as_deref_mut() {
                if self.at_standalone_input_declaration() {
                    if let Err(e) = self.parse_standalone_input_declaration(collector) {
                        self.errors.push(e);
                        self.bump();
                    }
                    continue;
                }
            }

            let first_line = self.current().location.line;
            match self.parse_statement() {
                Ok(stmt) => {
                    let last_line = self.last_consumed_line();
                    if let Statement::StandaloneErrorHandler { body, location } = &stmt {
                        let location = location.clone().unwrap_or_default();
                        self.check_error_region(&mut statements, &mut spans, body, &location);
                    }
                    statements.push(stmt);
                    spans.push((first_line, last_line));
                    // One statement per line (grammar.ebnf `simple_indented_block`
                    // separates statements with NEWLINE). A declaration keyword
                    // glued to the line gets its own "must start on its own
                    // line" error from the check at the top of the loop.
                    let declaration_follows = matches!(
                        self.current_kind(),
                        TokenKind::Function | TokenKind::Class | TokenKind::Functions
                    );
                    if let Some(line) = self.previous_significant_line() {
                        if !declaration_follows && !self.statement_ends_after(line) {
                            let token = self.current();
                            self.errors.push(CompilerError::parse_error(
                                format!(
                                    "Expected a new line after the statement, found {:?}",
                                    token.kind
                                ),
                                Some(token.location.clone()),
                                Some("Put each statement on its own line.".to_string()),
                            ));
                            self.skip_rest_of_error_line();
                        }
                    }
                }
                Err(e) => {
                    self.errors.push(e);
                    // Skip the rest of the failed line so one mistake gives
                    // one error, not one per leftover token.
                    let start = self.cursor;
                    self.skip_rest_of_error_line();
                    if self.cursor == start {
                        self.bump();
                    }
                }
            }
        }

        Ok(statements)
    }

    /// Skip the tokens left on the current line (up to its line break),
    /// after an error in a statement on that line.
    fn skip_rest_of_error_line(&mut self) {
        let line = self.current().location.line;
        while !self.is_at_end()
            && !matches!(
                self.current_kind(),
                TokenKind::Newline | TokenKind::Indent(_) | TokenKind::Dedent(_)
            )
            && self.current().location.line == line
        {
            self.bump();
        }
    }

    pub(super) fn expect_identifier(
        &mut self,
    ) -> Result<crate::lexer::specification_token::Token, CompilerError> {
        match self.current_kind() {
            TokenKind::Identifier(_) => Ok(self.bump()),
            // Contextual keywords are names here too (field, function and
            // parameter names such as `source: string nullable`).
            kind if Self::is_contextual_name(kind) => Ok(self.bump()),
            _ => {
                let token = self.current();
                Err(CompilerError::parse_error(
                    format!("Expected identifier, found {:?}", token.kind),
                    Some(token.location.clone()),
                    None,
                ))
            }
        }
    }

    /// Whether `kind` can begin a `function_in_block` line: a return type or
    /// a `function_name` (grammar.ebnf §1.3).
    pub(super) fn starts_function_line(kind: &TokenKind) -> bool {
        matches!(
            kind,
            TokenKind::Identifier(_)
                | TokenKind::Test
                | TokenKind::Unit
                | TokenKind::Error
                | TokenKind::Input
                | TokenKind::Step
                | TokenKind::Description
                | TokenKind::From
                | TokenKind::To
        )
    }

    /// A class member's name where it is declared: any word, so a field or
    /// method may be named with a keyword (decision 2.12, batch 2). The
    /// value and operator words are reported by `check_declared_name`.
    pub(super) fn expect_member_declaration_name(
        &mut self,
    ) -> Result<crate::lexer::specification_token::Token, CompilerError> {
        if self.at_member_name() {
            return Ok(self.bump());
        }
        self.expect_name()
    }

    /// A `function_name` in a declaration header. grammar.ebnf §1.3 also
    /// allows the keywords `from` and `to` here.
    fn expect_function_name(
        &mut self,
    ) -> Result<crate::lexer::specification_token::Token, CompilerError> {
        match self.current_kind() {
            TokenKind::From | TokenKind::To => Ok(self.bump()),
            _ => self.expect_name(),
        }
    }

    /// Get identifier or keyword text (for cases where keywords can be used as names)
    pub(super) fn expect_name(
        &mut self,
    ) -> Result<crate::lexer::specification_token::Token, CompilerError> {
        match self.current_kind() {
            TokenKind::Identifier(_) => Ok(self.bump()),
            kind if Self::is_contextual_name(kind) => Ok(self.bump()),
            // Operator words and `start` are names in member/method position,
            // and `can` opens a capability declaration only at the top level;
            // as a member name it is an ordinary method (`auth.can("posts.write")`).
            TokenKind::And | TokenKind::Or | TokenKind::Not | TokenKind::Start | TokenKind::Can => {
                Ok(self.bump())
            }
            _ => {
                let token = self.current();
                Err(CompilerError::parse_error(
                    format!(
                        "Expected name (identifier or keyword), found {:?}",
                        token.kind
                    ),
                    Some(token.location.clone()),
                    None,
                ))
            }
        }
    }
}

/// Where a function body's first line leads: a `description`, an `input`
/// block, or the statements.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SetupItem {
    Description,
    InputBlock,
    None,
}

/// The parameters of a function being parsed: the header's parameter list,
/// extended and completed by `input` declarations (grammar.ebnf §6.2b).
pub(super) struct InputCollector {
    pub(super) parameters: Vec<Parameter>,
    /// Names declared through `input`; a name may be declared there once.
    declared: std::collections::HashSet<String>,
}

impl InputCollector {
    fn new(parameters: Vec<Parameter>) -> Self {
        Self {
            parameters,
            declared: std::collections::HashSet::new(),
        }
    }

    /// Adds one input declaration. A name that is already a header parameter
    /// is the same parameter: its type must agree, and the declaration may
    /// supply the default the header leaves out. Any other name is a new
    /// parameter, optional when it has a default.
    fn declare(
        &mut self,
        name: String,
        type_: Type,
        default_value: Option<Expression>,
        location: SourceLocation,
    ) -> Result<(), CompilerError> {
        if !self.declared.insert(name.clone()) {
            return Err(CompilerError::parse_error(
                format!("Duplicate input declaration '{name}'"),
                Some(location),
                None,
            ));
        }
        match self.parameters.iter_mut().find(|p| p.name == name) {
            Some(existing) => {
                if existing.type_ != type_ {
                    return Err(CompilerError::parse_error(
                        format!(
                            "Input declaration '{name}' has type {type_} but the parameter was declared {}",
                            existing.type_
                        ),
                        Some(location),
                        None,
                    ));
                }
                if let Some(default_value) = default_value {
                    if existing.default_value.is_some() {
                        return Err(CompilerError::parse_error(
                            format!("Parameter '{name}' already has a default value"),
                            Some(location),
                            Some(
                                "Give the default in the header or in 'input', not both."
                                    .to_string(),
                            ),
                        ));
                    }
                    existing.default_value = Some(default_value);
                    existing.default_location = Some(location);
                }
            }
            None => self.parameters.push(Parameter {
                name,
                type_,
                default_value,
                default_location: Some(location),
            }),
        }
        Ok(())
    }
}
