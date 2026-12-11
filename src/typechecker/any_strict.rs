//! SEM023: an `any` value is used without converting it first (gaps TYP-13,
//! TYP-14, TYP-15; type-system.md "Using an `any` value without converting
//! it").
//!
//! An `any` value may, as it is, be stored in an `any` variable, field or
//! element, passed to an `any` parameter, returned from an `any` function,
//! have a field or element read (which is `any` again), be given a fallback
//! with `default`, be tested with `is`, asked `typeName()`, converted with
//! `asBoolean()` / `asInteger()` / `asNumber()` / `asString()` / `asList()` /
//! `asPairs()` or `ClassName.fromData(value)`, and printed. Every other use is
//! SEM023: an operator, any other method call, a condition, a loop source or
//! range bound, an index, and assigning, passing or returning it where a
//! typed value is expected. No conversion out of `any` happens by itself, so
//! nothing is parsed or cut silently.

use super::tast::*;
use crate::error::CompilerError;
use crate::resolver::SymbolId;
use std::collections::HashMap;

/// The methods an `any` value answers without a conversion.
const ANY_METHODS: &[&str] = &[
    "typeName",
    "asBoolean",
    "asInteger",
    "asNumber",
    "asString",
    "asBytes",
    "asList",
    "asPairs",
    TYPE_TEST_METHOD,
    NARROW_METHOD,
];

/// Every SEM023 use of an `any` value in `program`.
pub fn check(program: &TastProgram) -> Vec<CompilerError> {
    let mut checker = Checker {
        type_env: &program.type_env,
        symbol_table: &program.symbol_table,
        return_type: ConcreteType::Unknown,
        errors: Vec::new(),
    };
    let functions = program
        .functions
        .iter()
        .chain(program.start_function.iter())
        .chain(
            program
                .classes
                .iter()
                .flat_map(|c| c.methods.iter().chain(c.constructors.iter())),
        );
    for function in functions {
        for parameter in &function.parameters {
            if let Some(default) = &parameter.default_value {
                checker.expression(default);
                checker.expect(default, &parameter.param_type);
            }
        }
        checker.return_type = function.return_type.clone();
        checker.block(&function.body);
    }
    for class in &program.classes {
        for field in &class.fields {
            if let Some(value) = &field.default_value {
                checker.expression(value);
                checker.expect(value, &field.field_type);
            }
        }
        for invariant in &class.invariants {
            checker.condition(&invariant.condition);
        }
    }
    // An endpoint test is checked for its form only and never run (its
    // syntax is removed with decision TST-07); its lowered checks compare
    // the response's `any` values directly.
    for test in program.tests.iter().filter(|t| !t.is_endpoint) {
        checker.return_type = ConcreteType::Unknown;
        checker.block(&test.body);
    }
    if let Some(state) = &program.state {
        for declaration in &state.declarations {
            checker.expression(&declaration.initializer);
            checker.expect(&declaration.initializer, &declaration.state_type);
        }
        for computed in &state.computed {
            checker.return_type = computed.computed_type.clone();
            checker.block(&computed.body);
        }
        for rule in &state.rules {
            checker.condition(&rule.condition);
        }
    }
    for watch in &program.watch_blocks {
        checker.return_type = ConcreteType::Unknown;
        checker.block(&watch.body);
    }
    checker.errors
}

struct Checker<'a> {
    type_env: &'a HashMap<SymbolId, ConcreteType>,
    symbol_table: &'a crate::resolver::GlobalSymbolTable,
    /// The declared result type of the function being checked.
    return_type: ConcreteType,
    errors: Vec<CompilerError>,
}

/// Whether `ty` is `any` (or `any?`).
fn is_any(ty: &ConcreteType) -> bool {
    match ty {
        ConcreteType::Any => true,
        ConcreteType::Optional(inner) => is_any(inner),
        _ => false,
    }
}

/// Whether a value of type `value` stands for a `target` only through a
/// hidden conversion out of `any`: `any` where a typed value is needed, or a
/// collection of `any` where a typed collection is needed.
fn hides_any(value: &ConcreteType, target: &ConcreteType) -> bool {
    match (value, target) {
        (ConcreteType::Optional(v), t) => hides_any(v, t),
        (v, ConcreteType::Optional(t)) => hides_any(v, t),
        (ConcreteType::Array(v), ConcreteType::Array(t))
        | (ConcreteType::Matrix(v), ConcreteType::Matrix(t))
        | (ConcreteType::Pairs(_, v), ConcreteType::Pairs(_, t)) => hides_any(v, t),
        (v, t) => is_any(v) && !takes_any(t),
    }
}

/// Print-like built-ins: they take a value of any type and turn it into text.
const PRINT_FUNCTIONS: &[&str] = &["print", "printl", "println", "error"];

/// Whether a place of type `ty` takes an `any` value as it is.
fn takes_any(ty: &ConcreteType) -> bool {
    matches!(
        ty,
        ConcreteType::Any
            | ConcreteType::Unknown
            | ConcreteType::Generic { .. }
            | ConcreteType::Union(_)
            | ConcreteType::Null
            | ConcreteType::Undefined
    ) || matches!(ty, ConcreteType::Optional(inner) if takes_any(inner))
}

impl Checker<'_> {
    fn report_with_help(&mut self, value: &TastExpression, used_with: &str, help: String) {
        let shown = describe(value);
        self.errors.push(CompilerError::Validation {
            context: Box::new(
                crate::error::ErrorContext::new(
                    format!("`{shown}` is `any`; it cannot be used with {used_with}"),
                    Some(help),
                    crate::error::ErrorType::Validation,
                    Some(value.location.clone()),
                )
                .with_severity(crate::error::ErrorSeverity::Error)
                .with_error_code("SEM023"),
            ),
        });
    }

    fn report(&mut self, value: &TastExpression, expected: &str) {
        let shown = describe(value);
        let suggestion = match expected {
            "integer" => Some("asInteger()"),
            "number" => Some("asNumber()"),
            "string" => Some("asString()"),
            "bytes" => Some("asBytes()"),
            "boolean" => Some("asBoolean()"),
            "list" | "a list or text" => Some("asList()"),
            "pairs" => Some("asPairs()"),
            _ => None,
        };
        let help = match suggestion {
            Some(method) => format!(
                "Convert it first, for example `{shown}.{method} onError <fallback>`, or test it with `is` (decision TYP-13)"
            ),
            None => "Convert it first with `asInteger()`, `asNumber()`, `asString()`, \
                     `asBoolean()`, `asList()`, `asPairs()` or `ClassName.fromData(...)`, or \
                     test it with `is` (decision TYP-13)"
                .to_string(),
        };
        self.errors.push(CompilerError::Validation {
            context: Box::new(
                crate::error::ErrorContext::new(
                    format!("`{shown}` is `any`; convert it before using it as `{expected}`"),
                    Some(help),
                    crate::error::ErrorType::Validation,
                    Some(value.location.clone()),
                )
                .with_severity(crate::error::ErrorSeverity::Error)
                .with_error_code("SEM023"),
            ),
        });
    }

    /// `value` stands where a `target` is needed.
    fn expect(&mut self, value: &TastExpression, target: &ConcreteType) {
        if !hides_any(&value.expr_type, target) {
            return;
        }
        // A literal list or pairs takes the type it is stored as: only an
        // item that is `any` needs a conversion.
        match (&value.kind, target) {
            (
                TastExpressionKind::ArrayLiteral { elements, .. },
                ConcreteType::Array(element) | ConcreteType::Matrix(element),
            ) => {
                for item in elements {
                    self.expect(item, element);
                }
                return;
            }
            (TastExpressionKind::ObjectLiteral { fields }, ConcreteType::Pairs(_, element)) => {
                for field in fields {
                    self.expect(&field.value, element);
                }
                return;
            }
            (TastExpressionKind::ObjectLiteral { .. }, _) => return,
            _ => {}
        }
        self.report(value, &type_text(target, self.symbol_table));
    }

    /// `value` is used as a condition.
    fn condition(&mut self, value: &TastExpression) {
        self.expression(value);
        if is_any(&value.expr_type) {
            self.report(value, "boolean");
        }
    }

    fn block(&mut self, block: &TastBlock) {
        for statement in &block.statements {
            self.statement(statement);
        }
    }

    fn statement(&mut self, statement: &TastStatement) {
        match statement {
            TastStatement::Expression { expression, .. }
            | TastStatement::Print { expression, .. } => self.expression(expression),
            TastStatement::Background {
                expression,
                handler,
                ..
            } => {
                self.expression(expression);
                if let Some(handler) = handler {
                    self.block(handler);
                }
            }
            TastStatement::LaterAssignment { expression, .. } => self.expression(expression),
            TastStatement::VariableDeclaration {
                var_type,
                initializer,
                ..
            } => {
                if let Some(value) = initializer {
                    self.expression(value);
                    self.expect(value, var_type);
                }
            }
            TastStatement::Assignment { target, value, .. } => {
                self.expression(target);
                self.expression(value);
                self.expect(value, &target.expr_type);
            }
            TastStatement::Return { value, .. } => {
                if let Some(value) = value {
                    self.expression(value);
                    let return_type = self.return_type.clone();
                    self.expect(value, &return_type);
                }
            }
            TastStatement::If {
                condition,
                then_block,
                else_block,
                ..
            } => {
                self.condition(condition);
                self.block(then_block);
                if let Some(block) = else_block {
                    self.block(block);
                }
            }
            TastStatement::While {
                condition, body, ..
            } => {
                self.condition(condition);
                self.block(body);
            }
            TastStatement::For { iterable, body, .. } => {
                self.expression(iterable);
                if is_any(&iterable.expr_type) {
                    self.report(iterable, "a list or text");
                }
                self.block(body);
            }
            TastStatement::Require { condition, .. } | TastStatement::Ensure { condition, .. } => {
                self.condition(condition)
            }
            TastStatement::Break { .. } | TastStatement::Continue { .. } => {}
        }
    }

    /// The parameter types of the function or method called through `symbol`.
    fn parameters_of(&self, function_type: Option<&ConcreteType>) -> Option<Vec<ConcreteType>> {
        match function_type {
            Some(ConcreteType::Function { parameters, .. }) => Some(parameters.clone()),
            _ => None,
        }
    }

    fn arguments(&mut self, arguments: &[TastExpression], parameters: Option<Vec<ConcreteType>>) {
        for argument in arguments {
            self.expression(argument);
        }
        let Some(parameters) = parameters else {
            return;
        };
        // A method's type may list the object first.
        let skip = parameters.len().saturating_sub(arguments.len());
        if parameters.len() < arguments.len() {
            return;
        }
        for (argument, parameter) in arguments.iter().zip(parameters.iter().skip(skip)) {
            self.expect(argument, parameter);
        }
    }

    fn expression(&mut self, expression: &TastExpression) {
        match &expression.kind {
            TastExpressionKind::Literal { .. } | TastExpressionKind::Variable { .. } => {}
            TastExpressionKind::BinaryOperation {
                operator,
                left,
                right,
            } => {
                self.expression(left);
                self.expression(right);
                if matches!(operator, BinaryOperator::NullCoalesce) {
                    return;
                }
                // `value is none` / `value isnt none` test an `any` as it is.
                let is_none = |e: &TastExpression| {
                    matches!(
                        e.kind,
                        TastExpressionKind::Literal {
                            value: TastLiteral::Null
                        }
                    )
                };
                if matches!(operator, BinaryOperator::Is) && (is_none(left) || is_none(right)) {
                    return;
                }
                // `value == none` on an `any`: the test is `is none`.
                if matches!(operator, BinaryOperator::Equal | BinaryOperator::NotEqual)
                    && (is_none(left) || is_none(right))
                {
                    let operand = if is_none(left) { right } else { left };
                    if is_any(&operand.expr_type) {
                        let word = if matches!(operator, BinaryOperator::Equal) {
                            "is"
                        } else {
                            "isnt"
                        };
                        self.report_with_help(
                            operand,
                            "`==` or `!=`",
                            format!(
                                "Test an `any` for absence with `{} {word} none` (decision 1.3)",
                                describe(operand)
                            ),
                        );
                    }
                    return;
                }
                let expected = operator_operand(operator);
                for operand in [left, right] {
                    if is_any(&operand.expr_type) {
                        self.report(operand, expected);
                    }
                }
            }
            TastExpressionKind::UnaryOperation { operator, operand } => {
                self.expression(operand);
                if is_any(&operand.expr_type) {
                    let expected = match operator {
                        UnaryOperator::Not => "boolean",
                        UnaryOperator::Negate => "number",
                        UnaryOperator::Required => "a value that is not none",
                    };
                    self.report(operand, expected);
                }
            }
            TastExpressionKind::FunctionCall {
                function,
                arguments,
                ..
            } => {
                self.expression(function);
                // The callee's declared parameter types (the call's own
                // `function` type lists the argument types).
                let parameters = match &function.kind {
                    TastExpressionKind::Variable { symbol_id, name } => {
                        if PRINT_FUNCTIONS.contains(&name.as_str()) {
                            None
                        } else {
                            let symbol = if symbol_id.0 != 0 {
                                Some(*symbol_id)
                            } else {
                                self.symbol_table
                                    .lookup_symbol_in_scope(name, crate::resolver::ScopeId(0))
                            };
                            symbol.and_then(|id| self.parameters_of(self.type_env.get(&id)))
                        }
                    }
                    _ => None,
                };
                self.arguments(arguments, parameters);
            }
            TastExpressionKind::MethodCall {
                receiver,
                method_name,
                method_symbol,
                arguments,
                ..
            } => {
                self.expression(receiver);
                if is_any(&receiver.expr_type) {
                    if !ANY_METHODS.contains(&method_name.as_str())
                        && !is_placeholder(expression, receiver, method_name)
                    {
                        self.report_method(receiver, method_name);
                    }
                    for argument in arguments {
                        self.expression(argument);
                    }
                    return;
                }
                // A list method stores an element of the list's own type:
                // the shared built-in symbol of `add` carries one element
                // type for every list, so `list<any>.add(value)` is checked
                // against the receiver instead.
                let parameters = match (&receiver.expr_type, method_name.as_str()) {
                    (ConcreteType::Array(element), "add" | "push") => {
                        Some(vec![(**element).clone()])
                    }
                    (ConcreteType::Array(element), "insert" | "set") => {
                        Some(vec![ConcreteType::Integer, (**element).clone()])
                    }
                    _ => self.parameters_of(self.type_env.get(method_symbol)),
                };
                self.arguments(arguments, parameters);
            }
            TastExpressionKind::StaticMethodCall {
                method_name,
                method_symbol,
                arguments,
                ..
            } => {
                // `ClassName.fromData(value)` converts a whole `any`.
                if method_name == "fromData" {
                    for argument in arguments {
                        self.expression(argument);
                    }
                    return;
                }
                let parameters = self.parameters_of(self.type_env.get(method_symbol));
                self.arguments(arguments, parameters);
            }
            TastExpressionKind::PropertyAccess { object, .. } => self.expression(object),
            TastExpressionKind::ArrayLiteral {
                elements,
                element_type,
            } => {
                for element in elements {
                    self.expression(element);
                    self.expect(element, element_type);
                }
            }
            TastExpressionKind::ArrayAccess { array, index } => {
                self.expression(array);
                self.expression(index);
                if is_any(&index.expr_type) {
                    self.report(index, "integer");
                }
            }
            TastExpressionKind::ObjectLiteral { fields } => {
                let value_type = match &expression.expr_type {
                    ConcreteType::Pairs(_, value) => Some((**value).clone()),
                    _ => None,
                };
                for field in fields {
                    self.expression(&field.value);
                    if let Some(value_type) = &value_type {
                        self.expect(&field.value, value_type);
                    }
                }
            }
            TastExpressionKind::OnError {
                expression: guarded,
                fallback,
            } => {
                self.expression(guarded);
                self.expression(fallback);
            }
            TastExpressionKind::Conditional {
                condition,
                then_expr,
                else_expr,
            } => {
                self.condition(condition);
                self.expression(then_expr);
                self.expression(else_expr);
            }
            TastExpressionKind::BaseCall { arguments, .. } => {
                for argument in arguments {
                    self.expression(argument);
                }
            }
            TastExpressionKind::Range {
                start, end, step, ..
            } => {
                for bound in [Some(start), Some(end), step.as_ref()]
                    .into_iter()
                    .flatten()
                {
                    self.expression(bound);
                    if is_any(&bound.expr_type) {
                        self.report(bound, "integer");
                    }
                }
            }
        }
    }

    fn report_method(&mut self, receiver: &TastExpression, method: &str) {
        let shown = describe(receiver);
        self.errors.push(CompilerError::Validation {
            context: Box::new(
                crate::error::ErrorContext::new(
                    format!("`{shown}` is `any`; convert it before calling `{method}()` on it"),
                    Some(
                        "An `any` value answers only `typeName()`, `is` and the conversions \
                         `asBoolean()`, `asInteger()`, `asNumber()`, `asString()`, `asList()`, \
                         `asPairs()`; convert it first, for example \
                         `value.asString().length()` (decision TYP-13)"
                            .to_string(),
                    ),
                    crate::error::ErrorType::Validation,
                    Some(receiver.location.clone()),
                )
                .with_severity(crate::error::ErrorSeverity::Error)
                .with_error_code("SEM023"),
            ),
        });
    }
}

/// Whether `expression` is the text conversion of a string placeholder
/// (`"{data.name}"`): a placeholder turns any value into text, as `print`
/// does. The HIR builder lowers a placeholder to `.toString()` located at
/// the start of the string literal, at or before the placeholder's own
/// expression; a written `.toString()` is located at its `.`, after the start
/// of its receiver.
fn is_placeholder(expression: &TastExpression, receiver: &TastExpression, method: &str) -> bool {
    let (call, value) = (&expression.location, &receiver.location);
    method == "toString"
        && call.file == value.file
        && (call.line, call.column) <= (value.line, value.column)
}

/// What an operator needs of its operands.
fn operator_operand(operator: &BinaryOperator) -> &'static str {
    match operator {
        BinaryOperator::And | BinaryOperator::Or => "boolean",
        BinaryOperator::Concatenate => "string",
        BinaryOperator::Equal
        | BinaryOperator::NotEqual
        | BinaryOperator::Is
        | BinaryOperator::NullCoalesce => "a typed value",
        _ => "number",
    }
}

/// A short text for an expression in a message.
fn describe(expression: &TastExpression) -> String {
    match &expression.kind {
        TastExpressionKind::Variable { name, .. } => name.clone(),
        TastExpressionKind::PropertyAccess {
            object,
            property_name,
            ..
        } => format!("{}.{property_name}", describe(object)),
        TastExpressionKind::ArrayAccess { array, index } => match &index.kind {
            TastExpressionKind::Literal {
                value: TastLiteral::Integer(i),
            } => format!("{}[{i}]", describe(array)),
            TastExpressionKind::Literal {
                value: TastLiteral::String(key),
            } => format!("{}[\"{key}\"]", describe(array)),
            _ => format!("{}[...]", describe(array)),
        },
        TastExpressionKind::MethodCall {
            receiver,
            method_name,
            ..
        } => format!("{}.{method_name}(...)", describe(receiver)),
        TastExpressionKind::FunctionCall { function, .. } => format!("{}(...)", describe(function)),
        _ => "this value".to_string(),
    }
}

/// The type as the programmer writes it.
fn type_text(ty: &ConcreteType, symbol_table: &crate::resolver::GlobalSymbolTable) -> String {
    match ty {
        ConcreteType::Integer | ConcreteType::IntegerSized { .. } => "integer".to_string(),
        ConcreteType::Number | ConcreteType::NumberSized { .. } => "number".to_string(),
        ConcreteType::String => "string".to_string(),
        ConcreteType::Boolean => "boolean".to_string(),
        ConcreteType::Array(_) => "list".to_string(),
        ConcreteType::Pairs(..) => "pairs".to_string(),
        ConcreteType::Optional(inner) => type_text(inner, symbol_table),
        other => other.source_name(Some(symbol_table)),
    }
}
