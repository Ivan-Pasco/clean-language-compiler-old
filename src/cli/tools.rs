//! Finding the companion programs `cln` starts: the Clean server and the
//! WASM runners.

use std::fs;
use std::path::{Path, PathBuf};

/// Locate the `clean-server` binary installed by `cleen`: `~/.cleen/bin/`
/// first, then the newest version under `~/.cleen/server/<version>/`, then
/// `/usr/local/bin`.
pub(crate) fn find_clean_server() -> Result<PathBuf, Box<dyn std::error::Error>> {
    if let Some(cleen) = dirs::home_dir().map(|h| h.join(".cleen")) {
        let bin = cleen
            .join("bin")
            .join(format!("clean-server{}", std::env::consts::EXE_SUFFIX));
        if bin.is_file() {
            return Ok(bin);
        }
        if let Some(found) = newest_versioned_binary(&cleen.join("server"), "clean-server") {
            return Ok(found);
        }
    }
    let system = PathBuf::from("/usr/local/bin/clean-server");
    if system.is_file() {
        return Ok(system);
    }
    Err("clean-server not found in ~/.cleen/bin, ~/.cleen/server/<version>/ or /usr/local/bin. Install it with: cleen server install".into())
}

/// `<base>/<version>/<binary>` for the highest semver `<version>` directory
/// that contains the binary.
fn newest_versioned_binary(base: &Path, binary: &str) -> Option<PathBuf> {
    let parse = |s: &str| -> (u32, u32, u32) {
        let mut parts = s.trim_start_matches('v').split('.');
        let mut next = || parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        (next(), next(), next())
    };
    let mut versions: Vec<String> = fs::read_dir(base)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    versions.sort_by_key(|v| std::cmp::Reverse(parse(v)));
    let exe = format!("{binary}{}", std::env::consts::EXE_SUFFIX);
    versions
        .iter()
        .map(|ver| base.join(ver).join(&exe))
        .find(|p| p.is_file())
}

/// Locate the `wasmtime_runner` binary that ships with `cln`.
///
/// Looked up next to the `cln` binary — both as invoked and with symlinks
/// resolved, since `~/.cleen/bin/cln` links into `~/.cleen/versions/<v>/`
/// where the runner lives — then on PATH.
pub(crate) fn find_wasmtime_runner() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let name = if cfg!(windows) {
        "wasmtime_runner.exe"
    } else {
        "wasmtime_runner"
    };
    let exe = std::env::current_exe().ok();
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(exe) = &exe {
        if let Some(dir) = exe.canonicalize().ok().as_deref().and_then(Path::parent) {
            dirs.push(dir.to_path_buf());
        }
        if let Some(dir) = exe.parent() {
            dirs.push(dir.to_path_buf());
        }
    }
    if let Some(candidate) = dirs.iter().map(|d| d.join(name)).find(|c| c.is_file()) {
        return Ok(candidate);
    }

    if std::process::Command::new("wasmtime_runner")
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .is_some()
    {
        return Ok(PathBuf::from("wasmtime_runner"));
    }

    let searched = dirs
        .iter()
        .map(|d| d.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "wasmtime_runner not found (looked in {searched} and on PATH). `cln test` needs it to run \
         tests and report failures; it ships with the compiler, so reinstall it with `cleen install <version>`"
    )
    .into())
}

fn find_clean_runner() -> Result<String, Box<dyn std::error::Error>> {
    // 1. cleen-managed location: ~/.cleen/clean-runner/<version>/clean-runner (highest semver)
    if let Some(base) = dirs::home_dir().map(|h| h.join(".cleen").join("clean-runner")) {
        if let Some(found) = newest_versioned_binary(&base, "clean-runner") {
            return Ok(found.to_string_lossy().into_owned());
        }
    }

    // 2. Fall back to PATH
    if std::process::Command::new("clean-runner")
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .is_some()
    {
        return Ok("clean-runner".to_string());
    }

    Err("clean-runner not found under ~/.cleen/clean-runner/<version>/ or on PATH".into())
}

/// The exit status of the program that `cln run` ran, when it is not 0.
/// `cln` ends with the same status (decision 06).
#[derive(Debug)]
pub(crate) struct RunnerExit(pub(crate) i32);

impl std::fmt::Display for RunnerExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "clean-runner exited with code {}", self.0)
    }
}

impl std::error::Error for RunnerExit {}

/// Run `wasm_path` with clean-runner, giving it the command `words`.
/// A non-zero exit status is returned as a [`RunnerExit`]; a runner killed by
/// a signal counts as 1.
pub(crate) fn execute_via_clean_runner(
    wasm_path: &str,
    words: &[String],
    debug: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let runner = find_clean_runner()?;
    if debug {
        eprintln!("[debug] runner: {runner}");
    }
    let status = std::process::Command::new(&runner)
        .arg(wasm_path)
        .args(words)
        .status()
        .map_err(|e| format!("Failed to launch clean-runner '{runner}': {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(Box::new(RunnerExit(status.code().unwrap_or(1))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newest_versioned_binary_picks_highest_semver() {
        let dir = tempfile::tempdir().unwrap();
        for ver in ["1.9.9", "1.10.2", "1.10.10", "0.99.0"] {
            let d = dir.path().join(ver);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("clean-server"), "").unwrap();
        }
        // A newer version directory without the binary is skipped.
        fs::create_dir_all(dir.path().join("2.0.0")).unwrap();
        assert_eq!(
            newest_versioned_binary(dir.path(), "clean-server"),
            Some(dir.path().join("1.10.10").join("clean-server"))
        );
        assert_eq!(
            newest_versioned_binary(&dir.path().join("missing"), "x"),
            None
        );
    }
}
