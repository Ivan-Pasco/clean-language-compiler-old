//! The `cln` command line: every subcommand and flag, as clap definitions.

use clap::{Parser, Subcommand};
use std::path::PathBuf;

/// 🧹 Clean Language Compiler - Modern, type-safe language that compiles to WebAssembly
#[derive(Parser, Debug)]
#[command(
    author = "Ivan Pasco Lizarraga",
    version,
    about = "Clean Language Compiler - A modern, type-safe programming language",
    long_about = "Clean Language Compiler (cln)\n\nA modern, type-safe programming language that compiles to WebAssembly.\nWebsite: https://www.cleanlanguage.dev"
)]
pub(crate) struct Args {
    /// Increase verbosity (-v, -vv, -vvv for trace level)
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    pub(crate) verbose: u8,

    /// Suppress all output except errors
    #[arg(short, long, global = true)]
    pub(crate) quiet: bool,

    /// Output machine-readable JSON diagnostics
    #[arg(long, global = true)]
    pub(crate) json: bool,

    /// Disable colored output
    #[arg(long, global = true)]
    pub(crate) no_color: bool,

    #[command(subcommand)]
    pub(crate) command: Commands,
}

#[derive(Subcommand, Debug)]
pub(crate) enum Commands {
    /// Build a multi-file Clean Language project (resolves imports)
    Build {
        /// Entry file to compile (main.cln)
        input: String,

        /// Output file for the WebAssembly binary
        #[arg(short, long)]
        output: Option<String>,

        /// Library search paths (can be specified multiple times)
        #[arg(short = 'L', long = "lib")]
        lib_paths: Vec<PathBuf>,

        /// Optimization level (0-3)
        #[arg(short = 'O', long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(0..=3))]
        opt_level: u8,

        /// Memory budget tier (embedded, minimal, standard, heavy, canvas)
        #[arg(long, default_value = None, value_parser = ["embedded", "minimal", "standard", "heavy", "canvas"])]
        memory_tier: Option<String>,
    },
    /// Compile a Clean Language file to WebAssembly
    Compile {
        /// Input file to compile
        input: String,

        /// Output file for the WebAssembly binary
        #[arg(short, long)]
        output: String,

        /// Optimization level (0-3)
        #[arg(short = 'l', long, default_value_t = 2, value_parser = clap::value_parser!(u8).range(0..=3))]
        opt_level: u8,

        /// Host class the module is compiled for. `browser`/`web` selects the browser host
        /// class; `server`, `node`/`nodejs`, `wasi` and `native` select the server host class.
        /// `auto` (default), and the remaining values, infer it from the reachable bridge
        /// functions: if every reachable browser/server-restricted bridge accepts `browser`,
        /// that is chosen; otherwise the build defaults to `server`. No host bridge files are written.
        #[arg(short, long, default_value = "auto", value_parser = COMPILE_TARGETS)]
        target: String,

        /// Memory budget tier (embedded, minimal, standard, heavy, canvas)
        #[arg(long, default_value = None, value_parser = ["embedded", "minimal", "standard", "heavy", "canvas"])]
        memory_tier: Option<String>,

        /// Accepted so existing callers keep working (clean-server tests and
        /// CI, framework scripts, example READMEs pass it). Plugins are
        /// always loaded from the source's `plugins:` block.
        #[arg(long, hide = true)]
        plugins: bool,

        /// Release mode: strip always: invariant checks for smaller, faster output
        #[arg(long)]
        release: bool,

        /// Accepted for compatibility; has no effect. A call to a bridge
        /// function the target host class does not provide is always a
        /// compile error (PLUGIN026), so there is no warning mode to promote.
        /// Other components' scripts still pass the flag (issue #82).
        #[arg(long, hide = true)]
        strict_hosts: bool,

        /// Emit heap-probe instrumentation for STATE-A hunt.
        ///
        /// When set, imports `env._probe_ptr`, `env._probe_ptr_dump`,
        /// `env._probe_ptr_reset` and injects a `call $_probe_ptr(callsite_id,
        /// result_ptr)` immediately after every WASM `call` to
        /// `__string_builder_append` and `__string_builder_finalize`. Also
        /// writes a `<output>.probes.json` sidecar mapping callsite ids to
        /// caller function + source location. Off by default (zero production
        /// cost). Wired for the node-server heap-observability probe.
        #[arg(long)]
        emit_heap_probes: bool,

        /// Emit bridge-probe instrumentation for STATE-A hunt.
        ///
        /// Superset of `--emit-heap-probes` for cross-bridge tracking. When set,
        /// injects `call $_probe_ptr(before_id, 0)` *before* and
        /// `call $_probe_ptr(after_id, result_ptr)` *after* every WASM `call`
        /// to a host-imported bridge function declared via `plugin.toml`
        /// `[bridge]` entries. The "after" probe is skipped for void-returning
        /// bridges and for non-i32 returns (only heap-pointer returns are
        /// probeable). Callsite entries land in the same `<output>.probes.json`
        /// sidecar with `function` = `"bridge_before:<name>"` or
        /// `"bridge_after:<name>"`. Off by default. Reuses the same three env
        /// imports (`_probe_ptr`, `_probe_ptr_dump`, `_probe_ptr_reset`) so a
        /// module built with both flags carries a single import set.
        #[arg(long)]
        emit_bridge_probes: bool,

        /// Override plugin resolution: `<name>=<path>`. Repeatable. Path may
        /// point at a directory containing `plugin.wasm` + `plugin.toml`, or
        /// at the `plugin.wasm` file itself (sibling `plugin.toml` must exist).
        /// Relative paths resolve against `$PWD`. Wins over
        /// `~/.cleen/plugins/<name>/`. Fast-fails when the override doesn't
        /// name a plugin loaded by this compilation, or when the path is bad.
        /// See `foundation/spec/framework/plugin-contract.md` §11.
        #[arg(long = "plugin-override", value_name = "NAME=PATH")]
        plugin_override: Vec<String>,
    },
    /// Run the tests: blocks of Clean Language source files (.cln)
    Test {
        /// .cln files (or directories) containing tests: blocks to run
        #[arg(short, long)]
        dirs: Vec<String>,
        /// .cln test files, or directories whose .cln files are run; a last
        /// argument that is neither is a name filter: only the tests whose
        /// name contains it run
        #[arg(value_name = "FILE|FILTER")]
        files: Vec<String>,
    },
    /// Debug a Clean Language file with enhanced error reporting
    Debug {
        /// Input file to debug
        input: String,

        /// Show AST structure
        #[arg(long)]
        show_ast: bool,

        /// Validate code style
        #[arg(long)]
        check_style: bool,
    },
    /// Validate Clean Language code style and conventions
    Lint {
        /// Input file or directory to lint
        input: String,

        /// Show only errors (suppress warnings)
        #[arg(long)]
        errors_only: bool,

        /// Override plugin resolution: `<name>=<path>`. See `cln compile --help`.
        #[arg(long = "plugin-override", value_name = "NAME=PATH")]
        plugin_override: Vec<String>,
    },
    /// Parse a file and show detailed parsing information
    Parse {
        /// Input file to parse
        input: String,

        /// Show detailed parse tree
        #[arg(long)]
        show_tree: bool,

        /// Output AST as JSON
        #[arg(long)]
        ast_json: bool,
    },
    /// Run a Clean Language source file or WebAssembly binary
    Run {
        /// Input file to run (.cln source file or .wasm binary)
        input: String,

        /// Print the source and module sizes and the runner used, on stderr
        #[arg(short, long)]
        debug: bool,

        /// The command words for the program (it reads them with `env.args()`)
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        words: Vec<String>,
    },
    /// Start a development HTTP server for a Clean Language web application
    Serve {
        /// Input file to serve (.cln source file)
        input: String,

        /// Port to listen on (default: 3000)
        #[arg(short, long, default_value_t = 3000)]
        port: u16,

        /// Host to bind to (default: 0.0.0.0)
        #[arg(long, default_value = "0.0.0.0")]
        host: String,

        /// Enable debug output
        #[arg(short, long)]
        debug: bool,
    },
    /// Export compile options to JSON for IDE integration
    Options {
        /// Export compile options as JSON
        #[arg(long)]
        export_json: bool,

        /// Output path for the JSON file (optional)
        #[arg(short, long)]
        output: Option<String>,
    },
    /// Explain an error code in detail
    Explain {
        /// Error code to explain (e.g., SYN001, SEM003)
        code: String,
    },
    /// Fast type-check a Clean Language file (no WASM generation)
    Check {
        /// Input file to type-check
        input: String,

        /// Override plugin resolution: `<name>=<path>`. See `cln compile --help`.
        #[arg(long = "plugin-override", value_name = "NAME=PATH")]
        plugin_override: Vec<String>,
    },
    /// Rewrite code that uses removed forms (convergence Phase 4)
    ///
    /// Lists every change as `file:line: [rule] before → after`. With
    /// `--write` the changes are applied. A case that cannot be rewritten
    /// safely is printed as a TODO. Exit code: 0 nothing to do; 1 `--check`
    /// found changes or to-dos; 2 `--write` left to-dos.
    Migrate {
        /// Files or folders (.cln files and the Clean code blocks of .md files)
        #[arg(required_unless_present = "list_rules")]
        paths: Vec<String>,

        /// List the changes and exit 1 when there are any (the default)
        #[arg(long, conflicts_with = "write")]
        check: bool,

        /// Apply the changes
        #[arg(long)]
        write: bool,

        /// Only this rule (see --list-rules)
        #[arg(long, value_name = "ID")]
        rule: Option<String>,

        /// Print the rules and exit
        #[arg(long)]
        list_rules: bool,
    },
    /// Watch a directory for .cln file changes and type-check on save
    Watch {
        /// Directory or file to watch
        path: String,

        /// Output newline-delimited JSON events (for AI/IDE integration)
        #[arg(long)]
        json_stream: bool,
    },
    /// Start the MCP server for AI agent communication
    #[command(name = "mcp-server")]
    McpServer {},
    /// Generate MCP configuration JSON for AI agent integration
    #[command(name = "mcp-config")]
    McpConfig {
        /// Output format (default: generic)
        #[arg(short, long, default_value = "generic", value_parser = ["generic", "claude-desktop", "claude", "claude-code", "vscode", "cursor"])]
        format: String,
    },
    /// Configure compiler settings (e.g., telemetry)
    #[command(subcommand)]
    Config(ConfigCommands),
    /// Record a compiler bug locally and print the GitHub issue command to file it
    Report {
        /// Error code to report (e.g., SYN001)
        #[arg(long)]
        error: Option<String>,

        /// Minimal reproduction code
        #[arg(long)]
        code: Option<String>,

        /// Description of the issue
        #[arg(long)]
        description: Option<String>,

        /// Component that owns the fix
        #[arg(long, default_value = "compiler", value_parser = ["compiler", "server", "framework", "manager"])]
        component: String,
    },
    /// Inspect and manage the local dev-mode error queue
    #[command(name = "dev-queue", subcommand)]
    DevQueue(DevQueueCommands),
}

#[derive(Subcommand, Debug)]
pub(crate) enum DevQueueCommands {
    /// List all dev-mode errors captured locally, newest first.
    List {
        /// Include full error message (not just first 80 chars)
        #[arg(long)]
        full: bool,
    },
    /// Show one entry in detail.
    Show {
        /// Fingerprint prefix (4+ chars)
        fingerprint: String,
    },
    /// Print just the number of distinct fingerprints. Machine-readable.
    Count,
    /// Remove one entry by fingerprint prefix.
    Clear {
        /// Fingerprint prefix (4+ chars)
        fingerprint: String,
    },
    /// Remove every entry.
    #[command(name = "clear-all")]
    ClearAll,
}

#[derive(Subcommand, Debug)]
pub(crate) enum ConfigCommands {
    /// Get a configuration value
    Get {
        /// Configuration key
        #[arg(value_parser = ["telemetry"])]
        key: String,
    },
    /// Set a configuration value
    Set {
        /// Configuration key
        #[arg(value_parser = ["telemetry"])]
        key: String,
        /// Value to set
        #[arg(value_parser = ["on", "off"])]
        value: String,
    },
}

/// Accepted `cln compile --target` values; `target_to_host_class` maps each
/// to the host class it selects.
const COMPILE_TARGETS: [&str; 13] = [
    "auto", "server", "browser", "web", "node", "nodejs", "ios", "macos", "apple", "android",
    "wasi", "native", "plugin",
];

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn options_export_lists_only_real_compile_options() {
        let schema = crate::cli::options_export::CompileOptionsSchema::generate(&Args::command())
            .expect("schema builds from the clap definition");
        let targets: Vec<&str> = schema.targets.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(targets, COMPILE_TARGETS.to_vec());
        assert!(schema.runtimes.is_empty());
        let flags: Vec<&str> = schema.flags.iter().map(|f| f.id.as_str()).collect();
        // `--strict-hosts` is a hidden no-op kept for other components' scripts
        // (issue #82), so it is not a real compile option.
        for real in ["release", "verbose", "quiet", "json"] {
            assert!(flags.contains(&real), "{real} missing from {flags:?}");
        }
        assert!(!flags.contains(&"debug"), "cln compile has no --debug");
        assert!(
            !flags.contains(&"strict_hosts"),
            "--strict-hosts has no effect"
        );
        assert_eq!(schema.optimizations.len(), 4);
        assert!(schema.optimizations[2].default);
    }

    #[test]
    fn invalid_option_values_are_rejected() {
        for args in [
            vec![
                "cln", "compile", "a.cln", "-o", "a.wasm", "--target", "bogus",
            ],
            vec!["cln", "compile", "a.cln", "-o", "a.wasm", "-l", "9"],
            vec!["cln", "build", "a.cln", "-O", "9"],
            vec!["cln", "config", "set", "telemetry", "maybe"],
            vec!["cln", "mcp-config", "--format", "bogus"],
        ] {
            assert!(
                Args::try_parse_from(&args).is_err(),
                "{args:?} must be rejected"
            );
        }
        assert!(Args::try_parse_from([
            "cln", "compile", "a.cln", "-o", "a.wasm", "--target", "browser", "-l", "3"
        ])
        .is_ok());
    }
}
