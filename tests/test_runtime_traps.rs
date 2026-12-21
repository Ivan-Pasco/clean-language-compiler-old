//! Runtime traps that the engine raises, not the compiled program.
//!
//! RUN002 (StackError, foundation/docs/platform/error-codes.md §5.18): a
//! program that recurses without end stops with the engine's stack-overflow
//! trap. No code is printed for it (the host prints the backtrace), so the
//! test checks the trap kind itself: an endless recursion must neither run
//! forever nor stop with any other trap.

use clean_language_compiler::compile;
use wasmtime::{Engine, Linker, Module, Store, Trap};

/// Compile `source` and call its `start` function; return the trap it stops
/// with, if any. Host imports trap when called, so a program reaching one
/// would show up as a different trap, not as a stack overflow.
fn run_start(source: &str) -> Option<Trap> {
    let wasm = compile(source).unwrap_or_else(|errors| {
        panic!("the program must compile: {errors:?}");
    });
    let engine = Engine::default();
    let module = Module::new(&engine, &wasm).expect("the module is valid");
    let mut linker: Linker<()> = Linker::new(&engine);
    linker
        .define_unknown_imports_as_traps(&module)
        .expect("stub the host imports");
    let mut store = Store::new(&engine, ());
    let instance = linker
        .instantiate(&mut store, &module)
        .expect("the module instantiates");
    let start = instance
        .get_typed_func::<(), ()>(&mut store, "start")
        .expect("the module exports start");
    match start.call(&mut store, ()) {
        Ok(()) => None,
        Err(error) => Some(
            *error
                .downcast_ref::<Trap>()
                .unwrap_or_else(|| panic!("expected a trap, got: {error:?}")),
        ),
    }
}

#[test]
fn endless_recursion_stops_with_the_stack_overflow_trap_run002() {
    let source = "start:\n\tinteger n = f(1)\n\nfunctions:\n\tinteger f(integer n)\n\t\treturn f(n + 1) + 1\n";
    assert_eq!(
        run_start(source),
        Some(Trap::StackOverflow),
        "RUN002 StackError: endless recursion must stop with a stack overflow"
    );
}

#[test]
fn bounded_recursion_does_not_trap() {
    let source = "start:\n\tinteger n = f(100)\n\nfunctions:\n\tinteger f(integer n)\n\t\tif n == 0\n\t\t\treturn 0\n\t\treturn f(n - 1) + 1\n";
    assert_eq!(run_start(source), None, "100 nested calls fit on the stack");
}
