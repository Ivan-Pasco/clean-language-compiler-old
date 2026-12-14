# KNOWLEDGE.md — Clean Language Compiler

Known fragile areas discovered across sessions. Read before modifying any compiler code.

---

## 1. String Heap Pointer Initialization Order

**What:** The heap start (initial `__heap_ptr`) must be computed AFTER all string constants are transferred into WASM linear memory, aligned to 8 bytes. Layout: string literals from offset 4096 (`CodeGenerator::string_offset_counter`), then the transient arena pool, then the main bump heap. If the heap start is computed too early, string constants get overwritten by heap allocations.

**Where:** `src/codegen/mir_codegen/utilities.rs` (`finalize_module`, reads `string_offset_counter` after `setup_string_pool` and all function bodies have run), `src/codegen/codegen_module_builder.rs` (`get_or_create_string_offset`)

**Watch for:** Any change to string pool transfer order, memory layout initialization, or bump allocator setup.

---

## 2. String Comparison Inversion

**What:** String equality comparison uses `i32.eqz` to invert the result of a byte-by-byte compare loop: `Equal` needs `i32.eqz`, `NotEqual` does NOT. Getting this backward silently produces wrong results without any runtime error.

**Where:** `src/codegen/mir_codegen/instructions.rs` (`generate_binary_operation`)

**Watch for:** Any refactoring of comparison operators, string equality logic, or conditional branching on string values.

---

## 3. Codegen Architecture (CLEANED UP 2026-04-12)

**What:** `MirCodeGenerator` (`src/codegen/mir_codegen/`) is the sole active codegen path. It wraps `CodeGenerator` (mod.rs) as `wasm_generator` field, using its infrastructure (type_manager, memory_utils data section, function_map, register_* methods). The final module is assembled only by `MirCodeGenerator::finalize_module` (`mir_codegen/utilities.rs`).

**Deleted:** expression_generator.rs, statement_generator.rs, binary_operations.rs, type_manager_tests.rs (2026-04-12); the old `CodeGenerator::assemble_module` path with wasm_module_builder.rs, the never-called `generate_basic_block`/`generate_terminator` linear emitters, and `src/mir/control_flow.rs` (2026-10).

**Still present but infrastructure-only:** `CodeGenerator` struct in mod.rs provides field storage and registration methods used by `MirCodeGenerator` (codegen_module_builder.rs, codegen_registration.rs, type_manager.rs, memory.rs).

**Where:** `src/codegen/mir_codegen/` — `blocks.rs` (functions, structured blocks, `emit_return`), `control_flow.rs`, `instructions.rs`, `operands.rs` (loads/stores, `emit_numeric_coercion`), `utilities.rs` (types, module setup, `finalize_module`).

**Watch for:** All new codegen work goes in `src/codegen/mir_codegen/`. The CodeGenerator struct methods in mod.rs should only be modified when changing infrastructure used by MirCodeGenerator. Numeric conversions between `integer`, `integer:64` and `number` go through `emit_numeric_coercion` (stores and returns); do not add another copy of the match.

---

## 4. Recursive Function Pre-registration

**What:** Functions must be registered in the function map BEFORE their bodies are generated, so that recursive calls within the body can resolve the function index. Skipping pre-registration causes "function not found" errors for valid recursive code.

**Where:** `src/codegen/mir_codegen/mod.rs` (pre-registration loop; see `compile_mir`, asserting "All functions pre-registered in function_map") and `src/codegen/mir_codegen/utilities.rs` (lookup site that panics if the invariant is violated). The legacy `function_generator.rs` was removed in the 2026-04-12 codegen cleanup; pre-registration responsibility moved to `MirCodeGenerator`.

**Watch for:** Any refactoring of function compilation order or function map construction.

---

## 5. Stack Balance in Type Conversions

**What:** String-to-integer, integer-to-string, and boolean conversion operations require careful operand stack management. Stack underflow/overflow in generated WASM caused 68/68 test failures at one point before being fully resolved. Each conversion path must leave exactly the right number of values on the WASM operand stack.

**Where:** Throughout `src/codegen/mir_codegen/` (`operands.rs::emit_numeric_coercion`, `instructions.rs` Cast handling) and `src/codegen/native_stdlib/type_conversions.rs`

**Watch for:** Adding new type conversion paths, modifying function call sequences, changing how temporary locals are allocated.

---

## 6. String Pointer Representation

**What:** Strings use a length-prefixed format in WASM memory: 4 bytes of length followed by content bytes. When passing strings as `Ptr(U8)`, the content pointer is at offset +4 from the string base pointer. The compiler and all bridge functions must agree on this layout.

**Where:** `src/codegen/mir_codegen/operands.rs` (`load_string_argument_for_print`), `src/codegen/mir_codegen/instructions.rs` (bridge call argument expansion)

**Watch for:** Changes to string memory layout, bridge function string passing conventions, or `expand_strings` behavior in plugin.toml.

---

## 7. Marker Audit (FINAL 2026-04-12)

- **Before:** 231 `CRITICAL FIX` + 1 `WORKAROUND` markers
- **After:** 0 `CRITICAL FIX`, 0 `WORKAROUND` markers remaining
- All renamed to `NOTE:` (design documentation) or removed with dead code
- 39 `CRITICAL` occurrences remain — these are in error messages and priority labels, not code markers

## 9. Codegen Bug Verification Protocol

**What:** When a bug report describes a wrong WASM type, wrong instruction, or missing wrap/extend, source code inspection is not sufficient proof of fix. The emitted binary must be inspected directly.

**Rule:** Before calling `/resolve-fix` on any codegen/type bug:
1. Compile the minimal repro: `cln compile repro.cln -o repro.wasm`
2. Inspect the actual emitted type: `wasm-objdump -x repro.wasm | grep "type\[N\]"`
3. Confirm the type matches the spec (e.g. `() -> i64` not `() -> i32`)

**Why this matters:** `WasmType::I64` in source does not guarantee `() -> i64` in the binary — the code path exercised at runtime may differ from the code you read. A successful `cln compile` only proves the file compiles, not that the type table is correct.

**Also verify:** that the tag actually points to the fix commit before running comita. Use `gh release list` to see which commit a published release was built from — a local tag may point to a different commit than what GitHub published.

---

## 10. GEN003 — Preamble Bridge Registration Invariant (FRAGILE)

**What:** `collect_used_function_names_from_mir()` (`src/codegen/mir_codegen/utilities.rs`) must skip only DEAD preamble functions, not all preamble functions. The condition is: skip if `location.file == "<plugin-output>"` AND function name is NOT in `reachable_imports`.

**Why:** Reachable preamble functions (exported or single-underscore callbacks) ARE compiled and their bridge imports MUST be registered. If skipped, codegen crashes with "bridge alias not found in function map" for any bridge call inside a compiled preamble body.

**The invariant:** Register bridge imports for exactly the functions that survive DCE. The BFS pass (`collect_all_called_names_from_mir`) is the authority — if a preamble function's name is in `reachable_imports`, it survived DCE and its body must be scanned.

**Pattern that causes regression:** Treating all preamble functions uniformly — either all skipped (breaks reachable preamble helpers) or all included (breaks GEN003, causes import leakage).

**Where:** `src/codegen/mir_codegen/utilities.rs` ~line 1736, `tests/test_import_tree_shaking.rs`

**History:** First fixed in 0.30.213 (BFS seeding). Regressed in 0.30.226 when the db.query transitive-BFS fix tightened seeding — the body scanner was not updated to match. Fixed again with the reachability-gated skip condition.

---

## 8. Remaining Design Notes in mir_codegen/ (UPDATED 2026-04-12)

Three workarounds assessed and resolved, two remain as known limitations:

**Resolved:**
1. ~~SymbolId→index collision avoidance~~ — assessed as correct cascading resolution design, not a workaround
2. ~~Hardcoded void function list~~ — **FIXED**: replaced with `function_return_types` registry lookup
3. ~~Stdlib return type fallback~~ — **FIXED**: `get_stdlib_return_type()` now uses `function_return_types` registry with namespace-based heuristic fallback

**Known limitations (kept as-is):**
4. ~~Ptr(Void) type ambiguity~~ — **FIXED (2026-04-12)**: MIR lowering now emits `MirType::Any` instead of `Ptr(Void)` for unresolved generics and complex type fallbacks. Codegen handles `MirType::Any` as i32 pointer to boxed value. Legacy `Ptr(Void)` checks retained for backward compatibility.
5. **Name conversion fallback** (`mir_codegen/instructions.rs`, call lowering): Underscore/dot conversion for function lookups. Defensive code that doesn't cause bugs. Rarely triggered.

---

## 11. Bridge Contract Conformance — How It Stays Bulletproof (LANDED 2026-06-18)

**What:** Four-layer enforcement chain that makes bridge drift a build failure, not a dashboard report. The chain is the architectural answer to the recurring framework-regression pattern in 2026-04 to 2026-06.

| Layer | What it catches | Where it runs |
|---|---|---|
| Registry (`foundation/platform-architecture/function-registry.toml`) | Single source of truth | spec change control |
| Plugin-manifest conformance (`framework_plugins_match_registry`) | Plugin `[bridge]` drift from registry | `cargo test` |
| **Host-registration conformance (`test_host_registration_conformance`)** | **In-repo host signature + param-name drift from registry** | `cargo test` |
| **Compiler-emission conformance (`test_compiler_emitted_imports_conformance`)** | **Compiler emits imports not in registry, or with wrong signature** | `cargo test` |

**Where:** `src/plugins/host_conformance.rs` (parser + checker), `src/plugins/registry_loader.rs` (registry with `param_names`), `tests/test_host_registration_conformance.rs`, `tests/test_compiler_emitted_imports_conformance.rs`.

**Watch for:**
- Adding a `linker.func_wrap(...)` registration in `src/plugins/wasm_adapter.rs` or `src/bin/wasmtime_runner.rs` — host_conformance will fail if the registration disagrees with the registry. Either add the registry entry (with developer approval) or align the closure to the registry.
- Argument-order drift like `mem_alloc(size, _align)` vs registry `(type_id, size)` — only caught when the registry entry has `param_names = [...]`. Currently annotated for the `memory_runtime` namespace; expand coverage as new entry classes need protection.
- Cross-component hosts (clean-server, clean-node-server) — not covered here; cross-component prompts in `foundation/management/cross-component-prompts/` track the work to extend the chain to them.

**History:** Built in response to the diagnostic that identified plugin-contract drift across four locations as the dominant source of recurring framework bugs. The infrastructure pre-existed for plugin-manifest conformance (2026-04 to 2026-06); the host and compiler-emission layers complete the contract chain.

**Origin bug:** `COMPILER-MEM-ALLOC-NO-GROW`. The fix surfaced two distinct drifts (`(size, _align)` vs `(type_id, size)` AND missing `memory.grow`), both invisible to type-only checking. The semantic `param_names` layer was added specifically to catch the first.

---

## 12. Plugin Call Timeout — Why Silent Hangs Are Errors (LANDED 2026-06-20)

**What:** Every WASM plugin call (`process_html`, `assemble`, lifecycle hooks, block expansion) runs inside a wasmtime store with epoch-based interruption enabled. A daemon thread ticks the engine epoch every `EPOCH_TICK_MS` (100 ms), and `create_store` sets a per-call deadline of `CLN_PLUGIN_TIMEOUT_SECS` (default 30 s). Plugins that run past the deadline trap with `wasm trap: interrupt` and the trap is turned into a `CompilerError::PluginError` with a WASM backtrace plus an explanation of the timeout, the env-var override, and what to investigate next.

**Where:** `src/plugins/wasm_loader.rs` (`build_engine`, `start_epoch_ticker`, `plugin_timeout_secs`), `src/plugins/wasm_adapter.rs` (`create_store`, `describe_plugin_trap`).

**Watch for:**
- Adding a new `Engine::default()` call for plugins — must go through `build_engine` so the ticker and epoch interruption are active.
- Adding a new `Store::new(...)` for a plugin — must use `create_store` (or call `set_epoch_deadline` itself) or the timeout silently won't apply.
- Tests or environments where a plugin call legitimately exceeds 30 s — raise `CLN_PLUGIN_TIMEOUT_SECS` for that run; do not move the default upward without a real workload to justify it.
- `CLN_PLUGIN_TIMEOUT_SECS=0` disables the deadline for diagnostic reproduction — keep that escape hatch.

**Origin bug:** `COMPILER-PLUGIN-ASSEMBLE-HANGS-ON-PAGE-PROJECTS` (dashboard fp `f80ee96ce507`). A plugin call inside `process_html` for any project containing a `.cln` file under `app/ui/web/pages/` enters a loop and never returns; before the timeout there was no diagnostic and `cln compile` hung indefinitely. The deadline does not fix the underlying codegen issue — it converts the silent hang into an actionable error so the user (or a CI run) can stop waiting and a backtrace pins down where in the plugin the loop lives.

---

## 13. Structured Control-Flow Lowering — Two Drop-the-Trailing-Edge Pitfalls (LANDED 2026-06-21)

**What:** Two independent bugs in `src/codegen/mir_codegen/` silently dropped statements from the emitted WASM whenever the MIR they were lowering had certain nested control-flow shapes. Both passed the type checker and produced runnable WASM — the missing instructions only surfaced as infinite loops or wrong output at runtime.

### 13.1 `collect_jump_targets` stopped at the innermost merge

`find_eventual_continuation` (and the inlining call sites in `generate_branch_block`) collect non-returning Jump targets via `collect_jump_targets`. For a Jump terminator, the function inserted the *immediate* target into the returned set. In a shape like:

```clean
if A
    if B
        if C: x else: y      -- inner1 if/else
    else
        if D: a else: b      -- inner2 if/else

    stmt                      -- statement to keep
```

both inner if/elses merge through their own continue blocks (let's call them 8 and 11) before reaching block 5, where `stmt` lives. The collector saw `{8, 11}` rather than `{5}`, decided "branches merge at different points → no common continuation → inline nothing," and `stmt` never made it into the WASM.

`chase_jump_chain` (new helper in `control_flow.rs`) walks through *empty* merge blocks that end in their own Jump, so the collector reports the eventual single merge `{5}` and the inliner emits it.

### 13.2 `is_continuation_not_else` mistook `else: break` for "no else clause"

`is_continuation_not_else` returned true when the if's `false_block` was empty and had a Jump terminator — the assumption being that an empty-Jump `false_block` is the merge point of a no-else `if`. An `else: break`, however, also produces an empty `false_block` with a Jump terminator (Jump to the loop's exit). The check fired, the codegen skipped the else clause entirely, and the loop ran forever because nothing ever broke it.

The fix excludes Jumps that target any `exit_block_id` in `self.loop_context_stack` — those are breaks, and the else branch holding them must be lowered as an explicit `else` arm.

### 13.3 `break` / `continue` arms are not merges

A Jump to a loop header, to an `iterate` loop's increment block or to a loop exit ends the iteration and is emitted as a `br`; it never names an if's merge block. `ends_loop_iteration` is the single test for this. Walks that follow Jumps (`block_eventually_jumps_to`, `collect_jump_targets`, the nested-Branch continuation in `generate_branch_block`) must stop there: following the back edge reached the whole loop body again, so an if/else whose arm ends in `continue` looked like it flowed into its own else arm and the statements after the if/else were dropped. A false block labelled `"else"` by the MIR builder is always an else clause (`is_continuation_not_else`), even when the then-arm ends in `break`. Regression: `tests/cln/bugfixes/statement_after_if_else_whose_arm_continues.cln`.

### 13.4 A loop that never reaches its back edge is still a loop

A `while` / `iterate` whose body always ends in `break` (or `return`) has no back edge, so the DFS in `is_loop_header` does not find it. A Jump to such a header from a nested branch was then taken for a merge that an outer structure emits, and the whole loop disappeared. `is_loop_header` also accepts the MIR builder's loop header labels (`while_header`, `for_header`, `range_for_header`). Regression: `tests/cln/bugfixes/nested_loop_ending_in_break_runs.cln`.

**Where:** `src/codegen/mir_codegen/control_flow.rs` (`chase_jump_chain`, `collect_jump_targets`, `is_continuation_not_else`, `ends_loop_iteration`, `is_loop_header`), `src/codegen/mir_codegen/blocks.rs` (`generate_branch_block` Branch handler also updated to route through `find_eventual_continuation` when nested branches end in Branch terminators rather than only Jump).

**Watch for:**
- Any new code path that walks MIR blocks looking for "the continuation" of an if/else. Use `find_eventual_continuation`, not a single-step terminator inspection — otherwise this bug class reappears the next time someone nests three levels deep.
- Any new "empty-block + Jump → must be continuation" shortcut. The break/continue exceptions must be preserved; `LoopCodegenContext` is the canonical source for which Jump targets are loop control points.
- New regression fixtures live under `tests/cln/control/conditionals/08_stmt_after_nested_if_else.cln` and `tests/cln/control/loops/else_break_inside_while.cln`; the Rust gate is `tests/test_codegen_nested_control_flow.rs`. Don't delete either side.

**Origin bug:** `COMPILER-PLUGIN-ASSEMBLE-HANGS-ON-PAGE-PROJECTS` (dashboard fp `f80ee96ce507`). frame.ui's `process_text_node` was the canonical reproducer for §13.1 (the `remaining = remaining.substring(...)` statement following the inner if/else got dropped, so the `while` loop never advanced — the safety counter `if c > 100: break` the plugin author added masked it as a bounded but redundant 100-iteration loop instead of an outright hang). With §13.1 fixed, `find_unescaped_quote` surfaced §13.2 as the next hang. With both fixed, page-project compiles run end-to-end instead of trapping on the plugin-call deadline.

---

## 13a. Per-Iteration Heap Scopes

**What:** A loop body gets a `mem_scope_push` at its start and a `mem_scope_pop` on every exit of the iteration only when `body_is_iter_scope_safe` (`src/mir/mir_builder/helpers.rs`) proves no pointer allocated in the iteration can outlive it: no assignment of a heap value to an outer variable, field or element, no `return`, `later` or `background`, and no call that can store a value (`call_may_store`) in any expression of the body. Methods of strings and numbers and the reading methods of collections are allowed; calls to Clean functions and class methods are not. `break` and `continue` emit their own pop; the end-of-body pop is emitted only on the fall-through path (`current_block_terminated`), otherwise the scope is popped twice and the caller's strings are freed.

**Regression:** `tests/cln/bugfixes/loop_ending_in_break_pops_heap_scope_once.cln`, `tests/cln/bugfixes/loop_string_stored_by_call_survives_iteration.cln`.

## 14. Opaque Byte Handles (`_req_body_bytes`, `_fs_write_bytes`)

**What:** Some bridges deal in raw bytes that cannot survive UTF-8 decoding (application/octet-stream request bodies, gzipped tarballs). Clean Language has no `bytes` primitive yet, so these bridges use the **opaque handle** convention: a bytes-producing bridge returns an integer that is actually a pointer to a `[4-byte LE length][bytes]` buffer (identical layout to length-prefixed strings), and a bytes-consuming bridge takes that integer unchanged and reads the length prefix on the host side. See `foundation/spec/type-system.md` §9b for the full rule set.

**Where:**
- `src/plugins/function-registry.toml` — `_req_body_bytes` (Layer 3 request) and `_fs_write_bytes` (Layer 2 file_io) entries with `aliases = ["req.body_bytes"]` / `["fs.write_bytes"]`.
- `src/plugins/runtime-abi-v1.toml` — bridge catalog entries; total count is enforced against `func_wrap(` sites in `wasm_adapter.rs`.
- `src/codegen/mod.rs::is_reachability_gated_import` — `_fs_` prefix is gated so client-only builds tree-shake the import.
- `src/codegen/codegen_module_builder.rs::register_file_imports` — emits `_fs_write_bytes` WASM import and maps `fs.write_bytes` → same function index.
- `src/codegen/codegen_module_builder.rs::register_http_imports` (server block) — emits `_req_body_bytes`.
- `src/resolver/symbol_table.rs` — registers both raw underscore names as builtin functions typed `Integer` (opaque handle).

**Watch for:**
- Anyone adding "bytes manipulation" primitives (slice, index, compare) to Clean code touching these handles: the whole point of the opaque convention is to defer that until a real `bytes` type lands. If you find yourself wanting to inspect a handle in Clean code, escalate to a language change instead — do NOT introduce ad-hoc string-cast escape hatches.
- Adding more bytes-producing or bytes-consuming bridges: match the same convention (returns/params `= "ptr"` in the registry, docs cite spec §9b). Every new bridge MUST be listed in the §9b handle-user table in `type-system.md`.
- The compiler-local `runtime-abi-v1.toml` is auto-synced from `foundation/platform-architecture/runtime-abi/v1.toml`. Edits to the compiler-local copy may be silently reverted by the sync — always edit the foundation copy first, then `cp` (or wait for the sync) into `src/plugins/runtime-abi-v1.toml`. The count invariant `bridges_in_toml == func_wrap_sites_in_wasm_adapter` is enforced by `runtime_abi_schema.rs::verify_registrations_against_schema`; both files must move together.

---

## 15. MIR Constant Folding Must Match the Unoptimized WASM

**What:** `ConstantFoldingPass` (`src/mir/optimization.rs`) runs at the default `-O2`. A folded result must be bit-identical to what the unoptimized WASM computes, or programs print different values depending on the optimization level.

- `MirConstant::Integer` is an `i32` at runtime (`load_constant` narrows the `i64` payload): fold with `i32` wrapping arithmetic and compare as `i32`. Arithmetic of two 32-bit constants whose result is a plain `integer` runs in i64 at run time (§28); an i32 fold that overflows is left unfolded, so the i64 run-time result stands, and a fold that does not overflow is the same value in both widths.
- `MirConstant::Integer64` is an `i64`: fold with `i64` wrapping arithmetic.
- Integer `Div`/`Rem` by zero ("division by zero"), `MIN / -1`, `-MIN` and an overflowing `CheckedAdd`/`CheckedSub`/`CheckedMul` ("integer overflow", a trap since decision 2.1) are left unfolded so the runtime error still happens. A constant expression that overflows is already rejected by the type checker (`check_constant_overflow`).
- Floats compare with exact IEEE-754 equality (`f64.eq`), never an epsilon.

**Regression test:** `tests/cln/bugfixes/mir_constant_folding_matches_runtime.cln`.

## 16. Stdlib Registration Order — Last Registration Wins

**What:** `register_function` / `add_function_alias` overwrite the name in `function_map`, so when two registrars register the same name the later one silently wins. The active order (`src/codegen/mir_codegen/mod.rs`) is: string class (non-allocating) → conditional ops (`method_style.rs`, `list_behavior.rs`) → HTTP/file → native memory operations (`__malloc`, the literal append `__list_push_i32` and native string functions in `codegen_registration.rs`) → validator → `ListManager` (`list_ops.rs`) → pairs → JSON.

**Where:** `ListManager::register_functions` runs after `__malloc` exists and calls `ListClass::register_functions` and `StringClass::register_heap_operations`. Every list method other than the `list_behavior.rs` ones (`add`, `size`, `isEmpty`, `isNotEmpty`, i32 `peek`) and every allocating string method lives there. Element-typed list variants (`list.<m>.f64`, `list.<m>.i64`, `list.<m>.string`, `__list_{first,last,peek,get,removeAt,...}_{f64,i64}`) are picked by `MirBuilder::list_method_variant` from the receiver's element type; `list.add` goes through `MirBuilder::list_add_symbol` (`list.add_f64`, `list.add_i64`, and `list.add.string`, which compares text on a `.unique` list). `list<number>` and `list<integer>` (64-bit, §28) both use 8-byte elements; a 32-bit element value is widened by `coerce_list_element_arg`. An `integer` boxed into `any` is tag 1 with the full i64. `.remove(index)` goes to `list.removeAt` / `__list_removeAt_f64`, `.pop()` / `.removeLast()` to `list.removeLast` / `__list_removeLast_f64`, the index-less `.remove()` to the behavior-aware `list.remove` / `__list_remove_f64`, and `.set` to `list.set` / `list.set.f64` (all in `list_class.rs`). Namespace calls `list.<m>(items, ...)` are lowered through the method-call path (`MirBuilder::is_list_receiver_method`), so both forms share dispatch and receiver write-back; `list.fill(size, value)` with a `number` value calls `list.fill.f64`.

**Watch for:**
- Registering an allocating stdlib function before `register_memory_operations` — `__malloc` does not exist yet, which previously left `padStart`/`padEnd` as identity functions.
- Allocating through the host's `memory_runtime.mem_alloc` import. Compiled code allocates only with `__malloc` (MEMORY_MODEL.md "Allocation"; boxes, class instances, object literals, class JSON trees and validators moved in #40). The import stays because EXECUTION_LAYERS.md lists `memory_runtime.*` as always emitted. Regression: `tests/test_compiled_code_allocates_with_malloc.rs`.
- f64-returning stdlib functions named `list.*` / `string.*`: the MIR return-type heuristic treats those prefixes as i32. Use an internal `__` name and `record_wasm_return_type`.
- New lists must set capacity to the allocated slot count (4-byte slots; two per `number`) and `data` (offset 8) to `list + 16` — `list.add` trusts both when appending in place (§30).

## 17. Compile Entry Points Share Two Front Ends

**What:** Every compile and type-check entry point in `src/compilation/` (`single_source.rs`, `project.rs`) runs one of two front ends, so checking and compiling cannot disagree:

- `run_multi_file_frontend` (discovery, `package:` manifests, plugins, imports, HIR merge, validation, resolution, type checking) — used by `compile_multi_file_*` (`cln compile`, `cln build`, release and client builds), `type_check_project` (`cln check`, `cln watch`), and the source-string wrappers `compile_with_external_plugins_and_opt_level` / `type_check_with_external_plugins` (MCP `compile`/`check`/`run`, `cln test`), which write the source to a scratch entry file when needed.
- `run_single_source_frontend` — used by the registry-driven library API (`compile`, `compile_with_plugins*`, `type_check*`) and `compile_with_target` (plugin builds).

**Watch for:** Adding a stage to one entry point only — put it in the front end. A `package:` `target:` sets the thread-local host-class override for the build; the library wrappers and `type_check_project` restore the caller's value afterwards so it does not leak into later compiles on the same thread.

## 18. If/else Merge Blocks Are Recorded, Not Guessed

**What:** The MIR builder records the merge (`continue`) block of every source `if` in `MirFunction::if_merges`, keyed by the block whose Branch tests the condition. `generate_branch_block` and `generate_structured_blocks` use the recorded merge (`recorded_if_merge`, valid while the block still ends in that `if`'s Branch) to decide whether there is an `else` arm and which block follows the `if`; the CFG heuristics of §13 (`find_eventual_continuation`, `resolve_if_merge`, `is_continuation_not_else`) remain only for branches without a recorded merge. A merge with no incoming edge (every arm returns, breaks or continues) is not emitted.

**Watch for:** New MIR builder code that lowers an `if`-shaped construct should insert into `if_merges` too. Code that rewrites a block's terminator must keep the entry consistent. Regression: `tests/cln/bugfixes/if_else_arm_ending_with_if_in_loop.cln`.

## 19. `onError` Regions and Error Unwinding

**What:** `error(msg)` lowers to the native `__err_raise(msg)`: with no `onError` region active (`ERROR_DEPTH_GLOBAL == 0`) it prints the message and traps; inside one it sets `ERROR_PENDING_GLOBAL`. The HIR builder brackets each protected part with `__err_region_begin()` / `__err_region_end()` followed by `if __err_take(): <handler>` (standalone `onError:` covers the statements since the block start or the previous handler; `expr onError:` covers the expression). The MIR builder turns a region into a loop that runs once (`begin_error_region`), and after every call to a Clean function or `__err_raise` emits `MirOperation::ErrorCheck`: while an error is pending it branches to the innermost region's exit (a loop exit label) or returns the zero value, so callers unwind to the region. `expr onError fallback` is the same region plus `if __err_take(): result = fallback`. Programs without any region get no checks (they are stripped after the build).

Runtime operations raise the same way: `.toInteger()` / `.toNumber()` / `.toBoolean()` of text (`__string_to_int`, `__string_to_int64`, `__string_to_number`, `string.toBoolean`, through `__conversion_error`; also reached by `any` → integer / number / boolean conversions), `number.toInteger()` and an `any` holding a number converted to integer / integer:64 (`__number_to_integer`, `__number_to_integer64`: NaN or a value outside the range raises "<value> does not fit in integer", no saturation), and a value stored into a sized integer it may not fit in. For the last one the type checker (`fit_into_sized_integer`) compares declared HIR types, because 8–32-bit integers share the concrete type `integer`, and wraps the value in `__integer_fit_<suffix>(value)` (inside an `onError` and inside the optional box); a constant that does not fit is a compile error. `add_instruction` puts an `ErrorCheck` after those calls and after `UnboxAnyTo{I32,I64,F64,Boolean}` / `OptionalConvert::FromAny`. Program bugs are traps, not raised errors (decision 2.1): integer `/` / `%` by zero (`emit_integer_division` → `fatal_trap("division by zero")`, also integer `^` of base 0 with a negative exponent), integer overflow, a list index outside the list (RUN022, §27), a text position outside the text (§29) and matrix sizes that do not fit (`matrix_class.rs` `fatal`) stop the program through `__err_fatal`; they need no `ErrorCheck`, and `has_side_effects` still keeps an unused division or element read so the trap happens. Plain `integer` is 64-bit (§28): only an `integer:64u` stored into it is checked (`__integer_fit_integer_u`); `emit_any_unbox` checks an `any` converted to the 32-bit form with `__integer_fit_32` (registered in every module, like `__integer_fit_integer`). List literal elements, pairs literal values and the stored argument of `add`/`push`/`insert`/`set` on a collection with a sized element type are checked against the declared element type (`fit_element_arguments`). Arithmetic on 8–32-bit integers is computed in `integer` (64-bit, §28), so `integer:8 + integer:8` is checked when the result is stored into a sized type. Source `+`, `-`, `*` on integers are `MirBinaryOp::Checked*` (the MIR builder picks them for integer results; the plain `Add`/`Sub`/`Mul` stay wrapping for compiler-internal arithmetic such as the range-loop step, whose wrap it detects), lowered by `emit_checked_arithmetic`; `-x`, `MIN / -1`, integer `^` and `math.abs` are checked too. An overflow is not raised: it stops the program through `__err_fatal` (`overflow_trap`, decision 2.1), so `onError` never sees it.

**Where:** `src/hir/hir_builder/statements.rs` (`build_block_inner`), `src/mir/mir_builder/helpers.rs` (`add_instruction`, `begin_error_region`, `end_error_region`, `leave_error_regions`), `src/codegen/mir_codegen/instructions.rs` (`ErrorCheck`), `src/codegen/codegen_registration.rs` (`register_error_handling_operations`), globals 5-6 in `native_stdlib/mod.rs`.

**Watch for:** `return`, `break` and `continue` out of a region must call `__err_leave` for each region they leave (`leave_error_regions`), or the depth count leaks and later errors are swallowed instead of trapping. A WASM `br` emitted inside nested instructions (short-circuit rhs) must count the enclosing `if` in `current_block_depth`. The `error` variable inside a handler is not implemented yet. Regression: `tests/cln/bugfixes/onerror_catches_error_from_called_function.cln`.

## 20. Class Instance Header and Instances in `any`

**What:** Every class instance starts with a 4-byte object header, `CLASS_HEADER_MARK | class_id` (`0xC1A50000 | id`, `mir_types::class_header_word`), written by the constructor call (`expressions.rs`, constructor allocation). The mark makes the word negative, so it never equals the non-negative `count` that starts a JSON-tree object or array; that is how the runtime tells a boxed instance (tag 6, payload = instance pointer) from a JSON-tree object (tag 6, payload = fragment). Boxing an instance keeps the instance, so `any` → class unboxing returns it; boxing a null instance gives a null box (`emit_box_value`, tag selected at run time).

The JSON hosts only understand JSON-tree fragments, so every value bound for a JSON bridge goes through `MirBuilder::json_value_of`: a class value through `__json_tree_instance` (switch on the header → `__json_tree_ClassName`), anything that can contain an instance through `__json_normalize` (copy-on-change walk that replaces boxed instances with their objects). `any` → class goes through `__any_to_instance`. The three functions are native WASM emitted after the MIR functions (`src/codegen/mir_codegen/class_json.rs`); their indices are reserved before MIR bodies are generated (`preregister_class_json_runtime`) because MIR calls them by name. They exist only when the program declares a class.

**Watch for:**
- Never box an instance as a JSON tree at boxing time: frame.data records travel through `any` and back (`Post? latest()`), and only the instance pointer survives the round trip. Convert at the JSON boundary instead.
- A new place that hands a value to a host JSON bridge (or to any bridge that reads boxed-Any trees) must use `json_value_of`, or a boxed instance reaches the host as raw memory.
- Capability dispatch compares the whole header word, not the bare class-id.
- Any new instance allocation path must write the header.

**Regression:** `tests/cln/bugfixes/class_instance_json_through_any.cln`, `tests/cln/bugfixes/record_rows_through_any_and_back.cln`, `tests/cln/bugfixes/class_instance_round_trips_through_any.cln`.

## 21. Plugin Helpers Are Kept by Name

**What:** Plugin helper functions (`location.file == "<plugin-output>"`) are dead-code eliminated in `mir_codegen/mod.rs::generate()` by NAME: a helper survives when its name is in the reachable set from `collect_all_called_names_from_mir` (`mir_codegen/utilities.rs`). That set also gets the name of every function the BFS visited. A user function can share a helper's name, and then the helper survives too, without the BFS ever walking its body. (A class method no longer can: methods are named `Class::method`, §22.)

**Watch for:** every name added to the reachable set must be added before the preamble fixpoint, which walks the body of each kept helper. Adding names after it keeps a helper whose callees (`__json_escape`) were dropped, and codegen fails with "Function '__json_escape' not found in function map".

**Regression:** `tests/cln/bugfixes/method_named_like_plugin_helper.cln` (found in the website app, `FormatHttpResponse.notFound`).

## 22. Exports, Reserved Names and the Final Dead-Function Pass

**What:** The module exports only what hosts look up (`src/codegen/mir_codegen/exports.rs`): `memory`, `__heap_ptr`, `malloc`/`free`/`scope_push`/`scope_pop`, `_start`, `_run_tests`, `handle_event_N`, `__indirect_function_table`, and every program function (plugin-generated ones included) under its own name. Imports and runtime helpers are not exported. Program functions, imports and runtime helpers share `function_map`, so `check_function_names` rejects (SEM003) a source-file function that takes a runtime name and any function that takes a module export name; plugin-generated functions may take runtime language names (frame.server's `redirect`).

Class methods and constructors are named `Class::method` from the MIR on (`mir_types::class_member_name`, set when `MirBuilder::build` lowers a class; `MirFunction::source_name` gives the bare name back), so they never share an entry of `function_map` or of the other name-keyed tables (return types, signatures, the reachable-name set) with a top-level function, a screen function (`Screen.fn`) or another class's member. The internal name is never exported: a member is exported under its source name when no other function of that name is in `function_map` (a top-level function owns its name; among members the highest index wins, as when they shared the table). `check_function_names` checks a member by its source name, so a method still cannot take a runtime or export name. frame.ui `events:` handlers reach the browser through the bare-named top-level functions frame.ui emits for them, not the methods; the only host lookup that can land on a method is clean-server's embedded fallback island loader (`exports.hydrate` / `exports.render`, used when frame.ui is not installed).

After `finalize_module` assembles the module, `codegen::module_dce` drops every defined function not reachable from the exports, the element segments and the start function, and renumbers the rest. Imports are kept (the Import Minimality Rule decides them at registration). Table slots keep their positions (a function value is its slot, `slot N holds function N`), only the function stored in each slot is renumbered.

**Watch for:**
- A host that needs a new export by name: add it to `exports.rs`, or the dead-function pass removes the function as well.
- Runtime code that refers to a function by index outside `call` / `return_call` / `ref.func` / element segments / exports (for example an index baked into an `i32.const` that is not a table slot): the pass cannot see it and renumbers the function. Function values must stay table slots.
- New module shapes (non-function imports, passive element segments, `ref.func` in globals): `module_dce` returns such modules unchanged; extend it rather than working around it.

**Regression:** `tests/test_module_exports.rs`, `tests/test_class_member_names.rs`, `tests/cln/bugfixes/*_and_top_level_function_*.cln`, `tests/cln/bugfixes/function_named_like_runtime_helper_rejected.cln`, `tests/cln/bugfixes/function_named_memory_rejected.cln`, unit tests in `src/codegen/module_dce.rs`.

## 23. Locations of Code Parsed from Plugin Fragments

**What:** `_emit_stmt_from_source` / `_emit_expr_from_source` parse Clean source the plugin assembled from the block body (an endpoint handler, a component event, a query). Plugins pass origin offset 0 and re-indent or rewrite lines, so offsets cannot place that code. `src/parser/grammar.rs` first makes the parsed locations fragment-relative (`FragmentFrame`); then `typed_emission/fragment_origin.rs` matches each fragment line against the block's content lines (exact text, or a rewrite whose words contain the content line's words in order), aligns the matches in order, and gives matched code the user's file, line and column. Unmatched lines are the plugin's own code and get `<plugin:NAME>`. Where the content starts in the file comes from `FrameworkBlock::body_location`, set by the token parser (`block_body_location`); blocks without it (ORM queries the expander builds with a binding header) are never matched. The statements that replace an ORM query statement get that statement's location (`expand_orm_query`). The error reporter takes the snippet from the file the error is in, and shows none for `<…>` locations.

**Watch for:**
- A new way for plugins to hand back source must relocate it the same way, or its errors name `<plugin-fragment>`.
- `body_location` is compiler-internal (`serde(skip_serializing)`): changing what plugins receive changes their output.
- A new AST node with a location must be visited by `Statement`/`Expression::for_each_location_mut`.

**Regression:** `tests/test_plugin_block_diagnostic_locations.rs`, `tests/cln/bugfixes/plugin_*_names_user_line.cln` (#27).

## 24. Optional Primitives Are Boxed

**What:** `integer?`, `number?`, `boolean?` and their sized forms (`integer:8?` … `integer:64u?`, `number:32?`) are a pointer to an immutable 12-byte boxed-any block (tag 1 + i64 for every integer width, tag 3 + f64 for both number widths, tag 2 for booleans), `0` for none (`foundation/spec/type-system.md` §8 "Representation", `MEMORY_MODEL.md` "Optional primitive"). Their MIR type is `MirType::Any`. `erase_optional` keeps their `ConcreteType::Optional` wrapper so the MIR builder can tell them apart; every other `T?` is erased to `T` (none = null pointer).

Design choice (#38): the alternatives were a sentinel bit pattern (i64::MIN for `integer?`, a NaN payload for `number?`, 2 for `boolean?`) and a hidden companion flag. A sentinel steals a value and has no room at all in `integer:8?` (every bit pattern is a value); a flag doubles every slot, parameter, return value, field and element and changes every function signature. The box costs one 12-byte allocation per store of a plain value, but holds every value, is 4 bytes everywhere, and is already the layout of `any`, so `T?` → `any` is the same pointer and a JSON `null` maps to none.

Where it is handled:
- **Into a `T?`:** `TypeInference::require_assignable` wraps every value stored into an optional primitive (declaration, assignment, argument, return, field, list/pairs literal element, both branches of a conditional) in `__optional_box` (`tast::OPTIONAL_BOX`); the subtype check uses the value's own type. `MirBuilder::convert_into_optional` (`mir_builder/optional.rs`) lowers it to `MirOperation::OptionalConvert`: `Box` for a plain value, `FromAny` for an `any` or an optional of another type (null pointer or null box → 0, otherwise the `any` conversion to `T`, then a box), nothing for none or a value of the same type. Codegen: `mir_codegen/optional.rs`.
- **Out of a `T?`:** `!` (`build_optional_required`: tag test → `Required` trap → `Unbox`), `default` (`emit_non_null_test` reads the tag; `coerce_on_error_branch` unboxes the value arm into a plain result and boxes a plain arm into an optional result), `==` / `!=` / `is` (`build_optional_comparison`: none equals only none, values compare as values, two optionals compare presence, then value).
- **Declarations:** an optional variable takes the box pointer with a Copy, never through `emit_unbox_any` (which returns optional targets unchanged) — otherwise `integer? d = c` shared `c`'s local.
- **JSON / any:** `emit_box_any` turns an optional into its box or a fresh null box (`OptionalConversion::ToJson`), so hosts never get a 0 pointer. Class JSON trees treat an optional field like an `any` field (`__json_try_decode_v2`), and a list of optionals like `list<any>`. Descriptor codes `I`, `L`, `N`, `B` (`json_class::any_descriptor`) carry optional elements through `__cln_to_any` (the box is the value) and `__any_convert` (null → none, a value of the right tag → its box, otherwise the conversion error).
- **`string?` and none:** a `string?` is erased to the text pointer, `0` for none, but the text comparison reads a null pointer as `""`. `build_none_or_text_comparison` (`mir_builder/optional.rs`) therefore tests presence with a `Select` on the pointer (never `== 0`, which would compare text): `text == none` is a presence test, two texts are equal when both are none or both present and equal, and a plain integer, number or boolean never equals none. Regression: `optional_string_empty_text_is_a_value.cln`, `none_never_equals_a_plain_value.cln`.
- **Lists:** `contains`, `indexOf`, `lastIndexOf`, `sort` and a `.unique` `add` of `list<T?>` use the `list.*.boxed` variants (`list_class.rs`: `__list_box_eq`, `__list_box_cmp`; none orders first), which compare values, not box addresses.
- **Escapes:** `is_arena_alloc_type` counts optional primitives as heap pointers, so a loop that assigns one to an outer variable gets no per-iteration scope pop.

**Watch for:**
- A new place that stores a value into a typed slot without `require_assignable` must call `convert_into_optional`, or a raw integer is stored where a pointer is expected.
- Code that strips `Optional` with `HirType::without_optional` must check `is_optional_primitive` first: the inner type's MIR type (i32/f64) is not the box pointer.
- Never write into a box: copies share it.
- `x!` must stay in the program when its value is unused: `has_side_effects` keeps `Required`.

**Regression:** `tests/cln/bugfixes/optional_primitive_zero_is_a_value.cln`, `optional_primitive_params_returns_fields.cln`, `optional_sized_primitive_holds_every_value.cln`, `optional_primitive_collections_and_any.cln`, `optional_primitive_list_search_sort_onerror.cln`; `tests/test_required_halts_on_none.rs` (`!` halts only on none).

## 25. Overridden Methods Dispatch on the Object Header

**What:** A call `x.m()` on a class-typed receiver runs the method of the object's own class when a subclass of the declared type redefines `m` (15-classes-and-objects.md "Method Overriding"). `MirBuilder::method_overrides` (`mir_builder/helpers.rs`) lists, for the statically bound method, each overriding method with the class-ids of the subclasses that run it (nearest definition by name from each subclass up); when the list is not empty the MethodCall arm emits `MirOperation::CallVirtual` instead of `Call`. Codegen (`generate_call_virtual`, `mir_codegen/instructions.rs`) compares the header word with each class's header and runs one ordinary `generate_call_instruction` per arm, so argument coercion and result storage are those of a direct call; any other class (and the declared class itself) runs the bound method. A leaf type, a method no subclass redefines, a private method, `ClassName.method()` and constructors stay direct calls. `base.method(args)` (resolver `resolve_base_method_call`) is a MethodCall on `this` typed as the parent class (TAST `Variable { name: "this", symbol_id: <parent> }`); the MIR builder binds a call whose `this` names another class than the method being built statically. The resolver rejects an override of a public method with another signature or that is private (SEM006, `check_method_overrides`).

**Watch for:**
- Every method of a class that has subclasses takes `this` (`type_inference/declarations.rs` `in_hierarchy`); otherwise a parent method of a class without fields is lowered static and its overrides cannot take the same call.
- A new pass over MIR calls (reachability BFS, preamble fixpoint, `onError` checks, liveness) must treat `CallVirtual` as a call of every method it names.
- Every class without a `toString()` of its own or of an ancestor gets a generated public `toString()` returning its name (`add_default_to_string_methods`, `mir_builder/mod.rs`), so `obj.toString()` names the object's class through a parent-typed value. `toString()` is never a static method. `__instance_to_string` (a generated MIR function, a `CallVirtual` over every class's `toString`) gives the text of an instance for `print`, interpolation and the text of collections; collection text is `__cln_to_any` → `__text_normalize` (instances become their `toString()` strings, `class_json.rs`) → `_json_encode_v2`.

**Regression:** `tests/cln/bugfixes/overridden_method_*.cln`, `overridden_void_and_number_methods_dispatch.cln`, `base_method_call_*.cln`, `override_*.cln`, `default_to_string_is_object_class_name.cln`.

## 26. Unsigned 32- and 64-bit Integers

**What:** `integer:32u` is `ConcreteType::IntegerSized { bits: 32, unsigned: true }` (MIR `U32`); it does not collapse to `integer` like the other 8–32-bit types, because its values above `i32::MAX` read their top bit as part of the value. `integer:64u` is MIR `U64`. Unsignedness is decided from the operands' MIR types (`is_unsigned_operand`): division and remainder use `div_u`/`rem_u`, comparisons `lt_u`…, conversions zero-extend / `convert_u` / `trunc_sat_u` (`emit_numeric_coercion`, `cast_instruction`, the BinaryOp operand widening), and `+`, `-`, `*`, `-x` stop the program with "integer overflow" past the maximum or below 0 (`emit_checked_unsigned_arithmetic`, `emit_checked_negation`; decision 2.1). A BinaryOp whose TAST type is unsigned gets an unsigned result local; constant folding skips anything touching an unsigned local (its rules are signed).

Text: `unsigned_integer_text` (32u zero-extended into `int64_to_string`, 64u through `__uint64_to_string`). `.toInteger()` of text stored straight into a 32u/64u is rewritten by the type checker to `__string_to_u32`/`__string_to_u64`. Boxing: `emit_box_value` keeps a U32 zero-extended and boxes a U64 as a number; collections box through `__cln_to_any` with descriptor codes `u`/`U`. Fit checks take i128 ranges; an `integer:64u` source uses the `__integer_fit_<suffix>_u` variant.

Literals: a decimal literal above `i64::MAX` lexes as `UnsignedIntegerLiteral` (the bare 2^63 is the `i64::MIN` token outside a unary minus) and parses to `Value::UnsignedInteger`; the type checker types it `integer:64u` and carries its 64-bit pattern in `TastLiteral::Integer` (`literal_value` reads it back unsigned), so a target it does not fit in gets the "does not fit" error. `any` → `list<integer:32u>` / `list<integer:64u>` (and pairs values) convert with the `u` / `U` codes of `__any_convert` (0..=u32::MAX; a non-negative integer or a whole number below 2^64).

**Limits (boxed-any ABI):** tag 1 holds a signed i64 and JSON integers outside ±2^53 decode as numbers (BOXED_ANY_ABI §2, D1), so an `integer:64u` above `i64::MAX` boxed into `any` (text of a collection, JSON) is a number (`1.8446744073709552e+19`) and a JSON integer above 2^53 read into a `list<integer:64u>` is the nearest double. Exact values need an ABI tag for unsigned 64-bit integers in every host.

**Regression:** `tests/cln/bugfixes/unsigned_32_values_above_signed_maximum.cln`, `unsigned_64_values_above_signed_maximum.cln`.

---

## 27. List Index Errors (RUN022) and the Implicit `base()`

**What (RUN022, decision 2.1, gaps ERR-02 / TYP-06):** a list index outside `0..length-1` stops the program with `index <i> is outside a list of length <n>` for `xs[i]`, `xs[i] = v`, `.get(i)`, `.set(i, v)` and `.remove(i)`; `onError` never sees it. `__list_index_error(list, index)` (`stdlib/list_class.rs`, `gen_index_error`) builds the message and calls `__err_fatal`; it is out of line so the hot path is one unsigned compare (`index >=u length` also covers a negative index) and a branch. The code after the call (a zero value, the access pointed at the list header) only keeps the WASM valid. `has_side_effects` keeps an `is_array` `GetElementPtr` even when its value is unused: an unused `xs[5]` still stops. The walk of `iterate x in xs` uses the same checked element address, with the length read once before the first pass (gap CF-04).

**Not RUN022 (yet):** `.pop()` / `.removeLast()` on an empty list, `.first()` / `.last()` / `.peek()` on an empty list, `.insert(index, v)` outside `0..=length` and `charCodeAt` still halt (`Unreachable`); the spec lists only the five forms above.

**What (CLASS009, spec decision C3):** a child constructor that never calls `base(...)` gets `base()` inserted as its first statement (`Resolver::add_implicit_base_call`, before `resolve_class`), so the parent's constructor runs; when the parent's constructor has a parameter without a default the compiler reports CLASS009 instead. Only source-declared constructors are changed: a class without a constructor still gets the empty default one (no parent call). A parent without a constructor is called through its default constructor (empty body); the call does not climb past the direct parent.

**Regression:** `tests/cln/bugfixes/list_index_out_of_range_is_catchable.cln`, `list_index_read_out_of_bounds_halts.cln`, `child_constructor_runs_parent_constructor_automatically.cln`, `class009_child_constructor_must_call_base_with_arguments.cln`.

## 28. Plain `integer` Is 64-bit (decision 2.9, compiler 0.33.203)

**What:** The type checker maps the source type `integer` (and `integer:64`) to `ConcreteType::INTEGER` (= `IntegerSized { bits: 64, unsigned: false }`, MIR `I64`); `ConcreteType::Integer` is the 32-bit form: `integer:32`, the 8- and 16-bit types, integer literals that fit in 32 bits, and the counts the runtime gives (`length()`, `indexOf()`, `charCodeAt()`), which stay i32 natives. A 32-bit value widens wherever it meets an `integer`; arithmetic and unary minus on two 32-bit operands give an `integer` (`infer_binary_operation`, and the MIR builder sets an I64 result when the TAST type is `integer`, `BinaryOp` codegen then extends both operands). A list literal of integers holds 64-bit elements unless it is stored into a sized list. The range-loop variable is an `integer`. Boxing an `integer` into `any` is tag 1 with the full i64 (BOXED_ANY_ABI D1: every JSON integer that fits in i64 is tag 1).

**Call boundaries:** `generate_call_instruction` looks up the WASM signature of the import or runtime helper a call reaches (`peek_call_index` + `function_types_by_index`; MIR functions are not recorded and use their MIR signature) and converts every numeric argument to the parameter's type and the result from the callee's result type, so i32 runtime functions take and give `integer` values. An i64 narrowed to i32 saturates (`emit_saturating_i64_to_i32`), so an index past 2^31 stays out of range (RUN006) instead of wrapping onto an element; list and `any` indexes go through `load_index_operand`.

**Compiler-emitted imports (clean-server >= 1.9.135):** the status of `_http_respond`, `_http_redirect`, `_res_status`, `_res_redirect`, the port of `_http_listen`, the result of `_db_execute`, the ttl of `_session_store`, `input_integer`, `http_set_timeout`, `http_set_max_redirects`, `http_get_response_code` and the counts of `_crypto_random_bytes` / `_crypto_random_hex` are i64 (`codegen_module_builder.rs`; the runner and the plugin host stubs in `wasm_adapter.rs` match).

**Bridges:** a plugin or registry designator `"integer"` / `"i64"` is an i64 slot, `"i32"` / `"boolean"` / `"handler"` / pointers i32 (`BridgeFunction::param_is_i64`, `registry_loader::params_to_wasm_shape`). `register_plugin_bridge_imports` registers each import with exactly those slots; a wrapper is made only to expand strings. The call-site conversion bridges a Clean `integer` to an `"i32"` slot.

**Compiler-internal handles** (heap marks, transient and arena scopes, carry-over pools, validator rule pointers) are declared `integer:32` in the HIR builder and the resolver's built-ins, so they never take a 64-bit detour. The compile-time plugin ABI (typed-emission `external:` bridges and the `*_typed` exports) stays i32: plugin source declares those `integer:32` (typed-emission.md §2.2); the token parser accepts a sized return type in an `external:` block.

**Watch for:**
- A new runtime helper that takes or returns a count: register it with its real WASM types; the call boundary converts. Do not type a 32-bit native `integer` in the type checker without that registration.
- Code that matches `ConcreteType::Integer` for "an integer value": it misses plain `integer`; use `is_signed_integer()` / `is_integer64()`.
- A new place that stores a call result into a local without `store_to_local_with_conversion(callee type)`.

**Regression:** `tests/cln/bugfixes/integer_is_64_bit.cln`, `tests/test_integer_64_bit.rs` (each operator's overflow trap, `onError` not catching it, i64 export ABI).

## 29. Text Positions Are Characters, `any` Is Strict, Variables Are Set Before Use (Phase 3 step 2, compiler 0.33.204)

**Characters (decision 2.13, gap CF-03):** strings stay length-prefixed UTF-8, and the length prefix counts bytes, but every user-facing count or position is in Unicode code points. `src/stdlib/text.rs` registers `string.length` (`__text_count`), `charAt`, `charCodeAt`, `substring`, `indexOf` / `indexOfFrom`, `lastIndexOf` / `lastIndexOfFrom`, `padStart` / `padEnd`, `split` (`__text_split`: `""` gives `__text_chars`, any other delimiter the host `string.split` import) and `fromCharCode` LAST in `StringClass::register_heap_operations`, so they replace the byte-level registrations of `codegen_registration.rs` (§16); the byte-level `__string_substring` / `__string_index_of*` stay as helpers. `__text_offset(text, i)` turns a character position into a byte offset and `__text_index_at(text, b)` back, eight bytes per i64 load (`__text_count_range` counts the bytes that are not UTF-8 continuation bytes with a popcount). `iterate ch in text` walks `__text_chars(text)` (a `list<string>` made once). A position outside the text is the trap RUN022 (`__text_index_error`, "index <i> is outside a text of length <n>"); `substring` with its end before its start stops too. Internal compiler code must not call `string.length` / `string.substring` expecting bytes. Every target counts the same way: plugin builds (`--target=plugin`) count characters too since 0.33.205.

**Text position cache (0.33.205, `src/codegen/native_stdlib/text_cache.rs`):** a scan like `while i < s.length()` + `s.charAt(i)` must stay linear. A text of 64 bytes or more gets an entry in an 8-entry LRU cache at the fixed address 2048..2248 (the unused low memory, MEMORY_MODEL.md): address + byte length (the key), character count (count == bytes means ASCII, so positions are bytes, O(1)) and one checkpoint (character position, byte offset) that `__text_offset` / `__text_index_at` walk from (forward with word skips, or backward when closer) and then move. The 0.33.204 note "there is no safe per-string cache, because hosts reset and refill the heap" is answered by invalidation at every place memory is reused: `__text_forget(lo, hi)` (registered first in `register_memory_operations`) is called by `scope_pop` and `__scope_pop_keeping` (everything at or above the save-point), `__transient_scope_exit` (the pool from the mark to its end), `__carryover_copy` (the slot it rewrites), and by wrappers `__rewind__arena_scope_pop` / `__rewind_mem_scope_pop` / `__rewind__state_reset_all` that the import names are re-pointed to (`wrap_rewinding_imports`): after the host rewinds `__heap_ptr`, every entry at or above it is dropped. Hosts only write at the heap top (malloc or moving `__heap_ptr` up), never under a live entry, and never rewind between export calls (wasm_adapter, wasmtime_runner, host-bridge, loader.js checked 2026-12-07). **Watch for:** any new code path that moves `__heap_ptr` / `TRANSIENT_PTR` back or rewrites a string in place must call `__text_forget`; a new host import that rewinds the heap must be added to `wrap_rewinding_imports`. Pin: `tests/cln/bugfixes/text_positions_cache_follows_reused_memory.cln` (fails without the forget calls); timing: `tests/test_text_positions_linear.rs`.

**Strict `any` (gaps TYP-13/14/15):** `typechecker/any_strict.rs` walks the TAST after inference and reports SEM023 for every use of an `any` value other than the allowed ones (store in `any`, pass to `any`, return from `any`, field/element read, `default`, `is` / `is none` / `isnt none`, `typeName()`, `asX()`, `fromData`, `print`, placeholders). The MIR builder's implicit unboxing paths (`UnboxAnyTo*` on assignment, any arithmetic, `toInteger()` on any) are no longer reachable from source. A placeholder is lowered by the HIR builder to `.toString()` located at the string literal's start, before its expression (`is_placeholder`); a written `.toString()` on an `any` is SEM023. Parameter types come from the callee's symbol in `type_env` (the call's own `function` type lists the argument types).

**Set before read (decision 1.5, STM-01):** `typechecker/definite_assignment.rs` reports SCOPE006 for a read of a variable declared without a value that some path reaches unset (if/else meet; `return`, `break`, `continue`, `error(...)` end a path; loop bodies count inside only; `while true` keeps what was set at its `break`s). Names starting with `__` (compiler-made) are not tracked. Assigning a constant or a loop name is SCOPE007 (resolver: `loop_variables`).

**Loops (CF-02..CF-09):** `build_range_for_loop` copies the end and the step (`snapshot_value`) before the first pass and checks a non-literal step with `emit_fatal_check` ("range step is 0"); the list loop copies the list reference and reads its length once. A literal `step 0` is SEM004 in `infer_range_expression`; `inclusive` is a parse error.

**Regression:** `tests/test_phase3_semantics.rs`, `tests/cln/bugfixes/text_counts_unicode_code_points.cln`, `operator_precedence_power_and_comparison.cln`, `loop_end_step_and_list_worked_out_once.cln`, `any_used_without_conversion_rejected.cln`, `variable_read_before_set_rejected.cln`, `loop_name_is_read_only.cln`, `range_step_zero_rejected.cln`, `range_step_zero_at_run_time_stops.cln`, `json_whole_numbers_stay_integer.cln`.

## 30. Lists and Pairs Keep Their Address (#145, compiler 0.33.219)

**What:** a list or pairs is one shared value. Its 16-byte header never moves; the items live at the address in the header (`data` at offset 8 for a list, `entries` at offset 8 for a pairs), which is `header + 16` for a new collection. `list.add` / `list.add_f64` / `list.add_i64` (`list_behavior.rs`) and `pairs.set` (`pairs_ops.rs`) move only the items to a block of double the room and update `data`/`entries` and `capacity`. Before, growth moved the whole collection and the MIR builder wrote the new address back into the receiver variable or field, so every other holder (the caller of a function, an alias, a collection element, a task) kept the old block and lost the new items. The write-back is gone.

**Rule:** every element access goes through the header: `list_class::elem_addr` / `data_ptr` (offset-0 `Elem::load` / `store`), `emit_list_element_address` (`GetElementPtr`), the JSON/any converters (`json_class.rs`), `file.lines`, matrix rows and the class-JSON list builder. Reading `list + 16 + i * stride` is only right until the list first grows — the tests in `tests/cln/bugfixes/list_operations_after_growth.cln` grow every list before using it. Hosts: `string.split` writes `data = list + 16`; `list.push_f64` writes at `data` and never moves the header (wasm_adapter, wasmtime_runner, clean-server host-bridge, frame.ui loader).

**State without `start:`:** a non-literal state initializer runs at the top of its file's start. A file without `start:` now gets a synthesized one (`HirBuilder`, empty location, so IMPORT006 does not fire) and a browser build keeps the state-initialization prefix of every file's start (`compilation/hir_merge.rs` `state_init_prefix`, matched by the declarations' locations). Before, frame.ui's `__ui_islands_<tag>` / `instance_<tag>` stayed 0 in `frontend.wasm`; the objects lived at address 0 and only worked through the old write-back. Regression: `tests/test_state_initialized_without_start.rs`.

**Regression:** `tests/cln/bugfixes/list_grown_in_callee_is_seen_by_caller.cln`, `pairs_grown_in_callee_is_seen_by_caller.cln`, `collection_grown_in_task_is_seen_by_caller.cln`, `list_operations_after_growth.cln`, `collection_large_growth_in_callee.cln`.
