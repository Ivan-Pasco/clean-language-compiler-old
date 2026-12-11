//! plugin-contract.md §5.4: a failed expansion points at the user's block
//! (Ivan-Pasco/clean-language-compiler-old#72).

mod plugin_fixture;

use plugin_fixture::{install_plugin, text, Project};

#[test]
fn expansion_failure_points_at_the_users_block() {
    let p = Project::new();
    install_plugin(p.home.path(), "acme.greet", &["greet"], "@@@ not clean", "");
    p.write(
        "greet5.cln",
        "libraries: acme.greet\n\nstart:\n\tprint(\"a\")\n\ngreet:\n\thello\n",
    );
    let out = p.compile("greet5.cln");
    let all = text(&out);
    assert!(!out.status.success(), "{}", all);
    assert!(
        // Updated: convergence decision 2.2 — the one-line `libraries:`
        // replaces the two-line `plugins:` block, so the block is on line 6.
        all.contains("greet5.cln:6:1"),
        "the diagnostic must point at the greet: block (line 6): {}",
        all
    );
    assert!(
        !all.contains("greet5.cln:1:1"),
        "the diagnostic must not fall back to line 1: {}",
        all
    );
    assert!(
        !all.contains("SYN001"),
        "the user's syntax is not what failed: {}",
        all
    );
    assert!(
        all.contains("PLUGIN003"),
        "a plugin that fails to expand a block is PLUGIN003: {}",
        all
    );
}

/// plugin-contract.md §5.4: a type error in the code a v1 plugin generated
/// is located at the user's block, not at `<plugin:acme.greet>:<line>:<col>`
/// (Ivan-Pasco/clean-language-compiler-old#178).
#[test]
fn type_error_in_v1_output_points_at_the_users_block() {
    let p = Project::new();
    install_plugin(
        p.home.path(),
        "acme.greet",
        &["greet"],
        "functions:\n\tvoid hello()\n\t\tinteger x = \"a\"\n\t\tprint(x)\n",
        "",
    );
    p.write(
        "greet6.cln",
        "libraries: acme.greet\n\nstart:\n\tprint(\"a\")\n\ngreet:\n\thello\n",
    );
    let out = p.compile("greet6.cln");
    let all = text(&out);
    assert!(!out.status.success(), "{}", all);
    assert!(
        all.contains("greet6.cln:6:1"),
        "the type error must point at the greet: block (line 6): {}",
        all
    );
    assert!(
        !all.contains("<plugin:acme.greet"),
        "the location must not be the generated source: {}",
        all
    );
    assert!(
        all.contains("plugin 'acme.greet' generated for this block"),
        "the diagnostic must say the code came from the plugin: {}",
        all
    );
}
