//! Rewrites for the locale library's removed forms (Phase 5 slice 5.6,
//! foundation/convergence/decisions/04-libraries.md Group 1 and the LOC-*
//! recommendations of gaps/lib-locale.md).
//!
//! frame.locale's functions are plugin names and its `locale:` block is
//! expanded by the plugin, so these rules work on the text, one line at a
//! time, outside strings and comments, in a file that uses the locale
//! library (a `libraries:` line naming `locale`, the old `plugins:` entry,
//! or a `locale:` block):
//!
//! - `i18n.t(` / `i18n.tc(` / `i18n.locale(` / `i18n.setLocale(` /
//!   `i18n.format*(` → `t(` / `tc(` / `locale.current(` / `locale.set(` /
//!   `locale.format*(` (LOC-20);
//! - the params of `t` / `tc` written as JSON text become a pairs literal:
//!   `t(k, "\{\}")` → `t(k)`, `t(k, "{\"name\": \"Ana\"}")` →
//!   `t(k, {name: "Ana"})`, `t(k, json.dataToText({name: n}))` →
//!   `t(k, {name: n})` (LOC-10); other values are checked by the compiler;
//! - `locale.formatNumber(v, tag, options)` → `locale.formatNumber(v,
//!   options, tag)` with the options as pairs; a tag `""` or
//!   `locale.current()` is left out (LOC-14, LOC-17); the same tag rule for
//!   `formatCurrency` and `formatDate`;
//! - a `formatDate` timestamp written as seconds becomes milliseconds
//!   (`1780358400.0` → `1780358400000`); a computed one is a to-do (LOC-16);
//! - in the `locale:` block, `detection = "header"` is deleted (`auto`, the
//!   default, reads `Accept-Language` after `?locale=` and the cookie);
//!   `"cookie"` / `"query"` and a `path` line are to-dos (LOC-07, LOC-11).

use super::engine::{Change, Todo};
use super::server::code_mask;

/// Rule id, as listed in `rules::RULES`.
pub const LOCALE: &str = "locale-calls";

/// The result of the locale rules over one source text.
pub struct Rewrite {
    pub source: String,
    /// Original line of each line of `source`.
    pub origin: Vec<usize>,
    pub changes: Vec<Change>,
    pub todos: Vec<Todo>,
}

/// Whether the file uses the locale library.
pub fn uses_locale(source: &str, path: &str) -> bool {
    let _ = path;
    source.lines().any(|line| {
        let t = line.trim_end();
        if t.starts_with(['\t', ' ']) {
            return t.trim() == "frame.locale";
        }
        t == "locale:"
            || (t.starts_with("libraries:")
                && t["libraries:".len()..]
                    .split(',')
                    .any(|n| n.trim() == "locale"))
            || (t.starts_with("plugins:") && t.contains("frame.locale"))
    })
}

fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn is_name(s: &str) -> bool {
    let mut chars = s.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

const RENAMES: &[(&str, &str)] = &[
    ("i18n.t(", "t("),
    ("i18n.tc(", "tc("),
    ("i18n.locale(", "locale.current("),
    ("i18n.setLocale(", "locale.set("),
    ("i18n.formatNumber(", "locale.formatNumber("),
    ("i18n.formatCurrency(", "locale.formatCurrency("),
    ("i18n.formatDate(", "locale.formatDate("),
];

/// `i18n.*` names renamed in the code of `line`.
fn rename_aliases(line: &str) -> String {
    let mask = code_mask(line);
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    'scan: while i < bytes.len() {
        if mask[i] && (i == 0 || !(is_name_byte(bytes[i - 1]) || bytes[i - 1] == b'.')) {
            for (old, new) in RENAMES {
                if line[i..].starts_with(old) {
                    out.push_str(new);
                    i += old.len();
                    continue 'scan;
                }
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// The index of the `)` closing the call whose `(` is at `open`, and the
/// arguments as written, split at top-level commas.
fn call_arguments(line: &str, open: usize) -> Option<(usize, Vec<String>)> {
    let bytes = line.as_bytes();
    let mut depth = 0usize;
    let mut in_str = false;
    let mut start = open + 1;
    let mut args = Vec::new();
    let mut i = open + 1;
    while i < bytes.len() {
        let c = bytes[i];
        if in_str {
            if c == b'\\' {
                i += 2;
                continue;
            }
            if c == b'"' {
                in_str = false;
            }
        } else {
            match c {
                b'"' => in_str = true,
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    if depth == 0 {
                        if c != b')' {
                            return None;
                        }
                        let last = line[start..i].trim();
                        if !last.is_empty() || !args.is_empty() {
                            args.push(line[start..i].trim().to_string());
                        }
                        return Some((i, args));
                    }
                    depth -= 1;
                }
                b',' if depth == 0 => {
                    args.push(line[start..i].trim().to_string());
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

/// The content of a Clean string literal that is the whole `arg`, unescaped.
fn string_literal(arg: &str) -> Option<String> {
    let inner = arg.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            '"' => return None,
            other => out.push(other),
        }
    }
    Some(out)
}

/// `text` as a Clean string literal.
fn clean_string(text: &str) -> String {
    let mut out = String::from("\"");
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '{' => out.push_str("\\{"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

fn pairs_key(key: &str) -> String {
    if is_name(key) {
        key.to_string()
    } else {
        clean_string(key)
    }
}

/// What becomes of a params / options argument written as JSON text.
enum Pairs {
    /// An empty object: the argument is left out.
    Empty,
    /// The pairs literal to write.
    Literal(String),
    /// Not JSON text: left as it is (the compiler checks its type).
    Keep,
}

/// A JSON object written as a string literal, or `json.dataToText({...})`,
/// as a pairs literal. With `text_values` every value becomes text (t / tc
/// params are `pairs<string, string>`).
fn json_to_pairs(arg: &str, text_values: bool) -> Pairs {
    let arg = arg.trim();
    if let Some(inner) = arg
        .strip_prefix("json.dataToText(")
        .and_then(|r| r.strip_suffix(')'))
        .map(str::trim)
    {
        if inner.starts_with('{') && inner.ends_with('}') {
            if inner[1..inner.len() - 1].trim().is_empty() {
                return Pairs::Empty;
            }
            return Pairs::Literal(inner.to_string());
        }
        return Pairs::Keep;
    }
    let Some(text) = string_literal(arg) else {
        return Pairs::Keep;
    };
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&text)
    else {
        return Pairs::Keep;
    };
    if map.is_empty() {
        return Pairs::Empty;
    }
    let mut entries = Vec::new();
    for (key, value) in map {
        let written = match value {
            serde_json::Value::String(s) => clean_string(&s),
            serde_json::Value::Number(n) if text_values => clean_string(&n.to_string()),
            serde_json::Value::Number(n) => n.to_string(),
            serde_json::Value::Bool(b) if text_values => clean_string(&b.to_string()),
            serde_json::Value::Bool(b) => b.to_string(),
            _ => return Pairs::Keep,
        };
        entries.push(format!("{}: {}", pairs_key(&key), written));
    }
    Pairs::Literal(format!("{{{}}}", entries.join(", ")))
}

/// A tag argument that means "the active locale" in the old form.
fn is_active_tag(arg: &str) -> bool {
    let a = arg.trim();
    a == "\"\"" || a == "locale.current()"
}

/// The new arguments of one call, or `None` to leave it; `Err` is a to-do.
fn new_arguments(name: &str, args: &[String]) -> Result<Option<Vec<String>>, String> {
    match (name, args.len()) {
        ("t", 2) | ("tc", 3) => {
            let last = args.len() - 1;
            match json_to_pairs(&args[last], true) {
                Pairs::Empty => Ok(Some(args[..last].to_vec())),
                Pairs::Literal(p) => {
                    let mut out = args[..last].to_vec();
                    out.push(p);
                    Ok(Some(out))
                }
                Pairs::Keep => Ok(None),
            }
        }
        ("locale.formatNumber", 3) => {
            // Old order: value, tag, options. The new form has the options
            // second (a pairs literal or a name) and the tag last.
            let old_form = string_literal(&args[1]).is_some()
                || is_active_tag(&args[1])
                || string_literal(&args[2]).is_some_and(|t| t.trim_start().starts_with('{'));
            if !old_form {
                return Ok(None);
            }
            let options = match json_to_pairs(&args[2], false) {
                Pairs::Empty => None,
                Pairs::Literal(p) => Some(p),
                Pairs::Keep => {
                    return Err(
                        "`locale.formatNumber(value, tag, options)` is now `locale.formatNumber(value, options, tag)` with the options as pairs (`{style: \"percent\"}`): rewrite this call (decisions LOC-14, LOC-17)"
                            .to_string(),
                    )
                }
            };
            let mut out = vec![args[0].clone()];
            if is_active_tag(&args[1]) {
                if let Some(o) = options {
                    out.push(o);
                }
            } else {
                out.push(options.unwrap_or_else(|| "{}".to_string()));
                out.push(args[1].clone());
            }
            Ok(Some(out))
        }
        ("locale.formatCurrency", 3) if is_active_tag(&args[2]) => Ok(Some(args[..2].to_vec())),
        ("locale.formatDate", 3) => {
            let seconds_literal = args[0].trim().parse::<f64>().ok().filter(|_| {
                let t = args[0].trim();
                t.contains('.') || t.parse::<i64>().is_ok_and(|n| n.abs() < 100_000_000_000)
            });
            let mut out = args.to_vec();
            let mut changed = false;
            if let Some(seconds) = seconds_literal {
                out[0] = format!("{}", (seconds * 1000.0).round() as i64);
                changed = true;
            } else if is_active_tag(&args[2]) {
                return Err(
                    "`locale.formatDate` takes integer Unix milliseconds now: pass `(seconds * 1000.0).toInteger()` or a millisecond value, and leave out the `\"\"` tag (decisions LOC-16, LOC-17)"
                        .to_string(),
                );
            }
            if is_active_tag(&args[2]) {
                out.truncate(2);
                changed = true;
            }
            Ok(changed.then_some(out))
        }
        _ => Ok(None),
    }
}

const CALLS: &[&str] = &[
    "locale.formatNumber(",
    "locale.formatCurrency(",
    "locale.formatDate(",
    "tc(",
    "t(",
];

/// The calls of `line` rewritten; the to-dos found on the way.
fn rewrite_calls(line: &str) -> (String, Vec<String>) {
    let mut current = line.to_string();
    let mut todos = Vec::new();
    let mut from = 0;
    loop {
        let mask = code_mask(&current);
        let bytes = current.as_bytes();
        let mut found: Option<(usize, &str)> = None;
        let mut i = from;
        while i < bytes.len() && found.is_none() {
            if mask[i] && (i == 0 || !(is_name_byte(bytes[i - 1]) || bytes[i - 1] == b'.')) {
                for call in CALLS {
                    if current[i..].starts_with(call) {
                        found = Some((i, call));
                        break;
                    }
                }
            }
            i += 1;
        }
        let Some((at, call)) = found else { break };
        let open = at + call.len() - 1;
        let Some((close, args)) = call_arguments(&current, open) else {
            from = at + 1;
            continue;
        };
        let name = &call[..call.len() - 1];
        match new_arguments(name, &args) {
            Ok(Some(new_args)) => {
                let replacement = format!("{}({})", name, new_args.join(", "));
                current = format!("{}{}{}", &current[..at], replacement, &current[close + 1..]);
                from = at + name.len() + 1;
            }
            Ok(None) => from = open + 1,
            Err(message) => {
                todos.push(message);
                from = open + 1;
            }
        }
    }
    (current, todos)
}

/// Whether a folder `app/i18n` exists next to the file or above it.
fn old_folder_exists(path: &str) -> bool {
    let mut dir = std::path::Path::new(path).parent();
    while let Some(d) = dir {
        if d.join("app").join("i18n").is_dir() {
            return true;
        }
        dir = d.parent();
    }
    false
}

/// Apply the locale rule to `source` (`only` limits the run to one rule).
pub fn rewrite(source: &str, path: &str, only: Option<&str>) -> Rewrite {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut out = Rewrite {
        source: source.to_string(),
        origin: (1..=lines.len()).collect(),
        changes: Vec::new(),
        todos: Vec::new(),
    };
    if only.is_some_and(|r| r != LOCALE) || !uses_locale(source, path) {
        return out;
    }
    let mut kept: Vec<String> = Vec::with_capacity(lines.len());
    let mut origin: Vec<usize> = Vec::with_capacity(lines.len());
    let mut in_block = false;
    let mut has_path = false;
    let mut block_line = 0;
    for (i, line) in lines.iter().enumerate() {
        let at = i + 1;
        let trimmed = line.trim();
        let top = !line.starts_with(['\t', ' ']) && !trimmed.is_empty();
        if top {
            in_block = trimmed == "locale:";
            if in_block {
                block_line = at;
            }
        } else if in_block && !trimmed.is_empty() && !trimmed.starts_with("//") {
            let setting = trimmed.split('=').next().unwrap_or("").trim();
            let value = trimmed
                .split_once('=')
                .map(|(_, v)| v.trim().trim_matches('"'))
                .unwrap_or("");
            if setting == "detection" && value == "header" {
                out.changes.push(Change {
                    line: at,
                    rule: LOCALE,
                    before: trimmed.to_string(),
                    after: String::new(),
                });
                continue;
            }
            if setting == "detection" && (value == "cookie" || value == "query") {
                out.todos.push(Todo {
                    line: at,
                    rule: LOCALE.to_string(),
                    message: format!(
                        "`detection = \"{value}\"` was replaced: \"auto\" reads ?locale=, then the cl_locale cookie, then Accept-Language, each checked against the loaded locales; \"manual\" reads none (decision LOC-11)"
                    ),
                });
            }
            if setting == "path" {
                has_path = true;
                out.todos.push(Todo {
                    line: at,
                    rule: LOCALE.to_string(),
                    message: "the translation files live in app/locale/<tag>.json, each with \"schema_version\": 1 and only text values: move them there and delete this line (decisions LOC-04, LOC-07)".to_string(),
                });
            }
        }
        let mut new = line.to_string();
        if !trimmed.starts_with("//") {
            new = rename_aliases(&new);
            let (rewritten, todos) = rewrite_calls(&new);
            new = rewritten;
            for message in todos {
                out.todos.push(Todo {
                    line: at,
                    rule: LOCALE.to_string(),
                    message,
                });
            }
        }
        if new != *line {
            out.changes.push(Change {
                line: at,
                rule: LOCALE,
                before: trimmed.to_string(),
                after: new.trim().to_string(),
            });
        }
        kept.push(new);
        origin.push(at);
    }
    if block_line > 0 && !has_path && old_folder_exists(path) {
        out.todos.push(Todo {
            line: block_line,
            rule: LOCALE.to_string(),
            message: "the translation files live in app/locale/<tag>.json now, each with \"schema_version\": 1 and only text values: move the files of app/i18n there (decisions LOC-04, LOC-07)".to_string(),
        });
    }
    out.changes.sort_by_key(|c| c.line);
    out.source = kept.join("\n");
    out.origin = origin;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(source: &str) -> Rewrite {
        rewrite(source, "/nonexistent/app/main.cln", None)
    }

    #[test]
    fn params_written_as_json_text_become_pairs() {
        let source = "libraries: server, locale\n\nstart:\n\tstring a = t(\"common.save\", \"\\{\\}\")\n\tstring b = t(\"users.greeting\", \"{\\\"name\\\": \\\"Ana\\\", \\\"n\\\": 3}\")\n\tstring c = tc(\"users.count\", n, \"{}\")\n\tstring d = i18n.t(\"x\", json.dataToText({name: userName}))\n\tstring e = t(\"y\", params)\n\tstring f = t(\"z\", {name: \"kept\"})\n";
        let out = run(source);
        assert_eq!(
            out.source,
            "libraries: server, locale\n\nstart:\n\tstring a = t(\"common.save\")\n\tstring b = t(\"users.greeting\", {name: \"Ana\", n: \"3\"})\n\tstring c = tc(\"users.count\", n)\n\tstring d = t(\"x\", {name: userName})\n\tstring e = t(\"y\", params)\n\tstring f = t(\"z\", {name: \"kept\"})\n"
        );
        assert!(out.todos.is_empty());
        assert_eq!(out.changes.len(), 4);
    }

    #[test]
    fn formatting_takes_options_as_pairs_and_the_tag_last() {
        let source = "libraries: locale\n\nstart:\n\tstring a = locale.formatNumber(x, \"\", \"\\{\\}\")\n\tstring b = locale.formatNumber(0.5, \"en-US\", \"{\\\"style\\\": \\\"percent\\\", \\\"maximumFractionDigits\\\": 1}\")\n\tstring c = locale.formatNumber(x, locale.current(), \"{\\\"useGrouping\\\": false}\")\n\tstring d = locale.formatCurrency(9.5, \"EUR\", locale.current())\n\tstring e = locale.formatDate(1780358400.0, \"long\", \"\")\n\tstring f = locale.formatDate(ts, \"long\", \"\")\n\tstring g = locale.formatNumber(x, {style: \"percent\"}, \"fr\")\n";
        let out = run(source);
        assert_eq!(
            out.source,
            "libraries: locale\n\nstart:\n\tstring a = locale.formatNumber(x)\n\tstring b = locale.formatNumber(0.5, {style: \"percent\", maximumFractionDigits: 1}, \"en-US\")\n\tstring c = locale.formatNumber(x, {useGrouping: false})\n\tstring d = locale.formatCurrency(9.5, \"EUR\")\n\tstring e = locale.formatDate(1780358400000, \"long\")\n\tstring f = locale.formatDate(ts, \"long\", \"\")\n\tstring g = locale.formatNumber(x, {style: \"percent\"}, \"fr\")\n"
        );
        let lines: Vec<usize> = out.todos.iter().map(|t| t.line).collect();
        assert_eq!(lines, vec![9]);
    }

    #[test]
    fn the_locale_block_settings() {
        let source = "libraries: locale\n\nlocale:\n\tdefault = \"en\"\n\tdetection = \"header\"\n\tpath = \"app/i18n\"\n\nlocale2:\n";
        let out = run(source);
        assert_eq!(
            out.source,
            "libraries: locale\n\nlocale:\n\tdefault = \"en\"\n\tpath = \"app/i18n\"\n\nlocale2:\n"
        );
        assert_eq!(out.origin, vec![1, 2, 3, 4, 6, 7, 8, 9]);
        let lines: Vec<usize> = out.todos.iter().map(|t| t.line).collect();
        assert_eq!(lines, vec![6]);
        let cookie = run("locale:\n\tdetection = \"cookie\"\n");
        assert_eq!(cookie.todos.len(), 1);
        assert!(cookie.todos[0].message.contains("auto"));
    }

    #[test]
    fn other_aliases_are_renamed_and_strings_left_alone() {
        let out = run("libraries: locale\n\nstart:\n\tstring a = i18n.locale()\n\ti18n.setLocale(\"fr\")\n\tprint(\"i18n.t(x)\")\n");
        assert_eq!(
            out.source,
            "libraries: locale\n\nstart:\n\tstring a = locale.current()\n\tlocale.set(\"fr\")\n\tprint(\"i18n.t(x)\")\n"
        );
    }

    #[test]
    fn files_without_the_library_are_untouched() {
        let source = "start:\n\tstring a = t(\"k\", \"\\{\\}\")\n";
        assert_eq!(rewrite(source, "main.cln", None).source, source);
    }
}
