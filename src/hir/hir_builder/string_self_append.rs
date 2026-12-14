//! Finding self-appends (`a = a + …`) in a loop body and rewriting them to
//! string-builder appends.

use super::*;
use crate::ast::SourceLocation;

impl HirBuilder {
    /// Walk every statement and every expression in the block, accumulating
    /// info about how `acc_name` is touched.
    pub(super) fn analyze_block_for_accumulator(
        block: &HirBlock,
        acc_name: &str,
        out: &mut AccumulatorAnalysis,
    ) {
        for stmt in &block.statements {
            Self::analyze_stmt_for_accumulator(stmt, acc_name, out);
            if out.disqualified {
                return;
            }
        }
    }

    pub(super) fn analyze_stmt_for_accumulator(
        stmt: &HirStatement,
        acc_name: &str,
        out: &mut AccumulatorAnalysis,
    ) {
        match stmt {
            HirStatement::Assignment { target, value, .. } => {
                // Is this the canonical self-append?
                let HirLValue::Variable { name: lhs_name, .. } = target else {
                    // Field/index assignment — recurse into LHS object/index expressions.
                    Self::analyze_lvalue_for_accumulator(target, acc_name, out);
                    Self::analyze_expr_for_accumulator(value, acc_name, out);
                    return;
                };
                // Single-RHS form: `acc = acc + e`.
                // Chained-RHS form: `acc = acc + e1 + e2 + … + eN` which parses
                // as `((acc + e1) + e2) + … + eN`. The leftmost atom of the
                // left-spine must be `Variable(acc)`; no intermediate node may
                // read `acc` in its right operand.
                let is_chained_self_append = Self::is_chained_self_append(value, acc_name);
                if is_chained_self_append {
                    // Every right operand of the left-spine must not read `acc`.
                    let mut rhs_out = AccumulatorAnalysis::default();
                    Self::analyze_chain_right_operands_for_accumulator(
                        value,
                        acc_name,
                        &mut rhs_out,
                    );
                    if rhs_out.reads > 0 || rhs_out.disqualified {
                        // e.g. `acc = acc + acc + x` — a chain RHS reads acc.
                        out.disqualified = true;
                        return;
                    }
                    out.self_appends += 1;
                } else if lhs_name == acc_name {
                    // Some other write to acc (e.g. `acc = "literal"` or
                    // `acc = other + acc` prepend). Disqualified.
                    out.disqualified = true;
                } else {
                    // Unrelated assignment — but its RHS might still read acc.
                    Self::analyze_expr_for_accumulator(value, acc_name, out);
                }
            }
            HirStatement::VariableDeclaration { initializer, .. } => {
                if let Some(init) = initializer {
                    Self::analyze_expr_for_accumulator(init, acc_name, out);
                }
            }
            HirStatement::Expression { expression, .. } => {
                Self::analyze_expr_for_accumulator(expression, acc_name, out);
            }
            HirStatement::Print { expression, .. } => {
                Self::analyze_expr_for_accumulator(expression, acc_name, out);
            }
            HirStatement::Return { value, .. } => {
                // An early return inside the loop body is an escape — even if
                // it doesn't reference `acc` directly, the user might
                // depend on `acc` having been observable. Bail.
                out.disqualified = true;
                if let Some(v) = value {
                    Self::analyze_expr_for_accumulator(v, acc_name, out);
                }
            }
            HirStatement::If {
                condition,
                then_branch,
                else_branch,
                ..
            } => {
                Self::analyze_expr_for_accumulator(condition, acc_name, out);
                Self::analyze_block_for_accumulator(then_branch, acc_name, out);
                if let Some(else_b) = else_branch {
                    Self::analyze_block_for_accumulator(else_b, acc_name, out);
                }
            }
            HirStatement::While {
                condition, body, ..
            } => {
                Self::analyze_expr_for_accumulator(condition, acc_name, out);
                Self::analyze_block_for_accumulator(body, acc_name, out);
            }
            HirStatement::For { iterable, body, .. } => {
                Self::analyze_expr_for_accumulator(iterable, acc_name, out);
                Self::analyze_block_for_accumulator(body, acc_name, out);
            }
            HirStatement::Break { .. } => {
                // A break leaves the builder in a state where the rebound
                // `acc = finalize(...)` after the loop would still execute,
                // but mixing partial state with the original semantics is
                // risky enough to bail on. Most break-using loops are not
                // simple accumulators anyway.
                out.disqualified = true;
            }
            HirStatement::Continue { .. } => {
                // Continue is fine — it just skips the remainder of this
                // iteration. No bail needed.
            }
            HirStatement::LaterAssignment { expression, .. }
            | HirStatement::Background { expression, .. } => {
                // Suspension points could observe `acc` from elsewhere.
                out.disqualified = true;
                Self::analyze_expr_for_accumulator(expression, acc_name, out);
            }
            HirStatement::Require { condition, .. } | HirStatement::Ensure { condition, .. } => {
                Self::analyze_expr_for_accumulator(condition, acc_name, out);
            }
        }
    }

    /// True when `expr` is a left-folded chain of `+`/`StringConcat` whose
    /// leftmost atom is `Variable(acc_name)`. Examples that return true:
    ///   `acc + e`                       (depth 1, single-RHS)
    ///   `(acc + e1) + e2`               (depth 2)
    ///   `((acc + e1) + e2) + e3`        (depth 3, three-fragment chain)
    /// Returns false if the leftmost atom is anything else, or if any node
    /// uses a non-concatenating operator.
    pub(super) fn is_chained_self_append(expr: &HirExpression, acc_name: &str) -> bool {
        let mut cur = expr;
        loop {
            match cur {
                HirExpression::BinaryOp {
                    left,
                    op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                    ..
                } => {
                    cur = left.as_ref();
                }
                HirExpression::Variable { name, .. } => return name == acc_name,
                _ => return false,
            }
        }
    }

    /// Walk the right operands of a left-folded `+` chain rooted at `expr`
    /// (whose leftmost atom is `acc_name`) and accumulate reads/disqualifiers.
    /// Called by `analyze_stmt_for_accumulator` to verify the chain's RHS
    /// fragments don't read `acc` (which would break the rewrite invariant).
    pub(super) fn analyze_chain_right_operands_for_accumulator(
        expr: &HirExpression,
        acc_name: &str,
        out: &mut AccumulatorAnalysis,
    ) {
        let mut cur = expr;
        loop {
            match cur {
                HirExpression::BinaryOp {
                    left,
                    op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                    right,
                    ..
                } => {
                    Self::analyze_expr_for_accumulator(right, acc_name, out);
                    if out.disqualified {
                        return;
                    }
                    cur = left.as_ref();
                }
                _ => return,
            }
        }
    }

    pub(super) fn analyze_lvalue_for_accumulator(
        lvalue: &HirLValue,
        acc_name: &str,
        out: &mut AccumulatorAnalysis,
    ) {
        match lvalue {
            HirLValue::Variable { .. } => {
                // Handled by the caller (this is for non-Variable lvalues only).
            }
            HirLValue::FieldAccess { object, .. } => {
                Self::analyze_expr_for_accumulator(object, acc_name, out);
            }
            HirLValue::Index { array, index, .. } => {
                Self::analyze_expr_for_accumulator(array, acc_name, out);
                Self::analyze_expr_for_accumulator(index, acc_name, out);
            }
        }
    }

    pub(super) fn analyze_expr_for_accumulator(
        expr: &HirExpression,
        acc_name: &str,
        out: &mut AccumulatorAnalysis,
    ) {
        match expr {
            HirExpression::Variable { name, .. } => {
                if name == acc_name {
                    out.reads += 1;
                }
            }
            HirExpression::Literal { .. } => {}
            HirExpression::BinaryOp { left, right, .. } => {
                Self::analyze_expr_for_accumulator(left, acc_name, out);
                Self::analyze_expr_for_accumulator(right, acc_name, out);
            }
            HirExpression::UnaryOp { operand, .. } => {
                Self::analyze_expr_for_accumulator(operand, acc_name, out);
            }
            HirExpression::Call { arguments, .. } => {
                for arg in arguments {
                    Self::analyze_expr_for_accumulator(arg, acc_name, out);
                }
            }
            HirExpression::MethodCall {
                receiver,
                arguments,
                ..
            } => {
                Self::analyze_expr_for_accumulator(receiver, acc_name, out);
                for arg in arguments {
                    Self::analyze_expr_for_accumulator(arg, acc_name, out);
                }
            }
            HirExpression::FieldAccess { object, .. } => {
                Self::analyze_expr_for_accumulator(object, acc_name, out);
            }
            HirExpression::Index { array, index, .. } => {
                Self::analyze_expr_for_accumulator(array, acc_name, out);
                Self::analyze_expr_for_accumulator(index, acc_name, out);
            }
            HirExpression::Array { elements, .. } => {
                for e in elements {
                    Self::analyze_expr_for_accumulator(e, acc_name, out);
                }
            }
            HirExpression::Constructor { arguments, .. } => {
                for arg in arguments {
                    Self::analyze_expr_for_accumulator(arg, acc_name, out);
                }
            }
            HirExpression::Cast { expression, .. } => {
                Self::analyze_expr_for_accumulator(expression, acc_name, out);
            }
            HirExpression::NamespaceCall { arguments, .. } => {
                for arg in arguments {
                    Self::analyze_expr_for_accumulator(arg, acc_name, out);
                }
            }
            HirExpression::StaticMethodCall { arguments, .. } => {
                for arg in arguments {
                    Self::analyze_expr_for_accumulator(arg, acc_name, out);
                }
            }
            HirExpression::OnError {
                expression,
                fallback,
                ..
            } => {
                Self::analyze_expr_for_accumulator(expression, acc_name, out);
                Self::analyze_expr_for_accumulator(fallback, acc_name, out);
            }
            HirExpression::Conditional {
                condition,
                then_expr,
                else_expr,
                ..
            } => {
                Self::analyze_expr_for_accumulator(condition, acc_name, out);
                Self::analyze_expr_for_accumulator(then_expr, acc_name, out);
                Self::analyze_expr_for_accumulator(else_expr, acc_name, out);
            }
            HirExpression::BaseCall { arguments, .. } => {
                for arg in arguments {
                    Self::analyze_expr_for_accumulator(arg, acc_name, out);
                }
            }
            HirExpression::Range {
                start, end, step, ..
            } => {
                Self::analyze_expr_for_accumulator(start, acc_name, out);
                Self::analyze_expr_for_accumulator(end, acc_name, out);
                if let Some(s) = step {
                    Self::analyze_expr_for_accumulator(s, acc_name, out);
                }
            }
            HirExpression::ObjectLiteral { fields, .. } => {
                for (_, value) in fields {
                    Self::analyze_expr_for_accumulator(value, acc_name, out);
                }
            }
        }
    }

    /// After analysis confirms the body is rewritable, walk it again to
    /// replace the single canonical self-append statement.
    ///
    /// `append_fn` selects the builder-append helper to emit:
    ///   * `"string_builder_append"` — main-heap builder, used by the loop
    ///     rewrite where the builder must survive across iterations.
    ///   * `"string_builder_append_transient"` — transient-arena builder,
    ///     used by the singleshot rewrite where the builder is bracketed
    ///     by a `__transient_scope_enter` / `__transient_scope_exit` pair
    ///     inside a single function body. The final string is memcpy'd to
    ///     the main heap via `__string_builder_finalize_to_main` before
    ///     the scope exit.
    pub(super) fn rewrite_self_append_in_block(
        block: &mut HirBlock,
        acc_name: &str,
        sb_name: &str,
        append_fn: &str,
        per_call_wrap_counter: &mut usize,
    ) {
        // Two-pass walk because chained-RHS rewrites turn a single
        // assignment into N sequential statements. Pass 1 transforms each
        // statement *in place* into a possibly-Vec-valued replacement;
        // Pass 2 flattens the Vec back into the block.
        let mut new_stmts: Vec<HirStatement> = Vec::with_capacity(block.statements.len());
        for stmt in std::mem::take(&mut block.statements).into_iter() {
            Self::rewrite_self_append_collect(
                stmt,
                acc_name,
                sb_name,
                append_fn,
                per_call_wrap_counter,
                &mut new_stmts,
            );
        }
        block.statements = new_stmts;
    }

    /// Lower one input statement into 1+ output statements, appending them
    /// to `out`. The chained-RHS case is the only one that produces more
    /// than one output: `acc = acc + e1 + e2 + e3` becomes three
    /// `sb = <append_fn>(sb, eK)` statements in source order.
    ///
    /// See `rewrite_self_append_in_block` for the meaning of `append_fn`.
    pub(super) fn rewrite_self_append_collect(
        stmt: HirStatement,
        acc_name: &str,
        sb_name: &str,
        append_fn: &str,
        per_call_wrap_counter: &mut usize,
        out: &mut Vec<HirStatement>,
    ) {
        match stmt {
            HirStatement::Assignment {
                target: HirLValue::Variable { name: lhs_name, .. },
                value,
                location,
            } if lhs_name == acc_name && Self::is_chained_self_append(&value, acc_name) => {
                // Flatten the left-folded chain into source-order RHS
                // fragments. For `((acc + e1) + e2) + e3`, the walk yields
                // `[e3, e2, e1]` (because we descend `left` while
                // collecting `right`), so we reverse before emitting.
                let mut fragments: Vec<HirExpression> = Vec::new();
                let mut cur = value;
                while let HirExpression::BinaryOp {
                    left,
                    op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                    right,
                    ..
                } = cur
                {
                    fragments.push(*right);
                    cur = *left;
                }
                fragments.reverse();

                for frag in fragments {
                    Self::emit_append_maybe_wrapped(
                        frag,
                        sb_name,
                        append_fn,
                        &location,
                        per_call_wrap_counter,
                        out,
                    );
                }
            }
            HirStatement::Assignment { .. } => {
                // Other assignments — including non-Variable lvalues — are not
                // the canonical self-append. The accumulator analysis pass has
                // already verified `acc_name` is not touched here.
                out.push(stmt);
            }
            HirStatement::If {
                condition,
                mut then_branch,
                mut else_branch,
                location,
            } => {
                Self::rewrite_self_append_in_block(
                    &mut then_branch,
                    acc_name,
                    sb_name,
                    append_fn,
                    per_call_wrap_counter,
                );
                if let Some(eb) = else_branch.as_mut() {
                    Self::rewrite_self_append_in_block(
                        eb,
                        acc_name,
                        sb_name,
                        append_fn,
                        per_call_wrap_counter,
                    );
                }
                out.push(HirStatement::If {
                    condition,
                    then_branch,
                    else_branch,
                    location,
                });
            }
            HirStatement::While {
                condition,
                mut body,
                location,
            } => {
                Self::rewrite_self_append_in_block(
                    &mut body,
                    acc_name,
                    sb_name,
                    append_fn,
                    per_call_wrap_counter,
                );
                out.push(HirStatement::While {
                    condition,
                    body,
                    location,
                });
            }
            HirStatement::For {
                variable,
                iterable,
                mut body,
                location,
            } => {
                Self::rewrite_self_append_in_block(
                    &mut body,
                    acc_name,
                    sb_name,
                    append_fn,
                    per_call_wrap_counter,
                );
                out.push(HirStatement::For {
                    variable,
                    iterable,
                    body,
                    location,
                });
            }
            other => out.push(other),
        }
    }

    /// Emit the `sb = string_builder_append(sb, frag)` statement for one
    /// fragment of a self-append RHS, optionally wrapping the fragment in a
    /// per-call `scope_push` / `scope_pop_keeping` pair so any intra-call
    /// main-heap allocations (typically the callee's own string_builder
    /// growth stages) are reclaimed before the next iteration runs.
    ///
    /// Wrapping is applied when `frag` is a call-like expression that could
    /// allocate on the main heap while producing a Clean string:
    ///   - `MethodCall` — e.g. `r.render()`, `x.toString()`
    ///   - `Call` — e.g. `buildChunk(i)`, EXCEPT for known non-allocating
    ///     or already-lifetime-managed builtins (`string_builder_*`,
    ///     `string_concat_transient`, `scope_*`, `__transient_scope_*`,
    ///     `_arena_scope_*`, `carryover_copy`). Wrapping any of those would
    ///     be a no-op at best and a double-free / lifetime-collision at
    ///     worst.
    ///
    /// Non-call fragments (`Literal`, `Variable`, `BinaryOp`, etc.) are
    /// emitted directly with no wrap — they don't allocate a returned
    /// string that could pin intermediates on the main heap.
    ///
    /// The wrap shape emitted:
    ///   ```clean
    ///   integer __sb_N_ppmark_K = scope_push()
    ///   string  __sb_N_ptmp_K   = <frag>
    ///   __sb_N_ptmp_K = scope_pop_keeping(__sb_N_ppmark_K, __sb_N_ptmp_K)
    ///   __sb_N = string_builder_append(__sb_N, __sb_N_ptmp_K)
    ///   ```
    /// `scope_pop_keeping` copies the returned string below the mark and
    /// resets `__heap_ptr` past it — every allocation `<frag>` made after
    /// the push (builder growth stages, per-call helper temps) is
    /// reclaimed, and only the final string bytes survive. The rebind of
    /// `__tmp` is required because the original pointer is stale after the
    /// pop (see `native_stdlib::memory::gen_scope_pop_keeping`).
    ///
    /// **Ordering invariant:** the pop MUST happen BEFORE the
    /// `string_builder_append`. If the append runs first and triggers the
    /// builder's doubling-and-relocate path, the reallocated builder
    /// region sits above the mark. The subsequent `scope_pop_keeping`
    /// would then reset `__heap_ptr` back below that region, leaving
    /// `__sb_N` pointing at soon-to-be-overwritten memory. Popping first
    /// puts `__tmp` at the mark; the append then relocates the builder
    /// (if needed) above the pop's final `__heap_ptr`, which is stable.
    ///
    /// Resolves SSR-METHOD-CALL-IN-ACCUM-LEAKS-INTRA-METHOD-STAGES
    /// (fingerprint 0e49479a7e76) — refinement of #8c113611781e. The outer
    /// `mem_scope_mark` wrap in `try_match_accumulator_pair` already
    /// reclaims per-iter allocations declared OUTSIDE any call, but the
    /// intra-method builder growth stages of `r.render()` remain live on
    /// the main heap until end-of-loop. On the reported 12-iteration SSR
    /// payload that pushed peak main-heap past the server's 128 MB cap.
    pub(super) fn emit_append_maybe_wrapped(
        frag: HirExpression,
        sb_name: &str,
        append_fn: &str,
        location: &SourceLocation,
        per_call_wrap_counter: &mut usize,
        out: &mut Vec<HirStatement>,
    ) {
        if !Self::fragment_should_be_scope_wrapped(&frag) {
            out.push(HirStatement::Assignment {
                target: HirLValue::Variable {
                    name: sb_name.to_string(),
                    location: location.clone(),
                },
                value: HirExpression::Call {
                    function: append_fn.to_string(),
                    arguments: vec![
                        HirExpression::Variable {
                            name: sb_name.to_string(),
                            location: location.clone(),
                        },
                        frag,
                    ],
                    location: location.clone(),
                },
                location: location.clone(),
            });
            return;
        }

        let k = *per_call_wrap_counter;
        *per_call_wrap_counter += 1;
        let mark_name = format!("{}_ppmark_{}", sb_name, k);
        let tmp_name = format!("{}_ptmp_{}", sb_name, k);

        // integer <mark> = scope_push()
        out.push(HirStatement::VariableDeclaration {
            name: mark_name.clone(),
            var_type: HirType::Integer32,
            initializer: Some(HirExpression::Call {
                function: "scope_push".to_string(),
                arguments: vec![],
                location: location.clone(),
            }),
            is_mutable: false,
            location: location.clone(),
        });

        // string <tmp> = <frag>
        out.push(HirStatement::VariableDeclaration {
            name: tmp_name.clone(),
            var_type: HirType::String,
            initializer: Some(frag),
            is_mutable: true,
            location: location.clone(),
        });

        // <tmp> = scope_pop_keeping(<mark>, <tmp>)
        //
        // MUST run before the append. See the ordering-invariant note in
        // this fn's doc comment.
        out.push(HirStatement::Assignment {
            target: HirLValue::Variable {
                name: tmp_name.clone(),
                location: location.clone(),
            },
            value: HirExpression::Call {
                function: "scope_pop_keeping".to_string(),
                arguments: vec![
                    HirExpression::Variable {
                        name: mark_name.clone(),
                        location: location.clone(),
                    },
                    HirExpression::Variable {
                        name: tmp_name.clone(),
                        location: location.clone(),
                    },
                ],
                location: location.clone(),
            },
            location: location.clone(),
        });

        // sb = string_builder_append(sb, <tmp>)
        out.push(HirStatement::Assignment {
            target: HirLValue::Variable {
                name: sb_name.to_string(),
                location: location.clone(),
            },
            value: HirExpression::Call {
                function: append_fn.to_string(),
                arguments: vec![
                    HirExpression::Variable {
                        name: sb_name.to_string(),
                        location: location.clone(),
                    },
                    HirExpression::Variable {
                        name: tmp_name.clone(),
                        location: location.clone(),
                    },
                ],
                location: location.clone(),
            },
            location: location.clone(),
        });
    }
}
