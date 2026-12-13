//! Turn the sites the compiler reports into edits, apply them, and repeat
//! until the file has no old form left (or only to-dos).

use super::collector::{self, Anchor, CallForm, NameRole, Site, SiteKind};
use super::scan::{self, Kind, Tok};
use crate::ast::SourceLocation;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;

/// One rewrite, reported as the lines it changed.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    /// Line in the original file.
    pub line: usize,
    pub rule: &'static str,
    pub before: String,
    pub after: String,
}

/// An old form with no safe rewrite.
#[derive(Debug, Clone, PartialEq)]
pub struct Todo {
    /// Line in the original file (0 when the code is not in this file).
    pub line: usize,
    pub rule: String,
    pub message: String,
}

/// The result of migrating one source text.
#[derive(Debug, Clone, Default)]
pub struct Outcome {
    pub source: String,
    pub changes: Vec<Change>,
    pub todos: Vec<Todo>,
    /// Why some rules may have missed old forms (the file does not compile).
    pub notes: Vec<String>,
    /// Files a rule writes besides this one (the data library's entity,
    /// companion and migration files).
    pub new_files: Vec<(std::path::PathBuf, String)>,
    /// The file holds no code any more and is deleted.
    pub remove: bool,
}

impl Outcome {
    pub fn changed(&self) -> bool {
        !self.changes.is_empty()
    }
}

/// One text replacement: bytes `[start, end)` become `text`.
#[derive(Debug, Clone, PartialEq)]
struct Edit {
    start: usize,
    end: usize,
    text: String,
}

/// Edits that must be applied together, for one rule.
#[derive(Debug, Clone)]
struct Group {
    rule: &'static str,
    edits: Vec<Edit>,
    /// How the change is reported when it is not its lines (a rename:
    /// old name → new name).
    summary: Option<(String, String)>,
}

/// Run the compiler over `source` (as the file `path`) with old-form
/// collection on. Returns the sites and the first error when it does not
/// compile.
fn collect_sites(source: &str, path: &str) -> (Vec<Site>, Option<String>) {
    let (result, sites) = collector::collect(|| {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::type_check_with_external_plugins(source, path)
        }))
    });
    let error = match result {
        Ok(Ok(_)) => None,
        Ok(Err(errors)) => errors.first().map(|e| first_line(&e.to_string())),
        Err(_) => Some("the compiler stopped unexpectedly".to_string()),
    };
    (sites, error)
}

fn first_line(text: &str) -> String {
    text.lines().next().unwrap_or("").trim().to_string()
}

/// Migrate one source text. `path` is where it lives (imports and plugins
/// resolve from there); `only` limits the rewrite to one rule.
pub fn migrate_source(source: &str, path: &str, only: Option<&str>) -> Outcome {
    // The server library's blocks are expanded by its plugin: their old
    // forms are rewritten on the text first (`super::server`).
    // The old `validate name:` block is rewritten on the text too: the
    // compiler rejects it before building anything (`super::validator`).
    let validator = super::validator::rewrite(source, only);
    let to_original = |line: usize| {
        validator
            .origin
            .get(line.wrapping_sub(1))
            .copied()
            .unwrap_or(line)
    };
    let server = super::server::rewrite(&validator.source, path, only);
    // The auth library's forms likewise (`super::auth`), on the text the
    // server rules left.
    let auth = super::auth::rewrite(&server.source, path, only);
    let server_to_original = |line: usize| {
        to_original(
            server
                .origin
                .get(line.wrapping_sub(1))
                .copied()
                .unwrap_or(line),
        )
    };
    // The storage and jobs libraries' forms (`super::jobs`), on the text the
    // auth rules left.
    let jobs = super::jobs::rewrite(&auth.source, path, only);
    let auth_to_original = |line: usize| {
        server_to_original(
            auth.origin
                .get(line.wrapping_sub(1))
                .copied()
                .unwrap_or(line),
        )
    };
    // The mcp library's forms (`super::mcp`), on the text the storage and
    // jobs rules left.
    let mcp = super::mcp::rewrite(&jobs.source, path, only);
    let jobs_to_original = |line: usize| {
        auth_to_original(
            jobs.origin
                .get(line.wrapping_sub(1))
                .copied()
                .unwrap_or(line),
        )
    };
    // The data library's forms (`super::data`), on the text the mcp rules
    // left.
    let data = super::data::rewrite(&mcp.source, path, only);
    let mcp_to_original = |line: usize| {
        if line == 0 {
            return 0;
        }
        jobs_to_original(
            mcp.origin
                .get(line.wrapping_sub(1))
                .copied()
                .unwrap_or(line),
        )
    };
    let data_to_original = |line: usize| {
        if line == 0 {
            return 0;
        }
        match data.origin.get(line.wrapping_sub(1)).copied() {
            Some(0) => 0,
            Some(l) => mcp_to_original(l),
            None => mcp_to_original(line),
        }
    };
    // The `bytes` type (decision TYP-02): the body and stored content are
    // bytes now; on the text the data rules left. One line in, one line out,
    // so the lines keep their origin.
    let bytes = if only.is_none_or(|r| r == super::bytes::BYTES) {
        super::bytes::rewrite(
            &data.source,
            super::server::uses_server(&data.source, path),
            super::jobs::uses_storage(&data.source),
        )
    } else {
        super::bytes::Rewrite {
            source: data.source.clone(),
            changes: Vec::new(),
        }
    };
    // Named folders (decision 05): `storage.*` becomes `file.*` in the
    // `data` folder, and file paths are checked. One line in, one line out,
    // so the lines keep their origin.
    let files = super::files::rewrite(&bytes.source, path, only);
    // The client and locale libraries' forms (`super::client`,
    // `super::locale`), on the text the files rule left.
    let client = super::client::rewrite(&files.source, path, only);
    let locale = super::locale::rewrite(&client.source, path, only);
    let client_to_original = |line: usize| {
        data_to_original(
            client
                .origin
                .get(line.wrapping_sub(1))
                .copied()
                .unwrap_or(line),
        )
    };
    // The ui library's forms (`super::ui`), on the text the locale rules
    // left.
    let ui = super::ui::rewrite(&locale.source, path, only);
    let locale_to_original = |line: usize| {
        client_to_original(
            locale
                .origin
                .get(line.wrapping_sub(1))
                .copied()
                .unwrap_or(line),
        )
    };
    // The canvas library's actor scenes (`super::canvas`), on the text the
    // ui rules left.
    let canvas = super::canvas::rewrite(&ui.source, path, only);
    let ui_to_original = |line: usize| {
        if line == 0 {
            return 0;
        }
        locale_to_original(ui.origin.get(line.wrapping_sub(1)).copied().unwrap_or(line))
    };
    let mut current = canvas.source;
    // Original line of each current line.
    let mut origin: Vec<usize> = canvas.origin.iter().map(|l| ui_to_original(*l)).collect();
    let mut changes = validator.changes;
    changes.extend(server.changes.into_iter().map(|mut c| {
        c.line = to_original(c.line);
        c
    }));
    changes.extend(auth.changes.into_iter().map(|mut c| {
        c.line = server_to_original(c.line);
        c
    }));
    changes.extend(jobs.changes.into_iter().map(|mut c| {
        c.line = auth_to_original(c.line);
        c
    }));
    changes.extend(mcp.changes.into_iter().map(|mut c| {
        c.line = jobs_to_original(c.line);
        c
    }));
    changes.extend(data.changes.into_iter().map(|mut c| {
        c.line = mcp_to_original(c.line);
        c
    }));
    changes.extend(bytes.changes.into_iter().map(|mut c| {
        c.line = data_to_original(c.line);
        c
    }));
    changes.extend(files.changes.into_iter().map(|mut c| {
        c.line = data_to_original(c.line);
        c
    }));
    changes.extend(client.changes.into_iter().map(|mut c| {
        c.line = data_to_original(c.line);
        c
    }));
    changes.extend(locale.changes.into_iter().map(|mut c| {
        c.line = client_to_original(c.line);
        c
    }));
    changes.extend(ui.changes.into_iter().map(|mut c| {
        c.line = locale_to_original(c.line);
        c
    }));
    changes.extend(canvas.changes.into_iter().map(|mut c| {
        c.line = ui_to_original(c.line);
        c
    }));
    let mut auth_todos: Vec<Todo> = auth
        .todos
        .into_iter()
        .map(|mut t| {
            t.line = server_to_original(t.line);
            t
        })
        .collect();
    auth_todos.extend(jobs.todos.into_iter().map(|mut t| {
        t.line = auth_to_original(t.line);
        t
    }));
    auth_todos.extend(mcp.todos.into_iter().map(|mut t| {
        t.line = jobs_to_original(t.line);
        t
    }));
    auth_todos.extend(data.todos.into_iter().map(|mut t| {
        t.line = mcp_to_original(t.line);
        t
    }));
    auth_todos.extend(files.todos.into_iter().map(|mut t| {
        t.line = data_to_original(t.line);
        t
    }));
    auth_todos.extend(client.todos.into_iter().map(|mut t| {
        t.line = data_to_original(t.line);
        t
    }));
    auth_todos.extend(locale.todos.into_iter().map(|mut t| {
        t.line = client_to_original(t.line);
        t
    }));
    auth_todos.extend(ui.todos.into_iter().map(|mut t| {
        t.line = locale_to_original(t.line);
        t
    }));
    auth_todos.extend(canvas.todos.into_iter().map(|mut t| {
        t.line = ui_to_original(t.line);
        t
    }));
    let mut outcome = Outcome {
        changes,
        new_files: data.new_files,
        remove: data.remove,
        ..Outcome::default()
    };
    for _pass in 0..12 {
        let (sites, error) = collect_sites(&current, path);
        if std::env::var_os("CLN_MIGRATE_DEBUG").is_some() {
            for site in &sites {
                eprintln!("site: {site:?}");
            }
            if let Some(e) = &error {
                eprintln!("error: {e}");
            }
        }
        let planned = plan(&current, path, &sites, only);
        outcome.todos = planned
            .todos
            .iter()
            .map(|t| Todo {
                line: if t.line == 0 {
                    0
                } else {
                    origin.get(t.line - 1).copied().unwrap_or(t.line)
                },
                rule: t.rule.clone(),
                message: t.message.clone(),
            })
            .collect();
        outcome.notes = error
            .map(|e| {
                vec![format!(
                    "does not compile ({e}); rules may have missed old forms"
                )]
            })
            .unwrap_or_default();
        if planned.groups.is_empty() {
            break;
        }
        let (next, next_origin, changes) = apply(&current, &origin, planned.groups);
        if next == current {
            break;
        }
        outcome.changes.extend(changes);
        current = next;
        origin = next_origin;
    }
    outcome.todos.extend(server.todos.into_iter().map(|mut t| {
        t.line = to_original(t.line);
        t
    }));
    outcome.todos.extend(validator.todos);
    outcome.todos.extend(auth_todos);
    outcome
        .todos
        .sort_by(|a, b| (a.line, &a.rule).cmp(&(b.line, &b.rule)));
    outcome.todos.dedup();
    outcome.source = current;
    outcome
}

/// Take the old forms found in other files so far (see [`FOREIGN`]).
pub fn take_foreign_sites() -> HashMap<std::path::PathBuf, Vec<Site>> {
    FOREIGN.with(|f| std::mem::take(&mut *f.borrow_mut()))
}

/// Rewrite `source` (the file `path`) from old forms the compiler found
/// while compiling another file of the program, in one pass.
pub fn migrate_with_sites(source: &str, path: &str, sites: &[Site], only: Option<&str>) -> Outcome {
    let origin: Vec<usize> = (1..=source.split('\n').count()).collect();
    let planned = plan(source, path, sites, only);
    let mut outcome = Outcome {
        todos: planned.todos,
        ..Outcome::default()
    };
    if planned.groups.is_empty() {
        outcome.source = source.to_string();
        return outcome;
    }
    let (next, _, changes) = apply(source, &origin, planned.groups);
    outcome.changes = changes;
    outcome.source = next;
    outcome
}

struct Planned {
    groups: Vec<Group>,
    todos: Vec<Todo>,
}

/// What makes two sites the same old form (ids differ between parses).
fn site_key(site: &Site) -> String {
    let kind = match &site.kind {
        SiteKind::Placeholder { .. } => "placeholder".to_string(),
        SiteKind::IfExpression { .. } => "if".to_string(),
        other => format!("{other:?}"),
    };
    let l = &site.location;
    format!("{}:{}:{}:{}:{}", site.rule, l.file, l.line, l.column, kind)
}

/// Whether a site's location is in the file being migrated.
fn in_file(location: &SourceLocation, path: &str) -> bool {
    if location.file == path {
        return true;
    }
    if location.file.is_empty() || location.file.starts_with('<') {
        return false;
    }
    // A text that differs from the file on disk is compiled from a scratch
    // copy (`with_entry_file`).
    let scratch = Path::new(&location.file);
    if scratch
        .parent()
        .and_then(|d| d.file_name())
        .is_some_and(|d| d.to_string_lossy().starts_with("cln_library_entry_"))
        && scratch.file_name() == Path::new(path).file_name()
    {
        return true;
    }
    match (
        std::fs::canonicalize(&location.file),
        std::fs::canonicalize(path),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn plan(source: &str, path: &str, sites: &[Site], only: Option<&str>) -> Planned {
    RESERVED.with(|r| r.borrow_mut().clear());
    RENAMED.with(|r| r.borrow_mut().clear());
    let starts = scan::line_starts(source);
    let mut groups = Vec::new();
    let mut todos = Vec::new();
    let mut placeholder_types = HashMap::new();
    let mut if_types = HashMap::new();
    for site in sites {
        match &site.kind {
            SiteKind::PlaceholderType { id, type_name } => {
                placeholder_types.insert(*id, type_name.clone());
            }
            SiteKind::IfExpressionType { id, type_name } => {
                if_types.insert(*id, type_name.clone());
            }
            _ => {}
        }
    }
    let mut seen = BTreeSet::new();
    let mut plugin_todos = BTreeSet::new();
    let mut helpers_needed: BTreeSet<String> = BTreeSet::new();
    let mut converted: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut added_imports: BTreeSet<String> = BTreeSet::new();
    let mut import_order: Vec<(&'static str, String)> = Vec::new();
    // A file can be parsed more than once (plugin discovery, then the
    // build); the last parse is the one the typechecker saw, so its sites
    // win.
    let sites: Vec<&Site> = {
        let mut kept = Vec::new();
        let mut keys = BTreeSet::new();
        for site in sites.iter().rev() {
            if keys.insert(site_key(site)) {
                kept.push(site);
            }
        }
        kept.reverse();
        kept
    };
    for site in sites {
        if matches!(
            site.kind,
            SiteKind::PlaceholderType { .. } | SiteKind::IfExpressionType { .. }
        ) {
            continue;
        }
        if only.is_some_and(|rule| rule != site.rule) {
            continue;
        }
        let location = &site.location;
        if !in_file(location, path) {
            if let Some(plugin) = crate::ast::plugin_name_from_origin_marker(&location.file) {
                plugin_todos.insert((site.rule, plugin.to_string()));
            } else if location.file.starts_with("<plugin-fragment") {
                plugin_todos.insert((site.rule, "a plugin".to_string()));
            } else if let Some(plugin) = Path::new(&location.file).components().find_map(|c| {
                let part = c.as_os_str().to_string_lossy();
                part.strip_prefix("__plugin_")
                    .and_then(|p| p.strip_suffix("__"))
                    .map(|p| p.replace('_', "."))
            }) {
                // A source file a plugin adds to the build.
                plugin_todos.insert((site.rule, plugin));
            } else if Path::new(&location.file).is_file() {
                // Another file of the program (a page or module that only
                // compiles inside the app): kept for that file.
                if let Ok(other) = std::fs::canonicalize(&location.file) {
                    FOREIGN.with(|f| {
                        let mut f = f.borrow_mut();
                        let list = f.entry(other).or_default();
                        if !list.iter().any(|s: &Site| site_key(s) == site_key(site)) {
                            list.push(site.clone());
                        }
                    });
                }
            }
            continue;
        }
        if !seen.insert(site_key(site)) {
            continue;
        }
        let todo = |message: String| Todo {
            line: location.line,
            rule: site.rule.to_string(),
            message,
        };
        let result = match &site.kind {
            SiteKind::Replace { old, new } => replace_edit(source, &starts, location, old, new)
                .map(|e| vec![e])
                .ok_or_else(|| format!("could not find `{old}` here: write `{new}`")),
            SiteKind::Todo { message } => Err(message.clone()),
            SiteKind::CallRewrite { name, form } => {
                let result = call_rewrite_edits(source, &starts, location, name, form);
                if let (Ok(_), CallForm::Helper { helper }) = (&result, form) {
                    helpers_needed.insert(helper.clone());
                }
                result
            }
            SiteKind::Rename { old, role, scope } => {
                match rename_edits(source, &starts, location, old, *role, *scope) {
                    Ok((edits, new)) => {
                        groups.push(Group {
                            rule: site.rule,
                            edits,
                            summary: Some((old.clone(), new)),
                        });
                        continue;
                    }
                    Err(message) => Err(message),
                }
            }
            SiteKind::TextJoin {
                left_text,
                right_text,
            } => text_join_edits(source, &starts, location, *left_text, *right_text),
            SiteKind::Placeholder { id } => {
                placeholder_edits(source, &starts, location, placeholder_types.get(id))
            }
            SiteKind::IfExpression { id } => {
                if_expression_edits(source, &starts, location, if_types.get(id))
            }
            SiteKind::PlaceholderType { .. } | SiteKind::IfExpressionType { .. } => continue,
            SiteKind::SectionOrder => match section_order_edit(source) {
                Some((edit, order)) => {
                    groups.push(Group {
                        rule: site.rule,
                        edits: vec![edit],
                        summary: Some(("sections out of order".to_string(), order)),
                    });
                    continue;
                }
                None => Err("put the top-level sections in order: libraries:, import:, source:, start:, state: and constant:, can, class, functions:, watch, tests:".to_string()),
            },
            SiteKind::Libraries { names } => libraries_edit(source, &starts, location, names)
                .map(|e| vec![e])
                .ok_or_else(|| {
                    format!(
                        "replace the `plugins:` block with `libraries: {}` as the first section",
                        names.join(", ")
                    )
                }),
            SiteKind::Reindent { remove } => reindent_edits(source, &starts, location, *remove)
                .ok_or_else(|| format!("indent this block one tab deeper than its header ({remove} tabs less)")),
            SiteKind::Convert { method, anchor } => {
                match convert_edits(source, &starts, location, method, anchor.as_ref()) {
                    Some(edits) => {
                        // Two values of one statement with the same word
                        // are one site with every occurrence converted.
                        let key = format!("{edits:?}");
                        if !converted.insert(key) {
                            continue;
                        }
                        Ok(edits)
                    }
                    None => Err(format!("convert this value explicitly: `value.{method}()`")),
                }
            }
            SiteKind::Insert { text } => scan::offset_of(source, &starts, location.line, location.column)
                .map(|at| vec![Edit { start: at, end: at, text: text.clone() }])
                .ok_or_else(|| format!("add `{}` here", text.trim())),
            SiteKind::AddImport { path } => {
                // All the imports a pass adds go in with one edit, so a
                // file without an `import:` section gets one section.
                if added_imports.insert(path.clone()) {
                    import_order.push((site.rule, path.clone()));
                }
                continue;
            }
            SiteKind::RenameUses {
                old,
                new,
                before_dot,
            } => {
                let edits = rename_uses_edits(source, old, new, *before_dot);
                if edits.is_empty() {
                    continue;
                }
                groups.push(Group {
                    rule: site.rule,
                    edits,
                    summary: Some((old.clone(), new.clone())),
                });
                continue;
            }
            SiteKind::ReplaceLine { lines } => replace_line_edit(source, &starts, location.line, lines)
                .map(|e| vec![e])
                .ok_or_else(|| format!("replace this line with `{}`", lines.join(" ⏎ "))),
            SiteKind::LineBefore { text } => first_code_line(source, &starts, location.line)
                .and_then(|line| scan::line_range(source, &starts, line))
                .map(|(from, to)| {
                    let indent = line_indent(&source[from..to]);
                    vec![Edit { start: from, end: from, text: format!("{indent}{text}\n") }]
                })
                .ok_or_else(|| format!("add `{text}` before this line")),
            SiteKind::Unwrap => unwrap_block_edits(source, &starts, location.line)
                .ok_or_else(|| "remove this block header and move its lines one tab left".to_string()),
            SiteKind::ContractLine { keyword, block } => {
                contract_line_edit(source, &starts, location, keyword, block)
                    .map(|e| vec![e])
                    .ok_or_else(|| {
                        format!("move this condition into a `{block}:` block at the top of the function")
                    })
            }
            SiteKind::JoinErrorRegion { statement_line } => {
                join_error_region_edits(source, &starts, *statement_line, location.line)
                    .ok_or_else(|| {
                        "write `onError:` at the end of the statement it handles and delete this line".to_string()
                    })
            }
            SiteKind::DeleteBlock { last_line } => delete_block_edit(source, &starts, location.line, *last_line)
                .map(|edit| vec![edit])
                .ok_or_else(|| "delete these lines".to_string()),
            SiteKind::DeleteLine => scan::line_range(source, &starts, location.line)
                .map(|(from, to)| {
                    let end = if to < source.len() { to + 1 } else { to };
                    vec![Edit { start: from, end, text: String::new() }]
                })
                .ok_or_else(|| "delete this line".to_string()),
        };
        match result {
            Ok(edits) => groups.push(Group {
                rule: site.rule,
                edits,
                summary: None,
            }),
            Err(message) => todos.push(todo(message)),
        }
    }
    let paths: Vec<String> = import_order.iter().map(|(_, p)| p.clone()).collect();
    if let Some(edit) = add_imports_edit(source, &paths) {
        groups.push(Group {
            rule: import_order[0].0,
            edits: vec![edit],
            summary: None,
        });
    }
    // The helper functions the call rewrites use, added once at the end of
    // the file when it does not declare them yet.
    if let Some(group) = helper_group(source, &helpers_needed) {
        groups.push(group);
    }
    // Sections move as a whole: that waits until the other rules are done,
    // so their changes are reported at their own lines.
    if groups.iter().any(|g| g.rule != "section-order") {
        groups.retain(|g| g.rule != "section-order");
    }
    for (rule, plugin) in plugin_todos {
        todos.push(Todo {
            line: 0,
            rule: rule.to_string(),
            message: format!(
                "code generated by {plugin} uses the old form: fix the plugin's generator"
            ),
        });
    }
    Planned { groups, todos }
}

/// The byte offset a site's location points at, checking that `expected`
/// is written there. Falls back to the only place on the line where it is.
fn locate(
    source: &str,
    starts: &[usize],
    location: &SourceLocation,
    expected: &str,
) -> Option<usize> {
    if let Some(at) = location.byte_start {
        if source.get(at..).is_some_and(|s| s.starts_with(expected)) {
            let (line_start, line_end) = scan::line_range(source, starts, location.line)?;
            if at >= line_start && at <= line_end {
                return Some(at);
            }
        }
    }
    if let Some(at) = scan::offset_of(source, starts, location.line, location.column) {
        if source[at..].starts_with(expected) && whole_word(source, at, expected) {
            return Some(at);
        }
    }
    // Code a plugin re-emitted can be placed a line or two off: look on the
    // nearest lines for the one place the text is written.
    let only_place = |line: usize| {
        let (line_start, line_end) = scan::line_range(source, starts, line)?;
        let text = &source[line_start..line_end];
        let found: Vec<usize> = text
            .match_indices(expected)
            .map(|(i, _)| i)
            .filter(|&i| whole_word(text, i, expected))
            .collect();
        (found.len() == 1).then(|| line_start + found[0])
    };
    if let Some(at) = only_place(location.line) {
        return Some(at);
    }
    if location.byte_start.is_some() {
        return None;
    }
    for distance in 1..=3 {
        let below = only_place(location.line + distance);
        let above = location.line.checked_sub(distance).and_then(only_place);
        match (above, below) {
            (Some(at), None) | (None, Some(at)) => return Some(at),
            (Some(_), Some(_)) => return None,
            (None, None) => {}
        }
    }
    None
}

/// Whether `expected` at byte `at` of `text` is not part of a longer name
/// (`null` inside `ok_null` is not the word `null`).
fn whole_word(text: &str, at: usize, expected: &str) -> bool {
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    let before_ok =
        !expected.starts_with(is_name) || !text[..at].chars().next_back().is_some_and(is_name);
    let after_ok = !expected.ends_with(is_name)
        || !text[at + expected.len()..]
            .chars()
            .next()
            .is_some_and(is_name);
    before_ok && after_ok
}

fn replace_edit(
    source: &str,
    starts: &[usize],
    location: &SourceLocation,
    old: &str,
    new: &str,
) -> Option<Edit> {
    let at = locate(source, starts, location, old)?;
    Some(Edit {
        start: at,
        end: at + old.len(),
        text: new.to_string(),
    })
}

/// `value` → `value.method()`, or `(a + b).method()` when the value has an
/// operator outside brackets (decision TYP-05).
///
/// The value is found by its anchor word after the statement's `=` (a
/// bare name, a call, a member after a dot; every occurrence is converted,
/// since one site stands for all of them), else from the location: a
/// declaration or assignment pointed at by its name has the value after
/// `=`, a `return` the value after the keyword, and otherwise the location
/// is inside the value. A value runs out to the nearest `,`, unmatched
/// bracket, `=`, comparison, `:` or `onError` / `and` / `or` word at its
/// own bracket depth.
fn convert_edits(
    source: &str,
    starts: &[usize],
    location: &SourceLocation,
    method: &str,
    anchor: Option<&Anchor>,
) -> Option<Vec<Edit>> {
    let hint = location
        .byte_start
        .filter(|&at| at < source.len())
        .or_else(|| scan::offset_of(source, starts, location.line, location.column))?;
    let (_, toks) = statement_tokens(source, starts, location.line);
    let toks: Vec<Tok> = toks
        .into_iter()
        .filter(|t| t.kind != Kind::Comment)
        .collect();
    if toks.is_empty() {
        return None;
    }
    // Bracket depth before each token.
    let mut depths = Vec::with_capacity(toks.len());
    let mut depth = 0isize;
    for t in &toks {
        if t.kind == Kind::Close {
            depth -= 1;
        }
        depths.push(depth);
        if t.kind == Kind::Open {
            depth += 1;
        }
    }
    let ends_value = |i: usize, base: isize| -> bool {
        let t = toks[i];
        if depths[i] != base {
            return false;
        }
        match t.kind {
            Kind::Comma | Kind::Colon => true,
            Kind::Op => matches!(t.text(source), "=" | "==" | "!=" | "<" | ">" | "<=" | ">="),
            Kind::Name => matches!(
                t.text(source),
                "onError"
                    | "and"
                    | "or"
                    | "then"
                    | "else"
                    | "to"
                    | "step"
                    | "in"
                    | "return"
                    | "if"
                    | "while"
                    | "print"
            ),
            _ => false,
        }
    };
    let assign = toks
        .iter()
        .enumerate()
        .position(|(i, t)| depths[i] == 0 && t.kind == Kind::Op && t.text(source) == "=");
    let value_from = assign.map_or(0, |eq| eq + 1);
    // The value around token `k`: back to its start at the same depth.
    let start_of = |k: usize| -> Option<usize> {
        let base = depths[k];
        if ends_value(k, base) || toks[k].kind == Kind::Close {
            return None;
        }
        let mut first = k;
        while first > 0 {
            let i = first - 1;
            if depths[i] < base || ends_value(i, base) {
                break;
            }
            first = i;
        }
        Some(first)
    };
    let mut firsts: Vec<usize> = Vec::new();
    if let Some(anchor) = anchor {
        let (word, role) = match anchor {
            Anchor::Name(w) => (w.as_str(), 0),
            Anchor::Call(w) => (w.as_str(), 1),
            Anchor::Member(w) => (w.as_str(), 2),
        };
        for i in value_from..toks.len() {
            let t = toks[i];
            if t.kind != Kind::Name || t.text(source) != word {
                continue;
            }
            let after_dot = i > 0 && toks[i - 1].kind == Kind::Dot;
            let called = toks
                .get(i + 1)
                .is_some_and(|n| n.kind == Kind::Open && n.text(source) == "(");
            let fits = match role {
                0 => !after_dot && !called,
                1 => called,
                _ => after_dot,
            };
            if fits {
                if let Some(first) = start_of(i) {
                    if !firsts.contains(&first) {
                        firsts.push(first);
                    }
                }
            }
        }
    }
    if firsts.is_empty() {
        let k = toks.iter().position(|t| t.end > hint)?;
        let first = match assign {
            // A declaration or assignment, pointed at by its name: the
            // value after `=`.
            Some(eq) if k < eq => eq + 1,
            _ if toks[0].text(source) == "return" && k == 0 => 1,
            _ => start_of(k)?,
        };
        firsts.push(first);
    }
    let mut edits = Vec::new();
    for first in firsts {
        if first >= toks.len() {
            return None;
        }
        // Run to the end of the value at the depth of its first token.
        let base = depths[first];
        let last = (first..toks.len())
            .take_while(|&i| depths[i] >= base && !ends_value(i, base))
            .last()?;
        let has_operator = (first..=last).any(|i| {
            depths[i] == base
                && match toks[i].kind {
                    Kind::Op => i > first || toks[i].text(source) == "-",
                    Kind::Name => {
                        matches!(toks[i].text(source), "default" | "not" | "is" | "isnt")
                    }
                    _ => false,
                }
        });
        let start = toks[first].start;
        let end = toks[last].end;
        // Already converted (an earlier pass) — nothing to add.
        if source[..end].ends_with(&format!(".{method}()")) && !has_operator {
            continue;
        }
        if has_operator {
            edits.push(Edit {
                start,
                end: start,
                text: "(".to_string(),
            });
            edits.push(Edit {
                start: end,
                end,
                text: format!(").{method}()"),
            });
        } else {
            edits.push(Edit {
                start: end,
                end,
                text: format!(".{method}()"),
            });
        }
    }
    if edits.is_empty() {
        return None;
    }
    Some(edits)
}

/// The tokens of the statement around `line` (the lines it spans while a
/// bracket is open), with the statement's first line.
fn statement_tokens(source: &str, starts: &[usize], line: usize) -> (usize, Vec<Tok>) {
    let first = statement_first_line(source, starts, line);
    let (from, _) = scan::line_range(source, starts, first).unwrap_or((0, 0));
    // Extend past `line` while brackets stay open.
    let mut last = line;
    loop {
        let (_, to) =
            scan::line_range(source, starts, last).unwrap_or((source.len(), source.len()));
        let toks = scan::tokens(source, from, to);
        let depth: isize = toks
            .iter()
            .map(|t| match t.kind {
                Kind::Open => 1,
                Kind::Close => -1,
                _ => 0,
            })
            .sum();
        if depth <= 0 || last >= starts.len() {
            return (first, toks);
        }
        last += 1;
    }
}

/// The first line of the statement that `line` belongs to: lines that
/// start inside an open bracket continue the line before.
fn statement_first_line(source: &str, starts: &[usize], line: usize) -> usize {
    let mut depth: isize = 0;
    let mut line_depth = Vec::with_capacity(line);
    for l in 1..=line {
        line_depth.push(depth);
        if let Some((from, to)) = scan::line_range(source, starts, l) {
            for t in scan::tokens(source, from, to) {
                match t.kind {
                    Kind::Open => depth += 1,
                    Kind::Close => depth -= 1,
                    _ => {}
                }
            }
        }
        if depth < 0 {
            depth = 0;
        }
    }
    let mut first = line;
    while first > 1 && line_depth[first - 1] > 0 {
        first -= 1;
    }
    first
}

fn indentation(source: &str, starts: &[usize], line: usize) -> String {
    let (from, to) = scan::line_range(source, starts, line).unwrap_or((0, 0));
    source[from..to]
        .chars()
        .take_while(|c| *c == '\t' || *c == ' ')
        .collect()
}

/// `"Age: " + age` → `"Age: {age}"` (decision 2.4).
fn text_join_edits(
    source: &str,
    starts: &[usize],
    location: &SourceLocation,
    left_text: bool,
    right_text: bool,
) -> Result<Vec<Edit>, String> {
    let fail =
        || "join text with text: write the value in a placeholder, \"... {value}\"".to_string();
    let plus = locate(source, starts, location, "+").ok_or_else(fail)?;
    let (_, toks) = statement_tokens(source, starts, location.line);
    let op = scan::token_at(&toks, plus).ok_or_else(fail)?;
    let text = |a: usize, b: usize| &source[toks[a].start..toks[b].end];
    if !right_text {
        let (first, last) = scan::right_operand(&toks, source, op).ok_or_else(fail)?;
        let value = text(first, last);
        if scan::is_field_path(&toks, source, first, last) {
            // Merge into the text just before the `+`.
            if op > 0 && toks[op - 1].kind == Kind::Str && left_text {
                let literal = toks[op - 1];
                if source[literal.start..literal.end].ends_with('"')
                    && literal.end - literal.start >= 2
                {
                    return Ok(vec![Edit {
                        start: literal.end - 1,
                        end: toks[last].end,
                        text: format!("{{{value}}}\""),
                    }]);
                }
            }
            return Ok(vec![Edit {
                start: toks[first].start,
                end: toks[last].end,
                text: format!("\"{{{value}}}\""),
            }]);
        }
        let converted = if scan::is_postfix_chain(&toks, source, first, last) {
            format!("{value}.toString()")
        } else {
            format!("({value}).toString()")
        };
        return Ok(vec![Edit {
            start: toks[first].start,
            end: toks[last].end,
            text: converted,
        }]);
    }
    if !left_text {
        let (first, last) = scan::left_operand(&toks, source, op).ok_or_else(fail)?;
        let value = text(first, last);
        if scan::is_field_path(&toks, source, first, last) {
            // Merge into the text right after the `+` when it is the whole
            // right operand.
            if let Some((rf, rl)) = scan::right_operand(&toks, source, op) {
                if rf == rl
                    && toks[rf].kind == Kind::Str
                    && source[toks[rf].start..].starts_with('"')
                {
                    return Ok(vec![Edit {
                        start: toks[first].start,
                        end: toks[rf].start + 1,
                        text: format!("\"{{{value}}}"),
                    }]);
                }
            }
            return Ok(vec![Edit {
                start: toks[first].start,
                end: toks[last].end,
                text: format!("\"{{{value}}}\""),
            }]);
        }
        let converted = if scan::is_postfix_chain(&toks, source, first, last) {
            format!("{value}.toString()")
        } else {
            format!("({value}).toString()")
        };
        return Ok(vec![Edit {
            start: toks[first].start,
            end: toks[last].end,
            text: converted,
        }]);
    }
    Err(fail())
}

/// Why a statement cannot take a line before it, or `None` when it can.
fn hoist_blocker(
    source: &str,
    starts: &[usize],
    first_line: usize,
    toks: &[Tok],
) -> Option<String> {
    let lead = toks.first().map(|t| t.text(source)).unwrap_or("");
    if lead == "while" {
        return Some(
            "the value is in a `while` condition, which runs again every round".to_string(),
        );
    }
    if lead == "else" {
        return Some("the value is in an `else if` condition".to_string());
    }
    if toks.iter().any(|t| {
        t.kind == Kind::Name && matches!(t.text(source), "and" | "or" | "default" | "onError")
    }) {
        return Some(
            "the statement has `and`/`or`/`default`/`onError`, which may skip the value"
                .to_string(),
        );
    }
    // The enclosing block must be code (a function body, `start:`, a control
    // statement or a handler), not a class, state or constant section.
    let indent = indentation(source, starts, first_line);
    if indent.is_empty() {
        return Some("the statement is at the top level".to_string());
    }
    let mut l = first_line;
    while l > 1 {
        l -= 1;
        let (from, to) = scan::line_range(source, starts, l)?;
        let text = &source[from..to];
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let own = indentation(source, starts, l);
        if own.len() < indent.len() {
            let blocked = trimmed.starts_with("class ")
                || matches!(
                    trimmed,
                    "functions:"
                        | "public:"
                        | "state:"
                        | "constant:"
                        | "tests:"
                        | "imports:"
                        | "import:"
                );
            return blocked.then(|| format!("the value is not inside code (`{trimmed}`)"));
        }
    }
    None
}

/// The new name for a declared name that must change (decisions 2.6,
/// 2.7, 2.12): `_count` → `count`, a reserved word `w` → `wValue`
/// (`assert` → `check`), never a name already written in `scope_text`.
fn renamed(old: &str, role: NameRole, source: &str, from: usize, to: usize) -> String {
    let scope_text = &source[from..to];
    use crate::parser::token_parser::old_forms::is_reserved_name;
    let stripped = old.trim_start_matches('_');
    let base = if stripped.is_empty() || stripped.starts_with(|c: char| c.is_ascii_digit()) {
        format!("value{stripped}")
    } else if is_reserved_name(stripped, role) {
        if stripped == "assert" && role != NameRole::Member {
            "check".to_string()
        } else {
            format!("{stripped}Value")
        }
    } else {
        stripped.to_string()
    };
    let taken = |name: &str| {
        is_reserved_name(name, role)
            || RENAMED.with(|r| {
                r.borrow()
                    .iter()
                    .any(|(n, a, b)| n == name && *a < to && from < *b)
            })
            || RESERVED.with(|r| r.borrow().contains(name))
            || scan::tokens(scope_text, 0, scope_text.len())
                .iter()
                .any(|t| t.kind == Kind::Name && t.text(scope_text) == name)
    };
    let name = if !taken(&base) {
        base
    } else {
        (2..)
            .map(|n| format!("{base}{n}"))
            .find(|n| !taken(n))
            .unwrap_or(base)
    };
    RENAMED.with(|r| r.borrow_mut().push((name.clone(), from, to)));
    name
}

/// Rename a declared name and its uses (decisions 2.6, 2.7, 2.12). The
/// uses are the plain names in the scope (and inside placeholders): not
/// after a dot, except a member's, and not a call unless a function is
/// renamed (a variable named `input` leaves `input("x")` alone).
fn rename_edits(
    source: &str,
    starts: &[usize],
    location: &SourceLocation,
    old: &str,
    role: NameRole,
    scope: Option<(usize, usize)>,
) -> Result<(Vec<Edit>, String), String> {
    let fail = || format!("rename `{old}` here and where it is used");
    let declared = locate(source, starts, location, old).ok_or_else(fail)?;
    let (from, to) = match scope {
        Some((first, last)) => {
            let from = scan::line_range(source, starts, first).map_or(0, |r| r.0);
            let to = scan::line_range(source, starts, last).map_or(source.len(), |r| r.1);
            (from.min(declared), to.max(declared + old.len()))
        }
        None => (0, source.len()),
    };
    // A variable is only seen after its declaration: an `error` read in an
    // `onError` before `string error = ...` is the failure, not the local.
    let from = if role == NameRole::Value {
        declared
    } else {
        from
    };
    let new = renamed(old, role, source, from, to);
    let mut edits = Vec::new();
    collect_renames(source, from, to, old, &new, role, &mut edits);
    if !edits.iter().any(|e| e.start == declared) {
        edits.push(Edit {
            start: declared,
            end: declared + old.len(),
            text: new.clone(),
        });
    }
    edits.sort_by_key(|e| e.start);
    edits.dedup_by_key(|e| e.start);
    Ok((edits, new))
}

fn collect_renames(
    source: &str,
    from: usize,
    to: usize,
    old: &str,
    new: &str,
    role: NameRole,
    edits: &mut Vec<Edit>,
) {
    let toks = scan::tokens(source, from, to);
    for (i, tok) in toks.iter().enumerate() {
        match tok.kind {
            Kind::Name if tok.text(source) == old => {
                let after_dot = i > 0 && toks[i - 1].kind == Kind::Dot;
                let called = toks
                    .get(i + 1)
                    .is_some_and(|t| t.kind == Kind::Open && t.text(source) == "(");
                let keep = match role {
                    NameRole::Member => false,
                    NameRole::Function => after_dot,
                    NameRole::Value => after_dot || called,
                    NameRole::Type => after_dot && !old.starts_with('_'),
                };
                if !keep {
                    edits.push(Edit {
                        start: tok.start,
                        end: tok.end,
                        text: new.to_string(),
                    });
                }
            }
            Kind::Str => {
                // The placeholders inside the text.
                let bytes = source.as_bytes();
                let mut j = tok.start + 1;
                while j < tok.end {
                    match bytes[j] {
                        b'\\' => j += 2,
                        b'{' => {
                            let end =
                                crate::parser::token_parser::old_forms::skip_placeholder(source, j)
                                    .min(tok.end);
                            collect_renames(
                                source,
                                j + 1,
                                end.saturating_sub(1),
                                old,
                                new,
                                role,
                                edits,
                            );
                            j = end;
                        }
                        _ => j += 1,
                    }
                }
            }
            _ => {}
        }
    }
}

/// The token index of the first token of the postfix chain that ends just
/// before token `dot` (the receiver of `.method(...)`): names, field and
/// method steps, calls, indexes and one literal.
fn chain_start(toks: &[Tok], source: &str, dot: usize) -> Option<usize> {
    let mut i = dot.checked_sub(1)?;
    loop {
        match toks[i].kind {
            Kind::Close => {
                // Back to the matching open bracket.
                let mut depth = 0usize;
                loop {
                    match toks[i].kind {
                        Kind::Close => depth += 1,
                        Kind::Open => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    i = i.checked_sub(1)?;
                }
                // `f(...)` / `a[...]`: the step before the bracket belongs
                // to the chain; a bare `( ... )` is the start.
                if i > 0 && matches!(toks[i - 1].kind, Kind::Name | Kind::Close) {
                    let open = toks[i].text(source);
                    if toks[i - 1].kind == Kind::Name
                        && scan::is_boundary_word(toks[i - 1].text(source))
                    {
                        return Some(i);
                    }
                    let _ = open;
                    i -= 1;
                    continue;
                }
                return Some(i);
            }
            Kind::Name => {
                if scan::is_boundary_word(toks[i].text(source)) {
                    return None;
                }
                if i >= 2 && toks[i - 1].kind == Kind::Dot {
                    i -= 2;
                    continue;
                }
                return Some(i);
            }
            Kind::Str | Kind::Number => return Some(i),
            _ => return None,
        }
    }
}

/// The arguments of the call whose `(` is token `open`: each one's token
/// range, and the index of the `)`.
fn call_arguments(toks: &[Tok], open: usize) -> Option<(usize, Vec<(usize, usize)>)> {
    let mut depth = 0usize;
    let mut args = Vec::new();
    let mut first = open + 1;
    for (i, t) in toks.iter().enumerate().skip(open) {
        match t.kind {
            Kind::Open => depth += 1,
            Kind::Close => {
                depth -= 1;
                if depth == 0 {
                    if i > first {
                        args.push((first, i - 1));
                    }
                    return Some((i, args));
                }
            }
            Kind::Comma if depth == 1 => {
                if i > first {
                    args.push((first, i - 1));
                }
                first = i + 1;
            }
            _ => {}
        }
    }
    None
}

/// The text of an operand of `op`, in brackets unless it is a postfix
/// chain or a literal.
fn operand_text(toks: &[Tok], source: &str, (a, b): (usize, usize), op: &str) -> String {
    let text = &source[toks[a].start..toks[b].end];
    let simple = scan::is_postfix_chain(toks, source, a, b)
        || (a == b && matches!(toks[a].kind, Kind::Number | Kind::Str));
    if simple
        || (op == "+"
            && !toks[a..=b].iter().any(|t| {
                t.kind == Kind::Op
                    && t.text(source) != "*"
                    && t.text(source) != "/"
                    && t.text(source) != "^"
                    && t.text(source) != "%"
            })
            && toks[a..=b]
                .iter()
                .all(|t| !(t.kind == Kind::Name && scan::is_boundary_word(t.text(source)))))
    {
        text.to_string()
    } else {
        format!("({text})")
    }
}

/// Whether an operator expression put in place of tokens `[first, last]`
/// needs brackets: anything but a whole right side, argument, item or
/// condition does.
fn needs_brackets(toks: &[Tok], source: &str, first: usize, last: usize) -> bool {
    let before_ok = first == 0
        || matches!(toks[first - 1].kind, Kind::Open | Kind::Comma)
        || (toks[first - 1].kind == Kind::Op && toks[first - 1].text(source) == "=")
        || (toks[first - 1].kind == Kind::Name
            && matches!(
                toks[first - 1].text(source),
                "return" | "if" | "while" | "print"
            ));
    let after_ok = last + 1 >= toks.len()
        || matches!(
            toks[last + 1].kind,
            Kind::Close | Kind::Comma | Kind::Comment
        );
    !(before_ok && after_ok)
}

/// A call written with a dropped name → the one form (one name per
/// operation).
fn call_rewrite_edits(
    source: &str,
    starts: &[usize],
    location: &SourceLocation,
    name: &str,
    form: &CallForm,
) -> Result<Vec<Edit>, String> {
    let fail = || match form {
        CallForm::IndexWrite => {
            "write the element with `items[i] = x` on a variable (a `set(...)` that is not a \
             whole statement, or on a field of another value: write it in a method of its class)"
                .to_string()
        }
        _ => format!("write the call `.{name}(...)` in its one form by hand"),
    };
    let dot = locate(source, starts, location, &format!(".{name}")).ok_or_else(fail)?;
    let line = starts.partition_point(|&s| s <= dot);
    let (_, toks) = statement_tokens(source, starts, line);
    let d = scan::token_at(&toks, dot).ok_or_else(fail)?;
    if toks.get(d + 1).map(|t| t.text(source)) != Some(name)
        || toks.get(d + 2).map(|t| t.text(source)) != Some("(")
    {
        return Err(fail());
    }
    let (close, args) = call_arguments(&toks, d + 2).ok_or_else(fail)?;
    let first = chain_start(&toks, source, d).ok_or_else(fail)?;
    let receiver = &source[toks[first].start..toks[d].start];
    let arg = |i: usize| -> &str {
        let (a, b) = args[i];
        &source[toks[a].start..toks[b].end]
    };
    let replace = |text: String| {
        Ok(vec![Edit {
            start: toks[first].start,
            end: toks[close].end,
            text,
        }])
    };
    let bracketed = |text: String| {
        if needs_brackets(&toks, source, first, close) {
            format!("({text})")
        } else {
            text
        }
    };
    match form {
        CallForm::NamespaceToMethod { method } => {
            let (&subject, rest) = args.split_first().ok_or_else(fail)?;
            let subject_text = if scan::is_postfix_chain(&toks, source, subject.0, subject.1)
                && !matches!(toks[subject.0].kind, Kind::Number)
            {
                source[toks[subject.0].start..toks[subject.1].end].to_string()
            } else {
                format!("({})", &source[toks[subject.0].start..toks[subject.1].end])
            };
            let rest: Vec<&str> = rest
                .iter()
                .map(|&(a, b)| &source[toks[a].start..toks[b].end])
                .collect();
            replace(format!("{subject_text}.{method}({})", rest.join(", ")))
        }
        CallForm::NamespaceToOperator { op } => {
            if args.len() != 2 {
                return Err(fail());
            }
            let text = format!(
                "{} {op} {}",
                operand_text(&toks, source, args[0], op),
                operand_text(&toks, source, args[1], op)
            );
            replace(bracketed(text))
        }
        CallForm::MethodToOperator { op } => {
            if args.len() != 1 {
                return Err(fail());
            }
            let text = format!(
                "{} {op} {}",
                receiver.trim_end(),
                operand_text(&toks, source, args[0], op)
            );
            replace(bracketed(text))
        }
        CallForm::IndexRead => {
            if args.len() != 1 {
                return Err(fail());
            }
            replace(format!("{}[{}]", receiver.trim_end(), arg(0)))
        }
        CallForm::IndexWrite => {
            let whole_statement =
                first == 0 && (close + 1 == toks.len() || toks[close + 1].kind == Kind::Comment);
            // `items[i] = x` assigns into a name or a property path
            // (grammar.ebnf `assignment_target`, issue #151):
            // `obj.items.set(i, x)` becomes `obj.items[i] = x`; a receiver
            // with a call or an index in it has no such form.
            let name_path = (first..d).all(|i| {
                if (i - first) % 2 == 0 {
                    toks[i].kind == Kind::Name
                } else {
                    toks[i].text(source) == "."
                }
            }) && (d - first) % 2 == 1;
            if args.len() != 2 || !whole_statement || !name_path {
                return Err(fail());
            }
            replace(format!("{}[{}] = {}", receiver.trim_end(), arg(0), arg(1)))
        }
        CallForm::NotIsEmpty => {
            let text = format!("not {}.isEmpty()", receiver.trim_end());
            let plain_before = first == 0
                || matches!(toks[first - 1].kind, Kind::Open | Kind::Comma)
                || (toks[first - 1].kind == Kind::Op && toks[first - 1].text(source) == "=")
                || (toks[first - 1].kind == Kind::Name
                    && matches!(
                        toks[first - 1].text(source),
                        "return" | "if" | "while" | "and" | "or" | "print"
                    ));
            replace(if plain_before {
                text
            } else {
                format!("({text})")
            })
        }
        CallForm::Helper { helper } => {
            let mut all = vec![receiver.trim_end().to_string()];
            all.extend((0..args.len()).map(|i| arg(i).to_string()));
            replace(format!("{helper}({})", all.join(", ")))
        }
        CallForm::Renamed { function, extra } => {
            let mut all: Vec<String> = (0..args.len()).map(|i| arg(i).to_string()).collect();
            if let Some(extra) = extra {
                all.push(extra.clone());
            }
            replace(format!(
                "{}.{function}({})",
                receiver.trim_end(),
                all.join(", ")
            ))
        }
        CallForm::JsonPath { steps, text_source } => {
            if args.len() != 2 || args[1].0 != args[1].1 || toks[args[1].0].kind != Kind::Str {
                return Err(fail());
            }
            let access: String = steps.iter().map(|step| json_step(step)).collect();
            let (a, b) = args[0];
            let source_text = &source[toks[a].start..toks[b].end];
            if !*text_source {
                let subject = if scan::is_postfix_chain(&toks, source, a, b) {
                    source_text.to_string()
                } else {
                    format!("({source_text})")
                };
                return replace(format!("{subject}{access}"));
            }
            // JSON text: the old call gave every value as text (a string as
            // it is, a number, boolean, list or object as its JSON text, ""
            // when missing). Which `asX()` the value needs depends on the
            // JSON, which only a person knows.
            Err(format!(
                "`json.get` on JSON text gave every value as text: read it with dots and \
                 brackets on the data, `json.textToData({source_text}){access}`, then \
                 `.asString()` for a string, `json.dataToText(...)` for the text of another \
                 value"
            ))
        }
        CallForm::OnErrorNone { function } => {
            let all: Vec<String> = (0..args.len()).map(|i| arg(i).to_string()).collect();
            let text = format!(
                "{}.{function}({}) onError none",
                receiver.trim_end(),
                all.join(", ")
            );
            let plain_before = first == 0
                || (toks[first - 1].kind == Kind::Op && toks[first - 1].text(source) == "=")
                || (toks[first - 1].kind == Kind::Name && toks[first - 1].text(source) == "return");
            let ends_line = close + 1 == toks.len() || toks[close + 1].kind == Kind::Comment;
            replace(if plain_before && ends_line {
                text
            } else {
                format!("({text})")
            })
        }
    }
}

/// One step of a `json.get` path as dot or bracket access: an index
/// `[0]`, a name `.title`, or any other key `["first name"]`.
fn json_step(step: &str) -> String {
    if let Some(index) = step
        .bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| step.parse::<u32>().ok())
        .flatten()
    {
        return format!("[{index}]");
    }
    let mut chars = step.chars();
    let name = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
        && !crate::parser::token_parser::old_forms::VALUE_WORDS.contains(&step);
    if name {
        format!(".{step}")
    } else {
        format!(
            "[\"{}\"]",
            step.replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('{', "\\{")
        )
    }
}

/// The source of a helper function a call rewrite uses (one tab deep, as
/// in a `functions:` section).
fn helper_source(helper: &str) -> Option<&'static str> {
    Some(match helper {
        "indexFrom" => {
            "\tinteger indexFrom(string text, string search, integer position)\n\
             \t\tinteger n = text.length()\n\
             \t\tinteger m = search.length()\n\
             \t\tinteger i = math.max(0, position)\n\
             \t\twhile i + m <= n\n\
             \t\t\tboolean same = true\n\
             \t\t\tinteger k = 0\n\
             \t\t\twhile same and k < m\n\
             \t\t\t\tif text.charCodeAt(i + k) != search.charCodeAt(k)\n\
             \t\t\t\t\tsame = false\n\
             \t\t\t\tk = k + 1\n\
             \t\t\tif same\n\
             \t\t\t\treturn i\n\
             \t\t\ti = i + 1\n\
             \t\treturn -1\n"
        }
        "lastIndexFrom" => {
            "\tinteger lastIndexFrom(string text, string search, integer position)\n\
             \t\tinteger m = search.length()\n\
             \t\tinteger i = math.min(position, text.length() - m)\n\
             \t\twhile i >= 0\n\
             \t\t\tboolean same = true\n\
             \t\t\tinteger k = 0\n\
             \t\t\twhile same and k < m\n\
             \t\t\t\tif text.charCodeAt(i + k) != search.charCodeAt(k)\n\
             \t\t\t\t\tsame = false\n\
             \t\t\t\tk = k + 1\n\
             \t\t\tif same\n\
             \t\t\t\treturn i\n\
             \t\t\ti = i - 1\n\
             \t\treturn -1\n"
        }
        "repeatText" => {
            "\tstring repeatText(string text, integer count)\n\
             \t\tstring repeated = \"\"\n\
             \t\tinteger done = 0\n\
             \t\twhile done < count\n\
             \t\t\trepeated = repeated + text\n\
             \t\t\tdone = done + 1\n\
             \t\treturn repeated\n"
        }
        _ => return None,
    })
}

/// An edit adding the helpers in `needed` that the file does not declare
/// yet, at the end of its last `functions:` section (or a new one).
fn helper_group(source: &str, needed: &BTreeSet<String>) -> Option<Group> {
    let declared = |name: &str| {
        source.lines().any(|l| {
            let t = l.trim_start();
            t.split_whitespace()
                .nth(1)
                .is_some_and(|w| w.starts_with(&format!("{name}(")))
        })
    };
    let missing: Vec<&str> = needed
        .iter()
        .map(String::as_str)
        .filter(|h| !declared(h))
        .collect();
    if missing.is_empty() {
        return None;
    }
    let last_section = source
        .lines()
        .rfind(|l| {
            !l.starts_with(['\t', ' ']) && !l.trim().is_empty() && !l.trim_start().starts_with("//")
        })
        .unwrap_or("");
    let mut text = String::new();
    if !source.is_empty() && !source.ends_with('\n') {
        text.push('\n');
    }
    if last_section.trim_end() != "functions:" {
        text.push_str("\nfunctions:\n");
    } else {
        text.push('\n');
    }
    let bodies: Vec<&str> = missing.iter().filter_map(|h| helper_source(h)).collect();
    text.push_str(&bodies.join("\n"));
    let rule = if missing == ["repeatText"] {
        "text-repeat"
    } else {
        "index-from"
    };
    Some(Group {
        rule,
        edits: vec![Edit {
            start: source.len(),
            end: source.len(),
            text,
        }],
        summary: Some(("(helper)".to_string(), missing.join(", "))),
    })
}

thread_local! {
    /// Old forms the compiler found in other files while it compiled a
    /// file (by canonical path): a page or module that only compiles inside
    /// its program is rewritten from these.
    static FOREIGN: std::cell::RefCell<HashMap<std::path::PathBuf, Vec<Site>>> =
        std::cell::RefCell::new(HashMap::new());
    /// New names given by renames in the current pass, with their scope
    /// (byte range).
    static RENAMED: std::cell::RefCell<Vec<(String, usize, usize)>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// Names given to new locals in the current pass, so two rewrites in
    /// one pass do not pick the same one.
    static RESERVED: std::cell::RefCell<BTreeSet<String>> =
        const { std::cell::RefCell::new(BTreeSet::new()) };
}

/// A local name for `value` that is not used anywhere in the file.
fn fresh_name(source: &str, value: &str) -> String {
    let name = fresh_name_unreserved(source, value);
    RESERVED.with(|r| r.borrow_mut().insert(name.clone()));
    name
}

fn fresh_name_unreserved(source: &str, value: &str) -> String {
    let words: Vec<&str> = scan::tokens(value, 0, value.len())
        .iter()
        .filter(|t| t.kind == Kind::Name)
        .map(|t| t.text(value))
        .filter(|w| !scan::is_boundary_word(w) && !w.starts_with('_'))
        .collect();
    let base = match words.as_slice() {
        [] => "value".to_string(),
        [one] => format!("{one}Value"),
        [.., a, b] => {
            let mut b = b.to_string();
            if let Some(first) = b.get(0..1) {
                b.replace_range(0..1, &first.to_uppercase());
            }
            format!("{a}{b}")
        }
    };
    let taken = |name: &str| {
        RESERVED.with(|r| r.borrow().contains(name))
            || scan::tokens(source, 0, source.len())
                .iter()
                .any(|t| t.kind == Kind::Name && t.text(source) == name)
    };
    if !taken(&base) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}{n}"))
        .find(|n| !taken(n))
        .unwrap_or(base)
}

/// `"{xs.length()}"` → `integer xsLength = xs.length()` on the line before
/// the statement and `"{xsLength}"` (decision 2.5).
fn placeholder_edits(
    source: &str,
    starts: &[usize],
    location: &SourceLocation,
    type_name: Option<&String>,
) -> Result<Vec<Edit>, String> {
    let fail =
        || "put the value in a variable first and use the variable in the placeholder".to_string();
    let (line_start, _) = scan::line_range(source, starts, location.line).ok_or_else(fail)?;
    let at = scan::offset_of(source, starts, location.line, location.column)
        .or(location.byte_start)
        .ok_or_else(fail)?;
    // The `{` before the value.
    let open = source[line_start..at]
        .rfind('{')
        .map(|i| line_start + i)
        .ok_or_else(fail)?;
    if !source[open + 1..at].trim().is_empty() {
        return Err(fail());
    }
    let close = crate::parser::token_parser::old_forms::skip_placeholder(source, open);
    if close <= open + 1 || source.as_bytes().get(close - 1) != Some(&b'}') {
        return Err(fail());
    }
    let value = source[open + 1..close - 1].trim().to_string();
    let (first_line, toks) = statement_tokens(source, starts, location.line);
    if let Some(reason) = hoist_blocker(source, starts, first_line, &toks) {
        return Err(format!("{}: {reason}", fail()));
    }
    let name = fresh_name(source, &value);
    let (declared, init) = match type_name {
        Some(t) => (t.clone(), value.clone()),
        None => {
            let toks = scan::tokens(&value, 0, value.len());
            let plain =
                !toks.is_empty() && scan::is_postfix_chain(&toks, &value, 0, toks.len() - 1);
            let init = if plain {
                format!("{value}.toString()")
            } else {
                format!("({value}).toString()")
            };
            ("string".to_string(), init)
        }
    };
    let indent = indentation(source, starts, first_line);
    let insert_at = starts[first_line - 1];
    Ok(vec![
        Edit {
            start: insert_at,
            end: insert_at,
            text: format!("{indent}{declared} {name} = {init}\n"),
        },
        Edit {
            start: open + 1,
            end: close - 1,
            text: name,
        },
    ])
}

/// `T x = if c then a else b` → `T x` and an `if` statement setting `x`
/// (decision 1.7).
fn if_expression_edits(
    source: &str,
    starts: &[usize],
    location: &SourceLocation,
    type_name: Option<&String>,
) -> Result<Vec<Edit>, String> {
    let fail = || "write an `if` statement that sets a variable".to_string();
    let at = locate(source, starts, location, "if").ok_or_else(fail)?;
    let (first_line, toks) = statement_tokens(source, starts, location.line);
    if first_line != location.line {
        return Err(fail());
    }
    let if_index = scan::token_at(&toks, at).ok_or_else(fail)?;
    let find = |word: &str, from: usize| {
        let mut depth = 0isize;
        for (i, t) in toks.iter().enumerate().skip(from) {
            match t.kind {
                Kind::Open => depth += 1,
                Kind::Close => depth -= 1,
                Kind::Name if depth == 0 && t.text(source) == word => return Some(i),
                _ => {}
            }
        }
        None
    };
    let then_index = find("then", if_index + 1).ok_or_else(fail)?;
    let else_index = find("else", then_index + 1).ok_or_else(fail)?;
    let (_, else_last) = scan::right_operand(&toks, source, else_index).ok_or_else(fail)?;
    // The else value is a comparison at most: stop at `and`/`or` (right_operand already does).
    let span = |a: usize, b: usize| source[toks[a].start..toks[b].end].trim().to_string();
    if then_index <= if_index + 1 || else_index <= then_index + 1 {
        return Err(fail());
    }
    let condition = span(if_index + 1, then_index - 1);
    let yes = span(then_index + 1, else_index - 1);
    let no = span(else_index + 1, else_last);
    let indent = indentation(source, starts, first_line);
    let (line_from, line_to) = scan::line_range(source, starts, first_line).ok_or_else(fail)?;
    let whole_rest = else_last + 1 == toks.len() || toks[else_last + 1].kind == Kind::Comment;
    let lead = &toks[0];
    let statement = |head: String, set: &dyn Fn(&str) -> String| {
        let mut out = String::new();
        if !head.is_empty() {
            out.push_str(&format!("{indent}{head}\n"));
        }
        out.push_str(&format!(
            "{indent}if {condition}\n{indent}\t{}\n",
            set(&yes)
        ));
        out.push_str(&format!("{indent}else\n{indent}\t{}", set(&no)));
        out
    };
    // `return if c then a else b`
    if whole_rest && if_index == 1 && lead.text(source) == "return" {
        let text = statement(String::new(), &|v| format!("return {v}"));
        return Ok(vec![Edit {
            start: line_from,
            end: line_to,
            text,
        }]);
    }
    // `T name = if ...` / `name = if ...`
    if whole_rest && if_index >= 2 && toks[if_index - 1].text(source) == "=" {
        let target = &toks[if_index - 2];
        let head_text = source[toks[0].start..toks[if_index - 1].start]
            .trim()
            .to_string();
        let name = target.text(source).to_string();
        let head = if if_index >= 3 {
            head_text
        } else {
            String::new()
        };
        let text = statement(head, &|v| format!("{name} = {v}"));
        return Ok(vec![Edit {
            start: line_from,
            end: line_to,
            text,
        }]);
    }
    // Any other place: a local before the statement.
    let Some(declared) = type_name else {
        return Err(fail());
    };
    if let Some(reason) = hoist_blocker(source, starts, first_line, &toks) {
        return Err(format!("{}: {reason}", fail()));
    }
    let name = fresh_name(source, "picked");
    let mut start = toks[if_index].start;
    let mut end = toks[else_last].end;
    // `(if ...)`: the brackets go with it, unless they are a call's.
    let call_bracket = if_index >= 2
        && matches!(toks[if_index - 2].kind, Kind::Name | Kind::Close)
        && (!scan::is_boundary_word(toks[if_index - 2].text(source))
            || matches!(toks[if_index - 2].text(source), "print" | "error"));
    if if_index > 0
        && !call_bracket
        && toks[if_index - 1].text(source) == "("
        && toks
            .get(else_last + 1)
            .is_some_and(|t| t.text(source) == ")")
    {
        start = toks[if_index - 1].start;
        end = toks[else_last + 1].end;
    }
    let text = statement(format!("{declared} {name}"), &|v| format!("{name} = {v}"));
    let insert_at = starts[first_line - 1];
    Ok(vec![
        Edit {
            start: insert_at,
            end: insert_at,
            text: format!("{text}\n"),
        },
        Edit {
            start,
            end,
            text: name,
        },
    ])
}

/// Apply the groups that do not overlap each other (the rest wait for the
/// next pass). Returns the new text, the original line of each new line and
/// the changes.
fn apply(source: &str, origin: &[usize], groups: Vec<Group>) -> (String, Vec<usize>, Vec<Change>) {
    let starts = scan::line_starts(source);
    let line_of = |offset: usize| match starts.binary_search(&offset) {
        Ok(i) => i + 1,
        Err(i) => i,
    };
    let mut taken: Vec<(usize, usize)> = Vec::new();
    let overlaps = |taken: &[(usize, usize)], e: &Edit| {
        taken.iter().any(|&(s, t)| {
            if e.start == e.end || s == t {
                // An insertion only clashes with an edit around it.
                (e.start > s && e.start < t) || (s > e.start && s < e.end)
            } else {
                e.start < t && s < e.end
            }
        })
    };
    let mut chosen: Vec<(&'static str, Vec<Edit>, Option<(String, String)>)> = Vec::new();
    for group in groups {
        if group.edits.iter().any(|e| overlaps(&taken, e)) {
            continue;
        }
        // Two edits of one group must not clash either.
        let mut ok = true;
        for (i, a) in group.edits.iter().enumerate() {
            for b in group.edits.iter().skip(i + 1) {
                if a.start < b.end && b.start < a.end {
                    ok = false;
                }
            }
        }
        if !ok {
            continue;
        }
        taken.extend(group.edits.iter().map(|e| (e.start, e.end)));
        chosen.push((group.rule, group.edits, group.summary));
    }

    // Report each group as the lines it touches, before and after.
    let mut changes = Vec::new();
    for (rule, edits, summary) in &chosen {
        if let Some((old, new)) = summary {
            let first = edits.iter().map(|e| e.start).min().unwrap_or(0);
            let line = line_of(first).max(1);
            changes.push(Change {
                line: origin.get(line - 1).copied().unwrap_or(line),
                rule,
                before: if edits.len() == 1 {
                    old.clone()
                } else {
                    format!("{old} ({} uses)", edits.len())
                },
                after: new.clone(),
            });
            continue;
        }
        let first = edits.iter().map(|e| e.start).min().unwrap_or(0);
        let last = edits.iter().map(|e| e.end).max().unwrap_or(0);
        let (line_a, line_b) = (line_of(first), line_of(last.max(first)));
        let from = starts[line_a - 1];
        let to = scan::line_range(source, &starts, line_b).map_or(source.len(), |r| r.1);
        let before = source[from..to].to_string();
        let mut sorted = edits.clone();
        sorted.sort_by_key(|e| std::cmp::Reverse(e.start));
        let mut after = before.clone();
        for e in &sorted {
            after.replace_range(e.start - from..e.end - from, &e.text);
        }
        changes.push(Change {
            line: origin.get(line_a - 1).copied().unwrap_or(line_a),
            rule,
            before,
            after,
        });
    }

    // Apply everything, from the end, and carry the line origins along.
    let mut all: Vec<Edit> = chosen.into_iter().flat_map(|(_, e, _)| e).collect();
    all.sort_by_key(|e| (e.start, e.end));
    let mut out = String::with_capacity(source.len());
    let mut out_origin: Vec<usize> = Vec::new();
    let mut cursor = 0usize;
    let push = |out: &mut String, out_origin: &mut Vec<usize>, text: &str, src_line: usize| {
        if out_origin.is_empty() {
            out_origin.push(src_line);
        }
        for ch in text.chars() {
            out.push(ch);
            if ch == '\n' {
                out_origin.push(src_line);
            }
        }
    };
    for e in &all {
        // Unchanged text keeps its own lines.
        for (i, ch) in source[cursor..e.start].char_indices() {
            let line = line_of(cursor + i);
            if out_origin.is_empty() {
                out_origin.push(origin.get(line - 1).copied().unwrap_or(line));
            }
            out.push(ch);
            if ch == '\n' {
                let next = line + 1;
                out_origin.push(origin.get(next - 1).copied().unwrap_or(next));
            }
        }
        let line = line_of(e.start);
        let o = origin.get(line - 1).copied().unwrap_or(line);
        push(&mut out, &mut out_origin, &e.text, o);
        cursor = e.end;
    }
    for (i, ch) in source[cursor..].char_indices() {
        let line = line_of(cursor + i);
        if out_origin.is_empty() {
            out_origin.push(origin.get(line - 1).copied().unwrap_or(line));
        }
        out.push(ch);
        if ch == '\n' {
            let next = line + 1;
            out_origin.push(origin.get(next - 1).copied().unwrap_or(next));
        }
    }
    if out_origin.is_empty() {
        out_origin.push(1);
    }
    (out, out_origin, changes)
}

/// Whether a path looks like a plugin's source (`<plugin>/src/*.cln` next
/// to a `plugin.toml`).
pub fn is_plugin_source(path: &Path) -> bool {
    path.parent()
        .filter(|dir| dir.file_name().is_some_and(|n| n == "src"))
        .and_then(Path::parent)
        .is_some_and(|plugin| plugin.join("plugin.toml").is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_inside_a_longer_name_is_not_the_word() {
        assert!(whole_word("x = null", 4, "null"));
        assert!(!whole_word("ok_null and y", 3, "null"));
        assert!(!whole_word("nullable", 0, "null"));
        assert!(whole_word("a == none", 2, "=="));
    }

    #[test]
    fn a_moved_line_is_found_only_by_the_whole_word() {
        // A plugin placed the old form a line off; the nearby line only has
        // `null` inside a name, so the site is not rewritten there.
        let source = "start:\n\tboolean ok_null = true\n\tprint(ok_null)\n";
        let starts = scan::line_starts(source);
        let location = SourceLocation {
            line: 2,
            column: 1,
            file: String::new(),
            byte_start: None,
            byte_end: None,
        };
        assert_eq!(locate(source, &starts, &location, "null"), None);
    }
}

/// The place of a top-level section (decision 1.11): `None` for a block
/// with no fixed place (it stays after the section it follows).
fn section_place(line: &str) -> Option<u8> {
    let word: String = line
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    let after = &line[word.len()..];
    let colon = after.trim_start().starts_with(':');
    match word.as_str() {
        "libraries" | "plugins" if colon => Some(0),
        "import" if colon => Some(1),
        "source" if colon => Some(2),
        "start" if colon => Some(3),
        "state" | "constant" if colon => Some(4),
        "can" if !colon => Some(5),
        "class" if !colon => Some(6),
        "functions" if colon => Some(7),
        "watch" if !colon => Some(8),
        "tests" if colon => Some(9),
        _ => None,
    }
}

/// The file with its top-level sections in the one order (decision 1.11),
/// as one edit, with the new order for the report. Each section keeps the
/// comment lines written right above it; the comments at the top of the
/// file stay there. A block with no fixed place stays after the section it
/// follows.
fn section_order_edit(source: &str) -> Option<(Edit, String)> {
    let lines: Vec<&str> = source.split_inclusive('\n').collect();
    let mut kinds = Vec::with_capacity(lines.len());
    // 0 blank, 1 top-level comment, 2 section start, 3 other.
    let mut in_block_comment = false;
    for line in &lines {
        let t = line.trim_end_matches(['\n', '\r']);
        let kind = if in_block_comment {
            if t.contains("*/") {
                in_block_comment = false;
            }
            1
        } else if t.trim().is_empty() {
            0
        } else if t.starts_with("//") {
            1
        } else if t.starts_with("/*") {
            in_block_comment = !t.contains("*/");
            1
        } else if t.starts_with(['\t', ' ']) {
            3
        } else {
            2
        };
        kinds.push(kind);
    }
    let section_starts: Vec<usize> = (0..lines.len()).filter(|&i| kinds[i] == 2).collect();
    let first = *section_starts.first()?;
    // Where each section's text begins: its comment lines right above it.
    let begin = |start: usize, floor: usize| {
        let mut b = start;
        while b > floor && kinds[b - 1] == 1 {
            b -= 1;
        }
        b
    };
    // The comments at the top of the file stay there, unless they sit right
    // on the first section with a blank line above them.
    let mut preamble_end = begin(first, 0);
    if preamble_end == 0 || kinds[..preamble_end].iter().all(|k| *k != 0) {
        preamble_end = first;
        if kinds[..first].contains(&0) {
            preamble_end = begin(first, 0);
        }
    }
    let mut chunks: Vec<(Option<u8>, String)> = Vec::new();
    for (n, &start) in section_starts.iter().enumerate() {
        let from = if n == 0 {
            preamble_end
        } else {
            begin(start, section_starts[n - 1] + 1)
        };
        let to = match section_starts.get(n + 1) {
            Some(&next) => begin(next, start + 1),
            None => lines.len(),
        };
        let text: String = lines[from..to].concat();
        chunks.push((section_place(lines[start]), text));
    }
    let mut keyed: Vec<(i16, usize, String)> = Vec::new();
    let mut last: i16 = -1;
    for (n, (place, text)) in chunks.into_iter().enumerate() {
        if let Some(p) = place {
            last = p as i16;
        }
        keyed.push((last, n, text));
    }
    let mut sorted = keyed.clone();
    sorted.sort_by_key(|(k, n, _)| (*k, *n));
    if sorted.iter().map(|c| c.1).eq(keyed.iter().map(|c| c.1)) {
        return None;
    }
    let mut body = String::new();
    let count = sorted.len();
    for (i, (_, _, text)) in sorted.iter().enumerate() {
        let trimmed = text.trim_end_matches(['\n', '\r', '\t', ' ']);
        body.push_str(trimmed);
        body.push('\n');
        if i + 1 < count {
            body.push('\n');
        }
    }
    let start: usize = lines[..preamble_end].iter().map(|l| l.len()).sum();
    let order = sorted
        .iter()
        .filter_map(|(_, _, text)| {
            text.lines()
                .find(|l| {
                    !l.trim().is_empty() && !l.starts_with("//") && !l.starts_with(['\t', ' '])
                })
                .map(|l| {
                    l.trim_end_matches(':')
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .to_string()
                })
        })
        .collect::<Vec<_>>()
        .join(", ");
    Some((
        Edit {
            start,
            end: source.len(),
            text: body,
        },
        order,
    ))
}

/// `plugins:` and its indented names (the location is the `plugins` word)
/// → `libraries: <names>` (decision 2.2). The section order rule then
/// moves the line to the top.
fn libraries_edit(
    source: &str,
    starts: &[usize],
    location: &SourceLocation,
    names: &[String],
) -> Option<Edit> {
    let (from, header_end) = scan::line_range(source, starts, location.line)?;
    if !source[from..header_end].starts_with("plugins") {
        return None;
    }
    let mut end = header_end;
    let mut line = location.line + 1;
    while let Some((a, b)) = scan::line_range(source, starts, line) {
        let text = &source[a..b];
        if text.trim().is_empty() {
            // A blank line inside the list continues it only when names follow.
            line += 1;
            continue;
        }
        if !text.starts_with(['\t', ' ']) {
            break;
        }
        end = b;
        line += 1;
    }
    let text = if names.is_empty() {
        String::new()
    } else {
        format!("libraries: {}", names.join(", "))
    };
    Some(Edit {
        start: from,
        end,
        text,
    })
}

/// The block whose first line is at the location, `remove` tabs too deep
/// (decision 1.11): that line and every line after it that is at least as
/// deep move `remove` tabs left.
fn reindent_edits(
    source: &str,
    starts: &[usize],
    location: &SourceLocation,
    remove: usize,
) -> Option<Vec<Edit>> {
    let tabs = |text: &str| text.chars().take_while(|c| *c == '\t').count();
    let (a, b) = scan::line_range(source, starts, location.line)?;
    let depth = tabs(&source[a..b]);
    if depth < remove || remove == 0 {
        return None;
    }
    let mut edits = Vec::new();
    // Comment lines right above the block's first line belong to it (a
    // comment line opens no block, so the site is the first code line).
    let mut line = location.line;
    while line > 1 {
        let Some((a, b)) = scan::line_range(source, starts, line - 1) else {
            break;
        };
        let text = &source[a..b];
        if tabs(text) >= depth && text.trim_start().starts_with("//") {
            line -= 1;
        } else {
            break;
        }
    }
    while let Some((a, b)) = scan::line_range(source, starts, line) {
        let text = &source[a..b];
        if text.trim().is_empty() {
            line += 1;
            continue;
        }
        if tabs(text) < depth {
            break;
        }
        edits.push(Edit {
            start: a,
            end: a + remove,
            text: String::new(),
        });
        line += 1;
    }
    Some(edits)
}

/// The first line from `line` on that is not blank.
fn first_code_line(source: &str, starts: &[usize], mut line: usize) -> Option<usize> {
    loop {
        let (a, b) = scan::line_range(source, starts, line)?;
        if !source[a..b].trim().is_empty() {
            return Some(line);
        }
        line += 1;
    }
}

/// The leading tabs and spaces of a line.
fn line_indent(text: &str) -> &str {
    &text[..text.len() - text.trim_start_matches([' ', '\t']).len()]
}

/// Line `line` replaced by `lines`, each behind the line's indentation.
fn replace_line_edit(
    source: &str,
    starts: &[usize],
    line: usize,
    lines: &[String],
) -> Option<Edit> {
    let (from, to) = scan::line_range(source, starts, line)?;
    let indent = line_indent(&source[from..to]).to_string();
    let text = lines
        .iter()
        .map(|l| format!("{indent}{l}"))
        .collect::<Vec<_>>()
        .join("\n");
    Some(Edit {
        start: from,
        end: to,
        text,
    })
}

/// The header on line `line` goes away (with its newline) and every line
/// of its block, the lines indented deeper below it, moves one tab left.
fn unwrap_block_edits(source: &str, starts: &[usize], line: usize) -> Option<Vec<Edit>> {
    let tabs = |text: &str| text.chars().take_while(|c| *c == '\t').count();
    let (a, b) = scan::line_range(source, starts, line)?;
    let depth = tabs(&source[a..b]);
    let end = if b < source.len() { b + 1 } else { b };
    let mut edits = vec![Edit {
        start: a,
        end,
        text: String::new(),
    }];
    let mut next = line + 1;
    while let Some((a, b)) = scan::line_range(source, starts, next) {
        let text = &source[a..b];
        if !text.trim().is_empty() {
            if tabs(text) <= depth {
                break;
            }
            edits.push(Edit {
                start: a,
                end: a + 1,
                text: String::new(),
            });
        }
        next += 1;
    }
    (edits.len() > 1).then_some(edits)
}

/// `require c` → `before:` + `\tc` (or only `\tc` when the line before is
/// another `require` of the same run).
fn contract_line_edit(
    source: &str,
    starts: &[usize],
    location: &SourceLocation,
    keyword: &str,
    block: &str,
) -> Option<Edit> {
    let at = locate(source, starts, location, keyword)?;
    let (from, to) = scan::line_range(source, starts, location.line)?;
    let indent = line_indent(&source[from..to]);
    if from + indent.len() != at {
        return None;
    }
    let rest = &source[at + keyword.len()..to];
    if !rest.starts_with([' ', '\t']) {
        return None;
    }
    // The previous line with code, skipping blank lines and comments.
    let mut continues = false;
    let mut line = location.line;
    while line > 1 {
        line -= 1;
        let Some((a, b)) = scan::line_range(source, starts, line) else {
            break;
        };
        let text = &source[a..b];
        let trimmed = text.trim_start();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        continues = line_indent(text) == indent
            && trimmed.starts_with(keyword)
            && trimmed[keyword.len()..].starts_with([' ', '\t']);
        break;
    }
    let condition = rest.trim_start_matches([' ', '\t']);
    let text = if continues {
        format!("\t{condition}")
    } else {
        format!("{block}:\n{indent}\t{condition}")
    };
    Some(Edit {
        start: at,
        end: to,
        text,
    })
}

/// `path` added to the file's `import:` section, or a new section with it
/// (after `libraries:` when there is one). `None` when it is listed already.
/// Every path of `paths` not listed yet, added with one edit.
fn add_imports_edit(source: &str, paths: &[String]) -> Option<Edit> {
    let mut edit: Option<Edit> = None;
    for path in paths {
        let Some(next) = add_import_edit(source, path) else {
            continue;
        };
        match &mut edit {
            None => edit = Some(next),
            Some(edit) => {
                // Every path goes to the same place: the end of the
                // section, or the new section (which ends with a blank
                // line when it opens the file).
                let line = format!("\t{path}\n");
                if edit.text.ends_with("\n\n") {
                    let at = edit.text.len() - 1;
                    edit.text.insert_str(at, &line);
                } else {
                    edit.text.push_str(&line);
                }
            }
        }
    }
    edit
}

fn add_import_edit(source: &str, path: &str) -> Option<Edit> {
    let lines: Vec<&str> = source.split_inclusive('\n').collect();
    let mut offset = 0;
    let mut import_at: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        if line.trim_end().starts_with("import:") && !line.starts_with(['\t', ' ']) {
            import_at = Some(i);
            break;
        }
    }
    if let Some(i) = import_at {
        offset = lines[..=i].iter().map(|l| l.len()).sum();
        let mut j = i + 1;
        while j < lines.len() && (lines[j].starts_with(['\t', ' ']) || lines[j].trim().is_empty()) {
            if lines[j].trim() == path || lines[j].trim().starts_with(&format!("{path} ")) {
                return None;
            }
            if !lines[j].trim().is_empty() {
                offset = lines[..=j].iter().map(|l| l.len()).sum();
            }
            j += 1;
        }
        let mut text = format!("\t{path}\n");
        if !source[..offset].ends_with('\n') {
            text.insert(0, '\n');
        }
        return Some(Edit {
            start: offset,
            end: offset,
            text,
        });
    }
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim_end();
        if t.is_empty() || t.starts_with("//") || t.starts_with(['\t', ' ']) {
            continue;
        }
        if t.starts_with("libraries:") {
            let at: usize = lines[..=i].iter().map(|l| l.len()).sum();
            let lead = if line.ends_with('\n') { "" } else { "\n" };
            return Some(Edit {
                start: at,
                end: at,
                text: format!("{lead}\nimport:\n\t{path}\n"),
            });
        }
        let at: usize = lines[..i].iter().map(|l| l.len()).sum();
        return Some(Edit {
            start: at,
            end: at,
            text: format!("import:\n\t{path}\n\n"),
        });
    }
    let _ = offset;
    None
}

#[cfg(test)]
mod phase4b_tests {
    use super::*;

    fn apply_one(source: &str, edit: Edit) -> String {
        let mut out = source.to_string();
        out.replace_range(edit.start..edit.end, &edit.text);
        out
    }

    fn apply_all(source: &str, mut edits: Vec<Edit>) -> String {
        edits.sort_by_key(|e| std::cmp::Reverse(e.start));
        let mut out = source.to_string();
        for e in edits {
            out.replace_range(e.start..e.end, &e.text);
        }
        out
    }

    fn at_line(line: usize) -> SourceLocation {
        SourceLocation {
            file: "t.cln".to_string(),
            line,
            column: 1,
            byte_start: None,
            byte_end: None,
        }
    }

    #[test]
    fn sections_move_with_their_comments() {
        let source = "// Test: order\n\nfunctions:\n\tinteger one()\n\t\treturn 1\n\n// state\nstate:\n\tinteger n = 1\n\nstart:\n\tprint(one())\n";
        let (edit, order) = section_order_edit(source).expect("out of order");
        assert_eq!(order, "start, state, functions");
        assert_eq!(
            apply_one(source, edit),
            "// Test: order\n\nstart:\n\tprint(one())\n\n// state\nstate:\n\tinteger n = 1\n\nfunctions:\n\tinteger one()\n\t\treturn 1\n"
        );
    }

    #[test]
    fn sections_in_order_need_no_edit() {
        let source = "libraries: server\n\nimport:\n\tapp/utils\n\nstart:\n\tprint(1)\n\nfunctions:\n\tinteger one()\n\t\treturn 1\n";
        assert!(section_order_edit(source).is_none());
    }

    #[test]
    fn a_block_without_a_place_stays_after_the_section_before_it() {
        let source = "functions:\n\tinteger one()\n\t\treturn 1\n\nendpoints:\n\tGET \"/\":\n\t\treturn \"x\"\n\nstart:\n\tprint(1)\n";
        let (edit, _) = section_order_edit(source).unwrap();
        assert_eq!(
            apply_one(source, edit),
            "start:\n\tprint(1)\n\nfunctions:\n\tinteger one()\n\t\treturn 1\n\nendpoints:\n\tGET \"/\":\n\t\treturn \"x\"\n"
        );
    }

    #[test]
    fn plugins_block_becomes_one_libraries_line() {
        let source = "import:\n\tapp/utils\n\nplugins:\n\tframe.server\n\tframe.data\n\nstart:\n\tprint(1)\n";
        let starts = scan::line_starts(source);
        let edit = libraries_edit(
            source,
            &starts,
            &at_line(4),
            &["server".to_string(), "data".to_string()],
        )
        .unwrap();
        assert_eq!(
            apply_one(source, edit),
            "import:\n\tapp/utils\n\nlibraries: server, data\n\nstart:\n\tprint(1)\n"
        );
    }

    #[test]
    fn an_over_indented_block_moves_left_with_its_inner_lines() {
        let source = "start:\n\tif a\n\t\t\t// first\n\t\t\tprint(1)\n\t\t\tif b\n\t\t\t\tprint(2)\n\tprint(3)\n";
        let starts = scan::line_starts(source);
        let edits = reindent_edits(source, &starts, &at_line(4), 1).unwrap();
        assert_eq!(
            apply_all(source, edits),
            "start:\n\tif a\n\t\t// first\n\t\tprint(1)\n\t\tif b\n\t\t\tprint(2)\n\tprint(3)\n"
        );
    }

    #[test]
    fn a_missing_import_joins_the_import_section_or_starts_one() {
        let with = "import:\n\tapp/one\n\nstart:\n\tprint(1)\n";
        assert_eq!(
            apply_one(with, add_import_edit(with, "app/two").unwrap()),
            "import:\n\tapp/one\n\tapp/two\n\nstart:\n\tprint(1)\n"
        );
        assert!(add_import_edit(with, "app/one").is_none());
        let without = "// header\n\nstart:\n\tprint(1)\n";
        assert_eq!(
            apply_one(without, add_import_edit(without, "app/two").unwrap()),
            "// header\n\nimport:\n\tapp/two\n\nstart:\n\tprint(1)\n"
        );
        let libs = "libraries: server\n\nstart:\n\tprint(1)\n";
        assert_eq!(
            apply_one(libs, add_import_edit(libs, "app/two").unwrap()),
            "libraries: server\n\nimport:\n\tapp/two\n\nstart:\n\tprint(1)\n"
        );
    }
}

/// Every bare `old` (not after a dot; with `before_dot`, only when a dot
/// follows) outside the `import:` section, as `new`.
fn rename_uses_edits(source: &str, old: &str, new: &str, before_dot: bool) -> Vec<Edit> {
    // The `import:` section: from its header to the next top-level line.
    let mut skip: Option<(usize, usize)> = None;
    let mut offset = 0;
    let mut in_import = false;
    let mut import_start = 0;
    for line in source.split_inclusive('\n') {
        let top = !line.starts_with(['\t', ' ']) && !line.trim().is_empty();
        if in_import && top {
            skip = Some((import_start, offset));
            in_import = false;
        }
        if top && line.starts_with("import:") {
            in_import = true;
            import_start = offset;
        }
        offset += line.len();
    }
    if in_import {
        skip = Some((import_start, source.len()));
    }
    let toks = scan::tokens(source, 0, source.len());
    let mut edits = Vec::new();
    for (i, tok) in toks.iter().enumerate() {
        if tok.kind != Kind::Name || tok.text(source) != old {
            continue;
        }
        if skip.is_some_and(|(a, b)| tok.start >= a && tok.start < b) {
            continue;
        }
        if i > 0 && toks[i - 1].kind == Kind::Dot {
            continue;
        }
        if before_dot && toks.get(i + 1).is_none_or(|t| t.kind != Kind::Dot) {
            continue;
        }
        edits.push(Edit {
            start: tok.start,
            end: tok.end,
            text: new.to_string(),
        });
    }
    edits
}

/// ERR-11: ` onError:` at the end of the code on `statement_line` (before a
/// trailing comment) and the stand-alone `onError:` line deleted.
fn join_error_region_edits(
    source: &str,
    starts: &[usize],
    statement_line: usize,
    handler_line: usize,
) -> Option<Vec<Edit>> {
    let (from, to) = scan::line_range(source, starts, statement_line)?;
    let code_end = scan::tokens(source, from, to)
        .iter()
        .rev()
        .find(|t| !matches!(t.kind, scan::Kind::Comment))?
        .end;
    let (h_from, h_to) = scan::line_range(source, starts, handler_line)?;
    if source[h_from..h_to].trim() != "onError:" {
        return None;
    }
    let h_end = if h_to < source.len() { h_to + 1 } else { h_to };
    Some(vec![
        Edit {
            start: code_end,
            end: code_end,
            text: " onError:".to_string(),
        },
        Edit {
            start: h_from,
            end: h_end,
            text: String::new(),
        },
    ])
}

/// Delete lines `first..=last` (1-based), and the blank line after them when
/// the line before is blank or there is none.
fn delete_block_edit(source: &str, starts: &[usize], first: usize, last: usize) -> Option<Edit> {
    let (from, _) = scan::line_range(source, starts, first)?;
    let (_, to) = scan::line_range(source, starts, last)?;
    let mut end = if to < source.len() { to + 1 } else { to };
    let blank_before = first == 1
        || scan::line_range(source, starts, first - 1)
            .is_some_and(|(a, b)| source[a..b].trim().is_empty());
    if blank_before {
        if let Some((a, b)) = scan::line_range(source, starts, last + 1) {
            if source[a..b].trim().is_empty() {
                end = if b < source.len() { b + 1 } else { b };
            }
        }
    }
    Some(Edit {
        start: from,
        end,
        text: String::new(),
    })
}
