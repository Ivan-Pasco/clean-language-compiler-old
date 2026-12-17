/*!
 * Plugin Expander - AST transformation pass for framework block expansion
 *
 * This module provides the expansion pass that runs between parsing and HIR
 * transformation. It walks the AST, finds FrameworkBlock nodes, and replaces
 * them with expanded Clean Language statements using registered plugins.
 */

use super::{FrameworkBlock, PluginError, PluginRegistry};
use crate::ast::{Class, ExternalFunction, Function, Program, StateBlock, Statement};
use crate::error::CompilerError;
use crate::plugins::enforcement::validate_plugin_permissions;
use std::collections::HashMap;

/// Merge `incoming` into `target` using the contract described on
/// `PluginExpansion::state`: declarations from `incoming` are appended after
/// any existing declarations (preserving plugin-then-user order across the
/// life of the expander, since plugin-contributed state is accumulated into
/// `pending_state` before the user's `program.state` is folded in by the
/// caller), computed values likewise. At most one `rules:` block survives;
/// duplicate rules blocks would silently overwrite each other so we keep the
/// first non-None and the caller is responsible for raising an error if two
/// distinct sources contribute one. `scope` is taken from the first non-None
/// block; mismatched scopes are also a caller concern (top-level `state:` is
/// always App scope per `foundation/spec/semantic-rules.md`).
/// Stamp plugin origin across an entire `PluginExpansion` payload: the
/// top-level statements, the start_function body, every plugin-emitted
/// free function body, and every plugin-emitted class method body. This is
/// the top-level entry point every FrameworkBlock branch should call after
/// obtaining the expansion.
fn stamp_plugin_origin_expansion(
    expansion: &mut super::PluginExpansion,
    plugin_name: &str,
    block: Option<&crate::ast::SourceLocation>,
) {
    // The marker carries the user's block, so a diagnostic in this code is
    // shown at the block (plugin-contract.md §5.4, #178).
    let marker = crate::ast::plugin_origin_marker(plugin_name, block);
    stamp_plugin_origin(&mut expansion.statements, &marker);
    if let Some(ref mut start_fn) = expansion.start_function {
        stamp_plugin_origin(&mut start_fn.body, &marker);
    }
    for f in expansion.functions.iter_mut() {
        stamp_plugin_origin(&mut f.body, &marker);
    }
    for c in expansion.classes.iter_mut() {
        for m in c.methods.iter_mut() {
            stamp_plugin_origin(&mut m.body, &marker);
        }
    }
}

/// Stamp every statement in `stmts` whose `SourceLocation.file` is missing
/// or one of the compiler's known synthetic markers with `<plugin:NAME>`.
/// Recurses into compound statements (`If`, `While`, `Iterate`,
/// `RangeIterate`, `OnErrorBlock`) so nested plugin-synthesized statements
/// are routed correctly too.
///
/// Real user file paths are left alone so debugging info survives when a
/// plugin block is nested inside user code.
///
/// Resolves `TELEMETRY-SYNTHETIC-ORIGIN-CLASSIFICATION` (fingerprint
/// f5f2a9954225): before this stamp, SEM007 errors surfaced from
/// plugin-synthesized code carried an empty `SourceLocation`, so the
/// telemetry classifier defaulted them to `component=compiler` instead of
/// routing to the plugin's owning component (framework for frame.*).
/// Names of the functions `stmts` registers as request handlers: the
/// argument at `registers_handler_at_arg` of every handler-registering bridge
/// call (plugin-contract.md §3.6). Only the plugins' declarations count.
fn registered_request_handlers(
    stmts: &[Statement],
    bridges: &[(String, usize)],
) -> std::collections::HashSet<String> {
    use crate::ast::{Expression, Value};
    fn handler_name(expr: &Expression) -> Option<String> {
        match expr {
            Expression::Variable(name) => Some(name.clone()),
            Expression::Literal(Value::String(name)) => Some(name.clone()),
            _ => None,
        }
    }
    fn scan_expr(
        expr: &Expression,
        bridges: &[(String, usize)],
        out: &mut std::collections::HashSet<String>,
    ) {
        if let Expression::Call(callee, args) = expr {
            let arg_index = bridges
                .iter()
                .find(|(name, _)| name == callee)
                .map(|(_, index)| *index);
            if let Some(name) = arg_index.and_then(|i| args.get(i)).and_then(handler_name) {
                out.insert(name);
            }
            for arg in args {
                scan_expr(arg, bridges, out);
            }
        }
    }
    fn scan_stmts(
        stmts: &[Statement],
        bridges: &[(String, usize)],
        out: &mut std::collections::HashSet<String>,
    ) {
        for stmt in stmts {
            match stmt {
                Statement::Expression { expr, .. } => scan_expr(expr, bridges, out),
                Statement::VariableDecl {
                    initializer: Some(expr),
                    ..
                } => scan_expr(expr, bridges, out),
                Statement::Assignment { value, .. } => scan_expr(value, bridges, out),
                Statement::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    scan_stmts(then_branch, bridges, out);
                    if let Some(else_branch) = else_branch {
                        scan_stmts(else_branch, bridges, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = std::collections::HashSet::new();
    scan_stmts(stmts, bridges, &mut out);
    out
}

/// True when `location` names a source file (not a `<…>` marker for
/// plugin-generated or compiler-synthesized code).
fn is_user_file_location(location: &crate::ast::SourceLocation) -> bool {
    !location.file.is_empty() && !location.file.starts_with('<') && location.line > 0
}

fn stamp_plugin_origin(stmts: &mut [Statement], marker: &str) {
    for stmt in stmts.iter_mut() {
        stamp_one_statement(stmt, marker);
    }
}

/// Recursive worker for `stamp_plugin_origin`. Stamps this statement's own
/// location then descends into any nested statement blocks.
fn stamp_one_statement(stmt: &mut Statement, marker: &str) {
    // Stamp own location.
    let loc = stmt.location_mut();
    match loc {
        Some(l) if crate::ast::is_synthetic_file_marker(&l.file) => {
            l.file = marker.to_string();
        }
        Some(_) => {
            // Real user file path — leave it alone.
        }
        None => {
            *loc = Some(crate::ast::SourceLocation {
                file: marker.to_string(),
                line: 0,
                column: 0,
                byte_start: None,
                byte_end: None,
            });
        }
    }
    // Descend into nested blocks.
    match stmt {
        Statement::If {
            then_branch,
            else_branch,
            ..
        } => {
            for s in then_branch.iter_mut() {
                stamp_one_statement(s, marker);
            }
            if let Some(body) = else_branch.as_mut() {
                for s in body.iter_mut() {
                    stamp_one_statement(s, marker);
                }
            }
        }
        Statement::Iterate { body, .. }
        | Statement::RangeIterate { body, .. }
        | Statement::While { body, .. } => {
            for s in body.iter_mut() {
                stamp_one_statement(s, marker);
            }
        }
        Statement::OnErrorBlock { error_block, .. } => {
            for s in error_block.iter_mut() {
                stamp_one_statement(s, marker);
            }
        }
        Statement::StandaloneErrorHandler { body, .. } => {
            for s in body.iter_mut() {
                stamp_one_statement(s, marker);
            }
        }
        _ => {}
    }
}

/// Tag lifecycle-slot statements so downstream passes can tell plugin
/// lifecycle output from user-authored `start:` code.
fn tag_lifecycle_output(statements: &mut [Statement]) {
    for stmt in statements {
        let loc = stmt.location_mut();
        match loc {
            Some(l) => l.file = crate::ast::LIFECYCLE_SLOT_OUTPUT_MARKER.to_string(),
            None => {
                *loc = Some(crate::ast::SourceLocation {
                    file: crate::ast::LIFECYCLE_SLOT_OUTPUT_MARKER.to_string(),
                    line: 0,
                    column: 0,
                    byte_start: None,
                    byte_end: None,
                });
            }
        }
    }
}

fn merge_state_block(target: &mut Option<StateBlock>, incoming: Option<StateBlock>) {
    let incoming = match incoming {
        Some(s) => s,
        None => return,
    };
    match target {
        None => *target = Some(incoming),
        Some(existing) => {
            existing.declarations.extend(incoming.declarations);
            existing.computed.extend(incoming.computed);
            if existing.rules.is_none() {
                existing.rules = incoming.rules;
            }
            // existing.scope and existing.location preserved — first writer wins.
        }
    }
}

/// Prepend statements to the program's start function body, creating the
/// start function if it doesn't exist. Used by lifecycle slot dispatch to
/// splice plugin-contributed init code ahead of any user `start:` code.
/// See `contracts/lifecycle.md` §3.2 / §3.4.
fn prepend_to_start(program: &mut Program, statements: Vec<Statement>) {
    if statements.is_empty() {
        return;
    }
    match program.start_function.as_mut() {
        Some(start_fn) => {
            // Prepend so the lifecycle slot runs before any user start: code.
            let mut new_body = statements;
            new_body.append(&mut start_fn.body);
            start_fn.body = new_body;
        }
        None => {
            program.start_function = Some(Function::new(
                "start".to_string(),
                Vec::new(),
                crate::ast::Type::Void,
                statements,
                None,
            ));
        }
    }
}

/// Merge one capability into `target` with name-based dedup. Returns
/// `Err(existing_name)` when a signature mismatch (`PLUGIN002`) is detected —
/// the caller emits a `CompilerError` referencing the pushed name.
///
/// Signature comparison ignores `location` and `default_body` — a capability
/// declares a contract of method names, parameter names/types, and return
/// types; two plugins may emit the same contract from different source spans
/// and should silently coalesce.
fn capability_signature_matches(a: &crate::ast::Capability, b: &crate::ast::Capability) -> bool {
    if a.methods.len() != b.methods.len() {
        return false;
    }
    for (am, bm) in a.methods.iter().zip(b.methods.iter()) {
        if am.name != bm.name {
            return false;
        }
        if am.return_type != bm.return_type {
            return false;
        }
        if am.parameters.len() != bm.parameters.len() {
            return false;
        }
        for (ap, bp) in am.parameters.iter().zip(bm.parameters.iter()) {
            if ap.name != bp.name || ap.type_ != bp.type_ {
                return false;
            }
        }
    }
    true
}

/// The PLUGIN002 error for a plugin-emitted capability whose signature
/// conflicts with an existing declaration of the same name.
fn capability_conflict(name: String) -> PluginError {
    PluginError::ValidationFailed {
        plugin_name: "(plugin-emitted capability)".to_string(),
        message: format!(
            "PLUGIN002: capability `{}` was emitted by a plugin with a signature that conflicts with the existing declaration (same name, different method set or types).",
            name
        ),
        location: None,
    }
}

/// Merge `incoming` capability into `program.capabilities`. Silent no-op when
/// an entry with the same name and matching signature already exists.
/// Returns `Err(name)` on signature conflict; caller emits PLUGIN002.
fn merge_capability(program: &mut Program, incoming: crate::ast::Capability) -> Result<(), String> {
    if let Some(existing) = program
        .capabilities
        .iter()
        .find(|c| c.name == incoming.name)
    {
        if capability_signature_matches(existing, &incoming) {
            return Ok(());
        }
        return Err(incoming.name);
    }
    program.capabilities.push(incoming);
    Ok(())
}

/// Where the start-function body of a plugin expansion is placed.
#[derive(Debug, Clone, Copy)]
enum StartPlacement {
    /// Merged into the program's start function (top-level blocks).
    Program,
    /// Spliced at the block's position, after its statements (blocks nested
    /// in function bodies, branches, loops, tests and class members, and
    /// ORM query expressions).
    Inline,
}

/// AST expander that transforms framework blocks into Clean Language code
/// The plugin and block a plugin-emitted function came from.
#[derive(Debug, Clone)]
struct FunctionOrigin {
    plugin_name: String,
    block_name: String,
    block_location: Option<crate::ast::SourceLocation>,
}

/// Maximum number of expansion passes over one block chain
/// (plugin-contract.md 5.5). A block still being expanded on pass
/// `MAX_EXPANSION_PASSES + 1` is rejected with PLUGIN011.
pub const MAX_EXPANSION_PASSES: usize = 8;

pub struct PluginExpander<'a> {
    registry: &'a PluginRegistry,
    /// How many framework-block expansions enclose the statements being
    /// walked: the output of a block is pass `expansion_depth + 1`.
    expansion_depth: usize,
    /// Track statistics for reporting
    blocks_expanded: usize,
    statements_generated: usize,
    /// Pending start function from plugin expansion
    pending_start: Option<Function>,
    /// Statements plugins emitted to run after the user's `start:` body
    /// (`_emit_statement_after_start`), in block order.
    pending_after_start: Vec<Statement>,
    /// Pending functions to add to the program
    pending_functions: Vec<Function>,
    /// For each pending function name, the plugin and block that emitted it.
    pending_function_origins: HashMap<String, FunctionOrigin>,
    /// Function name -> header location of the user block that emitted it,
    /// kept for the type checker so function-level errors on plugin-emitted
    /// functions point at the user's block (compiler-old #142).
    function_block_locations: HashMap<String, crate::ast::SourceLocation>,
    /// Pending class definitions from plugin expansion (e.g., ORM models)
    pending_classes: Vec<crate::ast::Class>,
    /// Pending top-level `can` capability declarations from plugin expansion
    /// via `_emit_capability` (typed-emission §3.18 / Amendment 13). Merged
    /// into `program.capabilities` with name-based dedup: identical entries
    /// silently coalesce; signature mismatches raise PLUGIN002.
    pending_capabilities: Vec<crate::ast::Capability>,
    /// Pending external functions from plugin expansion
    pending_externals: Vec<ExternalFunction>,
    /// Pending top-level `state:` block contributed by plugin expansion.
    /// Multiple plugin blocks emitting state: blocks (e.g. several `component:`
    /// blocks each contributing one `instance_<tag>` global) accumulate here
    /// via `merge_state_block`. The merged result is folded into
    /// `program.state` by `expand_program` and `expand_program_without_preambles`.
    pending_state: Option<StateBlock>,
    /// Permission violations collected during expansion (non-fatal; reported as errors)
    permission_errors: Vec<CompilerError>,
    /// Plugin Contracts v2 — whether this is a server-target build. Used to
    /// gate the `server_init` lifecycle slot per contracts/lifecycle.md §3.4.
    is_server_build: bool,
    /// Plugin Contracts v2 — whether this is a client-target build (the
    /// nested `frontend.wasm` compilation). The `client_init` slot is
    /// dispatched only here.
    is_client_build: bool,
    /// Plugin Contracts v2 — build context passed to every lifecycle slot
    /// call. See `contracts/lifecycle.md` §2.1. Set via `with_build_context`;
    /// defaults to an empty context populated only with versioning fields.
    build_context: super::BuildContext,
}

impl<'a> PluginExpander<'a> {
    /// Create a new expander with the given plugin registry.
    ///
    /// Defaults to a server-target build. Override via `with_build_target` if
    /// the parent build is producing client (browser) WASM.
    pub fn new(registry: &'a PluginRegistry) -> Self {
        Self {
            registry,
            expansion_depth: 0,
            blocks_expanded: 0,
            statements_generated: 0,
            pending_start: None,
            pending_after_start: Vec::new(),
            pending_functions: Vec::new(),
            pending_function_origins: HashMap::new(),
            function_block_locations: HashMap::new(),
            pending_classes: Vec::new(),
            pending_capabilities: Vec::new(),
            pending_externals: Vec::new(),
            pending_state: None,
            permission_errors: Vec::new(),
            is_server_build: true,
            is_client_build: false,
            build_context: super::BuildContext::new(),
        }
    }

    /// Resolve the name of the plugin that owns a given block or expression
    /// pattern. Used for `stamp_plugin_origin`. Consults both block handlers
    /// (`get_handler`, e.g. `canvasScene`) and expression handlers
    /// (`get_expression_handler`, e.g. `User.find`).
    fn plugin_name_for_block(&self, block_name: &str) -> Option<String> {
        self.registry
            .get_handler(block_name)
            .or_else(|| self.registry.get_expression_handler(block_name))
            .map(|h| h.name().to_string())
    }

    /// Plugin Contracts v2 — declare which build shape this expansion pass
    /// produces. Server builds receive `server_init` slot output; client
    /// builds receive `client_init`. Both receive `program_init` and
    /// `module_helpers`. See contracts/lifecycle.md §3.
    pub fn with_build_target(mut self, is_server: bool, is_client: bool) -> Self {
        self.is_server_build = is_server;
        self.is_client_build = is_client;
        self.build_context.target = if is_client {
            "browser".to_string()
        } else {
            "server".to_string()
        };
        self.build_context.client_mode = is_client;
        self
    }

    /// Plugin Contracts v2 — set the build context that gets passed to every
    /// lifecycle slot call. The registry takes a fresh `build_state` snapshot
    /// for every slot dispatch so plugins always see writes from earlier
    /// expand_block calls. See `contracts/lifecycle.md` §2.1, §2.5.
    pub fn with_build_context(mut self, context: super::BuildContext) -> Self {
        // Preserve the target derivation from `with_build_target` if it was
        // called first — the caller's explicit target wins over the default.
        let target = self.build_context.target.clone();
        let client_mode = self.build_context.client_mode;
        self.build_context = context;
        if !target.is_empty() {
            self.build_context.target = target;
            self.build_context.client_mode = client_mode;
        }
        self
    }

    /// Absorb an expansion a plugin produced for the entry module itself
    /// rather than for a framework block in it — a typed-emission plugin's
    /// `process_html` output for an HTML page entry.
    ///
    /// The expansion is folded in exactly like a top-level framework block:
    /// origin stamping, permission checks, start-function merging and queued
    /// functions/classes/capabilities/externals/state all go through
    /// `absorb_expansion`. Its top-level statements are placed ahead of the
    /// program's own statements so the following `expand_program` call
    /// expands any framework blocks they contain and merges everything
    /// queued here into the program.
    pub fn absorb_entry_expansion(
        &mut self,
        program: &mut Program,
        plugin_name: &str,
        expansion: super::PluginExpansion,
    ) {
        let mut statements =
            self.absorb_expansion(expansion, Some(plugin_name), StartPlacement::Program, None);
        statements.append(&mut program.statements);
        program.statements = statements;
    }

    /// Expand all framework blocks in a program
    ///
    /// This is the main entry point for the expansion pass. It walks the entire
    /// AST and replaces FrameworkBlock statements with their expanded form.
    ///
    /// # Arguments
    /// * `program` - The parsed program AST
    ///
    /// # Returns
    /// * `Ok(Program)` - The program with all framework blocks expanded
    /// * `Err(PluginError)` - If expansion fails
    pub fn expand_program(&mut self, mut program: Program) -> Result<Program, PluginError> {
        // Expand top-level statements using full expansion (which captures start functions)
        program.statements = self.expand_statements_full(program.statements)?;

        // Expand the user's start: block body. Without this, framework blocks
        // appearing inside start: — e.g. `integer x = Model.find: ...` — are
        // never dispatched to their plugin and reach HIR construction as raw
        // OrmQuery nodes, where they would fail SEM001. Top-level FrameworkBlock
        // statements go through expand_statements_full above, but VariableDecl
        // + OrmQuery initializers and ORM expression statements only become
        // visible to the plugin dispatch inside expand_statements (which is
        // also what we use for function bodies).
        if let Some(ref mut start_fn) = program.start_function {
            let body = std::mem::take(&mut start_fn.body);
            start_fn.body = self.expand_statements(body)?;
        }

        // Expand statements in functions
        program.functions = self.expand_functions(program.functions)?;
        program.screen_blocks = self.expand_screen_blocks(program.screen_blocks)?;

        // Expand statements in classes
        program.classes = self.expand_classes(program.classes)?;

        self.merge_pending_into(&mut program)?;

        // Plugin Contracts v2 — dispatch lifecycle slots.
        // See foundation/spec/framework/contracts/lifecycle.md §3.
        //
        // Slots are dispatched in a fixed order so plugins can reason about
        // what's available when they're called:
        //   1. module_helpers  → top-level functions/classes (every file)
        //   2. program_init    → program start: prelude (every build)
        //   3. server_init     → server bootstrap (server builds only)
        //   4. client_init     → client _start (client builds only)
        //
        // Plugins that have not declared a slot in their manifest are skipped
        // at the registry level — no WASM instantiation cost for inactive
        // slots. See PluginRegistry::invoke_lifecycle_slot.
        //
        // module_helpers contributes top-level functions/classes which are
        // merged in-place. The other slots contribute statements that go
        // into the start function. To preserve declaration order across
        // multiple slots, we accumulate their outputs first, then prepend
        // the assembled block to the existing start body in a single splice.
        let mut slot_prelude: Vec<Statement> = self.merge_module_helpers(&mut program)?;
        self.collect_slot_statements(&mut slot_prelude, "program_init")?;
        if self.is_server_build {
            self.collect_slot_statements(&mut slot_prelude, "server_init")?;
        }
        if self.is_client_build {
            // §1 — client_init contributes the body of the synthetic client
            // _start. Plugins that opted in (e.g. frame.ui's emit_ui_client_init)
            // emit component-instantiation + onMount() calls here.
            // Closes HYDRATE_AUTO once a plugin declares the slot.
            self.collect_slot_statements(&mut slot_prelude, "client_init")?;

            // CLIENT_PULLS_SERVER: The user's start: body is server-side code
            // (HTTP listen, migration registration, route setup). Clear it so
            // _start in frontend.wasm contains only browser-safe plugin output
            // (program_init + client_init). Without this, prepend_to_start leaves
            // the server SSR entry reachable from _start, pulling the entire
            // migration chain into the browser WASM via DCE BFS.
            //
            // The cleared body holds the route registrations, so the request
            // handlers they register (plugin-contract.md §3.6) are server-only
            // code with no caller in the browser: drop them too, or the client
            // artifact would carry request-context code (`req.*`, `session.*`,
            // `res.*`, server-host bridges) with nothing marking it as a
            // request handler (bridge-host-classes.md §6).
            if let Some(ref mut sf) = program.start_function {
                let handlers = registered_request_handlers(
                    &sf.body,
                    &self.registry.handler_registering_bridges(),
                );
                sf.body.clear();
                program.functions.retain(|f| !handlers.contains(&f.name));
            }
        }
        if !slot_prelude.is_empty() {
            prepend_to_start(&mut program, slot_prelude);
        }

        tracing::debug!(
            blocks_expanded = self.blocks_expanded,
            statements_generated = self.statements_generated,
            externals_added = program.externals.len(),
            "Plugin expansion complete"
        );

        Ok(program)
    }

    /// Plugin Contracts v2 — merge `module_helpers` contributions into the
    /// program's top-level functions/classes/externals/state. See
    /// `lifecycle.md` §3.1. Duplicate-name entries are silently skipped per
    /// the v1 preamble merge semantics. Statements the slot emits (top-level
    /// and start-function body) are returned so the caller places them at the
    /// head of the start prelude.
    fn merge_module_helpers(
        &mut self,
        program: &mut Program,
    ) -> Result<Vec<Statement>, PluginError> {
        let mut statements = Vec::new();
        for (plugin_name, expansion) in self
            .registry
            .invoke_lifecycle_slot_by_plugin("module_helpers", &self.build_context)?
        {
            self.check_expansion_permissions(&plugin_name, &expansion, None);
            for mut func in expansion.functions {
                if !program.functions.iter().any(|f| f.name == func.name) {
                    // Typed-emission helpers arrive without a source file.
                    // Tag them as plugin output so the GEN003 DCE pass drops
                    // the ones user code never reaches, and with them their
                    // bridge imports (Import Minimality Rule).
                    let untagged = func.location.as_ref().is_none_or(|l| l.file.is_empty());
                    if untagged {
                        let (line, column) = func
                            .location
                            .as_ref()
                            .map(|l| (l.line, l.column))
                            .unwrap_or((0, 0));
                        func.location = Some(crate::ast::SourceLocation {
                            file: crate::ast::PLUGIN_OUTPUT_MARKER.to_string(),
                            line,
                            column,
                            byte_start: None,
                            byte_end: None,
                        });
                    }
                    program.functions.push(func);
                }
            }
            for class in expansion.classes {
                if !program.classes.iter().any(|c| c.name == class.name) {
                    program.classes.push(class);
                }
            }
            // Plugin-emitted `can` capabilities from the module_helpers slot
            // merge with the same dedup rule as classes: identical signatures
            // silently coalesce; a name clash with a different signature
            // raises PLUGIN002. See typed-emission.md §3.18.
            for cap in expansion.capabilities {
                merge_capability(program, cap).map_err(capability_conflict)?;
            }
            for ext in expansion.externals {
                if !program.externals.iter().any(|e| e.name == ext.name) {
                    program.externals.push(ext);
                }
            }
            // Plugin state declarations precede the user's, matching
            // `merge_pending_into`.
            if expansion.state.is_some() {
                let user_state = program.state.take();
                program.state = expansion.state;
                merge_state_block(&mut program.state, user_state);
            }
            statements.extend(expansion.statements);
            if let Some(start_fn) = expansion.start_function {
                statements.extend(start_fn.body);
            }
        }
        tag_lifecycle_output(&mut statements);
        Ok(statements)
    }

    /// Plugin Contracts v2 — collect a single slot's contributed statements
    /// in declaration order. Used by `expand_program` to accumulate all slot
    /// outputs in fixed order (program_init → server_init → client_init)
    /// before splicing the assembled prelude into the start function.
    /// See `lifecycle.md` §3.
    fn collect_slot_statements(
        &mut self,
        accumulator: &mut Vec<Statement>,
        slot: &str,
    ) -> Result<(), PluginError> {
        for (plugin_name, expansion) in self
            .registry
            .invoke_lifecycle_slot_by_plugin(slot, &self.build_context)?
        {
            self.check_expansion_permissions(&plugin_name, &expansion, None);
            let mut stmts = expansion.into_inline_statements();
            tag_lifecycle_output(&mut stmts);
            accumulator.extend(stmts);
        }
        Ok(())
    }

    /// Merge everything the plugin expansions queued into `program`: the
    /// start-function body, the emitted functions (expanded first), classes,
    /// capabilities, externals and the `state:` block.
    fn merge_pending_into(&mut self, program: &mut Program) -> Result<(), PluginError> {
        if let Some(start_fn) = self.pending_start.take() {
            match program.start_function {
                // Plugin registrations (migrations, routes, roles, jobs) run
                // before the user's `start:` body, so `start:` sees them
                // applied (issue #138).
                Some(ref mut existing) => {
                    existing.body.splice(0..0, start_fn.body);
                }
                None => program.start_function = Some(start_fn),
            }
        }
        // A plugin's run loop runs after the user's `start:` body.
        if !self.pending_after_start.is_empty() {
            let after = std::mem::take(&mut self.pending_after_start);
            program
                .start_function
                .get_or_insert_with(|| {
                    Function::new(
                        "start".to_string(),
                        Vec::new(),
                        crate::ast::Type::Void,
                        Vec::new(),
                        None,
                    )
                })
                .body
                .extend(after);
        }

        // A function a block emitted must not take the name of one the user
        // wrote: only one of them would get the export (SEM003).
        for function in &self.pending_functions {
            let Some(origin) = self.pending_function_origins.get(&function.name) else {
                continue;
            };
            let user_location = program
                .functions
                .iter()
                .filter(|f| f.name == function.name)
                .find_map(|f| f.location.clone().filter(is_user_file_location));
            if let Some(user_location) = user_location {
                return Err(PluginError::DuplicateFunction {
                    name: function.name.clone(),
                    plugin_name: origin.plugin_name.clone(),
                    block_name: origin.block_name.clone(),
                    block_location: origin.block_location.clone(),
                    user_location,
                });
            }
        }
        self.pending_function_origins.clear();

        // Plugin-emitted functions (endpoint handlers, helpers) and class
        // methods (ORM models, component methods) can contain framework
        // blocks and ORM queries of their own — an `html:` page inside a
        // route handler, `html var="x":` in a component method — so they are
        // expanded before merging.
        self.merge_pending_functions(program)?;

        // Capabilities merge with dedup: identical signatures across
        // plugins/files are silently coalesced; a name clash with a different
        // signature raises PLUGIN002.
        // See foundation/spec/framework/contracts/typed-emission.md §3.18.
        for cap in self.pending_capabilities.drain(..) {
            merge_capability(program, cap).map_err(capability_conflict)?;
        }

        // Externals are deduplicated by name.
        for ext in self.pending_externals.drain(..) {
            if !program.externals.iter().any(|e| e.name == ext.name) {
                program.externals.push(ext);
            }
        }

        // Plugin-contributed state declarations come first; the user's own
        // state block (if any) is appended after, so user code can read
        // plugin-emitted instance globals during its own start: body.
        if self.pending_state.is_some() {
            let plugin_state = self.pending_state.take();
            let user_state = program.state.take();
            program.state = plugin_state;
            merge_state_block(&mut program.state, user_state);
        }
        Ok(())
    }

    /// Expand plugin-emitted functions and merge them into `program`.
    /// Expanding can emit further functions; repeat until none are left, with
    /// a bound against a plugin that never converges.
    fn merge_pending_functions(&mut self, program: &mut Program) -> Result<(), PluginError> {
        let mut rounds = 0;
        while !self.pending_functions.is_empty() || !self.pending_classes.is_empty() {
            rounds += 1;
            if rounds > 16 {
                return Err(PluginError::ExpansionFailed {
                    plugin_name: "expander".to_string(),
                    block_name: String::new(),
                    message: "plugin-emitted functions kept emitting new functions after 16 expansion rounds".to_string(),
                    location: None,
                });
            }
            let pending = std::mem::take(&mut self.pending_functions);
            let expanded = self.expand_functions(pending)?;
            program.functions.extend(expanded);
            let pending_classes = std::mem::take(&mut self.pending_classes);
            let expanded_classes = self.expand_classes(pending_classes)?;
            program.classes.extend(expanded_classes);
        }
        Ok(())
    }

    /// Like `expand_program` but skips preamble injection.
    ///
    /// Used for shared/non-entry modules in a multi-file build.  Preambles
    /// (e.g. `redirect`, `json`, `error` from frame.server) are program-level
    /// helpers that must appear exactly once in the merged HIR.  Injecting
    /// them into every module causes N duplicate symbols in the resolver (E001).
    /// The entry module calls `expand_program` (with preambles); all other
    /// modules call this variant so framework blocks are still expanded but
    /// no preamble helpers are duplicated.
    pub fn expand_program_without_preambles(
        &mut self,
        mut program: Program,
    ) -> Result<Program, PluginError> {
        program.statements = self.expand_statements_full(program.statements)?;
        // See expand_program: start: body must also be walked so plugin
        // dispatch reaches OrmQuery expressions / VariableDecls inside it.
        if let Some(ref mut start_fn) = program.start_function {
            let body = std::mem::take(&mut start_fn.body);
            start_fn.body = self.expand_statements(body)?;
        }
        program.functions = self.expand_functions(program.functions)?;
        program.screen_blocks = self.expand_screen_blocks(program.screen_blocks)?;
        program.classes = self.expand_classes(program.classes)?;

        self.merge_pending_into(&mut program)?;

        tracing::debug!(
            blocks_expanded = self.blocks_expanded,
            statements_generated = self.statements_generated,
            externals_added = program.externals.len(),
            "Plugin expansion complete (no preambles — shared module)"
        );

        Ok(program)
    }

    /// Expand framework blocks using full expansion (preserves start functions)
    fn expand_statements_full(
        &mut self,
        statements: Vec<Statement>,
    ) -> Result<Vec<Statement>, PluginError> {
        let mut result = Vec::with_capacity(statements.len());

        for stmt in statements {
            match stmt {
                Statement::FrameworkBlock {
                    name,
                    content,
                    attributes,
                    location,
                    body_location,
                } => {
                    let block = FrameworkBlock {
                        name,
                        content,
                        attributes,
                        location,
                        body_location,
                    };
                    // Top-level block: a plugin-generated start function is
                    // merged into the program's start function.
                    let expanded = self.expand_framework_block(block, StartPlacement::Program)?;
                    self.expansion_depth += 1;
                    let nested = self.expand_statements_full(expanded);
                    self.expansion_depth -= 1;
                    result.extend(nested?);
                }
                other => {
                    // Use regular expansion for non-framework statements
                    result.extend(self.expand_statements(vec![other])?);
                }
            }
        }

        Ok(result)
    }

    /// Expand framework blocks in a list of statements
    fn expand_statements(
        &mut self,
        statements: Vec<Statement>,
    ) -> Result<Vec<Statement>, PluginError> {
        let mut result = Vec::with_capacity(statements.len());

        let mut statements = statements.into_iter().peekable();
        while let Some(stmt) = statements.next() {
            let stmt = self.bare_orm_query_to_block_form(stmt);
            match stmt {
                Statement::FrameworkBlock {
                    name,
                    content,
                    attributes,
                    location,
                    body_location,
                } => {
                    let block_name = name.clone();
                    let block_location = location.clone();
                    let block = FrameworkBlock {
                        name,
                        content,
                        attributes,
                        location,
                        body_location,
                    };
                    // Nested block (function body, branch, loop, test, class
                    // member): its start-function body runs at the splice
                    // point, while helper functions, classes, capabilities,
                    // externals and state are still lifted to the program.
                    let expanded = self.expand_framework_block(block, StartPlacement::Inline)?;
                    self.expansion_depth += 1;
                    let nested = self.expand_statements(expanded);
                    self.expansion_depth -= 1;
                    let nested = nested?;
                    // A block that returns (an `html:` block without `var=`
                    // returns the page) ends the function: code after it
                    // would never run, so it is an error, not skipped.
                    let returns = nested
                        .iter()
                        .any(|statement| matches!(statement, Statement::Return { .. }));
                    if returns {
                        if let Some(after) = statements.peek() {
                            return Err(PluginError::CodeAfterReturningBlock {
                                block_name,
                                location: after.location().cloned().or(block_location),
                            });
                        }
                    }
                    result.extend(nested);
                }

                // Recursively expand nested statements
                Statement::If {
                    condition,
                    then_branch,
                    else_branch,
                    location,
                } => {
                    let expanded_then = self.expand_statements(then_branch)?;
                    let expanded_else = else_branch
                        .map(|stmts| self.expand_statements(stmts))
                        .transpose()?;
                    result.push(Statement::If {
                        condition,
                        then_branch: expanded_then,
                        else_branch: expanded_else,
                        location,
                    });
                }

                Statement::Iterate {
                    iterator,
                    collection,
                    body,
                    location,
                } => {
                    let expanded_body = self.expand_statements(body)?;
                    result.push(Statement::Iterate {
                        iterator,
                        collection,
                        body: expanded_body,
                        location,
                    });
                }

                Statement::RangeIterate {
                    iterator,
                    start,
                    end,
                    step,
                    body,
                    location,
                } => {
                    let expanded_body = self.expand_statements(body)?;
                    result.push(Statement::RangeIterate {
                        iterator,
                        start,
                        end,
                        step,
                        body: expanded_body,
                        location,
                    });
                }

                Statement::Test {
                    name,
                    body,
                    location,
                } => {
                    let expanded_body = self.expand_statements(body)?;
                    result.push(Statement::Test {
                        name,
                        body: expanded_body,
                        location,
                    });
                }

                Statement::OnErrorBlock {
                    expression,
                    error_block,
                    location,
                } => {
                    let expanded_block = self.expand_statements(error_block)?;
                    result.push(Statement::OnErrorBlock {
                        expression,
                        error_block: expanded_block,
                        location,
                    });
                }

                Statement::StandaloneErrorHandler { body, location } => {
                    let expanded_body = self.expand_statements(body)?;
                    result.push(Statement::StandaloneErrorHandler {
                        body: expanded_body,
                        location,
                    });
                }

                // Variable declaration whose initializer is an ORM query block expression.
                //
                // `list<User> rows = User.find:\n\tjoin: ...\n\twhere: ...`
                //
                // The block content carries the variable binding as a header line
                // (`type name =`) so the plugin can emit the correct assignment
                // statement.
                Statement::VariableDecl {
                    ref name,
                    ref type_,
                    initializer:
                        Some(crate::ast::Expression::OrmQuery {
                            ref model,
                            ref verb,
                            ref content,
                            ref location,
                        }),
                    location: ref statement_location,
                } => {
                    let block_content = format!("{} {} =\n{}", type_, name, content);
                    let anchor = statement_location.as_ref().unwrap_or(location);
                    match self.expand_orm_query(model, verb, block_content, location, anchor)? {
                        Some(expanded) => result.extend(expanded),
                        // No plugin registered for this expression pattern — keep the
                        // statement as-is. Semantic analysis will emit a helpful error.
                        None => result.push(stmt),
                    }
                }

                // Return statement whose value is an ORM query block expression.
                //
                // `return Model.<verb>:` for expression-returning verbs (count, exists,
                // first, find, findOrFail, insert_id, paginate, cursor). The expander
                // dispatches the block to its plugin and re-wraps the resulting bare
                // expression as `Return { value: Some(expr) }`. Without this arm the
                // OrmQuery survives to HIR and trips SEM001 even though the verb is
                // registered.
                Statement::Return {
                    value:
                        Some(crate::ast::Expression::OrmQuery {
                            ref model,
                            ref verb,
                            ref content,
                            ref location,
                        }),
                    location: ref return_location,
                } => {
                    // No binding header — plugin emits the bare expression.
                    let anchor = return_location.as_ref().unwrap_or(location);
                    let Some(mut expanded) =
                        self.expand_orm_query(model, verb, content.clone(), location, anchor)?
                    else {
                        // No plugin claims this verb — leave intact so HIR emits SEM001.
                        result.push(stmt);
                        continue;
                    };
                    // Expression-returning verbs produce a single bare expression
                    // (e.g. `__Model_count(...)`) which parses as one
                    // `Statement::Expression`. Re-wrap that as a Return.
                    if expanded.len() == 1 {
                        if let Statement::Expression { expr, .. } = expanded.remove(0) {
                            result.push(Statement::Return {
                                value: Some(expr),
                                location: return_location.clone(),
                            });
                            continue;
                        }
                    }
                    // Plugin returned a non-expression or multi-statement shape —
                    // not legal as the operand of `return`. Emit the statements
                    // followed by a bare `return` so codegen still terminates the
                    // function. A type error will surface for non-void functions.
                    result.extend(expanded);
                    result.push(Statement::Return {
                        value: None,
                        location: return_location.clone(),
                    });
                }

                // Expression statement whose expression is a standalone ORM query block.
                //
                // `User.find:\n\twhere: ...` — used as a statement (result discarded).
                Statement::Expression {
                    expr:
                        crate::ast::Expression::OrmQuery {
                            ref model,
                            ref verb,
                            ref content,
                            ref location,
                        },
                    location: ref statement_location,
                } => match self.expand_orm_query(
                    model,
                    verb,
                    content.clone(),
                    location,
                    statement_location.as_ref().unwrap_or(location),
                )? {
                    Some(expanded) => result.extend(expanded),
                    None => result.push(stmt),
                },

                // Pass through statements that don't contain nested statements
                other => result.push(other),
            }
        }

        Ok(result)
    }

    /// Dispatch one framework block to its plugin and absorb the full
    /// expansion. Returns the statements to splice in place of the block
    /// (not yet recursively expanded — the caller does that).
    ///
    /// A block with no registered plugin is an error: nothing downstream
    /// handles a pass-through FrameworkBlock — resolver, type checker, HIR,
    /// MIR and codegen all skip it — so it would vanish silently and the
    /// program would compile with a missing feature.
    fn expand_framework_block(
        &mut self,
        block: FrameworkBlock,
        placement: StartPlacement,
    ) -> Result<Vec<Statement>, PluginError> {
        if !self.registry.handles(&block.name) {
            return Err(PluginError::UnknownBlockType {
                block_name: block.name,
                location: block.location,
            });
        }
        if self.expansion_depth >= MAX_EXPANSION_PASSES {
            return Err(PluginError::ExpansionCycle {
                plugin_name: self
                    .plugin_name_for_block(&block.name)
                    .unwrap_or_else(|| "<unknown>".to_string()),
                block_name: block.name,
                passes: MAX_EXPANSION_PASSES,
                location: block.location,
            });
        }
        let expansion = self.registry.expand_full(&block)?;
        let plugin_name = self
            .registry
            .get_handler(&block.name)
            .map(|h| h.name().to_string());
        tracing::trace!(block_name = %block.name, "Expanded framework block");
        Ok(self.absorb_expansion(expansion, plugin_name.as_deref(), placement, Some(&block)))
    }

    /// The bare query form `<Model>.<verb>` with no body (frame-data.ebnf
    /// `query_argument` may be empty, e.g. `integer n = User.count`) parses as
    /// a property access. When a plugin claims `<Model>.<verb>` and `<Model>`
    /// is a class name, rewrite the initializer / return value into an
    /// `OrmQuery` with an empty body so it expands like the block form.
    fn bare_orm_query_to_block_form(&self, stmt: Statement) -> Statement {
        fn bare_query(
            expr: &crate::ast::Expression,
            registry: &PluginRegistry,
        ) -> Option<crate::ast::Expression> {
            let crate::ast::Expression::PropertyAccess {
                object,
                property,
                location,
            } = expr
            else {
                return None;
            };
            let crate::ast::Expression::Variable(model) = object.as_ref() else {
                return None;
            };
            if !model.starts_with(|c: char| c.is_ascii_uppercase())
                || !registry.handles_as_expression(&format!("{}.{}", model, property))
            {
                return None;
            }
            Some(crate::ast::Expression::OrmQuery {
                model: model.clone(),
                verb: property.clone(),
                content: String::new(),
                location: location.clone(),
            })
        }

        match stmt {
            Statement::VariableDecl {
                name,
                type_,
                initializer: Some(init),
                location,
            } => {
                let initializer = Some(bare_query(&init, self.registry).unwrap_or(init));
                Statement::VariableDecl {
                    name,
                    type_,
                    initializer,
                    location,
                }
            }
            Statement::Return {
                value: Some(value),
                location,
            } => Statement::Return {
                value: Some(bare_query(&value, self.registry).unwrap_or(value)),
                location,
            },
            other => other,
        }
    }

    /// Dispatch an ORM query block expression (`Model.<verb>: ...`) to the
    /// plugin that registered the `Model.<verb>` expression pattern. Returns
    /// `Ok(None)` when no plugin claims the pattern so the caller keeps the
    /// original statement (HIR then reports SEM001). The returned statements
    /// are already recursively expanded.
    ///
    /// The statements that replace the user's statement stand for it, so
    /// those not placed in the user's file get `statement_location` (the
    /// user's statement); code nested in them keeps its own location.
    fn expand_orm_query(
        &mut self,
        model: &str,
        verb: &str,
        content: String,
        location: &crate::ast::SourceLocation,
        statement_location: &crate::ast::SourceLocation,
    ) -> Result<Option<Vec<Statement>>, PluginError> {
        let block_name = format!("{}.{}", model, verb);
        if !self.registry.handles_as_expression(&block_name) {
            return Ok(None);
        }
        let block = FrameworkBlock {
            name: block_name,
            content,
            attributes: Vec::new(),
            location: Some(location.clone()),
            // The content may carry a synthesized binding header line, so
            // its lines are not the source's.
            body_location: None,
        };
        let expansion = self.registry.expand_full(&block)?;
        let plugin_name = self.plugin_name_for_block(&block.name);
        // Statements a v3 plugin emits via `_emit_statement_into_start` land
        // at the ORM block's splice point (e.g. `n = __Model_count(...)`).
        let mut expanded = self.absorb_expansion(
            expansion,
            plugin_name.as_deref(),
            StartPlacement::Inline,
            Some(&block),
        );
        if is_user_file_location(statement_location) {
            for stmt in expanded.iter_mut() {
                let loc = stmt.location_mut();
                if !loc.as_ref().is_some_and(is_user_file_location) {
                    *loc = Some(statement_location.clone());
                }
            }
        }
        tracing::trace!(
            block_name = %block.name,
            expanded_count = expanded.len(),
            "Expanded ORM query expression"
        );
        self.expand_statements(expanded).map(Some)
    }

    /// Fold one plugin expansion into the expander state and return the
    /// statements that replace the block at its splice point.
    ///
    /// Every dispatch path (top-level blocks, nested blocks, ORM query
    /// expressions) goes through here so none of them can drop part of the
    /// expansion:
    /// - plugin origin is stamped on all synthesized code (telemetry routes
    ///   diagnostics on it to the plugin's owning component — fingerprint
    ///   f5f2a9954225);
    /// - the inline statements are checked against the plugin's declared
    ///   `[bridge]` functions; violations are collected for the caller
    ///   (`check_permissions`);
    /// - functions, classes, capabilities, externals and the `state:` block
    ///   are queued for merging into the program;
    /// - the start-function body is merged into the program start function
    ///   (`StartPlacement::Program`) or spliced inline after the statements
    ///   (`StartPlacement::Inline`).
    fn absorb_expansion(
        &mut self,
        mut expansion: super::PluginExpansion,
        plugin_name: Option<&str>,
        placement: StartPlacement,
        block: Option<&FrameworkBlock>,
    ) -> Vec<Statement> {
        let user_source = block.map(|b| b.content.as_str());
        if let Some(plugin_name) = plugin_name {
            let user_block = block
                .and_then(|b| b.location.as_ref())
                .filter(|l| is_user_file_location(l));
            stamp_plugin_origin_expansion(&mut expansion, plugin_name, user_block);
        }
        if let Some(location) = block
            .and_then(|b| b.location.as_ref())
            .filter(|l| is_user_file_location(l))
        {
            for function in &expansion.functions {
                self.function_block_locations
                    .entry(function.name.clone())
                    .or_insert_with(|| location.clone());
            }
            // A class extension's diagnostics (the extended class is not
            // declared) point at the block that asked for it.
            for class in expansion.classes.iter_mut() {
                if class.location.is_none()
                    && crate::hir::class_extension::is_extension_name(&class.name)
                {
                    class.location = Some(location.clone());
                }
            }
        }
        if let (Some(plugin_name), Some(block)) = (plugin_name, block) {
            for function in &expansion.functions {
                self.pending_function_origins
                    .entry(function.name.clone())
                    .or_insert_with(|| FunctionOrigin {
                        plugin_name: plugin_name.to_string(),
                        block_name: block.name.clone(),
                        block_location: block.location.clone(),
                    });
            }
        }

        // Everything the plugin emitted — inline statements, the start
        // function, functions, classes, capabilities, externals and state —
        // must stay within the plugin's declared bridge functions.
        if let Some(plugin_name) = plugin_name {
            self.check_expansion_permissions(plugin_name, &expansion, user_source);
        }

        let mut inline = std::mem::take(&mut expansion.statements);
        if let Some(start_fn) = expansion.start_function.take() {
            match placement {
                StartPlacement::Inline => inline.extend(start_fn.body),
                StartPlacement::Program => match self.pending_start {
                    Some(ref mut existing) => existing.body.extend(start_fn.body),
                    None => self.pending_start = Some(start_fn),
                },
            }
        }
        let after_start = std::mem::take(&mut expansion.after_start);
        match placement {
            StartPlacement::Inline => inline.extend(after_start),
            StartPlacement::Program => self.pending_after_start.extend(after_start),
        }

        // Functions a plugin emitted for the browser build only (event
        // handler and hydration exports) are not part of a server build: the
        // browser functions they call then never reach the server module
        // (gap UI-12). A build that is neither (a plain type check) keeps them.
        let browser_target = crate::target_host_class_override().is_some_and(|h| h == "browser");
        if self.is_server_build && !self.is_client_build && !browser_target {
            expansion
                .functions
                .retain(|f| f.modifier != crate::ast::FunctionModifier::BrowserOnly);
        }
        self.pending_functions.extend(expansion.functions);
        self.pending_classes.extend(expansion.classes);
        self.pending_capabilities.extend(expansion.capabilities);
        self.pending_externals.extend(expansion.externals);
        // Required for the frame.ui hydration pattern, where each
        // `component:` block contributes one `instance_<tag>` declaration
        // that the `client_init` splice later dispatches through.
        merge_state_block(&mut self.pending_state, expansion.state);

        self.blocks_expanded += 1;
        self.statements_generated += inline.len();
        inline
    }

    /// For each function a plugin emitted for a block of the user's file,
    /// the location of that block's header.
    pub fn function_block_locations(&self) -> &HashMap<String, crate::ast::SourceLocation> {
        &self.function_block_locations
    }

    /// Collect the permission violations in `expansion`: calls to (or
    /// `external:` imports of) bridge functions that `plugin_name` does not
    /// declare in its `[bridge]` section.
    fn check_expansion_permissions(
        &mut self,
        plugin_name: &str,
        expansion: &super::PluginExpansion,
        user_source: Option<&str>,
    ) {
        let violations =
            validate_plugin_permissions(self.registry, plugin_name, expansion, user_source);
        if !violations.is_empty() {
            tracing::warn!(
                plugin = %plugin_name,
                violation_count = violations.len(),
                "Plugin permission violations detected in expanded code"
            );
            self.permission_errors.extend(violations);
        }
    }

    /// Expand framework blocks in functions
    fn expand_functions(&mut self, functions: Vec<Function>) -> Result<Vec<Function>, PluginError> {
        functions
            .into_iter()
            .map(|mut func| {
                func.body = self.expand_statements(func.body)?;
                Ok(func)
            })
            .collect()
    }

    /// Expand framework blocks (e.g. `html:`) inside the functions of every
    /// `screen Name:` block. Screen functions are ordinary functions scoped
    /// under the screen, so their bodies get the same expansion as any other.
    fn expand_screen_blocks(
        &mut self,
        screens: Vec<Statement>,
    ) -> Result<Vec<Statement>, PluginError> {
        screens
            .into_iter()
            .map(|screen| match screen {
                Statement::ScreenBlockStmt {
                    name,
                    state,
                    watch_blocks,
                    functions,
                    location,
                } => Ok(Statement::ScreenBlockStmt {
                    name,
                    state,
                    watch_blocks,
                    functions: self.expand_functions(functions)?,
                    location,
                }),
                other => Ok(other),
            })
            .collect()
    }

    /// Expand framework blocks in classes
    fn expand_classes(&mut self, classes: Vec<Class>) -> Result<Vec<Class>, PluginError> {
        classes
            .into_iter()
            .map(|class| self.expand_class(class))
            .collect()
    }

    /// Expand framework blocks in a single class
    fn expand_class(&mut self, mut class: Class) -> Result<Class, PluginError> {
        // Expand methods
        class.methods = self.expand_functions(class.methods)?;

        // Expand constructor body if present
        if let Some(constructor) = class.constructor.take() {
            let expanded_body = self.expand_statements(constructor.body)?;
            class.constructor = Some(crate::ast::Constructor {
                parameters: constructor.parameters,
                body: expanded_body,
                location: constructor.location,
            });
        }

        Ok(class)
    }

    /// Get the number of blocks expanded
    pub fn blocks_expanded(&self) -> usize {
        self.blocks_expanded
    }

    /// Get the number of statements generated
    pub fn statements_generated(&self) -> usize {
        self.statements_generated
    }

    /// Report the plugin permission violations collected during expansion
    /// (plugin-generated code calling a bridge function its manifest does not
    /// declare). Call after `expand_program` returns. Every violation is
    /// reported in one pass; the collected list is drained.
    pub fn check_permissions(&mut self) -> Result<(), CompilerError> {
        let violations = std::mem::take(&mut self.permission_errors);
        if violations.is_empty() {
            return Ok(());
        }
        let message = violations
            .iter()
            .map(|e| match e {
                CompilerError::PluginError { message, .. } => message.clone(),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join("\n");
        Err(CompilerError::PluginError {
            message,
            location: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ast::{Expression, Value};
    use crate::plugins::{FrameworkPlugin, PluginExpansion, PluginResult};

    struct EchoPlugin;

    impl FrameworkPlugin for EchoPlugin {
        fn name(&self) -> &'static str {
            "test.echo"
        }

        fn handles(&self) -> &'static [&'static str] {
            &["echo"]
        }

        fn expand(&self, block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
            // Generate a print statement with the block content
            Ok(vec![Statement::Print {
                expression: Expression::Literal(Value::String(block.content.clone())),
                newline: true,
                location: block.location.clone(),
            }])
        }
    }

    fn make_test_program(statements: Vec<Statement>) -> Program {
        Program {
            statements,
            functions: vec![],
            classes: vec![],
            imports: vec![],
            plugins: vec![],
            start_function: None,
            tests: vec![],
            state: None,
            watch_blocks: Vec::new(),
            screen_blocks: Vec::new(),
            externals: Vec::new(),
            capabilities: Vec::new(),
            source_block: None,
            location: None,
        }
    }

    #[test]
    fn test_expand_empty_program() {
        let registry = PluginRegistry::new();
        let program = make_test_program(vec![]);

        let mut expander = PluginExpander::new(&registry);
        let result = expander.expand_program(program);
        assert!(result.is_ok());
    }

    #[test]
    fn test_expand_framework_block() {
        let registry = PluginRegistry::builder().add(EchoPlugin).build().unwrap();

        let program = make_test_program(vec![Statement::FrameworkBlock {
            name: "echo".to_string(),
            content: "Hello, World!".to_string(),
            attributes: vec![],
            location: None,
            body_location: None,
        }]);

        let mut expander = PluginExpander::new(&registry);
        let result = expander.expand_program(program).unwrap();

        assert_eq!(result.statements.len(), 1);
        assert!(matches!(result.statements[0], Statement::Print { .. }));
    }

    /// A plugin that registers something at program start (as frame.data's
    /// `migrate` blocks register migrations): its statements go into the
    /// start function.
    struct RegisterAtStartPlugin;

    impl FrameworkPlugin for RegisterAtStartPlugin {
        fn name(&self) -> &'static str {
            "test.register"
        }

        fn handles(&self) -> &'static [&'static str] {
            &["register"]
        }

        fn expand(&self, _block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
            Ok(Vec::new())
        }

        fn expand_full(&self, block: &FrameworkBlock) -> PluginResult<PluginExpansion> {
            let print = |text: &str| Statement::Print {
                expression: Expression::Literal(Value::String(text.to_string())),
                newline: true,
                location: None,
            };
            Ok(PluginExpansion {
                start_function: Some(Function::new(
                    "start".to_string(),
                    Vec::new(),
                    crate::ast::Type::Void,
                    vec![print(&format!("register {}", block.content))],
                    None,
                )),
                ..PluginExpansion::default()
            })
        }
    }

    /// Issue #138: statements a plugin emits into the program start run
    /// before the user's `start:` body (migrations are registered before a
    /// query in `start:` runs), in block order.
    #[test]
    fn test_plugin_start_statements_run_before_user_start() {
        let registry = PluginRegistry::builder()
            .add(RegisterAtStartPlugin)
            .build()
            .unwrap();
        let block = |content: &str| Statement::FrameworkBlock {
            name: "register".to_string(),
            content: content.to_string(),
            attributes: vec![],
            location: None,
            body_location: None,
        };
        let mut program = make_test_program(vec![block("a"), block("b")]);
        program.start_function = Some(Function::new(
            "start".to_string(),
            Vec::new(),
            crate::ast::Type::Void,
            vec![Statement::Print {
                expression: Expression::Literal(Value::String("user".to_string())),
                newline: true,
                location: None,
            }],
            None,
        ));
        let mut expander = PluginExpander::new(&registry);
        let result = expander.expand_program(program).unwrap();
        let texts: Vec<String> = result
            .start_function
            .expect("start function")
            .body
            .iter()
            .filter_map(|statement| match statement {
                Statement::Print {
                    expression: Expression::Literal(Value::String(text)),
                    ..
                } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec!["register a", "register b", "user"]);
    }

    /// A plugin whose expansion re-emits its own block never converges.
    /// plugin-contract.md 5.5: at most 8 passes, then a diagnostic naming the
    /// plugin and the block (PLUGIN011).
    struct SelfEmittingPlugin;

    impl FrameworkPlugin for SelfEmittingPlugin {
        fn name(&self) -> &'static str {
            "test.greet"
        }

        fn handles(&self) -> &'static [&'static str] {
            &["greet"]
        }

        fn expand(&self, block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
            Ok(vec![Statement::FrameworkBlock {
                name: block.name.clone(),
                content: block.content.clone(),
                attributes: vec![],
                location: block.location.clone(),
                body_location: None,
            }])
        }
    }

    fn greet_block() -> Statement {
        Statement::FrameworkBlock {
            name: "greet".to_string(),
            content: "hello".to_string(),
            attributes: vec![],
            location: None,
            body_location: None,
        }
    }

    #[test]
    fn test_self_emitting_block_is_rejected_after_max_passes() {
        let registry = PluginRegistry::builder()
            .add(SelfEmittingPlugin)
            .build()
            .unwrap();

        let mut expander = PluginExpander::new(&registry);
        let err = expander
            .expand_program(make_test_program(vec![greet_block()]))
            .unwrap_err();
        match err {
            PluginError::ExpansionCycle {
                ref plugin_name,
                ref block_name,
                passes,
                ..
            } => {
                assert_eq!(plugin_name, "test.greet");
                assert_eq!(block_name, "greet");
                assert_eq!(passes, MAX_EXPANSION_PASSES);
            }
            other => panic!("expected ExpansionCycle, got {other:?}"),
        }
        assert!(err.to_string().contains("PLUGIN011"));
    }

    #[test]
    fn test_self_emitting_block_nested_in_start_is_rejected() {
        let registry = PluginRegistry::builder()
            .add(SelfEmittingPlugin)
            .build()
            .unwrap();
        let mut program = make_test_program(vec![]);
        program.start_function = Some(Function::new(
            "start".to_string(),
            vec![],
            crate::ast::Type::Void,
            vec![greet_block()],
            None,
        ));
        let mut expander = PluginExpander::new(&registry);
        assert!(matches!(
            expander.expand_program(program),
            Err(PluginError::ExpansionCycle { .. })
        ));
    }

    #[test]
    fn test_unknown_block_is_hard_error() {
        // COMPILER-IMPLICIT-PLUGIN-ACTIVATION (dashboard fp 73cfeba24d14).
        // A FrameworkBlock whose owning plugin isn't registered used to pass
        // through the expander with a comment claiming "will fail later in
        // semantic analysis" — but no downstream stage handled it, so it
        // vanished silently. Now the expander itself fails fast with
        // UnknownBlockType, forcing the author to either add the plugin to
        // `plugins:` or remove the block.
        let registry = PluginRegistry::new();

        let program = make_test_program(vec![Statement::FrameworkBlock {
            name: "unknown".to_string(),
            content: "content".to_string(),
            attributes: vec![],
            location: None,
            body_location: None,
        }]);

        let mut expander = PluginExpander::new(&registry);
        let result = expander.expand_program(program);
        assert!(matches!(
            result,
            Err(PluginError::UnknownBlockType { ref block_name, .. }) if block_name == "unknown"
        ));
    }

    // ========================================================================
    // Plugin Contracts v2 — lifecycle slot dispatch (§2)
    // foundation/spec/framework/contracts/lifecycle.md
    // ========================================================================

    /// Mock plugin that injects a deterministic Print statement for the
    /// `program_init` and `server_init` lifecycle slots. Lets us verify the
    /// expander wires the slot output into the program's start function.
    ///
    /// `handles` returns a non-empty block list because the registry's plugin
    /// dispatch table is keyed by block name. Production plugins (frame.server,
    /// frame.ui, etc.) always declare at least one block, so this matches the
    /// real-world topology.
    struct LifecycleMockPlugin {
        marker: &'static str,
        slots: Vec<&'static str>,
    }

    impl FrameworkPlugin for LifecycleMockPlugin {
        fn name(&self) -> &'static str {
            "test.lifecycle"
        }

        fn handles(&self) -> &'static [&'static str] {
            // Synthetic block; never expanded in these tests.
            &["__lifecycle_mock_block"]
        }

        fn expand(&self, _block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
            Ok(Vec::new())
        }

        fn invoke_lifecycle_slot(
            &self,
            slot_name: &str,
            _context: &crate::plugins::BuildContext,
        ) -> PluginResult<PluginExpansion> {
            if !self.slots.contains(&slot_name) {
                return Ok(PluginExpansion::default());
            }
            Ok(PluginExpansion {
                statements: vec![Statement::Print {
                    expression: Expression::Literal(Value::String(format!(
                        "{}:{}",
                        self.marker, slot_name
                    ))),
                    newline: true,
                    location: None,
                }],
                ..PluginExpansion::default()
            })
        }
    }

    fn lifecycle_manifest(
        plugin_name: &str,
        slots: &[(&str, &str)],
    ) -> crate::plugins::PluginManifest {
        use crate::plugins::plugin_abi::{
            PluginCompatibility, PluginExports, PluginHandles, PluginInfo, PluginLanguage,
            PluginLifecycle, PluginManifest,
        };
        let mut lifecycle = PluginLifecycle::default();
        for (slot, export) in slots {
            match *slot {
                "module_helpers" => lifecycle.module_helpers = Some((*export).to_string()),
                "program_init" => lifecycle.program_init = Some((*export).to_string()),
                "client_init" => lifecycle.client_init = Some((*export).to_string()),
                "server_init" => lifecycle.server_init = Some((*export).to_string()),
                _ => {}
            }
        }
        PluginManifest {
            plugin: PluginInfo {
                name: plugin_name.to_string(),
                version: "1.0.0".to_string(),
                description: String::new(),
                author: String::new(),
            },
            compatibility: PluginCompatibility::default(),
            handles: PluginHandles {
                blocks: Vec::new(),
                expressions: Vec::new(),
            },
            exports: PluginExports::default(),
            bridge: Default::default(),
            language: PluginLanguage::default(),
            ai: Default::default(),
            paths: Default::default(),
            enforcement: Default::default(),
            memory: Default::default(),
            build: Default::default(),
            lifecycle,
            artifacts: Vec::new(),
            aliases: Default::default(),
            blocks: Default::default(),
        }
    }

    #[test]
    fn test_lifecycle_program_init_is_spliced_into_start() {
        let registry = PluginRegistry::builder()
            .add(LifecycleMockPlugin {
                marker: "P",
                slots: vec!["program_init"],
            })
            .add_manifest(
                "test.lifecycle".to_string(),
                lifecycle_manifest("test.lifecycle", &[("program_init", "emit_program_init")]),
            )
            .build()
            .expect("registry build should succeed");

        let mut expander = PluginExpander::new(&registry);
        let result = expander
            .expand_program(make_test_program(Vec::new()))
            .expect("expand_program should succeed");

        let start = result
            .start_function
            .expect("program_init must synthesize a start function when none exists");
        assert_eq!(
            start.body.len(),
            1,
            "program_init slot output should appear once in start body"
        );
        match &start.body[0] {
            Statement::Print { expression, .. } => match expression {
                Expression::Literal(Value::String(s)) => {
                    assert_eq!(s, "P:program_init");
                }
                _ => panic!("expected string literal print"),
            },
            other => panic!("expected Print statement, got {:?}", other),
        }
    }

    #[test]
    fn test_lifecycle_server_init_only_runs_on_server_target() {
        // Plugin declares both program_init and server_init.
        let registry = PluginRegistry::builder()
            .add(LifecycleMockPlugin {
                marker: "X",
                slots: vec!["program_init", "server_init"],
            })
            .add_manifest(
                "test.lifecycle".to_string(),
                lifecycle_manifest(
                    "test.lifecycle",
                    &[
                        ("program_init", "emit_program_init"),
                        ("server_init", "emit_server_init"),
                    ],
                ),
            )
            .build()
            .expect("registry build should succeed");

        // Server build receives both program_init and server_init.
        let mut expander = PluginExpander::new(&registry);
        let server_result = expander
            .expand_program(make_test_program(Vec::new()))
            .expect("server expand should succeed");
        let server_start = server_result
            .start_function
            .expect("server build should have a start function");
        assert_eq!(server_start.body.len(), 2);

        // Client build skips server_init.
        let registry2 = PluginRegistry::builder()
            .add(LifecycleMockPlugin {
                marker: "X",
                slots: vec!["program_init", "server_init"],
            })
            .add_manifest(
                "test.lifecycle".to_string(),
                lifecycle_manifest(
                    "test.lifecycle",
                    &[
                        ("program_init", "emit_program_init"),
                        ("server_init", "emit_server_init"),
                    ],
                ),
            )
            .build()
            .unwrap();
        let mut client_expander = PluginExpander::new(&registry2).with_build_target(false, true);
        let client_result = client_expander
            .expand_program(make_test_program(Vec::new()))
            .expect("client expand should succeed");
        let client_start = client_result
            .start_function
            .expect("client build should have a start function");
        assert_eq!(
            client_start.body.len(),
            1,
            "client build should receive only program_init, not server_init"
        );
        match &client_start.body[0] {
            Statement::Print { expression, .. } => match expression {
                Expression::Literal(Value::String(s)) => assert_eq!(s, "X:program_init"),
                _ => panic!("expected string literal"),
            },
            other => panic!("expected Print, got {:?}", other),
        }
    }

    #[test]
    fn test_lifecycle_slots_run_before_user_start() {
        let registry = PluginRegistry::builder()
            .add(LifecycleMockPlugin {
                marker: "L",
                slots: vec!["program_init"],
            })
            .add_manifest(
                "test.lifecycle".to_string(),
                lifecycle_manifest("test.lifecycle", &[("program_init", "emit_program_init")]),
            )
            .build()
            .unwrap();

        let mut user_program = make_test_program(Vec::new());
        user_program.start_function = Some(Function {
            name: "start".to_string(),
            type_parameters: Vec::new(),
            type_constraints: Vec::new(),
            parameters: Vec::new(),
            return_type: crate::ast::Type::Void,
            body: vec![Statement::Print {
                expression: Expression::Literal(Value::String("user".to_string())),
                newline: true,
                location: None,
            }],
            description: None,
            visibility: crate::ast::Visibility::Public,
            modifier: crate::ast::FunctionModifier::None,
            location: None,
        });

        let mut expander = PluginExpander::new(&registry);
        let result = expander.expand_program(user_program).unwrap();
        let start = result.start_function.unwrap();
        assert_eq!(
            start.body.len(),
            2,
            "plugin lifecycle output should be prepended, not replace, user start body"
        );
        // First the plugin's L:program_init, then the user's "user".
        match (&start.body[0], &start.body[1]) {
            (
                Statement::Print {
                    expression: Expression::Literal(Value::String(s0)),
                    ..
                },
                Statement::Print {
                    expression: Expression::Literal(Value::String(s1)),
                    ..
                },
            ) => {
                assert_eq!(s0, "L:program_init");
                assert_eq!(s1, "user");
            }
            other => panic!("expected two prints, got {:?}", other),
        }
    }

    #[test]
    fn test_lifecycle_client_init_dispatched_only_on_client_build() {
        // Plugin declares both program_init and client_init.
        let server_registry = PluginRegistry::builder()
            .add(LifecycleMockPlugin {
                marker: "Y",
                slots: vec!["program_init", "client_init"],
            })
            .add_manifest(
                "test.lifecycle".to_string(),
                lifecycle_manifest(
                    "test.lifecycle",
                    &[
                        ("program_init", "emit_program_init"),
                        ("client_init", "emit_client_init"),
                    ],
                ),
            )
            .build()
            .unwrap();

        // Server build: program_init runs, client_init does not.
        let mut server_expander = PluginExpander::new(&server_registry);
        let server_result = server_expander
            .expand_program(make_test_program(Vec::new()))
            .unwrap();
        let server_body = server_result.start_function.unwrap().body;
        assert_eq!(server_body.len(), 1);
        match &server_body[0] {
            Statement::Print { expression, .. } => match expression {
                Expression::Literal(Value::String(s)) => assert_eq!(s, "Y:program_init"),
                _ => panic!("expected string literal"),
            },
            other => panic!("expected Print, got {:?}", other),
        }

        // Client build: program_init AND client_init both run.
        let client_registry = PluginRegistry::builder()
            .add(LifecycleMockPlugin {
                marker: "Y",
                slots: vec!["program_init", "client_init"],
            })
            .add_manifest(
                "test.lifecycle".to_string(),
                lifecycle_manifest(
                    "test.lifecycle",
                    &[
                        ("program_init", "emit_program_init"),
                        ("client_init", "emit_client_init"),
                    ],
                ),
            )
            .build()
            .unwrap();
        let mut client_expander =
            PluginExpander::new(&client_registry).with_build_target(false, true);
        let client_result = client_expander
            .expand_program(make_test_program(Vec::new()))
            .unwrap();
        let client_body = client_result.start_function.unwrap().body;
        assert_eq!(
            client_body.len(),
            2,
            "client build should receive program_init AND client_init"
        );
        // Order matches dispatch order: program_init first, then client_init.
        let extract_marker = |stmt: &Statement| -> String {
            match stmt {
                Statement::Print {
                    expression: Expression::Literal(Value::String(s)),
                    ..
                } => s.clone(),
                _ => String::new(),
            }
        };
        assert_eq!(extract_marker(&client_body[0]), "Y:program_init");
        assert_eq!(extract_marker(&client_body[1]), "Y:client_init");
    }

    #[test]
    fn test_lifecycle_plugins_without_slot_contribute_nothing() {
        let registry = PluginRegistry::builder()
            .add(LifecycleMockPlugin {
                marker: "L",
                slots: vec!["client_init"], // declared but not invoked in server build
            })
            .add_manifest(
                "test.lifecycle".to_string(),
                lifecycle_manifest("test.lifecycle", &[("client_init", "emit_client_init")]),
            )
            .build()
            .unwrap();

        let mut expander = PluginExpander::new(&registry);
        let result = expander
            .expand_program(make_test_program(Vec::new()))
            .unwrap();
        // Server build: client_init isn't dispatched yet (§1 follow-up), and
        // program_init wasn't declared. No start_function should appear.
        assert!(result.start_function.is_none());
    }

    // -----------------------------------------------------------------------
    // PluginExpansion.state propagation (HYDRATE_AUTO Gap 1 closure)
    // -----------------------------------------------------------------------
    //
    // frame.ui v2.12.3's `expand_component` emits a top-level `state:` block
    // declaring an instance global (`MyToolbar instance_my_toolbar =
    // MyToolbar()`) that the `client_init` splice later references. Before
    // PR A landed, the parser would parse the state block but
    // `PluginExpansion` had no state field, so it was silently dropped on
    // the way to `program.state`. The splice then failed with
    // `Undefined variable 'instance_my_toolbar'`. These tests cover the
    // propagation + merge path that closes that gap.

    use crate::ast::{StateBlock, StateDeclaration, StateScope, Type};

    /// Mock plugin that emits a state: block on `expand_full`. Mirrors what
    /// frame.ui v2.12.3's `expand_component` returns: a single instance
    /// declaration with a deterministic identifier so tests can grep for it.
    /// `handles()` always returns `["state_emitter"]`; tests that need two
    /// distinct plugins register two instances and rely on the registry
    /// rejecting the duplicate (so they call `merge_state_block` directly
    /// instead — see `multiple_plugin_state_blocks_accumulate`).
    struct StateEmittingPlugin {
        var_name: &'static str,
    }

    impl FrameworkPlugin for StateEmittingPlugin {
        fn name(&self) -> &'static str {
            "test.state"
        }

        fn handles(&self) -> &'static [&'static str] {
            &["state_emitter"]
        }

        fn expand(&self, _block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
            Ok(Vec::new())
        }

        fn expand_full(&self, _block: &FrameworkBlock) -> PluginResult<PluginExpansion> {
            // Single declaration: `<block> <var_name> = "ok"`.  Using String
            // instead of a class type avoids hauling in a Class fixture; the
            // merge plumbing is type-agnostic.
            let decl = StateDeclaration {
                name: self.var_name.to_string(),
                type_: Type::String,
                initializer: Expression::Literal(Value::String("ok".to_string())),
                is_private: false,
                location: None,
            };
            Ok(PluginExpansion {
                state: Some(StateBlock {
                    declarations: vec![decl],
                    computed: Vec::new(),
                    rules: None,
                    scope: StateScope::App,
                    location: None,
                }),
                ..PluginExpansion::default()
            })
        }
    }

    fn user_state_with(decl_name: &str) -> StateBlock {
        StateBlock {
            declarations: vec![StateDeclaration {
                name: decl_name.to_string(),
                type_: Type::String,
                initializer: Expression::Literal(Value::String("user".to_string())),
                is_private: false,
                location: None,
            }],
            computed: Vec::new(),
            rules: None,
            scope: StateScope::App,
            location: None,
        }
    }

    /// Single plugin block contributing a state: declaration: the merged
    /// program.state must contain the plugin's declaration. The baseline
    /// regression — silently-dropped state — would leave program.state None.
    #[test]
    fn plugin_state_block_reaches_program_state() {
        let registry = PluginRegistry::builder()
            .add(StateEmittingPlugin {
                var_name: "instance_my_toolbar",
            })
            .build()
            .unwrap();

        let program = make_test_program(vec![Statement::FrameworkBlock {
            name: "state_emitter".to_string(),
            content: String::new(),
            attributes: Vec::new(),
            location: None,
            body_location: None,
        }]);

        let mut expander = PluginExpander::new(&registry);
        let result = expander.expand_program(program).unwrap();

        let state = result
            .state
            .expect("plugin-emitted state: block must reach program.state");
        assert_eq!(state.declarations.len(), 1);
        assert_eq!(state.declarations[0].name, "instance_my_toolbar");
    }

    /// User and plugin both contribute state. Plugin declarations land first
    /// (so user start: code can reference plugin-emitted globals), user
    /// declarations follow. Order matters because semantic analysis runs
    /// initializers left-to-right.
    #[test]
    fn plugin_state_merges_with_user_state_plugin_first() {
        let registry = PluginRegistry::builder()
            .add(StateEmittingPlugin {
                var_name: "plugin_var",
            })
            .build()
            .unwrap();

        let mut program = make_test_program(vec![Statement::FrameworkBlock {
            name: "state_emitter".to_string(),
            content: String::new(),
            attributes: Vec::new(),
            location: None,
            body_location: None,
        }]);
        program.state = Some(user_state_with("user_var"));

        let mut expander = PluginExpander::new(&registry);
        let result = expander.expand_program(program).unwrap();

        let state = result.state.expect("merged state must survive");
        let names: Vec<&str> = state.declarations.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["plugin_var", "user_var"],
            "plugin-contributed declarations must appear before user declarations"
        );
    }

    /// Multiple plugin blocks each contributing one state: declaration must
    /// all land in program.state. The frame.ui hydration flow emits one
    /// `instance_<tag>` per component block in the source file; if only the
    /// first block's state survived, multi-component pages would silently
    /// lose all but the first instance global.
    ///
    /// `StateEmittingPlugin::handles()` returns a single static block name,
    /// so registering two instances with different `var_name`s would collide
    /// at the registry. The accumulation semantics themselves are what this
    /// asserts, so we drive `merge_state_block` directly — that's the same
    /// function `expand_statements_full` calls per block.
    #[test]
    fn multiple_plugin_state_blocks_accumulate() {
        let plugin_block_a = StateBlock {
            declarations: vec![StateDeclaration {
                name: "first_var".to_string(),
                type_: Type::String,
                initializer: Expression::Literal(Value::String("a".to_string())),
                is_private: false,
                location: None,
            }],
            computed: Vec::new(),
            rules: None,
            scope: StateScope::App,
            location: None,
        };
        let plugin_block_b = StateBlock {
            declarations: vec![StateDeclaration {
                name: "second_var".to_string(),
                type_: Type::String,
                initializer: Expression::Literal(Value::String("b".to_string())),
                is_private: false,
                location: None,
            }],
            computed: Vec::new(),
            rules: None,
            scope: StateScope::App,
            location: None,
        };

        let mut accumulator: Option<StateBlock> = None;
        merge_state_block(&mut accumulator, Some(plugin_block_a));
        merge_state_block(&mut accumulator, Some(plugin_block_b));

        let merged = accumulator.expect("merge of two state blocks must produce a result");
        let names: Vec<&str> = merged
            .declarations
            .iter()
            .map(|d| d.name.as_str())
            .collect();
        assert_eq!(names, vec!["first_var", "second_var"]);
    }

    /// merge_state_block with no incoming leaves target untouched.
    #[test]
    fn merge_state_block_no_op_for_none_incoming() {
        let original = user_state_with("keep_me");
        let mut target = Some(original.clone());
        merge_state_block(&mut target, None);
        assert_eq!(target.as_ref().unwrap().declarations[0].name, "keep_me");
    }

    /// merge_state_block with target None and incoming Some sets target.
    #[test]
    fn merge_state_block_adopts_incoming_when_target_empty() {
        let incoming = user_state_with("from_incoming");
        let mut target: Option<StateBlock> = None;
        merge_state_block(&mut target, Some(incoming));
        assert!(target.is_some());
        assert_eq!(target.unwrap().declarations[0].name, "from_incoming");
    }

    // ─────────────────────────────────────────────────────────────────────
    // Amendment 13 §3.18 — capability merge / dedup
    // ─────────────────────────────────────────────────────────────────────

    fn make_capability(name: &str, methods: &[(&str, Type)]) -> crate::ast::Capability {
        let mut cap = crate::ast::Capability::new(name.to_string(), None);
        for (mname, ret) in methods {
            cap.methods.push(crate::ast::CapabilityMethod {
                name: (*mname).to_string(),
                parameters: Vec::new(),
                return_type: ret.clone(),
                default_body: None,
                location: None,
            });
        }
        cap
    }

    fn empty_program() -> Program {
        Program::new(None)
    }

    #[test]
    fn merge_capability_first_time_pushes() {
        let mut program = empty_program();
        let cap = make_capability(
            "Persist",
            &[("save", Type::Boolean), ("delete", Type::Boolean)],
        );
        merge_capability(&mut program, cap).unwrap();
        assert_eq!(program.capabilities.len(), 1);
        assert_eq!(program.capabilities[0].name, "Persist");
    }

    #[test]
    fn merge_capability_identical_dedups_silently() {
        let mut program = empty_program();
        let cap1 = make_capability("Persist", &[("save", Type::Boolean)]);
        let cap2 = make_capability("Persist", &[("save", Type::Boolean)]);
        merge_capability(&mut program, cap1).unwrap();
        merge_capability(&mut program, cap2).unwrap();
        assert_eq!(program.capabilities.len(), 1);
    }

    #[test]
    fn merge_capability_signature_conflict_returns_err() {
        let mut program = empty_program();
        let cap1 = make_capability("Persist", &[("save", Type::Boolean)]);
        let cap2 = make_capability("Persist", &[("save", Type::Integer)]);
        merge_capability(&mut program, cap1).unwrap();
        let err = merge_capability(&mut program, cap2).unwrap_err();
        assert_eq!(err, "Persist");
    }

    #[test]
    fn merge_capability_different_method_sets_conflict() {
        let mut program = empty_program();
        let cap1 = make_capability("Persist", &[("save", Type::Boolean)]);
        let cap2 = make_capability(
            "Persist",
            &[("save", Type::Boolean), ("delete", Type::Boolean)],
        );
        merge_capability(&mut program, cap1).unwrap();
        assert!(merge_capability(&mut program, cap2).is_err());
    }

    // ── Nested framework blocks keep their whole expansion ────────────────
    //
    // A framework block nested inside a function body (or branch, loop,
    // test, class member) used to be dispatched through `registry.expand`,
    // which for typed-emission plugins kept only the inline statements and
    // silently dropped the helper functions, classes, capabilities, state
    // and start body the plugin emitted — and skipped the bridge permission
    // check. Every dispatch path now folds through `absorb_expansion`.

    /// Emits one inline statement, a start-function body statement and a
    /// helper function, the shape a typed-emission plugin produces for a
    /// block that needs a module-level helper.
    struct HelperEmittingPlugin;

    impl FrameworkPlugin for HelperEmittingPlugin {
        fn name(&self) -> &'static str {
            "test.helper"
        }

        fn handles(&self) -> &'static [&'static str] {
            &["with_helper"]
        }

        fn expand(&self, _block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
            Ok(Vec::new())
        }

        fn expand_full(&self, _block: &FrameworkBlock) -> PluginResult<PluginExpansion> {
            let call = |name: &str| Statement::Expression {
                expr: Expression::Call(name.to_string(), Vec::new()),
                location: None,
            };
            Ok(PluginExpansion {
                statements: vec![call("__helper_inline")],
                start_function: Some(Function::new(
                    "start".to_string(),
                    Vec::new(),
                    Type::Void,
                    vec![call("__helper_start")],
                    None,
                )),
                functions: vec![Function::new(
                    "__helper_inline".to_string(),
                    Vec::new(),
                    Type::Void,
                    Vec::new(),
                    None,
                )],
                ..PluginExpansion::default()
            })
        }
    }

    fn nested_block(name: &str) -> Statement {
        Statement::FrameworkBlock {
            name: name.to_string(),
            content: String::new(),
            attributes: vec![],
            location: None,
            body_location: None,
        }
    }

    #[test]
    fn nested_block_in_function_keeps_helper_functions_and_start_body() {
        let registry = PluginRegistry::builder()
            .add(HelperEmittingPlugin)
            .build()
            .unwrap();

        let mut program = make_test_program(vec![]);
        program.functions.push(Function::new(
            "handler".to_string(),
            Vec::new(),
            Type::Void,
            vec![Statement::If {
                condition: Expression::Literal(Value::Boolean(true)),
                then_branch: vec![nested_block("with_helper")],
                else_branch: None,
                location: None,
            }],
            None,
        ));

        let mut expander = PluginExpander::new(&registry);
        let result = expander.expand_program(program).unwrap();

        assert!(
            result.functions.iter().any(|f| f.name == "__helper_inline"),
            "helper function emitted by a nested block must reach the program; got {:?}",
            result.functions.iter().map(|f| &f.name).collect::<Vec<_>>()
        );

        let handler = result
            .functions
            .iter()
            .find(|f| f.name == "handler")
            .unwrap();
        let Statement::If { then_branch, .. } = &handler.body[0] else {
            panic!("handler body must still start with the if statement");
        };
        let called: Vec<&str> = then_branch
            .iter()
            .filter_map(|s| match s {
                Statement::Expression {
                    expr: Expression::Call(name, _),
                    ..
                } => Some(name.as_str()),
                _ => None,
            })
            .collect();
        // The inline statements and the start body both land at the splice
        // point; neither is moved into the program's start function.
        assert_eq!(called, vec!["__helper_inline", "__helper_start"]);
        assert!(result.start_function.is_none());
    }

    #[test]
    fn top_level_block_start_body_merges_into_program_start() {
        let registry = PluginRegistry::builder()
            .add(HelperEmittingPlugin)
            .build()
            .unwrap();

        let program = make_test_program(vec![nested_block("with_helper")]);
        let mut expander = PluginExpander::new(&registry);
        let result = expander.expand_program(program).unwrap();

        assert!(result.functions.iter().any(|f| f.name == "__helper_inline"));
        let start = result.start_function.expect("plugin start body merged");
        assert!(matches!(
            &start.body[0],
            Statement::Expression { expr: Expression::Call(name, _), .. } if name == "__helper_start"
        ));
    }

    /// An expansion emitted for the entry module as a whole (typed
    /// `process_html` output) is merged like a top-level block: helper
    /// functions and the start body reach the program, and framework blocks
    /// among its statements are expanded.
    #[test]
    fn entry_expansion_is_merged_and_expanded() {
        let registry = PluginRegistry::builder().add(EchoPlugin).build().unwrap();

        let call = |name: &str| Statement::Expression {
            expr: Expression::Call(name.to_string(), Vec::new()),
            location: None,
        };
        let expansion = PluginExpansion {
            statements: vec![Statement::FrameworkBlock {
                name: "echo".to_string(),
                content: "page".to_string(),
                attributes: vec![],
                location: None,
                body_location: None,
            }],
            start_function: Some(Function::new(
                "start".to_string(),
                Vec::new(),
                Type::Void,
                vec![call("__page_start")],
                None,
            )),
            functions: vec![Function::new(
                "__page_start".to_string(),
                Vec::new(),
                Type::Void,
                Vec::new(),
                None,
            )],
            ..PluginExpansion::default()
        };

        let mut program = make_test_program(vec![call("__user_stmt")]);
        let mut expander = PluginExpander::new(&registry);
        expander.absorb_entry_expansion(&mut program, "test.page", expansion);
        let result = expander.expand_program(program).unwrap();

        assert!(matches!(result.statements[0], Statement::Print { .. }));
        assert!(matches!(
            &result.statements[1],
            Statement::Expression { expr: Expression::Call(name, _), .. } if name == "__user_stmt"
        ));
        assert!(result.functions.iter().any(|f| f.name == "__page_start"));
        let start = result.start_function.expect("entry start body merged");
        assert!(matches!(
            &start.body[0],
            Statement::Expression { expr: Expression::Call(name, _), .. } if name == "__page_start"
        ));
    }

    /// Emits a class whose method holds a framework block, as frame.ui does
    /// for a component method containing `html var="x":`.
    struct ClassEmittingPlugin;

    impl FrameworkPlugin for ClassEmittingPlugin {
        fn name(&self) -> &'static str {
            "test.classes"
        }

        fn handles(&self) -> &'static [&'static str] {
            &["with_class"]
        }

        fn expand(&self, _block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
            Ok(Vec::new())
        }

        fn expand_full(&self, _block: &FrameworkBlock) -> PluginResult<PluginExpansion> {
            let mut class = crate::ast::Class::new("Widget".to_string(), None);
            class.methods.push(Function::new(
                "show".to_string(),
                Vec::new(),
                Type::Void,
                vec![Statement::FrameworkBlock {
                    name: "echo".to_string(),
                    content: "in method".to_string(),
                    attributes: vec![],
                    location: None,
                    body_location: None,
                }],
                None,
            ));
            Ok(PluginExpansion {
                classes: vec![class],
                ..PluginExpansion::default()
            })
        }
    }

    #[test]
    fn framework_block_in_plugin_emitted_class_method_is_expanded() {
        let registry = PluginRegistry::builder()
            .add(EchoPlugin)
            .add(ClassEmittingPlugin)
            .build()
            .unwrap();

        let program = make_test_program(vec![nested_block("with_class")]);
        let mut expander = PluginExpander::new(&registry);
        let result = expander.expand_program(program).unwrap();

        let widget = result
            .classes
            .iter()
            .find(|c| c.name == "Widget")
            .expect("plugin-emitted class merged");
        assert!(
            matches!(&widget.methods[0].body[0], Statement::Print { .. }),
            "the block inside the emitted method must be expanded; got {:?}",
            widget.methods[0].body
        );
    }

    /// Calls a bridge-looking function its (absent) manifest never declares.
    struct UndeclaredBridgePlugin;

    impl FrameworkPlugin for UndeclaredBridgePlugin {
        fn name(&self) -> &'static str {
            "test.undeclared"
        }

        fn handles(&self) -> &'static [&'static str] {
            &["undeclared_bridge"]
        }

        fn expand(&self, _block: &FrameworkBlock) -> PluginResult<Vec<Statement>> {
            Ok(vec![Statement::Expression {
                expr: Expression::Call("_db_query".to_string(), Vec::new()),
                location: None,
            }])
        }
    }

    #[test]
    fn permission_violation_in_nested_block_is_reported() {
        let registry = PluginRegistry::builder()
            .add(UndeclaredBridgePlugin)
            .build()
            .unwrap();

        let mut program = make_test_program(vec![]);
        program.functions.push(Function::new(
            "handler".to_string(),
            Vec::new(),
            Type::Void,
            vec![nested_block("undeclared_bridge")],
            None,
        ));

        let mut expander = PluginExpander::new(&registry);
        expander.expand_program(program).unwrap();
        let err = expander
            .check_permissions()
            .expect_err("undeclared bridge call must be reported");
        assert!(
            err.to_string().contains("_db_query"),
            "violation must name the bridge: {}",
            err
        );
        // Drained: a second check reports nothing new.
        assert!(expander.check_permissions().is_ok());
    }

    #[test]
    fn no_permission_violations_is_ok() {
        let registry = PluginRegistry::builder()
            .add(HelperEmittingPlugin)
            .build()
            .unwrap();
        let program = make_test_program(vec![nested_block("with_helper")]);
        let mut expander = PluginExpander::new(&registry);
        expander.expand_program(program).unwrap();
        assert!(expander.check_permissions().is_ok());
    }

    fn app_location(line: usize) -> Option<crate::ast::SourceLocation> {
        Some(crate::ast::SourceLocation {
            file: "app.cln".to_string(),
            line,
            column: 1,
            byte_start: None,
            byte_end: None,
        })
    }

    /// A user function with the name of a function a block's plugin emits
    /// (a frame.ui `events:` handler export): only one of them would get
    /// the export, so it is SEM003 naming both origins.
    #[test]
    fn user_function_sharing_a_plugin_emitted_function_name_is_rejected() {
        let registry = PluginRegistry::builder()
            .add(HelperEmittingPlugin)
            .build()
            .unwrap();
        let mut program = make_test_program(vec![Statement::FrameworkBlock {
            name: "with_helper".to_string(),
            content: String::new(),
            attributes: vec![],
            location: app_location(3),
            body_location: None,
        }]);
        program.functions.push(Function::new(
            "__helper_inline".to_string(),
            Vec::new(),
            Type::Void,
            Vec::new(),
            app_location(12),
        ));

        let err = PluginExpander::new(&registry)
            .expand_program(program)
            .expect_err("a user function must not share a plugin-emitted function's name");
        let message = err.to_string();
        assert!(
            matches!(err, PluginError::DuplicateFunction { .. }),
            "{}",
            message
        );
        assert!(message.contains("app.cln:12"), "{}", message);
        assert!(message.contains("test.helper"), "{}", message);
        assert!(message.contains("'with_helper:'"), "{}", message);
        assert!(message.contains("app.cln:3"), "{}", message);
    }

    /// A plugin-emitted function next to user functions with other names
    /// merges as before.
    #[test]
    fn plugin_emitted_function_with_a_new_name_merges() {
        let registry = PluginRegistry::builder()
            .add(HelperEmittingPlugin)
            .build()
            .unwrap();
        let mut program = make_test_program(vec![nested_block("with_helper")]);
        program.functions.push(Function::new(
            "mine".to_string(),
            Vec::new(),
            Type::Void,
            Vec::new(),
            app_location(12),
        ));
        let result = PluginExpander::new(&registry)
            .expand_program(program)
            .unwrap();
        assert!(result.functions.iter().any(|f| f.name == "__helper_inline"));
        assert!(result.functions.iter().any(|f| f.name == "mine"));
    }
}
