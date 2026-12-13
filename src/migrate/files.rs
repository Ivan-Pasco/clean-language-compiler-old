//! Rewrites for named folders (decision 05, "file access"): `storage.*`
//! goes away, and every `file.*` path starts with a folder name.
//!
//! - `storage.write(p, b)` → `file.writeBytes("data/" + p, b)`,
//!   `storage.read(p)` → `file.readBytes("data/" + p)`, `storage.exists(p)` →
//!   `file.exists("data/" + p)`, `storage.delete(p)` →
//!   `file.delete("data/" + p)`; a literal path gets the prefix inside the
//!   literal (`"a.png"` → `"data/a.png"`). The storage root became the
//!   `data` folder.
//! - `storage` is dropped from `libraries:` lines and `frame.storage` from
//!   the manifest's plugin lists.
//! - A `file.*` call whose literal path does not start with a known folder
//!   (`data`, or the manifest's `folders:`) is a to-do, and so is a path
//!   built from text whose literal start names no folder. A path held in a
//!   variable is left to the server's run-time check.
//!
//! One line in, one line out, so line numbers do not move; a line that
//! already has the new form is left alone, so a second run changes nothing.

use std::path::Path;

use super::engine::{Change, Todo};
use super::server::find_calls;
use crate::compilation::folders::{parse_manifest_folders, ProjectFolder};

/// The rule id, as listed in `rules::RULES`.
pub const NAMED_FOLDERS: &str = "named-folders";

/// The `file.*` functions that take a path first.
const FILE_FUNCTIONS: &[&str] = &[
    "read",
    "lines",
    "exists",
    "readBytes",
    "write",
    "append",
    "delete",
    "writeBytes",
];

/// `storage.*` function → the `file.*` function that replaces it.
const STORAGE_FUNCTIONS: &[(&str, &str)] = &[
    ("write", "file.writeBytes"),
    ("read", "file.readBytes"),
    ("exists", "file.exists"),
    ("delete", "file.delete"),
];

/// The result of the rule over one source text.
pub struct Rewrite {
    pub source: String,
    pub changes: Vec<Change>,
    pub todos: Vec<Todo>,
}

/// Apply the rule to `source` (the text of the file at `path`).
pub fn rewrite(source: &str, path: &str, only: Option<&str>) -> Rewrite {
    let mut out = Rewrite {
        source: source.to_string(),
        changes: Vec::new(),
        todos: Vec::new(),
    };
    if only.is_some_and(|r| r != NAMED_FOLDERS) {
        return out;
    }
    let folders = project_folders(path);
    let mut lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    for (i, line) in lines.iter_mut().enumerate() {
        let at = i + 1;
        let trimmed = line.trim().to_string();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        // `file.*` calls of the original line (the calls this rule writes
        // below start with a folder name and need no check).
        file_call_todos(line, at, &folders, &mut out.todos);
        let mut new = drop_storage_library(line);
        let before_storage = new.clone();
        new = storage_calls(&new, at, &mut out.todos);
        if new != before_storage && !folders.iter().any(|f| f.name == "data") {
            // The storage root became the `data` folder, but this project's
            // `folders:` list has no `data`: the rewritten path names no folder.
            out.todos.push(todo(
                at,
                "`storage.*` became `file.*` in the `data` folder, but the package manifest's `folders:` list has no `data`: add `data: \"data\"` to it".to_string(),
            ));
        }
        if new != *line {
            out.changes.push(Change {
                line: at,
                rule: NAMED_FOLDERS,
                before: trimmed,
                after: new.trim().to_string(),
            });
            *line = new;
        }
    }
    out.source = lines.join("\n");
    out
}

/// The folders of the manifest the file at `path` belongs to: the nearest
/// folder above it with a `main.cln` that starts with `package:`; `data`
/// when there is none (or its list does not parse).
fn project_folders(path: &str) -> Vec<ProjectFolder> {
    let start = Path::new(path).parent().unwrap_or(Path::new(""));
    for dir in start.ancestors() {
        let manifest = dir.join("main.cln");
        let Ok(text) = std::fs::read_to_string(&manifest) else {
            continue;
        };
        let is_manifest = text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with("//"))
            .is_some_and(|l| l.starts_with("package:"));
        if is_manifest {
            return parse_manifest_folders(&text, &manifest.display().to_string())
                .unwrap_or_else(|_| ProjectFolder::default_list());
        }
    }
    ProjectFolder::default_list()
}

fn todo(line: usize, message: String) -> Todo {
    Todo {
        line,
        rule: NAMED_FOLDERS.to_string(),
        message,
    }
}

/// The text of the string literal `arg` starts with and what follows it.
fn leading_literal(arg: &str) -> Option<(&str, &str)> {
    let body = arg.trim().strip_prefix('"')?;
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'"' => return Some((&body[..i], &body[i + 1..])),
            _ => i += 1,
        }
    }
    None
}

/// Whether `text` starts with `<known folder>/` and something after it.
fn starts_in_folder(folders: &[ProjectFolder], text: &str) -> bool {
    text.split_once('/')
        .is_some_and(|(head, rest)| !rest.is_empty() && folders.iter().any(|f| f.name == head))
}

/// To-dos for the `file.*` calls of `line`.
fn file_call_todos(line: &str, at: usize, folders: &[ProjectFolder], todos: &mut Vec<Todo>) {
    let names: Vec<String> = folders.iter().map(|f| format!("`{}`", f.name)).collect();
    let names = names.join(", ");
    for function in FILE_FUNCTIONS {
        let call_name = format!("file.{function}");
        for call in find_calls(line, &call_name) {
            let Some(first) = call.args.first() else {
                continue;
            };
            match leading_literal(first) {
                Some((text, rest)) if rest.trim().is_empty() && !text.contains('{') => {
                    if !starts_in_folder(folders, text) {
                        todos.push(todo(
                            at,
                            format!(
                                "`{call_name}(\"{text}\")`: the path does not start with a folder name; start it with one of {names} (the folders of the package manifest)"
                            ),
                        ));
                    }
                }
                Some((text, _)) => {
                    // A path built from text: fine when its literal start
                    // already names a folder, otherwise it must be checked.
                    let prefix = text.split('{').next().unwrap_or(text);
                    if !prefix.contains('/') || !starts_in_folder(folders, &format!("{prefix}x")) {
                        todos.push(todo(
                            at,
                            format!(
                                "`{call_name}` with a path built at run time: check the path starts with a folder name ({names})"
                            ),
                        ));
                    }
                }
                // A path held in a variable cannot be seen here; the server
                // checks it when the call runs (contract C3).
                None => {}
            }
        }
    }
}

/// `libraries: server, storage` → `libraries: server`;
/// `plugins: [frame.server, frame.storage]` → `plugins: [frame.server]`; a
/// line that names only the storage library becomes empty.
fn drop_storage_library(line: &str) -> String {
    let trimmed = line.trim();
    let indent = &line[..line.len() - line.trim_start().len()];
    if let Some(list) = trimmed.strip_prefix("libraries:") {
        let items: Vec<&str> = list
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if items.contains(&"storage") {
            let kept: Vec<&str> = items.into_iter().filter(|i| *i != "storage").collect();
            return if kept.is_empty() {
                String::new()
            } else {
                format!("{indent}libraries: {}", kept.join(", "))
            };
        }
        return line.to_string();
    }
    if trimmed == "frame.storage" || trimmed == "frame.storage," {
        return String::new();
    }
    if trimmed.starts_with("plugins:") {
        if let (Some(open), Some(close)) = (line.find('['), line.rfind(']')) {
            let items: Vec<&str> = line[open + 1..close]
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .collect();
            if items.contains(&"frame.storage") {
                let kept: Vec<&str> = items
                    .into_iter()
                    .filter(|i| *i != "frame.storage")
                    .collect();
                return format!(
                    "{}[{}]{}",
                    &line[..open],
                    kept.join(", "),
                    &line[close + 1..]
                );
            }
        }
    }
    line.to_string()
}

/// The path argument with the storage root made the `data` folder.
fn with_data_prefix(arg: &str) -> String {
    match leading_literal(arg) {
        Some((text, rest)) if rest.trim().is_empty() => format!("\"data/{text}\""),
        _ => {
            if super::bytes::is_simple(arg) {
                format!("\"data/\" + {arg}")
            } else {
                format!("\"data/\" + ({arg})")
            }
        }
    }
}

/// `storage.X(path, ...)` → `file.Y("data/" + path, ...)`.
fn storage_calls(line: &str, at: usize, todos: &mut Vec<Todo>) -> String {
    let mut text = line.to_string();
    for (old, new_name) in STORAGE_FUNCTIONS {
        let old_name = format!("storage.{old}");
        for call in find_calls(&text.clone(), &old_name).into_iter().rev() {
            let Some(first) = call.args.first() else {
                continue;
            };
            let mut args = call.args.clone();
            args[0] = with_data_prefix(first);
            // `storage.delete` gave a value; `file.delete` gives none.
            if *old == "delete" && !is_statement(&text, call.start, call.end) {
                todos.push(todo(
                    at,
                    "`storage.delete` returned true or false; `file.delete` returns nothing and raises when the file cannot be deleted: handle the failure with onError".to_string(),
                ));
            }
            text = format!(
                "{}{}({}){}",
                &text[..call.start],
                new_name,
                args.join(", "),
                &text[call.end + 1..]
            );
        }
    }
    text
}

/// Whether the call at `start..=end` is the whole statement of its line (an
/// `onError:` after it is allowed).
fn is_statement(line: &str, start: usize, end: usize) -> bool {
    let rest = line[end + 1..].trim();
    line[..start].trim().is_empty() && (rest.is_empty() || rest == "onError:")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str) -> Rewrite {
        rewrite(src, "no-such-dir/app.cln", None)
    }

    #[test]
    fn storage_calls_become_file_calls_in_data() {
        let out = run("start:\n\tstorage.write(\"a.png\", body)\n\tbytes b = storage.read(name)\n\tboolean e = storage.exists(\"x/\" + n)\n\tstorage.delete(p) onError:\n\t\tprint(error)\n");
        assert_eq!(
            out.source,
            "start:\n\tfile.writeBytes(\"data/a.png\", body)\n\tbytes b = file.readBytes(\"data/\" + name)\n\tboolean e = file.exists(\"data/\" + (\"x/\" + n))\n\tfile.delete(\"data/\" + p) onError:\n\t\tprint(error)\n"
        );
        assert!(out.todos.is_empty(), "{:?}", out.todos);
    }

    #[test]
    fn libraries_and_plugin_lists_lose_storage() {
        let out = run("libraries: server, storage\nlibraries: storage\n\tplugins: [frame.server, frame.storage]\n\t\tframe.storage\n");
        assert_eq!(
            out.source,
            "libraries: server\n\n\tplugins: [frame.server]\n\n"
        );
    }

    #[test]
    fn file_paths_outside_a_folder_are_todos() {
        let out = run("start:\n\tfile.write(\"out.txt\", \"x\")\n\tstring a = file.read(\"data/in.txt\")\n\tstring b = file.read(name)\n\tstring c = file.read(\"data/\" + name)\n\tstring d = file.read(\"../x\")\n");
        let lines: Vec<usize> = out.todos.iter().map(|t| t.line).collect();
        // Line 4 holds the path in a variable: the server checks it when the
        // call runs, so it is not a to-do.
        assert_eq!(lines, vec![2, 6]);
        assert!(out.todos[1]
            .message
            .contains("the path does not start with a folder name"));
        assert_eq!(out.changes.len(), 0);
    }

    #[test]
    fn storage_without_a_data_folder_is_a_todo() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("main.cln"),
            "package: P\n\tfolders:\n\t\tuploads: \"data/uploads\"\n",
        )
        .unwrap();
        let file = dir.path().join("app.cln");
        let out = rewrite(
            "start:\n\tstorage.write(\"a\", b)\n",
            &file.display().to_string(),
            None,
        );
        assert!(out.source.contains("file.writeBytes(\"data/a\", b)"));
        assert_eq!(out.todos.len(), 1);
        assert!(out.todos[0].message.contains("has no `data`"));
    }

    #[test]
    fn second_run_changes_nothing() {
        let first = run("start:\n\tstorage.write(\"a\", b)\n").source;
        let second = run(&first);
        assert_eq!(second.source, first);
        assert!(second.todos.is_empty());
    }
}
