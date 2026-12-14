//! Calls: dotted calls, plugin language helpers and their default
//! arguments, generic instance classes, signatures and named arguments.

use super::*;
use crate::ast::SourceLocation;
use crate::ast::{Class, Expression, Parameter, Program, Type, Value};
use crate::error::CompilerError;
use crate::hir::named_args::{match_arguments, CallArgument, CalleeParameters};

impl HirBuilder {
    /// The dotted name a call expression calls (`auth.login`,
    /// `auth.jwt.refresh`) and its arguments, for the call forms the parser
    /// produces for namespace calls.
    pub(super) fn dotted_call(expr: &Expression) -> Option<(String, &[Expression])> {
        fn chain(e: &Expression) -> Option<String> {
            match e {
                Expression::Variable(n) => Some(n.clone()),
                Expression::PropertyAccess {
                    object, property, ..
                } => Some(format!("{}.{}", chain(object)?, property)),
                _ => None,
            }
        }
        match expr {
            Expression::NamespaceCall {
                namespace,
                function,
                arguments,
                ..
            } => Some((format!("{namespace}.{function}"), arguments)),
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => Some((format!("{}.{}", chain(object)?, method), arguments)),
            Expression::StaticMethodCall {
                namespace,
                class_name,
                method,
                arguments,
                ..
            } => {
                let mut parts = namespace.clone();
                parts.push(class_name.clone());
                parts.push(method.clone());
                Some((parts.join("."), arguments))
            }
            _ => None,
        }
    }

    /// The same call expression with other arguments.
    pub(super) fn with_call_arguments(expr: &Expression, arguments: Vec<Expression>) -> Expression {
        let mut out = expr.clone();
        match &mut out {
            Expression::NamespaceCall { arguments: a, .. }
            | Expression::MethodCall { arguments: a, .. }
            | Expression::StaticMethodCall { arguments: a, .. } => *a = arguments,
            _ => {}
        }
        out
    }

    /// A plugin default (`LanguageHelperCall::param_defaults`) as an
    /// expression; `None` for a required parameter. Besides literals, a
    /// default may be a call with no arguments, `name()` or `ns.name()`,
    /// made where the argument is left out (frame.locale: the tag defaults
    /// to `locale.current()`, gap LOC-17).
    pub(super) fn plugin_default_expression(text: &str) -> Option<Expression> {
        let text = text.trim();
        if let Some(callee) = text.strip_suffix("()") {
            let parts: Vec<&str> = callee.split('.').collect();
            let is_name = |p: &str| {
                !p.is_empty()
                    && p.chars()
                        .next()
                        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                    && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            };
            if parts.iter().all(|p| is_name(p)) {
                return Some(match parts.as_slice() {
                    [name] => Expression::Call(name.to_string(), Vec::new()),
                    [namespace, function] => Expression::NamespaceCall {
                        namespace: namespace.to_string(),
                        function: function.to_string(),
                        arguments: Vec::new(),
                        location: SourceLocation::default(),
                    },
                    _ => Expression::Literal(Value::String(text.to_string())),
                });
            }
        }
        Some(match text {
            "" => return None,
            "[]" => Expression::Literal(Value::List(Vec::new())),
            "{}" => Expression::ObjectLiteral {
                fields: Vec::new(),
                location: SourceLocation::default(),
            },
            "true" => Expression::Literal(Value::Boolean(true)),
            "false" => Expression::Literal(Value::Boolean(false)),
            "none" => Expression::Literal(Value::None),
            _ if text.len() >= 2 && text.starts_with('"') && text.ends_with('"') => {
                Expression::Literal(Value::String(text[1..text.len() - 1].to_string()))
            }
            _ => match text.parse::<i64>() {
                Ok(n) => Expression::Literal(Value::Integer(n)),
                Err(_) => Expression::Literal(Value::String(text.to_string())),
            },
        })
    }

    /// A call to a plugin language function backed by an emitted helper,
    /// rewritten to the helper's positional argument list: the request
    /// argument (`req`) of a `request` function checked and dropped, named
    /// arguments matched to the helper's parameters, and left-out parameters
    /// given the plugin's defaults. `None` when `expr` is not such a call.
    pub(super) fn rewrite_language_helper_call(
        &self,
        expr: &Expression,
    ) -> Result<Option<Expression>, CompilerError> {
        let Some((name, arguments)) = Self::dotted_call(expr) else {
            return Ok(None);
        };
        let Some(call) = self.language_helper_calls.get(&name) else {
            return Ok(None);
        };
        let location = match expr {
            Expression::NamespaceCall { location, .. }
            | Expression::MethodCall { location, .. }
            | Expression::StaticMethodCall { location, .. } => location.clone(),
            _ => self.enclosing_statement_location(),
        };
        let mut arguments: Vec<Expression> = arguments.to_vec();
        if call.request {
            let first_is_req =
                matches!(arguments.first(), Some(Expression::Variable(v)) if v == "req");
            if !first_is_req {
                let takes_more = self
                    .named_arg_registry
                    .get(&call.helper)
                    .is_some_and(|sig| !sig.param_names.is_empty());
                let form = if takes_more {
                    format!("{name}(req, ...)")
                } else {
                    format!("{name}(req)")
                };
                return Err(CompilerError::semantic_error_with_code(
                    format!("{name} takes the request first: write {form}"),
                    Some(form),
                    Some(location),
                    "FUNC011",
                ));
            }
            arguments.remove(0);
        }
        // The helper's parameter names with the plugin's defaults: from the
        // helper when this file holds it, else from the manifest (the helper
        // is emitted in another module of the program).
        let from_manifest;
        let helper_sig = match self.named_arg_registry.get(&call.helper) {
            Some(sig) => sig,
            None if !call.param_names.is_empty() => {
                from_manifest = CallableSignature {
                    param_names: call.param_names.clone(),
                    param_defaults: vec![None; call.param_names.len()],
                };
                &from_manifest
            }
            // The helper is not emitted in this build: the resolver reports
            // the call (PLUGIN019).
            None => return Ok(Some(Self::with_call_arguments(expr, arguments))),
        };
        let sig = CallableSignature {
            param_names: helper_sig.param_names.clone(),
            param_defaults: helper_sig
                .param_names
                .iter()
                .enumerate()
                .map(|(i, _)| {
                    helper_sig.param_defaults[i].clone().or_else(|| {
                        call.param_defaults
                            .get(i)
                            .and_then(|d| Self::plugin_default_expression(d))
                    })
                })
                .collect(),
        };
        let ordered: Vec<Expression> = if Self::has_named_args(&arguments) {
            Self::resolve_named_args(&name, &sig, &arguments, &location)?
                .into_iter()
                .map(|e| match e {
                    Expression::NamedArgBinding { value, .. } => value.as_ref().clone(),
                    other => other.clone(),
                })
                .collect()
        } else {
            arguments
        };
        let mut ordered = ordered;
        // Trailing parameters the call leaves out take their defaults.
        while ordered.len() < sig.param_names.len() {
            match &sig.param_defaults[ordered.len()] {
                Some(default) => ordered.push(default.clone()),
                None => break,
            }
        }
        Ok(Some(Self::with_call_arguments(expr, ordered)))
    }

    /// Concrete class named by the plugin generic shorthand `base<args>`, if
    /// `base` is a plugin type with an `instance_class` template and the single
    /// type argument is a class or core type name.
    pub(super) fn generic_instance_class(&self, base: &Type, args: &[Type]) -> Option<String> {
        let Type::Object(base_name) = base else {
            return None;
        };
        let template = self.generic_instance_classes.get(base_name)?;
        let [arg] = args else {
            return None;
        };
        let arg_name = match arg {
            Type::Object(name) | Type::Class { name, .. } => name.clone(),
            Type::Integer => "integer".to_string(),
            Type::Number => "number".to_string(),
            Type::String => "string".to_string(),
            Type::Bytes => "bytes".to_string(),
            Type::Boolean => "boolean".to_string(),
            _ => return None,
        };
        Some(template.replace("{T}", &arg_name))
    }

    // =========================================================================
    // Named-argument resolution (FUNC008–FUNC011)
    // =========================================================================

    /// Pre-scan phase: walk the raw AST `Program` and populate `named_arg_registry`
    /// with all user-defined function signatures, constructor signatures, and method
    /// signatures.  This must be called before `build_hir` processes any expressions.
    pub(super) fn prescan_signatures(&mut self, program: &Program) {
        // Free functions from program.functions
        for func in &program.functions {
            self.register_function_signature(&func.name, &func.parameters);
        }

        // start function
        if let Some(start) = &program.start_function {
            self.register_function_signature("start", &start.parameters);
        }

        // Classes from program.classes
        for class in &program.classes {
            self.register_class_signatures(class);
        }
    }

    /// Register a free function's parameter list under its name.
    pub(super) fn register_function_signature(&mut self, name: &str, params: &[Parameter]) {
        self.named_arg_registry
            .insert(name.to_string(), CallableSignature::from_parameters(params));
    }

    /// Register a class constructor and all method signatures.
    pub(super) fn register_class_signatures(&mut self, class: &Class) {
        // Constructor is registered under the class name itself.
        if let Some(ctor) = class
            .constructor
            .as_ref()
            .or_else(|| self.automatic_constructors.get(&class.name))
        {
            let ctor = ctor.clone();
            let ctor = &ctor;
            self.named_arg_registry.insert(
                class.name.clone(),
                CallableSignature::from_parameters(&ctor.parameters),
            );
        }

        // Each method is registered under `ClassName::methodName`.
        for method in &class.methods {
            let key = format!("{}::{}", class.name, method.name);
            self.named_arg_registry
                .insert(key, CallableSignature::from_parameters(&method.parameters));
        }
    }

    /// Check whether `args` contains any `NamedArgBinding` expressions.
    pub(super) fn has_named_args(args: &[Expression]) -> bool {
        args.iter()
            .any(|a| matches!(a, Expression::NamedArgBinding { .. }))
    }

    /// Resolve a mix of positional and named arguments into canonical positional
    /// order, enforcing FUNC008–FUNC011.
    ///
    /// # Arguments
    /// * `callee` — human-readable name of the callee for error messages
    /// * `sig`    — ordered parameter names of the callee
    /// * `args`   — raw argument list from the AST (may contain NamedArgBinding nodes)
    /// * `location` — source location for error reporting
    pub(super) fn resolve_named_args<'a>(
        callee: &str,
        sig: &'a CallableSignature,
        args: &'a [Expression],
        location: &SourceLocation,
    ) -> Result<Vec<&'a Expression>, CompilerError> {
        let call_arguments: Vec<CallArgument<'_>> = args
            .iter()
            .map(|arg| match arg {
                Expression::NamedArgBinding {
                    label,
                    location: arg_location,
                    ..
                } => CallArgument {
                    label: Some(label.as_str()),
                    location: arg_location,
                },
                _ => CallArgument {
                    label: None,
                    location,
                },
            })
            .collect();
        let has_default: Vec<bool> = sig.param_defaults.iter().map(Option::is_some).collect();
        let slots = match_arguments(
            callee,
            &CalleeParameters {
                names: &sig.param_names,
                has_default: &has_default,
            },
            &call_arguments,
            location,
        )?;

        // A parameter the call leaves out takes its default; trailing ones
        // are dropped so the type checker appends the typed default.
        let used = slots.iter().rposition(Option::is_some).map_or(0, |i| i + 1);
        let mut result = Vec::with_capacity(used);
        for (i, slot) in slots.iter().take(used).enumerate() {
            match (slot, &sig.param_defaults[i]) {
                (Some(arg_index), _) => result.push(&args[*arg_index]),
                (None, Some(default)) => result.push(default),
                (None, None) => unreachable!(
                    "invariant: match_arguments rejects an uncovered required parameter"
                ),
            }
        }
        Ok(result)
    }

    /// Build HIR expressions from a raw argument list, resolving named arguments
    /// to positional order when the signature is known.
    ///
    /// When the signature is `None` (unknown callee — e.g., an imported function or
    /// a built-in), named arguments are not allowed and we emit a FUNC008 error if
    /// any are present.
    pub(super) fn build_call_args(
        &mut self,
        callee: &str,
        args: &[Expression],
        location: &SourceLocation,
    ) -> Result<Vec<HirExpression>, CompilerError> {
        if !Self::has_named_args(args) {
            // Fast path: no named args; build directly.
            return args
                .iter()
                .map(|a| self.build_expression(a))
                .collect::<Result<Vec<_>, _>>();
        }

        // Look up the callee's signature.
        let sig = self.named_arg_registry.get(callee).cloned();
        match sig {
            None => {
                // Unknown callee — named args not supported (FUNC008).
                Err(CompilerError::semantic_error_with_code(
                    format!(
                        "named arguments are not supported for unknown or built-in \
                         function `{}`; only user-defined functions with known parameter lists \
                         support named arguments",
                        callee
                    ),
                    Some("Remove the named argument labels".to_string()),
                    Some(location.clone()),
                    "FUNC008",
                ))
            }
            Some(sig_owned) => {
                // Resolve to positional order.
                let ordered = Self::resolve_named_args(callee, &sig_owned, args, location)?;
                // Now build each expression in canonical order.
                ordered
                    .iter()
                    .map(|expr| {
                        // Unwrap NamedArgBinding to get the inner value expression.
                        let inner = if let Expression::NamedArgBinding { value, .. } = expr {
                            value.as_ref()
                        } else {
                            *expr
                        };
                        self.build_expression(inner)
                    })
                    .collect::<Result<Vec<_>, _>>()
            }
        }
    }

    // =========================================================================
    // Automatic constructor (decision 2.10, CLS-01..03)
    // =========================================================================
}
