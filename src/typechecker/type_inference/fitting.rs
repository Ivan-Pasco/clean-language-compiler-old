//! Fitting a value into a sized integer or a 32-bit number: range checks,
//! literal fitting and the implicit-narrowing report.

use super::TypeInference;
use crate::error::CompilerError;
use crate::hir::HirType;
use crate::resolver::{SymbolId, SymbolKind};
use crate::typechecker::tast::{
    BinaryOperator, ConcreteType, TastExpression, TastExpressionKind, TastLiteral, UnaryOperator,
    INTEGER_FIT_PREFIX, NUMBER_FIT_32, OPTIONAL_BOX, STRING_TO_I64, STRING_TO_U32, STRING_TO_U64,
};

impl<'a> TypeInference<'a> {
    /// The pairs literals of a list literal stored where `pairs` elements
    /// are expected (`[{a: 1}, {b: 2}]` as `list<pairs<string, integer>>`):
    /// each is built as that pairs type rather than as an untyped `any`
    /// object, and the list takes the pairs element type (issue #150).
    pub(super) fn fit_pairs_literal_elements(
        &mut self,
        elements: &mut [TastExpression],
        element_type: &mut ConcreteType,
        pairs_target: &ConcreteType,
        literal_type: &mut ConcreteType,
    ) {
        if !matches!(pairs_target, ConcreteType::Pairs(..))
            || !elements
                .iter()
                .any(|e| matches!(e.kind, TastExpressionKind::ObjectLiteral { .. }))
        {
            return;
        }
        for item in elements.iter_mut() {
            if matches!(item.kind, TastExpressionKind::ObjectLiteral { .. }) {
                let location = item.location.clone();
                self.require_assignable(item, pairs_target, &location);
            }
        }
        if elements.iter().all(|e| e.expr_type == *pairs_target) {
            *element_type = pairs_target.clone();
            *literal_type = ConcreteType::Array(Box::new(pairs_target.clone()));
        }
    }

    /// The rows of a nested list literal stored where rows of `row_target`
    /// are expected: each row literal is fitted to it (`[[1, 2], [3, 4]]`
    /// as `list<list<number>>` holds number rows, `none` in a row of
    /// strings is rejected, type-system.md §8), and the literal takes the
    /// type of its rows.
    pub(super) fn fit_literal_rows(
        &mut self,
        elements: &mut [TastExpression],
        element_type: &mut ConcreteType,
        row_target: &ConcreteType,
        literal_type: &mut ConcreteType,
    ) {
        if !matches!(row_target, ConcreteType::Array(_))
            || elements.is_empty()
            || !elements
                .iter()
                .all(|e| matches!(e.kind, TastExpressionKind::ArrayLiteral { .. }))
        {
            return;
        }
        for row in elements.iter_mut() {
            let location = row.location.clone();
            self.require_assignable(row, row_target, &location);
        }
        if elements.iter().all(|row| row.expr_type == *row_target) {
            *element_type = row_target.clone();
            *literal_type = ConcreteType::Array(Box::new(row_target.clone()));
        }
    }

    /// The values an integer type holds, and for a sized target the suffix
    /// of its runtime check (`__integer_fit_<suffix>`). `integer:64` needs
    /// no check: it holds every integer value. `integer:64u` values above
    /// `i64::MAX` come only from `integer:64u` itself.
    pub(super) fn integer_range(hir_type: &HirType) -> Option<(&'static str, i128, i128)> {
        Some(match hir_type {
            // Plain `integer` is 64-bit (type-system.md §2, decision 2.9).
            HirType::Integer => ("integer", i64::MIN.into(), i64::MAX.into()),
            HirType::Integer32 => ("32", i32::MIN.into(), i32::MAX.into()),
            HirType::Integer8 => ("8", i8::MIN.into(), i8::MAX.into()),
            HirType::Integer8u => ("8u", 0, u8::MAX.into()),
            HirType::Integer16 => ("16", i16::MIN.into(), i16::MAX.into()),
            HirType::Integer16u => ("16u", 0, u16::MAX.into()),
            HirType::Integer32u => ("32u", 0, u32::MAX.into()),
            HirType::Integer64 => ("64", i64::MIN.into(), i64::MAX.into()),
            HirType::Integer64u => ("64u", 0, u64::MAX.into()),
            _ => return None,
        })
    }

    /// The range of a value of concrete type `ty`, when it is an integer.
    pub(super) fn concrete_integer_range(ty: &ConcreteType) -> Option<(i128, i128)> {
        match ty {
            ConcreteType::Integer => Some((i32::MIN.into(), i32::MAX.into())),
            ConcreteType::IntegerSized {
                bits: 32,
                unsigned: true,
            } => Some((0, u32::MAX.into())),
            ConcreteType::IntegerSized {
                unsigned: false, ..
            } => Some((i64::MIN.into(), i64::MAX.into())),
            ConcreteType::IntegerSized { unsigned: true, .. } => Some((0, u64::MAX.into())),
            _ => None,
        }
    }

    /// The Clean name of the integer type a check suffix stands for.
    pub(super) fn integer_type_name(suffix: &str) -> String {
        if suffix == "integer" {
            suffix.to_string()
        } else {
            format!("integer:{suffix}")
        }
    }

    /// An element stored by a list or pairs method (`add`, `push`,
    /// `insert`, `set`) into a collection whose declared element type is a
    /// sized integer must fit in it, as a plain store does
    /// (`fit_into_sized_integer`).
    pub(super) fn fit_element_arguments(
        &mut self,
        receiver: &TastExpression,
        method: &str,
        arguments: &mut [TastExpression],
    ) {
        let Some(declared) =
            Self::value_source_symbol(receiver).and_then(|id| self.declared_hir_type(id))
        else {
            return;
        };
        let (element, position) = match (&declared, method) {
            (HirType::List(element), "add" | "push") => (element, 0),
            (HirType::List(element), "insert" | "set") => (element, 1),
            (HirType::Pairs(_, value), "set") => (value, 1),
            _ => return,
        };
        let element = (**element).clone();
        if let Some(argument) = arguments.get_mut(position) {
            self.fit_into_sized_integer(argument, &element);
        }
    }

    /// The value of an integer constant (`300`, `-5`, an `integer:64u`
    /// literal above `i64::MAX`), including arithmetic on constants
    /// (`100 + 100`), so a constant expression that does not fit is a
    /// compile-time error like a literal (#214).
    pub(super) fn integer_constant(expression: &TastExpression) -> Option<i128> {
        match &expression.kind {
            TastExpressionKind::Literal {
                value: TastLiteral::Integer(n),
            } => Some(Self::literal_value(*n, &expression.expr_type)),
            TastExpressionKind::UnaryOperation {
                operator: UnaryOperator::Negate,
                operand,
            } => Self::integer_constant(operand).map(|n| -n),
            // Arithmetic on constants, worked out as the run time would;
            // a result outside the expression's own type is the overflow
            // `check_constant_overflow` reports.
            TastExpressionKind::BinaryOperation { .. } => Self::constant_integer_value(expression),
            _ => None,
        }
    }

    /// The value of an integer literal: an `integer:64u` literal carries its
    /// 64-bit pattern (`infer_literal`).
    pub(super) fn literal_value(bits: i64, ty: &ConcreteType) -> i128 {
        if matches!(
            ty,
            ConcreteType::IntegerSized {
                bits: 64,
                unsigned: true
            }
        ) {
            i128::from(bits as u64)
        } else {
            i128::from(bits)
        }
    }

    /// A value stored into a sized integer (`integer:8 small = count`, an
    /// argument, a return value, a field) must fit in it (type-system.md §6,
    /// developer decision for 0.33.184). 8–32-bit integers share the
    /// concrete type `integer`, so the declared HIR types decide: where the
    /// value can hold numbers the target cannot — an `integer`, a sum of
    /// `integer:8` values, an `any` stored into an `integer:8` — the value is
    /// wrapped in its runtime check `__integer_fit_<suffix>`
    /// ([`INTEGER_FIT_PREFIX`]), which raises "300 does not fit in
    /// integer:8". A constant that does not fit is a compile-time error.
    /// The check goes inside `onError` and the optional-primitive box, so
    /// the fallback catches it and the box holds the checked value.
    pub(super) fn fit_into_sized_integer(&mut self, value: &mut TastExpression, target: &HirType) {
        // The elements of a list literal and the values of a pairs literal
        // are stored into the declared element type.
        match (&mut value.kind, target) {
            (TastExpressionKind::ArrayLiteral { elements, .. }, HirType::List(element)) => {
                for item in elements.iter_mut() {
                    self.fit_into_sized_integer(item, element);
                }
                return;
            }
            (TastExpressionKind::ObjectLiteral { fields }, HirType::Pairs(_, value_type)) => {
                for field in fields.iter_mut() {
                    self.fit_into_sized_integer(&mut field.value, value_type);
                }
                return;
            }
            _ => {}
        }
        if let HirType::Optional(inner) = target {
            if let TastExpressionKind::FunctionCall {
                function,
                arguments,
                ..
            } = &mut value.kind
            {
                if matches!(&function.kind, TastExpressionKind::Variable { name, .. } if name == OPTIONAL_BOX)
                    && arguments.len() == 1
                {
                    self.fit_into_sized_integer(&mut arguments[0], inner);
                }
            }
            return;
        }
        if let TastExpressionKind::OnError {
            expression,
            fallback,
        } = &mut value.kind
        {
            let before = expression.expr_type.clone();
            self.fit_into_sized_integer(expression, target);
            self.fit_into_sized_integer(fallback, target);
            // A text conversion rewritten to the target's own parser now has
            // the target's type, and so does the `onError` around it.
            if expression.expr_type != before {
                value.expr_type = expression.expr_type.clone();
            }
            return;
        }
        if matches!(target, HirType::Number32) {
            self.fit_into_number32(value);
            return;
        }
        let Some((suffix, min, max)) = Self::integer_range(target) else {
            return;
        };
        // Text converted with `.toInteger()` straight into `integer:32u` or
        // `integer:64u` is read with the unsigned range.
        if let Some(converter) = match target {
            HirType::Integer32u => Some(STRING_TO_U32),
            HirType::Integer64u => Some(STRING_TO_U64),
            HirType::Integer64 => Some(STRING_TO_I64),
            _ => None,
        } {
            if let TastExpressionKind::MethodCall {
                receiver,
                method_name,
                arguments,
                ..
            } = &mut value.kind
            {
                if method_name == "toInteger"
                    && arguments.is_empty()
                    && receiver.expr_type == ConcreteType::String
                {
                    let text = std::mem::replace(
                        receiver.as_mut(),
                        TastExpression {
                            kind: TastExpressionKind::Literal {
                                value: TastLiteral::Null,
                            },
                            expr_type: ConcreteType::Null,
                            location: value.location.clone(),
                        },
                    );
                    value.kind = TastExpressionKind::FunctionCall {
                        function: Box::new(TastExpression {
                            kind: TastExpressionKind::Variable {
                                symbol_id: SymbolId(0),
                                name: converter.to_string(),
                            },
                            expr_type: ConcreteType::Unknown,
                            location: value.location.clone(),
                        }),
                        arguments: vec![text],
                        type_args: Vec::new(),
                    };
                    value.expr_type = self.hir_type_to_concrete(target);
                    return;
                }
            }
        }
        let declared_source = Self::value_source_symbol(value)
            .and_then(|id| self.declared_hir_type(id))
            .and_then(|declared| Self::integer_range(&declared))
            .map(|(_, low, high)| (low, high));
        let source = match declared_source {
            Some(range) => Some(range),
            // An `any` converted to a plain `integer` is checked by the
            // conversion itself (`emit_any_unbox`).
            // (`integer:64` holds every value an `any` converts to.)
            None if value.expr_type == ConcreteType::Any => {
                if matches!(target, HirType::Integer | HirType::Integer64) {
                    return;
                }
                None
            }
            None => match Self::concrete_integer_range(&value.expr_type) {
                Some(range) => Some(range),
                None => return,
            },
        };
        if let Some((low, high)) = source {
            if low >= min && high <= max {
                return;
            }
        }
        // A 64-bit unsigned value is checked by the `_u` variant, which
        // reads the top bit as part of the value.
        let unsigned_source = matches!(
            value.expr_type,
            ConcreteType::IntegerSized {
                bits: 64,
                unsigned: true
            }
        );
        let check = if unsigned_source {
            format!("{INTEGER_FIT_PREFIX}{suffix}_u")
        } else {
            format!("{INTEGER_FIT_PREFIX}{suffix}")
        };
        if let Some(n) = Self::integer_constant(value) {
            if n < min || n > max {
                let name = Self::integer_type_name(suffix);
                let error = CompilerError::type_error(
                    format!("{n} does not fit in {name} ({min} to {max})"),
                    Some(format!("Use a value from {min} to {max}, or a wider type")),
                    Some(value.location.clone()),
                );
                // A field's starting value is also the automatic
                // constructor's default: one report for the one constant.
                let same = |e: &CompilerError| {
                    e.to_string() == error.to_string()
                        && e.location().map(|l| (&l.file, l.line, l.column))
                            == error.location().map(|l| (&l.file, l.line, l.column))
                };
                if !self.errors.iter().any(same) {
                    self.errors.push(error);
                }
            }
            return;
        }
        // TYP-05: a value that may not fit is narrowed explicitly,
        // `big.toInteger()`; the declared type picks the size. An `any` is
        // converted by its own rules.
        if value.expr_type != ConcreteType::Any
            && !Self::is_explicit_conversion(value, "toInteger")
            && !Self::is_runtime_handle(value)
            && !self.fits_without_conversion(value, min, max)
            && self.report_implicit_narrowing(value, &Self::integer_type_name(suffix), "toInteger")
        {
            return;
        }
        let location = value.location.clone();
        let expr_type = self.hir_type_to_concrete(target);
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
                        name: check,
                    },
                    expr_type: ConcreteType::Unknown,
                    location: location.clone(),
                }),
                arguments: vec![inner],
                type_args: Vec::new(),
            },
            expr_type,
            location,
        };
    }

    /// `value.toInteger()` / `value.toNumber()`: an explicit conversion, whose
    /// result the declared type narrows (decision TYP-05).
    pub(super) fn is_explicit_conversion(value: &TastExpression, method: &str) -> bool {
        matches!(
            &value.kind,
            TastExpressionKind::MethodCall { method_name, arguments, .. }
                if method_name == method && arguments.is_empty()
        )
    }

    /// A handle from a built-in the compiler's own generated code calls
    /// (an arena or transient-memory mark): stored into the 32-bit variables that code declares. The
    /// runtime check stays; it is not a narrowing the user wrote.
    pub(super) fn is_runtime_handle(value: &TastExpression) -> bool {
        let TastExpressionKind::FunctionCall { function, .. } = &value.kind else {
            return false;
        };
        let TastExpressionKind::Variable { name, .. } = &function.kind else {
            return false;
        };
        name.starts_with("__")
            || matches!(
                name.as_str(),
                "_arena_scope_push"
                    | "scope_push"
                    | "scope_pop_keeping"
                    | "transient_scope_enter"
                    | "carryover_pool_new"
            )
    }

    /// The declared type of the variable, field, function or method a value
    /// comes from (`small`, `box.size`, `count()`).
    pub(super) fn declared_source_type(&self, value: &TastExpression) -> Option<HirType> {
        if let Some(symbol) = Self::value_source_symbol(value) {
            return self.declared_hir_type(symbol);
        }
        let symbol = match &value.kind {
            TastExpressionKind::FunctionCall { function, .. } => match &function.kind {
                TastExpressionKind::Variable { symbol_id, .. } => *symbol_id,
                _ => return None,
            },
            TastExpressionKind::MethodCall { method_symbol, .. }
            | TastExpressionKind::StaticMethodCall { method_symbol, .. } => *method_symbol,
            _ => return None,
        };
        // A call of a generic function goes to an instance; its declared
        // types are the generic function's.
        let symbol = self
            .instance_generic
            .get(&symbol)
            .copied()
            .unwrap_or(symbol);
        if symbol.0 == 0 {
            return None;
        }
        match &self.symbol_table.get_symbol(symbol)?.kind {
            // A generic function returning its type parameter (`T
            // identity(T v)`) returns the declared type of the arguments
            // given for `T`, when they all have the same one: an
            // `integer:8` in gives an `integer:8` back (#207).
            SymbolKind::Function {
                parameters,
                return_type: Some(HirType::Named { name, .. }),
            } if crate::hir::is_type_parameter_name(name) => {
                let TastExpressionKind::FunctionCall { arguments, .. } = &value.kind else {
                    return None;
                };
                let mut bound: Option<HirType> = None;
                for (parameter, argument) in parameters.iter().zip(arguments) {
                    if matches!(parameter, HirType::Named { name: p, .. } if p == name) {
                        let declared = self.declared_source_type(argument)?;
                        match &bound {
                            Some(existing) if *existing != declared => return None,
                            _ => bound = Some(declared),
                        }
                    }
                }
                bound
            }
            SymbolKind::Function { return_type, .. } => return_type.clone(),
            SymbolKind::Method { return_type, .. } => Some(return_type.clone()),
            _ => None,
        }
    }

    /// Whether every value `value` can have lies in `min..=max` without a
    /// conversion: a constant that fits, a variable, field or call whose
    /// declared type fits, or arithmetic on such values (`a + b` of two
    /// `integer:8` stored into an `integer:8`; the runtime check catches
    /// an overflow).
    pub(super) fn fits_without_conversion(
        &self,
        value: &TastExpression,
        min: i128,
        max: i128,
    ) -> bool {
        if let Some(n) = Self::integer_constant(value) {
            return n >= min && n <= max;
        }
        if let Some((_, low, high)) = self
            .declared_source_type(value)
            .as_ref()
            .and_then(Self::integer_range)
        {
            return low >= min && high <= max;
        }
        match &value.kind {
            TastExpressionKind::BinaryOperation {
                operator:
                    BinaryOperator::Add
                    | BinaryOperator::Subtract
                    | BinaryOperator::Multiply
                    | BinaryOperator::Divide
                    | BinaryOperator::Modulo
                    | BinaryOperator::Power,
                left,
                right,
            } => {
                self.fits_without_conversion(left, min, max)
                    && self.fits_without_conversion(right, min, max)
            }
            TastExpressionKind::UnaryOperation {
                operator: UnaryOperator::Negate,
                operand,
            } => self.fits_without_conversion(operand, min, max),
            _ => Self::concrete_integer_range(&value.expr_type)
                .is_some_and(|(low, high)| low >= min && high <= max),
        }
    }

    /// Whether a value stored into a `number:32` needs no conversion: a
    /// literal, an integer (integers convert to numbers on their own), a
    /// `number:32` variable, field or call, or arithmetic on such values.
    pub(super) fn fits_number32_without_conversion(&self, value: &TastExpression) -> bool {
        if Self::concrete_integer_range(&value.expr_type).is_some() {
            return true;
        }
        if let Some(declared) = self.declared_source_type(value) {
            return matches!(declared, HirType::Number32)
                || Self::integer_range(&declared).is_some();
        }
        match &value.kind {
            TastExpressionKind::Literal { .. } => true,
            TastExpressionKind::BinaryOperation {
                operator:
                    BinaryOperator::Add
                    | BinaryOperator::Subtract
                    | BinaryOperator::Multiply
                    | BinaryOperator::Divide
                    | BinaryOperator::Modulo
                    | BinaryOperator::Power,
                left,
                right,
            } => {
                self.fits_number32_without_conversion(left)
                    && self.fits_number32_without_conversion(right)
            }
            TastExpressionKind::UnaryOperation {
                operator: UnaryOperator::Negate,
                operand,
            } => self.fits_number32_without_conversion(operand),
            _ => false,
        }
    }

    /// A value stored into a `number:32` (decision TYP-05): a 64-bit
    /// `number` is narrowed explicitly, `value.toNumber()`; every stored
    /// number is rounded to 32-bit precision (`NUMBER_FIT_32`).
    pub(super) fn fit_into_number32(&mut self, value: &mut TastExpression) {
        if matches!(&value.kind, TastExpressionKind::FunctionCall { function, .. }
            if matches!(&function.kind, TastExpressionKind::Variable { name, .. } if name == NUMBER_FIT_32))
        {
            return;
        }
        if matches!(value.expr_type, ConcreteType::Any | ConcreteType::Unknown) {
            return;
        }
        if !Self::is_explicit_conversion(value, "toNumber")
            && !self.fits_number32_without_conversion(value)
            && self.report_implicit_narrowing(value, "number:32", "toNumber")
        {
            return;
        }
        if !matches!(
            value.expr_type,
            ConcreteType::Number | ConcreteType::NumberSized { .. }
        ) {
            // An integer stored as a number is converted where it is
            // stored; only a number is rounded.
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
                        name: NUMBER_FIT_32.to_string(),
                    },
                    expr_type: ConcreteType::Unknown,
                    location: location.clone(),
                }),
                arguments: vec![inner],
                type_args: Vec::new(),
            },
            expr_type: ConcreteType::Number,
            location,
        };
    }

    /// The type a value is read as, for messages: its declared type when
    /// it has one (`integer:16`), else its inferred type.
    pub(super) fn stored_type_name(&self, value: &TastExpression) -> String {
        match self.declared_source_type(value) {
            Some(declared) => match Self::integer_range(&declared) {
                Some((suffix, _, _)) => Self::integer_type_name(suffix),
                None => match declared {
                    HirType::Number32 => "number:32".to_string(),
                    HirType::Number64 => "number:64".to_string(),
                    _ => value.expr_type.source_name(Some(self.symbol_table)),
                },
            },
            None => value.expr_type.source_name(Some(self.symbol_table)),
        }
    }

    /// The word `cln migrate` finds a value by (its location is often the
    /// statement's).
    pub(super) fn value_anchor(
        value: &TastExpression,
    ) -> Option<crate::migrate::collector::Anchor> {
        use crate::migrate::collector::Anchor;
        Some(match &value.kind {
            TastExpressionKind::Variable { name, .. } => Anchor::Name(name.clone()),
            TastExpressionKind::FunctionCall { function, .. } => match &function.kind {
                TastExpressionKind::Variable { name, .. } => {
                    Anchor::Call(name.rsplit('.').next().unwrap_or(name).to_string())
                }
                _ => return None,
            },
            TastExpressionKind::MethodCall { method_name, .. } => {
                Anchor::Member(method_name.clone())
            }
            TastExpressionKind::StaticMethodCall { method_name, .. } => {
                Anchor::Member(method_name.clone())
            }
            TastExpressionKind::PropertyAccess { property_name, .. } => {
                Anchor::Member(property_name.clone())
            }
            _ => return None,
        })
    }

    /// An implicit narrowing (decision TYP-05): SEM001 naming the explicit
    /// form, or under `cln migrate` a site that appends the conversion.
    /// Returns whether an error was reported (the caller stops there).
    pub(super) fn report_implicit_narrowing(
        &mut self,
        value: &TastExpression,
        target: &str,
        method: &str,
    ) -> bool {
        if crate::migrate::collector::active() {
            crate::migrate::collector::record(
                "narrowing",
                // A point inside the value, or on the statement's name
                // (`convert_edits` finds the value from there).
                value.location.clone(),
                crate::migrate::collector::SiteKind::Convert {
                    method: method.to_string(),
                    anchor: Self::value_anchor(value),
                },
            );
            return false;
        }
        if !crate::migrate::rules::enforced("narrowing") {
            return false;
        }
        let from = self.stored_type_name(value);
        let shown = match &value.kind {
            TastExpressionKind::Variable { name, .. } => name.clone(),
            _ => "value".to_string(),
        };
        self.errors.push(CompilerError::type_error(
            format!(
                "Narrowing assignment: `{from}` is not narrowed to `{target}` on its own: write \
                 `{shown}.{method}()`"
            ),
            Some(format!(
                "The declared type picks the size: `{target} x = {shown}.{method}()`. A value \
                 that does not fit is a failure `onError` handles"
            )),
            Some(self.located(&value.location)),
        ));
        true
    }
}
