//! Rewrites for the mcp library's removed forms (Phase 5 slice 5.7,
//! foundation/convergence/decisions/04-libraries.md 4.1 and the MCP-*
//! recommendations of gaps/lib-mcp.md).
//!
//! frame.mcp's `mcp "name":` block is expanded by the plugin, so these rules
//! work on the text, one line at a time, outside comments. They run only on
//! a file that uses the mcp library (a `libraries:` line naming `mcp`, the
//! old `plugins:` entry, an `mcp "name":` block, or a file under
//! `app/mcp/`):
//!
//! - `mcpJson(` / `mcpText(` / `mcpError(` → `mcp.json(` / `mcp.text(` /
//!   `mcp.error(` (decision 4.1, MCP-01);
//! - `{{ expr }}` in a prompt's text → `{expr}` (MCP-05);
//! - an `mcp` block without `transport:` gets `transport: stdio`, the old
//!   default (MCP-03);
//! - an `mcp.log` level written outside `trace`, `debug`, `info`, `warn`,
//!   `error` is a to-do (MCP-14): the level text appears in the log line.

use super::engine::{Change, Todo};
use super::server::code_mask;

/// Rule id, as listed in `rules::RULES`.
pub const MCP: &str = "mcp-calls";

/// The result of the mcp rules over one source text.
pub struct Rewrite {
    pub source: String,
    /// Original line of each line of `source`.
    pub origin: Vec<usize>,
    pub changes: Vec<Change>,
    pub todos: Vec<Todo>,
}

/// The five `mcp.log` levels.
const LEVELS: &[&str] = &["trace", "debug", "info", "warn", "error"];

/// Whether the file uses the mcp library.
pub fn uses_mcp(source: &str, path: &str) -> bool {
    let p = path.replace('\\', "/");
    if p.contains("/app/mcp/") || p.starts_with("app/mcp/") {
        return true;
    }
    source.lines().any(|line| {
        let t = line.trim_end();
        if t.starts_with(['\t', ' ']) {
            return t.trim() == "frame.mcp";
        }
        is_mcp_header(t)
            || (t.starts_with("libraries:")
                && t["libraries:".len()..]
                    .split(',')
                    .any(|n| n.trim() == "mcp"))
            || (t.starts_with("plugins:") && t.contains("frame.mcp"))
    })
}

/// `mcp "name":` at the top level.
fn is_mcp_header(line: &str) -> bool {
    let t = line.trim_end();
    !t.starts_with(['\t', ' ']) && t.starts_with("mcp \"") && t.ends_with(':')
}

fn tabs(line: &str) -> usize {
    line.len() - line.trim_start_matches('\t').len()
}

fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// The old response helpers renamed in the code of `line`.
fn rename_helpers(line: &str) -> String {
    let mask = code_mask(line);
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len() + 8);
    let mut i = 0;
    'scan: while i < bytes.len() {
        if mask[i] && (i == 0 || !(is_name_byte(bytes[i - 1]) || bytes[i - 1] == b'.')) {
            for (old, new) in [
                ("mcpJson(", "mcp.json("),
                ("mcpText(", "mcp.text("),
                ("mcpError(", "mcp.error("),
            ] {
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

/// `{{ expr }}` inside the text of `line` → `{expr}`. An escaped `\{{` is
/// text and stays.
fn single_braces(line: &str) -> String {
    let mask = code_mask(line);
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < bytes.len() {
        let in_text = !mask[i] && bytes[i] != b'"';
        if in_text && line[i..].starts_with("{{") && (i == 0 || bytes[i - 1] != b'\\') {
            if let Some(rel) = line[i + 2..].find("}}") {
                let inner = line[i + 2..i + 2 + rel].trim();
                if !inner.is_empty() && !inner.contains(['{', '"']) {
                    out.push('{');
                    out.push_str(inner);
                    out.push('}');
                    i += 2 + rel + 2;
                    continue;
                }
            }
        }
        let ch = line[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// The `mcp.log` levels written as text in the code of `line` that are not
/// one of the five.
fn unknown_levels(line: &str) -> Vec<String> {
    let mask = code_mask(line);
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = line[from..].find("mcp.log(") {
        let at = from + rel;
        from = at + 1;
        if !mask[at] {
            continue;
        }
        let rest = line[at + "mcp.log(".len()..].trim_start();
        if let Some(text) = rest.strip_prefix('"') {
            if let Some(end) = text.find('"') {
                let level = &text[..end];
                if !LEVELS.contains(&level) {
                    out.push(level.to_string());
                }
            }
        }
    }
    out
}

/// Apply the mcp rule to `source` (`only` limits the run to one rule).
pub fn rewrite(source: &str, path: &str, only: Option<&str>) -> Rewrite {
    let lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let mut out = Rewrite {
        source: source.to_string(),
        origin: (1..=lines.len()).collect(),
        changes: Vec::new(),
        todos: Vec::new(),
    };
    if only.is_some_and(|r| r != MCP) || !uses_mcp(source, path) {
        return out;
    }

    let mut kept: Vec<String> = Vec::with_capacity(lines.len() + 1);
    let mut origin: Vec<usize> = Vec::with_capacity(lines.len() + 1);
    // Inside an `mcp` block: its header line, and whether `transport:` was
    // seen among its settings (before the first tool/resource/prompt).
    let mut block: Option<(usize, bool)> = None;
    // Where `transport: stdio` goes in the current block: the index in
    // `kept` after its last setting line, and that line's indent.
    let mut insert_at: Option<(usize, String)> = None;
    let mut settings_done = false;
    let mut in_prompt = false;
    let mut pending: Vec<(usize, String, usize)> = Vec::new();

    let mut finish_block = |block: &mut Option<(usize, bool)>,
                            insert_at: &mut Option<(usize, String)>| {
        if let (Some((header, false)), Some((at, indent))) = (block.take(), insert_at.take()) {
            pending.push((at, format!("{indent}transport: stdio"), header));
        }
        *insert_at = None;
    };

    for (i, line) in lines.iter().enumerate() {
        let at = i + 1;
        let trimmed = line.trim();
        let top = !line.starts_with(['\t', ' ']) && !trimmed.is_empty();
        if top {
            finish_block(&mut block, &mut insert_at);
            in_prompt = false;
            settings_done = false;
            if is_mcp_header(line) {
                block = Some((at, false));
                kept.push(line.clone());
                origin.push(at);
                insert_at = Some((kept.len(), "\t".to_string()));
                continue;
            }
        }
        if let Some((_, seen)) = block.as_mut() {
            if !trimmed.is_empty() && !trimmed.starts_with("//") && tabs(line) == 1 {
                let member = trimmed.starts_with("tool \"")
                    || trimmed.starts_with("resource \"")
                    || trimmed.starts_with("prompt \"");
                if member {
                    settings_done = true;
                    in_prompt = trimmed.starts_with("prompt \"");
                } else if !settings_done {
                    if trimmed.starts_with("transport:") {
                        *seen = true;
                    }
                    let indent: String = line.chars().take_while(|c| *c == '\t').collect();
                    insert_at = Some((kept.len() + 1, indent));
                }
            } else if !settings_done
                && tabs(line) >= 2
                && insert_at.is_some()
                && !trimmed.is_empty()
            {
                // A line nested under a setting (`transport: http:`'s
                // `port:`): the new line goes after it.
                let indent = insert_at.as_ref().unwrap().1.clone();
                insert_at = Some((kept.len() + 1, indent));
            }
        }

        let mut new = line.clone();
        if !trimmed.starts_with("//") {
            new = rename_helpers(&new);
            if block.is_some() && in_prompt {
                new = single_braces(&new);
            }
            for level in unknown_levels(&new) {
                out.todos.push(Todo {
                    line: at,
                    rule: MCP.to_string(),
                    message: format!(
                        "`mcp.log` level \"{level}\" is not one of trace, debug, info, warn, error: pick one (the level is written in the log line)"
                    ),
                });
            }
        }
        if new != *line {
            out.changes.push(Change {
                line: at,
                rule: MCP,
                before: trimmed.to_string(),
                after: new.trim().to_string(),
            });
        }
        kept.push(new);
        origin.push(at);
    }
    finish_block(&mut block, &mut insert_at);
    drop(finish_block);

    // Insert from the last to the first, so earlier indices stay valid.
    pending.sort_by_key(|p| std::cmp::Reverse(p.0));
    for (index, text, header) in pending {
        out.changes.push(Change {
            line: header,
            rule: MCP,
            before: String::new(),
            after: text.trim().to_string(),
        });
        kept.insert(index, text);
        origin.insert(index, header);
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
        rewrite(source, "app/main.cln", None)
    }

    #[test]
    fn response_helpers_carry_the_library_name() {
        let source = "libraries: mcp\n\nmcp \"s\":\n\ttransport: stdio\n\ttool \"a\":\n\t\tdescription: \"d\"\n\t\tif x\n\t\t\treturn mcpError(\"no\", code: \"X\")\n\t\treturn mcpJson([1, 2])\n\tresource \"r://a\":\n\t\tdescription: \"d\"\n\t\treturn mcpText(\"mcpText(\" + y)\n";
        let out = run(source);
        assert_eq!(
            out.source,
            "libraries: mcp\n\nmcp \"s\":\n\ttransport: stdio\n\ttool \"a\":\n\t\tdescription: \"d\"\n\t\tif x\n\t\t\treturn mcp.error(\"no\", code: \"X\")\n\t\treturn mcp.json([1, 2])\n\tresource \"r://a\":\n\t\tdescription: \"d\"\n\t\treturn mcp.text(\"mcpText(\" + y)\n"
        );
        assert_eq!(out.changes.len(), 3);
        assert!(out.todos.is_empty());
    }

    #[test]
    fn prompt_double_braces_become_placeholders() {
        let source = "mcp \"s\":\n\ttransport: stdio\n\tprompt \"p\":\n\t\tdescription: \"d\"\n\t\targs:\n\t\t\tstring topic\n\t\treturn \"About '{{ args.topic }}' and {{args.topic}}, not \\{{ this }}\"\n\ttool \"t\":\n\t\tdescription: \"d\"\n\t\treturn mcpText(\"{{ x }}\")\n";
        let out = run(source);
        assert_eq!(
            out.source,
            "mcp \"s\":\n\ttransport: stdio\n\tprompt \"p\":\n\t\tdescription: \"d\"\n\t\targs:\n\t\t\tstring topic\n\t\treturn \"About '{args.topic}' and {args.topic}, not \\{{ this }}\"\n\ttool \"t\":\n\t\tdescription: \"d\"\n\t\treturn mcp.text(\"{{ x }}\")\n"
        );
    }

    #[test]
    fn a_block_without_transport_gets_the_old_default() {
        let source = "libraries: mcp\n\nmcp \"s\":\n\tversion: \"1.0.0\"\n\tdescription: \"d\"\n\n\ttool \"a\":\n\t\tdescription: \"d\"\n\t\treturn mcp.text(\"x\")\n\nstart:\n\tprint(\"x\")\n";
        let out = run(source);
        assert_eq!(
            out.source,
            "libraries: mcp\n\nmcp \"s\":\n\tversion: \"1.0.0\"\n\tdescription: \"d\"\n\ttransport: stdio\n\n\ttool \"a\":\n\t\tdescription: \"d\"\n\t\treturn mcp.text(\"x\")\n\nstart:\n\tprint(\"x\")\n"
        );
        assert_eq!(
            out.origin,
            vec![1, 2, 3, 4, 5, 3, 6, 7, 8, 9, 10, 11, 12, 13]
        );
        assert_eq!(out.changes.len(), 1);
        assert_eq!(out.changes[0].line, 3);

        // No settings at all: right after the header.
        let out =
            run("mcp \"s\":\n\ttool \"a\":\n\t\tdescription: \"d\"\n\t\treturn mcp.text(\"x\")\n");
        assert_eq!(
            out.source,
            "mcp \"s\":\n\ttransport: stdio\n\ttool \"a\":\n\t\tdescription: \"d\"\n\t\treturn mcp.text(\"x\")\n"
        );
    }

    #[test]
    fn a_block_with_a_transport_is_left_alone() {
        let source = "mcp \"s\":\n\ttransport: http:\n\t\tport: 3001\n\ttool \"a\":\n\t\tdescription: \"d\"\n\t\treturn mcp.text(\"x\")\n";
        let out = run(source);
        assert_eq!(out.source, source);
        assert!(out.changes.is_empty());
    }

    #[test]
    fn unknown_log_levels_are_todos() {
        let source = "mcp \"s\":\n\ttransport: stdio\n\ttool \"a\":\n\t\tdescription: \"d\"\n\t\tmcp.log(\"trace\", \"x\")\n\t\tmcp.log(\"warning\", \"x\")\n\t\tmcp.log(level, \"x\")\n\t\treturn mcp.text(\"x\")\n";
        let out = run(source);
        assert_eq!(out.source, source);
        let lines: Vec<usize> = out.todos.iter().map(|t| t.line).collect();
        assert_eq!(lines, vec![6]);
        assert!(out.todos[0].message.contains("\"warning\""));
    }

    #[test]
    fn files_without_the_library_are_untouched() {
        let source = "functions:\n\tstring mcpJson(string x)\n\t\treturn x\n\nstart:\n\tprint(mcpJson(\"a\"))\n";
        let out = rewrite(source, "main.cln", None);
        assert_eq!(out.source, source);
        // A file in app/mcp/ uses the library without naming it.
        let out = rewrite(
            "mcp \"s\":\n\ttransport: stdio\n\ttool \"a\":\n\t\tdescription: \"d\"\n\t\treturn mcpText(\"x\")\n",
            "app/mcp/tools.cln",
            None,
        );
        assert!(out.source.contains("return mcp.text(\"x\")"));
    }
}
