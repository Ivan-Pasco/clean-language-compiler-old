# Testing

**Status:** Old toolchain (compiler 0.33.235)
**Mirrors:** new specs language/testing.md (working specs copied 2026-12-04)
**Audience:** Clean programmers writing tests for their code, and maintainers of the old compiler
**Scope:** The `tests:` block, its one-line and body test forms, the `error(...)` expected value, and running tests with `cln test`
**Related:** [Error Handling](errors.md), [Old spec §12 Testing (archived)](../archive/specification-1.0/12-testing.md), [Grammar §6.14 Tests Block](../../spec/grammar/grammar.ebnf)

**In short:** tests live in a `tests:` block of the source file they test. A one-line test compares an expression with its expected value by `==`; a body test runs statements and checks them with `assert`. `cln test <file or folder> [<filter>]` builds each file with its tests and runs them; a normal build leaves them out.

## Test Block Syntax

**Tests are written in a `tests:` block.** A test has one of two forms: the **one-line form**, an expression compared with its expected value by `==`, and the **body form**, a named block of statements with `assert` lines.

```clean
functions:
	integer add(integer a, integer b)
		return a + b
	integer square(integer x)
		return x * x

tests:
	// One-line form, named
	"adds numbers": add(2, 3) == 5
	"squares a number": square(4) == 16
	"detects empty string": "".isEmpty() == true

	// One-line form, anonymous (no description)
	"hi".toUpperCase() == "HI"
	math.abs(-42) == 42
	[1, 2, 3].length() == 3

	// Body form
	"a queue serves in order":
		list<integer> queue = [1, 2]
		queue.add(3)
		assert queue.length() == 3
		assert queue == [1, 2, 3]
```

## Test Syntax Rules

**A named one-line test is `"description": expression == expected`.**

- The description is a string literal, used as the test's label in the output.
- The colon (`:`) separates the description from the test expression.
- Two tests may have the same description; both run and both are printed.

**An anonymous one-line test is `expression == expected`.** It has no description; the expression itself serves as documentation, and the test as written is its name and its label in the output (`"hi".toUpperCase() == "HI"`).

**The outermost `==` splits the test expression from the expected value.** A one-line test is exactly one comparison: a line whose top-level operator is not `==` is `SYN002` ("A one-line test is `expression == expected`"), and the old form with a single `=` is `SYN002` ("A one-line test compares with `==`, not `=`"). A comparison inside the test expression goes in brackets: `(1 == 1) == true`, `(true and false) == false`.

**A body test is `"description":` followed by an indented body.**

- The body is ordinary statements — declarations, assignments, calls, `if`, `iterate` — plus `assert` lines.
- A body test always has a description. Use it when a test needs setup or checks several values.

**`assert expression` checks a boolean expression.** When it is `false`, the test fails at that line, reported as `assert <expression>` (with `: expected X, got Y` when the expression is an `==` comparison), and the rest of the body does not run. The test passes when the body reaches its end with every `assert` true. `assert` stands only in a test body; anywhere else it is `SYN002`.

**`assert expression == error("message")` expects a failure.** It holds when the expression fails with exactly that message, and the body goes on; it fails the test when the expression fails with another message or does not fail.

> **Decided:** `==` in one-line tests, the body form with `assert` lines, and `assert x == error("m")` for expected failures in a body (decisions TST-01, TST-02, TST-10).

**There are no endpoint tests.** The old form `test "name"` followed by a request line (`GET "/api/health"`) and response checks (`status = 200`) was parsed but never run; it is `SYN002` ("Endpoint tests were removed: they never ran. Test the handler's logic in a body test, or delete this test").

> **Decided:** the endpoint-test syntax was removed (decision TST-07).

**The test expression can be any valid Clean expression.** For example: a function call `add(2, 3)`, a method call `"".isEmpty()`, a compound expression `(x + y) * 2`, or object creation with a method chain `Point(3, 4).distanceFromOrigin()`.

**The right side of `==` is the expected result.** It is any expression whose type can be compared with the test expression's type by `==`, including a function call (`add(2, 3) == add(1, 4)`) or arithmetic (`add(2, 3) == 2 + 3`). The test passes when the two sides are equal by `==`. Comparing unrelated types is a compile error (`"abc".length() == "3"` → `SEM001: Cannot compare 'integer' == 'string'`).

- `number` values are compared exactly: `0.1 + 0.2 == 0.3` fails.
- Lists and pairs are compared item by item: `[1, 2] == [1, 2]` passes (decision 3.2).

**On the right side of a one-line test, `error("message")` expects a failure.** The test passes when the test expression **fails** with exactly that message ([Error Handling](errors.md)). It fails when the expression fails with another message, or does not fail at all. Everywhere else, `error(...)` raises a failure, even inside a comparison such as `s == error("a")`.

The example is in [Testing Functions with Error Handling](#testing-functions-with-error-handling).

**What a failure inside a test does.**

- A failure that `error("...")` on the right side does not expect fails that one test, reported as `(FAIL: error "<message>")`; the next tests still run.
- A trap (for example `!` on `none`, a contract that is false, an index out of range or an integer division by zero) fails that one test, reported as `(FAIL: stopped: <reason>)`; the next tests still run and the total line is printed. `cln test` exits with `1`.

> **Decided:** an unexpected failure or a trap fails only its own test; the runner moves on to the next one (decision TST-11).

## Test Execution

**`cln test` runs the tests of the files or folders it is given.** It builds each file as a test build and runs every test of its `tests:` block in order. A folder argument runs every `.cln` file in it, one after the other. `start:` does not run: a test depends only on what it calls.

```bash
# Run the tests of one file
cln test myprogram.cln

# Run the tests of every .cln file in a folder
cln test tests/

# Run only the tests whose name contains "square"
cln test myprogram.cln square
```

- A last argument that is neither a `.cln` file nor a folder is a name filter: only the tests whose name contains it run. A test's name is its description; an anonymous test's name is the test as written. When no test matches, the file reports `no tests match '<filter>'` and counts as passed.
- `cln test` with no file is an error: `no test files given. Usage: cln test <FILE.cln|DIR>... [<filter>]`.
- A file without tests reports `no tests found` and counts as passed.
- `cln test` exits with `0` when every test passes and `1` when any test fails or a file does not compile.

> **Not ported (class D):** the new `cln test` runs every test file of the project, one test component per file, on the `cli` host; the old `cln test` takes the files or folders to run. Gap TST-04.

**Tests are compiled only into test builds.** `cln compile`, `cln build` and `cln run` check the `tests:` block (its errors are reported) but leave it out of the `.wasm`. Only `cln test` builds a file with its tests, one exported function per test.

## Test Output Format

The runner prints one line per test, then a total:

```clean
start:
	print(add(1, 1))

functions:
	integer add(integer a, integer b)
		return a + b
	integer square(integer x)
		return x + x

tests:
	"adds numbers": add(2, 3) == 5
	"squares a number": square(4) == 16
	"hi".toUpperCase() == "HI"
	"a queue serves in order":
		list<integer> queue = [1, 2]
		queue.add(3)
		assert queue.length() == 3
```

```text
Running tests for myprogram.cln...

✅ adds numbers: add(2, 3) == 5 (PASS)
❌ squares a number: square(4) == 16 (FAIL: expected 16, got 8)
✅ "hi".toUpperCase() == "HI" (PASS)
✅ a queue serves in order (PASS)

Test Results: 3 passed, 1 failed, 4 total
```

- A named one-line test is shown as `description: test`, an anonymous one as the test as written, a body test by its description.
- A failed comparison shows the expected and the actual value: a string in quotes, a list or pairs as its JSON text, an absent value as `none`.
- A failed `error("m")` expectation shows `expected error "m", got error "other"` or `got no error`.
- Anything a tested function prints appears before its test's line.

## Advanced Testing Features

### Testing Functions with Error Handling

```clean
functions:
	integer safeDivide(integer a, integer b)
		if b == 0
			error("Division by zero")
		return a / b

tests:
	"normal division": safeDivide(10, 2) == 5
	"division by zero fails": safeDivide(10, 0) == error("Division by zero")
```

### Testing Object Methods

A test calls a method from outside the class, so the method must be under `public:`; calling a private method from a test is `SEM005`.

```clean
class Calculator
	integer value

	constructor(integer initialValue)
		value = initialValue

	functions:
		public:
			integer add(integer x)
				value = value + x
				return value

tests:
	"calculator addition": Calculator(10).add(5) == 15
	"calculator from a start value": Calculator(3).add(7) == 10
```

### Testing List and String Operations

```clean
tests:
	"list operations": [1, 2, 3].length() == 3
	"list contains": [1, 2, 3].contains(2) == true
	"string operations": "hello".toUpperCase() == "HELLO"
	"string indexing": "world".indexOf("r") == 2
```

## Best Practices

**Give complex tests descriptive names.**

```clean
functions:
	number calculateCompoundInterest(number principal, number rate, integer years)
		number amount = principal
		iterate i in 1 to years
			amount = amount * (1.0 + rate)
		return amount

tests:
	"calculates compound interest correctly": calculateCompoundInterest(1000.0, 0.05, 2) == 1102.5
```

**Test edge cases and boundary conditions.**

```clean
functions:
	integer factorial(integer n)
		if n <= 1
			return 1
		return n * factorial(n - 1)

tests:
	"handles empty text": "".length() == 0
	"handles single character": "a".toUpperCase() == "A"
	"handles zero input": factorial(0) == 1
```

**Group related tests, with a comment over each group.**

```clean
functions:
	integer add(integer a, integer b)
		return a + b
	integer subtract(integer a, integer b)
		return a - b

tests:
	// Basic arithmetic
	"addition": add(2, 3) == 5
	"subtraction": subtract(5, 2) == 3

	// String operations
	"uppercase conversion": "hello".toUpperCase() == "HELLO"
	"lowercase conversion": "WORLD".toLowerCase() == "world"
```

**Test both success and failure cases.**

```clean
functions:
	string processInput(string n)
		if n == ""
			error("Input cannot be empty")
		return "processed: " + n

tests:
	"valid input": processInput("valid") == "processed: valid"
	"invalid input": processInput("") == error("Input cannot be empty")
```

## Conformance Testing for Standard-Library Parsers

Not available in the old toolchain as a documented policy. The old compiler's own test suite lives in `clean-language-compiler/tests/` and is not part of the language.

> **Not ported (class D):** the new design points to a conformance strategy for standard-library parsers in its standard-library doc (run by `cln verify`); that is compiler test policy tied to `cln verify`. Gap TST-13.
