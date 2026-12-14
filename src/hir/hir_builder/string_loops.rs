//! String-accumulator rewrite #2: the canonical `string a = ""; while … a =
//! a + …` loop becomes `string_builder_*` calls (see the module docs of
//! `hir_builder`), with the helpers that recognize self-appends.

use super::*;
use crate::ast::Value;

impl HirBuilder {
    /// Walk the block's statements looking for `string acc = ""` declarations
    /// and a downstream loop that uses `acc` in the accumulator pattern.
    /// Rewrite each match in place.
    ///
    /// Adjacency rule: the decl does NOT have to be immediately before the
    /// loop. The original sketch required strict adjacency, but the
    /// canonical SSR repro intersperses an `integer i = 0` between
    /// `string acc = ""` and `while`, so strict adjacency would never
    /// fire on the very pattern the rewrite exists to handle. We instead
    /// scan forward from each candidate decl, verifying no intervening
    /// statement reads or writes `acc`, until we hit either:
    ///   - a matching loop (rewrite),
    ///   - a statement that observes `acc` (give up on this decl),
    ///   - the end of the block (give up).
    pub(super) fn rewrite_string_accumulator_loops(&mut self, stmts: &mut Vec<HirStatement>) {
        let mut i = 0;
        while i + 1 < stmts.len() {
            // Quick filter: this position must hold `string <name> = ""`.
            let Some(acc_name) = Self::accumulator_decl_name(&stmts[i]) else {
                i += 1;
                continue;
            };

            // Scan forward for the loop that consumes this accumulator,
            // bailing if any intervening statement touches `acc`.
            let mut scan = i + 1;
            let mut matched_loop_idx: Option<usize> = None;
            while scan < stmts.len() {
                if Self::stmt_is_accumulator_loop(&stmts[scan], &acc_name) {
                    matched_loop_idx = Some(scan);
                    break;
                }
                // Intervening statement — verify it doesn't touch `acc`.
                let mut probe = AccumulatorAnalysis::default();
                Self::analyze_stmt_for_accumulator(&stmts[scan], &acc_name, &mut probe);
                if probe.disqualified || probe.reads > 0 || probe.self_appends > 0 {
                    break;
                }
                scan += 1;
            }

            let Some(loop_idx) = matched_loop_idx else {
                i += 1;
                continue;
            };

            // Pattern is committed; clone the decl + loop, run the
            // full rewrite, splice the result back in.
            let decl_clone = stmts[i].clone();
            let loop_clone = stmts[loop_idx].clone();
            let outer_scalars = Self::scalar_decl_names(&stmts[..loop_idx]);
            let Some(rewrite) =
                self.try_match_accumulator_pair(&decl_clone, &loop_clone, &outer_scalars)
            else {
                i += 1;
                continue;
            };

            // Extract acc_name + decl_loc from the ORIGINAL decl before we
            // replace it — needed if we emit the mem-scope wrap below.
            let (orig_acc_name, orig_decl_loc) = match &stmts[i] {
                HirStatement::VariableDeclaration { name, location, .. } => {
                    (name.clone(), location.clone())
                }
                _ => unreachable!("accumulator_decl_name pre-validated shape"),
            };

            // Splice the rewrite:
            //   - optionally emit mem_scope_push BEFORE the decl (only when
            //     rewrite.mem_scope_mark is Some — the body-safety predicate
            //     fired). This shifts every subsequent index by +1.
            //   - replace decl at i (or i+1 if push was inserted) with
            //     decl_replacement,
            //   - optionally insert seed_append (seeds the builder with the
            //     accumulator's initial non-empty literal; resolves
            //     CODEGEN-STRING-ACCUM-NON-EMPTY-INIT-LEAK),
            //   - replace the (now-shifted) loop with replacement_loop,
            //   - insert finalize_decl after the loop,
            //   - optionally emit `acc = scope_pop_keeping(mark, acc)`
            //     immediately after the finalize.
            let mut cursor = i;
            let scope_wrap = rewrite.mem_scope_mark.clone();
            if let Some(mark_name) = &scope_wrap {
                let push_decl = HirStatement::VariableDeclaration {
                    name: mark_name.clone(),
                    var_type: HirType::Integer32,
                    initializer: Some(HirExpression::Call {
                        function: "scope_push".to_string(),
                        arguments: vec![],
                        location: orig_decl_loc.clone(),
                    }),
                    is_mutable: false,
                    location: orig_decl_loc.clone(),
                };
                stmts.insert(cursor, push_decl);
                cursor += 1;
            }
            stmts[cursor] = rewrite.decl_replacement;
            let mut shifted_loop_idx = if scope_wrap.is_some() {
                loop_idx + 1
            } else {
                loop_idx
            };
            let insert_at = cursor + 1;
            if let Some(seed_append) = rewrite.seed_append {
                stmts.insert(insert_at, seed_append);
                shifted_loop_idx += 1;
            }
            stmts[shifted_loop_idx] = rewrite.replacement_loop;
            stmts.insert(shifted_loop_idx + 1, rewrite.finalize_decl);
            // Emit `acc = scope_pop_keeping(mark, acc)` after the finalize
            // if wrapping. Rebinds acc to the moved-below-mark pointer so
            // downstream readers see a valid string.
            let mut post_finalize_extra = 0usize;
            if let Some(mark_name) = &scope_wrap {
                let pop_assign = HirStatement::Assignment {
                    target: HirLValue::Variable {
                        name: orig_acc_name.clone(),
                        location: orig_decl_loc.clone(),
                    },
                    value: HirExpression::Call {
                        function: "scope_pop_keeping".to_string(),
                        arguments: vec![
                            HirExpression::Variable {
                                name: mark_name.clone(),
                                location: orig_decl_loc.clone(),
                            },
                            HirExpression::Variable {
                                name: orig_acc_name.clone(),
                                location: orig_decl_loc.clone(),
                            },
                        ],
                        location: orig_decl_loc.clone(),
                    },
                    location: orig_decl_loc.clone(),
                };
                stmts.insert(shifted_loop_idx + 2, pop_assign);
                post_finalize_extra += 1;
            }

            // Post-splice: try the outer-scope-string-reassign carryover
            // rewrite for any string variable declared BETWEEN the
            // accumulator decl and the loop, that is:
            //   - initialized from a call returning a string,
            //   - read in the loop's condition,
            //   - reassigned exactly once inside the loop body via a call
            //     returning a string,
            //   - not captured into an outer-scope collection or returned,
            //   - has no other write inside the loop.
            //
            // The rewrite wraps both writes in `carryover_copy(<call>, s)`
            // and threads a parity local so successive writes alternate
            // between slot 0 and slot 1. See
            // `src/codegen/native_stdlib/carryover.rs` for the pool
            // layout and the ping-pong safety invariant. Resolves
            // CODEGEN-LOOP-OUTER-STRING-REASSIGN-LEAK (88dc6aeb0f8e).
            // Carryover pass runs on the region between the (post-wrap)
            // decl and the loop. When we inserted a push_decl, the builder
            // decl now sits at `cursor` = i + 1, so scan from cursor + 1.
            let carryover_start = cursor + 1;
            let added =
                self.apply_outer_string_carryover_rewrite(stmts, carryover_start, shifted_loop_idx);

            // Resume scanning after the newly inserted finalize (and any
            // parity decls the carryover pass inserted before the loop),
            // plus any post-finalize extras (scope_pop_keeping assignment).
            i = shifted_loop_idx + 2 + added + post_finalize_extra;
        }
    }

    /// True iff `stmt` is `acc = acc + e1 + e2 + ... + eN` (a chained
    /// self-append on `acc_name`). Mirrors the predicate used inside
    /// `analyze_stmt_for_accumulator`, exposed as a top-level filter for
    /// the single-shot matcher's window scan.
    pub(super) fn stmt_is_chained_self_append(stmt: &HirStatement, acc_name: &str) -> bool {
        match stmt {
            HirStatement::Assignment {
                target: HirLValue::Variable { name, .. },
                value,
                ..
            } if name == acc_name => {
                // The rewrite removes the `acc` binding between the builder
                // declaration and the finalize, so a right operand that
                // reads `acc` (`s = s + "-" + s.length().toString()`) would
                // resolve to nothing or to an outer variable. Such chains
                // are not rewritten.
                Self::is_chained_self_append(value, acc_name)
                    && !Self::chain_right_operands_read_variable(value, acc_name)
            }
            _ => false,
        }
    }

    /// True when any right operand of the left-folded `+` chain `expr`
    /// reads `name`.
    pub(super) fn chain_right_operands_read_variable(expr: &HirExpression, name: &str) -> bool {
        let mut analysis = AccumulatorAnalysis::default();
        Self::analyze_chain_right_operands_for_accumulator(expr, name, &mut analysis);
        analysis.reads > 0 || analysis.disqualified
    }

    /// True iff `stmt` (or any nested statement inside it) writes the
    /// variable named `acc_name`. Used by the single-shot matcher to
    /// reject tail statements that would re-assign the accumulator
    /// after the chained-RHS window closes — those would observe the
    /// pre-rewrite shape and break.
    ///
    /// Reads of `acc_name` are NOT rejected: the rewrite inserts a
    /// `string acc = string_builder_finalize(__sb)` right after the
    /// last append, so all downstream readers see a normal post-rewrite
    /// string with the original name. `return acc`, `printl(acc)`,
    /// `someFunc(acc)` etc. are all safe tail uses.
    pub(super) fn stmt_writes_acc(stmt: &HirStatement, acc_name: &str) -> bool {
        match stmt {
            HirStatement::Assignment {
                target: HirLValue::Variable { name, .. },
                ..
            } => name == acc_name,
            HirStatement::VariableDeclaration { name, .. } if name == acc_name => {
                // Shadowing inside an inner scope (e.g. an `if` branch)
                // would not reach here because nested statements are
                // wrapped in If/While/For. A top-level redecl of `acc`
                // would mean two `string acc = ...` decls in the same
                // block — illegal in Clean, but treat as a write to be
                // safe.
                true
            }
            HirStatement::If {
                then_branch,
                else_branch,
                ..
            } => {
                if then_branch
                    .statements
                    .iter()
                    .any(|s| Self::stmt_writes_acc(s, acc_name))
                {
                    return true;
                }
                if let Some(eb) = else_branch {
                    if eb
                        .statements
                        .iter()
                        .any(|s| Self::stmt_writes_acc(s, acc_name))
                    {
                        return true;
                    }
                }
                false
            }
            HirStatement::While { body, .. } | HirStatement::For { body, .. } => body
                .statements
                .iter()
                .any(|s| Self::stmt_writes_acc(s, acc_name)),
            _ => false,
        }
    }

    /// Cheap filter: is this statement `string <name> = ""`?
    /// Returns the variable name when it matches, `None` otherwise.
    pub(super) fn accumulator_decl_name(stmt: &HirStatement) -> Option<String> {
        let HirStatement::VariableDeclaration {
            name,
            var_type,
            initializer,
            ..
        } = stmt
        else {
            return None;
        };
        if !matches!(var_type, HirType::String) {
            return None;
        }
        // Accept ANY string literal initializer, empty or not. When
        // non-empty, `try_match_accumulator_pair` seeds the builder with
        // a single `string_builder_append(__sb_N, <literal>)` immediately
        // after `string_builder_new` so downstream self-appends see the
        // correct starting content. Resolves
        // CODEGEN-STRING-ACCUM-NON-EMPTY-INIT-LEAK (fingerprint
        // 6fca1073d4bd) — before this relaxation, `string result = "["`
        // fell through to the raw string.concat path and every
        // `result = result + ...` in the loop leaked the previous value
        // onto the main heap (O(N²)).
        match initializer {
            Some(HirExpression::Literal {
                value: Value::String(_),
                ..
            }) => Some(name.clone()),
            _ => None,
        }
    }

    /// Is this statement a `while`/`for` whose body contains the canonical
    /// self-append on `acc_name` (and is otherwise rewrite-safe)?
    /// Used as the candidate-loop predicate while scanning forward from a
    /// matched decl.
    pub(super) fn stmt_is_accumulator_loop(stmt: &HirStatement, acc_name: &str) -> bool {
        let body = match stmt {
            HirStatement::While { body, .. } | HirStatement::For { body, .. } => body,
            _ => return false,
        };
        // The loop header (while condition / for iterable) is evaluated
        // outside the body, where the rewrite has replaced `acc` with the
        // builder. A header that reads `acc` would resolve to nothing (or to
        // an outer variable of the same name), so such loops keep their
        // plain string semantics.
        if Self::loop_header_touches_variable(stmt, acc_name) {
            return false;
        }
        let mut analysis = AccumulatorAnalysis::default();
        Self::analyze_block_for_accumulator(body, acc_name, &mut analysis);
        analysis.is_rewritable()
    }

    /// True when the loop header of `stmt` (the `while` condition or the
    /// `for` iterable) reads `name`, or contains a construct the
    /// accumulator analysis treats as disqualifying.
    pub(super) fn loop_header_touches_variable(stmt: &HirStatement, name: &str) -> bool {
        let header = match stmt {
            HirStatement::While { condition, .. } => condition,
            HirStatement::For { iterable, .. } => iterable,
            _ => return false,
        };
        let mut analysis = AccumulatorAnalysis::default();
        Self::analyze_expr_for_accumulator(header, name, &mut analysis);
        analysis.reads > 0 || analysis.disqualified
    }

    /// If `(decl, loop_stmt)` matches the accumulator pattern, mutate the
    /// loop body in place (replacing the self-append) and return the
    /// replacement declarations. Returns `None` otherwise (and leaves the
    /// loop body untouched).
    pub(super) fn try_match_accumulator_pair(
        &mut self,
        decl: &HirStatement,
        loop_stmt: &HirStatement,
        outer_scalars: &std::collections::HashSet<String>,
    ) -> Option<AccumulatorRewrite> {
        // -- Step 1: decl must be `string <name> = <string literal>`.
        // The initial literal may be empty ("") or non-empty ("[",
        // "functions:\n", etc.); when non-empty we seed the builder in
        // Step 4b. Resolves CODEGEN-STRING-ACCUM-NON-EMPTY-INIT-LEAK
        // (fingerprint 6fca1073d4bd) — before this, only the empty
        // initializer matched and every other initializer left the
        // accumulator on the leaking raw-concat path.
        let (acc_name, init_literal, decl_loc) = match decl {
            HirStatement::VariableDeclaration {
                name,
                var_type,
                initializer,
                location,
                ..
            } => {
                if !matches!(var_type, HirType::String) {
                    return None;
                }
                match initializer {
                    Some(HirExpression::Literal {
                        value: Value::String(s),
                        ..
                    }) => (name.clone(), s.clone(), location.clone()),
                    _ => return None,
                }
            }
            _ => return None,
        };

        // -- Step 2: loop_stmt must be a While or For; clone its body so we
        // can decide whether to commit before mutating the caller's slice.
        let mut new_body = match loop_stmt {
            HirStatement::While { body, .. } | HirStatement::For { body, .. } => body.clone(),
            _ => return None,
        };

        // -- Step 3: scan the body for exactly one canonical self-append and
        // verify `acc` is not touched anywhere else, including the loop
        // header (see `stmt_is_accumulator_loop`).
        if Self::loop_header_touches_variable(loop_stmt, &acc_name) {
            return None;
        }
        let mut analysis = AccumulatorAnalysis::default();
        Self::analyze_block_for_accumulator(&new_body, &acc_name, &mut analysis);
        if !analysis.is_rewritable() {
            return None;
        }

        // -- Step 4: commit. Allocate a fresh builder name and mutate the
        // body in place, replacing the self-append.
        let sb_name = format!("__sb_{}", self.string_builder_counter);
        let tmark_name = format!("__sb_{}_tmark", self.string_builder_counter);
        self.string_builder_counter += 1;

        let mut per_call_wrap_counter: usize = 0;
        Self::rewrite_self_append_in_block(
            &mut new_body,
            &acc_name,
            &sb_name,
            "string_builder_append",
            &mut per_call_wrap_counter,
        );

        // Step 4-post: hoist the per-call `scope_push` above any body-local
        // declaration whose RHS is an allocating call (Constructor /
        // MethodCall) and whose local is used only inside the immediately
        // following wrap. Reclaims the class-shell + intermediate
        // allocations of the decl at the same `scope_pop_keeping` that
        // reclaims the call fragment's own intermediates. Without this
        // hoist, `Payload p = Payload(); acc = acc + p.tag()` leaks the
        // `Payload` shell per iter on the main heap and OOMs high-iter
        // accumulator loops (see codegen-body-local-alloc-leak-in-accum-loop,
        // fingerprint 69a07166cc59 — refinement of #8c113611781e).
        Self::hoist_scope_push_above_body_local_alloc_decls(&mut new_body);

        // Step 4a-pre: route body-local string-concat results through the
        // transient arena. After `rewrite_self_append_in_block` has
        // converted the accumulator's self-append into
        // `string_builder_append` calls, the remaining `BinaryOp::Add`
        // chains in the body are conditional helpers like
        //   string headHtml = ""
        //   if head != ""
        //       headHtml = "<h2>" + head + "</h2>"
        // The `headHtml` LHS is declared inside the body (we verified
        // this via `collect_body_local_string_names`) so its concat
        // result's lifetime is bounded by the iteration. Rewriting the
        // chain to `string_concat_transient` calls lands the result in
        // the transient pool, which is reset at end-of-iter by the
        // `__transient_scope_exit` appended below.
        //
        // Names declared OUTSIDE the loop (the canonical
        // `head = json.get(...)` shape that broke
        // CMP-SSR-RECLAIM-FREES-LIVE-POINTER) are NOT in the body-local
        // set and are NOT rewritten. Their concat results continue to
        // allocate via `__malloc`, live on the main heap, and survive
        // the per-iter transient reset. That's the Cyclone region
        // invariant that makes this routing safe where end-of-body
        // reclaim was not.
        let mut body_local_string_names = std::collections::HashSet::new();
        Self::collect_body_local_string_names(&new_body, &mut body_local_string_names);
        // Exclude names that escape the iteration via being stored in
        // an outer-scope collection (list.push / pairs.set / etc.) —
        // those pointers outlive the `__transient_scope_exit` at the
        // end of the iteration and would dangle in the collection. See
        // CODEGEN000, fingerprint 74837f51f68b, for the failure mode.
        let mut escaping_names = std::collections::HashSet::new();
        Self::collect_escaping_body_local_names(&new_body, &mut escaping_names);
        for name in &escaping_names {
            body_local_string_names.remove(name);
        }
        Self::rewrite_body_local_helpers_to_transient(&mut new_body, &body_local_string_names);

        // Step 4a: wrap the body with transient-arena enter / exit.
        //
        //   __sb_N_tmark = __transient_scope_enter()
        //   <body>
        //   __transient_scope_exit(__sb_N_tmark)
        //
        // See `src/codegen/native_stdlib/transient_arena.rs` for the pool
        // layout and Cyclone-region invariant. Body-local concat routing
        // is wired above via `rewrite_body_local_helpers_to_transient`.
        let tmark_init = HirExpression::Call {
            function: "transient_scope_enter".to_string(),
            arguments: vec![],
            location: decl_loc.clone(),
        };
        let tmark_decl = HirStatement::VariableDeclaration {
            name: tmark_name.clone(),
            var_type: HirType::Integer32,
            initializer: Some(tmark_init),
            is_mutable: false,
            location: decl_loc.clone(),
        };
        let tmark_exit = HirStatement::Expression {
            expression: HirExpression::Call {
                function: "transient_scope_exit".to_string(),
                arguments: vec![HirExpression::Variable {
                    name: tmark_name.clone(),
                    location: decl_loc.clone(),
                }],
                location: decl_loc.clone(),
            },
            location: decl_loc.clone(),
        };
        new_body.statements.insert(0, tmark_decl);
        new_body.statements.push(tmark_exit);

        // Stitch the (now-rewritten) body back into the loop statement.
        let new_loop = match loop_stmt {
            HirStatement::While {
                condition,
                location,
                ..
            } => HirStatement::While {
                condition: condition.clone(),
                body: new_body,
                location: location.clone(),
            },
            HirStatement::For {
                variable,
                iterable,
                location,
                ..
            } => HirStatement::For {
                variable: variable.clone(),
                iterable: iterable.clone(),
                body: new_body,
                location: location.clone(),
            },
            _ => unreachable!("Step 2 above narrows loop_stmt to While or For"),
        };

        // Step 4b: emit the builder-init decl. At the WASM level the
        // builder handle is an i32 pointer, but we declare it as
        // `String` so the MIR-level `body_is_iter_scope_safe` predicate
        // sees writes to `__sb_N` from inside the loop body as an
        // outer-scope assignment of an arena-allocated type — which
        // suppresses the per-iteration `mem_scope_push` / `mem_scope_pop`
        // pair. Without that suppression, scope_pop reclaims the heap
        // region the builder lives in and the next iter's appends
        // overwrite it. The String shape is purely a marker; the WASM
        // representation (i32 ptr) is unchanged.
        let decl_replacement = HirStatement::VariableDeclaration {
            name: sb_name.clone(),
            var_type: HirType::String,
            initializer: Some(HirExpression::Call {
                function: "string_builder_new".to_string(),
                arguments: vec![],
                location: decl_loc.clone(),
            }),
            is_mutable: true,
            location: decl_loc.clone(),
        };

        // Step 4b-seed: if the accumulator was declared with a non-empty
        // literal (e.g. `string result = "["`), seed the builder with a
        // single `__sb_N = string_builder_append(__sb_N, "<literal>")`
        // call. Without this seed, the finalize step would produce a
        // string missing the leading literal. Resolves
        // CODEGEN-STRING-ACCUM-NON-EMPTY-INIT-LEAK (fingerprint
        // 6fca1073d4bd). The empty-literal case emits no seed — the
        // builder starts empty which is what `""` means.
        let seed_append = if init_literal.is_empty() {
            None
        } else {
            Some(HirStatement::Assignment {
                target: HirLValue::Variable {
                    name: sb_name.clone(),
                    location: decl_loc.clone(),
                },
                value: HirExpression::Call {
                    function: "string_builder_append".to_string(),
                    arguments: vec![
                        HirExpression::Variable {
                            name: sb_name.clone(),
                            location: decl_loc.clone(),
                        },
                        HirExpression::Literal {
                            value: Value::String(init_literal.clone()),
                            location: decl_loc.clone(),
                        },
                    ],
                    location: decl_loc.clone(),
                },
                location: decl_loc.clone(),
            })
        };

        // Step 4c: emit the post-loop finalize decl. This re-binds the
        // original `acc` name to a real Clean string for any downstream
        // reader. The original decl was `is_mutable: true` by spec for
        // assignments to work; we preserve that.
        let finalize_decl = HirStatement::VariableDeclaration {
            name: acc_name.clone(),
            var_type: HirType::String,
            initializer: Some(HirExpression::Call {
                function: "string_builder_finalize".to_string(),
                arguments: vec![HirExpression::Variable {
                    name: sb_name.clone(),
                    location: decl_loc.clone(),
                }],
                location: decl_loc.clone(),
            }),
            is_mutable: true,
            location: decl_loc.clone(),
        };

        // Compute the mem-scope wrap decision. Fires when the loop body's
        // main-heap allocations are safe to reclaim wholesale — i.e., no
        // pointer escapes via list.push/pairs.set, no returns, no throws.
        // The wrap reclaims per-iter builder growth stages and any
        // `finalize_to_main` strands from body helper calls, dropping
        // peak main-heap footprint from O(N × iter_alloc) to O(final_acc).
        //
        // Extract the (post-rewrite) body from the replacement loop for
        // the safety check. new_loop's body has already had the self-append
        // rewritten and transient scope enter/exit inserted; those helper
        // stmts are safe under the predicate (transient scope calls don't
        // escape, and the rewritten self-append targets __sb_N which is
        // the scope's keeper).
        let mem_scope_mark = {
            let body_ref = match &new_loop {
                HirStatement::While { body, .. } | HirStatement::For { body, .. } => body,
                _ => unreachable!("new_loop constructed above is While or For"),
            };
            let builder_name = format!("__sb_{}", self.string_builder_counter - 1);
            if Self::is_body_mem_scope_safe(body_ref, &builder_name, outer_scalars) {
                Some(format!("{}_mmark", builder_name))
            } else {
                None
            }
        };

        // Note: the *loop* in the caller's slice is still the original
        // statement at `stmts[i+1]`. We need to overwrite it. Return the
        // replacement loop in a side channel.
        Some(AccumulatorRewrite {
            decl_replacement,
            seed_append,
            finalize_decl,
            replacement_loop: new_loop,
            mem_scope_mark,
        })
    }

    // =========================================================================
    // Dual-accumulator-loop rewrite (COMPILER-MEM-ALLOC-NO-GROW-RECURRENCE,
    // fingerprint b80c2f907c71)
    //
    // Detects the `expand_endpoints` shape:
    //
    //   string A = <literal>    // may be non-empty (e.g. "functions:\n")
    //   string B = ""           // or any literal
    //   while <cond>
    //       ... body with multiple `A = A + <chain>` and `B = B + <chain>` ...
    //
    // and rewrites EACH ITERATION to:
    //
    //   while <cond>
    //       integer __da_N_atmark = _arena_scope_push()
    //       ... body with `A = A + <chain>` and `B = B + <chain>` intact ...
    //       _arena_scope_pop(__da_N_atmark)
    //
    // The CRITICAL difference from the single-accumulator rewrite: the final
    // `A = A + chunk` and `B = B + chunk` assignments in each branch stay
    // in place but are moved BEFORE the _arena_scope_pop. The pop reclaims
    // only the per-iteration intermediates (substrings, helper strings) that
    // accumulate on the host arena between the push and the pop.
    //
    // Wait — that's incorrect. If `A = A + chunk` is inside the scope, the
    // new `A` pointer (allocated by `string.concat`) is in the scope region
    // and gets reclaimed by the pop. The CORRECT shape is:
    //
    //   __da_N_atmark = _arena_scope_push()
    //   ... body, EXCEPT the outer-scope self-appends on A and B ...
    //   ... replace each `A = A + <chain>` with a local:
    //       string __da_N_chunkA = <chain>   (just the chain, not prefixed with A)
    //   ... replace each `B = B + <chain>` with a local:
    //       string __da_N_chunkB = <chain>
    //   _arena_scope_pop(__da_N_atmark)
    //   A = A + __da_N_chunkA
    //   B = B + __da_N_chunkB
    //
    // The chunk locals land IN the scope region and get reclaimed on pop;
    // the final `A + chunk_A` concat lands OUTSIDE the scope region and
    // survives. This matches the design doc §3.3.2 invariant.
    //
    // SIMPLIFICATION for robustness: rather than trying to split each
    // conditional branch's multiple appends into a single chunk per branch,
    // we only fire when the loop body has AT MOST one `A = A + chain` path
    // and AT MOST one `B = B + chain` path through any given if/else branch
    // (the "flat body" predicate). This avoids the thorny multi-append
    // coalescing needed for the LIVE branch's 3+ result appends. The
    // flat-body predicate conservatively rejects bodies that don't meet
    // this criterion, leaving them on the slow path. That's acceptable for
    // now — the dominant OOM cause is the triangular sum across N iterations,
    // not within one iteration.
    //
    // Disqualifiers:
    //   - The body contains early `return` or suspension points.
    //   - Either accumulator has reads outside the canonical self-append.
    //   - The total self-append count for either accumulator is > 1 when
    //     considering all branches jointly (conservative flat-body check).
    //   - The single-accumulator rewrite already fired on one of the decls
    //     (i.e. the decl was replaced by `string_builder_new`; we'd detect
    //     this via the function name in the initializer — but we simply
    //     verify `accumulator_decl_name` still returns the name, which fails
    //     on already-rewritten decls).
    //
    // This rewrite DOES NOT use string_builder_new/append/finalize. It only
    // injects _arena_scope_push/_arena_scope_pop calls. The accumulators
    // stay as ordinary strings — the push/pop just reduces the host arena
    // pressure by reclaiming per-iteration intermediates before the next
    // iteration allocates its own batch.
    // =========================================================================
}
