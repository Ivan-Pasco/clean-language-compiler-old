//! List and literal values: element types, empty literals and literal
//! values.

use super::TypeInference;
use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::hir::HirType;
use crate::resolver::{ResolvedHirExpression, SymbolId};
use crate::typechecker::tast::{ConcreteType, TastExpressionKind, TastLiteral};

impl<'a> TypeInference<'a> {
    /// SEM026 (decision 1.12, LEX-17, EXP-12): an empty `[]` or `{}` where
    /// no type is expected (a method's receiver, an index base, the source
    /// of `iterate`) has no type to take.
    pub(super) fn reject_untyped_empty_literal(&mut self, expr: &ResolvedHirExpression) {
        let empty = match expr {
            ResolvedHirExpression::Array { elements, .. } => elements.is_empty(),
            ResolvedHirExpression::Literal {
                value: crate::ast::Value::List(elements),
                ..
            } => elements.is_empty(),
            ResolvedHirExpression::ObjectLiteral { fields, .. } => fields.is_empty(),
            _ => false,
        };
        if empty {
            self.errors.push(CompilerError::type_error_with_code(
                "this literal needs a declared type",
                Some(
                    "the type of this literal cannot be read from its items: declare a variable with a type, `list<string> names = []`"
                        .to_string(),
                ),
                Some(expr.location().clone()),
                "SEM026",
            ));
        }
    }

    /// Record that the list literal `expr` is stored into `target`, so
    /// `infer_array_expression` can use the declared element type.
    pub(super) fn expect_list_literal_target(
        &mut self,
        expr: &ResolvedHirExpression,
        target: &ConcreteType,
    ) {
        self.list_literal_target = match expr {
            ResolvedHirExpression::Array { .. } => Some(target.clone()),
            // `[a, b] onError []`: the literal is still stored into `target`.
            ResolvedHirExpression::OnError { expression, .. }
                if matches!(**expression, ResolvedHirExpression::Array { .. }) =>
            {
                Some(target.clone())
            }
            _ => None,
        };
    }

    /// The type two list elements share: the same type, the wider of two
    /// numeric types (`integer` widens to `integer:64` and to `number`,
    /// type-system.md §5), or rows of such types. `None` when a value of
    /// one cannot be stored where the other is expected (`integer` and
    /// `string`). Elements that are not scalar, string or list values (class
    /// instances, `any`) share the first element's type, as before.
    pub(super) fn unify_literal_element_types(
        a: &ConcreteType,
        b: &ConcreteType,
    ) -> Option<ConcreteType> {
        if a == b {
            return Some(a.clone());
        }
        // (bits, unsigned) of an integer type
        let integer = |t: &ConcreteType| match t {
            ConcreteType::Integer => Some((32u8, false)),
            ConcreteType::IntegerSized { bits, unsigned } => Some((*bits, *unsigned)),
            _ => None,
        };
        let is_number =
            |t: &ConcreteType| matches!(t, ConcreteType::Number | ConcreteType::NumberSized { .. });
        let numeric = |t: &ConcreteType| integer(t).is_some() || is_number(t);
        if numeric(a) && numeric(b) {
            if is_number(a) || is_number(b) {
                return Some(ConcreteType::Number);
            }
            let ((bits_a, unsigned_a), (bits_b, unsigned_b)) = (integer(a)?, integer(b)?);
            // Plain `integer` is 32 bits wide, so the small sizes share it.
            let (bits_a, bits_b) = (bits_a.max(32), bits_b.max(32));
            let (bits, unsigned) = if unsigned_a == unsigned_b {
                (bits_a.max(bits_b), unsigned_a)
            } else {
                // A signed and an unsigned type share the signed type wide
                // enough for both.
                let (unsigned_bits, signed_bits) = if unsigned_a {
                    (bits_a, bits_b)
                } else {
                    (bits_b, bits_a)
                };
                if unsigned_bits < signed_bits {
                    (signed_bits, false)
                } else if unsigned_bits < 64 {
                    (64, false)
                } else {
                    return None;
                }
            };
            return Some(match (bits, unsigned) {
                (32, false) => ConcreteType::Integer,
                _ => ConcreteType::IntegerSized { bits, unsigned },
            });
        }
        match (a, b) {
            // Rows of a nested literal share the type of their elements.
            (ConcreteType::Array(row_a), ConcreteType::Array(row_b)) => {
                let widens = matches!(
                    (&**row_a, &**row_b),
                    (ConcreteType::Integer, ConcreteType::Number)
                        | (ConcreteType::Number, ConcreteType::Integer)
                );
                widens.then(|| ConcreteType::Array(Box::new(ConcreteType::Number)))
            }
            _ if Self::is_primitive_value_type(a) && Self::is_primitive_value_type(b) => None,
            // A list row beside a scalar or a string.
            (ConcreteType::Array(_), t) | (t, ConcreteType::Array(_))
                if Self::is_primitive_value_type(t) =>
            {
                None
            }
            _ => Some(a.clone()),
        }
    }

    /// Helper: infer an `Array` literal expression.
    pub(super) fn infer_array_expression(
        &mut self,
        elements: &[ResolvedHirExpression],
        element_type: &HirType,
        location: &SourceLocation,
    ) -> Result<(TastExpressionKind, ConcreteType, SourceLocation), CompilerError> {
        // The element type the statement stores this literal into; for a
        // matrix, a row.
        let raw_target = self.list_literal_target.take();
        let has_target = raw_target.is_some();
        let expected_element = match raw_target {
            Some(ConcreteType::Array(element)) => Some(*element),
            Some(ConcreteType::Matrix(element)) => Some(ConcreteType::Array(element)),
            _ => None,
        };
        let mut tast_elements = Vec::new();
        for element in elements {
            if let (ResolvedHirExpression::Array { .. }, Some(expected)) =
                (element, &expected_element)
            {
                self.list_literal_target = Some(expected.clone());
            }
            let tast_element = self.infer_expression(element)?;
            self.list_literal_target = None;
            tast_elements.push(tast_element);
        }

        // The type the elements share: a number after an integer makes a
        // list of numbers, an `integer:64` after an integer a list of
        // `integer:64`. A mismatch is two elements that cannot share one type.
        let mut shared = tast_elements.first().map(|e| e.expr_type.clone());
        let mut mismatch: Option<(ConcreteType, usize)> = None;
        for (index, element) in tast_elements.iter().enumerate().skip(1) {
            let Some(current) = &shared else { break };
            match Self::unify_literal_element_types(current, &element.expr_type) {
                Some(next) => shared = Some(next),
                None => {
                    mismatch = Some((current.clone(), index));
                    break;
                }
            }
        }

        // Checked against a declared `list<T>`, every element is checked
        // against `T` (syntax/expressions.md), not against the other
        // elements: `list<integer:64u> hs = [18446744073709551615, 1]`. An
        // integer constant is range-checked where it is stored.
        if mismatch.is_some() {
            if let Some(declared) = &expected_element {
                let integer_target = matches!(
                    declared,
                    ConcreteType::Integer | ConcreteType::IntegerSized { .. }
                );
                if tast_elements.iter().all(|e| {
                    e.expr_type.is_assignable_to(declared)
                        || (integer_target && Self::integer_constant(e).is_some())
                }) {
                    mismatch = None;
                    shared = Some(declared.clone());
                }
            }
        }

        // A literal stored into `list<any>` holds every element as an `any`.
        let stored_as_any =
            matches!(expected_element, Some(ConcreteType::Any)) && !tast_elements.is_empty();

        // A list literal with runtime elements (`[title]`) has no element type
        // from the HIR; it is the shared type of its elements. A literal of
        // constants carries the type of its first constant, so the shared
        // type decides there too.
        // Elements of different classes share their nearest common parent.
        let shared_type = match (&shared, &mismatch) {
            (Some(shared), None)
                if Self::is_primitive_value_type(shared)
                    || matches!(shared, ConcreteType::Array(_)) =>
            {
                Some(shared.clone())
            }
            _ => None,
        };
        // A sized integer list (`list<integer:32u> xs = [big, 7]`) takes its
        // declared type when every element can be stored into it, since a
        // plain `integer` is assignable to any sized integer.
        // A list of integers stored into a list of another integer type
        // (`list<integer:8> xs = [1, n]` with a plain `integer` n) also
        // takes the declared type; each element is checked as it is stored.
        let shared_type = match (&expected_element, &shared_type) {
            (Some(declared @ ConcreteType::IntegerSized { .. }), Some(shared))
                if !shared.is_assignable_to(declared)
                    && tast_elements
                        .iter()
                        .all(|e| e.expr_type.is_assignable_to(declared)) =>
            {
                Some(declared.clone())
            }
            (
                Some(declared @ (ConcreteType::Integer | ConcreteType::IntegerSized { .. })),
                Some(shared),
            ) if shared != declared
                && (shared.is_signed_integer()
                    || matches!(shared, ConcreteType::IntegerSized { .. }))
                && tast_elements
                    .iter()
                    .all(|e| e.expr_type.is_assignable_to(declared)) =>
            {
                Some(declared.clone())
            }
            _ => shared_type,
        };
        let concrete_element_type = if stored_as_any {
            ConcreteType::Any
        } else {
            match (element_type, tast_elements.first()) {
                (HirType::Void, Some(first)) => {
                    let classes: Option<Vec<SymbolId>> = tast_elements
                        .iter()
                        .map(|e| match e.expr_type {
                            ConcreteType::Class { symbol_id, .. } => Some(symbol_id),
                            _ => None,
                        })
                        .collect();
                    match classes.and_then(|ids| self.nearest_common_class(&ids)) {
                        Some(symbol_id) => ConcreteType::Class {
                            symbol_id,
                            type_args: Vec::new(),
                        },
                        None => shared_type.unwrap_or_else(|| first.expr_type.clone()),
                    }
                }
                (_, Some(_)) => {
                    shared_type.unwrap_or_else(|| self.hir_type_to_concrete(element_type))
                }
                // An empty literal takes the element type it is stored
                // into (`[[1], []]` in a `list<list<integer>>`).
                (_, None) => match &expected_element {
                    Some(declared) => declared.clone(),
                    None => self.hir_type_to_concrete(element_type),
                },
            }
        };

        // SEM001: the elements of a list literal share one type. Only
        // scalar, string and list elements are compared here; class and
        // capability elements are checked where the list is used.
        if !stored_as_any {
            if let Some((current, index)) = mismatch {
                let element = &tast_elements[index];
                let message = format!(
                    "List elements must share one type: found {} and {}",
                    current, element.expr_type
                );
                // SEM026 (decision 1.12, EXP-12): with no expected type the
                // literal needs a declared one.
                self.errors.push(if has_target {
                    CompilerError::type_error(message, None, Some(element.location.clone()))
                } else {
                    CompilerError::type_error_with_code(
                        format!("this literal needs a declared type: {}", message),
                        Some(
                            "declare the variable with a type, `list<any> items = [1, \"a\"]`"
                                .to_string(),
                        ),
                        Some(element.location.clone()),
                        "SEM026",
                    )
                });
            }
        }

        // A row stored among rows of numbers is a list of numbers too.
        if let ConcreteType::Array(_) = &concrete_element_type {
            for element in tast_elements.iter_mut() {
                Self::widen_integer_list_to_number_list(element, &concrete_element_type);
            }
        }

        // A list of integers holds plain (64-bit) `integer` elements unless
        // the statement stores it into a list of a sized integer
        // (decision 2.9): the 32-bit literals and values widen.
        let mut concrete_element_type = concrete_element_type;
        if concrete_element_type == ConcreteType::Integer
            && !matches!(
                expected_element,
                Some(ConcreteType::Integer | ConcreteType::IntegerSized { .. })
            )
        {
            concrete_element_type = ConcreteType::INTEGER;
            for element in tast_elements.iter_mut() {
                Self::widen_literal_to_declared_type(element, &ConcreteType::INTEGER);
            }
        }

        let array_type = ConcreteType::Array(Box::new(concrete_element_type.clone()));

        Ok((
            TastExpressionKind::ArrayLiteral {
                elements: tast_elements,
                element_type: concrete_element_type,
            },
            array_type,
            location.clone(),
        ))
    }

    /// Infer type for a literal
    pub(super) fn infer_literal(&self, literal: &crate::ast::Value) -> (TastLiteral, ConcreteType) {
        match literal {
            // `integer` is 32-bit (type-system.md §2): a literal outside its
            // range is an `integer:64` value, which is how the MIR builder
            // already emits it.
            crate::ast::Value::Integer(value) if i32::try_from(*value).is_err() => (
                TastLiteral::Integer(*value),
                ConcreteType::IntegerSized {
                    bits: 64,
                    unsigned: false,
                },
            ),
            crate::ast::Value::Integer(value) => {
                (TastLiteral::Integer(*value), ConcreteType::Integer)
            }
            // Above i64::MAX: an `integer:64u` value, carried as its 64-bit
            // pattern (the MIR builder emits it as an i64 constant).
            crate::ast::Value::UnsignedInteger(value) => (
                TastLiteral::Integer(*value as i64),
                ConcreteType::IntegerSized {
                    bits: 64,
                    unsigned: true,
                },
            ),
            crate::ast::Value::Number(value) => (TastLiteral::Number(*value), ConcreteType::Number),
            crate::ast::Value::String(value) => {
                (TastLiteral::String(value.clone()), ConcreteType::String)
            }
            crate::ast::Value::Boolean(value) => {
                (TastLiteral::Boolean(*value), ConcreteType::Boolean)
            }
            // `none` literal — typed as Null at the expression level.
            // The function-level return-type analysis in `infer_function` will later wrap
            // the function's declared return type in Optional(T) when it sees a Null return.
            crate::ast::Value::None => (TastLiteral::Null, ConcreteType::Null),
            crate::ast::Value::List(elements) => {
                // Infer list type from elements
                if elements.is_empty() {
                    // An empty list literal takes its element type from the
                    // declaration or parameter it is assigned to.
                    (TastLiteral::Null, ConcreteType::Unknown)
                } else {
                    // Infer element type from first element (could be improved)
                    let (_first_lit, first_type) = self.infer_literal(&elements[0]);
                    (TastLiteral::Null, ConcreteType::Array(Box::new(first_type)))
                }
            }
        }
    }
}
