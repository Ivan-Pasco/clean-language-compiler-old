//! The `bytes` type: its calls, operators and methods.

use super::TypeInference;
use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::hir::HirBinaryOp;
use crate::resolver::SymbolId;
use crate::typechecker::tast::{ConcreteType, TastExpression, TastExpressionKind, UnaryOperator};

impl<'a> TypeInference<'a> {
    /// A call to the runtime function `name` of the `bytes` type
    /// (`tast::BYTES_*`), which the MIR builder lowers by name.
    pub(super) fn bytes_call(
        name: &str,
        arguments: Vec<TastExpression>,
        result: ConcreteType,
        location: &SourceLocation,
    ) -> (TastExpressionKind, ConcreteType, SourceLocation) {
        (
            TastExpressionKind::FunctionCall {
                function: Box::new(TastExpression {
                    kind: TastExpressionKind::Variable {
                        symbol_id: SymbolId(0),
                        name: name.to_string(),
                    },
                    expr_type: ConcreteType::Unknown,
                    location: location.clone(),
                }),
                arguments,
                type_args: Vec::new(),
            },
            result,
            location.clone(),
        )
    }

    /// FUNC002 unless `arguments` has `count` values (`what` names the call).
    pub(super) fn expect_bytes_arguments(
        &self,
        what: &str,
        arguments: &[TastExpression],
        count: usize,
        location: &SourceLocation,
    ) -> Result<(), CompilerError> {
        if arguments.len() == count {
            return Ok(());
        }
        Err(CompilerError::type_error_with_code(
            format!(
                "`{}` takes {} argument{}, found {}",
                what,
                count,
                if count == 1 { "" } else { "s" },
                arguments.len()
            ),
            None,
            Some(self.located(location)),
            "FUNC002",
        ))
    }

    /// An operator with a `bytes` side: `a == b` and `a != b` compare two
    /// bytes values octet by octet (decision TYP-02); every other operator,
    /// and a comparison with another type, is SEM004.
    pub(super) fn infer_bytes_operator(
        &mut self,
        op: &HirBinaryOp,
        left: TastExpression,
        right: TastExpression,
        location: &SourceLocation,
    ) -> Result<Option<(TastExpressionKind, ConcreteType, SourceLocation)>, CompilerError> {
        let both = left.expr_type == ConcreteType::Bytes && right.expr_type == ConcreteType::Bytes;
        if both && matches!(op, HirBinaryOp::Equal | HirBinaryOp::NotEqual) {
            let (kind, _, at) = Self::bytes_call(
                crate::typechecker::tast::BYTES_EQUAL,
                vec![left, right],
                ConcreteType::Boolean,
                location,
            );
            if matches!(op, HirBinaryOp::Equal) {
                return Ok(Some((kind, ConcreteType::Boolean, at)));
            }
            let equal = TastExpression {
                kind,
                expr_type: ConcreteType::Boolean,
                location: location.clone(),
            };
            return Ok(Some((
                TastExpressionKind::UnaryOperation {
                    operator: UnaryOperator::Not,
                    operand: Box::new(equal),
                },
                ConcreteType::Boolean,
                location.clone(),
            )));
        }
        let (message, help) = if matches!(op, HirBinaryOp::Equal | HirBinaryOp::NotEqual) {
            (
                format!(
                    "A bytes value is compared only with bytes, not with {}",
                    if left.expr_type == ConcreteType::Bytes {
                        &right.expr_type
                    } else {
                        &left.expr_type
                    }
                ),
                "Convert explicitly: text.toBytes() gives bytes, data.toText() gives text",
            )
        } else {
            (
                "This operator is not defined for bytes".to_string(),
                "bytes has == and !=, data[i], length(), slice(start, end), toList() and toText(); \
                 build new data with bytes.fromList(list)",
            )
        };
        Err(CompilerError::type_error_with_code(
            message,
            Some(help.to_string()),
            Some(self.located(location)),
            "SEM004",
        ))
    }

    /// SEM004: a `bytes` value printed or put in a text placeholder. Binary
    /// data has no text form of its own; the conversion is written out.
    pub(super) fn bytes_have_no_text(&self, location: &SourceLocation) -> CompilerError {
        CompilerError::type_error_with_code(
            "A bytes value has no text form".to_string(),
            Some(
                "Convert it explicitly: data.toText() for its UTF-8 text, data.toList() for its \
                 octets, data.length() for its size"
                    .to_string(),
            ),
            Some(self.located(location)),
            "SEM004",
        )
    }

    /// A method of a `bytes` value (type-system.md "The bytes type"):
    /// `length()`, `slice(start, end)`, `toList()` and `toText()`. Any other
    /// method is FUNC001.
    pub(super) fn infer_bytes_method(
        &mut self,
        receiver: TastExpression,
        method: &str,
        mut arguments: Vec<TastExpression>,
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        use crate::typechecker::tast::{BYTES_LENGTH, BYTES_SLICE, BYTES_TO_LIST, BYTES_TO_TEXT};
        if method == "toString" {
            return Err(self.bytes_have_no_text(location));
        }
        // The count and result come from the method table (#230); this
        // names the runtime operation of each.
        let entry = crate::typechecker::method_table::find(&ConcreteType::Bytes, method);
        let operation = match method {
            "length" => Some(BYTES_LENGTH),
            "slice" => Some(BYTES_SLICE),
            "toList" => Some(BYTES_TO_LIST),
            "toText" => Some(BYTES_TO_TEXT),
            _ => None,
        };
        let (name, count, result) = match (entry, operation) {
            (Some(entry), Some(operation)) => (
                operation,
                entry.params.len(),
                entry.returns.resolve(&ConcreteType::Bytes),
            ),
            _ => {
                return Err(CompilerError::type_error_with_code(
                    format!("`bytes` has no method '{}'", method),
                    Some(
                        "A bytes value has length(), slice(start, end), toList() and toText(), \
                         `data[i]` reads one octet and `==` compares two values"
                            .to_string(),
                    ),
                    Some(self.located(location)),
                    "FUNC001",
                ));
            }
        };
        self.expect_bytes_arguments(&format!("{}()", method), &arguments, count, location)?;
        for argument in arguments.iter_mut() {
            let at = argument.location.clone();
            self.require_assignable(argument, &ConcreteType::INTEGER, &at);
        }
        let mut call_arguments = vec![receiver];
        call_arguments.extend(arguments);
        Ok(Self::bytes_call(name, call_arguments, result, location))
    }
}
