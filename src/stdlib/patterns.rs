//! Named text patterns: `text.matches("email")` and the validator's `match:`
//! rule (stdlib-reference.md §4 "Pattern Names", decisions STD-14 / STD-15).
//!
//! One pattern list, one definition per name, checked in the module itself
//! (pure computation, Layer 1): no host import, so every host gives the same
//! answer. Every pattern matches the WHOLE text; ASCII only.
//!
//! | Name | Matches |
//! |------|---------|
//! | `email` | local part (1-64 of `A-Z a-z 0-9 ! # $ % & ' * + / = ? ^ _ \` { \| } ~ - .`, no dot first, last or twice in a row), `@`, a domain (below); at most 254 characters |
//! | `url` | `http://` or `https://`, a host (`localhost`, an `ipv4` address or a domain), an optional port `:0`-`:65535`, then nothing or `/`, `?` or `#` followed by visible characters (no spaces) |
//! | `uuid` | 8-4-4-4-12 hex digits, version digit 1-5, variant digit 8, 9, a or b |
//! | `phone` | optional `+`, 7 to 15 digits, single spaces, hyphens or dots between digit groups, at most one `( )` pair; no letters |
//! | `date` | `YYYY-MM-DD`, month 01-12, day valid for the month (leap years) |
//! | `time` | `HH:MM` or `HH:MM:SS`, 00-23, 00-59, 00-59 |
//! | `integer` | optional `+`/`-`, one or more digits |
//! | `number` | optional `+`/`-`, digits, optionally `.` and digits (no exponent) |
//! | `alpha` | one or more letters |
//! | `alphanumeric` | one or more letters or digits |
//! | `numeric` | one or more digits |
//! | `slug` | lowercase letters and digits in parts joined by single hyphens |
//! | `ipv4` | four numbers 0-255 joined by dots, no leading zeros |
//! | `hexColor` | `#` and 3 or 6 hex digits |
//!
//! A domain is two or more labels joined by dots; a label is 1-63 letters,
//! digits or hyphens, not starting or ending with a hyphen; the last label
//! is 2 or more letters; at most 253 characters.

use crate::codegen::CodeGenerator;
use crate::error::CompilerError;
use crate::stdlib::register_stdlib_function_with_locals;
use crate::types::WasmType;
use wasm_encoder::{BlockType, Instruction, MemArg, ValType};

/// Every pattern name, in pattern-id order. The ids are compile-time
/// constants passed to `__pattern_matches(text, id)`.
pub const PATTERN_NAMES: [&str; 14] = [
    "email",
    "url",
    "uuid",
    "phone",
    "date",
    "integer",
    "number",
    "alphanumeric",
    "slug",
    "numeric",
    "alpha",
    "time",
    "ipv4",
    "hexColor",
];

/// The id of a pattern name, or `None` for an unknown name.
pub fn pattern_id(name: &str) -> Option<i32> {
    PATTERN_NAMES
        .iter()
        .position(|pattern| *pattern == name)
        .map(|index| index as i32)
}

/// The valid names, joined for an error message.
pub fn pattern_name_list() -> String {
    PATTERN_NAMES.join(", ")
}

/// Name of the dispatcher `(text, id) -> 1 | 0`.
pub const PATTERN_MATCHES_FN: &str = "__pattern_matches";

// Locals of a range matcher `(ptr, i, end) -> 1 | 0`.
const P: u32 = 0; // string pointer
const I: u32 = 1; // cursor (byte index)
const E: u32 = 2; // end (byte index, exclusive)
const C: u32 = 3; // current byte, -1 at the end
const N: u32 = 4; // count of the last run
const V: u32 = 5; // value of the last run (digits)
const A: u32 = 6;
const B: u32 = 7;
const D: u32 = 8;
const RANGE_LOCALS: usize = 6;

/// A set of bytes.
#[derive(Clone, Copy)]
enum Class {
    Digit,
    Hex,
    Alpha,
    Lower,
    AlNum,
    Slug,
    Label,
    EmailLocal,
    Visible,
    Range(u8, u8),
    Set(&'static [u8]),
}

const BYTE: MemArg = MemArg {
    offset: 4,
    align: 0,
    memory_index: 0,
};

/// Builder for one matcher body.
struct Code {
    v: Vec<Instruction<'static>>,
}

impl Code {
    fn new() -> Self {
        Self { v: Vec::new() }
    }

    fn push(&mut self, items: impl IntoIterator<Item = Instruction<'static>>) {
        self.v.extend(items);
    }

    /// Consume the condition on the stack: when true, return 0.
    fn fail_if(&mut self) {
        self.push([
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
        ]);
    }

    /// Push the byte at index `local`.
    fn byte_at(&mut self, local: u32) {
        self.push([
            Instruction::LocalGet(P),
            Instruction::LocalGet(local),
            Instruction::I32Add,
            Instruction::I32Load8U(BYTE),
        ]);
    }

    /// `C` = the byte at the cursor, or -1 at the end.
    fn peek(&mut self) {
        self.push([
            Instruction::LocalGet(I),
            Instruction::LocalGet(E),
            Instruction::I32LtS,
            Instruction::If(BlockType::Result(ValType::I32)),
        ]);
        self.byte_at(I);
        self.push([
            Instruction::Else,
            Instruction::I32Const(-1),
            Instruction::End,
            Instruction::LocalSet(C),
        ]);
    }

    /// Push `C - low <u count`.
    fn in_range(&mut self, low: u8, count: i32) {
        self.push([
            Instruction::LocalGet(C),
            Instruction::I32Const(low as i32),
            Instruction::I32Sub,
            Instruction::I32Const(count),
            Instruction::I32LtU,
        ]);
    }

    fn is_byte(&mut self, b: u8) {
        self.push([
            Instruction::LocalGet(C),
            Instruction::I32Const(b as i32),
            Instruction::I32Eq,
        ]);
    }

    /// Push 1 when `C` is in the class.
    fn class(&mut self, class: Class) {
        match class {
            Class::Digit => self.in_range(b'0', 10),
            Class::Lower => self.in_range(b'a', 26),
            Class::Alpha => {
                // the byte with the lowercase bit set is a-z
                self.push([
                    Instruction::LocalGet(C),
                    Instruction::I32Const(32),
                    Instruction::I32Or,
                    Instruction::I32Const(b'a' as i32),
                    Instruction::I32Sub,
                    Instruction::I32Const(26),
                    Instruction::I32LtU,
                ]);
            }
            Class::Hex => {
                self.class(Class::Digit);
                self.push([
                    Instruction::LocalGet(C),
                    Instruction::I32Const(32),
                    Instruction::I32Or,
                    Instruction::I32Const(b'a' as i32),
                    Instruction::I32Sub,
                    Instruction::I32Const(6),
                    Instruction::I32LtU,
                    Instruction::I32Or,
                ]);
            }
            Class::AlNum => {
                self.class(Class::Alpha);
                self.class(Class::Digit);
                self.push([Instruction::I32Or]);
            }
            Class::Slug => {
                self.class(Class::Lower);
                self.class(Class::Digit);
                self.push([Instruction::I32Or]);
            }
            Class::Label => {
                self.class(Class::AlNum);
                self.is_byte(b'-');
                self.push([Instruction::I32Or]);
            }
            Class::EmailLocal => {
                self.class(Class::AlNum);
                self.class(Class::Set(b"!#$%&'*+/=?^_`{|}~-"));
                self.push([Instruction::I32Or]);
            }
            Class::Visible => self.in_range(0x21, 0x7e - 0x21 + 1),
            Class::Range(low, high) => self.in_range(low, (high - low) as i32 + 1),
            Class::Set(bytes) => {
                self.push([Instruction::I32Const(0)]);
                for b in bytes {
                    self.is_byte(*b);
                    self.push([Instruction::I32Or]);
                }
            }
        }
    }

    /// Consume `min..=max` bytes of the class (greedy); `N` = the count and,
    /// with `value`, `V` = their decimal value. Fewer than `min`: return 0.
    fn run(&mut self, class: Class, min: i32, max: i32, value: bool) {
        self.push([Instruction::I32Const(0), Instruction::LocalSet(N)]);
        if value {
            self.push([Instruction::I32Const(0), Instruction::LocalSet(V)]);
        }
        self.push([
            Instruction::Block(BlockType::Empty),
            Instruction::Loop(BlockType::Empty),
        ]);
        self.peek();
        self.class(class);
        if max != i32::MAX {
            self.push([
                Instruction::LocalGet(N),
                Instruction::I32Const(max),
                Instruction::I32LtS,
                Instruction::I32And,
            ]);
        }
        self.push([Instruction::I32Eqz, Instruction::BrIf(1)]);
        if value {
            self.push([
                Instruction::LocalGet(V),
                Instruction::I32Const(10),
                Instruction::I32Mul,
                Instruction::LocalGet(C),
                Instruction::I32Const(b'0' as i32),
                Instruction::I32Sub,
                Instruction::I32Add,
                Instruction::LocalSet(V),
            ]);
        }
        self.advance();
        self.push([
            Instruction::LocalGet(N),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(N),
            Instruction::Br(0),
            Instruction::End,
            Instruction::End,
        ]);
        if min > 0 {
            self.push([
                Instruction::LocalGet(N),
                Instruction::I32Const(min),
                Instruction::I32LtS,
            ]);
            self.fail_if();
        }
    }

    fn advance(&mut self) {
        self.push([
            Instruction::LocalGet(I),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(I),
        ]);
    }

    /// The byte `b` must come next.
    fn lit(&mut self, b: u8) {
        self.peek();
        self.push([
            Instruction::LocalGet(C),
            Instruction::I32Const(b as i32),
            Instruction::I32Ne,
        ]);
        self.fail_if();
        self.advance();
    }

    /// Consume `b` when it comes next; push 1 when it did.
    fn opt_lit(&mut self, b: u8) {
        self.peek();
        self.is_byte(b);
        self.push([Instruction::If(BlockType::Result(ValType::I32))]);
        self.advance();
        self.push([
            Instruction::I32Const(1),
            Instruction::Else,
            Instruction::I32Const(0),
            Instruction::End,
        ]);
    }

    /// Consume an optional `+` or `-`.
    fn opt_sign(&mut self) {
        self.peek();
        self.is_byte(b'+');
        self.is_byte(b'-');
        self.push([Instruction::I32Or, Instruction::If(BlockType::Empty)]);
        self.advance();
        self.push([Instruction::End]);
    }

    /// The cursor must be at the end.
    fn expect_end(&mut self) {
        self.push([
            Instruction::LocalGet(I),
            Instruction::LocalGet(E),
            Instruction::I32Ne,
        ]);
        self.fail_if();
    }

    /// Fail when `local > limit`.
    fn at_most(&mut self, local: u32, limit: i32) {
        self.push([
            Instruction::LocalGet(local),
            Instruction::I32Const(limit),
            Instruction::I32GtS,
        ]);
        self.fail_if();
    }

    /// Finish: the text matched.
    fn ok(mut self) -> Vec<Instruction<'static>> {
        self.push([Instruction::I32Const(1)]);
        self.v
    }
}

/// `(ptr, i, end)`: one or more bytes of a class.
fn whole(class: Class) -> Vec<Instruction<'static>> {
    let mut c = Code::new();
    c.run(class, 1, i32::MAX, false);
    c.expect_end();
    c.ok()
}

fn integer() -> Vec<Instruction<'static>> {
    let mut c = Code::new();
    c.opt_sign();
    c.run(Class::Digit, 1, i32::MAX, false);
    c.expect_end();
    c.ok()
}

fn number() -> Vec<Instruction<'static>> {
    let mut c = Code::new();
    c.opt_sign();
    c.run(Class::Digit, 1, i32::MAX, false);
    c.opt_lit(b'.');
    c.push([Instruction::If(BlockType::Empty)]);
    c.run(Class::Digit, 1, i32::MAX, false);
    c.push([Instruction::End]);
    c.expect_end();
    c.ok()
}

fn slug() -> Vec<Instruction<'static>> {
    let mut c = Code::new();
    c.run(Class::Slug, 1, i32::MAX, false);
    c.push([
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
    ]);
    c.opt_lit(b'-');
    c.push([Instruction::I32Eqz, Instruction::BrIf(1)]);
    c.run(Class::Slug, 1, i32::MAX, false);
    c.push([Instruction::Br(0), Instruction::End, Instruction::End]);
    c.expect_end();
    c.ok()
}

fn hex_color() -> Vec<Instruction<'static>> {
    let mut c = Code::new();
    c.lit(b'#');
    c.run(Class::Hex, 3, 6, false);
    c.push([
        Instruction::LocalGet(N),
        Instruction::I32Const(3),
        Instruction::I32Ne,
        Instruction::LocalGet(N),
        Instruction::I32Const(6),
        Instruction::I32Ne,
        Instruction::I32And,
    ]);
    c.fail_if();
    c.expect_end();
    c.ok()
}

fn uuid() -> Vec<Instruction<'static>> {
    let mut c = Code::new();
    c.run(Class::Hex, 8, 8, false);
    c.lit(b'-');
    c.run(Class::Hex, 4, 4, false);
    c.lit(b'-');
    c.run(Class::Range(b'1', b'5'), 1, 1, false);
    c.run(Class::Hex, 3, 3, false);
    c.lit(b'-');
    c.run(Class::Set(b"89abAB"), 1, 1, false);
    c.run(Class::Hex, 3, 3, false);
    c.lit(b'-');
    c.run(Class::Hex, 12, 12, false);
    c.expect_end();
    c.ok()
}

fn date() -> Vec<Instruction<'static>> {
    use Instruction as In;
    let mut c = Code::new();
    c.run(Class::Digit, 4, 4, true);
    c.push([In::LocalGet(V), In::LocalSet(A)]); // year
    c.lit(b'-');
    c.run(Class::Digit, 2, 2, true);
    c.push([In::LocalGet(V), In::LocalSet(B)]); // month
    c.lit(b'-');
    c.run(Class::Digit, 2, 2, true); // V = day
    c.expect_end();
    // month 1..=12
    c.push([
        In::LocalGet(B),
        In::I32Const(1),
        In::I32Sub,
        In::I32Const(12),
        In::I32GeU,
    ]);
    c.fail_if();
    c.push([In::LocalGet(V), In::I32Eqz]);
    c.fail_if();
    // days in the month
    c.push([
        In::LocalGet(B),
        In::I32Const(2),
        In::I32Eq,
        In::If(BlockType::Result(ValType::I32)),
        In::I32Const(28),
        // leap: (y % 4 == 0 and y % 100 != 0) or y % 400 == 0
        In::LocalGet(A),
        In::I32Const(4),
        In::I32RemU,
        In::I32Eqz,
        In::LocalGet(A),
        In::I32Const(100),
        In::I32RemU,
        In::I32Const(0),
        In::I32Ne,
        In::I32And,
        In::LocalGet(A),
        In::I32Const(400),
        In::I32RemU,
        In::I32Eqz,
        In::I32Or,
        In::I32Add,
        In::Else,
        In::I32Const(31),
    ]);
    c.push([In::I32Const(0)]);
    for month in [4, 6, 9, 11] {
        c.push([In::LocalGet(B), In::I32Const(month), In::I32Eq, In::I32Or]);
    }
    c.push([In::I32Sub, In::End, In::LocalGet(V), In::I32LtU]);
    c.fail_if();
    c.ok()
}

fn time() -> Vec<Instruction<'static>> {
    use Instruction as In;
    let mut c = Code::new();
    c.run(Class::Digit, 2, 2, true);
    c.push([In::LocalGet(V), In::LocalSet(A)]);
    c.lit(b':');
    c.run(Class::Digit, 2, 2, true);
    c.push([In::LocalGet(V), In::LocalSet(B)]);
    c.push([In::I32Const(0), In::LocalSet(V)]);
    c.opt_lit(b':');
    c.push([In::If(BlockType::Empty)]);
    c.run(Class::Digit, 2, 2, true);
    c.push([In::End]);
    c.expect_end();
    c.at_most(A, 23);
    c.at_most(B, 59);
    c.at_most(V, 59);
    c.ok()
}

fn ipv4() -> Vec<Instruction<'static>> {
    use Instruction as In;
    let mut c = Code::new();
    for part in 0..4 {
        if part > 0 {
            c.lit(b'.');
        }
        c.push([In::LocalGet(I), In::LocalSet(D)]);
        c.run(Class::Digit, 1, 3, true);
        c.at_most(V, 255);
        // no leading zero: more than one digit starting with '0'
        c.push([In::LocalGet(N), In::I32Const(1), In::I32GtS]);
        c.byte_at(D);
        c.push([In::I32Const(b'0' as i32), In::I32Eq, In::I32And]);
        c.fail_if();
    }
    c.expect_end();
    c.ok()
}

fn phone() -> Vec<Instruction<'static>> {
    use Instruction as In;
    let mut c = Code::new();
    c.opt_lit(b'+');
    // A digits, B after a separator (1 at the start), D parentheses: 0 none, 1 open, 2 closed
    c.push([
        In::Drop,
        In::I32Const(0),
        In::LocalSet(A),
        In::I32Const(1),
        In::LocalSet(B),
        In::I32Const(0),
        In::LocalSet(D),
        In::Block(BlockType::Empty),
        In::Loop(BlockType::Empty),
        In::LocalGet(I),
        In::LocalGet(E),
        In::I32GeS,
        In::BrIf(1),
    ]);
    c.peek();
    c.class(Class::Digit);
    c.push([
        In::If(BlockType::Empty),
        In::LocalGet(A),
        In::I32Const(1),
        In::I32Add,
        In::LocalSet(A),
        In::I32Const(0),
        In::LocalSet(B),
        In::Else,
    ]);
    c.class(Class::Set(b" -."));
    c.push([In::If(BlockType::Empty), In::LocalGet(B)]);
    c.fail_if();
    c.push([In::I32Const(1), In::LocalSet(B), In::Else]);
    c.is_byte(b'(');
    c.push([In::If(BlockType::Empty), In::LocalGet(D)]);
    c.fail_if();
    c.push([
        In::I32Const(1),
        In::LocalSet(D),
        In::I32Const(1),
        In::LocalSet(B),
        In::Else,
    ]);
    c.is_byte(b')');
    c.push([In::I32Eqz]);
    c.fail_if();
    // `)` closes an open `(` right after a digit
    c.push([
        In::LocalGet(D),
        In::I32Const(1),
        In::I32Ne,
        In::LocalGet(B),
        In::I32Or,
    ]);
    c.fail_if();
    c.push([
        In::I32Const(2),
        In::LocalSet(D),
        In::End, // ( / )
        In::End, // separator
        In::End, // digit
    ]);
    c.advance();
    c.push([In::Br(0), In::End, In::End]);
    // no separator or `(` last, no open `(`
    c.push([In::LocalGet(B)]);
    c.fail_if();
    c.push([In::LocalGet(D), In::I32Const(1), In::I32Eq]);
    c.fail_if();
    c.push([
        In::LocalGet(A),
        In::I32Const(7),
        In::I32Sub,
        In::I32Const(9),
        In::I32GeU,
    ]);
    c.fail_if();
    c.ok()
}

/// `(ptr, i, end)`: a domain name (see the module comment).
fn domain() -> Vec<Instruction<'static>> {
    use Instruction as In;
    let mut c = Code::new();
    c.push([
        In::LocalGet(E),
        In::LocalGet(I),
        In::I32Sub,
        In::I32Const(253),
        In::I32GtS,
    ]);
    c.fail_if();
    c.push([
        In::I32Const(0),
        In::LocalSet(A),
        In::Block(BlockType::Empty),
        In::Loop(BlockType::Empty),
        In::LocalGet(I),
        In::LocalSet(D),
    ]);
    c.run(Class::Label, 1, 63, false);
    // no hyphen first or last in a label
    c.byte_at(D);
    c.push([In::I32Const(b'-' as i32), In::I32Eq]);
    c.fail_if();
    c.push([
        In::LocalGet(I),
        In::I32Const(1),
        In::I32Sub,
        In::LocalSet(B),
    ]);
    c.byte_at(B);
    c.push([In::I32Const(b'-' as i32), In::I32Eq]);
    c.fail_if();
    c.push([
        In::LocalGet(A),
        In::I32Const(1),
        In::I32Add,
        In::LocalSet(A),
    ]);
    c.opt_lit(b'.');
    c.push([In::BrIf(0), In::End, In::End]);
    c.expect_end();
    c.push([In::LocalGet(A), In::I32Const(2), In::I32LtS]);
    c.fail_if();
    // the last label: two or more letters
    c.push([
        In::LocalGet(E),
        In::LocalGet(D),
        In::I32Sub,
        In::I32Const(2),
        In::I32LtS,
    ]);
    c.fail_if();
    c.push([
        In::Block(BlockType::Empty),
        In::Loop(BlockType::Empty),
        In::LocalGet(D),
        In::LocalGet(E),
        In::I32GeS,
        In::BrIf(1),
    ]);
    c.byte_at(D);
    c.push([In::LocalSet(C)]);
    c.class(Class::Alpha);
    c.push([In::I32Eqz]);
    c.fail_if();
    c.push([
        In::LocalGet(D),
        In::I32Const(1),
        In::I32Add,
        In::LocalSet(D),
        In::Br(0),
        In::End,
        In::End,
    ]);
    c.ok()
}

fn email(domain_fn: u32) -> Vec<Instruction<'static>> {
    use Instruction as In;
    let mut c = Code::new();
    c.push([
        In::LocalGet(E),
        In::LocalGet(I),
        In::I32Sub,
        In::I32Const(254),
        In::I32GtS,
    ]);
    c.fail_if();
    // A = index of the `@`
    c.push([
        In::LocalGet(I),
        In::LocalSet(A),
        In::Block(BlockType::Empty),
        In::Loop(BlockType::Empty),
        In::LocalGet(A),
        In::LocalGet(E),
        In::I32GeS,
    ]);
    c.fail_if();
    c.byte_at(A);
    c.push([
        In::I32Const(b'@' as i32),
        In::I32Eq,
        In::BrIf(1),
        In::LocalGet(A),
        In::I32Const(1),
        In::I32Add,
        In::LocalSet(A),
        In::Br(0),
        In::End,
        In::End,
    ]);
    // local part: 1..=64 bytes
    c.push([
        In::LocalGet(A),
        In::LocalGet(I),
        In::I32Sub,
        In::I32Const(1),
        In::I32Sub,
        In::I32Const(64),
        In::I32GeU,
    ]);
    c.fail_if();
    // B = after a dot (1 at the start)
    c.push([
        In::I32Const(1),
        In::LocalSet(B),
        In::Block(BlockType::Empty),
        In::Loop(BlockType::Empty),
        In::LocalGet(I),
        In::LocalGet(A),
        In::I32GeS,
        In::BrIf(1),
    ]);
    c.byte_at(I);
    c.push([In::LocalSet(C)]);
    c.is_byte(b'.');
    c.push([In::If(BlockType::Empty), In::LocalGet(B)]);
    c.fail_if();
    c.push([In::I32Const(1), In::LocalSet(B), In::Else]);
    c.class(Class::EmailLocal);
    c.push([In::I32Eqz]);
    c.fail_if();
    c.push([In::I32Const(0), In::LocalSet(B), In::End]);
    c.advance();
    c.push([In::Br(0), In::End, In::End, In::LocalGet(B)]);
    c.fail_if();
    c.push([
        In::LocalGet(P),
        In::LocalGet(A),
        In::I32Const(1),
        In::I32Add,
        In::LocalGet(E),
        In::Call(domain_fn),
        In::I32Eqz,
    ]);
    c.fail_if();
    c.ok()
}

fn url(domain_fn: u32, ipv4_fn: u32) -> Vec<Instruction<'static>> {
    use Instruction as In;
    let mut c = Code::new();
    for b in *b"http" {
        c.lit(b);
    }
    c.opt_lit(b's');
    c.push([In::Drop]);
    for b in *b"://" {
        c.lit(b);
    }
    // host: A..B, up to `:`, `/`, `?`, `#` or the end
    c.push([
        In::LocalGet(I),
        In::LocalSet(A),
        In::LocalGet(I),
        In::LocalSet(B),
        In::Block(BlockType::Empty),
        In::Loop(BlockType::Empty),
        In::LocalGet(B),
        In::LocalGet(E),
        In::I32GeS,
        In::BrIf(1),
    ]);
    c.byte_at(B);
    c.push([In::LocalSet(C)]);
    c.class(Class::Set(b":/?#"));
    c.push([
        In::BrIf(1),
        In::LocalGet(B),
        In::I32Const(1),
        In::I32Add,
        In::LocalSet(B),
        In::Br(0),
        In::End,
        In::End,
    ]);
    // localhost
    c.push([
        In::LocalGet(B),
        In::LocalGet(A),
        In::I32Sub,
        In::I32Const(9),
        In::I32Eq,
    ]);
    for (k, b) in b"localhost".iter().enumerate() {
        c.push([
            In::LocalGet(P),
            In::LocalGet(A),
            In::I32Add,
            In::I32Load8U(MemArg {
                offset: 4 + k as u64,
                align: 0,
                memory_index: 0,
            }),
            In::I32Const(*b as i32),
            In::I32Eq,
            In::I32And,
        ]);
    }
    c.push([
        In::LocalGet(P),
        In::LocalGet(A),
        In::LocalGet(B),
        In::Call(ipv4_fn),
        In::I32Or,
        In::LocalGet(P),
        In::LocalGet(A),
        In::LocalGet(B),
        In::Call(domain_fn),
        In::I32Or,
        In::I32Eqz,
    ]);
    c.fail_if();
    c.push([In::LocalGet(B), In::LocalSet(I)]);
    // port
    c.opt_lit(b':');
    c.push([In::If(BlockType::Empty)]);
    c.run(Class::Digit, 1, 5, true);
    c.at_most(V, 65535);
    c.push([In::End]);
    // path, query or fragment
    c.peek();
    c.push([
        In::LocalGet(C),
        In::I32Const(-1),
        In::I32Ne,
        In::If(BlockType::Empty),
    ]);
    c.class(Class::Set(b"/?#"));
    c.push([In::I32Eqz]);
    c.fail_if();
    c.run(Class::Visible, 0, i32::MAX, false);
    c.push([In::End]);
    c.expect_end();
    c.ok()
}

/// Register the pattern matchers and `__pattern_matches(text, id) -> 1 | 0`
/// (also `string.matches`). Idempotent. Returns the dispatcher's index.
pub fn register_pattern_functions(codegen: &mut CodeGenerator) -> Result<u32, CompilerError> {
    if let Some(index) = codegen.get_function_index(PATTERN_MATCHES_FN) {
        return Ok(index);
    }
    use WasmType::I32;
    let params = [I32, I32, I32];
    let locals = [I32; RANGE_LOCALS];
    let register = |codegen: &mut CodeGenerator,
                    name: &str,
                    body: Vec<Instruction<'static>>|
     -> Result<u32, CompilerError> {
        register_stdlib_function_with_locals(codegen, name, &params, Some(I32), &locals, body)
    };
    let domain_fn = register(codegen, "__pattern_domain", domain())?;
    let ipv4_fn = register(codegen, "__pattern_ipv4", ipv4())?;
    let mut by_id: Vec<u32> = Vec::with_capacity(PATTERN_NAMES.len());
    for name in PATTERN_NAMES {
        let index = match name {
            "ipv4" => ipv4_fn,
            _ => {
                let body = match name {
                    "email" => email(domain_fn),
                    "url" => url(domain_fn, ipv4_fn),
                    "uuid" => uuid(),
                    "phone" => phone(),
                    "date" => date(),
                    "integer" => integer(),
                    "number" => number(),
                    "alphanumeric" => whole(Class::AlNum),
                    "slug" => slug(),
                    "numeric" => whole(Class::Digit),
                    "alpha" => whole(Class::Alpha),
                    "time" => time(),
                    "hexColor" => hex_color(),
                    other => unreachable!("pattern {other} has no matcher"),
                };
                register(codegen, &format!("__pattern_{name}"), body)?
            }
        };
        by_id.push(index);
    }

    // __pattern_matches(text, id): local 2 = length
    let mut body = vec![
        Instruction::LocalGet(0),
        Instruction::I32Load(MemArg {
            offset: 0,
            align: 2,
            memory_index: 0,
        }),
        Instruction::LocalSet(2),
    ];
    for (id, index) in by_id.iter().enumerate() {
        body.extend([
            Instruction::LocalGet(1),
            Instruction::I32Const(id as i32),
            Instruction::I32Eq,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(0),
            Instruction::I32Const(0),
            Instruction::LocalGet(2),
            Instruction::Call(*index),
            Instruction::Return,
            Instruction::End,
        ]);
    }
    body.push(Instruction::I32Const(0));
    let index = register_stdlib_function_with_locals(
        codegen,
        PATTERN_MATCHES_FN,
        &[I32, I32],
        Some(I32),
        &[I32],
        body,
    )?;
    codegen.add_function_alias("string.matches", index);
    Ok(index)
}
