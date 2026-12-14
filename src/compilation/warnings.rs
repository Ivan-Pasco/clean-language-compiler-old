//! Which compile warnings reach the user, and how they are printed.

use crate::ast;
use crate::error::CompilerError;

/// Render a non-fatal diagnostic (HIR validation, name resolution or type
/// checking: FUNC004, FUNC005, IDX004 on `any`, ...) as
/// `warning[CODE]: message` plus a `-->` location line. `None` when the user
/// cannot act on it: lexer and plugin errors, diagnostics without a source
/// position (compiler-injected plugin type stubs) and diagnostics inside
/// plugin-generated code.
pub fn render_warning(warning: &CompilerError) -> Option<String> {
    let context = warning.context()?;
    let loc = context
        .location
        .as_ref()
        .filter(|loc| !loc.file.is_empty() || loc.line > 0)?;
    if (!loc.file.is_empty() && ast::is_synthetic_file_marker(&loc.file))
        || ast::plugin_name_from_origin_marker(&loc.file).is_some()
    {
        return None;
    }
    let code = context.error_code.as_deref().unwrap_or("W000");
    Some(format!(
        "warning[{}]: {}\n  --> {}:{}:{}",
        code, context.message, loc.file, loc.line, loc.column
    ))
}

/// The warnings the user can act on (see [`render_warning`]), each with its
/// rendered text, deduplicated by that text.
fn user_facing_warnings_rendered(warnings: &[CompilerError]) -> Vec<(&CompilerError, String)> {
    let mut seen = std::collections::HashSet::new();
    warnings
        .iter()
        .filter_map(|warning| render_warning(warning).map(|line| (warning, line)))
        .filter(|(_, line)| seen.insert(line.clone()))
        .collect()
}

/// The user-facing subset of `warnings` (see [`user_facing_warnings_rendered`]).
pub(crate) fn user_facing_warnings(warnings: &[CompilerError]) -> Vec<CompilerError> {
    user_facing_warnings_rendered(warnings)
        .into_iter()
        .map(|(warning, _)| warning.clone())
        .collect()
}

/// Print the user-facing compile warnings to stderr. Warnings never fail
/// compilation.
pub(crate) fn report_compile_warnings(warnings: &[CompilerError]) {
    for (_, line) in user_facing_warnings_rendered(warnings) {
        eprintln!("{line}");
    }
}
