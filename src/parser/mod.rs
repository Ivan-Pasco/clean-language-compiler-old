//! Clean Language Parser Module
//!
//! This module provides specification-compliant parsing capabilities only.
//! All parsing goes through the 7-stage compiler pipeline.

// Include all parser modules
pub mod fragment;
pub mod property_tests;
pub mod specification_parser;
pub mod token_parser; // Token-driven parser (rustc-style)
pub mod validator_block;

// Re-export main components
pub use specification_parser::SpecificationParser;

// Plugin source fragments
pub use fragment::*;

// Re-export location types
pub use crate::ast::SourceLocation;

/// SYN002 for any `this` in source text (grammar.ebnf: reserved and unused).
/// The compiler's own receivers are not source text.
pub const THIS_NOT_USED_MESSAGE: &str =
    "`this` is not used in Clean: refer to the field or method by its name (`count`, `clear()`)";
pub const THIS_NOT_USED_HELP: &str =
    "Inside a class, write `count` instead of `this.count` and `clear()` instead of `this.clear()`";
