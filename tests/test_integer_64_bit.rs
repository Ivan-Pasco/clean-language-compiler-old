//! Plain `integer` is a 64-bit signed integer (type-system.md §2,
//! convergence decision 02 2.9, gap TYP-01), and integer overflow stops the
//! program: it is a program bug that `onError` does not catch (decision 02
//! 2.1).
//!
//! A stop is a WASM trap, which the `.cln` pins (stdout comparison) can show
//! only once per program, so each operator's overflow is checked here by
//! calling an exported function. The exports also pin the ABI: an `integer`
//! parameter and result is a WASM i64.
//! (tests/cln/bugfixes/integer_is_64_bit.cln pins the values.)

use std::fs;
use tempfile::TempDir;
use wasmtime::{Engine, Instance, Linker, Module, Store};

use clean_language_compiler::{compile_multi_file_with_memory_tier, MemoryTier};

const SOURCE: &str = "start:
\tinteger ready = 1

functions:
\tinteger add(integer a, integer b)
\t\treturn a + b

\tinteger sub(integer a, integer b)
\t\treturn a - b

\tinteger mul(integer a, integer b)
\t\treturn a * b

\tinteger neg(integer a)
\t\treturn -a

\tinteger div(integer a, integer b)
\t\treturn a / b

\tinteger pow(integer a, integer b)
\t\treturn a ^ b

\tinteger absolute(integer a)
\t\treturn math.abs(a)

\tinteger caught(integer a, integer b)
\t\tinteger sum = a + b onError -1
\t\treturn sum

\tinteger smallTimesSmall(integer a)
\t\t// Updated: convergence decision TYP-05 — narrowing is written `a.toInteger()`.
\t\tinteger:32 x = a.toInteger()
\t\treturn x * x

\tinteger:32 narrow(integer a)
\t\t// Updated: convergence decision TYP-05 — narrowing is written `a.toInteger()`.
\t\tinteger:32 x = a.toInteger() onError -1
\t\treturn x
";

fn instantiate() -> (Store<()>, Instance) {
    let tmp = TempDir::new().expect("tempdir");
    let main = tmp.path().join("main.cln");
    fs::write(&main, SOURCE).expect("write main.cln");
    let (wasm, _) = compile_multi_file_with_memory_tier(
        &main,
        vec![tmp.path().to_path_buf()],
        2,
        None,
        MemoryTier::Standard,
        false,
    )
    .unwrap_or_else(|errors| {
        for e in &errors {
            eprintln!("compile error: {e}");
        }
        panic!("the 64-bit integer program must compile");
    });
    let engine = Engine::default();
    let module = Module::new(&engine, &wasm).expect("valid module");
    let mut linker: Linker<()> = Linker::new(&engine);
    linker
        .define_unknown_imports_as_traps(&module)
        .expect("stub imports");
    let mut store = Store::new(&engine, ());
    let instance = linker
        .instantiate(&mut store, &module)
        .expect("instantiate");
    (store, instance)
}

fn call2(store: &mut Store<()>, instance: &Instance, name: &str, a: i64, b: i64) -> Option<i64> {
    instance
        .get_typed_func::<(i64, i64), i64>(&mut *store, name)
        .unwrap_or_else(|e| panic!("{name} must be exported as (i64, i64) -> i64: {e}"))
        .call(&mut *store, (a, b))
        .ok()
}

fn call1(store: &mut Store<()>, instance: &Instance, name: &str, a: i64) -> Option<i64> {
    instance
        .get_typed_func::<i64, i64>(&mut *store, name)
        .unwrap_or_else(|e| panic!("{name} must be exported as (i64) -> i64: {e}"))
        .call(&mut *store, a)
        .ok()
}

const TWO_40: i64 = 1 << 40;

#[test]
fn arithmetic_holds_64_bit_values() {
    let (mut store, instance) = instantiate();
    let s = &mut store;
    let i = &instance;
    assert_eq!(
        call2(s, i, "add", i64::from(i32::MAX), 1),
        Some(2_147_483_648)
    );
    assert_eq!(
        call2(s, i, "sub", i64::from(i32::MIN), 1),
        Some(-2_147_483_649)
    );
    assert_eq!(call2(s, i, "mul", TWO_40, 1024), Some(1 << 50));
    assert_eq!(call1(s, i, "neg", i64::from(i32::MIN)), Some(2_147_483_648));
    assert_eq!(
        call2(s, i, "div", i64::from(i32::MIN), -1),
        Some(2_147_483_648)
    );
    assert_eq!(call2(s, i, "pow", 2, 62), Some(1 << 62));
    assert_eq!(call1(s, i, "absolute", i64::MIN + 1), Some(i64::MAX));
    assert_eq!(call2(s, i, "add", i64::MAX - 1, 1), Some(i64::MAX));
    assert_eq!(call2(s, i, "sub", i64::MIN + 1, 1), Some(i64::MIN));
    // 32-bit operands are computed in 64 bits.
    assert_eq!(
        call1(s, i, "smallTimesSmall", 2_000_000_000),
        Some(4_000_000_000_000_000_000)
    );
}

#[test]
fn each_operator_stops_on_overflow() {
    let (mut store, instance) = instantiate();
    let s = &mut store;
    let i = &instance;
    assert_eq!(call2(s, i, "add", i64::MAX, 1), None, "MAX + 1 must stop");
    assert_eq!(call2(s, i, "sub", i64::MIN, 1), None, "MIN - 1 must stop");
    assert_eq!(
        call2(s, i, "mul", 1 << 32, 1 << 31),
        None,
        "2^32 * 2^31 must stop"
    );
    assert_eq!(call2(s, i, "mul", -1, i64::MIN), None, "-1 * MIN must stop");
    assert_eq!(call1(s, i, "neg", i64::MIN), None, "-MIN must stop");
    assert_eq!(call2(s, i, "div", i64::MIN, -1), None, "MIN / -1 must stop");
    assert_eq!(call2(s, i, "pow", 2, 63), None, "2 ^ 63 must stop");
    assert_eq!(
        call1(s, i, "absolute", i64::MIN),
        None,
        "math.abs(MIN) must stop"
    );
}

#[test]
fn on_error_does_not_catch_overflow() {
    let (mut store, instance) = instantiate();
    assert_eq!(call2(&mut store, &instance, "caught", 1, 2), Some(3));
    assert_eq!(
        call2(&mut store, &instance, "caught", i64::MAX, 1),
        None,
        "integer overflow stops the program even inside onError (decision 2.1)"
    );
}

#[test]
fn integer_32_is_the_explicit_32_bit_form() {
    let (mut store, instance) = instantiate();
    let narrow = instance
        .get_typed_func::<i64, i32>(&mut store, "narrow")
        .expect("an `integer:32` result is a WASM i32");
    assert_eq!(narrow.call(&mut store, 70).expect("fits"), 70);
    assert_eq!(
        narrow.call(&mut store, 1 << 33).expect("caught by onError"),
        -1,
        "a value that does not fit in integer:32 raises the catchable error"
    );
}
