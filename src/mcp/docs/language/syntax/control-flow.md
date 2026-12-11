# Control Flow

**Status:** Old toolchain (compiler 0.33.204)
**Mirrors:** new specs language/syntax/control-flow.md (working specs copied 2026-12-04)
**Audience:** Clean programmers.
**Scope:** Choosing and repeating: `if`, `iterate`, ranges, `while`, `break` and `continue`, as the old compiler actually behaves.
**Related:** [Specification 1.0 — Control Flow (archived)](../../archive/specification-1.0/13-control-flow.md), [grammar.ebnf §4.6](../../../spec/grammar/grammar.ebnf), [Statements](statements.md), [Gap report](../../../convergence/gaps/control-flow.md).

**In short:** Clean has one way to choose and two ways to repeat. `if` runs a block when a condition is true, with optional `else if` and `else`. `iterate` walks through the items of a list, the characters of a string (one [character](../stdlib/core.md#characters) is one Unicode code point), or a range of integers such as `1 to 10`. `while` repeats a block for as long as a condition stays true. Inside a loop, `break` leaves it early and `continue` skips to the next pass. Every block is the indented lines under its header, one level deeper than the keyword. There is no `for`: writing a `for` loop is `SYN002`, and loops use `iterate` ([Lexical Structure](lexical.md)).

## Conditional Statements

**`if` runs its block when the condition is true; `else if` and `else` give the alternatives, tried in order.**

At most one branch of a chain runs: the first whose condition is true, or the `else` block when none is. The condition must be a `boolean`; any other type is `SEM001` "A condition must be true or false; this `if` condition is integer" (the same for `while`). An `any` condition is `SEM023`: test it with `is` or convert it first ([The `any` type](../types/type-system.md#the-any-type)). The body always starts on the next line: `if x > 0 print("yes")` on one line is `SYN001`.

> **Decided:** a condition that is not a boolean is `SEM001` with the headline "A condition must be true or false; this `if` condition is <type>" (decision 02 Group 1, CF-08).

```clean
// Basic if statement
if count > 0
    print("positive")

// If-else
if count > 0
    print("positive")
else
    print("not positive")

// If-else if chain
if count > 0
    print("positive")
else if count < 0
    print("negative")
else
    print("zero")
```

```clean
integer score = 72
if score >= 90
    print("A")
else if score >= 70
    print("B")              // this branch runs
else
    print("C")
```

## Loops

### Iterate Loop (for-each)

**`iterate item in source` runs its block once for each element of `source`, in order.**

The source can be a list, giving each element, or a string, giving each character. The name after `iterate` holds the current element inside the block. Any other source — `pairs`, `matrix`, `integer` — is `SEM004` "Cannot iterate over a value of type …"; an `any` source is `SEM023` (convert it with `asList()` first).

> **Decided:** `iterate` walks lists and text only; anything else is `SEM004` (decision 02 Group 1, CF-09).

A string is walked [character](../stdlib/core.md#characters) by character: each pass binds a one-character `string`, the same unit `.length()` and `.charAt(i)` use. `"héllo"` runs 5 times, and the second pass binds `"é"`. An empty string runs the body zero times.

The source is worked out once, before the first pass. Items added to the list inside the loop are not visited, and assigning a new list to the source variable in the body does not change what the loop walks.

> **Decided:** the source of `iterate` is worked out once, before the first pass (decision 02 Group 1, CF-04).

```clean
// Iterate over list elements
iterate item in items
    print(item)

// Iterate over string characters
iterate char in "hello"
    print(char)
```

Loops nest: a list of lists is walked with one `iterate` inside another. (A `matrix` value cannot be walked this way; declare it as `list<list<T>>`.)

```clean
list<list<integer>> grid = [[1, 2], [3]]
iterate row in grid
    iterate value in row
        print(value)
```

The loop name exists only inside the loop: using it after the loop is `SEM002` "Undefined variable". Inside the loop it is read-only: assigning it is `SCOPE007` "Cannot assign to the loop name 'i': the loop header sets it". Use another variable for a value that changes.

> **Decided:** the loop name is visible only inside the loop and is read-only there (`SCOPE007`) (decision 02 Group 1, CF-06).

### Range-based Loops

**`iterate i in a to b` counts from `a` to `b`, and includes `b`.**

The general form is:

```text
iterate name in a to b [step n]
    body
```

- `a`, `b` and `n` must be integers. A `number` start or end is `SEM001` "The start of a range must be an integer, not number"; an `any` bound is `SEM023`.
- Without `step`, the count goes up by 1: `1 to 10` gives 1, 2, …, 10. `5 to 1` without a step runs zero times.
- `step n` sets how much the count changes each pass. A negative step counts down. A step whose sign points away from `b` (`1 to 5 step -1`) runs zero times.
- The count stops at the last value that does not pass `b`. With `10 to 1 step -2`, the last value is 2; with `1 to 10 step 4`, it is 9.
- The bounds and the step can be any integer expressions: `n - 2 to n * 2 step n - 1`.
- `step` is a keyword only inside an `iterate` range; elsewhere it is an ordinary name. `integer step = 2` followed by `iterate i in 0 to 6 step step` works.
- There is no `inclusive` word: `1 to 7 inclusive` is `SYN001` "`inclusive` is not part of a range: a range always includes its end".
- The start, the end and the step are worked out once, before the first pass. Changing a variable used in them inside the body changes nothing.
- The loop name is read-only in the body (`SCOPE007`), so the count is set by the header alone.
- A step of 0 would never reach the end. A literal `step 0` (or `step -0`) is `SEM004` "A range step cannot be 0: the loop would never reach its end"; a step that is 0 when the loop starts stops the program with "range step is 0".

> **Decided:** ranges count integers only, their bounds and step are worked out once, and a step of 0 is `SEM004` when written and stops the program when computed (decision 02 Group 1, CF-02, CF-04, CF-05, CF-07).

```clean
iterate i in 1 to 10
    print(i)                 // prints: 1, 2, 3, …, 10, one per line

iterate k in 10 to 1 step -2
    print(k)                 // prints: 10, 8, 6, 4, 2, one per line

iterate idx in 0 to 100 step 5
    print(idx)               // prints: 0, 5, 10, …, 100, one per line

iterate j in 1 to 7 step 3
    print(j)                 // prints: 1, 4, 7
```

### While Loop

**`while condition` repeats its block for as long as the condition is true.**

Use it when you don't know in advance how many passes are needed.

- The condition must evaluate to a boolean value. Any other type is `SEM001` "A condition must be true or false; this `while` condition is <type>".
- The condition is checked before every pass, with the current values of its variables. When it is false the first time, the block never runs.
- The body is indented one level deeper than the `while` keyword.
- The loop never ends if the condition never becomes false. Make sure the body changes what the condition tests.
- A function whose body ends in `while true` with no `break` for that loop counts as ending properly for the missing-return check (`FUNC004`).

**Syntax:**
```text
while condition
    body                // executed while condition is true
```

**Examples:**

```clean
// Counter loop
integer count = 0
while count < 5
    print(count.toString())    // prints: 0, 1, 2, 3, 4, one per line
    count = count + 1

// Loop with a boolean flag
boolean running = true
integer iterations = 0
while running
    iterations = iterations + 1
    if iterations >= 3
        running = false
// Stops after 3 iterations
```

### Break

**`break` leaves the loop at once; the program continues after the loop.**

It works in `iterate` and `while` loops, and only there. In nested loops it leaves only the innermost one. A `break` outside a loop is `SEM027` "`break` is outside a loop". It can end an `onError:` block that sits inside a loop; an `onError:` block outside any loop cannot use it (`SEM027`).

```clean
iterate name in names
    if name == "stop"
        break
    print(name)              // prints: the names before "stop", one per line
```

```clean
start:
    break                    // fails: SEM027
```

### Continue

**`continue` skips the rest of the block and goes on to the next pass of the loop.**

It works in `iterate` and `while` loops, and only there: a `continue` outside a loop is `SEM027` "`continue` is outside a loop", like `break`. Like `break`, it can end an `onError:` block inside a loop.

```clean
iterate i in 1 to 10
    if i % 2 == 0
        continue
    print(i)                 // prints: 1, 3, 5, 7, 9, one per line
```

```clean
start:
    list<string> texts = ["1", "x", "3"]
    iterate s in texts
        integer n = s.toInteger() onError:
            print("bad")
            continue
        print(n)             // prints: 1, bad, 3, one per line
```

Both in one loop: `continue` skips a zero, and `break` stops at the first negative number.

```clean
start:
    list<integer> items = [3, 0, -1, 5]
    iterate item in items
        if item == 0
            continue
        if item < 0
            break
        print(item)          // prints: 3
```
