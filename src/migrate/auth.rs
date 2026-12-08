//! Rewrites for the auth library's removed forms (Phase 5 slice 5.2,
//! foundation/convergence/decisions/04-libraries.md Group 1 and the AUT-*
//! recommendations of gaps/lib-auth.md).
//!
//! frame.auth's `auth:` block is expanded by the plugin, so these rules work
//! on the text, one line at a time, outside string literals and comments.
//! They run only on a file that uses the auth library (a `libraries:` line
//! naming `auth`, an `auth:` / `roles:` / `login:` block, or a file under
//! `app/auth/`). A call whose result changed type or whose failure now
//! raises instead of returning `""` / `0` / `false` is a to-do: rewriting it
//! would change what the program does.

use super::engine::{Change, Todo};
use super::server::{call_text, code_mask, find_calls, rename_calls};

/// Rule ids, as listed in `rules::RULES`.
pub const CONFIG: &str = "auth-config";
pub const CALLS: &str = "auth-calls";

/// The result of the auth rules over one source text.
pub struct Rewrite {
    pub source: String,
    /// Original line of each line of `source`.
    pub origin: Vec<usize>,
    pub changes: Vec<Change>,
    pub todos: Vec<Todo>,
}

/// Whether the text uses the auth library: the file itself, or the project
/// it belongs to (a `main.cln` above it, or an `app/auth/` folder beside its
/// `app/`, names the library — every file of such a project is compiled
/// with it).
pub fn uses_auth(source: &str, path: &str) -> bool {
    let p = path.replace('\\', "/");
    if p.contains("/app/auth/") || p.starts_with("app/auth/") {
        return true;
    }
    if text_uses_auth(source) {
        return true;
    }
    let mut dir = std::path::Path::new(path).parent();
    for _ in 0..8 {
        let Some(d) = dir else { break };
        if d.file_name().is_some_and(|n| n == "app") && d.join("auth").is_dir() {
            return true;
        }
        let main = d.join("main.cln");
        if main.is_file() && main != std::path::Path::new(path) {
            if let Ok(text) = std::fs::read_to_string(&main) {
                if text_uses_auth(&text) {
                    return true;
                }
            }
        }
        dir = d.parent();
    }
    false
}

fn text_uses_auth(source: &str) -> bool {
    source.lines().any(|line| {
        let t = line.trim_end();
        if t.starts_with(['\t', ' ']) {
            return false;
        }
        t == "auth:"
            || t == "login:"
            || (t.starts_with("libraries:")
                && t["libraries:".len()..]
                    .split(',')
                    .any(|n| n.trim() == "auth"))
            || (t.starts_with("plugins:") && t.contains("frame.auth"))
    }) || source.contains("\tframe.auth")
}

fn todo(line: usize, rule: &str, message: &str) -> Todo {
    Todo {
        line,
        rule: rule.to_string(),
        message: message.to_string(),
    }
}

fn leading(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

fn tabs(line: &str) -> usize {
    line.len() - line.trim_start_matches('\t').len()
}

/// `key = value` (or `key? = value`) of a settings line, without a comment.
fn setting(line: &str) -> Option<(String, String)> {
    let mask = code_mask(line);
    let end = (0..line.len())
        .find(|&i| {
            line.as_bytes()[i] == b'/' && line.as_bytes().get(i + 1) == Some(&b'/') && mask[i]
        })
        .unwrap_or(line.len());
    let code = line[..end].trim();
    let (key, value) = code.split_once('=')?;
    if value.starts_with('=') {
        return None;
    }
    Some((
        key.trim().trim_end_matches('?').trim().to_string(),
        value.trim().to_string(),
    ))
}

/// Apply every auth rule (or only `only`) to `source`.
pub fn rewrite(source: &str, path: &str, only: Option<&str>) -> Rewrite {
    let mut out = Rewrite {
        source: source.to_string(),
        origin: (1..=source.split('\n').count()).collect(),
        changes: Vec::new(),
        todos: Vec::new(),
    };
    let wants = |rule: &str| only.is_none_or(|r| r == rule);
    let lines: Vec<String> = source.split('\n').map(str::to_string).collect();
    let uses = uses_auth(source, path);

    if !uses {
        // crypto.hashPassword / crypto.verifyPassword in a program without
        // the auth library: the one name is auth.* (AUT-20).
        if wants(CALLS) {
            for (i, line) in lines.iter().enumerate() {
                for name in ["crypto.hashPassword", "crypto.verifyPassword"] {
                    if !find_calls(line, name).is_empty() {
                        out.todos.push(todo(
                            i + 1,
                            CALLS,
                            &format!(
                                "`{name}` was removed: add `auth` to `libraries:` and write `auth.{}`",
                                &name["crypto.".len()..]
                            ),
                        ));
                    }
                }
            }
        }
        return out;
    }

    let mut kept: Vec<String> = Vec::with_capacity(lines.len());
    let mut origin: Vec<usize> = Vec::with_capacity(lines.len());
    // Inside `auth:` — the section the line belongs to and its indent.
    let mut in_auth = false;
    let mut section = String::new();
    // A removed section (`csrf:` / `tenant:`) being dropped.
    let mut dropping: Option<usize> = None;

    for (i, line) in lines.iter().enumerate() {
        let at = i + 1;
        let trimmed = line.trim();
        if !line.starts_with(['\t', ' ']) && !trimmed.is_empty() && !trimmed.starts_with("//") {
            in_auth = trimmed == "auth:";
            section.clear();
            dropping = None;
            if trimmed == "login:" && wants(CALLS) {
                out.todos.push(todo(
                    at,
                    CALLS,
                    "the `login:` block was removed: check the password with auth.verifyPassword(password, storedHash) in the login handler (a missing user's hash is none) and sign in with auth.login(req, userId, roles: [...], claims: {...})",
                ));
            }
        }
        if let Some(depth) = dropping {
            if trimmed.is_empty() || tabs(line) > depth || trimmed.starts_with("//") {
                continue;
            }
            dropping = None;
        }
        if in_auth && wants(CONFIG) && !trimmed.is_empty() && !trimmed.starts_with("//") {
            if line.starts_with('\t') && trimmed.ends_with(':') && !trimmed.contains('=') {
                section = trimmed.trim_end_matches(':').to_string();
                let section_tabs = tabs(line);
                if section == "csrf" || section == "tenant" {
                    // The section goes when it only says the default.
                    let body: Vec<&String> = lines[i + 1..]
                        .iter()
                        .take_while(|l| l.trim().is_empty() || tabs(l) > section_tabs)
                        .filter(|l| !l.trim().is_empty() && !l.trim().starts_with("//"))
                        .collect();
                    let default_only = body.iter().all(|l| match setting(l) {
                        Some((k, v)) if section == "csrf" => k == "enabled" && v == "true",
                        Some((k, v)) => k == "field" && v == "\"tenantId\"",
                        None => false,
                    });
                    if default_only {
                        out.changes.push(Change {
                            line: at,
                            rule: CONFIG,
                            before: trimmed.to_string(),
                            after: String::new(),
                        });
                        dropping = Some(section_tabs);
                        continue;
                    }
                    let message = if section == "csrf" {
                        "`auth: csrf:` was removed: every POST, PUT, PATCH and DELETE request is checked; give a webhook or bearer-only route csrf(\"exempt\") on its route line, then delete the section"
                    } else {
                        "`auth: tenant:` was removed: the tenant claim is always `tenantId`; set that claim in auth.login and delete the section"
                    };
                    out.todos.push(todo(at, CONFIG, message));
                }
            } else if let Some((key, value)) = setting(line) {
                let mut new: Option<Option<String>> = None;
                match (section.as_str(), key.as_str()) {
                    ("session", "sameSite") => {
                        let lower = value.to_ascii_lowercase();
                        if lower != value {
                            new = Some(Some(format!("{}sameSite = {lower}", leading(line))));
                        }
                    }
                    ("session", "httpOnly") => {
                        if value == "true" {
                            new = Some(None);
                        } else {
                            out.todos.push(todo(at, CONFIG, "`httpOnly` was removed: the session cookie is always HttpOnly; delete the line"));
                        }
                    }
                    ("session", "path") => {
                        if value == "\"/\"" {
                            new = Some(None);
                        } else {
                            out.todos.push(todo(at, CONFIG, "`path` was removed: the session cookie's path is always /; delete the line"));
                        }
                    }
                    ("session", "domain") if value == "null" || value == "none" => {
                        new = Some(None);
                    }
                    ("jwt", "enabled") => {
                        if value == "true" {
                            new = Some(None);
                        } else {
                            out.todos.push(todo(at, CONFIG, "`jwt: enabled = false` was removed: JWT is on when the jwt: section is present; delete the whole jwt: section"));
                        }
                    }
                    _ => {}
                }
                if let Some(replacement) = new {
                    out.changes.push(Change {
                        line: at,
                        rule: CONFIG,
                        before: trimmed.to_string(),
                        after: replacement
                            .as_deref()
                            .map(str::trim)
                            .unwrap_or("")
                            .to_string(),
                    });
                    if let Some(text) = replacement {
                        kept.push(text);
                        origin.push(at);
                    }
                    continue;
                }
            }
        }
        let mut new = line.clone();
        if wants(CALLS) && !trimmed.starts_with("//") {
            new = calls(&new, at, &mut out.todos);
        }
        if new != *line {
            out.changes.push(Change {
                line: at,
                rule: CALLS,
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

/// Whether the call at `start..=end` is the whole statement of its line.
fn is_statement(line: &str, start: usize, end: usize) -> bool {
    line[..start].trim().is_empty() && line[end + 1..].trim().is_empty()
}

/// The call rewrites that keep the program's meaning; the others are
/// to-dos naming the new form.
fn calls(line: &str, at: usize, todos: &mut Vec<Todo>) -> String {
    let mut text = line.to_string();
    for (old, new) in [
        ("crypto.hashPassword", "auth.hashPassword"),
        ("crypto.verifyPassword", "auth.verifyPassword"),
    ] {
        text = rename_calls(&text, old, |args| Some(call_text(new, args)));
    }
    // A no-argument call with the request added.
    text = rename_calls(&text, "auth.csrf.generate", |args| {
        args.is_empty().then(|| "auth.csrf.rotate(req)".to_string())
    });
    text = rename_calls(&text, "auth.csrf.validate", |args| {
        (args.len() == 1).then(|| format!("auth.csrf.validate(req, {})", args[0]))
    });
    // `require()` and `getId()` gave "" without a tenant: the same value.
    for old in ["auth.tenant.require", "auth.tenant.getId"] {
        text = rename_calls(&text, old, |args| {
            args.is_empty()
                .then(|| "(auth.tenant.getId(req) default \"\")".to_string())
        });
    }
    text = rename_calls(&text, "auth.tenant.matches", |args| {
        (args.len() == 1).then(|| format!("auth.tenant.matches(req, {})", args[0]))
    });
    text = rename_calls(&text, "auth.isAuthenticated", |args| {
        args.is_empty()
            .then(|| "(auth.user(req) isnt none)".to_string())
    });
    // Ending the session as a statement: auth.logout(req).
    for old in ["auth.session.destroy", "auth.clearSession"] {
        let found = find_calls(&text, old);
        for call in found.into_iter().rev() {
            if call.args.is_empty() && is_statement(&text, call.start, call.end) {
                text = format!("{}auth.logout(req)", &text[..call.start]);
            } else {
                todos.push(todo(
                    at,
                    CALLS,
                    &format!("`{old}()` was removed: write the statement auth.logout(req) (it returns nothing)"),
                ));
            }
        }
    }
    let removed: &[(&str, &str)] = &[
        ("auth.session.create", "sign in with auth.login(req, userId, roles: [...], claims: {...}) — one call that also sets the cookie (the user id is text)"),
        ("auth.session.setCookie", "auth.login(req, ...) sets the cookie; delete the call and return the response"),
        ("auth.session.get", "auth.user(req) returns the Identity (or none)"),
        ("auth.setSession", "sign in with auth.login(req, userId, roles: [...], claims: {...})"),
        ("auth.getCurrentUser", "auth.user(req) returns the Identity (or none); read its fields instead of JSON text"),
        ("auth.userId", "auth.require(req).userId is the user id as text (auth.require raises when nobody is signed in)"),
        ("auth.userRole", "auth.require(req).roles is the list of the user's roles"),
        ("auth.hasRole", "auth.require(req).roles.contains(role) (auth.require raises when nobody is signed in)"),
        ("auth.jwt.sign", "auth.jwt.issue(userId, roles: [...], claims: {...}) returns a TokenPair and sets the refresh cookie"),
        ("auth.jwt.signRefresh", "auth.jwt.issue(...) sets the refresh token in the frame.refresh cookie"),
        ("jwt.sign", "auth.jwt.issue(userId, roles: [...], claims: {...})"),
        ("jwt.verify", "auth.jwt.verify(token)"),
        ("jwt.decode", "auth.jwt.verify(token) (a token is read only after it is verified)"),
        ("session.get", "auth.user(req)"),
        ("session.delete", "auth.logout(req)"),
        ("session.exists", "auth.user(req) isnt none"),
    ];
    // Calls whose old shape differs from the new one only in the request
    // argument: the old shape is a to-do (its result or failure changed).
    let old_shaped: &[(&str, &str)] = &[
        ("auth.can", "auth.can(req, permission) raises when nobody is signed in; for an Identity, auth.hasPermission(identity, permission)"),
        ("auth.jwt.refresh", "auth.jwt.refresh(req) reads the refresh cookie itself, returns a TokenPair and raises when the token is not valid"),
    ];
    for (name, advice) in old_shaped {
        let old = find_calls(&text, name)
            .iter()
            .any(|call| call.args.first().map(String::as_str) != Some("req"));
        if old {
            todos.push(todo(at, CALLS, &format!("`{name}(...)` changed: {advice}")));
        }
    }
    for (name, advice) in removed {
        if !find_calls(&text, name).is_empty() {
            todos.push(todo(at, CALLS, &format!("`{name}(...)` changed: {advice}")));
        }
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
    fn config_settings_take_the_new_forms() {
        let source = "libraries: server, auth\n\nauth:\n\tsession:\n\t\tcookie = \"sid\"\n\t\tsameSite = \"Strict\"\n\t\thttpOnly = true\n\t\tpath = \"/\"\n\t\tdomain? = null\n\tjwt:\n\t\tenabled = true\n\t\tsecret = env.get(\"JWT_SECRET\")\n\tcsrf:\n\t\tenabled = true\n\ttenant:\n\t\tfield = \"tenantId\"\n\troles:\n\t\tadmin: [\"*\"]\n";
        let out = run(source);
        assert_eq!(
            out.source,
            "libraries: server, auth\n\nauth:\n\tsession:\n\t\tcookie = \"sid\"\n\t\tsameSite = \"strict\"\n\tjwt:\n\t\tsecret = env.get(\"JWT_SECRET\")\n\troles:\n\t\tadmin: [\"*\"]\n"
        );
        assert!(
            out.todos.is_empty(),
            "{:?}",
            out.todos.iter().map(|t| &t.message).collect::<Vec<_>>()
        );
        // Every kept line keeps its original line number.
        assert_eq!(out.origin, vec![1, 2, 3, 4, 5, 6, 10, 12, 17, 18, 19]);
    }

    #[test]
    fn settings_that_say_something_else_are_todos() {
        let source = "libraries: auth\n\nauth:\n\tsession:\n\t\tpath = \"/app\"\n\tjwt:\n\t\tenabled = false\n\tcsrf:\n\t\tenabled = false\n\ttenant:\n\t\tfield = \"orgId\"\n";
        let out = run(source);
        let lines: Vec<usize> = out.todos.iter().map(|t| t.line).collect();
        assert_eq!(lines, vec![5, 7, 8, 10]);
        assert_eq!(out.source, source);
    }

    #[test]
    fn calls_with_the_same_meaning_are_rewritten() {
        let source = "libraries: server, auth\n\nendpoints:\n\tPOST \"/x\":\n\t\tstring h = crypto.hashPassword(p)\n\t\tboolean ok = crypto.verifyPassword(p, h)\n\t\tstring t = auth.csrf.generate()\n\t\tboolean v = auth.csrf.validate(t)\n\t\tstring tid = auth.tenant.require()\n\t\tboolean m = auth.tenant.matches(\"t1\")\n\t\tboolean s = auth.isAuthenticated()\n\t\tauth.session.destroy()\n\t\treturn server.json({ok: true})\n";
        let out = run(source);
        let expected = "libraries: server, auth\n\nendpoints:\n\tPOST \"/x\":\n\t\tstring h = auth.hashPassword(p)\n\t\tboolean ok = auth.verifyPassword(p, h)\n\t\tstring t = auth.csrf.rotate(req)\n\t\tboolean v = auth.csrf.validate(req, t)\n\t\tstring tid = (auth.tenant.getId(req) default \"\")\n\t\tboolean m = auth.tenant.matches(req, \"t1\")\n\t\tboolean s = (auth.user(req) isnt none)\n\t\tauth.logout(req)\n\t\treturn server.json({ok: true})\n";
        assert_eq!(out.source, expected);
        assert!(out.todos.is_empty());
        assert_eq!(out.changes.len(), 8);
    }

    #[test]
    fn calls_whose_meaning_changed_are_todos() {
        let source = "libraries: server, auth\n\nendpoints:\n\tPOST \"/x\":\n\t\tstring sid = auth.session.create(7, \"{}\")\n\t\tboolean done = auth.session.destroy()\n\t\tinteger id = auth.userId()\n\t\treturn server.json({ok: auth.hasRole(\"x\")})\n\nlogin:\n\tpassword = \"\"\n";
        let out = run(source);
        let lines: Vec<usize> = out.todos.iter().map(|t| t.line).collect();
        assert_eq!(lines, vec![5, 6, 7, 8, 10]);
        assert_eq!(out.source, source);
    }

    #[test]
    fn files_without_the_auth_library_only_get_todos() {
        let source = "start:\n\tstring h = crypto.hashPassword(\"x\")\n";
        let out = rewrite(source, "main.cln", None);
        assert_eq!(out.source, source);
        assert_eq!(out.todos.len(), 1);
        assert!(out.todos[0].message.contains("add `auth` to `libraries:`"));
    }
}
