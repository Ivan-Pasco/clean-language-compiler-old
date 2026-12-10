//! Rewrites for the ui library's removed forms (Phase 5 slice 5.8,
//! foundation/convergence/gaps/lib-ui.md recommendations, decisions 4.5 and
//! 4.6 in decisions/04-libraries.md).
//!
//! frame.ui's `component` and `html:` blocks are expanded by the plugin, so
//! these rules work on the text, one line at a time outside comments, plus
//! one block-level rewrite of each component body. They run on a file that
//! uses the ui library (a `libraries:` line naming `ui`, a `component`
//! header, or a file under `app/ui/`) and on `.html` pages and layouts
//! ([`rewrite_html`]):
//!
//! - `component: tag="t" client="c"` / `component Name: tag="t"` → one
//!   header form `component Name:` with the settings `tag = "t"` (only when
//!   it is not the tag derived from the name) and `client = "c"` as the first
//!   body lines (UI-07, UI-20);
//! - component body sections in the fixed order — settings, `inputs:`,
//!   `state:`, the client sections, `functions:`, `html:`, `fallback:`; an
//!   `events:` section joins `functions:` and a `computed:` section moves
//!   into `state:` (UI-23, UI-24);
//! - `integer s = ui.addClass(...)` (an action that returns nothing now) →
//!   `ui.addClass(...)` when `s` is only ever assigned from actions (UI-14);
//! - `ui.updateAttr(` → `ui.setAttr(` (UI-59); `ui.clipboardWriteRaw(t)` →
//!   `ui.clipboardWrite(t, "", "")` (UI-65); `ui.checked(s) == 1` →
//!   `ui.checked(s)` and `== 0` → `not ui.checked(s)` (UI-48);
//! - `x = storage.local.get(k)` → `x = storage.local.get(k) default ""`
//!   (UI-63, `get` gives `string?`);
//! - in templates: `cl-external` → `data-reload` (UI-66), `cl-if={e}` →
//!   `cl-if="e"` (UI-38), `/public/...` asset URLs → `/...` (UI-03);
//! - everything without a safe rewrite is a to-do naming the new form: the
//!   event readers (`ui.eventValue()` ... → a typed event parameter, UI-40),
//!   removed functions (UI-43, UI-44, UI-45, UI-62, UI-67), removed
//!   directives and tags (UI-09, UI-10, UI-17, UI-37, UI-39, UI-46, UI-52),
//!   placeholders that are not a name or field path (UI-32).

use super::engine::{Change, Todo};
use super::server::code_mask;

/// Rule id, as listed in `rules::RULES`.
pub const UI: &str = "ui-calls";

/// The result of the ui rules over one source text.
pub struct Rewrite {
    pub source: String,
    /// Original line of each line of `source`.
    pub origin: Vec<usize>,
    pub changes: Vec<Change>,
    pub todos: Vec<Todo>,
}

/// ui actions that return nothing now (UI-14).
const ACTIONS: &[&str] = &[
    "updateElement",
    "patch",
    "addClass",
    "removeClass",
    "toggleClass",
    "setStyle",
    "setAttr",
    "updateAttr",
    "removeAttr",
    "onEvent",
    "setInput",
    "setScroll",
    "filterByText",
    "iframeSend",
];

/// Removed calls with no safe rewrite: the call and what to write instead.
const REMOVED: &[(&str, &str)] = &[
    ("ui.eventValue(", "read `e.value` from a typed `InputEvent e` parameter of the handler (UI-40)"),
    ("ui.eventAttr(", "read `e.dataset[\"name\"]` (or `e.targetId`) from the handler's typed event parameter (UI-40)"),
    ("ui.eventClosestAttr(", "read the handler's typed event parameter (`e.targetId`, `e.dataset`) and put the data on the element the handler is attached to (UI-40)"),
    ("ui.eventType(", "read `e.kind` from the handler's typed event parameter (UI-40)"),
    ("ui.getDragData(", "read `e.data[\"key\"]` from a `DropEvent e` parameter (UI-40)"),
    ("ui.fetch(", "use the client library (`api.get` / `api.post` ...) (UI-44)"),
    ("ui.iframeGetBounds(", "ask the iframe for positions with `ui.iframeSend` and answer from its own script (UI-62)"),
    ("ui.locationHref(", "`ui.navigate(url)` navigates without a full reload; check that is what the page needs (UI-67)"),
    ("ui.locationPath(", "`ui.currentPath()` (it includes the query string) (UI-67)"),
    ("ui.locationQuery(", "read query values on the server (`req.query`) and pass them to the page (UI-67)"),
    ("ui.queryAddClass(", "give the elements ids and call `ui.addClass` for each of `ui.queryAll(selector)`, or put one class on a parent (UI-67)"),
    ("ui.queryRemoveClass(", "give the elements ids and call `ui.removeClass` for each of `ui.queryAll(selector)`, or remove one class on a parent (UI-67)"),
    ("ui.filterByAttr(", "`ui.filterByText` or one class on a parent per filter value (UI-67)"),
    ("ui.observeVisible(", "`ui.intersectObserve(selector, handler, threshold)` with a handler that adds the class (UI-67)"),
    ("ui.getSelection(", "removed with no replacement (UI-67)"),
    ("ui.insertAtCursor(", "removed with no replacement (UI-67)"),
    ("ui.textDiff(", "removed with no replacement (UI-67)"),
    ("ui.setState(", "keep the value in the component's `state:` (UI-67)"),
    ("ui.getState(", "keep the value in the component's `state:` (UI-67)"),
    ("ui.formSubmit(", "submit with a frame.client `form:` section (UI-67)"),
    ("ui.getBounds(", "the result is a `BoundsResult` (`b.x`, `b.width` ...), not JSON text (UI-57)"),
    ("ui.getOffsetBounds(", "the result is a `BoundsResult` (`b.x`, `b.width` ...), not JSON text (UI-57)"),
    ("ui.getScroll(", "the result is a `ScrollResult` (`s.scrollX`, `s.scrollY`), not JSON text (UI-57)"),
    ("ui.queryAll(", "the result is a `list<string>` of `#id` selectors (`\"\"` for a match without an id), not JSON text (UI-58)"),
    ("renderWith(", "pages are served by file routing; give the page its data from the companion's `load()` (UI-43)"),
    ("render(", "pages are served by file routing (`app/ui/web/pages/<name>.html`) (UI-43)"),
    ("rawHtml(", "write `{!value}` in the template (UI-45)"),
    ("escape(", "write `{value}` in the template; it is escaped (UI-45)"),
    ("slot(", "write `<slot></slot>` in the template (UI-45)"),
];

/// Calls whose result is a typed value now (UI-57, UI-58).
const TYPED_RESULTS: &[&str] = &[
    "ui.getBounds(",
    "ui.getOffsetBounds(",
    "ui.getScroll(",
    "ui.queryAll(",
];

/// Whether an `.html` file is a ui page or layout (under `app/ui/`).
pub fn is_ui_html(path: &str) -> bool {
    let p = path.replace('\\', "/");
    p.contains("/app/ui/") || p.starts_with("app/ui/")
}

/// Whether the file uses the ui library.
pub fn uses_ui(source: &str, path: &str) -> bool {
    let p = path.replace('\\', "/");
    if p.contains("/app/ui/") || p.starts_with("app/ui/") {
        return true;
    }
    source.lines().any(|line| {
        let t = line.trim_end();
        if t.starts_with(['\t', ' ']) {
            return t.trim() == "frame.ui";
        }
        is_component_header(t)
            || (t.starts_with("libraries:")
                && t["libraries:".len()..].split(',').any(|n| n.trim() == "ui"))
            || (t.starts_with("plugins:") && t.contains("frame.ui"))
    })
}

fn is_component_header(line: &str) -> bool {
    !line.starts_with(['\t', ' '])
        && (line.starts_with("component:") || line.starts_with("component "))
        && line.contains(':')
}

fn tabs(line: &str) -> usize {
    line.len() - line.trim_start_matches('\t').len()
}

fn is_name_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// `UserCard` → `user-card` (the tag the plugin derives from a name).
pub fn derived_tag(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('-');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// `user-card` → `UserCard`.
fn class_name_of(tag: &str) -> String {
    tag.split('-')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            match c.next() {
                Some(f) => f.to_ascii_uppercase().to_string() + c.as_str(),
                None => String::new(),
            }
        })
        .collect()
}

/// `key="value"` pairs written after a component header's colon.
fn header_attrs(text: &str) -> Option<Vec<(String, String)>> {
    let mut out = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let eq = rest.find('=')?;
        let key = rest[..eq].trim().to_string();
        if key.is_empty() || !key.bytes().all(|b| is_name_byte(b) || b == b'-') {
            return None;
        }
        let after = rest[eq + 1..].trim_start();
        let value = after.strip_prefix('"')?;
        let end = value.find('"')?;
        out.push((key, value[..end].to_string()));
        rest = value[end + 1..].trim_start();
    }
    Some(out)
}

/// An old component header (attributes after the colon) as the new header
/// and its settings lines. `None` when the header is already `component
/// Name:` or cannot be read.
fn new_header(line: &str) -> Option<(String, Vec<String>)> {
    let t = line.trim_end();
    let rest = t.strip_prefix("component")?;
    let colon = rest.find(':')?;
    let name = rest[..colon].trim();
    let attrs_text = rest[colon + 1..].trim();
    if attrs_text.is_empty() || attrs_text.starts_with("//") {
        return None;
    }
    let attrs = header_attrs(attrs_text)?;
    let mut tag = None;
    let mut client = None;
    for (k, v) in &attrs {
        match k.as_str() {
            "tag" => tag = Some(v.clone()),
            "client" => client = Some(v.clone()),
            _ => return None,
        }
    }
    let name = if name.is_empty() {
        class_name_of(tag.as_deref()?)
    } else {
        name.to_string()
    };
    if name.is_empty() {
        return None;
    }
    let mut settings = Vec::new();
    if let Some(tag) = tag {
        if tag != derived_tag(&name) || !derived_tag(&name).contains('-') {
            settings.push(format!("\ttag = \"{tag}\""));
        }
    }
    if let Some(client) = client {
        if client != "off" {
            settings.push(format!("\tclient = \"{client}\""));
        }
    }
    Some((format!("component {name}:"), settings))
}

/// Section kinds of a component body, in the fixed order.
fn section_rank(header: &str) -> Option<usize> {
    let name = header.trim();
    let name = name.strip_suffix(':').unwrap_or(name);
    let word = name.split_whitespace().next().unwrap_or("");
    Some(match word {
        "inputs" => 1,
        "state" | "computed" => 2,
        "load" | "form" | "send" => 3,
        "functions" | "events" => 4,
        "html" => 5,
        "fallback" => 6,
        _ => return None,
    })
}

/// One part of a component body: a section with its nested lines, or the
/// settings before the first section.
struct Part {
    header: Option<(usize, String)>,
    lines: Vec<(usize, String)>,
}

/// Rewrite one component's body lines (each with its original line number)
/// into the fixed section order. Returns the new lines and whether anything
/// moved.
fn reorder_body(body: Vec<(usize, String)>) -> (Vec<(usize, String)>, bool) {
    let mut settings: Vec<(usize, String)> = Vec::new();
    let mut parts: Vec<Part> = Vec::new();
    for (at, line) in body {
        let t = line.trim();
        let is_section = tabs(&line) == 1 && t.ends_with(':') && section_rank(t).is_some();
        if is_section {
            parts.push(Part {
                header: Some((at, line)),
                lines: Vec::new(),
            });
        } else if let Some(last) = parts.last_mut() {
            last.lines.push((at, line));
        } else {
            settings.push((at, line));
        }
    }
    let rank = |p: &Part| section_rank(&p.header.as_ref().unwrap().1).unwrap_or(9);
    let word = |p: &Part| {
        p.header
            .as_ref()
            .unwrap()
            .1
            .trim()
            .trim_end_matches(':')
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string()
    };
    let has_events_or_computed = parts
        .iter()
        .any(|p| matches!(word(p).as_str(), "events" | "computed"));
    let in_order = parts.windows(2).all(|w| rank(&w[0]) <= rank(&w[1]));
    if !has_events_or_computed && in_order {
        let mut out = settings;
        for p in parts {
            out.push(p.header.unwrap());
            out.extend(p.lines);
        }
        return (out, false);
    }
    // Trailing blank lines of a part stay with it; strip them for merging.
    fn trimmed(lines: &[(usize, String)]) -> Vec<(usize, String)> {
        let mut v = lines.to_vec();
        while v.last().is_some_and(|(_, l)| l.trim().is_empty()) {
            v.pop();
        }
        v
    }
    let mut state: Option<Part> = None;
    let mut computed: Vec<(usize, String)> = Vec::new();
    let mut functions: Option<Part> = None;
    let mut events: Vec<(usize, String)> = Vec::new();
    let mut others: Vec<Part> = Vec::new();
    for p in parts {
        match word(&p).as_str() {
            "state" => state = Some(p),
            "computed" => {
                let at = p.header.as_ref().unwrap().0;
                computed.push((at, "\t\tcomputed:".to_string()));
                for (l, text) in trimmed(&p.lines) {
                    if text.trim().is_empty() {
                        computed.push((l, text));
                    } else {
                        computed.push((l, format!("\t{text}")));
                    }
                }
            }
            "functions" => functions = Some(p),
            "events" => {
                events.extend(trimmed(&p.lines));
            }
            _ => others.push(p),
        }
    }
    if !computed.is_empty() {
        let at = computed[0].0;
        let st = state.get_or_insert_with(|| Part {
            header: Some((at, "\tstate:".to_string())),
            lines: Vec::new(),
        });
        let mut lines = trimmed(&st.lines);
        lines.push((at, String::new()));
        lines.extend(computed);
        lines.push((at, String::new()));
        st.lines = lines;
    }
    if !events.is_empty() {
        let at = events[0].0;
        let f = functions.get_or_insert_with(|| Part {
            header: Some((at, "\tfunctions:".to_string())),
            lines: Vec::new(),
        });
        let mut lines = trimmed(&f.lines);
        if !lines.is_empty() {
            lines.push((at, String::new()));
        }
        lines.extend(events);
        lines.push((at, String::new()));
        f.lines = lines;
    }
    let mut all: Vec<Part> = others;
    if let Some(s) = state {
        all.push(s);
    }
    if let Some(f) = functions {
        all.push(f);
    }
    all.sort_by_key(|p| rank(p));
    let mut out = settings;
    for p in all {
        out.push(p.header.unwrap());
        out.extend(p.lines);
    }
    // No double blank lines and no blank line right after a header.
    let mut clean: Vec<(usize, String)> = Vec::new();
    for (at, line) in out {
        let blank = line.trim().is_empty();
        if blank
            && clean
                .last()
                .is_some_and(|(_, l)| l.trim().is_empty() || l.trim_end().ends_with(':'))
        {
            continue;
        }
        clean.push((at, line));
    }
    (clean, true)
}

/// The position just after the call that starts at `open` (the index of its
/// `(`), or `None` when it is not closed on this line.
fn call_end(line: &str, open: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut i = open;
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
        } else if c == b'(' {
            depth += 1;
        } else if c == b')' {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}

/// Find `needle` in the code of `line` (not in text or comments) at a name
/// boundary.
fn find_code(line: &str, needle: &str, from: usize) -> Option<usize> {
    let mask = code_mask(line);
    let bytes = line.as_bytes();
    let mut start = from;
    while let Some(rel) = line.get(start..)?.find(needle) {
        let at = start + rel;
        let boundary = at == 0 || !(is_name_byte(bytes[at - 1]) || bytes[at - 1] == b'.');
        if mask[at] && boundary {
            return Some(at);
        }
        start = at + 1;
    }
    None
}

/// `integer s = ui.<action>(` at the start of a statement: the variable.
fn action_declaration(t: &str) -> Option<(String, &'static str)> {
    let rest = t.strip_prefix("integer ")?;
    let eq = rest.find(" = ui.")?;
    let var = rest[..eq].trim();
    if var.is_empty() || !var.bytes().all(is_name_byte) {
        return None;
    }
    let call = &rest[eq + " = ui.".len()..];
    ACTIONS
        .iter()
        .find(|a| call.starts_with(&format!("{a}(")))
        .map(|a| (var.to_string(), *a))
}

/// `s = ui.<action>(` (a reassignment).
fn action_assignment<'a>(t: &'a str, var: &str) -> Option<&'a str> {
    let rest = t.strip_prefix(var)?.strip_prefix(" = ")?;
    let call = rest.strip_prefix("ui.")?;
    if ACTIONS.iter().any(|a| call.starts_with(&format!("{a}("))) {
        Some(rest)
    } else {
        None
    }
}

/// Whether `var` is used in `line` other than as `var = ui.<action>(`.
fn other_use(line: &str, var: &str) -> bool {
    let t = line.trim();
    if action_assignment(t, var).is_some() {
        return false;
    }
    find_code(line, var, 0).is_some_and(|at| {
        let after = line.as_bytes().get(at + var.len()).copied();
        !after.is_some_and(is_name_byte)
    })
}

/// Line-level rewrites of the code of one line (outside comments).
fn rewrite_code(line: &str) -> String {
    let mut out = line.to_string();
    // ui.updateAttr( → ui.setAttr(
    while let Some(at) = find_code(&out, "ui.updateAttr(", 0) {
        out.replace_range(at..at + "ui.updateAttr(".len(), "ui.setAttr(");
    }
    // ui.clipboardWriteRaw(t) → ui.clipboardWrite(t, "", "")
    let mut from = 0;
    while let Some(at) = find_code(&out, "ui.clipboardWriteRaw(", from) {
        let open = at + "ui.clipboardWriteRaw".len();
        match call_end(&out, open) {
            Some(end) => {
                let arg = out[open + 1..end - 1].to_string();
                let new = format!("ui.clipboardWrite({arg}, \"\", \"\")");
                out.replace_range(at..end, &new);
                from = at + new.len();
            }
            None => break,
        }
    }
    // ui.checked(s) == 1 / != 0 → ui.checked(s); == 0 / != 1 → not ui.checked(s)
    let mut from = 0;
    while let Some(at) = find_code(&out, "ui.checked(", from) {
        let open = at + "ui.checked".len();
        let Some(end) = call_end(&out, open) else {
            break;
        };
        let call = out[at..end].to_string();
        let rest = &out[end..];
        let mut replaced = false;
        for (op, positive) in [
            (" == 1", true),
            (" != 0", true),
            (" == 0", false),
            (" != 1", false),
        ] {
            if rest.starts_with(op)
                && !rest[op.len()..]
                    .bytes()
                    .next()
                    .is_some_and(|b| b.is_ascii_digit())
            {
                let new = if positive {
                    call.clone()
                } else {
                    format!("not {call}")
                };
                out.replace_range(at..end + op.len(), &new);
                from = at + new.len();
                replaced = true;
                break;
            }
        }
        if !replaced {
            from = end;
        }
    }
    // x = storage.local.get(k) → x = storage.local.get(k) default ""
    for area in ["storage.local.get(", "storage.session.get("] {
        if let Some(at) = find_code(&out, area, 0) {
            let before = out[..at].trim_end();
            let open = at + area.len() - 1;
            if let Some(end) = call_end(&out, open) {
                let tail = out[end..].trim();
                let whole_value =
                    before.ends_with('=') && (tail.is_empty() || tail.starts_with("//"));
                // `string? x = storage.local.get(k)` already takes the
                // optional value: no default.
                let optional_target = before
                    .trim_end_matches('=')
                    .split_whitespace()
                    .next()
                    .is_some_and(|ty| ty.ends_with('?'))
                    && before.trim_end_matches('=').split_whitespace().count() >= 2;
                if whole_value
                    && !optional_target
                    && !out[end..].trim_start().starts_with("default")
                {
                    out.insert_str(end, " default \"\"");
                }
            }
        }
    }
    out
}

/// Names of the functions `source` declares (`<type> name(...)` headers).
fn declared_functions(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in source.lines() {
        let t = line.trim();
        if !line.starts_with('\t') || !t.ends_with(')') || t.contains(" = ") {
            continue;
        }
        let Some(open) = t.find('(') else { continue };
        let head: Vec<&str> = t[..open].split_whitespace().collect();
        if head.len() == 2 && head[1].bytes().all(is_name_byte) {
            out.push(head[1].to_string());
        }
    }
    out
}

/// To-dos for the code of one line. `own` are the functions the file
/// declares: a call to one of them is not the removed library helper.
fn code_todos(line: &str, at: usize, own: &[String], todos: &mut Vec<Todo>) {
    for (call, message) in REMOVED {
        // Typed results: only text read the old way (`string x = ...`) is
        // an old form.
        if TYPED_RESULTS.contains(call) && !line.trim_start().starts_with("string ") {
            continue;
        }
        let bare = !call.starts_with("ui.");
        if bare && own.iter().any(|f| *call == format!("{f}(")) {
            continue;
        }
        if let Some(pos) = find_code(line, call, 0) {
            // A bare `render(` / `escape(` / `slot(` is the removed helper
            // only as a plain call, not as a method (`x.render()`) or a
            // longer name.
            if bare && pos > 0 && line.as_bytes()[pos - 1] == b'.' {
                continue;
            }
            todos.push(Todo {
                line: at,
                rule: UI.to_string(),
                message: format!("`{}...)`: {}", call.trim_end_matches('('), message),
            });
        }
    }
    if let Some(pos) = find_code(line, "ui.iframeOnMessage(", 0) {
        let open = pos + "ui.iframeOnMessage".len();
        if let Some(end) = call_end(line, open) {
            if !line[open + 1..end - 1].contains(',') {
                todos.push(Todo {
                    line: at,
                    rule: UI.to_string(),
                    message: "`ui.iframeOnMessage(handler)`: add the list of exact origins allowed to send (`[\"https://...\"]`, `\"null\"` for a srcdoc frame) (UI-61)".to_string(),
                });
            }
        }
    }
    let t = line.trim_start();
    if t.starts_with("integer ") && find_code(line, "ui.checked(", 0).is_some() {
        todos.push(Todo {
            line: at,
            rule: UI.to_string(),
            message: "`ui.checked` gives a boolean: declare the variable `boolean` and compare without `== 1` (UI-48)".to_string(),
        });
    }
}

/// Template rewrites inside the markup of one line (an `html:` block line,
/// or a line of an `.html` file).
fn rewrite_markup(line: &str) -> String {
    let mut out = line.to_string();
    // cl-external → data-reload
    let mut from = 0;
    while let Some(rel) = out[from..].find("cl-external") {
        let at = from + rel;
        let end = at + "cl-external".len();
        let boundary_before = at == 0 || matches!(out.as_bytes()[at - 1], b' ' | b'\t' | b'<');
        let boundary_after = out
            .as_bytes()
            .get(end)
            .is_none_or(|b| matches!(b, b' ' | b'>' | b'/' | b'=' | b'\t'));
        if boundary_before && boundary_after {
            out.replace_range(at..end, "data-reload");
            from = at + "data-reload".len();
        } else {
            from = end;
        }
    }
    // cl-if={e} / cl-show={e} → cl-if="e"
    for attr in ["cl-if={", "cl-show={"] {
        let mut from = 0;
        while let Some(rel) = out[from..].find(attr) {
            let at = from + rel;
            let open = at + attr.len() - 1;
            let mut depth = 0;
            let mut close = None;
            for (i, c) in out[open..].char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            close = Some(open + i);
                            break;
                        }
                    }
                    _ => {}
                }
            }
            match close {
                Some(close) if !out[open + 1..close].contains('"') => {
                    let expr = out[open + 1..close].trim().to_string();
                    let name = &attr[..attr.len() - 2];
                    let new = format!("{name}=\"{expr}\"");
                    out.replace_range(at..close + 1, &new);
                    from = at + new.len();
                }
                _ => from = open + 1,
            }
        }
    }
    // href="/public/..." / src='/public/...' → "/..." (public/ is the web root)
    for quote in ['"', '\''] {
        let needle = format!("{quote}/public/");
        while let Some(at) = out.find(&needle) {
            out.replace_range(at + 1..at + "/public/".len() + 1, "/");
        }
    }
    out
}

/// Whether a placeholder body is a name or a field path.
fn is_name_path(text: &str) -> bool {
    !text.is_empty()
        && text.split('.').all(|part| {
            !part.is_empty()
                && part.bytes().all(is_name_byte)
                && !part.as_bytes()[0].is_ascii_digit()
        })
}

/// To-dos for the markup of one line.
///
/// `in_raw` carries, from line to line, whether the text is inside a
/// `<style>` or `<script>` element: its text is copied as written, so braces
/// there are no placeholders.
fn markup_todos(line: &str, at: usize, in_raw: &mut bool, todos: &mut Vec<Todo>) {
    let checks: &[(&str, &str)] = &[
        ("cl-client", "`cl-client`: set hydration with the `client` attribute of a component tag (UI-37)"),
        ("cl-slot", "`cl-slot`: use a `<slot>` element (UI-37)"),
        ("cl-validate", "`cl-validate`: validate with a validator rule set through the client library's `form:` section (UI-37)"),
        ("error-message=", "`error-message`: validation messages come from the validator rule set (UI-37)"),
        ("<screen", "`<screen>`: place a component tag instead (UI-09)"),
        ("<style scoped", "`<style scoped>`: CSS lives in `public/css/*.css`, linked with `<link>` (UI-52)"),
        (" onerror=", "`onerror`: runtime errors are caught by a `cl-boundary` element (UI-46)"),
        ("cl-if={", "`cl-if={...}`: write the condition quoted, and prepare text comparisons as a boolean in `load()` or computed state (UI-38)"),
        ("cl-show={", "`cl-show={...}`: write the condition quoted, and prepare text comparisons as a boolean in `load()` or computed state (UI-38)"),
    ];
    for (needle, message) in checks {
        if line.contains(needle) {
            todos.push(Todo {
                line: at,
                rule: UI.to_string(),
                message: (*message).to_string(),
            });
        }
    }
    if line.contains("<page") && (line.contains(" auth=") || line.contains(" roles=")) {
        todos.push(Todo {
            line: at,
            rule: UI.to_string(),
            message: "`<page auth roles>`: access rules live in `app/server/routes.cln` guards and the companion's `guard()` (UI-17)".to_string(),
        });
    }
    // Placeholders that are not a name or field path (UI-32).
    let bytes = line.as_bytes();
    let lower = line.to_ascii_lowercase();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let rest = &lower[i..];
            if !*in_raw && (rest.starts_with("<style") || rest.starts_with("<script")) {
                *in_raw = true;
            } else if *in_raw && (rest.starts_with("</style") || rest.starts_with("</script")) {
                *in_raw = false;
            }
        }
        if *in_raw {
            i += 1;
            continue;
        }
        if bytes[i] == b'{' {
            if bytes.get(i + 1) == Some(&b'{') {
                i += 2;
                continue;
            }
            if let Some(rel) = line[i + 1..].find('}') {
                let inner = &line[i + 1..i + 1 + rel];
                let body = inner.strip_prefix('!').unwrap_or(inner).trim();
                let attr_value = i > 0 && bytes[i - 1] == b'=';
                if !attr_value && !body.is_empty() && !is_name_path(body) {
                    todos.push(Todo {
                        line: at,
                        rule: UI.to_string(),
                        message: format!(
                            "`{{{inner}}}`: a placeholder holds a name or a field path; prepare the value in `load()` or computed state (UI-32)"
                        ),
                    });
                }
                i += rel + 2;
                continue;
            }
        }
        i += 1;
    }
}

/// Apply the ui rules to `source` (`only` limits the run to one rule).
pub fn rewrite(source: &str, path: &str, only: Option<&str>) -> Rewrite {
    let lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let mut out = Rewrite {
        source: source.to_string(),
        origin: (1..=lines.len()).collect(),
        changes: Vec::new(),
        todos: Vec::new(),
    };
    if only.is_some_and(|r| r != UI) || !uses_ui(source, path) {
        return out;
    }

    let own = declared_functions(source);
    // Pass 1: component headers and body order.
    let mut staged: Vec<(usize, String)> = Vec::with_capacity(lines.len() + 4);
    let mut i = 0;
    while i < lines.len() {
        let line = &lines[i];
        let at = i + 1;
        if is_component_header(line.trim_end()) {
            let mut header = (at, line.clone());
            let mut settings: Vec<(usize, String)> = Vec::new();
            if let Some((new, set)) = new_header(line) {
                out.changes.push(Change {
                    line: at,
                    rule: UI,
                    before: line.trim().to_string(),
                    after: std::iter::once(new.clone())
                        .chain(set.iter().map(|s| s.trim().to_string()))
                        .collect::<Vec<_>>()
                        .join(" / "),
                });
                header = (at, new);
                settings = set.into_iter().map(|s| (at, s)).collect();
            } else if line.trim_end() != line.trim_end().trim_end_matches(':')
                && line.trim_start_matches("component").trim() == ":"
            {
                out.todos.push(Todo {
                    line: at,
                    rule: UI.to_string(),
                    message: "`component:` needs a name: `component Name:` (UI-20)".to_string(),
                });
            }
            let mut body: Vec<(usize, String)> = settings;
            let mut j = i + 1;
            while j < lines.len() {
                let l = &lines[j];
                if !l.is_empty() && !l.starts_with(['\t', ' ']) && !l.trim().is_empty() {
                    break;
                }
                body.push((j + 1, l.clone()));
                j += 1;
            }
            // Blank lines after the body belong to what follows.
            let mut tail: Vec<(usize, String)> = Vec::new();
            while body.last().is_some_and(|(_, l)| l.trim().is_empty()) {
                tail.insert(0, body.pop().unwrap());
            }
            let (body, moved) = reorder_body(body);
            if moved {
                out.changes.push(Change {
                    line: at,
                    rule: UI,
                    before: "component sections in another order / events: / computed:".to_string(),
                    after:
                        "settings, inputs:, state: (with computed:), functions:, html:, fallback:"
                            .to_string(),
                });
            }
            for part in &body {
                let t = part.1.trim();
                if tabs(&part.1) == 1 && (t == "render:" || t.starts_with("render ")) {
                    out.todos.push(Todo {
                        line: part.0,
                        rule: UI.to_string(),
                        message: "`render:` section: write the template in `html:` (UI-23)"
                            .to_string(),
                    });
                }
            }
            staged.push(header);
            staged.extend(body);
            staged.extend(tail);
            i = j;
            continue;
        }
        let t = line.trim_end();
        if !t.starts_with(['\t', ' '])
            && (t == "tags:" || (t.starts_with("page ") && t.ends_with(':')))
        {
            out.todos.push(Todo {
                line: at,
                rule: UI.to_string(),
                message: if t == "tags:" {
                    "`tags:` registry: the tag comes from the component's name or its `tag` setting (UI-39)".to_string()
                } else {
                    "`page Name:` block: write the page as an `.html` file in `app/ui/web/pages/` (UI-10)".to_string()
                },
            });
        }
        staged.push((at, line.clone()));
        i += 1;
    }

    // Pass 2: line rewrites. `in_html` tracks markup lines (nested under an
    // `html:` / `html var=...:` / `fallback:` header).
    let mut html_indent: Option<usize> = None;
    let mut in_raw = false;
    let mut kept: Vec<String> = Vec::with_capacity(staged.len());
    let mut origin: Vec<usize> = Vec::with_capacity(staged.len());
    // Pending action variables per function: (var, indices in kept).
    let mut func_indent: Option<usize> = None;
    let mut action_vars: Vec<(String, Vec<usize>, bool)> = Vec::new();
    let flush_actions = |vars: &mut Vec<(String, Vec<usize>, bool)>,
                         kept: &mut Vec<String>,
                         origin: &[usize],
                         changes: &mut Vec<Change>,
                         todos: &mut Vec<Todo>| {
        for (var, idx, used) in vars.drain(..) {
            if used {
                todos.push(Todo {
                    line: origin[idx[0]],
                    rule: UI.to_string(),
                    message: format!("`{var}` holds the result of a ui action, which returns nothing now: drop the variable (UI-14)"),
                });
                continue;
            }
            for k in idx {
                let line = &kept[k];
                let indent: String = line.chars().take_while(|c| *c == '\t').collect();
                let t = line.trim();
                let call = if let Some(rest) = t.strip_prefix("integer ") {
                    rest[rest.find(" = ").unwrap() + 3..].to_string()
                } else {
                    t[t.find(" = ").unwrap() + 3..].to_string()
                };
                let new = format!("{indent}{call}");
                changes.push(Change {
                    line: origin[k],
                    rule: UI,
                    before: t.to_string(),
                    after: call,
                });
                kept[k] = new;
            }
        }
    };
    for (at, line) in staged {
        let t = line.trim();
        let ind = tabs(&line);
        if !t.is_empty() {
            if let Some(h) = html_indent {
                if ind <= h {
                    html_indent = None;
                }
            }
            if let Some(f) = func_indent {
                if ind <= f {
                    flush_actions(
                        &mut action_vars,
                        &mut kept,
                        &origin,
                        &mut out.changes,
                        &mut out.todos,
                    );
                    func_indent = None;
                }
            }
        }
        let mut new = line.clone();
        if html_indent.is_some() {
            new = rewrite_markup(&line);
            markup_todos(&line, at, &mut in_raw, &mut out.todos);
        } else if !t.starts_with("//") {
            new = rewrite_code(&line);
            code_todos(&line, at, &own, &mut out.todos);
            if t == "html:" || t == "fallback:" || (t.starts_with("html ") && t.ends_with(':')) {
                html_indent = Some(ind);
            }
            // A function header: `<type> name(...)` at any depth.
            if func_indent.is_none()
                && ind >= 1
                && t.ends_with(')')
                && !t.contains(" = ")
                && t.contains('(')
            {
                func_indent = Some(ind);
            }
            if func_indent.is_some() {
                if let Some((var, _)) = action_declaration(t) {
                    action_vars.push((var, vec![kept.len()], false));
                } else {
                    let mut matched = false;
                    for (var, idx, _) in action_vars.iter_mut() {
                        if action_assignment(t, var).is_some() {
                            idx.push(kept.len());
                            matched = true;
                        }
                    }
                    if !matched {
                        for (var, _, used) in action_vars.iter_mut() {
                            if other_use(&line, var) {
                                *used = true;
                            }
                        }
                    }
                }
            }
        }
        if new != line {
            out.changes.push(Change {
                line: at,
                rule: UI,
                before: t.to_string(),
                after: new.trim().to_string(),
            });
        }
        kept.push(new);
        origin.push(at);
    }
    flush_actions(
        &mut action_vars,
        &mut kept,
        &origin,
        &mut out.changes,
        &mut out.todos,
    );
    out.changes.sort_by_key(|c| c.line);
    out.source = kept.join("\n");
    out.origin = origin;
    out
}

/// Apply the template rules to an `.html` page or layout.
pub fn rewrite_html(source: &str, only: Option<&str>) -> Rewrite {
    let mut out = Rewrite {
        source: source.to_string(),
        origin: (1..=source.split('\n').count()).collect(),
        changes: Vec::new(),
        todos: Vec::new(),
    };
    if only.is_some_and(|r| r != UI) {
        return out;
    }
    let mut kept = Vec::new();
    let mut in_raw = false;
    for (i, line) in source.split('\n').enumerate() {
        let new = rewrite_markup(line);
        markup_todos(line, i + 1, &mut in_raw, &mut out.todos);
        if new != line {
            out.changes.push(Change {
                line: i + 1,
                rule: UI,
                before: line.trim().to_string(),
                after: new.trim().to_string(),
            });
        }
        kept.push(new);
    }
    out.source = kept.join("\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(source: &str) -> Rewrite {
        rewrite(source, "app/ui/web/components/X.cln", None)
    }

    #[test]
    fn old_headers_become_one_form_with_body_settings() {
        let out = run("component: tag=\"user-card\" client=\"on\"\n\tinputs:\n\t\tstring userId = \"\"\n\thtml:\n\t\t<div>{userId}</div>\n");
        assert_eq!(
            out.source,
            "component UserCard:\n\tclient = \"on\"\n\tinputs:\n\t\tstring userId = \"\"\n\thtml:\n\t\t<div>{userId}</div>\n"
        );
        // A tag that is not the derived one stays as a setting.
        let out = run("component Header: tag=\"site-header\"\n\thtml:\n\t\t<header></header>\n");
        assert_eq!(
            out.source,
            "component Header:\n\ttag = \"site-header\"\n\thtml:\n\t\t<header></header>\n"
        );
        // client="off" is the default and is dropped.
        let out = run("component Feed: tag=\"news-feed\" client=\"off\"\n\thtml:\n\t\t<p></p>\n");
        assert!(out
            .source
            .starts_with("component Feed:\n\ttag = \"news-feed\"\n\thtml:"));
        // Already the new form: untouched.
        let source = "component UserCard:\n\tclient = \"on\"\n\thtml:\n\t\t<div></div>\n";
        assert_eq!(run(source).source, source);
    }

    #[test]
    fn sections_follow_the_fixed_order() {
        let source = "component TodoList:\n\thtml:\n\t\t<ul></ul>\n\tevents:\n\t\tvoid add()\n\t\t\tcount = count + 1\n\tcomputed:\n\t\tstring label\n\t\t\treturn \"n\"\n\tstate:\n\t\tinteger count = 0\n\tfunctions:\n\t\tvoid clear()\n\t\t\tcount = 0\n";
        let out = run(source);
        assert_eq!(
            out.source,
            "component TodoList:\n\tstate:\n\t\tinteger count = 0\n\n\t\tcomputed:\n\t\t\tstring label\n\t\t\t\treturn \"n\"\n\n\tfunctions:\n\t\tvoid clear()\n\t\t\tcount = 0\n\n\t\tvoid add()\n\t\t\tcount = count + 1\n\n\thtml:\n\t\t<ul></ul>\n"
        );
        assert_eq!(out.origin.len(), out.source.split('\n').count());
    }

    #[test]
    fn action_results_are_dropped() {
        let source = "component MobileNav:\n\tfunctions:\n\t\tvoid onMount()\n\t\t\tinteger s = ui.onEvent(\".t\", \"click\", \"toggle\")\n\t\t\ts = ui.addClass(\".n\", \"open\")\n\t\tvoid toggle()\n\t\t\tinteger r = ui.toggleClass(\".n\", \"open\")\n\t\t\tprint(r.toString())\n\thtml:\n\t\t<nav></nav>\n";
        let out = run(source);
        assert!(out.source.contains("\t\t\tui.onEvent(\".t\", \"click\", \"toggle\")\n\t\t\tui.addClass(\".n\", \"open\")\n"));
        // `r` is read later: a to-do, the line stays.
        assert!(out.source.contains("integer r = ui.toggleClass"));
        assert!(out.todos.iter().any(|t| t.message.contains("`r`")));
    }

    #[test]
    fn already_migrated_forms_are_left_alone() {
        // An optional target takes storage's string? as it is.
        let optional = "libraries: ui\n\nfunctions:\n\tvoid f()\n\t\tstring? theme = storage.local.get(\"theme\")\n";
        let out = rewrite(optional, "main.cln", None);
        assert_eq!(out.source, optional);
        assert!(out.changes.is_empty());
        // Braces in <style> / <script> text are CSS, not placeholders.
        let styled = "libraries: ui\n\nfunctions:\n\tstring page()\n\t\thtml:\n\t\t\t<style>p > a { color: red }</style>\n\t\t\t<style>\n\t\t\t\tb { margin: 0 }\n\t\t\t</style>\n\t\t\t<p>{title + 1}</p>\n";
        let out = rewrite(styled, "main.cln", None);
        let messages: Vec<String> = out.todos.iter().map(|t| t.message.clone()).collect();
        assert_eq!(messages.len(), 1, "{messages:?}");
        assert!(messages[0].contains("{title + 1}"), "{messages:?}");
    }

    #[test]
    fn calls_are_renamed_or_marked() {
        let source = "libraries: ui\n\nfunctions:\n\tvoid f()\n\t\tui.updateAttr(\"#a\", \"href\", \"/x\")\n\t\tui.clipboardWriteRaw(code)\n\t\tif ui.checked(\"#c\") == 1\n\t\t\tprint(\"on\")\n\t\tif ui.checked(\"#c\") == 0\n\t\t\tprint(\"off\")\n\t\tstring theme = storage.local.get(\"theme\")\n\t\tstring v = ui.eventValue()\n";
        let out = rewrite(source, "main.cln", None);
        assert!(out.source.contains("ui.setAttr(\"#a\", \"href\", \"/x\")"));
        assert!(out.source.contains("ui.clipboardWrite(code, \"\", \"\")"));
        assert!(out.source.contains("if ui.checked(\"#c\")\n"));
        assert!(out.source.contains("if not ui.checked(\"#c\")\n"));
        // Typed results read as typed values are the new form.
        let typed =
            "libraries: ui\n\nfunctions:\n\tvoid f()\n\t\tlist<string> ids = ui.queryAll(\".c\")\n";
        assert!(rewrite(typed, "main.cln", None).todos.is_empty());
        assert!(out
            .source
            .contains("storage.local.get(\"theme\") default \"\""));
        assert!(out
            .todos
            .iter()
            .any(|t| t.line == 12 && t.message.contains("InputEvent")));
    }

    #[test]
    fn markup_rewrites_and_todos() {
        let source = "component LinkBar:\n\thtml:\n\t\t<a href=\"/public/x.pdf\" cl-external>x</a>\n\t\t<p cl-if={count > 0}>{count + 1}</p>\n\t\t<p cl-validate=\"required\"></p>\n";
        let out = run(source);
        assert!(out.source.contains("<a href=\"/x.pdf\" data-reload>x</a>"));
        assert!(out
            .source
            .contains("<p cl-if=\"count > 0\">{count + 1}</p>"));
        assert!(out.todos.iter().any(|t| t.message.contains("UI-32")));
        assert!(out.todos.iter().any(|t| t.message.contains("cl-validate")));
    }

    #[test]
    fn html_pages_get_the_template_rules() {
        let out = rewrite_html("<page layout=\"main\" auth=\"required\"></page>\n<link href=\"/public/css/a.css\">\n<p>{user.name}</p>\n", None);
        assert!(out.source.contains("<link href=\"/css/a.css\">"));
        assert!(out.todos.iter().any(|t| t.message.contains("UI-17")));
        assert_eq!(out.todos.len(), 1);
    }

    #[test]
    fn a_function_of_the_file_is_not_a_removed_helper() {
        let source = "libraries: ui\n\nstart:\n\tprint(render())\n\nfunctions:\n\tstring render()\n\t\treturn \"x\"\n";
        assert!(rewrite(source, "main.cln", None).todos.is_empty());
        let source = "libraries: ui\n\nstart:\n\tprint(render(\"home\"))\n";
        assert_eq!(rewrite(source, "main.cln", None).todos.len(), 1);
    }

    #[test]
    fn files_without_the_library_are_untouched() {
        let source = "functions:\n\tvoid f()\n\t\tinteger s = ui.addClass(\"a\", \"b\")\n";
        let out = rewrite(source, "main.cln", None);
        assert_eq!(out.source, source);
    }
}
