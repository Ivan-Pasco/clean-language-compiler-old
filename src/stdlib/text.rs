//! Text positions in characters (decision 2.13, gap CF-03).
//!
//! A character is one Unicode code point. Strings are length-prefixed UTF-8
//! (`[length: i32][bytes...]`, content at +4); the length prefix counts
//! bytes. Every method that counts or takes a position works in characters:
//! `length()`, `charAt()`, `charCodeAt()`, `substring()`, `indexOf()`,
//! `lastIndexOf()`, `padStart()` / `padEnd()`, `split("")`, `iterate ch in
//! text` and `string.fromCharCode()`.
//!
//! The helpers turn character positions into byte offsets and back. Text
//! that is plain ASCII up to the position needed takes a fast path that reads
//! eight bytes at a time, so ASCII text pays no walk per character.
//!
//! A character position outside the text is the trap RUN022 (decisions 2.1
//! and STD-12): `charAt`, `charCodeAt` and `substring` print "index <i> is
//! outside a text of length <n>" and stop the program; `onError` never sees
//! it. `substring` with its end before its start stops the same way.
//!
//! A plugin build (`--target=plugin`) keeps byte positions (see
//! `register_text_functions`); the traps are the same.

use crate::codegen::CodeGenerator;
use crate::error::CompilerError;
use crate::stdlib::list_class::{emit_alloc_fresh, missing};
use crate::stdlib::{register_stdlib_function, register_stdlib_function_with_locals};
use crate::types::WasmType;
use wasm_encoder::{BlockType, Instruction as I, MemArg};

type Code = Vec<I<'static>>;

/// The list of the characters of a text, each a one-character string: what
/// `iterate ch in text` walks and what `text.split("")` gives.
pub const TEXT_CHARS: &str = "__text_chars";

const ASCII_PREFIX: &str = "__text_ascii_prefix";
const COUNT: &str = "__text_count";
const OFFSET: &str = "__text_offset";
const INDEX_AT: &str = "__text_index_at";
const CHAR_END: &str = "__text_char_end";
const FATAL: &str = "__text_fatal";
const INDEX_ERROR: &str = "__text_index_error";
const COPY: &str = "__bytes_copy";

fn word() -> MemArg {
    MemArg {
        offset: 0,
        align: 2,
        memory_index: 0,
    }
}

/// The content byte `k` places after the address on the stack.
fn byte_at(k: u64) -> MemArg {
    MemArg {
        offset: 4 + k,
        align: 0,
        memory_index: 0,
    }
}

fn get(local: u32) -> I<'static> {
    I::LocalGet(local)
}

fn set(local: u32) -> I<'static> {
    I::LocalSet(local)
}

/// `local += 1`
fn inc(local: u32) -> Code {
    vec![get(local), I::I32Const(1), I::I32Add, set(local)]
}

/// Push whether the byte of text `t` at byte offset `i` starts a character
/// (it is not a UTF-8 continuation byte `10xxxxxx`).
fn starts_char(t: u32, i: u32) -> Code {
    vec![
        get(t),
        get(i),
        I::I32Add,
        I::I32Load8U(byte_at(0)),
        I::I32Const(0xC0),
        I::I32And,
        I::I32Const(0x80),
        I::I32Ne,
    ]
}

/// `while i < limit { body; }` with the loop test first; `body` must advance `i`.
fn while_below(i: u32, limit: u32, body: Code) -> Code {
    let mut v = vec![
        I::Block(BlockType::Empty),
        I::Loop(BlockType::Empty),
        get(i),
        get(limit),
        I::I32GeU,
        I::BrIf(1),
    ];
    v.extend(body);
    v.extend([I::Br(0), I::End, I::End]);
    v
}

/// `__text_ascii_prefix(text, n)`: whether the first `n` bytes of the text
/// are all ASCII. Eight bytes at a time, then byte by byte. Local 2 = i.
fn gen_ascii_prefix() -> Code {
    let mut v = vec![
        I::I32Const(0),
        set(2),
        I::Block(BlockType::Empty),
        I::Loop(BlockType::Empty),
        // while i + 8 <= n
        get(2),
        I::I32Const(8),
        I::I32Add,
        get(1),
        I::I32GtU,
        I::BrIf(1),
        get(0),
        get(2),
        I::I32Add,
        I::I64Load(byte_at(0)),
        I::I64Const(0x8080_8080_8080_8080_u64 as i64),
        I::I64And,
        I::I64Eqz,
        I::I32Eqz,
        I::If(BlockType::Empty),
        I::I32Const(0),
        I::Return,
        I::End,
        get(2),
        I::I32Const(8),
        I::I32Add,
        set(2),
        I::Br(0),
        I::End,
        I::End,
    ];
    let mut tail = vec![
        get(0),
        get(2),
        I::I32Add,
        I::I32Load8U(byte_at(0)),
        I::I32Const(0x80),
        I::I32And,
        I::If(BlockType::Empty),
        I::I32Const(0),
        I::Return,
        I::End,
    ];
    tail.extend(inc(2));
    v.extend(while_below(2, 1, tail));
    v.push(I::I32Const(1));
    v
}

/// `__text_count(text)`: the number of characters. Locals 1 = n (bytes),
/// 2 = i, 3 = count.
fn gen_count(ascii_prefix: u32) -> Code {
    let mut v = vec![
        get(0),
        I::I32Load(word()),
        set(1),
        get(0),
        get(1),
        I::Call(ascii_prefix),
        I::If(BlockType::Empty),
        get(1),
        I::Return,
        I::End,
    ];
    let mut body = starts_char(0, 2);
    body.push(I::If(BlockType::Empty));
    body.extend(inc(3));
    body.push(I::End);
    body.extend(inc(2));
    v.extend(while_below(2, 1, body));
    v.push(get(3));
    v
}

/// `__text_offset(text, index)`: the byte offset where character `index`
/// starts (the byte length for `index == count`), or -1 when `index` is
/// below 0 or past the end. Locals 2 = n, 3 = i, 4 = count.
fn gen_offset(ascii_prefix: u32) -> Code {
    let mut v = vec![
        get(1),
        I::I32Const(0),
        I::I32LtS,
        I::If(BlockType::Empty),
        I::I32Const(-1),
        I::Return,
        I::End,
        get(0),
        I::I32Load(word()),
        set(2),
        // An ASCII prefix up to `index`: the character starts at byte `index`.
        get(1),
        get(2),
        I::I32LeU,
        I::If(BlockType::Empty),
        get(0),
        get(1),
        I::Call(ascii_prefix),
        I::If(BlockType::Empty),
        get(1),
        I::Return,
        I::End,
        I::End,
    ];
    let mut body = starts_char(0, 3);
    body.extend([
        I::If(BlockType::Empty),
        get(4),
        get(1),
        I::I32Eq,
        I::If(BlockType::Empty),
        get(3),
        I::Return,
        I::End,
    ]);
    body.extend(inc(4));
    body.push(I::End);
    body.extend(inc(3));
    v.extend(while_below(3, 2, body));
    v.extend([
        get(4),
        get(1),
        I::I32Eq,
        I::If(BlockType::Empty),
        get(2),
        I::Return,
        I::End,
        I::I32Const(-1),
    ]);
    v
}

/// `__text_index_at(text, offset)`: the character position of the byte
/// offset `offset` (the number of characters before it). Locals 2 = i,
/// 3 = count.
fn gen_index_at(ascii_prefix: u32) -> Code {
    let mut v = vec![
        get(0),
        get(1),
        I::Call(ascii_prefix),
        I::If(BlockType::Empty),
        get(1),
        I::Return,
        I::End,
    ];
    let mut body = starts_char(0, 2);
    body.push(I::If(BlockType::Empty));
    body.extend(inc(3));
    body.push(I::End);
    body.extend(inc(2));
    v.extend(while_below(2, 1, body));
    v.push(get(3));
    v
}

/// `__text_char_end(text, offset)`: the byte offset just after the
/// character that starts at `offset`. Local 2 = n.
fn gen_char_end() -> Code {
    let mut v = vec![get(0), I::I32Load(word()), set(2)];
    v.extend(inc(1));
    v.extend([
        I::Block(BlockType::Empty),
        I::Loop(BlockType::Empty),
        get(1),
        get(2),
        I::I32GeU,
        I::BrIf(1),
    ]);
    v.extend(starts_char(0, 1));
    v.push(I::BrIf(1));
    v.extend(inc(1));
    v.extend([I::Br(0), I::End, I::End, get(1)]);
    v
}

/// `__text_fatal(prefix, a, middle, b)`: print `prefix a middle b` and stop
/// the program (`__err_fatal`).
fn gen_fatal(int64_to_string: u32, concat: u32, err_fatal: u32) -> Code {
    vec![
        get(0),
        get(1),
        I::I64ExtendI32S,
        I::Call(int64_to_string),
        I::Call(concat),
        get(2),
        I::Call(concat),
        get(3),
        I::I64ExtendI32S,
        I::Call(int64_to_string),
        I::Call(concat),
        I::Call(err_fatal),
    ]
}

/// The checks of a character position: `offset_local = __text_offset(text,
/// index)`, and when it is -1 (or, with `need_char`, the end of the text)
/// stop with RUN022.
fn check_position(
    text: u32,
    index: u32,
    offset_local: u32,
    need_char: bool,
    offset_fn: u32,
    index_error: u32,
) -> Code {
    let mut v = vec![
        get(text),
        get(index),
        I::Call(offset_fn),
        I::LocalTee(offset_local),
        I::I32Const(0),
        I::I32LtS,
    ];
    if need_char {
        v.extend([
            get(offset_local),
            get(text),
            I::I32Load(word()),
            I::I32GeS,
            I::I32Or,
        ]);
    }
    v.extend([
        I::If(BlockType::Empty),
        get(text),
        get(index),
        I::Call(index_error),
        I::Unreachable,
        I::End,
    ]);
    v
}

/// `__bytes_copy(dst, src, count)`: copy `count` bytes between raw
/// addresses. Local 3 = i.
fn gen_copy() -> Code {
    let body = vec![
        get(0),
        get(3),
        I::I32Add,
        get(1),
        get(3),
        I::I32Add,
        I::I32Load8U(MemArg {
            offset: 0,
            align: 0,
            memory_index: 0,
        }),
        I::I32Store8(MemArg {
            offset: 0,
            align: 0,
            memory_index: 0,
        }),
        get(3),
        I::I32Const(1),
        I::I32Add,
        set(3),
    ];
    while_below(3, 2, body)
}

/// Register the character-based text functions. Runs from
/// `StringClass::register_heap_operations`, after `__malloc`, the byte-level
/// string functions (`__string_substring`, `__string_index_of`, ...), the
/// error runtime and `__string_concat` exist. The names `string.length`,
/// `string.charAt`, ... are registered last, so they replace the byte-level
/// registrations (KNOWLEDGE.md §16).
pub fn register_text_functions(codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
    let index_of = |codegen: &CodeGenerator, name: &str| {
        codegen
            .get_function_index(name)
            .ok_or_else(|| missing(name))
    };
    let malloc = index_of(codegen, "__malloc")?;
    let substring_bytes = index_of(codegen, "__string_substring")?;
    let index_of_bytes = index_of(codegen, "__string_index_of")?;
    let index_of_from_bytes = index_of(codegen, "__string_index_of_from")?;
    let last_index_of_bytes = index_of(codegen, "__string_last_index_of")?;
    let last_index_of_from_bytes = index_of(codegen, "__string_last_index_of_from")?;
    let int64_to_string = index_of(codegen, "__int64_to_string")?;
    let concat = index_of(codegen, "__string_concat")?;
    let err_fatal = index_of(codegen, "__err_fatal")?;
    let split_import = codegen.get_function_index("string.split");

    let i32x = |n: usize| vec![WasmType::I32; n];
    let one = Some(WasmType::I32);

    // A plugin build (`--target=plugin`) keeps byte positions: plugin code
    // scans source text with the compile-time plugin ABI, written for bytes,
    // and a character walk per position would make its scan loops
    // quadratic. Every text counts as ASCII there, so a position is a byte.
    let bytes = crate::plugin_abi_version_override().is_some();
    let ascii_prefix = register_stdlib_function(
        codegen,
        ASCII_PREFIX,
        &i32x(2),
        one,
        if bytes {
            vec![I::I32Const(1)]
        } else {
            gen_ascii_prefix()
        },
    )?;
    let count = register_stdlib_function(codegen, COUNT, &i32x(1), one, gen_count(ascii_prefix))?;
    let offset =
        register_stdlib_function(codegen, OFFSET, &i32x(2), one, gen_offset(ascii_prefix))?;
    let index_at =
        register_stdlib_function(codegen, INDEX_AT, &i32x(2), one, gen_index_at(ascii_prefix))?;
    let char_end = register_stdlib_function(
        codegen,
        CHAR_END,
        &i32x(2),
        one,
        if bytes {
            vec![get(1), I::I32Const(1), I::I32Add]
        } else {
            gen_char_end()
        },
    )?;
    let fatal = register_stdlib_function(
        codegen,
        FATAL,
        &i32x(4),
        None,
        gen_fatal(int64_to_string, concat, err_fatal),
    )?;
    let copy = register_stdlib_function(codegen, COPY, &i32x(3), None, gen_copy())?;

    // RUN022: "index <i> is outside a text of length <n>".
    let index_prefix = codegen.get_or_create_string_offset("index ")? as i32;
    let index_middle = codegen.get_or_create_string_offset(" is outside a text of length ")? as i32;
    let index_error = register_stdlib_function(
        codegen,
        INDEX_ERROR,
        &i32x(2),
        None,
        vec![
            I::I32Const(index_prefix),
            get(1),
            I::I32Const(index_middle),
            get(0),
            I::Call(count),
            I::Call(fatal),
        ],
    )?;

    // length() / size(): the number of characters.
    for name in ["string.length", "string.size"] {
        codegen.add_function_alias(name, count);
    }

    // charAt(index): the one-character string at `index`. Locals 2 = start.
    let mut char_at = check_position(0, 1, 2, true, offset, index_error);
    char_at.extend([
        get(0),
        get(2),
        get(0),
        get(2),
        I::Call(char_end),
        I::Call(substring_bytes),
    ]);
    register_stdlib_function(codegen, "string.charAt", &i32x(2), one, char_at)?;

    // charCodeAt(index): the code point of the character at `index`.
    // Locals 2 = start, 3 = first byte.
    let mut code_at = check_position(0, 1, 2, true, offset, index_error);
    let byte = |k: u64| vec![get(0), get(2), I::I32Add, I::I32Load8U(byte_at(k))];
    let low6 = |k: u64, shift: i32| {
        let mut v = byte(k);
        v.extend([I::I32Const(0x3F), I::I32And]);
        if shift > 0 {
            v.extend([I::I32Const(shift), I::I32Shl]);
        }
        v
    };
    code_at.extend(byte(0));
    if bytes {
        code_at.push(I::Return);
    }
    code_at.extend([
        I::LocalTee(3),
        I::I32Const(0x80),
        I::I32LtU,
        I::If(BlockType::Empty),
        get(3),
        I::Return,
        I::End,
        get(3),
        I::I32Const(0xE0),
        I::I32LtU,
        I::If(BlockType::Empty),
        get(3),
        I::I32Const(0x1F),
        I::I32And,
        I::I32Const(6),
        I::I32Shl,
    ]);
    code_at.extend(low6(1, 0));
    code_at.extend([
        I::I32Or,
        I::Return,
        I::End,
        get(3),
        I::I32Const(0xF0),
        I::I32LtU,
        I::If(BlockType::Empty),
        get(3),
        I::I32Const(0x0F),
        I::I32And,
        I::I32Const(12),
        I::I32Shl,
    ]);
    code_at.extend(low6(1, 6));
    code_at.push(I::I32Or);
    code_at.extend(low6(2, 0));
    code_at.extend([
        I::I32Or,
        I::Return,
        I::End,
        get(3),
        I::I32Const(0x07),
        I::I32And,
        I::I32Const(18),
        I::I32Shl,
    ]);
    code_at.extend(low6(1, 12));
    code_at.push(I::I32Or);
    code_at.extend(low6(2, 6));
    code_at.push(I::I32Or);
    code_at.extend(low6(3, 0));
    code_at.push(I::I32Or);
    register_stdlib_function(codegen, "string.charCodeAt", &i32x(2), one, code_at)?;

    // substring(start, end): characters `start` up to (not including) `end`;
    // needs 0 <= start <= end <= length. Locals 3 = start byte, 4 = end byte.
    let mut substring = check_position(0, 1, 3, false, offset, index_error);
    substring.extend(check_position(0, 2, 4, false, offset, index_error));
    let end_prefix = codegen.get_or_create_string_offset("substring end ")? as i32;
    let end_middle = codegen.get_or_create_string_offset(" is before its start ")? as i32;
    substring.extend([
        get(2),
        get(1),
        I::I32LtS,
        I::If(BlockType::Empty),
        I::I32Const(end_prefix),
        get(2),
        I::I32Const(end_middle),
        get(1),
        I::Call(fatal),
        I::Unreachable,
        I::End,
        get(0),
        get(3),
        get(4),
        I::Call(substring_bytes),
    ]);
    register_stdlib_function(codegen, "string.substring", &i32x(3), one, substring)?;

    // indexOf / lastIndexOf: the byte search, its result turned into a
    // character position. Local 2 (or 3) = byte result.
    let to_position = |result: u32| {
        vec![
            I::LocalTee(result),
            I::I32Const(0),
            I::I32LeS,
            I::If(BlockType::Empty),
            get(result),
            I::Return,
            I::End,
            get(0),
            get(result),
            I::Call(index_at),
        ]
    };
    for (name, search) in [
        ("string.indexOf", index_of_bytes),
        ("string.lastIndexOf", last_index_of_bytes),
    ] {
        let mut v = vec![get(0), get(1), I::Call(search)];
        v.extend(to_position(2));
        register_stdlib_function(codegen, name, &i32x(2), one, v)?;
    }
    // indexOf(search, from): `from` in characters. Past the end: -1.
    // Locals 3 = from byte, 4 = byte result.
    let mut v = vec![
        get(2),
        I::I32Const(0),
        I::I32LeS,
        I::If(BlockType::Empty),
        get(2),
        set(3),
        I::Else,
        get(0),
        get(2),
        I::Call(offset),
        I::LocalTee(3),
        I::I32Const(0),
        I::I32LtS,
        I::If(BlockType::Empty),
        I::I32Const(-1),
        I::Return,
        I::End,
        I::End,
        get(0),
        get(1),
        get(3),
        I::Call(index_of_from_bytes),
    ];
    v.extend(to_position(4));
    register_stdlib_function(codegen, "string.indexOfFrom", &i32x(3), one, v)?;
    // lastIndexOf(search, from): `from` in characters; past the end searches
    // the whole text. Locals 3 = from byte, 4 = byte result.
    let mut v = vec![
        get(2),
        I::I32Const(0),
        I::I32LtS,
        I::If(BlockType::Empty),
        get(2),
        set(3),
        I::Else,
        get(0),
        get(2),
        I::Call(offset),
        I::LocalTee(3),
        I::I32Const(0),
        I::I32LtS,
        I::If(BlockType::Empty),
        get(0),
        I::I32Load(word()),
        set(3),
        I::End,
        I::End,
        get(0),
        get(1),
        get(3),
        I::Call(last_index_of_from_bytes),
    ];
    v.extend(to_position(4));
    register_stdlib_function(codegen, "string.lastIndexOfFrom", &i32x(3), one, v)?;

    // The characters of a text as a list of one-character strings.
    // Locals 1 = count, 2 = list, 3 = byte offset, 4 = slot, 5 = end, 6 = n.
    let mut chars = vec![get(0), I::Call(count), set(1)];
    chars.extend(emit_alloc_fresh(malloc, 1, 2, 4));
    chars.extend([get(0), I::I32Load(word()), set(6)]);
    let body = vec![
        get(0),
        get(3),
        I::Call(char_end),
        set(5),
        // list[slot] = text bytes [offset, end)
        get(2),
        get(4),
        I::I32Const(4),
        I::I32Mul,
        I::I32Add,
        get(0),
        get(3),
        get(5),
        I::Call(substring_bytes),
        I::I32Store(MemArg {
            offset: crate::stdlib::list_class::DATA as u64,
            align: 2,
            memory_index: 0,
        }),
        get(5),
        set(3),
        get(4),
        I::I32Const(1),
        I::I32Add,
        set(4),
    ];
    chars.extend(while_below(3, 6, body));
    chars.push(get(2));
    let chars = register_stdlib_function(codegen, TEXT_CHARS, &i32x(1), one, chars)?;

    // split(delimiter): `split("")` gives the characters; any other
    // delimiter is the host's split.
    if let Some(split_import) = split_import {
        let split = register_stdlib_function(
            codegen,
            "__text_split",
            &i32x(2),
            one,
            vec![
                get(1),
                I::I32Load(word()),
                I::I32Eqz,
                I::If(BlockType::Result(wasm_encoder::ValType::I32)),
                get(0),
                I::Call(chars),
                I::Else,
                get(0),
                get(1),
                I::Call(split_import),
                I::End,
            ],
        )?;
        codegen.add_function_alias("string.split", split);
    }

    // padStart / padEnd(width, pad): the text extended to `width` characters
    // by repeating the characters of `pad` before or after it.
    for (name, at_start) in [("string.padStart", true), ("string.padEnd", false)] {
        register_stdlib_function_with_locals(
            codegen,
            name,
            &i32x(3),
            one,
            &i32x(8),
            gen_pad(at_start, count, offset, malloc, copy),
        )?;
    }

    // fromCharCode(code): the character with that code point, UTF-8 encoded.
    let code_prefix = codegen.get_or_create_string_offset("character code ")? as i32;
    let code_middle = codegen.get_or_create_string_offset(
        " is not a Unicode character: character codes are 0 to 1114111, without 55296 to ",
    )? as i32;
    register_stdlib_function(
        codegen,
        "string.fromCharCode",
        &i32x(1),
        one,
        gen_from_char_code(malloc, fatal, code_prefix, code_middle),
    )?;

    Ok(())
}

/// padStart / padEnd. params (text, width, pad); locals 3 = text count,
/// 4 = needed characters, 5 = pad bytes of the partial copy, 6 = pad bytes
/// in total, 7 = result, 8 = cursor, 9 = full copies left, 10 = pad count.
fn gen_pad(at_start: bool, count: u32, offset: u32, malloc: u32, copy: u32) -> Code {
    let len = |local: u32| vec![get(local), I::I32Load(word())];
    let mut v = vec![get(0), I::Call(count), I::LocalTee(3), get(1), I::I32GeS];
    v.extend(len(2));
    v.extend([
        I::I32Eqz,
        I::I32Or,
        I::If(BlockType::Empty),
        get(0),
        I::Return,
        I::End,
        // needed = width - count; pad count; full copies and the rest
        get(1),
        get(3),
        I::I32Sub,
        set(4),
        get(2),
        I::Call(count),
        set(10),
        get(4),
        get(10),
        I::I32DivU,
        set(9),
        get(2),
        get(4),
        get(10),
        I::I32RemU,
        I::Call(offset),
        set(5),
    ]);
    // pad bytes = full * len(pad) + partial
    v.extend([get(9)]);
    v.extend(len(2));
    v.extend([I::I32Mul, get(5), I::I32Add, set(6)]);
    // result = malloc(4 + len(text) + pad bytes), length stored
    v.extend(len(0));
    v.extend([
        get(6),
        I::I32Add,
        I::I32Const(4),
        I::I32Add,
        I::Call(malloc),
        set(7),
        get(7),
    ]);
    v.extend(len(0));
    v.extend([get(6), I::I32Add, I::I32Store(word())]);
    v.extend([get(7), I::I32Const(4), I::I32Add, set(8)]);

    let copy_text = {
        let mut c = vec![get(8), get(0), I::I32Const(4), I::I32Add];
        c.extend(len(0));
        c.push(I::Call(copy));
        c.push(get(8));
        c.extend(len(0));
        c.extend([I::I32Add, set(8)]);
        c
    };
    let copy_pad = {
        let mut c = vec![
            I::Block(BlockType::Empty),
            I::Loop(BlockType::Empty),
            get(9),
            I::I32Eqz,
            I::BrIf(1),
            get(8),
            get(2),
            I::I32Const(4),
            I::I32Add,
        ];
        c.extend(len(2));
        c.push(I::Call(copy));
        c.push(get(8));
        c.extend(len(2));
        c.extend([
            I::I32Add,
            set(8),
            get(9),
            I::I32Const(1),
            I::I32Sub,
            set(9),
            I::Br(0),
            I::End,
            I::End,
            get(8),
            get(2),
            I::I32Const(4),
            I::I32Add,
            get(5),
            I::Call(copy),
            get(8),
            get(5),
            I::I32Add,
            set(8),
        ]);
        c
    };
    if at_start {
        v.extend(copy_pad);
        v.extend(copy_text);
    } else {
        v.extend(copy_text);
        v.extend(copy_pad);
    }
    v.push(get(7));
    v
}

/// `string.fromCharCode(code)`: params (code); locals 1 = byte count,
/// 2 = result. A code below 0, above 0x10FFFF or a surrogate stops the
/// program.
fn gen_from_char_code(malloc: u32, fatal: u32, prefix: i32, middle: i32) -> Code {
    let store = |k: u64, value: Code| {
        let mut v = vec![get(2)];
        v.extend(value);
        v.push(I::I32Store8(byte_at(k)));
        v
    };
    // (code >> shift) & mask | lead
    let part = |shift: i32, mask: i32, lead: i32| {
        let mut v = vec![get(0)];
        if shift > 0 {
            v.extend([I::I32Const(shift), I::I32ShrU]);
        }
        v.extend([I::I32Const(mask), I::I32And, I::I32Const(lead), I::I32Or]);
        v
    };
    let mut v = vec![
        get(0),
        I::I32Const(0x10FFFF),
        I::I32GtU,
        get(0),
        I::I32Const(0xD800),
        I::I32Sub,
        I::I32Const(0x7FF),
        I::I32LeU,
        I::I32Or,
        I::If(BlockType::Empty),
        I::I32Const(prefix),
        get(0),
        I::I32Const(middle),
        I::I32Const(0xDFFF),
        I::Call(fatal),
        I::Unreachable,
        I::End,
        // byte count: 1 below 0x80, 2 below 0x800, 3 below 0x10000, else 4
        I::I32Const(1),
        get(0),
        I::I32Const(0x80),
        I::I32GeU,
        I::I32Add,
        get(0),
        I::I32Const(0x800),
        I::I32GeU,
        I::I32Add,
        get(0),
        I::I32Const(0x10000),
        I::I32GeU,
        I::I32Add,
        set(1),
        get(1),
        I::I32Const(4),
        I::I32Add,
        I::Call(malloc),
        set(2),
        get(2),
        get(1),
        I::I32Store(word()),
        get(1),
        I::I32Const(1),
        I::I32Eq,
        I::If(BlockType::Empty),
    ];
    v.extend(store(0, vec![get(0)]));
    v.extend([
        get(2),
        I::Return,
        I::End,
        get(1),
        I::I32Const(2),
        I::I32Eq,
        I::If(BlockType::Empty),
    ]);
    v.extend(store(0, part(6, 0x1F, 0xC0)));
    v.extend(store(1, part(0, 0x3F, 0x80)));
    v.extend([
        get(2),
        I::Return,
        I::End,
        get(1),
        I::I32Const(3),
        I::I32Eq,
        I::If(BlockType::Empty),
    ]);
    v.extend(store(0, part(12, 0x0F, 0xE0)));
    v.extend(store(1, part(6, 0x3F, 0x80)));
    v.extend(store(2, part(0, 0x3F, 0x80)));
    v.extend([get(2), I::Return, I::End]);
    v.extend(store(0, part(18, 0x07, 0xF0)));
    v.extend(store(1, part(12, 0x3F, 0x80)));
    v.extend(store(2, part(6, 0x3F, 0x80)));
    v.extend(store(3, part(0, 0x3F, 0x80)));
    v.push(get(2));
    v
}
