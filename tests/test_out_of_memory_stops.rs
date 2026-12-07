//! Running out of memory stops the program with "out of memory"
//! (compiler-old #144). An allocation the memory cannot hold is a trap on
//! every host, never a null pointer that later reads back as a stale value,
//! and never a "JSON parse failure" that `onError` would handle.
//!
//! The memory cap is the module's own declared maximum (32 MB, standard
//! tier). A trap cannot be expressed by the `.cln` pins (stdout
//! comparison), so these tests run `_start` and check both what was printed
//! and that the program did not run to the end.

use std::sync::{Arc, Mutex};
use wasmtime::{Caller, Engine, Extern, Linker, Module, Store};

/// The host allocator the decoder bridge uses: the module's `malloc` export,
/// as in `wasmtime_runner`.
fn module_malloc(caller: &mut Caller<'_, ()>, size: i32) -> Result<i32, String> {
    let malloc = caller
        .get_export("malloc")
        .and_then(Extern::into_func)
        .ok_or_else(|| "module exports no malloc".to_string())?
        .typed::<i32, i32>(&*caller)
        .map_err(|e| e.to_string())?;
    malloc
        .call(&mut *caller, size)
        .map_err(|e| format!("malloc failed: {e}"))
}

/// Run `_start` with a working `printl` and the JSON bridges (every other
/// import traps). Returns what it printed and whether it ran to the end.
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
    clean_language_compiler::runtime::json_bridge::register_json_bridges(
        &mut linker,
        module_malloc,
    )
    .expect("define JSON bridges");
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
fn list_of_texts_that_outgrows_memory_stops_with_message() {
    let (output, completed) = run("start:\n\
         \tlist<string> items = []\n\
         \tinteger i = 0\n\
         \twhile i < 10000000\n\
         \t\titems.add(i.toString())\n\
         \t\ti = i + 1\n\
         \tprint(\"not reached\")\n");
    assert!(!completed, "the program must stop");
    assert_eq!(output, "out of memory\n");
}

#[test]
fn list_of_integers_that_outgrows_memory_stops_with_message() {
    let (output, completed) = run("start:\n\
         \tlist<integer> items = []\n\
         \tinteger i = 0\n\
         \twhile i < 100000000\n\
         \t\titems.add(i)\n\
         \t\ti = i + 1\n\
         \tprint(\"not reached\")\n");
    assert!(!completed, "the program must stop");
    assert_eq!(output, "out of memory\n");
}

#[test]
fn list_of_numbers_that_outgrows_memory_stops_with_message() {
    let (output, completed) = run("start:\n\
         \tlist<number> items = []\n\
         \tinteger i = 0\n\
         \twhile i < 100000000\n\
         \t\titems.add(1.5)\n\
         \t\ti = i + 1\n\
         \tprint(\"not reached\")\n");
    assert!(!completed, "the program must stop");
    assert_eq!(output, "out of memory\n");
}

/// The issue's program: once the decoder cannot allocate, the program
/// stops. Before the fix, the failed allocation came back as the decoder's
/// parse-failure value, `onError` handled it, and the loop went on.
#[test]
fn host_decoder_that_cannot_allocate_stops_instead_of_failing_the_parse() {
    let (output, completed) = run("start:\n\
         \tstring j = \"[\\{\\\"k\\\":\\\"v0\\\"\\},\\{\\\"k\\\":\\\"v1\\\"\\},\\{\\\"k\\\":\\\"v2\\\"\\}]\"\n\
         \tinteger ok = 0\n\
         \tinteger i = 0\n\
         \twhile i < 500000\n\
         \t\tany d = json.textToData(j) onError none\n\
         \t\tif d isnt none\n\
         \t\t\tok = ok + 1\n\
         \t\ti = i + 1\n\
         \tprint(\"not reached\")\n");
    assert!(!completed, "the program must stop");
    assert_eq!(output, "out of memory\n");
}
