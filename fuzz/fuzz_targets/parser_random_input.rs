//! Fuzz target: the parser must never panic on arbitrary input.
//!
//! One token-driven parser reads everything: source files, the LSP, the MCP
//! server and `cln check` through `parse_to_ast`, and the fragments plugins
//! emit through `FragmentParser`. Both entry points are exercised, so a crash
//! here is a crash users can hit.

#![no_main]

use libfuzzer_sys::fuzz_target;

use clean_language_compiler::parser::FragmentParser;

fuzz_target!(|data: &[u8]| {
    // The parser only accepts UTF-8; skip non-UTF-8 noise rather than burn
    // cycles re-discovering "not valid UTF-8".
    if let Ok(source) = std::str::from_utf8(data) {
        // We do not care about Ok/Err — only that this returns without
        // panicking or recursing forever. Timeouts surface in libfuzzer's
        // own time-limit handling.
        let _ = clean_language_compiler::parse_to_ast(source, "fuzz.cln");
        let _ = FragmentParser::parse_single_statement(source);
        let _ = FragmentParser::parse_single_expression(source);
    }
});
