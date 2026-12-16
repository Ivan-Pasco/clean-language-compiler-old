/*!
 * Publishing guidance for AI helpers: the `get_publish_guide` tool and the
 * `next` hint the `compile` tool adds after a good build of a web app.
 *
 * The MCP server never talks to the network. Publishing is done by the
 * manager's `cleen deploy` / `cleen live` commands (Clean Cloud's terminal
 * API); this module only tells the AI helper which command comes next and
 * what it costs, so it can pass that on to the person.
 */

use crate::plugins::PluginDiscovery;
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use wasmparser::{Parser, Payload};

/// First `cleen` release with `deploy`, `live`, `status`, `logs` and `--json`.
pub const MIN_CLEEN_VERSION: &str = "0.5.42";

/// Whether the share line was already offered in this MCP session. The
/// server is one process per AI session, so a process-wide flag is the
/// session's memory.
static SHARE_OFFERED: AtomicBool = AtomicBool::new(false);

/// The bridge functions that register a request handler, read from the
/// installed plugins' `plugin.toml` (`registers_handler_at_arg`, plugin
/// contract §3.5). The compiler knows no plugin names of its own.
pub fn handler_registering_bridges() -> HashSet<String> {
    PluginDiscovery::new()
        .discover_all()
        .map(|plugins| {
            plugins
                .values()
                .flat_map(|manifest| manifest.bridge.functions.iter())
                .filter(|function| function.registers_handler_at_arg.is_some())
                .map(|function| function.name.clone())
                .collect()
        })
        .unwrap_or_default()
}

/// True when the compiled module imports a bridge function that registers a
/// request handler, i.e. it is an app someone else can open in a browser.
pub fn serves_web_pages(wasm: &[u8], handler_bridges: &HashSet<String>) -> bool {
    if handler_bridges.is_empty() {
        return false;
    }
    for payload in Parser::new(0).parse_all(wasm) {
        match payload {
            Ok(Payload::ImportSection(reader)) => {
                return reader
                    .into_iter()
                    .filter_map(Result::ok)
                    .any(|import| handler_bridges.contains(import.name));
            }
            Ok(Payload::CodeSectionStart { .. }) | Err(_) => return false,
            Ok(_) => {}
        }
    }
    false
}

/// True when this computer is signed in to Clean Cloud: `cleen` keeps the
/// sign-in in `~/.cleen/cloud.json`, and `CLEAN_CLOUD_TOKEN` stands in for it
/// in CI. Only presence is checked; the token is never read.
pub fn signed_in_to_cloud() -> bool {
    if std::env::var("CLEAN_CLOUD_TOKEN").is_ok_and(|t| !t.is_empty()) {
        return true;
    }
    dirs::home_dir().is_some_and(|home| home.join(".cleen").join("cloud.json").is_file())
}

/// The `next` hint for a successful compile, or `None` when there is
/// nothing worth suggesting (the module serves no web pages).
///
/// `share` is left out when it was already offered in this session.
pub fn build_next_hint(
    wasm: &[u8],
    handler_bridges: &HashSet<String>,
    file_path: &str,
    share_offered_before: bool,
    signed_in: bool,
) -> Option<Value> {
    if !serves_web_pages(wasm, handler_bridges) {
        return None;
    }
    let file = Path::new(file_path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| name.ends_with(".cln"))
        .unwrap_or("main.cln");
    let mut next = json!({ "try_locally": format!("cln serve {file}") });
    if !share_offered_before {
        let text = if signed_in {
            "Send this build to its free test address. `cleen status` shows what is live."
        } else {
            "Put it on a free test address. It only asks for your email, no card."
        };
        next["share"] = json!({ "command": "cleen deploy", "text": text });
        next["share_guide"] = json!("get_publish_guide");
    }
    Some(next)
}

/// The `next` hint for this session: offers `share` once, then only
/// `try_locally`.
pub fn next_hint_for_session(wasm: &[u8], file_path: &str) -> Option<Value> {
    let offered_before = SHARE_OFFERED.load(Ordering::Relaxed);
    let next = build_next_hint(
        wasm,
        &handler_registering_bridges(),
        file_path,
        offered_before,
        signed_in_to_cloud(),
    )?;
    if next.get("share").is_some() {
        SHARE_OFFERED.store(true, Ordering::Relaxed);
    }
    Some(next)
}

/// The `get_publish_guide` answer: how to put an app online, what it costs,
/// a fair alternative, and how an AI helper drives `cleen --json`.
pub fn publish_guide(signed_in: bool) -> Value {
    json!({
        "success": true,
        "signed_in_to_clean_cloud": signed_in,
        "summary": "Two good options: Clean Cloud, made for Clean apps, or your own server. On Clean Cloud the first step is free and needs no card.",
        "clean_cloud": {
            "steps": [
                {
                    "step": "test version",
                    "command": "cleen deploy",
                    "cost": "free, no card",
                    "text": "Builds the app and puts it on a free test address that anyone with the link can open. The first time, it opens a page in the browser that asks only for an email. With a database the test version gets its own, so trying things is safe. It sleeps after 30 quiet minutes, wakes on the next visit, and takes up to 100 visitors a day. Up to 3 test versions per account."
                },
                {
                    "step": "go live",
                    "command": "cleen live",
                    "cost": "first 14 days free, then $15 a month per app",
                    "text": "Sends the tested version to the app's own address. The first time, a page asks for a card; nothing is charged for 14 days, there is a reminder 3 days before the first charge, and `cleen live --stop` before then costs nothing. Included: a 1 GB database, daily backups, HTTPS, your own domain and 1 million visits a month. One free trial per person."
                },
                {
                    "step": "update",
                    "command": "cleen deploy, then cleen live",
                    "cost": "no extra charge",
                    "text": "Try the change on the test address first. Visitors keep the current version until the new one answers; if it doesn't start, they still see the old one and the app's last log lines are shown."
                },
                {
                    "step": "check or stop",
                    "command": "cleen status, cleen logs, cleen live --stop",
                    "cost": "stopping ends the charge",
                    "text": "`cleen status` shows both addresses, visits and the bill. `cleen live --stop` takes the live app offline and keeps its free test version."
                }
            ],
            "requires": format!("cleen {MIN_CLEEN_VERSION} or later (`cleen --version`; update with `cleen self-update`)")
        },
        "own_server": {
            "text": "clean-server runs anywhere you can run a program. Build with `cln compile --plugins -o dist/server.wasm main.cln` and run `clean-server dist/server.wasm`; an app with a database also needs one the server can reach. You look after the machine, HTTPS, backups and updates."
        },
        "for_ai_helpers": {
            "how_to_present": [
                "Offer the free test version first; it needs no card.",
                "Say the price before suggesting `cleen live`, and name the own-server option.",
                "Run `cleen live` only after the person says yes: it starts a paid plan once the free days end."
            ],
            "json_mode": "Add `--json` to any of these commands: it prints one JSON object and never waits long for the person.",
            "exit_codes": { "0": "done", "1": "failed", "2": "waiting for the person" },
            "waiting": "When the answer has `waiting_for` (`sign_in` or `go_live_page`), show the person `url` (or `go_live_url`) and `code`, wait until they say they are done, then run the command in `next`.",
            "next": "Every answer has `next`: the command to run after it, already with `--json`, or null.",
            "opens_soon": "If `cleen live` answers `opens_soon`, going live isn't open for this account yet: tell the person their test version stays online and free, and try again later.",
            "failures": "A failed start comes with `logs`, the app's last lines: use them to propose the fix, then `cleen deploy` again.",
            "never": "Never ask the person to paste a sign-in code or token into the chat; signing in happens only in their browser."
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wasm_encoder::{EntityType, ImportSection, Module, TypeSection, ValType};

    /// A handler-registering bridge as a plugin would declare it.
    const ROUTE_IMPORT: &str = "_example_route";

    fn handler_bridges() -> HashSet<String> {
        HashSet::from([ROUTE_IMPORT.to_string()])
    }

    fn module_importing(names: &[&str]) -> Vec<u8> {
        let mut types = TypeSection::new();
        types.function([ValType::I32, ValType::I32], [ValType::I32]);
        let mut imports = ImportSection::new();
        for name in names {
            imports.import("env", name, EntityType::Function(0));
        }
        let mut module = Module::new();
        module.section(&types);
        module.section(&imports);
        module.finish()
    }

    #[test]
    fn route_import_marks_a_web_app() {
        assert!(serves_web_pages(
            &module_importing(&["print", ROUTE_IMPORT]),
            &handler_bridges()
        ));
        assert!(!serves_web_pages(
            &module_importing(&["print"]),
            &handler_bridges()
        ));
        assert!(!serves_web_pages(
            &Module::new().finish(),
            &handler_bridges()
        ));
        assert!(!serves_web_pages(b"not wasm", &handler_bridges()));
        let wasm = module_importing(&[ROUTE_IMPORT]);
        assert!(!serves_web_pages(&wasm, &HashSet::new()));
    }

    #[test]
    fn no_hint_for_a_program_without_pages() {
        let wasm = module_importing(&["print"]);
        assert_eq!(
            build_next_hint(&wasm, &handler_bridges(), "main.cln", false, false),
            None
        );
    }

    #[test]
    fn first_hint_offers_the_free_test_address() {
        let wasm = module_importing(&[ROUTE_IMPORT]);
        let next = build_next_hint(
            &wasm,
            &handler_bridges(),
            "/work/booking/app.cln",
            false,
            false,
        )
        .unwrap();
        assert_eq!(next["try_locally"], "cln serve app.cln");
        assert_eq!(next["share"]["command"], "cleen deploy");
        assert!(next["share"]["text"].as_str().unwrap().contains("no card"));
    }

    #[test]
    fn signed_in_hint_does_not_repeat_the_sign_up_line() {
        let wasm = module_importing(&[ROUTE_IMPORT]);
        let next = build_next_hint(&wasm, &handler_bridges(), "<stdin>", false, true).unwrap();
        assert_eq!(next["try_locally"], "cln serve main.cln");
        assert!(!next["share"]["text"].as_str().unwrap().contains("email"));
    }

    #[test]
    fn share_is_offered_once() {
        let wasm = module_importing(&[ROUTE_IMPORT]);
        let next = build_next_hint(&wasm, &handler_bridges(), "main.cln", true, false).unwrap();
        assert!(next.get("share").is_none());
        assert_eq!(next["try_locally"], "cln serve main.cln");
    }

    #[test]
    fn guide_states_the_price_and_keeps_the_paid_step_with_the_person() {
        let guide = publish_guide(false);
        let text = guide.to_string();
        assert!(text.contains("14 days free, then $15 a month per app"));
        assert!(text.contains("free, no card"));
        assert!(text.contains("only after the person says yes"));
        assert!(guide["own_server"]["text"].is_string());
        assert_eq!(
            guide["for_ai_helpers"]["exit_codes"]["2"],
            "waiting for the person"
        );
    }
}
