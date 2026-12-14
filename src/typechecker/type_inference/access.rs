//! Private members, private state and private module members: who may
//! reach them.

use super::TypeInference;
use crate::ast::SourceLocation;
use crate::error::CompilerError;
use crate::resolver::{SymbolId, SymbolKind, MODULE_OWNER};
use crate::typechecker::tast::ConcreteType;

impl<'a> TypeInference<'a> {
    /// SEM005: a private member may only be used from inside its owner.
    ///
    /// * A private class field or method is used only inside the class that
    ///   declares it. Private members are not inherited: a subclass that
    ///   reads, writes or calls one of its parent's private members is
    ///   outside the owner too.
    /// * A private module function or `state:` variable is used only inside
    ///   the file that declares it. Plugin-generated code (plugin-origin
    ///   locations and plugin-injected modules) and compiler-synthesized code
    ///   may call them.
    ///
    /// `method_receiver` is the receiver type of an instance method call. The
    /// call is checked only when the receiver is the owning class or one of
    /// its subclasses; for any other receiver (a capability, `any`, an
    /// unrelated class) the method symbol is not the receiver's own member.
    pub(super) fn check_private_member_access(
        &mut self,
        member_symbol: SymbolId,
        member_name: &str,
        method_receiver: Option<&ConcreteType>,
        location: &SourceLocation,
    ) {
        let (owner, owner_class, is_method, declared_in) =
            match self.symbol_table.get_symbol(member_symbol) {
                Some(sym) if sym.is_private => {
                    let Some(owner) = sym.owner_scope_name.clone() else {
                        return;
                    };
                    let (owner_class, is_method) = match &sym.kind {
                        SymbolKind::Method { class_id, .. } => (Some(*class_id), true),
                        SymbolKind::Field { class_id, .. } => (Some(*class_id), false),
                        _ => (None, false),
                    };
                    (owner, owner_class, is_method, sym.location.file.clone())
                }
                _ => return,
            };

        if owner == MODULE_OWNER {
            self.check_private_module_member(member_symbol, member_name, &declared_in, location);
            return;
        }

        let current_class_name = self
            .current_class
            .and_then(|cid| self.symbol_table.get_symbol(cid))
            .map(|s| s.name.clone());
        if current_class_name.as_deref() == Some(owner.as_str()) {
            return;
        }
        if let Some(receiver) = method_receiver {
            let receiver_in_owner_hierarchy = match (receiver, owner_class) {
                (ConcreteType::Class { symbol_id, .. }, Some(owner_id)) => {
                    self.class_is_subclass_of(*symbol_id, owner_id)
                }
                _ => false,
            };
            if !receiver_in_owner_hierarchy {
                return;
            }
        }

        let section = if is_method {
            format!("a `public:` sub-section of `{owner}`'s `functions:` block")
        } else {
            format!("the `public:` sub-section of `{owner}`'s class body")
        };
        let kind = if is_method { "method" } else { "field" };
        let inherited_into = match (self.current_class, owner_class) {
            (Some(current), Some(owner_id)) if self.class_is_subclass_of(current, owner_id) => {
                current_class_name.clone()
            }
            _ => None,
        };
        let help = match inherited_into {
            Some(child) => format!(
                "Private members are not inherited: `{child}` cannot use `{owner}`'s private \
                 {kind} `{member_name}`. Move `{member_name}` under {section}."
            ),
            None if is_method => format!(
                "Class methods are private by default (SEM005). \
                 To call `{member_name}` from outside `{owner}`, move its declaration under \
                 {section}."
            ),
            None => format!(
                "Class fields are private by default (SEM005). \
                 To read or write `{member_name}` from outside `{owner}`, move its declaration \
                 under {section}."
            ),
        };
        self.push_access_violation(member_name, &owner, help, location);
    }

    /// SEM005 for a private `state:` variable named from another file.
    pub(super) fn check_private_state_access(
        &mut self,
        symbol_id: SymbolId,
        name: &str,
        location: &SourceLocation,
    ) {
        if matches!(
            self.symbol_table.get_symbol(symbol_id).map(|s| &s.kind),
            Some(SymbolKind::StateVariable { .. })
        ) {
            self.check_private_member_access(symbol_id, name, None, location);
        }
    }

    /// SEM005 for a private module function or `state:` variable used from a
    /// file other than the one that declares it.
    pub(super) fn check_private_module_member(
        &mut self,
        member_symbol: SymbolId,
        member_name: &str,
        declared_in: &str,
        location: &SourceLocation,
    ) {
        let declared_in_source = self
            .symbol_table
            .get_symbol(member_symbol)
            .is_some_and(|s| crate::ast::is_user_source_location(&s.location));
        if !declared_in_source
            || !crate::ast::is_user_source_location(location)
            || self.plugin_generated_files.contains(&location.file)
            || location.file == declared_in
        {
            return;
        }
        let module = std::path::Path::new(declared_in)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| declared_in.to_string());
        let is_state = matches!(
            self.symbol_table.get_symbol(member_symbol).map(|s| &s.kind),
            Some(SymbolKind::StateVariable { .. })
        );
        let help = if is_state {
            format!(
                "State variables are private to the file that declares them \
                 (SEM005). To read or write `{member_name}` from another \
                 file, move its declaration under the `public:` sub-section of the `state:` \
                 block in module `{module}`."
            )
        } else {
            format!(
                "Module functions are private to the file that declares them \
                 (SEM005). To call `{member_name}` from another file, \
                 move its declaration under the `public:` sub-section of the `functions:` \
                 block in module `{module}`."
            )
        };
        self.push_access_violation(member_name, &module, help, location);
    }

    pub(super) fn push_access_violation(
        &mut self,
        member_name: &str,
        scope: &str,
        help: String,
        location: &SourceLocation,
    ) {
        self.errors.push(CompilerError::Validation {
            context: Box::new(
                crate::error::ErrorContext::new(
                    format!(
                        "'{}' is private and cannot be accessed from outside '{}'",
                        member_name, scope
                    ),
                    Some(help),
                    crate::error::ErrorType::Validation,
                    Some(location.clone()),
                )
                .with_error_code("SEM005"),
            ),
        });
    }
}
