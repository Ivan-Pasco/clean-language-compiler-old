//! A small scanner over Clean source text, used to find the exact extent of
//! the code an old form covers (an operand of `+`, a placeholder, a
//! statement) once the compiler has said where the old form is.

use crate::parser::token_parser::old_forms::skip_placeholder;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Str,
    Name,
    Number,
    Op,
    Open,
    Close,
    Comma,
    Dot,
    Colon,
    Comment,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tok {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

impl Tok {
    pub fn text<'a>(&self, source: &'a str) -> &'a str {
        &source[self.start..self.end]
    }
}

/// Words that end an operand: keywords and operator words.
pub fn is_boundary_word(word: &str) -> bool {
    matches!(
        word,
        "and"
            | "or"
            | "not"
            | "is"
            | "isnt"
            | "default"
            | "onError"
            | "then"
            | "else"
            | "if"
            | "while"
            | "iterate"
            | "in"
            | "to"
            | "step"
            | "return"
            | "print"
            | "error"
            | "later"
            | "start"
            | "background"
            | "break"
            | "continue"
    )
}

/// Byte offset of the end of the string literal whose opening quote is at
/// `quote` (just past the closing quote, or the end of the line).
pub fn string_end(source: &str, quote: usize) -> usize {
    let bytes = source.as_bytes();
    let mut i = quote + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return i + 1,
            b'\n' => return i,
            b'\\' => i += 2,
            b'{' => {
                let (placeholder, _) =
                    crate::lexer::specification_lexer::brace_opens_placeholder(&source[i..]);
                if placeholder {
                    i = skip_placeholder(source, i);
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    bytes.len()
}

/// The tokens of `source[from..to]` (one or more lines).
pub fn tokens(source: &str, from: usize, to: usize) -> Vec<Tok> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut i = from;
    while i < to {
        let c = bytes[i];
        let start = i;
        let kind = match c {
            b' ' | b'\t' | b'\r' | b'\n' => {
                i += 1;
                continue;
            }
            b'"' => {
                i = string_end(source, i);
                Kind::Str
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < to && bytes[i] != b'\n' {
                    i += 1;
                }
                Kind::Comment
            }
            b'(' | b'[' | b'{' => {
                i += 1;
                Kind::Open
            }
            b')' | b']' | b'}' => {
                i += 1;
                Kind::Close
            }
            b',' => {
                i += 1;
                Kind::Comma
            }
            b'.' => {
                i += 1;
                Kind::Dot
            }
            b':' => {
                i += 1;
                Kind::Colon
            }
            b'0'..=b'9' => {
                while i < to && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                    i += 1;
                }
                // A decimal part (`2.5`), not a method call on a number.
                if i + 1 < to && bytes[i] == b'.' && bytes[i + 1].is_ascii_digit() {
                    i += 1;
                    while i < to && bytes[i].is_ascii_alphanumeric() {
                        i += 1;
                    }
                }
                Kind::Number
            }
            b'=' | b'!' | b'<' | b'>' => {
                i += 1;
                if i < to && bytes[i] == b'=' {
                    i += 1;
                }
                Kind::Op
            }
            b'+' | b'-' | b'*' | b'/' | b'%' | b'^' => {
                i += 1;
                Kind::Op
            }
            c if c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 => {
                while i < to
                    && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] >= 0x80)
                {
                    i += 1;
                }
                Kind::Name
            }
            _ => {
                i += 1;
                Kind::Other
            }
        };
        out.push(Tok {
            kind,
            start,
            end: i.min(to),
        });
    }
    out
}

/// Byte offset of the start of each line (index 0 = line 1).
pub fn line_starts(source: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (i, b) in source.bytes().enumerate() {
        if b == b'\n' {
            starts.push(i + 1);
        }
    }
    starts
}

/// Byte range of a line (1-based), without its newline.
pub fn line_range(source: &str, starts: &[usize], line: usize) -> Option<(usize, usize)> {
    let start = *starts.get(line.checked_sub(1)?)?;
    let end = source[start..]
        .find('\n')
        .map_or(source.len(), |n| start + n);
    Some((start, end))
}

/// Byte offset of a 1-based line and column (columns count characters).
pub fn offset_of(source: &str, starts: &[usize], line: usize, column: usize) -> Option<usize> {
    let (start, end) = line_range(source, starts, line)?;
    let mut offset = start;
    for (n, (i, _)) in source[start..end].char_indices().enumerate() {
        offset = start + i;
        if n + 1 == column {
            return Some(offset);
        }
    }
    if column == source[start..end].chars().count() + 1 {
        return Some(end);
    }
    let _ = offset;
    None
}

/// Index of the token that starts at `offset`.
pub fn token_at(toks: &[Tok], offset: usize) -> Option<usize> {
    toks.iter().position(|t| t.start == offset)
}

fn is_word(t: &Tok, source: &str, word: &str) -> bool {
    t.kind == Kind::Name && t.text(source) == word
}

/// Whether the token is an operand boundary at depth 0.
fn ends_operand(t: &Tok, source: &str, additive_ends: bool) -> bool {
    match t.kind {
        Kind::Comma | Kind::Colon | Kind::Comment => true,
        Kind::Op => {
            let op = t.text(source);
            matches!(op, "==" | "!=" | "<" | ">" | "<=" | ">=" | "=")
                || (additive_ends && matches!(op, "+" | "-"))
        }
        Kind::Name => is_boundary_word(t.text(source)),
        _ => false,
    }
}

/// The right operand of the binary operator at token `op` (an additive
/// operator): from the token after it up to the next `+`, `-` or weaker
/// operator at the same bracket depth. Returns token indexes `[first, last]`.
pub fn right_operand(toks: &[Tok], source: &str, op: usize) -> Option<(usize, usize)> {
    let first = op + 1;
    let mut i = first;
    let mut depth = 0usize;
    // A leading unary `-` or `not` belongs to the operand.
    while i < toks.len()
        && ((toks[i].kind == Kind::Op && toks[i].text(source) == "-")
            || is_word(&toks[i], source, "not"))
    {
        i += 1;
    }
    let mut last = None;
    while i < toks.len() {
        let t = &toks[i];
        match t.kind {
            Kind::Open => depth += 1,
            Kind::Close => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            _ if depth == 0 && ends_operand(t, source, true) => break,
            _ => {}
        }
        last = Some(i);
        i += 1;
    }
    if depth != 0 {
        return None;
    }
    last.map(|l| (first, l))
}

/// The left operand of the binary operator at token `op`: the whole
/// additive chain before it, back to the first weaker operator, keyword,
/// comma or open bracket at the same depth.
pub fn left_operand(toks: &[Tok], source: &str, op: usize) -> Option<(usize, usize)> {
    let last = op.checked_sub(1)?;
    let mut i = last as isize;
    let mut depth = 0usize;
    let mut first: Option<usize> = None;
    while i >= 0 {
        let t = &toks[i as usize];
        match t.kind {
            Kind::Close => depth += 1,
            Kind::Open => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
            }
            _ if depth == 0 && ends_operand(t, source, false) => break,
            _ => {}
        }
        // Two operands side by side (`print x`, `string s`) end the chain.
        if let (0, Some(f)) = (depth, first) {
            let next: &Tok = &toks[f];
            let operand_like =
                |k: Kind| matches!(k, Kind::Name | Kind::Str | Kind::Number | Kind::Close);
            if operand_like(t.kind) && matches!(next.kind, Kind::Name | Kind::Str | Kind::Number) {
                break;
            }
        }
        first = Some(i as usize);
        i -= 1;
    }
    if depth != 0 {
        return None;
    }
    first.map(|f| (f, last))
}

/// Whether tokens `[first, last]` are a name or a field path (`a`, `a.b.c`).
pub fn is_field_path(toks: &[Tok], source: &str, first: usize, last: usize) -> bool {
    let mut expect_name = true;
    for t in &toks[first..=last] {
        if expect_name {
            if t.kind != Kind::Name {
                return false;
            }
            let word = t.text(source);
            if is_boundary_word(word) || matches!(word, "true" | "false" | "none") {
                return false;
            }
        } else if t.kind != Kind::Dot {
            return false;
        }
        expect_name = !expect_name;
    }
    !expect_name
}

/// Whether tokens `[first, last]` are a single postfix expression (a name,
/// call, field or index chain, or one literal) that a `.toString()` can
/// follow without brackets.
pub fn is_postfix_chain(toks: &[Tok], source: &str, first: usize, last: usize) -> bool {
    if matches!(toks[first].kind, Kind::Number) {
        return false;
    }
    let mut depth = 0usize;
    let mut previous: Option<Kind> = None;
    for t in &toks[first..=last] {
        match t.kind {
            Kind::Open => depth += 1,
            Kind::Close => depth = depth.saturating_sub(1),
            Kind::Op if depth == 0 => return false,
            Kind::Name if depth == 0 && is_boundary_word(t.text(source)) => return false,
            Kind::Name | Kind::Str | Kind::Number if depth == 0 => {
                if matches!(
                    previous,
                    Some(Kind::Name | Kind::Str | Kind::Number | Kind::Close)
                ) {
                    return false;
                }
            }
            _ => {}
        }
        if depth == 0 || t.kind == Kind::Open {
            previous = Some(t.kind);
        }
    }
    depth == 0
}
