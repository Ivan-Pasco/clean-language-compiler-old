//! Rewrites for the data library's removed forms (Phase 5 slice 5.3,
//! foundation/convergence/decisions/04-libraries.md decision 4.3 and the
//! DAT-* recommendations of gaps/lib-data.md).
//!
//! frame.data's blocks are expanded by its plugin, so these rules work on
//! the text, outside string literals and comments. They run on a file that
//! uses the data library (a `libraries:` line naming `data`, the old
//! `plugins:` entry, a `data` block, or a file under `app/data/` or
//! `app/entities/`):
//!
//! - each one-class `data M:` block becomes the entity `class M` (its
//!   stored fields under `public:`, the generated key `integer? id`, every
//!   other field starting at its `default:` or zero value, as the old model
//!   did) and the data companion `data MData:`; in a project (a file under
//!   `app/`) they go to `app/entities/M.cln` and `app/data/MData.cln`
//!   (decision 4.3, DAT-01, DAT-02, DAT-03);
//! - `M.migrate()` / `m.migrate()` → removed, with a `migrate
//!   "000_create_<table>":` block that creates the table, unless a
//!   migration already creates it (DAT-31);
//! - `x.save()` / `x.delete()` → `Database.save(x)` / `Database.delete(x)`;
//!   `M.query(...)` → `M.data.query(...)` (DAT-22); `return find:` in a
//!   `queries:` method → `return M.find:`;
//! - on a variable of an entity type, `x.id == 0` → `x.id is none`,
//!   `x.id != 0` / `x.id > 0` → `x.id isnt none`, and another read of the
//!   key → `x.id!` (DAT-03);
//! - query clauses: `order:` / `include:` / `select:` / `where:` / `link:`
//!   written on one line → a block; `limit:` / `offset:` written as a block
//!   → one line; the `paginate:` / `cursor:` sub-blocks → their lines
//!   directly under the verb (DAT-13, DAT-14, DAT-17, DAT-18);
//! - `db.execute(...)`, `db.query(...)` read for its count, and
//!   `db.begin()` … `db.commit()` → the `db.execute:` / `db.query:` /
//!   `transaction:` blocks where the meaning is kept (`raw_sql`, DAT-26,
//!   DAT-27, DAT-36);
//! - the JSON text of `db.query(...)` read by column, also through a
//!   function that returns it → the rows and typed reads, where the rows
//!   exist and the value is written the way `json.get` gave it
//!   (`row_reads`, typed by the tables the program creates).
//!
//! To-dos (no safe rewrite): `join:` / `group:` / `having:` (a report class
//! with `db.queryAs`, DAT-38), the uses of the raw-SQL functions that
//! `raw_sql` leaves (a query's JSON text read by column or passed on, an
//! `UPDATE` / `DELETE` count that is used, `db.rollback`, `db.paginate`,
//! `db.cursorPage`), a `Database.*` call whose result is used (they return
//! nothing now, DAT-20), a `db.query:` read as text (it gives rows now,
//! DAT-26), and a `.migrate()` whose model is not declared where the rule
//! can see it.

mod raw_sql;
mod row_reads;

use super::engine::{Change, Todo};
use super::server::code_mask;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Rule id, as listed in `rules::RULES`.
pub const DATA: &str = "data-model";

/// The result of the data rules over one source text.
pub struct Rewrite {
    pub source: String,
    /// Original line of each line of `source` (0 for a line the rule added).
    pub origin: Vec<usize>,
    pub changes: Vec<Change>,
    pub todos: Vec<Todo>,
    /// Files the rule writes (an entity, a companion, a migration).
    pub new_files: Vec<(PathBuf, String)>,
    /// The file holds no code any more (its models moved out).
    pub remove: bool,
}

/// One stored field of an old data model.
#[derive(Debug, Clone)]
struct Field {
    ty: String,
    name: String,
    primary: bool,
    generated: bool,
    default: Option<String>,
    /// The `as "<column>"` column, when it differs from the name.
    column: Option<String>,
}

/// An old `data M:` block.
#[derive(Debug, Clone)]
struct Model {
    name: String,
    table: String,
    fields: Vec<Field>,
    /// Name of the key field.
    key: String,
    /// The key is generated (by the database, or a UUID).
    generated_key: bool,
    /// The block has no key field: the implicit `integer id`.
    implicit_key: bool,
    /// A `fields:` line has no type (`name required`): the block is left
    /// alone and reported.
    untyped_field: Option<String>,
    /// The bare-field form: field lines directly in the block, no
    /// `fields:` sub-block.
    bare: bool,
    query_names: Vec<String>,
    /// The `fields:` lines as written (trimmed), for `createTable`.
    field_lines: Vec<String>,
    /// The `indexes:` lines as written (trimmed).
    index_lines: Vec<String>,
    /// First line (0-based) of the comments above the block.
    comment_start: usize,
    /// The `data M:` line (0-based).
    header: usize,
    /// One past the block's last non-blank line.
    end: usize,
}

const QUERY_VERBS: &[&str] = &[
    "find",
    "first",
    "findOrFail",
    "count",
    "exists",
    "paginate",
    "cursor",
];

fn tabs(line: &str) -> usize {
    line.len() - line.trim_start_matches('\t').len()
}

fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn todo(line: usize, message: &str) -> Todo {
    Todo {
        line,
        rule: DATA.to_string(),
        message: message.to_string(),
    }
}

/// Whether the file uses the data library.
pub fn uses_data(source: &str, path: &str) -> bool {
    let p = path.replace('\\', "/");
    if p.contains("/app/data/")
        || p.starts_with("app/data/")
        || p.contains("/app/entities/")
        || p.starts_with("app/entities/")
    {
        return true;
    }
    source.lines().any(|line| {
        let t = line.trim_end();
        let uses_calls = t.contains("Database.")
            || t.contains("db.query")
            || t.contains("db.execute")
            || t.contains(".migrate()")
            || QUERY_VERBS.iter().any(|v| t.ends_with(&format!(".{v}:")));
        if t.starts_with(['\t', ' ']) {
            return t.contains("frame.data") || uses_calls;
        }
        uses_calls
            || (t.starts_with("libraries:")
                && t["libraries:".len()..]
                    .split(',')
                    .any(|n| n.trim() == "data"))
            || (t.starts_with("plugins:") && t.contains("frame.data"))
            || (t.starts_with("data ") && t.ends_with(':'))
    })
}

/// The project root of a file under `app/` (the folder holding `app`).
fn project_root(path: &str) -> Option<PathBuf> {
    let p = path.replace('\\', "/");
    if let Some(at) = p.find("/app/") {
        return Some(PathBuf::from(&p[..at]));
    }
    if p.starts_with("app/") {
        return Some(PathBuf::from("."));
    }
    None
}

/// `PascalCase` → `snake_case`.
fn snake(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// The plural frame.data gives a table name (`pluralize` in its source).
fn pluralize(word: &str) -> String {
    if word.ends_with('y')
        && !["ay", "ey", "iy", "oy", "uy"]
            .iter()
            .any(|e| word.ends_with(e))
    {
        return format!("{}ies", &word[..word.len() - 1]);
    }
    if word.ends_with('s')
        || word.ends_with('x')
        || word.ends_with('z')
        || word.ends_with("ch")
        || word.ends_with("sh")
    {
        return format!("{word}es");
    }
    format!("{word}s")
}

/// Split a field line into words, keeping a quoted string as one word.
fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_str = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if in_str {
            cur.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    cur.push(n);
                }
            } else if c == '"' {
                in_str = false;
            }
        } else if c == '"' {
            in_str = true;
            cur.push(c);
        } else if c.is_whitespace() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn parse_field(line: &str) -> Option<Field> {
    let mut w = words(line);
    if w.len() < 2 {
        return None;
    }
    // The transitional `name: type [pk] [auto] ...` form.
    if let Some(name) = w[0].strip_suffix(':') {
        let name = name.to_string();
        w[0] = w[1].clone();
        w[1] = name;
        for word in w.iter_mut().skip(2) {
            match word.as_str() {
                "pk" => *word = "primary".to_string(),
                "auto" => *word = "generated".to_string(),
                _ => {}
            }
        }
    }
    let mut field = Field {
        ty: w[0].clone(),
        name: w[1].clone(),
        primary: false,
        generated: false,
        default: None,
        column: None,
    };
    let mut i = 2;
    while i < w.len() {
        match w[i].as_str() {
            "primary" => field.primary = true,
            "generated" => field.generated = true,
            "default:" | "default" => {
                if let Some(v) = w.get(i + 1) {
                    field.default = Some(v.clone());
                    i += 1;
                }
            }
            "as" => {
                if let Some(v) = w.get(i + 1) {
                    field.column = Some(v.trim_matches('"').to_string());
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    Some(field)
}

/// The `data M:` blocks of the one-class form in `lines`. A block named
/// `<Entity>Data` is a data companion already and is left alone.
fn parse_models(lines: &[&str]) -> Vec<Model> {
    let mut models = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim_end();
        let Some(name) = t
            .strip_prefix("data ")
            .and_then(|r| r.strip_suffix(':'))
            .map(str::trim)
        else {
            i += 1;
            continue;
        };
        if name.is_empty()
            || !name.bytes().all(is_name_byte)
            || (name.len() > 4 && name.ends_with("Data"))
        {
            i += 1;
            continue;
        }
        let header = i;
        let mut comment_start = header;
        while comment_start > 0 && lines[comment_start - 1].trim_start().starts_with("//") {
            comment_start -= 1;
        }
        let mut end = header + 1;
        let mut j = header + 1;
        while j < lines.len() {
            let l = lines[j];
            if l.trim().is_empty() {
                j += 1;
                continue;
            }
            if !l.starts_with(['\t', ' ']) {
                break;
            }
            end = j + 1;
            j += 1;
        }
        let mut model = Model {
            name: name.to_string(),
            table: pluralize(&snake(name)),
            fields: Vec::new(),
            key: "id".to_string(),
            generated_key: true,
            implicit_key: false,
            untyped_field: None,
            bare: false,
            query_names: Vec::new(),
            field_lines: Vec::new(),
            index_lines: Vec::new(),
            comment_start,
            header,
            end,
        };
        // The bare-field form has field lines directly in the block.
        model.bare = !lines[header + 1..end].iter().any(|l| {
            let tr = l.trim();
            tabs(l) == 1 && (tr.ends_with(':') || tr.starts_with("table "))
        });
        let mut section = "";
        for l in &lines[header + 1..end] {
            let tr = l.trim();
            if tr.is_empty() || tr.starts_with("//") {
                continue;
            }
            if model.bare {
                section = "fields";
            } else if tabs(l) == 1 {
                if let Some(rest) = tr.strip_prefix("table ") {
                    model.table = rest.trim().trim_matches('"').to_string();
                    section = "";
                } else {
                    section = match tr {
                        "fields:" => "fields",
                        "indexes:" => "indexes",
                        "relations:" => "relations",
                        "queries:" => "queries",
                        _ => "",
                    };
                }
                continue;
            }
            match section {
                "fields" => {
                    let w = words(tr);
                    let untyped = w.len() < 2
                        || (!w[0].ends_with(':')
                            && [
                                "primary",
                                "generated",
                                "required",
                                "unique",
                                "default:",
                                "default",
                                "as",
                            ]
                            .contains(&w[1].as_str()));
                    if untyped {
                        model.untyped_field.get_or_insert_with(|| w[0].clone());
                        continue;
                    }
                    if let Some(f) = parse_field(tr) {
                        model.fields.push(f);
                        model.field_lines.push(tr.to_string());
                    }
                }
                "indexes" => model.index_lines.push(tr.to_string()),
                "queries" if tabs(l) == 2 => {
                    if let Some(open) = tr.find('(') {
                        if let Some(name) = tr[..open].split_whitespace().last() {
                            model.query_names.push(name.to_string());
                        }
                    }
                }
                _ => {}
            }
        }
        if let Some(pk) = model.fields.iter().find(|f| f.primary) {
            model.key = pk.name.clone();
            model.generated_key = pk.generated;
        } else if model.fields.iter().any(|f| f.name == "id") {
            model.key = "id".to_string();
            model.generated_key = true;
        } else {
            model.implicit_key = true;
        }
        models.push(model);
        i = end.max(header + 1);
    }
    models
}

/// The type the entity declares for a stored field.
fn entity_type(model: &Model, field: &Field) -> String {
    let mut t = match field.ty.as_str() {
        "datetime" | "date" | "text" | "uuid" | "json" => "string".to_string(),
        other => other.to_string(),
    };
    if field.name == model.key && model.generated_key && !t.ends_with('?') {
        t.push('?');
    }
    t
}

/// The entity class of a model, one tab per level.
fn entity_text(model: &Model) -> String {
    let mut out = format!("class {}\n\tpublic:\n", model.name);
    if model.implicit_key {
        out.push_str("\t\tinteger? id\n");
    }
    for field in &model.fields {
        let ty = entity_type(model, field);
        let start = if ty.ends_with('?') {
            None
        } else if let Some(d) = &field.default {
            Some(d.clone())
        } else {
            match ty.as_str() {
                "integer" => Some("0".to_string()),
                "number" => Some("0.0".to_string()),
                "string" => Some("\"\"".to_string()),
                "boolean" => Some("false".to_string()),
                _ => None,
            }
        };
        match start {
            Some(v) => out.push_str(&format!("\t\t{ty} {} = {v}\n", field.name)),
            None => out.push_str(&format!("\t\t{ty} {}\n", field.name)),
        }
    }
    out
}

/// The data companion of a model: the block with its new name, the
/// implicit key written out and the query verbs naming the entity.
fn companion_lines(model: &Model, lines: &[&str]) -> Vec<String> {
    let mut out = vec![format!("data {}Data:", model.name)];
    if model.bare {
        out.push("\tfields:".to_string());
        if model.implicit_key {
            out.push("\t\tinteger id primary generated".to_string());
        }
        for l in &lines[model.header + 1..model.end] {
            if l.trim().is_empty() {
                out.push(String::new());
            } else {
                out.push(format!("\t{l}"));
            }
        }
        return out;
    }
    for l in &lines[model.header + 1..model.end] {
        let mut line = l.to_string();
        let tr = l.trim();
        if tabs(l) == 1 {
            out.push(line);
            if tr == "fields:" && model.implicit_key {
                out.push("\t\tinteger id primary generated".to_string());
            }
            continue;
        }
        if let Some(rest) = tr.strip_prefix("return ") {
            if let Some(verb) = rest.strip_suffix(':') {
                if QUERY_VERBS.contains(&verb.trim()) {
                    let indent = &l[..l.len() - l.trim_start().len()];
                    line = format!("{indent}return {}.{}:", model.name, verb.trim());
                }
            }
        }
        out.push(line);
    }
    out
}

/// A Clean string literal holding `text`.
fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// The `migrate` block that creates a model's table, as `M.migrate()` did.
fn migration_text(model: &Model) -> String {
    let mut columns: Vec<String> = Vec::new();
    if model.implicit_key {
        columns.push(quoted("integer id primary generated"));
    }
    for line in &model.field_lines {
        columns.push(quoted(line));
    }
    let mut up = vec![format!(
        "\t\tcreateTable({}, {})",
        quoted(&model.table),
        columns.join(", ")
    )];
    for idx in &model.index_lines {
        let unique = idx.ends_with(" unique");
        let cols = idx.trim_end_matches(" unique").trim();
        let cols: Vec<String> = cols
            .trim_start_matches('(')
            .trim_end_matches(')')
            .split(',')
            .map(|c| {
                let c = c.trim();
                let column = model
                    .fields
                    .iter()
                    .find(|f| f.name == c)
                    .and_then(|f| f.column.clone())
                    .unwrap_or_else(|| c.to_string());
                quoted(&column)
            })
            .collect();
        up.push(format!(
            "\t\tcreateIndex({}, [{}]{})",
            quoted(&model.table),
            cols.join(", "),
            if unique { ", unique" } else { "" }
        ));
    }
    format!(
        "migrate \"000_create_{}\":\n\tup:\n{}\n\tdown:\n\t\tdropTable({})\n",
        model.table,
        up.join("\n"),
        quoted(&model.table)
    )
}

/// What the rule knows about the program a file belongs to.
#[derive(Debug, Clone, Default)]
struct Program {
    /// Every old model, by name.
    models: HashMap<String, Model>,
    /// Models whose table some file creates with `.migrate()`.
    migrated: HashSet<String>,
    /// Tables some `migrate` block already creates.
    created_tables: HashSet<String>,
    /// The tables' columns and the functions whose query text becomes rows.
    rows: row_reads::RowInfo,
}

thread_local! {
    /// Programs scanned in this run, by project root: the first scan sees
    /// the old forms before any file is rewritten.
    static PROGRAMS: RefCell<HashMap<PathBuf, Program>> = RefCell::new(HashMap::new());
}

fn collect_cln(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if !name.starts_with('.')
                && !["target", "node_modules", "dist", "output", "_backup"].contains(&name.as_str())
            {
                collect_cln(&path, out);
            }
        } else if name.ends_with(".cln") {
            out.push(path);
        }
    }
}

/// Model names and their variables a text creates tables for with
/// `.migrate()`.
fn migrated_models(text: &str, models: &HashSet<String>) -> HashSet<String> {
    let mut found = HashSet::new();
    let mut vars: HashMap<String, String> = HashMap::new();
    for line in text.lines() {
        let w: Vec<&str> = line.split_whitespace().collect();
        if w.len() >= 3 && models.contains(w[0]) && w[2] == "=" {
            vars.insert(w[1].to_string(), w[0].to_string());
        }
    }
    for line in text.lines() {
        let t = line.trim();
        if let Some(at) = t.find(".migrate()") {
            let head = &t[..at];
            let name = head
                .rsplit(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .next()
                .unwrap_or("");
            if models.contains(name) {
                found.insert(name.to_string());
            } else if let Some(m) = vars.get(name) {
                found.insert(m.clone());
            }
        }
    }
    found
}

/// Tables a text's `migrate` blocks create.
fn created_tables(text: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    for line in text.lines() {
        let t = line.trim();
        for prefix in [
            "createTable(\"",
            "\"CREATE TABLE IF NOT EXISTS ",
            "\"CREATE TABLE ",
        ] {
            if let Some(rest) = t.strip_prefix(prefix) {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() {
                    out.insert(name);
                }
            }
        }
    }
    out
}

fn scan_program(root: &Path) -> Program {
    let mut files = Vec::new();
    collect_cln(root, &mut files);
    let texts: Vec<String> = files
        .iter()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .collect();
    let mut program = Program::default();
    for text in &texts {
        let lines: Vec<&str> = text.lines().collect();
        for model in parse_models(&lines) {
            program.models.insert(model.name.clone(), model);
        }
        program.created_tables.extend(created_tables(text));
    }
    let names: HashSet<String> = program.models.keys().cloned().collect();
    for text in &texts {
        program.migrated.extend(migrated_models(text, &names));
    }
    program.rows = row_info(&texts.iter().map(|t| t.as_str()).collect::<Vec<_>>());
    program
}

fn row_info(texts: &[&str]) -> row_reads::RowInfo {
    let schema = row_reads::Schema::from_sources(texts.iter().copied());
    let functions = row_reads::convertible_functions(texts, &schema);
    row_reads::RowInfo { schema, functions }
}

/// What the row reads know for a file: its program's (a file under
/// `app/`, or one beside the `app` folder such as `main.cln`), or the
/// file's own.
fn row_info_for(source: &str, path: &str) -> row_reads::RowInfo {
    let root = project_root(path).or_else(|| {
        let parent = Path::new(path).parent()?;
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        parent.join("app").is_dir().then(|| parent.to_path_buf())
    });
    match root {
        Some(r) => program_for(&r).rows,
        None => row_info(&[source]),
    }
}

fn program_for(root: &Path) -> Program {
    let key = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    PROGRAMS.with(|p| {
        p.borrow_mut()
            .entry(key)
            .or_insert_with(|| scan_program(root))
            .clone()
    })
}

/// Whether the text has code besides `libraries:` / `import:` and comments.
fn has_code(lines: &[String]) -> bool {
    let mut in_import = false;
    for l in lines {
        let t = l.trim();
        if t.is_empty() || t.starts_with("//") {
            continue;
        }
        if !l.starts_with(['\t', ' ']) {
            in_import = t == "import:";
            if t.starts_with("libraries:") || in_import {
                continue;
            }
            return true;
        }
        if !in_import {
            return true;
        }
    }
    false
}

/// The rules over one file.
pub fn rewrite(source: &str, path: &str, only: Option<&str>) -> Rewrite {
    let unchanged = |source: &str| Rewrite {
        source: source.to_string(),
        origin: (1..=source.lines().count()).collect(),
        changes: Vec::new(),
        todos: Vec::new(),
        new_files: Vec::new(),
        remove: false,
    };
    if only.is_some_and(|r| r != DATA) {
        return unchanged(source);
    }
    if !uses_data(source, path) {
        // A caller of a function whose query text becomes rows.
        let info = row_info_for(source, path);
        let lines: Vec<(String, usize)> = source
            .lines()
            .enumerate()
            .map(|(i, l)| (l.to_string(), i + 1))
            .collect();
        let (out, changes, todos) = raw_sql::rewrite_query_functions(lines, &info);
        if changes.is_empty() && todos.is_empty() {
            return unchanged(source);
        }
        let mut text = out
            .iter()
            .map(|(l, _)| l.as_str())
            .collect::<Vec<_>>()
            .join("\n");
        if source.ends_with('\n') || !text.is_empty() {
            text.push('\n');
        }
        return Rewrite {
            source: text,
            origin: out.iter().map(|(_, o)| *o).collect(),
            changes,
            todos,
            new_files: Vec::new(),
            remove: false,
        };
    }
    let root = project_root(path);
    let lines: Vec<&str> = source.lines().collect();
    let own_models = parse_models(&lines);
    let program = match &root {
        Some(r) => program_for(r),
        None => {
            let mut p = Program::default();
            for m in &own_models {
                p.models.insert(m.name.clone(), m.clone());
            }
            p.created_tables = created_tables(source);
            let names: HashSet<String> = p.models.keys().cloned().collect();
            p.migrated = migrated_models(source, &names);
            p.rows = row_info_for(source, path);
            p
        }
    };
    let mut changes = Vec::new();
    let mut todos = Vec::new();
    let mut new_files = Vec::new();

    // 1. Split the one-class blocks.
    let mut out: Vec<(String, usize)> = Vec::new();
    let mut appended: Vec<String> = Vec::new();
    let mut i = 0;
    let mut moved_any = false;
    while i < lines.len() {
        let Some(model) = own_models.iter().find(|m| m.comment_start == i) else {
            out.push((lines[i].to_string(), i + 1));
            i += 1;
            continue;
        };
        if let Some(field) = &model.untyped_field {
            todos.push(todo(
                model.header + 1,
                &format!("data {}: field `{field}` has no type — write the type first (DATA028), then run cln migrate again to split the block into the entity `class {}` and the companion `data {}Data:`", model.name, model.name, model.name),
            ));
            for (k, line) in lines.iter().enumerate().take(model.end).skip(i) {
                out.push((line.to_string(), k + 1));
            }
            i = model.end;
            continue;
        }
        let comments: Vec<String> = lines[model.comment_start..model.header]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let entity = entity_text(model);
        let companion = companion_lines(model, &lines);
        changes.push(Change {
            line: model.header + 1,
            rule: DATA,
            before: format!("data {}:", model.name),
            after: format!("class {} + data {}Data:", model.name, model.name),
        });
        let migrate = program.migrated.contains(&model.name)
            && !program.created_tables.contains(&model.table);
        match &root {
            Some(r) => {
                let mut entity_file = comments.join("\n");
                if !entity_file.is_empty() {
                    entity_file.push('\n');
                }
                entity_file.push_str(&entity);
                new_files.push((
                    r.join("app/entities").join(format!("{}.cln", model.name)),
                    entity_file,
                ));
                new_files.push((
                    r.join("app/data").join(format!("{}Data.cln", model.name)),
                    format!("libraries: data\n\n{}\n", companion.join("\n")),
                ));
                if migrate {
                    new_files.push((
                        r.join("app/data/migrations")
                            .join(format!("000_create_{}.cln", model.table)),
                        format!("libraries: data\n\n{}", migration_text(model)),
                    ));
                }
                moved_any = true;
            }
            None => {
                for c in comments {
                    out.push((c, 0));
                }
                for l in entity.lines() {
                    out.push((l.to_string(), 0));
                }
                out.push((String::new(), 0));
                for l in companion {
                    out.push((l, 0));
                }
                if migrate {
                    appended.push(migration_text(model));
                }
            }
        }
        i = model.end;
    }
    if !appended.is_empty() {
        while out.last().is_some_and(|(l, _)| l.trim().is_empty()) {
            out.pop();
        }
        for block in appended {
            out.push((String::new(), 0));
            for l in block.lines() {
                out.push((l.to_string(), 0));
            }
        }
    }

    // 2. The raw-SQL functions that have a block with the same meaning.
    let (out, mut raw_changes) = raw_sql::rewrite(out, &program.rows);
    let (mut out, fn_changes, fn_todos) = raw_sql::rewrite_query_functions(out, &program.rows);
    raw_changes.extend(fn_changes);
    todos.extend(fn_todos);
    if !raw_changes.is_empty() {
        if let Some(change) = raw_sql::ensure_data_library(&mut out) {
            changes.push(change);
        }
    }
    changes.extend(raw_changes);

    // 3. Line rewrites.
    let model_names: HashSet<String> = program.models.keys().cloned().collect();
    let entity_vars = entity_variables(&out, &program);
    let mut result: Vec<(String, usize)> = Vec::new();
    let mut idx = 0;
    while idx < out.len() {
        let (line, origin) = out[idx].clone();
        let report_line = if origin == 0 { 0 } else { origin };
        // `.migrate()` statements go away.
        let t = line.trim();
        if t.ends_with(".migrate()")
            && !t.contains('=')
            && !t.starts_with("return")
            && !t.starts_with("//")
        {
            let head = t.trim_end_matches(".migrate()");
            let is_model = model_names.contains(head)
                || entity_vars
                    .get(head)
                    .is_some_and(|m| model_names.contains(m));
            if is_model {
                changes.push(Change {
                    line: report_line,
                    rule: DATA,
                    before: t.to_string(),
                    after: "(removed: the table comes from a migrate block)".to_string(),
                });
                // A comment above the call that names `.migrate()` goes too.
                while result.last().is_some_and(|(l, _)| {
                    l.trim_start().starts_with("//") && l.contains(".migrate()")
                }) {
                    result.pop();
                }
                // `M m = M()` used only for the migrate() goes too.
                if !model_names.contains(head) {
                    let uses = out.iter().filter(|(l, _)| contains_word(l, head)).count();
                    if uses == 2 {
                        if let Some(pos) = result.iter().rposition(|(l, _)| {
                            let w: Vec<&str> = l.split_whitespace().collect();
                            w.len() >= 3 && w[1] == head && w[2] == "="
                        }) {
                            result.remove(pos);
                        }
                    }
                }
                idx += 1;
                continue;
            }
            todos.push(todo(
                report_line,
                &format!("`{t}`: tables are created by `migrate` blocks now (DAT-31); write one for this table and remove the call"),
            ));
        } else if code_contains(&line, ".migrate()") {
            todos.push(todo(
                report_line,
                "`.migrate()` was removed: tables are created by `migrate` blocks (DAT-31); write one and remove the call",
            ));
        }
        let mut new_line = line.clone();
        // A manifest's `shared:` folders that hold app/data hold the
        // entities too (decision 4.3: app/entities/).
        if t.starts_with("shared:") && t.contains("app/data") && !t.contains("app/entities") {
            new_line = if new_line.contains("app/data/") {
                new_line.replacen("app/data/", "app/data/, app/entities/", 1)
            } else {
                new_line.replacen("app/data", "app/data, app/entities", 1)
            };
        }
        new_line = rewrite_calls(&new_line, &program, &entity_vars);
        new_line = rewrite_keys(&new_line, &program, &entity_vars);
        for (pattern, message) in [
            ("db.query(", "`db.query(sql, params)` was removed: use a `db.query:` block, which gives the rows as list<pairs<string, any>> (DAT-26)"),
            ("db.begin(", "`db.begin()` was removed: put the writes in a `transaction:` block (DAT-36)"),
            ("db.commit(", "`db.commit()` was removed: a `transaction:` block commits at its end (DAT-36)"),
            ("db.rollback(", "`db.rollback()` was removed: an error inside a `transaction:` block rolls it back (DAT-36)"),
            ("db.paginate(", "`db.paginate(...)` was removed: use an `<Entity>.paginate:` query"),
            ("db.cursorPage(", "`db.cursorPage(...)` was removed: use an `<Entity>.cursor:` query"),
        ] {
            if code_contains(&new_line, pattern) {
                todos.push(todo(report_line, message));
            }
        }
        if code_contains(&new_line, "db.execute(") {
            match execute_block(&new_line) {
                Some(block) => {
                    changes.push(Change {
                        line: report_line,
                        rule: DATA,
                        before: new_line.trim().to_string(),
                        after: block.join(" ⏎ "),
                    });
                    let indent = &new_line[..new_line.len() - new_line.trim_start().len()];
                    for (k, b) in block.into_iter().enumerate() {
                        result.push((format!("{indent}{b}"), if k == 0 { origin } else { 0 }));
                    }
                    idx += 1;
                    continue;
                }
                None => todos.push(todo(
                    report_line,
                    "`db.execute(sql, params)` was removed: write a `db.execute:` block with `sql:` and `params:` (a list literal); it returns nothing and raises on failure, so a caller that read the affected row count needs another way to know it (DAT-27)",
                )),
            }
        }
        // `if not Database.save(x)` + a block without `else`: the block
        // runs when the save fails.
        if let Some(call) = new_line.trim().strip_prefix("if not ").filter(|c| {
            (c.starts_with("Database.save(") || c.starts_with("Database.saveAll("))
                && c.ends_with(')')
        }) {
            let ind = tabs(&new_line);
            let next = out[idx + 1..]
                .iter()
                .map(|(l, _)| l)
                .find(|l| !l.trim().is_empty() && tabs(l) <= ind);
            if !next.is_some_and(|l| l.trim_start().starts_with("else")) {
                let indent = "\t".repeat(ind);
                changes.push(Change {
                    line: report_line,
                    rule: DATA,
                    before: new_line.trim().to_string(),
                    after: format!("{call} onError:"),
                });
                result.push((format!("{indent}{call} onError:"), origin));
                idx += 1;
                continue;
            }
        }
        // `boolean ok = Database.save(x) onError false`: the flag is set
        // the same way with the call as a statement.
        if let Some((flag, call)) = saved_flag(&new_line) {
            let indent = new_line[..new_line.len() - new_line.trim_start().len()].to_string();
            changes.push(Change {
                line: report_line,
                rule: DATA,
                before: new_line.trim().to_string(),
                after: format!("boolean {flag} = true ⏎ {call} onError: ⏎ {flag} = false"),
            });
            result.push((format!("{indent}boolean {flag} = true"), origin));
            result.push((format!("{indent}{call} onError:"), 0));
            result.push((format!("{indent}\t{flag} = false"), 0));
            idx += 1;
            continue;
        }
        for name in [
            "Database.save(",
            "Database.delete(",
            "Database.deleteOrFail(",
            "Database.saveAll(",
            "Database.deleteAll(",
        ] {
            if code_contains(&new_line, name) && !is_statement_call(&new_line, name) {
                todos.push(todo(
                    report_line,
                    &format!("`{}...)` returns nothing now and raises on failure (DAT-20): use it as a statement and handle the failure with onError", name),
                ));
            }
        }
        if t.starts_with("string ") && t.ends_with("db.query:") {
            todos.push(todo(
                report_line,
                "`db.query:` gives the rows as list<pairs<string, any>> now, not JSON text (DAT-26)",
            ));
        }
        if new_line != line {
            changes.push(Change {
                line: report_line,
                rule: DATA,
                before: line.trim().to_string(),
                after: new_line.trim().to_string(),
            });
        }
        result.push((new_line, origin));
        idx += 1;
    }

    // 4. Query clauses.
    let (result, clause_changes, clause_todos) = rewrite_clauses(result);
    changes.extend(clause_changes);
    todos.extend(clause_todos);

    let remove = moved_any && !has_code(&result.iter().map(|(l, _)| l.clone()).collect::<Vec<_>>());
    let mut text: String = result
        .iter()
        .map(|(l, _)| l.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    if source.ends_with('\n') || !text.is_empty() {
        text.push('\n');
    }
    if changes.is_empty() && todos.is_empty() && new_files.is_empty() {
        return unchanged(source);
    }
    Rewrite {
        source: text,
        origin: result.iter().map(|(_, o)| *o).collect(),
        changes,
        todos,
        new_files,
        remove,
    }
}

/// Whether `word` occurs in the code of `line` as a whole name.
fn contains_word(line: &str, word: &str) -> bool {
    let mask = code_mask(line);
    let bytes = line.as_bytes();
    let mut from = 0;
    while let Some(rel) = line[from..].find(word) {
        let at = from + rel;
        from = at + 1;
        let end = at + word.len();
        if mask[at]
            && (at == 0 || !is_name_byte(bytes[at - 1]))
            && (end >= bytes.len() || !is_name_byte(bytes[end]))
        {
            return true;
        }
    }
    false
}

/// Whether `pattern` occurs in the code (not a string or comment) of `line`.
fn code_contains(line: &str, pattern: &str) -> bool {
    let mask = code_mask(line);
    let mut from = 0;
    while let Some(rel) = line[from..].find(pattern) {
        let at = from + rel;
        if mask[at] && (at == 0 || !is_name_byte(line.as_bytes()[at - 1])) {
            return true;
        }
        from = at + 1;
    }
    false
}

/// `boolean <flag> = Database.save(...) onError false` (or `deleteOrFail`,
/// `saveAll`): the flag and the call.
fn saved_flag(line: &str) -> Option<(String, String)> {
    let t = line.trim();
    let rest = t.strip_prefix("boolean ")?;
    let (flag, value) = rest.split_once(" = ")?;
    if !flag.bytes().all(is_name_byte) {
        return None;
    }
    let call = value.strip_suffix(" onError false")?;
    if ![
        "Database.save(",
        "Database.deleteOrFail(",
        "Database.saveAll(",
    ]
    .iter()
    .any(|p| call.starts_with(p))
        || !call.ends_with(')')
    {
        return None;
    }
    Some((flag.to_string(), call.to_string()))
}

/// Whether the `name...)` call on `line` is the whole statement.
fn is_statement_call(line: &str, name: &str) -> bool {
    let code_end = super::server::comment_start(line).unwrap_or(line.len());
    let t = line[..code_end].trim();
    t.starts_with(name) && (t.ends_with(')') || t.ends_with("onError:") || t.contains(") onError"))
}

/// Variables of an entity type in the text (`User u`, `User? found`,
/// `list<User> users` → iterate variables, parameters): name → entity.
fn entity_variables(lines: &[(String, usize)], program: &Program) -> HashMap<String, String> {
    let mut vars: HashMap<String, String> = HashMap::new();
    let mut lists: HashMap<String, String> = HashMap::new();
    for (line, _) in lines {
        let mask = code_mask(line);
        let code: String = line
            .char_indices()
            .map(|(i, c)| {
                if mask.get(i).copied().unwrap_or(false) {
                    c
                } else {
                    ' '
                }
            })
            .collect();
        let tokens: Vec<&str> = code
            .split(|c: char| c.is_whitespace() || c == '(' || c == ',' || c == ')')
            .filter(|s| !s.is_empty())
            .collect();
        for w in tokens.windows(2) {
            let ty = w[0].trim_end_matches('?');
            let name = w[1];
            if !name.bytes().all(is_name_byte) || name.is_empty() {
                continue;
            }
            if program.models.contains_key(ty) {
                vars.insert(name.to_string(), ty.to_string());
            } else if let Some(inner) = ty.strip_prefix("list<").and_then(|r| r.strip_suffix('>')) {
                if program.models.contains_key(inner) {
                    lists.insert(name.to_string(), inner.to_string());
                }
            }
        }
        if let Some(rest) = code.trim().strip_prefix("iterate ") {
            let w: Vec<&str> = rest.split_whitespace().collect();
            if w.len() >= 3 && w[1] == "in" {
                if let Some(m) = lists.get(w[2]) {
                    vars.insert(w[0].to_string(), m.clone());
                }
            }
        }
    }
    vars
}

/// `x.save()` → `Database.save(x)`, `x.delete()` → `Database.delete(x)`,
/// `M.query(...)` → `M.data.query(...)`.
fn rewrite_calls(line: &str, program: &Program, vars: &HashMap<String, String>) -> String {
    let mut out = line.to_string();
    for (method, service) in [
        (".save()", "Database.save"),
        (".delete()", "Database.delete"),
    ] {
        loop {
            let mask = code_mask(&out);
            let Some(at) = out.match_indices(method).map(|(i, _)| i).find(|&i| mask[i]) else {
                break;
            };
            let head_start = out[..at]
                .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .map(|p| p + 1)
                .unwrap_or(0);
            let name = &out[head_start..at];
            if name.is_empty() || !vars.contains_key(name) {
                break;
            }
            let replacement = format!("{service}({name})");
            out.replace_range(head_start..at + method.len(), &replacement);
        }
    }
    // A query called on a variable of the model: through the entity name.
    for (var, model) in vars {
        let Some(info) = program.models.get(model) else {
            continue;
        };
        for query in &info.query_names {
            let pattern = format!("{var}.{query}(");
            let new = format!("{model}.data.{query}(");
            let mut from = 0;
            while let Some(rel) = out[from..].find(&pattern) {
                let at = from + rel;
                let mask = code_mask(&out);
                if mask[at]
                    && (at == 0
                        || !(is_name_byte(out.as_bytes()[at - 1])
                            || out.as_bytes()[at - 1] == b'.'))
                {
                    out.replace_range(at..at + pattern.len(), &new);
                    from = at + new.len();
                } else {
                    from = at + 1;
                }
            }
        }
    }
    for (model, info) in &program.models {
        for query in &info.query_names {
            let pattern = format!("{model}.{query}(");
            let new = format!("{model}.data.{query}(");
            let mut from = 0;
            while let Some(rel) = out[from..].find(&pattern) {
                let at = from + rel;
                let mask = code_mask(&out);
                if mask[at] && (at == 0 || !is_name_byte(out.as_bytes()[at - 1])) {
                    out.replace_range(at..at + pattern.len(), &new);
                    from = at + new.len();
                } else {
                    from = at + 1;
                }
            }
        }
    }
    out
}

/// The key of an entity variable: `x.id == 0` → `x.id is none`,
/// `x.id != 0` / `x.id > 0` → `x.id isnt none`, other reads → `x.id!`.
fn rewrite_keys(line: &str, program: &Program, vars: &HashMap<String, String>) -> String {
    let mut out = line.to_string();
    for (var, model) in vars {
        let Some(info) = program.models.get(model) else {
            continue;
        };
        if !info.generated_key {
            continue;
        }
        for access in [
            format!("{var}.{}", info.key),
            format!("{var}!.{}", info.key),
        ] {
            let mut from = 0;
            while let Some(rel) = out[from..].find(&access) {
                let at = from + rel;
                let end = at + access.len();
                let mask = code_mask(&out);
                let bytes = out.as_bytes();
                if !mask[at]
                    || (at > 0 && (is_name_byte(bytes[at - 1]) || bytes[at - 1] == b'.'))
                    || (end < bytes.len() && (is_name_byte(bytes[end]) || bytes[end] == b'!'))
                {
                    from = at + 1;
                    continue;
                }
                let rest = &out[end..];
                let trimmed = rest.trim_start();
                let gap = rest.len() - trimmed.len();
                let (replacement, consumed) = if let Some(r) =
                    ["== 0", "<= 0", "== \"\""].iter().find(|p| {
                        trimmed.starts_with(*p)
                            && !trimmed[p.len()..].starts_with(|c: char| c.is_ascii_digit())
                    }) {
                    (format!("{access} is none"), gap + r.len())
                } else if let Some(r) = ["!= 0", "> 0", "!= \"\""].iter().find(|p| {
                    trimmed.starts_with(*p)
                        && !trimmed[p.len()..].starts_with(|c: char| c.is_ascii_digit())
                }) {
                    (format!("{access} isnt none"), gap + r.len())
                } else if trimmed.starts_with("is ")
                    || trimmed.starts_with("isnt ")
                    || (trimmed.starts_with('=') && !trimmed.starts_with("=="))
                {
                    from = end;
                    continue;
                } else {
                    (format!("{access}!"), 0)
                };
                out.replace_range(at..end + consumed, &replacement);
                from = at + replacement.len();
            }
        }
    }
    out
}

/// `db.execute(sql, "[]")` / `db.execute(sql, json.dataToText([...]))` as a
/// statement → the lines of a `db.execute:` block (one tab deeper for the
/// clauses); `None` when it is not one of those.
fn execute_block(line: &str) -> Option<Vec<String>> {
    let t = line.trim();
    let inner = t.strip_prefix("db.execute(")?.strip_suffix(')')?;
    let mask = code_mask(inner);
    let mut depth = 0;
    let mut split = None;
    for (i, c) in inner.bytes().enumerate() {
        if !mask[i] {
            continue;
        }
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b',' if depth == 0 => {
                split = Some(i);
                break;
            }
            _ => {}
        }
    }
    let (sql, params) = match split {
        Some(i) => (inner[..i].trim(), inner[i + 1..].trim()),
        None => (inner.trim(), "\"[]\""),
    };
    let mut block = vec!["db.execute:".to_string(), format!("\tsql: {sql}")];
    match params {
        "\"[]\"" | "\"\"" => {}
        p => {
            let list = p
                .strip_prefix("json.dataToText(")
                .and_then(|r| r.strip_suffix(')'))
                .filter(|l| l.starts_with('[') && l.ends_with(']'))?;
            block.push(format!("\tparams: {list}"));
        }
    }
    Some(block)
}

/// The clause rules inside query blocks (`<X>.<verb>:` followed by deeper
/// lines).
fn rewrite_clauses(lines: Vec<(String, usize)>) -> (Vec<(String, usize)>, Vec<Change>, Vec<Todo>) {
    let mut out: Vec<(String, usize)> = Vec::new();
    let mut changes = Vec::new();
    let mut todos = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let (line, origin) = lines[i].clone();
        out.push((line.clone(), origin));
        i += 1;
        let t = line.trim_end();
        let trimmed = t.trim_start();
        let is_query = QUERY_VERBS
            .iter()
            .any(|v| t.ends_with(&format!(".{v}:")) || trimmed == format!("return {v}:"));
        if !is_query {
            continue;
        }
        let base = tabs(&line) + 1;
        // The body: following lines deeper than the query line.
        let mut end = i;
        while end < lines.len() && (lines[end].0.trim().is_empty() || tabs(&lines[end].0) >= base) {
            end += 1;
        }
        while end > i && lines[end - 1].0.trim().is_empty() {
            end -= 1;
        }
        let body: Vec<(String, usize)> = lines[i..end].to_vec();
        let mut j = 0;
        while j < body.len() {
            let (bl, bo) = body[j].clone();
            let bt = bl.trim();
            if tabs(&bl) != base || bt.is_empty() {
                out.push((bl, bo));
                j += 1;
                continue;
            }
            let indent = "\t".repeat(base);
            let (name, value) = match bt.split_once(':') {
                Some((n, v)) => (n.trim(), v.trim()),
                None => (bt, ""),
            };
            match name {
                "join" | "group" | "having" => {
                    todos.push(todo(
                        bo,
                        &format!("`{name}:` was removed: a query that joins under an alias or groups rows belongs in a report class with db.queryAs (DAT-38)"),
                    ));
                    out.push((bl, bo));
                    j += 1;
                }
                "order" | "include" | "select" | "where" | "link" if !value.is_empty() => {
                    out.push((format!("{indent}{name}:"), bo));
                    let entries: Vec<String> = if name == "where" || name == "link" {
                        vec![value.to_string()]
                    } else {
                        value
                            .split(',')
                            .map(|e| e.trim().to_string())
                            .filter(|e| !e.is_empty())
                            .collect()
                    };
                    for e in &entries {
                        out.push((format!("{indent}\t{e}"), 0));
                    }
                    changes.push(Change {
                        line: bo,
                        rule: DATA,
                        before: bt.to_string(),
                        after: format!("{name}: ⏎ {}", entries.join(" ⏎ ")),
                    });
                    j += 1;
                }
                "limit" | "offset" | "page" | "perPage" | "after" | "by" if value.is_empty() => {
                    // The value on the next, deeper line.
                    let next = body.get(j + 1).filter(|(n, _)| tabs(n) > base);
                    match next {
                        Some((n, _)) => {
                            let v = n.trim();
                            out.push((format!("{indent}{name}: {v}"), bo));
                            changes.push(Change {
                                line: bo,
                                rule: DATA,
                                before: format!("{name}: ⏎ {v}"),
                                after: format!("{name}: {v}"),
                            });
                            j += 2;
                        }
                        None => {
                            out.push((bl, bo));
                            j += 1;
                        }
                    }
                }
                "paginate" | "cursor" if value.is_empty() => {
                    // Flatten the sub-block.
                    changes.push(Change {
                        line: bo,
                        rule: DATA,
                        before: format!("{name}:"),
                        after: format!("(its lines directly under the {name}: query)"),
                    });
                    j += 1;
                    while j < body.len() && (body[j].0.trim().is_empty() || tabs(&body[j].0) > base)
                    {
                        let (cl, co) = body[j].clone();
                        let mut moved = cl.strip_prefix('\t').unwrap_or(&cl).to_string();
                        // The old sub-block also took `page 3` without a colon.
                        let mt = moved.trim_start().to_string();
                        let ind = moved[..moved.len() - mt.len()].to_string();
                        for key in ["page", "perPage", "after", "by"] {
                            if let Some(v) = mt.strip_prefix(&format!("{key} ")) {
                                moved = format!("{ind}{key}: {}", v.trim());
                            }
                        }
                        out.push((moved, co));
                        j += 1;
                    }
                }
                _ => {
                    out.push((bl, bo));
                    j += 1;
                }
            }
        }
        i = end;
    }
    (out, changes, todos)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str) -> Rewrite {
        rewrite(src, "/tmp/single/main.cln", None)
    }

    #[test]
    fn a_one_class_model_becomes_an_entity_and_a_companion() {
        let src = "libraries: data\n\nstart:\n\tUser.migrate()\n\tUser u = User()\n\tu.email = \"a\"\n\tu.save()\n\tprint(u.id)\n\tif u.id == 0\n\t\tprint(\"unsaved\")\n\tUser? f = User.findByEmail(\"a\")\n\n// A user.\ndata User:\n\ttable \"users\"\n\tfields:\n\t\tinteger id primary generated\n\t\tstring email required unique\n\t\tinteger visits default: 3\n\tqueries:\n\t\tUser? findByEmail(string e)\n\t\t\treturn first:\n\t\t\t\twhere:\n\t\t\t\t\temail == e\n";
        let r = run(src);
        let out = &r.source;
        assert!(!out.contains("User.migrate()"), "{out}");
        assert!(out.contains("\tDatabase.save(u)\n"), "{out}");
        assert!(out.contains("\tprint(u.id!)\n"), "{out}");
        assert!(out.contains("\tif u.id is none\n"), "{out}");
        assert!(out.contains("User.data.findByEmail(\"a\")"), "{out}");
        assert!(out.contains("// A user.\nclass User\n\tpublic:\n\t\tinteger? id\n\t\tstring email = \"\"\n\t\tinteger visits = 3\n"), "{out}");
        assert!(out.contains("data UserData:\n\ttable \"users\"\n"), "{out}");
        assert!(out.contains("\t\t\treturn User.first:\n"), "{out}");
        assert!(out.contains("migrate \"000_create_users\":\n\tup:\n\t\tcreateTable(\"users\", \"integer id primary generated\", \"string email required unique\", \"integer visits default: 3\")\n\tdown:\n\t\tdropTable(\"users\")\n"), "{out}");
        assert!(r.todos.is_empty(), "{:?}", r.todos);
    }

    #[test]
    fn the_bare_field_form_gets_a_fields_block() {
        let src = "libraries: data\n\ndata Page:\n\tinteger id\n\tstring slug\n";
        let r = run(src);
        assert!(
            r.source
                .contains("class Page\n\tpublic:\n\t\tinteger? id\n\t\tstring slug = \"\"\n"),
            "{}",
            r.source
        );
        assert!(
            r.source
                .contains("data PageData:\n\tfields:\n\t\tinteger id\n\t\tstring slug\n"),
            "{}",
            r.source
        );
    }

    #[test]
    fn a_companion_is_left_alone() {
        let src = "libraries: data\n\nclass User\n\tpublic:\n\t\tinteger? id\n\ndata UserData:\n\tfields:\n\t\tinteger id primary generated\n";
        let r = run(src);
        assert_eq!(r.source, src);
        assert!(r.changes.is_empty());
    }

    #[test]
    fn query_clauses_follow_the_one_line_rule() {
        let src = "libraries: data\n\nstart:\n\tlist<Item> xs = Item.find:\n\t\torder: name desc, id\n\t\tinclude: tags\n\t\tlimit:\n\t\t\t5\n\tPagedResult<Item> p = Item.paginate:\n\t\twhere:\n\t\t\tid > 0\n\t\tpaginate:\n\t\t\tpage: 2\n\t\t\tperPage: 10\n";
        let r = run(src);
        let out = &r.source;
        assert!(
            out.contains("\t\torder:\n\t\t\tname desc\n\t\t\tid\n"),
            "{out}"
        );
        assert!(out.contains("\t\tinclude:\n\t\t\ttags\n"), "{out}");
        assert!(out.contains("\t\tlimit: 5\n"), "{out}");
        assert!(
            out.contains("\t\twhere:\n\t\t\tid > 0\n\t\tpage: 2\n\t\tperPage: 10\n"),
            "{out}"
        );
    }

    #[test]
    fn raw_sql_functions_become_blocks_or_todos() {
        let src = "libraries: data\n\nstart:\n\tdb.execute(\"DELETE FROM t WHERE a = $1\", json.dataToText([1]))\n\tstring r = db.query(\"SELECT 1\", \"[]\")\n\tdb.begin()\n";
        let r = run(src);
        assert!(
            r.source.contains(
                "\tdb.execute:\n\t\tsql: \"DELETE FROM t WHERE a = $1\"\n\t\tparams: [1]\n"
            ),
            "{}",
            r.source
        );
        assert_eq!(r.todos.len(), 2, "{:?}", r.todos);
    }

    #[test]
    fn if_not_save_becomes_on_error() {
        let src = "libraries: data\n\nstart:\n\tif not Database.save(x)\n\t\tprint(\"no\")\n\tprint(\"next\")\n";
        let r = run(src);
        assert!(
            r.source
                .contains("\tDatabase.save(x) onError:\n\t\tprint(\"no\")\n"),
            "{}",
            r.source
        );
        assert!(r.todos.is_empty(), "{:?}", r.todos);
    }

    #[test]
    fn a_save_flag_becomes_a_statement_with_on_error() {
        let src = "libraries: data\n\nstart:\n\tboolean ok = Database.save(x) onError false\n";
        let r = run(src);
        assert!(
            r.source
                .contains("\tboolean ok = true\n\tDatabase.save(x) onError:\n\t\tok = false\n"),
            "{}",
            r.source
        );
        assert!(r.todos.is_empty());
    }

    #[test]
    fn a_used_result_of_database_save_is_a_todo() {
        let src = "libraries: data\n\nstart:\n\tif Database.save(x)\n\t\tprint(\"no\")\n\tDatabase.save(y)\n";
        let r = run(src);
        assert_eq!(r.todos.len(), 1, "{:?}", r.todos);
        assert_eq!(r.todos[0].line, 4);
    }

    #[test]
    fn a_delete_statement_with_a_comment_is_left_alone() {
        // compiler-old #159.
        let src = "libraries: data\n\nstart:\n\tDatabase.delete(user)         // lenient \u{2014} no-op if row missing\n\tDatabase.deleteOrFail(user)   // strict \u{2014} raises an error if row missing\n";
        let r = run(src);
        assert!(r.todos.is_empty(), "{:?}", r.todos);
        assert_eq!(r.source, src);
    }

    #[test]
    fn a_project_model_moves_to_its_own_files() {
        let src = "libraries: data\n\n// Note model\ndata Note:\n\tfields:\n\t\tinteger id primary generated\n\t\tstring title required\n";
        let r = rewrite(
            src,
            "/tmp/no-such-project-d53/app/data/models/Note.cln",
            None,
        );
        assert!(r.remove);
        let names: Vec<String> = r
            .new_files
            .iter()
            .map(|(p, _)| p.to_string_lossy().to_string())
            .collect();
        assert!(
            names.iter().any(|n| n.ends_with("app/entities/Note.cln")),
            "{names:?}"
        );
        assert!(
            names.iter().any(|n| n.ends_with("app/data/NoteData.cln")),
            "{names:?}"
        );
        let entity = &r.new_files[0].1;
        assert_eq!(
            entity,
            "// Note model\nclass Note\n\tpublic:\n\t\tinteger? id\n\t\tstring title = \"\"\n"
        );
    }
}
