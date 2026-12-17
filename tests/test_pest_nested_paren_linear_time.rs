//! The pest fragment grammar (`CleanParser::parse_program`, used for plugin
//! fragments) must parse nested parentheses in time that does not grow
//! exponentially with the depth. Found by the `parser_random_input` fuzz
//! target: `o"{ OOOOO(((((...` with 21 unclosed parens timed out (14 took
//! about 100 s), because every "(" rule re-parsed the nested content.

use clean_language_compiler::parser::CleanParser;
use std::time::{Duration, Instant};

fn parse_time(source: &str) -> Duration {
    let start = Instant::now();
    let _ = CleanParser::parse_program(source);
    start.elapsed()
}

#[test]
fn unclosed_parens_in_interpolation_parse_quickly() {
    // The fuzz input itself.
    let source = format!("o\"{{ OOOOO{}OoOOOO", "(".repeat(21));
    let took = parse_time(&source);
    assert!(took < Duration::from_secs(2), "took {took:?}");
}

#[test]
fn deep_unclosed_parens_in_a_statement_parse_quickly() {
    let source = format!("start:\n\tinteger x = {}1\n", "(".repeat(40));
    let took = parse_time(&source);
    assert!(took < Duration::from_secs(2), "took {took:?}");
}

#[test]
fn deep_balanced_parens_still_parse() {
    let source = format!(
        "start:\n\tinteger x = {}1{}\n\tprint(x)\n",
        "(".repeat(30),
        ")".repeat(30)
    );
    let start = Instant::now();
    let parsed = CleanParser::parse_program(&source);
    let took = start.elapsed();
    assert!(
        parsed.is_ok(),
        "balanced parens rejected: {:?}",
        parsed.err()
    );
    assert!(took < Duration::from_secs(2), "took {took:?}");
}

#[test]
fn parenthesized_method_call_and_list_item_still_parse() {
    let source = "start:\n\tinteger a = 2\n\tstring s = (a + 1).toString()\n\tlist<integer> xs = [(a + 1), 4]\n\tprint(s)\n";
    let parsed = CleanParser::parse_program(source);
    assert!(parsed.is_ok(), "rejected: {:?}", parsed.err());
}
