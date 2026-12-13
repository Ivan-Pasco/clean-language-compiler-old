//! Rewrites for the `bytes` type (decision TYP-02; gaps SRV-09, SRV-19,
//! STO-01): the request body, the content of `storage.write` /
//! `storage.read` and the old opaque byte handle are `bytes` now.
//!
//! Old code only ever used the body and stored content as text, so each
//! text use gets its explicit conversion and every place that takes bytes
//! gets them unconverted:
//!
//! - `req.body` read as text → `req.body.toText()`;
//! - `req.body_bytes()` → `req.body` (`integer h = req.body_bytes()` →
//!   `bytes h = req.body`);
//! - `storage.read(p)` → `storage.read(p).toText()`;
//! - `storage.write(p, text)` → `storage.write(p, text.toBytes())`;
//!   `storage.write(p, req.body)` stays as it is.
//!
//! A line that already has the new form is left alone, so a second run
//! changes nothing.

use std::collections::HashSet;

use super::engine::Change;
use super::server::{code_mask, find_calls};

/// The rule id, as listed in `rules::RULES`.
pub const BYTES: &str = "bytes-body";

/// The result of the bytes rule over one source text (one line in, one line
/// out, so line numbers do not move).
pub struct Rewrite {
    pub source: String,
    pub changes: Vec<Change>,
}

/// Apply the rule to `source` when the file uses the server or storage
/// library (`uses_server` / `uses_storage`).
pub fn rewrite(source: &str, uses_server: bool, uses_storage: bool) -> Rewrite {
    let mut out = Rewrite {
        source: source.to_string(),
        changes: Vec::new(),
    };
    if !uses_server && !uses_storage {
        return out;
    }
    let mut lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let bytes_names = bytes_variables(&lines);
    for (i, line) in lines.iter_mut().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let mut new = line.clone();
        if uses_storage {
            new = storage_content(&new, &bytes_names);
        }
        if uses_server {
            new = body_handle(&new);
            new = body_text(&new);
        }
        if new != *line {
            out.changes.push(Change {
                line: i + 1,
                rule: BYTES,
                before: trimmed.to_string(),
                after: new.trim().to_string(),
            });
            *line = new;
        }
    }
    out.source = lines.join("\n");
    out
}

/// Names the text declares `bytes` (variables and parameters): a value that
/// is already `bytes` needs no conversion (compiler-old #159).
fn bytes_variables(lines: &[String]) -> HashSet<String> {
    let mut names = HashSet::new();
    for line in lines {
        let code = match super::server::comment_start(line) {
            Some(end) => &line[..end],
            None => line.as_str(),
        };
        let tokens: Vec<&str> = code
            .split(|c: char| c.is_whitespace() || c == '(' || c == ',' || c == ')')
            .filter(|s| !s.is_empty())
            .collect();
        for w in tokens.windows(2) {
            let is_name = w[1].chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
            if w[0] == "bytes" && is_name {
                names.insert(w[1].to_string());
            }
        }
    }
    names
}

/// Whether `text` is one value the conversion can be appended to without
/// brackets: a name, a field path, a call or a literal.
pub(super) fn is_simple(text: &str) -> bool {
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ' ' | '+' | '-' | '*' | '/' | '%' | '<' | '>' | '=' if depth == 0 => return false,
            _ => {}
        }
    }
    !text.starts_with("not ")
}

/// `value` with `.method()` appended (in brackets when it is not one value).
fn convert(value: &str, method: &str) -> String {
    if is_simple(value) {
        format!("{value}.{method}()")
    } else {
        format!("({value}).{method}()")
    }
}

/// `storage.write(p, text)` → `storage.write(p, text.toBytes())`;
/// `storage.read(p)` → `storage.read(p).toText()`.
fn storage_content(line: &str, bytes_names: &HashSet<String>) -> String {
    let mut text = line.to_string();
    for call in find_calls(&text, "storage.write").into_iter().rev() {
        let [path, content] = call.args.as_slice() else {
            continue;
        };
        let content = content.trim();
        // A number or boolean was never text: the compiler reports it
        // (SEM001) and the rule leaves it.
        let not_text = content == "true" || content == "false" || content.parse::<f64>().is_ok();
        if not_text {
            continue;
        }
        let new_content = if content == "req.body"
            || content == "req.body.toText()"
            || content.ends_with(".toBytes()")
            || content.ends_with(".content")
            || bytes_names.contains(content)
        {
            // Already bytes (the body, an upload, converted text).
            content
                .strip_suffix(".toText()")
                .unwrap_or(content)
                .to_string()
        } else {
            convert(content, "toBytes")
        };
        if new_content == content {
            continue;
        }
        text = format!(
            "{}storage.write({}, {}){}",
            &text[..call.start],
            path,
            new_content,
            &text[call.end + 1..]
        );
    }
    for call in find_calls(&text, "storage.read").into_iter().rev() {
        let rest = &text[call.end + 1..];
        let declared_bytes = text[..call.start].trim_start().starts_with("bytes ");
        if rest.starts_with(".toText(") || declared_bytes {
            continue;
        }
        text = format!(
            "{}{}.toText(){}",
            &text[..call.start],
            &text[call.start..=call.end],
            rest
        );
    }
    text
}

/// `req.body_bytes()` → `req.body`; an `integer` that held the handle is
/// `bytes` now.
fn body_handle(line: &str) -> String {
    if find_calls(line, "req.body_bytes").is_empty() {
        return line.to_string();
    }
    let mut text = line.to_string();
    for call in find_calls(&text, "req.body_bytes").into_iter().rev() {
        if call.args.is_empty() {
            text = format!("{}req.body{}", &text[..call.start], &text[call.end + 1..]);
        }
    }
    let body = text.trim_start();
    if let Some(rest) = body.strip_prefix("integer ") {
        if rest.trim_end().ends_with("= req.body") {
            let indent = &text[..text.len() - body.len()];
            text = format!("{indent}bytes {rest}");
        }
    }
    text
}

/// The byte positions where `req.body` is read as text: not followed by a
/// longer name, a call or `.toText(`, and not a whole value that is used as
/// bytes (a `bytes` declaration, the content of `storage.write`, the data
/// of `res.binary`, `fs.write_bytes`, `crypto.sha256_bytes`,
/// `conn.replyBytes`).
fn body_text(line: &str) -> String {
    let mask = code_mask(line);
    let bytes = line.as_bytes();
    let pat = "req.body";
    // Spans of arguments that take bytes.
    let mut byte_args: Vec<(usize, usize)> = Vec::new();
    for (name, index) in [
        ("storage.write", 1),
        ("fs.write_bytes", 1),
        ("crypto.sha256_bytes", 0),
        ("res.binary", 0),
        ("conn.replyBytes", 0),
    ] {
        for call in find_calls(line, name) {
            if call.args.get(index).map(|a| a.trim()) == Some(pat) {
                // The argument's position in the line.
                if let Some(rel) = line[call.start..=call.end].find(pat) {
                    let mut at = call.start + rel;
                    // The `index`-th occurrence of exactly `req.body`.
                    while at < call.end {
                        let after = at + pat.len();
                        let ends = bytes
                            .get(after)
                            .is_some_and(|c| *c == b',' || *c == b')' || *c == b' ');
                        if ends {
                            byte_args.push((at, after));
                            break;
                        }
                        match line[after..call.end].find(pat) {
                            Some(next) => at = after + next,
                            None => break,
                        }
                    }
                }
            }
        }
    }
    let trimmed = line.trim_start();
    let declares_bytes =
        trimmed.starts_with("bytes ") && trimmed.trim_end().ends_with("= req.body");

    let mut out = String::with_capacity(line.len() + 16);
    let mut copied = 0;
    let mut from = 0;
    while let Some(rel) = line[from..].find(pat) {
        let at = from + rel;
        from = at + pat.len();
        if !mask[at] {
            continue;
        }
        if at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || matches!(bytes[at - 1], b'_' | b'.'))
        {
            continue;
        }
        let after = at + pat.len();
        let next = bytes.get(after).copied();
        if next.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'(') {
            continue;
        }
        if line[after..].starts_with(".toText(") {
            continue;
        }
        if declares_bytes || byte_args.iter().any(|(s, _)| *s == at) {
            continue;
        }
        out.push_str(&line[copied..after]);
        out.push_str(".toText()");
        copied = after;
    }
    out.push_str(&line[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str, server: bool, storage: bool) -> String {
        rewrite(src, server, storage).source
    }

    #[test]
    fn a_value_declared_bytes_is_not_converted() {
        // compiler-old #159: `body` is already `bytes`.
        let src = "endpoints:\n\tPOST \"/save\":\n\t\tbytes body = req.body\n\t\tstorage.write(\"a.bin\", body) onError:\n\t\t\treturn 1\n";
        assert_eq!(rewrite(src, true, true).changes.len(), 0);
        let param = "functions:\n\tvoid keep(bytes data)\n\t\tstorage.write(\"a.bin\", data)\n";
        assert_eq!(rewrite(param, false, true).changes.len(), 0);
        // A text value still gets its conversion.
        let text = "start:\n\tstring body = \"x\"\n\tstorage.write(\"a.txt\", body)\n";
        assert_eq!(rewrite(text, false, true).changes.len(), 1);
    }

    #[test]
    fn the_body_read_as_text_is_converted() {
        assert_eq!(
            run("\t\tstring raw = req.body", true, false),
            "\t\tstring raw = req.body.toText()"
        );
        assert_eq!(
            run("\t\tany data = json.textToData(req.body)", true, false),
            "\t\tany data = json.textToData(req.body.toText())"
        );
    }

    #[test]
    fn bytes_uses_of_the_body_stay() {
        for line in [
            "\t\tbytes raw = req.body",
            "\t\tstring hash = req.bodySha256()",
            "\t\tstring raw = req.body.toText()",
            "\t\treturn res.binary(req.body, \"application/pdf\")",
            "\t\tstring s = \"req.body\"",
        ] {
            assert_eq!(run(line, true, false), line);
        }
    }

    #[test]
    fn the_handle_becomes_the_body() {
        assert_eq!(
            run("\t\tinteger handle = req.body_bytes()", true, false),
            "\t\tbytes handle = req.body"
        );
        assert_eq!(
            run(
                "\t\tinteger code = fs.write_bytes(path, req.body_bytes())",
                true,
                false
            ),
            "\t\tinteger code = fs.write_bytes(path, req.body)"
        );
    }

    #[test]
    fn storage_content_is_bytes() {
        assert_eq!(
            run("\tstorage.write(path, body)", false, true),
            "\tstorage.write(path, body.toBytes())"
        );
        assert_eq!(
            run("\tstorage.write(path, \"a\" + b)", false, true),
            "\tstorage.write(path, (\"a\" + b).toBytes())"
        );
        assert_eq!(
            run("\tstring got = storage.read(path)", false, true),
            "\tstring got = storage.read(path).toText()"
        );
        assert_eq!(
            run("\t\tstorage.write(dest, req.body) onError:", true, true),
            "\t\tstorage.write(dest, req.body) onError:"
        );
        assert_eq!(
            run("\tstorage.write(\"h\", 5)", false, true),
            "\tstorage.write(\"h\", 5)"
        );
    }

    #[test]
    fn a_second_run_changes_nothing() {
        let src = "\t\tstring raw = req.body\n\t\tstorage.write(p, raw)\n\t\tstring got = storage.read(p)\n\t\tinteger h = req.body_bytes()";
        let once = run(src, true, true);
        assert_eq!(run(&once, true, true), once);
    }
}
