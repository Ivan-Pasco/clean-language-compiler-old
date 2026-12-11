//! Runtime errors without an `onError` handler stop the program with their
//! message (14-error-handling.md; developer decision for 0.33.184).
//!
//! `.toInteger()` / `.toNumber()` / `.toBoolean()` of text that is not a
//! valid value, an integer division by zero, and a value stored into a sized
//! integer it does not fit in raise an error. Inside an `onError` region the
//! handler runs (`tests/cln/bugfixes/string_to_integer_raises_on_invalid_text.cln`,
//! `string_to_number_raises_on_invalid_text.cln`,
//! `string_to_boolean_raises_on_invalid_text.cln`,
//! `integer_division_by_zero_raises.cln`,
//! `sized_integer_store_raises_when_value_does_not_fit.cln`); outside one the message is printed
//! and execution traps. A trap cannot be expressed by the `.cln` pins
//! (stdout comparison), so these tests run `_start` and check both.

use std::sync::{Arc, Mutex};
use wasmtime::{Caller, Engine, Extern, Linker, Module, Store};

/// Run `_start` with a working `printl` (every other import traps). Returns
/// what it printed and whether it ran to the end.
fn run(source: &str) -> (String, bool) {
    let wasm = clean_language_compiler::compile(source).expect("compiles");
    let engine = Engine::default();
    let module = Module::new(&engine, &wasm).expect("valid module");
    let output = Arc::new(Mutex::new(String::new()));
    let mut linker: Linker<()> = Linker::new(&engine);
    let sink = output.clone();
    linker
        .func_wrap(
            "env",
            "printl",
            move |mut caller: Caller<'_, ()>, ptr: i32, len: i32| {
                let Some(Extern::Memory(memory)) = caller.get_export("memory") else {
                    panic!("memory export");
                };
                let bytes = &memory.data(&caller)[ptr as usize..(ptr + len) as usize];
                let mut out = sink.lock().unwrap();
                out.push_str(std::str::from_utf8(bytes).expect("utf-8"));
                out.push('\n');
            },
        )
        .expect("define printl");
    linker
        .define_unknown_imports_as_traps(&module)
        .expect("stub imports");
    let mut store = Store::new(&engine, ());
    let instance = linker
        .instantiate(&mut store, &module)
        .expect("instantiate");
    let start = instance
        .get_typed_func::<(), ()>(&mut store, "_start")
        .expect("_start");
    let completed = start.call(&mut store, ()).is_ok();
    let text = output.lock().unwrap().clone();
    (text, completed)
}

#[test]
fn invalid_integer_text_without_on_error_stops_with_message() {
    let (output, completed) = run(
        "start:\n\tstring text = \"abc\"\n\tinteger n = text.toInteger()\n\tprint(\"after\")\n",
    );
    assert!(!completed, "the program must stop");
    assert_eq!(output, "'abc' is not a valid integer\n");
}

#[test]
fn integer_out_of_range_without_on_error_stops_with_message() {
    let (output, completed) = run(
        // Updated: convergence decision 02 2.9 — plain `integer` is 64-bit,
        // so the text that does not fit is past the 64-bit maximum.
        "start:\n\tstring text = \"99999999999999999999\"\n\tinteger n = text.toInteger()\n\tprint(\"after\")\n",
    );
    assert!(!completed, "the program must stop");
    assert_eq!(output, "'99999999999999999999' is too large for integer\n");
}

#[test]
fn invalid_number_text_without_on_error_stops_with_message() {
    let (output, completed) = run(
        "start:\n\tstring text = \"1.2.3\"\n\tnumber n = text.toNumber()\n\tprint(\"after\")\n",
    );
    assert!(!completed, "the program must stop");
    assert_eq!(output, "'1.2.3' is not a valid number\n");
}

#[test]
fn integer_division_by_zero_without_on_error_stops_with_message() {
    let (output, completed) =
        run("start:\n\tinteger zero = 0\n\tinteger n = 7 / zero\n\tprint(\"after\")\n");
    assert!(!completed, "the program must stop");
    // Updated: convergence decision 01-core-syntax.md 1.10 — the trap prints its code.
    assert_eq!(output, "error[RUN003]: division by zero\n");
}

#[test]
fn integer_remainder_by_zero_without_on_error_stops_with_message() {
    let (output, completed) =
        run("start:\n\tinteger zero = 0\n\tinteger n = 7 % zero\n\tprint(\"after\")\n");
    assert!(!completed, "the program must stop");
    // Updated: convergence decision 01-core-syntax.md 1.10 — the trap prints its code.
    assert_eq!(output, "error[RUN003]: division by zero\n");
}

#[test]
fn invalid_boolean_text_without_on_error_stops_with_message() {
    let (output, completed) = run(
        "start:\n\tstring text = \"yes\"\n\tboolean b = text.toBoolean()\n\tprint(\"after\")\n",
    );
    assert!(!completed, "the program must stop");
    assert_eq!(output, "'yes' is not a valid boolean\n");
}

#[test]
fn value_that_does_not_fit_a_sized_integer_stops_with_message() {
    let (output, completed) =
        // Updated: convergence decision TYP-05 — narrowing is written
        // `big.toInteger()`.
        run("start:\n\tinteger big = 300\n\tinteger:8 small = big.toInteger()\n\tprint(\"after\")\n");
    assert!(!completed, "the program must stop");
    assert_eq!(output, "300 does not fit in integer:8\n");
}

#[test]
fn integer_overflow_without_on_error_stops_with_message() {
    let (output, completed) =
        // Updated: convergence decision 02 2.9 — the overflow is past the
        // 64-bit maximum; decision 2.1 — it stops the program even inside
        // `onError` (`integer_overflow_stops_even_inside_on_error`).
        run("start:\n\tinteger top = 9223372036854775807\n\tinteger n = top + 1\n\tprint(\"after\")\n");
    assert!(!completed, "the program must stop");
    // Updated: convergence decision 01-core-syntax.md 1.10 — the trap prints its code.
    assert_eq!(output, "error[RUN012]: integer overflow\n");
}

#[test]
fn integer_into_integer32_stops_with_message() {
    let (output, completed) =
        // Updated: convergence decision 02 2.9 — `integer:64` is plain
        // `integer`; the narrowing that can fail is into `integer:32`.
        // Updated: convergence decision TYP-05 — narrowing is written
        // `big.toInteger()`.
        run("start:\n\tinteger big = 5000000000\n\tinteger:32 small = big.toInteger()\n\tprint(\"after\")\n");
    assert!(!completed, "the program must stop");
    assert_eq!(output, "5000000000 does not fit in integer:32\n");
}

#[test]
fn negative_value_into_unsigned_sized_integer_stops_with_message() {
    let (output, completed) =
        // Updated: convergence decision TYP-05 — narrowing is written
        // `below.toInteger()`.
        run("start:\n\tinteger below = -1\n\tinteger:16u count = below.toInteger()\n\tprint(\"after\")\n");
    assert!(!completed, "the program must stop");
    assert_eq!(output, "-1 does not fit in integer:16u\n");
}

#[test]
fn integer_overflow_stops_even_inside_on_error() {
    // Convergence decision 02 2.1: integer overflow is a program bug; the
    // program stops and `onError` does not catch it.
    let (output, completed) = run(
        "start:\n\tinteger top = 9223372036854775807\n\tinteger n = top + 1 onError -1\n\tprint(n.toString())\n\tprint(\"after\")\n",
    );
    assert!(!completed, "the program must stop");
    // Updated: convergence decision 01-core-syntax.md 1.10 — the trap prints its code.
    assert_eq!(output, "error[RUN012]: integer overflow\n");
}
