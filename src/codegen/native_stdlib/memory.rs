//! Native WASM memory allocation functions
//!
//! Provides a simple bump allocator and memory copy operations
//! that run entirely in WASM without host imports.

use wasm_encoder::{BlockType, Instruction, MemArg};

use super::{ALIGNMENT, HEAP_PTR_GLOBAL};

/// Generate instructions for native malloc (bump allocator)
///
/// Parameters:
///   - local 0: size (i32) - requested allocation size
///
/// Returns:
///   - i32: pointer to the allocated block
///
/// An allocation that cannot be made stops the program: a negative size, a
/// block that would pass the end of the 32-bit address space, or a
/// `memory.grow` the host refuses runs `out_of_memory` (instructions that
/// print "out of memory" and trap, compiler-old #144). Returning 0 instead
/// let callers write through address 0 and hand back stale values, and
/// made a host's decoder report "invalid JSON" instead of the real failure.
///
/// Algorithm:
///   1. Read the heap pointer from global 0, aligned up to 8 bytes
///   2. Stop on a negative size
///   3. Align the size to 8 bytes; new_ptr = ptr + aligned size
///   4. Stop on a new_ptr that wrapped around the address space
///   5. Grow memory by exactly the pages new_ptr needs beyond memory.size;
///      stop when the host refuses
///   6. Store the new heap pointer and return the block
pub fn gen_malloc(out_of_memory: &[Instruction<'static>]) -> Vec<Instruction<'static>> {
    let stop_if = |condition: Vec<Instruction<'static>>| {
        let mut instructions = condition;
        instructions.push(Instruction::If(BlockType::Empty));
        instructions.extend_from_slice(out_of_memory);
        instructions.push(Instruction::End);
        instructions
    };
    let mut instructions = vec![
        // local 0: size (parameter)
        // local 1: ptr (the block)
        // local 2: aligned size
        // local 3: new_ptr (heap pointer after the block)
        // local 4: pages the heap needs

        // Read current heap pointer, aligned up to ALIGNMENT -> local 1.
        // MEMORY_MODEL.md requires 8-byte aligned heap allocations; other
        // code paths can leave __heap_ptr unaligned, so align the start
        // here rather than trusting the global.
        Instruction::GlobalGet(HEAP_PTR_GLOBAL),
        Instruction::I32Const((ALIGNMENT - 1) as i32),
        Instruction::I32Add,
        Instruction::I32Const(!(ALIGNMENT - 1) as i32),
        Instruction::I32And,
        Instruction::LocalSet(1),
    ];
    // A negative size is not an allocation.
    instructions.extend(stop_if(vec![
        Instruction::LocalGet(0),
        Instruction::I32Const(0),
        Instruction::I32LtS,
    ]));
    instructions.extend([
        // Aligned size: (size + 7) & ~7 -> local 2 (cannot overflow: size <= i32::MAX)
        Instruction::LocalGet(0),
        Instruction::I32Const((ALIGNMENT - 1) as i32),
        Instruction::I32Add,
        Instruction::I32Const(!(ALIGNMENT - 1) as i32),
        Instruction::I32And,
        Instruction::LocalSet(2),
        // new_ptr = ptr + aligned size -> local 3
        Instruction::LocalGet(1),
        Instruction::LocalGet(2),
        Instruction::I32Add,
        Instruction::LocalSet(3),
    ]);
    // The block would end past 4 GiB (the addition wrapped).
    instructions.extend(stop_if(vec![
        Instruction::LocalGet(3),
        Instruction::LocalGet(1),
        Instruction::I32LtU,
    ]));
    instructions.extend([
        // Pages needed to address [0, new_ptr): ceil(new_ptr / 65536),
        // computed as ((new_ptr - 1) >> 16) + 1 so it cannot overflow
        // (new_ptr >= ptr, which is at least the heap start, never 0).
        // Counting in pages also avoids `memory.size << 16`, which
        // overflows at 4 GiB.
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Sub,
        Instruction::I32Const(16),
        Instruction::I32ShrU,
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalTee(4),
        Instruction::MemorySize(0),
        Instruction::I32GtU,
        Instruction::If(BlockType::Empty),
        // Grow by the missing pages; memory.grow returns the old size or -1.
        Instruction::LocalGet(4),
        Instruction::MemorySize(0),
        Instruction::I32Sub,
        Instruction::MemoryGrow(0),
        // memory.grow returned -1: the host refused to grow (declared max or
        // host-side cap reached). Stop the program; heap_ptr is unchanged.
        Instruction::I32Const(-1),
        Instruction::I32Eq,
        Instruction::If(BlockType::Empty),
    ]);
    instructions.extend_from_slice(out_of_memory);
    instructions.extend([
        Instruction::End, // end of grow-failed check
        Instruction::End, // end of needs-grow check
        // Store new heap pointer
        Instruction::LocalGet(3),
        Instruction::GlobalSet(HEAP_PTR_GLOBAL),
        // Return original pointer
        Instruction::LocalGet(1),
    ]);
    instructions
}

/// Generate instructions for native free
///
/// The bump allocator cannot reclaim individual blocks — by design.
/// `free` is provided as a no-op so that host bridges which guard reclaim
/// with `if (state.exports.free)` (e.g. cln-node-server's `memory-runtime.js`)
/// proceed instead of silently skipping reclamation. Per-request reclaim is
/// achieved via the `scope_push` / `scope_pop` pair below.
///
/// Parameters:
///   - local 0: ptr (i32) — ignored
///
/// Returns: void
pub fn gen_free() -> Vec<Instruction<'static>> {
    // No-op. The ptr argument is consumed by WASM as a function parameter,
    // not from the operand stack, so no Drop is required.
    vec![]
}

/// Generate instructions for native scope_push
///
/// Returns the current `__heap_ptr` value so the host can use it as a
/// save-point. Hosts wrap each unit of work (e.g. an HTTP request) with
/// `let mark = scope_push();` … work … `scope_pop(mark);` to reclaim every
/// allocation made during that unit of work in O(1).
///
/// Parameters: none
/// Returns: i32 — current heap pointer (the save-point)
pub fn gen_scope_push() -> Vec<Instruction<'static>> {
    vec![Instruction::GlobalGet(HEAP_PTR_GLOBAL)]
}

/// Generate instructions for native scope_pop
///
/// Resets `__heap_ptr` to the supplied save-point. Every allocation made
/// after the matching `scope_push` becomes reclaimable (and will be
/// overwritten by subsequent allocations). The caller is responsible for
/// not holding references to memory allocated within the popped scope.
///
/// Parameters:
///   - local 0: saved_ptr (i32) — value previously returned by `scope_push`
///
/// Returns: void
pub fn gen_scope_pop() -> Vec<Instruction<'static>> {
    vec![
        Instruction::LocalGet(0),
        Instruction::GlobalSet(HEAP_PTR_GLOBAL),
    ]
}

/// Generate instructions for native `scope_pop_keeping`.
///
/// The `scope_push` / `scope_pop` pair reclaims every main-heap allocation
/// made after the push. That's too aggressive when the caller wants to
/// keep ONE Clean string alive across the pop — typically the final
/// result of a computation whose intermediates should be reclaimed. This
/// variant copies the string (length prefix + bytes) to just below the
/// saved mark, then resets the heap pointer to just past the copy.
///
/// Motivating use: the outer-loop accumulator rewrite in
/// `hir_builder::rewrite_string_accumulator_loops`. The rewrite wraps the
/// loop with `scope_push` / `scope_pop_keeping(mark, acc)` so per-
/// iteration allocations (builder doubling stages, `render()`'s
/// `finalize_to_main` strands) get reclaimed while the accumulator's
/// final content survives. Without this variant, the loop's peak main-
/// heap footprint would be `sum(builder growth) + sum(finalize_to_main)`
/// which exceeds the 32MB standard-tier cap on realistic SSR payloads
/// (SSR-LOOP-CLASS-METHOD-HTMLBLOCK-TRAP, fingerprint 5f77eb36).
///
/// The keeper is a Clean string: length at offset 0, bytes at offset 4.
/// We read the length, copy `4 + length` bytes from `keeper_ptr` down to
/// `saved_ptr`, reset the heap pointer to `saved_ptr + 4 + length`, and
/// return `saved_ptr` as the new keeper pointer. Callers MUST rebind
/// their string variable to the returned value — the original pointer
/// becomes stale.
///
/// A keeper below `saved_ptr` (allocated before the scope, or a data
/// segment string) is outside the popped region: the heap pointer is reset
/// to `saved_ptr` and `keeper_ptr` is returned unchanged, with no copy.
///
/// Byte-order safety: we copy in ascending order (i = 0..len). This is
/// safe because the copy only runs when `dst = saved_ptr < src = keeper_ptr`.
///
/// Parameters:
///   - local 0: saved_ptr  (i32) — mark previously returned by `scope_push`
///   - local 1: keeper_ptr (i32) — a Clean string (length at offset 0)
///
/// Returns: i32 — new pointer to the preserved string (at `saved_ptr`).
///
/// Locals:
///   - local 2: total_len   (4 + string length in bytes)
///   - local 3: i           (copy loop counter)
pub fn gen_scope_pop_keeping() -> Vec<Instruction<'static>> {
    vec![
        // Null-keeper guard: if keeper_ptr is 0, just pop the scope and
        // return 0 unchanged. Prevents a garbage-length read from linear
        // memory offset 0 corrupting the copy loop.
        Instruction::LocalGet(1),
        Instruction::I32Eqz,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(0),
        Instruction::GlobalSet(HEAP_PTR_GLOBAL),
        Instruction::I32Const(0),
        Instruction::Return,
        Instruction::End,
        // Keeper below the mark: it was allocated before the scope (a
        // callee returned an existing string, e.g. its argument or a raw
        // `{!html}` pass-through) or it lives in the data segment. Resetting
        // the heap to the mark does not touch it, so it stays where it is.
        // Copying it to the mark would be useless and writes past the end
        // of linear memory when mark + length exceeds the last page.
        Instruction::LocalGet(1),
        Instruction::LocalGet(0),
        Instruction::I32LtU,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(0),
        Instruction::GlobalSet(HEAP_PTR_GLOBAL),
        Instruction::LocalGet(1),
        Instruction::Return,
        Instruction::End,
        // total_len = 4 + load(keeper_ptr + 0) -> local 2
        Instruction::LocalGet(1),
        Instruction::I32Load(MemArg {
            offset: 0,
            align: 2,
            memory_index: 0,
        }),
        Instruction::I32Const(4),
        Instruction::I32Add,
        Instruction::LocalSet(2),
        // If saved_ptr == keeper_ptr, keeper already sits at the mark —
        // just reset heap_ptr past its tail and return the same pointer.
        Instruction::LocalGet(0),
        Instruction::LocalGet(1),
        Instruction::I32Eq,
        Instruction::If(BlockType::Empty),
        Instruction::LocalGet(0),
        Instruction::LocalGet(2),
        Instruction::I32Add,
        Instruction::GlobalSet(HEAP_PTR_GLOBAL),
        Instruction::LocalGet(0),
        Instruction::Return,
        Instruction::End,
        // Copy total_len bytes ascending: dst[i] = src[i] for i in 0..total_len.
        Instruction::I32Const(0),
        Instruction::LocalSet(3),
        Instruction::Block(BlockType::Empty),
        Instruction::Loop(BlockType::Empty),
        Instruction::LocalGet(3),
        Instruction::LocalGet(2),
        Instruction::I32GeU,
        Instruction::BrIf(1),
        Instruction::LocalGet(0),
        Instruction::LocalGet(3),
        Instruction::I32Add,
        Instruction::LocalGet(1),
        Instruction::LocalGet(3),
        Instruction::I32Add,
        Instruction::I32Load8U(MemArg {
            offset: 0,
            align: 0,
            memory_index: 0,
        }),
        Instruction::I32Store8(MemArg {
            offset: 0,
            align: 0,
            memory_index: 0,
        }),
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        Instruction::Br(0),
        Instruction::End,
        Instruction::End,
        // Reset heap pointer to just past the copied string.
        Instruction::LocalGet(0),
        Instruction::LocalGet(2),
        Instruction::I32Add,
        Instruction::GlobalSet(HEAP_PTR_GLOBAL),
        // Return the new pointer to the keeper.
        Instruction::LocalGet(0),
    ]
}

/// Generate instructions for native memcpy
///
/// Parameters:
///   - local 0: dest (i32) - destination pointer
///   - local 1: src (i32) - source pointer
///   - local 2: len (i32) - number of bytes to copy
///
/// Returns: void
///
/// Algorithm:
///   Loop from i=0 to len, copying one byte at a time
pub fn gen_memcpy() -> Vec<Instruction<'static>> {
    vec![
        // local 0: dest
        // local 1: src
        // local 2: len
        // local 3: i (loop counter)

        // Initialize i = 0
        Instruction::I32Const(0),
        Instruction::LocalSet(3),
        // Block for loop exit
        Instruction::Block(BlockType::Empty),
        // Loop body
        Instruction::Loop(BlockType::Empty),
        // Check if i >= len
        Instruction::LocalGet(3), // i
        Instruction::LocalGet(2), // len
        Instruction::I32GeU,
        Instruction::BrIf(1), // Exit block if i >= len
        // Copy one byte: dest[i] = src[i]
        // Calculate dest + i
        Instruction::LocalGet(0), // dest
        Instruction::LocalGet(3), // i
        Instruction::I32Add,
        // Load byte from src + i
        Instruction::LocalGet(1), // src
        Instruction::LocalGet(3), // i
        Instruction::I32Add,
        Instruction::I32Load8U(MemArg {
            offset: 0,
            align: 0,
            memory_index: 0,
        }),
        // Store byte to dest + i
        Instruction::I32Store8(MemArg {
            offset: 0,
            align: 0,
            memory_index: 0,
        }),
        // i++
        Instruction::LocalGet(3),
        Instruction::I32Const(1),
        Instruction::I32Add,
        Instruction::LocalSet(3),
        // Continue loop
        Instruction::Br(0),
        Instruction::End, // End loop
        Instruction::End, // End block
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The failure branch the tests pass in: easy to find in the output.
    fn stop() -> Vec<Instruction<'static>> {
        vec![Instruction::Nop, Instruction::Unreachable]
    }

    #[test]
    fn test_malloc_instructions_generated() {
        let instructions = gen_malloc(&stop());
        assert!(!instructions.is_empty());
        // Should start with GlobalGet to read heap pointer
        assert!(matches!(instructions[0], Instruction::GlobalGet(0)));
    }

    /// Regression guard for MALLOC-IGNORES-MEMORY-GROW-FAILURE and
    /// compiler-old #144. After `memory.grow`, the allocator MUST check the
    /// return value for -1 and stop the program before advancing the heap
    /// pointer. A bare `Drop` corrupts the heap pointer when the host caps
    /// memory; returning 0 let callers write through address 0.
    // Updated: compiler-old #144 — a failed grow stops the program instead
    // of returning null (0); the check for -1 is still required.
    #[test]
    fn test_malloc_handles_memory_grow_failure() {
        let instructions = gen_malloc(&stop());
        let grow_idx = instructions
            .iter()
            .position(|i| matches!(i, Instruction::MemoryGrow(0)))
            .expect("malloc must call memory.grow");

        let after_grow = &instructions[grow_idx + 1..];
        assert!(
            !matches!(after_grow.first(), Some(Instruction::Drop)),
            "memory.grow result must not be silently dropped (MALLOC-IGNORES-MEMORY-GROW-FAILURE)"
        );

        // memory.grow's result is compared with -1 and the failure branch
        // runs the stop instructions.
        let has_failure_check = after_grow.windows(5).any(|w| {
            matches!(w[0], Instruction::I32Const(-1))
                && matches!(w[1], Instruction::I32Eq)
                && matches!(w[2], Instruction::If(_))
                && matches!(w[3], Instruction::Nop)
                && matches!(w[4], Instruction::Unreachable)
        });
        assert!(
            has_failure_check,
            "malloc must check memory.grow result for -1 and stop the program on failure"
        );

        // The heap pointer is stored only after the failure branch.
        let stop_idx = after_grow
            .iter()
            .position(|i| matches!(i, Instruction::Unreachable))
            .unwrap();
        let store_idx = after_grow
            .iter()
            .position(|i| matches!(i, Instruction::GlobalSet(_)))
            .expect("malloc stores the new heap pointer");
        assert!(
            stop_idx < store_idx,
            "heap_ptr must not advance before the failure check"
        );
    }

    /// No failure path of malloc returns a value: a negative size, an
    /// address-space overflow and a refused grow all stop (#144).
    #[test]
    fn test_malloc_never_returns_null() {
        let instructions = gen_malloc(&stop());
        let returns_null = instructions.windows(2).any(|w| {
            matches!(w[0], Instruction::I32Const(0)) && matches!(w[1], Instruction::Return)
        });
        assert!(!returns_null, "malloc must not return 0 on failure");
        let stops = instructions
            .iter()
            .filter(|i| matches!(i, Instruction::Unreachable))
            .count();
        assert_eq!(
            stops, 3,
            "negative size, overflow and refused grow each stop"
        );
    }

    /// Regression guard for COMPILER-NO-FREE-EXPORT-LEAKS-WASM-MEMORY.
    /// The compiler must emit a `free` export so host bridges that guard
    /// reclamation with `if (state.exports.free)` proceed instead of silently
    /// skipping reclaim.
    #[test]
    fn test_free_is_a_noop_body() {
        // `free` is intentionally a no-op: a bump allocator cannot reclaim
        // individual blocks. The body must be empty so that wasm-encoder
        // produces a trivial function with no operand-stack effect.
        let instructions = gen_free();
        assert!(
            instructions.is_empty(),
            "gen_free must produce zero instructions — bump allocator cannot \
             reclaim per-block; per-request reclaim is via scope_push/scope_pop"
        );
    }

    /// Regression guard for the scope-based reclaim contract.
    /// `scope_push` must read `__heap_ptr` exactly once and leave that value
    /// as the only operand on the stack at return.
    #[test]
    fn test_scope_push_returns_heap_ptr() {
        let instructions = gen_scope_push();
        assert_eq!(
            instructions.len(),
            1,
            "scope_push must be a single GlobalGet — any additional ops would \
             change the save-point semantics callers depend on"
        );
        assert!(
            matches!(instructions[0], Instruction::GlobalGet(HEAP_PTR_GLOBAL)),
            "scope_push must read HEAP_PTR_GLOBAL — reading any other global \
             would return the wrong save-point"
        );
    }

    /// Regression guard for `scope_pop`: it must write its argument back to
    /// `__heap_ptr` so allocations made after the matching `scope_push` are
    /// reclaimed.
    #[test]
    fn test_scope_pop_restores_heap_ptr() {
        let instructions = gen_scope_pop();
        // Must consume local 0 and write it to HEAP_PTR_GLOBAL.
        assert!(
            instructions
                .iter()
                .any(|i| matches!(i, Instruction::LocalGet(0))),
            "scope_pop must read its saved-ptr argument (local 0)"
        );
        assert!(
            instructions
                .iter()
                .any(|i| matches!(i, Instruction::GlobalSet(HEAP_PTR_GLOBAL))),
            "scope_pop must write HEAP_PTR_GLOBAL — without this the bump \
             pointer never moves back and memory is never reclaimed"
        );
    }

    #[test]
    fn test_memcpy_instructions_generated() {
        let instructions = gen_memcpy();
        assert!(!instructions.is_empty());
        // Should include loop instructions
        let has_loop = instructions
            .iter()
            .any(|i| matches!(i, Instruction::Loop(_)));
        assert!(has_loop);
    }
}
