//! What an `any` value answers besides its runtime-dispatched methods
//! (type-system.md "The `any` type"):
//!
//! - `value is T` (the internal method [`TYPE_TEST_METHOD`]): whether the
//!   value holds a `T`, read from `__any_kind` / `__any_is`;
//! - `value.typeName()`: the type tag as text, a class name for an instance;
//! - `value.asInteger()` and its siblings: the value as `T` when its tag
//!   allows it, otherwise the failure "expected T, got <tag>" (RUN021);
//! - a read of a narrowed `any` variable ([`NARROW_METHOD`]): the conversion
//!   its type test proved will succeed.
//!
//! [`TYPE_TEST_METHOD`]: crate::typechecker::tast::TYPE_TEST_METHOD
//! [`NARROW_METHOD`]: crate::typechecker::tast::NARROW_METHOD

use super::*;
use crate::stdlib::json_class::{
    ANY_EXPECT, ANY_IS, ANY_KIND, ANY_KIND_BOOLEAN, ANY_KIND_BYTES, ANY_KIND_INSTANCE,
    ANY_KIND_INTEGER, ANY_KIND_LIST, ANY_KIND_NONE, ANY_KIND_NUMBER, ANY_KIND_PAIRS,
    ANY_KIND_STRING,
};

/// The `__any_kind` code of a core type name.
fn core_kind(type_name: &str) -> Option<i32> {
    Some(match type_name {
        "integer" => ANY_KIND_INTEGER,
        "number" => ANY_KIND_NUMBER,
        "string" => ANY_KIND_STRING,
        "bytes" => ANY_KIND_BYTES,
        "boolean" => ANY_KIND_BOOLEAN,
        "list" => ANY_KIND_LIST,
        "pairs" => ANY_KIND_PAIRS,
        "none" => ANY_KIND_NONE,
        _ => return None,
    })
}

impl MirBuilder {
    /// Lower `method_name` called on the `any` value `receiver_id`, when it
    /// is one of the methods this module handles; `None` otherwise.
    pub(super) fn build_any_method(
        &mut self,
        context: &mut FunctionBuildContext,
        receiver_id: ValueId,
        method_name: &str,
        arguments: &[TastExpression],
        result_type: &ConcreteType,
        location: &SourceLocation,
    ) -> Option<ValueId> {
        use crate::typechecker::tast::{NARROW_METHOD, TYPE_TEST_METHOD};
        if method_name == TYPE_TEST_METHOD {
            let type_name = match arguments.first().map(|a| &a.kind) {
                Some(TastExpressionKind::Literal {
                    value: TastLiteral::String(name),
                }) => name.clone(),
                _ => String::new(),
            };
            return Some(self.emit_any_type_test(context, receiver_id, &type_name, location));
        }
        if method_name == NARROW_METHOD {
            return Some(self.emit_unbox_any(context, receiver_id, result_type, location));
        }
        let (expected, target) = match method_name {
            "typeName" => return Some(self.emit_any_type_name(context, receiver_id, location)),
            "asInteger" => ("integer", ConcreteType::INTEGER),
            "asNumber" => ("number", ConcreteType::Number),
            "asString" => ("string", ConcreteType::String),
            "asBytes" => ("bytes", ConcreteType::Bytes),
            "asBoolean" => ("boolean", ConcreteType::Boolean),
            "asList" => ("list", ConcreteType::Array(Box::new(ConcreteType::Any))),
            "asPairs" => (
                "pairs",
                ConcreteType::Pairs(Box::new(ConcreteType::String), Box::new(ConcreteType::Any)),
            ),
            _ => return None,
        };
        // RUN021 when the tag does not allow the conversion; the conversion
        // itself never parses text.
        let empty_path = self.get_string_index(String::new());
        self.emit_any_expect(
            context,
            receiver_id,
            expected,
            MirOperand::Constant(MirConstant::String(empty_path)),
            location,
        );
        Some(self.emit_unbox_any(context, receiver_id, &target, location))
    }

    /// Raise "[<path>: ]expected <type_name>, got <tag>" (RUN021) unless the
    /// `any` in `value_id` passes `is <type_name>`.
    pub(super) fn emit_any_expect(
        &mut self,
        context: &mut FunctionBuildContext,
        value_id: ValueId,
        type_name: &str,
        path: MirOperand,
        location: &SourceLocation,
    ) -> ValueId {
        let ok = self.emit_any_type_test(context, value_id, type_name, location);
        let got = self.emit_any_type_name(context, value_id, location);
        let expected_index = self.get_string_index(type_name.to_string());
        self.emit_named_call(
            context,
            ANY_EXPECT,
            vec![
                MirOperand::Value(ok),
                path,
                MirOperand::Constant(MirConstant::String(expected_index)),
                MirOperand::Value(got),
            ],
            MirType::I32,
            location,
        )
    }

    /// `value is <type_name>` on an `any`: a boolean.
    pub(super) fn emit_any_type_test(
        &mut self,
        context: &mut FunctionBuildContext,
        value_id: ValueId,
        type_name: &str,
        location: &SourceLocation,
    ) -> ValueId {
        if let Some(kind) = core_kind(type_name) {
            return self.emit_named_call(
                context,
                ANY_IS,
                vec![
                    MirOperand::Value(value_id),
                    MirOperand::Constant(MirConstant::Integer(kind as i64)),
                ],
                MirType::Bool,
                location,
            );
        }
        // A class: an instance of the class or of a descendant.
        let kind = self.emit_named_call(
            context,
            ANY_KIND,
            vec![MirOperand::Value(value_id)],
            MirType::I32,
            location,
        );
        let mut result: Option<ValueId> = None;
        for class_id in self.class_and_descendant_ids(type_name) {
            let test = self.emit_any_binary(
                context,
                MirBinaryOp::Eq,
                MirOperand::Value(kind),
                MirOperand::Constant(MirConstant::Integer(
                    (ANY_KIND_INSTANCE | class_id as i32) as i64,
                )),
                location,
            );
            result = Some(match result {
                None => test,
                Some(previous) => self.emit_any_binary(
                    context,
                    MirBinaryOp::Or,
                    MirOperand::Value(previous),
                    MirOperand::Value(test),
                    location,
                ),
            });
        }
        result.unwrap_or_else(|| {
            self.emit_any_binary(
                context,
                MirBinaryOp::Ne,
                MirOperand::Value(kind),
                MirOperand::Value(kind),
                location,
            )
        })
    }

    /// `value.typeName()`: `"none"`, a core type name, `"pairs"` for an
    /// object, or the class name of an instance.
    pub(super) fn emit_any_type_name(
        &mut self,
        context: &mut FunctionBuildContext,
        value_id: ValueId,
        location: &SourceLocation,
    ) -> ValueId {
        let kind = self.emit_named_call(
            context,
            ANY_KIND,
            vec![MirOperand::Value(value_id)],
            MirType::I32,
            location,
        );
        let mut names: Vec<(i32, String)> = vec![
            (ANY_KIND_INTEGER, "integer".to_string()),
            (ANY_KIND_BOOLEAN, "boolean".to_string()),
            (ANY_KIND_NUMBER, "number".to_string()),
            (ANY_KIND_STRING, "string".to_string()),
            (ANY_KIND_BYTES, "bytes".to_string()),
            (ANY_KIND_LIST, "list".to_string()),
            (ANY_KIND_PAIRS, "pairs".to_string()),
        ];
        let mut classes: Vec<(u32, String)> = self
            .all_classes
            .iter()
            .filter_map(|class| {
                self.class_ids
                    .get(&class.symbol_id)
                    .map(|id| (*id, class.name.clone()))
            })
            .collect();
        classes.sort();
        names.extend(
            classes
                .into_iter()
                .map(|(id, name)| (ANY_KIND_INSTANCE | id as i32, name)),
        );

        let none_index = self.get_string_index("none".to_string());
        let mut current = self.emit_any_copy(
            context,
            MirOperand::Constant(MirConstant::String(none_index)),
            location,
        );
        debug_assert_eq!(ANY_KIND_NONE, 0);
        for (code, name) in names {
            let test = self.emit_any_binary(
                context,
                MirBinaryOp::Eq,
                MirOperand::Value(kind),
                MirOperand::Constant(MirConstant::Integer(code as i64)),
                location,
            );
            let name_index = self.get_string_index(name);
            let selected = ValueId(context.function.next_value_id);
            context.function.next_value_id += 1;
            self.register_temp_local(context, selected, Self::string_mir_type(), location.clone());
            self.add_instruction(
                context,
                MirInstruction {
                    dest: Some(selected),
                    operation: MirOperation::Select {
                        condition: MirOperand::Value(test),
                        true_value: MirOperand::Constant(MirConstant::String(name_index)),
                        false_value: MirOperand::Value(current),
                    },
                    location: location.clone(),
                },
            );
            current = selected;
        }
        current
    }

    /// The class ids of the class `class_name` and of every class that
    /// inherits from it.
    pub(super) fn class_and_descendant_ids(&self, class_name: &str) -> Vec<u32> {
        let Some(root) = self
            .all_classes
            .iter()
            .find(|class| class.name == class_name)
            .map(|class| class.symbol_id)
        else {
            return Vec::new();
        };
        let mut ids: Vec<u32> = self
            .all_classes
            .iter()
            .filter(|class| {
                let mut current = Some(class.symbol_id);
                while let Some(symbol) = current {
                    if symbol == root {
                        return true;
                    }
                    current = self
                        .all_classes
                        .iter()
                        .find(|c| c.symbol_id == symbol)
                        .and_then(|c| c.parent_class);
                }
                false
            })
            .filter_map(|class| self.class_ids.get(&class.symbol_id).copied())
            .collect();
        ids.sort_unstable();
        ids
    }

    /// A list or pairs map: `==` compares its contents (decision 3.2).
    pub(super) fn compares_by_content(value_type: &ConcreteType) -> bool {
        matches!(
            value_type,
            ConcreteType::Array(_) | ConcreteType::Pairs(_, _)
        )
    }

    /// The boxed `any` of a list or pairs value for `__any_deep_equal`:
    /// every level boxed, class instances kept as instances (compared by
    /// identity).
    pub(super) fn box_for_content_equality(
        &mut self,
        context: &mut FunctionBuildContext,
        value_id: ValueId,
        value_type: &ConcreteType,
        location: &SourceLocation,
    ) -> ValueId {
        match Self::cln_to_any_descriptor(value_type) {
            Some(descriptor) => {
                let descriptor_index = self.get_string_index(descriptor);
                self.emit_named_call(
                    context,
                    crate::stdlib::json_class::CLN_TO_ANY,
                    vec![
                        MirOperand::Value(value_id),
                        MirOperand::Constant(MirConstant::String(descriptor_index)),
                        MirOperand::Constant(MirConstant::Integer(0)),
                    ],
                    MirType::Any,
                    location,
                )
            }
            None => self.emit_box_any(context, value_id, value_type, location),
        }
    }

    /// An i32 binary operation into a new temporary.
    fn emit_any_binary(
        &mut self,
        context: &mut FunctionBuildContext,
        op: MirBinaryOp,
        left: MirOperand,
        right: MirOperand,
        location: &SourceLocation,
    ) -> ValueId {
        let result = ValueId(context.function.next_value_id);
        context.function.next_value_id += 1;
        self.register_temp_local(context, result, MirType::Bool, location.clone());
        self.add_instruction(
            context,
            MirInstruction {
                dest: Some(result),
                operation: MirOperation::BinaryOp { op, left, right },
                location: location.clone(),
            },
        );
        result
    }

    fn string_mir_type() -> MirType {
        MirType::from_concrete_type(&ConcreteType::String)
    }

    /// Copy the string `source` into a new temporary.
    fn emit_any_copy(
        &mut self,
        context: &mut FunctionBuildContext,
        source: MirOperand,
        location: &SourceLocation,
    ) -> ValueId {
        let result = ValueId(context.function.next_value_id);
        context.function.next_value_id += 1;
        self.register_temp_local(context, result, Self::string_mir_type(), location.clone());
        self.add_instruction(
            context,
            MirInstruction {
                dest: Some(result),
                operation: MirOperation::Copy { source },
                location: location.clone(),
            },
        );
        result
    }
}
