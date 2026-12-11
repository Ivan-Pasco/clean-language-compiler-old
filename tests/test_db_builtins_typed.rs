//! The removed `db.*` function forms are compile errors in user code.
//!
//! Updated: convergence decision 04-libraries.md (DAT-26, DAT-27, DAT-36),
//! data.md §3.7 — this file used to pin that `db.query(sql, json)`,
//! `db.execute(sql, json)`, `db.begin()`, `db.commit()` and `db.rollback()`
//! kept their stdlib return types without the frame.data plugin. Those forms
//! were removed: raw SQL is a `db.query:` / `db.execute:` block and a
//! transaction a `transaction:` block, so each call is now FUNC001 naming
//! the form to write (issue #184). `db.paginate` and `db.cursorPage` name the
//! `<Entity>.paginate:` / `<Entity>.cursor:` queries.

fn errors_of(source: &str) -> Vec<(Option<String>, String)> {
    match clean_language_compiler::compile(source) {
        Ok(_) => panic!("the removed db form must not compile:\n{source}"),
        Err(errors) => errors.iter().map(|e| (e.code(), e.to_string())).collect(),
    }
}

fn assert_removed(statement: &str, names: &str) {
    let source = format!("start:\n\t{statement}\n");
    let errors = errors_of(&source);
    assert!(
        errors
            .iter()
            .any(|(code, text)| code.as_deref() == Some("FUNC001") && text.contains(names)),
        "expected FUNC001 naming {names:?} for `{statement}`, got {errors:?}"
    );
}

#[test]
fn db_query_function_names_the_block() {
    assert_removed(
        "string rows = db.query(\"SELECT 1\", \"[]\") onError \"x\"",
        "write a `db.query:` block",
    );
}

#[test]
fn db_execute_function_names_the_block() {
    assert_removed(
        "integer changed = db.execute(\"DELETE FROM t\", \"[]\")",
        "write a `db.execute:` block",
    );
}

#[test]
fn db_transaction_functions_name_the_transaction_block() {
    for statement in ["db.begin()", "db.commit()", "db.rollback()"] {
        assert_removed(statement, "put the writes in a `transaction:` block");
    }
}

#[test]
fn db_paging_functions_name_the_queries() {
    assert_removed(
        "any page = db.paginate(\"users\", \"[]\", 1, 10)",
        "`<Entity>.paginate:` query",
    );
    assert_removed(
        "any page = db.cursorPage(\"users\", \"[]\", 10, \"\", \"id\")",
        "`<Entity>.cursor:` query",
    );
}

#[test]
fn a_local_named_db_is_not_the_removed_form() {
    // A program's own value called `db` keeps its meaning.
    let source = "start:\n\tlist<integer> db = [1, 2]\n\tprint(db.length())\n";
    clean_language_compiler::compile(source).unwrap_or_else(|errors| {
        panic!("a local `db` must compile: {errors:?}");
    });
}
