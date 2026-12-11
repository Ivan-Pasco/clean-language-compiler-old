# Functions

**Status:** Old toolchain (compiler 0.33.204)
**Mirrors:** new specs language/functions.md (working specs copied 2026-12-04)
**Audience:** Clean programmers declaring and calling functions
**Scope:** The `start:` block, `functions:` blocks, generic functions, signatures and headers, defaults, named arguments, calls, automatic return, background and keyword-prefixed functions
**Related:** [Statements](syntax/statements.md), [Expressions](syntax/expressions.md), [File Structure](syntax/file-structure.md), [Lexical Structure](syntax/lexical.md)

**In short:** every ordinary function is declared in a `functions:` block, usually with its return type first; a function with no return type returns nothing. A program starts running at its `start:` block, which is not a function. Functions are called by name; they are not values. A function with a result returns it with `return`.

All examples use tab indentation, which the old compiler requires (`SYN003` for spaces). The old compiler wants `start:` before `functions:` (`SYN007`), so examples put `start:` first.

## When to use top-level functions

**What top-level functions are for depends on the size of the program.** A top-level function is one written in a `functions:` block outside any class.

- **Scripts and small single-file programs** may use top-level functions for all their logic.
- **Multi-file applications** put domain logic in classes. Their top-level functions stay small, reusable helpers: maths, construction helpers, algorithms.
- Either way, keep top-level functions stateless and free of side effects where possible.

This is guidance, not a compiler rule.

## The Start Block (Entry Point)

**A program starts running at its `start:` block.** The block is written with a colon followed by indented code:

```clean
start:
	print("Hello, World!")
	integer x = 42
	print(x)
```

**Rules for `start:`:**
- Use block syntax with a colon, not parentheses. `start(integer x):` is `FUNC006` ("`start:` takes no parameters").
- Must be at the top level, before `functions:` and classes (`SYN007` otherwise).
- At most one `start:` block per file; a second one is `SYN012` ("A program has one 'start:' block; the first is declared at line 1").
- Library modules can skip `start:` entirely.
- `start:` returns nothing. A bare `return` ends it early; `return <value>` is `FUNC007` ("`start:` returns no value").

> **Decided:** `start:` stays near the top of the file, before `functions:` and classes (decision 2.1 of batch 1, FUN-02).

**The `start:` entry block is unrelated to the `start` keyword of `later T name = start f()`.**

## Functions Blocks (Required)

**All ordinary functions are declared in a `functions:` block.** This is the only syntax for declaring them; `function integer f()` is `SYN002` ("declare functions in a `functions:` block").

```clean
start:
	print(add(5, 3))
	print(multiply(2, 4))
	print(square(7))
	printMessage()

functions:
	integer add(integer a, integer b)
		return a + b

	integer multiply(integer a, integer b)
		description "Multiplies two integers"
		return a * b

	integer square(integer x)
		return x * x

	void printMessage()
		print("Hello World")
```

Two functions in a file may not share a name, even with different parameter types: the second is `SEM003` ("Function 'f' is defined in ... and again in ...").

Functions are private to their file unless placed under a `public:` sub-section of the `functions:` block.

## Generic Functions

A function that works the same way on values of any type uses a **type parameter**: a type name of exactly one uppercase letter (`T`, `K`, `V`) written in its parameter or return types. It needs no declaration, and it belongs to that one function. Because a one-letter type name always means a type parameter, a class name has at least two characters ([Classes](types/classes.md)).

```clean
start:
	string greeting = identity("hello")     // T is string
	integer top = first([3, 1, 2])          // T is integer
	list<number> zeros = repeat(0.5, 3)     // T is number
	print(greeting)
	print(top)
	print(zeros)

functions:
	T identity(T value)
		return value

	T first(list<T> items)
		return items[0]

	list<T> repeat(T value, integer times)
		list<T> result = []
		iterate i in 1 to times
			result.add(value)
		return result
```

- **At each call**, every type parameter takes the type of the arguments in its positions. Arguments that give it two different types are `SEM016` ("the arguments give type parameter `T` two types: `integer` and `string`"), and so are arguments that do not tell its type, such as an empty list literal. The result has the type the return type names with the parameter filled in, so it needs no conversion: `integer x = identity("s")` is `SEM001`.
- **Every type parameter appears in at least one parameter.** One that appears only in the return type has nothing to take its type from, and is `SEM007` ("type parameter `T` has no parameter to take its type from").
- **Inside the body**, a value of type `T` can be stored, passed where a `T` (or an `any`) is expected, returned, and placed in a `list<T>` or `pairs<string, T>`. Any other use — an operator, a method call, a field, use as another type — is `SEM004`, because not every type supports it: `v + v` in `T dbl(T v)` is "an operator is not available on a value of type parameter `T`".
- Only a function in a `functions:` block has type parameters. A one-letter type in a class method is `SEM009` ("Undefined type 'T': a one-letter type is a type parameter, and only a function declared in a `functions:` block has type parameters"), and there are no generic classes.
- The old compiler builds one copy of a generic function for each set of types it is called with (the copy for strings is named `identity<string>` in the module). How it is built never changes what the program means.

For a value whose type is not known until the program runs, use `any` ([The `any` type](types/type-system.md#the-any-type)), not a type parameter.

## Functions Are Not Values

**A function is called, never stored or passed.** There are no lambdas (`(x) => x + 1` is `SYN002`), no function return type and no function-typed variable or parameter. The `handler` type of earlier versions was removed: `handler h = sayHi` is `SYN002` ("The `handler` type was removed: functions are not values; call the function by name"). Code that a library plugs in is a class that claims a capability.

> **Decided:** functions are not values; the `handler` type was removed (decision 2.6 of batch 2, FUN-04).

Capabilities work as in the new doc. A class that claims a capability must make the matching method public; a private one is `SEM011` ("fulfils capability 'Check' but is private"):

```clean
start:
	StrongPassword p = StrongPassword()
	print(p.check("abcdefghijklm"))

can Check:
	boolean check(string value)

class StrongPassword can Check
	functions:
		public:
			boolean check(string value)
				return value.length() >= 12
```

## Function Signature Syntax

**A function declaration writes its return type first.** The name and the parameters follow.

```clean
start:
	print(add(1, 2))

functions:
	integer add(integer a, integer b)
		return a + b
```

**Every function names its return type; a function that returns nothing names `void`.**

```clean
start:
	hello()

functions:
	void hello()
		print("no return value")
```

A function without a return type is `SYN002`: ``Function `hello` has no return type: write `void hello(...)` when it returns nothing``. `cln migrate` writes the `void` (rule `return-type`).

**A capability method signature is written type-first too, with no body,** inside a `can` block (example above).

There is one signature form; there is no arrow and no `returns` clause. `-> integer` and `returns integer` after the parameter list are both `SYN002`.

## Function Header

**A function body may open with optional lines that describe it:**

- `description "..."` — what the function is for, in one sentence.
- `spec "..."` — a document path for AI tooling.
- `before:` — a block of preconditions, one per line, checked when the function is called.
- `after:` — a block of postconditions, checked when it returns; `result` names the returned value.

```clean
start:
	print(divide(7, 2))

functions:
	integer divide(integer a, integer b)
		description "Divides a by b"
		spec "specs/math/divide.md"
		before:
			b != 0
		after:
			result * b + a % b == a
		return a / b
```

A broken `before:` line stops the program: `error[RUN005]: Contract violation: before failed at divide:9` ([Contracts](types/contracts.md)).

The contract blocks have a fixed place: `before:` then `after:`, after `description` and `spec`, before any code; out of place is `CLASS005`. `description` comes first: a `description` after a `spec`, after code or a second time is `CLASS005` ("`description` must come first in the function header, before `spec`, `before:`, `after:` and the code"). A `spec` line anywhere but the header is `SYN002` ([AI-Assisted Development](ai.md)). The one-line `require` / `ensure` were removed: `require b != 0` is `SYN002` ("`require` was removed: write the condition in a `before:` block at the top of the function"); `cln migrate` moves them into the blocks.

> **Decided:** contracts are `before:` / `after:` blocks in a fixed place in the header (decision 2.8, CON-01, CON-05).

**Parameters and their defaults are written only in the signature.** The `input` block and the one-line `input integer n` in a function body were removed: each is `SYN002` ("`input` blocks were removed: write every parameter, with its default, in the function's signature"). `cln migrate` lists each one as a to-do (rule `input-block`).

## Default Parameter Values

**A parameter may have a default value, written in the signature.** A parameter with a default may be left out of a call.

### Function Parameter Default Values

```clean
start:
	print(greet())
	print(greet("Alice"))
	print(formatPrice(9.5))
	print(formatPrice(9.5, "EUR"))
	logMessage("System started")
	logMessage("Error occurred", "ERROR")

functions:
	string greet(string name = "World")
		return "Hello, " + name

	string formatPrice(number amount, string currency = "USD")
		return currency + " " + amount.toString()

	void logMessage(string message, string level = "INFO")
		print("[" + level + "] " + message)
```

### Usage Examples

The program above prints:

```
Hello, World
Hello, Alice
USD 9.5
EUR 9.5
[INFO] System started
[ERROR] Error occurred
```

### Default Value Rules

**A default value can be any valid Clean expression** that does not name another parameter: `integer b = a * 2` is `SEM001` ("Variable a not found in type environment").

**A default value must match the parameter's declared type** (`SEM001`, "A value of type string cannot be used as integer", reported at the default value).

**A default value is evaluated at call time, only when the argument is omitted.** If the default is a function call, it runs fresh each time the default is used (tested: `integer a = counter()` prints `called` on every call that leaves `a` out, and not when `a` is given).

**A parameter with a default is optional, and comes after every parameter without one.** `integer f(integer a = 1, integer b)` is `FUNC013` ("parameter `a` has a default, but `b` after it does not: parameters with defaults come last"), for functions, methods and constructors alike.

Valid default values:

```clean
start:
	configure()

functions:
	void configure(integer count = 42, boolean flag = true, number ratio = 3.14, integer calculated = 10 + 5)
		print(count)
```

## Named Arguments

**An argument may be given by the name of its parameter:** `add(a: 1, b: 2)`. Named arguments may come in any order after the positional ones.

```clean
start:
	logEvent("Started", timestamp: true)

functions:
	void logEvent(string message, string level = "INFO", boolean timestamp = false)
		print("[" + level + "] " + message)
```

- The name must be a parameter of the function or constructor (`FUNC008`).
- A name appears at most once in a call (`FUNC009`).
- Positional arguments come first, named ones after (`FUNC010`).
- Every parameter without a default gets exactly one value, positional or named; a parameter with a default may be left out (`FUNC011`).

A call with the wrong number of positional arguments is `FUNC002` ("Function 'add' expects 2 argument(s) but 3 were provided").

## Function Call Syntax

**A function is called by its name followed by its arguments in parentheses**, as in the `functions:` example above. A function from a `functions:` block cannot be called with method syntax: `b.twice()` with a top-level `twice(Box b)` is `FUNC012`, and so is `4.twice()` on a built-in type: call it as `twice(4)`.

## Method Calls (Require Parentheses)

**Every method call writes its parentheses, even with no arguments:** `value.toString()`, never `value.toString`. Without them the compiler looks for a field: `SEM004` ("A value of type integer has no field 'toString'").

## Returning a Value

**A function with a result returns it with `return`.** The last line is never returned by itself.

```clean
start:
	print(addOne(4))
	print(greet("Bo"))

functions:
	integer addOne(integer x)
		return x + 1

	string greet(string name)
		return "Hello, " + name
```

A last line that is a value is `FUNC004` ("A function returns its result with `return`: the last line is not returned by itself"); `cln migrate` writes the `return`. The same holds for a method and for a computed state body. The returned value is checked against the return type: `return "text"` in `integer f()` is `SEM001`.

A `return` with no value in a non-void function is `FUNC005` ("this function returns a value; this `return` gives no value"). A path that ends without a `return` is `FUNC004`.

> **Decided:** automatic return was removed; a function with a result always writes `return` (decision 2.5 of batch 2, FUN-11, FUN-12).

## Background Functions

**`background` is written where the function is called, never on the function.** `void syncCache() background` is `SYN002` ("A function cannot be marked `background`: write `background f()` where you call it").

```clean
start:
	background syncCache()
	print("after")

functions:
	void syncCache()
		print("sync")
```

This prints `after` then `sync`.

> **Decided:** `background` only at the call site; there is no `background` mark on a function (decision 2.7 of batch 2, FUN-14).

## Keyword-Prefixed Function Forms

Not available in the old toolchain. `compiletime integer f()` is `SYN002` ("Unexpected identifier at top level"), and there are no `host interface` blocks or `host function` declarations. Host bridge functions are declared in a plugin's `plugin.toml` `[bridge]` section instead.

> **Not ported (class D):** new has `compiletime` block handlers and `host function` declarations in `host_bridge.cln`. These need the new library architecture (batch 1, Group 3; batch 2 "Not ported"). Gap FUN-15.
