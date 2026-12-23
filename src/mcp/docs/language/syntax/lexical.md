# Lexical Structure

**Status:** Old toolchain (compiler 0.33.198)
**Mirrors:** new specs language/syntax/lexical.md (working specs copied 2026-12-04)
**Audience:** Clean developers, compiler maintainers.
**Scope:** The characters and words of Clean source: comments, tab indentation, identifiers, keywords, reserved names and literals.
**Related:** [Language Specification 1.0 — Lexical Structure (archived)](../../archive/specification-1.0/03-lexical-structure.md), [grammar.ebnf §1](../../../spec/grammar/grammar.ebnf), gap report [`convergence/gaps/lexical.md`](../../../convergence/gaps/lexical.md).

**In short:** Clean source is indented with tabs and never with braces. Names start with a letter or `_`. Some words are reserved everywhere, a larger set has meaning only in one position, and literals cover numbers, strings, booleans, `none`, lists and matrices. There are no duration literals.

## Comments

```clean
// Single line comment

/*
   Multi-line
   comment
*/
```

- A block comment may sit inside a line: `integer x = 5 /* inline */`.
- Block comments do not nest: `/* a /* b */ c */` ends at the first `*/`, and the rest is code.
- A block comment that is never closed is `SYN004`.

## Whitespace and Indentation

Clean Language uses **tab-based indentation** for code structure:

- **Indentation**: Uses tabs only. Each tab represents one block level
- **Spaces**: May be used within expressions for alignment and formatting, but not for indentation
- **Block Structure**: Indentation defines code blocks (no braces `{}`)
- **Whitespace**: Includes spaces, tabs, carriage returns, and newlines (`\r\n` line ends work)

**Example** (`⇥` marks one tab character):
```clean
start:
⇥integer x = 5    // one tab: first level
⇥if x > 0
⇥⇥print("positive")    // two tabs: second level
⇥else
⇥⇥print("zero or negative")
```

**Indentation Rules:**
- A line that starts a statement or a block and is indented with spaces, or with a space after its tabs, is `SYN003` ("Indentation must use tabs only, not spaces"). Lines inside an open bracket are the one exception (below).
- **A block is exactly one tab deeper than the line that opens it.** A deeper line is `SYN003`: "This line is 3 tabs deep: a block is one tab deeper than the line that opens it (2 tabs)".
- **Lines inside an open bracket are free.** A line that continues an expression inside an open `(`, `[` or `{` may be indented with any mix of tabs and spaces, for example to line up arguments (decision 8.2; see [Multi-Line Expressions](expressions.md#multi-line-expressions)).
- The text of a plugin block body (for example an `html:` block) belongs to the plugin and is not checked.
- Spaces within expressions are permitted for readability:
  ```clean
  integer value  = 3 + 4                    // Spaces for alignment
  print(math.max(value,  2))                // Spaces between arguments
  ```

**How the documentation shows tabs.** Every other example in these specifications displays each tab as four spaces. The source those examples stand for is indented with one tab per level.

## Identifiers

Identifiers must:
- Start with a letter (`A-Z`, `a-z`)
- Contain only letters, digits, and underscores
- Follow camelCase conventions (e.g. `myVariable`, `calculateSum`) — a convention only; the compiler does not check case

**Valid Examples:**
```text
x
count
myVariable
value1
calculateSum
```

**Invalid Examples:**
```text
1value      // Cannot start with digit (SYN002 "Expected variable name after type")
my-var      // Hyphens not allowed (read as my - var, SYN002)
$name       // Special characters not allowed (SYN001 "Invalid character '$'")
_count      // Cannot start with `_` (SYN001 "`_count` is not a valid name: a name starts with a letter")
café        // Names use ASCII letters only (SYN001 "Invalid character 'é'")
```

Plugin code may still call the built-in bridge functions whose names start with `_` (`_db_query(...)`), declare them in an `external:` block, and the code a plugin generates may use `_` names; a program cannot declare one.

> **Decided:** names start with a letter; `cln migrate` renames `_count` to `count` (decision 2.6).

## Keywords

Reserved keywords. A reserved keyword is never a variable, parameter, function or class name (`SYN009` "`after` is reserved and cannot be used as a name"); a class member may be named with one (see [Keywords as member names](#keywords-as-member-names)).

```text
after       always      and         any         assert      background
base        before      break       can         class       compiletime
constant    constructor continue    default     else        error
fails       false       function    functions   handles     host
if          import      in          is          isnt        iterate
later       libraries   namespace   none        not         onError
or          print       public      reset       return      spec
start       state       tests       to          true        watch
while       with
```

Several of them still name the old toolchain's constructs at the start of a line (`state:`, `watch count:`, `reset state`, `error("...")`, `spec "..."`, `before:` / `after:`); `after`, `any`, `base`, `compiletime`, `fails`, `handles`, `host`, `libraries`, `namespace` and `with` are reserved for constructs of the new toolchain. The words that were keywords before decision 2.7 still give the parser's `SYN001` ("Expected variable name after type") when used as a name.

The old toolchain also reserves `ensure`, `from` and `require`, which its `require`/`ensure` contracts use; they leave with those forms in later Phase 4 slices. `plugins` stays reserved so that a leftover `plugins:` block is reported as `SYN002` "`plugins:` was removed: write `libraries: server` as the first section" (decision 2.2).

> **Decided:** the new reserved words are reserved now, including the ones for features the old toolchain lacks; `cln migrate` renames a name spelled like one to `<word>Value` (`assert` → `check`) (decision 2.7).

### Contextual Keywords

**A contextual keyword has meaning only at the start of its own construct** (`iterate i in 1 to 9 step 2`, `test "name"`, `description "..."` at the top of a function body, `computed:`, `source:`). Anywhere else each is an ordinary name, usable for a variable, parameter or field:

```text
block       computed    description interface   requires    source
step        version     worlds
```

```clean
start:
	string description = ""
	integer step = 2
	iterate i in 1 to 5 step step
		print(i)
```

A state variable name must be an ordinary identifier, not a contextual keyword.

The old toolchain has no `host interface` or `handles block` construct, so `block`, `interface`, `requires`, `version` and `worlds` start nothing yet; they stay ordinary names everywhere. `test` is the word of an old-only construct (see [file structure](file-structure.md)) and an ordinary name elsewhere; `build`, `screen`, `intent` and `rules` start only removed forms, which the compiler reports with their new spelling.

### Reserved Names

The core type names and the built-in module names are not keywords, but they are reserved the same way: none is a variable, parameter, function or class name (`SYN009`), so `list.range(1, 10)` and `math.sqrt(x)` always mean the built-in.

```text
boolean     bytes       datetime    duration    file        http
input       integer     json        list        math        matrix
number      pairs       string      time        void
```

> **Decided:** type and module names are reserved as names; `cln migrate` renames `string list = ""` to `string listValue = ""` (decision 2.12).

#### Keywords as member names

**After a dot every word is a member name**, keywords and reserved names included: `auth.can("x")`, `counter.start()`, `result.error`, `c.compiletime()`, `input.integer()`.

**A class field or method may be named with a keyword**, except the value and operator words `true false none not and or is isnt default onError if base` (`SYN009` "`base` is reserved and cannot be used as a member name"). Inside the class the member is used by its plain name, outside after a dot:

```clean
start:
	Job job = Job("late")
	print(job.error)

class Job
	public:
		string error
		integer start

	constructor(string e)
		error = e
		start = 1
```

A word that only starts or joins a statement (`return`, `while`, `iterate`, `else`, ...) may name a member, but inside the class such a member is reached only after a dot of another value of the class.

> **Decided:** any word after a dot (decision 2.8, batch 1); keyword-named members except the value and operator words (decision 2.12, batch 2).

### Reserved Keywords (not yet used)

The following identifiers are **reserved** with no meaning, so that giving them one later does not break existing code:

```text
for        returns    this       unit
```

- `for` — reserved as an alternate loop keyword. Loops use `iterate`; writing `for` is `SYN002`.
- `this` — Clean has no `this`: inside a class, fields and methods are reached by their plain names. Writing `this` is `SYN002`.
- `returns` — reserved with no use.
- `unit` — reserved for a possible unit / void marker type; as a name it is `SYN009`.

`function` is reserved too: functions are declared in a `functions:` block; `function name(...)` is `SYN002`.

> **Not ported (class D):** `function` is an active keyword in the new spec, used only by the library declarations `compiletime function` and `host function`, which need the new library architecture (gaps FUN-15, FS-08). In old it stays reserved, so it cannot be a name in either. Gap LEX-07.

## Literals

### Numeric Literals

**Integers:**
```clean
42          // Decimal
-17         // Negative decimal
0xff        // Hexadecimal (0XFF also works)
0b1010      // Binary
0o777       // Octal
```

**Floating-Point:**
```clean
3.14        // Standard decimal
.5          // Leading zero optional
6.02e23     // Scientific notation
-2.5        // Negative number
```

- A literal with an exponent is a `number`, even without a dot: `1e3` is `number`, and `integer z = 1e3` is `SEM001`.
- An integer literal must fit in 64 bits; `99999999999999999999` is `SYN005`. A literal with a base prefix (`0x`, `0b`, `0o`) may go up to 2^64 - 1 (`0xFFFFFFFFFFFFFFFF` is 18446744073709551615, for an `integer:64u`).
- A number literal must fit in a 64-bit `number` (up to about 1.8e308); `1.5e400` is `SYN005` ("Number literal '1.5e400' is too large", decision 8.1). A tiny literal such as `1e-400` rounds to `0.0` and is valid.
- There is no digit separator: `1_000` is `1` followed by the name `_000` (`SYN002`).
- A bad base prefix such as `0xg` lexes as `0` followed by the name `xg` (`SYN002`).

### Duration Literals

Not available in the old toolchain. There is no `duration` type (`duration d = 5` is `SEM009` "Undefined type 'duration'"), and `500ms` or `2s` is a number followed by a name, which is `SYN002`. The words `ms`, `s`, `min`, `h` and `d` are ordinary names: `integer min = 0` is valid.

> **Not ported (class D):** The new spec has duration literals (`500ms`, `2s`, `5min`, `1h`, `1d`), the `duration` type and `SYN010`; they need the new time library (batch 1, Group 3). Gap LEX-10.

### String Literals

Strings are written in double quotes only; `'hi'` is `SYN001`. A string ends on its own line: a raw newline inside quotes is `SYN004`.

**Basic Strings:**
```clean
"Hello, World!"
"Line 1\nLine 2"
""          // Empty string
```

**Escape Sequences:**

String literals support these escape sequences:

| Sequence | Result | Example |
|----------|--------|---------|
| `\"` | Double quote | `"say \"hi\""` → `say "hi"` |
| `\\` | Backslash | `"path\\file"` → `path\file` |
| `\n` | Newline | `"line1\nline2"` → two lines |
| `\t` | Tab | `"col1\tcol2"` → tab-separated |
| `\r` | Carriage return | `"text\r"` → with CR |
| `\{` | Literal left brace | `"\{not interpolation\}"` → `{not interpolation}` |
| `\}` | Literal right brace | `"\{literal\}"` → `{literal}` |
| `\0` | Null character | `"text\0"` → null-terminated |

Any other backslash pair is kept as written, with no error: `"x\qy"` is the text `x\qy`.

**String Interpolation:**
```clean
string name = "World"
string greeting = "Hello, {name}!"     // result: "Hello, World!"

// Property access
User user = User("Alice", 25)
string message = "User {user.name} is {user.age} years old"
```

**Interpolation vs Literal Braces:**

A placeholder holds a name or a field path only (`{count}`, `{user.name}`). A call, an operator or an index is `SYN011`: put the value in a variable first (decision 2.5).

```clean
start:
	list<string> messages = ["hi", "bye"]
	integer count = messages.length()
	print("You have {count} messages")                 // You have 2 messages
```

Every `{` in text opens a placeholder (decision 1.8). Only these are text:
- `"\{literal\}"` → produces `{literal}`; write `\{` and `\}` for every brace that is text
- `"{\"literal\"}"` → braces starting with an escaped quote are text (produces `{"literal"}`); JSON text such as `"{\"name\": \"Ana\"}"` stays as it is

A `{` that does not open a valid placeholder (`"{ }"`, `"{a,b}"`, `"color: { family: Inter }"`) is `SYN011`. `cln migrate` escapes such braces (rule `literal-brace`).

### Boolean Literals
```clean
true
false
```

### None Literal

The `none` value represents the absence of a value. It is distinct from `0`, `false`, or empty string `""`. There is no `null`: it is `SYN002` and `cln migrate` rewrites it to `none` (decision 1.6).

```clean
none        // The none value
```

**None Semantics:**
- `none` is accepted only where an optional type (`T?`) or `any` is expected; `string s = none` is `SEM001` ("a plain string is never none")
- Test for absence with `is none` and `isnt none` (`is not` is `SYN002`; `== none` / `!= none` is `SEM004`); inside the branch where `x isnt none` holds, `x` is a plain `T` (decisions 1.3, 1.4)
- Use the `default` operator to provide fallback values for none: `nick default "anon"`
- Use the `!` operator to assert a value is not none: `string n = nick!`

### List Literals
```clean
[1, 2, 3, 4]           // Integer list
["a", "b", "c"]        // String list
[]                     // Empty list
[true, false, true]    // Boolean list
```

An empty `[]` takes its type from the place it goes: `list<string> names = []`. Where no type is expected, as in `[].length()`, it is `SEM026` ("this literal needs a declared type").

### Matrix Literals

A list of lists is a matrix where a `matrix<T>` is expected:

```clean
matrix<integer> small = [[1, 2], [3, 4]]                     // 2x2 matrix
matrix<integer> square = [[1, 2, 3], [4, 5, 6], [7, 8, 9]]   // 3x3 matrix
```

`matrix<integer> empty = [[]]` is an empty matrix: one row with no items (`empty.rows()` is 1, `empty.cols()` is 0). `matrix<integer> empty = []` (no rows) also compiles. The rows of a matrix literal have one length; `[[1, 2], [3]]` is `SEM001`.
