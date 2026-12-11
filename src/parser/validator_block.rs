//! The `validator Name:` block (foundation/docs/libraries/validator.md).
//!
//! The lines inside the block are the validator's own small language, not
//! Clean statements, so the block is read from its source text one line at a
//! time. Every mistake is an error with a `VAL` code; no line is ever
//! dropped.

use crate::ast::{
    MessagePart, SourceLocation, ValidatorBlock, ValidatorField, ValidatorRule, ValidatorValue,
};
use crate::error::CompilerError;

/// The types `type:` accepts.
pub const TYPES: [&str; 6] = ["string", "integer", "number", "boolean", "list", "pairs"];

/// The rules a field line may name, in the order the docs list them.
pub const RULES: [&str; 15] = [
    "required",
    "requiredIf",
    "default",
    "trim",
    "type",
    "allowedValues",
    "match",
    "min",
    "max",
    "minLength",
    "maxLength",
    "sameAs",
    "custom",
    "rules",
    "items",
];

/// Rules that can fail, and so take a `message:` line.
pub const FAILING_RULES: [&str; 11] = [
    "required",
    "requiredIf",
    "type",
    "allowedValues",
    "match",
    "min",
    "max",
    "minLength",
    "maxLength",
    "sameAs",
    "custom",
];

/// The placeholders a message may use (§4.6).
pub const PLACEHOLDERS: [&str; 7] = ["field", "value", "min", "max", "values", "pattern", "other"];

/// The placeholders a rule gives a value to, besides `{field}` and `{value}`.
pub fn rule_placeholders(rule: &str) -> &'static [&'static str] {
    match rule {
        "min" | "minLength" => &["min"],
        "max" | "maxLength" => &["max"],
        "allowedValues" => &["values"],
        "match" => &["pattern"],
        "sameAs" | "requiredIf" => &["other"],
        _ => &[],
    }
}

fn error(
    code: &'static str,
    message: String,
    help: &str,
    location: &SourceLocation,
) -> CompilerError {
    CompilerError::syntax_error_with_code(
        message,
        Some(help.to_string()),
        Some(location.clone()),
        code,
    )
}

/// Whether `text` is a valid name: a letter, then letters and digits.
pub fn is_valid_name(text: &str) -> bool {
    let mut chars = text.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric())
}

/// One line of the block: its tab level, text (comment removed) and place.
struct Line {
    level: usize,
    text: String,
    location: SourceLocation,
}

/// The text of a line without its `//` comment (outside quotes).
fn strip_comment(text: &str) -> &str {
    let bytes = text.as_bytes();
    let mut in_text = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if in_text => i += 1,
            b'"' => in_text = !in_text,
            b'/' if !in_text && bytes.get(i + 1) == Some(&b'/') => return &text[..i],
            _ => {}
        }
        i += 1;
    }
    text
}

/// Read a block's lines. `text` starts with the header line; `first_line`
/// is its line number in the file.
fn lines_of(text: &str, file: &str, first_line: usize, byte_start: usize) -> Vec<Line> {
    let mut out = Vec::new();
    let mut offset = byte_start;
    for (i, raw) in text.split('\n').enumerate() {
        let raw_len = raw.len() + 1;
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        let level = raw.chars().take_while(|c| *c == '\t').count();
        let body = strip_comment(&raw[level..]).trim_end();
        if !body.trim().is_empty() {
            let mut location = SourceLocation::new(first_line + i, level + 1, file);
            location.byte_start = Some(offset + level);
            location.byte_end = Some(offset + level + body.len());
            out.push(Line {
                level,
                text: body.to_string(),
                location,
            });
        }
        offset += raw_len;
    }
    out
}

/// Read the values after a rule's colon: quoted text, numbers, `true` /
/// `false` and names, separated by commas.
fn read_values(
    text: &str,
    location: &SourceLocation,
) -> Result<Vec<ValidatorValue>, CompilerError> {
    let mut values = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let bad = |what: String| {
        error(
            "VAL002",
            what,
            "A rule's value is text in quotes, a number, true, or a name; several values are separated by commas",
            location,
        )
    };
    loop {
        while i < chars.len() && chars[i] == ' ' {
            i += 1;
        }
        if i >= chars.len() {
            if values.is_empty() {
                return Ok(values);
            }
            return Err(bad("a value is missing after the comma".to_string()));
        }
        let c = chars[i];
        if c == '"' {
            let mut raw = String::new();
            i += 1;
            let mut closed = false;
            while i < chars.len() {
                if chars[i] == '\\' && i + 1 < chars.len() {
                    raw.push(chars[i]);
                    raw.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                if chars[i] == '"' {
                    closed = true;
                    i += 1;
                    break;
                }
                raw.push(chars[i]);
                i += 1;
            }
            if !closed {
                return Err(bad("the text has no closing quote".to_string()));
            }
            values.push(ValidatorValue::Text(raw));
        } else if c == '-' || c.is_ascii_digit() {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            if word.contains('.') {
                match word.parse::<f64>() {
                    Ok(n) => values.push(ValidatorValue::Number(n)),
                    Err(_) => return Err(bad(format!("`{word}` is not a number"))),
                }
            } else {
                match word.parse::<i64>() {
                    Ok(n) => values.push(ValidatorValue::Integer(n)),
                    Err(_) => return Err(bad(format!("`{word}` is not a number"))),
                }
            }
        } else if c.is_ascii_alphabetic() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            values.push(match word.as_str() {
                "true" => ValidatorValue::Boolean(true),
                "false" => ValidatorValue::Boolean(false),
                _ => ValidatorValue::Name(word),
            });
        } else {
            return Err(bad(format!("`{}` cannot start a value", c)));
        }
        while i < chars.len() && chars[i] == ' ' {
            i += 1;
        }
        if i >= chars.len() {
            return Ok(values);
        }
        if chars[i] != ',' {
            let rest: String = chars[i..].iter().collect();
            return Err(bad(format!(
                "`{}` follows a value; separate values with commas",
                rest.trim()
            )));
        }
        i += 1;
    }
}

/// Split a message into text and `{placeholder}` parts. `\{` and `\}` are
/// braces; the other escapes are kept for the generated text literal.
fn message_parts(raw: &str, location: &SourceLocation) -> Result<Vec<MessagePart>, CompilerError> {
    let mut parts = Vec::new();
    let mut text = String::new();
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            match chars[i + 1] {
                '{' => text.push('{'),
                '}' => text.push('}'),
                '"' => text.push('"'),
                '\\' => text.push('\\'),
                'n' => text.push('\n'),
                't' => text.push('\t'),
                other => {
                    text.push('\\');
                    text.push(other);
                }
            }
            i += 2;
            continue;
        }
        if c == '{' {
            let close = chars[i..].iter().position(|&c| c == '}').map(|p| p + i);
            let Some(close) = close else {
                return Err(error(
                    "VAL002",
                    "a `{` in the message is not closed".to_string(),
                    "Write a placeholder as {field}, or a brace as \\{",
                    location,
                ));
            };
            let name: String = chars[i + 1..close].iter().collect();
            if !PLACEHOLDERS.contains(&name.as_str()) {
                return Err(error(
                    "VAL002",
                    format!("`{{{name}}}` is not a placeholder of a validator message"),
                    "The placeholders are {field}, {value}, {min}, {max}, {values}, {pattern} and {other}",
                    location,
                ));
            }
            if !text.is_empty() {
                parts.push(MessagePart::Text(std::mem::take(&mut text)));
            }
            parts.push(MessagePart::Placeholder(name));
            i = close + 1;
            continue;
        }
        text.push(c);
        i += 1;
    }
    if !text.is_empty() {
        parts.push(MessagePart::Text(text));
    }
    Ok(parts)
}

/// `word: rest` → (`word`, `rest`), the word made of letters and digits.
fn split_rule(text: &str) -> Option<(&str, &str)> {
    let end = text
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(text.len());
    let (word, rest) = text.split_at(end);
    let rest = rest.trim_start();
    let rest = rest.strip_prefix(':')?;
    if word.is_empty() {
        return None;
    }
    Some((word, rest.trim()))
}

/// Parse a whole block. `text` holds the header line and every line of the
/// block; `first_line` and `byte_start` place the header in `file`.
pub fn parse(
    text: &str,
    file: &str,
    first_line: usize,
    byte_start: usize,
) -> Result<ValidatorBlock, CompilerError> {
    let lines = lines_of(text, file, first_line, byte_start);
    let header = &lines[0];
    let after = header.text.trim_start_matches("validator").trim();
    let name = after.strip_suffix(':').map(str::trim).unwrap_or("");
    if !is_valid_name(name) {
        return Err(error(
            "SYN005",
            "a validator block is written `validator Name:`".to_string(),
            "validator SignupRules:",
            &header.location,
        ));
    }
    let base = header.level;
    let mut block = ValidatorBlock {
        name: name.to_string(),
        extends: None,
        check: None,
        fields: Vec::new(),
        location: header.location.clone(),
    };
    let mut i = 1;
    while i < lines.len() {
        let line = &lines[i];
        if line.level != base + 1 {
            return Err(error(
                "VAL001",
                "this line belongs to no entry of the validator block".to_string(),
                "Block lines (`field name:`, `extends:`, `check:`) are indented one tab; a field's rules two",
                &line.location,
            ));
        }
        let t = line.text.trim();
        if let Some(rest) = t
            .strip_prefix("field")
            .filter(|r| !r.starts_with(|c: char| c.is_ascii_alphanumeric()))
        {
            let rest = rest.trim();
            let Some(written) = rest.strip_suffix(':').map(str::trim) else {
                return Err(error(
                    "VAL005",
                    "a field entry is written `field name:`".to_string(),
                    "field email:",
                    &line.location,
                ));
            };
            let field_name = if let Some(quoted) =
                written.strip_prefix('"').and_then(|w| w.strip_suffix('"'))
            {
                if is_valid_name(quoted) {
                    return Err(error(
                        "VAL002",
                        format!("`\"{quoted}\"` is a valid name: write it without quotes"),
                        "A field name is in quotes only when it is not a valid name: field email:, field \"first-name\":",
                        &line.location,
                    ));
                }
                if quoted.is_empty() {
                    return Err(error(
                        "VAL005",
                        "the field entry has no field name".to_string(),
                        "field email:",
                        &line.location,
                    ));
                }
                quoted.to_string()
            } else if is_valid_name(written) {
                written.to_string()
            } else if written.is_empty() {
                return Err(error(
                    "VAL005",
                    "the field entry has no field name".to_string(),
                    "field email:",
                    &line.location,
                ));
            } else {
                return Err(error(
                    "VAL002",
                    format!("`{written}` is not a valid name: write it in quotes"),
                    "field \"first-name\":",
                    &line.location,
                ));
            };
            if block.fields.iter().any(|f| f.name == field_name) {
                return Err(error(
                    "VAL008",
                    format!(
                        "field {field_name} is named twice in validator {}",
                        block.name
                    ),
                    "Write all of a field's rules under one field entry",
                    &line.location,
                ));
            }
            let field_location = line.location.clone();
            i += 1;
            let (rules, next) = parse_rules(&lines, i, base + 2)?;
            i = next;
            check_field_rules(&field_name, &rules, &field_location)?;
            block.fields.push(ValidatorField {
                name: field_name,
                rules,
                location: field_location,
            });
            continue;
        }
        let Some((word, rest)) = split_rule(t) else {
            return Err(unknown_line(t, &line.location));
        };
        match word {
            "extends" | "check" => {
                let values = read_values(rest, &line.location)?;
                let target = match values.as_slice() {
                    [ValidatorValue::Name(n)] => n.clone(),
                    _ => {
                        return Err(error(
                            "VAL002",
                            format!("`{word}:` takes one name"),
                            if word == "extends" {
                                "extends: UserRules"
                            } else {
                                "check: SignupConsistency"
                            },
                            &line.location,
                        ))
                    }
                };
                if word == "extends" {
                    if block.extends.is_some() {
                        return Err(error(
                            "VAL009",
                            "a validator block extends at most one other".to_string(),
                            "Keep one `extends:` line",
                            &line.location,
                        ));
                    }
                    block.extends = Some((target, line.location.clone()));
                } else {
                    if block.check.is_some() {
                        return Err(error(
                            "VAL002",
                            "a validator block has at most one `check:` line".to_string(),
                            "Put every whole-input rule in one class with the capability CheckInput",
                            &line.location,
                        ));
                    }
                    block.check = Some((target, line.location.clone()));
                }
                if lines.get(i + 1).is_some_and(|l| l.level > base + 1) {
                    return Err(error(
                        "VAL001",
                        format!("`{word}:` has no lines under it"),
                        "Indent rules under a `field name:` entry",
                        &lines[i + 1].location,
                    ));
                }
                i += 1;
            }
            _ if RULES.contains(&word) => {
                return Err(error(
                    "VAL005",
                    format!("the rule `{word}:` is not under a field entry"),
                    "Write the field first: field email:, then its rules one tab deeper",
                    &line.location,
                ))
            }
            _ => return Err(unknown_line(t, &line.location)),
        }
    }
    Ok(block)
}

fn unknown_line(text: &str, location: &SourceLocation) -> CompilerError {
    let word = text
        .split(|c: char| !c.is_ascii_alphanumeric())
        .next()
        .unwrap_or(text);
    error(
        "VAL001",
        format!("`{word}` is not a line of a validator block"),
        "A validator block holds `field name:` entries with one rule per line under them, and `extends:` / `check:` lines",
        location,
    )
}

/// Parse the rule lines at `level` from `lines[start]`; returns the rules
/// and the index of the first line that is not one of them.
fn parse_rules(
    lines: &[Line],
    start: usize,
    level: usize,
) -> Result<(Vec<ValidatorRule>, usize), CompilerError> {
    let mut rules: Vec<ValidatorRule> = Vec::new();
    let mut i = start;
    while i < lines.len() && lines[i].level >= level {
        let line = &lines[i];
        if line.level > level {
            return Err(error(
                "VAL001",
                "this line belongs to no rule".to_string(),
                "A `message:` line is one tab under the rule it explains; element rules are one tab under `items:`",
                &line.location,
            ));
        }
        let t = line.text.trim();
        let Some((word, rest)) = split_rule(t) else {
            return Err(error(
                "VAL001",
                format!("`{t}` is not a rule"),
                "A rule is written `name: value`, one per line, such as `required: true`",
                &line.location,
            ));
        };
        if !RULES.contains(&word) {
            let help = match word {
                "oneOf" => "Write `allowedValues:`".to_string(),
                "length" => "Write `minLength:` and `maxLength:` on two lines".to_string(),
                "message" => "A `message:` line is one tab under the rule it explains".to_string(),
                "messages" => "Write `message:` one tab under each rule it explains".to_string(),
                _ => format!("The rules are {}", RULES.join(", ")),
            };
            return Err(CompilerError::syntax_error_with_code(
                format!("`{word}` is not a validator rule"),
                Some(help),
                Some(line.location.clone()),
                "VAL001",
            ));
        }
        if rules.iter().any(|r| r.name == word) {
            return Err(error(
                "VAL008",
                format!("`{word}:` is written twice for one field"),
                "Keep one line per rule",
                &line.location,
            ));
        }
        let values = read_values(rest, &line.location)?;
        check_rule_values(word, &values, &line.location)?;
        let mut rule = ValidatorRule {
            name: word.to_string(),
            values,
            message: None,
            items: Vec::new(),
            location: line.location.clone(),
        };
        i += 1;
        if word == "items" {
            let (items, next) = parse_rules(lines, i, level + 1)?;
            if items.is_empty() {
                return Err(error(
                    "VAL002",
                    "`items:` has no rules under it".to_string(),
                    "Indent the rules every element must pass one tab under `items:`",
                    &line.location,
                ));
            }
            check_field_rules("items", &items, &line.location)?;
            rule.items = items;
            i = next;
        } else if let Some(sub) = lines.get(i).filter(|l| l.level == level + 1) {
            let st = sub.text.trim();
            let message = split_rule(st).filter(|(w, _)| *w == "message");
            let Some((_, raw)) = message else {
                return Err(error(
                    "VAL001",
                    format!("`{st}` is not a line under a rule"),
                    "Only a `message:` line goes under a rule",
                    &sub.location,
                ));
            };
            if !FAILING_RULES.contains(&word) {
                return Err(error(
                    "VAL001",
                    format!("`{word}:` never fails, so it has no message"),
                    "Put `message:` under a rule that can fail",
                    &sub.location,
                ));
            }
            let raw = match read_values(raw, &sub.location)?.as_slice() {
                [ValidatorValue::Text(text)] => text.clone(),
                _ => {
                    return Err(error(
                        "VAL002",
                        "`message:` takes text in quotes".to_string(),
                        "message: \"{field} must be at least {min}\"",
                        &sub.location,
                    ))
                }
            };
            let parts = message_parts(&raw, &sub.location)?;
            for part in &parts {
                if let MessagePart::Placeholder(name) = part {
                    if name != "field"
                        && name != "value"
                        && !rule_placeholders(word).contains(&name.as_str())
                    {
                        return Err(error(
                            "VAL002",
                            format!("`{word}:` gives no value to `{{{name}}}`"),
                            "Every message may use {field} and {value}; {min}, {max}, {values}, {pattern} and {other} belong to the rules that name them",
                            &sub.location,
                        ));
                    }
                }
            }
            rule.message = Some(parts);
            i += 1;
            if let Some(deeper) = lines.get(i).filter(|l| l.level > level) {
                return Err(error(
                    "VAL001",
                    "a rule has one `message:` line and nothing else under it".to_string(),
                    "Remove this line",
                    &deeper.location,
                ));
            }
        }
        rules.push(rule);
    }
    Ok((rules, i))
}

/// The form of each rule's value.
fn check_rule_values(
    rule: &str,
    values: &[ValidatorValue],
    location: &SourceLocation,
) -> Result<(), CompilerError> {
    use ValidatorValue as V;
    let is_literal = |v: &V| !matches!(v, V::Name(_));
    let wrong = |help: &str| {
        error(
            "VAL002",
            format!("`{rule}:` has a value of the wrong form"),
            help,
            location,
        )
    };
    match rule {
        "required" | "trim" => match values {
            [V::Boolean(true)] => Ok(()),
            [V::Boolean(false)] => Err(error(
                "VAL002",
                format!("`{rule}: false` is what a field is without the line"),
                "Leave the line out",
                location,
            )),
            _ => Err(wrong(&format!("Write `{rule}: true`"))),
        },
        "requiredIf" => match values {
            [V::Text(_), value] if is_literal(value) => Ok(()),
            _ => Err(wrong("requiredIf: \"accountType\", \"business\"")),
        },
        "default" => match values {
            [value] if is_literal(value) => Ok(()),
            _ => Err(wrong("default: \"viewer\"")),
        },
        "type" => match values {
            [V::Name(name)] if TYPES.contains(&name.as_str()) => Ok(()),
            [V::Name(name)] => Err(error(
                "VAL002",
                format!("`{name}` is not a type the validator checks"),
                "type: is string, integer, number, boolean, list or pairs",
                location,
            )),
            _ => Err(wrong("type: integer")),
        },
        "allowedValues" => {
            if !values.is_empty() && values.iter().all(is_literal) {
                Ok(())
            } else {
                Err(wrong("allowedValues: \"admin\", \"editor\", \"viewer\""))
            }
        }
        "match" => match values {
            [V::Text(pattern)] => {
                if crate::stdlib::patterns::PATTERN_NAMES.contains(&pattern.as_str()) {
                    Ok(())
                } else {
                    Err(error(
                        "VAL003",
                        format!("`{pattern}` is not a pattern name"),
                        &format!(
                            "The patterns are {}",
                            crate::stdlib::patterns::PATTERN_NAMES.join(", ")
                        ),
                        location,
                    ))
                }
            }
            [V::Name(pattern)] => Err(error(
                "VAL002",
                "the pattern name is written in quotes".to_string(),
                &format!("match: \"{pattern}\""),
                location,
            )),
            _ => Err(wrong("match: \"email\"")),
        },
        "min" | "max" => match values {
            [V::Integer(_) | V::Number(_)] => Ok(()),
            _ => Err(wrong(&format!("{rule}: 13"))),
        },
        "minLength" | "maxLength" => match values {
            [V::Integer(n)] if *n >= 0 => Ok(()),
            _ => Err(wrong(&format!("{rule}: 8 (a whole number, 0 or more)"))),
        },
        "sameAs" => match values {
            [V::Text(_)] => Ok(()),
            _ => Err(wrong("sameAs: \"password\"")),
        },
        "custom" | "rules" => match values {
            [V::Name(name)] if name.starts_with(|c: char| c.is_ascii_uppercase()) => Ok(()),
            _ => Err(wrong(if rule == "custom" {
                "custom: StrongPassword (a class with the capability Check)"
            } else {
                "rules: AddressRules (a validator block)"
            })),
        },
        "items" => {
            if values.is_empty() {
                Ok(())
            } else {
                Err(wrong(
                    "Write `items:` alone, with the element rules indented under it",
                ))
            }
        }
        _ => Ok(()),
    }
}

/// Rules that cannot both hold (VAL008, F-6, F-10).
fn check_field_rules(
    field: &str,
    rules: &[ValidatorRule],
    location: &SourceLocation,
) -> Result<(), CompilerError> {
    let find = |name: &str| rules.iter().find(|r| r.name == name);
    let ty = find("type").and_then(|r| match r.values.first() {
        Some(ValidatorValue::Name(n)) => Some(n.as_str()),
        _ => None,
    });
    let conflict =
        |at: &SourceLocation, message: String, help: &str| Err(error("VAL008", message, help, at));
    if let (Some(default), Some(_)) = (find("default"), find("required")) {
        return conflict(
            &default.location,
            format!("{field} has `default:` and `required: true`: the default fills it, so it can never be missing"),
            "Keep one of the two lines",
        );
    }
    if let Some(items) = find("items") {
        if ty != Some("list") {
            return conflict(
                &items.location,
                format!("`items:` on {field} needs `type: list`"),
                "Add `type: list` to the field",
            );
        }
    }
    if let Some(nested) = find("rules") {
        if ty != Some("pairs") {
            return conflict(
                &nested.location,
                format!("`rules:` on {field} needs `type: pairs`"),
                "Add `type: pairs` to the field",
            );
        }
    }
    if let Some(ty) = ty {
        for rule in rules {
            let fits = match rule.name.as_str() {
                "min" | "max" => matches!(ty, "integer" | "number"),
                "minLength" | "maxLength" | "match" => ty == "string",
                _ => true,
            };
            if !fits {
                return conflict(
                    &rule.location,
                    format!(
                        "`{}:` never applies to a field of `type: {}`",
                        rule.name, ty
                    ),
                    "min: and max: check numbers; minLength:, maxLength: and match: check text",
                );
            }
        }
    }
    let _ = location;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_ok(text: &str) -> ValidatorBlock {
        parse(text, "t.cln", 1, 0).unwrap()
    }

    fn code_of(text: &str) -> String {
        match parse(text, "t.cln", 1, 0).unwrap_err() {
            CompilerError::Syntax { context } => context.error_code.unwrap_or_default(),
            other => format!("{other}"),
        }
    }

    #[test]
    fn reads_fields_rules_and_messages() {
        let block = parse_ok(
            "validator SignupRules:\n\tcheck: Consistency\n\tfield email:\n\t\trequired: true\n\t\tmatch: \"email\"\n\tfield \"first-name\":\n\t\tmin: 13\n\t\t\tmessage: \"{field} must be at least {min}\"\n\tfield tags:\n\t\ttype: list\n\t\titems:\n\t\t\tmaxLength: 32\n",
        );
        assert_eq!(block.name, "SignupRules");
        assert_eq!(
            block.check.as_ref().map(|c| c.0.as_str()),
            Some("Consistency")
        );
        assert_eq!(block.fields.len(), 3);
        assert_eq!(block.fields[1].name, "first-name");
        assert_eq!(
            block.fields[1].rules[0].message,
            Some(vec![
                MessagePart::Placeholder("field".into()),
                MessagePart::Text(" must be at least ".into()),
                MessagePart::Placeholder("min".into()),
            ])
        );
        assert_eq!(block.fields[2].rules[1].items.len(), 1);
    }

    #[test]
    fn mistakes_have_their_codes() {
        assert_eq!(code_of("validator R:\n\tfield a:\n\t\tfoo: 3\n"), "VAL001");
        assert_eq!(
            code_of("validator R:\n\temail: string required\n"),
            "VAL001"
        );
        assert_eq!(
            code_of("validator R:\n\tfield a:\n\t\trequired: false\n"),
            "VAL002"
        );
        assert_eq!(
            code_of("validator R:\n\tfield a:\n\t\ttype: foo\n"),
            "VAL002"
        );
        assert_eq!(
            code_of("validator R:\n\tfield a:\n\t\tmin: \"x\"\n"),
            "VAL002"
        );
        assert_eq!(
            code_of("validator R:\n\tfield a:\n\t\tmatch: email\n"),
            "VAL002"
        );
        assert_eq!(
            code_of("validator R:\n\tfield \"a\":\n\t\ttrim: true\n"),
            "VAL002"
        );
        assert_eq!(
            code_of("validator R:\n\tfield a:\n\t\tmatch: \"iban\"\n"),
            "VAL003"
        );
        assert_eq!(
            code_of("validator R:\n\tfield:\n\t\ttrim: true\n"),
            "VAL005"
        );
        assert_eq!(
            code_of("validator R:\n\tfield a:\n\t\trequired: true\n\t\tdefault: 1\n"),
            "VAL008"
        );
        assert_eq!(
            code_of("validator R:\n\tfield a:\n\t\titems:\n\t\t\ttrim: true\n"),
            "VAL008"
        );
        assert_eq!(
            code_of("validator R:\n\tfield a:\n\t\trules: A\n"),
            "VAL008"
        );
        assert_eq!(
            code_of("validator R:\n\tfield a:\n\t\ttype: string\n\t\tmin: 1\n"),
            "VAL008"
        );
        assert_eq!(
            code_of("validator R:\n\textends: A\n\textends: B\n"),
            "VAL009"
        );
        assert_eq!(
            code_of("validator R:\n\tfield a:\n\t\trequired: true\n\t\t\tmessage: \"{min}\"\n"),
            "VAL002"
        );
    }
}
