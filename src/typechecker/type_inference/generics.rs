//! Generic functions (functions.md "Generic Functions", decisions FUN-03 and
//! DES-02).
//!
//! A type parameter is a type name of one uppercase letter written in a
//! function's parameter types (`T identity(T value)`). The function is
//! checked once with each type parameter as an opaque type
//! (`ConcreteType::Generic`): a value of type `T` may be stored, passed where
//! a `T` is expected, returned and kept in a `list<T>` or `pairs<string, T>`;
//! an operator, a method call or a field read on it is SEM004.
//!
//! At each call the type parameters take the types of the arguments in their
//! positions (two different types for one parameter are SEM016), and the
//! call goes to an instance of the function for those types: a copy of the
//! function checked with the type parameters replaced, under its own symbol
//! and the name `name<type, ...>`. The instances are built after the rest of
//! the program (an instance may call for others), so the code generator sees
//! only ordinary functions (monomorphization).

use super::super::instance_calls::walk_stmt;
use super::*;

/// The first symbol id given to an instance: far above the ids the resolver
/// hands out.
const INSTANCE_SYMBOL_BASE: usize = 0x7000_0000;

/// An instance of a generic function waiting to be checked.
#[derive(Debug, Clone)]
pub(super) struct PendingInstance {
    generic: SymbolId,
    bindings: HashMap<String, ConcreteType>,
    symbol_id: SymbolId,
    name: String,
}

/// What a call of a generic function resolves to.
pub(super) struct GenericCall {
    /// The callee's type with the type parameters filled in.
    pub function_type: ConcreteType,
    pub return_type: ConcreteType,
    /// The instance called (the generic function itself while a generic
    /// body is checked).
    pub symbol_id: SymbolId,
    pub name: String,
}

impl TypeInference<'_> {
    /// The type parameters of `function`, in order of appearance in its
    /// parameter types. A one-letter name of a class is a class (SEM025
    /// rejects such classes).
    pub(super) fn type_parameters_of(&self, parameters: &[ResolvedHirParameter]) -> Vec<String> {
        let mut names = Vec::new();
        for parameter in parameters {
            parameter.param_type.collect_type_parameters(&mut names);
        }
        names.retain(|name| !self.names_a_class(name));
        names
    }

    /// Whether `name` is a class or capability of the program.
    pub(super) fn names_a_class(&self, name: &str) -> bool {
        self.symbol_table
            .lookup_symbol(name)
            .and_then(|id| self.symbol_table.get_symbol(id))
            .is_some_and(|symbol| {
                matches!(
                    symbol.kind,
                    SymbolKind::Class { .. } | SymbolKind::Capability { .. }
                )
            })
    }

    /// Check a generic function's body once, with its type parameters
    /// opaque, and report every use of a `T` value the rules forbid. The
    /// typed body is not kept: the instances are what runs.
    pub(super) fn check_generic_function(&mut self, function: &ResolvedHirFunction) {
        match self.infer_function(function) {
            Ok(checked) => {
                for statement in &checked.body.statements {
                    self.report_type_parameter_uses(statement);
                }
            }
            Err(error) => self.errors.push(error),
        }
    }

    /// SEM004 for an operator, a method call or a field read on a value of
    /// a type parameter: not every type has them.
    fn report_type_parameter_uses(&mut self, statement: &TastStatement) {
        fn parameter(t: &ConcreteType) -> Option<&str> {
            match t {
                ConcreteType::Generic { name, .. } => Some(name),
                _ => None,
            }
        }
        let mut found: Vec<(String, SourceLocation)> = Vec::new();
        walk_stmt(statement, &mut |expression| {
            let (name, what) = match &expression.kind {
                TastExpressionKind::BinaryOperation { left, right, .. } => (
                    parameter(&left.expr_type).or_else(|| parameter(&right.expr_type)),
                    "an operator is not available on".to_string(),
                ),
                TastExpressionKind::UnaryOperation { operand, .. } => (
                    parameter(&operand.expr_type),
                    "an operator is not available on".to_string(),
                ),
                TastExpressionKind::MethodCall {
                    receiver,
                    method_name,
                    ..
                } => (
                    parameter(&receiver.expr_type),
                    format!("the method `{method_name}()` is not available on"),
                ),
                TastExpressionKind::PropertyAccess {
                    object,
                    property_name,
                    ..
                } => (
                    parameter(&object.expr_type),
                    format!("the field `{property_name}` is not available on"),
                ),
                _ => (None, String::new()),
            };
            if let Some(name) = name {
                found.push((
                    format!("{what} a value of type parameter `{name}`: not every type has it"),
                    expression.location.clone(),
                ));
            }
            true
        });
        for (message, location) in found {
            self.errors.push(CompilerError::type_error_with_code(
                message,
                Some(
                    "Inside a generic function a `T` value can be stored, passed where a `T` \
                     is expected, returned, and kept in a `list<T>` or `pairs<string, T>`"
                        .to_string(),
                ),
                Some(self.located(&location)),
                "SEM004",
            ));
        }
    }

    /// The type `value` has once stored: an integer literal, alone or in a
    /// list literal, is a plain `integer` (decision 2.9), not the narrower
    /// type a literal carries until it meets its declared type.
    fn stored_type(value: &TastExpression) -> ConcreteType {
        match (&value.kind, &value.expr_type) {
            (
                TastExpressionKind::Literal {
                    value: TastLiteral::Integer(_),
                },
                ConcreteType::Integer,
            ) => ConcreteType::INTEGER,
            (TastExpressionKind::ArrayLiteral { elements, .. }, ConcreteType::Array(element))
                if matches!(**element, ConcreteType::Integer)
                    && !elements.is_empty()
                    && elements
                        .iter()
                        .all(|e| Self::stored_type(e) == ConcreteType::INTEGER) =>
            {
                ConcreteType::Array(Box::new(ConcreteType::INTEGER))
            }
            _ => value.expr_type.clone(),
        }
    }

    /// Bind the type parameters `declared` names to the parts of `actual`
    /// in the same positions.
    fn bind_type_parameters(
        &self,
        declared: &HirType,
        actual: &ConcreteType,
        bindings: &mut HashMap<String, ConcreteType>,
        conflicts: &mut Vec<(String, ConcreteType, ConcreteType)>,
    ) {
        match (declared, actual) {
            (HirType::Named { name, .. }, _)
                if crate::hir::is_type_parameter_name(name) && !self.names_a_class(name) =>
            {
                // `none` and an empty literal say nothing about the type.
                if matches!(
                    actual,
                    ConcreteType::Unknown | ConcreteType::Null | ConcreteType::Undefined
                ) {
                    return;
                }
                match bindings.get(name) {
                    Some(bound) if bound != actual => {
                        conflicts.push((name.clone(), bound.clone(), actual.clone()))
                    }
                    Some(_) => {}
                    None => {
                        bindings.insert(name.clone(), actual.clone());
                    }
                }
            }
            (HirType::List(inner), ConcreteType::Array(element))
            | (HirType::Matrix(inner), ConcreteType::Matrix(element)) => {
                self.bind_type_parameters(inner, element, bindings, conflicts)
            }
            (HirType::Pairs(key, value), ConcreteType::Pairs(actual_key, actual_value)) => {
                self.bind_type_parameters(key, actual_key, bindings, conflicts);
                self.bind_type_parameters(value, actual_value, bindings, conflicts);
            }
            (HirType::Optional(inner), ConcreteType::Optional(actual_inner)) => {
                self.bind_type_parameters(inner, actual_inner, bindings, conflicts)
            }
            (HirType::Optional(inner), _) => {
                self.bind_type_parameters(inner, actual, bindings, conflicts)
            }
            _ => {}
        }
    }

    /// `function` with the type parameters in `bindings` replaced.
    fn instantiate_type(
        &mut self,
        hir_type: &HirType,
        bindings: &HashMap<String, ConcreteType>,
    ) -> ConcreteType {
        let saved = std::mem::replace(&mut self.type_param_bindings, bindings.clone());
        let concrete = self.hir_type_to_concrete(hir_type);
        self.type_param_bindings = saved;
        concrete
    }

    /// Resolve a call of the generic function `callee` with `arguments`:
    /// bind its type parameters (SEM016 when an argument contradicts an
    /// earlier one), and name the instance the call goes to. `None` when
    /// `callee` is not generic.
    pub(super) fn resolve_generic_call(
        &mut self,
        callee: SymbolId,
        arguments: &[TastExpression],
        location: &SourceLocation,
    ) -> Option<GenericCall> {
        let generic = self.generic_functions.get(&callee)?.clone();
        let mut bindings = HashMap::new();
        let mut conflicts = Vec::new();
        for (parameter, argument) in generic.parameters.iter().zip(arguments) {
            self.bind_type_parameters(
                &parameter.param_type,
                &Self::stored_type(argument),
                &mut bindings,
                &mut conflicts,
            );
        }
        for (name, first, second) in conflicts {
            self.errors.push(CompilerError::type_error_with_code(
                format!(
                    "the arguments give type parameter `{name}` two types: `{first}` and `{second}`"
                ),
                Some(format!(
                    "Every argument in a `{name}` position of `{}` has the same type",
                    generic.name
                )),
                Some(self.located(location)),
                "SEM016",
            ));
        }
        let type_parameters = self.type_parameters_of(&generic.parameters);
        for name in &type_parameters {
            if !bindings.contains_key(name) {
                self.errors.push(CompilerError::type_error_with_code(
                    format!(
                        "the arguments do not tell the type of type parameter `{name}` of `{}`",
                        generic.name
                    ),
                    Some("Pass a value whose type is known, or declare it first".to_string()),
                    Some(self.located(location)),
                    "SEM016",
                ));
                bindings.insert(name.clone(), ConcreteType::Unknown);
            }
        }

        let function_type = ConcreteType::Function {
            parameters: generic
                .parameters
                .iter()
                .map(|p| self.instantiate_type(&p.param_type, &bindings))
                .collect(),
            return_type: Box::new(
                generic
                    .return_type
                    .as_ref()
                    .map(|t| self.instantiate_type(t, &bindings))
                    .unwrap_or(ConcreteType::Null),
            ),
            is_background: false,
        };
        let return_type = match &function_type {
            ConcreteType::Function { return_type, .. } => (**return_type).clone(),
            _ => ConcreteType::Unknown,
        };

        // Inside a generic body (a type parameter bound to an opaque type)
        // or after an error, no instance is made.
        let opaque = bindings.values().any(|t| {
            let text = format!("{t:?}");
            text.contains("Generic") || text.contains("Unknown")
        });
        if opaque {
            return Some(GenericCall {
                function_type,
                return_type,
                symbol_id: callee,
                name: generic.name.clone(),
            });
        }

        let types: Vec<String> = type_parameters
            .iter()
            .map(|name| bindings[name].to_string())
            .collect();
        // Two types may print alike (`integer` and `integer:32` literals),
        // so an instance is found by the exact types and named uniquely.
        let key = format!(
            "{:?}<{:?}>",
            callee,
            type_parameters
                .iter()
                .map(|name| &bindings[name])
                .collect::<Vec<_>>()
        );
        let found = self.generic_instances.get(&key).cloned();
        let (symbol_id, name) = match found {
            Some(found) => found,
            None => {
                let index = self.generic_instances.len();
                let mut name = format!("{}<{}>", generic.name, types.join(", "));
                if self.generic_instances.values().any(|(_, n)| *n == name) {
                    name = format!("{name}#{index}");
                }
                let id = SymbolId(INSTANCE_SYMBOL_BASE + index);
                self.generic_instances.insert(key, (id, name.clone()));
                self.instance_generic.insert(id, callee);
                if let Some(defaults) = self.param_defaults.get(&callee).cloned() {
                    self.param_defaults.insert(id, defaults);
                }
                if let Some(count) = self.required_param_counts.get(&callee).copied() {
                    self.required_param_counts.insert(id, count);
                }
                self.type_env.insert(id, function_type.clone());
                self.pending_instances.push(PendingInstance {
                    generic: callee,
                    bindings,
                    symbol_id: id,
                    name: name.clone(),
                });
                (id, name)
            }
        };
        Some(GenericCall {
            function_type,
            return_type,
            symbol_id,
            name,
        })
    }

    /// Check every instance the program calls for, including the ones the
    /// instances call for in turn.
    pub(super) fn check_generic_instances(&mut self) -> Vec<TastFunction> {
        let mut functions = Vec::new();
        while !self.pending_instances.is_empty() {
            let pending = std::mem::take(&mut self.pending_instances);
            for instance in pending {
                let Some(generic) = self.generic_functions.get(&instance.generic).cloned() else {
                    continue;
                };
                let function = ResolvedHirFunction {
                    name: instance.name.clone(),
                    symbol_id: instance.symbol_id,
                    ..generic
                };
                let saved = std::mem::replace(&mut self.type_param_bindings, instance.bindings);
                let checked = self.infer_function(&function);
                self.type_param_bindings = saved;
                match checked {
                    Ok(mut checked) => {
                        checked.visibility = self.visibility_of(instance.generic);
                        functions.push(checked);
                    }
                    Err(error) => self.errors.push(error),
                }
            }
        }
        functions
    }
}
