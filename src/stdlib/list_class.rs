//! List methods implemented as native WASM functions.
//!
//! All functions operate on the standard list layout
//! (see `foundation/spec/platform/MEMORY_MODEL.md`):
//!
//! ```text
//! [length: i32 @0][capacity: i32 @4][data: i32 @8][flags: i32 @12][first elements @16]
//! ```
//!
//! `data` is the address of the elements. A new list keeps them inline,
//! right after the header (`data = list + 16`); growing moves them to a
//! larger block and updates `data`, so the list's own address never changes
//! and every holder of the list sees the change (MEMORY_MODEL.md).
//! `capacity` counts the 4-byte slots at `data`, so an f64 element occupies
//! two of them.
//! Element stride is 4 bytes for i32-represented values (integer, boolean,
//! string and object pointers) and 8 bytes for `number` (f64).
//!
//! [`ListClass::register_functions`] is called from
//! `ListManager::register_functions`, which runs after the native memory
//! operations (`__malloc`) and `list_behavior.rs` (`list.add`) are registered.
//!
//! Element-typed variants are selected by the MIR builder from the receiver's
//! element type: `list.<method>` for i32 elements, `list.<method>.f64` for
//! `list<number>`, and `list.<method>.string` where strings need byte
//! comparison. Variants that return an f64 element use an internal
//! `__list_*_f64` name so the `list.` namespace return-type heuristic (i32)
//! never applies to them.

use crate::codegen::CodeGenerator;
use crate::error::CompilerError;
use crate::mir::mir_types::AnyTypeTag;
use crate::stdlib::json_class::JSON_TAG_NUMBER;
use crate::stdlib::list_behavior::{front_access_condition, BEHAVIOR_UNIQUE};
use crate::stdlib::{register_stdlib_function, register_stdlib_function_with_locals};
use crate::types::WasmType;
use wasm_encoder::{BlockType, Instruction, MemArg, ValType};

/// Byte offset of the inline elements of a new list (the header size).
pub(crate) const DATA: i32 = 16;

/// Byte offset of the header field holding the address of the elements.
pub(crate) const DATA_PTR: u64 = 8;

/// Push the address of the elements of the list in `list_local`.
pub(crate) fn data_ptr(list_local: u32) -> [Instruction<'static>; 2] {
    [
        Instruction::LocalGet(list_local),
        Instruction::I32Load(mem(DATA_PTR, 2)),
    ]
}

/// The runtime function that stops the program with RUN022 (`__list_index_error(list, index)`).
pub(crate) const LIST_INDEX_ERROR: &str = "__list_index_error";

pub(crate) fn mem(offset: u64, align: u32) -> MemArg {
    MemArg {
        offset,
        align,
        memory_index: 0,
    }
}

/// Element representation of a list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Elem {
    /// 4-byte scalar compared by value (integer, boolean, object pointer).
    I32,
    /// 8-byte `number`.
    F64,
    /// 8-byte `integer:64`, compared as signed i64.
    I64,
    /// 4-byte pointer to a length-prefixed string, compared by bytes.
    Str,
    /// 4-byte pointer to the box of an optional primitive (`integer?`,
    /// `number?`, `boolean?`; 0 is none), compared by value.
    Boxed,
}

impl Elem {
    pub(crate) fn stride(self) -> i32 {
        match self {
            Elem::F64 | Elem::I64 => 8,
            Elem::I32 | Elem::Str | Elem::Boxed => 4,
        }
    }

    fn wasm(self) -> WasmType {
        match self {
            Elem::F64 => WasmType::F64,
            Elem::I64 => WasmType::I64,
            Elem::I32 | Elem::Str | Elem::Boxed => WasmType::I32,
        }
    }

    pub(crate) fn load(self) -> Instruction<'static> {
        match self {
            Elem::F64 => Instruction::F64Load(mem(0, 3)),
            Elem::I64 => Instruction::I64Load(mem(0, 3)),
            Elem::I32 | Elem::Str | Elem::Boxed => Instruction::I32Load(mem(0, 2)),
        }
    }

    pub(crate) fn store(self) -> Instruction<'static> {
        match self {
            Elem::F64 => Instruction::F64Store(mem(0, 3)),
            Elem::I64 => Instruction::I64Store(mem(0, 3)),
            Elem::I32 | Elem::Str | Elem::Boxed => Instruction::I32Store(mem(0, 2)),
        }
    }
}

/// Push the address `data + index * stride` of an element of the list in
/// `list_local`; `Elem::load` / `Elem::store` use it as is.
pub(crate) fn elem_addr(
    list_local: u32,
    index_local: u32,
    elem: Elem,
) -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(list_local),
        Instruction::I32Load(mem(DATA_PTR, 2)),
        Instruction::LocalGet(index_local),
        Instruction::I32Const(elem.stride()),
        Instruction::I32Mul,
        Instruction::I32Add,
    ]
}

/// Allocate a list of `len_local` elements with the same type id and behavior
/// flags as `src_local`, storing the pointer in `dst_local`. Capacity is set to
/// exactly the allocated slot count so in-place appends grow the list instead
/// of writing past the block.
fn emit_alloc_like(
    malloc: u32,
    src_local: u32,
    len_local: u32,
    dst_local: u32,
    stride: i32,
) -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(len_local),
        Instruction::I32Const(stride),
        Instruction::I32Mul,
        Instruction::I32Const(DATA),
        Instruction::I32Add,
        Instruction::Call(malloc),
        Instruction::LocalSet(dst_local),
        // length
        Instruction::LocalGet(dst_local),
        Instruction::LocalGet(len_local),
        Instruction::I32Store(mem(0, 2)),
        // capacity in 4-byte slots
        Instruction::LocalGet(dst_local),
        Instruction::LocalGet(len_local),
        Instruction::I32Const(stride / 4),
        Instruction::I32Mul,
        Instruction::I32Store(mem(4, 2)),
        // elements inline after the header
        Instruction::LocalGet(dst_local),
        Instruction::LocalGet(dst_local),
        Instruction::I32Const(DATA),
        Instruction::I32Add,
        Instruction::I32Store(mem(DATA_PTR, 2)),
        // behavior flags
        Instruction::LocalGet(dst_local),
        Instruction::LocalGet(src_local),
        Instruction::I32Load(mem(12, 2)),
        Instruction::I32Store(mem(12, 2)),
    ]
}

/// Allocate a fresh list (elements inline, no behavior flags) holding
/// `len_local` elements of `stride` bytes; capacity is the slot count.
pub(crate) fn emit_alloc_fresh(
    malloc: u32,
    len_local: u32,
    dst_local: u32,
    stride: i32,
) -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(len_local),
        Instruction::I32Const(stride),
        Instruction::I32Mul,
        Instruction::I32Const(DATA),
        Instruction::I32Add,
        Instruction::Call(malloc),
        Instruction::LocalSet(dst_local),
        Instruction::LocalGet(dst_local),
        Instruction::LocalGet(len_local),
        Instruction::I32Store(mem(0, 2)),
        Instruction::LocalGet(dst_local),
        Instruction::LocalGet(len_local),
        Instruction::I32Const(stride / 4),
        Instruction::I32Mul,
        Instruction::I32Store(mem(4, 2)),
        Instruction::LocalGet(dst_local),
        Instruction::LocalGet(dst_local),
        Instruction::I32Const(DATA),
        Instruction::I32Add,
        Instruction::I32Store(mem(DATA_PTR, 2)),
        Instruction::LocalGet(dst_local),
        Instruction::I32Const(0),
        Instruction::I32Store(mem(12, 2)),
    ]
}

/// Where `emit_copy_words` reads from.
#[derive(Clone, Copy)]
enum Source {
    /// The elements of the list in this local.
    List(u32),
    /// The address in this local.
    Address(u32),
}

impl Source {
    fn push(self) -> Vec<Instruction<'static>> {
        match self {
            Source::List(list) => data_ptr(list).to_vec(),
            Source::Address(addr) => vec![Instruction::LocalGet(addr)],
        }
    }
}

/// Copy `words_local` 4-byte words from `src` to the elements of the list in
/// `dst_local`, starting `dst_word_offset_local` words in, using `i_local` as
/// counter.
fn emit_copy_words(
    src: Source,
    dst_local: u32,
    dst_word_offset_local: Option<u32>,
    words_local: u32,
    i_local: u32,
) -> Vec<Instruction<'static>> {
    let mut v = vec![
        Instruction::I32Const(0),
        Instruction::LocalSet(i_local),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(i_local),
        Instruction::LocalGet(words_local),
        Instruction::I32GeS,
        Instruction::BrIf(1),
        Instruction::LocalGet(dst_local),
        Instruction::I32Load(mem(DATA_PTR, 2)),
        Instruction::LocalGet(i_local),
    ];
    if let Some(off) = dst_word_offset_local {
        v.push(Instruction::LocalGet(off));
        v.push(Instruction::I32Add);
    }
    v.extend([
        Instruction::I32Const(4),
        Instruction::I32Mul,
        Instruction::I32Add,
    ]);
    v.extend(src.push());
    v.extend([
        Instruction::LocalGet(i_local),
        Instruction::I32Const(4),
        Instruction::I32Mul,
        Instruction::I32Add,
        Instruction::I32Load(mem(0, 2)),
        Instruction::I32Store(mem(0, 2)),
        Instruction::LocalGet(i_local),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(i_local),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
    ]);
    v
}

/// Trap when the list in `list_local` is empty (spec: `.first()`, `.last()`
/// and `.peek()` halt on an empty list). Leaves the length in `len_local`.
/// An empty list stops the program with the RUN022 message ("index 0 is
/// outside a list of length 0"), as `list[0]` does.
fn emit_halt_if_empty(
    list_local: u32,
    len_local: u32,
    index_error: u32,
) -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(list_local),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalTee(len_local),
        Instruction::I32Eqz,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(list_local),
        Instruction::I32Const(0),
        Instruction::Call(index_error),
        Instruction::Unreachable,
        Instruction::End,
    ]
}

/// `first` / `last` / `peek`: params (list); local 1 = len.
fn gen_end_element(elem: Elem, last: bool, index_error: u32) -> Vec<Instruction<'static>> {
    let mut v = emit_halt_if_empty(0, 1, index_error);
    v.extend(data_ptr(0));
    if last {
        v.extend([
            Instruction::LocalGet(1),
            Instruction::I32Const(1),
            Instruction::I32Sub,
            Instruction::I32Const(elem.stride()),
            Instruction::I32Mul,
            Instruction::I32Add,
        ]);
    }
    v.push(elem.load());
    v
}

/// `peek` for 8-byte element lists (`list<number>`, `list<integer:64>`): the
/// front element of a `.line` list, otherwise the last element (mirrors the
/// i32 `list.peek` in `list_behavior.rs`). Halts on an empty list.
/// params (list); local 1 = len.
fn gen_peek_8byte(elem: Elem, index_error: u32) -> Vec<Instruction<'static>> {
    let result = match elem {
        Elem::I64 => ValType::I64,
        _ => ValType::F64,
    };
    let mut v = emit_halt_if_empty(0, 1, index_error);
    let halt = v.len();
    v.extend(front_access_condition(0));
    v.push(Instruction::If(BlockType::Result(result)));
    v.extend(
        gen_end_element(elem, false, index_error)
            .into_iter()
            .skip(halt),
    );
    v.push(Instruction::Else);
    v.extend(
        gen_end_element(elem, true, index_error)
            .into_iter()
            .skip(halt),
    );
    v.push(Instruction::End);
    v
}

/// Push `1` when the element value on the stack equals the needle in local 1.
/// Stack before: [element]. `compare` is the string ordering helper for
/// `Elem::Str` and the box equality helper for `Elem::Boxed`.
fn emit_equals_needle(elem: Elem, compare: Option<u32>) -> Vec<Instruction<'static>> {
    match elem {
        Elem::I32 => vec![Instruction::LocalGet(1), Instruction::I32Eq],
        Elem::F64 => vec![Instruction::LocalGet(1), Instruction::F64Eq],
        Elem::I64 => vec![Instruction::LocalGet(1), Instruction::I64Eq],
        Elem::Str => vec![
            Instruction::LocalGet(1),
            Instruction::Call(compare.expect("string comparison helper registered")),
            Instruction::I32Eqz,
        ],
        Elem::Boxed => vec![
            Instruction::LocalGet(1),
            Instruction::Call(compare.expect("box equality helper registered")),
        ],
    }
}

/// `__list_box_eq(a, b) -> i32`: 1 when two optional primitives are equal —
/// both none (a null pointer or a null box), or both hold equal values: the
/// same integer, boolean or number, an integer and a number by numeric
/// value. Locals: 2 = tag of a, 3 = tag of b.
fn gen_box_eq() -> Vec<Instruction<'static>> {
    let mut v = box_tag(0, 2);
    v.extend(box_tag(1, 3));
    v.extend([
        // Either is none: equal when both are.
        Instruction::LocalGet(2),
        Instruction::I32Eqz,
        Instruction::LocalGet(3),
        Instruction::I32Eqz,
        Instruction::I32Or,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(2),
        Instruction::LocalGet(3),
        Instruction::I32Or,
        Instruction::I32Eqz,
        Instruction::Return,
        Instruction::End,
        // A number on either side: compare as numbers.
        Instruction::LocalGet(2),
        Instruction::I32Const(JSON_TAG_NUMBER),
        Instruction::I32Eq,
        Instruction::LocalGet(3),
        Instruction::I32Const(JSON_TAG_NUMBER),
        Instruction::I32Eq,
        Instruction::I32Or,
        Instruction::If(BlockType::Empty),
    ]);
    v.extend(box_number(0, 2));
    v.extend(box_number(1, 3));
    v.extend([
        Instruction::F64Eq,
        Instruction::Return,
        Instruction::End,
        // Integers and booleans: the same tag and the same 8-byte payload.
        Instruction::LocalGet(2),
        Instruction::LocalGet(3),
        Instruction::I32Eq,
        Instruction::LocalGet(0),
        Instruction::I64Load(mem(4, 2)),
        Instruction::LocalGet(1),
        Instruction::I64Load(mem(4, 2)),
        Instruction::I64Eq,
        Instruction::I32And,
    ]);
    v
}

/// `indexOf` / `lastIndexOf`: params (list, needle); locals 2 = len, 3 = i.
/// Returns the index of the first (or last) equal element, or -1.
fn gen_search(elem: Elem, from_end: bool, compare: Option<u32>) -> Vec<Instruction<'static>> {
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(2),
    ];
    if from_end {
        v.extend([
            Instruction::LocalGet(2),
            Instruction::I32Const(1),
            Instruction::I32Sub,
            Instruction::LocalSet(3),
        ]);
    } else {
        v.extend([Instruction::I32Const(0), Instruction::LocalSet(3)]);
    }
    v.extend([
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
    ]);
    if from_end {
        v.extend([
            Instruction::LocalGet(3),
            Instruction::I32Const(0),
            Instruction::I32LtS,
            Instruction::BrIf(1),
        ]);
    } else {
        v.extend([
            Instruction::LocalGet(3),
            Instruction::LocalGet(2),
            Instruction::I32GeS,
            Instruction::BrIf(1),
        ]);
    }
    v.extend(elem_addr(0, 3, elem));
    v.push(elem.load());
    v.extend(emit_equals_needle(elem, compare));
    v.extend([
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(3),
        Instruction::Return,
        Instruction::End,
        Instruction::LocalGet(3),
        Instruction::I32Const(if from_end { -1 } else { 1 }),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::I32Const(-1),
    ]);
    v
}

/// `contains` built on an `indexOf` variant: params (list, needle).
fn gen_contains_via(index_of: u32) -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(0),
        Instruction::LocalGet(1),
        Instruction::Call(index_of),
        Instruction::I32Const(0),
        Instruction::I32GeS,
    ]
}

/// `reverse`: returns a new list with the elements in reverse order.
/// params (list); locals 1 = len, 2 = dst, 3 = i.
fn gen_reverse(malloc: u32, elem: Elem) -> Vec<Instruction<'static>> {
    let stride = elem.stride();
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(1),
    ];
    v.extend(emit_alloc_like(malloc, 0, 1, 2, stride));
    v.extend([
        Instruction::I32Const(0),
        Instruction::LocalSet(3),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(3),
        Instruction::LocalGet(1),
        Instruction::I32GeS,
        Instruction::BrIf(1),
    ]);
    // dst[i] = src[len - 1 - i]
    v.extend(elem_addr(2, 3, elem));
    v.extend(data_ptr(0));
    v.extend([
        Instruction::LocalGet(1),
        Instruction::I32Const(1),
        Instruction::I32Sub,
        Instruction::LocalGet(3),
        Instruction::I32Sub,
        Instruction::I32Const(stride),
        Instruction::I32Mul,
        Instruction::I32Add,
        elem.load(),
        elem.store(),
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(2),
    ]);
    v
}

/// Clamp `start` (local 1) to [0, len] and `end` (local 2) to [start, len],
/// with the length in `len_local`.
fn emit_clamp_range(len_local: u32) -> Vec<Instruction<'static>> {
    vec![
        // start = max(start, 0)
        Instruction::LocalGet(1),
        Instruction::I32Const(0),
        Instruction::LocalGet(1),
        Instruction::I32Const(0),
        Instruction::I32GtS,
        Instruction::Select,
        Instruction::LocalSet(1),
        // start = min(start, len)
        Instruction::LocalGet(1),
        Instruction::LocalGet(len_local),
        Instruction::LocalGet(1),
        Instruction::LocalGet(len_local),
        Instruction::I32LtS,
        Instruction::Select,
        Instruction::LocalSet(1),
        // end = min(end, len)
        Instruction::LocalGet(2),
        Instruction::LocalGet(len_local),
        Instruction::LocalGet(2),
        Instruction::LocalGet(len_local),
        Instruction::I32LtS,
        Instruction::Select,
        Instruction::LocalSet(2),
        // end = max(end, start)
        Instruction::LocalGet(2),
        Instruction::LocalGet(1),
        Instruction::LocalGet(2),
        Instruction::LocalGet(1),
        Instruction::I32GtS,
        Instruction::Select,
        Instruction::LocalSet(2),
    ]
}

/// `slice(start, end)`: a new list holding elements `start..end`, with
/// `start` clamped to `0..=len` and `end` to `start..=len`.
/// params (list, start, end);
/// locals 3 = len / new_len, 4 = dst, 5 = i (word counter), 6 = words, 7 = src_base.
fn gen_slice(malloc: u32, elem: Elem) -> Vec<Instruction<'static>> {
    let stride = elem.stride();
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(3),
    ];
    v.extend(emit_clamp_range(3));
    v.extend([
        Instruction::LocalGet(2),
        Instruction::LocalGet(1),
        Instruction::I32Sub,
        Instruction::LocalSet(3),
    ]);
    v.extend(emit_alloc_like(malloc, 0, 3, 4, stride));
    v.extend([
        // words = new_len * slots per element; src_base = data + start * stride
        Instruction::LocalGet(3),
        Instruction::I32Const(stride / 4),
        Instruction::I32Mul,
        Instruction::LocalSet(6),
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(DATA_PTR, 2)),
        Instruction::LocalGet(1),
        Instruction::I32Const(stride),
        Instruction::I32Mul,
        Instruction::I32Add,
        Instruction::LocalSet(7),
    ]);
    v.extend(emit_copy_words(Source::Address(7), 4, None, 6, 5));
    v.push(Instruction::LocalGet(4));
    v
}

/// Push `1` when element `a` (below) is greater than element `b` (top).
/// `compare` is the string ordering helper for `Elem::Str` and the box
/// ordering helper for `Elem::Boxed`.
fn emit_greater(elem: Elem, compare: Option<u32>) -> Vec<Instruction<'static>> {
    match elem {
        Elem::I32 => vec![Instruction::I32GtS],
        Elem::F64 => vec![Instruction::F64Gt],
        Elem::I64 => vec![Instruction::I64GtS],
        Elem::Str => vec![
            Instruction::Call(compare.expect("string comparison helper registered")),
            Instruction::I32Const(0),
            Instruction::I32GtS,
        ],
        Elem::Boxed => vec![
            Instruction::Call(compare.expect("box ordering helper registered")),
            Instruction::I32Const(0),
            Instruction::I32GtS,
        ],
    }
}

/// Instructions leaving the tag of the box in `param` (0 for a null
/// pointer) in local `into`.
fn box_tag(param: u32, into: u32) -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(param),
        Instruction::If(BlockType::Result(ValType::I32)),
        Instruction::LocalGet(param),
        Instruction::I32Load(mem(0, 2)),
        Instruction::Else,
        Instruction::I32Const(0),
        Instruction::End,
        Instruction::LocalSet(into),
    ]
}

/// The value of the non-null box in `param` (tag in `tag_local`) as an f64:
/// a number as is, an integer converted.
fn box_number(param: u32, tag_local: u32) -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(tag_local),
        Instruction::I32Const(JSON_TAG_NUMBER),
        Instruction::I32Eq,
        Instruction::If(BlockType::Result(ValType::F64)),
        Instruction::LocalGet(param),
        Instruction::F64Load(mem(4, 2)),
        Instruction::Else,
        Instruction::LocalGet(param),
        Instruction::I64Load(mem(4, 2)),
        Instruction::F64ConvertI64S,
        Instruction::End,
    ]
}

/// `__list_box_cmp(a, b) -> i32`: -1, 0 or 1 as optional primitive `a`
/// orders before, with or after `b`. none orders first; numbers (an integer
/// against a number included) compare numerically, integers and booleans
/// by their signed 64-bit payload. Locals: 2 = tag of a, 3 = tag of b,
/// 4 / 5 = the two numbers, 6 / 7 = the two integers.
fn gen_box_cmp() -> Vec<Instruction<'static>> {
    let mut v = box_tag(0, 2);
    v.extend(box_tag(1, 3));
    v.extend([
        Instruction::LocalGet(2),
        Instruction::I32Eqz,
        Instruction::LocalGet(3),
        Instruction::I32Eqz,
        Instruction::I32Or,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(2),
        Instruction::I32Const(0),
        Instruction::I32Ne,
        Instruction::LocalGet(3),
        Instruction::I32Const(0),
        Instruction::I32Ne,
        Instruction::I32Sub,
        Instruction::Return,
        Instruction::End,
        Instruction::LocalGet(2),
        Instruction::I32Const(JSON_TAG_NUMBER),
        Instruction::I32Eq,
        Instruction::LocalGet(3),
        Instruction::I32Const(JSON_TAG_NUMBER),
        Instruction::I32Eq,
        Instruction::I32Or,
        Instruction::If(BlockType::Empty),
    ]);
    v.extend(box_number(0, 2));
    v.push(Instruction::LocalSet(4));
    v.extend(box_number(1, 3));
    v.extend([
        Instruction::LocalSet(5),
        Instruction::LocalGet(4),
        Instruction::LocalGet(5),
        Instruction::F64Gt,
        Instruction::LocalGet(4),
        Instruction::LocalGet(5),
        Instruction::F64Lt,
        Instruction::I32Sub,
        Instruction::Return,
        Instruction::End,
        Instruction::LocalGet(0),
        Instruction::I64Load(mem(4, 2)),
        Instruction::LocalSet(6),
        Instruction::LocalGet(1),
        Instruction::I64Load(mem(4, 2)),
        Instruction::LocalSet(7),
        Instruction::LocalGet(6),
        Instruction::LocalGet(7),
        Instruction::I64GtS,
        Instruction::LocalGet(6),
        Instruction::LocalGet(7),
        Instruction::I64LtS,
        Instruction::I32Sub,
    ]);
    v
}

/// `sort`: returns a new list sorted ascending (stable insertion sort).
/// params (list); locals 1 = len, 2 = dst, 3 = i, 4 = j, 5 = words, 6 = key.
/// `unsigned` compares `integer:32u` / `integer:64u` elements as the
/// unsigned values they are (#205).
fn gen_sort(
    malloc: u32,
    elem: Elem,
    str_cmp: Option<u32>,
    unsigned: bool,
) -> Vec<Instruction<'static>> {
    let stride = elem.stride();
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(1),
    ];
    v.extend(emit_alloc_like(malloc, 0, 1, 2, stride));
    v.extend([
        Instruction::LocalGet(1),
        Instruction::I32Const(stride / 4),
        Instruction::I32Mul,
        Instruction::LocalSet(5),
    ]);
    v.extend(emit_copy_words(Source::List(0), 2, None, 5, 3));
    v.extend([
        Instruction::I32Const(1),
        Instruction::LocalSet(3),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(3),
        Instruction::LocalGet(1),
        Instruction::I32GeS,
        Instruction::BrIf(1),
    ]);
    // key = dst[i]
    v.extend(elem_addr(2, 3, elem));
    v.push(elem.load());
    v.push(Instruction::LocalSet(6));
    // j = i - 1
    v.extend([
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Sub,
        Instruction::LocalSet(4),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(4),
        Instruction::I32Const(0),
        Instruction::I32LtS,
        Instruction::BrIf(1),
    ]);
    // stop shifting once dst[j] <= key
    v.extend(elem_addr(2, 4, elem));
    v.push(elem.load());
    v.push(Instruction::LocalGet(6));
    match (unsigned, elem) {
        (true, Elem::I32) => v.push(Instruction::I32GtU),
        (true, Elem::I64) => v.push(Instruction::I64GtU),
        _ => v.extend(emit_greater(elem, str_cmp)),
    }
    v.extend([Instruction::I32Eqz, Instruction::BrIf(1)]);
    // dst[j + 1] = dst[j]
    v.extend(elem_addr(2, 4, elem));
    v.extend([Instruction::I32Const(stride), Instruction::I32Add]);
    v.extend(elem_addr(2, 4, elem));
    v.push(elem.load());
    v.push(elem.store());
    v.extend([
        Instruction::LocalGet(4),
        Instruction::I32Const(1),
        Instruction::I32Sub,
        Instruction::LocalSet(4),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
    ]);
    // dst[j + 1] = key
    v.extend(elem_addr(2, 4, elem));
    v.extend([Instruction::I32Const(stride), Instruction::I32Add]);
    v.push(Instruction::LocalGet(6));
    v.push(elem.store());
    v.extend([
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(2),
    ]);
    v
}

/// `insert(index, value)`: params (list, index, value);
/// locals 3 = old_len, 4 = list (as `list.add` returns it), 5 = new_len, 6 = j.
///
/// Appends through `list.add` / `list.add_f64` (which grows the block and
/// honours behavior flags), then rotates the new element into `index`.
/// Returns the list (a growing list moves its elements, never its header).
/// Stops with RUN022 ("index <i> is outside a list of length <n>") when
/// `index` is outside `0..=length`.
fn gen_insert(elem: Elem, list_add: u32, index_error: u32) -> Vec<Instruction<'static>> {
    let stride = elem.stride();
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(3),
        Instruction::LocalGet(1),
        Instruction::I32Const(0),
        Instruction::I32LtS,
        Instruction::LocalGet(1),
        Instruction::LocalGet(3),
        Instruction::I32GtS,
        Instruction::I32Or,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(0),
        Instruction::LocalGet(1),
        Instruction::Call(index_error),
        Instruction::Unreachable,
        Instruction::End,
        Instruction::LocalGet(0),
        Instruction::LocalGet(2),
        Instruction::Call(list_add),
        Instruction::LocalSet(4),
        Instruction::LocalGet(4),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(5),
        // A `.unique` list rejected the value: nothing to place.
        Instruction::LocalGet(5),
        Instruction::LocalGet(3),
        Instruction::I32Eq,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(4),
        Instruction::Return,
        Instruction::End,
        // j = new_len - 1; while j > index: list[j] = list[j - 1]; j--
        Instruction::LocalGet(5),
        Instruction::I32Const(1),
        Instruction::I32Sub,
        Instruction::LocalSet(6),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(6),
        Instruction::LocalGet(1),
        Instruction::I32LeS,
        Instruction::BrIf(1),
    ];
    v.extend(elem_addr(4, 6, elem));
    v.extend(elem_addr(4, 6, elem));
    v.extend([Instruction::I32Const(stride), Instruction::I32Sub]);
    v.push(elem.load());
    v.push(elem.store());
    v.extend([
        Instruction::LocalGet(6),
        Instruction::I32Const(1),
        Instruction::I32Sub,
        Instruction::LocalSet(6),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
    ]);
    v.extend(elem_addr(4, 1, elem));
    v.push(Instruction::LocalGet(2));
    v.push(elem.store());
    v.push(Instruction::LocalGet(4));
    v
}

/// Which element a remove operation takes out of the list.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RemoveAt {
    /// `.remove(index)`: params (list, index). Traps (RUN022) when `index`
    /// is outside `0..length`.
    Index,
    /// `.pop()` / `.removeLast()`: params (list). Halts on an empty list.
    Last,
    /// Index-less `.remove()`: params (list). The front element of a `.line`
    /// list, otherwise the last one. Halts (RUN022) on an empty list.
    Behavior,
}

/// Remove one element in place, shifting the following elements down one
/// slot, and return it.
///
/// Locals: 1 = index (a parameter for [`RemoveAt::Index`]), 2 = len, 3 = j,
/// 4 = removed element (i32 or f64).
fn gen_remove(elem: Elem, at: RemoveAt, index_error: u32) -> Vec<Instruction<'static>> {
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(2),
    ];
    match at {
        RemoveAt::Index => {}
        RemoveAt::Last => v.extend([
            Instruction::LocalGet(2),
            Instruction::I32Const(1),
            Instruction::I32Sub,
            Instruction::LocalSet(1),
        ]),
        RemoveAt::Behavior => {
            // An empty list stops with RUN022, like `peek()` and `first()`
            // (developer decision 2026-12-16, issue #224); it used to give
            // the zero value, which looks like a real item.
            v.extend(emit_halt_if_empty(0, 2, index_error));
            v.extend(front_access_condition(0));
            v.extend([
                Instruction::If(BlockType::Result(ValType::I32)),
                Instruction::I32Const(0),
                Instruction::Else,
                Instruction::LocalGet(2),
                Instruction::I32Const(1),
                Instruction::I32Sub,
                Instruction::End,
                Instruction::LocalSet(1),
            ]);
        }
    }
    if at == RemoveAt::Index {
        v.extend(emit_raise_if_out_of_range(
            1,
            2,
            index_error,
            Some(zero_of(elem)),
        ));
    } else {
        v.extend(emit_halt_if_out_of_bounds(1, 2, index_error));
    }
    v.extend(elem_addr(0, 1, elem));
    v.push(elem.load());
    v.push(Instruction::LocalSet(4));
    // j = index; while j < len - 1: list[j] = list[j + 1]; j++
    v.extend([
        Instruction::LocalGet(1),
        Instruction::LocalSet(3),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(3),
        Instruction::LocalGet(2),
        Instruction::I32Const(1),
        Instruction::I32Sub,
        Instruction::I32GeS,
        Instruction::BrIf(1),
    ]);
    v.extend(elem_addr(0, 3, elem));
    v.extend(elem_addr(0, 3, elem));
    v.extend([Instruction::I32Const(elem.stride()), Instruction::I32Add]);
    v.push(elem.load());
    v.push(elem.store());
    v.extend([
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        // length = len - 1
        Instruction::LocalGet(0),
        Instruction::LocalGet(2),
        Instruction::I32Const(1),
        Instruction::I32Sub,
        Instruction::I32Store(mem(0, 2)),
        Instruction::LocalGet(4),
    ]);
    v
}

/// Stop with RUN022 unless `0 <= index < len`: `removeLast()` on an empty
/// list shrinks it at index -1, "index -1 is outside a list of length 0"
/// (semantics.md RUN022). The list is parameter 0.
fn emit_halt_if_out_of_bounds(
    index_local: u32,
    len_local: u32,
    index_error: u32,
) -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(index_local),
        Instruction::LocalGet(len_local),
        Instruction::I32GeU,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(0),
        Instruction::LocalGet(index_local),
        Instruction::Call(index_error),
        Instruction::Unreachable,
        Instruction::End,
    ]
}

/// The zero value of an element, returned after a raised error.
fn zero_of(elem: Elem) -> Instruction<'static> {
    match elem {
        Elem::F64 => Instruction::F64Const(0.0),
        Elem::I64 => Instruction::I64Const(0),
        Elem::I32 | Elem::Str | Elem::Boxed => Instruction::I32Const(0),
    }
}

/// Stop the program with RUN022 unless `0 <= index < len` (one unsigned
/// compare covers a negative index): `__list_index_error(list, index)`
/// prints "index <i> is outside a list of length <n>" and traps. The
/// `zero` after it only keeps the WASM valid. The list is parameter 0.
fn emit_raise_if_out_of_range(
    index_local: u32,
    len_local: u32,
    index_error: u32,
    zero: Option<Instruction<'static>>,
) -> Vec<Instruction<'static>> {
    let mut v = vec![
        Instruction::LocalGet(index_local),
        Instruction::LocalGet(len_local),
        Instruction::I32GeU,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(0),
        Instruction::LocalGet(index_local),
        Instruction::Call(index_error),
    ];
    v.extend(zero);
    v.extend([Instruction::Return, Instruction::End]);
    v
}

/// `__list_index_error(list, index)`: the trap RUN022, "index <i> is
/// outside a list of length <n>": the message is printed and the program
/// stops; `onError` never sees it (decision 2.1). Out of line so the bounds
/// check on a list access stays a compare and a branch.
pub(crate) fn gen_index_error(
    int64_to_string: u32,
    concat: u32,
    err_fatal: u32,
    prefix: u32,
    middle: u32,
) -> Vec<Instruction<'static>> {
    vec![
        Instruction::I32Const(prefix as i32),
        Instruction::LocalGet(1),
        Instruction::I64ExtendI32S,
        Instruction::Call(int64_to_string),
        Instruction::Call(concat),
        Instruction::I32Const(middle as i32),
        Instruction::Call(concat),
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::I64ExtendI32S,
        Instruction::Call(int64_to_string),
        Instruction::Call(concat),
        Instruction::Call(err_fatal),
    ]
}

/// `get(index)`: params (list, index); local 2 = len. Traps (RUN022) when
/// `index` is outside `0..length`.
fn gen_get(elem: Elem, index_error: u32) -> Vec<Instruction<'static>> {
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(2),
    ];
    v.extend(emit_raise_if_out_of_range(
        1,
        2,
        index_error,
        Some(zero_of(elem)),
    ));
    v.extend(elem_addr(0, 1, elem));
    v.push(elem.load());
    v
}

/// `set(index, value)`: params (list, index, value); local 3 = len. Stores
/// in place; traps (RUN022) when `index` is outside `0..length`.
fn gen_set(elem: Elem, index_error: u32, contains: u32) -> Vec<Instruction<'static>> {
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(3),
    ];
    v.extend(emit_raise_if_out_of_range(1, 3, index_error, None));
    // A `.unique` list that already holds the value is left as it is
    // (#206). At the index itself the value is equal, so nothing changes.
    v.extend([
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(12, 2)),
        Instruction::I32Const(BEHAVIOR_UNIQUE),
        Instruction::I32And,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(0),
        Instruction::LocalGet(2),
        Instruction::Call(contains),
        Instruction::If(BlockType::Empty),
        Instruction::Return,
        Instruction::End,
        Instruction::End,
    ]);
    v.extend(elem_addr(0, 1, elem));
    v.push(Instruction::LocalGet(2));
    v.push(elem.store());
    v
}

/// `__applyFlags(list, flags) -> list`: store the behavior flags of the
/// variable the list is stored in; on a `.unique` list keep the first of
/// each value, in order (#206). `contains` is the element type's
/// membership test; while compacting, the list's length is the number of
/// values kept, so `contains` looks at those only.
/// params (list, flags); locals 2 = len, 3 = i, 4 = kept, 5 = value.
fn gen_apply_flags(elem: Elem, contains: u32) -> Vec<Instruction<'static>> {
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::LocalGet(1),
        Instruction::I32Store(mem(12, 2)),
        Instruction::LocalGet(1),
        Instruction::I32Const(BEHAVIOR_UNIQUE),
        Instruction::I32And,
        Instruction::I32Eqz,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(0),
        Instruction::Return,
        Instruction::End,
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(2),
        Instruction::I32Const(0),
        Instruction::LocalSet(3),
        Instruction::I32Const(0),
        Instruction::LocalSet(4),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(3),
        Instruction::LocalGet(2),
        Instruction::I32GeS,
        Instruction::BrIf(1),
    ];
    v.extend(elem_addr(0, 3, elem));
    v.extend([elem.load(), Instruction::LocalSet(5)]);
    // length = kept; keep the value when it is not among the kept ones
    v.extend([
        Instruction::LocalGet(0),
        Instruction::LocalGet(4),
        Instruction::I32Store(mem(0, 2)),
        Instruction::LocalGet(0),
        Instruction::LocalGet(5),
        Instruction::Call(contains),
        Instruction::I32Eqz,
        Instruction::If(BlockType::Empty),
    ]);
    v.extend(elem_addr(0, 4, elem));
    v.extend([
        Instruction::LocalGet(5),
        elem.store(),
        Instruction::LocalGet(4),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(4),
        Instruction::End,
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(0),
        Instruction::LocalGet(4),
        Instruction::I32Store(mem(0, 2)),
        Instruction::LocalGet(0),
    ]);
    v
}

/// `concat(a, b)`: params (a, b); locals 2 = la, 3 = lb, 4 = total, 5 = dst,
/// 6 = i, 7 = words_a, 8 = words_b.
fn gen_concat(malloc: u32, elem: Elem) -> Vec<Instruction<'static>> {
    let slots = elem.stride() / 4;
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(2),
        Instruction::LocalGet(1),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(3),
        Instruction::LocalGet(2),
        Instruction::LocalGet(3),
        Instruction::I32Add,
        Instruction::LocalSet(4),
    ];
    v.extend(emit_alloc_like(malloc, 0, 4, 5, elem.stride()));
    v.extend([
        Instruction::LocalGet(2),
        Instruction::I32Const(slots),
        Instruction::I32Mul,
        Instruction::LocalSet(7),
        Instruction::LocalGet(3),
        Instruction::I32Const(slots),
        Instruction::I32Mul,
        Instruction::LocalSet(8),
    ]);
    v.extend(emit_copy_words(Source::List(0), 5, None, 7, 6));
    v.extend(emit_copy_words(Source::List(1), 5, Some(7), 8, 6));
    v.push(Instruction::LocalGet(5));
    v
}

/// `list.range(start, end)`: params (start, end); locals 2 = len, 3 = dst,
/// 4 = i, 5 = step. Both ends are included and the list counts down when
/// `start > end`: `range(5, 1)` is `[5, 4, 3, 2, 1]`, `range(1, 5)` is
/// `[1, 2, 3, 4, 5]` (16-standard-library.md, List Module).
fn gen_range(malloc: u32) -> Vec<Instruction<'static>> {
    let mut v = vec![
        // step = end >= start ? 1 : -1
        Instruction::I32Const(1),
        Instruction::I32Const(-1),
        Instruction::LocalGet(1),
        Instruction::LocalGet(0),
        Instruction::I32GeS,
        Instruction::Select,
        Instruction::LocalSet(5),
        // len = (end - start) * step + 1
        Instruction::LocalGet(1),
        Instruction::LocalGet(0),
        Instruction::I32Sub,
        Instruction::LocalGet(5),
        Instruction::I32Mul,
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(2),
    ];
    v.extend(emit_alloc_fresh(malloc, 2, 3, 4));
    v.extend([
        Instruction::I32Const(0),
        Instruction::LocalSet(4),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(4),
        Instruction::LocalGet(2),
        Instruction::I32GeS,
        Instruction::BrIf(1),
    ]);
    v.extend(elem_addr(3, 4, Elem::I32));
    v.extend([
        Instruction::LocalGet(0),
        Instruction::LocalGet(4),
        Instruction::LocalGet(5),
        Instruction::I32Mul,
        Instruction::I32Add,
        Elem::I32.store(),
        Instruction::LocalGet(4),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(4),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(3),
    ]);
    v
}

/// `list.fill(size, value)`: a new list of `max(size, 0)` copies of `value`.
/// params (size, value); locals 2 = len, 3 = dst, 4 = i.
fn gen_fill(malloc: u32, elem: Elem) -> Vec<Instruction<'static>> {
    let mut v = vec![
        // len = max(size, 0)
        Instruction::LocalGet(0),
        Instruction::I32Const(0),
        Instruction::LocalGet(0),
        Instruction::I32Const(0),
        Instruction::I32GtS,
        Instruction::Select,
        Instruction::LocalSet(2),
    ];
    v.extend(emit_alloc_fresh(malloc, 2, 3, elem.stride()));
    v.extend([
        Instruction::I32Const(0),
        Instruction::LocalSet(4),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(4),
        Instruction::LocalGet(2),
        Instruction::I32GeS,
        Instruction::BrIf(1),
    ]);
    v.extend(elem_addr(3, 4, elem));
    v.extend([
        Instruction::LocalGet(1),
        elem.store(),
        Instruction::LocalGet(4),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(4),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(3),
    ]);
    v
}

/// `__list_widen_f64(items)`: a new `list<number>` holding the elements of
/// the `list<integer>` `items`, each converted to a number, with the same
/// behavior flags. A null list stays null.
///
/// Locals: 0 items, 1 len, 2 result, 3 i.
fn gen_widen(
    malloc: u32,
    from: Elem,
    to: Elem,
    convert: Instruction<'static>,
) -> Vec<Instruction<'static>> {
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Eqz,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(0),
        Instruction::Return,
        Instruction::End,
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(1),
    ];
    v.extend(emit_alloc_like(malloc, 0, 1, 2, to.stride()));
    v.extend([
        Instruction::I32Const(0),
        Instruction::LocalSet(3),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(3),
        Instruction::LocalGet(1),
        Instruction::I32GeS,
        Instruction::BrIf(1),
    ]);
    v.extend(elem_addr(2, 3, to));
    v.extend(elem_addr(0, 3, from));
    v.extend([
        from.load(),
        convert,
        to.store(),
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(2),
    ]);
    v
}

/// `__list_to_any_<kind>(items)`: a new `list<any>` holding the elements of
/// `items`, each boxed as an `any` (12 bytes: tag at 0, payload at 4). A list
/// of `list<integer>`, `list<boolean>` and `list<string>` keeps 4-byte
/// elements; `list<number>` boxes the f64; `list<integer>` (64-bit) boxes the
/// full i64 as an integer (tag 1). A null list stays null.
///
/// Locals: 0 items, 1 len, 2 result, 3 i, 4 box.
fn gen_to_any(malloc: u32, elem: Elem, tag: i32) -> Vec<Instruction<'static>> {
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Eqz,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(0),
        Instruction::Return,
        Instruction::End,
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(1),
    ];
    v.extend(emit_alloc_fresh(malloc, 1, 2, Elem::I32.stride()));
    v.extend([
        Instruction::I32Const(0),
        Instruction::LocalSet(3),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(3),
        Instruction::LocalGet(1),
        Instruction::I32GeS,
        Instruction::BrIf(1),
        // box = malloc(12); box.tag = tag
        Instruction::I32Const(12),
        Instruction::Call(malloc),
        Instruction::LocalSet(4),
        Instruction::LocalGet(4),
        Instruction::I32Const(tag),
        Instruction::I32Store(mem(0, 2)),
        // box.payload = items[i]
        Instruction::LocalGet(4),
    ]);
    v.extend(elem_addr(0, 3, elem));
    v.push(elem.load());
    // An integer box holds the full i64 (BOXED_ANY_ABI §2): a 32-bit
    // element is sign-extended into both payload words.
    let integer_tag = tag == AnyTypeTag::Integer.as_i32();
    if elem == Elem::I32 && integer_tag {
        v.push(Instruction::I64ExtendI32S);
    }
    v.push(match elem {
        Elem::F64 => Instruction::F64Store(mem(4, 2)),
        Elem::I64 => Instruction::I64Store(mem(4, 2)),
        Elem::I32 if integer_tag => Instruction::I64Store(mem(4, 2)),
        _ => Instruction::I32Store(mem(4, 2)),
    });
    // result[i] = box
    v.extend(elem_addr(2, 3, Elem::I32));
    v.extend([
        Instruction::LocalGet(4),
        Elem::I32.store(),
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(2),
    ]);
    v
}

/// Copy `len_local` bytes from `src_local` to `pos_local`, advancing
/// `pos_local`; `k_local` is scratch.
fn emit_copy_bytes(
    src_local: u32,
    len_local: u32,
    pos_local: u32,
    k_local: u32,
) -> Vec<Instruction<'static>> {
    vec![
        Instruction::I32Const(0),
        Instruction::LocalSet(k_local),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(k_local),
        Instruction::LocalGet(len_local),
        Instruction::I32GeS,
        Instruction::BrIf(1),
        Instruction::LocalGet(pos_local),
        Instruction::LocalGet(k_local),
        Instruction::I32Add,
        Instruction::LocalGet(src_local),
        Instruction::LocalGet(k_local),
        Instruction::I32Add,
        Instruction::I32Load8U(mem(0, 0)),
        Instruction::I32Store8(mem(0, 0)),
        Instruction::LocalGet(k_local),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(k_local),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(pos_local),
        Instruction::LocalGet(len_local),
        Instruction::I32Add,
        Instruction::LocalSet(pos_local),
    ]
}

/// `list.join(items, sep)` / `string.join(items, sep)` for `list<string>`:
/// params (list, sep); locals 2 = len, 3 = total, 4 = i, 5 = dst, 6 = pos,
/// 7 = src, 8 = n, 9 = sep_len, 10 = k.
fn gen_join(malloc: u32) -> Vec<Instruction<'static>> {
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(2),
        Instruction::LocalGet(1),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(9),
        // total = sum(len(item)) + sep_len * max(len - 1, 0)
        Instruction::I32Const(0),
        Instruction::LocalSet(3),
        Instruction::I32Const(0),
        Instruction::LocalSet(4),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(4),
        Instruction::LocalGet(2),
        Instruction::I32GeS,
        Instruction::BrIf(1),
        Instruction::LocalGet(3),
    ];
    v.extend(elem_addr(0, 4, Elem::Str));
    v.extend([
        Elem::Str.load(),
        Instruction::I32Load(mem(0, 2)),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::LocalGet(4),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(4),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(2),
        Instruction::I32Const(0),
        Instruction::I32GtS,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(3),
        Instruction::LocalGet(9),
        Instruction::LocalGet(2),
        Instruction::I32Const(1),
        Instruction::I32Sub,
        Instruction::I32Mul,
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::End,
        // dst = malloc(4 + total); dst.len = total; pos = dst + 4
        Instruction::LocalGet(3),
        Instruction::I32Const(4),
        Instruction::I32Add,
        Instruction::Call(malloc),
        Instruction::LocalSet(5),
        Instruction::LocalGet(5),
        Instruction::LocalGet(3),
        Instruction::I32Store(mem(0, 2)),
        Instruction::LocalGet(5),
        Instruction::I32Const(4),
        Instruction::I32Add,
        Instruction::LocalSet(6),
        Instruction::I32Const(0),
        Instruction::LocalSet(4),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(4),
        Instruction::LocalGet(2),
        Instruction::I32GeS,
        Instruction::BrIf(1),
        // separator before every item but the first
        Instruction::LocalGet(4),
        Instruction::I32Const(0),
        Instruction::I32GtS,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(1),
        Instruction::I32Const(4),
        Instruction::I32Add,
        Instruction::LocalSet(7),
    ]);
    v.extend(emit_copy_bytes(7, 9, 6, 10));
    v.push(Instruction::End);
    // item bytes
    v.extend(elem_addr(0, 4, Elem::Str));
    v.extend([
        Elem::Str.load(),
        Instruction::LocalTee(7),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(8),
        Instruction::LocalGet(7),
        Instruction::I32Const(4),
        Instruction::I32Add,
        Instruction::LocalSet(7),
    ]);
    v.extend(emit_copy_bytes(7, 8, 6, 10));
    v.extend([
        Instruction::LocalGet(4),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(4),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(5),
    ]);
    v
}

/// Byte-wise lexicographic comparison of two length-prefixed strings.
/// params (a, b); locals 2 = la, 3 = lb, 4 = n, 5 = i, 6 = ca, 7 = cb.
/// Returns -1, 0 or 1.
fn gen_str_cmp() -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(2),
        Instruction::LocalGet(1),
        Instruction::I32Load(mem(0, 2)),
        Instruction::LocalSet(3),
        // n = min(la, lb)
        Instruction::LocalGet(2),
        Instruction::LocalGet(3),
        Instruction::LocalGet(2),
        Instruction::LocalGet(3),
        Instruction::I32LtU,
        Instruction::Select,
        Instruction::LocalSet(4),
        Instruction::I32Const(0),
        Instruction::LocalSet(5),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(5),
        Instruction::LocalGet(4),
        Instruction::I32GeU,
        Instruction::BrIf(1),
        Instruction::LocalGet(0),
        Instruction::LocalGet(5),
        Instruction::I32Add,
        Instruction::I32Load8U(mem(4, 0)),
        Instruction::LocalSet(6),
        Instruction::LocalGet(1),
        Instruction::LocalGet(5),
        Instruction::I32Add,
        Instruction::I32Load8U(mem(4, 0)),
        Instruction::LocalSet(7),
        Instruction::LocalGet(6),
        Instruction::LocalGet(7),
        Instruction::I32Ne,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(-1),
        Instruction::I32Const(1),
        Instruction::LocalGet(6),
        Instruction::LocalGet(7),
        Instruction::I32LtU,
        Instruction::Select,
        Instruction::Return,
        Instruction::End,
        Instruction::LocalGet(5),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(5),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        // Common prefix equal: the shorter string sorts first.
        Instruction::I32Const(-1),
        Instruction::LocalGet(2),
        Instruction::LocalGet(3),
        Instruction::I32GtU,
        Instruction::LocalGet(2),
        Instruction::LocalGet(3),
        Instruction::I32LtU,
        Instruction::Select,
    ]
}

/// List class implementation for Clean Language.
pub struct ListClass;

impl Default for ListClass {
    fn default() -> Self {
        Self::new()
    }
}

/// `list<string>.add`: params (list, value). On a `.unique` list holding a
/// string equal to `value` the list is returned unchanged; otherwise the
/// value is appended through `list.add`.
fn gen_add_unique_string(contains: u32, list_add: u32) -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(mem(12, 2)),
        Instruction::I32Const(BEHAVIOR_UNIQUE),
        Instruction::I32And,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(0),
        Instruction::LocalGet(1),
        Instruction::Call(contains),
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(0),
        Instruction::Return,
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(0),
        Instruction::LocalGet(1),
        Instruction::Call(list_add),
    ]
}

impl ListClass {
    pub fn new() -> Self {
        Self
    }

    /// Register every list method implementation. Must run after the native
    /// memory operations (`__malloc`) and `list_behavior.rs` (`list.add`).
    /// `list.size`, `list.isEmpty`, `list.isNotEmpty`, `list.add` and the
    /// i32 `list.peek` are registered by `list_behavior.rs`, `list.length` and
    /// `list.allocate` by `list_ops.rs`; every other list method is
    /// registered here.
    pub fn register_functions(&self, codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        let malloc = codegen
            .get_function_index("__malloc")
            .ok_or_else(|| missing("__malloc"))?;
        let list_add = codegen
            .get_function_index("list.add")
            .ok_or_else(|| missing("list.add"))?;
        let list_add_f64 = codegen
            .get_function_index("list.add_f64")
            .ok_or_else(|| missing("list.add_f64"))?;
        let list_add_i64 = codegen
            .get_function_index("list.add_i64")
            .ok_or_else(|| missing("list.add_i64"))?;

        let i32x = |n: usize| vec![WasmType::I32; n];

        // Byte-wise string ordering shared by the string variants.
        let str_cmp = register_stdlib_function_with_locals(
            codegen,
            "__list_str_cmp",
            &i32x(2),
            Some(WasmType::I32),
            &i32x(6),
            gen_str_cmp(),
        )?;

        // RUN022: the out-of-line trap `get`, `set`, `remove(index)` and
        // the compiled `list[index]` access stop the program with.
        let int64_to_string = codegen
            .get_function_index("__int64_to_string")
            .ok_or_else(|| missing("__int64_to_string"))?;
        let concat = codegen
            .get_function_index("__string_concat")
            .ok_or_else(|| missing("__string_concat"))?;
        let err_fatal = codegen
            .get_function_index("__err_fatal")
            .ok_or_else(|| missing("__err_fatal"))?;
        let prefix = codegen.get_or_create_string_offset("error[RUN022]: index ")?;
        let middle = codegen.get_or_create_string_offset(" is outside a list of length ")?;
        let index_error = register_stdlib_function(
            codegen,
            LIST_INDEX_ERROR,
            &i32x(2),
            None,
            gen_index_error(int64_to_string, concat, err_fatal, prefix, middle),
        )?;

        // first / last
        for (name, last) in [("list.first", false), ("list.last", true)] {
            register_stdlib_function_with_locals(
                codegen,
                name,
                &i32x(1),
                Some(WasmType::I32),
                &i32x(1),
                gen_end_element(Elem::I32, last, index_error),
            )?;
        }
        for (name, elem, body) in [
            (
                "__list_first_f64",
                Elem::F64,
                gen_end_element(Elem::F64, false, index_error),
            ),
            (
                "__list_last_f64",
                Elem::F64,
                gen_end_element(Elem::F64, true, index_error),
            ),
            (
                "__list_peek_f64",
                Elem::F64,
                gen_peek_8byte(Elem::F64, index_error),
            ),
            (
                "__list_first_i64",
                Elem::I64,
                gen_end_element(Elem::I64, false, index_error),
            ),
            (
                "__list_last_i64",
                Elem::I64,
                gen_end_element(Elem::I64, true, index_error),
            ),
            (
                "__list_peek_i64",
                Elem::I64,
                gen_peek_8byte(Elem::I64, index_error),
            ),
        ] {
            register_stdlib_function_with_locals(
                codegen,
                name,
                &i32x(1),
                Some(elem.wasm()),
                &i32x(1),
                body,
            )?;
            codegen.record_wasm_return_type(name, Some(elem.wasm()));
        }

        // Value equality of two optional primitives (their boxes).
        let box_eq = register_stdlib_function_with_locals(
            codegen,
            "__list_box_eq",
            &i32x(2),
            Some(WasmType::I32),
            &i32x(2),
            gen_box_eq(),
        )?;

        // indexOf / lastIndexOf / contains. Strings compare by bytes, so
        // equal strings at different addresses match, and optional
        // primitives by value.
        for (name, elem, from_end) in [
            ("list.indexOf", Elem::I32, false),
            ("list.indexOf.string", Elem::Str, false),
            ("list.indexOf.f64", Elem::F64, false),
            ("list.indexOf.i64", Elem::I64, false),
            ("list.indexOf.boxed", Elem::Boxed, false),
            ("list.lastIndexOf", Elem::I32, true),
            ("list.lastIndexOf.string", Elem::Str, true),
            ("list.lastIndexOf.f64", Elem::F64, true),
            ("list.lastIndexOf.i64", Elem::I64, true),
            ("list.lastIndexOf.boxed", Elem::Boxed, true),
        ] {
            let compare = if elem == Elem::Boxed { box_eq } else { str_cmp };
            register_stdlib_function_with_locals(
                codegen,
                name,
                &[WasmType::I32, elem.wasm()],
                Some(WasmType::I32),
                &i32x(2),
                gen_search(elem, from_end, Some(compare)),
            )?;
        }
        for (name, index_of, elem) in [
            ("list.contains", "list.indexOf", Elem::I32),
            ("list.contains.string", "list.indexOf.string", Elem::Str),
            ("list.contains.f64", "list.indexOf.f64", Elem::F64),
            ("list.contains.i64", "list.indexOf.i64", Elem::I64),
            ("list.contains.boxed", "list.indexOf.boxed", Elem::Boxed),
        ] {
            let index_of = codegen
                .get_function_index(index_of)
                .ok_or_else(|| missing(index_of))?;
            register_stdlib_function(
                codegen,
                name,
                &[WasmType::I32, elem.wasm()],
                Some(WasmType::I32),
                gen_contains_via(index_of),
            )?;
        }
        // `list<string>.add`: a `.unique` list skips a string equal (by
        // bytes) to one it already holds; `list.add`'s own check compares
        // the pointers only.
        let contains_string = codegen
            .get_function_index("list.contains.string")
            .ok_or_else(|| missing("list.contains.string"))?;
        register_stdlib_function(
            codegen,
            "list.add.string",
            &i32x(2),
            Some(WasmType::I32),
            gen_add_unique_string(contains_string, list_add),
        )?;
        // `list<integer?>.add` (any optional primitive): a `.unique` list
        // skips a value equal to one it holds, not only the same box.
        let contains_boxed = codegen
            .get_function_index("list.contains.boxed")
            .ok_or_else(|| missing("list.contains.boxed"))?;
        register_stdlib_function(
            codegen,
            "list.add.boxed",
            &i32x(2),
            Some(WasmType::I32),
            gen_add_unique_string(contains_boxed, list_add),
        )?;
        for (alias, target) in [
            ("list_index_of", "list.indexOf"),
            ("list_contains", "list.contains"),
        ] {
            let idx = codegen
                .get_function_index(target)
                .ok_or_else(|| missing(target))?;
            codegen.add_function_alias(alias, idx);
        }

        // reverse / slice return a new list.
        for (name, elem) in [
            ("list.reverse", Elem::I32),
            ("list.reverse.f64", Elem::F64),
            ("list.reverse.i64", Elem::I64),
        ] {
            register_stdlib_function_with_locals(
                codegen,
                name,
                &i32x(1),
                Some(WasmType::I32),
                &i32x(3),
                gen_reverse(malloc, elem),
            )?;
        }
        for (name, elem) in [
            ("list.slice", Elem::I32),
            ("list.slice.f64", Elem::F64),
            ("list.slice.i64", Elem::I64),
        ] {
            register_stdlib_function_with_locals(
                codegen,
                name,
                &i32x(3),
                Some(WasmType::I32),
                &i32x(5),
                gen_slice(malloc, elem),
            )?;
        }
        for (alias, target) in [
            ("list_reverse", "list.reverse"),
            ("list_slice", "list.slice"),
        ] {
            let idx = codegen
                .get_function_index(target)
                .ok_or_else(|| missing(target))?;
            codegen.add_function_alias(alias, idx);
        }

        // Ordering of two optional primitives (their boxes), for `sort`.
        let box_cmp = register_stdlib_function_with_locals(
            codegen,
            "__list_box_cmp",
            &i32x(2),
            Some(WasmType::I32),
            &[
                WasmType::I32,
                WasmType::I32,
                WasmType::F64,
                WasmType::F64,
                WasmType::I64,
                WasmType::I64,
            ],
            gen_box_cmp(),
        )?;

        // sort
        for (name, elem, unsigned) in [
            ("list.sort", Elem::I32, false),
            ("list.sort.u32", Elem::I32, true),
            ("list.sort.f64", Elem::F64, false),
            ("list.sort.i64", Elem::I64, false),
            ("list.sort.u64", Elem::I64, true),
            ("list.sort.string", Elem::Str, false),
            ("list.sort.boxed", Elem::Boxed, false),
        ] {
            let compare = if elem == Elem::Boxed {
                box_cmp
            } else {
                str_cmp
            };
            let idx = register_stdlib_function_with_locals(
                codegen,
                name,
                &i32x(1),
                Some(WasmType::I32),
                &[
                    WasmType::I32,
                    WasmType::I32,
                    WasmType::I32,
                    WasmType::I32,
                    WasmType::I32,
                    elem.wasm(),
                ],
                gen_sort(malloc, elem, Some(compare), unsigned),
            )?;
            if name == "list.sort" {
                codegen.add_function_alias("list_sort", idx);
            }
        }

        // insert — returns the list
        let insert = register_stdlib_function_with_locals(
            codegen,
            "list.insert",
            &i32x(3),
            Some(WasmType::I32),
            &i32x(4),
            gen_insert(Elem::I32, list_add, index_error),
        )?;
        codegen.add_function_alias("list_insert", insert);
        // Strings and optional values append through their own `add`, which
        // skips a value equal to one a `.unique` list holds (#206).
        let list_add_string = codegen
            .get_function_index("list.add.string")
            .ok_or_else(|| missing("list.add.string"))?;
        let list_add_boxed = codegen
            .get_function_index("list.add.boxed")
            .ok_or_else(|| missing("list.add.boxed"))?;
        for (name, elem, add) in [
            ("list.insert.f64", Elem::F64, list_add_f64),
            ("list.insert.i64", Elem::I64, list_add_i64),
            ("list.insert.string", Elem::I32, list_add_string),
            ("list.insert.boxed", Elem::I32, list_add_boxed),
        ] {
            register_stdlib_function_with_locals(
                codegen,
                name,
                &[WasmType::I32, WasmType::I32, elem.wasm()],
                Some(WasmType::I32),
                &i32x(4),
                gen_insert(elem, add, index_error),
            )?;
        }

        // remove(index), pop/removeLast and the behavior-aware `.remove()`.
        for (name, elem, at) in [
            ("list.removeAt", Elem::I32, RemoveAt::Index),
            ("__list_removeAt_f64", Elem::F64, RemoveAt::Index),
            ("__list_removeAt_i64", Elem::I64, RemoveAt::Index),
            ("list.removeLast", Elem::I32, RemoveAt::Last),
            ("__list_removeLast_f64", Elem::F64, RemoveAt::Last),
            ("__list_removeLast_i64", Elem::I64, RemoveAt::Last),
            ("list.remove", Elem::I32, RemoveAt::Behavior),
            ("__list_remove_f64", Elem::F64, RemoveAt::Behavior),
            ("__list_remove_i64", Elem::I64, RemoveAt::Behavior),
        ] {
            let params = if at == RemoveAt::Index {
                i32x(2)
            } else {
                i32x(1)
            };
            // The index is a local for the parameterless forms.
            let mut locals: Vec<WasmType> = if at == RemoveAt::Index {
                Vec::new()
            } else {
                vec![WasmType::I32]
            };
            // Locals 2, 3 = i32; 4 = the removed element.
            locals.extend_from_slice(&[WasmType::I32, WasmType::I32, elem.wasm()]);
            register_stdlib_function_with_locals(
                codegen,
                name,
                &params,
                Some(elem.wasm()),
                &locals,
                gen_remove(elem, at, index_error),
            )?;
            if elem != Elem::I32 {
                codegen.record_wasm_return_type(name, Some(elem.wasm()));
            }
        }
        let pop = codegen
            .get_function_index("list.removeLast")
            .ok_or_else(|| missing("list.removeLast"))?;
        codegen.add_function_alias("list.pop", pop);

        // get / set with bounds checks; `list.set` replaces the earlier
        // registration in `list_ops.rs`.
        for (name, elem) in [
            ("list.get", Elem::I32),
            ("__list_get_f64", Elem::F64),
            ("__list_get_i64", Elem::I64),
        ] {
            register_stdlib_function_with_locals(
                codegen,
                name,
                &i32x(2),
                Some(elem.wasm()),
                &i32x(1),
                gen_get(elem, index_error),
            )?;
        }
        codegen.record_wasm_return_type("__list_get_f64", Some(WasmType::F64));
        codegen.record_wasm_return_type("__list_get_i64", Some(WasmType::I64));
        // Each element type's `set` and `__applyFlags` use its own
        // membership test (strings by bytes, optional values by value).
        let contains_of = |codegen: &CodeGenerator, name: &str| {
            codegen
                .get_function_index(name)
                .ok_or_else(|| missing(name))
        };
        for (set_name, apply_name, elem, contains) in [
            ("list.set", "list.__applyFlags", Elem::I32, "list.contains"),
            (
                "list.set.string",
                "list.__applyFlags.string",
                Elem::I32,
                "list.contains.string",
            ),
            (
                "list.set.boxed",
                "list.__applyFlags.boxed",
                Elem::I32,
                "list.contains.boxed",
            ),
            (
                "list.set.f64",
                "list.__applyFlags.f64",
                Elem::F64,
                "list.contains.f64",
            ),
            (
                "list.set.i64",
                "list.__applyFlags.i64",
                Elem::I64,
                "list.contains.i64",
            ),
        ] {
            let contains = contains_of(codegen, contains)?;
            let set = register_stdlib_function_with_locals(
                codegen,
                set_name,
                &[WasmType::I32, WasmType::I32, elem.wasm()],
                None,
                &i32x(1),
                gen_set(elem, index_error, contains),
            )?;
            codegen.record_wasm_return_type(set_name, None);
            if set_name == "list.set" {
                codegen.add_function_alias("list_set", set);
            }
            register_stdlib_function_with_locals(
                codegen,
                apply_name,
                &i32x(2),
                Some(WasmType::I32),
                &[WasmType::I32, WasmType::I32, WasmType::I32, elem.wasm()],
                gen_apply_flags(elem, contains),
            )?;
        }

        // concat
        let concat = register_stdlib_function_with_locals(
            codegen,
            "list.concat",
            &i32x(2),
            Some(WasmType::I32),
            &i32x(7),
            gen_concat(malloc, Elem::I32),
        )?;
        codegen.add_function_alias("list_concat", concat);
        for (name, elem) in [
            ("list.concat.f64", Elem::F64),
            ("list.concat.i64", Elem::I64),
        ] {
            register_stdlib_function_with_locals(
                codegen,
                name,
                &i32x(2),
                Some(WasmType::I32),
                &i32x(7),
                gen_concat(malloc, elem),
            )?;
        }

        // range / fill
        register_stdlib_function_with_locals(
            codegen,
            "list.range",
            &i32x(2),
            Some(WasmType::I32),
            &i32x(4),
            gen_range(malloc),
        )?;
        for (name, elem) in [
            ("list.fill", Elem::I32),
            ("list.fill.f64", Elem::F64),
            ("list.fill.i64", Elem::I64),
        ] {
            register_stdlib_function_with_locals(
                codegen,
                name,
                &[WasmType::I32, elem.wasm()],
                Some(WasmType::I32),
                &i32x(3),
                gen_fill(malloc, elem),
            )?;
        }

        // list<integer> → list<number> (type-system.md §5), and a list of
        // 32-bit runtime results → list<integer> (decision 2.9).
        for (name, from, to, convert) in [
            (
                crate::typechecker::tast::LIST_WIDEN_F64,
                Elem::I32,
                Elem::F64,
                Instruction::F64ConvertI32S,
            ),
            (
                crate::typechecker::tast::LIST_WIDEN_I64,
                Elem::I32,
                Elem::I64,
                Instruction::I64ExtendI32S,
            ),
            (
                crate::typechecker::tast::LIST_WIDEN_I64_F64,
                Elem::I64,
                Elem::F64,
                Instruction::F64ConvertI64S,
            ),
        ] {
            register_stdlib_function_with_locals(
                codegen,
                name,
                &i32x(1),
                Some(WasmType::I32),
                &i32x(3),
                gen_widen(malloc, from, to, convert),
            )?;
        }

        // list<T> → list<any> for the element types whose slots are not
        // boxed values (type-system.md §5).
        for (name, elem, tag) in [
            (
                crate::typechecker::tast::LIST_TO_ANY_INTEGER,
                Elem::I32,
                AnyTypeTag::Integer,
            ),
            (
                crate::typechecker::tast::LIST_TO_ANY_BOOLEAN,
                Elem::I32,
                AnyTypeTag::Boolean,
            ),
            (
                crate::typechecker::tast::LIST_TO_ANY_STRING,
                Elem::Str,
                AnyTypeTag::String,
            ),
            (
                crate::typechecker::tast::LIST_TO_ANY_NUMBER,
                Elem::F64,
                AnyTypeTag::Number,
            ),
            (
                crate::typechecker::tast::LIST_TO_ANY_INTEGER64,
                Elem::I64,
                AnyTypeTag::Integer,
            ),
        ] {
            register_stdlib_function_with_locals(
                codegen,
                name,
                &i32x(1),
                Some(WasmType::I32),
                &i32x(4),
                gen_to_any(malloc, elem, tag.as_i32()),
            )?;
        }

        // join — `list.join(items, sep)` and `string.join(items, sep)` are
        // the same operation (stdlib-reference.md §5).
        let join = register_stdlib_function_with_locals(
            codegen,
            "list.join",
            &i32x(2),
            Some(WasmType::I32),
            &i32x(9),
            gen_join(malloc),
        )?;
        codegen.add_function_alias("string.join", join);
        codegen.add_function_alias("list_join", join);

        Ok(())
    }
}

pub(crate) fn missing(name: &str) -> CompilerError {
    CompilerError::codegen_error(
        format!(
            "list stdlib registration requires `{}` to be registered first",
            name
        ),
        None,
        None,
    )
}
