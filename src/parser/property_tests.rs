//! Property-based tests for parser robustness

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn test_parser_doesnt_panic_on_random_input(s in "\\PC*") {
            // The parser and its error formatting must never panic, on ASCII
            // or on multibyte (non-control) Unicode input.
            if let Err(errors) = crate::parse_to_ast(&s, "proptest.cln") {
                for e in errors {
                    let _ = e.to_string();
                }
            }
        }

        #[test]
        fn test_token_parser_doesnt_panic_on_random_input(s in "[\\x20-\\x7E\\t\\n]*") {
            // The token-driven parser (source files, LSP, `cln check`) must
            // report errors, never panic.
            let _ = crate::parse_to_ast(&s, "proptest.cln");
        }

        #[test]
        fn test_empty_and_whitespace_only(s in "\\s*") {
            // Whitespace-only inputs should either parse successfully or fail gracefully
            let result = crate::parse_to_ast(&s, "proptest.cln");
            // We don't care about the result, just that it doesn't panic
            drop(result);
        }

        #[test]
        fn test_valid_identifiers_dont_break_parser(
            id in "[a-zA-Z][a-zA-Z0-9_]*"
        ) {
            // Valid identifiers in various contexts should parse gracefully
            let contexts = vec![
                format!("start:\n\tprint({id})"),
                format!("integer {id}"),
                format!("functions:\n\tvoid {id}()\n\t\treturn"),
            ];

            for context in contexts {
                let _ = crate::parse_to_ast(&context, "proptest.cln");
            }
        }
    }
}
