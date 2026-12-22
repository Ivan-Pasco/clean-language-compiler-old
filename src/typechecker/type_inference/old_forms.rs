//! Old forms removed by convergence Phase 4A that need types to find.
//!
//! Like the parser's checks (`crate::parser::token_parser::old_forms`),
//! each one reports an error naming the new form, or records the site under
//! `cln migrate` and keeps the old meaning.

use super::TypeInference;
use crate::ast::{ListBehavior, SourceLocation, Value};
use crate::error::{CompilerError, ErrorContext};
use crate::hir::HirType;
use crate::migrate::collector::{self, CallForm, SiteKind};
use crate::parser::token_parser::old_forms::{MIGRATE_IF_FILE, MIGRATE_PLACEHOLDER_FILE};
use crate::resolver::{ResolvedHirExpression, ResolvedHirStatement};
use crate::typechecker::tast::{ConcreteType, TastExpression, TastExpressionKind, TastLiteral};

/// Whether a value of this type is known not to be text. Types the checker
/// does not know yet (unknown, generic, `any`) are not reported.
fn known_not_text(t: &ConcreteType) -> bool {
    match t {
        ConcreteType::String
        | ConcreteType::Unknown
        | ConcreteType::Generic { .. }
        | ConcreteType::Any
        | ConcreteType::Namespace
        | ConcreteType::Undefined => false,
        ConcreteType::Optional(inner) => !matches!(**inner, ConcreteType::String),
        ConcreteType::Union(types) => types.iter().all(known_not_text),
        _ => true,
    }
}

impl<'a> TypeInference<'a> {
    /// `"Age: " + age` (decision 2.4): `+` joins text with text only.
    pub(super) fn check_text_join(
        &mut self,
        left: &ConcreteType,
        right: &ConcreteType,
        location: &SourceLocation,
    ) {
        let left_text = matches!(left, ConcreteType::String);
        let right_text = matches!(right, ConcreteType::String);
        let other = if left_text {
            right
        } else if right_text {
            left
        } else {
            return;
        };
        if left_text && right_text || !known_not_text(other) {
            return;
        }
        if collector::active() {
            collector::record(
                "text-join",
                location.clone(),
                SiteKind::TextJoin {
                    left_text,
                    right_text,
                },
            );
            return;
        }
        if !crate::migrate::rules::enforced("text-join") {
            return;
        }
        let shown = self
            .clean_type_name(other)
            .unwrap_or_else(|| other.to_string());
        let shown = if shown.starts_with(['a', 'e', 'i', 'o', 'u']) {
            format!("an {shown}")
        } else {
            format!("a {shown}")
        };
        self.errors.push(CompilerError::Validation {
            context: Box::new(
                ErrorContext::new(
                    format!(
                        "`+` joins text with text only, not with {shown}: put the value in a \
                         placeholder, `\"Age: {{age}}\"`"
                    ),
                    Some(
                        "Write the value inside the text: \"Total: {total}\" (a value that is \
                         not a name goes in a variable first, or use value.toString())"
                            .to_string(),
                    ),
                    Some(location.clone()),
                )
                .with_error_code("SEM004"),
            ),
        });
    }

    /// Under `cln migrate`, the type of a placeholder or `if` expression the
    /// parser marked (see the parser's `check_placeholder`).
    pub(super) fn note_migrate_type(&self, location: &SourceLocation, value: &ConcreteType) {
        if !collector::active() {
            return;
        }
        let Some(type_name) = self.clean_type_name(value) else {
            return;
        };
        let kind = if location.file == MIGRATE_PLACEHOLDER_FILE {
            SiteKind::PlaceholderType {
                id: location.line,
                type_name,
            }
        } else if location.file == MIGRATE_IF_FILE {
            SiteKind::IfExpressionType {
                id: location.line,
                type_name,
            }
        } else {
            return;
        };
        collector::record("types", SourceLocation::default(), kind);
    }

    /// A type as it is written in Clean (`list<string>`, `User`, `integer?`),
    /// or `None` when it has no written form.
    pub(super) fn clean_type_name(&self, t: &ConcreteType) -> Option<String> {
        Some(match t {
            ConcreteType::Integer => "integer".to_string(),
            ConcreteType::Number => "number".to_string(),
            ConcreteType::String => "string".to_string(),
            ConcreteType::Boolean => "boolean".to_string(),
            ConcreteType::IntegerSized { .. } | ConcreteType::NumberSized { .. } => t.to_string(),
            ConcreteType::Array(element) => format!("list<{}>", self.clean_type_name(element)?),
            ConcreteType::Matrix(element) => {
                format!("matrix<{}>", self.clean_type_name(element)?)
            }
            ConcreteType::Pairs(key, value) => format!(
                "pairs<{}, {}>",
                self.clean_type_name(key)?,
                self.clean_type_name(value)?
            ),
            ConcreteType::Optional(inner) => format!("{}?", self.clean_type_name(inner)?),
            ConcreteType::Any => "any".to_string(),
            ConcreteType::Class {
                symbol_id,
                type_args,
            } => {
                let name = self.symbol_table.get_symbol(*symbol_id)?.name.clone();
                if type_args.is_empty() {
                    name
                } else {
                    let args = type_args
                        .iter()
                        .map(|a| self.clean_type_name(a))
                        .collect::<Option<Vec<_>>>()?;
                    format!("{}<{}>", name, args.join(", "))
                }
            }
            _ => return None,
        })
    }

    /// A built-in method called by a name the language dropped (one name
    /// per operation: MTH-06, TYP-07, STD-09, decision 3.6). Reports the
    /// one form, or records the site under `cln migrate`.
    pub(super) fn check_one_name_method(
        &mut self,
        receiver: &ConcreteType,
        method: &str,
        count: usize,
        location: &SourceLocation,
    ) {
        use ConcreteType as T;
        let rename = |old: &str, new: &str| SiteKind::Replace {
            old: format!(".{old}"),
            new: format!(".{new}"),
        };
        let call = |form: CallForm| SiteKind::CallRewrite {
            name: method.to_string(),
            form,
        };
        let helper = |name: &str| {
            call(CallForm::Helper {
                helper: name.to_string(),
            })
        };
        let scalar = receiver.is_integer64()
            || matches!(
                receiver,
                T::Integer | T::Number | T::Boolean | T::String | T::Array(_) | T::Any
            );
        let (rule, kind, message, help): (&'static str, SiteKind, &str, &str) =
            match (receiver, method) {
                (T::String | T::Array(_), "size") | (T::Pairs(..), "size" | "len") => (
                    "method-name",
                    rename(method, "length"),
                    "was removed: write `length()`",
                    "integer count = items.length()",
                ),
                (T::Matrix(_), "cols") => (
                    "method-name",
                    rename("cols", "columns"),
                    "was removed: write `columns()`",
                    "integer width = grid.columns()",
                ),
                (T::Array(_), "push") => (
                    "method-name",
                    rename("push", "add"),
                    "was removed: write `add(x)`",
                    "items.add(4)",
                ),
                (T::Array(_), "pop") => (
                    "method-name",
                    rename("pop", "removeLast"),
                    "was removed: write `removeLast()`",
                    "integer last = items.removeLast()",
                ),
                (T::String, "replaceAll") => (
                    "method-name",
                    rename("replaceAll", "replace"),
                    "was removed: write `replace(old, new)`, which replaces every match",
                    "string clean = text.replace(\"-\", \" \")",
                ),
                (T::String | T::Array(_), "concat") => (
                    "concat-method",
                    call(CallForm::MethodToOperator {
                        op: "+".to_string(),
                    }),
                    "was removed: join with `+`",
                    "list<integer> all = first + second",
                ),
                (T::Array(_) | T::Pairs(..), "get") if count == 1 => (
                    "element-access",
                    call(CallForm::IndexRead),
                    "was removed: read an element with `items[i]`",
                    "integer first = items[0]",
                ),
                (T::Array(_) | T::Pairs(..), "set") if count == 2 => (
                    "element-access",
                    call(CallForm::IndexWrite),
                    "was removed: write an element with `items[i] = x`",
                    "items[0] = 5",
                ),
                (_, "isNotEmpty") if scalar => (
                    "not-empty",
                    call(CallForm::NotIsEmpty),
                    "was removed: write `not x.isEmpty()`",
                    "if not items.isEmpty()",
                ),
                (T::String, "repeat") => (
                    "text-repeat",
                    helper("repeatText"),
                    "was removed: build the text in a loop",
                    "string line = \"\"\nwhile line.length() < 5\n\tline = line + \"-\"",
                ),
                (T::String, "indexOf") if count == 2 => (
                    "index-from",
                    helper("indexFrom"),
                    "takes only the search text: search the rest of the text, \
                     `text.substring(from, text.length()).indexOf(search)`",
                    "integer found = text.substring(from, text.length()).indexOf(\",\")",
                ),
                (T::String, "lastIndexOf") if count == 2 => (
                    "index-from",
                    helper("lastIndexFrom"),
                    "takes only the search text: search the start of the text, \
                     `text.substring(0, end).lastIndexOf(search)`",
                    "integer found = text.substring(0, end).lastIndexOf(\",\")",
                ),
                _ => return,
            };
        self.report_one_name(
            rule,
            kind,
            format!("`{method}()` {message}"),
            help,
            location,
        );
    }

    /// A built-in namespace function the language dropped: the `string.`
    /// copies of the text methods (MTH-05), `string.join` / `list.join`
    /// (MTH-02), `string.concat` / `list.concat` (MTH-01, MTH-03) and
    /// `math.pow` (MTH-04).
    pub(super) fn check_one_name_function(&mut self, function: &str, location: &SourceLocation) {
        // The global input functions: the `input.` module is the one form
        // (decision 1.9, STM-11).
        if let Some(kind) = function.strip_prefix("input_") {
            let new = match kind {
                "string" => "text",
                "integer" | "number" | "yesNo" => kind,
                _ => return,
            };
            self.report_one_name(
                "input-text",
                SiteKind::Replace {
                    old: function.to_string(),
                    new: format!("input.{new}"),
                },
                format!("`{function}(prompt)` was removed: write `input.{new}(prompt)`"),
                "string name = input.text(\"Name: \")",
                location,
            );
            return;
        }
        let Some((namespace, name)) = function.split_once('.') else {
            return;
        };
        // Password hashing and tokens belong to the auth library (decisions
        // AUT-20, AUT-30). `cln migrate` rewrites them on the text (rule
        // auth-calls), so only the compile error is reported here.
        let auth_form = match (namespace, name) {
            ("crypto", "hashPassword" | "verifyPassword") => Some(format!("auth.{name}")),
            ("jwt", "sign") => {
                Some("auth.jwt.issue(userId, roles: [...], claims: {...})".to_string())
            }
            ("jwt", "verify" | "decode") => Some("auth.jwt.verify(token)".to_string()),
            _ => None,
        };
        if let Some(form) = auth_form {
            if !collector::active() {
                self.errors.push(CompilerError::semantic_error_with_code(
                    format!("`{function}` was removed: write {form} (libraries: auth)"),
                    Some(form),
                    Some(location.clone()),
                    "FUNC001",
                ));
            }
            return;
        }
        let call = |form: CallForm| SiteKind::CallRewrite {
            name: name.to_string(),
            form,
        };
        let (rule, kind, message, help) = match (namespace, name) {
            (
                "string",
                "length" | "isEmpty" | "isBlank" | "toUpperCase" | "toLowerCase" | "trim"
                | "trimStart" | "trimEnd" | "charAt" | "charCodeAt" | "contains" | "endsWith"
                | "startsWith" | "indexOf" | "lastIndexOf" | "padEnd" | "padStart" | "replace"
                | "replaceAll" | "split" | "substring",
            ) => {
                let method = if name == "replaceAll" {
                    "replace"
                } else {
                    name
                };
                (
                    "namespace-call",
                    call(CallForm::NamespaceToMethod {
                        method: method.to_string(),
                    }),
                    format!("`string.{name}(text, ...)` was removed: call the method, `text.{method}(...)`"),
                    "integer count = text.length()",
                )
            }
            ("string" | "list", "join") => (
                "namespace-call",
                call(CallForm::NamespaceToMethod {
                    method: "join".to_string(),
                }),
                format!("`{namespace}.join(words, sep)` was removed: write `words.join(sep)`"),
                "string line = words.join(\", \")",
            ),
            ("string" | "list", "concat") => (
                "namespace-call",
                call(CallForm::NamespaceToOperator {
                    op: "+".to_string(),
                }),
                format!("`{namespace}.concat(a, b)` was removed: join with `+`, `a + b`"),
                "string full = first + last",
            ),
            ("math", "log") => (
                "function-name",
                SiteKind::Replace {
                    old: ".log".to_string(),
                    new: ".ln".to_string(),
                },
                "`math.log(x)` was removed: write `math.ln(x)`".to_string(),
                "number l = math.ln(x)",
            ),
            ("json", "encode" | "decode") => {
                let one = if name == "encode" {
                    "dataToText"
                } else {
                    "textToData"
                };
                (
                    "function-name",
                    SiteKind::Replace {
                        old: format!(".{name}"),
                        new: format!(".{one}"),
                    },
                    format!("`json.{name}(...)` was removed: write `json.{one}(...)`"),
                    if name == "encode" {
                        "string text = json.dataToText(value)"
                    } else {
                        "any data = json.textToData(text)"
                    },
                )
            }
            ("json", "tryTextToData") => (
                "json-parse",
                call(CallForm::OnErrorNone {
                    function: "textToData".to_string(),
                }),
                "`json.tryTextToData(text)` was removed: write `json.textToData(text) onError none`".to_string(),
                "any data = json.textToData(text) onError none",
            ),
            ("http", "getWithHeaders" | "postWithHeaders") => {
                // The old call took the headers as JSON text; the verb takes
                // them as pairs, so the rewrite needs a person.
                let verb = name.trim_end_matches("WithHeaders").to_string();
                (
                    "http-verb",
                    SiteKind::Todo {
                        message: format!(
                            "`http.{name}` was removed: pass the headers as pairs to `http.{verb}(...)`, `{{\"Authorization\": token}}`"
                        ),
                    },
                    format!("`http.{name}(...)` was removed: pass the headers as pairs to `http.{verb}(...)` as its last argument"),
                    "string page = http.get(url, {\"Authorization\": token})",
                )
            }
            ("http", "postJson" | "putJson" | "patchJson" | "postForm") => {
                let (verb, content) = match name {
                    "postJson" => ("post", "application/json"),
                    "putJson" => ("put", "application/json"),
                    "patchJson" => ("patch", "application/json"),
                    _ => ("post", "application/x-www-form-urlencoded"),
                };
                (
                    "http-verb",
                    call(CallForm::Renamed {
                        function: verb.to_string(),
                        extra: Some(format!("{{\"Content-Type\": \"{content}\"}}")),
                    }),
                    format!("`http.{name}(...)` was removed: write `http.{verb}(url, body, {{\"Content-Type\": \"{content}\"}})`"),
                    "string reply = http.post(url, body, {\"Content-Type\": \"application/json\"})",
                )
            }
            ("http", "encodeUrl" | "decodeUrl") => (
                "url-text",
                call(CallForm::NamespaceToMethod {
                    method: name.to_string(),
                }),
                format!("`http.{name}(text)` was removed: call the text method, `text.{name}()`"),
                "string safe = query.encodeUrl()",
            ),
            ("http", "buildQuery") => (
                "url-text",
                SiteKind::Todo {
                    message: "`http.buildQuery` was removed: build the query text from its parts: `string q = term.encodeUrl()`, then `\"q={q}&page={page}\"`".to_string(),
                },
                "`http.buildQuery(json)` was removed: build the query text from its parts with `text.encodeUrl()`".to_string(),
                "string q = term.encodeUrl()\nstring url = \"/search?q={q}\"",
            ),
            ("http", "head" | "options") => (
                "http-verb",
                SiteKind::Todo {
                    message: format!(
                        "`http.{name}` was removed: the http module has get, post, put, patch and delete"
                    ),
                },
                format!("`http.{name}(...)` was removed: the http module has `get`, `post`, `put`, `patch` and `delete`"),
                "string page = http.get(url)",
            ),
            ("input", "string") => (
                "input-text",
                SiteKind::Replace {
                    old: ".string".to_string(),
                    new: ".text".to_string(),
                },
                "`input.string(prompt)` was removed: write `input.text(prompt)`".to_string(),
                "string name = input.text(\"Name: \")",
            ),
            ("math", "pow") => (
                "math-pow",
                call(CallForm::NamespaceToOperator {
                    op: "^".to_string(),
                }),
                "`math.pow(a, b)` was removed: write `a ^ b`".to_string(),
                "number area = side ^ 2",
            ),
            _ => return,
        };
        self.report_one_name(rule, kind, message, help, location);
    }

    fn report_one_name(
        &mut self,
        rule: &'static str,
        kind: SiteKind,
        message: String,
        help: &str,
        location: &SourceLocation,
    ) {
        if collector::active() {
            collector::record(rule, location.clone(), kind);
            return;
        }
        if !crate::migrate::rules::enforced(rule) {
            return;
        }
        self.errors.push(CompilerError::semantic_error_with_code(
            message,
            Some(help.to_string()),
            Some(location.clone()),
            "FUNC001",
        ));
    }
}

/// The behavior a `setFlags` value stands for (`ListBehavior::to_flags`).
fn behavior_from_flags(flags: i64) -> ListBehavior {
    match flags {
        0x01 => ListBehavior::Line,
        0x02 => ListBehavior::Pile,
        0x04 => ListBehavior::Unique,
        0x05 => ListBehavior::LineUnique,
        0x06 => ListBehavior::PileUnique,
        _ => ListBehavior::Default,
    }
}

/// The behavior as it is written after `list<T>` (`.line`, empty for a
/// plain list).
fn behavior_suffix(behavior: ListBehavior) -> &'static str {
    match behavior {
        ListBehavior::Default => "",
        ListBehavior::Line => ".line",
        ListBehavior::Pile => ".pile",
        ListBehavior::Unique => ".unique",
        ListBehavior::LineUnique => ".line.unique",
        ListBehavior::PileUnique => ".pile.unique",
    }
}

/// Phase 4D: list behavior is part of the type (TYP-21, TYP-22).
impl<'a> TypeInference<'a> {
    /// The behavior a list declaration gives its variable: the HIR builder
    /// writes a non-plain behavior as `name.setFlags(n)` right after it.
    /// `None` when the statement declares no list.
    pub(super) fn declared_list_behavior(
        statement: &ResolvedHirStatement,
        next: Option<&ResolvedHirStatement>,
    ) -> Option<ListBehavior> {
        let ResolvedHirStatement::VariableDeclaration { name, var_type, .. } = statement else {
            return None;
        };
        if !matches!(var_type, HirType::List(_)) {
            return None;
        }
        if let Some(ResolvedHirStatement::Expression {
            expression:
                ResolvedHirExpression::MethodCall {
                    receiver,
                    method,
                    arguments,
                    ..
                },
            ..
        }) = next
        {
            if let (
                ResolvedHirExpression::Variable { name: target, .. },
                [ResolvedHirExpression::Literal {
                    value: Value::Integer(flags),
                    ..
                }],
            ) = (receiver.as_ref(), arguments.as_slice())
            {
                if method == "__setFlags" && target == name {
                    return Some(behavior_from_flags(*flags));
                }
            }
        }
        Some(ListBehavior::Default)
    }

    /// The behavior of a list value that has one: a variable, parameter or
    /// field. A new list (a literal, a call's result) has none and fits
    /// any behavior.
    fn list_behavior_of_value(&self, value: &TastExpression) -> Option<ListBehavior> {
        if !matches!(value.expr_type, ConcreteType::Array(_)) {
            return None;
        }
        let symbol = match &value.kind {
            TastExpressionKind::Variable { symbol_id, .. } => symbol_id,
            TastExpressionKind::PropertyAccess {
                property_symbol, ..
            } => property_symbol,
            _ => return None,
        };
        Some(
            self.list_behaviors
                .get(symbol)
                .copied()
                .unwrap_or(ListBehavior::Default),
        )
    }

    /// A new list (a literal, `a + b`, a call's result) stored in a variable
    /// declared with a behavior takes that behavior: the value becomes
    /// `value.__withFlags(flags)`, which stores the flags in the list and,
    /// for `.unique`, keeps the first of each value (#206). A list that
    /// already has a behavior (a variable, parameter or field) keeps its own.
    pub(super) fn give_list_behavior(&self, declared: ListBehavior, value: &mut TastExpression) {
        if declared == ListBehavior::Default
            || !matches!(value.expr_type, ConcreteType::Array(_))
            || self.list_behavior_of_value(value).is_some()
        {
            return;
        }
        let location = value.location.clone();
        let list = std::mem::replace(
            value,
            TastExpression {
                kind: TastExpressionKind::Literal {
                    value: TastLiteral::Null,
                },
                expr_type: ConcreteType::Null,
                location: location.clone(),
            },
        );
        let list_type = list.expr_type.clone();
        *value = TastExpression {
            kind: TastExpressionKind::MethodCall {
                receiver: Box::new(list),
                method_name: "__withFlags".to_string(),
                method_symbol: crate::resolver::SymbolId(0),
                arguments: vec![TastExpression {
                    kind: TastExpressionKind::Literal {
                        value: TastLiteral::Integer(i64::from(declared.to_flags())),
                    },
                    expr_type: ConcreteType::Integer,
                    location: location.clone(),
                }],
                type_args: Vec::new(),
            },
            expr_type: list_type,
            location,
        };
    }

    /// A list stored in a variable declared with another behavior (TYP-22):
    /// the behavior is part of the type, so this is a type mismatch.
    pub(super) fn check_list_behavior_store(
        &mut self,
        declared: ListBehavior,
        value: &TastExpression,
        location: &SourceLocation,
    ) {
        let Some(found) = self.list_behavior_of_value(value) else {
            return;
        };
        if found == declared {
            return;
        }
        let element = match &value.expr_type {
            ConcreteType::Array(element) => self
                .clean_type_name(element)
                .unwrap_or_else(|| element.to_string()),
            _ => return,
        };
        let location = if location.line == 0 {
            &value.location
        } else {
            location
        };
        let message = format!(
            "A `list<{element}>{}` cannot be stored in a `list<{element}>{}`: the behavior is part \
             of the type",
            behavior_suffix(found),
            behavior_suffix(declared)
        );
        if collector::active() {
            collector::record(
                "list-behavior",
                location.clone(),
                SiteKind::Todo {
                    message: format!("{message}; copy the items into a new list"),
                },
            );
            return;
        }
        if !crate::migrate::rules::enforced("list-behavior") {
            return;
        }
        self.errors.push(CompilerError::semantic_error_with_code(
            message,
            Some(format!(
                "Copy the items: `list<{element}>{} copy = []` then `iterate x in items` → `copy.add(x)`",
                behavior_suffix(declared)
            )),
            Some(location.clone()),
            "SEM001",
        ));
    }

    /// `.peek()` / `.remove()` without an index (TYP-21): "the next item"
    /// is a `.line` (front) or `.pile` (top) idea. On a plain list the old
    /// form used the end (`last()` / `removeLast()`), on a `.unique` list
    /// the front (`first()` / `remove(0)`).
    pub(super) fn check_list_next(
        &mut self,
        receiver: &TastExpression,
        method: &str,
        arguments: &[TastExpression],
        location: &SourceLocation,
    ) {
        if method == "__setFlags" {
            if let (
                TastExpressionKind::Variable { symbol_id, .. }
                | TastExpressionKind::PropertyAccess {
                    property_symbol: symbol_id,
                    ..
                },
                [TastExpression {
                    kind:
                        TastExpressionKind::Literal {
                            value: TastLiteral::Integer(flags),
                        },
                    ..
                }],
            ) = (&receiver.kind, arguments)
            {
                self.list_behaviors
                    .insert(*symbol_id, behavior_from_flags(*flags));
            }
            return;
        }
        if !matches!(method, "peek" | "remove") || !arguments.is_empty() {
            return;
        }
        let Some(behavior) = self.list_behavior_of_value(receiver) else {
            return;
        };
        let new = match (behavior, method) {
            (ListBehavior::Default, "peek") => "last()",
            (ListBehavior::Default, _) => "removeLast()",
            (ListBehavior::Unique, "peek") => "first()",
            (ListBehavior::Unique, _) => "remove(0)",
            _ => return,
        };
        let kind = if behavior == ListBehavior::Default {
            "a plain list"
        } else {
            "a `.unique` list"
        };
        if collector::active() {
            collector::record(
                "list-next",
                location.clone(),
                SiteKind::Replace {
                    old: format!(".{method}()"),
                    new: format!(".{new}"),
                },
            );
            return;
        }
        if !crate::migrate::rules::enforced("list-next") {
            return;
        }
        self.errors.push(CompilerError::semantic_error_with_code(
            format!(
                "`{method}()` without an index takes the next item of a `.line` or `.pile` list; \
                 on {kind} write `{new}`"
            ),
            Some(format!("items.{new}")),
            Some(location.clone()),
            "SEM022",
        ));
    }
}

/// Phase 4D: no hidden list copy (TYP-25).
impl<'a> TypeInference<'a> {
    /// A `list<integer>` value stored where a `list<number>` is expected:
    /// the old toolchain copied it into a new, independent list, which
    /// changes sharing without any sign in the code. A list literal is new
    /// anyway and takes the target's type.
    pub(super) fn check_list_copy(
        &mut self,
        value: &TastExpression,
        target: &ConcreteType,
        location: &SourceLocation,
        role: &crate::typechecker::tast::AssignRole,
    ) {
        let slot = match target {
            ConcreteType::Optional(inner) => inner.as_ref(),
            other => other,
        };
        let (ConcreteType::Array(from), ConcreteType::Array(to)) = (&value.expr_type, slot) else {
            return;
        };
        if matches!(value.kind, TastExpressionKind::ArrayLiteral { .. }) {
            return;
        }
        // A capability-list parameter is passed on, never stored or
        // returned: through the new name items could be added (#228).
        if !matches!(role, crate::typechecker::tast::AssignRole::Argument { .. }) {
            if let Some((name, capability)) = self.capability_list_parameter(value) {
                let location = if value.location.line != 0 {
                    value.location.clone()
                } else {
                    location.clone()
                };
                self.errors.push(CompilerError::semantic_error_with_code(
                    format!(
                        "`{name}` is a `list<{capability}>` parameter: it cannot be stored or \
                         returned, because the caller may pass a list of one class that has \
                         `{capability}`"
                    ),
                    Some(format!(
                        "Read and iterate `{name}`, or pass it to another function; for a list \
                         of your own, copy the items: `list<{capability}> copy = []`, \
                         `iterate item in {name}`, `copy.add(item)`"
                    )),
                    Some(location),
                    "SEM001",
                ));
                return;
            }
        }
        if !(from.is_signed_integer() && matches!(**to, ConcreteType::Number)) {
            self.check_list_shared_element_type(value, from, to, location, role);
            return;
        }
        let location = if value.location.line != 0 {
            &value.location
        } else {
            location
        };
        let message = "A `list<integer>` is not a `list<number>`: copy the items into a new \
                       `list<number>` (the old toolchain made a hidden copy)";
        if collector::active() {
            collector::record(
                "list-copy",
                location.clone(),
                SiteKind::Todo {
                    message: message.to_string(),
                },
            );
            return;
        }
        if !crate::migrate::rules::enforced("list-copy") {
            return;
        }
        self.errors.push(CompilerError::semantic_error_with_code(
            message.to_string(),
            Some("list<number> values = []\niterate n in counts\n\tvalues.add(n)".to_string()),
            Some(location.clone()),
            "SEM001",
        ));
    }
}

impl<'a> TypeInference<'a> {
    /// A list is shared, never copied, so a list value stored in a slot of
    /// another element type must have exactly that element type (developer
    /// decision 2026-12-16, issues #221 and #222):
    /// - `list<Dog>` stored as `list<Animal>` (a parent class): through the
    ///   `Animal` name a `Cat` could be added to the dog list;
    /// - `list<integer>` stored as `list<any>`: it needed a hidden copy.
    ///
    /// A list literal is new and takes the slot's type, so it is not checked.
    fn check_list_shared_element_type(
        &mut self,
        value: &TastExpression,
        from: &ConcreteType,
        to: &ConcreteType,
        location: &SourceLocation,
        role: &crate::typechecker::tast::AssignRole,
    ) {
        let object = |t: &ConcreteType| {
            matches!(
                t,
                ConcreteType::Class { .. } | ConcreteType::Interface { .. }
            )
        };
        let into_any = matches!(to, ConcreteType::Any)
            && !matches!(
                from,
                ConcreteType::Any | ConcreteType::Unknown | ConcreteType::Generic { .. }
            );
        // A list of a capability (`list<Persist>`) accepts a list of a
        // class that has it only as an argument: library helpers such as
        // `Database.saveAll` read it, and a capability-list parameter cannot
        // get new items (developer decisions 2026-12-17 and 2026-12-22,
        // #228). Stored in a variable or field, or returned, it would be a
        // second name through which any `Persist` could be added.
        let to_class = matches!(to, ConcreteType::Class { .. });
        let into_parent = object(from) && to_class && from != to;
        let into_capability = object(from)
            && matches!(to, ConcreteType::Interface { .. })
            && from != to
            && !matches!(role, crate::typechecker::tast::AssignRole::Argument { .. });
        if !(into_any || into_parent || into_capability) {
            return;
        }
        let location = if value.location.line != 0 {
            &value.location
        } else {
            location
        };
        let from_name = from.source_name(Some(self.symbol_table));
        let to_name = to.source_name(Some(self.symbol_table));
        let message = format!(
            "A `list<{from_name}>` is not a `list<{to_name}>`: a list is shared, never copied, \
             so its item type must match exactly"
        );
        let help = if into_any {
            "Declare the list as `list<any>` from the start, or copy the items:\n\
             list<any> copy = []\niterate item in items\n\tcopy.add(item)"
                .to_string()
        } else if into_capability {
            format!(
                "A `list<{from_name}>` is accepted as a `list<{to_name}>` only when it \
                 is passed to a function, which cannot add to it. Declare the list as \
                 `list<{to_name}>` from the start, or pass `{from_name}` items to the \
                 function directly"
            )
        } else {
            format!(
                "Declare the list as `list<{to_name}>` from the start; through a \
                 `list<{to_name}>` name any `{to_name}` could be added to the \
                 `list<{from_name}>`"
            )
        };
        self.errors.push(CompilerError::semantic_error_with_code(
            message,
            Some(help),
            Some(location.clone()),
            "SEM001",
        ));
    }
}

/// A capability-list parameter cannot get new items (developer decision
/// 2026-12-22, #228).
impl<'a> TypeInference<'a> {
    /// `items` when it is a parameter of type `list<C>` with `C` a
    /// capability: the caller may pass a list of one class that has `C`
    /// (`list<Todo>` as `list<Persist>`), so adding any other `C` would put
    /// a wrong item into the caller's list. Returns the parameter's name
    /// and the capability's name.
    fn capability_list_parameter(&self, list: &TastExpression) -> Option<(String, String)> {
        let TastExpressionKind::Variable { symbol_id, name } = &list.kind else {
            return None;
        };
        let ConcreteType::Array(element) = &list.expr_type else {
            return None;
        };
        if !matches!(element.as_ref(), ConcreteType::Interface { .. }) {
            return None;
        }
        let symbol = self.symbol_table.get_symbol(*symbol_id)?;
        if !matches!(symbol.kind, crate::resolver::SymbolKind::Parameter { .. }) {
            return None;
        }
        Some((name.clone(), element.source_name(Some(self.symbol_table))))
    }

    /// SEM001 for `items.add(x)`, `items.insert(i, x)`, `items[i] = x` on a
    /// capability-list parameter.
    pub(super) fn check_capability_list_write(
        &mut self,
        list: &TastExpression,
        what: &str,
        location: &SourceLocation,
    ) {
        let Some((name, capability)) = self.capability_list_parameter(list) else {
            return;
        };
        self.errors.push(CompilerError::semantic_error_with_code(
            format!(
                "`{name}` is a `list<{capability}>` parameter, so {what} is not allowed: the \
                 caller may pass a list of one class that has `{capability}`, and another \
                 `{capability}` would end up in it"
            ),
            Some(format!(
                "Read and iterate `{name}`, and build a new list for the result: \
                 `list<{capability}> result = []`, `result.add(item)`, `return result`"
            )),
            Some(self.located(location)),
            "SEM001",
        ));
    }
}

/// Phase 4D: reading JSON with a path string (STD-40).
impl<'a> TypeInference<'a> {
    /// `json.get(data, "a.b")` was removed: JSON is read with dots and
    /// brackets on an `any` (`data.a.b`, `data["key"]`, `data[0]`), which
    /// give `none` for a missing value. Under `cln migrate` the call is
    /// rewritten when its path is written out and its source is data, or
    /// JSON text read as text (`.asString()`); anything else is a to-do.
    pub(super) fn check_json_get(
        &mut self,
        arguments: &[TastExpression],
        location: &SourceLocation,
    ) {
        let message = "`json.get(data, path)` was removed: read JSON with dots and brackets on \
                       the data, `data.user.name`, `data[\"key\"]`, `data.rows[0]` (JSON text \
                       first goes through `json.textToData(text)`)";
        if collector::active() {
            let kind = match Self::json_get_rewrite(arguments) {
                Ok((steps, text_source)) => SiteKind::CallRewrite {
                    name: "get".to_string(),
                    form: CallForm::JsonPath { steps, text_source },
                },
                Err(why) => SiteKind::Todo {
                    message: format!("`json.get` was removed: {why}"),
                },
            };
            collector::record("json-path", location.clone(), kind);
            return;
        }
        if !crate::migrate::rules::enforced("json-path") {
            return;
        }
        self.errors.push(CompilerError::semantic_error_with_code(
            message.to_string(),
            Some(
                "any data = json.textToData(text)\nstring name = data.user.name.asString() onError \"\""
                    .to_string(),
            ),
            Some(location.clone()),
            "FUNC001",
        ));
    }

    /// The steps of a written-out path and whether the source is JSON
    /// text, or why the call needs a person.
    fn json_get_rewrite(arguments: &[TastExpression]) -> Result<(Vec<String>, bool), String> {
        let [source, path] = arguments else {
            return Err("write the access with dots and brackets".to_string());
        };
        let TastExpressionKind::Literal {
            value: TastLiteral::String(path),
        } = &path.kind
        else {
            return Err(
                "the path is built at run time: write the access with dots and brackets, \
                 `data.rows[i].title`"
                    .to_string(),
            );
        };
        let steps: Vec<String> = path.split('.').map(str::to_string).collect();
        if steps.iter().any(String::is_empty) {
            return Err(format!(
                "the path \"{path}\" has an empty step: write the access with dots and brackets"
            ));
        }
        let text_source = match &source.expr_type {
            ConcreteType::String => true,
            ConcreteType::Any | ConcreteType::Array(_) | ConcreteType::Pairs(..) => false,
            _ => {
                return Err(
                    "the source is neither JSON text nor data: write the access with dots and \
                     brackets"
                        .to_string(),
                )
            }
        };
        Ok((steps, text_source))
    }
}

/// Phase 4C (functions and classes) old forms that need types.
impl<'a> TypeInference<'a> {
    /// `later x = ...` without a type (ASY-01): under `cln migrate`, the
    /// rewrite writes the value's type in. Outside it the parser reports
    /// the error.
    pub(super) fn record_later_type(
        &mut self,
        variable: &str,
        value_type: &ConcreteType,
        location: &SourceLocation,
    ) {
        if !collector::active() {
            return;
        }
        let kind = match self.clean_type_name(value_type) {
            Some(type_name) => SiteKind::Replace {
                old: format!("later {variable}"),
                new: format!("later {type_name} {variable}"),
            },
            None => SiteKind::Todo {
                message: format!(
                    "write the type of `{variable}`: `later T {variable} = start f()`"
                ),
            },
        };
        collector::record("later-typed", location.clone(), kind);
    }

    /// A function's last line used as its result (decision 2.5 of batch
    /// 2): the result is returned with `return`. `location` is where the
    /// line starts.
    pub(super) fn report_automatic_return(&mut self, location: &SourceLocation) {
        if collector::active() {
            collector::record(
                "explicit-return",
                location.clone(),
                SiteKind::Insert {
                    text: "return ".to_string(),
                },
            );
            return;
        }
        if !crate::migrate::rules::enforced("explicit-return") {
            return;
        }
        self.errors.push(CompilerError::Validation {
            context: Box::new(
                ErrorContext::new(
                    "A function returns its result with `return`: the last line is not returned \
                     by itself"
                        .to_string(),
                    Some("return total".to_string()),
                    Some(location.clone()),
                )
                .with_error_code("FUNC004"),
            ),
        });
    }

    /// `Point()` for a class whose automatic constructor needs arguments
    /// (decision 2.10 of batch 2): the old form left those fields at their
    /// zero values; the rewrite passes the zero values by name.
    pub(super) fn report_short_constructor_call(
        &mut self,
        class_name: &str,
        missing: &[(String, ConcreteType)],
        location: &SourceLocation,
    ) {
        let names: Vec<&str> = missing.iter().map(|(n, _)| n.as_str()).collect();
        if collector::active() {
            let values: Option<Vec<String>> = missing
                .iter()
                .map(|(name, t)| zero_value(t).map(|v| format!("{name}: {v}")))
                .collect();
            let kind = match values {
                Some(values) => SiteKind::Replace {
                    old: format!("{class_name}()"),
                    new: format!("{class_name}({})", values.join(", ")),
                },
                None => SiteKind::Todo {
                    message: format!(
                        "`{class_name}()` needs a value for {}: pass them, or give the fields starting values",
                        names.join(", ")
                    ),
                },
            };
            collector::record("constructor-args", location.clone(), kind);
            return;
        }
        if !crate::migrate::rules::enforced("constructor-args") {
            return;
        }
        self.errors.push(CompilerError::semantic_error_with_code(
            format!(
                "'{class_name}' needs a value for {}: its fields have no starting value",
                names
                    .iter()
                    .map(|n| format!("'{n}'"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Some(format!(
                "Pass them, e.g. `{class_name}({})`, or give the fields starting values",
                names
                    .iter()
                    .map(|n| format!("{n}: ..."))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
            Some(location.clone()),
            "FUNC002",
        ));
    }
}

/// The value a field without a starting value used to hold (the old zero
/// value), written in Clean; `None` for a class or other type with no
/// literal.
fn zero_value(t: &ConcreteType) -> Option<String> {
    Some(match t {
        ConcreteType::Integer | ConcreteType::IntegerSized { .. } => "0".to_string(),
        ConcreteType::Number | ConcreteType::NumberSized { .. } => "0.0".to_string(),
        ConcreteType::String => "\"\"".to_string(),
        ConcreteType::Boolean => "false".to_string(),
        ConcreteType::Array(_) => "[]".to_string(),
        ConcreteType::Pairs(_, _) => "{}".to_string(),
        ConcreteType::Optional(_) => "none".to_string(),
        _ if t.is_integer64() => "0".to_string(),
        _ => return None,
    })
}
