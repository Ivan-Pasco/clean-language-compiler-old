//! MIR Type Definitions
//!
//! Defines the core types and structures for the Medium-level Intermediate Representation.
//! MIR is designed to be optimization-friendly while maintaining type safety.

use crate::ast::SourceLocation;
use crate::resolver::SymbolId;
use crate::typechecker::tast::ConcreteType;
use std::collections::{BTreeMap, HashMap};
use std::fmt;

/// Unique identifier for basic blocks
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BasicBlockId(pub usize);

/// Unique identifier for SSA values
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ValueId(pub usize);

/// Complete MIR program representation.
///
/// The maps below use `BTreeMap` instead of `HashMap` so codegen iterates
/// them in a deterministic (SymbolId-sorted) order. Rust's default `HashMap`
/// hasher is randomized per-process — iterating produces different orders
/// on every recompile, and downstream codegen ends up laying out user
/// functions at different WASM indices each build. That flakes into
/// runtime failures whenever a specific layout happens to hit an OOB
/// (this is the mechanism behind CODEGEN-STRING-ARG-ALIAS-JSONGET's
/// intermittent tasks_list_page trap).
///
/// `SymbolId` derives `Ord` for this to work.
#[derive(Debug, Clone)]
pub struct MirProgram {
    /// All functions in the program (sorted by SymbolId).
    pub functions: BTreeMap<SymbolId, MirFunction>,

    /// Global variables and constants (sorted by SymbolId).
    pub globals: BTreeMap<SymbolId, MirGlobal>,

    /// String literals pool
    pub string_pool: Vec<String>,

    /// Entry point function (start function)
    pub entry_point: Option<SymbolId>,

    /// Mapping from SymbolId to function name for ALL functions
    /// (builtins + user-defined). Used by code generator to resolve function
    /// calls. Sorted by SymbolId for deterministic iteration.
    pub symbol_name_map: BTreeMap<SymbolId, String>,

    /// External functions (WASM imports from host)
    /// These generate import entries during code generation
    pub externals: Vec<MirExternalFunction>,

    /// Test functions lowered from `tests:` blocks.
    /// Each entry is (SymbolId of the `__test_*` function, human-readable test name).
    /// Consumed by the codegen phase to emit the `_run_tests` exported function.
    pub test_functions: Vec<(crate::resolver::SymbolId, String)>,

    /// Runtime class-id assigned to each user class. Written into every
    /// instance's object header at construction and read by capability
    /// dispatch at call sites. See helpers.rs::OBJECT_HEADER_SIZE.
    pub class_ids: BTreeMap<crate::resolver::SymbolId, u32>,

    /// Per-capability-method dispatch table. Keyed by (capability SymbolId,
    /// slot_index), value is the sorted list of (class_id, method function
    /// SymbolId) pairs — one entry per class that conforms to the capability.
    /// Consumed by the `CallCapability` codegen path to emit the class-id
    /// switch that routes to the correct concrete method.
    pub capability_dispatch:
        BTreeMap<(crate::resolver::SymbolId, usize), Vec<(u32, crate::resolver::SymbolId)>>,

    /// Class-id → SymbolId of that class's `__json_tree_ClassName` builder.
    /// Codegen emits `__json_tree_instance` from it: the runtime switch over
    /// an instance's header that builds the JSON object of its own class.
    pub class_json_trees: BTreeMap<u32, crate::resolver::SymbolId>,

    /// `any` → class conversions, by the name of the runtime function MIR
    /// calls for each (`__any_to_instance_ClassName`). Codegen emits each
    /// as `__any_to_instance` followed by a check that the instance's class
    /// is one of `class_ids`, raising `message` otherwise.
    pub instance_conversions: BTreeMap<String, InstanceConversion>,
}

/// One `any` → class conversion of [`MirProgram::instance_conversions`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstanceConversion {
    /// The error raised when the instance has another class.
    pub message: String,
    /// The class-ids an instance of the target type can have: the class and
    /// its subclasses, or the classes that conform to a capability.
    pub class_ids: Vec<u32>,
}

/// MIR External Function - a function provided by the WASM host (imported)
#[derive(Debug, Clone)]
pub struct MirExternalFunction {
    /// Function name (e.g., "_req_body_field", "_http_respond")
    pub name: String,

    /// Function parameters with types
    pub parameters: Vec<MirParameter>,

    /// Return type (MirType::Void for functions that don't return)
    pub return_type: MirType,

    /// WASM import module name (defaults to "env")
    pub module: String,

    /// Source location for debugging
    pub location: SourceLocation,
}

/// Separates the class name from the member name in the internal name of a
/// class method or constructor (`Counter::bump`). No source identifier
/// contains it, so a member never shares a name with a top-level function,
/// a screen function (`Screen.render`) or a runtime function.
pub const CLASS_MEMBER_SEPARATOR: &str = "::";

/// The internal name of a class method or constructor.
pub fn class_member_name(class_name: &str, member_name: &str) -> String {
    format!("{class_name}{CLASS_MEMBER_SEPARATOR}{member_name}")
}

/// MIR function representation
#[derive(Debug, Clone)]
pub struct MirFunction {
    /// Original symbol ID from TAST
    pub symbol_id: SymbolId,

    /// Function name. Class methods and constructors carry their class
    /// (`class_member_name`); see `source_name` for the name in the source.
    pub name: String,

    /// Function parameters
    pub parameters: Vec<MirParameter>,

    /// Return type
    pub return_type: MirType,

    /// Basic blocks that make up this function
    pub blocks: HashMap<BasicBlockId, MirBasicBlock>,

    /// Entry basic block
    pub entry_block: BasicBlockId,

    /// Local variables (including temporaries)
    pub locals: HashMap<ValueId, MirLocal>,

    /// Next value ID for SSA form
    pub next_value_id: usize,

    /// Next basic block ID
    pub next_block_id: usize,

    /// Merge block of every source `if` statement, keyed by the block whose
    /// Branch terminator tests the condition. The MIR builder records it when
    /// it lowers the `if`, so codegen does not have to recover the merge from
    /// the shape of the CFG. For an `if` without `else` the merge is the
    /// Branch's false target.
    pub if_merges: HashMap<BasicBlockId, BasicBlockId>,

    /// Function attributes
    pub attributes: MirFunctionAttributes,

    /// Source location for debugging
    pub location: SourceLocation,
}

impl MirFunction {
    /// The name the function has in the source: a class member's name
    /// without its class, any other function's name.
    pub fn source_name(&self) -> &str {
        match self.name.rsplit_once(CLASS_MEMBER_SEPARATOR) {
            Some((_, member)) => member,
            None => &self.name,
        }
    }
}

/// MIR function parameter
#[derive(Debug, Clone)]
pub struct MirParameter {
    /// Parameter value ID
    pub value_id: ValueId,

    /// Parameter name
    pub name: String,

    /// Parameter type
    pub param_type: MirType,

    /// Source location
    pub location: SourceLocation,
}

/// MIR local variable
#[derive(Debug, Clone)]
pub struct MirLocal {
    /// Variable name (for debugging)
    pub name: Option<String>,

    /// Variable type
    pub local_type: MirType,

    /// Whether this local is mutable
    pub is_mutable: bool,

    /// Source location
    pub location: SourceLocation,
}

/// MIR global variable or constant
#[derive(Debug, Clone)]
pub struct MirGlobal {
    /// Global symbol ID
    pub symbol_id: SymbolId,

    /// Global name
    pub name: String,

    /// Global type
    pub global_type: MirType,

    /// Initial value (for constants)
    pub initializer: Option<MirConstant>,

    /// Whether this global is mutable
    pub is_mutable: bool,

    /// Source location
    pub location: SourceLocation,
}

/// MIR basic block
#[derive(Debug, Clone)]
pub struct MirBasicBlock {
    /// Unique block identifier
    pub id: BasicBlockId,

    /// Block label (for debugging)
    pub label: Option<String>,

    /// Instructions in this block
    pub instructions: Vec<MirInstruction>,

    /// Block terminator instruction
    pub terminator: MirTerminator,

    /// Source location
    pub location: SourceLocation,
}

/// MIR instruction
#[derive(Debug, Clone)]
pub struct MirInstruction {
    /// Destination value (None for side-effect only instructions)
    pub dest: Option<ValueId>,

    /// Instruction operation
    pub operation: MirOperation,

    /// Source location for debugging
    pub location: SourceLocation,
}

/// MIR operation types
#[derive(Debug, Clone)]
pub enum MirOperation {
    /// Load from memory: dest = *src
    Load { source: MirOperand },

    /// Store to memory: *dest = src
    Store {
        destination: MirOperand,
        value: MirOperand,
    },

    /// Binary arithmetic/logical operation
    BinaryOp {
        op: MirBinaryOp,
        left: MirOperand,
        right: MirOperand,
    },

    /// Unary operation
    UnaryOp { op: MirUnaryOp, operand: MirOperand },

    /// Type conversion/cast
    Cast {
        value: MirOperand,
        target_type: MirType,
    },

    /// Function call
    Call {
        function: MirOperand,
        arguments: Vec<MirOperand>,
    },

    /// Call of a class method that a subclass overrides: the method of the
    /// receiver's own class runs (15-classes-and-objects.md "Method
    /// Overriding"). `arguments[0]` is the receiver. Each entry of
    /// `overrides` names an overriding method and the class-ids of the
    /// classes whose instances run it; an instance of any other class runs
    /// `method`, the method bound to the receiver's declared type.
    CallVirtual {
        method: SymbolId,
        overrides: Vec<(SymbolId, Vec<u32>)>,
        arguments: Vec<MirOperand>,
    },

    /// Dynamic dispatch call on a capability-typed receiver.
    ///
    /// `capability_symbol` is the SymbolId of the capability declaration
    /// (e.g. `Draw`). `slot_index` is the position of the method within
    /// that capability's method list. `receiver` is the object whose
    /// class_id (at offset 0 of its instance header) determines which
    /// concrete method runs.
    ///
    /// Lowered to a class-id switch that calls the correct per-class
    /// method implementation, filled in using the resolver's
    /// `vtable_descriptors` map.
    ///
    /// See Clean Language Specification §Capabilities and grammar.ebnf §6.4a.
    CallCapability {
        receiver: MirOperand,
        capability_symbol: SymbolId,
        slot_index: usize,
        arguments: Vec<MirOperand>,
    },

    /// Array/structure element access
    GetElementPtr {
        base: MirOperand,
        indices: Vec<MirOperand>,
        /// True for array access (needs 16-byte header offset), false for struct field access
        is_array: bool,
    },

    /// Allocate local memory
    Alloca { size: MirOperand, alignment: u32 },

    /// Copy value
    Copy { source: MirOperand },

    /// Phi node for SSA form
    Phi {
        incoming: Vec<(BasicBlockId, MirOperand)>,
    },

    /// A `later` binding whose expression is not a call: the value is
    /// already computed, so the binding is a copy. (A call is deferred to a
    /// task — `mir_builder/async_tasks.rs`.)
    AsyncAssign { source: MirOperand },

    /// After a call that may raise: when an `error(...)` raised inside an
    /// `onError` region is unwinding (the pending flag is set), leave the
    /// innermost region of this function — branch to its exit block
    /// `region_exit` — or, outside any region, return the zero value of the
    /// function's type so the caller's check continues the unwinding.
    ErrorCheck { region_exit: Option<BasicBlockId> },

    /// Box a value into an `any` type with runtime type tag
    /// Memory layout: [tag:i32][value1:i32][value2:i32] = 12 bytes
    BoxAny {
        /// The value to box
        value: MirOperand,
        /// The type tag to use
        type_tag: AnyTypeTag,
        /// The source type (needed for f64 handling)
        source_type: MirType,
    },

    /// Convert an `any` value to string with proper type dispatch
    /// Reads the type tag and calls the appropriate toString function
    AnyToString {
        /// The boxed any value
        value: MirOperand,
    },

    /// Unbox an `any` value to its i32 representation
    UnboxAnyToI32 {
        /// The boxed any value
        value: MirOperand,
    },

    /// Unbox an `any` value to an `integer:64` (i64)
    UnboxAnyToI64 {
        /// The boxed any value
        value: MirOperand,
    },

    /// Unbox an `any` value to its f64 representation
    UnboxAnyToF64 {
        /// The boxed any value
        value: MirOperand,
    },

    /// Unbox an `any` value to a boolean (i32 0/1): a boolean as is, a
    /// number or integer when non-zero, a string when "true" or "1"
    UnboxAnyToBoolean {
        /// The boxed any value
        value: MirOperand,
    },

    /// A conversion into, out of or between optional primitives
    /// (`integer?`, `number?`, `boolean?` and their sized forms). Such a
    /// value is a pointer to a boxed-any block holding the plain value, `0`
    /// for none (type-system.md §8, "Representation").
    OptionalConvert {
        value: MirOperand,
        conversion: OptionalConversion,
    },

    /// Select instruction (ternary): result = condition ? true_value : false_value
    /// Maps to WASM's `select` instruction
    Select {
        /// Condition (i32 boolean)
        condition: MirOperand,
        /// Value to use if condition is true (non-zero)
        true_value: MirOperand,
        /// Value to use if condition is false (zero)
        false_value: MirOperand,
    },

    /// Access a field on an Any (JSON object) value by string key
    /// Generates a call to __json_get_field(any_ptr, key_ptr, key_len)
    /// Returns Any (pointer to field value or null if not found)
    AnyGetField {
        /// The boxed any value (JSON object pointer)
        object: MirOperand,
        /// The field key (string pointer)
        key: MirOperand,
    },

    /// Access an element on an Any (JSON array) value by integer index
    /// Generates a call to __json_get_index(any_ptr, index)
    /// Returns Any (pointer to element or null if out of bounds)
    AnyGetIndex {
        /// The boxed any value (JSON array pointer)
        array: MirOperand,
        /// The integer index
        index: MirOperand,
    },

    /// Load from a global variable
    /// Generates WASM global.get instruction
    GlobalLoad {
        /// Symbol ID of the global variable
        global_id: SymbolId,
        /// Type of the global (needed for proper WASM type)
        global_type: MirType,
    },

    /// Store to a global variable
    /// Generates WASM global.set instruction
    GlobalStore {
        /// Symbol ID of the global variable
        global_id: SymbolId,
        /// Value to store
        value: MirOperand,
        /// Type of the global (needed for proper WASM type)
        global_type: MirType,
    },

    /// Short-circuit logical `and` / `or`.
    ///
    /// The rhs is evaluated only when the lhs cannot already determine
    /// the result. Codegen emits a WASM `if (result i32) … else … end`
    /// — the rhs instructions are inlined into the branch that runs
    /// when the lhs DOES NOT short-circuit, so any boundary-guarded
    /// or side-effectful sub-expression on the rhs is skipped exactly
    /// when the spec says it should be.
    ///
    /// Layout (for `and`):
    ///   load lhs
    ///   if (result i32)
    ///     <rhs_instructions>      ;; runs only when lhs is true
    ///     load rhs_value
    ///   else
    ///     i32.const 0             ;; short-circuit constant
    ///   end
    ///
    /// `or` flips the arms: the constant arm pushes `1` and the rhs
    /// arm runs in the else branch.
    LogicalShortCircuit {
        /// `true` for `and`, `false` for `or`.
        is_and: bool,
        /// Already-evaluated left-hand operand (boolean i32).
        lhs: MirOperand,
        /// MIR instructions that compute the rhs value. They are
        /// inlined into the WASM `if`'s rhs arm at codegen time so
        /// they only run when the lhs cannot short-circuit.
        rhs_instructions: Vec<MirInstruction>,
        /// The value the rhs_instructions ultimately produce. Loaded
        /// after rhs_instructions complete in the rhs arm.
        rhs_value: MirOperand,
    },
}

/// MIR terminator instructions (end basic blocks)
#[derive(Debug, Clone)]
pub enum MirTerminator {
    /// Unconditional jump
    Jump { target: BasicBlockId },

    /// Conditional branch
    Branch {
        condition: MirOperand,
        true_block: BasicBlockId,
        false_block: BasicBlockId,
    },

    /// Return from function
    Return { value: Option<MirOperand> },

    /// Unreachable code (placeholder for void functions)
    Unreachable,

    /// Trap: explicit contract violation (require/rules failure)
    /// Unlike Unreachable, this ALWAYS generates WASM unreachable instruction
    Trap,
}

/// MIR operand (source of operations)
#[derive(Debug, Clone)]
pub enum MirOperand {
    /// SSA value reference
    Value(ValueId),

    /// Constant value
    Constant(MirConstant),

    /// Function reference
    Function(SymbolId),

    /// Named function (for stdlib namespace functions like math.max, string.length)
    /// Stores both the name and SymbolId since SymbolId(0) is shared by all namespace functions
    NamedFunction { name: String, symbol_id: SymbolId },
}

/// MIR constant values
#[derive(Debug, Clone)]
pub enum MirConstant {
    /// 32-bit integer constant — default integer literal type. Maps to `i32.const` in WASM.
    /// The `i64` payload is for convenience during the lex/parse phase; codegen narrows to i32.
    Integer(i64),

    /// 64-bit integer constant — used when the destination slot is `integer:64`. Maps to
    /// `i64.const` in WASM, preserving the full signed-64 range. Routed at MIR-build time
    /// by `convert_literal` when the typechecker tags the literal's expression with
    /// `ConcreteType::IntegerSized { bits: 64, unsigned: false }`. Without this variant, large
    /// i64 literals get truncated to i32 by `load_constant`.
    Integer64(i64),

    /// Floating point constant
    Float(f64),

    /// Boolean constant
    Boolean(bool),

    /// String constant (index into string pool)
    String(usize),

    /// Null pointer
    Null,

    /// Undefined value
    Undefined,
}

/// MIR type system (simplified from TAST)
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum MirType {
    /// Void type (no value)
    Void,

    /// Integer types with explicit bit width
    I8,
    I16,
    I32,
    I64,

    /// Unsigned integer types
    U8,
    U16,
    U32,
    U64,

    /// Floating point types
    F32,
    F64,

    /// Boolean type
    Bool,

    /// Pointer type
    Ptr(Box<MirType>),

    /// Function type
    Function {
        parameters: Vec<MirType>,
        return_type: Box<MirType>,
    },

    /// Any type - boxed value with runtime type tag
    /// Memory layout: [tag:i32][value1:i32][value2:i32] = 12 bytes
    /// Tag values: 0=Null, 1=Integer, 2=Boolean, 3=Number, 4=String, 5=List, 6=Object
    /// For Number (f64): bits are split across value1 (low) and value2 (high)
    /// Represented as i32 pointer to boxed structure in memory
    Any,
}

/// The MIR function giving the `toString()` of a class instance of any
/// class of the program (`MirBuilder::build_instance_to_string`): what
/// `print`, interpolation and the text of a collection use for an instance.
pub const INSTANCE_TO_STRING: &str = "__instance_to_string";

/// The codegen runtime function (class_json.rs) replacing every boxed class
/// instance in an `any` with the string of its `toString()`.
pub const TEXT_NORMALIZE: &str = "__text_normalize";

/// High half of the word every class instance starts with (the object
/// header, MEMORY_MODEL.md "Class instance"). The low half is the class-id.
/// As an `i32` the mark is negative, so a header can never be mistaken for
/// the non-negative `count` that starts a JSON-tree object (BOXED_ANY_ABI
/// §3.3): a tag-6 box whose payload begins with the mark holds a class
/// instance.
pub const CLASS_HEADER_MARK: u32 = 0xC1A5_0000;

/// Mask selecting the mark half of an object header.
pub const CLASS_HEADER_MARK_MASK: u32 = 0xFFFF_0000;

/// Largest class-id that fits in the header's low half.
pub const MAX_CLASS_ID: u32 = 0xFFFF;

/// The object-header word of an instance of the class with `class_id`.
pub fn class_header_word(class_id: u32) -> i32 {
    debug_assert!(
        class_id <= MAX_CLASS_ID,
        "class-id {class_id} exceeds the header"
    );
    (CLASS_HEADER_MARK | (class_id & MAX_CLASS_ID)) as i32
}

/// Type tags for boxed `any` values
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum AnyTypeTag {
    Null = 0,
    Integer = 1,
    Boolean = 2,
    Number = 3,
    String = 4,
    List = 5,
    Object = 6,
    /// A `bytes` value (decision TYP-02): the payload is its pointer.
    Bytes = 7,
}

impl AnyTypeTag {
    /// Get the tag value as i32 for WASM
    pub fn as_i32(self) -> i32 {
        self as i32
    }
}

/// The conversions of `MirOperation::OptionalConvert`. `target` is the MIR
/// type of the plain `T` of the optional primitive `T?`.
#[derive(Debug, Clone, PartialEq)]
pub enum OptionalConversion {
    /// A plain integer, number or boolean (any width) → `T?`: the value is
    /// converted to `T` and boxed.
    Box { target: MirType },
    /// An `any` or another optional primitive → `T?`: none for a null
    /// pointer or a null box, otherwise the value converted to `T` (as an
    /// `any` converts to `T`) and boxed.
    FromAny { target: MirType },
    /// `T?` → `T`: the boxed value, `0` / `0.0` / `false` for none (callers
    /// test for none first: `!`, `default`, `==`).
    Unbox { target: MirType },
    /// `T?` → a boxed-any for JSON code: the box itself, or a fresh null box
    /// for none (hosts never read a 0 pointer as a box, BOXED_ANY_ABI §6).
    ToJson,
}

/// Binary operations in MIR
#[derive(Debug, Clone, PartialEq)]
pub enum MirBinaryOp {
    // Arithmetic. `Add`, `Sub` and `Mul` wrap on integers; they are the
    // compiler's own arithmetic (addresses, counters, the range loop step
    // whose wrap it detects).
    Add,
    Sub,
    Mul,
    // The source operators `+`, `-`, `*`: on integers (`integer`,
    // `integer:64`) a result outside the type's range raises the catchable
    // error "integer overflow"; on numbers they are IEEE arithmetic.
    CheckedAdd,
    CheckedSub,
    CheckedMul,
    Div,
    Rem,

    // Logical (boolean operands, lowered to i32.and / i32.or)
    And,
    Or,

    // Comparison (produce boolean)
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

/// Unary operations in MIR
#[derive(Debug, Clone, PartialEq)]
pub enum MirUnaryOp {
    /// Arithmetic negation
    Neg,

    /// Logical negation
    Not,

    // BOOK: required-operator - Postfix ! assertion for null check
    /// Required assertion - asserts value is not null at runtime
    Required,
}

/// Function attributes
#[derive(Debug, Clone, Default)]
pub struct MirFunctionAttributes {
    /// Function is the entry point
    pub entry_point: bool,

    /// Function is exported
    pub exported: bool,
}

impl MirType {
    /// Convert from TAST ConcreteType to MIR type
    pub fn from_concrete_type(concrete_type: &ConcreteType) -> Self {
        match concrete_type {
            ConcreteType::Integer => MirType::I32,
            ConcreteType::Number => MirType::F64,
            // `bytes` is a pointer to a length-prefixed buffer (TYP-02).
            ConcreteType::Bytes => MirType::Ptr(Box::new(MirType::U8)),
            // Precision integer types → appropriate WASM integer sizes
            ConcreteType::IntegerSized {
                bits: 8,
                unsigned: false,
            } => MirType::I8,
            ConcreteType::IntegerSized {
                bits: 8,
                unsigned: true,
            } => MirType::U8,
            ConcreteType::IntegerSized {
                bits: 16,
                unsigned: false,
            } => MirType::I16,
            ConcreteType::IntegerSized {
                bits: 16,
                unsigned: true,
            } => MirType::U16,
            ConcreteType::IntegerSized {
                bits: 32,
                unsigned: false,
            } => MirType::I32,
            ConcreteType::IntegerSized {
                bits: 32,
                unsigned: true,
            } => MirType::U32,
            ConcreteType::IntegerSized {
                bits: 64,
                unsigned: false,
            } => MirType::I64,
            ConcreteType::IntegerSized {
                bits: 64,
                unsigned: true,
            } => MirType::U64,
            ConcreteType::IntegerSized { .. } => MirType::I32, // fallback for other sizes
            // Precision number types → appropriate WASM float sizes
            ConcreteType::NumberSized { bits: 32 } => MirType::F32,
            ConcreteType::NumberSized { bits: 64 } => MirType::F64,
            ConcreteType::NumberSized { .. } => MirType::F64, // fallback
            ConcreteType::String => MirType::Ptr(Box::new(MirType::I8)), // Strings are i32 pointer to [len|content] - use Ptr(I8) for consistent type tracking with string literals
            ConcreteType::Boolean => MirType::Bool,
            ConcreteType::Null => MirType::Ptr(Box::new(MirType::Void)),
            ConcreteType::Undefined => MirType::Void,
            ConcreteType::Array(element_type) => {
                // Dynamic arrays as pointer to elements
                MirType::Ptr(Box::new(Self::from_concrete_type(element_type)))
            }
            ConcreteType::Function {
                parameters,
                return_type,
                ..
            } => MirType::Function {
                parameters: parameters.iter().map(Self::from_concrete_type).collect(),
                return_type: Box::new(Self::from_concrete_type(return_type)),
            },
            // A capability value is the instance pointer of a conforming class.
            ConcreteType::Class { .. } | ConcreteType::Interface { .. } => {
                // NOTE: Classes as i32 pointer in WASM (heap-allocated objects)
                // Cannot use Ptr(Void) because codegen treats that as void return type
                MirType::I32
            }
            ConcreteType::Pairs(_, _) => {
                // NOTE: Pairs as i32 pointer in WASM (heap-allocated map structure)
                // Similar to Class - cannot use Ptr(Void) as it becomes void return type
                MirType::I32
            }
            ConcreteType::Matrix(_) => {
                // NOTE: Matrix as i32 pointer in WASM (heap-allocated 2D array)
                // Similar to Class and Pairs - i32 pointer representation
                MirType::I32
            }
            ConcreteType::Generic { name, .. } => {
                // Generic types that haven't been resolved should be void for function returns
                // This handles cases like start() which may have unresolved generic return types
                if name == "0" {
                    MirType::Void
                } else {
                    MirType::Any // Unresolved generics → Any (boxed at runtime)
                }
            }
            ConcreteType::Any => MirType::Any, // Boxed any type with runtime type tag
            // A function's table index.
            ConcreteType::Handler => MirType::I32,
            // An optional primitive (`integer?`, `number?`, `boolean?`) is a
            // pointer to a boxed value, 0 for none (type-system.md §8): the
            // boxed-any layout, so it is an `any` restricted to its type.
            ConcreteType::Optional(inner) if inner.is_primitive_value() => MirType::Any,
            // Every other `T?` has the representation of `T`; none is the
            // null pointer.
            ConcreteType::Optional(inner) => Self::from_concrete_type(inner),
            _ => MirType::Any, // Fallback for complex types → Any (avoids Ptr(Void) ambiguity)
        }
    }
}

impl fmt::Display for MirType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MirType::Void => write!(f, "void"),
            MirType::I8 => write!(f, "i8"),
            MirType::I16 => write!(f, "i16"),
            MirType::I32 => write!(f, "i32"),
            MirType::I64 => write!(f, "i64"),
            MirType::U8 => write!(f, "u8"),
            MirType::U16 => write!(f, "u16"),
            MirType::U32 => write!(f, "u32"),
            MirType::U64 => write!(f, "u64"),
            MirType::F32 => write!(f, "f32"),
            MirType::F64 => write!(f, "f64"),
            MirType::Bool => write!(f, "bool"),
            MirType::Ptr(inner) => write!(f, "{}*", inner),
            MirType::Function {
                parameters,
                return_type,
            } => {
                let params = parameters
                    .iter()
                    .map(|p| p.to_string())
                    .collect::<Vec<_>>()
                    .join(", ");
                write!(f, "({}) -> {}", params, return_type)
            }
            MirType::Any => write!(f, "any"),
        }
    }
}

impl fmt::Display for BasicBlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "bb{}", self.0)
    }
}

impl fmt::Display for ValueId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "%{}", self.0)
    }
}
