# Semantic Rules

**Status:** Old toolchain (compiler 0.33.238)
**Mirrors:** new specs language/semantics.md (working specs copied 2026-12-04)
**Audience:** Compiler maintainers, and anyone looking up a diagnostic code of the old compiler.
**Scope:** Every language diagnostic of the old compiler: when it fires, its message, and a passing and failing example.
**Related:** [Error Codes](../platform/error-codes.md), [Lexical Structure](syntax/lexical.md), [File Structure](syntax/file-structure.md), [Functions](functions.md), [Classes and Objects](types/classes.md), [Contracts](types/contracts.md), [Error Handling](errors.md), [Grammar](../../spec/grammar/grammar.ebnf)

Every rule has a numbered code. When the old compiler rejects code for a semantic reason, the diagnostic starts with the code in brackets, `error[SEM001]: <message>`, followed by the file position, the source line with a caret under the place, and often a `help:` line. `cln check` type-checks a file without building it; `cln compile` runs every check. The code registry, with the families and their owners, is [Error Codes](../platform/error-codes.md).

**Entry format.** Each rule of the `SYN`, `SEM`, `SCOPE`, `FUNC` and `CLASS` families has:

- **Rule code and name** as the heading.
- **Condition** — when the rule fires in the old compiler.
- **Message** — the text the old compiler prints after `error[CODE]:`, with `{placeholder}` slots, and the `help:` line where it has one.
- **Example (passes)** — code that satisfies the rule.
- **Example (fails)** — code that breaks it. Its first line, `// cln migrate: keep (fails: CODE)`, names the code the old compiler really prints.

Where the old compiler prints a different code than the rule's heading for the same mistake, the entry says so and its failing example names the code that is printed.

> **Not ported (class D):** new gives each rule a headline template, a primary label placed at a span, an optional secondary label and help, and a suggestion with an applicability level (`MachineApplicable`, `MaybeIncorrect`), per the new diagnostic format. The old compiler prints one message, a caret at one place and an optional `help:` line; it offers no machine-applicable fixes. Gap SMR-01.

**Retired codes** are reserved and never reused. Each family lists its retired codes at the end of its section.

**Families.**

| Family | Codes in the old compiler | Section |
|--------|-------|---------|
| `SYN` — syntax | `SYN001`–`SYN012`, `SYN100`, `SYN102` | [§2 Syntax Rules](#2-syntax-rules-syn) |
| `SEM` — semantics and types | `SEM001`–`SEM029` | [§3 Semantic Rules](#3-semantic-rules-sem) |
| `SCOPE` — scope | `SCOPE001`–`SCOPE007` | [§4 Scope Rules](#4-scope-rules) |
| `FUNC` — functions and calls | `FUNC001`–`FUNC013` | [§5 Function Rules](#5-function-rules) |
| `CLASS` — classes and contracts | `CLASS001`–`CLASS014` | [§6 Class Rules](#6-class-rules) |
| `IDX` — index access | `IDX001`–`IDX005` | §7 Index Access Rules |
| `STATE` — state | `STATE003`, `STATE004`, `STATE007`–`STATE009` | §8 State Rules |
| `IMPORT` — imports | `IMPORT001`–`IMPORT006` | §9 Import Rules |
| `PLUGIN` — plugins (new: `LIB`) | `PLUGIN001`–`PLUGIN027` | §10 Library Rules |
| `COM` — compilation | `COM001`–`COM006`, `COM009`, `COM015` | §11 Compilation Rules |
| `BLD` — build | `BLD010`–`BLD017` | §12 Build Rules |
| `RUN` — runtime | `RUN001`–`RUN010`, `RUN012`, `RUN013`, `RUN021`–`RUN023` | §13 Runtime Rules |

---

## 1. Error Codes

The code format, the families, the owning component of each family and the full list of codes with their severity and phase are in [Error Codes](../platform/error-codes.md). This file holds the rule behind each code of the language families: `SYN`, `SEM`, `SCOPE`, `FUNC`, `CLASS`, `IDX`, `STATE`, `IMPORT`, `PLUGIN`, `COM` and `RUN`.

After a syntax error the parser skips to the next top-level line, so one mistake prints one diagnostic.

---

## 2. Syntax Rules (SYN)

### SYN001 — Invalid Token
**Condition:** The lexer met a character that is not valid in Clean source outside strings and comments (`$`, `~`, `` ` ``, `'`, `&`, `;`, a letter outside ASCII such as `é`, ...). It also covers a declared name that starts with `_` (decision 2.6): plugin code may still call the built-in `_` bridge functions, but a program cannot declare such a name.

**Message:** `Invalid character '{char}' at {file}:{line}:{column}`, help `This character is only allowed inside strings, comments and framework blocks.`; for a name, `` `{name}` is not a valid name: a name starts with a letter ``

**Example (passes):**
```clean
start:
	integer total = 1 + 2
	print(total)
```

**Example (fails — SYN001):**
```clean
// cln migrate: keep (fails: SYN001)
start:
	integer total = 1 $ 2
```

A token that is valid but stands in the wrong place is [`SYN002`](#syn002--unexpected-token), not `SYN001`.

### SYN002 — Unexpected Token
**Condition:** A token appears where the grammar does not allow it. Most forms removed during the convergence are `SYN002`, each with a message that names the form to write instead. Among them:

- any token the grammar does not allow at its place, such as an extra `)` in `add(2, 3))` (`Expected a new line after the statement, found RightParen`)
- a `+` in front of a value — `` There is no unary plus: `+x` is not an expression ``
- `null` — `` `null` is not a Clean word: write `none` `` (decision 1.6)
- `print x`, `print(x) +`, `print(a, b)` — `` `print x` was removed: write `print(x)`, which always ends the line `` (decision 2.3)
- a line break outside brackets inside an expression — `The expression continues on the next line: a multi-line expression must be wrapped in parentheses` (decision 2.10)
- `this` — `` `this` is not used in Clean: refer to the field or method by its name (`count`, `clear()`) ``
- `plugins:`, quoted, dotted or single-function imports, quoted pairs keys that are valid names (decisions 2.2, 2.9, batch 2 2.3)
- the `handler` type, `require` / `ensure`, a constructor without a body, a `constant:` block inside a function, `later` without a type, a `background` mark on a function, `intent`, `spec` outside a function header, a `source:` block without `spec` and `version`, endpoint tests, a function signature without a return type, `input` blocks, a body in a `can` block, `build:` and `screen` blocks, a stand-alone `onError:` (decisions of batches 2 and 3)

**Message:** the message of each form, as listed above.

**Example (passes):**
```clean
start:
	integer a = 5
	print(a)
```

**Example (fails — SYN002):**
```clean
// cln migrate: keep (fails: SYN002)
start:
	integer a = +5
```

### SYN003 — Invalid Indentation
**Condition:** Indentation is not one tab per level: it uses spaces, or a line is more than one tab deeper than the line that opens its block (decision 1.11). Lines inside an open `(`, `[` or `{` continue an expression and are not checked. The body text of a plugin block (an `html:` block, say) belongs to the plugin and is not checked.

**Message:** `Indentation must use tabs only, not spaces, at {file}:{line}:{column}`; `This line is {n} tabs deep: a block is one tab deeper than the line that opens it ({m} tab)`

**Example (passes):**
```clean
start:
	print("hi")
```

**Example (fails — SYN003):**
```clean
// cln migrate: keep (fails: SYN003)
start:
		print("hi")    // two tabs under a line with none
```

### SYN004 — Unterminated Construct
**Condition:** A string literal or a `/* */` comment is opened and not closed, or a `(`, `[` or `{` is never closed (`this parenthesis is never closed`, `this bracket is never closed`, `this brace is never closed`): a bracket still open at the end of an expression's line is `SYN004` too (decision 1.10).

**Message:** `Unterminated string literal at {file}:{line}:{column}`, help `Close the string literal with the matching quote.`; `Unterminated comment at ...`, help ``Close the comment with `*/`.``; `this parenthesis is never closed`

**Example (passes):**
```clean
start:
	string greeting = "hello"
	print(greeting)
```

**Example (fails — SYN004):**
```clean
// cln migrate: keep (fails: SYN004)
start:
	integer a = (1 + 2
	print(a)
```

### SYN005 — Malformed Construct
**Condition:** A construct is missing a part it needs: an `if` or `while` with no condition, a declaration with an empty name, an integer literal that does not fit in 64 bits, or a number literal above the largest 64-bit `number` (about 1.8e308, decision 8.1).

**Messages:** ``incomplete `if`: the condition is missing`` (`while` likewise); `Invalid number format '{literal}' at {file}:{line}:{column}`, help `Integer literals must fit in 64 bits (-9223372036854775808 to 18446744073709551615).`; `Number literal '{literal}' is too large at {file}:{line}:{column}`, help `A number literal must fit in a 64-bit number (up to about 1.8e308).`

**Example (passes):**
```clean
start:
	integer big = 9223372036854775807
	print(big)
```

**Example (fails — SYN005):**
```clean
// cln migrate: keep (fails: SYN005)
start:
	integer a = 99999999999999999999
```

### SYN007 — Section Out of Order
**Condition:** The top-level sections with a fixed place come in this order (decisions 1.11, 2.1, 2.2):

```text
libraries:  →  import:  →  source:  →  start:  →  state: and constant:  →  can  →  class  →  functions:  →  watch  →  tests:
```

Each section is optional, but when present they follow this order; `can` comes before `class`. Blocks with no fixed place — plugin blocks such as `endpoints:`, `data` and `component:`, `external:`, `validator Name:` — may stand anywhere. Code that a plugin generates is not checked.

**Message:** `` `{section}` must come before `{other}` ``, help `Expected section order: libraries:, import:, source:, start:, state: and constant:, can, class, functions:, watch, tests:`

**Example (passes):**
```clean
start:
	print(add(2, 3))

functions:
	integer add(integer a, integer b)
		return a + b
```

**Example (fails — SYN007):**
```clean
// cln migrate: keep (fails: SYN007)
functions:
	integer add(integer a, integer b)
		return a + b

start:
	print(add(2, 3))
```

> **Decided:** `start:` stays near the top, after `libraries:`, `import:` and `source:` (decision 2.1, **Old**; feedback sent to new). Gap SMR-05.

### SYN008 — Invalid Print Block
**Condition:** A `print:` block has nothing indented under it (or only a comment), or one of its items is a statement (`x = 2`, `return x`) instead of an expression.

**Message:** `print: block must contain at least one expression`; for a statement item, `print: block items must be expressions, not statements`

**Example (passes):**
```clean
start:
	integer count = 2
	print:
		"First line"
		count
```

**Example (fails — SYN008):**
```clean
// cln migrate: keep (fails: SYN008)
start:
	print:
		// no expressions here
```

---

### SYN009 — Reserved Name Used
**Condition:** A reserved word that is not yet used as a keyword (`after`, `base`, `state`, ...), a core type name or a built-in module name (`list`, `math`, ...) is the name of a variable, parameter, constant, function or class (decisions 2.7, 2.12 of batch 1). A class field or method may be named with a keyword, but not with a value or operator word: `true false none not and or is isnt default onError if base` (decision 2.12 of batch 2).

A keyword the parser already uses (`for`, `class`, `if`, ...) as a variable name is `SYN009` too.

**Message:** `` `{name}` is reserved and cannot be used as a name `` (also for `integer for = 3`); for a member, `` `{name}` is reserved and cannot be used as a member name ``

**Example (passes):**
```clean
start:
	list<integer> items = [1, 2]
	print(items.length())
```

**Example (fails — SYN009):**
```clean
// cln migrate: keep (fails: SYN009)
start:
	list<integer> list = [1, 2]
```

---

### SYN010 — Invalid Duration Literal
Not available in the old toolchain: there are no duration literals. `integer wait = 5s` is `SYN002` (`Expected a new line after the statement, found Identifier("s")`).

> **Not ported (class D):** duration literals (`500ms`, `5s`) were not ported (batch 1 Group 3, gap LEX-10). Gap SMR-06.

---

### SYN011 — Placeholder Not a Name
**Condition:** A `{…}` placeholder in a string holds something other than a name or a field path (`{count}`, `{user.name}`): a call, an operator or an index (decision 2.5). Every `{` in text opens a placeholder (decision 1.8): a `{` that does not open a valid one (`"{a,b}"`, `"{ }"`) is `SYN011` too; braces meant as text are written `\{` and `\}`. A `{` followed by an escaped quote (`"{\"a\": 1}"`) stays text.

**Message:** `A placeholder holds a name or a field path: put the value in a variable first`; `` A `{` in text opens a placeholder: write `\{` (and `\}`) for a brace ``

**Example (passes):**
```clean
start:
	list<string> messages = ["hi", "bye"]
	integer count = messages.length()
	print("You have {count} messages")    // You have 2 messages
```

**Example (fails — SYN011):**
```clean
// cln migrate: keep (fails: SYN011)
start:
	list<string> messages = ["hi", "bye"]
	print("You have {messages.length()} messages")
```

---

### SYN012 — Duplicate Start Block
**Condition:** A file has more than one `start:` block (decision 1.10). A `start:` in an imported file is `IMPORT006`.

**Message:** `A program has one 'start:' block; the first is declared at line {line}`

**Example (passes):**
```clean
start:
	print("first")
	print("second")
```

**Example (fails — SYN012):**
```clean
// cln migrate: keep (fails: SYN012)
start:
	print("first")

start:
	print("second")
```

---

### SYN100 — Missing Spec Path
**Condition:** A `spec` line in a function header is not followed by a string literal. The path is written in quotes, from the project root ([AI Integration](ai.md)).

**Message:** `Expected string literal after 'spec'`

**Example (passes):**
```clean
start:
	greet()

functions:
	void greet()
		spec "documentation/greet.md"
		print("hi")
```

**Example (fails — SYN100):**
```clean
// cln migrate: keep (fails: SYN100)
start:
	greet()

functions:
	void greet()
		spec
		print("hi")
```

### SYN102 — Absolute Spec Path
**Condition:** A `spec` path is absolute. A spec path starts at the project root, so the project builds the same on every machine (decision AI-01).

**Message:** `` spec path `{path}` is absolute: write this path from the project root ``

**Example (passes):**
```clean
start:
	print(pay())

functions:
	integer pay()
		spec "specs/payment.md"
		return 1
```

**Example (fails — SYN102):**
```clean
// cln migrate: keep (fails: SYN102)
start:
	print(pay())

functions:
	integer pay()
		spec "/Users/ana/project/specs/payment.md"
		return 1
```

---

### Retired SYN codes

| Retired | The condition is |
|---------|------------------|
| `SYN006` | [`SYN003`](#syn003--invalid-indentation) — every indentation fault is `SYN003`; the old compiler never prints `SYN006` |
| `SYN101` | gone — `intent` was removed (decision AI-07); `intent "..."` is `SYN002` (`` `intent` was removed: state the function's purpose with `description "..."` as the first line of its body ``). A bare `intent` with no text is accepted and does nothing |

---

## 3. Semantic Rules (SEM)

### SEM001 — Assign Type Mismatch
**Condition:** A value's type does not fit the type its place requires. A returned value is [`SEM015`](#sem015--return-type-mismatch), an argument [`SEM016`](#sem016--argument-type-mismatch) and a `state:` initializer [`SEM017`](#sem017--state-initializer-type-mismatch); `SEM001` covers the other places:

- a declaration's initializer, an assignment, a field initializer;
- `none` stored into a plain type, and a `T?` stored into a plain `T`;
- an implicit narrowing (`integer:8 small = big`; write `big.toInteger()`, decision TYP-05);
- the result of a `void` function used as a value, and `return <value>` in a `void` function;
- the two sides of `==`, `!=` or `is` with unrelated types;
- an `if` / `while` condition that is not `boolean`, a range bound or step that is not an integer;
- `string` where `bytes` is expected, or the reverse;
- `error` used as text inside an `onError` handler; the result of `file.write`, `file.append` or `file.delete` kept in a variable;
- a list stored in a variable with another list behavior (`.line`, `.pile`, `.unique`).

**Messages:** `Type annotation '{declared}' contradicts the inferred type '{actual}' for variable '{name}'`; `A value of type {actual} cannot be used as {declared}`; `none cannot be used as string: a plain string is never none`; `` type mismatch in assignment: `{name}` is declared with type `{T}`, this expression has type `{T}?` ``; ``Narrowing assignment: `integer` is not narrowed to `integer:8` on its own: write `big.toInteger()` ``; `` `{fn}` returns nothing (void), so its result cannot be used as {type} ``; `A void function cannot return a value (got {type})`; `Cannot compare 'boolean' == 'integer': the types are unrelated`; ``A condition must be true or false; this `if` condition is {type}``; `The start of a range must be an integer, not number`; `` `error` is the failure, a value with the fields `message` and `code`: read its text with `error.message` ``; `` `file.write` gives no value: a failure raises, so there is no boolean to keep ``

**Example (passes):**
```clean
start:
	integer x = 42
	string name = "Alice"
	string? nickname = none
	print(x)
```

**Example (fails — SEM001):**
```clean
// cln migrate: keep (fails: SEM001)
start:
	integer x = "hello"
```

### SEM002 — Undefined Variable
**Condition:** A variable, state or namespace name is used and nothing in scope declares it; `req`, `res` or `session` is used as a variable outside a request handler; `base.method()` names a method no parent class defines. An unknown function is [`FUNC001`](#func001--function-must-be-defined-before-use), a name called like a constructor with no class of that name [`SEM020`](#sem020--undefined-class), and a variable used before the line that declares it [`SCOPE001`](#scope001--variable-must-be-declared-before-use).

**Messages:** `Undefined variable '{name}'`; `No parent class of '{class}' defines a method '{method}'`

**Example (passes):**
```clean
start:
	integer x = 5
	print(x)
```

**Example (fails — SEM002):**
```clean
// cln migrate: keep (fails: SEM002)
start:
	print(x)
```

### SEM003 — Symbol Redefinition
**Condition:** A function, a class, a state variable, a computed state value or an `external:` function is declared twice in one file, or with the name of another top-level symbol; or a key is written twice in one pairs literal (decision 1.9). There is no overloading: two functions of one name are `SEM003` whatever their parameters. A function declared by a user and also emitted by a plugin block is `SEM003` too, naming the plugin. A variable declared twice in one scope is [`SCOPE002`](#scope002--variable-cannot-be-redeclared-in-same-scope); a field or method declared twice in one class is [`CLASS002`](#class002--duplicate-field-in-class) or [`CLASS003`](#class003--duplicate-method-in-class).

**Messages:** `Function '{name}' is defined in {file} (line {a}) and again in {file} (line {b})`; `Class '{name}' is already defined`; `State variable '{name}' conflicts with existing symbol`; `The key '{key}' is written twice in this pairs literal`

**Example (passes):**
```clean
start:
	print(add(1, 2))
	print(addThree(1, 2, 3))

functions:
	integer add(integer a, integer b)
		return a + b
	integer addThree(integer a, integer b, integer c)
		return a + b + c
```

**Example (fails — SEM003):**
```clean
// cln migrate: keep (fails: SEM003)
start:
	print(add(1, 2))

functions:
	integer add(integer a, integer b)
		return a + b
	integer add(integer x, integer y)
		return x + y
```

### SEM004 — Invalid Operation for Type
**Condition:** An operator or operation is applied to a type that does not support it. The old compiler also gives `SEM004` for:

- `x == none` / `x != none` — write `is none` (decision 1.3);
- `+` with text on one side and a non-text value on the other (decision 2.4);
- a type test (`is T`) on a value that is neither `any` nor optional;
- an operator other than `==`, `!=`, `is` and `default` on a `T?`;
- `iterate` over something that is not a list or text;
- a range whose `step` is the literal `0`;
- on `bytes`: an operator other than `==` / `!=`, a comparison with `string`, a text form, an element assignment;
- inside a generic function, an operator, method or field on a value of a type parameter, or its use as another type (decision FUN-03).

A list type with both `.line` and `.pile` is `SYN002` (`A list cannot be both .line and .pile`), not `SEM004`.

**Messages:** `Incompatible operand types 'string' and 'string' for arithmetic operator`; ``Test absence with `is none`, not `== none` ``; `` `+` joins text with text only, not with a integer: put the value in a placeholder, `"Age: {age}"` ``; `Only an `any` value or an optional value can be type-tested; this value is always integer`; `` operator `+` does not apply to `integer?`: `integer?` does not support this operation ``; `Cannot iterate over a value of type integer`; `A range step cannot be 0: the loop would never reach its end`; ``an operator is not available on a value of type parameter `T`: not every type has it``

**Example (passes):**
```clean
start:
	string result = "hello" + " world"
	print(result)
```

**Example (fails — SEM004):**
```clean
// cln migrate: keep (fails: SEM004)
start:
	string result = "hello" - "world"
```

### SEM005 — Access Violation
**Condition:** A private member is used from outside its allowed scope. Members are private by default; the only visibility construct is a `public:` sub-section ([Classes and Objects](types/classes.md), [Modules](modules.md)).

**Applies to:**
- a module function not inside a `public:` sub-section of `functions:`, called from an importing file (`mymodule.helper()`);
- a class field not inside the class's `public:` sub-section, read or written outside the class;
- a class method not inside a `public:` sub-section of the class's `functions:` block, called outside the class (also `ClassName.method()`);
- a state variable not inside `public:` of `state:`, used from an importing file;
- a private member of a parent class used in a subclass: private members are not inherited (also `base.method()` on a private parent method).

Code a plugin generates into a module may call that module's private functions.

**Message:** `'{name}' is private and cannot be accessed from outside '{scope}'`; for a subclass, help ``Private members are not inherited: `{subclass}` cannot use `{parent}`'s private field `{name}` ``

**Example (passes):**
```clean
start:
	BankAccount acc = BankAccount(owner: "Alice")
	print(acc.owner)

class BankAccount
	number balance = 0.0

	public:
		string owner
```

**Example (fails — SEM005, class field):**
```clean
// cln migrate: keep (fails: SEM005)
start:
	BankAccount acc = BankAccount(owner: "Alice")
	number b = acc.balance

class BankAccount
	number balance = 0.0

	public:
		string owner
```

**Example (fails — SEM005, class method):**
```clean
// cln migrate: keep (fails: SEM005)
start:
	BankAccount acc = BankAccount(100.0)
	boolean ok = acc.isValid(50.0)

class BankAccount
	number balance

	functions:
		boolean isValid(number amount)
			return amount > 0.0

		public:
			void deposit(number amount)
				if isValid(amount)
					balance = balance + amount
```

For a module function, with `app/mymodule.cln` holding a private `helper()`, `integer x = mymodule.helper()` after `import: app/mymodule` is `SEM005` (`'helper' is private and cannot be accessed from outside 'mymodule'`). Imported functions are called with the file name (decision 2.2 of batch 2).

### SEM007 — Generic Type Error
**Condition:** A type parameter of a generic function appears only in its return type, with no parameter to take its type from (decision FUN-03).

A name out of reach where it is written gets the code of the kind of name: the short name of an imported file's function (write `utils.add()`, decision 2.2 of batch 2) or a function a module does not define is [`FUNC001`](#func001--function-must-be-defined-before-use); a state variable out of reach, `ns.name` where `ns` is not imported (decision MOD-09) and `req` / `res` / `session` outside a handler are [`SEM002`](#sem002--undefined-variable); a class is [`SEM020`](#sem020--undefined-class). `import:` inside a function is `SYN002`, and `base()` outside a child constructor is [`CLASS014`](#class014--base-call-misplaced).

**Message:** ``type parameter `T` has no parameter to take its type from``

**Example (passes):**
```clean
start:
	list<integer> items = [3, 4]
	print(first(items))

functions:
	T first(list<T> items)
		return items[0]
```

**Example (fails — SEM007):**
```clean
// cln migrate: keep (fails: SEM007)
start:
	print(1)

functions:
	T empty()
		return none
```

### SEM008 — Inheritance Cycle
**Condition:** A class inherits from itself, directly or through other classes. Each class of the cycle gets its own error.

**Message:** `Circular inheritance detected for class '{class}'`

**Example (passes):**
```clean
start:
	Circle c = Circle()
	print(c.radius)

class Shape
	public:
		string color = "red"

class Circle is Shape
	public:
		number radius = 1.0
```

**Example (fails — SEM008):**
```clean
// cln migrate: keep (fails: SEM008)
start:
	print(1)

class Aa is Bb
	integer x = 1

class Bb is Aa
	integer y = 1
```

### SEM009 — Invalid Type Specification
**Condition:** A name stands where a type is expected — a declaration, a parameter, a return type, a type argument — and no type of that name exists. A name called like a constructor is [`SEM020`](#sem020--undefined-class); a name after `can` is [`SEM012`](#sem012--undefined-capability).

**Message:** `Undefined type '{name}'`

**Example (passes):**
```clean
start:
	Point p = Point(1, 2)
	print(p.x)

class Point
	public:
		integer x
		integer y
```

**Example (fails — SEM009):**
```clean
// cln migrate: keep (fails: SEM009)
start:
	FooBar x = 42
```

---

### SEM010 — Unknown Pattern Name
**Condition:** The argument of `.matches()` is not a string literal, or names no pattern. One list of pattern names serves every place a pattern is named (decisions STD-14, STD-15): `email`, `url`, `uuid`, `phone`, `date`, `time`, `integer`, `number`, `alpha`, `alphanumeric`, `numeric`, `slug`, `ipv4`, `hexColor` ([Standard Library](stdlib/core.md)). It is checked at compile time. There are no pattern packs: no library adds pattern names. A validator `match:` rule naming no pattern is `VAL003`.

**Messages:** `Unknown pattern name '{name}'. Valid patterns: email, url, uuid, phone, date, integer, number, alphanumeric, slug, numeric, alpha, time, ipv4, hexColor`; `string.matches() takes the pattern name as a string literal`

**Example (passes):**
```clean
start:
	string s = "a@b.co"
	boolean ok = s.matches("email")
	print(ok)
```

**Example (fails — SEM010):**
```clean
// cln migrate: keep (fails: SEM010)
start:
	string s = "a@b.co"
	boolean ok = s.matches("postcode")
```

**Also fails — SEM010:** a variable instead of a string literal:
```clean
// cln migrate: keep (fails: SEM010)
start:
	string s = "a@b.co"
	string pat = "email"
	boolean ok = s.matches(pat)
```

> **Not ported (class D):** new lets a library in scope add pattern names (a pattern pack); library pattern packs need the new library architecture, and the old toolchain has no library that does.

---

### SEM011 — Missing Capability Method
**Condition:** A class claims `can C` but does not implement one of C's methods. A method that fulfils a capability must be under `functions: public:`; a private one is `SEM011` too.

**Messages:** `Class '{class}' claims capability '{capability}' but does not implement required method '{method}()'`; `Method '{method}' on class '{class}' fulfils capability '{capability}' but is private`, help ``capability methods belong under `functions: public:` ``

**Example (passes):**
```clean
start:
	Circle c = Circle()
	c.draw()

can Draw:
	void draw()

class Circle can Draw
	functions:
		public:
			void draw()
				print("circle")
```

**Example (fails — SEM011):**
```clean
// cln migrate: keep (fails: SEM011)
start:
	print(1)

can Draw:
	void draw()

class Circle can Draw
	public:
		number radius = 1.0
```

---

### SEM012 — Undefined Capability
**Condition:** A `can` clause on a class names a capability that is not declared. An unknown name in a type position is [`SEM009`](#sem009--invalid-type-specification).

**Message:** ``Undefined capability '{name}' in `can` clause of class '{class}'``

**Example (passes):**
```clean
start:
	Bird b = Bird()
	b.fly()

can Fly:
	void fly()

class Bird can Fly
	functions:
		public:
			void fly()
				print("flying")
```

**Example (fails — SEM012):**
```clean
// cln migrate: keep (fails: SEM012)
start:
	print(1)

class Circle can Fly
```

---

### SEM013 — Capability Method Signature Mismatch
**Condition:** A class implements a capability method, but its parameter types or return type differ from the capability's signature.

**Message:** `Method '{method}' on class '{class}' does not match capability '{capability}': signature mismatch`

**Example (passes):**
```clean
start:
	Circle c = Circle()
	c.save("a.txt")

can Save:
	void save(string path)

class Circle can Save
	functions:
		public:
			void save(string path)
				print(path)
```

**Example (fails — SEM013):**
```clean
// cln migrate: keep (fails: SEM013)
start:
	print(1)

can Save:
	void save(string path)

class Circle can Save
	functions:
		public:
			void save(integer path)
				print(path)
```

---

### SEM014 — Capability Body Not Allowed
**Condition:** A `can` block gives a method a body. A capability lists signatures only (decision CLS-07).

**Message:** `` A capability lists signatures only: `{method}` has a body; write the body in each class that claims the capability (or in a parent class or a function) ``

**Example (passes):**
```clean
start:
	print(1)

can Describe:
	string describe()
	string tag()
```

**Example (fails — SEM014):**
```clean
// cln migrate: keep (fails: SEM014)
start:
	print(1)

can Describe:
	string describe()
	string tag()
		return "default"
```

---

### SEM015 — Return Type Mismatch
**Condition:** A returned value's type does not fit the function's declared return type, a `T?` returned where a plain `T` is declared included.

**Messages:** `` return type mismatch in `{fn}`: this expression has type `{T}?`, function declares return type `{T}` ``; for other types, `A value of type {actual} cannot be used as {declared}`

**Example (passes):**
```clean
start:
	print(double(2))

functions:
	integer double(integer n)
		return n * 2
```

**Example (fails — SEM015):**
```clean
// cln migrate: keep (fails: SEM015)
start:
	print(get())

functions:
	integer get()
		integer? m = none
		return m
```

---

### SEM016 — Argument Type Mismatch
**Condition:** A `T?` is passed for a parameter of a plain type `T`, or the arguments of a call to a generic function give a type parameter two types or none (decision FUN-03), or any other argument has the wrong type (`add(1, "two")`).

**Messages:** `A value of type {actual} cannot be used as {declared}`; `` argument `{n}` of `{fn}` has the wrong type: this argument has type `{T}?`, parameter `{name}` is declared with type `{T}` ``; ``the arguments give type parameter `T` two types: `integer` and `string` ``; ``the arguments do not tell the type of type parameter `T` of `{fn}` ``

**Example (passes):**
```clean
start:
	integer x = add(1, 2)
	print(x)

functions:
	integer add(integer a, integer b)
		return a + b
```

**Example (fails — SEM016):**
```clean
// cln migrate: keep (fails: SEM016)
start:
	integer? maybe = none
	print(twice(maybe))

functions:
	integer twice(integer n)
		return n * 2
```

---

### SEM017 — State Initializer Type Mismatch
**Condition:** A `state:` initializer's type does not fit the declared state type.

**Message:** `Type mismatch in state variable '{name}': expected {declared}, found {actual}`

**Example (passes):**
```clean
start:
	print(count)

state:
	integer count = 0
```

**Example (fails — SEM017):**
```clean
// cln migrate: keep (fails: SEM017)
start:
	print(count)

state:
	integer count = "zero"
```

---

### SEM020 — Undefined Class
**Condition:** A name starting with an upper-case letter is called like a constructor and no class of that name is declared in the file or its imports.

**Message:** `Class '{name}' is not declared`

**Example (passes):**
```clean
start:
	User u = User("Ana", 30)
	print(u.name)

class User
	public:
		string name
		integer age
```

**Example (fails — SEM020):**
```clean
// cln migrate: keep (fails: SEM020)
start:
	User u = Users()

class User
	public:
		string name = ""
```

---

### SEM022 — Undefined Method
**Condition:** A method call `receiver.method()` names a method the receiver's type does not have. This includes `remove()` or `peek()` without an index on a list that is neither `.line` nor `.pile`: only those lists have a "next item".

**Messages:** `Method '{method}' not found on a string value`, `Method '{method}' not found on class '{class}'`; `` `remove()` without an index takes the next item of a `.line` or `.pile` list; on a plain list write `removeLast()` `` (`peek()` → `last()`; on a `.unique` list `remove(0)` / `first()`)

**Example (passes):**
```clean
start:
	string s = "hello"
	integer n = s.length()
	list<integer>.pile stack = [1, 2, 3]
	integer top = stack.remove()
	print(top)    // 3
```

**Example (fails — SEM022):**
```clean
// cln migrate: keep (fails: SEM022)
start:
	string s = "hello"
	integer n = s.lenght()
```

**Example (fails — SEM022):**
```clean
// cln migrate: keep (fails: SEM022)
start:
	list<integer> items = [1, 2, 3]
	integer x = items.remove()
```

`cln migrate` (rule `list-next`) rewrites a plain `remove()` / `peek()` to `removeLast()` / `last()`, and on a `.unique` list to `remove(0)` / `first()`.

---

### SEM023 — `any` Used Without Conversion
**Condition:** An `any` value is used where a typed value is needed before it is converted or tested (decisions TYP-13, TYP-14, TYP-15). Allowed on an `any` as it is: storing it in an `any` place, passing it to an `any` parameter, returning it from an `any` function, reading a field or element (which is `any`), `default`, a type test (`is T`, `is none`, `isnt none`), `typeName()`, printing it, and the conversions `asBoolean()`, `asInteger()`, `asNumber()`, `asString()`, `asList()`, `asPairs()` and `ClassName.fromData(value)` ([Type System](types/type-system.md)). Every other use — an operator, a condition, any other method, a typed declaration, assignment, argument, return or list item, an index, a range bound, an `iterate` source — is `SEM023`.

**Messages:** `` `{expr}` is `any`; convert it before using it as `{type}` ``; `` `{expr}` is `any`; convert it before calling `{method}()` on it ``; `` `{expr}` is `any`; it cannot be used with `==` or `!=` ``

**Example (passes):**
```clean
start:
	any data = json.textToData("\{\"age\": 34, \"name\": \"Ana\"}")
	integer age = data.age.asInteger() onError 0
	any name = data.name
	if name is string
		print(name.length())
	print(age)
```

**Example (fails — SEM023):**
```clean
// cln migrate: keep (fails: SEM023)
start:
	any data = json.textToData("\{\"age\": 34}")
	integer age = data.age
```

### SEM024 — `onError` Block Falls Through
**Condition:** An `onError` handler guards a value that is used — declared, assigned or returned — and can reach its end. After a failure there is no value, so the handler ends every path with `return`, `break`, `continue` or `error(...)` (decisions ERR-06, ERR-07, ERR-09). The one-line form `x onError <statement>` follows the same rule. A fallback value (`x onError 0`) gives the value instead ([Error Handling](errors.md)).

**Message:** ``this `onError` block can reach its end, but the value it guards is used``

**Example (passes):**
```clean
start:
	string text = "x"
	integer n = text.toInteger() onError:
		print(error.message)
		return
	print(n)
```

**Example (fails — SEM024):**
```clean
// cln migrate: keep (fails: SEM024)
start:
	string text = "x"
	integer n = text.toInteger() onError:
		print(error.message)
```

### SEM025 — Class Name Too Short
**Condition:** A class is declared with a one-letter name. A one-letter type name is a type parameter of a generic function ([Functions](functions.md)), so a class name has at least two characters (decision CLS-04).

**Message:** ``class name `{name}` is one letter; a one-letter type name is a type parameter: class names have at least two characters``

**Example (passes):**
```clean
start:
	Point p = Point()
	print(p.x)

class Point
	public:
		integer x = 1
```

**Example (fails — SEM025):**
```clean
// cln migrate: keep (fails: SEM025)
start:
	print(1)

class P
	integer x = 1
```

### SEM026 — Literal Needs a Declared Type
**Condition:** A list or pairs literal stands where no type is expected — the receiver of a method, an index base, the source of `iterate` — and its type cannot be read from it: it is empty (`[]`, `{}`), or its items have more than one type (decisions 1.12, LEX-17, EXP-12). A literal stored into a typed place takes that type; one passed to an `any` parameter, such as `print`'s, is a `list<any>` / `pairs<string, any>`.

**Messages:** `this literal needs a declared type`; `this literal needs a declared type: List elements must share one type: found {a} and {b}`

**Example (passes):**
```clean
start:
	list<string> names = []
	pairs<string, any> page = {}
	print(names.length())
```

**Example (fails — SEM026):**
```clean
// cln migrate: keep (fails: SEM026)
start:
	print([].length())
```

### SEM027 — Break Outside a Loop
**Condition:** A `break` or `continue` stands outside the body of an `iterate` or `while` loop. An `onError:` block counts as inside the loop that contains it (decision CF-01). `cln check` and `cln compile` both report it.

**Message:** `` `{keyword}` is outside a loop ``

**Example (passes):**
```clean
start:
	list<integer> items = [3, 0, -1, 5]
	iterate item in items
		if item == 0
			continue
		if item < 0
			break
		print(item)    // 3
```

**Example (fails — SEM027):**
```clean
// cln migrate: keep (fails: SEM027)
start:
	break
```

### SEM028 — Code After a Returning Block
**Condition:** A statement follows a plugin block nested in a function body that ends the function: an `html:` block without `var=` returns the HTML it builds, so code after it would never run. (Was `SEM015` before compiler 0.33.214.)

**Message:** `This code never runs: the '{block}:' block before it returns from the function`

**Example (passes):**
```clean
libraries: ui

start:
	print(page())

functions:
	string page()
		print("before")
		html:
			<p>Hello</p>
```

**Example (fails — SEM028):**
```clean
// cln migrate: keep (fails: SEM028)
libraries: ui

start:
	print(page())

functions:
	string page()
		html:
			<p>Hello</p>
		print("after")
```

> **Decided:** old keeps the rule, because an `html:` block without `var=` returns its HTML (the returning `html:` block is old's, gap SMR-15). New has no rule or code for it; feedback asks new to define `SEM028` (feedback-to-new, error codes).

### SEM029 — Constant Not Fixed at Build Time
**Condition:** A constant of the file's top-level `constant:` section (decision 3.1) has a value not known at build time, or a type a constant cannot hold. A constant's value uses only literals, the operators `+ - * / % ^`, comparisons, `and`, `or`, `not` and the constants written above it; its type is `integer`, `number`, `string` or `boolean`. Integer arithmetic that overflows or divides by zero is `SEM029` too. (Was `SEM016` before compiler 0.33.214.) Assigning a constant is [`SCOPE007`](#scope007--read-only-assignment).

**Messages:** `Constant '{name}' must be fixed at build time: it is computed when the program runs`; `Constant '{name}' must be fixed at build time: '{other}' is not a constant declared above it`

**Example (passes):**
```clean
start:
	print(LIMIT)    // 20

constant:
	integer BASE = 10
	integer LIMIT = BASE * 2
```

**Example (fails — SEM029):**
```clean
// cln migrate: keep (fails: SEM029)
start:
	print(LIMIT)

constant:
	integer LIMIT = math.random()
```

> **Decided:** constants are fixed at build time (decision 3.1), so old keeps the rule with its own code. New has no code for it; feedback F-5 of the type-system report and the error-codes feedback ask new to define `SEM029`.

### Retired SEM codes

| Retired | The condition is |
|---------|------------------|
| `SEM006` | an invalid override is [`CLASS013`](#class013--invalid-override) since 0.33.238; a missing parent is `CLASS001` |
| `SEM007` (old meaning) | the old catch-all for names out of reach: now `FUNC001`, `SEM002`, `SEM020`, `CLASS014` or `COM009`; `SEM007` keeps only the generic-type rule |
| `SEM014` (old meaning) | gone — "a capability default body uses an unknown member": capabilities have no default bodies (decision CLS-07); a body in a `can` block is [`SEM014`](#sem014--capability-body-not-allowed) with its new meaning |
| `SEM018` | never used by the old compiler; a computed state mismatch is `STATE003` |
| `SEM019` | never used by the old compiler; an unknown function is `FUNC001` |
| `SEM021` | never used by the old compiler; a missing module is `IMPORT002` |

---

## 4. Scope Rules

**Name lookup inside a class.** Inside a method or constructor a bare name is looked up in this order: local variables and parameters; the class's own members (fields, and methods including inherited public methods and capability methods); top-level functions and state. There is no `this`: an object's own members are named by their bare name. A parameter may not reuse a field's name ([`CLASS008`](#class008--parameter-named-like-a-field)).

### SCOPE001 — Variable Must Be Declared Before Use
**Condition:** A variable is used — read or assigned — before the line that declares it. A class's `always:` line that names something that is not a field is `SCOPE001` too.

**Messages:** `Variable '{name}' is used before its declaration`; `Variable '{name}' not found`

**Example (passes):**
```clean
start:
	integer total = 0
	total = total + 1
	print(total)
```

**Example (fails — SCOPE001):**
```clean
// cln migrate: keep (fails: SCOPE001)
start:
	total = 1
	integer total = 0
```

### SCOPE002 — Variable Cannot Be Redeclared in Same Scope
**Condition:** A variable name that already exists in the current scope is declared again. A parameter re-declared as a local, or a local declared twice, is this code, never `SEM003`.

**Message:** `Variable '{name}' is already declared in this scope`

**Example (passes):**
```clean
start:
	integer count = 0
	count = 1
	print(count)
```

**Example (fails — SCOPE002):**
```clean
// cln migrate: keep (fails: SCOPE002)
start:
	integer count = 0
	integer count = 1
```

### SCOPE003 — Maximum Scope Depth Exceeded
**Condition:** Blocks are nested more than 50 levels deep. `cln check` and `cln compile` both report it.

**Message:** `Blocks are nested more than 50 levels deep`, help `Reduce block nesting depth — maximum is 50 levels.`

**Example (passes):**
```clean
start:
	process([1, 2])

functions:
	void process(list<integer> items)
		iterate item in items
			handle(item)

	void handle(integer item)
		print(item)
```

### SCOPE004 — Watch Target Must Reference State Variable
**Condition:** A `watch` target names something that is not a variable of a `state:` section (or a computed state value). Another file's public state is named with the file name: `watch cart.count:` after `import: app/cart` ([State](state.md)).

**Message:** `Watch target '{name}' is not a state variable`

**Example (passes):**
```clean
start:
	print(count)

state:
	integer count = 0

watch count:
	print(count)
```

**Example (fails — SCOPE004):**
```clean
// cln migrate: keep (fails: SCOPE004)
start:
	print(1)

functions:
	void run()
		integer local = 0

watch local:
	print("changed")
```

### SCOPE006 — Variable Read Before It Is Set
**Condition:** A variable declared without a value (`string label`) is read where some path from the declaration has not set it (decision 1.5). There is no zero value for such a variable; an optional variable follows the same rule. An `if` sets the variable when both branches set it; an `if` without `else` does not. A branch that ends in `return`, `break`, `continue` or `error(...)` does not reach the code after the `if`. A loop body may run zero times: what it sets counts inside the body only.

**Message:** `` `{name}` may be read here before it is set ``

**Example (passes):**
```clean
start:
	integer score = 40
	string label
	if score > 50
		label = "pass"
	else
		label = "fail"
	print(label)
```

**Example (fails — SCOPE006):**
```clean
// cln migrate: keep (fails: SCOPE006)
start:
	integer score = 40
	string label
	if score > 50
		label = "pass"
	print(label)
```

### SCOPE007 — Read-Only Assignment
**Condition:** A read-only name is assigned: a constant of the top-level `constant:` section, or the loop name of `iterate` inside its loop body (decision CF-06). (Before compiler 0.33.204 constant assignment was `SCOPE006`.)

**Messages:** `Cannot assign to constant '{name}'`; `Cannot assign to the loop name '{name}': the loop header sets it`

**Example (passes):**
```clean
start:
	integer limit = LIMIT
	limit = 3
	iterate i in 1 to 3
		integer twice = i * 2
		print(twice)

constant:
	integer LIMIT = 10
```

**Example (fails — SCOPE007):**
```clean
// cln migrate: keep (fails: SCOPE007)
start:
	iterate i in 1 to 3
		i = 5
```

> **Decided:** a constant and a loop name are read-only (decisions 3.1, CF-F9), so old keeps `SCOPE007`. New has no code for it; feedback CF-F9 asks new to define one.

### Retired SCOPE codes

| Retired | The condition is |
|---------|------------------|
| `SCOPE005` | gone — it checked screen state, and `screen` blocks were removed (decision STA-02); a `screen Name:` block is `SYN002` |

---

## 5. Function Rules

### FUNC001 — Function Must Be Defined Before Use
**Condition:** A function is called but none of that name is defined in scope: an unknown plain function (`lenght(users)`), the short name of an imported file's function (write `utils.add()`), a function a module does not define, a namespace call `ns.f(...)` (`time.`, `auth.`, ...) that no built-in and no loaded plugin declares; or a name the language dropped so every operation has one name — the `string.` copies of text methods, `math.pow`, `math.log`, `json.encode` / `json.decode`, `.size()`, `.push()`, `.pop()`, `.replaceAll()`, `.get(i)` / `.set(i, x)`, `.isNotEmpty()`, `.repeat(n)` and others (decisions MTH-01..06, STD-04, STD-09, 3.6), each with a message naming the one form. A method the receiver's type does not have is [`SEM022`](#sem022--undefined-method).

**Messages:** `Function '{name}' not found`, help `Did you mean '{close}'?` when a similar name exists, otherwise ``Nothing declares '{name}'. Define it in a `functions:` block, import the file that defines it, or name the library that provides it in `libraries:`.``; `Function '{fn}' not found in module '{module}'`; `Function '{ns}.{name}' not found`; `` `math.pow(a, b)` was removed: write `a ^ b` ``; `` `size()` was removed: write `length()` ``

**Example (passes):**
```clean
start:
	integer n = count([1, 2])
	print(n)

functions:
	integer count(list<integer> items)
		return items.length()
```

**Example (fails — FUNC001):**
```clean
// cln migrate: keep (fails: FUNC001)
start:
	print(time.bogusThing())
```

**Example (fails — FUNC001):**
```clean
// cln migrate: keep (fails: FUNC001)
start:
	list<integer> users = [1]
	integer n = lenght(users)
```

### FUNC002 — Argument Count Must Match Parameter Count
**Condition:** A call gives fewer arguments than the parameters without a default, or more arguments than the function has parameters. `Class()` follows the automatic constructor's rules too (decision 2.10): when a field has no starting value, leaving it out is `FUNC002`. A class with no constructor, or a type a plugin declares, takes no arguments.

**Messages:** `Function '{fn}' expects {n} argument(s) but {m} were provided`; `'{class}' needs a value for '{field}': its fields have no starting value`

**Example (passes):**
```clean
start:
	integer result = add(1, 2)
	print(result)

functions:
	integer add(integer a, integer b)
		return a + b
```

**Example (fails — FUNC002):**
```clean
// cln migrate: keep (fails: FUNC002)
start:
	integer result = add(1, 2, 3)

functions:
	integer add(integer a, integer b)
		return a + b
```

### FUNC003 — Cannot Call Non-Function Type
**Condition:** A variable is called with parentheses. Only a function, a method or a class (its constructor) can be called; functions are not values (decision 2.6 of batch 2).

**Message:** `'{name}' is not a function and cannot be called`

**Example (passes):**
```clean
start:
	integer count = 3
	print(count)
```

**Example (fails — FUNC003):**
```clean
// cln migrate: keep (fails: FUNC003)
start:
	integer count = 3
	integer n = count(1)
```

### FUNC004 — Missing Return in Non-Void Function
**Condition:** A function or method with a return type does not return a value on every path. A path ends properly with a `return` of a value, an `error(...)` call, or a loop it never leaves (`while true` with no `break`); an `if` ends properly when both branches do. There is no automatic return: a body whose last line is a value is `FUNC004` (decision 2.5 of batch 2). The same holds for a computed state body. On a function a plugin emitted for a block, the error points into the user's block.

**Messages:** `Function '{fn}' does not return a value on every path`; ``A function returns its result with `return`: the last line is not returned by itself``

**Example (passes):**
```clean
start:
	print(sign(-3))

functions:
	integer sign(integer n)
		if n > 0
			return 1
		return 0
```

**Example (fails — FUNC004):**
```clean
// cln migrate: keep (fails: FUNC004)
start:
	print(sign(1))

functions:
	integer sign(integer n)
		if n > 0
			return 1
		print("not positive")
```

### FUNC005 — Empty Return in Non-Void Function
**Condition:** A bare `return` in a function with a return type. It is an error, never a silent zero value (decision FUN-13).

**Message:** ``this function returns a value; this `return` gives no value``

**Example (passes):**
```clean
start:
	print(first([4, 5]))

functions:
	integer first(list<integer> items)
		return items[0]
```

**Example (fails — FUNC005):**
```clean
// cln migrate: keep (fails: FUNC005)
start:
	print(first([1]))

functions:
	integer first(list<integer> items)
		return
```

### FUNC006 — Start Block Cannot Have Parameters
**Condition:** The `start:` block is written with parameters (decision FUN-01).

**Message:** `` `start:` takes no parameters ``

**Example (passes):**
```clean
start:
	print("hello")
```

**Example (fails — FUNC006):**
```clean
// cln migrate: keep (fails: FUNC006)
start(string name):
	print(name)
```

### FUNC007 — Start Block Should Return Void
**Condition:** A `return` with a value inside `start:`. A bare `return` is allowed and ends the start (decision FUN-01). In another `void` function a returned value is `SEM001`.

**Message:** `` `start:` returns no value ``

**Example (passes):**
```clean
start:
	boolean done = true
	if done
		return
	print("running")
```

**Example (fails — FUNC007):**
```clean
// cln migrate: keep (fails: FUNC007)
start:
	return 0
```

### FUNC008 — Named Argument Label Must Match Parameter
**Condition:** The name in a named argument is not a parameter name of the called function, method or constructor.

**Message:** ```{fn}` has no parameter named `{label}` in call to `{fn}` ``

**Example (passes):**
```clean
start:
	integer result = add(a: 1, b: 2)
	print(result)

functions:
	integer add(integer a, integer b)
		return a + b
```

**Example (fails — FUNC008):**
```clean
// cln migrate: keep (fails: FUNC008)
start:
	integer result = add(x: 1, b: 2)

functions:
	integer add(integer a, integer b)
		return a + b
```

### FUNC009 — No Duplicate Named Arguments
**Condition:** A parameter name appears more than once among a call's named arguments.

**Message:** ``duplicate named argument `{label}` in call to `{fn}` ``

**Example (passes):**
```clean
start:
	integer result = add(a: 1, b: 2)
	print(result)

functions:
	integer add(integer a, integer b)
		return a + b
```

**Example (fails — FUNC009):**
```clean
// cln migrate: keep (fails: FUNC009)
start:
	integer result = add(a: 1, a: 2)

functions:
	integer add(integer a, integer b)
		return a + b
```

### FUNC010 — Positional Arguments Must Precede Named Arguments
**Condition:** In a mixed call, a positional argument comes after a named one.

**Message:** ``positional argument at position {i} appears after named argument at position {j} in call to `{fn}` ``

**Example (passes):**
```clean
start:
	integer result = add(1, b: 2)
	print(result)

functions:
	integer add(integer a, integer b)
		return a + b
```

**Example (fails — FUNC010):**
```clean
// cln migrate: keep (fails: FUNC010)
start:
	integer result = add(a: 1, 2)

functions:
	integer add(integer a, integer b)
		return a + b
```

### FUNC011 — All Parameters Must Be Covered
**Condition:** A parameter without a default gets no value, or a parameter gets two (positionally and by name). A parameter with a default may be left out, at the end of the list or in the middle of a named call. This holds for functions, constructors and methods.

**Messages:** ``parameter `{name}` (position {i}) is already covered by a positional argument in call to `{fn}` ``; ``parameter `{name}` (position {i}) is not covered in call to `{fn}` ``

**Example (passes):**
```clean
start:
	print(mid(a: 1, c: 3))    // 123: b takes its default
	print(mid(1, c: 5))       // 125

functions:
	integer mid(integer a, integer b = 2, integer c = 0)
		return a * 100 + b * 10 + c
```

**Example (fails — FUNC011):**
```clean
// cln migrate: keep (fails: FUNC011)
start:
	integer result = add(1, a: 1, b: 2)

functions:
	integer add(integer a, integer b)
		return a + b
```

### FUNC012 — Method Call On Standalone Function
**Condition:** A function of a `functions:` block is called with method syntax, `value.fn(args)`, on any receiver — a class object or a built-in type (decision FUN-10). Method syntax is only for built-in type methods and class methods.

**Message:** `` `{name}` is a standalone function — call it as `{name}(value, args)` not `value.{name}(args)` ``

**Example (passes):**
```clean
start:
	integer x = double(4)
	print(x)

functions:
	integer double(integer n)
		return n * 2
```

**Example (fails — FUNC012):**
```clean
// cln migrate: keep (fails: FUNC012)
start:
	integer x = 4.double()

functions:
	integer double(integer n)
		return n * 2
```

### FUNC013 — Default Before Required Parameter
**Condition:** A parameter with a default value comes before a parameter without one, in a function, method or constructor (decision FUN-09).

**Message:** ``parameter `{name}` has a default, but `{next}` after it does not: parameters with defaults come last``

**Example (passes):**
```clean
start:
	print(formatPrice(5.0))

functions:
	string formatPrice(number amount, string currency = "USD")
		return "{currency} {amount}"
```

**Example (fails — FUNC013):**
```clean
// cln migrate: keep (fails: FUNC013)
start:
	print(1)

functions:
	string formatPrice(string currency = "USD", number amount)
		return currency
```

### FUNC014 — Background Function Must Return Void
Not available in the old toolchain: a function cannot be marked `background`. Work runs in the background only when the call says so, `background syncCache()` ([Deferred Calls](deferred-calls.md)). A `background` mark after a parameter list is `SYN002` (`` A function cannot be marked `background`: write `background f()` where you call it ``).

```clean
start:
	background syncCache()

functions:
	void syncCache()
		print("sync")
```

> **Decided:** `background` only at the call site (decision 2.7 of batch 2, **Old**; feedback sent: `FUNC014` goes away). Gap SMR-20.

---

## 6. Class Rules

### CLASS001 — Parent Class Must Exist
**Condition:** The parent named in `is ParentName` is not a class defined in the program: an undefined name, a core type such as `integer`, or a capability.

**Message:** `Parent class '{name}' is not defined`

**Example (passes):**
```clean
start:
	Circle c = Circle()
	print(c.radius)

class Shape
	public:
		string color = "red"

class Circle is Shape
	public:
		number radius = 1.0
```

**Example (fails — CLASS001):**
```clean
// cln migrate: keep (fails: CLASS001)
start:
	print(1)

class Child is NonExistentParent
	integer x = 0
```

### CLASS002 — Duplicate Field in Class
**Condition:** Two fields of one class share a name.

**Message:** `Duplicate field '{name}' in class '{class}'`

**Example (passes):**
```clean
start:
	Point p = Point()
	print(p.y)

class Point
	public:
		integer x = 0
		integer y = 0
```

**Example (fails — CLASS002):**
```clean
// cln migrate: keep (fails: CLASS002)
start:
	print(1)

class Point
	integer x = 0
	integer x = 1
```

### CLASS003 — Duplicate Method in Class
**Condition:** Two methods of one class share a name; a class declares a second constructor (optional arguments come from default values); or a field and a method share a name, inherited fields included (decision CLS-15).

**Messages:** `Duplicate method '{name}' in class '{class}'`; `A class has only one constructor: this is a second one`; `'{name}' in class '{class}' names both a field and a method: give one of them another name`

**Example (passes):**
```clean
start:
	Counter c = Counter()
	c.increment()
	print(c.value)

class Counter
	public:
		integer value = 0

	functions:
		public:
			void increment()
				value = value + 1
```

**Example (fails — CLASS003):**
```clean
// cln migrate: keep (fails: CLASS003)
start:
	print(1)

class Counter
	integer value = 0
	functions:
		void increment()
			value = value + 1
		void increment()
			value = value + 2
```

### CLASS005 — Function Header Out of Order
**Condition:** A function body opens with its header lines, each optional, in this order: `description`, `spec`, `before:`, `after:`; the code follows ([Functions](functions.md), decisions FUN-06, AI-08, CON-05, CON-06). A `description` that is not the first line, a `before:` or `after:` block after code, `before:` after `after:`, a second block of a kind, or a contract block in `start:` or a test is `CLASS005`. A `spec` outside the header is `SYN002`.

**Messages:** `` `description` must come first in the function header, before `spec`, `before:`, `after:` and the code ``; `` `after:` is out of place: a function's `before:` and `after:` blocks come first in its body, `before:` then `after:`, before any code ``

**Example (passes):**
```clean
start:
	print(divide(4, 2))

functions:
	integer divide(integer a, integer b)
		description "Divides a by b"
		before:
			b != 0
		return a / b
```

**Example (fails — CLASS005):**
```clean
// cln migrate: keep (fails: CLASS005)
start:
	print(divide(4, 2))

functions:
	integer divide(integer a, integer b)
		before:
			b != 0
		integer quotient = a / b
		after:
			result == quotient
		return quotient
```

### CLASS006 — Contract Conditions Must Be Boolean
**Condition:** A line of a function's `before:` or `after:` block, or of a class's `always:` block, is not a `boolean` expression ([Contracts](types/contracts.md)).

**Messages:** `always: condition must be boolean, found {type}`; `before: condition must be boolean, found {type}` (`after:` likewise). The `{type}` is the type as written in Clean, such as `integer`.

**Example (passes):**
```clean
start:
	print(pay(3))

functions:
	integer pay(integer amount)
		before:
			amount > 0
		return amount
```

**Example (fails — CLASS006):**
```clean
// cln migrate: keep (fails: CLASS006)
start:
	Box b = Box()
	print(b.n)

class Box
	always:
		n + 1

	public:
		integer n = 1
```

**Example (fails — CLASS006):**
```clean
// cln migrate: keep (fails: CLASS006)
start:
	print(pay(1))

functions:
	integer pay(integer amount)
		before:
			amount + 1
		return amount
```

**Note:** `before:` is always checked, in every build. `after:` and `always:` are removed by `cln compile --release` and by the `stripChecks` setting of the package manifest (decision FS-11). `always:` is checked when a constructor and each method of the class finish; a false contract stops the program (`RUN005`).

### CLASS007 — `result` Is Taken in a Function With `after`
**Condition:** In a function with an `after:` block, a parameter or local variable is named `result`. Inside `after:`, `result` is the return value (decision 2.8 of batch 2, CON-07). Outside such a function, `result` is an ordinary name. (The code was `CLASS011` before compiler 0.33.231.)

**Message:** `` `result` is the return value in a function with `after:`; choose another name ``

**Example (passes):**
```clean
start:
	print(absoluteValue(-2))

functions:
	integer absoluteValue(integer n)
		after:
			result >= 0
		integer value = n
		if n < 0
			value = -n
		return value
```

**Example (fails — CLASS007):**
```clean
// cln migrate: keep (fails: CLASS007)
start:
	print(absoluteValue(-2))

functions:
	integer absoluteValue(integer n)
		after:
			result >= 0
		integer result = n
		return result
```

### CLASS008 — Parameter Named Like a Field
**Condition:** A parameter of a method or a written constructor has the name of a field of its class, inherited public fields included. Inside the class a plain name means the field, so such a parameter would hide it. A parent's private field is not inherited, so its name is free for a parameter. The automatic constructor is not written and is exempt. (The code was `CLASS007` before compiler 0.33.231.)

**Message:** `Parameter '{name}' of '{method}' has the name of a field of class '{class}'`

**Example (passes):**
```clean
start:
	Shape s = Shape("red")
	print(s.color)

class Shape
	public:
		string color

	constructor(string colorParam)
		color = colorParam
```

**Example (fails — CLASS008):**
```clean
// cln migrate: keep (fails: CLASS008)
start:
	Shape s = Shape("red")

class Shape
	string color

	constructor(string color)
		color = color
```

### CLASS009 — Static Call of a Method That Uses Fields
**Condition:** `ClassName.method()` calls a method that needs an object: its body reads or writes a field of the class (its own or inherited), or calls a method of the object that needs one; `toString()` always needs one. A method that uses no field or method of the object can be called through the class name. (The code was `CLASS008` before compiler 0.33.231.)

**Message:** ``'{method}()' needs a {Class} object: create one (`{Class} {c} = {Class}()`) and call `{c}.{method}()` ``

**Example (passes):**
```clean
start:
	print(User.isValidAge(30))

class User
	integer age = 0

	functions:
		public:
			boolean isValidAge(integer years)
				return years >= 0
```

**Example (fails — CLASS009):**
```clean
// cln migrate: keep (fails: CLASS009)
start:
	print(Box.get())

class Box
	integer size = 1

	functions:
		public:
			integer get()
				return size
```

### CLASS010 — Contract With a Side Effect
**Condition:** A contract condition — a `before:` / `after:` line, or a line of a class's or a state's `always:` block — performs I/O or changes state, directly or through a function or method it calls (decision 2.8 of batch 2, CON-08). I/O is printing, input, and the `file`, `fs`, `http`, `db`, `console`, `session`, `server`, `req`, `auth`, `env` namespaces and plugin bridge calls; a change of state is an assignment to a field or state variable, a list or pairs method that changes one, or starting a task.

**Message:** ``A contract cannot have side effects: this condition calls `{name}`, which {prints | performs I/O | changes a field or state}``

**Example (passes):**
```clean
start:
	print(greet("Ana"))

functions:
	string greet(string name)
		before:
			name.length() > 0
		return "Hi {name}"
```

**Example (fails — CLASS010):**
```clean
// cln migrate: keep (fails: CLASS010)
start:
	print(size("a.txt"))

functions:
	integer size(string path)
		before:
			file.exists(path)
		return 1
```

### CLASS011 — Child Constructor Must Call `base(...)`
**Condition:** A child constructor does not call `base(...)` while its parent has a written constructor; or a child declares no constructor while its parent has a written one (decision 2.11 of batch 2, CLS-06). When the parent has the automatic constructor, no `base(...)` is needed. (The code was `CLASS009` before compiler 0.33.231.)

**Messages:** ``Constructor of '{child}' must call `base()` first: '{parent}' has a written constructor``; `Constructor of '{child}' must call base(...): the constructor of '{parent}' needs arguments ({params})`; `Class '{child}' must declare a constructor that calls base(...): '{parent}' has a constructor`

**Example (passes):**
```clean
start:
	Badge b = Badge(3)
	print(b.label)

class Labeled
	public:
		string label

	constructor(string labelParam)
		label = labelParam

class Badge is Labeled
	integer level

	constructor(integer levelParam)
		base("gold")
		level = levelParam
```

**Example (fails — CLASS011):**
```clean
// cln migrate: keep (fails: CLASS011)
start:
	print(1)

class Labeled
	public:
		string label

	constructor(string labelParam)
		label = labelParam

class Badge is Labeled
	integer level

	constructor(integer levelParam)
		level = levelParam
```

A parent declared in another file is checked the same way: when it has only the automatic constructor, its child needs no `base(...)`.

> **Decided:** the rule is decision 2.11 of batch 2 (CLS-06); new has the rule but no code for it, so old keeps `CLASS011`. Feedback F-2 of the classes report asks new to define the code.

### CLASS012 — Constructor Must Set Every Field
**Condition:** A written constructor leaves a field without a starting value unset on some path through its body (decision 2.10 of batch 2, CLS-03). A path that ends with `error(...)` needs nothing; assignments in a method the constructor calls do not count. The automatic constructor sets the fields from its arguments.

**Message:** `The constructor of '{class}' does not set field '{field}' on every path`

**Example (passes):**
```clean
start:
	Point p = Point(true)
	print(p.x)

class Point
	public:
		integer x
		integer y

	constructor(boolean origin)
		if origin
			x = 0
			y = 0
		else
			x = 1
			y = 1
```

**Example (fails — CLASS012):**
```clean
// cln migrate: keep (fails: CLASS012)
start:
	Point p = Point(true)

class Point
	integer x
	integer y

	constructor(boolean origin)
		if origin
			x = 0
			y = 0
		else
			x = 1
```

> **Decided:** the rule is decision 2.10 of batch 2 (CLS-03); new has the rule but no code for it, so old keeps `CLASS012`. Feedback asks new to define the code.

### CLASS013 — Invalid Override
**Condition:** A method override is invalid: a method that overrides a parent's public method has other parameter types or another return type, or is not under `public:`. A `toString()` written outside `public:` overrides the built-in public `toString()` and is `CLASS013` too (decision 1.9). A subclass method named like a parent's private method is a new method, not an override. A missing parent, or a parent that is not a class, is `CLASS001`.

**Messages:** `Method '{method}' of class '{class}' overrides '{parent}.{method}' with a different signature`; `Method '{method}' of class '{class}' overrides the public method '{parent}.{method}' but is private`; ``Method 'toString' of class '{class}' overrides the built-in public `toString()` but is private: add it under `public:` in the `functions:` block``

**Example (passes):**
```clean
start:
	Dog d = Dog()
	print(d.speak())

class Animal
	functions:
		public:
			string speak()
				return "..."

class Dog is Animal
	functions:
		public:
			string speak()
				return "woof"
```

**Example (fails — CLASS013):**
```clean
// cln migrate: keep (fails: CLASS013)
start:
	print(1)

class Animal
	functions:
		public:
			string speak()
				return "..."

class Dog is Animal
	functions:
		public:
			integer speak()
				return 1
```

> **Decided:** the override rules are old's, kept by decision CLS-17 (batch 2, **Old**). The code was `SEM006` before 0.33.238; new retired `SEM006`, so the rule took the fresh number `CLASS013` (decision 1.10). Feedback F-6 asks new to add the rules with a code.

### CLASS014 — Base Call Misplaced
**Condition:** `base(...)` is called outside a constructor, in a class that has no parent, or outside a class. A child constructor calls `base(...)` to run its parent's constructor ([`CLASS011`](#class011--child-constructor-must-call-base)). (The code was `SEM007` before compiler 0.33.238.)

**Messages:** `base() can only be called in a derived class constructor`; `base() can only be called inside a class`; `base() can only be called inside a class constructor`

**Example (passes):**
```clean
start:
	Badge b = Badge(3)
	print(b.label)

class Labeled
	public:
		string label

	constructor(string labelParam)
		label = labelParam

class Badge is Labeled
	integer level

	constructor(integer levelParam)
		base("gold")
		level = levelParam
```

**Example (fails — CLASS014):**
```clean
// cln migrate: keep (fails: CLASS014)
start:
	Box b = Box(1)
	print(b.n)

class Box
	public:
		integer n

	constructor(integer value)
		base()
		n = value
```

> **Decided:** the base-call rules are decision 2.11 of batch 2; new has no code for a misplaced `base(...)`, and `SEM007` is new's generic-type code, so old took the fresh number `CLASS014` (decision 1.10). Feedback asks new to define the code.

### Retired CLASS codes

| Retired | The condition is |
|---------|------------------|
| `CLASS004` | gone — every class has a constructor, its own or the automatic one (decision 2.10). The old warning `Class '{name}' has fields without initializers but declares no constructor` was removed in 0.33.238 |

---

## 7. Index Access Rules

Bracket access `x[i]` is checked by the type checker. Lists, `bytes`, matrices and `pairs` take brackets; so does `any`, where a missing element gives `none` ([The `any` type](types/type-system.md#using-an-any-value-without-converting-it)). An index that is the right type but outside the value is not one of these codes: it is the trap [`RUN022`](#run022--index-out-of-range) at run time.

### IDX001 — Array Index Must Be Integer
**Condition:** List bracket access needs an `integer` index. The same holds for a `bytes` value: `data[i]` needs an integer `i`.

**Message (old):** `List index must be integer, found <type>`, help `Use an integer expression to index into a list`. For `bytes`: `A bytes index must be integer, found <type>`, help `Use an integer expression to read an octet: data[0]`.

**Example (passes):**
```clean
start:
	list<string> names = ["a", "b"]
	string first = names[0]
	print(first)
```

**Example (fails — IDX001):**
```clean
// cln migrate: keep (fails: IDX001)
start:
	list<string> names = ["a", "b"]
	string first = names["0"]     // a string index
	print(first)
```

### IDX002 — Matrix Index Must Be Integer
**Condition:** Matrix bracket access needs an `integer` index.

**Message (old):** `Matrix index must be integer, found <type>`, help `Use an integer expression to index into a matrix`.

**Example (passes):**
```clean
start:
	matrix<number> grid = [[1.0, 2.0], [3.0, 4.0]]
	number x = grid[0][1]
	print(x)
```

**Example (fails — IDX002):**
```clean
// cln migrate: keep (fails: IDX002)
start:
	matrix<number> grid = [[1.0, 2.0], [3.0, 4.0]]
	number x = grid[0.5][1]       // a number index
	print(x)
```

### IDX003 — Pairs Key Must Be String
**Condition:** Pairs bracket access needs a `string` key. A `pairs` type always has `string` keys: writing `pairs<integer, V>` (or any other key type) is this code too.

**Message (old):** `Pairs key must be string, found <type>`, help `Use a key of the type the pairs declares, e.g. pairs["key"] for pairs<string, V>`. For the type: ``a pairs key must be a `string`: write `pairs<string, V>` ``.

**Example (passes):**
```clean
start:
	pairs<string, integer> limits = {daily: 100}
	integer d = limits["daily"]
	print(d)
```

**Example (fails — IDX003):**
```clean
// cln migrate: keep (fails: IDX003)
start:
	pairs<string, integer> limits = {daily: 100}
	integer d = limits[1]          // an integer key
	print(d)
```

### IDX004 — Index On Non-Indexable Type
**Condition:** Bracket access on a value whose type has no bracket access at all. Only `list<T>`, `matrix<T>`, `pairs`, `bytes` and `any` support it. A `string` is read with `.charAt(n)`.

**Message (old):** `Cannot index into type: <type>`, help `Bracket access is only supported on list, matrix, pairs, or any types`.

**Example (passes):**
```clean
start:
	string s = "hello"
	string c = s.charAt(0)
	print(c)
```

**Example (fails — IDX004):**
```clean
// cln migrate: keep (fails: IDX004)
start:
	string s = "hello"
	string c = s[0]    // a string has no bracket access; use s.charAt(0)
	print(c)
```

> **Decided:** the help does not yet name `.charAt(n)` or `bytes`; messages are aligned with the new ones (decision 1.10).

### IDX005 — Index On None
**Condition:** Bracket access on a value whose type is `T?` and that may be `none` at that point ([Optional and none](types/type-system.md#optional-and-none)). It is always a compile-time error: test the value with `if items isnt none`, or write `items!` when it cannot be `none` there.

**Message (old):** ``cannot index `<name>` because it may be `none`: receiver has type `<T>?` and may be `none` here``, help ``Test it first with `if items isnt none`, or write `items!` when it cannot be none there``.

**Example (passes):**
```clean
functions:
	integer first(list<integer>? items)
		if items isnt none
			return items[0]
		return 0
```

**Example (fails — IDX005):**
```clean
// cln migrate: keep (fails: IDX005)
functions:
	integer first(list<integer>? items)
		return items[0]    // items may be none; test it first
```

---

## 8. State Rules

See [State Management](state.md) for how state is declared, changed and watched.

### STATE003 — Computed State Return Type Must Match
**Condition:** The value of each `return` in a computed state body must be assignable to the computed variable's declared type, and computed state variables must not depend on each other in a cycle. Both conditions are this code. A computed body always ends in `return` (decision 2.5).

**Message (old, type):** `Computed state '<name>' body returns <actual>, expected <declared>`, help `Change the return expression to match the declared type <declared>`.

**Message (old, cycle):** `Circular dependency in computed state: '<name>' depends on itself`, help `the chain is a → b → a; computed state variables cannot form dependency cycles`.

**Example (passes):**
```clean
start:
	print(greeting)

state:
	string firstName = "Ana"
	computed:
		string greeting
			return "Hello, " + firstName
```

**Example (fails — STATE003, type mismatch):**
```clean
// cln migrate: keep (fails: STATE003)
start:
	print(total)

state:
	computed:
		integer total
			return "not an integer"    // string is not assignable to integer
```

**Example (fails — STATE003, circular dependency):**
```clean
// cln migrate: keep (fails: STATE003)
start:
	print(a)

state:
	computed:
		string a
			return b    // a depends on b
		string b
			return a    // b depends on a: a cycle
```

### STATE004 — Computed State Assignment
**Condition:** Computed state is read-only. An assignment whose left side is a computed state variable is rejected at compile time; assign the state it is computed from instead.

**Message (old):** `Cannot assign to computed state variable '<name>': it is read-only`, help `Computed state variables are derived values; they cannot be assigned directly`.

**Example (passes):**
```clean
start:
	rename()
	print(fullName)

state:
	string firstName = ""
	string lastName = "Smith"
	computed:
		string fullName
			return firstName + " " + lastName

functions:
	void rename()
		firstName = "Alice"     // fullName follows
```

**Example (fails — STATE004):**
```clean
// cln migrate: keep (fails: STATE004)
start:
	badAssign()

state:
	string firstName = ""
	string lastName = ""
	computed:
		string fullName
			return firstName + " " + lastName

functions:
	void badAssign()
		fullName = "Alice Smith"    // fullName is computed
```

### STATE007 — State Changed Outside Its File
**Condition:** Code in a file that imports another file assigns one of its state variables, writes one of its elements (`cart.items[0] = x`) or changes it in place (`cart.items.add(x)`, `remove`, `removeLast`, `insert`, `clear`). State belongs to the file that declares it: other files read and watch its `public:` state and change it only through that file's public functions ([State Ownership](state.md#state-ownership)). `reset` reaches only the file's own state: `reset cart.total` does not parse (`SYN002`).

**Message (old):** ``state `<name>` belongs to `<module>`; change it through that file's functions``, help `this changes state declared in another file: call one of its public functions instead`.

**Example (passes):**
```clean
// file: app/cart.cln
state:
	public:
		integer total = 0

functions:
	public:
		void addToTotal(integer amount)
			total = total + amount
```

```clean
// file: main.cln
import:
	app/cart

start:
	cart.addToTotal(5)
	print(cart.total)            // reading public state is allowed
```

**Example (fails — STATE007):**
```clean
// cln migrate: keep (fails: STATE007)
// file: main.cln (app/cart.cln as above)
import:
	app/cart

start:
	cart.total = 10              // total belongs to app/cart.cln
```

> **Decided:** an importer never changes another file's state (decisions MOD-16, STA-04, 3.3).

### STATE008 — State `always:` Condition Must Be Boolean
**Condition:** Every line of the `always:` block at the end of `state:` is a condition, `true` or `false`. The conditions are checked after every change to the file's state (an assignment, an element write, a `reset`), before any `watch` runs. A false one is the contract failure [`RUN005`](#run005--assertion-failure). `stripChecks` removes the checks ([State Invariants](state.md#state-invariants-always), [Contracts §6](types/contracts.md#6-runtime-cost-and-stripchecks)).

**Message (old):** ``A state `always:` condition must be true or false, found <type>``, help `Each line of the state's always: block is a condition`.

**Example (passes):**
```clean
start:
	count = 3
	print(count)

state:
	integer count = 0

	always:
		count >= 0
```

**Example (fails — STATE008):**
```clean
// cln migrate: keep (fails: STATE008)
start:
	print(count)

state:
	integer count = 0

	always:
		count + 1    // not a condition
```

> **Decided:** state checks are an `always:` block inside `state:` (decision 3.4, STA-16, STA-17); a `guard` line and a state `rules:` block are `SYN002`.

> **Decided:** new retired `STATE005` for ever, so the state `always:` check took the fresh number `STATE008` (it was `STATE005` before compiler 0.33.238; decision 1.10). Feedback ECR-F3 asks new to register it.

### STATE009 — Computed State Changes State
**Condition:** Reading a computed value never changes the program. A computed body may not assign a state variable, write one of its elements (`items[0] = x`) or change it in place (`items.add(x)`).

**Message (old):** `Computed state '<computed>' changes state variable '<name>'`, help `A computed value only reads state: change the state in a function and let the computed value read it`.

**Example (fails — STATE009):**
```clean
// cln migrate: keep (fails: STATE009)
start:
	print(fullName)

state:
	string first = "a"
	computed:
		string fullName
			first = "z"         // a computed body only reads state
			return first
```

> **Decided:** a computed body may not change state (decision STA-14).

> **Decided:** new retired `STATE006` for ever, so this rule took the fresh number `STATE009` (it was `STATE006` before compiler 0.33.238; decision 1.10). Feedback ECR-F3 asks new to register it.

### Retired STATE codes

| Retired | The condition is |
|---------|------------------|
| `STATE001` | gone with `guard`: a `guard` line under a state variable is `SYN002` (``guard` was replaced by an `always:` block in `state:` ``) |
| `STATE002` | gone with `guard` (it was the rejected update) |
| `STATE005` | retired with new's meaning (state rules); old's state `always:` check is [`STATE008`](#state008--state-always-condition-must-be-boolean) since 0.33.238 |
| `STATE006` | retired with new's meaning (screen state); old's computed-body rule is [`STATE009`](#state009--computed-state-changes-state) since 0.33.238 |

State `rules:` is `SYN002` (``State `rules:` were replaced by an `always:` block in `state:` ``). The `screen` block is `SYN002` too, so there is no screen-state code; old `SCOPE005` is retired.

---

## 9. Import Rules

An `import:` item is an unquoted path from the project root, `.cln` optional, one per indented line. Public functions and state of an imported file are written with its file name: `utils.add()`, `cart.total`. Class names are used plainly. A nickname (`app/x/strings as xs`) is allowed only, and then required on each, when two imports end in the same file name; otherwise it is `SYN002`. Quoted paths are `SYN002` too. See [Modules and Imports](modules.md).

### IMPORT001 — Circular Dependency
**Condition:** Files cannot import each other in a cycle.

**Message (old):** `Circular dependency detected: app/a (<path>) -> app/b (<path>) -> app/a (<path>)`, help `Break the cycle: remove one of the imports, or move what the modules share into a third module that both import`.

**Example (passes):**
```clean
// file: app/a.cln and app/b.cln both import app/shared.cln
import:
	app/shared

functions:
	public:
		integer one()
			return shared.value()
```

**Example (fails — IMPORT001):**
```clean
// cln migrate: keep (fails: IMPORT001)
// file: app/a.cln
import:
	app/b

// file: app/b.cln
import:
	app/a    // a imports b, b imports a
```

### IMPORT002 — Module Not Found
**Condition:** An `import:` path names no file under the project root, or names a built-in module (`math`, `string`, `list`, `json`, `file`, `http`, `time`, ...) or a library. A missing file is always this code, never `COM004`.

**Messages (old):**
- a missing file: ``No file `app/orders/checkout.cln` under the project root``, help ``Imports are paths from the project root (<root>), such as `app/utils`; libraries are named in `libraries:` ``. When the file exists only in one of the old search folders, the message names the root path to write.
- a built-in module: ``` `math` is a built-in module: it needs no import```, help ``Remove `math` from `import:`; call `math.name()` directly``.
- a library: `Module 'frame.server' not found`, help ``... libraries are named in the file's `libraries:` line``.

**Example (passes):**
```clean
// app/orders/cart.cln exists
import:
	app/orders/cart

start:
	print(cart.count())
```

**Example (fails — IMPORT002):**
```clean
// cln migrate: keep (fails: IMPORT002)
import:
	app/orders/checkout    // no such file

start:
	print("x")
```

### IMPORT004 — Duplicate Import Item
**Condition:** The same file appears more than once in one `import:` section, or the same library more than once in the `libraries:` line.

**Messages (old):** `Duplicate import item 'app/utils'`, help `Remove the repeated line from the import: block`; `` `server` is listed twice in `libraries:` ``.

**Example (fails — IMPORT004):**
```clean
// cln migrate: keep (fails: IMPORT004)
import:
	app/utils
	app/utils      // listed twice

start:
	print(utils.add(1, 2))
```

### IMPORT005 — Ambiguous Imported Name
**Condition:** A name used in a file could mean two declarations. Imported functions and state are always written with their file name (`utils.add`, `report.add`), so a file's own `add` and an imported `utils.add` never clash. Classes are used by their plain name. Two files of the program may each declare a class with the same name: each file reaches its own, and a file that imports only one of them reaches that one. A file that sees both (it imports both files, or declares the class and imports a file that also declares it) cannot use the name: each use is `IMPORT005`. Declaring the two classes, and importing both files without using the name, is no error.

**Message (old):** `'<name>' is declared in both '<a>' and '<b>'`, at the use.

```clean
// cln migrate: keep (fails: IMPORT005)
// app/invoice.cln and app/report.cln both declare a class Row
import:
	app/invoice
	app/report

start:
	print("ok")                  // fine: Row is not used
	Row r = Row()                // IMPORT005: both files declare Row
```

> **Decided:** both declarations are allowed and only a use of the shared name is an error, `IMPORT005` at the use (decisions MOD-17, MOD-19; compiler 0.33.241).

### IMPORT006 — Start Block in an Imported File
**Condition:** Only the program's entry file has `start:`. Importing a file never runs code. A file of the package manifest's `shared:` folders is no exception.

**Message (old):** ``Only the program's entry file has `start:`; `s.cln` is imported``, help ``Move this code into a public function of the file and call it from the entry file's `start:` ``.

**Example (fails — IMPORT006):**
```clean
// cln migrate: keep (fails: IMPORT006)
// file: app/s.cln, imported by the entry file
start:
	print("x")

functions:
	public:
		integer three()
			return 3
```

> **Decided:** `start:` only in the entry file (decision 2.4, MOD-10).

### Retired IMPORT codes

| Retired | The condition is |
|---------|------------------|
| `IMPORT003` | gone: an `import:` line names a whole file, never a single name (decision 2.3) |

---

## 10. Library Rules (LIB)

The old toolchain has no library packages. Libraries are **plugins** (`frame.server`, `frame.data`, `frame.ui`, `frame.auth`, `frame.canvas`, `frame.client`, `frame.jobs`, `frame.storage`, `frame.mcp`, `frame.locale`), installed under `~/.cleen/plugins/` by `cleen`. A plugin is a `plugin.toml` manifest plus a `plugin.wasm` built from Clean source:

- A file names the plugins it uses on its first line: `libraries: server, jobs` (the short name of `frame.server`, `frame.jobs`). A package manifest (`main.cln` starting with `package:`) can name them for the whole project.
- `plugin.toml [handles] blocks` lists the `name:` blocks the plugin expands. The compiler runs the plugin's `expand_block_typed` export on each such block; the plugin builds the code through typed-emission bridge calls.
- `plugin.toml [bridge]` declares host functions (`_job_cancel`, ...), `[language] functions` gives the names apps call (`queue.cancel`). Host functions are implemented by `clean-server`, not by the plugin ([Host Bridge](../../spec/platform/HOST_BRIDGE.md), [Execution Layers](../../spec/platform/EXECUTION_LAYERS.md)).
- A plugin's own errors carry the plugin's own code (for example `FRAME-JOBS-E007`) inside a `PLUGIN003` diagnostic, or show as `warning[frame.server]`. See the library pages under [libraries](../libraries/).

There is no `clean.toml`, no `[dependencies]` or `[folders]` table, no registry, no lockfile, no `compiletime function`, no `host_bridge.cln`, no WIT world and no `[security] allowedImports`. The `LIB` codes below have no old counterpart unless one is named; the old plugin codes are listed in §10.7.

> **Not ported (class D):** the new library architecture (packages, `library.toml`, compile-time handlers, host interfaces, worlds) needs the new toolchain. `libraries: server, data` is already the old file form (decision 2.2).

### 10.1 Resolution

#### LIB001 — Library Not Found
Old counterpart: `PLUGIN001`. A plugin named in `libraries:` is not installed.

**Message (old):** `error[PLUGIN001]: Plugin error: Failed to load plugins: Plugin 'frame.nosuch' not found. Install with: cleen plugin add frame.nosuch`.

```clean
// cln migrate: keep (fails: PLUGIN001)
libraries: nosuch

start:
	print("x")
```

#### LIB002 — Library Version Conflict
Not available in the old toolchain: one version of each plugin is installed at a time. A plugin whose `[compatibility] min_compiler_version` is newer than the compiler is `PLUGIN001` (`plugin 'frame.jobs' ... requires compiler 9.0.0 or newer ([compatibility].min_compiler_version), but this compiler is 0.33.236`).

#### LIB003 — Library Cyclic Dependency
Not available in the old toolchain: plugins do not depend on each other.

#### LIB004 — Library Manifest Invalid
Old counterpart: `PLUGIN025`. A `plugin.toml` given with `--plugin-override` that is not valid TOML stops the build with `error[PLUGIN025]: --plugin-override <name>=<path> — malformed plugin.toml at <path>: TOML parse error ...`. A bridge function whose `params` or `returns` names something that is not a type stops the plugin from loading: `error[PLUGIN025]: plugin '<name>' at <path>: bridge function `<function>` uses the type `strng`, which is not a type`. A type is a built-in type (with or without a width tag such as `integer:i64`), a type the plugin's `[language] types` list declares, `T?` of one, or `list<T>` / `pairs<K, V>` of them. Two more manifest rules are checked when the plugin loads (plugin-contract.md §1.2): `[plugin] name` must be a plugin name, lowercase segments joined by `.` (`error[PLUGIN025]: plugin '<name>' at <path>: `[plugin] name = "Acme_Greet"` is not a plugin name ...`), and every export the manifest names to expand or validate a block must be a function `plugin.wasm` exports (`error[PLUGIN025]: plugin '<name>': block `greet:` is expanded by `expand_greet`, which <path>/plugin.wasm does not export ...`).

### 10.2 Blocks and Handlers

#### LIB006 — Unknown Block Handler
Not available in the old toolchain: `[handles] blocks` and the plugin's exports are not cross-checked.

#### LIB020 — Block Name Unresolved
Old counterpart: `PLUGIN023`, a block that no plugin of the file handles, with or without a `libraries:` line. A line that looks like the removed `plugins:` line is `SYN002` instead.

**Message (old):** ``No library handles block 'jobs:'. Name the owning library in the file's `libraries:` line or remove the block``

```clean
// cln migrate: keep (fails: PLUGIN023)
start:
	print("x")

jobs:
	Cleanup:
		print("y")
```

#### LIB021 — Reserved Block Name
Old counterpart: `PLUGIN024`. A plugin whose `plugin.toml` registers a reserved block name — a keyword, a section name (`state`, `functions`, ...) or a core type name — is refused when it loads. Not reachable from application source with the installed plugins.

### 10.3 Compile-time Execution

#### LIB007 — Compiletime Side Effect
Not available in the old toolchain: a plugin's WASM runs in the compiler with stub imports only.

#### LIB008 — Compiletime Type Error
Not available in the old toolchain as a code. Code a plugin builds is type-checked with the program; a wrong emission argument is one of the plugin-author codes `PLUGIN012`–`PLUGIN017` (§10.7).

#### LIB009 — Compiletime Budget Exceeded
Not available in the old toolchain. The nearest limit: a block whose expansion keeps producing blocks for 8 nested passes is `PLUGIN011`.

#### LIB022 — Compiletime Trap
Old counterpart: `PLUGIN009`, the plugin's `expand_block_typed` trapped. Not reachable from application source with the installed plugins.

#### LIB026 — Invalid Handler Diagnostic
Not available in the old toolchain. A plugin's error is reported as `PLUGIN003` with the plugin's own code in the text, at the user's block:

**Message (old):** ``error[PLUGIN003]: Plugin error: Plugin 'frame.jobs' failed to expand 'jobs:': plugin `frame.jobs` failed typed emission of block `jobs` (return=1, errors: [FRAME-JOBS-E007] ChargeOrder: retry maxAttempts must be 1 to 100, got `500`)``.

A plugin that runs past its time limit, or calls a function the plugin sandbox does not offer (``file.read` is not available inside a plugin: the plugin sandbox has no file access``), is `PLUGIN003` too.

```clean
// cln migrate: keep (fails: PLUGIN003)
libraries: server, jobs

jobs:
	ChargeOrder:
		retry:
			maxAttempts: 500
		print("x")
```

### 10.4 Host Function Bindings

#### LIB011 — Host Function Signature Mismatch
Old counterpart (in part): `PLUGIN002`, two loaded plugins declare the same bridge function with different signatures: `` PLUGIN002: bridge function `<name>` is declared by both `<first>` (<params>) -> <ret> and `<second>` (<params>) -> <ret> with different signatures ``. Two plugins with the same signature are accepted. A plugin is not checked against the host: a mismatch shows only when the server loads the program.

#### LIB012 — Host Function Unbound
Not available in the old toolchain as a code: there are no worlds. A plugin names its host class in `plugin.toml` (`server`, `browser`), and the build target picks the imports.

#### LIB013 — Host Function Sandbox Denied
Not available in the old toolchain.

#### LIB019 — Host Bridge Declaration Misplaced
Not available in the old toolchain. Plugin source declares host imports in an `external:` block, which stays the old form (decision of 2026-12-10, FS-11).

### 10.5 Capabilities

Capabilities are declared with `can Name:` and claimed by classes with `can Name` ([Classes](types/classes.md)). Plugins do not add capabilities to user classes.

#### LIB016 — Capability Conflict
Not available in the old toolchain.

#### LIB027 — Test Helper Outside Tests
Not available in the old toolchain: there are no `test.blocks` helpers.

### 10.6 Resource and Scope Limits

#### LIB014 — Library Resource Limit
Not available in the old toolchain.

#### LIB017 — Folder Scope Unclaimed
Not available in the old toolchain: there is no `[folders]` table. A plugin's `[paths] owns` says which folders it processes; a block outside them is a plugin warning, for example `warning[frame.server]: endpoints: block should be in app/server/`.

#### LIB018 — Folder Scope Ambiguous
Old counterpart: `PLUGIN002`, two loaded plugins handle the same block name.

**Message (old):** `error[PLUGIN002]: Plugin error: Failed to load plugins: Failed to build plugin registry: Registration conflict for 'jobs:': already handled by 'frame.jobs', cannot register 'frame.storage'`. The installed plugins never conflict; it was checked with a test copy of a plugin.

### 10.7 Plugin and request-context codes (old only)

These codes have no section in the new layout. `PLUGIN001`, `PLUGIN002`, `PLUGIN003` and `PLUGIN019` are reachable from application source; the others are errors of a plugin's own code (its `plugin.toml` or its typed-emission calls) and are not reachable from an application with the installed plugins.

| Code | Name | Condition |
|------|------|-----------|
| `PLUGIN001` | `PluginNotFound` | A plugin named in `libraries:` is not installed, or needs a newer compiler (§10.1) |
| `PLUGIN002` | `PluginRegistrationConflict` | Two plugins handle the same block name, or declare one bridge function with different signatures (§10.4, §10.6) |
| `PLUGIN003` | `PluginExpansionFailed` | A plugin's `expand` (or `validate`) export returned an error for a block; the diagnostic is at the user's block (§10.3) |
| `PLUGIN004` | `ArtifactBuildCycle` | Building a plugin artifact would build itself again |
| `PLUGIN006` | `UnsupportedExpansionVersion` | The plugin's `expansion_version` is newer than the compiler supports |
| `PLUGIN007` | `BridgeHostClassMismatchInEmission` | `_emit_external` named a host class that does not match the build target |
| `PLUGIN008` | `ConsumedHandleReuse` | A plugin reused an emission handle that was already consumed |
| `PLUGIN009` | `PluginTrapDuringTypedEmission` | The plugin's `expand_block_typed` trapped |
| `PLUGIN010` | `LegacyV1PluginRejected` | A plugin built for the v1 string-emission interface was refused |
| `PLUGIN011` | `ExpansionCycle` | A block was still being expanded after 8 nested passes |
| `PLUGIN012` | `ExpressionInStatementContext` | `_emit_stmt_from_source` got an expression that is not a statement |
| `PLUGIN013` | `InvalidBatchSpec` | The JSON spec of `_emit_helpers_batch` / `_emit_class_full` is malformed or too large |
| `PLUGIN014` | `StickyErrorTripped` | An emission call failed and later calls were skipped |
| `PLUGIN015` | `InvalidExpressionSource` | `_emit_expr_from_source` got text that is not an expression |
| `PLUGIN016` | `StatementInExpressionContext` | `_emit_expr_from_source` got a statement |
| `PLUGIN017` | `InvalidEmissionArgument` | An emission call got an argument it cannot use |
| `PLUGIN018` | `AssembleTypedIllegalBridge` | A structural emission call was made inside `assemble_typed` |
| `PLUGIN019` | `PluginHelperNotEmitted` | A plugin function that needs a generated helper is called, but no block made the plugin emit it |
| `PLUGIN020` | `ArtifactKindUnsupported` | A plugin artifact declares a source kind the compiler does not support (was `PLUGIN-ARTIFACT-UNSUPPORTED`) |
| `PLUGIN021` | `CallbackTargetMissing` | A bridge declares a callback whose `plugin_target` plugin is not loaded (was `PLUGIN-CALLBACK-TARGET-MISSING`) |
| `PLUGIN022` | `CallbackConflict` | Two plugins declare a callback for the same bridge function and purpose (was `PLUGIN-CALLBACK-CONFLICT`) |
| `PLUGIN023` | `BlockNameUnresolved` | A block no plugin of the file handles (§10.2) |
| `PLUGIN024` | `ReservedBlockName` | A plugin registers a reserved block name (§10.2) |
| `PLUGIN025` | `PluginManifestInvalid` | A `plugin.toml` is not valid TOML, a bridge type names no type, the plugin's name is not a plugin name, or an expand / validate export it names is missing from `plugin.wasm` (§10.1, `LIB004`) |
| `PLUGIN026` | `BridgeHostMismatch` | A call reaches a bridge function declared for other hosts than the build target (`LIB012`) |
| `PLUGIN027` | `ArtifactEmissionFailed` | A plugin artifact could not be produced |
| `CONC002` | `RequestContextOutsideHandler` | A request-context call or field (`req.*`, `res.*`, `session.*`, most `auth.*`) outside a request handler |
| `CONC001` | retired | A `state:` variable may be used in a `background` line |

Plugin errors carry their code like every other diagnostic: `error[PLUGIN003]: ...` in the text form, and the `code` field and the block's line with `cln compile --json`.

> **Decided:** the `PLUGIN` and `CONC` codes exist only in old: plugins are old's library mechanism (new's library packages and `LIB` codes are class D), and request data outside a handler is a compiler check in old (SMB-02). Feedback asks new to define them (feedback-to-new, error codes).

#### PLUGIN019 — Plugin Helper Not Emitted
**Condition:** A plugin function marked `maps_to_helper` in `plugin.toml` (for example `auth.consumeResetToken`, helper `__auth_consumeResetToken`) is called, but no block of the program made the plugin emit the helper.

**Message (old):** ``` `auth.consumeResetToken` needs the helper `__auth_consumeResetToken` of plugin `frame.auth`, which the plugin did not emit in this program```, help ``plugin `frame.auth` generates `__auth_consumeResetToken` when one of its blocks is declared; add that block (see the plugin's documentation)``.

```clean
// cln migrate: keep (fails: PLUGIN019)
libraries: server, auth

endpoints:
	GET "/p":
		return server.json({ok: auth.consumeResetToken("editor")})   // no auth: block
```

#### CONC002 — Request Context Outside a Handler
**Condition:** A request-context call (`req.*`, `res.*`, `session.*`, `auth.*` except `auth.hashPassword`, `auth.verifyPassword`, `auth.hasPermission`, `auth.createResetToken`, `auth.consumeResetToken`) outside a request handler. A function is a handler when it is a generated route function, has a parameter named `req` / `request` or of type `Request`, is registered through a bridge that declares `registers_handler_at_arg`, or is emitted by a plugin with the request-handler flag (`_emit_function` flag 16, such as a `middleware Name` step). A local variable of that name hides the namespace.

**Message (old):** `Request-context builtin 'session.get' is used outside a request handler. Request-context values are only available inside endpoint handler functions (...). Move this call into a handler or pass the needed value as a parameter.`

```clean
// cln migrate: keep (fails: CONC002)
libraries: server

start:
	print(session.get("x"))
```

The field forms `req.path`, `req.params.id`, `req.headers` outside a handler are `CONC002` too.

> **Not ported (class D):** in new, request data outside a handler would be the server library's own diagnostic, which needs the new library architecture.

---

## 11. Compilation Rules (COM)

These codes report a fault inside the compiler, or a source file it cannot read. None of `COM001`–`COM004` and `COM006` is reachable from valid or invalid source in the old compiler: every source error is reported earlier with its own code.

### COM001 — WASM Generation Error
**Condition:** The code generator failed to produce valid WASM for a construct. Not reachable from source in the old compiler.

### COM002 — Optimization Error
**Condition:** An optimization pass produced invalid code. Defined but never emitted by the old compiler.

### COM003 — Memory Layout Error
**Condition:** Memory allocation or layout calculation failed. Not reachable from source in the old compiler.

### COM004 — Module Resolution Error
**Condition:** Multi-file compilation failed to resolve module dependencies. A missing import is `IMPORT002`, never `COM004`. The old compiler uses it only inside `cln migrate` (a quoted import of a missing file is noted as `Module error: Imported file '<path>' not found`); not reachable from `cln check` or `cln compile`.

### COM005 — Target Feature Unsupported
Not available in the old toolchain: there is no check that a build target supports a feature. There are no worlds, and a plugin or bridge function that a host lacks shows only when that host loads the program. An entry file that cannot be read, which old reported as `COM005` before 0.33.238, is [`COM015`](#com015--source-file-unreadable).

### COM008 — Target Size Budget Exceeded
Not available in the old toolchain: there is no size budget.

### COM006 — Function Not Found During Compilation
**Condition:** A function that passed semantic analysis could not be located during code generation. Defined but never emitted by the old compiler.

### COM009 — Internal Compiler Error
**Condition:** The compiler broke one of its own rules: a check inside the compiler that has no code of its own failed. Always a compiler bug; report it. A Rust panic still prints a panic message without a code.

### COM010 — WIT Signature Mismatch
Not available in the old toolchain: there is no WIT. The host contract is the bridge function list ([Host Bridge](../../spec/platform/HOST_BRIDGE.md), [function registry](../../spec/platform/function-registry.toml)).

### COM011 — Interface Version Mismatch
Not available in the old toolchain.

### COM012 — Import Not in World
Not available in the old toolchain.

### COM013 — Program Import Denied
Not available in the old toolchain: there is no `[security] allowedImports`.

### COM014 — Deprecated Interface Member
Not available in the old toolchain.

### COM015 — Source File Unreadable
**Condition (old only):** The entry file given on the command line (`cln compile nothere.cln`) or in the package manifest's `entry:` cannot be read.

**Messages (old):** `Failed to read entry file: No such file or directory (os error 2)`; `Package entry <path>: No such file or directory (os error 2)`

```text
package: MyApp
	entry: app/nothere.cln       // COM015: the entry file does not exist
```

> **Decided:** new's `COM005` is a target-feature check, so old moved its unreadable-file case to the fresh number `COM015` (decision 1.10). Feedback asks new to register it.

### Retired COM codes

`COM007` was never assigned in the old toolchain.

---

## 12. Build Rules (BLD)

The new build-limit codes `BLD001`–`BLD003` (source file size, import depth, compile time) are not available in the old toolchain: it has no compiler request and no build limits. Old `BLD001` was a different code, retired with the `build:` block: a `build:` block in a code file is `SYN002` (``The `build:` block was removed: write `stripChecks: true` in the package manifest (`main.cln` starting with `package:`), or build with `cln compile --release` ``); `stripChecks: true` goes in the package manifest ([Contracts §6](types/contracts.md#6-runtime-cost-and-stripchecks)).

The old multi-file compiler has two layout codes of its own:

### BLD010 — Obsolete Render Target Layout
**Condition:** The project still has `app/web/pages/`, has no `app/ui/web/pages/`, and an active plugin (`frame.ui`) owns folders under `app/ui/web`. Compilation stops.

**Message (old):** ``Folder layout out of date: `app/web/` is no longer recognized. Move: `app/web/` → `app/ui/web/`, `app/ui/` (any non-target content) → `app/ui/shared/`. Update `entry:` in main.cln accordingly.``

### BLD011 — Code After Package Manifest
**Condition:** A file whose first line is `package:` is the project manifest: it holds build settings only (`entry:`, `shared:`, `folders:`, `commands:`, `target:`, `plugins:`, `stripChecks:`), all indented under `package:`, and is never compiled itself. A second top-level line such as `start:` or `functions:` is this error.

**Message (old):** ``` `start:` follows the `package:` manifest. A manifest file holds only build configuration; code after it is never compiled.```

```text
package: MyApp
	entry: app/main.cln

start:                           // BLD011
	print("x")
```

> **Decided:** the `app/web/` layout check and the `package:` manifest are old's project layout (SMB-04), so old keeps both codes. They were `BLD-LAYOUT` and `BLD-MANIFEST` before 0.33.238 and took fresh numbers in the `PREFIX###` form (decision 1.10). New has neither (its project manifest is `clean.toml`); feedback asks new to register them.


The named folders of decision 05 ([Named Folders](modules.md#named-folders), [File Module](stdlib/core.md#file-module)) add three codes. They check what the compiler can see: the manifest's `folders:` list and literal paths. A path built at run time is checked by the server when the call runs, and a refused call raises a failure.

### BLD012 — Path Outside Folders
**Condition:** A literal path given to `file.read`, `file.lines`, `file.readBytes`, `file.write`, `file.writeBytes`, `file.append`, `file.exists` or `file.delete` does not start with a folder the manifest names (`data` when there is no `folders:` list), or climbs out of it with `..`, or is absolute.

**Message:** `` `{path}` is not inside a named folder: start it with one of {folders} (folders are listed in the package manifest) ``

```clean
// cln migrate: keep (fails: BLD012)
start:
	string s = file.read("/etc/passwd")       // BLD012
```

### BLD013 — Write To Read-Only Folder
**Condition:** A literal path given to `file.write`, `file.writeBytes`, `file.append` or `file.delete` starts with a folder the manifest marks `read-only`.

**Message:** `` `{path}` is in the read-only folder `{folder}` ``

### BLD014 — Invalid Folder Entry
**Condition:** A line of the manifest's `folders:` list has a name that is not one lowercase word, a name already listed, or a path that is empty, absolute or contains `..`; or the line is not `name: "path"` with an optional `read-only`.

**Message:** `` Invalid folder `{name}` in `folders:`: {reason} ``

```text
package: MyApp
	folders:
		uploads: "../shared"             // BLD014
```

Command-line programs (decision 06, [Command-Line Programs](modules.md#command-line-programs), [Process Module](stdlib/core.md#process-module)) add three codes. A command name built at run time is checked by clean-runner when the call runs, and a refused call raises a failure.

### BLD015 — Invalid Command Entry
**Condition:** A line of the manifest's `commands:` list has a name that is not one lowercase word, a name already listed, or a program that is empty or contains a space; or the line is not `name: "program"`.

**Message:** `` Invalid command `{name}` in `commands:`: {reason} ``

```text
package: Specs
	commands:
		git: "git status"                // BLD015
```

### BLD016 — Command Not Listed
**Condition:** The literal name given to `process.run` or `process.runFor` is not in the manifest's `commands:` list (with no list, no name is listed).

**Message:** `` `{name}` is not a listed command: add it to `commands:` in the package manifest ``

```clean
// cln migrate: keep (fails: BLD016)
start:
	ProcessResult r = process.run("rm", ["-rf", "data"])   // BLD016
```

### BLD017 — Command-Line Only
**Condition:** `env.args`, `process.run`, `process.runFor` or `process.exit` is called in a program that has `endpoints:`, or in browser code. Only a command-line program (`start:` and no `endpoints:`) has command words, an exit code and other programs to run.

**Message:** `` `{call}` is only for command-line programs: this program has `endpoints:` ``
---

## 13. Runtime Rules (RUN)

A **trap** prints its message and stops the program; `onError` never sees it. A **failure** is handled by `onError`, and `error.code` gives its code ([Failures and traps](errors.md#failures-and-traps)). A trap prints its code with its message: `error[RUN003]: division by zero`.

### RUN001 — Memory Violation
**Condition:** WASM execution accessed memory outside its bounds. A trap. Not reachable from source in the old compiler: index and position errors are `RUN022`.

### RUN002 — Stack Error
**Condition:** WASM stack overflow or underflow, for example recursion without an end. A trap; the runtime prints `wasm trap: call stack exhausted`.

### RUN003 — Arithmetic Error
**Condition:** Integer `/` or `%` by zero (any integer size), and integer `^` with base 0 and a negative exponent, print `error[RUN003]: division by zero` and stop the program. A `number` divided by zero is not an error: `1.0 / 0.0` is infinity, `0.0 / 0.0` is not-a-number ([Arithmetic Operators](syntax/expressions.md#arithmetic-operators)).

Integer arithmetic never wraps: an overflow is the trap [`RUN012`](#run012--integer-overflow). Storing a run-time value into a sized integer type it does not fit is a catchable failure, `300 does not fit in integer:8`; with a constant it is `SEM001` at compile time.

```clean
start:
	integer z = 0
	integer q = 10 / z onError -1     // stops the program: division by zero
	print(q)
```

> **Decided:** division by zero and integer overflow are traps; a value that does not fit a sized type is a failure (decision 2.1, gaps ERR-01, ERR-03).

### RUN004 — Reference Error
**Condition:** `value!` on a `none` value. A trap: ``error[RUN004]: Reference error: `!` was applied to none``.

### RUN005 — Assertion Failure
**Condition:** A contract was false at run time: a `before:` line when the function was called, an `after:` line when it returned, a class's `always:` after the constructor or before or after a public method, or a state's `always:` after a change ([Contracts](types/contracts.md)). A trap.

**Messages (old):** `error[RUN005]: Contract violation: before failed at <function>:<line>` / `after failed at <function>:<line>`, `always failed in <Class> before|after <method>`, `always failed in state after <name> changed`; then `  Expression: <condition>` and, for state, `  Actual: <name> = <value>`.

```clean
start:
	print(half(-2))        // error[RUN005]: Contract violation: before failed at half:7

functions:
	integer half(integer n)
		before:
			n >= 0
		return n / 2
```

### RUN006 — Json Parse Error
**Condition:** `json.textToData` on malformed JSON that no more specific code covers (`tru`, empty text, a byte order mark), including text that ends where a value should start (`{"a":`, `[1,`). A failure: `JSON parse error: malformed JSON`. See [JSON Module](stdlib/core.md#parsing-json) and [Conformance Testing](stdlib/core.md#conformance-testing-for-standard-library-parsers).

### RUN007 — Json Invalid Number
**Condition:** An invalid number (`01`, `1e`, `.5`) or one outside the 64-bit float range. A failure: `JSON parse error: invalid number`.

### RUN008 — Json Invalid String
**Condition:** An invalid string (a bad escape, a control character, a lone surrogate) or text that is not UTF-8. A failure: `JSON parse error: invalid string`.

### RUN009 — Json Invalid Structure
**Condition:** A misplaced or missing `,` `:` `]` `}` (also when the text ends where one should come: `[1`, `{"a":1`), a key that is not a string, or text after the value. A failure: `JSON parse error: invalid structure`. Duplicate keys are not an error: the last value wins (decision STD-48).

### RUN010 — Json Depth Exceeded
**Condition:** Array and object nesting deeper than 1000 levels (1000 parse). A failure: `JSON parse error: nesting deeper than 1000 levels`.

```clean
start:
	any data = json.textToData("[1,]") onError:
		print(error.code default "none")      // RUN009
		return
	print("parsed")
```

The implementation-defined JSONTestSuite inputs are pinned in `clean-language-compiler/tests/cln/stdlib/json/implementation-defined.md`. `cln run` (clean-runner 0.2.13 or later) and `clean-server` give the codes above.

### RUN012 — Integer Overflow
**Condition:** On `integer` (64-bit) and `integer:64u`, a `+`, `-`, `*`, `^`, unary `-` or `math.abs` result outside the type, and `MIN / -1`; on `integer:32u`, a unary `-` of a value above 0. Binary arithmetic on `integer:32u` is computed in `integer` (types/type-system.md), so a result too large for `integer:32u` is the fit check `RUN003` when it is stored back. A trap: `error[RUN012]: integer overflow`. (Integer overflow was part of `RUN003` before compiler 0.33.238.)

```clean
start:
	integer big = 9223372036854775807
	print(big + 1)        // error[RUN012]: integer overflow
```

> **Decided:** every integer overflow is a trap (decision 2.1), and new's `RUN012` names only signed-division overflow; old uses `RUN012` for all of them (decision 1.10). Feedback asks new to widen `RUN012`.

### RUN013 — Invalid Integer Conversion
**Condition:** `.toInteger()` of a `number` that is not-a-number or does not fit the integer type. A failure, not a trap: `onError` handles it and `error.code` is `"RUN013"`.

**Message (old):** `NaN does not fit in integer` (or `<value> does not fit in integer`)

```clean
start:
	number n = 0.0 / 0.0
	integer i = n.toInteger() onError:
		print(error.code default "none")      // RUN013
		return
	print(i)
```

> **Decided:** a conversion that does not fit is a failure the program can handle (TYP-05); new's `RUN013` is a trap. Feedback ECR-F1 asks new to make it a failure.

### RUN021 — `any` Conversion Failed
**Condition:** A conversion out of `any` (`asInteger()`, `asNumber()`, `asString()`, `asBoolean()`, `asBytes()`, `asList()`, `asPairs()`, or `ClassName.fromData(value)`) found a type tag it does not accept ([The `any` type](types/type-system.md#the-any-type)). A failure.

**Message (old):** `expected <type>, got <tag>`; from `fromData`, prefixed with the path of the failing field (`tags[1]: expected string, got integer`), or `<path>: missing` for a required field that is absent or `none`.

```clean
start:
	any data = json.textToData("{\"name\": \"Ana\"}")
	integer n = data.name.asInteger() onError -1     // RUN021: expected integer, got string
	print(n)
```

### RUN022 — Index Out of Range
**Condition:** A position outside its value. A trap.

- A list read, written or shrunk at an index outside `0` to `length() - 1` (`items[i]`, `items[i] = v`, `items.remove(i)`): `error[RUN022]: index <i> is outside a list of length <n>`. A matrix index outside the matrix names the matrix: `row index <i> is outside a matrix of <n> rows` (`A[i]`), `column index <j> is outside a matrix of <n> columns` (`A[i][j]`).
- A text position outside the text: `charAt(i)` and `charCodeAt(i)` need `0 <= i < length()`, `substring(start, end)` needs `0 <= start <= end <= length()`: `index <i> is outside a text of length <n>`, or `substring end <e> is before its start <s>`. Nothing is clamped.
- A `bytes` read `data[i]` outside `0` to `length() - 1`: `index <i> is outside bytes of length <n>`. `data.slice(start, end)` clamps and never traps.
- `first()`, `last()` or `peek()` on an empty list, and `remove()` without an index on an empty `.line` / `.pile` list: `index 0 is outside a list of length 0`. `removeLast()` on an empty list: `index -1 is outside a list of length 0`.

Reading a missing element of an `any` value is not this code: it gives `none`.

### RUN023 — Matrix Size Mismatch
**Condition:** A matrix operation got sizes it cannot combine. A trap.

**Messages (old):** `error[RUN023]: matrix sizes do not match` (`+`, `-`, `*`), `matrix is not square` (`determinant()`, `inverse()`). A literal with rows of different lengths is `SEM001` at compile time (`The rows of a matrix have one length: row 0 has 1 items, row 1 has 2`). A square matrix with no inverse is not `RUN023`: `inverse()` raises the failure `matrix is singular`.

### Other traps without a code

- A range `step` that is 0 when the loop starts: `range step is 0`.
- `string.fromCharCode(code)` with a code below 0, above 1114111, or from 55296 to 57343: `character code <c> is not a Unicode character: character codes are 0 to 1114111, without 55296 to 57343`.

---

## 13a. Validator (VAL, old only)

The `validator Name:` block is built into the old compiler ([Validator](../libraries/validator.md), [grammar §7](../../spec/grammar/grammar.ebnf)). Every line has one place and one form, and no line is ever dropped. All codes are compile-time errors; a check never raises at run time.

```clean
start:
	ValidationResult result = SignupRules.check({email: "ada", age: 9})
	if not result.ok
		iterate problem in result.errors
			print(problem.field + ": " + problem.message)

validator SignupRules:
	field email:
		required: true
		match: "email"
	field age:
		type: integer
		min: 13
```

### VAL001 — Unknown Rule
**Condition:** A line of a `validator` block that is no line of the block: an unknown rule word, the removed `oneOf:` / `length:` / `messages:`, a `message:` under a rule that never fails (`trim:`, `default:`, `rules:`, `items:`) or out of place, a line under `extends:` / `check:`, a line indented to no entry.

**Message (old):** `` `foo` is not a validator rule ``, help `The rules are required, requiredIf, default, trim, type, allowedValues, match, min, max, minLength, maxLength, sameAs, custom, rules, items`; or `` `<word>` is not a line of a validator block ``.

```clean
// cln migrate: keep (fails: VAL001)
start:
	print("x")

validator Rules:
	field a:
		foo: 3
```

### VAL002 — Rule Value Invalid
**Condition:** A rule's value has the wrong form: `min:` with text, `minLength:` with a negative or non-whole number, `type:` with an unknown type, `required: false` / `trim: false` (leave the line out), a bare pattern name (`match: email` instead of `match: "email"`), `custom:` / `rules:` with something that is not a class name, a quoted valid field name (`field "email":`), a `{placeholder}` its rule does not give, a second `check:` line, `sameAs:` / `requiredIf:` naming the field itself.

**Message (old):** `` `min:` has a value of the wrong form ``, help `min: 13`.

```clean
// cln migrate: keep (fails: VAL002)
start:
	print("x")

validator Rules:
	field a:
		min: "three"
```

### VAL003 — Unknown Pattern
**Condition:** `match:` names no pattern of the pattern list ([Pattern Names](stdlib/core.md#pattern-names)).

**Message (old):** `` `postcode` is not a pattern name ``, help `The patterns are email, url, uuid, phone, date, integer, number, alphanumeric, slug, numeric, alpha, time, ipv4, hexColor`.

```clean
// cln migrate: keep (fails: VAL003)
start:
	print("x")

validator Rules:
	field a:
		match: "postcode"
```

### VAL004 — Custom Check Invalid
**Condition:** `custom: Class` names a class that does not claim the capability `Check` (`boolean check(any value)`), or names no class in a file without imports.

**Message (old):** `custom: Plain does not claim the capability Check`, help ``Write `class Plain can Check` with `boolean check(any value)` ``.

```clean
// cln migrate: keep (fails: VAL004)
start:
	print("x")

class Plain
	public:
		integer n = 0

validator Rules:
	field a:
		custom: Plain
```

### VAL005 — Field Name Missing
**Condition:** A `field` entry without its name or colon, a rule line that is not under a `field` entry, or `Rules.checkField("x", value)` naming a field the block (with its `extends:` chain) does not have.

**Messages (old):** `the field entry has no field name`, help `field email:`; `validator Rules has no field x`, help `The fields of Rules are a`.

```clean
// cln migrate: keep (fails: VAL005)
start:
	ValidationResult r = Rules.checkField("x", "v")
	print(r.ok)

validator Rules:
	field a:
		required: true
```

### VAL006 — Input Check Invalid
**Condition:** `check: Class` names a class that does not claim the capability `CheckInput` (`list<ValidationError> checkInput(pairs<string, any> data)`), or names no class in a file without imports.

**Message (old):** `check: Plain does not claim the capability CheckInput`.

```clean
// cln migrate: keep (fails: VAL006)
start:
	print("x")

class Plain
	public:
		integer n = 0

validator Rules:
	check: Plain
	field a:
		required: true
```

### VAL007 — Nested Rules Unknown
**Condition:** `rules: Name` names no `validator` block.

**Message (old):** `rules: Plain names no validator block`, help `` rules: names another `validator` block ``.

```clean
// cln migrate: keep (fails: VAL007)
start:
	print("x")

class Plain
	public:
		integer n = 0

validator Rules:
	field a:
		type: pairs
		rules: Plain
```

### VAL008 — Rules Conflict
**Condition:** A field's rules cannot both hold: `default:` with `required: true`; `items:` without `type: list`; `rules:` without `type: pairs`; a rule that never applies to the declared type (`min:` / `max:` need `integer` or `number`, `minLength:` / `maxLength:` / `match:` need `string`); a rule written twice in one field; a field named twice in one block; `sameAs:` / `requiredIf:` under `items:`.

**Message (old):** `` role has `default:` and `required: true`: the default fills it, so it can never be missing ``, help `Keep one of the two lines`.

```clean
// cln migrate: keep (fails: VAL008)
start:
	print("x")

validator Rules:
	field role:
		required: true
		default: "viewer"
```

### VAL009 — Extends Invalid
**Condition:** `extends:` names something that is not a `validator` block, appears twice in one block, or a chain of `extends:` comes back to its own block.

**Message (old):** `the extends: chain of A comes back to A`, help `` Remove one `extends:` line from the chain ``.

```clean
// cln migrate: keep (fails: VAL009)
start:
	print("x")

validator A:
	extends: B
	field a:
		required: true

validator B:
	extends: A
	field b:
		required: true
```
