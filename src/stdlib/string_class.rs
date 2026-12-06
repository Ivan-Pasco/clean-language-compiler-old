//! String methods implemented as native WASM functions.
//!
//! Strings are length-prefixed: `[length: i32][bytes...]`, content at +4.
//!
//! Registration happens in two phases because the active pipeline registers
//! `StringClass::register_functions` before the native allocator exists:
//! - [`StringClass::register_functions`] — functions that never allocate.
//! - [`StringClass::register_heap_operations`] — functions that call
//!   `__malloc`, invoked from `ListManager::register_functions` after the
//!   memory operations are registered.
//!
//! The methods that count characters or take character positions
//! (`length`, `charAt`, `charCodeAt`, `substring`, `indexOf`, `lastIndexOf`,
//! `padStart`, `padEnd`, `split("")`, `fromCharCode`) live in `text.rs`;
//! other string methods (trim, case conversion, split, replace, concat, …)
//! and the byte-level helpers they build on are registered in
//! `codegen_registration.rs`.
//! `string.join` is an alias of `list.join` (see `list_class.rs`).

use crate::codegen::CodeGenerator;
use crate::error::CompilerError;
use crate::stdlib::register_stdlib_function;
use crate::types::WasmType;
use wasm_encoder::{BlockType, Instruction, MemArg};

/// String class implementation for Clean Language
pub struct StringClass;

impl Default for StringClass {
    fn default() -> Self {
        Self::new()
    }
}

impl StringClass {
    pub fn new() -> Self {
        Self
    }

    /// Register the string functions that never allocate.
    pub fn register_functions(&self, codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        // string.isEmpty(text) -> boolean
        register_stdlib_function(
            codegen,
            "string.isEmpty",
            &[WasmType::I32],
            Some(WasmType::I32),
            vec![
                Instruction::LocalGet(0),
                Instruction::I32Load(MemArg {
                    offset: 0,
                    align: 2,
                    memory_index: 0,
                }),
                Instruction::I32Eqz,
            ],
        )?;

        // string.isBlank(text) -> boolean
        register_stdlib_function(
            codegen,
            "string.isBlank",
            &[WasmType::I32],
            Some(WasmType::I32),
            Self::gen_is_blank(),
        )?;

        Ok(())
    }

    /// Register the string functions that allocate their result with
    /// `__malloc` and the character-based text functions (`length`,
    /// `charAt`, `substring`, ...; `text.rs`). Must run after the native
    /// memory operations, the byte-level string functions and the error
    /// runtime.
    pub fn register_heap_operations(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<(), CompilerError> {
        crate::stdlib::text::register_text_functions(codegen)
    }

    /// `string.isBlank(text)`: true when every byte is ASCII whitespace
    /// (space, tab, LF, VT, FF, CR); the empty string is blank.
    /// params (text); locals 1 = i, 2 = byte.
    fn gen_is_blank() -> Vec<Instruction<'static>> {
        vec![
            Instruction::I32Const(0),
            Instruction::LocalSet(1),
            Instruction::Block(BlockType::Empty),
            Instruction::Loop(BlockType::Empty),
            Instruction::LocalGet(1),
            Instruction::LocalGet(0),
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::I32GeU,
            Instruction::BrIf(1),
            Instruction::LocalGet(0),
            Instruction::LocalGet(1),
            Instruction::I32Add,
            Instruction::I32Load8U(MemArg {
                offset: 4,
                align: 0,
                memory_index: 0,
            }),
            Instruction::LocalTee(2),
            Instruction::I32Const(32),
            Instruction::I32Eq,
            // 9..=13 is \t \n \v \f \r
            Instruction::LocalGet(2),
            Instruction::I32Const(9),
            Instruction::I32Sub,
            Instruction::I32Const(4),
            Instruction::I32LeU,
            Instruction::I32Or,
            Instruction::I32Eqz,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(1),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(1),
            Instruction::Br(0),
            Instruction::End,
            Instruction::End,
            Instruction::I32Const(1),
        ]
    }
}
