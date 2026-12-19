//! The multi-file pipeline behind `cln compile` and `cln check`: module
//! discovery, plugin expansion, HIR merging, resolution, type checking and
//! WASM generation for a whole project.

use crate::error::CompilerError;
use crate::{ast, compilation, plugins, typechecker};
use crate::{
    collect_package_plugins, compilation_target_override, extend_with_registry_bridges,
    extend_with_source_plugin_bridges, extract_package_target, handler_bridges_from_slice,
    plugin_abi_version_override, plugin_load_failure, remap_entry_paths, report_compile_warnings,
    set_target_host_class_override, target_host_class_override, target_to_host_class,
    user_facing_warnings, MemoryTier, TypeCheckResult,
};

/// Compiles Clean Language with multi-file support and a specific memory tier.
///
/// Supports `import:` of other `.cln` files and `plugins:` blocks, with control
/// over the memory budget tier.
///
/// # Tier resolution precedence (MEMORY_POLICY.md §3.1):
/// 1. `explicit_tier` (`Some`) — from `--memory-tier` CLI flag, always wins.
/// 2. Highest tier declared by any active plugin's `[memory] tier` field.
/// 3. `target_default` — inferred from `--target` via `MemoryTier::default_for_target`.
/// 4. `MemoryTier::Standard` — ultimate fallback.
///
/// # Client mode
/// When `client_mode` is `true`, the compilation produces a `frontend.wasm`-shaped
/// output suitable for browser hydration (loader.js):
///   - Server-only modules (see [`is_server_only_module`](crate::compilation::hir_merge::is_server_only_module)) are dropped before HIR merge
///   - The entry module's `start:` body is replaced with an empty body so the
///     browser does not attempt to call `_http_listen` etc. on `_start()`
///   - Component classes and their `events:` handlers are preserved as exports
///
/// Spec reference: `foundation/docs/libraries/ui.md` §UI-B009.
pub fn compile_multi_file_with_memory_tier<P: AsRef<std::path::Path>>(
    entry_path: P,
    search_paths: Vec<std::path::PathBuf>,
    opt_level: u8,
    explicit_tier: Option<MemoryTier>,
    target_default: MemoryTier,
    client_mode: bool,
) -> Result<(Vec<u8>, std::collections::BTreeMap<String, String>), Vec<CompilerError>> {
    compile_multi_file_impl(
        entry_path.as_ref(),
        search_paths,
        opt_level,
        explicit_tier,
        target_default,
        client_mode,
        false,
        None,
    )
}

/// Output of the multi-file front end (discovery through type checking).
struct MultiFileFrontend {
    type_result: crate::typechecker::TypeCheckResult,
    /// Non-fatal diagnostics from HIR validation, resolution and type checking.
    warnings: Vec<CompilerError>,
    registry: Option<std::sync::Arc<plugins::PluginRegistry>>,
    bridge_functions: Vec<plugins::BridgeFunction>,
    lang_to_bridge: std::collections::HashMap<String, String>,
    lang_to_helper: std::collections::HashMap<String, String>,
    build_state: Option<plugins::BuildState>,
    /// The entry file's `build: stripChecks = true`.
    strip_checks: bool,
    /// The folders the program's `file.*` calls may use (decision 05).
    folders: Vec<compilation::folders::ProjectFolder>,
    /// The programs the program may run (decision 06).
    commands: Vec<compilation::commands::ProjectCommand>,
    /// Functions and classes written in source files (plugin-generated
    /// declarations excluded).
    function_count: usize,
    type_count: usize,
}

/// Type-check a project from its entry file through the same front end as
/// `cln compile` (module discovery, `package:` manifests, plugins, imports,
/// screen and state merging), without generating WASM. Used by `cln check`
/// so that checking and compiling a project always agree.
pub fn type_check_project<P: AsRef<std::path::Path>>(
    entry_path: P,
    search_paths: Vec<std::path::PathBuf>,
) -> Result<TypeCheckResult, Vec<CompilerError>> {
    let start_time = std::time::Instant::now();
    // See `compile_with_external_plugins_and_opt_level`: a package
    // `target:` must not leak into later work on this thread.
    let caller_host_class = target_host_class_override();
    let frontend = run_multi_file_frontend(
        entry_path.as_ref(),
        search_paths,
        2,
        false,
        false,
        None,
        None,
    );
    set_target_host_class_override(caller_host_class);
    let mut frontend = frontend?;
    remap_entry_paths(&mut frontend.warnings);
    Ok(TypeCheckResult {
        success: true,
        function_count: frontend.function_count,
        type_count: frontend.type_count,
        duration_ms: start_time.elapsed().as_millis() as u64,
        diagnostics: user_facing_warnings(&frontend.warnings),
    })
}

/// What editors need from one check of a source buffer: the errors that stop
/// compilation and the warnings that do not. Both name the file the buffer
/// belongs to (or an imported file the problem is in).
#[derive(Debug, Default)]
pub struct SourceDiagnostics {
    /// Fatal diagnostics. Empty when the source type-checks.
    pub errors: Vec<CompilerError>,
    /// Non-fatal diagnostics (see [`render_warning`] for which are shown).
    pub warnings: Vec<CompilerError>,
}

/// Check `source` as the contents of `file_path` through the same front end
/// as `cln check` (module discovery, `package:` manifests, plugins, imports,
/// name resolution and type checking), without generating WASM.
///
/// The file does not need to exist or match what is on disk, so this suits
/// unsaved editor buffers; its imports resolve relative to `file_path` as
/// `cln compile` resolves them.
pub fn diagnose_source(source: &str, file_path: &str) -> SourceDiagnostics {
    let entry = std::path::Path::new(file_path);
    let parent = entry
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    // See `compile_with_external_plugins_and_opt_level`: a package `target:`
    // must not leak into later work on this thread.
    let caller_host_class = target_host_class_override();
    let frontend =
        run_multi_file_frontend(entry, vec![parent], 2, false, false, None, Some(source));
    set_target_host_class_override(caller_host_class);
    match frontend {
        Ok(frontend) => SourceDiagnostics {
            errors: Vec::new(),
            warnings: user_facing_warnings(&frontend.warnings),
        },
        Err(errors) => SourceDiagnostics {
            errors,
            warnings: Vec::new(),
        },
    }
}

/// The single multi-file pipeline shared by development and release builds.
/// `release` only changes MIR lowering (`always:` invariant checks are
/// stripped) and the module-compiler release flag; every other stage —
/// package `target:` handling, plugin type stubs, required-parameter counts,
/// host-class resolution — is identical for both.
pub(crate) fn compile_multi_file_impl(
    entry_path: &std::path::Path,
    search_paths: Vec<std::path::PathBuf>,
    opt_level: u8,
    explicit_tier: Option<MemoryTier>,
    target_default: MemoryTier,
    client_mode: bool,
    release: bool,
    given_registry: Option<std::sync::Arc<plugins::PluginRegistry>>,
) -> Result<(Vec<u8>, std::collections::BTreeMap<String, String>), Vec<CompilerError>> {
    use crate::mir::{lower_tast_to_mir_release, lower_tast_to_mir_with_opt_level};

    tracing::info!(
        entry = %entry_path.display(),
        opt_level = opt_level,
        explicit_tier = ?explicit_tier,
        target_default = %target_default,
        client_mode = client_mode,
        release = release,
        "Starting multi-file compilation with memory tier"
    );

    let MultiFileFrontend {
        type_result,
        warnings,
        registry,
        bridge_functions,
        lang_to_bridge,
        lang_to_helper,
        build_state: build_state_arc,
        strip_checks,
        folders,
        commands,
        ..
    } = run_multi_file_frontend(
        entry_path,
        search_paths,
        opt_level,
        client_mode,
        release,
        given_registry,
        None,
    )?;
    let mut warnings = warnings;
    remap_entry_paths(&mut warnings);
    report_compile_warnings(&warnings);

    // Stage 6: TAST to MIR. A `stripChecks` build (`--release`, or the
    // entry file's `build: stripChecks = true`) emits no `after` / `always`
    // contract checks (decision 2.8, CON-12).
    let mir_result = if release || strip_checks {
        lower_tast_to_mir_release(type_result.tast, opt_level, true)?
    } else {
        lower_tast_to_mir_with_opt_level(type_result.tast, opt_level)?
    };

    // Resolve effective memory tier (MEMORY_POLICY.md §3.1):
    // explicit CLI flag > max(plugin tiers) > target default > standard
    let memory_tier = if let Some(tier) = explicit_tier {
        tracing::debug!(tier = %tier, "Using explicit CLI memory tier");
        tier
    } else {
        let plugin_tier = registry
            .as_ref()
            .map(|r| r.resolve_plugin_memory_tier())
            .transpose()
            .map_err(|e| vec![e])?
            .flatten();

        if let Some(pt) = plugin_tier {
            let effective = std::cmp::max(pt, target_default);
            tracing::info!(
                plugin_tier = %pt,
                target_default = %target_default,
                effective = %effective,
                "Memory tier resolved from plugin declaration"
            );
            effective
        } else {
            tracing::debug!(tier = %target_default, "Using target-default memory tier");
            target_default
        }
    };

    // Stage 7: WASM generation with memory tier
    use crate::codegen::mir_codegen::MirCodeGenerator;
    let mut mir_codegen = match compilation_target_override() {
        Some(target) => MirCodeGenerator::with_target(target),
        None => MirCodeGenerator::default(),
    };
    mir_codegen.set_memory_tier(memory_tier);

    if !bridge_functions.is_empty() {
        mir_codegen.set_bridge_functions(bridge_functions);
    }
    if !lang_to_bridge.is_empty() {
        mir_codegen.set_language_to_bridge_map(lang_to_bridge);
    }
    if !lang_to_helper.is_empty() {
        mir_codegen.set_language_to_helper_map(lang_to_helper);
    }

    // Plugin Contracts v2 — derive host class from (in priority order):
    //   0. client_mode — the nested `frontend.wasm` build is always "browser".
    //   1. CLI-supplied override via `set_target_host_class_override` (thread-local),
    //      typically set by `handle_compile` from `--target browser|node|server`.
    //   2. client_mode flag — the nested `frontend.wasm` build forces "browser".
    //   3. Bridge-call inference — if every reachable browser/server-restricted
    //      bridge accepts `browser`, pick `browser`. Fixes 270f8fc643db so
    //      standalone client entries (`cln compile app/client/main.cln`) that
    //      only call `ui.*` no longer misdefault to `server` and fail with
    //      BRIDGE-HOST-MISMATCH. See infer_host_class_from_mir.
    //   4. "server" default.
    //
    // See foundation/spec/framework/contracts/bridge-host-classes.md §6.
    //
    // The nested client build is the browser build whatever the package
    // `target:` of the build that started it set (a `target: server`
    // manifest must not turn frontend.wasm into a server build, whose
    // browser-only bridges would become no-op stubs, gap UI-12).
    let host_class = if client_mode {
        "browser".to_string()
    } else {
        target_host_class_override().unwrap_or_else(|| {
            if let Some(inferred) = mir_codegen.infer_host_class_from_mir(&mir_result.program) {
                inferred
            } else {
                "server".to_string()
            }
        })
    };
    mir_codegen.set_host_class(Some(host_class));
    mir_codegen.set_client_mode(client_mode);

    // Plugin Contracts v2 Phase B — when the CLI signalled a plugin build,
    // stamp the resolved Clean Runtime ABI version (per sibling plugin.toml,
    // or DEFAULT_RUNTIME_ABI_VERSION) into the WASM. The loader will check
    // this in Phase B cycle 2; for now it's a passive tag.
    // See foundation/spec/framework/contracts/runtime-abi.md §4.
    if let Some(abi) = plugin_abi_version_override() {
        mir_codegen.set_abi_version(Some(abi));
    } else {
        // A program build (not a plugin) carries its folder list.
        mir_codegen.set_folders(Some(folders));
        mir_codegen.set_commands(Some(commands));
    }

    let codegen_result = mir_codegen.generate(mir_result.program)?;

    // Validate the generated WASM before handing it off. If codegen ever
    // produces a malformed module we want to catch it here with offset +
    // section info, not let it flow out to the server/runtime where it
    // surfaces as an opaque "failed to parse".
    crate::codegen::validate::validate_generated_wasm(&codegen_result.wasm_bytes)
        .map_err(|e| vec![e])?;

    tracing::info!(
        bytes = codegen_result.wasm_bytes.len(),
        memory_tier = %memory_tier,
        client_mode = client_mode,
        release = release,
        "Multi-file compilation with memory tier complete"
    );

    let build_state_snapshot = snapshot_build_state(build_state_arc.as_ref());
    Ok((codegen_result.wasm_bytes, build_state_snapshot))
}

/// Discovery, plugin loading, per-module compilation, HIR merging,
/// validation, resolution and type checking for a multi-file project.
/// A diagnostic in code a plugin emitted for a block of the user's file is
/// shown at that block (plugin-contract.md §5.4, #178).
fn run_multi_file_frontend(
    entry_path: &std::path::Path,
    search_paths: Vec<std::path::PathBuf>,
    opt_level: u8,
    client_mode: bool,
    release: bool,
    given_registry: Option<std::sync::Arc<plugins::PluginRegistry>>,
    entry_source_override: Option<&str>,
) -> Result<MultiFileFrontend, Vec<CompilerError>> {
    run_multi_file_frontend_stages(
        entry_path,
        search_paths,
        opt_level,
        client_mode,
        release,
        given_registry,
        entry_source_override,
    )
    .map_err(|errors| errors.into_iter().map(locate_at_plugin_block).collect())
}

/// Move a diagnostic located in plugin-emitted code
/// (`<plugin:NAME@FILE:LINE:COLUMN>`) to the user's block it was emitted
/// for, and say that the code came from the plugin.
fn locate_at_plugin_block(mut error: CompilerError) -> CompilerError {
    let Some(location) = error.location_mut() else {
        return error;
    };
    let Some(block) = ast::block_location_from_origin_marker(&location.file) else {
        return error;
    };
    let plugin = ast::plugin_name_from_origin_marker(&location.file)
        .unwrap_or_default()
        .to_string();
    let generated = format!("{}:{}", location.line, location.column);
    *location = block;
    let note = format!(
        "in the code plugin '{plugin}' generated for this block (line {generated} of its output)"
    );
    match &mut error {
        CompilerError::PluginError { message, .. } => {
            message.push_str(&format!(" ({note})"));
        }
        CompilerError::Syntax { context }
        | CompilerError::Type { context }
        | CompilerError::Memory { context }
        | CompilerError::Codegen { context }
        | CompilerError::IO { context }
        | CompilerError::Runtime { context }
        | CompilerError::Validation { context }
        | CompilerError::Module { context } => {
            context.message.push_str(&format!(" ({note})"));
        }
    }
    error
}

fn run_multi_file_frontend_stages(
    entry_path: &std::path::Path,
    search_paths: Vec<std::path::PathBuf>,
    opt_level: u8,
    client_mode: bool,
    release: bool,
    given_registry: Option<std::sync::Arc<plugins::PluginRegistry>>,
    entry_source_override: Option<&str>,
) -> Result<MultiFileFrontend, Vec<CompilerError>> {
    // Step 0: the plugins the entry file asks for.
    let entry_source = read_entry_source(entry_path, entry_source_override)?;
    let plugin_names = collect_package_plugins(entry_path, &entry_source);
    apply_package_target(&entry_source);
    let (registry, build_state) = load_project_plugins(given_registry, &plugin_names)?;

    // Step 1: every module of the program, compiled to HIR.
    let mut config = compilation::MultiFileCompilerConfig::default()
        .with_search_paths(search_paths)
        .with_opt_level(opt_level)
        .with_client_mode(client_mode)
        .with_release_mode(release);
    if let Some(reg) = &registry {
        config = config.with_plugin_registry(std::sync::Arc::clone(reg));
    }
    let compiler = compilation::MultiFileCompiler::with_config(config);
    let unit = match entry_source_override {
        Some(source) => compiler.build_from_source(entry_path, source)?,
        None => compiler.build_from_file(entry_path)?,
    };
    let plugin_code = PluginEmittedCode::collect(&unit);

    // Step 2: one program.
    let mut merged_hir =
        compilation::hir_merge::merge_modules(&unit, entry_path, client_mode, registry.as_deref())?;
    // A plugin's class extensions (frame.data companions) join the class
    // they extend now that every module's classes are in one list.
    crate::hir::class_extension::apply_class_extensions(&mut merged_hir.classes)?;
    // `stripChecks: true` in the package manifest (FS-11), or the entry
    // file's `build:` block read under `cln migrate`.
    let strip_checks = merged_hir.strip_checks || unit.strip_checks;
    let (function_count, type_count) = user_declaration_counts(&merged_hir);

    // Step 3: what the plugins add — bridges, types, language names.
    let mut bridge_functions = registry
        .as_ref()
        .map(|r| r.bridge_functions().to_vec())
        .unwrap_or_default();
    // A plugin source being built may declare bridges its installed copy
    // does not have yet (see `extend_with_source_plugin_bridges`).
    extend_with_source_plugin_bridges(entry_path, &mut bridge_functions);
    extend_with_registry_bridges(&mut bridge_functions);
    let lang_to_bridge = registry
        .as_ref()
        .map(|r| r.language_to_bridge_map())
        .unwrap_or_default();
    let lang_to_helper = registry
        .as_ref()
        .map(|r| r.language_to_helper_map())
        .unwrap_or_default();
    let plugin_types = match &registry {
        Some(reg) => add_plugin_types(&mut merged_hir, reg)?,
        None => std::collections::HashMap::new(),
    };
    // `ProcessResult`, the type `process.run` returns (decision 06).
    add_process_result_type(&mut merged_hir, &unit)?;

    // Stage 3b: HIR semantic validation (ordering rules, contract placement, etc.)
    let validation_warnings = validate_merged_hir(
        &mut merged_hir,
        registry.as_deref(),
        &bridge_functions,
        &lang_to_bridge,
        &plugin_code.request_handlers,
    )?;

    // Stage 4: Resolution
    let lang_fn_defs = registry
        .as_ref()
        .map(|r| {
            r.language_function_defs()
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect()
        })
        .unwrap_or_default();
    let resolution_result = resolve_with_plugin_names(
        merged_hir,
        &bridge_functions,
        lang_to_bridge.clone(),
        lang_fn_defs,
        lang_to_helper.clone(),
        registry
            .as_ref()
            .map(|r| r.language_helper_owners())
            .unwrap_or_default(),
    )?;
    let mut resolved_hir = resolution_result.resolved_hir;
    resolved_hir.symbol_table.plugin_types = plugin_types;

    // Stage 5: Type checking
    // Required-param-count overrides for language alias functions that have
    // param_defaults: the resolver encodes param types but not optionality.
    let mut required_counts = registry
        .as_ref()
        .map(|reg| required_param_counts(reg, &resolved_hir))
        .unwrap_or_default();
    // `process.run(name, args)` may also take the folder to run in.
    if let Some(run) = resolved_hir.symbol_table.lookup_symbol("process.run") {
        required_counts.insert(run, 2);
    }
    let type_result = crate::typechecker::TypeChecker::check_project(
        resolved_hir,
        required_counts,
        plugin_code.files,
        plugin_code.function_blocks,
    )?;
    let mut warnings = validation_warnings;
    warnings.extend(type_result.warnings.iter().cloned());

    // BLD012 / BLD013: literal paths given to `file.*` against the folders
    // (decision 05). Plugin builds have no folders.
    let folders = unit.folders.clone();
    if plugin_abi_version_override().is_none() {
        let path_errors = typechecker::file_folders::check(&type_result.tast, &folders);
        if !path_errors.is_empty() {
            return Err(path_errors);
        }
    }

    // BLD016 / BLD017: the command-line calls (decision 06). Plugin builds
    // have no commands.
    let commands = unit.commands.clone();
    if plugin_abi_version_override().is_none() {
        let restriction =
            if client_mode || target_host_class_override().as_deref() == Some("browser") {
                Some(typechecker::command_line::NotCommandLine::BrowserCode)
            } else if program_has_endpoints(&unit) {
                Some(typechecker::command_line::NotCommandLine::HasEndpoints)
            } else {
                None
            };
        let command_errors =
            typechecker::command_line::check(&type_result.tast, &commands, restriction);
        if !command_errors.is_empty() {
            return Err(command_errors);
        }
    }

    Ok(MultiFileFrontend {
        type_result,
        warnings,
        registry,
        bridge_functions,
        lang_to_bridge,
        lang_to_helper,
        build_state,
        strip_checks,
        folders,
        commands,
        function_count,
        type_count,
    })
}

/// The entry file's source: `entry_source_override` (an editor buffer), or
/// the file on disk.
fn read_entry_source(
    entry_path: &std::path::Path,
    entry_source_override: Option<&str>,
) -> Result<String, Vec<CompilerError>> {
    match entry_source_override {
        Some(source) => Ok(source.to_string()),
        None => std::fs::read_to_string(entry_path).map_err(|e| {
            vec![CompilerError::io_error(
                format!("Failed to read entry file: {}", e),
                None,
                None,
            )]
        }),
    }
}

/// A `package:` block's `target: <host>` acts as an implicit `--target`, so
/// the codegen host-mismatch validator enforces the host restriction
/// (bridge-host-classes.md §6). Without this, `target: browser` manifests
/// fell through to inference and defaulted to `server`: server-only bridges
/// were emitted into browser builds instead of erroring. An explicit CLI
/// `--target` wins.
fn apply_package_target(entry_source: &str) {
    if target_host_class_override().is_some() {
        return;
    }
    if let Some(target) = extract_package_target(entry_source) {
        if let Some(hc) = target_to_host_class(&target) {
            tracing::info!(
                target = %target,
                host_class = %hc,
                "Derived host class from package: target: manifest"
            );
            set_target_host_class_override(Some(hc.to_string()));
        }
    }
}

/// The plugin registry and build-state keystore for a project.
///
/// A library caller that built its own registry (`compile_with_plugins`)
/// compiles with exactly that registry; otherwise the plugins named in
/// `plugin_names` are loaded. The build state is kept so that, after the
/// compile, callers can read every write plugins made with
/// `_build_state_set` during `expand_block` (the manifest writer and the
/// artifact orchestrator read them). See `contracts/lifecycle.md` §2.5.
fn load_project_plugins(
    given_registry: Option<std::sync::Arc<plugins::PluginRegistry>>,
    plugin_names: &[String],
) -> Result<
    (
        Option<std::sync::Arc<plugins::PluginRegistry>>,
        Option<plugins::BuildState>,
    ),
    Vec<CompilerError>,
> {
    if let Some(registry) = given_registry {
        let build_state = registry.build_state().clone();
        return Ok((Some(registry), Some(build_state)));
    }
    if plugin_names.is_empty() {
        return Ok((None, None));
    }
    tracing::info!(plugins = ?plugin_names, "Loading plugins for multi-file compilation");
    let build_state = plugins::new_build_state();
    let mut loader = plugins::WasmPluginLoader::new().map_err(|e| {
        vec![CompilerError::PluginError {
            message: format!("Failed to create plugin loader: {}", e),
            location: None,
        }]
    })?;
    let registry = loader
        .load_plugins_with_build_state(plugin_names, std::sync::Arc::clone(&build_state))
        .map_err(|e| {
            vec![CompilerError::PluginError {
                message: plugin_load_failure(&e),
                location: None,
            }]
        })?;
    Ok((Some(std::sync::Arc::new(registry)), Some(build_state)))
}

/// What the type checker needs to know about the code plugins emitted.
struct PluginEmittedCode {
    /// Files of plugin-injected modules, which may call private functions
    /// of user modules (SEM005).
    files: std::collections::HashSet<String>,
    /// Plugin-emitted function -> header of the user's block it came from,
    /// for function-level diagnostics (compiler-old #142).
    function_blocks: std::collections::HashMap<String, ast::SourceLocation>,
    /// Plugin-emitted functions that run while a request is handled
    /// (`_emit_function` flag 16), for CONC002.
    request_handlers: std::collections::HashSet<String>,
}

impl PluginEmittedCode {
    fn collect(unit: &compilation::CompilationUnit) -> Self {
        let mut code = Self {
            files: std::collections::HashSet::new(),
            function_blocks: std::collections::HashMap::new(),
            request_handlers: std::collections::HashSet::new(),
        };
        for module in unit
            .compilation_order
            .iter()
            .filter_map(|id| unit.get_module(*id))
        {
            if module.plugin_generated {
                code.files
                    .insert(module.file_path.to_string_lossy().to_string());
            }
            for (name, location) in &module.plugin_function_blocks {
                code.function_blocks
                    .entry(name.clone())
                    .or_insert_with(|| location.clone());
            }
            code.request_handlers
                .extend(module.plugin_request_handlers.iter().cloned());
        }
        code
    }
}

/// Functions and classes written in source files (plugin-generated
/// declarations excluded).
fn user_declaration_counts(program: &crate::hir::HirProgram) -> (usize, usize) {
    let functions = program
        .functions
        .iter()
        .filter(|f| ast::is_user_source_location(&f.location))
        .count();
    let classes = program
        .classes
        .iter()
        .filter(|c| ast::is_user_source_location(&c.location))
        .count();
    (functions, classes)
}

/// Add a class stub for every type the loaded plugins declare (`Request`,
/// ...), so the HIR validator does not reject them as undefined types.
///
/// Field types are Clean type spellings (`string`, `integer:64`,
/// `list<Item>`, or another class such as `RequestAuth`) and are parsed like
/// a type annotation. Mapping every non-primitive spelling to `any` made a
/// class-typed field (`Request.auth`) an `any`, so a chained read
/// (`req.auth.userId`) became a dynamic lookup on a class instance and
/// returned an empty value.
///
/// A library type has no constructor taking arguments (compiler-old #153):
/// the returned map records, per added type, how a program gets a value of
/// it, for the type checker's message.
fn add_plugin_types(
    program: &mut crate::hir::HirProgram,
    registry: &plugins::PluginRegistry,
) -> Result<std::collections::HashMap<String, String>, Vec<CompilerError>> {
    use crate::hir::hir_builder::HirBuilder;
    use crate::hir::{HirClass, HirField};
    let mut plugin_types = std::collections::HashMap::new();
    for manifest in registry.loaded_manifests().values() {
        for type_def in &manifest.language.types {
            if program.classes.iter().any(|c| c.name == type_def.name) {
                continue;
            }
            plugin_types.insert(
                type_def.name.clone(),
                plugin_type_origin(manifest, &type_def.name),
            );
            let fields: Vec<HirField> = type_def
                .fields
                .iter()
                .map(|f| {
                    let field_type = HirBuilder::type_from_source(&f.type_).map_err(|e| {
                        let message = format!(
                            "Plugin '{}' declares field '{}.{}' with an invalid type: {}",
                            manifest.plugin.name,
                            type_def.name,
                            f.name,
                            e.message()
                        );
                        vec![CompilerError::validation_error(message, Default::default())]
                    })?;
                    Ok(HirField {
                        name: f.name.clone(),
                        field_type,
                        initializer: None,
                        is_private: false,
                        list_behavior: crate::ast::ListBehavior::Default,
                        location: Default::default(),
                    })
                })
                .collect::<Result<_, Vec<CompilerError>>>()?;
            program.classes.push(HirClass {
                name: type_def.name.clone(),
                type_parameters: Vec::new(),
                parent: None,
                fields,
                constructor: None,
                methods: Vec::new(),
                invariants: Vec::new(),
                capabilities: Vec::new(),
                location: Default::default(),
            });
        }
    }
    Ok(plugin_types)
}

/// True when `source` uses `word` as a name: not inside a longer name and
/// not as a member (`x.process`). A `word` that ends with `.` is a namespace
/// prefix (`process.`), so what follows it is not checked. A cheap,
/// over-approximate test (a mention in a comment or text counts) that decides
/// only whether the built-in type of a library is added to the program.
fn mentions_name(source: &str, word: &str) -> bool {
    let is_name_char = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
    let is_prefix = word.ends_with('.');
    source.match_indices(word).any(|(at, _)| {
        let starts_name = source[..at]
            .chars()
            .next_back()
            .is_none_or(|before| !is_name_char(before));
        let ends_name = is_prefix
            || source[at + word.len()..]
                .chars()
                .next()
                .is_none_or(|after| !(after.is_alphanumeric() || after == '_'));
        starts_name && ends_name
    })
}

/// True when a source file of the program has an `endpoints:` block: the
/// program is a web server, not a command-line program (decision 06).
fn program_has_endpoints(unit: &compilation::CompilationUnit) -> bool {
    unit.modules
        .values()
        .filter(|module| !module.plugin_generated)
        .any(|module| {
            module.source.lines().any(|line| {
                line.split("//")
                    .next()
                    .is_some_and(|code| code.trim_end() == "endpoints:")
            })
        })
}

/// Add the built-in class `ProcessResult` (`output`, `errors`, `code`) to the
/// program when its code uses the `process` module or the type (decision 06).
/// `process.run` returns it, filled from the JSON object the host gives
/// (`ProcessResult.fromData`). A program that declares its own class of that
/// name while using `process` is an error: the name is the module's.
fn add_process_result_type(
    program: &mut crate::hir::HirProgram,
    unit: &compilation::CompilationUnit,
) -> Result<(), Vec<CompilerError>> {
    use crate::hir::{HirClass, HirField, HirType};
    const NAME: &str = "ProcessResult";
    let uses_process = unit
        .modules
        .values()
        .filter(|module| !module.plugin_generated)
        .any(|module| {
            mentions_name(&module.source, "process.") || mentions_name(&module.source, NAME)
        });
    if !uses_process {
        return Ok(());
    }
    if let Some(user_class) = program.classes.iter().find(|c| c.name == NAME) {
        return Err(vec![CompilerError::validation_error(
            format!(
                "`{NAME}` is the type of the `process` module's results: name this class \
                 something else"
            ),
            user_class.location.clone(),
        )]);
    }
    let field = |name: &str, field_type: HirType| HirField {
        name: name.to_string(),
        field_type,
        initializer: None,
        is_private: false,
        list_behavior: crate::ast::ListBehavior::Default,
        location: Default::default(),
    };
    program.classes.push(HirClass {
        name: NAME.to_string(),
        type_parameters: Vec::new(),
        parent: None,
        fields: vec![
            field("output", HirType::String),
            field("errors", HirType::String),
            field("code", HirType::Integer),
        ],
        constructor: None,
        methods: Vec::new(),
        invariants: Vec::new(),
        capabilities: Vec::new(),
        location: Default::default(),
    });
    Ok(())
}

/// Stage 3b: HIR validation (ordering rules, contract placement, ...) of
/// the merged program, with the plugins' rules. Returns the warnings.
///
/// Plugin language names (`req.query`) are added as externals for the
/// validation only, so the validator can derive plugin namespaces; they are
/// removed afterwards and never become WASM imports (the canonical
/// `_namespace_fn` names are registered through the bridge path).
fn validate_merged_hir(
    program: &mut crate::hir::HirProgram,
    registry: Option<&plugins::PluginRegistry>,
    bridge_functions: &[plugins::BridgeFunction],
    lang_to_bridge: &std::collections::HashMap<String, String>,
    request_handlers: &std::collections::HashSet<String>,
) -> Result<Vec<CompilerError>, Vec<CompilerError>> {
    use crate::hir::validation::HirValidator;
    add_language_alias_externals(program, bridge_functions, lang_to_bridge);
    let handler_bridges = handler_bridges_from_slice(bridge_functions);
    let literal_rules = registry
        .map(|r| r.registered_literal_rules())
        .unwrap_or_default();
    let removed_namespaces = registry
        .map(|r| r.removed_language_namespaces())
        .unwrap_or_default();
    let warnings = HirValidator::validate_with_plugin_rules(
        program,
        &handler_bridges,
        &literal_rules,
        &removed_namespaces,
        request_handlers,
    )?;
    tracing::debug!("Stage 3b complete: HIR validation passed");
    if !lang_to_bridge.is_empty() {
        program
            .externals
            .retain(|e| !lang_to_bridge.contains_key(&e.name));
    }
    Ok(warnings)
}

/// An external for each plugin language name (`req.query` -> its bridge),
/// unless the program already declares one.
fn add_language_alias_externals(
    program: &mut crate::hir::HirProgram,
    bridge_functions: &[plugins::BridgeFunction],
    lang_to_bridge: &std::collections::HashMap<String, String>,
) {
    use crate::hir::{HirExternalFunction, HirParameter, HirType};
    let bridge_by_name: std::collections::HashMap<&str, &plugins::BridgeFunction> =
        bridge_functions
            .iter()
            .map(|bf| (bf.name.as_str(), bf))
            .collect();
    for (lang_name, bridge_name) in lang_to_bridge {
        if program.externals.iter().any(|e| e.name == *lang_name) {
            continue;
        }
        let Some(bf) = bridge_by_name.get(bridge_name.as_str()) else {
            continue;
        };
        let parameters: Vec<HirParameter> = bf
            .params
            .iter()
            .enumerate()
            .map(|(i, _)| HirParameter {
                name: format!("arg{}", i),
                param_type: HirType::Integer,
                default_value: None,
                list_behavior: crate::ast::ListBehavior::Default,
                location: Default::default(),
            })
            .collect();
        program.externals.push(HirExternalFunction {
            name: lang_name.clone(),
            parameters,
            return_type: HirType::Void,
            module: bf.module.clone(),
            location: Default::default(),
        });
    }
}

/// How a program gets a value of the type `type_name` that the plugin of
/// `manifest` declares: the library's name and the language functions whose
/// result holds the type (`req.files()`, `req.file(fieldName)`).
fn plugin_type_origin(manifest: &plugins::PluginManifest, type_name: &str) -> String {
    let plugin = manifest.plugin.name.as_str();
    let library = plugin.strip_prefix("frame.").unwrap_or(plugin);
    let makers: Vec<String> = manifest
        .language
        .functions
        .iter()
        .filter(|f| {
            f.returns.as_deref().is_some_and(|returns| {
                returns
                    .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .any(|word| word == type_name)
            })
        })
        .map(|f| {
            let shown = f
                .signature
                .split("->")
                .next()
                .unwrap_or(&f.signature)
                .trim();
            if shown.contains('(') {
                shown.to_string()
            } else {
                format!("{}()", f.name)
            }
        })
        .collect();
    let source = match makers.as_slice() {
        [] => "that library".to_string(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} or {}", rest.join(", "), last),
    };
    format!("it is a type of the {library} library, and a value of it comes from {source}")
}

/// Name resolution with plugin bridges, language aliases (`db.query`),
/// language function definitions and helper aliases. Language names are only
/// registered alongside bridge declarations: without any, the registry-wide
/// aliases (e.g. `fs.write_bytes`) stay with the resolver's built-in
/// signatures instead of being retyped from the function registry.
fn resolve_with_plugin_names(
    hir: crate::hir::HirProgram,
    bridge_functions: &[plugins::BridgeFunction],
    lang_to_bridge: std::collections::HashMap<String, String>,
    lang_fn_defs: std::collections::HashMap<String, plugins::plugin_abi::PluginFunctionDef>,
    lang_to_helper: std::collections::HashMap<String, String>,
    lang_helper_owners: std::collections::HashMap<String, String>,
) -> Result<crate::resolver::ResolutionResult, Vec<CompilerError>> {
    use crate::resolver::NameResolver as Resolver;
    if bridge_functions.is_empty() {
        return Resolver::resolve(hir);
    }
    Resolver::resolve_with_bridge_aliases_fn_defs_and_helpers(
        hir,
        bridge_functions,
        &lang_to_bridge,
        lang_fn_defs,
        lang_to_helper,
        lang_helper_owners,
    )
}

/// Required-parameter-count overrides for plugin language-alias functions
/// that declare `param_defaults`. The resolver encodes parameter types but not
/// optionality, so the type checker needs these counts to accept calls that
/// omit optional trailing arguments.
pub(crate) fn required_param_counts(
    registry: &plugins::PluginRegistry,
    resolved_hir: &crate::resolver::ResolvedHirProgram,
) -> std::collections::HashMap<crate::resolver::SymbolId, usize> {
    let mut counts = std::collections::HashMap::new();
    for (lang_name, lang_def) in &registry.language_function_defs() {
        if lang_def.param_defaults.is_empty() {
            continue;
        }
        let required = lang_def
            .param_defaults
            .iter()
            .filter(|s| s.is_empty())
            .count();
        let total = lang_def
            .params
            .as_ref()
            .map(|p| p.len())
            .unwrap_or(lang_def.param_defaults.len());
        if required < total {
            if let Some(sym_id) = resolved_hir.symbol_table.lookup_symbol(lang_name.as_str()) {
                counts.insert(sym_id, required);
            }
        }
    }
    counts
}

/// Plugin Contracts v2 §2.5 — extract a snapshot of every `_build_state_set`
/// write made during a compile. Returns an empty map when the build had no
/// plugins (and therefore no shared keystore) or when the mutex is poisoned.
pub(crate) fn snapshot_build_state(
    state: Option<&plugins::BuildState>,
) -> std::collections::BTreeMap<String, String> {
    state
        .and_then(|s| s.lock().ok().map(|g| g.clone()))
        .unwrap_or_default()
}

/// Compile a Clean Language project for browser hydration (`frontend.wasm`).
///
/// Convenience wrapper around [`compile_multi_file_with_memory_tier`] with
/// `client_mode: true`. Produces a WASM module suitable for instantiation by
/// frame.ui's `loader.js`: server-only modules are dropped from the merge and
/// the `_start` export is a no-op so the browser does not attempt to invoke
/// server bridge functions (`_http_listen`, `_db_query`, etc.) at hydration.
///
/// Spec: `foundation/docs/libraries/ui.md` §UI-B009.
pub fn compile_multi_file_client_mode<P: AsRef<std::path::Path>>(
    entry_path: P,
    search_paths: Vec<std::path::PathBuf>,
    opt_level: u8,
) -> Result<Vec<u8>, Vec<CompilerError>> {
    // Client builds emit `frontend.wasm` only — they do not write a build
    // manifest, so the populated build_state snapshot is intentionally
    // discarded here. Callers that need it must use
    // [`compile_multi_file_with_memory_tier`] directly.
    compile_multi_file_with_memory_tier(
        entry_path,
        search_paths,
        opt_level,
        None,
        MemoryTier::Standard,
        true,
    )
    .map(|(bytes, _state)| bytes)
}

/// Compile a Clean Language project in release mode.
///
/// Identical to [`compile_multi_file_with_memory_tier`] but with `release_mode` enabled:
/// `always:` invariant checks are stripped from the compiled WASM output, producing
/// a smaller and faster binary suitable for production deployments.
///
/// For development (where you want all invariant checks active), use
/// `compile_multi_file_with_memory_tier` instead.
pub fn compile_multi_file_release<P: AsRef<std::path::Path>>(
    entry_path: P,
    search_paths: Vec<std::path::PathBuf>,
    opt_level: u8,
    explicit_tier: Option<MemoryTier>,
    target_default: MemoryTier,
) -> Result<(Vec<u8>, std::collections::BTreeMap<String, String>), Vec<CompilerError>> {
    compile_multi_file_impl(
        entry_path.as_ref(),
        search_paths,
        opt_level,
        explicit_tier,
        target_default,
        false,
        true,
        None,
    )
}
