//! Note: the second (pest) parser this history refers to was removed in
//! 0.33.261. Fragments are read by the same parser as source files, and
//! this test keeps the behaviour pinned there.
//!
//! The pest fragment parser (`CleanParser`, used for plugin-emitted
//! fragments) must report what it cannot parse instead of substituting a
//! default: a variable named after the raw interpolation text, a 32-bit
//! width, an `any` type, a `string` parameter type, or a silently dropped
//! function.

use clean_language_compiler::parser::fragment::{
    FragmentParser, SingleExpressionParse, SingleStatementParse,
};

/// Interpolations are parsed; the old fallback (a variable named after the
/// raw text) is gone, and real interpolations keep their expression tree.
/// Updated: convergence decision 01-core-syntax 2.5 — a placeholder holds a
/// name or field path, so the fragment uses `{a.b}`.
#[test]
fn interpolation_keeps_its_expression() {
    match FragmentParser::parse_single_expression("\"value {a.b}\"") {
        SingleExpressionParse::Expression(e) => {
            let text = format!("{:?}", e);
            assert!(text.contains("PropertyAccess"), "{}", text);
            assert!(!text.contains("Variable(\"a.b\")"), "{}", text);
        }
        SingleExpressionParse::ParseError { message, .. } => panic!("must parse: {}", message),
        SingleExpressionParse::StatementNotExpression => panic!("must parse as an expression"),
    }
}

#[test]
fn invalid_precision_width_is_an_error() {
    for src in [
        "integer:7 x = 1\n",
        "integer:abc x = 1\n",
        "number:16 x = 1.0\n",
    ] {
        assert!(
            matches!(
                FragmentParser::parse_single_statement(src),
                SingleStatementParse::ParseError { .. }
            ),
            "`{}` must not parse",
            src
        );
    }
    assert!(matches!(
        FragmentParser::parse_single_statement("integer:16u x = 1\n"),
        SingleStatementParse::Statement(_)
    ));
}

#[test]
fn untyped_constructor_parameter_is_an_error() {
    // Changed in 0.33.186: this. is not part of Clean (developer decision)
    let src = "class Person\n\tstring name\n\n\tconstructor(name)\n\t\tprint(name)\n";
    assert!(
        clean_language_compiler::parse_to_ast(src, "test.cln").is_err(),
        "an untyped constructor parameter must not default to string"
    );
}
