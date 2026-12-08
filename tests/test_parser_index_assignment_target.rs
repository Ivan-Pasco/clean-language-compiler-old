//! Index assignment targets (grammar.ebnf `assignment_target`):
//!
//! ```ebnf
//! assignment_target = name
//!                   , [ ( "[" , expression , "]" )
//!                     | ( "." , member_name , { "." , member_name }
//!                       , [ "[" , expression , "]" ] ) ] ;
//! ```
//!
//! 1. `m[0][1] = 9` is not an assignment target. The token parser used to
//!    accept it as an `Expression::ListAssignment`, a node with no lowering,
//!    so the write was silently dropped and the program printed the old value.
//!    It must be a syntax error.
//! 2. The pest parser (plugin fragments fall back to it) built the same
//!    unlowered node for `xs[0] = 5`; it must build the
//!    `AssignmentTarget::Index` assignment the token parser builds.
//! 3. `obj.items[0] = x` writes an element of a field (issue #151): an
//!    `AssignmentTarget::Index` whose path names the field.

use clean_language_compiler::ast::{AssignmentTarget, Statement};
use clean_language_compiler::parser::ErrorRecoveringParser;

#[test]
fn nested_index_assignment_is_a_syntax_error() {
    let src = "start:\n\tlist<list<integer>> m = [[1, 2], [3]]\n\tm[0][1] = 9\n\tprint(m[0][1])\n";
    let err = clean_language_compiler::parse_to_ast(src, "nested_index.cln")
        .expect_err("`m[0][1] = 9` is not a grammar.ebnf assignment_target");
    assert!(
        err.iter()
            .any(|e| e.to_string().contains("Unsupported assignment target")),
        "unexpected errors: {err:?}"
    );
}

#[test]
fn single_index_assignment_still_parses() {
    let src = "start:\n\tlist<integer> xs = [1, 2]\n\txs[0] = 9\n";
    let program = clean_language_compiler::parse_to_ast(src, "index.cln").expect("valid source");
    let body = &program.start_function.expect("start").body;
    assert!(
        body.iter().any(|s| matches!(
            s,
            Statement::Assignment {
                target: AssignmentTarget::Index { collection, .. },
                ..
            } if collection == "xs"
        )),
        "{body:?}"
    );
}

#[test]
fn pest_parser_builds_index_assignment() {
    let src = "start:\n\tlist<integer> xs = [1, 2]\n\txs[0] = 9\n";
    let mut parser = ErrorRecoveringParser::new(src, "<pest-index-assignment>");
    let program = parser.parse_program().expect("valid source");
    let body = program
        .start_function
        .clone()
        .or_else(|| {
            program
                .functions
                .iter()
                .find(|f| f.name == "start")
                .cloned()
        })
        .expect("start function")
        .body;
    assert!(
        body.iter().any(|s| matches!(
            s,
            Statement::Assignment {
                target: AssignmentTarget::Index { collection, .. },
                ..
            } if collection == "xs"
        )),
        "{body:?}"
    );
}

#[test]
fn field_index_assignment_parses() {
    let src = "start:\n\tBox b = Box()\n\tb.inner.items[0] = 5\n\tb.items[1] = 6\n";
    let program =
        clean_language_compiler::parse_to_ast(src, "field_index.cln").expect("valid source");
    let body = &program.start_function.expect("start").body;
    let paths: Vec<(String, Vec<String>)> = body
        .iter()
        .filter_map(|s| match s {
            Statement::Assignment {
                target:
                    AssignmentTarget::Index {
                        collection, path, ..
                    },
                ..
            } => Some((collection.clone(), path.clone())),
            _ => None,
        })
        .collect();
    assert_eq!(
        paths,
        vec![
            (
                "b".to_string(),
                vec!["inner".to_string(), "items".to_string()]
            ),
            ("b".to_string(), vec!["items".to_string()]),
        ]
    );
}

#[test]
fn field_method_call_with_index_is_not_an_assignment() {
    let src = "start:\n\tBox b = Box()\n\tprint(b.items[0])\n\tb.items[0].toString()\n";
    clean_language_compiler::parse_to_ast(src, "field_index_read.cln").expect("valid source");
}

#[test]
fn pest_parser_builds_field_index_assignment() {
    let src = "start:\n\tBox b = Box()\n\tb.items[0] = 9\n";
    let mut parser = ErrorRecoveringParser::new(src, "<pest-field-index-assignment>");
    let program = parser.parse_program().expect("valid source");
    let body = program
        .start_function
        .clone()
        .or_else(|| {
            program
                .functions
                .iter()
                .find(|f| f.name == "start")
                .cloned()
        })
        .expect("start function")
        .body;
    assert!(
        body.iter().any(|s| matches!(
            s,
            Statement::Assignment {
                target: AssignmentTarget::Index { collection, path, .. },
                ..
            } if collection == "b" && path == &vec!["items".to_string()]
        )),
        "{body:?}"
    );
}
