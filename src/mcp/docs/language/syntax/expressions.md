# Expressions

**Status:** Old toolchain (compiler 0.33.204)
**Mirrors:** new specs language/syntax/expressions.md (working specs copied 2026-12-04)
**Audience:** Clean developers, compiler maintainers.
**Scope:** Operators and their precedence, multi-line expressions, comparison and none handling, calls, and pairs and list literals, as the old compiler actually behaves.
**Related:** [Specification 1.0 — Expressions (archived)](../../archive/specification-1.0/06-expressions.md), [grammar.ebnf §3](../../../spec/grammar/grammar.ebnf), [Gap report](../../../convergence/gaps/expressions.md).

**In short:** an expression computes a value from operators, calls and literals. A line breaks only inside an open bracket `( [ {`. `^` binds tighter than a leading minus, and `<`, `>`, `<=`, `>=` bind tighter than `==`, `!=`, `is` and `isnt`. `default` and `!` handle a value that may be `none`.

## Operator Precedence

**Operators with higher precedence bind more tightly than those with lower precedence. All binary operators are left-associative except `^`, which is right-associative.**

From highest to lowest precedence:

1. **Primary** — `()`, literals, names (`if` is a statement only: there is no `if … then … else …` expression, `SYN002`, decision 1.7)
2. **Postfix** — function calls, method calls, property access, `[index]`, `!` (required not-none assertion). These apply left to right: `getText()!.toUpperCase()`.
3. **Exponentiation** — `^` (**right-associative**: `2 ^ 3 ^ 2` is `2 ^ (3 ^ 2)` = 512)
4. **Unary** — `not`, `-` (unary minus)
5. **Multiplicative** — `*`, `/`, `%`
6. **Additive** — `+`, `-`
7. **Comparison** — `<`, `>`, `<=`, `>=`
8. **Equality** — `==`, `!=`, `is`, `isnt`
9. **Logical AND** — `and`
10. **Logical OR** — `or`
11. **None-Coalescing** — `default`
12. **Error fallback** — `onError`
13. **Assignment** — `=`

All binary operators at levels 5–12 are **left-associative**: `a - b - c` evaluates as `(a - b) - c`.

`^` binds tighter than a leading minus, as in mathematics: `-2 ^ 2` is `-(2 ^ 2)` = `-4`, and `-n ^ 2` is `-(n ^ 2)`. Write `(-2) ^ 2` for `4`. A minus in the exponent applies to the exponent: `2 ^ -1` is `2 ^ (-1)`.

Comparison binds tighter than equality: `true == 1 < 2` is `true == (1 < 2)`, which is `true`, and `a < 2 == true` is `(a < 2) == true`.

There is no unary plus: `+x` is `SYN002`.

## Multi-Line Expressions

**A line breaks only inside an open bracket `( [ {`.**

The expression continues until every open bracket has its matching closing bracket. Any bracket counts: parentheses around the expression, a call's argument list, a list's `[ ]` and a pairs literal's `{ }`. A multi-line list or pairs literal needs no extra `( )` around it. Lines inside an open bracket may be indented freely. An expression on a single line needs no parentheses.

```clean
// ✅ Valid: multi-line, wrapped in parentheses
integer total = (price + tax +
	shipping + handling)

integer value = add(
	(price + tax),
	shipping
)
```

```text
// ❌ Invalid: multi-line without parentheses
integer total = price + tax +
	price            // fails: SYN002 — "The expression continues on the next line: a multi-line expression must be wrapped in parentheses"

// ❌ Invalid: a continuation line outside brackets
string s = "a"
		+ "b"        // fails: SYN002 — "This line continues the one above: a line breaks only inside an open bracket `(`, `[` or `{`"

// ❌ Invalid: unmatched parentheses
integer r = (a + a + a      // fails: SYN004 — "this parenthesis is never closed"
```

A continuation line outside brackets is `SYN002` ("This line continues the one above"); when it is more than one tab deeper than the line above it is `SYN003`.

> **Decided:** line breaks only inside an open bracket; no extra ( ) around a multi-line list or pairs literal (decision 2.10).

## Arithmetic Operators

```text
a + b       // Addition (also joins text, see below)
a - b       // Subtraction
a * b       // Multiplication
a / b       // Division
a % b       // Modulo
a ^ b       // Exponentiation
```

- **Two integers** give an integer. `/` rounds toward zero: `7 / 2` is `3` and `-7 / 2` is `-3`. `%` gives the remainder, with the sign of the left side: `7 % 2` is `1`, `-7 % 2` is `-1`, `7 % -2` is `1`. An integer divided by zero, with `/` or `%`, stops the program with "division by zero" (`RUN003`).
- **An `integer` and a `number`** give a `number`. `7.0 / 2` is `3.5`, `2 ^ 0.5` is `1.4142135623730951`.
- **Integer `^` with a negative exponent** stays an integer and rounds toward zero: `2 ^ -1` is `0`. Use a `number` base (`2.0 ^ -1`) for a fraction.
- **A `number` divided by zero** is not an error: `1.0 / 0.0` is `inf`, `-1.0 / 0.0` is `-inf`, and `0.0 / 0.0` is `NaN`, as IEEE 754 defines.
- **`+` joins text with text only.** `"count=" + 5` is `SEM004` ("`+` joins text with text only, not with a integer"); put the value in a placeholder, `"count={n}"` (decision 2.4).

**Durations and dates:** not available in the old toolchain. There is no `duration` or `datetime` type and no duration literal: `2s + 500ms` is `SYN001`.

> **Not ported (class D):** the new spec has `duration` and `datetime` values with their own arithmetic (`d + d`, `t - t`, `d / n`, ...); they need the new time library (batch 1, Group 3). Gap EXP-04.

## Comparison Operators

```text
a == b      // Equal value
a != b      // Not equal
a < b       // Less than
a > b       // Greater than
a <= b      // Less than or equal
a >= b      // Greater than or equal
a is b      // Same object (identity)
a isnt b    // Negated identity: not (a is b)
```

**Both sides must have related types.** `integer` and `number` compare as numbers (`1 == 1.0` is `true`). A `T?` compares with a `T` and with `none`. Unrelated types are `SEM001`: `true == 1` and `"5" == 5` both fail ("the types are unrelated"). An `any` value takes part in no operator — arithmetic, comparison, `==`, `!=`, `and`, `or`, `not`, or `+` with text — until it is converted or narrowed by a type test: that is `SEM023` ([The `any` type](../types/type-system.md#the-any-type)).

**`==` compares values; on lists and pairs it compares their contents.** Two lists are equal when they have the same length and their items are equal one by one; two pairs are equal when they have the same keys, each with an equal value (in any key order). The comparison goes into nested lists and pairs. Numbers compare exactly (`[0.1 + 0.2] == [0.3]` is `false`); class objects inside compare by identity. Strings compare by content.

**`is` asks whether both sides are the same object.** For lists, pairs and class objects that is identity: two lists with the same items are `==` but not `is`; a list `is` itself. For numbers, booleans and strings, which are values, `is` is the same test as `==`.

> **Decided:** `==` compares list and pairs contents item by item, recursively; `is` is the same object; numbers compare exactly (decision 3.2).

**`isnt` is the negation of `is`**, with the same precedence: `a isnt b` is `not (a is b)`. `is not` is rejected with `SYN002`; write `a isnt b`.

**When the right side of `is` or `isnt` names a type, it is a type test.** The type is a core type (`integer`, `number`, `string`, `boolean`, `list`, `pairs`), a class, or `none`.

- Only an `any` value or an optional value can be type-tested. An `any` may be tested against any of these types; an optional value only against `none` (`is none`, `isnt none`). Testing a value of a fixed type, or an optional value against another type, is `SEM004`.
- `value is T` is `true` when the value's conversion to `T` would succeed ([The `any` type](../types/type-system.md#the-any-type)): `is integer` holds for an integer, or a whole number in range; `is number` for a number or an integer; `is ClassName` for an instance of that class or a descendant.
- A name on the right that is a variable, parameter or field is a value, compared by identity.

```clean
boolean isPairs = data is pairs        // type test: data holds a pairs
boolean notText = data isnt string     // negated type test
boolean same = a is b                  // identity: a and b are values
```

**A type test narrows the variable.** In the `if` branch where `value is T` holds (or the `else` branch of `value isnt T`), an `any` variable is used as a `T`: `value.length()` and `value + 1` work on the converted value. In the branch where `x isnt none` holds (or the `else` branch of `x is none`), a `T?` variable is used as a `T`, with no `x!`. The right side of `and` is narrowed by its left side (`if word isnt none and word.length() > 3`), and the right side of `or` by the left side being false. A branch that assigns the variable is not narrowed.

```clean
functions:
	string greet(string? nickname)
		if nickname isnt none
			return "Hi " + nickname
		return "Hi there"

	void describe(any value)
		if value is string
			print(value.length())       // value is a string here
		else if value is integer
			print(value + 1)            // value is an integer here
		else
			print(value.typeName())
```

**Absence is tested with `is none` or `isnt none`** (decision 1.3). `== none` and `!= none` are `SEM004` ("Test absence with `is none`, not `== none`"); `cln migrate` rewrites them (rule `none-compare`).


## Logical Operators

```text
a and b     // Logical AND
a or b      // Logical OR
not a       // Logical NOT (unary prefix)
```

`not` binds tighter than every binary operator: `not false and true` is `(not false) and true`. `and` binds tighter than `or`.

## None-Handling Operators

Two operators work with values that may be `none`:

### Default Operator (`default`)

The `default` operator provides a fallback value when the left operand is `none`. This is also known as none-coalescing.

```text
value default fallback    // value if it is not none, otherwise fallback
```

**Important:** The `default` operator only checks for `none`, not for "falsy" values like `0`, `false`, or `""`.

On a plain (non-optional) value, `default` is allowed and does nothing: `"z" default "w"` is `"z"`.

```clean
// None-coalescing with default:
string? missing = none
string? present = "y"
string a = missing default "x"          // result: "x" — the left side is none
string b = present default "x"          // result: "y" — the left side is not none

// default only coalesces none, NOT falsy values:
boolean? off = false
integer? zero = 0
string? blank = ""
boolean c = off default true            // result: false — false is not none
integer d = zero default 10             // result: 0 — 0 is not none
string e = blank default "fallback"     // result: "" — the empty string is not none

// Boolean logic with or is separate:
boolean f = false or true               // result: true
```

**Use Cases:**
```clean
// Provide default values for optional data
integer d = cached() default 100        // cached() returns integer?

// Chain multiple defaults
string value = primary default secondary default "final fallback"
```

### Required Assertion Operator (`!`)

**`!` is a postfix operator that asserts a value is not none at runtime, and narrows its type at compile time.**

The `!` operator is written immediately after the expression it applies to — it comes after the value, never before:

```text
value!    // ✅ Correct postfix form
!value    // ❌ Not valid — SYN001 "Unexpected token in expression: Bang"
```

**Runtime behavior:** If the value is `none`, execution halts with "Reference error: `!` was applied to none" (`RUN004`). If the value is not none, it is returned unchanged.

**Compile-time behavior:** After `!`, the compiler treats the result as the underlying `T` of the `T?`. On a plain value, `!` does nothing.

```clean
string? maybe = "hi"
string name = maybe!                      // "hi"; halts if maybe is none
string upper = maybe!.toUpperCase()       // "HI": checked before the method call
integer count = cached()!                 // cached() returns integer?
```

**When to Use:**
- Use `!` when you are certain a value is not none. After `isnt none` it is not needed: the branch already treats the value as a `T`.
- Use `default` when you want to provide a fallback value instead of halting.

## Matrix Operations

On `matrix<T>` values, `+` and `-` work element by element, `A * B` is the matrix product, and `A * s` multiplies every element by the number `s` (an `integer` for a `matrix<integer>`, a `number` or `integer` for a `matrix<number>`); `A.transpose()` and the other operations are methods. An `integer` result that does not fit is an "integer overflow", which stops the program (`onError` does not catch it, decision 2.1). Only the matrix goes on the left: `2.0 * A` is `SEM004`.

## Method Calls and Property Access

```clean
obj.method()            // Method call
obj.property            // Property access
obj.method(arg1, arg2)  // Method with arguments
"string".length()       // Method on literal
myList.length()         // Built-in method
```

## Function Calls

**Function arguments are evaluated left-to-right before the function is called.** Side effects in argument expressions (such as function calls that print or mutate state) occur in left-to-right order.

```clean
functionName()                     // No arguments
functionName(arg1)                 // Single argument
functionName(arg1, arg2, arg3)     // Multiple arguments
```

## Pairs Literals

**`{ key: value, … }` creates a pairs value. Every key is text.**

```clean
pairs<string, integer> limits = { daily: 100, monthly: 2000 }
any page = { a: 1, b: "two" }
pairs<string, string> empty = {}
```

- **A key is a bare name when it is a valid name** (a letter, then letters, digits and `_`): `{ name: "Ana" }` stores `"name"`. Keywords such as `type`, `error` and `class` may be bare keys; the value and operator words (`true false none not and or is isnt default onError if base`) may not.
- **A key that is not a valid name is quoted**: `{ "per-user": 5, "Content-Type": "text/html", "true": 1 }`.
- **Quoting a valid name is `SYN002`**: `{ "daily": 1 }` gives "`"daily"` is a valid name: write the key without quotes, `daily:`".
- **Number and boolean keys are `SYN002`**: "`1` cannot be a pairs key: a key is a name, or quoted text when it is not a valid name". So a pairs literal always has text keys.
- Bracket assignment takes any text key: `headers["content-type"] = "text/html"`. A key written twice in one literal is `SEM003` ("The key 'a' is written twice in this pairs literal").
- **The type** is the one the site expects. Checked against `pairs<K, V>`, every value is checked against `V` (`SEM001` otherwise). Passed or stored as `any` (e.g. `print({ a: 1, b: "x" })`), it is a `pairs<string, any>`. Where no type is expected at all — the receiver of a method, an index base, an `iterate` source — an empty `{}` is `SEM026` ("this literal needs a declared type").
- **Across lines**, a literal breaks lines inside its braces, with no extra `( )` around it.

```clean
pairs<string, integer> ml = {
	a: 1,
	b: 2
}
```

> **Decided:** a key is bare when it is a valid name and quoted only when it is not; quoting a valid name is an error; no number or boolean keys (decision 2.9).

> **Decided:** line breaks only inside an open bracket; no extra ( ) around a multi-line list or pairs literal (decision 2.10).

## List Literals

**`[ a, b, … ]` creates a list. Its type follows the expected type at the site.**

```clean
list<integer> scores = [85, 92, 78]
list<string> names = []
matrix<number> grid = [[1.0, 2.0], [3.0, 4.0]]
list<integer> e = [a, (a * 3)]
```

- **Each item** is any expression: `[a * 3, f(x), ui.shortcut("mod+s", "save", "global")]`, also in code a plugin generates (decision EXP-15, issue #123).
- **The type** is the one the site expects. Checked against `list<T>`, every item is checked against `T`; checked against `matrix<T>`, the literal is a matrix, and rows of different lengths are `SEM001` ("The rows of a matrix have one length"). `[[]]` checked against `matrix<T>` is an empty matrix: one row with no items.
- **With no expected type**, items of one type give a `list<T>`; a list of lists stays a list of lists. Items of more than one type are `SEM026` ("this literal needs a declared type"), and so is an empty `[]` used where no type is expected (`[].length()`). Stored or passed as `any`, a literal is a `list<any>`.
- **Across lines**, a literal may break lines inside its brackets.

> **Decided:** any expression is a list item (decision EXP-15).
