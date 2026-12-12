//! Reads of a removed `db.query(sql, params)` result by column (data.md
//! §3.7, DAT-26), rewritten where the new program reads the same values.
//!
//! The old function gave JSON text, `{"ok":true,"data":{"rows":[…],
//! "count":N}}`, and programs read it with `json.get(text, "data.count")`
//! and `json.get(text, "data.rows.0.name")`. `json.get` gave every value
//! as text: a string as itself, `null` or a missing value as `""`, any
//! other value as its JSON text. The `db.query:` block gives the rows as
//! `list<pairs<string, any>>` from the same `_db_query` call, so a read
//! becomes an index and a conversion:
//!
//! - `json.get(v, "data.count")` → `v.length()` (`.toInteger()` read) or
//!   `v.length().toString()`;
//! - a column whose value is text on every database (a `TEXT`, `VARCHAR`,
//!   `UUID`, date or time column of the app's own `CREATE TABLE` /
//!   `ALTER TABLE … ADD COLUMN`, or an `x::text` / `CAST(x AS TEXT)`
//!   select item) → `v[i]["c"].asString() onError ""`;
//! - a whole-number column (`INTEGER`, `BIGINT`, `SERIAL`, …, or
//!   `COUNT(…)`) read with `.toInteger()` → `v[i]["c"].asInteger()` (both
//!   fail on `NULL`); read as text when it is `NOT NULL` →
//!   `v[i]["c"].asInteger().toString()`;
//! - any other column (or one the rule cannot type), read as text in a
//!   `string x = …` / `x = …` / `return …` statement → its JSON text, `""`
//!   for `none`, written out with `is none`, exactly what `json.get` gave.
//!
//! A row is only read where it exists, as the old `json.get` could read
//! past the end (it gave `""`) and a list index cannot: the row index is
//! `0` after a guard on the count that returns (`if count < 1` …
//! `return`) or inside a test that it is not zero, the loop variable of
//! `iterate i in 0 to count - 1`, or `0` of a query that always gives one
//! row (aggregates with no `GROUP BY`). Anything else stays a to-do.
//!
//! The same reads are rewritten in the callers of a function that only
//! returns the JSON text of one query (`string listPaid()` … `return
//! db.query(…)`): the function returns the rows, when every call of it in
//! the program is `string v = ….listPaid(…)` read this way.

use super::super::server::code_mask;
use super::{contains_word, tabs};
use std::collections::HashMap;

/// What a column's value is on every database the server supports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    /// A string (or `none` for `NULL`).
    Text,
    /// A whole number; `not_null` when it is never `NULL`.
    Integer { not_null: bool },
    /// Anything else: a number, a boolean, JSON, or not known.
    Other,
}

/// The columns of the tables the program creates, by table and column
/// (lower case).
#[derive(Debug, Clone, Default)]
pub(crate) struct Schema {
    tables: HashMap<String, HashMap<String, Kind>>,
}

/// What the rule knows about the program: its tables, and the functions
/// whose JSON text becomes rows (name → the SQL literal of the query).
#[derive(Debug, Clone, Default)]
pub(crate) struct RowInfo {
    pub schema: Schema,
    pub functions: HashMap<String, String>,
}

// ---------------------------------------------------------------- SQL --

/// For each byte of `sql`: outside a `'…'` / `"…"` string, and the
/// parenthesis depth.
fn sql_layout(sql: &str) -> (Vec<bool>, Vec<i32>) {
    let b = sql.as_bytes();
    let mut code = vec![true; b.len()];
    let mut depth = vec![0; b.len()];
    let mut quote: Option<u8> = None;
    let mut d = 0;
    for i in 0..b.len() {
        let c = b[i];
        match quote {
            Some(q) => {
                code[i] = false;
                if c == q {
                    quote = None;
                }
            }
            None => {
                if c == b'\'' || c == b'"' {
                    quote = Some(c);
                    code[i] = false;
                } else if c == b'(' {
                    d += 1;
                } else if c == b')' {
                    d -= 1;
                }
            }
        }
        depth[i] = if c == b'(' && code[i] { d - 1 } else { d };
    }
    (code, depth)
}

fn is_ident_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// Positions of keyword `kw` (upper case) at depth 0, outside strings.
fn top_keyword(sql: &str, kw: &str) -> Vec<usize> {
    let (code, depth) = sql_layout(sql);
    let upper = sql.to_ascii_uppercase();
    let b = upper.as_bytes();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = upper[from..].find(kw) {
        let at = from + rel;
        from = at + 1;
        let end = at + kw.len();
        if code[at]
            && depth[at] == 0
            && (at == 0 || !is_ident_byte(b[at - 1]))
            && (end >= b.len() || !is_ident_byte(b[end]))
        {
            out.push(at);
        }
    }
    out
}

/// `text` split at the commas at depth 0 outside strings.
fn top_split(text: &str) -> Vec<String> {
    let (code, depth) = sql_layout(text);
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in text.bytes().enumerate() {
        if c == b',' && code[i] && depth[i] == 0 {
            out.push(text[start..i].trim().to_string());
            start = i + 1;
        }
    }
    out.push(text[start..].trim().to_string());
    out
}

fn unquote_ident(name: &str) -> String {
    name.trim()
        .trim_matches('"')
        .trim_matches('`')
        .to_ascii_lowercase()
}

fn is_ident(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(is_ident_byte) && !name.as_bytes()[0].is_ascii_digit()
}

/// The kind of a column type as written in `CREATE TABLE`.
fn type_kind(ty: &str) -> Kind {
    let base: String = ty
        .trim()
        .to_ascii_uppercase()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    match base.as_str() {
        "TEXT" | "VARCHAR" | "CHAR" | "CHARACTER" | "UUID" | "DATE" | "TIMESTAMP"
        | "TIMESTAMPTZ" | "DATETIME" | "TIME" | "TIMETZ" | "CITEXT" => Kind::Text,
        "INTEGER" | "INT" | "INT2" | "INT4" | "INT8" | "SMALLINT" | "BIGINT" | "SERIAL"
        | "BIGSERIAL" | "SMALLSERIAL" | "SERIAL4" | "SERIAL8" => Kind::Integer { not_null: false },
        _ => Kind::Other,
    }
}

/// A column definition `name TYPE …` (or a table constraint: `None`).
fn column_def(def: &str) -> Option<(String, Kind)> {
    let def = def.trim();
    let mut words = def.splitn(2, char::is_whitespace);
    let name = words.next()?;
    let rest = words.next()?.trim();
    if [
        "PRIMARY",
        "UNIQUE",
        "FOREIGN",
        "CONSTRAINT",
        "CHECK",
        "EXCLUDE",
        "INDEX",
        "KEY",
    ]
    .contains(&name.to_ascii_uppercase().as_str())
    {
        return None;
    }
    let name = unquote_ident(name);
    if !is_ident(&name) {
        return None;
    }
    let upper = rest.to_ascii_uppercase();
    let kind = match type_kind(rest) {
        Kind::Integer { .. } => {
            let serial = upper.starts_with("SERIAL")
                || upper.starts_with("BIGSERIAL")
                || upper.starts_with("SMALLSERIAL");
            Kind::Integer {
                not_null: serial || upper.contains("NOT NULL") || upper.contains("PRIMARY KEY"),
            }
        }
        k => k,
    };
    Some((name, kind))
}

/// A table name at the start of `text` (`"t"`, `public.t`), and the rest.
fn leading_table(text: &str) -> Option<(String, &str)> {
    let text = text.trim_start();
    let end = text
        .find(|c: char| {
            !(c.is_ascii_alphanumeric() || c == '_' || c == '"' || c == '.' || c == '`')
        })
        .unwrap_or(text.len());
    let name = unquote_ident(text[..end].rsplit('.').next()?);
    is_ident(&name).then(|| (name, &text[end..]))
}

fn strip_words<'a>(text: &'a str, words: &[&str]) -> &'a str {
    let mut t = text.trim_start();
    for w in words {
        let upper = t.to_ascii_uppercase();
        if upper.starts_with(w)
            && upper
                .as_bytes()
                .get(w.len())
                .is_none_or(|c| !is_ident_byte(*c))
        {
            t = t[w.len()..].trim_start();
        }
    }
    t
}

impl Schema {
    fn add(&mut self, table: &str, column: String, kind: Kind) {
        let cols = self.tables.entry(table.to_string()).or_default();
        match cols.get(&column) {
            Some(k) if *k != kind => {
                // Two definitions that disagree: nothing is known.
                cols.insert(column, Kind::Other);
            }
            _ => {
                cols.insert(column, kind);
            }
        }
    }

    /// Learn the tables of one SQL statement.
    fn learn(&mut self, sql: &str) {
        let upper = sql.trim_start().to_ascii_uppercase();
        if upper.starts_with("CREATE TABLE") {
            let rest = strip_words(
                &sql.trim_start()["CREATE TABLE".len()..],
                &["IF", "NOT", "EXISTS"],
            );
            let Some((table, rest)) = leading_table(rest) else {
                return;
            };
            let rest = rest.trim_start();
            let Some(inner) = rest.strip_prefix('(') else {
                return;
            };
            let (code, depth) = sql_layout(inner);
            // The `)` that closes the list is the one below depth 0.
            let Some(close) = inner
                .bytes()
                .enumerate()
                .position(|(i, c)| c == b')' && code[i] && depth[i] == -1)
            else {
                return;
            };
            for def in top_split(&inner[..close]) {
                if let Some((name, kind)) = column_def(&def) {
                    self.add(&table, name, kind);
                }
            }
        } else if upper.starts_with("ALTER TABLE") {
            let rest = strip_words(
                &sql.trim_start()["ALTER TABLE".len()..],
                &["IF", "EXISTS", "ONLY"],
            );
            let Some((table, rest)) = leading_table(rest) else {
                return;
            };
            for clause in top_split(rest) {
                let upper = clause.trim_start().to_ascii_uppercase();
                if !upper.starts_with("ADD") {
                    continue;
                }
                let def = strip_words(
                    &clause.trim_start()[3..],
                    &["COLUMN", "IF", "NOT", "EXISTS"],
                );
                if let Some((name, kind)) = column_def(def) {
                    self.add(&table, name, kind);
                }
            }
        }
    }

    /// The tables of every `CREATE TABLE` / `ALTER TABLE` string literal of
    /// a program's sources.
    pub(crate) fn from_sources<'a>(texts: impl IntoIterator<Item = &'a str>) -> Schema {
        let mut schema = Schema::default();
        for text in texts {
            for literal in string_literals(text) {
                let upper = literal.to_ascii_uppercase();
                if upper.contains("CREATE TABLE") || upper.contains("ALTER TABLE") {
                    schema.learn(&literal);
                }
            }
        }
        schema
    }

    fn column(&self, table: &str, column: &str) -> Option<Kind> {
        self.tables.get(table)?.get(column).copied()
    }
}

/// The string literals in the code of a Clean text, unescaped.
fn string_literals(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'/' && b.get(i + 1) == Some(&b'/') {
                break;
            }
            if b[i] != b'"' {
                i += 1;
                continue;
            }
            let mut s = Vec::new();
            i += 1;
            while i < b.len() && b[i] != b'"' {
                if b[i] == b'\\' && i + 1 < b.len() {
                    s.push(b[i + 1]);
                    i += 2;
                    continue;
                }
                s.push(b[i]);
                i += 1;
            }
            i += 1;
            out.push(String::from_utf8_lossy(&s).to_string());
        }
    }
    out
}

/// One result column of a query.
#[derive(Debug, Clone)]
struct Item {
    name: Option<String>,
    expr: String,
}

/// What a query's text says about its rows.
#[derive(Debug, Clone)]
struct Query {
    items: Vec<Item>,
    /// `(table, alias)` of the tables read.
    tables: Vec<(String, String)>,
    /// A `LEFT` / `RIGHT` / `FULL` join: any column may be `NULL`.
    outer_join: bool,
    /// The query always gives exactly one row.
    one_row: bool,
}

const AGGREGATES: &[&str] = &["COUNT(", "SUM(", "MIN(", "MAX(", "AVG("];

/// `expr` without a trailing `::type` cast, and the cast (lower case).
fn split_cast(expr: &str) -> (&str, Option<String>) {
    let (code, depth) = sql_layout(expr);
    let b = expr.as_bytes();
    let mut at = None;
    for i in 0..b.len().saturating_sub(1) {
        if b[i] == b':' && b[i + 1] == b':' && code[i] && depth[i] == 0 {
            at = Some(i);
        }
    }
    match at {
        Some(i) => (
            expr[..i].trim(),
            Some(expr[i + 2..].trim().to_ascii_lowercase()),
        ),
        None => (expr.trim(), None),
    }
}

/// Whether `expr` is one call `NAME(…)` of an aggregate (or `COALESCE`
/// whose first argument is one).
fn is_aggregate(expr: &str) -> bool {
    let (expr, _) = split_cast(expr);
    let upper = expr.to_ascii_uppercase().replace(' ', "");
    let closes_at_end = |text: &str| {
        let (code, depth) = sql_layout(text);
        text.bytes()
            .enumerate()
            .position(|(i, c)| c == b')' && code[i] && depth[i] == 0)
            .is_some_and(|p| p == text.len() - 1)
    };
    if AGGREGATES.iter().any(|a| upper.starts_with(a)) {
        return closes_at_end(&upper);
    }
    if let Some(inner) = upper.strip_prefix("COALESCE(") {
        return closes_at_end(&upper) && AGGREGATES.iter().any(|a| inner.starts_with(a));
    }
    false
}

fn item(text: &str) -> Item {
    let text = text.trim();
    let as_at = top_keyword(text, "AS");
    // `CAST(x AS TEXT)` has its AS inside parentheses: only depth 0 counts.
    if let Some(&at) = as_at.last() {
        let alias = unquote_ident(&text[at + 2..]);
        if is_ident(&alias) {
            return Item {
                name: Some(alias),
                expr: text[..at].trim().to_string(),
            };
        }
    }
    let (bare, _) = split_cast(text);
    let last = bare.rsplit('.').next().unwrap_or("");
    let name = unquote_ident(last);
    let simple = bare
        .split('.')
        .all(|p| is_ident(&unquote_ident(p)) && !p.contains(' '));
    Item {
        name: (simple && is_ident(&name)).then_some(name),
        expr: text.to_string(),
    }
}

fn parse_query(sql: &str) -> Option<Query> {
    let trimmed = sql.trim();
    let upper = trimmed.to_ascii_uppercase();
    if upper.starts_with("SELECT") {
        let from = top_keyword(trimmed, "FROM").first().copied();
        let list_end = from.unwrap_or(trimmed.len());
        let list = strip_words(&trimmed["SELECT".len()..list_end], &["ALL"]);
        let distinct = list.to_ascii_uppercase().starts_with("DISTINCT");
        let items: Vec<Item> = top_split(list).iter().map(|t| item(t)).collect();
        let mut tables = Vec::new();
        let mut outer_join = false;
        if let Some(from) = from {
            let clause = &trimmed[from + 4..];
            let end = [
                "WHERE", "GROUP", "ORDER", "LIMIT", "HAVING", "OFFSET", "UNION", "WINDOW", "FOR",
            ]
            .iter()
            .filter_map(|k| top_keyword(clause, k).first().copied())
            .min()
            .unwrap_or(clause.len());
            let clause = &clause[..end];
            outer_join = ["LEFT", "RIGHT", "FULL"]
                .iter()
                .any(|k| !top_keyword(clause, k).is_empty());
            // Pieces between commas and JOINs; each `table [AS] alias [ON …]`.
            let mut cuts: Vec<(usize, usize)> = top_keyword(clause, "JOIN")
                .into_iter()
                .map(|p| (p, p + 4))
                .collect();
            let (code, depth) = sql_layout(clause);
            for (i, c) in clause.bytes().enumerate() {
                if c == b',' && code[i] && depth[i] == 0 {
                    cuts.push((i, i + 1));
                }
            }
            cuts.sort();
            let mut start = 0;
            let mut pieces = Vec::new();
            for (a, b) in cuts {
                pieces.push(&clause[start..a]);
                start = b;
            }
            pieces.push(&clause[start..]);
            for piece in pieces {
                let on = ["ON", "USING"]
                    .iter()
                    .filter_map(|k| top_keyword(piece, k).first().copied())
                    .min()
                    .unwrap_or(piece.len());
                let words: Vec<&str> = piece[..on]
                    .split_whitespace()
                    .filter(|w| {
                        ![
                            "LEFT", "RIGHT", "FULL", "INNER", "OUTER", "CROSS", "NATURAL", "AS",
                            "LATERAL",
                        ]
                        .contains(&w.to_ascii_uppercase().as_str())
                    })
                    .collect();
                let Some(first) = words.first() else {
                    continue;
                };
                if first.starts_with('(') {
                    return None;
                }
                let table = unquote_ident(first.rsplit('.').next().unwrap_or(first));
                let alias = words
                    .get(1)
                    .map(|a| unquote_ident(a))
                    .unwrap_or(table.clone());
                tables.push((table, alias));
            }
        }
        let grouped = [
            "GROUP",
            "HAVING",
            "LIMIT",
            "OFFSET",
            "UNION",
            "INTERSECT",
            "EXCEPT",
        ]
        .iter()
        .any(|k| !top_keyword(trimmed, k).is_empty());
        let one_row = !distinct
            && !grouped
            && !items.is_empty()
            && items.iter().all(|i| is_aggregate(&i.expr));
        return Some(Query {
            items,
            tables,
            outer_join,
            one_row,
        });
    }
    // INSERT / UPDATE / DELETE … RETURNING
    let returning = *top_keyword(trimmed, "RETURNING").first()?;
    let table_text = if upper.starts_with("INSERT") {
        strip_words(&trimmed[6..], &["INTO"])
    } else if upper.starts_with("UPDATE") {
        strip_words(&trimmed[6..], &["ONLY"])
    } else if upper.starts_with("DELETE") {
        strip_words(&trimmed[6..], &["FROM"])
    } else {
        return None;
    };
    let (table, _) = leading_table(table_text)?;
    let list = &trimmed[returning + "RETURNING".len()..];
    // `INSERT … VALUES (…)` of one row with no conflict clause gives one
    // row back.
    let one_row = upper.starts_with("INSERT")
        && ["SELECT", "CONFLICT", "IGNORE", "DUPLICATE"]
            .iter()
            .all(|k| top_keyword(&trimmed[..returning], k).is_empty())
        && top_keyword(trimmed, "VALUES").first().is_some_and(|&v| {
            let values = &trimmed[v + "VALUES".len()..returning];
            top_split(values).len() == 1
        });
    Some(Query {
        items: top_split(list).iter().map(|t| item(t)).collect(),
        tables: vec![(table.clone(), table)],
        outer_join: false,
        one_row,
    })
}

impl Query {
    /// The kind of the result column `name`.
    fn kind(&self, name: &str, schema: &Schema) -> Kind {
        let found = self.items.iter().find(|i| i.name.as_deref() == Some(name));
        let kind = match found {
            Some(item) => self.expr_kind(&item.expr, schema),
            None if self.items.iter().any(|i| i.expr.trim() == "*") && self.tables.len() == 1 => {
                schema
                    .column(&self.tables[0].0, name)
                    .unwrap_or(Kind::Other)
            }
            None => Kind::Other,
        };
        match kind {
            Kind::Integer { .. } if self.outer_join => Kind::Integer { not_null: false },
            k => k,
        }
    }

    fn expr_kind(&self, expr: &str, schema: &Schema) -> Kind {
        let (bare, cast) = split_cast(expr);
        if let Some(cast) = cast {
            let base: String = cast
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric())
                .collect();
            return match base.as_str() {
                "text" | "varchar" | "char" | "character" => Kind::Text,
                "integer" | "int" | "int4" | "int8" | "bigint" | "smallint" | "int2" => {
                    Kind::Integer { not_null: false }
                }
                _ => Kind::Other,
            };
        }
        let upper = bare.to_ascii_uppercase().replace(' ', "");
        if upper.starts_with("COUNT(") && is_aggregate(bare) {
            return Kind::Integer { not_null: true };
        }
        if let Some(inner) = upper.strip_prefix("CAST(") {
            if let Some(rest) = inner.strip_suffix(')') {
                if let Some(at) = rest.rfind("AS") {
                    return match &rest[at + 2..] {
                        "TEXT" | "VARCHAR" => Kind::Text,
                        _ => Kind::Other,
                    };
                }
            }
            return Kind::Other;
        }
        let parts: Vec<String> = bare.split('.').map(unquote_ident).collect();
        if !parts.iter().all(|p| is_ident(p)) {
            return Kind::Other;
        }
        match parts.as_slice() {
            [q, col] => {
                let table = self
                    .tables
                    .iter()
                    .find(|(_, a)| a == q)
                    .map(|(t, _)| t.clone())
                    .unwrap_or_else(|| q.clone());
                schema.column(&table, col).unwrap_or(Kind::Other)
            }
            [col] => {
                let kinds: Vec<Kind> = self
                    .tables
                    .iter()
                    .filter_map(|(t, _)| schema.column(t, col))
                    .collect();
                if kinds.len() == 1 {
                    kinds[0]
                } else {
                    Kind::Other
                }
            }
            _ => Kind::Other,
        }
    }
}

// -------------------------------------------------------------- Clean --

/// The text of a single string literal (`"..."`, nothing else).
fn literal(text: &str) -> Option<&str> {
    let text = text.trim();
    let inner = text.strip_prefix('"')?.strip_suffix('"')?;
    let mask = code_mask(text);
    (mask[1..text.len() - 1].iter().all(|m| !m)).then_some(inner)
}

/// Split at the top-level `sep` bytes of the code.
fn split_code(text: &str, sep: u8) -> Vec<String> {
    let mask = code_mask(text);
    let mut out = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (i, c) in text.bytes().enumerate() {
        if !mask[i] {
            continue;
        }
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            c if c == sep && depth == 0 => {
                out.push(text[start..i].trim().to_string());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(text[start..].trim().to_string());
    out
}

/// The end of the scope of a statement at `at` with indent `ind`.
fn scope_end(lines: &[(String, usize)], at: usize, ind: usize) -> usize {
    lines[at + 1..]
        .iter()
        .position(|(l, _)| !l.trim().is_empty() && tabs(l) < ind)
        .map_or(lines.len(), |p| at + 1 + p)
}

/// The code of a line, trimmed, without its comment.
fn code_of(line: &str) -> &str {
    let end = super::super::server::comment_start(line).unwrap_or(line.len());
    line[..end].trim()
}

/// A `json.get(` call in a line.
#[derive(Debug, Clone)]
struct Call {
    /// Byte range of the call, `.toInteger()` included when it follows.
    start: usize,
    end: usize,
    source: String,
    path: String,
    to_integer: bool,
}

fn json_get_calls(line: &str) -> Vec<Call> {
    let mask = code_mask(line);
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = line[from..].find("json.get(") {
        let start = from + rel;
        from = start + 1;
        if !mask[start] || (start > 0 && is_ident_byte(line.as_bytes()[start - 1])) {
            continue;
        }
        let open = start + "json.get(".len();
        let mut depth = 1;
        let mut close = None;
        for (i, c) in line[open..].bytes().enumerate() {
            if !mask[open + i] {
                continue;
            }
            match c {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        close = Some(open + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(close) = close else {
            continue;
        };
        let args = split_code(&line[open..close], b',');
        if args.len() != 2 {
            continue;
        }
        let mut end = close + 1;
        let to_integer = line[end..].starts_with(".toInteger()");
        if to_integer {
            end += ".toInteger()".len();
        }
        out.push(Call {
            start,
            end,
            source: args[0].clone(),
            path: args[1].clone(),
            to_integer,
        });
    }
    out
}

/// What a read path names.
#[derive(Debug, Clone, PartialEq)]
enum Path {
    Count,
    /// `data.rows.<index>.<column>`; the index is a number or a name.
    Row {
        index: String,
        column: String,
        by_name: bool,
    },
}

/// The path of a read; a row index written as `i.toString()` or as a
/// name `s` declared `string s = i.toString()` (returned as `s`, resolved
/// by the caller).
fn parse_path(path: &str) -> Option<Path> {
    if let Some(text) = literal(path) {
        if text == "data.count" {
            return Some(Path::Count);
        }
        let rest = text.strip_prefix("data.rows.")?;
        let (index, column) = rest.split_once('.')?;
        if index.is_empty() || !index.bytes().all(|b| b.is_ascii_digit()) || !is_ident(column) {
            return None;
        }
        return Some(Path::Row {
            index: index.to_string(),
            column: column.to_string(),
            by_name: false,
        });
    }
    let parts = split_code(path, b'+');
    let [head, index, tail] = parts.as_slice() else {
        return None;
    };
    if literal(head)? != "data.rows." {
        return None;
    }
    let column = literal(tail)?.strip_prefix('.')?;
    if !is_ident(column) {
        return None;
    }
    let index = index.strip_suffix(".toString()").unwrap_or(index);
    if !is_ident(index) {
        return None;
    }
    Some(Path::Row {
        index: index.to_string(),
        column: column.to_string(),
        by_name: true,
    })
}

/// A declaration `TYPE NAME = VALUE` (the code of a line).
fn declaration(code: &str) -> Option<(&str, &str, &str)> {
    let (left, right) = code.split_once(" = ")?;
    let mut w = left.split_whitespace();
    let ty = w.next()?;
    let name = w.next()?;
    (w.next().is_none() && is_ident(name)).then(|| (ty, name, right.trim()))
}

/// Whether `name` is assigned again on a line of `lines[from..to]`.
fn reassigned(lines: &[(String, usize)], from: usize, to: usize, name: &str) -> bool {
    lines[from..to].iter().any(|(l, _)| {
        let c = code_of(l);
        ["=", "+=", "-=", "*=", "/="]
            .iter()
            .any(|op| c.starts_with(&format!("{name} {op} ")))
    })
}

/// The counts of `var`: the expressions that are its row count, as an
/// integer and as text.
struct Counts {
    integer: Vec<String>,
    text: Vec<String>,
    /// Line where each count variable is declared.
    declared: HashMap<String, usize>,
}

fn counts(lines: &[(String, usize)], at: usize, end: usize, var: &str) -> Counts {
    let read = format!("json.get({var}, \"data.count\")");
    let mut c = Counts {
        integer: vec![format!("{read}.toInteger()"), format!("{var}.length()")],
        text: vec![read.clone()],
        declared: HashMap::new(),
    };
    for k in at + 1..end {
        let code = code_of(&lines[k].0);
        let Some((ty, name, value)) = declaration(code) else {
            continue;
        };
        if reassigned(lines, at + 1, end, name) {
            continue;
        }
        if ty == "integer"
            && (value == format!("{read}.toInteger()") || value == format!("{var}.length()"))
        {
            c.integer.push(name.to_string());
            c.declared.insert(name.to_string(), k);
        } else if ty == "string" && value == read {
            c.text.push(name.to_string());
            c.integer.push(format!("{name}.toInteger()"));
            c.declared.insert(name.to_string(), k);
        }
    }
    c
}

impl Counts {
    fn declared_before(&self, expr: &str, line: usize) -> bool {
        let name = expr.strip_suffix(".toInteger()").unwrap_or(expr);
        self.declared.get(name).is_none_or(|&d| d < line)
    }

    /// `cond` says the query gave no rows (`count < 1`, `count == 0`, …).
    fn says_none(&self, cond: &str, line: usize) -> bool {
        let cond = cond.trim();
        self.integer.iter().any(|x| {
            self.declared_before(x, line)
                && [format!("{x} < 1"), format!("{x} <= 0"), format!("{x} == 0")]
                    .contains(&cond.to_string())
        }) || self
            .text
            .iter()
            .any(|x| self.declared_before(x, line) && cond == format!("{x} == \"0\""))
    }

    /// `cond` says the query gave at least one row.
    fn says_some(&self, cond: &str, line: usize) -> bool {
        let cond = cond.trim();
        self.integer.iter().any(|x| {
            self.declared_before(x, line)
                && [format!("{x} > 0"), format!("{x} >= 1"), format!("{x} != 0")]
                    .contains(&cond.to_string())
        }) || self
            .text
            .iter()
            .any(|x| self.declared_before(x, line) && cond == format!("{x} != \"0\""))
    }

    /// `iterate i in 0 to count - 1`.
    fn is_row_loop(&self, header: &str, index: &str, line: usize) -> bool {
        self.integer.iter().any(|x| {
            self.declared_before(x, line)
                && header.trim() == format!("iterate {index} in 0 to {x} - 1")
        })
    }
}

/// Whether the block of the `if` at `g` ends by returning, and no `else`
/// follows it.
fn returns_without_else(lines: &[(String, usize)], g: usize) -> bool {
    let ind = tabs(&lines[g].0);
    let end = scope_end(lines, g, ind + 1);
    let last = lines[g + 1..end]
        .iter()
        .rev()
        .find(|(l, _)| !l.trim().is_empty() && tabs(l) == ind + 1);
    let returns = last.is_some_and(|(l, _)| {
        let c = code_of(l);
        c == "return" || c.starts_with("return ")
    });
    let next_else = lines[end..]
        .iter()
        .find(|(l, _)| !l.trim().is_empty())
        .is_some_and(|(l, _)| tabs(l) == ind && code_of(l).starts_with("else"));
    returns && !next_else
}

/// Whether row 0 exists where line `k` runs: a guard on the count before
/// it returns, or a test around it says there are rows.
fn row_zero_exists(lines: &[(String, usize)], at: usize, k: usize, c: &Counts) -> bool {
    let mut cur = tabs(&lines[k].0);
    let mut g = k;
    while g > at + 1 {
        g -= 1;
        let (l, _) = &lines[g];
        if l.trim().is_empty() {
            continue;
        }
        let t = tabs(l);
        let code = code_of(l);
        if t < cur {
            if let Some(cond) = code.strip_prefix("if ") {
                if c.says_some(cond, g) {
                    return true;
                }
            } else if code == "else" {
                // The `if` this `else` belongs to: the nearest line above
                // on the same level.
                let header = (at + 1..g)
                    .rev()
                    .find(|&h| !lines[h].0.trim().is_empty() && tabs(&lines[h].0) <= t)
                    .filter(|&h| tabs(&lines[h].0) == t);
                if let Some(cond) = header.and_then(|h| code_of(&lines[h].0).strip_prefix("if ")) {
                    if c.says_none(cond, header.unwrap_or(g)) {
                        return true;
                    }
                }
            }
            cur = t;
        } else if t == cur {
            if let Some(cond) = code.strip_prefix("if ") {
                if c.says_none(cond, g) && returns_without_else(lines, g) {
                    return true;
                }
            }
        }
    }
    false
}

/// The loop header around line `k` that makes `index` a row index.
fn in_row_loop(
    lines: &[(String, usize)],
    at: usize,
    k: usize,
    index: &str,
    c: &Counts,
) -> Option<usize> {
    let mut cur = tabs(&lines[k].0);
    let mut g = k;
    while g > at + 1 {
        g -= 1;
        let (l, _) = &lines[g];
        if l.trim().is_empty() || tabs(l) >= cur {
            continue;
        }
        cur = tabs(l);
        if c.is_row_loop(code_of(l), index, g) {
            return Some(g);
        }
    }
    None
}

/// The rows read `{var}[{index}]["{column}"]`.
fn cell(var: &str, index: &str, column: &str) -> String {
    format!("{var}[{index}][\"{column}\"]")
}

/// How one read is written.
enum Read {
    /// An expression in place of the call.
    Expr(String),
    /// A value whose `none` needs a statement: the cell.
    TextOfAny(String),
}

/// The rewrite of the reads of `var`, the rows of the query `sql` (its
/// string literal), declared at line `at`: the new lines of each line
/// that reads it. `None` when a read cannot be written the same way.
pub(crate) fn rewrite_reads(
    lines: &[(String, usize)],
    at: usize,
    var: &str,
    sql: &str,
    schema: &Schema,
) -> Option<Vec<(usize, Vec<String>)>> {
    let query = parse_query(literal(sql)?)?;
    let ind = tabs(&lines[at].0);
    let end = scope_end(lines, at, ind);
    if reassigned(lines, at + 1, end, var) {
        return None;
    }
    let c = counts(lines, at, end, var);
    let mut out = Vec::new();
    for k in at + 1..end {
        let line = &lines[k].0;
        if !contains_word(line, var) {
            continue;
        }
        let calls: Vec<Call> = json_get_calls(line)
            .into_iter()
            .filter(|call| call.source == var)
            .collect();
        if calls.is_empty() {
            return None;
        }
        let mut reads = Vec::new();
        for call in &calls {
            let read = match parse_path(&call.path)? {
                Path::Count => Read::Expr(if call.to_integer {
                    format!("{var}.length()")
                } else {
                    format!("{var}.length().toString()")
                }),
                Path::Row {
                    index,
                    column,
                    by_name,
                } => {
                    let index = if by_name {
                        // `iStr` declared `string iStr = i.toString()` in the loop.
                        let loop_index = if line[call.start..call.end]
                            .contains(&format!("{index}.toString()"))
                        {
                            index.clone()
                        } else {
                            let decl = (at + 1..k).rev().find(|&d| {
                                declaration(code_of(&lines[d].0))
                                    .is_some_and(|(ty, n, _)| ty == "string" && n == index)
                            })?;
                            let (_, _, value) = declaration(code_of(&lines[decl].0))?;
                            let i = value.strip_suffix(".toString()")?;
                            if !is_ident(i) || reassigned(lines, decl + 1, end, &index) {
                                return None;
                            }
                            let header = in_row_loop(lines, at, k, i, &c)?;
                            if decl < header {
                                return None;
                            }
                            i.to_string()
                        };
                        in_row_loop(lines, at, k, &loop_index, &c)?;
                        loop_index
                    } else {
                        let safe = (index == "0" && query.one_row)
                            || (index == "0" && row_zero_exists(lines, at, k, &c));
                        if !safe {
                            return None;
                        }
                        index
                    };
                    let e = cell(var, &index, &column);
                    match (query.kind(&column, schema), call.to_integer) {
                        (Kind::Text, false) => Read::Expr(format!("{e}.asString() onError \"\"")),
                        (Kind::Text, true) => {
                            Read::Expr(format!("({e}.asString() onError \"\").toInteger()"))
                        }
                        (Kind::Integer { .. }, true) => Read::Expr(format!("{e}.asInteger()")),
                        (Kind::Integer { not_null: true }, false) => {
                            Read::Expr(format!("{e}.asInteger().toString()"))
                        }
                        (_, true) => Read::Expr(format!(
                            "({e}.asString() onError json.dataToText({e})).toInteger()"
                        )),
                        (_, false) => Read::TextOfAny(e),
                    }
                }
            };
            reads.push((call.clone(), read));
        }
        let indent = &line[..line.len() - line.trim_start().len()];
        let code = code_of(line);
        let whole = |call: &Call| -> Option<String> {
            // The statement around a call that is its whole value.
            let text = &line[call.start..call.end];
            if code == format!("return {text}") {
                return Some("return".to_string());
            }
            let (left, right) = code.split_once(" = ")?;
            (right == text).then(|| left.to_string())
        };
        let new_lines = if let [(call, Read::TextOfAny(e))] = reads.as_slice() {
            let target = whole(call)?;
            let value = format!("{e}.asString() onError json.dataToText({e})");
            if target == "return" {
                vec![
                    format!("{indent}if {e} is none"),
                    format!("{indent}\treturn \"\""),
                    format!("{indent}return {value}"),
                ]
            } else {
                let mut words = target.split_whitespace();
                let first = words.next()?;
                let name = match words.next() {
                    Some(n) if first == "string" && words.next().is_none() => n,
                    None if is_ident(first) => first,
                    _ => return None,
                };
                vec![
                    format!("{indent}{target} = {value}"),
                    format!("{indent}if {e} is none"),
                    format!("{indent}\t{name} = \"\""),
                ]
            }
        } else {
            if reads.iter().any(|(_, r)| matches!(r, Read::TextOfAny(_))) {
                return None;
            }
            let mut text = line.clone();
            for (call, read) in reads.iter().rev() {
                let Read::Expr(e) = read else { unreachable!() };
                let e = if e.contains(" onError ") && !e.starts_with('(') && whole(call).is_none() {
                    format!("({e})")
                } else {
                    e.clone()
                };
                text.replace_range(call.start..call.end, &e);
            }
            vec![text]
        };
        // Every use of the name is a read of the rows now.
        for l in &new_lines {
            let rest = l
                .replace(&format!("{var}.length()"), "")
                .replace(&format!("{var}["), "");
            if contains_word(&rest, var) {
                return None;
            }
        }
        out.push((k, new_lines));
    }
    Some(out)
}

// ----------------------------------------------------------- program --

/// A function header `TYPE NAME(ARGS)` (the code of a line followed by a
/// deeper block): the type and the name.
fn function_header(lines: &[(String, usize)], k: usize) -> Option<(String, String)> {
    let code = code_of(&lines[k].0);
    if !code.ends_with(')') {
        return None;
    }
    let open = code.find('(')?;
    let mut w = code[..open].split_whitespace();
    let ty = w.next()?;
    let name = w.next()?;
    if w.next().is_some()
        || !is_ident(name)
        || [
            "if", "while", "iterate", "return", "else", "print", "for", "not", "and", "or",
        ]
        .contains(&ty)
    {
        return None;
    }
    let ind = tabs(&lines[k].0);
    let next = lines[k + 1..].iter().find(|(l, _)| !l.trim().is_empty())?;
    (tabs(&next.0) > ind).then(|| (ty.to_string(), name.to_string()))
}

/// A function that returns the JSON text of one query: its header line,
/// return line and SQL literal.
pub(crate) fn query_function(
    lines: &[(String, usize)],
    k: usize,
) -> Option<(String, usize, String, String)> {
    let (name, ret) = single_return(lines, k)?;
    let name = qualify(lines, k, &name);
    let args = query_call(code_of(&lines[ret].0).strip_prefix("return ")?)?;
    let sql = args.first()?.clone();
    literal(&sql)?;
    Some((name, ret, sql, args.get(1).cloned().unwrap_or_default()))
}

/// A `string` function whose one `return` is its last statement: its
/// name and the return line.
fn single_return(lines: &[(String, usize)], k: usize) -> Option<(String, usize)> {
    let (ty, name) = function_header(lines, k)?;
    if ty != "string" {
        return None;
    }
    let ind = tabs(&lines[k].0);
    let end = scope_end(lines, k, ind + 1);
    let returns: Vec<usize> = (k + 1..end)
        .filter(|&i| {
            let c = code_of(&lines[i].0);
            c == "return" || c.starts_with("return ")
        })
        .collect();
    let [ret] = returns.as_slice() else {
        return None;
    };
    let last = (k + 1..end)
        .rev()
        .find(|&i| !lines[i].0.trim().is_empty())?;
    (*ret == last && tabs(&lines[*ret].0) == ind + 1).then_some((name, *ret))
}

/// A function that only passes on what one of `functions` returns
/// (`return Orders().listAll()` as its one return): its key, return line
/// and the function it calls.
pub(crate) fn pass_through<'a>(
    lines: &[(String, usize)],
    k: usize,
    functions: &'a HashMap<String, String>,
) -> Option<(String, usize, &'a str)> {
    let (name, ret) = single_return(lines, k)?;
    let key = qualify(lines, k, &name);
    let called = called_key(lines, ret, code_of(&lines[ret].0).strip_prefix("return ")?)?;
    let (called, _) = functions.get_key_value(&called)?;
    (*called != key).then_some((key, ret, called.as_str()))
}

/// The class a line sits in (the nearest top-level line above it is its
/// `class` line).
fn class_of(lines: &[(String, usize)], k: usize) -> Option<String> {
    let top = (0..=k).rev().find(|&i| {
        let l = &lines[i].0;
        !l.trim().is_empty() && !l.starts_with(['\t', ' ']) && !l.trim_start().starts_with("//")
    })?;
    let name = code_of(&lines[top].0).strip_prefix("class ")?;
    let name: String = name
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    is_ident(&name).then_some(name)
}

/// A function's key: `Class.name` for a method, the name otherwise.
fn qualify(lines: &[(String, usize)], k: usize, name: &str) -> String {
    match class_of(lines, k) {
        Some(c) => format!("{c}.{name}"),
        None => name.to_string(),
    }
}

/// The arguments of `db.query(…)` when that call is all of `text`.
fn query_call(text: &str) -> Option<Vec<String>> {
    let inner = text.trim().strip_prefix("db.query(")?.strip_suffix(')')?;
    let args = split_code(inner, b',');
    // The parenthesis after `db.query` is the one that closes at the end.
    let mask = code_mask(inner);
    let mut depth = 0;
    for (i, ch) in inner.bytes().enumerate() {
        if !mask[i] {
            continue;
        }
        match ch {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth < 0 {
                    return None;
                }
            }
            _ => {}
        }
    }
    (!args.is_empty() && args.len() <= 2 && args.iter().all(|a| !a.is_empty())).then_some(args)
}

/// A call `string v = [recv.]NAME(args)` of one of `functions` on line
/// `k`: the variable and the function.
pub(crate) fn call_site<'a>(
    lines: &[(String, usize)],
    k: usize,
    functions: &'a HashMap<String, String>,
) -> Option<(String, &'a str)> {
    let (ty, var, value) = declaration(code_of(&lines[k].0))?;
    if ty != "string" {
        return None;
    }
    let key = called_key(lines, k, value)?;
    let (key, _) = functions.get_key_value(&key)?;
    Some((var.to_string(), key.as_str()))
}

/// The key of the function `value` calls on line `k`, when the call is
/// all of it: `Class().name(…)`, or `name(…)` in the same class (`obj.name`
/// cannot be told apart: `None`).
fn called_key(lines: &[(String, usize)], k: usize, value: &str) -> Option<String> {
    let value = value.trim();
    if !value.ends_with(')') {
        return None;
    }
    // The `(` that the final `)` closes.
    let mask = code_mask(value);
    let mut depth = 0;
    let mut open = None;
    for (i, ch) in value.bytes().enumerate().rev() {
        if !mask[i] {
            continue;
        }
        match ch {
            b')' | b']' | b'}' => depth += 1,
            b'(' | b'[' | b'{' => {
                depth -= 1;
                if depth == 0 {
                    open = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let head = &value[..open?];
    let name = head.rsplit('.').next()?;
    if !is_ident(name) {
        return None;
    }
    let prefix = &head[..head.len() - name.len()];
    if prefix.is_empty() {
        return Some(qualify(lines, k, name));
    }
    let class = prefix.strip_suffix("().")?;
    (is_ident(class) && class.as_bytes()[0].is_ascii_uppercase()).then(|| format!("{class}.{name}"))
}

/// The method name of a key.
fn method(key: &str) -> &str {
    key.rsplit('.').next().unwrap_or(key)
}

/// The functions of a program whose JSON text can become rows: each is
/// declared once and returns one query's text (or passes on what such a
/// function returns), and every use of it is a call read as rows or the
/// return of such a pass-through.
pub(crate) fn convertible_functions(texts: &[&str], schema: &Schema) -> HashMap<String, String> {
    let files: Vec<Vec<(String, usize)>> = texts
        .iter()
        .map(|t| {
            t.lines()
                .enumerate()
                .map(|(i, l)| (l.to_string(), i + 1))
                .collect()
        })
        .collect();
    let mut defined: HashMap<String, usize> = HashMap::new();
    let mut candidates: HashMap<String, String> = HashMap::new();
    let mut headers: Vec<(usize, usize)> = Vec::new();
    for (f, lines) in files.iter().enumerate() {
        for k in 0..lines.len() {
            if let Some((_, name)) = function_header(lines, k) {
                *defined.entry(qualify(lines, k, &name)).or_default() += 1;
                headers.push((f, k));
                if let Some((name, _, sql, _)) = query_function(lines, k) {
                    candidates.insert(name, sql);
                }
            }
        }
    }
    candidates.retain(|name, _| defined.get(name) == Some(&1));
    // Pass-throughs, to any depth: (file, return line) → the pass-through.
    let mut passes: HashMap<(usize, usize), (String, String)> = HashMap::new();
    loop {
        let mut added = false;
        for &(f, k) in &headers {
            let found =
                pass_through(&files[f], k, &candidates).map(|(n, r, c)| (n, r, c.to_string()));
            if let Some((name, ret, called)) = found {
                if defined.get(&name) == Some(&1) && !candidates.contains_key(&name) {
                    let sql = candidates[&called].clone();
                    candidates.insert(name.clone(), sql);
                    passes.insert((f, ret), (name, called));
                    added = true;
                }
            }
        }
        if !added {
            break;
        }
    }
    // Drop every function with a use that is not read as rows, until none
    // is left (a dropped pass-through drops what it passes on).
    loop {
        let mut blocked: Vec<String> = passes
            .values()
            .filter(|(g, called)| candidates.contains_key(g) && !candidates.contains_key(called))
            .map(|(g, _)| g.clone())
            .collect();
        for (f, lines) in files.iter().enumerate() {
            for k in 0..lines.len() {
                for (name, sql) in &candidates {
                    if !contains_word(&lines[k].0, method(name)) || headers.contains(&(f, k)) {
                        continue;
                    }
                    let passed_on = passes
                        .get(&(f, k))
                        .is_some_and(|(g, called)| called == name && candidates.contains_key(g));
                    if passed_on {
                        continue;
                    }
                    // Which function the line calls, when it is a whole
                    // declaration or return value.
                    let code = code_of(&lines[k].0);
                    let value = declaration(code)
                        .map(|(_, _, v)| v)
                        .or_else(|| code.strip_prefix("return "));
                    let called = value.and_then(|v| called_key(lines, k, v));
                    if called.as_ref().is_some_and(|c| c != name)
                        && !lines[k].0.matches(method(name)).nth(1).is_some()
                    {
                        // Another class's function of the same name.
                        continue;
                    }
                    let read = call_site(lines, k, &candidates)
                        .filter(|(_, n)| n == name)
                        .and_then(|(var, _)| rewrite_reads(lines, k, &var, sql, schema))
                        .is_some();
                    if !read {
                        blocked.push(name.clone());
                    }
                }
            }
        }
        if blocked.is_empty() {
            break;
        }
        candidates.retain(|name, _| !blocked.contains(name));
    }
    candidates
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(src: &str) -> Vec<(String, usize)> {
        src.lines()
            .enumerate()
            .map(|(i, l)| (l.to_string(), i + 1))
            .collect()
    }

    fn schema() -> Schema {
        Schema::from_sources([
            "\t\tdb.execute:\n\t\t\tsql: \"CREATE TABLE IF NOT EXISTS users (id SERIAL PRIMARY KEY, email TEXT NOT NULL UNIQUE, password_hash TEXT NOT NULL, age INTEGER, balance NUMERIC(10,2), is_owner BOOLEAN NOT NULL DEFAULT false)\"\n\t\tdb.execute:\n\t\t\tsql: \"ALTER TABLE users ADD COLUMN IF NOT EXISTS created_on DATE NOT NULL DEFAULT CURRENT_DATE\"",
        ])
    }

    fn apply(src: &str, at: usize, var: &str, sql: &str) -> Option<String> {
        let l = lines(src);
        let edits = rewrite_reads(&l, at, var, sql, &schema())?;
        let mut out = Vec::new();
        for (k, (line, _)) in l.iter().enumerate() {
            match edits.iter().find(|(e, _)| *e == k) {
                Some((_, new)) => out.extend(new.iter().cloned()),
                None => out.push(line.clone()),
            }
        }
        Some(out.join("\n") + "\n")
    }

    #[test]
    fn schema_kinds() {
        let s = schema();
        assert_eq!(
            s.column("users", "id"),
            Some(Kind::Integer { not_null: true })
        );
        assert_eq!(s.column("users", "email"), Some(Kind::Text));
        assert_eq!(
            s.column("users", "age"),
            Some(Kind::Integer { not_null: false })
        );
        assert_eq!(s.column("users", "balance"), Some(Kind::Other));
        assert_eq!(s.column("users", "is_owner"), Some(Kind::Other));
        assert_eq!(s.column("users", "created_on"), Some(Kind::Text));
    }

    #[test]
    fn query_columns() {
        let s = schema();
        let q = parse_query("SELECT u.id, u.email AS mail, COUNT(*) AS n, x::text, CAST(age AS TEXT) AS a FROM users u WHERE u.id = $1").unwrap();
        assert_eq!(q.kind("id", &s), Kind::Integer { not_null: true });
        assert_eq!(q.kind("mail", &s), Kind::Text);
        assert_eq!(q.kind("n", &s), Kind::Integer { not_null: true });
        assert_eq!(q.kind("x", &s), Kind::Text);
        assert_eq!(q.kind("a", &s), Kind::Text);
        assert_eq!(q.kind("nope", &s), Kind::Other);
        assert!(!q.one_row);
        assert!(
            parse_query("SELECT COUNT(*) AS cnt FROM users WHERE is_owner = true")
                .unwrap()
                .one_row
        );
        assert!(
            parse_query("SELECT COALESCE(SUM(balance), 0)::text AS total FROM users")
                .unwrap()
                .one_row
        );
        assert!(
            !parse_query("SELECT COUNT(*) AS cnt FROM users GROUP BY age")
                .unwrap()
                .one_row
        );
        let r = parse_query(
            "INSERT INTO users (email) VALUES ($1) ON CONFLICT (email) DO NOTHING RETURNING id",
        )
        .unwrap();
        assert_eq!(r.kind("id", &s), Kind::Integer { not_null: true });
        let j = parse_query("SELECT o.age FROM users o LEFT JOIN users p ON p.id = o.id").unwrap();
        assert_eq!(j.kind("age", &s), Kind::Integer { not_null: false });
    }

    #[test]
    fn a_guarded_first_row_read_becomes_an_index() {
        let src = "\t\t\tstring rows = db.query(\"SELECT id, email FROM users WHERE email = $1 LIMIT 1\", \"[]\")\n\t\t\tinteger count = json.get(rows, \"data.count\").toInteger()\n\t\t\tif count < 1\n\t\t\t\treturn \"\"\n\t\t\tstring email = json.get(rows, \"data.rows.0.email\")\n\t\t\treturn json.get(rows, \"data.rows.0.id\")\n";
        let sql = "\"SELECT id, email FROM users WHERE email = $1 LIMIT 1\"";
        assert_eq!(
            apply(src, 0, "rows", sql).unwrap(),
            "\t\t\tstring rows = db.query(\"SELECT id, email FROM users WHERE email = $1 LIMIT 1\", \"[]\")\n\t\t\tinteger count = rows.length()\n\t\t\tif count < 1\n\t\t\t\treturn \"\"\n\t\t\tstring email = rows[0][\"email\"].asString() onError \"\"\n\t\t\treturn rows[0][\"id\"].asInteger().toString()\n"
        );
    }

    #[test]
    fn a_text_count_guard_counts_too() {
        let src = "\t\tstring rows = db.query(\"SELECT password_hash FROM users\", \"[]\")\n\t\tstring cnt = json.get(rows, \"data.count\")\n\t\tif cnt.toInteger() < 1\n\t\t\treturn \"\"\n\t\tstring h = json.get(rows, \"data.rows.0.password_hash\")\n";
        let out = apply(src, 0, "rows", "\"SELECT password_hash FROM users\"").unwrap();
        assert!(out.contains("\t\tstring cnt = rows.length().toString()\n"));
        assert!(out.contains("\t\tstring h = rows[0][\"password_hash\"].asString() onError \"\"\n"));
    }

    #[test]
    fn an_unguarded_row_read_stays() {
        let src = "\t\tstring rows = db.query(\"SELECT id FROM users\", \"[]\")\n\t\treturn json.get(rows, \"data.rows.0.id\")\n";
        assert!(apply(src, 0, "rows", "\"SELECT id FROM users\"").is_none());
        // A guard that does not return does not count.
        let src = "\t\tstring rows = db.query(\"SELECT id FROM users\", \"[]\")\n\t\tinteger n = json.get(rows, \"data.count\").toInteger()\n\t\tif n < 1\n\t\t\tprint(\"none\")\n\t\treturn json.get(rows, \"data.rows.0.id\")\n";
        assert!(apply(src, 0, "rows", "\"SELECT id FROM users\"").is_none());
        // Row 1 is not known to exist.
        let src = "\t\tstring rows = db.query(\"SELECT id FROM users\", \"[]\")\n\t\tinteger n = json.get(rows, \"data.count\").toInteger()\n\t\tif n < 1\n\t\t\treturn \"\"\n\t\treturn json.get(rows, \"data.rows.1.id\")\n";
        assert!(apply(src, 0, "rows", "\"SELECT id FROM users\"").is_none());
    }

    #[test]
    fn an_aggregate_row_always_exists() {
        let src = "\t\tstring r = db.query(\"SELECT COUNT(*) AS cnt FROM users\", \"[]\")\n\t\tinteger cnt = json.get(r, \"data.rows.0.cnt\").toInteger()\n";
        assert_eq!(
            apply(src, 0, "r", "\"SELECT COUNT(*) AS cnt FROM users\"").unwrap(),
            "\t\tstring r = db.query(\"SELECT COUNT(*) AS cnt FROM users\", \"[]\")\n\t\tinteger cnt = r[0][\"cnt\"].asInteger()\n"
        );
    }

    #[test]
    fn loop_reads_and_untyped_columns() {
        let src = "\t\tstring rows = db.query(\"SELECT id, balance, is_owner FROM users\", \"[]\")\n\t\tinteger n = json.get(rows, \"data.count\").toInteger()\n\t\titerate i in 0 to n - 1\n\t\t\tstring iStr = i.toString()\n\t\t\tstring b = json.get(rows, \"data.rows.\" + iStr + \".balance\")\n\t\t\tprint(json.get(rows, \"data.rows.\" + i.toString() + \".id\"))\n";
        assert_eq!(
            apply(src, 0, "rows", "\"SELECT id, balance, is_owner FROM users\"").unwrap(),
            "\t\tstring rows = db.query(\"SELECT id, balance, is_owner FROM users\", \"[]\")\n\t\tinteger n = rows.length()\n\t\titerate i in 0 to n - 1\n\t\t\tstring iStr = i.toString()\n\t\t\tstring b = rows[i][\"balance\"].asString() onError json.dataToText(rows[i][\"balance\"])\n\t\t\tif rows[i][\"balance\"] is none\n\t\t\t\tb = \"\"\n\t\t\tprint(rows[i][\"id\"].asInteger().toString())\n"
        );
        // An untyped column inside a larger expression stays.
        let src = "\t\tstring rows = db.query(\"SELECT balance FROM users\", \"[]\")\n\t\tinteger n = json.get(rows, \"data.count\").toInteger()\n\t\titerate i in 0 to n - 1\n\t\t\tprint(\"b\" + json.get(rows, \"data.rows.\" + i.toString() + \".balance\"))\n";
        assert!(apply(src, 0, "rows", "\"SELECT balance FROM users\"").is_none());
    }

    #[test]
    fn a_read_inside_an_expression_gets_parentheses() {
        let src = "\t\tstring rows = db.query(\"SELECT email FROM users\", \"[]\")\n\t\tif json.get(rows, \"data.count\") != \"0\"\n\t\t\tif json.get(rows, \"data.rows.0.email\") == \"a@b.c\"\n\t\t\t\treturn true\n";
        assert_eq!(
            apply(src, 0, "rows", "\"SELECT email FROM users\"").unwrap(),
            "\t\tstring rows = db.query(\"SELECT email FROM users\", \"[]\")\n\t\tif rows.length().toString() != \"0\"\n\t\t\tif (rows[0][\"email\"].asString() onError \"\") == \"a@b.c\"\n\t\t\t\treturn true\n"
        );
    }

    #[test]
    fn rows_passed_on_or_reassigned_stay() {
        let src =
            "\t\tstring rows = db.query(\"SELECT email FROM users\", \"[]\")\n\t\treturn rows\n";
        assert!(apply(src, 0, "rows", "\"SELECT email FROM users\"").is_none());
        let src =
            "\t\tstring rows = db.query(\"SELECT email FROM users\", \"[]\")\n\t\trows = \"\"\n";
        assert!(apply(src, 0, "rows", "\"SELECT email FROM users\"").is_none());
    }

    #[test]
    fn functions_returning_query_text_are_found_with_their_callers() {
        let logic = "class Users\n\tfunctions:\n\t\tpublic:\n\t\t\tstring listAll()\n\t\t\t\treturn db.query(\"SELECT id, email FROM users ORDER BY id\", \"[]\")\n\n\t\t\tstring passedOn()\n\t\t\t\treturn db.query(\"SELECT id FROM users\", \"[]\")\n";
        let page = "class Page\n\tfunctions:\n\t\tstring page()\n\t\t\tstring rows = Users().listAll()\n\t\t\tinteger n = json.get(rows, \"data.count\").toInteger()\n\t\t\tstring out = \"\"\n\t\t\titerate i in 0 to n - 1\n\t\t\t\tout = out + json.get(rows, \"data.rows.\" + i.toString() + \".email\")\n\t\t\treturn out\n\n\t\tstring other()\n\t\t\treturn \"ids: \" + Users().passedOn()\n";
        let s = schema();
        let found = convertible_functions(&[logic, page], &s);
        assert!(found.contains_key("Users.listAll"));
        assert!(!found.contains_key("Users.passedOn"));
    }

    #[test]
    fn pass_throughs_follow_the_function_they_pass_on() {
        let logic = "class Users\n\tfunctions:\n\t\tstring listAll()\n\t\t\treturn db.query(\"SELECT id, email FROM users\", \"[]\")\n";
        let part = "class UsersPart\n\tfunctions:\n\t\tstring everyone()\n\t\t\tinteger s = 0\n\t\t\treturn Users().listAll()\n";
        let page = "class Page\n\tfunctions:\n\t\tstring page()\n\t\t\tstring rows = UsersPart().everyone()\n\t\t\treturn json.get(rows, \"data.count\")\n";
        let s = schema();
        let found = convertible_functions(&[logic, part, page], &s);
        assert!(found.contains_key("Users.listAll") && found.contains_key("UsersPart.everyone"));
        // A use of the pass-through that is not read as rows drops both.
        let other = "class Other\n\tfunctions:\n\t\tstring text()\n\t\t\treturn \"x\" + UsersPart().everyone()\n";
        let found = convertible_functions(&[logic, part, page, other], &s);
        assert!(found.is_empty());
        // Another class's function of the same name is not a use.
        let same_name = "class Admin\n\tfunctions:\n\t\tstring listAll()\n\t\t\treturn \"none\"\n\n\t\tstring shown()\n\t\t\tstring all = Admin().listAll()\n\t\t\treturn \"<p>\" + all\n";
        let found = convertible_functions(&[logic, part, page, same_name], &s);
        assert!(found.contains_key("Users.listAll"));
    }

    #[test]
    fn an_insert_of_one_row_returns_one_row() {
        let src = "\t\tstring r = db.query(\"INSERT INTO users (email) VALUES ($1) RETURNING id\", \"[]\")\n\t\treturn json.get(r, \"data.rows.0.id\")\n";
        assert_eq!(
            apply(src, 0, "r", "\"INSERT INTO users (email) VALUES ($1) RETURNING id\"").unwrap(),
            "\t\tstring r = db.query(\"INSERT INTO users (email) VALUES ($1) RETURNING id\", \"[]\")\n\t\treturn r[0][\"id\"].asInteger().toString()\n"
        );
        let conflict = "\t\tstring r = db.query(\"INSERT INTO users (email) VALUES ($1) ON CONFLICT (email) DO NOTHING RETURNING id\", \"[]\")\n\t\treturn json.get(r, \"data.rows.0.id\")\n";
        assert!(apply(
            conflict,
            0,
            "r",
            "\"INSERT INTO users (email) VALUES ($1) ON CONFLICT (email) DO NOTHING RETURNING id\""
        )
        .is_none());
    }
}
