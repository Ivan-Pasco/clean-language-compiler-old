/*!
 * Clean Language Compiler - Main Application
 *
 * Author: Ivan Pasco Lizarraga
 * Date: 17-07-2025
 * Website: <https://www.cleanlanguage.dev>
 *
 * A modern, type-safe programming language that compiles to WebAssembly
 */

#![allow(clippy::uninlined_format_args)]
#![allow(clippy::manual_inspect)]
#![allow(clippy::format_in_format_args)]
#![allow(clippy::useless_asref)]

use clap::{CommandFactory, Parser, Subcommand};
use clean_language_compiler::compile_with_file;
use clean_language_compiler::debug::DebugUtils;
use clean_language_compiler::error::{CompilerError, ErrorReporter};
use std::fs;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

mod cli;
use cli::options_export;

/// Configuration for output formatting
#[derive(Clone)]
struct OutputConfig {
    /// Color stdout output (allowed and stdout is a terminal).
    use_colors: bool,
    /// Colors not switched off by `--no-color` / NO_COLOR. Stderr writers
    /// check their own stream for a terminal.
    colors_allowed: bool,
    json_mode: bool,
    quiet: bool,
}

impl OutputConfig {
    fn from_args(args: &Args) -> Self {
        // Colors only when stdout is a terminal and the user has not opted
        // out with `--no-color` or the NO_COLOR convention.
        let colors_allowed = !args.no_color && std::env::var_os("NO_COLOR").is_none();
        Self {
            use_colors: colors_allowed && std::io::stdout().is_terminal(),
            colors_allowed,
            json_mode: args.json,
            quiet: args.quiet,
        }
    }

    /// The ANSI escape `code` when colors are on, otherwise an empty string.
    fn paint(&self, code: &'static str) -> &'static str {
        if self.use_colors {
            code
        } else {
            ""
        }
    }

    /// Progress and success messages are human text: hidden by `--quiet`
    /// (errors only) and by `--json` (stdout carries only JSON).
    fn shows_progress(&self) -> bool {
        !self.quiet && !self.json_mode
    }

    /// Report compilation errors using the appropriate format. Errors are
    /// always shown, including under `--quiet`.
    fn report_errors(&self, errors: &[CompilerError], source: Option<&str>) {
        if self.json_mode {
            // Output JSON diagnostics for IDE integration
            let diagnostics: Vec<serde_json::Value> =
                errors.iter().map(|e| self.error_to_json(e)).collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&diagnostics).unwrap_or_default()
            );
        } else {
            // ErrorReporter writes to stderr and only colors a terminal.
            let reporter = ErrorReporter::new(self.colors_allowed);
            let _ = reporter.report_errors(errors, source);
        }
    }

    fn error_to_json(&self, error: &CompilerError) -> serde_json::Value {
        self.diagnostic_to_json(error, "error")
    }

    fn diagnostic_to_json(&self, error: &CompilerError, severity: &str) -> serde_json::Value {
        let message = match error.context() {
            Some(context) => context.message.clone(),
            None => error.to_string(),
        };
        let location = error.location().cloned();
        let code = error.code();

        let file = location.as_ref().map(|l| l.file.as_str()).unwrap_or("");
        let line = location.as_ref().map(|l| l.line).unwrap_or(0);
        let column = location.as_ref().map(|l| l.column).unwrap_or(0);
        let byte_start = location.as_ref().and_then(|l| l.byte_start);
        let byte_end = location.as_ref().and_then(|l| l.byte_end);

        let mut json = serde_json::json!({
            "severity": severity,
            "message": message,
            "file": file,
            "line": line,
            "column": column,
            "code": code
        });

        // Include byte spans when available (for precise AI code edits)
        if let Some(bs) = byte_start {
            json["byte_start"] = serde_json::json!(bs);
        }
        if let Some(be) = byte_end {
            json["byte_end"] = serde_json::json!(be);
        }

        json
    }
}

/// 🧹 Clean Language Compiler - Modern, type-safe language that compiles to WebAssembly
#[derive(Parser, Debug)]
#[command(
    author = "Ivan Pasco Lizarraga",
    version,
    about = "Clean Language Compiler - A modern, type-safe programming language",
    long_about = "Clean Language Compiler (cln)\n\nA modern, type-safe programming language that compiles to WebAssembly.\nWebsite: https://www.cleanlanguage.dev"
)]
struct Args {
    /// Increase verbosity (-v, -vv, -vvv for trace level)
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    verbose: u8,

    /// Suppress all output except errors
    #[arg(short, long, global = true)]
    quiet: bool,

    /// Output machine-readable JSON diagnostics
    #[arg(long, global = true)]
    json: bool,

    /// Disable colored output
    #[arg(long, global = true)]
    no_color: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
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
        #[arg(long, default_value = None)]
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
        #[arg(long, default_value = None)]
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
        /// compile error (PLUGIN007), so there is no warning mode to promote.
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
        /// See `foundation/spec/plugins/plugin-contract.md` §11.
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
enum DevQueueCommands {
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
enum ConfigCommands {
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

#[tokio::main]
async fn main() {
    // Exit quietly when stdout is closed early (`cln ... | head`) instead of
    // panicking inside `println!`: restore the default SIGPIPE action that
    // the Rust runtime replaces with "ignore".
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }

    let args = Args::parse();
    if let Err(e) = run(args).await {
        // A message that starts with its code (`COM015: ...`) prints in the
        // diagnostic form `error[COM015]: ...`.
        let message = e.to_string();
        match split_leading_code(&message) {
            Some((code, rest)) => eprintln!("error[{code}]: {rest}"),
            None => eprintln!("error: {message}"),
        }
        std::process::exit(1);
    }
}

/// Split `CODE: text` (a registered code form: capitals then three digits)
/// into the code and the text.
fn split_leading_code(message: &str) -> Option<(&str, &str)> {
    let (code, rest) = message.split_once(": ")?;
    let letters = code.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = &code[letters.len()..];
    (digits.len() == 3 && !letters.is_empty() && letters.chars().all(|c| c.is_ascii_uppercase()))
        .then_some((code, rest))
}

async fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    // Initialize logging based on verbosity level
    let log_level = match (args.quiet, args.verbose) {
        (true, _) => "error", // --quiet: only errors
        (_, 0) => "warn",     // default: warnings and errors (no debug spam)
        (_, 1) => "info",     // -v: info level
        (_, 2) => "debug",    // -vv: debug level
        (_, _) => "trace",    // -vvv: trace level (everything)
    };

    // Set RUST_LOG environment variable if not already set
    if std::env::var("RUST_LOG").is_err() {
        std::env::set_var("RUST_LOG", log_level);
    }

    let output_config = OutputConfig::from_args(&args);

    // Initialize tracing subscriber (logs go to stderr)
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_target(false)
        .with_writer(std::io::stderr)
        .with_ansi(output_config.colors_allowed && std::io::stderr().is_terminal())
        .init();

    match args.command {
        Commands::Build {
            input,
            output,
            lib_paths,
            opt_level,
            memory_tier,
        } => {
            handle_build(
                input,
                output,
                lib_paths,
                opt_level,
                memory_tier,
                &output_config,
            )
            .await
        }
        Commands::Compile {
            input,
            output,
            opt_level,
            target,
            memory_tier,
            plugins: _,
            release,
            strict_hosts,
            emit_heap_probes,
            emit_bridge_probes,
            plugin_override,
        } => {
            handle_compile(
                CompileRequest {
                    input,
                    output,
                    opt_level,
                    target,
                    memory_tier,
                    release,
                    strict_hosts,
                    emit_heap_probes,
                    emit_bridge_probes,
                    plugin_override,
                },
                &output_config,
            )
            .await
        }
        Commands::Test { dirs, files } => handle_test(dirs, files, &output_config).await,
        Commands::Debug {
            input,
            show_ast,
            check_style,
        } => handle_debug(input, show_ast, check_style, &output_config).await,
        Commands::Lint {
            input,
            errors_only,
            plugin_override,
        } => handle_lint(input, errors_only, plugin_override, &output_config).await,
        Commands::Parse {
            input,
            show_tree,
            ast_json,
        } => {
            if ast_json {
                handle_ast_json(input, &output_config).await
            } else {
                handle_parse(input, show_tree, &output_config).await
            }
        }
        Commands::Run { input, debug } => handle_run(input, debug, &output_config).await,
        Commands::Options {
            export_json,
            output,
        } => {
            if export_json {
                let output_path = output.map(PathBuf::from);
                options_export::export_compile_options(&Args::command(), output_path)
            } else {
                Err("Use --export-json to export compile options".into())
            }
        }
        Commands::Explain { code } => handle_explain(&code, &output_config),
        Commands::Serve {
            input,
            port,
            host,
            debug,
        } => handle_serve(input, port, host, debug, &output_config).await,
        Commands::Check {
            input,
            plugin_override,
        } => handle_check(input, plugin_override, &output_config).await,
        Commands::Migrate {
            paths,
            check: _,
            write,
            rule,
            list_rules,
        } => {
            if list_rules {
                for r in clean_language_compiler::migrate::rules::RULES {
                    println!("{:<18} decision {:<5} {}", r.id, r.decision, r.summary);
                }
                return Ok(());
            }
            let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
            let options = clean_language_compiler::migrate::Options { write, rule };
            let code = clean_language_compiler::migrate::run(&paths, &options);
            std::process::exit(code);
        }
        Commands::Watch { path, json_stream } => {
            handle_watch(path, json_stream, &output_config).await
        }
        Commands::McpServer {} => clean_language_compiler::mcp::run_mcp_server().await,
        Commands::McpConfig { format } => handle_mcp_config(&format),
        Commands::Config(config_cmd) => handle_config(config_cmd, &output_config),
        Commands::Report {
            error,
            code,
            description,
            component,
        } => handle_report(error, code, description, &component, &output_config),
        Commands::DevQueue(cmd) => handle_dev_queue(cmd, output_config.json_mode),
    }
}

/// Human description of a `-O`/`-l` optimization level (0-3, enforced by clap).
fn opt_level_description(opt_level: u8) -> &'static str {
    match opt_level {
        0 => "none (fastest compilation)",
        1 => "light",
        2 => "standard",
        _ => "aggressive (speed + size)",
    }
}

async fn handle_serve(
    input: String,
    port: u16,
    host: String,
    debug: bool,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let green = output_config.paint("\x1b[32m");
    let cyan = output_config.paint("\x1b[36m");
    let reset = output_config.paint("\x1b[0m");

    // Locate the server before compiling so a missing install fails fast.
    let server_path = find_clean_server()?;

    // Step 1: Compile into a private build directory. It holds the WASM, the
    // build manifest and any plugin artifacts, and is removed when this
    // function returns on every path (success, compile failure, server exit).
    let build_dir = tempfile::Builder::new().prefix("cln-serve-").tempdir()?;
    let wasm_output = build_dir.path().join("app.wasm");

    if output_config.shows_progress() {
        println!("{}Compiling{} {} to WASM...", cyan, reset, input);
    }

    // Compile for the server target (plugins load from the source's `plugins:` block)
    handle_compile(
        CompileRequest {
            input,
            output: wasm_output.to_string_lossy().into_owned(),
            opt_level: 2,
            target: "server".to_string(),
            memory_tier: None,
            release: false,
            strict_hosts: false,
            emit_heap_probes: false,
            emit_bridge_probes: false,
            plugin_override: Vec::new(),
        },
        output_config,
    )
    .await?;

    if output_config.shows_progress() {
        println!(
            "{}Starting server{} on http://{}:{}",
            green, reset, host, port
        );
    }

    // Step 2: Run clean-server with the compiled WASM
    let mut cmd = std::process::Command::new(&server_path);
    cmd.arg(&wasm_output)
        .arg("--port")
        .arg(port.to_string())
        .arg("--host")
        .arg(&host);

    if debug {
        cmd.arg("--verbose");
    }

    let status = cmd
        .status()
        .map_err(|e| format!("Failed to launch {}: {}", server_path.display(), e))?;
    if !status.success() {
        return Err(format!("Server exited with status: {}", status).into());
    }

    Ok(())
}

/// Locate the `clean-server` binary installed by `cleen`: `~/.cleen/bin/`
/// first, then the newest version under `~/.cleen/server/<version>/`, then
/// `/usr/local/bin`.
fn find_clean_server() -> Result<PathBuf, Box<dyn std::error::Error>> {
    if let Some(cleen) = dirs::home_dir().map(|h| h.join(".cleen")) {
        let bin = cleen
            .join("bin")
            .join(format!("clean-server{}", std::env::consts::EXE_SUFFIX));
        if bin.is_file() {
            return Ok(bin);
        }
        if let Some(found) = newest_versioned_binary(&cleen.join("server"), "clean-server") {
            return Ok(found);
        }
    }
    let system = PathBuf::from("/usr/local/bin/clean-server");
    if system.is_file() {
        return Ok(system);
    }
    Err("clean-server not found in ~/.cleen/bin, ~/.cleen/server/<version>/ or /usr/local/bin. Install it with: cleen server install".into())
}

/// `<base>/<version>/<binary>` for the highest semver `<version>` directory
/// that contains the binary.
fn newest_versioned_binary(base: &Path, binary: &str) -> Option<PathBuf> {
    let parse = |s: &str| -> (u32, u32, u32) {
        let mut parts = s.trim_start_matches('v').split('.');
        let mut next = || parts.next().and_then(|x| x.parse().ok()).unwrap_or(0);
        (next(), next(), next())
    };
    let mut versions: Vec<String> = fs::read_dir(base)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    versions.sort_by_key(|v| std::cmp::Reverse(parse(v)));
    let exe = format!("{binary}{}", std::env::consts::EXE_SUFFIX);
    versions
        .iter()
        .map(|ver| base.join(ver).join(&exe))
        .find(|p| p.is_file())
}

async fn handle_watch(
    path: String,
    json_stream: bool,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    use notify::{Config, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
    use std::sync::mpsc;

    let watch_path = std::path::Path::new(&path);
    if !watch_path.exists() {
        return Err(format!("Path does not exist: {}", path).into());
    }

    if !json_stream && !output_config.quiet {
        eprintln!("Watching {} for .cln file changes...", path);
        eprintln!("Press Ctrl+C to stop.");
    }

    let (tx, rx) = mpsc::channel::<notify::Result<Event>>();

    let mut watcher = RecommendedWatcher::new(tx, Config::default())?;
    watcher.watch(watch_path.as_ref(), RecursiveMode::Recursive)?;

    // Type-check a single .cln file and output result
    let check_file = |file_path: &std::path::Path| {
        let file_str = file_path.to_string_lossy().to_string();
        let source = match std::fs::read_to_string(file_path) {
            Ok(s) => s,
            Err(e) => {
                if json_stream {
                    println!(
                        "{}",
                        serde_json::json!({
                            "event": "error",
                            "file": file_str,
                            "message": format!("Failed to read: {}", e)
                        })
                    );
                } else {
                    eprintln!("Error reading {}: {}", file_str, e);
                }
                return;
            }
        };

        let start = std::time::Instant::now();
        match clean_language_compiler::type_check_with_external_plugins(&source, &file_str) {
            Ok(result) => {
                let duration_ms = start.elapsed().as_millis() as u64;
                if json_stream {
                    println!(
                        "{}",
                        serde_json::json!({
                            "event": "check",
                            "file": file_str,
                            "success": true,
                            "functions": result.function_count,
                            "types": result.type_count,
                            "duration_ms": duration_ms,
                            "diagnostics": result
                                .diagnostics
                                .iter()
                                .map(|w| output_config.diagnostic_to_json(w, "warning"))
                                .collect::<Vec<_>>()
                        })
                    );
                } else if !output_config.quiet {
                    for warning in &result.diagnostics {
                        if let Some(text) = clean_language_compiler::render_warning(warning) {
                            eprintln!("{text}");
                        }
                    }
                    // This status line goes to stderr, so color only a terminal there.
                    let (green, reset) =
                        if output_config.colors_allowed && std::io::stderr().is_terminal() {
                            ("\x1b[32m", "\x1b[0m")
                        } else {
                            ("", "")
                        };
                    eprintln!("{}OK{} {} ({}ms)", green, reset, file_str, duration_ms);
                }
            }
            Err(errors) => {
                let duration_ms = start.elapsed().as_millis() as u64;
                if json_stream {
                    let diagnostics: Vec<serde_json::Value> = errors
                        .iter()
                        .map(|e| output_config.error_to_json(e))
                        .collect();
                    println!(
                        "{}",
                        serde_json::json!({
                            "event": "check",
                            "file": file_str,
                            "success": false,
                            "duration_ms": duration_ms,
                            "diagnostics": diagnostics
                        })
                    );
                } else {
                    output_config.report_errors(&errors, Some(&source));
                }
            }
        }
    };

    loop {
        match rx.recv() {
            Ok(Ok(event)) => {
                if matches!(event.kind, EventKind::Modify(_) | EventKind::Create(_)) {
                    for path in &event.paths {
                        if path.extension().is_some_and(|ext| ext == "cln") {
                            check_file(path);
                        }
                    }
                }
            }
            Ok(Err(e)) => {
                if json_stream {
                    println!(
                        "{}",
                        serde_json::json!({
                            "event": "error",
                            "message": format!("Watch error: {}", e)
                        })
                    );
                } else {
                    eprintln!("Watch error: {}", e);
                }
            }
            Err(e) => {
                return Err(format!("Channel error: {}", e).into());
            }
        }
    }
}

/// Parsed `--plugin-override <name>=<path>` entry with the on-disk directory
/// already resolved (relative to `$PWD`, dir-or-.wasm handled) and validated.
struct ResolvedPluginOverride {
    name: String,
    dir: PathBuf,
    /// `[package].version` from the override's sibling `plugin.toml`.
    /// Cached so the banner doesn't re-read the file.
    version: Option<String>,
}

/// Parse a single `<name>=<path>` argument. Returns `Err(String)` with the
/// full user-facing message when the shape is wrong or the target is bad.
///
/// Validates:
///   - `<name>=<path>` shape.
///   - If `<path>` is a directory, `plugin.wasm` + `plugin.toml` exist inside.
///   - If `<path>` is a `.wasm` file, sibling `plugin.toml` exists.
///   - `plugin.toml` parses.
///
/// Does NOT check that `<name>` matches a plugin in the compilation — that
/// check happens in `apply_plugin_overrides` after all overrides are parsed.
fn parse_plugin_override(arg: &str) -> Result<ResolvedPluginOverride, String> {
    let Some((name, raw_path)) = arg.split_once('=') else {
        return Err(format!(
            "--plugin-override expects `<name>=<path>`, got `{}`",
            arg
        ));
    };
    let name = name.trim();
    let raw_path = raw_path.trim();
    if name.is_empty() || raw_path.is_empty() {
        return Err(format!(
            "--plugin-override expects `<name>=<path>`, got `{}`",
            arg
        ));
    }

    let path = PathBuf::from(raw_path);
    let (dir, wasm_path) = if path.is_dir() {
        (path.clone(), path.join("plugin.wasm"))
    } else if raw_path.ends_with(".wasm") || path.is_file() {
        let dir = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        (dir, path.clone())
    } else {
        return Err(format!(
            "--plugin-override {}={} — path is neither a directory nor a .wasm file",
            name, raw_path
        ));
    };

    if !wasm_path.exists() {
        return Err(format!(
            "--plugin-override {}={} — plugin.wasm not found at {}",
            name,
            raw_path,
            wasm_path.display()
        ));
    }

    let toml_path = dir.join("plugin.toml");
    if !toml_path.exists() {
        return Err(format!(
            "--plugin-override {}={} — sibling plugin.toml not found at {}",
            name,
            raw_path,
            toml_path.display()
        ));
    }

    // Parse plugin.toml to catch malformed manifests before compile starts and
    // to extract the version for the banner. We deliberately don't verify the
    // manifest's [package].name matches `<name>` — the CLI override is the
    // authoritative binding; a mismatch would only surface as a downstream
    // load error and we prefer the direct hard-error path there.
    let toml_text = std::fs::read_to_string(&toml_path).map_err(|e| {
        format!(
            "--plugin-override {}={} — failed to read {}: {}",
            name,
            raw_path,
            toml_path.display(),
            e
        )
    })?;
    let parsed: toml::Value = toml::from_str(&toml_text).map_err(|e| {
        format!(
            "PLUGIN025: --plugin-override {}={} — malformed plugin.toml at {}: {}",
            name,
            raw_path,
            toml_path.display(),
            e
        )
    })?;
    // Version key: Clean plugins use `[plugin].version`. `[package].version`
    // is checked as a fallback for parity with the Cargo convention that
    // occasionally appears in scaffolding tools.
    let version = parsed
        .get("plugin")
        .or_else(|| parsed.get("package"))
        .and_then(|t| t.get("version"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    Ok(ResolvedPluginOverride {
        name: name.to_string(),
        dir,
        version,
    })
}

/// Parse every `--plugin-override` arg, verify each one names a plugin loaded
/// by the compilation, install them into the thread-local override map, and
/// print the one-line banner per override.
///
/// The `sources` slice contains `(file_path, source_text)` pairs for every
/// entry point the caller will feed the compiler — `handle_lint` may pass
/// several `.cln` files, `handle_check` and `handle_compile` pass one. The
/// union of plugins declared across all sources is the "loaded set" checked
/// against the override names.
///
/// Returns `Err` with a fully-formatted message on any failure (shape, bad
/// path, unmatched name). Caller should print and exit with non-zero.
fn apply_plugin_overrides(
    raw_args: &[String],
    sources: &[(String, String)],
    quiet: bool,
) -> Result<(), String> {
    if raw_args.is_empty() {
        clean_language_compiler::set_plugin_overrides(std::collections::HashMap::new());
        return Ok(());
    }

    // Parse every override up-front so we surface every bad arg, not just the
    // first. The banner is only printed once all validations pass.
    let mut parsed = Vec::with_capacity(raw_args.len());
    for a in raw_args {
        parsed.push(parse_plugin_override(a)?);
    }

    // Discover the union of plugins loaded across every source. If a source
    // fails to read, the compile stage will fail with its own error — we
    // just skip it for override matching. If no source declares plugins at
    // all, an override cannot possibly match and we surface the whole
    // known set (empty) so the user sees the actual state.
    let mut loaded: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for (_, src) in sources {
        for p in clean_language_compiler::extract_plugins(src) {
            loaded.insert(p);
        }
    }

    for r in &parsed {
        if !loaded.contains(&r.name) {
            let loaded_list = if loaded.is_empty() {
                "<none>".to_string()
            } else {
                loaded.iter().cloned().collect::<Vec<_>>().join(", ")
            };
            return Err(format!(
                "--plugin-override {}=... but no file loads plugin '{}'. \
                 Plugins loaded by this project: {}.",
                r.name, r.name, loaded_list
            ));
        }
    }

    let mut map = std::collections::HashMap::with_capacity(parsed.len());
    for r in &parsed {
        map.insert(r.name.clone(), r.dir.clone());
    }
    clean_language_compiler::set_plugin_overrides(map);

    if !quiet {
        for r in &parsed {
            let version = r
                .version
                .as_deref()
                .map(|v| format!(" (v{})", v))
                .unwrap_or_default();
            println!(
                "Plugin override: {} → {}{}",
                r.name,
                r.dir.display(),
                version
            );
        }
    }

    Ok(())
}

/// Read a source file, turning an I/O failure into a command error so the
/// CLI exits non-zero.
fn read_source(path: &str) -> Result<String, Box<dyn std::error::Error>> {
    fs::read_to_string(path).map_err(|e| format!("COM015: Failed to read '{}': {}", path, e).into())
}

/// Print the parsed AST of `source`, or report its parse errors.
fn print_parsed_ast(
    source: &str,
    input: &str,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    match clean_language_compiler::parse_to_ast(source, input) {
        Ok(ast) => {
            DebugUtils::print_ast(&ast);
            Ok(())
        }
        Err(errors) => {
            output_config.report_errors(&errors, Some(source));
            Err(format!("Parse failed with {} error(s)", errors.len()).into())
        }
    }
}

async fn handle_check(
    input: String,
    plugin_override: Vec<String>,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let source = read_source(&input)?;

    apply_plugin_overrides(
        &plugin_override,
        &[(input.clone(), source.clone())],
        !output_config.shows_progress(),
    )?;

    let start_time = std::time::Instant::now();

    match clean_language_compiler::type_check_with_external_plugins(&source, &input) {
        Ok(result) => {
            let duration = start_time.elapsed();

            if output_config.json_mode {
                let json = serde_json::json!({
                    "success": result.success,
                    "file": input,
                    "functions": result.function_count,
                    "types": result.type_count,
                    "duration_ms": duration.as_millis() as u64,
                    "diagnostics": result
                        .diagnostics
                        .iter()
                        .map(|w| output_config.diagnostic_to_json(w, "warning"))
                        .collect::<Vec<_>>(),
                    "lint": contract5_lint_json(&source, &input),
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json).unwrap_or_default()
                );
            } else if !output_config.quiet {
                for warning in &result.diagnostics {
                    if let Some(text) = clean_language_compiler::render_warning(warning) {
                        eprintln!("{text}");
                    }
                }
                let green = output_config.paint("\x1b[32m");
                let reset = output_config.paint("\x1b[0m");
                println!(
                    "{}OK{} {} ({} functions, {} types, {}ms)",
                    green,
                    reset,
                    input,
                    result.function_count,
                    result.type_count,
                    duration.as_millis()
                );
            }

            // Contract 5 Phase B: after typecheck succeeds, run the plugin
            // lint pass. Non-blocking per spec §5 — lint diagnostics are
            // printed but do not cause `handle_check` to fail. Under --json
            // they are part of the JSON document above.
            if !output_config.json_mode {
                run_contract5_lint(&source, &input);
            }
        }
        Err(errors) => {
            if output_config.json_mode {
                let diagnostics: Vec<serde_json::Value> = errors
                    .iter()
                    .map(|e| output_config.error_to_json(e))
                    .collect();
                let json = serde_json::json!({
                    "success": false,
                    "file": input,
                    "diagnostics": diagnostics,
                    "duration_ms": start_time.elapsed().as_millis() as u64,
                });
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json).unwrap_or_default()
                );
            } else {
                output_config.report_errors(&errors, Some(&source));
            }
            return Err(format!(
                "Type check failed with {} error{}",
                errors.len(),
                if errors.len() == 1 { "" } else { "s" }
            )
            .into());
        }
    }

    Ok(())
}

async fn handle_build(
    input: String,
    output: Option<String>,
    lib_paths: Vec<PathBuf>,
    opt_level: u8,
    memory_tier_str: Option<String>,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    // Determine output filename
    let output_file = output.unwrap_or_else(|| {
        Path::new(&input)
            .file_stem()
            .map(|s| format!("{}.wasm", s.to_string_lossy()))
            .unwrap_or_else(|| "output.wasm".to_string())
    });

    if output_config.shows_progress() {
        println!(
            "Building {input} -> {output_file} (optimization: -O{opt_level} {})",
            opt_level_description(opt_level)
        );

        if !lib_paths.is_empty() {
            println!("Library paths: {:?}", lib_paths);
        }
    }

    let explicit_tier = parse_memory_tier_flag(memory_tier_str.as_deref())?;
    let target_default = clean_language_compiler::MemoryTier::default_for_target("auto");

    let (wasm_binary, build_state) = compile_entry(
        &input,
        lib_paths,
        opt_level,
        explicit_tier,
        target_default,
        false,
        output_config,
    )?;

    write_build_outputs(
        &input,
        &output_file,
        &wasm_binary,
        &build_state,
        opt_level,
        output_config,
    )?;

    if output_config.json_mode {
        print_success_json(&input, &output_file, &wasm_binary);
    } else if output_config.shows_progress() {
        println!("Build successful! Generated {output_file}");
    }

    Ok(())
}

/// Plugin build state captured during compilation (`_build_state_set`).
type BuildStateSnapshot = std::collections::BTreeMap<String, String>;

/// Compile `input` through the multi-file pipeline shared by `build`,
/// `compile` and `serve`. On failure the errors are reported once, with the
/// entry source for context, and a short summary error is returned.
///
/// The second element of the result is the build_state snapshot populated by
/// plugin `_build_state_set` calls during `expand_block`; it feeds the
/// artifact orchestrator and the build manifest so `has_build_state.*`
/// predicates and the manifest's `build_state` field reflect compile-time
/// writes (PLUGIN_BUILD_STATE_NOT_PERSISTED).
fn compile_entry(
    input: &str,
    search_paths: Vec<PathBuf>,
    opt_level: u8,
    explicit_tier: Option<clean_language_compiler::MemoryTier>,
    target_default: clean_language_compiler::MemoryTier,
    release: bool,
    output_config: &OutputConfig,
) -> Result<(Vec<u8>, BuildStateSnapshot), Box<dyn std::error::Error>> {
    let result = if release {
        clean_language_compiler::compile_multi_file_release(
            input,
            search_paths,
            opt_level,
            explicit_tier,
            target_default,
        )
    } else {
        clean_language_compiler::compile_multi_file_with_memory_tier(
            input,
            search_paths,
            opt_level,
            explicit_tier,
            target_default,
            false,
        )
    };
    result.map_err(|errors| {
        let source = fs::read_to_string(input).ok();
        output_config.report_errors(&errors, source.as_deref());
        clean_language_compiler::telemetry::report_compile_failure(
            &errors,
            input,
            source.as_deref(),
        );
        format!(
            "Compilation failed with {} error{}",
            errors.len(),
            if errors.len() == 1 { "" } else { "s" }
        )
        .into()
    })
}

/// Write the main WASM, any plugin-declared `[[artifacts]]` and the build
/// manifest next to `output`.
fn write_build_outputs(
    input: &str,
    output: &str,
    wasm_binary: &[u8],
    build_state: &BuildStateSnapshot,
    opt_level: u8,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(parent) = Path::new(output)
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
    {
        fs::create_dir_all(parent)?;
    }
    fs::write(output, wasm_binary)?;

    let quiet = !output_config.shows_progress();
    // Plugin Contracts v2 — declarative artifact orchestration. Loaded
    // plugins that declare `[[artifacts]]` entries in their plugin.toml drive
    // the artifact pass. See contracts/artifacts.md §7.
    let extra_artifacts = orchestrate_artifacts(input, output, opt_level, quiet, build_state)?;

    // Plugin Contracts v2 — emit build-manifest.json alongside the WASM so
    // hosts can locate artifacts by purpose rather than path coincidence.
    // See foundation/spec/plugins/contracts/artifacts.md §5.
    write_build_manifest(
        Path::new(output),
        wasm_binary,
        extra_artifacts,
        Some(Path::new(input)),
        quiet,
        build_state,
    );
    Ok(())
}

/// `--json` success result for `build` and `compile`.
fn print_success_json(input: &str, output: &str, wasm_binary: &[u8]) {
    let json = serde_json::json!({
        "success": true,
        "file": input,
        "output": output,
        "bytes": wasm_binary.len(),
    });
    println!(
        "{}",
        serde_json::to_string_pretty(&json).unwrap_or_default()
    );
}

/// Plugin Contracts v2 — orchestrate `[[artifacts]]` emission for the build.
///
/// Discovers loaded plugins and runs the declarative artifact orchestrator
/// (predicate-driven, per `contracts/artifacts.md` §7) for plugins that
/// declare `[[artifacts]]`.
///
/// Called from BOTH `handle_build` and `handle_compile`. Prior to this
/// extraction the orchestrator ran only in `handle_build`, so `cln compile`
/// silently dropped declared artifacts (e.g. frame.ui's `frontend.wasm`)
/// even when the manifest's `required_when` predicate matched. See
/// `compiler-build-state-bridge-runtime-trap.md` — second lead.
#[allow(clippy::type_complexity)]
fn orchestrate_artifacts(
    input: &str,
    output_file: &str,
    opt_level: u8,
    quiet: bool,
    build_state: &std::collections::BTreeMap<String, String>,
) -> Result<
    Vec<(
        String,
        String,
        &'static str,
        bool,
        &'static str,
        Vec<u8>,
        Option<String>,
    )>,
    Box<dyn std::error::Error>,
> {
    let mut extra_artifacts: Vec<(
        String,
        String,
        &'static str,
        bool,
        &'static str,
        Vec<u8>,
        Option<String>,
    )> = Vec::new();

    let loaded_manifests = clean_language_compiler::discover_plugin_manifests(input);
    let any_plugin_declares_artifacts = loaded_manifests.values().any(|m| !m.artifacts.is_empty());

    if any_plugin_declares_artifacts {
        let main_wasm_path = PathBuf::from(output_file);
        let output_dir = main_wasm_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));

        // build_state is the snapshot returned by the compile pass — it
        // contains every `_build_state_set` write made by plugins during
        // `expand_block`. Cloning is cheap (small BTreeMap) and lets us hand
        // ownership to EmitContext while keeping the caller's reference live
        // for the manifest writer downstream.
        let ctx = clean_language_compiler::plugin_artifacts::EmitContext {
            entry_path: Path::new(input),
            output_dir: &output_dir,
            opt_level,
            in_nested_build: false,
            build_state: build_state.clone(),
            plugin_dirs: clean_language_compiler::discover_plugin_dirs(input),
        };

        match clean_language_compiler::plugin_artifacts::orchestrate(&loaded_manifests, &ctx) {
            Ok((emitted, warnings)) => {
                for w in warnings {
                    if !quiet {
                        eprintln!("warning: {}", w);
                    }
                }
                for art in emitted {
                    let resolved =
                        clean_language_compiler::plugin_artifacts::resolve_output_relative(
                            &format!("{{output_dir}}/{}", art.path_relative),
                            &output_dir,
                        );
                    if let Some(parent) = resolved.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    fs::write(&resolved, &art.bytes)?;
                    if !quiet {
                        println!(
                            "Artifact `{}` produced by `{}` → {} ({} bytes)",
                            art.name,
                            art.source_plugin,
                            resolved.display(),
                            art.bytes.len()
                        );
                    }
                    extra_artifacts.push((
                        art.name,
                        art.path_relative,
                        Box::leak(art.purpose.into_boxed_str()),
                        art.public,
                        Box::leak(art.content_type.into_boxed_str()),
                        art.bytes,
                        Some(art.source_plugin),
                    ));
                }
            }
            Err(e) => {
                eprintln!("error: artifact orchestration failed: {}", e);
                return Err(Box::new(std::io::Error::other(format!(
                    "artifact orchestration failed: {}",
                    e
                ))));
            }
        }
    }

    Ok(extra_artifacts)
}

/// Build a manifest describing every artifact this build produced and write
/// it as a sibling of `main_wasm_path`. Plugin Contracts v2 —
/// `foundation/spec/plugins/contracts/artifacts.md` §5. Emits unconditionally
/// so hosts can consume the manifest before any plugin opts into v2.
///
/// `extra_artifacts` carries additional artifacts emitted alongside the main
/// WASM (e.g. `frontend.wasm`) as `(name, path_relative, purpose, public,
/// content_type, bytes, source_plugin)` tuples.
///
/// `entry_path` is the .cln file the build was invoked on; it's used to
/// re-discover plugins and extract their callback contracts for the
/// `callbacks` field per contracts/bridge-host-classes.md §4.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
fn write_build_manifest(
    main_wasm_path: &Path,
    main_wasm_bytes: &[u8],
    extra_artifacts: Vec<(
        String,
        String,
        &'static str,
        bool,
        &'static str,
        Vec<u8>,
        Option<String>,
    )>,
    entry_path: Option<&Path>,
    quiet: bool,
    build_state: &std::collections::BTreeMap<String, String>,
) {
    let mut manifest =
        clean_language_compiler::build_manifest::BuildManifest::new(env!("CARGO_PKG_VERSION"));
    let main_name = main_wasm_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("app.wasm")
        .to_string();
    manifest.add_artifact(
        main_name.clone(),
        main_name,
        "main_module",
        false,
        "application/wasm",
        main_wasm_bytes,
        None,
    );
    for (name, path_relative, purpose, public, content_type, bytes, source_plugin) in
        extra_artifacts
    {
        manifest.add_artifact(
            name,
            path_relative,
            purpose,
            public,
            content_type,
            &bytes,
            source_plugin,
        );
    }
    // Resolve callback contracts so hosts can read the dispatch mapping
    // (e.g. `_ui_render_page` → component_tag_render → frame.ui)
    // without re-parsing every plugin.toml. Empty when no plugin declares
    // callbacks; the plugin validation already ran in the compile path.
    if let Some(entry) = entry_path {
        for cb in clean_language_compiler::discover_callback_contracts(entry) {
            manifest.add_callback(cb);
        }
    }
    // Plugin Contracts v2 §2.5 — snapshot the per-build state for hosts.
    // `build_state` was extracted from the in-flight registry by the compile
    // pass and threaded into this function, so it reflects every
    // `_build_state_set` write made during plugin `expand_block`. Always
    // populate it (even when `entry_path` is None) so the manifest field is
    // never silently missing.
    manifest.set_build_state(build_state.clone());
    match manifest.write_alongside(main_wasm_path) {
        Ok(path) => {
            if !quiet {
                println!("Build manifest: {}", path.display());
            }
        }
        Err(e) => {
            // Manifest emission must not fail the build; clean-server gracefully
            // falls back to the v1 path-probing behavior when the manifest is
            // absent (contracts/migration.md §4 phase B).
            eprintln!("warning: failed to write build manifest: {}", e);
        }
    }
}

/// Options of one `cln compile` invocation (also used by `cln serve`).
struct CompileRequest {
    input: String,
    output: String,
    opt_level: u8,
    target: String,
    memory_tier: Option<String>,
    release: bool,
    strict_hosts: bool,
    emit_heap_probes: bool,
    emit_bridge_probes: bool,
    plugin_override: Vec<String>,
}

async fn handle_compile(
    request: CompileRequest,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let CompileRequest {
        input,
        output,
        opt_level,
        target,
        memory_tier: memory_tier_str,
        release,
        strict_hosts,
        emit_heap_probes,
        emit_bridge_probes,
        plugin_override,
    } = request;

    // --plugin-override validation runs before any codegen setup so a bad flag
    // fails fast without side effects on the compile pipeline overrides below.
    if !plugin_override.is_empty() {
        let source_for_check = std::fs::read_to_string(&input).map_err(|e| {
            format!(
                "Failed to read '{}' for --plugin-override validation: {}",
                input, e
            )
        })?;
        apply_plugin_overrides(
            &plugin_override,
            &[(input.clone(), source_for_check)],
            !output_config.shows_progress(),
        )?;
    } else {
        clean_language_compiler::set_plugin_overrides(std::collections::HashMap::new());
    }

    // Plugin Contracts v2 — thread `--target` and `--strict-hosts` into the
    // compile pipeline via thread-local overrides so the codegen bridge-host
    // validator uses the right host class (browser/server). Without this the
    // validator silently defaulted to "server" and replaced every
    // browser-only bridge call with a `0`-returning stub.
    // See bridge-host-classes.md §6 and `set_target_host_class_override`.
    clean_language_compiler::set_target_host_class_override(
        clean_language_compiler::target_to_host_class(&target).map(str::to_string),
    );
    clean_language_compiler::set_strict_hosts_override(strict_hosts);
    // STATE-A heap-probe hunt — thread --emit-heap-probes and its
    // bridge-scoped superset --emit-bridge-probes. Both feed the same
    // callsite table + `.probes.json` sidecar.
    clean_language_compiler::set_emit_heap_probes_override(emit_heap_probes);
    clean_language_compiler::set_emit_bridge_probes_override(emit_bridge_probes);

    // Plugin Contracts v2 Phase B — when building a plugin, resolve the
    // Clean Runtime ABI version from the sibling plugin.toml's
    // [compatibility].abi_version (default 1.0.0) and stash it for the
    // codegen stage to stamp into the WASM as a `clean.abi_version` custom
    // section. Cleared for every other target so user-code builds carry no
    // stamp per foundation/spec/plugins/contracts/runtime-abi.md §4
    // ("user code doesn't get the stamp — it's plugin-specific").
    if target == "plugin" {
        let abi = clean_language_compiler::resolve_plugin_abi_version_for_path(Path::new(&input));
        clean_language_compiler::set_plugin_abi_version_override(Some(abi));
    } else {
        clean_language_compiler::set_plugin_abi_version_override(None);
    }
    if output_config.shows_progress() {
        let target_info = if target != "server" {
            format!(" [target: {}]", target)
        } else {
            String::new()
        };
        println!(
            "Compiling {input} to {output} (optimization: -O{opt_level} {}){target_info}",
            opt_level_description(opt_level)
        );
    }

    // The input file's directory is the module search path.
    let search_paths = match Path::new(&input).parent() {
        Some(parent) if !parent.as_os_str().is_empty() => vec![parent.to_path_buf()],
        _ => vec![PathBuf::from(".")],
    };

    tracing::debug!(
        input = %input,
        opt_level = opt_level,
        target = %target,
        search_paths = ?search_paths,
        "Starting multi-file compilation"
    );

    // Parse explicit CLI tier (if any) and compute target default
    let explicit_tier = parse_memory_tier_flag(memory_tier_str.as_deref())?;
    let target_default = clean_language_compiler::MemoryTier::default_for_target(&target);

    // Multi-file compilation resolves `import "path/to/file.cln"` as well as
    // module imports like `import Math`.
    let (wasm_binary, build_state) = compile_entry(
        &input,
        search_paths,
        opt_level,
        explicit_tier,
        target_default,
        release,
        output_config,
    )?;

    // Plugin Contracts v2 — the orchestrator runs for `cln compile` as well
    // as `cln build`, so plugin-declared [[artifacts]] (e.g. frame.ui's
    // frontend.wasm with required_when = "has_client_init") are produced and
    // recorded in the build manifest.
    write_build_outputs(
        &input,
        &output,
        &wasm_binary,
        &build_state,
        opt_level,
        output_config,
    )?;

    // STATE-A heap-probe hunt — when `--emit-heap-probes` is on, drain the
    // callsite list captured during codegen and write it to a
    // `<output>.probes.json` sidecar. The sidecar maps `callsite_id` back to
    // caller + source location so node-server's `_probe_ptr_dump` output
    // can be correlated with the source `.cln` that produced it.
    if emit_heap_probes || emit_bridge_probes {
        let callsites = clean_language_compiler::take_heap_probe_callsites();
        let module_name = Path::new(&output)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "output.wasm".to_string());
        let sidecar = serde_json::json!({
            "version": 1,
            "module": module_name,
            "callsites": callsites,
        });
        let sidecar_path = format!("{}.probes.json", output);
        fs::write(&sidecar_path, serde_json::to_vec_pretty(&sidecar)?)?;
        if output_config.shows_progress() {
            println!(
                "Wrote heap-probe sidecar: {} ({} callsites)",
                sidecar_path,
                callsites.len()
            );
        }
    }

    if output_config.json_mode {
        print_success_json(&input, &output, &wasm_binary);
    } else if output_config.shows_progress() {
        println!("Successfully compiled to {output}");
    }

    // PLUGIN-BUILD-STAMP — stamp `built_with_compiler` into an adjacent
    // plugin.toml so wasm_loader's check_plugin_build_compatibility recognises
    // freshly-rebuilt plugins. Without the stamp every load emits a "plugin
    // has no build stamp" warning even on a fresh rebuild, and the warning's
    // "rebuild with build.sh" hint becomes a misleading feedback loop.
    //
    // No target gate: presence of plugin.toml next to the output WASM is the
    // signal. Framework build.sh scripts are inconsistent about passing
    // --target=plugin (frame.auth/canvas/data don't), so gating on the flag
    // would silently skip half the plugins. The stamp itself is meta-info
    // that affects nothing except plugin loading — a false positive on a
    // non-plugin compile that happens to live next to a plugin.toml is harmless.
    stamp_plugin_toml_if_present(&output, output_config);

    Ok(())
}

/// After a successful plugin compile, stamp the adjacent plugin.toml's
/// `[build] built_with_compiler` field so wasm_loader's compatibility check
/// can recognise the build. Scans the output file's parent and grandparent
/// for a plugin.toml — matches the cleen layout where build.sh writes the
/// WASM alongside or one directory below the manifest.
fn stamp_plugin_toml_if_present(output_file: &str, output_config: &OutputConfig) {
    let out_path = Path::new(output_file);
    let candidates = [
        out_path.parent().map(|p| p.join("plugin.toml")),
        out_path
            .parent()
            .and_then(|p| p.parent())
            .map(|p| p.join("plugin.toml")),
    ];

    for candidate in candidates.iter().flatten() {
        if candidate.exists() {
            if let Err(e) = write_build_stamp(candidate) {
                eprintln!("warning: could not stamp {}: {}", candidate.display(), e);
            } else if output_config.shows_progress() {
                eprintln!(
                    "[Plugin Build] Stamped {} with compiler {}",
                    candidate.display(),
                    env!("CARGO_PKG_VERSION")
                );
            }
            return;
        }
    }
}

/// Writes or replaces `built_with_compiler = "<ver>"` inside the [build]
/// section of a plugin.toml without disturbing other content or comments.
fn write_build_stamp(toml_path: &Path) -> std::io::Result<()> {
    let content = fs::read_to_string(toml_path)?;
    fs::write(
        toml_path,
        stamp_build_section(&content, env!("CARGO_PKG_VERSION")),
    )
}

/// `content` with `[build].built_with_compiler` set to `version`: the key's
/// line is replaced when `[build]` already has it, inserted after the
/// `[build]` header when it does not, and a `[build]` section is appended
/// when there is none. Mentions of the key in comments or other sections are
/// left alone, and a trailing newline is kept.
fn stamp_build_section(content: &str, version: &str) -> String {
    let stamp_line = format!("built_with_compiler = \"{}\"", version);
    let is_stamp_key = |line: &str| {
        line.trim_start()
            .strip_prefix("built_with_compiler")
            .is_some_and(|rest| rest.trim_start().starts_with('='))
    };
    let section_of = |line: &str| {
        let t = line.trim();
        (t.starts_with('[') && !t.starts_with("[["))
            .then(|| t.trim_matches(|c| c == '[' || c == ']').trim().to_string())
    };

    let lines: Vec<&str> = content.lines().collect();
    let mut section = String::new();
    let mut build_header: Option<usize> = None;
    let mut existing_key: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        if let Some(name) = section_of(line) {
            section = name;
            if section == "build" && build_header.is_none() {
                build_header = Some(i);
            }
        } else if section == "build" && existing_key.is_none() && is_stamp_key(line) {
            existing_key = Some(i);
        }
    }

    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    match (existing_key, build_header) {
        (Some(i), _) => out[i] = stamp_line,
        (None, Some(h)) => out.insert(h + 1, stamp_line),
        (None, None) => {
            while out.last().is_some_and(|l| l.trim().is_empty()) {
                out.pop();
            }
            if !out.is_empty() {
                out.push(String::new());
            }
            out.push("[build]".to_string());
            out.push(stamp_line);
            return out.join("\n") + "\n";
        }
    }
    let mut joined = out.join("\n");
    if content.ends_with('\n') {
        joined.push('\n');
    }
    joined
}

/// Parse `--memory-tier` CLI flag value into `Option<MemoryTier>`.
///
/// Returns `Ok(Some(tier))` if explicitly provided, `Ok(None)` if absent,
/// or `Err` if the provided string is not a valid tier name.
fn parse_memory_tier_flag(
    tier_str: Option<&str>,
) -> Result<Option<clean_language_compiler::MemoryTier>, Box<dyn std::error::Error>> {
    match tier_str {
        Some(s) => {
            let tier = clean_language_compiler::MemoryTier::from_str(s).ok_or_else(|| {
                format!(
                    "Unknown memory tier '{}'. Valid values: embedded, minimal, standard, heavy, canvas",
                    s
                )
            })?;
            Ok(Some(tier))
        }
        None => Ok(None),
    }
}

/// Add the `.cln` test files `arg` names to `out`: the file itself, or the
/// `.cln` files directly inside a directory (sorted).
fn collect_test_files(arg: &str, out: &mut Vec<String>) -> Result<(), Box<dyn std::error::Error>> {
    let p = Path::new(arg);
    if p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("cln") {
        out.push(arg.to_string());
    } else if p.is_dir() {
        let mut found: Vec<String> = fs::read_dir(p)?
            .flatten()
            .map(|entry| entry.path())
            .filter(|ep| ep.is_file() && ep.extension().and_then(|s| s.to_str()) == Some("cln"))
            .filter_map(|ep| ep.to_str().map(str::to_string))
            .collect();
        found.sort();
        out.extend(found);
    } else {
        return Err(format!("'{arg}' is not a .cln file or a directory").into());
    }
    Ok(())
}

/// Split `cln test` arguments into test files and the optional name filter
/// (TST-05): a last positional argument that is neither a `.cln` file nor a
/// directory is the filter.
fn split_test_arguments(
    files: &[String],
    dirs: &[String],
) -> Result<(Vec<String>, Option<String>), Box<dyn std::error::Error>> {
    let mut paths: Vec<&String> = files.iter().collect();
    let filter = match paths.last() {
        Some(last) if paths.len() > 1 || !dirs.is_empty() => {
            let path = Path::new(last.as_str());
            let is_test_path = path.is_dir()
                || (path.is_file() && path.extension().and_then(|s| s.to_str()) == Some("cln"));
            if is_test_path || last.ends_with(".cln") {
                None
            } else {
                paths.pop().cloned()
            }
        }
        _ => None,
    };
    let mut cln_files: Vec<String> = Vec::new();
    for arg in paths.into_iter().chain(dirs.iter()) {
        collect_test_files(arg, &mut cln_files)?;
    }
    Ok((cln_files, filter))
}

/// Whether a test build exports any test (`_test:<n>:<name>`).
fn exports_tests(wasm: &[u8]) -> bool {
    wasmparser::Parser::new(0)
        .parse_all(wasm)
        .filter_map(Result::ok)
        .any(|payload| match payload {
            wasmparser::Payload::ExportSection(exports) => exports
                .into_iter()
                .filter_map(Result::ok)
                .any(|export| export.name.starts_with("_test:")),
            _ => false,
        })
}

/// `cln test <FILE|DIR>... [<filter>]` (testing.md "Test Execution"): build
/// each file with its `tests:` block (TST-03) and run its tests, one line
/// per test and a `Test Results:` line per file (TST-06); `start:` does not
/// run (TST-08).
async fn handle_test(
    dirs: Vec<String>,
    files: Vec<String>,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let (cln_files, filter) = split_test_arguments(&files, &dirs)?;

    if cln_files.is_empty() {
        return Err("no test files given. Usage: cln test <FILE.cln|DIR>... [<filter>]".into());
    }

    // Only wasmtime_runner runs a test build, so there is no fallback to
    // another runner: a run that cannot see failures must not pass.
    let runner = find_wasmtime_runner()?;

    // Under --quiet and --json the runner's output is captured: --quiet shows
    // it only for files that failed, --json reports it in the summary.
    let capture = !output_config.shows_progress();

    // Compiled test modules live in a private directory removed on return.
    let work_dir = tempfile::Builder::new().prefix("cln-test-").tempdir()?;
    let mut any_failed = false;
    let mut json_results: Vec<serde_json::Value> = Vec::new();
    for (index, cln_path) in cln_files.iter().enumerate() {
        if output_config.shows_progress() {
            if index > 0 {
                println!();
            }
            println!("Running tests for {cln_path}...");
            println!();
        }
        let source = match fs::read_to_string(cln_path) {
            Ok(s) => s,
            Err(e) => {
                any_failed = true;
                if output_config.json_mode {
                    json_results.push(serde_json::json!({
                        "file": cln_path,
                        "passed": false,
                        "error": format!("cannot read '{cln_path}': {e}"),
                    }));
                } else {
                    eprintln!("  Cannot read '{cln_path}': {e}");
                }
                continue;
            }
        };

        let compiled = clean_language_compiler::with_tests(|| {
            clean_language_compiler::compile_with_file(&source, cln_path)
        });
        let wasm_binary = match compiled {
            Ok(b) => b,
            Err(errors) => {
                any_failed = true;
                if output_config.json_mode {
                    json_results.push(serde_json::json!({
                        "file": cln_path,
                        "passed": false,
                        "diagnostics": errors
                            .iter()
                            .map(|e| output_config.error_to_json(e))
                            .collect::<Vec<_>>(),
                    }));
                } else {
                    output_config.report_errors(&errors, Some(&source));
                }
                continue;
            }
        };

        // A file without tests is reported, not failed or run.
        if !exports_tests(&wasm_binary) {
            if output_config.json_mode {
                json_results.push(serde_json::json!({
                    "file": cln_path,
                    "passed": true,
                    "output": ["no tests found"],
                }));
            } else if output_config.shows_progress() {
                println!("no tests found");
            }
            continue;
        }

        let temp_wasm = work_dir.path().join(format!("test_{index}.wasm"));
        fs::write(&temp_wasm, &wasm_binary)?;
        let mut command = std::process::Command::new(&runner);
        command.arg("--tests");
        if let Some(filter) = &filter {
            command.arg("--filter").arg(filter);
        }
        command.arg(&temp_wasm);
        let launch_error = |e: std::io::Error| {
            format!(
                "Failed to launch wasmtime_runner '{}': {e}",
                runner.display()
            )
        };

        if !capture {
            let status = command.status().map_err(launch_error)?;
            any_failed |= !status.success();
            continue;
        }

        let output = command.output().map_err(launch_error)?;
        let passed = output.status.success();
        any_failed |= !passed;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if output_config.json_mode {
            let mut entry = serde_json::json!({
                "file": cln_path,
                "passed": passed,
                "output": stdout.lines().collect::<Vec<_>>(),
            });
            if !passed && !stderr.trim().is_empty() {
                entry["error"] = serde_json::json!(stderr.trim_end());
            }
            json_results.push(entry);
        } else if !passed {
            eprintln!("Tests failed in: {cln_path}");
            print!("{stdout}");
            eprint!("{stderr}");
        }
    }

    if output_config.json_mode {
        let summary = serde_json::json!({
            "success": !any_failed,
            "files": json_results,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&summary).unwrap_or_default()
        );
    }

    if any_failed {
        Err("One or more test files had failures".into())
    } else {
        Ok(())
    }
}

async fn handle_debug(
    input: String,
    show_ast: bool,
    check_style: bool,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    if output_config.shows_progress() {
        println!("🔍 Debugging Clean Language file: {input}\n");
    }

    let source = read_source(&input)?;

    if show_ast && !output_config.json_mode {
        print_parsed_ast(&source, &input, output_config)?;
    }

    let compile_result = compile_with_file(&source, &input);
    let style_issues = if check_style {
        DebugUtils::validate_style(&source)
    } else {
        Vec::new()
    };

    if output_config.json_mode {
        let mut json = serde_json::json!({
            "success": compile_result.is_ok(),
            "file": input,
            "diagnostics": match &compile_result {
                Ok(_) => Vec::new(),
                Err(errors) => errors.iter().map(|e| output_config.error_to_json(e)).collect(),
            },
        });
        if let Ok(wasm_binary) = &compile_result {
            json["wasm_size_bytes"] = serde_json::json!(wasm_binary.len());
        }
        if check_style {
            json["style_issues"] = serde_json::json!(style_issues);
        }
        if show_ast {
            // Parse errors are already in `diagnostics` from the compile.
            if let Ok(ast) = clean_language_compiler::parse_to_ast(&source, &input) {
                json["ast"] = serde_json::to_value(&ast).unwrap_or_default();
            }
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&json).unwrap_or_default()
        );
    } else {
        match &compile_result {
            Ok(wasm_binary) => {
                if output_config.shows_progress() {
                    println!(
                        "✅ Compilation successful: {} bytes of WASM generated",
                        wasm_binary.len()
                    );
                }
            }
            Err(errors) => {
                output_config.report_errors(errors, Some(&source));
            }
        }

        if check_style {
            // Style issues are the output asked for, so --quiet keeps them.
            if output_config.shows_progress() {
                println!("\n=== Style Validation ===");
                if style_issues.is_empty() {
                    println!("✅ No style issues found");
                } else {
                    println!("🎨 Style Issues Found:");
                }
            }
            for issue in &style_issues {
                println!("  {issue}");
            }
        }
    }

    match compile_result {
        Ok(_) => Ok(()),
        Err(errors) => Err(format!("Compilation failed with {} errors", errors.len()).into()),
    }
}

async fn handle_lint(
    input: String,
    errors_only: bool,
    plugin_override: Vec<String>,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let progress = output_config.shows_progress();
    if progress {
        println!("🧹 Linting: {input}");
    }

    let path = Path::new(&input);
    let files_to_lint = if path.is_file() {
        vec![input.clone()]
    } else if path.is_dir() {
        let mut clean_files = Vec::new();
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                if let Some(ext) = entry.path().extension() {
                    if ext == "cln" {
                        if let Some(path_str) = entry.path().to_str() {
                            clean_files.push(path_str.to_string());
                        }
                    }
                }
            }
        }
        clean_files.sort();
        clean_files
    } else {
        return Err(format!("'{input}' is not a valid file or directory").into());
    };

    if files_to_lint.is_empty() {
        if output_config.json_mode {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "success": true,
                    "files": [],
                }))
                .unwrap_or_default()
            );
        } else if progress {
            println!("No Clean Language files found to lint");
        }
        return Ok(());
    }

    // Read every file up-front so --plugin-override validation sees the union
    // of `plugins:` blocks across the whole lint set. A read error here is
    // treated as an empty source for override matching — the individual file
    // lint step below will surface the read error with its own message.
    if !plugin_override.is_empty() {
        let sources: Vec<(String, String)> = files_to_lint
            .iter()
            .map(|f| {
                let src = fs::read_to_string(f).unwrap_or_default();
                (f.clone(), src)
            })
            .collect();
        apply_plugin_overrides(&plugin_override, &sources, !progress)?;
    } else {
        clean_language_compiler::set_plugin_overrides(std::collections::HashMap::new());
    }

    let mut total_errors = 0;
    let mut unreadable_files = 0;
    let mut json_files: Vec<serde_json::Value> = Vec::new();

    for file_path in &files_to_lint {
        if progress {
            println!("\n📄 Linting: {file_path}");
        }

        let source = match fs::read_to_string(file_path) {
            Ok(content) => content,
            Err(e) => {
                unreadable_files += 1;
                if output_config.json_mode {
                    json_files.push(serde_json::json!({
                        "file": file_path,
                        "error": format!("cannot read '{file_path}': {e}"),
                    }));
                } else {
                    eprintln!("  ❌ Error reading file: {e}");
                }
                continue;
            }
        };

        // Use 7-stage pipeline for linting
        let diagnostics = match compile_with_file(&source, file_path) {
            Ok(_) => {
                if progress {
                    println!("  ✅ No compilation errors found");
                }
                Vec::new()
            }
            Err(errors) => {
                total_errors += errors.len();
                if output_config.json_mode {
                    errors
                        .iter()
                        .map(|e| output_config.error_to_json(e))
                        .collect()
                } else {
                    output_config.report_errors(&errors, Some(&source));
                    Vec::new()
                }
            }
        };

        let style_issues = if errors_only {
            Vec::new()
        } else {
            DebugUtils::validate_style(&source)
        };

        // Contract 5 Phase B: run the plugin lint pass on this file.
        // Non-blocking per spec §5.
        if output_config.json_mode {
            json_files.push(serde_json::json!({
                "file": file_path,
                "diagnostics": diagnostics,
                "style_issues": style_issues,
                "lint": contract5_lint_json(&source, file_path),
            }));
        } else {
            for issue in &style_issues {
                println!("  ⚠️  {issue}");
            }
            run_contract5_lint(&source, file_path);
        }
    }

    if output_config.json_mode {
        let json = serde_json::json!({
            "success": total_errors == 0 && unreadable_files == 0,
            "files_checked": files_to_lint.len(),
            "compilation_errors": total_errors,
            "files": json_files,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&json).unwrap_or_default()
        );
    } else if progress {
        println!("\n=== Lint Summary ===");
        println!("Files checked: {}", files_to_lint.len());
        println!("Compilation errors: {total_errors}");
    }

    if unreadable_files > 0 {
        return Err(format!("{unreadable_files} file(s) could not be read").into());
    }
    if total_errors > 0 {
        return Err(format!("Lint found {total_errors} compilation error(s)").into());
    }
    Ok(())
}

/// The Contract 5 Phase B plugin lint results for `--json` output: the
/// same diagnostics [`run_contract5_lint`] prints, one JSON object each.
fn contract5_lint_json(source: &str, file_path: &str) -> Vec<serde_json::Value> {
    use clean_language_compiler::plugins::lint::{LintSeverity, PluginLintReport};

    let compiler_entry = |code: &str, plugin: Option<&str>, message: String| {
        serde_json::json!({
            "source": "compiler",
            "severity": "warning",
            "code": code,
            "plugin": plugin,
            "message": message,
        })
    };

    let reports = match clean_language_compiler::lint_source(source, file_path, "warning") {
        Ok(reports) => reports,
        Err(errors) => {
            return errors
                .iter()
                .map(|e| {
                    compiler_entry(
                        "LINT001",
                        None,
                        format!("plugin-lint pass could not run: {}", e.message()),
                    )
                })
                .collect();
        }
    };

    let mut entries = Vec::new();
    for report in &reports {
        match report {
            PluginLintReport::Ok {
                plugin_name,
                diagnostics,
                invalid_summary,
                raw_json: _,
            } => {
                for d in diagnostics {
                    entries.push(serde_json::json!({
                        "source": plugin_name,
                        "severity": match d.severity {
                            LintSeverity::Error => "error",
                            LintSeverity::Warning => "warning",
                            LintSeverity::Info => "info",
                        },
                        "code": d.code,
                        "file": d.location.file,
                        "line": d.location.line,
                        "column": d.location.column,
                        "message": d.message,
                        "hint": d.hint,
                    }));
                }
                for reason in invalid_summary {
                    entries.push(compiler_entry(
                        "LINT002",
                        Some(plugin_name),
                        format!("diagnostic entry dropped during parsing: {reason}"),
                    ));
                }
            }
            PluginLintReport::Failed {
                plugin_name,
                message,
            } => entries.push(compiler_entry("LINT001", Some(plugin_name), message.clone())),
            PluginLintReport::CodeCollision {
                plugin_name,
                conflicting_code,
                first_seen_from,
            } => entries.push(compiler_entry(
                "LINT003",
                Some(plugin_name),
                format!(
                    "diagnostic code `{conflicting_code}` already claimed by plugin `{first_seen_from}`"
                ),
            )),
        }
    }
    entries
}

/// Contract 5 Phase B lint pass.
///
/// Called from `handle_lint` and (after a successful typecheck) from
/// `handle_check`. Renders structured diagnostics from every participating
/// plugin, plus any LINT001/LINT002/LINT003 diagnostics that arose during
/// the pass. Non-blocking per spec §5 — no matter what plugins report,
/// this function does not fail the caller.
fn run_contract5_lint(source: &str, file_path: &str) {
    use clean_language_compiler::plugins::lint::{LintSeverity, PluginLintReport};

    // Phase B default: config_level = "warning". A `--lint-level` flag
    // that surfaces the choice on the CLI is a Phase D+ addition.
    match clean_language_compiler::lint_source(source, file_path, "warning") {
        Ok(reports) if reports.is_empty() => {
            // No plugins declared, or none had a lint hook — silent success.
        }
        Ok(reports) => {
            for report in &reports {
                match report {
                    PluginLintReport::Ok {
                        plugin_name,
                        diagnostics,
                        invalid_summary,
                        raw_json: _,
                    } => {
                        for d in diagnostics {
                            render_lint_diagnostic(plugin_name, d);
                        }
                        if !invalid_summary.is_empty() {
                            // LINT002 per spec §5: some entries were dropped
                            // during parsing. Render as one warning-level line
                            // per dropped entry so plugin authors can see what
                            // was wrong.
                            eprintln!(
                                "[LINT002] {}: {} diagnostic entr{} dropped during parsing",
                                plugin_name,
                                invalid_summary.len(),
                                if invalid_summary.len() == 1 {
                                    "y"
                                } else {
                                    "ies"
                                }
                            );
                            for reason in invalid_summary {
                                eprintln!("    · {}", reason);
                            }
                        }
                    }
                    PluginLintReport::Failed {
                        plugin_name,
                        message,
                    } => {
                        eprintln!("[LINT001] {}: {}", plugin_name, message);
                    }
                    PluginLintReport::CodeCollision {
                        plugin_name,
                        conflicting_code,
                        first_seen_from,
                    } => {
                        // LINT003 per spec §5: emitted against the SECOND
                        // plugin only. The first plugin's diagnostic is
                        // still rendered normally above.
                        eprintln!(
                            "[LINT003] {}: diagnostic code `{}` already claimed by plugin `{}`",
                            plugin_name, conflicting_code, first_seen_from
                        );
                    }
                }
            }
        }
        Err(errors) => {
            // Plugin loader / parser failed — surface as LINT001 so callers
            // see a plugin-scoped message. The primary compile/check pass
            // above has already surfaced typecheck errors on the same source.
            for e in &errors {
                eprintln!("[LINT001] plugin-lint pass could not run: {}", e.message());
            }
        }
    }

    // Local helper — kept inside run_contract5_lint so the LintSeverity
    // import stays scoped. Renders in a compiler-diagnostic-alike format:
    //   [SOURCE][CODE] file:line:col — message
    //       hint: <optional hint>
    // Errors go to stderr; warnings and info to stdout so the CLI is
    // pipe-friendly for the common "run and grep errors" pattern.
    fn render_lint_diagnostic(
        source: &str,
        d: &clean_language_compiler::plugins::lint::LintDiagnostic,
    ) {
        let severity = match d.severity {
            LintSeverity::Error => "error",
            LintSeverity::Warning => "warning",
            LintSeverity::Info => "info",
        };
        // Format: `[plugin][severity][CODE] file:line:col — message`
        let line = format!(
            "[{}][{}][{}] {}:{}:{} — {}",
            source,
            severity,
            d.code,
            d.location.file,
            d.location.line,
            d.location.column,
            d.message
        );
        match d.severity {
            LintSeverity::Error => eprintln!("{}", line),
            _ => println!("{}", line),
        }
        if let Some(hint) = &d.hint {
            match d.severity {
                LintSeverity::Error => eprintln!("    hint: {}", hint),
                _ => println!("    hint: {}", hint),
            }
        }
    }
}

async fn handle_ast_json(
    input: String,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let source = read_source(&input)?;

    match clean_language_compiler::parse_to_ast(&source, &input) {
        Ok(ast) => {
            println!("{}", serde_json::to_string_pretty(&ast).unwrap_or_default());
        }
        Err(errors) => {
            output_config.report_errors(&errors, Some(&source));
            return Err(format!(
                "Parse failed with {} error{}",
                errors.len(),
                if errors.len() == 1 { "" } else { "s" }
            )
            .into());
        }
    }

    Ok(())
}

async fn handle_parse(
    input: String,
    show_tree: bool,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    let source = read_source(&input)?;

    // Lexing and parsing only (stages 1-2): no type checking, no codegen.
    let ast = match clean_language_compiler::parse_to_ast(&source, &input) {
        Ok(ast) => ast,
        Err(errors) => {
            output_config.report_errors(&errors, Some(&source));
            return Err(format!(
                "Parsing failed with {} error{}",
                errors.len(),
                if errors.len() == 1 { "" } else { "s" }
            )
            .into());
        }
    };

    if show_tree {
        DebugUtils::print_ast(&ast);
    }
    if output_config.shows_progress() {
        println!(
            "Parsed {input}: {} imports, {} functions, {} classes{}",
            ast.imports.len(),
            ast.functions.len(),
            ast.classes.len(),
            if ast.start_function.is_some() {
                ", start block"
            } else {
                ""
            }
        );
    }
    Ok(())
}

async fn handle_run(
    input: String,
    debug: bool,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    if !Path::new(&input).exists() {
        return Err(format!("File '{input}' not found").into());
    }

    let input_path = Path::new(&input);
    match input_path.extension().and_then(|s| s.to_str()) {
        Some("cln") => {
            if output_config.shows_progress() {
                println!("🔧 Compiling Clean Language file: {input}");
            }

            let source = read_source(&input)?;
            if debug {
                eprintln!("[debug] source: {input} ({} bytes)", source.len());
            }
            let wasm_binary = match compile_with_file(&source, &input) {
                Ok(binary) => binary,
                Err(compile_errors) => {
                    output_config.report_errors(&compile_errors, Some(&source));
                    return Err(
                        format!("Compilation failed with {} errors", compile_errors.len()).into(),
                    );
                }
            };
            if debug {
                eprintln!("[debug] compiled: {} bytes of WASM", wasm_binary.len());
            }

            // Hand the module to clean-runner from a private directory that
            // is removed when this function returns.
            let work_dir = tempfile::Builder::new().prefix("cln-run-").tempdir()?;
            let temp_wasm = work_dir.path().join("app.wasm");
            fs::write(&temp_wasm, &wasm_binary)?;
            if output_config.shows_progress() {
                println!("🚀 Running compiled WebAssembly...");
            }
            execute_via_clean_runner(&temp_wasm.to_string_lossy(), debug)
        }
        Some("wasm") => {
            if debug {
                eprintln!("[debug] module: {input}");
            }
            execute_via_clean_runner(&input, debug)
        }
        Some(ext) => Err(format!(
            "Unsupported file extension '.{ext}'. Supported formats: .cln (Clean Language source), .wasm (WebAssembly binary)"
        )
        .into()),
        None => Err(
            "File has no extension. Supported formats: .cln (Clean Language source), .wasm (WebAssembly binary)"
                .into(),
        ),
    }
}

/// Locate the `wasmtime_runner` binary that ships with `cln`.
///
/// Looked up next to the `cln` binary — both as invoked and with symlinks
/// resolved, since `~/.cleen/bin/cln` links into `~/.cleen/versions/<v>/`
/// where the runner lives — then on PATH.
fn find_wasmtime_runner() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let name = if cfg!(windows) {
        "wasmtime_runner.exe"
    } else {
        "wasmtime_runner"
    };
    let exe = std::env::current_exe().ok();
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(exe) = &exe {
        if let Some(dir) = exe.canonicalize().ok().as_deref().and_then(Path::parent) {
            dirs.push(dir.to_path_buf());
        }
        if let Some(dir) = exe.parent() {
            dirs.push(dir.to_path_buf());
        }
    }
    if let Some(candidate) = dirs.iter().map(|d| d.join(name)).find(|c| c.is_file()) {
        return Ok(candidate);
    }

    if std::process::Command::new("wasmtime_runner")
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .is_some()
    {
        return Ok(PathBuf::from("wasmtime_runner"));
    }

    let searched = dirs
        .iter()
        .map(|d| d.display().to_string())
        .collect::<Vec<_>>()
        .join(", ");
    Err(format!(
        "wasmtime_runner not found (looked in {searched} and on PATH). `cln test` needs it to run \
         tests and report failures; it ships with the compiler, so reinstall it with `cleen install <version>`"
    )
    .into())
}

fn find_clean_runner() -> Result<String, Box<dyn std::error::Error>> {
    // 1. cleen-managed location: ~/.cleen/clean-runner/<version>/clean-runner (highest semver)
    if let Some(base) = dirs::home_dir().map(|h| h.join(".cleen").join("clean-runner")) {
        if let Some(found) = newest_versioned_binary(&base, "clean-runner") {
            return Ok(found.to_string_lossy().into_owned());
        }
    }

    // 2. Fall back to PATH
    if std::process::Command::new("clean-runner")
        .arg("--version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .is_some()
    {
        return Ok("clean-runner".to_string());
    }

    Err("clean-runner not found under ~/.cleen/clean-runner/<version>/ or on PATH".into())
}

fn execute_via_clean_runner(
    wasm_path: &str,
    debug: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let runner = find_clean_runner()?;
    if debug {
        eprintln!("[debug] runner: {runner}");
    }
    let status = std::process::Command::new(&runner)
        .arg(wasm_path)
        .status()
        .map_err(|e| format!("Failed to launch clean-runner '{runner}': {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!(
            "clean-runner exited with code {}",
            status.code().unwrap_or(-1)
        )
        .into())
    }
}

fn handle_explain(
    code: &str,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    use clean_language_compiler::error::catalog;

    let Some(entry) = catalog::lookup(code) else {
        let known: Vec<&str> = catalog::all().iter().map(|e| e.code.as_str()).collect();
        let message = format!(
            "Unknown error code '{}'. Known codes: {}",
            code.trim(),
            known.join(", ")
        );
        if output_config.json_mode {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "success": false,
                    "code": code.trim().to_uppercase(),
                    "error": message,
                }))?
            );
        }
        return Err(message.into());
    };

    if output_config.json_mode {
        let json = serde_json::json!({
            "success": true,
            "code": entry.code,
            "name": entry.name,
            "family": entry.family,
            "category": entry.category,
            "severity": entry.severity,
            "phase": entry.phase,
            "summary": entry.summary,
            "title": entry.title,
            "details": entry.details,
        });
        println!("{}", serde_json::to_string_pretty(&json)?);
        return Ok(());
    }

    let bold = output_config.paint("\x1b[1m");
    let cyan = output_config.paint("\x1b[36m");
    let reset = output_config.paint("\x1b[0m");
    let title = entry.title.as_deref().unwrap_or(&entry.name);
    println!();
    let severity = if entry.severity.is_empty() {
        "retired".to_string()
    } else {
        entry.severity.to_lowercase()
    };
    println!("{bold}{}[{}]{reset}: {}", severity, entry.code, title);
    println!();
    println!("{cyan}Category:{reset} {}", entry.category);
    println!("{cyan}Name:{reset}     {}", entry.name);
    println!();
    println!("{}", entry.summary);
    if let Some(details) = &entry.details {
        if !details.is_empty() {
            println!();
            println!("{details}");
        }
    }
    println!();
    Ok(())
}

fn handle_mcp_config(format: &str) -> Result<(), Box<dyn std::error::Error>> {
    // Find the cln binary path
    let cln_path = std::env::current_exe()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|_| "cln".to_string());

    match format {
        "claude-desktop" | "claude" => {
            let config = serde_json::json!({
                "mcpServers": {
                    "clean-language": {
                        "command": cln_path,
                        "args": ["mcp-server"]
                    }
                }
            });
            println!("{}", serde_json::to_string_pretty(&config)?);
            eprintln!();
            eprintln!("Add the JSON above to your claude_desktop_config.json file.");
            eprintln!("Location: ~/Library/Application Support/Claude/claude_desktop_config.json");
        }
        "vscode" | "cursor" => {
            let config = serde_json::json!({
                "mcp": {
                    "servers": {
                        "clean-language": {
                            "command": cln_path,
                            "args": ["mcp-server"]
                        }
                    }
                }
            });
            println!("{}", serde_json::to_string_pretty(&config)?);
            eprintln!();
            eprintln!(
                "Add the JSON above to your VS Code/Cursor settings.json or .vscode/mcp.json"
            );
        }
        "claude-code" => {
            let config = serde_json::json!({
                "mcpServers": {
                    "clean-language": {
                        "command": cln_path,
                        "args": ["mcp-server"]
                    }
                }
            });
            println!("{}", serde_json::to_string_pretty(&config)?);
            eprintln!();
            eprintln!(
                "Add the JSON above to your .claude/settings.json or project .mcp.json file."
            );
        }
        _ => {
            // Generic format with full instructions
            let config = serde_json::json!({
                "server": {
                    "name": "clean-language",
                    "command": cln_path,
                    "args": ["mcp-server"],
                    "transport": "stdio"
                },
                "instructions": {
                    "step_1": "Start the MCP server: cln mcp-server",
                    "step_2": "The server reads JSON-RPC from stdin, writes to stdout",
                    "step_3": "First call: tools/call get_quick_reference to learn the language",
                    "step_4": "Use 'check' for fast type-checking, 'compile' for WASM output"
                },
                "available_tools": [
                    "get_quick_reference", "check", "compile", "parse",
                    "diagnostics", "explain_error", "list_functions",
                    "list_types", "list_builtins", "get_specification",
                    "list_error_codes", "list_plugins"
                ]
            });
            println!("{}", serde_json::to_string_pretty(&config)?);
            eprintln!();
            eprintln!("Formats: cln mcp-config --format claude-desktop|vscode|claude-code|generic");
        }
    }

    Ok(())
}

// ============================================================================
// Config, dev-queue and report command handlers
// ============================================================================

fn handle_config(
    cmd: ConfigCommands,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    use clean_language_compiler::telemetry::TelemetryConfig;

    // Keys and values are restricted by clap (`telemetry`, `on`/`off`).
    match cmd {
        ConfigCommands::Get { .. } => {
            let config = TelemetryConfig::load();
            if output_config.json_mode {
                println!("{}", serde_json::json!({ "telemetry": config.enabled }));
            } else {
                println!("Telemetry: {}", if config.enabled { "on" } else { "off" });
                println!(
                    "When on, a failed compile caused by a toolchain bug is recorded in the local dev queue or answered with the GitHub issue command to report it. Nothing is sent over the network."
                );
            }
        }
        ConfigCommands::Set { value, .. } => {
            let mut config = TelemetryConfig::load();
            config.enabled = value == "on";
            config.save()?;
            if output_config.shows_progress() {
                println!(
                    "Telemetry {}",
                    if config.enabled {
                        "enabled"
                    } else {
                        "disabled"
                    }
                );
            }
        }
    }
    Ok(())
}

fn handle_dev_queue(cmd: DevQueueCommands, json: bool) -> Result<(), Box<dyn std::error::Error>> {
    use clean_language_compiler::telemetry::dev_queue;
    match cmd {
        DevQueueCommands::Count => {
            println!("{}", dev_queue::count());
        }
        DevQueueCommands::List { full } => {
            let mut entries = dev_queue::load();
            // Newest first by last_seen_at
            entries.sort_by(|a, b| b.last_seen_at.cmp(&a.last_seen_at));
            if json {
                println!("{}", serde_json::to_string_pretty(&entries)?);
                return Ok(());
            }
            if entries.is_empty() {
                println!("Dev queue is empty.");
                return Ok(());
            }
            println!(
                "{:<16}  {:<8}  {:>5}  {:<19}  message",
                "fingerprint", "code", "×", "last seen (UTC)"
            );
            println!("{}", "-".repeat(96));
            for e in &entries {
                let msg = if full {
                    e.message.clone()
                } else {
                    clean_language_compiler::error::truncate_chars(
                        &e.message.replace('\n', " "),
                        80,
                    )
                };
                let ts = e.last_seen_at.trim_end_matches('Z').replace('T', " ");
                println!(
                    "{:<16}  {:<8}  {:>5}  {:<19}  {}",
                    e.fingerprint, e.error_code, e.occurrences, ts, msg
                );
            }
            println!();
            println!(
                "{} distinct error(s) in dev queue. Show one: `cln dev-queue show <prefix>`",
                entries.len()
            );
        }
        DevQueueCommands::Show { fingerprint } => {
            let entries = dev_queue::load();
            let matches: Vec<_> = entries
                .iter()
                .filter(|e| e.fingerprint.starts_with(&fingerprint))
                .collect();
            match matches.len() {
                0 => {
                    eprintln!("No entry matching prefix '{}'", fingerprint);
                    std::process::exit(1);
                }
                1 if json => {
                    println!("{}", serde_json::to_string_pretty(matches[0])?);
                }
                1 => {
                    let e = matches[0];
                    println!("Fingerprint:     {}", e.fingerprint);
                    println!("Error code:      {}", e.error_code);
                    println!("Component:       {}", e.component);
                    println!("Occurrences:     {}", e.occurrences);
                    println!("First seen:      {}", e.first_seen_at);
                    println!("Last seen:       {}", e.last_seen_at);
                    println!("Compiler:        {}", e.compiler_version);
                    println!("Dev reason:      {}", e.dev_reason);
                    if let Some(ref f) = e.file_context {
                        println!("Source:          {}", f);
                    }
                    println!();
                    println!("Message:");
                    println!("{}", e.message);
                }
                n => {
                    eprintln!("Ambiguous prefix '{}' matches {} entries:", fingerprint, n);
                    for e in &matches {
                        eprintln!("  {}  {}  ×{}", e.fingerprint, e.error_code, e.occurrences);
                    }
                    std::process::exit(1);
                }
            }
        }
        DevQueueCommands::Clear { fingerprint } => match dev_queue::clear_by_prefix(&fingerprint) {
            Ok(true) => println!("Removed entry matching '{}'.", fingerprint),
            Ok(false) => {
                eprintln!("No entry matching '{}'", fingerprint);
                std::process::exit(1);
            }
            Err(e) => {
                eprintln!("Error: {}", e);
                std::process::exit(1);
            }
        },
        DevQueueCommands::ClearAll => match dev_queue::clear_all() {
            Ok(n) => println!("Cleared {} entries from dev queue.", n),
            Err(e) => {
                eprintln!("Error: {}", e);
                std::process::exit(1);
            }
        },
    }
    Ok(())
}

fn handle_report(
    error: Option<String>,
    code: Option<String>,
    description: Option<String>,
    component: &str,
    output_config: &OutputConfig,
) -> Result<(), Box<dyn std::error::Error>> {
    use clean_language_compiler::telemetry::{self, IssueDraft};

    let error_code = error.unwrap_or_else(|| "USR001".to_string());
    let message = description.unwrap_or_else(|| "Manually reported error".to_string());

    let mut body = format!(
        "{}\n\nError {}: {}\n",
        telemetry::environment_section(),
        error_code,
        message
    );
    if let Some(repro) = &code {
        body.push_str(&format!(
            "\nMinimal reproduction:\n```clean\n{repro}\n```\n"
        ));
    }
    let draft = IssueDraft::new(
        component,
        format!(
            "{}: {}",
            error_code,
            clean_language_compiler::error::truncate_chars(&message, 80)
        ),
        body,
    );

    // Inside the component's own source tree the report also goes to the
    // local dev queue (override with CLEEN_TELEMETRY_FORCE=publish).
    let recorded = telemetry::record_in_dev_queue(draft.component, &error_code, &message, None);

    if output_config.json_mode {
        let json = serde_json::json!({
            "recorded_in_dev_queue": recorded.is_some(),
            "fingerprint": recorded.as_ref().map(|(_, o)| o.fingerprint.clone()),
            "repo": draft.repo(),
            "title": draft.title,
            "body": draft.body,
            "gh_command": draft.gh_command(),
        });
        println!("{}", serde_json::to_string_pretty(&json)?);
        return Ok(());
    }

    if let Some((ctx, outcome)) = &recorded {
        println!(
            "Recorded in the local dev queue: {} \u{00d7}{} (fingerprint {})\nReason: {}\nView: cln dev-queue list",
            error_code,
            outcome.occurrences,
            outcome.fingerprint,
            ctx.reason().unwrap_or("dev"),
        );
        println!();
    }
    println!(
        "Nothing was sent anywhere. File the bug in {} with:",
        draft.repo()
    );
    println!();
    println!("{}", draft.gh_command());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_appends_build_section_with_trailing_newline() {
        let out = stamp_build_section("[plugin]\nname = \"p\"\n", "1.2.3");
        assert_eq!(
            out,
            "[plugin]\nname = \"p\"\n\n[build]\nbuilt_with_compiler = \"1.2.3\"\n"
        );
    }

    #[test]
    fn stamp_replaces_existing_key_and_keeps_trailing_newline() {
        let toml = "[plugin]\nname = \"p\"\n\n[build]\nbuilt_with_compiler = \"0.0.1\"\n";
        assert_eq!(
            stamp_build_section(toml, "1.2.3"),
            "[plugin]\nname = \"p\"\n\n[build]\nbuilt_with_compiler = \"1.2.3\"\n"
        );
    }

    #[test]
    fn stamp_ignores_the_key_in_comments_and_other_sections() {
        // Only a comment mentions the key: the stamp must still be written.
        let toml =
            "# built_with_compiler is set by cln\n[plugin]\nname = \"p\"\n[build]\nnote = \"x\"\n";
        let out = stamp_build_section(toml, "1.2.3");
        assert!(out.contains("# built_with_compiler is set by cln\n"));
        assert!(out.contains("[build]\nbuilt_with_compiler = \"1.2.3\"\nnote = \"x\"\n"));
        assert!(out.ends_with('\n'));

        // A same-named key in another table is not the build stamp.
        let other = "[plugin]\nbuilt_with_compiler = \"keep\"\n";
        let out = stamp_build_section(other, "1.2.3");
        assert!(out.contains("[plugin]\nbuilt_with_compiler = \"keep\"\n"));
        assert!(out.ends_with("[build]\nbuilt_with_compiler = \"1.2.3\"\n"));
    }

    #[test]
    fn options_export_lists_only_real_compile_options() {
        let schema = options_export::CompileOptionsSchema::generate(&Args::command())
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

    #[test]
    fn newest_versioned_binary_picks_highest_semver() {
        let dir = tempfile::tempdir().unwrap();
        for ver in ["1.9.9", "1.10.2", "1.10.10", "0.99.0"] {
            let d = dir.path().join(ver);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("clean-server"), "").unwrap();
        }
        // A newer version directory without the binary is skipped.
        fs::create_dir_all(dir.path().join("2.0.0")).unwrap();
        assert_eq!(
            newest_versioned_binary(dir.path(), "clean-server"),
            Some(dir.path().join("1.10.10").join("clean-server"))
        );
        assert_eq!(
            newest_versioned_binary(&dir.path().join("missing"), "x"),
            None
        );
    }
}
