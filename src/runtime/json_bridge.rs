//! Host implementation of the Layer 2 JSON bridges for the wasmtime hosts
//! that live inside the compiler crate: the plugin sandbox
//! (`plugins/wasm_adapter.rs`) and the standalone `wasmtime_runner`.
//!
//! The bridges and their contracts are defined in
//! `foundation/spec/stdlib-reference.md` §8 and
//! `foundation/spec/platform/runtime-abi/v1.toml`; the memory layout of the
//! values they read and write is `foundation/spec/platform/BOXED_ANY_ABI.md`:
//!
//! | Bridge                   | WASM signature   | Behaviour |
//! |--------------------------|------------------|-----------|
//! | `_json_encode_v2`        | `(any) -> lp`    | compact RFC 8259 text, insertion order |
//! | `_json_encode_pretty_v2` | `(any) -> lp`    | same, 2-space indentation |
//! | `_json_decode_v2`        | `(ptr, len) -> any` | boxed-Any tree, or the failure code negated (`-6` ... `-10`) |
//!
//! Reading a value out of decoded JSON (`data.user.name`, `data[0]`) is
//! compiled into the module and needs no host (STD-40, compiler-old #143:
//! the removed `_json_get` bridge read JSON text differently on each host).
//!
//! Encoding an invalid boxed-Any traps (D5) instead of returning `"null"`.

use serde_json::Value;
use wasmtime::{Caller, Linker, Memory};

/// Allocates `size` bytes in the calling module's linear memory and returns
/// the address. Each host passes its own allocator: the runner calls the
/// module's `malloc` export, the plugin sandbox its shared bump heap.
pub type JsonAlloc<T> = fn(&mut Caller<'_, T>, i32) -> Result<i32, String>;

const TAG_NULL: i32 = 0;
const TAG_INTEGER: i32 = 1;
const TAG_BOOLEAN: i32 = 2;
const TAG_NUMBER: i32 = 3;
const TAG_STRING: i32 = 4;
const TAG_ARRAY: i32 = 5;
const TAG_OBJECT: i32 = 6;
/// A `bytes` value (decision TYP-02): it has no JSON form.
const TAG_BYTES: i32 = 7;
/// The error of [`read_boxed_any`] for a `bytes` value; the encoders return
/// the failure result 0 for it, which the compiled code raises.
const BYTES_HAVE_NO_JSON: &str = "a bytes value has no JSON form";

/// Register `_json_encode_v2`, `_json_encode_pretty_v2` and
/// `_json_decode_v2` on `linker`, allocating results with `alloc`.
pub fn register_json_bridges<T: 'static>(
    linker: &mut Linker<T>,
    alloc: JsonAlloc<T>,
) -> wasmtime::Result<()> {
    linker.func_wrap(
        "env",
        "_json_encode_v2",
        move |mut caller: Caller<'_, T>, boxed: i32| -> wasmtime::Result<i32> {
            let value = match read_boxed_any(&mut caller, boxed) {
                Ok(value) => value,
                Err(e) if e == BYTES_HAVE_NO_JSON => return Ok(0),
                Err(e) => return Err(wasmtime::format_err!("_json_encode_v2: {e}")),
            };
            // Serializing and dropping a deep value recurse once per level.
            let text = on_deep_stack(json_value_depth(&value), move || {
                serde_json::to_string(&value)
            })?;
            alloc_lp_string(&mut caller, alloc, &text)
                .map_err(|e| wasmtime::format_err!("_json_encode_v2: {e}"))
        },
    )?;
    linker.func_wrap(
        "env",
        "_json_encode_pretty_v2",
        move |mut caller: Caller<'_, T>, boxed: i32| -> wasmtime::Result<i32> {
            let value = match read_boxed_any(&mut caller, boxed) {
                Ok(value) => value,
                Err(e) if e == BYTES_HAVE_NO_JSON => return Ok(0),
                Err(e) => return Err(wasmtime::format_err!("_json_encode_pretty_v2: {e}")),
            };
            // Serializing and dropping a deep value recurse once per level.
            let text = on_deep_stack(json_value_depth(&value), move || {
                serde_json::to_string_pretty(&value)
            })?;
            alloc_lp_string(&mut caller, alloc, &text)
                .map_err(|e| wasmtime::format_err!("_json_encode_pretty_v2: {e}"))
        },
    )?;
    linker.func_wrap(
        "env",
        "_json_decode_v2",
        move |mut caller: Caller<'_, T>, ptr: i32, len: i32| -> wasmtime::Result<i32> {
            // A failure is its code negated, -6 ... -10 for RUN006 ...
            // RUN010 (BOXED_ANY_ABI §6, decisions STD-42, STD-43); the
            // compiled code raises it.
            let Ok(bytes) = read_bytes(&mut caller, ptr, usize::try_from(len).unwrap_or(0)) else {
                return Ok(-JSON_PARSE_ERROR);
            };
            // Parsing and dropping the parsed value recurse once per level,
            // so deep input runs on a grown stack. Writing the boxed tree
            // calls the module's allocator, so it runs here, iteratively.
            let depth = json_nesting_depth(&bytes);
            let value = match on_deep_stack(depth, || parse_json_text(&bytes)) {
                Ok(value) => value,
                Err(code) => return Ok(-code),
            };
            let boxed = write_boxed_any(&mut caller, alloc, &value)
                .map_err(|e| wasmtime::format_err!("_json_decode_v2: {e}"));
            on_deep_stack(depth, move || drop(value));
            boxed
        },
    )?;
    Ok(())
}

fn memory<T>(caller: &mut Caller<'_, T>) -> Result<Memory, String> {
    caller
        .get_export("memory")
        .and_then(|export| export.into_memory())
        .ok_or_else(|| "module exports no memory".to_string())
}

fn read_bytes<T>(caller: &mut Caller<'_, T>, ptr: i32, len: usize) -> Result<Vec<u8>, String> {
    let memory = memory(caller)?;
    let data = memory.data(&*caller);
    let start = usize::try_from(ptr).map_err(|_| format!("negative address {ptr}"))?;
    let end = start
        .checked_add(len)
        .filter(|end| *end <= data.len())
        .ok_or_else(|| format!("read of {len} bytes at {start} is out of bounds"))?;
    Ok(data[start..end].to_vec())
}

fn write_bytes<T>(caller: &mut Caller<'_, T>, ptr: i32, bytes: &[u8]) -> Result<(), String> {
    let memory = memory(caller)?;
    let data = memory.data_mut(&mut *caller);
    let start = usize::try_from(ptr).map_err(|_| format!("negative address {ptr}"))?;
    let end = start
        .checked_add(bytes.len())
        .filter(|end| *end <= data.len())
        .ok_or_else(|| format!("write of {} bytes at {start} is out of bounds", bytes.len()))?;
    data[start..end].copy_from_slice(bytes);
    Ok(())
}

fn read_i32<T>(caller: &mut Caller<'_, T>, ptr: i32) -> Result<i32, String> {
    let bytes = read_bytes(caller, ptr, 4)?;
    Ok(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

fn read_8_bytes<T>(caller: &mut Caller<'_, T>, ptr: i32) -> Result<[u8; 8], String> {
    let bytes = read_bytes(caller, ptr, 8)?;
    let mut out = [0u8; 8];
    out.copy_from_slice(&bytes);
    Ok(out)
}

fn write_i32<T>(caller: &mut Caller<'_, T>, ptr: i32, value: i32) -> Result<(), String> {
    write_bytes(caller, ptr, &value.to_le_bytes())
}

fn read_utf8<T>(caller: &mut Caller<'_, T>, ptr: i32, len: i32) -> Result<String, String> {
    let len = usize::try_from(len).map_err(|_| format!("negative length {len}"))?;
    String::from_utf8(read_bytes(caller, ptr, len)?).map_err(|e| format!("invalid UTF-8: {e}"))
}

/// Read a length-prefixed string (`[len:i32][bytes]`).
pub fn read_lp_string<T>(caller: &mut Caller<'_, T>, ptr: i32) -> Result<String, String> {
    let len = read_i32(caller, ptr)?;
    read_utf8(caller, ptr + 4, len)
}

/// Allocate and write a length-prefixed string; returns its address.
pub fn alloc_lp_string<T>(
    caller: &mut Caller<'_, T>,
    alloc: JsonAlloc<T>,
    text: &str,
) -> Result<i32, String> {
    let bytes = text.as_bytes();
    let len = i32::try_from(bytes.len()).map_err(|_| "string too long".to_string())?;
    let ptr = alloc(caller, 4 + len)?;
    write_i32(caller, ptr, len)?;
    write_bytes(caller, ptr + 4, bytes)?;
    Ok(ptr)
}

/// Read the boxed-Any tree at `ptr` into a JSON value. Each level checks
/// the stack, so 1000 levels (decision STD-43) are safe on a small thread.
pub fn read_boxed_any<T>(caller: &mut Caller<'_, T>, ptr: i32) -> Result<Value, String> {
    stacker::maybe_grow(128 * 1024, 1 << 20, || read_boxed_any_level(caller, ptr))
}

fn read_boxed_any_level<T>(caller: &mut Caller<'_, T>, ptr: i32) -> Result<Value, String> {
    if ptr == 0 {
        return Err("null boxed-Any pointer".to_string());
    }
    let tag = read_i32(caller, ptr)?;
    match tag {
        TAG_NULL => Ok(Value::Null),
        TAG_INTEGER => Ok(Value::from(i64::from_le_bytes(read_8_bytes(
            caller,
            ptr + 4,
        )?))),
        TAG_BOOLEAN => Ok(Value::Bool(read_i32(caller, ptr + 4)? != 0)),
        TAG_NUMBER => {
            let number = f64::from_le_bytes(read_8_bytes(caller, ptr + 4)?);
            serde_json::Number::from_f64(number)
                .map(Value::Number)
                .ok_or_else(|| format!("{number} has no JSON representation"))
        }
        TAG_STRING => {
            let text = read_i32(caller, ptr + 4)?;
            Ok(Value::String(read_lp_string(caller, text)?))
        }
        TAG_ARRAY => {
            let array = read_i32(caller, ptr + 4)?;
            let count = read_i32(caller, array)?;
            (0..count)
                .map(|i| {
                    let element = read_i32(caller, array + 4 + i * 4)?;
                    read_boxed_any(caller, element)
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array)
        }
        TAG_OBJECT => {
            let object = read_i32(caller, ptr + 4)?;
            let count = read_i32(caller, object)?;
            let mut map = serde_json::Map::new();
            for i in 0..count {
                let key = read_i32(caller, object + 4 + i * 8)?;
                let value = read_i32(caller, object + 8 + i * 8)?;
                let key = read_lp_string(caller, key)?;
                let value = read_boxed_any(caller, value)?;
                map.insert(key, value);
            }
            Ok(Value::Object(map))
        }
        TAG_BYTES => Err(BYTES_HAVE_NO_JSON.to_string()),
        other => Err(format!("invalid boxed-Any tag {other} at {ptr}")),
    }
}

/// Write `value` as a boxed-Any tree; returns the address of its 12-byte box.
///
/// Iterative, not recursive: the allocator calls back into the module, and
/// a call into WebAssembly must run on the host's own stack (wasmtime checks
/// its stack limit against it), so deep values cannot use a grown stack here.
pub fn write_boxed_any<T>(
    caller: &mut Caller<'_, T>,
    alloc: JsonAlloc<T>,
    value: &Value,
) -> Result<i32, String> {
    enum Step<'a> {
        Enter(&'a Value),
        Array(usize),
        Object(Vec<&'a String>),
    }
    let mut steps = vec![Step::Enter(value)];
    let mut done: Vec<i32> = Vec::new();
    while let Some(step) = steps.pop() {
        let (tag, payload): (i32, [u8; 8]) = match step {
            Step::Enter(Value::Array(items)) => {
                steps.push(Step::Array(items.len()));
                steps.extend(items.iter().rev().map(Step::Enter));
                continue;
            }
            Step::Enter(Value::Object(map)) => {
                steps.push(Step::Object(map.keys().collect()));
                steps.extend(map.values().rev().map(Step::Enter));
                continue;
            }
            Step::Enter(Value::Null) => (TAG_NULL, [0; 8]),
            Step::Enter(Value::Bool(flag)) => (TAG_BOOLEAN, widen(i32::from(*flag))),
            // Every integer that fits in i64 is boxed as `integer` (tag 1)
            // with its exact value; a larger one is a `number` (tag 3) —
            // BOXED_ANY_ABI §4 / D1 (decision 2.9).
            Step::Enter(Value::Number(number)) => match number.as_i64() {
                Some(int) => (TAG_INTEGER, int.to_le_bytes()),
                _ => {
                    let float = number
                        .as_f64()
                        .ok_or_else(|| format!("{number} has no f64 representation"))?;
                    (TAG_NUMBER, float.to_le_bytes())
                }
            },
            Step::Enter(Value::String(text)) => {
                (TAG_STRING, widen(alloc_lp_string(caller, alloc, text)?))
            }
            Step::Array(count) => {
                let elements = done.split_off(done.len() - count);
                let array = alloc(caller, 4 + 4 * count as i32)?;
                write_i32(caller, array, count as i32)?;
                for (i, element) in elements.iter().enumerate() {
                    write_i32(caller, array + 4 + 4 * i as i32, *element)?;
                }
                (TAG_ARRAY, widen(array))
            }
            Step::Object(keys) => {
                let members = done.split_off(done.len() - keys.len());
                let object = alloc(caller, 4 + 8 * keys.len() as i32)?;
                write_i32(caller, object, keys.len() as i32)?;
                for (i, (key, member)) in keys.iter().zip(members).enumerate() {
                    let key = alloc_lp_string(caller, alloc, key)?;
                    write_i32(caller, object + 4 + 8 * i as i32, key)?;
                    write_i32(caller, object + 8 + 8 * i as i32, member)?;
                }
                (TAG_OBJECT, widen(object))
            }
        };
        let boxed = alloc(caller, 12)?;
        write_i32(caller, boxed, tag)?;
        write_bytes(caller, boxed + 4, &payload)?;
        done.push(boxed);
    }
    done.pop().ok_or_else(|| "empty JSON value".to_string())
}

/// An i32 payload word followed by the zero word BOXED_ANY_ABI §2 requires.
fn widen(word: i32) -> [u8; 8] {
    let mut out = [0u8; 8];
    out[..4].copy_from_slice(&word.to_le_bytes());
    out
}

// ============================================================================
// JSON parsing for `_json_decode_v2`: failure codes and the depth limit.
// The same rules as clean-server's host-bridge (`json_funcs.rs`), so every
// host accepts and rejects the same texts (stdlib core.md "Conformance").
// ============================================================================

/// RUN006 JsonParseError: malformed JSON no more specific code covers.
pub const JSON_PARSE_ERROR: i32 = 6;
/// RUN007 JsonInvalidNumber.
pub const JSON_INVALID_NUMBER: i32 = 7;
/// RUN008 JsonInvalidString, also text that is not UTF-8.
pub const JSON_INVALID_STRING: i32 = 8;
/// RUN009 JsonInvalidStructure.
pub const JSON_INVALID_STRUCTURE: i32 = 9;
/// RUN010 JsonDepthExceeded.
pub const JSON_TOO_DEEP: i32 = 10;

/// The deepest combined array/object nesting `json.textToData` accepts on
/// every host (decision STD-43).
pub const JSON_MAX_DEPTH: usize = 1000;

/// The deepest `[`/`{` nesting of `text`, counting only brackets outside
/// strings. Stops counting once the depth passes `JSON_MAX_DEPTH`.
pub fn json_nesting_depth(text: &[u8]) -> usize {
    let (mut depth, mut max) = (0usize, 0usize);
    let (mut in_string, mut escaped) = (false, false);
    for &b in text {
        if in_string {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == b'"' {
                in_string = false;
            }
            continue;
        }
        match b {
            b'"' => in_string = true,
            b'[' | b'{' => {
                depth += 1;
                if depth > max {
                    max = depth;
                    if max > JSON_MAX_DEPTH {
                        return max;
                    }
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    max
}

/// Nesting up to this depth runs on the caller's stack.
const SHALLOW_DEPTH: usize = 64;

/// Run `f` on a stack big enough for `depth` levels of recursive JSON work
/// (serde_json parse and drop, the boxed-Any writer). Shallow values run in
/// place; deeper ones get a fresh stack segment.
pub fn on_deep_stack<R>(depth: usize, f: impl FnOnce() -> R) -> R {
    if depth <= SHALLOW_DEPTH {
        f()
    } else {
        stacker::grow((1 << 20) + depth.min(JSON_MAX_DEPTH + 1) * 64 * 1024, f)
    }
}

/// The array/object nesting depth of a parsed value (iterative).
fn json_value_depth(value: &Value) -> usize {
    let mut max = 0;
    let mut stack = vec![(value, 0usize)];
    while let Some((v, d)) = stack.pop() {
        let children: Box<dyn Iterator<Item = &Value>> = match v {
            Value::Array(a) => Box::new(a.iter()),
            Value::Object(o) => Box::new(o.values()),
            _ => continue,
        };
        max = max.max(d + 1);
        stack.extend(children.map(|c| (c, d + 1)));
    }
    max
}

/// Parse `bytes` as one JSON text, or give the failure code (6..=10).
/// Nesting is checked first, so serde_json runs without its recursion limit
/// and up to `JSON_MAX_DEPTH` levels parse.
pub fn parse_json_text(bytes: &[u8]) -> Result<Value, i32> {
    let Ok(text) = std::str::from_utf8(bytes) else {
        return Err(JSON_INVALID_STRING);
    };
    if json_nesting_depth(bytes) > JSON_MAX_DEPTH {
        return Err(JSON_TOO_DEEP);
    }
    let unsigned_zero = integer_minus_zero_as_zero(text);
    let text = unsigned_zero.as_deref().unwrap_or(text);
    let mut de = serde_json::Deserializer::from_str(text);
    de.disable_recursion_limit();
    let parsed = serde::Deserialize::deserialize(&mut de).and_then(|v: Value| {
        de.end()?;
        Ok(v)
    });
    parsed.map_err(|e| json_error_code(&e, text))
}

/// A JSON number written without `.` or exponent reads as `integer`
/// (core.md "JSON Type Mapping", decision 03 3.5), so `-0` is the integer
/// `0`. serde_json reads it as the float `-0.0`; the `-` of every `-0`
/// number token outside a string is blanked first. The text keeps its
/// length, so error positions do not move. `None` when nothing changes.
fn integer_minus_zero_as_zero(text: &str) -> Option<String> {
    if !text.contains("-0") {
        return None;
    }
    let bytes = text.as_bytes();
    let mut out: Option<Vec<u8>> = None;
    let mut in_string = false;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if in_string {
            match b {
                b'\\' => i += 1,
                b'"' => in_string = false,
                _ => {}
            }
        } else if b == b'"' {
            in_string = true;
        } else if b == b'-' && bytes.get(i + 1) == Some(&b'0') {
            let ends = !matches!(bytes.get(i + 2), Some(b'0'..=b'9' | b'.' | b'e' | b'E'));
            if ends {
                out.get_or_insert_with(|| bytes.to_vec())[i] = b' ';
            }
        }
        i += 1;
    }
    out.map(|v| String::from_utf8(v).expect("only an ASCII byte was replaced"))
}

/// The JSON failure code (6..=10 for RUN006..RUN010) of a serde_json error.
/// `text` is the input, used to look at the character where parsing stopped.
pub fn json_error_code(err: &serde_json::Error, text: &str) -> i32 {
    let m = err.to_string();
    if m.contains("recursion limit") {
        return JSON_TOO_DEEP;
    }
    if m.contains("number") {
        return JSON_INVALID_NUMBER;
    }
    if m.contains("key must be")
        || m.contains("trailing")
        || m.contains("expected `")
        || m.contains("EOF while parsing a list")
        || m.contains("EOF while parsing an object")
    {
        return JSON_INVALID_STRUCTURE;
    }
    if m.contains("string")
        || m.contains("escape")
        || m.contains("unicode")
        || m.contains("surrogate")
        || m.contains("control character")
    {
        return JSON_INVALID_STRING;
    }
    if m.contains("expected value") || m.contains("EOF while parsing a value") {
        // `.5`, `+1`, `-`: a number malformed at its first character; `-`,
        // `1e`, `1.` at the end of the text: a number cut short.
        if let Some(c) = char_at(text, err.line(), err.column()) {
            if "+-.0123456789eE".contains(c) {
                return JSON_INVALID_NUMBER;
            }
        }
    }
    JSON_PARSE_ERROR
}

/// The character at serde_json's 1-based `line` / `column`.
fn char_at(text: &str, line: usize, column: usize) -> Option<char> {
    let l = text.split('\n').nth(line.checked_sub(1)?)?;
    l.chars().nth(column.checked_sub(1)?)
}

#[cfg(test)]
mod minus_zero_tests {
    use super::parse_json_text;
    use serde_json::Value;

    fn parse(text: &str) -> Value {
        parse_json_text(text.as_bytes()).expect("valid JSON")
    }

    #[test]
    fn minus_zero_without_dot_is_the_integer_zero() {
        let v = parse(r#"[-0, -0.0, -0e1, -5, "a-0", {"k": -0}]"#);
        assert_eq!(v[0].as_i64(), Some(0));
        assert_eq!(v[1].as_f64().map(f64::is_sign_negative), Some(true));
        assert!(v[1].as_i64().is_none());
        assert!(v[2].as_i64().is_none());
        assert_eq!(v[3].as_i64(), Some(-5));
        assert_eq!(v[4].as_str(), Some("a-0"));
        assert_eq!(v[5]["k"].as_i64(), Some(0));
    }

    #[test]
    fn minus_zero_followed_by_digits_stays_invalid() {
        assert!(parse_json_text(b"-01").is_err());
    }
}
