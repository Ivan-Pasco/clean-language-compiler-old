//! Rewrites for the removed `validate name:` block (Phase 5 slice 5.4,
//! foundation/convergence/gaps/lib-validator.md, VAL-01..VAL-20).
//!
//! The old block wrote a field on one line (`email: string required match:
//! email`); the new `validator Name:` block writes `field email:` and one
//! rule per line. The compiler rejects the old block before it builds
//! anything from it, so this rule works on the text: a top-level block is
//! rewritten line by line. A block it cannot rewrite safely stays as it is
//! with a to-do: a block inside a function (a rule set is declared at the top
//! level), a `custom:` function (it becomes a class with the capability
//! `Check`), a bound that is not a number. Every other use of the old rule
//! set — `name.check input:` statements and `validator.*` calls — is a to-do:
//! the result is now a `ValidationResult`.

use super::engine::{Change, Todo};

/// Rule id, as listed in `rules::RULES`.
pub const RULE: &str = "validator-block";

/// The result of the validator rule over one source text.
pub struct Rewrite {
    pub source: String,
    /// Original line of each line of `source`.
    pub origin: Vec<usize>,
    pub changes: Vec<Change>,
    pub todos: Vec<Todo>,
}

fn todo(line: usize, message: String) -> Todo {
    Todo {
        line,
        rule: RULE.to_string(),
        message,
    }
}

/// The header `validate name:` → `(indent, name)`.
fn header(line: &str) -> Option<(usize, String)> {
    let indent = line.chars().take_while(|c| *c == '\t').count();
    let rest = line[indent..].strip_prefix("validate ")?;
    let rest = rest.split("//").next().unwrap_or("").trim_end();
    let name = rest.strip_suffix(':')?.trim();
    let valid = name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric());
    valid.then(|| (indent, name.to_string()))
}

/// The old field rules of one line, in the order written.
#[derive(Default)]
struct OldField {
    name: String,
    kind: String,
    required: bool,
    trim: bool,
    rules: Vec<(String, String)>,
}

/// Split the text after `name: type` into its rule words.
fn read_field(name: &str, rest: &str) -> Result<OldField, String> {
    let mut field = OldField {
        name: name.to_string(),
        ..OldField::default()
    };
    let mut words = rest.trim();
    let first = words.split_whitespace().next().unwrap_or("");
    if !matches!(first, "string" | "integer" | "number" | "boolean") {
        return Err(format!("field {name} has no type the old block knew"));
    }
    field.kind = first.to_string();
    words = words[first.len()..].trim_start();
    while !words.is_empty() {
        let word: String = words
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        let after = words[word.len()..].trim_start();
        match word.as_str() {
            "required" => {
                field.required = true;
                words = after;
            }
            "trim" => {
                field.trim = true;
                words = after;
            }
            "length" | "min" | "max" | "match" | "oneOf" | "custom" => {
                let Some(value) = after.strip_prefix(':') else {
                    return Err(format!("`{word}` on field {name} has no colon"));
                };
                let value = value.trim_start();
                // The value ends where the next rule word starts.
                let end = next_rule(value);
                let text = value[..end].trim();
                field.rules.push((word.clone(), text.to_string()));
                words = value[end..].trim_start();
            }
            _ => return Err(format!("`{word}` on field {name} is not an old rule")),
        }
    }
    Ok(field)
}

/// Byte offset of the next rule word (outside quotes) in `text`.
fn next_rule(text: &str) -> usize {
    let bytes = text.as_bytes();
    let mut in_text = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if in_text => i += 1,
            b'"' => in_text = !in_text,
            b' ' if !in_text => {
                let rest = &text[i + 1..];
                let word: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric())
                    .collect();
                let colon = rest[word.len()..].trim_start().starts_with(':');
                if matches!(word.as_str(), "required" | "trim")
                    || (colon
                        && matches!(
                            word.as_str(),
                            "length" | "min" | "max" | "match" | "oneOf" | "custom"
                        ))
                {
                    return i;
                }
            }
            _ => {}
        }
        i += 1;
    }
    text.len()
}

fn is_number(text: &str) -> bool {
    let t = text.strip_prefix('-').unwrap_or(text);
    !t.is_empty() && t.chars().all(|c| c.is_ascii_digit() || c == '.') && !t.starts_with('.')
}

/// Old message text (as written between quotes) → new message text: braces
/// were plain text in the old block, placeholders in the new one.
fn message_text(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                out.push('\\');
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            other => out.push(other),
        }
    }
    out
}

/// The new lines of one old field.
fn field_lines(field: &OldField, message: Option<&str>) -> Result<Vec<String>, String> {
    let mut lines = vec![format!("\tfield {}:", field.name)];
    let message_line = message.map(|m| format!("\t\t\tmessage: \"{}\"", message_text(m)));
    let rule = |text: String, fails: bool, lines: &mut Vec<String>| {
        lines.push(format!("\t\t{text}"));
        if fails {
            if let Some(m) = &message_line {
                lines.push(m.clone());
            }
        }
    };
    if field.required {
        rule("required: true".to_string(), true, &mut lines);
    }
    if field.trim {
        rule("trim: true".to_string(), false, &mut lines);
    }
    rule(format!("type: {}", field.kind), true, &mut lines);
    for (word, value) in &field.rules {
        match word.as_str() {
            "length" => {
                let parts: Vec<&str> = value.split(" to ").map(str::trim).collect();
                match parts.as_slice() {
                    [low, high] if low.parse::<u64>().is_ok() && high.parse::<u64>().is_ok() => {
                        rule(format!("minLength: {low}"), true, &mut lines);
                        rule(format!("maxLength: {high}"), true, &mut lines);
                    }
                    _ => {
                        return Err(format!(
                            "`length: {value}` on field {}: the bounds are not whole numbers",
                            field.name
                        ))
                    }
                }
            }
            "min" | "max" => {
                if !is_number(value) {
                    return Err(format!(
                        "`{word}: {value}` on field {}: the bound is not a number",
                        field.name
                    ));
                }
                rule(format!("{word}: {value}"), true, &mut lines);
            }
            "match" => {
                let pattern = value.trim_matches('"');
                rule(format!("match: \"{pattern}\""), true, &mut lines);
            }
            "oneOf" => rule(format!("allowedValues: {value}"), true, &mut lines),
            _ => {
                return Err(format!(
                    "field {} uses `custom: {value}`: write a class with the capability Check (`boolean check(any value)`) and name it in `custom:`",
                    field.name
                ))
            }
        }
    }
    Ok(lines)
}

/// The class name of an old rule set: its name with a capital first letter.
pub fn class_name(name: &str) -> String {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) => first.to_ascii_uppercase().to_string() + chars.as_str(),
        None => String::new(),
    }
}

/// Rewrite one block (header at `start`, body up to `end`). `Err` holds the
/// reason it is left as it is.
fn rewrite_block(
    lines: &[String],
    start: usize,
    end: usize,
    name: &str,
) -> Result<Vec<String>, String> {
    let mut fields: Vec<OldField> = Vec::new();
    let mut messages: Vec<(String, String)> = Vec::new();
    let mut default_message: Option<String> = None;
    let mut in_messages = false;
    for line in &lines[start + 1..end] {
        let level = line.chars().take_while(|c| *c == '\t').count();
        let text = line.trim();
        if text.is_empty() || text.starts_with("//") {
            continue;
        }
        if level == 1 && text == "messages:" {
            in_messages = true;
            continue;
        }
        let Some((key, rest)) = text.split_once(':') else {
            return Err(format!("`{text}` is not a field line"));
        };
        let key = key.trim();
        if in_messages && level == 2 {
            let value = rest.trim();
            let Some(raw) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else {
                return Err(format!("the message of {key} is not text in quotes"));
            };
            if key == "default" {
                default_message = Some(raw.to_string());
            } else {
                messages.push((key.to_string(), raw.to_string()));
            }
            continue;
        }
        if level != 1 || in_messages {
            return Err(format!("`{text}` is not a field line"));
        }
        fields.push(read_field(key, rest)?);
    }
    let mut out = vec![format!("validator {}:", class_name(name))];
    for field in &fields {
        let own = messages
            .iter()
            .find(|(k, _)| *k == field.name)
            .map(|(_, m)| m.as_str())
            .or(default_message.as_deref());
        out.extend(field_lines(field, own)?);
    }
    Ok(out)
}

/// The lines (0-based) outside every block that use `name` as a word.
fn uses_of(lines: &[String], name: &str, blocks: &[(usize, usize)]) -> Vec<usize> {
    let mut out = Vec::new();
    for (k, line) in lines.iter().enumerate() {
        if blocks.iter().any(|(start, end)| k >= *start && k < *end) {
            continue;
        }
        let code = line.split("//").next().unwrap_or("");
        if code
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|w| w == name)
        {
            out.push(k);
        }
    }
    out
}

/// Apply the rule to `source`.
pub fn rewrite(source: &str, only: Option<&str>) -> Rewrite {
    let mut out = Rewrite {
        source: source.to_string(),
        origin: (1..=source.split('\n').count()).collect(),
        changes: Vec::new(),
        todos: Vec::new(),
    };
    if only.is_some_and(|r| r != RULE)
        || !(source.contains("validate ") || source.contains("validator."))
    {
        return out;
    }
    let lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    // Every old block: (header line, end of body, end with blank lines, indent, name).
    let mut blocks: Vec<(usize, usize, usize, usize, String)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let Some((indent, name)) = header(&lines[i]) else {
            i += 1;
            continue;
        };
        let mut end = i + 1;
        while end < lines.len() {
            let l = &lines[end];
            let level = l.chars().take_while(|c| *c == '\t').count();
            if !l.trim().is_empty() && level <= indent {
                break;
            }
            end += 1;
        }
        let mut body_end = end;
        while body_end > i + 1 && lines[body_end - 1].trim().is_empty() {
            body_end -= 1;
        }
        blocks.push((i, body_end, end, indent, name));
        i = end;
    }
    let spans: Vec<(usize, usize)> = blocks.iter().map(|b| (b.0, b.1)).collect();
    // The `validator.*` functions were removed.
    for (k, line) in lines.iter().enumerate() {
        if spans.iter().any(|(start, end)| k >= *start && k < *end) {
            continue;
        }
        if line.split("//").next().unwrap_or("").contains("validator.") {
            out.todos.push(todo(
                k + 1,
                "the validator.* functions were removed: declare the rules in a `validator Name:` block and check input with `Name.check(input)`; the result is a ValidationResult (`ok`, `value`, `errors`, `firstError`, `errorsFor(field)`)".to_string(),
            ));
        }
    }
    let mut new_lines: Vec<String> = Vec::new();
    let mut origin: Vec<usize> = Vec::new();
    let mut next = 0;
    for (start, body_end, end, indent, name) in &blocks {
        for (k, line) in lines.iter().enumerate().take(*start).skip(next) {
            new_lines.push(line.clone());
            origin.push(k + 1);
        }
        let uses = uses_of(&lines, name, &spans);
        let result = if *indent > 0 {
            Err("a rule set is declared at the top level: move this `validate` block above `functions:`, then run `cln migrate` again".to_string())
        } else if !uses.is_empty() {
            let shown: Vec<String> = uses.iter().map(|k| (k + 1).to_string()).collect();
            Err(format!(
                "the block becomes the class `{}`, and `ValidationResult result = {}.check(input)` replaces its uses (lines {}: `{name}.check input:` / `validator.*` with it); rewrite those uses and the block by hand",
                class_name(name),
                class_name(name),
                shown.join(", ")
            ))
        } else {
            rewrite_block(&lines, *start, *body_end, name)
        };
        match result {
            Ok(block) => {
                out.changes.push(Change {
                    line: start + 1,
                    rule: RULE,
                    before: lines[*start].trim().to_string(),
                    after: block[0].clone(),
                });
                for line in block {
                    new_lines.push(line);
                    origin.push(start + 1);
                }
                for (k, line) in lines.iter().enumerate().take(*end).skip(*body_end) {
                    new_lines.push(line.clone());
                    origin.push(k + 1);
                }
            }
            Err(reason) => {
                out.todos
                    .push(todo(start + 1, format!("`validate {name}:` — {reason}")));
                for (k, line) in lines.iter().enumerate().take(*end).skip(*start) {
                    new_lines.push(line.clone());
                    origin.push(k + 1);
                }
            }
        }
        next = *end;
    }
    for (k, line) in lines.iter().enumerate().skip(next) {
        new_lines.push(line.clone());
        origin.push(k + 1);
    }
    out.source = new_lines.join("\n");
    out.origin = origin;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_a_block_and_lists_its_uses() {
        let source = "validate signup:\n\temail: string required trim match: email\n\tage: integer min: 13 max: 120\n\tname: string length: 1 to 50 oneOf: \"a\", \"b\"\n\n\tmessages:\n\t\tdefault: \"Invalid {x}\"\n\t\temail: \"Bad email\"\n\nstart:\n\tprint(\"ok\")\n";
        let out = rewrite(source, None);
        assert_eq!(
            out.source,
            "validator Signup:\n\tfield email:\n\t\trequired: true\n\t\t\tmessage: \"Bad email\"\n\t\ttrim: true\n\t\ttype: string\n\t\t\tmessage: \"Bad email\"\n\t\tmatch: \"email\"\n\t\t\tmessage: \"Bad email\"\n\tfield age:\n\t\ttype: integer\n\t\t\tmessage: \"Invalid \\{x\\}\"\n\t\tmin: 13\n\t\t\tmessage: \"Invalid \\{x\\}\"\n\t\tmax: 120\n\t\t\tmessage: \"Invalid \\{x\\}\"\n\tfield name:\n\t\ttype: string\n\t\t\tmessage: \"Invalid \\{x\\}\"\n\t\tminLength: 1\n\t\t\tmessage: \"Invalid \\{x\\}\"\n\t\tmaxLength: 50\n\t\t\tmessage: \"Invalid \\{x\\}\"\n\t\tallowedValues: \"a\", \"b\"\n\t\t\tmessage: \"Invalid \\{x\\}\"\n\nstart:\n\tprint(\"ok\")\n"
        );
        assert_eq!(out.changes.len(), 1);
        assert!(out.todos.is_empty());
    }

    #[test]
    fn a_block_with_uses_stays_with_a_to_do() {
        let source = "validate signup:\n\temail: string required\n\nstart:\n\tsignup.check form:\n\t\tok: print(\"ok\")\n\t\terror: print(\"bad\")\n";
        let out = rewrite(source, None);
        assert_eq!(out.source, source);
        assert_eq!(out.todos.len(), 1);
        assert!(out.todos[0].message.contains("lines 5"));
    }

    #[test]
    fn leaves_custom_and_nested_blocks_as_to_dos() {
        let source = "validate code:\n\tpin: string custom: isPin\n\nstart:\n\tvalidate inner:\n\t\ta: string required\n\tprint(1)\n";
        let out = rewrite(source, None);
        assert_eq!(out.source, source);
        assert_eq!(out.todos.len(), 2);
        assert!(out.todos[0].message.contains("custom: isPin"));
        assert!(out.todos[1].message.contains("top level"));
    }
}
