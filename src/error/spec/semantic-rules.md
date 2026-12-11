# Clean Language Semantic Rules

**Authority:** This file is the single source of truth for semantic rules (Principle 3).
**Version:** 1.3.0
**Date:** 2026-12-07

Every rule has a numbered code. When the compiler rejects code for a semantic reason, the error message must include the rule code. A diagnostic without a code is incomplete (Principle 4).

---

## Error Code Ranges

These are the codes this file defines a rule for, by category. `error-codes.md` is the full registry; codes PLUGIN006–PLUGIN016 are defined in the typed-emission contract (`framework/contracts/typed-emission.md`), not here. CONC001 is retired: a `state:` variable may be used in a `background` line (specification 19), so there is no rule for it.

| Codes | Category | Phase |
|-------|----------|-------|
| SYN001–SYN008, SYN100–SYN101 | Syntax (parser) | Parsing |
| SEM001–SEM016, SEM022, SEM023, SEM028, SEM029 | Semantic (type, scope, access, capabilities, constants, `any`) | HIR validation, resolver, type checker |
| SCOPE001–SCOPE007 | Scope rules | Resolver, type checker |
| FUNC001–FUNC012 | Function rules | HIR validation, resolver |
| CLASS001–CLASS012 | Class and contract rules | Parser, HIR validation, type checker |
| IDX001–IDX005 | Index access rules | Type checker |
| STATE003–STATE006 | State rules (STATE001, STATE002 retired) | Type checker, runtime |
| IMPORT001–IMPORT006 (IMPORT003 retired) | Import rules | Module resolver |
| PLUGIN001–PLUGIN003, PLUGIN018, PLUGIN019 | Plugin rules | Plugin loader, plugin expansion |
| COM001–COM006 | Compilation (codegen, module) | Code generation |
| BLD001 | Build configuration (`build:` block) | HIR validation |
| VAL001–VAL009 | Validator (`validator` block) | Parser, HIR builder |
| BLD-LAYOUT, BLD-MANIFEST | Build (multi-file) | Project layout discovery |
| RUN001–RUN010, RUN021–RUN023 | Runtime (execution) | WASM execution |

---

## Syntax Rules (SYN)

### SYN001 — Invalid Token
The lexer encountered a character that is not valid in any context.

It also covers a declared name that starts with `_` (decision 2.6): `integer _count = 3` is SYN001 — `` "`_count` is not a valid name: a name starts with a letter" ``. Calls of the built-in `_` bridge functions, their declarations in an `external:` block and the code a plugin generates are not affected.

### SYN002 — Unexpected Token
A token appears where the grammar does not allow it.

It also covers a `+` in front of a value: Clean has no unary plus (`integer a = +5` is SYN002; write `5`).

It also covers the forms removed in convergence Phase 4A, each with a message that names the new form: `null` (`"\`null\` is not a Clean word: write \`none\`"`, decision 1.6); an `if c then a else b` expression (decision 1.7); `print x`, `print(x) +` and `print(a, b)` (decision 2.3: only `print(x)`, which always ends the line). A line break outside brackets inside an expression is SYN002 too (decision 1.10, EXP-03).

It also covers the file and import forms removed in convergence Phase 4B (decisions 2.2, 2.9 and batch 2 2.3):
- a `plugins:` block — `` "`plugins:` was removed: write `libraries: server` as the first section" ``; a full name in `libraries:` — `` "a library is named by its short name: write `server`, not `frame.server`" ``
- a quoted pairs key that is a valid name — `` "`"daily"` is a valid name: write the key without quotes, `daily:`" ``; a number or boolean pairs key — `` "`1` cannot be a pairs key: a key is a name, or quoted text when it is not a valid name" `` (§Pairs keys below)
- a quoted import path — `` "Import paths are written without quotes, from the project root: write `app/utils` and call `utils.name()`" ``; a dotted import — `` "Import paths use `/`: write `data/models`" ``; a single-function import — `` "Single-function imports were removed: import `utils` and call `utils.add()`" ``
- a needless import nickname — `` "A nickname is only for two imports with the same file name: write `app/utils` and call `utils.name()`, not `U.name()`" ``; two imports with the same file name and no nicknames — `` "Two imports end in the file name `strings`: give each a nickname, `... as stringsTwo`" ``

It also covers the function and class forms removed in convergence Phase 4C:
- the `handler` type — `` "The `handler` type was removed: functions are not values; call the function by name" `` (decision 2.6 of batch 2)
- `require c` / `ensure c` — `` "`require` was removed: write the condition in a `before:` block at the top of the function" `` (`an `after:` block` for `ensure`, decision 2.8 of batch 2)
- a constructor without a body — `` "A constructor without a body was removed: the automatic constructor takes the fields, or write a body" `` (decision 2.10 of batch 2)
- a `constant:` block inside a function or `start:` — `` "A `constant:` block inside a function was removed: declare the values at the top level in `constant:`, or as variables here" `` (decision 3.1)
- a `later` without a type — `` "A `later` declaration names its type: write `later T x = start f()`" `` (ASY-01); a `later` value that is not started — `` "A `later` value is a started call: write `later T x = start f()`" `` (ASY-07); `start` anywhere but a `later` value — `` "`start` only gives a `later` its value: write `later T x = start f()`, or call `f()` directly" `` (ASY-08)
- a `background` mark on a function — `` "A function cannot be marked `background`: write `background f()` where you call it" `` (decision 2.7 of batch 2)
- `intent "..."` — `` "`intent` was removed: state the function's purpose with `description \"...\"` as the first line of its body" `` (AI-07); `spec` outside a function header — `` "`spec` links a function to its document: write it in the function's header, the first lines of its body" `` (AI-02); an absolute `spec` path — `` "A `spec` path starts at the project root" `` (AI-01)
- a `source:` block without `spec` or `version`, or with an empty one — `` "A `source:` block names both `spec` and `version`, neither empty: add `version: \"...\"`" `` (AI-04); a `source:` key without its colon — `` "Write the key with a colon: `spec: \"...\"`" `` (AI-05)
- an endpoint test (`test "name"` + `GET "/path"` + `status = 200`) — `` "Endpoint tests were removed: they never ran. Test the handler's logic in a body test, or delete this test" `` (TST-07)

It also covers the forms removed in convergence slice L2:
- a function, method or capability signature without a return type — `` "Function `greet` has no return type: write `void greet(...)` when it returns nothing" `` (FUN-05, CLS-08)
- an `input` block or `input` line in a function body — `` "`input` blocks were removed: write every parameter, with its default, in the function's signature" `` (FUN-07)
- a body under a signature in a `can:` block — `` "A capability lists signatures only: `tag` has a body; write the body in each class that claims the capability (or in a parent class or a function)" `` (CLS-07)
- a `build:` block — `` "The `build:` block was removed: write `stripChecks: true` in the package manifest (`main.cln` starting with `package:`), or build with `cln compile --release`" `` (FS-11)
- a `screen Name:` block — `` "`screen` blocks were removed: move screen `Home` to a file of its own, with its `state:`, `watch` and `functions:` at the top level" `` (STA-02)
- a stand-alone `onError:` that does not follow a block expression — `` "A stand-alone `onError:` was removed: `onError` follows the one expression it handles, `total = loadTotal() onError:`" `` (ERR-11). After a block expression (`User u = User.findOrFail:` and its sub-blocks) an `onError:` on the line after the block, at the statement's indentation, handles that one expression.

**Pairs keys (decision 2.9).** A pairs key is written bare when it is a valid name: a letter, then letters, digits and `_`, and not a value word (`true false none not and or is isnt default onError if base`). Keywords such as `type`, `error` and `class` are valid bare keys. A key that is not a valid name is quoted (`"per-user"`, `"Content-Type"`, `"true"`). So a pairs literal always has text keys. Bracket assignment (`p["x"] = 1`) takes any text key.

It also covers a plugin block header attribute (`html var="card":`, plugin-contract.md §1.1 `[blocks.<name>].attributes`) that the block does not declare — `` "`{name}` is not a header attribute of the `{block}` block" ``, with the help listing the accepted attributes (or saying the block takes none) — and a header attribute given twice — `` "`{name}` is given twice in the header of the `{block}` block" ``.

It also covers `this`, which is a reserved word with no use: `this.x`, `this.m()` and a bare `this` are SYN002 — `` "`this` is not used in Clean: refer to the field or method by its name (`count`, `clear()`)" ``.

It also includes a type block (an apply block like `integer:` or `string:`
declaring variables) at the top level of a file. Apply blocks are statements; they
belong inside `start:`, `state:` or a function body.

**Message (top-level type block):** `"A type block like \`string:\` must be inside \`start:\`, \`state:\` or a function body"`

### SYN003 — Invalid Indentation
Indentation uses spaces instead of tabs, or the nesting level is inconsistent with the enclosing block.

**One tab per level (decision 1.11, LEX-09).** A block is exactly one tab deeper than the line that opens it. A deeper line is SYN003: `"This line is {n} tabs deep: a block is one tab deeper than the line that opens it ({m} tabs)"`. Lines inside an open `(`, `[` or `{` continue an expression and may be indented freely; a continuation line outside brackets is read as an over-indented line (SYN003) or a new statement (decision 2.10). The body text of a plugin block (for example an `html:` block) belongs to the plugin and is not checked.

### SYN004 — Unterminated Construct
A string literal, comment, or block was opened but not closed before end of file. A `(`, `[` or `{` still open at the end of an expression's line is SYN004 too, and so is a parenthesis whose expression runs onto the next line without closing it: `"this parenthesis is never closed"`, at the opening parenthesis (decision 1.10, EXP-03).

**Example (fails — SYN004):**
```clean
start:
	integer a = (1 + 2
	print(a)
```

### SYN005 — Malformed Construct
A syntax structure is partially correct but missing required elements.

### SYN006 — Indentation Error
Tab/space mixing detected, or indentation does not match the expected level for the current block.

### SYN007 — Section Out of Order
The top-level sections with a fixed place must appear in this order (decisions 1.11,
2.1, 2.2):

```
libraries:  →  import:  →  source:  →  start:  →  state: and constant:  →  can  →  class  →  functions:  →  watch  →  tests:
```

Each section is optional, but when present they must follow this order. `can` comes
strictly before `class`. Blocks with no fixed place (plugin blocks such as `endpoints:`,
`data` and `component:`, `external:`, `validator Name:`) may appear at any position and
are not subject to this rule. The `build:` block (FS-11) and `screen Name:` blocks
(STA-02) were removed: each is SYN002.

**Message:** `` "`{section}` must come before `{other}`" `` (decision 1.10, FS-10), with the help
`"Expected section order: libraries:, import:, source:, start:, state: and constant:, can, class, functions:, watch, tests:"`

**Example (fails — SYN007):**
```clean
functions:
    integer add(integer a, integer b)
        return a + b

start:                              // error: `start:` must come before `functions:`
    print(add(2, 3))
```

**Exception:** Parsers invoked with lenient section ordering (used for plugin-
generated code) skip this rule.  User-written `.cln` source always has the rule
applied.

### SYN008 — Invalid Print Block

A `print:` block contains no expressions, or contains non-expression statements.

**Condition:** A `print:` block is parsed but the indented body contains no
expressions (nothing is indented under it, or only a comment), or one of the
items in the body is a statement (`x = 2`, `return x`) instead of an
expression. The rule holds wherever the block stands, also when another
statement follows it.

**Example (fails — SYN008):**
```clean
print:
    // no expressions here
```

**Message:** `"print: block must contain at least one expression"`; for a
statement item, `"print: block items must be expressions, not statements"`

---

### SYN009 — Reserved Name Used
A reserved keyword, a reserved keyword not yet used, or a reserved name (a core type name or a built-in module name) is the name of a variable, parameter, constant, function or class (decisions 2.7, 2.12; lists in grammar.ebnf §1.2). A class field or method may be named with a keyword, but not with a value or operator word: `true false none not and or is isnt default onError if base` (decision 2.12, batch 2).

**Messages:** `` "`after` is reserved and cannot be used as a name" ``, `` "`base` is reserved and cannot be used as a member name" ``

**Example (fails — SYN009):**
```text
start:
	integer after = 1
	string list = "a"
```

### SYN011 — Invalid Placeholder
A placeholder in text holds a name or a field path only (decision 2.5): `"{count}"`, `"{user.name}"`. A call, an operator or an index (`"{xs.length()}"`, `"{a + 1}"`) is SYN011 — put the value in a variable first. Every `{` in text opens a placeholder (decision 1.8): a `{` that does not (`"{a,b}"`, `"{ }"`) is SYN011 too; write `\{` and `\}` for braces that are text. A `{` that starts with an escaped quote (`"{\"a\": 1}"`) stays text.

**Messages:** `"A placeholder holds a name or a field path: put the value in a variable first"`, `` "A `{` in text opens a placeholder: write `\{` (and `\}`) for a brace" ``

### SYN012 — Second Start Block
A program has one `start:` block (decision 1.10, FS-07).

**Message:** `"A program has one 'start:' block; the first is declared at line {line}"`

### SYN100 — Missing Spec Path

The `spec` AI-metadata statement was parsed but the required string-literal path
is missing or is not a string literal.

The `spec` statement links a function (or other declaration) to its
specification document. The argument must be a string literal naming the
relative or absolute path of the spec; identifiers, numbers, and unquoted
paths are not accepted.

**Condition:** The `spec` keyword token is consumed, and the next non-whitespace
token is not a string literal.

**Example (fails — SYN100):**
```clean
functions:
    void greet()
        spec       // ← missing string literal path
        print("hi")
```

**Example (passes):**
```clean
functions:
    void greet()
        spec "documentation/greet.md"
        print("hi")
```

**Message:** `"Expected string literal after 'spec'"`

---

### SYN102 — Absolute Spec Path

A `spec` path is absolute. A spec path is relative to the project root, so the project builds the same on every machine (decision 1.10, AI-01).

**Message:** ``"spec path `{path}` is absolute: write this path from the project root"``

**Example (fails — SYN102):**
```clean
// cln migrate: keep (this example shows the rejected form)
functions:
	integer pay()
		spec "/Users/ana/project/specs/payment.md"
		return 1
```

**Fix:** `spec "specs/payment.md"`.

---

### SYN101 — Missing Intent Description (retired)

Retired with the `intent` line (AI-07): `intent "..."` is SYN002 ("`intent` was removed: state the function's purpose with `description \"...\"` as the first line of its body").

---

## Semantic Rules (SEM)

### SEM001 — Type Mismatch
The type of an expression does not match what the context requires.

**Applies to:**
- Variable assignment: RHS type must be assignable to LHS declared type
- Variable declaration: the initializer's type must be assignable to the declared type — `"Type annotation '{declared}' contradicts the inferred type '{actual}' for variable '{name}'"`. Types are named as the source writes them (a class by its name)
- Function return: return value type must match declared return type
- Function argument: argument type must match parameter type
- State variable initializer: initializer type must match declared state type
- Computed state body: computed body must return the declared type
- Class field initializer: initializer type must match the field type
- `none` (alias `null`) stored into a plain type: only a `T?` or an `any` holds none (type-system.md §8) — at all the sites above and as an element of a list or pairs literal stored into a typed list or pairs
- An implicit narrowing (decision TYP-05): a value stored into a smaller size or the other signedness without `.toInteger()` / `.toNumber()` — `"Narrowing assignment: `{from}` is not narrowed to `{to}` on its own: write `{name}.toInteger()`"`. A constant that fits, a value whose declared type fits and arithmetic on such values are not narrowings
- A `T?` stored into a plain `T` (a declaration, an assignment, a field initializer, a list item) — `"type mismatch in assignment: `{name}` is declared with type `{T}`, this expression has type `{T}?`"` — or its field read or method called without `!` / `default` (decision 1.10, gap TYP-11). The same value passed as an argument is SEM016, returned is SEM015, used with an operator is SEM004, indexed is IDX005
- The result of a call to a `void` function used as a value ("returns nothing (void)")
- `return <value>` in a `void` function or in a `void` method ("A void function cannot return a value (got <type>)"). A bare `return` is fine. In `start:` a returned value is FUNC007.
- The two sides of `==`, `!=` or `is` have unrelated types — the same check as for `<`, `>`, `<=`, `>=`. Compatible pairs are: the same type; types with an implicit conversion between them (`integer` and `number`, a child class and its parent, a class and a capability it claims); `T?` and `T`; and `T?` and `none`. `true == 1`, `"5" == 5` and `[1] == 1` are SEM001 ("Cannot unify types: boolean and integer"). An `any` operand is SEM023, not SEM001
- The condition of `if`, `else if` or `while` is not `boolean` — `"A condition must be true or false; this `if` condition is {type}"` (`while` for a `while` condition) (decision 02 Group 1, CF-08). An `any` condition is SEM023
- A range bound or step is not an integer — `"The start of a range must be an integer, not number"` (CF-07)
- A `string` where `bytes` is expected, or `bytes` where `string` is expected — `"A value of type string cannot be used as bytes"`, with the help `text.toBytes()` (or `data.toText()` the other way) (decision TYP-02, type-system.md §9b)
- `error` used as a value inside an `onError` handler (decisions ERR-04, ERR-05): `error` is the failure, a value with the fields `message` (`string`) and `code` (`string?`) — ``"`error` is the failure, a value with the fields `message` and `code`: read its text with `error.message`"``. Any other field (`error.text`) is SEM004. `cln migrate` rule `error-fields` rewrites it to `error.message`
- The result of `file.write`, `file.append` or `file.delete` kept in a variable (decision STD-24): they give no value and raise on failure — ``"`file.write` gives no value: a failure raises, so there is no boolean to keep"``. `cln migrate` rule `file-result` lists it as a to-do
- A list stored in a variable or field declared with another list behavior (`.line`, `.pile`, `.unique`, or none) — `"A `list<T>.line` cannot be stored in a `list<T>.pile`: the behavior is part of the type"` (TYP-22, type-system.md §List Behavior Modes)

**Example (passes):**
```clean
integer x = 42
string name = "Alice"
string? nickname = none
```

**Example (fails — SEM001):**
```clean
integer x = "hello"     // string is not assignable to integer
string title = none     // none cannot be used as string: a plain string is never none
```

### SEM002 — Undefined Symbol
A variable, function, class, or module is referenced but has not been declared.

**Applies to:**
- Variable use before declaration — `"Undefined variable '{name}'"` (also inside string interpolation)
- Function call to undefined function — `"Function '{name}' not found"`, with a "did you mean" help when a similar name exists
- Class instantiation of undefined class — `"Undefined class '{name}'"`
- Import of undefined module or symbol
- Method call on undefined method
- `base.method()` naming a method no ancestor class defines — `"No parent class of '{class}' defines a method '{method}'"`

**Example (fails — SEM002):**
```clean
start:
    print(x)    // x not declared
```

### SEM003 — Symbol Redefinition
A symbol (variable, function, class) is declared more than once in the same scope.

**Applies to:**
- Function defined twice at top level, including in two files of one namespace (files joined by file path imports). Two modules imported by name (`import: greetings` / `import: farewells`) may each declare the same public function or state name; they are reached as `greetings.message()` and `farewells.message()` (18-modules-and-imports.md)
- Class defined twice — `"Class '{name}' is already defined"`
- State variable or computed state declared twice, or with the name of another top-level symbol — `"State variable '{name}' conflicts with existing symbol"`, `"Computed state '{name}' conflicts with existing symbol"`
- An `external:` function with the name of a declared (non-built-in) symbol — `"External function '{name}' conflicts with existing symbol"`
- A function named like the start function — `"Function '{name}' conflicts with start function"`
- A key written twice in one pairs literal — `"The key '{key}' is written twice in this pairs literal"` (EXP-13)
- A top-level user function with the name of a function a plugin block emits (for example a frame.ui `events:` handler export). The error names the plugin and the block: `"Function '{name}' is already defined at {location}; plugin '{plugin}' also emits a function '{name}' for the '{block}:' block"`, with the help `Rename your function '{name}': the plugin's function keeps its name because the plugin's generated code calls it`.

A variable declared twice in the same scope is SCOPE002, and an item given twice in one import list is IMPORT004.

**Example (fails — SEM003):**
```clean
functions:
    integer add(integer a, integer b)
        return a + b
    integer add(integer x, integer y)    // redefinition
        return x + y
```

### SEM004 — Invalid Operation for Type
An operator or operation is applied to a type that does not support it.

Also SEM004: a list type with both the `.line` and `.pile` behavior suffixes, in any order and with or without `.unique` ("A list cannot be both .line and .pile"). A list gives up either its oldest or its newest element, not both (type-system.md §List Behavior Modes).

Also SEM004 (convergence Phase 4A): `x == none` / `x != none` — "Test absence with `is none`, not `== none`" (decision 1.3); and `+` with text on one side and a value that is not text on the other — "`+` joins text with text only, not with a integer: put the value in a placeholder, `"Age: {age}"`" (decision 2.4).

Also SEM004: a type test (`value is T`, `value isnt T`) on a value that is not `any` — "Only an `any` value or an optional value can be type-tested" — or on an optional value against a type other than `none` — "An optional value can only be tested with `is none` or `isnt none`" (decision 1.3).

Also SEM004: an operator other than `==`, `!=`, `is` and `default` with a `T?` operand — `"operator `{op}` does not apply to `{T}?`: `{T}?` does not support this operation"` (decision 1.10, gap TYP-11). Test the value with `isnt none`, write `value!`, or give a fallback with `default`.

Also SEM004: `iterate` over a source that is not a list or a string — `"Cannot iterate over a value of type {type}"` (CF-09); an `any` source is SEM023.

Also SEM004 (decision TYP-02, type-system.md §9b): an operator other than `==` / `!=` with a `bytes` side — `"This operator is not defined for bytes"`; `bytes` compared with `string` — `"A bytes value is compared only with bytes, not with string"`; `print(data)`, `"{data}"` or `data.toString()` on a `bytes` value — `"A bytes value has no text form"`; an element assignment `data[0] = 1` — `"`bytes` cannot be changed: it has no element assignment"`.

Also SEM004: a range whose `step` is the literal `0` (or `-0`) — `"A range step cannot be 0: the loop would never reach its end"` (CF-05). A step that is 0 at run time stops the program with `"range step is 0"`.

Also SEM004 (decision FUN-03, type-system.md §10): inside a generic function, an operator, a method call or a field on a value of a type parameter — `"an operator is not available on a value of type parameter `T`: not every type has it"`, `"the method `m()` is not available on ..."`, `"the field `f` is not available on ..."` — or the value used where another type is expected — `"a value of type parameter `T` is used where `integer` is expected: `T` can be any type"`.

**Example (fails — SEM004):**
```clean
string result = "hello" - "world"    // subtraction not valid for strings
list<integer>.line.pile jobs = []    // .line and .pile cannot be combined
iterate i in 1 to 10 step 0          // a step of 0 never reaches the end
    print(i)
```

### SEM005 — Access Violation

A private member is accessed from outside its allowed scope.

**Visibility model:** Members are **private by default**. The **only** visibility construct is a `public:` sub-section. There is no `private:` keyword. Any declaration NOT inside a `public:` block is private.

**Applies to:**
- A module function NOT inside a `public:` sub-section of `functions:` is called from an importing module
- A class field NOT inside the class's `public:` field sub-section is read or written outside the class
- A class method NOT inside a `public:` sub-section of the class's `functions:` block is called outside the class
- A state variable NOT inside a `public:` sub-section of `state:` is read or written from an importing module
- A screen-local state variable is referenced outside its screen block
- A subclass reads, writes or calls a private member of its parent class. Private members are not inherited; only `public:` members are visible to subclasses
- `ClassName.method()` names a method that is not under `functions: public:`, from outside the class

**Not a violation:** code generated by a plugin (for example a framework block expanded into functions) may call the private functions of the module it is generated into.

**Example (fails — SEM005, module function):**
```clean
// file: mymodule.cln
functions:
    public:
        integer publicFunc()
            return helper()

    // Private helper — no `public:` prefix, so private by default
    integer helper()
        return 42

// file: main.cln
import:
    mymodule

start:
    integer x = mymodule.helper()    // error: helper is private to mymodule
```

**Example (fails — SEM005, class field):**
```clean
class BankAccount
    // Private field — no `public:` prefix
    number balance = 0

    public:
        string owner

start:
    BankAccount acc = BankAccount("Alice", 100.0)
    number b = acc.balance    // error: balance is private to BankAccount
```

**Example (fails — SEM005, class method):**
```clean
class BankAccount
    functions:
        // Private helper — no `public:` prefix
        boolean isValid(number amount)
            return amount > 0

        public:
            void deposit(number amount)
                if isValid(amount)
                    balance = balance + amount

start:
    BankAccount acc = BankAccount("Alice", 100.0)
    boolean ok = acc.isValid(50.0)    // error: isValid is private to BankAccount
```

**Example (fails — SEM005, parent's private member in a subclass):**
```clean
class Base
    integer secret = 1

class Kid is Base
    functions:
        public:
            void reset()
                secret = 0    // error: secret is private to Base, not inherited by Kid
```

**Message:** `"'{name}' is private and cannot be accessed from outside '{scope}'"`

`base.method()` on a parent method that is private is also SEM005.

For a subclass, the help line reads: `` Private members are not inherited: `{subclass}` cannot use `{parent}`'s private field|method `{name}` ``

### SEM006 — Inheritance Error
A class inheritance declaration is invalid.

A missing parent class, or a parent that is not a class (such as `integer`), is CLASS001, not SEM006.

**Applies to:**
- A method that overrides a parent's public method has different parameter types or a different return type — `"Method '{method}' of class '{class}' overrides '{parent}.{method}' with a different signature"`
- A method that overrides a parent's public method is not under `public:` — `"Method '{method}' of class '{class}' overrides the public method '{parent}.{method}' but is private"`. (A subclass method named like a parent's *private* method is a new method, not an override.)
- A `toString()` override that is not under `public:` — `"Method 'toString' of class '{class}' overrides the built-in public `toString()` but is private: add it under `public:` in the `functions:` block"` (decision 1.9, STM-09).

**Example (fails — SEM006):**
```clean
class Animal
	functions:
		public:
			string speak()
				return "..."

class Dog is Animal
	functions:
		public:
			integer speak()      // overrides Animal.speak with a different return type
				return 1
```

### SEM007 — Unresolved Name
A name that is out of reach in the place where it is written, or a check failed that has no more specific code.

The registry first described SEM007 as a generic-type error (bad type arguments, tuple sizes, union types). The language has no tuples, union types or generic classes; the one generic-type error is a type parameter of a generic function that appears only in its return type (below). This section describes what the compiler emits SEM007 for today. An undeclared variable, function or class is SEM002, an unknown type name is SEM009, a variable redeclared in the same scope is SCOPE002, and a duplicate state, computed state, class or external name is SEM003 (a second `start:` is SYN012).

**Applies to:**
- The short name of a function or state variable of an imported file (`import: app/utils`): it must be written `utils.add()` (see §Import Rules). Messages: `"Function '{name}' is not in scope"`, `"Variable '{name}' is not in scope"`
- A function or state variable a module does not define — `"Function '{fn}' not found in module '{module}'"`, `"'{name}' not found in module '{module}'"`
- `ns.name` where `ns` is not imported as a module — `"'{ns}' is not imported as a module, so '{ns}.{name}' is not in scope"`
- No leaking (MOD-09): a file sees only what it imports. `utils.add()` in a file that does not import `utils` itself, when only a file it imports does, is `"'utils' is not imported in this file, so 'utils.add' is not in scope"`, with the help to add the path to the file's `import:` section
- `req`, `res` or `session` used as a bare variable outside a frame.server endpoint handler — `"Undefined variable '{name}' — '{name}' is provided by the frame.server plugin and is only available inside endpoint handler bodies …"`. (A call such as `req.param(...)` outside a handler is CONC002.)
- Any other validation error raised without its own code (for example `import:` inside a function, `base()` outside a class constructor). A `break` or `continue` outside a loop is SEM027.
- A type parameter of a generic function that appears in its return type and in none of its parameters (decision FUN-03): it has nothing to take its type from — ``"type parameter `T` has no parameter to take its type from"``

**Example (fails — SEM007):**
```clean
import:
	app/utils

start:
	print(add(1, 2))    // Function 'add' is not in scope: write utils.add(1, 2)
```

### SEM008 — Inheritance Cycle
A class inherits from itself directly or indirectly, creating a cycle.

**Example (fails — SEM008):**
```clean
class A is B
class B is A    // circular
```

### SEM009 — Invalid Type Specification
A type name does not refer to a valid type — `"Undefined type '{name}'"`.

A function's or method's return type is checked too (`Foo make()` with no class `Foo`, compiler-old #157). An undefined parameter type is reported at its function when the parameter has no position of its own (compiler-old #158).

**Example (fails — SEM009):**
```clean
FooBar x = 42    // FooBar is not a defined type
```

---

### SEM010 — Unknown Pattern Name
The string literal passed to `.matches()` does not refer to a pattern name. (A validator `match:` rule naming no pattern is VAL003.)

**Condition:** The argument to `.matches()` must be a string literal (not a variable), and its value must be a known pattern name. It is validated at compile time; no runtime lookup is performed.

**Pattern names:** one list for every place a pattern is named (decisions STD-14 / STD-15): `"email"`, `"url"`, `"uuid"`, `"slug"`, `"phone"`, `"date"`, `"time"`, `"integer"`, `"number"`, `"alpha"`, `"alphanumeric"`, `"numeric"`, `"ipv4"`, `"hexColor"` (`stdlib-reference.md` §4).

**Messages:** `"Unknown pattern name '{name}'. Valid patterns: …"`

There are no other pattern names and no pattern packs.

**Example (fails — SEM010):**
```clean
boolean ok = someString.matches("postcode")   // "postcode" is not a built-in pattern
boolean ok = someString.matches("notapattern") // no such built-in pattern
```

**Fix:** Use a built-in pattern name.

**Also fails — SEM010:** passing a variable instead of a string literal:
```clean
string pat = "email"
boolean ok = someString.matches(pat)   // variable not allowed — must be a literal
```

---

### SEM011 — Missing Capability Method

A class declares `can C` but does not implement one of C's required (non-default) methods.

**Example (fails — SEM011):**
```clean
can Draw:
    draw()

class Circle can Draw     // ERROR: missing method draw()
    public:
        number radius
```

**Fix:** Add the missing method to the class's `functions: public:` block, or remove the capability from the `can` clause.

A method that fulfils a capability must be declared under `functions: public:`. A private implementation is also SEM011, even when every call goes through the capability type.

**Example (fails — SEM011, private capability method):**
```clean
can Shape:
    integer area()

class Square can Shape
    functions:
        integer area()        // ERROR: fulfils Shape but is private
            return 4
```

**Message:** `"Method '{method}' on class '{class}' fulfils capability '{capability}' but is private"` — help: `` capability methods belong under `functions: public:` ``

---

### SEM012 — Undefined Capability

A `can` clause on a class, or a type reference in a parameter/return position, names a capability that has not been declared.

**Example (fails — SEM012):**
```clean
class Circle can Fly    // ERROR: capability Fly not defined
```

**Fix:** Declare the capability with a `can Fly:` block, or correct the spelling.

---

### SEM013 — Capability Method Signature Mismatch

A class implements a capability method, but its parameter types or return type do not match the capability's signature.

**Example (fails — SEM013):**
```clean
can Save:
    save(string path)

class Circle can Save
    functions:
        public:
            save(integer path)    // ERROR: expected string path, got integer
                print(path)
```

**Fix:** Change the class's method signature to match the capability exactly.

---

### SEM014 — Capability Default Uses an Unknown Member (retired)

Retired with capability default bodies (CLS-07): a `can:` block lists signatures only, and a body under a signature is SYN002 ("A capability lists signatures only: `tag` has a body; ...").

---

### SEM015 — Return Type Mismatch

A `return` gives a value whose type does not match the function's declared return type, for a `T?` returned from a function that returns a plain `T` (decision 1.10, gap TYP-11; number and message taken from the new project). Other return mismatches are SEM001.

**Message:** `"return type mismatch in `{function}`: this expression has type `{T}?`, function declares return type `{T}`"`

**Example (fails — SEM015):**
```clean
functions:
	integer get()
		integer? m = find()
		return m              // m may be none
```

### SEM016 — Argument Type Mismatch

An argument's type does not match the parameter's declared type, for a `T?` passed where a plain `T` parameter is expected (decision 1.10, gap TYP-11; number and message taken from the new project). Other argument mismatches are SEM001.

Also SEM016 (decision FUN-03, type-system.md §10): the arguments of a call to a generic function give one type parameter two different types — ``"the arguments give type parameter `T` two types: `integer` and `string`"`` — or give it none (an empty list literal) — ``"the arguments do not tell the type of type parameter `T` of `first`"``.

**Message:** `"argument `{n}` of `{function}` has the wrong type: this argument has type `{T}?`, parameter `{name}` is declared with type `{T}`"`

**Example (fails — SEM016):**
```clean
start:
	integer? maybe = find()
	print(twice(maybe))      // argument 1 may be none
```

### SEM022 — Next Item of a List Without a Behavior

`remove()` and `peek()` without an index take "the next item", which only a `.line` list (its front) or a `.pile` list (its top) has (gap TYP-21). The behavior is part of the list's type (type-system.md §List Behavior Modes). The number is the new project's.

**Condition (SEM022):** `items.remove()` or `items.peek()` where `items` is a variable, parameter or field whose declared type is a plain list or a `.unique` list.

**Message:** ``"`remove()` without an index takes the next item of a `.line` or `.pile` list; on a plain list write `removeLast()`"`` (`peek()` → `last()`; on a `.unique` list `remove(0)` / `first()`).

**Example:** with `list<integer> items = [1, 2, 3]`, `items.remove()` is SEM022 (write `items.removeLast()`), while on `list<integer>.pile stack = [1, 2, 3]`, `stack.remove()` is fine and gives `3`.

`cln migrate` (rule `list-next`) rewrites the old form: plain `remove()` / `peek()` → `removeLast()` / `last()`, `.unique` → `remove(0)` / `first()`.

---

### SEM023 — `any` Used Without Conversion

An `any` value is used where a typed value is needed (gaps TYP-13, TYP-14, TYP-15; type-system.md §9). The number is the new project's.

**Allowed on an `any` value as it is:** storing it in an `any` variable, field or element (`list<any>`, `pairs<string, any>`); passing it to an `any` parameter; returning it from an `any` function; reading a field or element (`d.x`, `d["k"]`, `d[0]`, which is `any`, `none` when missing); a fallback with `default` (which is `any`); a type test `is T`, `is none`, `isnt none` (the tested variable is narrowed in the branch); `typeName()`; printing it with `print` or a `{placeholder}`; and the conversions `asBoolean()`, `asInteger()`, `asNumber()`, `asString()`, `asList()`, `asPairs()` and `ClassName.fromData(value)`.

**Condition (SEM023):** every other use — an operator (arithmetic, `<` `>` `<=` `>=`, `==`, `!=`, `and`, `or`, `not`, `+` with text); a condition of `if` / `while`; any other method call (`toString()`, `toInteger()`, `length()`, `get()`, `isEmpty()`, ...); a typed declaration, assignment, argument, return value or list item; an index; a range bound or step; the source of `iterate`.

**Messages:** ``"`{expr}` is `any`; convert it before using it as `{type}`"``, ``"`{expr}` is `any`; convert it before calling `{method}()` on it"``, ``"`{expr}` is `any`; it cannot be used with `==` or `!=`"`` (help: ``"Test an `any` for absence with `{expr} is none`"``).

**Example (fails — SEM023):**
```clean
any data = json.textToData("\{\"age\": 34}")
integer age = data.age                      // SEM023: convert it first
integer ok = data.age.asInteger() onError 0 // fine
```

---

### SEM024 — `onError` Block Falls Through

An `onError` handler guards a value that is used — assigned, declared or returned — and can reach its end. After a failure there is no value to use, so the handler ends every path with `return`, `break`, `continue` or `error(...)` (decisions ERR-06, ERR-07, ERR-09 of batch 2). The one-line form `x onError <statement>` follows the same rule: `integer a = f() onError return -1` is fine, `integer a = f() onError print(error.message)` is SEM024. A fallback value (`x onError 0`) gives the value instead.

**Message:** ``"this `onError` block can reach its end, but the value it guards is used"``

**Example (fails — SEM024):**
```clean
start:
	integer n = text.toInteger() onError:
		print(error.message)            // the block ends here, and n has no value
```

**Example (passes):**
```clean
functions:
	integer parse(string text)
		return text.toInteger() onError:
			print(error.message)
			return -1
```

### SEM025 — Class Name Too Short

A class is declared with a one-letter name. A one-letter type name is a type parameter, so a class name has at least two characters (CLS-04).

**Message:** ``"class name `{name}` is one letter; a one-letter type name is a type parameter: class names have at least two characters"``

**Example (fails — SEM025):**
```clean
class P
	integer x = 1
```

### SEM026 — Literal Needs a Declared Type

A list or pairs literal stands where no type is expected — the receiver of a method, an index base, the source of `iterate` — and its type cannot be read from it: it is empty (`[]`, `{}`), or a list's items have more than one type (decision 1.12, LEX-17, EXP-12). A literal stored into a typed place takes that type (`list<string> names = []`); one stored into `any`, or passed to an `any` parameter such as `print`'s, is a `list<any>` / `pairs<string, any>`.

**Messages:** ``"this literal needs a declared type"``, ``"this literal needs a declared type: List elements must share one type: found {a} and {b}"``

**Example (fails — SEM026):**
```clean
start:
	print([].length())            // a list of what?
	print([1, "a"].length())      // two item types and no declared type
```

### SEM027 — Break Outside a Loop

A `break` or `continue` stands outside the body of an `iterate` or `while` loop. An `onError:` block counts as inside the loop that contains it (decision 1.10, CF-01).

**Message:** ``"`{keyword}` is outside a loop"``

**Example (fails — SEM027):**
```clean
start:
	break
```

### SEM028 — Code After a Returning Block

(Was SEM015 before compiler 0.33.214; the new project uses SEM015 for a return type mismatch, decision 1.10.)

A plugin block nested in a function body may end the function: an `html:` block without `var=` returns the HTML it builds. A statement after such a block in the same body would never run, so it is an error instead of being skipped.

**Example (fails — SEM028):**
```clean
functions:
	string page()
		html:
			<p>Hello</p>
		print("after")        // ERROR: never runs
```

**Message:** `"This code never runs: the '{block}:' block before it returns from the function"`

**Fix:** move the code before the block, or write `html var="page":` and return `page` at the end.

### SEM029 — Constant Not Fixed at Build Time

(Was SEM016 before compiler 0.33.214; the new project uses SEM016 for an argument type mismatch, decision 1.10.)

A constant of the file's top-level `constant:` section (decision 3.1, APB-07) has a value that is not known at build time, or a type a constant cannot hold.

**Condition:** a constant's value uses only literals, the operators `+ - * / % ^`, comparisons, `and`, `or`, `not`, and the constants written above it in the section; its type is `integer`, `number`, `string` or `boolean`. Integer arithmetic that overflows or divides by zero is SEM029 too.

**Example (fails — SEM029):**
```clean
constant:
	integer LIMIT = math.random()     // computed when the program runs
	integer LATER = SOON + 1          // SOON is not declared above
```

**Message:** `"Constant '{name}' must be fixed at build time: {reason}"`

A constant's name is used by no parameter, variable, loop variable, field or state variable of the same file (SEM003, `"Variable 'LIMIT' has the name of a constant of this file"`), and a constant is never assigned (SCOPE007).

## Scope Rules

### Name Lookup Inside a Class

Inside a class method or constructor, a bare name is resolved in this order:

1. local variables and parameters;
2. the class's own members — fields, and methods including inherited public methods and capability methods;
3. top-level functions and state.

Clean has no `this`: an object's own members are always named by their bare name (`count`, `clear()`). Ambiguity between a parameter and a field cannot arise because a parameter may not reuse a field's name (CLASS007).

### SCOPE001 — Variable Must Be Declared Before Use
Variables must be declared with an explicit type before being referenced in expressions or statements.

### SCOPE002 — Variable Cannot Be Redeclared in Same Scope
A variable name that already exists in the current scope cannot be redeclared — `"Variable '{name}' is already declared in this scope"`.

### SCOPE003 — Maximum Scope Depth Exceeded
The scope nesting depth has exceeded the implementation limit. This indicates deeply nested code that should be refactored.

### SCOPE004 — Watch Target Must Reference State Variable
Watch block target identifiers must reference variables declared in a `state:` block (or computed state values). Another file's public state is named as everywhere else: `watch cart.count:` after `import: app/cart`; the bare `watch count:` is then SEM007.

### SCOPE005 — Screen State Access (retired)

Retired with `screen Name:` blocks (STA-02): a file has one `state:`, and a screen is a file of its own. A `screen` block is SYN002.

---

### SCOPE006 — Variable Read Before It Is Set
A variable declared without a value (`string label`) holds nothing until it is set. A read that some path from the declaration reaches without setting it is an error — ``"`{name}` may be read here before it is set"`` (decision 1.5, gaps STM-01, TYP-24). There is no zero value for such a variable; an optional variable follows the same rule.

- An `if` sets the variable when both branches set it; an `if` without `else` does not. A branch that ends in `return`, `break`, `continue` or `error(...)` never reaches the code after the `if`, so only the other branches count.
- A loop body may run zero times: what it sets counts inside the body only. A `while true` loop counts what was set at each of its `break`s.

**Example (fails — SCOPE006):**
```clean
string label
if score > 50
    label = "pass"
print(label)        // no value when score <= 50
```

### SCOPE007 — Read-Only Assignment
A read-only name is assigned (decision 1.10):

- a name declared in a `constant:` block — the file's top-level `constant:` section, or (old form) a `constant:` block inside a body — `"Cannot assign to constant '{name}'"`;
- the loop name of `iterate`, inside the loop body — `"Cannot assign to the loop name '{name}': the loop header sets it"` (gap CF-06).

Before compiler 0.33.204 constant assignment was SCOPE006.

## Function Rules

### FUNC001 — Function Must Be Defined Before Use
Functions must be defined (in a `functions:` block or as a class method) before being called.

A call `ns.f(...)` on a namespace (`time.`, `auth.`, `ui.`, `api.`, `ease.`, ...) whose function no built-in and no loaded plugin declares is FUNC001 at type checking, with the call's location — `"Function 'time.bogusThing' not found"`; when no loaded plugin provides the namespace at all, the help names the missing `libraries:` entry (issue #121; it used to pass the check and fail in code generation).

It also covers the names the language dropped so every operation has one name (convergence Phase 4A), each with a message that names the one form: the `string.` copies of the text methods (`` "`string.length(text, ...)` was removed: call the method, `text.length(...)`" ``), `string.concat` / `list.concat` (`a + b`), `string.join` / `list.join` (`words.join(sep)`), `math.pow` (`a ^ b`), `math.log` (`math.ln`), `json.encode` / `json.decode` (`json.dataToText` / `json.textToData`), and the methods `.size()` / `.len()` (`length()`), `.push()` (`add()`), `.pop()` (`removeLast()`), `.replaceAll()` (`replace()`), `.concat()` (`+`), `.get(i)` / `.set(i, x)` on lists and pairs (`items[i]`, `items[i] = x`), `.isNotEmpty()` (`not x.isEmpty()`), `.repeat(n)`, a start position on `indexOf` / `lastIndexOf`, and `.cols()` (`columns()`) (decisions MTH-01..06, TYP-07, STD-04, STD-09, STD-20, STD-39, 3.6). `math.pi()` / `math.e()` / `math.tau()` are SYN002: the constants are values (STD-01).

On a `bytes` value, a method other than `length()`, `slice()`, `toList()` and `toText()` is FUNC001 — `"`bytes` has no method 'x'"` (decision TYP-02). `req.body_bytes()` was removed: FUNC001 naming `req.body`, which is `bytes`.

### FUNC002 — Argument Count Must Match Parameter Count
The number of arguments in a function call must match the number of parameters in the function signature.

`Class()` with no arguments follows the automatic constructor's rules too (decision 2.10 of batch 2): when a field has no starting value it is FUNC002 — `"'{class}' needs a value for '{field}', ...: its fields have no starting value"`.

A class without a constructor — no written one and no automatic one (it has no fields, or its parent is declared in another file) — and a type a plugin declares (plugin-contract.md §4.1) take no arguments: `Class(args)` is FUNC002 — `"'{class}' takes no constructor arguments, got {n}: it declares no constructor and gets no automatic one"`, and for a plugin type `"...: it is a type of the {library} library, and a value of it comes from {functions}"` (compiler-old #153; the arguments used to be dropped).

**Example (fails — FUNC002):**
```clean
functions:
    integer add(integer a, integer b)
        return a + b

start:
    integer result = add(1, 2, 3)    // expects 2 args, got 3
```

### FUNC003 — Cannot Call Non-Function Type
Only function-typed symbols can be invoked with parentheses.

### FUNC004 — Missing Return in Non-Void Function
A function or method with a non-void return type must return a value on every execution path. This is an error (developer decision 2026-11-08).

A body whose last line is a value is the removed automatic return (decision 2.5 of batch 2, FUN-11): FUNC004 "A function returns its result with `return`: the last line is not returned by itself". The same holds for a method and a computed state body.

A path ends properly when it reaches a `return` with a value, an `error(...)` call, or a loop it never leaves (`while true` with no `break` for that loop). Also accepted:
- an `if` whose `then` and `else` branches both end properly, and `if true` whose body does;
- an `onError` region whose protected statements and handler both end properly.

**Location.** On a function a plugin emitted for a block (an MCP tool, a job handler), the diagnostic points into the user's block: at the last statement of the function body that comes from the user's code, or at the block header when no statement does (compiler-old #142). It never reports `:0:0`.

**Example (fails — FUNC004):**
```clean
functions:
    integer sign(integer n)
        if n > 0
            return 1
        else if n < 0
            return -1
        // n == 0 falls through without a value
```

### FUNC005 — Empty Return in Non-Void Function
A return statement in a function with a non-void return type must provide a value; a bare `return` there is an error, never a silent zero value (FUN-13).

**Message:** ``"this function returns a value; this `return` gives no value"``

### FUNC006 — Start Block Cannot Have Parameters
The `start:` entry point block does not accept parameters (decision 1.10, FUN-01).

**Message:** ``"`start:` takes no parameters"``

### FUNC007 — Start Block Returns No Value
`start:` returns no value: a `return` with a value inside it is FUNC007. A bare `return` is allowed and ends the start (decision 1.10, FUN-01). In another void function a returned value is SEM001.

**Message:** ``"`start:` returns no value"``

**Example (fails — FUNC007):**
```clean
start:
	return 0
```

### FUNC008 — Named Argument Label Must Match Parameter
The identifier in a named argument must exactly match a parameter name of the called function or constructor.

**Example (fails — FUNC008):**
```clean
functions:
    integer add(integer a, integer b)
        return a + b

start:
    integer result = add(x: 1, b: 2)    // "x" does not match any parameter name
```

### FUNC009 — No Duplicate Named Arguments
Each parameter name may appear at most once in a call's argument list.

**Example (fails — FUNC009):**
```clean
integer result = add(a: 1, a: 2)    // "a" appears twice
```

### FUNC010 — Positional Arguments Must Precede Named Arguments
In a mixed call, all positional arguments must come before any named arguments.

**Example (fails — FUNC010):**
```clean
integer result = add(a: 1, 2)    // named before positional
```

**Valid mixed call:**
```clean
integer result = add(1, b: 2)    // positional first, then named
```

### FUNC011 — All Parameters Must Be Covered
Every parameter must be satisfied by exactly one positional or named argument. A parameter cannot be provided both positionally and by name. A parameter with a default value is satisfied by its default when a named-argument call leaves it out — at the end of the list or in the middle. This holds for functions, constructors and methods (a method call is matched against the receiver's own class).

**Example (fails — FUNC011):**
```clean
integer result = add(1, a: 1, b: 2)    // "a" covered twice (positionally and by name)
```

**Valid — defaulted parameters left out:**
```clean
functions:
    integer mid(integer a, integer b = 2, integer c = 0)
        return a * 100 + b * 10 + c

start:
    print(mid(a: 1, c: 3))    // b takes its default: 123
    print(mid(1, c: 5))       // 125
```

### FUNC012 — Method-Style Call on a Standalone Function
A function declared in a `functions:` block is called with method syntax, `value.fn(args)`. Standalone functions are called as `fn(value, args)`; method syntax is only for built-in type methods and class methods.

**Message:** `` "`{name}` is a standalone function — call it as `{name}(value, args)` not `value.{name}(args)`" ``

**Example (fails — FUNC012):**
```clean
start:
	Box b = Box()
	print(b.twice())     // twice is a top-level function, not a Box method

class Box
	integer n = 1

functions:
	integer twice(Box b)
		return 2
```

A receiver of a built-in type is the same mistake: `4.twice()` with a top-level `twice` is FUNC012 too (FUN-10).

### FUNC013 — Default Before Required Parameter
A parameter with a default value comes before a parameter without one. Parameters with defaults come last, so a positional call can leave them out (FUN-09). The check applies to functions, methods and constructors.

**Message:** ``"parameter `{name}` has a default, but `{next}` after it does not: parameters with defaults come last"``

**Example (fails — FUNC013):**
```clean
functions:
	string price(string currency = "USD", integer amount)
		return currency
```

---

## Class Rules

### CLASS001 — Parent Class Must Exist
When a class uses `is ParentName` for inheritance, the parent must be a class defined in the program. A parent that is not a class, such as a primitive type, is reported the same way.

**Message:** `"Parent class '{name}' is not defined"`

**Example (fails — CLASS001):**
```clean
class Child is NonExistentParent    // parent not defined
	integer x = 0

class Count is integer              // integer is not a class
	integer x = 0
```

### CLASS002 — Duplicate Field in Class
Field names within a class must be unique.

### CLASS003 — Duplicate Method in Class
Method names within a class must be unique. A class has one constructor: a second `constructor` is CLASS003 (`"A class has only one constructor: this is a second one"`); optional arguments come from default parameter values. A field and a method may not share a name either, inherited fields included: a plain name inside the class means one thing (CLS-15, `"'{name}' in class '{class}' names both a field and a method: give one of them another name"`).

### CLASS004 — Constructor Must Exist for Instantiation
A class that is instantiated must have a constructor: its own, or the automatic one (decision 2.10). The warning `"Class '{name}' has fields without initializers but declares no constructor"` remains only for a class that gets no automatic constructor (its parent is declared in another file).

### CLASS005 — Function Header Out of Order
A function body opens with its header lines, each optional, in this order: `description`, `spec`, `before:`, `after:`; the code follows (FUN-06, AI-08). A `description` that is not the first line of the body is CLASS005 (``"`description` must come first in the function header, before `spec`, `before:`, `after:` and the code"``); a `spec` outside the header is SYN002 (AI-02). The contract header is `before:` then `after:`, both before the function's code (decision 2.8, CON-05, CON-06). A `before:` or `after:` block after code, `before:` after `after:`, a second block of a kind, or a block in `start:` or a test is CLASS005 (`"`before:` is out of place: a function's `before:` and `after:` blocks come first in its body, `before:` then `after:`, before any code"`). Old form: an `ensure` after other statements is CLASS005 too (`"`ensure` must appear before other statements in the function body"`).

**Example (fails — CLASS005):**
```clean
functions:
    integer divide(integer a, integer b)
        before:
            b != 0
        integer quotient = a / b
        after:
            result == quotient   // must come before the function's code
        return quotient
```

### CLASS006 — `always:` Expressions Must Be Boolean
Every expression inside a class's `always:` block must evaluate to `boolean`. The block comes first in the class body, before the fields, the constructor and the methods; one after them is SYN002 (``"`always:` comes first in a class body: move it before the fields, the constructor and the methods"``, CON-09). A non-boolean `before:` / `after:` line is SEM001 (`"require condition must be boolean"` / `"ensure condition must be boolean"`) until the error codes are renumbered.

### CLASS007 — `result` Is Taken in a Function With `after:`
In a function with an `after:` block, `result` is the return value; no parameter or local variable of the function is named `result` (decision 2.8, CON-07; the code was CLASS011 before compiler 0.33.231, decision 1.10).

**Message:** `"`result` is the return value in a function with `after:`; choose another name"`

### CLASS008 — Parameter Must Not Share a Field's Name
A parameter of a method, or of a constructor with a body, must not have the same name as a field of its class, including fields inherited from a parent class (the code was CLASS007 before compiler 0.33.231; decision 1.10, CLS-05). Inside the class a field is used by its plain name, so such a parameter would hide the field.

A constructor **without a body** is the exception: its parameters name the fields they set. `constructor(integer x, integer y)` stores its two arguments in the fields `x` and `y`.

**Example (fails — CLASS008):**
```clean
class Account
    integer balance

    constructor(integer balance)
        print("opening")            // a body: `balance` would hide the field

    functions:
        void deposit(integer balance)   // a method parameter named like the field
            print(balance)
```

**Fix:** give the parameter a different name (`constructor(integer startBalance)` + `balance = startBalance`), or drop the constructor body when it only stores its parameters.

### CLASS009 — Method Called Through the Class Name Needs an Object
(The code was CLASS008 before compiler 0.33.231; decision 1.10, CLS-05.) `ClassName.method()` has no object to run on, so it may only call a method that needs none. A method needs an object when its body reads or writes a field of the class (its own or inherited), or calls a method of the object that needs one; `toString()` always needs one. Methods that use no field or method of the object stay callable through the class name, whatever fields the class has.

**Message:** `"'{method}()' needs a {Class} object: create one (`{Class} {c} = {Class}()`) and call `{c}.{method}()`"` — `{c}` is the class name's first letter in lower case.

**Example (fails — CLASS009):**
```clean
start:
    print(Box.get())              // get() reads the field size

class Box
    integer size

    functions:
        public:
            integer get()
                return size
```

**Fix:** create an object and call the method on it: `Box b = Box()` then `b.get()`.

**Build modes:**
- `before:` is always checked, in every build; `--release` and `stripChecks` remove `after:` and `always:` only.
- `always:` checks are included in normal builds and removed in release builds (`cln compile --release`).
- `always:` is checked when a constructor of the class finishes and when each method of the class finishes. A false invariant stops execution (RUN005).

### CLASS010 — Contract With a Side Effect
A contract condition — a `before:` / `after:` line, or a line of a class's or a state's `always:` block — performs I/O or changes state, directly or through a function or method it calls (decision 2.8, CON-08). I/O is printing, input, and the `file`, `fs`, `http`, `db`, `console`, `session`, `server`, `req`, `auth`, `env` namespaces and plugin bridge calls; a change of state is an assignment to a field or a state variable, a list or pairs method that changes one (`add`, `remove`, `set`, ...), or starting a task.

**Example (fails — CLASS010):**
```clean
functions:
    integer double(integer n)
        before:
            loud(n)              // loud prints
        return n * 2

    boolean loud(integer n)
        print("checking")
        return n > 0
```

**Message:** `"A contract cannot have side effects: this condition calls `{name}`, which {prints | performs I/O | changes a field or state | ...}"`

### CLASS011 — Child Constructor Must Call `base(...)` When the Parent Has a Written Constructor
(The code was CLASS009 before compiler 0.33.231; the new project gives CLASS009 to the static call, decision 1.10, CLS-05.) A child constructor runs its parent's constructor before its own body, through `base(args...)`. When the parent has a written constructor, the child's constructor calls it explicitly — `base()` too when it takes no arguments; leaving the call out is CLASS011 (decision 2.11 of batch 2, CLS-06). When the parent has the automatic constructor (it declares none, decision 2.10), no `base(...)` is needed: the parent's fields hold their starting values. A child that declares no constructor gets the automatic one unless its parent declares one; then it is CLASS011.

**Messages:** `"Constructor of '{child}' must call `base()` first: '{parent}' has a written constructor"`; `"Constructor of '{child}' must call base(...): the constructor of '{parent}' needs arguments ({params})"`

**Example (passes):**
```clean
class Shape
	public:
		string color

	constructor()
		color = "red"

class Circle is Shape
	number radius

	constructor(number radiusParam)
		base()
		radius = radiusParam
```

**Example (fails — CLASS011):**
```clean
class Labeled
	public:
		string label

	constructor(string labelParam)
		label = labelParam

class Badge is Labeled
	integer level

	constructor(integer levelParam)
		level = levelParam          // error: Labeled's constructor needs a string
```

**Fix:** call `base(...)` with the parent's arguments: `base("gold")`.

A child that declares **no constructor** while its parent declares one is CLASS011 too: the parent's constructor would never run. The child declares a constructor and calls `base(...)` in it.

**Message:** `"Class '{child}' must declare a constructor that calls base(...): '{parent}' has a constructor"`

---

### CLASS012 — Constructor Must Set Every Field
A written constructor sets every field of its class that has no starting value, on every path through its body (decision 2.10, CLS-03). A branch that leaves such a field unset, or a `return` before it is set, is CLASS012; a path that ends with `error(...)` needs nothing. Assignments in a method the constructor calls do not count. A constructor without a body (old form) and the automatic constructor set the fields from their arguments.

**Example (fails — CLASS012):**
```clean
class Point
    integer x
    integer y

    constructor(boolean origin)
        if origin
            x = 0
            y = 0
        else
            x = 1             // y is not set on this path
```

**Message:** `"The constructor of '{class}' does not set field '{field}' on every path"`

## Index Access Rules

### IDX001 — Array Index Must Be Integer
Array/list bracket access requires an integer index. The same holds for a `bytes` value: `data[i]` needs an integer `i`.

### IDX002 — Matrix Index Must Be Integer
Matrix bracket access requires an integer index.

### IDX003 — Pairs Key Must Be String
Pairs/map bracket access requires a string key, and a `pairs` type has `string` keys: `pairs<integer, V>` or any other key type is IDX003 (decision 2.9, TYP-08).

**Message (type):** ``"a pairs key must be a `string`: write `pairs<string, V>`"``

### IDX004 — Cannot Index Non-Indexable Type
Only list, matrix, pairs, and any types support bracket access.

### IDX005 — Index On None
Bracket access on a value whose type is `T?` and that may be `none` there (decision 1.10, gap TYP-11; number and message taken from the new project). Test it with `if items isnt none`, write `items!` when it cannot be none, or give a fallback with `default`.

**Message:** `"cannot index `{name}` because it may be `none`: receiver has type `{T}?` and may be `none` here"`

**Example (fails — IDX005):**
```clean
functions:
	integer first(list<integer>? items)
		return items[0]       // items may be none
```

---

## State Rules

### STATE001, STATE002 — Retired

`guard <condition> else "message"` under a state variable (STATE001: guard not a pure boolean; STATE002: a rejected update) was replaced by the `always:` block of `state:` (decision 3.4, STA-16). A `guard` line is now SYN002: `"`guard` was replaced by an `always:` block in `state:`"`.

### STATE003 — Computed State Return Type Must Match

The body of a computed state declaration must produce a value matching the declared type.

**Applies to:**
- The value of each `return` in a computed state body must be assignable to the
  computed variable's declared type (a last line that is a value is FUNC004).
- Circular dependencies between computed state variables are also detected here.

**Example (fails — STATE003, type mismatch):**
```clean
state:
    computed:
        integer total    // declared integer
            return "not an integer"    // error: string is not assignable to integer
```

**Example (fails — STATE003, circular dependency):**
```clean
state:
    computed:
        string a
            return b    // a depends on b
        string b
            return a    // b depends on a — circular
```

**Message (type mismatch):** `"Computed state '{name}' body returns {actual_type}, expected {declared_type}"`

**Message (circular dependency):** `"Circular dependency in computed state: '{name}' depends on itself"`

### STATE004 — Computed State Assignment

Code attempts to assign a value directly to a computed state variable.

**Condition:** Computed state is read-only. Any assignment statement whose
left-hand side is a computed state variable is rejected at compile time.

**Example (fails — STATE004):**
```clean
state:
    string firstName = ""
    string lastName = ""
    computed:
        string fullName
            return firstName + " " + lastName

functions:
    void badAssign()
        fullName = "Alice Smith"    // error: fullName is computed, cannot assign
```

**Message:** `"Cannot assign to computed state variable '{name}': it is read-only"`

### STATE005 — State `always:` Condition Must Be Boolean

Every line of the `always:` block at the end of `state:` is a boolean condition (decision 3.4). The conditions are checked after every change to the file's state — an assignment, an element write, a `reset` — before any `watch` runs; a false one is a contract failure (RUN005) reported as `"Contract violation: always failed in state after {name} changed"`, the condition and the values of the state it reads. `stripChecks` removes the checks. A `rules:` block in `state:` (the old form) is SYN002.

**Example (fails — STATE005):**
```clean
state:
    integer count = 0

    always:
        count + 1    // error: not a condition
```

**Message:** `"A state `always:` condition must be true or false, found {type}"`

### STATE006 — Computed State Changes State

Reading a computed value never changes the program: its body may not assign a
state variable, write one of its elements (`items[0] = x`) or change it in
place (`items.add(x)`).

**Example (fails — STATE006):**
```clean
state:
    string first = "a"
    computed:
        string fullName
            first = "z"         // error: a computed body only reads state
            return first
```

**Message:** `"Computed state '{computed}' changes state variable '{name}'"`

### STATE007 — State Changed Outside Its File

Code in a file that imports another file assigns one of its state variables, writes one of its elements (`cart.items[0] = x`) or changes it in place (`cart.items.add(x)`, `remove`, `removeLast`, `insert`, `clear`). State belongs to the file that declares it: other files read and watch its `public:` state and change it only through that file's public functions (decisions MOD-16, STA-04 of batch 2; 3.3 of batch 3).

**Message:** ``"state `{name}` belongs to `{module}`; change it through that file's functions"``

**Example (fails — STATE007):**
```clean
// app/main.cln
import:
	app/cart

start:
	cart.count = 10           // count belongs to app/cart.cln
	cart.addItem("book")      // fine: the owner's public function
	print(cart.count)         // fine: reading
```

---

## Import Rules

### Names an import brings in

(decisions 2.2 and 2.3 of batch 2)

An `import:` item is an unquoted path from the project root, `.cln` optional, one per indented line. The project root is the folder of the package manifest the build starts from; otherwise the nearest folder above the entry file holding a manifest `main.cln` (first line `package:`); otherwise the entry file's folder. There are no other search folders.

| Import | Public functions and state are written | Not in scope |
|--------|----------------------------------------|--------------|
| `app/utils` or `app/utils.cln` | `utils.add()`, `utils.count` | `add()` (SEM007) |
| `app/text/strings as textStrings` and `app/other/strings as otherStrings` | `textStrings.shout()`, `otherStrings.shout()` | `strings.shout()` |

A nickname (`as`) is allowed only, and then required on each, when two imports end in the same file name (SYN002 otherwise). Quoted paths, dotted names and single-function imports are SYN002 (§SYN002). Class names of an imported module are always unqualified (`Circle`, never `shapes.Circle`).

**No leaking (MOD-09, MOD-17).** A file sees only the files it imports, never what they import (SEM007). That holds for classes too: a class declared in a file this file does not import is SEM007 "Class '{name}' is declared in {path}, which this file does not import", and a public function or state name of such a file is SEM007 "'{name}' is declared in {path}, which this file does not import".

**`shared:` folders (MOD-19).** A package manifest's `shared:` folders only say which folders are compiled with the program (and where libraries find pages, components and models). Their files are files like any other: a file that uses their names imports them, and only the entry file has `start:`.

**Imported modules never clash:** `a.message()` and `b.message()` live side by side, and so do a file's own `add` and an imported `utils.add`.

### IMPORT001 — Circular Dependency
Modules cannot have circular import dependencies.

**Message:** `"Circular dependency detected: {a} -> {b} -> {a}"`, with the help `Break the cycle: remove one of the imports, or move what the modules share into a third module that both import`.

### IMPORT002 — Module Not Found
The import names no file under the project root, or names a built-in module or a library.

**Messages:**
- a missing file — `` "No file `app/nothere.cln` under the project root" ``; when the file is found only in one of the old search folders (the importing file's folder, the entry folder, `lib/`, `modules/`, `src/`, `shared:` or `-L` folders), the message names the root path to write — `` "No file `x.cln` under the project root: imports are paths from the project root, write `lib/x`" `` (MOD-04, MOD-06). A missing file is always IMPORT002, never COM004 (MOD-07).
- a built-in module (`math`, `string`, `list`, `json`, `file`, `fs`, `http`, `input`, `time`, `crypto`, `jwt`, `validator`, `env`) — `` "`math` is a built-in module: it needs no import" `` (MOD-11)
- a library name (`frame.server`) — the help says libraries are named in the file's `libraries:` line

### IMPORT003 — Symbol Not Found in Module (retired)
Retired with single-function imports (decision 2.3 of batch 2): an import names a whole file, so no import can name a symbol that is not exported.

### IMPORT004 — Duplicate Import Item
The same item appears more than once in an import list.

### IMPORT005 — Ambiguous Imported Name
Two single-name imports bring in the same short name (`greetings.message` and `farewells.message`), or the file declares a name it also imports by single name. Both declarations are allowed; the compiler never chooses one silently: a use of the name is the error, reported where it is used.

**Messages:** `"'{name}' is imported from both '{a}' and '{b}'"`; `"'{name}' is both declared in this file and imported from '{module}'"`

Single-function imports were removed (decision 2.3 of batch 2), so user source no longer produces IMPORT005; module imports never clash.

### IMPORT006 — Start Block in an Imported File
Only the program's entry file has `start:` (decision 2.4 of batch 2, MOD-10). Importing a file never runs code. A file of the package manifest's `shared:` folders (or of a library's own folders) is no exception (MOD-19).

**Message:** `` "Only the program's entry file has `start:`; `{file}.cln` is imported" ``, with the help `` "Move this code into a public function of the file and call it from the entry file's `start:`" ``.

---

## Plugin Rules

### PLUGIN001 — Plugin Not Found
A referenced plugin is not installed. Install with `cleen plugin add <name>`.

### PLUGIN002 — Plugin Registration Conflict
A plugin attempts to register a function or block handler that conflicts with an existing registration (plugin-contract.md §1.2 rules 5 and 6):

- Two loaded plugins handle the same block name — `"PLUGIN002: Registration conflict for '{block}:': already handled by '{first}', cannot register '{second}'"`
- Two loaded plugins declare a bridge function with the same name and different signatures (parameter types, return type or `expand_strings`) — `` "PLUGIN002: bridge function `{name}` is declared by both `{first}` ({params}) -> {ret} and `{second}` ({params}) -> {ret} with different signatures. Plugins may share a bridge function only when they declare the same signature." ``

Two plugins that declare the same bridge function with an identical signature are accepted; the function is registered once.

### PLUGIN003 — Plugin Expansion Failed
A plugin could not expand a block: its `expand` export (or its optional `validate` export) returned an error for the block (plugin-contract.md §5.2, §5.3). The message is the plugin's own error text.

**Location:** the diagnostic points at the user's block — its file, line and column, moved by the `line` / `column` the plugin gave, when it gave them — not at the top of the file (plugin-contract.md §5.4). It is a plugin error, not a syntax error.

A plugin that keeps producing framework blocks is PLUGIN011; a trap in a typed-emission call is PLUGIN009.

### PLUGIN018 — Assemble-Typed Illegal Bridge
A structural typed-emission bridge (`_emit_function`, `_emit_class_full`, `_emit_stmt_from_source`, `_emit_expr_from_source`, `_emit_statement_into_start`, `_emit_statement_inline`, `_emit_external`, `_emit_state_block`, `_emit_route`, `_emit_helpers_batch`, `_emit_class_methods_from_spec`, or any `batch.*` builder) was called from inside a plugin's `assemble_typed` hook. Inside `assemble_typed`, only `_inject_source_file` is legal. See [`framework/contracts/assemble.md`](framework/contracts/assemble.md) §6.2 for the full illegal-bridge list and the rationale. Emitted at the first illegal call site; the sticky-error flag (typed-emission.md §3.15) prevents cascading duplicates.

### PLUGIN019 — Plugin Helper Not Emitted
A plugin declares a language function with `maps_to_helper` (for example frame.auth's `auth.consumeResetToken`, helper `__auth_consumeResetToken`). The helper is a function the plugin emits while it expands one of its blocks (frame.auth emits it with an `auth:` block). A call to the function in a program where the plugin did not emit the helper cannot be compiled. The diagnostic is at the call and says which function needs which helper of which plugin; the fix is to declare the block that makes the plugin emit it. The plugin manifest does not name that block, so the message does not either.

**Example (fails — PLUGIN019):**
```clean
libraries: server, auth

endpoints:
    GET "/p":
        return server.json({ok: auth.consumeResetToken("editor")})   // no auth: block
```

---

## Compilation Rules (COM)

### COM001 — WASM Generation Error
The code generator failed to produce valid WASM for a construct.

### COM002 — Optimization Error
An optimization pass produced invalid code.

### COM003 — Memory Layout Error
Memory allocation or layout calculation failed.

### COM004 — Module Resolution Error
Multi-file compilation failed to resolve module dependencies. A missing import is IMPORT002, not COM004 (MOD-07).

### COM005 — Target-Specific Error
The compilation target does not support a required feature.

### COM006 — Function Not Found During Compilation
A function that passed semantic analysis could not be located during code generation.

---

## Validator Rules (VAL)

The `validator Name:` block (grammar.ebnf §7, `stdlib-validator.md`) is read line by line; every line has one place and one form, and no line is ever dropped. Codes VAL001–VAL009 (decision VAL-32). All are compile-time errors; a check never raises at run time.

### VAL001 — Unknown Rule
A line of a `validator` block that is no line of the block: an unknown rule word, the removed `oneOf:` / `length:` / `messages:` words (the help names the new form), a `message:` under a rule that never fails (`trim:`, `default:`, `rules:`, `items:`) or out of place, a line under `extends:` / `check:`, a line indented to no entry. Messages: `` "`{word}` is not a validator rule" ``, `` "`{word}` is not a line of a validator block" ``.

```clean
validator Rules:
	field a:
		foo: 3        // VAL001: `foo` is not a validator rule
```

### VAL002 — Rule Value Invalid
A rule's value has the wrong form (the rule table of `stdlib-validator.md`): `min:` with text, `minLength:` with a negative or non-whole number, `type:` with an unknown type (`` "`foo` is not a type the validator checks" ``), `required: false` / `trim: false` (the line is left out instead), a bare pattern name (`match: email` → `match: "email"`), `custom:` / `rules:` with something that is not a class name, a quoted valid field name (`field "email":` → `field email:`, decision VAL-02), a `{placeholder}` that is not one of the seven or that its rule does not give, a second `check:` line, `sameAs:` / `requiredIf:` naming the field itself.

### VAL003 — Unknown Pattern
`match:` names no pattern of the one pattern list (`stdlib-reference.md` §4): `` "`postcode` is not a pattern name" ``, with the list in the help.

### VAL004 — Custom Check Invalid
`custom: Class` names a class of the file that does not claim the capability `Check` (`boolean check(any value)`), or names no class in a file without imports: `"custom: {Class} does not claim the capability Check"`.

### VAL005 — Field Name Missing
A `field` entry without its name or colon (`` "a field entry is written `field name:`" ``), a rule line that is not under a `field` entry, or `Rules.checkField("x", value)` whose text names a field the block (with its `extends:` chain in the file) does not have: `"validator {Rules} has no field {x}"` (gap F-5). A name known only at run time gives an error result instead.

### VAL006 — Input Check Invalid
`check: Class` names a class of the file that does not claim the capability `CheckInput` (`list<ValidationError> checkInput(pairs<string, any> data)`), or names no class in a file without imports.

### VAL007 — Nested Rules Unknown
`rules: Name` names no `validator` block: a class of the file that is not a block, or no name at all in a file without imports.

### VAL008 — Rules Conflict
A field's rules cannot both hold: `default:` with `required: true` (decision VAL-09); `items:` without `type: list`; `rules:` without `type: pairs` (gap F-6); a rule that never applies to the declared type (`min:` / `max:` need `integer` or `number`, `minLength:` / `maxLength:` / `match:` need `string`, gap F-10); a rule written twice in one field; a field named twice in one block; `sameAs:` / `requiredIf:` under `items:`.

```clean
validator Rules:
	field role:
		required: true
		default: "viewer"     // VAL008: the default fills the field, so it is never missing
```

### VAL009 — Extends Invalid
`extends:` names a class of the file that is not a `validator` block (or no name, in a file without imports), appears twice in one block, or a chain of `extends:` comes back to its own block: `"the extends: chain of {A} comes back to {A}"`.

---

## Build Rules (BLD)

### BLD001 — Invalid Build Configuration (retired)

Retired with the `build:` block (FS-11, decision 01 of 2026-12-10): a `build:` block is SYN002. `stripChecks: true` in the package manifest (the `main.cln` whose first line is `package:`) removes the `after:` postconditions and the `always:` invariants of classes and of `state:` from every build of the project, never the `before:` preconditions (decision 2.8, CON-12); `cln compile --release` does the same for one build. A manifest value other than `true` keeps the checks.

### BLD-LAYOUT — Obsolete Render Target Layout

The multi-file compiler discovers every project folder through each active
plugin's `[paths].owns` declaration (`spec/framework/plugin-contract.md` §1.2);
no folder name is hardcoded in the compiler. When the project tree still uses
the pre-frame.ui-2.7 `app/web/...` layout but no active plugin claims those
paths — i.e. the active `frame.ui` manifest already describes the nested
`app/ui/web/...` layout — the project must be reorganized before compilation
can continue.

**Trigger:**
1. `app/web/pages/` exists in the project tree.
2. `app/ui/web/pages/` does NOT exist.
3. At least one active plugin declares an `[paths].owns` entry under
   `app/ui/web` (proving the active plugin set targets the new layout).

**Resolution:** move `app/web/` to `app/ui/web/` and any cross-platform
content from `app/ui/` to `app/ui/shared/`, then update `entry:` in
`main.cln`. See the framework component's each plugin.toml [owned_folders] for the
authoritative layout description.

**Severity:** Error. Compilation does not proceed.

### BLD-MANIFEST — Code After Package Manifest

A file whose first line is `package:` is the project manifest: it holds build
configuration only, every setting indented under the `package:` line. The
compiler reads it for `entry:`, `shared:`, `target:` and `plugins:` and then
compiles the module named by `entry:`; the manifest itself is never compiled.

**Trigger:** the manifest file has a second top-level (unindented, non-comment)
line after `package:` — for example `start:` or `functions:`.

**Resolution:** move that code into the entry module or another module of the
project.

**Severity:** Error. Compilation does not proceed.

---

## Runtime Rules (RUN)

### RUN001 — Memory Violation
WASM execution attempted to access memory outside allocated bounds.

### RUN002 — Stack Error
WASM stack overflow or underflow during execution.

### RUN003 — Arithmetic Error
Division by zero or other invalid arithmetic operation at runtime.

Integer `/` and `%` (any integer size) with a zero divisor, and integer `^`
with base 0 and a negative exponent, print `"division by zero"` and stop the
program: it is a trap, and `onError` does not catch it (convergence decision
2.1, gap ERR-01).
Number (decimal) division does not raise: it follows IEEE 754 (`1.0 / 0.0` is
infinity, `0.0 / 0.0` is NaN).

Integer arithmetic never wraps. On `integer` (64-bit, convergence decision 2.9),
`integer:32u` and `integer:64u`, `+`, `-`, `*`, `^`, unary `-` and `math.abs`
whose result is outside the type (for the unsigned types, also below `0`), and
`MIN / -1`, print `"integer overflow"` and stop the program: it is a program
bug, and `onError` does not catch it (convergence decision 2.1). Arithmetic on
the 8- to 32-bit signed types is computed in `integer`; storing a result outside
the type raises the "does not fit" error below.
Number arithmetic follows IEEE 754 and never raises.

A run-time value stored into an integer type it does not fit (declaration,
assignment, argument, return, field, list/pairs element, conversion) raises the
catchable error `"<value> does not fit in <type>"`, e.g.
`300 does not fit in integer:8`. A value of a wider or differently-signed type
reaches a smaller one only through `.toInteger()` (SEM001 otherwise, decision
TYP-05); a `number` reaches a `number:32` through `.toNumber()`, which rounds to
32-bit precision and raises `"<value> does not fit in number:32"` beyond its
range.

When the value is a compile-time constant, both cases are compile-time errors
(SEM001): `300 does not fit in integer:8 (-128 to 127)` and
`integer overflow: this constant expression is outside integer (-9223372036854775808 to 9223372036854775807)`.

### RUN004 — Reference Error
A none or invalid reference was accessed at runtime (e.g. `value!` when `value` is none).

### RUN005 — Assertion Failure
A contract was false at runtime: a `before:` line when the function was called, an `after:` line when it returned, a class's `always:` invariant when a constructor finished or before or after a public method, or a state's `always:` condition after a change. Contract failures stop execution; `onError` does not catch them.

**Messages:** `"Contract violation: before failed at {function}:{line}"` / `"after failed at {function}:{line}"` (the file line of the condition), `"always failed in {Class} before|after {method}"` (`after constructor`), `"always failed in state after {name} changed"`; then `"  Expression: {condition}"`.

### RUN006–RUN010 — JSON Parse Failures
`json.textToData(text)` on text that is not one JSON value raises a catchable failure whose `error.code` is one of five codes and whose `error.message` says which (decisions STD-42, STD-43, 1.10):

| Code | Cause | Message |
|------|-------|---------|
| RUN006 | malformed JSON no other code covers (`tru`, empty text, a byte order mark) | `"JSON parse error: malformed JSON"` |
| RUN007 | an invalid number (`01`, `1e`, `.5`) or one out of the 64-bit float range | `"JSON parse error: invalid number"` |
| RUN008 | an invalid string (bad escape, control character, lone surrogate) or text that is not UTF-8 | `"JSON parse error: invalid string"` |
| RUN009 | a misplaced or missing `,` `:` `]` `}`, a key that is not a string, text after the value | `"JSON parse error: invalid structure"` |
| RUN010 | combined array/object nesting deeper than 1000 levels (1000 parse, on every host) | `"JSON parse error: nesting deeper than 1000 levels"` |

The implementation-defined JSONTestSuite inputs are decided in `clean-language-compiler/tests/cln/stdlib/json/implementation-defined.md`. Before compiler 0.33.204 RUN006 was the catchable list index error (now RUN022).

```clean
any data = json.textToData("[1,]") onError:
	print(error.code default "none")      // RUN009
	return
```

### RUN021 — `any` Conversion Failed
A conversion out of `any` found a type tag it does not accept: `asInteger()`, `asNumber()`, `asString()`, `asBoolean()`, `asBytes()`, `asList()`, `asPairs()`, or `ClassName.fromData(value)` (type-system.md §9 "Conversions out of `any`"). It is an ordinary catchable error: `onError` handles it, and `error.code` is `"RUN021"`.

**Message:** `"expected {type}, got {tag}"`; from `fromData`, prefixed with the path of the failing field (`"tags[2]: expected string, got integer"`), or `"{path}: missing"` for a required field that is absent or none.

**Example:**
```clean
any data = json.textToData("{\"name\": \"Ana\"}")
integer n = data.name.asInteger() onError -1     // RUN021: expected integer, got string
```

### RUN022 — Index Out of Range
A position is outside its list or text (convergence decision 2.1, gaps ERR-02, TYP-06, STD-12). It is a trap: the program prints the message and stops, and `onError` does not catch it.

- A list read, written or shrunk at an index outside `0` to `length() - 1`: `items[i]`, `items[i] = v`, `items.get(i)`, `items.set(i, v)`, `items.remove(i)` — `"index {i} is outside a list of length {n}"`.
- A text position outside the text: `charAt(i)` and `charCodeAt(i)` need `0 <= i < length()`, `substring(start, end)` needs `0 <= start <= end <= length()` (positions count characters, stdlib-reference.md §String) — `"index {i} is outside a text of length {n}"`, or `"substring end {e} is before its start {s}"`. Nothing is clamped.
- A `bytes` read `data[i]` at an index outside `0` to `length() - 1` — `"index {i} is outside bytes of length {n}"` (decision TYP-02). `data.slice(start, end)` clamps and never traps.

Was RUN006 (catchable) before compiler 0.33.204.

### RUN023 — Matrix Size Mismatch
A matrix operation got sizes that do not fit (convergence decision 2.1, gap STD-22). It is a trap; `onError` does not catch it.

**Messages:** `"matrix sizes do not match"` (`+`, `-`, `*`), `"matrix is not square"` (`determinant()`, `inverse()`), `"matrix rows differ in length"`.

A square matrix with no inverse is not RUN023: `inverse()` raises the catchable failure `"matrix is singular"`.

### Other traps without a code

- A range `step` that is 0 when the loop starts: `"range step is 0"` (CF-05).
- `string.fromCharCode(code)` with a code below 0, above 1114111, or from 55296 to 57343: `"character code {c} is not a Unicode character: character codes are 0 to 1114111, without 55296 to 57343"`.
