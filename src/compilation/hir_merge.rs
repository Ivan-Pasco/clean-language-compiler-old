//! Merging every module of a project into one HIR program.
//!
//! Each module is compiled to HIR on its own. Before resolution the modules
//! become one program, and on the way each file gets the scope it is
//! entitled to (spec 18 "Visibility Model", decisions MOD-09, MOD-17, MOD-19):
//!
//! 1. [`ProgramScope`] looks at the whole program once: private names two
//!    files share, class names two files declare, which files are imported
//!    and which names are library namespaces.
//! 2. [`ProgramScope::scoped_hir`] rewrites one module's HIR to that scope:
//!    private renames, class renames and the names its imports reach.
//! 3. [`MergedProgram`] collects the scoped modules: functions (SEM003 on a
//!    redefinition), classes, state, screens, and each file's `start:`.
//! 4. [`MergedProgram::finish`] lowers the non-entry `start:` bodies and
//!    builds the program's `start`.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::ast::{self, SourceLocation};
use crate::compilation::multi_file_compiler::MultiFileCompiler;
use crate::compilation::{CompilationModuleId, CompilationUnit, CompiledModule, NamedImportKind};
use crate::error::CompilerError;
use crate::hir::module_scope::{
    apply_import_scope, rename_declared_classes, ImportScope, ImportedModule, ModuleMembers,
};
use crate::hir::private_scope::{apply_renames, plan_renames, ModuleDeclarations, PrivateRenames};
use crate::hir::validator_gen::GENERATED_FILE as VALIDATOR_GENERATED_FILE;
use crate::hir::{
    HirBlock, HirCapability, HirClass, HirExpression, HirExternalFunction, HirFunction, HirImport,
    HirProgram, HirScreenBlock, HirStateBlock, HirStatement, HirTest, HirWatchBlock,
};
use crate::plugins::PluginRegistry;

/// Namespaces of the built-in libraries (`math.sqrt()`, `db.query()`): a file
/// named like one is not reached through it.
const LIBRARY_NAMESPACES: [&str; 19] = [
    "math",
    "string",
    "list",
    "json",
    "validator",
    "input",
    "file",
    "fs",
    "bytes",
    "http",
    "crypto",
    "jwt",
    "db",
    "auth",
    "req",
    "session",
    "server",
    "env",
    "time",
];

/// Merge every module of `unit`, in compilation order, into one program.
///
/// A client build (`client_mode`) leaves out server-only modules (see
/// [`is_server_only_module`]) and keeps only the state initialization of
/// every `start:` body that is not browser-safe plugin output.
pub(crate) fn merge_modules(
    unit: &CompilationUnit,
    entry_path: &Path,
    client_mode: bool,
    registry: Option<&PluginRegistry>,
) -> Result<HirProgram, Vec<CompilerError>> {
    let scope = ProgramScope::new(unit, registry);
    let mut merged = MergedProgram::default();
    for module_id in &unit.compilation_order {
        let Some(module) = unit.get_module(*module_id) else {
            continue;
        };
        // The entry module is exempt: its `start` is compiler-controlled
        // through the `client_init` lifecycle slot (see
        // `PluginExpander::expand_program` → `prepend_to_start`), so dropping
        // it would drop every statement the slot produced. Preamble helpers
        // that would misbehave in a browser are removed later by the codegen
        // tree-shaker: the browser `_start` does not reach them.
        if client_mode && !module.is_entry && is_server_only_module(&module.name, &module.file_path)
        {
            tracing::debug!(
                module = %module.name,
                path = %module.file_path.display(),
                "client_mode: skipping server-only module"
            );
            continue;
        }
        let scoped = scope.scoped_hir(module, &mut merged.import_scope_errors);
        if let Some(hir) = scoped.as_ref().or(module.hir.as_ref()) {
            let imported = module.shared || scope.imported_anywhere.contains(module_id);
            merged.add_module(module, hir, imported, client_mode);
        }
    }
    merged.finish(entry_path, client_mode, registry)
}

/// Facts about the whole program that decide each file's scope.
struct ProgramScope<'a> {
    unit: &'a CompilationUnit,
    /// Internal names for private members that another file also declares.
    private_renames: HashMap<CompilationModuleId, PrivateRenames>,
    /// What each file declares, for the files that import it.
    module_members: HashMap<CompilationModuleId, ModuleMembers>,
    /// A class name two or more files declare -> the declaring files.
    clashing_classes: HashMap<String, Vec<CompilationModuleId>>,
    /// Every class name of the program.
    class_names: HashSet<String>,
    /// Files some other file imports (by name or by file path).
    imported_anywhere: HashSet<CompilationModuleId>,
    /// Names that are library namespaces, built-in or from a plugin.
    library_namespaces: HashSet<String>,
}

/// One file's view of the clashing class names: its own clashing classes ->
/// internal name, the clashing names it sees once -> internal name, and the
/// names it sees twice or more -> the declaring files.
type ClassScope = (
    HashMap<String, String>,
    HashMap<String, String>,
    HashMap<String, Vec<String>>,
);

/// The public functions and state of files a file does not import (name ->
/// (file name, import path)), and their classes (name -> import path).
type ForeignNames = (HashMap<String, (String, String)>, HashMap<String, String>);

impl<'a> ProgramScope<'a> {
    fn new(unit: &'a CompilationUnit, registry: Option<&PluginRegistry>) -> Self {
        let (private_renames, module_members) = private_scopes(unit);
        let class_names = unit
            .modules
            .values()
            .filter_map(|m| m.hir.as_ref())
            .flat_map(|h| h.classes.iter().map(|c| c.name.clone()))
            .collect();
        let imported_anywhere = unit.modules.values().flat_map(imported_ids).collect();
        Self {
            unit,
            private_renames,
            module_members,
            clashing_classes: clashing_classes(unit),
            class_names,
            imported_anywhere,
            library_namespaces: library_namespaces(registry),
        }
    }

    /// `module`'s HIR rewritten to the scope the file is entitled to, or
    /// `None` when its HIR needs no change. Errors in the file's use of
    /// names (SEM007, IMPORT005, ...) are added to `errors`.
    fn scoped_hir(
        &self,
        module: &CompiledModule,
        errors: &mut Vec<CompilerError>,
    ) -> Option<HirProgram> {
        let mut scoped = match (&module.hir, self.private_renames.get(&module.id)) {
            (Some(hir), Some(renames)) if !renames.is_empty() => {
                let mut hir = hir.clone();
                apply_renames(&mut hir, renames);
                Some(hir)
            }
            _ => None,
        };
        let (own_classes, class_renames, ambiguous_classes) = self.class_scope(module);
        if !own_classes.is_empty() {
            if let Some(mut hir) = scoped.take().or_else(|| module.hir.clone()) {
                rename_declared_classes(&mut hir, &own_classes);
                scoped = Some(hir);
            }
        }
        if module.plugin_generated {
            return scoped;
        }
        let (foreign_names, foreign_classes) = self.foreign_names(module);
        let other_modules = self.other_modules(module);
        let needs_import_scope = !class_renames.is_empty()
            || !ambiguous_classes.is_empty()
            || !module.named_imports.is_empty()
            || !module.file_imports.is_empty()
            || !other_modules.is_empty()
            || !foreign_names.is_empty()
            || !foreign_classes.is_empty();
        if !needs_import_scope {
            return scoped;
        }
        let source = scoped.as_ref().or(module.hir.as_ref())?;
        let imports = self.imported_modules(module);
        let mut scope = ImportScope::new(self.own_names(module, source), &imports);
        scope.other_modules = other_modules;
        scope.foreign_names = foreign_names;
        scope.foreign_classes = foreign_classes;
        scope.class_renames = class_renames;
        scope.ambiguous_classes = ambiguous_classes;
        if crate::migrate::collector::active() {
            self.add_migration_rewrites(&mut scope, module, source);
        }
        let mut hir = source.clone();
        errors.extend(apply_import_scope(&mut hir, &scope));
        Some(hir)
    }

    /// The modules `module` imports by name, with what each declares.
    fn imported_modules(&self, module: &CompiledModule) -> Vec<ImportedModule<'_>> {
        module
            .named_imports
            .iter()
            .filter_map(|import| {
                let members = self.module_members.get(&import.target)?;
                let joined = module.file_imports.contains(&import.target);
                Some(match &import.kind {
                    NamedImportKind::Module { namespace, module } => ImportedModule::Module {
                        namespace: namespace.clone(),
                        written: module.clone(),
                        members,
                        joined,
                    },
                    NamedImportKind::Symbol {
                        symbol,
                        local,
                        module,
                    } => ImportedModule::Symbol {
                        symbol: symbol.clone(),
                        local: local.clone(),
                        written: module.clone(),
                        members,
                        joined,
                    },
                })
            })
            .collect()
    }

    /// The names `module` reaches unqualified: its own functions and state,
    /// and those of the files it joins by a file-path import (they share its
    /// namespace).
    fn own_names(&self, module: &CompiledModule, source: &HirProgram) -> HashSet<String> {
        let mut own: HashSet<String> = source.functions.iter().map(|f| f.name.clone()).collect();
        if let Some(state) = &source.state {
            own.extend(state.declarations.iter().map(|d| d.name.clone()));
            own.extend(state.computed.iter().map(|c| c.name.clone()));
        }
        for joined in &module.file_imports {
            if let Some(members) = self.module_members.get(joined) {
                own.extend(members.functions.iter().map(|(n, _)| n.clone()));
                own.extend(members.state.iter().map(|(n, _)| n.clone()));
            }
        }
        own
    }

    /// Under `cln migrate`: the old import forms' uses, written the new way
    /// (decision 2.3). Short names from a quoted path or a single-function
    /// import get the file name in front; a needless nickname becomes the
    /// file name.
    fn add_migration_rewrites(
        &self,
        scope: &mut ImportScope<'_>,
        module: &CompiledModule,
        source: &HirProgram,
    ) {
        let stem = |name: &str| name.rsplit(['/', '.']).next().unwrap_or(name).to_string();
        let own_names: HashSet<String> = source
            .functions
            .iter()
            .map(|f| f.name.clone())
            .chain(
                source
                    .state
                    .iter()
                    .flat_map(|s| s.declarations.iter().map(|d| d.name.clone())),
            )
            .collect();
        for joined in &module.file_imports {
            let (Some(members), Some(target)) = (
                self.module_members.get(joined),
                self.unit.get_module(*joined),
            ) else {
                continue;
            };
            let prefix = file_stem(&target.file_path);
            for (name, is_private) in members.functions.iter().chain(members.state.iter()) {
                if !is_private && !own_names.contains(name) {
                    scope
                        .rewrites
                        .insert(name.clone(), format!("{prefix}.{name}"));
                }
            }
        }
        let mut stems: HashMap<String, usize> = HashMap::new();
        for import in &module.named_imports {
            if let NamedImportKind::Module { module, .. } = &import.kind {
                *stems.entry(stem(module)).or_default() += 1;
            }
        }
        for import in &module.named_imports {
            match &import.kind {
                NamedImportKind::Module { namespace, module } => {
                    let file = stem(module);
                    if *namespace != file && stems.get(&file) == Some(&1) {
                        scope.alias_rewrites.insert(namespace.clone(), file);
                    }
                }
                NamedImportKind::Symbol {
                    symbol,
                    local,
                    module,
                } => {
                    scope
                        .rewrites
                        .insert(local.clone(), format!("{}.{symbol}", stem(module)));
                }
            }
        }
    }

    /// How `module` sees the class names two files declare (decision
    /// MOD-17): both declarations stay, each under a file-qualified internal
    /// name. A file that sees one of them reaches that one; a use in a file
    /// that sees two is IMPORT005 (module_scope.rs).
    fn class_scope(&self, module: &CompiledModule) -> ClassScope {
        let mut own = HashMap::new();
        let mut seen_once = HashMap::new();
        let mut ambiguous = HashMap::new();
        if self.clashing_classes.is_empty() || module.plugin_generated {
            return (own, seen_once, ambiguous);
        }
        let mut visible = imported_ids(module);
        visible.insert(module.id);
        for (name, ids) in &self.clashing_classes {
            if ids.contains(&module.id) {
                own.insert(name.clone(), internal_class_name(name, module));
            }
            let seen: Vec<_> = ids
                .iter()
                .filter(|id| visible.contains(id))
                .filter_map(|id| self.unit.get_module(*id))
                .collect();
            match seen.as_slice() {
                [] => {}
                [one] => {
                    seen_once.insert(name.clone(), internal_class_name(name, one));
                }
                many => {
                    let files = many
                        .iter()
                        .map(|m| {
                            MultiFileCompiler::root_relative(&self.unit.project_root, &m.file_path)
                                .map(|p| format!("{p}.cln"))
                                .unwrap_or_else(|| m.file_path.display().to_string())
                        })
                        .collect();
                    ambiguous.insert(name.clone(), files);
                }
            }
        }
        (own, seen_once, ambiguous)
    }

    /// The modules `module` can be told to import (decision MOD-09): every
    /// file of the program brought in by an import, except the ones it
    /// imports itself, as file name -> import path. Files of `shared:`
    /// folders and files a plugin made are joined to the program, not
    /// imported.
    fn other_modules(&self, module: &CompiledModule) -> HashMap<String, String> {
        let mut others = HashMap::new();
        let own_targets = imported_ids(module);
        for (id, other) in &self.unit.modules {
            if other.id == module.id
                || other.plugin_generated
                || other.is_entry
                || own_targets.contains(id)
                || (!self.imported_anywhere.contains(id) && !other.shared)
            {
                continue;
            }
            let Some(stem) = other
                .file_path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
            else {
                continue;
            };
            if self.class_names.contains(&stem) || self.library_namespaces.contains(&stem) {
                continue;
            }
            let path = MultiFileCompiler::root_relative(&self.unit.project_root, &other.file_path)
                .unwrap_or_else(|| stem.clone());
            others.insert(stem, path);
        }
        others
    }

    /// What the program's other files declare that `module` does not import
    /// (decisions MOD-17, MOD-19). `shared:` folder files are files like any
    /// other: a file lists what it uses in `import:`.
    fn foreign_names(&self, module: &CompiledModule) -> ForeignNames {
        let mut names = HashMap::new();
        let mut classes = HashMap::new();
        if module.plugin_generated {
            return (names, classes);
        }
        let own_targets = imported_ids(module);
        let reachable_classes: HashSet<String> = own_targets
            .iter()
            .filter_map(|id| self.unit.get_module(*id))
            .chain(std::iter::once(module))
            .filter_map(|m| m.hir.as_ref())
            .flat_map(|h| h.classes.iter().map(|c| c.name.clone()))
            .collect();
        for (id, other) in &self.unit.modules {
            if other.id == module.id
                || other.plugin_generated
                || other.is_entry
                || own_targets.contains(id)
            {
                continue;
            }
            let Some(path) =
                MultiFileCompiler::root_relative(&self.unit.project_root, &other.file_path)
            else {
                continue;
            };
            let stem = file_stem(&other.file_path);
            if let Some(members) = self
                .module_members
                .get(id)
                .filter(|_| !self.library_namespaces.contains(&stem))
            {
                for (name, is_private) in members.functions.iter().chain(members.state.iter()) {
                    if !is_private {
                        names
                            .entry(name.clone())
                            .or_insert_with(|| (stem.clone(), path.clone()));
                    }
                }
            }
            if let Some(hir) = &other.hir {
                for class in &hir.classes {
                    if !reachable_classes.contains(&class.name)
                        && ast::is_user_source_location(&class.location)
                    {
                        classes
                            .entry(class.name.clone())
                            .or_insert_with(|| path.clone());
                    }
                }
            }
        }
        (names, classes)
    }
}

/// Private functions and state belong to their own file (spec 18
/// "Visibility Model"). A private name that another file also declares gets
/// a file-qualified internal name before the modules merge into one
/// namespace. Returns those renames and what each file declares.
fn private_scopes(
    unit: &CompilationUnit,
) -> (
    HashMap<CompilationModuleId, PrivateRenames>,
    HashMap<CompilationModuleId, ModuleMembers>,
) {
    let mut ids = Vec::new();
    let mut declarations = Vec::new();
    // Modules joined into another file's namespace by a file-path import.
    let file_joined: HashSet<_> = unit
        .compilation_order
        .iter()
        .filter_map(|id| unit.get_module(*id))
        .flat_map(|m| m.file_imports.iter().copied())
        .collect();
    for module_id in &unit.compilation_order {
        let Some(module) = unit.get_module(*module_id) else {
            continue;
        };
        let Some(hir) = &module.hir else { continue };
        if module.plugin_generated {
            continue;
        }
        ids.push(*module_id);
        declarations.push(ModuleDeclarations::collect(
            hir,
            &file_qualifier(&module.name),
            module.is_entry,
            !file_joined.contains(module_id),
            |f| ast::is_user_source_location(&f.location),
        ));
    }
    let plans = plan_renames(&declarations);
    let members = ids
        .iter()
        .zip(declarations.iter().zip(plans.iter()))
        .filter_map(|(id, (declared, renames))| {
            let module = unit.get_module(*id)?;
            Some((
                *id,
                ModuleMembers {
                    name: module.name.clone(),
                    functions: declared.functions.clone(),
                    state: declared.state.clone(),
                    renames: renames.clone(),
                    parameters: module
                        .hir
                        .as_ref()
                        .map(|hir| {
                            hir.functions
                                .iter()
                                .map(|f| {
                                    let params = f
                                        .parameters
                                        .iter()
                                        .map(|p| (p.name.clone(), p.default_value.clone()))
                                        .collect();
                                    (f.name.clone(), params)
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                },
            ))
        })
        .collect();
    (ids.into_iter().zip(plans).collect(), members)
}

/// Class names that two or more files written by the user declare, with the
/// declaring files.
fn clashing_classes(unit: &CompilationUnit) -> HashMap<String, Vec<CompilationModuleId>> {
    let mut declared: HashMap<String, Vec<CompilationModuleId>> = HashMap::new();
    for module_id in &unit.compilation_order {
        let Some(module) = unit.get_module(*module_id) else {
            continue;
        };
        let Some(hir) = &module.hir else { continue };
        if module.plugin_generated {
            continue;
        }
        for class in &hir.classes {
            if ast::is_user_source_location(&class.location)
                && class.location.file != VALIDATOR_GENERATED_FILE
            {
                let ids = declared.entry(class.name.clone()).or_default();
                if !ids.contains(module_id) {
                    ids.push(*module_id);
                }
            }
        }
    }
    declared.retain(|_, ids| ids.len() > 1);
    declared
}

/// Built-in library namespaces and the namespaces of the loaded plugins'
/// functions (`auth.login()` -> `auth`).
fn library_namespaces(registry: Option<&PluginRegistry>) -> HashSet<String> {
    crate::resolver::symbol_table::BUILTIN_NAMESPACES
        .iter()
        .map(|(n, _)| n.to_string())
        .chain(LIBRARY_NAMESPACES.iter().map(|n| n.to_string()))
        .chain(registry.into_iter().flat_map(|r| {
            r.language_to_bridge_map()
                .into_keys()
                .filter_map(|k| k.split_once('.').map(|(ns, _)| ns.to_string()))
                .collect::<Vec<_>>()
        }))
        .collect()
}

/// The modules `module` imports, by name or by file path.
fn imported_ids(module: &CompiledModule) -> HashSet<CompilationModuleId> {
    module
        .named_imports
        .iter()
        .map(|i| i.target)
        .chain(module.file_imports.iter().copied())
        .collect()
}

/// A module name made safe for an internal identifier.
fn file_qualifier(module_name: &str) -> String {
    module_name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// The internal name of class `name` declared in `module`.
fn internal_class_name(name: &str, module: &CompiledModule) -> String {
    format!("{name}__{}", file_qualifier(&module.name))
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default()
}

/// The program as the scoped modules are added to it.
#[derive(Default)]
struct MergedProgram {
    functions: Vec<HirFunction>,
    classes: Vec<HirClass>,
    capabilities: Vec<HirCapability>,
    imports: Vec<HirImport>,
    tests: Vec<HirTest>,
    externals: Vec<HirExternalFunction>,
    state: Option<HirStateBlock>,
    screen_blocks: Vec<HirScreenBlock>,
    watch_blocks: Vec<HirWatchBlock>,
    /// The entry file's `start`.
    start_function: Option<HirFunction>,
    /// The state initialization at the top of the entry's start body.
    entry_state_init: Vec<HirStatement>,
    /// Non-entry modules' `start:` bodies, in compilation order.
    module_starts: Vec<(String, HirFunction)>,
    strip_checks: bool,
    /// Every module's `HirProgram::module_calls`.
    module_calls: std::collections::HashSet<SourceLocation>,
    root_location: Option<SourceLocation>,
    /// Errors in how files use names (import scope, IMPORT006).
    import_scope_errors: Vec<CompilerError>,
    /// SEM003: a function two source files define.
    duplicate_functions: Vec<CompilerError>,
}

impl MergedProgram {
    /// Add one module's scoped HIR. `imported` is whether another file
    /// imports it (or it is a `shared:` folder file).
    fn add_module(
        &mut self,
        module: &CompiledModule,
        hir: &HirProgram,
        imported: bool,
        client_mode: bool,
    ) {
        self.add_functions(&hir.functions);
        self.add_classes(&hir.classes);
        self.module_calls.extend(hir.module_calls.iter().cloned());
        // Same-name capabilities from several modules are caught by the
        // resolver's SEM003 pass; keep the first.
        for cap in &hir.capabilities {
            if !self.capabilities.iter().any(|c| c.name == cap.name) {
                self.capabilities.push(cap.clone());
            }
        }
        // Every module's state joins the program's state. compilation_order
        // puts the entry last, so plugin-emitted globals of other modules
        // (frame.ui's `instance_<tag>`) come before the entry's own state.
        merge_hir_state(&mut self.state, hir.state.clone());
        // A screen declared in an imported module keeps its own state scope
        // exactly like one declared in the entry file (spec §23 "State in
        // Screens"), so every module contributes its screens.
        self.screen_blocks.extend(hir.screen_blocks.iter().cloned());
        if module.is_entry {
            self.start_function = hir.start_function.clone();
            self.entry_state_init = self
                .start_function
                .as_ref()
                .map(|start| state_init_prefix(start, hir.state.as_ref()))
                .unwrap_or_default();
            self.strip_checks = hir.strip_checks;
            self.watch_blocks = hir.watch_blocks.clone();
            self.root_location = Some(hir.location.clone());
            self.tests.extend(hir.tests.iter().cloned());
        } else if let Some(start) = &hir.start_function {
            self.add_module_start(module, hir, start, imported, client_mode);
        }
        self.imports.extend(hir.imports.iter().cloned());
        self.externals.extend(hir.externals.iter().cloned());
    }

    /// Keep the first function of each name. Plugin preamble injection on
    /// the entry module can re-emit helpers (e.g. `__redirect_0`) that a
    /// non-entry module's block expansion already generated; two copies
    /// would corrupt the export table (GEN002). Two functions written in
    /// source files with the same name are a redefinition (SEM003): keeping
    /// the first would silently call it from the module that wrote the
    /// second.
    fn add_functions(&mut self, functions: &[HirFunction]) {
        for func in functions {
            match self.functions.iter().find(|f| f.name == func.name) {
                None => self.functions.push(func.clone()),
                Some(existing)
                    if ast::is_user_source_location(&existing.location)
                        && ast::is_user_source_location(&func.location) =>
                {
                    self.duplicate_functions
                        .push(CompilerError::semantic_error_with_code(
                            format!(
                                "Function '{}' is defined in {} (line {}) and again in {} (line {})",
                                func.name,
                                existing.location.file,
                                existing.location.line,
                                func.location.file,
                                func.location.line
                            ),
                            Some(
                                "Imported modules share one function namespace; rename one of the functions"
                                    .to_string(),
                            ),
                            Some(func.location.clone()),
                            "SEM003",
                        ));
                }
                Some(_) => {}
            }
        }
    }

    /// The validator's shared classes are generated into every file that
    /// declares a `validator` block (hir/validator_gen.rs): keep one copy.
    fn add_classes(&mut self, classes: &[HirClass]) {
        for class in classes {
            let generated_twice = class.location.file == VALIDATOR_GENERATED_FILE
                && self
                    .classes
                    .iter()
                    .any(|c| c.name == class.name && c.location.file == VALIDATOR_GENERATED_FILE);
            if !generated_twice {
                self.classes.push(class.clone());
            }
        }
    }

    /// A non-entry module's `start:`. Only the program's entry file has
    /// `start:` (decision 2.4, batch 2): importing a file never runs code,
    /// and a file of a `shared:` folder is a file like any other (MOD-19).
    /// A browser build runs no module's own start code, only the
    /// initialization of its state.
    fn add_module_start(
        &mut self,
        module: &CompiledModule,
        hir: &HirProgram,
        start: &HirFunction,
        imported: bool,
        client_mode: bool,
    ) {
        if !module.plugin_generated && imported && ast::is_user_source_location(&start.location) {
            self.report_imported_start(module, start.location.clone());
        }
        let mut start = start.clone();
        if client_mode {
            start.body.statements = state_init_prefix(&start, hir.state.as_ref());
        }
        if !start.body.statements.is_empty() || !client_mode {
            self.module_starts.push((module.name.clone(), start));
        }
    }

    /// IMPORT006: an imported file has `start:`. Under `cln migrate` it is
    /// recorded as a to-do instead.
    fn report_imported_start(&mut self, module: &CompiledModule, location: SourceLocation) {
        if crate::migrate::collector::active() {
            crate::migrate::collector::record(
                "start-entry",
                location,
                crate::migrate::collector::SiteKind::Todo {
                    message: "only the entry file has `start:`: move this code into a public function and call it from the entry file's `start:`".to_string(),
                },
            );
        } else if crate::migrate::rules::enforced("start-entry") {
            let file_name = module
                .file_path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            self.import_scope_errors.push(CompilerError::import_error(
                "IMPORT006",
                format!("Only the program's entry file has `start:`; `{file_name}` is imported"),
                "Move this code into a public function of the file and call it from the entry file's `start:`".to_string(),
                Some(location),
            ));
        }
    }

    /// Build the program: lower the non-entry `start:` bodies, build its
    /// `start`, and report the errors found while merging.
    fn finish(
        mut self,
        entry_path: &Path,
        client_mode: bool,
        registry: Option<&PluginRegistry>,
    ) -> Result<HirProgram, Vec<CompilerError>> {
        let mut module_start_calls = self.lower_module_starts();
        if client_mode {
            // The user's `start:` is the server entry point (HTTP listener,
            // migrations, routes). With a `client_init` lifecycle slot the
            // expander already replaced the entry start body with only
            // browser-safe plugin output (expander.rs `expand_program`).
            // Without one, keep only the initialization of its state.
            let any_client_init =
                registry.is_some_and(|r| r.any_plugin_declares_lifecycle_slot("client_init"));
            if !any_client_init {
                if let Some(start) = &mut self.start_function {
                    start.body.statements = std::mem::take(&mut self.entry_state_init);
                }
            }
        }
        let location = self
            .root_location
            .take()
            .unwrap_or_else(|| entry_location(entry_path));
        if !module_start_calls.is_empty() {
            match &mut self.start_function {
                Some(start) => {
                    module_start_calls.append(&mut start.body.statements);
                    start.body.statements = module_start_calls;
                }
                None => {
                    self.start_function =
                        Some(start_function(module_start_calls, location.clone()));
                }
            }
        }
        // A client build always exports `_start`, even when the entry module
        // was dropped (an entry under `app/web/pages/`).
        if client_mode && self.start_function.is_none() {
            self.start_function = Some(start_function(Vec::new(), location.clone()));
        }

        if !self.import_scope_errors.is_empty() {
            return Err(self.import_scope_errors);
        }
        if !self.duplicate_functions.is_empty() {
            return Err(self.duplicate_functions);
        }
        Ok(HirProgram {
            functions: self.functions,
            classes: self.classes,
            start_function: self.start_function,
            imports: self.imports,
            tests: self.tests,
            state: self.state,
            watch_blocks: self.watch_blocks,
            externals: self.externals,
            screen_blocks: self.screen_blocks,
            capabilities: self.capabilities,
            strip_checks: self.strip_checks,
            module_calls: self.module_calls,
            location,
        })
    }

    /// Each module's `start:` is its own block with its own local scope, so
    /// two files may both declare `integer s` in their start bodies. Every
    /// non-entry start body becomes a function of its own; the returned
    /// calls run them, in compilation order, ahead of the entry start body
    /// (instead of one shared scope, which clashed with SEM007).
    fn lower_module_starts(&mut self) -> Vec<HirStatement> {
        let mut calls = Vec::new();
        for (module_name, module_start) in std::mem::take(&mut self.module_starts) {
            let base = file_qualifier(&module_name);
            let mut fn_name = format!("__module_start_{}", base);
            let mut suffix = 1;
            while self.functions.iter().any(|f| f.name == fn_name) {
                fn_name = format!("__module_start_{}_{}", base, suffix);
                suffix += 1;
            }
            let location = module_start.location.clone();
            calls.push(HirStatement::Expression {
                expression: HirExpression::Call {
                    function: fn_name.clone(),
                    arguments: Vec::new(),
                    location: location.clone(),
                },
                location: location.clone(),
            });
            self.functions.push(HirFunction {
                name: fn_name,
                parameters: Vec::new(),
                return_type: None,
                body: module_start.body,
                is_private: false,
                owner_screen: None,
                location,
            });
        }
        calls
    }
}

/// The program's `start` with `statements` as its body.
fn start_function(statements: Vec<HirStatement>, location: SourceLocation) -> HirFunction {
    HirFunction {
        name: "start".to_string(),
        parameters: Vec::new(),
        return_type: None,
        body: HirBlock {
            statements,
            location: location.clone(),
        },
        is_private: false,
        owner_screen: None,
        location,
    }
}

/// Line 1 of the entry file: the program's location when the entry module
/// gave none.
fn entry_location(entry_path: &Path) -> SourceLocation {
    SourceLocation {
        file: entry_path.to_string_lossy().to_string(),
        line: 1,
        column: 1,
        byte_start: None,
        byte_end: None,
    }
}

/// Merge two HIR state blocks: each module's `state:` declarations join the
/// program's state. Without this, plugin-emitted state blocks (e.g.
/// `state: <Class> instance_<tag> = <Class>()` from frame.ui's
/// `expand_component`) that live in component source files were dropped,
/// and the `client_init` splice's `instance_<tag>` reference resolved as
/// `Undefined variable`.
///
/// Semantics mirror the AST-level `merge_state_block` in `plugins::expander`:
/// declarations and computed values concatenate; the first non-empty rules
/// vec survives; scope and location are taken from the first block.
fn merge_hir_state(target: &mut Option<HirStateBlock>, incoming: Option<HirStateBlock>) {
    let Some(incoming) = incoming else {
        return;
    };
    match target {
        None => *target = Some(incoming),
        Some(existing) => {
            existing.declarations.extend(incoming.declarations);
            existing.computed.extend(incoming.computed);
            if existing.rules.is_empty() {
                existing.rules = incoming.rules;
            }
        }
    }
}

/// The statements at the top of `start` that give the state variables of
/// `state` their declared values (`HirBuilder` puts them there, located at
/// their declarations). A browser build keeps these and drops the rest.
fn state_init_prefix(start: &HirFunction, state: Option<&HirStateBlock>) -> Vec<HirStatement> {
    let Some(state) = state else {
        return Vec::new();
    };
    let declared: Vec<&SourceLocation> = state
        .declarations
        .iter()
        .map(|decl| &decl.location)
        .collect();
    start
        .body
        .statements
        .iter()
        .take_while(|statement| {
            let location = match statement {
                HirStatement::Assignment { location, .. }
                | HirStatement::Expression { location, .. } => location,
                _ => return false,
            };
            declared.contains(&location)
        })
        .cloned()
        .collect()
}

/// Returns true if a module is server-only and must be excluded from a
/// `frontend.wasm` build. Used by `compile_multi_file_client_mode`.
///
/// Heuristics, derived from the canonical app structure
/// (`foundation/docs/libraries/ui.md` §UI-S007):
///   - synthetic `__page_routes_generated` module → server-only
///   - file path contains `/server/`, `/backend/`, `/api/`, `/pages/`, or `routes` → server-only
///   - files in `app/auth/` → server-only: auth configuration (sessions, JWT,
///     roles) lives there and is server configuration
///     (`foundation/spec/framework/frame-server-semantics.md` SRV-I001)
///   - `.client.cln` companion files → client (kept)
///   - `/components/` files → client (kept)
///   - everything else → client (kept, may include shared utilities)
pub(crate) fn is_server_only_module(module_name: &str, file_path: &Path) -> bool {
    if module_name == "__page_routes_generated" {
        return true;
    }
    let path_str = file_path.to_string_lossy().replace('\\', "/");
    let file_stem = file_path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    // Explicit client companions are always kept.
    if file_stem.ends_with(".client") {
        return false;
    }
    // Components and shared client code are kept.
    if path_str.contains("/components/") {
        return false;
    }
    // Server-side modules are dropped.
    path_str.contains("/server/")
        || path_str.contains("/backend/")
        || path_str.contains("/api/")
        || path_str.contains("/pages/")
        || path_str.contains("/app/auth/")
        || file_stem == "routes"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_folder_modules_stay_out_of_the_browser_build() {
        // SRV-I001: auth configuration in app/auth/ is server-side. An
        // `auth:` block there used to be merged into frontend.wasm and fail
        // with BRIDGE-HOST-MISMATCH on `_session_get`.
        let p = std::path::Path::new("/proj/app/auth/auth.cln");
        assert!(is_server_only_module("auth", p));
        // Component and client code is still kept.
        let c = std::path::Path::new("/proj/app/ui/web/components/auth/Login.cln");
        assert!(!is_server_only_module("Login", c));
        let k = std::path::Path::new("/proj/app/ui/web/client/auth.cln");
        assert!(!is_server_only_module("auth", k));
    }
}
