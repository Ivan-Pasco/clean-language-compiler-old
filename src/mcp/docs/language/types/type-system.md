# Type System

**Status:** Old toolchain (compiler 0.33.222)
**Mirrors:** new specs language/types/type-system.md (working specs copied 2026-12-04)
**Audience:** Clean programmers; compiler maintainers.
**Scope:** The types of Clean: core types, collections, optional values, `any`, conversion and type tests, as the old compiler actually behaves.
**Related:** [Specification 1.0 — Type System (archived)](../../archive/specification-1.0/04-type-system.md), [spec/type-system.md (archived)](../../archive/spec/type-system.md), [grammar.ebnf §2](../../../spec/grammar/grammar.ebnf), [Gap report](../../../convergence/gaps/type-system.md).

**In short:** every value in Clean has a type, and every variable is declared with one, type first: `integer count = 0`. There are a few core types (`integer`, `number`, `string`, `boolean`), collections built from them (`list<T>`, `matrix<T>`, `pairs<K, V>`), and two special types. `T?` is a value that may be absent, written `none`. `any` is a value whose type is only known at run time. An optional value must be unwrapped before it is used as a plain value, and an `any` value must be converted or type-tested before it is used as a typed value; the compiler checks both.

## Core Types

**Six built-in types cover logic, numbers, text and binary data.**

| Type | Holds | Size | Example |
|------|-------|------|---------|
| `boolean`  | `true` or `false` | 1 bit (stored as a 32-bit word) | `true` |
| `integer`  | A signed whole number | 64-bit | `42`, `-17`, `1733400000000` |
| `number`   | A decimal number | 64-bit | `3.14`, `6.02e23` |
| `string`   | UTF-8 text | variable | `"Hello"` |
| `bytes`    | Binary data ([below](#the-bytes-type)) | variable | *(no literal)* |
| `void`     | No value | 0 bytes | *(return type only)* |

> **Not ported (class D):** new has eight core types, adding `datetime` and `duration`. The old compiler has neither (`datetime` is SEM009 "Undefined type", `2s` is SYN002); they need the new time library (batch 1 Group 3, batch 2 "Not ported"). Gaps TYP-03, TYP-04.

- `bytes` has no literal. It is built with `bytes.fromList(...)` or `text.toBytes()`.
- There is no `datetime` type. `time.now()` returns an `integer`: Unix time in seconds.
- There is no `duration` type. Delays and timeouts are plain `integer` milliseconds.
- `void` is used only as a function's return type. `void v = 1` is SEM001.

**`integer` is 64-bit; `number` is 64-bit.**
`integer` is a signed 64-bit whole number (-9,223,372,036,854,775,808 to 9,223,372,036,854,775,807), so it holds timestamps in milliseconds, large IDs and sizes without a size suffix. `number` is a 64-bit floating-point number. A size notation ([below](#precision-control-for-larger-numbers)) picks another size where it is needed. It is allowed everywhere a type is: variables, fields, parameters, return types and list elements.

Integer arithmetic never wraps: a `+`, `-`, `*`, `^`, unary `-` or `MIN / -1` whose result is outside the type stops the program with "integer overflow"; `onError` does not catch it (decision 2.1).

```clean
integer count = 42
number price = 9.99
boolean done = false
string name = "Ana"
```

## The `bytes` type

**`bytes` holds binary data: a fixed sequence of octets, each an integer from 0 to 255.**

It is the type of file contents, request bodies, uploads, hashes and binary messages. It is distinct from `string`, which always holds valid UTF-8 text, and from `list<integer>`, whose elements are not range-checked. It works as a variable, field, parameter, return type, `bytes?`, and `list` or `pairs` element.

| Operation | Result | Meaning |
|-----------|--------|---------|
| `bytes.fromList(list<integer> values)` | `bytes` | One octet per element, in order |
| `text.toBytes()` | `bytes` | The UTF-8 encoding of a `string` |
| `data.length()` | `integer` | Number of octets |
| `data[i]` | `integer` | The octet at zero-based index `i` (0 to 255) |
| `data.slice(start, end)` | `bytes` | Octets from `start` up to, not including, `end` |
| `data.toList()` | `list<integer>` | The octets as integers, in order |
| `data.toText()` | `string` | Decodes UTF-8 |
| `a == b`, `a != b` | `boolean` | Same length and same octets in order |

- In `bytes.fromList`, an element outside 0–255 is an error `onError` handles: "bytes.fromList: element 2 is 300, outside 0 to 255".
- In `data[i]`, an index outside `0 .. length() - 1` is the trap RUN022 "index 9 is outside bytes of length 2". `onError` never sees it. A non-integer index is IDX001.
- `data.slice(start, end)` clamps like `list.slice`: `start` to `0 .. length()`, `end` to `start .. length()`.
- In `data.toText()`, invalid UTF-8 (overlong forms, surrogates, anything above U+10FFFF) is an error `onError` handles: "bytes.toText: the data is not valid UTF-8".
- `bytes` has no literal and cannot be changed: `data[0] = 1` is SEM004. Building new data produces a new value.

**`bytes` and `string` never mix.** A `string` where `bytes` is expected, or `bytes` where `string` is expected, is SEM001 "A value of type string cannot be used as bytes"; the help names `text.toBytes()` or `data.toText()`. Every operator other than `==` and `!=` is SEM004 "This operator is not defined for bytes", and `data == "Hi"` is SEM004 "A bytes value is compared only with bytes, not with string". `bytes` has no text form: `print(data)`, `"{data}"` and `data.toString()` are SEM004. Any other method is FUNC001 "`bytes` has no method 'x'".

```clean
bytes data = "Hi".toBytes()
integer first = data[0]                 // result: 72, the octet for "H"
string back = data.toText() onError ""  // result: "Hi"
bytes raw = bytes.fromList([0, 255]) onError "".toBytes()
```

## The `duration` type

Not available in the old toolchain.

There is no `duration` type and no duration literal: `duration d = 2s` is SYN002 "Expected a new line after the statement, found Identifier("s")". Time spans are plain `integer` values, in milliseconds for delays and timeouts and in seconds for `time.*` timestamps. There is no `datetime` type either: `time.now()` returns an `integer` of Unix seconds.

```clean
integer timeoutMs = 2500
integer started = time.now()           // Unix seconds
integer expires = started + 3600       // one hour later, in seconds
```

> **Not ported (class D):** new has `duration` (`500ms`, `2s`, `5min`, `1h`, `d`), duration arithmetic, `datetime ± duration`, `milliseconds()`, `seconds()`, and no implicit number↔duration conversion (batch 1, Group 3). Gaps TYP-03, TYP-04.

## Precision Control for Larger Numbers

**A size suffix after `integer` or `number` picks another size: `integer:8`, `integer:32u`, `number:32`.**

A suffix ending in `u` is unsigned: it holds only zero and positive values, and uses unsigned arithmetic and comparison. `integer` takes 8, 16, 32 or 64; `number` takes 32 or 64. Any other size is SYN002.

### Integer Precision Modifiers

```clean
// Standard integer (64-bit, -9,223,372,036,854,775,808 to 9,223,372,036,854,775,807)
integer standard = 9223372036854775807

// 8-bit integer (-128 to 127)
integer:8 small = 127

// 16-bit integer (-32,768 to 32,767)
integer:16 medium = 32767

// 32-bit integer (-2,147,483,648 to 2,147,483,647)
integer:32 large = 2147483647

// 64-bit integer (same as standard integer)
integer:64 huge = 9223372036854775807

// Unsigned variants (positive numbers only)
integer:8u smallUnsigned = 255      // 0 to 255
integer:16u mediumUnsigned = 65535  // 0 to 65,535
integer:32u largeUnsigned = 4294967295  // 0 to 4,294,967,295
integer:64u hugeUnsigned = 18446744073709551615  // 0 to 18,446,744,073,709,551,615
```

Plain `integer` is 64-bit and `integer:64` is the same type. `integer:32` is the explicit 32-bit form; `integer:8` and `integer:16` are smaller still. Arithmetic on the sized forms is computed in `integer`, and the result is checked when it is stored back into a sized type.

**A value must fit its integer type.**
A constant that does not fit is a compile error: `integer:8 a = 300` is SEM001 "300 does not fit in integer:8 (-128 to 127)". A value computed at run time that does not fit raises the catchable error "<value> does not fit in <type>" (RUN003).

### Number Precision Modifiers

```clean
// Standard number (64-bit double precision, about 15 decimal digits)
number standard = 3.141592653589793

// 32-bit single precision (about 7 decimal digits)
number:32 singlePrecision = 3.14

// 64-bit double precision (same as standard number)
number:64 doublePrecision = 3.141592653589793
```

### When to Use Precision Modifiers

**Use the default sizes unless you have a reason not to.**

- **`integer:32`**: a value that must stay 32-bit, for example to match a host value or to halve the memory of a large list.
- **Unsigned** (`integer:32u`, `integer:64u`): values that are never negative and need the extra range, or that must match an unsigned host value (`integer:8u` for octets).
- **`integer:16`**, **`integer:8`**: medium or small counters and flags, where memory is tight.
- **`number:32`**: graphics and real-time work, where speed matters more than precision.

```clean
functions:
	void demonstratePrecision()
		integer population = 8000000000     // the standard integer holds it
		integer:16 portNumber = 8080        // small, memory-efficient
		number:32 screenX = 1920.0          // graphics: speed over precision
```

## Composite & Generic Types

**Collections are built from other types; `T` stands for the element type.**

| Type syntax | What it is | Example |
|-------------|------------|---------|
| `list<T>`  | A resizable list of `T` | `list<string>` |
| `matrix<T>` | A 2-D list of lists of `T` | `[[1.0, 2.0], [3.0, 4.0]]` |
| `pairs<K, V>`  | Key-value container | `{ daily: 100 }` |
| `any`         | Any value; it must be converted before typed use ([below](#the-any-type)) | JSON, plugin returns |

- A `pairs` key is always a `string`: `pairs<integer, string>` is `IDX003` ("a pairs key must be a `string`: write `pairs<string, V>`"). A key written in a `{ }` literal is a name or quoted text only; `{ 1: "a" }` is SYN002 (decision 2.9).
- `list`, `matrix` and `pairs` always take their type arguments: a bare `list`, `matrix` or `pairs` is SYN002 — write `list<any>`, `matrix<any>`, `pairs<string, any>` (`cln migrate` rule `type-arguments`).
- `any` is meant for values whose type cannot be known at compile time: plugin returns, JSON, external data.
- A `list`, `matrix` or `pairs` is shared, never copied: storing it in another variable, passing it to a function or method, keeping it in a field or another collection, or handing it to a `later` or `background` call gives the same collection. An item added, removed or set through one name is seen through all of them, however much the collection grows. To get a separate collection, copy its items into a new one.

**Lists are zero-indexed: `items[0]` is the first element.**
An element is read with `items[i]` and written with `items[i] = x`; there is no `get`, `set` or `at` method (`FUNC001`). An index outside `0 .. length() - 1` stops the program with "index <i> is outside a list of length <n>" (the trap RUN022); `onError` never sees it. Check `length()` first when an index may be out of range.

```clean
list<string> names = ["Ana", "Ben"]
string first = names[0]      // result: "Ana"
names[1] = "Bea"
integer third = [1, 2][5]    // stops the program: index 5 is outside a list of length 2
```

> **Decided:** one way to read and write an element (decision TYP-07).

## Optional and none

**`T?` is a value that is either a `T` or absent; the absent value is `none`.**

There is no `null` (decision 1.6). `none` is not a type name: you cannot write it where a type is expected.


- **A plain `T` never holds `none`.** `integer x = none` is SEM001 "none cannot be used as integer: a plain integer is never none". Only an optional type, or `any`, accepts `none`.
- **A `T` fits where a `T?` is expected**, with no conversion: `string? nickname = "Ana"`.
- **An optional field without an initial value holds `none`.** An optional variable declared without a value follows the variable rule: it must be set before it is read (SCOPE006, [below](#type-annotations-and-variable-declaration)).
- **`any?` and `void?` are not types** (SYN002): `any` already holds `none` and `void` has no value. Write `any` / `void` (`cln migrate` rule `optional-any`).

**A `T?` is used as a `T` only after one of three steps.**
Any other use where a `T` is needed is SEM001: "value of type 'integer?' might be none", "may be none, so indexing it needs it unwrapped", "may be none, so calling its method 'length' needs it unwrapped".

| Step | Result | When the value is `none` |
|------|--------|--------------------------|
| Give a fallback: `name default "Guest"` | A `T` | The fallback is used |
| Assert it: `name!` | A `T` | The program ends with RUN004 "Reference error: `!` was applied to none" |
| Test it: `if name isnt none` | A `T` inside the branch | The branch does not run |

**After `if name isnt none`, `name` is a `T` inside the branch** (and inside the `else` branch of `if name is none`), until the branch assigns it. `if name != none` and `if name == none` are SEM004: test absence with `isnt none` / `is none` (decision 1.3).

**Using a `T?` as a `T` is an error with the code of the place it is used in:** stored into a `T` is SEM001 "type mismatch in assignment", passed as an argument SEM016, returned SEM015, used with an operator SEM004, and indexed with `[...]` IDX005 "cannot index `items` because it may be `none`".

`!` and `default` on a plain value are allowed and do nothing: with `integer x = 5`, `x!` is `5` and `x default 0` is `5`.

```clean
functions:
	string greet(string? nickname)
		if nickname isnt none
			return "Hi " + nickname          // a string here
		return "Hi " + (nickname default "there")
```

## The `any` type

**An `any` value can hold any value. It must be converted, or narrowed by a type test, before it is used as a typed value.**

Any value can be assigned to `any`. Taking a typed value back out is always written: `asX()`, `ClassName.fromData(value)`, or an `is` test that narrows the variable. Every other use is SEM023 ([below](#using-an-any-value-without-converting-it)).

### Where the tag comes from

**At run time an `any` value is a small box that records the kind of value it holds.**

- A typed value put into `any` is boxed by the compiler with its kind: `any a = 42` is an integer, `any b = "hi"` a string. `json.encode(a)` gives `42` and `json.encode(b)` gives `"hi"`.
- JSON parsed by `json.textToData` is boxed by the library: a JSON string is a string, a whole number an integer, any other number a number, an object a pairs, an array a list, `null` is `none`.
- Elements of a list and values of a pairs held in `any` carry their own kind.

The box has eight kinds: none, integer, boolean, number, string, list, object (pairs or class instance) and bytes. An `integer:64u` above 9,223,372,036,854,775,807 becomes an approximate number inside `any`.

`value.typeName()` returns the tag as text: `"none"`, `"integer"`, `"boolean"`, `"number"`, `"string"`, `"bytes"`, `"list"`, `"pairs"` for an object, or the class name of an instance. `value is T` tests it ([Testing](#testing-is)).

JSON has no form for bytes. `json.dataToText` and `json.prettyDataToText` of a value that holds bytes, also inside a list or pairs, raise "the value holds bytes, which have no JSON or text form: convert them with toText() or toList()". Printing an `any` that holds bytes raises the same error.

> **Not ported (class D):** new adds tags for `datetime` and `duration`. These date types are not ported (gaps TYP-03, TYP-04).

### Using an `any` value without converting it

**An `any` value may be used as it is only in these ways.** It may:

- be stored in an `any` variable or field, passed to an `any` parameter, returned from an `any` function, or placed in a `list<any>` or `pairs<string, any>`;
- have a field or element read — `data.user`, `data["key"]`, `data[0]` — which is `any` again, and `none` when the field or element does not exist;
- be given a fallback with `default`, which replaces `none` and is `any` again;
- be tested with `is T`, `is none` or `isnt none` ([Testing](#testing-is)); a tested variable is narrowed;
- be asked `typeName()`;
- be printed with `print(data)` or a placeholder `"{data}"`;
- be converted with `asBoolean()`, `asInteger()`, `asNumber()`, `asString()`, `asBytes()`, `asList()`, `asPairs()` or `ClassName.fromData(value)` ([Converting](#converting)).

**Every other use is SEM023.** That covers operators (arithmetic, comparison, `==`, `!=`, `and`, `or`, `not`, and `+` with text), conditions, every other method (`toString()`, `toInteger()`, `length()`, `get()`, `isEmpty()`, ...), storing it in a typed variable, field, argument, return value or list item, using it as an index or a range bound, and `iterate` over it. The message names the expression and what it was used as: "`data` is `any`; convert it before using it as `integer`", "`data` is `any`; convert it before calling `length()` on it". `data == none` is SEM004, as on any other value: "Test absence with `is none`, not `== none`".

```clean
// cln migrate: keep (fails: SEM023)
any a = 42
integer n = a.asInteger() onError 0    // convert first
print(n + 1)                           // 43
integer bad = a + 1                    // fails: SEM023
```

### Converting

**`asX()` takes a value out of `any` when its tag already is `X`.**

| Call | Returns | Succeeds when the tag is |
|------|---------|--------------------------|
| `value.asBoolean()` | `boolean` | `boolean` |
| `value.asInteger()` | `integer` | `integer`, or a whole `number`, in `integer` range |
| `value.asNumber()` | `number` | `number` or `integer` |
| `value.asString()` | `string` | `string` |
| `value.asBytes()` | `bytes` | `bytes` |
| `value.asList()` | `list<any>` | `list` |
| `value.asPairs()` | `pairs<string, any>` | `pairs` |
| `ClassName.fromData(value)` | `ClassName` | `pairs` whose fields match the class ([below](#whole-objects-fromdata)) |

- Any other tag fails with RUN021, "expected integer, got string", which `onError` handles like any failure. `none` fails every conversion.
- Conversions out of `any` never parse: a string `"42"` is not an integer, and `asInteger()` on it fails. Turning text into a number is `text.toInteger()`.
- `asList()` and `asPairs()` return the collection itself, not a copy: a change made through the `list<any>` / `pairs<string, any>` is seen through the `any`, and the other way round.

```clean
any data = json.textToData("{\"name\": \"Ana\", \"age\": 34}")
string name = data.name.asString() onError "unknown"
integer age = data.age.asInteger() onError 0         // JSON 34 is a whole number: passes
integer bad = data.name.asInteger() onError -1       // tag is string: RUN021, bad = -1
```

**An `any` value never converts by itself.** Assigning it to a typed place (`integer n = data.age`) is SEM023, and `toInteger()`, `toNumber()` and `toString()` are not available on it. A conversion never parses text and never cuts decimals: an `any` holding `"42"` or `3.7` fails `asInteger()` with RUN021.

### Testing: `is`

**`value is T` asks whether a conversion to `T` would succeed.**

- `value is T` is `true` when `value` holds a value its conversion to `T` would accept, and `false` otherwise. `T` is `integer`, `number`, `string`, `boolean`, `bytes`, `list`, `pairs` or a class.
- `value is none` tests for the absent value.
- `value is ClassName` is `true` for an instance of that class or of a descendant.
- `value isnt T` is `not (value is T)`.

**After a true `is` test, an `any` variable is treated as that type inside the branch**, until the branch assigns it:

```clean
functions:
	void describe(any value)
		if value is string
			print(value.length())       // value is a string here
		else if value is integer
			print(value + 1)            // value is an integer here
		else
			print(value.typeName())
```

Only an `any` value or an optional value can be type-tested; an optional value only against `none`. Any other test is SEM004.

### Whole objects: `fromData`

**Every class has a built-in `ClassName.fromData(any value)` that converts a whole object in one step**, unless the class declares its own `fromData`.

The value must be tagged `pairs`. Each field of the class, parent fields first, is filled from the key of the same name:

- a field of a core type is converted by the rule of the table above;
- a `list<T>` field is converted element by element, a `pairs<string, T>` field of a core type or `any` value by value, and a field whose type is a class by that class's own `fromData`;
- an `any` field takes the value as it is;
- a missing key, or a key holding `none`, is accepted only for an optional field (`T?`), which then holds `none`.

Keys the class does not declare are ignored. The constructor does not run.

The first field that does not convert fails the whole call with RUN021. The message names the path to it from the value passed in: `tags[2]: expected string, got integer`, `address.zip: missing`.

```clean
class User
	public:
		string name
		integer age
		list<string> tags
		string? email

functions:
	void load(string text)
		User user = User.fromData(json.textToData(text)) onError:
			print(error.message)
			return
		print(user.name)
```

A field of another type (a `pairs` of class instances, a matrix, a sized integer) is a compile error at the class.

The class's `always:` invariants are checked on the finished object, as after a constructor: a broken one stops the program with `error[RUN005]: Contract violation: always failed in User after fromData` ([Contracts](contracts.md)).

## List Behaviors — Collection Behavior Modifiers

**List behaviors change how a list handles insertions and removals without changing its type.**
A list with a behavior is still a `list<T>`, with the same base methods.

### Behavior Type Syntax

**The behavior is a dot suffix on the type, written in the variable declaration.**

```clean
list<integer>.line numbers = []          // FIFO queue of integers
list<string>.unique visitors = []        // Set of strings (no duplicates)
list<string>.line.unique taskQueue = []  // FIFO queue with uniqueness
```

The canonical behavior suffixes are:
- `.line` — FIFO queue behavior (first in, first out)
- `.pile` — LIFO stack behavior (last in, first out)
- `.unique` — set behavior (no duplicates)
- `.line.unique` — FIFO queue with uniqueness
- `.pile.unique` — LIFO stack with uniqueness

The suffixes may be written in any order (`.unique.line` is accepted). `.line` together with `.pile` is SYN002 "A list cannot be both .line and .pile".

**The behavior is part of the type.**
A list keeps the behavior its variable, parameter or field was declared with. Storing it in a variable of another behavior — `list<integer>.pile p = q` or `list<integer> plain = q` when `q` is a `list<integer>.line` — is SEM001: copy the items into a new list instead. A new list (a literal, the result of a call) fits any behavior.

### Supported Properties

**`.line` — Queue Behavior (FIFO)**

**Elements are added to the back and removed from the front.**

```clean
functions:
	void processTaskQueue()
		list<string>.line tasks = []

		tasks.add("Task 1")       // added to the back
		tasks.add("Task 2")
		tasks.add("Task 3")

		iterate i in 1 to 3
			string currentTask = tasks.remove()  // result: "Task 1" — then "Task 2", then "Task 3"
			print("Processing: " + currentTask)
```

- `add(item)` adds to the **back** of the list.
- `remove()` removes from the **front** of the list.
- `peek()` views the **front** element without removing it.
- Standard list operations (`items[i]`, `length()`) are unchanged.

**`.pile` — Stack Behavior (LIFO)**

**Elements are added to and removed from the same end, the top.**

```clean
functions:
	void undoSystem()
		list<string>.pile actions = []

		actions.add("Create file")    // added to the top
		actions.add("Edit text")
		actions.add("Save file")

		iterate i in 1 to 3
			string lastAction = actions.remove()  // result: "Save file" — then "Edit text", then "Create file"
			print("Undoing: " + lastAction)
```

- `add(item)` adds to the **top** of the list.
- `remove()` removes from the **top** of the list.
- `peek()` views the **top** element without removing it.
- Standard list operations (`items[i]`, `length()`) are unchanged; `items[0]` is still the oldest element.

**`.unique` — Set Behavior (Uniqueness Constraint)**

**Only unique elements are stored; adding a duplicate is silently ignored.**

```clean
functions:
	void trackUniqueVisitors()
		list<string>.unique visitors = []

		visitors.add("Alice")    // Added
		visitors.add("Bob")      // Added
		visitors.add("Alice")    // Ignored (duplicate)
		visitors.add("Charlie")  // Added

		print("Unique visitors: " + visitors.length().toString())  // prints: Unique visitors: 3

		if visitors.contains("Alice")
			print("Alice has visited")
```

- `add(item)` adds only if `item` is not already present.
- `insert(index, item)` and `items[i] = item` do nothing when `item` is already present.
- A list stored in a `.unique` variable keeps the first of each value: `list<integer>.unique u = [1, 1, 2]` holds `[1, 2]`, and `u = u + [2, 3]` holds `[1, 2, 3]`.
- `contains(item)` tests membership.
- Standard list operations remain available.

### Behavior Combinations

**Behaviors combine by chaining dot suffixes on the type.**

```clean
list<string>.line.unique uniqueQueue = []    // FIFO with no duplicates
list<integer>.pile.unique uniqueStack = []   // LIFO with no duplicates
```

### Available Methods

**Every list has the list methods and `items[i]`; `remove()` and `peek()` with no index take the next item of a `.line` or `.pile` list only.**

- On a `.line` list, `remove()` and `peek()` use the front; on a `.pile` list, the top.
- On a plain or `.unique` list they are SEM022: "the next item" has a meaning only for a queue or a stack. Write what you mean: `removeLast()` / `last()` for the end, `remove(0)` / `first()` for the front.
- `remove(index)` and `removeLast()` remove by position on any list.

`cln migrate` rewrites the old form (rule `list-next`): on a plain list `items.remove()` → `items.removeLast()` and `items.peek()` → `items.last()`; on a `.unique` list `items.remove(0)` and `items.first()`.

### Performance Characteristics

**Behavior operations are meant to take constant time.**
- `.line` and `.pile`: `add`, `remove` and `peek` are documented as O(1).
- `.unique`: `add` and `contains` are documented as O(1), hash-based.

These figures come from the old specification; they were not measured for this document.

### Complete Example

```clean
start:
	// Line behavior (FIFO queue)
	list<integer>.line lineList = []
	lineList.add(1)
	lineList.add(2)
	lineList.add(3)

	integer first = lineList.remove()   // result: 1 — first in, first out
	integer second = lineList.remove()  // result: 2

	// Pile behavior (LIFO stack)
	list<integer>.pile pileList = []
	pileList.add(10)
	pileList.add(20)
	pileList.add(30)

	integer top = pileList.remove()     // result: 30 — last in, first out

	// Unique behavior (set)
	list<integer>.unique uniqueList = []
	uniqueList.add(100)
	uniqueList.add(200)
	uniqueList.add(100)  // Ignored (duplicate)

	boolean hasHundred = uniqueList.contains(100)  // result: true
	integer listSize = uniqueList.length()         // result: 2 — no duplicates
```

## Type Annotations and Variable Declaration

**Variables are declared type first: the type, then the name, then an optional value.**

```clean
integer count = 0
number temperature = 23.5
boolean isActive = true
string name = "Alice"

// Declared without a value: must be set before it is read
integer sum
string message
```

**A variable declared without a value holds nothing until it is set.**
It must be set on every path before it is read; a read that some path reaches unset is SCOPE006 "`sum` may be read here before it is set". There is no zero value for such a variable ([Statements](../syntax/statements.md#variable-declaration)).

## Type Conversion

**A few conversions happen on their own; every other conversion is an explicit method call.**

**Implicit conversions:**
- `integer` → `number`, wherever a `number` is expected, with no warning. An `integer:64` beyond 2^53 in size loses its lowest digits (`9007199254740993` becomes `9007199254740992`).
- In arithmetic that mixes an `integer` and a `number`, the `integer` is converted and the result is a `number`: `price * 2` is a `number` when `price` is.
- Same-sign, wider types → OK: an `integer:8` fits where an `integer:32` is expected, and an `integer:16u` where an `integer:32u` is.

```clean
integer:8 small = 100
integer:32 wide = small         // same sign, wider: implicit
number total = wide * 1.5       // integer mixed with number: a number
```

**Narrowing is written with the conversion method; the declared type picks the size.**
A value stored into a smaller size or the other signedness — in a declaration, assignment, argument, return value, field or list element — is converted with `.toInteger()` or `.toNumber()`. A value that does not fit is a failure `onError` handles ("300 does not fit in integer:8"). An unsigned value stored into a wider signed type needs no method, because every value fits (`integer:16u` into `integer:32`, `integer:32u` into `integer`); the same width (`integer:32u` into `integer:32`) still needs `.toInteger()`.

```clean
integer big = 300
integer:8 small = big.toInteger() onError -1   // -1: 300 does not fit
number tenth = 0.1
number:32 single = tenth.toNumber()            // 0.10000000149011612
```

Without the method it is SEM001 "Narrowing assignment: `integer` is not narrowed to `integer:8` on its own: write `big.toInteger()`". A constant that fits (`integer:8 x = 100`, `number:32 y = 0.1`), a value whose declared type already fits, and arithmetic on such values (`integer:8 c = a + b` of two `integer:8`) need no method. A `number:32` keeps 32-bit precision: every value stored into it is rounded.

> **Decided:** a narrowing is written `value.toInteger()` / `value.toNumber()` and the declared type picks the size (decision TYP-05, 2026-12-07).

**A list value keeps its item type.** A list is shared, never copied, so a list stored where a list of another item type is expected is SEM001 "A `list<integer>` is not a `list<number>`". This covers:

- `list<integer>` where a `list<number>` is expected: the items are stored differently, so it needed a hidden copy, and writes to one list would not reach the other;
- any typed list where a `list<any>` is expected (`list<integer>`, `list<string>`, a class list), for the same reason;
- a list of a child class where a list of its parent is expected (`list<Dog>` as `list<Animal>`): through the `Animal` name a `Cat` could be added to the dog list.

A list of a class is still accepted as an argument where a list of a capability it has is expected (`list<Todo>` as `list<Persist>`), so library helpers such as `Database.saveAll(todos)` keep working. Inside the function such a parameter can be read, iterated and passed on, but it cannot get new items (`add`, `insert`, `items[i] = value`) and it cannot be stored in a variable or field or returned: each is SEM001, because another `Persist` would end up in the caller's `list<Todo>`. To build a result, copy the items into a new `list<Persist>` and return that. Stored in a variable or field (`list<Persist> all = todos`), a `list<Todo>` is SEM001 like a parent-class list.

> **Decided:** a capability-list parameter cannot get new items, and a class list becomes a capability list only as an argument (developer decision 2026-12-22, compiler issue #228).

Declare the list with the wider item type from the start (`list<Animal> animals = [Dog("rex")]`), or copy the items into a new list with `iterate` and `add`. A list literal (`list<number> xs = [1, 2]`) is new and takes the target type.

> **Decided:** `+` joins text with text only; `"Age: " + 3` is `SEM004`, write `"Age: {age}"` (decision 2.4).

**Explicit conversions (all require parentheses):**
```clean
value.toInteger()   // convert to integer
value.toNumber()    // convert to floating-point
value.toString()    // convert to string
value.toBoolean()   // convert to boolean
```

**Examples:**
```clean
integer num = 42
number numFloat = num.toNumber()      // converts 42 to 42.0
integer piInt = 3.14.toInteger()      // converts 3.14 to 3 (truncated)
boolean flag = 0.toBoolean()          // converts 0 to false
boolean nonZero = 5.toBoolean()       // converts 5 to true
```

`true.toInteger()` is `1`, `true.toNumber()` is `1.0`, and `"true".toBoolean()` is `true` (text accepts only `"true"`, `"false"`, `"1"` and `"0"`).

**Converting text parses it.**
`"42".toInteger()` is `42`. Text that is not a number of that type — `"abc".toInteger()`, `"3.5".toInteger()` — raises a catchable error `onError` handles. Values held in `any` are never parsed: they convert only with `asX()` ([Converting](#converting)).

```clean
integer id = "x7".toInteger() onError 0    // result: 0
```

## Across the host boundary

**Each Clean type maps to a WebAssembly value type when it crosses to the host.**

Bridge functions are declared in a plugin's `plugin.toml` `[bridge]` section, with parameter and return types written as Clean type names or WASM names (`"integer"`, `"number"`, `"string"`, `"boolean"`, `"bytes"`, `"i32"`, `"i64"`, `"ptr"`, `"any"`).

| Clean type | WASM type at the boundary |
|------------|---------------------------|
| `integer` | `i32` |
| `integer:64` | `i64` |
| `number` | `f64` |
| `number:32` | `f32` |
| `boolean` | `i32` (`0` false, `1` true) |
| `string` | two `i32`: pointer to the length-prefixed text, and its length |
| `bytes` | one `i32`: pointer to the length-prefixed octets (never a pointer and length pair) |

> **Not ported (class D):** new maps Clean types to WIT types (`s64`, `s32`, `u8`, `f64`, `f32`, `list<u8>`, `u64` for `duration`). Old uses core WebAssembly types and `plugin.toml` declarations; WIT needs the new component-model host interface. Gap TYP-27.
