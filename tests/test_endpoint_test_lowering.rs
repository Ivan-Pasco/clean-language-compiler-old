//! Endpoint tests (`test "name"` + `GET "/path"` + `status = 200` in a
//! `tests:` block) were removed (convergence decision 03 TST-07): they were
//! parsed and lowered to `_test_http_request_clean` calls, but `cln test`
//! never ran them.
//!
//! Updated: convergence decision 03-stdlib-state-async-testing TST-07 (these
//! tests checked how endpoint tests lowered; the form is now rejected).

use clean_language_compiler::parse_to_ast;

fn rejection(source: &str) -> String {
    match parse_to_ast(source, "endpoint_test.cln") {
        Ok(_) => panic!("an endpoint test must be rejected:\n{source}"),
        Err(errors) => errors
            .iter()
            .map(|e| e.to_string())
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

#[test]
fn an_endpoint_test_with_body_and_header_is_rejected() {
    let message = rejection(
        "start:\n\tprint(\"x\")\n\ntests:\n\ttest \"creates\"\n\t\tPOST \"/api/users\" json(name: \"Alice\") header(\"Authorization\": \"Bearer t\")\n\t\tstatus = 201\n",
    );
    assert!(message.contains("Endpoint tests were removed"), "{message}");
}

#[test]
fn a_plain_endpoint_test_is_rejected() {
    let message = rejection(
        "start:\n\tprint(\"x\")\n\ntests:\n\ttest \"health\"\n\t\tGET \"/api/health\"\n\t\tstatus = 200\n",
    );
    assert!(message.contains("Endpoint tests were removed"), "{message}");
}

#[test]
fn expression_tests_still_parse() {
    parse_to_ast(
        "start:\n\tprint(\"x\")\n\nfunctions:\n\tinteger add(integer a, integer b)\n\t\treturn a + b\n\ntests:\n\t\"adds\": add(2, 3) == 5\n",
        "endpoint_test.cln",
    )
    .expect("an expression test parses");
}
