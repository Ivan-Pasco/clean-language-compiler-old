//! Building a whole program: imports and every top-level declaration.

use super::*;
use crate::ast::SourceLocation;
use crate::ast::{ListBehavior, Program, Statement};
use crate::error::CompilerError;

impl HirBuilder {
    /// Lower one `import:` item. File path imports (`"./module.cln"`) are
    /// resolved by the multi-file compiler before HIR is built, so they yield
    /// nothing here.
    ///
    ///   `Math`              → module `Math`, every item
    ///   `math.sqrt`         → module `math`, item `sqrt`
    ///   `Utils as U`        → module `Utils` called as `U`
    ///   `Json.decode as jd` → item `decode` of `Json`, also called as `jd`
    pub(super) fn build_import(
        item: &crate::ast::ImportItem,
        location: &SourceLocation,
    ) -> Option<HirImport> {
        if item.is_file_import {
            return None;
        }
        let (module_name, items) = match item.name.split_once('.') {
            Some((module, symbol)) => (module.to_string(), Some(vec![symbol.to_string()])),
            None => (item.name.clone(), None),
        };
        Some(HirImport {
            module_name,
            items,
            alias: item.alias.clone(),
            location: location.clone(),
        })
    }

    /// Build HIR from an AST program
    pub fn build_hir(&mut self, program: Program) -> Result<HirValidationResult, CompilerError> {
        // `later r = api.*(...)`: split the functions at each `later` (later_cps.rs).
        let mut program = program;
        // `validator` blocks become classes (libraries/validator.md).
        self.validator_fields = super::validator_gen::expand(&mut program)?;
        super::later_cps::transform_program(&mut program)?;
        // Enforce the spec-mandated section ordering before any other processing.
        Self::validate_section_order(&program)?;
        let strip_checks = self.resolve_build_setting(&program)? || self.release_mode;
        self.collect_file_constants(&program)?;
        self.collect_automatic_constructors(&program)?;

        // Pre-scan phase: populate the named-argument signature registry so that
        // named args can be validated and reordered when expressions are lowered.
        self.prescan_signatures(&program);

        // Pre-scan state declarations so that `reset` statements lowered later
        // can expand inline to assignments of the declared initial values
        // (grammar.ebnf reset_statement = "reset" , ( "state" | identifier )).
        let state_decl_infos = |block: &crate::ast::StateBlock| -> Vec<StateDeclInfo> {
            block
                .declarations
                .iter()
                .map(|decl| StateDeclInfo {
                    name: decl.name.clone(),
                    initializer: decl.initializer.clone(),
                    list_behavior: list_behavior_of(&decl.type_),
                })
                .collect()
        };
        if let Some(state_block) = &program.state {
            self.state_decls = state_decl_infos(state_block);
        }
        for stmt in &program.screen_blocks {
            if let Statement::ScreenBlockStmt {
                name,
                state: Some(screen_state),
                ..
            } = stmt
            {
                self.screen_state_decls
                    .insert(name.clone(), state_decl_infos(screen_state));
            }
        }

        let mut functions = Vec::new();
        let mut classes = Vec::new();
        let mut start_function = None;
        let mut imports = Vec::new();
        let mut tests: Vec<HirTest> = Vec::new();
        // Process top-level statements
        for statement in &program.statements {
            match statement {
                Statement::Import {
                    imports: import_list,
                    location,
                } => {
                    let loc = location.clone().unwrap_or_default();
                    imports.extend(
                        import_list
                            .iter()
                            .filter_map(|item| Self::build_import(item, &loc)),
                    );
                }
                // A `validator` block became its class before the build
                // (`super::validator_gen`).
                Statement::ValidatorDeclaration { .. } => {}
                Statement::FrameworkBlock { name, location, .. } => {
                    // COMPILER-IMPLICIT-PLUGIN-ACTIVATION (dashboard fp 73cfeba24d14).
                    // A FrameworkBlock reaching HIR construction means the expander was
                    // skipped (no plugin_registry — i.e. no `plugins:` declaration) or
                    // an installed plugin didn't claim the block. Either way, no
                    // downstream stage handles it, so we must fail here instead of
                    // silently dropping the block and compiling a program that's
                    // missing the feature the author asked for.
                    //
                    // Some names are common typos or aliases users try when they mean
                    // `plugins:`. Give a targeted hint instead of the generic message
                    // so `target:\n\tframe.server` (PLUGIN-DISCOVERY-TARGET-BLOCK,
                    // fp 590e61575e58) points the author at the real declaration form.
                    //
                    // A block named after one of the file's functions is a function
                    // apply block, a statement (grammar.ebnf `function_apply_block`).
                    // The parser rejects every other apply block form at the top level.
                    if program.functions.iter().any(|f| f.name == *name) {
                        return Err(CompilerError::syntax_error_with_code(
                            format!(
                                "An apply block like `{name}:` must be inside `start:` or \
                                 a function body"
                            ),
                            Some(format!(
                                "Move the `{name}:` block into the body that uses the values."
                            )),
                            location.clone(),
                            "SYN002",
                        ));
                    }
                    let looks_like_plugins_alias = matches!(
                        name.as_str(),
                        "target" | "targets" | "plugin" | "uses" | "requires"
                    );
                    let (msg, help) = if looks_like_plugins_alias {
                        (
                            format!(
                                "'{name}:' is not a Clean Language block header. \
                                 The libraries a file uses are named on one line, \
                                 `libraries: server, data`, as its first section.",
                            ),
                            format!(
                                "Replace `{name}:` with `libraries:` and list the library \
                                 names on the same line, separated by commas.",
                            ),
                        )
                    } else {
                        (
                            format!(
                                "No library handles block '{name}:'. Name the owning \
                                 library in the file's `libraries:` line (e.g. \
                                 `libraries: canvas`) or remove the block.",
                            ),
                            format!(
                                "Add a `libraries:` line, the file's first section, naming \
                                 the library that owns '{name}:'.",
                            ),
                        )
                    };
                    // A block no library handles is PLUGIN023 (gap BH-04);
                    // a misspelled `libraries:` header is a syntax error.
                    return Err(CompilerError::syntax_error_with_code(
                        msg,
                        Some(help),
                        location.clone(),
                        if looks_like_plugins_alias {
                            "SYN002"
                        } else {
                            "PLUGIN023"
                        },
                    ));
                }
                // `build: stripChecks = ...` is read by `resolve_build_setting`,
                // the `constant:` section by `collect_file_constants`.
                Statement::BuildBlock { .. } | Statement::ConstantApplyBlock { .. } => {}
                other => {
                    return Err(CompilerError::syntax_error(
                        format!(
                            "{} is not allowed at the top level of a program",
                            Self::statement_kind_name(other)
                        ),
                        None,
                        other.location().cloned(),
                    ));
                }
            }
        }

        // Process imports from program.imports (top-level import declarations)
        // The parser stores `import:` blocks in program.imports, not in statements.
        // The items carry no source position of their own.
        let unknown = SourceLocation::default();
        imports.extend(
            program
                .imports
                .iter()
                .filter_map(|item| Self::build_import(item, &unknown)),
        );

        // Process standalone functions from program.functions
        for func in &program.functions {
            let hir_func = self.build_function(func)?;
            if func.name == "start" {
                Self::set_start_function(&mut start_function, hir_func)?;
            } else {
                functions.push(hir_func);
            }
        }

        // Process classes from program.classes
        for class in &program.classes {
            classes.push(self.build_class(class)?);
        }

        // Lower top-level capability declarations (`can Name:`).
        // See Clean Language Specification §Capabilities and grammar.ebnf §6.4a.
        let mut capabilities: Vec<HirCapability> = Vec::new();
        for cap in &program.capabilities {
            capabilities.push(self.build_capability(cap)?);
        }

        // Handle the start function if it exists
        if let Some(start_func) = &program.start_function {
            let hir_func = self.build_function(start_func)?;
            Self::set_start_function(&mut start_function, hir_func)?;
        }

        // Process test cases from program.tests (parser stores them directly, not in statements).
        // Each TestCase becomes a HirTest whose body is a single Return(lhs == rhs).
        for (idx, test_case) in program.tests.iter().enumerate() {
            let test_loc = test_case.location.clone().unwrap_or_default();
            match &test_case.kind {
                crate::ast::TestCaseKind::Expression {
                    test_expression,
                    expected_value,
                    text,
                } => {
                    let body = self.build_expression_test_body(
                        test_expression,
                        expected_value,
                        test_loc.clone(),
                    )?;
                    // A test's name is its description, or the test as
                    // written when it has none; a named one-line test is
                    // shown as `description: test` (TST-06). The name a
                    // `cln test` filter matches and the label shown are
                    // kept apart by TEST_LABEL_SEPARATOR.
                    let name = match &test_case.description {
                        Some(description) => format!(
                            "{description}{}{description}: {text}",
                            crate::ast::TEST_LABEL_SEPARATOR
                        ),
                        None => text.clone(),
                    };
                    tests.push(HirTest {
                        name,
                        description: test_case.description.clone(),
                        body,
                        is_endpoint: false,
                        location: test_loc,
                    });
                }
                crate::ast::TestCaseKind::Body { statements } => {
                    let body = self.build_body_test(statements, test_loc.clone())?;
                    let name = test_case
                        .description
                        .clone()
                        .unwrap_or_else(|| format!("test_{idx}"));
                    tests.push(HirTest {
                        name,
                        description: test_case.description.clone(),
                        body,
                        is_endpoint: false,
                        location: test_loc,
                    });
                }
                // An endpoint test (TST-07) was removed: the parser reports
                // it (a to-do under `cln migrate`), so it builds no test.
                crate::ast::TestCaseKind::Endpoint(_) => {}
            }
        }

        // Process state block if present
        let state = if let Some(ast_state) = &program.state {
            Some(self.build_state_block(ast_state)?)
        } else {
            None
        };

        // Process watch blocks
        let watch_blocks = program
            .watch_blocks
            .iter()
            .map(|wb| self.build_watch_block(wb))
            .collect::<Result<Vec<_>, _>>()?;

        // Process external functions (WASM imports)
        let externals = program
            .externals
            .iter()
            .map(|ext| self.build_external_function(ext))
            .collect::<Result<Vec<_>, _>>()?;

        // Process screen blocks (each has its own local state scope for SCOPE005)
        let mut screen_blocks: Vec<crate::hir::HirScreenBlock> = Vec::new();
        for stmt in &program.screen_blocks {
            if let crate::ast::Statement::ScreenBlockStmt {
                name,
                state: screen_state,
                watch_blocks: screen_watches,
                functions: screen_fns,
                location,
            } = stmt
            {
                let hir_state = if let Some(ast_state) = screen_state {
                    Some(self.build_state_block(ast_state)?)
                } else {
                    None
                };
                let hir_watches = screen_watches
                    .iter()
                    .map(|wb| self.build_watch_block(wb))
                    .collect::<Result<Vec<_>, _>>()?;
                // A screen's functions live in the screen's own namespace
                // (`Screen.fn`), so two screens may both declare `render()`.
                // owner_screen lets the resolver enforce SCOPE005 and resolve
                // unqualified names inside the body against the screen first.
                // The functions join the global function list so they are
                // compiled and callable as `Screen.fn(...)`.
                for screen_fn in screen_fns {
                    self.current_screen = Some(name.clone());
                    let built = self.build_function(screen_fn);
                    self.current_screen = None;
                    let mut hir_fn = built?;
                    hir_fn.name = format!("{}.{}", name, hir_fn.name);
                    hir_fn.owner_screen = Some(name.clone());
                    functions.push(hir_fn);
                }
                screen_blocks.push(crate::hir::HirScreenBlock {
                    name: name.clone(),
                    state: hir_state,
                    watch_blocks: hir_watches,
                    location: location.clone().unwrap_or_default(),
                });
            }
        }

        // A state initializer that is not a scalar or string literal (a call,
        // a list, an expression over other values) cannot be encoded in the
        // WASM global's constant initializer. Evaluate it at the top of start
        // so the variable holds its declared value before any other code runs.
        // A file without `start:` (a component file whose state a plugin
        // emitted, a module of shared state) gets a start of its own holding
        // only these statements; the multi-file build calls it from the
        // entry's start, also in a browser build (`state_init_prefix`).
        // Before, such state stayed 0 and was used as an object at address 0.
        let needs_state_init = program.state.as_ref().is_some_and(|state| {
            state
                .declarations
                .iter()
                .any(|decl| !Self::is_constant_state_initializer(&decl.initializer))
        });
        if needs_state_init && start_function.is_none() {
            start_function = Some(HirFunction {
                name: "start".to_string(),
                parameters: Vec::new(),
                return_type: None,
                body: HirBlock {
                    statements: Vec::new(),
                    location: SourceLocation::default(),
                },
                is_start: true,
                is_private: false,
                owner_screen: None,
                location: SourceLocation::default(),
            });
        }
        if let (Some(ast_state), Some(ref mut start_fn)) = (&program.state, &mut start_function) {
            let mut state_init = Vec::new();
            for decl in &ast_state.declarations {
                if Self::is_constant_state_initializer(&decl.initializer) {
                    continue;
                }
                let loc = decl.location.clone().unwrap_or_default();
                state_init.push(HirStatement::Assignment {
                    target: HirLValue::Variable {
                        name: decl.name.clone(),
                        location: loc.clone(),
                    },
                    value: self.build_expression(&decl.initializer)?,
                    location: loc.clone(),
                });
                let behavior = list_behavior_of(&decl.type_);
                if behavior != ListBehavior::Default {
                    state_init.push(self.make_set_behavior_stmt(&decl.name, behavior, loc));
                }
            }
            state_init.append(&mut start_fn.body.statements);
            start_fn.body.statements = state_init;
        }

        let hir_program = HirProgram {
            functions,
            classes,
            start_function,
            imports,
            tests,
            state,
            watch_blocks,
            externals,
            screen_blocks,
            capabilities,
            strip_checks,
            location: program.location.unwrap_or_default(),
        };

        Ok(HirValidationResult {
            hir: hir_program,
            warnings: self.warnings.clone(),
            type_inference_count: self.type_inference_counter,
        })
    }
}
