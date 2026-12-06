//! compiler-old #141: plugin `assemble` hooks also run for a single-file
//! build (an entry file without a `package:` manifest).
//!
//! Contract: `foundation/spec/framework/contracts/assemble.md` section 3.
//! `source_files` is the entry file plus every module it imports, and
//! `project_root` / `manifest_dir` are the entry file's directory.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use clean_language_compiler::ast::Statement;
use clean_language_compiler::compilation::{MultiFileCompiler, MultiFileCompilerConfig};
use clean_language_compiler::plugins::plugin_abi::{AssembleInput, AssembleOutput};
use clean_language_compiler::plugins::{
    FrameworkBlock, FrameworkPlugin, PluginRegistry, PluginResult,
};

#[derive(Default, Debug)]
struct Seen {
    paths: Vec<String>,
    project_root: String,
    manifest_dir: String,
    calls: usize,
}

struct RecorderPlugin {
    seen: Arc<Mutex<Seen>>,
}

impl FrameworkPlugin for RecorderPlugin {
    fn name(&self) -> &'static str {
        "test.recorder"
    }

    fn handles(&self) -> &'static [&'static str] {
        &["__test_recorder_block__"]
    }

    fn expand(&self, _block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
        Ok(Vec::new())
    }

    fn assemble(&self, input: &AssembleInput) -> PluginResult<AssembleOutput> {
        let mut seen = self.seen.lock().expect("poisoned lock");
        seen.calls += 1;
        seen.paths = input.source_files.iter().map(|f| f.path.clone()).collect();
        seen.project_root = input.project_root.clone();
        seen.manifest_dir = input.manifest_dir.clone();
        Ok(AssembleOutput::default())
    }
}

fn canonical(path: &str) -> PathBuf {
    PathBuf::from(path)
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from(path))
}

#[test]
fn assemble_runs_for_a_single_file_build_with_its_imports() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().canonicalize().expect("canonical root");

    std::fs::write(
        root.join("helpers.cln"),
        "functions:\n\tinteger twice(integer n)\n\t\treturn n * 2\n",
    )
    .expect("write helpers");
    std::fs::write(
        root.join("main.cln"),
        "import:\n\thelpers\n\nstart:\n\tprint(twice(2))\n",
    )
    .expect("write main");

    let seen = Arc::new(Mutex::new(Seen::default()));
    let registry = PluginRegistry::builder()
        .add(RecorderPlugin {
            seen: Arc::clone(&seen),
        })
        .build()
        .expect("register mock plugin");
    let config = MultiFileCompilerConfig::default().with_plugin_registry(Arc::new(registry));
    let compiler = MultiFileCompiler::with_config(config);

    let result = compiler.build_from_file(root.join("main.cln"));
    assert!(result.is_ok(), "{:?}", result.err());

    let seen = seen.lock().expect("poisoned lock");
    assert_eq!(seen.calls, 1, "assemble must run once: {:?}", *seen);
    let paths: Vec<PathBuf> = seen.paths.iter().map(|p| canonical(p)).collect();
    assert!(
        paths.contains(&root.join("main.cln")),
        "source_files must hold the entry file: {:?}",
        *seen
    );
    assert!(
        paths.contains(&root.join("helpers.cln")),
        "source_files must hold the imported module: {:?}",
        *seen
    );
    assert_eq!(canonical(&seen.project_root), root);
    assert_eq!(canonical(&seen.manifest_dir), root);
}
