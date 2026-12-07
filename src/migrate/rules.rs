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
    Rule {
        id: "namespace-call",
        decision: "MTH-01..05",
        summary: "`string.length(t)` → `t.length()`, `list.join(xs, s)` → `xs.join(s)`, `string.concat(a, b)` → `a + b`",
    },
    Rule {
        id: "function-name",
        decision: "STD-04, STD-39",
        summary: "`math.log(x)` → `math.ln(x)`, `json.encode(v)` → `json.dataToText(v)`, `json.decode(t)` → `json.textToData(t)`",
    },
    Rule {
        id: "math-constant",
        decision: "STD-01",
        summary: "`math.pi()` / `math.e()` / `math.tau()` → `math.pi` / `math.e` / `math.tau`",
    },
    Rule {
        id: "method-name",
        decision: "MTH-06",
        summary: "`.size()` → `.length()`, `.push(x)` → `.add(x)`, `.pop()` → `.removeLast()`, `.replaceAll(` → `.replace(`, `.cols()` → `.columns()`",
    },
    Rule {
        id: "concat-method",
        decision: "MTH-06",
        summary: "`a.concat(b)` → `a + b`",
    },
    Rule {
        id: "element-access",
        decision: "TYP-07",
        summary: "`items.get(i)` → `items[i]`, `items.set(i, x)` → `items[i] = x`",
    },
    Rule {
        id: "math-pow",
        decision: "MTH-04",
        summary: "`math.pow(a, b)` → `a ^ b`",
    },
    Rule {
        id: "not-empty",
        decision: "STD-09",
        summary: "`x.isNotEmpty()` → `not x.isEmpty()`",
    },
    Rule {
        id: "text-repeat",
        decision: "3.6",
        summary: "`t.repeat(n)` → `repeatText(t, n)`, a helper added to the file",
    },
    Rule {
        id: "index-from",
        decision: "3.6",
        summary: "`t.indexOf(s, from)` / `t.lastIndexOf(s, from)` → `indexFrom(t, s, from)` / `lastIndexFrom(...)`, helpers added to the file",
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
    "namespace-call",
    "function-name",
    "math-constant",
    "method-name",
    "concat-method",
    "element-access",
    "math-pow",
    "not-empty",
    "text-repeat",
    "index-from",
];

/// Whether the compiler rejects this rule's old form.
pub fn enforced(id: &str) -> bool {
    ENFORCED.contains(&id)
}

/// The rule with this id.
pub fn find(id: &str) -> Option<&'static Rule> {
    RULES.iter().find(|r| r.id == id)
}

/// Built-in functions the symbol table still knows (so `cln migrate` can
/// read old programs) but the language removed: listing tools leave them
/// out.
pub fn removed_builtin(name: &str) -> bool {
    if let Some(method) = name.strip_prefix("string.") {
        return method != "fromCharCode";
    }
    if let Some(function) = name.strip_prefix("list.") {
        return !matches!(function, "range" | "fill");
    }
    matches!(
        name,
        "math.pow" | "math.log" | "json.encode" | "json.decode" | "println" | "printl"
    )
}
