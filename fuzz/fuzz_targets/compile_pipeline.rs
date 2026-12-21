//! Fuzz target: the whole compiler (parse, resolve, type check, MIR,
//! optimise, code generation) must never panic, and every module it
//! produces must be valid WebAssembly.
//!
//! Random bytes rarely get past the parser, so the corpus is seeded with the
//! programs in tests/cln (`fuzz/seed_corpus.sh`): libFuzzer mutates real
//! programs, which reach the type checker and the code generator. A module
//! that fails validation is a COM009 (internal compiler error) bug.

#![no_main]

use libfuzzer_sys::fuzz_target;
use wasmtime::{Engine, Module};

fuzz_target!(|data: &[u8]| {
    let Ok(source) = std::str::from_utf8(data) else {
        return;
    };
    // Plugins load from the machine's install folder: not reproducible and
    // slow. Plugin expansion has its own tests.
    if source.len() > 8192 || source.contains("libraries:") || source.contains("plugins:") {
        return;
    }
    // Errors are fine: only a crash or an invalid module is a bug.
    if let Ok(wasm) =
        clean_language_compiler::compile_with_external_plugins_and_opt_level(source, "fuzz.cln", 2)
    {
        let engine = Engine::default();
        if let Err(e) = Module::validate(&engine, &wasm) {
            panic!("compiler produced an invalid module: {e:#}");
        }
    }
});
