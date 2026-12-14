//! Types: from HIR types to concrete types, declared types of symbols,
//! field types and subclass checks.

use super::TypeInference;
use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::hir::{HirBinaryOp, HirType};
use crate::resolver::{SymbolId, SymbolKind};
use crate::typechecker::tast::{
    AssignRole, BinaryOperator, ConcreteType, TastBlock, TastExpression, TastExpressionKind,
    TastLiteral, TastStatement, TypeConstraint,
};

impl<'a> TypeInference<'a> {
    /// The type and symbol of field `field_name` on a value of `object_type`.
    ///
    /// A class field is declared by the class or one of its ancestors
    /// (SEM002 when it is not); an `any` value accepts every field name (its
    /// fields are read at runtime). Lists and strings have no fields: their
    /// length is the `length()` method.
    pub(super) fn infer_field_type_and_symbol(
        &self,
        object_type: &ConcreteType,
        field_name: &str,
        location: &SourceLocation,
    ) -> Result<(ConcreteType, SymbolId), CompilerError> {
        match object_type {
            ConcreteType::Class { symbol_id, .. } => {
                let class_name = self
                    .symbol_table
                    .get_symbol(*symbol_id)
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| format!("#{}", symbol_id.0));
                if let Some((field_id, field_type)) =
                    self.symbol_table.lookup_class_field(*symbol_id, field_name)
                {
                    return Ok((self.hir_type_to_concrete(field_type), field_id));
                }
                Err(CompilerError::semantic_error(
                    format!("Field '{}' not found in class '{}'", field_name, class_name),
                    Some(format!(
                        "Declare `{}` in `{}` or one of its parent classes",
                        field_name, class_name
                    )),
                    Some(location.clone()),
                ))
            }

            ConcreteType::Any => Ok((ConcreteType::Any, SymbolId(0))),

            ConcreteType::Array(_) | ConcreteType::String if field_name == "length" => {
                Err(CompilerError::semantic_error_with_code(
                    format!("A {} has no field 'length'", object_type),
                    Some("Use the method: `length()`".to_string()),
                    Some(location.clone()),
                    "SEM004",
                ))
            }

            // Unresolved types were reported where they arose.
            ConcreteType::Unknown => Ok((ConcreteType::Unknown, SymbolId(0))),

            // A `T?` may be none: its fields are reached through a `T`.
            ConcreteType::Optional(inner) => {
                let name = inner.source_name(Some(self.symbol_table));
                Err(CompilerError::type_error(
                    format!(
                        "A value of type {}? may be none, so its field '{}' needs it unwrapped",
                        name, field_name
                    ),
                    Some(format!(
                        "Read it as `value!.{}`; to change it, unwrap first: `{} plain = value!`",
                        field_name, name
                    )),
                    Some(location.clone()),
                ))
            }

            _ => Err(CompilerError::semantic_error_with_code(
                format!(
                    "A value of type {} has no field '{}'",
                    object_type, field_name
                ),
                Some(
                    "Fields belong to class instances; `any` values (decoded JSON) accept any field name"
                        .to_string(),
                ),
                Some(location.clone()),
                "SEM004",
            )),
        }
    }

    /// The declared type of a variable, parameter, state variable or field.
    pub(super) fn declared_hir_type(&self, symbol_id: SymbolId) -> Option<HirType> {
        match &self.symbol_table.get_symbol(symbol_id)?.kind {
            SymbolKind::Variable { var_type, .. } | SymbolKind::StateVariable { var_type, .. } => {
                Some(var_type.clone())
            }
            SymbolKind::Parameter { param_type } => Some(param_type.clone()),
            SymbolKind::Field { field_type, .. } => Some(field_type.clone()),
            _ => None,
        }
    }

    /// The variable or field a value is read from, if it is one.
    pub(super) fn value_source_symbol(value: &TastExpression) -> Option<SymbolId> {
        match &value.kind {
            TastExpressionKind::Variable { symbol_id, .. } => Some(*symbol_id),
            TastExpressionKind::PropertyAccess {
                property_symbol, ..
            } => Some(*property_symbol),
            _ => None,
        }
    }

    /// Convert HIR type to concrete type
    pub(super) fn hir_type_to_concrete(&self, hir_type: &HirType) -> ConcreteType {
        match hir_type {
            // Plain `integer` is 64-bit (decision 2.9); `integer:64` is the
            // same type.
            HirType::Integer => ConcreteType::INTEGER,
            HirType::Number => ConcreteType::Number,
            HirType::String => ConcreteType::String,
            HirType::Bytes => ConcreteType::Bytes,
            HirType::Boolean => ConcreteType::Boolean,
            HirType::Void => ConcreteType::Null,
            HirType::Handler => ConcreteType::Handler,
            // 8/16/32-bit integers collapse to `Integer` (i32 in WASM) — no precision loss.
            // 64-bit integers preserve their precision modifier so the MIR builder can route
            // literals to `MirConstant::Integer64` and codegen can emit i64 ops; otherwise
            // `integer:64 x = 9223372036854775807` silently truncates to -1.
            HirType::Integer8 => ConcreteType::Integer,
            HirType::Integer8u => ConcreteType::Integer,
            HirType::Integer16 => ConcreteType::Integer,
            HirType::Integer16u => ConcreteType::Integer,
            HirType::Integer32 => ConcreteType::Integer,
            // `integer:32u` holds values above the signed 32-bit maximum, so
            // it keeps its unsigned type (MIR `U32`: unsigned division,
            // comparison, conversion and printing).
            HirType::Integer32u => ConcreteType::IntegerSized {
                bits: 32,
                unsigned: true,
            },
            HirType::Integer64 => ConcreteType::IntegerSized {
                bits: 64,
                unsigned: false,
            },
            HirType::Integer64u => ConcreteType::IntegerSized {
                bits: 64,
                unsigned: true,
            },
            HirType::Number32 => ConcreteType::Number,
            HirType::Number64 => ConcreteType::Number,
            HirType::Optional(inner) => {
                ConcreteType::Optional(Box::new(self.hir_type_to_concrete(inner)))
            }
            HirType::List(element_type) => {
                ConcreteType::Array(Box::new(self.hir_type_to_concrete(element_type)))
            }
            HirType::Matrix(element_type) => {
                // Matrix is a first-class type
                ConcreteType::Matrix(Box::new(self.hir_type_to_concrete(element_type)))
            }
            HirType::Named { name, location: _ } => {
                // Look up the named type in the symbol table
                if let Some(symbol_id) = self.symbol_table.lookup_symbol(name) {
                    if let Some(symbol) = self.symbol_table.get_symbol(symbol_id) {
                        match &symbol.kind {
                            SymbolKind::Class { .. } => {
                                // Classes have no type parameters (a generic
                                // placeholder is written `any`), so a class type
                                // carries no type arguments.
                                ConcreteType::Class {
                                    symbol_id,
                                    type_args: Vec::new(),
                                }
                            }
                            SymbolKind::Capability { .. } => {
                                // A `can` capability used as a type — parameters, return
                                // types, and variable declarations may all name a capability.
                                // Reuses the existing `Interface` variant (semantically
                                // identical: nominal contract of methods) so MIR/codegen
                                // treat capability values as object pointers uniformly.
                                // See Clean Language Specification §Capabilities and
                                // grammar.ebnf §6.4a.
                                ConcreteType::Interface {
                                    symbol_id,
                                    type_args: Vec::new(),
                                }
                            }
                            _ => {
                                // A name that is not a type (a function or a
                                // variable) has no type; the resolver reports it.
                                ConcreteType::Unknown
                            }
                        }
                    } else {
                        ConcreteType::Unknown
                    }
                } else {
                    // A type parameter (FUN-03): the type it stands for in
                    // the instance being checked, else an opaque type.
                    if crate::hir::is_type_parameter_name(name) {
                        return self
                            .type_param_bindings
                            .get(name)
                            .cloned()
                            .unwrap_or_else(|| ConcreteType::Generic {
                                name: name.clone(),
                                bounds: Vec::new(),
                            });
                    }
                    // Check for 'any' type - dynamically typed boxed values
                    if name == "any" {
                        // 'any' is the dynamic type in Clean Language
                        // It represents a value of any type with runtime type tag
                        // Memory layout: [tag:i32][value1:i32][value2:i32] = 12 bytes
                        return ConcreteType::Any;
                    }

                    // If not found in symbol table, could be a built-in type
                    match name.as_str() {
                        "integer" => ConcreteType::Integer,
                        "number" => ConcreteType::Number,
                        "string" => ConcreteType::String,
                        "bytes" => ConcreteType::Bytes,
                        "boolean" => ConcreteType::Boolean,
                        "void" => ConcreteType::Undefined,
                        _ => {
                            // Unknown type - return Unknown
                            // Diagnostics should be emitted by callers in specific contexts
                            ConcreteType::Unknown
                        }
                    }
                }
            }
            HirType::Pairs(key_type, value_type) => {
                // Pairs are represented as a container with key and value types
                ConcreteType::Pairs(
                    Box::new(self.hir_type_to_concrete(key_type)),
                    Box::new(self.hir_type_to_concrete(value_type)),
                )
            }
            HirType::Inferred { .. } => {
                // The symbol's type is set where its value is bound (a loop
                // variable takes the list's element type, a `later` binding
                // its expression's type); the placeholder itself has none.
                ConcreteType::Unknown
            }
            HirType::Any => {
                // Any type - dynamically typed boxed value with runtime type tag
                ConcreteType::Any
            }
        }
    }

    /// Convert HIR binary operator to TAST binary operator
    pub(super) fn convert_binary_operator(&self, operator: &HirBinaryOp) -> BinaryOperator {
        match operator {
            HirBinaryOp::Add => BinaryOperator::Add,
            HirBinaryOp::Subtract => BinaryOperator::Subtract,
            HirBinaryOp::Multiply => BinaryOperator::Multiply,
            HirBinaryOp::Divide => BinaryOperator::Divide,
            HirBinaryOp::Modulo => BinaryOperator::Modulo,
            HirBinaryOp::Power => BinaryOperator::Power,
            HirBinaryOp::Equal => BinaryOperator::Equal,
            HirBinaryOp::NotEqual => BinaryOperator::NotEqual,
            HirBinaryOp::Less => BinaryOperator::LessThan,
            HirBinaryOp::LessEqual => BinaryOperator::LessThanOrEqual,
            HirBinaryOp::Greater => BinaryOperator::GreaterThan,
            HirBinaryOp::GreaterEqual => BinaryOperator::GreaterThanOrEqual,
            HirBinaryOp::Is => BinaryOperator::Is,
            HirBinaryOp::And => BinaryOperator::And,
            HirBinaryOp::Or => BinaryOperator::Or,
            // BOOK: null-coalescing - Map NullCoalesce operator
            HirBinaryOp::NullCoalesce => BinaryOperator::NullCoalesce,
            HirBinaryOp::StringConcat => BinaryOperator::Concatenate,
        }
    }

    /// Add a constraint to be solved
    pub(super) fn add_constraint(&mut self, constraint: TypeConstraint) {
        self.constraints.push(constraint);
    }

    /// Check whether `child_id` is the same as or a subclass (transitively) of `parent_id`.
    pub(super) fn class_is_subclass_of(&self, child_id: SymbolId, parent_id: SymbolId) -> bool {
        if child_id == parent_id {
            return true;
        }
        let mut current = child_id;
        let mut visited = std::collections::HashSet::new();
        loop {
            if !visited.insert(current) {
                break;
            }
            if let Some(sym) = self.symbol_table.get_symbol(current) {
                if let crate::resolver::symbol_table::SymbolKind::Class {
                    parent: Some(p), ..
                } = &sym.kind
                {
                    if *p == parent_id {
                        return true;
                    }
                    current = *p;
                    continue;
                }
            }
            break;
        }
        false
    }

    /// The nearest class that every one of `classes` is (or inherits from):
    /// the first ancestor of the first class that the others descend from.
    pub(super) fn nearest_common_class(&self, classes: &[SymbolId]) -> Option<SymbolId> {
        let (first, rest) = classes.split_first()?;
        let mut candidate = Some(*first);
        let mut visited = std::collections::HashSet::new();
        while let Some(id) = candidate {
            if !visited.insert(id) {
                break;
            }
            if rest.iter().all(|c| self.class_is_subclass_of(*c, id)) {
                return Some(id);
            }
            candidate = match self.symbol_table.get_symbol(id).map(|s| &s.kind) {
                Some(SymbolKind::Class { parent, .. }) => *parent,
                _ => None,
            };
        }
        None
    }

    /// Give a value the type of the slot it is stored into where the value's
    /// own type is only a stand-in for it:
    ///
    /// - `value onError fallback` with an `any` value converts the value to
    ///   the slot's type inside the protected region, so a failed conversion
    ///   gives the fallback (14-error-handling.md);
    /// - a list literal of subclasses of the slot's element class is a list
    ///   of that class (type-system.md §Assignability), and one of classes
    ///   conforming to the slot's element capability a list of that
    ///   capability.
    pub(super) fn fit_to_expected_type(
        &mut self,
        value: &mut TastExpression,
        target: &ConcreteType,
    ) {
        match (&mut value.kind, target) {
            (TastExpressionKind::OnError { expression, .. }, _)
                if matches!(expression.expr_type, ConcreteType::Any)
                    && matches!(
                        target,
                        ConcreteType::Integer
                            | ConcreteType::Number
                            | ConcreteType::IntegerSized { bits: 64, .. }
                            | ConcreteType::String
                            | ConcreteType::Boolean
                    ) =>
            {
                value.expr_type = target.clone();
            }
            (
                TastExpressionKind::ArrayLiteral {
                    elements,
                    element_type,
                },
                ConcreteType::Array(target_element),
            ) if !elements.is_empty() => match **target_element {
                ConcreteType::Class {
                    symbol_id: parent, ..
                } => {
                    let all_subclasses = elements.iter().all(|e| {
                        matches!(e.expr_type, ConcreteType::Class { symbol_id, .. }
                            if self.class_is_subclass_of(symbol_id, parent))
                    });
                    if all_subclasses {
                        *element_type = (**target_element).clone();
                        value.expr_type = target.clone();
                    }
                }
                // A list of a capability: every class instance must conform
                // to it, checked as for a capability-typed parameter (SEM011).
                ConcreteType::Interface { .. }
                    if elements
                        .iter()
                        .all(|e| matches!(e.expr_type, ConcreteType::Class { .. })) =>
                {
                    for element in elements.iter() {
                        self.add_constraint(TypeConstraint::Subtype {
                            subtype: element.expr_type.clone(),
                            supertype: (**target_element).clone(),
                            location: element.location.clone(),
                            role: AssignRole::Other,
                        });
                    }
                    *element_type = (**target_element).clone();
                    value.expr_type = target.clone();
                }
                // `list<any>`: every element is boxed as an `any`.
                ConcreteType::Any
                    if !elements
                        .iter()
                        .any(|e| matches!(e.kind, TastExpressionKind::ArrayLiteral { .. })) =>
                {
                    *element_type = ConcreteType::Any;
                    value.expr_type = target.clone();
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Find a common type between two types for control flow branches
    pub(super) fn find_common_type(
        &self,
        left: &ConcreteType,
        right: &ConcreteType,
    ) -> ConcreteType {
        if left == right {
            left.clone()
        } else {
            match (left, right) {
                // `integer` meets a sized integer: concrete sized integers
                // are `integer:64`, `integer:32u` and `integer:64u` (the
                // narrower ones collapse to `integer`), all of which hold
                // values `integer` cannot. The sized type is the common
                // type, so the wider arm is not wrapped to 32 bits.
                (ConcreteType::Integer, sized @ ConcreteType::IntegerSized { .. })
                | (sized @ ConcreteType::IntegerSized { .. }, ConcreteType::Integer) => {
                    sized.clone()
                }

                // If one type is assignable to the other, use the more general type
                (l, r) if l.is_assignable_to(r) => r.clone(),
                (l, r) if r.is_assignable_to(l) => l.clone(),

                // Both numeric types -> Number (more general)
                (ConcreteType::Integer, ConcreteType::Number)
                | (ConcreteType::Number, ConcreteType::Integer) => ConcreteType::Number,

                // Array types with compatible elements
                (ConcreteType::Array(left_elem), ConcreteType::Array(right_elem)) => {
                    let common_elem = self.find_common_type(left_elem, right_elem);
                    ConcreteType::Array(Box::new(common_elem))
                }

                // Otherwise, fall back to Unknown for error recovery
                _ => ConcreteType::Unknown,
            }
        }
    }

    /// Returns true if the block contains any `return none` path (a return statement
    /// where the value's type is ConcreteType::Null coming from a `none` literal).
    /// Recurses into if/else branches and try/catch blocks.
    pub(super) fn block_has_none_return(block: &TastBlock) -> bool {
        for stmt in &block.statements {
            match stmt {
                TastStatement::Return {
                    value, return_type, ..
                } => {
                    // A return is a "none return" when the value is a Null literal
                    // (i.e., the source was `return none`) OR return_type is Null and value is None.
                    let is_none_return = match value {
                        Some(expr) => matches!(
                            expr.kind,
                            TastExpressionKind::Literal {
                                value: TastLiteral::Null
                            }
                        ),
                        None => false,
                    };
                    // Also accept explicit return_type == Null with a literal null value
                    let is_null_typed_return = *return_type == ConcreteType::Null
                        && value
                            .as_ref()
                            .map(|e| {
                                matches!(
                                    e.kind,
                                    TastExpressionKind::Literal {
                                        value: TastLiteral::Null
                                    }
                                )
                            })
                            .unwrap_or(false);

                    if is_none_return || is_null_typed_return {
                        return true;
                    }
                }
                TastStatement::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    if Self::block_has_none_return(then_block) {
                        return true;
                    }
                    if let Some(else_b) = else_block {
                        if Self::block_has_none_return(else_b) {
                            return true;
                        }
                    }
                }
                TastStatement::While { body, .. } | TastStatement::For { body, .. }
                    if Self::block_has_none_return(body) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    /// Returns true if the block contains any non-none return (i.e., a return whose
    /// value is NOT a Null literal).
    pub(super) fn block_has_non_none_return(block: &TastBlock) -> bool {
        for stmt in &block.statements {
            match stmt {
                TastStatement::Return { value, .. } => {
                    let is_none_return = match value {
                        Some(expr) => matches!(
                            expr.kind,
                            TastExpressionKind::Literal {
                                value: TastLiteral::Null
                            }
                        ),
                        None => false,
                    };
                    if !is_none_return {
                        return true;
                    }
                }
                TastStatement::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    if Self::block_has_non_none_return(then_block) {
                        return true;
                    }
                    if let Some(else_b) = else_block {
                        if Self::block_has_non_none_return(else_b) {
                            return true;
                        }
                    }
                }
                TastStatement::While { body, .. } | TastStatement::For { body, .. }
                    if Self::block_has_non_none_return(body) =>
                {
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    /// FUNC004: a function body returns a value on every path. A body whose
    /// last statement is an expression returns that expression's value
    /// (automatic return, 10-functions.md), as the MIR builder lowers it.
    pub(super) fn body_always_returns(body: &TastBlock) -> bool {
        Self::never_falls_through(&body.statements)
            || matches!(
                body.statements.last(),
                Some(TastStatement::Expression { expression, .. })
                    if !Self::is_runtime_call(expression, "__err_region_end")
            )
    }

    /// Whether running `statements` can never reach the end of the block:
    /// every path returns, raises an error (`error(...)` is a call to
    /// `__err_raise`, which traps or unwinds to an `onError` handler), or
    /// stays in a loop no `break` leaves.
    ///
    /// The HIR builder lowers an `onError` handler to a region —
    /// `__err_region_begin()`, the protected statements, `__err_region_end()`
    /// — followed by `if __err_take(): <handler>`. An error raised in the
    /// protected statements continues in the handler, so the region ends the
    /// block when both the protected statements and the handler do.
    pub(super) fn never_falls_through(statements: &[TastStatement]) -> bool {
        let mut index = 0;
        while index < statements.len() {
            if Self::is_runtime_call_statement(&statements[index], "__err_region_begin") {
                if let Some(end) = Self::error_region_end(statements, index) {
                    let handler = statements.get(end + 1).and_then(Self::error_handler_body);
                    if let Some(handler) = handler {
                        if Self::never_falls_through(&statements[index + 1..end])
                            && Self::never_falls_through(&handler.statements)
                        {
                            return true;
                        }
                        index = end + 2;
                        continue;
                    }
                }
            }
            if Self::statement_never_falls_through(&statements[index]) {
                return true;
            }
            index += 1;
        }
        false
    }

    pub(super) fn statement_never_falls_through(statement: &TastStatement) -> bool {
        match statement {
            TastStatement::Return { .. } => true,
            TastStatement::Expression { expression, .. } => {
                Self::is_runtime_call(expression, "__err_raise")
            }
            TastStatement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                let then_ends = Self::never_falls_through(&then_block.statements);
                match else_block {
                    Some(else_block) => {
                        then_ends && Self::never_falls_through(&else_block.statements)
                    }
                    // `if true` (plugin-expanded `html:` blocks) always runs
                    // its body.
                    None => then_ends && Self::is_literal_true(condition),
                }
            }
            TastStatement::While {
                condition, body, ..
            } => Self::is_literal_true(condition) && !Self::breaks_out(&body.statements),
            _ => false,
        }
    }

    /// Whether a `break` in `statements` leaves the loop whose body they are
    /// (a `break` inside a nested loop leaves only that loop).
    pub(super) fn breaks_out(statements: &[TastStatement]) -> bool {
        statements.iter().any(|statement| match statement {
            TastStatement::Break { .. } => true,
            TastStatement::If {
                then_block,
                else_block,
                ..
            } => {
                Self::breaks_out(&then_block.statements)
                    || else_block
                        .as_ref()
                        .is_some_and(|b| Self::breaks_out(&b.statements))
            }
            _ => false,
        })
    }

    pub(super) fn is_literal_true(expression: &TastExpression) -> bool {
        matches!(
            expression.kind,
            TastExpressionKind::Literal {
                value: TastLiteral::Boolean(true)
            }
        )
    }

    /// A call to the compiler's runtime function `name` (`__err_raise`,
    /// `__err_region_begin`, ...).
    pub(super) fn is_runtime_call(expression: &TastExpression, name: &str) -> bool {
        matches!(
            &expression.kind,
            TastExpressionKind::FunctionCall { function, .. }
                if matches!(&function.kind, TastExpressionKind::Variable { name: n, .. } if n == name)
        )
    }

    pub(super) fn is_runtime_call_statement(statement: &TastStatement, name: &str) -> bool {
        matches!(statement, TastStatement::Expression { expression, .. } if Self::is_runtime_call(expression, name))
    }

    /// Index of the `__err_region_end()` closing the region opened at
    /// `begin` (regions nest).
    pub(super) fn error_region_end(statements: &[TastStatement], begin: usize) -> Option<usize> {
        let mut depth = 0usize;
        for (offset, statement) in statements[begin + 1..].iter().enumerate() {
            if Self::is_runtime_call_statement(statement, "__err_region_begin") {
                depth += 1;
            } else if Self::is_runtime_call_statement(statement, "__err_region_end") {
                if depth == 0 {
                    return Some(begin + 1 + offset);
                }
                depth -= 1;
            }
        }
        None
    }

    /// The handler of `if __err_take(): <handler>`.
    pub(super) fn error_handler_body(statement: &TastStatement) -> Option<&TastBlock> {
        match statement {
            TastStatement::If {
                condition,
                then_block,
                else_block: None,
                ..
            } if Self::is_runtime_call(condition, "__err_take") => Some(then_block),
            _ => None,
        }
    }
}
