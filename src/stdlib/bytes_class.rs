//! The runtime functions of the `bytes` type (decision TYP-02,
//! type-system.md "The bytes type"), as native WASM functions.
//!
//! A `bytes` value has the layout of a string — an i32 pointer to
//! `[length: i32 @0][octets @4]` — without the UTF-8 rule
//! (`foundation/spec/platform/MEMORY_MODEL.md`). It never changes once
//! built, so `text.toBytes()` and `data.toText()` share the buffer instead
//! of copying it.
//!
//! The type checker turns every `bytes` operation into a call to one of the
//! functions below (`typechecker::tast::BYTES_*`); positions and lengths
//! are plain (64-bit) integers.
//!
//! | Function | Signature | Meaning |
//! |---|---|---|
//! | `bytes.fromList` | `(list) -> bytes` | one octet per element; an element outside 0..255 raises |
//! | `bytes.ofText` | `(string) -> bytes` | the UTF-8 encoding of a string |
//! | `bytes.length` | `(bytes) -> i64` | number of octets |
//! | `bytes.at` | `(bytes, i64) -> i64` | the octet at an index; outside the data is the trap RUN022 |
//! | `bytes.slice` | `(bytes, i64, i64) -> bytes` | octets `start..end`, both clamped like `list.slice` |
//! | `bytes.toList` | `(bytes) -> list<integer>` | the octets as integers |
//! | `bytes.toText` | `(bytes) -> string` | decodes UTF-8; invalid UTF-8 raises |
//! | `bytes.equal` | `(bytes, bytes) -> i32` | same length and same octets |

use crate::codegen::native_stdlib::STRING_DATA_OFFSET;
use crate::codegen::CodeGenerator;
use crate::error::CompilerError;
use crate::stdlib::list_class::{mem, DATA, DATA_PTR};
use crate::stdlib::{register_stdlib_function, register_stdlib_function_with_locals};
use crate::typechecker::tast::{
    BYTES_AT, BYTES_EQUAL, BYTES_FROM_LIST, BYTES_LENGTH, BYTES_OF_TEXT, BYTES_SLICE,
    BYTES_TO_LIST, BYTES_TO_TEXT,
};
use crate::types::WasmType;
use wasm_encoder::{BlockType, Instruction};

/// The trap of an index outside the data: `__bytes_index_error(data, index)`.
const BYTES_INDEX_ERROR: &str = "__bytes_index_error";

const DATA_OFFSET: i32 = STRING_DATA_OFFSET as i32;

fn missing(name: &str) -> CompilerError {
    CompilerError::codegen_error(
        format!("the bytes functions need '{name}', which was not registered"),
        None,
        None,
    )
}

/// Register the functions of the `bytes` type. Runs after the native memory
/// operations, `__string_concat`, `__int64_to_string`, `__err_raise` and
/// `__err_fatal` are registered.
pub fn register_functions(codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
    let index = |codegen: &CodeGenerator, name: &str| {
        codegen
            .get_function_index(name)
            .ok_or_else(|| missing(name))
    };
    let malloc = index(codegen, "__malloc")?;
    let concat = index(codegen, "__string_concat")?;
    let int64_to_string = index(codegen, "__int64_to_string")?;
    let err_raise = index(codegen, "__err_raise")?;
    let err_fatal = index(codegen, "__err_fatal")?;

    let prefix = codegen.get_or_create_string_offset("error[RUN022]: index ")?;
    let middle = codegen.get_or_create_string_offset(" is outside bytes of length ")?;
    let index_error = register_stdlib_function(
        codegen,
        BYTES_INDEX_ERROR,
        &[WasmType::I32, WasmType::I64],
        None,
        gen_index_error(int64_to_string, concat, err_fatal, prefix, middle),
    )?;

    // text.toBytes(): the string's buffer is its UTF-8 encoding.
    register_stdlib_function(
        codegen,
        BYTES_OF_TEXT,
        &[WasmType::I32],
        Some(WasmType::I32),
        vec![Instruction::LocalGet(0)],
    )?;

    register_stdlib_function(
        codegen,
        BYTES_LENGTH,
        &[WasmType::I32],
        Some(WasmType::I64),
        vec![
            Instruction::LocalGet(0),
            Instruction::I32Load(mem(0, 2)),
            Instruction::I64ExtendI32U,
        ],
    )?;

    register_stdlib_function(
        codegen,
        BYTES_AT,
        &[WasmType::I32, WasmType::I64],
        Some(WasmType::I64),
        gen_at(index_error),
    )?;

    register_stdlib_function_with_locals(
        codegen,
        BYTES_SLICE,
        &[WasmType::I32, WasmType::I64, WasmType::I64],
        Some(WasmType::I32),
        &[WasmType::I64, WasmType::I32, WasmType::I32, WasmType::I32],
        gen_slice(malloc),
    )?;

    register_stdlib_function_with_locals(
        codegen,
        BYTES_TO_LIST,
        &[WasmType::I32],
        Some(WasmType::I32),
        &[WasmType::I32, WasmType::I32, WasmType::I32],
        gen_to_list(malloc),
    )?;

    let from_list_prefix = codegen.get_or_create_string_offset("bytes.fromList: element ")?;
    let from_list_middle = codegen.get_or_create_string_offset(" is ")?;
    let from_list_suffix = codegen.get_or_create_string_offset(", outside 0 to 255")?;
    register_stdlib_function_with_locals(
        codegen,
        BYTES_FROM_LIST,
        &[WasmType::I32],
        Some(WasmType::I32),
        &[WasmType::I32, WasmType::I32, WasmType::I32, WasmType::I64],
        gen_from_list(
            malloc,
            FromListError {
                concat,
                int64_to_string,
                err_raise,
                prefix: from_list_prefix,
                middle: from_list_middle,
                suffix: from_list_suffix,
            },
        ),
    )?;

    let invalid_text =
        codegen.get_or_create_string_offset("bytes.toText: the data is not valid UTF-8")?;
    register_stdlib_function_with_locals(
        codegen,
        BYTES_TO_TEXT,
        &[WasmType::I32],
        Some(WasmType::I32),
        &[WasmType::I32; 5],
        gen_to_text(err_raise, invalid_text),
    )?;

    register_stdlib_function_with_locals(
        codegen,
        BYTES_EQUAL,
        &[WasmType::I32, WasmType::I32],
        Some(WasmType::I32),
        &[WasmType::I32, WasmType::I32],
        gen_equal(),
    )?;

    Ok(())
}

/// `__bytes_index_error(data, index)`: the trap RUN022, "index <i> is
/// outside bytes of length <n>": the message is printed and the program
/// stops; `onError` never sees it (decision 2.1).
fn gen_index_error(
    int64_to_string: u32,
    concat: u32,
    err_fatal: u32,
    prefix: u32,
    middle: u32,
) -> Vec<Instruction<'static>> {
    vec![
        Instruction::I32Const(prefix as i32),
        Instruction::LocalGet(1),
        Instruction::Call(int64_to_string),
        Instruction::Call(concat),
        Instruction::I32Const(middle as i32),
        Instruction::Call(concat),
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::I64ExtendI32U,
        Instruction::Call(int64_to_string),
        Instruction::Call(concat),
        Instruction::Call(err_fatal),
    ]
}

/// `bytes.at(data, index)`: params 0 data, 1 index (i64). One unsigned
/// compare covers a negative index.
fn gen_at(index_error: u32) -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(1),
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::I64ExtendI32U,
        Instruction::I64GeU,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(0),
        Instruction::LocalGet(1),
        Instruction::Call(index_error),
        Instruction::Unreachable,
        Instruction::End,
        Instruction::LocalGet(0),
        Instruction::LocalGet(1),
        Instruction::I32WrapI64,
        Instruction::I32Add,
        Instruction::I32Load8U(mem(DATA_OFFSET as u64, 0)),
        Instruction::I64ExtendI32U,
    ]
}

/// `bytes.slice(data, start, end)`: the octets `start..end` as new data,
/// with `start` clamped to `0..=length` and `end` to `start..=length`, as
/// `list.slice` does.
///
/// params 0 data (then the source address), 1 start (i64), 2 end (i64);
/// locals 3 length (i64), 4 count, 5 result, 6 destination address.
fn gen_slice(malloc: u32) -> Vec<Instruction<'static>> {
    // clamp(value_local, low, high) for i64 locals, in place.
    let clamp = |local: u32, low: Instruction<'static>, high: u32| {
        vec![
            // value = max(value, low)
            Instruction::LocalGet(local),
            low.clone(),
            Instruction::LocalGet(local),
            low,
            Instruction::I64GtS,
            Instruction::Select,
            Instruction::LocalSet(local),
            // value = min(value, high)
            Instruction::LocalGet(local),
            Instruction::LocalGet(high),
            Instruction::LocalGet(local),
            Instruction::LocalGet(high),
            Instruction::I64LtS,
            Instruction::Select,
            Instruction::LocalSet(local),
        ]
    };
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::I64ExtendI32U,
        Instruction::LocalSet(3),
    ];
    v.extend(clamp(1, Instruction::I64Const(0), 3));
    v.extend(clamp(2, Instruction::LocalGet(1), 3));
    v.extend([
        // count = end - start
        Instruction::LocalGet(2),
        Instruction::LocalGet(1),
        Instruction::I64Sub,
        Instruction::I32WrapI64,
        Instruction::LocalSet(4),
        // result = malloc(4 + count); result.length = count
        Instruction::LocalGet(4),
        Instruction::I32Const(DATA_OFFSET),
        Instruction::I32Add,
        Instruction::Call(malloc),
        Instruction::LocalSet(5),
        Instruction::LocalGet(5),
        Instruction::LocalGet(4),
        Instruction::I32Store(mem(0, 2)),
        // the source address goes in local 0: data + 4 + start
        Instruction::LocalGet(0),
        Instruction::I32Const(DATA_OFFSET),
        Instruction::I32Add,
        Instruction::LocalGet(1),
        Instruction::I32WrapI64,
        Instruction::I32Add,
        Instruction::LocalSet(0),
        // the destination address: result + 4
        Instruction::LocalGet(5),
        Instruction::I32Const(DATA_OFFSET),
        Instruction::I32Add,
        Instruction::LocalSet(6),
    ]);
    // Copy `count` octets, counting down.
    v.extend([
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(4),
        Instruction::I32Eqz,
        Instruction::BrIf(1),
        Instruction::LocalGet(6),
        Instruction::LocalGet(0),
        Instruction::I32Load8U(mem(0, 0)),
        Instruction::I32Store8(mem(0, 0)),
        Instruction::LocalGet(0),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(0),
        Instruction::LocalGet(6),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(6),
        Instruction::LocalGet(4),
        Instruction::I32Const(1),
        Instruction::I32Sub,
        Instruction::LocalSet(4),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(5),
    ]);
    v
}

/// `bytes.toList(data)`: a new `list<integer>` (8-byte elements) holding
/// the octets. params 0 data; locals 1 length, 2 list, 3 i.
fn gen_to_list(malloc: u32) -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(1),
        // list = malloc(16 + length * 8)
        Instruction::LocalGet(1),
        Instruction::I32Const(8),
        Instruction::I32Mul,
        Instruction::I32Const(DATA),
        Instruction::I32Add,
        Instruction::Call(malloc),
        Instruction::LocalSet(2),
        // size, capacity (4-byte slots), data, flags
        Instruction::LocalGet(2),
        Instruction::LocalGet(1),
        Instruction::I32Store(mem(0, 2)),
        Instruction::LocalGet(2),
        Instruction::LocalGet(1),
        Instruction::I32Const(2),
        Instruction::I32Mul,
        Instruction::I32Store(mem(4, 2)),
        Instruction::LocalGet(2),
        Instruction::LocalGet(2),
        Instruction::I32Const(DATA),
        Instruction::I32Add,
        Instruction::I32Store(mem(DATA_PTR, 2)),
        Instruction::LocalGet(2),
        Instruction::I32Const(0),
        Instruction::I32Store(mem(12, 2)),
        // elements
        Instruction::I32Const(0),
        Instruction::LocalSet(3),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(3),
        Instruction::LocalGet(1),
        Instruction::I32GeU,
        Instruction::BrIf(1),
        Instruction::LocalGet(2),
        Instruction::LocalGet(3),
        Instruction::I32Const(8),
        Instruction::I32Mul,
        Instruction::I32Add,
        Instruction::LocalGet(0),
        Instruction::LocalGet(3),
        Instruction::I32Add,
        Instruction::I32Load8U(mem(DATA_OFFSET as u64, 0)),
        Instruction::I64ExtendI32U,
        Instruction::I64Store(mem(DATA as u64, 3)),
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(2),
    ]
}

/// The pieces of the `bytes.fromList` failure message.
struct FromListError {
    concat: u32,
    int64_to_string: u32,
    err_raise: u32,
    prefix: u32,
    middle: u32,
    suffix: u32,
}

/// `bytes.fromList(values)`: one octet per element of a `list<integer>`.
/// An element outside 0..255 raises "bytes.fromList: element <i> is <v>,
/// outside 0 to 255", which `onError` handles.
///
/// params 0 list; locals 1 length, 2 result, 3 i, 4 value (i64).
fn gen_from_list(malloc: u32, error: FromListError) -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(1),
        Instruction::LocalGet(1),
        Instruction::I32Const(DATA_OFFSET),
        Instruction::I32Add,
        Instruction::Call(malloc),
        Instruction::LocalSet(2),
        Instruction::LocalGet(2),
        Instruction::LocalGet(1),
        Instruction::I32Store(mem(0, 2)),
        Instruction::I32Const(0),
        Instruction::LocalSet(3),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(3),
        Instruction::LocalGet(1),
        Instruction::I32GeU,
        Instruction::BrIf(1),
        // value = data[i] (8-byte elements, read through the header's data)
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(DATA_PTR, 2)),
        Instruction::LocalGet(3),
        Instruction::I32Const(8),
        Instruction::I32Mul,
        Instruction::I32Add,
        Instruction::I64Load(mem(0, 3)),
        Instruction::LocalSet(4),
        // outside 0..255 (unsigned compare covers a negative value): raise
        Instruction::LocalGet(4),
        Instruction::I64Const(255),
        Instruction::I64GtU,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(error.prefix as i32),
        Instruction::LocalGet(3),
        Instruction::I64ExtendI32U,
        Instruction::Call(error.int64_to_string),
        Instruction::Call(error.concat),
        Instruction::I32Const(error.middle as i32),
        Instruction::Call(error.concat),
        Instruction::LocalGet(4),
        Instruction::Call(error.int64_to_string),
        Instruction::Call(error.concat),
        Instruction::I32Const(error.suffix as i32),
        Instruction::Call(error.concat),
        Instruction::Call(error.err_raise),
        Instruction::LocalGet(2),
        Instruction::Return,
        Instruction::End,
        Instruction::LocalGet(2),
        Instruction::LocalGet(3),
        Instruction::I32Add,
        Instruction::LocalGet(4),
        Instruction::I32WrapI64,
        Instruction::I32Store8(mem(DATA_OFFSET as u64, 0)),
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(2),
    ]
}

/// `bytes.toText(data)`: the data as a string when it is valid UTF-8
/// (RFC 3629: no overlong forms, no surrogates, nothing above U+10FFFF);
/// otherwise it raises "bytes.toText: the data is not valid UTF-8". The
/// buffer is shared, since neither value ever changes.
///
/// params 0 data; locals 1 length, 2 i, 3 byte, 4 continuation count,
/// 5 second byte.
fn gen_to_text(err_raise: u32, invalid: u32) -> Vec<Instruction<'static>> {
    let byte_at = |offset: i32| {
        vec![
            Instruction::LocalGet(0),
            Instruction::LocalGet(2),
            Instruction::I32Add,
            Instruction::I32Load8U(mem((DATA_OFFSET + offset) as u64, 0)),
        ]
    };
    let fail = vec![
        Instruction::I32Const(invalid as i32),
        Instruction::Call(err_raise),
        Instruction::LocalGet(0),
        Instruction::Return,
    ];
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(1),
        Instruction::I32Const(0),
        Instruction::LocalSet(2),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(2),
        Instruction::LocalGet(1),
        Instruction::I32GeU,
        Instruction::BrIf(1),
    ];
    v.extend(byte_at(0));
    v.extend([
        Instruction::LocalSet(3),
        // ASCII: one byte
        Instruction::LocalGet(3),
        Instruction::I32Const(0x80),
        Instruction::I32LtU,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(2),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(2),
        Instruction::Br(1),
        Instruction::End,
        // continuation count from the lead byte: C2..DF 1, E0..EF 2,
        // F0..F4 3; anything else (80..C1, F5..FF) is invalid.
        Instruction::I32Const(0),
        Instruction::LocalSet(4),
        Instruction::LocalGet(3),
        Instruction::I32Const(0xC2),
        Instruction::I32GeU,
        Instruction::LocalGet(3),
        Instruction::I32Const(0xDF),
        Instruction::I32LeU,
        Instruction::I32And,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(1),
        Instruction::LocalSet(4),
        Instruction::End,
        Instruction::LocalGet(3),
        Instruction::I32Const(0xE0),
        Instruction::I32GeU,
        Instruction::LocalGet(3),
        Instruction::I32Const(0xEF),
        Instruction::I32LeU,
        Instruction::I32And,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(2),
        Instruction::LocalSet(4),
        Instruction::End,
        Instruction::LocalGet(3),
        Instruction::I32Const(0xF0),
        Instruction::I32GeU,
        Instruction::LocalGet(3),
        Instruction::I32Const(0xF4),
        Instruction::I32LeU,
        Instruction::I32And,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(3),
        Instruction::LocalSet(4),
        Instruction::End,
        Instruction::LocalGet(4),
        Instruction::I32Eqz,
        Instruction::If(BlockType::Empty),
    ]);
    v.extend(fail.clone());
    v.extend([
        Instruction::End,
        // the sequence must fit: i + count < length
        Instruction::LocalGet(2),
        Instruction::LocalGet(4),
        Instruction::I32Add,
        Instruction::LocalGet(1),
        Instruction::I32GeU,
        Instruction::If(BlockType::Empty),
    ]);
    v.extend(fail.clone());
    v.push(Instruction::End);
    // The second byte has a narrower range after E0, ED, F0 and F4
    // (overlong forms, surrogates, above U+10FFFF): low..=high, else 80..BF.
    v.extend(byte_at(1));
    v.extend([
        Instruction::LocalSet(5),
        // low bound
        Instruction::LocalGet(5),
        Instruction::I32Const(0xA0),
        Instruction::I32Const(0x90),
        Instruction::I32Const(0x80),
        Instruction::LocalGet(3),
        Instruction::I32Const(0xF0),
        Instruction::I32Eq,
        Instruction::Select,
        Instruction::LocalGet(3),
        Instruction::I32Const(0xE0),
        Instruction::I32Eq,
        Instruction::Select,
        Instruction::I32LtU,
        // high bound
        Instruction::LocalGet(5),
        Instruction::I32Const(0x9F),
        Instruction::I32Const(0x8F),
        Instruction::I32Const(0xBF),
        Instruction::LocalGet(3),
        Instruction::I32Const(0xF4),
        Instruction::I32Eq,
        Instruction::Select,
        Instruction::LocalGet(3),
        Instruction::I32Const(0xED),
        Instruction::I32Eq,
        Instruction::Select,
        Instruction::I32GtU,
        Instruction::I32Or,
        Instruction::If(BlockType::Empty),
    ]);
    v.extend(fail.clone());
    v.push(Instruction::End);
    // The third and fourth bytes are 80..BF.
    for (offset, needed) in [(2, 2), (3, 3)] {
        v.extend([
            Instruction::LocalGet(4),
            Instruction::I32Const(needed),
            Instruction::I32GeU,
            Instruction::If(BlockType::Empty),
        ]);
        v.extend(byte_at(offset));
        v.extend([
            Instruction::I32Const(0xC0),
            Instruction::I32And,
            Instruction::I32Const(0x80),
            Instruction::I32Ne,
            Instruction::If(BlockType::Empty),
        ]);
        v.extend(fail.clone());
        v.extend([Instruction::End, Instruction::End]);
    }
    v.extend([
        // i = i + 1 + count
        Instruction::LocalGet(2),
        Instruction::LocalGet(4),
        Instruction::I32Add,
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(2),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(0),
    ]);
    v
}

/// `bytes.equal(a, b)`: 1 when both have the same length and the same
/// octets in order. params 0 a, 1 b; locals 2 length, 3 i.
fn gen_equal() -> Vec<Instruction<'static>> {
    let mut v = vec![
        // the same buffer
        Instruction::LocalGet(0),
        Instruction::LocalGet(1),
        Instruction::I32Eq,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(1),
        Instruction::Return,
        Instruction::End,
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalTee(2),
        Instruction::LocalGet(1),
        Instruction::I32Load(mem(0, 2)),
        Instruction::I32Ne,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(0),
        Instruction::Return,
        Instruction::End,
    ];
    v.extend(copy_compare_loop());
    v.push(Instruction::I32Const(1));
    v
}

/// The octet loop of [`gen_equal`]: returns 0 at the first difference.
fn copy_compare_loop() -> Vec<Instruction<'static>> {
    vec![
        Instruction::I32Const(0),
        Instruction::LocalSet(3),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(3),
        Instruction::LocalGet(2),
        Instruction::I32GeU,
        Instruction::BrIf(1),
        Instruction::LocalGet(0),
        Instruction::LocalGet(3),
        Instruction::I32Add,
        Instruction::I32Load8U(mem(DATA_OFFSET as u64, 0)),
        Instruction::LocalGet(1),
        Instruction::LocalGet(3),
        Instruction::I32Add,
        Instruction::I32Load8U(mem(DATA_OFFSET as u64, 0)),
        Instruction::I32Ne,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(0),
        Instruction::Return,
        Instruction::End,
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
    ]
}
