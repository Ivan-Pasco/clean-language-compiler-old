//! The raw `jwt.*` functions were removed from application code (convergence
//! decision 04-libraries AUT-30): tokens are issued and verified by the auth
//! library (`auth.jwt.issue`, `auth.jwt.verify`), which holds the secret.
//! A call to `jwt.sign` / `jwt.verify` / `jwt.decode` is FUNC001 naming the
//! form to write.
//!
//! Updated: convergence decision 04-libraries AUT-30 — this test used to
//! check that the raw `jwt.*` builtins compiled without a plugin.

use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn compile_errors(source: &str) -> String {
    let dir = std::env::temp_dir().join(format!(
        "clean_jwt_builtin_{}_{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    let entry = dir.join("main.cln");
    fs::write(&entry, source).expect("write source");
    let result = clean_language_compiler::compile_multi_file_with_memory_tier(
        &entry,
        vec![dir.clone()],
        0,
        None,
        clean_language_compiler::MemoryTier::Standard,
        false,
    );
    let _ = fs::remove_dir_all(&dir);
    match result {
        Ok(_) => panic!("removed jwt.* / crypto.* names must not compile"),
        Err(errors) => errors
            .iter()
            .map(|e| format!("{e}"))
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

#[test]
fn raw_jwt_functions_are_removed() {
    let errors = compile_errors(
        "start:\n\tstring token = jwt.sign(\"\\{\\}\", \"secret\", \"HS256\")\n\tprint(token)\n",
    );
    assert!(
        errors.contains("`jwt.sign` was removed: write auth.jwt.issue"),
        "{errors}"
    );
    let errors = compile_errors("start:\n\tprint(jwt.decode(\"a.b.c\"))\n");
    assert!(
        errors.contains("`jwt.decode` was removed: write auth.jwt.verify(token)"),
        "{errors}"
    );
}

/// Decision AUT-20: one name per operation — passwords are hashed with
/// `auth.hashPassword` / checked with `auth.verifyPassword`.
#[test]
fn crypto_password_functions_are_removed() {
    let errors = compile_errors("start:\n\tprint(crypto.hashPassword(\"pw\"))\n");
    assert!(
        errors.contains("`crypto.hashPassword` was removed: write auth.hashPassword"),
        "{errors}"
    );
    let errors =
        compile_errors("start:\n\tprint(crypto.verifyPassword(\"pw\", \"h\").toString())\n");
    assert!(
        errors.contains("`crypto.verifyPassword` was removed: write auth.verifyPassword"),
        "{errors}"
    );
}
