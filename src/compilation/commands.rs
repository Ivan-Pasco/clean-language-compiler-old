//! Named commands (convergence decision 06, "command-line apps"): the
//! programs a command-line program may run with `process.run`.
//!
//! The package manifest lists them under `commands:`, one per line, as a name
//! and the program it starts, in quotes:
//!
//! ```text
//! package: Specs
//!     commands:
//!         git: "git"
//!         cargo: "cargo"
//! ```
//!
//! With no list (or no manifest) the program can run nothing. The compiler
//! writes the list into the program as the `clean:commands` custom section
//! (contract C1) and checks literal command names against it (BLD016). Every
//! entry is validated here (BLD015).

use super::folders::without_comment;
use crate::ast::SourceLocation;
use crate::error::{CompilerError, ErrorContext, ErrorType};

/// Name of the WASM custom section that carries the command list.
pub const COMMANDS_SECTION: &str = "clean:commands";

/// Version of the `clean:commands` JSON document.
pub const COMMANDS_SECTION_VERSION: u32 = 1;

/// One command a program may run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectCommand {
    /// One lowercase word; what the code passes to `process.run`.
    pub name: String,
    /// The program started, found on the `PATH`.
    pub program: String,
}

impl ProjectCommand {
    /// The `clean:commands` section's payload (contract C1): UTF-8 JSON
    /// `{"version": 1, "commands": [{"name", "program"}, ...]}`. An empty
    /// list is `{"version":1,"commands":[]}`.
    pub fn section_json(commands: &[ProjectCommand]) -> String {
        let text = |value: &str| serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into());
        let entries: Vec<String> = commands
            .iter()
            .map(|c| {
                format!(
                    "{{\"name\":{},\"program\":{}}}",
                    text(&c.name),
                    text(&c.program)
                )
            })
            .collect();
        format!(
            "{{\"version\":{},\"commands\":[{}]}}",
            COMMANDS_SECTION_VERSION,
            entries.join(",")
        )
    }

    /// True when `name` is listed in `commands`.
    pub fn is_listed(commands: &[ProjectCommand], name: &str) -> bool {
        commands.iter().any(|c| c.name == name)
    }

    /// The BLD016 message.
    pub fn not_listed_message(name: &str) -> String {
        format!("`{name}` is not a listed command: add it to `commands:` in the package manifest")
    }
}

/// Parse and validate the `commands:` list of a package manifest.
///
/// `source` is the manifest text and `file` the name shown in diagnostics.
/// `Ok(empty list)` when the manifest has no `commands:` line; every invalid
/// entry is a BLD015 error.
pub fn parse_manifest_commands(
    source: &str,
    file: &str,
) -> Result<Vec<ProjectCommand>, Vec<CompilerError>> {
    let lines: Vec<(usize, &str)> = source.lines().enumerate().collect();
    let indent_of = |line: &str| line.len() - line.trim_start_matches([' ', '\t']).len();

    let Some(header) = lines
        .iter()
        .position(|(_, raw)| indent_of(raw) > 0 && without_comment(raw).trim() == "commands:")
    else {
        return Ok(Vec::new());
    };
    let header_indent = indent_of(lines[header].1);

    let mut commands: Vec<ProjectCommand> = Vec::new();
    let mut errors: Vec<CompilerError> = Vec::new();
    for (index, raw) in lines.iter().skip(header + 1) {
        let code = without_comment(raw);
        let entry = code.trim();
        if entry.is_empty() {
            continue;
        }
        if indent_of(raw) <= header_indent {
            break;
        }
        let at = SourceLocation {
            line: index + 1,
            column: indent_of(raw) + 1,
            file: file.to_string(),
            ..Default::default()
        };
        match parse_entry(entry) {
            Err(reason) => {
                let name = entry.split(':').next().unwrap_or(entry).trim();
                errors.push(invalid_command(name, &reason, at));
            }
            Ok(command) => {
                let problems = entry_problems(&command, &commands);
                if problems.is_empty() {
                    commands.push(command);
                } else {
                    for reason in problems {
                        errors.push(invalid_command(&command.name, reason, at.clone()));
                    }
                }
            }
        }
    }
    if errors.is_empty() {
        Ok(commands)
    } else {
        Err(errors)
    }
}

const MALFORMED_LINE: &str = "write the line as `name: \"program\"`";

/// `name: "program"`.
fn parse_entry(entry: &str) -> Result<ProjectCommand, String> {
    let (name, rest) = entry
        .split_once(':')
        .ok_or_else(|| MALFORMED_LINE.to_string())?;
    let after_quote = rest
        .trim()
        .strip_prefix('"')
        .ok_or_else(|| MALFORMED_LINE.to_string())?;
    let (program, tail) = after_quote
        .split_once('"')
        .ok_or_else(|| MALFORMED_LINE.to_string())?;
    if !tail.trim().is_empty() {
        return Err(MALFORMED_LINE.to_string());
    }
    Ok(ProjectCommand {
        name: name.trim().to_string(),
        program: program.to_string(),
    })
}

/// Why `command` cannot join `earlier` (empty when it can).
fn entry_problems(command: &ProjectCommand, earlier: &[ProjectCommand]) -> Vec<&'static str> {
    let mut problems = Vec::new();
    let mut name_chars = command.name.chars();
    let is_word = name_chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && name_chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if !is_word {
        problems.push("the name must be one lowercase word");
    } else if earlier.iter().any(|c| c.name == command.name) {
        problems.push("the name is listed twice");
    }
    if command.program.trim().is_empty() {
        problems.push("the program is empty");
    } else if command.program.chars().any(char::is_whitespace) {
        problems.push("the program must not contain a space");
    }
    problems
}

fn invalid_command(name: &str, reason: &str, location: SourceLocation) -> CompilerError {
    CompilerError::Validation {
        context: Box::new(
            ErrorContext::new(
                format!("Invalid command `{name}` in `commands:`: {reason}"),
                None,
                ErrorType::Validation,
                Some(location),
            )
            .with_error_code("BLD015")
            .with_suggestion(
                "A command is `name: \"program\"` with a lowercase name, listed once, and a \
                 program that is not empty and has no spaces.",
            ),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(name: &str, program: &str) -> ProjectCommand {
        ProjectCommand {
            name: name.into(),
            program: program.into(),
        }
    }

    #[test]
    fn no_list_is_an_empty_list() {
        let list = parse_manifest_commands("package: App\n\tentry: a.cln\n", "main.cln").unwrap();
        assert!(list.is_empty());
    }

    #[test]
    fn a_list_is_read_in_order_and_comments_are_ignored() {
        let src = "package: Specs\n\tversion: \"0.1.0\"\n\tfolders:\n\t\there: \".\"\n\tcommands:\n\t\tgit: \"git\"\n\t\tcargo: \"cargo\" // build tool\n\n\t\ttest2: \"/usr/bin/test\"\n\tentry: a.cln\n";
        let list = parse_manifest_commands(src, "main.cln").unwrap();
        assert_eq!(
            list,
            vec![
                command("git", "git"),
                command("cargo", "cargo"),
                command("test2", "/usr/bin/test")
            ]
        );
    }

    #[test]
    fn the_list_ends_at_the_next_setting() {
        let src = "package: A\n\tcommands:\n\t\tgit: \"git\"\n\tfolders:\n\t\there: \".\"\n";
        let list = parse_manifest_commands(src, "main.cln").unwrap();
        assert_eq!(list, vec![command("git", "git")]);
    }

    #[test]
    fn section_json_matches_the_contract() {
        assert_eq!(
            ProjectCommand::section_json(&[command("git", "git")]),
            "{\"version\":1,\"commands\":[{\"name\":\"git\",\"program\":\"git\"}]}"
        );
        assert_eq!(
            ProjectCommand::section_json(&[]),
            "{\"version\":1,\"commands\":[]}"
        );
        assert_eq!(
            ProjectCommand::section_json(&[command("tool", "C:\\bin\\t\"x")]),
            "{\"version\":1,\"commands\":[{\"name\":\"tool\",\"program\":\"C:\\\\bin\\\\t\\\"x\"}]}"
        );
    }

    #[test]
    fn bad_entries_are_bld015() {
        let src = "package: A\n\tcommands:\n\t\tGit: \"git\"\n\t\ta: \"x\"\n\t\ta: \"y\"\n\t\tb: \"\"\n\t\tc: \"git status\"\n\t\td \"x\"\n\t\te: x\n\t\tf: \"x\" y\n\t\tg: \"a\tb\"\n\t\t1x: \"x\"\n";
        let errors = parse_manifest_commands(src, "main.cln").unwrap_err();
        let texts: Vec<String> = errors.iter().map(|e| format!("{e:?} {e}")).collect();
        assert_eq!(errors.len(), 9, "{texts:#?}");
        assert!(texts.iter().all(|t| t.contains("BLD015")), "{texts:#?}");
        assert!(texts[0]
            .contains("Invalid command `Git` in `commands:`: the name must be one lowercase word"));
        assert!(texts[1].contains("Invalid command `a` in `commands:`: the name is listed twice"));
        assert!(texts[2].contains("Invalid command `b` in `commands:`: the program is empty"));
        assert!(texts[3]
            .contains("Invalid command `c` in `commands:`: the program must not contain a space"));
        assert!(texts[4].contains("write the line as `name: \"program\"`"));
    }

    #[test]
    fn listed_names() {
        let list = vec![command("git", "git")];
        assert!(ProjectCommand::is_listed(&list, "git"));
        assert!(!ProjectCommand::is_listed(&list, "rm"));
        assert!(!ProjectCommand::is_listed(&[], "git"));
        assert_eq!(
            ProjectCommand::not_listed_message("rm"),
            "`rm` is not a listed command: add it to `commands:` in the package manifest"
        );
    }
}
