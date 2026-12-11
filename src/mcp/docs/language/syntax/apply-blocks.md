# Apply-Blocks

**Status:** Old toolchain (compiler 0.33.202)
**Mirrors:** new specs language/syntax/apply-blocks.md (working specs copied 2026-12-04)
**Audience:** Clean developers, compiler maintainers.
**Scope:** The `identifier:` shorthand that applies a function call or a type to each indented line.
**Related:** [Statements](statements.md), [File Structure](file-structure.md).

**In short:** an apply-block writes `identifier:` once and applies it to each indented line below. With a function or method, each line becomes one call. With a type, each line becomes one variable declaration.

**Apply-blocks are statements.** They are written inside `start:`, inside a function or method body, and (typed blocks only) inside `state:`. An apply-block at the top level of a file is `SYN002`.

## Function Calls

**Apply-blocks work with any function or method that takes a single argument.** Each indented item becomes one call, in order:

```clean
start:
	list<integer> items = []
	items.add:
		1
		2
		3
	// Equivalent to:
	// items.add(1)
	// items.add(2)
	// items.add(3)
	print(items.length())
```

The same works with your own functions:

```clean
start:
	show:
		"a"
		"b"

functions:
	void show(string v)
		print("> {v}")
```

Each item is any expression (`1 + 2`, `x.toString()`). Each call is type-checked like a normal call: an item of the wrong type is `SEM001`, and a function that needs more than one argument is `FUNC002` ("expects 2 argument(s) but 1 were provided").

The target returns nothing: each result would be dropped, so a target that returns a value is `SEM001` ("`math.sqrt:` returns number, so it cannot head an apply block: each result would be dropped").

**`print:` is not an apply-block.** It looks like one, but it is a **separate syntactic construct** with its own semantic rule (SYN008). A `print:` block prints each indented value one per line, exactly as one `print(x)` per line would.

For printing multiple values, use the `print:` block:

```clean
start:
	integer x = 5
	print:
		"First line"
		x
		x.toString()
```

Every item must be an expression. An empty `print:` block — nothing indented under it, or only a comment — is `SYN008` ("print: block must contain at least one expression"), and so is an item that is a statement (`x = 2`: "print: block items must be expressions, not statements").

## Variable Declarations

**A typed apply-block declares several variables of one type.** The type is written once, and each indented line declares one variable as `name = value`. A single variable is declared on its own line (`integer count = 0`).

```clean
start:
	integer:
		count = 0
		maxSize = 100
		currentIndex = -1
	// Equivalent to:
	// integer count = 0
	// integer maxSize = 100
	// integer currentIndex = -1

	string:
		name = "Alice"
		version = "1.0"
	// Equivalent to:
	// string name = "Alice"
	// string version = "1.0"
```

Rules the old compiler applies:

- Any type a single declaration accepts can head a typed block, written in full: `integer:`, `any:`, `integer:8:`, `integer?:`, `list<string>:`, `pairs<string, integer>:`, a class name such as `Point:`.
- Each line follows the rules of a single declaration: a line with only a name (`count`) declares the variable without a value, and it is set before it is read.
- One variable per line; `a = 1, b = 2` on one line is `SYN001`.
- Each value is checked against the block's type (`integer:` with `a = "hello"` is `SEM001`).
- A name already declared in the same scope is `SCOPE002`.
- A typed block is allowed in `state:` (one state variable per line), in `start:` and in function bodies. At the top level it is `SYN002`.

> **Decided:** any declarable type heads a typed block, written in full (decision APB-02).

## Constants

**`constant:` is not an apply-block; it is listed here because it looks like one.**

A constant is a named value fixed at build time. Constants are declared in the file's top-level `constant:` section, which stands with `state:` after `start:` ([File Structure](file-structure.md)). Each line is a type, a name and a value.

```clean
start:
	print(MAX_SIZE)
	print(area(2.0))

constant:
	integer MAX_SIZE = 100
	number PI = 3.14159
	string VERSION = "v" + "1.0"
	integer DOUBLE = MAX_SIZE * 2

functions:
	number area(number r)
		return PI * r * r
```

- Every function and method of the file reads the constants; a read is the value itself.
- A value uses only literals, the operators `+ - * / % ^`, comparisons, `and`, `or`, `not`, and the constants above it. Anything computed when the program runs (`math.random()`, a variable, a call) is `SEM029` ("Constant 'LIMIT' must be fixed at build time: ...").
- A constant is an `integer`, `number`, `string` or `boolean`; another type is `SEM029`. An `integer` value written for a `number` constant becomes a number.
- Each line must start with a type; `MAX = 5` is `SYN001`. Any name style is accepted.
- A constant is never assignable: `MAX_SIZE = 5` is `SCOPE006` ("Cannot assign to constant 'MAX_SIZE'").
- No parameter, variable, loop variable, field or state variable of the file takes a constant's name (`SEM003`), and a name is declared once.
- A file has one `constant:` section (`SYN002` for a second one). Constants belong to their file: another file does not read them.

A `constant:` block inside `start:` or a function body is `SYN002` ("A `constant:` block inside a function was removed: declare the values at the top level in `constant:`, or as variables here"); `cln migrate` turns its lines into variables. A `constant:` block inside `state:` is `SYN002` too.

> **Decided:** constants live in one top-level `constant:` section with values fixed at build time; `constant:` inside a body was removed (decision 3.1, APB-05, APB-06, APB-07).
