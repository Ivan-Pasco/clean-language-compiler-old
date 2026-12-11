//! `ClassName.fromData(value)` — a whole object out of an `any` in one step
//! (type-system.md "Whole objects: `fromData`", TYP-18 / CLS-10).
//!
//! Every class whose `fromData` a program calls gets a function
//! `__from_data_ClassName(value: any, path: string) -> ClassName`, written
//! here as type-checked code and lowered like any other function:
//!
//! ```text
//! value <check> pairs, at path
//! ClassName result = <instance, no constructor>
//! for every field (parent fields first):
//!     any f = value.get("field")
//!     string p = path.field
//!     T? field: if f is none → result.field = none, else result.field = convert(f)
//!     T field:  f <present> at p; result.field = convert(f)
//! return result
//! ```
//!
//! `convert` is the `asX()` rule for a core type (no parsing), the value
//! itself for `any`, the field class's own `fromData` for a class, and an
//! element-by-element loop for a list. The first field that does not
//! convert fails the call with `RUN021`, its message naming the path:
//! `tags[2]: expected string, got integer`, `address.zip: missing`.
//! The constructor does not run; keys the class does not declare are
//! ignored. The class's `always:` invariants are checked on the finished
//! object before it is returned (TYP-18).

use super::*;
use crate::typechecker::tast::{
    TastBlock, TastExpression, TastExpressionKind, TastFunction, TastLiteral, TastParameter,
    TastStatement, NARROW_METHOD, OPTIONAL_BOX, TYPE_TEST_METHOD,
};

/// The method that raises "<path>: expected T, got <tag>" unless an `any`
/// passes `is T`: `value.<check>("T", path)`.
pub(crate) const CHECK_METHOD: &str = "<check>";
/// The method that raises "<path>: missing" when an `any` is none:
/// `value.<present>(path)`.
pub(crate) const PRESENT_METHOD: &str = "<present>";
/// The call that allocates an instance of its result's class and writes its
/// header, without running a constructor.
pub(crate) const ALLOC_CALL: &str = "<alloc>";

const VALUE_PARAM: &str = "__fd_value";
const PATH_PARAM: &str = "__fd_path";
pub(crate) const RESULT_LOCAL: &str = "__fd_result";

/// Builds the type-checked body of one `__from_data_` function.
struct Writer {
    counter: usize,
    /// Class names by symbol, for the `fromData` of a field's class.
    class_names: HashMap<SymbolId, String>,
    location: SourceLocation,
    unsupported: Vec<String>,
}

impl Writer {
    fn expr(&self, kind: TastExpressionKind, expr_type: ConcreteType) -> TastExpression {
        TastExpression {
            kind,
            expr_type,
            location: self.location.clone(),
        }
    }

    fn var(&self, name: &str, expr_type: ConcreteType) -> TastExpression {
        self.expr(
            TastExpressionKind::Variable {
                symbol_id: SymbolId(0),
                name: name.to_string(),
            },
            expr_type,
        )
    }

    fn text(&self, value: &str) -> TastExpression {
        self.expr(
            TastExpressionKind::Literal {
                value: TastLiteral::String(value.to_string()),
            },
            ConcreteType::String,
        )
    }

    fn method(
        &self,
        receiver: TastExpression,
        method: &str,
        arguments: Vec<TastExpression>,
        expr_type: ConcreteType,
    ) -> TastExpression {
        self.expr(
            TastExpressionKind::MethodCall {
                receiver: Box::new(receiver),
                method_name: method.to_string(),
                method_symbol: SymbolId(0),
                arguments,
                type_args: Vec::new(),
            },
            expr_type,
        )
    }

    fn call(
        &self,
        function: &str,
        arguments: Vec<TastExpression>,
        expr_type: ConcreteType,
    ) -> TastExpression {
        self.expr(
            TastExpressionKind::FunctionCall {
                function: Box::new(self.var(function, ConcreteType::Unknown)),
                arguments,
                type_args: Vec::new(),
            },
            expr_type,
        )
    }

    fn statement(&self, expression: TastExpression) -> TastStatement {
        TastStatement::Expression {
            expression,
            location: self.location.clone(),
        }
    }

    fn declare(&self, name: &str, var_type: ConcreteType, value: TastExpression) -> TastStatement {
        TastStatement::VariableDeclaration {
            symbol_id: SymbolId(0),
            name: name.to_string(),
            var_type,
            initializer: Some(value),
            is_mutable: true,
            location: self.location.clone(),
        }
    }

    fn block(&self, statements: Vec<TastStatement>) -> TastBlock {
        TastBlock {
            statements,
            scope_id: crate::resolver::symbol_table::ScopeId(0),
            return_type: ConcreteType::Undefined,
            location: self.location.clone(),
        }
    }

    fn fresh(&mut self, stem: &str) -> String {
        self.counter += 1;
        format!("__fd_{}_{}", stem, self.counter)
    }

    /// `value.<check>("T", path)`: fails unless the value passes `is T`.
    fn check(
        &self,
        value: &TastExpression,
        type_name: &str,
        path: &TastExpression,
    ) -> TastStatement {
        self.statement(self.method(
            value.clone(),
            CHECK_METHOD,
            vec![self.text(type_name), path.clone()],
            ConcreteType::Boolean,
        ))
    }

    /// The value of `value` (an `any`) converted to `target`; checks and
    /// loops it needs first are appended to `out`. `path` names the value
    /// in a failure message.
    fn convert(
        &mut self,
        value: TastExpression,
        path: TastExpression,
        target: &ConcreteType,
        out: &mut Vec<TastStatement>,
        field: &str,
    ) -> TastExpression {
        let core = match target {
            ConcreteType::Integer => Some("integer"),
            t if t.is_integer64() => Some("integer"),
            ConcreteType::Number => Some("number"),
            ConcreteType::String => Some("string"),
            ConcreteType::Boolean => Some("boolean"),
            _ => None,
        };
        if let Some(type_name) = core {
            out.push(self.check(&value, type_name, &path));
            return self.method(value, NARROW_METHOD, Vec::new(), target.clone());
        }
        match target {
            ConcreteType::Any => value,
            ConcreteType::Class { symbol_id, .. } => self.expr(
                TastExpressionKind::StaticMethodCall {
                    class_name: self.class_names.get(symbol_id).cloned().unwrap_or_default(),
                    method_name: "fromData".to_string(),
                    method_symbol: SymbolId(0),
                    arguments: vec![value, path],
                    type_args: Vec::new(),
                },
                target.clone(),
            ),
            // A pairs map of plain values: converted value by value.
            ConcreteType::Pairs(key, element)
                if matches!(**key, ConcreteType::String)
                    && (element.is_integer64()
                        || matches!(
                            **element,
                            ConcreteType::Integer
                                | ConcreteType::Number
                                | ConcreteType::String
                                | ConcreteType::Boolean
                                | ConcreteType::Any
                        )) =>
            {
                out.push(self.check(&value, "pairs", &path));
                self.method(value, NARROW_METHOD, Vec::new(), target.clone())
            }
            // A list of optional primitives: converted element by element
            // by the `any` conversion.
            ConcreteType::Array(element) if element.optional_primitive().is_some() => {
                out.push(self.check(&value, "list", &path));
                self.method(value, NARROW_METHOD, Vec::new(), target.clone())
            }
            // Any other list: element by element, each with its index in
            // the path.
            ConcreteType::Array(element) => {
                out.push(self.check(&value, "list", &path));
                let items = self.fresh("items");
                let index = self.fresh("index");
                let item = self.fresh("item");
                let item_path = self.fresh("item_path");
                out.push(self.declare(
                    &items,
                    target.clone(),
                    self.expr(
                        TastExpressionKind::ArrayLiteral {
                            elements: Vec::new(),
                            element_type: (**element).clone(),
                        },
                        target.clone(),
                    ),
                ));
                out.push(self.declare(
                    &index,
                    ConcreteType::Integer,
                    self.expr(
                        TastExpressionKind::Literal {
                            value: TastLiteral::Integer(0),
                        },
                        ConcreteType::Integer,
                    ),
                ));
                let mut body = vec![self.declare(
                    &item_path,
                    ConcreteType::String,
                    self.call(
                        crate::stdlib::json_class::PATH_INDEX,
                        vec![path.clone(), self.var(&index, ConcreteType::Integer)],
                        ConcreteType::String,
                    ),
                )];
                let converted = self.convert(
                    self.var(&item, ConcreteType::Any),
                    self.var(&item_path, ConcreteType::String),
                    element,
                    &mut body,
                    field,
                );
                body.push(self.statement(self.method(
                    self.var(&items, target.clone()),
                    "add",
                    vec![converted],
                    ConcreteType::Undefined,
                )));
                body.push(TastStatement::Assignment {
                    target: self.var(&index, ConcreteType::Integer),
                    value: self.expr(
                        TastExpressionKind::BinaryOperation {
                            operator: crate::typechecker::tast::BinaryOperator::Add,
                            left: Box::new(self.var(&index, ConcreteType::Integer)),
                            right: Box::new(self.expr(
                                TastExpressionKind::Literal {
                                    value: TastLiteral::Integer(1),
                                },
                                ConcreteType::Integer,
                            )),
                        },
                        ConcreteType::Integer,
                    ),
                    location: self.location.clone(),
                });
                out.push(TastStatement::For {
                    iterator: SymbolId(0),
                    iterator_name: item,
                    iterable: self.method(
                        value,
                        NARROW_METHOD,
                        Vec::new(),
                        ConcreteType::Array(Box::new(ConcreteType::Any)),
                    ),
                    body: self.block(body),
                    location: self.location.clone(),
                });
                self.var(&items, target.clone())
            }
            other => {
                self.unsupported
                    .push(format!("'{}' of type {}", field, other));
                value
            }
        }
    }
}

impl MirBuilder {
    /// The function of `ClassName.fromData`, registered (and queued to be
    /// built) on first use.
    pub(super) fn class_from_data_symbol(&mut self, class_name: &str) -> SymbolId {
        if let Some(symbol) = self.from_data_ids.get(class_name) {
            return *symbol;
        }
        let symbol = SymbolId(self.next_serializer_symbol_id);
        self.next_serializer_symbol_id += 1;
        self.from_data_ids.insert(class_name.to_string(), symbol);
        self.from_data_pending.push(class_name.to_string());
        symbol
    }

    /// Lower `ClassName.fromData(value [, path])`.
    pub(super) fn build_from_data_call(
        &mut self,
        context: &mut FunctionBuildContext,
        class_name: &str,
        arguments: &[TastExpression],
        result_type: &ConcreteType,
        location: &SourceLocation,
    ) -> Result<ValueId, Vec<CompilerError>> {
        let value = &arguments[0];
        let mut value_id = self.build_expression(context, value)?;
        if !matches!(value.expr_type, ConcreteType::Any) {
            value_id = self.emit_box_any(context, value_id, &value.expr_type, location);
        }
        let path = match arguments.get(1) {
            Some(path) => MirOperand::Value(self.build_expression(context, path)?),
            None => MirOperand::Constant(MirConstant::String(self.get_string_index(String::new()))),
        };
        let symbol = self.class_from_data_symbol(class_name);
        let result = ValueId(context.function.next_value_id);
        context.function.next_value_id += 1;
        let result_mir_type = self.convert_concrete_type(result_type);
        self.register_temp_local(context, result, result_mir_type, location.clone());
        self.add_instruction(
            context,
            MirInstruction {
                dest: Some(result),
                operation: MirOperation::Call {
                    function: MirOperand::Function(symbol),
                    arguments: vec![MirOperand::Value(value_id), path],
                },
                location: location.clone(),
            },
        );
        Ok(result)
    }

    /// `value.<check>("T", path)` and `value.<present>(path)` on an `any`.
    pub(super) fn build_from_data_check(
        &mut self,
        context: &mut FunctionBuildContext,
        receiver_id: ValueId,
        method_name: &str,
        arguments: &[TastExpression],
        location: &SourceLocation,
    ) -> Result<Option<ValueId>, Vec<CompilerError>> {
        if method_name == CHECK_METHOD {
            let type_name = match arguments.first().map(|a| &a.kind) {
                Some(TastExpressionKind::Literal {
                    value: TastLiteral::String(name),
                }) => name.clone(),
                _ => String::new(),
            };
            let path = self.build_expression(context, &arguments[1])?;
            return Ok(Some(self.emit_any_expect(
                context,
                receiver_id,
                &type_name,
                MirOperand::Value(path),
                location,
            )));
        }
        if method_name == PRESENT_METHOD {
            let path = self.build_expression(context, &arguments[0])?;
            let none = self.emit_any_type_test(context, receiver_id, "none", location);
            let present = ValueId(context.function.next_value_id);
            context.function.next_value_id += 1;
            self.register_temp_local(context, present, MirType::Bool, location.clone());
            self.add_instruction(
                context,
                MirInstruction {
                    dest: Some(present),
                    operation: MirOperation::BinaryOp {
                        op: MirBinaryOp::Eq,
                        left: MirOperand::Value(none),
                        right: MirOperand::Constant(MirConstant::Integer(0)),
                    },
                    location: location.clone(),
                },
            );
            return Ok(Some(self.emit_named_call(
                context,
                crate::stdlib::json_class::ANY_MISSING_AT,
                vec![MirOperand::Value(present), MirOperand::Value(path)],
                MirType::I32,
                location,
            )));
        }
        Ok(None)
    }

    /// Build every queued `__from_data_` function (a class field's class is
    /// queued while its owner is built).
    pub(super) fn build_pending_from_data(
        &mut self,
        mir_program: &mut MirProgram,
        errors: &mut Vec<CompilerError>,
    ) {
        while let Some(class_name) = self.from_data_pending.pop() {
            let Some(class) = self
                .all_classes
                .iter()
                .find(|c| c.name == class_name)
                .cloned()
            else {
                continue;
            };
            let symbol = self.from_data_ids[&class_name];
            let all_classes = self.all_classes.clone();
            let location = class.location.clone();
            let class_type = ConcreteType::Class {
                symbol_id: class.symbol_id,
                type_args: Vec::new(),
            };
            let mut writer = Writer {
                counter: 0,
                class_names: all_classes
                    .iter()
                    .map(|c| (c.symbol_id, c.name.clone()))
                    .collect(),
                location: location.clone(),
                unsupported: Vec::new(),
            };
            let value = writer.var(VALUE_PARAM, ConcreteType::Any);
            let path = writer.var(PATH_PARAM, ConcreteType::String);
            let result = writer.var(RESULT_LOCAL, class_type.clone());
            let mut body = vec![
                writer.check(&value, "pairs", &path),
                writer.declare(
                    RESULT_LOCAL,
                    class_type.clone(),
                    writer.call(ALLOC_CALL, Vec::new(), class_type.clone()),
                ),
            ];
            let fields: Vec<crate::typechecker::tast::TastField> = self
                .collect_serializer_fields(&class, &all_classes)
                .into_iter()
                .filter(|field| !field.is_static)
                .cloned()
                .collect();
            for field in &fields {
                let member = writer.fresh("member");
                let member_path = writer.fresh("path");
                body.push(writer.declare(
                    &member,
                    ConcreteType::Any,
                    writer.method(
                        value.clone(),
                        "get",
                        vec![writer.text(&field.name)],
                        ConcreteType::Any,
                    ),
                ));
                body.push(writer.declare(
                    &member_path,
                    ConcreteType::String,
                    writer.call(
                        crate::stdlib::json_class::PATH_FIELD,
                        vec![path.clone(), writer.text(&field.name)],
                        ConcreteType::String,
                    ),
                ));
                let member_value = writer.var(&member, ConcreteType::Any);
                let member_path = writer.var(&member_path, ConcreteType::String);
                let target = writer.expr(
                    TastExpressionKind::PropertyAccess {
                        object: Box::new(result.clone()),
                        property_name: field.name.clone(),
                        property_symbol: field.symbol_id,
                    },
                    field.field_type.clone(),
                );
                let assign = |value: TastExpression| TastStatement::Assignment {
                    target: target.clone(),
                    value,
                    location: location.clone(),
                };
                // A `T?` of a pointer type is erased to `T` before the MIR
                // (erase_optional.rs); the declared type keeps the `?`.
                let declared_optional = matches!(
                    self.symbol_table
                        .get_symbol(field.symbol_id)
                        .map(|s| &s.kind),
                    Some(crate::resolver::SymbolKind::Field {
                        field_type: crate::hir::HirType::Optional(_),
                        ..
                    })
                );
                let field_type = match &field.field_type {
                    ConcreteType::Optional(_) => field.field_type.clone(),
                    plain if declared_optional => ConcreteType::Optional(Box::new(plain.clone())),
                    plain => plain.clone(),
                };
                match &field_type {
                    ConcreteType::Optional(inner) => {
                        let mut present = Vec::new();
                        let mut converted = writer.convert(
                            member_value.clone(),
                            member_path,
                            inner,
                            &mut present,
                            &field.name,
                        );
                        if field.field_type.optional_primitive().is_some() {
                            converted = writer.call(
                                OPTIONAL_BOX,
                                vec![converted],
                                field.field_type.clone(),
                            );
                        }
                        present.push(assign(converted));
                        let none = writer.expr(
                            TastExpressionKind::Literal {
                                value: TastLiteral::Null,
                            },
                            ConcreteType::Null,
                        );
                        body.push(TastStatement::If {
                            condition: writer.method(
                                member_value,
                                TYPE_TEST_METHOD,
                                vec![writer.text("none")],
                                ConcreteType::Boolean,
                            ),
                            then_block: writer.block(vec![assign(none)]),
                            else_block: Some(writer.block(present)),
                            result_type: ConcreteType::Undefined,
                            location: location.clone(),
                        });
                    }
                    field_type => {
                        body.push(writer.statement(writer.method(
                            member_value.clone(),
                            PRESENT_METHOD,
                            vec![member_path.clone()],
                            ConcreteType::Boolean,
                        )));
                        let converted = writer.convert(
                            member_value,
                            member_path,
                            field_type,
                            &mut body,
                            &field.name,
                        );
                        body.push(assign(converted));
                    }
                }
            }
            body.push(TastStatement::Return {
                value: Some(result),
                return_type: class_type.clone(),
                location: location.clone(),
            });
            if !writer.unsupported.is_empty() {
                errors.push(CompilerError::type_error(
                    format!(
                        "{}.fromData cannot fill the field{} {}",
                        class.name,
                        if writer.unsupported.len() > 1 {
                            "s"
                        } else {
                            ""
                        },
                        writer.unsupported.join(", ")
                    ),
                    Some(
                        "fromData fills fields of the core types, `any`, classes, lists of \
                         those, and pairs<string, V> of a core type or `any`"
                            .to_string(),
                    ),
                    Some(location.clone()),
                ));
                continue;
            }

            let function = TastFunction {
                symbol_id: symbol,
                name: format!("__from_data_{}", class.name),
                parameters: vec![
                    TastParameter {
                        symbol_id: SymbolId(0),
                        name: VALUE_PARAM.to_string(),
                        param_type: ConcreteType::Any,
                        default_value: None,
                        is_variadic: false,
                        location: location.clone(),
                    },
                    TastParameter {
                        symbol_id: SymbolId(0),
                        name: PATH_PARAM.to_string(),
                        param_type: ConcreteType::String,
                        default_value: None,
                        is_variadic: false,
                        location: location.clone(),
                    },
                ],
                return_type: class_type,
                body: writer.block(body),
                generic_params: Vec::new(),
                constraints: Vec::new(),
                is_background: false,
                is_static: true,
                visibility: crate::typechecker::tast::Visibility::Public,
                location,
            };
            let saved_invariants = std::mem::take(&mut self.pending_class_invariants);
            // The class's `always:` invariants are checked on the finished
            // object, like after a constructor (TYP-18); a `stripChecks`
            // build leaves them out.
            if !self.release_mode {
                self.pending_class_invariants = class
                    .invariants
                    .iter()
                    .map(|invariant| ContractCheck {
                        condition: invariant.condition.clone(),
                        message: invariant_violation_message(
                            &class.name,
                            "after",
                            "fromData",
                            &invariant.text,
                        ),
                    })
                    .collect();
            }
            let built = self.build_function_with_class_context(function, Some(&class));
            self.pending_class_invariants = saved_invariants;
            match built {
                Ok(function) => {
                    mir_program
                        .symbol_name_map
                        .insert(symbol, function.name.clone());
                    mir_program.functions.insert(symbol, function);
                }
                Err(build_errors) => errors.extend(build_errors),
            }
        }
    }
}
