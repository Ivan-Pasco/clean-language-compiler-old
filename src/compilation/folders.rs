//! Named folders (convergence decision 05, "file access"): the folders a
//! program's `file.*` calls may use.
//!
//! The package manifest lists them under `folders:`, one per line, as a name,
//! a path from the project root in quotes, and `read-only` when the program
//! may only read there:
//!
//! ```text
//! package: PhotoApp
//!     folders:
//!         uploads: "data/uploads"
//!         config: "config" read-only
//! ```
//!
//! With no list (or no manifest) the program has one writable folder, `data`.
//! The compiler writes the list into the program as the `clean:folders`
//! custom section (contract C1) and checks literal `file.*` paths against it
//! (BLD012, BLD013). Every entry is validated here (BLD014).

use crate::ast::SourceLocation;
use crate::error::{CompilerError, ErrorContext, ErrorType};

/// Name of the WASM custom section that carries the folder list.
pub const FOLDERS_SECTION: &str = "clean:folders";

/// Version of the `clean:folders` JSON document.
pub const FOLDERS_SECTION_VERSION: u32 = 1;

/// Name of the folder a program has when its manifest lists none.
pub const DEFAULT_FOLDER: &str = "data";

/// One named folder of a program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFolder {
    /// One lowercase word; the first part of every path into the folder.
    pub name: String,
    /// The folder's place on disk, relative to the project root.
    pub path: String,
    /// True when the program may only read here.
    pub read_only: bool,
}

/// What is wrong with a literal path given to a `file.*` function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathProblem {
    /// BLD012: the path does not start with a named folder (or is absolute,
    /// or climbs out with `..`).
    OutsideFolders,
    /// BLD013: the path is in this read-only folder and the call writes.
    ReadOnly(String),
}

impl ProjectFolder {
    /// The list of a program with no `folders:` entry: `data`, writable.
    pub fn default_list() -> Vec<ProjectFolder> {
        vec![ProjectFolder {
            name: DEFAULT_FOLDER.to_string(),
            path: DEFAULT_FOLDER.to_string(),
            read_only: false,
        }]
    }

    /// The `clean:folders` section's payload (contract C1): UTF-8 JSON
    /// `{"version": 1, "folders": [{"name", "path", "readOnly"}, ...]}`.
    pub fn section_json(folders: &[ProjectFolder]) -> String {
        let text = |value: &str| serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into());
        let entries: Vec<String> = folders
            .iter()
            .map(|f| {
                format!(
                    "{{\"name\":{},\"path\":{},\"readOnly\":{}}}",
                    text(&f.name),
                    text(&f.path),
                    f.read_only
                )
            })
            .collect();
        format!(
            "{{\"version\":{},\"folders\":[{}]}}",
            FOLDERS_SECTION_VERSION,
            entries.join(",")
        )
    }

    /// Judge a literal path given to a `file.*` function. `writes` is true
    /// for `file.write`, `file.writeBytes`, `file.append` and `file.delete`.
    /// `None` when the path is inside a writable (or, for a read, any) folder.
    pub fn check_literal_path(
        folders: &[ProjectFolder],
        path: &str,
        writes: bool,
    ) -> Option<PathProblem> {
        let absolute = path.starts_with('/')
            || path.starts_with('\\')
            || path.as_bytes().get(1) == Some(&b':');
        if absolute || path.contains('\0') || path.split(['/', '\\']).any(|part| part == "..") {
            return Some(PathProblem::OutsideFolders);
        }
        let Some((first, rest)) = path.split_once('/') else {
            return Some(PathProblem::OutsideFolders);
        };
        if rest.is_empty() {
            return Some(PathProblem::OutsideFolders);
        }
        match folders.iter().find(|f| f.name == first) {
            None => Some(PathProblem::OutsideFolders),
            Some(folder) if writes && folder.read_only => {
                Some(PathProblem::ReadOnly(folder.name.clone()))
            }
            Some(_) => None,
        }
    }

    /// Judge a literal path given to a `file.*` function that also accepts a
    /// bare folder name (`file.list("data")`, `file.isFolder("data")`,
    /// `file.makeFolder("data")`: the call is on the folder itself). Any other
    /// path is judged by [`check_literal_path`](Self::check_literal_path).
    pub fn check_literal_folder_path(
        folders: &[ProjectFolder],
        path: &str,
        writes: bool,
    ) -> Option<PathProblem> {
        if !path.contains(['/', '\\', '\0']) {
            if let Some(folder) = folders.iter().find(|f| f.name == path) {
                return if writes && folder.read_only {
                    Some(PathProblem::ReadOnly(folder.name.clone()))
                } else {
                    None
                };
            }
        }
        Self::check_literal_path(folders, path, writes)
    }

    /// The BLD012 message.
    pub fn outside_folders_message(folders: &[ProjectFolder], path: &str) -> String {
        let names: Vec<String> = folders.iter().map(|f| format!("`{}`", f.name)).collect();
        let names = if names.is_empty() {
            "(no folder is named in the manifest)".to_string()
        } else {
            names.join(", ")
        };
        format!(
            "`{path}` is not inside a named folder: start it with one of {names} \
             (folders are listed in the package manifest)"
        )
    }

    /// The BLD013 message.
    pub fn read_only_message(path: &str, folder: &str) -> String {
        format!("`{path}` is in the read-only folder `{folder}`")
    }
}

/// Parse and validate the `folders:` list of a package manifest.
///
/// `source` is the manifest text and `file` the name shown in diagnostics.
/// `Ok(default list)` when the manifest has no `folders:` line; every
/// invalid entry is a BLD014 error.
pub fn parse_manifest_folders(
    source: &str,
    file: &str,
) -> Result<Vec<ProjectFolder>, Vec<CompilerError>> {
    let lines: Vec<(usize, &str)> = source.lines().enumerate().collect();
    let indent_of = |line: &str| line.len() - line.trim_start_matches([' ', '\t']).len();

    let Some(header) = lines
        .iter()
        .position(|(_, raw)| indent_of(raw) > 0 && without_comment(raw).trim() == "folders:")
    else {
        return Ok(ProjectFolder::default_list());
    };
    let header_indent = indent_of(lines[header].1);

    let mut folders: Vec<ProjectFolder> = Vec::new();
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
                errors.push(invalid_folder(name, &reason, at));
            }
            Ok(folder) => {
                let problems = entry_problems(&folder, &folders);
                if problems.is_empty() {
                    folders.push(folder);
                } else {
                    for reason in problems {
                        errors.push(invalid_folder(&folder.name, reason, at.clone()));
                    }
                }
            }
        }
    }
    if errors.is_empty() {
        Ok(folders)
    } else {
        Err(errors)
    }
}

const MALFORMED_LINE: &str =
    "write the line as `name: \"path\"`, with `read-only` after the path for a folder the program only reads";

/// `name: "path"` or `name: "path" read-only`.
fn parse_entry(entry: &str) -> Result<ProjectFolder, String> {
    let (name, rest) = entry
        .split_once(':')
        .ok_or_else(|| MALFORMED_LINE.to_string())?;
    let rest = rest.trim();
    let after_quote = rest
        .strip_prefix('"')
        .ok_or_else(|| MALFORMED_LINE.to_string())?;
    let (path, tail) = after_quote
        .split_once('"')
        .ok_or_else(|| MALFORMED_LINE.to_string())?;
    let read_only = match tail.trim() {
        "" => false,
        "read-only" => true,
        _ => return Err(MALFORMED_LINE.to_string()),
    };
    Ok(ProjectFolder {
        name: name.trim().to_string(),
        path: path.to_string(),
        read_only,
    })
}

/// Why `folder` cannot join `earlier` (empty when it can).
fn entry_problems(folder: &ProjectFolder, earlier: &[ProjectFolder]) -> Vec<&'static str> {
    let mut problems = Vec::new();
    let mut name_chars = folder.name.chars();
    let is_word = name_chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && name_chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if !is_word {
        problems.push("the name must be one lowercase word");
    } else if earlier.iter().any(|f| f.name == folder.name) {
        problems.push("the name is listed twice");
    }
    let path = folder.path.as_str();
    if path.trim().is_empty() {
        problems.push("the path is empty");
    } else if path.starts_with('/')
        || path.starts_with('\\')
        || path.as_bytes().get(1) == Some(&b':')
    {
        problems.push("the path must be relative to the project, not absolute");
    } else if path.split(['/', '\\']).any(|part| part == "..") || path.contains('\0') {
        problems.push("the path must not contain `..`");
    }
    problems
}

fn invalid_folder(name: &str, reason: &str, location: SourceLocation) -> CompilerError {
    CompilerError::Validation {
        context: Box::new(
            ErrorContext::new(
                format!("Invalid folder `{name}` in `folders:`: {reason}"),
                None,
                ErrorType::Validation,
                Some(location),
            )
            .with_error_code("BLD014")
            .with_suggestion(
                "A folder is `name: \"path\"` with a lowercase name, listed once, and a relative \
                 path without `..`.",
            ),
        ),
    }
}

/// `line` without its `//` comment (a `//` inside quotes is text).
pub(super) fn without_comment(line: &str) -> &str {
    let mut in_quotes = false;
    let bytes = line.as_bytes();
    for (i, byte) in bytes.iter().enumerate() {
        match byte {
            b'"' => in_quotes = !in_quotes,
            b'/' if !in_quotes && bytes.get(i + 1) == Some(&b'/') => return &line[..i],
            _ => {}
        }
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, path: &str, read_only: bool) -> ProjectFolder {
        ProjectFolder {
            name: name.into(),
            path: path.into(),
            read_only,
        }
    }

    #[test]
    fn no_list_is_the_default_data_folder() {
        let list = parse_manifest_folders("package: App\n\tentry: a.cln\n", "main.cln").unwrap();
        assert_eq!(list, ProjectFolder::default_list());
    }

    #[test]
    fn list_replaces_the_default() {
        let src = "package: PhotoApp\n\tversion: \"1.0.0\"\n\tfolders:\n\t\tuploads: \"data/uploads\"\n\t\tconfig: \"config\" read-only // keep\n\n\ttarget: server\n\t\tentry: a.cln\n";
        let list = parse_manifest_folders(src, "main.cln").unwrap();
        assert_eq!(
            list,
            vec![
                folder("uploads", "data/uploads", false),
                folder("config", "config", true)
            ]
        );
    }

    #[test]
    fn section_json_matches_the_contract() {
        let json = ProjectFolder::section_json(&[
            folder("uploads", "data/uploads", false),
            folder("config", "config", true),
        ]);
        assert_eq!(
            json,
            "{\"version\":1,\"folders\":[{\"name\":\"uploads\",\"path\":\"data/uploads\",\"readOnly\":false},{\"name\":\"config\",\"path\":\"config\",\"readOnly\":true}]}"
        );
    }

    #[test]
    fn bad_entries_are_bld014() {
        let src = "package: A\n\tfolders:\n\t\tUp: \"x\"\n\t\ta: \"x\"\n\t\ta: \"y\"\n\t\tb: \"\"\n\t\tc: \"/etc\"\n\t\td: \"../x\"\n\t\te \"x\"\n\t\tf: \"x\" readonly\n";
        let errors = parse_manifest_folders(src, "main.cln").unwrap_err();
        let texts: Vec<String> = errors.iter().map(|e| format!("{e:?} {e}")).collect();
        assert_eq!(errors.len(), 7, "{texts:#?}");
        assert!(texts.iter().all(|t| t.contains("BLD014")), "{texts:#?}");
        assert!(texts[0]
            .contains("Invalid folder `Up` in `folders:`: the name must be one lowercase word"));
        assert!(texts[1].contains("the name is listed twice"));
    }

    #[test]
    fn a_bare_folder_name_is_a_path_for_the_folder_calls() {
        let folders = vec![
            folder("data", "data", false),
            folder("config", "config", true),
        ];
        let check = |p: &str, w: bool| ProjectFolder::check_literal_folder_path(&folders, p, w);
        assert_eq!(check("data", false), None);
        assert_eq!(check("data", true), None);
        assert_eq!(check("config", false), None);
        assert_eq!(
            check("config", true),
            Some(PathProblem::ReadOnly("config".into()))
        );
        assert_eq!(check("data/sub", true), None);
        assert_eq!(
            check("config/sub", true),
            Some(PathProblem::ReadOnly("config".into()))
        );
        for bad in ["other", "data/", "..", "/data", "data/../x", "a.txt"] {
            assert_eq!(
                check(bad, false),
                Some(PathProblem::OutsideFolders),
                "{bad}"
            );
        }
        // The file calls still need a path inside the folder.
        assert_eq!(
            ProjectFolder::check_literal_path(&folders, "data", false),
            Some(PathProblem::OutsideFolders)
        );
    }

    #[test]
    fn literal_paths() {
        let folders = vec![
            folder("data", "data", false),
            folder("config", "config", true),
        ];
        let check = |p: &str, w: bool| ProjectFolder::check_literal_path(&folders, p, w);
        assert_eq!(check("data/a.txt", true), None);
        assert_eq!(check("config/a.txt", false), None);
        assert_eq!(
            check("config/a.txt", true),
            Some(PathProblem::ReadOnly("config".into()))
        );
        for bad in [
            "a.txt",
            "../x",
            "/etc/passwd",
            "data/../x",
            "other/a",
            "data",
            "data/",
        ] {
            assert_eq!(
                check(bad, false),
                Some(PathProblem::OutsideFolders),
                "{bad}"
            );
        }
    }
}
