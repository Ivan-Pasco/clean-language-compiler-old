//! Error code catalog.
//!
//! The one list of diagnostic codes shared by `cln explain` and the MCP
//! `explain_error` / `list_error_codes` tools. It is read from the error code
//! registry (`foundation/docs/platform/error-codes.md`, section "Code Index"
//! and the retired codes of "Reserved Codes") and the rule definitions
//! (`foundation/docs/language/semantics.md`, one `### CODE — Title` section
//! per code), embedded at build time from the vendored copies under
//! `src/error/spec/`. `build.rs` refreshes those copies from the sibling
//! foundation workspace when it is present, so the catalog never drifts from
//! the docs.

use std::sync::OnceLock;

const ERROR_CODES_MD: &str = include_str!("spec/error-codes.md");
const SEMANTICS_MD: &str = include_str!("spec/semantics.md");

/// One diagnostic code from the registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErrorCodeInfo {
    /// The code, e.g. `SEM003` or `BLD010`.
    pub code: String,
    /// Registry name, e.g. `SymbolRedefinition` (empty when the registry
    /// gives none).
    pub name: String,
    /// Family prefix, e.g. `SEM`.
    pub family: String,
    /// Category taken from the registry section, e.g. `Semantics`;
    /// `Retired` for a code that is no longer used.
    pub category: String,
    /// One-line description from the registry.
    pub summary: String,
    /// `Error` or `Warning` (empty for a retired code).
    pub severity: String,
    /// `compile` or `runtime` (empty for a retired code).
    pub phase: String,
    /// Title of the rule in semantics.md, when it defines one.
    pub title: Option<String>,
    /// Body of the rule in semantics.md (examples, what it applies to).
    pub details: Option<String>,
}

/// Every code in the registry, in registry order.
pub fn all() -> &'static [ErrorCodeInfo] {
    static CATALOG: OnceLock<Vec<ErrorCodeInfo>> = OnceLock::new();
    CATALOG.get_or_init(|| parse_catalog(ERROR_CODES_MD, SEMANTICS_MD))
}

/// Look up a code, ignoring case. `None` when the registry does not list it.
pub fn lookup(code: &str) -> Option<&'static ErrorCodeInfo> {
    let wanted = code.trim();
    all().iter().find(|e| e.code.eq_ignore_ascii_case(wanted))
}

/// Whether `entry` belongs to `filter`: its family prefix (`SEM`), its
/// category (`Semantics`) or the start of the category name (`Semantic`),
/// ignoring case.
pub fn matches_category(entry: &ErrorCodeInfo, filter: &str) -> bool {
    let filter = filter.trim();
    if filter.is_empty() {
        return true;
    }
    let lower = filter.to_lowercase();
    entry.family.eq_ignore_ascii_case(filter)
        || entry.category.eq_ignore_ascii_case(filter)
        || (lower.len() >= 3 && entry.category.to_lowercase().starts_with(&lower))
}

#[derive(PartialEq)]
enum Section {
    Other,
    Index,
    Reserved,
}

fn parse_catalog(registry: &str, rules: &str) -> Vec<ErrorCodeInfo> {
    let rule_sections = parse_rule_sections(rules);
    let mut entries: Vec<ErrorCodeInfo> = Vec::new();
    let mut section = Section::Other;
    let mut category = String::new();
    let mut severity = String::from("Error");
    let mut phase = String::from("compile");

    for line in registry.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            section = if heading.contains("Code Index") {
                Section::Index
            } else if heading.contains("Reserved Codes") {
                Section::Reserved
            } else {
                Section::Other
            };
            continue;
        }
        if section == Section::Other {
            continue;
        }
        if let Some(heading) = line.strip_prefix("### ") {
            // "5.2 Semantics (SEM)" -> "Semantics"
            let heading = heading.trim();
            let heading = match heading.split_once(' ') {
                Some((number, rest)) if number.starts_with(|c: char| c.is_ascii_digit()) => rest,
                _ => heading,
            };
            category = heading
                .split(" (")
                .next()
                .unwrap_or(heading)
                .trim()
                .to_string();
            severity = String::from("Error");
            phase = String::from("compile");
            continue;
        }
        if line.trim_start().starts_with("*Every code in this table:") {
            if let Some(s) = backticked_after(line, "severity ") {
                severity = capitalize(&s);
            }
            if let Some(p) = backticked_after(line, "phase ") {
                phase = p;
            }
            continue;
        }
        let Some(cells) = table_cells(line) else {
            continue;
        };
        if cells.len() < 3 {
            continue;
        }
        let code = cells[0].trim_matches('`').to_string();
        if !is_code(&code) || entries.iter().any(|e| e.code == code) {
            continue;
        }
        let name = match cells[1].trim_matches('`') {
            "—" | "-" | "" => String::new(),
            other => other.to_string(),
        };
        let entry = if section == Section::Reserved {
            ErrorCodeInfo {
                family: family_of(&code),
                category: "Retired".to_string(),
                summary: format!("Retired. Use instead: {}", cells[2]),
                severity: String::new(),
                phase: String::new(),
                title: None,
                details: None,
                name,
                code,
            }
        } else {
            let mut summary = cells[cells.len() - 1].clone();
            // A row without a code of its own: retired (listed again under
            // "Reserved Codes"), reserved, not available in the old toolchain
            // or a number it never assigned.
            if summary.starts_with("Retired")
                || summary.starts_with("Not assigned")
                || summary.starts_with("Reserved")
                || summary.starts_with("Not available")
            {
                continue;
            }
            let mut row_severity = severity.clone();
            if let Some(rest) = summary.strip_prefix("**Warning.**") {
                row_severity = "Warning".to_string();
                summary = rest.trim().to_string();
            }
            let (title, details) = match rule_sections.iter().find(|(c, _, _)| *c == code) {
                Some((_, title, body)) => (Some(title.clone()), Some(body.clone())),
                None => (None, None),
            };
            ErrorCodeInfo {
                family: family_of(&code),
                category: category.clone(),
                summary,
                severity: row_severity,
                phase: phase.clone(),
                title,
                details,
                name,
                code,
            }
        };
        entries.push(entry);
    }
    entries
}

/// The text inside the first backticks after `label` (`severity `error``).
fn backticked_after(line: &str, label: &str) -> Option<String> {
    let rest = &line[line.find(label)? + label.len()..];
    let rest = rest.strip_prefix('`')?;
    Some(rest[..rest.find('`')?].to_string())
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// `SEM` for `SEM003`, `BLD` for `BLD-LAYOUT`.
fn family_of(code: &str) -> String {
    code.chars()
        .take_while(|c| c.is_ascii_uppercase())
        .collect()
}

/// Split a markdown table row into trimmed cells (`\|` stays inside a
/// cell). `None` for non-table lines.
fn table_cells(line: &str) -> Option<Vec<String>> {
    let inner = line.trim().strip_prefix('|')?.strip_suffix('|')?;
    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = inner.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                current.push('|');
                chars.next();
            }
            '|' => cells.push(std::mem::take(&mut current).trim().to_string()),
            _ => current.push(c),
        }
    }
    cells.push(current.trim().to_string());
    Some(cells)
}

/// Codes are upper-case letters followed by digits (`SEM003`) or a
/// dash-separated tag (`BLD-LAYOUT`).
fn is_code(cell: &str) -> bool {
    let mut chars = cell.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_uppercase())
        && cell
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-')
        && (cell.chars().any(|c| c.is_ascii_digit()) || cell.contains('-'))
}

/// `(code, title, body)` for every `### CODE — Title` (or `####`) section.
fn parse_rule_sections(rules: &str) -> Vec<(String, String, String)> {
    let mut sections = Vec::new();
    let mut current: Option<(String, String, Vec<&str>)> = None;

    let mut finish = |current: &mut Option<(String, String, Vec<&str>)>| {
        if let Some((code, title, body)) = current.take() {
            sections.push((code, title, body.join("\n").trim().to_string()));
        }
    };

    for line in rules.lines() {
        if line.starts_with('#') {
            finish(&mut current);
            let heading = line.trim_start_matches('#').trim();
            if let Some((code, title)) = heading.split_once(" — ") {
                let code = code.trim().trim_matches('`');
                if is_code(code) {
                    current = Some((code.to_string(), title.trim().to_string(), Vec::new()));
                }
            }
            continue;
        }
        if let Some((_, _, body)) = current.as_mut() {
            body.push(line);
        }
    }
    finish(&mut current);
    sections
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_lists_registry_codes_in_every_family() {
        let codes: Vec<&str> = all().iter().map(|e| e.code.as_str()).collect();
        for expected in [
            "SYN001",
            "SEM003",
            "SCOPE001",
            "FUNC002",
            "CLASS001",
            "IDX001",
            "STATE003",
            "IMPORT001",
            "COM001",
            "RUN005",
            "RUN022",
            "PLUGIN001",
            "CONC002",
            "VAL001",
        ] {
            assert!(codes.contains(&expected), "{expected} missing: {codes:?}");
        }
        // Updated: convergence decision 01-core-syntax.md 1.10 (BLD-LAYOUT is now BLD010)
        assert!(codes.contains(&"BLD010"));
        // Headers and range tables are not codes.
        assert!(!codes.iter().any(|c| *c == "Code" || c.contains('–')));
        // A code is listed once.
        let mut unique = codes.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), codes.len(), "duplicate codes: {codes:?}");
    }

    #[test]
    fn lookup_is_case_insensitive_and_carries_rule_details() {
        let sem003 = lookup("sem003").expect("SEM003 is in the registry");
        assert_eq!(sem003.name, "SymbolRedefinition");
        assert_eq!(sem003.family, "SEM");
        assert_eq!(sem003.category, "Semantics");
        assert_eq!(sem003.severity, "Error");
        assert_eq!(sem003.title.as_deref(), Some("Symbol Redefinition"));
        assert!(sem003.details.as_deref().is_some_and(|d| !d.is_empty()));
    }

    #[test]
    fn severity_and_phase_come_from_the_registry_tables() {
        // Updated: convergence decision 02-types-functions-modules.md 2.10
        // (every class has a constructor: the CLASS004 warning is retired).
        assert_eq!(
            lookup("CLASS004").map(|e| e.category.as_str()),
            Some("Retired")
        );
        let run022 = lookup("RUN022").expect("RUN022");
        assert_eq!(run022.category, "Runtime");
        assert_eq!(run022.phase, "runtime");
        assert_eq!(lookup("SEM001").map(|e| e.phase.as_str()), Some("compile"));
    }

    #[test]
    fn retired_codes_say_what_to_use_instead() {
        let syn006 = lookup("SYN006").expect("SYN006 is listed as retired");
        assert_eq!(syn006.category, "Retired");
        assert!(syn006.summary.contains("SYN003"), "{}", syn006.summary);
        // A number the old toolchain never assigned is not a code.
        // Updated: convergence decision 01-core-syntax.md 1.10 — SEM017 is now
        // the state-initializer code; SEM099 was never assigned.
        assert!(lookup("SEM099").is_none());
    }

    #[test]
    fn category_filter_accepts_the_family_or_the_category_name() {
        assert!(matches_category(lookup("SEM001").unwrap(), "SEM"));
        assert!(matches_category(lookup("SEM001").unwrap(), "semantics"));
        assert!(matches_category(lookup("SEM001").unwrap(), "Semantic"));
        assert!(!matches_category(lookup("SEM001").unwrap(), "Runtime"));
    }

    #[test]
    fn unknown_codes_are_not_found() {
        assert!(lookup("NOPE999").is_none());
        assert!(lookup("").is_none());
    }
}
