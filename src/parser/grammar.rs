use super::parser_impl::ErrorRecoveringParser;
use crate::ast::{Expression, Program, Statement};
use crate::error::CompilerError;
use pest_derive::Parser;

#[derive(Parser)]
#[grammar = "parser/grammar.pest"]
pub struct CleanParser;

/// Outcome of `parse_single_statement`, used by the v3 typed-emission bridge
/// `_emit_stmt_from_source` (typed-emission.md §3.11).
pub enum SingleStatementParse {
    /// Parsed exactly one statement.
    Statement(Statement),
    /// Fragment parsed as a valid expression but not a statement — PLUGIN012.
    ExpressionNotStatement,
    /// Fragment failed to parse. `byte_offset` is the parser's reported offset
    /// relative to the fragment (0 if unknown).
    ParseError { message: String, byte_offset: usize },
}

/// Outcome of `parse_single_expression`, used by the v3 typed-emission bridge
/// `_emit_expr_from_source` (typed-emission.md §3.16, Amendment 6).
pub enum SingleExpressionParse {
    /// Parsed exactly one expression.
    Expression(Expression),
    /// Fragment parses as a statement but not a bare expression — PLUGIN016.
    StatementNotExpression,
    /// Fragment failed to parse as an expression. `byte_offset` is the parser's
    /// reported offset relative to the fragment (0 if unknown).
    ParseError { message: String, byte_offset: usize },
}

impl CleanParser {
    /// Static method for parsing program from source string
    pub fn parse_program(source: &str) -> Result<Program, CompilerError> {
        let mut parser = ErrorRecoveringParser::new(source, "");
        parser.parse_program()
    }

    /// Parse a Clean-source fragment as a single statement (or a small sequence
    /// which is flattened into a synthetic block). Used by the v3 typed-emission
    /// bridge `_emit_stmt_from_source` (typed-emission.md §3.11).
    ///
    /// Strategy: wrap the fragment inside a synthetic `start:` block with the
    /// required indentation, then parse the wrapper as a full program and
    /// extract the resulting statements. This reuses the entire parser without
    /// introducing a new grammar entry point.
    ///
    /// Returns:
    /// - `Statement(s)` on success — for multi-statement fragments, wrapped as
    ///   a block via `Statement::If { cond=true, then_branch=stmts }` matching
    ///   the block-representation convention used by `_stmt_block` in
    ///   `typed_emission::bridges`.
    /// - `ExpressionNotStatement` if the fragment parses as an expression only
    ///   (e.g. `1 + 1`) — the bridge maps this to PLUGIN012.
    /// - `ParseError` with the fragment-relative byte offset for translation.
    pub fn parse_single_statement(source: &str) -> SingleStatementParse {
        let trimmed = source.trim_end_matches(&[' ', '\t', '\n', '\r'][..]);
        if trimmed.trim_start().is_empty() {
            return SingleStatementParse::ParseError {
                message: "empty source fragment".to_string(),
                byte_offset: 0,
            };
        }

        // Indent every non-empty line by one tab so it lives under `start:`.
        let mut indented = String::with_capacity(trimmed.len() + 16);
        for (i, line) in trimmed.lines().enumerate() {
            if i > 0 {
                indented.push('\n');
            }
            if line.is_empty() {
                continue;
            }
            indented.push('\t');
            indented.push_str(line);
        }
        let wrapped = format!("start:\n{}\n", indented);
        // Plugin fragments (endpoint handler bodies, plugin-built method
        // bodies) must parse exactly like a regular function body, so the
        // token-driven parser used for source files goes first: it handles ORM
        // query blocks (`User u = User.first:` + indented `where:`), generic
        // class types, field assignment and statements after nested blocks the
        // same way as everywhere else. The pest grammar remains the fallback
        // and the source of diagnostics.
        let program = match parse_with_token_parser_result(&wrapped) {
            Ok(p) => p,
            Err(Some(e)) if is_removed_form_error(&e) => {
                let byte_offset = error_byte_offset(&e)
                    .map(|b| statement_fragment_offset(trimmed, b))
                    .unwrap_or(0);
                return SingleStatementParse::ParseError {
                    message: e.to_string(),
                    byte_offset,
                };
            }
            Err(_) => {
                let mut parser = ErrorRecoveringParser::new(&wrapped, "<plugin-fragment>");
                match parser.parse_program() {
                    Ok(p) => p,
                    Err(e) => {
                        // Before returning ParseError, probe whether the fragment
                        // parses as a valid expression — if so, this is PLUGIN012
                        // territory (typed-emission.md §3.11), not a syntax error.
                        if is_valid_expression(trimmed) {
                            return SingleStatementParse::ExpressionNotStatement;
                        }
                        let byte_offset = error_byte_offset(&e)
                            .map(|b| statement_fragment_offset(trimmed, b))
                            .unwrap_or(0);
                        return SingleStatementParse::ParseError {
                            message: e.to_string(),
                            byte_offset,
                        };
                    }
                }
            }
        };

        // The parser stores the `start:` block in `program.start_function`.
        // Multiple synthetic containers are checked as a defense against grammar
        // refactors that move the storage location.
        let body: Vec<Statement> = if let Some(f) = &program.start_function {
            f.body.clone()
        } else if let Some(f) = program.functions.iter().find(|f| f.name == "start") {
            f.body.clone()
        } else {
            return SingleStatementParse::ParseError {
                message: "internal: synthetic start block missing after parse".to_string(),
                byte_offset: 0,
            };
        };

        // Locations are relative to the wrapper; make them relative to the
        // fragment (every fragment line got one leading TAB).
        let mut body = body;
        let frame = FragmentFrame {
            first_line_shift: 1,
            other_line_shift: 1,
            leading_lines: 0,
            leading_columns: 0,
        };
        for stmt in body.iter_mut() {
            stmt.for_each_location_mut(&mut |loc| frame.rebase(loc));
        }

        if body.is_empty() {
            // No statement extracted. Could be an expression-only fragment
            // (which the statement grammar accepts as an Expression statement
            // via the `expression` rule — so this path is rare) or an empty
            // input. Try to detect an expression by re-parsing.
            if is_valid_expression(trimmed) {
                return SingleStatementParse::ExpressionNotStatement;
            }
            return SingleStatementParse::ParseError {
                message: "no statement recognized in fragment".to_string(),
                byte_offset: 0,
            };
        }

        // If the fragment produced exactly one Statement::Expression that is
        // NOT a call/assignment-like form, flag it as ExpressionNotStatement
        // per §3.11 PLUGIN012 contract. Calls, method calls, and property
        // accesses used as effectful statements remain valid.
        if body.len() == 1 {
            if let Statement::Expression { expr, .. } = &body[0] {
                if !is_statement_shaped_expression(expr) {
                    return SingleStatementParse::ExpressionNotStatement;
                }
            }
            return SingleStatementParse::Statement(body.into_iter().next().unwrap());
        }

        // Multiple statements — wrap in the same block convention used by
        // `_stmt_block` so downstream bridges (_emit_function body, _stmt_if)
        // can flatten it uniformly.
        use crate::ast::{Expression, Value};
        SingleStatementParse::Statement(Statement::If {
            condition: Expression::Literal(Value::Boolean(true)),
            then_branch: body,
            else_branch: None,
            location: None,
        })
    }

    /// Parse a Clean-source fragment as a single expression. Used by the v3
    /// typed-emission bridge `_emit_expr_from_source` (typed-emission.md §3.16,
    /// Amendment 6). Mirror of `parse_single_statement`.
    ///
    /// Strategy: wrap the fragment as the initializer of a synthetic typed
    /// variable declaration inside a `start:` block, parse the wrapper as a
    /// full program, and extract the RHS expression. Multiple typed prefixes
    /// (`integer`, `number`, `string`, `boolean`) are tried so the fragment's
    /// concrete type does not need to be known ahead of time.
    ///
    /// Returns:
    /// - `Expression(e)` on success.
    /// - `StatementNotExpression` if the fragment does not parse as an
    ///   expression but does parse as a statement (e.g. `return 42`,
    ///   `x = 1`) — the bridge maps this to PLUGIN016.
    /// - `ParseError` with the fragment-relative byte offset otherwise —
    ///   the bridge maps this to PLUGIN015.
    pub fn parse_single_expression(source: &str) -> SingleExpressionParse {
        let ws: &[char] = &[' ', '\t', '\n', '\r'];
        let trimmed = source.trim_matches(ws);
        // Parser offsets are relative to `trimmed`; report them relative to `source`.
        let leading_ws = source.len() - source.trim_start_matches(ws).len();
        let leading = &source[..leading_ws];
        let leading_lines = leading.matches('\n').count();
        let leading_columns = leading
            .rsplit('\n')
            .next()
            .map_or(0, |last| last.chars().count());
        if trimmed.is_empty() {
            return SingleExpressionParse::ParseError {
                message: "empty source fragment".to_string(),
                byte_offset: 0,
            };
        }

        // Expression fragments parse exactly like expressions in a source file
        // (string interpolation included), so the token-driven parser used
        // for source files and statement fragments goes first. The pest
        // wrappers below remain the fallback and the source of diagnostics.
        if !trimmed.contains('\n') {
            let wrapped = format!("start:\n\tany __x = {}\n", trimmed);
            if let Some(program) = parse_with_token_parser(&wrapped) {
                let body = program
                    .start_function
                    .as_ref()
                    .map(|f| &f.body)
                    .or_else(|| {
                        program
                            .functions
                            .iter()
                            .find(|f| f.name == "start")
                            .map(|f| &f.body)
                    });
                if let Some(
                    [Statement::VariableDecl {
                        initializer: Some(expr),
                        ..
                    }],
                ) = body.map(Vec::as_slice)
                {
                    let frame = FragmentFrame {
                        first_line_shift: "\tany __x = ".len(),
                        other_line_shift: 0,
                        leading_lines,
                        leading_columns,
                    };
                    return SingleExpressionParse::Expression(frame.rebased(expr.clone()));
                }
            }
        }

        // Try wrapping the fragment as the RHS of a typed variable declaration.
        // The concrete type is unknown, so probe each primitive prefix — if any
        // wrapper parses cleanly, the fragment is a valid expression.
        let mut last_err: Option<(String, usize)> = None;
        for prefix in ["integer", "number", "string", "boolean"] {
            // Wrapped shape: `start:\n\t<prefix> __x = <fragment>\n`
            let wrapper_lhs = format!("{} __x = ", prefix);
            let wrapped = format!("start:\n\t{}{}\n", wrapper_lhs, trimmed);
            // Byte offset of the first fragment byte inside `wrapped`:
            //   "start:\n" + "\t" + wrapper_lhs
            let wrapped_prefix_len = "start:\n".len() + 1 + wrapper_lhs.len();

            let mut parser = ErrorRecoveringParser::new(&wrapped, "<plugin-fragment-expr>");
            let program = match parser.parse_program() {
                Ok(p) => p,
                Err(e) => {
                    let byte_offset = error_byte_offset(&e)
                        .and_then(|b| b.checked_sub(wrapped_prefix_len))
                        .map(|b| leading_ws + b.min(trimmed.len()))
                        .unwrap_or(0);
                    last_err = Some((e.to_string(), byte_offset));
                    continue;
                }
            };

            // Extract the initializer expression from the synthetic variable decl.
            let body: &Vec<Statement> = if let Some(f) = &program.start_function {
                &f.body
            } else if let Some(f) = program.functions.iter().find(|f| f.name == "start") {
                &f.body
            } else {
                continue;
            };

            let frame = FragmentFrame {
                first_line_shift: 1 + wrapper_lhs.len(),
                other_line_shift: 0,
                leading_lines,
                leading_columns,
            };
            for stmt in body {
                if let Statement::VariableDecl {
                    initializer: Some(expr),
                    ..
                } = stmt
                {
                    return SingleExpressionParse::Expression(frame.rebased(expr.clone()));
                }
                // Some grammars route the typed initialiser through an Assignment
                // statement instead of VariableDecl; accept that shape too.
                if let Statement::Assignment { value, .. } = stmt {
                    return SingleExpressionParse::Expression(frame.rebased(value.clone()));
                }
            }
        }

        // Every wrapper failed. Distinguish "not an expression but IS a
        // statement" (PLUGIN016) from "not parseable at all" (PLUGIN015).
        if let SingleStatementParse::Statement(_) = Self::parse_single_statement(trimmed) {
            return SingleExpressionParse::StatementNotExpression;
        }

        let (message, byte_offset) =
            last_err.unwrap_or_else(|| ("source is not a valid Clean expression".to_string(), 0));
        SingleExpressionParse::ParseError {
            message,
            byte_offset,
        }
    }
}

/// How a fragment sits in the wrapper program it is parsed in: the wrapper's
/// line 1 is `start:`, its line 2 holds the fragment's first line after
/// `first_line_shift` added characters, and every later line has
/// `other_line_shift` added characters. `leading_lines` / `leading_columns`
/// is the whitespace trimmed off the fragment before wrapping.
struct FragmentFrame {
    first_line_shift: usize,
    other_line_shift: usize,
    leading_lines: usize,
    leading_columns: usize,
}

impl FragmentFrame {
    /// Make a location parsed from the wrapper relative to the fragment
    /// (1-based line and column within the fragment). Byte offsets are
    /// dropped: they were offsets into the wrapper.
    fn rebase(&self, loc: &mut crate::ast::SourceLocation) {
        if !loc.file.starts_with("<plugin-fragment") {
            return;
        }
        match loc.line {
            0 | 1 => {
                loc.line = 1 + self.leading_lines;
                loc.column = 1 + self.leading_columns;
            }
            2 => {
                loc.column =
                    loc.column.saturating_sub(self.first_line_shift).max(1) + self.leading_columns;
                loc.line = 1 + self.leading_lines;
            }
            line => {
                loc.column = loc.column.saturating_sub(self.other_line_shift).max(1);
                loc.line = line - 1 + self.leading_lines;
            }
        }
        loc.byte_start = None;
        loc.byte_end = None;
    }

    fn rebased(&self, mut expr: Expression) -> Expression {
        expr.for_each_location_mut(&mut |loc| self.rebase(loc));
        expr
    }
}

/// Plugin block keywords of the loaded plugins, shared with fragment parsing
/// so a nested block (`transaction:` inside an endpoint handler) parses as a
/// framework block exactly as it does in a source file.
static FRAGMENT_BLOCK_KEYWORDS: std::sync::RwLock<Vec<String>> = std::sync::RwLock::new(Vec::new());

/// Record plugin block keywords for fragment parsing (union with any already
/// registered by other loaded registries).
pub fn register_fragment_block_keywords(keywords: &[String]) {
    if let Ok(mut known) = FRAGMENT_BLOCK_KEYWORDS.write() {
        for keyword in keywords {
            if !known.contains(keyword) {
                known.push(keyword.clone());
            }
        }
    }
}

/// Header attributes of the loaded plugins' blocks (`html var="card":`),
/// shared with fragment parsing like `FRAGMENT_BLOCK_KEYWORDS`.
static FRAGMENT_BLOCK_HEADER_ATTRIBUTES: std::sync::LazyLock<
    std::sync::RwLock<std::collections::HashMap<String, Vec<String>>>,
> = std::sync::LazyLock::new(Default::default);

/// Record block header attributes for fragment parsing (union with any
/// already registered by other loaded registries).
pub fn register_fragment_block_header_attributes(
    attributes: &std::collections::HashMap<String, Vec<String>>,
) {
    if let Ok(mut known) = FRAGMENT_BLOCK_HEADER_ATTRIBUTES.write() {
        for (block_name, names) in attributes {
            let entry = known.entry(block_name.clone()).or_default();
            for name in names {
                if !entry.contains(name) {
                    entry.push(name.clone());
                }
            }
        }
    }
}

/// Parse a wrapped plugin fragment (`start:` + indented body) with the
/// token-driven parser used for regular source files. Returns `None` when the
/// lexer or parser rejects it.
fn parse_with_token_parser(wrapped: &str) -> Option<Program> {
    parse_with_token_parser_result(wrapped).ok()
}

/// The token parser's result for a wrapped fragment; `Err(None)` when the
/// fragment does not lex.
fn parse_with_token_parser_result(wrapped: &str) -> Result<Program, Option<CompilerError>> {
    use crate::lexer::specification_lexer::{SourceCode, SpecificationLexer};
    use crate::parser::SpecificationParser;

    let source_code = SourceCode::new(wrapped.to_string(), "<plugin-fragment>".to_string());
    let tokens = SpecificationLexer::new(&source_code)
        .tokenize()
        .map_err(|_| None)?;
    let keywords = FRAGMENT_BLOCK_KEYWORDS
        .read()
        .map(|k| k.clone())
        .unwrap_or_default();
    let mut parser = SpecificationParser::with_plugin_keywords(tokens, keywords);
    if let Ok(attributes) = FRAGMENT_BLOCK_HEADER_ATTRIBUTES.read() {
        parser.set_block_header_attributes(attributes.clone());
    }
    parser.set_lenient_section_order(true);
    parser.parse_program().map_err(Some)
}

/// Whether a parse error is the rejection of a form convergence Phase 4A
/// removed. Such an error is reported as it is: the pest fallback must not
/// accept the old form (it still knows `null`, `printl`, ...).
fn is_removed_form_error(error: &CompilerError) -> bool {
    let text = error.to_string();
    crate::parser::token_parser::old_forms::REMOVED_FORM_MESSAGES
        .iter()
        .any(|m| text.contains(m))
}

/// Byte offset (into the parsed source) recorded in a parse error's location.
fn error_byte_offset(error: &CompilerError) -> Option<usize> {
    let location = match error {
        CompilerError::Syntax { context }
        | CompilerError::Type { context }
        | CompilerError::Memory { context }
        | CompilerError::Codegen { context }
        | CompilerError::IO { context }
        | CompilerError::Runtime { context }
        | CompilerError::Validation { context }
        | CompilerError::Module { context } => context.location.as_ref(),
        CompilerError::PluginError { location, .. } => location.as_ref(),
        CompilerError::LexError(_) => None,
    };
    location.and_then(|l| l.byte_start)
}

/// Map a byte offset in the `parse_single_statement` wrapper back to the
/// fragment. The wrapper is `start:\n` followed by every fragment line, with a
/// TAB prepended to each non-empty line, so each line before the error shifts
/// the offset by its TAB.
fn statement_fragment_offset(fragment: &str, wrapped_byte: usize) -> usize {
    let mut wrapped_pos = "start:\n".len();
    let mut fragment_pos = 0;
    for line in fragment.split('\n') {
        // The wrapper is built from `str::lines`, which drops a trailing '\r'.
        let content = line.strip_suffix('\r').unwrap_or(line);
        if !content.is_empty() {
            wrapped_pos += 1; // the TAB
        }
        let line_end = wrapped_pos + content.len();
        if wrapped_byte <= line_end {
            return fragment_pos + wrapped_byte.saturating_sub(wrapped_pos);
        }
        wrapped_pos = line_end + 1; // '\n'
        fragment_pos += line.len() + 1;
    }
    fragment.len()
}

/// Returns true iff an expression, when appearing as a bare statement, is
/// meaningful (has side-effects or a resolved-later shape). Numeric/string/
/// arithmetic-only expressions are rejected as PLUGIN012.
fn is_statement_shaped_expression(expr: &crate::ast::Expression) -> bool {
    use crate::ast::Expression as E;
    matches!(
        expr,
        E::Call(_, _)
            | E::MethodCall { .. }
            | E::StaticMethodCall { .. }
            | E::NamespaceCall { .. }
            | E::PropertyAccess { .. }
    )
}

/// Attempt to parse the fragment as a Clean expression. Returns true if it
/// parses cleanly as an expression but not as a statement.
fn is_valid_expression(source: &str) -> bool {
    // Probe the expression parser by wrapping the fragment as the initializer
    // of a variable declaration. If that whole program parses, the fragment
    // is a valid expression; otherwise it isn't. We try multiple wrappers to
    // cover integer/number/string/boolean-shaped fragments without inferring
    // a type — the parser accepts whichever matches.
    for prefix in ["integer x", "number x", "string x", "boolean x"] {
        let wrapped = format!("start:\n\t{} = {}\n", prefix, source.trim());
        let mut parser = ErrorRecoveringParser::new(&wrapped, "<plugin-fragment-expr-probe>");
        if parser.parse_program().is_ok() {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: fragment parse errors used to always report byte offset 0
    /// because the offset was scraped from the error's display text, which never
    /// contains it. The offset now comes from the error location.
    #[test]
    fn single_statement_parse_error_reports_fragment_offset() {
        let fragment = "integer x = 1\nprint(x\n";
        match CleanParser::parse_single_statement(fragment) {
            SingleStatementParse::ParseError { byte_offset, .. } => {
                // The error is on the second line (`print(x` is unclosed).
                assert!(
                    byte_offset >= "integer x = 1\n".len() && byte_offset <= fragment.len(),
                    "offset {} must point into the second line of the fragment",
                    byte_offset
                );
            }
            _ => panic!("fragment must fail to parse"),
        }
    }

    /// `this` is reserved and unused (grammar.ebnf): plugin-emitted text that
    /// uses it is rejected with the SYN002 that names the bare-name form, by
    /// the pest grammar the fragment parser falls back to as well as by the
    /// token parser.
    #[test]
    fn plugin_fragment_using_this_is_rejected() {
        for fragment in [
            "return this.count\n",
            "this.count = 1\n",
            "this.reset()\n",
            "print(this)\n",
            "integer n = this.count + 1\n",
        ] {
            let wrapped = format!("start:\n\t{}", fragment);
            let pest_error = ErrorRecoveringParser::new(&wrapped, "<plugin-fragment>")
                .parse_program()
                .expect_err("the pest grammar must reject `this`");
            assert_eq!(
                pest_error.context().and_then(|c| c.error_code.as_deref()),
                Some("SYN002"),
                "{}: {}",
                fragment,
                pest_error
            );
            assert!(
                pest_error
                    .to_string()
                    .contains(crate::parser::THIS_NOT_USED_MESSAGE),
                "{}: {}",
                fragment,
                pest_error
            );
            assert!(
                parse_with_token_parser(&wrapped).is_none(),
                "the token parser must reject `{}`",
                fragment
            );
            match CleanParser::parse_single_statement(fragment) {
                SingleStatementParse::ParseError { message, .. } => assert!(
                    message.contains(crate::parser::THIS_NOT_USED_MESSAGE),
                    "{}: {}",
                    fragment,
                    message
                ),
                _ => panic!("`{}` must not parse as a statement", fragment),
            }
        }
        // A name that starts with `this` is an ordinary name.
        assert!(matches!(
            CleanParser::parse_single_statement("integer thisCount = 1\n"),
            SingleStatementParse::Statement(_)
        ));
        assert!(matches!(
            CleanParser::parse_single_expression("this.count"),
            SingleExpressionParse::ParseError { .. }
        ));
    }

    /// The pest grammar (fragment fallback and diagnostics) accepts any
    /// keyword after `.` (grammar.ebnf `member_name`) but still rejects a
    /// keyword as a plain identifier.
    #[test]
    fn pest_grammar_accepts_keywords_as_member_names() {
        use pest::Parser;
        for source in [
            "start:\n\tstring t = auth.tenant.require()\n",
            "start:\n\tany k = item.type\n",
            "start:\n\tjob.start = 2\n",
            "start:\n\tinteger n = obj.state.length()\n",
        ] {
            assert!(
                CleanParser::parse(Rule::program, source).is_ok(),
                "pest must parse `{}`",
                source
            );
        }
        assert!(CleanParser::parse(Rule::identifier, "while").is_err());
    }

    /// Regression: `"{x}"` in an expression fragment
    /// (`_emit_expr_from_source`) was kept as literal text, while the same
    /// literal in a statement fragment was interpolated.
    #[test]
    fn single_expression_fragment_interpolates_strings() {
        match CleanParser::parse_single_expression("\"v{n}\" == \"v5\"") {
            SingleExpressionParse::Expression(Expression::Binary(left, ..)) => {
                assert!(
                    matches!(*left, Expression::StringInterpolation(_)),
                    "left operand must be an interpolated string, got {:?}",
                    left
                );
            }
            SingleExpressionParse::Expression(other) => {
                panic!("fragment must parse as a comparison, got {:?}", other)
            }
            _ => panic!("fragment must parse as an expression"),
        }
    }

    #[test]
    fn single_expression_parse_error_reports_fragment_offset() {
        let fragment = "  1 + (2 * ";
        match CleanParser::parse_single_expression(fragment) {
            SingleExpressionParse::ParseError { byte_offset, .. } => {
                assert!(
                    byte_offset > "  1 ".len() && byte_offset <= fragment.len(),
                    "offset {} must point at the unfinished group",
                    byte_offset
                );
            }
            _ => panic!("fragment must fail to parse as an expression"),
        }
    }

    /// The arms of an `if` / `else if` chain, outermost first.
    fn else_if_arms(stmt: &Statement) -> Vec<&Vec<Statement>> {
        let mut arms = Vec::new();
        let mut current = stmt;
        loop {
            let Statement::If {
                then_branch,
                else_branch,
                ..
            } = current
            else {
                panic!("expected an if statement, got {:?}", current)
            };
            arms.push(then_branch);
            match else_branch.as_deref() {
                Some([next @ Statement::If { .. }]) => current = next,
                Some(other) => panic!("unexpected else branch {:?}", other),
                None => return arms,
            }
        }
    }

    /// The chain `f == "agree"` / `"size"` / `"bio"` whose first two arms end
    /// with a nested `if` that has no `else`.
    fn assert_three_arm_chain(stmt: &Statement) {
        let arms = else_if_arms(stmt);
        assert_eq!(arms.len(), 3, "chain must keep all three arms: {:?}", stmt);
        for arm in &arms[..2] {
            match arm.as_slice() {
                [Statement::If { else_branch, .. }] => assert!(
                    else_branch.is_none(),
                    "the nested if must not take the next else-if arm: {:?}",
                    stmt
                ),
                other => panic!("arm must hold the nested if, got {:?}", other),
            }
        }
    }

    /// Regression (issue #41): a fragment whose `else if` arm ends with a
    /// nested `if` — frame.ui's generated setBound. The nested `if` took the
    /// following `else if` and that arm never ran. The pest side is covered
    /// by `pest_else_belongs_to_the_if_at_its_indentation`.
    #[test]
    fn fragment_else_if_after_nested_if_stays_in_the_outer_chain() {
        // Changed in 0.33.186: this. is not part of Clean (developer decision)
        let fragment = "if __field == \"agree\"\n\tif __value != \"\"\n\t\tagree = __value.toBoolean()\nelse if __field == \"size\"\n\tif __value != \"\"\n\t\tsize = __value.toInteger()\nelse if __field == \"bio\"\n\tbio = __value\n";
        match CleanParser::parse_single_statement(fragment) {
            SingleStatementParse::Statement(stmt) => assert_three_arm_chain(&stmt),
            _ => panic!("fragment must parse as a statement"),
        }
    }

    /// The pest grammar gives an `else` to the `if` at its own indentation in
    /// every block form: `start:`, function bodies, class methods and
    /// constructors.
    #[test]
    fn pest_else_belongs_to_the_if_at_its_indentation() {
        let chain = |indent: &str| {
            [
                "if f == \"agree\"",
                "\tif v != \"\"",
                "\t\tprintl(\"agree\")",
                "else if f == \"size\"",
                "\tif v != \"\"",
                "\t\tprintl(\"size\")",
                "else if f == \"bio\"",
                "\tprintl(\"bio\")",
            ]
            .iter()
            .map(|line| format!("{}{}\n", indent, line))
            .collect::<String>()
        };
        let parse = |source: &str| {
            ErrorRecoveringParser::new(source, "")
                .parse_program()
                .unwrap_or_else(|e| panic!("pest must parse `{}`: {}", source, e))
        };

        let program = parse(&format!(
            "start:\n\tstring f = \"size\"\n\tstring v = \"1\"\n{}",
            chain("\t")
        ));
        let body = &program.start_function.as_ref().expect("start block").body;
        assert_three_arm_chain(&body[2]);

        let program = parse(&format!(
            "functions:\n\tvoid pick(string f, string v)\n{}",
            chain("\t\t")
        ));
        let pick = program
            .functions
            .iter()
            .find(|f| f.name == "pick")
            .expect("function pick");
        assert_three_arm_chain(&pick.body[0]);

        let program = parse(&format!(
            "class Box\n\tinteger n = 0\n\n\tconstructor(string f, string v)\n{}\n\tfunctions:\n\t\tvoid pick(string f, string v)\n{}",
            chain("\t\t"),
            chain("\t\t\t")
        ));
        let class = &program.classes[0];
        let constructor = class.constructor.as_ref().expect("constructor");
        assert_three_arm_chain(&constructor.body[0]);
        assert_three_arm_chain(&class.methods[0].body[0]);
    }

    #[test]
    fn statement_offsets_skip_the_wrapper_tabs() {
        // wrapped: "start:\n\tab\n\n\tcd\n"
        let fragment = "ab\n\ncd";
        assert_eq!(statement_fragment_offset(fragment, "start:\n\t".len()), 0);
        assert_eq!(statement_fragment_offset(fragment, "start:\n\ta".len()), 1);
        assert_eq!(
            statement_fragment_offset(fragment, "start:\n\tab\n\n\tc".len()),
            "ab\n\nc".len()
        );
    }
}
