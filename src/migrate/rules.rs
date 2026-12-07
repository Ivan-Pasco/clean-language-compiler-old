//! The rewrite rules `cln migrate` knows, one per removed old form.
//!
//! The compiler finds the old forms (see [`super::collector`]); this table
//! names them for `--rule` and the report.

/// A rewrite rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    pub id: &'static str,
    /// The convergence decision that removed the old form.
    pub decision: &'static str,
    /// Old form → new form, in one line.
    pub summary: &'static str,
}

pub const RULES: &[Rule] = &[
    Rule {
        id: "none-word",
        decision: "1.6",
        summary: "`null` → `none`",
    },
    Rule {
        id: "none-compare",
        decision: "1.3",
        summary: "`x == none` → `x is none`, `x != none` → `x isnt none`",
    },
    Rule {
        id: "print-one",
        decision: "2.3",
        summary:
            "`printl`/`println`/`print(a, b)` → `print(x)`; forms without a new line are to-dos",
    },
    Rule {
        id: "text-join",
        decision: "2.4",
        summary: "`\"Age: \" + age` (a side that is not text) → `\"Age: {age}\"`",
    },
    Rule {
        id: "placeholder-name",
        decision: "2.5",
        summary: "`\"{xs.length()}\"` → a local before the statement, `\"{count}\"`",
    },
    Rule {
        id: "literal-brace",
        decision: "1.8",
        summary: "a literal `{` in text → `\\{` (and its `}` → `\\}`)",
    },
    Rule {
        id: "if-expression",
        decision: "1.7",
        summary: "`if c then a else b` as a value → an `if` statement setting a variable",
    },
    Rule {
        id: "underscore-name",
        decision: "2.6",
        summary: "a declared name starting with `_` → the name without it (`_count` → `count`)",
    },
    Rule {
        id: "reserved-name",
        decision: "2.7, 2.12",
        summary: "a reserved word, type or module name used as a name → `<word>Value` (`assert` → `check`)",
    },
];

/// Rules whose old form the compiler rejects. A rule ships in `cln migrate`
/// first and is enforced in a later release, once the code that used the
/// old form has been rewritten (PHASE4_PLAN.md, release train).
pub const ENFORCED: &[&str] = &[
    "none-word",
    "none-compare",
    "print-one",
    "text-join",
    "placeholder-name",
    "literal-brace",
    "if-expression",
    "underscore-name",
    "reserved-name",
];

/// Whether the compiler rejects this rule's old form.
pub fn enforced(id: &str) -> bool {
    ENFORCED.contains(&id)
}

/// The rule with this id.
pub fn find(id: &str) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.id == id)
}
