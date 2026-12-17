use std::fmt;

/// `SourceLocation.file` marker for code emitted by a v1.0.0 plugin's
/// `__preamble` block. The BFS reachability scan in `mir_codegen` treats these
/// as non-roots — they're only kept if user code transitively references them.
pub const PLUGIN_OUTPUT_MARKER: &str = "<plugin-output>";

/// `SourceLocation.file` marker stamped on every statement injected into the
/// program start function by a lifecycle slot dispatch (`program_init`,
/// `server_init`, `client_init`).  Lets downstream passes distinguish
/// plugin-contributed statements from user-authored `start:` body code.
/// See `plugins/expander.rs` `collect_slot_statements`.
pub const LIFECYCLE_SLOT_OUTPUT_MARKER: &str = "<lifecycle-slot-output>";

/// Prefix stamped on `SourceLocation.file` for statements emitted by a
/// specific plugin's `expand_block` hook. Format: `<plugin:NAME>` — e.g.
/// `<plugin:frame.canvas>`. Lets the telemetry classifier route diagnostics
/// on plugin-synthesized code to the plugin's owning component instead of
/// hardcoding `compiler`. See `plugins/expander.rs` and
/// `telemetry/mod.rs::extract_error_info`.
pub const PLUGIN_ORIGIN_PREFIX: &str = "<plugin:";
pub const PLUGIN_ORIGIN_SUFFIX: &str = ">";

/// Separates the plugin name from the user's block in an origin marker
/// that carries the block: `<plugin:NAME@FILE:LINE:COLUMN>`.
const PLUGIN_ORIGIN_BLOCK_SEPARATOR: char = '@';

/// The `SourceLocation.file` marker for code plugin `plugin_name` emitted:
/// `<plugin:NAME>`, or `<plugin:NAME@FILE:LINE:COLUMN>` when the code was
/// emitted for a block of the user's file at `block`, so a diagnostic in it
/// can be shown at that block (plugin-contract.md §5.4, #178).
pub fn plugin_origin_marker(plugin_name: &str, block: Option<&SourceLocation>) -> String {
    match block {
        Some(block) => format!(
            "{PLUGIN_ORIGIN_PREFIX}{plugin_name}{PLUGIN_ORIGIN_BLOCK_SEPARATOR}{}:{}:{}{PLUGIN_ORIGIN_SUFFIX}",
            block.file, block.line, block.column
        ),
        None => format!("{PLUGIN_ORIGIN_PREFIX}{plugin_name}{PLUGIN_ORIGIN_SUFFIX}"),
    }
}

/// Extract the plugin name from a `SourceLocation.file` marker of the form
/// `<plugin:NAME>` or `<plugin:NAME@FILE:LINE:COLUMN>`. Returns `None` if
/// the file is not a plugin-origin marker.
pub fn plugin_name_from_origin_marker(file: &str) -> Option<&str> {
    let name = file.strip_prefix(PLUGIN_ORIGIN_PREFIX)?;
    let name = name.strip_suffix(PLUGIN_ORIGIN_SUFFIX)?;
    let name = name
        .split_once(PLUGIN_ORIGIN_BLOCK_SEPARATOR)
        .map_or(name, |(name, _)| name);
    if name.is_empty() {
        None
    } else {
        Some(name)
    }
}

/// The user's block a plugin-origin marker carries
/// (`<plugin:NAME@FILE:LINE:COLUMN>`), if any.
pub fn block_location_from_origin_marker(file: &str) -> Option<SourceLocation> {
    let inner = file
        .strip_prefix(PLUGIN_ORIGIN_PREFIX)?
        .strip_suffix(PLUGIN_ORIGIN_SUFFIX)?;
    let (_, block) = inner.split_once(PLUGIN_ORIGIN_BLOCK_SEPARATOR)?;
    let mut parts = block.rsplitn(3, ':');
    let column = parts.next()?.parse().ok()?;
    let line = parts.next()?.parse().ok()?;
    let file = parts.next()?;
    if file.is_empty() {
        return None;
    }
    Some(SourceLocation {
        line,
        column,
        file: file.to_string(),
        byte_start: None,
        byte_end: None,
    })
}

/// True when the file marker is any of the compiler's known synthetic
/// placeholders. Statement-stamping logic only overwrites markers of this
/// class — real user file paths are left alone so debugging info survives.
pub fn is_synthetic_file_marker(file: &str) -> bool {
    file.is_empty()
        || file == PLUGIN_OUTPUT_MARKER
        || file == LIFECYCLE_SLOT_OUTPUT_MARKER
        || file == "plugin"
}

/// True when `location` points into a user source file rather than
/// plugin-generated or compiler-synthesized code.
pub fn is_user_source_location(location: &SourceLocation) -> bool {
    !location.file.is_empty()
        && !is_synthetic_file_marker(&location.file)
        && plugin_name_from_origin_marker(&location.file).is_none()
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, serde::Serialize)]
pub struct SourceLocation {
    pub line: usize,
    pub column: usize,
    pub file: String,
    /// Byte offset of the start of this span in the source file
    #[serde(skip_serializing_if = "Option::is_none")]
    pub byte_start: Option<usize>,
    /// Byte offset of the end of this span in the source file
    #[serde(skip_serializing_if = "Option::is_none")]
    pub byte_end: Option<usize>,
}

impl SourceLocation {
    pub fn new(line: usize, column: usize, file: &str) -> Self {
        Self {
            line,
            column,
            file: file.to_string(),
            byte_start: None,
            byte_end: None,
        }
    }

    pub fn with_byte_span(line: usize, column: usize, file: &str, byte_start: usize) -> Self {
        Self {
            line,
            column,
            file: file.to_string(),
            byte_start: Some(byte_start),
            byte_end: None,
        }
    }
}

impl fmt::Display for SourceLocation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.column)
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum Value {
    Integer(i64), // Default integer (platform optimal)
    /// An integer literal above `i64::MAX` (up to `u64::MAX`): only an
    /// `integer:64u` holds it (type-system.md §2).
    UnsignedInteger(u64),
    Number(f64), // Default number (platform optimal)
    Boolean(bool),
    String(String),
    Matrix(Vec<Vec<Value>>),
    None,

    // List (replaces Array)
    List(Vec<Value>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize)]
pub enum ListBehavior {
    Default,    // Standard list behavior
    Line,       // Queue behavior (FIFO)
    Pile,       // Stack behavior (LIFO)
    Unique,     // Set behavior (no duplicates)
    LineUnique, // Queue with unique elements
    PileUnique, // Stack with unique elements
}

impl ListBehavior {
    /// Returns the runtime behavior flags stored at offset 12 of the list header.
    /// LINE=0x01, PILE=0x02, UNIQUE=0x04
    pub fn to_flags(self) -> i32 {
        match self {
            ListBehavior::Default => 0,
            ListBehavior::Line => 0x01,
            ListBehavior::Pile => 0x02,
            ListBehavior::Unique => 0x04,
            ListBehavior::LineUnique => 0x01 | 0x04,
            ListBehavior::PileUnique => 0x02 | 0x04,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize)]
pub enum Type {
    // Core types from specification
    Boolean,
    Integer, // Default integer
    Number,  // Default number (floating point)
    String,
    /// Binary data (decision TYP-02): a fixed sequence of octets.
    Bytes,
    Void,
    // null-support - None type for representing absence of value
    None,

    // Nullable wrapper: `T?` per root spec 04-type-system.md §"Nullable Types".
    // Distinct from `None` (which is the type of the `null` literal itself).
    // Codegen shares the WASM representation of `T` (pointers use 0 as the
    // null sentinel, matching the `!` (RequiredAssert) operator convention).
    Nullable(Box<Type>),

    // Advanced sized types
    IntegerSized {
        bits: u8,
        unsigned: bool,
    },
    NumberSized {
        bits: u8,
    },

    // Composite types
    /// List type with optional runtime-enforced behaviour.
    ///
    /// The behaviour modifier (`.line` / `.pile` / `.unique` and combinations,
    /// per `type-system.md` §3 "List Behavior Modes") is part of the declared
    /// type. At codegen time it is materialised as a flag byte written into
    /// the list header (offset 12) so behaviour-aware stdlib functions
    /// (`list.add`, `list.remove`, `list.peek`) can dispatch on it at
    /// runtime without recompilation.
    List(Box<Type>, ListBehavior),
    Matrix(Box<Type>),
    Pairs(Box<Type>, Box<Type>),

    // Generic types
    Generic(Box<Type>, Vec<Type>),
    TypeParameter(String),

    // Object types
    Object(String),
    Class {
        name: String,
        type_args: Vec<Type>,
    },

    // Handler — a first-class function reference passed to bridge functions
    // At the WASM level this is an i32 function-table index.
    Handler,

    Any,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize)]
pub enum BinaryOperator {
    // Arithmetic
    Add,
    Subtract,
    Multiply,
    Divide,
    Modulo,
    Power,

    // Comparison
    Equal,
    NotEqual,
    Less,
    Greater,
    LessEqual,
    GreaterEqual,
    Is,

    // Logical
    And,
    Or,

    // Null-coalescing (spec grammar.ebnf line 232: default_op)
    // Usage: value default fallback — returns lhs if not null, else rhs
    Default,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, serde::Serialize)]
pub enum UnaryOperator {
    Negate,
    Not,
    /// Postfix `!` (required / non-null assertion) — spec grammar.ebnf line 235.
    /// Traps at runtime if the value is null (0); otherwise returns the value unchanged.
    RequiredAssert,
}

/// Assignment target variants as defined by `assignment_target` in foundation/spec/grammar.ebnf:
///   assignment_target = name
///                     , [ ( "[" , expression , "]" )
///                       | ( "." , member_name , { "." , member_name }
///                         , [ "[" , expression , "]" ] ) ]
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum AssignmentTarget {
    /// Simple variable assignment: `name = value`
    Variable(String),
    /// Element assignment: `list[index] = value`, or on a field reached by a
    /// property path, `obj.items[index] = value` (`path` = `["items"]`;
    /// empty for a plain variable).
    Index {
        collection: String,
        path: Vec<String>,
        index: Box<Expression>,
    },
    /// Property chain assignment: `obj.prop = value` or `obj.a.b = value`
    Property { object: String, path: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Parameter {
    pub name: String,
    pub type_: Type,
    pub default_value: Option<Expression>,
    /// Where the default value is written, for errors about it.
    #[serde(skip)]
    pub default_location: Option<SourceLocation>,
}

impl Parameter {
    pub fn new(name: String, type_: Type) -> Self {
        Self {
            name,
            type_,
            default_value: None,
            default_location: None,
        }
    }

    pub fn new_with_default(name: String, type_: Type, default_value: Expression) -> Self {
        Self {
            name,
            type_,
            default_value: Some(default_value),
            default_location: None,
        }
    }
}

/// Where a binary operator was written, when the parser knows it.
///
/// Equality ignores it, so two expressions with the same structure compare
/// equal wherever they were written, and it serializes as `null`.
#[derive(Debug, Clone, Default)]
pub struct OpLocation(pub Option<SourceLocation>);

impl OpLocation {
    pub fn none() -> Self {
        Self(None)
    }
    pub fn at(location: SourceLocation) -> Self {
        Self(Some(location))
    }
}

impl PartialEq for OpLocation {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl serde::Serialize for OpLocation {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_unit()
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum Expression {
    Literal(Value),
    /// List literal whose elements are not all constants: `[title, "x"]`.
    /// Constant-only lists stay `Literal(Value::List(..))`.
    ListLiteral(Vec<Expression>),
    Variable(String),
    /// The fourth field is where the operator was written (see [`OpLocation`]).
    Binary(Box<Expression>, BinaryOperator, Box<Expression>, OpLocation),
    Unary(UnaryOperator, Box<Expression>),
    Call(String, Vec<Expression>),

    // Namespace calls (math.sqrt(), string.length(), etc.)
    NamespaceCall {
        namespace: String,
        function: String,
        arguments: Vec<Expression>,
        location: SourceLocation,
    },

    // Property and method access
    PropertyAccess {
        object: Box<Expression>,
        property: String,
        location: SourceLocation,
    },

    MethodCall {
        object: Box<Expression>,
        method: String,
        arguments: Vec<Expression>,
        location: SourceLocation,
    },

    // Static method call (ClassName.method() or namespace.ClassName.method())
    StaticMethodCall {
        namespace: Vec<String>, // Empty for two-level calls, ["compare"] for three-level
        class_name: String,
        method: String,
        arguments: Vec<Expression>,
        location: SourceLocation,
    },

    // List access
    ListAccess(Box<Expression>, Box<Expression>),

    // String interpolation
    StringInterpolation(Vec<StringPart>),

    // Object creation
    ObjectCreation {
        class_name: String,
        arguments: Vec<Expression>,
        location: SourceLocation,
    },

    // Error handling
    OnError {
        expression: Box<Expression>,
        fallback: Box<Expression>,
        location: SourceLocation,
    },

    // Error handling with block
    OnErrorBlock {
        expression: Box<Expression>,
        error_handler: Vec<Statement>,
        location: SourceLocation,
    },

    // Error variable access (only valid in error handling contexts)
    ErrorVariable {
        location: SourceLocation,
    },

    // Conditional expressions: if condition then value else value
    Conditional {
        condition: Box<Expression>,
        then_expr: Box<Expression>,
        else_expr: Box<Expression>,
        location: SourceLocation,
    },

    // Base constructor call: base(args...)
    BaseCall {
        arguments: Vec<Expression>,
        location: SourceLocation,
    },

    // Background expressions
    StartExpression {
        expression: Box<Expression>,
        location: SourceLocation,
    },

    /// Anonymous object literal `{ key: expr, ... }` — `pairs_literal` per
    /// grammar.ebnf:167-169.  Field values are `single_line_expression`, so
    /// they may be variables, calls, or binary expressions — not only
    /// constant `Value`s.  Lowered through HIR / resolver / typechecker into
    /// `TastExpressionKind::ObjectLiteral`, which the MIR builder handles.
    ///
    /// Keys are restricted by the grammar to `string_literal | identifier |
    /// decimal_integer`, so the `Value` slot is always `Value::String(_)` or
    /// `Value::Integer(_)`.  Identifier keys (bare names like `title:`) are
    /// represented as `Value::String(name)`.
    ObjectLiteral {
        fields: Vec<(Value, Expression)>,
        location: SourceLocation,
    },

    /// Named argument binding — appears ONLY as an element of a call argument list.
    ///
    /// `label: value` inside any function/method/constructor call.
    ///
    /// Semantic rules (foundation/spec/semantic-rules.md FUNC008–FUNC011):
    /// - FUNC008: `label` must match a declared parameter name of the callee.
    /// - FUNC009: No duplicate `label` within the same call.
    /// - FUNC010: All positional arguments must precede named arguments in the same call.
    /// - FUNC011: Every parameter must be covered exactly once across positional + named args.
    ///
    /// This variant is consumed and erased by the HIR builder during lowering.
    /// It MUST NOT reach codegen or any stage after HIR construction.
    NamedArgBinding {
        label: String,
        value: Box<Expression>,
        location: SourceLocation,
    },

    /// ORM query block expression — `Model.verb:` followed by an indented block body.
    ///
    /// Created by the parser when a `PropertyAccess` (e.g., `User.find`) is immediately
    /// followed by `:` and an indented block of sub-clauses (`join:`, `where:`, `order:`,
    /// etc.).  The raw block content is preserved verbatim so that the `frame.data` plugin
    /// can process it without loss of formatting.
    ///
    /// This variant MUST be expanded by the plugin expander before reaching the HIR builder.
    /// If it reaches HIR construction, the HIR builder will emit a `SEM001` diagnostic.
    ///
    /// Grammar: `foundation/spec/framework/grammar/frame-data.ebnf` `query_expression`
    OrmQuery {
        /// The model name, e.g. `"User"`
        model: String,
        /// The query verb, e.g. `"find"`, `"first"`, `"insert"`, `"update"`, `"delete"`
        verb: String,
        /// Raw block body (the indented sub-clauses: join:, where:, order:, etc.)
        content: String,
        location: SourceLocation,
    },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum StringPart {
    Text(String),
    Interpolation(Expression),
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum Statement {
    // Contract: Require statement - precondition that must be true
    // Can only appear inside functions or class methods
    // Always checked at runtime (cannot be disabled)
    Require {
        condition: Expression,
        /// The condition as written in the source, for the contract
        /// violation message (`Expression: b != 0`).
        condition_text: String,
        location: Option<SourceLocation>,
    },

    // Contract: Ensure statement - postcondition that the return value must satisfy.
    // `result` is a special identifier referring to the function's return value.
    // Debug builds: checked at runtime via WASM trap; release builds: stripped.
    // `--contracts` flag forces checks in release builds.
    Ensure {
        condition: Expression,
        /// The condition as written in the source (see `Require`).
        condition_text: String,
        location: Option<SourceLocation>,
    },

    // Variable declarations (type-first)
    VariableDecl {
        name: String,
        type_: Type,
        initializer: Option<Expression>,
        location: Option<SourceLocation>,
    },

    // Apply blocks - Three types as per specification
    TypeApplyBlock {
        type_: Type,
        assignments: Vec<VariableAssignment>,
        location: Option<SourceLocation>,
    },

    FunctionApplyBlock {
        function_name: String,
        expressions: Vec<Expression>,
        location: Option<SourceLocation>,
    },

    MethodApplyBlock {
        object_name: String,
        method_chain: Vec<String>,
        expressions: Vec<Expression>,
        location: Option<SourceLocation>,
    },

    ConstantApplyBlock {
        constants: Vec<ConstantAssignment>,
        location: Option<SourceLocation>,
    },

    // Assignment — target supports variable, index, and property-chain forms
    // per foundation/spec/grammar.ebnf `assignment_target` rule.
    Assignment {
        target: AssignmentTarget,
        value: Expression,
        location: Option<SourceLocation>,
    },

    // Print statements
    Print {
        expression: Expression,
        newline: bool,
        location: Option<SourceLocation>,
    },

    // Print block (multiple expressions)
    PrintBlock {
        expressions: Vec<Expression>,
        newline: bool,
        location: Option<SourceLocation>,
    },

    // Return
    Return {
        value: Option<Expression>,
        location: Option<SourceLocation>,
    },

    // Break - exits the innermost loop
    Break {
        location: Option<SourceLocation>,
    },

    // Continue - skips to next iteration of innermost loop
    Continue {
        location: Option<SourceLocation>,
    },

    // Control flow
    If {
        condition: Expression,
        then_branch: Vec<Statement>,
        else_branch: Option<Vec<Statement>>,
        location: Option<SourceLocation>,
    },

    // Iteration
    Iterate {
        iterator: String,
        collection: Expression,
        body: Vec<Statement>,
        location: Option<SourceLocation>,
    },

    RangeIterate {
        iterator: String,
        start: Expression,
        end: Expression,
        step: Option<Expression>,
        body: Vec<Statement>,
        location: Option<SourceLocation>,
    },

    // While loop
    While {
        condition: Expression,
        body: Vec<Statement>,
        location: Option<SourceLocation>,
    },

    // Test
    Test {
        name: String,
        body: Vec<Statement>,
        location: Option<SourceLocation>,
    },

    // Expression statement
    Expression {
        expr: Expression,
        location: Option<SourceLocation>,
    },

    // Error statement (throw error)
    Error {
        message: Expression,
        location: Option<SourceLocation>,
    },

    // Module imports
    Import {
        imports: Vec<ImportItem>,
        location: Option<SourceLocation>,
    },

    // Background statements
    LaterAssignment {
        variable: String,
        /// The type written after `later` (ASY-01); `None` in the old form.
        declared_type: Option<Type>,
        expression: Expression,
        location: Option<SourceLocation>,
    },

    Background {
        expression: Expression,
        location: Option<SourceLocation>,
    },

    // Error handling with block
    OnErrorBlock {
        expression: Expression,
        error_block: Vec<Statement>,
        location: Option<SourceLocation>,
    },

    // `onError:` on the line after a block expression (`User u =
    // User.findOrFail:` and its sub-blocks): it handles that one expression
    // (ERR-11). The parser puts an `ErrorRegionStart` before the statement.
    StandaloneErrorHandler {
        body: Vec<Statement>,
        location: Option<SourceLocation>,
    },

    /// Where the region of the next `StandaloneErrorHandler` starts: the
    /// block expression it follows (ERR-11). Lowers to nothing.
    ErrorRegionStart {
        location: Option<SourceLocation>,
    },

    // Description statement (function metadata)
    Description {
        text: String,
        location: Option<SourceLocation>,
    },

    // AI metadata: links function to specification document
    Spec {
        path: String,
        location: Option<SourceLocation>,
    },

    // AI metadata: describes function purpose in natural language
    Intent {
        description: String,
        location: Option<SourceLocation>,
    },

    // Top-level: marks file as generated from a spec
    SourceBlock {
        spec_path: String,
        version: Option<String>,
        location: Option<SourceLocation>,
    },

    // Top-level: build configuration block
    // Configures the build: `stripChecks = true` removes the `after` and
    // `always` contract checks (decision 2.8, CON-12).
    BuildBlock {
        strip_checks: bool,
        location: Option<SourceLocation>,
    },

    // Framework extension block (for Clean Frame plugins)
    // Generic container for DSL blocks like endpoints:, data, component
    // These are expanded by plugins before HIR transformation
    FrameworkBlock {
        name: String,    // Block identifier: "endpoints", "data", "component", etc.
        content: String, // Raw content of the block (unparsed DSL)
        attributes: Vec<FrameworkAttribute>, // Optional attributes like @pk, @unique
        location: Option<SourceLocation>,
        /// Where `content` starts in the source file (see
        /// [`FrameworkBlock::body_location`]).
        #[serde(skip_serializing)]
        body_location: Option<SourceLocation>,
    },

    // Reset statement - reset state to initial value
    // reset count (single variable) or reset state (all state in scope)
    ResetStmt {
        target: ResetTarget,
        location: Option<SourceLocation>,
    },

    // Screen block - UI screen with its own state scope
    ScreenBlockStmt {
        name: String,
        state: Option<StateBlock>,
        watch_blocks: Vec<WatchBlock>,
        functions: Vec<Function>,
        location: Option<SourceLocation>,
    },

    // ========================================================================
    // VALIDATOR BLOCK — a named rule set (libraries/validator.md)
    // validator SignupRules:
    //     field email:
    //         required: true
    // ========================================================================
    /// Top-level `validator Name:` block: a rule set that becomes the class
    /// `Name` with `check` and `checkField`.
    ValidatorDeclaration {
        block: ValidatorBlock,
        location: Option<SourceLocation>,
    },
}

impl Statement {
    /// Return a mutable reference to this statement's location field.
    /// Used to stamp lifecycle-slot-injected statements with
    /// [`LIFECYCLE_SLOT_OUTPUT_MARKER`] so they are distinguishable from
    /// user-authored `start:` body statements.
    pub fn location_mut(&mut self) -> &mut Option<SourceLocation> {
        match self {
            Statement::Require { location, .. } => location,
            Statement::Ensure { location, .. } => location,
            Statement::VariableDecl { location, .. } => location,
            Statement::TypeApplyBlock { location, .. } => location,
            Statement::FunctionApplyBlock { location, .. } => location,
            Statement::MethodApplyBlock { location, .. } => location,
            Statement::ConstantApplyBlock { location, .. } => location,
            Statement::Assignment { location, .. } => location,
            Statement::Print { location, .. } => location,
            Statement::PrintBlock { location, .. } => location,
            Statement::Return { location, .. } => location,
            Statement::Break { location, .. } => location,
            Statement::Continue { location, .. } => location,
            Statement::If { location, .. } => location,
            Statement::Iterate { location, .. } => location,
            Statement::RangeIterate { location, .. } => location,
            Statement::While { location, .. } => location,
            Statement::Test { location, .. } => location,
            Statement::Expression { location, .. } => location,
            Statement::Error { location, .. } => location,
            Statement::Import { location, .. } => location,
            Statement::LaterAssignment { location, .. } => location,
            Statement::Background { location, .. } => location,
            Statement::OnErrorBlock { location, .. } => location,
            Statement::StandaloneErrorHandler { location, .. } => location,
            Statement::ErrorRegionStart { location } => location,
            Statement::Description { location, .. } => location,
            Statement::Spec { location, .. } => location,
            Statement::Intent { location, .. } => location,
            Statement::SourceBlock { location, .. } => location,
            Statement::BuildBlock { location, .. } => location,
            Statement::FrameworkBlock { location, .. } => location,
            Statement::ResetStmt { location, .. } => location,
            Statement::ScreenBlockStmt { location, .. } => location,
            Statement::ValidatorDeclaration { location, .. } => location,
        }
    }

    /// This statement's source location, when the parser recorded one.
    pub fn location(&self) -> Option<&SourceLocation> {
        match self {
            Statement::Require { location, .. } => location.as_ref(),
            Statement::Ensure { location, .. } => location.as_ref(),
            Statement::VariableDecl { location, .. } => location.as_ref(),
            Statement::TypeApplyBlock { location, .. } => location.as_ref(),
            Statement::FunctionApplyBlock { location, .. } => location.as_ref(),
            Statement::MethodApplyBlock { location, .. } => location.as_ref(),
            Statement::ConstantApplyBlock { location, .. } => location.as_ref(),
            Statement::Assignment { location, .. } => location.as_ref(),
            Statement::Print { location, .. } => location.as_ref(),
            Statement::PrintBlock { location, .. } => location.as_ref(),
            Statement::Return { location, .. } => location.as_ref(),
            Statement::Break { location, .. } => location.as_ref(),
            Statement::Continue { location, .. } => location.as_ref(),
            Statement::If { location, .. } => location.as_ref(),
            Statement::Iterate { location, .. } => location.as_ref(),
            Statement::RangeIterate { location, .. } => location.as_ref(),
            Statement::While { location, .. } => location.as_ref(),
            Statement::Test { location, .. } => location.as_ref(),
            Statement::Expression { location, .. } => location.as_ref(),
            Statement::Error { location, .. } => location.as_ref(),
            Statement::Import { location, .. } => location.as_ref(),
            Statement::LaterAssignment { location, .. } => location.as_ref(),
            Statement::Background { location, .. } => location.as_ref(),
            Statement::OnErrorBlock { location, .. } => location.as_ref(),
            Statement::StandaloneErrorHandler { location, .. } => location.as_ref(),
            Statement::ErrorRegionStart { location } => location.as_ref(),
            Statement::Description { location, .. } => location.as_ref(),
            Statement::Spec { location, .. } => location.as_ref(),
            Statement::Intent { location, .. } => location.as_ref(),
            Statement::SourceBlock { location, .. } => location.as_ref(),
            Statement::BuildBlock { location, .. } => location.as_ref(),
            Statement::FrameworkBlock { location, .. } => location.as_ref(),
            Statement::ResetStmt { location, .. } => location.as_ref(),
            Statement::ScreenBlockStmt { location, .. } => location.as_ref(),
            Statement::ValidatorDeclaration { location, .. } => location.as_ref(),
        }
    }

    /// Call `f` on every source location recorded in this statement: its own,
    /// those of nested statements and expressions, and those of functions and
    /// classes it declares. Used to move code parsed from a plugin fragment
    /// back to the place the user wrote it.
    pub fn for_each_location_mut(&mut self, f: &mut dyn FnMut(&mut SourceLocation)) {
        if let Some(location) = self.location_mut() {
            f(location);
        }
        fn block(stmts: &mut [Statement], f: &mut dyn FnMut(&mut SourceLocation)) {
            for stmt in stmts {
                stmt.for_each_location_mut(f);
            }
        }
        match self {
            Statement::Require { condition, .. } | Statement::Ensure { condition, .. } => {
                condition.for_each_location_mut(f)
            }
            Statement::VariableDecl { initializer, .. } => {
                if let Some(init) = initializer {
                    init.for_each_location_mut(f);
                }
            }
            Statement::TypeApplyBlock { assignments, .. } => {
                for assignment in assignments {
                    if let Some(init) = &mut assignment.initializer {
                        init.for_each_location_mut(f);
                    }
                }
            }
            Statement::FunctionApplyBlock { expressions, .. }
            | Statement::MethodApplyBlock { expressions, .. }
            | Statement::PrintBlock { expressions, .. } => {
                for expr in expressions {
                    expr.for_each_location_mut(f);
                }
            }
            Statement::ConstantApplyBlock { constants, .. } => {
                for constant in constants {
                    constant.value.for_each_location_mut(f);
                }
            }
            Statement::Assignment { target, value, .. } => {
                if let AssignmentTarget::Index { index, .. } = target {
                    index.for_each_location_mut(f);
                }
                value.for_each_location_mut(f);
            }
            Statement::Print { expression, .. }
            | Statement::LaterAssignment { expression, .. }
            | Statement::Background { expression, .. } => expression.for_each_location_mut(f),
            Statement::Return { value, .. } => {
                if let Some(value) = value {
                    value.for_each_location_mut(f);
                }
            }
            Statement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                condition.for_each_location_mut(f);
                block(then_branch, f);
                if let Some(else_branch) = else_branch {
                    block(else_branch, f);
                }
            }
            Statement::Iterate {
                collection, body, ..
            } => {
                collection.for_each_location_mut(f);
                block(body, f);
            }
            Statement::RangeIterate {
                start,
                end,
                step,
                body,
                ..
            } => {
                start.for_each_location_mut(f);
                end.for_each_location_mut(f);
                if let Some(step) = step {
                    step.for_each_location_mut(f);
                }
                block(body, f);
            }
            Statement::While {
                condition, body, ..
            } => {
                condition.for_each_location_mut(f);
                block(body, f);
            }
            Statement::Test { body, .. } | Statement::StandaloneErrorHandler { body, .. } => {
                block(body, f)
            }
            Statement::Expression { expr, .. } => expr.for_each_location_mut(f),
            Statement::Error { message, .. } => message.for_each_location_mut(f),
            Statement::OnErrorBlock {
                expression,
                error_block,
                ..
            } => {
                expression.for_each_location_mut(f);
                block(error_block, f);
            }
            Statement::ScreenBlockStmt {
                watch_blocks,
                functions,
                ..
            } => {
                for watch in watch_blocks {
                    if let Some(location) = &mut watch.location {
                        f(location);
                    }
                    block(&mut watch.body, f);
                }
                for function in functions {
                    function.for_each_location_mut(f);
                }
            }
            Statement::Break { .. }
            | Statement::Continue { .. }
            | Statement::Import { .. }
            | Statement::Description { .. }
            | Statement::Spec { .. }
            | Statement::Intent { .. }
            | Statement::SourceBlock { .. }
            | Statement::FrameworkBlock { .. }
            | Statement::ResetStmt { .. }
            | Statement::BuildBlock { .. }
            | Statement::ErrorRegionStart { .. }
            | Statement::ValidatorDeclaration { .. } => {}
        }
    }
}

/// Call `f` on every statement of `statements` and on the statements nested
/// in their bodies (if / else, loops, `onError` blocks).
pub fn walk_statements(statements: &[Statement], f: &mut dyn FnMut(&Statement)) {
    for statement in statements {
        f(statement);
        match statement {
            Statement::If {
                then_branch,
                else_branch,
                ..
            } => {
                walk_statements(then_branch, f);
                if let Some(else_branch) = else_branch {
                    walk_statements(else_branch, f);
                }
            }
            Statement::Iterate { body, .. }
            | Statement::RangeIterate { body, .. }
            | Statement::While { body, .. }
            | Statement::Test { body, .. }
            | Statement::StandaloneErrorHandler { body, .. } => walk_statements(body, f),
            Statement::OnErrorBlock { error_block, .. } => walk_statements(error_block, f),
            _ => {}
        }
    }
}

impl Expression {
    /// Call `f` on every source location recorded in this expression and its
    /// subexpressions (see [`Statement::for_each_location_mut`]).
    pub fn for_each_location_mut(&mut self, f: &mut dyn FnMut(&mut SourceLocation)) {
        fn all(exprs: &mut [Expression], f: &mut dyn FnMut(&mut SourceLocation)) {
            for expr in exprs {
                expr.for_each_location_mut(f);
            }
        }
        match self {
            Expression::Literal(_) | Expression::Variable(_) => {}
            Expression::ListLiteral(items) => all(items, f),
            Expression::Binary(left, _, right, op_location) => {
                left.for_each_location_mut(f);
                if let Some(location) = op_location.0.as_mut() {
                    f(location);
                }
                right.for_each_location_mut(f);
            }
            Expression::ListAccess(left, right) => {
                left.for_each_location_mut(f);
                right.for_each_location_mut(f);
            }
            Expression::Unary(_, operand) => operand.for_each_location_mut(f),
            Expression::Call(_, arguments) => all(arguments, f),
            Expression::NamespaceCall {
                arguments,
                location,
                ..
            }
            | Expression::StaticMethodCall {
                arguments,
                location,
                ..
            }
            | Expression::ObjectCreation {
                arguments,
                location,
                ..
            }
            | Expression::BaseCall {
                arguments,
                location,
            } => {
                f(location);
                all(arguments, f);
            }
            Expression::PropertyAccess {
                object, location, ..
            } => {
                f(location);
                object.for_each_location_mut(f);
            }
            Expression::MethodCall {
                object,
                arguments,
                location,
                ..
            } => {
                f(location);
                object.for_each_location_mut(f);
                all(arguments, f);
            }
            Expression::StringInterpolation(parts) => {
                for part in parts {
                    if let StringPart::Interpolation(expr) = part {
                        expr.for_each_location_mut(f);
                    }
                }
            }
            Expression::OnError {
                expression,
                fallback,
                location,
            } => {
                f(location);
                expression.for_each_location_mut(f);
                fallback.for_each_location_mut(f);
            }
            Expression::OnErrorBlock {
                expression,
                error_handler,
                location,
            } => {
                f(location);
                expression.for_each_location_mut(f);
                for stmt in error_handler {
                    stmt.for_each_location_mut(f);
                }
            }
            Expression::ErrorVariable { location } | Expression::OrmQuery { location, .. } => {
                f(location)
            }
            Expression::Conditional {
                condition,
                then_expr,
                else_expr,
                location,
            } => {
                f(location);
                condition.for_each_location_mut(f);
                then_expr.for_each_location_mut(f);
                else_expr.for_each_location_mut(f);
            }
            Expression::StartExpression {
                expression,
                location,
            }
            | Expression::NamedArgBinding {
                value: expression,
                location,
                ..
            } => {
                f(location);
                expression.for_each_location_mut(f);
            }
            Expression::ObjectLiteral { fields, location } => {
                f(location);
                for (_, value) in fields {
                    value.for_each_location_mut(f);
                }
            }
        }
    }
}

impl Function {
    /// Call `f` on every source location in this function: its own, its
    /// parameter defaults and its body (see [`Statement::for_each_location_mut`]).
    pub fn for_each_location_mut(&mut self, f: &mut dyn FnMut(&mut SourceLocation)) {
        if let Some(location) = &mut self.location {
            f(location);
        }
        for parameter in &mut self.parameters {
            if let Some(default) = &mut parameter.default_value {
                default.for_each_location_mut(f);
            }
        }
        for stmt in &mut self.body {
            stmt.for_each_location_mut(f);
        }
    }
}

impl Class {
    /// Call `f` on every source location in this class: its own, field
    /// defaults, invariants, the constructor and every method.
    pub fn for_each_location_mut(&mut self, f: &mut dyn FnMut(&mut SourceLocation)) {
        if let Some(location) = &mut self.location {
            f(location);
        }
        for field in &mut self.fields {
            if let Some(default) = &mut field.default_value {
                default.for_each_location_mut(f);
            }
        }
        for invariant in &mut self.invariants {
            invariant.condition.for_each_location_mut(f);
        }
        if let Some(constructor) = &mut self.constructor {
            if let Some(location) = &mut constructor.location {
                f(location);
            }
            for parameter in &mut constructor.parameters {
                if let Some(default) = &mut parameter.default_value {
                    default.for_each_location_mut(f);
                }
            }
            for stmt in &mut constructor.body {
                stmt.for_each_location_mut(f);
            }
        }
        for method in &mut self.methods {
            method.for_each_location_mut(f);
        }
    }
}

// ============================================================================
// Validator block types (foundation/docs/libraries/validator.md)
// ============================================================================

/// A `validator Name:` rule set.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ValidatorBlock {
    /// The rule set's name, which is also the name of its class.
    pub name: String,
    /// `extends: Parent`.
    pub extends: Option<(String, SourceLocation)>,
    /// `check: ClassName` (a class with the capability `CheckInput`).
    pub check: Option<(String, SourceLocation)>,
    /// The `field` entries in the order written.
    pub fields: Vec<ValidatorField>,
    pub location: SourceLocation,
}

/// A `field name:` entry and its rules.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ValidatorField {
    pub name: String,
    pub rules: Vec<ValidatorRule>,
    pub location: SourceLocation,
}

/// One rule line (`min: 13`), with its optional `message:` line and, for
/// `items:`, the element rules indented under it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ValidatorRule {
    pub name: String,
    pub values: Vec<ValidatorValue>,
    pub message: Option<Vec<MessagePart>>,
    pub items: Vec<ValidatorRule>,
    pub location: SourceLocation,
}

/// A value written after a rule's colon.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum ValidatorValue {
    Text(String),
    Integer(i64),
    Number(f64),
    Boolean(bool),
    Name(String),
}

/// A piece of a `message:` text: plain text or a `{placeholder}`.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum MessagePart {
    Text(String),
    Placeholder(String),
}

// ============================================================================

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct VariableAssignment {
    pub name: String,
    pub initializer: Option<Expression>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ConstantAssignment {
    pub type_: Type,
    pub name: String,
    pub value: Expression,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ImportItem {
    /// Module name (e.g., "Math", "math.sqrt") or file path (e.g., "app/data/models.cln")
    pub name: String,
    /// Optional alias for the import
    pub alias: Option<String>,
    /// True if this is a file path import (import "path/to/file.cln")
    /// False if this is a module import (import Math)
    pub is_file_import: bool,
}

// ============================================================================
// Endpoint Test AST Types (tests: block endpoint syntax)
// ============================================================================

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum HttpMethod {
    Get,
    Post,
    Put,
    Delete,
    Patch,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct HttpTestRequest {
    pub method: HttpMethod,
    pub path: String,
    pub body: Option<Vec<(String, Expression)>>,
    pub header: Option<(String, String)>,
}

/// Comparison operator for endpoint test assertions.
/// Distinct from BinaryOperator to keep the test AST self-contained.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum HttpComparisonOp {
    Equal,
    NotEqual,
    Less,
    Greater,
    LessEqual,
    GreaterEqual,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum HttpTestAssertion {
    Status {
        op: HttpComparisonOp,
        value: i64,
    },
    JsonField {
        path: Vec<String>,
        op: HttpComparisonOp,
        value: Expression,
    },
    JsonFieldNotNull {
        path: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct EndpointTest {
    pub name: String,
    pub request: HttpTestRequest,
    pub assertions: Vec<HttpTestAssertion>,
    pub location: Option<SourceLocation>,
}

/// The two kinds of test case inside a `tests:` block.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum TestCaseKind {
    /// `"desc": expr == expected`  or  `expr == expected`
    Expression {
        test_expression: Expression,
        expected_value: Expression,
        /// The test as written (`add(2, 3) == 5`): the label of an
        /// anonymous test and the text of its output line (TST-06).
        text: String,
    },
    /// `test "name"\n    METHOD "path"\n    assertions…`
    Endpoint(EndpointTest),
    /// `"name":` followed by an indented body of statements with `assert`
    /// lines (testing.md "Test Block Syntax", TST-02).
    Body { statements: Vec<Statement> },
}

/// The function name an `assert <expression>` line is parsed into (a call
/// statement no source can write): only a test body may contain one.
pub const ASSERT_CALL: &str = "<assert>";

/// `__test_equal(tested == expected)`: a one-line test's comparison. It is
/// the comparison's result; the two sides stay readable for the
/// `__test_detail()` call that follows it (TST-06).
pub const TEST_EQUAL: &str = "__test_equal";

/// `__assert_equal(tested == expected)`: the comparison of an
/// `assert tested == expected` line, lowered like [`TEST_EQUAL`].
pub const ASSERT_EQUAL: &str = "__assert_equal";

/// `__test_detail()`: `expected <expected>, got <tested>` for the
/// comparison of the [`TEST_EQUAL`] / [`ASSERT_EQUAL`] call before it.
pub const TEST_DETAIL: &str = "__test_detail";

/// Separates a test's name (what a `cln test` filter matches) from the
/// label its output line shows, when the two differ: a named one-line test
/// is matched by its description and shown as `description: test`
/// (TST-05, TST-06). The test's export is `_test:<n>:<name>` or
/// `_test:<n>:<name>\u{1f}<label>`.
pub const TEST_LABEL_SEPARATOR: char = '\u{1f}';

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TestCase {
    pub description: Option<String>,
    pub kind: TestCaseKind,
    pub location: Option<SourceLocation>,
}

/// Attribute for framework DSL elements (e.g., @pk, @unique, @required)
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct FrameworkAttribute {
    pub name: String,          // Attribute name: "pk", "unique", "required"
    pub value: Option<String>, // Optional value: @default("value")
    pub location: Option<SourceLocation>,
}

/// Framework block container for plugin expansion
/// This is the structured form passed to plugins for DSL transformation
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct FrameworkBlock {
    pub name: String,    // Block identifier: "endpoints", "data", "component"
    pub content: String, // Raw content of the block (unparsed DSL)
    pub attributes: Vec<FrameworkAttribute>, // Optional attributes
    pub location: Option<SourceLocation>,
    /// Where `content` starts in the source file: `line` is the source line
    /// of the first content line and `column` the source column of content
    /// column 1 (the block indentation the parser stripped). `None` for
    /// blocks the compiler builds itself. Compiler-internal; never sent to
    /// plugins.
    #[serde(skip_serializing)]
    pub body_location: Option<SourceLocation>,
}

// ============================================================================
// STATE MANAGEMENT AST TYPES
// State is a first-class language concept with persistent memory, observability,
// and explicit scoping (app-level vs screen-level)
// ============================================================================

/// State scope - determines lifetime and visibility of state
#[derive(Debug, Clone, PartialEq, Eq, Hash, Copy, serde::Serialize)]
pub enum StateScope {
    App,    // Application lifetime, visible everywhere
    Screen, // Screen lifetime, visible only within screen
}

/// State block - declares persistent state variables
/// Top-level state: = app scope, state: inside screen: = screen scope
/// May optionally contain a rules: block for state invariants
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct StateBlock {
    pub declarations: Vec<StateDeclaration>,
    pub computed: Vec<ComputedDeclaration>,
    pub rules: Option<RulesBlock>, // State invariants (requires build: block)
    pub scope: StateScope,
    pub location: Option<SourceLocation>,
}

impl StateBlock {
    /// Create a new state block with no declarations, computed values, or rules.
    pub fn new(scope: StateScope, location: Option<SourceLocation>) -> Self {
        Self {
            declarations: Vec::new(),
            computed: Vec::new(),
            rules: None,
            scope,
            location,
        }
    }
}

/// Individual state declaration with type, name and initial value
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct StateDeclaration {
    pub name: String,
    pub type_: Type,
    pub initializer: Expression,
    /// True when declared inside a `private:` sub-section of a `state:` block.
    /// Private state variables may not be read or written from importing modules.
    /// See SEM005 in foundation/spec/semantic-rules.md.
    pub is_private: bool,
    pub location: Option<SourceLocation>,
}

impl StateDeclaration {
    /// Create a public state declaration.
    pub fn new(
        name: String,
        type_: Type,
        initializer: Expression,
        location: Option<SourceLocation>,
    ) -> Self {
        Self {
            name,
            type_,
            initializer,
            is_private: false,
            location,
        }
    }
}

/// Computed state declaration - derived values that auto-update when dependencies change
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ComputedDeclaration {
    pub name: String,
    pub type_: Type,
    pub body: Vec<Statement>, // Body that computes the value (must end with return)
    pub location: Option<SourceLocation>,
}

/// Watch block - react to state changes
/// Example: watch count: print("Count changed")
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct WatchBlock {
    pub targets: Vec<String>, // State variable names to watch
    pub body: Vec<Statement>, // Code to execute when state changes
    pub location: Option<SourceLocation>,
}

impl WatchBlock {
    /// Create a new watch block.
    pub fn new(
        targets: Vec<String>,
        body: Vec<Statement>,
        location: Option<SourceLocation>,
    ) -> Self {
        Self {
            targets,
            body,
            location,
        }
    }
}

/// Reset target - what to reset
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum ResetTarget {
    Variable(String), // Reset single state variable
    AllState,         // Reset all state in current scope (reset state)
}

// ============================================================================
// CONTRACT AST TYPES
// Contracts provide runtime correctness guarantees:
// - require: preconditions in functions/methods (always checked)
// - rules: state invariants (configurable via build: block)
// ============================================================================

/// A contract condition together with its source text: what a contract
/// violation message quotes (`Expression: b != 0`, `Rule: count >= 0`). The
/// condition is an [`Expression`] in the AST and the matching expression type
/// in each later stage.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct SourcedCondition<E> {
    pub condition: E,
    pub text: String,
    /// The source line the condition is written on.
    pub line: usize,
}

/// The `always:` block of a `state:` block: the state's invariants, checked
/// after every change to the file's state (decision 3.4). The last part of
/// the `state:` block.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct RulesBlock {
    pub rules: Vec<SourcedCondition<Expression>>,
    pub location: Option<SourceLocation>,
}

// ============================================================================
// END CONTRACT AST TYPES
// ============================================================================

// ============================================================================
// END STATE MANAGEMENT AST TYPES
// ============================================================================

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum FunctionModifier {
    None,
    /// A function a plugin emitted for the browser build only (typed-emission
    /// `_emit_function` flag bit 8): the expander leaves it out of server
    /// builds, so code that only the browser calls (event handler and
    /// hydration exports) never reaches the server module (gap UI-12).
    BrowserOnly,
    /// A function a plugin emitted that runs while a request is handled
    /// (typed-emission `_emit_function` flag bit 16), such as a middleware
    /// step a route handler calls: it may read request-context values like a
    /// route handler (CONC002).
    RequestHandler,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct TypeConstraint {
    pub type_parameter: String,
    pub constraint_type: Type,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Function {
    pub name: String,
    pub type_parameters: Vec<String>,
    pub type_constraints: Vec<TypeConstraint>,
    pub parameters: Vec<Parameter>,
    pub return_type: Type,
    pub body: Vec<Statement>,
    pub description: Option<String>,
    pub visibility: Visibility,
    pub modifier: FunctionModifier,
    pub location: Option<SourceLocation>,
}

impl Function {
    pub fn new(
        name: String,
        parameters: Vec<Parameter>,
        return_type: Type,
        body: Vec<Statement>,
        location: Option<SourceLocation>,
    ) -> Self {
        Self {
            name,
            type_parameters: Vec::new(),
            type_constraints: Vec::new(),
            parameters,
            return_type,
            body,
            description: None,
            visibility: Visibility::Private,
            modifier: FunctionModifier::None,
            location,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum Visibility {
    Public,
    Private,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Field {
    pub name: String,
    pub type_: Type,
    pub visibility: Visibility,
    pub is_static: bool,
    pub default_value: Option<Expression>,
}

impl Field {
    /// Create a private, non-static field with no default value.
    /// Visibility defaults to Private per the spec (2026-06-25 flip);
    /// callers that need a public field must set `visibility` explicitly
    /// after construction (the parser does this when the field appears
    /// inside a `public:` sub-section).
    pub fn new(name: String, type_: Type) -> Self {
        Self {
            name,
            type_,
            visibility: Visibility::Private,
            is_static: false,
            default_value: None,
        }
    }

    /// Create a private, non-static field with a default value.
    /// See `Field::new` for the visibility default rationale.
    pub fn new_with_default(name: String, type_: Type, default_value: Expression) -> Self {
        Self {
            name,
            type_,
            visibility: Visibility::Private,
            is_static: false,
            default_value: Some(default_value),
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Constructor {
    pub parameters: Vec<Parameter>,
    pub body: Vec<Statement>,
    pub location: Option<SourceLocation>,
}

impl Constructor {
    pub fn new(
        parameters: Vec<Parameter>,
        body: Vec<Statement>,
        location: Option<SourceLocation>,
    ) -> Self {
        Self {
            parameters,
            body,
            location,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Class {
    pub name: String,
    pub type_parameters: Vec<String>,
    pub description: Option<String>,
    pub base_class: Option<String>, // Using "is" inheritance
    pub base_class_type_args: Vec<Type>,
    pub fields: Vec<Field>,
    pub methods: Vec<Function>,
    pub constructor: Option<Constructor>,
    /// Class invariant expressions parsed from `always:` block.
    /// Each expression must evaluate to boolean.
    /// Checked after every public method call on the class (debug builds only).
    pub invariants: Vec<SourcedCondition<Expression>>,
    /// Capabilities claimed via `can C1, C2, ...` clause on the class header.
    /// Nominal — each name must resolve to a `Capability` declaration.
    /// See Clean Language Specification §Capabilities and grammar.ebnf §6.4a.
    pub capabilities: Vec<String>,
    pub location: Option<SourceLocation>,
}

impl Class {
    /// Create a bare class with no fields, methods, constructor, or invariants.
    pub fn new(name: String, location: Option<SourceLocation>) -> Self {
        Self {
            name,
            type_parameters: Vec::new(),
            description: None,
            base_class: None,
            base_class_type_args: Vec::new(),
            fields: Vec::new(),
            methods: Vec::new(),
            constructor: None,
            invariants: Vec::new(),
            capabilities: Vec::new(),
            location,
        }
    }
}

/// A capability declaration (`can Name:`). Names a contract of methods
/// that classes may claim via `can Name` on their class declaration.
/// See Clean Language Specification §Capabilities and grammar.ebnf §6.4a.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Capability {
    pub name: String,
    pub methods: Vec<CapabilityMethod>,
    pub location: Option<SourceLocation>,
}

impl Capability {
    pub fn new(name: String, location: Option<SourceLocation>) -> Self {
        Self {
            name,
            methods: Vec::new(),
            location,
        }
    }
}

/// One method entry in a capability. `default_body` is `None` for a
/// required signature (class MUST implement) and `Some(...)` for a
/// default the class inherits unless it overrides.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct CapabilityMethod {
    pub name: String,
    pub parameters: Vec<Parameter>,
    pub return_type: Type,
    pub default_body: Option<Vec<Statement>>,
    pub location: Option<SourceLocation>,
}

/// External function declaration - a function provided by the WASM host (imported)
/// These functions are declared in external: blocks and generate WASM import entries
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ExternalFunction {
    /// Function name (e.g., "_req_body_field", "_http_respond")
    pub name: String,
    /// Function parameters
    pub parameters: Vec<Parameter>,
    /// Return type (Type::Void for functions that don't return)
    pub return_type: Type,
    /// WASM import module name (defaults to "env")
    pub module: String,
    /// Source location for error reporting
    pub location: Option<SourceLocation>,
}

impl ExternalFunction {
    /// Create an external function declaration in the default `"env"` WASM module.
    pub fn new(
        name: String,
        parameters: Vec<Parameter>,
        return_type: Type,
        location: Option<SourceLocation>,
    ) -> Self {
        Self {
            name,
            parameters,
            return_type,
            module: "env".to_string(),
            location,
        }
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Program {
    pub imports: Vec<ImportItem>,
    pub plugins: Vec<String>, // Framework plugins (e.g., "frame.ui", "frame.data")
    pub statements: Vec<Statement>,
    pub functions: Vec<Function>,
    pub classes: Vec<Class>,
    /// Top-level capability declarations (`can Name:`).
    pub capabilities: Vec<Capability>,
    pub start_function: Option<Function>,
    pub tests: Vec<TestCase>,
    pub state: Option<StateBlock>,        // App-level state
    pub watch_blocks: Vec<WatchBlock>,    // Top-level watch observers
    pub screen_blocks: Vec<Statement>,    // Screen blocks with state scope
    pub externals: Vec<ExternalFunction>, // External functions (WASM imports)
    pub source_block: Option<Statement>,  // AI metadata: source: block
    pub location: Option<SourceLocation>,
}

impl Program {
    /// Create an empty program with the given source location.
    /// All collections are empty and optional fields are None.
    pub fn new(location: Option<SourceLocation>) -> Self {
        Self {
            imports: Vec::new(),
            plugins: Vec::new(),
            statements: Vec::new(),
            functions: Vec::new(),
            classes: Vec::new(),
            capabilities: Vec::new(),
            start_function: None,
            tests: Vec::new(),
            state: None,
            watch_blocks: Vec::new(),
            screen_blocks: Vec::new(),
            externals: Vec::new(),
            source_block: None,
            location,
        }
    }

    /// Create an empty program with no location information.
    pub fn empty() -> Self {
        Self::new(None)
    }
}

// Display implementations for better error messages
impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Type::Boolean => f.write_str("boolean"),
            Type::Integer => f.write_str("integer"),
            Type::Number => f.write_str("number"),
            Type::String => f.write_str("string"),
            Type::Bytes => f.write_str("bytes"),
            Type::Void => f.write_str("void"),
            // null-support - Display none type
            Type::None => f.write_str("none"),
            Type::Nullable(inner) => write!(f, "{}?", inner),
            Type::IntegerSized { bits, unsigned } => {
                if *unsigned {
                    write!(f, "integer:{bits}u")
                } else {
                    write!(f, "integer:{bits}")
                }
            }
            Type::NumberSized { bits } => write!(f, "number:{bits}"),
            // Type::Array removed - now using Type::List
            Type::List(inner, behavior) => {
                use crate::stdlib::list_behavior::behavior_to_string;
                match behavior {
                    ListBehavior::Default => write!(f, "list<{inner}>"),
                    _ => {
                        // Non-default behaviors use dot notation: list<T>.line, list<T>.unique, etc.
                        // This matches the parser's expected syntax (grammar.ebnf list_behavior).
                        let suffix = behavior_to_string(*behavior);
                        write!(f, "list<{inner}>.{suffix}")
                    }
                }
            }
            Type::Matrix(inner) => write!(f, "matrix<{inner}>"),
            Type::Pairs(key, value) => write!(f, "pairs<{key}, {value}>"),
            Type::Object(name) => write!(f, "{name}"),
            Type::Class { name, type_args } => {
                if type_args.is_empty() {
                    write!(f, "{name}")
                } else {
                    write!(f, "{name}<")?;
                    for (i, arg) in type_args.iter().enumerate() {
                        if i > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{arg}")?;
                    }
                    write!(f, ">")
                }
            }
            Type::Generic(base, args) => {
                write!(f, "{base}<")?;
                for (i, arg) in args.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{arg}")?;
                }
                write!(f, ">")
            }
            Type::TypeParameter(name) => write!(f, "{name}"),
            Type::Handler => f.write_str("handler"),
            Type::Any => f.write_str("any"),
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Integer(i) => write!(f, "{i}"),
            Value::UnsignedInteger(i) => write!(f, "{i}"),
            Value::Number(n) => write!(f, "{n}"),
            Value::String(s) => write!(f, "\"{s}\""),
            Value::Boolean(b) => write!(f, "{b}"),
            Value::List(items) => {
                write!(f, "[")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{item}")?;
                }
                write!(f, "]")
            }
            Value::Matrix(rows) => {
                write!(f, "[")?;
                for (i, row) in rows.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "[")?;
                    for (j, value) in row.iter().enumerate() {
                        if j > 0 {
                            write!(f, ", ")?;
                        }
                        write!(f, "{value}")?;
                    }
                    write!(f, "]")?;
                }
                write!(f, "]")
            }
            Value::None => write!(f, "none"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugin_origin_marker_round_trips() {
        // Format is <plugin:NAME>; parser must recover NAME exactly.
        let marker = format!(
            "{}frame.canvas{}",
            PLUGIN_ORIGIN_PREFIX, PLUGIN_ORIGIN_SUFFIX
        );
        assert_eq!(
            plugin_name_from_origin_marker(&marker),
            Some("frame.canvas")
        );
        // Not a marker at all.
        assert_eq!(plugin_name_from_origin_marker(""), None);
        assert_eq!(plugin_name_from_origin_marker("/tmp/user.cln"), None);
        // Malformed markers must not be silently accepted.
        assert_eq!(plugin_name_from_origin_marker("<plugin:>"), None);
        let block = SourceLocation {
            line: 6,
            column: 1,
            file: "/w/app:x/greet.cln".to_string(),
            byte_start: None,
            byte_end: None,
        };
        let marker = plugin_origin_marker("acme.greet", Some(&block));
        assert_eq!(plugin_name_from_origin_marker(&marker), Some("acme.greet"));
        assert_eq!(block_location_from_origin_marker(&marker), Some(block));
        assert_eq!(
            block_location_from_origin_marker(&plugin_origin_marker("acme.greet", None)),
            None
        );
        assert_eq!(
            plugin_name_from_origin_marker("<plugin:missing-suffix"),
            None
        );
    }

    #[test]
    fn synthetic_file_markers_are_recognized() {
        assert!(is_synthetic_file_marker(""));
        assert!(is_synthetic_file_marker(PLUGIN_OUTPUT_MARKER));
        assert!(is_synthetic_file_marker(LIFECYCLE_SLOT_OUTPUT_MARKER));
        assert!(is_synthetic_file_marker("plugin"));
        // Real user paths must not be treated as synthetic — otherwise the
        // stamping logic would overwrite them and destroy debug info.
        assert!(!is_synthetic_file_marker("/home/user/app.cln"));
        assert!(!is_synthetic_file_marker("src/main.cln"));
        // A plugin-origin marker is itself synthetic, but is already tagged;
        // the stamping logic keys off `is_synthetic_file_marker` for the
        // pre-stamp state so plugin markers are NOT reconsidered synthetic.
        assert!(!is_synthetic_file_marker("<plugin:frame.canvas>"));
    }

    #[test]
    fn test_ast_serialization() {
        // Test that all major AST types can be serialized to JSON

        // Test simple types
        let int_type = Type::Integer;
        let json = serde_json::to_string(&int_type).expect("test: Type::Integer must serialize");
        assert!(json.contains("Integer"));

        // Test Value
        let value = Value::Integer(42);
        let json = serde_json::to_string(&value).expect("test: Value::Integer must serialize");
        assert!(json.contains("42"));

        // Test Expression
        let expr = Expression::Literal(Value::String("test".to_string()));
        let json = serde_json::to_string(&expr).expect("test: Expression::Literal must serialize");
        assert!(json.contains("test"));

        // Test Statement
        let stmt = Statement::Return {
            value: Some(Expression::Literal(Value::Boolean(true))),
            location: None,
        };
        let json = serde_json::to_string(&stmt).expect("test: Statement::Return must serialize");
        assert!(json.contains("Return"));

        // Test Function
        let func = Function::new("test_func".to_string(), vec![], Type::Void, vec![], None);
        let json = serde_json::to_string(&func).expect("test: Function must serialize");
        assert!(json.contains("test_func"));

        // Test Program
        let program = Program {
            imports: vec![],
            plugins: vec![],
            statements: vec![],
            functions: vec![func],
            classes: vec![],
            capabilities: vec![],
            start_function: None,
            tests: vec![],
            state: None,
            watch_blocks: vec![],
            screen_blocks: vec![],
            externals: vec![],
            source_block: None,
            location: None,
        };
        let json = serde_json::to_string(&program).expect("test: Program must serialize");
        assert!(json.contains("test_func"));
        assert!(!json.is_empty());
    }
}
