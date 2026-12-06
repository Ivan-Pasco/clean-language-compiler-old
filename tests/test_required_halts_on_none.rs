//! `value!` halts on none (type-system.md §8, RUN004).
//!
//! Two regressions, both about a value that is none:
//!
//! - The MIR dead-code pass removed a `!` whose result was never read,
//!   together with its check, so `string unused = name!` did not halt.
//!   `has_side_effects` now keeps the `Required` check.
//! - An optional primitive (`integer?`) used 0 as none, so `n!` halted on a
//!   held 0 instead of returning it. It is now a pointer to a boxed value,
//!   0 for none, and `!` tests the pointer.
//!
//! A halt is a WASM trap, which the `.cln` pins (stdout comparison) cannot
//! express, so the test calls exported functions and checks for the trap.

use std::fs;
use tempfile::TempDir;
use wasmtime::{Engine, Instance, Linker, Module, Store};

use clean_language_compiler::{compile_multi_file_with_memory_tier, MemoryTier};

const SOURCE: &str = "start:\n\tinteger ready = 1\n\nfunctions:\n\tinteger unwrapText(integer give)\n\t\tstring? name = none\n\t\tif give == 1\n\t\t\tname = \"x\"\n\t\tstring unused = name!\n\t\treturn 1\n\n\tinteger unwrapCount(integer give)\n\t\tinteger? count = none\n\t\tif give == 1\n\t\t\tcount = 0\n\t\tinteger unused = count!\n\t\treturn 1\n\n\tinteger readCount(integer give)\n\t\tinteger? count = none\n\t\tif give == 1\n\t\t\tcount = 0\n\t\treturn count! + 5\n";

fn instantiate() -> (Store<()>, Instance) {
    let tmp = TempDir::new().expect("tempdir");
    let main = tmp.path().join("repro.cln");
    fs::write(&main, SOURCE).expect("write repro.cln");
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
        panic!("the `!` program must compile");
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

// Updated: convergence decision 02 2.9 — `integer` is an i64 in WASM.
fn call(store: &mut Store<()>, instance: &Instance, name: &str, give: i64) -> Option<i64> {
    instance
        .get_typed_func::<i64, i64>(&mut *store, name)
        .unwrap_or_else(|_| panic!("{name} export"))
        .call(&mut *store, give)
        .ok()
}

#[test]
fn required_with_unused_result_halts_on_none() {
    let (mut store, instance) = instantiate();
    assert_eq!(
        call(&mut store, &instance, "unwrapText", 1),
        Some(1),
        "`name!` of a held string returns"
    );
    assert_eq!(
        call(&mut store, &instance, "unwrapText", 0),
        None,
        "`string unused = name!` must halt when name is none, though `unused` is never read"
    );
}

#[test]
fn required_on_optional_primitive_halts_only_on_none() {
    let (mut store, instance) = instantiate();
    assert_eq!(
        call(&mut store, &instance, "unwrapCount", 1),
        Some(1),
        "`count!` of a held 0 returns: 0 is a value, not none"
    );
    assert_eq!(
        call(&mut store, &instance, "unwrapCount", 0),
        None,
        "`count!` must halt when count is none"
    );
    assert_eq!(call(&mut store, &instance, "readCount", 1), Some(5));
    assert_eq!(call(&mut store, &instance, "readCount", 0), None);
}
