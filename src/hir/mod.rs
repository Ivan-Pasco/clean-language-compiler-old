//! High-level Intermediate Representation (HIR) for Clean Language
//!
//! HIR is a desugared, validated intermediate representation that:
//! - Removes syntactic sugar and normalizes constructs
//! - Validates semantic consistency (but not types - that's Stage 5)
//! - Resolves implicit constructs to explicit forms
//! - Maintains source location information for error reporting
//! - Provides a clean interface for later stages

use crate::ast::{SourceLocation, Value};
use crate::error::CompilerError;
// HashMap import removed - not needed in HIR definitions

pub mod capability_defaults;
pub mod class_extension;
pub mod hir_builder;
pub mod later_cps;
pub mod module_scope;
pub mod named_args;
pub mod private_scope;
pub mod validation;
pub mod validator_gen;

#[cfg(test)]
pub mod tests;

/// The calls an apply block (`fn:` / `obj.method:`) expands into, by the
/// block's location. The type checker rejects such a call whose result is
/// not `void` (APB-01, batch 3: only targets with no result head an apply
/// block); each entry is taken when its statement is checked.
pub mod apply_block_sites {
    use crate::ast::SourceLocation;
    use std::cell::RefCell;
    use std::collections::HashMap;

    thread_local! {
        static SITES: RefCell<HashMap<(String, usize, usize), String>> = RefCell::new(HashMap::new());
    }

    /// Record an apply block headed by `target` at `location`.
    pub fn record(location: &SourceLocation, target: &str) {
        SITES.with(|s| {
            s.borrow_mut().insert(
                (location.file.clone(), location.line, location.column),
                target.to_string(),
            );
        });
    }

    /// The target of the apply block at `location`, if one is recorded there.
    pub fn target_at(location: &SourceLocation) -> Option<String> {
        SITES.with(|s| {
            s.borrow()
                .get(&(location.file.clone(), location.line, location.column))
                .cloned()
        })
    }
}

/// HIR Program - the root of the intermediate representation
#[derive(Debug, Clone)]
pub struct HirProgram {
    pub functions: Vec<HirFunction>,
    pub classes: Vec<HirClass>,
    pub start_function: Option<HirFunction>,
    pub imports: Vec<HirImport>,
    pub tests: Vec<HirTest>,
    /// App-level state block containing persistent state declarations
    pub state: Option<HirStateBlock>,
    /// Watch blocks for reactive state observers
    pub watch_blocks: Vec<HirWatchBlock>,
    /// External functions (WASM imports from host)
    pub externals: Vec<HirExternalFunction>,
    /// Screen blocks — each has its own local state scope (SCOPE005)
    pub screen_blocks: Vec<HirScreenBlock>,
    /// Top-level capability declarations (`can Name:`).
    /// See Clean Language Specification §Capabilities and grammar.ebnf §6.4a.
    pub capabilities: Vec<HirCapability>,
    /// `build: stripChecks = true` (or a `--release` build): the `after`
    /// and `always` contract checks are not emitted (decision 2.8, CON-12).
    pub strip_checks: bool,
    pub location: SourceLocation,
}

/// HIR Screen Block — a named UI screen with its own local state scope.
///
/// State variables declared inside a screen's `state:` section are
/// screen-local and cannot be accessed from outside this screen (SCOPE005).
#[derive(Debug, Clone)]
pub struct HirScreenBlock {
    pub name: String,
    pub state: Option<HirStateBlock>,
    pub watch_blocks: Vec<HirWatchBlock>,
    pub location: SourceLocation,
}

/// HIR External Function - a function provided by the WASM host (imported)
/// These generate WASM import entries during code generation
#[derive(Debug, Clone)]
pub struct HirExternalFunction {
    /// Function name (e.g., "_req_body_field", "_http_respond")
    pub name: String,
    /// Function parameters with types
    pub parameters: Vec<HirParameter>,
    /// Return type (HirType::Void for functions that don't return)
    pub return_type: HirType,
    /// WASM import module name (defaults to "env")
    pub module: String,
    /// Source location for error reporting
    pub location: SourceLocation,
}

/// HIR Function - normalized function representation
#[derive(Debug, Clone)]
pub struct HirFunction {
    pub name: String,
    pub parameters: Vec<HirParameter>,
    pub return_type: Option<HirType>,
    pub body: HirBlock,
    pub is_start: bool,
    /// True when declared outside a `public:` sub-section of a `functions:` block.
    /// Private functions may not be called from importing modules (SEM005).
    pub is_private: bool,
    /// When this function was declared inside a `screen Name:` block, this carries
    /// the owning screen name so the resolver can enforce SCOPE005 (allow access to
    /// that screen's state variables while resolving this function's body).
    pub owner_screen: Option<String>,
    pub location: SourceLocation,
}

/// HIR Parameter
#[derive(Debug, Clone)]
pub struct HirParameter {
    pub name: String,
    pub param_type: HirType,
    /// `.line` / `.pile` / `.unique` of a list parameter (TYP-21, TYP-22).
    pub list_behavior: crate::ast::ListBehavior,
    pub default_value: Option<HirExpression>,
    pub location: SourceLocation,
}

/// HIR Type - simplified type representation
#[derive(Debug, Clone, PartialEq)]
pub enum HirType {
    /// Primitive types
    Integer,
    Number,
    String,
    /// Binary data (decision TYP-02).
    Bytes,
    Boolean,
    Void,

    /// Precision types (from lexer precision modifiers)
    Integer8,
    Integer8u,
    Integer16,
    Integer16u,
    Integer32,
    Integer32u,
    Integer64,
    Integer64u,
    Number32,
    Number64,

    /// Generic types
    List(Box<HirType>),
    Matrix(Box<HirType>),
    Pairs(Box<HirType>, Box<HirType>),

    /// User-defined types (resolved in Stage 4)
    Named {
        name: String,
        location: SourceLocation,
    },

    /// Type inference placeholder (resolved in Stage 5)
    Inferred {
        id: usize,
        location: SourceLocation,
    },

    /// Dynamic type for JSON values and runtime-typed data
    /// Supports bracket notation with string keys (object access) or integer indices (array access)
    Any,

    /// `handler`: a reference to a function (grammar.ebnf `handler_type`).
    /// At WASM level it is the function's i32 table index.
    Handler,

    /// `T?`: a `T` or none. Every plain type rejects none
    /// (type-system.md §8), so the type checker keeps this wrapper to tell
    /// `T?` from `T`. Same WASM representation as the inner type, except for
    /// an integer, number or boolean `T`: that `T?` is a pointer to a boxed
    /// value (`is_optional_primitive`). `any?` is `any`.
    Optional(Box<HirType>),
}

/// A type parameter of a generic function: a type name of exactly one
/// uppercase letter (`T`, `K`, `V`; functions.md "Generic Functions",
/// decision FUN-03).
pub fn is_type_parameter_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!((chars.next(), chars.next()), (Some(c), None) if c.is_ascii_uppercase())
}

impl HirType {
    /// The type parameters this type names, added to `out` in order of
    /// first appearance.
    pub fn collect_type_parameters(&self, out: &mut Vec<String>) {
        match self {
            HirType::Named { name, .. } if is_type_parameter_name(name) => {
                if !out.contains(name) {
                    out.push(name.clone());
                }
            }
            HirType::List(inner) | HirType::Matrix(inner) | HirType::Optional(inner) => {
                inner.collect_type_parameters(out)
            }
            HirType::Pairs(key, value) => {
                key.collect_type_parameters(out);
                value.collect_type_parameters(out);
            }
            _ => {}
        }
    }

    /// This type with every type parameter replaced by its type in
    /// `bindings` (left as it is when unbound).
    pub fn substitute_type_parameters(
        &self,
        bindings: &std::collections::HashMap<String, HirType>,
    ) -> HirType {
        match self {
            HirType::Named { name, .. } if is_type_parameter_name(name) => {
                bindings.get(name).cloned().unwrap_or_else(|| self.clone())
            }
            HirType::List(inner) => {
                HirType::List(Box::new(inner.substitute_type_parameters(bindings)))
            }
            HirType::Matrix(inner) => {
                HirType::Matrix(Box::new(inner.substitute_type_parameters(bindings)))
            }
            HirType::Optional(inner) => {
                HirType::Optional(Box::new(inner.substitute_type_parameters(bindings)))
            }
            HirType::Pairs(key, value) => HirType::Pairs(
                Box::new(key.substitute_type_parameters(bindings)),
                Box::new(value.substitute_type_parameters(bindings)),
            ),
            other => other.clone(),
        }
    }

    /// `integer?`, `number?` or `boolean?` of any width: a pointer to a
    /// boxed value, not the representation of the plain type.
    pub fn is_optional_primitive(&self) -> bool {
        matches!(
            self,
            HirType::Optional(inner) if matches!(
                **inner,
                HirType::Integer
                    | HirType::Number
                    | HirType::Boolean
                    | HirType::Integer8
                    | HirType::Integer8u
                    | HirType::Integer16
                    | HirType::Integer16u
                    | HirType::Integer32
                    | HirType::Integer32u
                    | HirType::Integer64
                    | HirType::Integer64u
                    | HirType::Number32
                    | HirType::Number64
            )
        )
    }

    /// The type without an `Optional` wrapper (same WASM representation
    /// unless `is_optional_primitive`).
    pub fn without_optional(&self) -> &HirType {
        match self {
            HirType::Optional(inner) => inner.without_optional(),
            other => other,
        }
    }
}

/// HIR Class - normalized class representation
#[derive(Debug, Clone)]
pub struct HirClass {
    pub name: String,
    /// Generic type parameters declared on the class (e.g. `class Stack<T>`).
    /// Matches the `type_parameters` field on the AST `Class` node.
    pub type_parameters: Vec<String>,
    pub parent: Option<String>,
    pub fields: Vec<HirField>,
    pub constructor: Option<HirConstructor>,
    pub methods: Vec<HirMethod>,
    /// Invariant conditions from the `always:` block.
    /// Each expression must evaluate to boolean.
    /// Checked after every public method call on the class (debug/contracts builds).
    pub invariants: Vec<crate::ast::SourcedCondition<HirExpression>>,
    /// Capabilities claimed via the class header's `can C1, C2, ...` clause.
    /// Nominal — each name must resolve to an `HirCapability` in the program.
    /// Validation happens in the resolver (SEM011/012/013).
    pub capabilities: Vec<String>,
    pub location: SourceLocation,
}

/// HIR Capability - a nominal contract of methods that classes may claim.
/// See Clean Language Specification §Capabilities and grammar.ebnf §6.4a.
#[derive(Debug, Clone)]
pub struct HirCapability {
    pub name: String,
    pub methods: Vec<HirCapabilityMethod>,
    pub location: SourceLocation,
}

/// HIR Capability Method — one entry in a capability's method contract.
/// `default_body` is `None` for a required signature (class MUST implement)
/// and `Some(...)` for a default the class inherits unless it overrides.
#[derive(Debug, Clone)]
pub struct HirCapabilityMethod {
    pub name: String,
    pub parameters: Vec<HirParameter>,
    pub return_type: HirType,
    pub default_body: Option<HirBlock>,
    pub location: SourceLocation,
}

/// HIR Field
#[derive(Debug, Clone)]
pub struct HirField {
    pub name: String,
    pub field_type: HirType,
    pub initializer: Option<HirExpression>,
    /// True when declared outside a `public:` sub-section of a class body (SEM005).
    pub is_private: bool,
    /// Behavior modifier of a list-typed field (`list<T>.unique`, ...);
    /// `Default` otherwise. Set on every new instance.
    pub list_behavior: crate::ast::ListBehavior,
    pub location: SourceLocation,
}

/// HIR Constructor
#[derive(Debug, Clone)]
pub struct HirConstructor {
    pub parameters: Vec<HirParameter>,
    pub body: HirBlock,
    /// The source constructor has no body, so its parameters name the
    /// fields they are stored in (`constructor(integer x, integer y)`); the
    /// HIR builder generated those stores as the body. Such parameters may
    /// share a field's name (semantic-rules.md §CLASS008).
    pub stores_parameters: bool,
    /// The automatic constructor of a class that declares none (decision
    /// 2.10): it takes the fields, the parent's first, and stores them
    /// itself, so it does not run the parent's constructor.
    pub is_automatic: bool,
    pub location: SourceLocation,
}

/// HIR Method
#[derive(Debug, Clone)]
pub struct HirMethod {
    pub name: String,
    pub parameters: Vec<HirParameter>,
    pub return_type: HirType,
    pub body: HirBlock,
    /// True when declared outside a `public:` sub-section of a class `functions:` block (SEM005).
    pub is_private: bool,
    pub location: SourceLocation,
}

/// HIR Import
#[derive(Debug, Clone)]
pub struct HirImport {
    pub module_name: String,
    pub items: Option<Vec<String>>, // None = import all, Some = specific items
    /// `as` name: the module's (`Utils as U`) or the item's (`Json.decode as jd`).
    pub alias: Option<String>,
    pub location: SourceLocation,
}

/// HIR Test
#[derive(Debug, Clone)]
pub struct HirTest {
    pub name: String,
    pub description: Option<String>,
    pub body: HirBlock,
    /// An endpoint test (`test "name"` + request + checks). The compiler checks
    /// its form but `cln test` does not run it (12-testing.md).
    pub is_endpoint: bool,
    pub location: SourceLocation,
}

/// HIR State Scope - determines state variable lifetime
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum HirStateScope {
    /// App-level state: persists for the application lifetime
    App,
    /// Screen-level state: persists for the screen/component lifetime
    Screen,
}

/// HIR State Block - persistent state declarations
#[derive(Debug, Clone)]
pub struct HirStateBlock {
    pub declarations: Vec<HirStateDeclaration>,
    pub computed: Vec<HirComputedDeclaration>,
    /// The state's `always:` invariants, checked after every change to
    /// the state (decision 3.4).
    pub rules: Vec<crate::ast::SourcedCondition<HirExpression>>,
    pub scope: HirStateScope,
    pub location: SourceLocation,
}

/// HIR State Declaration - individual state variable
#[derive(Debug, Clone)]
pub struct HirStateDeclaration {
    pub name: String,
    pub state_type: HirType,
    pub initializer: HirExpression,
    /// True when declared outside a `public:` sub-section of a `state:` block (SEM005).
    pub is_private: bool,
    /// Behavior modifier of a list-typed state variable; `Default` otherwise.
    pub list_behavior: crate::ast::ListBehavior,
    pub location: SourceLocation,
}

/// HIR Computed Declaration - derived state value
#[derive(Debug, Clone)]
pub struct HirComputedDeclaration {
    pub name: String,
    pub computed_type: HirType,
    pub body: HirBlock, // Body that computes the value (must end with return)
    pub location: SourceLocation,
}

/// HIR Watch Block - reactive observer for state changes
#[derive(Debug, Clone)]
pub struct HirWatchBlock {
    pub targets: Vec<String>,
    pub body: HirBlock,
    pub location: SourceLocation,
}

/// HIR Block - sequence of statements
#[derive(Debug, Clone)]
pub struct HirBlock {
    pub statements: Vec<HirStatement>,
    pub location: SourceLocation,
}

/// HIR Statement - all statement forms, desugared
#[derive(Debug, Clone)]
pub enum HirStatement {
    /// Variable declaration with optional initialization
    VariableDeclaration {
        name: String,
        var_type: HirType,
        initializer: Option<HirExpression>,
        is_mutable: bool, // false for constants, true for variables
        location: SourceLocation,
    },

    /// Assignment (separate from declaration)
    Assignment {
        target: HirLValue,
        value: HirExpression,
        location: SourceLocation,
    },

    /// Expression statement (function calls, etc.)
    Expression {
        expression: HirExpression,
        location: SourceLocation,
    },

    /// Return statement
    Return {
        value: Option<HirExpression>,
        location: SourceLocation,
    },

    /// Conditional statement
    If {
        condition: HirExpression,
        then_branch: HirBlock,
        else_branch: Option<HirBlock>,
        location: SourceLocation,
    },

    /// For loop - desugared to iterate with iterator
    For {
        variable: String,
        iterable: HirExpression,
        body: HirBlock,
        location: SourceLocation,
    },

    /// While loop
    While {
        condition: HirExpression,
        body: HirBlock,
        location: SourceLocation,
    },

    /// Break statement - exit innermost loop
    Break { location: SourceLocation },

    /// Continue statement - skip to next iteration of innermost loop
    Continue { location: SourceLocation },

    /// Print statement
    Print {
        expression: HirExpression,
        newline: bool,
        location: SourceLocation,
    },

    /// Later assignment (async variable declaration)
    LaterAssignment {
        variable: String,
        /// The type written after `later` (ASY-01).
        declared_type: Option<HirType>,
        expression: HirExpression,
        location: SourceLocation,
    },

    /// Background statement (fire-and-forget async call)
    /// Its call is deferred to a task (`mir_builder/async_tasks.rs`).
    Background {
        expression: HirExpression,
        /// `background f() onError ...`: runs in the task when the call
        /// fails (ERR-18, ASY-04); `error` reads that failure.
        handler: Option<HirBlock>,
        location: SourceLocation,
    },

    /// Require statement - contract precondition that must be true
    /// Traps at runtime if condition is false
    Require {
        condition: HirExpression,
        /// The condition as written in the source.
        condition_text: String,
        location: SourceLocation,
    },

    /// Ensure statement - contract postcondition on the return value.
    /// `result` in the condition is a placeholder for the function's return value.
    /// Debug builds emit a WASM trap if the condition is false; release builds strip it.
    Ensure {
        condition: HirExpression,
        /// The condition as written in the source.
        condition_text: String,
        location: SourceLocation,
    },
}

/// HIR Expression - all expression forms, normalized
#[derive(Debug, Clone)]
pub enum HirExpression {
    /// Literal values
    Literal {
        value: Value,
        location: SourceLocation,
    },

    /// Variable reference
    Variable {
        name: String,
        location: SourceLocation,
    },

    /// Binary operation
    BinaryOp {
        left: Box<HirExpression>,
        op: HirBinaryOp,
        right: Box<HirExpression>,
        location: SourceLocation,
    },

    /// Unary operation
    UnaryOp {
        op: HirUnaryOp,
        operand: Box<HirExpression>,
        location: SourceLocation,
    },

    /// Function call
    Call {
        function: String,
        arguments: Vec<HirExpression>,
        location: SourceLocation,
    },

    /// Method call - always explicit with receiver
    MethodCall {
        receiver: Box<HirExpression>,
        method: String,
        arguments: Vec<HirExpression>,
        /// The label of each argument written as `name: value`, `None` for a
        /// positional one. Empty when the call has no named argument. The
        /// type checker reorders by it once the receiver's class is known.
        argument_labels: Vec<Option<String>>,
        location: SourceLocation,
    },

    /// Field access
    FieldAccess {
        object: Box<HirExpression>,
        field: String,
        location: SourceLocation,
    },

    /// Array/list indexing
    Index {
        array: Box<HirExpression>,
        index: Box<HirExpression>,
        location: SourceLocation,
    },

    /// Array literal
    Array {
        elements: Vec<HirExpression>,
        element_type: HirType, // Inferred or explicit
        location: SourceLocation,
    },

    /// Constructor call (explicit)
    Constructor {
        class_name: String,
        arguments: Vec<HirExpression>,
        location: SourceLocation,
    },

    /// Type cast (explicit type conversion)
    Cast {
        expression: Box<HirExpression>,
        target_type: HirType,
        location: SourceLocation,
    },

    /// Namespace function call (e.g., math.sin, string.length)
    NamespaceCall {
        namespace: String,
        function: String,
        arguments: Vec<HirExpression>,
        location: SourceLocation,
    },

    /// Static method call (e.g., Math.abs, compare.integer.greaterThan)
    StaticMethodCall {
        namespace: Vec<String>, // Empty for two-level, ["compare"] for three-level
        class_name: String,
        method: String,
        arguments: Vec<HirExpression>,
        location: SourceLocation,
    },

    /// Error handling expression (expression onError fallback)
    OnError {
        expression: Box<HirExpression>,
        fallback: Box<HirExpression>,
        location: SourceLocation,
    },

    /// Conditional expression (if condition then value else value)
    Conditional {
        condition: Box<HirExpression>,
        then_expr: Box<HirExpression>,
        else_expr: Box<HirExpression>,
        location: SourceLocation,
    },

    /// Base constructor call (in derived class constructors)
    BaseCall {
        arguments: Vec<HirExpression>,
        location: SourceLocation,
    },

    /// Range expression (start..end or start..=end)
    Range {
        start: Box<HirExpression>,
        end: Box<HirExpression>,
        step: Option<Box<HirExpression>>,
        inclusive: bool,
        location: SourceLocation,
    },

    /// Anonymous object literal `{ key: expr, ... }`.  Mirrors
    /// `Expression::ObjectLiteral` — see that variant for the rationale.
    /// Field values are preserved as `HirExpression`s (variables, calls,
    /// binary ops, etc.) rather than being coerced into runtime `Value`s.
    ObjectLiteral {
        fields: Vec<(Value, HirExpression)>,
        location: SourceLocation,
    },
}

/// HIR L-value (left-hand side of assignment)
#[derive(Debug, Clone)]
pub enum HirLValue {
    Variable {
        name: String,
        location: SourceLocation,
    },
    FieldAccess {
        object: Box<HirExpression>,
        field: String,
        location: SourceLocation,
    },
    Index {
        array: Box<HirExpression>,
        index: Box<HirExpression>,
        location: SourceLocation,
    },
}

/// HIR Binary operators
#[derive(Debug, Clone, PartialEq)]
pub enum HirBinaryOp {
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
    Is, // Identity comparison (same as Equal for value types)

    // Logical
    And,
    Or,

    // BOOK: null-coalescing - Null coalescing operator
    // Usage: value default fallback (returns fallback if value is null)
    NullCoalesce,

    // String operations (desugared)
    StringConcat,
}

/// HIR Unary operators
#[derive(Debug, Clone, PartialEq)]
pub enum HirUnaryOp {
    Negate, // -x
    Not,    // not x
    // BOOK: required-operator - Postfix ! assertion for null check
    Required, // x! (asserts x is not null, fails at runtime if null)
}

impl HirExpression {
    /// Get the source location of this expression
    pub fn location(&self) -> &SourceLocation {
        match self {
            HirExpression::Literal { location, .. } => location,
            HirExpression::Variable { location, .. } => location,
            HirExpression::BinaryOp { location, .. } => location,
            HirExpression::UnaryOp { location, .. } => location,
            HirExpression::Call { location, .. } => location,
            HirExpression::MethodCall { location, .. } => location,
            HirExpression::FieldAccess { location, .. } => location,
            HirExpression::Index { location, .. } => location,
            HirExpression::Array { location, .. } => location,
            HirExpression::Constructor { location, .. } => location,
            HirExpression::Cast { location, .. } => location,
            HirExpression::NamespaceCall { location, .. } => location,
            HirExpression::StaticMethodCall { location, .. } => location,
            HirExpression::OnError { location, .. } => location,
            HirExpression::Conditional { location, .. } => location,
            HirExpression::BaseCall { location, .. } => location,
            HirExpression::Range { location, .. } => location,
            HirExpression::ObjectLiteral { location, .. } => location,
        }
    }
}

/// Validation results from HIR construction
#[derive(Debug, Clone)]
pub struct HirValidationResult {
    pub hir: HirProgram,
    pub warnings: Vec<CompilerError>,
    pub type_inference_count: usize,
}
