//! Constructors: automatic constructors, bodyless constructors and the
//! check that a constructor sets every field.

use super::*;
use crate::ast::{
    AssignmentTarget, Class, Constructor, ListBehavior, Parameter, Program, Statement, Type,
};
use crate::error::CompilerError;
use std::collections::{HashMap, HashSet};

impl HirBuilder {
    /// A class that declares no constructor gets one taking its fields in
    /// order, its parent's fields first, under their own names; a field's
    /// starting value is the parameter's default, and a call may name the
    /// arguments. The constructor stores each argument in its field.
    ///
    /// Not built when the class's parent declares a constructor (the child
    /// must declare one and call `base(...)`, CLASS011), when the parent is
    /// not declared in this file, or when the class has no fields.
    pub(super) fn collect_automatic_constructors(
        &mut self,
        program: &Program,
    ) -> Result<(), CompilerError> {
        let external = std::mem::take(&mut self.external_classes);
        let result = self.collect_automatic_constructors_with(program, &external);
        self.external_classes = external;
        result
    }

    pub(super) fn collect_automatic_constructors_with(
        &mut self,
        program: &Program,
        external: &std::collections::HashMap<String, crate::ast::Class>,
    ) -> Result<(), CompilerError> {
        // The file's own classes win over another file's of the same name.
        let mut classes: HashMap<&str, &Class> = external
            .iter()
            .map(|(name, c)| (name.as_str(), c))
            .collect();
        classes.extend(program.classes.iter().map(|c| (c.name.as_str(), c)));
        for class in &program.classes {
            if let Some(constructor) = &class.constructor {
                if constructor.body.is_empty() {
                    self.report_bodyless_constructor(class, constructor, &classes)?;
                }
                continue;
            }
            let Some(fields) = Self::automatic_constructor_fields(class, &classes) else {
                continue;
            };
            if fields.is_empty() {
                continue;
            }
            let parameters = fields
                .iter()
                .map(|field| Parameter {
                    name: field.name.clone(),
                    type_: field.type_.clone(),
                    // An optional field without a starting value holds
                    // `none` (type-system.md §8), so its argument may be
                    // left out.
                    default_value: field.default_value.clone().or_else(|| {
                        matches!(field.type_, crate::ast::Type::Nullable(_))
                            .then(|| crate::ast::Expression::Literal(crate::ast::Value::None))
                    }),
                    default_location: class.location.clone(),
                })
                .collect();
            self.automatic_constructors.insert(
                class.name.clone(),
                Constructor {
                    parameters,
                    body: Vec::new(),
                    location: class.location.clone(),
                },
            );
        }
        Ok(())
    }

    /// A body-less `constructor(...)` (decision 2.10 of batch 2) is the
    /// old form: the automatic constructor stores the fields. The rewrite
    /// removes it when the automatic constructor takes the same arguments,
    /// and otherwise writes the constructor with a body that does what the
    /// old form did (each parameter named like a field stored in it, other
    /// fields at their old zero value).
    pub(super) fn report_bodyless_constructor(
        &mut self,
        class: &Class,
        constructor: &Constructor,
        classes: &HashMap<&str, &Class>,
    ) -> Result<(), CompilerError> {
        let Some(location) = constructor.location.clone() else {
            return Ok(());
        };
        let kind = Self::bodyless_constructor_rewrite(class, constructor, classes);
        let error = CompilerError::semantic_error_with_code(
            "A constructor without a body was removed: the automatic constructor takes the \
             fields, or write a body"
                .to_string(),
            Some(
                "Remove the line (the automatic constructor takes every field), or write \
                 `constructor(integer startX)` with a body that sets the fields"
                    .to_string(),
            ),
            Some(location.clone()),
            "SYN002",
        );
        if crate::migrate::collector::active() {
            crate::migrate::collector::record("constructor-body", location, kind);
        } else if crate::migrate::rules::enforced("constructor-body") {
            return Err(error);
        }
        Ok(())
    }

    pub(super) fn bodyless_constructor_rewrite(
        class: &Class,
        constructor: &Constructor,
        classes: &HashMap<&str, &Class>,
    ) -> crate::migrate::collector::SiteKind {
        use crate::migrate::collector::SiteKind;
        let todo = |message: &str| SiteKind::Todo {
            message: message.to_string(),
        };
        if constructor
            .parameters
            .iter()
            .any(|p| p.default_value.is_some())
        {
            return todo("give this constructor a body that sets the fields (its parameters have default values)");
        }
        let params = &constructor.parameters;
        if let Some(fields) = Self::automatic_constructor_fields(class, classes) {
            let same_prefix = params.len() <= fields.len()
                && params
                    .iter()
                    .zip(&fields)
                    .all(|(p, f)| p.name == f.name && p.type_ == f.type_);
            let rest_have_values = fields
                .iter()
                .skip(params.len())
                .all(|f| f.default_value.is_some());
            if same_prefix && rest_have_values {
                return SiteKind::DeleteLine;
            }
        }
        if class.base_class.is_some() {
            return todo(
                "write this constructor with a body that calls `base(...)` and sets the fields",
            );
        }
        let field_names: HashSet<&str> = class.fields.iter().map(|f| f.name.as_str()).collect();
        let param_name = |name: &str| {
            if field_names.contains(name) {
                format!("{name}Value")
            } else {
                name.to_string()
            }
        };
        let header = format!(
            "constructor({})",
            params
                .iter()
                .map(|p| format!("{} {}", p.type_, param_name(&p.name)))
                .collect::<Vec<_>>()
                .join(", ")
        );
        let mut lines = vec![header];
        for param in params {
            if field_names.contains(param.name.as_str()) {
                lines.push(format!("\t{} = {}", param.name, param_name(&param.name)));
            }
        }
        for field in &class.fields {
            if field.is_static
                || field.default_value.is_some()
                || params.iter().any(|p| p.name == field.name)
            {
                continue;
            }
            let zero = match &field.type_ {
                Type::Integer | Type::IntegerSized { .. } => "0".to_string(),
                Type::Number | Type::NumberSized { .. } => "0.0".to_string(),
                Type::String => "\"\"".to_string(),
                Type::Boolean => "false".to_string(),
                Type::List(..) => "[]".to_string(),
                Type::Pairs(..) => "{}".to_string(),
                Type::Nullable(_) => "none".to_string(),
                _ => {
                    return todo(&format!(
                        "write this constructor with a body that sets `{}`",
                        field.name
                    ))
                }
            };
            lines.push(format!("\t{} = {zero}", field.name));
        }
        if lines.len() == 1 {
            return SiteKind::DeleteLine;
        }
        SiteKind::ReplaceLine { lines }
    }

    /// The fields an automatic constructor of `class` takes, parent's
    /// first; `None` when the class gets no automatic constructor.
    pub(super) fn automatic_constructor_fields(
        class: &Class,
        classes: &HashMap<&str, &Class>,
    ) -> Option<Vec<crate::ast::Field>> {
        let mut chain = vec![class];
        let mut current = class;
        while let Some(parent_name) = &current.base_class {
            let parent = classes.get(parent_name.as_str())?;
            if parent.constructor.is_some() || chain.iter().any(|c| c.name == parent.name) {
                return None;
            }
            chain.push(parent);
            current = parent;
        }
        Some(
            chain
                .iter()
                .rev()
                .flat_map(|c| c.fields.iter().filter(|f| !f.is_static).cloned())
                .collect(),
        )
    }

    /// CLASS012: a written constructor sets every field of its class that
    /// has no starting value, on every path through its body (decision
    /// 2.10, CLS-03). A path that ends with `error(...)` sets nothing.
    pub(super) fn check_constructor_sets_fields(
        &self,
        class: &Class,
        constructor: &Constructor,
    ) -> Result<(), CompilerError> {
        let required: Vec<&str> = class
            .fields
            .iter()
            .filter(|f| {
                !f.is_static
                    && f.default_value.is_none()
                    && list_behavior_of(&f.type_) == ListBehavior::Default
            })
            .map(|f| f.name.as_str())
            .collect();
        if required.is_empty() || constructor.body.is_empty() {
            return Ok(());
        }
        let mut missing: Vec<&str> = Vec::new();
        let set = Self::fields_set_by(&constructor.body, &required, HashSet::new(), &mut missing);
        if let FieldsSet::Set(set) = set {
            missing.extend(required.iter().filter(|f| !set.contains(**f)).copied());
        }
        let Some(first) = required.iter().find(|f| missing.contains(f)) else {
            return Ok(());
        };
        Err(CompilerError::semantic_error_with_code(
            format!(
                "The constructor of '{}' does not set field '{}' on every path",
                class.name, first
            ),
            Some(format!(
                "Set `{first}` in every branch of the constructor, or give the field a starting \
                 value (`{} {first} = ...`)",
                class
                    .fields
                    .iter()
                    .find(|f| f.name == *first)
                    .map(|f| f.type_.to_string())
                    .unwrap_or_default()
            )),
            constructor
                .location
                .clone()
                .or_else(|| class.location.clone()),
            "CLASS012",
        ))
    }

    /// The `required` fields set after `statements` run, starting from
    /// `set`. A `return` that leaves a field unset adds it to `missing`.
    pub(super) fn fields_set_by<'f>(
        statements: &[Statement],
        required: &[&'f str],
        mut set: HashSet<&'f str>,
        missing: &mut Vec<&'f str>,
    ) -> FieldsSet<'f> {
        let mut shadowed: HashSet<&str> = HashSet::new();
        for statement in statements {
            match statement {
                Statement::VariableDecl { name, .. } => {
                    shadowed.insert(name.as_str());
                }
                Statement::Assignment { target, .. } => {
                    let field = match target {
                        AssignmentTarget::Variable(name) if !shadowed.contains(name.as_str()) => {
                            Some(name.as_str())
                        }
                        AssignmentTarget::Property { object, path }
                            if object == "this" && path.len() == 1 =>
                        {
                            Some(path[0].as_str())
                        }
                        _ => None,
                    };
                    if let Some(field) = field.and_then(|f| required.iter().find(|r| **r == f)) {
                        set.insert(field);
                    }
                }
                Statement::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    let then_set = Self::fields_set_by(then_branch, required, set.clone(), missing);
                    let else_set = match else_branch {
                        Some(branch) => Self::fields_set_by(branch, required, set.clone(), missing),
                        None => FieldsSet::Set(set.clone()),
                    };
                    set = match (then_set, else_set) {
                        (FieldsSet::Ends, FieldsSet::Ends) => return FieldsSet::Ends,
                        (FieldsSet::Ends, FieldsSet::Set(s))
                        | (FieldsSet::Set(s), FieldsSet::Ends) => s,
                        (FieldsSet::Set(a), FieldsSet::Set(b)) => {
                            a.intersection(&b).copied().collect()
                        }
                    };
                }
                Statement::Return { .. } => {
                    missing.extend(required.iter().filter(|f| !set.contains(**f)).copied());
                    return FieldsSet::Ends;
                }
                Statement::Error { .. } => return FieldsSet::Ends,
                _ => {}
            }
        }
        FieldsSet::Set(set)
    }

    // =========================================================================
    // The file's `constant:` section (decision 3.1, APB-07, FS-04)
    // =========================================================================
}
