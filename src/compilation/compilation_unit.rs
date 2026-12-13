//! Compilation Unit - Represents an entire Clean Language program
//!
//! A CompilationUnit encapsulates all the modules that make up a Clean program,
//! from the entry point file to all transitively imported modules.

use crate::ast::SourceLocation;
use crate::compilation::folders::ProjectFolder;
use crate::hir::HirProgram;
use crate::resolver::{GlobalSymbolTable, ResolvedHirProgram, SymbolId};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

/// Unique identifier for a module within a compilation unit
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CompilationModuleId(pub usize);

/// AST emitted by a plugin for a whole module, together with the plugin
/// that produced it (used for origin stamping and permission checks).
#[derive(Debug, Clone)]
pub struct ModulePluginExpansion {
    pub plugin_name: String,
    pub expansion: crate::plugins::PluginExpansion,
}

/// How an `import:` item written by name brings a module's names into the
/// importing file (spec 18 "Imports", the Go model).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamedImportKind {
    /// `utils`, `utils as U`, `data.models`: the module's public names are
    /// reached through `namespace` (`utils.add()`, `U.count`, `models.fn()`).
    Module { namespace: String, module: String },
    /// `utils.add`, `utils.add as plus`: the one symbol is in scope as
    /// `local`; `module` is the module part as written (`utils`).
    Symbol {
        symbol: String,
        local: String,
        module: String,
    },
}

/// One by-name `import:` item of a module, resolved to the module it loads.
#[derive(Debug, Clone)]
pub struct NamedImport {
    pub target: CompilationModuleId,
    pub kind: NamedImportKind,
    pub location: SourceLocation,
}

/// Represents a single module (source file) in the compilation unit
#[derive(Debug, Clone)]
pub struct CompiledModule {
    /// Unique identifier for this module
    pub id: CompilationModuleId,

    /// Module name (derived from file path or explicit module declaration)
    pub name: String,

    /// Absolute path to the source file
    pub file_path: PathBuf,

    /// Source code content
    pub source: String,

    /// HIR representation (populated after Stage 3)
    pub hir: Option<HirProgram>,

    /// List of module names this module imports
    pub imports: Vec<String>,

    /// Exported symbols from this module (populated during resolution)
    pub exports: HashMap<String, SymbolId>,

    /// Whether this is the entry module
    pub is_entry: bool,

    /// The by-name `import:` items of this module, resolved to their modules.
    pub named_imports: Vec<NamedImport>,

    /// Modules this module joins by file path (`import: "helpers.cln"`):
    /// their names share this module's namespace.
    pub file_imports: std::collections::HashSet<CompilationModuleId>,

    /// True for a file of a `shared:` folder: every file of the project sees
    /// its names unqualified.
    pub shared: bool,

    /// AST a plugin emitted for this module instead of Clean source (a
    /// typed-emission plugin's output for an HTML page entry). Merged into
    /// the module's parsed program during plugin expansion.
    pub plugin_expansion: Option<ModulePluginExpansion>,

    /// True for a synthetic module a plugin's assemble hook injected
    /// (`_inject_source_file`, contracts/assemble.md §6.1) rather than a
    /// source file the user wrote. Its code may call the private functions of
    /// user modules (SEM005 exemption, developer decision 2026-11-12).
    pub plugin_generated: bool,

    /// Function name -> header location of the user's block that a plugin
    /// emitted it for (set by plugin expansion), so function-level errors
    /// on plugin-emitted functions can point at the block.
    pub plugin_function_blocks: std::collections::HashMap<String, SourceLocation>,

    /// Names of the functions a plugin emitted with the request-handler
    /// flag (`_emit_function` flag 16): they run while a request is handled,
    /// so request-context reads in them are not CONC002.
    pub plugin_request_handlers: std::collections::HashSet<String>,

    /// Source location for error reporting
    pub location: SourceLocation,
}

impl CompiledModule {
    /// Create a new module from a file path and source code
    pub fn new(
        id: CompilationModuleId,
        name: String,
        file_path: PathBuf,
        source: String,
        is_entry: bool,
    ) -> Self {
        Self {
            id,
            name,
            file_path: file_path.clone(),
            source,
            hir: None,
            imports: Vec::new(),
            exports: HashMap::new(),
            is_entry,
            named_imports: Vec::new(),
            file_imports: std::collections::HashSet::new(),
            shared: false,
            plugin_expansion: None,
            plugin_generated: false,
            plugin_function_blocks: std::collections::HashMap::new(),
            plugin_request_handlers: std::collections::HashSet::new(),
            location: SourceLocation {
                file: file_path.to_string_lossy().to_string(),
                line: 1,
                column: 1,
                byte_start: None,
                byte_end: None,
            },
        }
    }

    /// Update the module with parsed imports
    pub fn set_imports(&mut self, imports: Vec<String>) {
        self.imports = imports;
    }

    /// Update the module with its HIR representation
    pub fn set_hir(&mut self, hir: HirProgram) {
        self.hir = Some(hir);
    }
}

/// Compilation Unit - represents the complete program being compiled
///
/// This is the top-level data structure for multi-file compilation.
/// It contains all modules, their dependency relationships, and
/// the unified symbol table after resolution.
#[derive(Debug)]
pub struct CompilationUnit {
    /// All modules in the compilation unit, indexed by their ID. Ordered:
    /// passes that walk every module (the source files handed to plugin
    /// `assemble` hooks) see them in discovery order on every build.
    pub modules: BTreeMap<CompilationModuleId, CompiledModule>,

    /// Module name to ID mapping for quick lookup
    pub module_by_name: HashMap<String, CompilationModuleId>,

    /// Canonical file path to ID mapping — the true dedup key.
    /// Two imports resolving to the same file on disk are the same module,
    /// regardless of what basename-derived name they would have gotten.
    pub module_by_path: HashMap<PathBuf, CompilationModuleId>,

    /// The entry module ID (the main file being compiled)
    pub entry_module: CompilationModuleId,

    /// Modules in topological order (dependencies before dependents)
    pub compilation_order: Vec<CompilationModuleId>,

    /// Global symbol table (populated after resolution across all modules)
    pub global_symbols: Option<GlobalSymbolTable>,

    /// Resolved HIR for all modules (populated after Stage 4)
    pub resolved_programs: BTreeMap<CompilationModuleId, ResolvedHirProgram>,

    /// The project root: `import:` paths are written from it (decision
    /// 2.3). Empty until the build sets it.
    pub project_root: PathBuf,

    /// The package manifest's `stripChecks: true` (FS-11): the build emits
    /// no `after` / `always` checks.
    pub strip_checks: bool,

    /// The folders the program's `file.*` calls may use (decision 05): the
    /// manifest's `folders:` list, or `data` when it has none. Written into
    /// the program as its `clean:folders` section.
    pub folders: Vec<ProjectFolder>,

    /// Counter for generating unique module IDs
    next_module_id: usize,
}

impl CompilationUnit {
    /// Create a new compilation unit with an entry module
    pub fn new(entry_name: String, entry_path: PathBuf, entry_source: String) -> Self {
        let entry_id = CompilationModuleId(0);
        let canonical_entry = entry_path
            .canonicalize()
            .unwrap_or_else(|_| entry_path.clone());
        let entry_module = CompiledModule::new(
            entry_id,
            entry_name.clone(),
            canonical_entry.clone(),
            entry_source,
            true,
        );

        let mut modules = BTreeMap::new();
        modules.insert(entry_id, entry_module);

        let mut module_by_name = HashMap::new();
        module_by_name.insert(entry_name, entry_id);

        let mut module_by_path = HashMap::new();
        module_by_path.insert(canonical_entry, entry_id);

        Self {
            modules,
            module_by_name,
            module_by_path,
            project_root: PathBuf::new(),
            strip_checks: false,
            folders: ProjectFolder::default_list(),
            entry_module: entry_id,
            compilation_order: vec![entry_id],
            global_symbols: None,
            resolved_programs: BTreeMap::new(),
            next_module_id: 1,
        }
    }

    /// Add a new module to the compilation unit.
    ///
    /// Deduplication uses the canonical file path — two imports resolving to
    /// the same file on disk are the same module even if their derived names
    /// differ. Name collisions between *different* files are resolved by
    /// appending the parent directory name then a counter.
    pub fn add_module(
        &mut self,
        name: String,
        file_path: PathBuf,
        source: String,
    ) -> CompilationModuleId {
        let canonical = file_path
            .canonicalize()
            .unwrap_or_else(|_| file_path.clone());

        // Primary dedup: same file on disk → same module
        if let Some(existing_id) = self.module_by_path.get(&canonical) {
            return *existing_id;
        }

        // Resolve name collisions: another file already claimed this name
        let unique_name = if !self.module_by_name.contains_key(&name) {
            name
        } else {
            // Include parent directory to disambiguate (e.g. "src_utils")
            let parent_prefix = canonical
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string());
            let candidate = match parent_prefix {
                Some(ref dir) if dir != "." => format!("{}_{}", dir, name),
                _ => format!("{}_1", name),
            };
            if !self.module_by_name.contains_key(&candidate) {
                candidate
            } else {
                // Fall back to numeric suffix
                (2..)
                    .map(|i| format!("{}_{}", name, i))
                    .find(|n| !self.module_by_name.contains_key(n))
                    .unwrap()
            }
        };

        let id = CompilationModuleId(self.next_module_id);
        self.next_module_id += 1;

        let module = CompiledModule::new(id, unique_name.clone(), canonical.clone(), source, false);
        self.modules.insert(id, module);
        self.module_by_name.insert(unique_name, id);
        self.module_by_path.insert(canonical, id);

        id
    }

    /// Look up a module by its canonical file path.
    pub fn module_id_for_path(&self, path: &std::path::Path) -> Option<CompilationModuleId> {
        let canonical = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        self.module_by_path.get(&canonical).copied()
    }

    /// Get a module by its ID
    pub fn get_module(&self, id: CompilationModuleId) -> Option<&CompiledModule> {
        self.modules.get(&id)
    }

    /// Get a mutable module by its ID
    pub fn get_module_mut(&mut self, id: CompilationModuleId) -> Option<&mut CompiledModule> {
        self.modules.get_mut(&id)
    }

    /// Get the entry module
    pub fn get_entry_module(&self) -> &CompiledModule {
        self.modules
            .get(&self.entry_module)
            .expect("Entry module must exist")
    }

    /// Check if a module exists by name
    pub fn has_module(&self, name: &str) -> bool {
        self.module_by_name.contains_key(name)
    }

    /// Get the number of modules in the compilation unit
    pub fn module_count(&self) -> usize {
        self.modules.len()
    }

    /// Set the compilation order after topological sort
    pub fn set_compilation_order(&mut self, order: Vec<CompilationModuleId>) {
        self.compilation_order = order;
    }

    /// Validate that all modules have been parsed to HIR
    pub fn all_modules_have_hir(&self) -> bool {
        self.modules.values().all(|m| m.hir.is_some())
    }
}

impl Default for CompilationUnit {
    fn default() -> Self {
        Self {
            modules: BTreeMap::new(),
            module_by_name: HashMap::new(),
            module_by_path: HashMap::new(),
            project_root: PathBuf::new(),
            strip_checks: false,
            folders: ProjectFolder::default_list(),
            entry_module: CompilationModuleId(0),
            compilation_order: Vec::new(),
            global_symbols: None,
            resolved_programs: BTreeMap::new(),
            next_module_id: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn test_compilation_unit_creation() {
        let unit = CompilationUnit::new(
            "main".to_string(),
            PathBuf::from("main.cln"),
            "start:\n\tprint(42)".to_string(),
        );

        assert_eq!(unit.module_count(), 1);
        assert!(unit.has_module("main"));
        assert!(unit.get_entry_module().is_entry);
    }

    #[test]
    fn test_add_module() {
        let mut unit = CompilationUnit::new(
            "main".to_string(),
            PathBuf::from("main.cln"),
            "import: utils\nstart:\n\tprint(42)".to_string(),
        );

        let utils_id = unit.add_module(
            "utils".to_string(),
            PathBuf::from("utils.cln"),
            "functions:\n\tinteger add(integer a, integer b)\n\t\treturn a + b".to_string(),
        );

        assert_eq!(unit.module_count(), 2);
        assert!(unit.has_module("utils"));

        let utils = unit.get_module(utils_id).unwrap();
        assert!(!utils.is_entry);
        assert_eq!(utils.name, "utils");
    }

    #[test]
    fn test_same_path_returns_existing_id() {
        let mut unit = CompilationUnit::new(
            "main".to_string(),
            PathBuf::from("main.cln"),
            "start:\n\tprint(\"test\")".to_string(),
        );

        let id1 = unit.add_module(
            "utils".to_string(),
            PathBuf::from("utils.cln"),
            "// utils".to_string(),
        );

        // Same path — must return the existing module, not create a duplicate
        let id2 = unit.add_module(
            "utils".to_string(),
            PathBuf::from("utils.cln"),
            "// utils".to_string(),
        );

        assert_eq!(id1, id2);
        assert_eq!(unit.module_count(), 2);
    }

    #[test]
    fn test_different_paths_same_basename_get_unique_names() {
        // Regression test for COMPILER_IMPORT_BASENAME_DEDUP:
        // src/utils.cln and lib/utils.cln must NOT collide even though
        // both derive the basename "utils".
        let mut unit = CompilationUnit::new(
            "main".to_string(),
            PathBuf::from("main.cln"),
            "start:\n\tprint(42)".to_string(),
        );

        let id1 = unit.add_module(
            "utils".to_string(),
            PathBuf::from("src/utils.cln"),
            "// src utils".to_string(),
        );

        let id2 = unit.add_module(
            "utils".to_string(),
            PathBuf::from("lib/utils.cln"),
            "// lib utils".to_string(),
        );

        // Different files — must get different IDs
        assert_ne!(id1, id2);
        // Both modules present
        assert_eq!(unit.module_count(), 3); // main + 2 utils
                                            // Second module got a disambiguated name
        let m2 = unit.get_module(id2).unwrap();
        assert_ne!(m2.name, "utils", "second file must not steal 'utils' name");
    }
}
