//! BLD016 / BLD017: the checks of command-line programs (decision 06).
//!
//! - BLD017: `env.args`, `process.run`, `process.runFor` and `process.exit`
//!   are only for command-line programs (`start:` and no `endpoints:`). A
//!   program with `endpoints:`, or browser code, that calls one has no
//!   command words, no exit code and no other programs to run.
//! - BLD016: the literal name given to `process.run` or `process.runFor`
//!   must be in the manifest's `commands:` list. A name built at run time is
//!   checked by the host when the call runs.

use super::instance_calls::walk_program;
use super::tast::*;
use crate::compilation::commands::ProjectCommand;
use crate::error::CompilerError;

/// The calls only a command-line program may make.
const COMMAND_LINE_CALLS: &[&str] = &["env.args", "process.run", "process.runFor", "process.exit"];

/// Why a program is not a command-line program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotCommandLine {
    /// The program has an `endpoints:` block: it is a web server.
    HasEndpoints,
    /// The code is built for the browser.
    BrowserCode,
}

impl NotCommandLine {
    fn reason(self) -> &'static str {
        match self {
            NotCommandLine::HasEndpoints => "this program has `endpoints:`",
            NotCommandLine::BrowserCode => "this is browser code",
        }
    }
}

/// The name of a call to `env.args` / `process.*`, whichever way it is
/// written (`process.run(...)` is a method call on the namespace).
fn command_line_call(e: &TastExpression) -> Option<(String, &[TastExpression])> {
    match &e.kind {
        TastExpressionKind::FunctionCall {
            function,
            arguments,
            ..
        } => match &function.kind {
            TastExpressionKind::Variable { name, .. }
                if COMMAND_LINE_CALLS.contains(&name.as_str()) =>
            {
                Some((name.clone(), arguments.as_slice()))
            }
            _ => None,
        },
        TastExpressionKind::MethodCall {
            receiver,
            method_name,
            arguments,
            ..
        } => match &receiver.kind {
            TastExpressionKind::Variable { name, .. } => {
                let full = format!("{name}.{method_name}");
                COMMAND_LINE_CALLS
                    .contains(&full.as_str())
                    .then_some((full, arguments.as_slice()))
            }
            _ => None,
        },
        _ => None,
    }
}

/// Every BLD016 and BLD017 error in the user's code of `program`.
///
/// `restriction` is why the program may not use these calls, or `None` for a
/// command-line program; `commands` is the manifest's list.
pub fn check(
    program: &TastProgram,
    commands: &[ProjectCommand],
    restriction: Option<NotCommandLine>,
) -> Vec<CompilerError> {
    let mut errors = Vec::new();
    walk_program(program, &mut |e| {
        if !crate::ast::is_user_source_location(&e.location) {
            return true;
        }
        let Some((call, arguments)) = command_line_call(e) else {
            return true;
        };
        if let Some(restriction) = restriction {
            errors.push(CompilerError::semantic_error_with_code(
                format!(
                    "`{call}` is only for command-line programs: {}",
                    restriction.reason()
                ),
                Some(
                    "A command-line program has `start:` and no `endpoints:`; run it with `cln run`."
                        .to_string(),
                ),
                Some(e.location.clone()),
                "BLD017",
            ));
            return true;
        }
        // The program name is the first argument of `process.run` and the
        // second of `process.runFor(seconds, name, args)`.
        let name_position = match call.as_str() {
            "process.run" => 0,
            "process.runFor" => 1,
            _ => return true,
        };
        if let Some(argument) = arguments.get(name_position) {
            if let TastExpressionKind::Literal {
                value: TastLiteral::String(name),
                ..
            } = &argument.kind
            {
                if !ProjectCommand::is_listed(commands, name) {
                    errors.push(CompilerError::semantic_error_with_code(
                        ProjectCommand::not_listed_message(name),
                        Some(format!(
                            "List it in the package manifest, for example `commands:` then `{name}: \"{name}\"`.",
                        )),
                        Some(argument.location.clone()),
                        "BLD016",
                    ));
                }
            }
        }
        true
    });
    errors
}
