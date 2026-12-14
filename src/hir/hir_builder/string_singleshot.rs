//! String-accumulator rewrites #3 and #4: loop-free chained self-appends and
//! `return e1 + e2 + … + eN` become one string builder.

use super::*;
use crate::ast::Value;

impl HirBuilder {
    /// Single-shot (loop-free) accumulator rewrite. Catches the pattern
    ///
    ///   string acc = ""
    ///   acc = acc + e1 + e2 + ... + eN     [+ further chained appends]
    ///   <any non-write use of acc, or end of block>
    ///
    /// and rewrites it to
    ///
    ///   string __sb_M = string_builder_new()
    ///   __sb_M = string_builder_append(__sb_M, e1)
    ///   __sb_M = string_builder_append(__sb_M, e2)
    ///   ...
    ///   __sb_M = string_builder_append(__sb_M, eN)
    ///   string acc = string_builder_finalize(__sb_M)
    ///   <any non-write use of acc — unchanged because `acc` is rebound
    ///    by the finalize, so downstream readers see a normal string>
    ///
    /// This mirrors what javac/Kotlin/Go do for chained concatenation
    /// outside loops: turn N+1 separate allocations (N concat results,
    /// each stranded on the bump heap, plus the final acc) into one
    /// builder + N appends + one finalize.
    ///
    /// Why a separate pass from `rewrite_string_accumulator_loops`:
    /// the loop matcher requires a `while`/`for` to follow the decl
    /// and runs `try_match_accumulator_pair` which does loop-specific
    /// work (transient-scope wrap, conditional-helper routing). The
    /// single-shot case has none of that — no scope, no helpers, just
    /// a linear sequence of statements producing the final string. We
    /// deliberately do NOT thread the transient arena into this path:
    /// the StringBuilder lives in the function's frame and gets
    /// finalized into a normal __malloc-allocated string before any
    /// caller sees it. The intermediate fragments (`e1..eN`) are local
    /// temporaries the host reclaims on per-request `scope_pop`.
    ///
    /// Plugin emission shape this catches (canonical case for the
    /// outstanding /syntax + /tutorials OOM as of v0.30.378):
    /// `frame.ui` 2.12.x's expand_html_block emits exactly the
    /// chained-RHS shape above for every html: block, and the helpers
    /// it wraps (renderCard, tutorialCard, renderCodeWindow, etc.) get
    /// called from inside SSR loops in the page file. The single-shot
    /// rewrite turns each helper call from ~20 stranded main-heap
    /// allocations into 1.
    pub(super) fn rewrite_string_accumulator_singleshot(&mut self, stmts: &mut Vec<HirStatement>) {
        let mut i = 0;
        while i + 1 < stmts.len() {
            // Quick filter: this position must hold `string <name> = ""`.
            let Some(acc_name) = Self::accumulator_decl_name(&stmts[i]) else {
                i += 1;
                continue;
            };

            // Scan forward collecting consecutive chained-RHS self-appends.
            // Stop at the first statement that is NOT a self-append (a tail
            // use of `acc` is allowed but does not extend the chain).
            //
            // An intervening statement that reads `acc` outside the LHS slot
            // disqualifies the match — the rewrite invariant requires that
            // `acc` is never observed in its intermediate (pre-finalize)
            // shape, because between the new `__sb_M` decl and the inserted
            // `string acc = string_builder_finalize(__sb_M)` there is no
            // binding named `acc` at all.
            let mut last_append_idx: Option<usize> = None;
            let mut scan = i + 1;
            let mut window_disqualified = false;
            while scan < stmts.len() {
                if Self::stmt_is_chained_self_append(&stmts[scan], &acc_name) {
                    last_append_idx = Some(scan);
                    scan += 1;
                    continue;
                }
                // Not a self-append. Check that it doesn't write `acc`
                // in a disqualifying way. Reads, returns, and other
                // statements are allowed here — they just stop the
                // append window.
                //
                // NOTE: We deliberately do NOT use the full
                // `analyze_stmt_for_accumulator` here — that analyzer
                // treats `return acc` as a disqualifying "early return"
                // because it was designed for the loop case. In the
                // single-shot case, `return acc` is the canonical tail
                // use (every plugin-emitted html: block ends with
                // `return __html`) and must be allowed. The
                // `stmt_writes_acc` predicate only checks for writes.
                if Self::stmt_writes_acc(&stmts[scan], &acc_name) {
                    window_disqualified = true;
                    break;
                }
                // Tail use: end the append window, continue to tail-check.
                break;
            }

            let Some(last_append) = last_append_idx else {
                i += 1;
                continue;
            };

            if window_disqualified {
                i = scan + 1;
                continue;
            }

            // Now verify the rest of the block (after the last append) does
            // not contain a non-canonical write to `acc`. Tail reads are
            // fine (they see the post-finalize string). Tail writes would
            // observe the pre-rewrite shape and break.
            //
            // The rewrite inserts `string acc = string_builder_finalize(__sb)`
            // right after the appends, so all downstream readers see a
            // normal string. We disqualify only on tail writes to `acc`
            // that are not themselves chained-self-appends.
            let mut tail_write_violation = false;
            for stmt in &stmts[last_append + 1..] {
                if Self::stmt_writes_acc(stmt, &acc_name) {
                    tail_write_violation = true;
                    break;
                }
            }
            if tail_write_violation {
                i += 1;
                continue;
            }

            // Commit. Allocate a fresh builder name.
            let sb_name = format!("__sb_{}", self.string_builder_counter);
            let tmark_name = format!("__sb_{}_tmark", self.string_builder_counter);
            self.string_builder_counter += 1;
            // Extract the initial literal from the decl. `accumulator_decl_name`
            // already verified `stmts[i]` is `string <acc> = <string literal>`, so
            // pattern-matching the initializer is guaranteed to succeed.
            let (decl_loc, init_literal) = match &stmts[i] {
                HirStatement::VariableDeclaration {
                    location,
                    initializer:
                        Some(HirExpression::Literal {
                            value: Value::String(s),
                            ..
                        }),
                    ..
                } => (location.clone(), s.clone()),
                _ => {
                    unreachable!("accumulator_decl_name pre-validated this is VariableDeclaration with string-literal initializer")
                }
            };

            // Build the replacement statements. The singleshot rewrite routes
            // the builder through the transient arena (via the `_transient`
            // variants of new/append and the `_to_main` finalize) so that per-
            // call helpers matching this shape (e.g. `render()` returning an
            // html:-block) don't strand their ~500 bytes of doubling growth
            // stages on the main heap on every invocation. Closes
            // SSR-LOOP-CLASS-METHOD-HTMLBLOCK-TRAP (fp `5f77eb36`) and
            // SSR-TUTORIALS-WASM-TRAP-PARTIAL-FIX-334 (fp `4c06a901`).
            //
            //   - tmark_decl:       `integer __sb_M_tmark = transient_scope_enter()`
            //   - decl_replacement: `string __sb_M = string_builder_new_transient()`
            //   - seed_append (optional): `__sb_M = string_builder_append_transient(__sb_M, "<init_literal>")`
            //     emitted only when the original decl had a non-empty literal
            //     initializer (e.g. `string src = "L0\n"`). Without this seed
            //     the initial content is silently dropped — same shape as
            //     the loop-version fix (CODEGEN-STRING-ACCUM-NON-EMPTY-INIT-LEAK,
            //     fingerprint 6fca1073d4bd). Also resolves
            //     SEM007-PLUGIN-EMITTED-FSTR-PARAMS-UNRESOLVED (fp da29eb806cc8).
            //   - flattened appends:   one statement per fragment, replacing
            //                          the N chained self-append statements
            //   - finalize_decl:    `string acc = string_builder_finalize_to_main(__sb_M)`
            //                       — memcpys the finalized bytes into a fresh
            //                       main-heap alloc so the returned pointer
            //                       survives the upcoming scope_exit.
            //   - tmark_exit:       `transient_scope_exit(__sb_M_tmark)` —
            //                       reclaims every builder growth stage +
            //                       any transient body-local strings allocated
            //                       during append-fragment evaluation.
            let tmark_decl = HirStatement::VariableDeclaration {
                name: tmark_name.clone(),
                var_type: HirType::Integer32,
                initializer: Some(HirExpression::Call {
                    function: "transient_scope_enter".to_string(),
                    arguments: vec![],
                    location: decl_loc.clone(),
                }),
                is_mutable: false,
                location: decl_loc.clone(),
            };
            let decl_replacement = HirStatement::VariableDeclaration {
                name: sb_name.clone(),
                var_type: HirType::String,
                initializer: Some(HirExpression::Call {
                    function: "string_builder_new_transient".to_string(),
                    arguments: vec![],
                    location: decl_loc.clone(),
                }),
                is_mutable: true,
                location: decl_loc.clone(),
            };
            let seed_append = if init_literal.is_empty() {
                None
            } else {
                Some(HirStatement::Assignment {
                    target: HirLValue::Variable {
                        name: sb_name.clone(),
                        location: decl_loc.clone(),
                    },
                    value: HirExpression::Call {
                        function: "string_builder_append_transient".to_string(),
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
            let finalize_decl = HirStatement::VariableDeclaration {
                name: acc_name.clone(),
                var_type: HirType::String,
                initializer: Some(HirExpression::Call {
                    function: "string_builder_finalize_to_main".to_string(),
                    arguments: vec![HirExpression::Variable {
                        name: sb_name.clone(),
                        location: decl_loc.clone(),
                    }],
                    location: decl_loc.clone(),
                }),
                is_mutable: true,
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

            // Drain the chained self-append window (i+1..=last_append) and
            // flatten each into per-fragment
            // `__sb = string_builder_append_transient(__sb, eK)` statements
            // via the existing `rewrite_self_append_collect` machinery.
            let mut flattened_appends: Vec<HirStatement> = Vec::new();
            let mut per_call_wrap_counter: usize = 0;
            let drained: Vec<HirStatement> = stmts.drain(i + 1..=last_append).collect();
            for stmt in drained {
                Self::rewrite_self_append_collect(
                    stmt,
                    &acc_name,
                    &sb_name,
                    "string_builder_append_transient",
                    &mut per_call_wrap_counter,
                    &mut flattened_appends,
                );
            }

            // Splice in the rewrite output:
            //   - replace stmts[i] with tmark_decl (the enter)
            //   - insert decl_replacement + (seed_append?) + flattened_appends
            //     + finalize_decl + tmark_exit right after it
            stmts[i] = tmark_decl;
            let mut to_insert: Vec<HirStatement> = Vec::new();
            to_insert.push(decl_replacement);
            if let Some(seed) = seed_append {
                to_insert.push(seed);
            }
            to_insert.extend(flattened_appends);
            to_insert.push(finalize_decl);
            to_insert.push(tmark_exit);
            let new_segment_len = to_insert.len();
            stmts.splice(i + 1..i + 1, to_insert);
            // Resume scanning after the newly inserted scope_exit.
            // i (tmark_decl) + 1 + new_segment_len = next index
            i = i + 1 + new_segment_len;
        }
    }

    /// Return-concat rewrite (STATE C fix, fingerprint
    /// CODEGEN-CONCAT-CHAIN-IN-RETURN-NOT-REWRITTEN #1f824643b07b).
    ///
    /// Catches:
    ///
    /// ```text
    /// return (e1 + e2 + ... + eN)     // N >= 3 operands
    /// ```
    ///
    /// where the chain is a `BinaryOp::Add` / `StringConcat` left-fold and
    /// at least one leaf is a string literal (so we can prove it's a
    /// string chain and not integer addition). Rewrites the return to:
    ///
    /// ```text
    /// string __sb_N = string_builder_new()
    /// __sb_N = string_builder_append(__sb_N, e1)
    /// __sb_N = string_builder_append(__sb_N, e2)
    /// ...
    /// __sb_N = string_builder_append(__sb_N, eN)
    /// return string_builder_finalize(__sb_N)
    /// ```
    ///
    /// Why: without this rewrite, the emitted chain becomes N-1 back-to-
    /// back `string.concat` calls. Each intermediate concat allocates a
    /// new bump-heap block whose size is the sum of the two operands. For
    /// a chain of length N producing a final string of L bytes, the
    /// intermediates strand O(N × L) bytes on the main heap. Called from
    /// inside an SSR loop with ~3000 iterations, this blows past the
    /// 32 MB Standard tier cap and traps at `out of bounds memory access`.
    ///
    /// Safety: the builder lives in the function's frame. `finalize` runs
    /// before any caller sees the return value, so what the caller
    /// receives is a normal `__malloc`-allocated string. The intermediate
    /// operand strings are local temporaries the host reclaims on the
    /// per-request `scope_pop`. Same invariants as `rewrite_string_
    /// accumulator_singleshot` — this is just the accumulator-less
    /// entry point into the same emission shape.
    ///
    /// Threshold: only rewrite when the chain has >= 3 operands
    /// (i.e. >= 2 `+` operators). At chain length 2 the naive path (one
    /// concat call) is already optimal and the rewrite would pessimize.
    ///
    /// Recursion: descends into `If`, `While`, `For` bodies so nested
    /// returns are caught too.
    pub(super) fn rewrite_return_concat_chain_to_singleshot_builder(
        &mut self,
        stmts: &mut Vec<HirStatement>,
    ) {
        for stmt in stmts.iter_mut() {
            // Descend into nested blocks first so inner returns get rewritten
            // before we mutate the enclosing statement (avoids re-visiting).
            match stmt {
                HirStatement::If {
                    then_branch,
                    else_branch,
                    ..
                } => {
                    self.rewrite_return_concat_chain_to_singleshot_builder(
                        &mut then_branch.statements,
                    );
                    if let Some(eb) = else_branch {
                        self.rewrite_return_concat_chain_to_singleshot_builder(&mut eb.statements);
                    }
                }
                HirStatement::While { body, .. } | HirStatement::For { body, .. } => {
                    self.rewrite_return_concat_chain_to_singleshot_builder(&mut body.statements);
                }
                _ => {}
            }
        }

        // Now handle Return statements at THIS level. Two-pass because a
        // rewrite expands a single Return into (1 + N + 1) statements
        // (decl + N appends + return-of-finalize), and we want them
        // spliced back into the same block position.
        let mut i = 0;
        while i < stmts.len() {
            let should_rewrite = matches!(
                &stmts[i],
                HirStatement::Return { value: Some(expr), .. }
                    if Self::should_rewrite_return_chain(expr)
            );
            if !should_rewrite {
                i += 1;
                continue;
            }

            // Extract the chain fragments in source order.
            let HirStatement::Return {
                value: Some(chain),
                location,
            } = stmts.remove(i)
            else {
                unreachable!("just checked matches! above");
            };

            let fragments = Self::flatten_concat_chain_fragments(chain);
            debug_assert!(
                fragments.len() >= 3,
                "should_rewrite_return_chain guarantees >= 3 operands"
            );

            // Allocate a fresh builder name and build the replacement sequence.
            let sb_name = format!("__sb_{}", self.string_builder_counter);
            self.string_builder_counter += 1;

            let mut inserted: Vec<HirStatement> = Vec::with_capacity(fragments.len() + 2);
            // string __sb_N = string_builder_new()
            inserted.push(HirStatement::VariableDeclaration {
                name: sb_name.clone(),
                var_type: HirType::String,
                initializer: Some(HirExpression::Call {
                    function: "string_builder_new".to_string(),
                    arguments: vec![],
                    location: location.clone(),
                }),
                is_mutable: true,
                location: location.clone(),
            });
            // One assignment per fragment.
            for frag in fragments {
                inserted.push(HirStatement::Assignment {
                    target: HirLValue::Variable {
                        name: sb_name.clone(),
                        location: location.clone(),
                    },
                    value: HirExpression::Call {
                        function: "string_builder_append".to_string(),
                        arguments: vec![
                            HirExpression::Variable {
                                name: sb_name.clone(),
                                location: location.clone(),
                            },
                            frag,
                        ],
                        location: location.clone(),
                    },
                    location: location.clone(),
                });
            }
            // return string_builder_finalize(__sb_N)
            inserted.push(HirStatement::Return {
                value: Some(HirExpression::Call {
                    function: "string_builder_finalize".to_string(),
                    arguments: vec![HirExpression::Variable {
                        name: sb_name.clone(),
                        location: location.clone(),
                    }],
                    location: location.clone(),
                }),
                location: location.clone(),
            });

            let inserted_len = inserted.len();
            stmts.splice(i..i, inserted);
            // Skip past the newly inserted statements (all are safe;
            // the final Return has no chain to re-rewrite).
            i += inserted_len;
        }
    }

    /// Predicate for `rewrite_return_concat_chain_to_singleshot_builder`:
    /// is this expression a left-folded chain of `+` / `StringConcat`
    /// with at least 3 operands AND at least one string-literal leaf?
    ///
    /// The literal-leaf requirement mirrors `is_provably_string_concat_chain`
    /// — it's the cheapest way to prove the chain is string-typed without
    /// consulting the typechecker (which hasn't run yet at HIR-build time).
    /// A rewrite of an integer chain into `string_builder_*` calls would
    /// produce SEM001 type errors, so false positives here are a
    /// correctness bug.
    pub(super) fn should_rewrite_return_chain(expr: &HirExpression) -> bool {
        if !Self::is_string_concat_chain(expr) {
            return false;
        }
        if !Self::chain_contains_string_literal_leaf(expr) {
            return false;
        }
        // The chain is split into one append per operand, which is only
        // equivalent when every `+` on the spine is a string concatenation.
        if !Self::chain_decomposes_safely(expr) {
            return false;
        }
        // Count operands: at least 3 means at least 2 `+` operators.
        Self::count_chain_operands(expr) >= 3
    }

    /// True when splitting the `+` chain `expr` into one operation per
    /// operand preserves its meaning. Every `+` node on the left spine must
    /// be provably a string concatenation (it contains a string literal
    /// leaf, or is an explicit `StringConcat`); otherwise a spine node such
    /// as `i + 10` in `i + 10 + " items"` is integer addition and must stay
    /// one operand. A right operand that is itself a `+` node must be
    /// provably a string for the same reason (`"Sum: " + (a + b) + "!"`
    /// keeps `(a + b)` as an integer sum). Right operands are never split.
    pub(super) fn chain_decomposes_safely(expr: &HirExpression) -> bool {
        let is_concat_node = |e: &HirExpression| {
            matches!(
                e,
                HirExpression::BinaryOp {
                    op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                    ..
                }
            )
        };
        let provably_string = |e: &HirExpression| {
            matches!(
                e,
                HirExpression::BinaryOp {
                    op: HirBinaryOp::StringConcat,
                    ..
                }
            ) || Self::chain_contains_string_literal_leaf(e)
        };
        let mut cur = expr;
        while let HirExpression::BinaryOp {
            left, op, right, ..
        } = cur
        {
            if !matches!(op, HirBinaryOp::Add | HirBinaryOp::StringConcat) {
                break;
            }
            if !provably_string(cur) {
                return false;
            }
            if is_concat_node(right) && !provably_string(right) {
                return false;
            }
            cur = left.as_ref();
        }
        true
    }

    /// Count the operand leaves of a left-folded `+` / `StringConcat`
    /// chain. Non-chain expressions count as 1 (a single leaf).
    pub(super) fn count_chain_operands(expr: &HirExpression) -> usize {
        match expr {
            HirExpression::BinaryOp {
                left,
                op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                right,
                ..
            } => {
                // A left-fold `((a + b) + c) + d` has one RHS per node;
                // the leftmost leaf is the base. Recurse on `left` only: a
                // bracketed right operand is one operand (see
                // `flatten_concat_chain_fragments`).
                let _ = right;
                Self::count_chain_operands(left) + 1
            }
            _ => 1,
        }
    }

    /// Walk a left-folded `+` / `StringConcat` chain and collect the
    /// leaves in source order. `((a + b) + c) + d` yields `[a, b, c, d]`.
    /// Non-chain inputs are returned as a single-element vector.
    ///
    /// Consumes the input to avoid a clone of what may be a very large
    /// tree of expressions.
    pub(super) fn flatten_concat_chain_fragments(expr: HirExpression) -> Vec<HirExpression> {
        // Walk down the left spine collecting each node's right operand
        // (kept whole: a bracketed `(a + b)` is a single operand), then
        // append the leftmost leaf and reverse into source order.
        let mut rights: Vec<HirExpression> = Vec::new();
        let mut cur = expr;
        loop {
            match cur {
                HirExpression::BinaryOp {
                    left,
                    op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                    right,
                    ..
                } => {
                    rights.push(*right);
                    cur = *left;
                }
                other => {
                    let mut out = vec![other];
                    out.extend(rights.into_iter().rev());
                    return out;
                }
            }
        }
    }
}
