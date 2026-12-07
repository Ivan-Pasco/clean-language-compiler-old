//! Bridges that carry a Clean `integer` pass it as i64 (decision 02 2.9).
//!
//! - `input.range(prompt, min, max)`: `input_range(prompt_ptr, prompt_len,
//!   min: i64, max: i64) -> i64`.
//! - `crypto.randomHex(n)` / `crypto.randomBytes(n)` and the bridge names
//!   `_crypto_random_hex(n)` / `_crypto_random_bytes(n)`: `(n: i64) -> i32`
//!   (string pointer). The framework once saw an i32/i64 mismatch here; the
//!   module must validate with every call form.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use wasmparser::{Parser, Payload, TypeRef, ValType};

fn compile(dir: &Path, name: &str, source: &str) -> Vec<u8> {
    let file = dir.join(format!("{name}.cln"));
    let wasm = dir.join(format!("{name}.wasm"));
    std::fs::write(&file, source).expect("write source");
    let out = Command::new(env!("CARGO_BIN_EXE_cln"))
        .arg("compile")
        .arg(&file)
        .arg("-o")
        .arg(&wasm)
        .env("CLEAN_PLUGIN_REGISTRY_VALIDATION", "off")
        .output()
        .expect("run cln");
    assert!(
        out.status.success(),
        "{name} must compile to valid WebAssembly:\n{source}\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    std::fs::read(&wasm).expect("read wasm")
}

/// The (params, results) of every imported function, by field name.
fn import_signatures(wasm: &[u8]) -> HashMap<String, (Vec<ValType>, Vec<ValType>)> {
    wasmparser::validate(wasm).expect("the module validates");
    let mut types = Vec::new();
    let mut imports = HashMap::new();
    for payload in Parser::new(0).parse_all(wasm) {
        match payload.expect("valid payload") {
            Payload::TypeSection(reader) => {
                for group in reader {
                    for sub in group.expect("type").into_types() {
                        let func = sub.unwrap_func().clone();
                        types.push((func.params().to_vec(), func.results().to_vec()));
                    }
                }
            }
            Payload::ImportSection(reader) => {
                for import in reader {
                    let import = import.expect("import");
                    if let TypeRef::Func(index) = import.ty {
                        imports.insert(import.name.to_string(), types[index as usize].clone());
                    }
                }
            }
            _ => {}
        }
    }
    imports
}

#[test]
fn input_range_takes_and_returns_integers() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wasm = compile(
        dir.path(),
        "input_range",
        "start:\n\tinteger low = 1\n\tinteger x = input.range(\"pick\", low, 3000000000)\n\tprint(x)\n",
    );
    let imports = import_signatures(&wasm);
    assert_eq!(
        imports.get("input_range"),
        Some(&(
            vec![ValType::I32, ValType::I32, ValType::I64, ValType::I64],
            vec![ValType::I64]
        ))
    );
}

// Updated: convergence decision 03-stdlib-state-async-testing TST-07 (the
// endpoint-test form was removed: it was parsed but never ran). The program
// that lowered to `_test_response_status` is now rejected.
#[test]
fn endpoint_test_form_is_rejected() {
    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("endpoint_status.cln");
    std::fs::write(
        &file,
        "start:\n\tprint(\"x\")\n\ntests:\n\ttest \"health\"\n\t\tGET \"/api/health\"\n\t\tstatus = 200\n",
    )
    .expect("write source");
    let out = Command::new(env!("CARGO_BIN_EXE_cln"))
        .arg("compile")
        .arg(&file)
        .arg("-o")
        .arg(dir.path().join("endpoint_status.wasm"))
        .output()
        .expect("run cln");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out.status.success(), "the endpoint test must be rejected");
    assert!(text.contains("Endpoint tests were removed"), "{text}");
}

#[test]
fn crypto_random_takes_an_integer_count() {
    let dir = tempfile::tempdir().expect("tempdir");
    let wasm = compile(
        dir.path(),
        "crypto_random",
        "start:\n\
         \tstring a = crypto.randomHex(16)\n\
         \tinteger n = 8\n\
         \tstring b = crypto.randomBytes(n)\n\
         \tstring c = _crypto_random_hex(16)\n\
         \tstring d = _crypto_random_bytes(n + 1)\n\
         \tprint(a.length() + b.length() + c.length() + d.length())\n",
    );
    let imports = import_signatures(&wasm);
    for name in ["_crypto_random_hex", "_crypto_random_bytes"] {
        assert_eq!(
            imports.get(name),
            Some(&(vec![ValType::I64], vec![ValType::I32])),
            "{name}"
        );
    }
}

/// The i64 results of `input.integer` and `input.range` reach the program
/// whole: no call to them is followed by a saturating narrowing to 32 bits
/// (both were typed as the 32-bit integer form until 0.33.206, so 3000000002
/// read back as 2147483647).
#[test]
fn input_integer_and_range_results_are_not_narrowed() {
    use wasmparser::Operator;
    let dir = tempfile::tempdir().expect("tempdir");
    let wasm = compile(
        dir.path(),
        "input_results",
        "start:\n\tinteger a = input.integer(\"a\")\n\tinteger b = input.range(\"b\", 1, 3000000005)\n\tprint(a + b)\n",
    );
    let mut imports = Vec::new();
    let mut narrowed = Vec::new();
    for payload in Parser::new(0).parse_all(&wasm) {
        match payload.expect("payload") {
            Payload::ImportSection(reader) => {
                for import in reader {
                    let import = import.expect("import");
                    if let TypeRef::Func(_) = import.ty {
                        imports.push(import.name.to_string());
                    }
                }
            }
            Payload::CodeSectionEntry(body) => {
                let ops: Vec<Operator> = body
                    .get_operators_reader()
                    .expect("operators")
                    .into_iter()
                    .map(|op| op.expect("operator"))
                    .collect();
                for window in ops.windows(3) {
                    if let Operator::Call { function_index } = window[0] {
                        let name = imports.get(function_index as usize).cloned();
                        if matches!(name.as_deref(), Some("input_integer" | "input_range"))
                            && matches!(window[2], Operator::I64Const { value: 2147483647 })
                        {
                            narrowed.push(name.unwrap());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    assert!(imports.iter().any(|n| n == "input_integer"));
    assert!(
        narrowed.is_empty(),
        "results narrowed to 32 bits: {narrowed:?}"
    );
}
