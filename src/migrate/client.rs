//! Rewrites for the client library's removed forms (Phase 5 slice 5.6,
//! foundation/convergence/decisions/04-libraries.md Group 1 and the CLI-*
//! recommendations of gaps/lib-client.md).
//!
//! The response members are checked by the compiler while `cln migrate`
//! runs (`hir/later_cps.rs`): `r.body` → `r.text`, and `r.json(path)` is a
//! to-do. This module works on the text, one line at a time, outside
//! strings and comments, in a file that uses the client library (a
//! `libraries:` line naming `client`, the old `plugins:` entry, or a file
//! under `app/ui/web/client/`). Nothing here has a safe rewrite, so every
//! form is a to-do that says what to write:
//!
//! - `api.header` / `api.timeout` / `api.auth` / `api.clearAuth` (CLI-07):
//!   the headers argument of each request;
//! - `api.submit` (CLI-06): `api.post(url, ui.formJson(selector))` or
//!   `api.upload(url, selector)`;
//! - `live.open` / `live.send` / ... and `feed.*` (CLI-17, CLI-19):
//!   `live.client.*` / `stream.client.*` keyed by URL, with handlers that
//!   take the message;
//! - a top-level `load:` / `form:` / `send:` block (CLI-09, CLI-12,
//!   CLI-15): a section of the component that shows its state.

use super::engine::{Change, Todo};
use super::server::code_mask;

/// Rule id, as listed in `rules::RULES`.
pub const CLIENT: &str = "client-calls";

/// The result of the client rules over one source text.
pub struct Rewrite {
    pub source: String,
    /// Original line of each line of `source`.
    pub origin: Vec<usize>,
    pub changes: Vec<Change>,
    pub todos: Vec<Todo>,
}

/// Whether the file uses the client library.
pub fn uses_client(source: &str, path: &str) -> bool {
    let p = path.replace('\\', "/");
    if p.contains("/app/ui/web/client/") || p.starts_with("app/ui/web/client/") {
        return true;
    }
    source.lines().any(|line| {
        let t = line.trim_end();
        if t.starts_with(['\t', ' ']) {
            return t.trim() == "frame.client";
        }
        (t.starts_with("libraries:")
            && t["libraries:".len()..]
                .split(',')
                .any(|n| n.trim() == "client"))
            || (t.starts_with("plugins:") && t.contains("frame.client"))
    })
}

fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// The removed calls and what to write instead.
const REMOVED: &[(&str, &str)] = &[
    ("api.header(", "pass the header in the request's headers argument: `api.get(url, {\"X-Name\": value})` (decision CLI-07)"),
    ("api.timeout(", "requests have no client-side timeout any more: delete the call (decision CLI-07)"),
    ("api.auth(", "send the credential in each request's headers argument: `api.get(url, {Authorization: \"Bearer \" + token})` (decision CLI-07)"),
    ("api.clearAuth(", "no credential is kept between requests: delete the call (decision CLI-07)"),
    ("api.submit(", "post the fields with `api.post(url, ui.formJson(selector))`, or send files with `api.upload(url, selector)` (decision CLI-06)"),
    ("live.open(", "`live.client.connect(url)` with `live.client.onMessage(url, \"handler\")` / `live.client.onClose(url, \"handler\")`; the handlers take the message (`void h(string message)`, onClose `void h(integer code, string reason)`) (decision CLI-17)"),
    ("live.send(", "`live.client.send(url, message)`: connections are named by their URL (decision CLI-17)"),
    ("live.close(", "`live.client.disconnect(url)` (decision CLI-17)"),
    ("live.state(", "`live.client.isConnected(url)` (decision CLI-17)"),
    ("live.message(", "read the message from the handler's parameter: `void onMessage(string message)` (decision CLI-17)"),
    ("live.connId(", "connections are named by their URL: use the URL (decision CLI-17)"),
    ("live.closeCode(", "read the code from the onClose handler's parameters: `void onClose(integer code, string reason)` (decision CLI-17)"),
    ("live.closeReason(", "read the reason from the onClose handler's parameters: `void onClose(integer code, string reason)` (decision CLI-17)"),
    ("live.error(", "connection errors are logged by the runtime; use `live.client.onClose(url, \"handler\")` and `live.client.reconnect(url, delayMs)` (decision CLI-17)"),
    ("feed.open(", "`stream.client.open(url)` with `stream.client.onMessage(url, \"handler\")`; the handler takes the event data (decision CLI-19)"),
    ("feed.on(", "`stream.client.on(url, eventName, \"handler\")` (decision CLI-19)"),
    ("feed.close(", "`stream.client.close(url)` (decision CLI-19)"),
    ("feed.data(", "read the data from the handler's parameter: `void onEvent(string data)` (decision CLI-19)"),
    ("feed.eventType(", "each event name has its own handler (`stream.client.on`) (decision CLI-19)"),
    ("feed.lastId(", "the browser resends the last id by itself (decision CLI-19)"),
    ("feed.connId(", "streams are named by their URL: use the URL (decision CLI-19)"),
];

/// The removed calls written in the code of `line`.
fn removed_calls(line: &str) -> Vec<(&'static str, &'static str)> {
    let mask = code_mask(line);
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    for (old, instead) in REMOVED {
        let mut from = 0;
        while let Some(rel) = line[from..].find(old) {
            let at = from + rel;
            from = at + 1;
            if mask[at] && (at == 0 || !(is_name_byte(bytes[at - 1]) || bytes[at - 1] == b'.')) {
                out.push((*old, *instead));
                break;
            }
        }
    }
    out
}

/// Apply the client rule to `source` (`only` limits the run to one rule).
pub fn rewrite(source: &str, path: &str, only: Option<&str>) -> Rewrite {
    let lines: Vec<&str> = source.split('\n').collect();
    let mut out = Rewrite {
        source: source.to_string(),
        origin: (1..=lines.len()).collect(),
        changes: Vec::new(),
        todos: Vec::new(),
    };
    if only.is_some_and(|r| r != CLIENT) || !uses_client(source, path) {
        return out;
    }
    for (i, line) in lines.iter().enumerate() {
        let at = i + 1;
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let top = !line.starts_with(['\t', ' ']);
        if top {
            for kind in ["load:", "form:", "send:"] {
                if trimmed.starts_with(kind) {
                    let section = &kind[..4];
                    out.todos.push(Todo {
                        line: at,
                        rule: CLIENT.to_string(),
                        message: format!(
                            "`{section}:` is a section of the component that shows its state: move it into `component <Name>: client=\"on\"` as `{section}: \"<url>\" as <name>` with `method = \"...\"`, `onSuccess = <handler>`, `onError = <handler>`{} (decisions CLI-09, CLI-12, CLI-15)",
                            match section {
                                "form" => ", `fields = [a, b]`",
                                "send" => ", `body = [a, b]`",
                                _ => "",
                            }
                        ),
                    });
                }
            }
        }
        for (old, instead) in removed_calls(line) {
            out.todos.push(Todo {
                line: at,
                rule: CLIENT.to_string(),
                message: format!("`{}...)` was removed: {instead}", old),
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removed_calls_are_todos_with_the_new_form() {
        let source = "libraries: ui, client\n\nfunctions:\n\tvoid f()\n\t\tapi.auth(\"bearer\", t)\n\t\tinteger c = live.open(\"/ws\", \"a\", \"b\", \"c\")\n\t\t// api.header(\"x\", \"y\")\n\t\tprint(\"api.timeout(5)\")\n\t\tinteger d = feed.open(\"/s\", \"a\", \"b\")\n";
        let out = rewrite(source, "app/main.cln", None);
        assert_eq!(out.source, source);
        let lines: Vec<usize> = out.todos.iter().map(|t| t.line).collect();
        assert_eq!(lines, vec![5, 6, 9]);
        assert!(out.todos[0].message.contains("headers argument"));
        assert!(out.todos[1].message.contains("live.client.connect"));
        assert!(out.todos[2].message.contains("stream.client.open"));
    }

    #[test]
    fn top_level_blocks_are_todos() {
        let source = "libraries: ui, client\n\nload:\n\tposts from \"/api/posts\"\n\nsend: like post \"/api/like\"\n\ton success: emit \"x\"\n";
        let out = rewrite(source, "app/ui/web/client/page.client.cln", None);
        let lines: Vec<usize> = out.todos.iter().map(|t| t.line).collect();
        assert_eq!(lines, vec![3, 6]);
        assert!(out.todos[1].message.contains("body = [a, b]"));
    }

    #[test]
    fn files_without_the_library_are_untouched() {
        let source = "start:\n\tapi.auth(\"x\", \"y\")\n";
        assert!(rewrite(source, "main.cln", None).todos.is_empty());
    }
}
