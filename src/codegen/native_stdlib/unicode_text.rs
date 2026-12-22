//! Unicode-aware `trim`, `trimStart`, `trimEnd`, `toUpperCase` and
//! `toLowerCase` (stdlib/core.md: "All letters uppercase", "Remove
//! leading/trailing whitespace"; #195).
//!
//! Text is UTF-8. Whitespace is the Unicode `White_Space` set (as Rust's
//! `char::is_whitespace`). Case mapping is the one-letter (simple) mapping:
//! a letter whose uppercase or lowercase is a single other letter is
//! replaced by it; a letter whose mapping is several letters (`ß`) keeps
//! its form. The mappings come from Rust's own Unicode tables at compile
//! time and are stored in the module's data as a table of runs.

use std::sync::OnceLock;

use wasm_encoder::{BlockType, Instruction, MemArg};

use super::{STRING_DATA_OFFSET, STRING_LENGTH_OFFSET};

fn byte(offset: u64) -> MemArg {
    MemArg {
        offset,
        align: 0,
        memory_index: 0,
    }
}

fn word(offset: u64) -> MemArg {
    MemArg {
        offset,
        align: 2,
        memory_index: 0,
    }
}

// ---------------------------------------------------------------------------
// Whitespace
// ---------------------------------------------------------------------------

/// `__utf8_space_len(ptr, available) -> i32`: the byte length of the
/// whitespace character that starts at `ptr` (1 to 3), or 0 when the
/// character there is not whitespace or does not fit in `available` bytes.
///
/// One byte: tab, line feed, vertical tab, form feed, carriage return,
/// space. Two bytes: U+0085, U+00A0 (`C2 85`, `C2 A0`). Three bytes:
/// U+1680 (`E1 9A 80`), U+2000-U+200A (`E2 80 80-8A`), U+2028, U+2029,
/// U+202F (`E2 80 A8`, `A9`, `AF`), U+205F (`E2 81 9F`), U+3000
/// (`E3 80 80`).
///
/// params 0 = ptr, 1 = available; locals 2 = b0, 3 = b1, 4 = b2.
pub fn gen_space_len() -> Vec<Instruction<'static>> {
    let mut v = vec![
        Instruction::LocalGet(1),
        Instruction::I32Const(1),
        Instruction::I32LtS,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(0),
        Instruction::Return,
        Instruction::End,
        Instruction::LocalGet(0),
        Instruction::I32Load8U(byte(0)),
        Instruction::LocalSet(2),
        // 9..=13 or 32
        Instruction::LocalGet(2),
        Instruction::I32Const(9),
        Instruction::I32Sub,
        Instruction::I32Const(4),
        Instruction::I32LeU,
        Instruction::LocalGet(2),
        Instruction::I32Const(32),
        Instruction::I32Eq,
        Instruction::I32Or,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(1),
        Instruction::Return,
        Instruction::End,
        // Two bytes: C2 85 / C2 A0.
        Instruction::LocalGet(1),
        Instruction::I32Const(2),
        Instruction::I32LtS,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(0),
        Instruction::Return,
        Instruction::End,
        Instruction::LocalGet(0),
        Instruction::I32Load8U(byte(1)),
        Instruction::LocalSet(3),
        Instruction::LocalGet(2),
        Instruction::I32Const(0xC2),
        Instruction::I32Eq,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(3),
        Instruction::I32Const(0x85),
        Instruction::I32Eq,
        Instruction::LocalGet(3),
        Instruction::I32Const(0xA0),
        Instruction::I32Eq,
        Instruction::I32Or,
        Instruction::I32Const(1),
        Instruction::I32Shl,
        Instruction::Return,
        Instruction::End,
        // Three bytes.
        Instruction::LocalGet(1),
        Instruction::I32Const(3),
        Instruction::I32LtS,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(0),
        Instruction::Return,
        Instruction::End,
        Instruction::LocalGet(0),
        Instruction::I32Load8U(byte(2)),
        Instruction::LocalSet(4),
    ];
    // (b0, b1, b2 low, b2 high): one three-byte range each.
    let ranges: [(i32, i32, i32, i32); 6] = [
        (0xE1, 0x9A, 0x80, 0x80),
        (0xE2, 0x80, 0x80, 0x8A),
        (0xE2, 0x80, 0xA8, 0xA9),
        (0xE2, 0x80, 0xAF, 0xAF),
        (0xE2, 0x81, 0x9F, 0x9F),
        (0xE3, 0x80, 0x80, 0x80),
    ];
    for (b0, b1, low, high) in ranges {
        v.extend([
            Instruction::LocalGet(2),
            Instruction::I32Const(b0),
            Instruction::I32Eq,
            Instruction::LocalGet(3),
            Instruction::I32Const(b1),
            Instruction::I32Eq,
            Instruction::I32And,
            Instruction::LocalGet(4),
            Instruction::I32Const(low),
            Instruction::I32Sub,
            Instruction::I32Const(high - low),
            Instruction::I32LeU,
            Instruction::I32And,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(3),
            Instruction::Return,
            Instruction::End,
        ]);
    }
    v.push(Instruction::I32Const(0));
    v
}

/// `trim` / `trimStart` / `trimEnd`: a new string without the leading
/// and/or trailing Unicode whitespace.
///
/// params 0 = str; locals 1 = len, 2 = start, 3 = end, 4 = new_len,
/// 5 = new_ptr, 6 = i, 7 = n.
pub fn gen_trim(
    malloc: u32,
    space_len: u32,
    trim_start: bool,
    trim_end: bool,
) -> Vec<Instruction<'static>> {
    let data = STRING_DATA_OFFSET as i32;
    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(word(STRING_LENGTH_OFFSET as u64)),
        Instruction::LocalSet(1),
        Instruction::I32Const(0),
        Instruction::LocalSet(2),
        Instruction::LocalGet(1),
        Instruction::LocalSet(3),
    ];
    if trim_start {
        // while start < end and a space starts at start: start += n
        v.extend([
            Instruction::Block(BlockType::Empty),
            Instruction::Loop(BlockType::Empty),
            Instruction::LocalGet(2),
            Instruction::LocalGet(3),
            Instruction::I32GeS,
            Instruction::BrIf(1),
            Instruction::LocalGet(0),
            Instruction::I32Const(data),
            Instruction::I32Add,
            Instruction::LocalGet(2),
            Instruction::I32Add,
            Instruction::LocalGet(3),
            Instruction::LocalGet(2),
            Instruction::I32Sub,
            Instruction::Call(space_len),
            Instruction::LocalTee(7),
            Instruction::I32Eqz,
            Instruction::BrIf(1),
            Instruction::LocalGet(2),
            Instruction::LocalGet(7),
            Instruction::I32Add,
            Instruction::LocalSet(2),
            Instruction::Br(0),
            Instruction::End,
            Instruction::End,
        ]);
    }
    if trim_end {
        // while end > start: a space of n bytes ends at end → end -= n.
        // A 1-, 2- or 3-byte space ending at `end` starts at end - n; a
        // lead byte is never a continuation byte, so the match is exact.
        v.extend([
            Instruction::Block(BlockType::Empty),
            Instruction::Loop(BlockType::Empty),
            Instruction::LocalGet(3),
            Instruction::LocalGet(2),
            Instruction::I32LeS,
            Instruction::BrIf(1),
            Instruction::I32Const(0),
            Instruction::LocalSet(7),
        ]);
        for n in 1..=3 {
            v.extend([
                Instruction::LocalGet(7),
                Instruction::I32Eqz,
                Instruction::LocalGet(3),
                Instruction::LocalGet(2),
                Instruction::I32Sub,
                Instruction::I32Const(n),
                Instruction::I32GeS,
                Instruction::I32And,
                Instruction::If(BlockType::Empty),
                Instruction::LocalGet(0),
                Instruction::I32Const(data),
                Instruction::I32Add,
                Instruction::LocalGet(3),
                Instruction::I32Add,
                Instruction::I32Const(n),
                Instruction::I32Sub,
                Instruction::I32Const(n),
                Instruction::Call(space_len),
                Instruction::I32Const(n),
                Instruction::I32Eq,
                Instruction::If(BlockType::Empty),
                Instruction::I32Const(n),
                Instruction::LocalSet(7),
                Instruction::End,
                Instruction::End,
            ]);
        }
        v.extend([
            Instruction::LocalGet(7),
            Instruction::I32Eqz,
            Instruction::BrIf(1),
            Instruction::LocalGet(3),
            Instruction::LocalGet(7),
            Instruction::I32Sub,
            Instruction::LocalSet(3),
            Instruction::Br(0),
            Instruction::End,
            Instruction::End,
        ]);
    }
    // new string of end - start bytes
    v.extend([
        Instruction::LocalGet(3),
        Instruction::LocalGet(2),
        Instruction::I32Sub,
        Instruction::LocalSet(4),
        Instruction::LocalGet(4),
        Instruction::I32Const(data),
        Instruction::I32Add,
        Instruction::Call(malloc),
        Instruction::LocalSet(5),
        Instruction::LocalGet(5),
        Instruction::LocalGet(4),
        Instruction::I32Store(word(STRING_LENGTH_OFFSET as u64)),
        Instruction::I32Const(0),
        Instruction::LocalSet(6),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(6),
        Instruction::LocalGet(4),
        Instruction::I32GeS,
        Instruction::BrIf(1),
        Instruction::LocalGet(5),
        Instruction::LocalGet(6),
        Instruction::I32Add,
        Instruction::LocalGet(0),
        Instruction::LocalGet(2),
        Instruction::I32Add,
        Instruction::LocalGet(6),
        Instruction::I32Add,
        Instruction::I32Load8U(byte(STRING_DATA_OFFSET as u64)),
        Instruction::I32Store8(byte(STRING_DATA_OFFSET as u64)),
        Instruction::LocalGet(6),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(6),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        Instruction::LocalGet(5),
    ]);
    v
}

// ---------------------------------------------------------------------------
// Case mapping
// ---------------------------------------------------------------------------

/// One run of the case table: `count` code points from `start`, `stride`
/// apart (1, or 2 for alternating upper/lower pairs), each mapped to
/// itself plus `delta`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaseRun {
    pub start: u32,
    pub count: u32,
    pub stride: u32,
    pub delta: i32,
}

const START_BITS: u32 = 0x1F_FFFF;
const STRIDE_TWO: u32 = 1 << 31;
const COUNT_BITS: u32 = 0x7FF;
const DELTA_BIAS: i32 = 0x2_0000;

/// The uppercase (or lowercase) of `c` when it is one letter.
fn one_letter(c: char, upper: bool) -> Option<char> {
    let mapped: Vec<char> = if upper {
        c.to_uppercase().collect()
    } else {
        c.to_lowercase().collect()
    };
    match mapped.as_slice() {
        [m] => Some(*m),
        _ => None,
    }
}

/// The one-letter mappings of every non-ASCII code point, as runs.
pub fn case_runs(upper: bool) -> Vec<CaseRun> {
    let mut runs: Vec<CaseRun> = Vec::new();
    for cp in 0x80u32..=0x10FFFF {
        let Some(c) = char::from_u32(cp) else {
            continue;
        };
        let Some(m) = one_letter(c, upper) else {
            continue;
        };
        if m == c {
            continue;
        }
        let delta = m as i32 - cp as i32;
        if let Some(last) = runs.last_mut() {
            let end = last.start + (last.count - 1) * last.stride;
            let gap = cp - end;
            let fits = last.delta == delta
                && last.count < COUNT_BITS
                && ((last.count == 1 && (gap == 1 || gap == 2)) || gap == last.stride);
            if fits {
                last.stride = gap;
                last.count += 1;
                continue;
            }
        }
        runs.push(CaseRun {
            start: cp,
            count: 1,
            stride: 1,
            delta,
        });
    }
    runs
}

/// The case table in module data: a word with the number of runs, then
/// two words per run: `start | STRIDE_TWO`, and
/// `count | (delta + DELTA_BIAS) << 11`.
pub fn case_table(upper: bool) -> &'static [u8] {
    static UPPER: OnceLock<Vec<u8>> = OnceLock::new();
    static LOWER: OnceLock<Vec<u8>> = OnceLock::new();
    let cell = if upper { &UPPER } else { &LOWER };
    cell.get_or_init(|| {
        let runs = case_runs(upper);
        let mut bytes = Vec::with_capacity(4 + runs.len() * 8);
        bytes.extend_from_slice(&(runs.len() as u32).to_le_bytes());
        for run in runs {
            assert!(run.start <= START_BITS && run.count <= COUNT_BITS);
            assert!((-DELTA_BIAS..DELTA_BIAS).contains(&run.delta));
            let first = run.start | if run.stride == 2 { STRIDE_TWO } else { 0 };
            let second = run.count | (((run.delta + DELTA_BIAS) as u32) << 11);
            bytes.extend_from_slice(&first.to_le_bytes());
            bytes.extend_from_slice(&second.to_le_bytes());
        }
        bytes
    })
}

/// `toUpperCase` / `toLowerCase`: ASCII letters directly, other code points
/// through the case table at `table` (0 = no table: only ASCII letters
/// change, the table is left out when no call can reach these functions).
///
/// params 0 = str; locals 1 = len, 2 = new_ptr, 3 = i, 4 = cp, 5 = o,
/// 6 = n, 7 = run pointer, 8 = runs left, 9 = scratch.
pub fn gen_case_map(malloc: u32, table: u32, upper: bool) -> Vec<Instruction<'static>> {
    let data = STRING_DATA_OFFSET as i32;
    let (low, high) = if upper { (97, 122) } else { (65, 90) };
    // Load the byte at src + i + k.
    let src_byte = |k: u64| {
        vec![
            Instruction::LocalGet(0),
            Instruction::LocalGet(3),
            Instruction::I32Add,
            Instruction::I32Load8U(byte(STRING_DATA_OFFSET as u64 + k)),
        ]
    };
    // cp = cp << 6 | (byte k & 63)
    let continuation = |k: u64| {
        let mut v = vec![
            Instruction::LocalGet(4),
            Instruction::I32Const(6),
            Instruction::I32Shl,
        ];
        v.extend(src_byte(k));
        v.extend([
            Instruction::I32Const(63),
            Instruction::I32And,
            Instruction::I32Or,
            Instruction::LocalSet(4),
        ]);
        v
    };
    // out[o] = value; o += 1
    let put = |value: Vec<Instruction<'static>>| {
        let mut v = vec![
            Instruction::LocalGet(2),
            Instruction::LocalGet(5),
            Instruction::I32Add,
        ];
        v.extend(value);
        v.extend([
            Instruction::I32Store8(byte(STRING_DATA_OFFSET as u64)),
            Instruction::LocalGet(5),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(5),
        ]);
        v
    };
    // (cp >> shift) & 63 | 0x80
    let tail = |shift: i32| {
        vec![
            Instruction::LocalGet(4),
            Instruction::I32Const(shift),
            Instruction::I32ShrU,
            Instruction::I32Const(63),
            Instruction::I32And,
            Instruction::I32Const(0x80),
            Instruction::I32Or,
        ]
    };

    let mut v = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(word(STRING_LENGTH_OFFSET as u64)),
        Instruction::LocalSet(1),
        // A one-letter mapping changes a character's length by at most
        // one byte in three (2 → 3 bytes): room for len * 3 / 2.
        Instruction::LocalGet(1),
        Instruction::LocalGet(1),
        Instruction::I32Const(1),
        Instruction::I32ShrU,
        Instruction::I32Add,
        Instruction::I32Const(data + 4),
        Instruction::I32Add,
        Instruction::Call(malloc),
        Instruction::LocalSet(2),
        Instruction::I32Const(0),
        Instruction::LocalSet(3),
        Instruction::I32Const(0),
        Instruction::LocalSet(5),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(3),
        Instruction::LocalGet(1),
        Instruction::I32GeS,
        Instruction::BrIf(1),
    ];
    v.extend(src_byte(0));
    v.push(Instruction::LocalSet(4));
    // ASCII: map the letter range, copy the byte.
    v.extend([
        Instruction::LocalGet(4),
        Instruction::I32Const(0x80),
        Instruction::I32LtU,
        Instruction::If(BlockType::Empty),
    ]);
    v.extend(put(vec![
        Instruction::LocalGet(4),
        Instruction::I32Const(32),
        Instruction::I32Const(0),
        Instruction::LocalGet(4),
        Instruction::I32Const(low),
        Instruction::I32Sub,
        Instruction::I32Const(high - low),
        Instruction::I32LeU,
        Instruction::Select,
        if upper {
            Instruction::I32Sub
        } else {
            Instruction::I32Add
        },
    ]));
    v.extend([
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::Br(1),
        Instruction::End,
    ]);
    // n = sequence length from the lead byte (1 for a stray byte).
    v.extend([
        Instruction::I32Const(1),
        Instruction::LocalSet(6),
        Instruction::LocalGet(4),
        Instruction::I32Const(0xC0),
        Instruction::I32GeU,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(2),
        Instruction::LocalSet(6),
        Instruction::End,
        Instruction::LocalGet(4),
        Instruction::I32Const(0xE0),
        Instruction::I32GeU,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(3),
        Instruction::LocalSet(6),
        Instruction::End,
        Instruction::LocalGet(4),
        Instruction::I32Const(0xF0),
        Instruction::I32GeU,
        Instruction::If(BlockType::Empty),
        Instruction::I32Const(4),
        Instruction::LocalSet(6),
        Instruction::End,
        // A sequence cut short by the end of the text is copied as is.
        Instruction::LocalGet(3),
        Instruction::LocalGet(6),
        Instruction::I32Add,
        Instruction::LocalGet(1),
        Instruction::I32GtS,
        Instruction::LocalGet(6),
        Instruction::I32Const(1),
        Instruction::I32Eq,
        Instruction::I32Or,
        Instruction::If(BlockType::Empty),
    ]);
    v.extend(put(vec![Instruction::LocalGet(4)]));
    v.extend([
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::Br(1),
        Instruction::End,
        // cp = lead bits: 0x3F >> (n - 1) is 0x1F, 0x0F or 0x07
        Instruction::LocalGet(4),
        Instruction::I32Const(0x3F),
        Instruction::LocalGet(6),
        Instruction::I32Const(1),
        Instruction::I32Sub,
        Instruction::I32ShrU,
        Instruction::I32And,
        Instruction::LocalSet(4),
    ]);
    v.extend(continuation(1));
    v.extend([
        Instruction::LocalGet(6),
        Instruction::I32Const(3),
        Instruction::I32GeU,
        Instruction::If(BlockType::Empty),
    ]);
    v.extend(continuation(2));
    v.push(Instruction::End);
    v.extend([
        Instruction::LocalGet(6),
        Instruction::I32Const(4),
        Instruction::I32Eq,
        Instruction::If(BlockType::Empty),
    ]);
    v.extend(continuation(3));
    v.push(Instruction::End);
    v.extend([
        Instruction::LocalGet(3),
        Instruction::LocalGet(6),
        Instruction::I32Add,
        Instruction::LocalSet(3),
    ]);
    // Look the code point up in the runs (sorted by start).
    if table != 0 {
        v.extend([
            Instruction::I32Const(table as i32),
            Instruction::I32Load(word(0)),
            Instruction::LocalSet(8),
            Instruction::I32Const(table as i32 + 4),
            Instruction::LocalSet(7),
            Instruction::Block(BlockType::Empty),
            Instruction::Loop(BlockType::Empty),
            Instruction::LocalGet(8),
            Instruction::I32Eqz,
            Instruction::BrIf(1),
            // scratch = cp - start; past the code point: stop
            Instruction::LocalGet(4),
            Instruction::LocalGet(7),
            Instruction::I32Load(word(0)),
            Instruction::I32Const(START_BITS as i32),
            Instruction::I32And,
            Instruction::I32Sub,
            Instruction::LocalTee(9),
            Instruction::I32Const(0),
            Instruction::I32LtS,
            Instruction::BrIf(1),
            // a stride-2 run: only even offsets, index = offset / 2
            Instruction::LocalGet(7),
            Instruction::I32Load(word(0)),
            Instruction::I32Const(STRIDE_TWO as i32),
            Instruction::I32And,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(9),
            Instruction::I32Const(1),
            Instruction::I32And,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(-1),
            Instruction::LocalSet(9),
            Instruction::Else,
            Instruction::LocalGet(9),
            Instruction::I32Const(1),
            Instruction::I32ShrU,
            Instruction::LocalSet(9),
            Instruction::End,
            Instruction::End,
            // index < count: cp += delta, done
            Instruction::LocalGet(9),
            Instruction::LocalGet(7),
            Instruction::I32Load(word(4)),
            Instruction::I32Const(COUNT_BITS as i32),
            Instruction::I32And,
            Instruction::I32LtU,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(4),
            Instruction::LocalGet(7),
            Instruction::I32Load(word(4)),
            Instruction::I32Const(11),
            Instruction::I32ShrU,
            Instruction::I32Const(DELTA_BIAS),
            Instruction::I32Sub,
            Instruction::I32Add,
            Instruction::LocalSet(4),
            Instruction::Br(2),
            Instruction::End,
            Instruction::LocalGet(7),
            Instruction::I32Const(8),
            Instruction::I32Add,
            Instruction::LocalSet(7),
            Instruction::LocalGet(8),
            Instruction::I32Const(1),
            Instruction::I32Sub,
            Instruction::LocalSet(8),
            Instruction::Br(0),
            Instruction::End,
            Instruction::End,
        ]);
    }
    // Encode cp as UTF-8.
    v.extend([
        Instruction::LocalGet(4),
        Instruction::I32Const(0x80),
        Instruction::I32LtU,
        Instruction::If(BlockType::Empty),
    ]);
    v.extend(put(vec![Instruction::LocalGet(4)]));
    v.extend([Instruction::Br(1), Instruction::End]);
    v.extend([
        Instruction::LocalGet(4),
        Instruction::I32Const(0x800),
        Instruction::I32LtU,
        Instruction::If(BlockType::Empty),
    ]);
    v.extend(put(vec![
        Instruction::LocalGet(4),
        Instruction::I32Const(6),
        Instruction::I32ShrU,
        Instruction::I32Const(0xC0),
        Instruction::I32Or,
    ]));
    v.extend(put(tail(0)));
    v.extend([Instruction::Br(1), Instruction::End]);
    v.extend([
        Instruction::LocalGet(4),
        Instruction::I32Const(0x10000),
        Instruction::I32LtU,
        Instruction::If(BlockType::Empty),
    ]);
    v.extend(put(vec![
        Instruction::LocalGet(4),
        Instruction::I32Const(12),
        Instruction::I32ShrU,
        Instruction::I32Const(0xE0),
        Instruction::I32Or,
    ]));
    v.extend(put(tail(6)));
    v.extend(put(tail(0)));
    v.extend([Instruction::Br(1), Instruction::End]);
    v.extend(put(vec![
        Instruction::LocalGet(4),
        Instruction::I32Const(18),
        Instruction::I32ShrU,
        Instruction::I32Const(0xF0),
        Instruction::I32Or,
    ]));
    v.extend(put(tail(12)));
    v.extend(put(tail(6)));
    v.extend(put(tail(0)));
    v.extend([
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        // The new string's length is the bytes written.
        Instruction::LocalGet(2),
        Instruction::LocalGet(5),
        Instruction::I32Store(word(STRING_LENGTH_OFFSET as u64)),
        Instruction::LocalGet(2),
    ]);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(runs: &[CaseRun], cp: u32) -> u32 {
        for run in runs {
            if cp < run.start {
                break;
            }
            let offset = cp - run.start;
            if offset.is_multiple_of(run.stride) && offset / run.stride < run.count {
                return (cp as i32 + run.delta) as u32;
            }
        }
        cp
    }

    #[test]
    fn the_runs_give_every_one_letter_mapping_rust_gives() {
        for upper in [true, false] {
            let runs = case_runs(upper);
            for cp in 0x80u32..=0x10FFFF {
                let Some(c) = char::from_u32(cp) else {
                    continue;
                };
                let expected = one_letter(c, upper).map_or(cp, |m| m as u32);
                assert_eq!(map(&runs, cp), expected, "U+{cp:04X} upper={upper}");
            }
        }
    }

    #[test]
    fn the_case_tables_are_small() {
        assert!(case_table(true).len() < 2500, "{}", case_table(true).len());
        assert!(
            case_table(false).len() < 2500,
            "{}",
            case_table(false).len()
        );
    }
}
