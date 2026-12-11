//! Class JSON runtime — what lets a class instance travel through `any`.
//!
//! Every class instance starts with an object header,
//! `CLASS_HEADER_MARK | class_id` (MEMORY_MODEL.md "Class instance"). A class
//! instance boxed into `any` keeps the instance as its payload (tag 6), so it
//! unboxes to the same instance; the header tells the runtime which class it
//! is. The JSON hosts only understand JSON-tree objects (BOXED_ANY_ABI §3.3),
//! so before a value reaches a JSON bridge the compiler converts every boxed
//! instance in it with the functions emitted here, after the MIR functions:
//!
//! | Function | Signature | Does |
//! |---|---|---|
//! | `__json_tree_instance` | `(instance) -> any` | the JSON object of the instance's own class (switch over the header calling `__json_tree_ClassName`), or a null box for a null instance |
//! | `__json_normalize` | `(any) -> any` | the same value with every boxed instance inside it replaced by its object; containers are copied only when something in them changed, so the caller's value is never modified |
//! | `__any_to_instance` | `(any) -> instance` | the instance an `any` holds, 0 (null) for null; any other value raises an error |
//! | `__instance_text_box` | `(instance) -> any` | the string box of the instance's `toString()` (`__instance_to_string`, a MIR function) |
//! | `__text_normalize` | `(any) -> any` | `__json_normalize` with every boxed instance replaced by the string of its `toString()`: what the readable text of a collection encodes |
//!
//! The functions exist only in programs that declare classes; MIR bodies call
//! them by name, so `preregister_class_json_runtime` reserves their indices
//! before the MIR functions are generated.

use super::*;
use crate::mir::mir_types::{CLASS_HEADER_MARK, CLASS_HEADER_MARK_MASK};
use crate::types::WasmType;
use wasm_encoder::MemArg;

const TREE_INSTANCE: &str = "__json_tree_instance";
const NORMALIZE: &str = "__json_normalize";
const ANY_TO_INSTANCE: &str = "__any_to_instance";
const INSTANCE_TEXT_BOX: &str = "__instance_text_box";
use crate::mir::mir_types::TEXT_NORMALIZE;
/// The error `__any_to_instance` raises for a value that is not an instance
/// (a JSON object, a list, a string, a number): no conversion decodes one
/// into a class (type-system.md §9 only lets an `any` hold an instance).
const NOT_AN_INSTANCE_MESSAGE: &str = "value is not a class instance";

/// The runtime functions in emission order.
pub(super) const RUNTIME_FUNCTIONS: [&str; 5] = [
    TREE_INSTANCE,
    NORMALIZE,
    ANY_TO_INSTANCE,
    INSTANCE_TEXT_BOX,
    TEXT_NORMALIZE,
];

fn mem(offset: u64) -> MemArg {
    MemArg {
        offset,
        align: 2,
        memory_index: 0,
    }
}

/// Push a new 12-byte null box (tag 0, BOXED_ANY_ABI §2) into local
/// `box_local`. The allocator does not zero memory, so every word is written.
fn null_box(malloc: u32, box_local: u32) -> Vec<Instruction<'static>> {
    let mut code = vec![
        Instruction::I32Const(12),
        Instruction::Call(malloc),
        Instruction::LocalSet(box_local),
    ];
    for offset in [0, 4, 8] {
        code.extend([
            Instruction::LocalGet(box_local),
            Instruction::I32Const(0),
            Instruction::I32Store(mem(offset)),
        ]);
    }
    code
}

/// Leave 1 when the word at the address in `local` is an object header.
fn is_instance(local: u32) -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(local),
        Instruction::I32Load(mem(0)),
        Instruction::I32Const(CLASS_HEADER_MARK_MASK as i32),
        Instruction::I32And,
        Instruction::I32Const(CLASS_HEADER_MARK as i32),
        Instruction::I32Eq,
    ]
}

impl MirCodeGenerator<'_> {
    /// Reserve the runtime's function indices, starting at `base` (the index
    /// right after the last MIR function).
    pub(super) fn preregister_class_json_runtime(&mut self, base: u32) {
        for (offset, name) in self.class_json_runtime_names().into_iter().enumerate() {
            self.wasm_generator
                .function_map
                .insert(name, base + offset as u32);
        }
    }

    /// The runtime's functions in emission order: [`RUNTIME_FUNCTIONS`],
    /// then the `any` → class conversions. None without classes.
    pub(super) fn class_json_runtime_names(&self) -> Vec<String> {
        if self.class_json_trees.is_empty() {
            return Vec::new();
        }
        RUNTIME_FUNCTIONS
            .iter()
            .map(|name| (*name).to_string())
            .chain(self.instance_conversions.keys().cloned())
            .collect()
    }

    /// Emit the runtime at the indices reserved from `base`.
    pub(super) fn emit_class_json_runtime(&mut self, base: u32) -> Result<(), CompilerError> {
        if self.class_json_trees.is_empty() {
            return Ok(());
        }
        let malloc = self.runtime_function_index("__malloc")?;
        let memcpy = self.runtime_function_index("__memcpy")?;
        // A conversion out of `any` that fails is RUN021 (decision 1.10).
        let err_raise = self.runtime_function_index("__err_raise_code")?;
        let run021 = self
            .wasm_generator
            .get_or_create_string_offset(crate::stdlib::json_class::ANY_CONVERSION_CODE)?
            as i32;
        let not_an_instance = self
            .wasm_generator
            .get_or_create_string_offset(NOT_AN_INSTANCE_MESSAGE)?;
        let instance_to_string =
            self.runtime_function_index(crate::mir::mir_types::INSTANCE_TO_STRING)?;
        let tree_instance = base;
        let normalize = base + 1;
        let any_to_instance = base + 2;
        let instance_text_box = base + 3;
        let text_normalize = base + 4;

        let mut dispatch = Vec::new();
        for (class_id, tree_symbol) in &self.class_json_trees {
            let tree_index = *self
                .symbol_to_function_index
                .get(tree_symbol)
                .ok_or_else(|| {
                    CompilerError::codegen_error(
                        format!(
                            "class JSON builder SymbolId({}) has no WASM function index",
                            tree_symbol.0
                        ),
                        None,
                        None,
                    )
                })?;
            dispatch.push((crate::mir::class_header_word(*class_id), tree_index));
        }

        let mut bodies = vec![
            (
                TREE_INSTANCE.to_string(),
                vec![WasmType::I32; 2],
                Self::tree_instance_body(malloc, &dispatch),
            ),
            (
                NORMALIZE.to_string(),
                vec![WasmType::I32; 12],
                Self::normalize_body(malloc, memcpy, tree_instance, normalize),
            ),
            (
                ANY_TO_INSTANCE.to_string(),
                vec![WasmType::I32],
                Self::any_to_instance_body(err_raise, run021, not_an_instance),
            ),
            (
                INSTANCE_TEXT_BOX.to_string(),
                vec![WasmType::I32],
                Self::instance_text_box_body(malloc, instance_to_string),
            ),
            (
                TEXT_NORMALIZE.to_string(),
                vec![WasmType::I32; 12],
                Self::normalize_body(malloc, memcpy, instance_text_box, text_normalize),
            ),
        ];
        for (name, conversion) in self.instance_conversions.clone() {
            let message = self
                .wasm_generator
                .get_or_create_string_offset(&conversion.message)?;
            let headers: Vec<i32> = conversion
                .class_ids
                .iter()
                .map(|id| crate::mir::class_header_word(*id))
                .collect();
            bodies.push((
                name,
                vec![WasmType::I32],
                Self::instance_conversion_body(
                    any_to_instance,
                    err_raise,
                    run021,
                    message,
                    &headers,
                ),
            ));
        }
        for (offset, (name, locals, body)) in bodies.into_iter().enumerate() {
            let index = self.wasm_generator.register_function_with_locals(
                &name,
                &[WasmType::I32],
                Some(WasmType::I32),
                &locals,
                &body,
            )?;
            if index != base + offset as u32 {
                return Err(CompilerError::codegen_error(
                    format!(
                        "{} was emitted at function index {} but calls were compiled for {}",
                        name,
                        index,
                        base + offset as u32
                    ),
                    None,
                    None,
                ));
            }
        }
        Ok(())
    }

    fn runtime_function_index(&self, name: &str) -> Result<u32, CompilerError> {
        self.wasm_generator
            .function_map
            .get(name)
            .copied()
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    format!("{name} is not registered; the class JSON runtime needs it"),
                    None,
                    None,
                )
            })
    }

    /// `__json_tree_instance(instance)`. Locals: 0 instance, 1 header, 2 box.
    fn tree_instance_body(malloc: u32, dispatch: &[(i32, u32)]) -> Vec<Instruction<'static>> {
        let mut code = vec![
            Instruction::LocalGet(0),
            Instruction::I32Eqz,
            Instruction::If(BlockType::Empty),
        ];
        code.extend(null_box(malloc, 2));
        code.extend([
            Instruction::LocalGet(2),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(0),
            Instruction::I32Load(mem(0)),
            Instruction::LocalSet(1),
        ]);
        for (header, tree_index) in dispatch {
            code.extend([
                Instruction::LocalGet(1),
                Instruction::I32Const(*header),
                Instruction::I32Eq,
                Instruction::If(BlockType::Empty),
                Instruction::LocalGet(0),
                Instruction::Call(*tree_index),
                Instruction::Return,
                Instruction::End,
            ]);
        }
        // Not an instance of a class of this program: null.
        code.extend(null_box(malloc, 2));
        code.push(Instruction::LocalGet(2));
        code
    }

    /// `__instance_text_box(instance)`: a string box (tag 4) holding
    /// `__instance_to_string(instance)`. Locals: 0 instance, 1 box.
    fn instance_text_box_body(malloc: u32, instance_to_string: u32) -> Vec<Instruction<'static>> {
        use Instruction::*;
        vec![
            I32Const(12),
            Call(malloc),
            LocalTee(1),
            I32Const(AnyTypeTag::String.as_i32()),
            I32Store(mem(0)),
            LocalGet(1),
            LocalGet(0),
            Call(instance_to_string),
            I32Store(mem(4)),
            LocalGet(1),
            I32Const(0),
            I32Store(mem(8)),
            LocalGet(1),
        ]
    }

    /// `__json_normalize(box)` (and `__text_normalize`, with
    /// `__instance_text_box` as `tree_instance`). Locals: 0 box, 1 tag, 2 payload, 3 count,
    /// 4 i, 5 child, 6 normalized child, 7 copy, 8 copy size, 9 slot,
    /// 10 new box, 11 first value offset, 12 stride.
    fn normalize_body(
        malloc: u32,
        memcpy: u32,
        tree_instance: u32,
        normalize: u32,
    ) -> Vec<Instruction<'static>> {
        use Instruction::*;
        let mut code = vec![LocalGet(0), I32Eqz, If(BlockType::Empty)];
        // An `any` holding null as a raw 0 (an `any` function returning null).
        code.extend(null_box(malloc, 10));
        code.extend([LocalGet(10), Return, End]);
        // Only objects (6) and arrays (5) can hold instances.
        code.extend([
            LocalGet(0),
            I32Load(mem(0)),
            LocalTee(1),
            I32Const(AnyTypeTag::Object.as_i32()),
            I32Eq,
            LocalGet(1),
            I32Const(AnyTypeTag::List.as_i32()),
            I32Eq,
            I32Or,
            I32Eqz,
            If(BlockType::Empty),
            LocalGet(0),
            Return,
            End,
            LocalGet(0),
            I32Load(mem(4)),
            LocalTee(2),
            I32Eqz,
            If(BlockType::Empty),
        ]);
        code.extend(null_box(malloc, 10));
        code.extend([
            LocalGet(10),
            Return,
            End,
            LocalGet(1),
            I32Const(AnyTypeTag::Object.as_i32()),
            I32Eq,
            If(BlockType::Empty),
        ]);
        // A boxed instance becomes the object of its class (whose own `any`
        // members may hold instances in turn).
        code.extend(is_instance(2));
        code.extend([
            If(BlockType::Empty),
            LocalGet(2),
            Call(tree_instance),
            Call(normalize),
            Return,
            End,
            // An object is a `pairs<string, any>`: (key, value) entries.
            I32Const(4),
            LocalSet(11),
            I32Const(8),
            LocalSet(12),
            Else,
            // A list is a `list<any>`: one value per slot.
            I32Const(0),
            LocalSet(11),
            I32Const(4),
            LocalSet(12),
            End,
            LocalGet(2),
            I32Load(mem(0)),
            LocalSet(3),
            I32Const(0),
            LocalSet(4),
            I32Const(0),
            LocalSet(7),
            Block(BlockType::Empty),
            Loop(BlockType::Empty),
            LocalGet(4),
            LocalGet(3),
            I32GeS,
            BrIf(1),
            // slot = payload.data + first + i * stride
            LocalGet(2),
            I32Load(mem(8)),
            LocalGet(11),
            I32Add,
            LocalGet(4),
            LocalGet(12),
            I32Mul,
            I32Add,
            LocalTee(9),
            I32Load(mem(0)),
            LocalTee(5),
            Call(normalize),
            LocalTee(6),
            LocalGet(5),
            I32Ne,
            If(BlockType::Empty),
            // First change: copy the collection (a new header and its
            // slots), then patch the copy.
            LocalGet(7),
            I32Eqz,
            If(BlockType::Empty),
            LocalGet(3),
            LocalGet(12),
            I32Mul,
            LocalTee(8),
            I32Const(16),
            I32Add,
            Call(malloc),
            LocalTee(7),
            LocalGet(3),
            I32Store(mem(0)),
            LocalGet(7),
            LocalGet(3),
            I32Store(mem(4)),
            LocalGet(7),
            LocalGet(7),
            I32Const(16),
            I32Add,
            I32Store(mem(8)),
            LocalGet(7),
            I32Const(0),
            I32Store(mem(12)),
            LocalGet(7),
            I32Const(16),
            I32Add,
            LocalGet(2),
            I32Load(mem(8)),
            LocalGet(8),
            Call(memcpy),
            End,
            LocalGet(7),
            I32Const(16),
            I32Add,
            LocalGet(9),
            LocalGet(2),
            I32Load(mem(8)),
            I32Sub,
            I32Add,
            LocalGet(6),
            I32Store(mem(0)),
            End,
            LocalGet(4),
            I32Const(1),
            I32Add,
            LocalSet(4),
            Br(0),
            End,
            End,
            // Unchanged: the caller's own value.
            LocalGet(7),
            I32Eqz,
            If(BlockType::Empty),
            LocalGet(0),
            Return,
            End,
            I32Const(12),
            Call(malloc),
            LocalTee(10),
            LocalGet(1),
            I32Store(mem(0)),
            LocalGet(10),
            LocalGet(7),
            I32Store(mem(4)),
            LocalGet(10),
            I32Const(0),
            I32Store(mem(8)),
            LocalGet(10),
        ]);
        code
    }

    /// `__any_to_instance_Name(box)`: `__any_to_instance(box)`, then an
    /// error unless the instance's header is one of `headers` (the classes
    /// the target accepts). Null stays null. Locals: 0 box, 1 instance.
    fn instance_conversion_body(
        any_to_instance: u32,
        err_raise: u32,
        failure_code: i32,
        message: u32,
        headers: &[i32],
    ) -> Vec<Instruction<'static>> {
        use Instruction::*;
        // A null value, or an error `__any_to_instance` raised: 0.
        let mut code = vec![
            LocalGet(0),
            Call(any_to_instance),
            LocalTee(1),
            I32Eqz,
            If(BlockType::Empty),
            I32Const(0),
            Return,
            End,
            Block(BlockType::Empty),
        ];
        for header in headers {
            code.extend([
                LocalGet(1),
                I32Load(mem(0)),
                I32Const(*header),
                I32Eq,
                BrIf(0),
            ]);
        }
        code.extend([
            I32Const(message as i32),
            I32Const(failure_code),
            Call(err_raise),
            I32Const(0),
            Return,
            End,
            LocalGet(1),
        ]);
        code
    }

    /// `__any_to_instance(box)`. Locals: 0 box, 1 payload.
    fn any_to_instance_body(
        err_raise: u32,
        code: i32,
        not_an_instance: u32,
    ) -> Vec<Instruction<'static>> {
        use Instruction::*;
        let raise = [
            I32Const(not_an_instance as i32),
            I32Const(code),
            Call(err_raise),
            I32Const(0),
            Return,
        ];
        // A null pointer, a null box and a null instance are null.
        let mut code = vec![
            LocalGet(0),
            I32Eqz,
            If(BlockType::Empty),
            I32Const(0),
            Return,
            End,
            LocalGet(0),
            I32Load(mem(0)),
            I32Eqz,
            If(BlockType::Empty),
            I32Const(0),
            Return,
            End,
            // Not an object: raise.
            LocalGet(0),
            I32Load(mem(0)),
            I32Const(AnyTypeTag::Object.as_i32()),
            I32Ne,
            If(BlockType::Empty),
        ];
        code.extend(raise.clone());
        code.extend([
            End,
            LocalGet(0),
            I32Load(mem(4)),
            LocalTee(1),
            I32Eqz,
            If(BlockType::Empty),
            I32Const(0),
            Return,
            End,
        ]);
        // An object without an object header is a JSON object: raise.
        code.extend(is_instance(1));
        code.extend([I32Eqz, If(BlockType::Empty)]);
        code.extend(raise);
        code.extend([End, LocalGet(1)]);
        code
    }
}
