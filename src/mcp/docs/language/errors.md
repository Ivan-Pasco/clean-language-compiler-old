# Error Handling

**Status:** Old toolchain (compiler 0.33.204)
**Mirrors:** new specs language/errors.md (working specs copied 2026-12-04)
**Audience:** Clean programmers writing code that can fail, and maintainers of the old compiler and runtime
**Scope:** Failures and traps, raising a failure with `error(...)`, handling it with `onError`, and how an unhandled failure passes up
**Related:** [Error Codes](../platform/error-codes.md), [Semantic Rules — RUN](semantics.md), [Old spec §14 Error Handling (archived)](../archive/specification-1.0/14-error-handling.md), [Deferred Calls](deferred-calls.md)

**In short:** a *failure* is a runtime error that `onError` can handle; `onError` is written after the expression that can fail. There is no `try`, `catch` or `throw`. A failure no `onError` handles passes up to the caller and, unhandled at the top, ends the program. Inside a handler, `error` is the failure: a value with `error.message` (text) and `error.code` (`string?`). Program bugs — integer division by zero, an index out of range, integer overflow, matrix sizes that do not fit — are traps: they stop the program and `onError` never sees them.

## Failures and traps

Something going wrong at runtime is one of two kinds:

- **A failure** is an error `onError` can handle. It is raised by `error(...)`, by a built-in conversion or JSON function, or by the runtime for the operations listed below.
- **A trap** ends the program at once; `onError` never sees it.

**These are traps in the old toolchain.** A trap prints its code with its message, such as `error[RUN003]: division by zero`:

| Code (old) | Cause |
|---|---|
| `RUN001` | memory violation |
| `RUN002` | stack overflow / underflow |
| `RUN004` | `!` on `none` (prints ``error[RUN004]: Reference error: `!` was applied to none`` and stops) |
| `RUN005` | a broken contract (`before:` / `require`, `after:` / `ensure`, `always:`) |
| `RUN003` | integer `/` or `%` by zero on any integer size, and integer `^` with base 0 and a negative exponent (prints `error[RUN003]: division by zero` and stops) |
| `RUN012` | integer overflow: `+`, `-`, `*`, `^`, unary `-`, `math.abs` or `MIN / -1` whose result is outside the integer type (prints `error[RUN012]: integer overflow` and stops) |
| `RUN022` | a list index outside `0` to `length() - 1` for `xs[i]`, `xs[i] = v`, `get`, `set` and `remove(i)` (prints e.g. `error[RUN022]: index 5 is outside a list of length 3`), also `first()` / `last()` on an empty list; a text position outside the text for `charAt`, `charCodeAt` and `substring` (`index 3 is outside a text of length 3`, `substring end 1 is before its start 2`) |
| `RUN023` | matrix sizes that do not fit: `matrix sizes do not match`, `matrix is not square`, `matrix rows differ in length` |
| — | a range `step` that is 0 when the loop starts (`range step is 0`) |
| — | `string.fromCharCode(code)` with a code that is not a Unicode character |

**These are failures in the old toolchain (`onError` handles them):**

| Operation | Message |
|---|---|
| Storing a value into an integer type it does not fit | e.g. `300 does not fit in integer:8` |
| `number.toInteger()` of a value that is not-a-number or does not fit (code `RUN013`) | e.g. `NaN does not fit in integer` |
| `text.toInteger()`, `text.toNumber()`, `text.toBoolean()` on bad text | e.g. `'x' is not a valid integer`, `'yes' is not a valid boolean` |
| A conversion out of `any` (`asInteger()` and its siblings, `ClassName.fromData`) that does not accept the value's tag (code `RUN021`) | e.g. `expected integer, got string` |
| The inverse of a square matrix that has none | `matrix is singular` |
| `json.textToData` on malformed text (codes `RUN006`–`RUN010`) | e.g. `JSON parse error: invalid structure` ([core.md](stdlib/core.md), JSON) |
| `file.read` of a file that cannot be read; `file.write`, `file.append`, `file.delete`, `file.readBytes`, `file.writeBytes` that fail; a path outside the named folders | e.g. `cannot read the file data/notes.txt: no file` |

```clean
start:
	integer n = "abc".toInteger() onError -1       // -1
	any v = "42"
	integer k = v.asInteger() onError -1           // -1: text is never parsed
	integer z = 0
	integer q = 10 / z onError -1                  // stops the program: division by zero
```

Number (decimal) arithmetic never fails: `1.0 / 0.0` is infinity. A constant that overflows or does not fit is a compile-time error (`SEM001`), not a runtime failure.

> **Decided:** division by zero, an index or text position out of range, integer overflow and matrix sizes that do not fit stop the program and `onError` does not catch them; a value that does not fit a sized integer type and a singular matrix stay catchable failures (decision 02 2.1, gaps ERR-01, ERR-02, ERR-03).

**Failures with a code.** A failure raised by `json.textToData` carries its JSON code (`RUN006` malformed, `RUN007` number, `RUN008` string, `RUN009` structure, `RUN010` nesting deeper than 1000 levels), a failed conversion out of `any` carries `RUN021`, and a `number.toInteger()` that does not fit carries `RUN013` (TYP-05). Every other failure, including `error(...)`, has no code: `error.code` is `none` (decision 1.10, gap ERR-15).

**A host function that fails raises a failure.** An `http.*` request that gets no response (refused connection, DNS failure, timeout, invalid URL) and a `locale` number or currency format with an unknown locale or option raise a failure where they are called, so `http.get(url) onError "E"` gives `"E"` (clean-server 1.9.131 and compiler 0.33.200; HOST_BRIDGE.md "Host function failures"). An HTTP error status such as 404 is a response, not a failure. Library functions raise their failures the same way. `file.read` of a missing file raises `cannot read the file <path>: no file`, and a path outside the named folders raises `cannot read the file <path>: not inside a named folder` (decision 05), and `file.write`, `file.append` and `file.delete` return nothing and raise when they fail (clean-server 1.9.150, compiler 0.33.233; decisions ERR-13, STD-24, STD-25).

## Raising a failure

**`error(message)` raises a failure with the given message and ends the current function.** The message must be a `string`; `error(5)` is `SEM001` and `error()` is `SYN002`.

```clean
start:
	print(divide(1.0, 0.0) onError -1.0)     // -1
	print(divide(1.0, 2.0))                  // 0.5

functions:
	number divide(number a, number b)
		if b == 0
			error("Cannot divide by zero")
		return a / b
```

`error(...)` also ends a path for the "every path must return" check (`FUNC004`).

## The `error` value

**Inside an `onError` handler, the name `error` is the failure, a value with two fields:** `error.message` (`string`), the failure's text, and `error.code` (`string?`), its runtime code or `none`.

```clean
start:
	integer n = "x".toInteger() onError:
		print("caught: " + error.message)      // caught: 'x' is not a valid integer
		string code = error.code default "none"
		print(code)                            // none
		return
	print(n)
```

- For `error("...")`, `error.message` is that text and `error.code` is `none`. For a runtime failure, `error.message` is the runtime's message and `error.code` its code, if it has one (table above).
- `error` itself is not text: `"caught: " + error` is `SEM001` ("`error` is the failure, a value with the fields `message` and `code`: read its text with `error.message`"). Any other field, such as `error.text`, is `SEM004`. `cln migrate` (rule `error-fields`) rewrites `error` used as text to `error.message`, also inside `{error}` in a string.
- Outside a handler, `error` is not defined (`SEM002 Undefined variable 'error'`).
- In nested handlers, the inner `error` hides the outer one.
- `error` is a reserved word: `string error = "x"` is `SYN009` (decision 2.7). A class field may still be named `error` (decision 2.12, batch 2).

> **Decided:** `error` is reserved as a name (decision 2.7, gap ERR-16).

## Handling a failure with `onError`

**`onError` follows the expression that can fail.** It has two forms: one line and block.

**One line, fallback value.** `expression onError fallback` gives the value of `fallback` when `expression` fails. The fallback must have the expression's type (`integer a = x.toInteger() onError "zero"` is `SEM001`). It works in a declaration, an assignment, a `return`, and as an argument.

```clean
integer age = text.toInteger() onError 0
print(divide(1.0, 0.0) onError -1.0)
```

`onError` is the loosest operator and chains left to right: `"x".toInteger() onError "y".toInteger() onError 7` is `7`.

**One line, statement.** When what follows `onError` starts with `print`, `return`, `break`, `continue` or `error`, it is a statement that runs on failure.

```clean
saveReport(report) onError print(error.message)
```

When the value is used, a failure leaves no value, so the statement must leave: `return`, `break`, `continue` or `error(...)`. Anything else, such as `print(...)`, is `SEM024` ("this `onError` block can reach its end, but the value it guards is used"):

```clean
// cln migrate: keep (fails: SEM024)
integer n = s.toInteger() onError return -5          // fine: leaves the function
integer a = "x".toInteger() onError print(error.message)    // fails: SEM024
```

A fallback value on a call whose value is not used does nothing, so it is `SYN002`: `save() onError 0` ("a fallback value after `onError` does nothing here: the value of this call is not used"). Write a statement or a block instead.

**Block.** `expression onError:` followed by an indented block runs that block when `expression` fails. Inside it, `error` is the failure (`error.message`, `error.code`).

```clean
integer n = "x".toInteger() onError:
	print(error.message)
	return
```

**When the value is used, the block ends the flow on every path** with `return`, `break`, `continue` or `error(...)`; `continue` inside a loop skips to the next item. A block that can reach its end is `SEM024`:

```clean
// cln migrate: keep (fails: SEM024)
integer n = "x".toInteger() onError:
	print("bad")         // fails: SEM024 — the block ends here, and n has no value
```

The block form works on a declaration, an assignment, a `return` and a call on its own line:

```clean
functions:
	integer parse(string s)
		return s.toInteger() onError:
			print("bad")
			return -1
```

**To handle a failure and raise it again with more context, end the block with `error(...)`.**

```clean
functions:
	string load()
		string raw = inner() onError:
			error("cannot read settings: " + error.message)
		return raw
```

A caller with `onError` then sees `cannot read settings: <original message>`.

**`onError` follows the one expression it handles.** The stand-alone `onError:` region, which handled every statement since the start of its block, was removed: it hid which statement failed and left the variables of the skipped statements at zero values. A stand-alone `onError:` is `SYN002` ("A stand-alone `onError:` was removed: `onError` follows the one expression it handles, `total = loadTotal() onError:`"). `cln migrate` (rule `error-region`) moves an `onError:` that follows one single-line statement to the end of that statement, and lists the other cases as to-dos.

**After a block expression, `onError:` goes on the line after its block.** A library block expression (`User.findOrFail:` with its `where:` sub-block, say) ends with an indented block, so its `onError:` is written below that block, at the statement's indentation. It handles that one expression only:

```clean
User u = User.findOrFail:
	where:
		id == userId
onError:
	return server.notFound()
```

## How a failure passes up

**An unhandled failure passes up to the caller.** It ends the function it happened in and is raised again at the call, where the caller's `onError`, if any, handles it. It keeps passing up in this way.

```clean
start:
	string name = loadName() onError "guest"   // guest

functions:
	string loadName()
		string r = deeper()      // a failure here ends loadName…
		print("not reached")
		return r
	string deeper()
		error("nope")
		return "x"
```

**A failure that reaches the top of the program ends it.** The top is the `start:` block (or the entry function the server called). The old runtime prints the message, then a WASM backtrace; `cln run` exits with code 1. No error code is reported.

> **Not ported (class D):** new reports the failure with its code and message through Error Reporting, which needs the new error-reporting architecture (batch 2 "Not ported"). Gap ERR-12.

**On the `embedded` world, a failure that reaches the top of an event handler ends that handler.** Not available in the old toolchain.

> **Not ported (class D):** old has no `embedded` world (batch 2 "Not ported"). Gap ERR-17.

**A failure inside a background task does not pass up to the code that started it.** Attach `onError` where the task is started (decision ERR-18):

```clean
start:
	background sendReport() onError:
		print("report not sent: " + error.message)
	later integer c = start count() onError 0
```

The handler of a `background` call runs inside the task when the call fails; it may not use `break` or `continue` (`SEM024`), and a `return` in it ends the task. A failing `background` call with no `onError` is logged by the host and stops (decision ASY-06). For `later`, see [Deferred Calls](deferred-calls.md).
