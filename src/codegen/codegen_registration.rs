//! Import and function registration for the `CodeGenerator`.
//! This module contains all `register_*` functions that set up WASM imports.

use super::native_stdlib;
use crate::error::CompilerError;
use crate::types::WasmType;
use tracing::debug;

impl super::CodeGenerator {
    /// Register file operation functions using WASM instructions from FileClass
    /// Only registers specification-compliant functions: file.read, file.write, file.append, file.exists, file.delete
    /// NOTE: File imports are now registered in register_import_functions_only() which is called first
    pub(crate) fn register_file_operations(&mut self) -> Result<(), CompilerError> {
        use crate::stdlib::file_class::FileClass;

        // File imports are already registered by register_import_functions_only()
        // Just register the wrapper functions (file.read, file.write, etc.)
        let file_class = FileClass::new();
        file_class.register_functions(self)?;

        // The command-line functions (decision 06): `env.args`,
        // `process.run`, `process.exit`.
        crate::stdlib::process_class::ProcessClass::new().register_functions(self)?;

        Ok(())
    }

    /// Register heap-probe imports for the STATE-A hunt with node-server.
    ///
    /// Called only when `--emit-heap-probes` is set. Zero cost when the flag
    /// is off (no imports, no callsites). Signatures ack'd in prompt
    /// 410a2312-836c-11f1-9d55-da25a95a496b:
    ///
    /// - `env._probe_ptr(tag: i32, ptr: i32) -> void`
    /// - `env._probe_ptr_dump() -> i32`    (LP-string JSON pointer)
    /// - `env._probe_ptr_reset() -> void`
    ///
    /// Must be called BEFORE any local functions (like the other `register_*_imports`
    /// families) so import indices sit before the local-function index space —
    /// WASM's funcidx puts all imports before local funcs.
    pub fn register_heap_probe_imports(&mut self) -> Result<(), CompilerError> {
        self.register_import_function("env", "_probe_ptr", &[WasmType::I32, WasmType::I32], None)?;
        self.register_import_function("env", "_probe_ptr_dump", &[], Some(WasmType::I32))?;
        self.register_import_function("env", "_probe_ptr_reset", &[], None)?;
        Ok(())
    }

    /// Register the boxed-Any JSON helpers (member/element access, typed
    /// collection boxing, decode sentinel checks). JSON parsing and
    /// serialization are host bridges — see `stdlib/json_class.rs`.
    /// BOOK: json-module
    pub fn register_json_operations(&mut self) -> Result<(), CompilerError> {
        use crate::stdlib::JsonClass;

        tracing::debug!(
            function_count = self.function_count,
            "Registering JSON operations"
        );

        let json_class = JsonClass::new();
        json_class.register_functions(self)?;

        tracing::debug!(
            function_count = self.function_count,
            "JSON operations registered successfully"
        );

        Ok(())
    }

    /// The instructions that stop the program with "out of memory": an
    /// allocation the memory cannot hold is a trap, never a null pointer or
    /// a silently wrong value (compiler-old #144). Uses `__err_fatal`
    /// (registered by `register_error_handling_operations`, which runs
    /// before every allocating runtime function); without it, a bare trap.
    pub(crate) fn out_of_memory_trap(
        &mut self,
    ) -> Result<Vec<wasm_encoder::Instruction<'static>>, CompilerError> {
        use wasm_encoder::Instruction;
        Ok(match self.get_function_index("__err_fatal") {
            Some(fatal) => {
                let message = self.get_or_create_string_offset("out of memory")?;
                vec![
                    Instruction::I32Const(message as i32),
                    Instruction::Call(fatal),
                    Instruction::Unreachable,
                ]
            }
            None => vec![Instruction::Unreachable],
        })
    }

    /// Register native memory allocation operations for standalone WASM execution
    /// These functions run entirely in WASM without host imports
    pub fn register_memory_operations(&mut self) -> Result<(), CompilerError> {
        use wasm_encoder::Instruction;
        // NATIVE: __text_forget(lo, hi) - drop the text position cache
        // entries (decision 2.13, `native_stdlib/text_cache.rs`) of texts in
        // a reused memory range. Registered first: every function below
        // that moves an allocation pointer back calls it.
        let text_forget_idx = self.register_function(
            native_stdlib::text_cache::TEXT_FORGET,
            &[WasmType::I32, WasmType::I32],
            None,
            &native_stdlib::text_cache::gen_text_forget(),
        )?;

        // NATIVE: malloc - bump allocator for memory allocation
        // Uses global 0 (HEAP_PTR_GLOBAL) as heap pointer
        // Parameters: size (i32)
        // Returns: pointer (i32) to allocated memory
        // An allocation that cannot be made prints "out of memory" and
        // traps (compiler-old #144).
        let out_of_memory = self.out_of_memory_trap()?;
        let malloc_instructions = native_stdlib::memory::gen_malloc(&out_of_memory);
        let malloc_idx = self.register_function(
            "__malloc",
            &[WasmType::I32],
            Some(WasmType::I32),
            &malloc_instructions,
        )?;
        // Create alias for internal use
        self.add_function_alias("malloc", malloc_idx);

        // NATIVE: free - bump-allocator no-op companion to malloc.
        // The export must exist so host bridges that guard reclamation with
        // `if (state.exports.free)` (e.g. cln-node-server memory-runtime.js)
        // proceed. Per-block reclaim is impossible in a bump allocator;
        // per-request reclaim is provided by `scope_push` / `scope_pop`.
        // Fixes COMPILER-NO-FREE-EXPORT-LEAKS-WASM-MEMORY.
        let free_instructions = native_stdlib::memory::gen_free();
        let free_idx = self.register_function(
            "__free",
            &[WasmType::I32],
            None, // void return
            &free_instructions,
        )?;
        self.add_function_alias("free", free_idx);

        // NATIVE: scope_push - returns current __heap_ptr as a save-point.
        // Hosts call this at the start of a request, then call scope_pop with
        // the returned value at the end to reclaim every allocation made in
        // between. O(1) region-based reclaim.
        let scope_push_instructions = native_stdlib::memory::gen_scope_push();
        let scope_push_idx = self.register_function(
            "__scope_push",
            &[],
            Some(WasmType::I32),
            &scope_push_instructions,
        )?;
        self.add_function_alias("scope_push", scope_push_idx);

        // NATIVE: scope_pop - resets __heap_ptr to the supplied save-point.
        // Pairs with scope_push. Caller must not retain references into the
        // reclaimed region.
        // The texts at or above the save-point are gone.
        let mut scope_pop_instructions = vec![
            Instruction::LocalGet(0),
            Instruction::I32Const(-1),
            Instruction::Call(text_forget_idx),
        ];
        scope_pop_instructions.extend(native_stdlib::memory::gen_scope_pop());
        let scope_pop_idx = self.register_function(
            "__scope_pop",
            &[WasmType::I32],
            None, // void return
            &scope_pop_instructions,
        )?;
        self.add_function_alias("scope_pop", scope_pop_idx);

        // NATIVE: scope_pop_keeping - reclaims the scope but preserves a
        // specified region by copying it below the mark first. Used by the
        // outer-loop accumulator rewrite to keep the finalized accumulator
        // alive while reclaiming all per-iter growth stages. See
        // `src/codegen/native_stdlib/memory.rs::gen_scope_pop_keeping`.
        // Everything at or above the save-point is reused (the keeper is
        // copied down to it).
        let mut scope_pop_keeping_instructions = vec![
            Instruction::LocalGet(0),
            Instruction::I32Const(-1),
            Instruction::Call(text_forget_idx),
        ];
        scope_pop_keeping_instructions.extend(native_stdlib::memory::gen_scope_pop_keeping());
        let scope_pop_keeping_idx = self.register_function_with_locals(
            "__scope_pop_keeping",
            &[WasmType::I32, WasmType::I32], // saved_ptr, keeper_ptr (Clean string)
            Some(WasmType::I32),             // returns new keeper ptr
            &[WasmType::I32, WasmType::I32], // local 2: total_len, local 3: i
            &scope_pop_keeping_instructions,
        )?;
        self.add_function_alias("scope_pop_keeping", scope_pop_keeping_idx);

        // NATIVE: memcpy - byte-by-byte memory copy
        // Parameters: dest (i32), src (i32), len (i32)
        // Returns: void
        let memcpy_instructions = native_stdlib::memory::gen_memcpy();
        self.register_function(
            "__memcpy",
            &[WasmType::I32, WasmType::I32, WasmType::I32],
            None, // void return
            &memcpy_instructions,
        )?;
        // Create alias for internal use
        if let Some(memcpy_idx) = self.get_function_index("__memcpy") {
            self.add_function_alias("memcpy", memcpy_idx);
        }

        // NATIVE: string_concat - concatenates two strings using malloc
        // Parameters: str1_ptr (i32), str2_ptr (i32)
        // Returns: pointer (i32) to new concatenated string
        let concat_instructions = native_stdlib::string_ops::gen_concat(malloc_idx);
        self.register_function(
            "__string_concat",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &concat_instructions,
        )?;
        // NOTE: Do NOT alias "string.concat" here - that would overwrite the host import
        // registered separately. The host import is preferred because it
        // handles memory allocation more reliably in the runtime environment.

        // NATIVE: string_builder_new/_append/_finalize — doubling-capacity
        // growable buffer used by the HIR-level accumulator-loop rewrite
        // that resolves CMP-SSR-MALLOC-OOM-PAGE-RENDER. See
        // `src/codegen/native_stdlib/string_builder.rs` for layout and
        // `src/hir/hir_builder/string_loops.rs::rewrite_string_accumulator_loops` for
        // the pattern that emits these calls.
        //
        // The trio is registered here (next to __string_concat) so they
        // share the same `malloc_idx` and live in the same WASM type
        // partition as every other native allocator helper.
        let sb_new_instructions = native_stdlib::string_builder::gen_string_builder_new(malloc_idx);
        let sb_new_idx = self.register_function_with_locals(
            "__string_builder_new",
            &[],
            Some(WasmType::I32),
            &[WasmType::I32], // local 0: builder_ptr
            &sb_new_instructions,
        )?;
        self.add_function_alias("string_builder_new", sb_new_idx);

        let sb_append_instructions =
            native_stdlib::string_builder::gen_string_builder_append(malloc_idx);
        let sb_append_idx = self.register_function_with_locals(
            "__string_builder_append",
            &[WasmType::I32, WasmType::I32], // builder_ptr, str_ptr
            Some(WasmType::I32),             // returns possibly-relocated builder
            &[
                WasmType::I32, // local 2: capacity
                WasmType::I32, // local 3: length
                WasmType::I32, // local 4: str_len
                WasmType::I32, // local 5: needed
                WasmType::I32, // local 6: new_capacity
                WasmType::I32, // local 7: new_builder_ptr
                WasmType::I32, // local 8: i
            ],
            &sb_append_instructions,
        )?;
        self.add_function_alias("string_builder_append", sb_append_idx);

        let sb_finalize_instructions = native_stdlib::string_builder::gen_string_builder_finalize();
        let sb_finalize_idx = self.register_function(
            "__string_builder_finalize",
            &[WasmType::I32], // builder_ptr
            Some(WasmType::I32),
            &sb_finalize_instructions,
        )?;
        self.add_function_alias("string_builder_finalize", sb_finalize_idx);

        // NATIVE: transient arena (transient_scope_enter / _exit /
        // transient_alloc) — second bump region for per-iteration
        // intermediates inside accumulator-rewritten loops. Replaces the
        // rolled-back `string_builder_reclaim` mechanism with a region
        // discipline that cannot dangle live pointers: outer-scope
        // values stay on the main heap, body-local intermediates flow
        // through the transient pool, and the per-iter scope_exit
        // resets only the transient pool. See
        // `native_stdlib/transient_arena.rs` for the architectural
        // motivation (Cyclone-style nested regions) and
        // CMP-SSR-RECLAIM-FREES-LIVE-POINTER for the failure mode this
        // pattern is designed to prevent. Registered here so they share
        // `malloc_idx` with the rest of the native allocator family.
        // The HIR rewriter starts emitting calls to these helpers in a
        // follow-up commit; this commit only adds infrastructure.
        let transient_enter_instructions =
            native_stdlib::transient_arena::gen_transient_scope_enter(malloc_idx);
        let transient_enter_idx = self.register_function_with_locals(
            "__transient_scope_enter",
            &[],
            Some(WasmType::I32),
            &[WasmType::I32], // local 0: pool_ptr (used during lazy init)
            &transient_enter_instructions,
        )?;
        self.add_function_alias("transient_scope_enter", transient_enter_idx);

        // After the pointer moves back, the pool from the mark to its end
        // is reused (a mark of 0 returns early: nothing was reset).
        let mut transient_exit_instructions =
            native_stdlib::transient_arena::gen_transient_scope_exit();
        transient_exit_instructions.extend([
            Instruction::LocalGet(0),
            Instruction::GlobalGet(native_stdlib::TRANSIENT_BASE_GLOBAL),
            Instruction::I32Const(native_stdlib::transient_arena::TRANSIENT_POOL_SIZE),
            Instruction::I32Add,
            Instruction::Call(text_forget_idx),
        ]);
        let transient_exit_idx = self.register_function(
            "__transient_scope_exit",
            &[WasmType::I32], // mark
            None,             // void
            &transient_exit_instructions,
        )?;
        self.add_function_alias("transient_scope_exit", transient_exit_idx);

        let transient_alloc_instructions =
            native_stdlib::transient_arena::gen_transient_alloc(malloc_idx);
        let transient_alloc_idx = self.register_function_with_locals(
            "__transient_alloc",
            &[WasmType::I32], // size
            Some(WasmType::I32),
            &[
                WasmType::I32, // local 1: base
                WasmType::I32, // local 2: ptr (saved TRANSIENT_PTR)
                WasmType::I32, // local 3: aligned_size
                WasmType::I32, // local 4: new_ptr
            ],
            &transient_alloc_instructions,
        )?;
        self.add_function_alias("transient_alloc", transient_alloc_idx);

        // NATIVE: carryover slot copy (`__carryover_copy`) — two-slot
        // ping-pong pool for an outer-scope string variable that is
        // reassigned once per iteration inside an accumulator-rewritten
        // loop. Fixes `CODEGEN-LOOP-OUTER-STRING-REASSIGN-LEAK`
        // (fingerprint `88dc6aeb0f8e`): before this helper, every iter
        // of the canonical `item = json.get(arr, i.toString())` shape
        // leaked the previous `item`'s bytes to the main heap, driving
        // O(N) growth that trips the 32 MB linear-memory cap at
        // ~3000 iterations.
        //
        // Signature: `(str_ptr: i32, slot: i32, pool: i32) -> i32`; `pool`
        // comes from `__carryover_pool_new` (one pair per rewritten
        // variable). See `native_stdlib/carryover.rs`.
        let carryover_pool_new_instructions =
            native_stdlib::carryover::gen_carryover_pool_new(malloc_idx);
        let carryover_pool_new_idx = self.register_function(
            "__carryover_pool_new",
            &[],
            Some(WasmType::I32),
            &carryover_pool_new_instructions,
        )?;
        self.add_function_alias("carryover_pool_new", carryover_pool_new_idx);

        // The slot is rewritten in place: forget the text it held before
        // returning the copy (the body ends with `local.get dst`).
        let mut carryover_copy_instructions =
            native_stdlib::carryover::gen_carryover_copy(malloc_idx);
        let carryover_result = carryover_copy_instructions.pop();
        debug_assert!(matches!(carryover_result, Some(Instruction::LocalGet(6))));
        carryover_copy_instructions.extend([
            Instruction::LocalGet(6),
            Instruction::LocalGet(6),
            Instruction::LocalGet(4),
            Instruction::I32Add,
            Instruction::Call(text_forget_idx),
            Instruction::LocalGet(6),
        ]);
        let carryover_copy_idx = self.register_function_with_locals(
            "__carryover_copy",
            &[WasmType::I32, WasmType::I32, WasmType::I32], // (src_str_ptr, slot, pool)
            Some(WasmType::I32),
            &[
                WasmType::I32, // local 3: len
                WasmType::I32, // local 4: total (aligned)
                WasmType::I32, // local 5: slot_base
                WasmType::I32, // local 6: dst_ptr
                WasmType::I32, // local 7: copy_i (memcpy loop counter)
            ],
            &carryover_copy_instructions,
        )?;
        self.add_function_alias("carryover_copy", carryover_copy_idx);

        // NATIVE: string_concat_transient — identical to __string_concat
        // but routes the result allocation through __transient_alloc
        // instead of __malloc. Used by the MIR builder when a string
        // concat's result is consumed inside an accumulator-rewritten
        // loop body (the transient scope established by Step 2). The
        // routing decision happens at MIR-build time based on the
        // lexical scope of the destination value — see
        // `src/mir/mir_builder/expressions.rs::is_string_concat` path.
        //
        // The body is exactly the same shape as __string_concat:
        // gen_concat is allocator-agnostic, parameterized over the
        // function index that performs the result allocation. Calling
        // it with transient_alloc_idx produces a concat that lands its
        // result in the transient pool. Caller responsibility: only
        // use this variant when the result is provably body-local
        // within a `transient_scope_enter` / `transient_scope_exit`
        // pair, otherwise the result is dangling after the scope exit.
        let concat_transient_instructions =
            native_stdlib::string_ops::gen_concat(transient_alloc_idx);
        let concat_transient_idx = self.register_function(
            "__string_concat_transient",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &concat_transient_instructions,
        )?;
        self.add_function_alias("string_concat_transient", concat_transient_idx);

        // NATIVE: string_builder_new_transient / _append_transient / _finalize_to_main
        // — parallel builder trio that lives in the transient arena, used by
        // the HIR singleshot accumulator rewrite (`rewrite_string_accumulator_
        // singleshot` in `src/hir/hir_builder/string_singleshot.rs`) to close the
        // SSR-LOOP-CLASS-METHOD-HTMLBLOCK-TRAP family (dashboard fingerprints
        // `5f77eb36` and `4c06a901`).
        //
        // Before this trio, the singleshot rewrite unconditionally called
        // `string_builder_new/_append/_finalize`, which allocate + grow on
        // the main bump heap. Every invocation of a helper matching the
        // singleshot shape (e.g. `render()` returning an `html:` block)
        // stranded ~500 bytes of doubling growth stages on the main heap
        // per call. In an SSR loop calling that helper N times per request,
        // the leak became N × ~500 bytes and eventually tripped
        // memory.grow. See `rewrite_string_accumulator_singleshot`'s
        // comment block at ~line 3421 for the historical justification of
        // main-heap allocation (correct for one-shot use, wrong when the
        // helper is called from a loop).
        //
        // The transient variants use the same body as the main variants
        // (gen_string_builder_new/_append are allocator-agnostic and take
        // an `alloc_func` index), so they can be registered by re-calling
        // the generator with `transient_alloc_idx` instead of `malloc_idx`.
        // `finalize_to_main` is the escape hatch: it memcpys the finalized
        // string into a fresh `__malloc`-allocated main-heap region so the
        // caller can hold the returned pointer past `__transient_scope_exit`.
        let sb_new_transient_instructions =
            native_stdlib::string_builder::gen_string_builder_new(transient_alloc_idx);
        let sb_new_transient_idx = self.register_function_with_locals(
            "__string_builder_new_transient",
            &[],
            Some(WasmType::I32),
            &[WasmType::I32],
            &sb_new_transient_instructions,
        )?;
        self.add_function_alias("string_builder_new_transient", sb_new_transient_idx);

        let sb_append_transient_instructions =
            native_stdlib::string_builder::gen_string_builder_append(transient_alloc_idx);
        let sb_append_transient_idx = self.register_function_with_locals(
            "__string_builder_append_transient",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &[
                WasmType::I32, // local 2: capacity
                WasmType::I32, // local 3: length
                WasmType::I32, // local 4: str_len
                WasmType::I32, // local 5: needed
                WasmType::I32, // local 6: new_capacity
                WasmType::I32, // local 7: new_builder_ptr
                WasmType::I32, // local 8: i
            ],
            &sb_append_transient_instructions,
        )?;
        self.add_function_alias("string_builder_append_transient", sb_append_transient_idx);

        let sb_finalize_to_main_instructions =
            native_stdlib::string_builder::gen_string_builder_finalize_to_main(malloc_idx);
        let sb_finalize_to_main_idx = self.register_function_with_locals(
            "__string_builder_finalize_to_main",
            &[WasmType::I32], // builder_ptr
            Some(WasmType::I32),
            &[
                WasmType::I32, // local 1: length
                WasmType::I32, // local 2: new_ptr
                WasmType::I32, // local 3: i
            ],
            &sb_finalize_to_main_instructions,
        )?;
        self.add_function_alias("string_builder_finalize_to_main", sb_finalize_to_main_idx);

        // NATIVE: string_index_of - finds substring in string
        // Parameters: str_ptr (i32), search_ptr (i32)
        // Returns: index (i32) or -1 if not found
        let string_index_of_instructions = native_stdlib::string_ops::gen_index_of();
        let string_index_of_idx = self.register_function(
            "__string_index_of",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &string_index_of_instructions,
        )?;
        self.add_function_alias("string.indexOf", string_index_of_idx);

        // NATIVE: string_index_of_from - finds substring in string starting from index
        // Parameters: str_ptr (i32), search_ptr (i32), start_index (i32)
        // Returns: index (i32) or -1 if not found
        let string_index_of_from_instructions = native_stdlib::string_ops::gen_index_of_from();
        let string_index_of_from_idx = self.register_function_with_locals(
            "__string_index_of_from",
            &[WasmType::I32, WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &[
                WasmType::I32, // str_len
                WasmType::I32, // search_len
                WasmType::I32, // i
                WasmType::I32, // j
                WasmType::I32, // match
            ],
            &string_index_of_from_instructions,
        )?;
        self.add_function_alias("string.indexOfFrom", string_index_of_from_idx);

        // NATIVE: string_contains - checks if string contains substring
        // Parameters: str_ptr (i32), search_ptr (i32)
        // Returns: boolean (i32)
        let string_contains_instructions =
            native_stdlib::string_ops::gen_contains(string_index_of_idx);
        let string_contains_idx = self.register_function(
            "__string_contains",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &string_contains_instructions,
        )?;
        self.add_function_alias("string.contains", string_contains_idx);

        // NATIVE: string_last_index_of - finds last occurrence of substring in string
        // Parameters: str_ptr (i32), search_ptr (i32)
        // Returns: index (i32) or -1 if not found
        let string_last_index_of_instructions = native_stdlib::string_ops::gen_last_index_of();
        let string_last_index_of_idx = self.register_function_with_locals(
            "__string_last_index_of",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &[
                WasmType::I32,
                WasmType::I32,
                WasmType::I32,
                WasmType::I32,
                WasmType::I32,
                WasmType::I32,
            ], // 6 extra locals
            &string_last_index_of_instructions,
        )?;
        self.add_function_alias("string.lastIndexOf", string_last_index_of_idx);

        // NATIVE: string_last_index_of_from - finds last occurrence of substring starting from index
        // Parameters: str_ptr (i32), search_ptr (i32), start_index (i32)
        // Returns: index (i32) or -1 if not found
        let string_last_index_of_from_instructions =
            native_stdlib::string_ops::gen_last_index_of_from();
        let string_last_index_of_from_idx = self.register_function_with_locals(
            "__string_last_index_of_from",
            &[WasmType::I32, WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &[
                WasmType::I32, // str_len
                WasmType::I32, // search_len
                WasmType::I32, // i
                WasmType::I32, // j
                WasmType::I32, // match
                WasmType::I32, // result
            ],
            &string_last_index_of_from_instructions,
        )?;
        self.add_function_alias("string.lastIndexOfFrom", string_last_index_of_from_idx);

        // NATIVE: string_starts_with - checks if string starts with prefix
        // Parameters: str_ptr (i32), prefix_ptr (i32)
        // Returns: boolean (i32)
        let string_starts_with_instructions = native_stdlib::string_ops::gen_starts_with();
        let string_starts_with_idx = self.register_function_with_locals(
            "__string_starts_with",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &[WasmType::I32, WasmType::I32, WasmType::I32], // 3 extra locals
            &string_starts_with_instructions,
        )?;
        self.add_function_alias("string.startsWith", string_starts_with_idx);

        // NATIVE: string_ends_with - checks if string ends with suffix
        // Parameters: str_ptr (i32), suffix_ptr (i32)
        // Returns: boolean (i32)
        let string_ends_with_instructions = native_stdlib::string_ops::gen_ends_with();
        let string_ends_with_idx = self.register_function_with_locals(
            "__string_ends_with",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &[WasmType::I32, WasmType::I32, WasmType::I32, WasmType::I32], // 4 extra locals
            &string_ends_with_instructions,
        )?;
        self.add_function_alias("string.endsWith", string_ends_with_idx);

        // NATIVE: string_substring - extracts a substring from a string
        // Parameters: str_ptr (i32), start (i32), end (i32)
        // Returns: pointer (i32) to new string
        // Locals: str_len, new_len, new_ptr, i — needed because gen_substring
        // now clamps signed indices per spec (stdlib-reference.md line 165);
        // reading `str_len` requires a scratch local. Was 3 locals pre-clamp.
        let string_substring_instructions = native_stdlib::string_ops::gen_substring(malloc_idx);
        let string_substring_idx = self.register_function_with_locals(
            "__string_substring",
            &[WasmType::I32, WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &[WasmType::I32, WasmType::I32, WasmType::I32, WasmType::I32],
            &string_substring_instructions,
        )?;
        self.add_function_alias("string.substring", string_substring_idx);

        // NATIVE: string_from_char_code - converts integer code point to single-char string
        // Parameters: code_point (i32)
        // Returns: pointer (i32) to new 1-char string
        let from_char_code_instructions = native_stdlib::string_ops::gen_from_char_code(malloc_idx);
        let from_char_code_idx = self.register_function_with_locals(
            "__string_from_char_code",
            &[WasmType::I32],
            Some(WasmType::I32),
            &[WasmType::I32], // local 1: new_ptr
            &from_char_code_instructions,
        )?;
        self.add_function_alias("string.fromCharCode", from_char_code_idx);

        // NATIVE: int_to_string - converts integer to string using malloc
        // Parameters: value (i32)
        // Returns: pointer (i32) to new string
        let int_to_string_instructions =
            native_stdlib::type_conversions::gen_int_to_string(malloc_idx);
        self.register_function(
            "__int_to_string",
            &[WasmType::I32],
            Some(WasmType::I32),
            &int_to_string_instructions,
        )?;
        // Create aliases - int_to_string is the internal name used throughout the pipeline
        if let Some(its_idx) = self.get_function_index("__int_to_string") {
            self.add_function_alias("int_to_string", its_idx);
            self.add_function_alias("integer.toString", its_idx);
        }

        // NATIVE: int64_to_string - converts 64-bit integer to string using malloc
        // Parameter local 0 is i64; the function mirrors __int_to_string but with i64
        // arithmetic so values outside the i32 range round-trip correctly. Locals 1, 3,
        // 5, 6, 7 are i32 (flag, counts, pointers); locals 2 and 4 are i64 (abs_value, temp).
        let int64_to_string_instructions =
            native_stdlib::type_conversions::gen_int64_to_string(malloc_idx);
        self.register_function_with_locals(
            "__int64_to_string",
            &[WasmType::I64],
            Some(WasmType::I32),
            &[
                WasmType::I32, // local 1: is_negative
                WasmType::I64, // local 2: abs_value
                WasmType::I32, // local 3: digit_count
                WasmType::I64, // local 4: temp
                WasmType::I32, // local 5: new_ptr
                WasmType::I32, // local 6: write_pos
                WasmType::I32, // local 7: digit
            ],
            &int64_to_string_instructions,
        )?;
        if let Some(idx) = self.get_function_index("__int64_to_string") {
            self.add_function_alias("int64_to_string", idx);
        }

        // NATIVE: bool_to_string - returns pointer to pre-allocated "true" or "false" string
        // Parameters: bool_value (i32, 0 or non-zero)
        // Returns: pointer (i32) to "true" or "false" string
        let true_ptr = self.get_or_create_string_offset("true")?;
        let false_ptr = self.get_or_create_string_offset("false")?;
        let bool_to_string_instructions =
            native_stdlib::type_conversions::gen_bool_to_string(true_ptr, false_ptr);
        self.register_function(
            "__bool_to_string",
            &[WasmType::I32],
            Some(WasmType::I32),
            &bool_to_string_instructions,
        )?;
        // Create aliases - bool_to_string is the internal name used throughout the pipeline
        if let Some(bts_idx) = self.get_function_index("__bool_to_string") {
            self.add_function_alias("bool_to_string", bts_idx);
            self.add_function_alias("boolean.toString", bts_idx);
        }

        self.register_text_to_number_conversions()?;

        // List methods (get, set, pop, indexOf, contains, ...) are registered
        // by `ListManager` in `register_list_operations`.

        // NATIVE: list_push_i32 - add element to end of list (IN-PLACE MUTATION)
        // This mutates the list in place - no reallocation, no new pointer.
        // Safe because empty lists are pre-allocated with capacity 8.
        // Parameters: list_ptr (i32), value (i32)
        // Returns: list_ptr (i32) - same pointer, mutated in place
        let list_push_i32_instructions = native_stdlib::list_ops::gen_push_i32_inplace();
        self.register_function(
            "__list_push_i32",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &list_push_i32_instructions,
        )?;
        if let Some(lpu_idx) = self.get_function_index("__list_push_i32") {
            self.add_function_alias("list.push", lpu_idx);
            self.add_function_alias("array_push", lpu_idx);
        }

        self.wrap_rewinding_imports(text_forget_idx)?;

        Ok(())
    }

    /// Route the host imports that may move `__heap_ptr` back through a
    /// wrapper that forgets the text position cache entries above the new
    /// heap top afterwards (`native_stdlib/text_cache.rs`). Program code
    /// calls them by name, so the name is re-pointed at the wrapper; the
    /// import itself is unchanged. Imports are all registered before
    /// `register_memory_operations`.
    fn wrap_rewinding_imports(&mut self, text_forget_idx: u32) -> Result<(), CompilerError> {
        use wasm_encoder::Instruction;
        for name in ["_arena_scope_pop", "mem_scope_pop", "_state_reset_all"] {
            if !self.imported_functions.contains(name) {
                continue;
            }
            let Some(import_idx) = self.get_function_index(name) else {
                continue;
            };
            let Some((params, results)) = self.function_types_by_index(import_idx) else {
                continue;
            };
            let mut body: Vec<Instruction> = (0..params.len() as u32)
                .map(Instruction::LocalGet)
                .collect();
            body.push(Instruction::Call(import_idx));
            body.extend(native_stdlib::text_cache::forget_above_heap(
                text_forget_idx,
            ));
            let wrapper = self.register_function(
                &format!("__rewind_{name}"),
                &params,
                results.first().copied(),
                &body,
            )?;
            self.add_function_alias(name, wrapper);
        }
        Ok(())
    }

    /// `.toInteger()` and `.toNumber()` of a string (stdlib-reference.md §3):
    /// `__string_to_int` (`string.toInteger`), `__string_to_int64` (an `any`
    /// holding text converted to `integer:64`) and `__string_to_number`
    /// (`string.toNumber`). Text that is not a number, or a number outside
    /// the target's range, raises an error through `__conversion_error`
    /// (`__err_raise`), so `onError` catches it. Needs `__string_concat` and
    /// the error-handling runtime.
    fn register_text_to_number_conversions(&mut self) -> Result<(), CompilerError> {
        use native_stdlib::type_conversions::{
            gen_conversion_error, gen_string_to_integer, gen_string_to_number, ConversionErrors,
        };
        let required = |this: &Self, name: &str| {
            this.get_function_index(name).ok_or_else(|| {
                CompilerError::codegen_error(
                    format!("text-to-number conversions need '{name}', which was not registered"),
                    None,
                    None,
                )
            })
        };
        let concat_idx = required(self, "__string_concat")?;
        let err_raise_idx = required(self, "__err_raise")?;
        let string_to_float_idx = required(self, "string_to_float")?;

        let quote_ptr = self.get_or_create_string_offset("'")?;
        let raise = self.register_function(
            "__conversion_error",
            &[WasmType::I32, WasmType::I32],
            None,
            &gen_conversion_error(concat_idx, err_raise_idx, quote_ptr),
        )?;

        let integer_errors = ConversionErrors {
            raise,
            invalid: self.get_or_create_string_offset("' is not a valid integer")?,
            too_large: self.get_or_create_string_offset("' is too large for integer:32")?,
            too_small: self.get_or_create_string_offset("' is too small for integer:32")?,
        };
        // Plain `integer` is 64-bit (decision 2.9).
        let integer64_errors = ConversionErrors {
            too_large: self.get_or_create_string_offset("' is too large for integer")?,
            too_small: self.get_or_create_string_offset("' is too small for integer")?,
            ..integer_errors
        };
        let integer_locals = [
            WasmType::I32, // 1: len
            WasmType::I32, // 2: negative
            WasmType::I32, // 3: i
            WasmType::I64, // 4: magnitude
            WasmType::I32, // 5: byte / digit
            WasmType::I64, // 6: limit
            WasmType::I64, // 7: digit
        ];
        let to_int = self.register_function_with_locals(
            "__string_to_int",
            &[WasmType::I32],
            Some(WasmType::I32),
            &integer_locals,
            &gen_string_to_integer(false, false, integer_errors),
        )?;
        self.add_function_alias("string_to_int", to_int);
        // `text.toInteger()` gives a plain (64-bit) `integer`.
        let to_int64 = self.register_function_with_locals(
            "__string_to_int64",
            &[WasmType::I32],
            Some(WasmType::I64),
            &integer_locals,
            &gen_string_to_integer(true, false, integer64_errors),
        )?;
        self.add_function_alias("string.toInteger", to_int64);
        for (name, wide, type_name) in [
            (
                crate::typechecker::tast::STRING_TO_U32,
                false,
                "integer:32u",
            ),
            (crate::typechecker::tast::STRING_TO_U64, true, "integer:64u"),
        ] {
            let errors = ConversionErrors {
                too_large: self
                    .get_or_create_string_offset(&format!("' is too large for {type_name}"))?,
                too_small: self
                    .get_or_create_string_offset(&format!("' is too small for {type_name}"))?,
                ..integer_errors
            };
            self.register_function_with_locals(
                name,
                &[WasmType::I32],
                Some(if wide { WasmType::I64 } else { WasmType::I32 }),
                &integer_locals,
                &gen_string_to_integer(wide, true, errors),
            )?;
        }

        let number_errors = ConversionErrors {
            raise,
            invalid: self.get_or_create_string_offset("' is not a valid number")?,
            too_large: self.get_or_create_string_offset("' is too large for number")?,
            too_small: self.get_or_create_string_offset("' is too small for number")?,
        };
        let to_number = self.register_function_with_locals(
            "__string_to_number",
            &[WasmType::I32],
            Some(WasmType::F64),
            &[
                WasmType::I32, // 1: len
                WasmType::I32, // 2: i
                WasmType::I32, // 3: byte
                WasmType::I32, // 4: mantissa digits
                WasmType::I32, // 5: exponent digits
                WasmType::F64, // 6: result
            ],
            &gen_string_to_number(string_to_float_idx, number_errors),
        )?;
        self.add_function_alias("string.toNumber", to_number);

        // `.toBoolean()` of a string, and an `any` holding text converted
        // to `boolean`.
        let invalid_boolean = self.get_or_create_string_offset("' is not a valid boolean")?;
        self.register_function_with_locals(
            "string.toBoolean",
            &[WasmType::I32],
            Some(WasmType::I32),
            &[WasmType::I32], // 1: len
            &native_stdlib::type_conversions::gen_string_to_boolean(raise, invalid_boolean),
        )?;

        // `.toInteger()` of a number, and an `any` holding a number converted
        // to an integer: NaN and out-of-range values raise
        // "<value> does not fit in <type>" instead of saturating.
        let float_to_string_idx = required(self, "float_to_string")?;
        // The failure carries the code RUN013 (InvalidIntegerConversion):
        // `error.code` names it (decisions TYP-05, 1.10; gap ECR-13).
        let raise_code_idx = required(self, "__err_raise_code")?;
        let run013 = self.get_or_create_string_offset("RUN013")?;
        let raise_run013_idx = self.register_function(
            "__err_raise_run013",
            &[WasmType::I32],
            None,
            &[
                wasm_encoder::Instruction::LocalGet(0),
                wasm_encoder::Instruction::I32Const(run013 as i32),
                wasm_encoder::Instruction::Call(raise_code_idx),
            ],
        )?;
        for (name, wide, type_name) in [
            ("__number_to_integer", false, "integer:32"),
            ("__number_to_integer64", true, "integer"),
        ] {
            let message =
                self.get_or_create_string_offset(&format!(" does not fit in {type_name}"))?;
            let idx = self.register_function(
                name,
                &[WasmType::F64],
                Some(if wide { WasmType::I64 } else { WasmType::I32 }),
                &native_stdlib::type_conversions::gen_number_to_integer(
                    wide,
                    float_to_string_idx,
                    concat_idx,
                    raise_run013_idx,
                    message,
                ),
            )?;
            if wide {
                self.add_function_alias("number.toInteger", idx);
            }
        }

        // A wider integer stored into a sized integer (type-system.md §6):
        // `__integer_fit_<type>(value: i64) -> i64` raises "<value> does not
        // fit in <type>". Only modules that narrow a value call them, except
        // `__integer_fit_integer`, which `any` → `integer` conversions call
        // (`emit_any_unbox`).
        let int64_to_string = required(self, "__int64_to_string")?;
        // The text of an `integer:64u`.
        let uint64_to_string = self.register_function(
            "__uint64_to_string",
            &[WasmType::I64],
            Some(WasmType::I32),
            &native_stdlib::type_conversions::gen_uint64_to_string(int64_to_string, concat_idx),
        )?;
        self.add_function_alias("uint64_to_string", uint64_to_string);
        // A number stored into a `number:32` (decision TYP-05).
        if self.has_reachable_prefix(crate::typechecker::tast::NUMBER_FIT_32) {
            let message = self.get_or_create_string_offset(" does not fit in number:32")?;
            self.register_function_with_locals(
                crate::typechecker::tast::NUMBER_FIT_32,
                &[WasmType::F64],
                Some(WasmType::F64),
                &[WasmType::F64],
                &native_stdlib::type_conversions::gen_number_fit_32(
                    float_to_string_idx,
                    concat_idx,
                    err_raise_idx,
                    message,
                ),
            )?;
        }
        for (suffix, type_name, min, max) in native_stdlib::type_conversions::INTEGER_FIT_TARGETS {
            for unsigned_source in [false, true] {
                let name = if unsigned_source {
                    format!("__integer_fit_{suffix}_u")
                } else {
                    format!("__integer_fit_{suffix}")
                };
                // `any` → `integer:32` conversions call `__integer_fit_32`
                // (`emit_any_unbox`).
                let always = matches!(suffix, "integer" | "32") && !unsigned_source;
                if !always && !self.has_reachable_prefix(&name) {
                    continue;
                }
                let message =
                    self.get_or_create_string_offset(&format!(" does not fit in {type_name}"))?;
                self.register_function(
                    &name,
                    &[WasmType::I64],
                    Some(WasmType::I64),
                    &native_stdlib::type_conversions::gen_integer_fit(
                        min,
                        max,
                        unsigned_source,
                        int64_to_string,
                        uint64_to_string,
                        concat_idx,
                        err_raise_idx,
                        message,
                    ),
                )?;
            }
        }
        Ok(())
    }

    /// Register list operation functions using WASM instructions from ListManager.
    /// Runs after the native memory operations so heap-backed list and string
    /// methods can call `__malloc`.
    pub(crate) fn register_list_operations(&mut self) -> Result<(), CompilerError> {
        use crate::stdlib::list_ops::ListManager;

        ListManager::new().register_functions(self)
    }

    /// Register the matrix methods and operators (`matrix.*`,
    /// `src/stdlib/matrix_class.rs`). Needs `__malloc` and `__err_raise`.
    pub(crate) fn register_matrix_operations(&mut self) -> Result<(), CompilerError> {
        crate::stdlib::matrix_class::register_functions(self)
    }

    /// Register the functions of the `bytes` type (`bytes.*`,
    /// `src/stdlib/bytes_class.rs`). Needs `__malloc`, `__string_concat`,
    /// `__int64_to_string`, `__err_raise` and `__err_fatal`.
    pub(crate) fn register_bytes_operations(&mut self) -> Result<(), CompilerError> {
        crate::stdlib::bytes_class::register_functions(self)
    }

    /// Register HTTP operation functions using HttpClass
    pub(crate) fn register_http_operations(&mut self) -> Result<(), CompilerError> {
        use crate::stdlib::http_class::HttpClass;

        // Create an HttpClass instance and register its functions
        let http_class = HttpClass::new();
        http_class.register_functions(self)?;

        Ok(())
    }

    /// Register math operation functions using MathClass
    pub(crate) fn register_math_operations(&mut self) -> Result<(), CompilerError> {
        use crate::stdlib::math_class::MathClass;
        use crate::types::WasmType;

        // FIRST: the host math imports MathClass aliases (`math.sin` →
        // `math_sin`). Each import is emitted only when the program reaches
        // it under either name (Import Minimality Rule): `x ^ y` needs
        // `math_pow` alone, not every transcendental function.
        const UNARY: &[(&str, &[&str])] = &[
            ("math_sin", &["math.sin"]),
            ("math_cos", &["math.cos"]),
            ("math_tan", &["math.tan"]),
            ("math_asin", &["math.asin"]),
            ("math_acos", &["math.acos"]),
            ("math_atan", &["math.atan"]),
            ("math_sinh", &["math.sinh"]),
            ("math_cosh", &["math.cosh"]),
            ("math_tanh", &["math.tanh"]),
            ("math_ln", &["math.ln", "math.log"]),
            ("math_log10", &["math.log10"]),
            ("math_log2", &["math.log2"]),
            ("math_exp", &["math.exp"]),
            ("math_exp2", &["math.exp2"]),
        ];
        const BINARY: &[(&str, &[&str])] =
            &[("math_pow", &["math.pow"]), ("math_atan2", &["math.atan2"])];

        for (import, aliases) in UNARY {
            if self.is_reachable_name(import, aliases) {
                self.register_import_function(
                    "env",
                    import,
                    &[WasmType::F64],
                    Some(WasmType::F64),
                )?;
            }
        }
        for (import, aliases) in BINARY {
            if self.is_reachable_name(import, aliases) {
                self.register_import_function(
                    "env",
                    import,
                    &[WasmType::F64, WasmType::F64],
                    Some(WasmType::F64),
                )?;
            }
        }
        // Random number generation — returns f64 in [0.0, 1.0)
        if self.is_reachable_name("math_random", &["math.random"]) {
            self.register_import_function("env", "math_random", &[], Some(WasmType::F64))?;
        }

        // THEN: Create MathClass instance which creates aliases and native functions
        let math_class = MathClass::new();
        math_class.register_functions(self)?;

        Ok(())
    }

    /// Register the integer math helpers that raise "integer overflow"
    /// (`math.abs(integer)`, integer `^`). Needs `__err_raise`.
    pub(crate) fn register_checked_integer_functions(&mut self) -> Result<(), CompilerError> {
        crate::stdlib::math_class::MathClass::new().register_checked_integer_functions(self)
    }

    /// Register string.split as an import
    /// This must be called BEFORE any stdlib functions are registered
    /// because WASM requires all imports to come before internal functions
    pub fn register_string_split_import(&mut self) -> Result<(), CompilerError> {
        use crate::types::WasmType;

        // Register string.split as an import that routes to the runtime function
        // This takes (string_ptr, delimiter_ptr) and returns a list pointer
        self.register_import_function(
            "env",
            "string.split",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
        )?;

        Ok(())
    }

    /// Register string trim functions as native WASM implementations
    /// These are pure WASM functions that trim whitespace from strings without host imports
    pub fn register_string_trim_imports(&mut self) -> Result<(), CompilerError> {
        use crate::types::WasmType;

        // Get malloc function index - required for allocating new trimmed strings
        let malloc_idx = self
            .get_function_index("__malloc")
            .or_else(|| self.get_function_index("malloc"))
            .ok_or_else(|| {
                CompilerError::codegen_error(
                    "malloc not registered before trim functions",
                    None,
                    None,
                )
            })?;

        // NATIVE: string_trim - trims whitespace from both ends
        // Parameters: str_ptr (i32)
        // Returns: pointer (i32) to new trimmed string
        let trim_instructions = native_stdlib::string_ops::gen_trim(malloc_idx);
        let trim_idx = self.register_function_with_locals(
            "__string_trim",
            &[WasmType::I32],
            Some(WasmType::I32),
            &[
                WasmType::I32, // str_len
                WasmType::I32, // start_idx
                WasmType::I32, // end_idx
                WasmType::I32, // new_len
                WasmType::I32, // new_ptr
                WasmType::I32, // i
                WasmType::I32, // temp byte
            ],
            &trim_instructions,
        )?;

        // NATIVE: string_trim_start - trims whitespace from start
        // Parameters: str_ptr (i32)
        // Returns: pointer (i32) to new trimmed string
        let trim_start_instructions = native_stdlib::string_ops::gen_trim_start(malloc_idx);
        let trim_start_idx = self.register_function_with_locals(
            "__string_trim_start",
            &[WasmType::I32],
            Some(WasmType::I32),
            &[
                WasmType::I32, // str_len
                WasmType::I32, // start_idx
                WasmType::I32, // new_len
                WasmType::I32, // new_ptr
                WasmType::I32, // i
                WasmType::I32, // temp byte
            ],
            &trim_start_instructions,
        )?;

        // NATIVE: string_trim_end - trims whitespace from end
        // Parameters: str_ptr (i32)
        // Returns: pointer (i32) to new trimmed string
        let trim_end_instructions = native_stdlib::string_ops::gen_trim_end(malloc_idx);
        let trim_end_idx = self.register_function_with_locals(
            "__string_trim_end",
            &[WasmType::I32],
            Some(WasmType::I32),
            &[
                WasmType::I32, // str_len
                WasmType::I32, // end_idx
                WasmType::I32, // new_ptr
                WasmType::I32, // i
                WasmType::I32, // temp byte
            ],
            &trim_end_instructions,
        )?;

        // Add canonical dot-notation aliases
        self.add_function_alias("string.trim", trim_idx);
        self.add_function_alias("string.trimStart", trim_start_idx);
        self.add_function_alias("string.trimEnd", trim_end_idx);

        // NATIVE: string_to_upper - converts string to uppercase (ASCII)
        let to_upper_instructions = native_stdlib::string_ops::gen_to_upper(malloc_idx);
        let to_upper_idx = self.register_function_with_locals(
            "__string_to_upper",
            &[WasmType::I32],    // str_ptr
            Some(WasmType::I32), // returns new_ptr
            &[
                WasmType::I32, // str_len
                WasmType::I32, // new_ptr
                WasmType::I32, // i (loop counter)
                WasmType::I32, // ch
            ],
            &to_upper_instructions,
        )?;
        self.add_function_alias("string.toUpperCase", to_upper_idx);

        // NATIVE: string_to_lower - converts string to lowercase (ASCII)
        let to_lower_instructions = native_stdlib::string_ops::gen_to_lower(malloc_idx);
        let to_lower_idx = self.register_function_with_locals(
            "__string_to_lower",
            &[WasmType::I32],    // str_ptr
            Some(WasmType::I32), // returns new_ptr
            &[
                WasmType::I32, // str_len
                WasmType::I32, // new_ptr
                WasmType::I32, // i (loop counter)
                WasmType::I32, // ch
            ],
            &to_lower_instructions,
        )?;
        self.add_function_alias("string.toLowerCase", to_lower_idx);

        Ok(())
    }

    /// Register string_compare function import
    /// This is used for string equality comparisons (==, !=)
    pub fn register_string_compare_import(&mut self) -> Result<(), CompilerError> {
        use crate::types::WasmType;

        // Register string_compare as an import that compares two strings
        // Returns 1 if equal, 0 if not equal
        // The alias exists only when the import does (it is tree-shaken
        // when no string comparison is reachable).
        if let Some(idx) = self.register_import_function(
            "env",
            "string_compare",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
        )? {
            self.add_function_alias("string.compare", idx);
        }

        Ok(())
    }

    /// Register string_replace function import
    /// This is used for the string.replace() method
    pub fn register_string_replace_import(&mut self) -> Result<(), CompilerError> {
        use crate::types::WasmType;

        // Register string_replace as an import that replaces all occurrences of a substring
        // Parameters: (string_ptr: i32, search_ptr: i32, replace_ptr: i32) -> i32
        // The aliases exist only when the import does (it is tree-shaken
        // when no replace is reachable).
        if let Some(idx) = self.register_import_function(
            "env",
            "string_replace",
            &[WasmType::I32, WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
        )? {
            self.add_function_alias("string.replace", idx);
            // replaceAll uses the same host function (replaces all occurrences)
            self.add_function_alias("string.replaceAll", idx);
        }

        Ok(())
    }

    /// Register string_repeat as a host import.
    /// Signature: (str_ptr: i32, str_len: i32, count: i32) -> i32  (result ptr)
    /// Register the raw `string_repeat` host import (imports phase only).
    /// Call `register_string_repeat_wrapper()` AFTER all imports.
    pub fn register_string_repeat_import(&mut self) -> Result<(), CompilerError> {
        use crate::types::WasmType;
        self.register_import_function(
            "env",
            "string_repeat",
            &[WasmType::I32, WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
        )?;
        Ok(())
    }

    /// Create the `string.repeat(str_ptr, count)` WASM wrapper that reads the
    /// length from memory and calls the raw `string_repeat(ptr, len, count)` host.
    /// Must be called AFTER all imports.
    pub fn register_string_repeat_wrapper(&mut self) -> Result<(), CompilerError> {
        use crate::types::WasmType;
        use wasm_encoder::Instruction;

        let raw_idx = match self.function_map.get("string_repeat").copied() {
            Some(idx) => idx,
            None => return Ok(()), // import not registered
        };

        let wrapper_instructions = vec![
            Instruction::LocalGet(0), // str_ptr
            Instruction::LocalGet(0), // str_ptr again — to load len
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }), // len = i32.load(str_ptr)
            Instruction::LocalGet(1), // count
            Instruction::Call(raw_idx),
        ];
        let wrapper_idx = self.register_function(
            "__string_repeat_wrapper",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &wrapper_instructions,
        )?;
        self.add_function_alias("string.repeat", wrapper_idx);
        Ok(())
    }

    /// Register raw imports for the endpoint-test bridge functions (imports phase only).
    /// `_test_http_request`:    10 x i32 (5 str ptr+len pairs) -> i32 handle
    /// `_test_response_status`: (handle: i32) -> integer status (i64, decision 2.9)
    /// `_test_response_body`:   (handle: i32) -> i32 (string structure ptr)
    /// Call `register_test_bridge_wrappers()` AFTER all imports.
    pub fn register_test_bridge_imports(&mut self) -> Result<(), CompilerError> {
        use crate::types::WasmType;
        self.register_import_function(
            "env",
            "_test_http_request",
            &[
                WasmType::I32,
                WasmType::I32, // method ptr+len
                WasmType::I32,
                WasmType::I32, // path ptr+len
                WasmType::I32,
                WasmType::I32, // body ptr+len
                WasmType::I32,
                WasmType::I32, // header-key ptr+len
                WasmType::I32,
                WasmType::I32, // header-value ptr+len
            ],
            Some(WasmType::I32),
        )?;
        self.register_import_function(
            "env",
            "_test_response_status",
            &[WasmType::I32],
            Some(WasmType::I64),
        )?;
        self.register_import_function(
            "env",
            "_test_response_body",
            &[WasmType::I32],
            Some(WasmType::I32),
        )?;
        Ok(())
    }

    /// Create the `_test_http_request_clean` WASM wrapper.
    /// Takes 5 string structure pointers (each pointing to [len:4][data]), reads their
    /// lengths from memory, and calls the `_test_http_request` host import with 10 i32 params.
    /// Must be called AFTER all imports.
    pub fn register_test_bridge_wrappers(&mut self) -> Result<(), CompilerError> {
        use crate::types::WasmType;
        use wasm_encoder::Instruction;

        let raw_idx = match self.function_map.get("_test_http_request").copied() {
            Some(idx) => idx,
            None => return Ok(()),
        };

        // Wrapper: (method_ptr, path_ptr, body_ptr, hk_ptr, hv_ptr) -> handle
        // For each string ptr N: push ptr+4 (content), push mem[ptr] (len)
        let expand = |local: u32| {
            vec![
                Instruction::LocalGet(local),
                Instruction::I32Const(4),
                Instruction::I32Add, // content_ptr = ptr + 4
                Instruction::LocalGet(local),
                Instruction::I32Load(wasm_encoder::MemArg {
                    offset: 0,
                    align: 2,
                    memory_index: 0,
                }), // len = mem[ptr]
            ]
        };

        let mut instructions: Vec<Instruction> = Vec::new();
        for local in 0u32..5 {
            instructions.extend(expand(local));
        }
        instructions.push(Instruction::Call(raw_idx));

        let wrapper_idx = self.register_function(
            "_test_http_request_clean",
            &[
                WasmType::I32,
                WasmType::I32,
                WasmType::I32,
                WasmType::I32,
                WasmType::I32,
            ],
            Some(WasmType::I32),
            &instructions,
        )?;
        self.add_function_alias("_test_http_request_clean", wrapper_idx);
        Ok(())
    }

    /// Register string class operation functions using StringClass
    pub(crate) fn register_string_class_operations(&mut self) -> Result<(), CompilerError> {
        use crate::stdlib::string_class::StringClass;

        // NOTE: string.split import is registered separately via register_string_split_import()
        // NOTE: string trim imports are registered separately via register_string_trim_imports()
        // NOTE: string replace import is registered separately via register_string_replace_import()
        // These are called earlier in the initialization sequence to ensure correct WASM indexing
        // Do NOT register them here to avoid duplicate registration issues

        // Create a StringClass instance and register its functions
        debug!("Creating StringClass instance");
        let string_class = StringClass::new();
        debug!(
            function_count = self.function_count,
            "Calling string_class.register_functions()"
        );
        string_class.register_functions(self)?;
        debug!(
            function_count = self.function_count,
            "StringClass registration completed"
        );

        Ok(())
    }

    /// Register method-style and list-behavior operations (isEmpty, isDefined, list.size, etc.)
    /// Register the async host bridge imports behind `background` and
    /// `later` (HOST_BRIDGE.md §Async):
    ///   _async_fire_slot  (slot: i32, env: i32) -> void
    ///   _async_await_slot (slot: i32, env: i32) -> i32
    /// `slot` is the `__indirect_function_table` index of a task function
    /// `(env: i32) -> i32` the MIR builder generated for the call site
    /// (`mir_builder/async_tasks.rs`).
    pub(crate) fn register_async_operations(&mut self) -> Result<(), CompilerError> {
        use crate::types::WasmType;

        self.register_import_function(
            "env",
            "_async_fire_slot",
            &[WasmType::I32, WasmType::I32],
            None,
        )?;

        self.register_import_function(
            "env",
            "_async_await_slot",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
        )?;

        Ok(())
    }

    /// Register native WASM pairs/map operations.
    ///
    /// Must be called AFTER `register_memory_operations()` so that `__malloc` is already
    /// in the function table.
    pub(crate) fn register_pairs_operations(&mut self) -> Result<(), CompilerError> {
        // Resolve malloc index — required by pairs_new to allocate map storage.
        let malloc_idx = self
            .get_function_index("__malloc")
            .or_else(|| self.get_function_index("malloc"))
            .expect("malloc not registered before pairs operations");

        // __pairs_str_eq(ptr_a: i32, ptr_b: i32) -> i32
        // Returns 1 if the two Clean Language strings are byte-equal, 0 otherwise.
        // Needs 2 extra locals: len_a (i32), i (i32).
        let str_eq_instructions = native_stdlib::pairs_ops::gen_str_eq();
        let str_eq_idx = self.register_function_with_locals(
            "__pairs_str_eq",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &[WasmType::I32, WasmType::I32], // len_a, i
            &str_eq_instructions,
        )?;
        self.add_function_alias("pairs.str_eq", str_eq_idx);

        // __pairs_new(capacity: i32) -> i32
        // Allocates a new empty pairs map with the given initial capacity.
        // Uses 1 extra local: ptr (i32) to avoid stack juggling.
        let pairs_new_instructions = native_stdlib::pairs_ops::gen_pairs_new_impl(malloc_idx);
        let pairs_new_idx = self.register_function_with_locals(
            "__pairs_new",
            &[WasmType::I32],
            Some(WasmType::I32),
            &[WasmType::I32], // ptr scratch
            &pairs_new_instructions,
        )?;
        self.add_function_alias("pairs.new", pairs_new_idx);
        self.add_function_alias("pairs.allocate", pairs_new_idx);

        // __pairs_set(map_ptr: i32, key_ptr: i32, val_ptr: i32) -> i32
        // Inserts or updates a key/value pair and returns the map's address,
        // which moves when a full map grows.
        // Needs 5 extra locals: count, i, entry_ptr, new_cap, new_ptr.
        let pairs_set_instructions =
            native_stdlib::pairs_ops::gen_pairs_set(str_eq_idx, malloc_idx);
        let pairs_set_idx = self.register_function_with_locals(
            "__pairs_set",
            &[WasmType::I32, WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &[WasmType::I32; 5], // count, i, entry_ptr, new_cap, new_ptr
            &pairs_set_instructions,
        )?;
        self.add_function_alias("pairs.set", pairs_set_idx);

        // A pairs entry holds a 4-byte value. A `number` or `integer:64`
        // value is stored in an 8-byte cell the entry points to:
        // __pairs_cell_f64(value: f64) -> i32 / __pairs_cell_i64(value: i64)
        // -> i32 allocate the cell, __pairs_cell_load_f64(cell: i32) -> f64 /
        // __pairs_cell_load_i64(cell: i32) -> i64 read it (0 for no cell,
        // the value of a missing key).
        use wasm_encoder::{BlockType, Instruction, MemArg};
        for (ty, store, load) in [
            (WasmType::F64, "__pairs_cell_f64", "__pairs_cell_load_f64"),
            (WasmType::I64, "__pairs_cell_i64", "__pairs_cell_load_i64"),
        ] {
            let (store_op, load_op, zero) = if ty == WasmType::F64 {
                (
                    Instruction::F64Store(MemArg {
                        offset: 0,
                        align: 3,
                        memory_index: 0,
                    }),
                    Instruction::F64Load(MemArg {
                        offset: 0,
                        align: 3,
                        memory_index: 0,
                    }),
                    Instruction::F64Const(0.0),
                )
            } else {
                (
                    Instruction::I64Store(MemArg {
                        offset: 0,
                        align: 3,
                        memory_index: 0,
                    }),
                    Instruction::I64Load(MemArg {
                        offset: 0,
                        align: 3,
                        memory_index: 0,
                    }),
                    Instruction::I64Const(0),
                )
            };
            self.register_function_with_locals(
                store,
                &[ty],
                Some(WasmType::I32),
                &[WasmType::I32], // cell
                &[
                    Instruction::I32Const(8),
                    Instruction::Call(malloc_idx),
                    Instruction::LocalTee(1),
                    Instruction::LocalGet(0),
                    store_op,
                    Instruction::LocalGet(1),
                ],
            )?;
            let value_type = if ty == WasmType::F64 {
                wasm_encoder::ValType::F64
            } else {
                wasm_encoder::ValType::I64
            };
            self.register_function(
                load,
                &[WasmType::I32],
                Some(ty),
                &[
                    Instruction::LocalGet(0),
                    Instruction::If(BlockType::Result(value_type)),
                    Instruction::LocalGet(0),
                    load_op,
                    Instruction::Else,
                    zero,
                    Instruction::End,
                ],
            )?;
        }

        // __pairs_get(map_ptr: i32, key_ptr: i32) -> i32
        // Returns the value pointer for the key, or 0 if not found.
        // Needs 3 extra locals: count, i, entry_ptr.
        let pairs_get_instructions = native_stdlib::pairs_ops::gen_pairs_get(str_eq_idx);
        let pairs_get_idx = self.register_function_with_locals(
            "__pairs_get",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &[WasmType::I32, WasmType::I32, WasmType::I32], // count, i, entry_ptr
            &pairs_get_instructions,
        )?;
        self.add_function_alias("pairs.get", pairs_get_idx);

        // __pairs_has(map_ptr: i32, key_ptr: i32) -> i32
        // Returns 1 if the key exists, 0 otherwise.
        // Needs 3 extra locals: count, i, entry_ptr.
        let pairs_has_instructions = native_stdlib::pairs_ops::gen_pairs_has(str_eq_idx);
        let pairs_has_idx = self.register_function_with_locals(
            "__pairs_has",
            &[WasmType::I32, WasmType::I32],
            Some(WasmType::I32),
            &[WasmType::I32, WasmType::I32, WasmType::I32], // count, i, entry_ptr
            &pairs_has_instructions,
        )?;
        self.add_function_alias("pairs.has", pairs_has_idx);

        // __pairs_remove(map_ptr: i32, key_ptr: i32)
        // Removes the key's entry; a missing key changes nothing.
        let pairs_remove_instructions = native_stdlib::pairs_ops::gen_pairs_remove(str_eq_idx);
        let pairs_remove_idx = self.register_function_with_locals(
            "__pairs_remove",
            &[WasmType::I32, WasmType::I32],
            None,
            &[WasmType::I32, WasmType::I32, WasmType::I32], // count, i, entry_ptr
            &pairs_remove_instructions,
        )?;
        self.add_function_alias("pairs.remove", pairs_remove_idx);

        // __pairs_len(map_ptr: i32) -> i32
        // Returns the number of entries currently stored.
        let pairs_len_instructions = native_stdlib::pairs_ops::gen_pairs_len();
        let pairs_len_idx = self.register_function(
            "__pairs_len",
            &[WasmType::I32],
            Some(WasmType::I32),
            &pairs_len_instructions,
        )?;
        self.add_function_alias("pairs.length", pairs_len_idx);
        self.add_function_alias("pairs.len", pairs_len_idx);
        self.add_function_alias("pairs.size", pairs_len_idx);

        Ok(())
    }

    /// The runtime of `error(...)` and `onError` (14-error-handling.md).
    ///
    /// - `__err_enter()` / `__err_leave()` — an `onError` region starts and
    ///   ends (`ERROR_DEPTH_GLOBAL` counts the active ones).
    /// - `__err_raise(message)` — `error(message)`. Outside every region the
    ///   message is printed and execution traps (an unhandled error). Inside
    ///   one, the message is kept and the pending bit of
    ///   `ERROR_STATE_GLOBAL` is set; the caller unwinds to the region
    ///   (`MirOperation::ErrorCheck`).
    /// - `__err_fatal(message)` — a broken contract, a rule violation or
    ///   `value!` on none: the message is printed and execution traps, in
    ///   or outside an `onError` region (these are not catchable).
    /// - `__err_take() -> boolean` — whether an error reached the region
    ///   that just ended; clears the pending bit.
    /// - `__err_message() -> string` — the last raised message:
    ///   `error.message` in an `onError` handler.
    /// - `__err_raise_code(message, code)` — a runtime failure with a
    ///   registered code; `__err_code() -> string?` reads it (`error.code`,
    ///   none for `error(...)`).
    pub(crate) fn register_error_handling_operations(&mut self) -> Result<(), CompilerError> {
        use native_stdlib::{ERROR_CODE_GLOBAL, ERROR_DEPTH_GLOBAL, ERROR_STATE_GLOBAL};
        use wasm_encoder::{BlockType, Instruction, MemArg};

        // The message address is stored shifted left by one bit.
        const _: () = assert!(
            crate::MemoryTier::Plugin.max_pages() * 65536 <= 1 << 31,
            "ERROR_STATE_GLOBAL needs every address below 2^31"
        );

        for (name, delta) in [("__err_enter", 1), ("__err_leave", -1)] {
            self.register_function(
                name,
                &[],
                None,
                &[
                    Instruction::GlobalGet(ERROR_DEPTH_GLOBAL),
                    Instruction::I32Const(delta),
                    Instruction::I32Add,
                    Instruction::GlobalSet(ERROR_DEPTH_GLOBAL),
                ],
            )?;
        }

        let printl = self.get_function_index("printl").ok_or_else(|| {
            CompilerError::codegen_error(
                "error handling requires the printl import, which was not registered".to_string(),
                None,
                None,
            )
        })?;
        self.register_function(
            "__err_raise",
            &[WasmType::I32],
            None,
            &[
                // A failure raised by `error(...)` has no code (`error.code`
                // is none); `__err_raise_code` sets one after this.
                Instruction::I32Const(0),
                Instruction::GlobalSet(ERROR_CODE_GLOBAL),
                Instruction::GlobalGet(ERROR_DEPTH_GLOBAL),
                Instruction::I32Eqz,
                Instruction::If(BlockType::Empty),
                // Unhandled: record it (the host reads the exported
                // `__raised_error` to tell a raised error from a trap,
                // decision SRV-46), print the message, then trap.
                Instruction::LocalGet(0),
                Instruction::I32Const(1),
                Instruction::I32Shl,
                Instruction::I32Const(1),
                Instruction::I32Or,
                Instruction::GlobalSet(ERROR_STATE_GLOBAL),
                Instruction::LocalGet(0),
                Instruction::I32Const(4),
                Instruction::I32Add,
                Instruction::LocalGet(0),
                Instruction::I32Load(MemArg {
                    offset: 0,
                    align: 2,
                    memory_index: 0,
                }),
                Instruction::Call(printl),
                Instruction::Unreachable,
                Instruction::End,
                // state = (message << 1) | pending
                Instruction::LocalGet(0),
                Instruction::I32Const(1),
                Instruction::I32Shl,
                Instruction::I32Const(1),
                Instruction::I32Or,
                Instruction::GlobalSet(ERROR_STATE_GLOBAL),
            ],
        )?;

        // `error(message)` used as a value: raise, and hand back the message
        // (only reached when no handler is active to unwind to).
        let err_raise = self.get_function_index("__err_raise").ok_or_else(|| {
            CompilerError::codegen_error(
                "__err_raise_value requires __err_raise, which was not registered".to_string(),
                None,
                None,
            )
        })?;
        self.register_function(
            "__err_raise_value",
            &[WasmType::I32],
            Some(WasmType::I32),
            &[
                Instruction::LocalGet(0),
                Instruction::Call(err_raise),
                Instruction::LocalGet(0),
            ],
        )?;

        // `__err_raise_code(message, code)`: a runtime failure with a
        // registered code (decisions ERR-05, 1.10): `error.code` reads
        // `code`, the address of its text ("RUN006" ... "RUN010",
        // "RUN021").
        self.register_function(
            "__err_raise_code",
            &[WasmType::I32, WasmType::I32],
            None,
            &[
                Instruction::LocalGet(0),
                Instruction::Call(err_raise),
                Instruction::LocalGet(1),
                Instruction::GlobalSet(ERROR_CODE_GLOBAL),
            ],
        )?;

        // A broken contract or a `value!` on none (RUN004, RUN005): the
        // message is printed and execution stops whether or not an `onError`
        // region is active, because `onError` does not catch these.
        self.register_function(
            "__err_fatal",
            &[WasmType::I32],
            None,
            &[
                Instruction::LocalGet(0),
                Instruction::I32Const(4),
                Instruction::I32Add,
                Instruction::LocalGet(0),
                Instruction::I32Load(MemArg {
                    offset: 0,
                    align: 2,
                    memory_index: 0,
                }),
                Instruction::Call(printl),
                Instruction::Unreachable,
            ],
        )?;

        self.register_function(
            "__err_take",
            &[],
            Some(WasmType::I32),
            &[
                Instruction::GlobalGet(ERROR_STATE_GLOBAL),
                Instruction::I32Const(1),
                Instruction::I32And,
                Instruction::GlobalGet(ERROR_STATE_GLOBAL),
                Instruction::I32Const(!1),
                Instruction::I32And,
                Instruction::GlobalSet(ERROR_STATE_GLOBAL),
            ],
        )?;

        self.register_function(
            "__err_message",
            &[],
            Some(WasmType::I32),
            &[
                Instruction::GlobalGet(ERROR_STATE_GLOBAL),
                Instruction::I32Const(1),
                Instruction::I32ShrU,
            ],
        )?;

        // `error.code`: the code of the last raised failure, a `string?`
        // (0 is none).
        self.register_function(
            "__err_code",
            &[],
            Some(WasmType::I32),
            &[Instruction::GlobalGet(ERROR_CODE_GLOBAL)],
        )?;

        // `__async_later_check(env)`: reading a `later` whose task failed
        // raises the task's failure there (decision ASY-06, issue #137). The
        // task function sets the state word of its environment block to 2
        // and keeps the message at offset 4 (mir_builder/async_tasks.rs).
        let raise = self.get_function_index("__err_raise").ok_or_else(|| {
            CompilerError::codegen_error(
                "__async_later_check requires __err_raise, which was not registered".to_string(),
                None,
                None,
            )
        })?;
        let word = |offset: u64| {
            Instruction::I32Load(MemArg {
                offset,
                align: 2,
                memory_index: 0,
            })
        };
        self.register_function(
            "__async_later_check",
            &[WasmType::I32],
            None,
            &[
                Instruction::LocalGet(0),
                word(0),
                Instruction::I32Const(2),
                Instruction::I32Eq,
                Instruction::If(BlockType::Empty),
                Instruction::LocalGet(0),
                word(4),
                Instruction::Call(raise),
                Instruction::End,
            ],
        )?;
        // `register_function` appends each body's final `end`.
        Ok(())
    }

    /// `__watch_notify(handler)`: run a watch handler after a state change
    /// (decision STA-11). Outside a watch it runs the handler, then every
    /// watch queued meanwhile, in order. Inside a watch (a change made by a
    /// watch) it queues the handler, which runs after the current watch
    /// ends. More than `WATCH_RUN_LIMIT` runs after one change is a watch
    /// loop: a run-time error stops the program. An error raised by a
    /// handler clears the queue and goes on to the caller.
    ///
    /// The queue: `[head i32][tail i32][handler i32 x WATCH_QUEUE_CAPACITY]`.
    /// Handlers are `() -> ()`, called through `__indirect_function_table`.
    pub(crate) fn register_watch_queue(&mut self) -> Result<(), CompilerError> {
        use crate::codegen::native_stdlib::{
            ERROR_STATE_GLOBAL, WATCH_ACTIVE_GLOBAL, WATCH_QUEUE_GLOBAL,
        };
        use crate::types::WasmType;
        use wasm_encoder::{BlockType, Instruction as I, MemArg};
        const WATCH_QUEUE_CAPACITY: i32 = 1024;
        const WATCH_RUN_LIMIT: i32 = 10_000;

        let index_of = |this: &Self, name: &str| {
            this.get_function_index(name).ok_or_else(|| {
                CompilerError::codegen_error(
                    format!("register_watch_queue: {name} is not registered yet"),
                    None,
                    None,
                )
            })
        };
        let malloc = index_of(self, "__malloc")?;
        let fatal = index_of(self, "__err_fatal")?;
        let full = self.get_or_create_string_offset(
            "watch loop: the watches keep changing state (the watch queue is full)",
        )?;
        let looping = self.get_or_create_string_offset(
            "watch loop: the watches keep changing state (more than 10000 watch runs after one change)",
        )?;
        self.requires_function_table = true;
        let handler_type = self.add_function_type(&[], None)?;
        let word = |offset: u64| MemArg {
            offset,
            align: 2,
            memory_index: 0,
        };
        // locals: 0 handler (param), 1 queue, 2 head, 3 runs
        let slot_address = |index_local: u32| {
            vec![
                I::LocalGet(1),
                I::LocalGet(index_local),
                I::I32Const(WATCH_QUEUE_CAPACITY),
                I::I32RemU,
                I::I32Const(4),
                I::I32Mul,
                I::I32Add,
            ]
        };
        let reset = vec![
            I::GlobalGet(WATCH_QUEUE_GLOBAL),
            I::LocalTee(1),
            I::If(BlockType::Empty),
            I::LocalGet(1),
            I::I32Const(0),
            I::I32Store(word(0)),
            I::LocalGet(1),
            I::I32Const(0),
            I::I32Store(word(4)),
            I::End,
            I::I32Const(0),
            I::GlobalSet(WATCH_ACTIVE_GLOBAL),
        ];
        let mut bail_on_error = vec![
            I::GlobalGet(ERROR_STATE_GLOBAL),
            I::I32Const(1),
            I::I32And,
            I::If(BlockType::Empty),
        ];
        bail_on_error.extend(reset.clone());
        bail_on_error.extend([I::Return, I::End]);

        let mut body = vec![
            // inside a watch: queue the handler
            I::GlobalGet(WATCH_ACTIVE_GLOBAL),
            I::If(BlockType::Empty),
            I::GlobalGet(WATCH_QUEUE_GLOBAL),
            I::LocalTee(1),
            I::I32Eqz,
            I::If(BlockType::Empty),
            I::I32Const(8 + 4 * WATCH_QUEUE_CAPACITY),
            I::Call(malloc),
            I::LocalTee(1),
            I::GlobalSet(WATCH_QUEUE_GLOBAL),
            I::LocalGet(1),
            I::I32Const(0),
            I::I32Store(word(0)),
            I::LocalGet(1),
            I::I32Const(0),
            I::I32Store(word(4)),
            I::End,
            I::LocalGet(1),
            I::I32Load(word(4)),
            I::LocalGet(1),
            I::I32Load(word(0)),
            I::I32Sub,
            I::I32Const(WATCH_QUEUE_CAPACITY),
            I::I32GeU,
            I::If(BlockType::Empty),
            I::I32Const(0),
            I::GlobalSet(WATCH_ACTIVE_GLOBAL),
            I::I32Const(full as i32),
            I::Call(fatal),
            I::End,
            I::LocalGet(1),
            I::I32Load(word(4)),
            I::LocalSet(2),
        ];
        body.extend(slot_address(2));
        body.extend([
            I::LocalGet(0),
            I::I32Store(word(8)),
            I::LocalGet(1),
            I::LocalGet(2),
            I::I32Const(1),
            I::I32Add,
            I::I32Store(word(4)),
            I::Return,
            I::End,
            // outside a watch: run it, then the queue
            I::I32Const(1),
            I::GlobalSet(WATCH_ACTIVE_GLOBAL),
            I::LocalGet(0),
            I::CallIndirect {
                ty: handler_type,
                table: 0,
            },
        ]);
        body.extend(bail_on_error.clone());
        body.extend([
            I::I32Const(1),
            I::LocalSet(3),
            I::Block(BlockType::Empty),
            I::Loop(BlockType::Empty),
            I::GlobalGet(WATCH_QUEUE_GLOBAL),
            I::LocalTee(1),
            I::I32Eqz,
            I::BrIf(1),
            I::LocalGet(1),
            I::I32Load(word(0)),
            I::LocalTee(2),
            I::LocalGet(1),
            I::I32Load(word(4)),
            I::I32GeU,
            I::BrIf(1),
            I::LocalGet(1),
            I::LocalGet(2),
            I::I32Const(1),
            I::I32Add,
            I::I32Store(word(0)),
            I::LocalGet(3),
            I::I32Const(1),
            I::I32Add,
            I::LocalTee(3),
            I::I32Const(WATCH_RUN_LIMIT),
            I::I32GtU,
            I::If(BlockType::Empty),
        ]);
        body.extend(reset.clone());
        body.extend([I::I32Const(looping as i32), I::Call(fatal), I::End]);
        body.extend(slot_address(2));
        body.extend([
            I::I32Load(word(8)),
            I::CallIndirect {
                ty: handler_type,
                table: 0,
            },
        ]);
        body.extend(bail_on_error);
        body.extend([I::Br(0), I::End, I::End]);
        body.extend(reset);
        self.register_function_with_locals(
            "__watch_notify",
            &[WasmType::I32],
            None,
            &[WasmType::I32, WasmType::I32, WasmType::I32],
            &body,
        )?;
        Ok(())
    }

    pub(crate) fn register_conditional_operations(&mut self) -> Result<(), CompilerError> {
        use crate::stdlib::list_behavior::ListBehaviorManager;
        use crate::stdlib::method_style::MethodStyleManager;

        MethodStyleManager::new().register_functions(self)?;
        ListBehaviorManager::new().register_functions(self)?;

        Ok(())
    }
}
