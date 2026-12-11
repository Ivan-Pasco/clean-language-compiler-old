//! JSON conformance for the compiler's own JSON host (`json_bridge`), the one
//! `wasmtime_runner` and the test suite run on (decisions STD-50..STD-53).
//!
//! * `y_*` files must parse, `n_*` files must fail with a code in RUN006..RUN010.
//! * `i_*` files must match the decision recorded in
//!   `tests/cln/stdlib/json/implementation-defined.md` — outcome and code.
//!   A file the decisions do not cover fails, so an `i_` change is always a
//!   recorded decision.
//! * Every `y_*` value survives text -> value -> text -> value unchanged.

use clean_language_compiler::runtime::json_bridge::{
    parse_json_text, JSON_INVALID_NUMBER, JSON_INVALID_STRING, JSON_INVALID_STRUCTURE,
    JSON_MAX_DEPTH, JSON_PARSE_ERROR, JSON_TOO_DEEP,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

fn corpus() -> Vec<(String, Vec<u8>)> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/conformance/json/JSONTestSuite/test_parsing");
    let mut files: Vec<_> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("JSONTestSuite corpus missing at {}: {e}", dir.display()))
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().map_or(false, |x| x == "json"))
        .collect();
    files.sort();
    assert!(files.len() > 300, "JSONTestSuite corpus is incomplete");
    files
        .into_iter()
        .map(|p| {
            (
                p.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read(&p).unwrap(),
            )
        })
        .collect()
}

fn code_name(code: i32) -> String {
    format!("RUN{:03}", code)
}

/// `file -> (accept, code)` from the decisions table.
fn decisions() -> BTreeMap<String, (bool, String)> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/cln/stdlib/json/implementation-defined.md");
    let text = fs::read_to_string(&path).expect("implementation-defined.md");
    let mut out = BTreeMap::new();
    for line in text.lines() {
        let cells: Vec<&str> = line.split('|').map(str::trim).collect();
        if cells.len() < 5 || !cells[1].starts_with("i_") {
            continue;
        }
        let accept = match cells[2] {
            "accept" => true,
            "reject" => false,
            other => panic!(
                "{}: outcome must be accept or reject, not {other}",
                cells[1]
            ),
        };
        assert!(
            !cells[4].is_empty(),
            "{}: the decision needs a reason",
            cells[1]
        );
        out.insert(cells[1].to_string(), (accept, cells[3].to_string()));
    }
    out
}

#[test]
fn y_files_parse_and_n_files_fail_with_a_code() {
    let mut wrong = Vec::new();
    for (name, bytes) in corpus() {
        let result = parse_json_text(&bytes);
        if name.starts_with("y_") {
            if let Err(code) = &result {
                wrong.push(format!("{name}: rejected with {}", code_name(*code)));
            }
        }
        if name.starts_with("n_") {
            match result {
                Ok(_) => wrong.push(format!("{name}: accepted")),
                Err(code) if !(JSON_PARSE_ERROR..=JSON_TOO_DEEP).contains(&code) => {
                    wrong.push(format!("{name}: code {code} outside RUN006..RUN010"))
                }
                Err(_) => {}
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "JSON conformance failures:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn i_files_match_the_recorded_decisions() {
    let decided = decisions();
    let mut wrong = Vec::new();
    let mut seen = 0;
    for (name, bytes) in corpus() {
        if !name.starts_with("i_") {
            continue;
        }
        seen += 1;
        let Some((accept, code)) = decided.get(&name) else {
            wrong.push(format!("{name}: no decision in implementation-defined.md"));
            continue;
        };
        match (parse_json_text(&bytes), accept) {
            (Ok(_), true) => {}
            (Err(c), false) if code_name(c) == *code => {}
            (Ok(_), false) => wrong.push(format!("{name}: accepted, decision is reject {code}")),
            (Err(c), true) => wrong.push(format!(
                "{name}: rejected with {}, decision is accept",
                code_name(c)
            )),
            (Err(c), false) => wrong.push(format!(
                "{name}: rejected with {}, decision is {code}",
                code_name(c)
            )),
        }
    }
    assert_eq!(
        seen,
        decided.len(),
        "the decisions list files the corpus does not have"
    );
    assert_eq!(
        seen, 35,
        "JSONTestSuite has 35 i_ files at the pinned commit"
    );
    assert!(
        wrong.is_empty(),
        "implementation-defined drift:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn every_accepted_value_round_trips() {
    let mut wrong = Vec::new();
    for (name, bytes) in corpus() {
        let Ok(first) = parse_json_text(&bytes) else {
            continue;
        };
        let text = serde_json::to_string(&first).unwrap();
        match parse_json_text(text.as_bytes()) {
            Ok(second) if second == first => {}
            Ok(_) => wrong.push(format!("{name}: value changed after a round trip ({text})")),
            Err(c) => wrong.push(format!("{name}: re-parse failed with {}", code_name(c))),
        }
    }
    assert!(
        wrong.is_empty(),
        "round-trip failures:\n{}",
        wrong.join("\n")
    );
}

#[test]
fn numbers_round_trip_exactly() {
    for n in [
        0.1f64,
        1.0 / 3.0,
        1e-300,
        5e-324,
        1.7976931348623157e308,
        -2.5e-8,
        123456.789,
    ] {
        let text = serde_json::to_string(&n).unwrap();
        let back = parse_json_text(text.as_bytes()).unwrap();
        assert_eq!(back.as_f64(), Some(n), "{n} -> {text}");
    }
}

#[test]
fn depth_limit_is_one_thousand() {
    let nest = |d: usize| format!("{}{}", "[".repeat(d), "]".repeat(d));
    assert!(parse_json_text(nest(JSON_MAX_DEPTH).as_bytes()).is_ok());
    assert_eq!(
        parse_json_text(nest(JSON_MAX_DEPTH + 1).as_bytes()).unwrap_err(),
        JSON_TOO_DEEP
    );
    let objects = format!("{}1{}", "{\"a\":".repeat(1000), "}".repeat(1000));
    assert!(parse_json_text(objects.as_bytes()).is_ok());
    let deeper = format!("{}1{}", "{\"a\":".repeat(1001), "}".repeat(1001));
    assert_eq!(
        parse_json_text(deeper.as_bytes()).unwrap_err(),
        JSON_TOO_DEEP
    );
    // Brackets inside strings are not nesting.
    let in_string = format!("[\"{}\"]", "[".repeat(5000));
    assert!(parse_json_text(in_string.as_bytes()).is_ok());
}

#[test]
fn each_failure_has_its_code() {
    let cases: [(&str, i32); 8] = [
        ("tru", JSON_PARSE_ERROR),
        ("", JSON_PARSE_ERROR),
        ("[01]", JSON_INVALID_NUMBER),
        ("[1e]", JSON_INVALID_NUMBER),
        ("[\"a\\x\"]", JSON_INVALID_STRING),
        ("[\"\u{1}\"]", JSON_INVALID_STRING),
        ("[1,]", JSON_INVALID_STRUCTURE),
        ("{\"a\" 1}", JSON_INVALID_STRUCTURE),
    ];
    for (text, code) in cases {
        assert_eq!(
            parse_json_text(text.as_bytes()).unwrap_err(),
            code,
            "{text:?}"
        );
    }
}

/// A small deterministic generator (xorshift) so the random round trip is
/// the same on every run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn random_value(rng: &mut Rng, depth: usize) -> serde_json::Value {
    use serde_json::Value;
    let pick = if depth > 6 {
        rng.below(5)
    } else {
        rng.below(7)
    };
    match pick {
        0 => Value::Null,
        1 => Value::Bool(rng.below(2) == 0),
        2 => Value::from(rng.next() as i64 >> rng.below(63)),
        3 => {
            let f = f64::from_bits(rng.next());
            if f.is_finite() {
                Value::from(f)
            } else {
                Value::from(rng.below(1000) as f64 / 7.0)
            }
        }
        4 => {
            let len = rng.below(12);
            let s: String = (0..len)
                .map(|_| {
                    let pool = [
                        'a', 'Z', '0', ' ', '"', '\\', '/', '\n', '\t', '\u{1}', 'é', '€', '😀',
                        '\u{7f}',
                    ];
                    pool[rng.below(pool.len() as u64) as usize]
                })
                .collect();
            Value::String(s)
        }
        5 => Value::Array(
            (0..rng.below(5))
                .map(|_| random_value(rng, depth + 1))
                .collect(),
        ),
        _ => {
            let mut map = serde_json::Map::new();
            for i in 0..rng.below(5) {
                map.insert(
                    format!("k{}{}", i, rng.below(3)),
                    random_value(rng, depth + 1),
                );
            }
            Value::Object(map)
        }
    }
}

#[test]
fn random_values_round_trip() {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    for i in 0..2000 {
        let value = random_value(&mut rng, 0);
        for text in [
            serde_json::to_string(&value).unwrap(),
            serde_json::to_string_pretty(&value).unwrap(),
        ] {
            let back = parse_json_text(text.as_bytes())
                .unwrap_or_else(|c| panic!("case {i}: {text} failed with {}", code_name(c)));
            assert_eq!(back, value, "case {i}: {text}");
        }
    }
}
