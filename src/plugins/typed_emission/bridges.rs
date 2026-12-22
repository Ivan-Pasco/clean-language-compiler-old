/// Typed-emission bridge registration.
///
/// All ~30 host functions that the plugin WASM imports via the `"env"` module
/// are registered here onto a dedicated `Linker<PluginState>`. This linker is
/// separate from the v1 linker so that v3 plugins get exactly the typed-emission
/// surface and nothing the v1 surface exports that would be misleading.
///
/// Bridge naming mirrors the spec table in typed-emission.md §3.
use anyhow::Result;
use wasmtime::{Caller, Linker};

use super::arena::BATCH_TAG;
use super::batch_schema::{
    self, capability_to_ast, class_to_ast, expand_from_spec, parse_batch_spec,
    parse_capability_spec, parse_class_spec_with_entries, stmt_to_ast, BatchMethodEntry,
    BatchSchemaError, ClassSpec, BATCH_FUNCTION_LIMIT,
};
use super::error::{EmitDiagnostic, EmitError};
use super::json::{
    decode_class_desc, decode_handle_array, decode_object_fields, decode_param_array,
    decode_state_fields,
};
use crate::ast::{
    AssignmentTarget, Class, Expression, ExternalFunction, Field, Function, Parameter,
    SourceLocation, StateBlock, StateDeclaration, StateScope, Statement, Type, Value, Visibility,
};

// ─── Re-use PluginState from wasm_adapter (pub(crate) visibility) ────────────
use crate::plugins::wasm_adapter::{read_clean_string, PluginState};

/// Build a span JSON payload for use in `EmitDiagnostic.span_json` when the
/// diagnostic originates from `_emit_stmt_from_source`. The `"source"` field
/// is `"block_body"` per typed-emission.md §3.11 + §5.
fn build_span_json(start: usize, end: usize) -> String {
    format!(
        "{{\"start\":{},\"end\":{},\"source\":\"block_body\"}}",
        start, end
    )
}

/// Truncate a source string for inclusion in a diagnostic message. Long
/// fragments get an ellipsis appended.
///
/// Rendering is byte-exact via `{:?}` (Rust `Debug`), which escapes newlines
/// to `\n`, tabs to `\t`, and any non-printable / control characters to
/// their `\xNN` / `\u{NN}` form. The wrapping `"…"` produced by `Debug` is
/// stripped so the caller can wrap the fragment in its own delimiters
/// (backticks) at the call site. This guarantees the displayed fragment is
/// byte-identical to what the plugin passed in — never re-tokenized,
/// re-formatted, or interpreted (bug #23905fe7d6ce).
fn truncate_for_diagnostic(source: &str, max_bytes: usize) -> String {
    let (slice, truncated) = if source.len() <= max_bytes {
        (source, false)
    } else {
        let mut cut = max_bytes;
        while cut > 0 && !source.is_char_boundary(cut) {
            cut -= 1;
        }
        (&source[..cut], true)
    };
    let debug = format!("{:?}", slice);
    // `format!("{:?}", s)` returns `"…"`; strip the wrapping quotes so the
    // caller can supply its own delimiters (existing call sites wrap with
    // backticks — keeping the debug quotes would double-quote the output).
    let inner = debug
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(&debug);
    if truncated {
        format!("{}…", inner)
    } else {
        inner.to_string()
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Arena access helpers
// ─────────────────────────────────────────────────────────────────────────────

/// Borrow the arena mutably from caller state. Panics if the arena was not
/// installed before the linker call — this is a contract violation in
/// `call_expand_typed`, not something a plugin can trigger.
macro_rules! arena {
    ($caller:expr) => {
        $caller
            .data_mut()
            .emit_arena
            .as_mut()
            .expect("typed-emission: arena must be installed before bridge calls")
    };
}

/// Handle any EmitError from a take operation: PLUGIN008 emits diagnostic,
/// all others just return 0. The macro evaluates to the error-exit path.
///
/// Amendment 5 / Landing C4: on ANY error the sticky-error flag is tripped
/// via `arena.trip(...)`. Subsequent bridge calls short-circuit via `check_ctx`,
/// so plugins can drop per-call `if h == 0 return plugin_error(...)` scaffolding
/// and check once at the end via `_ctx_had_error(ctx)`.
///
/// `StickyErrorActive` is silent — it means "we already tripped, don't emit
/// a second diagnostic." `HandleConsumed` remains routed through PLUGIN008.
macro_rules! take_or_return {
    ($arena:expr, $result:expr) => {
        take_or_return!($arena, $result, 0)
    };
    ($arena:expr, $result:expr, $err_return:expr) => {
        match $result {
            Ok(v) => v,
            Err(EmitError::StickyErrorActive) => {
                // Already tripped — silent short-circuit.
                return $err_return;
            }
            Err(EmitError::HandleConsumed { handle }) => {
                $arena.emit_plugin008(handle);
                $arena.trip("take", format!("consumed handle {}", handle));
                return $err_return;
            }
            Err(e) => {
                $arena.emit_diagnostic(EmitDiagnostic {
                    severity: 2,
                    code: e.error_code().to_string(),
                    message: format!("typed-emission bridge error: {:?}", e),
                    span_json: String::new(),
                });
                $arena.trip("take", format!("{:?}", e));
                return $err_return;
            }
        }
    };
}

/// Fail the current bridge call: trip the sticky-error flag with a
/// PLUGIN014 diagnostic naming `$bridge` and `$reason` (silent when the
/// flag is already set) and return `$err_return` — 0 for handle-returning
/// bridges, 1 for status-returning ones. Every early return of a bridge
/// goes through here so a failed call is never mistaken for a quiet 0
/// (typed-emission.md §3.15).
macro_rules! fail_bridge {
    ($caller:expr, $bridge:expr, $err_return:expr, $reason:expr) => {{
        arena!($caller).trip($bridge, $reason);
        return $err_return;
    }};
}

/// PLUGIN018 gate: refuse the current structural bridge when the arena is
/// servicing `assemble_typed`. See
/// `foundation/spec/framework/contracts/assemble.md` §6.2.
///
/// `$bridge` is a &'static str name shown in the diagnostic. `$err_return` is
/// the caller's error sentinel (0 for handle-returning bridges, 1 for
/// status-returning bridges — matches each caller's existing convention).
macro_rules! refuse_if_assemble_typed {
    ($caller:expr, $bridge:expr, $err_return:expr) => {{
        let a = arena!($caller);
        if a.is_assemble_typed() {
            return a.refuse_in_assemble_typed($bridge, $err_return);
        }
    }};
}

// ─────────────────────────────────────────────────────────────────────────────
// Public registration entry point
// ─────────────────────────────────────────────────────────────────────────────

/// Register all typed-emission bridge functions onto `linker`.
///
/// The linker returned by `WasmPlugin::get_typed_emission_linker()` calls
/// this function. All ~57 functions are registered in the "env" module to
/// match the plugin WAT import declarations.
///
/// Registration order:
///  1. Type constructors (§3.10)
///  2. Expression constructors (§3.9)
///  3. Statement constructors (§3.8)
///  4. Declaration emitters (§3.1–§3.7, §3.11)
///  5. Batch emitters (§3.12–§3.13, widened for Amendment 4)
///  6. Batch-spec builder bridges (§3.14 Amendment 4)
///  7. Error bridge (§5)
pub fn register_typed_emission_bridges(linker: &mut Linker<PluginState>) -> Result<()> {
    register_type_constructors(linker)?;
    register_expr_constructors(linker)?;
    register_stmt_constructors(linker)?;
    register_declaration_emitters(linker)?;
    register_batch_emitters(linker)?;
    super::batch_builders::register_batch_builder_bridges(linker)?;
    register_error_bridge(linker)?;
    register_ctx_error_bridges(linker)?;
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// §4.4  Type constructors
// ─────────────────────────────────────────────────────────────────────────────

fn register_type_constructors(linker: &mut Linker<PluginState>) -> Result<()> {
    // _type_string(ctx) -> handle
    linker.func_wrap(
        "env",
        "_type_string",
        |mut caller: Caller<'_, PluginState>, ctx: i32| -> i32 {
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            a.alloc_type(Type::String)
        },
    )?;

    // _type_integer(ctx) -> handle
    linker.func_wrap(
        "env",
        "_type_integer",
        |mut caller: Caller<'_, PluginState>, ctx: i32| -> i32 {
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            a.alloc_type(Type::Integer)
        },
    )?;

    // _type_number(ctx) -> handle
    linker.func_wrap(
        "env",
        "_type_number",
        |mut caller: Caller<'_, PluginState>, ctx: i32| -> i32 {
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            a.alloc_type(Type::Number)
        },
    )?;

    // _type_boolean(ctx) -> handle
    linker.func_wrap(
        "env",
        "_type_boolean",
        |mut caller: Caller<'_, PluginState>, ctx: i32| -> i32 {
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            a.alloc_type(Type::Boolean)
        },
    )?;

    // _type_void(ctx) -> handle
    linker.func_wrap(
        "env",
        "_type_void",
        |mut caller: Caller<'_, PluginState>, ctx: i32| -> i32 {
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            a.alloc_type(Type::Void)
        },
    )?;

    // _type_array(ctx, elem_type_handle) -> handle
    linker.func_wrap(
        "env",
        "_type_array",
        |mut caller: Caller<'_, PluginState>, ctx: i32, elem_handle: i32| -> i32 {
            let a = arena!(caller);
            let elem = take_or_return!(a, a.take_type(ctx, elem_handle));
            a.alloc_type(Type::List(
                Box::new(elem),
                crate::ast::ListBehavior::Default,
            ))
        },
    )?;

    // _type_optional(ctx, inner_type_handle) -> handle: `T?`, the only form
    // of a type that holds none (type-system.md §8).
    linker.func_wrap(
        "env",
        "_type_optional",
        |mut caller: Caller<'_, PluginState>, ctx: i32, inner_handle: i32| -> i32 {
            let a = arena!(caller);
            let inner = take_or_return!(a, a.take_type(ctx, inner_handle));
            a.alloc_type(Type::Nullable(Box::new(inner)))
        },
    )?;

    // _type_pairs(ctx, key_type_handle, value_type_handle) -> handle:
    // `pairs<K, V>` (a helper returning the request headers as
    // `pairs<string, string>`, decision SRV-11).
    linker.func_wrap(
        "env",
        "_type_pairs",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         key_handle: i32,
         value_handle: i32|
         -> i32 {
            let a = arena!(caller);
            let key = take_or_return!(a, a.take_type(ctx, key_handle));
            let value = take_or_return!(a, a.take_type(ctx, value_handle));
            a.alloc_type(Type::Pairs(Box::new(key), Box::new(value)))
        },
    )?;

    // _type_any(ctx) -> handle: `any`.
    linker.func_wrap(
        "env",
        "_type_any",
        |mut caller: Caller<'_, PluginState>, ctx: i32| -> i32 {
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            a.alloc_type(Type::Any)
        },
    )?;

    // _type_class_ref(ctx, name_lp) -> handle
    linker.func_wrap(
        "env",
        "_type_class_ref",
        |mut caller: Caller<'_, PluginState>, ctx: i32, name_lp: i32| -> i32 {
            let name = match read_clean_string(&mut caller, name_lp) {
                Some(s) if !s.is_empty() => s,
                _ => return 0,
            };
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            a.alloc_type(Type::Object(name))
        },
    )?;

    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// §4.3  Expression constructors
// ─────────────────────────────────────────────────────────────────────────────

fn register_expr_constructors(linker: &mut Linker<PluginState>) -> Result<()> {
    // _expr_string_lit(ctx, value_lp) -> handle
    linker.func_wrap(
        "env",
        "_expr_string_lit",
        |mut caller: Caller<'_, PluginState>, ctx: i32, value_lp: i32| -> i32 {
            let s = match read_clean_string(&mut caller, value_lp) {
                Some(s) => s,
                None => return 0,
            };
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            a.alloc_expr(Expression::Literal(Value::String(s)))
        },
    )?;

    // _expr_int_lit(ctx, value_lo_i32, value_hi_i32) -> handle
    // Reassemble i64 from two i32 halves: value = (hi << 32) | (lo as u32)
    linker.func_wrap(
        "env",
        "_expr_int_lit",
        |mut caller: Caller<'_, PluginState>, ctx: i32, lo: i32, hi: i32| -> i32 {
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            let value = ((hi as i64) << 32) | (lo as u32 as i64);
            a.alloc_expr(Expression::Literal(Value::Integer(value)))
        },
    )?;

    // _expr_number_lit(ctx, bits_lo, bits_hi) -> handle
    // f64 bits reassembled from two i32 halves.
    linker.func_wrap(
        "env",
        "_expr_number_lit",
        |mut caller: Caller<'_, PluginState>, ctx: i32, bits_lo: i32, bits_hi: i32| -> i32 {
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            let bits = ((bits_hi as u64) << 32) | (bits_lo as u32 as u64);
            let value = f64::from_bits(bits);
            a.alloc_expr(Expression::Literal(Value::Number(value)))
        },
    )?;

    // _expr_bool_lit(ctx, value_i32) -> handle
    linker.func_wrap(
        "env",
        "_expr_bool_lit",
        |mut caller: Caller<'_, PluginState>, ctx: i32, value: i32| -> i32 {
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            a.alloc_expr(Expression::Literal(Value::Boolean(value != 0)))
        },
    )?;

    // _expr_ident(ctx, name_lp) -> handle
    linker.func_wrap(
        "env",
        "_expr_ident",
        |mut caller: Caller<'_, PluginState>, ctx: i32, name_lp: i32| -> i32 {
            let name = match read_clean_string(&mut caller, name_lp) {
                Some(s) if !s.is_empty() => s,
                _ => return 0,
            };
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            a.alloc_expr(Expression::variable(name))
        },
    )?;

    // _expr_field(ctx, receiver_handle, name_lp) -> handle
    linker.func_wrap(
        "env",
        "_expr_field",
        |mut caller: Caller<'_, PluginState>, ctx: i32, recv_handle: i32, name_lp: i32| -> i32 {
            let name = match read_clean_string(&mut caller, name_lp) {
                Some(s) if !s.is_empty() => s,
                _ => return 0,
            };
            let a = arena!(caller);
            let receiver = take_or_return!(a, a.take_expr(ctx, recv_handle));
            a.alloc_expr(Expression::PropertyAccess {
                object: Box::new(receiver),
                property: name,
                location: SourceLocation::new(0, 0, "plugin"),
            })
        },
    )?;

    // _expr_call(ctx, callee_lp, args_json_lp) -> handle
    linker.func_wrap(
        "env",
        "_expr_call",
        |mut caller: Caller<'_, PluginState>, ctx: i32, callee_lp: i32, args_json_lp: i32| -> i32 {
            let callee = match read_clean_string(&mut caller, callee_lp) {
                Some(s) if !s.is_empty() => s,
                _ => fail_bridge!(
                    caller,
                    "_expr_call",
                    0,
                    "callee name is empty or unreadable"
                ),
            };
            let args_json = match read_clean_string(&mut caller, args_json_lp) {
                Some(s) => s,
                None => fail_bridge!(caller, "_expr_call", 0, "argument list is unreadable"),
            };
            let handles = match decode_handle_array(&args_json) {
                Ok(h) => h,
                Err(e) => fail_bridge!(
                    caller,
                    "_expr_call",
                    0,
                    format!("argument list is not a JSON array of handles: {:?}", e)
                ),
            };
            let a = arena!(caller);
            take_or_return!(a, a.check_ctx(ctx));
            let mut args = Vec::with_capacity(handles.len());
            for h in handles {
                let e = take_or_return!(a, a.take_expr(ctx, h));
                args.push(e);
            }
            a.alloc_expr(Expression::call(callee, args))
        },
    )?;

    // _expr_method_call(ctx, recv_handle, method_lp, args_json_lp) -> handle
    // Constructs a MethodCall expression (receiver.method(args...)).
    // Complements _expr_call (free function) — needed by plugin-emitted
    // helpers whose bodies invoke string/array/etc. methods on a value
    // (e.g. frame.server's __json_escape calling s.replace(...)).
    linker.func_wrap(
        "env",
        "_expr_method_call",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         recv_handle: i32,
         method_lp: i32,
         args_json_lp: i32|
         -> i32 {
            let method = match read_clean_string(&mut caller, method_lp) {
                Some(s) if !s.is_empty() => s,
                _ => return 0,
            };
            let args_json = match read_clean_string(&mut caller, args_json_lp) {
                Some(s) => s,
                None => return 0,
            };
            let handles = match decode_handle_array(&args_json) {
                Ok(h) => h,
                Err(_) => return 0,
            };
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            let receiver = take_or_return!(a, a.take_expr(ctx, recv_handle));
            let mut args = Vec::with_capacity(handles.len());
            for h in handles {
                let e = take_or_return!(a, a.take_expr(ctx, h));
                args.push(e);
            }
            a.alloc_expr(Expression::MethodCall {
                object: Box::new(receiver),
                method,
                arguments: args,
                location: SourceLocation::new(0, 0, "plugin"),
            })
        },
    )?;

    // _expr_binop(ctx, op_lp, lhs_handle, rhs_handle) -> handle
    linker.func_wrap(
        "env",
        "_expr_binop",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         op_lp: i32,
         lhs_handle: i32,
         rhs_handle: i32|
         -> i32 {
            let op_str = match read_clean_string(&mut caller, op_lp) {
                Some(s) => s,
                None => return 0,
            };
            let op = match super::arena::map_binary_op(&op_str) {
                Some(o) => o,
                None => {
                    let a = arena!(caller);
                    if a.check_ctx(ctx).is_err() {
                        return 0;
                    }
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN_UNKNOWN_BINOP".to_string(),
                        message: format!("unknown binary operator `{}`", op_str),
                        span_json: String::new(),
                    });
                    return 0;
                }
            };
            let a = arena!(caller);
            let lhs = take_or_return!(a, a.take_expr(ctx, lhs_handle));
            let rhs = take_or_return!(a, a.take_expr(ctx, rhs_handle));
            a.alloc_expr(Expression::Binary(
                Box::new(lhs),
                op,
                Box::new(rhs),
                crate::ast::OpLocation::none(),
            ))
        },
    )?;

    // _expr_unop(ctx, op_lp, operand_handle) -> handle
    linker.func_wrap(
        "env",
        "_expr_unop",
        |mut caller: Caller<'_, PluginState>, ctx: i32, op_lp: i32, operand_handle: i32| -> i32 {
            let op_str = match read_clean_string(&mut caller, op_lp) {
                Some(s) => s,
                None => return 0,
            };
            let op = match super::arena::map_unary_op(&op_str) {
                Some(o) => o,
                None => {
                    let a = arena!(caller);
                    if a.check_ctx(ctx).is_err() {
                        return 0;
                    }
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN_UNKNOWN_UNOP".to_string(),
                        message: format!("unknown unary operator `{}`", op_str),
                        span_json: String::new(),
                    });
                    return 0;
                }
            };
            let a = arena!(caller);
            let operand = take_or_return!(a, a.take_expr(ctx, operand_handle));
            a.alloc_expr(Expression::Unary(op, Box::new(operand)))
        },
    )?;

    // _expr_binop_op(ctx, op_code, lhs_handle, rhs_handle) -> handle
    //
    // Numeric-code sibling to `_expr_binop` (LP-string variant above).
    // Uses the stable integer op-code table from typed-emission-ops.toml §3.10.
    // Invalid op_code → diagnostic PLUGIN_INVALID_BINOP_CODE + return 0.
    linker.func_wrap(
        "env",
        "_expr_binop_op",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         op_code: i32,
         lhs_handle: i32,
         rhs_handle: i32|
         -> i32 {
            let op = match super::ops::binop_from_code(op_code) {
                Some(o) => o,
                None => {
                    let a = arena!(caller);
                    if a.check_ctx(ctx).is_err() {
                        return 0;
                    }
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN_INVALID_BINOP_CODE".to_string(),
                        message: format!(
                            "invalid binary op code {} (valid range 0..={}; \
                             see foundation/spec/framework/contracts/typed-emission-ops.toml [binop])",
                            op_code,
                            super::ops::BINOP_MAX_CODE,
                        ),
                        span_json: String::new(),
                    });
                    return 0;
                }
            };
            let a = arena!(caller);
            let lhs = take_or_return!(a, a.take_expr(ctx, lhs_handle));
            let rhs = take_or_return!(a, a.take_expr(ctx, rhs_handle));
            a.alloc_expr(Expression::Binary(Box::new(lhs), op, Box::new(rhs), crate::ast::OpLocation::none()))
        },
    )?;

    // _expr_unop_op(ctx, op_code, operand_handle) -> handle
    //
    // Numeric-code sibling to `_expr_unop` (LP-string variant above).
    // Uses the stable integer op-code table from typed-emission-ops.toml §3.10.
    // Invalid op_code → diagnostic PLUGIN_INVALID_UNOP_CODE + return 0.
    linker.func_wrap(
        "env",
        "_expr_unop_op",
        |mut caller: Caller<'_, PluginState>, ctx: i32, op_code: i32, operand_handle: i32| -> i32 {
            let op = match super::ops::unop_from_code(op_code) {
                Some(o) => o,
                None => {
                    let a = arena!(caller);
                    if a.check_ctx(ctx).is_err() {
                        return 0;
                    }
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN_INVALID_UNOP_CODE".to_string(),
                        message: format!(
                            "invalid unary op code {} (valid range 0..={}; \
                             see foundation/spec/framework/contracts/typed-emission-ops.toml [unop])",
                            op_code,
                            super::ops::UNOP_MAX_CODE,
                        ),
                        span_json: String::new(),
                    });
                    return 0;
                }
            };
            let a = arena!(caller);
            let operand = take_or_return!(a, a.take_expr(ctx, operand_handle));
            a.alloc_expr(Expression::Unary(op, Box::new(operand)))
        },
    )?;

    // _expr_index(ctx, receiver_handle, index_handle) -> handle
    linker.func_wrap(
        "env",
        "_expr_index",
        |mut caller: Caller<'_, PluginState>, ctx: i32, recv_handle: i32, idx_handle: i32| -> i32 {
            let a = arena!(caller);
            let receiver = take_or_return!(a, a.take_expr(ctx, recv_handle));
            let index = take_or_return!(a, a.take_expr(ctx, idx_handle));
            a.alloc_expr(Expression::ListAccess(Box::new(receiver), Box::new(index)))
        },
    )?;

    // _expr_array_lit(ctx, elems_json_lp) -> handle
    linker.func_wrap(
        "env",
        "_expr_array_lit",
        |mut caller: Caller<'_, PluginState>, ctx: i32, elems_json_lp: i32| -> i32 {
            let elems_json = match read_clean_string(&mut caller, elems_json_lp) {
                Some(s) => s,
                None => return 0,
            };
            let handles = match decode_handle_array(&elems_json) {
                Ok(h) => h,
                Err(_) => return 0,
            };
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            let mut elems = Vec::with_capacity(handles.len());
            for h in handles {
                let e = take_or_return!(a, a.take_expr(ctx, h));
                elems.push(e);
            }
            // Build a list-literal expression: `[e1, e2, ...]`
            // Uses Expression::Literal(Value::List(...)) only for constant folding;
            // at compile time the values are Expressions, not Values, so we use
            // the nearest structural equivalent available in the AST.
            // The AST does not have a dedicated ArrayLiteral expression variant;
            // the canonical representation is a sequence of list.add calls.
            // For now emit it as a Call to the built-in `list` constructor with
            // all elements as arguments — this is what the parser produces for
            // `[a, b, c]` literal syntax.
            a.alloc_expr(Expression::call("__array_literal__".to_string(), elems))
        },
    )?;

    // _expr_object_lit(ctx, fields_json_lp) -> handle
    // fields_json = [{"key":"k","value_handle":N}, ...]
    linker.func_wrap(
        "env",
        "_expr_object_lit",
        |mut caller: Caller<'_, PluginState>, ctx: i32, fields_json_lp: i32| -> i32 {
            let fields_json = match read_clean_string(&mut caller, fields_json_lp) {
                Some(s) => s,
                None => return 0,
            };
            let descs = match decode_object_fields(&fields_json) {
                Ok(d) => d,
                Err(_) => return 0,
            };
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            // Build a Call("__object_literal__", [k1_expr, v1_expr, ...]) pair sequence.
            // The object-literal AST node does not exist as a standalone variant;
            // we model it as alternating key (string literal) + value pairs.
            let mut args = Vec::with_capacity(descs.len() * 2);
            for desc in descs {
                args.push(Expression::Literal(Value::String(desc.key)));
                let v = take_or_return!(a, a.take_expr(ctx, desc.value_handle));
                args.push(v);
            }
            a.alloc_expr(Expression::call("__object_literal__".to_string(), args))
        },
    )?;

    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// §4.2  Statement constructors
// ─────────────────────────────────────────────────────────────────────────────

fn register_stmt_constructors(linker: &mut Linker<PluginState>) -> Result<()> {
    // _stmt_call(ctx, callee_lp, args_json_lp) -> handle
    linker.func_wrap(
        "env",
        "_stmt_call",
        |mut caller: Caller<'_, PluginState>, ctx: i32, callee_lp: i32, args_json_lp: i32| -> i32 {
            let callee = match read_clean_string(&mut caller, callee_lp) {
                Some(s) if !s.is_empty() => s,
                _ => fail_bridge!(
                    caller,
                    "_stmt_call",
                    0,
                    "callee name is empty or unreadable"
                ),
            };
            let args_json = match read_clean_string(&mut caller, args_json_lp) {
                Some(s) => s,
                None => fail_bridge!(caller, "_stmt_call", 0, "argument list is unreadable"),
            };
            let handles = match decode_handle_array(&args_json) {
                Ok(h) => h,
                Err(e) => fail_bridge!(
                    caller,
                    "_stmt_call",
                    0,
                    format!("argument list is not a JSON array of handles: {:?}", e)
                ),
            };
            let a = arena!(caller);
            take_or_return!(a, a.check_ctx(ctx));
            let mut args = Vec::with_capacity(handles.len());
            for h in handles {
                let e = take_or_return!(a, a.take_expr(ctx, h));
                args.push(e);
            }
            let stmt = Statement::Expression {
                expr: Expression::call(callee, args),
                location: None,
            };
            a.alloc_stmt(stmt)
        },
    )?;

    // _stmt_assign(ctx, target_lp, expr_handle) -> handle
    linker.func_wrap(
        "env",
        "_stmt_assign",
        |mut caller: Caller<'_, PluginState>, ctx: i32, target_lp: i32, expr_handle: i32| -> i32 {
            let target_name = match read_clean_string(&mut caller, target_lp) {
                Some(s) if !s.is_empty() => s,
                _ => return 0,
            };
            let a = arena!(caller);
            let value = take_or_return!(a, a.take_expr(ctx, expr_handle));
            let stmt = Statement::Assignment {
                target: AssignmentTarget::Variable(target_name),
                value,
                location: None,
            };
            a.alloc_stmt(stmt)
        },
    )?;

    // _stmt_var_decl(ctx, name_lp, type_lp, expr_handle_or_0) -> stmt_handle
    //
    // Non-batch counterpart to `batch.stmtVarDecl`. Produces
    // `Statement::VariableDecl { name, type_, initializer }` — a real
    // let-declaration, not an assignment. Function-body scope requires prior
    // declaration; `_stmt_assign` produces `Statement::Assignment` which the
    // semantic checker treats as "undefined variable" outside `start:`.
    //
    // Consumes a typed-emission expression handle (via `take_expr_opt`), not
    // a batch handle — the two arenas have separate handle spaces and a
    // batch statement builder cannot consume a typed-emission expression.
    // Plugins that emit through the non-batch surface (`_stmt_call`,
    // `_stmt_assign`, `_stmt_if`, ...) MUST use this bridge rather than
    // `batch.stmtVarDecl` to keep handle kinds aligned.
    //
    // `expr_handle_or_0 == 0` means "declaration only, no initializer".
    // Requested by frame.client (prompt cc970925-870b) to unblock its
    // load:/form:/send: SEM007 hotspots.
    linker.func_wrap(
        "env",
        "_stmt_var_decl",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         name_lp: i32,
         type_lp: i32,
         expr_handle: i32|
         -> i32 {
            let name = match read_clean_string(&mut caller, name_lp) {
                Some(s) if !s.is_empty() => s,
                _ => return 0,
            };
            let ty_str = match read_clean_string(&mut caller, type_lp) {
                Some(s) if !s.is_empty() => s,
                _ => return 0,
            };
            let type_ = match batch_schema::resolve_type(&ty_str) {
                Ok(t) => t,
                Err(_) => return 0,
            };
            let a = arena!(caller);
            let initializer = take_or_return!(a, a.take_expr_opt(ctx, expr_handle));
            let stmt = Statement::VariableDecl {
                name,
                type_,
                initializer,
                location: None,
            };
            a.alloc_stmt(stmt)
        },
    )?;

    // _stmt_if(ctx, cond_handle, then_block_handle, else_block_handle) -> handle
    // else_block_handle == 0 means no else branch.
    linker.func_wrap(
        "env",
        "_stmt_if",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         cond_handle: i32,
         then_handle: i32,
         else_handle: i32|
         -> i32 {
            let a = arena!(caller);
            let cond = take_or_return!(a, a.take_expr(ctx, cond_handle));
            let then_stmt = take_or_return!(a, a.take_stmt(ctx, then_handle));
            let else_stmt = take_or_return!(a, a.take_stmt_opt(ctx, else_handle));
            // Flatten block into vec<Statement> for the AST If node.
            let then_branch = flatten_block(then_stmt);
            let else_branch = else_stmt.map(flatten_block);
            let stmt = Statement::If {
                condition: cond,
                then_branch,
                else_branch,
                location: None,
            };
            a.alloc_stmt(stmt)
        },
    )?;

    // _stmt_while(ctx, cond_handle, body_block_handle) -> handle
    linker.func_wrap(
        "env",
        "_stmt_while",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         cond_handle: i32,
         body_handle: i32|
         -> i32 {
            let a = arena!(caller);
            let cond = take_or_return!(a, a.take_expr(ctx, cond_handle));
            let body_stmt = take_or_return!(a, a.take_stmt(ctx, body_handle));
            let body = flatten_block(body_stmt);
            let stmt = Statement::While {
                condition: cond,
                body,
                location: None,
            };
            a.alloc_stmt(stmt)
        },
    )?;

    // _stmt_for(ctx, iter_var_lp, iterable_expr_handle, body_block_handle) -> handle
    linker.func_wrap(
        "env",
        "_stmt_for",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         iter_lp: i32,
         iter_expr_handle: i32,
         body_handle: i32|
         -> i32 {
            let iter_var = match read_clean_string(&mut caller, iter_lp) {
                Some(s) if !s.is_empty() => s,
                _ => return 0,
            };
            let a = arena!(caller);
            let iterable = take_or_return!(a, a.take_expr(ctx, iter_expr_handle));
            let body_stmt = take_or_return!(a, a.take_stmt(ctx, body_handle));
            let body = flatten_block(body_stmt);
            let stmt = Statement::Iterate {
                iterator: iter_var,
                collection: iterable,
                body,
                location: None,
            };
            a.alloc_stmt(stmt)
        },
    )?;

    // _stmt_return(ctx, expr_handle) -> handle  (expr_handle=0 → return void)
    linker.func_wrap(
        "env",
        "_stmt_return",
        |mut caller: Caller<'_, PluginState>, ctx: i32, expr_handle: i32| -> i32 {
            let a = arena!(caller);
            let value = take_or_return!(a, a.take_expr_opt(ctx, expr_handle));
            let stmt = Statement::Return {
                value,
                location: None,
            };
            a.alloc_stmt(stmt)
        },
    )?;

    // _emit_stmt_from_source(ctx, source_lp, origin_offset) -> stmt_handle
    //
    // v3 bridge added by typed-emission.md Amendment 2 (2026-07-01) resolving
    // §12 OQ3 in favor of the pass-through path. See §3.11.
    //
    // Parses a user-authored Clean-source fragment (extracted verbatim from the
    // DSL body the plugin received in `body_lp`) into a Statement AST node.
    // The `origin_offset` parameter is the byte offset of the fragment within
    // the plugin's `body_lp`, used to translate parser diagnostic spans back
    // into the DSL body's coordinate space (OQ7 option a).
    //
    // Failure paths per §3.11:
    //   - syntax error → 0 + diagnostic via _emit_error path with translated span
    //   - valid expression but not statement → 0 + PLUGIN012 diagnostic
    linker.func_wrap(
        "env",
        "_emit_stmt_from_source",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         source_lp: i32,
         origin_offset: i32|
         -> i32 {
            refuse_if_assemble_typed!(caller, "_emit_stmt_from_source", 0);
            let source = match read_clean_string(&mut caller, source_lp) {
                Some(s) => s,
                None => return 0,
            };
            let origin = origin_offset.max(0) as usize;

            use crate::parser::fragment::{FragmentParser, SingleStatementParse};
            let mark = crate::migrate::collector::mark();
            let result = FragmentParser::parse_single_statement(&source);

            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }

            match result {
                SingleStatementParse::Statement(mut stmt) => {
                    // assemble_typed routes injected content through
                    // `_inject_source_file` (assemble.md §6.1); here the
                    // source only places the parsed code in the user's file.
                    if let Some(origin) = a.fragment_origin.as_mut() {
                        origin.relocate_statement(&source, &mut stmt, mark);
                    }
                    a.alloc_stmt(stmt)
                }
                SingleStatementParse::ExpressionNotStatement => {
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN012".to_string(),
                        message: format!(
                            "ExpressionInStatementContext: the source fragment passed to \
                             _emit_stmt_from_source parses as an expression but is not a \
                             valid statement (typed-emission.md §3.11). Fragment: `{}`",
                            truncate_for_diagnostic(&source, 80)
                        ),
                        span_json: build_span_json(origin, origin + source.len()),
                    });
                    0
                }
                SingleStatementParse::ParseError {
                    message,
                    byte_offset,
                } => {
                    let start = origin + byte_offset;
                    // Clamp the end to the fragment boundary.
                    let end = origin + source.len();
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "SYN002".to_string(),
                        message: format!(
                            "syntax error in user-authored fragment passed to \
                             _emit_stmt_from_source: {} (fragment: `{}`)",
                            message,
                            truncate_for_diagnostic(&source, 80)
                        ),
                        span_json: build_span_json(start, end),
                    });
                    0
                }
            }
        },
    )?;

    // _emit_expr_from_source(ctx, source_lp, origin_offset) -> expr_handle
    //
    // v3 bridge added by typed-emission.md Amendment 6 (2026-07-02). See §3.16.
    // Expression-mirror of §3.11 `_emit_stmt_from_source`. Unblocks frame.data
    // and frame.ui, which route user-authored expression fragments (path
    // expressions, field access, method calls, literals) extracted from DSL
    // bodies. Without this bridge, both plugins would need to ship their own
    // Clean expression parser inside `plugin.wasm`, reopening the §1 bug class
    // one layer deeper.
    //
    // Failure paths per §3.16:
    //   - syntax error → 0 + PLUGIN015 diagnostic with translated span
    //   - valid statement but not expression → 0 + PLUGIN016 diagnostic
    linker.func_wrap(
        "env",
        "_emit_expr_from_source",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         source_lp: i32,
         origin_offset: i32|
         -> i32 {
            refuse_if_assemble_typed!(caller, "_emit_expr_from_source", 0);
            let source = match read_clean_string(&mut caller, source_lp) {
                Some(s) => s,
                None => return 0,
            };
            let origin = origin_offset.max(0) as usize;

            use crate::parser::fragment::{FragmentParser, SingleExpressionParse};
            let mark = crate::migrate::collector::mark();
            let result = FragmentParser::parse_single_expression(&source);

            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }

            match result {
                SingleExpressionParse::Expression(mut expr) => {
                    if let Some(origin) = a.fragment_origin.as_mut() {
                        origin.relocate_expression(&source, &mut expr, mark);
                    }
                    a.alloc_expr(expr)
                }
                SingleExpressionParse::StatementNotExpression => {
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN016".to_string(),
                        message: format!(
                            "StatementInExpressionContext: the source fragment passed to \
                             _emit_expr_from_source parses as a valid statement but not \
                             as an expression (typed-emission.md §3.16). Fragment: `{}`",
                            truncate_for_diagnostic(&source, 80)
                        ),
                        span_json: build_span_json(origin, origin + source.len()),
                    });
                    0
                }
                SingleExpressionParse::ParseError {
                    message,
                    byte_offset,
                } => {
                    let start = origin + byte_offset;
                    let end = origin + source.len();
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN015".to_string(),
                        message: format!(
                            "InvalidExpressionSource: source is not a syntactically valid \
                             Clean expression in fragment passed to _emit_expr_from_source: \
                             {} (fragment: `{}`)",
                            message,
                            truncate_for_diagnostic(&source, 80)
                        ),
                        span_json: build_span_json(start, end),
                    });
                    0
                }
            }
        },
    )?;

    // _stmt_block(ctx, stmts_json_lp) -> handle
    // stmts_json = [stmt_handle, ...] in order; each consumed.
    linker.func_wrap(
        "env",
        "_stmt_block",
        |mut caller: Caller<'_, PluginState>, ctx: i32, stmts_json_lp: i32| -> i32 {
            let stmts_json = match read_clean_string(&mut caller, stmts_json_lp) {
                Some(s) => s,
                None => return 0,
            };
            let handles = match decode_handle_array(&stmts_json) {
                Ok(h) => h,
                Err(_) => return 0,
            };
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }
            let mut stmts = Vec::with_capacity(handles.len());
            for h in handles {
                let s = take_or_return!(a, a.take_stmt(ctx, h));
                stmts.push(s);
            }
            // A "block" statement is represented as a While(true, body) would be
            // misleading; use the If statement with always-true condition would
            // also be misleading. The AST does not have a bare Block variant.
            // We use Expression { expr: Call("__block__", []) } as the outer
            // container and embed statements as nested structure through the
            // FunctionsBlock variant, which is the closest thing we have.
            //
            // Actually, looking at the AST, the cleanest representation for a
            // bare block of statements is to wrap them as the body of a synthetic
            // function stored as a PendingFunction in the arena — but that would
            // be confusing for callers that pass the handle to _stmt_if then_branch.
            //
            // The correct approach: store the block as a "block statement" by
            // using a synthetic Function whose body is the statement list, wrapped
            // as PendingFunction. When _stmt_if, _stmt_while, _stmt_for consume
            // a block handle, they call `flatten_block` which unwraps the synthetic
            // function body.
            //
            // This is done by allocating a PendingFunction with name="__block__",
            // void return, no params, and the statements as body.
            // The `flatten_block` helper then extracts just the body.
            let synthetic =
                Function::new("__block__".to_string(), Vec::new(), Type::Void, stmts, None);
            // We need to store this as a Stmt though, since _stmt_block returns
            // a stmt handle for consumption by other stmt constructors.
            // Solution: wrap in Statement::FunctionsBlock({synthetic}) — except
            // FunctionsBlock is a Vec<Function> and then we'd need to unwrap later.
            //
            // Simplest correct solution: use a dedicated "block" representation
            // via Statement::If with a literal `true` condition and no else branch.
            // This is semantically equivalent (always-executed sequence) and
            // `flatten_block` will detect and unwrap it.
            let block_stmt = Statement::If {
                condition: Expression::Literal(Value::Boolean(true)),
                then_branch: synthetic.body,
                else_branch: None,
                location: None,
            };
            a.alloc_stmt(block_stmt)
        },
    )?;

    Ok(())
}

/// Flatten a "block statement" into its constituent statements.
///
/// `_stmt_block` encodes a bare sequence of statements as:
///   `Statement::If { condition: true, then_branch: [stmts...], else_branch: None }`
///
/// When another constructor (e.g. `_stmt_if`, `_stmt_while`) consumes a block
/// handle, it calls this to extract the `Vec<Statement>`.
///
/// A non-block statement is wrapped in a single-element vec (natural behaviour).
fn flatten_block(stmt: Statement) -> Vec<Statement> {
    match stmt {
        Statement::If {
            condition: Expression::Literal(Value::Boolean(true)),
            then_branch,
            else_branch: None,
            ..
        } => then_branch,
        other => vec![other],
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// §4.1  Declaration emitters
// ─────────────────────────────────────────────────────────────────────────────

fn register_declaration_emitters(linker: &mut Linker<PluginState>) -> Result<()> {
    // _emit_function(ctx, name_lp, params_json_lp, return_type_handle, body_stmt_handle, flags)
    // flags: bit 0 = exported, bit 1 = BFS root, bit 2 = inline,
    //        bit 3 (8) = browser only, bit 4 (16) = request handler
    // return_type_handle = 0 → void
    // body_stmt_handle must be a block or single stmt
    linker.func_wrap(
        "env",
        "_emit_function",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         name_lp: i32,
         params_json_lp: i32,
         return_type_handle: i32,
         body_handle: i32,
         flags: i32|
         -> i32 {
            refuse_if_assemble_typed!(caller, "_emit_function", 1);
            // Read the function name up-front so failure diagnostics can name
            // the offending function. Without this, a silent `return 1` on
            // params/body decode would leave the plugin author staring at
            // "SEM007 Function '__foo' not found" at codegen time with no hint
            // that the compiler had earlier rejected the emission. Making these
            // failures loud (via emit_diagnostic → compiler diagnostic channel)
            // is the same architectural fix as the emit_arena-drain error from
            // 0.33.29 (fingerprint 4dad9b6a).
            let name = match read_clean_string(&mut caller, name_lp) {
                Some(s) if !s.is_empty() => s,
                _ => {
                    let a = arena!(caller);
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN017".to_string(),
                        message: format!(
                            "_emit_function: name pointer read failed (name_lp={}) — plugin passed an invalid or empty function name",
                            name_lp
                        ),
                        span_json: String::new(),
                    });
                    return 1;
                }
            };
            let params_json = match read_clean_string(&mut caller, params_json_lp) {
                Some(s) => s,
                None => {
                    let a = arena!(caller);
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN017".to_string(),
                        message: format!(
                            "_emit_function for `{}`: params_json pointer read failed (params_json_lp={})",
                            name, params_json_lp
                        ),
                        span_json: String::new(),
                    });
                    return 1;
                }
            };
            let param_descs = match decode_param_array(&params_json) {
                Ok(d) => d,
                Err(e) => {
                    let a = arena!(caller);
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN017".to_string(),
                        message: format!(
                            "_emit_function for `{}`: params_json is malformed: {:?}. Received: `{}`. Expected each entry to have {{\"name\": \"<name>\", \"type_handle\": <handle>}}.",
                            name, e, params_json
                        ),
                        span_json: String::new(),
                    });
                    return 1;
                }
            };

            let a = arena!(caller);
            if let Err(e) = a.check_ctx(ctx) {
                a.emit_diagnostic(EmitDiagnostic {
                    severity: 2,
                    code: "PLUGIN017".to_string(),
                    message: format!(
                        "_emit_function for `{}`: invalid arena ctx ({:?}). Plugin must call this from an active expand/assemble slot.",
                        name, e
                    ),
                    span_json: String::new(),
                });
                return 1;
            }

            // Decode return type (0 → Void)
            let return_type = if return_type_handle == 0 {
                Type::Void
            } else {
                match a.take_type(ctx, return_type_handle) {
                    Ok(t) => t,
                    Err(EmitError::HandleConsumed { handle }) => {
                        a.emit_plugin008(handle);
                        return 1;
                    }
                    Err(e) => {
                        a.emit_diagnostic(EmitDiagnostic {
                            severity: 2,
                            code: "PLUGIN017".to_string(),
                            message: format!(
                                "_emit_function for `{}`: cannot resolve return_type_handle={}: {:?}",
                                name, return_type_handle, e
                            ),
                            span_json: String::new(),
                        });
                        return 1;
                    }
                }
            };

            // Decode parameters
            let mut params = Vec::with_capacity(param_descs.len());
            for desc in param_descs {
                let param_type = match a.take_type(ctx, desc.type_handle) {
                    Ok(t) => t,
                    Err(EmitError::HandleConsumed { handle }) => {
                        a.emit_plugin008(handle);
                        return 1;
                    }
                    Err(e) => {
                        a.emit_diagnostic(EmitDiagnostic {
                            severity: 2,
                            code: "PLUGIN017".to_string(),
                            message: format!(
                                "_emit_function for `{}`: parameter `{}` has invalid type_handle={}: {:?}",
                                name, desc.name, desc.type_handle, e
                            ),
                            span_json: String::new(),
                        });
                        return 1;
                    }
                };
                let default_value = if desc.default_expr_handle != 0 {
                    match a.take_expr(ctx, desc.default_expr_handle) {
                        Ok(e) => Some(e),
                        Err(EmitError::HandleConsumed { handle }) => {
                            a.emit_plugin008(handle);
                            return 1;
                        }
                        Err(e) => {
                            a.emit_diagnostic(EmitDiagnostic {
                                severity: 2,
                                code: "PLUGIN017".to_string(),
                                message: format!(
                                    "_emit_function for `{}`: parameter `{}` has invalid default_expr_handle={}: {:?}",
                                    name, desc.name, desc.default_expr_handle, e
                                ),
                                span_json: String::new(),
                            });
                            return 1;
                        }
                    }
                } else {
                    None
                };
                let p = if let Some(dv) = default_value {
                    Parameter::new_with_default(desc.name, param_type, dv)
                } else {
                    Parameter::new(desc.name, param_type)
                };
                params.push(p);
            }

            // Decode body
            let body_stmt = match a.take_stmt(ctx, body_handle) {
                Ok(s) => s,
                Err(EmitError::HandleConsumed { handle }) => {
                    a.emit_plugin008(handle);
                    return 1;
                }
                Err(e) => {
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN017".to_string(),
                        message: format!(
                            "_emit_function for `{}`: cannot resolve body_handle={}: {:?}",
                            name, body_handle, e
                        ),
                        span_json: String::new(),
                    });
                    return 1;
                }
            };
            let body = flatten_block(body_stmt);

            // Build function
            let mut func = Function::new(name, params, return_type, body, None);
            if flags & 1 != 0 {
                func.visibility = Visibility::Public;
            }
            // bit 3 (8) = browser only: left out of server builds (gap UI-12).
            if flags & 8 != 0 {
                func.modifier = crate::ast::FunctionModifier::BrowserOnly;
            }
            // bit 4 (16) = request handler: the function runs while a
            // request is handled (a middleware step a route calls), so it
            // may read request-context values (CONC002).
            if flags & 16 != 0 {
                func.modifier = crate::ast::FunctionModifier::RequestHandler;
            }
            // bit 1 = async/background root — not directly mapped; ignored for now.
            // bit 2 = inline — FunctionModifier::Inline if we ever add it.

            a.expansion.functions.push(func);
            0 // success
        },
    )?;

    // _define_function(ctx, name_lp, params_json_lp, return_type_handle, body_stmt_handle, flags)
    //   -> function_handle (non-zero on success, 0 on failure)
    //
    // Sub-cycle 3 addition (typed-emission.md §3 / sub-cycle 2 design risk row
    // on PendingFunction). Same parameter shape as `_emit_function`, but:
    //   - the resulting Function is stored in the arena as a PendingFunction
    //     and a handle is returned to the caller (instead of being pushed to
    //     `expansion.functions`),
    //   - the handle MUST be consumed by `_emit_class` (as a method),
    //     `_emit_route` (as the handler), or any future bridge that takes a
    //     `function_handle`. An un-consumed handle is silently dropped at
    //     arena.finish() time and the function is not emitted.
    //
    // Rationale: under sub-cycle 2 a method body could only be supplied by
    // calling `_emit_function` first (which pushed it as a top-level function)
    // and then `_emit_class` consuming it back out. That worked but required
    // every method to transit through `expansion.functions`. `_define_function`
    // provides a direct allocation path: the plugin builds the method's body
    // without polluting the file scope.
    linker.func_wrap(
        "env",
        "_define_function",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         name_lp: i32,
         params_json_lp: i32,
         return_type_handle: i32,
         body_handle: i32,
         flags: i32|
         -> i32 {
            refuse_if_assemble_typed!(caller, "_define_function", 0);
            let name = match read_clean_string(&mut caller, name_lp) {
                Some(s) if !s.is_empty() => s,
                _ => return 0,
            };
            let params_json = match read_clean_string(&mut caller, params_json_lp) {
                Some(s) => s,
                None => return 0,
            };
            let param_descs = match decode_param_array(&params_json) {
                Ok(d) => d,
                Err(_) => return 0,
            };

            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 0;
            }

            // Return type (0 → Void).
            let return_type = if return_type_handle == 0 {
                Type::Void
            } else {
                match a.take_type(ctx, return_type_handle) {
                    Ok(t) => t,
                    Err(EmitError::HandleConsumed { handle }) => {
                        a.emit_plugin008(handle);
                        return 0;
                    }
                    Err(_) => return 0,
                }
            };

            // Parameters.
            let mut params = Vec::with_capacity(param_descs.len());
            for desc in param_descs {
                let param_type = match a.take_type(ctx, desc.type_handle) {
                    Ok(t) => t,
                    Err(EmitError::HandleConsumed { handle }) => {
                        a.emit_plugin008(handle);
                        return 0;
                    }
                    Err(_) => return 0,
                };
                let default_value = if desc.default_expr_handle != 0 {
                    match a.take_expr(ctx, desc.default_expr_handle) {
                        Ok(e) => Some(e),
                        Err(EmitError::HandleConsumed { handle }) => {
                            a.emit_plugin008(handle);
                            return 0;
                        }
                        Err(_) => return 0,
                    }
                } else {
                    None
                };
                let p = if let Some(dv) = default_value {
                    Parameter::new_with_default(desc.name, param_type, dv)
                } else {
                    Parameter::new(desc.name, param_type)
                };
                params.push(p);
            }

            // Body.
            let body_stmt = match a.take_stmt(ctx, body_handle) {
                Ok(s) => s,
                Err(EmitError::HandleConsumed { handle }) => {
                    a.emit_plugin008(handle);
                    return 0;
                }
                Err(_) => return 0,
            };
            let body = flatten_block(body_stmt);

            let mut func = Function::new(name, params, return_type, body, None);
            if flags & 1 != 0 {
                func.visibility = Visibility::Public;
            }
            // bit 3 (8) = browser only: left out of server builds (gap UI-12).
            if flags & 8 != 0 {
                func.modifier = crate::ast::FunctionModifier::BrowserOnly;
            }

            // Allocate as PendingFunction and return its handle.
            a.alloc_pending_function(func)
        },
    )?;

    // _emit_class(ctx, name_lp, class_json_lp, flags)
    linker.func_wrap(
        "env",
        "_emit_class",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         name_lp: i32,
         class_json_lp: i32,
         _flags: i32|
         -> i32 {
            refuse_if_assemble_typed!(caller, "_emit_class", 1);
            let name = match read_clean_string(&mut caller, name_lp) {
                Some(s) if !s.is_empty() => s,
                _ => fail_bridge!(
                    caller,
                    "_emit_class",
                    1,
                    "class name is empty or unreadable"
                ),
            };
            let class_json = match read_clean_string(&mut caller, class_json_lp) {
                Some(s) => s,
                None => fail_bridge!(caller, "_emit_class", 1, "class description is unreadable"),
            };
            let desc = match decode_class_desc(&class_json) {
                Ok(d) => d,
                Err(e) => fail_bridge!(
                    caller,
                    "_emit_class",
                    1,
                    format!("class description for `{}` is malformed: {:?}", name, e)
                ),
            };

            let a = arena!(caller);
            take_or_return!(a, a.check_ctx(ctx), 1);

            let mut class = Class::new(name, None);
            class.base_class = desc.parent;

            for fd in desc.fields {
                let field_type = take_or_return!(a, a.take_type(ctx, fd.type_handle), 1);
                let field = if fd.default_expr_handle != 0 {
                    let dv = take_or_return!(a, a.take_expr(ctx, fd.default_expr_handle), 1);
                    Field::new_with_default(fd.name, field_type, dv)
                } else {
                    Field::new(fd.name, field_type)
                };
                class.fields.push(field);
            }

            for md in desc.methods {
                let func = take_or_return!(a, a.take_pending_function(ctx, md.function_handle), 1);
                class.methods.push(func);
            }

            a.expansion.classes.push(class);
            0
        },
    )?;

    // _emit_external(ctx, name_lp, params_json_lp, return_type_handle, host_class_lp)
    //
    // Per typed-emission.md §3.3: when host_class_lp is non-empty, the compiler
    // checks it against the active build target's host class. A mismatch is
    // reported via PLUGIN007 (BridgeHostClassMismatchInEmission) and the
    // emission is refused.
    linker.func_wrap(
        "env",
        "_emit_external",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         name_lp: i32,
         params_json_lp: i32,
         return_type_handle: i32,
         host_class_lp: i32|
         -> i32 {
            refuse_if_assemble_typed!(caller, "_emit_external", 1);
            let name = match read_clean_string(&mut caller, name_lp) {
                Some(s) if !s.is_empty() => s,
                _ => return 1,
            };
            let params_json = match read_clean_string(&mut caller, params_json_lp) {
                Some(s) => s,
                None => return 1,
            };
            // host_class_lp may legitimately be 0 / empty (plugin did not
            // restrict to a host class); only enforce when non-empty.
            let host_class_decl = read_clean_string(&mut caller, host_class_lp);
            let param_descs = match decode_param_array(&params_json) {
                Ok(d) => d,
                Err(_) => return 1,
            };

            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 1;
            }

            // PLUGIN007 — host class mismatch check.
            if let Some(declared) = host_class_decl.as_deref() {
                if !declared.is_empty() {
                    let active =
                        crate::target_host_class_override().unwrap_or_else(|| "server".to_string());
                    if declared != active {
                        a.emit_diagnostic(EmitDiagnostic {
                            severity: 2,
                            code: "PLUGIN007".to_string(),
                            message: format!(
                                "BridgeHostClassMismatchInEmission: _emit_external declared \
                                 host_class=`{}` but the active build target host class is \
                                 `{}` (typed-emission.md §3.3, bridge-host-classes.md §2). \
                                 external function `{}` was refused.",
                                declared, active, name
                            ),
                            span_json: String::new(),
                        });
                        return 1;
                    }
                }
            }

            let return_type = if return_type_handle == 0 {
                Type::Void
            } else {
                match a.take_type(ctx, return_type_handle) {
                    Ok(t) => t,
                    Err(EmitError::HandleConsumed { handle }) => {
                        a.emit_plugin008(handle);
                        return 1;
                    }
                    Err(_) => return 1,
                }
            };

            let mut params = Vec::with_capacity(param_descs.len());
            for desc in param_descs {
                let param_type = match a.take_type(ctx, desc.type_handle) {
                    Ok(t) => t,
                    Err(EmitError::HandleConsumed { handle }) => {
                        a.emit_plugin008(handle);
                        return 1;
                    }
                    Err(_) => return 1,
                };
                params.push(Parameter::new(desc.name, param_type));
            }

            let ext = ExternalFunction::new(name, params, return_type, None);
            a.expansion.externals.push(ext);
            0
        },
    )?;

    // _emit_state_block(ctx, fields_json_lp)
    linker.func_wrap(
        "env",
        "_emit_state_block",
        |mut caller: Caller<'_, PluginState>, ctx: i32, fields_json_lp: i32| -> i32 {
            refuse_if_assemble_typed!(caller, "_emit_state_block", 1);
            let fields_json = match read_clean_string(&mut caller, fields_json_lp) {
                Some(s) => s,
                None => return 1,
            };
            let field_descs = match decode_state_fields(&fields_json) {
                Ok(d) => d,
                Err(_) => return 1,
            };

            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 1;
            }

            if a.expansion.state.is_some() {
                a.emit_diagnostic(EmitDiagnostic {
                    severity: 2,
                    code: "PLUGIN_DUPLICATE_STATE".to_string(),
                    message: "only one _emit_state_block call is allowed per expansion".to_string(),
                    span_json: String::new(),
                });
                return 1;
            }

            let mut state = StateBlock::new(StateScope::App, None);
            for desc in field_descs {
                let field_type = match a.take_type(ctx, desc.type_handle) {
                    Ok(t) => t,
                    Err(EmitError::HandleConsumed { handle }) => {
                        a.emit_plugin008(handle);
                        return 1;
                    }
                    Err(_) => return 1,
                };
                // default_expr_handle = 0 → use a zero-value expression
                let initializer = if desc.default_expr_handle != 0 {
                    match a.take_expr(ctx, desc.default_expr_handle) {
                        Ok(e) => e,
                        Err(EmitError::HandleConsumed { handle }) => {
                            a.emit_plugin008(handle);
                            return 1;
                        }
                        Err(_) => return 1,
                    }
                } else {
                    Expression::Literal(Value::None)
                };
                let decl = StateDeclaration::new(desc.name, field_type, initializer, None);
                state.declarations.push(decl);
            }
            a.expansion.state = Some(state);
            0
        },
    )?;

    // _emit_statement_into_start(ctx, stmt_handle)
    //
    // Accepts either a plain AST-statement arena handle OR a BATCH_TAG-marked
    // batch-statement handle (Amendment 4 §3.14 disambiguation, same rule as
    // `_emit_helpers_batch` and `_emit_class_full`). Plugins that assemble
    // program-start statements via `batch.stmt*` builders (e.g. frame.auth's
    // `emit_string_var` helper) had no way to feed those handles into this
    // bridge previously — every call surfaced as an opaque OutOfRange.
    //
    // Diagnostic parity with `_emit_statement_inline` (§3.5.1): every EmitError
    // variant emits a structured diagnostic so plugins get an actionable message
    // instead of an opaque `return=1`.
    linker.func_wrap(
        "env",
        "_emit_statement_into_start",
        |mut caller: Caller<'_, PluginState>, ctx: i32, stmt_handle: i32| -> i32 {
            refuse_if_assemble_typed!(caller, "_emit_statement_into_start", 1);
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 1;
            }
            let Some(stmt) =
                take_start_statement(a, ctx, stmt_handle, "_emit_statement_into_start")
            else {
                return 1;
            };
            a.push_start_stmt(stmt);
            0
        },
    )?;

    // _emit_statement_after_start(ctx, stmt_handle) — the same handles as
    // `_emit_statement_into_start`, but the statement runs AFTER the user's
    // `start:` body: a plugin's blocking run loop (frame.mcp's transport
    // loop). Registrations use `_emit_statement_into_start`, which runs
    // before the user's `start:` body (issue #138).
    linker.func_wrap(
        "env",
        "_emit_statement_after_start",
        |mut caller: Caller<'_, PluginState>, ctx: i32, stmt_handle: i32| -> i32 {
            refuse_if_assemble_typed!(caller, "_emit_statement_after_start", 1);
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 1;
            }
            let Some(stmt) =
                take_start_statement(a, ctx, stmt_handle, "_emit_statement_after_start")
            else {
                return 1;
            };
            a.push_after_start_stmt(stmt);
            0
        },
    )?;

    // _emit_statement_inline(ctx, stmt_handle) — Amendment 11 / §3.5.1
    // Sibling to _emit_statement_into_start: writes to expansion.statements
    // (inline splice at block's caller position) instead of
    // expansion.start_function.body (program-start).
    //
    // Accepts either a plain AST-statement arena handle OR a BATCH_TAG-marked
    // batch-statement handle (Amendment 4 §3.14 disambiguation).
    linker.func_wrap(
        "env",
        "_emit_statement_inline",
        |mut caller: Caller<'_, PluginState>, ctx: i32, stmt_handle: i32| -> i32 {
            refuse_if_assemble_typed!(caller, "_emit_statement_inline", 1);
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 1;
            }
            let stmt = if (stmt_handle & BATCH_TAG) != 0 {
                let batch_stmt = match a.take_batch_stmt(stmt_handle) {
                    Ok(s) => s,
                    Err(EmitError::HandleConsumed { handle }) => {
                        a.emit_plugin008(handle);
                        a.trip(
                            "_emit_statement_inline",
                            format!("consumed batch handle {}", handle),
                        );
                        return 1;
                    }
                    Err(e) => {
                        a.emit_diagnostic(EmitDiagnostic {
                            severity: 2,
                            code: e.error_code().to_string(),
                            message: format!("_emit_statement_inline: {:?}", e),
                            span_json: String::new(),
                        });
                        a.trip("_emit_statement_inline", format!("{:?}", e));
                        return 1;
                    }
                };
                match super::batch_schema::stmt_to_ast(batch_stmt) {
                    Ok(s) => s,
                    Err(e) => {
                        a.emit_diagnostic(EmitDiagnostic {
                            severity: 2,
                            code: "PLUGIN013".to_string(),
                            message: format!("_emit_statement_inline: {}", e.message()),
                            span_json: String::new(),
                        });
                        a.trip("_emit_statement_inline", e.message().to_string());
                        return 1;
                    }
                }
            } else {
                match a.take_stmt(ctx, stmt_handle) {
                    Ok(s) => s,
                    Err(EmitError::StickyErrorActive) => return 1,
                    Err(EmitError::HandleConsumed { handle }) => {
                        a.emit_plugin008(handle);
                        a.trip(
                            "_emit_statement_inline",
                            format!("consumed handle {}", handle),
                        );
                        return 1;
                    }
                    Err(e) => {
                        a.emit_diagnostic(EmitDiagnostic {
                            severity: 2,
                            code: e.error_code().to_string(),
                            message: format!("_emit_statement_inline: {:?}", e),
                            span_json: String::new(),
                        });
                        a.trip("_emit_statement_inline", format!("{:?}", e));
                        return 1;
                    }
                }
            };
            a.push_inline_stmt(stmt);
            0
        },
    )?;

    // _emit_route(ctx, method_lp, path_lp, handler_function_handle, attrs_json_lp)
    // Sugar: consume handler, mark it public (exported), emit route stmt to start.
    linker.func_wrap(
        "env",
        "_emit_route",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         method_lp: i32,
         path_lp: i32,
         handler_handle: i32,
         _attrs_json_lp: i32|
         -> i32 {
            refuse_if_assemble_typed!(caller, "_emit_route", 1);
            let method = match read_clean_string(&mut caller, method_lp) {
                Some(s) if !s.is_empty() => s,
                _ => return 1,
            };
            let path = match read_clean_string(&mut caller, path_lp) {
                Some(s) if !s.is_empty() => s,
                _ => return 1,
            };

            let a = arena!(caller);
            let mut handler = match a.take_pending_function(ctx, handler_handle) {
                Ok(f) => f,
                Err(EmitError::HandleConsumed { handle }) => {
                    a.emit_plugin008(handle);
                    return 1;
                }
                Err(_) => return 1,
            };

            // Mark handler as exported.
            handler.visibility = Visibility::Public;
            let handler_name = handler.name.clone();
            a.expansion.functions.push(handler);

            // Emit `_http_route(method, path, handler_name)` into start.
            let route_stmt = Statement::Expression {
                expr: Expression::call(
                    "_http_route".to_string(),
                    vec![
                        Expression::Literal(Value::String(method)),
                        Expression::Literal(Value::String(path)),
                        Expression::variable(handler_name),
                    ],
                ),
                location: None,
            };
            a.push_start_stmt(route_stmt);
            0
        },
    )?;

    // _emit_artifact_directive(ctx, artifact_json_lp)
    // Appends to expansion.artifacts (Vec<serde_json::Value> raw payloads).
    // We store as Statement::Expression with a call to "__artifact__" for now;
    // when PluginExpansion gains an `artifacts` field this becomes a direct push.
    linker.func_wrap(
        "env",
        "_emit_artifact_directive",
        |mut caller: Caller<'_, PluginState>, ctx: i32, artifact_json_lp: i32| -> i32 {
            refuse_if_assemble_typed!(caller, "_emit_artifact_directive", 1);
            let artifact_json = match read_clean_string(&mut caller, artifact_json_lp) {
                Some(s) if !s.is_empty() => s,
                _ => return 1,
            };
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 1;
            }
            // Store raw JSON as a statement that the expander can inspect.
            let stmt = Statement::Expression {
                expr: Expression::call(
                    "__artifact_directive__".to_string(),
                    vec![Expression::Literal(Value::String(artifact_json))],
                ),
                location: None,
            };
            a.push_inline_stmt(stmt);
            0
        },
    )?;

    // _inject_source_file(ctx, virtual_path_lp, content_lp) -> i32
    //
    // One of two legal typed-emission bridges inside `assemble_typed` (the
    // other is `_transform_source_file`, defined below). Appends a synthetic
    // Clean source file to the arena's `injected_sources`, which
    // `wasm_adapter::call_assemble_typed` folds into the returned
    // `AssembleOutput.injected_sources`.
    //
    // Failure modes (each trips sticky-error via PLUGIN014):
    //  - either LP-string is unreadable or empty
    //  - virtual_path collides with a path already registered in this arena
    //
    // Returns 0 on success, 1 on failure. See
    // `foundation/spec/framework/contracts/assemble.md` §6.1.
    linker.func_wrap(
        "env",
        "_inject_source_file",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         virtual_path_lp: i32,
         content_lp: i32|
         -> i32 {
            let virtual_path = match read_clean_string(&mut caller, virtual_path_lp) {
                Some(s) if !s.is_empty() => s,
                _ => {
                    let a = arena!(caller);
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN014".to_string(),
                        message: "_inject_source_file: virtual_path_lp is empty or unreadable — \
                             expected a length-prefixed non-empty Clean source path (see \
                             foundation/spec/framework/contracts/assemble.md §6.1)"
                            .to_string(),
                        span_json: String::new(),
                    });
                    a.trip("_inject_source_file", "virtual_path empty");
                    return 1;
                }
            };
            let content = match read_clean_string(&mut caller, content_lp) {
                Some(s) if !s.is_empty() => s,
                _ => {
                    let a = arena!(caller);
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN014".to_string(),
                        message: format!(
                            "_inject_source_file for `{}`: content_lp is empty or unreadable — \
                             expected a length-prefixed non-empty Clean source string",
                            virtual_path
                        ),
                        span_json: String::new(),
                    });
                    a.trip("_inject_source_file", "content empty");
                    return 1;
                }
            };
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 1;
            }
            // Collision check against prior injections in this same call.
            if a.injected_sources
                .iter()
                .any(|src| src.virtual_path == virtual_path)
            {
                a.emit_diagnostic(EmitDiagnostic {
                    severity: 2,
                    code: "PLUGIN014".to_string(),
                    message: format!(
                        "_inject_source_file: virtual_path `{}` already registered in this \
                         assemble_typed call (assemble.md §6.1 requires uniqueness within the \
                         call)",
                        virtual_path
                    ),
                    span_json: String::new(),
                });
                a.trip(
                    "_inject_source_file",
                    format!("duplicate virtual_path `{}`", virtual_path),
                );
                return 1;
            }
            a.injected_sources
                .push(crate::plugins::plugin_abi::InjectedSource {
                    virtual_path,
                    content,
                });
            0
        },
    )?;

    // _transform_source_file(ctx, path_lp, new_content_lp) -> i32
    //
    // Companion of `_inject_source_file`: the second legal typed-emission
    // bridge inside `assemble_typed`. Records a replacement content for an
    // existing discovered source file. The compilation pipeline applies these
    // via the transformed_sources fold in `multi_file_compiler.rs` before HIR
    // is built, so the plugin can rename user-scope symbols (e.g. rewrite a
    // companion page's `any load(Request r)` to a per-page name like
    // `any pages_index_load(Request r)`) and reference the renamed names from
    // an injected router module — resolving the multi-page global-symbol
    // collision that motivated this bridge.
    //
    // Failure modes (each trips sticky-error via PLUGIN014):
    //  - either LP-string is unreadable or empty
    //  - path collides with a path already registered in this arena's
    //    transformed_sources (same call, same file recorded twice)
    //
    // Note: collisions against `injected_sources` are NOT rejected here —
    // `_inject_source_file` requires a *virtual* path (a path not present in
    // the discovered set), whereas `_transform_source_file` targets *existing*
    // discovered paths. They occupy different namespaces on the plugin side.
    // Downstream, `multi_file_compiler.rs` only replaces content for paths it
    // already knows about; transforms targeting unknown paths are silently
    // dropped by design (same behavior as v1 `transformed_sources`).
    //
    // Returns 0 on success, 1 on failure. See
    // `foundation/spec/framework/contracts/assemble.md` §6.1.
    linker.func_wrap(
        "env",
        "_transform_source_file",
        |mut caller: Caller<'_, PluginState>, ctx: i32, path_lp: i32, new_content_lp: i32| -> i32 {
            let path = match read_clean_string(&mut caller, path_lp) {
                Some(s) if !s.is_empty() => s,
                _ => {
                    let a = arena!(caller);
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN014".to_string(),
                        message: "_transform_source_file: path_lp is empty or unreadable — \
                             expected a length-prefixed non-empty Clean source path (see \
                             foundation/spec/framework/contracts/assemble.md §6.1)"
                            .to_string(),
                        span_json: String::new(),
                    });
                    a.trip("_transform_source_file", "path empty");
                    return 1;
                }
            };
            let new_content = match read_clean_string(&mut caller, new_content_lp) {
                Some(s) if !s.is_empty() => s,
                _ => {
                    let a = arena!(caller);
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN014".to_string(),
                        message: format!(
                            "_transform_source_file for `{}`: new_content_lp is empty or \
                             unreadable — expected a length-prefixed non-empty Clean source \
                             string",
                            path
                        ),
                        span_json: String::new(),
                    });
                    a.trip("_transform_source_file", "new_content empty");
                    return 1;
                }
            };
            let a = arena!(caller);
            if a.check_ctx(ctx).is_err() {
                return 1;
            }
            if a.transformed_sources.iter().any(|src| src.path == path) {
                a.emit_diagnostic(EmitDiagnostic {
                    severity: 2,
                    code: "PLUGIN014".to_string(),
                    message: format!(
                        "_transform_source_file: path `{}` already transformed in this \
                         assemble_typed call (assemble.md §6.1 requires each file be \
                         transformed at most once per call)",
                        path
                    ),
                    span_json: String::new(),
                });
                a.trip(
                    "_transform_source_file",
                    format!("duplicate path `{}`", path),
                );
                return 1;
            }
            a.transformed_sources
                .push(crate::plugins::plugin_abi::TransformedSource {
                    path,
                    content: new_content,
                });
            0
        },
    )?;

    // _emit_capability(ctx, spec_lp) -> err
    //
    // Amendment 13 / typed-emission.md §3.18. Plugins may declare top-level
    // `can Name:` capability contracts. `spec_lp` is an LP-string pointer to
    // JSON with the shape
    //   { "name": "<Cap>",
    //     "methods": [ {"name":..., "params":[{name,type}], "return_type":...}, ... ] }
    //
    // v1 is contract-only: method entries carry no `body`. The compiler
    // dedups capability declarations with the same name and matching
    // signature; a name collision with a different signature raises PLUGIN002
    // during the expander's merge (see `merge_capability` in expander.rs).
    // Structural bridge — refuses in the `assemble_typed` slot with PLUGIN018.
    linker.func_wrap(
        "env",
        "_emit_capability",
        |mut caller: Caller<'_, PluginState>, ctx: i32, spec_lp: i32| -> i32 {
            refuse_if_assemble_typed!(caller, "_emit_capability", 1);
            let json = match read_clean_string(&mut caller, spec_lp) {
                Some(s) => s,
                None => {
                    let a = arena!(caller);
                    a.emit_diagnostic(EmitDiagnostic {
                        severity: 2,
                        code: "PLUGIN017".to_string(),
                        message: format!(
                            "_emit_capability: spec_lp={} points to unreadable memory (expected LP-string capability spec).",
                            spec_lp
                        ),
                        span_json: String::new(),
                    });
                    return 1;
                }
            };
            let a = arena!(caller);
            if let Err(e) = a.check_ctx(ctx) {
                a.emit_diagnostic(EmitDiagnostic {
                    severity: 2,
                    code: "PLUGIN017".to_string(),
                    message: format!(
                        "_emit_capability: invalid arena ctx ({:?}). Plugin must call this from an active expand/assemble slot.",
                        e
                    ),
                    span_json: String::new(),
                });
                return 1;
            }
            let spec_len = json.len();
            let spec = match parse_capability_spec(&json) {
                Ok(s) => s,
                Err(e) => {
                    emit_plugin013(a, &e, spec_len);
                    return 1;
                }
            };
            let cap = match capability_to_ast(spec) {
                Ok(c) => c,
                Err(e) => {
                    emit_plugin013(a, &e, spec_len);
                    return 1;
                }
            };
            a.expansion.capabilities.push(cap);
            0
        },
    )?;

    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// §4.4  Batch emitters (Amendment 3 §3.12 / §3.13 — Landing C2)
// ─────────────────────────────────────────────────────────────────────────────

/// Build a span JSON payload with `source="batch_spec"` (Amendment 3 §5).
/// `end` may equal `start` when only a position, not a range, is known.
fn build_batch_span_json(start: usize, end: usize) -> String {
    format!(
        "{{\"start\":{},\"end\":{},\"source\":\"batch_spec\"}}",
        start, end
    )
}

/// Emit a PLUGIN013 diagnostic for a `BatchSchemaError`.
fn emit_plugin013(arena: &mut super::arena::EmitArena, err: &BatchSchemaError, spec_len: usize) {
    let (start, end) = match err.byte_offset() {
        Some(off) => (off, off),
        None => (0, spec_len),
    };
    arena.emit_diagnostic(EmitDiagnostic {
        severity: 2,
        code: "PLUGIN013".to_string(),
        message: format!("InvalidBatchSpec: {}", err.message()),
        span_json: build_batch_span_json(start, end),
    });
}

fn register_batch_emitters(linker: &mut Linker<PluginState>) -> Result<()> {
    // _emit_helpers_batch(ctx, spec_handle_or_lp, flags) -> err
    //   flags: bit 0 = BFS root per function, bit 1 = private
    //
    // Amendment 3 §3.12, widened by Amendment 4 §3.14 to accept either:
    //   - an LP-string pointer to JSON (Amendment 3 path — unchanged)
    //   - a batch_spec_handle built via batch.spec() (Amendment 4 path)
    //
    // Disambiguation: if `(spec_handle_or_lp & BATCH_TAG) != 0`, it is a batch
    // handle. Otherwise it is an LP pointer. See arena.rs doc for rationale.
    linker.func_wrap(
        "env",
        "_emit_helpers_batch",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         spec_handle_or_lp: i32,
         flags: i32|
         -> i32 {
            refuse_if_assemble_typed!(caller, "_emit_helpers_batch", 1);
            let a = arena!(caller);
            if let Err(e) = a.check_ctx(ctx) {
                a.emit_diagnostic(EmitDiagnostic {
                    severity: 2,
                    code: "PLUGIN017".to_string(),
                    message: format!(
                        "_emit_helpers_batch: invalid arena ctx ({:?}). Plugin must call this from an active expand/assemble slot.",
                        e
                    ),
                    span_json: String::new(),
                });
                return 1;
            }

            // ── Resolve the spec from either path ────────────────────────────
            let batch = if (spec_handle_or_lp & BATCH_TAG) != 0 {
                // Amendment 4 handle path — the batch node may be a
                // `BatchExpr::StringLit` wrapper carrying the batch-spec JSON
                // (plugins that assemble the spec at runtime have no other way
                // to lift a Clean `string` into an i32-typed bridge argument).
                // Mirrors the same treatment applied to `_emit_class_full`.
                let is_string_lit = {
                    use super::arena::BatchNode;
                    use super::batch_schema::BatchExpr;
                    matches!(
                        a.peek_batch_node(spec_handle_or_lp),
                        Some(BatchNode::Expr(BatchExpr::StringLit { .. }))
                    )
                };
                if is_string_lit {
                    let json = match a.take_batch_expr(spec_handle_or_lp) {
                        Ok(super::batch_schema::BatchExpr::StringLit { value }) => value,
                        Ok(_) => unreachable!("peek guaranteed StringLit"),
                        Err(super::error::EmitError::HandleConsumed { handle }) => {
                            a.emit_plugin008(handle);
                            return 1;
                        }
                        Err(e) => {
                            a.emit_diagnostic(super::error::EmitDiagnostic {
                                severity: 2,
                                code: "PLUGIN013".to_string(),
                                message: format!(
                                    "InvalidBatchSpec: _emit_helpers_batch handle error: {:?}",
                                    e
                                ),
                                span_json: r#"{"start":0,"end":0,"source":"plugin"}"#.to_string(),
                            });
                            return 1;
                        }
                    };
                    let spec_len = json.len();
                    match parse_batch_spec(&json) {
                        Ok(b) => b,
                        Err(e) => {
                            emit_plugin013(a, &e, spec_len);
                            return 1;
                        }
                    }
                } else {
                    let spec = match a.take_batch_spec(spec_handle_or_lp) {
                        Ok(s) => s,
                        Err(super::error::EmitError::HandleConsumed { handle }) => {
                            a.emit_plugin008(handle);
                            return 1;
                        }
                        Err(e) => {
                            a.emit_diagnostic(super::error::EmitDiagnostic {
                                severity: 2,
                                code: "PLUGIN013".to_string(),
                                message: format!(
                                    "InvalidBatchSpec: _emit_helpers_batch handle error: {:?}",
                                    e
                                ),
                                span_json: r#"{"start":0,"end":0,"source":"plugin"}"#.to_string(),
                            });
                            return 1;
                        }
                    };
                    spec
                }
            } else {
                // Amendment 3 LP-string JSON path. The borrow of `a` ends at the
                // closing brace of the `if` arm above; Rust releases it here so
                // we can borrow `caller` to read WASM memory.
                let json = match read_clean_string(&mut caller, spec_handle_or_lp) {
                    Some(s) => s,
                    None => {
                        let a = arena!(caller);
                        a.emit_diagnostic(EmitDiagnostic {
                            severity: 2,
                            code: "PLUGIN017".to_string(),
                            message: format!(
                                "_emit_helpers_batch: spec_handle_or_lp={} points to unreadable memory (expected LP-string). If this was intended as a batch handle, the BATCH_TAG bit was not set.",
                                spec_handle_or_lp
                            ),
                            span_json: String::new(),
                        });
                        return 1;
                    }
                };
                let spec_len = json.len();
                let a = arena!(caller);
                match parse_batch_spec(&json) {
                    Ok(b) => b,
                    Err(e) => {
                        emit_plugin013(a, &e, spec_len);
                        return 1;
                    }
                }
            };

            // ── Batch limit (§3.12, both paths) ──────────────────────────────
            let a = arena!(caller);
            if batch.functions.len() > BATCH_FUNCTION_LIMIT {
                let e = BatchSchemaError::BatchLimit {
                    count: batch.functions.len(),
                    limit: BATCH_FUNCTION_LIMIT,
                };
                // spec_len is unknown for the handle path; use 0.
                emit_plugin013(a, &e, 0);
                return 1;
            }

            // ── Flag bits per Amendment 3 §3.12 ──────────────────────────────
            let private = (flags & 2) != 0;
            let exported = !private;

            // ── Convert each function ─────────────────────────────────────────
            for (idx, mut f) in batch.functions.into_iter().enumerate() {
                // Amendment 12 §3.14: resolve BatchFunction body_handle (from
                // batch.func2's from_source_handle path) into a concrete AST
                // body before conversion. Mirrors the class-method path below.
                let body_source = f.body.take();
                let body_handle = f.body_handle;
                let name = f.name.clone();
                let resolved_body = match (body_source, body_handle) {
                    (Some(stmts), None) => {
                        let mut collected = Vec::with_capacity(stmts.len());
                        for s in stmts {
                            match super::batch_schema::stmt_to_ast(s) {
                                Ok(ast) => collected.push(ast),
                                Err(e) => {
                                    let wrapped = BatchSchemaError::Json {
                                        message: format!(
                                            "function[{}] `{}`: {}",
                                            idx,
                                            name,
                                            e.message()
                                        ),
                                        byte_offset: None,
                                    };
                                    emit_plugin013(a, &wrapped, 0);
                                    return 1;
                                }
                            }
                        }
                        collected
                    }
                    (None, Some(handle)) => {
                        // Consume the stmt handle from the arena. This is the
                        // Amendment 12 composition with §3.11 for top-level
                        // functions (mirrors the class-method §3.13 path).
                        match a.take_stmt(ctx, handle) {
                            Ok(stmt) => flatten_block(stmt),
                            Err(super::error::EmitError::HandleConsumed { handle }) => {
                                a.emit_plugin008(handle);
                                return 1;
                            }
                            Err(e) => {
                                let wrapped = BatchSchemaError::UnresolvedBodyHandle {
                                    handle,
                                    reason: format!("{:?}", e),
                                };
                                emit_plugin013(a, &wrapped, 0);
                                return 1;
                            }
                        }
                    }
                    (Some(_), Some(_)) => {
                        let wrapped = BatchSchemaError::Json {
                            message: format!(
                                "function[{}] `{}`: both `body` and `body_handle` are set; \
                                 exactly one required",
                                idx, name
                            ),
                            byte_offset: None,
                        };
                        emit_plugin013(a, &wrapped, 0);
                        return 1;
                    }
                    (None, None) => {
                        let wrapped = BatchSchemaError::Json {
                            message: format!(
                                "function[{}] `{}`: neither `body` nor `body_handle` is set",
                                idx, name
                            ),
                            byte_offset: None,
                        };
                        emit_plugin013(a, &wrapped, 0);
                        return 1;
                    }
                };
                let func = match super::batch_schema::function_to_ast_with_body(
                    f.name,
                    f.params,
                    f.return_type,
                    resolved_body,
                    exported,
                ) {
                    Ok(f) => f,
                    Err(e) => {
                        let wrapped = BatchSchemaError::Json {
                            message: format!("function[{}]: {}", idx, e.message()),
                            byte_offset: None,
                        };
                        emit_plugin013(a, &wrapped, 0);
                        return 1;
                    }
                };
                let mut func = func;
                // bit 3 (8) = browser only, as for `_emit_function` (gap UI-12).
                if flags & 8 != 0 {
                    func.modifier = crate::ast::FunctionModifier::BrowserOnly;
                }
                a.expansion.functions.push(func);
            }

            0 // success
        },
    )?;

    // _emit_class_full(ctx, class_handle_or_lp, flags) -> err
    //   flags: bit 0 = exported (Visibility::Public for methods)
    //
    // Amendment 3 §3.13, widened by Amendment 4 §3.14 to accept either:
    //   - an LP-string pointer to JSON (Amendment 3 path — unchanged)
    //   - a batch_spec_handle built via batch.class() (Amendment 4 path)
    //
    // Disambiguation: same BATCH_TAG bit-check as _emit_helpers_batch.
    linker.func_wrap(
        "env",
        "_emit_class_full",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         class_handle_or_lp: i32,
         flags: i32|
         -> i32 {
            refuse_if_assemble_typed!(caller, "_emit_class_full", 1);
            let a = arena!(caller);
            if let Err(e) = a.check_ctx(ctx) {
                a.emit_diagnostic(EmitDiagnostic {
                    severity: 2,
                    code: "PLUGIN017".to_string(),
                    message: format!(
                        "_emit_class_full: invalid arena ctx ({:?}). Plugin must call this from an active expand/assemble slot.",
                        e
                    ),
                    span_json: String::new(),
                });
                return 1;
            }

            // ── Resolve class spec from either path ───────────────────────────
            let class_spec: ClassSpec = if (class_handle_or_lp & BATCH_TAG) != 0 {
                // Amendment 4 handle path — the batch node may be a
                // `BatchExpr::StringLit` wrapper carrying the class-spec JSON
                // (plugins that assemble the spec at runtime have no other way
                // to lift a Clean `string` into an i32-typed bridge argument).
                // Peek at the node kind: if it's a StringLit, consume it and
                // route through the JSON parse path; otherwise fall back to
                // the batch.class() builder path.
                let is_string_lit = {
                    use super::arena::BatchNode;
                    use super::batch_schema::BatchExpr;
                    matches!(
                        a.peek_batch_node(class_handle_or_lp),
                        Some(BatchNode::Expr(BatchExpr::StringLit { .. }))
                    )
                };
                if is_string_lit {
                    let json = match a.take_batch_expr(class_handle_or_lp) {
                        Ok(super::batch_schema::BatchExpr::StringLit { value }) => value,
                        Ok(_) => unreachable!("peek guaranteed StringLit"),
                        Err(super::error::EmitError::HandleConsumed { handle }) => {
                            a.emit_plugin008(handle);
                            return 1;
                        }
                        Err(e) => {
                            a.emit_diagnostic(super::error::EmitDiagnostic {
                                severity: 2,
                                code: "PLUGIN013".to_string(),
                                message: format!(
                                    "InvalidBatchSpec: _emit_class_full handle error: {:?}",
                                    e
                                ),
                                span_json: r#"{"start":0,"end":0,"source":"plugin"}"#
                                    .to_string(),
                            });
                            return 1;
                        }
                    };
                    let spec_len = json.len();
                    match parse_class_spec_with_entries(&json) {
                        Ok(c) => c,
                        Err(e) => {
                            emit_plugin013(a, &e, spec_len);
                            return 1;
                        }
                    }
                } else {
                    let builder_class = match a.take_batch_class_spec(class_handle_or_lp) {
                        Ok(c) => c,
                        Err(super::error::EmitError::HandleConsumed { handle }) => {
                            a.emit_plugin008(handle);
                            return 1;
                        }
                        Err(e) => {
                            a.emit_diagnostic(super::error::EmitDiagnostic {
                                severity: 2,
                                code: "PLUGIN013".to_string(),
                                message: format!(
                                    "InvalidBatchSpec: _emit_class_full handle error: {:?}",
                                    e
                                ),
                                span_json: r#"{"start":0,"end":0,"source":"plugin"}"#
                                    .to_string(),
                            });
                            return 1;
                        }
                    };
                    // Convert BatchBuilderClass to ClassSpec (same field layout).
                    // Builder path pre-dates Amendment 10; no from_spec entries.
                    // `cans` is only reachable via the LP-string JSON path today
                    // (no builder-side accessor); the builder-constructed class
                    // stays empty. Frame.data uses the LP-string path per
                    // main.cln:2824.
                    ClassSpec {
                        name: builder_class.name,
                        parent: builder_class.parent,
                        fields: builder_class.fields,
                        methods: builder_class.methods,
                        cans: Vec::new(),
                        table_name: None,
                        extend: None,
                        method_entries: None,
                    }
                }
            } else {
                // Amendment 3 LP-string JSON path, extended by Amendment 10.
                // Borrow of `a` ends above.
                let json = match read_clean_string(&mut caller, class_handle_or_lp) {
                    Some(s) => s,
                    None => {
                        let a = arena!(caller);
                        a.emit_diagnostic(EmitDiagnostic {
                            severity: 2,
                            code: "PLUGIN017".to_string(),
                            message: format!(
                                "_emit_class_full: class_handle_or_lp={} points to unreadable memory (expected LP-string). If this was intended as a batch handle, the BATCH_TAG bit was not set.",
                                class_handle_or_lp
                            ),
                            span_json: String::new(),
                        });
                        return 1;
                    }
                };
                let spec_len = json.len();
                let a = arena!(caller);
                match parse_class_spec_with_entries(&json) {
                    Ok(c) => c,
                    Err(e) => {
                        emit_plugin013(a, &e, spec_len);
                        return 1;
                    }
                }
            };

            let a = arena!(caller);
            // spec_len is 0 for the handle path (no JSON to point into);
            // emit_plugin013 uses this for the span end byte in batch_spec spans.
            // For the JSON path, spec_len was set inside the else-branch above and
            // is no longer in scope — use 0 uniformly here since the class-spec
            // body-resolution errors below are not JSON-position errors.
            let spec_len: usize = 0;

            // Amendment 10 §3.17: expand `method_entries` (from parse_class_spec_with_entries)
            // into concrete `BatchMethod`s. Inline entries pass through unchanged;
            // FromSpec entries are expanded against class fields + table_name.
            let mut class_spec = class_spec;
            if let Some(entries) = class_spec.method_entries.take() {
                let class_name = class_spec.name.clone();
                let table_name = class_spec.table_name.clone();
                let fields_snapshot = class_spec.fields.clone();
                let mut expanded_methods = Vec::new();
                for (ei, entry) in entries.into_iter().enumerate() {
                    match entry {
                        BatchMethodEntry::Inline(m) => expanded_methods.push(m),
                        BatchMethodEntry::FromSpec { template } => {
                            match expand_from_spec(
                                &template,
                                &class_name,
                                table_name.as_deref(),
                                &fields_snapshot,
                            ) {
                                Ok(mut ms) => expanded_methods.append(&mut ms),
                                Err(msg) => {
                                    let wrapped = BatchSchemaError::Json {
                                        message: format!(
                                            "method_entries[{}] from_spec: {}",
                                            ei, msg
                                        ),
                                        byte_offset: None,
                                    };
                                    emit_plugin013(a, &wrapped, spec_len);
                                    return 1;
                                }
                            }
                        }
                    }
                }
                class_spec.methods = expanded_methods;
            }

            let methods_taken: Vec<super::batch_schema::BatchMethod> =
                std::mem::take(&mut class_spec.methods);

            let mut method_bodies: Vec<Vec<crate::ast::Statement>> =
                Vec::with_capacity(methods_taken.len());
            // Keep method headers (name/params/return_type) parallel to bodies.
            let mut method_headers: Vec<super::batch_schema::BatchMethod> =
                Vec::with_capacity(methods_taken.len());

            for (mi, mut m) in methods_taken.into_iter().enumerate() {
                let body_source = m.body.take();
                let body_handle = m.body_handle;
                let name = m.name.clone();
                let body = match (body_source, body_handle) {
                    (Some(stmts), None) => {
                        let mut collected = Vec::with_capacity(stmts.len());
                        for s in stmts {
                            match stmt_to_ast(s) {
                                Ok(ast) => collected.push(ast),
                                Err(e) => {
                                    let wrapped = BatchSchemaError::Json {
                                        message: format!(
                                            "method[{}] `{}`: {}",
                                            mi,
                                            name,
                                            e.message()
                                        ),
                                        byte_offset: None,
                                    };
                                    emit_plugin013(a, &wrapped, spec_len);
                                    return 1;
                                }
                            }
                        }
                        collected
                    }
                    (None, Some(handle)) => {
                        // §3.13 composition. The body_handle field accepts:
                        //   - an arena stmt handle (from _emit_stmt_from_source per §3.11)
                        //   - a batch stmt handle (from _batch_stmtBlock / batch stmt builders
                        //     per §3.14). Spec line 417 & 483 describe this as a
                        //     "_stmt_block handle" which under Am 4 is a batch handle.
                        //
                        // Dispatch on the BATCH_TAG bit (arena.rs is_batch_handle).
                        // Prior to this fix, take_stmt was called unconditionally and
                        // batch-tagged values decoded as bogus arena indices producing
                        // `OutOfRange { handle: 16777XXX }` (PLUGIN013) or PLUGIN008 on
                        // an unrelated already-consumed arena slot. Broke every
                        // frame.data class method whose body is built via sblk()
                        // (BatchNode::Stmt::Block), e.g. build_save_body.
                        if super::arena::EmitArena::is_batch_handle(handle) {
                            match a.take_batch_stmt(handle) {
                                Ok(bstmt) => {
                                    match super::batch_schema::stmt_to_ast(bstmt) {
                                        Ok(stmt) => flatten_block(stmt),
                                        Err(e) => {
                                            let wrapped = BatchSchemaError::Json {
                                                message: format!(
                                                    "method[{}] `{}` batch body: {}",
                                                    mi, name, e.message()
                                                ),
                                                byte_offset: None,
                                            };
                                            emit_plugin013(a, &wrapped, spec_len);
                                            return 1;
                                        }
                                    }
                                }
                                Err(EmitError::HandleConsumed { handle }) => {
                                    a.emit_plugin008(handle);
                                    return 1;
                                }
                                Err(e) => {
                                    let wrapped = BatchSchemaError::UnresolvedBodyHandle {
                                        handle,
                                        reason: format!("{:?}", e),
                                    };
                                    emit_plugin013(a, &wrapped, spec_len);
                                    return 1;
                                }
                            }
                        } else {
                            match a.take_stmt(ctx, handle) {
                                Ok(stmt) => flatten_block(stmt),
                                Err(EmitError::HandleConsumed { handle }) => {
                                    a.emit_plugin008(handle);
                                    return 1;
                                }
                                Err(e) => {
                                    let wrapped = BatchSchemaError::UnresolvedBodyHandle {
                                        handle,
                                        reason: format!("{:?}", e),
                                    };
                                    emit_plugin013(a, &wrapped, spec_len);
                                    return 1;
                                }
                            }
                        }
                    }
                    (Some(_), Some(_)) => {
                        let wrapped = BatchSchemaError::Json {
                            message: format!(
                                "method[{}] `{}`: both `body` and `body_handle` are set; exactly one required",
                                mi, name
                            ),
                            byte_offset: None,
                        };
                        emit_plugin013(a, &wrapped, spec_len);
                        return 1;
                    }
                    (None, None) => {
                        let wrapped = BatchSchemaError::Json {
                            message: format!(
                                "method[{}] `{}`: neither `body` nor `body_handle` is set",
                                mi, name
                            ),
                            byte_offset: None,
                        };
                        emit_plugin013(a, &wrapped, spec_len);
                        return 1;
                    }
                };
                method_bodies.push(body);
                method_headers.push(m);
            }

            // Restore method headers so class_to_ast can consume them
            // alongside `method_bodies` (same order, same length).
            class_spec.methods = method_headers;

            let exported = (flags & 1) != 0;

            // 3. Build the AST class.
            let class = match class_to_ast(class_spec, method_bodies, exported) {
                Ok(c) => c,
                Err(e) => {
                    emit_plugin013(a, &e, spec_len);
                    return 1;
                }
            };

            a.expansion.classes.push(class);
            0
        },
    )?;

    // Silence unused-import warning for the crate-internal batch_schema
    // module when this bridge is compiled but tests are not.
    let _ = batch_schema::BATCH_FUNCTION_LIMIT;

    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// §4.5  Error reporting
// ─────────────────────────────────────────────────────────────────────────────

fn register_error_bridge(linker: &mut Linker<PluginState>) -> Result<()> {
    // _emit_error(ctx, severity_i32, code_lp, message_lp, span_lp) -> 0
    linker.func_wrap(
        "env",
        "_emit_error",
        |mut caller: Caller<'_, PluginState>,
         ctx: i32,
         severity: i32,
         code_lp: i32,
         message_lp: i32,
         span_lp: i32|
         -> i32 {
            let code = read_clean_string(&mut caller, code_lp).unwrap_or_default();
            let message = read_clean_string(&mut caller, message_lp).unwrap_or_default();
            let span_json = read_clean_string(&mut caller, span_lp).unwrap_or_default();
            let a = arena!(caller);
            // ctx validation: if ctx is wrong we still emit the diagnostic (the
            // call came from the plugin) but we don't set saw_error_severity via
            // the normal path — instead we emit a secondary PLUGIN_WRONG_CTX error.
            if a.check_ctx(ctx).is_err() {
                a.emit_diagnostic(EmitDiagnostic {
                    severity: 2,
                    code: "PLUGIN_WRONG_CTX".to_string(),
                    message: format!(
                        "_emit_error called with wrong ctx {} (expected {})",
                        ctx,
                        a.ctx_handle()
                    ),
                    span_json: String::new(),
                });
                return 0;
            }
            let sev = severity.clamp(1, 2) as u8;
            a.emit_diagnostic(EmitDiagnostic {
                severity: sev,
                code,
                message,
                span_json,
            });
            0
        },
    )?;
    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// §3.15  Sticky-error context bridges (Amendment 5 / Landing C4)
// ─────────────────────────────────────────────────────────────────────────────
//
// These bridges let plugins collapse per-bridge `if h == 0 return plugin_error(...)`
// scaffolding into a single check at the end of a helper. The arena tracks a
// per-ctx sticky-error flag; once tripped by any bridge failure, every subsequent
// bridge short-circuits (returns 0) via `check_ctx`. Plugins query the flag with
// `_ctx_had_error(ctx)` and, if desired, set a plugin-authored code + message
// for the auto-emitted first-failure diagnostic via `_ctx_set_error_context`.
//
// Contract details live in typed-emission.md §3.15.

fn register_ctx_error_bridges(linker: &mut Linker<PluginState>) -> Result<()> {
    // _ctx_had_error(ctx) -> integer  (1 if sticky-error set, else 0)
    //
    // Deliberately does NOT check ctx: a mismatched ctx also indicates an
    // error condition, and plugins should treat any non-zero return as
    // "bail out of this helper." So we return 1 for wrong-ctx too.
    linker.func_wrap(
        "env",
        "_ctx_had_error",
        |mut caller: Caller<'_, PluginState>, ctx: i32| -> i32 {
            let a = arena!(caller);
            if ctx != a.ctx_handle() {
                return 1;
            }
            a.had_error()
        },
    )?;

    // _ctx_set_error_context(ctx, code_lp, message_lp) -> 0
    //
    // Stores a (code, message) pair used when the NEXT bridge failure trips
    // the sticky flag. Empty code + empty message clears the context.
    // Silently ignored if sticky is already set (context only affects the
    // first trip, and we may already have used the previous context).
    linker.func_wrap(
        "env",
        "_ctx_set_error_context",
        |mut caller: Caller<'_, PluginState>, ctx: i32, code_lp: i32, message_lp: i32| -> i32 {
            let code = read_clean_string(&mut caller, code_lp).unwrap_or_default();
            let message = read_clean_string(&mut caller, message_lp).unwrap_or_default();
            let a = arena!(caller);
            if ctx != a.ctx_handle() {
                return 0;
            }
            if a.is_sticky() {
                return 0;
            }
            a.set_error_context(code, message);
            0
        },
    )?;

    // _ctx_clear_error(ctx) -> 0
    //
    // Resets the sticky flag AND the error context. After this call, the
    // arena is back in "ready" state and subsequent bridges will proceed
    // normally. Used by helper functions that want to attempt a recovery
    // path after a failed sub-emission — uncommon in practice.
    linker.func_wrap(
        "env",
        "_ctx_clear_error",
        |mut caller: Caller<'_, PluginState>, ctx: i32| -> i32 {
            let a = arena!(caller);
            if ctx != a.ctx_handle() {
                return 0;
            }
            a.clear_error();
            0
        },
    )?;

    Ok(())
}

// ─────────────────────────────────────────────────────────────────────────────
// Unit tests for bridges (invoke helpers directly, no WASM round-trip)
// ─────────────────────────────────────────────────────────────────────────────

/// Take the statement a start-emission bridge (`_emit_statement_into_start`,
/// `_emit_statement_after_start`) was given: a plain AST-statement handle or a
/// BATCH_TAG batch-statement handle. `None` after a diagnostic.
fn take_start_statement(
    a: &mut super::arena::EmitArena,
    ctx: i32,
    stmt_handle: i32,
    bridge: &'static str,
) -> Option<Statement> {
    let stmt = if (stmt_handle & BATCH_TAG) != 0 {
        let batch_stmt = match a.take_batch_stmt(stmt_handle) {
            Ok(s) => s,
            Err(EmitError::HandleConsumed { handle }) => {
                a.emit_plugin008(handle);
                a.trip(bridge, format!("consumed batch handle {}", handle));
                return None;
            }
            Err(e) => {
                a.emit_diagnostic(EmitDiagnostic {
                    severity: 2,
                    code: e.error_code().to_string(),
                    message: format!("{bridge}: {:?}", e),
                    span_json: String::new(),
                });
                a.trip(bridge, format!("{:?}", e));
                return None;
            }
        };
        match super::batch_schema::stmt_to_ast(batch_stmt) {
            Ok(s) => s,
            Err(e) => {
                a.emit_diagnostic(EmitDiagnostic {
                    severity: 2,
                    code: "PLUGIN013".to_string(),
                    message: format!("{bridge}: {}", e.message()),
                    span_json: String::new(),
                });
                a.trip(bridge, e.message().to_string());
                return None;
            }
        }
    } else {
        match a.take_stmt(ctx, stmt_handle) {
            Ok(s) => s,
            Err(EmitError::StickyErrorActive) => return None,
            Err(EmitError::HandleConsumed { handle }) => {
                a.emit_plugin008(handle);
                a.trip(bridge, format!("consumed handle {}", handle));
                return None;
            }
            Err(e) => {
                a.emit_diagnostic(EmitDiagnostic {
                    severity: 2,
                    code: e.error_code().to_string(),
                    message: format!("{bridge}: {:?}", e),
                    span_json: String::new(),
                });
                a.trip(bridge, format!("{:?}", e));
                return None;
            }
        }
    };
    Some(stmt)
}

#[cfg(test)]
mod tests {
    use super::super::arena::EmitArena;
    use super::super::json::decode_handle_array;
    use super::*;
    use crate::ast::{BinaryOperator, Expression, Statement, Type, Value};

    fn make_arena(ctx: i32) -> EmitArena {
        EmitArena::new(ctx)
    }

    // ── Type constructors build correct AST nodes ─────────────────────────────

    #[test]
    fn type_alloc_and_take() {
        let mut arena = make_arena(1);
        let h = arena.alloc_type(Type::Integer);
        let t = arena.take_type(1, h).unwrap();
        assert_eq!(t, Type::Integer);
    }

    #[test]
    fn type_array_wraps_elem() {
        let mut arena = make_arena(1);
        let elem_h = arena.alloc_type(Type::String);
        let elem = arena.take_type(1, elem_h).unwrap();
        let array_type = Type::List(Box::new(elem), crate::ast::ListBehavior::Default);
        let h = arena.alloc_type(array_type.clone());
        let got = arena.take_type(1, h).unwrap();
        assert_eq!(got, array_type);
    }

    // ── Expression constructors ────────────────────────────────────────────────

    #[test]
    fn expr_int_lit_assembles_i64() {
        let lo: i32 = 2;
        let hi: i32 = 0;
        let value = ((hi as i64) << 32) | (lo as u32 as i64);
        assert_eq!(value, 2_i64);

        let mut arena = make_arena(1);
        let h = arena.alloc_expr(Expression::Literal(Value::Integer(value)));
        let e = arena.take_expr(1, h).unwrap();
        assert_eq!(e, Expression::Literal(Value::Integer(2)));
    }

    #[test]
    fn expr_bool_lit_false() {
        let mut arena = make_arena(1);
        let h = arena.alloc_expr(Expression::Literal(Value::Boolean(false)));
        let e = arena.take_expr(1, h).unwrap();
        assert_eq!(e, Expression::Literal(Value::Boolean(false)));
    }

    #[test]
    fn expr_method_call_builds_method_call() {
        // Mirrors the _expr_method_call bridge: allocate a receiver expression
        // and an argument expression, then build a MethodCall on top.
        let mut arena = make_arena(1);
        let recv_h = arena.alloc_expr(Expression::variable("s".to_string()));
        let arg_h = arena.alloc_expr(Expression::Literal(Value::String("x".to_string())));
        let recv = arena.take_expr(1, recv_h).unwrap();
        let arg = arena.take_expr(1, arg_h).unwrap();
        let method_h = arena.alloc_expr(Expression::MethodCall {
            object: Box::new(recv),
            method: "replace".to_string(),
            arguments: vec![arg],
            location: SourceLocation::new(0, 0, "plugin"),
        });
        let e = arena.take_expr(1, method_h).unwrap();
        match e {
            Expression::MethodCall {
                object,
                method,
                arguments,
                ..
            } => {
                assert_eq!(method, "replace");
                assert_eq!(arguments.len(), 1);
                assert!(matches!(*object, Expression::Variable(ref n, ..) if n == "s"));
                assert!(
                    matches!(arguments[0], Expression::Literal(Value::String(ref v)) if v == "x")
                );
            }
            other => panic!("unexpected expr: {:?}", other),
        }
    }

    // ── Statement constructors ─────────────────────────────────────────────────

    #[test]
    fn stmt_return_with_expr() {
        let mut arena = make_arena(1);
        let expr_h = arena.alloc_expr(Expression::Literal(Value::Integer(42)));
        let expr = arena.take_expr(1, expr_h).unwrap();
        let stmt_h = arena.alloc_stmt(Statement::Return {
            value: Some(expr),
            location: None,
        });
        let stmt = arena.take_stmt(1, stmt_h).unwrap();
        match stmt {
            Statement::Return {
                value: Some(Expression::Literal(Value::Integer(42))),
                ..
            } => {}
            other => panic!("unexpected stmt: {:?}", other),
        }
    }

    #[test]
    fn stmt_block_via_handle_array_json() {
        // Ensure our JSON decode helper works for a simple array.
        let json = "[1, 2, 3]";
        let handles = decode_handle_array(json).unwrap();
        assert_eq!(handles, vec![1, 2, 3]);
    }

    // ── Binary op mapping ──────────────────────────────────────────────────────

    #[test]
    fn binop_mapping_coverage() {
        use super::super::arena::map_binary_op;
        assert_eq!(map_binary_op("+"), Some(BinaryOperator::Add));
        assert_eq!(map_binary_op("=="), Some(BinaryOperator::Equal));
        assert_eq!(map_binary_op("and"), Some(BinaryOperator::And));
        assert_eq!(map_binary_op("???"), None);
        // grammar.ebnf power_op is `^` only.
        assert_eq!(map_binary_op("^"), Some(BinaryOperator::Power));
        assert_eq!(map_binary_op("**"), None);
    }

    // ── Declaration emitters ──────────────────────────────────────────────────

    // ── Sub-cycle 3: _define_function happy path ──────────────────────────────

    #[test]
    fn define_function_allocates_pending_function_handle() {
        let mut arena = make_arena(11);
        // Build a body block containing return 5.
        let ret_t_h = arena.alloc_type(Type::Integer);
        let ret_t = arena.take_type(11, ret_t_h).unwrap();

        let five_h = arena.alloc_expr(Expression::Literal(Value::Integer(5)));
        let five = arena.take_expr(11, five_h).unwrap();
        let ret_stmt = Statement::Return {
            value: Some(five),
            location: None,
        };
        let body_block = Statement::If {
            condition: Expression::Literal(Value::Boolean(true)),
            then_branch: vec![ret_stmt],
            else_branch: None,
            location: None,
        };
        let body_h = arena.alloc_stmt(body_block);
        let body = flatten_block(arena.take_stmt(11, body_h).unwrap());

        let func = Function::new("helper".to_string(), Vec::new(), ret_t, body, None);
        let pf_handle = arena.alloc_pending_function(func);
        assert!(pf_handle > 0);

        // PendingFunction handle is NOT in expansion.functions — must be
        // consumed by _emit_class or _emit_route to be emitted.
        assert!(arena.expansion.functions.is_empty());

        // Taking it back works.
        let retrieved = arena.take_pending_function(11, pf_handle).unwrap();
        assert_eq!(retrieved.name, "helper");
    }

    // ── Sub-cycle 3: PLUGIN008 on method handle reuse ─────────────────────────

    #[test]
    fn define_function_pending_handle_reuse_emits_plugin008() {
        let mut arena = make_arena(12);
        let ret_t = Type::Void;
        let func = Function::new("m".to_string(), Vec::new(), ret_t, Vec::new(), None);
        let h = arena.alloc_pending_function(func);

        // First take consumes the handle.
        let _ = arena.take_pending_function(12, h).unwrap();

        // Second take must report HandleConsumed (PLUGIN008).
        let err = arena.take_pending_function(12, h).unwrap_err();
        assert_eq!(err.error_code(), "PLUGIN008");
    }

    // ── Sub-cycle 3: _emit_class consumes a PendingFunction method handle ─────

    #[test]
    fn emit_class_method_handle_consumed_correctly() {
        let mut arena = make_arena(13);
        // Allocate a method via _define_function semantics.
        let m = Function::new("ping".to_string(), Vec::new(), Type::Void, Vec::new(), None);
        let m_handle = arena.alloc_pending_function(m);

        // Simulate _emit_class consuming it.
        let pf = arena.take_pending_function(13, m_handle).unwrap();
        assert_eq!(pf.name, "ping");

        // Re-using the same method handle in a second _emit_class call must
        // be PLUGIN008.
        let err = arena.take_pending_function(13, m_handle).unwrap_err();
        assert_eq!(err.error_code(), "PLUGIN008");
    }

    // ── Sub-cycle 3: _emit_external host class — PLUGIN007 reasoning ──────────

    #[test]
    fn plugin007_error_code_matches_spec() {
        // The PLUGIN007 diagnostic is emitted inside the bridge closure; this
        // test asserts the diagnostic code we use matches the spec id.
        let mut arena = make_arena(1);
        arena.emit_diagnostic(super::super::error::EmitDiagnostic {
            severity: 2,
            code: "PLUGIN007".to_string(),
            message: "host class mismatch".to_string(),
            span_json: String::new(),
        });
        let (_exp, diags, saw_err) = arena.finish();
        assert!(saw_err);
        assert_eq!(diags[0].code, "PLUGIN007");
    }

    // ── §3.11: _emit_stmt_from_source ─────────────────────────────────────────

    use crate::parser::fragment::{FragmentParser, SingleStatementParse};

    #[test]
    fn parse_single_statement_happy_path_call() {
        // A call fragment must parse as a Statement (not ExpressionNotStatement,
        // not ParseError). We don't over-constrain the inner shape here because
        // `print(...)` may be parsed via `print_parenthesized_stmt` or via the
        // generic function-call expression path depending on grammar routing.
        let src = "print(\"hi\")";
        match FragmentParser::parse_single_statement(src) {
            SingleStatementParse::Statement(_) => {}
            other => panic!("expected Statement, got {:?}", type_name(&other)),
        }
    }

    #[test]
    fn parse_single_statement_return_stmt() {
        let src = "return 42";
        match FragmentParser::parse_single_statement(src) {
            SingleStatementParse::Statement(Statement::Return { .. }) => {}
            other => panic!("expected return statement, got {:?}", type_name(&other)),
        }
    }

    #[test]
    fn parse_single_statement_expression_not_statement() {
        // `1 + 1` is a valid expression but not a valid bare statement.
        let src = "1 + 1";
        match FragmentParser::parse_single_statement(src) {
            SingleStatementParse::ExpressionNotStatement => {}
            other => panic!(
                "expected ExpressionNotStatement, got {:?}",
                type_name(&other)
            ),
        }
    }

    #[test]
    fn parse_single_statement_syntax_error() {
        let src = "return + +";
        match FragmentParser::parse_single_statement(src) {
            SingleStatementParse::ParseError { .. } => {}
            other => panic!("expected ParseError, got {:?}", type_name(&other)),
        }
    }

    #[test]
    fn parse_single_statement_multiple_stmts_wraps_in_block() {
        let src = "x = 1\nprint(x)";
        match FragmentParser::parse_single_statement(src) {
            SingleStatementParse::Statement(Statement::If {
                then_branch,
                condition: Expression::Literal(Value::Boolean(true)),
                ..
            }) => assert_eq!(then_branch.len(), 2),
            other => panic!(
                "expected wrapped block statement, got {:?}",
                type_name(&other)
            ),
        }
    }

    #[test]
    fn emit_stmt_from_source_arena_alloc_and_single_consumption() {
        // Simulate the bridge body directly: parse then alloc_stmt into arena.
        let mut arena = make_arena(42);
        let result = FragmentParser::parse_single_statement("print(\"hello\")");
        let stmt = match result {
            SingleStatementParse::Statement(s) => s,
            _ => panic!("expected happy path"),
        };
        let h = arena.alloc_stmt(stmt);
        assert!(h > 0);
        // First consumption succeeds.
        let _ = arena.take_stmt(42, h).expect("first take");
        // Second consumption triggers PLUGIN008.
        let err = arena.take_stmt(42, h).unwrap_err();
        assert_eq!(err.error_code(), "PLUGIN008");
    }

    #[test]
    fn plugin012_error_code_matches_spec() {
        // The PLUGIN012 diagnostic is emitted inside the bridge closure; this
        // asserts the diagnostic code we use matches the reserved spec id.
        let mut arena = make_arena(1);
        arena.emit_diagnostic(super::super::error::EmitDiagnostic {
            severity: 2,
            code: "PLUGIN012".to_string(),
            message: "expression in statement context".to_string(),
            span_json: super::build_span_json(200, 210),
        });
        let (_exp, diags, saw_err) = arena.finish();
        assert!(saw_err);
        assert_eq!(diags[0].code, "PLUGIN012");
        assert!(diags[0].span_json.contains("\"start\":200"));
        assert!(diags[0].span_json.contains("\"source\":\"block_body\""));
    }

    #[test]
    fn origin_offset_translation_shifts_span() {
        // Emulate the bridge's span-building logic: origin=200 with a fragment
        // of length 30 → span 200..230.
        let json = super::build_span_json(200, 230);
        assert!(json.contains("\"start\":200"));
        assert!(json.contains("\"end\":230"));
    }

    fn type_name(v: &SingleStatementParse) -> &'static str {
        match v {
            SingleStatementParse::Statement(_) => "Statement",
            SingleStatementParse::ExpressionNotStatement => "ExpressionNotStatement",
            SingleStatementParse::ParseError { .. } => "ParseError",
        }
    }

    // ── §3.16: _emit_expr_from_source (Amendment 6) ───────────────────────────

    use crate::parser::fragment::SingleExpressionParse;

    fn expr_type_name(v: &SingleExpressionParse) -> &'static str {
        match v {
            SingleExpressionParse::Expression(_) => "Expression",
            SingleExpressionParse::StatementNotExpression => "StatementNotExpression",
            SingleExpressionParse::ParseError { .. } => "ParseError",
        }
    }

    #[test]
    fn parse_single_expression_happy_path_ident() {
        let src = "session";
        match FragmentParser::parse_single_expression(src) {
            SingleExpressionParse::Expression(Expression::Variable(name, ..)) => {
                assert_eq!(name, "session");
            }
            other => panic!(
                "expected Expression::Variable, got {}",
                expr_type_name(&other)
            ),
        }
    }

    #[test]
    fn parse_single_expression_field_access() {
        let src = "user.id";
        match FragmentParser::parse_single_expression(src) {
            SingleExpressionParse::Expression(Expression::PropertyAccess { .. }) => {}
            SingleExpressionParse::Expression(other) => {
                // Some grammar paths may route `x.y` through a variable or
                // property-chain-call shape; assert it's not a literal.
                if let Expression::Literal(_) = other {
                    panic!("field access degenerated to literal")
                }
            }
            other => panic!("expected Expression, got {}", expr_type_name(&other)),
        }
    }

    #[test]
    fn parse_single_expression_method_call() {
        let src = "session.user_id.toString()";
        match FragmentParser::parse_single_expression(src) {
            SingleExpressionParse::Expression(_) => {}
            other => panic!(
                "expected Expression for method-call chain, got {}",
                expr_type_name(&other)
            ),
        }
    }

    #[test]
    fn parse_single_expression_literal() {
        let src = "42";
        match FragmentParser::parse_single_expression(src) {
            SingleExpressionParse::Expression(Expression::Literal(Value::Integer(42))) => {}
            other => panic!(
                "expected integer literal 42, got {}",
                expr_type_name(&other)
            ),
        }
    }

    #[test]
    fn parse_single_expression_binop() {
        let src = "a + b";
        match FragmentParser::parse_single_expression(src) {
            SingleExpressionParse::Expression(Expression::Binary { .. }) => {}
            SingleExpressionParse::Expression(other) => {
                // Accept any non-atom expression shape — the actual AST enum
                // used for binops may vary across grammar revisions.
                if matches!(other, Expression::Literal(_) | Expression::Variable(..)) {
                    panic!("binop degenerated to atom: {:?}", other)
                }
            }
            other => panic!(
                "expected Expression for binop, got {}",
                expr_type_name(&other)
            ),
        }
    }

    #[test]
    fn parse_single_expression_syntax_error() {
        // Doubled `..` is not a valid expression, statement, or anything else.
        let src = "session..";
        match FragmentParser::parse_single_expression(src) {
            SingleExpressionParse::ParseError { .. } => {}
            other => panic!(
                "expected ParseError for `session..`, got {}",
                expr_type_name(&other)
            ),
        }
    }

    #[test]
    fn parse_single_expression_statement_not_expression() {
        // `return 42` is a valid statement but not an expression.
        let src = "return 42";
        match FragmentParser::parse_single_expression(src) {
            SingleExpressionParse::StatementNotExpression => {}
            other => panic!(
                "expected StatementNotExpression for `return 42`, got {}",
                expr_type_name(&other)
            ),
        }
    }

    #[test]
    fn emit_expr_from_source_arena_alloc_and_single_consumption() {
        let mut arena = make_arena(43);
        let result = FragmentParser::parse_single_expression("42");
        let expr = match result {
            SingleExpressionParse::Expression(e) => e,
            other => panic!("expected happy path, got {}", expr_type_name(&other)),
        };
        let h = arena.alloc_expr(expr);
        assert!(h > 0);
        // First consumption succeeds.
        let _ = arena.take_expr(43, h).expect("first take");
        // Second consumption triggers PLUGIN008.
        let err = arena.take_expr(43, h).unwrap_err();
        assert_eq!(err.error_code(), "PLUGIN008");
    }

    #[test]
    fn plugin015_and_plugin016_error_codes_reserved() {
        // Sanity: the diagnostic codes emitted by the bridge closure are the
        // reserved spec ids from error-codes.md.
        let mut arena = make_arena(1);
        arena.emit_diagnostic(super::super::error::EmitDiagnostic {
            severity: 2,
            code: "PLUGIN015".to_string(),
            message: "invalid expression source".to_string(),
            span_json: super::build_span_json(0, 10),
        });
        arena.emit_diagnostic(super::super::error::EmitDiagnostic {
            severity: 2,
            code: "PLUGIN016".to_string(),
            message: "statement in expression context".to_string(),
            span_json: super::build_span_json(0, 10),
        });
        let (_exp, diags, saw_err) = arena.finish();
        assert!(saw_err);
        assert!(diags.iter().any(|d| d.code == "PLUGIN015"));
        assert!(diags.iter().any(|d| d.code == "PLUGIN016"));
    }

    #[test]
    fn origin_offset_translation_shifts_expr_span() {
        // Emulate the bridge's span-building logic for an expression fragment:
        // origin=300 with a 15-byte fragment → span 300..315.
        let json = super::build_span_json(300, 315);
        assert!(json.contains("\"start\":300"));
        assert!(json.contains("\"end\":315"));
        assert!(json.contains("\"source\":\"block_body\""));
    }

    #[test]
    fn emit_expr_from_source_trips_sticky_on_failure() {
        // Verify Amendment 5 integration: a bridge that has already tripped
        // sticky short-circuits every subsequent call, including
        // _emit_expr_from_source's arena.check_ctx(ctx) gate.
        let mut arena = make_arena(44);
        arena.trip("_emit_expr_from_source_prior", "prior failure");
        assert!(arena.is_sticky());
        // The bridge's entry gate would refuse:
        assert_eq!(arena.check_ctx(44), Err(EmitError::StickyErrorActive));
    }

    #[test]
    fn emit_function_builds_correctly() {
        let mut arena = make_arena(7);
        // Allocate return type = integer
        let ret_h = arena.alloc_type(Type::Integer);
        // Allocate body: return 2
        let val_h = arena.alloc_expr(Expression::Literal(Value::Integer(2)));
        let val_expr = arena.take_expr(7, val_h).unwrap();
        let ret_stmt_h = arena.alloc_stmt(Statement::Return {
            value: Some(val_expr),
            location: None,
        });
        // Build block (single stmt wrapping using flatten_block semantics)
        let block_stmt = Statement::If {
            condition: Expression::Literal(Value::Boolean(true)),
            then_branch: vec![arena.take_stmt(7, ret_stmt_h).unwrap()],
            else_branch: None,
            location: None,
        };
        let block_h = arena.alloc_stmt(block_stmt);

        // Consume return type and body to build function
        let ret_type = arena.take_type(7, ret_h).unwrap();
        let body_stmt = arena.take_stmt(7, block_h).unwrap();
        let body = flatten_block(body_stmt);
        let func = Function::new("two".to_string(), Vec::new(), ret_type, body, None);
        arena.expansion.functions.push(func);

        assert_eq!(arena.expansion.functions.len(), 1);
        assert_eq!(arena.expansion.functions[0].name, "two");
        match &arena.expansion.functions[0].body[0] {
            Statement::Return {
                value: Some(Expression::Literal(Value::Integer(2))),
                ..
            } => {}
            other => panic!("unexpected body: {:?}", other),
        }
    }

    // ── Sticky-error propagation across arena ops (Amendment 5 / Landing C4) ──

    #[test]
    fn sticky_take_fails_when_nullhandle_and_short_circuits_next_op() {
        let mut arena = make_arena(1);
        // Simulate the first failure: plugin passed handle 0 to a bridge
        // that used take_stmt (non-nullable). take_stmt with 0 returns
        // NullHandle. The take_or_return! macro would emit + trip.
        let err = arena.take_stmt(1, 0).unwrap_err();
        assert_eq!(err, EmitError::NullHandle);

        // Manually simulate what the macro does — trip after take failure.
        arena.trip("_stmt_call", "null handle");
        assert!(arena.is_sticky());

        // Subsequent alloc-based bridges also short-circuit via check_ctx.
        // Simulate the entry gate that every bridge runs.
        let ctx_ok = arena.check_ctx(1);
        assert_eq!(ctx_ok, Err(EmitError::StickyErrorActive));
    }

    #[test]
    fn sticky_clear_allows_recovery() {
        let mut arena = make_arena(1);
        arena.trip("_x", "fail");
        assert!(arena.is_sticky());
        arena.clear_error();
        // After clear, a normal alloc proceeds.
        let h = arena.alloc_type(Type::Integer);
        assert!(h > 0);
        let t = arena.take_type(1, h).unwrap();
        assert_eq!(t, Type::Integer);
    }

    // ── Amendment 11: _emit_statement_inline / push_inline_stmt ───────────────

    fn simulate_emit_statement_inline(arena: &mut EmitArena, ctx: i32, stmt_handle: i32) -> i32 {
        let stmt = match arena.take_stmt(ctx, stmt_handle) {
            Ok(s) => s,
            Err(EmitError::StickyErrorActive) => return 1,
            Err(EmitError::HandleConsumed { handle }) => {
                arena.emit_plugin008(handle);
                arena.trip(
                    "_emit_statement_inline",
                    format!("consumed handle {}", handle),
                );
                return 1;
            }
            Err(e) => {
                arena.emit_diagnostic(EmitDiagnostic {
                    severity: 2,
                    code: e.error_code().to_string(),
                    message: format!("_emit_statement_inline: {:?}", e),
                    span_json: String::new(),
                });
                arena.trip("_emit_statement_inline", format!("{:?}", e));
                return 1;
            }
        };
        arena.push_inline_stmt(stmt);
        0
    }

    #[test]
    fn emit_statement_inline_pushes_to_expansion_statements() {
        let mut arena = make_arena(1);
        let ret_stmt = Statement::Return {
            value: Some(Expression::Literal(Value::Integer(7))),
            location: None,
        };
        let h = arena.alloc_stmt(ret_stmt);

        let rc = simulate_emit_statement_inline(&mut arena, 1, h);
        assert_eq!(rc, 0);

        let (expansion, diags, saw_err) = arena.finish();
        assert!(!saw_err);
        assert!(diags.is_empty());
        // Inline splice destination.
        assert_eq!(expansion.statements.len(), 1);
        // Program-start destination MUST remain untouched.
        assert!(expansion.start_function.is_none());
        match &expansion.statements[0] {
            Statement::Return {
                value: Some(Expression::Literal(Value::Integer(7))),
                ..
            } => {}
            other => panic!("unexpected stmt: {:?}", other),
        }
    }

    #[test]
    fn emit_statement_inline_returns_error_on_consumed_handle() {
        let mut arena = make_arena(1);
        let h = arena.alloc_stmt(Statement::Return {
            value: None,
            location: None,
        });
        // First call consumes.
        assert_eq!(simulate_emit_statement_inline(&mut arena, 1, h), 0);
        // Clear the trip so we can test the double-consume path in isolation.
        arena.clear_error();

        // Second call must emit PLUGIN008 and return non-zero.
        assert_eq!(simulate_emit_statement_inline(&mut arena, 1, h), 1);
        assert!(arena.is_sticky());
        let (_, diags, saw_err) = arena.finish();
        assert!(saw_err);
        assert!(diags.iter().any(|d| d.code == "PLUGIN008"));
    }

    #[test]
    fn emit_statement_inline_returns_error_on_wrong_ctx() {
        let mut arena = make_arena(1);
        let h = arena.alloc_stmt(Statement::Return {
            value: None,
            location: None,
        });
        // Wrong ctx handle.
        assert_eq!(simulate_emit_statement_inline(&mut arena, 999, h), 1);
        assert!(arena.is_sticky());
        let (expansion, diags, saw_err) = arena.finish();
        assert!(saw_err);
        assert!(expansion.statements.is_empty());
        assert!(diags.iter().any(|d| d.code == "PLUGIN_WRONG_CTX"));
    }

    #[test]
    fn emit_statement_inline_trips_sticky_on_failure() {
        let mut arena = make_arena(1);
        // Trigger a failure via wrong-ctx.
        let h = arena.alloc_stmt(Statement::Return {
            value: None,
            location: None,
        });
        assert_eq!(simulate_emit_statement_inline(&mut arena, 42, h), 1);
        assert!(arena.is_sticky());

        // Any subsequent bridge activity must short-circuit — a valid stmt
        // handle emit is now a no-op producing StickyErrorActive.
        let h2 = arena.alloc_stmt(Statement::Return {
            value: None,
            location: None,
        });
        // While sticky, take_stmt returns StickyErrorActive → rc 1, no push.
        assert_eq!(simulate_emit_statement_inline(&mut arena, 1, h2), 1);
        let (expansion, _diags, _saw_err) = arena.finish();
        assert!(expansion.statements.is_empty());
    }

    // ── Fragment-display (bug #23905fe7d6ce): must be byte-exact ─────────────

    #[test]
    fn truncate_for_diagnostic_preserves_all_printable_bytes_verbatim() {
        // No hidden re-tokenization / colon-insertion / whitespace mangling.
        let src = r#"params + "\"" + id.toString() + "\"""#;
        let out = truncate_for_diagnostic(src, 200);
        // The debug-escaping doubles backslashes and escapes quotes; the
        // key invariant is that every byte from the input maps to something
        // in the output in the same order, and nothing extra appears.
        assert!(!out.contains("id:"), "fragment must not gain a stray colon");
        assert!(out.contains("id.toString()"));
    }

    #[test]
    fn truncate_for_diagnostic_escapes_newlines_via_debug_not_lossy_replace() {
        let src = "line1\nline2\ttab";
        let out = truncate_for_diagnostic(src, 200);
        // `\n` and `\t` render as escape sequences, not raw control bytes.
        assert!(out.contains("\\n"), "newline escaped to \\n, got {}", out);
        assert!(out.contains("\\t"), "tab escaped to \\t, got {}", out);
        assert!(
            !out.contains('\n'),
            "raw newline must not leak into diagnostic"
        );
    }

    #[test]
    fn truncate_for_diagnostic_truncates_at_char_boundary_with_ellipsis() {
        let src = "a".repeat(200);
        let out = truncate_for_diagnostic(&src, 80);
        assert!(out.ends_with('…'), "truncated output ends with ellipsis");
        assert!(
            out.len() < src.len() + 4,
            "truncated output shorter than full input"
        );
    }

    #[test]
    fn truncate_for_diagnostic_does_not_wrap_output_in_quotes() {
        // Callers wrap the fragment in backticks; adding debug-quotes here
        // would double-quote the rendered diagnostic.
        let src = "abc";
        let out = truncate_for_diagnostic(src, 80);
        assert_eq!(out, "abc");
    }

    // ── _stmt_var_decl non-batch surface (prompt cc970925) ─────────────────────
    //
    // The bridge itself calls into `linker.func_wrap` and needs a WASM caller
    // to invoke directly. The tests below exercise the arena-side behavior the
    // bridge relies on — allocating an expression, taking it via take_expr_opt,
    // and shaping a Statement::VariableDecl from a resolved type string. If any
    // of these break, the bridge would fall over even though its wrapper looks
    // correct.

    #[test]
    fn stmt_var_decl_shape_matches_batch_variant() {
        // A non-batch expression handle can be consumed via take_expr_opt with
        // the same "0 means None" convention as _stmt_return uses.
        let mut arena = make_arena(1);
        let init_h = arena.alloc_expr(Expression::Literal(Value::String("hello".to_string())));
        let initializer = arena.take_expr_opt(1, init_h).unwrap();
        assert!(
            initializer.is_some(),
            "non-zero handle must return Some(expr)"
        );
        let ty = super::batch_schema::resolve_type("string").unwrap();
        let stmt = Statement::VariableDecl {
            name: "greeting".to_string(),
            type_: ty,
            initializer,
            location: None,
        };
        match stmt {
            Statement::VariableDecl {
                name,
                type_,
                initializer,
                ..
            } => {
                assert_eq!(name, "greeting");
                assert!(matches!(type_, Type::String));
                assert!(initializer.is_some());
            }
            other => panic!("expected VariableDecl, got {:?}", other),
        }
    }

    #[test]
    fn stmt_var_decl_handle_zero_yields_no_initializer() {
        // The bridge treats expr_handle == 0 as "no initializer" — verify the
        // arena helper honors that convention.
        let mut arena = make_arena(1);
        let initializer = arena.take_expr_opt(1, 0).unwrap();
        assert!(initializer.is_none(), "handle=0 must return Ok(None)");
    }

    #[test]
    fn resolve_type_accepts_any_for_var_decl() {
        // frame.client's load: block declares `__res_<var>` as `any` because
        // the value comes from `_expr_call` on a bridge that returns a JSON
        // string. Without this, _stmt_var_decl(ctx, name, "any", h) fails
        // silently and the plugin re-emits SEM007.
        let t = super::batch_schema::resolve_type("any").unwrap();
        assert!(matches!(t, Type::Any));
    }
}
