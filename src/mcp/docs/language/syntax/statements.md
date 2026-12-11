# Statements

**Status:** Old toolchain (compiler 0.33.204)
**Mirrors:** new specs language/syntax/statements.md (working specs copied 2026-12-04)
**Audience:** Clean developers, compiler maintainers.
**Scope:** Variable declaration, assignment, printing, console input and `return`.
**Related:** [Expressions](expressions.md), [Apply-Blocks](apply-blocks.md), [Lexical Structure](lexical.md), [Core Library — Input Module](../stdlib/core.md#input-module).

**In short:** a statement does one thing on one line: declare a variable, assign it, print, or return. Variables are declared type first. A variable declared without a value must be set on every path before it is read. Printing uses `print(x)` (one value, always a new line) or a `print:` block.

## Variable Declaration

```clean
// Type-first variable declarations
integer x = 10
number y = 3.14
string z
boolean flag = true
```

**A variable may be declared without a value, like `z`.** It holds nothing until it is set, and it must be set on every path before it is read; a read that some path reaches without setting it is `SCOPE006` "`label` may be read here before it is set". There is no zero value for such a variable.

- An `if` sets the variable when both branches set it (an `if` without `else` never does). A branch that ends in `return`, `break`, `continue` or `error(...)` never reaches the code after the `if`, so only the other branch has to set it.
- A loop body may run zero times, so what it sets counts only inside the body. `while true` with `break` counts what was set at every `break`.
- The rule is the same for an optional variable (`integer? due`): write `integer? due = none` to start it empty.

```clean
string label
if score > 50
    label = "pass"
else
    label = "fail"
print(label)        // fine: both paths set it
```

```clean
string label
if score > 50
    label = "pass"
print(label)        // fails: SCOPE006 — no value when score <= 50
```

## Assignment

```clean
x = 42              // Simple assignment
arr[0] = value      // List element assignment
obj.property = val  // Property assignment
box.items[0] = val  // Element of a list or pairs field
```

Only a variable, one index on a variable (`xs[i]`), a property path (`obj.a.b`) or one index on a property path (`obj.items[i]`, `box.tags["k"]`) can be assigned. `m[0][1] = v` and `f()[0] = v` are `SYN002` ("Unsupported assignment target").

## Print Statements

Printing has one form for a value: `print(x)` prints `x` and always ends the line (decision 2.3). Several values use the `print:` block:

| Form | Prints |
|------|--------|
| `print(x)` | `x`, then a newline |
| `print:` block | each indented value on its own line |

```clean
print("Hello")              // prints: Hello
print(42)                   // prints: 42
string line = "Loading..."
print(line)                 // build the whole line first, then print it once
```

`print` takes exactly one value. `print(a, b)` is `SYN002`: join the values in one text, `print("{a}{b}")`. The forms without a new line, `print(x) +` and the bare `print x`, are `SYN002`; build the line in a variable and print it once. There is no `printl` or `println` (`FUNC001`). `cln migrate` rewrites `printl`, `println` and `print(a, b)` (rule `print-one`) and lists the forms without a new line as to-dos.

> **Decided:** only `print(x)`, always with a new line; no `printHere` (decision 2.3).

### Printing Values of Any Type

**`print` accepts a value of any type and turns it into text itself.** No `.toString()` is needed:

```clean
integer age = 25
number price = 19.99
boolean isValid = true

print(age)          // prints: 25
print(price)        // prints: 19.99
print(isValid)      // prints: true
```

A whole `number` prints without a decimal part: `number whole = 2.0` then `print(whole)` prints `2`.

**To mix text and values, put the values in the text with placeholders.** A name or field path in braces is replaced by its value ([Lexical Structure — String Interpolation](lexical.md#string-literals)):

```clean
print("Age: {age}")              // prints: Age: 25
print("Price: {price} EUR")      // prints: Price: 19.99 EUR
```

A placeholder holds a name or a field path only; a call or math (`"{xs.length()}"`, `"{a + 1}"`) is `SYN011`. Put the value in a variable first (decision 2.5):

```clean
integer count = xs.length()
print("{count} items")
```

**`+` joins text with text only** (decision 2.4). `"Age: " + age` with an `integer` `age` is `SEM004`; put the value in a placeholder, or call `.toString()` on a value that is not a name:

```clean
print("Age: {age}")                       // prints: Age: 25
print("Items: " + xs.length().toString())  // prints: Items: 2
```

### Default toString() Behavior

**Every type has a built-in `toString()` method.** Its defaults are:

**Built-in Types:**
- **Integers**: `42` → `"42"`
- **Floats** (`number`): `3.14` → `"3.14"`; a whole number prints with no decimal part (`2.0` → `"2"`)
- **Booleans**: `true` → `"true"`, `false` → `"false"`
- **Strings**: `"hello"` → `"hello"` (no change)
- **Lists**: written as compact JSON, as `json.encode` writes them: `[1, 2, 3]` → `"[1,2,3]"`; strings are quoted, and `number` values inside a list keep `.0` (`[1.0, 2.5]` → `"[1.0,2.5]"`)
- **Pairs** and JSON objects: compact JSON too: `{ a: 1 }` → `"{"a":1}"`
- **Objects**: `MyClass` instance → `"MyClass"` (default) or custom representation

The same text is produced by `print(x)`, string interpolation `"{x}"`, `+` with a string, and `x.toString()`. An `any` value is the exception: it has no `toString()` and cannot be joined with `+` (`SEM023`), but `print(data)` and `"{data}"` take it as it is.

> **Decided:** list, pairs and JSON-object text is exactly the `json.encode` text (`[1,2,3]`, `[1.0,2.5]`, `{"a":1}`) (decision 01 2.11).

**Custom Classes:**

**A `toString()` override is public.** Declare it under `public:` in the class's `functions:` block; a `toString()` declared without `public:` is `CLASS013` ("Method 'toString' of class 'Secret' overrides the built-in public `toString()` but is private").

```clean
start:
    Person user = Person("Alice", 30)
    print(user)             // prints: Alice (30 years old)
    // Without the custom toString(), it would print: Person

class Person
    string name
    integer age

    // Optional: override the default toString() for custom output
    functions:
        public:
            string toString()
                return name + " (" + age.toString() + " years old)"
```

> **Decided:** `start:` comes before `class` (`SYN007` otherwise), and `Person("Alice", 30)` uses the automatic constructor (decisions 2.1 of batch 1 and 2.10 of batch 2, gap STM-10).

**Default Class Behavior:**
- Classes without custom `toString()` method print their class name
- You can override `toString()` in any class for custom string representation
- The custom `toString()` method is automatically used by print functions

### Printing Multiple Values

To print multiple values in sequence, use the `print:` block form or individual `print()` calls.

**Block form — `print:` block:**

The `print:` block prints each indented expression on its own line:

```clean
print:
    "User: " + username
    "Score: " + score.toString()
    "Status: active"
```

Each line in the block is one `print(expr)` call. The above is exactly the same as:

```clean
print("User: " + username)
print("Score: " + score.toString())
print("Status: active")
```

A line in the block may hold a value of any type (`score` prints `7`).

Use the block form when printing several related values together. Use the individual call form when the print statements are spread through conditional or loop logic.

## Console Input

Console input is the built-in `input` module: `input.text(prompt)` for text, `input.integer(prompt)`, `input.number(prompt)` and `input.yesNo(prompt)`. Every call takes a prompt. It is described in [Standard Library — Input Module](../stdlib/core.md#input-module).

```clean
string name = input.text("What's your name? ")
integer age = input.integer("How old are you? ")
number height = input.number("Your height in meters: ")
boolean confirmed = input.yesNo("Are you sure? ")
```


## Return Statement

```text
return              // leaves a void function
return value        // returns a value
return expression   // returns the expression's result
```

The value, if any, is on the same line as `return`.
