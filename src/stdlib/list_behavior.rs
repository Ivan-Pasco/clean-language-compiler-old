use crate::ast::ListBehavior;
use crate::codegen::native_stdlib::HEAP_PTR_GLOBAL;
use crate::codegen::CodeGenerator;
use crate::error::CompilerError;
use crate::stdlib::{register_stdlib_function, register_stdlib_function_with_locals};
use crate::types::WasmType;
use wasm_encoder::{BlockType, Instruction, MemArg, ValType};

/// List behavior implementation for Clean Language
/// Handles different list behaviors: line (FIFO), pile (LIFO), unique (set)
///
/// List Header Layout (16 bytes):
/// - Offset 0: Size (i32) - current number of elements
/// - Offset 4: Capacity (i32) - allocated capacity
/// - Offset 8: Data (i32) - address of the elements (offset 16 of a new
///   list; a growing list moves them, never the header)
/// - Offset 12: Behavior (i32) - behavior flags
#[derive(Default)]
pub struct ListBehaviorManager;

// Behavior flag bits
pub(crate) const BEHAVIOR_LINE: i32 = 0x01; // FIFO queue behavior
pub(crate) const BEHAVIOR_PILE: i32 = 0x02; // LIFO stack behavior
pub(crate) const BEHAVIOR_UNIQUE: i32 = 0x04; // Unique elements only

/// Pushes an i32 that is non-zero when `remove()` / `peek()` act on the FRONT
/// of the list whose pointer is in `list_local`, and zero when they act on
/// the back (spec 04-type-system.md, Behavior Type Syntax): `.line` takes the
/// front; `.unique` without `.pile` takes its default position, the front;
/// `.pile` and a plain list take the back.
pub(crate) fn front_access_condition(list_local: u32) -> Vec<Instruction<'static>> {
    let flags = || MemArg {
        offset: 12,
        align: 2,
        memory_index: 0,
    };
    vec![
        Instruction::LocalGet(list_local),
        Instruction::I32Load(flags()),
        Instruction::I32Const(BEHAVIOR_LINE),
        Instruction::I32And,
        Instruction::LocalGet(list_local),
        Instruction::I32Load(flags()),
        Instruction::I32Const(BEHAVIOR_PILE | BEHAVIOR_UNIQUE),
        Instruction::I32And,
        Instruction::I32Const(BEHAVIOR_UNIQUE),
        Instruction::I32Eq,
        Instruction::I32Or,
    ]
}

impl ListBehaviorManager {
    pub fn new() -> Self {
        Self
    }

    /// Register all list behavior functions as stdlib functions
    pub fn register_functions(&self, codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        // Growth that memory cannot hold stops the program (#144).
        let out_of_memory = codegen.out_of_memory_trap()?;
        // Property access: list.type = "behavior"
        register_stdlib_function_with_locals(
            codegen,
            "list.setType",
            &[WasmType::I32, WasmType::I32], // list_ptr, behavior_string_ptr
            None,
            &[WasmType::I32, WasmType::I32], // Local 2: string_length, Local 3: behavior_flags
            self.generate_set_type(),
        )?;

        // Property access: list.type
        register_stdlib_function(
            codegen,
            "list.getType",
            &[WasmType::I32],    // list_ptr
            Some(WasmType::I32), // string_ptr
            self.generate_get_type(),
        )?;

        // Behavior-aware add: `list.add` for 4-byte elements, `list.add_f64`
        // (`number`) and `list.add_i64` (`integer`) for 8-byte ones.
        for (name, value_type) in [
            ("list.add", WasmType::I32),
            ("list.add_f64", WasmType::F64),
            ("list.add_i64", WasmType::I64),
        ] {
            register_stdlib_function_with_locals(
                codegen,
                name,
                &[WasmType::I32, value_type], // list_ptr, value
                Some(WasmType::I32),          // the list
                // Local 2: i, 3: new capacity, 4: new block, 5: end of the
                // new block, 6: elements
                &[WasmType::I32; 5],
                self.generate_list_add(value_type, &out_of_memory),
            )?;
        }

        register_stdlib_function_with_locals(
            codegen,
            "list.peek",
            &[WasmType::I32],    // list_ptr
            Some(WasmType::I32), // next value without removal
            &[WasmType::I32],    // Local 1: behavior_flags
            self.generate_list_peek(),
        )?;

        // list.contains / list.indexOf are the native bodies registered in
        // codegen_registration.rs (with byte-comparing string variants).

        register_stdlib_function(
            codegen,
            "list.size",
            &[WasmType::I32],    // list_ptr
            Some(WasmType::I32), // size
            self.generate_list_size(),
        )?;

        register_stdlib_function(
            codegen,
            "list.isEmpty",
            &[WasmType::I32],    // list_ptr
            Some(WasmType::I32), // boolean
            self.generate_list_is_empty(),
        )?;

        register_stdlib_function(
            codegen,
            "list.isNotEmpty",
            &[WasmType::I32],    // list_ptr
            Some(WasmType::I32), // boolean
            self.generate_list_is_not_empty(),
        )?;

        // Compiler-internal function: set behavior flags from a compile-time integer.
        // Used when a list declaration has a behavior modifier (.line/.pile/.unique).
        register_stdlib_function(
            codegen,
            "list.__setFlags",
            &[WasmType::I32, WasmType::I32], // list_ptr, flags
            None,                            // void
            self.generate_set_behavior_flags(),
        )?;

        Ok(())
    }

    /// Generate WASM for setting list type property
    /// Note: String parsing for behavior types requires runtime support.
    /// The behavior flags are set based on first character comparison:
    /// - 'l' or 'L' = line (FIFO)
    /// - 'p' or 'P' = pile (LIFO)
    /// - 'u' or 'U' = unique
    ///
    /// For full string matching, use the host bridge.
    fn generate_set_type(&self) -> Vec<Instruction> {
        vec![
            // Parameters: list_ptr (0), behavior_string_ptr (1)
            // Local variables: string_length (2), behavior_flags (3)

            // Load string length
            Instruction::LocalGet(1), // behavior_string_ptr
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalSet(2), // string_length
            // Initialize behavior flags to 0
            Instruction::I32Const(0),
            Instruction::LocalSet(3), // behavior_flags
            // Check if string is non-empty
            Instruction::LocalGet(2),
            Instruction::I32Const(0),
            Instruction::I32GtS,
            Instruction::If(BlockType::Empty),
            // NOTE: Removed stray I32Load8U that left value on stack without consuming it.
            // Each character check below loads its own value.

            // Check for 'l' (108) or 'L' (76) - line behavior
            Instruction::LocalGet(1),
            Instruction::I32Load8U(MemArg {
                offset: 4,
                align: 0,
                memory_index: 0,
            }),
            Instruction::I32Const(108), // 'l'
            Instruction::I32Eq,
            Instruction::LocalGet(1),
            Instruction::I32Load8U(MemArg {
                offset: 4,
                align: 0,
                memory_index: 0,
            }),
            Instruction::I32Const(76), // 'L'
            Instruction::I32Eq,
            Instruction::I32Or,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(3),
            Instruction::I32Const(BEHAVIOR_LINE),
            Instruction::I32Or,
            Instruction::LocalSet(3),
            Instruction::End,
            // Check for 'p' (112) or 'P' (80) - pile behavior
            Instruction::LocalGet(1),
            Instruction::I32Load8U(MemArg {
                offset: 4,
                align: 0,
                memory_index: 0,
            }),
            Instruction::I32Const(112), // 'p'
            Instruction::I32Eq,
            Instruction::LocalGet(1),
            Instruction::I32Load8U(MemArg {
                offset: 4,
                align: 0,
                memory_index: 0,
            }),
            Instruction::I32Const(80), // 'P'
            Instruction::I32Eq,
            Instruction::I32Or,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(3),
            Instruction::I32Const(BEHAVIOR_PILE),
            Instruction::I32Or,
            Instruction::LocalSet(3),
            Instruction::End,
            // Check for 'u' (117) or 'U' (85) - unique behavior
            Instruction::LocalGet(1),
            Instruction::I32Load8U(MemArg {
                offset: 4,
                align: 0,
                memory_index: 0,
            }),
            Instruction::I32Const(117), // 'u'
            Instruction::I32Eq,
            Instruction::LocalGet(1),
            Instruction::I32Load8U(MemArg {
                offset: 4,
                align: 0,
                memory_index: 0,
            }),
            Instruction::I32Const(85), // 'U'
            Instruction::I32Eq,
            Instruction::I32Or,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(3),
            Instruction::I32Const(BEHAVIOR_UNIQUE),
            Instruction::I32Or,
            Instruction::LocalSet(3),
            Instruction::End,
            Instruction::End, // End string non-empty check
            // Store behavior flags in list header at offset 12
            Instruction::LocalGet(0), // list_ptr
            Instruction::LocalGet(3), // behavior_flags
            Instruction::I32Store(MemArg {
                offset: 12,
                align: 2,
                memory_index: 0,
            }),
        ]
    }

    /// Generate WASM for getting list type property
    /// Returns the behavior flags as an integer.
    /// The caller can convert to string using flags_to_behavior() in Rust,
    /// or the host bridge can provide string conversion.
    /// Flags: 0x01 = line, 0x02 = pile, 0x04 = unique
    fn generate_get_type(&self) -> Vec<Instruction> {
        vec![
            // Parameter: list_ptr (0)
            // Returns: behavior flags (integer)

            // Load behavior flags from list header at offset 12
            Instruction::LocalGet(0), // list_ptr
            Instruction::I32Load(MemArg {
                offset: 12,
                align: 2,
                memory_index: 0,
            }),
            // Return the flags directly - caller converts to string if needed
        ]
    }

    /// Generate WASM for directly storing compile-time-known behavior flags.
    /// Used by the compiler when a list declaration has a behavior modifier.
    fn generate_set_behavior_flags(&self) -> Vec<Instruction> {
        vec![
            // Parameters: list_ptr (0), flags (1)
            Instruction::LocalGet(0), // list_ptr
            Instruction::LocalGet(1), // flags
            Instruction::I32Store(MemArg {
                offset: 12,
                align: 2,
                memory_index: 0,
            }),
        ]
    }

    /// `list.add(list, value) -> list` for 4-byte elements and
    /// `list.add_f64` / `list.add_i64` for 8-byte ones (`i64` picks the
    /// `list<integer>` variant compared with `i64.eq`, otherwise `number`).
    ///
    /// On a `.unique` list holding `value` the list is left as it is.
    /// Otherwise the value is appended. A full list first moves its elements
    /// to a block of twice the slots (at least 8 for 4-byte elements, 16 for
    /// 8-byte ones) and records the new block in its header; the header
    /// itself never moves, so every holder of the list sees the new element
    /// (MEMORY_MODEL.md "List / Array"). Returns the list.
    ///
    /// Locals: 2 = i, 3 = new capacity, 4 = new block, 5 = end of the new
    /// block, 6 = elements.
    fn generate_list_add(
        &self,
        value: WasmType,
        out_of_memory: &[Instruction<'static>],
    ) -> Vec<Instruction<'static>> {
        let word = |offset: u64| MemArg {
            offset,
            align: 2,
            memory_index: 0,
        };
        let wide = MemArg {
            offset: 0,
            align: 3,
            memory_index: 0,
        };
        let (stride, load, eq, store) = match value {
            WasmType::F64 => (
                8,
                Instruction::F64Load(wide),
                Instruction::F64Eq,
                Instruction::F64Store(wide),
            ),
            WasmType::I64 => (
                8,
                Instruction::I64Load(wide),
                Instruction::I64Eq,
                Instruction::I64Store(wide),
            ),
            _ => (
                4,
                Instruction::I32Load(word(0)),
                Instruction::I32Eq,
                Instruction::I32Store(word(0)),
            ),
        };
        let slots = stride / 4;
        let mut code = vec![
            // elements = list.data
            Instruction::LocalGet(0),
            Instruction::I32Load(word(8)),
            Instruction::LocalSet(6),
            // UNIQUE: leave the list as it is when the value is already there.
            Instruction::LocalGet(0),
            Instruction::I32Load(word(12)),
            Instruction::I32Const(BEHAVIOR_UNIQUE),
            Instruction::I32And,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(0),
            Instruction::LocalSet(2),
            Instruction::Block(BlockType::Empty),
            Instruction::Loop(BlockType::Empty),
            Instruction::LocalGet(2),
            Instruction::LocalGet(0),
            Instruction::I32Load(word(0)),
            Instruction::I32GeS,
            Instruction::BrIf(1),
            Instruction::LocalGet(6),
            Instruction::LocalGet(2),
            Instruction::I32Const(stride),
            Instruction::I32Mul,
            Instruction::I32Add,
            load,
            Instruction::LocalGet(1),
            eq,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(0),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(2),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(2),
            Instruction::Br(0),
            Instruction::End,
            Instruction::End,
            Instruction::End,
            // Full when (size + 1) * slots > capacity.
            Instruction::LocalGet(0),
            Instruction::I32Load(word(0)),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::I32Const(slots),
            Instruction::I32Mul,
            Instruction::LocalGet(0),
            Instruction::I32Load(word(4)),
            Instruction::I32GtS,
            Instruction::If(BlockType::Empty),
            // new_capacity = max(capacity * 2, 8 * slots)
            Instruction::LocalGet(0),
            Instruction::I32Load(word(4)),
            Instruction::I32Const(1),
            Instruction::I32Shl,
            Instruction::LocalTee(3),
            Instruction::I32Const(8 * slots),
            Instruction::I32LtS,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(8 * slots),
            Instruction::LocalSet(3),
            Instruction::End,
            // new block = __heap_ptr aligned to 8 (MEMORY_MODEL.md), growing
            // memory when needed. Inline: list.add is registered before
            // __malloc exists.
            Instruction::GlobalGet(HEAP_PTR_GLOBAL),
            Instruction::I32Const(7),
            Instruction::I32Add,
            Instruction::I32Const(-8),
            Instruction::I32And,
            Instruction::LocalTee(4),
            Instruction::LocalGet(3),
            Instruction::I32Const(4),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalTee(5),
            Instruction::MemorySize(0),
            Instruction::I32Const(16),
            Instruction::I32Shl,
            Instruction::I32GtU,
            Instruction::If(BlockType::Empty),
            // pages = (end >> 16) - memory.size + 1
            Instruction::LocalGet(5),
            Instruction::I32Const(16),
            Instruction::I32ShrU,
            Instruction::MemorySize(0),
            Instruction::I32Sub,
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::MemoryGrow(0),
            // Memory cannot grow: trap instead of writing out of bounds.
            Instruction::I32Const(-1),
            Instruction::I32Eq,
            Instruction::If(BlockType::Empty),
        ];
        code.extend_from_slice(out_of_memory);
        code.extend([
            Instruction::End,
            Instruction::End,
            Instruction::LocalGet(5),
            Instruction::GlobalSet(HEAP_PTR_GLOBAL),
            // Copy size * slots words to the new block.
            Instruction::I32Const(0),
            Instruction::LocalSet(2),
            Instruction::Block(BlockType::Empty),
            Instruction::Loop(BlockType::Empty),
            Instruction::LocalGet(2),
            Instruction::LocalGet(0),
            Instruction::I32Load(word(0)),
            Instruction::I32Const(slots),
            Instruction::I32Mul,
            Instruction::I32GeU,
            Instruction::BrIf(1),
            Instruction::LocalGet(4),
            Instruction::LocalGet(2),
            Instruction::I32Const(4),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalGet(6),
            Instruction::LocalGet(2),
            Instruction::I32Const(4),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::I32Load(word(0)),
            Instruction::I32Store(word(0)),
            Instruction::LocalGet(2),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(2),
            Instruction::Br(0),
            Instruction::End,
            Instruction::End,
            // The header keeps its address: record the new block in it.
            Instruction::LocalGet(0),
            Instruction::LocalGet(4),
            Instruction::I32Store(word(8)),
            Instruction::LocalGet(0),
            Instruction::LocalGet(3),
            Instruction::I32Store(word(4)),
            Instruction::LocalGet(4),
            Instruction::LocalSet(6),
            Instruction::End,
            // elements[size] = value; size += 1
            Instruction::LocalGet(6),
            Instruction::LocalGet(0),
            Instruction::I32Load(word(0)),
            Instruction::I32Const(stride),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalGet(1),
            store,
            Instruction::LocalGet(0),
            Instruction::LocalGet(0),
            Instruction::I32Load(word(0)),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::I32Store(word(0)),
            Instruction::LocalGet(0),
        ]);
        code
    }
    /// Generate WASM for behavior-aware peek operation
    fn generate_list_peek(&self) -> Vec<Instruction> {
        vec![
            // Parameter: list_ptr (0)
            // Local 1: behavior_flags
            // Returns: next value without removal (0 if empty)

            // Check if list is empty
            Instruction::LocalGet(0),
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::I32Eqz,
            Instruction::If(BlockType::Result(ValType::I32)),
            Instruction::I32Const(0), // Return 0 if empty
            Instruction::Else,
            // Front access (.line, or .unique without .pile): peek at front
        ]
        .into_iter()
        .chain(front_access_condition(0))
        .chain([
            Instruction::If(BlockType::Result(ValType::I32)),
            // The first element.
            Instruction::LocalGet(0),
            Instruction::I32Load(MemArg {
                offset: 8, // data
                align: 2,
                memory_index: 0,
            }),
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::Else,
            // Pile and plain lists - peek at end (last element)
            // element_ptr = data + (size - 1) * 4
            Instruction::LocalGet(0), // list_ptr
            Instruction::I32Load(MemArg {
                offset: 8, // data
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalGet(0), // list_ptr
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }), // size
            Instruction::I32Const(1),
            Instruction::I32Sub,      // size - 1
            Instruction::I32Const(4), // Element size (i32 = 4 bytes)
            Instruction::I32Mul,
            Instruction::I32Add, // element_ptr
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::End,
            Instruction::End,
        ])
        .collect()
    }

    /// Generate WASM for list.size operation
    fn generate_list_size(&self) -> Vec<Instruction> {
        vec![
            Instruction::LocalGet(0),
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
        ]
    }

    /// Generate WASM for list.isEmpty operation
    fn generate_list_is_empty(&self) -> Vec<Instruction> {
        vec![
            Instruction::LocalGet(0),
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::I32Eqz,
        ]
    }

    /// Generate WASM for list.isNotEmpty operation
    fn generate_list_is_not_empty(&self) -> Vec<Instruction> {
        vec![
            Instruction::LocalGet(0),
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::I32Const(0),
            Instruction::I32Ne,
        ]
    }
}

/// Convert behavior to string
pub fn behavior_to_string(behavior: ListBehavior) -> &'static str {
    match behavior {
        ListBehavior::Default => "default",
        ListBehavior::Line => "line",
        ListBehavior::Pile => "pile",
        ListBehavior::Unique => "unique",
        ListBehavior::LineUnique => "line-unique",
        ListBehavior::PileUnique => "pile-unique",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_behavior_to_string() {
        assert_eq!(behavior_to_string(ListBehavior::Default), "default");
        assert_eq!(behavior_to_string(ListBehavior::Line), "line");
        assert_eq!(behavior_to_string(ListBehavior::Pile), "pile");
        assert_eq!(behavior_to_string(ListBehavior::Unique), "unique");
        assert_eq!(behavior_to_string(ListBehavior::LineUnique), "line-unique");
    }
}
