//! Where the compiler reports old forms while `cln migrate` runs it.
//!
//! Every place that rejects an old form (decision 4A rules) asks
//! [`active`] first. Outside `cln migrate` it is false and the compiler
//! reports its error. Under `cln migrate` the compiler records a [`Site`]
//! instead and carries on with the old meaning, so one run finds every old
//! form in the file; the rewrite itself happens in [`super::engine`].
//!
//! The record is per thread: a compile on another thread (a test running
//! next to a migration) never sees a migration in progress.

use crate::ast::SourceLocation;
use std::cell::RefCell;

/// One old form the compiler found.
#[derive(Debug, Clone, PartialEq)]
pub struct Site {
    /// The rule id (`none-word`, `text-join`, ...), see [`super::rules`].
    pub rule: &'static str,
    /// Where the old form starts (see each [`SiteKind`]).
    pub location: SourceLocation,
    pub kind: SiteKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SiteKind {
    /// The source text `old` at the location becomes `new`.
    Replace { old: String, new: String },
    /// `+` joining text with a value that is not text; the location is the
    /// `+`. `left_text` / `right_text` tell which sides are text.
    TextJoin { left_text: bool, right_text: bool },
    /// A placeholder holding more than a name or field path; the location is
    /// the `{`. `id` links the typechecker's report of the value's type.
    Placeholder { id: usize },
    /// The type of placeholder `id`'s value, in Clean syntax.
    PlaceholderType { id: usize, type_name: String },
    /// An `if c then a else b` expression; the location is the `if`.
    /// `id` links [`SiteKind::IfExpressionType`].
    IfExpression { id: usize },
    /// The type of if-expression `id`'s value, in Clean syntax.
    IfExpressionType { id: usize, type_name: String },
    /// A declared name that must change (decisions 2.6, 2.7, 2.12); the
    /// location is the name in its declaration. Every use of the name in
    /// `scope` (lines, both ends included; the whole file when `None`) is
    /// renamed with it.
    Rename {
        old: String,
        role: NameRole,
        scope: Option<(usize, usize)>,
    },
    /// A call written with a name the language dropped (one name per
    /// operation); the location is the `.` before `name`, the name as
    /// written after it (`string.length(t)`: `length`; `xs.get(0)`: `get`).
    CallRewrite { name: String, form: CallForm },
    /// No safe rewrite; `message` says what to do by hand.
    Todo { message: String },
    /// The top-level sections are out of order (decision 1.11): the file's
    /// sections are put in the one order, each with the comments above it.
    SectionOrder,
    /// A `plugins:` block (the location is its `plugins` word) becomes the
    /// one line `libraries: <names>` (decision 2.2).
    Libraries { names: Vec<String> },
    /// The block that opens at the location's line is `remove` tabs too
    /// deep (decision 1.11): it and every line inside it move left.
    Reindent { remove: usize },
    /// The text `text` goes in at the location.
    Insert { text: String },
    /// The whole line of the location goes away.
    DeleteLine,
    /// `path` is added to the file's `import:` section (one is made when
    /// the file has none).
    AddImport { path: String },
    /// Every use of the bare name `old` in the file (not after a dot, and
    /// outside the `import:` section) becomes `new`; with `before_dot`,
    /// only uses followed by a dot (`U.add()` → `utils.add()`).
    RenameUses {
        old: String,
        new: String,
        before_dot: bool,
    },
    /// The location's line is replaced by `lines`; each keeps the line's
    /// own indentation in front (a line may start with more tabs).
    ReplaceLine { lines: Vec<String> },
    /// A new line `text`, indented like the location's line, goes in
    /// before it.
    LineBefore { text: String },
    /// The block header on the location's line goes away and the lines of
    /// its block move one tab left (an in-function `constant:`).
    Unwrap,
    /// A value stored into a smaller or differently-signed sized type
    /// (decision TYP-05); the location is where the value starts. It gets
    /// `.method()` appended (in brackets when it has an operator).
    Convert {
        method: String,
        anchor: Option<Anchor>,
    },
    /// A `require` / `ensure` line (the location is the keyword) becomes a
    /// line of a `before:` / `after:` block: the first of a run of such
    /// lines opens the block (decision 2.8 of batch 2).
    ContractLine { keyword: String, block: String },
    /// A stand-alone `onError:` (the location's line) after the one
    /// single-line statement on `statement_line` (ERR-11): ` onError:` goes
    /// at the end of that statement and the `onError:` line goes away; the
    /// handler's lines stay where they are.
    JoinErrorRegion { statement_line: usize },
    /// The lines from the location's line to `last_line` go away, with the
    /// blank line after them when the block stood alone between blank lines
    /// (or at the top of the file), so no double blank line is left.
    DeleteBlock { last_line: usize },
}

/// A word of the value a [`SiteKind::Convert`] site converts, used to find
/// the value in its statement (the compiler's location is the statement's
/// for a bare name).
#[derive(Debug, Clone, PartialEq)]
pub enum Anchor {
    /// A bare name: `big`.
    Name(String),
    /// A function call: `count(...)`.
    Call(String),
    /// A field or method after a dot: `box.size`, `text.length()`.
    Member(String),
}

/// How a [`SiteKind::CallRewrite`] call is written in the one form.
#[derive(Debug, Clone, PartialEq)]
pub enum CallForm {
    /// `ns.f(a, rest...)` → `a.method(rest...)`.
    NamespaceToMethod { method: String },
    /// `ns.f(a, b)` → `a op b`.
    NamespaceToOperator { op: String },
    /// `a.m(b)` → `a op b`.
    MethodToOperator { op: String },
    /// `a.get(i)` → `a[i]`.
    IndexRead,
    /// `a.set(i, v)` as a statement → `a[i] = v`.
    IndexWrite,
    /// `a.isNotEmpty()` → `not a.isEmpty()`.
    NotIsEmpty,
    /// `t.m(args...)` → `helper(t, args...)`, with the helper function
    /// added to the file (`indexFrom`, `lastIndexFrom`, `repeatText`).
    Helper { helper: String },
    /// `ns.f(args...)` → `ns.function(args...[, extra])`.
    Renamed {
        function: String,
        extra: Option<String>,
    },
    /// `ns.f(args...)` → `ns.function(args...) onError none` (in brackets
    /// unless it is the whole value of its line).
    OnErrorNone { function: String },
    /// `json.get(source, "a.0.b")` → dot and bracket access (STD-40):
    /// `source.a[0].b`. With `text_source` the source is JSON text: the old
    /// call gave every value of it as text, so the rewrite needs a person
    /// (a to-do naming the access on `json.textToData(source)`).
    JsonPath {
        steps: Vec<String>,
        text_source: bool,
    },
}

/// What a declared name names, which decides where its uses are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameRole {
    /// A variable, parameter or constant: used by its plain name.
    Value,
    /// A function: called by its plain name.
    Function,
    /// A class or other type name.
    Type,
    /// A class field or method: a plain name inside the class, after a
    /// dot elsewhere.
    Member,
}

thread_local! {
    static SITES: RefCell<Option<Vec<Site>>> = const { RefCell::new(None) };
    static NEXT_ID: RefCell<usize> = const { RefCell::new(0) };
}

/// Whether `cln migrate` is collecting old forms on this thread.
pub fn active() -> bool {
    SITES.with(|s| s.borrow().is_some())
}

/// Start collecting on this thread (drops anything collected before).
pub fn begin() {
    SITES.with(|s| *s.borrow_mut() = Some(Vec::new()));
    NEXT_ID.with(|n| *n.borrow_mut() = 0);
}

/// Stop collecting and return what was found.
pub fn finish() -> Vec<Site> {
    SITES.with(|s| s.borrow_mut().take()).unwrap_or_default()
}

/// Record an old form. Does nothing outside `cln migrate`.
pub fn record(rule: &'static str, location: SourceLocation, kind: SiteKind) {
    SITES.with(|s| {
        if let Some(sites) = s.borrow_mut().as_mut() {
            let site = Site {
                rule,
                location,
                kind,
            };
            // Plugin fragments can be parsed more than once: the engine
            // drops repeats once every location is final.
            sites.push(site);
        }
    });
}

/// A fresh id to link a site with a later report about it.
pub fn next_id() -> usize {
    NEXT_ID.with(|n| {
        let mut n = n.borrow_mut();
        *n += 1;
        *n
    })
}

/// Run `f` with collection on, returning its result and the sites. Any
/// collection already running on this thread is restored afterwards.
pub fn collect<T>(f: impl FnOnce() -> T) -> (T, Vec<Site>) {
    let saved = SITES.with(|s| s.borrow_mut().take());
    let saved_id = NEXT_ID.with(|n| *n.borrow());
    begin();
    let result = f();
    let sites = finish();
    SITES.with(|s| *s.borrow_mut() = saved);
    NEXT_ID.with(|n| *n.borrow_mut() = saved_id);
    (result, sites)
}

/// How many sites are recorded so far (a position for [`relocate_since`]).
pub fn mark() -> usize {
    SITES.with(|s| s.borrow().as_ref().map_or(0, Vec::len))
}

/// Give the renamed values recorded from position `mark` on the line range
/// of the function they are declared in (`first`..=`last`).
pub fn scope_values_since(mark: usize, first: usize, last: usize) {
    SITES.with(|s| {
        if let Some(sites) = s.borrow_mut().as_mut() {
            for site in sites.iter_mut().skip(mark) {
                if let SiteKind::Rename {
                    role: NameRole::Value,
                    scope: scope @ None,
                    ..
                } = &mut site.kind
                {
                    *scope = Some((first, last));
                }
            }
        }
    });
}

/// Move the locations of the sites recorded from position `mark` on (code
/// parsed from a plugin fragment, placed back in the user's file).
pub fn relocate_since(mark: usize, f: &mut dyn FnMut(&mut SourceLocation)) {
    SITES.with(|s| {
        if let Some(sites) = s.borrow_mut().as_mut() {
            for site in sites.iter_mut().skip(mark) {
                if site.location.file.starts_with("<plugin-fragment") {
                    f(&mut site.location);
                }
            }
        }
    });
}
