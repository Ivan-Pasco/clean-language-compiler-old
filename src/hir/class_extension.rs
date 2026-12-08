//! Class extensions (typed-emission.md §3.13.1, Amendment 15).
//!
//! A plugin may add methods and capabilities to a class the program
//! declares, instead of declaring a class of its own: frame.data's
//! `data UserData:` companion gives the entity class `User` the methods
//! `Database.save(user)` dispatches to. The extension travels through the
//! per-module pipeline as an ordinary class whose name starts with
//! [`EXTENSION_PREFIX`] and carries the requesting block and the plugin's
//! diagnostic codes; once every module is merged, [`apply_class_extensions`]
//! checks the fields the extension requires and moves its methods and
//! capabilities into the extended class.

use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::hir::{HirClass, HirType};

/// Prefix of an extension's class name. `:` cannot appear in a class name,
/// so no declared class can carry it.
pub const EXTENSION_PREFIX: &str = "extend:";

/// The parts of an encoded extension name:
/// `extend:<Class>|<origin>|<missing class code>|<missing field code>|<field type code>`.
struct ExtensionName {
    class: String,
    origin: String,
    missing_class_code: String,
    missing_field_code: String,
    field_type_code: String,
    class_home: String,
    block_home: String,
    home_code: String,
}

fn decode(name: &str) -> Option<ExtensionName> {
    let rest = name.strip_prefix(EXTENSION_PREFIX)?;
    let parts: Vec<&str> = rest.split('|').collect();
    let part = |i: usize| parts.get(i).map(|s| s.to_string()).unwrap_or_default();
    Some(ExtensionName {
        class: part(0),
        origin: part(1),
        missing_class_code: part(2),
        missing_field_code: part(3),
        field_type_code: part(4),
        class_home: part(5),
        block_home: part(6),
        home_code: part(7),
    })
}

/// True when `name` is an extension that has not been merged yet.
pub fn is_extension_name(name: &str) -> bool {
    name.starts_with(EXTENSION_PREFIX)
}

/// The Clean spelling of a type, for comparison and messages.
pub fn type_text(ty: &HirType) -> String {
    match ty {
        HirType::Integer => "integer".into(),
        HirType::Number => "number".into(),
        HirType::String => "string".into(),
        HirType::Bytes => "bytes".into(),
        HirType::Boolean => "boolean".into(),
        HirType::Void => "void".into(),
        HirType::Integer8 => "integer:8".into(),
        HirType::Integer8u => "integer:8u".into(),
        HirType::Integer16 => "integer:16".into(),
        HirType::Integer16u => "integer:16u".into(),
        HirType::Integer32 => "integer:32".into(),
        HirType::Integer32u => "integer:32u".into(),
        HirType::Integer64 => "integer:64".into(),
        HirType::Integer64u => "integer:64u".into(),
        HirType::Number32 => "number:32".into(),
        HirType::Number64 => "number:64".into(),
        HirType::List(t) => format!("list<{}>", type_text(t)),
        HirType::Matrix(t) => format!("matrix<{}>", type_text(t)),
        HirType::Pairs(k, v) => format!("pairs<{}, {}>", type_text(k), type_text(v)),
        HirType::Named { name, .. } => name.clone(),
        HirType::Inferred { .. } => "?".into(),
        HirType::Any => "any".into(),
        HirType::Handler => "handler".into(),
        HirType::Optional(t) => format!("{}?", type_text(t)),
    }
}

fn error(code: &str, message: String, help: String, location: SourceLocation) -> CompilerError {
    CompilerError::Syntax {
        context: Box::new(
            crate::error::ErrorContext::new(
                message,
                Some(help),
                crate::error::ErrorType::Semantic,
                Some(location),
            )
            .with_error_code(code),
        ),
    }
}

/// In a project (a file under an `app/` folder): whether `file` is the
/// project file `home` (`app/entities/User.cln`). Outside a project every
/// file is at home.
fn at_home(file: &str, home: &str) -> bool {
    let file = file.replace('\\', "/");
    if home.is_empty() || !(file.contains("/app/") || file.starts_with("app/")) {
        return true;
    }
    file.ends_with(&format!("/{home}")) || file == home
}

/// Merge every extension in `classes` into the class it names.
///
/// - The extended class must be declared (`missing_class_code`).
/// - Every field of the extension must be a field of the class
///   (`missing_field_code`) with the same type (`field_type_code`); the
///   extension's fields are a requirement, not new fields.
/// - The extension's methods and capabilities are appended to the class.
pub fn apply_class_extensions(classes: &mut Vec<HirClass>) -> Result<(), Vec<CompilerError>> {
    let (extensions, rest): (Vec<HirClass>, Vec<HirClass>) = std::mem::take(classes)
        .into_iter()
        .partition(|c| is_extension_name(&c.name));
    *classes = rest;
    let mut errors = Vec::new();
    for extension in extensions {
        let Some(info) = decode(&extension.name) else {
            continue;
        };
        let Some(target) = classes.iter_mut().find(|c| c.name == info.class) else {
            errors.push(error(
                &info.missing_class_code,
                format!(
                    "`{}` pairs with the class `{}`, which is not declared",
                    info.origin, info.class
                ),
                format!(
                    "Declare `class {}` with the fields of `{}` (in a project: app/entities/{}.cln)",
                    info.class, info.origin, info.class
                ),
                extension.location.clone(),
            ));
            continue;
        };
        let mut ok = true;
        if !at_home(&target.location.file, &info.class_home) {
            errors.push(error(
                &info.home_code,
                format!(
                    "class `{}` is paired with `{}`, so it lives in {}",
                    info.class, info.origin, info.class_home
                ),
                format!("Move class `{}` to {}", info.class, info.class_home),
                target.location.clone(),
            ));
        }
        if !at_home(&extension.location.file, &info.block_home) {
            errors.push(error(
                &info.home_code,
                format!("`{}` lives in {}", info.origin, info.block_home),
                format!("Move `{}` to {}", info.origin, info.block_home),
                extension.location.clone(),
            ));
        }
        for required in &extension.fields {
            match target.fields.iter().find(|f| f.name == required.name) {
                None => {
                    ok = false;
                    errors.push(error(
                        &info.missing_field_code,
                        format!(
                            "`{}` stores the field `{}`, which class `{}` does not declare",
                            info.origin, required.name, info.class
                        ),
                        format!(
                            "Declare `{} {}` in class `{}`, or remove it from `{}`",
                            type_text(&required.field_type),
                            required.name,
                            info.class,
                            info.origin
                        ),
                        target.location.clone(),
                    ));
                }
                Some(field) if type_text(&field.field_type) != type_text(&required.field_type) => {
                    ok = false;
                    errors.push(error(
                        &info.field_type_code,
                        format!(
                            "`{}` stores `{}` as `{}`, but class `{}` declares it `{}`",
                            info.origin,
                            required.name,
                            type_text(&required.field_type),
                            info.class,
                            type_text(&field.field_type)
                        ),
                        format!(
                            "Give `{}` the type `{}` in class `{}`",
                            required.name,
                            type_text(&required.field_type),
                            info.class
                        ),
                        field.location.clone(),
                    ));
                }
                Some(_) => {}
            }
        }
        if !ok {
            continue;
        }
        for method in extension.methods {
            if target.methods.iter().any(|m| m.name == method.name) {
                errors.push(error(
                    &info.missing_field_code,
                    format!(
                        "class `{}` declares a method `{}`, a name `{}` needs for its own code",
                        info.class, method.name, info.origin
                    ),
                    format!(
                        "Rename the method `{}` of class `{}`",
                        method.name, info.class
                    ),
                    target.location.clone(),
                ));
                continue;
            }
            target.methods.push(method);
        }
        for capability in extension.capabilities {
            if !target.capabilities.contains(&capability) {
                target.capabilities.push(capability);
            }
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::{HirBlock, HirField, HirMethod};

    fn field(name: &str, ty: HirType) -> HirField {
        HirField {
            name: name.to_string(),
            field_type: ty,
            initializer: None,
            is_private: false,
            list_behavior: crate::ast::ListBehavior::Default,
            location: SourceLocation::default(),
        }
    }

    fn class(name: &str, fields: Vec<HirField>, methods: &[&str]) -> HirClass {
        HirClass {
            name: name.to_string(),
            type_parameters: Vec::new(),
            parent: None,
            fields,
            constructor: None,
            methods: methods
                .iter()
                .map(|m| HirMethod {
                    name: m.to_string(),
                    parameters: Vec::new(),
                    return_type: HirType::Boolean,
                    body: HirBlock {
                        statements: Vec::new(),
                        location: SourceLocation::default(),
                    },
                    is_private: false,
                    location: SourceLocation::default(),
                })
                .collect(),
            invariants: Vec::new(),
            capabilities: Vec::new(),
            location: SourceLocation::default(),
        }
    }

    fn extension(target: &str, fields: Vec<HirField>, methods: &[&str]) -> HirClass {
        let mut c = class(
            &format!("{EXTENSION_PREFIX}{target}|data {target}Data|DATA005|DATA001|DATA002"),
            fields,
            methods,
        );
        c.capabilities = vec!["Persist".to_string()];
        c
    }

    fn codes(errors: &[CompilerError]) -> Vec<String> {
        errors
            .iter()
            .filter_map(|e| e.context().and_then(|c| c.error_code.clone()))
            .collect()
    }

    #[test]
    fn methods_and_capabilities_join_the_extended_class() {
        let mut classes = vec![
            class(
                "User",
                vec![
                    field("id", HirType::Optional(Box::new(HirType::Integer))),
                    field("email", HirType::String),
                ],
                &["promote"],
            ),
            extension(
                "User",
                vec![
                    field("id", HirType::Optional(Box::new(HirType::Integer))),
                    field("email", HirType::String),
                ],
                &["__frame_data_save"],
            ),
        ];
        apply_class_extensions(&mut classes).expect("extension applies");
        assert_eq!(classes.len(), 1);
        let user = &classes[0];
        let methods: Vec<&str> = user.methods.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(methods, vec!["promote", "__frame_data_save"]);
        assert_eq!(user.capabilities, vec!["Persist".to_string()]);
        assert_eq!(user.fields.len(), 2, "the extension's fields are not added");
    }

    #[test]
    fn a_missing_class_field_or_type_is_reported_with_the_plugin_codes() {
        let mut missing_class = vec![extension("Order", Vec::new(), &[])];
        let errors = apply_class_extensions(&mut missing_class).unwrap_err();
        assert_eq!(codes(&errors), vec!["DATA005".to_string()]);

        let mut classes = vec![
            class("User", vec![field("id", HirType::Integer)], &[]),
            extension(
                "User",
                vec![
                    field("id", HirType::Optional(Box::new(HirType::Integer))),
                    field("email", HirType::String),
                ],
                &["__frame_data_save"],
            ),
        ];
        let errors = apply_class_extensions(&mut classes).unwrap_err();
        assert_eq!(
            codes(&errors),
            vec!["DATA002".to_string(), "DATA001".to_string()]
        );
        assert!(
            classes[0].methods.is_empty(),
            "a failed extension adds no methods"
        );
    }

    #[test]
    fn in_a_project_the_class_and_the_block_live_in_their_folders() {
        assert!(at_home("/p/app/entities/User.cln", "app/entities/User.cln"));
        assert!(!at_home(
            "/p/app/data/models/User.cln",
            "app/entities/User.cln"
        ));
        assert!(at_home("/tmp/single/main.cln", "app/entities/User.cln"));
        assert!(at_home("/p/app/data/UserData.cln", ""));
    }

    #[test]
    fn type_text_spells_clean_types() {
        assert_eq!(
            type_text(&HirType::Optional(Box::new(HirType::Integer))),
            "integer?"
        );
        assert_eq!(
            type_text(&HirType::List(Box::new(HirType::String))),
            "list<string>"
        );
    }
}
