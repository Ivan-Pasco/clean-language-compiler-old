//! Per-thread build options set by the CLI before a compile.
//!
//! `cln compile --target browser|node|server`, `--strict-hosts`, the probe
//! flags, `--plugin-override` and `cln test` need to reach the code
//! generator without changing the signature of every `compile_multi_file_*`
//! entry point. The CLI writes them into thread-local state before the
//! compile; the pipeline reads them. When unset (library or test callers),
//! the defaults apply: the `client_mode`-derived host class and the
//! `CLEAN_STRICT_HOSTS` environment variable.
//!
//! See foundation/spec/plugins/contracts/bridge-host-classes.md §6.

use crate::CompilationTarget;

thread_local! {
    /// `CompilationTarget` requested by `compile_with_target`; `None` builds
    /// with the code generator's default (server) target.
    static COMPILATION_TARGET: std::cell::Cell<Option<CompilationTarget>> = const { std::cell::Cell::new(None) };
    static TARGET_HOST_CLASS: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    static STRICT_HOSTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Plugin Contracts v2 Phase B — when set, `compile_multi_file_with_memory_tier`
    /// stamps the produced WASM with this Clean Runtime ABI version as a
    /// `clean.abi_version` custom section. Set by `handle_compile` when the CLI
    /// receives `--target=plugin`; cleared otherwise so user-code builds carry
    /// no stamp. See foundation/spec/plugins/contracts/runtime-abi.md §4.
    static PLUGIN_ABI_VERSION: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    /// STATE-A heap-probe hunt — when true, codegen emits `env._probe_ptr`,
    /// `env._probe_ptr_dump`, `env._probe_ptr_reset` imports and injects a
    /// `call $_probe_ptr(callsite_id, result_ptr)` immediately after every
    /// WASM `call` to `__string_builder_append` / `__string_builder_finalize`.
    /// Off by default: zero production cost. Set by `--emit-heap-probes`.
    /// Contract acked to node-server in prompt 410a2312-836c-11f1-9d55-da25a95a496b.
    static EMIT_HEAP_PROBES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// STATE-A heap-probe hunt — bridge-scoped superset of
    /// `EMIT_HEAP_PROBES`. When true, codegen emits `call $_probe_ptr(...)`
    /// *before* and *after* every WASM `call` to a host-imported bridge
    /// function (declared via `plugin.toml [bridge]` or the built-in Layer
    /// 2 host bridge). Reuses the same three `_probe_ptr*` imports; either
    /// flag turns them on. The "after" probe is skipped when the bridge
    /// returns non-i32 (only heap-pointer returns are probeable). Off by
    /// default. Set by `--emit-bridge-probes`. Acked to node-server in the
    /// STATE A V2 response prompt.
    static EMIT_BRIDGE_PROBES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// STATE-A heap-probe hunt — callsite metadata captured from the last
    /// `MirCodegenResult`. Written by the codegen pipeline; drained by the
    /// CLI when writing the `.probes.json` sidecar. Empty when
    /// `--emit-heap-probes` is off. Uses a thread-local so the many
    /// `compile_multi_file_*` entry points don't need signature changes.
    static HEAP_PROBE_CALLSITES: std::cell::RefCell<Vec<crate::codegen::mir_codegen::ProbeCallsite>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// `--plugin-override <name>=<path>` overrides for the current thread.
    /// Maps plugin name → directory containing the override's `plugin.wasm`
    /// and `plugin.toml`. Consumed by `WasmPluginLoader::find_plugin_dir`
    /// which prefers the override over `~/.cleen/plugins/<name>/`.
    /// Enables local plugin verification without a comita round-trip.
    static PLUGIN_OVERRIDES: std::cell::RefCell<std::collections::HashMap<String, std::path::PathBuf>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}

/// Set the `CompilationTarget` for compiles on the current thread and return
/// the previous one. `None` builds with the code generator's default
/// (server) target. Used by [`compile_with_target`](crate::compile_with_target).
pub(crate) fn replace_compilation_target(
    target: Option<CompilationTarget>,
) -> Option<CompilationTarget> {
    COMPILATION_TARGET.with(|cell| cell.replace(target))
}

/// Read the `CompilationTarget` set for the current thread, if any.
pub(crate) fn compilation_target_override() -> Option<CompilationTarget> {
    COMPILATION_TARGET.with(std::cell::Cell::get)
}

/// Plugin Contracts v2 Phase B — set the Clean Runtime ABI version to stamp
/// into the next plugin WASM produced on this thread. Pass `None` to clear
/// (subsequent compiles emit no stamp). The CLI populates this from the
/// sibling `plugin.toml`'s `[compatibility].abi_version` when `--target=plugin`
/// is set. See `foundation/spec/plugins/contracts/runtime-abi.md` §4.
pub fn set_plugin_abi_version_override(abi_version: Option<String>) {
    PLUGIN_ABI_VERSION.with(|cell| {
        *cell.borrow_mut() = abi_version;
    });
}

/// Read the active plugin ABI version override for the current thread, if any.
pub fn plugin_abi_version_override() -> Option<String> {
    PLUGIN_ABI_VERSION.with(|cell| cell.borrow().clone())
}

/// Set the bridge-host-class override for the current thread.
///
/// Maps `--target` CLI values to the host classes used by bridge declarations
/// (see `bridge-host-classes.md` §2):
///
/// | CLI `--target`         | host class |
/// |------------------------|------------|
/// | `browser`, `web`       | `browser`  |
/// | `node`, `nodejs`, `server`, `wasi`, `native` (default) | `server` |
///
/// Pass `None` to clear the override (subsequent compiles fall back to the
/// `client_mode`-derived default).
pub fn set_target_host_class_override(host_class: Option<String>) {
    TARGET_HOST_CLASS.with(|cell| {
        *cell.borrow_mut() = host_class;
    });
}

/// Read the active host-class override for the current thread, if any.
pub fn target_host_class_override() -> Option<String> {
    TARGET_HOST_CLASS.with(|cell| cell.borrow().clone())
}

/// Set the `--strict-hosts` flag for the current thread. When true, the
/// codegen bridge-host validator promotes `BRIDGE-HOST-MISMATCH` warnings to
/// hard errors instead of substituting server stubs.
pub fn set_strict_hosts_override(strict: bool) {
    STRICT_HOSTS.with(|cell| cell.set(strict));
}

/// Read the active `--strict-hosts` override for the current thread.
pub fn strict_hosts_override() -> bool {
    STRICT_HOSTS.with(|cell| cell.get())
}

/// True when bridge-host mismatches must be hard errors: either the
/// `--strict-hosts` override is set on this thread or `CLEAN_STRICT_HOSTS`
/// is `1`/`true`.
pub(crate) fn strict_hosts_enabled() -> bool {
    strict_hosts_override()
        || std::env::var("CLEAN_STRICT_HOSTS")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
}

/// Set the `--emit-heap-probes` flag for the current thread.
///
/// When true, codegen emits three env imports (`_probe_ptr`, `_probe_ptr_dump`,
/// `_probe_ptr_reset`) and injects a `call $_probe_ptr(callsite_id, result_ptr)`
/// after every WASM `call` to `__string_builder_append` and
/// `__string_builder_finalize`. Off by default: no imports, no extra calls.
///
/// Used by the STATE-A heap-probe bug hunt with clean-node-server. See the
/// ack in prompt 410a2312-836c-11f1-9d55-da25a95a496b.
pub fn set_emit_heap_probes_override(enable: bool) {
    EMIT_HEAP_PROBES.with(|cell| cell.set(enable));
}

/// Read the active `--emit-heap-probes` override for the current thread.
pub fn emit_heap_probes_override() -> bool {
    EMIT_HEAP_PROBES.with(|cell| cell.get())
}

/// Set the `--emit-bridge-probes` flag for the current thread.
///
/// Superset of `--emit-heap-probes` — when true, codegen emits `_probe_ptr`
/// calls *before* and *after* every WASM `call` to a host-imported bridge
/// function. Reuses the same three `_probe_ptr*` imports as the heap-probes
/// flag; either flag turns them on. Off by default.
///
/// Ack'd to node-server in the STATE A V2 response prompt.
pub fn set_emit_bridge_probes_override(enable: bool) {
    EMIT_BRIDGE_PROBES.with(|cell| cell.set(enable));
}

/// Read the active `--emit-bridge-probes` override for the current thread.
pub fn emit_bridge_probes_override() -> bool {
    EMIT_BRIDGE_PROBES.with(|cell| cell.get())
}

/// True when either `--emit-heap-probes` or `--emit-bridge-probes` is set —
/// i.e. when the codegen should register the `_probe_ptr*` imports and reserve
/// callsite IDs. Used to gate the import block once for both flags so a module
/// built with both carries a single import set.
pub fn any_probe_flag_active() -> bool {
    emit_heap_probes_override() || emit_bridge_probes_override()
}

/// Replace the heap-probe callsite list for the current thread.
///
/// Called by the codegen pipeline after each compile finishes so the CLI can
/// pick up the collected callsites and write them to the `.probes.json`
/// sidecar. Always overwrites any previous list.
pub fn set_heap_probe_callsites(callsites: Vec<crate::codegen::mir_codegen::ProbeCallsite>) {
    HEAP_PROBE_CALLSITES.with(|cell| {
        *cell.borrow_mut() = callsites;
    });
}

/// Drain and return the heap-probe callsites captured on the current thread.
/// After this call the thread-local list is empty. Used by the CLI's sidecar
/// writer right after a successful compile.
pub fn take_heap_probe_callsites() -> Vec<crate::codegen::mir_codegen::ProbeCallsite> {
    HEAP_PROBE_CALLSITES.with(|cell| std::mem::take(&mut *cell.borrow_mut()))
}

/// Replace the `--plugin-override` map for the current thread.
///
/// Each entry maps a plugin name (as declared in a `plugins:` block, e.g.
/// `frame.data`) to a directory containing that plugin's `plugin.wasm` and
/// sibling `plugin.toml`. `WasmPluginLoader::find_plugin_dir` prefers the
/// override over `~/.cleen/plugins/<name>/` when both exist.
///
/// Set by `cln lint`, `cln check`, and `cln compile` when the user passes
/// `--plugin-override name=path`; empty otherwise. Enables local plugin
/// verification without a comita round-trip.
pub fn set_plugin_overrides(overrides: std::collections::HashMap<String, std::path::PathBuf>) {
    PLUGIN_OVERRIDES.with(|cell| {
        *cell.borrow_mut() = overrides;
    });
}

/// Return the `--plugin-override` directory for `name` on the current thread,
/// if any. Used by `WasmPluginLoader::find_plugin_dir` to short-circuit the
/// default `~/.cleen/plugins/<name>/` resolution.
pub fn plugin_override_dir(name: &str) -> Option<std::path::PathBuf> {
    PLUGIN_OVERRIDES.with(|cell| cell.borrow().get(name).cloned())
}

thread_local! {
    /// Whether the compile on this thread builds the file's `tests:` block
    /// (see [`with_tests`]).
    static INCLUDE_TESTS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `compile` as a test build: the file's `tests:` block is compiled
/// into the module, one `_test:<n>:<name>` export per test. Every other
/// build checks the tests but leaves them out of the module (testing.md
/// "Test Execution", decision TST-03); only `cln test` builds with them.
pub fn with_tests<R>(compile: impl FnOnce() -> R) -> R {
    let outer = INCLUDE_TESTS.with(|flag| flag.replace(true));
    let result = compile();
    INCLUDE_TESTS.with(|flag| flag.set(outer));
    result
}

/// Whether the current compile builds its `tests:` block ([`with_tests`]).
pub fn tests_included() -> bool {
    INCLUDE_TESTS.with(std::cell::Cell::get)
}
