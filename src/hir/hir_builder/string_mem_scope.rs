//! Memory scopes around a rewritten loop body: which body-local values may
//! be freed at the end of an iteration and which escape.

use super::*;

impl HirBuilder {
    /// Post-pass that extends the `emit_append_maybe_wrapped` scope wrap
    /// backwards to subsume a body-local declaration whose RHS is an
    /// allocating expression (Constructor or MethodCall on a non-string
    /// receiver), when that local is used only inside the immediately
    /// following wrap's tmp-decl initializer.
    ///
    /// After `rewrite_self_append_in_block` runs, a body-local shape
    ///
    /// ```text
    /// Payload p = Payload()
    /// acc = acc + p.tag()
    /// ```
    ///
    /// has been lowered to
    ///
    /// ```text
    /// Payload p = Payload()                          (D)
    /// integer __sb_N_ppmark_K = scope_push()         (M)
    /// string  __sb_N_ptmp_K   = p.tag()              (T)
    /// __sb_N_ptmp_K = scope_pop_keeping(M, T)        (POP)
    /// __sb_N = string_builder_append(__sb_N, T)      (APP)
    /// ```
    ///
    /// `p` was allocated by `Payload()` BEFORE the scope_push in (M), so
    /// its class shell (plus any fields the constructor allocated) sits
    /// under the mark and is NOT reclaimed by (POP). Across N iters this
    /// leaks O(N × instance_size) on the main heap and trips the 128 MB
    /// WASM cap on high-iter accumulator loops (see
    /// codegen-body-local-alloc-leak-in-accum-loop, fingerprint
    /// 69a07166cc59 — refinement of #8c113611781e after commit a4a6ecd2).
    ///
    /// This pass detects the (D)(M)(T)(POP)(APP) shape and reorders it to
    ///
    /// ```text
    /// integer __sb_N_ppmark_K = scope_push()         (M)
    /// Payload p = Payload()                          (D)   -- now above the mark
    /// string  __sb_N_ptmp_K   = p.tag()              (T)
    /// __sb_N_ptmp_K = scope_pop_keeping(M, T)        (POP) -- reclaims p + T's intermediates
    /// __sb_N = string_builder_append(__sb_N, T)      (APP)
    /// ```
    ///
    /// Since `p` was declared inside the loop body and its only reader is
    /// the tmp-decl initializer (T), reclaiming its memory at (POP) is
    /// safe — nothing else holds a live pointer once T's returned Clean
    /// string is copied below the mark.
    ///
    /// Safety conditions (all must hold; otherwise leave the shape
    /// untouched):
    ///   * (D)'s declared type is NOT `HirType::String`. Strings are
    ///     already routed through the transient arena by
    ///     `rewrite_body_local_helpers_to_transient` — hoisting them
    ///     above a `scope_push` would either double-manage the lifetime
    ///     or reclaim the wrong region.
    ///   * (D)'s initializer is a Constructor or MethodCall. Other
    ///     allocating shapes (NamespaceCall / non-managed Call) are
    ///     conservatively skipped in this initial pass; false negatives
    ///     are acceptable.
    ///   * (M) is `integer <name> = scope_push()` — the marker synthesized
    ///     by `emit_append_maybe_wrapped`. Matched by the `_ppmark_`
    ///     substring in the name.
    ///   * (T) is `string <ptmp> = <expr>` where `<expr>` reads (D)'s
    ///     name.
    ///   * (POP) and (APP) match `emit_append_maybe_wrapped`'s canonical
    ///     shape (assignment to `<ptmp>` from `scope_pop_keeping`, then
    ///     assignment to some builder from `string_builder_append` with
    ///     `<ptmp>` as the second argument).
    ///   * (D)'s local name is NOT read anywhere else in the block after
    ///     the (APP) statement (single-use invariant). This includes
    ///     nested statements — we recursively check.
    ///   * (D)'s local name is NOT in the block's escape set
    ///     (collect_escaping_body_local_names). Storing the local into an
    ///     outer collection or returning it would leave a dangling
    ///     pointer after reclaim.
    ///   * (D)'s local name is NOT reassigned anywhere in the block.
    ///
    /// Only reorders statements — never deletes, never rewrites
    /// expressions. If any condition fails, the group is left as-is and
    /// the accumulator's outer `mem_scope_mark` wrap (fired by
    /// `is_body_mem_scope_safe`) still reclaims (D)'s allocation at
    /// end-of-loop; the leak just persists intra-loop.
    pub(super) fn hoist_scope_push_above_body_local_alloc_decls(block: &mut HirBlock) {
        // Escape set is computed once for the whole block — we exclude
        // any local that leaves the iteration.
        let mut escapes = std::collections::HashSet::new();
        Self::collect_escaping_body_local_names(block, &mut escapes);

        let stmts = &mut block.statements;

        // Also recurse into nested blocks first so inner opportunities
        // are captured. Mirrors the walk pattern in
        // `rewrite_self_append_in_block`.
        for stmt in stmts.iter_mut() {
            match stmt {
                HirStatement::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    Self::hoist_scope_push_above_body_local_alloc_decls(then_branch);
                    if let Some(eb) = else_branch {
                        Self::hoist_scope_push_above_body_local_alloc_decls(eb);
                    }
                }
                HirStatement::While { body, .. } | HirStatement::For { body, .. } => {
                    Self::hoist_scope_push_above_body_local_alloc_decls(body);
                }
                _ => {}
            }
        }

        // Sweep the flat statement list. Each match consumes 5
        // statements (D, M, T, POP, APP) and swaps D with M in place.
        let mut i = 0;
        while i + 4 < stmts.len() {
            let matched_name: Option<String> = Self::match_hoistable_group(&stmts[i..i + 5]);
            let Some(name) = matched_name else {
                i += 1;
                continue;
            };
            // Reject if name escapes.
            if escapes.contains(&name) {
                i += 1;
                continue;
            }
            // Reject if name is read in any statement AFTER the APP row
            // (index i + 4), or reassigned anywhere else in the block.
            let mut violates = false;
            for (j, other) in stmts.iter().enumerate() {
                if j >= i && j <= i + 4 {
                    continue;
                }
                if Self::stmt_reads_or_writes_name(other, &name) {
                    violates = true;
                    break;
                }
            }
            if violates {
                i += 1;
                continue;
            }
            // Swap D (at i) with M (at i + 1).
            stmts.swap(i, i + 1);
            // Advance past the 5-statement group. Nothing else in this
            // group can be a hoist candidate.
            i += 5;
        }
    }

    /// If the 5-statement window matches the (D)(M)(T)(POP)(APP) shape
    /// documented on `hoist_scope_push_above_body_local_alloc_decls`,
    /// return the name of the body-local declared at (D). Otherwise
    /// return `None`.
    pub(super) fn match_hoistable_group(window: &[HirStatement]) -> Option<String> {
        if window.len() < 5 {
            return None;
        }

        // (D): non-string body-local decl with allocating initializer.
        let (d_name, _d_type) = match &window[0] {
            HirStatement::VariableDeclaration {
                name,
                var_type,
                initializer: Some(init),
                ..
            } if !matches!(var_type, HirType::String)
                && Self::is_hoistable_allocating_initializer(init) =>
            {
                (name.clone(), var_type.clone())
            }
            _ => return None,
        };

        // (M): integer <m_name> = scope_push() where m_name contains "_ppmark_".
        let m_name = match &window[1] {
            HirStatement::VariableDeclaration {
                name,
                var_type: HirType::Integer32,
                initializer:
                    Some(HirExpression::Call {
                        function,
                        arguments,
                        ..
                    }),
                ..
            } if function == "scope_push" && arguments.is_empty() && name.contains("_ppmark_") => {
                name.clone()
            }
            _ => return None,
        };

        // (T): string <t_name> = <expr reading d_name>, t_name contains "_ptmp_".
        let t_name = match &window[2] {
            HirStatement::VariableDeclaration {
                name,
                var_type: HirType::String,
                initializer: Some(init),
                ..
            } if name.contains("_ptmp_") && Self::expr_reads_variable(init, &d_name) => {
                name.clone()
            }
            _ => return None,
        };

        // (POP): <t_name> = scope_pop_keeping(<m_name>, <t_name>).
        let pop_ok = match &window[3] {
            HirStatement::Assignment {
                target: HirLValue::Variable { name: lhs, .. },
                value:
                    HirExpression::Call {
                        function,
                        arguments,
                        ..
                    },
                ..
            } => {
                lhs == &t_name
                    && function == "scope_pop_keeping"
                    && arguments.len() == 2
                    && matches!(
                        &arguments[0],
                        HirExpression::Variable { name: n, .. } if n == &m_name
                    )
                    && matches!(
                        &arguments[1],
                        HirExpression::Variable { name: n, .. } if n == &t_name
                    )
            }
            _ => false,
        };
        if !pop_ok {
            return None;
        }

        // (APP): <sb> = string_builder_append(<sb>, <t_name>).
        let app_ok = match &window[4] {
            HirStatement::Assignment {
                target: HirLValue::Variable { name: sb_lhs, .. },
                value:
                    HirExpression::Call {
                        function,
                        arguments,
                        ..
                    },
                ..
            } => {
                function == "string_builder_append"
                    && arguments.len() == 2
                    && matches!(
                        &arguments[0],
                        HirExpression::Variable { name: n, .. } if n == sb_lhs
                    )
                    && matches!(
                        &arguments[1],
                        HirExpression::Variable { name: n, .. } if n == &t_name
                    )
            }
            _ => false,
        };
        if !app_ok {
            return None;
        }

        Some(d_name)
    }

    /// True when `init` is an expression whose evaluation is safe to
    /// hoist above a `scope_push` — i.e. its allocations belong on the
    /// main heap and should be reclaimed by the per-call
    /// `scope_pop_keeping`.
    ///
    /// Accepts: Constructor, MethodCall, and plain `Call` (which is
    /// how the HIR builder currently represents constructor invocations
    /// like `Payload()` — surfaced as `Call { function: "Payload" }`
    /// rather than the `Constructor` variant, at least for the shapes
    /// that reach this pass). Rejects `NamespaceCall` and
    /// `StaticMethodCall` because their return-value layout might not
    /// carry the length prefix `scope_pop_keeping`'s keeper argument
    /// expects — see the comment on `fragment_should_be_scope_wrapped`.
    ///
    /// Excludes calls to already-lifetime-managed helpers
    /// (`string_builder_*`, `scope_*`, `__transient_scope_*`, etc.) via
    /// `is_non_allocating_or_managed_builtin` — hoisting above a mark
    /// they participate in would double-manage the lifetime.
    ///
    /// False negatives are acceptable (a missed hoist reverts to the
    /// pre-pass behaviour, where the outer end-of-loop `mem_scope_mark`
    /// still reclaims the allocation — just later). False positives on
    /// pure calls are also safe: the surrounding `scope_push` /
    /// `scope_pop_keeping` pair becomes a no-op wrap around a
    /// zero-allocation region, at the cost of a few extra WASM locals.
    pub(super) fn is_hoistable_allocating_initializer(init: &HirExpression) -> bool {
        match init {
            HirExpression::Constructor { .. } | HirExpression::MethodCall { .. } => true,
            HirExpression::Call { function, .. } => {
                !Self::is_non_allocating_or_managed_builtin(function)
            }
            _ => false,
        }
    }

    /// True when `stmt` (or any statement nested inside it) either reads
    /// `name` in a non-lvalue position, or assigns to a variable named
    /// `name`. Used to enforce the single-use / no-reassign invariant of
    /// `hoist_scope_push_above_body_local_alloc_decls`.
    pub(super) fn stmt_reads_or_writes_name(stmt: &HirStatement, name: &str) -> bool {
        match stmt {
            HirStatement::Expression { expression, .. } => {
                Self::expr_reads_variable(expression, name)
            }
            HirStatement::Assignment { target, value, .. } => {
                if let HirLValue::Variable { name: lhs, .. } = target {
                    if lhs == name {
                        return true;
                    }
                }
                Self::expr_reads_variable(value, name)
            }
            HirStatement::VariableDeclaration {
                name: decl_name,
                initializer,
                ..
            } => {
                if decl_name == name {
                    // A redeclaration shadows the outer local; we
                    // conservatively reject the hoist for the earlier
                    // decl by treating the shadowing decl as a write.
                    return true;
                }
                initializer
                    .as_ref()
                    .is_some_and(|e| Self::expr_reads_variable(e, name))
            }
            HirStatement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                if Self::expr_reads_variable(condition, name) {
                    return true;
                }
                if then_branch
                    .statements
                    .iter()
                    .any(|s| Self::stmt_reads_or_writes_name(s, name))
                {
                    return true;
                }
                if let Some(eb) = else_branch {
                    if eb
                        .statements
                        .iter()
                        .any(|s| Self::stmt_reads_or_writes_name(s, name))
                    {
                        return true;
                    }
                }
                false
            }
            HirStatement::While {
                condition, body, ..
            } => {
                Self::expr_reads_variable(condition, name)
                    || body
                        .statements
                        .iter()
                        .any(|s| Self::stmt_reads_or_writes_name(s, name))
            }
            HirStatement::For { body, .. } => body
                .statements
                .iter()
                .any(|s| Self::stmt_reads_or_writes_name(s, name)),
            HirStatement::Return {
                value: Some(expr), ..
            } => Self::expr_reads_variable(expr, name),
            _ => false,
        }
    }

    /// Predicate for `emit_append_maybe_wrapped`: is `frag` a call-like
    /// expression whose evaluation may leave main-heap allocations behind
    /// the returned Clean string? Only MethodCall and non-builtin Call
    /// fragments qualify. Fragments in the internal-lowering namespace
    /// (`string_builder_*`, `string_concat_transient`, `scope_*`,
    /// `__transient_scope_*`, `_arena_scope_*`, `carryover_copy`) are
    /// excluded because their lifetime is either already scoped by an
    /// outer arena/scope or they don't return a Clean string at all.
    /// `NamespaceCall` / `StaticMethodCall` fragments are excluded because
    /// most such builtins (e.g. `Math.abs`) return non-string values whose
    /// bits do not carry a length prefix — feeding them to
    /// `scope_pop_keeping` would read a garbage length and corrupt memory.
    pub(super) fn fragment_should_be_scope_wrapped(frag: &HirExpression) -> bool {
        match frag {
            HirExpression::MethodCall { .. } => true,
            HirExpression::Call { function, .. } => {
                !Self::is_non_allocating_or_managed_builtin(function)
            }
            _ => false,
        }
    }

    /// Function names that must NOT be wrapped by the per-call scope
    /// (`scope_push` / `scope_pop_keeping`) pair emitted by
    /// `emit_append_maybe_wrapped`. See `fragment_should_be_scope_wrapped`
    /// for why.
    pub(super) fn is_non_allocating_or_managed_builtin(function: &str) -> bool {
        // Builder ops — return non-Clean-string builder pointers, or are
        // themselves the target of the scope wrap.
        if function.starts_with("string_builder_") {
            return true;
        }
        // Transient / arena scope helpers — already lifetime-managed by
        // the enclosing `__transient_scope_enter` / `_arena_scope_push`
        // pair. Wrapping them again is a no-op that just adds locals.
        if function.starts_with("__transient_scope_")
            || function.starts_with("transient_scope_")
            || function.starts_with("_arena_scope_")
            || function.starts_with("scope_")
        {
            return true;
        }
        // Explicit blocklist for the transient-arena concat helper and
        // the carryover ping-pong copy — both return strings whose
        // lifetime is bounded by an outer scope reset that the per-call
        // wrap would interfere with. The carryover pool allocator returns
        // a pool that must outlive its loop, so a per-call wrap would free
        // it immediately.
        matches!(
            function,
            "string_concat_transient" | "carryover_copy" | "carryover_pool_new"
        )
    }

    /// Collect every body-local string-typed local declared anywhere
    /// inside `block` (descending into nested blocks). Used to determine
    /// which named locals are safe transient-arena targets in
    /// `rewrite_body_local_helpers_to_transient`.
    ///
    /// "Body-local" here means "declared inside the rewritten loop
    /// body's HirBlock or one of its nested blocks." A declaration
    /// captured by this walk will be torn down (the local goes out of
    /// scope and any pointer it holds is unreachable) at the end of
    /// each iteration, which is exactly when the matching
    /// `__transient_scope_exit` resets the transient pool. So routing
    /// the local's allocation through `__transient_alloc` is
    /// lifetime-safe by construction.
    ///
    /// Names declared in the OUTER scope (above the rewritten loop) are
    /// NOT captured — those continue to allocate via `__malloc` and
    /// live on the main heap. That is the invariant that prevents
    /// CMP-SSR-RECLAIM-FREES-LIVE-POINTER from reappearing: a
    /// `head = json.get(...)` reassignment at the bottom of the body,
    /// where `head` was declared OUTSIDE the loop, never ends up in
    /// `body_local_string_names`, so its concat-shaped initializer (if
    /// any) stays on the main heap.
    pub(super) fn collect_body_local_string_names(
        block: &HirBlock,
        out: &mut std::collections::HashSet<String>,
    ) {
        for stmt in &block.statements {
            match stmt {
                HirStatement::VariableDeclaration {
                    name,
                    var_type: HirType::String,
                    ..
                } => {
                    out.insert(name.clone());
                }
                HirStatement::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    Self::collect_body_local_string_names(then_branch, out);
                    if let Some(eb) = else_branch {
                        Self::collect_body_local_string_names(eb, out);
                    }
                }
                HirStatement::While { body, .. } | HirStatement::For { body, .. } => {
                    Self::collect_body_local_string_names(body, out);
                }
                _ => {}
            }
        }
    }

    /// Collect names of body-local strings that ESCAPE the loop's
    /// iteration scope via being stored into an outer-scope collection
    /// (list.push/add/insert/set/unshift/fill, pairs.set). These names
    /// must NOT be routed through the transient arena — the transient
    /// pool is reset at every `__transient_scope_exit`, so the pointer
    /// held by the collection dangles and reads from any earlier index
    /// return whatever the arena reused that slot for.
    ///
    /// Concrete failure (CODEGEN000, fingerprint 74837f51f68b):
    ///   ```text
    ///   while ...
    ///       string module_name = file_path.substring(...)
    ///       names.push(module_name + "_render")
    ///       string body_source = ""
    ///       body_source = body_source + "\tany __rd = ..."
    ///       bodies.push(body_source)
    ///   ```
    ///   Both `module_name + "_render"` (a stored concat chain) and
    ///   `body_source` (a body-local that later gets stored) leaked
    ///   into the outer collections. After the loop, every list slot
    ///   pointed at the last-iter's transient bytes; downstream
    ///   `.substring(start, end)` on those bytes read past the arena
    ///   end and trapped.
    ///
    /// The escape set is computed BEFORE `rewrite_body_local_helpers_to_transient`
    /// runs and subtracted from `body_local_string_names`, so escaping
    /// names keep their main-heap allocation path.
    pub(super) fn collect_escaping_body_local_names(
        block: &HirBlock,
        out: &mut std::collections::HashSet<String>,
    ) {
        for stmt in &block.statements {
            Self::collect_escapes_in_statement(stmt, out);
        }
    }

    /// Predicate: is the loop body's main-heap allocation set safe to
    /// reclaim wholesale via `scope_pop_keeping` at end-of-loop?
    ///
    /// Safe means: every main-heap allocation made during the loop is
    /// either (a) the outer accumulator builder itself (preserved by
    /// scope_pop_keeping's keeper argument), or (b) an intermediate whose
    /// pointer never escapes the iteration. Unsafe patterns:
    ///
    ///   - `Return` inside the body: exits the enclosing function without
    ///     going through the post-loop scope_pop_keeping, so the returned
    ///     pointer would live in the still-live scope (fine) but the
    ///     scope is never popped (leak) — the wrapping's whole point is
    ///     lost.
    ///   - Explicit `Throw` / error-propagation that unwinds past the
    ///     post-loop pop: same concern.
    ///   - Writes to outer-scope collections (list.push, pairs.set) whose
    ///     stored pointers would dangle after the pop. This is caught by
    ///     `collect_escaping_body_local_names` — the escaping set MUST be
    ///     empty.
    ///
    /// The conservative check refuses to wrap when any of these appears.
    /// A false negative (missing an opportunity) is acceptable; a false
    /// positive (wrapping unsafe code) corrupts the returned string.
    ///
    /// Intentionally does NOT check for calls to unknown functions: a
    /// standard bridge/library call returns a main-heap string whose
    /// lifetime is bounded by the caller's next reclaim. Every such
    /// intermediate is reclaimable by the pop; the accumulator preserves
    /// only what's been appended into it (which is copied into the
    /// builder's own region — outside the intermediates).
    pub(super) fn is_body_mem_scope_safe(
        body: &HirBlock,
        builder_name: &str,
        outer_scalars: &std::collections::HashSet<String>,
    ) -> bool {
        let mut escapes = std::collections::HashSet::new();
        Self::collect_escaping_body_local_names(body, &mut escapes);
        if !escapes.is_empty() {
            return false;
        }
        if Self::block_contains_return_or_throw(body) {
            return false;
        }
        let mut body_locals = std::collections::HashSet::new();
        Self::collect_body_declared_names(body, &mut body_locals);
        !Self::block_assigns_outer_pointer(body, builder_name, outer_scalars, &body_locals)
    }

    /// Names declared with a scalar type (no heap allocation behind the
    /// value) by the statements of an enclosing block. Assigning one of
    /// these inside a scope-wrapped loop cannot leave a dangling pointer.
    pub(super) fn scalar_decl_names(stmts: &[HirStatement]) -> std::collections::HashSet<String> {
        stmts
            .iter()
            .filter_map(|stmt| match stmt {
                HirStatement::VariableDeclaration { name, var_type, .. }
                    if Self::is_scalar_hir_type(var_type) =>
                {
                    Some(name.clone())
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn is_scalar_hir_type(t: &HirType) -> bool {
        matches!(
            t,
            HirType::Integer
                | HirType::Number
                | HirType::Boolean
                | HirType::Integer8
                | HirType::Integer8u
                | HirType::Integer16
                | HirType::Integer16u
                | HirType::Integer32
                | HirType::Integer32u
                | HirType::Integer64
                | HirType::Integer64u
                | HirType::Number32
                | HirType::Number64
        )
    }

    pub(super) fn collect_body_declared_names(
        block: &HirBlock,
        out: &mut std::collections::HashSet<String>,
    ) {
        for stmt in &block.statements {
            match stmt {
                HirStatement::VariableDeclaration { name, .. } => {
                    out.insert(name.clone());
                }
                HirStatement::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    Self::collect_body_declared_names(then_branch, out);
                    if let Some(eb) = else_branch {
                        Self::collect_body_declared_names(eb, out);
                    }
                }
                HirStatement::While { body, .. } => {
                    Self::collect_body_declared_names(body, out);
                }
                HirStatement::For { variable, body, .. } => {
                    out.insert(variable.clone());
                    Self::collect_body_declared_names(body, out);
                }
                _ => {}
            }
        }
    }

    /// True when the loop body stores a value into state that outlives the
    /// iteration and may hold a main-heap pointer: a variable declared
    /// outside the loop (other than the scope's keeper builder and
    /// variables known to be scalar), a field, or an index. The post-loop
    /// `scope_pop_keeping` rewinds `__heap_ptr` to the mark taken before
    /// the loop, so such a pointer would dangle and the next allocation
    /// would overwrite the string it refers to.
    pub(super) fn block_assigns_outer_pointer(
        block: &HirBlock,
        builder_name: &str,
        outer_scalars: &std::collections::HashSet<String>,
        body_locals: &std::collections::HashSet<String>,
    ) -> bool {
        block.statements.iter().any(|stmt| match stmt {
            HirStatement::Assignment { target, .. } => match target {
                HirLValue::Variable { name, .. } => {
                    name != builder_name
                        && !body_locals.contains(name)
                        && !outer_scalars.contains(name)
                }
                HirLValue::FieldAccess { .. } | HirLValue::Index { .. } => true,
            },
            HirStatement::LaterAssignment { .. } => true,
            HirStatement::If {
                then_branch,
                else_branch,
                ..
            } => {
                Self::block_assigns_outer_pointer(
                    then_branch,
                    builder_name,
                    outer_scalars,
                    body_locals,
                ) || else_branch.as_ref().is_some_and(|eb| {
                    Self::block_assigns_outer_pointer(eb, builder_name, outer_scalars, body_locals)
                })
            }
            HirStatement::While { body, .. } | HirStatement::For { body, .. } => {
                Self::block_assigns_outer_pointer(body, builder_name, outer_scalars, body_locals)
            }
            _ => false,
        })
    }

    pub(super) fn block_contains_return_or_throw(block: &HirBlock) -> bool {
        block
            .statements
            .iter()
            .any(Self::stmt_contains_return_or_throw)
    }

    pub(super) fn stmt_contains_return_or_throw(stmt: &HirStatement) -> bool {
        match stmt {
            HirStatement::Return { .. } => true,
            HirStatement::If {
                then_branch,
                else_branch,
                ..
            } => {
                Self::block_contains_return_or_throw(then_branch)
                    || else_branch
                        .as_ref()
                        .is_some_and(Self::block_contains_return_or_throw)
            }
            HirStatement::While { body, .. } | HirStatement::For { body, .. } => {
                Self::block_contains_return_or_throw(body)
            }
            _ => false,
        }
    }

    pub(super) fn collect_escapes_in_statement(
        stmt: &HirStatement,
        out: &mut std::collections::HashSet<String>,
    ) {
        match stmt {
            HirStatement::Expression { expression, .. } => {
                Self::collect_escapes_in_expression(expression, out);
            }
            HirStatement::Assignment { value, .. } => {
                Self::collect_escapes_in_expression(value, out);
            }
            HirStatement::VariableDeclaration {
                initializer: Some(init),
                ..
            } => {
                Self::collect_escapes_in_expression(init, out);
            }
            HirStatement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                Self::collect_escapes_in_expression(condition, out);
                Self::collect_escaping_body_local_names(then_branch, out);
                if let Some(eb) = else_branch {
                    Self::collect_escaping_body_local_names(eb, out);
                }
            }
            HirStatement::While {
                condition, body, ..
            } => {
                Self::collect_escapes_in_expression(condition, out);
                Self::collect_escaping_body_local_names(body, out);
            }
            HirStatement::For { body, .. } => {
                Self::collect_escaping_body_local_names(body, out);
            }
            HirStatement::Return {
                value: Some(expr), ..
            } => {
                // A body-local string returned from a helper function
                // escapes to the caller — but we're only rewriting
                // inside a loop body here, so returns already exit the
                // scope. Still record variables that appear in a
                // returned position to be safe.
                if let HirExpression::Variable { name, .. } = expr {
                    out.insert(name.clone());
                }
                Self::collect_escapes_in_expression(expr, out);
            }
            _ => {}
        }
    }

    pub(super) fn collect_escapes_in_expression(
        expr: &HirExpression,
        out: &mut std::collections::HashSet<String>,
    ) {
        match expr {
            HirExpression::MethodCall {
                receiver,
                method,
                arguments,
                ..
            } => {
                Self::collect_escapes_in_expression(receiver, out);
                if Self::method_stores_argument(method) {
                    for arg in arguments {
                        Self::record_variable_leaf(arg, out);
                    }
                }
                for arg in arguments {
                    Self::collect_escapes_in_expression(arg, out);
                }
            }
            HirExpression::NamespaceCall {
                namespace,
                function,
                arguments,
                ..
            } => {
                if Self::namespace_call_stores_argument(namespace, function) {
                    for arg in arguments {
                        Self::record_variable_leaf(arg, out);
                    }
                }
                for arg in arguments {
                    Self::collect_escapes_in_expression(arg, out);
                }
            }
            HirExpression::Call {
                function,
                arguments,
                ..
            } => {
                if Self::function_name_stores_argument(function) {
                    for arg in arguments {
                        Self::record_variable_leaf(arg, out);
                    }
                }
                for arg in arguments {
                    Self::collect_escapes_in_expression(arg, out);
                }
            }
            HirExpression::Constructor { arguments, .. } => {
                // Constructor arguments become field values on the newly
                // built instance and outlive the call.
                for arg in arguments {
                    Self::record_variable_leaf(arg, out);
                    Self::collect_escapes_in_expression(arg, out);
                }
            }
            HirExpression::StaticMethodCall { arguments, .. } => {
                for arg in arguments {
                    Self::collect_escapes_in_expression(arg, out);
                }
            }
            HirExpression::Index { array, index, .. } => {
                Self::collect_escapes_in_expression(array, out);
                Self::collect_escapes_in_expression(index, out);
            }
            HirExpression::Array { elements, .. } => {
                // Elements pushed into an array literal ARE stored —
                // same lifetime hazard as list.push.
                for elem in elements {
                    Self::record_variable_leaf(elem, out);
                    Self::collect_escapes_in_expression(elem, out);
                }
            }
            HirExpression::Cast { expression, .. } => {
                Self::collect_escapes_in_expression(expression, out);
            }
            HirExpression::BinaryOp { left, right, .. } => {
                Self::collect_escapes_in_expression(left, out);
                Self::collect_escapes_in_expression(right, out);
            }
            HirExpression::UnaryOp { operand, .. } => {
                Self::collect_escapes_in_expression(operand, out);
            }
            HirExpression::FieldAccess { object, .. } => {
                Self::collect_escapes_in_expression(object, out);
            }
            _ => {}
        }
    }

    /// If `expr` is (or a concat chain contains) a `Variable` leaf,
    /// record the variable's name as escaping. Used for the storing
    /// argument positions.
    pub(super) fn record_variable_leaf(
        expr: &HirExpression,
        out: &mut std::collections::HashSet<String>,
    ) {
        match expr {
            HirExpression::Variable { name, .. } => {
                out.insert(name.clone());
            }
            HirExpression::BinaryOp { left, right, .. } => {
                // For a stored concat chain like `names.push(a + b + "_x")`
                // every Variable leaf in the chain flows into the
                // resulting stored string, so all such names need to
                // survive the scope reset.
                Self::record_variable_leaf(left, out);
                Self::record_variable_leaf(right, out);
            }
            HirExpression::Cast { expression, .. } => {
                Self::record_variable_leaf(expression, out);
            }
            _ => {}
        }
    }
}
