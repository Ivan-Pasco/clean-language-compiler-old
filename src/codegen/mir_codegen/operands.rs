//! Operand loading, constant emission, string expansion, and local-variable
//! store helpers for MIR code generation.

use super::*;
use wasm_encoder::{Instruction, ValType};

impl MirCodeGenerator<'_> {
    /// Load MIR operand onto WASM stack.
    pub(super) fn load_operand(&mut self, operand: &MirOperand) -> Result<(), CompilerError> {
        match operand {
            MirOperand::Value(value_id) => {
                if let Some(&local_index) = self.value_to_local.get(value_id) {
                    // For StringTuple, just load the single i32 pointer
                    // It will be stored as a pointer to memory with format: [4-byte length][content bytes]
                    // Functions that need (ptr, len) will handle expansion themselves (e.g., load_string_argument_for_print)
                    self.current_instructions
                        .push(Instruction::LocalGet(local_index));
                } else {
                    // NOTE: No more silent auto-allocation of missing ValueIds
                    // Return a proper error to surface MIR builder bugs
                    return Err(CompilerError::Codegen {
                        context: Box::new(crate::error::ErrorContext::new(
                            format!(
                                "ValueId({:?}) not found in local variable map during load_operand. \
                                This indicates the MIR builder did not properly track this value.",
                                value_id.0
                            ),
                            None,
                            crate::error::ErrorType::Codegen,
                            None,
                        )),
                    });
                }
            }

            MirOperand::Constant(constant) => {
                self.load_constant(constant)?;
            }

            MirOperand::Function(symbol_id) => {
                // A function reference is its WASM function index (also its
                // slot in `__indirect_function_table`), so every reference
                // is a distinct handle hosts can call back.
                let function_index = self
                    .symbol_to_function_index
                    .get(symbol_id)
                    .copied()
                    .ok_or_else(|| {
                        CompilerError::codegen_error(
                            format!(
                                "function reference to SymbolId({}) has no compiled function",
                                symbol_id.0
                            ),
                            None,
                            None,
                        )
                    })?;
                self.referenced_function_indices.insert(function_index);
                self.current_instructions
                    .push(Instruction::I32Const(function_index as i32));
            }

            MirOperand::NamedFunction { symbol_id, name } => {
                // Same as `Function`, with a name-based fallback through
                // `function_map`.
                let function_index = self
                    .symbol_to_function_index
                    .get(symbol_id)
                    .copied()
                    .or_else(|| self.wasm_generator.function_map.get(name).copied())
                    .ok_or_else(|| {
                        CompilerError::codegen_error(
                            format!("function reference to '{name}' has no compiled function"),
                            None,
                            None,
                        )
                    })?;
                self.referenced_function_indices.insert(function_index);
                self.current_instructions
                    .push(Instruction::I32Const(function_index as i32));
            }
        }

        Ok(())
    }

    /// Load MIR constant onto WASM stack.
    pub(super) fn load_constant(&mut self, constant: &MirConstant) -> Result<(), CompilerError> {
        match constant {
            MirConstant::Integer(i) => {
                // Default `integer` (32-bit) maps to WASM i32. Codegen narrows the i64
                // payload — large literals destined for an i64 slot must be routed through
                // `MirConstant::Integer64` at MIR-build time to preserve the high bits.
                self.current_instructions
                    .push(Instruction::I32Const(*i as i32));
            }
            MirConstant::Integer64(i) => {
                // `integer:64` literals map to WASM i64. Preserves the full signed-64 range
                // including i64::MAX (9223372036854775807) and i64::MIN.
                self.current_instructions.push(Instruction::I64Const(*i));
            }
            MirConstant::Float(f) => {
                self.current_instructions.push(Instruction::F64Const(*f));
            }
            MirConstant::Boolean(b) => {
                self.current_instructions
                    .push(Instruction::I32Const(if *b { 1 } else { 0 }));
            }
            MirConstant::String(index) => {
                // NOTE: Load the string structure base offset (not index, not content offset)
                // String format in memory: [4-byte len][content]
                // Load base offset - points to the length field
                if let Some(string_pool) = &self.string_pool {
                    if let Some(string_content) = string_pool.get(*index) {
                        let base_offset = self
                            .wasm_generator
                            .get_or_create_string_offset(string_content)?;
                        tracing::trace!(
                            index = index,
                            content = %string_content,
                            base_offset = base_offset,
                            "Loading string constant at base offset (points to [len|content] structure)"
                        );
                        self.current_instructions
                            .push(Instruction::I32Const(base_offset as i32));
                    } else {
                        return Err(CompilerError::Codegen {
                            context: Box::new(
                                crate::error::ErrorContext::new(
                                    format!("String index {} not found in string pool", index),
                                    None,
                                    crate::error::ErrorType::Codegen,
                                    None,
                                )
                                .with_error_code("COM001"),
                            ),
                        });
                    }
                } else {
                    return Err(CompilerError::Codegen {
                        context: Box::new(
                            crate::error::ErrorContext::new(
                                "No string pool available for string constant",
                                None,
                                crate::error::ErrorType::Codegen,
                                None,
                            )
                            .with_error_code("COM001"),
                        ),
                    });
                }
            }
            MirConstant::Null => {
                self.current_instructions.push(Instruction::I32Const(0));
            }
            MirConstant::Undefined => {
                // Undefined values are represented as 0
                self.current_instructions.push(Instruction::I32Const(0));
            }
        }

        Ok(())
    }

    /// Load string pointer only (for input functions that don't need length).
    pub(super) fn load_string_pointer_only(
        &mut self,
        operand: &MirOperand,
    ) -> Result<(), CompilerError> {
        tracing::trace!(
            operand = ?operand,
            "load_string_pointer_only called"
        );
        match operand {
            MirOperand::Constant(MirConstant::String(index)) => {
                // For string constants, push the pointer to the string structure
                if let Some(string_pool) = &self.string_pool {
                    if let Some(string_content) = string_pool.get(*index) {
                        let data_offset = self
                            .wasm_generator
                            .get_or_create_string_offset(string_content)?;
                        // Push pointer to string structure (includes length prefix)
                        self.current_instructions
                            .push(Instruction::I32Const(data_offset as i32));
                    } else {
                        return Err(CompilerError::Codegen {
                            context: Box::new(crate::error::ErrorContext::new(
                                format!("String constant {} not found in string pool", index),
                                None,
                                crate::error::ErrorType::Codegen,
                                Some(crate::ast::SourceLocation::default()),
                            )),
                        });
                    }
                } else {
                    return Err(CompilerError::Codegen {
                        context: Box::new(crate::error::ErrorContext::new(
                            "String pool not initialized for input function call".to_string(),
                            None,
                            crate::error::ErrorType::Codegen,
                            Some(crate::ast::SourceLocation::default()),
                        )),
                    });
                }
            }
            MirOperand::Value(_value_id) => {
                // NOTE: Always load values from their local variable, never use
                // cached string constant offsets. The value_to_string_index mapping only
                // records the INITIAL assignment - if the variable was reassigned (e.g.,
                // html = html + "..."), we need to read the CURRENT value from the local.
                // This fixes the string concatenation truncation bug where reassigned
                // string variables would print their original value instead of the new one.
                self.load_operand(operand)?;
            }
            _ => {
                // For other operand types, just load normally
                self.load_operand(operand)?;
            }
        }
        Ok(())
    }

    /// Load string argument for print functions (expands to pointer + length).
    pub(super) fn load_string_argument_for_print(
        &mut self,
        operand: &MirOperand,
    ) -> Result<(), CompilerError> {
        debug_mir!(" LOAD_STRING: Called with operand: {:?}", operand);
        tracing::trace!(
            operand = ?operand,
            "load_string_argument_for_print called"
        );
        match operand {
            MirOperand::Constant(MirConstant::String(index)) => {
                debug_mir!(index = index, "Processing string constant");
                // For string constants, we need to expand to pointer + length
                if let Some(string_pool) = &self.string_pool {
                    if let Some(string_content) = string_pool.get(*index) {
                        debug_mir!(content = %string_content, "Found string content");
                        // Get the string offset in WASM memory using the underlying generator
                        let data_offset = self
                            .wasm_generator
                            .get_or_create_string_offset(string_content)?;
                        let str_len = string_content.len() as i32;
                        tracing::trace!(
                            offset = data_offset,
                            length = str_len,
                            "String offset and length"
                        );

                        // NOTE: data_offset points to the string structure [len|content]
                        // We need to skip the 4-byte length prefix to get to the content
                        let content_offset = data_offset + 4;

                        // Push pointer to string content (skipping 4-byte length prefix)
                        self.current_instructions
                            .push(Instruction::I32Const(content_offset as i32));
                        // Push string length
                        self.current_instructions
                            .push(Instruction::I32Const(str_len));
                    } else {
                        return Err(CompilerError::Codegen {
                            context: Box::new(crate::error::ErrorContext::new(
                                format!("String constant {} not found in string pool", index),
                                None,
                                crate::error::ErrorType::Codegen,
                                Some(crate::ast::SourceLocation::default()),
                            )),
                        });
                    }
                } else {
                    return Err(CompilerError::Codegen {
                        context: Box::new(crate::error::ErrorContext::new(
                            "String pool not initialized for print function call".to_string(),
                            None,
                            crate::error::ErrorType::Codegen,
                            Some(crate::ast::SourceLocation::default()),
                        )),
                    });
                }
            }
            MirOperand::Value(value_id) => {
                debug_mir!(" LOAD_STRING: Processing Value({:?})", value_id);

                // Check the value type to determine if we need type conversion
                let value_type = self.get_value_type(*value_id);
                debug_mir!(" LOAD_STRING: Value type is {:?}", value_type);

                // NOTE: For non-string values, we must convert to string first
                // F64 (number type) -> float_to_string
                // I32 (integer type) -> int_to_string
                // Bool (boolean type) -> bool_to_string
                // Otherwise it's a string pointer -> expand normally

                if matches!(value_type, Some(MirType::F64)) {
                    debug_mir!(
                        " LOAD_STRING: Value is f64, converting to string via float_to_string"
                    );
                    // Load the f64 value
                    self.load_operand(operand)?;
                    // Get float_to_string function index
                    let float_to_string_idx = *self
                        .wasm_generator
                        .function_map
                        .get("float_to_string")
                        .ok_or_else(|| CompilerError::Codegen {
                            context: Box::new(crate::error::ErrorContext::new(
                                "float_to_string function not found for print".to_string(),
                                None,
                                crate::error::ErrorType::Codegen,
                                None,
                            )),
                        })?;
                    // Call float_to_string(f64) -> i32 (string pointer)
                    self.current_instructions
                        .push(Instruction::Call(float_to_string_idx));

                    // Now we have a string pointer on the stack, expand it
                    let temp_local = self.alloc_temp_local(ValType::I32);
                    self.current_instructions
                        .push(Instruction::LocalSet(temp_local));

                    // Calculate content pointer (ptr + 4)
                    self.current_instructions
                        .push(Instruction::LocalGet(temp_local));
                    self.current_instructions.push(Instruction::I32Const(4));
                    self.current_instructions.push(Instruction::I32Add);

                    // Load length from memory
                    self.current_instructions
                        .push(Instruction::LocalGet(temp_local));
                    self.current_instructions
                        .push(Instruction::I32Load(wasm_encoder::MemArg {
                            offset: 0,
                            align: 2,
                            memory_index: 0,
                        }));
                } else if matches!(value_type, Some(MirType::Ptr(_))) {
                    // NOTE: Ptr(U8) values are string pointers - just expand to (content_ptr, length)
                    // This handles the result of toString() calls which return string pointers
                    debug_mir!(
                        " LOAD_STRING: Value is Ptr (string pointer), expanding to (ptr+4, len)"
                    );

                    // Load the string pointer from the local variable
                    self.load_operand(operand)?;

                    // Allocate a temporary local to hold the pointer
                    let temp_local = self.alloc_temp_local(ValType::I32);

                    // Store pointer to temp local
                    self.current_instructions
                        .push(Instruction::LocalSet(temp_local));

                    // Calculate content pointer (ptr + 4, skipping length field)
                    self.current_instructions
                        .push(Instruction::LocalGet(temp_local));
                    self.current_instructions.push(Instruction::I32Const(4));
                    self.current_instructions.push(Instruction::I32Add);

                    // Load length from memory at pointer location
                    self.current_instructions
                        .push(Instruction::LocalGet(temp_local));
                    self.current_instructions
                        .push(Instruction::I32Load(wasm_encoder::MemArg {
                            offset: 0,
                            align: 2,
                            memory_index: 0,
                        }));
                } else if matches!(value_type, Some(MirType::I32)) {
                    // NOTE: Integer values need to be converted to strings
                    debug_mir!(" LOAD_STRING: Value is i32 (integer), converting to string via int_to_string");
                    // Load the i32 value
                    self.load_operand(operand)?;
                    // Get int_to_string function index (stdlib function)
                    let int_to_string_idx = *self
                        .wasm_generator
                        .function_map
                        .get("int_to_string")
                        .ok_or_else(|| CompilerError::Codegen {
                            context: Box::new(crate::error::ErrorContext::new(
                                "int_to_string function not found for print".to_string(),
                                None,
                                crate::error::ErrorType::Codegen,
                                None,
                            )),
                        })?;
                    // Call int_to_string(i32) -> i32 (string pointer)
                    self.current_instructions
                        .push(Instruction::Call(int_to_string_idx));

                    // Now we have a string pointer on the stack, expand it
                    let temp_local = self.alloc_temp_local(ValType::I32);
                    self.current_instructions
                        .push(Instruction::LocalSet(temp_local));

                    // Calculate content pointer (ptr + 4)
                    self.current_instructions
                        .push(Instruction::LocalGet(temp_local));
                    self.current_instructions.push(Instruction::I32Const(4));
                    self.current_instructions.push(Instruction::I32Add);

                    // Load length from memory
                    self.current_instructions
                        .push(Instruction::LocalGet(temp_local));
                    self.current_instructions
                        .push(Instruction::I32Load(wasm_encoder::MemArg {
                            offset: 0,
                            align: 2,
                            memory_index: 0,
                        }));
                } else if matches!(value_type, Some(MirType::Bool)) {
                    // NOTE: Boolean values need to be converted to strings
                    debug_mir!(
                        " LOAD_STRING: Value is bool, converting to string via bool_to_string"
                    );
                    // Load the bool value
                    self.load_operand(operand)?;
                    // Get bool_to_string function index (stdlib function)
                    let bool_to_string_idx = *self
                        .wasm_generator
                        .function_map
                        .get("bool_to_string")
                        .ok_or_else(|| CompilerError::Codegen {
                            context: Box::new(crate::error::ErrorContext::new(
                                "bool_to_string function not found for print".to_string(),
                                None,
                                crate::error::ErrorType::Codegen,
                                None,
                            )),
                        })?;
                    // Call bool_to_string(i32) -> i32 (string pointer)
                    self.current_instructions
                        .push(Instruction::Call(bool_to_string_idx));

                    // Now we have a string pointer on the stack, expand it
                    let temp_local = self.alloc_temp_local(ValType::I32);
                    self.current_instructions
                        .push(Instruction::LocalSet(temp_local));

                    // Calculate content pointer (ptr + 4)
                    self.current_instructions
                        .push(Instruction::LocalGet(temp_local));
                    self.current_instructions.push(Instruction::I32Const(4));
                    self.current_instructions.push(Instruction::I32Add);

                    // Load length from memory
                    self.current_instructions
                        .push(Instruction::LocalGet(temp_local));
                    self.current_instructions
                        .push(Instruction::I32Load(wasm_encoder::MemArg {
                            offset: 0,
                            align: 2,
                            memory_index: 0,
                        }));
                } else if matches!(value_type, Some(MirType::Any)) {
                    // Any-typed value (boxed pointer): convert to string via type dispatch,
                    // then expand the resulting string pointer to (content_ptr, length).
                    debug_mir!(" LOAD_STRING: Value is Any, converting via any_to_string dispatch");
                    self.load_operand(operand)?;
                    self.emit_any_to_string()?;
                    // emit_any_to_string leaves a string pointer on the stack
                    let temp_local = self.alloc_temp_local(ValType::I32);
                    self.current_instructions
                        .push(Instruction::LocalSet(temp_local));
                    // content_ptr = str_ptr + 4
                    self.current_instructions
                        .push(Instruction::LocalGet(temp_local));
                    self.current_instructions.push(Instruction::I32Const(4));
                    self.current_instructions.push(Instruction::I32Add);
                    // length = mem[str_ptr]
                    self.current_instructions
                        .push(Instruction::LocalGet(temp_local));
                    self.current_instructions
                        .push(Instruction::I32Load(wasm_encoder::MemArg {
                            offset: 0,
                            align: 2,
                            memory_index: 0,
                        }));
                } else {
                    // String or other pointer type - load and expand normally
                    // NOTE: Always load values from their local variable and expand
                    // to (content_ptr, length). Never use cached value_to_string_index mappings
                    // because the variable may have been reassigned (e.g., html = html + "...").
                    // The mapping only records the INITIAL assignment, not the current value.
                    // This fixes the string concatenation truncation bug.
                    tracing::trace!(
                        value_id = ?value_id.0,
                        "Expanding string pointer for ValueId (always load from local)"
                    );

                    // Load the string pointer from the local variable
                    debug_mir!(" LOAD_STRING: Loading operand to stack");
                    self.load_operand(operand)?;

                    // Allocate a temporary local to hold the pointer
                    // Track type: string pointers are i32
                    let temp_local = self.alloc_temp_local(ValType::I32);

                    // Store pointer to temp local
                    debug_mir!(" LOAD_STRING: Storing pointer to temp_local");
                    self.current_instructions
                        .push(Instruction::LocalSet(temp_local));

                    // Calculate content pointer (ptr + 4, skipping length field)
                    debug_mir!(" LOAD_STRING: Calculating content_ptr = base_ptr + 4");
                    self.current_instructions
                        .push(Instruction::LocalGet(temp_local));
                    self.current_instructions.push(Instruction::I32Const(4));
                    self.current_instructions.push(Instruction::I32Add);

                    // Load length from memory at pointer location
                    debug_mir!(" LOAD_STRING: Loading length from base_ptr");
                    self.current_instructions
                        .push(Instruction::LocalGet(temp_local));
                    self.current_instructions
                        .push(Instruction::I32Load(wasm_encoder::MemArg {
                            offset: 0,
                            align: 2, // 4-byte alignment for i32
                            memory_index: 0,
                        }));

                    debug_mir!(" LOAD_STRING: String pointer expansion completed - stack should have [content_ptr, length]");
                }
            }
            _ => {
                // NOTE: For non-string operands, we need to convert them to strings first
                // and then expand to (pointer, length) format

                // Check the operand type to determine if we need type conversion
                let operand_type = self.get_operand_mir_type(operand);
                debug_mir!(" LOAD_STRING: Non-string operand type: {:?}", operand_type);

                // Load the operand onto the stack
                self.load_operand(operand)?;

                // CRITICAL: For non-string operands, we must convert to string first
                // F64 (number type) -> float_to_string
                // I32 (integer type) -> int_to_string (but not string pointers)
                // Bool (boolean type) -> bool_to_string
                if matches!(operand_type, Some(MirType::F64)) {
                    debug_mir!(" LOAD_STRING: Converting f64 to string via float_to_string");
                    // Get float_to_string function index
                    let float_to_string_idx = *self
                        .wasm_generator
                        .function_map
                        .get("float_to_string")
                        .ok_or_else(|| CompilerError::Codegen {
                            context: Box::new(crate::error::ErrorContext::new(
                                "float_to_string function not found for print".to_string(),
                                None,
                                crate::error::ErrorType::Codegen,
                                None,
                            )),
                        })?;
                    // Call float_to_string(f64) -> i32 (string pointer)
                    self.current_instructions
                        .push(Instruction::Call(float_to_string_idx));
                } else if matches!(operand_type, Some(MirType::I32)) {
                    debug_mir!(" LOAD_STRING: Converting i32 to string via int_to_string");
                    // Get int_to_string function index
                    let int_to_string_idx = *self
                        .wasm_generator
                        .function_map
                        .get("int_to_string")
                        .ok_or_else(|| CompilerError::Codegen {
                            context: Box::new(crate::error::ErrorContext::new(
                                "int_to_string function not found for print".to_string(),
                                None,
                                crate::error::ErrorType::Codegen,
                                None,
                            )),
                        })?;
                    // Call int_to_string(i32) -> i32 (string pointer)
                    self.current_instructions
                        .push(Instruction::Call(int_to_string_idx));
                } else if matches!(operand_type, Some(MirType::Bool)) {
                    debug_mir!(" LOAD_STRING: Converting bool to string via bool_to_string");
                    // Get bool_to_string function index
                    let bool_to_string_idx = *self
                        .wasm_generator
                        .function_map
                        .get("bool_to_string")
                        .ok_or_else(|| CompilerError::Codegen {
                            context: Box::new(crate::error::ErrorContext::new(
                                "bool_to_string function not found for print".to_string(),
                                None,
                                crate::error::ErrorType::Codegen,
                                None,
                            )),
                        })?;
                    // Call bool_to_string(i32) -> i32 (string pointer)
                    self.current_instructions
                        .push(Instruction::Call(bool_to_string_idx));
                }
                // For Ptr types and other string pointers, no conversion needed

                // The operand pushed a pointer to a string structure [len|content]
                // We need to expand this to (content_ptr, length) for printl

                // Allocate a temporary local to hold the pointer
                // Track type: string pointers are i32
                let temp_local = self.alloc_temp_local(ValType::I32);

                // Store pointer to temp local
                self.current_instructions
                    .push(Instruction::LocalSet(temp_local));

                // Calculate content pointer (ptr + 4, skipping length field)
                self.current_instructions
                    .push(Instruction::LocalGet(temp_local));
                self.current_instructions.push(Instruction::I32Const(4));
                self.current_instructions.push(Instruction::I32Add);

                // Load length from memory at pointer location
                self.current_instructions
                    .push(Instruction::LocalGet(temp_local));
                self.current_instructions
                    .push(Instruction::I32Load(wasm_encoder::MemArg {
                        offset: 0,
                        align: 2, // 4-byte alignment for i32
                        memory_index: 0,
                    }));
            }
        }
        debug_mir!("DEBUG MIR: load_string_argument_for_print completed successfully");
        Ok(())
    }

    /// Convert the numeric value on top of the WASM stack from `src` to `dst`.
    ///
    /// Covers `integer` ↔ `number`, `integer:64` ↔ `integer`, and
    /// `integer:64` ↔ `number` (type-system.md §5: integer widening,
    /// sized → unsized, integer → number). Types that share a WASM
    /// representation, and non-numeric types, need no instruction.
    /// `number` → integer conversions saturate and never halt
    /// (stdlib-reference.md: NaN becomes 0, out-of-range values clamp).
    pub(super) fn emit_numeric_coercion(&mut self, src: &MirType, dst: &MirType) {
        let is_i32 = |t: &MirType| {
            matches!(
                t,
                MirType::I32
                    | MirType::I8
                    | MirType::I16
                    | MirType::U8
                    | MirType::U16
                    | MirType::U32
                    | MirType::Bool
            )
        };
        let is_i64 = |t: &MirType| matches!(t, MirType::I64 | MirType::U64);
        // `integer:32u` / `integer:64u` values read their top bit as part of
        // the value: zero extension and unsigned conversions.
        let unsigned = |t: &MirType| matches!(t, MirType::U32 | MirType::U64);
        let instruction = if *src == MirType::F64 && is_i32(dst) && *dst != MirType::Bool {
            if unsigned(dst) {
                Instruction::I32TruncSatF64U
            } else {
                Instruction::I32TruncSatF64S
            }
        } else if is_i32(src) && *src != MirType::Bool && *dst == MirType::F64 {
            if unsigned(src) {
                Instruction::F64ConvertI32U
            } else {
                Instruction::F64ConvertI32S
            }
        } else if is_i32(src) && is_i64(dst) {
            if unsigned(src) {
                Instruction::I64ExtendI32U
            } else {
                Instruction::I64ExtendI32S
            }
        } else if is_i64(src) && *dst == MirType::Bool {
            // A host flag declared `"integer"` (`_api_ok`) read as a boolean.
            self.current_instructions
                .extend([Instruction::I64Const(0), Instruction::I64Ne]);
            return;
        } else if is_i64(src) && *dst == MirType::I32 && *src == MirType::I64 {
            // An `integer` (64-bit) passed where a 32-bit value is taken (a
            // list index, a text position, a runtime count): a value outside
            // the 32-bit range saturates to its nearest end, so it stays out
            // of range instead of wrapping onto a valid index. A value stored
            // into `integer:32` was range-checked before (`__integer_fit_32`).
            self.emit_saturating_i64_to_i32();
            return;
        } else if is_i64(src) && is_i32(dst) && *dst != MirType::Bool {
            Instruction::I32WrapI64
        } else if is_i64(src) && *dst == MirType::F64 {
            if unsigned(src) {
                Instruction::F64ConvertI64U
            } else {
                Instruction::F64ConvertI64S
            }
        } else if *src == MirType::F64 && is_i64(dst) {
            if unsigned(dst) {
                Instruction::I64TruncSatF64U
            } else {
                Instruction::I64TruncSatF64S
            }
        } else {
            return;
        };
        self.current_instructions.push(instruction);
    }

    /// Narrow the i64 on the stack to an i32, saturating: a value above
    /// `i32::MAX` gives `i32::MAX`, one below `i32::MIN` gives `i32::MIN`.
    pub(super) fn emit_saturating_i64_to_i32(&mut self) {
        use wasm_encoder::BlockType;
        let value = self.alloc_temp_local(ValType::I64);
        self.current_instructions.extend([
            Instruction::LocalTee(value),
            Instruction::I64Const(i64::from(i32::MAX)),
            Instruction::I64GtS,
            Instruction::If(BlockType::Result(ValType::I32)),
            Instruction::I32Const(i32::MAX),
            Instruction::Else,
            Instruction::LocalGet(value),
            Instruction::I64Const(i64::from(i32::MIN)),
            Instruction::I64LtS,
            Instruction::If(BlockType::Result(ValType::I32)),
            Instruction::I32Const(i32::MIN),
            Instruction::Else,
            Instruction::LocalGet(value),
            Instruction::I32WrapI64,
            Instruction::End,
            Instruction::End,
        ]);
    }

    /// Store value from WASM stack to local with automatic type conversion if needed.
    ///
    /// Checks if the value on the stack needs type conversion before storing.
    pub(super) fn store_to_local_with_conversion(
        &mut self,
        value_id: ValueId,
        source_type: Option<MirType>,
    ) -> Result<(), CompilerError> {
        if let Some(&local_index) = self.value_to_local.get(&value_id) {
            // Get destination type from function.locals
            if let Some(dest_type) = self.get_value_type(value_id) {
                if let Some(src_type) = source_type {
                    self.emit_numeric_coercion(&src_type, &dest_type);
                }
            }

            // Store to local
            self.current_instructions
                .push(Instruction::LocalSet(local_index));
            Ok(())
        } else {
            // NOTE: No more silent auto-allocation of missing ValueIds
            // Return proper error to surface MIR builder bugs
            // All ValueIds must be properly registered in function.locals before codegen
            Err(CompilerError::Codegen {
                context: Box::new(crate::error::ErrorContext::new(
                    format!(
                        "ValueId({:?}) not found in local variable map during store_to_local. \
                        This indicates the MIR builder did not properly allocate this value in function.locals. \
                        All result values must be pre-allocated before code generation.",
                        value_id.0
                    ),
                    Some("Ensure MIR builder adds all ValueIds to function.locals before generating instructions".to_string()),
                    crate::error::ErrorType::Codegen,
                    None,
                )),
            })
        }
    }

    /// Allocate a scratch WASM local of type `ty` in the function being
    /// generated and return its index.
    pub(super) fn alloc_temp_local(&mut self, ty: ValType) -> u32 {
        let index = self.next_local_index;
        self.next_local_index += 1;
        self.temp_local_types.insert(index, ty);
        index
    }

    /// Store value to local without type conversion (backward compatibility wrapper).
    pub(super) fn store_to_local(&mut self, value_id: ValueId) -> Result<(), CompilerError> {
        self.store_to_local_with_conversion(value_id, None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unresolved_function_reference_is_an_error() {
        // A reference to a function that was never compiled used to load
        // index 0, a handle to whatever function happens to be first.
        let mut generator = MirCodeGenerator::new();
        assert!(generator
            .load_operand(&MirOperand::Function(SymbolId(424_242)))
            .is_err());
        assert!(generator
            .load_operand(&MirOperand::NamedFunction {
                name: "not_compiled".to_string(),
                symbol_id: SymbolId(424_242),
            })
            .is_err());
        assert!(generator.referenced_function_indices.is_empty());
    }
}
