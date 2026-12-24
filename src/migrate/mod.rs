//! `cln migrate`: rewrite code that uses forms the convergence phases
//! removed (foundation/convergence/PHASE4_PLAN.md, "The rewrite tool").
//!
//! The compiler is the one place that knows each old form: every check that
//! rejects one also records it while `cln migrate` runs (see
//! [`collector`]). [`engine`] turns those records into edits, applies them
//! and runs the compiler again until nothing is left. A case it cannot
//! rewrite safely is reported as a to-do with file and line.
//!
//! `.md` files are migrated block by block (```clean and ```cln fences); a
//! block that is not a whole program is checked inside a `start:` section.

pub mod auth;
pub mod bytes;
pub mod canvas;
pub mod client;
pub mod collector;
pub mod data;
pub mod engine;
pub mod files;
pub mod jobs;
pub mod locale;
pub mod mcp;
pub mod rules;
pub mod scan;
pub mod server;
pub mod ui;
pub mod validator;

pub use engine::{Change, Outcome, Todo};

use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// What `cln migrate` was asked to do.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Apply the changes (otherwise only list them).
    pub write: bool,
    /// Only this rule.
    pub rule: Option<String>,
    /// Print one JSON report on stdout instead of text lines (`--json`).
    pub json: bool,
}

/// The `--json` report: every line the text report would print, as data.
#[derive(Default)]
struct JsonReport {
    changes: Vec<serde_json::Value>,
    todos: Vec<serde_json::Value>,
    notes: Vec<serde_json::Value>,
    new_files: Vec<serde_json::Value>,
    removed_files: Vec<String>,
}

/// Folders never searched for files. `archive` holds retired documents and
/// code kept for history (e.g. `foundation/docs/archive/`, the retired
/// specification): they show removed forms on purpose.
const SKIPPED_DIRS: &[&str] = &[
    "archive",
    ".git",
    "target",
    "node_modules",
    ".worktrees",
    "_backup",
    "dist",
    ".data",
    "output",
];

/// Every `.cln` and `.md` file under the given paths.
pub fn collect_files(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for path in paths {
        if path.is_file() {
            out.push(path.clone());
        } else if path.is_dir() {
            walk(path, &mut out);
        }
    }
    out.sort();
    out.dedup();
    out
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if path.is_dir() {
            if !SKIPPED_DIRS.contains(&name) {
                walk(&path, out);
            }
        } else if name.ends_with(".cln") || name.ends_with(".md") || name.ends_with(".html") {
            out.push(path);
        }
    }
}

/// A line that keeps a file out of `cln migrate`: a test that checks the
/// compiler rejects an old form has to keep that form.
pub const KEEP_MARKER: &str = "// cln migrate: keep";

/// Migrate one file's text (`.cln` or `.md`).
pub fn migrate_file_text(path: &Path, text: &str, rule: Option<&str>) -> Outcome {
    // In a `.md` file the marker keeps only the code block it is in.
    let is_markdown = path.extension().is_some_and(|e| e == "md");
    if !is_markdown
        && text
            .lines()
            .any(|l| l.trim_start().starts_with(KEEP_MARKER))
    {
        return Outcome {
            source: text.to_string(),
            ..Outcome::default()
        };
    }
    if path.extension().is_some_and(|e| e == "md") {
        migrate_markdown(path, text, rule)
    } else if path.extension().is_some_and(|e| e == "html") {
        // A page or layout of the ui library: only its template forms. Other
        // `.html` files (content, static files) are not templates.
        if !ui::is_ui_html(&path.to_string_lossy()) {
            return Outcome {
                source: text.to_string(),
                ..Outcome::default()
            };
        }
        let out = ui::rewrite_html(text, rule);
        Outcome {
            source: out.source,
            changes: out.changes,
            todos: out.todos,
            ..Outcome::default()
        }
    } else {
        engine::migrate_source(text, &path.to_string_lossy(), rule)
    }
}

/// Whether a code block is a whole program (it has a section at the top
/// level) rather than a few statements.
fn is_whole_program(code: &str) -> bool {
    code.lines().any(|line| {
        let t = line.trim_end();
        !t.starts_with(['\t', ' ']) && !t.is_empty() && !t.starts_with("//") && {
            let head = t.split_whitespace().next().unwrap_or("");
            t.ends_with(':')
                || matches!(
                    head,
                    "class" | "functions:" | "start:" | "plugins:" | "import:"
                )
                || t.starts_with("package:")
        }
    })
}

/// Migrate the Clean code blocks of a Markdown file.
fn migrate_markdown(path: &Path, text: &str, rule: Option<&str>) -> Outcome {
    let mut out = String::with_capacity(text.len());
    let mut outcome = Outcome::default();
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut i = 0;
    let mut block_number = 0;
    while i < lines.len() {
        let line = lines[i];
        let fence = line.trim_start();
        let is_clean_fence = fence.starts_with("```clean") || fence.starts_with("```cln");
        if !is_clean_fence {
            out.push_str(line);
            i += 1;
            continue;
        }
        out.push_str(line);
        let fence_line = i + 1;
        let indent: String = line.chars().take_while(|c| *c == ' ').collect();
        i += 1;
        let body_start = i;
        while i < lines.len() && !lines[i].trim_start().starts_with("```") {
            i += 1;
        }
        let body: String = lines[body_start..i]
            .iter()
            .map(|l| l.strip_prefix(indent.as_str()).unwrap_or(l))
            .collect();
        block_number += 1;
        // A block that shows an old form on purpose (a "fails" example)
        // carries the keep marker and is left as it is.
        if body
            .lines()
            .any(|l| l.trim_start().starts_with(KEEP_MARKER))
        {
            for l in &lines[body_start..i] {
                out.push_str(l);
            }
            continue;
        }
        let block_path = path.with_file_name(format!(
            "{}.block{}.cln",
            path.file_stem().and_then(|s| s.to_str()).unwrap_or("doc"),
            block_number
        ));
        let block_path = block_path.to_string_lossy().to_string();
        let whole = is_whole_program(&body);
        // A snippet shown inside a block is indented already: it is read
        // from its own first level, and keeps its indentation.
        let base = if whole {
            0
        } else {
            body.lines()
                .filter(|l| !l.trim().is_empty())
                .map(|l| l.chars().take_while(|c| *c == '\t').count())
                .min()
                .unwrap_or(0)
        };
        let (source, shift) = if whole {
            (body.clone(), 0)
        } else {
            let wrapped: String = body
                .split_inclusive('\n')
                .map(|l| {
                    if l.trim().is_empty() {
                        l.to_string()
                    } else {
                        format!("\t{}", &l[base.min(l.len())..])
                    }
                })
                .collect();
            (format!("start:\n{wrapped}"), 1)
        };
        let block = engine::migrate_source(&source, &block_path, rule);
        let mut migrated = block.source.clone();
        if !whole {
            migrated = migrated
                .split_once('\n')
                .map(|(_, rest)| rest.to_string())
                .unwrap_or_default()
                .split_inclusive('\n')
                .map(|l| {
                    let l = l.strip_prefix('\t').unwrap_or(l);
                    if l.trim().is_empty() {
                        l.to_string()
                    } else {
                        format!("{}{l}", "\t".repeat(base))
                    }
                })
                .collect();
        }
        let to_doc_line = |l: usize| {
            if l == 0 {
                0
            } else {
                fence_line + l.saturating_sub(shift)
            }
        };
        for change in block.changes {
            outcome.changes.push(Change {
                line: to_doc_line(change.line),
                ..change
            });
        }
        for todo in block.todos {
            outcome.todos.push(Todo {
                line: to_doc_line(todo.line),
                ..todo
            });
        }
        // A snippet usually does not compile on its own; only say so when
        // nothing could be checked at all.
        if !block.notes.is_empty() && whole {
            outcome
                .notes
                .push(format!("block at line {fence_line}: {}", block.notes[0]));
        }
        for l in migrated.split_inclusive('\n') {
            out.push_str(&indent);
            out.push_str(l);
        }
        if !migrated.is_empty() && !migrated.ends_with('\n') {
            out.push('\n');
        }
        if i < lines.len() {
            out.push_str(lines[i]);
            i += 1;
        }
    }
    outcome.source = out;
    outcome
}

/// Migrate every file under `paths`; prints the report. Exit code: 0 when
/// nothing is left to do, 1 when `--check` found changes or to-dos, 2 when
/// `--write` left to-dos.
pub fn run(paths: &[PathBuf], options: &Options) -> i32 {
    if let Some(rule) = &options.rule {
        if rules::find(rule).is_none() {
            eprintln!(
                "error: unknown rule `{rule}`; rules: {}",
                rules::RULES
                    .iter()
                    .map(|r| r.id)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            return 2;
        }
    }
    // A path that does not exist is a usage error, so a mistyped path in a
    // CI check fails instead of passing with "0 files checked".
    if let Some(missing) = paths.iter().find(|p| !p.exists()) {
        eprintln!("error: no such file or folder: {}", missing.display());
        return 2;
    }
    let files = collect_files(paths);
    let (mut changed_files, mut change_count, mut todo_count) = (0, 0, 0);
    let mut json = JsonReport::default();
    // A to-do is printed and counted once per round: the old forms of a
    // page are found both in its own pass and while compiling the entry
    // file that imports it.
    let mut report = |path: &Path,
                      text: &str,
                      outcome: &Outcome,
                      todos: &mut usize,
                      seen: &mut HashSet<(String, usize, String)>|
     -> bool {
        let shown = path.display();
        let file = shown.to_string();
        for change in &outcome.changes {
            if options.json {
                json.changes.push(serde_json::json!({
                    "file": file,
                    "line": change.line,
                    "rule": change.rule,
                    "before": change.before,
                    "after": change.after,
                }));
            } else {
                println!(
                    "{shown}:{}: [{}] {} → {}",
                    change.line,
                    change.rule,
                    one_line(&change.before),
                    one_line(&change.after)
                );
            }
        }
        for todo in &outcome.todos {
            if !seen.insert((file.clone(), todo.line, todo.message.clone())) {
                continue;
            }
            if options.json {
                json.todos.push(serde_json::json!({
                    "file": file,
                    "line": todo.line,
                    "rule": todo.rule,
                    "message": todo.message,
                }));
            } else {
                println!(
                    "{shown}:{}: [{}] TODO {}",
                    todo.line, todo.rule, todo.message
                );
            }
            *todos += 1;
        }
        for note in &outcome.notes {
            if options.json {
                json.notes
                    .push(serde_json::json!({ "file": file, "note": note }));
            } else {
                println!("{shown}: note: {note}");
            }
        }
        for (new_path, _) in &outcome.new_files {
            if options.json {
                json.new_files.push(serde_json::json!({
                    "file": file,
                    "writes": new_path.display().to_string(),
                }));
            } else {
                println!("{shown}: [data-model] writes {}", new_path.display());
            }
        }
        if outcome.remove {
            if options.json {
                json.removed_files.push(file.clone());
            } else {
                println!("{shown}: [data-model] the file holds no code any more: removed");
            }
        }
        if outcome.changed() {
            changed_files += 1;
            change_count += outcome.changes.len();
            if options.write && (outcome.source != text || !outcome.new_files.is_empty()) {
                // The new files are written first, and only when all of
                // them can be: the source is rewritten (or removed) after
                // its content is safely on disk, never before.
                let mut blocked = false;
                for (new_path, _) in &outcome.new_files {
                    if new_path.exists() {
                        eprintln!("{}: exists already, not overwritten", new_path.display());
                        blocked = true;
                    }
                }
                let mut written: Vec<&Path> = Vec::new();
                if !blocked {
                    for (new_path, content) in &outcome.new_files {
                        let result = match new_path.parent() {
                            Some(dir) => std::fs::create_dir_all(dir),
                            None => Ok(()),
                        }
                        .and_then(|()| std::fs::write(new_path, content));
                        match result {
                            Ok(()) => written.push(new_path),
                            Err(e) => {
                                eprintln!("{}: cannot write: {e}", new_path.display());
                                blocked = true;
                                break;
                            }
                        }
                    }
                }
                if blocked {
                    for path in written {
                        if let Err(e) = std::fs::remove_file(path) {
                            eprintln!("{}: cannot remove: {e}", path.display());
                        }
                    }
                    eprintln!("{shown}: left unchanged");
                    *todos += 1;
                    return false;
                }
                let result = if outcome.remove {
                    std::fs::remove_file(path)
                } else {
                    std::fs::write(path, &outcome.source)
                };
                if let Err(e) = result {
                    eprintln!("{shown}: cannot write: {e}");
                    *todos += 1;
                    return false;
                }
                return true;
            }
        }
        false
    };
    // A page or module that only compiles inside its program is rewritten
    // from the old forms the compiler found in it while compiling the
    // program's entry file (`engine::take_foreign_sites`); with `--write`
    // the round repeats until no such file changes.
    let _ = engine::take_foreign_sites();
    for round in 0..4 {
        let mut foreign_written = false;
        let mut round_todos = 0;
        let mut seen = HashSet::new();
        for path in &files {
            if !path.exists() {
                // Removed by an earlier rewrite (its data models moved out).
                continue;
            }
            let Ok(text) = std::fs::read_to_string(path) else {
                // Counted, so an unreadable file is never reported as done.
                eprintln!("{}: cannot read", path.display());
                round_todos += 1;
                continue;
            };
            let outcome = migrate_file_text(path, &text, options.rule.as_deref());
            if round == 0 || outcome.changed() {
                report(path, &text, &outcome, &mut round_todos, &mut seen);
            } else {
                for todo in &outcome.todos {
                    if seen.insert((path.display().to_string(), todo.line, todo.message.clone())) {
                        round_todos += 1;
                    }
                }
            }
        }
        let foreign = engine::take_foreign_sites();
        for path in &files {
            let Ok(canonical) = std::fs::canonicalize(path) else {
                continue;
            };
            let Some(sites) = foreign.get(&canonical) else {
                continue;
            };
            let Ok(text) = std::fs::read_to_string(path) else {
                continue;
            };
            if text
                .lines()
                .any(|l| l.trim_start().starts_with(KEEP_MARKER))
                || path.extension().is_some_and(|e| e == "md" || e == "html")
            {
                continue;
            }
            let outcome = engine::migrate_with_sites(
                &text,
                &path.to_string_lossy(),
                sites,
                options.rule.as_deref(),
            );
            if outcome.changed() || !outcome.todos.is_empty() {
                foreign_written |= report(path, &text, &outcome, &mut round_todos, &mut seen);
            }
        }
        todo_count = round_todos;
        if !options.write || !foreign_written {
            break;
        }
    }
    let verb = if options.write {
        "rewrote"
    } else {
        "would rewrite"
    };
    if options.json {
        // Only the to-dos of the last round count, as in the text summary.
        let report = serde_json::json!({
            "write": options.write,
            "files_checked": files.len(),
            "files_changed": changed_files,
            "changes": json.changes,
            "todos": json.todos,
            "todo_count": todo_count,
            "notes": json.notes,
            "new_files": json.new_files,
            "removed_files": json.removed_files,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&report).unwrap_or_default()
        );
    } else {
        println!(
            "cln migrate: {} files checked, {verb} {change_count} places in {changed_files} files, {todo_count} to-dos",
            files.len()
        );
    }
    if options.write {
        if todo_count > 0 {
            2
        } else {
            0
        }
    } else if change_count > 0 || todo_count > 0 {
        1
    } else {
        0
    }
}

fn one_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ⏎ ")
}

#[cfg(test)]
mod keep_marker_tests {
    use super::*;

    #[test]
    fn the_marker_keeps_only_its_markdown_block() {
        let doc = "# Errors\n\n```clean\nstart:\n\tinteger n = \"x\".toInteger() onError:\n\t\tprint(error)\n\t\treturn\n\tprint(n)\n```\n\n```clean\n// cln migrate: keep (fails: SEM001)\nstart:\n\tinteger n = \"x\".toInteger() onError:\n\t\tprint(error)\n\t\treturn\n\tprint(n)\n```\n";
        let out = migrate_file_text(Path::new("/tmp/doc.md"), doc, None);
        assert_eq!(out.changes.len(), 1, "{:?}", out.changes);
        assert_eq!(out.changes[0].line, 6);
        assert!(
            out.source.contains("\t\tprint(error.message)\n"),
            "{}",
            out.source
        );
        assert!(out.source.contains("keep (fails: SEM001)\nstart:\n\tinteger n = \"x\".toInteger() onError:\n\t\tprint(error)\n"), "{}", out.source);
    }
}

#[cfg(test)]
mod collect_files_tests {
    use super::*;

    #[test]
    fn archive_folders_are_not_searched() {
        let root = std::env::temp_dir().join(format!("cln_migrate_archive_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("archive/old")).unwrap();
        std::fs::create_dir_all(root.join("docs")).unwrap();
        std::fs::write(root.join("archive/old/retired.md"), "# old\n").unwrap();
        std::fs::write(root.join("docs/page.md"), "# page\n").unwrap();
        let files = collect_files(std::slice::from_ref(&root));
        let _ = std::fs::remove_dir_all(&root);
        assert!(
            files.iter().any(|f| f.ends_with("docs/page.md")),
            "{files:?}"
        );
        assert!(
            !files.iter().any(|f| f.ends_with("retired.md")),
            "{files:?}"
        );
    }
}

#[cfg(test)]
mod write_tests {
    use super::*;

    /// A model file is only removed once every file its content moved to is
    /// on disk. Here one target exists already, so nothing may be lost.
    #[test]
    fn a_model_is_kept_when_one_of_its_new_files_cannot_be_written() {
        let root = std::env::temp_dir().join(format!("cln_migrate_keep_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let model = root.join("app/data/models/Note.cln");
        let entity = root.join("app/entities/Note.cln");
        std::fs::create_dir_all(model.parent().unwrap()).unwrap();
        std::fs::create_dir_all(entity.parent().unwrap()).unwrap();
        let source = "libraries: data\n\n// Note model\ndata Note:\n\tfields:\n\t\tinteger id primary generated\n\t\tstring title required\n";
        std::fs::write(&model, source).unwrap();
        std::fs::write(&entity, "// written by hand\n").unwrap();

        let code = run(
            std::slice::from_ref(&model),
            &Options {
                write: true,
                rule: None,
                json: false,
            },
        );
        let model_after = std::fs::read_to_string(&model).ok();
        let entity_after = std::fs::read_to_string(&entity).unwrap();
        let data_file_written = root.join("app/data/NoteData.cln").exists();
        let _ = std::fs::remove_dir_all(&root);

        assert_eq!(entity_after, "// written by hand\n");
        assert_eq!(
            model_after.as_deref(),
            Some(source),
            "the model must stay as it was: its entity could not be written"
        );
        assert!(
            !data_file_written,
            "no part of the split may be written when another part cannot"
        );
        assert_eq!(code, 2, "a blocked write is a to-do left by --write");
    }
}
