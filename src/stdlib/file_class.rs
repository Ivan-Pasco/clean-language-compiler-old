use crate::codegen::CodeGenerator;
use crate::error::CompilerError;
use crate::stdlib::{register_stdlib_function, register_stdlib_function_with_locals};
use crate::types::WasmType;
use wasm_encoder::{BlockType, Instruction, MemArg};

/// The shared failure helper of the file operations (see
/// `FileClass::register_fail_helper`).
const FILE_FAIL: &str = "__file_fail";

/// The host half of `file.list` (decision 06): the names in a folder as the
/// JSON text the host gives. The program converts it into a `list<string>`
/// (`mir_builder/command_line.rs`).
pub const FILE_LIST_JSON: &str = "__file_list";

/// File class implementation for Clean Language
/// Provides file I/O operations as static methods
pub struct FileClass;

impl Default for FileClass {
    fn default() -> Self {
        Self::new()
    }
}

impl FileClass {
    pub fn new() -> Self {
        Self
    }

    /// Register only specification-compliant file functions
    /// Clean Language specification defines only: file.read, file.write, file.append,
    /// file.exists, file.delete, file.lines
    ///
    /// Skipped when no `file_*` import is reachable — see HttpClass for the
    /// same pattern; both classes generate wrappers over Layer 2 host bridge
    /// imports that get tree-shaken by the Import Minimality Rule.
    pub fn register_functions(&self, codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        // fs.write_bytes may be reachable independently of file_* (the errors
        // dashboard's tarball-upload chain uses fs.write_bytes without ever
        // touching file.write). Register it whenever _fs_ imports exist,
        // even if file_* is entirely tree-shaken.
        let has_file = codegen.has_reachable_prefix("file_");
        let has_fs = codegen.has_reachable_prefix("_fs_");
        if !has_file && !has_fs {
            tracing::debug!(
                "FileClass: no file_* or _fs_* imports reachable, skipping wrapper registration"
            );
            return Ok(());
        }
        if has_file {
            self.register_basic_operations(codegen)?;
            self.register_info_operations(codegen)?;
        }
        if has_fs {
            self.register_fs_bytes_operations(codegen)?;
        }
        Ok(())
    }

    /// Register `fs.*` wrappers over the bytes-safe host bridges. Opaque
    /// handle convention — see spec/type-system.md §9b.
    fn register_fs_bytes_operations(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<(), CompilerError> {
        if codegen.get_file_import_index("_fs_write_bytes").is_some() {
            register_stdlib_function(
                codegen,
                "fs.write_bytes",
                // (path_str_ptr, handle: i32) — path expands to (ptr+4, len);
                // handle passes through unchanged.
                &[WasmType::I32, WasmType::I32],
                Some(WasmType::I32),
                self.generate_fs_write_bytes(codegen)?,
            )?;
        }
        Ok(())
    }

    fn generate_fs_write_bytes(
        &self,
        codegen: &CodeGenerator,
    ) -> Result<Vec<Instruction>, CompilerError> {
        let import_index = codegen
            .get_file_import_index("_fs_write_bytes")
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    "File import function '_fs_write_bytes' not found",
                    Some("Make sure fs imports are properly registered".to_string()),
                    None,
                )
            })?;

        // Local 0: path string pointer (points at [4-byte length][utf8]).
        // Local 1: opaque byte handle (already a valid ptr to [len][bytes]).
        // Expand path to (content_ptr, length); pass handle unchanged.
        Ok(vec![
            // path_ptr := local0 + 4
            Instruction::LocalGet(0),
            Instruction::I32Const(4),
            Instruction::I32Add,
            // path_len := i32.load(local0)
            Instruction::LocalGet(0),
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            // handle passes through
            Instruction::LocalGet(1),
            Instruction::Call(import_index),
        ])
    }

    fn register_basic_operations(&self, codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        self.register_fail_helper(codegen)?;

        // Each wrapper is gated on whether its specific host import was emitted.
        // The Import Minimality Rule tree-shakes unused `file_*` imports, so a
        // program that only calls `file.read` will not have `file_delete`
        // registered. Generating the `file.delete` wrapper in that case would
        // reference a missing import (E007, mirrors HttpClass fix in 0.30.71).
        if codegen.get_file_import_index("file_read").is_some() {
            let body = self.generate_read(codegen)?;
            register_stdlib_function_with_locals(
                codegen,
                "file.read",
                &[WasmType::I32],
                Some(WasmType::I32),
                &[WasmType::I32], // 1: the host's result
                body,
            )?;
        }

        // file.lines is built from file.read and string.split, so it needs
        // no host function of its own (no host provides a `file_lines`).
        if codegen.get_file_import_index("file_read").is_some()
            && codegen.get_function_index("file.read").is_some()
            && codegen.get_function_index("string.split").is_some()
        {
            let body = self.generate_lines(codegen)?;
            register_stdlib_function_with_locals(
                codegen,
                "file.lines",
                &[WasmType::I32],
                Some(WasmType::I32),
                // 1: list, 2: line count, 3: index, 4: line, 5: line length
                &[WasmType::I32; 5],
                body,
            )?;
        }

        if codegen.get_file_import_index("file_write").is_some() {
            let body = self.generate_write(codegen)?;
            register_stdlib_function(
                codegen,
                "file.write",
                &[WasmType::I32, WasmType::I32],
                None,
                body,
            )?;
        }

        if codegen.get_file_import_index("file_append").is_some() {
            let body = self.generate_append(codegen)?;
            register_stdlib_function(
                codegen,
                "file.append",
                &[WasmType::I32, WasmType::I32],
                None,
                body,
            )?;
        }

        if codegen.get_file_import_index("file_delete").is_some() {
            let body = self.generate_delete(codegen)?;
            register_stdlib_function(codegen, "file.delete", &[WasmType::I32], None, body)?;
        }

        if codegen.get_file_import_index("file_read_bytes").is_some() {
            let body = self.generate_read_bytes(codegen)?;
            register_stdlib_function_with_locals(
                codegen,
                "file.readBytes",
                &[WasmType::I32],
                Some(WasmType::I32),
                &[WasmType::I32], // 1: the host's buffer
                body,
            )?;
        }

        if codegen.get_file_import_index("file_write_bytes").is_some() {
            let body = self.generate_write_bytes(codegen)?;
            register_stdlib_function(
                codegen,
                "file.writeBytes",
                &[WasmType::I32, WasmType::I32],
                None,
                body,
            )?;
        }

        self.register_folder_operations(codegen)
    }

    /// The folder functions of decision 06: `file.isFolder`,
    /// `file.makeFolder`, `file.copy`, `file.size`, and the host half of
    /// `file.list` (`__file_list`, the JSON text of the names: the program
    /// turns it into a `list<string>`).
    fn register_folder_operations(&self, codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        if codegen.get_file_import_index("file_list_dir").is_some() {
            let body = self.generate_list_json(codegen)?;
            register_stdlib_function_with_locals(
                codegen,
                FILE_LIST_JSON,
                &[WasmType::I32],
                Some(WasmType::I32),
                &[WasmType::I32], // 1: the host's JSON text
                body,
            )?;
        }

        if codegen.get_file_import_index("file_is_directory").is_some() {
            let body = self.generate_is_folder(codegen)?;
            register_stdlib_function_with_locals(
                codegen,
                "file.isFolder",
                &[WasmType::I32],
                Some(WasmType::I32),
                &[WasmType::I32], // 1: the host's answer
                body,
            )?;
        }

        if codegen.get_file_import_index("file_mkdir").is_some() {
            let body = self.generate_make_folder(codegen)?;
            register_stdlib_function(codegen, "file.makeFolder", &[WasmType::I32], None, body)?;
        }

        if codegen.get_file_import_index("file_copy").is_some() {
            let body = self.generate_copy(codegen)?;
            register_stdlib_function(
                codegen,
                "file.copy",
                &[WasmType::I32, WasmType::I32],
                None,
                body,
            )?;
        }

        if codegen.get_file_import_index("file_size").is_some() {
            let body = self.generate_size(codegen)?;
            register_stdlib_function_with_locals(
                codegen,
                "file.size",
                &[WasmType::I32],
                Some(WasmType::I64),
                &[WasmType::I64], // 1: the host's answer
                body,
            )?;
        }

        Ok(())
    }

    fn register_info_operations(&self, codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        if codegen.get_file_import_index("file_exists").is_some() {
            let body = self.generate_exists(codegen)?;
            register_stdlib_function_with_locals(
                codegen,
                "file.exists",
                &[WasmType::I32],
                Some(WasmType::I32),
                &[WasmType::I32], // 1: the host's answer
                body,
            )?;
        }

        Ok(())
    }

    /// `file.lines(path)`: the file's text split on `\n` into a
    /// `list<string>`. A `\r` before a `\n` is dropped, and so is the empty
    /// piece after the last `\n`, so `"a\nb\n"` is `["a", "b"]` and an empty
    /// file is an empty list. A file that cannot be read is a failure, as for
    /// `file.read`.
    fn generate_lines(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let missing = |name: &str| {
            CompilerError::codegen_error(
                format!("Function '{name}' must be registered before 'file.lines'"),
                None,
                None,
            )
        };
        let read = codegen
            .get_function_index("file.read")
            .ok_or_else(|| missing("file.read"))?;
        let split = codegen
            .get_function_index("string.split")
            .ok_or_else(|| missing("string.split"))?;
        let newline = codegen.get_or_create_string_offset("\n")?;

        let word = |offset: u64| MemArg {
            offset,
            align: 2,
            memory_index: 0,
        };
        // Address of element `index_local` of the list in local 1 (at its
        // `data` address).
        let element_address = |index: Vec<Instruction<'static>>| {
            let mut code = vec![Instruction::LocalGet(1), Instruction::I32Load(word(8))];
            code.extend(index);
            code.extend([
                Instruction::I32Const(2),
                Instruction::I32Shl,
                Instruction::I32Add,
            ]);
            code
        };

        let mut code = vec![
            // list = string.split(file.read(path), "\n"); a file that
            // cannot be read raised its failure: pass it on.
            Instruction::LocalGet(0),
            Instruction::Call(read),
            Instruction::LocalTee(1),
            Instruction::I32Eqz,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(1),
            Instruction::I32Const(newline as i32),
            Instruction::Call(split),
            Instruction::LocalSet(1),
            // count = list.length
            Instruction::LocalGet(1),
            Instruction::I32Load(word(0)),
            Instruction::LocalSet(2),
            // for each line: drop a trailing '\r'
            Instruction::I32Const(0),
            Instruction::LocalSet(3),
            Instruction::Block(BlockType::Empty),
            Instruction::Loop(BlockType::Empty),
            Instruction::LocalGet(3),
            Instruction::LocalGet(2),
            Instruction::I32GeU,
            Instruction::BrIf(1),
        ];
        code.extend(element_address(vec![Instruction::LocalGet(3)]));
        code.extend([
            Instruction::I32Load(word(0)),
            Instruction::LocalSet(4),
            Instruction::LocalGet(4),
            Instruction::I32Load(word(0)),
            Instruction::LocalSet(5),
            Instruction::LocalGet(5),
            Instruction::I32Const(0),
            Instruction::I32GtU,
            Instruction::If(BlockType::Empty),
            // last content byte is at line + 4 + length - 1
            Instruction::LocalGet(4),
            Instruction::LocalGet(5),
            Instruction::I32Add,
            Instruction::I32Load8U(MemArg {
                offset: 3,
                align: 0,
                memory_index: 0,
            }),
            Instruction::I32Const(13),
            Instruction::I32Eq,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(4),
            Instruction::LocalGet(5),
            Instruction::I32Const(1),
            Instruction::I32Sub,
            Instruction::I32Store(word(0)),
            Instruction::End,
            Instruction::End,
            Instruction::LocalGet(3),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(3),
            Instruction::Br(0),
            Instruction::End,
            Instruction::End,
            // the empty piece after a final '\n' is not a line
            Instruction::LocalGet(2),
            Instruction::I32Const(0),
            Instruction::I32GtU,
            Instruction::If(BlockType::Empty),
        ]);
        let last = vec![
            Instruction::LocalGet(2),
            Instruction::I32Const(1),
            Instruction::I32Sub,
        ];
        code.extend(element_address(last));
        code.extend([
            Instruction::I32Load(word(0)),
            Instruction::I32Load(word(0)),
            Instruction::I32Eqz,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(1),
            Instruction::LocalGet(2),
            Instruction::I32Const(1),
            Instruction::I32Sub,
            Instruction::I32Store(word(0)),
            Instruction::End,
            Instruction::End,
            Instruction::LocalGet(1),
        ]);
        Ok(code)
    }

    fn generate_read(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let import_index = codegen.get_file_import_index("file_read").ok_or_else(|| {
            CompilerError::codegen_error(
                "File import function 'file_read' not found",
                Some("Make sure file imports are properly registered".to_string()),
                None,
            )
        })?;

        Ok(vec![
            Instruction::LocalGet(0),
            Instruction::I32Const(4),
            Instruction::I32Add,
            Instruction::LocalGet(0),
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::I32Const(8192),
            Instruction::Call(import_index),
            Instruction::LocalTee(1),
            // The host returns 0 when the file cannot be read (missing,
            // unreadable, not UTF-8): a failure, never an empty text
            // (decisions ERR-13, STD-25).
            Instruction::I32Eqz,
            Instruction::If(BlockType::Empty),
        ]
        .into_iter()
        .chain(Self::raise_with_path(codegen, "cannot read the file ", 0)?)
        .chain([
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(1),
        ])
        .collect())
    }

    /// Raise the failure `<prefix><path>: <reason>` (the path in local
    /// `path`), the message of a file operation the host could not do
    /// (decisions ERR-13, STD-24, 05). The reason is what `file_last_error`
    /// holds; with no reason the message is `<prefix><path>`. The failure
    /// has no registered code.
    fn raise_with_path(
        codegen: &mut CodeGenerator,
        prefix: &str,
        path: u32,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let prefix = codegen.get_or_create_string_offset(prefix)?;
        if let Some(fail) = codegen.get_function_index(FILE_FAIL) {
            return Ok(vec![
                Instruction::I32Const(prefix as i32),
                Instruction::LocalGet(path),
                Instruction::Call(fail),
            ]);
        }
        // No `file_last_error` import in this module: the plain message.
        let missing = |name: &str| {
            CompilerError::codegen_error(
                format!("Function '{name}' must be registered before the file operations"),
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
        Ok(vec![
            Instruction::I32Const(prefix as i32),
            Instruction::LocalGet(path),
            Instruction::Call(concat),
            Instruction::Call(raise),
        ])
    }

    /// `__file_fail(prefix, path)`: raise `<prefix><path>: <reason>`, the
    /// reason being the text `file_last_error` returns (left out when empty).
    /// Shared by every file operation.
    fn register_fail_helper(&self, codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        let Some(last_error) = codegen.get_file_import_index("file_last_error") else {
            return Ok(());
        };
        let missing = |name: &str| {
            CompilerError::codegen_error(
                format!("Function '{name}' must be registered before the file operations"),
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
        // Local 0: prefix, 1: path, 2: reason, 3: message.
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
            FILE_FAIL,
            &[WasmType::I32, WasmType::I32],
            None,
            &[WasmType::I32, WasmType::I32],
            body,
        )?;
        Ok(())
    }

    /// True when the last file call failed: `file_last_error` is not "".
    /// Leaves the `i32` on the stack for an `if`.
    fn last_error_is_set(
        codegen: &CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let last_error = codegen
            .get_file_import_index("file_last_error")
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    "File import function 'file_last_error' not found",
                    Some("Make sure file imports are properly registered".to_string()),
                    None,
                )
            })?;
        Ok(vec![
            Instruction::Call(last_error),
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
        ])
    }

    /// The end of `file.write` / `file.append` / `file.delete`: the host's
    /// result 0 is a failure, raised with `<prefix><path>`; the operation
    /// itself gives no value (decision STD-24).
    fn raise_unless_done(
        codegen: &mut CodeGenerator,
        prefix: &str,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let mut code = vec![Instruction::I32Eqz, Instruction::If(BlockType::Empty)];
        code.extend(Self::raise_with_path(codegen, prefix, 0)?);
        code.push(Instruction::End);
        Ok(code)
    }

    fn generate_write(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let import_index = codegen.get_file_import_index("file_write").ok_or_else(|| {
            CompilerError::codegen_error(
                "File import function 'file_write' not found",
                Some("Make sure file imports are properly registered".to_string()),
                None,
            )
        })?;

        let mut code = vec![
            Instruction::LocalGet(0),
            Instruction::I32Const(4),
            Instruction::I32Add,
            Instruction::LocalGet(0),
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalGet(1),
            Instruction::I32Const(4),
            Instruction::I32Add,
            Instruction::LocalGet(1),
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::Call(import_index),
        ];
        code.extend(Self::raise_unless_done(codegen, "cannot write the file ")?);
        Ok(code)
    }

    fn generate_append(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let import_index = codegen
            .get_file_import_index("file_append")
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    "File import function 'file_append' not found",
                    Some("Make sure file imports are properly registered".to_string()),
                    None,
                )
            })?;

        let mut code = vec![
            Instruction::LocalGet(0),
            Instruction::I32Const(4),
            Instruction::I32Add,
            Instruction::LocalGet(0),
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalGet(1),
            Instruction::I32Const(4),
            Instruction::I32Add,
            Instruction::LocalGet(1),
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::Call(import_index),
        ];
        code.extend(Self::raise_unless_done(
            codegen,
            "cannot append to the file ",
        )?);
        Ok(code)
    }

    fn generate_delete(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let import_index = codegen
            .get_file_import_index("file_delete")
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    "File import function 'file_delete' not found",
                    Some("Make sure file imports are properly registered".to_string()),
                    None,
                )
            })?;

        let mut code = vec![
            Instruction::LocalGet(0),
            Instruction::I32Const(4),
            Instruction::I32Add,
            Instruction::LocalGet(0),
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::Call(import_index),
        ];
        code.extend(Self::raise_unless_done(codegen, "cannot delete the file ")?);
        Ok(code)
    }

    /// `file.exists(path)`: the host answers 1 (a file), 0 (none) or -1 (the
    /// path is refused or the check failed); -1 raises `cannot check the
    /// file <path>: <reason>` (decision 05, C4).
    fn generate_exists(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let import_index = codegen
            .get_file_import_index("file_exists")
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    "File import function 'file_exists' not found",
                    Some("Make sure file imports are properly registered".to_string()),
                    None,
                )
            })?;

        let mut code = vec![
            Instruction::LocalGet(0),
            Instruction::I32Const(4),
            Instruction::I32Add,
            Instruction::LocalGet(0),
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::Call(import_index),
            Instruction::LocalTee(1),
            Instruction::I32Const(-1),
            Instruction::I32Eq,
            Instruction::If(BlockType::Empty),
        ];
        code.extend(Self::raise_with_path(codegen, "cannot check the file ", 0)?);
        code.extend([
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(1),
        ]);
        Ok(code)
    }

    /// `file.readBytes(path)`: the file's bytes. The host gives an empty
    /// buffer on failure and `file_last_error` names the case; a reason
    /// raises `cannot read the bytes of <path>: <reason>`.
    fn generate_read_bytes(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let import_index = codegen
            .get_file_import_index("file_read_bytes")
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    "File import function 'file_read_bytes' not found",
                    Some("Make sure file imports are properly registered".to_string()),
                    None,
                )
            })?;
        let mut code = vec![
            Instruction::LocalGet(0),
            Instruction::I32Const(4),
            Instruction::I32Add,
            Instruction::LocalGet(0),
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::Call(import_index),
            Instruction::LocalSet(1),
        ];
        code.extend(Self::last_error_is_set(codegen)?);
        code.push(Instruction::If(BlockType::Empty));
        code.extend(Self::raise_with_path(
            codegen,
            "cannot read the bytes of ",
            0,
        )?);
        code.extend([
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(1),
        ]);
        Ok(code)
    }

    /// `file.writeBytes(path, data)`: the host gives 0 when it wrote the
    /// file; anything else raises `cannot write the bytes of <path>:
    /// <reason>`.
    fn generate_write_bytes(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let import_index = codegen
            .get_file_import_index("file_write_bytes")
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    "File import function 'file_write_bytes' not found",
                    Some("Make sure file imports are properly registered".to_string()),
                    None,
                )
            })?;
        let mut code = vec![
            Instruction::LocalGet(0),
            Instruction::I32Const(4),
            Instruction::I32Add,
            Instruction::LocalGet(0),
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            // the byte buffer passes through
            Instruction::LocalGet(1),
            Instruction::Call(import_index),
            Instruction::If(BlockType::Empty),
        ];
        code.extend(Self::raise_with_path(
            codegen,
            "cannot write the bytes of ",
            0,
        )?);
        code.push(Instruction::End);
        Ok(code)
    }
    /// The host's import `name`, or the codegen error naming it.
    fn import_index(codegen: &CodeGenerator, name: &str) -> Result<u32, CompilerError> {
        codegen.get_file_import_index(name).ok_or_else(|| {
            CompilerError::codegen_error(
                format!("File import function '{name}' not found"),
                Some("Make sure file imports are properly registered".to_string()),
                None,
            )
        })
    }

    /// `(ptr + 4, length)` of the string in local `local`: how a path is
    /// handed to the host.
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

    /// `__file_list(path)`: the host's JSON text of the names in the folder.
    /// An empty folder is `[]` with no reason; a reason in `file_last_error`
    /// raises `cannot list the folder <path>: <reason>`.
    fn generate_list_json(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let import_index = Self::import_index(codegen, "file_list_dir")?;
        let mut code = Self::string_arguments(0);
        code.extend([Instruction::Call(import_index), Instruction::LocalSet(1)]);
        code.extend(Self::last_error_is_set(codegen)?);
        code.push(Instruction::If(BlockType::Empty));
        code.extend(Self::raise_with_path(
            codegen,
            "cannot list the folder ",
            0,
        )?);
        code.extend([
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(1),
        ]);
        Ok(code)
    }

    /// `file.isFolder(path)`: the host answers 1 (a folder), 0 (none) or -1
    /// (the path is refused or the check failed); -1 raises `cannot check the
    /// folder <path>: <reason>`.
    fn generate_is_folder(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let import_index = Self::import_index(codegen, "file_is_directory")?;
        let mut code = Self::string_arguments(0);
        code.extend([
            Instruction::Call(import_index),
            Instruction::LocalTee(1),
            Instruction::I32Const(-1),
            Instruction::I32Eq,
            Instruction::If(BlockType::Empty),
        ]);
        code.extend(Self::raise_with_path(
            codegen,
            "cannot check the folder ",
            0,
        )?);
        code.extend([
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(1),
        ]);
        Ok(code)
    }

    /// `file.makeFolder(path)`: the host gives 1 when the folder is there,
    /// 0 when it could not be made (`cannot create the folder <path>:
    /// <reason>`).
    fn generate_make_folder(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let import_index = Self::import_index(codegen, "file_mkdir")?;
        let mut code = Self::string_arguments(0);
        code.push(Instruction::Call(import_index));
        code.extend(Self::raise_unless_done(
            codegen,
            "cannot create the folder ",
        )?);
        Ok(code)
    }

    /// `file.copy(from, to)`: the host gives 1 when the file was copied, 0
    /// when not (`cannot copy the file <from>: <reason>`).
    fn generate_copy(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let import_index = Self::import_index(codegen, "file_copy")?;
        let mut code = Self::string_arguments(0);
        code.extend(Self::string_arguments(1));
        code.push(Instruction::Call(import_index));
        code.extend(Self::raise_unless_done(codegen, "cannot copy the file ")?);
        Ok(code)
    }

    /// `file.size(path)`: the size in bytes; the host's -1 raises `cannot
    /// check the file <path>: <reason>`.
    fn generate_size(
        &self,
        codegen: &mut CodeGenerator,
    ) -> Result<Vec<Instruction<'static>>, CompilerError> {
        let import_index = Self::import_index(codegen, "file_size")?;
        let mut code = Self::string_arguments(0);
        code.extend([
            Instruction::Call(import_index),
            Instruction::LocalTee(1),
            Instruction::I64Const(0),
            Instruction::I64LtS,
            Instruction::If(BlockType::Empty),
        ]);
        code.extend(Self::raise_with_path(codegen, "cannot check the file ", 0)?);
        code.extend([
            Instruction::I64Const(0),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(1),
        ]);
        Ok(code)
    }
}
