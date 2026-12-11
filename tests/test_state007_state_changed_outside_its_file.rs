//! STATE007 (decisions MOD-16 and STA-04 of batch 2, 3.3 of batch 3): state
//! belongs to the file that declares it. An importing file reads and
//! watches its public state, and changes it only through that file's public
//! functions: an assignment, an element write or an in-place change
//! (`items.add(x)`) from another file is STATE007.

use std::fs;
use tempfile::TempDir;

use clean_language_compiler::{compile_multi_file_with_memory_tier, MemoryTier};

const CART: &str = "state:\n\tpublic:\n\t\tinteger count = 0\n\t\tlist<string> items = []\n\nfunctions:\n\tpublic:\n\t\tvoid addItem(string item)\n\t\t\titems.add(item)\n\t\t\tcount = count + 1\n";

/// The errors of a program whose entry file has `start` as its `start:` body.
fn errors_for(start: &str) -> Vec<String> {
    let tmp = TempDir::new().expect("tempdir");
    fs::write(tmp.path().join("cart.cln"), CART).expect("write cart.cln");
    let main = tmp.path().join("main.cln");
    fs::write(&main, format!("import:\n\tcart\n\nstart:\n{start}")).expect("write main.cln");
    match compile_multi_file_with_memory_tier(
        &main,
        vec![tmp.path().to_path_buf()],
        0,
        None,
        MemoryTier::Standard,
        false,
    ) {
        Ok(_) => Vec::new(),
        Err(errors) => errors
            .iter()
            .map(|e| {
                let code = e
                    .context()
                    .and_then(|c| c.error_code.clone())
                    .unwrap_or_default();
                format!("[{code}] {e}")
            })
            .collect(),
    }
}

fn assert_state007(start: &str) {
    let errors = errors_for(start);
    assert!(
        errors
            .iter()
            .any(|e| e.contains("[STATE007]") && e.contains("belongs to")),
        "expected STATE007 for {start:?}, got {errors:?}"
    );
}

#[test]
fn assigning_imported_state_is_state007() {
    assert_state007("\tcart.count = 10\n");
}

#[test]
fn changing_imported_state_in_place_is_state007() {
    assert_state007("\tcart.items.add(\"x\")\n");
}

#[test]
fn writing_an_element_of_imported_state_is_state007() {
    assert_state007("\tcart.addItem(\"a\")\n\tcart.items[0] = \"b\"\n");
}

#[test]
fn reading_and_calling_the_owner_compiles() {
    let errors =
        errors_for("\tcart.addItem(\"book\")\n\tprint(cart.count)\n\tprint(cart.items.length())\n");
    assert!(
        errors.is_empty(),
        "reading state and calling its file's functions must compile: {errors:?}"
    );
}
