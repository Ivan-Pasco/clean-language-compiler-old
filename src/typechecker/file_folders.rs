//! BLD012 / BLD013: a literal path given to a `file.*` function must start
//! with a named folder of the program, and a write must not go to a
//! read-only folder (decision 05, contract C5; decision 06 adds
//! `file.list`, `file.isFolder`, `file.makeFolder`, `file.copy` and
//! `file.size`). Paths that are not literal text are checked by the host at
//! run time.

use super::instance_calls::walk_program;
use super::tast::*;
use crate::compilation::folders::{PathProblem, ProjectFolder};
use crate::error::CompilerError;

/// How a `file.*` function uses one of its path arguments.
#[derive(Clone, Copy)]
struct PathUse {
    /// Position of the path in the argument list.
    index: usize,
    /// True when the call writes there (BLD013 applies to a read-only folder).
    writes: bool,
    /// True when the bare name of a folder (`"data"`) is a valid path: the
    /// call is on the folder itself.
    folder_itself: bool,
}

const fn path_use(index: usize, writes: bool, folder_itself: bool) -> PathUse {
    PathUse {
        index,
        writes,
        folder_itself,
    }
}

/// The `file.*` functions that take a path, and what each path is used for.
const FILE_FUNCTIONS: &[(&str, &[PathUse])] = &[
    ("read", &[path_use(0, false, false)]),
    ("lines", &[path_use(0, false, false)]),
    ("exists", &[path_use(0, false, false)]),
    ("readBytes", &[path_use(0, false, false)]),
    ("write", &[path_use(0, true, false)]),
    ("append", &[path_use(0, true, false)]),
    ("delete", &[path_use(0, true, false)]),
    ("writeBytes", &[path_use(0, true, false)]),
    ("list", &[path_use(0, false, true)]),
    ("isFolder", &[path_use(0, false, true)]),
    ("makeFolder", &[path_use(0, true, true)]),
    ("size", &[path_use(0, false, false)]),
    // The file read is `from`, the file written is `to`.
    (
        "copy",
        &[path_use(0, false, false), path_use(1, true, false)],
    ),
];

/// Every BLD012 and BLD013 error in the user's code of `program`.
pub fn check(program: &TastProgram, folders: &[ProjectFolder]) -> Vec<CompilerError> {
    let mut errors = Vec::new();
    walk_program(program, &mut |e| {
        if !crate::ast::is_user_source_location(&e.location) {
            return true;
        }
        let (function, arguments) = match &e.kind {
            TastExpressionKind::FunctionCall {
                function,
                arguments,
                ..
            } => match &function.kind {
                TastExpressionKind::Variable { name, .. } => {
                    (name.strip_prefix("file.").map(str::to_string), arguments)
                }
                _ => (None, arguments),
            },
            TastExpressionKind::MethodCall {
                receiver,
                method_name,
                arguments,
                ..
            } => match &receiver.kind {
                TastExpressionKind::Variable { name, .. } if name == "file" => {
                    (Some(method_name.clone()), arguments)
                }
                _ => (None, arguments),
            },
            _ => return true,
        };
        let Some(function) = function else {
            return true;
        };
        let Some((_, uses)) = FILE_FUNCTIONS.iter().find(|(n, _)| *n == function) else {
            return true;
        };
        for path_use in *uses {
            let Some(argument) = arguments.get(path_use.index) else {
                continue;
            };
            let TastExpressionKind::Literal {
                value: TastLiteral::String(path),
                ..
            } = &argument.kind
            else {
                continue;
            };
            let problem = if path_use.folder_itself {
                ProjectFolder::check_literal_folder_path(folders, path, path_use.writes)
            } else {
                ProjectFolder::check_literal_path(folders, path, path_use.writes)
            };
            match problem {
                None => {}
                Some(PathProblem::OutsideFolders) => {
                    errors.push(CompilerError::semantic_error_with_code(
                        ProjectFolder::outside_folders_message(folders, path),
                        Some("Start the path with a folder name, for example `data/notes.txt`.".to_string()),
                        Some(argument.location.clone()),
                        "BLD012",
                    ))
                }
                Some(PathProblem::ReadOnly(folder)) => {
                    errors.push(CompilerError::semantic_error_with_code(
                        ProjectFolder::read_only_message(path, &folder),
                        Some("Remove `read-only` from the folder in the manifest, or write to another folder.".to_string()),
                        Some(argument.location.clone()),
                        "BLD013",
                    ))
                }
            }
        }
        true
    });
    errors
}
