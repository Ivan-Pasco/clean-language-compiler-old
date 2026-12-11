//! Convergence Phase 3, step 2: what existing code means.
//!
//! - Program bugs stop the program; `onError` does not catch them
//!   (decision 02 2.1, gaps ERR-01, ERR-02, TYP-06, STD-12, STD-22): integer
//!   division and remainder by zero, a list index outside the list (RUN022),
//!   a text position outside the text for `charAt` / `charCodeAt` /
//!   `substring` (RUN022, no clamping), matrix sizes that do not fit
//!   (RUN023), a range step that is 0 at run time.
//! - Text counts Unicode code points (decision 02 2.13, gap CF-03).
//! - Strict `any` (gaps TYP-13, TYP-14, TYP-15): SEM023.
//! - A variable is set before it is read on every path (decision 01 1.5,
//!   gap STM-01): SCOPE006; a constant or a loop name is never assigned:
//!   SCOPE007 (gap CF-06).
//! - Loops (gaps CF-02, CF-05, CF-07, CF-08, CF-09) and precedence
//!   (decisions 01 1.1, 1.2).
//!
//! A stop is a WASM trap, which a `.cln` pin can show only once per
//! program, so each one is checked here in a program of its own.

use std::path::Path;
use std::process::{Command, Output};

/// Compile `source` with the `cln` binary; `Ok(wasm path)` or `Err(compiler
/// output)`.
fn compile(dir: &Path, name: &str, source: &str) -> Result<std::path::PathBuf, String> {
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
    if out.status.success() {
        Ok(wasm)
    } else {
        Err(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

fn run(wasm: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wasmtime_runner"))
        .arg(wasm)
        .output()
        .expect("run wasmtime_runner")
}

/// The program's output lines (between the runner's markers, or after the
/// start marker when the program stopped).
fn lines(out: &Output) -> Vec<String> {
    let stdout = String::from_utf8_lossy(&out.stdout);
    let body = match stdout.split_once("--- Output ---\n") {
        Some((_, rest)) => rest,
        None => "",
    };
    let body = body.split("--- End Output ---").next().unwrap_or("");
    body.lines().map(str::to_string).collect()
}

fn program(body: &str) -> String {
    format!("start:\n{body}")
}

/// `body` (lines of `start:`) prints "before", then stops with `message`:
/// the program fails, `message` is printed, and no line after it runs
/// (every program ends with `print("after")`, which must not appear).
fn assert_stops(name: &str, body: &str, message: &str) {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = program(&format!("\tprint(\"before\")\n{body}\tprint(\"after\")\n"));
    let wasm = compile(dir.path(), name, &source)
        .unwrap_or_else(|e| panic!("{name}: must compile:\n{source}\n{e}"));
    let out = run(&wasm);
    assert!(!out.status.success(), "{name}: the program must stop");
    let shown = lines(&out);
    assert_eq!(
        shown.first().map(String::as_str),
        Some("before"),
        "{name}: {shown:?}"
    );
    // Updated: convergence decision 01-core-syntax.md 1.10 — a trap with a
    // code prints it before the message (`error[RUN022]: index ...`); the
    // traps without a code print the message alone.
    assert!(
        shown
            .iter()
            .any(|l| l == message || (l.starts_with("error[RUN") && l.ends_with(message))),
        "{name}: expected the message {message:?}, got {shown:?}"
    );
    assert!(
        !shown.iter().any(|l| l == "after" || l == "caught"),
        "{name}: onError caught a trap or the program went on: {shown:?}"
    );
}

/// `body` prints exactly `expected`.
fn assert_prints(name: &str, source: &str, expected: &[&str]) {
    let dir = tempfile::tempdir().expect("tempdir");
    let wasm = compile(dir.path(), name, source)
        .unwrap_or_else(|e| panic!("{name}: must compile:\n{source}\n{e}"));
    let out = run(&wasm);
    assert!(
        out.status.success(),
        "{name}: must run: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(lines(&out), expected, "{name}");
}

/// `source` is rejected with `code` and a message containing `text`.
fn assert_rejected(name: &str, source: &str, code: &str, text: &str) {
    let dir = tempfile::tempdir().expect("tempdir");
    let err = match compile(dir.path(), name, source) {
        Ok(_) => panic!("{name}: must be rejected with {code}:\n{source}"),
        Err(e) => e,
    };
    assert!(
        err.contains(&format!("error[{code}]")),
        "{name}: expected {code}, got:\n{err}"
    );
    assert!(err.contains(text), "{name}: expected {text:?} in:\n{err}");
}

fn assert_compiles(name: &str, source: &str) {
    let dir = tempfile::tempdir().expect("tempdir");
    if let Err(e) = compile(dir.path(), name, source) {
        panic!("{name}: must compile:\n{source}\n{e}");
    }
}

// ---------------------------------------------------------------------------
// Traps
// ---------------------------------------------------------------------------

#[test]
fn integer_division_and_remainder_by_zero_stop_the_program() {
    for (name, body) in [
        ("div", "\tinteger z = 0\n\tinteger r = 10 / z onError -1\n\tprint(r)\n"),
        ("rem", "\tinteger z = 0\n\tinteger r = 10 % z onError -1\n\tprint(r)\n"),
        (
            "div64",
            "\tinteger:64 z = 0\n\tinteger:64 r = 10 / z onError -1\n\tprint(r)\n",
        ),
        (
            "div8",
            "\tinteger:8 a = 10\n\tinteger:8 z = 0\n\tinteger:8 r = a / z onError -1\n\tprint(r)\n",
        ),
        (
            "div32u",
            "\tinteger:32u a = 10\n\tinteger:32u z = 0\n\tinteger:32u r = a / z onError 1\n\tprint(r)\n",
        ),
        (
            "block",
            "\tinteger z = 0\n\tinteger r = 10 / z onError:\n\t\tprint(\"caught\")\n\t\treturn\n\tprint(r)\n",
        ),
        (
            "power",
            "\tinteger z = 0\n\tinteger m = -1\n\tinteger r = z ^ m onError -1\n\tprint(r)\n",
        ),
    ] {
        assert_stops(name, body, "division by zero");
    }
}

#[test]
fn division_by_zero_in_a_called_function_is_not_caught_by_the_caller() {
    let dir = tempfile::tempdir().expect("tempdir");
    let source = "start:
\tprint(\"before\")
\tinteger r = divide(4, 0) onError -1
\tprint(r)

functions:
\tinteger divide(integer a, integer b)
\t\treturn a / b
";
    let wasm = compile(dir.path(), "called", source).expect("compiles");
    let out = run(&wasm);
    assert!(!out.status.success());
    // Updated: convergence decision 01-core-syntax.md 1.10 — the trap prints its code.
    assert_eq!(lines(&out), ["before", "error[RUN003]: division by zero"]);
}

#[test]
fn number_division_by_zero_is_not_a_trap() {
    assert_prints(
        "number_div",
        &program("\tnumber z = 0.0\n\tnumber r = 1.0 / z\n\tprint(r > 1000000.0)\n"),
        &["true"],
    );
}

#[test]
fn a_list_index_outside_the_list_stops_the_program() {
    let list = "\tlist<integer> xs = [1, 2, 3]\n";
    for (name, body, message) in [
        (
            "read",
            "\tinteger v = xs[3] onError -1\n\tprint(v)\n",
            "index 3 is outside a list of length 3",
        ),
        (
            "negative",
            "\tinteger i = -1\n\tinteger v = xs[i] onError -1\n\tprint(v)\n",
            "index -1 is outside a list of length 3",
        ),
        (
            "write",
            "\txs[5] = 9\n",
            "index 5 is outside a list of length 3",
        ),
        // Updated: convergence decision 02 TYP-07 — `get(i)` / `set(i, x)`
        // are removed; their cases read and write with brackets.
        (
            "get",
            "\tinteger v = xs[7] onError -1\n\tprint(v)\n",
            "index 7 is outside a list of length 3",
        ),
        (
            "set",
            "\txs[4] = 1\n",
            "index 4 is outside a list of length 3",
        ),
        (
            "remove",
            "\txs.remove(9)\n",
            "index 9 is outside a list of length 3",
        ),
        (
            "unused",
            "\tinteger unused = xs[10]\n",
            "index 10 is outside a list of length 3",
        ),
    ] {
        assert_stops(name, &format!("{list}{body}"), message);
    }
    assert_stops(
        "strings",
        "\tlist<string> ws = [\"a\"]\n\tstring w = ws[1] onError \"x\"\n\tprint(w)\n",
        "index 1 is outside a list of length 1",
    );
    assert_stops(
        "numbers",
        "\tlist<number> ns = [1.5]\n\tnumber n = ns[2] onError 0.0\n\tprint(n)\n",
        "index 2 is outside a list of length 1",
    );
}

#[test]
fn a_text_position_outside_the_text_stops_the_program() {
    for (name, body, message) in [
        (
            "char_at",
            "\tstring c = \"abc\".charAt(3) onError \"x\"\n\tprint(c)\n",
            "index 3 is outside a text of length 3",
        ),
        (
            "char_at_negative",
            "\tinteger i = -1\n\tstring c = \"abc\".charAt(i) onError \"x\"\n\tprint(c)\n",
            "index -1 is outside a text of length 3",
        ),
        (
            "char_code_at",
            "\tinteger c = \"h\u{e9}\".charCodeAt(2) onError -1\n\tprint(c)\n",
            "index 2 is outside a text of length 2",
        ),
        (
            "substring_end",
            "\tstring s = \"hello\".substring(0, 9) onError \"x\"\n\tprint(s)\n",
            "index 9 is outside a text of length 5",
        ),
        (
            "substring_start",
            "\tstring s = \"\".substring(6, 7)\n\tprint(s)\n",
            "index 6 is outside a text of length 0",
        ),
        (
            "substring_negative",
            "\tstring s = \"hello\".substring(0, -3)\n\tprint(s)\n",
            "index -3 is outside a text of length 5",
        ),
        (
            "substring_reversed",
            "\tstring s = \"hello\".substring(3, 1)\n\tprint(s)\n",
            "substring end 1 is before its start 3",
        ),
        (
            "characters_not_bytes",
            "\tstring s = \"\u{e9}\u{e9}\".substring(0, 3)\n\tprint(s)\n",
            "index 3 is outside a text of length 2",
        ),
    ] {
        assert_stops(name, body, message);
    }
}

#[test]
fn matrix_sizes_that_do_not_fit_stop_the_program() {
    let a = "\tmatrix<integer> a = [[1, 2], [3, 4]]\n\tmatrix<integer> b = [[1, 2, 3]]\n";
    assert_stops(
        "add",
        &format!("{a}\tmatrix<integer> c = a + b onError a\n\tprint(c)\n"),
        "matrix sizes do not match",
    );
    assert_stops(
        "not_square",
        "\tmatrix<number> m = [[1.0, 2.0, 3.0]]\n\tnumber d = m.determinant() onError 0.0\n\tprint(d)\n",
        "matrix is not square",
    );
}

#[test]
fn a_singular_matrix_is_still_a_failure_onerror_handles() {
    assert_prints(
        "singular",
        &program(
            "\tmatrix<number> m = [[1.0, 2.0], [2.0, 4.0]]\n\tmatrix<number> i = m.inverse() onError:\n\t\tprint(\"singular\")\n\t\treturn\n\tprint(i)\n",
        ),
        &["singular"],
    );
}

#[test]
fn a_range_step_of_zero_at_run_time_stops_the_program() {
    assert_stops(
        "step",
        "\tinteger s = 0\n\titerate i in 1 to 3 step s\n\t\tprint(i)\n",
        "range step is 0",
    );
}

// ---------------------------------------------------------------------------
// Text counts characters
// ---------------------------------------------------------------------------

#[test]
// Updated: convergence decision 03 3.6 — `indexOf` / `lastIndexOf` take
// no start position; the searches from a position use `substring` (code
// point positions too), so the first prints its position in the rest.
fn text_counts_unicode_code_points() {
    let source = program(
        "\tstring s = \"h\u{e9}llo w\u{f6}rld \u{20ac}\u{1d11e}\"
\tprint(s.length())
\tprint(s.charAt(1))
\tprint(s.charCodeAt(1))
\tprint(s.charCodeAt(13))
\tprint(s.substring(1, 4))
\tprint(s.substring(6, 11))
\tprint(s.indexOf(\"l\"))
\tprint(s.indexOf(\"\u{f6}\"))
\tprint(s.lastIndexOf(\"l\"))
\tprint(s.substring(4, s.length()).indexOf(\"l\"))
\tprint(s.substring(0, 9).lastIndexOf(\"l\"))
\tprint(s.indexOf(\"zz\"))
\tprint(\"\u{e9}\".padStart(4, \"\u{fc}\"))
\tprint(\"ab\".padEnd(7, \"x\u{ff}z\"))
\tprint(string.fromCharCode(233))
\tprint(string.fromCharCode(119070))
\tlist<string> parts = \"a\u{f1}b\".split(\"\")
\tprint(parts.length())
\tprint(parts[1])
\tprint(\"a,b\".split(\",\").length())
\tprint(\"\".length())
\tinteger n = 0
\titerate ch in \"\u{e9}t\u{e9}\"
\t\tn = n + 1
\t\tprint(ch)
\tprint(n)
",
    );
    assert_prints(
        "code_points",
        &source,
        &[
            "14",
            "\u{e9}",
            "233",
            "119070",
            "\u{e9}ll",
            "w\u{f6}rld",
            "2",
            "7",
            "9",
            "5",
            "3",
            "-1",
            "\u{fc}\u{fc}\u{fc}\u{e9}",
            "abx\u{ff}zx\u{ff}",
            "\u{e9}",
            "\u{1d11e}",
            "3",
            "\u{f1}",
            "2",
            "0",
            "\u{e9}",
            "t",
            "\u{e9}",
            "3",
        ],
    );
}

#[test]
fn from_char_code_rejects_a_code_that_is_no_character() {
    assert_stops(
        "surrogate",
        "\tstring c = string.fromCharCode(55296)\n\tprint(c)\n",
        "character code 55296 is not a Unicode character: character codes are 0 to 1114111, without 55296 to 57343",
    );
}

// ---------------------------------------------------------------------------
// Strict `any`
// ---------------------------------------------------------------------------

const DATA: &str = "\tany data = json.textToData(\"{\\\"a\\\": 1, \\\"s\\\": \\\"42\\\", \\\"w\\\": 3.7, \\\"t\\\": true, \\\"xs\\\": [1, 2], \\\"name\\\": \\\"Ana\\\"}\")\n";

#[test]
fn an_any_value_is_used_only_after_a_conversion() {
    for (name, line, text) in [
        (
            "typed_declaration",
            "\tinteger n = data.a\n",
            "`data.a` is `any`; convert it before using it as `integer`",
        ),
        (
            "operator",
            "\tprint(data.a + 1)\n",
            "`data.a` is `any`; convert it before using it as `number`",
        ),
        (
            "text_join",
            "\tstring t = \"v: \" + data.s\n",
            "`data.s` is `any`",
        ),
        (
            "method",
            "\tprint(data.name.length())\n",
            "convert it before calling `length()` on it",
        ),
        (
            "to_integer",
            "\tprint(data.s.toInteger())\n",
            "convert it before calling `toInteger()` on it",
        ),
        (
            "to_string",
            "\tprint(data.a.toString())\n",
            "convert it before calling `toString()` on it",
        ),
        (
            "variable_to_string",
            "\tany v = data.a\n\tprint(v.toString())\n",
            "`v` is `any`; convert it before calling `toString()` on it",
        ),
        (
            "condition",
            "\tif data.t\n\t\tprint(1)\n",
            "convert it before using it as `boolean`",
        ),
        (
            "not",
            "\tprint(not data.t)\n",
            "convert it before using it as `boolean`",
        ),
        ("equality", "\tprint(data.a == 1)\n", "`data.a` is `any`"),
        (
            "iterate",
            "\titerate x in data.xs\n\t\tprint(x)\n",
            "convert it before using it as `a list or text`",
        ),
        (
            "assignment",
            "\tinteger k = 0\n\tk = data.a\n",
            "convert it before using it as `integer`",
        ),
        (
            "list_item",
            "\tlist<integer> ys = [data.a]\n",
            "convert it before using it as `integer`",
        ),
        (
            "index",
            "\tlist<integer> ys = [1]\n\tprint(ys[data.a])\n",
            "convert it before using it as `integer`",
        ),
        (
            "range",
            "\titerate i in 1 to data.a\n\t\tprint(i)\n",
            "convert it before using it as `integer`",
        ),
    ] {
        assert_rejected(name, &program(&format!("{DATA}{line}")), "SEM023", text);
    }
    // Updated: convergence decision 01-core-syntax 1.3 — `== none` is rejected
    // on every value, `any` included, with the message naming `is none`.
    assert_rejected(
        "none_equality",
        &program(&format!("{DATA}\tprint(data.a == none)\n")),
        "SEM004",
        "Test absence with `is none`, not `== none`",
    );
    assert_rejected(
        "argument",
        "start:\n\tany v = json.textToData(\"1\")\n\tprint(f(v))\n\nfunctions:\n\tinteger f(integer x)\n\t\treturn x\n",
        "SEM023",
        "`v` is `any`; convert it before using it as `integer`",
    );
    assert_rejected(
        "return",
        "start:\n\tprint(g(json.textToData(\"1\")))\n\nfunctions:\n\tinteger g(any v)\n\t\treturn v\n",
        "SEM023",
        "`v` is `any`; convert it before using it as `integer`",
    );
    assert_rejected(
        "class",
        "start:\n\tany v = json.textToData(\"\\{\\}\")\n\tPoint p = v\n\tprint(p)\n\nclass Point\n\tinteger x = 0\n",
        "SEM023",
        "convert it before using it as `Point`",
    );
}

#[test]
fn the_uses_of_an_any_value_that_need_no_conversion() {
    let source = format!(
        "start:
{DATA}\tstring name = data.name.asString() onError \"unknown\"
\tprint(name)
\tinteger a = data.a.asInteger() onError 0
\tprint(a)
\tany n = data.name
\tif n is string
\t\tprint(n.length())
\tprint(data.a.typeName())
\tany missing = data.nope default \"fallback\"
\tprint(missing)
\tif data.nope is none
\t\tprint(\"absent\")
\tif data.a isnt none
\t\tprint(\"present\")
\tlist<any> xs = data.xs.asList() onError []
\tprint(xs.length())
\tany first = data.xs[0]
\tprint(first)
\tprint(pass(data.a))
\tprint(\"{{data.name}}\")
\tprint(\"v={{first}}\")
\tlist<any> mixed = [data.a, 1]
\tprint(mixed.length())
\tpairs<string, any> p = {{k: data.a}}
\tprint(p)
\tprint(data)

functions:
\tany pass(any v)
\t\treturn v
"
    );
    assert_prints(
        "allowed",
        &source,
        &[
            "Ana",
            "1",
            "3",
            "integer",
            "fallback",
            "absent",
            "present",
            "2",
            "1",
            "1",
            "Ana",
            "v=1",
            "2",
            "{\"k\":1}",
            "{\"a\":1,\"s\":\"42\",\"w\":3.7,\"t\":true,\"xs\":[1,2],\"name\":\"Ana\"}",
        ],
    );
}

#[test]
fn conversions_out_of_any_never_parse_or_truncate() {
    let source = format!(
        "start:
{DATA}\tprint(data.s.asInteger() onError -1)
\tprint(data.w.asInteger() onError -2)
\tprint(data.nope.asString() onError \"none\")
\tprint(data.t.asInteger() onError -3)
\tprint(data.a.asNumber() onError -4.0)
\tprint(data.s.asString() onError \"\")
"
    );
    assert_prints("no_parse", &source, &["-1", "-2", "none", "-3", "1", "42"]);
}

// ---------------------------------------------------------------------------
// Set before read; read-only names
// ---------------------------------------------------------------------------

#[test]
fn a_variable_is_set_on_every_path_before_it_is_read() {
    assert_prints(
        "every_path",
        "start:
\tinteger score = 70
\tstring label
\tif score > 50
\t\tlabel = \"pass\"
\telse
\t\tlabel = \"fail\"
\tprint(label)
\tinteger n
\twhile true
\t\tn = 5
\t\tbreak
\tprint(n)
\tprint(pick(1))

functions:
\tstring pick(integer k)
\t\tstring out
\t\tif k > 0
\t\t\tout = \"pos\"
\t\telse
\t\t\terror(\"neg\")
\t\treturn out
",
        &["pass", "5", "pos"],
    );
    for (name, body, variable) in [
        (
            "one_branch",
            "\tinteger score = 3\n\tstring label\n\tif score > 50\n\t\tlabel = \"pass\"\n\tprint(label)\n",
            "label",
        ),
        ("never", "\tlist<integer> xs\n\txs.add(1)\n", "xs"),
        (
            "loop_body",
            "\tinteger n\n\titerate i in 1 to 3\n\t\tn = i\n\tprint(n)\n",
            "n",
        ),
        ("self", "\tinteger n\n\tn = n + 1\n", "n"),
        (
            "while",
            "\tinteger k = 0\n\tinteger n\n\twhile k < 3\n\t\tn = k\n\t\tk = k + 1\n\tprint(n)\n",
            "n",
        ),
    ] {
        assert_rejected(
            name,
            &program(body),
            "SCOPE006",
            &format!("`{variable}` may be read here before it is set"),
        );
    }
}

#[test]
fn a_loop_name_and_a_constant_are_never_assigned() {
    assert_rejected(
        "loop_name",
        &program("\titerate i in 1 to 5\n\t\ti = i + 1\n\t\tprint(i)\n"),
        "SCOPE007",
        "Cannot assign to the loop name 'i': the loop header sets it",
    );
    assert_rejected(
        "list_loop_name",
        &program("\tlist<integer> xs = [1]\n\titerate x in xs\n\t\tx = 2\n"),
        "SCOPE007",
        "Cannot assign to the loop name 'x'",
    );
    assert_rejected(
        "constant",
        "start:\n\tLIMIT = 3\n\nconstant:\n\tinteger LIMIT = 4\n",
        "SCOPE007",
        "Cannot assign to constant 'LIMIT'",
    );
}

// ---------------------------------------------------------------------------
// Loops
// ---------------------------------------------------------------------------

#[test]
fn a_loop_works_out_its_end_step_and_list_once() {
    assert_prints(
        "once",
        &program(
            "\tinteger hi = 3
\titerate i in 1 to hi
\t\thi = 10
\t\tprint(i)
\tinteger st = 1
\titerate j in 1 to 5 step st
\t\tst = 2
\t\tprint(j)
\tlist<integer> xs = [1, 2]
\titerate x in xs
\t\txs.add(x * 10)
\t\tprint(x)
\tprint(xs.length())
\tlist<integer> ys = [7, 8]
\titerate y in ys
\t\tys = [1, 2, 3, 4]
\t\tprint(y)
\titerate k in 5 to 1 step -2
\t\tprint(k)
",
        ),
        &[
            "1", "2", "3", "1", "2", "3", "4", "5", "1", "2", "4", "7", "8", "5", "3", "1",
        ],
    );
}

#[test]
fn loop_forms_that_are_errors() {
    assert_rejected(
        "step_zero",
        &program("\titerate i in 1 to 5 step 0\n\t\tprint(i)\n"),
        "SEM004",
        "A range step cannot be 0",
    );
    assert_rejected(
        "step_minus_zero",
        &program("\titerate i in 1 to 5 step -0\n\t\tprint(i)\n"),
        "SEM004",
        "A range step cannot be 0",
    );
    let dir = tempfile::tempdir().expect("tempdir");
    let err = compile(
        dir.path(),
        "inclusive",
        &program("\titerate i in 1 to 5 inclusive\n\t\tprint(i)\n"),
    )
    .expect_err("`inclusive` is not part of a range");
    assert!(err.contains("`inclusive` is not part of a range: a range always includes its end"));
    assert_rejected(
        "number_range",
        &program("\titerate i in 0.5 to 2.0\n\t\tprint(i)\n"),
        "SEM001",
        "The start of a range must be an integer, not number",
    );
    assert_rejected(
        "if_integer",
        &program("\tif 5\n\t\tprint(1)\n"),
        "SEM001",
        "A condition must be true or false; this `if` condition is integer",
    );
    assert_rejected(
        "while_string",
        &program("\twhile \"x\"\n\t\tprint(1)\n"),
        "SEM001",
        "A condition must be true or false; this `while` condition is string",
    );
    assert_rejected(
        "iterate_pairs",
        &program("\tpairs<string, integer> p = {a: 1}\n\titerate k in p\n\t\tprint(k)\n"),
        "SEM004",
        "Cannot iterate over a value of type",
    );
}

// ---------------------------------------------------------------------------
// Precedence
// ---------------------------------------------------------------------------

#[test]
fn power_binds_tighter_than_minus_and_comparison_than_equality() {
    assert_prints(
        "precedence",
        &program(
            "\tprint(-2 ^ 2)
\tinteger n = 3
\tprint(-n ^ 2)
\tprint((-2) ^ 2)
\tprint(2 ^ 3 ^ 2)
\tprint(2 * -3)
\tprint(true == 1 < 2)
\tprint(3 > 2 == 2 > 1)
\tprint(false == 2 < 1)
\tboolean b = not (1 > 2)
\tprint(b)
",
        ),
        &["-4", "-9", "4", "512", "-6", "true", "true", "true", "true"],
    );
    assert_compiles(
        "not_precedence",
        &program("\tboolean b = not true == false\n\tprint(b)\n"),
    );
}
