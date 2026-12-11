# Language Design

**Status:** Old toolchain (compiler 0.33.204)
**Mirrors:** new specs language/design.md (working specs copied 2026-12-04)
**Audience:** Clean programmers starting with the language, and authors of tools that generate Clean code
**Scope:** The few structural rules every Clean file follows, each linked to the chapter that owns it

## Overview

**In short:** Clean is a statically typed language that compiles to WebAssembly. A program is a set of `.cln` files, and every file follows the small set of structural rules below. Each rule is stated here in one line, with an example; its full detail lives in the chapter linked after it.

Functions are called by name; they are never stored or passed ([Functions](functions.md)).

All examples use tab indentation, which the old compiler requires (`SYN003` for spaces). The old compiler wants `start:` before `functions:` and classes (`SYN007`), so examples put `start:` first.

#### Design Goals

Clean aims for one readable way to write each thing. Types are checked at compile time, with type inference ([Type System](types/type-system.md)). The rules below are how those aims show up in code.

The old compiler keeps these aims with two known exceptions: an `any` value is not checked where it is used (Rule 7), and several operations still have a second name or calling style (Rule 8).

#### File Extension

**Clean source files use the `.cln` extension.**

## Language Design Rules

Other pages cite these rules by number. Rule 6 groups three related rules, 6a to 6c.

**Rule 1. Functions are declared in a `functions:` block.**

- There is no standalone `function name(...)` at the top level. Writing one is `SYN002` (`` `function name(...)` declarations are not Clean Language syntax: declare functions in a `functions:` block ``).
- Top-level functions and class functions both go in a `functions:` block.
- The program's entry point is the `start:` block, not a function.

```clean
// cln migrate: keep (fails: SYN002)
// ❌ Invalid — SYN002
function myFunc()
	return 42
```

```clean
// ✅ Valid
start:
	print(myFunc())

functions:
	integer myFunc()
		return 42
```

The full rules are in [Functions — Functions Blocks](functions.md#functions-blocks-required).

**Rule 2. A method call always writes its parentheses.**

Every method call writes its parentheses, even with no arguments: `x.toString()`, never `x.toString`. Without them the name is read as a field: `value.toString` is `SEM004` (`A value of type integer has no field 'toString'`).

```clean
start:
	integer value = 42
	string text = value.toString()  // ✅ Correct
	print(text)
```

The method-call forms are in [Method-Style Syntax](syntax/method-syntax.md).

**Rule 3. Use `any` only when the type cannot be known at compile time.**

- Use `any` for a value whose type is known only when it arrives: a plugin return, parsed JSON, external data.
- For a value whose type you know, write the type.
- For a collection whose element type you know, use `list<integer>`, `list<string>`, etc. Use `list<any>` only for a genuinely mixed collection.
- For a function that works on values of any type, use a type parameter (Rule 6b), not `any`.
- How an `any` value is used is Rule 7.

```clean
functions:
	any loadConfig(string path)
		return json.textToData(file.read(path))
```

**Rule 4. A class puts its methods in a `functions:` block.**

All class methods go inside a `functions:` block of the class. A method written directly in the class body is `SYN002` (`Unexpected token at top level: LeftParen`).

```clean
class MyClass
	integer value

	functions:
		void setValue(integer newValue)
			value = newValue
```

Class syntax, including the `public:` sub-sections that make a field or method usable from outside the class, is in [Classes and Objects](types/classes.md).

**Rule 5. Namespace names are lowercase.**

Write `math.sqrt()` and `list.range()`, not `Math.sqrt()` or `List.range()`. An uppercase namespace name is not a namespace: `Math.sqrt(16.0)` is `SEM002` (`Undefined variable 'Math'`).

```clean
start:
	number root = math.sqrt(16.0)
	list<integer> nums = list.range(1, 10)
	print(root)
	print(nums.length())
```

The built-in namespaces are listed in [Modules — Built-in Modules](modules.md#built-in-modules).

**Rule 6a. A built-in generic container takes its type parameter in angle brackets.**

The built-in generic containers are written `list<integer>`, `matrix<number>` and `pairs<string, any>` ([Type System](types/type-system.md)).

```clean
start:
	list<integer> a = [1, 2]
	matrix<number> m = [[1.0, 2.0]]
	pairs<string, any> p = {name: "x"}
	print(a.length())
```

**Rule 6b. A generic function uses one-letter type parameters.**

A function may use one-letter type parameters such as `T` in its signature ([Functions — Generic Functions](functions.md#generic-functions)). Each call gives `T` the type of its arguments, so the result needs no conversion.

```clean
start:
	print(first([1, 2]))

functions:
	T first(list<T> items)
		return items[0]
```

**Rule 6c. You cannot declare a generic class.**

There is no `class MyBox<T>` form; it is `SYN002` (`Unexpected token at top level: Less`). Use `any` (Rule 3) only to hold a value whose type is not known until it arrives.

**Rule 7. Convert an `any` value before you use it.**

An `any` value is converted with `asX()` (`v.asInteger() onError 0`) or `ClassName.fromData(v)`, or narrowed with an `is` test, before it is used as a typed value. With `any v = 3`, `string s = v` and `integer n = v + 1` are `SEM023`. A conversion never parses text or cuts decimals.

The rules are in [Type System — The `any` type](types/type-system.md#the-any-type).

**Rule 8. There is one way to do each thing.**

| Task | Form | Example |
|---|---|---|
| Basic math | operators | `a + b`, `a * b` |
| Comparisons | operators | `a == b`, `a > b`, `a >= b` |
| Logic | operators | `a and b`, `a or b`, `not a` |
| Advanced math | functions | `math.sqrt()`, `math.sin()` |
| Object operations | method-style | `text.length()`, `value.toString()`, `items.add(x)` |
| Utility functions | namespace calls | `list.range()`, `list.fill()` |

Every operation has one name: the second forms (`string.concat(a, b)`, `string.length(t)`, `.size()`, `.push()`, `.pop()`, `math.pow`, ...) are `FUNC001` with a message that names the one form. Two lists join with `+`, and a list of strings joins with `words.join(sep)`.

Joining is in [Method-Style Syntax — Joining Strings and Lists](syntax/method-syntax.md#joining-strings-and-lists).

> **Decided:** one name per operation (batch 2, Group 1, MTH-01..07, gap DES-04).
