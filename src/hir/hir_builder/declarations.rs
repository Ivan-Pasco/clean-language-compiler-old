//! Functions, external functions, classes, fields, constructors, methods,
//! capabilities, parameters and types.

use super::*;
use crate::ast::SourceLocation;
use crate::ast::{Class, Constructor, Function, ListBehavior, Parameter, Type};
use crate::error::CompilerError;

impl HirBuilder {
    /// Convert AST function to HIR function
    pub(super) fn build_function(&mut self, func: &Function) -> Result<HirFunction, CompilerError> {
        let mut parameters = func
            .parameters
            .iter()
            .map(|param| self.build_parameter(param))
            .collect::<Result<Vec<_>, _>>()?;
        // A parameter without a location of its own is reported at its
        // function (compiler-old #158).
        Self::locate_parameters(&mut parameters, func.location.as_ref());

        let return_type = if func.return_type == Type::Void {
            None
        } else {
            Some(self.build_type(&func.return_type)?)
        };

        let outer_return = self.current_return_type.replace(func.return_type.clone());
        let body = self.build_block(&func.body);
        self.current_return_type = outer_return;
        let body = body?;

        Ok(HirFunction {
            name: func.name.clone(),
            parameters,
            return_type,
            body,
            is_start: func.name == "start",
            is_private: func.visibility == crate::ast::Visibility::Private,
            owner_screen: None, // Set to Some(screen_name) when building screen functions
            location: func.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST external function to HIR external function
    pub(super) fn build_external_function(
        &mut self,
        ext: &crate::ast::ExternalFunction,
    ) -> Result<HirExternalFunction, CompilerError> {
        let mut parameters = ext
            .parameters
            .iter()
            .map(|param| self.build_parameter(param))
            .collect::<Result<Vec<_>, _>>()?;
        // A parameter without a location of its own is reported at its
        // function (compiler-old #158).
        Self::locate_parameters(&mut parameters, ext.location.as_ref());

        let return_type = self.build_type(&ext.return_type)?;

        Ok(HirExternalFunction {
            name: ext.name.clone(),
            parameters,
            return_type,
            module: ext.module.clone(),
            location: ext.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST class to HIR class
    pub(super) fn build_class(&mut self, class: &Class) -> Result<HirClass, CompilerError> {
        // Field initializers and `always:` conditions carry no position of
        // their own; they report at the class declaration.
        let outer_location = self.statement_location.clone();
        if let Some(loc) = class
            .location
            .as_ref()
            .filter(|loc| loc.line > 0 && !loc.file.starts_with('<'))
        {
            self.statement_location = Some(loc.clone());
        }
        let result = self.build_class_inner(class);
        self.statement_location = outer_location;
        result
    }

    pub(super) fn build_class_inner(&mut self, class: &Class) -> Result<HirClass, CompilerError> {
        let class_location = class.location.clone().unwrap_or_default();
        let fields = class
            .fields
            .iter()
            .map(|field| self.build_field(field, &class_location))
            .collect::<Result<Vec<_>, _>>()?;

        let constructor = if let Some(ctor) = &class.constructor {
            self.check_constructor_sets_fields(class, ctor)?;
            Some(self.build_constructor(ctor, &class.fields)?)
        } else if let Some(ctor) = self.automatic_constructors.get(&class.name).cloned() {
            // The automatic constructor stores its own fields and hands the
            // parent's to the parent's automatic constructor, which may
            // set private fields the child cannot reach.
            let mut constructor = self.build_constructor(&ctor, &class.fields)?;
            let own = class.fields.iter().filter(|f| !f.is_static).count();
            let inherited = ctor.parameters.len() - own;
            if class.base_class.is_some() && inherited > 0 {
                let location = constructor.location.clone();
                let arguments = ctor.parameters[..inherited]
                    .iter()
                    .map(|p| HirExpression::Variable {
                        name: p.name.clone(),
                        location: location.clone(),
                    })
                    .collect();
                constructor.body.statements.insert(
                    0,
                    HirStatement::Expression {
                        expression: HirExpression::BaseCall {
                            arguments,
                            location: location.clone(),
                        },
                        location,
                    },
                );
            }
            constructor.is_automatic = true;
            Some(constructor)
        } else {
            None
        };

        let methods = class
            .methods
            .iter()
            .map(|method| self.build_method(method))
            .collect::<Result<Vec<_>, _>>()?;

        // Build class always: block expressions
        let invariants = class
            .invariants
            .iter()
            .map(|invariant| -> Result<_, CompilerError> {
                Ok(crate::ast::SourcedCondition {
                    condition: self.build_expression(&invariant.condition)?,
                    text: invariant.text.clone(),
                    line: invariant.line,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;

        Ok(HirClass {
            name: class.name.clone(),
            // Populate generic type parameters from the AST class definition
            type_parameters: class.type_parameters.clone(),
            parent: class.base_class.clone(),
            fields,
            constructor,
            methods,
            invariants,
            capabilities: class.capabilities.clone(),
            location: class.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST field to HIR field
    pub(super) fn build_field(
        &mut self,
        field: &crate::ast::Field,
        location: &SourceLocation,
    ) -> Result<HirField, CompilerError> {
        self.check_not_constant_name(&field.name, "Field", Some(location.clone()))?;
        let field_type = self.build_type(&field.type_)?;
        let list_behavior = list_behavior_of(&field.type_);
        let initializer = match &field.default_value {
            Some(init) => Some(self.build_expression(init)?),
            // A behavior modifier lives in the list's header, so the field
            // needs a list from construction on: it starts empty.
            None if list_behavior != ListBehavior::Default => Some(HirExpression::Array {
                elements: Vec::new(),
                element_type: HirType::Void,
                location: location.clone(),
            }),
            None => None,
        };

        Ok(HirField {
            name: field.name.clone(),
            field_type,
            initializer,
            is_private: field.visibility == crate::ast::Visibility::Private,
            list_behavior,
            location: location.clone(),
        })
    }

    /// Convert AST constructor to HIR constructor
    pub(super) fn build_constructor(
        &mut self,
        ctor: &Constructor,
        class_fields: &[crate::ast::Field],
    ) -> Result<HirConstructor, CompilerError> {
        let mut parameters = ctor
            .parameters
            .iter()
            .map(|param| self.build_parameter(param))
            .collect::<Result<Vec<_>, _>>()?;
        // A parameter without a location of its own is reported at its
        // function (compiler-old #158).
        Self::locate_parameters(&mut parameters, ctor.location.as_ref());

        let mut body = self.build_block(&ctor.body)?;

        // A constructor without a body stores each parameter named like a
        // field in that field (15-classes-and-objects.md:
        // `constructor(integer x, integer y)`).
        let stores_parameters = ctor.body.is_empty();
        if stores_parameters {
            let mut auto_assignments = Vec::new();

            for param in &ctor.parameters {
                // Check if there's a field with matching name
                if let Some(_field) = class_fields.iter().find(|f| f.name == param.name) {
                    // Generate: this.field = parameter (the parameter shadows
                    // the field by name)
                    let assignment = HirStatement::Assignment {
                        target: HirLValue::FieldAccess {
                            object: Box::new(HirExpression::Variable {
                                name: "this".to_string(),
                                location: SourceLocation::default(),
                            }),
                            field: param.name.clone(),
                            location: SourceLocation::default(),
                        },
                        value: HirExpression::Variable {
                            name: param.name.clone(),
                            location: SourceLocation::default(),
                        },
                        location: SourceLocation::default(),
                    };
                    auto_assignments.push(assignment);
                }
            }

            body.statements = auto_assignments;
        }

        Ok(HirConstructor {
            parameters,
            body,
            stores_parameters,
            is_automatic: false,
            location: ctor.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST method to HIR method  
    pub(super) fn build_method(&mut self, method: &Function) -> Result<HirMethod, CompilerError> {
        let mut parameters = method
            .parameters
            .iter()
            .map(|param| self.build_parameter(param))
            .collect::<Result<Vec<_>, _>>()?;
        // A parameter without a location of its own is reported at its
        // function (compiler-old #158).
        Self::locate_parameters(&mut parameters, method.location.as_ref());

        let return_type = self.build_type(&method.return_type)?;
        let outer_return = self.current_return_type.replace(method.return_type.clone());
        let body = self.build_block(&method.body);
        self.current_return_type = outer_return;
        let body = body?;

        Ok(HirMethod {
            name: method.name.clone(),
            parameters,
            return_type,
            body,
            is_private: method.visibility == crate::ast::Visibility::Private,
            location: method.location.clone().unwrap_or_default(),
        })
    }

    /// Convert AST capability declaration to HIR capability.
    /// See Clean Language Specification §Capabilities and grammar.ebnf §6.4a.
    pub(super) fn build_capability(
        &mut self,
        cap: &crate::ast::Capability,
    ) -> Result<HirCapability, CompilerError> {
        let mut methods = Vec::with_capacity(cap.methods.len());
        for m in &cap.methods {
            let parameters = m
                .parameters
                .iter()
                .map(|p| self.build_parameter(p))
                .collect::<Result<Vec<_>, _>>()?;
            let return_type = self.build_type(&m.return_type)?;
            let default_body = if let Some(body) = &m.default_body {
                Some(self.build_block(body)?)
            } else {
                None
            };
            methods.push(HirCapabilityMethod {
                name: m.name.clone(),
                parameters,
                return_type,
                default_body,
                location: m.location.clone().unwrap_or_default(),
            });
        }
        Ok(HirCapability {
            name: cap.name.clone(),
            methods,
            location: cap.location.clone().unwrap_or_default(),
        })
    }

    /// Give every parameter without a location of its own the location of
    /// the function, constructor or method that declares it.
    pub(super) fn locate_parameters(
        parameters: &mut [HirParameter],
        owner: Option<&SourceLocation>,
    ) {
        let Some(owner) = owner else {
            return;
        };
        for parameter in parameters {
            if parameter.location == SourceLocation::default() {
                parameter.location = owner.clone();
            }
        }
    }

    /// Convert AST parameter to HIR parameter
    pub(super) fn build_parameter(
        &mut self,
        param: &Parameter,
    ) -> Result<HirParameter, CompilerError> {
        self.check_not_constant_name(&param.name, "Parameter", self.statement_location.clone())?;
        let param_type = self.build_type(&param.type_)?;
        let default_value = if let Some(default_expr) = &param.default_value {
            Some(self.build_expression(default_expr)?)
        } else {
            None
        };

        // A parameter has no location of its own; errors about its default
        // value point at the value (`integer a = "x"`).
        let location = param.default_location.clone().unwrap_or_default();
        Ok(HirParameter {
            name: param.name.clone(),
            param_type,
            list_behavior: list_behavior_of(&param.type_),
            default_value,
            location,
        })
    }

    /// Convert AST type to HIR type
    /// Parse a type written as Clean source (`"string"`, `"integer:64"`,
    /// `"list<Item>"`, `"RequestAuth"`) into a `HirType`, with the same rules
    /// as a type annotation in a source file. Plugin manifests declare the
    /// field types of their `types` this way.
    pub fn type_from_source(source: &str) -> Result<HirType, CompilerError> {
        let source = source.trim();
        let invalid = |reason: String| {
            CompilerError::syntax_error(
                format!("'{source}' is not a valid type ({reason})"),
                Some("Write the type as it appears in a Clean declaration, such as `string`, `string?`, `integer:64`, `list<Item>` or a class name".to_string()),
                None,
            )
        };
        let ast_type = crate::parser::specification_parser::parse_type_source(source)
            .map_err(|e| invalid(e.message().to_string()))?;
        HirBuilder::new().build_type(&ast_type)
    }

    pub(super) fn build_type(&mut self, ast_type: &Type) -> Result<HirType, CompilerError> {
        match ast_type {
            Type::Boolean => Ok(HirType::Boolean),
            Type::Integer => Ok(HirType::Integer),
            Type::Number => Ok(HirType::Number),
            Type::String => Ok(HirType::String),
            Type::Bytes => Ok(HirType::Bytes),
            Type::Void => Ok(HirType::Void),
            Type::IntegerSized { bits, unsigned } => match (bits, unsigned) {
                (8, false) => Ok(HirType::Integer8),
                (8, true) => Ok(HirType::Integer8u),
                (16, false) => Ok(HirType::Integer16),
                (16, true) => Ok(HirType::Integer16u),
                (32, false) => Ok(HirType::Integer32),
                (32, true) => Ok(HirType::Integer32u),
                (64, false) => Ok(HirType::Integer64),
                (64, true) => Ok(HirType::Integer64u),
                _ => Err(CompilerError::syntax_error(
                    format!("Unsupported integer size: {bits} bits, unsigned: {unsigned}"),
                    Some("Only 8, 16, 32, and 64 bit integers are supported".to_string()),
                    None,
                )),
            },
            Type::NumberSized { bits } => match bits {
                32 => Ok(HirType::Number32),
                64 => Ok(HirType::Number64),
                _ => Err(CompilerError::syntax_error(
                    format!("Unsupported number size: {bits} bits"),
                    Some("Only 32 and 64 bit numbers are supported".to_string()),
                    None,
                )),
            },
            Type::List(inner, _behavior) => {
                // Behaviour is carried separately on `HirStatement::VariableDeclaration`
                // (set when the var-decl path lowers the AST type). HirType itself
                // is intentionally behaviour-free so list values flowing through the
                // type system don't need to track it everywhere.
                let inner_type = self.build_type(inner)?;
                Ok(HirType::List(Box::new(inner_type)))
            }
            Type::Matrix(inner) => {
                let inner_type = self.build_type(inner)?;
                Ok(HirType::Matrix(Box::new(inner_type)))
            }
            Type::Pairs(key_type, value_type) => {
                let key_hir_type = self.build_type(key_type)?;
                let value_hir_type = self.build_type(value_type)?;
                Ok(HirType::Pairs(
                    Box::new(key_hir_type),
                    Box::new(value_hir_type),
                ))
            }
            // The built-in `bytes` type named by a plugin
            // (`_type_class_ref(ctx, "bytes")`, decision TYP-02).
            Type::Object(name) if name == "bytes" => Ok(HirType::Bytes),
            Type::Object(name) | Type::Class { name, .. } => Ok(HirType::Named {
                name: name.clone(),
                location: SourceLocation::default(),
            }),
            Type::Generic(base, args) if self.generic_instance_class(base, args).is_some() => {
                Ok(HirType::Named {
                    name: self.generic_instance_class(base, args).unwrap_or_default(),
                    location: SourceLocation::default(),
                })
            }
            Type::Nullable(inner) => {
                // Spec 04-type-system.md §"Nullable Types": only `T?` holds
                // none; every plain type rejects it (type-system.md §8). The
                // type checker tells `T?` from `T` by this wrapper. `T?`
                // shares the WASM representation of `T` (none is the zero
                // value / null pointer, which `!`, `default` and `== none`
                // test). `any` already holds none, so `any?` is `any`.
                let inner = self.build_type(inner)?;
                match inner {
                    HirType::Any | HirType::Optional(_) | HirType::Inferred { .. } => Ok(inner),
                    inner => Ok(HirType::Optional(Box::new(inner))),
                }
            }
            Type::None => {
                // `none` is the type of the `null` literal. It shares
                // representation with Any (both are pointer-shaped at
                // WASM level; the compiler skips full checking).
                Ok(HirType::Any)
            }
            Type::Any => {
                // 'any' is the top type — compatible with all other types.
                // Map to HirType::Any so the type checker accepts it everywhere,
                // and so HirValidator::validate_type does not reject it as an
                // unknown Named type (it falls through to the _ arm → valid).
                Ok(HirType::Any)
            }
            Type::Handler => Ok(HirType::Handler),
            // `Name<...>` that is neither a built-in container nor a result
            // type a loaded library declares. Angle brackets belong to those
            // only (grammar.ebnf, design.md Rule 6c), so no class has this
            // name and the validator reports it as SEM009.
            Type::Generic(..) => Ok(HirType::Named {
                name: ast_type.to_string(),
                location: SourceLocation::default(),
            }),
            Type::TypeParameter(_) => Err(CompilerError::syntax_error(
                format!("Type '{}' is not supported here", ast_type),
                None,
                self.statement_location.clone(),
            )),
        }
    }
}
