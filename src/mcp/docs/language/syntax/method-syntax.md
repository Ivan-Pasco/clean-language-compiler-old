# Method-Style Syntax

**Status:** Old toolchain (compiler 0.33.199)
**Mirrors:** new specs language/syntax/method-syntax.md (working specs copied 2026-12-04)
**Audience:** Clean developers, standard-library authors.
**Scope:** When an operation is called as a method (`value.operation()`), as a namespace function (`module.operation(a, b)`) or as an operator, as the old compiler actually behaves.
**Related:** [Specification 1.0 — Method-Style Syntax (archived)](../../archive/specification-1.0/17-method-style-syntax.md), [Core library](../stdlib/core.md), [Gap report](../../../convergence/gaps/method-syntax.md).

**In short:** an operation on one value is a method on that value: `text.length()`. An operation with no single owner is a namespace function: `math.max(a, b)`. The old compiler states the "one name, one calling style" rule but still accepts several second names and second calling styles (`string.length(text)`, `.size()`, `.push()`, `math.pow`, `list.join`); they are listed below as differences.

Clean Language follows the "one way to do things" principle.

## Method Style — The Primary Pattern

When an operation acts on a specific value, use method-style syntax. The value comes first, followed by a dot and the operation name:

```clean
start:
	// String operations
	string text = "Hello World"
	integer length = text.length()             // 11
	string upper = text.toUpperCase()          // "HELLO WORLD"
	string lower = text.toLowerCase()          // "hello world"
	string trimmed = "  hi  ".trim()           // "hi"
	boolean found = text.contains("World")     // true
	list<string> words = text.split(" ")       // ["Hello","World"]
	string cleaned = text.replace("Hello", "Hi")  // "Hi World"

	// List operations
	list<integer> numbers = [1, 2, 3]
	integer count = numbers.length()           // 3
	boolean empty = numbers.isEmpty()          // false
	numbers.add(4)
	numbers.remove(0)                          // numbers is [2,3,4]
	boolean has = numbers.contains(2)          // true
	list<integer> sorted = numbers.sort()      // [2,3,4]

	// Value conversions
	integer age = 25
	string ageText = age.toString()            // "25"
	number decimal = age.toNumber()            // 25 as a number
```

A method can be called on a literal too: `5.toString()`, `"42".toNumber()`, `list.range(1, 3).length()`.

Object fields and methods use the same dot form: `user.name`, `user.age`, `user.toString()`, `user.deposit(100)`. In the old compiler, class fields and methods are private by default, so a field or method read from outside the class must sit under `public:` (classes doc).

**Test:** Can I read the call as "*subject-verb-object*" where the value is the subject? Then it is method style.
- `text.length()` — "text has length"
- `numbers.add(4)` — "numbers add 4"
- `user.toString()` — "user converts to string"

Every method has one name. The second names are `FUNC001` with a message that names the one form: `.size()` (write `length()`), `.push(x)` (`add(x)`), `.pop()` (`removeLast()`), `.replaceAll(a, b)` (`replace(a, b)`, which replaces every match), `.get(i)` / `.set(i, x)` (`items[i]`, `items[i] = x`, on lists and pairs), `.concat(b)` (`a + b`) and `.isNotEmpty()` (`not x.isEmpty()`). A string method has no namespace form: `string.length(text)` is `FUNC001` "`string.length(text, ...)` was removed: call the method, `text.length(...)`".

> **Decided:** one name and one calling style per operation; `cln migrate` rewrites the second names and the namespace copies (decisions MTH-05, MTH-06, TYP-07, STD-09).

Numbers have no math methods: `x.abs()`, `n.round()`, `n.floor()` and `n.ceil()` are `FUNC001` with the help "Use the math function: `math.abs(x)`" (or `math.round(x)`, ...), and `x.keepBetween(1, 5)` is `FUNC001`. The absolute value is `math.abs(x)`.

> **Decided:** numbers have no math methods; `x.abs()` is removed, `math.abs(x)` stays (decision MTH-07).

## Namespace Functions — For Utilities Only

Namespace functions are used only when an operation does not belong to a single value — typically utility functions with multiple independent inputs:

```clean
start:
	// Math utilities (no single owner)
	print(math.sqrt(16))        // 4
	print(math.max(10, 20))     // 20
	print(math.abs(-5))         // 5

	// Creating new collections
	list<integer> r = list.range(1, 10)   // [1,2,3,4,5,6,7,8,9,10]
	list<integer> f = list.fill(5, 0)     // [0,0,0,0,0]
```

`list.range(start, end)` includes both ends and counts down when `start > end`.

**Test:** Do I have to pick a "subject"? If the operation reads naturally as `module.action(inputs)` without any input being privileged, it is namespace style.
- `math.max(10, 20)` — neither number is the "subject"
- `list.range(1, 10)` — creates a new list from two integers, no existing list to be the subject
- `list.fill(5, 0)` — creates a new list from a size and a value

A method-only operation has no namespace form: `list.length(items)` and `list.sort(items)` are FUNC001 (`Function 'list.length' not found`). The `list.` namespace holds only `range` and `fill`; `list.concat`, `list.join`, `string.concat` and `string.join` are `FUNC001` with a message that names the one form.

> **Decided:** no `string.concat`, `string.join`, `list.concat` or `list.join` (decision MTH-01).

## Joining Strings and Lists

Joining has one form for each kind of value:

- Two strings join with the operator `+`: `"Hello" + " World"`.
- Two lists of one element type join with `+` into a new list; neither list changes. Lists of different element types are an error.
- A `list<string>` joins into one string with the method `words.join(sep)`, which puts `sep` between each two elements. `join` on a list of another element type is `FUNC001`.

```clean
start:
	print("Hello" + " World")                 // Hello World
	list<string> words = ["a", "b", "c"]
	print(words.join(", "))                   // a, b, c
	list<integer> a = [1, 2]
	list<integer> b = [3]
	print(a + b)                              // [1,2,3]
```

> **Decided:** `+` joins two lists, `words.join(sep)` joins a list of strings (decisions MTH-02, MTH-03).

## The Rule

- If the operation acts **on a value** → use method style: `value.operation()`
- If the operation **creates something new** from multiple inputs → use namespace: `module.operation(a, b)`
- Every operation has **one name** — no aliases, no shortcuts, no alternate forms

The compiler enforces the third bullet: the second names and forms listed in the sections above are `FUNC001`, each with a message that names the one form.

## Why This Rule Exists

**One name, one call site.** Without this rule, a language accumulates duplicates: `concat(a, b)`, `a.concat(b)`, `String.concat(a, b)`, `a + b`. Clean Language picks one form for each operation and forbids the others. This makes code:

- **Uniform to read** — you know how to spell any operation without checking docs.
- **Uniform to search** — grepping for `.length()` finds every length check in the codebase.
- **Uniform for tooling** — the LSP has one signature to autocomplete, not three.

Bare global names are rejected: `abs(-5)`, `toString(5)` and `length("ab")` are SEM002 (`Function 'abs' not found`). There is no `math.add` (`math.add(1, 2)` is FUNC001).

**Exponentiation is `^`.** Basic arithmetic uses operators (`+`, `-`, `*`, `/`, `^`, `%`); advanced math uses `math.` functions; there is no `math.add`, `math.multiply` or `math.divide`.

`math.pow(a, b)` is `FUNC001` "`math.pow(a, b)` was removed: write `a ^ b`".

> **Decided:** powers use `^` only (decision MTH-04).

## Quick Reference

| Category | Style | Example |
|----------|-------|---------|
| String operations on a string value | method | `text.length()`, `text.toUpperCase()` |
| List operations on a list value | method | `items.add(x)`, `items.length()` |
| Value conversion | method | `age.toString()`, `text.toNumber()` |
| Object property / method | method | `user.name`, `user.deposit(100)` |
| Math functions | namespace | `math.sqrt(x)`, `math.max(a, b)` |
| Basic arithmetic | operator | `a + b`, `a * b`, `a ^ b` |
| List creation utilities | namespace | `list.range(1, 10)`, `list.fill(5, 0)` |
| Joining two strings | operator | `a + b` |
| Joining two lists | operator | `a + b` |
| Joining a list of strings into a string | method | `words.join(sep)` |
