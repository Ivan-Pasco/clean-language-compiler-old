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

use crate::cli::{
    args::{Args, Commands},
    check::handle_check,
    compile::{handle_build, handle_compile, CompileRequest},
    config::{handle_config, handle_mcp_config},
    dev_queue::handle_dev_queue,
    explain::handle_explain,
    inspect::{handle_ast_json, handle_debug, handle_parse},
    lint::handle_lint,
    output::OutputConfig,
    report::handle_report,
    run::handle_run,
    serve::{handle_serve, handle_watch},
    testing::handle_test,
};
use clap::{CommandFactory, Parser};
use std::io::IsTerminal;
use std::path::PathBuf;

mod cli;

/// Stack of the thread that runs the compiler and of the runtime's worker
/// threads. The parser and the later passes recurse once per nesting level,
/// so the default 8 MB (2 MB on a worker) overflowed at about 600 nested
/// parentheses and aborted the process, the MCP server included (issue #197).
/// The memory is reserved, not committed: a page is used only when reached.
const COMPILER_STACK_BYTES: usize = 512 * 1024 * 1024;

fn main() {
    let compiler = std::thread::Builder::new()
        .name("cln".to_string())
        .stack_size(COMPILER_STACK_BYTES)
        .spawn(|| {
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_stack_size(COMPILER_STACK_BYTES)
                .build()
                .expect("start the async runtime");
            runtime.block_on(async_main());
        })
        .expect("start the compiler thread");
    if compiler.join().is_err() {
        std::process::exit(101);
    }
}

async fn async_main() {
    // Exit quietly when stdout is closed early (`cln ... | head`) instead of
    // panicking inside `println!`: restore the default SIGPIPE action that
    // the Rust runtime replaces with "ignore".
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }

    let args = Args::parse();
    if let Err(e) = run(args).await {
        // The program (or the runner) ended with a status: pass it through
        // unchanged; the runner has already said what went wrong.
        if let Some(exit) = e.downcast_ref::<cli::tools::RunnerExit>() {
            std::process::exit(exit.0);
        }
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
            strict_hosts: _,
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
        Commands::Run {
            input,
            debug,
            words,
        } => {
            if output_config.json_mode {
                // What a program prints is its own output, not a report of
                // `cln`: refused rather than ignored (#209).
                eprintln!(
                    "error: --json is not available for `cln run`: the program's output is its own (use `cln check --json` for diagnostics)"
                );
                std::process::exit(2);
            }
            handle_run(input, debug, words, &output_config).await
        }
        Commands::Options {
            export_json,
            output,
        } => {
            if export_json {
                let output_path = output.map(PathBuf::from);
                cli::options_export::export_compile_options(&Args::command(), output_path)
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
                let rules = clean_language_compiler::migrate::rules::RULES;
                if output_config.json_mode {
                    let list: Vec<serde_json::Value> = rules
                        .iter()
                        .map(|r| {
                            serde_json::json!({
                                "id": r.id,
                                "decision": r.decision,
                                "summary": r.summary,
                            })
                        })
                        .collect();
                    println!("{}", serde_json::to_string_pretty(&list)?);
                } else {
                    for r in rules {
                        println!("{:<18} decision {:<5} {}", r.id, r.decision, r.summary);
                    }
                }
                return Ok(());
            }
            let paths: Vec<PathBuf> = paths.iter().map(PathBuf::from).collect();
            let options = clean_language_compiler::migrate::Options {
                write,
                rule,
                json: output_config.json_mode,
            };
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
