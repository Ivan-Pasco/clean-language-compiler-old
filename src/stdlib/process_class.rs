//! The host halves of the command-line functions (convergence decision 06,
//! `env.args`, `process.run`, `process.runFor`, `process.exit`).
//!
//! A command-line host (clean-runner) provides `_env_args`, `_process_run`,
//! `_process_last_error` and `_process_exit` (HOST_BRIDGE.md "Command-Line
//! Programs"); a web server never links them. The functions here wrap those
//! imports for the program:
//!
//! - [`ENV_ARGS_JSON`] returns the command words as the JSON text the host
//!   gives; the program turns it into a `list<string>`
//!   (`mir_builder/command_line.rs`).
//! - [`PROCESS_RUN_JSON`] runs a program and returns the JSON text of its
//!   result, or raises `cannot run <name>: <reason>` when the host could not
//!   run it (the host returns the null pointer and keeps the reason).
//! - `process.exit` clamps the code to 0-255 and ends the program.
//!
//! Each is registered only when its import is in the module, so a program
//! that does not call it imports nothing of this.

use crate::codegen::CodeGenerator;
use crate::error::CompilerError;
use crate::stdlib::{register_stdlib_function, register_stdlib_function_with_locals};
use crate::types::WasmType;
use wasm_encoder::{BlockType, Instruction, MemArg};

/// `__env_args() -> string`: the words after the program's name, as JSON.
pub const ENV_ARGS_JSON: &str = "__env_args";

/// `__process_run(name, args_json, folder, seconds, limited) -> string`:
/// the JSON text of the result of the program that was run.
pub const PROCESS_RUN_JSON: &str = "__process_run";

/// `__process_fail(prefix, name)`: raise `<prefix><name>: <reason>`, the
/// reason being what `_process_last_error` returns (left out when empty).
const PROCESS_FAIL: &str = "__process_fail";

/// The command-line functions' wrappers.
pub struct ProcessClass;

impl Default for ProcessClass {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessClass {
    pub fn new() -> Self {
        Self
    }

    /// Register each wrapper whose host import the module has.
    pub fn register_functions(&self, codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        if let Some(import) = codegen.get_file_import_index("_env_args") {
            register_stdlib_function(
                codegen,
                ENV_ARGS_JSON,
                &[],
                Some(WasmType::I32),
                vec![Instruction::Call(import)],
            )?;
        }

        if codegen.get_file_import_index("_process_run").is_some()
            && codegen
                .get_file_import_index("_process_last_error")
                .is_some()
        {
            self.register_fail_helper(codegen)?;
            let body = self.generate_run(codegen)?;
            register_stdlib_function_with_locals(
                codegen,
                PROCESS_RUN_JSON,
                // name, args JSON, folder, seconds, 1 for runFor (else 0)
                &[
                    WasmType::I32,
                    WasmType::I32,
                    WasmType::I32,
                    WasmType::I64,
                    WasmType::I64,
                ],
                Some(WasmType::I32),
                &[WasmType::I32, WasmType::I64], // 5: the host's result, 6: milliseconds
                body,
            )?;
        }

        if let Some(import) = codegen.get_file_import_index("_process_exit") {
            register_stdlib_function(
                codegen,
                "process.exit",
                &[WasmType::I64],
                None,
                Self::generate_exit(import),
            )?;
        }
        Ok(())
    }

    fn import_index(codegen: &CodeGenerator, name: &str) -> Result<u32, CompilerError> {
        codegen.get_file_import_index(name).ok_or_else(|| {
            CompilerError::codegen_error(
                format!("Host import '{name}' not found"),
                Some("Make sure the command-line imports are registered".to_string()),
                None,
            )
        })
    }

    /// `(ptr + 4, length)` of the string in local `local`.
    fn string_arguments(local: u32) -> Vec<Instruction<'static>> {
        vec![
            Instruction::LocalGet(local),
            Instruction::I32Const(4),
            Instruction::I32Add,
            Instruction::LocalGet(local),
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
        ]
    }

    /// `__process_fail(prefix, name)`: raise `<prefix><name>: <reason>`.
    fn register_fail_helper(&self, codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        let last_error = Self::import_index(codegen, "_process_last_error")?;
        let missing = |name: &str| {
            CompilerError::codegen_error(
                format!("Function '{name}' must be registered before the process functions"),
                None,
                None,
            )
        };
        let concat = codegen
            .get_function_index("__string_concat")
            .ok_or_else(|| missing("__string_concat"))?;
        let raise = codegen
            .get_function_index("__err_raise")
            .ok_or_else(|| missing("__err_raise"))?;
        let separator = codegen.get_or_create_string_offset(": ")?;
        // Local 0: prefix, 1: name, 2: reason, 3: message.
        let body = vec![
            Instruction::LocalGet(0),
            Instruction::LocalGet(1),
            Instruction::Call(concat),
            Instruction::LocalSet(3),
            Instruction::Call(last_error),
            Instruction::LocalSet(2),
            Instruction::LocalGet(2),
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(3),
            Instruction::I32Const(separator as i32),
            Instruction::Call(concat),
            Instruction::LocalGet(2),
            Instruction::Call(concat),
            Instruction::LocalSet(3),
            Instruction::End,
            Instruction::LocalGet(3),
            Instruction::Call(raise),
        ];
        register_stdlib_function_with_locals(
            codegen,
            PROCESS_FAIL,
            &[WasmType::I32, WasmType::I32],
            None,
            &[WasmType::I32, WasmType::I32],
            body,
        )?;
        Ok(())
    }

    /// `__process_run`: ask the host to run the program. The time limit of a
    /// `runFor` call (`limited` is 1) is its seconds in milliseconds; zero or
    /// less stops the program at once (1 ms), never "no limit": the host
    /// reads 0 as no limit.
    fn generate_run(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let run = Self::import_index(codegen, "_process_run")?;
        let fail = codegen.get_function_index(PROCESS_FAIL).ok_or_else(|| {
            CompilerError::codegen_error(
                format!("Function '{PROCESS_FAIL}' must be registered before '{PROCESS_RUN_JSON}'"),
                None,
                None,
            )
        })?;
        let prefix = codegen.get_or_create_string_offset("cannot run ")?;
        // Local 6 holds the time limit in milliseconds (0 = no limit).
        let mut code = vec![
            Instruction::LocalGet(4),
            Instruction::I32WrapI64,
            Instruction::If(BlockType::Empty),
            // Seconds, at most a thousand years: the milliseconds fit i64.
            Instruction::LocalGet(3),
            Instruction::I64Const(31_536_000_000),
            Instruction::I64GtS,
            Instruction::If(BlockType::Empty),
            Instruction::I64Const(31_536_000_000),
            Instruction::LocalSet(3),
            Instruction::End,
            Instruction::LocalGet(3),
            Instruction::I64Const(0),
            Instruction::I64LeS,
            Instruction::If(BlockType::Result(wasm_encoder::ValType::I64)),
            Instruction::I64Const(1),
            Instruction::Else,
            Instruction::LocalGet(3),
            Instruction::I64Const(1000),
            Instruction::I64Mul,
            Instruction::End,
            Instruction::LocalSet(6),
            Instruction::End,
        ];
        code.extend(Self::string_arguments(0));
        code.extend(Self::string_arguments(1));
        code.extend(Self::string_arguments(2));
        code.extend([
            Instruction::LocalGet(6),
            Instruction::Call(run),
            Instruction::LocalTee(5),
            // The host returns the null pointer when the program could not
            // run: a failure with the host's reason.
            Instruction::I32Eqz,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(prefix as i32),
            Instruction::LocalGet(0),
            Instruction::Call(fail),
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(5),
        ]);
        Ok(code)
    }

    /// `process.exit(code)`: the code is clamped to 0-255 (the exit codes a
    /// program has), the host ends the program and never returns.
    fn generate_exit(exit: u32) -> Vec<Instruction<'static>> {
        vec![
            Instruction::LocalGet(0),
            Instruction::I64Const(0),
            Instruction::I64LtS,
            Instruction::If(BlockType::Empty),
            Instruction::I64Const(0),
            Instruction::LocalSet(0),
            Instruction::End,
            Instruction::LocalGet(0),
            Instruction::I64Const(255),
            Instruction::I64GtS,
            Instruction::If(BlockType::Empty),
            Instruction::I64Const(255),
            Instruction::LocalSet(0),
            Instruction::End,
            Instruction::LocalGet(0),
            Instruction::I32WrapI64,
            Instruction::Call(exit),
            // Nothing after `process.exit` runs.
            Instruction::Unreachable,
        ]
    }
}
