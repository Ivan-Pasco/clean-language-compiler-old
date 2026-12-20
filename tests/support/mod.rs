//! Shared by the tests that load a plugin compiled from Clean source.

use std::fs;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

/// Build a plugin source the way a plugin's `build.sh` does
/// (`cln compile <source> -o plugin.wasm --target=plugin`) and return the
/// module's bytes, or the compiler's output when the build fails.
pub fn build_plugin_wasm(source_path: &str) -> Result<Vec<u8>, String> {
    static NEXT_BUILD: AtomicUsize = AtomicUsize::new(0);
    let out_dir = std::env::temp_dir().join(format!(
        "cln-plugin-build-{}-{}",
        std::process::id(),
        NEXT_BUILD.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir_all(&out_dir).expect("scratch directory");
    let wasm_path = out_dir.join("plugin.wasm");
    let out = Command::new(env!("CARGO_BIN_EXE_cln"))
        .arg("compile")
        .arg(source_path)
        .arg("-o")
        .arg(&wasm_path)
        .arg("--target=plugin")
        .output()
        .expect("failed to spawn cln");
    let result = if out.status.success() {
        Ok(fs::read(&wasm_path).expect("the build wrote plugin.wasm"))
    } else {
        Err(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    };
    let _ = fs::remove_dir_all(&out_dir);
    result
}
