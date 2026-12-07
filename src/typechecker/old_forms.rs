//! Old forms removed by convergence Phase 4A that need types to find.
//!
//! Like the parser's checks (`crate::parser::token_parser::old_forms`),
//! each one reports an error naming the new form, or records the site under
//! `cln migrate` and keeps the old meaning.

use super::TypeInference;
use crate::ast::SourceLocation;
use crate::error::{CompilerError, ErrorContext, ErrorType};
use crate::migrate::collector::{self, CallForm, SiteKind};
use crate::parser::token_parser::old_forms::{MIGRATE_IF_FILE, MIGRATE_PLACEHOLDER_FILE};
use crate::typechecker::tast::ConcreteType;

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
        self.errors.push(CompilerError::Validation {
            context: Box::new(
                ErrorContext::new(
                    format!(
                        "`+` joins text with text only, not with a {shown}: put the value in a \
                         placeholder, `\"Age: {{age}}\"`"
                    ),
                    Some(
                        "Write the value inside the text: \"Total: {total}\" (a value that is \
                         not a name goes in a variable first, or use value.toString())"
                            .to_string(),
                    ),
                    ErrorType::Validation,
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
        let Some((namespace, name)) = function.split_once('.') else {
            return;
        };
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
                    ErrorType::Validation,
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
