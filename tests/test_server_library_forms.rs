//! The server library's forms (Phase 5 slice 5.1; decisions 4.1, SRV-04 to
//! SRV-22, SRV-46 in foundation/convergence/decisions/04-libraries.md).
//!
//! - A plugin language name declared `field = "value"` is read without
//!   brackets (`req.method`), one declared `field = "keyed"` with the key
//!   after it (`req.params.id`, `req.query.q`); a method can follow
//!   (`req.params.id.toInteger()`, `"{req.method}"`).
//! - Calling a field with brackets (`req.body()`) or a name the plugin
//!   removed (`httpError(...)`, `req.cookie(...)`) is FUNC001 naming the new
//!   form; bare `json(...)` / `html(...)` with the server library are not
//!   responses.
//! - `server.json(data, status)` encodes `data` (plugin.toml `json_args`) and
//!   a left-out status takes its default.
//! - A void plugin helper reached through its language name
//!   (`res.download(name)`) is a statement, with nothing to drop.
//! - Every module exports `__raised_error`, which an unhandled `error(...)`
//!   sets to `(message << 1) | 1` before it traps, so a host tells a raised
//!   error from a trap.
//!
//! The plugin-backed tests need the frame.server built for this slice in
//! ~/.cleen/plugins and skip otherwise.

use std::path::PathBuf;

/// frame.server with the slice 5.1 surface is installed.
fn server_library_installed() -> bool {
    let home = std::env::var("HOME").unwrap_or_default();
    let dir = PathBuf::from(&home).join(".cleen/plugins/frame.server");
    let toml = std::fs::read_to_string(dir.join("plugin.toml")).unwrap_or_default();
    dir.join("plugin.wasm").exists() && toml.contains("name = \"server.json\"")
}

fn compile(source: &str) -> Result<Vec<u8>, String> {
    let tmp = tempfile::TempDir::new().map_err(|e| e.to_string())?;
    let src = tmp.path().join("main.cln");
    std::fs::write(&src, source).map_err(|e| e.to_string())?;
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_cln"))
        .args([
            "compile",
            src.to_str().unwrap(),
            "-o",
            tmp.path().join("out.wasm").to_str().unwrap(),
        ])
        .output()
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    std::fs::read(tmp.path().join("out.wasm")).map_err(|e| e.to_string())
}

fn compile_error(source: &str) -> String {
    match compile(source) {
        Ok(_) => panic!("expected a compile error for:\n{source}"),
        Err(e) => e,
    }
}

fn handler(body: &str) -> String {
    format!("libraries: server\n\nendpoints:\n\tGET \"/u/:id\" :\n{body}")
}

#[test]
fn request_data_are_fields_of_req() {
    if !server_library_installed() {
        eprintln!("Skipping: frame.server (slice 5.1) not installed");
        return;
    }
    let source = handler(
        "\t\tinteger id = req.params.id.toInteger() onError 0\n\
         \t\tstring? q = req.query.q\n\
         \t\tstring shown = q default \"\"\n\
         \t\tpairs<string, string> h = req.headers\n\
         \t\tpairs<string, string> c = req.cookies\n\
         \t\tpairs<string, string> f = req.form\n\
         \t\tstring line = \"{req.method} {req.path} {req.ip}\"\n\
         \t\treturn server.json({ id: id, q: shown, h: h.length(), c: c.length(), f: f.length(), line: line, body: req.body })\n",
    );
    compile(&source).expect("the request fields compile");
}

#[test]
fn a_field_called_with_brackets_names_the_field_form() {
    if !server_library_installed() {
        eprintln!("Skipping: frame.server (slice 5.1) not installed");
        return;
    }
    let err = compile_error(&handler(
        "\t\tstring b = req.body()\n\t\treturn server.json(b)\n",
    ));
    assert!(err.contains("`req.body` is read like a field"), "{err}");
    let err = compile_error(&handler(
        "\t\tstring q = req.query(\"q\")\n\t\treturn server.json(q)\n",
    ));
    assert!(err.contains("write `req.query.<name>`"), "{err}");
}

#[test]
fn removed_server_names_name_the_new_form() {
    if !server_library_installed() {
        eprintln!("Skipping: frame.server (slice 5.1) not installed");
        return;
    }
    for (body, wanted) in [
        (
            "\t\treturn httpError(400, \"x\")\n",
            "write server.error(status, message)",
        ),
        (
            "\t\treturn jsonResponse(\"x\")\n",
            "write server.json(data)",
        ),
        (
            "\t\tstring c = req.cookie(\"a\")\n\t\treturn server.json(c)\n",
            "`req.cookie` was removed",
        ),
        (
            "\t\treturn json({ a: 1 })\n",
            "answer with `server.json(...)`",
        ),
        (
            "\t\treturn html(\"<p>x</p>\")\n",
            "answer with `server.html(...)`",
        ),
    ] {
        let err = compile_error(&handler(body));
        assert!(err.contains(wanted), "{body}: {err}");
    }
}

#[test]
fn server_json_encodes_its_data_and_defaults_the_status() {
    if !server_library_installed() {
        eprintln!("Skipping: frame.server (slice 5.1) not installed");
        return;
    }
    let source = "libraries: server\n\nclass User\n\tpublic:\n\t\tstring name\n\nendpoints:\n\tGET \"/a\" :\n\t\treturn server.json({ ok: true })\n\n\tPOST \"/b\" :\n\t\tUser u = req.json(User)\n\t\treturn server.json(u, 201)\n";
    let wasm = compile(source).expect("server.json with data and a status compiles");
    let text = String::from_utf8_lossy(&wasm);
    assert!(
        text.contains("__server_json"),
        "server.json reaches its helper"
    );
}

#[test]
fn a_void_helper_is_a_statement() {
    if !server_library_installed() {
        eprintln!("Skipping: frame.server (slice 5.1) not installed");
        return;
    }
    let source = handler(
        "\t\tres.download(\"orders.csv\")\n\t\tres.header(\"X-Trace\", \"1\")\n\t\treturn res.text(\"id\\n1\\n\", \"text/csv\")\n",
    );
    compile(&source).expect("res.download / res.header as statements give a valid module");
}

#[test]
fn every_module_exports_the_raised_error_state() {
    let wasm = compile("start:\n\tprint(\"ok\")\n").expect("compiles");
    let mut found = false;
    for payload in wasmparser::Parser::new(0).parse_all(&wasm) {
        if let Ok(wasmparser::Payload::ExportSection(reader)) = payload {
            for export in reader {
                let export = export.unwrap();
                if export.name == "__raised_error" {
                    assert_eq!(export.kind, wasmparser::ExternalKind::Global);
                    found = true;
                }
            }
        }
    }
    assert!(found, "__raised_error is exported");
}
