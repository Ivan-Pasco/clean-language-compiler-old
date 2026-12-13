//! BLD012 / BLD013: a literal path given to a `file.*` function must start
//! with a named folder of the program, and a write must not go to a
//! read-only folder (decision 05, contract C5). Paths that are not literal
//! text are checked by the server at run time.

use super::instance_calls::walk_program;
use super::tast::*;
use crate::compilation::folders::{PathProblem, ProjectFolder};
use crate::error::CompilerError;

/// The `file.*` functions that take a path first, and whether they write.
const FILE_FUNCTIONS: &[(&str, bool)] = &[
    ("read", false),
    ("lines", false),
    ("exists", false),
    ("readBytes", false),
    ("write", true),
    ("append", true),
    ("delete", true),
    ("writeBytes", true),
];

/// Every BLD012 and BLD013 error in the user's code of `program`.
pub fn check(program: &TastProgram, folders: &[ProjectFolder]) -> Vec<CompilerError> {
    let mut errors = Vec::new();
    walk_program(program, &mut |e| {
        if !crate::ast::is_user_source_location(&e.location) {
            return true;
        }
        let (function, first) = match &e.kind {
            TastExpressionKind::FunctionCall {
                function,
                arguments,
                ..
            } => match &function.kind {
                TastExpressionKind::Variable { name, .. } => (
                    name.strip_prefix("file.").map(str::to_string),
                    arguments.first(),
                ),
                _ => (None, None),
            },
            TastExpressionKind::MethodCall {
                receiver,
                method_name,
                arguments,
                ..
            } => match &receiver.kind {
                TastExpressionKind::Variable { name, .. } if name == "file" => {
                    (Some(method_name.clone()), arguments.first())
                }
                _ => (None, None),
            },
            _ => (None, None),
        };
        let (Some(function), Some(first)) = (function, first) else {
            return true;
        };
        let Some((_, writes)) = FILE_FUNCTIONS.iter().find(|(n, _)| *n == function) else {
            return true;
        };
        let TastExpressionKind::Literal {
            value: TastLiteral::String(path),
            ..
        } = &first.kind
        else {
            return true;
        };
        match ProjectFolder::check_literal_path(folders, path, *writes) {
            None => {}
            Some(PathProblem::OutsideFolders) => errors.push(CompilerError::semantic_error_with_code(
                ProjectFolder::outside_folders_message(folders, path),
                Some("Start the path with a folder name, for example `data/notes.txt`.".to_string()),
                Some(first.location.clone()),
                "BLD012",
            )),
            Some(PathProblem::ReadOnly(folder)) => {
                errors.push(CompilerError::semantic_error_with_code(
                    ProjectFolder::read_only_message(path, &folder),
                    Some("Remove `read-only` from the folder in the manifest, or write to another folder.".to_string()),
                    Some(first.location.clone()),
                    "BLD013",
                ))
            }
        }
        true
    });
    errors
}
