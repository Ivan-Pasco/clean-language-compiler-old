//! Per-iteration helper concatenations into the transient arena
//! (`native_stdlib::transient_arena`), and the string-concat-chain
//! predicates the rewrites share.

use super::*;
use crate::ast::SourceLocation;
use crate::ast::{ListBehavior, Value};

impl HirBuilder {
    /// Walk `block` (descending into nested blocks). For every
    /// `Assignment` whose LHS variable is in `body_local_string_names`
    /// and whose RHS is a `BinaryOp::Add` / `StringConcat` chain,
    /// rewrite the chain into a left-folded sequence of
    /// `Call { function: "string_concat_transient", arguments: [acc, frag] }`
    /// expressions. The result is allocated through `__transient_alloc`
    /// (see `src/codegen/native_stdlib/transient_arena.rs`) and is
    /// reclaimed at the end of the iteration by the
    /// `__transient_scope_exit` call appended in Step 4a of
    /// `try_match_accumulator_pair`.
    ///
    /// Caller invariant: `block` MUST already be wrapped by a matching
    /// `__transient_scope_enter` / `__transient_scope_exit` pair (that
    /// is, this method is only safe to call from within
    /// `try_match_accumulator_pair`, after `rewrite_self_append_in_block`
    /// has run and before the enter/exit pair is inserted). Calling
    /// from any other context produces transient allocations that
    /// outlive their scope and dangle.
    ///
    /// The chain unfolding mirrors `rewrite_self_append_collect`'s
    /// left-spine walk: `((a + b) + c) + d` becomes
    /// `concat(concat(concat(a, b), c), d)` so that source-order is
    /// preserved.
    ///
    /// Why this is safe even for nested HIR shapes (e.g. an
    /// assignment inside an `if`): the recursive walk visits every
    /// statement in the body, but `body_local_string_names` was
    /// collected from the ENTIRE body before this walk began. A name
    /// declared in one branch and assigned in another is still
    /// body-local — its lifetime ends at the same iteration boundary
    /// regardless of which branch the assignment occurred in. The
    /// transient pool reset at end-of-iter applies uniformly.
    pub(super) fn rewrite_body_local_helpers_to_transient(
        block: &mut HirBlock,
        body_local_string_names: &std::collections::HashSet<String>,
    ) {
        for stmt in &mut block.statements {
            match stmt {
                HirStatement::Assignment {
                    target: HirLValue::Variable { name, .. },
                    value,
                    ..
                } if body_local_string_names.contains(name) => {
                    if Self::is_string_concat_chain(value) {
                        let owned_value =
                            std::mem::replace(value, Self::placeholder_void_expression());
                        *value = Self::fold_concat_chain_to_transient_calls(owned_value);
                    } else {
                        // Even when the top-level RHS isn't a concat chain
                        // (e.g. `acc = someFunc(x + y)`), nested concats inside
                        // function-call arguments are still transient-safe —
                        // see `rewrite_call_arg_concats_in_expression` for the
                        // safety argument.
                        Self::rewrite_call_arg_concats_in_expression(value);
                    }
                }
                HirStatement::VariableDeclaration {
                    name,
                    var_type: HirType::String,
                    initializer: Some(init),
                    ..
                } if body_local_string_names.contains(name) => {
                    if Self::is_string_concat_chain(init) {
                        let owned_init =
                            std::mem::replace(init, Self::placeholder_void_expression());
                        *init = Self::fold_concat_chain_to_transient_calls(owned_init);
                    } else {
                        Self::rewrite_call_arg_concats_in_expression(init);
                    }
                }
                HirStatement::Assignment { value, .. } => {
                    // Assignment to a non-body-local LHS (e.g. an outer-scope
                    // variable, a field, or a list element). The assignment's
                    // top-level result MUST stay on the main heap, but concat
                    // chains nested inside function-call arguments within the
                    // RHS are still transient-safe — their lifetime ends at
                    // the call's return, well before the iteration boundary.
                    Self::rewrite_call_arg_concats_in_expression(value);
                }
                HirStatement::VariableDeclaration {
                    initializer: Some(init),
                    ..
                } => {
                    Self::rewrite_call_arg_concats_in_expression(init);
                }
                HirStatement::Expression { expression, .. } => {
                    // Expression statements (typically void calls like
                    // `printl(idx + ".preamble")`) — the call consumes its
                    // arguments and produces no value the surrounding scope
                    // can hold. Concat chains in the args are safe to route.
                    Self::rewrite_call_arg_concats_in_expression(expression);
                }
                HirStatement::If {
                    condition,
                    then_branch,
                    else_branch,
                    ..
                } => {
                    Self::rewrite_call_arg_concats_in_expression(condition);
                    Self::rewrite_body_local_helpers_to_transient(
                        then_branch,
                        body_local_string_names,
                    );
                    if let Some(eb) = else_branch {
                        Self::rewrite_body_local_helpers_to_transient(eb, body_local_string_names);
                    }
                }
                HirStatement::While {
                    condition, body, ..
                } => {
                    Self::rewrite_call_arg_concats_in_expression(condition);
                    Self::rewrite_body_local_helpers_to_transient(body, body_local_string_names);
                }
                HirStatement::For { body, .. } => {
                    Self::rewrite_body_local_helpers_to_transient(body, body_local_string_names);
                }
                _ => {}
            }
        }
    }

    /// Walk `expr` recursively and rewrite every `BinaryOp::Add` /
    /// `StringConcat` chain found inside a `Call` or `MethodCall`
    /// argument list to use `string_concat_transient`.
    ///
    /// Safety argument: a value produced as a function-call argument is
    /// consumed by the call. Its lifetime ends at the call's return —
    /// strictly before the surrounding iteration boundary, regardless
    /// of where the call's *result* flows. So routing the arg's
    /// allocation through `__transient_alloc` cannot dangle anything.
    ///
    /// Concrete repro shape (`buildExamples` in
    /// `app/ui/web/pages/tutorials/[id].cln` on Web Site Clean):
    ///   `json.get(examplesJson, idx + ".preamble")`
    /// The `idx + ".preamble"` concat was allocating ~50 bytes per call
    /// × 4 paths (.code, .preamble, .output, .explanation) × ~50 iters
    /// × ~30 tutorials, and the doubling-StringBuilder accumulator did
    /// not catch it because the concat result is a call argument, not
    /// an assignment target. Step 3 (commit `42c63311`) routed the
    /// `headHtml = ...` shape but missed this one.
    ///
    /// The walker descends through:
    ///   - `Call` / `MethodCall` argument lists (the transient sites)
    ///   - `BinaryOp` operands (concats inside operands)
    ///   - `If` / parenthesized / unary wrappers
    ///   - `FieldAccess` receivers
    ///
    /// It does NOT descend into already-rewritten
    /// `Call { function: "string_concat_transient" }` arguments to
    /// avoid double-rewrite churn (no correctness impact; just
    /// pointless work).
    pub(super) fn rewrite_call_arg_concats_in_expression(expr: &mut HirExpression) {
        match expr {
            HirExpression::Call {
                function,
                arguments,
                ..
            } => {
                let already_transient = function == "string_concat_transient";
                // Some builtins are called through the Call arm with
                // dotted names (`list.push`) or snake_case aliases
                // (`list_push`) — see the exported functions list. If
                // any resolve to a storing operation, their value
                // argument outlives the call and cannot go through the
                // transient arena.
                let stores_argument = Self::function_name_stores_argument(function);
                for arg in arguments.iter_mut() {
                    // Recurse into the arg's sub-structure first so any
                    // nested calls inside it get rewritten too.
                    Self::rewrite_call_arg_concats_in_expression(arg);
                    if !already_transient
                        && !stores_argument
                        && Self::is_provably_string_concat_chain(arg)
                    {
                        let owned = std::mem::replace(arg, Self::placeholder_void_expression());
                        *arg = Self::fold_concat_chain_to_transient_calls(owned);
                    }
                }
            }
            HirExpression::MethodCall {
                receiver,
                method,
                arguments,
                ..
            } => {
                Self::rewrite_call_arg_concats_in_expression(receiver);
                // Also rewrite the receiver itself if it is a concat
                // chain with at least one string literal. Strings are
                // immutable in Clean Language, so a string-typed
                // receiver value cannot be stored beyond the call by a
                // method invocation — its lifetime ends at the
                // method's return, same guarantee as a call-arg.
                // Concrete shape: `("[" + idx + "]").length()` — the
                // concat is the receiver of `length`, dies at length's
                // return, transient-safe.
                if Self::is_provably_string_concat_chain(receiver) {
                    let owned =
                        std::mem::replace(receiver.as_mut(), Self::placeholder_void_expression());
                    *receiver.as_mut() = Self::fold_concat_chain_to_transient_calls(owned);
                }
                // Skip transient routing when the method STORES an argument
                // into the receiver (list.push/add/insert/set/unshift/fill,
                // pairs.set). Routing would produce a transient pointer that
                // dangles at the next `__transient_scope_exit`, so subsequent
                // reads of the collection return whatever the arena reused
                // that slot for. Concrete failure (CODEGEN000, fingerprint
                // 74837f51f68b): `names.push(module_name + "_render")` where
                // `module_name` is body-local; the routed concat gets a
                // transient ptr that's reset each iter, so every list entry
                // ends up pointing at the last iter's content — with the
                // arena bump also happening to satisfy `.substring(start,end)`
                // in a later re-iteration with start > end once the arena
                // wraps into an unrelated region.
                //
                // Descend into args to catch nested consumers (e.g. a Call
                // whose argument is a concat chain), but do NOT rewrite the
                // top-level arg itself.
                let stores_argument = Self::method_stores_argument(method);
                for arg in arguments.iter_mut() {
                    Self::rewrite_call_arg_concats_in_expression(arg);
                    if !stores_argument && Self::is_provably_string_concat_chain(arg) {
                        let owned = std::mem::replace(arg, Self::placeholder_void_expression());
                        *arg = Self::fold_concat_chain_to_transient_calls(owned);
                    }
                }
            }
            HirExpression::NamespaceCall {
                namespace,
                function,
                arguments,
                ..
            } => {
                // A namespace call like `pairs.set(m, k, x)` stores `x`
                // into `names` — same lifetime hazard as the MethodCall
                // arm above. Constructor args are similarly stored in
                // the new instance's fields (below).
                let stores_argument = Self::namespace_call_stores_argument(namespace, function);
                for arg in arguments.iter_mut() {
                    Self::rewrite_call_arg_concats_in_expression(arg);
                    if !stores_argument && Self::is_provably_string_concat_chain(arg) {
                        let owned = std::mem::replace(arg, Self::placeholder_void_expression());
                        *arg = Self::fold_concat_chain_to_transient_calls(owned);
                    }
                }
            }
            HirExpression::StaticMethodCall { arguments, .. } => {
                for arg in arguments.iter_mut() {
                    Self::rewrite_call_arg_concats_in_expression(arg);
                    if Self::is_provably_string_concat_chain(arg) {
                        let owned = std::mem::replace(arg, Self::placeholder_void_expression());
                        *arg = Self::fold_concat_chain_to_transient_calls(owned);
                    }
                }
            }
            HirExpression::Constructor { arguments, .. } => {
                // Constructor arguments become field values on the newly
                // built instance and outlive the call. Do NOT route
                // concat chains through the transient arena here — the
                // failure mode is identical to list.push (see MethodCall
                // arm): the instance holds a pointer that dangles at
                // the next scope reset. Still recurse to catch nested
                // consumers whose *arguments* are safe.
                for arg in arguments.iter_mut() {
                    Self::rewrite_call_arg_concats_in_expression(arg);
                }
            }
            HirExpression::Index { array, index, .. } => {
                // `list[idx + "x"]` — the index value is consumed by the
                // subscript operation; same lifetime guarantee as a
                // function-call argument.
                Self::rewrite_call_arg_concats_in_expression(array);
                Self::rewrite_call_arg_concats_in_expression(index);
                if Self::is_provably_string_concat_chain(index) {
                    let owned =
                        std::mem::replace(index.as_mut(), Self::placeholder_void_expression());
                    *index.as_mut() = Self::fold_concat_chain_to_transient_calls(owned);
                }
            }
            HirExpression::Array { elements, .. } => {
                // Array literal elements are NOT consumed-then-discarded
                // — they live as long as the array does. Only descend to
                // find nested call-arg concats; do NOT rewrite the
                // element itself even if it is a concat chain.
                for elem in elements.iter_mut() {
                    Self::rewrite_call_arg_concats_in_expression(elem);
                }
            }
            HirExpression::Cast { expression, .. } => {
                Self::rewrite_call_arg_concats_in_expression(expression);
            }
            HirExpression::BinaryOp { left, right, .. } => {
                Self::rewrite_call_arg_concats_in_expression(left);
                Self::rewrite_call_arg_concats_in_expression(right);
            }
            HirExpression::UnaryOp { operand, .. } => {
                Self::rewrite_call_arg_concats_in_expression(operand);
            }
            HirExpression::FieldAccess { object, .. } => {
                Self::rewrite_call_arg_concats_in_expression(object);
            }
            // Leaves: Literal, Variable, etc. — nothing to rewrite.
            _ => {}
        }
    }

    /// Does the given method name (as it appears in `HirExpression::MethodCall.method`)
    /// STORE at least one argument into the receiver so that the
    /// argument's lifetime extends beyond the call?
    ///
    /// When true, the transient-arena rewrite in
    /// `rewrite_call_arg_concats_in_expression` must skip its
    /// value arguments — routing them through `string_concat_transient`
    /// would give the receiver a pointer into the per-iteration pool,
    /// which is reset at the next `__transient_scope_exit` (see
    /// CODEGEN000 fingerprint 74837f51f68b for the failure mode: all
    /// list entries end up pointing at the last iter's content, then
    /// downstream `.substring(...)` calls trap when the arena wraps).
    ///
    /// Coverage rationale: the exported functions list of every
    /// compiled module includes storing operations on the two mutable
    /// collection types — the list methods push/add/insert/set/unshift/fill
    /// and `pairs.set`. The namespace forms (`list.fill`, `pairs.set`) are
    /// handled by `namespace_call_stores_argument` and
    /// `function_name_stores_argument`.
    pub(super) fn method_stores_argument(method: &str) -> bool {
        matches!(
            method,
            "push" | "add" | "insert" | "set" | "unshift" | "fill"
        )
    }

    /// NamespaceCall equivalent of `method_stores_argument`.
    ///
    /// Called for expressions like `list.fill(size, value)` /
    /// `pairs.set(m, k, v)` where the receiver is the first positional
    /// argument. Return true when any positional argument gets stored
    /// into the receiver.
    pub(super) fn namespace_call_stores_argument(namespace: &str, function: &str) -> bool {
        matches!((namespace, function), ("list", "fill") | ("pairs", "set"))
    }

    /// `Call` equivalent of `method_stores_argument`: the dotted
    /// (`list.fill`) surface form of the storing operations.
    pub(super) fn function_name_stores_argument(function: &str) -> bool {
        matches!(function, "list.fill" | "pairs.set")
    }

    /// Is this expression a (possibly chained) `BinaryOp::Add` /
    /// `StringConcat`? Used as the predicate for transient-routing the
    /// RHS of a body-local string-typed assignment.
    ///
    /// NOTE: This predicate is intentionally type-blind because the
    /// Step 3 call sites pre-gate on the LHS being a body-local
    /// `string`, which guarantees the chain is on strings. For
    /// call-arg and method-receiver routing (Step 3.5), use
    /// `is_provably_string_concat_chain` — at those sites we have NO
    /// type information about the operands and must conservatively
    /// avoid rewriting integer addition into a string concat call,
    /// which would produce SEM001 "Cannot unify types: integer and
    /// string" errors at typecheck time.
    pub(super) fn is_string_concat_chain(expr: &HirExpression) -> bool {
        matches!(
            expr,
            HirExpression::BinaryOp {
                op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                ..
            }
        )
    }

    /// Stricter version of `is_string_concat_chain` for use at call-arg
    /// and method-receiver sites where we have no surrounding type
    /// information.
    ///
    /// A chain qualifies as "provably string concat" only if at least
    /// one leaf operand is a string literal. The Step 3.5 production
    /// shapes all satisfy this:
    ///   - `idx + ".preamble"` — leaf `".preamble"` is a string literal
    ///   - `"[" + idx + "]"` — leaves `"["` and `"]"` are literals
    ///   - `"<h2>" + head + "</h2>"` — multiple literal leaves
    ///
    /// Integer chains like `i + 1`, `count + offset`, or chains where
    /// every leaf is a Variable / Call / Index / FieldAccess are
    /// rejected. The leaves COULD be string-typed at runtime, but
    /// without explicit type information we cannot know — and
    /// rewriting an integer Add into `string_concat_transient` (whose
    /// signature is `(string, string) -> string`) produces a
    /// typecheck failure.
    ///
    /// False negatives (provably string but predicate says no) are
    /// fine: those concats just stay on the main heap, same as
    /// pre-Step-3.5 behavior. False positives (predicate says yes but
    /// chain is integer) would be CORRECTNESS bugs producing SEM001 —
    /// must be impossible.
    pub(super) fn is_provably_string_concat_chain(expr: &HirExpression) -> bool {
        if !Self::is_string_concat_chain(expr) {
            return false;
        }
        Self::chain_contains_string_literal_leaf(expr)
    }

    /// Walk a `BinaryOp::Add` chain's leaves looking for a string
    /// literal. Returns true if any leaf is a `Literal(String(_))`.
    /// Non-chain expressions are inspected as a single leaf.
    pub(super) fn chain_contains_string_literal_leaf(expr: &HirExpression) -> bool {
        match expr {
            HirExpression::BinaryOp {
                left,
                op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                right,
                ..
            } => {
                Self::chain_contains_string_literal_leaf(left)
                    || Self::chain_contains_string_literal_leaf(right)
            }
            HirExpression::Literal {
                value: Value::String(_),
                ..
            } => true,
            _ => false,
        }
    }

    /// Left-fold a `BinaryOp::Add` chain into a sequence of
    /// `Call { function: "string_concat_transient" }` expressions.
    ///
    /// Input: `((a + b) + c) + d` (left-folded `BinaryOp::Add` shape)
    /// Output: `concat(concat(concat(a, b), c), d)` (left-folded Calls)
    ///
    /// Non-chain inputs are returned unchanged.
    pub(super) fn fold_concat_chain_to_transient_calls(expr: HirExpression) -> HirExpression {
        // Only fold a chain whose every spine `+` is a string concatenation;
        // `i + 10 + " items"` must keep `i + 10` as integer addition.
        if !Self::chain_decomposes_safely(&expr) {
            return expr;
        }
        Self::fold_concat_chain_nodes(expr)
    }

    pub(super) fn fold_concat_chain_nodes(expr: HirExpression) -> HirExpression {
        match expr {
            HirExpression::BinaryOp {
                left,
                op: HirBinaryOp::Add | HirBinaryOp::StringConcat,
                right,
                location,
            } => {
                let folded_left = Self::fold_concat_chain_nodes(*left);
                let folded_right = *right;
                HirExpression::Call {
                    function: "string_concat_transient".to_string(),
                    arguments: vec![folded_left, folded_right],
                    location,
                }
            }
            other => other,
        }
    }

    /// A void-typed sentinel expression used to satisfy
    /// `mem::replace`'s "need an owned T" requirement when rewriting
    /// in-place. Never reaches the typechecker — the caller immediately
    /// overwrites it with the rewrite output.
    pub(super) fn placeholder_void_expression() -> HirExpression {
        HirExpression::Literal {
            value: Value::String(String::new()),
            location: SourceLocation::default(),
        }
    }

    /// Build a `name.setFlags(flags)` method call statement.
    /// Emitted after a list variable declaration when the type has a non-Default behavior.
    pub(super) fn make_set_behavior_stmt(
        &self,
        name: &str,
        behavior: ListBehavior,
        loc: SourceLocation,
    ) -> HirStatement {
        let flags = behavior.to_flags();
        HirStatement::Expression {
            expression: HirExpression::MethodCall {
                argument_labels: Vec::new(),
                receiver: Box::new(HirExpression::Variable {
                    name: name.to_string(),
                    location: loc.clone(),
                }),
                method: "__setFlags".to_string(),
                arguments: vec![HirExpression::Literal {
                    value: Value::Integer(flags as i64),
                    location: loc.clone(),
                }],
                location: loc.clone(),
            },
            location: loc,
        }
    }
}
