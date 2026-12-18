//! Old forms removed by convergence Phase 4A that the parser finds.
//!
//! Each check reports an error that names the new form. Under `cln migrate`
//! (see `crate::migrate`) it records the site instead and the parse goes on
//! with the old meaning, so one run finds every old form in a file.

use super::TokenParser;
use crate::ast::{Expression, SourceLocation, Value};
use crate::error::{CompilerError, ErrorContext, ErrorType};
use crate::lexer::specification_token::TokenKind;
use crate::migrate::collector::{self, NameRole, SiteKind};

/// File name of the location that links a placeholder's value to the
/// typechecker's report of its type under `cln migrate`.
pub const MIGRATE_PLACEHOLDER_FILE: &str = "<migrate-placeholder>";
/// Same for an `if c then a else b` expression.
pub const MIGRATE_IF_FILE: &str = "<migrate-if>";

/// Text every Phase 4A rejection message contains (one per rule), so a
/// caller can tell such an error from other parse errors.
pub const REMOVED_FORM_MESSAGES: &[&str] = &[
    "is never closed",
    "goes before a function call: only a call can run",
    "`start:` takes no parameters",
    "comes first in a class body",
    "must come first in the function header",
    "must come before the function's code",
    "is not a Clean word: write `none`",
    "Test absence with `is",
    "was removed: write `print(x)`",
    "`print(x) +` was removed",
    "`print` takes one value",
    "A `{` in text opens a placeholder",
    "A placeholder holds a name or a field path",
    "is not an expression: set a variable",
    "a name starts with a letter",
    "is a value: write `math.",
    "is reserved and cannot be",
    "was removed: write the condition in a",
    "was removed: write the condition in an",
    "The `handler` type was removed",
    "`intent` was removed",
    "links a function to its document",
    "is absolute: write this path from the project root",
    "block inside a function was removed",
    "`start` only gives a `later` its value",
    "A `later` value is a started call",
    "A `later` declaration names its type",
    "Endpoint tests were removed",
    "cannot be marked `background`",
    "A `source:` block names both",
    "Write the key with a colon",
];

/// Words that are never a name (decisions 2.7 and 2.12, the lists of the
/// new lexical structure): the keywords, the keywords reserved for later,
/// and the type and module names.
pub const RESERVED_NAMES: &[&str] = &[
    // Keywords
    "after",
    "always",
    "and",
    "any",
    "assert",
    "background",
    "base",
    "before",
    "break",
    "can",
    "class",
    "compiletime",
    "constant",
    "constructor",
    "continue",
    "default",
    "else",
    "error",
    "fails",
    "false",
    "function",
    "functions",
    "handles",
    "host",
    "if",
    "import",
    "in",
    "is",
    "isnt",
    "iterate",
    "later",
    "libraries",
    "namespace",
    "none",
    "not",
    "onError",
    "or",
    "print",
    "public",
    "reset",
    "return",
    "spec",
    "start",
    "state",
    "tests",
    "to",
    "true",
    "watch",
    "while",
    "with",
    // Reserved keywords not yet used
    "for",
    "returns",
    "this",
    "unit",
    // Type and module names
    "boolean",
    "bytes",
    "datetime",
    "duration",
    "file",
    "http",
    "input",
    "integer",
    "json",
    "list",
    "math",
    "matrix",
    "number",
    "pairs",
    "string",
    "time",
    "void",
];

/// The words a class member may never be named, though other keywords may
/// (decision 2.12 of batch 2): the value and operator words.
pub const VALUE_WORDS: &[&str] = &[
    "true", "false", "none", "not", "and", "or", "is", "isnt", "default", "onError", "if", "base",
];

/// Whether a name is reserved in its role.
pub fn is_reserved_name(name: &str, role: NameRole) -> bool {
    match role {
        NameRole::Member => VALUE_WORDS.contains(&name),
        _ => RESERVED_NAMES.contains(&name),
    }
}

/// Whether a pairs key may be written bare (decision 2.9): a name (a
/// letter, then letters, digits and `_`) that is not a value or operator
/// word.
pub fn is_valid_key_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !VALUE_WORDS.contains(&text)
}

/// The plugin a `libraries:` name stands for: `server` is `frame.server`
/// (decision 2.2).
pub fn library_plugin_name(short: &str) -> String {
    format!("frame.{short}")
}

/// The `libraries:` name of a plugin: `frame.server` is `server`.
pub fn library_short_name(plugin: &str) -> String {
    plugin.strip_prefix("frame.").unwrap_or(plugin).to_string()
}

/// Code a plugin generated (a fragment it returned, or a file it added to
/// the build, such as `__plugin_frame_ui__/routes.cln` or
/// `__page_routes_generated.cln`). It may declare `_` names: users cannot
/// write them, so they never clash with the user's own names (decision 2.6).
pub fn is_plugin_generated(location: &SourceLocation) -> bool {
    location.file.starts_with("<plugin")
        || std::path::Path::new(&location.file)
            .components()
            .any(|c| c.as_os_str().to_string_lossy().starts_with("__"))
}

/// A syntax error with a code, a message and a help line.
pub(crate) fn old_form_error(
    code: &str,
    message: String,
    help: &str,
    location: SourceLocation,
) -> CompilerError {
    CompilerError::Syntax {
        context: Box::new(
            ErrorContext::new(
                message,
                Some(help.to_string()),
                ErrorType::Syntax,
                Some(location),
            )
            .with_error_code(code),
        ),
    }
}

/// The location `chars` characters to the right of `location` on its line.
fn shifted(location: &SourceLocation, chars: usize, bytes: usize) -> SourceLocation {
    SourceLocation {
        line: location.line,
        column: location.column + chars,
        file: location.file.clone(),
        byte_start: location.byte_start.map(|b| b + bytes),
        byte_end: None,
    }
}

/// Byte offsets of the `{` characters a string literal holds as text, each
/// with the offset of its matching `}` when there is one. `quote` is the
/// byte offset of the opening quote in `source`.
///
/// A `{` is text when the lexer does not read it as a placeholder (decision
/// 1.8 removes that guess). `\{` is already escaped, and braces that start
/// with an escaped quote (`"{\"a\": 1}"`) stay text in the new form too.
pub fn literal_braces(source: &str, quote: usize) -> Vec<(usize, Option<usize>)> {
    let bytes = source.as_bytes();
    let mut found = Vec::new();
    if bytes.get(quote) != Some(&b'"') {
        return found;
    }
    let mut i = quote + 1;
    // Open literal braces waiting for their `}`, as indexes into `found`.
    let mut open: Vec<usize> = Vec::new();
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\n' => break,
            b'\\' => {
                i += 2;
                continue;
            }
            b'{' => {
                let (placeholder, scanned) =
                    crate::lexer::specification_lexer::brace_opens_placeholder(&source[i..]);
                if placeholder {
                    i = skip_placeholder(source, i);
                    continue;
                }
                let after = source[i + 1..].trim_start_matches(' ');
                if !after.starts_with("\\\"") {
                    open.push(found.len());
                    found.push((i, None));
                }
                let _ = scanned;
                i += 1;
                continue;
            }
            b'}' => {
                if let Some(index) = open.pop() {
                    found[index].1 = Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    found
}

/// The byte offset just past the placeholder that opens at `open` (a `{`),
/// skipping strings nested inside it.
pub fn skip_placeholder(source: &str, open: usize) -> usize {
    let bytes = source.as_bytes();
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return i + 1;
                }
            }
            b'"' => {
                // A nested string literal: skip to its closing quote.
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' && bytes[i] != b'\n' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    } else if bytes[i] == b'{' {
                        i = skip_placeholder(source, i);
                        continue;
                    }
                    i += 1;
                }
            }
            b'\n' => return i,
            _ => {}
        }
        i += 1;
    }
    i
}

/// Whether a placeholder value is a name or a field path (`name`,
/// `user.name`, `a.b.c`), the only values a placeholder may hold
/// (decision 2.5).
pub fn is_name_or_field_path(expr: &Expression) -> bool {
    match expr {
        Expression::Variable(_) => true,
        // `{error.message}` / `{error.code}` in an `onError` handler
        // (decisions ERR-04, ERR-05).
        Expression::ErrorVariable { .. } => true,
        Expression::PropertyAccess { object, .. } => is_name_or_field_path(object),
        _ => false,
    }
}

impl TokenParser {
    /// A name being declared (decisions 2.6, 2.7, 2.12): it starts with a
    /// letter and is not a reserved word. A class member may be named with
    /// a keyword except the value and operator words.
    pub(super) fn check_declared_name(
        &mut self,
        name: &str,
        location: &SourceLocation,
        role: NameRole,
    ) -> Result<(), CompilerError> {
        if is_plugin_generated(location) {
            return Ok(());
        }
        let (rule, error) = if name.starts_with('_') {
            (
                "underscore-name",
                old_form_error(
                    "SYN001",
                    format!("`{name}` is not a valid name: a name starts with a letter"),
                    "integer count = 3",
                    location.clone(),
                ),
            )
        } else if is_reserved_name(name, role) {
            let what = if role == NameRole::Member {
                "a member name"
            } else {
                "a name"
            };
            (
                "reserved-name",
                old_form_error(
                    "SYN009",
                    format!("`{name}` is reserved and cannot be used as {what}"),
                    "Choose another name, e.g. `integer total = 0`",
                    location.clone(),
                ),
            )
        } else {
            return Ok(());
        };
        // The parse goes on: the name is still a name, so the rest of the
        // file is checked too.
        if let Err(error) = self.old_form(
            rule,
            location.clone(),
            SiteKind::Rename {
                old: name.to_string(),
                role,
                scope: None,
            },
            error,
        ) {
            self.errors.push(error);
        }
        Ok(())
    }

    /// `math.pi()` (decision STD-01): the math constants are values.
    /// `location` is the `.` before the name.
    pub(super) fn check_math_constant_call(
        &mut self,
        name: &str,
        location: &SourceLocation,
    ) -> Result<(), CompilerError> {
        // The call still reads the constant, so the parse goes on.
        if let Err(error) = self.old_form(
            "math-constant",
            location.clone(),
            SiteKind::Replace {
                old: format!(".{name}()"),
                new: format!(".{name}"),
            },
            old_form_error(
                "SYN002",
                format!("`math.{name}` is a value: write `math.{name}`, without `()`"),
                "number area = math.pi * r * r",
                location.clone(),
            ),
        ) {
            self.errors.push(error);
        }
        Ok(())
    }

    /// One tab per level (decision 1.11): a line the lexer found indented
    /// deeper than one tab past its block's header is `SYN003`, unless it is
    /// inside a plugin block's body (the plugin's text) or in code a plugin
    /// generated.
    pub(super) fn check_over_indents(&mut self) {
        if self.lenient_section_order {
            return;
        }
        let sites = std::mem::take(&mut self.over_indents);
        for site in sites {
            let location = &site.location;
            if is_plugin_generated(location) {
                continue;
            }
            if let Some(at) = location.byte_start {
                if self
                    .raw_spans
                    .iter()
                    .any(|(start, end)| at >= *start && at < *end)
                {
                    continue;
                }
            }
            let remove = site.found - site.expected;
            let error = old_form_error(
                "SYN003",
                format!(
                    "This line is {} tabs deep: a block is one tab deeper than the line that opens it ({} tab{})",
                    site.found,
                    site.expected,
                    if site.expected == 1 { "" } else { "s" }
                ),
                "if ready\n\tprint(\"go\")",
                location.clone(),
            );
            if let Err(error) = self.old_form(
                "indent",
                location.clone(),
                SiteKind::Reindent { remove },
                error,
            ) {
                self.errors.push(error);
            }
        }
    }

    /// A pairs literal key (decision 2.9). A keyword spelled as a bare key
    /// (`{ type: 1, error: "x" }`) is read here and returned, since it is not
    /// an expression; every other key is left to the caller (`None`). A
    /// quoted key that is a valid name, and a number or boolean key, are
    /// old forms.
    pub(super) fn check_pairs_key(&mut self) -> Result<Option<String>, CompilerError> {
        let next_is_colon = self
            .tokens
            .get(self.cursor + 1)
            .is_some_and(|t| t.kind == TokenKind::Colon);
        if !next_is_colon {
            return Ok(None);
        }
        let token = self.current().clone();
        match &token.kind {
            TokenKind::StringLiteral(text) if is_valid_key_name(text) => {
                let old = format!("\"{text}\"");
                let error = old_form_error(
                    "SYN002",
                    format!("`{old}` is a valid name: write the key without quotes, `{text}:`"),
                    "pairs<string, integer> limits = { daily: 100, \"per-user\": 5 }",
                    token.location.clone(),
                );
                if let Err(error) = self.old_form(
                    "pairs-key",
                    token.location.clone(),
                    SiteKind::Replace {
                        old,
                        new: text.clone(),
                    },
                    error,
                ) {
                    self.errors.push(error);
                }
                Ok(None)
            }
            TokenKind::IntegerLiteral(_)
            | TokenKind::UnsignedIntegerLiteral(_)
            | TokenKind::NumberLiteral(_)
            | TokenKind::True
            | TokenKind::False => {
                let error = old_form_error(
                    "SYN002",
                    format!(
                        "`{}` cannot be a pairs key: a key is a name, or quoted text when it is not a valid name",
                        token.text
                    ),
                    "pairs<string, string> names = { \"1\": \"one\" }",
                    token.location.clone(),
                );
                if let Err(error) = self.old_form(
                    "pairs-key",
                    token.location.clone(),
                    SiteKind::Todo {
                        message: format!(
                            "a pairs key is text now: `{}` changes the pairs' key type; rewrite it by hand",
                            token.text
                        ),
                    },
                    error,
                ) {
                    self.errors.push(error);
                }
                Ok(None)
            }
            TokenKind::Identifier(name)
                if !is_valid_key_name(name) && !is_plugin_generated(&token.location) =>
            {
                Err(CompilerError::syntax_error_with_code(
                    format!(
                        "`{name}` is not a valid pairs key: a bare key is a name (a letter, then letters, digits and `_`); quote any other key"
                    ),
                    Some(format!("pairs<string, integer> p = {{ \"{name}\": 1 }}")),
                    Some(token.location.clone()),
                    "SYN002",
                ))
            }
            TokenKind::Identifier(_) => Ok(None),
            _ if is_valid_key_name(&token.text) => {
                // A keyword as a bare key (`type:`, `error:`, `class:`).
                self.bump();
                Ok(Some(token.text.clone()))
            }
            _ => Ok(None),
        }
    }

    /// Report an old form, or record it under `cln migrate`.
    pub(super) fn old_form(
        &self,
        rule: &'static str,
        location: SourceLocation,
        kind: SiteKind,
        error: CompilerError,
    ) -> Result<(), CompilerError> {
        if collector::active() {
            collector::record(rule, location, kind);
            Ok(())
        } else if crate::migrate::rules::enforced(rule) {
            Err(error)
        } else {
            Ok(())
        }
    }

    /// A bare `list`, `pairs` or `matrix` type (decision TYP-09): the type
    /// arguments are written, `list<any>`.
    pub(super) fn check_bare_generic(
        &self,
        type_token: &crate::lexer::specification_token::Token,
        written: &str,
    ) -> Result<(), CompilerError> {
        let name = type_token.text.as_str();
        self.old_form(
            "type-arguments",
            type_token.location.clone(),
            SiteKind::Replace {
                old: name.to_string(),
                new: written.to_string(),
            },
            old_form_error(
                "SYN002",
                format!("`{name}` needs its type arguments: write `{written}`"),
                "list<any> items = []",
                type_token.location.clone(),
            ),
        )
    }

    /// `any?` or `void?` (decision TYP-10): `any` already holds none and
    /// `void` has no value, so the `?` means nothing.
    pub(super) fn check_optional_any(
        &self,
        type_name: &str,
        question: &SourceLocation,
    ) -> Result<(), CompilerError> {
        let why = if type_name == "void" {
            "`void` has no value"
        } else {
            "`any` already holds none"
        };
        self.old_form(
            "optional-any",
            question.clone(),
            SiteKind::Replace {
                old: "?".to_string(),
                new: String::new(),
            },
            old_form_error(
                "SYN002",
                format!("`{type_name}?` is not a type: {why}; write `{type_name}`"),
                "any value = none",
                question.clone(),
            ),
        )
    }

    /// `null` (decision 1.6): the token is the `none` keyword spelled `null`.
    pub(super) fn check_null_spelling(
        &self,
        token_text: &str,
        location: &SourceLocation,
    ) -> Result<(), CompilerError> {
        if token_text != "null" {
            return Ok(());
        }
        self.old_form(
            "none-word",
            location.clone(),
            SiteKind::Replace {
                old: "null".to_string(),
                new: "none".to_string(),
            },
            old_form_error(
                "SYN002",
                "`null` is not a Clean word: write `none`".to_string(),
                "if value is none\n\tprint(\"missing\")",
                location.clone(),
            ),
        )
    }

    /// `x == none` / `x != none` (decision 1.3): absence is tested with
    /// `is none` / `isnt none`.
    pub(super) fn check_none_comparison(
        &self,
        left: &Expression,
        right: &Expression,
        equal: bool,
        operator: &SourceLocation,
    ) -> Result<(), CompilerError> {
        let is_none = |e: &Expression| matches!(e, Expression::Literal(Value::None));
        if !is_none(left) && !is_none(right) {
            return Ok(());
        }
        let (old, new) = if equal { ("==", "is") } else { ("!=", "isnt") };
        let message = format!("Test absence with `{new} none`, not `{old} none`");
        let error = old_form_error(
            "SEM004",
            message,
            "if value is none\n\tprint(\"missing\")",
            operator.clone(),
        );
        let kind = if is_none(left) && !is_none(right) {
            SiteKind::Todo {
                message: format!("`none {old} x`: write `x {new} none`"),
            }
        } else {
            // `== none` / `!= null` as written, so the rewrite finds the
            // pair even where a plugin moved the line.
            let written = operator.byte_start.and_then(|at| {
                let rest = self.source_content.get(at + old.len()..)?;
                let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
                let word = &rest[spaces..];
                ["none", "null"]
                    .iter()
                    .find(|w| {
                        word.starts_with(**w)
                            && !word[w.len()..]
                                .starts_with(|c: char| c.is_alphanumeric() || c == '_')
                    })
                    .map(|w| self.source_content[at..at + old.len() + spaces + w.len()].to_string())
            });
            match written {
                Some(written) => SiteKind::Replace {
                    old: written,
                    new: format!("{new} none"),
                },
                None => SiteKind::Replace {
                    old: old.to_string(),
                    new: new.to_string(),
                },
            }
        };
        self.old_form("none-compare", operator.clone(), kind, error)
    }

    /// `printl(x)` / `println(x)` (decision 2.3): `print(x)` always ends the
    /// line. `name` is the called name, `location` its first character.
    pub(super) fn check_print_alias(
        &self,
        name: &str,
        argument_count: usize,
        location: &SourceLocation,
    ) -> Result<(), CompilerError> {
        if name != "printl" && name != "println" {
            return Ok(());
        }
        let kind = if argument_count == 0 {
            SiteKind::Replace {
                old: format!("{name}()"),
                new: "print(\"\")".to_string(),
            }
        } else {
            SiteKind::Replace {
                old: name.to_string(),
                new: "print".to_string(),
            }
        };
        self.old_form(
            "print-one",
            location.clone(),
            kind,
            old_form_error(
                "FUNC001",
                format!("`{name}` was removed: write `print(x)`, which always ends the line"),
                "print(\"Hello\")",
                location.clone(),
            ),
        )
    }

    /// The `{` characters a string literal token holds as text
    /// (decision 1.8). `location` is the token's, at the opening quote.
    pub(super) fn check_literal_braces(
        &self,
        location: &SourceLocation,
    ) -> Result<(), CompilerError> {
        let Some(quote) = location.byte_start else {
            return Ok(());
        };
        if self.source_content.as_bytes().get(quote) != Some(&b'"') {
            return Ok(());
        }
        let braces = literal_braces(&self.source_content, quote);
        let Some(&(first, _)) = braces.first() else {
            return Ok(());
        };
        let at = |offset: usize| {
            let text = &self.source_content[quote..offset];
            shifted(location, text.chars().count(), text.len())
        };
        let error = old_form_error(
            "SYN011",
            "A `{` in text opens a placeholder: write `\\{` (and `\\}`) for a brace".to_string(),
            "print(\"a set: \\{1, 2\\}\")",
            at(first),
        );
        if !collector::active() {
            return if crate::migrate::rules::enforced("literal-brace") {
                Err(error)
            } else {
                Ok(())
            };
        }
        // One edit per string: the whole literal, so the rewrite finds it
        // even where a plugin moved the line.
        let end = crate::migrate::scan::string_end(&self.source_content, quote);
        let old = self.source_content[quote..end].to_string();
        let mut new = old.clone();
        let mut positions: Vec<usize> = braces
            .iter()
            .flat_map(|(open, close)| std::iter::once(*open).chain(*close))
            .map(|offset| offset - quote)
            .collect();
        positions.sort_unstable_by(|a, b| b.cmp(a));
        for at in positions {
            new.insert(at, '\\');
        }
        self.old_form(
            "literal-brace",
            location.clone(),
            SiteKind::Replace { old, new },
            error,
        )
    }

    /// A placeholder holding more than a name or field path
    /// (decision 2.5). Under `cln migrate` the value is returned wrapped in
    /// a `toString()` call whose location links it to the typechecker's
    /// report of its type; the text is the same.
    pub(super) fn check_placeholder(
        &self,
        value: Expression,
        location: &SourceLocation,
    ) -> Result<Expression, CompilerError> {
        if is_name_or_field_path(&value) {
            return Ok(value);
        }
        let error = old_form_error(
            "SYN011",
            "A placeholder holds a name or a field path: put the value in a variable first"
                .to_string(),
            "integer count = items.length()\nprint(\"{count} items\")",
            location.clone(),
        );
        if !collector::active() {
            return if crate::migrate::rules::enforced("placeholder-name") {
                Err(error)
            } else {
                Ok(value)
            };
        }
        let id = collector::next_id();
        collector::record(
            "placeholder-name",
            location.clone(),
            SiteKind::Placeholder { id },
        );
        Ok(Expression::MethodCall {
            object: Box::new(value),
            method: "toString".to_string(),
            arguments: Vec::new(),
            location: SourceLocation {
                line: id,
                column: 0,
                file: MIGRATE_PLACEHOLDER_FILE.to_string(),
                byte_start: None,
                byte_end: None,
            },
        })
    }

    /// `print(a, b)` (decision 2.3): one value, so the values become one
    /// text with placeholders. `spans` are each argument's byte range
    /// (start of its first token, start of the token after it).
    pub(super) fn check_print_arguments(
        &self,
        arguments: &[Expression],
        spans: &[(Option<usize>, Option<usize>)],
        open_paren: &SourceLocation,
        close_paren: &SourceLocation,
    ) -> Result<(), CompilerError> {
        let error = old_form_error(
            "SYN002",
            "`print` takes one value: join the values in one text, e.g. `print(\"{a}{b}\")`"
                .to_string(),
            "print(\"{name}: {count}\")",
            open_paren.clone(),
        );
        if !collector::active() {
            return if crate::migrate::rules::enforced("print-one") {
                Err(error)
            } else {
                Ok(())
            };
        }
        let source = &self.source_content;
        let mut text = String::new();
        let mut todo = None;
        for (argument, span) in arguments.iter().zip(spans) {
            let slice = match span {
                (Some(start), Some(end)) if start <= end && *end <= source.len() => {
                    source[*start..*end].trim_end()
                }
                _ => {
                    todo = Some("the arguments could not be read back from the source");
                    break;
                }
            };
            match argument {
                Expression::Literal(Value::String(_)) | Expression::StringInterpolation(_)
                    if slice.len() >= 2 && slice.starts_with('"') && slice.ends_with('"') =>
                {
                    text.push_str(&slice[1..slice.len() - 1]);
                }
                value if is_name_or_field_path(value) => {
                    text.push('{');
                    text.push_str(slice);
                    text.push('}');
                }
                _ => {
                    todo = Some(
                        "join the values in one text: put each value that is not a name in a \
                         variable first, then `print(\"{a}{b}\")`",
                    );
                    break;
                }
            }
        }
        let (Some(open), Some(close)) = (open_paren.byte_start, close_paren.byte_start) else {
            todo = todo.or(Some("the arguments could not be read back from the source"));
            return self.old_form(
                "print-one",
                open_paren.clone(),
                SiteKind::Todo {
                    message: todo.unwrap_or_default().to_string(),
                },
                error,
            );
        };
        let kind = match todo {
            Some(message) => SiteKind::Todo {
                message: message.to_string(),
            },
            None => SiteKind::Replace {
                old: source[open..=close].to_string(),
                new: format!("(\"{text}\")"),
            },
        };
        self.old_form("print-one", open_paren.clone(), kind, error)
    }
}

/// Phase 4C (functions and classes) old forms the parser finds.
impl TokenParser {
    /// `require c` / `ensure c` (decision 2.8 of batch 2): the conditions
    /// live in `before:` / `after:` blocks at the top of the function.
    pub(super) fn check_contract_line(
        &mut self,
        location: &SourceLocation,
        keyword: &str,
        block: &str,
    ) -> Result<(), CompilerError> {
        let error = old_form_error(
            "SYN002",
            format!(
                "`{keyword}` was removed: write the condition in {} `{block}:` block at the top of the function",
                if block == "after" { "an" } else { "a" }
            ),
            &format!("{block}:\n\tamount > 0"),
            location.clone(),
        );
        if let Err(error) = self.old_form(
            "contract-blocks",
            location.clone(),
            SiteKind::ContractLine {
                keyword: keyword.to_string(),
                block: block.to_string(),
            },
            error,
        ) {
            self.errors.push(error);
        }
        Ok(())
    }

    /// The `handler` type (decision 2.6 of batch 2): functions are not
    /// values, in user code and in code a plugin generates alike.
    pub(super) fn check_handler_type(&mut self, location: &SourceLocation) {
        let error = old_form_error(
            "SYN002",
            "The `handler` type was removed: functions are not values; call the function by name"
                .to_string(),
            "onSave()",
            location.clone(),
        );
        if let Err(error) = self.old_form(
            "handler-type",
            location.clone(),
            SiteKind::Todo {
                message: "functions are not values: call the function by name where it is needed instead of storing it in a `handler`".to_string(),
            },
            error,
        ) {
            self.errors.push(error);
        }
    }

    /// `intent "..."` (AI-07): a function states its purpose with
    /// `description "..."`, the first line of its body. `first_line` is true
    /// when the intent is that line and the body has no description.
    pub(super) fn check_intent(&mut self, location: &SourceLocation, first_line: bool) {
        let error = old_form_error(
            "SYN002",
            "`intent` was removed: state the function's purpose with `description \"...\"` as the first line of its body".to_string(),
            "description \"Adds two numbers\"",
            location.clone(),
        );
        let kind = if first_line {
            SiteKind::Replace {
                old: "intent".to_string(),
                new: "description".to_string(),
            }
        } else {
            SiteKind::Todo {
                message: "`intent` was removed: put its text in the function's `description \"...\"` (the first line of the body) and delete this line".to_string(),
            }
        };
        if let Err(error) = self.old_form("intent", location.clone(), kind, error) {
            self.errors.push(error);
        }
    }

    /// A header line (`description`, or `spec` in a function body) after the
    /// code or out of the header order `description`, `spec`, `before:`,
    /// `after:` (FUN-06, AI-08): CLASS005.
    pub(super) fn check_header_line_place(&mut self, location: &SourceLocation, line: &str) {
        let message = if line == "description" {
            "`description` must come first in the function header, before `spec`, `before:`, `after:` and the code".to_string()
        } else {
            format!(
                "`{}` must come before the function's code, in the header order `description`, `spec`, `before:`, `after:`",
                line
            )
        };
        let error = old_form_error(
            "CLASS005",
            message.clone(),
            "integer divide(integer a, integer b)\n\tdescription \"Divides a by b\"\n\tspec \"docs/divide.md\"\n\tbefore:\n\t\tb != 0\n\treturn a / b",
            location.clone(),
        );
        if let Err(error) = self.old_form(
            "header-order",
            location.clone(),
            SiteKind::Todo { message },
            error,
        ) {
            self.errors.push(error);
        }
    }

    /// `spec` outside a function header, or with an absolute path (AI-01,
    /// AI-02).
    pub(super) fn check_spec_line(
        &mut self,
        location: &SourceLocation,
        path: &str,
        in_header: bool,
    ) {
        // SYN102 (decision 1.10, AI-01): an absolute path.
        let (code, message) = if !in_header {
            ("SYN002", "`spec` links a function to its document: write it in the function's header, the first lines of its body".to_string())
        } else if path.starts_with('/') {
            (
                "SYN102",
                format!(
                    "spec path `{}` is absolute: write this path from the project root",
                    path
                ),
            )
        } else {
            return;
        };
        let error = old_form_error(
            code,
            message.clone(),
            "spec \"docs/specs/pricing.md\"",
            location.clone(),
        );
        if let Err(error) = self.old_form(
            "spec-place",
            location.clone(),
            SiteKind::Todo {
                message: message.to_string(),
            },
            error,
        ) {
            self.errors.push(error);
        }
    }

    /// `constant:` inside a function (decision 3.1): constants live in the
    /// top-level `constant:` section; inside a function a variable does it.
    pub(super) fn check_local_constant(&mut self, location: &SourceLocation) {
        let error = old_form_error(
            "SYN002",
            "A `constant:` block inside a function was removed: declare the values at the top level in `constant:`, or as variables here".to_string(),
            "constant:\n\tinteger MAX_ITEMS = 50",
            location.clone(),
        );
        if let Err(error) =
            self.old_form("local-constant", location.clone(), SiteKind::Unwrap, error)
        {
            self.errors.push(error);
        }
    }

    /// ASY-09 (batch 3): `start` and `background` go before a function
    /// call; anything else would run in place and mislead.
    pub(super) fn check_started_call(
        &mut self,
        expression: &Expression,
        keyword: &str,
        location: &SourceLocation,
    ) {
        let call = matches!(
            expression,
            Expression::Call(..)
                | Expression::MethodCall { .. }
                | Expression::StaticMethodCall { .. }
                | Expression::NamespaceCall { .. }
        ) || matches!(expression, Expression::OnErrorBlock { expression, .. } | Expression::OnError { expression, .. }
            if matches!(expression.as_ref(), Expression::Call(..)
                | Expression::MethodCall { .. }
                | Expression::StaticMethodCall { .. }
                | Expression::NamespaceCall { .. }));
        if call {
            return;
        }
        self.errors.push(old_form_error(
            "SYN002",
            format!(
                "`{}` goes before a function call: only a call can run in the background or later",
                keyword
            ),
            "later integer total = start count()\nbackground save(order)",
            location.clone(),
        ));
    }

    /// `start f()` that is not the value of a `later` declaration (ASY-08):
    /// the call runs right away, so `start` says nothing.
    pub(super) fn check_start_outside_later(&mut self, location: &SourceLocation) {
        let error = old_form_error(
            "SYN002",
            "`start` only gives a `later` its value: write `later T x = start f()`, or call `f()` directly".to_string(),
            "later integer total = start count()",
            location.clone(),
        );
        if let Err(error) = self.old_form(
            "start-later",
            location.clone(),
            SiteKind::Replace {
                old: "start ".to_string(),
                new: String::new(),
            },
            error,
        ) {
            self.errors.push(error);
        }
    }

    /// `later x = f()` without `start` (ASY-07). `value` is where the value
    /// starts.
    pub(super) fn check_later_start(
        &mut self,
        name: &str,
        name_location: &SourceLocation,
        value: &SourceLocation,
    ) {
        let error = old_form_error(
            "SYN002",
            "A `later` value is a started call: write `later T x = start f()`".to_string(),
            "later integer total = start count()",
            value.clone(),
        );
        if let Err(error) = self.old_form(
            "later-typed",
            name_location.clone(),
            SiteKind::Replace {
                old: format!("{name} = "),
                new: format!("{name} = start "),
            },
            error,
        ) {
            self.errors.push(error);
        }
    }

    /// `later x = ...` without the type (ASY-01). Under `cln migrate` the
    /// type checker records the rewrite, since it knows the type.
    pub(super) fn check_later_type(&mut self, location: &SourceLocation) {
        if collector::active() || !crate::migrate::rules::enforced("later-typed") {
            return;
        }
        self.errors.push(old_form_error(
            "SYN002",
            "A `later` declaration names its type: write `later T x = start f()`".to_string(),
            "later integer total = start count()",
            location.clone(),
        ));
    }

    /// The endpoint-test form (TST-07): it was parsed but never ran.
    pub(super) fn check_endpoint_test(&mut self, location: &SourceLocation) {
        let message = "Endpoint tests were removed: they never ran. Test the handler's logic in a body test, or delete this test";
        let error = old_form_error(
            "SYN002",
            message.to_string(),
            "\"adds\":\n\tassert add(2, 3) == 5",
            location.clone(),
        );
        if let Err(error) = self.old_form(
            "endpoint-test",
            location.clone(),
            SiteKind::Todo {
                message: message.to_string(),
            },
            error,
        ) {
            self.errors.push(error);
        }
    }

    // A body-less `constructor(...)` (decision 2.10 of batch 2) is reported
    // by the HIR builder, which knows the class's fields.

    /// `void f() background` (decision 2.7 of batch 2): there is no
    /// background mark on a function.
    pub(super) fn reject_background_mark(&self, location: &SourceLocation) -> CompilerError {
        old_form_error(
            "SYN002",
            "A function cannot be marked `background`: write `background f()` where you call it"
                .to_string(),
            "background syncCache()",
            location.clone(),
        )
    }
}

/// Convergence slice L2: forms the language removed (FUN-05, FUN-07,
/// CLS-07, CLS-08, FS-11, STA-02, ERR-11).
impl TokenParser {
    /// A function or method without a return type (FUN-05, CLS-08): every
    /// function names its return type, `void` included. `location` is the
    /// function's name.
    pub(super) fn check_return_type_written(&mut self, location: &SourceLocation, name: &str) {
        let error = old_form_error(
            "SYN002",
            format!("Function `{name}` has no return type: write `void {name}(...)` when it returns nothing"),
            "void greet(string name)\n\tprint(\"Hello, {name}\")",
            location.clone(),
        );
        if let Err(error) = self.old_form(
            "return-type",
            location.clone(),
            SiteKind::Insert {
                text: "void ".to_string(),
            },
            error,
        ) {
            self.errors.push(error);
        }
    }

    /// An `input` block or `input` line in a function body (FUN-07):
    /// parameters and their defaults are written only in the signature.
    pub(super) fn check_input_block(&mut self, location: &SourceLocation) {
        let message = "`input` blocks were removed: write every parameter, with its default, in the function's signature";
        let error = old_form_error(
            "SYN002",
            message.to_string(),
            "integer area(integer width = 10, integer height = 5)",
            location.clone(),
        );
        if let Err(error) = self.old_form(
            "input-block",
            location.clone(),
            SiteKind::Todo {
                message: format!("{message}, then delete the `input` lines"),
            },
            error,
        ) {
            self.errors.push(error);
        }
    }

    /// A body under a method signature in a `can:` block (CLS-07): a
    /// capability lists signatures only.
    pub(super) fn check_capability_body(&mut self, location: &SourceLocation, method: &str) {
        let message = format!(
            "A capability lists signatures only: `{method}` has a body; write the body in each class that claims the capability (or in a parent class or a function)"
        );
        let error = old_form_error(
            "SEM014",
            message.clone(),
            "can Describe:\n\tstring describe()",
            location.clone(),
        );
        if let Err(error) = self.old_form(
            "capability-body",
            location.clone(),
            SiteKind::Todo { message },
            error,
        ) {
            self.errors.push(error);
        }
    }

    /// A `build:` block (FS-11, decision 01 of 2026-12-10): `stripChecks`
    /// is a setting of the package manifest. Reported at the `build`
    /// keyword before the block is read, so a bad setting inside it does
    /// not hide the removal.
    pub(super) fn reject_build_block(&mut self, location: &SourceLocation) {
        if collector::active() || !crate::migrate::rules::enforced("build-block") {
            return;
        }
        self.errors.push(old_form_error(
            "SYN002",
            "The `build:` block was removed: write `stripChecks: true` in the package manifest (`main.cln` starting with `package:`), or build with `cln compile --release`".to_string(),
            "package: MyApp\n\tstripChecks: true",
            location.clone(),
        ));
    }

    /// Under `cln migrate`, the rewrite of a `build:` block: deleted when it
    /// sets `stripChecks = false` (the default), a to-do when `true`.
    /// `lines` are the locations of the block's setting lines.
    pub(super) fn migrate_build_block(
        &mut self,
        location: &SourceLocation,
        lines: &[SourceLocation],
        strip_checks: bool,
    ) {
        if !collector::active() {
            return;
        }
        if strip_checks {
            collector::record(
                "build-block",
                location.clone(),
                SiteKind::Todo {
                    message: "the `build:` block was removed: put `stripChecks: true` in the package manifest (`main.cln` starting with `package:`) or build with `cln compile --release`, then delete the block".to_string(),
                },
            );
            return;
        }
        let last_line = lines.iter().map(|l| l.line).max().unwrap_or(location.line);
        collector::record(
            "build-block",
            location.clone(),
            SiteKind::DeleteBlock { last_line },
        );
    }

    /// A `screen Name:` block (STA-02): a file has one `state:`; a screen
    /// becomes a file of its own.
    pub(super) fn check_screen_block(&mut self, location: &SourceLocation, name: &str) {
        let message = format!(
            "`screen` blocks were removed: move screen `{name}` to a file of its own, with its `state:`, `watch` and `functions:` at the top level"
        );
        let error = old_form_error(
            "SYN002",
            message.clone(),
            "// app/screens/home.cln\nstate:\n\tinteger count = 0",
            location.clone(),
        );
        if let Err(error) = self.old_form(
            "screen-block",
            location.clone(),
            SiteKind::Todo { message },
            error,
        ) {
            self.errors.push(error);
        }
    }
}

/// Whether `statement` holds a block expression (`User.findOrFail:` and its
/// sub-blocks, a plugin block): `onError:` on the line after its block
/// handles it (ERR-11).
fn is_block_expression(statement: &crate::ast::Statement) -> bool {
    use crate::ast::Statement;
    let block = |e: &Expression| matches!(e, Expression::OrmQuery { .. });
    match statement {
        Statement::VariableDecl {
            initializer: Some(value),
            ..
        } => block(value),
        Statement::Assignment { value, .. } => block(value),
        Statement::Return {
            value: Some(value), ..
        } => block(value),
        Statement::Expression { expr, .. } => block(expr),
        Statement::FrameworkBlock { .. } => true,
        _ => false,
    }
}

impl TokenParser {
    /// A stand-alone `onError:` (ERR-11). Right after a block expression it
    /// handles that expression: an `ErrorRegionStart` goes before it so the
    /// region holds it alone. Anywhere else it is the removed region form:
    /// one single-line statement before it gets ` onError:` at its end,
    /// other cases are a to-do.
    pub(super) fn check_error_region(
        &mut self,
        statements: &mut Vec<crate::ast::Statement>,
        spans: &mut Vec<(usize, usize)>,
        body: &[crate::ast::Statement],
        location: &SourceLocation,
    ) {
        use crate::ast::Statement;
        if let Some(last) = statements.last() {
            if is_block_expression(last) {
                let at = statements.len() - 1;
                let marker = Statement::ErrorRegionStart {
                    location: last.location().cloned(),
                };
                let span = spans[at];
                statements.insert(at, marker);
                spans.insert(at, span);
                return;
            }
        }
        let from = statements
            .iter()
            .rposition(|s| {
                matches!(
                    s,
                    Statement::StandaloneErrorHandler { .. } | Statement::ErrorRegionStart { .. }
                )
            })
            .map_or(0, |i| i + 1);
        let covered = &statements[from..];
        let ends_flow = matches!(
            body.last(),
            Some(
                Statement::Return { .. }
                    | Statement::Break { .. }
                    | Statement::Continue { .. }
                    | Statement::Error { .. }
            )
        );
        let joinable = covered.len() == 1
            && spans[from].0 == spans[from].1
            && match &covered[0] {
                Statement::Expression { .. } | Statement::Print { .. } => true,
                Statement::VariableDecl {
                    initializer: Some(_),
                    ..
                }
                | Statement::Assignment { .. }
                | Statement::Return { value: Some(_), .. } => ends_flow,
                _ => false,
            };
        let message = "A stand-alone `onError:` was removed: `onError` follows the one expression it handles, `total = loadTotal() onError:`";
        let kind = if joinable {
            SiteKind::JoinErrorRegion {
                statement_line: spans[from].0,
            }
        } else {
            SiteKind::Todo {
                message: "a stand-alone `onError:` was removed: give each statement that can fail its own `onError` (a used value's handler ends with `return`, `break`, `continue` or `error(...)`)".to_string(),
            }
        };
        let error = old_form_error(
            "SYN002",
            message.to_string(),
            "integer total = loadTotal() onError:\n\treturn 0",
            location.clone(),
        );
        if let Err(error) = self.old_form("error-region", location.clone(), kind, error) {
            self.errors.push(error);
        }
    }
}
