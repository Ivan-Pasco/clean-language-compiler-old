//! Parser tests for the Clean Language specification
//!
//! Whole-program parsing through `parse_to_ast` (lexer + token parser), the
//! path every `.cln` file takes.

use clean_language_compiler::ast::Statement;

/// grammar.ebnf `start_block = "start" , ":" , simple_indented_block`: the
/// block becomes the program's start function, one statement per line.
#[test]
fn start_block_parses_into_the_start_function() {
    let src = "start:\n\tinteger x = 1\n\tprint(x.toString())\n";
    let program =
        clean_language_compiler::parse_to_ast(src, "start_block.cln").expect("valid source");
    let body = &program.start_function.expect("start").body;
    assert_eq!(body.len(), 2, "{body:?}");
    assert!(
        matches!(&body[0], Statement::VariableDecl { name, .. } if name == "x"),
        "{body:?}"
    );
}
