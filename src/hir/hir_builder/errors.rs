//! Error handling: `onError` handlers, `error` values and their messages.

use super::*;
use crate::ast::SourceLocation;
use crate::ast::Statement;
use crate::error::CompilerError;

impl HirBuilder {
    /// Inner implementation of build_block, called after scope_depth has been incremented.
    /// A statement calling one of the error-handling runtime functions
    /// (`__err_raise`, `__err_region_begin`, `__err_region_end`).
    pub(super) fn error_runtime_call(
        function: &str,
        arguments: Vec<HirExpression>,
        location: &SourceLocation,
    ) -> HirStatement {
        HirStatement::Expression {
            expression: HirExpression::Call {
                function: function.to_string(),
                arguments,
                location: location.clone(),
            },
            location: location.clone(),
        }
    }

    /// Lower the body of an `onError:` handler. When the body reads
    /// `error`, the handler starts by copying the raised message into a
    /// variable of its own.
    pub(super) fn build_error_handler(
        &mut self,
        body: &[Statement],
        location: &SourceLocation,
    ) -> Result<HirBlock, CompilerError> {
        let variable = format!("__onerror_message_{}", self.error_handler_counter);
        let code_variable = format!("__onerror_code_{}", self.error_handler_counter);
        self.error_handler_counter += 1;
        self.error_message_scopes.push(ErrorMessageScope::Handler {
            variable: variable.clone(),
            used: false,
            code_variable: code_variable.clone(),
            code_used: false,
        });
        let handler = self.build_block(body);
        let scope = self.error_message_scopes.pop();
        let mut handler = handler?;
        if let Some(ErrorMessageScope::Handler {
            used, code_used, ..
        }) = scope
        {
            // The code first, then the message: both read the failure that
            // reached this handler before the body runs.
            for (wanted, name, var_type, function) in [
                (used, variable, HirType::String, "__err_message"),
                (
                    code_used,
                    code_variable,
                    HirType::Optional(Box::new(HirType::String)),
                    "__err_code",
                ),
            ] {
                if wanted {
                    handler.statements.insert(
                        0,
                        HirStatement::VariableDeclaration {
                            name,
                            var_type,
                            initializer: Some(HirExpression::Call {
                                function: function.to_string(),
                                arguments: Vec::new(),
                                location: location.clone(),
                            }),
                            is_mutable: false,
                            location: location.clone(),
                        },
                    );
                }
            }
        }
        Ok(handler)
    }

    /// `error` alone in an `onError` handler: the failure is a value with
    /// two fields (decision ERR-04), so its text is `error.message`.
    pub(super) fn error_message(
        &mut self,
        location: &SourceLocation,
    ) -> Result<HirExpression, CompilerError> {
        if self.error_message_scopes.is_empty() {
            // Outside a handler `error` is an ordinary name: a class field
            // may be called `error` (decision 2.12); anything else is an
            // undefined name.
            return Ok(HirExpression::Variable {
                name: "error".to_string(),
                location: location.clone(),
            });
        }
        // `cln migrate`: `error` → `error.message` (rule error-fields).
        if crate::migrate::collector::active() {
            crate::migrate::collector::record(
                "error-fields",
                location.clone(),
                crate::migrate::collector::SiteKind::Replace {
                    old: "error".to_string(),
                    new: "error.message".to_string(),
                },
            );
            return self.error_field("message", location);
        }
        Err(CompilerError::semantic_error_with_code(
            "`error` is the failure, a value with the fields `message` and `code`: read its text with `error.message`".to_string(),
            Some(
                "Write `error.message` for the failure's message and `error.code` for its code (`none` for a failure raised by `error(...)`); `cln migrate --write` rewrites the old form"
                    .to_string(),
            ),
            Some(location.clone()),
            "SEM001",
        ))
    }

    pub(super) fn error_outside_handler(location: &SourceLocation) -> CompilerError {
        CompilerError::semantic_error_with_code(
            "`error` is only available inside an onError handler".to_string(),
            Some(
                "Read the failure in the handler: `value = risky() onError:` then `print(error.message)`"
                    .to_string(),
            ),
            Some(location.clone()),
            "SEM002",
        )
    }

    /// `error.message` / `error.code` in an `onError` handler (decisions
    /// ERR-04, ERR-05): the failure's message (`string`) and its registered
    /// code (`string?`, none for `error(...)`).
    pub(super) fn error_field(
        &mut self,
        field: &str,
        location: &SourceLocation,
    ) -> Result<HirExpression, CompilerError> {
        let function = match field {
            "message" => "__err_message",
            "code" => "__err_code",
            other => {
                return Err(CompilerError::semantic_error_with_code(
                    format!("the failure `error` has no field `{other}`"),
                    Some("Its fields are `error.message` and `error.code`".to_string()),
                    Some(location.clone()),
                    "SEM004",
                ))
            }
        };
        match self.error_message_scopes.last_mut() {
            Some(ErrorMessageScope::Handler {
                variable,
                used,
                code_variable,
                code_used,
            }) => {
                let name = if field == "message" {
                    *used = true;
                    variable.clone()
                } else {
                    *code_used = true;
                    code_variable.clone()
                };
                Ok(HirExpression::Variable {
                    name,
                    location: location.clone(),
                })
            }
            Some(ErrorMessageScope::Fallback) => Ok(HirExpression::Call {
                function: function.to_string(),
                arguments: Vec::new(),
                location: location.clone(),
            }),
            None => Err(Self::error_outside_handler(location)),
        }
    }

    /// `if __err_take(): <handler>` — runs an `onError` handler when an
    /// error reached the region that just ended.
    pub(super) fn error_handler_if(handler: HirBlock, location: &SourceLocation) -> HirStatement {
        HirStatement::If {
            condition: HirExpression::Call {
                function: "__err_take".to_string(),
                arguments: Vec::new(),
                location: location.clone(),
            },
            then_branch: handler,
            else_branch: None,
            location: location.clone(),
        }
    }
}
