//! Names a file reaches through its `import:` items (spec 18, the Go model).
//!
//! * `import: utils` -> `utils.add()` and `utils.count`; the short names are
//!   not in scope (a bare `add()` is FUNC001).
//! * `import: utils as U` -> only `U.add()`.
//! * `import: data.models` (data/models.cln) -> `models.fn()`, the last
//!   segment.
//! * `import: utils.add` -> only `add()`; `utils.add as plus` -> `plus()`.
//!
//! Files joined by `shared:` folders or by file-path imports share one
//! namespace and keep short names.
//!
//! Classes are written by their plain name. A class name that two files of
//! the program declare gets a file-qualified internal name in each declaring
//! file (decision MOD-17): a file that sees one of them (its own or the one
//! of a file it imports) reaches that one; a use in a file that sees both is
//! IMPORT005.
//!
//! The rest of the pipeline addresses functions and state variables by name
//! in one namespace. This pass runs per file before the files merge: it
//! rewrites every qualified or aliased reference to the internal name of the
//! member it reaches, and reports a bare reference to a name that the file
//! only imported by name.

use std::collections::{HashMap, HashSet};

use super::private_scope::PrivateRenames;
use super::{
    HirBlock, HirClass, HirExpression, HirFunction, HirLValue, HirProgram, HirStateBlock,
    HirStatement,
};
use crate::ast::SourceLocation;
use crate::error::CompilerError;

/// What one imported module offers.
pub struct ModuleMembers {
    /// Module name as written in `import:`.
    pub name: String,
    /// Top-level functions: `(name, is_private)`.
    pub functions: Vec<(String, bool)>,
    /// State variables: `(name, is_private)`.
    pub state: Vec<(String, bool)>,
    /// Internal names the merge gave the module's private members.
    pub renames: PrivateRenames,
    /// Top-level function name -> its parameters `(name, default)`, so a
    /// call `ns.fn(b: 1, a: 2)` can put named arguments in order
    /// (FUNC008-FUNC011).
    pub parameters: HashMap<String, Vec<(String, Option<HirExpression>)>>,
}

impl ModuleMembers {
    fn function(&self, name: &str) -> Option<String> {
        self.functions
            .iter()
            .any(|(n, _)| n == name)
            .then(|| internal_name(&self.renames.functions, name))
    }

    fn state_var(&self, name: &str) -> Option<String> {
        self.state
            .iter()
            .any(|(n, _)| n == name)
            .then(|| internal_name(&self.renames.state, name))
    }
}

fn internal_name(renames: &HashMap<String, String>, name: &str) -> String {
    renames
        .get(name)
        .cloned()
        .unwrap_or_else(|| name.to_string())
}

/// One by-name import item of the file being scoped.
pub enum ImportedModule<'a> {
    /// `utils`, `utils as U`, `data.models`: reached through `namespace`.
    Module {
        namespace: String,
        /// The module as written in `import:` (`utils`, `data.models`).
        written: String,
        members: &'a ModuleMembers,
        /// The module's names are also visible unqualified (a `shared:`
        /// folder file, or joined by a file-path import).
        joined: bool,
    },
    /// `utils.add`, `utils.add as plus`: one symbol, in scope as `local`.
    Symbol {
        symbol: String,
        local: String,
        /// The module part as written in `import:` (`utils`).
        written: String,
        members: &'a ModuleMembers,
        joined: bool,
    },
}

/// How the names of one file resolve.
pub struct ImportScope<'a> {
    /// Names the file declares itself; they shadow imported ones.
    own: HashSet<String>,
    namespaces: HashMap<String, &'a ModuleMembers>,
    /// Modules named by a symbol import only (`import: utils.add`): not
    /// usable as a namespace.
    symbol_only_modules: HashSet<String>,
    /// Imported symbol (as written locally) -> internal function name.
    function_symbols: HashMap<String, String>,
    /// Imported symbol (as written locally) -> internal state name.
    state_symbols: HashMap<String, String>,
    /// Unqualified function name -> help for the FUNC001 it raises.
    hidden_functions: HashMap<String, String>,
    hidden_state: HashMap<String, String>,
    /// Imported symbol (as written locally) -> the modules (as written) of
    /// every symbol import that brings that name in.
    symbol_sources: HashMap<String, Vec<String>>,
    /// Modules of the program this file does not import: their file name
    /// (the call prefix) -> their import path. A file sees only what it
    /// imports (decision MOD-09).
    pub other_modules: HashMap<String, String>,
    /// Under `cln migrate`: a short name that becomes qualified
    /// (`add` -> `utils.add`, from a quoted path or single-function import).
    pub rewrites: HashMap<String, String>,
    /// Under `cln migrate`: a needless nickname -> the file name.
    pub alias_rewrites: HashMap<String, String>,
    /// Public functions and state of the program's other files that this
    /// file does not import: name -> (file name, import path). A file sees
    /// only what it imports, `shared:` folder files included (decisions
    /// MOD-17, MOD-19).
    pub foreign_names: HashMap<String, (String, String)>,
    /// Classes of those files: class name -> import path.
    pub foreign_classes: HashMap<String, String>,
    /// A class name two files of the program declare, of which this file
    /// sees exactly one: name -> that class's internal name.
    pub class_renames: HashMap<String, String>,
    /// A class name of which this file sees two or more declarations:
    /// name -> the declaring files (root-relative paths). A use is IMPORT005.
    pub ambiguous_classes: HashMap<String, Vec<String>>,
}

impl<'a> ImportScope<'a> {
    pub fn new(own: HashSet<String>, imports: &[ImportedModule<'a>]) -> Self {
        let mut scope = ImportScope {
            own,
            namespaces: HashMap::new(),
            symbol_only_modules: HashSet::new(),
            function_symbols: HashMap::new(),
            state_symbols: HashMap::new(),
            hidden_functions: HashMap::new(),
            hidden_state: HashMap::new(),
            symbol_sources: HashMap::new(),
            other_modules: HashMap::new(),
            rewrites: HashMap::new(),
            alias_rewrites: HashMap::new(),
            foreign_names: HashMap::new(),
            foreign_classes: HashMap::new(),
            class_renames: HashMap::new(),
            ambiguous_classes: HashMap::new(),
        };
        // Names a symbol import brings in under their own name.
        let mut granted: HashSet<String> = HashSet::new();
        for import in imports {
            if let ImportedModule::Symbol {
                symbol,
                local,
                written,
                members,
                ..
            } = import
            {
                let sources = scope.symbol_sources.entry(local.clone()).or_default();
                if !sources.contains(written) {
                    sources.push(written.clone());
                }
                if let Some(internal) = members.function(symbol) {
                    scope.function_symbols.insert(local.clone(), internal);
                }
                if let Some(internal) = members.state_var(symbol) {
                    scope.state_symbols.insert(local.clone(), internal);
                }
                if local == symbol {
                    granted.insert(symbol.clone());
                }
            }
        }
        for import in imports {
            let (members, joined, namespace, symbol, written) = match import {
                ImportedModule::Module {
                    namespace,
                    written,
                    members,
                    joined,
                } => (
                    *members,
                    *joined,
                    Some(namespace.as_str()),
                    None,
                    written.as_str(),
                ),
                ImportedModule::Symbol {
                    symbol,
                    written,
                    members,
                    joined,
                    ..
                } => (
                    *members,
                    *joined,
                    None,
                    Some(symbol.as_str()),
                    written.as_str(),
                ),
            };
            if let Some(namespace) = namespace {
                scope.namespaces.insert(namespace.to_string(), members);
            }
            if symbol.is_some() {
                scope.symbol_only_modules.insert(members.name.clone());
            }
            if joined {
                continue;
            }
            // Help text names the module as the file wrote it, never the
            // internal name the merge gives it.
            let via = namespace.unwrap_or(written);
            for (name, is_private) in &members.functions {
                if !is_private && !granted.contains(name) {
                    scope
                        .hidden_functions
                        .entry(name.clone())
                        .or_insert_with(|| format!("write {via}.{name}(...)"));
                }
            }
            for (name, is_private) in &members.state {
                if !is_private && !granted.contains(name) {
                    scope
                        .hidden_state
                        .entry(name.clone())
                        .or_insert_with(|| format!("write {via}.{name}"));
                }
            }
        }
        // A module imported as a namespace is not "symbol only".
        let namespaced: HashSet<String> =
            scope.namespaces.values().map(|m| m.name.clone()).collect();
        scope
            .symbol_only_modules
            .retain(|m| !namespaced.contains(m));
        scope
    }

    fn is_empty(&self) -> bool {
        self.namespaces.is_empty()
            && self.function_symbols.is_empty()
            && self.state_symbols.is_empty()
            && self.symbol_only_modules.is_empty()
            && self.hidden_functions.is_empty()
            && self.hidden_state.is_empty()
            && self.symbol_sources.is_empty()
            && self.other_modules.is_empty()
            && self.rewrites.is_empty()
            && self.alias_rewrites.is_empty()
            && self.foreign_names.is_empty()
            && self.foreign_classes.is_empty()
            && self.class_renames.is_empty()
            && self.ambiguous_classes.is_empty()
    }
}

/// Rewrite one file's references; returns the errors found.
pub fn apply_import_scope(hir: &mut HirProgram, scope: &ImportScope<'_>) -> Vec<CompilerError> {
    if scope.is_empty() {
        return Vec::new();
    }
    let mut walker = Walker {
        reported: HashSet::new(),
        scope,
        scopes: Vec::new(),
        members: HashSet::new(),
        errors: Vec::new(),
    };
    for function in &mut hir.functions {
        walker.function(function);
    }
    if let Some(start) = &mut hir.start_function {
        walker.function(start);
    }
    for class in &mut hir.classes {
        walker.class(class);
    }
    if let Some(block) = &mut hir.state {
        walker.state_block(block);
    }
    for watch in &mut hir.watch_blocks {
        // A watch names imported state like every other use: `cart.count`
        // (decision STA-06); a bare `count` from a module imported by name
        // is out of scope.
        let location = watch.location.clone();
        for target in &mut watch.targets {
            // Only `state: public:` of another file may be watched
            // (state.md; SEM005, like a read of it).
            walker.private_watch_target(target, &location);
            walker.variable(target, &location);
        }
        walker.block(&mut watch.body);
    }
    for test in &mut hir.tests {
        walker.block(&mut test.body);
    }
    for capability in &mut hir.capabilities {
        for method in &mut capability.methods {
            let location = method.location.clone();
            for param in &mut method.parameters {
                walker.type_names(&mut param.param_type, &location);
            }
            walker.type_names(&mut method.return_type, &location);
        }
    }
    walker.errors
}

/// Give the classes a file declares the internal names the merge chose for
/// them (decision MOD-17); references are rewritten by `apply_import_scope`.
pub fn rename_declared_classes(hir: &mut HirProgram, renames: &HashMap<String, String>) {
    if renames.is_empty() {
        return;
    }
    for class in &mut hir.classes {
        if let Some(internal) = renames.get(&class.name) {
            class.name = internal.clone();
        }
    }
}

struct Walker<'s, 'a> {
    /// Errors already reported, so one line reports a name once.
    reported: HashSet<(String, String, usize)>,
    scope: &'s ImportScope<'a>,
    scopes: Vec<HashSet<String>>,
    members: HashSet<String>,
    errors: Vec<CompilerError>,
}

impl<'a> Walker<'_, 'a> {
    fn is_local(&self, name: &str) -> bool {
        self.scopes.iter().any(|s| s.contains(name))
    }

    /// A name that the walker treats as a class reference.
    fn is_class_reference(&self, name: &str) -> bool {
        self.scope.foreign_classes.contains_key(name)
            || self.scope.class_renames.contains_key(name)
            || self.scope.ambiguous_classes.contains_key(name)
    }

    fn declare(&mut self, name: &str) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string());
        }
    }

    /// A name that stands for a module in `ns.member`, not a local variable.
    fn namespace(&self, name: &str) -> Option<&'a ModuleMembers> {
        if self.is_local(name) || self.members.contains(name) {
            return None;
        }
        self.scope.namespaces.get(name).copied()
    }

    /// Report a name out of reach with the code of its kind (decision 1.10,
    /// gap ECR-08): a function is FUNC001, a class SEM020, any other name
    /// SEM002.
    fn report(
        &mut self,
        message: String,
        help: String,
        location: &SourceLocation,
        code: &'static str,
    ) {
        if !crate::ast::is_user_source_location(location) {
            return;
        }
        // A type and a constructor on one line name the class twice.
        if !self
            .reported
            .insert((message.clone(), location.file.clone(), location.line))
        {
            return;
        }
        self.errors.push(CompilerError::semantic_error_with_code(
            message,
            Some(help),
            Some(location.clone()),
            code,
        ));
    }

    /// `ns.name(...)` where `ns` is a module namespace of this file: the
    /// internal function name, or an error.
    fn qualified_function(
        &mut self,
        ns: &str,
        name: &str,
        location: &SourceLocation,
    ) -> Option<Option<String>> {
        if let Some(members) = self.namespace(ns) {
            self.record_alias(ns, location);
            let found = members.function(name);
            let module = members.name.clone();
            if found.is_none() {
                self.report(
                    format!("Function '{}' not found in module '{}'", name, module),
                    format!("Module '{}' declares no function '{}'", module, name),
                    location,
                    "FUNC001",
                );
            }
            return Some(found);
        }
        self.not_a_namespace(ns, name, location);
        None
    }

    /// The arguments of `ns.name(...)` with named ones put in parameter
    /// order: a parameter left out takes its default (trailing ones are
    /// dropped, the type checker appends their typed default). `None` after
    /// reporting FUNC008-FUNC011.
    fn order_named_arguments(
        &mut self,
        ns: &str,
        name: &str,
        arguments: Vec<HirExpression>,
        labels: &[Option<String>],
        location: &SourceLocation,
    ) -> Option<Vec<HirExpression>> {
        use super::named_args::{match_arguments, CallArgument, CalleeParameters};
        let parameters = self.namespace(ns)?.parameters.get(name)?.clone();
        let names: Vec<String> = parameters.iter().map(|(n, _)| n.clone()).collect();
        let has_default: Vec<bool> = parameters.iter().map(|(_, d)| d.is_some()).collect();
        let call_arguments: Vec<CallArgument<'_>> = (0..arguments.len())
            .map(|i| CallArgument {
                label: labels.get(i).and_then(|l| l.as_deref()),
                location,
            })
            .collect();
        let slots = match match_arguments(
            &format!("{ns}.{name}"),
            &CalleeParameters {
                names: &names,
                has_default: &has_default,
            },
            &call_arguments,
            location,
        ) {
            Ok(slots) => slots,
            Err(error) => {
                self.errors.push(error);
                return None;
            }
        };
        let used = slots.iter().rposition(Option::is_some).map_or(0, |i| i + 1);
        let mut arguments: Vec<Option<HirExpression>> = arguments.into_iter().map(Some).collect();
        let mut ordered = Vec::with_capacity(used);
        for (i, slot) in slots.iter().take(used).enumerate() {
            match slot {
                Some(index) => ordered.push(arguments[*index].take()?),
                None => ordered.push(parameters[i].1.clone()?),
            }
        }
        Some(ordered)
    }

    /// SEM005 for `watch ns.name:` when `name` is private state of the
    /// module `ns`.
    fn private_watch_target(&mut self, target: &str, location: &SourceLocation) {
        let Some((ns, member)) = target.split_once('.') else {
            return;
        };
        let Some(members) = self.namespace(ns) else {
            return;
        };
        if !members
            .state
            .iter()
            .any(|(n, private)| n == member && *private)
        {
            return;
        }
        let module = members
            .name
            .rsplit('/')
            .next()
            .unwrap_or(&members.name)
            .to_string();
        self.report(
            format!("'{member}' is private and cannot be accessed from outside '{module}'"),
            format!("Only state under `state: public:` can be watched from another file: move '{member}' under `public:` in '{module}'"),
            location,
            "SEM005",
        );
    }

    /// `ns.name` read or written, where `ns` is a module namespace.
    fn qualified_state(
        &mut self,
        ns: &str,
        name: &str,
        location: &SourceLocation,
    ) -> Option<Option<String>> {
        if let Some(members) = self.namespace(ns) {
            self.record_alias(ns, location);
            let found = members.state_var(name);
            let module = members.name.clone();
            if found.is_none() {
                self.report(
                    format!("'{}' not found in module '{}'", name, module),
                    format!("Module '{}' declares no state variable '{}'", module, name),
                    location,
                    "SEM002",
                );
            }
            return Some(found);
        }
        self.not_a_namespace(ns, name, location);
        None
    }

    /// Under `cln migrate`: the short name `name` at `location` becomes its
    /// qualified form (decision 2.3).
    fn record_rewrite(&self, name: &str, location: &SourceLocation) {
        if let Some(new) = self.scope.rewrites.get(name) {
            if crate::migrate::collector::active() && crate::ast::is_user_source_location(location)
            {
                crate::migrate::collector::record(
                    "import-path",
                    location.clone(),
                    crate::migrate::collector::SiteKind::RenameUses {
                        old: name.to_string(),
                        new: new.clone(),
                        before_dot: false,
                    },
                );
            }
        }
    }

    /// Under `cln migrate`: a needless nickname `ns` becomes the file name.
    fn record_alias(&self, ns: &str, location: &SourceLocation) {
        if let Some(stem) = self.scope.alias_rewrites.get(ns) {
            if crate::migrate::collector::active() && crate::ast::is_user_source_location(location)
            {
                crate::migrate::collector::record(
                    "import-alias",
                    location.clone(),
                    crate::migrate::collector::SiteKind::RenameUses {
                        old: ns.to_string(),
                        new: stem.clone(),
                        before_dot: true,
                    },
                );
            }
        }
    }

    /// A module of the program that this file does not import.
    fn is_other_module(&self, name: &str) -> bool {
        !self.is_local(name)
            && !self.members.contains(name)
            && !self.scope.namespaces.contains_key(name)
            && self.scope.other_modules.contains_key(name)
    }

    /// A module the file imported only by symbol (`import: utils.add`).
    fn is_symbol_only(&self, name: &str) -> bool {
        !self.is_local(name)
            && !self.members.contains(name)
            && self.scope.symbol_only_modules.contains(name)
    }

    /// `utils.mul()` after `import: utils.add`: `utils` was not imported as
    /// a module.
    fn not_a_namespace(&mut self, ns: &str, name: &str, location: &SourceLocation) {
        if self.is_other_module(ns) {
            // A file sees only what it imports (decision MOD-09).
            let path = self.scope.other_modules[ns].clone();
            if crate::migrate::collector::active() {
                if crate::ast::is_user_source_location(location) {
                    crate::migrate::collector::record(
                        "import-path",
                        location.clone(),
                        crate::migrate::collector::SiteKind::AddImport { path },
                    );
                }
            } else {
                self.report(
                    format!(
                        "'{ns}' is not imported in this file, so '{ns}.{name}' is not in scope"
                    ),
                    format!("add `{path}` to this file's import: section"),
                    location,
                    "SEM002",
                );
            }
            return;
        }
        if self.is_local(ns)
            || self.members.contains(ns)
            || self.scope.namespaces.contains_key(ns)
            || !self.scope.symbol_only_modules.contains(ns)
        {
            return;
        }
        self.report(
            format!("'{ns}' is not imported as a module, so '{ns}.{name}' is not in scope"),
            format!("write import: {ns} to use {ns}.{name}, or import: {ns}.{name}"),
            location,
            "SEM002",
        );
    }

    /// IMPORT005: a short name that two symbol imports bring in, or that
    /// the file both declares and imports. Nothing is chosen silently: the
    /// use is an error (decision MOD-17). Returns whether it reported.
    fn ambiguous_name(&mut self, name: &str, location: &SourceLocation) -> bool {
        let Some(sources) = self.scope.symbol_sources.get(name) else {
            return false;
        };
        let (message, help) = if sources.len() > 1 {
            (
                format!(
                    "'{}' is imported from both '{}' and '{}'",
                    name,
                    sources[0],
                    sources[1..].join("' and '")
                ),
                format!(
                    "Import the modules by name and write {}.{}",
                    sources[0], name
                ),
            )
        } else if self.scope.own.contains(name) {
            (
                format!(
                    "'{}' is both declared in this file and imported from '{}'",
                    name, sources[0]
                ),
                format!(
                    "Rename one of them, or import '{}' by name and write {}.{}",
                    sources[0], sources[0], name
                ),
            )
        } else {
            return false;
        };
        if crate::ast::is_user_source_location(location) {
            self.errors.push(CompilerError::semantic_error_with_code(
                message,
                Some(help),
                Some(location.clone()),
                "IMPORT005",
            ));
        }
        true
    }

    /// Rewrite a bare function name; reports a hidden one.
    fn function_name(&mut self, name: &mut String, location: &SourceLocation) {
        if self.members.contains(name.as_str()) || self.is_local(name) {
            return;
        }
        self.record_rewrite(name, location);
        if self.ambiguous_name(name, location) {
            return;
        }
        if let Some(internal) = self.scope.function_symbols.get(name.as_str()) {
            *name = internal.clone();
            return;
        }
        if self.scope.own.contains(name.as_str()) {
            return;
        }
        if let Some(help) = self.scope.hidden_functions.get(name.as_str()) {
            let message = format!("Function '{}' is not in scope", name);
            let help = help.clone();
            self.report(message, help, location, "FUNC001");
            return;
        }
        self.foreign_name(name, location, "FUNC001");
    }

    /// A public function or state name of a file this file does not import
    /// (decisions MOD-17, MOD-19): the file is added to `import:` and the
    /// name is reached through the file name.
    fn foreign_name(&mut self, name: &str, location: &SourceLocation, code: &'static str) {
        let Some((stem, path)) = self.scope.foreign_names.get(name).cloned() else {
            return;
        };
        if !crate::ast::is_user_source_location(location) {
            return;
        }
        if crate::migrate::collector::active() {
            crate::migrate::collector::record(
                "shared-import",
                location.clone(),
                crate::migrate::collector::SiteKind::AddImport { path },
            );
            crate::migrate::collector::record(
                "shared-import",
                location.clone(),
                crate::migrate::collector::SiteKind::RenameUses {
                    old: name.to_string(),
                    new: format!("{stem}.{name}"),
                    before_dot: false,
                },
            );
            return;
        }
        self.report(
            format!("'{name}' is declared in {path}, which this file does not import"),
            format!("add `{path}` to this file's import: section and write {stem}.{name}"),
            location,
            code,
        );
    }

    /// A class declared in a file this file does not import (decisions
    /// MOD-17, MOD-19): the file is added to `import:`; the class keeps its
    /// name.
    fn class_name(&mut self, name: &mut String, location: &SourceLocation) {
        if let Some(internal) = self.class_reference(name, location) {
            *name = internal;
        }
    }

    /// The internal name a class reference reaches when the program declares
    /// its name in two files (decision MOD-17); reports a use that could mean
    /// two classes (IMPORT005) or a class of a file this file does not import
    /// (SEM020).
    fn class_reference(&mut self, name: &str, location: &SourceLocation) -> Option<String> {
        let name = name.split('<').next().unwrap_or(name).trim();
        if self.is_local(name) || self.members.contains(name) {
            return None;
        }
        if let Some(files) = self.scope.ambiguous_classes.get(name).cloned() {
            self.report(
                format!(
                    "'{}' is declared in both '{}'",
                    name,
                    files.join("' and '")
                ),
                "Two files this file sees declare a class of this name: rename one of the classes, or use it only in a file that imports one of them".to_string(),
                location,
                "IMPORT005",
            );
            return None;
        }
        if let Some(internal) = self.scope.class_renames.get(name) {
            return Some(internal.clone());
        }
        let path = self.scope.foreign_classes.get(name).cloned()?;
        if !crate::ast::is_user_source_location(location) {
            return None;
        }
        if crate::migrate::collector::active() {
            crate::migrate::collector::record(
                "shared-import",
                location.clone(),
                crate::migrate::collector::SiteKind::AddImport { path },
            );
            return None;
        }
        self.report(
            format!("Class '{name}' is declared in {path}, which this file does not import"),
            format!("add `{path}` to this file's import: section"),
            location,
            "SEM020",
        );
        None
    }

    /// The class names a type mentions.
    fn type_names(&mut self, t: &mut super::HirType, fallback: &SourceLocation) {
        use super::HirType;
        match t {
            HirType::Named { name, location } => {
                let location = if location.line == 0 {
                    fallback
                } else {
                    location
                };
                let location = location.clone();
                self.class_name(name, &location);
            }
            HirType::List(inner) | HirType::Matrix(inner) | HirType::Optional(inner) => {
                self.type_names(inner, fallback)
            }
            HirType::Pairs(key, value) => {
                self.type_names(key, fallback);
                self.type_names(value, fallback);
            }
            _ => {}
        }
    }

    /// Rewrite a bare state variable name; reports a hidden one.
    fn state_name(&mut self, name: &mut String, location: &SourceLocation) {
        if self.members.contains(name.as_str()) || self.is_local(name) {
            return;
        }
        self.record_rewrite(name, location);
        if self.ambiguous_name(name, location) {
            return;
        }
        if let Some(internal) = self.scope.state_symbols.get(name.as_str()) {
            *name = internal.clone();
            return;
        }
        if self.scope.own.contains(name.as_str()) {
            return;
        }
        if let Some(help) = self.scope.hidden_state.get(name.as_str()) {
            let message = format!("Variable '{}' is not in scope", name);
            let help = help.clone();
            self.report(message, help, location, "SEM002");
            return;
        }
        self.foreign_name(name, location, "SEM002");
    }

    /// A bare name used as a value: a local, a state variable or a function
    /// reference.
    fn variable(&mut self, name: &mut String, location: &SourceLocation) {
        if let Some((ns, member)) = name.split_once('.') {
            let (ns, member) = (ns.to_string(), member.to_string());
            if let Some(Some(internal)) = self.qualified_state(&ns, &member, location) {
                *name = internal;
            }
            return;
        }
        if self.members.contains(name.as_str()) || self.is_local(name) {
            return;
        }
        if self.scope.class_renames.contains_key(name.as_str())
            || self.scope.ambiguous_classes.contains_key(name.as_str())
        {
            // A class name as a value: the right side of `is`, or the
            // receiver of a static method.
            self.class_name(name, location);
            return;
        }
        self.record_rewrite(name, location);
        if self.ambiguous_name(name, location) {
            return;
        }
        if let Some(internal) = self.scope.state_symbols.get(name.as_str()) {
            *name = internal.clone();
        } else if let Some(internal) = self.scope.function_symbols.get(name.as_str()) {
            *name = internal.clone();
        } else if self.scope.own.contains(name.as_str()) {
        } else if self.scope.hidden_state.contains_key(name.as_str()) {
            self.state_name(name, location);
        } else if self.scope.foreign_classes.contains_key(name.as_str()) {
            self.class_name(name, location);
        } else {
            self.function_name(name, location);
        }
    }

    fn function(&mut self, function: &mut HirFunction) {
        let location = function.location.clone();
        for param in &mut function.parameters {
            self.type_names(&mut param.param_type, &location);
        }
        if let Some(t) = &mut function.return_type {
            self.type_names(t, &location);
        }
        self.scopes.push(HashSet::new());
        for param in &function.parameters {
            self.declare(&param.name);
        }
        for param in &mut function.parameters {
            if let Some(default) = &mut param.default_value {
                self.expression(default);
            }
        }
        self.block(&mut function.body);
        self.scopes.pop();
    }

    fn class(&mut self, class: &mut HirClass) {
        let class_location = class.location.clone();
        if let Some(parent) = &mut class.parent {
            self.class_name(parent, &class_location);
        }
        for field in &mut class.fields {
            let location = if field.location.line == 0 {
                class_location.clone()
            } else {
                field.location.clone()
            };
            self.type_names(&mut field.field_type, &location);
        }
        for method in &mut class.methods {
            let location = method.location.clone();
            for param in &mut method.parameters {
                self.type_names(&mut param.param_type, &location);
            }
            self.type_names(&mut method.return_type, &location);
        }
        if let Some(ctor) = &mut class.constructor {
            for param in &mut ctor.parameters {
                self.type_names(&mut param.param_type, &class_location);
            }
        }
        let outer = std::mem::take(&mut self.members);
        self.members
            .extend(class.fields.iter().map(|f| f.name.clone()));
        self.members
            .extend(class.methods.iter().map(|m| m.name.clone()));

        for field in &mut class.fields {
            if let Some(init) = &mut field.initializer {
                self.expression(init);
            }
        }
        if let Some(ctor) = &mut class.constructor {
            // The automatic constructor takes the fields with their
            // initializers as default values (decision 2.10).
            for param in &mut ctor.parameters {
                if let Some(default) = &mut param.default_value {
                    self.expression(default);
                }
            }
            self.scopes.push(HashSet::new());
            for param in &ctor.parameters {
                self.declare(&param.name);
            }
            self.block(&mut ctor.body);
            self.scopes.pop();
        }
        for method in &mut class.methods {
            self.scopes.push(HashSet::new());
            for param in &method.parameters {
                self.declare(&param.name);
            }
            for param in &mut method.parameters {
                if let Some(default) = &mut param.default_value {
                    self.expression(default);
                }
            }
            self.block(&mut method.body);
            self.scopes.pop();
        }
        for invariant in &mut class.invariants {
            self.expression(&mut invariant.condition);
        }
        self.members = outer;
    }

    fn state_block(&mut self, block: &mut HirStateBlock) {
        for decl in &mut block.declarations {
            self.expression(&mut decl.initializer);
        }
        for computed in &mut block.computed {
            self.block(&mut computed.body);
        }
        for rule in &mut block.rules {
            self.expression(&mut rule.condition);
        }
    }

    fn block(&mut self, block: &mut HirBlock) {
        self.scopes.push(HashSet::new());
        for statement in &mut block.statements {
            self.statement(statement);
        }
        self.scopes.pop();
    }

    fn statement(&mut self, statement: &mut HirStatement) {
        match statement {
            HirStatement::VariableDeclaration {
                name,
                initializer,
                var_type,
                location,
                ..
            } => {
                let location = location.clone();
                self.type_names(var_type, &location);
                if let Some(init) = initializer {
                    self.expression(init);
                }
                self.declare(name);
            }
            HirStatement::Assignment { target, value, .. } => {
                self.expression(value);
                if let Some((name, module, location)) = self.imported_state_target(target) {
                    self.state_changed_outside(&name, &module, &location);
                }
                self.lvalue(target);
            }
            HirStatement::Expression { expression, .. }
            | HirStatement::Print { expression, .. } => self.expression(expression),
            HirStatement::Background {
                expression,
                handler,
                ..
            } => {
                self.expression(expression);
                if let Some(handler) = handler {
                    self.block(handler);
                }
            }
            HirStatement::Return { value, .. } => {
                if let Some(value) = value {
                    self.expression(value);
                }
            }
            HirStatement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                self.expression(condition);
                self.block(then_branch);
                if let Some(else_branch) = else_branch {
                    self.block(else_branch);
                }
            }
            HirStatement::For {
                variable,
                iterable,
                body,
                ..
            } => {
                self.expression(iterable);
                self.scopes.push(HashSet::from([variable.clone()]));
                self.block(body);
                self.scopes.pop();
            }
            HirStatement::While {
                condition, body, ..
            } => {
                self.expression(condition);
                self.block(body);
            }
            HirStatement::LaterAssignment {
                variable,
                declared_type,
                expression,
                location,
            } => {
                if let Some(t) = declared_type {
                    let location = location.clone();
                    self.type_names(t, &location);
                }
                self.expression(expression);
                self.declare(variable);
            }
            HirStatement::Require { condition, .. } | HirStatement::Ensure { condition, .. } => {
                self.expression(condition)
            }
            HirStatement::Break { .. } | HirStatement::Continue { .. } => {}
        }
    }

    /// `(state name, module)` when `expression` names a state variable of
    /// an imported file: `cart.count`, or a name imported by itself.
    fn imported_state(&self, expression: &HirExpression) -> Option<(String, String)> {
        match expression {
            HirExpression::FieldAccess { object, field, .. } => {
                let HirExpression::Variable { name: ns, .. } = object.as_ref() else {
                    return None;
                };
                let members = self.namespace(ns)?;
                members.state_var(field)?;
                Some((field.clone(), members.name.clone()))
            }
            HirExpression::Variable { name, .. } => self.imported_state_name(name),
            _ => None,
        }
    }

    /// `(state name, module)` for `ns.member` or a bare imported state name.
    fn imported_state_name(&self, name: &str) -> Option<(String, String)> {
        if let Some((ns, member)) = name.split_once('.') {
            let members = self.namespace(ns)?;
            members.state_var(member)?;
            return Some((member.to_string(), members.name.clone()));
        }
        if self.members.contains(name) || self.is_local(name) || self.scope.own.contains(name) {
            return None;
        }
        self.scope.state_symbols.get(name)?;
        let module = self
            .scope
            .symbol_sources
            .get(name)
            .and_then(|m| m.first().cloned())
            .unwrap_or_default();
        Some((name.to_string(), module))
    }

    /// The imported state an assignment target writes: the variable itself
    /// or one of its elements.
    fn imported_state_target(
        &self,
        target: &HirLValue,
    ) -> Option<(String, String, SourceLocation)> {
        match target {
            HirLValue::Variable { name, location } => self
                .imported_state_name(name)
                .map(|(n, m)| (n, m, location.clone())),
            HirLValue::FieldAccess {
                object,
                field,
                location,
            } => {
                let HirExpression::Variable { name: ns, .. } = object.as_ref() else {
                    return None;
                };
                let members = self.namespace(ns)?;
                members.state_var(field)?;
                Some((field.clone(), members.name.clone(), location.clone()))
            }
            HirLValue::Index {
                array, location, ..
            } => self
                .imported_state(array)
                .map(|(n, m)| (n, m, location.clone())),
        }
    }

    /// STATE007 (STA-04, MOD-16): only the file that declares state changes
    /// it; other files read and watch it.
    fn state_changed_outside(&mut self, name: &str, module: &str, location: &SourceLocation) {
        if !crate::ast::is_user_source_location(location) {
            return;
        }
        self.errors.push(CompilerError::semantic_error_with_code(
            format!(
                "state `{}` belongs to `{}`; change it through that file's functions",
                name, module
            ),
            Some(
                "this changes state declared in another file: call one of its public functions instead"
                    .to_string(),
            ),
            Some(location.clone()),
            "STATE007",
        ));
    }

    fn lvalue(&mut self, target: &mut HirLValue) {
        match target {
            HirLValue::Variable { name, location } => {
                let location = location.clone();
                self.variable(name, &location);
            }
            HirLValue::FieldAccess {
                object,
                field,
                location,
            } => {
                if let HirExpression::Variable { name: ns, .. } = object.as_ref() {
                    let ns = ns.clone();
                    if let Some(found) = self.qualified_state(&ns, field, location) {
                        if let Some(internal) = found {
                            *target = HirLValue::Variable {
                                name: internal,
                                location: location.clone(),
                            };
                        }
                        return;
                    }
                }
                self.expression(object);
            }
            HirLValue::Index { array, index, .. } => {
                self.expression(array);
                self.expression(index);
            }
        }
    }

    /// Replace `ns.fn(args)` / `ns.state` with the member it names.
    /// `Some(())` when `expression` was a qualified reference (handled,
    /// whether or not it resolved).
    fn qualified(&mut self, expression: &mut HirExpression) -> Option<()> {
        let (ns, name, arguments, location) = match expression {
            HirExpression::NamespaceCall {
                namespace,
                function,
                arguments,
                location,
            } => (
                namespace.clone(),
                function.clone(),
                Some(std::mem::take(arguments)),
                location.clone(),
            ),
            HirExpression::StaticMethodCall {
                namespace,
                class_name,
                method,
                arguments,
                location,
            } if namespace.is_empty() => (
                class_name.clone(),
                method.clone(),
                Some(std::mem::take(arguments)),
                location.clone(),
            ),
            HirExpression::MethodCall {
                receiver,
                method,
                arguments,
                argument_labels,
                location,
            } if (argument_labels.is_empty()
                || matches!(receiver.as_ref(), HirExpression::Variable { name, .. } if self.namespace(name).is_some()))
                && matches!(receiver.as_ref(), HirExpression::Variable { name, .. } if self.namespace(name).is_some() || self.is_symbol_only(name) || self.is_other_module(name)) =>
            {
                let HirExpression::Variable { name: ns, .. } = receiver.as_ref() else {
                    return None;
                };
                let ns = ns.clone();
                let mut taken = std::mem::take(arguments);
                if argument_labels.iter().any(Option::is_some) {
                    let labels = std::mem::take(argument_labels);
                    match self.order_named_arguments(&ns, method, taken, &labels, location) {
                        Some(ordered) => taken = ordered,
                        // Reported; the call is left as an empty call.
                        None => taken = Vec::new(),
                    }
                }
                (ns, method.clone(), Some(taken), location.clone())
            }
            HirExpression::FieldAccess {
                object,
                field,
                location,
            } => {
                let HirExpression::Variable { name: ns, .. } = object.as_ref() else {
                    return None;
                };
                let (ns, field, location) = (ns.clone(), field.clone(), location.clone());
                // `Entity.data.query()` on an entity whose file name is its
                // class name: the data companion's accessor (data.md §3.5),
                // not a state variable of the module.
                if field == "data"
                    && self
                        .namespace(&ns)
                        .is_some_and(|members| members.state_var("data").is_none())
                {
                    return None;
                }
                let found = self.qualified_state(&ns, &field, &location)?;
                if let Some(internal) = found {
                    *expression = HirExpression::Variable {
                        name: internal,
                        location,
                    };
                }
                return Some(());
            }
            _ => return None,
        };
        let mut arguments = arguments.unwrap_or_default();
        let call = self.qualified_function(&ns, &name, &location);
        match call {
            Some(Some(internal)) => {
                for arg in &mut arguments {
                    self.expression(arg);
                }
                *expression = HirExpression::Call {
                    function: internal,
                    arguments,
                    location,
                };
                Some(())
            }
            Some(None) => Some(()),
            None => {
                // Not a module of this file: put the arguments back untouched
                // and let the later stages resolve the call.
                match expression {
                    HirExpression::NamespaceCall { arguments: a, .. }
                    | HirExpression::StaticMethodCall { arguments: a, .. }
                    | HirExpression::MethodCall { arguments: a, .. } => *a = arguments,
                    _ => {}
                }
                None
            }
        }
    }

    fn expression(&mut self, expression: &mut HirExpression) {
        if self.qualified(expression).is_some() {
            return;
        }
        match expression {
            HirExpression::Literal { .. } => {}
            HirExpression::Variable { name, location } => {
                let location = location.clone();
                self.variable(name, &location);
            }
            HirExpression::BinaryOp { left, right, .. } => {
                self.expression(left);
                self.expression(right);
            }
            HirExpression::UnaryOp { operand, .. } => self.expression(operand),
            HirExpression::Call {
                function,
                arguments,
                location,
            } => {
                let location = location.clone();
                if let Some((ns, member)) = function.split_once('.') {
                    let (ns, member) = (ns.to_string(), member.to_string());
                    if let Some(Some(internal)) = self.qualified_function(&ns, &member, &location) {
                        *function = internal;
                    }
                } else if self.is_class_reference(function) {
                    self.class_name(function, &location);
                } else {
                    self.function_name(function, &location);
                }
                for arg in arguments {
                    self.expression(arg);
                }
            }
            HirExpression::MethodCall {
                receiver,
                arguments,
                method,
                location,
                ..
            } => {
                // STATE007: an in-place change of another file's state.
                if matches!(
                    method.as_str(),
                    "add" | "addAll" | "insert" | "remove" | "removeLast" | "removeAt" | "clear"
                ) {
                    if let Some((name, module)) = self.imported_state(receiver) {
                        let location = location.clone();
                        self.state_changed_outside(&name, &module, &location);
                    }
                }
                self.expression(receiver);
                for arg in arguments {
                    self.expression(arg);
                }
            }
            HirExpression::FieldAccess { object, .. } => self.expression(object),
            HirExpression::Index { array, index, .. } => {
                self.expression(array);
                self.expression(index);
            }
            HirExpression::Array { elements, .. } => {
                for element in elements {
                    self.expression(element);
                }
            }
            HirExpression::Constructor {
                class_name,
                arguments,
                location,
            } => {
                let location = location.clone();
                self.class_name(class_name, &location);
                for arg in arguments {
                    self.expression(arg);
                }
            }
            HirExpression::StaticMethodCall {
                namespace,
                class_name,
                arguments,
                location,
                ..
            } => {
                if namespace.is_empty() {
                    let location = location.clone();
                    self.class_name(class_name, &location);
                }
                for arg in arguments {
                    self.expression(arg);
                }
            }
            HirExpression::NamespaceCall {
                namespace,
                arguments,
                location,
                ..
            } => {
                // `Row.make()` on a class of the program.
                if self.is_class_reference(namespace) {
                    let location = location.clone();
                    self.class_name(namespace, &location);
                }
                for arg in arguments {
                    self.expression(arg);
                }
            }
            HirExpression::BaseCall { arguments, .. } => {
                for arg in arguments {
                    self.expression(arg);
                }
            }
            HirExpression::Cast {
                expression,
                target_type,
                location,
            } => {
                let location = location.clone();
                self.type_names(target_type, &location);
                self.expression(expression)
            }
            HirExpression::OnError {
                expression,
                fallback,
                ..
            } => {
                self.expression(expression);
                self.expression(fallback);
            }
            HirExpression::Conditional {
                condition,
                then_expr,
                else_expr,
                ..
            } => {
                self.expression(condition);
                self.expression(then_expr);
                self.expression(else_expr);
            }
            HirExpression::Range {
                start, end, step, ..
            } => {
                self.expression(start);
                self.expression(end);
                if let Some(step) = step {
                    self.expression(step);
                }
            }
            HirExpression::ObjectLiteral { fields, .. } => {
                for (_, value) in fields {
                    self.expression(value);
                }
            }
        }
    }
}
