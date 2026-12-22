//! #196: a bridge function type in `plugin.toml` that names no type stops
//! the plugin from loading with PLUGIN025 (docs/platform/error-codes.md,
//! spec/framework/plugin-contract.md bridge `params` / `returns`), instead of
//! becoming the dynamic type that accepts any argument.

use clean_language_compiler::plugins::WasmPluginLoader;
use tempfile::TempDir;

fn load(bridge_functions: &str) -> Result<(), String> {
    let temp_dir = TempDir::new().unwrap();
    let dir = temp_dir.path().join("typo.lib");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("plugin.toml"),
        format!(
            "[plugin]\nname = \"typo.lib\"\nversion = \"1.0.0\"\n[handles]\nblocks = []\n\
             [language]\ntypes = [{{ name = \"Identity\", description = \"who\" }}]\n\
             [bridge]\nfunctions = [{bridge_functions}]\n"
        ),
    )
    .unwrap();
    let mut loader = WasmPluginLoader::with_plugins_dir(temp_dir.path().to_path_buf()).unwrap();
    loader
        .load_plugins(&["typo.lib".to_string()])
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[test]
fn a_misspelled_parameter_type_is_plugin025() {
    let err = load(r#"{ name = "_typo_echo", params = ["strng"], returns = "string" }"#)
        .expect_err("a misspelled type is refused");
    assert!(err.contains("PLUGIN025"), "{err}");
    assert!(
        err.contains("bridge function `_typo_echo` uses the type `strng`, which is not a type"),
        "{err}"
    );
}

#[test]
fn a_misspelled_return_type_is_plugin025() {
    let err = load(r#"{ name = "_typo_count", params = [], returns = "integr" }"#)
        .expect_err("a misspelled type is refused");
    assert!(err.contains("uses the type `integr`"), "{err}");
}

#[test]
fn built_in_declared_optional_and_collection_types_are_not_plugin025() {
    // A function that is not in function-registry.toml is still refused by
    // the registry check (see clean-language-compiler-old#218); this test is
    // only about the type check, so any other refusal is fine here.
    let result = load(
        r#"{ name = "_typo_who", params = ["string:lp", "integer:i64", "Identity?", "list<Identity>", "pairs<string, any>"], returns = "Identity" }"#,
    );
    if let Err(err) = result {
        assert!(!err.contains("PLUGIN025"), "{err}");
    }
}
