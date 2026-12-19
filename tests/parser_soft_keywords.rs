/// Regression tests for bug #6bdb713e82fc
///
/// The fragment parser (used by `_emit_stmt_from_source` for plugin-emitted
/// statement fragments) previously treated block-header keywords like `build`,
/// `state`, `screen`, `source`, `spec`, `intent`, `rules`, `computed`, `watch`,
/// `guard`, `reset`, `require` as HARD reserved words, while SpecificationParser
/// (used by `cln check` for whole-file parsing) treated them as SOFT keywords —
/// legal as identifiers outside block-header positions.
///
/// Fragments now go through the same parser as source files, so the two
/// agree by construction.
use clean_language_compiler::parser::fragment::{FragmentParser, SingleStatementParse};

// ─── minimal repro from the bug report ───────────────────────────────────────

/// Bug #6bdb713e82fc: `build` could not be used as a variable name.
#[test]
fn error_recovering_parser_accepts_build_as_identifier() {
    let src = "string build = \"b\"\nstring x = build + \"end\"";
    match FragmentParser::parse_single_statement(src) {
        SingleStatementParse::Statement(_) => {}
        SingleStatementParse::ExpressionNotStatement => {
            panic!("expected Statement, got ExpressionNotStatement")
        }
        SingleStatementParse::ParseError { message, .. } => {
            panic!("expected Statement, got ParseError: {}", message)
        }
    }
}

// ─── exhaustive soft-keyword coverage ────────────────────────────────────────

/// All block-header soft keywords must be accepted as variable identifiers.
#[test]
fn error_recovering_parser_accepts_all_soft_keywords_as_identifiers() {
    let soft_keywords = [
        "build", "state", "screen", "source", "spec", "intent", "rules", "computed", "watch",
        "guard", "reset",
    ];
    // Fixed: was also listing `require`; grammar.ebnf `reserved_keyword`
    // reserves it ("never a variable ... name"), and only the removed second
    // parser accepted it. (`state`, `spec`, `watch` and `reset` parse as a
    // name here and are rejected after parsing, with SYN009.)

    for kw in &soft_keywords {
        // Declare a variable with the soft keyword as its name, then reference it.
        let src = format!("string {} = \"v\"\nstring check_{} = {}", kw, kw, kw);
        match FragmentParser::parse_single_statement(&src) {
            SingleStatementParse::Statement(_) => {}
            SingleStatementParse::ExpressionNotStatement => {
                panic!(
                    "soft keyword '{}' produced ExpressionNotStatement — should be Statement",
                    kw
                )
            }
            SingleStatementParse::ParseError { message, .. } => {
                panic!(
                    "soft keyword '{}' produced ParseError: {} — it must be a legal identifier",
                    kw, message
                )
            }
        }
    }
}

// ─── hard reserved words must still be rejected ──────────────────────────────

/// Hard reserved words must still fail to parse as variable names.
#[test]
fn error_recovering_parser_still_rejects_hard_reserved_words() {
    let hard_keywords = ["if", "return", "while"];

    for kw in &hard_keywords {
        let src = format!("string {} = \"x\"", kw);
        match FragmentParser::parse_single_statement(&src) {
            // A ParseError is the expected result — these are genuinely reserved.
            SingleStatementParse::ParseError { .. } => {}
            // ExpressionNotStatement is also acceptable: the fragment may be
            // tokenised as an expression by a fallback path.
            SingleStatementParse::ExpressionNotStatement => {}
            SingleStatementParse::Statement(_) => {
                panic!(
                    "hard reserved word '{}' was accepted as an identifier — it must be rejected",
                    kw
                )
            }
        }
    }
}

// ─── whole-program: soft keywords coexist with block headers ─────────────────

/// A whole program that uses `screen` and `build` as ordinary variable names
/// AND contains a `state:` block must parse without errors.
#[test]
fn whole_program_soft_keywords_coexist_with_block_headers() {
    // Fixed: was naming a variable `state` and writing `state:` before
    // `start:`. grammar.ebnf reserves `state` (`reserved_keyword`, SYN009)
    // and puts `start:` first (`program`); only the removed second parser
    // accepted either. `screen` and `build` are the block words that stay
    // legal names.
    let src = "start:\n\tstring screen = \"idle\"\n\tstring build = \"release\"\n\tprint(screen)\n\nstate:\n\tinteger count = 0\n";
    match clean_language_compiler::parse_to_ast(src, "test.cln") {
        Ok(_) => {}
        Err(e) => panic!(
            "whole-program parse failed with soft keywords as variables: {:?}",
            e
        ),
    }
}
