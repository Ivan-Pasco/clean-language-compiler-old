//! The text position cache (decision 2.13).
//!
//! Text counts characters (Unicode code points) but is stored as UTF-8, so
//! turning a character position into a byte offset means walking the text.
//! A scan such as
//!
//! ```text
//! while i < text.length()
//!     c = text.charAt(i)
//! ```
//!
//! would walk the text once per position and run in quadratic time. The
//! module therefore keeps a small cache, per text, of what it learned:
//!
//! - the byte length the entry was made for,
//! - the number of characters (equal to the byte length when the text is
//!   plain ASCII, so an ASCII text maps positions to bytes in O(1)),
//! - one checkpoint: a character position and the byte offset where that
//!   character starts. The next lookup walks from the checkpoint, so a
//!   left-to-right (or right-to-left) scan of a non-ASCII text stays linear.
//!
//! Only texts of at least [`TEXT_CACHE_MIN_BYTES`] bytes use the cache;
//! shorter ones are walked directly (a constant cost).
//!
//! ## Where it lives
//!
//! [`TEXT_CACHE_ENTRY_COUNT`] entries of [`TEXT_CACHE_ENTRY_SIZE`] bytes at
//! the fixed address [`TEXT_CACHE_ENTRIES`], below the string literals (the
//! unused low memory of MEMORY_MODEL.md; zero at instantiation, which reads
//! as "no entries"), plus a use counter at [`TEXT_CACHE_CLOCK`]. A full
//! cache replaces its least recently used entry. Each entry:
//!
//! | offset | field |
//! |---|---|
//! | 0 | address of the text (0 = free entry) |
//! | 4 | byte length when the entry was made |
//! | 8 | number of characters |
//! | 12 | checkpoint: character position |
//! | 16 | checkpoint: byte offset where that character starts |
//! | 20 | last use (counter value) |
//!
//! ## Staying correct
//!
//! An entry is keyed by the text's address and byte length. Text is never
//! changed in place while it is alive, so an entry can only go stale when the
//! memory under it is reused for a new text. Memory is reused only after the
//! allocation pointer that handed it out moves back, and every place that
//! moves a pointer back, or writes a text into memory that held another,
//! forgets the entries in the reused range (`__text_forget(lo, hi)`):
//!
//! - `scope_pop` and `__scope_pop_keeping` (main heap, also called by hosts),
//! - `__transient_scope_exit` (the transient pool),
//! - `__carryover_copy` (the fixed carryover slots),
//! - the host imports that rewind the heap (`_arena_scope_pop`,
//!   `mem_scope_pop`, `_state_reset_all`): the module calls them through a
//!   wrapper that forgets everything at or above `__heap_ptr` afterwards.
//!
//! Hosts write texts only at the heap top (through `malloc` or by moving
//! `__heap_ptr` up), which is never under a live entry.

use wasm_encoder::{BlockType, Instruction as I, MemArg};

/// Address of the use counter.
pub const TEXT_CACHE_CLOCK: i32 = 2048;
/// Address of the first entry.
pub const TEXT_CACHE_ENTRIES: i32 = 2056;
/// Bytes per entry.
pub const TEXT_CACHE_ENTRY_SIZE: i32 = 24;
/// Number of entries.
pub const TEXT_CACHE_ENTRY_COUNT: i32 = 8;
/// End of the cache (exclusive).
pub const TEXT_CACHE_END: i32 = TEXT_CACHE_ENTRIES + TEXT_CACHE_ENTRY_SIZE * TEXT_CACHE_ENTRY_COUNT;
/// Texts shorter than this (in bytes) are not cached.
pub const TEXT_CACHE_MIN_BYTES: i32 = 64;

/// Field offsets inside an entry.
pub const ENTRY_PTR: u64 = 0;
pub const ENTRY_LEN: u64 = 4;
pub const ENTRY_COUNT: u64 = 8;
pub const ENTRY_CP: u64 = 12;
pub const ENTRY_OFF: u64 = 16;
pub const ENTRY_STAMP: u64 = 20;

/// The name of the forget function.
pub const TEXT_FORGET: &str = "__text_forget";

/// A word access at `offset` from the address on the stack.
pub fn field(offset: u64) -> MemArg {
    MemArg {
        offset,
        align: 2,
        memory_index: 0,
    }
}

/// `__text_forget(lo, hi)`: drop every entry whose text overlaps the byte
/// range `[lo, hi)` (unsigned). Locals 2 = entry address, 3 = text address.
pub fn gen_text_forget() -> Vec<I<'static>> {
    vec![
        I::I32Const(TEXT_CACHE_ENTRIES),
        I::LocalSet(2),
        I::Block(BlockType::Empty),
        I::Loop(BlockType::Empty),
        I::LocalGet(2),
        I::I32Const(TEXT_CACHE_END),
        I::I32GeU,
        I::BrIf(1),
        // p = entry.ptr; if p != 0 && p < hi && p + 4 + len > lo: entry.ptr = 0
        I::LocalGet(2),
        I::I32Load(field(ENTRY_PTR)),
        I::LocalTee(3),
        I::If(BlockType::Empty),
        I::LocalGet(3),
        I::LocalGet(1),
        I::I32LtU,
        I::LocalGet(3),
        I::I32Const(4),
        I::I32Add,
        I::LocalGet(2),
        I::I32Load(field(ENTRY_LEN)),
        I::I32Add,
        I::LocalGet(0),
        I::I32GtU,
        I::I32And,
        I::If(BlockType::Empty),
        I::LocalGet(2),
        I::I32Const(0),
        I::I32Store(field(ENTRY_PTR)),
        // a free slot is the first to be reused
        I::LocalGet(2),
        I::I32Const(0),
        I::I32Store(field(ENTRY_STAMP)),
        I::End,
        I::End,
        I::LocalGet(2),
        I::I32Const(TEXT_CACHE_ENTRY_SIZE),
        I::I32Add,
        I::LocalSet(2),
        I::Br(0),
        I::End,
        I::End,
    ]
}

/// Instructions that forget every entry at or above the current heap
/// pointer: what a host rewind of `__heap_ptr` freed.
pub fn forget_above_heap(forget: u32) -> Vec<I<'static>> {
    vec![
        I::GlobalGet(super::HEAP_PTR_GLOBAL),
        I::I32Const(-1),
        I::Call(forget),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_sits_in_unused_low_memory() {
        assert!(TEXT_CACHE_CLOCK >= crate::codegen::DATA_SECTION_START as i32);
        assert!(TEXT_CACHE_END <= crate::codegen::STRING_POOL_START as i32);
        assert_eq!(TEXT_CACHE_ENTRIES % 8, 0);
    }

    #[test]
    fn forget_compares_unsigned_ranges() {
        let ins = gen_text_forget();
        assert!(ins.iter().any(|i| matches!(i, I::I32LtU)));
        assert!(ins.iter().any(|i| matches!(i, I::I32GtU)));
    }
}
