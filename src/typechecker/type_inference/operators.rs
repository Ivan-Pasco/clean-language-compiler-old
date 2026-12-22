//! Binary and unary operators, and the operands they accept.

use super::TypeInference;
use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::hir::{HirBinaryOp, HirUnaryOp};
use crate::resolver::SymbolId;
use crate::typechecker::tast::{AssignRole, ConcreteType, TypeConstraint, UnaryOperator};

impl<'a> TypeInference<'a> {
    /// Whether two operand types may be compared with `==`, `!=` or `is`
    /// (06-expressions.md §Comparison Operators, spec decision C1): the same
    /// type, numeric types with each other, `T` with `T?`, anything with
    /// `none`, a class with its parent or child, and `any` with anything.
    /// Types that are not yet resolved (generics, unknown, unions,
    /// interfaces, functions) are never reported here.
    pub(super) fn equality_operands_related(
        &self,
        left: &ConcreteType,
        right: &ConcreteType,
    ) -> bool {
        use ConcreteType as T;
        if left == right {
            return true;
        }
        match (left, right) {
            (T::Optional(l), r) => self.equality_operands_related(l, r),
            (l, T::Optional(r)) => self.equality_operands_related(l, r),
            (T::Any | T::Null | T::Undefined | T::Unknown, _)
            | (_, T::Any | T::Null | T::Undefined | T::Unknown) => true,
            (T::Generic { .. } | T::Union(_) | T::Interface { .. }, _)
            | (_, T::Generic { .. } | T::Union(_) | T::Interface { .. }) => true,
            (T::Function { .. } | T::Handler | T::Namespace, _)
            | (_, T::Function { .. } | T::Handler | T::Namespace) => true,
            (l, r) if l.is_numeric() && r.is_numeric() => true,
            (T::Array(l), T::Array(r)) | (T::Matrix(l), T::Matrix(r)) => {
                self.equality_operands_related(l, r)
            }
            (T::Pairs(lk, lv), T::Pairs(rk, rv)) => {
                self.equality_operands_related(lk, rk) && self.equality_operands_related(lv, rv)
            }
            (T::Class { symbol_id: l, .. }, T::Class { symbol_id: r, .. }) => {
                l == r || self.class_inherits(*l, *r) || self.class_inherits(*r, *l)
            }
            _ => false,
        }
    }

    /// Whether class `child` inherits (directly or not) from class `ancestor`.
    pub(super) fn class_inherits(&self, child: SymbolId, ancestor: SymbolId) -> bool {
        let mut current = child;
        // The loop is bounded by the symbol count so a cyclic hierarchy
        // (reported elsewhere) cannot hang the checker.
        for _ in 0..self.symbol_table.all_symbols().len() + 1 {
            match self.symbol_table.get_symbol(current).map(|s| &s.kind) {
                Some(crate::resolver::SymbolKind::Class {
                    parent: Some(parent),
                    ..
                }) => {
                    if *parent == ancestor {
                        return true;
                    }
                    current = *parent;
                }
                _ => return false,
            }
        }
        false
    }

    /// Infer result type of binary operation
    pub(super) fn infer_binary_operation(
        &mut self,
        operator: &HirBinaryOp,
        left_type: &ConcreteType,
        right_type: &ConcreteType,
        location: &SourceLocation,
    ) -> Result<ConcreteType, CompilerError> {
        let location = &self.located(location);
        // SEM004: `and` and `or` take boolean operands (06-expressions.md
        // §Logical Operators). `or` is not a fallback for a `T?` — that is
        // `default`, which only replaces none.
        if matches!(operator, HirBinaryOp::And | HirBinaryOp::Or) {
            let keyword = if matches!(operator, HirBinaryOp::And) {
                "and"
            } else {
                "or"
            };
            self.check_logical_operand(keyword, left_type, true, location)?;
            self.check_logical_operand(keyword, right_type, false, location)?;
            return Ok(ConcreteType::Boolean);
        }

        // Optional guarded-use enforcement (spec Step 5):
        // When an Optional(T) value appears in a context that requires T, the compiler must
        // emit an error.  The following operators are "safe" contexts for Optional:
        //   - Equal / NotEqual / Is  →  comparison against none  (`x == none`)
        //   - NullCoalesce                   →  null coalescing           (`x default fallback`)
        // All other operators (arithmetic, string concatenation, ordering)
        // require the operand to be unwrapped first.
        let operator_allows_optional = matches!(
            operator,
            HirBinaryOp::Equal
                | HirBinaryOp::NotEqual
                | HirBinaryOp::Is
                | HirBinaryOp::NullCoalesce
        );

        if !operator_allows_optional {
            // SEM004 (decision 1.10, gap TYP-11): an operator does not apply
            // to a value that may be none.
            for operand in [left_type, right_type] {
                if let ConcreteType::Optional(inner) = operand {
                    let name = format!("{}?", inner.source_name(Some(self.symbol_table)));
                    return Err(CompilerError::type_error_with_code(
                        format!(
                            "operator `{}` does not apply to `{name}`: `{name}` does not support \
                             this operation",
                            Self::operator_text(operator)
                        ),
                        Some(format!(
                            "A value of type `{name}` may be none: test it with `if value isnt none`, write \
                             `value!` when it cannot be none, or give a fallback with `value \
                             default fallback`"
                        )),
                        Some(location.clone()),
                        "SEM004",
                    ));
                }
            }
        }

        // `a + b` on two lists of one element type: a new list with the
        // items of `a`, then those of `b` (decision MTH-03).
        if let (HirBinaryOp::Add, ConcreteType::Array(left_elem), ConcreteType::Array(right_elem)) =
            (operator, left_type, right_type)
        {
            if left_elem == right_elem {
                return Ok(left_type.clone());
            }
            return Err(CompilerError::type_error(
                format!(
                    "`+` joins two lists of one element type, not '{}' and '{}'",
                    left_type, right_type
                ),
                None,
                Some(location.clone()),
            ));
        }

        // Matrix arithmetic: `matrix + matrix`, `matrix - matrix` and
        // `matrix * matrix` of the same element type (06-expressions.md
        // §Matrix Operations); nothing else is defined for a matrix.
        let is_matrix = |t: &ConcreteType| matches!(t, ConcreteType::Matrix(_));
        let is_text = |t: &ConcreteType| matches!(t, ConcreteType::String);
        if (is_matrix(left_type) || is_matrix(right_type))
            && matches!(
                operator,
                HirBinaryOp::Add
                    | HirBinaryOp::Subtract
                    | HirBinaryOp::Multiply
                    | HirBinaryOp::Divide
                    | HirBinaryOp::Modulo
                    | HirBinaryOp::Power
            )
            && !(matches!(operator, HirBinaryOp::Add)
                && (is_text(left_type) || is_text(right_type)))
        {
            if matches!(
                operator,
                HirBinaryOp::Add | HirBinaryOp::Subtract | HirBinaryOp::Multiply
            ) {
                if let (ConcreteType::Matrix(left_elem), ConcreteType::Matrix(right_elem)) =
                    (left_type, right_type)
                {
                    if left_elem == right_elem
                        && (left_elem.is_signed_integer()
                            || matches!(**left_elem, ConcreteType::Number))
                    {
                        return Ok(left_type.clone());
                    }
                }
                // `A * s`: every element times the number `s` (stdlib
                // core.md "Matrices", EXP-10). An integer matrix takes an
                // integer, a number matrix a number or an integer.
                if let (HirBinaryOp::Multiply, ConcreteType::Matrix(element)) =
                    (operator, left_type)
                {
                    let scalar_fits = match &**element {
                        ConcreteType::Number => {
                            right_type.is_signed_integer()
                                || matches!(right_type, ConcreteType::Number)
                        }
                        // An `integer:32` matrix takes a 32-bit scalar; a
                        // plain (64-bit) `integer` matrix any integer.
                        ConcreteType::Integer => matches!(right_type, ConcreteType::Integer),
                        e if e.is_integer64() => right_type.is_signed_integer(),
                        _ => false,
                    };
                    if scalar_fits {
                        return Ok(left_type.clone());
                    }
                }
            }
            self.errors.push(CompilerError::Validation {
                context: Box::new(
                    crate::error::ErrorContext::new(
                        format!(
                            "Incompatible operand types '{}' and '{}' for a matrix operator",
                            left_type, right_type
                        ),
                        Some(
                            "A matrix can be added to, subtracted from or multiplied by another matrix of the same element type (integer or number)"
                                .to_string(),
                        ),
                        Some(location.clone()),
                    )
                    .with_error_code("SEM004"),
                ),
            });
            return Ok(ConcreteType::Unknown);
        }

        match operator {
            HirBinaryOp::Add => {
                // Addition is overloaded: numeric addition OR string concatenation
                match (left_type, right_type) {
                    // String concatenation: string + string = string
                    (ConcreteType::String, ConcreteType::String) => Ok(ConcreteType::String),

                    // String concatenation: string + any = string (automatic conversion)
                    (ConcreteType::String, _) => Ok(ConcreteType::String),
                    (_, ConcreteType::String) => Ok(ConcreteType::String),

                    // Numeric addition: check if both can be treated as numbers
                    _ => {
                        // For purely numeric types and matrices, do appropriate addition
                        match (left_type, right_type) {
                            // Arithmetic on 32-bit operands (literals,
                            // lengths, `integer:32`) is computed in plain
                            // 64-bit `integer` (decision 2.9).
                            (ConcreteType::Integer, ConcreteType::Integer) => {
                                Ok(ConcreteType::INTEGER)
                            }
                            (ConcreteType::Number, ConcreteType::Number) => {
                                Ok(ConcreteType::Number)
                            }
                            (ConcreteType::Integer, ConcreteType::Number)
                            | (ConcreteType::Number, ConcreteType::Integer) => {
                                Ok(ConcreteType::Number)
                            }

                            _ => {
                                // Try to constrain both operands to be numeric
                                self.add_constraint(TypeConstraint::Subtype {
                                    subtype: left_type.clone(),
                                    supertype: ConcreteType::Number,
                                    location: location.clone(),
                                    role: AssignRole::Other,
                                });

                                self.add_constraint(TypeConstraint::Subtype {
                                    subtype: right_type.clone(),
                                    supertype: ConcreteType::Number,
                                    location: location.clone(),
                                    role: AssignRole::Other,
                                });

                                // Result is the common supertype of operands for numeric addition
                                Ok(Self::arithmetic_result(left_type, right_type))
                            }
                        }
                    }
                }
            }

            HirBinaryOp::Subtract
            | HirBinaryOp::Multiply
            | HirBinaryOp::Divide
            | HirBinaryOp::Modulo
            | HirBinaryOp::Power => {
                // SEM004: arithmetic on a non-numeric operand.
                // Emit up-front when both operands are concrete and non-numeric.
                let is_concrete_non_numeric = |t: &ConcreteType| -> bool {
                    matches!(t, ConcreteType::String | ConcreteType::Boolean)
                };
                if is_concrete_non_numeric(left_type) || is_concrete_non_numeric(right_type) {
                    self.errors.push(CompilerError::Validation {
                        context: Box::new(
                            crate::error::ErrorContext::new(
                                format!(
                                    "Incompatible operand types '{}' and '{}' for arithmetic operator",
                                    left_type, right_type
                                ),
                                Some("Arithmetic operators require numeric operands (integer or number)".to_string()),
                                Some(location.clone()),
                            )
                            .with_error_code("SEM004"),
                        ),
                    });
                    return Ok(ConcreteType::Unknown);
                }

                // Handle different operation combinations
                match (left_type, right_type) {
                    // Integer-integer operations return integer
                    // Computed in plain 64-bit `integer` (decision 2.9).
                    (ConcreteType::Integer, ConcreteType::Integer) => Ok(ConcreteType::INTEGER),

                    _ => {
                        // For other numeric combinations, enforce Number constraint
                        self.add_constraint(TypeConstraint::Subtype {
                            subtype: left_type.clone(),
                            supertype: ConcreteType::Number,
                            location: location.clone(),
                            role: AssignRole::Other,
                        });

                        self.add_constraint(TypeConstraint::Subtype {
                            subtype: right_type.clone(),
                            supertype: ConcreteType::Number,
                            location: location.clone(),
                            role: AssignRole::Other,
                        });

                        // Result is the common supertype of operands
                        Ok(Self::arithmetic_result(left_type, right_type))
                    }
                }
            }

            HirBinaryOp::Equal | HirBinaryOp::NotEqual | HirBinaryOp::Is => {
                // 06-expressions.md §Comparison Operators: `==`, `!=` and `is`
                // compare values of the same type or of types that convert to
                // each other; unrelated types are SEM001 (spec decision C1).
                if !self.equality_operands_related(left_type, right_type) {
                    let symbol = match operator {
                        HirBinaryOp::Equal => "==",
                        HirBinaryOp::NotEqual => "!=",
                        _ => "is",
                    };
                    return Err(CompilerError::type_error(
                        format!(
                            "Cannot compare '{}' {} '{}': the types are unrelated",
                            left_type, symbol, right_type
                        ),
                        Some(
                            "`==`, `!=` and `is` need operands of the same type, numeric types, \
                             a class and its parent, or a `T?` and a `T`/none. Convert one side \
                             first, e.g. with toString() or toInteger()"
                                .to_string(),
                        ),
                        Some(location.clone()),
                    ));
                }
                Ok(ConcreteType::Boolean)
            }

            HirBinaryOp::Less
            | HirBinaryOp::LessEqual
            | HirBinaryOp::Greater
            | HirBinaryOp::GreaterEqual => {
                // Comparison requires compatible types
                self.add_constraint(TypeConstraint::Equality {
                    left: left_type.clone(),
                    right: right_type.clone(),
                    location: location.clone(),
                });

                Ok(ConcreteType::Boolean)
            }

            // Checked above.
            HirBinaryOp::And | HirBinaryOp::Or => Ok(ConcreteType::Boolean),

            // BOOK: null-coalescing - NullCoalesce operator (a default b)
            // Returns left if not null, otherwise returns right
            // Both sides should have compatible types
            HirBinaryOp::NullCoalesce => {
                // `value default fallback` is `value` when it is not null,
                // otherwise `fallback` (04-type-system.md): the result has the
                // operands' common type without the `?` of `value`, so
                // `integer n = maybe default 0` is a plain integer. A `null`
                // operand gives the other operand's type.
                let value_type = match left_type {
                    ConcreteType::Optional(inner) => (**inner).clone(),
                    other => other.clone(),
                };
                if value_type == ConcreteType::Null {
                    return Ok(right_type.clone());
                }
                if *right_type == ConcreteType::Null {
                    return Ok(left_type.clone());
                }
                // `data default fallback` on an `any` value replaces `none`
                // and is `any` again (types/type-system.md, any): the value
                // keeps its shape, so `(data default "").count` still reads
                // the field. The common type of `any` and the fallback's type
                // would be the fallback's type and turn the value into text
                // (issue #233).
                if value_type == ConcreteType::Any {
                    return Ok(ConcreteType::Any);
                }
                self.add_constraint(TypeConstraint::Equality {
                    left: value_type.clone(),
                    right: right_type.clone(),
                    location: location.clone(),
                });
                if matches!(right_type, ConcreteType::Optional(_)) {
                    Ok(right_type.clone())
                } else {
                    // The common type of both operands: `none default 2.5`
                    // is a number, `none default <integer:64>` an integer:64.
                    match self.find_common_type(&value_type, right_type) {
                        ConcreteType::Unknown => Ok(value_type),
                        common => Ok(common),
                    }
                }
            }
        }
    }

    /// SEM004: an operand of `and`, `or` or `not` must be a boolean
    /// (06-expressions.md §Logical Operators). An `any` holding a boolean is
    /// checked at run time; a `T?` is not a boolean, and the fallback for
    /// one is `default`.
    /// The type of `left op right` for numeric operands: their common
    /// supertype, except that arithmetic on `integer:32u` is computed in
    /// plain `integer`, as for the other sized forms, and checked when it
    /// is stored back into a sized type (type-system.md, Integer Precision
    /// Modifiers; #204). `3 - 5` on two `integer:32u` values is `-2`.
    pub(super) fn arithmetic_result(left: &ConcreteType, right: &ConcreteType) -> ConcreteType {
        let common = left.common_supertype(right);
        if common
            == (ConcreteType::IntegerSized {
                bits: 32,
                unsigned: true,
            })
        {
            return ConcreteType::INTEGER;
        }
        common
    }

    pub(super) fn check_logical_operand(
        &mut self,
        keyword: &str,
        operand_type: &ConcreteType,
        is_left: bool,
        location: &SourceLocation,
    ) -> Result<(), CompilerError> {
        match operand_type {
            ConcreteType::Boolean | ConcreteType::Any | ConcreteType::Unknown => Ok(()),
            // An unresolved type variable becomes a boolean.
            ConcreteType::Generic { .. } => {
                self.add_constraint(TypeConstraint::Equality {
                    left: operand_type.clone(),
                    right: ConcreteType::Boolean,
                    location: location.clone(),
                });
                Ok(())
            }
            _ => Err(Self::logical_operand_error(
                keyword,
                operand_type,
                is_left,
                Some(self.symbol_table),
                location,
            )),
        }
    }

    /// The SEM004 error for a non-boolean operand of `and`, `or` or `not`.
    pub(super) fn logical_operand_error(
        keyword: &str,
        operand_type: &ConcreteType,
        is_left: bool,
        symbol_table: Option<&crate::resolver::GlobalSymbolTable>,
        location: &SourceLocation,
    ) -> CompilerError {
        let type_name = match operand_type {
            ConcreteType::Optional(inner) => format!("{}?", inner.source_name(symbol_table)),
            other => other.source_name(symbol_table),
        };
        let help = match operand_type {
            ConcreteType::Optional(_) if is_left && keyword == "or" => {
                "use `x default y` for a fallback value".to_string()
            }
            ConcreteType::Optional(inner) if **inner == ConcreteType::Boolean => {
                "use `x!` when it cannot be none, or `x default false`".to_string()
            }
            ConcreteType::Optional(_) if keyword == "not" => {
                "compare with none to get a boolean, e.g. `x == none`".to_string()
            }
            ConcreteType::Optional(_) => {
                "compare with none to get a boolean, e.g. `x != none`".to_string()
            }
            _ if keyword == "not" => {
                "`not` takes a boolean; compare the value to get one, e.g. `x == 0`".to_string()
            }
            _ => format!(
                "`{keyword}` takes boolean operands; compare the value to get one, e.g. `x != 0`"
            ),
        };
        CompilerError::semantic_error_with_code(
            format!("'{keyword}' cannot be applied to a value of type {type_name}"),
            Some(help),
            Some(location.clone()),
            "SEM004",
        )
    }

    /// Infer the result type of a unary operation
    pub(super) fn infer_unary_operation(
        &self,
        operator: &HirUnaryOp,
        operand_type: &ConcreteType,
        location: &SourceLocation,
    ) -> Result<ConcreteType, CompilerError> {
        let location = &self.located(location);
        match operator {
            HirUnaryOp::Negate => match operand_type {
                // `-x` of a 32-bit value is a plain 64-bit `integer`.
                ConcreteType::Integer => Ok(ConcreteType::INTEGER),
                ConcreteType::Number
                | ConcreteType::IntegerSized { .. }
                | ConcreteType::NumberSized { .. } => Ok(operand_type.clone()),
                // An `any` is checked at run time; an unknown type was
                // already reported.
                ConcreteType::Any | ConcreteType::Unknown | ConcreteType::Generic { .. } => {
                    Ok(ConcreteType::Unknown)
                }
                // SEM004: unary minus is defined for numbers only; a `T?`
                // may be none and is unwrapped first.
                ConcreteType::Optional(inner) => Err(CompilerError::semantic_error_with_code(
                    format!(
                        "Unary '-' cannot be applied to a value of type {}?",
                        inner.source_name(Some(self.symbol_table))
                    ),
                    Some("The value may be none: negate `value!` or `value default 0`".to_string()),
                    Some(location.clone()),
                    "SEM004",
                )),
                _ => Err(CompilerError::semantic_error_with_code(
                    format!(
                        "Unary '-' cannot be applied to a value of type {}",
                        operand_type.source_name(Some(self.symbol_table))
                    ),
                    Some("Negation is defined for integer and number values".to_string()),
                    Some(location.clone()),
                    "SEM004",
                )),
            },
            // SEM004: `not` is defined for booleans only (an `any` holding
            // a boolean is checked at runtime).
            HirUnaryOp::Not => match operand_type {
                ConcreteType::Boolean | ConcreteType::Any | ConcreteType::Unknown => {
                    Ok(ConcreteType::Boolean)
                }
                _ => Err(Self::logical_operand_error(
                    "not",
                    operand_type,
                    false,
                    Some(self.symbol_table),
                    location,
                )),
            },
            // BOOK: required-operator - Postfix ! assertion for null check
            // Required operator returns the same type, just adds runtime null check
            // `value!` traps when the value is null and otherwise is the
            // underlying T of a T? (04-type-system.md, Nullable Types).
            HirUnaryOp::Required => match operand_type {
                ConcreteType::Optional(inner) => Ok((**inner).clone()),
                other => Ok(other.clone()),
            },
        }
    }

    /// Convert HIR unary operator to TAST unary operator
    pub(super) fn convert_unary_operator(&self, op: &HirUnaryOp) -> UnaryOperator {
        match op {
            HirUnaryOp::Negate => UnaryOperator::Negate,
            HirUnaryOp::Not => UnaryOperator::Not,
            // BOOK: required-operator - Postfix ! assertion for null check
            HirUnaryOp::Required => UnaryOperator::Required,
        }
    }
}
