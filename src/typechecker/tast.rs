//! Typed Abstract Syntax Tree (TAST) for Clean Language
//!
//! The TAST represents the program after type checking and inference.
//! All expressions have concrete types and all symbols are fully resolved.

use crate::ast::SourceLocation;
use crate::resolver::{GlobalSymbolTable, ScopeId, SymbolId};
use std::collections::HashMap;
use std::sync::Arc;

/// The compile-time `pattern_id` of a `text.matches()` pattern name: one
/// pattern list for `text.matches` and the validator's `match:`
/// (`src/stdlib/patterns.rs`, decisions STD-14 / STD-15).
pub fn string_match_pattern_id(name: &str) -> Option<i64> {
    crate::stdlib::patterns::pattern_id(name).map(i64::from)
}

/// SEM010 message for a pattern name that `string_match_pattern_id` rejects.
pub fn string_match_pattern_error(name: &str) -> String {
    format!(
        "Unknown pattern name '{}'. Valid patterns: {}",
        name,
        crate::stdlib::patterns::pattern_name_list()
    )
}

/// The method a type test `value is T` is resolved to (expressions.md,
/// decision 1.3): a call on `value` whose one argument is the type name as a
/// string literal (`integer`, `number`, `string`, `bytes`, `boolean`, `list`,
/// `pairs`, or a class name). Not a valid identifier, so no source call can
/// name it.
pub const TYPE_TEST_METHOD: &str = "<is>";

/// The method a read of a narrowed `any` variable is lowered to: the
/// conversion to the expression's type that the variable's type test
/// proved will succeed (type-system.md "Testing: `is`").
pub const NARROW_METHOD: &str = "<as>";

/// The core type names a type test may name (expressions.md "Comparison
/// Operators"; type-system.md "Testing: `is`").
pub const TYPE_TEST_CORE_TYPES: [&str; 7] = [
    "integer", "number", "string", "bytes", "boolean", "list", "pairs",
];

/// The native runtime function that copies a `list<integer>` into a new
/// `list<number>` (`src/stdlib/list_class.rs`). The type checker wraps a
/// `list<integer>` value stored where a `list<number>` is expected in a call
/// to it.
pub const LIST_WIDEN_F64: &str = "__list_widen_f64";

/// The native runtime function that copies a `list<integer:32>` (4-byte
/// elements: the results of runtime functions) into a new `list<integer>`
/// (8-byte elements, decision 2.9).
pub const LIST_WIDEN_I64: &str = "__list_widen_i64";

/// The native runtime function that copies a `list<integer>` (8-byte i64
/// elements) into a new `list<number>`.
pub const LIST_WIDEN_I64_F64: &str = "__list_widen_i64_f64";

/// The native runtime functions that copy a list of plain elements into a new
/// `list<any>` whose elements are boxed (`src/stdlib/list_class.rs`). The
/// type checker wraps a `list<integer>`, `list<boolean>`, `list<string>`,
/// `list<number>` or `list<integer:64>` value stored where a `list<any>` is
/// expected in a call to the one for its element type.
pub const LIST_TO_ANY_INTEGER: &str = "__list_to_any_integer";
pub const LIST_TO_ANY_BOOLEAN: &str = "__list_to_any_boolean";
pub const LIST_TO_ANY_STRING: &str = "__list_to_any_string";
pub const LIST_TO_ANY_NUMBER: &str = "__list_to_any_number";
pub const LIST_TO_ANY_INTEGER64: &str = "__list_to_any_integer64";

/// The conversion the type checker wraps around a value stored into an
/// optional primitive (`integer?`, `number?`, `boolean?` and their sized
/// forms): a plain value is boxed, and an `any` or another optional
/// primitive is converted (type-system.md §8, "Representation"). The call
/// has the target `T?` as its type.
pub const OPTIONAL_BOX: &str = "__optional_box";

/// A value stored into a `number:32` (decision TYP-05): the runtime function
/// of this name rounds it to 32-bit precision and raises "<value> does not
/// fit in number:32" when it is beyond the 32-bit range.
pub const NUMBER_FIT_32: &str = "__number_fit_32";

/// The runtime functions of the `bytes` type (decision TYP-02,
/// type-system.md "The bytes type"). The type checker turns each `bytes`
/// operation into a call to one of them; the MIR builder lowers the call by
/// name (`src/stdlib/bytes_class.rs`).
pub const BYTES_FROM_LIST: &str = "bytes.fromList";
/// `text.toBytes()`: the UTF-8 encoding of a string.
pub const BYTES_OF_TEXT: &str = "bytes.ofText";
pub const BYTES_LENGTH: &str = "bytes.length";
/// `data[i]`.
pub const BYTES_AT: &str = "bytes.at";
pub const BYTES_SLICE: &str = "bytes.slice";
pub const BYTES_TO_LIST: &str = "bytes.toList";
pub const BYTES_TO_TEXT: &str = "bytes.toText";
/// `a == b` on two `bytes` values.
pub const BYTES_EQUAL: &str = "bytes.equal";

/// Whether `name` is one of the runtime functions of the `bytes` type.
pub fn is_bytes_function(name: &str) -> bool {
    matches!(
        name,
        BYTES_FROM_LIST
            | BYTES_OF_TEXT
            | BYTES_LENGTH
            | BYTES_AT
            | BYTES_SLICE
            | BYTES_TO_LIST
            | BYTES_TO_TEXT
            | BYTES_EQUAL
    )
}

/// The name prefix of the checks the type checker wraps around a value
/// stored into a sized integer whose range does not contain every value of
/// the value's type (`integer:8 small = count` is
/// `small = __integer_fit_8(count)`). The MIR builder lowers the call to the
/// runtime check of the same name
/// (`src/codegen/native_stdlib/type_conversions.rs`, `INTEGER_FIT_TARGETS`),
/// which raises "<value> does not fit in <type>".
pub const INTEGER_FIT_PREFIX: &str = "__integer_fit_";

/// `.toInteger()` of text stored straight into an `integer:32u`: the type
/// checker calls this converter instead, which accepts up to 4294967295.
pub const STRING_TO_U32: &str = "__string_to_u32";

/// `.toInteger()` of text stored straight into an `integer:64u`: accepts up
/// to 18446744073709551615.
pub const STRING_TO_U64: &str = "__string_to_u64";

/// `.toInteger()` of text stored straight into an `integer:64`: the type
/// checker calls the 64-bit parser (`__string_to_int64`) instead of the
/// 32-bit `string.toInteger`.
pub const STRING_TO_I64: &str = "__string_to_int64";

/// Type-checked program representation
#[derive(Debug, Clone)]
pub struct TastProgram {
    pub functions: Vec<TastFunction>,
    pub classes: Vec<TastClass>,
    pub start_function: Option<TastFunction>,
    pub tests: Vec<TastTest>,
    pub state: Option<TastStateBlock>,
    /// Top-level watch blocks (reactive state observers)
    pub watch_blocks: Vec<TastWatchBlock>,
    pub type_env: HashMap<SymbolId, ConcreteType>,
    pub location: SourceLocation,
    /// Symbol table with all symbols (builtins + user-defined)
    /// Used by MIR builder for dynamic SymbolId resolution
    pub symbol_table: Arc<GlobalSymbolTable>,
    /// External functions (WASM imports from host)
    pub externals: Vec<TastExternalFunction>,
    /// Per-class capability vtable descriptors, forwarded verbatim from the
    /// resolver. Keyed by (class SymbolId, capability SymbolId), value is a
    /// vec with one entry per method slot of the capability — Some(method
    /// SymbolId) if the class implements it, None if it inherits the
    /// capability's default. Consumed by MIR to build the runtime dispatch
    /// table. See Clean Language Specification §Capabilities.
    pub vtable_descriptors: HashMap<(SymbolId, SymbolId), Vec<Option<SymbolId>>>,
}

/// Type-checked external function (WASM import)
#[derive(Debug, Clone, PartialEq)]
pub struct TastExternalFunction {
    pub name: String,
    pub parameters: Vec<TastParameter>,
    pub return_type: ConcreteType,
    pub module: String,
    pub location: SourceLocation,
}

/// Type-checked function with full type information
#[derive(Debug, Clone, PartialEq)]
pub struct TastFunction {
    pub symbol_id: SymbolId,
    pub name: String,
    pub parameters: Vec<TastParameter>,
    pub return_type: ConcreteType,
    pub body: TastBlock,
    pub generic_params: Vec<TypeParameter>,
    pub constraints: Vec<TypeConstraint>,
    pub is_background: bool,
    pub is_static: bool,
    pub visibility: Visibility,
    pub location: SourceLocation,
}

/// Type-checked function parameter
#[derive(Debug, Clone, PartialEq)]
pub struct TastParameter {
    pub symbol_id: SymbolId,
    pub name: String,
    pub param_type: ConcreteType,
    pub default_value: Option<TastExpression>,
    pub is_variadic: bool,
    pub location: SourceLocation,
}

/// Type-checked class definition
#[derive(Debug, Clone, PartialEq)]
pub struct TastClass {
    pub symbol_id: SymbolId,
    pub name: String,
    pub fields: Vec<TastField>,
    pub methods: Vec<TastFunction>,
    pub constructors: Vec<TastFunction>,
    pub parent_class: Option<SymbolId>,
    pub visibility: Visibility,
    /// Type-checked invariant conditions from the `always:` block.
    /// Each expression has been verified to be of boolean type.
    pub invariants: Vec<crate::ast::SourcedCondition<TastExpression>>,
    pub location: SourceLocation,
}

/// Type-checked class field
#[derive(Debug, Clone, PartialEq)]
pub struct TastField {
    pub symbol_id: SymbolId,
    pub name: String,
    pub field_type: ConcreteType,
    pub default_value: Option<TastExpression>,
    pub is_static: bool,
    pub visibility: Visibility,
    pub location: SourceLocation,
}

/// Type-checked block of statements
#[derive(Debug, Clone, PartialEq)]
pub struct TastBlock {
    pub statements: Vec<TastStatement>,
    pub scope_id: ScopeId,
    pub return_type: ConcreteType,
    pub location: SourceLocation,
}

/// Type-checked statement
#[derive(Debug, Clone, PartialEq)]
pub enum TastStatement {
    Expression {
        expression: TastExpression,
        location: SourceLocation,
    },
    VariableDeclaration {
        symbol_id: SymbolId,
        name: String,
        var_type: ConcreteType,
        initializer: Option<TastExpression>,
        is_mutable: bool,
        location: SourceLocation,
    },
    Assignment {
        target: TastExpression,
        value: TastExpression,
        location: SourceLocation,
    },
    Return {
        value: Option<TastExpression>,
        return_type: ConcreteType,
        location: SourceLocation,
    },
    If {
        condition: TastExpression,
        then_block: TastBlock,
        else_block: Option<TastBlock>,
        result_type: ConcreteType,
        location: SourceLocation,
    },
    For {
        iterator: SymbolId,
        iterator_name: String, // Variable name for the iterator
        iterable: TastExpression,
        body: TastBlock,
        location: SourceLocation,
    },
    While {
        condition: TastExpression,
        body: TastBlock,
        location: SourceLocation,
    },
    Break {
        location: SourceLocation,
    },
    Continue {
        location: SourceLocation,
    },
    Print {
        expression: TastExpression,
        newline: bool,
        location: SourceLocation,
    },
    LaterAssignment {
        variable: String,
        symbol_id: SymbolId,
        expression: TastExpression,
        location: SourceLocation,
    },
    /// Background statement (fire-and-forget async call).
    /// Its call is deferred to a task (`mir_builder/async_tasks.rs`).
    Background {
        expression: TastExpression,
        /// The `onError` handler run in the task when the call fails
        /// (ERR-18, ASY-04).
        handler: Option<TastBlock>,
        location: SourceLocation,
    },
    /// Require statement - contract precondition that must be true
    /// Traps at runtime if condition is false
    Require {
        condition: TastExpression,
        /// The condition as written in the source.
        condition_text: String,
        location: SourceLocation,
    },

    /// Ensure statement - contract postcondition on the return value.
    /// `result` in the condition refers to the function's return value.
    /// Debug builds emit a WASM trap if the condition is false; release builds strip it.
    Ensure {
        condition: TastExpression,
        /// The condition as written in the source.
        condition_text: String,
        location: SourceLocation,
    },
}

impl TastStatement {
    /// Where the statement is in the source.
    pub fn location(&self) -> &SourceLocation {
        match self {
            TastStatement::Expression { location, .. }
            | TastStatement::VariableDeclaration { location, .. }
            | TastStatement::Assignment { location, .. }
            | TastStatement::Return { location, .. }
            | TastStatement::If { location, .. }
            | TastStatement::For { location, .. }
            | TastStatement::While { location, .. }
            | TastStatement::Break { location }
            | TastStatement::Continue { location }
            | TastStatement::Print { location, .. }
            | TastStatement::LaterAssignment { location, .. }
            | TastStatement::Background { location, .. }
            | TastStatement::Require { location, .. }
            | TastStatement::Ensure { location, .. } => location,
        }
    }
}

/// Type-checked expression with concrete type
#[derive(Debug, Clone, PartialEq)]
pub struct TastExpression {
    pub kind: TastExpressionKind,
    pub expr_type: ConcreteType,
    pub location: SourceLocation,
}

/// Type-checked expression kinds
#[derive(Debug, Clone, PartialEq)]
pub enum TastExpressionKind {
    Literal {
        value: TastLiteral,
    },
    Variable {
        symbol_id: SymbolId,
        name: String,
    },
    BinaryOperation {
        operator: BinaryOperator,
        left: Box<TastExpression>,
        right: Box<TastExpression>,
    },
    UnaryOperation {
        operator: UnaryOperator,
        operand: Box<TastExpression>,
    },
    FunctionCall {
        function: Box<TastExpression>,
        arguments: Vec<TastExpression>,
        type_args: Vec<ConcreteType>,
    },
    MethodCall {
        receiver: Box<TastExpression>,
        method_name: String,
        method_symbol: SymbolId,
        arguments: Vec<TastExpression>,
        type_args: Vec<ConcreteType>,
    },
    StaticMethodCall {
        class_name: String,
        method_name: String,
        method_symbol: SymbolId,
        arguments: Vec<TastExpression>,
        type_args: Vec<ConcreteType>,
    },
    PropertyAccess {
        object: Box<TastExpression>,
        property_name: String,
        property_symbol: SymbolId,
    },
    ArrayLiteral {
        elements: Vec<TastExpression>,
        element_type: ConcreteType,
    },
    ArrayAccess {
        array: Box<TastExpression>,
        index: Box<TastExpression>,
    },
    ObjectLiteral {
        fields: Vec<TastObjectField>,
    },
    OnError {
        expression: Box<TastExpression>,
        fallback: Box<TastExpression>,
    },
    Conditional {
        condition: Box<TastExpression>,
        then_expr: Box<TastExpression>,
        else_expr: Box<TastExpression>,
    },
    BaseCall {
        parent_class_symbol_id: SymbolId,
        arguments: Vec<TastExpression>,
    },
    Range {
        start: Box<TastExpression>,
        end: Box<TastExpression>,
        step: Option<Box<TastExpression>>,
        inclusive: bool,
    },
}

/// Type-checked literal values
#[derive(Debug, Clone, PartialEq)]
pub enum TastLiteral {
    Integer(i64),
    Number(f64),
    String(String),
    Boolean(bool),
    Null,
}

/// Type-checked object field
#[derive(Debug, Clone, PartialEq)]
pub struct TastObjectField {
    pub key: String,
    pub value: TastExpression,
    pub location: SourceLocation,
}

/// Type-checked test definition
#[derive(Debug, Clone, PartialEq)]
pub struct TastTest {
    pub name: String,
    pub body: TastBlock,
    /// An endpoint test (`test "name"` + request + checks). The compiler checks
    /// its form but `cln test` does not run it (12-testing.md).
    pub is_endpoint: bool,
    pub is_background: bool,
    pub location: SourceLocation,
}

/// Type-checked state block
#[derive(Debug, Clone, PartialEq)]
pub struct TastStateBlock {
    pub declarations: Vec<TastStateDeclaration>,
    /// Computed (derived) state declarations whose bodies have been type-checked
    pub computed: Vec<TastComputedDeclaration>,
    /// The state's `always:` invariants, checked after every change to the state (decision 3.4)
    pub rules: Vec<crate::ast::SourcedCondition<TastExpression>>,
    pub location: SourceLocation,
}

/// Type-checked computed state declaration.
///
/// A computed declaration derives its value by executing `body`, which must end
/// with a `return` statement whose type matches `computed_type`.
///
/// Runtime note: the runtime is responsible for tracking which mutable state
/// variables are read during body execution and invalidating the cached result
/// when any of those variables change.
#[derive(Debug, Clone, PartialEq)]
pub struct TastComputedDeclaration {
    /// Symbol ID under which the computed value is visible as a read-only variable
    pub symbol_id: crate::resolver::SymbolId,
    pub name: String,
    pub computed_type: ConcreteType,
    /// Fully type-checked body; must terminate with a `Return` statement
    pub body: TastBlock,
    pub location: SourceLocation,
}

/// Type-checked watch block.
///
/// Each target name has been resolved to a SymbolId at parse time; the body
/// has been type-checked for correctness. The body does not need a return
/// value — it is executed purely for its side effects.
///
/// Runtime note: the runtime is responsible for hooking into state mutations
/// and invoking watch block bodies whenever a watched variable is written.
#[derive(Debug, Clone, PartialEq)]
pub struct TastWatchBlock {
    /// Names of the watched state variables (for diagnostics / code generation)
    pub targets: Vec<String>,
    /// Fully type-checked handler body
    pub body: TastBlock,
    pub location: SourceLocation,
}

/// Type-checked state declaration
#[derive(Debug, Clone, PartialEq)]
pub struct TastStateDeclaration {
    pub symbol_id: SymbolId,
    pub name: String,
    pub state_type: ConcreteType,
    pub initializer: TastExpression,
    pub location: SourceLocation,
}

/// Concrete type after type inference
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ConcreteType {
    /// Built-in primitive types
    Integer,
    Number,
    String,
    /// Binary data (decision TYP-02): an i32 pointer to a length-prefixed
    /// buffer, the layout of a string without the UTF-8 rule.
    Bytes,
    Boolean,
    Null,
    Undefined,

    /// Precision integer types (bits: 8/16/32/64, unsigned: true/false)
    IntegerSized {
        bits: u8,
        unsigned: bool,
    },
    /// Precision number types (bits: 32/64)
    NumberSized {
        bits: u8,
    },

    /// Array type with element type
    Array(Box<ConcreteType>),

    /// Matrix type with element type (2D array)
    Matrix(Box<ConcreteType>),

    /// Pairs type with key and value types
    Pairs(Box<ConcreteType>, Box<ConcreteType>),

    /// Function type
    Function {
        parameters: Vec<ConcreteType>,
        return_type: Box<ConcreteType>,
        is_background: bool,
    },

    /// Class type
    Class {
        symbol_id: SymbolId,
        type_args: Vec<ConcreteType>,
    },

    /// Interface type
    Interface {
        symbol_id: SymbolId,
        type_args: Vec<ConcreteType>,
    },

    /// Union type (sum type)
    Union(Vec<ConcreteType>),

    /// Generic type parameter
    Generic {
        name: String,
        bounds: Vec<ConcreteType>,
    },

    /// Unknown type (for error recovery)
    Unknown,

    /// Namespace type (for namespace identifiers like 'math', 'string')
    Namespace,

    /// Any type - dynamically typed value with runtime type tag
    /// Used for generic type erasure and dynamic typing scenarios
    /// At runtime: boxed value with [tag:i32][value1:i32][value2:i32] layout
    Any,

    /// `handler`: a reference to a function of any signature. At the WASM
    /// level it is the function's i32 table index.
    Handler,

    /// Optional type — inferred when a function has any `return none` path alongside
    /// non-none return paths.  At the WASM level the representation is identical to
    /// the inner type; `none` maps to 0/null pointer.  The wrapper is purely a
    /// compile-time safety annotation that forces the caller to guard the value with
    /// `default`, `!` or `if … == none` before using it in a non-optional context.
    Optional(Box<ConcreteType>),
}

/// Generic type parameter
#[derive(Debug, Clone, PartialEq)]
pub struct TypeParameter {
    pub name: String,
    pub bounds: Vec<ConcreteType>,
    pub default: Option<ConcreteType>,
    pub location: SourceLocation,
}

/// Type constraint for type inference
#[derive(Debug, Clone, PartialEq)]
pub enum TypeConstraint {
    /// Two types must be equal
    Equality {
        left: ConcreteType,
        right: ConcreteType,
        location: SourceLocation,
    },

    /// Left type must be subtype of right type
    Subtype {
        subtype: ConcreteType,
        supertype: ConcreteType,
        location: SourceLocation,
        /// Where the value is stored; picks the code of a `T?` used as a
        /// `T` (decision 1.10, gap TYP-11).
        role: AssignRole,
    },
}

/// Where a value checked by a `Subtype` constraint is stored.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum AssignRole {
    /// A declaration initializer or an assignment to `name` (SEM001).
    Assignment { name: Option<String> },
    /// Argument `index` (1-based) of a call to `function` (SEM016).
    Argument {
        function: String,
        index: usize,
        parameter: Option<String>,
    },
    /// A value returned from `function` (SEM015).
    Return { function: String },
    /// Any other slot: a list item, a field initializer, an operand.
    #[default]
    Other,
}

/// Binary operators with type information
#[derive(Debug, Clone, PartialEq)]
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
    LessThan,
    LessThanOrEqual,
    GreaterThan,
    GreaterThanOrEqual,
    Is, // Identity comparison (same as Equal for value types)

    // Logical
    And,
    Or,

    // BOOK: null-coalescing - Null coalescing operator
    // Usage: value default fallback (returns fallback if value is null)
    NullCoalesce,

    // String
    Concatenate,
}

/// Unary operators with type information
#[derive(Debug, Clone, PartialEq)]
pub enum UnaryOperator {
    Negate,
    Not,
    // BOOK: required-operator - Postfix ! assertion for null check
    Required,
}

/// Visibility modifiers
#[derive(Debug, Clone, PartialEq)]
pub enum Visibility {
    Public,
    Private,
}

impl ConcreteType {
    /// Plain `integer`: a 64-bit signed integer (type-system.md §2,
    /// convergence decision 2.9). `integer:64` is the same type.
    /// `ConcreteType::Integer` is the explicit 32-bit form (`integer:32`,
    /// and `integer:8`/`integer:16`, which share its representation); the
    /// compiler also gives it to literals that fit in 32 bits and to the
    /// results of runtime functions that count in 32 bits (`length()`,
    /// `indexOf()`), which widen to `integer` wherever they meet one.
    pub const INTEGER: ConcreteType = ConcreteType::IntegerSized {
        bits: 64,
        unsigned: false,
    };

    /// True for plain `integer` (`integer:64`).
    pub fn is_integer64(&self) -> bool {
        matches!(
            self,
            ConcreteType::IntegerSized {
                bits: 64,
                unsigned: false
            }
        )
    }

    /// True for every signed integer the language treats as `integer`
    /// in a value position: plain `integer` and the 32-bit form.
    pub fn is_signed_integer(&self) -> bool {
        matches!(self, ConcreteType::Integer) || self.is_integer64()
    }

    /// Check if this type is assignable to another type
    pub fn is_assignable_to(&self, other: &ConcreteType) -> bool {
        match (self, other) {
            // Exact type match
            (a, b) if a == b => true,

            // Integer can be assigned to Number (implicit widening)
            (ConcreteType::Integer, ConcreteType::Number) => true,

            // Plain `integer` (64-bit) and every sized integer convert to
            // each other; a value that may not fit is checked at run time
            // (`__integer_fit_<type>`, type-system.md §6).
            (t, ConcreteType::IntegerSized { .. }) if t.is_integer64() => true,
            (ConcreteType::IntegerSized { .. }, t) if t.is_integer64() => true,

            // Sized integers assignable to base Integer and Number
            (ConcreteType::IntegerSized { .. }, ConcreteType::Integer) => true,
            (ConcreteType::IntegerSized { .. }, ConcreteType::Number) => true,
            (ConcreteType::Integer, ConcreteType::IntegerSized { .. }) => true,

            // Sized integers assignable to wider sized integers of the same signedness.
            // spec/type-system.md §5: "integer:N → integer:M (M >= N, same signedness) YES"
            // spec/type-system.md §5 Disallowed: "integer:8 signed → integer:8u unsigned — Signedness mismatch"
            (
                ConcreteType::IntegerSized {
                    bits: b1,
                    unsigned: u1,
                },
                ConcreteType::IntegerSized {
                    bits: b2,
                    unsigned: u2,
                },
            ) if b1 <= b2 && u1 == u2 => true,

            // Sized numbers assignable to base Number
            (ConcreteType::NumberSized { .. }, ConcreteType::Number) => true,
            (ConcreteType::Number, ConcreteType::NumberSized { .. }) => true,

            // Sized numbers assignable to wider sized numbers
            (ConcreteType::NumberSized { bits: b1 }, ConcreteType::NumberSized { bits: b2 })
                if b1 <= b2 =>
            {
                true
            }

            // Integer can be assigned to sized number
            (ConcreteType::Integer, ConcreteType::NumberSized { .. }) => true,
            (ConcreteType::IntegerSized { .. }, ConcreteType::NumberSized { .. }) => true,

            // Null can be assigned to any type (nullable types)
            (ConcreteType::Null, _) => true,

            // Array covariance (if element types are assignable)
            (ConcreteType::Array(a), ConcreteType::Array(b)) => a.is_assignable_to(b),

            // Matrix covariance (if element types are assignable)
            (ConcreteType::Matrix(a), ConcreteType::Matrix(b)) => a.is_assignable_to(b),

            // Array<Array<T>> is assignable to Matrix<T> (2D array literal assigned to matrix var)
            (ConcreteType::Array(outer), ConcreteType::Matrix(element_type)) => {
                if let ConcreteType::Array(inner) = outer.as_ref() {
                    inner.is_assignable_to(element_type)
                } else {
                    false
                }
            }

            // Matrix<T> is assignable to Array<Array<T>>
            (ConcreteType::Matrix(element_type), ConcreteType::Array(outer)) => {
                if let ConcreteType::Array(inner) = outer.as_ref() {
                    element_type.is_assignable_to(inner)
                } else {
                    false
                }
            }

            // Function type compatibility
            (
                ConcreteType::Function {
                    parameters: p1,
                    return_type: r1,
                    is_background: a1,
                },
                ConcreteType::Function {
                    parameters: p2,
                    return_type: r2,
                    is_background: a2,
                },
            ) => {
                a1 == a2 &&
                p1.len() == p2.len() &&
                p1.iter().zip(p2.iter()).all(|(t1, t2)| t2.is_assignable_to(t1)) && // contravariant
                r1.is_assignable_to(r2) // covariant
            }

            // A `handler` holds a reference to a function of any signature.
            (ConcreteType::Function { .. }, ConcreteType::Handler) => true,

            // Union types (can assign to union if assignable to any member)
            (t, ConcreteType::Union(types)) => types.iter().any(|ut| t.is_assignable_to(ut)),

            // Union types on left (can assign from union if all members are assignable to target)
            (ConcreteType::Union(types), t) => types.iter().all(|ut| ut.is_assignable_to(t)),

            // Unknown type is assignable to anything (for error recovery)
            (ConcreteType::Unknown, _) | (_, ConcreteType::Unknown) => true,

            // Any type is the dynamic escape hatch — assignable to and from anything
            (ConcreteType::Any, _) | (_, ConcreteType::Any) => true,

            // Optional(T) is assignable to Optional(U) if T is assignable to U
            (ConcreteType::Optional(a), ConcreteType::Optional(b)) => a.is_assignable_to(b),

            // A definite value T satisfies an Optional(T) slot (subtype relation)
            (t, ConcreteType::Optional(inner)) => t.is_assignable_to(inner),

            // Optional(T) is not assignable to a non-optional T (guarded access required)
            (ConcreteType::Optional(_), _) => false,

            // Nothing else is assignable
            _ => false,
        }
    }

    /// Get the common supertype of two types
    pub fn common_supertype(&self, other: &ConcreteType) -> ConcreteType {
        if self == other {
            return self.clone();
        }

        match (self, other) {
            // Integer and Number -> Number
            (ConcreteType::Integer, ConcreteType::Number)
            | (ConcreteType::Number, ConcreteType::Integer) => ConcreteType::Number,

            // Sized integer + Integer -> wider type
            (ConcreteType::IntegerSized { bits, unsigned }, ConcreteType::Integer)
            | (ConcreteType::Integer, ConcreteType::IntegerSized { bits, unsigned }) => {
                ConcreteType::IntegerSized {
                    bits: *bits,
                    unsigned: *unsigned,
                }
            }

            // Sized integer + Number -> Number
            (ConcreteType::IntegerSized { .. }, ConcreteType::Number)
            | (ConcreteType::Number, ConcreteType::IntegerSized { .. }) => ConcreteType::Number,

            // Sized number + Number -> wider
            (ConcreteType::NumberSized { bits }, ConcreteType::Number)
            | (ConcreteType::Number, ConcreteType::NumberSized { bits }) => {
                ConcreteType::NumberSized { bits: *bits }
            }

            // Two sized integers -> wider
            (
                ConcreteType::IntegerSized {
                    bits: b1,
                    unsigned: u1,
                },
                ConcreteType::IntegerSized {
                    bits: b2,
                    unsigned: u2,
                },
            ) => ConcreteType::IntegerSized {
                bits: *b1.max(b2),
                unsigned: *u1 && *u2,
            },

            // Two sized numbers -> wider
            (ConcreteType::NumberSized { bits: b1 }, ConcreteType::NumberSized { bits: b2 }) => {
                ConcreteType::NumberSized { bits: *b1.max(b2) }
            }

            // Array types with compatible elements
            (ConcreteType::Array(a), ConcreteType::Array(b)) => {
                ConcreteType::Array(Box::new(a.common_supertype(b)))
            }

            // Matrix types with compatible elements
            (ConcreteType::Matrix(a), ConcreteType::Matrix(b)) => {
                ConcreteType::Matrix(Box::new(a.common_supertype(b)))
            }

            // Optional + Optional -> Optional of common supertype
            (ConcreteType::Optional(a), ConcreteType::Optional(b)) => {
                ConcreteType::Optional(Box::new(a.common_supertype(b)))
            }

            // T + Optional(T) or Optional(T) + T -> Optional(T)
            (t, ConcreteType::Optional(inner)) | (ConcreteType::Optional(inner), t) => {
                ConcreteType::Optional(Box::new(t.common_supertype(inner)))
            }

            // Different types -> Union
            _ => ConcreteType::Union(vec![self.clone(), other.clone()]),
        }
    }

    /// Check if this is a numeric type
    pub fn is_numeric(&self) -> bool {
        match self {
            ConcreteType::Integer
            | ConcreteType::Number
            | ConcreteType::IntegerSized { .. }
            | ConcreteType::NumberSized { .. } => true,
            // Delegate into Optional so Optional(integer) is still numeric
            ConcreteType::Optional(inner) => inner.is_numeric(),
            _ => false,
        }
    }
}

impl ConcreteType {
    /// An `integer`, `number` or `boolean` of any width.
    pub fn is_primitive_value(&self) -> bool {
        matches!(
            self,
            ConcreteType::Integer
                | ConcreteType::IntegerSized { .. }
                | ConcreteType::Number
                | ConcreteType::NumberSized { .. }
                | ConcreteType::Boolean
        )
    }

    /// The `T` of an optional primitive `T?`. Such a value is a pointer to a
    /// boxed `T` (the boxed-any layout), `0` for none (type-system.md §8).
    pub fn optional_primitive(&self) -> Option<&ConcreteType> {
        match self {
            ConcreteType::Optional(inner) if inner.is_primitive_value() => Some(inner),
            _ => None,
        }
    }
}

impl ConcreteType {
    /// The type as it is written in Clean source (`list<string>`, `User?`),
    /// naming classes through `symbol_table`, for diagnostics.
    pub fn source_name(&self, symbol_table: Option<&crate::resolver::GlobalSymbolTable>) -> String {
        let name = |id: &SymbolId| {
            symbol_table
                .and_then(|st| st.get_symbol(*id).map(|s| s.name.clone()))
                .unwrap_or_else(|| format!("#{}", id.0))
        };
        let args = |type_args: &[ConcreteType]| {
            if type_args.is_empty() {
                String::new()
            } else {
                let list = type_args
                    .iter()
                    .map(|t| t.source_name(symbol_table))
                    .collect::<Vec<_>>()
                    .join(", ");
                format!("<{}>", list)
            }
        };
        match self {
            ConcreteType::Null => "none".to_string(),
            ConcreteType::Array(element) => format!("list<{}>", element.source_name(symbol_table)),
            ConcreteType::Matrix(element) => {
                format!("matrix<{}>", element.source_name(symbol_table))
            }
            ConcreteType::Pairs(key, value) => format!(
                "pairs<{}, {}>",
                key.source_name(symbol_table),
                value.source_name(symbol_table)
            ),
            ConcreteType::Class {
                symbol_id,
                type_args,
            }
            | ConcreteType::Interface {
                symbol_id,
                type_args,
            } => format!("{}{}", name(symbol_id), args(type_args)),
            ConcreteType::Optional(inner) => format!("{}?", inner.source_name(symbol_table)),
            other => other.to_string(),
        }
    }
}

impl std::fmt::Display for ConcreteType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConcreteType::Integer => write!(f, "integer"),
            ConcreteType::Number => write!(f, "number"),
            // Plain `integer` is 64-bit; `integer:64` names the same type.
            ConcreteType::IntegerSized {
                bits: 64,
                unsigned: false,
            } => write!(f, "integer"),
            ConcreteType::IntegerSized { bits, unsigned } => {
                if *unsigned {
                    write!(f, "integer:{}u", bits)
                } else {
                    write!(f, "integer:{}", bits)
                }
            }
            ConcreteType::NumberSized { bits } => write!(f, "number:{}", bits),
            ConcreteType::String => write!(f, "string"),
            ConcreteType::Bytes => write!(f, "bytes"),
            ConcreteType::Boolean => write!(f, "boolean"),
            ConcreteType::Null => write!(f, "none"),
            ConcreteType::Undefined => write!(f, "undefined"),
            ConcreteType::Array(element_type) => write!(f, "Array<{}>", element_type),
            ConcreteType::Matrix(element_type) => write!(f, "Matrix<{}>", element_type),
            ConcreteType::Pairs(key_type, value_type) => {
                write!(f, "Pairs<{}, {}>", key_type, value_type)
            }
            ConcreteType::Function {
                parameters,
                return_type,
                is_background,
            } => {
                let async_str = if *is_background { "async " } else { "" };
                let params = parameters
                    .iter()
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(f, "{}({}) -> {}", async_str, params, return_type)
            }
            ConcreteType::Class {
                symbol_id,
                type_args,
            } => {
                if type_args.is_empty() {
                    write!(f, "Class#{}", symbol_id.0)
                } else {
                    let args = type_args
                        .iter()
                        .map(|t| t.to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    write!(f, "Class#{}<{}>", symbol_id.0, args)
                }
            }
            ConcreteType::Interface {
                symbol_id,
                type_args,
            } => {
                if type_args.is_empty() {
                    write!(f, "Interface#{}", symbol_id.0)
                } else {
                    let args = type_args
                        .iter()
                        .map(|t| t.to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    write!(f, "Interface#{}<{}>", symbol_id.0, args)
                }
            }
            ConcreteType::Union(types) => {
                let types_str = types
                    .iter()
                    .map(|t| t.to_string())
                    .collect::<Vec<_>>()
                    .join(" | ");
                write!(f, "{}", types_str)
            }
            ConcreteType::Generic { name, bounds } => {
                if bounds.is_empty() {
                    write!(f, "{}", name)
                } else {
                    let bounds_str = bounds
                        .iter()
                        .map(|b| b.to_string())
                        .collect::<Vec<_>>()
                        .join(" + ");
                    write!(f, "{}: {}", name, bounds_str)
                }
            }
            ConcreteType::Unknown => write!(f, "?"),
            ConcreteType::Namespace => write!(f, "namespace"),
            ConcreteType::Any => write!(f, "any"),
            ConcreteType::Handler => write!(f, "handler"),
            ConcreteType::Optional(inner) => write!(f, "{}?", inner),
        }
    }
}

/// Methods that change a list or pairs value in place (`items.add(x)`,
/// `items.set(i, x)`, `ages.remove(key)`). A call on a state variable is a
/// change of that state: it runs the variable's `watch` blocks (decision
/// STA-10), and a computed body may not make one (STA-14).
pub fn is_in_place_method(method: &str) -> bool {
    matches!(
        method,
        "add"
            | "push"
            | "insert"
            | "set"
            | "remove"
            | "removeLast"
            | "pop"
            | "clear"
            | "unshift"
            | "fill"
    )
}
