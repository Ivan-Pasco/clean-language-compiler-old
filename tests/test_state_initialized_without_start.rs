//! Regression test: the state of a file without `start:` was never given its
//! declared value.
//!
//! A state initializer that is not a literal runs at the top of its file's
//! `start:`. A file without one (a component file whose state frame.ui
//! emits, a module of shared state) kept the variable at 0, and a browser
//! build dropped every other file's start, state initialization included.
//! Code then used address 0 as the object: `holder.items.add(v)` read and
//! wrote the list header from the bottom of memory, which only appeared to
//! work while a growing list's new address was written back there (#145).
//!
//! Fix: such a file gets a start holding only its state initialization, and
//! a browser build keeps that part of every file's start.

use std::fs;
use tempfile::TempDir;
use wasmtime::{Engine, Linker, Module, Store};

use clean_language_compiler::{compile_multi_file_with_memory_tier, MemoryTier};

const STORE: &str = "state:\n\tpublic:\n\t\tHolder holder = Holder()\n\nclass Holder\n\tpublic:\n\t\tlist<integer> items = []\n\nfunctions:\n\tpublic:\n\t\tinteger remember(integer v)\n\t\t\tholder.items.add(v)\n\t\t\treturn holder.items.length()\n";

const MAIN: &str = "import:\n\tstore\n\nstart:\n\tprint(\"ready\")\n\nfunctions:\n\tinteger fill(integer n)\n\t\tinteger last = 0\n\t\titerate i in 1 to n\n\t\t\tlast = store.remember(i)\n\t\treturn last\n";

fn build(client_mode: bool) -> Vec<u8> {
    let tmp = TempDir::new().expect("tempdir");
    fs::write(tmp.path().join("store.cln"), STORE).expect("write store.cln");
    let main = tmp.path().join("main.cln");
    fs::write(&main, MAIN).expect("write main.cln");
    let (wasm, _) = compile_multi_file_with_memory_tier(
        &main,
        vec![tmp.path().to_path_buf()],
        2,
        None,
        MemoryTier::Standard,
        client_mode,
    )
    .unwrap_or_else(|errors| {
        for e in &errors {
            eprintln!("compile error: {e}");
        }
        panic!("the program must compile");
    });
    wasm
}

/// Run `_start`, then `fill(n)` for growing `n`: the list in the state
/// object keeps every item, so `fill` returns the running total count.
fn check(wasm: &[u8], build: &str) {
    let engine = Engine::default();
    let module = Module::new(&engine, wasm).expect("valid module");
    let mut linker: Linker<()> = Linker::new(&engine);
    linker
        .func_wrap("memory_runtime", "mem_scope_push", || {})
        .expect("mem_scope_push");
    linker
        .func_wrap("memory_runtime", "mem_scope_pop", || {})
        .expect("mem_scope_pop");
    linker
        .define_unknown_imports_as_traps(&module)
        .expect("stub imports");
    let mut store = Store::new(&engine, ());
    let instance = linker
        .instantiate(&mut store, &module)
        .expect("instantiate");
    let start = instance
        .get_typed_func::<(), ()>(&mut store, "_start")
        .unwrap_or_else(|_| panic!("{build}: the module has a _start"));
    let fill = instance
        .get_typed_func::<i64, i64>(&mut store, "fill")
        .unwrap_or_else(|_| panic!("{build}: fill is exported"));
    let low = |store: &mut Store<()>| -> Vec<u8> {
        let memory = instance.get_memory(&mut *store, "memory").expect("memory");
        memory.data(&*store)[..64].to_vec()
    };
    if build == "server" {
        // start: prints, and print is a stub that traps here; the state is
        // initialized before it.
        let _ = start.call(&mut store, ());
    } else {
        start.call(&mut store, ()).expect("browser _start");
    }
    let bottom = low(&mut store);
    let mut total = 0;
    for n in [1i64, 7, 20, 100] {
        total += n;
        let got = fill.call(&mut store, n).expect("fill");
        assert_eq!(
            got, total,
            "{build}: every remembered item stays in the state's list"
        );
    }
    assert_eq!(
        low(&mut store),
        bottom,
        "{build}: the bottom of memory is never used as the state object"
    );
}

#[test]
fn state_of_a_file_without_start_is_initialized() {
    check(&build(false), "server");
}

#[test]
fn browser_build_initializes_the_state_of_every_file() {
    check(&build(true), "browser");
}
