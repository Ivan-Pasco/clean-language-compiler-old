//! Rewrites for the storage and jobs libraries' removed forms (Phase 5
//! slice 5.5, foundation/convergence/decisions/04-libraries.md Group 1 and
//! the STO-* / JOB-* recommendations of gaps/lib-storage.md and
//! gaps/lib-jobs.md).
//!
//! Both libraries are plugins, so these rules work on the text, one line at
//! a time, outside string literals and comments. They run only on a file
//! that uses the library (a `libraries:` line naming it, its old
//! `plugins:` entry, a `jobs:` block, or a file under `app/jobs/`). A call
//! whose result changed type, or whose failure now raises instead of
//! returning a status, is a to-do: rewriting it would change what the
//! program does.

use super::engine::{Change, Todo};
use super::server::{code_mask, find_calls, rename_calls};

/// Rule ids, as listed in `rules::RULES`.
pub const STORAGE: &str = "storage-calls";
pub const JOBS: &str = "jobs-calls";

/// The result of the rules over one source text.
pub struct Rewrite {
    pub source: String,
    /// Original line of each line of `source`.
    pub origin: Vec<usize>,
    pub changes: Vec<Change>,
    pub todos: Vec<Todo>,
}

/// Whether the text names `library` in its `libraries:` line (or the old
/// `plugins:` entry `frame.<library>`).
fn names_library(source: &str, library: &str) -> bool {
    let plugin = format!("frame.{library}");
    source.lines().any(|line| {
        let t = line.trim_end();
        if t.starts_with(['\t', ' ']) {
            return t.trim() == plugin;
        }
        (t.starts_with("libraries:")
            && t["libraries:".len()..]
                .split(',')
                .any(|n| n.trim() == library))
            || (t.starts_with("plugins:") && t.contains(&plugin))
    })
}

/// Whether the file uses the jobs library: it names it, declares a `jobs:`
/// block, or lives in `app/jobs/` (whose files the library imports).
pub fn uses_jobs(source: &str, path: &str) -> bool {
    let p = path.replace('\\', "/");
    p.contains("/app/jobs/")
        || p.starts_with("app/jobs/")
        || names_library(source, "jobs")
        || source.lines().any(|l| l.trim_end() == "jobs:")
}

/// Whether the file uses the storage library.
pub fn uses_storage(source: &str) -> bool {
    names_library(source, "storage")
}

fn todo(line: usize, rule: &str, message: &str) -> Todo {
    Todo {
        line,
        rule: rule.to_string(),
        message: message.to_string(),
    }
}

fn tabs(line: &str) -> usize {
    line.len() - line.trim_start_matches('\t').len()
}

/// Whether the call at `start..=end` is the whole statement of its line
/// (an `onError:` after it is allowed).
fn is_statement(line: &str, start: usize, end: usize) -> bool {
    let rest = line[end + 1..].trim();
    line[..start].trim().is_empty() && (rest.is_empty() || rest == "onError:")
}

/// The code of a line without a trailing `//` comment.
fn code_of(line: &str) -> &str {
    let mask = code_mask(line);
    let bytes = line.as_bytes();
    let end = (0..line.len())
        .find(|&i| bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') && mask[i])
        .unwrap_or(line.len());
    &line[..end]
}

/// Apply the storage and jobs rules (or only `only`) to `source`.
pub fn rewrite(source: &str, path: &str, only: Option<&str>) -> Rewrite {
    let lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let mut out = Rewrite {
        source: source.to_string(),
        origin: (1..=lines.len()).collect(),
        changes: Vec::new(),
        todos: Vec::new(),
    };
    let wants = |rule: &str| only.is_none_or(|r| r == rule);
    let storage = wants(STORAGE) && uses_storage(source);
    let jobs = wants(JOBS) && uses_jobs(source, path);
    if !storage && !jobs {
        return out;
    }

    let mut kept: Vec<String> = Vec::with_capacity(lines.len());
    let mut origin: Vec<usize> = Vec::with_capacity(lines.len());
    // A line the previous line made unreachable (`error(...)` after
    // `job.retryAfter(...)`, `return` after `job.fail(...)`), at this indent.
    let mut drop_next: Option<(usize, &'static str)> = None;
    for (i, line) in lines.iter().enumerate() {
        let at = i + 1;
        let trimmed = line.trim();
        if let Some((depth, what)) = drop_next.take() {
            let code = code_of(line).trim();
            let ends = match what {
                "error" => code.starts_with("error(") && code.ends_with(')'),
                _ => code == "return",
            };
            if tabs(line) == depth && ends {
                out.changes.push(Change {
                    line: at,
                    rule: JOBS,
                    before: trimmed.to_string(),
                    after: String::new(),
                });
                continue;
            }
        }
        if trimmed.is_empty() || trimmed.starts_with("//") {
            kept.push(line.clone());
            origin.push(at);
            continue;
        }
        let mut new = line.clone();
        if storage {
            storage_calls(&new, at, &mut out.todos);
        }
        if jobs {
            new = job_calls(&new, at, &mut out.todos);
            let code = code_of(&new).trim().to_string();
            // `job.retryAfter(n)` and `job.fail(reason)` now end the handler
            // (JOB-08, JOB-09): the `error(...)` / `return` that used to do
            // it can no longer run.
            if code.starts_with("job.retryAfter(") && code.ends_with(')') {
                drop_next = Some((tabs(line), "error"));
            } else if code.starts_with("job.fail(") && code.ends_with(')') {
                drop_next = Some((tabs(line), "return"));
            }
        }
        if new != *line {
            out.changes.push(Change {
                line: at,
                rule: JOBS,
                before: trimmed.to_string(),
                after: new.trim().to_string(),
            });
        }
        kept.push(new);
        origin.push(at);
    }
    out.source = kept.join("\n");
    out.origin = origin;
    out.todos
        .sort_by(|a, b| (a.line, &a.rule).cmp(&(b.line, &b.rule)));
    out.todos.dedup();
    out
}

/// storage.write returns nothing and raises on failure (STO-02); paths are
/// relative to the storage root (STO-04). Nothing here can be rewritten
/// without changing what the program does, so these are to-dos.
fn storage_calls(line: &str, at: usize, todos: &mut Vec<Todo>) {
    for call in find_calls(line, "storage.write") {
        if !is_statement(line, call.start, call.end) {
            todos.push(todo(
                at,
                STORAGE,
                "`storage.write(...)` returns nothing now and raises an error when it fails: write it as a statement and handle the failure with onError (its case is in the message: invalidPath, tooLarge, notADirectory, permissionDenied, noSpace, unavailable, io)",
            ));
        }
    }
    for name in [
        "storage.write",
        "storage.read",
        "storage.exists",
        "storage.delete",
    ] {
        for call in find_calls(line, name) {
            if call
                .args
                .first()
                .is_some_and(|p| p.starts_with("\"/") || p.starts_with("\"\\\\"))
            {
                todos.push(todo(
                    at,
                    STORAGE,
                    &format!(
                        "`{name}` refuses an absolute path (invalidPath): write the path relative to the storage root"
                    ),
                ));
            }
        }
    }
}

/// The jobs rewrites that keep the program's meaning; the others are
/// to-dos naming the new form.
fn job_calls(line: &str, at: usize, todos: &mut Vec<Todo>) -> String {
    let mut text = line.to_string();
    // JOB-01: facts about the running job are values.
    for name in ["job.args", "job.id", "job.attempt"] {
        text = rename_calls(&text, name, |args| {
            args.is_empty().then(|| name.to_string())
        });
    }
    // JOB-13: no run-time schedule API.
    for name in ["schedule.cron", "schedule.cancel"] {
        if !find_calls(&text, name).is_empty() {
            todos.push(todo(
                at,
                JOBS,
                &format!(
                    "`{name}(...)` was removed: declare the schedule in a jobs: block (`schedule <name> \"<cron>\":` with its body); removing a schedule means removing its declaration"
                ),
            ));
        }
    }
    // JOB-15: queue.result is string? (none unless the job succeeded); a
    // failed job's reason is queue.error(id).
    let code = code_of(&text);
    let optional_aware = code.contains(" default ")
        || code.contains("isnt none")
        || code.contains("is none")
        || code.trim_start().starts_with("string? ");
    if !find_calls(&text, "queue.result").is_empty() && !optional_aware {
        todos.push(todo(
            at,
            JOBS,
            "`queue.result(id)` is string? now: the result of a succeeded job, none otherwise (a failed job's reason is queue.error(id)); write `queue.result(id) default \"\"` or test it with `isnt none`",
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(source: &str) -> Rewrite {
        rewrite(source, "app/main.cln", None)
    }

    #[test]
    fn job_facts_become_values() {
        let source = "libraries: server, jobs\n\njobs:\n\tsend:\n\t\tstring a = job.args()\n\t\tprint(\"{job.id()} {job.attempt()}\")\n\t\tinteger n = job.attempt() + 1\n";
        let out = run(source);
        assert_eq!(
            out.source,
            "libraries: server, jobs\n\njobs:\n\tsend:\n\t\tstring a = job.args\n\t\tprint(\"{job.id()} {job.attempt()}\")\n\t\tinteger n = job.attempt + 1\n"
        );
        assert!(out.todos.is_empty());
        assert_eq!(out.changes.len(), 2);
    }

    #[test]
    fn lines_the_new_outcome_calls_make_unreachable_are_removed() {
        let source = "libraries: server, jobs\n\njobs:\n\tpay:\n\t\tif job.attempt() < 3\n\t\t\tjob.retryAfter(30)\n\t\t\terror(\"charge failed, retrying\")\n\t\telse\n\t\t\tjob.fail(\"gave up\")\n\t\t\treturn\n\t\tjob.succeed(\"ok\")\n";
        let out = run(source);
        assert_eq!(
            out.source,
            "libraries: server, jobs\n\njobs:\n\tpay:\n\t\tif job.attempt < 3\n\t\t\tjob.retryAfter(30)\n\t\telse\n\t\t\tjob.fail(\"gave up\")\n\t\tjob.succeed(\"ok\")\n"
        );
        assert_eq!(out.origin, vec![1, 2, 3, 4, 5, 6, 8, 9, 11, 12]);
        assert!(out.todos.is_empty());
    }

    #[test]
    fn a_return_after_retry_after_is_kept() {
        // Old: the job succeeded; new: it retries. Nothing to delete.
        let source = "libraries: jobs\n\njobs:\n\tw:\n\t\tjob.retryAfter(5)\n\t\treturn\n";
        let out = run(source);
        assert_eq!(out.source, source);
    }

    #[test]
    fn removed_and_retyped_job_calls_are_todos() {
        let source = "libraries: server, jobs\n\nstart:\n\tstring id = schedule.cron(\"n\", \"* * * * *\", \"f\")\n\tboolean c = schedule.cancel(id)\n\tstring r = queue.result(id)\n\tstring ok = queue.result(id) default \"\"\n";
        let out = run(source);
        let lines: Vec<usize> = out.todos.iter().map(|t| t.line).collect();
        assert_eq!(lines, vec![4, 5, 6]);
        assert_eq!(out.source, source);
    }

    #[test]
    fn storage_write_results_and_absolute_paths_are_todos() {
        let source = "libraries: server, storage\n\nstart:\n\tinteger rc = storage.write(\"a\", \"b\")\n\tstorage.write(\"a\", \"b\")\n\tstorage.write(\"a\", \"b\") onError:\n\t\tprint(error)\n\tstring t = storage.read(\"/srv/x\")\n";
        let out = run(source);
        let lines: Vec<usize> = out.todos.iter().map(|t| t.line).collect();
        assert_eq!(lines, vec![4, 8]);
        assert_eq!(out.source, source);
    }

    #[test]
    fn files_without_the_libraries_are_untouched() {
        let source =
            "start:\n\tstring a = job.args()\n\tinteger rc = storage.write(\"a\", \"b\")\n";
        let out = rewrite(source, "main.cln", None);
        assert_eq!(out.source, source);
        assert!(out.todos.is_empty());
        // A file in app/jobs/ uses the library without naming it.
        let out = rewrite(
            "functions:\n\tstring f()\n\t\treturn job.args()\n",
            "app/jobs/a.cln",
            None,
        );
        assert_eq!(
            out.source,
            "functions:\n\tstring f()\n\t\treturn job.args\n"
        );
    }
}
