/*!
 * Clean Language Compiler Library
 *
 * Author: Ivan Pasco Lizarraga
 * Date: 17-07-2025
 * Website: https://www.cleanlanguage.dev
 *
 * A modern, type-safe programming language that compiles to WebAssembly
 */

// =============================================================================
// PRODUCTION QUALITY ENFORCEMENT
// =============================================================================
// These lints DENY patterns that indicate incomplete or placeholder code.
// The Clean Language Compiler must be production-grade with no stubs.

// CRITICAL: Deny any incomplete implementation markers
#![deny(clippy::todo)]
#![deny(clippy::unimplemented)]
// Note: panic! is allowed in error paths where recovery is not possible
// #![deny(clippy::panic)]

// WARN on patterns that may indicate incomplete code
// These are tracked for gradual improvement (356 unwrap calls currently in codebase)
// NOTE: These are allowed in CI due to existing usage - tracked for future cleanup
#![allow(clippy::unwrap_used)]
#![allow(clippy::expect_used)]
#![warn(clippy::dbg_macro)]
#![allow(clippy::print_stdout)]
#![allow(clippy::print_stderr)]
// =============================================================================
// PEDANTIC STYLE ALLOWANCES
// =============================================================================
// Allow clippy pedantic warnings for now - focusing on functionality over style
#![allow(clippy::redundant_else)]
#![allow(clippy::unnested_or_patterns)]
#![allow(clippy::unreadable_literal)]
#![allow(clippy::similar_names)]
#![allow(clippy::needless_continue)]
#![allow(clippy::doc_markdown)]
#![allow(clippy::must_use_candidate)]
#![allow(clippy::match_same_arms)]
#![allow(clippy::missing_errors_doc)]
#![allow(clippy::too_many_lines)]
#![allow(clippy::uninlined_format_args)]
#![allow(clippy::cast_precision_loss)]
#![allow(clippy::redundant_closure_for_method_calls)]
#![allow(clippy::unused_self)]
#![allow(clippy::match_wildcard_for_single_variants)]
#![allow(clippy::cast_possible_truncation)]
#![allow(clippy::semicolon_if_nothing_returned)]
#![allow(clippy::missing_panics_doc)]
#![allow(clippy::module_name_repetitions)]
#![allow(clippy::struct_excessive_bools)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::bool_to_int_with_if)]
#![allow(clippy::cast_lossless)]
#![allow(clippy::cast_possible_wrap)]
#![allow(clippy::ref_option_ref)]
#![allow(clippy::large_types_passed_by_value)]
#![allow(clippy::needless_pass_by_value)]
#![allow(clippy::return_self_not_must_use)]
#![allow(clippy::should_implement_trait)]
#![allow(clippy::missing_const_for_fn)]
// Targeted lint suppressions
// Allow some unknown lints for cross-compiler compatibility
#![allow(unknown_lints)]
#![allow(deprecated)]

/// Abstract Syntax Tree definitions — output of Stage 2 (parsing)
pub mod ast;
/// Build manifest emission (Plugin Contracts v2 — contracts/artifacts.md)
pub mod build_manifest;
/// Built-in function registry — intrinsic functions available without imports
pub mod builtins;
/// WebAssembly code generation — Stage 7 (MIR to WASM bytecode)
pub mod codegen;
/// Compilation orchestration — multi-file compilation and build coordination
pub mod compilation;
/// Debug utilities — AST/MIR/WASM inspection tools
pub mod debug;
/// Doc-code synchronization — validates feature spec frontmatter against compiler symbols
pub mod docs;
/// Error types and reporting — compiler diagnostics with spec error codes
pub mod error;
/// High-level Intermediate Representation — Stage 3 (AST to HIR)
pub mod hir;
/// Lexical analysis — Stage 1 (source to tokens)
pub mod lexer;
/// Model Context Protocol server — IDE tooling integration
pub mod mcp;
/// `cln migrate` — rewrites source to the current syntax
pub mod migrate;
/// Medium-level Intermediate Representation — Stage 6 (TAST to MIR with optimizations)
pub mod mir;
/// Parser — Stage 2 (tokens to AST via recursive descent)
pub mod parser;
/// Plugin artifact orchestration (Plugin Contracts v2 — contracts/artifacts.md)
pub mod plugin_artifacts;
/// Plugin system — framework plugin loading, expansion, and enforcement
pub mod plugins;
/// Name and module resolution — Stage 4 (symbol binding and scope resolution)
pub mod resolver;
/// Runtime utilities — async scheduling and I/O helpers
pub mod runtime;
/// Standard library — built-in function implementations for the old codegen path
pub mod stdlib;
/// Telemetry — compilation metrics and performance tracking
pub mod telemetry;
/// Type checker — Stage 5 (type inference, constraint solving, TAST generation)
pub mod typechecker;
/// WASM type definitions — value types and type conversion utilities
pub mod types;

/// Per-thread build options set by the CLI before a compile
mod build_options;
/// Build targets and memory tiers
mod target;

// The public compile API lives in `compilation/` and the two modules above;
// it is re-exported here so callers keep using `clean_language_compiler::<name>`.
pub use build_options::*;
pub(crate) use compilation::entry_file::*;
pub use compilation::plugin_discovery::*;
pub use compilation::project::*;
pub use compilation::single_source::*;
pub use compilation::warnings::*;
pub use target::*;

/// Compiler version (from Cargo.toml)
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
