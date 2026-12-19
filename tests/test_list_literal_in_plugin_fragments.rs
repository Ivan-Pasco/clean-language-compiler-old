//! Note: the second (pest) parser this history refers to was removed in
//! 0.33.261. Fragments are read by the same parser as source files, and
//! this test keeps the behaviour pinned there.
//!
//! Plugin fragments go through the pest parser (`parse_single_statement`).
//! grammar.ebnf `list_element` allows a parenthesized expression; the pest
//! rule matches it as `single_line_expression`, which the list parser used to
//! reject with "Unexpected list element" — so `[1, (2 + 3)]` failed inside an
//! endpoint handler while compiling fine at top level (#22 follow-up).

use clean_language_compiler::ast::{Expression, Statement};
use clean_language_compiler::parser::fragment::{FragmentParser, SingleStatementParse};

#[test]
fn parenthesized_list_element_parses_in_a_fragment() {
    let source = "list<integer> n = [1, (2 + 3), x]\n";
    match FragmentParser::parse_single_statement(source) {
        SingleStatementParse::Statement(Statement::VariableDecl {
            initializer: Some(init),
            ..
        }) => match init {
            Expression::ListLiteral(items) => assert_eq!(items.len(), 3),
            other => panic!("expected a list literal, got {other:?}"),
        },
        SingleStatementParse::Statement(other) => {
            panic!("expected a variable declaration, got {other:?}")
        }
        _ => panic!("fragment with a parenthesized list element must parse"),
    }
}

/// Any expression is a list element (decision EXP-15, issue #123): a call
/// in a list literal parses in a plugin fragment, as at top level.
#[test]
fn call_list_element_parses_in_a_fragment() {
    for source in [
        "ids = [ui.shortcut(\"mod+s\", \"save\", \"global\")]\n",
        "messages = messages + [live.message()]\n",
        "list<integer> n = [f(1), 2 + 3, -4]\n",
    ] {
        match FragmentParser::parse_single_statement(source) {
            SingleStatementParse::Statement(_) => {}
            _ => panic!("fragment with a call list element must parse: {source}"),
        }
    }
}
