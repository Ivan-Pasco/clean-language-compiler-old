//! Old forms removed by convergence Phase 4A that need types to find.
//!
//! Like the parser's checks (`crate::parser::token_parser::old_forms`),
//! each one reports an error naming the new form, or records the site under
//! `cln migrate` and keeps the old meaning.

use super::TypeInference;
use crate::ast::SourceLocation;
use crate::error::{CompilerError, ErrorContext, ErrorType};
use crate::migrate::collector::{self, SiteKind};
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
}
