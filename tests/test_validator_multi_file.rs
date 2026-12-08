//! A `validator` block across files (foundation/docs/libraries/validator.md
//! §3.3): `extends:` and `rules:` name a block of an imported file, and the
//! `Check` / `CheckInput` classes live in a file that declares no block.
//! The shared declarations (`ValidationResult`, `ValidationError`, `Check`,
//! `CheckInput`) are generated into each file that needs them and kept once.

use std::fs;
use std::process::Command;

const MAIN: &str = r#"import:
	app/rules
	app/report

start:
	report.show(Order.check({shipping: {street: "Main Street"}, email: "x"}))
"#;

const RULES: &str = r#"import:
	app/address

validator Base:
	field email:
		match: "email"

validator Order:
	extends: Base
	field shipping:
		type: pairs
		rules: Address
"#;

const ADDRESS: &str = r#"import:
	app/checks

validator Address:
	check: Whole
	field street:
		required: true
		custom: NoSpaces
	field city:
		required: true
"#;

const CHECKS: &str = r#"class NoSpaces can Check
	functions:
		public:
			boolean check(any value)
				string text = value.asString() onError ""
				return not text.contains(" ")

class Whole can CheckInput
	functions:
		public:
			list<ValidationError> checkInput(pairs<string, any> data)
				list<ValidationError> problems = [ValidationError("", "custom", "whole input checked")]
				return problems
"#;

const REPORT: &str = r#"functions:
	public:
		void show(ValidationResult result)
			print("ok: {result.ok}")
			iterate problem in result.errors
				print(problem.field + ": " + problem.message)
"#;

#[test]
fn validator_blocks_work_across_files() {
    let dir = tempfile::tempdir().unwrap();
    let app = dir.path().join("app");
    fs::create_dir_all(&app).unwrap();
    fs::write(dir.path().join("main.cln"), MAIN).unwrap();
    fs::write(app.join("rules.cln"), RULES).unwrap();
    fs::write(app.join("address.cln"), ADDRESS).unwrap();
    fs::write(app.join("checks.cln"), CHECKS).unwrap();
    fs::write(app.join("report.cln"), REPORT).unwrap();
    let wasm = dir.path().join("main.wasm");
    let compile = Command::new(env!("CARGO_BIN_EXE_cln"))
        .args(["compile", "main.cln", "-o"])
        .arg(&wasm)
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(
        compile.status.success(),
        "compile failed:\n{}{}",
        String::from_utf8_lossy(&compile.stdout),
        String::from_utf8_lossy(&compile.stderr)
    );
    let run = Command::new(env!("CARGO_BIN_EXE_wasmtime_runner"))
        .arg(&wasm)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&run.stdout);
    let start = stdout.find("--- Output ---\n").map(|i| i + 15).unwrap_or(0);
    let end = stdout.find("--- End Output ---").unwrap_or(stdout.len());
    assert_eq!(
        &stdout[start..end],
        "ok: false\nemail: email must be a valid email address\nshipping.street: shipping.street is not valid\nshipping.city: shipping.city is required\nshipping: whole input checked\n"
    );
}
