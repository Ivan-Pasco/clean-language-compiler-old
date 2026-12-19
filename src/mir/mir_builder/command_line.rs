//! The functions of command-line programs that return text-made values
//! (convergence decision 06): `file.list`, `env.args`, `process.run` and
//! `process.runFor`.
//!
//! The host gives these as JSON text (HOST_BRIDGE.md "File I/O" and
//! "Command-Line Programs"). Each call is rewritten to type-checked code
//! that reads the text with the same machinery as any other JSON:
//!
//! ```text
//! file.list(p)            → json.textToData(__file_list(p)).<as> : list<string>
//! env.args()              → json.textToData(__env_args()).<as>   : list<string>
//! process.run(n, a[, f])  → ProcessResult.fromData(
//!                               json.textToData(__process_run(n, json.dataToText(a), f, 0, 0)))
//! process.runFor(s, n, a) → ProcessResult.fromData(
//!                               json.textToData(__process_run(n, json.dataToText(a), "", s, 1)))
//! ```
//!
//! The `__` functions are the program's wrappers around the host imports
//! (`stdlib/file_class.rs`, `stdlib/process_class.rs`); they raise when the
//! host could not do the work.

use super::*;
use crate::stdlib::file_class::FILE_LIST_JSON;
use crate::stdlib::process_class::{ENV_ARGS_JSON, PROCESS_RUN_JSON};
use crate::typechecker::tast::{TastLiteral, NARROW_METHOD};

fn expr(kind: TastExpressionKind, expr_type: ConcreteType, at: &SourceLocation) -> TastExpression {
    TastExpression {
        kind,
        expr_type,
        location: at.clone(),
    }
}

fn call(
    function: &str,
    arguments: Vec<TastExpression>,
    expr_type: ConcreteType,
    at: &SourceLocation,
) -> TastExpression {
    expr(
        TastExpressionKind::FunctionCall {
            function: Box::new(expr(
                TastExpressionKind::Variable {
                    symbol_id: SymbolId(0),
                    name: function.to_string(),
                },
                ConcreteType::Unknown,
                at,
            )),
            arguments,
            type_args: Vec::new(),
        },
        expr_type,
        at,
    )
}

fn text(value: &str, at: &SourceLocation) -> TastExpression {
    expr(
        TastExpressionKind::Literal {
            value: TastLiteral::String(value.to_string()),
        },
        ConcreteType::String,
        at,
    )
}

fn integer(value: i64, at: &SourceLocation) -> TastExpression {
    expr(
        TastExpressionKind::Literal {
            value: TastLiteral::Integer(value),
        },
        ConcreteType::INTEGER,
        at,
    )
}

/// `json.textToData(json_text)`: the `any` the host's JSON text holds.
fn data_of(json_text: TastExpression, at: &SourceLocation) -> TastExpression {
    call("json.textToData", vec![json_text], ConcreteType::Any, at)
}

/// `value.<as>`: the `any` as a `list<string>`.
fn string_list(value: TastExpression, at: &SourceLocation) -> TastExpression {
    expr(
        TastExpressionKind::MethodCall {
            receiver: Box::new(value),
            method_name: NARROW_METHOD.to_string(),
            method_symbol: SymbolId(0),
            arguments: Vec::new(),
            type_args: Vec::new(),
        },
        ConcreteType::Array(Box::new(ConcreteType::String)),
        at,
    )
}

impl MirBuilder {
    /// The rewritten form of a call to one of these functions, or `None`
    /// for any other call.
    pub(super) fn command_line_rewrite(
        name: &str,
        arguments: &[TastExpression],
        result_type: &ConcreteType,
        at: &SourceLocation,
    ) -> Option<TastExpression> {
        let run = |name: TastExpression,
                   args: TastExpression,
                   folder: TastExpression,
                   seconds: TastExpression,
                   limited: i64| {
            let args_json = call("json.dataToText", vec![args], ConcreteType::String, at);
            let json = call(
                PROCESS_RUN_JSON,
                vec![name, args_json, folder, seconds, integer(limited, at)],
                ConcreteType::String,
                at,
            );
            expr(
                TastExpressionKind::StaticMethodCall {
                    class_name: "ProcessResult".to_string(),
                    method_name: "fromData".to_string(),
                    method_symbol: SymbolId(0),
                    arguments: vec![data_of(json, at)],
                    type_args: Vec::new(),
                },
                result_type.clone(),
                at,
            )
        };
        match (name, arguments) {
            ("file.list", [path]) => Some(string_list(
                data_of(
                    call(FILE_LIST_JSON, vec![path.clone()], ConcreteType::String, at),
                    at,
                ),
                at,
            )),
            ("env.args", []) => Some(string_list(
                data_of(
                    call(ENV_ARGS_JSON, Vec::new(), ConcreteType::String, at),
                    at,
                ),
                at,
            )),
            ("process.run", [program, args]) => Some(run(
                program.clone(),
                args.clone(),
                text("", at),
                integer(0, at),
                0,
            )),
            ("process.run", [program, args, folder]) => Some(run(
                program.clone(),
                args.clone(),
                folder.clone(),
                integer(0, at),
                0,
            )),
            ("process.runFor", [seconds, program, args]) => Some(run(
                program.clone(),
                args.clone(),
                text("", at),
                seconds.clone(),
                1,
            )),
            _ => None,
        }
    }
}
