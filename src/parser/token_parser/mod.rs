//! Token-driven parser for Clean Language
//!
//! This parser consumes tokens directly from the lexer without source reconstruction,
//! following the architecture of rustc's parser (see rust-lang/rustc-dev-guide).
//!
//! Architecture:
//! - Maintains a cursor into the token stream
//! - Uses utility methods: bump(), check(), eat(), expect(), look_ahead()
//! - Recursive descent parsing
//! - Error recovery with diagnostic generation
//!
//! The implementation is split across submodules for maintainability:
//! - `declarations` — functions, classes, imports, parameters, types, blocks
//! - `statements`   — control flow, assignments, print, error, async stmts
//! - `expressions`  — full operator-precedence expression chain
//! - `blocks`       — framework blocks, tests, state, watch, plugins, external

mod blocks;
mod declarations;
mod expressions;
pub mod old_forms;
mod statements;

use crate::ast::{Class, Expression, Program, Type};
use crate::error::CompilerError;
use crate::lexer::specification_token::{Token, TokenKind, TokenStream};
use std::collections::{HashMap, HashSet};
use tracing::{debug, trace};

/// The place of each top-level section with a fixed place (decisions 1.11,
/// 2.1, 2.2): `libraries:` → `import:` → `source:` → `start:` →
/// `state:` / `constant:` → `can` → `class` → `functions:` → `watch` →
/// `tests:`. Other top-level blocks (plugin blocks, `build:`, `external:`,
/// `screen`, `validate`) have no fixed place.
///
/// Enforces the `program` production in `foundation/spec/grammar/grammar.ebnf` §6.
fn core_section_order(kind: &TokenKind, next: Option<&TokenKind>) -> Option<u8> {
    match kind {
        TokenKind::Identifier(name) if name == "libraries" && next == Some(&TokenKind::Colon) => {
            Some(0)
        }
        // The removed `plugins:` block (decision 2.2) stands where
        // `libraries:` does.
        TokenKind::Plugins => Some(0),
        TokenKind::Import => Some(1),
        TokenKind::Source => Some(2),
        TokenKind::Start => Some(3),
        // The top-level `constant:` section stands with `state:`, after
        // `start:` (decision 3.1).
        TokenKind::State | TokenKind::Constant => Some(4),
        TokenKind::Can => Some(5),
        TokenKind::Class => Some(6),
        TokenKind::Functions => Some(7),
        TokenKind::Watch => Some(8),
        TokenKind::Tests => Some(9),
        _ => None,
    }
}

/// Returns the human-readable name for a core section token.
fn core_section_name(kind: &TokenKind) -> &'static str {
    match kind {
        TokenKind::Identifier(_) => "libraries:",
        TokenKind::Plugins => "plugins:",
        TokenKind::Import => "import:",
        TokenKind::Source => "source:",
        TokenKind::Start => "start:",
        TokenKind::State => "state:",
        TokenKind::Constant => "constant:",
        TokenKind::Can => "can",
        TokenKind::Class => "class",
        TokenKind::Functions => "functions:",
        TokenKind::Watch => "watch",
        TokenKind::Tests => "tests:",
        _ => "unknown",
    }
}

/// The section order, as the SYN007 help writes it.
pub const SECTION_ORDER_HELP: &str = "Expected section order: libraries:, import:, source:, start:, state: and constant:, can, class, functions:, watch, tests:";

/// Token-driven parser for Clean Language
pub struct TokenParser {
    pub(super) tokens: Vec<Token>,
    pub(super) cursor: usize,
    pub(super) errors: Vec<CompilerError>,
    pub(super) paren_depth: usize, // Track parenthesis depth for multiline expression support
    pub(super) brace_depth: usize, // Track brace depth for multiline object literal support
    /// Plugin-defined keywords that don't require colons (e.g., "data" from frame.data)
    pub(super) plugin_keywords: HashSet<String>,
    /// Header attributes each plugin block accepts before its colon
    /// (`html var="card":`), from `[blocks.<name>].attributes`.
    pub(super) block_header_attributes: HashMap<String, Vec<String>>,
    /// Original source text for raw content extraction in framework blocks
    pub(super) source_content: String,
    /// When true, skip section ordering enforcement (used for plugin output parsing
    /// where generated sections may appear in any order)
    pub(super) lenient_section_order: bool,
    /// Synthetic classes generated from plugin sub-section blocks (e.g. `inputs:` → `Inputs`).
    /// Populated by `parse_class_body` and drained into `classes` after each `parse_class` call.
    pub(super) pending_synthetic_classes: Vec<Class>,
    /// True while the next declared name is a class member's (field or
    /// method): it may be a keyword (decision 2.12, batch 2).
    pub(super) member_names: bool,
    /// Lines the lexer found indented more than one tab deeper than their
    /// block's header (decision 1.11).
    pub(super) over_indents: Vec<crate::lexer::specification_token::OverIndent>,
    /// Byte ranges of plugin block bodies: their text is the plugin's, so
    /// the indentation rule does not look inside them.
    pub(super) raw_spans: Vec<(usize, usize)>,
    /// True while a `spec` / `intent` line of a function header is parsed
    /// (AI-02: `spec` is valid only there).
    pub(super) in_spec_header: bool,
    /// True while the header line being parsed is the body's first line
    /// and the body has no `description` (where `intent` becomes one).
    pub(super) header_first_line: bool,
    /// The function whose header is being parsed has a `description`.
    pub(super) header_has_description: bool,
}

impl TokenParser {
    pub fn new(token_stream: TokenStream) -> Self {
        Self {
            source_content: token_stream.source_content,
            over_indents: token_stream.over_indents,
            raw_spans: Vec::new(),
            tokens: Self::terminated(token_stream.tokens),
            cursor: 0,
            errors: Vec::new(),
            paren_depth: 0,
            brace_depth: 0,
            plugin_keywords: HashSet::new(),
            block_header_attributes: HashMap::new(),
            lenient_section_order: false,
            pending_synthetic_classes: Vec::new(),
            member_names: false,
            in_spec_header: false,
            header_first_line: false,
            header_has_description: false,
        }
    }

    /// Create a parser with plugin-defined keywords
    ///
    /// Plugin keywords are recognized as framework block starters even without
    /// a trailing colon. For example, with `plugin_keywords = ["data"]`:
    /// - `data User` is parsed as a framework block (plugin keyword)
    /// - `endpoints:` is parsed as a framework block (has colon)
    pub fn with_plugin_keywords(token_stream: TokenStream, plugin_keywords: Vec<String>) -> Self {
        Self {
            source_content: token_stream.source_content,
            over_indents: token_stream.over_indents,
            raw_spans: Vec::new(),
            tokens: Self::terminated(token_stream.tokens),
            cursor: 0,
            errors: Vec::new(),
            paren_depth: 0,
            brace_depth: 0,
            plugin_keywords: plugin_keywords.into_iter().collect(),
            block_header_attributes: HashMap::new(),
            lenient_section_order: false,
            pending_synthetic_classes: Vec::new(),
            member_names: false,
            in_spec_header: false,
            header_first_line: false,
            header_has_description: false,
        }
    }

    /// The cursor utilities index `tokens[len - 1]`, so the stream must never
    /// be empty. The lexer always ends a stream with `Eof`; an empty stream
    /// (for example a `TokenStream::default()`, or a stream already taken by a
    /// previous parse) gets one here.
    fn terminated(mut tokens: Vec<Token>) -> Vec<Token> {
        if !tokens.last().is_some_and(|t| t.kind == TokenKind::Eof) {
            let location = tokens
                .last()
                .map(|t| t.location.clone())
                .unwrap_or_default();
            tokens.push(Token::simple(TokenKind::Eof, location));
        }
        tokens
    }

    /// Set the header attributes each plugin block accepts before its colon.
    pub fn set_block_header_attributes(&mut self, attributes: HashMap<String, Vec<String>>) {
        self.block_header_attributes = attributes;
    }

    /// Enable lenient section ordering (for plugin output parsing).
    /// When enabled, the 5 core sections can appear in any order.
    pub fn set_lenient_section_order(&mut self, lenient: bool) {
        self.lenient_section_order = lenient;
    }

    /// Keywords that are also accepted as names: variables, parameters,
    /// named-argument labels, function and field names. They only have
    /// their keyword meaning at the start of their own construct (`state:`,
    /// `rules:`, `iterate ... step`), so `integer step = 1` declares a
    /// variable that can then be read and assigned like any other.
    /// This is the single list every name position uses.
    pub(super) fn is_contextual_name(kind: &TokenKind) -> bool {
        matches!(
            kind,
            TokenKind::Rules
                | TokenKind::Computed
                | TokenKind::State
                | TokenKind::Watch
                | TokenKind::Reset
                | TokenKind::Screen
                | TokenKind::Source
                | TokenKind::Build
                | TokenKind::Spec
                | TokenKind::Intent
                | TokenKind::Description
                | TokenKind::Input
                | TokenKind::Unit
                | TokenKind::Step
                | TokenKind::Test
                | TokenKind::Error
        )
    }

    /// The current token as a variable name: an identifier or a contextual
    /// keyword (see [`Self::is_contextual_name`]).
    pub(super) fn try_extract_var_name(&self) -> Option<String> {
        match self.current_kind() {
            TokenKind::Identifier(name) => Some(name.clone()),
            kind if Self::is_contextual_name(kind) => Some(self.current().text.clone()),
            _ => None,
        }
    }

    /// Whether the current token can be a member name after `.`
    /// (grammar.ebnf `member_name`): an identifier or any keyword, so
    /// `auth.tenant.require()`, `item.type` and `timer.start()` parse.
    pub(super) fn at_member_name(&self) -> bool {
        let text = self.current().text.as_str();
        let mut chars = text.chars();
        chars
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    /// The last line the parser has consumed (the end of a construct just
    /// parsed).
    pub(super) fn last_consumed_line(&self) -> usize {
        self.tokens
            .get(self.cursor.saturating_sub(1))
            .map(|t| t.location.line)
            .unwrap_or(0)
    }

    /// The line where the last consumed token that is not layout (a
    /// newline, indent or dedent) ends: where a block's own text ends. Layout tokens after
    /// a block can sit on the next declaration's line (after an `html:`
    /// block, the dedents are on the next function's header).
    pub(super) fn last_content_line(&self) -> usize {
        self.tokens[..self.cursor.min(self.tokens.len())]
            .iter()
            .rev()
            .find(|t| {
                !matches!(
                    t.kind,
                    TokenKind::Newline | TokenKind::Indent(_) | TokenKind::Dedent(_)
                )
            })
            // A multi-line token (a text block) ends lines below its start.
            .map_or(0, |t| t.location.line + t.text.matches('\n').count())
    }

    /// Whether the current token is a keyword that can name a class member
    /// (decision 2.12, batch 2): a word that is not a value or operator
    /// word.
    pub(super) fn at_keyword_member_name(&self) -> bool {
        !matches!(self.current_kind(), TokenKind::Identifier(_))
            && self.at_member_name()
            && !old_forms::VALUE_WORDS.contains(&self.current().text.as_str())
            && !matches!(
                self.current_kind(),
                // Words that only start or join a construct: a member may be
                // declared with them, but they are never read as a value.
                TokenKind::Return
                    | TokenKind::Else
                    | TokenKind::While
                    | TokenKind::Iterate
                    | TokenKind::Break
                    | TokenKind::Continue
                    | TokenKind::For
                    | TokenKind::This
                    | TokenKind::In
                    | TokenKind::To
                    | TokenKind::Import
                    | TokenKind::Functions
                    | TokenKind::Tests
                    | TokenKind::Class
                    | TokenKind::Constructor
                    | TokenKind::Later
                    | TokenKind::Background
                    | TokenKind::Public
                    | TokenKind::Constant
                    | TokenKind::Function
                    | TokenKind::Returns
            )
    }

    /// Consume a member name after `.` (see [`Self::at_member_name`]).
    pub(super) fn expect_member_name(
        &mut self,
    ) -> Result<crate::lexer::specification_token::Token, CompilerError> {
        if self.at_member_name() {
            return Ok(self.bump());
        }
        let token = self.current();
        Err(CompilerError::parse_error(
            format!("Expected a member name after '.', found {:?}", token.kind),
            Some(token.location.clone()),
            None,
        ))
    }

    /// Parse `source` as exactly one type annotation (grammar.ebnf `type`),
    /// with the same rules as a declaration in a source file: nullable `?`,
    /// sized numbers, generics and list behaviors. Anything after the type is
    /// an error.
    pub fn parse_type_annotation(&mut self) -> Result<Type, CompilerError> {
        self.skip_whitespace();
        let parsed = self.parse_type()?;
        self.skip_whitespace();
        if !self.is_at_end() {
            let token = self.current();
            return Err(CompilerError::parse_error(
                format!("Unexpected {:?} after the type", token.kind),
                Some(token.location.clone()),
                None,
            ));
        }
        Ok(parsed)
    }

    /// Parse a complete program. On failure the first error carries the
    /// remaining ones as `related_errors` (text only); callers that report
    /// diagnostics use [`TokenParser::parse_program_all`] to keep every error
    /// as its own diagnostic.
    pub fn parse_program(&mut self) -> Result<Program, CompilerError> {
        self.parse_program_all().map_err(Self::fold_errors)
    }

    /// A syntax error on a line that holds a stray character (`'`, `&`, a
    /// non-ASCII letter, ...: the characters only plugin blocks use) is that
    /// character's `SYN001` "Invalid character", not the `SYN002` "unexpected
    /// token" the rule that met it reported (semantics.md SYN001, #203).
    fn stray_character_error(&self, error: CompilerError) -> CompilerError {
        if error.code().as_deref() != Some("SYN002") {
            return error;
        }
        let Some(line) = error.location().map(|l| (l.line, l.file.clone())) else {
            return error;
        };
        let stray = self.tokens.iter().find(|t| {
            matches!(t.kind, TokenKind::RawChar(_))
                && t.location.line == line.0
                && t.location.file == line.1
        });
        match stray {
            Some(Token {
                kind: TokenKind::RawChar(c),
                location,
                ..
            }) => crate::lexer::specification_lexer::LexError::InvalidCharacter {
                char: *c,
                location: location.clone(),
            }
            .into(),
            _ => error,
        }
    }

    /// Fold collected parse errors into the first one, listing the rest as
    /// `related_errors`.
    fn fold_errors(errors: Vec<CompilerError>) -> CompilerError {
        let mut iter = errors.into_iter();
        let mut first_error = iter
            .next()
            .expect("a failed parse reports at least one error");
        let rest: Vec<CompilerError> = iter.collect();
        if !rest.is_empty() {
            match &mut first_error {
                CompilerError::Syntax { context }
                | CompilerError::Type { context }
                | CompilerError::Memory { context }
                | CompilerError::Codegen { context }
                | CompilerError::IO { context }
                | CompilerError::Runtime { context }
                | CompilerError::Validation { context }
                | CompilerError::Module { context } => {
                    for error in &rest {
                        context.related_errors.push(error.to_string());
                    }
                }
                // A PluginError carries no ErrorContext.
                CompilerError::PluginError { .. } => {}
            }
        }
        first_error
    }

    /// Parse a complete program, returning every error the parser collected
    /// (per-declaration recovery continues after an error) as its own
    /// diagnostic.
    pub fn parse_program_all(&mut self) -> Result<Program, Vec<CompilerError>> {
        self.skip_whitespace();

        let mut functions = Vec::new();
        let mut classes = Vec::new();
        let mut capabilities: Vec<crate::ast::Capability> = Vec::new();
        let mut tests = Vec::new();
        let mut imports = Vec::new();
        let mut seen_import = false;
        let mut plugins = Vec::new();
        let mut statements = Vec::new();
        let mut screen_blocks_vec: Vec<crate::ast::Statement> = Vec::new();
        let mut state: Option<crate::ast::StateBlock> = None;
        let mut watch_blocks: Vec<crate::ast::WatchBlock> = Vec::new();
        let mut externals: Vec<crate::ast::ExternalFunction> = Vec::new();
        let mut source_block: Option<crate::ast::Statement> = None;

        // Track section ordering for the 5 core sections:
        // import: → plugins: → start: → state: → class → functions:, in that
        // order when present (grammar.ebnf `program`).
        let mut last_core_section: u8 = 0;
        let mut last_core_name = "";
        let mut section_order_site: Option<crate::ast::SourceLocation> = None;

        // After a section fails to parse, the rest of it is skipped up to the
        // next top-level line instead of being reported token by token as
        // "Unexpected token at top level".
        let mut errors_seen = self.errors.len();
        while !self.is_at_end() {
            self.skip_whitespace();

            if self.is_at_end() {
                break;
            }
            if self.errors.len() > errors_seen {
                errors_seen = self.errors.len();
                if !self.at_top_level_line_start() {
                    self.skip_to_next_top_level_line();
                    continue;
                }
            }

            // Skip any Dedent tokens at top level (they mark the end of blocks)
            if matches!(self.current_kind(), TokenKind::Dedent(_)) {
                trace!(cursor = self.cursor, "Skipping dedent token at top level");
                self.bump();
                trace!(cursor = self.cursor, token = ?self.current_kind(), "After bump");
                continue;
            }

            // Enforce section ordering for the core sections (SYN007).
            // Skipped in lenient mode, used for plugin output parsing.
            if !self.lenient_section_order {
                let next = self.peek_kind().cloned();
                if let Some(current_order) = core_section_order(self.current_kind(), next.as_ref())
                {
                    if current_order < last_core_section {
                        let current_name = core_section_name(self.current_kind());
                        let last_name = last_core_name;
                        let location = self.current().location.clone();
                        if crate::migrate::collector::active() {
                            // Recorded once the whole file parsed: a file
                            // that does not parse (a page read without its
                            // libraries) has no reliable section list.
                            section_order_site.get_or_insert(location);
                        } else if let Err(error) = self.old_form(
                            "section-order",
                            location.clone(),
                            crate::migrate::collector::SiteKind::SectionOrder,
                            old_forms::old_form_error(
                                "SYN007",
                                // Decision 1.10 (FS-10): new wording.
                                format!("`{}` must come before `{}`", current_name, last_name),
                                SECTION_ORDER_HELP,
                                location,
                            ),
                        ) {
                            self.errors.push(error);
                        }
                    }
                    if current_order >= last_core_section {
                        last_core_section = current_order;
                        last_core_name = core_section_name(self.current_kind());
                    }
                }
            }

            // An apply block is a statement, not a top-level item (SYN002).
            if let Some(error) = self.top_level_apply_block_error() {
                self.errors.push(error);
                self.skip_rejected_declaration();
                continue;
            }

            // Parse top-level declarations
            match self.current_kind() {
                TokenKind::Function => {
                    // `function` is reserved but has no syntax (grammar.ebnf
                    // §1.2); functions are declared in a `functions:` block.
                    let error = self.unsupported_syntax_error(
                        "`function name(...)` declarations are not Clean Language syntax: \
                         declare functions in a `functions:` block"
                            .to_string(),
                        "functions:\n\tinteger name(integer n)\n\t\treturn n",
                    );
                    self.errors.push(error);
                    self.skip_rejected_declaration();
                }
                TokenKind::Class => match self.parse_class() {
                    Ok(class) => {
                        classes.push(class);
                        // Drain any synthetic classes created from plugin sub-section blocks
                        // (e.g. `inputs:` inside a class body generates a synthetic `Inputs` class)
                        classes.append(&mut self.pending_synthetic_classes);
                    }
                    Err(e) => {
                        self.errors.push(e);
                        self.skip_rejected_declaration();
                    }
                },
                TokenKind::Can => {
                    // Parse a top-level `can Name:` capability declaration.
                    // Grammar: foundation/spec/grammar/grammar.ebnf §6.4 and §6.4a.
                    debug!("Parsing can declaration");
                    match self.parse_can_declaration() {
                        Ok(cap) => {
                            debug!(capability_name = %cap.name, method_count = cap.methods.len(), "Parsed can declaration");
                            capabilities.push(cap);
                        }
                        Err(e) => self.errors.push(e),
                    }
                }
                TokenKind::Tests => {
                    debug!("Parsing tests: block");
                    match self.parse_tests_block() {
                        Ok(test_cases) => {
                            debug!(test_count = test_cases.len(), "Parsed tests block");
                            tests.extend(test_cases)
                        }
                        Err(e) => {
                            debug!(error = ?e, "Failed to parse tests block");
                            self.errors.push(e)
                        }
                    }
                }
                TokenKind::Import => {
                    // A file has at most one `import:` block (grammar.ebnf §6, `program`).
                    let duplicate = seen_import.then(|| {
                        self.unsupported_syntax_error(
                            "a file has at most one `import:` block".to_string(),
                            "list every import in the first `import:` block",
                        )
                    });
                    seen_import = true;
                    match self.parse_import() {
                        Ok(mut import_items) => match duplicate {
                            Some(error) => self.errors.push(error),
                            None => imports.append(&mut import_items),
                        },
                        Err(e) => self.errors.push(e),
                    }
                }
                TokenKind::Start => {
                    // Parse start() function (special case - no 'function' keyword)
                    match self.parse_start_function() {
                        Ok(func) => functions.push(func),
                        Err(e) => self.errors.push(e),
                    }
                }
                TokenKind::Functions => {
                    // Parse functions: block
                    debug!("Parsing functions: block");
                    match self.parse_functions_block() {
                        Ok(mut block_functions) => {
                            debug!(
                                function_count = block_functions.len(),
                                next_token = ?self.current_kind(),
                                "Parsed functions block"
                            );
                            functions.append(&mut block_functions)
                        }
                        Err(e) => self.errors.push(e),
                    }
                }
                TokenKind::Constant => {
                    // The file's `constant:` section (decision 3.1): named
                    // values fixed at build time, visible in the whole file.
                    let duplicate = statements
                        .iter()
                        .any(|s| matches!(s, crate::ast::Statement::ConstantApplyBlock { .. }))
                        .then(|| {
                            self.unsupported_syntax_error(
                                "a file has at most one `constant:` section".to_string(),
                                "declare every constant in the first `constant:` section",
                            )
                        });
                    match self.parse_constant_apply_block() {
                        Ok(section) => match duplicate {
                            Some(error) => self.errors.push(error),
                            None => statements.push(section),
                        },
                        Err(e) => self.errors.push(e),
                    }
                }
                TokenKind::State => {
                    // Parse state: block
                    debug!("Parsing state: block");
                    let duplicate = state.is_some().then(|| {
                        self.unsupported_syntax_error(
                            "a file has at most one `state:` block".to_string(),
                            "declare every state variable in the first `state:` block",
                        )
                    });
                    match self.parse_state_block() {
                        Ok(state_block) => {
                            debug!(
                                declaration_count = state_block.declarations.len(),
                                "Parsed state block"
                            );
                            match duplicate {
                                Some(error) => self.errors.push(error),
                                None => state = Some(state_block),
                            }
                        }
                        Err(e) => self.errors.push(e),
                    }
                }
                TokenKind::Watch => {
                    // Parse watch: block (state change observer)
                    debug!("Parsing watch: block");
                    match self.parse_watch_block() {
                        Ok(watch_block) => {
                            debug!(
                                target_count = watch_block.targets.len(),
                                "Parsed watch block"
                            );
                            watch_blocks.push(watch_block);
                        }
                        Err(e) => self.errors.push(e),
                    }
                }
                TokenKind::Screen => {
                    // Parse screen Name: block (UI screen with its own state scope)
                    debug!("Parsing screen: block");
                    let screen_location = self.current().location.clone();
                    // `screen:` without a name keeps its own error.
                    if !matches!(self.look_ahead(1).kind, TokenKind::Colon) {
                        let screen_name = self.look_ahead(1).text.clone();
                        self.check_screen_block(&screen_location, &screen_name);
                    }
                    match self.parse_screen_block() {
                        Ok(screen_stmt) => screen_blocks_vec.push(screen_stmt),
                        Err(e) => {
                            self.errors.push(e);
                            self.skip_rejected_declaration();
                        }
                    }
                }
                TokenKind::Build => {
                    // Parse build: block (compiler configuration)
                    debug!("Parsing build: block");
                    match self.parse_build_block() {
                        Ok(build_stmt) => statements.push(build_stmt),
                        Err(e) => self.errors.push(e),
                    }
                }
                TokenKind::Source => {
                    // Parse source: block (AI metadata)
                    debug!("Parsing source: block");
                    let duplicate = source_block.is_some().then(|| {
                        self.unsupported_syntax_error(
                            "a file has at most one `source:` block".to_string(),
                            "source:\n\tspec: \"specs/feature.spec.cln\"\n\tversion: \"1.0.0\"",
                        )
                    });
                    match self.parse_source_block() {
                        Ok(sb) => match duplicate {
                            Some(error) => self.errors.push(error),
                            None => source_block = Some(sb),
                        },
                        Err(e) => self.errors.push(e),
                    }
                }
                TokenKind::Plugins => {
                    // The `plugins:` block was removed (decision 2.2): the
                    // plugins a file uses are its one-line `libraries:`.
                    debug!("Parsing plugins: block");
                    let location = self.current().location.clone();
                    match self.parse_plugins_block() {
                        Ok(mut plugin_names) => {
                            let short: Vec<String> = plugin_names
                                .iter()
                                .map(|n| old_forms::library_short_name(n))
                                .collect();
                            if let Err(error) = self.old_form(
                                "libraries",
                                location.clone(),
                                crate::migrate::collector::SiteKind::Libraries {
                                    names: short.clone(),
                                },
                                old_forms::old_form_error(
                                    "SYN002",
                                    format!(
                                        "`plugins:` was removed: write `libraries: {}` as the first section",
                                        if short.is_empty() { "server".to_string() } else { short.join(", ") }
                                    ),
                                    "libraries: server, data",
                                    location,
                                ),
                            ) {
                                self.errors.push(error);
                            }
                            plugins.append(&mut plugin_names);
                        }
                        Err(e) => self.errors.push(e),
                    }
                }
                TokenKind::At => {
                    // `@attr` prefixes belong to the framework block that
                    // follows them (grammar.ebnf `framework_block`).
                    let attrs_start = self.cursor;
                    let attrs_location = self.current().location.clone();
                    match self.parse_framework_attributes() {
                        Ok(_) => {
                            if let Some(is_plugin_keyword) = self.at_framework_block_header() {
                                self.cursor = attrs_start;
                                match self.parse_framework_block_or_plugin(is_plugin_keyword) {
                                    Ok(stmt) => statements.push(stmt),
                                    Err(e) => self.errors.push(e),
                                }
                            } else {
                                self.errors.push(CompilerError::parse_error(
                                    "A framework attribute must be followed by a framework block"
                                        .to_string(),
                                    Some(attrs_location),
                                    Some("Put the block header (e.g. 'endpoints:') on the line after the '@attribute'".to_string()),
                                ));
                            }
                        }
                        Err(e) => {
                            self.errors.push(e);
                            self.bump();
                        }
                    }
                }
                TokenKind::Identifier(name)
                    if name == "libraries"
                        && matches!(self.peek_kind(), Some(&TokenKind::Colon)) =>
                {
                    match self.parse_libraries_line() {
                        Ok(mut names) => plugins.append(&mut names),
                        Err(e) => {
                            self.errors.push(e);
                            self.skip_rejected_declaration();
                        }
                    }
                }
                TokenKind::Identifier(name) => {
                    // Check for special top-level blocks first
                    // "external:" or "external \"module\":" is a WASM import block
                    if name == "external" {
                        debug!("Parsing external: block for WASM imports");
                        match self.parse_external_block() {
                            Ok(mut external_fns) => externals.append(&mut external_fns),
                            Err(e) => self.errors.push(e),
                        }
                        continue;
                    }

                    // "validate schemaName:" is a named validation schema declaration.
                    // Pattern: Identifier("validate") ~ Identifier(name) ~ Colon ~ NEWLINE ~ fields
                    if name == "validate"
                        && matches!(self.peek_kind(), Some(TokenKind::Identifier(_)))
                    {
                        let error = self.reject_validate_block();
                        self.errors.push(error);
                        continue;
                    }
                    if name == "validator"
                        && matches!(self.peek_kind(), Some(TokenKind::Identifier(_)))
                    {
                        debug!("Parsing validator block");
                        match self.parse_validator_block() {
                            Ok(stmt) => statements.push(stmt),
                            Err(e) => self.errors.push(e),
                        }
                        continue;
                    }

                    // Check if this is a plugin keyword (e.g., "data" from frame.data plugin)
                    let is_plugin_keyword = self.plugin_keywords.contains(name);

                    // Check if this is a framework block
                    // Patterns:
                    // - "identifier:" (colon-based framework block)
                    // - "identifier string:" or "identifier identifier:" (with colon)
                    // - "plugin_keyword identifier" (plugin keyword without colon)
                    let is_framework_block = match self.peek_kind() {
                        Some(&TokenKind::Colon) => true,
                        Some(&TokenKind::StringLiteral(_)) | Some(&TokenKind::Identifier(_)) => {
                            // Plugin keyword followed by identifier: "data User"
                            if is_plugin_keyword {
                                true
                            } else {
                                // Check if second token is followed by colon,
                                // or by header attributes (`greet "T" color="x":`)
                                matches!(self.look_ahead(2).kind, TokenKind::Colon)
                                    || (matches!(self.look_ahead(2).kind, TokenKind::Identifier(_))
                                        && matches!(self.look_ahead(3).kind, TokenKind::Assign))
                            }
                        }
                        _ => false,
                    };

                    if is_framework_block {
                        debug!(block_name = %name, is_plugin_keyword, "Found framework block");
                        match self.parse_framework_block_or_plugin(is_plugin_keyword) {
                            Ok(stmt) => statements.push(stmt),
                            Err(e) => self.errors.push(e),
                        }
                    } else {
                        // Not a framework block, unexpected token
                        let token = self.current();
                        self.errors.push(CompilerError::parse_error(
                            format!("Unexpected identifier at top level: {:?}", name),
                            Some(token.location.clone()),
                            Some("Expected a section such as 'functions:', 'class', 'start:', or a library block (e.g. 'endpoints:')".to_string()),
                        ));
                        self.skip_to_next_top_level_line();
                        errors_seen = self.errors.len();
                    }
                }
                _ => {
                    let token = self.current();
                    self.errors.push(CompilerError::parse_error(
                        format!("Unexpected token at top level: {:?}", token.kind),
                        Some(token.location.clone()),
                        None,
                    ));
                    self.skip_to_next_top_level_line();
                    errors_seen = self.errors.len();
                }
            }

            self.skip_whitespace();
        }

        self.check_over_indents();

        if let Some(location) = section_order_site {
            if self.errors.is_empty() {
                crate::migrate::collector::record(
                    "section-order",
                    location,
                    crate::migrate::collector::SiteKind::SectionOrder,
                );
            }
        }

        if !self.errors.is_empty() {
            let errors = std::mem::take(&mut self.errors);
            return Err(errors
                .into_iter()
                .map(|error| self.stray_character_error(error))
                .collect());
        }

        let start_function = functions.iter().find(|f| f.name == "start").cloned();

        debug!(
            function_count = functions.len(),
            has_start = start_function.is_some(),
            test_count = tests.len(),
            class_count = classes.len(),
            "Program parsed successfully"
        );

        Ok(Program {
            imports,
            plugins,
            statements,
            functions,
            classes,
            capabilities,
            start_function,
            tests,
            state,
            watch_blocks,
            screen_blocks: screen_blocks_vec,
            externals,
            source_block,
            location: None,
        })
    }

    // ============================================================================
    // Token cursor utilities (following rustc pattern)
    // ============================================================================

    /// Get the current token without consuming it
    pub(super) fn current(&self) -> &Token {
        &self.tokens[self.cursor.min(self.tokens.len() - 1)]
    }

    /// Parse an expression and also return it as written in the source: the
    /// text of a contract condition (`require`, `ensure`, `always:`, state
    /// `rules:`) that a contract violation message quotes.
    pub(super) fn parse_expression_with_text(
        &mut self,
    ) -> Result<crate::ast::SourcedCondition<Expression>, CompilerError> {
        let first = self.cursor.min(self.tokens.len() - 1);
        let line = self.tokens[first].location.line;
        let condition = self.parse_expression()?;
        let text = self.source_text_of_tokens(first, self.cursor);
        Ok(crate::ast::SourcedCondition {
            condition,
            text,
            line,
        })
    }

    /// The source text of the tokens `first..end`, without the layout and
    /// comment tokens that trail them; a line break inside it (an expression
    /// continued inside parentheses) is written as one space.
    fn source_text_of_tokens(&self, first: usize, end: usize) -> String {
        let is_layout = |kind: &TokenKind| {
            matches!(
                kind,
                TokenKind::Newline
                    | TokenKind::Indent(_)
                    | TokenKind::Dedent(_)
                    | TokenKind::Comment(_)
                    | TokenKind::BlockComment(_)
                    | TokenKind::Eof
            )
        };
        let mut last = end.min(self.tokens.len());
        while last > first && is_layout(&self.tokens[last - 1].kind) {
            last -= 1;
        }
        if last <= first {
            return String::new();
        }
        let last_token = &self.tokens[last - 1];
        let span = match (
            self.tokens[first].location.byte_start,
            last_token.location.byte_start,
        ) {
            (Some(start), Some(last_start)) => {
                // The token after the last one starts where the expression
                // ends (plus the blank space before it).
                let stop = self
                    .tokens
                    .get(last)
                    .and_then(|t| t.location.byte_start)
                    .unwrap_or(last_start + last_token.text.len());
                self.source_content.get(start..stop.max(start))
            }
            _ => None,
        };
        let text = match span {
            Some(text) => text.trim_end().to_string(),
            None => self.tokens[first..last]
                .iter()
                .map(|t| t.text.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        };
        text.split('\n')
            .map(str::trim)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Get the kind of the current token
    pub(super) fn current_kind(&self) -> &TokenKind {
        &self.current().kind
    }

    /// Check if we're at EOF
    pub(super) fn is_at_end(&self) -> bool {
        matches!(self.current_kind(), TokenKind::Eof)
    }

    /// Peek at the next token kind without consuming
    pub(super) fn peek_kind(&self) -> Option<&TokenKind> {
        if self.cursor + 1 < self.tokens.len() {
            Some(&self.tokens[self.cursor + 1].kind)
        } else {
            None
        }
    }

    /// Consume the current token and advance (rustc: bump())
    pub(super) fn bump(&mut self) -> Token {
        let token = self.tokens[self.cursor].clone();
        if self.cursor < self.tokens.len() - 1 {
            self.cursor += 1;
        }
        token
    }

    /// Check if the current token matches without consuming (rustc: check())
    pub(super) fn check(&self, kind: &TokenKind) -> bool {
        std::mem::discriminant(self.current_kind()) == std::mem::discriminant(kind)
    }

    /// Consume the token if it matches, return whether it matched (rustc: eat())
    pub(super) fn eat(&mut self, kind: &TokenKind) -> bool {
        if self.check(kind) {
            self.bump();
            true
        } else {
            false
        }
    }

    /// Expect a specific token, error if not found (rustc: expect())
    pub(super) fn expect(&mut self, kind: &TokenKind) -> Result<Token, CompilerError> {
        if self.check(kind) {
            Ok(self.bump())
        } else {
            let current = self.current();
            // Decision 1.10 (EXP-03): a bracket still open at the end of the
            // line or file is an unclosed construct, SYN004.
            let unclosed = matches!(
                kind,
                TokenKind::RightParen | TokenKind::RightBracket | TokenKind::RightBrace
            ) && matches!(
                current.kind,
                TokenKind::Newline | TokenKind::Eof | TokenKind::Indent(_) | TokenKind::Dedent(_)
            );
            if unclosed {
                return Err(CompilerError::syntax_error_with_code(
                    format!("Expected {:?} before the end of the line: a bracket is not closed", kind),
                    Some("Close every `(`, `[` and `{` on the line it opens, or before the expression ends".to_string()),
                    Some(current.location.clone()),
                    "SYN004",
                ));
            }
            Err(CompilerError::parse_error(
                format!("Expected {:?}, found {:?}", kind, current.kind),
                Some(current.location.clone()),
                None,
            ))
        }
    }

    /// Expect the bracket that closes one opened at `open`. When the closing
    /// bracket is missing and the expression has already run onto a later
    /// line, the bracket is never closed: SYN004 at the opening bracket
    /// (decision 1.10, EXP-03).
    pub(super) fn expect_closing(
        &mut self,
        kind: &TokenKind,
        open: &crate::ast::SourceLocation,
    ) -> Result<Token, CompilerError> {
        if !self.check(kind) {
            let current = self.current().clone();
            let later_line =
                current.location.line > open.line || matches!(current.kind, TokenKind::Eof);
            if later_line {
                // The rest of the line belongs to the broken expression:
                // skip it so recovery starts on the next line.
                while !matches!(
                    self.current_kind(),
                    TokenKind::Newline | TokenKind::Eof | TokenKind::Dedent(_)
                ) {
                    self.bump();
                }
                let what = match kind {
                    TokenKind::RightParen => "parenthesis",
                    TokenKind::RightBracket => "bracket",
                    _ => "brace",
                };
                return Err(CompilerError::syntax_error_with_code(
                    format!("this {} is never closed", what),
                    Some(format!(
                        "opened here; close it before the expression ends (found {:?} on line {})",
                        current.kind, current.location.line
                    )),
                    Some(open.clone()),
                    "SYN004",
                ));
            }
        }
        self.expect(kind)
    }

    /// At the first token of a possible framework block header (after any
    /// `@attribute` prefixes): `Some(is_plugin_keyword)` when it is one,
    /// `None` otherwise. Mirrors the top-level block detection.
    pub(super) fn at_framework_block_header(&self) -> Option<bool> {
        let TokenKind::Identifier(name) = self.current_kind() else {
            return None;
        };
        let is_plugin_keyword = self.plugin_keywords.contains(name);
        let is_block = match self.peek_kind() {
            Some(&TokenKind::Colon) => true,
            Some(&TokenKind::StringLiteral(_)) | Some(&TokenKind::Identifier(_)) => {
                is_plugin_keyword || matches!(self.look_ahead(2).kind, TokenKind::Colon)
            }
            _ => false,
        };
        is_block.then_some(is_plugin_keyword)
    }

    /// Look ahead at token N positions forward (rustc: look_ahead())
    pub(super) fn look_ahead(&self, n: usize) -> &Token {
        let pos = (self.cursor + n).min(self.tokens.len() - 1);
        &self.tokens[pos]
    }

    /// The level of the Indent token at the cursor, or `default` when the
    /// cursor is not at an Indent. Nothing is consumed.
    pub(super) fn current_indent_level_or(&self, default: usize) -> usize {
        match self.current_kind() {
            TokenKind::Indent(level) => *level,
            _ => default,
        }
    }

    /// Consume the Dedent tokens that close the blocks of a compound
    /// statement (if/while) whose header sits at `header_level`, stopping
    /// at a Dedent that belongs to an enclosing block. Leaves the cursor
    /// where an `else` at the header's level would be.
    pub(super) fn consume_dedents_to(&mut self, header_level: usize) {
        while let TokenKind::Dedent(level) = self.current_kind() {
            let level = *level;
            if level < header_level {
                // Belongs to a parent block.
                break;
            }
            self.bump();
            self.skip_whitespace();
            if level == header_level {
                break;
            }
        }
    }

    /// Get the current block's indentation level by looking at recent Indent/Dedent tokens
    /// Returns 0 if no Indent/Dedent token found (top-level)
    pub(super) fn get_current_indent_level(&self) -> usize {
        // Look backwards from current position to find the most recent Indent or Dedent token
        // A Dedent(N) token means we're now at level N, so return that
        for i in (0..self.cursor).rev() {
            if let TokenKind::Indent(level) = &self.tokens[i].kind {
                return *level;
            }
            // A Dedent(level) means we've transitioned TO that level
            if let TokenKind::Dedent(level) = &self.tokens[i].kind {
                return *level;
            }
        }
        0 // Default to level 0 if no Indent/Dedent found
    }

    /// Move the cursor back to just after the last consumed token that is
    /// not layout or a comment, and return that token's location. Used when
    /// an expression ran past its line: the skipped line break and layout
    /// belong to the enclosing block.
    pub(super) fn rewind_to_last_significant(&mut self) -> Option<crate::ast::SourceLocation> {
        let end = self.cursor.min(self.tokens.len());
        let index = self.tokens[..end].iter().rposition(|t| {
            !matches!(
                t.kind,
                TokenKind::Newline
                    | TokenKind::Indent(_)
                    | TokenKind::Dedent(_)
                    | TokenKind::Comment(_)
                    | TokenKind::BlockComment(_)
            )
        })?;
        self.cursor = index + 1;
        Some(self.tokens[index].location.clone())
    }

    /// Source line of the last token consumed that is not layout or a
    /// comment, i.e. where the previous construct ended.
    pub(super) fn previous_significant_line(&self) -> Option<usize> {
        self.tokens[..self.cursor.min(self.tokens.len())]
            .iter()
            .rev()
            .find(|t| {
                !matches!(
                    t.kind,
                    TokenKind::Newline
                        | TokenKind::Indent(_)
                        | TokenKind::Dedent(_)
                        | TokenKind::Comment(_)
                        | TokenKind::BlockComment(_)
                )
            })
            .map(|t| t.location.line)
    }

    /// True when nothing but comments follows on source line `line`: the
    /// next significant token is a line break, a layout token, end of file,
    /// or a token on a later line. Nothing is consumed.
    pub(super) fn statement_ends_after(&self, line: usize) -> bool {
        let next = self.tokens[self.cursor.min(self.tokens.len() - 1)..]
            .iter()
            .find(|t| !matches!(t.kind, TokenKind::Comment(_) | TokenKind::BlockComment(_)));
        match next {
            None => true,
            Some(token) => {
                matches!(
                    token.kind,
                    TokenKind::Newline
                        | TokenKind::Eof
                        | TokenKind::Indent(_)
                        | TokenKind::Dedent(_)
                ) || token.location.line != line
            }
        }
    }

    /// SYN002 error at the current token for a construct grammar.ebnf does
    /// not define. `message` names the spec'd alternative; `help` shows it.
    pub(super) fn unsupported_syntax_error(&self, message: String, help: &str) -> CompilerError {
        use crate::error::ErrorContext;
        CompilerError::Syntax {
            context: Box::new(
                ErrorContext::new(
                    message,
                    Some(help.to_string()),
                    Some(self.current().location.clone()),
                )
                .with_error_code("SYN002"),
            ),
        }
    }

    /// When the cursor is at the header of an apply block (grammar.ebnf
    /// `apply_block`: `integer:`, `list<string>:`, `constant:`, `print:`,
    /// `items.add:`), the SYN002 error for finding it at the top level.
    /// The cursor is left where it was. A bare `name:` header is a framework
    /// block here; HIR rejects it when it names a function.
    fn top_level_apply_block_error(&mut self) -> Option<CompilerError> {
        let start = self.cursor;
        let is_type_block = match self.current_kind() {
            TokenKind::Print => {
                self.bump();
                false
            }
            TokenKind::Identifier(name)
                if matches!(
                    name.as_str(),
                    "integer"
                        | "number"
                        | "string"
                        | "boolean"
                        | "any"
                        | "list"
                        | "matrix"
                        | "pairs"
                ) =>
            {
                if self.parse_type().is_err() {
                    self.cursor = start;
                    return None;
                }
                true
            }
            TokenKind::Identifier(_) => {
                self.bump();
                let mut chained = false;
                while self.eat(&TokenKind::Dot) {
                    if !self.at_member_name() {
                        break;
                    }
                    self.bump();
                    chained = true;
                }
                if !chained {
                    self.cursor = start;
                    return None;
                }
                false
            }
            _ => return None,
        };
        let header_ends = self.check(&TokenKind::Colon)
            && matches!(
                self.look_ahead(1).kind,
                TokenKind::Newline | TokenKind::Comment(_) | TokenKind::Eof
            );
        let end = self.cursor;
        self.cursor = start;
        if !header_ends {
            return None;
        }
        let mut head = String::new();
        for token in &self.tokens[start..end] {
            head.push_str(&token.text);
            if token.kind == TokenKind::Comma {
                head.push(' ');
            }
        }
        // Only a type block declares variables, so only it may sit in `state:`.
        let (kind, homes) = if is_type_block {
            ("A type block", "`start:`, `state:` or a function body")
        } else {
            ("An apply block", "`start:` or a function body")
        };
        Some(self.unsupported_syntax_error(
            format!("{kind} like `{head}:` must be inside {homes}"),
            &format!("Move the `{head}:` block into the body that uses the values."),
        ))
    }

    /// Skip a rejected top-level declaration: the rest of its header line
    /// and every indented line below it, so parsing resumes at the next
    /// top-level item instead of reporting each body token again.
    pub(super) fn skip_rejected_declaration(&mut self) {
        let mut at_line_start = false;
        while !self.is_at_end() {
            match self.current_kind() {
                TokenKind::Newline => at_line_start = true,
                // Comment-only lines carry no indentation token.
                TokenKind::Comment(_) | TokenKind::BlockComment(_) => {}
                // An indented line, or a return to a level that is still
                // indented, belongs to the declaration's body.
                TokenKind::Indent(level) | TokenKind::Dedent(level)
                    if at_line_start && *level > 0 =>
                {
                    at_line_start = false
                }
                TokenKind::Dedent(_) if at_line_start => {
                    // Back at column 0: the body is over.
                    self.bump();
                    return;
                }
                _ if at_line_start => return,
                _ => {}
            }
            self.bump();
        }
    }

    /// Skip whitespace tokens (newlines, comments)
    /// When inside parentheses or braces, also skip Indent/Dedent for multiline expressions
    /// Whether the current token starts a line of its own at the top level
    /// (no indentation).
    pub(super) fn at_top_level_line_start(&self) -> bool {
        let token = self.current();
        token.location.column == 1
            && !matches!(
                token.kind,
                TokenKind::Indent(_) | TokenKind::Dedent(_) | TokenKind::Newline
            )
    }

    /// Skip the current token and the rest of what follows it up to the
    /// next line that starts at the top level.
    pub(super) fn skip_to_next_top_level_line(&mut self) {
        self.bump();
        while !self.is_at_end() && !self.at_top_level_line_start() {
            self.bump();
        }
    }

    pub(super) fn skip_whitespace(&mut self) {
        // When inside parentheses or braces, skip indent/dedent tokens too (for multiline expressions)
        let skip_layout = self.paren_depth > 0 || self.brace_depth > 0;
        loop {
            match self.current_kind() {
                TokenKind::Newline | TokenKind::Comment(_) | TokenKind::BlockComment(_) => {}
                TokenKind::Indent(_) | TokenKind::Dedent(_) if skip_layout => {}
                _ => break,
            }
            self.bump();
        }
    }

    /// Skip indentation tokens
    pub(super) fn skip_indentation(&mut self) {
        // Only skip Indent tokens, not Dedent
        // Dedent tokens signal the end of blocks and should be checked explicitly
        while matches!(self.current_kind(), TokenKind::Indent(_)) {
            self.bump();
        }
    }
}
