//! Rewrites of the removed raw-SQL functions of the data library
//! (data.md §3.6 / §3.7, DAT-26, DAT-27, DAT-36) where the rewritten
//! program does what the old one did:
//!
//! - `db.begin()` … `db.commit()` written as statements on one level, with
//!   no `return`, `break`, `continue` or `db.rollback()` between them and
//!   no variable declared between them that is used after the commit → a
//!   `transaction:` block holding the lines between;
//! - `db.execute(sql, params)` whose result is not used (a statement, or a
//!   variable that is never read) → a `db.execute:` block;
//! - `db.execute(...)` whose result is used, when the SQL text fixes the
//!   affected row count — a `CREATE` / `ALTER` / `DROP` (0) or an
//!   `INSERT … VALUES (…)` of one row with no conflict clause (1) → the
//!   block, then the count;
//! - `string v = db.query(sql, params)` whose every use is the row count
//!   `json.get(v, "data.count")` or a read of a row that exists →
//!   `list<pairs<string, any>> v = db.query:`, `v.length()` and the reads
//!   of `super::row_reads`;
//! - a function that returns the JSON text of one query, when every call
//!   of it in the program is read that way (`super::row_reads`) → it
//!   returns the rows, and its callers read them.
//!
//! The params may be `"[]"`, `json.dataToText([...])`, or
//! `json.dataToText(p)` where `p` is a list declared empty just above and
//! filled by `p.add(...)` lines and used nowhere else: those lines go and
//! their values become the `params:` list (each value is bound on its own,
//! as each element of the old list was).
//!
//! A failure now raises (data.md §3.7, §4.2) where the old function gave
//! -1 or an error envelope; that is the documented behavior of the blocks
//! and not something a rewrite can keep.
//!
//! Everything else stays for the to-dos of `data::rewrite`: a query whose
//! JSON text is passed on or read where the rule cannot show the row
//! exists or how to write the value (the rows carry typed values now, the
//! old text gave every value as text), an `UPDATE` /
//! `DELETE` whose affected count is used, params built any other way, and
//! `db.paginate` / `db.cursorPage`.

use super::super::engine::{Change, Todo};
use super::super::server::code_mask;
use super::row_reads::{self, RowInfo};
use super::{contains_word, tabs, DATA};

/// How a removed call sits on its line.
#[derive(Debug, Clone, PartialEq)]
enum Form {
    /// The call is the whole statement.
    Statement,
    /// `return <call>`.
    Return,
    /// `<type> <name> = <call>`.
    Decl { ty: String, name: String },
}

/// The removed call `func(...)` that makes up the code of `line`: its form
/// and the text between its parentheses.
fn call_on_line(line: &str, func: &str) -> Option<(Form, String)> {
    let code_end = super::super::server::comment_start(line).unwrap_or(line.len());
    let t = line[..code_end].trim();
    let (form, call) = if let Some(rest) = t.strip_prefix("return ") {
        (Form::Return, rest.trim())
    } else if t.starts_with(func) {
        (Form::Statement, t)
    } else {
        let (left, right) = t.split_once(" = ")?;
        let mut words = left.split_whitespace();
        let ty = words.next()?;
        let name = words.next()?;
        if words.next().is_some()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || !ty.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return None;
        }
        (
            Form::Decl {
                ty: ty.to_string(),
                name: name.to_string(),
            },
            right.trim(),
        )
    };
    let inner = call.strip_prefix(func)?.strip_prefix('(')?;
    // The parenthesis opened after `func` closes at the end of the line.
    let mask = code_mask(inner);
    let mut depth = 1;
    for (i, c) in inner.bytes().enumerate() {
        if !mask[i] {
            continue;
        }
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth == 0 {
                    return (i == inner.len() - 1).then(|| (form, inner[..i].to_string()));
                }
            }
            _ => {}
        }
    }
    None
}

/// The arguments of a call, split at the commas outside strings and
/// brackets.
fn split_args(inner: &str) -> Vec<String> {
    let mask = code_mask(inner);
    let mut out = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (i, c) in inner.bytes().enumerate() {
        if !mask[i] {
            continue;
        }
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b',' if depth == 0 => {
                out.push(inner[start..i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
    }
    let last = inner[start..].trim();
    if !last.is_empty() || !out.is_empty() {
        out.push(last.to_string());
    }
    out
}

/// The text of a single string literal (`"..."`, nothing else), escapes
/// kept.
fn string_literal(text: &str) -> Option<&str> {
    let inner = text.strip_prefix('"')?.strip_suffix('"')?;
    let mask = code_mask(text);
    // Only the closing quote ends the literal.
    (mask[1..text.len() - 1].iter().all(|m| !m)).then_some(inner)
}

/// Whether an expression has no call in its code (a literal, a name, `+`).
fn has_no_call(text: &str) -> bool {
    let mask = code_mask(text);
    !text.bytes().enumerate().any(|(i, c)| mask[i] && c == b'(')
}

/// The end (exclusive) of the scope of a statement at line `at` with
/// indent `ind`: the first later non-blank line with a smaller indent.
fn scope_end(lines: &[(String, usize)], at: usize, ind: usize) -> usize {
    lines[at + 1..]
        .iter()
        .position(|(l, _)| !l.trim().is_empty() && tabs(l) < ind)
        .map_or(lines.len(), |p| at + 1 + p)
}

/// The `params:` list for the params argument of the call on line `at`,
/// and the lines (indexes) that built it and go away. `None` when the
/// params are built some other way.
fn resolve_params(
    lines: &[(String, usize)],
    at: usize,
    arg: Option<&str>,
) -> Option<(Option<String>, Vec<usize>)> {
    let arg = match arg {
        None => return Some((None, Vec::new())),
        Some(a) => a,
    };
    if arg == "\"[]\"" || arg == "\"\"" {
        return Some((None, Vec::new()));
    }
    let inner = arg
        .strip_prefix("json.dataToText(")
        .and_then(|r| r.strip_suffix(')'))?
        .trim();
    if inner.starts_with('[') && inner.ends_with(']') {
        if split_args(&inner[1..inner.len() - 1])
            .iter()
            .any(|a| a.is_empty())
        {
            return None;
        }
        let list = if inner == "[]" {
            None
        } else {
            Some(inner.to_string())
        };
        return Some((list, Vec::new()));
    }
    // A list filled just above: `list<T> p = []`, then `p.add(x)` lines.
    let name = inner;
    if !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return None;
    }
    let ind = tabs(&lines[at].0);
    let mut values = Vec::new();
    let mut used = vec![at];
    let mut k = at;
    let decl = loop {
        if k == 0 {
            return None;
        }
        k -= 1;
        let line = &lines[k].0;
        if tabs(line) != ind {
            return None;
        }
        let t = line.trim();
        if let Some(value) = t
            .strip_prefix(&format!("{name}.add("))
            .and_then(|r| r.strip_suffix(')'))
        {
            let value = value.trim();
            let args = split_args(value);
            if args.len() != 1 || args[0].is_empty() || contains_word(value, name) {
                return None;
            }
            values.push(value.to_string());
            used.push(k);
            continue;
        }
        let (left, right) = t.split_once(" = ")?;
        let mut words = left.split_whitespace();
        let ty = words.next()?;
        if !ty.starts_with("list<") || words.next() != Some(name) || right.trim() != "[]" {
            return None;
        }
        break k;
    };
    used.push(decl);
    // The list is used nowhere else in its scope, and once on the call line.
    let end = scope_end(lines, decl, ind);
    for (i, (line, _)) in lines.iter().enumerate().take(end).skip(decl) {
        if !used.contains(&i) && contains_word(line, name) {
            return None;
        }
    }
    let call = &lines[at].0;
    if call.matches(name).count() != 1 {
        return None;
    }
    values.reverse();
    let list = if values.is_empty() {
        None
    } else {
        Some(format!("[{}]", values.join(", ")))
    };
    Some((list, used.into_iter().filter(|&i| i != at).collect()))
}

/// The affected row count an `execute` of this SQL always gives when it
/// succeeds: 0 for `CREATE` / `ALTER` / `DROP`, 1 for an `INSERT … VALUES`
/// of one row with no conflict clause; `None` otherwise.
fn fixed_count(sql: &str) -> Option<i64> {
    let text = string_literal(sql)?;
    let upper = text.to_ascii_uppercase();
    let words: Vec<&str> = upper.split_whitespace().collect();
    match *words.first()? {
        "CREATE" | "ALTER" | "DROP" => Some(0),
        "INSERT" => {
            if words.get(1) != Some(&"INTO")
                || ["SELECT", "IGNORE", "CONFLICT", "DUPLICATE", "REPLACE"]
                    .iter()
                    .any(|w| upper.contains(w))
            {
                return None;
            }
            let values = upper.find("VALUES")?;
            // Count the top-level parenthesised rows after VALUES.
            // (parentheses inside SQL '...' strings do not count).
            let rest = &text[values + "VALUES".len()..];
            let mut depth = 0;
            let mut rows = 0;
            let mut quoted = false;
            for c in rest.bytes() {
                if c == b'\'' {
                    quoted = !quoted;
                }
                if quoted {
                    continue;
                }
                match c {
                    b'(' => {
                        if depth == 0 {
                            rows += 1;
                        }
                        depth += 1;
                    }
                    b')' => depth -= 1,
                    _ => {}
                }
            }
            (rows == 1).then_some(1)
        }
        _ => None,
    }
}

/// The `db.execute:` / `db.query:` block lines for a call.
fn block(head: &str, indent: &str, sql: &str, params: &Option<String>) -> Vec<String> {
    let mut out = vec![format!("{indent}{head}"), format!("{indent}\tsql: {sql}")];
    if let Some(p) = params {
        out.push(format!("{indent}\tparams: {p}"));
    }
    out
}

/// `db.begin()` … `db.commit()` → `transaction:`.
fn rewrite_transactions(
    lines: Vec<(String, usize)>,
    changes: &mut Vec<Change>,
) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let (line, origin) = &lines[i];
        if line.trim() != "db.begin()" {
            out.push((line.clone(), *origin));
            i += 1;
            continue;
        }
        let ind = tabs(line);
        let mut commit = None;
        let mut ok = true;
        for (k, (l, _)) in lines.iter().enumerate().skip(i + 1) {
            let t = l.trim();
            if t.is_empty() {
                continue;
            }
            if tabs(l) < ind {
                ok = false;
                break;
            }
            if tabs(l) == ind && t == "db.commit()" {
                commit = Some(k);
                break;
            }
            let first = t.split_whitespace().next().unwrap_or("");
            if matches!(first, "return" | "break" | "continue")
                || ["db.begin(", "db.commit(", "db.rollback("]
                    .iter()
                    .any(|p| super::code_contains(l, p))
            {
                ok = false;
                break;
            }
        }
        let Some(commit) = commit.filter(|_| ok) else {
            out.push((line.clone(), *origin));
            i += 1;
            continue;
        };
        // A variable declared between begin and commit lives in the block
        // now: it must not be used after it.
        let end = scope_end(&lines, i, ind);
        let declared: Vec<String> = lines[i + 1..commit]
            .iter()
            .filter(|(l, _)| tabs(l) == ind)
            .filter_map(|(l, _)| {
                let (left, _) = l.trim().split_once(" = ")?;
                let mut w = left.split_whitespace();
                let _ty = w.next()?;
                let name = w.next()?;
                w.next().is_none().then(|| name.to_string())
            })
            .collect();
        if declared.iter().any(|n| {
            lines[commit + 1..end]
                .iter()
                .any(|(l, _)| contains_word(l, n))
        }) {
            out.push((line.clone(), *origin));
            i += 1;
            continue;
        }
        let indent = "\t".repeat(ind);
        changes.push(Change {
            line: *origin,
            rule: DATA,
            before: "db.begin() … db.commit()".to_string(),
            after: "transaction: (the lines between, one level deeper)".to_string(),
        });
        out.push((format!("{indent}transaction:"), *origin));
        for (l, o) in &lines[i + 1..commit] {
            if l.trim().is_empty() {
                out.push((l.clone(), *o));
            } else {
                out.push((format!("\t{l}"), *o));
            }
        }
        i = commit + 1;
    }
    out
}

/// The rewrites of this module over the lines of a file.
pub(super) fn rewrite(
    lines: Vec<(String, usize)>,
    info: &RowInfo,
) -> (Vec<(String, usize)>, Vec<Change>) {
    let mut changes = Vec::new();
    let lines = rewrite_transactions(lines, &mut changes);
    // Lines replaced (index → new lines) and lines removed.
    let mut replace: Vec<Option<Vec<String>>> = vec![None; lines.len()];
    let mut remove = vec![false; lines.len()];
    // Lines that change in place (the reads of a query's rows).
    let mut edits: Vec<Option<Vec<String>>> = vec![None; lines.len()];
    for at in 0..lines.len() {
        let (line, origin) = &lines[at];
        let is_execute = super::code_contains(line, "db.execute(");
        let is_query = super::code_contains(line, "db.query(");
        if !is_execute && !is_query || remove[at] || replace[at].is_some() {
            continue;
        }
        let func = if is_execute { "db.execute" } else { "db.query" };
        let Some((form, inner)) = call_on_line(line, func) else {
            continue;
        };
        let args = split_args(&inner);
        if args.is_empty() || args.len() > 2 || args.iter().any(|a| a.is_empty()) {
            continue;
        }
        let sql = args[0].clone();
        if !has_no_call(&sql) {
            continue;
        }
        let Some((params, built_by)) = resolve_params(&lines, at, args.get(1).map(|s| s.as_str()))
        else {
            continue;
        };
        if built_by.iter().any(|&k| remove[k] || replace[k].is_some()) {
            continue;
        }
        let ind = tabs(line);
        let indent = "\t".repeat(ind);
        let new_lines: Vec<String> = if is_execute {
            let unread = match &form {
                Form::Statement => true,
                Form::Decl { name, .. } => {
                    let end = scope_end(&lines, at, ind);
                    !lines[at + 1..end]
                        .iter()
                        .any(|(l, _)| contains_word(l, name))
                }
                Form::Return => false,
            };
            let mut b = block("db.execute:", &indent, &sql, &params);
            if !unread {
                let Some(count) = fixed_count(&sql) else {
                    continue;
                };
                match &form {
                    Form::Return => b.push(format!("{indent}return {count}")),
                    Form::Decl { ty, name } => b.push(format!("{indent}{ty} {name} = {count}")),
                    Form::Statement => {}
                }
            }
            b
        } else {
            // A query: `string v = db.query(...)` read for its count and
            // rows (`row_reads`).
            let Form::Decl { ty, name } = &form else {
                continue;
            };
            if ty != "string" {
                continue;
            }
            let Some(reads) = row_reads::rewrite_reads(&lines, at, name, &sql, &info.schema) else {
                continue;
            };
            if reads.is_empty() || reads.iter().any(|(k, _)| edits[*k].is_some() || remove[*k]) {
                continue;
            }
            for (k, edited) in reads {
                changes.push(Change {
                    line: lines[k].1,
                    rule: DATA,
                    before: lines[k].0.trim().to_string(),
                    after: edited
                        .iter()
                        .map(|l| l.trim())
                        .collect::<Vec<_>>()
                        .join(" ⏎ "),
                });
                edits[k] = Some(edited);
            }
            block(
                &format!("list<pairs<string, any>> {name} = db.query:"),
                &indent,
                &sql,
                &params,
            )
        };
        changes.push(Change {
            line: *origin,
            rule: DATA,
            before: line.trim().to_string(),
            after: new_lines
                .iter()
                .map(|l| l.trim())
                .collect::<Vec<_>>()
                .join(" ⏎ "),
        });
        for k in built_by {
            remove[k] = true;
            changes.push(Change {
                line: lines[k].1,
                rule: DATA,
                before: lines[k].0.trim().to_string(),
                after: "(removed: the value is in the params: list)".to_string(),
            });
        }
        replace[at] = Some(new_lines);
    }
    let mut out = Vec::new();
    for (k, (line, origin)) in lines.into_iter().enumerate() {
        if remove[k] {
            continue;
        }
        if let Some(new_lines) = replace[k].take() {
            for (n, l) in new_lines.into_iter().enumerate() {
                out.push((l, if n == 0 { origin } else { 0 }));
            }
        } else if let Some(edited) = edits[k].take() {
            for (n, l) in edited.into_iter().enumerate() {
                out.push((l, if n == 0 { origin } else { 0 }));
            }
        } else {
            out.push((line, origin));
        }
    }
    (out, changes)
}

/// The functions that return the JSON text of one query and every call
/// of them, when the program's calls are all read as rows
/// (`row_reads::convertible_functions`): the function returns the rows,
/// each `string v = ….f(…)` becomes the rows and its reads are rewritten.
/// A call the rule can no longer rewrite (the file changed since the
/// program was scanned) is a to-do.
pub(super) fn rewrite_query_functions(
    lines: Vec<(String, usize)>,
    info: &RowInfo,
) -> (Vec<(String, usize)>, Vec<Change>, Vec<Todo>) {
    let mut changes = Vec::new();
    let mut todos = Vec::new();
    if info.functions.is_empty() {
        return (lines, changes, todos);
    }
    const ROWS: &str = "list<pairs<string, any>>";
    let mut replace: Vec<Option<Vec<String>>> = vec![None; lines.len()];
    let mut remove = vec![false; lines.len()];
    let taken = |replace: &[Option<Vec<String>>], remove: &[bool], ks: &[usize]| {
        ks.iter().any(|&k| replace[k].is_some() || remove[k])
    };
    for k in 0..lines.len() {
        if replace[k].is_some() || remove[k] {
            continue;
        }
        let (line, origin) = &lines[k];
        if let Some((name, ret, sql, params)) = row_reads::query_function(&lines, k) {
            if !info.functions.contains_key(&name) {
                continue;
            }
            let arg = (!params.is_empty()).then_some(params.as_str());
            let resolved = resolve_params(&lines, ret, arg).filter(|(_, built)| {
                !taken(&replace, &remove, built) && !taken(&replace, &remove, &[ret])
            });
            let Some((params, built_by)) = resolved else {
                todos.push(Todo {
                    line: lines[ret].1,
                    rule: DATA.to_string(),
                    message: format!("`{name}` returns rows now (its callers read them): write this query as `{ROWS} rows = db.query:` with `sql:` and `params:` (a list literal), then `return rows`"),
                });
                continue;
            };
            let ind = tabs(line);
            let header = format!(
                "{}{ROWS} {}",
                "\t".repeat(ind),
                line.trim_start().strip_prefix("string ").unwrap_or("")
            );
            let body_end = (k + 1..lines.len())
                .find(|&i| !lines[i].0.trim().is_empty() && tabs(&lines[i].0) <= ind)
                .unwrap_or(lines.len());
            let var = ["rows", "queryRows", "resultRows"]
                .into_iter()
                .find(|v| !lines[k..body_end].iter().any(|(l, _)| contains_word(l, v)))
                .unwrap_or("queryRows");
            let indent = "\t".repeat(tabs(&lines[ret].0));
            let mut new_lines = block(&format!("{ROWS} {var} = db.query:"), &indent, &sql, &params);
            new_lines.push(format!("{indent}return {var}"));
            changes.push(Change {
                line: *origin,
                rule: DATA,
                before: line.trim().to_string(),
                after: header.trim().to_string(),
            });
            changes.push(Change {
                line: lines[ret].1,
                rule: DATA,
                before: lines[ret].0.trim().to_string(),
                after: new_lines
                    .iter()
                    .map(|l| l.trim())
                    .collect::<Vec<_>>()
                    .join(" ⏎ "),
            });
            for b in built_by {
                remove[b] = true;
                changes.push(Change {
                    line: lines[b].1,
                    rule: DATA,
                    before: lines[b].0.trim().to_string(),
                    after: "(removed: the value is in the params: list)".to_string(),
                });
            }
            replace[k] = Some(vec![header]);
            replace[ret] = Some(new_lines);
            continue;
        }
        if let Some((name, _, _)) = row_reads::pass_through(&lines, k, &info.functions) {
            if info.functions.contains_key(&name) {
                let header = format!(
                    "{}{ROWS} {}",
                    "\t".repeat(tabs(line)),
                    line.trim_start().strip_prefix("string ").unwrap_or("")
                );
                changes.push(Change {
                    line: *origin,
                    rule: DATA,
                    before: line.trim().to_string(),
                    after: header.trim().to_string(),
                });
                replace[k] = Some(vec![header]);
                continue;
            }
        }
        let Some((var, name)) = row_reads::call_site(&lines, k, &info.functions) else {
            continue;
        };
        let reads = row_reads::rewrite_reads(&lines, k, &var, &info.functions[name], &info.schema)
            .filter(|reads| {
                !taken(
                    &replace,
                    &remove,
                    &reads.iter().map(|(r, _)| *r).collect::<Vec<_>>(),
                )
            });
        let Some(reads) = reads else {
            todos.push(Todo {
                line: *origin,
                rule: DATA.to_string(),
                message: format!("`{name}(...)` returns rows now ({ROWS}): read them with `{var}.length()` and `{var}[i][\"column\"].asString()` / `.asInteger()`"),
            });
            continue;
        };
        let new_decl = line.replacen(&format!("string {var}"), &format!("{ROWS} {var}"), 1);
        changes.push(Change {
            line: *origin,
            rule: DATA,
            before: line.trim().to_string(),
            after: new_decl.trim().to_string(),
        });
        replace[k] = Some(vec![new_decl]);
        for (r, edited) in reads {
            changes.push(Change {
                line: lines[r].1,
                rule: DATA,
                before: lines[r].0.trim().to_string(),
                after: edited
                    .iter()
                    .map(|l| l.trim())
                    .collect::<Vec<_>>()
                    .join(" ⏎ "),
            });
            replace[r] = Some(edited);
        }
    }
    let mut out = Vec::new();
    for (k, (line, origin)) in lines.into_iter().enumerate() {
        if remove[k] {
            continue;
        }
        match replace[k].take() {
            Some(new_lines) => {
                for (n, l) in new_lines.into_iter().enumerate() {
                    out.push((l, if n == 0 { origin } else { 0 }));
                }
            }
            None => out.push((line, origin)),
        }
    }
    (out, changes, todos)
}

/// The blocks are the data library's: a file that names no `data` in its
/// `libraries:` line (the old functions were built in) gets it. A file
/// with the old `plugins:` section naming frame.data keeps it (the
/// `libraries` rule turns it into the line).
pub(super) fn ensure_data_library(lines: &mut Vec<(String, usize)>) -> Option<Change> {
    if lines.iter().any(|(l, _)| {
        let t = l.trim();
        (t.starts_with("plugins:") || (l.starts_with(['\t', ' ']) && !t.contains('(')))
            && t.contains("frame.data")
    }) {
        return None;
    }
    if let Some(k) = lines.iter().position(|(l, _)| l.starts_with("libraries:")) {
        let line = &lines[k].0;
        let names: Vec<&str> = line["libraries:".len()..]
            .split(',')
            .map(|n| n.trim())
            .collect();
        if names.contains(&"data") {
            return None;
        }
        let new_line = format!("{}, data", line.trim_end());
        let change = Change {
            line: lines[k].1,
            rule: DATA,
            before: line.trim().to_string(),
            after: new_line.clone(),
        };
        lines[k].0 = new_line;
        return Some(change);
    }
    // After the comment lines that open the file.
    let at = lines
        .iter()
        .position(|(l, _)| !l.trim_start().starts_with("//"))
        .unwrap_or(lines.len());
    let mut add = Vec::new();
    if at > 0 && !lines[at - 1].0.trim().is_empty() {
        add.push((String::new(), 0));
    }
    add.push(("libraries: data".to_string(), 0));
    if lines.get(at).is_some_and(|(l, _)| !l.trim().is_empty()) {
        add.push((String::new(), 0));
    }
    lines.splice(at..at, add);
    Some(Change {
        line: 0,
        rule: DATA,
        before: String::new(),
        after: "libraries: data (the db.query: / db.execute: / transaction: blocks are the data library's)".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str) -> String {
        let lines: Vec<(String, usize)> = src
            .lines()
            .enumerate()
            .map(|(i, l)| (l.to_string(), i + 1))
            .collect();
        let (out, _) = rewrite(lines, &RowInfo::default());
        let mut text = out
            .into_iter()
            .map(|(l, _)| l)
            .collect::<Vec<_>>()
            .join("\n");
        text.push('\n');
        text
    }

    #[test]
    fn an_insert_whose_count_is_returned_becomes_a_block_and_one() {
        let src = "\t\t\tinteger add(string a, string b)\n\t\t\t\tlist<string> params = []\n\t\t\t\tparams.add(a)\n\t\t\t\tparams.add(b)\n\t\t\t\treturn db.execute(\"INSERT INTO t (a, b) VALUES ($1, $2)\", json.dataToText(params))\n";
        assert_eq!(
            run(src),
            "\t\t\tinteger add(string a, string b)\n\t\t\t\tdb.execute:\n\t\t\t\t\tsql: \"INSERT INTO t (a, b) VALUES ($1, $2)\"\n\t\t\t\t\tparams: [a, b]\n\t\t\t\treturn 1\n"
        );
    }

    #[test]
    fn an_update_whose_count_is_returned_stays() {
        let src = "\t\tinteger paid(string id)\n\t\t\tlist<string> params = []\n\t\t\tparams.add(id)\n\t\t\treturn db.execute(\"UPDATE t SET paid = true WHERE id = $1\", json.dataToText(params))\n";
        assert_eq!(run(src), src);
    }

    #[test]
    fn schema_statements_give_zero_and_unread_results_go() {
        let src = "\t\tinteger ensure()\n\t\t\tinteger r1 = db.execute(\"CREATE TABLE IF NOT EXISTS t (id TEXT)\", \"[]\")\n\t\t\tinteger r2 = db.execute(\"UPDATE t SET id = id\", \"[]\")\n\t\t\treturn r1\n";
        assert_eq!(
            run(src),
            "\t\tinteger ensure()\n\t\t\tdb.execute:\n\t\t\t\tsql: \"CREATE TABLE IF NOT EXISTS t (id TEXT)\"\n\t\t\tinteger r1 = 0\n\t\t\tdb.execute:\n\t\t\t\tsql: \"UPDATE t SET id = id\"\n\t\t\treturn r1\n"
        );
    }

    #[test]
    fn a_query_read_for_its_count_gives_rows() {
        let src = "\t\tboolean exists(string e)\n\t\t\tlist<string> params = []\n\t\t\tparams.add(e)\n\t\t\tstring rows = db.query(\"SELECT id FROM users WHERE email = $1\", json.dataToText(params))\n\t\t\tinteger count = json.get(rows, \"data.count\").toInteger()\n\t\t\tif json.get(rows, \"data.count\") == \"0\"\n\t\t\t\treturn false\n\t\t\treturn count > 0\n";
        assert_eq!(
            run(src),
            "\t\tboolean exists(string e)\n\t\t\tlist<pairs<string, any>> rows = db.query:\n\t\t\t\tsql: \"SELECT id FROM users WHERE email = $1\"\n\t\t\t\tparams: [e]\n\t\t\tinteger count = rows.length()\n\t\t\tif rows.length().toString() == \"0\"\n\t\t\t\treturn false\n\t\t\treturn count > 0\n"
        );
    }

    #[test]
    fn a_query_read_by_column_or_returned_stays() {
        let by_column = "\t\tstring owner()\n\t\t\tstring rows = db.query(\"SELECT id FROM users\", \"[]\")\n\t\t\treturn json.get(rows, \"data.rows.0.id\")\n";
        assert_eq!(run(by_column), by_column);
        let returned =
            "\t\tstring all()\n\t\t\treturn db.query(\"SELECT id FROM users\", \"[]\")\n";
        assert_eq!(run(returned), returned);
    }

    #[test]
    fn a_params_list_used_again_stays() {
        let src = "\t\tinteger two(string a)\n\t\t\tlist<string> params = []\n\t\t\tparams.add(a)\n\t\t\tdb.execute(\"DELETE FROM t WHERE a = $1\", json.dataToText(params))\n\t\t\tprint(params.length())\n";
        assert_eq!(run(src), src);
    }

    #[test]
    fn begin_and_commit_become_a_transaction() {
        let src = "start:\n\tdb.begin()\n\tdb.execute(\"INSERT INTO t (a) VALUES (1)\", \"[]\")\n\tdb.execute(\"INSERT INTO t (a) VALUES (2)\", \"[]\")\n\tdb.commit()\n\tprint(\"done\")\n";
        assert_eq!(
            run(src),
            "start:\n\ttransaction:\n\t\tdb.execute:\n\t\t\tsql: \"INSERT INTO t (a) VALUES (1)\"\n\t\tdb.execute:\n\t\t\tsql: \"INSERT INTO t (a) VALUES (2)\"\n\tprint(\"done\")\n"
        );
    }

    #[test]
    fn begin_with_a_rollback_path_stays() {
        let src = "start:\n\tdb.begin()\n\tif bad\n\t\tdb.rollback()\n\t\treturn\n\tdb.commit()\n";
        assert_eq!(run(src), src);
    }

    #[test]
    fn a_file_without_the_data_library_gets_it() {
        let mut lines: Vec<(String, usize)> =
            vec![("// Notes.".to_string(), 1), ("class Notes".to_string(), 2)];
        assert!(ensure_data_library(&mut lines).is_some());
        let text: Vec<&str> = lines.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(
            text,
            ["// Notes.", "", "libraries: data", "", "class Notes"]
        );
        let mut named = vec![("libraries: server".to_string(), 1)];
        ensure_data_library(&mut named);
        assert_eq!(named[0].0, "libraries: server, data");
        let mut has = vec![("libraries: data, server".to_string(), 1)];
        assert!(ensure_data_library(&mut has).is_none());
    }

    #[test]
    fn insert_counts() {
        assert_eq!(fixed_count("\"INSERT INTO t (a) VALUES ($1)\""), Some(1));
        assert_eq!(fixed_count("\"INSERT INTO t (a) VALUES ($1), ($2)\""), None);
        assert_eq!(
            fixed_count("\"INSERT INTO t (a) VALUES ($1) ON CONFLICT DO NOTHING\""),
            None
        );
        assert_eq!(fixed_count("\"INSERT INTO t SELECT * FROM u\""), None);
        assert_eq!(
            fixed_count("\"INSERT INTO t (a) VALUES (lower($1))\""),
            Some(1)
        );
        assert_eq!(fixed_count("\"DELETE FROM t\""), None);
        assert_eq!(fixed_count("sql"), None);
    }
}
