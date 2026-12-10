//! The ui timer bridge is browser-only, and the old observer bridge is gone.
//!
//! Updated: convergence decision lib-ui UI-12 — a call to a browser function
//! from server code is a compile error, so `_ui_set_timeout` is declared for
//! the browser only (it used to allow the server host, where clean-server
//! answered with a no-op). A component that calls it from `onMount()` still
//! builds for the server: only the browser build runs its handlers. UI-67
//! removed `ui.observeVisible` and its bridge `_ui_observe_visible`.

#[test]
fn ui_timer_bridge_is_browser_only_and_observe_visible_is_gone() {
    let registry: toml::Value =
        toml::from_str(include_str!("../src/plugins/function-registry.toml")).unwrap();
    let entries = registry["functions"].as_array().expect("functions table");
    let entry = entries
        .iter()
        .find(|f| f["name"].as_str() == Some("_ui_set_timeout"))
        .expect("_ui_set_timeout missing from the registry");
    let hosts: Vec<&str> = entry["hosts"]
        .as_array()
        .expect("hosts")
        .iter()
        .filter_map(|h| h.as_str())
        .collect();
    assert_eq!(hosts, vec!["browser"], "_ui_set_timeout hosts: {hosts:?}");
    assert!(
        !entries
            .iter()
            .any(|f| f["name"].as_str() == Some("_ui_observe_visible")),
        "_ui_observe_visible was removed (UI-67)"
    );
}
