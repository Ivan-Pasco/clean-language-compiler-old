# Standard Library

**Status:** Old toolchain (compiler 0.33.204)
**Mirrors:** new specs language/stdlib/core.md (working specs copied 2026-12-04)
**Audience:** Clean developers, compiler and standard-library maintainers.
**Scope:** The built-in modules — `math`, `string`, `list`, matrices, `file`, `env`, `process`, `http`, `time`, `input`, `json` — and how the JSON parser is tested.
**Related:** [Method-Style Syntax](../syntax/method-syntax.md), [Modules](../modules.md), [Type System](../types/type-system.md), [Error Handling](../errors.md).

**In short:** the standard library is the set of built-in modules every program can use without a plugin. An operation on one value is usually a method on it, such as `text.trim()`; an operation with no single owner is a namespace call, such as `math.sqrt(x)`. Every operation has one name and one calling style; a second spelling (a namespace copy such as `string.length(t)`, an alias such as `.push()` or `.size()`) is `FUNC001` with a message that names the one form.

All examples use tab indentation, which the old compiler requires. They were compiled with the old `cln` and run with the old `clean-server`.

**Every standard-library module follows these rules:**

- Method calls require parentheses; the math constants are values without them: `math.pi`.
- Use type parameters for generic operations (`list.fill(3, "x")` is a `list<string>`), and `any` only for values whose type is known when the program runs (`json.textToData` returns `any`) ([The `any` type](../types/type-system.md#the-any-type)).

## Math Module

**Basic arithmetic uses operators; advanced mathematics uses `math.` functions.**

**Basic Arithmetic - Use Operators:**
- Addition: `a + b`
- Subtraction: `a - b`
- Multiplication: `a * b`
- Division: `a / b`
- Exponentiation: `a ^ b`

There is no `math.pow`: `math.pow(a, b)` is `FUNC001` "`math.pow(a, b)` was removed: write `a ^ b`".

> **Decided:** powers use `^` only (decision MTH-04, gap STD-05).

**Advanced Mathematics - Use Functions:**

**Available functions:**

| Function | Returns | Description |
|----------|---------|-------------|
| `math.sqrt(x)` | number | Square root; a negative argument gives `NaN` |
| `math.abs(x)` | integer or number | Absolute value: an `integer` argument gives an `integer`, a `number` argument gives a `number`. The smallest `integer` is an `integer overflow`, which stops the program |
| `math.max(a, b)` | integer or number | Larger of two values; two `integer` arguments give an `integer` |
| `math.min(a, b)` | integer or number | Smaller of two values; two `integer` arguments give an `integer` |
| `math.floor(x)` | number | Round down to nearest integer |
| `math.ceil(x)` | number | Round up to nearest integer |
| `math.round(x)` | number | Round to nearest integer; halves go away from zero (`2.5` → `3`, `-2.5` → `-3`) |
| `math.trunc(x)` | number | Remove decimal part |
| `math.sign(x)` | number | Returns -1, 0, or 1 |
| `math.sin(x)` | number | Sine (radians) |
| `math.cos(x)` | number | Cosine (radians) |
| `math.tan(x)` | number | Tangent (radians) |
| `math.asin(x)` | number | Arc sine |
| `math.acos(x)` | number | Arc cosine |
| `math.atan(x)` | number | Arc tangent |
| `math.atan2(y, x)` | number | Two-argument arc tangent |
| `math.ln(x)` | number | Natural logarithm (base e) |
| `math.log10(x)` | number | Base-10 logarithm |
| `math.log2(x)` | number | Base-2 logarithm |
| `math.exp(x)` | number | e raised to the power of x |
| `math.exp2(x)` | number | 2 raised to the power of x |
| `math.sinh(x)` | number | Hyperbolic sine |
| `math.cosh(x)` | number | Hyperbolic cosine |
| `math.tanh(x)` | number | Hyperbolic tangent |
| `math.pi` | number | π ≈ 3.14159 (constant, no parentheses) |
| `math.e` | number | Euler's number ≈ 2.71828 (constant, no parentheses) |
| `math.tau` | number | τ = 2π ≈ 6.28318 (constant, no parentheses) |
| `math.random()` | number | A random number from 0 up to (not including) 1, read from the host's random source |

> **Decided:** the constants are values: `math.pi()` is `SYN002` "`math.pi` is a value: write `math.pi`, without `()`" (decision STD-01).

> **Decided:** `math.max` and `math.min` keep the argument type: two `integer` arguments give an `integer` (`integer m = math.max(3, 7)` is 7), like `math.abs` (batch 3 Group 1, STD-02: Old).

> **Decided:** `math.random()` stays: programs need randomness and there is no other way to get it (decision 3.6).

> **Decided:** the natural logarithm has one name, `math.ln(x)`; `math.log(x)` is `FUNC001` (decision STD-04).

**Examples:**

```clean
start:
	// Basic calculations: operators for basic math, math.* for advanced operations
	number result = 5.0 + 3.0
	number maximum = math.max(10.5, 7.2)    // result: 10.5

	// Geometry: circle area (constants are calls with parentheses)
	number radius = 5.0
	number area = math.pi * (radius ^ 2.0)

	// Trigonometry
	number angle = math.pi / 4.0
	number opposite = 10.0 * math.sin(angle)
	number adjacent = 10.0 * math.cos(angle)

	// Rounding numbers for display
	number price = 19.99567
	number rounded = math.round(price)      // result: 20.0
	number floored = math.floor(price)      // result: 19.0

	// Logarithms
	number growth = math.exp(0.05)
	number halfLife = math.log2(100.0)

	// Pythagorean distance
	number dx = 3.0
	number dy = 4.0
	number distance = math.sqrt((dx ^ 2.0) + (dy ^ 2.0))   // result: 5.0

	// abs, max and min keep the argument type
	number numberAbs = math.abs(-5.7)       // result: 5.7
	integer intAbs = math.abs(-42)          // result: 42
	integer larger = math.max(3, 7)         // result: 7
```

## String Module

The string module works on text values.

### Characters

**A character is one Unicode code point.** Text is stored as UTF-8, but every string operation counts characters, not bytes: `"héllo".length()` is 5 and `"héllo".charAt(1)` is `"é"`. The same unit is used by `length()`, `charAt()`, `charCodeAt()` (which gives the code point), `substring()`, `indexOf()` and `lastIndexOf()` (their positions and the `from` argument), `padStart()` and `padEnd()` (the width and the pad's characters), `split("")` (one element per character), `iterate ch in text` ([Control Flow](../syntax/control-flow.md#iterate-loop-for-each)) and `string.fromCharCode(code)`. Only `encodeUrl()` works on the UTF-8 bytes. Plugin builds (`cln compile --target=plugin`) count the same way. Asking for positions one after another (a scan with `charAt(i)` or `charCodeAt(i)`) takes linear time in total, for ASCII and non-ASCII text alike.

**A position outside the text stops the program.** `charAt(i)` and `charCodeAt(i)` need `0 <= i < length()`; `substring(start, end)` needs `0 <= start <= end <= length()`. Anything else is the trap RUN022, which `onError` never sees: "index 9 is outside a text of length 3", or "substring end 1 is before its start 2" when the end comes before the start. Nothing is clamped.

**Method-style calls (act on a string value):**

| Call | Returns | Description |
|------|---------|-------------|
| `text.length()` | integer | Number of characters of the text |
| `text.toUpperCase()` | string | All letters uppercase |
| `text.toLowerCase()` | string | All letters lowercase |
| `text.trim()` | string | Remove leading/trailing whitespace |
| `text.trimStart()` | string | Remove leading whitespace only |
| `text.trimEnd()` | string | Remove trailing whitespace only |
| `text.contains(search)` | boolean | Returns true if search string is found |
| `text.indexOf(search)` | integer | First position of search, or -1 |
| `text.lastIndexOf(search)` | integer | Last position of search, or -1 |
| `text.startsWith(prefix)` | boolean | True if text begins with prefix |
| `text.endsWith(suffix)` | boolean | True if text ends with suffix |
| `text.replace(old, new)` | string | Replace all occurrences of old with new |
| `text.split(delimiter)` | list\<string\> | Split into a list on the delimiter; `split("")` gives one element per character |
| `text.charAt(index)` | string | Character at position (0-based); a position outside the text stops the program (RUN022) |
| `text.charCodeAt(index)` | integer | Code point of the character at position; a position outside the text stops the program (RUN022) |
| `text.isEmpty()` | boolean | True if length is zero |
| `text.isBlank()` | boolean | True if empty or only whitespace |
| `text.padStart(length, pad)` | string | Pad beginning to reach length (a longer `pad` is cut to fit) |
| `text.padEnd(length, pad)` | string | Pad end to reach length |
| `text.substring(start, end)` | string | The characters from `start` up to (not including) `end`; needs `0 <= start <= end <= length()`, otherwise the program stops (RUN022) |
| `text.encodeUrl()` | string | The text percent-encoded for a URL part (RFC 3986): every byte outside `A-Z a-z 0-9 - . _ ~` becomes `%XX` (`"a b&c".encodeUrl()` is `"a%20b%26c"`) |
| `text.decodeUrl()` | string | The `%XX` escapes (and `+` as a space) turned back into text |
| `text.matches(pattern)` | boolean | True if the whole text matches the named pattern; `pattern` must be a string literal naming a pattern of the one pattern list ([Pattern Names](#pattern-names)), otherwise SEM010 |

**Namespace call:** `string.fromCharCode(code)` gives the one-character text for a code point (written as UTF-8): `string.fromCharCode(233)` is `"é"`. A code below 0, above 1114111, or from 55296 to 57343 stops the program: "character code 55296 is not a Unicode character: character codes are 0 to 1114111, without 55296 to 57343".

> **Decided:** a position outside the text stops the program for `charAt`, `charCodeAt` and `substring`, with no clamping (decision 02 2.1, gap STD-12).

There is no `text.repeat(count)`, no `text.isNotEmpty()` (write `not text.isEmpty()`) and no start position on `indexOf` / `lastIndexOf`: search the rest of the text, `text.substring(from, text.length()).indexOf(search)` (the position found counts from `from`). Each is `FUNC001`; `cln migrate` rewrites a `repeat` or a search from a position into a call of a small function it adds to the file (`repeatText`, `indexFrom`, `lastIndexFrom`). A string method has no namespace copy (`string.length(t)` is `FUNC001`), and there is no `string.concat`, `string.join`, `.replaceAll()` or `.size()`.

> **Decided:** no `repeat`, no start position on `indexOf` (decision 3.6); no `isNotEmpty()` (STD-09); one name and one calling style per operation (MTH-01, MTH-05, MTH-06).

### Pattern Names

A pattern is a named shape that a whole text must match. The name must be a string literal; an unknown name is a compile error (SEM010) that lists the valid names. The same list is used everywhere a pattern is named: `text.matches("email")` and a validator `match: "email"` rule (an unknown name there is VAL003). There are no wildcard or regular-expression patterns, and no pattern libraries. Patterns are checked by the program itself (no host function), ASCII only.

| Name | Matches |
|------|---------|
| `"email"` | A local part (1 to 64 of `A-Z a-z 0-9 ! # $ % & ' * + / = ? ^ _ \` { \| } ~ - .`, no dot first, last or twice in a row), `@`, and a domain; at most 254 characters |
| `"url"` | `http://` or `https://`, a host (`localhost`, an IPv4 address or a domain), an optional port `:0` to `:65535`, then nothing or `/`, `?` or `#` followed by visible characters (no spaces) |
| `"uuid"` | 8-4-4-4-12 hexadecimal digits, version digit 1 to 5, variant digit `8`, `9`, `a` or `b` |
| `"slug"` | Lowercase letters and digits in parts joined by single hyphens (no hyphen first, last or twice in a row) |
| `"phone"` | An optional `+`, then 7 to 15 digits; single spaces, hyphens or dots may separate digit groups, and one `( )` pair may hold a group; no letters |
| `"date"` | `YYYY-MM-DD`, month `01` to `12`, a day that exists in that month (29 February only in a leap year) |
| `"time"` | `HH:MM` or `HH:MM:SS`, hours `00` to `23`, minutes and seconds `00` to `59` |
| `"integer"` | An optional `+` or `-` and one or more digits |
| `"number"` | An optional `+` or `-`, digits, and optionally `.` followed by digits (no exponent) |
| `"alpha"` | One or more letters |
| `"alphanumeric"` | One or more letters or digits |
| `"numeric"` | One or more digits (no sign) |
| `"ipv4"` | Four numbers `0` to `255` joined by dots, without leading zeros |
| `"hexColor"` | `#` followed by 3 or 6 hexadecimal digits |

A domain is two or more labels joined by dots; a label is 1 to 63 letters, digits or hyphens and does not start or end with a hyphen; the last label is two or more letters; at most 253 characters.

> **Decided:** one strict pattern list for every place a pattern is named (decisions STD-14, STD-15). Old keeps `"numeric"`, which the validator already had; it has no pattern libraries (gap STD-16, not ported).

**Joining strings.** Strings join with `+`. A list of strings joins with the method `words.join(sep)`.

**Examples:**

```clean
start:
	// Basic text processing
	string userInput = "  Hello World!  "
	string cleaned = userInput.trim()                  // result: "Hello World!"
	integer length = cleaned.length()                  // result: 12

	// Case normalization for comparisons
	string email1 = "USER@EXAMPLE.COM"
	string email2 = "user@example.com"
	boolean same = email1.toLowerCase() == email2.toLowerCase()   // result: true

	// Text searching and validation
	string filename = "document.pdf"
	boolean isPdf = filename.endsWith(".pdf")          // result: true
	integer dotPos = filename.lastIndexOf(".")         // result: 8

	// URL processing
	string url = "https://api.example.com/users"
	boolean isHttps = url.startsWith("https://")       // result: true
	boolean hasApi = url.contains("api")               // result: true

	// Text parsing and reconstruction
	string csvLine = "John,Doe,25,Engineer"
	list<string> fields = csvLine.split(",")
	string fullName = fields[0] + " " + fields[1]      // result: "John Doe"

	// Text replacement and cleaning
	string messyText = "Hello    World"
	string cleanedText = messyText.replace("    ", " ")   // result: "Hello World"

	// Formatting and padding
	string code = "42"
	string padded = code.padStart(5, "0")              // result: "00042"

	// Character-level operations
	string word = "Hello"
	string firstChar = word.charAt(0)                  // result: "H"
	integer charCode = word.charCodeAt(0)              // result: 72

	// Input validation
	string userField = "   "
	boolean isValid = not userField.isBlank()          // result: false

	boolean isEmail = "ada@example.com".matches("email")   // result: true
```

## List Module

The list module works on `list<T>` values.

**Reading and writing an element.** An element is read with `items[i]` and written with `items[i] = x`, counting from 0. An index outside `0 .. length() - 1` — for `items[i]`, `items[i] = x` and `remove(i)` — stops the program with `index <i> is outside a list of length <n>` (the trap RUN022); `onError` never sees it. `first()` and `last()` on an empty list stop the program.

> **Decided:** one way to read and write an element: `items.get(i)` / `items.set(i, x)` are `FUNC001` (decision TYP-07).

**Method-style calls (act on a list value):**

| Call | Returns | Description |
|------|---------|-------------|
| `items.length()` | integer | Number of elements |
| `items.add(item)` | void | Add item to the end |
| `items.remove(index)` | element type | Remove and return element at index |
| `items.remove()` | element type | `.line` / `.pile` lists only: remove and return the next item (front / top); an empty list stops with `RUN022` |
| `items.peek()` | element type | `.line` / `.pile` lists only: the next item, not removed |
| `items.removeLast()` | element type | Remove and return the last element |
| `items.insert(index, item)` | void | Insert item at position |
| `items.contains(item)` | boolean | True if item is in the list |
| `items.indexOf(item)` | integer | First position of item, or -1 |
| `items.lastIndexOf(item)` | integer | Last position of item, or -1 |
| `items.slice(start, end)` | list | New list with elements from start up to (not including) end |
| `items.reverse()` | list | New list in reverse order |
| `items.sort()` | list | New list sorted ascending |
| `items.isEmpty()` | boolean | True if length is zero |
| `words.join(sep)` | string | The strings of a `list<string>` joined with `sep` between each two |
| `items.first()` | element type | First element |
| `items.last()` | element type | Last element |

`remove()` and `peek()` without an index on a plain or `.unique` list are SEM022: write `removeLast()` / `last()` or `remove(0)` / `first()` ([List behaviors](../types/type-system.md)). `.get()`, `.set()`, `.push()`, `.pop()`, `.concat(other)` and `.isNotEmpty()` are `FUNC001` (decisions MTH-06, TYP-07, STD-09).

> **No higher-order list methods.** Clean has no lambdas or arrow functions, so there is no `map`, `filter`, `reduce` or `forEach`. Use an `iterate` loop instead.

**Joining lists.** Two lists of one element type join with `+` into a new list: `first + second`.

> **Decided:** `+` joins lists; `list.concat(a, b)` and `a.concat(b)` are removed (decision MTH-03).

**Namespace-style calls (utility functions on the `list` module):**

| Call | Returns | Description |
|------|---------|-------------|
| `list.range(start, end)` | list\<integer\> | Integers from start to end, both ends included; counts down when start > end |
| `list.fill(size, value)` | list\<T\> | New list of size filled with value (of type `T`) |

**Examples:**

```clean
start:
	// Basic list operations
	list<integer> numbers = [1, 2, 3]
	integer count = numbers.length()              // result: 3
	integer first = numbers[0]                    // result: 1
	numbers[1] = 99                               // numbers is now [1,99,3]

	// Building and modifying lists
	list<string> fruits = ["apple", "banana"]
	fruits.add("orange")
	string removed = fruits.remove(2)             // result: "orange"

	// Searching through data
	list<integer> scores = [85, 92, 78, 96, 88]
	boolean hasHighScore = scores.contains(96)    // result: true
	integer position = scores.indexOf(92)         // result: 1

	// Transformation with iterate loops, no callbacks
	list<integer> data = [1, 2, 3, 4, 5]
	list<integer> doubled = []
	iterate n in data
		doubled.add(n * 2)                        // doubled ends as [2,4,6,8,10]
	list<integer> evens = []
	iterate n in data
		if n % 2 == 0
			evens.add(n)                          // evens ends as [2,4]
	integer sum = 0
	iterate n in data
		sum = sum + n                             // sum ends as 15

	// Joining lists: +
	list<string> names1 = ["Alice", "Bob"]
	list<string> names2 = ["Charlie", "Diana"]
	list<string> allNames = names1 + names2
	list<string> reversed = allNames.reverse()   // result: ["Diana","Charlie","Bob","Alice"]

	// Sections of lists
	list<integer> bigList = [10, 20, 30, 40, 50]
	list<integer> middle = bigList.slice(1, 4)    // result: [20,30,40]

	// Joining text: words.join(sep)
	list<string> words = ["hello", "world", "from", "Clean"]
	string sentence = words.join(" ")       // result: "hello world from Clean"

	// Creating lists
	list<string> greetings = list.fill(3, "Hello")   // result: ["Hello","Hello","Hello"]
	list<integer> countdown = list.range(5, 1)       // result: [5,4,3,2,1]

	// Validation and utility
	boolean empty = names1.isEmpty()              // result: false
	string firstWord = words.first()              // result: "hello"
	string lastWord = words.last()                // result: "Clean"
```

## Matrices

A `matrix<T>` is a grid of rows of equal length, with `T` either `integer` or `number`. `A[i][j]` is the element in row `i`, column `j`, counting from 0.

| Operation | Returns | Description |
|-----------|---------|-------------|
| `A.rows()` | integer | Number of rows |
| `A.columns()` | integer | Number of columns |
| `A + B`, `A - B` | `matrix<T>` | Element by element; `A` and `B` have the same size and element type |
| `A * B` | `matrix<T>` | Matrix product; `A`'s columns equal `B`'s rows |
| `A * s` | `matrix<T>` | Every element multiplied by the number `s` |
| `A.transpose()` | `matrix<T>` | Rows become columns |
| `A.determinant()` | number | The determinant; `A` is square |
| `A.inverse()` | `matrix<number>` | The inverse; `A` is square |

> **Decided:** the column count is `A.columns()`; `A.cols()` is `FUNC001` (decision STD-20).

Matrix trouble is of two kinds:

- **Sizes that do not fit are a program bug and stop the program** (the trap RUN023; `onError` never sees it): `matrix sizes do not match`; the determinant or inverse of a matrix that is not square, `matrix is not square`; rows of different lengths, `matrix rows differ in length`.
- **A square matrix with no inverse** raises the catchable failure `matrix is singular`, which `onError` handles.

```clean
start:
	matrix<number> a = [[2.0, 1.0], [1.0, 3.0]]
	matrix<number> b = [[1.0, 0.0], [0.0, 1.0]]
	matrix<number> sum = a + b
	matrix<number> product = a * b
	number det = a.determinant()                // result: 5.0
	matrix<number> inv = a.inverse() onError:
		print("a has no inverse")
		return
```

## File Module

**The file module reads and writes files, only inside the folders the app names.** Calls go to host bridge imports (`file_read`, `file_write`, ...) that the old server implements (decision 05, compiler 0.33.248 and clean-server 1.9.152). `file.list`, `file.isFolder`, `file.makeFolder`, `file.copy` and `file.size` come from decision 06 (compiler 0.33.260, clean-server 1.9.154, clean-runner 0.2.16).

**Named folders.** Every path starts with a folder name: `file.read("uploads/cat.jpg")` reads `cat.jpg` in the folder named `uploads`. The package manifest lists the folders ([Modules](../modules.md#named-folders)); with no list, the app has one writable folder, `data`. A path cannot leave its folder: a `..` that climbs out, an absolute path, or a link that points outside is refused, and so is a write to a `read-only` folder. A literal path that names no folder is `BLD012`; a literal write to a read-only folder is `BLD013`. A path built at run time is checked when the call runs.

| Call | Returns | Description |
|------|---------|-------------|
| `file.read(path)` | string | Read entire file as a string; a missing or unreadable file raises `cannot read the file <path>: <reason>` |
| `file.lines(path)` | list\<string\> | Read file and return each line as a list element (no empty last element, `\r` dropped) |
| `file.readBytes(path)` | bytes | Read entire file as bytes; raises `cannot read the bytes of <path>: <reason>` |
| `file.write(path, content)` | nothing | Write content to file (creates if missing, replaces if existing); raises `cannot write the file <path>: <reason>` on failure |
| `file.writeBytes(path, data)` | nothing | Write bytes to file, replacing it in one step; raises `cannot write the bytes of <path>: <reason>` |
| `file.append(path, content)` | nothing | Append content to end of file (creates if missing); raises `cannot append to the file <path>: <reason>` on failure |
| `file.exists(path)` | boolean | True if a file exists at path; a path outside the named folders raises `cannot check the file <path>: <reason>` |
| `file.delete(path)` | nothing | Delete a file; deleting a file that is not there does nothing; raises `cannot delete the file <path>: <reason>` when the file is there and cannot be deleted |
| `file.list(path)` | list\<string\> | Names of the files and folders in a folder (names only, no path), sorted; `file.list("specs")` lists the named folder itself; raises `cannot list the folder <path>: <reason>` |
| `file.isFolder(path)` | boolean | True if a folder is at path; a missing path is `false`; a path outside the named folders raises `cannot check the folder <path>: <reason>` |
| `file.makeFolder(path)` | nothing | Create a folder and any missing parents; an existing folder is not a failure; raises `cannot create the folder <path>: <reason>` |
| `file.copy(from, to)` | nothing | Copy a file, replacing `to`; missing parent folders of `to` are created; raises `cannot copy the file <from>: <reason>` |
| `file.size(path)` | integer | Size of a file in bytes; raises `cannot check the file <path>: <reason>` |

The `<reason>` is a short text: `not inside a named folder`, `folder <name> is read-only`, `no file`, `permission denied`, `disk full`, `not a folder`, `invalid path`, `not text`, `too large`, or `io: <detail>`.

A failed file call raises a failure with no code; handle it with `onError` (decisions ERR-13, STD-24, STD-25). `file.write`, `file.append`, `file.writeBytes` and `file.delete` give no value, so `boolean ok = file.write(...)` is `SEM001`; `cln migrate` (rule `file-result`) lists each such line as a to-do. `cln migrate` rewrites `storage.*` calls to `file.*` with the `data/` prefix and lists `file.*` paths that name no folder as to-dos.

**Where the folders are on disk.** The server places each folder at its manifest path, relative to the folder it runs in. The operator can move one without changing the app: `CLEAN_FOLDER_UPLOADS=/var/lib/photos` moves `uploads`; for `data`, `FRAME_STORAGE_ROOT` is used when set. A writable folder is created on the first write.

> **Not ported (class D):** new ties `file.*` to hosts that grant `wasi:filesystem` (COM012 elsewhere); old has one server host. Named folders follow the same idea as new's preopened folders. Gap STD-26.

**Examples:**

```clean
start:
	// Save user data; a failure raises
	file.write("data/user_data.txt", "John Doe, 25, Engineer") onError:
		print("not saved: " + error.message)
		return

	// Add to a log file
	file.append("data/activity.log", "User logged in at 2:30 PM\n")

	// Read a whole file, or its lines
	string config = file.read("data/user_data.txt")
	list<string> logLines = file.lines("data/activity.log")   // result: ["User logged in at 2:30 PM"]

	// Bytes in and out
	file.writeBytes("data/hello.bin", "hello".toBytes())
	bytes raw = file.readBytes("data/hello.bin")

	// A missing file raises: give a fallback, or check first
	string backup = file.read("data/backup.txt") onError ""

	// A path that leaves its folder raises when built at run time
	string name = "../../.env"
	string secret = file.read("data/" + name) onError "refused"   // result: "refused"

	// Clean up
	file.delete("data/user_data.txt")
	file.delete("data/activity.log")
	file.delete("data/hello.bin")
```

**Folders (decision 06):**

```clean
start:
	file.makeFolder("data/reports/2026")
	file.write("data/reports/2026/q4.md", "# Q4")
	file.copy("data/reports/2026/q4.md", "data/reports/latest.md")
	list<string> names = file.list("data/reports")   // result: ["2026", "latest.md"]
	iterate name in names
		if file.isFolder("data/reports/" + name)
			print(name + "/")
		else
			print(name + " " + file.size("data/reports/" + name).toString() + " bytes")
```

## Env Module

**The env module reads the settings a program was started with.**

| Call | Returns | Description |
|------|---------|-------------|
| `env.get(name)` | string | The value of an environment variable; `""` when it is not set or access is denied. Use `default` for a fallback: `env.get("PORT") default "3000"` |
| `env.args()` | list\<string\> | The words typed after the program's name, in order: `specs check auth` gives `["check", "auth"]`. An empty list when there are none. Command-line programs only (decision 06, compiler 0.33.260 and clean-runner 0.2.16) |

`env.args()` in a program with `endpoints:`, or in browser code, is `BLD017`: a web server has no command words.

```clean
start:
	list<string> words = env.args()
	if words.length() == 0
		print("usage: specs <command>")
		process.exit(2)
	print("command: " + words[0])
```

## Process Module

**The process module runs other programs and ends the program with an exit code.** Only command-line programs have it: a program with `start:` and no `endpoints:` ([Command-Line Programs](../modules.md#command-line-programs)). Calling it in a program with `endpoints:`, or in browser code, is `BLD017` (decision 06, compiler 0.33.260 and clean-runner 0.2.16).

| Call | Returns | Description |
|------|---------|-------------|
| `process.run(name, args)` | ProcessResult | Run the program listed as `name` in the manifest's `commands:` with the words in `args`; waits until it ends |
| `process.run(name, args, folder)` | ProcessResult | The same, run inside `folder`, a path that starts with a named folder; by default it runs in the folder the program was started from |
| `process.runFor(seconds, name, args)` | ProcessResult | The same as `process.run(name, args)`, stopped after `seconds`; a stopped program is a failure |
| `process.exit(code)` | nothing | End the program now with the exit code `code` (0–255); nothing after it runs |

`ProcessResult` has three fields: `output` (what the program wrote to standard output, as text), `errors` (standard error, as text) and `code` (its exit code, `integer`).

**What is a failure.** `process.run` raises a failure only when the program could not run: `name` is not in `commands:` (`cannot run <name>: not a listed command`), the program is not installed (`cannot run <name>: not found`), the folder is refused (`cannot run <name>: not inside a named folder`), or the time limit passed (`cannot run <name>: stopped after <n> seconds`). A program that runs and ends with a non-zero code is a normal result: read `code` and decide. This is how Python, Go and Rust behave.

**Safety.**

- Only programs listed by name in the manifest's `commands:` can run ([Command-Line Programs](../modules.md#command-line-programs)). A literal `name` that is not listed is `BLD016`.
- `args` is always a list of words. No shell is used, so `;`, `|`, `>` and `$(...)` in a word are plain text, never commands.
- The program gets the same environment variables as the Clean program.

```clean
// cln migrate: keep (fails: BLD016)
// Needs `commands:` with `git: "git"` in the package manifest.
start:
	ProcessResult r = process.run("git", ["status", "--short"]) onError:
		print("git did not run: " + error.message)
		process.exit(1)
	if r.code != 0
		print("git failed: " + r.errors)
		process.exit(r.code)
	print(r.output)
```

> **Not ported (class D):** in the new architecture `env.args()`, `process.exit()` and `file.*` lower onto `wasi:cli` and `wasi:filesystem`; running a program has no WASI form and needs a `clean:process` interface. Sent to the new spec in `convergence/feedback-to-new.md`.

## Http Module

The http module makes **outbound** web requests from the program.

| Call | Returns | Description |
|------|---------|-------------|
| `http.get(url)` | string | Send a GET request; return response body |
| `http.post(url, body)` | string | Send a POST request with body; return response body |
| `http.put(url, body)` | string | Send a PUT request with body; return response body |
| `http.patch(url, body)` | string | Send a PATCH request with body; return response body |
| `http.delete(url)` | string | Send a DELETE request; return response body |

**Every request takes an optional last `headers` argument**, a `pairs<string, string>` of header names and values sent with the request: `http.get(url, headers)`, `http.post(url, body, headers)`, `http.put(url, body, headers)`, `http.patch(url, body, headers)`, `http.delete(url, headers)`.

```clean
pairs<string, string> headers = {Authorization: "Bearer {token}", "X-Trace": "1"}
string me = http.get("https://api.example.com/me", headers)
```

> **Decided:** one call per verb, each with an optional `headers` argument; URL encoding is `text.encodeUrl()` / `text.decodeUrl()` (decision 3.7).

A request that fails (for example, connection refused) returns `""`; its `onError` does not run, although the old reference says it should.

**The other request calls are removed**, each `FUNC001` with a message that names the verb form:

| Removed | Write instead |
|---------|---------------|
| `http.getWithHeaders(url, headersText)` | `http.get(url, headers)`, with the headers as pairs |
| `http.postWithHeaders(url, body, headersText)` | `http.post(url, body, headers)`, with the headers as pairs |
| `http.postJson(url, body)` | `http.post(url, body, {"Content-Type": "application/json"})` |
| `http.putJson(url, body)`, `http.patchJson(url, body)` | `http.put(...)` / `http.patch(...)` with the same headers |
| `http.postForm(url, body)` | `http.post(url, body, {"Content-Type": "application/x-www-form-urlencoded"})` |
| `http.head(url)`, `http.options(url)` | one of `get`, `post`, `put`, `patch`, `delete` |
| `http.encodeUrl(text)`, `http.decodeUrl(text)` | `text.encodeUrl()`, `text.decodeUrl()` |
| `http.buildQuery(jsonText)` | the query text built from its parts: `string q = term.encodeUrl()`, then `"q={q}&page={page}"` |

`cln migrate` rewrites `http.encodeUrl(t)` / `http.decodeUrl(t)` to the text methods and lists `http.buildQuery` as a to-do (rule `url-text`).

> **Not ported (class D):** new maps `http.*` to `wasi:http/client` and gates it with `allowedImports` (`COM013`); old has no such gate, which needs worlds and the new security config. Gap STD-31.

**Examples:**

```clean
start:
	// Fetch user data from an API
	string users = http.get("https://api.example.com/users")

	// Create a new user
	string newUser = "\{\"name\": \"Alice\", \"email\": \"alice@example.com\"}"
	string response = http.post("https://api.example.com/users", newUser)

	// Update user information
	string updatedUser = "\{\"name\": \"Alice Smith\"}"
	http.put("https://api.example.com/users/123", updatedUser)

	// Partially update user (just the email)
	string emailUpdate = "\{\"email\": \"newemail@example.com\"}"
	http.patch("https://api.example.com/users/123", emailUpdate)

	// Remove a user
	http.delete("https://api.example.com/users/123")

	// Fetch weather data
	string weather = http.get("https://api.weather.com/current?city=London")
```

## Time Module

The old time module has two functions. There is no `datetime` or `duration` type.

| Call | Returns | Description |
|------|---------|-------------|
| `time.unixSeconds()` | integer | The current time in whole seconds since 1970-01-01T00:00:00Z |
| `time.now()` | integer | The same seconds (the old name) |

Time arithmetic is integer arithmetic on seconds.

> **Decided:** `time.unixSeconds()` gives the seconds without a `datetime`, so code written for old keeps its meaning in new (STD-33).

> **Not ported (class D):** new has `datetime` and `duration` values, `time.now()` returns a `datetime`, and it adds `time.unixMillis()`, `time.parse(text)`, `d.toUnixSeconds()`, `d.toUnixMillis()`, `d.toText()` and duration arithmetic (batch 1 Group 3, TYP-03). The unimplemented old time functions (`time.format`, `time.parse`, ...) are gone: `time.format(...)` is `FUNC001` (STD-34). Gap STD-32.

```clean
start:
	integer started = time.now()
	integer expires = started + 3600
	if time.now() > expires
		print("expired")
	integer left = expires - time.now()
```

## Input Module

Console input asks the user for a value with a prompt. Every call takes a prompt.

- `input.text(prompt)` for text;
- `input.integer(prompt)` and `input.number(prompt)` for numbers;
- `input.yesNo(prompt)` for true/false.

These are the only names: `input(prompt)`, `input.string(prompt)` and the globals `input_string`, `input_integer`, `input_number`, `input_yesNo` are FUNC001 errors that name the one form (`cln migrate` rewrites them, rule `input-text`).

> **Decided:** every input call takes a prompt; a call without one is FUNC002 (`input.text("")` when no prompt is wanted) (decision STD-36).

**Input features** (as documented in the old reference):

- **Safe defaults**: invalid input asks again with a message.
- **Type conversion**: `input.integer()` and `input.number()` reject partial numbers such as `"12abc"`.
- **Boolean parsing**: `input.yesNo()` accepts `yes`/`no`, `y`/`n`, `true`/`false`, `1`/`0`, in any case.
- **Prompts**: the prompt is written without a new line, then a line is read.
- **End of input**: when input is closed, the call stops the program instead of asking forever.

**Examples:**

```clean
start:
	// Basic user interaction
	string userName = input.text("Enter your name: ")
	print("Hello, " + userName + "!")

	// Numeric calculations
	integer num1 = input.integer("First number: ")
	integer num2 = input.integer("Second number: ")
	integer sum = num1 + num2
	print("Sum: {sum}")

	// Decision making
	boolean wantsCoffee = input.yesNo("Would you like coffee? ")
	if wantsCoffee
		print("Great! Coffee coming right up.")
	else
		print("No problem, maybe next time.")
```

## JSON Module

The json module parses JSON text into Clean values and serializes values back to JSON text.

**Implementation.** The old json module is a host bridge: the compiler emits the imports `_json_decode_v2`, `_json_encode_v2` and `_json_encode_pretty_v2`, and the host (the Rust `clean-server`, using `serde_json`) does the parsing. The compiler does not contain a JSON parser.

> **Not ported (class D):** new compiles a pure-Clean parser into every program so that every world runs the same parser; this needs the new stdlib build. Gap STD-44.

```clean
start:
	string text = "\{\"count\": 42}"
	any data = json.textToData(text)
	string compact = json.dataToText(data)        // result: {"count":42}
	string pretty = json.prettyDataToText(data)
```

### Parsing JSON

| Call | Returns | Description |
|------|---------|-------------|
| `json.textToData(text)` | any | Parse a JSON string into a Clean value. Invalid JSON raises a failure with a code `RUN006`–`RUN010` (below) |

JSON types map to Clean types as in [JSON Type Mapping](#json-type-mapping).

`json.textToData` parses up to 1000 levels of combined array/object nesting on every host; 1001 or more raises `RUN010` (decision STD-43).

**There is one parse function.** For `none` on invalid JSON, write `json.textToData(text) onError none`. The removed `json.tryTextToData(text)` is `FUNC001` "`json.tryTextToData(text)` was removed: write `json.textToData(text) onError none`".

**Runtime errors raised by `json.textToData`.** A failure carries one of five codes in `error.code`, with its message in `error.message` (decisions STD-42, 1.10):

| Code | Name | `error.message` | Example |
|------|------|-----------------|---------|
| `RUN006` | JsonParseError | `JSON parse error: malformed JSON` | `tru`, empty text, text that ends where a value should start (`{"a":`, `[1,`) |
| `RUN007` | JsonInvalidNumber | `JSON parse error: invalid number` | `[01]`, `[1e]`, a number out of the 64-bit float range |
| `RUN008` | JsonInvalidString | `JSON parse error: invalid string` | `["a\x"]`, a control character in a string, text that is not UTF-8 |
| `RUN009` | JsonInvalidStructure | `JSON parse error: invalid structure` | `[1,]`, `{"a" 1}`, text after the value, text that ends where a `,` `:` `]` `}` should come (`[1`, `{"a":1`) |
| `RUN010` | JsonDepthExceeded | `JSON parse error: nesting deeper than 1000 levels` | 1001 nested `[` |

The browser runtimes give `RUN010` for deep text and `RUN006` for every other parse failure.

Duplicate object keys are accepted: the last value wins, silently.

> **Decided:** duplicate keys are accepted and the last value wins, as JSON allows; the new spec is asked to drop duplicates from `RUN009` (gap STD-48, feedback STD-F2).

### Accessing JSON Data

The `any` value returned by `json.textToData()` supports dot notation and bracket notation for nested data. Dot notation is preferred; bracket notation is for dynamic keys and indices.

```clean
start:
	string text = "\{\"user\": \{\"profile\": \{\"name\": \"Ada\"}}, \"items\": [\{\"id\": 7}]}"
	any data = json.textToData(text)
	any nested = data.user.profile.name       // dot notation chain
	any item = data.items[0].id               // dot notation with array index
	string key = "user"
	any dynamicKey = data[key]                // dynamic key from a variable
```

**Dot Notation on `any` Type:** dot notation on an `any` value is converted to the equivalent bracket access — `data.name` is `data["name"]`, and `data.user.address.city` is `data["user"]["address"]["city"]`.

**Access Notation Guidelines:**
- **Dot notation** (`data.field`): preferred for known field names, returns `any`
- **String keys** (`data["key"]`): for dynamic keys, returns `any`
- **Integer indices** (`data[0]`): for array elements, returns `any`
- **Mixed access**: `data.items[0].name`
- **Missing fields**: return `none` when the field does not exist or the index is out of bounds
- **Using a value**: convert it with `asString()`, `asInteger()`, `asNumber()`, `asBoolean()`, `asList()` or `asPairs()`, with `onError` for a fallback; a conversion never parses text, and a missing value (`none`) fails every conversion. Any other use of the `any` value is SEM023 ([The `any` type](../types/type-system.md#the-any-type))

**There are no path strings.** `json.get(data, "a.b.0")` was removed (decision STD-40): it is `FUNC001`, and reads are written with dots and brackets, which the compiler checks. JSON text is parsed first: `json.textToData(text).a.b[0]`. `data.get(key)` on an `any` is SEM023 (STD-41). Reading a value is compiled into the program, so it gives the same result on every host.

```clean
start:
	string jsonText = "\{\"name\": \"Alice\", \"scores\": [85, 92, 78], \"profile\": \{\"city\": \"NYC\"}}"
	any data = json.textToData(jsonText)

	// Dot notation for object fields
	any name = data.name              // result: "Alice"
	any city = data.profile.city      // result: "NYC"
	any missing = data.unknown        // result: none

	// Bracket notation for array access
	any scores = data.scores
	any first = scores[0]             // result: 85
	any outOfBounds = scores[100]     // result: none

	// Mixed notation
	any firstScore = data.scores[0]   // result: 85

	// Convert before use; onError gives the fallback
	string userName = data.name.asString() onError ""         // result: "Alice"
	integer score = data.scores[0].asInteger() onError 0      // result: 85
	string nick = data.nick.asString() onError "Guest"        // result: "Guest"
```

### Serializing to JSON

| Call | Returns | Description |
|------|---------|-------------|
| `json.dataToText(data)` | string | Compact JSON string from a Clean value; never fails |
| `json.prettyDataToText(data)` | string | Formatted JSON with 2-space indentation; never fails |

Keys keep insertion order. A whole number held as `integer` is written without `.0` (`42`); a `number` keeps its `.0` (`2.0`).

> **Decided:** one name each: `json.encode(...)` and `json.decode(...)` are `FUNC001` (decision STD-39).

### Usage Examples

```clean
start:
	// Handle invalid JSON with onError (error is the message text)
	string maybeJson = "\{ not json"
	any parsed = json.textToData(maybeJson) onError:
		print("Invalid JSON provided: " + error.message)
		return
	print("Successfully parsed JSON")
```

```clean
start:
	// Parse nested objects
	string nestedJson = "\{\"user\": \{\"name\": \"Alice\", \"age\": 25, \"address\": \{\"city\": \"NYC\"}}}"
	any data = json.textToData(nestedJson)
	string userName = data.user.name.asString() onError ""          // result: "Alice"
	integer userAge = data.user.age.asInteger() onError 0           // result: 25
	string city = data.user.address.city.asString() onError ""      // result: "NYC"

	// Parse nested arrays
	string gridJson = "\{\"rows\": [[1, 2, 3], [4, 5, 6], [7, 8, 9]]}"
	any gridData = json.textToData(gridJson)
	any firstRow = gridData.rows[0]                       // result: [1,2,3]
	any element = gridData.rows[0][1]                     // result: 2

	// Parse arrays of objects
	string usersJson = "[\{\"id\": 1, \"name\": \"Alice\"}, \{\"id\": 2, \"name\": \"Bob\"}]"
	any users = json.textToData(usersJson)
	any firstUser = users[0]                              // result: {"id":1,"name":"Alice"}
	string firstName = users[0].name.asString() onError ""          // result: "Alice"
	integer secondId = users[1].id.asInteger() onError 0            // result: 2

	// Complex nested structure
	string complexJson = "\{\"users\": [\{\"id\": 1, \"tags\": [\"admin\", \"staff\"]}, \{\"id\": 2, \"tags\": [\"user\"]}]}"
	any complex = json.textToData(complexJson)
	any adminTags = complex.users[0].tags                 // result: ["admin","staff"]
	string firstTag = complex.users[0].tags[0].asString() onError "" // result: "admin"

	// Create data and serialize to JSON
	pairs<string, any> user = {}
	user["name"] = "Bob"
	user["email"] = "bob@example.com"
	user["active"] = true
	string jsonString = json.dataToText(user)
	// result: {"name":"Bob","email":"bob@example.com","active":true}
	string prettyJson = json.prettyDataToText(user)
	// result:
	// {
	//   "name": "Bob",
	//   "email": "bob@example.com",
	//   "active": true
	// }

	// Working with JSON arrays
	list<any> items = [1, 2, 3, "four", true, none]
	string arrayJson = json.dataToText(items)
	// result: [1,2,3,"four",true,null]

	// Nested structures
	pairs<string, any> config = {}
	pairs<string, any> database = {}
	database["host"] = "localhost"
	database["port"] = 5432
	config["database"] = database
	config["features"] = ["auth", "logging", "caching"]
	string configText = json.prettyDataToText(config)
```

### JSON Type Mapping

| JSON Type | Clean Type | Example |
|-----------|------------|---------|
| object | `pairs<string, any>` | `{"key": "value"}` → `pairs` |
| array | `list<any>` | `[1, 2, 3]` → `list<any>` |
| string | `string` | `"hello"` → `"hello"` |
| number written without `.` or exponent, within 64 bits | `integer` | `42` → `42`, `-0` → `0` |
| number with `.` or exponent, or beyond 64 bits | `number` | `3.14` → `3.14`, `-0.0` → `-0.0` |
| boolean | `boolean` | `true` → `true` |
| null | `none` | `null` → `none` |

> **Decided:** a JSON number written without `.` or exponent reads as `integer`, any other as `number`, so a round trip keeps the text (decision 03 3.5).

Inner objects and arrays are parsed the same way and stored as `any` values inside their parent: for `{"rows": [[1, 2], [3, 4]]}`, `data.rows` is an `any` holding a `list<any>`, and `data.rows[0][0]` an `any` holding the integer `1`.

### Error Handling

```clean
start:
	string badJson = "\{ invalid json }"

	// textToData fails on invalid JSON; give a fallback value
	any data = json.textToData(badJson) onError none
	any result = json.textToData(badJson) onError {}

	// Or handle the failure in a block
	any safeData = json.textToData(badJson) onError:
		print("JSON parsing failed: " + error.message)
		return
```

### Conformance Testing for Standard-Library Parsers

The JSON parser is tested in four layers, in the compiler's repository (its test host, `src/runtime/json_bridge.rs`) and in the host server (`clean-server`), which share the same parsing rules. There is no written rule that future parser modules must follow the same pattern; the old library has no other parser of an external format.

#### Layer 1 — JSONTestSuite

`clean-language-compiler/tests/json_conformance.rs` runs every file of JSONTestSuite (vendored at `tests/conformance/json/JSONTestSuite/`, commit `1ef36fa`) through the parser: every `y_` file must parse, every `n_` file must fail with a code `RUN006`–`RUN010`, and every `i_` file must match its recorded decision. `clean-server/tests/json_conformance.rs` does the same through `_json_decode_v2`, against `tests/json_conformance_baseline.txt`. Any change, in an `i_` file too, fails CI (decision STD-50).

#### Layer 2 — Round-Trip Property Tests

`tests/json_conformance.rs` checks that `parse(stringify(parse(input)))` equals `parse(input)` for every accepted corpus file and for 2000 generated values (compact and pretty), and that numbers keep their exact 64-bit value (decision STD-51). `clean-server` has the same corpus round trip.

#### Layer 3 — Hand-Written `.cln` Tests

`clean-language-compiler/tests/cln/stdlib/json/` holds the `.cln` tests: one per row of the type mapping (`mapping_*.cln`), one per error code `RUN006`–`RUN010` (`error_run006.cln` … `error_run010.cln`), plus dot and bracket access, pretty output, escapes, nesting, `onError none` on invalid JSON, and encoding of typed lists, pairs and classes (decision STD-52).

#### Layer 4 — Pinned Decisions Document

`clean-language-compiler/tests/cln/stdlib/json/implementation-defined.md` records, for each of the 35 `i_` files, whether it is accepted or rejected (with the code) and why. The Layer 1 test reads it, so a host that differs fails (decision STD-53).

#### Applying This Pattern to Future Modules

Not available in the old toolchain: there is no rule for future parser modules, and the old library has no TOML, YAML, URL or regex parser.

> **Not ported (class D):** new makes the four layers a release condition for every parser of an external format. Gap STD-54.
