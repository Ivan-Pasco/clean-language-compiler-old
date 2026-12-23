//! Named folders at run time, for the test runner (`wasmtime_runner`, which
//! runs `cln test` builds).
//!
//! A program's `file.*` paths are `<folder>/<rest>` (stdlib/core.md "File
//! Module", decision 05). The compiler writes the folders into the program as
//! the `clean:folders` section ([`crate::compilation::folders`]); the runner
//! reads that section and keeps every file call inside the listed folders,
//! the same way clean-server and clean-runner do:
//!
//! - no section: the default list, one writable folder `data`;
//! - a section that cannot be read: no folders, so every file call fails;
//! - a folder lives at `CLEAN_FOLDER_<NAME>` when set (for `data` also
//!   `FRAME_STORAGE_ROOT`, then `CLEAN_FS_WRITE_ROOT`), else at its path
//!   from the current folder;
//! - `..`, an absolute path, a first part that names no folder, or a link
//!   that leads outside the folder is `not inside a named folder`; a write
//!   to a read-only folder is `folder <name> is read-only`.

use std::path::{Component, Path, PathBuf};

use crate::compilation::folders::{
    ProjectFolder, DEFAULT_FOLDER, FOLDERS_SECTION, FOLDERS_SECTION_VERSION,
};

/// Whether a file call only reads, or changes the folder (write, append,
/// delete). A changing call is refused in a read-only folder and creates a
/// writable folder on first use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Read,
    Write,
}

/// Why a file call failed: the short reason `file_last_error` returns
/// (stdlib/core.md, "The `<reason>` is a short text").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFailure(String);

impl FileFailure {
    fn outside() -> Self {
        FileFailure("not inside a named folder".to_string())
    }

    fn invalid_path() -> Self {
        FileFailure("invalid path".to_string())
    }

    /// The text a program sees after `cannot read the file <path>: `.
    pub fn reason(&self) -> &str {
        &self.0
    }

    /// True when the failure is a missing file or folder.
    pub fn is_missing(&self) -> bool {
        self.0 == "no file"
    }

    /// The reason for an I/O error.
    pub fn from_io(error: &std::io::Error) -> Self {
        use std::io::ErrorKind;
        let reason = match error.kind() {
            ErrorKind::NotFound => "no file".to_string(),
            ErrorKind::PermissionDenied => "permission denied".to_string(),
            ErrorKind::NotADirectory => "not a folder".to_string(),
            ErrorKind::StorageFull => "disk full".to_string(),
            ErrorKind::InvalidData => "not text".to_string(),
            _ => format!("io: {error}"),
        };
        FileFailure(reason)
    }
}

/// The folders of a compiled program, from its `clean:folders` section.
pub fn folders_of_module(wasm: &[u8]) -> Vec<ProjectFolder> {
    let mut section = None;
    for payload in wasmparser::Parser::new(0).parse_all(wasm) {
        match payload {
            Ok(wasmparser::Payload::CustomSection(reader)) if reader.name() == FOLDERS_SECTION => {
                section = Some(reader.data());
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    match section {
        None => ProjectFolder::default_list(),
        Some(bytes) => parse_section(bytes).unwrap_or_else(|reason| {
            eprintln!("clean:folders section is not usable ({reason}): every file call will fail");
            Vec::new()
        }),
    }
}

/// Read a `clean:folders` payload: `{"version": 1, "folders": [{"name",
/// "path", "readOnly"}, ...]}`.
pub fn parse_section(bytes: &[u8]) -> Result<Vec<ProjectFolder>, String> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| format!("invalid JSON: {e}"))?;
    let version = value.get("version").and_then(serde_json::Value::as_u64);
    if version != Some(u64::from(FOLDERS_SECTION_VERSION)) {
        return Err(format!("unsupported version {version:?}"));
    }
    let entries = value
        .get("folders")
        .and_then(serde_json::Value::as_array)
        .ok_or("no folders list")?;
    let mut folders: Vec<ProjectFolder> = Vec::with_capacity(entries.len());
    for entry in entries {
        let text = |key: &str| entry.get(key).and_then(serde_json::Value::as_str);
        let (Some(name), Some(path)) = (text("name"), text("path")) else {
            return Err("a folder without a name or a path".to_string());
        };
        let one_word = !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
        if !one_word {
            return Err(format!("folder name {name:?} is not one lowercase word"));
        }
        if path.is_empty() {
            return Err(format!("folder {name} has an empty path"));
        }
        if folders.iter().any(|f| f.name == name) {
            return Err(format!("folder {name} is listed twice"));
        }
        let read_only = entry
            .get("readOnly")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        folders.push(ProjectFolder {
            name: name.to_string(),
            path: path.to_string(),
            read_only,
        });
    }
    Ok(folders)
}

/// Where `folder` is on disk.
pub fn folder_location(folder: &ProjectFolder) -> PathBuf {
    let moved = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let own = format!("CLEAN_FOLDER_{}", folder.name.to_ascii_uppercase());
    if let Some(place) = moved(&own) {
        return PathBuf::from(place);
    }
    if folder.name == DEFAULT_FOLDER {
        if let Some(place) = moved("FRAME_STORAGE_ROOT").or_else(|| moved("CLEAN_FS_WRITE_ROOT")) {
            return PathBuf::from(place);
        }
    }
    PathBuf::from(&folder.path)
}

/// The file `path` names inside `folders`. `rest_required` is false for the
/// calls that also take a bare folder name (`file.exists("data")`).
pub fn resolve(
    folders: &[ProjectFolder],
    path: &str,
    access: Access,
    rest_required: bool,
) -> Result<PathBuf, FileFailure> {
    if path.is_empty() || path.contains('\0') {
        return Err(FileFailure::invalid_path());
    }
    let absolute = path.starts_with('/')
        || path.starts_with('\\')
        || Path::new(path).is_absolute()
        || matches!(
            Path::new(path).components().next(),
            Some(Component::Prefix(_) | Component::RootDir)
        );
    if absolute {
        return Err(FileFailure::outside());
    }
    let mut parts = path.split(['/', '\\']);
    let name = parts.next().unwrap_or("");
    let mut rest = PathBuf::new();
    for part in parts {
        match part {
            "" | "." => {}
            ".." => return Err(FileFailure::outside()),
            other => rest.push(other),
        }
    }
    let folder = folders
        .iter()
        .find(|f| f.name == name)
        .ok_or_else(FileFailure::outside)?;
    if rest_required && rest.as_os_str().is_empty() {
        return Err(FileFailure::invalid_path());
    }
    if access == Access::Write && folder.read_only {
        return Err(FileFailure(format!("folder {} is read-only", folder.name)));
    }
    let root = folder_location(folder);
    if access == Access::Write {
        std::fs::create_dir_all(&root).map_err(|e| FileFailure::from_io(&e))?;
    }
    let root = root.canonicalize().map_err(|e| FileFailure::from_io(&e))?;

    // A link on the way that points nowhere cannot be followed, so a write
    // through it would create a file wherever it points: refused.
    let mut walked = root.clone();
    for part in rest.components() {
        walked.push(part);
        let is_link = std::fs::symlink_metadata(&walked)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        if is_link && walked.canonicalize().is_err() {
            return Err(FileFailure::outside());
        }
    }
    let target = canonical_or_parent(&root.join(&rest)).ok_or_else(FileFailure::invalid_path)?;
    if !target.starts_with(&root) {
        return Err(FileFailure::outside());
    }
    Ok(target)
}

/// `path` with its links followed, also when its last parts do not exist
/// yet: the longest part that exists is followed, the rest is added back.
fn canonical_or_parent(path: &Path) -> Option<PathBuf> {
    let mut missing = Vec::new();
    let mut cursor = path;
    loop {
        if let Ok(found) = cursor.canonicalize() {
            let mut out = found;
            for part in missing.iter().rev() {
                out.push(part);
            }
            return Some(out);
        }
        missing.push(cursor.file_name()?);
        cursor = cursor.parent()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, path: &Path, read_only: bool) -> ProjectFolder {
        ProjectFolder {
            name: name.to_string(),
            path: path.to_string_lossy().into_owned(),
            read_only,
        }
    }

    #[test]
    fn a_path_resolves_inside_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("x.txt"), "hi").unwrap();
        let folders = vec![folder("here", dir.path(), false)];
        let found = resolve(&folders, "here/x.txt", Access::Read, true).unwrap();
        assert_eq!(found, dir.path().canonicalize().unwrap().join("x.txt"));
    }

    #[test]
    fn paths_that_leave_the_folders_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let folders = vec![folder("here", dir.path(), false)];
        for path in ["here/../x.txt", "/etc/passwd", "other/x.txt", "../x.txt"] {
            let failure = resolve(&folders, path, Access::Read, true).unwrap_err();
            assert_eq!(failure.reason(), "not inside a named folder", "{path}");
        }
        let failure = resolve(&folders, "here", Access::Read, true).unwrap_err();
        assert_eq!(failure.reason(), "invalid path");
    }

    #[test]
    fn a_write_to_a_read_only_folder_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let folders = vec![folder("config", dir.path(), true)];
        let failure = resolve(&folders, "config/a.txt", Access::Write, true).unwrap_err();
        assert_eq!(failure.reason(), "folder config is read-only");
        assert!(resolve(&folders, "config/a.txt", Access::Read, true).is_ok());
    }

    #[test]
    fn the_section_gives_the_folders_and_a_bad_one_gives_none() {
        let list = vec![
            ProjectFolder {
                name: "uploads".to_string(),
                path: "data/uploads".to_string(),
                read_only: false,
            },
            ProjectFolder {
                name: "config".to_string(),
                path: "config".to_string(),
                read_only: true,
            },
        ];
        let json = ProjectFolder::section_json(&list);
        assert_eq!(parse_section(json.as_bytes()).unwrap(), list);
        assert!(parse_section(b"{\"version\":2,\"folders\":[]}").is_err());
        assert!(parse_section(b"not json").is_err());
    }
}
