//! Function, method and class signatures, default arguments, and the
//! checks of a call's arguments against them.

use super::TypeInference;
use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::resolver::{
    ResolvedHirClass, ResolvedHirFunction, ResolvedHirMethod, ResolvedHirParameter, SymbolId,
    SymbolKind,
};
use crate::typechecker::tast::{AssignRole, ConcreteType, TastExpression, TastExpressionKind};

impl<'a> TypeInference<'a> {
    /// Register function signature in type environment
    pub(super) fn register_function_signature(&mut self, function: &ResolvedHirFunction) {
        let param_types: Vec<ConcreteType> = function
            .parameters
            .iter()
            .map(|p| self.hir_type_to_concrete(&p.param_type))
            .collect();

        let return_type = if let Some(ref rt) = function.return_type {
            self.hir_type_to_concrete(rt)
        } else {
            ConcreteType::Null // Functions without explicit return type return void/null
        };

        let function_type = ConcreteType::Function {
            parameters: param_types,
            return_type: Box::new(return_type.clone()),
            is_background: false,
        };

        self.type_env.insert(function.symbol_id, function_type);
        self.param_names.insert(
            function.symbol_id,
            function.parameters.iter().map(|p| p.name.clone()).collect(),
        );

        // Track minimum required parameters (those without defaults)
        let required_count = function
            .parameters
            .iter()
            .filter(|p| p.default_value.is_none())
            .count();
        self.required_param_counts
            .insert(function.symbol_id, required_count);
        self.register_parameter_defaults(function.symbol_id, &function.parameters);
    }

    /// Type each parameter default once, where it is declared: it is stored
    /// into the parameter like an argument, so `integer a = "x"` is SEM001.
    /// Calls that leave the parameter out pass this value.
    pub(super) fn register_parameter_defaults(
        &mut self,
        callee: SymbolId,
        parameters: &[ResolvedHirParameter],
    ) {
        if parameters.iter().all(|p| p.default_value.is_none()) {
            return;
        }
        let mut defaults = Vec::with_capacity(parameters.len());
        for param in parameters {
            let Some(default_expr) = &param.default_value else {
                defaults.push(None);
                continue;
            };
            let param_type = self.hir_type_to_concrete(&param.param_type);
            // An empty `[]` / `{}` default takes the parameter's type (the
            // automatic constructor's defaults are the fields' starting
            // values, decision 2.10).
            if let Some(empty) =
                self.empty_collection_literal(default_expr, &param_type, &param.location)
            {
                defaults.push(Some(empty));
                continue;
            }
            match self.infer_expression(default_expr) {
                Ok(mut value) => {
                    let location = Self::argument_location(&value, &param.location);
                    self.require_assignable(&mut value, &param_type, &location);
                    // A constant default must fit a sized integer parameter
                    // (type-system.md, "A value must fit its integer type").
                    if value.location.line == 0 {
                        value.location = location.clone();
                    }
                    self.fit_into_sized_integer(&mut value, &param.param_type);
                    defaults.push(Some(value));
                }
                Err(error) => {
                    self.errors.push(error);
                    defaults.push(None);
                }
            }
        }
        self.param_defaults.insert(callee, defaults);
    }

    /// The typed default of `callee`'s parameter `index`, if it has one.
    pub(super) fn parameter_default(
        &self,
        callee: SymbolId,
        index: usize,
    ) -> Option<TastExpression> {
        self.param_defaults
            .get(&callee)
            .and_then(|defaults| defaults.get(index).cloned().flatten())
    }

    /// A call that leaves out trailing parameters passes their defaults.
    /// The argument count was checked by `check_call_arguments`.
    pub(super) fn append_default_arguments(
        &self,
        callee: SymbolId,
        arguments: &mut Vec<TastExpression>,
    ) {
        let Some(defaults) = self.param_defaults.get(&callee) else {
            return;
        };
        for default in defaults.iter().skip(arguments.len()) {
            match default {
                Some(value) => arguments.push(value.clone()),
                None => break,
            }
        }
    }

    /// Register method signature in type environment
    pub(super) fn register_method_signature(&mut self, method: &ResolvedHirMethod) {
        let return_type = self.hir_type_to_concrete(&method.return_type);
        self.register_callable_signature(method.symbol_id, &method.parameters, return_type);
    }

    /// Register class signature in type environment
    pub(super) fn register_class_signature(&mut self, class: &ResolvedHirClass) {
        let class_type = ConcreteType::Class {
            symbol_id: class.symbol_id,
            type_args: Vec::new(), // Would handle generics here
        };

        self.type_env.insert(class.symbol_id, class_type);

        // Register field types
        for field in &class.fields {
            let field_type = self.hir_type_to_concrete(&field.field_type);
            self.type_env.insert(field.symbol_id, field_type);
            self.list_behaviors
                .insert(field.symbol_id, field.list_behavior);
        }

        // Register method signatures
        for method in &class.methods {
            self.register_method_signature(method);
        }

        if class.constructor.as_ref().is_some_and(|c| !c.is_implicit) {
            self.classes_with_constructor.insert(class.symbol_id);
        }

        // An explicit constructor's signature checks `Class(args)` calls. A
        // parameterless constructor is not checked: entity classes (frame.data
        // `data` blocks) declare one and are built positionally from their
        // fields, `Widget(1, "x")`.
        if let Some(constructor) = class
            .constructor
            .as_ref()
            .filter(|c| !c.parameters.is_empty())
        {
            if constructor.is_automatic {
                self.automatic_constructors.insert(constructor.symbol_id);
            }
            self.class_constructors
                .insert(class.symbol_id, constructor.symbol_id);
            self.register_callable_signature(
                constructor.symbol_id,
                &constructor.parameters,
                ConcreteType::Class {
                    symbol_id: class.symbol_id,
                    type_args: Vec::new(),
                },
            );
        }
    }

    /// Record the parameter types and the number of required (no default)
    /// parameters of a method or constructor, keyed by its symbol.
    pub(super) fn register_callable_signature(
        &mut self,
        symbol_id: SymbolId,
        parameters: &[ResolvedHirParameter],
        return_type: ConcreteType,
    ) {
        let function_type = ConcreteType::Function {
            parameters: parameters
                .iter()
                .map(|p| self.hir_type_to_concrete(&p.param_type))
                .collect(),
            return_type: Box::new(return_type),
            is_background: false,
        };
        self.type_env.insert(symbol_id, function_type);
        self.param_names.insert(
            symbol_id,
            parameters.iter().map(|p| p.name.clone()).collect(),
        );
        let required = parameters
            .iter()
            .filter(|p| p.default_value.is_none())
            .count();
        self.required_param_counts.insert(symbol_id, required);
        self.register_parameter_defaults(symbol_id, parameters);
    }

    /// FUNC002 / SEM001: check the arguments of a constructor or method call
    /// against the callee's registered signature. Callees without a
    /// registered signature (built-ins, implicit constructors) are skipped.
    pub(super) fn check_call_arguments(
        &mut self,
        callee: SymbolId,
        callee_name: &str,
        arguments: &mut [TastExpression],
        location: &SourceLocation,
    ) {
        let Some(ConcreteType::Function { parameters, .. }) = self.type_env.get(&callee).cloned()
        else {
            return;
        };
        // `Class()` with no arguments, for a class whose automatic
        // constructor needs a field without a starting value (decision
        // 2.10), is the old form: the field kept its zero value. Plugin
        // code is held to the same rule (its classes give every field a
        // starting value).
        if arguments.is_empty() && self.automatic_constructors.contains(&callee) {
            let required = self
                .required_param_counts
                .get(&callee)
                .copied()
                .unwrap_or(parameters.len());
            if required > 0 {
                let names = self.param_names.get(&callee).cloned().unwrap_or_default();
                let defaults = self.param_defaults.get(&callee).cloned();
                let missing: Vec<(String, ConcreteType)> = names
                    .into_iter()
                    .zip(parameters.iter().cloned())
                    .enumerate()
                    .filter(|(i, _)| {
                        defaults
                            .as_ref()
                            .is_none_or(|d| d.get(*i).is_none_or(|v| v.is_none()))
                    })
                    .map(|(_, p)| p)
                    .collect();
                self.report_short_constructor_call(callee_name, &missing, location);
            }
            return;
        }
        let required = self
            .required_param_counts
            .get(&callee)
            .copied()
            .unwrap_or(parameters.len());
        if arguments.len() < required || arguments.len() > parameters.len() {
            let expected = if required == parameters.len() {
                required.to_string()
            } else {
                format!("{} to {}", required, parameters.len())
            };
            self.errors.push(CompilerError::semantic_error_with_code(
                format!(
                    "'{}' expects {} argument(s), got {}",
                    callee_name,
                    expected,
                    arguments.len()
                ),
                None,
                Some(location.clone()),
                "FUNC002",
            ));
            return;
        }
        let parameter_names = self.parameter_names(callee);
        for (index, (param_type, arg)) in parameters.iter().zip(arguments.iter_mut()).enumerate() {
            let location = Self::argument_location(arg, location);
            let role = AssignRole::Argument {
                function: callee_name.to_string(),
                index: index + 1,
                parameter: parameter_names.get(index).cloned(),
            };
            self.require_assignable_as(arg, param_type, &location, role);
        }
        self.check_sized_arguments(callee, arguments);
    }

    /// SEM001: a `ptr` (byte data) parameter of a plugin function takes text
    /// or the opaque byte handle a bytes bridge returns (an `integer` value,
    /// type-system.md §9b). A boolean, a number, a list, pairs, an object
    /// or an integer literal is never byte data (issue #124: the value was
    /// read as a memory address and an empty file was written).
    pub(super) fn check_byte_arguments(
        &mut self,
        callee_name: &str,
        arguments: &[TastExpression],
        location: &SourceLocation,
    ) {
        for (index, argument) in arguments.iter().enumerate() {
            if !self.symbol_table.is_raw_ptr_param(callee_name, index) {
                continue;
            }
            let is_literal = matches!(argument.kind, TastExpressionKind::Literal { .. });
            let fits = match &argument.expr_type {
                ConcreteType::String | ConcreteType::Any | ConcreteType::Unknown => true,
                t if t.is_signed_integer() => !is_literal,
                _ => false,
            };
            if fits {
                continue;
            }
            self.errors.push(CompilerError::semantic_error_with_code(
                format!(
                    "{} argument {} takes text or a byte handle, found {}",
                    callee_name,
                    index + 1,
                    if is_literal && argument.expr_type.is_signed_integer() {
                        "an integer literal".to_string()
                    } else {
                        argument.expr_type.source_name(Some(self.symbol_table))
                    }
                ),
                Some(
                    "Pass the data as a string, or the handle a bytes bridge returned".to_string(),
                ),
                Some(Self::argument_location(argument, location)),
                "SEM001",
            ));
        }
    }

    /// Sized arguments follow the same rules as an assignment to the
    /// declared parameter (`fit_into_sized_integer`, decision TYP-05).
    pub(super) fn check_sized_arguments(
        &mut self,
        callee: SymbolId,
        arguments: &mut [TastExpression],
    ) {
        let declared = match self.symbol_table.get_symbol(callee).map(|s| &s.kind) {
            Some(
                SymbolKind::Function { parameters, .. }
                | SymbolKind::Method { parameters, .. }
                | SymbolKind::Constructor { parameters, .. },
            ) => parameters.clone(),
            _ => return,
        };
        for (param_type, arg) in declared.iter().zip(arguments.iter_mut()) {
            self.fit_into_sized_integer(arg, param_type);
        }
    }

    /// Where to report a problem with a call argument: the argument itself,
    /// or the call when the argument carries no position (literals do not).
    pub(super) fn argument_location(arg: &TastExpression, call: &SourceLocation) -> SourceLocation {
        if arg.location.line == 0 {
            call.clone()
        } else {
            arg.location.clone()
        }
    }

    /// `from` is assignable to `to` through class inheritance: a subclass for
    /// its parent, a class for a capability type (the constraint solver
    /// checks conformance, SEM011), and a list of such values for a list of
    /// the parent (lists are covariant, type-system.md §10).
    pub(super) fn class_subtype_assignable(&self, from: &ConcreteType, to: &ConcreteType) -> bool {
        match (from, to) {
            (
                ConcreteType::Class {
                    symbol_id: child_id,
                    ..
                },
                ConcreteType::Class {
                    symbol_id: parent_id,
                    ..
                },
            ) => self.class_is_subclass_of(*child_id, *parent_id),
            (ConcreteType::Class { .. }, ConcreteType::Interface { .. }) => true,
            (ConcreteType::Array(from_element), ConcreteType::Array(to_element)) => {
                from_element == to_element
                    || self.class_subtype_assignable(from_element, to_element)
            }
            _ => false,
        }
    }

    /// Where to report a problem with a value inside a literal: the value
    /// itself, or the enclosing `fallback` when the value carries no position.
    pub(super) fn located_value(
        value: &SourceLocation,
        fallback: &SourceLocation,
    ) -> SourceLocation {
        if value.line == 0 {
            fallback.clone()
        } else {
            value.clone()
        }
    }

    /// The role of a value returned from the function being checked.
    pub(super) fn return_role(&self) -> AssignRole {
        AssignRole::Return {
            function: self
                .current_function
                .and_then(|id| self.symbol_table.get_symbol(id))
                .map(|s| s.name.clone())
                .unwrap_or_default(),
        }
    }

    /// The parameter names of the function or method `callee`, when known.
    pub(super) fn parameter_names(&self, callee: SymbolId) -> Vec<String> {
        self.param_names.get(&callee).cloned().unwrap_or_default()
    }
}
