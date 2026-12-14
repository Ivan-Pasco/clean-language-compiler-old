//! How `cln` prints: colors, verbosity and JSON output.

use crate::cli::args::Args;
use clean_language_compiler::error::{CompilerError, ErrorReporter};
use std::io::IsTerminal;

/// Configuration for output formatting
#[derive(Clone)]
pub(crate) struct OutputConfig {
    /// Color stdout output (allowed and stdout is a terminal).
    pub(crate) use_colors: bool,
    /// Colors not switched off by `--no-color` / NO_COLOR. Stderr writers
    /// check their own stream for a terminal.
    pub(crate) colors_allowed: bool,
    pub(crate) json_mode: bool,
    pub(crate) quiet: bool,
}

impl OutputConfig {
    pub(crate) fn from_args(args: &Args) -> Self {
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
    pub(crate) fn paint(&self, code: &'static str) -> &'static str {
        if self.use_colors {
            code
        } else {
            ""
        }
    }

    /// Progress and success messages are human text: hidden by `--quiet`
    /// (errors only) and by `--json` (stdout carries only JSON).
    pub(crate) fn shows_progress(&self) -> bool {
        !self.quiet && !self.json_mode
    }

    /// Report compilation errors using the appropriate format. Errors are
    /// always shown, including under `--quiet`.
    pub(crate) fn report_errors(&self, errors: &[CompilerError], source: Option<&str>) {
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

    pub(crate) fn error_to_json(&self, error: &CompilerError) -> serde_json::Value {
        self.diagnostic_to_json(error, "error")
    }

    pub(crate) fn diagnostic_to_json(
        &self,
        error: &CompilerError,
        severity: &str,
    ) -> serde_json::Value {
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

/// Human description of a `-O`/`-l` optimization level (0-3, enforced by clap).
pub(crate) fn opt_level_description(opt_level: u8) -> &'static str {
    match opt_level {
        0 => "none (fastest compilation)",
        1 => "light",
        2 => "standard",
        _ => "aggressive (speed + size)",
    }
}
