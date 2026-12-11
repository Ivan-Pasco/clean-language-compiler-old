//! JSON Module for Clean Language
//!
//! JSON parsing, serialization and path extraction are Layer 2: they are the
//! host bridges `_json_decode_v2`, `_json_encode_v2`, `_json_encode_pretty_v2`
//! and `_json_get` (foundation/spec/stdlib-reference.md §8). The compiler
//! does not embed a JSON parser. What stays here is pure in-memory work on
//! boxed-Any values (foundation/spec/platform/BOXED_ANY_ABI.md):
//!
//! - `__json_get_field` / `__json_get_index` — member and element access for
//!   `data.key`, `data["key"]` and `data[0]` on a boxed object or array;
//! - `__json_from_cln_list` / `__json_from_cln_list_i64` /
//!   `__json_from_cln_pairs` — build the boxed-Any tree of a typed Clean
//!   list or pairs map when it is boxed to `any`;
//! - `__json_from_cln_list_boxed` — the same for a list whose elements are
//!   already boxed (`list<any>`, mapped lists of class instances);
//! - `__json_to_cln_list` / `__any_convert` — the reverse: a boxed JSON
//!   array or object as a `list<any>`, or as a typed list or pairs map
//!   converted element by element, where an `any` becomes one;
//! - `__json_try_decode_v2` / `__json_decode_v2_or_raise` — the sentinel
//!   checks after a `_json_decode_v2` call (D5);
//! - `__json_wire_in` / `__json_wire_out` and the adapters in front of the
//!   JSON imports — the hosts' JSON-tree fragments on one side, the module's
//!   `list<any>` / `pairs<string, any>` payloads on the other
//!   (BOXED_ANY_ABI §3.5, TYP-14).
//!
//! BOOK: json-module

use crate::codegen::CodeGenerator;
use crate::error::CompilerError;
use crate::stdlib::register_stdlib_function_with_locals;
use crate::types::WasmType;
use wasm_encoder::{Instruction, MemArg};

/// Boxed-Any type tags — 12-byte representation `[i32 tag][payload: 8 bytes]`
/// (BOXED_ANY_ABI.md §1-§2):
///
///   0 = null    → [0][0][0]
///   1 = integer → [1][i64 value]          (little-endian across offsets 4 and 8)
///   2 = boolean → [2][i32 0/1][0]
///   3 = number  → [3][f64 value]          (offsets 4..12)
///   4 = string  → [4][str_ptr][0]         (ptr to [i32 len][bytes…])
///   5 = array   → [5][list_ptr][0]        (a `list<any>`; a JSON-tree array on the wire)
///   6 = object  → [6][pairs_ptr][0]       (a `pairs<string, any>` or a class instance;
///                                          a JSON-tree object on the wire)
pub const JSON_TAG_NULL: i32 = 0;
pub const JSON_TAG_INTEGER: i32 = 1;
pub const JSON_TAG_BOOLEAN: i32 = 2;
pub const JSON_TAG_NUMBER: i32 = 3;
pub const JSON_TAG_STRING: i32 = 4;
pub const JSON_TAG_ARRAY: i32 = 5;
pub const JSON_TAG_OBJECT: i32 = 6;

/// The helper converting a boxed JSON array to a `list<any>`.
pub const JSON_TO_CLN_LIST: &str = "__json_to_cln_list";
/// The error `__json_to_cln_list` raises for a value that is not an array.
const NOT_A_LIST_MESSAGE: &str = "value is not a list";
/// The module side of the JSON wire format (`register_wire_adapters`).
pub const JSON_WIRE_IN: &str = "__json_wire_in";
pub const JSON_WIRE_OUT: &str = "__json_wire_out";
/// The helper giving the `list<any>` an `iterate` over an `any` walks.
pub const ANY_ITERABLE: &str = "__any_iterable";
/// The helper computing `.length()` of an `any`.
pub const ANY_LENGTH: &str = "__any_length";
/// The error `__any_length` raises for a value that has no length.
const NO_LENGTH_MESSAGE: &str = "value has no length";
/// The code of a failed conversion out of `any` (`asInteger()` and its
/// siblings, `ClassName.fromData`, a typed list or pairs taken from `any`):
/// `error.code` (decision 1.10, error-codes.md RUN021).
pub const ANY_CONVERSION_CODE: &str = "RUN021";
/// The failures of `json.textToData` (decisions STD-42, STD-43, 1.10): the
/// code `_json_decode_v2` returns negated (`-6` ... `-10`; `0`, from a host
/// that gives no code, is RUN006), its `error.code` and its message.
pub const JSON_PARSE_FAILURES: [(i32, &str, &str); 5] = [
    (6, "RUN006", "JSON parse error: malformed JSON"),
    (7, "RUN007", "JSON parse error: invalid number"),
    (8, "RUN008", "JSON parse error: invalid string"),
    (9, "RUN009", "JSON parse error: invalid structure"),
    (
        10,
        "RUN010",
        "JSON parse error: nesting deeper than 1000 levels",
    ),
];
/// The check after `_json_encode_v2` / `_json_encode_pretty_v2`: the host
/// returns 0 when the value holds `bytes`, which have no JSON form
/// (BOXED_ANY_ABI §2 tag 7); the check raises [`JSON_ENCODE_BYTES_MESSAGE`].
pub const JSON_ENCODE_OR_RAISE: &str = "__json_encode_v2_or_raise";
pub const JSON_ENCODE_BYTES_MESSAGE: &str =
    "the value holds bytes, which have no JSON or text form: convert them with toText() or toList()";

/// The helper giving the kind of value an `any` holds:
/// `__any_kind(any_ptr) -> kind`, one of the `ANY_KIND_*` codes, or
/// `ANY_KIND_INSTANCE | class_id` for a class instance.
pub const ANY_KIND: &str = "__any_kind";
/// The helper testing whether a conversion out of `any` succeeds:
/// `__any_is(any_ptr, kind) -> boolean` (type-system.md "Converting"): an
/// integer is an integer in range or a whole number in range, a number is a
/// number or an integer, every other kind is that kind.
pub const ANY_IS: &str = "__any_is";
/// The helper raising the failure of a conversion out of `any` (RUN021):
/// `__any_expect(ok, path, expected, got) -> ok` raises "expected
/// <expected>, got <got>" when `ok` is 0, prefixed with "<path>: " when the
/// path is not empty (`ClassName.fromData` names the failing field).
pub const ANY_EXPECT: &str = "__any_expect";
/// `__any_missing_at(ok, path) -> ok` raises "<path>: missing" when `ok` is
/// 0: a field `ClassName.fromData` needs is absent or none (RUN021).
pub const ANY_MISSING_AT: &str = "__any_missing_at";
/// `__path_field(path, name) -> string`: `path.name`, or `name` for an empty
/// path — the field path of a `fromData` failure.
pub const PATH_FIELD: &str = "__path_field";
/// `__path_index(path, index) -> string`: `path[index]`.
pub const PATH_INDEX: &str = "__path_index";
/// `__any_kind` codes: none (a null pointer or a null box), the core types,
/// a JSON object (`pairs`), and the flag of a class instance (its low 16
/// bits are the class id).
pub const ANY_KIND_NONE: i32 = 0;
pub const ANY_KIND_INTEGER: i32 = 1;
pub const ANY_KIND_BOOLEAN: i32 = 2;
pub const ANY_KIND_NUMBER: i32 = 3;
pub const ANY_KIND_STRING: i32 = 4;
pub const ANY_KIND_LIST: i32 = 5;
pub const ANY_KIND_PAIRS: i32 = 6;
/// A `bytes` value: the box tag 7 (decision TYP-02).
pub const ANY_KIND_BYTES: i32 = 7;
pub const ANY_KIND_INSTANCE: i32 = 0x10000;

/// The helper comparing two boxed values by content:
/// `__any_deep_equal(a, b) -> boolean` — what `==` on lists and pairs
/// compares (decision 3.2): lists item by item, pairs key by key (in any
/// order), recursively; numbers exactly (an integer equals the number of the
/// same value); strings by their bytes; class instances by identity.
pub const ANY_DEEP_EQUAL: &str = "__any_deep_equal";

/// The helper converting a boxed `any` to a typed list or pairs map:
/// `__any_convert(any_ptr, descriptor, position) -> value`. The descriptor
/// is a string constant naming the target type, one code per level
/// (`list<list<integer>>` is `[[i`, `pairs<string, number>` is `{n`: a
/// pairs entry holds the address of an 8-byte cell for a `number` or
/// `integer:64` value); `position` is the index of the code to convert to.
pub const ANY_CONVERT: &str = "__any_convert";

/// The helper boxing a typed Clean value into `any`:
/// `__cln_to_any(value, descriptor, position) -> any`. The descriptor has the
/// format of [`ANY_CONVERT`]'s and names the value's type. `value` is the
/// value itself for the 4-byte types (an integer, a boolean, a string, an
/// instance, an `any`, a list or pairs pointer) and the address of the value
/// for `number` and `integer:64`.
pub const CLN_TO_ANY: &str = "__cln_to_any";

/// Descriptor codes of [`ANY_CONVERT`].
pub mod any_descriptor {
    /// `any`: the box itself.
    pub const ANY: u8 = b'a';
    /// `integer` (32-bit): an integer value.
    pub const INTEGER: u8 = b'i';
    /// `integer:64`: an integer value (list elements only).
    pub const INTEGER_64: u8 = b'l';
    /// `integer:32u`: in `__cln_to_any` the zero extension of the value; in
    /// `__any_convert` an integer from 0 to 4294967295.
    pub const UNSIGNED_32: u8 = b'u';
    /// `integer:64u` (by address like `integer:64`): in `__cln_to_any` an
    /// integer box up to `i64::MAX`, a number box above it; in
    /// `__any_convert` a non-negative integer, or a whole number below 2^64.
    pub const UNSIGNED_64: u8 = b'U';
    /// `number`: a number or integer value (list elements only).
    pub const NUMBER: u8 = b'n';
    /// `boolean`: a boolean value.
    pub const BOOLEAN: u8 = b'b';
    /// `string`: a string value; null is `""`, as `string s = value` gives.
    pub const STRING: u8 = b's';
    /// A class instance boxed into `any`.
    pub const INSTANCE: u8 = b'c';
    /// `list<T>`, followed by the code of `T`: a JSON array.
    pub const LIST: u8 = b'[';
    /// `pairs<string, V>`, followed by the code of `V`: a JSON object.
    pub const PAIRS: u8 = b'{';
    /// `integer?` (and the sized forms up to 32 bits): an optional primitive
    /// is a pointer to a boxed value, 0 for none (type-system.md §8). In
    /// `__any_convert` null converts to none and an integer to its box; in
    /// `__cln_to_any` the box is the value (none becomes a null box).
    pub const OPTIONAL_INTEGER: u8 = b'I';
    /// `integer:64?`, as [`OPTIONAL_INTEGER`].
    pub const OPTIONAL_INTEGER_64: u8 = b'L';
    /// `number?` and `number:32?`: a number or an integer box.
    pub const OPTIONAL_NUMBER: u8 = b'N';
    /// `boolean?`: a boolean box.
    pub const OPTIONAL_BOOLEAN: u8 = b'B';
    /// The optional primitive codes.
    pub const OPTIONALS: [u8; 4] = [
        OPTIONAL_INTEGER,
        OPTIONAL_INTEGER_64,
        OPTIONAL_NUMBER,
        OPTIONAL_BOOLEAN,
    ];
}

/// The error `__any_convert` raises when the value does not have the
/// target type.
fn conversion_message(code: u8) -> &'static str {
    use any_descriptor::*;
    match code {
        INTEGER | INTEGER_64 | OPTIONAL_INTEGER | OPTIONAL_INTEGER_64 => "value is not an integer",
        UNSIGNED_32 => "value does not fit in integer:32u",
        UNSIGNED_64 => "value does not fit in integer:64u",
        NUMBER | OPTIONAL_NUMBER => "value is not a number",
        BOOLEAN | OPTIONAL_BOOLEAN => "value is not a boolean",
        STRING => "value is not a string",
        INSTANCE => "value is not a class instance",
        LIST => NOT_A_LIST_MESSAGE,
        _ => "value is not an object",
    }
}

/// JSON support functions registered into every module.
pub struct JsonClass;

impl Default for JsonClass {
    fn default() -> Self {
        Self::new()
    }
}

impl JsonClass {
    pub fn new() -> Self {
        Self
    }

    /// Register the boxed-Any helpers listed in the module documentation.
    /// `json.*` calls themselves are lowered to the host bridges by the MIR
    /// builder (`mir_builder/expressions.rs`).
    pub fn register_functions(&self, codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        let malloc_index = codegen
            .get_function_index("__malloc")
            .expect("__malloc must be registered before the JSON helpers");

        self.register_access_operations(codegen)?;

        // __json_from_cln_list(list_ptr: i32, elem_tag: i32) -> i32
        // Materializes a native Clean list as the JSON-tree array layout
        // (`[count][boxed_elem_ptr]…`, BOXED_ANY_ABI §3.2). Used by
        // emit_box_any (mir_builder/types.rs) when a typed list is boxed to
        // Any — for example as a field value inside an `any data = { items:
        // [...] }` object literal, or as the argument of json.encode.
        // `__json_from_cln_list_i64` is the same for a `list<integer:64>`
        // (called with the Number tag): each i64 element becomes a number.
        for (name, i64_elements) in [
            ("__json_from_cln_list", false),
            ("__json_from_cln_list_i64", true),
        ] {
            register_stdlib_function_with_locals(
                codegen,
                name,
                &[WasmType::I32, WasmType::I32], // list_ptr, elem_tag
                Some(WasmType::I32),             // returns json_array_ptr
                &[
                    WasmType::I32, // 2: count
                    WasmType::I32, // 3: i
                    WasmType::I32, // 4: elem_addr
                    WasmType::I32, // 5: box_ptr
                    WasmType::I32, // 6: json_array_ptr
                    WasmType::I32, // 7: dest_slot_addr
                    WasmType::I32, // 8: elem_stride
                ],
                self.generate_from_cln_list_instructions(malloc_index, i64_elements),
            )?;
        }

        // __json_from_cln_pairs(pairs_ptr: i32, val_tag: i32) -> i32
        // Materializes a native Clean pairs map as the JSON-tree object
        // layout (`[count][key_ptr][boxed_val_ptr]…`, BOXED_ANY_ABI §3.3).
        // Used by emit_box_any when a typed pairs is boxed to Any.
        register_stdlib_function_with_locals(
            codegen,
            "__json_from_cln_pairs",
            &[WasmType::I32, WasmType::I32], // pairs_ptr, val_tag
            Some(WasmType::I32),             // returns json_object_ptr
            &[
                WasmType::I32, // 2: count
                WasmType::I32, // 3: i
                WasmType::I32, // 4: entry_addr
                WasmType::I32, // 5: key_ptr
                WasmType::I32, // 6: val_raw
                WasmType::I32, // 7: json_object_ptr
                WasmType::I32, // 8: box_ptr
                WasmType::I32, // 9: dest_entry_addr
            ],
            self.generate_from_cln_pairs_instructions(malloc_index),
        )?;

        // __json_try_decode_v2(raw: i32) -> i32
        // Post-check wrapper around a `_json_decode_v2` bridge return value.
        // Per BOXED_ANY_ABI §D5 the bridge returns 0 on parse failure. This
        // helper substitutes a freshly allocated tag-0 boxed-Any (null tag)
        // for the 0 sentinel and returns non-zero results unchanged. Emitted
        // by mir_builder/expressions.rs for `json.tryTextToData`.
        register_stdlib_function_with_locals(
            codegen,
            "__json_try_decode_v2",
            &[WasmType::I32],    // raw bridge result (0 on parse failure)
            Some(WasmType::I32), // returns non-zero boxed-Any pointer
            &[
                WasmType::I32, // 1: null_box_ptr
            ],
            Self::generate_json_try_decode_v2_instructions(malloc_index),
        )?;

        // __json_from_cln_list_boxed(list_ptr: i32) -> i32
        // The JSON-tree array of a native Clean list whose elements are
        // already boxed-Any pointers (`list<any>`, or a list of class
        // instances mapped through their `__json_tree_*` builder). Each
        // element pointer is copied; a 0 element becomes a null box.
        let null_or_box_index = codegen
            .get_function_index("__json_try_decode_v2")
            .expect("__json_try_decode_v2 is registered above");
        register_stdlib_function_with_locals(
            codegen,
            "__json_from_cln_list_boxed",
            &[WasmType::I32],    // list_ptr
            Some(WasmType::I32), // returns json_array_ptr
            &[
                WasmType::I32, // 1: count
                WasmType::I32, // 2: i
                WasmType::I32, // 3: json_array_ptr
            ],
            Self::generate_from_cln_list_boxed_instructions(malloc_index, null_or_box_index),
        )?;

        // __json_to_cln_list(any_ptr: i32) -> i32
        // The `list<any>` of a boxed JSON array (stdlib-reference.md §8: a
        // JSON array is a `list<any>`): a native Clean list whose elements
        // are the array's boxed element pointers. Used where an `any` is
        // assigned to a `list<any>` and where an `any` is iterated. A null
        // value gives a null list; any other non-array value raises an error.
        let list_allocate_index = codegen
            .get_function_index("list.allocate")
            .expect("list.allocate must be registered before the JSON helpers");
        let err_raise_index = codegen
            .get_function_index("__err_raise")
            .expect("__err_raise must be registered before the JSON helpers");
        let not_a_list_message = codegen.get_or_create_string_offset(NOT_A_LIST_MESSAGE)?;
        let run021 = codegen.get_or_create_string_offset(ANY_CONVERSION_CODE)?;
        let err_raise_code_index = codegen
            .get_function_index("__err_raise_code")
            .expect("__err_raise_code must be registered before the JSON helpers");
        register_stdlib_function_with_locals(
            codegen,
            JSON_TO_CLN_LIST,
            &[WasmType::I32],    // any_ptr
            Some(WasmType::I32), // returns list_ptr
            &[
                WasmType::I32, // 1: raw_array_ptr
                WasmType::I32, // 2: count
                WasmType::I32, // 3: list_ptr
                WasmType::I32, // 4: i
            ],
            Self::generate_json_to_cln_list_instructions(
                list_allocate_index,
                err_raise_code_index,
                run021,
                not_a_list_message,
            ),
        )?;

        // __any_iterable(any_ptr: i32) -> i32
        // What `iterate x in value` walks when `value` is an `any`: a string
        // gives the list of its one-character strings (boxed), as `iterate`
        // over a string walks `.charAt(i)`; anything else is the
        // `list<any>` of `__json_to_cln_list` (which raises for a value that
        // is not a list).
        let json_to_cln_list_index = codegen
            .get_function_index(JSON_TO_CLN_LIST)
            .expect("__json_to_cln_list is registered above");
        let char_at_index = codegen
            .get_function_index("string.charAt")
            .expect("string.charAt must be registered before the JSON helpers");
        register_stdlib_function_with_locals(
            codegen,
            ANY_ITERABLE,
            &[WasmType::I32],    // any_ptr
            Some(WasmType::I32), // returns list_ptr
            &[
                WasmType::I32, // 1: str_ptr
                WasmType::I32, // 2: count
                WasmType::I32, // 3: list_ptr
                WasmType::I32, // 4: i
                WasmType::I32, // 5: box_ptr
            ],
            Self::generate_any_iterable_instructions(
                json_to_cln_list_index,
                char_at_index,
                list_allocate_index,
                malloc_index,
            ),
        )?;

        // __any_length(any_ptr: i32) -> i32
        // `.length()` of an `any`: the element count of a JSON array, the
        // entry count of a JSON object, the byte length of a string (as
        // `string.length`); 0 for null. Any other value raises an error.
        let no_length_message = codegen.get_or_create_string_offset(NO_LENGTH_MESSAGE)?;
        register_stdlib_function_with_locals(
            codegen,
            ANY_LENGTH,
            &[WasmType::I32],    // any_ptr
            Some(WasmType::I32), // returns the length
            &[WasmType::I32],    // 1: tag
            Self::generate_any_length_instructions(err_raise_index, no_length_message),
        )?;

        // __any_kind(any_ptr: i32) -> i32: what `typeName()` and `is T`
        // read (type-system.md "The `any` type").
        let any_kind_index = register_stdlib_function_with_locals(
            codegen,
            ANY_KIND,
            &[WasmType::I32],                // any_ptr
            Some(WasmType::I32),             // kind
            &[WasmType::I32, WasmType::I32], // 1: tag, 2: payload
            Self::generate_any_kind_instructions(),
        )?;

        // __any_is(any_ptr: i32, kind: i32) -> i32
        register_stdlib_function_with_locals(
            codegen,
            ANY_IS,
            &[WasmType::I32, WasmType::I32], // any_ptr, kind
            Some(WasmType::I32),             // boolean
            &[WasmType::I32, WasmType::F64], // 2: actual kind, 3: number
            Self::generate_any_is_instructions(any_kind_index),
        )?;

        // __any_deep_equal(a: i32, b: i32) -> i32
        let str_eq_index = codegen
            .get_function_index("__pairs_str_eq")
            .expect("__pairs_str_eq must be registered before the JSON helpers");
        let deep_equal_self = codegen.next_function_index();
        let deep_equal_index = register_stdlib_function_with_locals(
            codegen,
            ANY_DEEP_EQUAL,
            &[WasmType::I32, WasmType::I32], // a, b
            Some(WasmType::I32),
            &[WasmType::I32; 8], // 2 ka, 3 kb, 4 pa, 5 pb, 6 n, 7 i, 8 j, 9 found
            Self::generate_any_deep_equal_instructions(
                deep_equal_self,
                any_kind_index,
                str_eq_index,
            ),
        )?;
        debug_assert_eq!(deep_equal_index, deep_equal_self);

        // __any_expect(ok: i32, expected: i32, got: i32) -> i32
        let string_concat_index = codegen
            .get_function_index("__string_concat")
            .expect("__string_concat must be registered before the JSON helpers");
        let expected_prefix = codegen.get_or_create_string_offset("expected ")?;
        let got_infix = codegen.get_or_create_string_offset(", got ")?;
        let colon = codegen.get_or_create_string_offset(": ")?;
        let missing = codegen.get_or_create_string_offset(": missing")?;

        let dot = codegen.get_or_create_string_offset(".")?;
        let open_bracket = codegen.get_or_create_string_offset("[")?;
        let close_bracket = codegen.get_or_create_string_offset("]")?;
        let int_to_string_index = codegen
            .get_function_index("__int_to_string")
            .expect("__int_to_string must be registered before the JSON helpers");
        use wasm_encoder::BlockType;
        register_stdlib_function_with_locals(
            codegen,
            ANY_EXPECT,
            &[WasmType::I32; 4], // ok, path, expected, got
            Some(WasmType::I32),
            &[WasmType::I32], // 4: message
            vec![
                Instruction::LocalGet(0),
                Instruction::If(BlockType::Empty),
                Instruction::I32Const(1),
                Instruction::Return,
                Instruction::End,
                Instruction::I32Const(expected_prefix as i32),
                Instruction::LocalGet(2),
                Instruction::Call(string_concat_index),
                Instruction::I32Const(got_infix as i32),
                Instruction::Call(string_concat_index),
                Instruction::LocalGet(3),
                Instruction::Call(string_concat_index),
                Instruction::LocalSet(4),
                // A non-empty path names the field: "<path>: expected ..."
                Instruction::LocalGet(1),
                Instruction::I32Load(MemArg {
                    offset: 0,
                    align: 2,
                    memory_index: 0,
                }),
                Instruction::If(BlockType::Empty),
                Instruction::LocalGet(1),
                Instruction::I32Const(colon as i32),
                Instruction::Call(string_concat_index),
                Instruction::LocalGet(4),
                Instruction::Call(string_concat_index),
                Instruction::LocalSet(4),
                Instruction::End,
                Instruction::LocalGet(4),
                Instruction::I32Const(run021 as i32),
                Instruction::Call(err_raise_code_index),
                Instruction::I32Const(0),
            ],
        )?;
        register_stdlib_function_with_locals(
            codegen,
            ANY_MISSING_AT,
            &[WasmType::I32; 2], // ok, path
            Some(WasmType::I32),
            &[],
            vec![
                Instruction::LocalGet(0),
                Instruction::If(BlockType::Empty),
                Instruction::I32Const(1),
                Instruction::Return,
                Instruction::End,
                Instruction::LocalGet(1),
                Instruction::I32Const(missing as i32),
                Instruction::Call(string_concat_index),
                Instruction::I32Const(run021 as i32),
                Instruction::Call(err_raise_code_index),
                Instruction::I32Const(0),
            ],
        )?;
        register_stdlib_function_with_locals(
            codegen,
            PATH_FIELD,
            &[WasmType::I32; 2], // path, name
            Some(WasmType::I32),
            &[],
            vec![
                Instruction::LocalGet(0),
                Instruction::I32Load(MemArg {
                    offset: 0,
                    align: 2,
                    memory_index: 0,
                }),
                Instruction::I32Eqz,
                Instruction::If(BlockType::Empty),
                Instruction::LocalGet(1),
                Instruction::Return,
                Instruction::End,
                Instruction::LocalGet(0),
                Instruction::I32Const(dot as i32),
                Instruction::Call(string_concat_index),
                Instruction::LocalGet(1),
                Instruction::Call(string_concat_index),
            ],
        )?;
        register_stdlib_function_with_locals(
            codegen,
            PATH_INDEX,
            &[WasmType::I32; 2], // path, index
            Some(WasmType::I32),
            &[],
            vec![
                Instruction::LocalGet(0),
                Instruction::I32Const(open_bracket as i32),
                Instruction::Call(string_concat_index),
                Instruction::LocalGet(1),
                Instruction::Call(int_to_string_index),
                Instruction::Call(string_concat_index),
                Instruction::I32Const(close_bracket as i32),
                Instruction::Call(string_concat_index),
            ],
        )?;

        // __any_convert(any_ptr: i32, descriptor: i32, position: i32) -> i32
        // A boxed JSON array or object as the typed Clean list or pairs map
        // the descriptor names (see `ANY_CONVERT`), converted element by
        // element. Null gives null; a value of another type raises an error,
        // so `onError` can catch it.
        let pairs_new_index = codegen
            .get_function_index("__pairs_new")
            .expect("__pairs_new must be registered before the JSON helpers");
        let pairs_set_index = codegen
            .get_function_index("__pairs_set")
            .expect("__pairs_set must be registered before the JSON helpers");
        let mut messages = Vec::new();
        for code in [
            any_descriptor::INTEGER,
            any_descriptor::INTEGER_64,
            any_descriptor::UNSIGNED_32,
            any_descriptor::UNSIGNED_64,
            any_descriptor::NUMBER,
            any_descriptor::BOOLEAN,
            any_descriptor::STRING,
            any_descriptor::INSTANCE,
            any_descriptor::LIST,
            any_descriptor::PAIRS,
            any_descriptor::OPTIONAL_INTEGER,
            any_descriptor::OPTIONAL_INTEGER_64,
            any_descriptor::OPTIONAL_NUMBER,
            any_descriptor::OPTIONAL_BOOLEAN,
        ] {
            messages.push((
                code,
                codegen.get_or_create_string_offset(conversion_message(code))?,
            ));
        }
        let runtime = AnyConvertRuntime {
            self_index: codegen.next_function_index(),
            malloc: malloc_index,
            list_allocate: list_allocate_index,
            pairs_new: pairs_new_index,
            pairs_set: pairs_set_index,
            err_raise_code: err_raise_code_index,
            run021,
            empty_string: codegen.get_or_create_string_offset("")?,
            messages,
        };
        let any_convert_index = register_stdlib_function_with_locals(
            codegen,
            ANY_CONVERT,
            &[WasmType::I32, WasmType::I32, WasmType::I32], // any_ptr, descriptor, position
            Some(WasmType::I32),
            &[WasmType::I32; 11], // 3..=13, see `AnyConvertRuntime`
            runtime.instructions(),
        )?;
        debug_assert_eq!(any_convert_index, runtime.self_index);

        // __cln_to_any(value: i32, descriptor: i32, position: i32) -> i32
        // The boxed `any` of a typed Clean value (see `CLN_TO_ANY`): a list
        // or pairs map becomes a JSON array or object, converted element by
        // element, so nested collections keep their elements.
        let to_any = ClnToAnyRuntime {
            self_index: codegen.next_function_index(),
            malloc: malloc_index,
        };
        let to_any_index = register_stdlib_function_with_locals(
            codegen,
            CLN_TO_ANY,
            &[WasmType::I32, WasmType::I32, WasmType::I32], // value, descriptor, position
            Some(WasmType::I32),
            &[WasmType::I32; 10], // 3..=12, see `ClnToAnyRuntime`
            to_any.instructions(),
        )?;
        debug_assert_eq!(to_any_index, to_any.self_index);

        // __json_decode_v2_or_raise(raw: i32) -> i32
        // Post-check wrapper around a `_json_decode_v2` bridge return value.
        // A result <= 0 is a failure: -6..-10 raise RUN006..RUN010 with
        // their messages (decisions STD-42, STD-43); 0 or an unknown value
        // raises RUN006. Otherwise returns the pointer unchanged.
        // Emitted by mir_builder/types.rs for `json.textToData` /
        // `json.decode`.
        let mut parse_failures = Vec::new();
        for (number, code, message) in JSON_PARSE_FAILURES {
            parse_failures.push((
                number,
                codegen.get_or_create_string_offset(code)?,
                codegen.get_or_create_string_offset(message)?,
            ));
        }
        register_stdlib_function_with_locals(
            codegen,
            "__json_decode_v2_or_raise",
            &[WasmType::I32],    // raw bridge result (<= 0 on a parse failure)
            Some(WasmType::I32), // returns non-zero boxed-Any pointer
            &[],
            Self::generate_json_decode_or_raise_instructions(err_raise_code_index, &parse_failures),
        )?;

        // __json_encode_v2_or_raise(text: i32) -> i32: the same check after
        // an encode, whose only failure is a `bytes` value (TYP-02).
        let bytes_message = codegen.get_or_create_string_offset(JSON_ENCODE_BYTES_MESSAGE)?;
        register_stdlib_function_with_locals(
            codegen,
            JSON_ENCODE_OR_RAISE,
            &[WasmType::I32],
            Some(WasmType::I32),
            &[],
            Self::generate_json_decode_v2_or_raise_instructions(err_raise_index, bytes_message),
        )?;

        Self::register_wire_functions(codegen, malloc_index)?;

        Ok(())
    }

    /// Put the JSON hosts' wire format and the module's own layout in step
    /// (BOXED_ANY_ABI §3.2-3.3). Inside the module a list or object an `any`
    /// holds is a `list<any>` / `pairs<string, any>` (MEMORY_MODEL.md), so
    /// `asList()` and `asPairs()` give the collection itself (TYP-14); the
    /// hosts read and write the compact JSON-tree fragments.
    ///
    /// - `__json_wire_in(box)`: turns a decoded tree into the module layout
    ///   in place, a 16-byte header per list or object, the slots staying
    ///   where the host wrote them;
    /// - `__json_wire_out(box)`: the JSON tree of a value, a copy of every
    ///   list and object in it (a 0 element becomes a null box).
    ///
    /// `register_wire_adapters` then puts them between the code and the
    /// three JSON imports.
    fn register_wire_functions(
        codegen: &mut CodeGenerator,
        malloc_index: u32,
    ) -> Result<(), CompilerError> {
        let wire_in_self = codegen.next_function_index();
        let wire_in = register_stdlib_function_with_locals(
            codegen,
            JSON_WIRE_IN,
            &[WasmType::I32],
            Some(WasmType::I32),
            &[WasmType::I32; 6], // 1 tag, 2 tree, 3 count, 4 header, 5 i, 6 stride
            Self::generate_wire_in_instructions(wire_in_self, malloc_index),
        )?;
        debug_assert_eq!(wire_in, wire_in_self);
        let wire_out_self = codegen.next_function_index();
        let wire_out = register_stdlib_function_with_locals(
            codegen,
            JSON_WIRE_OUT,
            &[WasmType::I32],
            Some(WasmType::I32),
            &[WasmType::I32; 7], // 1 tag, 2 header, 3 count, 4 tree, 5 i, 6 stride, 7 source
            Self::generate_wire_out_instructions(wire_out_self, malloc_index),
        )?;
        debug_assert_eq!(wire_out, wire_out_self);
        Ok(())
    }

    /// Reach `_json_decode_v2`, `_json_encode_v2` and
    /// `_json_encode_pretty_v2` through adapters of the same signature,
    /// registered under those names, so every call the compiler emits
    /// converts at the boundary: a decoded tree is turned into the module
    /// layout (`__json_wire_in`), a value to encode into the tree
    /// (`__json_wire_out`). Runs after every import and bridge wrapper is
    /// registered (the name then resolves to the function the code would
    /// call) and before any function body is generated.
    pub fn register_wire_adapters(codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        let (Some(wire_in), Some(wire_out)) = (
            codegen.get_function_index(JSON_WIRE_IN),
            codegen.get_function_index(JSON_WIRE_OUT),
        ) else {
            return Ok(());
        };
        for name in [
            "_json_decode_v2",
            "_json_encode_v2",
            "_json_encode_pretty_v2",
        ] {
            let Some(target) = codegen.get_function_index(name) else {
                continue;
            };
            let Some((params, results)) = codegen.function_types_by_index(target) else {
                continue;
            };
            let decode = name == "_json_decode_v2";
            // Encode: one boxed value in; decode: one result out.
            if results.len() != 1 || (!decode && params.len() != 1) {
                continue;
            }
            let mut body = Vec::new();
            for index in 0..params.len() as u32 {
                body.push(Instruction::LocalGet(index));
                if !decode {
                    body.push(Instruction::Call(wire_out));
                }
            }
            body.push(Instruction::Call(target));
            let result_local = params.len() as u32;
            if decode {
                body.extend([
                    Instruction::LocalTee(result_local),
                    Instruction::I32Const(0),
                    Instruction::I32GtS,
                    Instruction::If(wasm_encoder::BlockType::Empty),
                    Instruction::LocalGet(result_local),
                    Instruction::Call(wire_in),
                    Instruction::Drop,
                    Instruction::End,
                    Instruction::LocalGet(result_local),
                ]);
            }
            let adapter = register_stdlib_function_with_locals(
                codegen,
                &format!("__wire{name}"),
                &params,
                results.first().copied(),
                if decode { &[WasmType::I32] } else { &[] },
                body,
            )?;
            codegen.add_function_alias(name, adapter);
        }
        Ok(())
    }

    /// `__json_wire_in(box) -> box`. Locals: 0 box, 1 tag, 2 tree, 3 count,
    /// 4 header, 5 i, 6 stride.
    fn generate_wire_in_instructions(
        self_index: u32,
        malloc_idx: u32,
    ) -> Vec<Instruction<'static>> {
        use wasm_encoder::BlockType;
        use Instruction::*;
        let word = |offset: u64| MemArg {
            offset,
            align: 2,
            memory_index: 0,
        };
        vec![
            LocalGet(0),
            I32Eqz,
            If(BlockType::Empty),
            I32Const(0),
            Return,
            End,
            LocalGet(0),
            I32Load(word(0)),
            LocalTee(1),
            I32Const(JSON_TAG_ARRAY),
            I32Ne,
            LocalGet(1),
            I32Const(JSON_TAG_OBJECT),
            I32Ne,
            I32And,
            If(BlockType::Empty),
            LocalGet(0),
            Return,
            End,
            // stride: 4 for an array's element pointers, 8 for an object's
            // (key, value) entries.
            I32Const(4),
            I32Const(8),
            LocalGet(1),
            I32Const(JSON_TAG_ARRAY),
            I32Eq,
            Select,
            LocalSet(6),
            LocalGet(0),
            I32Load(word(4)),
            LocalTee(2),
            I32Load(word(0)),
            LocalSet(3),
            // header = [count][count][tree + 4][0]
            I32Const(16),
            Call(malloc_idx),
            LocalTee(4),
            LocalGet(3),
            I32Store(word(0)),
            LocalGet(4),
            LocalGet(3),
            I32Store(word(4)),
            LocalGet(4),
            LocalGet(2),
            I32Const(4),
            I32Add,
            I32Store(word(8)),
            LocalGet(4),
            I32Const(0),
            I32Store(word(12)),
            LocalGet(0),
            LocalGet(4),
            I32Store(word(4)),
            // Each element (the value of an entry) in turn.
            I32Const(0),
            LocalSet(5),
            Block(BlockType::Empty),
            Loop(BlockType::Empty),
            LocalGet(5),
            LocalGet(3),
            I32GeS,
            BrIf(1),
            // tree + 4 + i * stride + (stride - 4)
            LocalGet(2),
            LocalGet(5),
            LocalGet(6),
            I32Mul,
            I32Add,
            LocalGet(6),
            I32Add,
            I32Load(word(0)),
            Call(self_index),
            Drop,
            LocalGet(5),
            I32Const(1),
            I32Add,
            LocalSet(5),
            Br(0),
            End,
            End,
            LocalGet(0),
        ]
    }

    /// `__json_wire_out(box) -> box`. Locals: 0 box, 1 tag, 2 header,
    /// 3 count, 4 tree, 5 i, 6 stride, 7 source slots.
    fn generate_wire_out_instructions(
        self_index: u32,
        malloc_idx: u32,
    ) -> Vec<Instruction<'static>> {
        use wasm_encoder::BlockType;
        use Instruction::*;
        let word = |offset: u64| MemArg {
            offset,
            align: 2,
            memory_index: 0,
        };
        vec![
            // A 0 element (a `none` added to a shared list) is null.
            LocalGet(0),
            I32Eqz,
            If(BlockType::Empty),
            I32Const(12),
            Call(malloc_idx),
            LocalTee(0),
            I32Const(JSON_TAG_NULL),
            I32Store(word(0)),
            LocalGet(0),
            I64Const(0),
            I64Store(MemArg {
                offset: 4,
                align: 2,
                memory_index: 0,
            }),
            LocalGet(0),
            Return,
            End,
            LocalGet(0),
            I32Load(word(0)),
            LocalTee(1),
            I32Const(JSON_TAG_ARRAY),
            I32Ne,
            LocalGet(1),
            I32Const(JSON_TAG_OBJECT),
            I32Ne,
            I32And,
            If(BlockType::Empty),
            LocalGet(0),
            Return,
            End,
            // A class instance (negative header word) is passed as it is.
            LocalGet(0),
            I32Load(word(4)),
            LocalTee(2),
            I32Load(word(0)),
            LocalTee(3),
            I32Const(0),
            I32LtS,
            If(BlockType::Empty),
            LocalGet(0),
            Return,
            End,
            I32Const(4),
            I32Const(8),
            LocalGet(1),
            I32Const(JSON_TAG_ARRAY),
            I32Eq,
            Select,
            LocalSet(6),
            LocalGet(2),
            I32Load(word(8)),
            LocalSet(7),
            // tree = [count][slots]
            LocalGet(3),
            LocalGet(6),
            I32Mul,
            I32Const(4),
            I32Add,
            Call(malloc_idx),
            LocalTee(4),
            LocalGet(3),
            I32Store(word(0)),
            I32Const(0),
            LocalSet(5),
            Block(BlockType::Empty),
            Loop(BlockType::Empty),
            LocalGet(5),
            LocalGet(3),
            I32GeS,
            BrIf(1),
            // An entry's key is kept.
            LocalGet(6),
            I32Const(8),
            I32Eq,
            If(BlockType::Empty),
            LocalGet(4),
            LocalGet(5),
            I32Const(8),
            I32Mul,
            I32Add,
            LocalGet(7),
            LocalGet(5),
            I32Const(8),
            I32Mul,
            I32Add,
            I32Load(word(0)),
            I32Store(word(4)),
            End,
            // tree + 4 + i * stride + (stride - 4) = the converted value
            LocalGet(4),
            LocalGet(5),
            LocalGet(6),
            I32Mul,
            I32Add,
            LocalGet(6),
            I32Add,
            LocalGet(7),
            LocalGet(5),
            LocalGet(6),
            I32Mul,
            I32Add,
            LocalGet(6),
            I32Add,
            I32Const(4),
            I32Sub,
            I32Load(word(0)),
            Call(self_index),
            I32Store(word(0)),
            LocalGet(5),
            I32Const(1),
            I32Add,
            LocalSet(5),
            Br(0),
            End,
            End,
            // A new box holds the tree.
            I32Const(12),
            Call(malloc_idx),
            LocalTee(2),
            LocalGet(1),
            I32Store(word(0)),
            LocalGet(2),
            LocalGet(4),
            I32Store(word(4)),
            LocalGet(2),
            I32Const(0),
            I32Store(word(8)),
            LocalGet(2),
        ]
    }

    /// Register member and element access for bracket and dot notation on
    /// boxed objects and arrays (`data["field"]`, `data.field`, `data[0]`).
    fn register_access_operations(&self, codegen: &mut CodeGenerator) -> Result<(), CompilerError> {
        // First register string comparison helper needed by field accessor
        register_stdlib_function_with_locals(
            codegen,
            "__memcmp_bytes",
            &[WasmType::I32, WasmType::I32, WasmType::I32, WasmType::I32], // ptr1, len1, ptr2, len2
            Some(WasmType::I32), // returns i32 (0 if equal, non-zero otherwise)
            &[WasmType::I32],    // locals: i (loop counter)
            self.generate_memcmp_bytes_instructions(),
        )?;

        let memcmp_index = codegen
            .get_function_index("__memcmp_bytes")
            .expect("__memcmp_bytes must be registered before __json_get_field");

        // __json_get_field(any_ptr: i32, key_ptr: i32, key_len: i32) -> i32
        // Access a member of a boxed JSON object by key. Returns the member's
        // boxed value, or null (0) if the key is absent or the value is not
        // a JSON object (a string, a list, a class instance, null).
        register_stdlib_function_with_locals(
            codegen,
            "__json_get_field",
            &[WasmType::I32, WasmType::I32, WasmType::I32], // any_ptr, key_ptr, key_len
            Some(WasmType::I32),                            // returns any pointer
            &[
                WasmType::I32, // Local 3: count
                WasmType::I32, // Local 4: i (loop counter)
                WasmType::I32, // Local 5: current_key_ptr
                WasmType::I32, // Local 6: current_key_len
                WasmType::I32, // Local 7: current_value_ptr
                WasmType::I32, // Local 8: match result
                WasmType::I32, // Local 9: key_data_ptr (current key data, skipping length)
            ],
            self.generate_get_field_instructions(memcmp_index),
        )?;

        // __json_get_index(any_ptr: i32, index: i32) -> i32
        // Access an element of a boxed JSON array by index. Returns the
        // element's boxed value, or null (0) if the index is out of bounds or
        // the value is not a JSON array.
        register_stdlib_function_with_locals(
            codegen,
            "__json_get_index",
            &[WasmType::I32, WasmType::I32], // any_ptr, index
            Some(WasmType::I32),             // returns any pointer
            &[
                WasmType::I32, // Local 2: count
            ],
            self.generate_get_index_instructions(),
        )?;

        Ok(())
    }

    /// Generate WASM instructions for __memcmp_bytes
    /// Compares two byte sequences for equality
    /// Returns 0 if equal, non-zero if different
    fn generate_memcmp_bytes_instructions(&self) -> Vec<Instruction<'static>> {
        vec![
            // Parameters:
            // Local 0: ptr1 (i32)
            // Local 1: len1 (i32)
            // Local 2: ptr2 (i32)
            // Local 3: len2 (i32)
            // Local 4: i (loop counter)

            // First check if lengths are different
            Instruction::LocalGet(1), // len1
            Instruction::LocalGet(3), // len2
            Instruction::I32Ne,
            Instruction::If(wasm_encoder::BlockType::Result(wasm_encoder::ValType::I32)),
            // Lengths differ - return 1
            Instruction::I32Const(1),
            Instruction::Else,
            // Lengths match - compare bytes
            // Initialize loop counter
            Instruction::I32Const(0),
            Instruction::LocalSet(4), // i = 0
            // Loop through bytes
            Instruction::Block(wasm_encoder::BlockType::Result(wasm_encoder::ValType::I32)),
            Instruction::Loop(wasm_encoder::BlockType::Empty),
            // Check if i >= len1
            Instruction::LocalGet(4), // i
            Instruction::LocalGet(1), // len1
            Instruction::I32GeU,
            Instruction::If(wasm_encoder::BlockType::Empty),
            // All bytes matched - return 0
            Instruction::I32Const(0),
            Instruction::Br(2), // Exit block with value
            Instruction::End,
            // Load byte from ptr1[i]
            Instruction::LocalGet(0), // ptr1
            Instruction::LocalGet(4), // i
            Instruction::I32Add,
            Instruction::I32Load8U(wasm_encoder::MemArg {
                offset: 0,
                align: 0,
                memory_index: 0,
            }),
            // Load byte from ptr2[i]
            Instruction::LocalGet(2), // ptr2
            Instruction::LocalGet(4), // i
            Instruction::I32Add,
            Instruction::I32Load8U(wasm_encoder::MemArg {
                offset: 0,
                align: 0,
                memory_index: 0,
            }),
            // Compare bytes
            Instruction::I32Ne,
            Instruction::If(wasm_encoder::BlockType::Empty),
            // Bytes differ - return 1
            Instruction::I32Const(1),
            Instruction::Br(2), // Exit both loop and block
            Instruction::End,
            // Increment counter
            Instruction::LocalGet(4), // i
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(4), // i++
            Instruction::Br(0),       // Continue loop
            Instruction::End,         // End loop
            // All bytes matched - return 0
            Instruction::I32Const(0),
            Instruction::End, // End block
            Instruction::End, // End if
        ]
    }
    /// Replace the boxed `any` in local 0 with its payload when the box
    /// has tag `tag`, and with 0 (no value) otherwise: `.get` and member or
    /// element access on an `any` that holds a string, a number or null
    /// find nothing instead of reading the payload as an object or array.
    fn payload_of_tag(tag: i32) -> Vec<Instruction<'static>> {
        use wasm_encoder::{BlockType, ValType};
        let word = |offset| {
            Instruction::I32Load(MemArg {
                offset,
                align: 2,
                memory_index: 0,
            })
        };
        vec![
            Instruction::LocalGet(0),
            Instruction::If(BlockType::Result(ValType::I32)),
            Instruction::LocalGet(0),
            word(0),
            Instruction::I32Const(tag),
            Instruction::I32Eq,
            Instruction::If(BlockType::Result(ValType::I32)),
            Instruction::LocalGet(0),
            word(4),
            Instruction::Else,
            Instruction::I32Const(0),
            Instruction::End,
            Instruction::Else,
            Instruction::I32Const(0),
            Instruction::End,
            Instruction::LocalSet(0),
        ]
    }

    /// A new `list<any>` (`stride` 4) or `pairs<string, any>` (`stride` 8)
    /// of `count_local` slots in `result_local`: the 16-byte header
    /// `[count][capacity][data][0]` of MEMORY_MODEL.md with the slots right
    /// after it. This is the payload of an `any` that holds a list (tag 5)
    /// or an object (tag 6) (BOXED_ANY_ABI §3.2-3.3), so `asList()` and
    /// `asPairs()` give the collection itself.
    pub(crate) fn new_container(
        malloc_idx: u32,
        count_local: u32,
        stride: i32,
        result_local: u32,
    ) -> Vec<Instruction<'static>> {
        let word = |offset| MemArg {
            offset,
            align: 2,
            memory_index: 0,
        };
        vec![
            Instruction::LocalGet(count_local),
            Instruction::I32Const(stride),
            Instruction::I32Mul,
            Instruction::I32Const(16),
            Instruction::I32Add,
            Instruction::Call(malloc_idx),
            Instruction::LocalSet(result_local),
            Instruction::LocalGet(result_local),
            Instruction::LocalGet(count_local),
            Instruction::I32Store(word(0)),
            Instruction::LocalGet(result_local),
            Instruction::LocalGet(count_local),
            Instruction::I32Store(word(4)),
            Instruction::LocalGet(result_local),
            Instruction::LocalGet(result_local),
            Instruction::I32Const(16),
            Instruction::I32Add,
            Instruction::I32Store(word(8)),
            Instruction::LocalGet(result_local),
            Instruction::I32Const(0),
            Instruction::I32Store(word(12)),
        ]
    }

    /// Generate WASM instructions for __json_get_field
    /// Accesses a field on a JSON object by string key and returns the
    /// member's boxed value, or null (0) when the key is absent.
    fn generate_get_field_instructions(&self, memcmp_index: u32) -> Vec<Instruction<'static>> {
        // Parameters:
        // Local 0: object_ptr (i32) - pointer to JSON object
        // Local 1: key_ptr (i32) - pointer to key string CONTENT (raw bytes, already past length prefix)
        //          NOTE: MIR codegen uses load_string_argument_for_print which skips the 4-byte length prefix
        // Local 2: key_len (i32) - length of key string
        //
        // Working Locals:
        // Local 3: count (i32) - number of key-value pairs in object
        // Local 4: i (i32) - loop counter
        // Local 5: current_key_ptr (i32) - pointer to current key being checked
        // Local 6: current_key_len (i32) - length of current key
        // Local 7: current_value_ptr (i32) - boxed member value
        // Local 8: match_result (i32) - result from memcmp (0 = match)
        // Local 9: key_data_ptr (i32) - pointer to current key data (skipping length prefix)
        //
        // Object Memory Layout: [i32 count][i32 key0_ptr][i32 val0_ptr][i32 key1_ptr][i32 val1_ptr]...
        // String Memory Layout: [i32 length][bytes...]

        let mut v = Self::payload_of_tag(JSON_TAG_OBJECT);
        v.extend([
            // Check if object_ptr is null
            Instruction::LocalGet(0),
            Instruction::I32Eqz,
            Instruction::If(wasm_encoder::BlockType::Result(wasm_encoder::ValType::I32)),
            // Null input - return null
            Instruction::I32Const(0),
            Instruction::Else,
            // Load object count (number of key-value pairs)
            Instruction::LocalGet(0), // object_ptr
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalSet(3), // count
            // Initialize loop counter
            Instruction::I32Const(0),
            Instruction::LocalSet(4), // i = 0
            // Loop through key-value pairs
            Instruction::Block(wasm_encoder::BlockType::Result(wasm_encoder::ValType::I32)),
            Instruction::Loop(wasm_encoder::BlockType::Empty),
            // Check if i >= count (loop exit condition)
            Instruction::LocalGet(4), // i
            Instruction::LocalGet(3), // count
            // Signed: a boxed class instance (tag 6) starts with its
            // negative header word instead of a count, and has no members.
            Instruction::I32GeS,
            Instruction::If(wasm_encoder::BlockType::Empty),
            // No match found - return null (0)
            Instruction::I32Const(0),
            Instruction::Br(2), // Exit block with value
            Instruction::End,
            // Load current key pointer
            // Key offset: object_ptr + 4 + (i * 8)
            // Each pair is 8 bytes: 4 for key_ptr + 4 for val_ptr
            Instruction::LocalGet(0), // object_ptr
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 8, // the container's element address
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalGet(4), // i
            Instruction::I32Const(8), // Size of key-value pair (2 * 4 bytes)
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalSet(5), // current_key_ptr
            // Load current key length from string header
            Instruction::LocalGet(5), // current_key_ptr
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalSet(6), // current_key_len
            // Calculate pointer to current key data (skip 4-byte length prefix)
            Instruction::LocalGet(5), // current_key_ptr
            Instruction::I32Const(4),
            Instruction::I32Add,
            Instruction::LocalSet(9), // key_data_ptr
            // Compare keys using full byte-by-byte comparison
            // Call __memcmp_bytes(key_data_ptr, current_key_len, key_ptr, key_len)
            // Returns 0 if equal, non-zero if different
            Instruction::LocalGet(9), // key_data_ptr (stored key bytes, after length prefix)
            Instruction::LocalGet(6), // current_key_len
            Instruction::LocalGet(1), // key_ptr (search key bytes, already past length prefix)
            Instruction::LocalGet(2), // key_len
            Instruction::Call(memcmp_index),
            Instruction::LocalSet(8), // match_result (0 = match, non-zero = no match)
            // Check if keys matched (match_result == 0)
            Instruction::LocalGet(8), // match_result
            Instruction::I32Eqz,
            Instruction::If(wasm_encoder::BlockType::Empty),
            // Keys matched! Load the corresponding value
            // Value offset: object_ptr + 4 + (i * 8) + 4
            Instruction::LocalGet(0), // object_ptr
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 8, // the container's element address
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalGet(4), // i
            Instruction::I32Const(8), // Size of key-value pair
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::I32Const(4), // Skip key pointer to get value pointer
            Instruction::I32Add,
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalSet(7), // current_value_ptr
            Instruction::LocalGet(7),
            Instruction::Br(2), // Exit both loop and block with value on stack
            Instruction::End,
            // No match - increment counter and continue
            Instruction::LocalGet(4), // i
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(4), // i++
            Instruction::Br(0),       // Continue loop
            Instruction::End,         // End loop
            // No match found after checking all pairs - return null
            Instruction::I32Const(0),
            Instruction::End, // End block
            Instruction::End, // End if
        ]);
        v
    }

    /// Generate WASM instructions for __json_get_index
    /// Accesses an element on a JSON array by integer index and returns the
    /// element's boxed value, or null (0) when the index is out of bounds.
    fn generate_get_index_instructions(&self) -> Vec<Instruction<'static>> {
        // Parameters:
        // Local 0: array_ptr (i32) - pointer to JSON array
        // Local 1: index (i32) - array index to access
        //
        // Working Locals:
        // Local 2: count (i32) - array length
        //
        // Array Memory Layout: [i32 count][i32 elem0_ptr][i32 elem1_ptr][i32 elem2_ptr]...
        //
        // Returns: Pointer to element at index, or null (0) if out of bounds

        let mut v = Self::payload_of_tag(JSON_TAG_ARRAY);
        v.extend([
            // Check if array_ptr is null
            Instruction::LocalGet(0),
            Instruction::I32Eqz,
            Instruction::If(wasm_encoder::BlockType::Result(wasm_encoder::ValType::I32)),
            // Null input - return null
            Instruction::I32Const(0),
            Instruction::Else,
            // Load array count (number of elements)
            Instruction::LocalGet(0), // array_ptr
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalSet(2), // count
            // Check bounds: index >= 0 && index < count
            // First check: index >= 0
            Instruction::LocalGet(1), // index
            Instruction::I32Const(0),
            Instruction::I32GeS, // index >= 0 (signed comparison)
            // Second check: index < count
            Instruction::LocalGet(1), // index
            Instruction::LocalGet(2), // count
            Instruction::I32LtU,      // index < count (unsigned comparison)
            // Combine both checks with AND
            Instruction::I32And,
            Instruction::If(wasm_encoder::BlockType::Result(wasm_encoder::ValType::I32)),
            // Valid index - load element
            // Element offset: array_ptr + 4 + (index * 4)
            // +4 to skip the count field
            // * 4 because each element pointer is 4 bytes
            Instruction::LocalGet(0), // array_ptr
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 8, // the container's element address
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalGet(1), // index
            Instruction::I32Const(4), // Size of element pointer
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::I32Load(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            // The boxed element is on the stack - return it
            Instruction::Else,
            // Invalid index (negative or >= count) - return null
            Instruction::I32Const(0),
            Instruction::End,
            Instruction::End,
        ]);
        v
    }

    /// Generate WASM body for `__json_from_cln_list(list_ptr: i32, elem_tag: i32) -> i32`.
    ///
    /// Converts a native Clean list (header `[len@0][cap@4][data@8][flags@12]`,
    /// raw elements at `data`) into the JSON-array tree layout
    /// `[count:i32][boxed_elem_ptr_0:i32]…` that `__json_stringify_array`
    /// expects. Each element is wrapped in a fresh 12-byte boxed Any
    /// `[tag][val_lo][val_hi]` so the recursive stringify walks correctly even
    /// when the Any value is later embedded in a JSON object literal.
    /// Element stride is 8 bytes for `elem_tag == 3` (Number/f64) and 4 bytes
    /// for every other tag.
    ///
    /// Used by `emit_box_any` in `mir_builder/types.rs` whenever a typed list
    /// is boxed to Any — the box's payload is the converter's result rather
    /// than the raw Clean list pointer.
    ///
    /// `i64_elements`: the 8-byte elements are `integer` (64-bit) values,
    /// boxed as integers (tag 1) holding the full i64 (BOXED_ANY_ABI §2).
    fn generate_from_cln_list_instructions(
        &self,
        malloc_idx: u32,
        i64_elements: bool,
    ) -> Vec<Instruction<'static>> {
        // Locals:
        //   0: list_ptr (param)
        //   1: elem_tag (param)
        //   2: count
        //   3: i
        //   4: elem_addr (in clean list)
        //   5: box_ptr  (12-byte boxed Any per element)
        //   6: json_array_ptr (result)
        //   7: dest_slot_addr (in json array)
        //   8: elem_stride (4 or 8)
        const LIST_DATA_PTR_OFFSET: u64 = 8;
        let mut v: Vec<Instruction<'static>> = Vec::new();

        // count = mem[list_ptr + 0]
        v.extend([
            Instruction::LocalGet(0),
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalSet(2),
        ]);

        // json_array_ptr = a `list<any>` of count elements
        v.extend(Self::new_container(malloc_idx, 2, 4, 6));

        // elem_stride = (elem_tag == 3) ? 8 : 4 (always 8 for i64 elements)
        v.extend([
            Instruction::LocalGet(1),
            Instruction::I32Const(3),
            Instruction::I32Eq,
            Instruction::I32Const(i64_elements as i32),
            Instruction::I32Or,
            Instruction::If(wasm_encoder::BlockType::Result(wasm_encoder::ValType::I32)),
            Instruction::I32Const(8),
            Instruction::Else,
            Instruction::I32Const(4),
            Instruction::End,
            Instruction::LocalSet(8),
        ]);

        // i = 0
        v.extend([
            Instruction::I32Const(0),
            Instruction::LocalSet(3),
            Instruction::Block(wasm_encoder::BlockType::Empty),
            Instruction::Loop(wasm_encoder::BlockType::Empty),
            // if i >= count: break
            Instruction::LocalGet(3),
            Instruction::LocalGet(2),
            Instruction::I32GeU,
            Instruction::BrIf(1),
            // elem_addr = list.data + i * elem_stride
            Instruction::LocalGet(0),
            Instruction::I32Load(MemArg {
                offset: LIST_DATA_PTR_OFFSET,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalGet(3),
            Instruction::LocalGet(8),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalSet(4),
            // box_ptr = malloc(12)
            Instruction::I32Const(12),
            Instruction::Call(malloc_idx),
            Instruction::LocalSet(5),
            // box_ptr[0] = elem_tag
            Instruction::LocalGet(5),
            Instruction::LocalGet(1),
            Instruction::I32Store(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            // Store the value: Number (tag 3) writes a full f64 at offset 4
            // (spanning bytes 4..12). Other tags write a single i32 at offset 4 and leave
            // offset 8 zero. The store path is selected by a runtime branch
            // on elem_tag because we do not know the type statically here.
            Instruction::LocalGet(1),
            Instruction::I32Const(3),
            Instruction::I32Eq,
            Instruction::I32Const(i64_elements as i32),
            Instruction::I32Or,
            Instruction::If(wasm_encoder::BlockType::Empty),
            // 8-byte case: an f64, or the full i64 of an integer
            Instruction::LocalGet(5),
            Instruction::LocalGet(4),
        ]);
        let element_load = MemArg {
            offset: 0,
            align: 3,
            memory_index: 0,
        };
        let payload_store = MemArg {
            offset: 4,
            align: 2,
            memory_index: 0,
        };
        if i64_elements {
            v.extend([
                Instruction::I64Load(element_load),
                Instruction::I64Store(payload_store),
            ]);
        } else {
            v.extend([
                Instruction::F64Load(element_load),
                Instruction::F64Store(payload_store),
            ]);
        }
        v.extend([
            Instruction::Else,
            // i32 case
            Instruction::LocalGet(5),
            Instruction::LocalGet(4),
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::I32Store(MemArg {
                offset: 4,
                align: 2,
                memory_index: 0,
            }),
            // Second payload word (BOXED_ANY_ABI §2): the sign extension of
            // an integer, so the 8 bytes hold the i64 value; 0 otherwise.
            Instruction::LocalGet(5),
            Instruction::LocalGet(1),
            Instruction::I32Const(JSON_TAG_INTEGER),
            Instruction::I32Eq,
            Instruction::If(wasm_encoder::BlockType::Result(wasm_encoder::ValType::I32)),
            Instruction::LocalGet(5),
            Instruction::I32Load(MemArg {
                offset: 4,
                align: 2,
                memory_index: 0,
            }),
            Instruction::I32Const(31),
            Instruction::I32ShrS,
            Instruction::Else,
            Instruction::I32Const(0),
            Instruction::End,
            Instruction::I32Store(MemArg {
                offset: 8,
                align: 2,
                memory_index: 0,
            }),
            Instruction::End,
            // dest_slot_addr = json_array_ptr.data + i * 4
            Instruction::LocalGet(6),
            Instruction::I32Load(MemArg {
                offset: 8,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalGet(3),
            Instruction::I32Const(4),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalSet(7),
            // mem[dest_slot_addr] = box_ptr
            Instruction::LocalGet(7),
            Instruction::LocalGet(5),
            Instruction::I32Store(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            // i++
            Instruction::LocalGet(3),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(3),
            Instruction::Br(0),
            Instruction::End, // end loop
            Instruction::End, // end block
            Instruction::LocalGet(6),
        ]);

        v
    }

    /// Generate WASM body for `__json_from_cln_pairs(pairs_ptr: i32, val_tag: i32) -> i32`.
    ///
    /// Converts a native Clean pairs map (header `[count@0][cap@4][entries@8]`,
    /// entries `[key_ptr][val]` of 8 bytes at `entries`) into the JSON-object
    /// tree layout `[count:i32][key_ptr][boxed_val_ptr]…` of BOXED_ANY_ABI §3.3. Each value is wrapped in a fresh
    /// 12-byte boxed Any tagged with `val_tag`; the key string pointer is
    /// reused as-is (strings are immutable).
    fn generate_from_cln_pairs_instructions(&self, malloc_idx: u32) -> Vec<Instruction<'static>> {
        // Locals:
        //   0: pairs_ptr (param)
        //   1: val_tag (param)
        //   2: count
        //   3: i
        //   4: entry_addr (in clean pairs)
        //   5: key_ptr
        //   6: val_raw
        //   7: json_object_ptr (result)
        //   8: box_ptr (12-byte boxed Any per entry)
        //   9: dest_entry_addr (in json object)
        const PAIRS_ENTRIES_PTR_OFFSET: u64 = 8;
        const PAIRS_ENTRY_SIZE: u32 = 8;
        let mut v: Vec<Instruction<'static>> = Vec::new();

        // count = mem[pairs_ptr + 0]
        v.extend([
            Instruction::LocalGet(0),
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalSet(2),
        ]);

        // json_object_ptr = a `pairs<string, any>` of count entries
        v.extend(Self::new_container(malloc_idx, 2, 8, 7));

        // i = 0
        v.extend([
            Instruction::I32Const(0),
            Instruction::LocalSet(3),
            Instruction::Block(wasm_encoder::BlockType::Empty),
            Instruction::Loop(wasm_encoder::BlockType::Empty),
            // if i >= count: break
            Instruction::LocalGet(3),
            Instruction::LocalGet(2),
            Instruction::I32GeU,
            Instruction::BrIf(1),
            // entry_addr = pairs.entries + i * 8
            Instruction::LocalGet(0),
            Instruction::I32Load(MemArg {
                offset: PAIRS_ENTRIES_PTR_OFFSET,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalGet(3),
            Instruction::I32Const(PAIRS_ENTRY_SIZE as i32),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalSet(4),
            // key_ptr = mem[entry_addr + 0]
            Instruction::LocalGet(4),
            Instruction::I32Load(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalSet(5),
            // val_raw = mem[entry_addr + 4]
            Instruction::LocalGet(4),
            Instruction::I32Load(MemArg {
                offset: 4,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalSet(6),
            // box_ptr = malloc(12)
            Instruction::I32Const(12),
            Instruction::Call(malloc_idx),
            Instruction::LocalSet(8),
            // box_ptr[0] = val_tag
            Instruction::LocalGet(8),
            Instruction::LocalGet(1),
            Instruction::I32Store(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            // box_ptr[4] = val_raw  (pairs values are always i32 per spec —
            // pairs<K, number> is rejected by the typechecker because pairs
            // entries are only 4 bytes wide)
            Instruction::LocalGet(8),
            Instruction::LocalGet(6),
            Instruction::I32Store(MemArg {
                offset: 4,
                align: 2,
                memory_index: 0,
            }),
            // box_ptr[8] = second payload word (BOXED_ANY_ABI §2): the sign
            // extension of an integer, so the 8 bytes hold the i64 value;
            // 0 otherwise.
            Instruction::LocalGet(8),
            Instruction::LocalGet(1),
            Instruction::I32Const(JSON_TAG_INTEGER),
            Instruction::I32Eq,
            Instruction::If(wasm_encoder::BlockType::Result(wasm_encoder::ValType::I32)),
            Instruction::LocalGet(6),
            Instruction::I32Const(31),
            Instruction::I32ShrS,
            Instruction::Else,
            Instruction::I32Const(0),
            Instruction::End,
            Instruction::I32Store(MemArg {
                offset: 8,
                align: 2,
                memory_index: 0,
            }),
            // dest_entry_addr = json_object_ptr.entries + i * 8
            Instruction::LocalGet(7),
            Instruction::I32Load(MemArg {
                offset: 8,
                align: 2,
                memory_index: 0,
            }),
            Instruction::LocalGet(3),
            Instruction::I32Const(8),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalSet(9),
            // mem[dest_entry_addr + 0] = key_ptr
            Instruction::LocalGet(9),
            Instruction::LocalGet(5),
            Instruction::I32Store(MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            // mem[dest_entry_addr + 4] = box_ptr
            Instruction::LocalGet(9),
            Instruction::LocalGet(8),
            Instruction::I32Store(MemArg {
                offset: 4,
                align: 2,
                memory_index: 0,
            }),
            // i++
            Instruction::LocalGet(3),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(3),
            Instruction::Br(0),
            Instruction::End, // end loop
            Instruction::End, // end block
            Instruction::LocalGet(7),
        ]);

        v
    }

    /// Generate WASM body for `__json_try_decode_v2(raw: i32) -> i32`.
    ///
    /// Layout:
    ///   local 0: raw (param)
    ///   local 1: null_box_ptr (scratch)
    ///
    /// Semantics (Delivery 2 §D5): if raw != 0, return raw; else allocate a
    /// fresh 12-byte block, store tag=0 (Null) at offset 0, zero out offsets
    /// 4 and 8, and return the block pointer.
    fn generate_json_try_decode_v2_instructions(malloc_idx: u32) -> Vec<Instruction<'static>> {
        vec![
            // if raw != 0 → return raw
            Instruction::LocalGet(0),
            Instruction::If(wasm_encoder::BlockType::Empty),
            Instruction::LocalGet(0),
            Instruction::Return,
            Instruction::End,
            // null_box_ptr = malloc(12)
            Instruction::I32Const(12),
            Instruction::Call(malloc_idx),
            Instruction::LocalSet(1),
            // null_box_ptr[0] = 0 (AnyTypeTag::Null)
            Instruction::LocalGet(1),
            Instruction::I32Const(0),
            Instruction::I32Store(wasm_encoder::MemArg {
                offset: 0,
                align: 2,
                memory_index: 0,
            }),
            // null_box_ptr[4] = 0
            Instruction::LocalGet(1),
            Instruction::I32Const(0),
            Instruction::I32Store(wasm_encoder::MemArg {
                offset: 4,
                align: 2,
                memory_index: 0,
            }),
            // null_box_ptr[8] = 0
            Instruction::LocalGet(1),
            Instruction::I32Const(0),
            Instruction::I32Store(wasm_encoder::MemArg {
                offset: 8,
                align: 2,
                memory_index: 0,
            }),
            // return null_box_ptr
            Instruction::LocalGet(1),
        ]
    }

    /// Generate WASM body for `__json_from_cln_list_boxed(list_ptr: i32) -> i32`.
    ///
    /// The Clean list keeps its 4-byte elements at `data`; each one is a
    /// boxed-Any pointer and goes into the JSON array `[count][elem_ptr]…`
    /// unchanged, except that 0 becomes a null box (`__json_try_decode_v2`).
    fn generate_from_cln_list_boxed_instructions(
        malloc_idx: u32,
        null_or_box_idx: u32,
    ) -> Vec<Instruction<'static>> {
        let word = |offset: u64| MemArg {
            offset,
            align: 2,
            memory_index: 0,
        };
        let mut v = vec![
            // count = mem[list_ptr]
            Instruction::LocalGet(0),
            Instruction::I32Load(word(0)),
            Instruction::LocalSet(1),
        ];
        // json_array_ptr = a `list<any>` of count elements
        v.extend(Self::new_container(malloc_idx, 1, 4, 3));
        v.extend([
            // for i in 0..count
            Instruction::I32Const(0),
            Instruction::LocalSet(2),
            Instruction::Block(wasm_encoder::BlockType::Empty),
            Instruction::Loop(wasm_encoder::BlockType::Empty),
            Instruction::LocalGet(2),
            Instruction::LocalGet(1),
            Instruction::I32GeU,
            Instruction::BrIf(1),
            // json_array_ptr.data[i] = box_or_null(list.data[i])
            Instruction::LocalGet(3),
            Instruction::I32Load(word(8)),
            Instruction::LocalGet(2),
            Instruction::I32Const(4),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalGet(0),
            Instruction::I32Load(word(8)),
            Instruction::LocalGet(2),
            Instruction::I32Const(4),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::I32Load(word(0)),
            Instruction::Call(null_or_box_idx),
            Instruction::I32Store(word(0)),
            Instruction::LocalGet(2),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(2),
            Instruction::Br(0),
            Instruction::End,
            Instruction::End,
            Instruction::LocalGet(3),
        ]);
        v
    }

    /// Generate WASM body for `__json_to_cln_list(any_ptr: i32) -> i32`:
    /// the `list<any>` an `any` holding a list keeps as its payload.
    ///
    /// Locals: 0 any_ptr (param), 1..4 unused.
    fn generate_json_to_cln_list_instructions(
        _list_allocate_idx: u32,
        err_raise_code_idx: u32,
        run021: u32,
        not_a_list_message: u32,
    ) -> Vec<Instruction<'static>> {
        use wasm_encoder::BlockType;
        let word = |offset: u64| MemArg {
            offset,
            align: 2,
            memory_index: 0,
        };
        vec![
            // A null pointer or a null box is a null list.
            Instruction::LocalGet(0),
            Instruction::I32Eqz,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(0),
            Instruction::I32Load(word(0)),
            Instruction::I32Eqz,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            // Any other non-array value raises.
            Instruction::LocalGet(0),
            Instruction::I32Load(word(0)),
            Instruction::I32Const(JSON_TAG_ARRAY),
            Instruction::I32Ne,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(not_a_list_message as i32),
            Instruction::I32Const(run021 as i32),
            Instruction::Call(err_raise_code_idx),
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            // The payload is the `list<any>` itself (TYP-14): shared, not
            // copied.
            Instruction::LocalGet(0),
            Instruction::I32Load(word(4)),
        ]
    }

    /// Generate WASM body for `__any_iterable(any_ptr: i32) -> i32`.
    ///
    /// Locals: 0 any_ptr (param), 1 str_ptr, 2 count, 3 list_ptr, 4 i,
    /// 5 box_ptr.
    fn generate_any_iterable_instructions(
        json_to_cln_list_idx: u32,
        char_at_idx: u32,
        list_allocate_idx: u32,
        malloc_idx: u32,
    ) -> Vec<Instruction<'static>> {
        use wasm_encoder::BlockType;
        let word = |offset: u64| MemArg {
            offset,
            align: 2,
            memory_index: 0,
        };
        vec![
            // Not a string: the `list<any>` of a JSON array (or its error).
            Instruction::LocalGet(0),
            Instruction::I32Eqz,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(0),
            Instruction::Call(json_to_cln_list_idx),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(0),
            Instruction::I32Load(word(0)),
            Instruction::I32Const(JSON_TAG_STRING),
            Instruction::I32Ne,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(0),
            Instruction::Call(json_to_cln_list_idx),
            Instruction::Return,
            Instruction::End,
            // str = any_ptr[4]; count = str.length
            Instruction::LocalGet(0),
            Instruction::I32Load(word(4)),
            Instruction::LocalTee(1),
            Instruction::I32Load(word(0)),
            Instruction::LocalSet(2),
            // list = list.allocate(count); list.size = count
            Instruction::LocalGet(2),
            Instruction::Call(list_allocate_idx),
            Instruction::LocalTee(3),
            Instruction::LocalGet(2),
            Instruction::I32Store(word(0)),
            // for i in 0..count: list.data[i] = box(string, charAt(str, i))
            Instruction::I32Const(0),
            Instruction::LocalSet(4),
            Instruction::Block(BlockType::Empty),
            Instruction::Loop(BlockType::Empty),
            Instruction::LocalGet(4),
            Instruction::LocalGet(2),
            Instruction::I32GeU,
            Instruction::BrIf(1),
            Instruction::I32Const(12),
            Instruction::Call(malloc_idx),
            Instruction::LocalTee(5),
            Instruction::I32Const(JSON_TAG_STRING),
            Instruction::I32Store(word(0)),
            Instruction::LocalGet(5),
            Instruction::LocalGet(1),
            Instruction::LocalGet(4),
            Instruction::Call(char_at_idx),
            Instruction::I32Store(word(4)),
            Instruction::LocalGet(5),
            Instruction::I32Const(0),
            Instruction::I32Store(word(8)),
            Instruction::LocalGet(3),
            Instruction::I32Load(word(8)),
            Instruction::LocalGet(4),
            Instruction::I32Const(4),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalGet(5),
            Instruction::I32Store(word(0)),
            Instruction::LocalGet(4),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(4),
            Instruction::Br(0),
            Instruction::End,
            Instruction::End,
            Instruction::LocalGet(3),
        ]
    }

    /// Generate WASM body for `__any_length(any_ptr: i32) -> i32`.
    ///
    /// Locals: 0 any_ptr (param), 1 tag. A string, array and object payload
    /// each point at a structure whose first word is its length or count.
    fn generate_any_length_instructions(
        err_raise_idx: u32,
        no_length_message: u32,
    ) -> Vec<Instruction<'static>> {
        use wasm_encoder::BlockType;
        let word = |offset: u64| MemArg {
            offset,
            align: 2,
            memory_index: 0,
        };
        vec![
            // A null pointer or a null box has length 0.
            Instruction::LocalGet(0),
            Instruction::I32Eqz,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(0),
            Instruction::I32Load(word(0)),
            Instruction::LocalTee(1),
            Instruction::I32Eqz,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            // string, array, object: the first word of the payload.
            Instruction::LocalGet(1),
            Instruction::I32Const(JSON_TAG_STRING),
            Instruction::I32GeU,
            Instruction::LocalGet(1),
            Instruction::I32Const(JSON_TAG_OBJECT),
            Instruction::I32LeU,
            Instruction::I32And,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(0),
            Instruction::I32Load(word(4)),
            Instruction::I32Load(word(0)),
            Instruction::Return,
            Instruction::End,
            // integer, boolean, number: no length.
            Instruction::I32Const(no_length_message as i32),
            Instruction::Call(err_raise_idx),
            Instruction::I32Const(0),
        ]
    }

    /// `__any_kind(any_ptr)`. Locals: 0 any_ptr, 1 tag, 2 payload.
    fn generate_any_kind_instructions() -> Vec<Instruction<'static>> {
        use crate::mir::mir_types::{CLASS_HEADER_MARK, CLASS_HEADER_MARK_MASK};
        use wasm_encoder::BlockType;
        let word = |offset: u64| MemArg {
            offset,
            align: 2,
            memory_index: 0,
        };
        vec![
            // A null pointer is none.
            Instruction::LocalGet(0),
            Instruction::I32Eqz,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(ANY_KIND_NONE),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(0),
            Instruction::I32Load(word(0)),
            Instruction::LocalTee(1),
            Instruction::I32Const(JSON_TAG_OBJECT),
            Instruction::I32Eq,
            Instruction::If(BlockType::Empty),
            // An object whose payload starts with an object header is a
            // class instance (MEMORY_MODEL.md "Class instance").
            Instruction::LocalGet(0),
            Instruction::I32Load(word(4)),
            Instruction::LocalTee(2),
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(2),
            Instruction::I32Load(word(0)),
            Instruction::I32Const(CLASS_HEADER_MARK_MASK as i32),
            Instruction::I32And,
            Instruction::I32Const(CLASS_HEADER_MARK as i32),
            Instruction::I32Eq,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(2),
            Instruction::I32Load(word(0)),
            Instruction::I32Const(0xFFFF),
            Instruction::I32And,
            Instruction::I32Const(ANY_KIND_INSTANCE),
            Instruction::I32Or,
            Instruction::Return,
            Instruction::End,
            Instruction::End,
            Instruction::End,
            Instruction::LocalGet(1),
        ]
    }

    /// `__any_is(any_ptr, kind)`. Locals: 0 any_ptr, 1 kind, 2 actual kind,
    /// 3 number.
    fn generate_any_is_instructions(any_kind_index: u32) -> Vec<Instruction<'static>> {
        use wasm_encoder::BlockType;
        let payload = MemArg {
            offset: 4,
            align: 2,
            memory_index: 0,
        };
        vec![
            Instruction::LocalGet(0),
            Instruction::Call(any_kind_index),
            Instruction::LocalSet(2),
            // integer: an integer (the payload is the full i64; plain
            // `integer` is 64-bit, decision 2.9), or a whole number in the
            // `integer` range.
            Instruction::LocalGet(1),
            Instruction::I32Const(ANY_KIND_INTEGER),
            Instruction::I32Eq,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(2),
            Instruction::I32Const(ANY_KIND_INTEGER),
            Instruction::I32Eq,
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(1),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(2),
            Instruction::I32Const(ANY_KIND_NUMBER),
            Instruction::I32Eq,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(0),
            Instruction::F64Load(payload),
            Instruction::LocalTee(3),
            Instruction::LocalGet(3),
            Instruction::F64Trunc,
            Instruction::F64Eq,
            Instruction::LocalGet(3),
            Instruction::F64Const(i64::MIN as f64),
            Instruction::F64Ge,
            Instruction::I32And,
            // 2^63 itself is outside the range
            Instruction::LocalGet(3),
            Instruction::F64Const(9_223_372_036_854_775_808.0),
            Instruction::F64Lt,
            Instruction::I32And,
            Instruction::Return,
            Instruction::End,
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            // number: a number or an integer.
            Instruction::LocalGet(1),
            Instruction::I32Const(ANY_KIND_NUMBER),
            Instruction::I32Eq,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(2),
            Instruction::I32Const(ANY_KIND_NUMBER),
            Instruction::I32Eq,
            Instruction::LocalGet(2),
            Instruction::I32Const(ANY_KIND_INTEGER),
            Instruction::I32Eq,
            Instruction::I32Or,
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(2),
            Instruction::LocalGet(1),
            Instruction::I32Eq,
        ]
    }

    /// `__any_deep_equal(a, b)`. Locals: 0 a, 1 b, 2 ka, 3 kb, 4 pa, 5 pb,
    /// 6 n, 7 i, 8 j, 9 found.
    fn generate_any_deep_equal_instructions(
        self_index: u32,
        any_kind_index: u32,
        str_eq_index: u32,
    ) -> Vec<Instruction<'static>> {
        use wasm_encoder::BlockType;
        use Instruction::*;
        let at = |offset: u64| MemArg {
            offset,
            align: 2,
            memory_index: 0,
        };
        let (a, b, ka, kb, pa, pb, n, i, j, found) = (0, 1, 2, 3, 4, 5, 6, 7, 8, 9);
        // `if <kind a> == x && <kind b> == y`
        let kinds_are = |x: i32, y: i32| {
            vec![
                LocalGet(ka),
                I32Const(x),
                I32Eq,
                LocalGet(kb),
                I32Const(y),
                I32Eq,
                I32And,
            ]
        };
        let return_if_kind = |k: i32, body: Vec<Instruction<'static>>| {
            let mut code = vec![LocalGet(ka), I32Const(k), I32Eq, If(BlockType::Empty)];
            code.extend(body);
            code.extend([Return, End]);
            code
        };
        let mut code = vec![
            LocalGet(a),
            Call(any_kind_index),
            LocalSet(ka),
            LocalGet(b),
            Call(any_kind_index),
            LocalSet(kb),
        ];
        // An integer and a number compare by value.
        code.extend(kinds_are(ANY_KIND_INTEGER, ANY_KIND_NUMBER));
        code.extend([
            If(BlockType::Empty),
            LocalGet(a),
            I64Load(at(4)),
            F64ConvertI64S,
            LocalGet(b),
            F64Load(at(4)),
            F64Eq,
            Return,
            End,
        ]);
        code.extend(kinds_are(ANY_KIND_NUMBER, ANY_KIND_INTEGER));
        code.extend([
            If(BlockType::Empty),
            LocalGet(a),
            F64Load(at(4)),
            LocalGet(b),
            I64Load(at(4)),
            F64ConvertI64S,
            F64Eq,
            Return,
            End,
            // Different kinds (or different classes) are not equal.
            LocalGet(ka),
            LocalGet(kb),
            I32Ne,
            If(BlockType::Empty),
            I32Const(0),
            Return,
            End,
        ]);
        code.extend(return_if_kind(ANY_KIND_NONE, vec![I32Const(1)]));
        code.extend(return_if_kind(
            ANY_KIND_INTEGER,
            vec![
                LocalGet(a),
                I64Load(at(4)),
                LocalGet(b),
                I64Load(at(4)),
                I64Eq,
            ],
        ));
        code.extend(return_if_kind(
            ANY_KIND_BOOLEAN,
            vec![
                LocalGet(a),
                I32Load(at(4)),
                LocalGet(b),
                I32Load(at(4)),
                I32Eq,
            ],
        ));
        code.extend(return_if_kind(
            ANY_KIND_NUMBER,
            vec![
                LocalGet(a),
                F64Load(at(4)),
                LocalGet(b),
                F64Load(at(4)),
                F64Eq,
            ],
        ));
        code.extend(return_if_kind(
            ANY_KIND_STRING,
            vec![
                LocalGet(a),
                I32Load(at(4)),
                LocalGet(b),
                I32Load(at(4)),
                Call(str_eq_index),
            ],
        ));
        code.extend([
            LocalGet(a),
            I32Load(at(4)),
            LocalSet(pa),
            LocalGet(b),
            I32Load(at(4)),
            LocalSet(pb),
            // The same container, or the same class instance: equal; two
            // different instances are not (identity).
            LocalGet(pa),
            LocalGet(pb),
            I32Eq,
            If(BlockType::Empty),
            I32Const(1),
            Return,
            End,
            LocalGet(ka),
            I32Const(ANY_KIND_INSTANCE),
            I32And,
            LocalGet(pa),
            I32Eqz,
            I32Or,
            LocalGet(pb),
            I32Eqz,
            I32Or,
            If(BlockType::Empty),
            I32Const(0),
            Return,
            End,
            // Lists and objects: the same count first.
            LocalGet(pa),
            I32Load(at(0)),
            LocalTee(n),
            LocalGet(pb),
            I32Load(at(0)),
            I32Ne,
            If(BlockType::Empty),
            I32Const(0),
            Return,
            End,
            I32Const(0),
            LocalSet(i),
            // Then the slots: `data` of a list, `entries` of a pairs map.
            LocalGet(pa),
            I32Load(at(8)),
            LocalSet(pa),
            LocalGet(pb),
            I32Load(at(8)),
            LocalSet(pb),
        ]);
        // A list: element i against element i.
        code.extend([
            LocalGet(ka),
            I32Const(ANY_KIND_LIST),
            I32Eq,
            If(BlockType::Empty),
            Block(BlockType::Empty),
            Loop(BlockType::Empty),
            LocalGet(i),
            LocalGet(n),
            I32GeS,
            BrIf(1),
            LocalGet(pa),
            LocalGet(i),
            I32Const(4),
            I32Mul,
            I32Add,
            I32Load(at(0)),
            LocalGet(pb),
            LocalGet(i),
            I32Const(4),
            I32Mul,
            I32Add,
            I32Load(at(0)),
            Call(self_index),
            I32Eqz,
            If(BlockType::Empty),
            I32Const(0),
            Return,
            End,
            LocalGet(i),
            I32Const(1),
            I32Add,
            LocalSet(i),
            Br(0),
            End,
            End,
            I32Const(1),
            Return,
            End,
        ]);
        // An object: every key of a, with an equal value under the same key
        // of b (the counts are equal and keys are unique, so the key sets
        // are the same).
        code.extend([
            Block(BlockType::Empty),
            Loop(BlockType::Empty),
            LocalGet(i),
            LocalGet(n),
            I32GeS,
            BrIf(1),
            I32Const(0),
            LocalSet(found),
            I32Const(0),
            LocalSet(j),
            Block(BlockType::Empty),
            Loop(BlockType::Empty),
            LocalGet(j),
            LocalGet(n),
            I32GeS,
            BrIf(1),
            // key a[i] == key b[j]
            LocalGet(pa),
            LocalGet(i),
            I32Const(8),
            I32Mul,
            I32Add,
            I32Load(at(0)),
            LocalGet(pb),
            LocalGet(j),
            I32Const(8),
            I32Mul,
            I32Add,
            I32Load(at(0)),
            Call(str_eq_index),
            If(BlockType::Empty),
            LocalGet(pa),
            LocalGet(i),
            I32Const(8),
            I32Mul,
            I32Add,
            I32Load(at(4)),
            LocalGet(pb),
            LocalGet(j),
            I32Const(8),
            I32Mul,
            I32Add,
            I32Load(at(4)),
            Call(self_index),
            I32Eqz,
            If(BlockType::Empty),
            I32Const(0),
            Return,
            End,
            I32Const(1),
            LocalSet(found),
            Br(2),
            End,
            LocalGet(j),
            I32Const(1),
            I32Add,
            LocalSet(j),
            Br(0),
            End,
            End,
            LocalGet(found),
            I32Eqz,
            If(BlockType::Empty),
            I32Const(0),
            Return,
            End,
            LocalGet(i),
            I32Const(1),
            I32Add,
            LocalSet(i),
            Br(0),
            End,
            End,
            I32Const(1),
        ]);
        code
    }

    /// Generate WASM body for `__json_decode_v2_or_raise(raw: i32) -> i32`.
    ///
    /// A result > 0 is the decoded value. Otherwise the host returned the
    /// failure's code negated (`-6` ... `-10`, BOXED_ANY_ABI §6), or `0`
    /// from a host that gives no code: raise the failure with its
    /// `error.code` (RUN006 ... RUN010; 0 and unknown values are RUN006).
    fn generate_json_decode_or_raise_instructions(
        err_raise_code_idx: u32,
        failures: &[(i32, u32, u32)],
    ) -> Vec<Instruction<'static>> {
        use wasm_encoder::BlockType;
        let mut code = vec![
            Instruction::LocalGet(0),
            Instruction::I32Const(0),
            Instruction::I32GtS,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(0),
            Instruction::Return,
            Instruction::End,
        ];
        for (number, code_text, message) in failures {
            code.extend([
                Instruction::I32Const(0),
                Instruction::LocalGet(0),
                Instruction::I32Sub,
                Instruction::I32Const(*number),
                Instruction::I32Eq,
                Instruction::If(BlockType::Empty),
                Instruction::I32Const(*message as i32),
                Instruction::I32Const(*code_text as i32),
                Instruction::Call(err_raise_code_idx),
                Instruction::I32Const(0),
                Instruction::Return,
                Instruction::End,
            ]);
        }
        let (_, generic_code, generic_message) = failures[0];
        code.extend([
            Instruction::I32Const(generic_message as i32),
            Instruction::I32Const(generic_code as i32),
            Instruction::Call(err_raise_code_idx),
            Instruction::I32Const(0),
        ]);
        code
    }

    /// The check after `_json_encode_v2` / `_json_encode_pretty_v2`.
    ///
    /// Layout:
    ///   local 0: raw (param)
    ///
    /// If raw != 0, return raw; else raise `message` (`__err_raise`, no
    /// code), which an `onError` handler catches; outside every handler it
    /// stops the program.
    fn generate_json_decode_v2_or_raise_instructions(
        err_raise_idx: u32,
        parse_failure_message: u32,
    ) -> Vec<Instruction<'static>> {
        vec![
            // if raw == 0 → raise
            Instruction::LocalGet(0),
            Instruction::I32Eqz,
            Instruction::If(wasm_encoder::BlockType::Empty),
            Instruction::I32Const(parse_failure_message as i32),
            Instruction::Call(err_raise_idx),
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            // return raw
            Instruction::LocalGet(0),
        ]
    }
}

/// The body of [`CLN_TO_ANY`].
///
/// Locals: 0 value, 1 descriptor, 2 position (parameters); 3 code, 4 box,
/// 5 count, 6 i, 7 tree (the JSON array or object), 8 element code,
/// 9 element address, 10 element stride, 11 element argument, 12 entry.
struct ClnToAnyRuntime {
    self_index: u32,
    malloc: u32,
}

impl ClnToAnyRuntime {
    const VALUE: u32 = 0;
    const DESCRIPTOR: u32 = 1;
    const POSITION: u32 = 2;
    const CODE: u32 = 3;
    const BOX: u32 = 4;
    const COUNT: u32 = 5;
    const I: u32 = 6;
    const TREE: u32 = 7;
    const ELEMENT_CODE: u32 = 8;
    const ADDRESS: u32 = 9;
    const STRIDE: u32 = 10;
    const ARGUMENT: u32 = 11;
    const ENTRY: u32 = 12;

    /// Offset of the header word holding the address of a pairs map's entries.
    const PAIRS_ENTRIES_PTR_OFFSET: u64 = 8;

    fn word(offset: u64) -> MemArg {
        AnyConvertRuntime::word(offset)
    }

    /// An 8-byte access at `offset` of an address that is only 4-aligned.
    fn unaligned_double(offset: u64) -> MemArg {
        MemArg {
            offset,
            align: 2,
            memory_index: 0,
        }
    }

    /// The descriptor code at `position + offset` into local `into`.
    fn load_code(offset: u64, into: u32) -> Vec<Instruction<'static>> {
        vec![
            Instruction::LocalGet(Self::DESCRIPTOR),
            Instruction::LocalGet(Self::POSITION),
            Instruction::I32Add,
            Instruction::I32Load8U(MemArg {
                offset: 4 + offset,
                align: 0,
                memory_index: 0,
            }),
            Instruction::LocalSet(into),
        ]
    }

    /// Return a new box with `tag`; `payload` stores bytes 4..12 of the box
    /// in local BOX.
    fn boxed(&self, tag: i32, payload: Vec<Instruction<'static>>) -> Vec<Instruction<'static>> {
        let mut v = vec![
            Instruction::I32Const(12),
            Instruction::Call(self.malloc),
            Instruction::LocalSet(Self::BOX),
            Instruction::LocalGet(Self::BOX),
            Instruction::I32Const(tag),
            Instruction::I32Store(Self::word(0)),
        ];
        v.extend(payload);
        v.extend([Instruction::LocalGet(Self::BOX), Instruction::Return]);
        v
    }

    /// A box whose payload is the i32 `value` and a zero high word.
    fn boxed_word(&self, tag: i32) -> Vec<Instruction<'static>> {
        self.boxed(
            tag,
            vec![
                Instruction::LocalGet(Self::BOX),
                Instruction::LocalGet(Self::VALUE),
                Instruction::I32Store(Self::word(4)),
                Instruction::LocalGet(Self::BOX),
                Instruction::I32Const(0),
                Instruction::I32Store(Self::word(8)),
            ],
        )
    }

    /// `if value == 0 { return a null box }`.
    fn null_when_zero(&self) -> Vec<Instruction<'static>> {
        let mut v = vec![
            Instruction::LocalGet(Self::VALUE),
            Instruction::I32Eqz,
            Instruction::If(wasm_encoder::BlockType::Empty),
        ];
        v.extend(self.boxed(
            JSON_TAG_NULL,
            vec![
                Instruction::LocalGet(Self::BOX),
                Instruction::I64Const(0),
                Instruction::I64Store(Self::unaligned_double(4)),
            ],
        ));
        v.push(Instruction::End);
        v
    }

    /// The loop over `count` elements: `body` runs with local I as index.
    fn each(body: Vec<Instruction<'static>>) -> Vec<Instruction<'static>> {
        use wasm_encoder::BlockType;
        let mut v = vec![
            Instruction::I32Const(0),
            Instruction::LocalSet(Self::I),
            Instruction::Block(BlockType::Empty),
            Instruction::Loop(BlockType::Empty),
            Instruction::LocalGet(Self::I),
            Instruction::LocalGet(Self::COUNT),
            Instruction::I32GeS,
            Instruction::BrIf(1),
        ];
        v.extend(body);
        v.extend([
            Instruction::LocalGet(Self::I),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(Self::I),
            Instruction::Br(0),
            Instruction::End,
            Instruction::End,
        ]);
        v
    }

    /// `__cln_to_any(argument, descriptor, position + 1)`.
    fn convert_element(&self) -> Vec<Instruction<'static>> {
        vec![
            Instruction::LocalGet(Self::ARGUMENT),
            Instruction::LocalGet(Self::DESCRIPTOR),
            Instruction::LocalGet(Self::POSITION),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::Call(self.self_index),
        ]
    }

    /// Allocate the `list<any>` (`slot_size` 4) or `pairs<string, any>`
    /// (`slot_size` 8) of `count` slots into local TREE
    /// (`JsonClass::new_container`).
    fn allocate_tree(&self, slot_size: i32) -> Vec<Instruction<'static>> {
        JsonClass::new_container(self.malloc, Self::COUNT, slot_size, Self::TREE)
    }

    /// Box the tree in local TREE with `tag` and return it.
    fn boxed_tree(&self, tag: i32) -> Vec<Instruction<'static>> {
        self.boxed(
            tag,
            vec![
                Instruction::LocalGet(Self::BOX),
                Instruction::LocalGet(Self::TREE),
                Instruction::I32Store(Self::word(4)),
                Instruction::LocalGet(Self::BOX),
                Instruction::I32Const(0),
                Instruction::I32Store(Self::word(8)),
            ],
        )
    }

    fn list(&self) -> Vec<Instruction<'static>> {
        use any_descriptor::*;
        let mut v = self.null_when_zero();
        v.extend(Self::load_code(1, Self::ELEMENT_CODE));
        // 8-byte elements are passed by address.
        v.extend([
            Instruction::LocalGet(Self::ELEMENT_CODE),
            Instruction::I32Const(NUMBER as i32),
            Instruction::I32Eq,
            Instruction::LocalGet(Self::ELEMENT_CODE),
            Instruction::I32Const(INTEGER_64 as i32),
            Instruction::I32Eq,
            Instruction::I32Or,
            Instruction::LocalGet(Self::ELEMENT_CODE),
            Instruction::I32Const(UNSIGNED_64 as i32),
            Instruction::I32Eq,
            Instruction::I32Or,
            Instruction::If(wasm_encoder::BlockType::Result(wasm_encoder::ValType::I32)),
            Instruction::I32Const(8),
            Instruction::Else,
            Instruction::I32Const(4),
            Instruction::End,
            Instruction::LocalSet(Self::STRIDE),
            Instruction::LocalGet(Self::VALUE),
            Instruction::I32Load(Self::word(0)),
            Instruction::LocalSet(Self::COUNT),
        ]);
        v.extend(self.allocate_tree(4));
        let mut body = vec![
            // address = list.data + i * stride
            Instruction::LocalGet(Self::VALUE),
            Instruction::I32Load(Self::word(
                crate::codegen::native_stdlib::LIST_DATA_PTR_OFFSET as u64,
            )),
            Instruction::LocalGet(Self::I),
            Instruction::LocalGet(Self::STRIDE),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalTee(Self::ADDRESS),
            // argument = stride == 8 ? address : mem[address]
            Instruction::LocalGet(Self::ADDRESS),
            Instruction::I32Load(Self::word(0)),
            Instruction::LocalGet(Self::STRIDE),
            Instruction::I32Const(8),
            Instruction::I32Eq,
            Instruction::Select,
            Instruction::LocalSet(Self::ARGUMENT),
            // tree.data[i] = element box
            Instruction::LocalGet(Self::TREE),
            Instruction::I32Load(Self::word(8)),
            Instruction::LocalGet(Self::I),
            Instruction::I32Const(4),
            Instruction::I32Mul,
            Instruction::I32Add,
        ];
        body.extend(self.convert_element());
        body.push(Instruction::I32Store(Self::word(0)));
        v.extend(Self::each(body));
        v.extend(self.boxed_tree(JSON_TAG_ARRAY));
        v
    }

    fn pairs(&self) -> Vec<Instruction<'static>> {
        let mut v = self.null_when_zero();
        v.extend([
            Instruction::LocalGet(Self::VALUE),
            Instruction::I32Load(Self::word(0)),
            Instruction::LocalSet(Self::COUNT),
        ]);
        v.extend(self.allocate_tree(8));
        let mut body = vec![
            // entry = pairs.entries + i * 8: [key_ptr][value]
            Instruction::LocalGet(Self::VALUE),
            Instruction::I32Load(Self::word(Self::PAIRS_ENTRIES_PTR_OFFSET)),
            Instruction::LocalGet(Self::I),
            Instruction::I32Const(8),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalTee(Self::ENTRY),
            Instruction::I32Load(Self::word(4)),
            Instruction::LocalSet(Self::ARGUMENT),
            // slot = tree.entries + i * 8: [key_ptr][boxed value]
            Instruction::LocalGet(Self::TREE),
            Instruction::I32Load(Self::word(8)),
            Instruction::LocalGet(Self::I),
            Instruction::I32Const(8),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalTee(Self::ADDRESS),
            Instruction::LocalGet(Self::ENTRY),
            Instruction::I32Load(Self::word(0)),
            Instruction::I32Store(Self::word(0)),
            Instruction::LocalGet(Self::ADDRESS),
        ];
        body.extend(self.convert_element());
        body.push(Instruction::I32Store(Self::word(4)));
        v.extend(Self::each(body));
        v.extend(self.boxed_tree(JSON_TAG_OBJECT));
        v
    }

    fn instructions(&self) -> Vec<Instruction<'static>> {
        use any_descriptor::*;
        let when = AnyConvertRuntime::when_code;
        let mut v = Self::load_code(0, Self::CODE);
        // `any`: the box itself (0 is null).
        let mut any = self.null_when_zero();
        any.extend([Instruction::LocalGet(Self::VALUE), Instruction::Return]);
        // An optional primitive is its box, as an `any` is.
        for code in OPTIONALS {
            v.extend(when(Self::CODE, code, any.clone()));
        }
        v.extend(when(Self::CODE, ANY, any));
        // integer: the i64 sign extension of the value.
        v.extend(when(
            Self::CODE,
            INTEGER,
            self.boxed(
                JSON_TAG_INTEGER,
                vec![
                    Instruction::LocalGet(Self::BOX),
                    Instruction::LocalGet(Self::VALUE),
                    Instruction::I64ExtendI32S,
                    Instruction::I64Store(Self::unaligned_double(4)),
                ],
            ),
        ));
        // integer:64 (by address): the exact value.
        let mut integer_64 = self.null_when_zero();
        integer_64.extend(self.boxed(
            JSON_TAG_INTEGER,
            vec![
                Instruction::LocalGet(Self::BOX),
                Instruction::LocalGet(Self::VALUE),
                Instruction::I64Load(Self::unaligned_double(0)),
                Instruction::I64Store(Self::unaligned_double(4)),
            ],
        ));
        v.extend(when(Self::CODE, INTEGER_64, integer_64));
        // integer:32u: the i64 zero extension of the value.
        v.extend(when(
            Self::CODE,
            UNSIGNED_32,
            self.boxed(
                JSON_TAG_INTEGER,
                vec![
                    Instruction::LocalGet(Self::BOX),
                    Instruction::LocalGet(Self::VALUE),
                    Instruction::I64ExtendI32U,
                    Instruction::I64Store(Self::unaligned_double(4)),
                ],
            ),
        ));
        // integer:64u (by address): an integer box up to i64::MAX, above it
        // the number it is.
        let mut unsigned_64 = self.null_when_zero();
        unsigned_64.extend([
            Instruction::LocalGet(Self::VALUE),
            Instruction::I64Load(Self::unaligned_double(0)),
            Instruction::I64Const(0),
            Instruction::I64GeS,
            Instruction::If(wasm_encoder::BlockType::Empty),
        ]);
        unsigned_64.extend(self.boxed(
            JSON_TAG_INTEGER,
            vec![
                Instruction::LocalGet(Self::BOX),
                Instruction::LocalGet(Self::VALUE),
                Instruction::I64Load(Self::unaligned_double(0)),
                Instruction::I64Store(Self::unaligned_double(4)),
            ],
        ));
        unsigned_64.push(Instruction::End);
        unsigned_64.extend(self.boxed(
            JSON_TAG_NUMBER,
            vec![
                Instruction::LocalGet(Self::BOX),
                Instruction::LocalGet(Self::VALUE),
                Instruction::I64Load(Self::unaligned_double(0)),
                Instruction::F64ConvertI64U,
                Instruction::F64Store(Self::unaligned_double(4)),
            ],
        ));
        v.extend(when(Self::CODE, UNSIGNED_64, unsigned_64));
        // number (by address).
        let mut number = self.null_when_zero();
        number.extend(self.boxed(
            JSON_TAG_NUMBER,
            vec![
                Instruction::LocalGet(Self::BOX),
                Instruction::LocalGet(Self::VALUE),
                Instruction::F64Load(Self::unaligned_double(0)),
                Instruction::F64Store(Self::unaligned_double(4)),
            ],
        ));
        v.extend(when(Self::CODE, NUMBER, number));
        v.extend(when(Self::CODE, BOOLEAN, self.boxed_word(JSON_TAG_BOOLEAN)));
        let mut string = self.null_when_zero();
        string.extend(self.boxed_word(JSON_TAG_STRING));
        v.extend(when(Self::CODE, STRING, string));
        // A class instance is boxed as itself (tag 6, class_json.rs);
        // `json_value_of` turns it into its object at the JSON boundary.
        let mut instance = self.null_when_zero();
        instance.extend(self.boxed_word(JSON_TAG_OBJECT));
        v.extend(when(Self::CODE, INSTANCE, instance));
        v.extend(when(Self::CODE, LIST, self.list()));
        v.extend(when(Self::CODE, PAIRS, self.pairs()));
        // The descriptor is a compiler constant with no other code.
        v.push(Instruction::Unreachable);
        v
    }
}

/// What the body of [`ANY_CONVERT`] calls.
///
/// Locals: 0 any_ptr, 1 descriptor, 2 position (parameters); 3 code,
/// 4 tag, 5 payload, 6 count, 7 result, 8 i, 9 element code, 10 element,
/// 11 element tag, 12 slot address, 13 cell (a pairs entry's 8-byte value).
struct AnyConvertRuntime {
    self_index: u32,
    malloc: u32,
    list_allocate: u32,
    pairs_new: u32,
    pairs_set: u32,
    /// `__err_raise_code`, with the code RUN021 (`run021`).
    err_raise_code: u32,
    run021: u32,
    empty_string: u32,
    /// The error message of each descriptor code.
    messages: Vec<(u8, u32)>,
}

impl AnyConvertRuntime {
    const ANY: u32 = 0;
    const DESCRIPTOR: u32 = 1;
    const POSITION: u32 = 2;
    const CODE: u32 = 3;
    const TAG: u32 = 4;
    const PAYLOAD: u32 = 5;
    const COUNT: u32 = 6;
    const RESULT: u32 = 7;
    const I: u32 = 8;
    const ELEMENT_CODE: u32 = 9;
    const ELEMENT: u32 = 10;
    const ELEMENT_TAG: u32 = 11;
    const SLOT: u32 = 12;
    const CELL: u32 = 13;

    fn word(offset: u64) -> MemArg {
        MemArg {
            offset,
            align: 2,
            memory_index: 0,
        }
    }

    fn double(offset: u64) -> MemArg {
        MemArg {
            offset,
            align: 3,
            memory_index: 0,
        }
    }

    /// Raise the error of descriptor `code` and return 0.
    fn raise(&self, code: u8) -> Vec<Instruction<'static>> {
        let message = self
            .messages
            .iter()
            .find(|(c, _)| *c == code)
            .map(|(_, offset)| *offset)
            .expect("every descriptor code has a message");
        vec![
            Instruction::I32Const(message as i32),
            Instruction::I32Const(self.run021 as i32),
            Instruction::Call(self.err_raise_code),
            Instruction::I32Const(0),
            Instruction::Return,
        ]
    }

    /// `if <local> == code { body }`.
    fn when_code(
        local: u32,
        code: u8,
        body: Vec<Instruction<'static>>,
    ) -> Vec<Instruction<'static>> {
        let mut v = vec![
            Instruction::LocalGet(local),
            Instruction::I32Const(code as i32),
            Instruction::I32Eq,
            Instruction::If(wasm_encoder::BlockType::Empty),
        ];
        v.extend(body);
        v.push(Instruction::End);
        v
    }

    /// Return 0 when an error raised in a nested conversion is pending.
    fn return_if_raised() -> Vec<Instruction<'static>> {
        vec![
            Instruction::GlobalGet(crate::codegen::native_stdlib::ERROR_STATE_GLOBAL),
            Instruction::I32Const(1),
            Instruction::I32And,
            Instruction::If(wasm_encoder::BlockType::Empty),
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
        ]
    }

    /// Leave 1 when the payload is a class instance (its first word is an
    /// object header, class_json.rs).
    fn payload_is_instance() -> Vec<Instruction<'static>> {
        use crate::mir::mir_types::{CLASS_HEADER_MARK, CLASS_HEADER_MARK_MASK};
        vec![
            Instruction::LocalGet(Self::PAYLOAD),
            Instruction::I32Load(Self::word(0)),
            Instruction::I32Const(CLASS_HEADER_MARK_MASK as i32),
            Instruction::I32And,
            Instruction::I32Const(CLASS_HEADER_MARK as i32),
            Instruction::I32Eq,
        ]
    }

    /// `return any` (the box) when the tag is one of `tags`, otherwise raise.
    fn optional_scalar(&self, code: u8, tags: &[i32]) -> Vec<Instruction<'static>> {
        let mut body = Vec::new();
        for tag in tags {
            body.extend([
                Instruction::LocalGet(Self::TAG),
                Instruction::I32Const(*tag),
                Instruction::I32Eq,
                Instruction::If(wasm_encoder::BlockType::Empty),
                Instruction::LocalGet(Self::ANY),
                Instruction::Return,
                Instruction::End,
            ]);
        }
        body.extend(self.raise(code));
        Self::when_code(Self::CODE, code, body)
    }

    /// `return payload` when the tag is `tag`, otherwise raise.
    fn scalar(&self, code: u8, tag: i32) -> Vec<Instruction<'static>> {
        let mut body = vec![
            Instruction::LocalGet(Self::TAG),
            Instruction::I32Const(tag),
            Instruction::I32Eq,
            Instruction::If(wasm_encoder::BlockType::Empty),
            Instruction::LocalGet(Self::PAYLOAD),
            Instruction::Return,
            Instruction::End,
        ];
        body.extend(self.raise(code));
        Self::when_code(Self::CODE, code, body)
    }

    fn instructions(&self) -> Vec<Instruction<'static>> {
        use any_descriptor::*;
        use wasm_encoder::BlockType;
        let mut v = vec![
            // code = descriptor[4 + position]
            Instruction::LocalGet(Self::DESCRIPTOR),
            Instruction::LocalGet(Self::POSITION),
            Instruction::I32Add,
            Instruction::I32Load8U(MemArg {
                offset: 4,
                align: 0,
                memory_index: 0,
            }),
            Instruction::LocalSet(Self::CODE),
        ];
        // `any`: the box itself.
        v.extend(Self::when_code(
            Self::CODE,
            ANY,
            vec![Instruction::LocalGet(Self::ANY), Instruction::Return],
        ));
        // A null pointer reads as the null tag. Null converts to null ("" for
        // a string), as the scalar conversions give.
        v.extend([
            Instruction::LocalGet(Self::ANY),
            Instruction::I32Eqz,
            Instruction::If(BlockType::Result(wasm_encoder::ValType::I32)),
            Instruction::I32Const(JSON_TAG_NULL),
            Instruction::Else,
            Instruction::LocalGet(Self::ANY),
            Instruction::I32Load(Self::word(0)),
            Instruction::End,
            Instruction::LocalTee(Self::TAG),
            Instruction::I32Eqz,
            Instruction::If(BlockType::Empty),
        ]);
        v.extend(Self::when_code(
            Self::CODE,
            STRING,
            vec![
                Instruction::I32Const(self.empty_string as i32),
                Instruction::Return,
            ],
        ));
        v.extend([
            Instruction::I32Const(0),
            Instruction::Return,
            Instruction::End,
            Instruction::LocalGet(Self::ANY),
            Instruction::I32Load(Self::word(4)),
            Instruction::LocalSet(Self::PAYLOAD),
        ]);
        // The 4-byte scalars: the payload word of a value of that type. An
        // integer target takes the low word of the i64 (as `integer x =
        // value` does).
        v.extend(self.scalar(INTEGER, JSON_TAG_INTEGER));
        // integer:32u: an integer from 0 to 4294967295 (the full i64 is
        // read; a larger or negative value raises).
        let mut unsigned_32 = vec![
            Instruction::LocalGet(Self::TAG),
            Instruction::I32Const(JSON_TAG_INTEGER),
            Instruction::I32Eq,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(Self::ANY),
            Instruction::I64Load(Self::double(4)),
            Instruction::I64Const(u32::MAX as i64),
            Instruction::I64LeU,
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(Self::PAYLOAD),
            Instruction::Return,
            Instruction::End,
            Instruction::End,
        ];
        unsigned_32.extend(self.raise(UNSIGNED_32));
        v.extend(Self::when_code(Self::CODE, UNSIGNED_32, unsigned_32));
        v.extend(self.scalar(BOOLEAN, JSON_TAG_BOOLEAN));
        v.extend(self.scalar(STRING, JSON_TAG_STRING));
        // An optional primitive is the box of a value of its type (null
        // returned none above). A `number?` takes an integer box too: reading
        // it converts the integer.
        v.extend(self.optional_scalar(OPTIONAL_INTEGER, &[JSON_TAG_INTEGER]));
        v.extend(self.optional_scalar(OPTIONAL_INTEGER_64, &[JSON_TAG_INTEGER]));
        v.extend(self.optional_scalar(OPTIONAL_NUMBER, &[JSON_TAG_NUMBER, JSON_TAG_INTEGER]));
        v.extend(self.optional_scalar(OPTIONAL_BOOLEAN, &[JSON_TAG_BOOLEAN]));
        // A class instance (an object whose payload has an object header).
        let mut instance = vec![
            Instruction::LocalGet(Self::TAG),
            Instruction::I32Const(JSON_TAG_OBJECT),
            Instruction::I32Eq,
            Instruction::If(BlockType::Empty),
        ];
        instance.extend(Self::payload_is_instance());
        instance.extend([
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(Self::PAYLOAD),
            Instruction::Return,
            Instruction::End,
            Instruction::End,
        ]);
        instance.extend(self.raise(INSTANCE));
        v.extend(Self::when_code(Self::CODE, INSTANCE, instance));
        v.extend(self.list_conversion());
        v.extend(self.pairs_conversion());
        // The descriptor is a compiler constant: any other code is a
        // compiler bug.
        v.push(Instruction::Unreachable);
        v
    }

    /// `list<T>`: a JSON array, each element converted to `T`.
    fn list_conversion(&self) -> Vec<Instruction<'static>> {
        use any_descriptor::*;
        use wasm_encoder::BlockType;
        let mut body = vec![
            Instruction::LocalGet(Self::TAG),
            Instruction::I32Const(JSON_TAG_ARRAY),
            Instruction::I32Ne,
            Instruction::If(BlockType::Empty),
        ];
        body.extend(self.raise(LIST));
        body.extend([
            Instruction::End,
            // count = array[0]; element code = descriptor[5 + position]
            Instruction::LocalGet(Self::PAYLOAD),
            Instruction::I32Load(Self::word(0)),
            Instruction::LocalSet(Self::COUNT),
            Instruction::LocalGet(Self::DESCRIPTOR),
            Instruction::LocalGet(Self::POSITION),
            Instruction::I32Add,
            Instruction::I32Load8U(MemArg {
                offset: 5,
                align: 0,
                memory_index: 0,
            }),
            Instruction::LocalSet(Self::ELEMENT_CODE),
        ]);
        body.extend(Self::shared_when_any());
        body.extend([
            // The list keeps room for 8 elements at least, as a list literal
            // does, so `.add()` has space. Capacity counts 4-byte slots: a
            // `number` or `integer:64` element takes two.
            Instruction::LocalGet(Self::COUNT),
            Instruction::I32Const(8),
            Instruction::LocalGet(Self::COUNT),
            Instruction::I32Const(8),
            Instruction::I32GtU,
            Instruction::Select,
        ]);
        body.extend(Self::wide_element_test());
        body.extend([
            Instruction::If(BlockType::Result(wasm_encoder::ValType::I32)),
            Instruction::I32Const(2),
            Instruction::Else,
            Instruction::I32Const(1),
            Instruction::End,
            Instruction::I32Mul,
            Instruction::Call(self.list_allocate),
            Instruction::LocalTee(Self::RESULT),
            Instruction::LocalGet(Self::COUNT),
            Instruction::I32Store(Self::word(0)),
            Instruction::I32Const(0),
            Instruction::LocalSet(Self::I),
            Instruction::Block(BlockType::Empty),
            Instruction::Loop(BlockType::Empty),
            Instruction::LocalGet(Self::I),
            Instruction::LocalGet(Self::COUNT),
            Instruction::I32GeU,
            Instruction::BrIf(1),
            // element = array.data[i]
            Instruction::LocalGet(Self::PAYLOAD),
            Instruction::I32Load(Self::word(8)),
            Instruction::LocalGet(Self::I),
            Instruction::I32Const(4),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::I32Load(Self::word(0)),
            Instruction::LocalSet(Self::ELEMENT),
        ]);
        // An 8-byte element is converted here; any other through a nested
        // conversion of the element.
        body.extend(Self::wide_element_test());
        body.extend([Instruction::If(BlockType::Empty)]);
        body.extend(self.wide_element());
        body.extend([
            Instruction::Else,
            // slot = list.data + i*4
            Instruction::LocalGet(Self::RESULT),
            Instruction::I32Load(Self::word(
                crate::codegen::native_stdlib::LIST_DATA_PTR_OFFSET as u64,
            )),
            Instruction::LocalGet(Self::I),
            Instruction::I32Const(4),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalSet(Self::SLOT),
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::LocalGet(Self::DESCRIPTOR),
            Instruction::LocalGet(Self::POSITION),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::Call(self.self_index),
            Instruction::LocalSet(Self::ELEMENT),
        ]);
        body.extend(Self::return_if_raised());
        body.extend([
            Instruction::LocalGet(Self::SLOT),
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::I32Store(Self::word(0)),
            Instruction::End,
            Instruction::LocalGet(Self::I),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(Self::I),
            Instruction::Br(0),
            Instruction::End,
            Instruction::End,
            Instruction::LocalGet(Self::RESULT),
            Instruction::Return,
        ]);
        Self::when_code(Self::CODE, LIST, body)
    }

    /// A `list<any>` or `pairs<string, any>` is the payload itself
    /// (TYP-14): the collection the `any` holds, shared, not a copy.
    fn shared_when_any() -> Vec<Instruction<'static>> {
        vec![
            Instruction::LocalGet(Self::ELEMENT_CODE),
            Instruction::I32Const(any_descriptor::ANY as i32),
            Instruction::I32Eq,
            Instruction::If(wasm_encoder::BlockType::Empty),
            Instruction::LocalGet(Self::PAYLOAD),
            Instruction::Return,
            Instruction::End,
        ]
    }

    /// Leave 1 when the element code is `number` or `integer:64`.
    fn wide_element_test() -> Vec<Instruction<'static>> {
        vec![
            Instruction::LocalGet(Self::ELEMENT_CODE),
            Instruction::I32Const(any_descriptor::NUMBER as i32),
            Instruction::I32Eq,
            Instruction::LocalGet(Self::ELEMENT_CODE),
            Instruction::I32Const(any_descriptor::INTEGER_64 as i32),
            Instruction::I32Eq,
            Instruction::I32Or,
            Instruction::LocalGet(Self::ELEMENT_CODE),
            Instruction::I32Const(any_descriptor::UNSIGNED_64 as i32),
            Instruction::I32Eq,
            Instruction::I32Or,
        ]
    }

    /// Store element `i` (a `number` or `integer:64`) at `list.data + i*8`.
    /// A number element takes a number or an integer (widened); an
    /// `integer:64` element an integer; both take null as 0.
    fn wide_element(&self) -> Vec<Instruction<'static>> {
        let mut v = vec![
            // slot = list.data + i*8
            Instruction::LocalGet(Self::RESULT),
            Instruction::I32Load(Self::word(
                crate::codegen::native_stdlib::LIST_DATA_PTR_OFFSET as u64,
            )),
            Instruction::LocalGet(Self::I),
            Instruction::I32Const(8),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalSet(Self::SLOT),
        ];
        v.extend(self.wide_value(Self::SLOT, 0));
        v
    }

    /// Store the element in local ELEMENT as the `number` or `integer:64`
    /// of the element code at `local + offset`.
    fn wide_value(&self, local: u32, offset: u64) -> Vec<Instruction<'static>> {
        use any_descriptor::*;
        use wasm_encoder::BlockType;
        let mut v = vec![
            // element tag (a null pointer is null)
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::I32Eqz,
            Instruction::If(BlockType::Result(wasm_encoder::ValType::I32)),
            Instruction::I32Const(JSON_TAG_NULL),
            Instruction::Else,
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::I32Load(Self::word(0)),
            Instruction::End,
            Instruction::LocalSet(Self::ELEMENT_TAG),
        ];
        let tag_is = |tag: i32| {
            vec![
                Instruction::LocalGet(Self::ELEMENT_TAG),
                Instruction::I32Const(tag),
                Instruction::I32Eq,
            ]
        };
        // number
        let mut number = tag_is(JSON_TAG_NUMBER);
        number.extend([
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(local),
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::F64Load(Self::double(4)),
            Instruction::F64Store(Self::double(offset)),
            Instruction::Else,
        ]);
        number.extend(tag_is(JSON_TAG_INTEGER));
        number.extend([
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(local),
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::I64Load(Self::double(4)),
            Instruction::F64ConvertI64S,
            Instruction::F64Store(Self::double(offset)),
            Instruction::Else,
        ]);
        number.extend(tag_is(JSON_TAG_NULL));
        number.extend([
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(local),
            Instruction::F64Const(0.0),
            Instruction::F64Store(Self::double(offset)),
            Instruction::Else,
        ]);
        number.extend(self.raise(NUMBER));
        number.extend([Instruction::End, Instruction::End, Instruction::End]);
        v.extend(Self::when_code(Self::ELEMENT_CODE, NUMBER, number));
        // integer:64
        let mut wide_integer = tag_is(JSON_TAG_INTEGER);
        wide_integer.extend([
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(local),
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::I64Load(Self::double(4)),
            Instruction::I64Store(Self::double(offset)),
            Instruction::Else,
        ]);
        wide_integer.extend(tag_is(JSON_TAG_NULL));
        wide_integer.extend([
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(local),
            Instruction::I64Const(0),
            Instruction::I64Store(Self::double(offset)),
            Instruction::Else,
        ]);
        wide_integer.extend(self.raise(INTEGER_64));
        wide_integer.extend([Instruction::End, Instruction::End]);
        v.extend(Self::when_code(
            Self::ELEMENT_CODE,
            INTEGER_64,
            wide_integer,
        ));
        // integer:64u: a non-negative integer, or a whole number from 0 to
        // below 2^64 (a JSON number above i64::MAX decodes as a number).
        let mut unsigned_64 = tag_is(JSON_TAG_INTEGER);
        unsigned_64.extend([
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::I64Load(Self::double(4)),
            Instruction::I64Const(0),
            Instruction::I64LtS,
            Instruction::If(BlockType::Empty),
        ]);
        unsigned_64.extend(self.raise(UNSIGNED_64));
        unsigned_64.extend([
            Instruction::End,
            Instruction::LocalGet(local),
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::I64Load(Self::double(4)),
            Instruction::I64Store(Self::double(offset)),
            Instruction::Else,
        ]);
        unsigned_64.extend(tag_is(JSON_TAG_NUMBER));
        unsigned_64.extend([
            Instruction::If(BlockType::Empty),
            // whole, >= 0 and < 2^64
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::F64Load(Self::double(4)),
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::F64Load(Self::double(4)),
            Instruction::F64Trunc,
            Instruction::F64Ne,
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::F64Load(Self::double(4)),
            Instruction::F64Const(0.0),
            Instruction::F64Lt,
            Instruction::I32Or,
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::F64Load(Self::double(4)),
            Instruction::F64Const(18446744073709551616.0),
            Instruction::F64Ge,
            Instruction::I32Or,
            Instruction::If(BlockType::Empty),
        ]);
        unsigned_64.extend(self.raise(UNSIGNED_64));
        unsigned_64.extend([
            Instruction::End,
            Instruction::LocalGet(local),
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::F64Load(Self::double(4)),
            Instruction::I64TruncSatF64U,
            Instruction::I64Store(Self::double(offset)),
            Instruction::Else,
        ]);
        unsigned_64.extend(tag_is(JSON_TAG_NULL));
        unsigned_64.extend([
            Instruction::If(BlockType::Empty),
            Instruction::LocalGet(local),
            Instruction::I64Const(0),
            Instruction::I64Store(Self::double(offset)),
            Instruction::Else,
        ]);
        unsigned_64.extend(self.raise(UNSIGNED_64));
        unsigned_64.extend([Instruction::End, Instruction::End, Instruction::End]);
        v.extend(Self::when_code(
            Self::ELEMENT_CODE,
            UNSIGNED_64,
            unsigned_64,
        ));
        v
    }

    /// `pairs<string, V>`: a JSON object (not a class instance), each value
    /// converted to `V`; the keys are the object's keys.
    fn pairs_conversion(&self) -> Vec<Instruction<'static>> {
        use any_descriptor::*;
        use wasm_encoder::BlockType;
        // The payload is read as an instance only when the value is an
        // object (another payload need not be an address).
        let mut body = vec![
            Instruction::LocalGet(Self::TAG),
            Instruction::I32Const(JSON_TAG_OBJECT),
            Instruction::I32Ne,
            Instruction::If(BlockType::Empty),
        ];
        body.extend(self.raise(PAIRS));
        body.push(Instruction::End);
        body.extend(Self::payload_is_instance());
        body.push(Instruction::If(BlockType::Empty));
        body.extend(self.raise(PAIRS));
        body.extend([
            Instruction::End,
            Instruction::LocalGet(Self::DESCRIPTOR),
            Instruction::LocalGet(Self::POSITION),
            Instruction::I32Add,
            Instruction::I32Load8U(MemArg {
                offset: 5,
                align: 0,
                memory_index: 0,
            }),
            Instruction::LocalSet(Self::ELEMENT_CODE),
        ]);
        body.extend(Self::shared_when_any());
        body.extend([
            Instruction::LocalGet(Self::PAYLOAD),
            Instruction::I32Load(Self::word(0)),
            Instruction::LocalTee(Self::COUNT),
            Instruction::Call(self.pairs_new),
            Instruction::LocalSet(Self::RESULT),
            Instruction::I32Const(0),
            Instruction::LocalSet(Self::I),
            Instruction::Block(BlockType::Empty),
            Instruction::Loop(BlockType::Empty),
            Instruction::LocalGet(Self::I),
            Instruction::LocalGet(Self::COUNT),
            Instruction::I32GeU,
            Instruction::BrIf(1),
            // slot = object.entries + i*8: the entry `[key_ptr][value_ptr]`
            Instruction::LocalGet(Self::PAYLOAD),
            Instruction::I32Load(Self::word(8)),
            Instruction::LocalGet(Self::I),
            Instruction::I32Const(8),
            Instruction::I32Mul,
            Instruction::I32Add,
            Instruction::LocalTee(Self::SLOT),
            Instruction::I32Load(Self::word(4)),
            Instruction::LocalSet(Self::ELEMENT),
            Instruction::LocalGet(Self::DESCRIPTOR),
            Instruction::LocalGet(Self::POSITION),
            Instruction::I32Add,
            Instruction::I32Load8U(MemArg {
                offset: 5,
                align: 0,
                memory_index: 0,
            }),
            Instruction::LocalSet(Self::ELEMENT_CODE),
        ]);
        // A `number` or `integer:64` value is stored in an 8-byte cell the
        // entry points to; any other through a nested conversion.
        body.extend(Self::wide_element_test());
        body.extend([
            Instruction::If(BlockType::Empty),
            Instruction::I32Const(8),
            Instruction::Call(self.malloc),
            Instruction::LocalSet(Self::CELL),
        ]);
        body.extend(self.wide_value(Self::CELL, 0));
        body.extend([
            Instruction::LocalGet(Self::CELL),
            Instruction::LocalSet(Self::ELEMENT),
            Instruction::Else,
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::LocalGet(Self::DESCRIPTOR),
            Instruction::LocalGet(Self::POSITION),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::Call(self.self_index),
            Instruction::LocalSet(Self::ELEMENT),
            Instruction::End,
        ]);
        body.extend(Self::return_if_raised());
        body.extend([
            // result = pairs.set(result, key, value): the map moves when it
            // grows.
            Instruction::LocalGet(Self::RESULT),
            Instruction::LocalGet(Self::SLOT),
            Instruction::I32Load(Self::word(0)),
            Instruction::LocalGet(Self::ELEMENT),
            Instruction::Call(self.pairs_set),
            Instruction::LocalSet(Self::RESULT),
            Instruction::LocalGet(Self::I),
            Instruction::I32Const(1),
            Instruction::I32Add,
            Instruction::LocalSet(Self::I),
            Instruction::Br(0),
            Instruction::End,
            Instruction::End,
            Instruction::LocalGet(Self::RESULT),
            Instruction::Return,
        ]);
        Self::when_code(Self::CODE, PAIRS, body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_json_class_creation() {
        let json = JsonClass::new();
        assert!(std::mem::size_of_val(&json) == 0); // Zero-sized type
    }

    #[test]
    fn test_json_tag_constants() {
        // The tags are the boxed-Any wire contract (BOXED_ANY_ABI.md §1).
        assert_eq!(JSON_TAG_NULL, 0, "null tag must be 0");
        assert_eq!(JSON_TAG_INTEGER, 1, "integer tag must be 1");
        assert_eq!(JSON_TAG_BOOLEAN, 2, "boolean tag must be 2");
        assert_eq!(JSON_TAG_NUMBER, 3, "number tag must be 3");
        assert_eq!(JSON_TAG_STRING, 4, "string tag must be 4");
        assert_eq!(JSON_TAG_ARRAY, 5, "array tag must be 5");
        assert_eq!(JSON_TAG_OBJECT, 6, "object tag must be 6");

        // Sanity: all tags distinct and in order
        let tags = [
            JSON_TAG_NULL,
            JSON_TAG_INTEGER,
            JSON_TAG_BOOLEAN,
            JSON_TAG_NUMBER,
            JSON_TAG_STRING,
            JSON_TAG_ARRAY,
            JSON_TAG_OBJECT,
        ];
        for i in 0..tags.len() {
            for j in (i + 1)..tags.len() {
                assert_ne!(tags[i], tags[j], "tag collision at indices {i} and {j}");
            }
        }
    }
}
