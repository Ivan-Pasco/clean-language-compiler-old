//! Rewrites for the server library's removed forms (Phase 5 slice 5.1,
//! foundation/convergence/decisions/04-libraries.md 4.1, 4.2 and the SRV-*
//! recommendations of gaps/lib-server.md).
//!
//! frame.server's blocks (`endpoints:`, `middleware`, `server:`, `routes:`)
//! are expanded by the plugin, so the compiler never sees their old forms as
//! AST: these rules work on the text, one line at a time, outside string
//! literals and comments. They run only on a file that uses the server
//! library (a `libraries:` line naming `server`, one of its blocks, or a
//! file under `app/server/`), and never touch a name the file declares
//! itself.

use super::engine::{Change, Todo};

/// The result of the server rules over one source text.
pub struct Rewrite {
    pub source: String,
    /// Original line of each line of `source`.
    pub origin: Vec<usize>,
    pub changes: Vec<Change>,
    pub todos: Vec<Todo>,
}

/// Rule ids, as listed in `rules::RULES`.
pub const RESPONSE: &str = "server-response";
pub const REQUEST: &str = "request-fields";
pub const STREAM: &str = "stream-endpoint";
pub const LIVE: &str = "live-connection";
pub const MIDDLEWARE: &str = "middleware-response";
pub const SUB_BLOCKS: &str = "route-sub-blocks";
pub const ROUTES_TO: &str = "routes-to";
pub const STATIC: &str = "server-static";
pub const EMAIL: &str = "email-send";

/// Whether the text uses the server library: the file itself, or the
/// project it belongs to (a `main.cln` above it whose manifest or entry
/// names the library — every file of such a project is compiled with it).
pub fn uses_server(source: &str, path: &str) -> bool {
    let p = path.replace('\\', "/");
    if p.contains("/app/server/") || p.starts_with("app/server/") {
        return true;
    }
    if text_uses_server(source) {
        return true;
    }
    let mut dir = std::path::Path::new(path).parent();
    for _ in 0..8 {
        let Some(d) = dir else { break };
        let main = d.join("main.cln");
        if main.is_file() && main != std::path::Path::new(path) {
            if let Ok(text) = std::fs::read_to_string(&main) {
                if text_uses_server(&text) || text.contains("frame.server") {
                    return true;
                }
            }
            break;
        }
        dir = d.parent();
    }
    false
}

fn text_uses_server(source: &str) -> bool {
    source.lines().any(|line| {
        let t = line.trim_end();
        if t.starts_with(['\t', ' ']) {
            return false;
        }
        t == "endpoints:"
            || t.starts_with("endpoints ")
            || t == "server:"
            || t == "routes:"
            || t.starts_with("middleware ")
            || (t.starts_with("libraries:")
                && t["libraries:".len()..]
                    .split(',')
                    .any(|n| n.trim() == "server"))
            || (t.starts_with("plugins:") && t.contains("frame.server"))
    }) || source.contains("\tframe.server")
}

/// Apply every server rule (or only `only`) to `source`.
pub fn rewrite(source: &str, path: &str, only: Option<&str>) -> Rewrite {
    let mut out = Rewrite {
        source: source.to_string(),
        origin: (1..=source.split('\n').count()).collect(),
        changes: Vec::new(),
        todos: Vec::new(),
    };
    if !uses_server(source, path) {
        return out;
    }
    let declared = declared_functions(source);
    let wants = |rule: &str| only.is_none_or(|r| r == rule);

    let mut lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    // Original line number of each current line.
    let mut origin: Vec<usize> = (1..=lines.len()).collect();

    if wants(SUB_BLOCKS) {
        sub_blocks(&mut lines, &mut origin, &mut out);
    }
    if wants(MIDDLEWARE) {
        middleware(&mut lines, &origin, &mut out);
        function_middleware(&mut lines, &mut origin, &mut out);
    }

    let mut block = Block::None;
    for i in 0..lines.len() {
        let line = lines[i].clone();
        block = Block::of(&line).unwrap_or(block);
        let at = origin[i];
        let mut new = line.clone();
        let trimmed = line.trim();
        if trimmed.starts_with("//") || trimmed.is_empty() {
            continue;
        }
        if block == Block::Endpoints
            && !line.starts_with("\t\t")
            && line.starts_with('\t')
            && wants(STREAM)
        {
            if let Some(rest) = trimmed.strip_prefix("FEED \"") {
                new = format!("{}STREAM \"{rest}", leading(&line));
            }
        }
        if block == Block::Endpoints && wants(LIVE) {
            for (old, label) in [
                ("live.onMessage:", "onMessage:"),
                ("live.onClose:", "onClose:"),
            ] {
                if new.trim() == old {
                    new = format!("{}{label}", leading(&new));
                }
            }
        }
        if block == Block::Routes && wants(ROUTES_TO) && trimmed.starts_with("redirect:") {
            new = routes_to(&new);
        }
        if block == Block::Server && wants(STATIC) && trimmed.starts_with("static:") {
            out.todos.push(todo(
                at,
                STATIC,
                "`server: static:` was removed: the files in public/ are served at /public/; move the files there and delete the line",
            ));
        }
        if wants(RESPONSE) {
            new = response_calls(&new, &declared, at, &mut out.todos);
        }
        if wants(REQUEST) {
            new = request_calls(&new, at, &mut out.todos);
        }
        if wants(STREAM) {
            for (old, newer) in [
                ("feed.emitEvent", "stream.emitEvent"),
                ("feed.emit", "stream.emit"),
                ("feed.close", "stream.close"),
                ("feed.retry", "stream.retry"),
                ("feed.isConnected", "stream.isConnected"),
            ] {
                new = rename_calls(&new, old, |args| Some(call_text(newer, args)));
            }
        }
        if wants(LIVE) {
            new = live_calls(&new);
        }
        if wants(EMAIL) {
            new = email_calls(&new, at, &mut out.todos);
        }
        if new != line {
            out.changes.push(Change {
                line: at,
                rule: rule_of(&line, &new),
                before: line.trim().to_string(),
                after: new.trim().to_string(),
            });
            lines[i] = new;
        }
    }
    out.source = lines.join("\n");
    out.origin = origin;
    out.todos
        .sort_by(|a, b| (a.line, &a.rule).cmp(&(b.line, &b.rule)));
    out.todos.dedup();
    out
}

/// The top-level block a line opens.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Block {
    None,
    Endpoints,
    Middleware,
    Server,
    Routes,
    Other,
}

impl Block {
    fn of(line: &str) -> Option<Block> {
        let t = line.trim_end();
        if t.is_empty() || t.starts_with(['\t', ' ']) || t.starts_with("//") {
            return None;
        }
        Some(if t == "endpoints:" || t.starts_with("endpoints ") {
            Block::Endpoints
        } else if t.starts_with("middleware ") {
            Block::Middleware
        } else if t == "server:" {
            Block::Server
        } else if t == "routes:" {
            Block::Routes
        } else {
            Block::Other
        })
    }
}

fn leading(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

fn todo(line: usize, rule: &str, message: &str) -> Todo {
    Todo {
        line,
        rule: rule.to_string(),
        message: message.to_string(),
    }
}

/// Which rule a changed line belongs to (for the report).
fn rule_of(before: &str, after: &str) -> &'static str {
    let b = before.trim();
    if b.starts_with("FEED ") || before.contains("feed.") {
        return STREAM;
    }
    if before.contains("live.") && after != before {
        return LIVE;
    }
    if b.starts_with("redirect:") {
        return ROUTES_TO;
    }
    if before.contains("req.") && !after.contains("server.") {
        return REQUEST;
    }
    if before.contains("email") {
        return EMAIL;
    }
    RESPONSE
}

/// Names the file declares as functions (`string notFound()` in a
/// `functions:` block): a call to one of them is not the library's.
fn declared_functions(source: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in source.lines() {
        let t = line.trim();
        if !line.starts_with('\t') || t.starts_with("//") {
            continue;
        }
        // `<type> <name>(...)` with a type word first: a core type, a
        // collection, an optional or a class name.
        let Some(open) = t.find('(') else { continue };
        if !t.ends_with(')') || t.contains('=') {
            continue;
        }
        let head = &t[..open];
        let Some(space) = head.rfind(' ') else {
            continue;
        };
        let (ty, name) = (head[..space].trim(), &head[space + 1..]);
        let base = ty.trim_end_matches('?');
        let is_type = matches!(
            base,
            "string" | "integer" | "number" | "boolean" | "void" | "any"
        ) || base.starts_with("list<")
            || base.starts_with("pairs<")
            || base.starts_with("matrix<")
            || base.starts_with("integer:")
            || base.starts_with("number:")
            || base.chars().next().is_some_and(|c| c.is_ascii_uppercase()) && !base.contains(' ');
        if is_type && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            names.push(name.to_string());
        }
    }
    names
}

/// For each byte of `line`: whether it is code (not inside a string
/// literal or a `//` comment).
/// The byte offset where the `//` comment of `line` starts (outside
/// strings), if it has one.
pub(super) fn comment_start(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut in_str = false;
    let mut i = 0;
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
        } else if c == b'"' {
            in_str = true;
        } else if c == b'/' && bytes.get(i + 1) == Some(&b'/') {
            return Some(i);
        }
        i += 1;
    }
    None
}

pub(super) fn code_mask(line: &str) -> Vec<bool> {
    let bytes = line.as_bytes();
    let mut mask = vec![true; bytes.len()];
    let mut in_str = false;
    let mut i = 0;
    while i < bytes.len() {
        let c = bytes[i];
        if in_str {
            mask[i] = false;
            if c == b'\\' && i + 1 < bytes.len() {
                mask[i + 1] = false;
                i += 2;
                continue;
            }
            if c == b'"' {
                in_str = false;
            }
        } else if c == b'"' {
            in_str = true;
            mask[i] = false;
        } else if c == b'/' && bytes.get(i + 1) == Some(&b'/') {
            for m in mask.iter_mut().skip(i) {
                *m = false;
            }
            break;
        }
        i += 1;
    }
    mask
}

fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// A call `name(args)` found in a line: where it starts, where the
/// closing bracket is, and its arguments as written.
pub(super) struct Call {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) args: Vec<String>,
}

/// Calls of `name` (written exactly, not part of a longer name or a member
/// of another value) whose closing bracket is on the same line.
pub(super) fn find_calls(line: &str, name: &str) -> Vec<Call> {
    let mask = code_mask(line);
    let bytes = line.as_bytes();
    let pat = format!("{name}(");
    let mut calls = Vec::new();
    let mut from = 0;
    while let Some(rel) = line[from..].find(&pat) {
        let at = from + rel;
        from = at + 1;
        if !mask[at] {
            continue;
        }
        if at > 0 && (is_name_byte(bytes[at - 1]) || bytes[at - 1] == b'.') {
            continue;
        }
        let open = at + name.len();
        let mut depth = 0;
        let mut args = Vec::new();
        let mut arg_start = open + 1;
        let mut end = None;
        for (j, &c) in bytes.iter().enumerate().skip(open) {
            if !mask[j] {
                continue;
            }
            match c {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        let a = line[arg_start..j].trim();
                        if !a.is_empty() || !args.is_empty() {
                            args.push(a.to_string());
                        }
                        end = Some(j);
                        break;
                    }
                }
                b',' if depth == 1 => {
                    args.push(line[arg_start..j].trim().to_string());
                    arg_start = j + 1;
                }
                _ => {}
            }
        }
        if let Some(end) = end {
            calls.push(Call {
                start: at,
                end,
                args,
            });
        }
    }
    calls
}

/// Replace each call of `name` with what `make` returns for its arguments
/// (`None` keeps it).
pub(super) fn rename_calls(
    line: &str,
    name: &str,
    make: impl Fn(&[String]) -> Option<String>,
) -> String {
    let mut text = line.to_string();
    // Right to left, so earlier positions stay valid.
    let calls = find_calls(&text, name);
    for call in calls.into_iter().rev() {
        if let Some(replacement) = make(&call.args) {
            text = format!(
                "{}{}{}",
                &text[..call.start],
                replacement,
                &text[call.end + 1..]
            );
        }
    }
    text
}

/// `head(args)` with the arguments joined.
pub(super) fn call_text(head: &str, args: &[String]) -> String {
    format!("{head}({})", args.join(", "))
}

/// Response data written as JSON text, as the data itself: the argument of
/// `json.dataToText(x)` is `x`; other text is decoded.
fn data_of(text: &str) -> String {
    let t = text.trim();
    // `json(x)` / `server.json(x)` inside a status: the body is x's JSON.
    for head in ["json.dataToText(", "server.json(", "json("] {
        if let Some(inner) = t.strip_prefix(head).and_then(|r| r.strip_suffix(')')) {
            if balanced(inner) && !top_level_comma(inner) {
                return inner.to_string();
            }
        }
    }
    format!("json.textToData({t})")
}

/// Whether `text` has a comma outside brackets and strings.
fn top_level_comma(text: &str) -> bool {
    let mask = code_mask(text);
    let mut depth = 0i32;
    for (i, c) in text.bytes().enumerate() {
        if !mask[i] {
            continue;
        }
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => depth -= 1,
            b',' if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

fn balanced(text: &str) -> bool {
    let mask = code_mask(text);
    let mut depth = 0i32;
    for (i, c) in text.bytes().enumerate() {
        if !mask[i] {
            continue;
        }
        match c {
            b'(' | b'[' | b'{' => depth += 1,
            b')' | b']' | b'}' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

/// Decision 4.1 and SRV-13 to SRV-17: responses carry the library name.
fn response_calls(line: &str, declared: &[String], at: usize, todos: &mut Vec<Todo>) -> String {
    let mut text = line.to_string();
    let not_declared = |n: &str| !declared.iter().any(|d| d == n);
    let plain: [(&str, &str); 14] = [
        ("json", "server.json"),
        ("html", "server.html"),
        ("htmlResponse", "server.html"),
        ("httpError", "server.error"),
        ("redirect", "server.redirect"),
        ("redirectTo", "server.redirect"),
        ("redirectToStatus", "server.redirect"),
        ("notFound", "server.notFound"),
        ("notFoundMsg", "server.notFound"),
        ("badRequest", "server.badRequest"),
        ("unauthorized", "server.unauthorized"),
        ("forbidden", "server.forbidden"),
        ("httpHeader", "res.header"),
        ("resDownload", "res.download"),
    ];
    for (old, new) in plain {
        if not_declared(old) {
            text = rename_calls(&text, old, |args| Some(call_text(new, args)));
        }
    }
    if not_declared("jsonResponse") {
        text = rename_calls(&text, "jsonResponse", |args| {
            (args.len() == 1).then(|| call_text("server.json", &[data_of(&args[0])]))
        });
    }
    if not_declared("jsonResponseStatus") {
        text = rename_calls(&text, "jsonResponseStatus", |args| {
            (args.len() == 2)
                .then(|| call_text("server.json", &[data_of(&args[0]), args[1].clone()]))
        });
    }
    for old in ["status", "httpStatus"] {
        if not_declared(old) {
            text = rename_calls(&text, old, |args| {
                (args.len() == 2)
                    .then(|| call_text("server.json", &[data_of(&args[1]), args[0].clone()]))
            });
        }
    }
    // The raw host functions: `http.respond(status, type, body)`,
    // `http.redirect(status, url)`, `http.setHeader(name, value)`.
    text = rename_calls(&text, "http.respond", |args| {
        (args.len() == 3).then(|| {
            let html = args[1].trim() == "\"text/html\"";
            let mut a = vec![args[2].clone()];
            if !html {
                a.push(args[1].clone());
            }
            if args[0].trim() != "200" {
                a.push(args[0].clone());
            }
            call_text(if html { "server.html" } else { "res.text" }, &a)
        })
    });
    text = rename_calls(&text, "http.redirect", |args| {
        (args.len() == 2).then(|| {
            let mut a = vec![args[1].clone()];
            if args[0].trim() != "302" {
                a.push(args[0].clone());
            }
            call_text("server.redirect", &a)
        })
    });
    for old in [
        "http.setHeader",
        "http.set_header",
        "res.setHeader",
        "res.set_header",
    ] {
        text = rename_calls(&text, old, |args| {
            (args.len() == 2).then(|| call_text("res.header", args))
        });
    }
    // Request shortcuts.
    if not_declared("param") {
        text = rename_calls(&text, "param", |args| {
            param_name(args).map(|n| format!("req.params.{n}"))
        });
    }
    if not_declared("body") {
        text = rename_calls(&text, "body", |args| {
            args.is_empty().then(|| "req.body".to_string())
        });
    }
    if not_declared("method") {
        text = rename_calls(&text, "method", |args| {
            args.is_empty().then(|| "req.method".to_string())
        });
    }
    if not_declared("header") {
        text = rename_calls(&text, "header", |args| {
            (args.len() == 1).then(|| call_text("req.header", args))
        });
    }
    if not_declared("emailSend") {
        text = rename_calls(&text, "emailSend", |args| {
            Some(call_text("email.send", args))
        });
    }
    if not_declared("emailSendFrom") {
        text = rename_calls(&text, "emailSendFrom", |args| {
            (args.len() == 5).then(|| {
                let mut a = vec![args[4].clone()];
                a.extend(args[..4].iter().cloned());
                call_text("email.sendFrom", &a)
            })
        });
    }
    for old in ["emailLastError", "email.lastError"] {
        if !find_calls(&text, old).is_empty() && not_declared(old) {
            todos.push(todo(
                at,
                EMAIL,
                "`email.lastError()` was removed: a failed email.send raises an error; read its message with onError",
            ));
        }
    }
    text
}

/// The name in `param("id")` / `req.param("id")`.
fn param_name(args: &[String]) -> Option<String> {
    let a = args.first()?.trim();
    let name = a.strip_prefix('"')?.strip_suffix('"')?;
    let first = name.chars().next()?;
    (args.len() == 1
        && (first.is_ascii_alphabetic() || first == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
    .then(|| name.to_string())
}

/// SRV-04 to SRV-12: request data are fields of `req`.
fn request_calls(line: &str, at: usize, todos: &mut Vec<Todo>) -> String {
    let mut text = line.to_string();
    text = rename_calls(&text, "req.param", |args| {
        param_name(args).map(|n| format!("req.params.{n}"))
    });
    for call in find_calls(&text, "req.param") {
        let _ = call;
        todos.push(todo(
            at,
            REQUEST,
            "`req.param(name)` with a name that is not written as text: read the segment as `req.params.<name>`",
        ));
    }
    text = rename_calls(&text, "req.query", |args| {
        param_name(args).map(|n| format!("(req.query.{n} default \"\")"))
    });
    for old in ["req.body_field", "req.bodyField"] {
        text = rename_calls(&text, old, |args| {
            (args.len() == 1).then(|| format!("(req.form[{}] default \"\")", args[0]))
        });
    }
    for old in ["req.param_int", "req.paramInt"] {
        if !find_calls(&text, old).is_empty() {
            todos.push(todo(
                at,
                REQUEST,
                "`req.param_int(name)` was removed: convert the segment yourself, `req.params.<name>.toInteger()` with onError",
            ));
        }
    }
    text = rename_calls(&text, "req.cookie", |args| {
        (args.len() == 1).then(|| format!("(req.cookies[{}] default \"\")", args[0]))
    });
    for (old, new) in [
        ("req.body", "req.body"),
        ("req.method", "req.method"),
        ("req.path", "req.path"),
        ("req.ip", "req.ip"),
    ] {
        text = rename_calls(&text, old, |args| args.is_empty().then(|| new.to_string()));
    }
    for (old, what) in [
        ("req.headers", "pairs<string, string>"),
        ("req.form", "pairs<string, string>"),
    ] {
        if find_calls(&text, old).iter().any(|c| c.args.is_empty()) {
            todos.push(todo(
                at,
                REQUEST,
                &format!("`{old}()` (JSON text) became the field `{old}`, a {what}: read values with `{old}[\"name\"]`"),
            ));
        }
    }
    // Parenthesised field read on its own: `x = (req.query.q default "")`,
    // or as a whole argument: `f((req.query.q default ""))`.
    unwrap_argument(&simplify_default(&text))
}

/// `((req.… default "")` in argument position (after `(` or `, `, before
/// `)` or `,`) loses its own brackets.
fn unwrap_argument(line: &str) -> String {
    let mut text = line.to_string();
    let mut from = 0;
    while let Some(rel) = text[from..].find("(req.") {
        let open = from + rel;
        from = open + 1;
        let before_ok = text[..open].ends_with('(') || text[..open].ends_with(", ");
        let Some(end_rel) = text[open..].find(" default \"\")") else {
            continue;
        };
        let close = open + end_rel + " default \"\")".len() - 1;
        let inner = &text[open + 1..close];
        if !balanced(inner) {
            continue;
        }
        let after = &text[close + 1..];
        if before_ok && (after.starts_with(')') || after.starts_with(',')) {
            text = format!("{}{}{}", &text[..open], inner, &text[close + 1..]);
        }
    }
    text
}

/// `= (expr default "")` at the end of a line needs no brackets.
fn simplify_default(line: &str) -> String {
    let t = line.trim_end();
    if let Some(eq) = t.find(" = (") {
        let rest = &t[eq + 4..];
        if let Some(inner) = rest.strip_suffix(')') {
            if balanced(inner) && inner.contains(" default ") && !inner.contains('(') {
                return format!("{} = {}", &t[..eq], inner);
            }
        }
    }
    line.to_string()
}

/// SRV-30 to SRV-32: the connection is `conn`, the message `message`, other
/// connections `live.server.*`.
fn live_calls(line: &str) -> String {
    let mut text = line.to_string();
    let own = |a: &String| a.trim() == "live.clientId()" || a.trim() == "conn.id()";
    text = rename_calls(&text, "live.send", |args| {
        (args.len() == 2).then(|| {
            if own(&args[0]) {
                call_text("conn.reply", &args[1..])
            } else {
                call_text("live.server.send", args)
            }
        })
    });
    text = rename_calls(&text, "live.roomJoin", |args| {
        (args.len() == 2).then(|| {
            if own(&args[0]) {
                call_text("conn.join", &args[1..])
            } else {
                call_text("live.server.roomAdd", args)
            }
        })
    });
    text = rename_calls(&text, "live.roomLeave", |args| {
        (args.len() == 2).then(|| {
            if own(&args[0]) {
                call_text("conn.leave", &args[1..])
            } else {
                call_text("live.server.roomRemove", args)
            }
        })
    });
    text = rename_calls(&text, "live.close", |args| {
        (args.len() == 1).then(|| {
            if own(&args[0]) {
                "conn.close(1000, \"\")".to_string()
            } else {
                call_text(
                    "live.server.closeClient",
                    &[args[0].clone(), "1000".into(), "\"\"".into()],
                )
            }
        })
    });
    text = rename_calls(&text, "live.roomBroadcast", |args| {
        Some(call_text("live.broadcast", args))
    });
    text = rename_calls(&text, "live.clientId", |args| {
        args.is_empty().then(|| "conn.id()".to_string())
    });
    text = rename_calls(&text, "live.message", |args| {
        args.is_empty().then(|| "message.text()".to_string())
    });
    // An id was an integer; it is text now.
    let t = text.trim_start();
    if let Some(rest) = t.strip_prefix("integer ") {
        if rest.ends_with("= conn.id()") {
            text = format!("{}string {rest}", leading(&text));
        }
    }
    text
}

/// SRV-36, SRV-37: email.send returns the Message-ID and raises on failure.
fn email_calls(line: &str, at: usize, todos: &mut Vec<Todo>) -> String {
    let t = line.trim_start();
    if t.starts_with("boolean ") && (t.contains("= email.send(") || t.contains("= email.sendFrom("))
    {
        todos.push(todo(
            at,
            EMAIL,
            "email.send returns the Message-ID (string) and raises an error when the send fails: drop the boolean and handle the failure with onError",
        ));
    }
    // The old order put the sender last (`email.sendFrom(to, subject, html,
    // text, from)`): a second argument that is a subject (text without `@`)
    // or a last one named like a sender marks a call still in that order.
    let old_order = find_calls(line, "email.sendFrom").iter().any(|c| {
        c.args.len() == 5 && {
            let second = c.args[1].trim();
            let last = c.args[4].to_lowercase();
            (second.starts_with('"') && !second.contains('@'))
                || last.contains("from")
                || last.contains("sender")
        }
    });
    if old_order {
        todos.push(todo(
            at,
            EMAIL,
            "email.sendFrom takes the sender first: email.sendFrom(sender, to, subject, html, text)",
        ));
    }
    line.to_string()
}

/// SRV-49: `redirect: "/a" → "/b"` → `redirect: "/a" to "/b"`.
fn routes_to(line: &str) -> String {
    let mask = code_mask(line);
    for sep in ["→", "->"] {
        let mut from = 0;
        while let Some(rel) = line[from..].find(sep) {
            let at = from + rel;
            from = at + sep.len();
            if mask[at] {
                let before = line[..at].trim_end();
                let after = line[at + sep.len()..].trim_start();
                return format!("{before} to {after}");
            }
        }
    }
    line.to_string()
}

/// SRV-21: `Request handle(Request req)` answering through `req.response`
/// becomes `Response? handle(Request req)` returning the response or none.
fn middleware(lines: &mut [String], origin: &[usize], out: &mut Rewrite) {
    let mut block = Block::None;
    let mut param = String::new();
    for i in 0..lines.len() {
        block = Block::of(&lines[i]).unwrap_or(block);
        if block != Block::Middleware {
            continue;
        }
        let line = lines[i].clone();
        let t = line.trim();
        let at = origin[i];
        if let Some(rest) = t.strip_prefix("Request handle(Request ") {
            param = rest.trim_end_matches(')').trim().to_string();
            let new = format!("{}Response? handle(Request {param})", leading(&line));
            push_change(out, at, MIDDLEWARE, &line, &new);
            lines[i] = new;
            continue;
        }
        if param.is_empty() {
            continue;
        }
        if t == format!("return {param}") {
            let new = format!("{}return none", leading(&line));
            push_change(out, at, MIDDLEWARE, &line, &new);
            lines[i] = new;
            continue;
        }
        let assign = format!("{param}.response = ");
        if let Some(value) = t.strip_prefix(&assign) {
            // Safe only when nothing else runs after it in its block.
            let depth = leading(&line).len();
            let next = lines[i + 1..]
                .iter()
                .find(|l| !l.trim().is_empty() && !l.trim().starts_with("//"));
            let ends_block = next
                .is_none_or(|n| leading(n).len() < depth || n.trim() == format!("return {param}"));
            if ends_block {
                let new = format!("{}return {value}", leading(&line));
                push_change(out, at, MIDDLEWARE, &line, &new);
                lines[i] = new;
            } else {
                out.todos.push(todo(
                    at,
                    MIDDLEWARE,
                    "a middleware answers by returning the response (`return server.error(429, \"...\")`); code runs after this assignment — return where the response is decided",
                ));
            }
            continue;
        }
        if t.contains(&format!("{param}.auth")) || t.contains("RequestAuth") {
            out.todos.push(todo(
                at,
                MIDDLEWARE,
                "the middleware request has no auth field: read the signed-in user with the auth library (auth.getSession(), auth.requireRole(role))",
            ));
        }
    }
}

/// SRV-22: a `string Name()` function used as middleware becomes a
/// `middleware Name` declaration (`return ""` lets the request go on:
/// `return none`).
fn function_middleware(lines: &mut Vec<String>, origin: &mut Vec<usize>, out: &mut Rewrite) {
    // Names used as middleware: route headers' middleware(...) and the
    // server: block's middleware: [...].
    let mut used: Vec<String> = Vec::new();
    let mut block = Block::None;
    for line in lines.iter() {
        block = Block::of(line).unwrap_or(block);
        let mask = code_mask(line);
        let t = line.trim();
        if block == Block::Endpoints {
            if let Some(p) = line.find("middleware(") {
                if mask[p] {
                    if let Some(c) = line[p..].find(')') {
                        used.extend(line[p + 11..p + c].split(',').map(|n| n.trim().to_string()));
                    }
                }
            }
        }
        if block == Block::Server {
            if let Some(list) = t.strip_prefix("middleware:") {
                used.extend(
                    list.trim()
                        .trim_start_matches('[')
                        .trim_end_matches(']')
                        .split(',')
                        .map(|n| n.trim().to_string()),
                );
            }
        }
    }
    used.retain(|n| !n.is_empty());
    if used.is_empty() {
        return;
    }
    let mut moved: Vec<(String, Vec<String>, usize)> = Vec::new();
    let mut i = 0;
    let mut block = Block::None;
    let mut in_functions = false;
    while i < lines.len() {
        if let Some(b) = Block::of(&lines[i]) {
            block = b;
            in_functions = lines[i].trim_end() == "functions:";
        }
        let line = lines[i].clone();
        let t = line.trim();
        let header = in_functions
            && block == Block::Other
            && line.starts_with('\t')
            && !line.starts_with("\t\t");
        let name = t.strip_prefix("string ").and_then(|r| r.strip_suffix("()"));
        match (header, name) {
            (true, Some(name)) if used.iter().any(|u| u == name) => {
                let mut end = i + 1;
                while end < lines.len()
                    && (lines[end].starts_with("\t\t") || lines[end].trim().is_empty())
                {
                    end += 1;
                }
                // Keep trailing blank lines where they were.
                while end > i + 1 && lines[end - 1].trim().is_empty() {
                    end -= 1;
                }
                let body: Vec<String> = lines[i + 1..end]
                    .iter()
                    .map(|l| {
                        let l = format!("\t{l}");
                        if l.trim() == "return \"\"" {
                            format!("{}return none", leading(&l))
                        } else {
                            l
                        }
                    })
                    .collect();
                if body.iter().any(|l| {
                    let r = l.trim();
                    r.starts_with("return ") && r != "return none" && !r.contains("server.")
                }) {
                    out.todos.push(todo(
                        origin[i],
                        MIDDLEWARE,
                        "a middleware is a `middleware Name` declaration whose handle returns none to go on or a response to answer; this function returns text that may be empty",
                    ));
                    i = end;
                    continue;
                }
                push_change(
                    out,
                    origin[i],
                    MIDDLEWARE,
                    &line,
                    &format!("middleware {name}"),
                );
                moved.push((name.to_string(), body, origin[i]));
                lines.drain(i..end);
                origin.drain(i..end);
            }
            _ => i += 1,
        }
    }
    if moved.is_empty() {
        return;
    }
    // A functions: section left empty goes away.
    let mut k = 0;
    while k < lines.len() {
        if lines[k].trim_end() == "functions:" {
            let next = lines[k + 1..]
                .iter()
                .position(|l| !l.trim().is_empty())
                .map(|p| k + 1 + p);
            if next.is_none_or(|n| !lines[n].starts_with('\t')) {
                lines.remove(k);
                origin.remove(k);
                continue;
            }
        }
        k += 1;
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
        origin.pop();
    }
    for (name, body, at) in moved {
        let mut block = vec![
            String::new(),
            format!("middleware {name}"),
            "\tfunctions:".to_string(),
            "\t\tResponse? handle(Request req)".to_string(),
        ];
        block.extend(body);
        for l in block {
            lines.push(l);
            origin.push(at);
        }
    }
    lines.push(String::new());
    origin.push(origin.last().copied().unwrap_or(1));
}

fn push_change(out: &mut Rewrite, line: usize, rule: &'static str, before: &str, after: &str) {
    out.changes.push(Change {
        line,
        rule,
        before: before.trim().to_string(),
        after: after.trim().to_string(),
    });
}

/// SRV-24: route sub-blocks move to the route header and the handler.
fn sub_blocks(lines: &mut Vec<String>, origin: &mut Vec<usize>, out: &mut Rewrite) {
    const LABELS: [&str; 5] = ["guard:", "cache:", "middleware:", "returns:", "handle:"];
    let label_of = |t: &str| LABELS.iter().find(|l| t.starts_with(**l)).copied();
    let mut i = 0;
    let mut block = Block::None;
    while i < lines.len() {
        block = Block::of(&lines[i]).unwrap_or(block);
        let header = lines[i].clone();
        let is_route = block == Block::Endpoints
            && header.starts_with('\t')
            && !header.starts_with("\t\t")
            && header.trim_end().ends_with(':')
            && header.contains('"');
        if !is_route {
            i += 1;
            continue;
        }
        // The route body: deeper lines up to the next route header.
        let body_start = i + 1;
        let mut body_end = body_start;
        while body_end < lines.len() {
            let l = &lines[body_end];
            if !l.trim().is_empty() && !l.starts_with("\t\t") {
                break;
            }
            body_end += 1;
        }
        let base = "\t\t";
        let top: Vec<usize> = (body_start..body_end)
            .filter(|&k| {
                let l = &lines[k];
                l.starts_with(base)
                    && !l.starts_with("\t\t\t")
                    && !l.trim().starts_with("//")
                    && !l.trim().is_empty()
            })
            .collect();
        let has_sub = top.iter().any(|&k| label_of(lines[k].trim()).is_some());
        if !has_sub {
            i = body_end.max(i + 1);
            continue;
        }
        let at = origin[i];
        let mut roles: Vec<String> = Vec::new();
        let mut cache = String::new();
        let mut mws: Vec<String> = Vec::new();
        let mut checks: Vec<String> = Vec::new();
        let mut handle: Vec<String> = Vec::new();
        let mut handle_origin: Vec<usize> = Vec::new();
        let mut ok = true;
        let mut k_idx = 0;
        while k_idx < top.len() {
            let k = top[k_idx];
            let next = top.get(k_idx + 1).copied().unwrap_or(body_end);
            let t = lines[k].trim().to_string();
            let Some(label) = label_of(&t) else {
                ok = false;
                break;
            };
            let inline = t[label.len()..].trim().to_string();
            let nested: Vec<usize> = (k + 1..next)
                .filter(|&m| !lines[m].trim().is_empty())
                .collect();
            match label {
                "guard:" => {
                    let mut clauses: Vec<String> = Vec::new();
                    if !inline.is_empty() {
                        clauses.push(inline.clone());
                    }
                    clauses.extend(nested.iter().map(|&m| lines[m].trim().to_string()));
                    for c in clauses {
                        if let Some(list) = c
                            .strip_prefix("role in [")
                            .and_then(|r| r.strip_suffix(']'))
                        {
                            roles.extend(
                                list.split(',')
                                    .map(|r| r.trim().trim_matches('"').to_string()),
                            );
                        } else if let Some(r) = c.strip_prefix("role == ") {
                            roles.push(r.trim().trim_matches('"').to_string());
                        } else if c == "authenticated" {
                            checks.push(
                                "if not auth.requireAuth()\n\treturn server.unauthorized()"
                                    .to_string(),
                            );
                        } else {
                            checks.push(format!(
                                "if not ({c})\n\tif auth.requireAuth()\n\t\treturn server.forbidden()\n\treturn server.unauthorized()"
                            ));
                        }
                    }
                }
                "cache:" => cache = inline,
                "middleware:" => {
                    let list = inline.trim_start_matches('[').trim_end_matches(']');
                    mws.extend(
                        list.split(',')
                            .map(|m| m.trim().to_string())
                            .filter(|m| !m.is_empty()),
                    );
                }
                "returns:" => {}
                _ => {
                    for m in k + 1..next {
                        let l = &lines[m];
                        handle.push(l.strip_prefix('\t').unwrap_or(l).to_string());
                        handle_origin.push(origin[m]);
                    }
                }
            }
            k_idx += 1;
        }
        let head = header
            .trim_end()
            .trim_end_matches(':')
            .trim_end()
            .to_string();
        if !ok
            || (!roles.is_empty() && head.contains('['))
            || (!cache.is_empty() && head.contains("cache("))
        {
            out.todos.push(todo(
                at,
                SUB_BLOCKS,
                "route sub-blocks were removed: move [roles] cache() middleware() to the route header and the handle: statements under the route",
            ));
            i = body_end;
            continue;
        }
        // Header modifiers in their fixed order: [guard] cache() middleware().
        let (path_part, mods) = match head.rfind('"') {
            Some(q) => (head[..=q].to_string(), head[q + 1..].trim().to_string()),
            None => (head.clone(), String::new()),
        };
        let mut new_head = path_part;
        if !roles.is_empty() {
            new_head.push_str(&format!(" [{}]", roles.join(", ")));
        }
        let mut rest_mods = mods.clone();
        if !cache.is_empty() {
            let (before_mw, mw_part) = match rest_mods.find("middleware(") {
                Some(p) => (
                    rest_mods[..p].trim().to_string(),
                    rest_mods[p..].to_string(),
                ),
                None => (rest_mods.clone(), String::new()),
            };
            rest_mods = format!("{} cache({cache}) {}", before_mw, mw_part)
                .trim()
                .to_string();
        }
        if !mws.is_empty() {
            if let Some(p) = rest_mods.find("middleware(") {
                let close = rest_mods[p..]
                    .find(')')
                    .map(|c| p + c)
                    .unwrap_or(rest_mods.len());
                rest_mods = format!(
                    "{}, {}{}",
                    &rest_mods[..close],
                    mws.join(", "),
                    &rest_mods[close..]
                );
            } else {
                rest_mods = format!("{} middleware({})", rest_mods, mws.join(", "))
                    .trim()
                    .to_string();
            }
        }
        if !rest_mods.is_empty() {
            new_head.push(' ');
            new_head.push_str(rest_mods.trim());
        }
        new_head.push_str(" :");
        let mut new_lines = vec![new_head];
        let mut new_origin = vec![at];
        for c in &checks {
            for l in c.split('\n') {
                new_lines.push(format!("\t\t{l}"));
                new_origin.push(at);
            }
        }
        new_lines.extend(handle);
        new_origin.extend(handle_origin);
        out.changes.push(Change {
            line: at,
            rule: SUB_BLOCKS,
            before: header.trim().to_string(),
            after: new_lines[0].trim().to_string(),
        });
        let added = new_lines.len();
        lines.splice(i..body_end, new_lines);
        origin.splice(i..body_end, new_origin);
        i += added;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(src: &str) -> Rewrite {
        rewrite(src, "app/server/api/x.cln", None)
    }

    #[test]
    fn responses_carry_the_library_name() {
        let src = "endpoints:\n\tGET \"/a\" :\n\t\tif x\n\t\t\treturn notFound()\n\t\thttpHeader(\"X-A\", \"1\")\n\t\treturn json({ ok: true })\n\n\tPOST \"/b\" :\n\t\treturn status(201, json.dataToText({ id: 1 }))\n\n\tGET \"/c\" :\n\t\treturn httpError(429, \"slow\")\n";
        let r = run(src);
        assert_eq!(
            r.source,
            "endpoints:\n\tGET \"/a\" :\n\t\tif x\n\t\t\treturn server.notFound()\n\t\tres.header(\"X-A\", \"1\")\n\t\treturn server.json({ ok: true })\n\n\tPOST \"/b\" :\n\t\treturn server.json({ id: 1 }, 201)\n\n\tGET \"/c\" :\n\t\treturn server.error(429, \"slow\")\n"
        );
        assert!(r.todos.is_empty());
    }

    #[test]
    fn a_status_around_json_keeps_the_data() {
        let r = run("endpoints:\n\tGET \"/a\" :\n\t\treturn status(500, json({error: \"x\"}))\n");
        assert!(
            r.source.contains("return server.json({error: \"x\"}, 500)"),
            "{}",
            r.source
        );
    }

    #[test]
    fn raw_host_responses_become_the_library_forms() {
        let r = run("endpoints:\n\tGET \"/a\" :\n\t\thttp.setHeader(\"Set-Cookie\", c)\n\t\treturn http.respond(201, \"application/json\", t)\n\n\tGET \"/b\" :\n\t\treturn http.redirect(303, \"/\")\n\n\tGET \"/c\" :\n\t\treturn http.respond(200, \"text/html\", page)\n");
        assert!(
            r.source.contains("res.header(\"Set-Cookie\", c)"),
            "{}",
            r.source
        );
        assert!(
            r.source
                .contains("return res.text(t, \"application/json\", 201)"),
            "{}",
            r.source
        );
        assert!(
            r.source.contains("return server.redirect(\"/\", 303)"),
            "{}",
            r.source
        );
        assert!(
            r.source.contains("return server.html(page)"),
            "{}",
            r.source
        );
    }

    #[test]
    fn raw_json_text_is_decoded() {
        let r = run("endpoints:\n\tGET \"/a\" :\n\t\treturn jsonResponse(text)\n");
        assert!(
            r.source
                .contains("return server.json(json.textToData(text))"),
            "{}",
            r.source
        );
    }

    #[test]
    fn a_function_the_file_declares_is_left_alone() {
        let src = "functions:\n\tstring notFound()\n\t\treturn \"\"\n\nendpoints:\n\tGET \"/a\" :\n\t\treturn notFound()\n";
        assert_eq!(run(src).source, src);
    }

    #[test]
    fn text_inside_strings_is_not_code() {
        let src = "endpoints:\n\tGET \"/a\" :\n\t\treturn server.json(\"use json(x)\")\n";
        assert_eq!(run(src).source, src);
    }

    #[test]
    fn request_reads_are_fields() {
        let src = "endpoints:\n\tGET \"/u/:id\" :\n\t\tstring id = req.param(\"id\")\n\t\tstring q = req.query(\"q\")\n\t\tstring t = req.cookie(\"theme\")\n\t\tany b = json.textToData(req.body())\n\t\treturn server.json({ m: req.method() })\n";
        let r = run(src);
        assert_eq!(
            r.source,
            "endpoints:\n\tGET \"/u/:id\" :\n\t\tstring id = req.params.id\n\t\tstring q = req.query.q default \"\"\n\t\tstring t = req.cookies[\"theme\"] default \"\"\n\t\tany b = json.textToData(req.body)\n\t\treturn server.json({ m: req.method })\n"
        );
    }

    #[test]
    fn a_field_read_as_an_argument_has_no_extra_brackets() {
        let r = run("endpoints:\n\tGET \"/a\" :\n\t\tstring l = f(req.query(\"lang\"))\n\t\tstring m = g(req.query(\"a\"), 1)\n\t\treturn server.json(l)\n");
        assert!(
            r.source
                .contains("string l = f(req.query.lang default \"\")"),
            "{}",
            r.source
        );
        assert!(
            r.source
                .contains("string m = g(req.query.a default \"\", 1)"),
            "{}",
            r.source
        );
    }

    #[test]
    fn headers_json_is_a_todo() {
        let r = run(
            "endpoints:\n\tGET \"/a\" :\n\t\tstring h = req.headers()\n\t\treturn server.json(h)\n",
        );
        assert_eq!(r.todos.len(), 1);
        assert_eq!(r.todos[0].rule, REQUEST);
    }

    #[test]
    fn feed_becomes_stream() {
        let src = "endpoints:\n\tFEED \"/s\" :\n\t\tfeed.emit(\"a\")\n\t\tif not feed.isConnected()\n\t\t\treturn \"\"\n\t\tfeed.close()\n";
        assert_eq!(
            run(src).source,
            "endpoints:\n\tSTREAM \"/s\" :\n\t\tstream.emit(\"a\")\n\t\tif not stream.isConnected()\n\t\t\treturn \"\"\n\t\tstream.close()\n"
        );
    }

    #[test]
    fn live_uses_conn_and_message() {
        let src = "endpoints:\n\tLIVE \"/ws\" :\n\t\tinteger cid = live.clientId()\n\t\tlive.roomJoin(live.clientId(), \"lobby\")\n\n\t\tlive.onMessage:\n\t\t\tlive.roomBroadcast(\"lobby\", live.message())\n\t\t\tlive.send(live.clientId(), \"ok\")\n\n\t\tlive.onClose:\n\t\t\tlive.roomLeave(live.clientId(), \"lobby\")\n";
        assert_eq!(
            run(src).source,
            "endpoints:\n\tLIVE \"/ws\" :\n\t\tstring cid = conn.id()\n\t\tconn.join(\"lobby\")\n\n\t\tonMessage:\n\t\t\tlive.broadcast(\"lobby\", message.text())\n\t\t\tconn.reply(\"ok\")\n\n\t\tonClose:\n\t\t\tconn.leave(\"lobby\")\n"
        );
    }

    #[test]
    fn middleware_returns_its_response() {
        let src = "middleware RateLimit\n\tfunctions:\n\t\tRequest handle(Request req)\n\t\t\tif req.path == \"/x\"\n\t\t\t\treq.response = httpError(429, \"slow\")\n\t\t\treturn req\n";
        assert_eq!(
            run(src).source,
            "middleware RateLimit\n\tfunctions:\n\t\tResponse? handle(Request req)\n\t\t\tif req.path == \"/x\"\n\t\t\t\treturn server.error(429, \"slow\")\n\t\t\treturn none\n"
        );
    }

    #[test]
    fn a_function_middleware_becomes_a_declaration() {
        let src = "endpoints:\n\tGET \"/a\" middleware(Gate) :\n\t\treturn server.json(1)\n\nfunctions:\n\tstring Gate()\n\t\tif x\n\t\t\treturn server.error(503, \"m\")\n\t\treturn \"\"\n";
        assert_eq!(
            run(src).source,
            "endpoints:\n\tGET \"/a\" middleware(Gate) :\n\t\treturn server.json(1)\n\nmiddleware Gate\n\tfunctions:\n\t\tResponse? handle(Request req)\n\t\t\tif x\n\t\t\t\treturn server.error(503, \"m\")\n\t\t\treturn none\n"
        );
    }

    #[test]
    fn sub_blocks_move_to_the_header() {
        let src = "endpoints:\n\tGET \"/a\" :\n\t\tguard:\n\t\t\trole in [\"admin\", \"editor\"]\n\t\tcache: 300\n\t\tmiddleware: [Audit]\n\t\treturns: User\n\t\thandle:\n\t\t\treturn server.json(1)\n";
        assert_eq!(
            run(src).source,
            "endpoints:\n\tGET \"/a\" [admin, editor] cache(300) middleware(Audit) :\n\t\treturn server.json(1)\n"
        );
    }

    #[test]
    fn send_from_in_the_old_order_is_a_todo() {
        let old = run("endpoints:\n\tGET \"/a\" :\n\t\tstring id = email.sendFrom(to, \"Hi\", html, text, from)\n\t\treturn server.json(id)\n");
        assert_eq!(
            old.todos.len(),
            1,
            "{:?}",
            old.todos.iter().map(|t| &t.message).collect::<Vec<_>>()
        );
        let new = run("endpoints:\n\tGET \"/a\" :\n\t\tstring id = email.sendFrom(\"s@b.c\", \"a@b.c\", \"Hi\", html, text)\n\t\treturn server.json(id)\n");
        assert!(new.todos.is_empty());
    }

    #[test]
    fn routes_use_to() {
        let src = "routes:\n\tredirect: \"/old\" → \"/new\"\n\tredirect: \"/a\" -> \"/b\"\n";
        assert_eq!(
            run(src).source,
            "routes:\n\tredirect: \"/old\" to \"/new\"\n\tredirect: \"/a\" to \"/b\"\n"
        );
    }

    #[test]
    fn a_file_without_the_server_library_is_untouched() {
        let src = "start:\n\tprint(json({ a: 1 }))\n";
        assert_eq!(rewrite(src, "main.cln", None).source, src);
    }

    #[test]
    fn rewritten_code_has_nothing_left() {
        let src = "endpoints:\n\tGET \"/a\" :\n\t\treturn badRequest(\"x\")\n";
        let once = run(src).source;
        let twice = run(&once);
        assert_eq!(twice.source, once);
        assert!(twice.changes.is_empty());
    }
}
