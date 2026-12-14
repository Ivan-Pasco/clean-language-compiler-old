//! When a value may be used where a type is expected, and the implicit
//! conversions the checker inserts (widening, boxing into optionals and
//! `any` lists).

use super::TypeInference;
use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::hir::HirBinaryOp;
use crate::resolver::{ResolvedHirExpression, SymbolId};
use crate::typechecker::constraint_solver::ConstraintSolver;
use crate::typechecker::tast::{
    AssignRole, ConcreteType, TastExpression, TastExpressionKind, TastLiteral, TypeConstraint,
    LIST_WIDEN_F64, LIST_WIDEN_I64, LIST_WIDEN_I64_F64, OPTIONAL_BOX,
};

impl<'a> TypeInference<'a> {
    /// `value` is stored where a `target` is expected (assignment, argument,
    /// return): widen a literal to the target type and require the value's
    /// type to be assignable to it (directional, type-system.md §5).
    pub(super) fn require_assignable(
        &mut self,
        value: &mut TastExpression,
        target: &ConcreteType,
        location: &SourceLocation,
    ) {
        self.require_assignable_as(value, target, location, AssignRole::Other);
    }

    /// `require_assignable` for a slot whose kind picks the error code of a
    /// `T?` stored as a `T`: SEM001 assignment, SEM016 argument, SEM015
    /// return (decision 1.10, gap TYP-11).
    pub(super) fn require_assignable_as(
        &mut self,
        value: &mut TastExpression,
        target: &ConcreteType,
        location: &SourceLocation,
        role: AssignRole,
    ) {
        // An empty `[]` / `{}` takes the type of the slot it is stored in,
        // as in a declaration (`items: []` as an argument, `return []`).
        let slot = match target {
            ConcreteType::Optional(inner) => inner.as_ref(),
            other => other,
        };
        match (&mut value.kind, slot) {
            (
                TastExpressionKind::ArrayLiteral {
                    elements,
                    element_type,
                },
                ConcreteType::Array(element),
            ) if elements.is_empty() => {
                *element_type = (**element).clone();
                value.expr_type = slot.clone();
            }
            (TastExpressionKind::ObjectLiteral { fields }, ConcreteType::Pairs(..))
                if fields.is_empty() =>
            {
                value.expr_type = slot.clone();
            }
            _ => {}
        }
        self.fit_to_expected_type(value, target);
        Self::widen_literal_to_declared_type(value, target);
        self.check_list_copy(value, target, location);
        Self::widen_integer_list_to_number_list(value, target);
        Self::box_list_into_any_list(value, target);
        // The elements of a list literal and the values of a pairs literal
        // are stored into the target's element slots: `["a", none]` is not a
        // `list<string>` (type-system.md §8), and each element stored into
        // an optional primitive slot is boxed.
        match (&mut value.kind, target) {
            (
                TastExpressionKind::ArrayLiteral {
                    elements,
                    element_type,
                },
                ConcreteType::Array(element),
            ) => {
                let element = (**element).clone();
                let boxes = element.optional_primitive().is_some();
                self.fit_literal_rows(elements, element_type, &element, &mut value.expr_type);
                self.fit_pairs_literal_elements(
                    elements,
                    element_type,
                    &element,
                    &mut value.expr_type,
                );
                for item in elements.iter_mut() {
                    if item.expr_type == ConcreteType::Null || boxes {
                        let location = item.location.clone();
                        self.require_assignable(item, &element, &location);
                    }
                }
                if boxes {
                    *element_type = element;
                    value.expr_type = target.clone();
                }
            }
            // The rows of a matrix literal are stored as `list<T>` rows.
            (
                TastExpressionKind::ArrayLiteral {
                    elements,
                    element_type,
                },
                ConcreteType::Matrix(row_element),
            ) => {
                let row_target = ConcreteType::Array(row_element.clone());
                // Rows of a matrix literal have one length (expressions.md
                // "List Literals", EXP-16).
                let lengths: Vec<usize> = elements
                    .iter()
                    .filter_map(|row| match &row.kind {
                        TastExpressionKind::ArrayLiteral { elements, .. } => Some(elements.len()),
                        _ => None,
                    })
                    .collect();
                if lengths.len() == elements.len() {
                    if let Some(index) = lengths.iter().position(|n| *n != lengths[0]) {
                        self.errors.push(CompilerError::semantic_error_with_code(
                            format!(
                                "The rows of a matrix have one length: row 0 has {} items, row {} has {}",
                                lengths[0], index, lengths[index]
                            ),
                            Some("Give every row the same number of items".to_string()),
                            Some(elements[index].location.clone()),
                            "SEM001",
                        ));
                    }
                }
                // `[[]]`: an empty row takes the matrix's row type (LEX-16).
                for row in elements.iter_mut() {
                    if let TastExpressionKind::ArrayLiteral {
                        elements: items,
                        element_type: row_type,
                    } = &mut row.kind
                    {
                        if items.is_empty() {
                            *row_type = (**row_element).clone();
                            row.expr_type = row_target.clone();
                        }
                    }
                }
                self.fit_literal_rows(elements, element_type, &row_target, &mut value.expr_type);
            }
            (TastExpressionKind::ObjectLiteral { fields }, ConcreteType::Pairs(_, value_type)) => {
                let value_type = (**value_type).clone();
                let boxes = value_type.optional_primitive().is_some();
                // Every value is stored into the declared value type: a
                // `number` is not an `integer`, a string is not either
                // (type-system.md §5/§6).
                for field in fields.iter_mut() {
                    let location = Self::located_value(&field.value.location, location);
                    self.require_assignable(&mut field.value, &value_type, &location);
                }
                if boxes {
                    value.expr_type = target.clone();
                } else {
                    // The literal is built as the pairs it is stored into
                    // (the native pairs layout), also when the slot is the
                    // parameter of a call the MIR builder reaches by name
                    // (a plugin helper behind `maps_to_helper`, AUT-24).
                    value.expr_type = slot.clone();
                }
            }
            _ => {}
        }
        // The value's own type is checked against the target, not the type
        // of the box it is wrapped in.
        let value_type = value.expr_type.clone();
        Self::box_into_optional_primitive(value, target);
        // The result of a call to a function that returns nothing (`void`)
        // is none: say so rather than "none cannot be used as ...".
        if value.expr_type == ConcreteType::Null && !ConstraintSolver::accepts_none(target) {
            let callee = match &value.kind {
                TastExpressionKind::FunctionCall { function, .. } => match &function.kind {
                    TastExpressionKind::Variable { name, .. } => Some(name.clone()),
                    _ => Some("the function".to_string()),
                },
                TastExpressionKind::MethodCall { method_name, .. }
                | TastExpressionKind::StaticMethodCall { method_name, .. } => {
                    Some(method_name.clone())
                }
                _ => None,
            };
            if let Some(callee) = callee {
                self.errors.push(CompilerError::type_error(
                    format!(
                        "`{}` returns nothing (void), so its result cannot be used as {}",
                        callee,
                        target.source_name(Some(self.symbol_table))
                    ),
                    Some(format!(
                        "Give `{}` a return type and return a value, or call it as a statement",
                        callee
                    )),
                    Some(location.clone()),
                ));
                return;
            }
        }
        // An integer constant stored into an integer type is checked by its
        // value (`fit_into_sized_integer`: "... does not fit in ..."), not by
        // the type of the literal (`integer:64`, `integer:64u`), so an
        // out-of-range constant is reported once.
        if Self::integer_constant(value).is_some() && Self::concrete_integer_range(target).is_some()
        {
            return;
        }
        self.add_constraint(TypeConstraint::Subtype {
            subtype: value_type,
            supertype: target.clone(),
            location: location.clone(),
            role,
        });
    }

    /// The condition of an `if` or `while` is a boolean. A `T?` is not one,
    /// even a `boolean?`: it may be none (type-system.md §8).
    pub(super) fn require_condition(
        &mut self,
        keyword: &str,
        condition: &TastExpression,
        location: &SourceLocation,
    ) {
        if let ConcreteType::Optional(inner) = &condition.expr_type {
            let name = inner.source_name(Some(self.symbol_table));
            let help = if **inner == ConcreteType::Boolean {
                "Use `value!` when it cannot be none, or `value default false`".to_string()
            } else {
                "Compare with none to get a boolean, e.g. `value != none`".to_string()
            };
            self.errors.push(CompilerError::type_error(
                format!(
                    "The `{}` condition must be a boolean, not a {}? (it may be none)",
                    keyword, name
                ),
                Some(help),
                Some(location.clone()),
            ));
            return;
        }
        match &condition.expr_type {
            ConcreteType::Boolean => {}
            // An `any` condition is SEM023 (`any_strict`).
            ConcreteType::Any => {}
            ConcreteType::Unknown | ConcreteType::Generic { .. } => {
                self.add_constraint(TypeConstraint::Equality {
                    left: condition.expr_type.clone(),
                    right: ConcreteType::Boolean,
                    location: location.clone(),
                });
            }
            // One clear headline for every condition that is not a
            // boolean (gap CF-08).
            other => {
                let name = other.source_name(Some(self.symbol_table));
                self.errors.push(CompilerError::type_error(
                    format!(
                        "A condition must be true or false; this `{}` condition is {}",
                        keyword, name
                    ),
                    Some(format!(
                        "Compare the value to get a boolean, e.g. `{} value > 0` or `{} text != \"\"`",
                        keyword, keyword
                    )),
                    Some(location.clone()),
                ));
            }
        }
    }

    /// An empty `[]` or `{}` stored where a `target` is expected takes the
    /// target's type, so `list<integer> l = []` allocates an empty list of
    /// integers. `[]` is only a list (or matrix) and `{}` only a pairs
    /// (SEM001). Returns None when `expr` is not an empty literal, or is an
    /// empty object literal `{}`, which is inferred as written.
    pub(super) fn empty_collection_literal(
        &mut self,
        expr: &ResolvedHirExpression,
        target: &ConcreteType,
        location: &SourceLocation,
    ) -> Option<TastExpression> {
        let (is_list, typed_here) = match expr {
            ResolvedHirExpression::Array { elements, .. } if elements.is_empty() => (true, true),
            ResolvedHirExpression::Literal {
                value: crate::ast::Value::List(elements),
                ..
            } if elements.is_empty() => (true, true),
            ResolvedHirExpression::ObjectLiteral { fields, .. } if fields.is_empty() => {
                (false, false)
            }
            _ => return None,
        };
        fn holds(target: &ConcreteType, is_list: bool) -> bool {
            match target {
                ConcreteType::Unknown | ConcreteType::Any | ConcreteType::Generic { .. } => true,
                ConcreteType::Optional(inner) => holds(inner, is_list),
                ConcreteType::Array(_) | ConcreteType::Matrix(_) => is_list,
                ConcreteType::Pairs(_, _) => !is_list,
                _ => false,
            }
        }
        if !holds(target, is_list) {
            let (literal, kind) = if is_list {
                ("[]", "list")
            } else {
                ("{}", "pairs")
            };
            self.errors.push(CompilerError::type_error(
                format!(
                    "An empty {} `{}` cannot be used as {}",
                    kind,
                    literal,
                    target.source_name(Some(self.symbol_table))
                ),
                Some(if is_list {
                    "`[]` is an empty list; `{}` is an empty pairs".to_string()
                } else {
                    "`{}` is an empty pairs; `[]` is an empty list".to_string()
                }),
                Some(self.located(location)),
            ));
        }
        if !typed_here {
            return None;
        }
        let element_type = match target {
            ConcreteType::Array(element) => (**element).clone(),
            _ => ConcreteType::Unknown,
        };
        Some(TastExpression {
            kind: TastExpressionKind::ArrayLiteral {
                elements: vec![],
                element_type,
            },
            expr_type: target.clone(),
            location: expr.location().clone(),
        })
    }

    /// The source text of a binary operator, for diagnostics.
    pub(super) fn operator_text(operator: &HirBinaryOp) -> &'static str {
        match operator {
            HirBinaryOp::Add | HirBinaryOp::StringConcat => "+",
            HirBinaryOp::Subtract => "-",
            HirBinaryOp::Multiply => "*",
            HirBinaryOp::Divide => "/",
            HirBinaryOp::Modulo => "%",
            HirBinaryOp::Power => "^",
            HirBinaryOp::Equal => "==",
            HirBinaryOp::NotEqual => "!=",
            HirBinaryOp::Less => "<",
            HirBinaryOp::Greater => ">",
            HirBinaryOp::LessEqual => "<=",
            HirBinaryOp::GreaterEqual => ">=",
            HirBinaryOp::Is => "is",
            HirBinaryOp::And => "and",
            HirBinaryOp::Or => "or",
            HirBinaryOp::NullCoalesce => "default",
        }
    }

    /// A `T?` may be none, so its members are only reachable through
    /// `value!` (or a `default` fallback): reading a field, calling a method
    /// or indexing it directly is an error (04-type-system.md, Nullable
    /// Types).
    pub(super) fn reject_optional_receiver(
        &self,
        receiver_type: &ConcreteType,
        what: &str,
        location: &SourceLocation,
    ) -> Result<(), CompilerError> {
        if let ConcreteType::Optional(inner) = receiver_type {
            let name = inner.source_name(Some(self.symbol_table));
            return Err(CompilerError::type_error(
                format!(
                    "A value of type {}? may be none, so {} needs it unwrapped",
                    name, what
                ),
                Some(format!(
                    "Write `value!.…` when it cannot be none, or check `value == none` first and then use `value!`; `value default fallback` gives a {}",
                    name
                )),
                Some(self.located(location)),
            ));
        }
        Ok(())
    }

    /// A list literal of integer literals declared as `list<integer:32u>` or
    /// `list<integer:64u>` takes the declared element type when every
    /// literal is in its range (type-system.md §2: a literal fits any
    /// integer type that holds its value), as `integer:32u u = 5` does.
    /// Returns true when it retyped the list.
    pub(super) fn retype_unsigned_literal_list(
        tast_init: &mut TastExpression,
        declared_type: &ConcreteType,
    ) -> bool {
        let (
            TastExpressionKind::ArrayLiteral {
                elements,
                element_type,
            },
            ConcreteType::Array(declared_element),
        ) = (&mut tast_init.kind, declared_type)
        else {
            return false;
        };
        let ConcreteType::IntegerSized {
            bits: 32 | 64,
            unsigned: true,
        } = **declared_element
        else {
            return false;
        };
        let Some((min, max)) = Self::concrete_integer_range(declared_element) else {
            return false;
        };
        let fits = !elements.is_empty()
            && elements.iter().all(|element| match element.kind {
                TastExpressionKind::Literal {
                    value: TastLiteral::Integer(literal),
                } => (min..=max).contains(&Self::literal_value(literal, &element.expr_type)),
                _ => false,
            });
        if !fits {
            return false;
        }
        for element in elements.iter_mut() {
            element.expr_type = (**declared_element).clone();
        }
        *element_type = (**declared_element).clone();
        tast_init.expr_type = declared_type.clone();
        true
    }

    /// Widen an integer-literal expression's `expr_type` from the default `Integer` to a
    /// sized integer type when the surrounding declaration demands it. This is what tells the
    /// MIR builder to emit `MirConstant::Integer64` for an `integer:64 x = 999999999999`
    /// instead of the default `MirConstant::Integer` (which codegen narrows to i32).
    ///
    /// Only widens when:
    /// - the initializer is a plain integer literal (not a binary op, call, etc.)
    /// - the typechecker tagged it with the default `ConcreteType::Integer`
    /// - the declared type is `IntegerSized { bits, unsigned: false }`
    ///
    /// Non-literal initializers (e.g. arithmetic results) are not retagged here — they keep
    /// their inferred type and rely on the existing assignment-side cast logic.
    ///
    /// A list literal of integers declared as `list<number>` or
    /// `list<integer:64>` takes the declared element type, so the MIR builder
    /// lays its elements out as 8-byte values and converts each one.
    pub(super) fn widen_literal_to_declared_type(
        tast_init: &mut TastExpression,
        declared_type: &ConcreteType,
    ) {
        if Self::retype_unsigned_literal_list(tast_init, declared_type) {
            return;
        }
        if let (
            TastExpressionKind::ArrayLiteral {
                elements,
                element_type,
            },
            ConcreteType::Array(declared_element),
        ) = (&mut tast_init.kind, declared_type)
        {
            let widens = match **declared_element {
                ConcreteType::Number => matches!(
                    element_type,
                    ConcreteType::Integer | ConcreteType::IntegerSized { .. }
                ),
                ConcreteType::IntegerSized {
                    bits: 64,
                    unsigned: false,
                } => matches!(element_type, ConcreteType::Integer),
                _ => false,
            };
            if widens {
                for element in elements.iter_mut() {
                    Self::widen_literal_to_declared_type(element, declared_element);
                }
                *element_type = (**declared_element).clone();
                tast_init.expr_type = declared_type.clone();
            }
            return;
        }
        let TastExpressionKind::Literal {
            value: TastLiteral::Integer(literal),
        } = tast_init.kind
        else {
            return;
        };
        // An unsigned target takes a literal in its range, also one above
        // the signed 32-bit maximum (`integer:32u big = 3000000000`).
        if let ConcreteType::IntegerSized { unsigned: true, .. } = declared_type {
            if Self::concrete_integer_range(declared_type).is_some_and(|(min, max)| {
                (min..=max).contains(&Self::literal_value(literal, &tast_init.expr_type))
            }) {
                tast_init.expr_type = declared_type.clone();
            }
            return;
        }
        if !matches!(tast_init.expr_type, ConcreteType::Integer) {
            return;
        }
        if let ConcreteType::IntegerSized {
            bits,
            unsigned: false,
        } = declared_type
        {
            if *bits == 64 {
                tast_init.expr_type = declared_type.clone();
            }
        }
    }

    /// A value stored where an optional primitive `T?` is expected becomes
    /// the boxed form of `T?` (type-system.md §8, "Representation"): it is
    /// wrapped in `__optional_box`, which the MIR builder lowers to a box of
    /// the plain value, or to a conversion of an `any` or of another
    /// optional primitive (`integer?` into `number?`). `none` is already the
    /// null pointer, and a value of the target type is already boxed. The
    /// branches of a conditional expression, and the value and fallback of
    /// `onError`, are wrapped one by one.
    pub(super) fn box_into_optional_primitive(value: &mut TastExpression, target: &ConcreteType) {
        if target.optional_primitive().is_none()
            || value.expr_type == *target
            || matches!(value.expr_type, ConcreteType::Null)
        {
            return;
        }
        match &mut value.kind {
            TastExpressionKind::Conditional {
                then_expr,
                else_expr,
                ..
            } => {
                Self::box_into_optional_primitive(then_expr, target);
                Self::box_into_optional_primitive(else_expr, target);
                value.expr_type = target.clone();
                return;
            }
            // `risky() onError none`: the fallback is stored too.
            TastExpressionKind::OnError {
                expression,
                fallback,
            } => {
                Self::box_into_optional_primitive(expression, target);
                Self::box_into_optional_primitive(fallback, target);
                value.expr_type = target.clone();
                return;
            }
            _ => {}
        }
        let boxes = value.expr_type.is_primitive_value()
            || value.expr_type.optional_primitive().is_some()
            || matches!(
                value.expr_type,
                ConcreteType::Any | ConcreteType::Unknown | ConcreteType::Generic { .. }
            );
        if !boxes {
            return;
        }
        let location = value.location.clone();
        let inner = std::mem::replace(
            value,
            TastExpression {
                kind: TastExpressionKind::Literal {
                    value: TastLiteral::Null,
                },
                expr_type: ConcreteType::Null,
                location: location.clone(),
            },
        );
        *value = TastExpression {
            kind: TastExpressionKind::FunctionCall {
                function: Box::new(TastExpression {
                    kind: TastExpressionKind::Variable {
                        symbol_id: SymbolId(0),
                        name: OPTIONAL_BOX.to_string(),
                    },
                    expr_type: ConcreteType::Unknown,
                    location: location.clone(),
                }),
                arguments: vec![inner],
                type_args: Vec::new(),
            },
            expr_type: target.clone(),
            location,
        };
    }

    /// A `list<integer>` value stored where a `list<number>` is expected
    /// becomes a new list of numbers (type-system.md §5): the elements are
    /// stored in 4-byte slots in the one and 8-byte slots in the other, so
    /// the value is copied element by element (`__list_widen_f64`). The copy
    /// is a separate list; changing one does not change the other.
    pub(super) fn widen_integer_list_to_number_list(
        value: &mut TastExpression,
        target: &ConcreteType,
    ) {
        let is_list_of = |t: &ConcreteType, element: &ConcreteType| matches!(t, ConcreteType::Array(e) if **e == *element);
        let integer32 = ConcreteType::Integer;
        let integer = ConcreteType::INTEGER;
        let number = ConcreteType::Number;
        let copy = if is_list_of(&value.expr_type, &integer32) && is_list_of(target, &number) {
            LIST_WIDEN_F64
        } else if is_list_of(&value.expr_type, &integer32) && is_list_of(target, &integer) {
            LIST_WIDEN_I64
        } else if is_list_of(&value.expr_type, &integer) && is_list_of(target, &number) {
            LIST_WIDEN_I64_F64
        } else {
            return;
        };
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
        *value = TastExpression {
            kind: TastExpressionKind::FunctionCall {
                function: Box::new(TastExpression {
                    kind: TastExpressionKind::Variable {
                        symbol_id: SymbolId(0),
                        name: copy.to_string(),
                    },
                    expr_type: ConcreteType::Unknown,
                    location: location.clone(),
                }),
                arguments: vec![list],
                type_args: Vec::new(),
            },
            expr_type: target.clone(),
            location,
        };
    }

    /// A `list<integer>`, `list<boolean>`, `list<string>`, `list<number>` or
    /// `list<integer:64>` value stored where a `list<any>` is expected
    /// becomes a new list of boxed values (type-system.md §5: the elements
    /// are not stored alike, so they are converted one by one). The copy is
    /// a separate list; changing one does not change the other.
    pub(super) fn box_list_into_any_list(value: &mut TastExpression, target: &ConcreteType) {
        use crate::typechecker::tast::{
            LIST_TO_ANY_BOOLEAN, LIST_TO_ANY_INTEGER, LIST_TO_ANY_INTEGER64, LIST_TO_ANY_NUMBER,
            LIST_TO_ANY_STRING,
        };
        let is_list_of_any = matches!(target, ConcreteType::Array(e) if **e == ConcreteType::Any);
        if !is_list_of_any {
            return;
        }
        let ConcreteType::Array(element) = &value.expr_type else {
            return;
        };
        let function_name = match **element {
            ConcreteType::Integer => LIST_TO_ANY_INTEGER,
            ConcreteType::Boolean => LIST_TO_ANY_BOOLEAN,
            ConcreteType::String => LIST_TO_ANY_STRING,
            ConcreteType::Number => LIST_TO_ANY_NUMBER,
            ConcreteType::IntegerSized {
                bits: 64,
                unsigned: false,
            } => LIST_TO_ANY_INTEGER64,
            _ => return,
        };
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
        *value = TastExpression {
            kind: TastExpressionKind::FunctionCall {
                function: Box::new(TastExpression {
                    kind: TastExpressionKind::Variable {
                        symbol_id: SymbolId(0),
                        name: function_name.to_string(),
                    },
                    expr_type: ConcreteType::Unknown,
                    location: location.clone(),
                }),
                arguments: vec![list],
                type_args: Vec::new(),
            },
            expr_type: target.clone(),
            location,
        };
    }
}
