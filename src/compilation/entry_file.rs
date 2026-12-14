//! Running a compile from source text: the multi-file pipeline needs an
//! entry file on disk, so source that is not already on disk is written to a
//! scratch copy, and diagnostics are mapped back to the caller's path.

use crate::error::CompilerError;

thread_local! {
    /// While a library compile runs from a scratch copy of its source (see
    /// [`with_entry_file`]): the scratch directory (as written and
    /// canonicalized) and the directory of the path the caller asked for.
    static ENTRY_PATH_ALIAS: std::cell::RefCell<Option<(Vec<std::path::PathBuf>, std::path::PathBuf)>> =
        const { std::cell::RefCell::new(None) };
}

/// Rewrite diagnostic locations that point into the scratch copy of a
/// library compile's source back to the caller's path, so warnings and
/// errors name the file the caller gave instead of a temp directory.
pub(crate) fn remap_entry_paths(diagnostics: &mut [CompilerError]) {
    ENTRY_PATH_ALIAS.with(|alias| {
        let alias = alias.borrow();
        let Some((scratch_dirs, display_dir)) = alias.as_ref() else {
            return;
        };
        for diagnostic in diagnostics.iter_mut() {
            let Some(location) = diagnostic.location_mut() else {
                continue;
            };
            let file = std::path::Path::new(&location.file);
            if let Some(rest) = scratch_dirs.iter().find_map(|d| file.strip_prefix(d).ok()) {
                location.file = display_dir.join(rest).to_string_lossy().into_owned();
            }
        }
    });
}

/// The file `path` stands for: a file of the scratch copy that an editor
/// buffer or a `cln migrate` pass compiles from is the caller's file, so
/// imports resolve from the project the caller's file is in.
pub(crate) fn real_path(path: &std::path::Path) -> std::path::PathBuf {
    ENTRY_PATH_ALIAS.with(|alias| {
        let alias = alias.borrow();
        if let Some((scratch_dirs, display_dir)) = alias.as_ref() {
            if let Some(rest) = scratch_dirs.iter().find_map(|d| path.strip_prefix(d).ok()) {
                let dir = if display_dir.as_os_str().is_empty() {
                    std::path::PathBuf::from(".")
                } else {
                    display_dir.clone()
                };
                return dir.join(rest);
            }
        }
        path.to_path_buf()
    })
}

/// Run `run` on an on-disk entry file holding `source`.
///
/// The multi-file pipeline discovers modules and runs plugin lifecycle hooks
/// from a real entry file. When `file_path` already holds `source` verbatim
/// it is used directly; otherwise the source is written to a scratch
/// directory under the same file name (so file-name-based plugin behaviour
/// is preserved) and removed afterwards. Diagnostics produced from the
/// scratch copy name `file_path`, not the scratch directory.
pub(crate) fn with_entry_file<T>(
    source: &str,
    file_path: &str,
    run: impl FnOnce(&std::path::Path, Vec<std::path::PathBuf>) -> Result<T, Vec<CompilerError>>,
) -> Result<T, Vec<CompilerError>> {
    let requested_path = std::path::Path::new(file_path);
    let existing_matches = std::fs::read_to_string(requested_path)
        .map(|existing| existing == source)
        .unwrap_or(false);
    if existing_matches {
        let parent = requested_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| std::path::PathBuf::from("."));
        return run(requested_path, vec![parent]);
    }

    let file_name = requested_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "main.cln".to_string());
    let scratch = tempfile::Builder::new()
        .prefix("cln_library_entry_")
        .tempdir()
        .map_err(|e| {
            vec![CompilerError::io_error(
                format!("failed to create library entry scratch dir: {}", e),
                None,
                None,
            )]
        })?;
    let entry = scratch.path().join(file_name);
    std::fs::write(&entry, source).map_err(|e| {
        vec![CompilerError::io_error(
            format!("failed to write library entry source: {}", e),
            None,
            None,
        )]
    })?;
    let mut scratch_dirs = vec![scratch.path().to_path_buf()];
    if let Ok(canonical) = scratch.path().canonicalize() {
        scratch_dirs.push(canonical);
    }
    let display_dir = requested_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    let previous = ENTRY_PATH_ALIAS.with(|a| a.replace(Some((scratch_dirs, display_dir))));
    // Imports still resolve from the file's own folder.
    let mut search_paths = vec![scratch.path().to_path_buf()];
    if let Some(parent) = requested_path.parent().filter(|p| p.is_dir()) {
        search_paths.push(parent.to_path_buf());
    }
    let result = run(&entry, search_paths).map_err(|mut errors| {
        remap_entry_paths(&mut errors);
        errors
    });
    ENTRY_PATH_ALIAS.with(|a| *a.borrow_mut() = previous);
    result
}
