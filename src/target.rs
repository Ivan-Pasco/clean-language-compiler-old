//! What a build targets: the kind of module (`CompilationTarget`), its
//! memory budget (`MemoryTier`) and the bridge host class a CLI `--target`
//! value implies.

/// Compilation target determines what imports and features are included
///
/// Different targets optimize the generated WASM for specific use cases:
/// - `Server`: Full HTTP server imports (_req_*, _session_*, _auth_*)
/// - `Plugin`: Minimal imports for WASM plugins (no server functions)
/// - `Standalone`: Standard CLI/library compilation
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompilationTarget {
    /// Server target - includes all HTTP server, session, and auth imports
    /// Use this when compiling Clean Language web applications
    #[default]
    Server,
    /// Plugin target - excludes server-specific imports
    /// Use this when compiling WASM plugins that don't need server functions
    Plugin,
    /// Standalone target - standard compilation for CLI/library code
    /// Includes basic HTTP client but no server functions
    Standalone,
}

impl CompilationTarget {
    /// Returns true if server imports (_req_*, _session_*, _auth_*) should be included
    pub fn include_server_imports(&self) -> bool {
        matches!(self, CompilationTarget::Server)
    }

    /// Parse a target from string
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "server" => Some(CompilationTarget::Server),
            "plugin" => Some(CompilationTarget::Plugin),
            "standalone" => Some(CompilationTarget::Standalone),
            _ => None,
        }
    }
}

/// Memory budget tier for WASM modules.
///
/// Each tier defines initial pages, max pages, and intended use case.
/// Values are from `foundation/spec/platform/MEMORY_POLICY.md` section 3.
///
/// | Tier       | Initial Pages | Initial Size | Max Pages | Max Size |
/// |------------|---------------|-------------|-----------|----------|
/// | Embedded   | 4             | 256 KB      | 16        | 1 MB     |
/// | Minimal    | 8             | 512 KB      | 128       | 8 MB     |
/// | Standard   | 32            | 2 MB        | 512       | 32 MB    |
/// | Heavy      | 64            | 4 MB        | 1024      | 64 MB    |
/// | Canvas     | 256           | 16 MB       | 1024      | 64 MB    |
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum MemoryTier {
    /// IoT, constrained devices — 4 initial pages, 16 max (1 MB)
    Embedded,
    /// CLI tools, simple scripts — 8 initial pages, 128 max (8 MB)
    Minimal,
    /// Web apps, APIs, PWAs, mobile, server — 32 initial pages, 512 max (32 MB)
    #[default]
    Standard,
    /// SSR, large data processing, desktop — 64 initial pages, 1024 max (64 MB)
    Heavy,
    /// Games, real-time rendering — 256 initial pages, 1024 max (64 MB)
    Canvas,
    /// Compile-time plugin tools — 32 initial pages, 16384 max (1 GB).
    ///
    /// Plugins are compile-time artifacts that process the user's entire source
    /// tree inside a single `process_html` / `assemble` call: every page
    /// companion gets renamed, every HTML body is walked, the synthesized route
    /// module accumulates routes for every page, etc. frame.ui's allocation
    /// pattern scales super-linearly with project size (the synthesized route
    /// module aggregates content for every prior page, and the diagnostic
    /// counters add per-page strings that aren't reclaimed because the
    /// host-side bump allocator's `mem_scope_pop` is a no-op since the
    /// per-iteration push/pop pair was removed in
    /// RUNTIME-CONSECUTIVE-IF-ITERATE-DROPPED).
    ///
    /// Empirical cliff progression with this tier's max cap:
    /// - Standard (32 MB):   SEM007 silent failure at n=51 pages
    /// - Plugin (256 MB):    SEM007 silent failure at n=~140 pages
    /// - Plugin (1 GB):      fits Clean Studio's ~170 files with
    ///   headroom for several × growth.
    ///
    /// On the previous Standard default, the plugin received a 0 from
    /// `mem_alloc` once `memory.grow()` couldn't extend further, the
    /// assemble output silently became empty, and the build failed
    /// downstream with `error[SEM007]: Function 'pages_home_load_impl'
    /// not found`. Plugins live only for the duration of a single
    /// `cln compile` invocation, so the runtime cost of a generous cap
    /// is zero — peak resident set is bounded by what the plugin
    /// actually allocates, not by the declared maximum. The underlying
    /// O(n²)-in-pages allocation pattern is worth a separate framework
    /// fix, but bumping the cap clears the user-visible blocker for
    /// COMPILER-FRAME-UI-ASSEMBLE-OOM-KILL-ON-CLEAN-STUDIO and
    /// CLN-0.30.326-BUILD-SPIN-AFTER-PLUGIN-REGISTRY.
    Plugin,
}

impl MemoryTier {
    /// Initial WASM memory pages for this tier.
    pub fn initial_pages(self) -> u64 {
        match self {
            MemoryTier::Embedded => 4,
            MemoryTier::Minimal => 8,
            MemoryTier::Standard => 32,
            MemoryTier::Heavy => 64,
            MemoryTier::Canvas => 256,
            MemoryTier::Plugin => 32,
        }
    }

    /// Maximum WASM memory pages for this tier.
    pub const fn max_pages(self) -> u64 {
        match self {
            MemoryTier::Embedded => 16,
            MemoryTier::Minimal => 128,
            MemoryTier::Standard => 512,
            MemoryTier::Heavy => 1024,
            MemoryTier::Canvas => 1024,
            MemoryTier::Plugin => 16384,
        }
    }

    /// Maximum memory in bytes for this tier.
    pub fn max_bytes(self) -> usize {
        self.max_pages() as usize * 65536
    }

    /// Tier name as used in CLI flags and custom sections.
    pub fn name(self) -> &'static str {
        match self {
            MemoryTier::Embedded => "embedded",
            MemoryTier::Minimal => "minimal",
            MemoryTier::Standard => "standard",
            MemoryTier::Heavy => "heavy",
            MemoryTier::Canvas => "canvas",
            MemoryTier::Plugin => "plugin",
        }
    }

    /// Parse a tier from string (CLI flag value).
    pub fn from_str(s: &str) -> Option<Self> {
        match s.to_lowercase().as_str() {
            "embedded" => Some(MemoryTier::Embedded),
            "minimal" => Some(MemoryTier::Minimal),
            "standard" => Some(MemoryTier::Standard),
            "heavy" => Some(MemoryTier::Heavy),
            "canvas" => Some(MemoryTier::Canvas),
            "plugin" => Some(MemoryTier::Plugin),
            _ => None,
        }
    }

    /// Default memory tier for a given compilation target string.
    ///
    /// Mapping from MEMORY_POLICY.md section 3.2:
    /// - web, pwa, nodejs, server → standard
    /// - native → heavy
    /// - embedded → embedded
    /// - wasi → minimal
    /// - plugin → plugin (256 MB cap — compile-time tools that walk the whole
    ///   project; see `MemoryTier::Plugin` doc for the SEM007-on-many-pages
    ///   cliff this fixed)
    /// - auto/standalone → standard (default)
    pub fn default_for_target(target: &str) -> Self {
        match target.to_lowercase().as_str() {
            "web" | "pwa" | "nodejs" | "server" => MemoryTier::Standard,
            "native" => MemoryTier::Heavy,
            "embedded" => MemoryTier::Embedded,
            "wasi" => MemoryTier::Minimal,
            "plugin" => MemoryTier::Plugin,
            _ => MemoryTier::Standard,
        }
    }
}

impl std::fmt::Display for MemoryTier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Translate a CLI `--target` value into the bridge host class it implies.
/// Returns `None` for unknown targets (caller leaves the override unset and
/// gets the `client_mode`-derived default).
pub fn target_to_host_class(target: &str) -> Option<&'static str> {
    match target.to_lowercase().as_str() {
        "browser" | "web" => Some("browser"),
        "node" | "nodejs" | "server" | "wasi" | "native" | "embedded" => Some("server"),
        // "auto" — the compiler will infer host_class from the reachable
        // bridge functions; if inference is ambiguous the compile path falls
        // back to "server". Returning None here means the CLI leaves the
        // thread-local override unset, so the inference step runs.
        // Fixes BRIDGE-HOST-MISMATCH bug 270f8fc643db: standalone .cln files
        // that only reach browser-only bridges (e.g. `ui.observeVisible`)
        // no longer default to `server` and fail validation.
        "auto" => None,
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_memory_tier_ordering() {
        use std::cmp::Ordering;
        assert_eq!(
            MemoryTier::Embedded.cmp(&MemoryTier::Minimal),
            Ordering::Less
        );
        assert_eq!(
            MemoryTier::Minimal.cmp(&MemoryTier::Standard),
            Ordering::Less
        );
        assert_eq!(MemoryTier::Standard.cmp(&MemoryTier::Heavy), Ordering::Less);
        assert_eq!(MemoryTier::Heavy.cmp(&MemoryTier::Canvas), Ordering::Less);

        // max() picks the highest tier
        assert_eq!(
            std::cmp::max(MemoryTier::Standard, MemoryTier::Canvas),
            MemoryTier::Canvas
        );
        assert_eq!(
            std::cmp::max(MemoryTier::Heavy, MemoryTier::Minimal),
            MemoryTier::Heavy
        );
    }

    #[test]
    fn test_memory_tier_from_str() {
        assert_eq!(MemoryTier::from_str("embedded"), Some(MemoryTier::Embedded));
        assert_eq!(MemoryTier::from_str("canvas"), Some(MemoryTier::Canvas));
        assert_eq!(MemoryTier::from_str("STANDARD"), Some(MemoryTier::Standard));
        assert_eq!(MemoryTier::from_str("gigantic"), None);
    }

    #[test]
    fn test_memory_tier_default_for_target() {
        assert_eq!(MemoryTier::default_for_target("web"), MemoryTier::Standard);
        assert_eq!(MemoryTier::default_for_target("native"), MemoryTier::Heavy);
        assert_eq!(
            MemoryTier::default_for_target("embedded"),
            MemoryTier::Embedded
        );
        assert_eq!(MemoryTier::default_for_target("wasi"), MemoryTier::Minimal);
        assert_eq!(MemoryTier::default_for_target("auto"), MemoryTier::Standard);
        // Plugins are compile-time tools that walk the whole user project in
        // one assemble call. Standard (32 MB cap) silently failed at ~50
        // pages — `mem_alloc` returned 0 once `memory.grow()` couldn't
        // extend further, the plugin's result string also went to 0, and
        // the build failed downstream with SEM007. Plugin tier (256 MB cap)
        // clears the cliff for any realistic project. See
        // `COMPILER-FRAME-UI-ASSEMBLE-OOM-KILL-ON-CLEAN-STUDIO` for the
        // case that exhausted the old cap at scale.
        assert_eq!(MemoryTier::default_for_target("plugin"), MemoryTier::Plugin);
        assert_eq!(MemoryTier::Plugin.max_pages(), 16384);
        assert_eq!(MemoryTier::Plugin.max_bytes(), 1024 * 1024 * 1024);
    }

    #[test]
    fn plugin_tier_is_orderable_and_round_trips_through_from_str() {
        // Plugin tier is greater than Canvas in declaration order so
        // `max()`-based tier resolution (`max(plugin_declared, target_default)`
        // in `lib.rs::compile_multi_file_with_memory_tier`) prefers it when
        // a plugin opts into the larger heap.
        assert!(MemoryTier::Plugin > MemoryTier::Canvas);
        assert_eq!(MemoryTier::from_str("plugin"), Some(MemoryTier::Plugin));
        assert_eq!(MemoryTier::from_str("PLUGIN"), Some(MemoryTier::Plugin));
        assert_eq!(MemoryTier::Plugin.name(), "plugin");
    }
}
