# Clean Language Quick Reference

## Specification Authority

This reference shows how Clean Language code MUST be written for the old toolchain (compiler 0.33.x).
- The language is defined in `foundation/docs/language/` (start at `README.md`, then `design.md`, `syntax/*`, `types/*`, `functions.md`, `modules.md`, `errors.md`, `deferred-calls.md`, `state.md`, `testing.md`, `ai.md`, `stdlib/core.md`, `semantics.md`). The libraries (`frame.*` plugins) are defined in `foundation/docs/libraries/` (`server.md`, `data.md`, `ui/`, `auth.md`, `client.md`, `validator.md`, ...).
- Read those pages through MCP: `get_specification` serves them, `get_feature_spec` takes a page ref such as `language/functions` or `libraries/server`, and `list_error_codes` / `explain_error` read `docs/platform/error-codes.md` and `docs/language/semantics.md`.
- Clean follows "one way to do things": each operation has exactly one correct form. Do NOT use alternative syntax, invented shortcuts or compatibility patterns.
- If spec-correct code does not compile, it is a COMPILER BUG, not a code problem: call `report_error` (it drafts a GitHub issue and returns the `gh issue create` command for the user), then keep the code as the spec says. Never bend application code around a compiler limitation.
- NEVER use underscore bridge names (`_db_query`, `_http_respond`, `_ui_update_element`) in application code: always the library forms (`db.query:`, `server.json(...)`, `ui.updateElement(...)`).
- `cln migrate --check <file or folder>` lists old forms and the rewrites it would make; `cln migrate` applies them.

## Recommended Application Stack
Clean applications use Clean for ALL layers. Do NOT use JavaScript, TypeScript or other languages when a library covers the capability.

| Layer            | Library (plugin) | Purpose                                         | Replaces                      |
|------------------|------------------|-------------------------------------------------|-------------------------------|
| HTTP server      | `server` (frame.server) | Routes, request/response, middleware, guards | Express.js, Fastify, Koa |
| Database / ORM   | `data` (frame.data)     | Entities, queries, `Database`, transactions, migrations | Sequelize, Prisma, Knex |
| Frontend UI      | `ui` (frame.ui)         | HTML pages, components, events, hydration | jQuery, vanilla JS, React |
| Graphics / games | `canvas` (frame.canvas) | Scenes, drawing, animation, input, audio | Phaser, PixiJS |
| Authentication   | `auth` (frame.auth)     | Sessions, JWT, roles, CSRF, password hashing | Passport.js, Auth0 SDK |

Others: `client` (browser API calls), `jobs`, `locale`, `mcp`, `validator`. Files are read and written with `file.*` inside named folders (see Files below); the old `storage` library is retired.

JavaScript is never written: no `<script>` tags, no `.js` files. DOM work, events and forms go through frame.ui; if no `ui.*` function covers an interaction, call `report_error` with component `ui` instead of writing JavaScript.

### Naming
- Calls use dot notation: `text.length()`, `math.abs(x)`, `items.add(x)`, `server.json(data)`.
- Every method call writes its parentheses: `value.toString()`, never `value.toString`.
- One name per operation: `length()` (not `size()`), `add` (not `push`), `removeLast()` (not `pop`), `items[i]` / `items[i] = x` (no `get`/`set`), `a + b` joins lists, `words.join(sep)` joins strings.
- Type names and module names are reserved: `string list`, `integer time`, `string file` are `SYN009`. So are keywords such as `error`, `host`, `spec`, `start`, `state`, `after`, `assert`.
- A class name has at least two characters (a one-letter type name is a type parameter).

Call `get_stack_recommendation` with a project type for a tailored library list and file layout.

## Program Structure
Indent with tabs only (spaces are `SYN003`). A program begins at its `start:` block. Top-level sections that are present appear in this order (`SYN007` otherwise):

```text
libraries:        // one line: libraries: server, data
import:           // other .cln files, one path per indented line
source:           // AI provenance (optional)
start:            // entry point (entry file only)
state: / constant:
can Name:         // capabilities
class Name
functions:
watch name:
tests:
```

Library blocks (`endpoints:`, `data`, `component:`, `migrate`, ...) may sit anywhere at the top level. No loose code outside a section.

```clean
start:
	print("Hello, World!")
	print(double(21))

functions:
	integer double(integer n)
		return n * 2
```

## Types
- `integer` — 64-bit signed; overflow stops the program. Sized forms: `integer:8`, `integer:16u`, `integer:32`, `number:32`; narrowing is written `value.toInteger()` / `value.toNumber()` and the declared type picks the size (`integer:8 small = big.toInteger() onError 0`)
- `number` — 64-bit float
- `string` — UTF-8 text; `.length()` counts characters (code points)
- `boolean` — `true` / `false`
- `bytes` — binary data, no literal: `"Hi".toBytes()`, `bytes.fromList([72, 105])`, `data[i]`, `data.slice(a, b)`, `data.toList()`, `data.toText() onError ""`. Text and bytes never mix; `req.body` is bytes
- `void` — return type of a function that returns nothing
- `list<T>`, `matrix<T>` (T is integer or number), `pairs<string, V>` (keys are always strings) — always with their type arguments
- `T?` — a `T` or `none` (there is no `null`)
- `any` — a value whose type is known only at run time (JSON, plugin returns); convert before use
- There is no `datetime` or `duration`: `time.now()` is Unix seconds, delays are integer milliseconds

## Variables
Type first. A variable declared without a value must be set on every path before it is read (`SCOPE006`).
```clean
integer age = 25
number pi = 3.14159
string name = "Clean"
boolean active = true
list<integer> nums = [1, 2, 3]
matrix<number> grid = [[1.0, 2.0], [3.0, 4.0]]
pairs<string, integer> scores = {ana: 3, "bo b": 4}
string label
if age > 18
	label = "adult"
else
	label = "minor"
print(label)
```

## Apply-Blocks
Statements only (inside `start:` or a body). A function or method with one argument is applied to each indented item; a type declares one variable per line.
```clean
start:
	list<integer> nums = []
	nums.add:
		10
		20
		30

	integer:
		count = 0
		maxSize = 100

	print:
		"each item on its own line"
		count
		maxSize
```

## Functions
Declared in a `functions:` block, return type first. A function that returns nothing names `void`. A function with a result always writes `return` (the last line is never returned by itself, `FUNC004`). Functions are private to their file unless under `public:`.
```clean
start:
	print(add(3, 4))
	print(greet())
	print(greet("Ada"))
	logEvent("started", timestamp: true)

functions:
	integer add(integer a, integer b)
		return a + b

	string greet(string name = "World")
		return "Hello, " + name

	void logEvent(string message, string level = "INFO", boolean timestamp = false)
		print("[{level}] {message}")
```
- Defaults come after the parameters without one (`FUNC013`); a default runs each time it is used.
- Named arguments come after positional ones: `logEvent("x", level: "WARN")`.
- Two functions in a file never share a name (no overloading).
- Functions are not values: no lambdas, no function types, no `handler`. There is no `map`/`filter`/`forEach`: use `iterate`.
- `background` is written at the call (`background syncCache()`), never on the function.

### Generic functions
A one-uppercase-letter type (`T`, `K`, `V`) in a signature is a type parameter of that function. It must appear in a parameter; inside the body a `T` can only be stored, passed, returned or put in a `list<T>` (no operators or methods, `SEM004`). There are no generic classes: a class holding any value uses an `any` field.
```clean
start:
	string s = identity("hello")
	integer top = first([3, 1, 2])
	list<number> zeros = repeatValue(0.5, 3)
	print(s)
	print(top)
	print(zeros)

functions:
	T identity(T value)
		return value

	T first(list<T> items)
		return items[0]

	list<T> repeatValue(T value, integer times)
		list<T> result = []
		iterate i in 1 to times
			result.add(value)
		return result
```

## Control Flow
`if` / `else if` / `else`, `iterate` (lists, strings, integer ranges) and `while`, with `break` and `continue`. No parentheses around conditions, no `for`, no `repeat`. A condition must be a `boolean`.
```clean
integer x = 5
if x > 0
	print("positive")
else if x == 0
	print("zero")
else
	print("negative")

iterate i in 1 to 10
	print(i)

iterate k in 10 to 1 step -2
	print(k)

list<string> names = ["Ana", "stop", "Bo"]
iterate name in names
	if name == "stop"
		break
	print(name)

iterate ch in "Clean"
	print(ch)

integer n = 0
while n < 3
	n = n + 1
	if n == 2
		continue
	print(n)
```
A range includes its end; `5 to 1` without a step runs zero times. The loop name is read-only (`SCOPE007`) and exists only inside the loop.

## None Handling
Only a `T?` (or `any`) holds `none`. Test with `is none` / `isnt none` (never `== none` to narrow); inside `isnt none` the value is a plain `T`.
```clean
start:
	string? nickname = none
	User? found = findUser(42)
	if found is none
		print("no user")
	string username = nickname default "Guest"
	print(username)
	User? other = findUser(1)
	if other isnt none
		print(other.name)
	User sure = findUser(1)!
	print(sure.name)

class User
	public:
		string name

functions:
	User? findUser(integer id)
		if id == 1
			return User("Ada")
		return none
```
`!` on `none` stops the program (`RUN004`). `a default b default "x"` chains.

## String Operations
```clean
string s = "hello world"
integer len = s.length()
string upper = s.toUpperCase()
string lower = s.toLowerCase()
string sub = s.substring(0, 5)
boolean has = s.contains("world")
boolean starts = s.startsWith("he")
string replaced = s.replace("world", "Clean")
list<string> parts = s.split(" ")
string trimmed = "  x  ".trim()
integer idx = s.indexOf("world")
string padded = "42".padStart(5, "0")
boolean isEmail = "ada@example.com".matches("email")
string joined = parts.join("-")
boolean blank = not s.isBlank()
```
`charAt`, `charCodeAt` and `substring` with a position outside the text stop the program (`RUN022`). `matches` takes a pattern name literal (`"email"`, `"url"`, `"uuid"`, `"slug"`, `"date"`, ...). There is no `repeat`, `isNotEmpty`, `replaceAll` or `string.length(t)`.

## String Interpolation
`{name}` in a string literal inserts the value. A placeholder holds a name or a field path only (`{user.name}`), never a call, math or index (`SYN011`): put such a value in a variable first. Every `{` opens a placeholder: write `\{` and `\}` for literal braces. `+` joins text with text only (`"Age: " + age` is an error).
```clean
string name = "world"
string greeting = "hello {name}"
integer size = name.length()
string msg = "len: {size}"
string literal = "\{not a placeholder\}"
string jsonText = "{\"a\": 1}"
```
`{"` (a brace followed by an escaped quote) is text, so JSON literals work as written. The same `{name}` (escaped) and `{!name}` (raw HTML) rules hold in `html:` blocks and `.html` pages.

## Math Operations
Operators for arithmetic (`+ - * / % ^`); `math.*` for the rest. There is no `math.pow` (write `a ^ b`) and no `math.log` (write `math.ln`).
```clean
number root = math.sqrt(16.0)
number sine = math.sin(math.pi / 2.0)
number power = 2.0 ^ 10.0
integer absolute = math.abs(-5)
number rounded = math.round(3.7)
number floored = math.floor(3.9)
number ceiled = math.ceil(3.1)
integer larger = math.max(5, 3)
number smaller = math.min(5.0, 3.0)
number area = math.pi * 2.0 ^ 2.0
number dice = math.random()
```
`math.pi`, `math.e`, `math.tau` are values (no parentheses). Integer division by zero stops the program; `1.0 / 0.0` is infinity.

## Type Conversions
```clean
integer x = 42
string s = x.toString()
number n = x.toNumber()
integer back = n.toInteger()
integer parsed = "123".toInteger()
number fparsed = "3.14".toNumber()
boolean flag = "true".toBoolean()
integer safe = "abc".toInteger() onError 0
```
Parsing text that is not a number raises a failure (handle with `onError`). `integer` → `number` is implicit; everything else is a method call.

## Print Output
```clean
integer x = 3
print("text")
print(x)
print("value: {x}")
```
`print(x)` takes exactly one value and always ends the line. There is no `printl` / `println`, no `print(a, b)`. Build the line with placeholders, or use a `print:` block for several lines.

## Lists
```clean
list<integer> nums = [5, 3, 1]
integer first = nums[0]
nums[1] = 4
integer len = nums.length()
nums.add(6)
nums.insert(0, 9)
integer removed = nums.remove(0)
integer last = nums.removeLast()
boolean has = nums.contains(3)
integer pos = nums.indexOf(4)
list<integer> sorted = nums.sort()
list<integer> both = nums + [7, 8]
list<integer> middle = both.slice(1, 3)
list<integer> range = list.range(1, 5)
list<string> fills = list.fill(3, "x")
boolean empty = nums.isEmpty()
```
An index outside `0 .. length() - 1` stops the program (`RUN022`). `first()` / `last()` read the ends. Lists, matrices and pairs are shared, never copied.

### List behaviors (type suffix)
```clean
list<string>.line queue = []
list<string>.pile stack = []
list<string>.unique names = []
list<integer>.line.unique jobs = []
queue.add("a")
queue.add("b")
string next = queue.remove()
stack.add("x")
string top = stack.peek()
```
`.line` is FIFO, `.pile` is LIFO, `.unique` ignores duplicates. `remove()` / `peek()` without an index work on `.line` / `.pile` lists only (`SEM022` elsewhere). The behavior is part of the type.

### Pairs
```clean
pairs<string, integer> ages = {ana: 30, "bo b": 41}
ages["cy"] = 25
integer a = ages["ana"]
boolean known = ages.has("cy")
integer count = ages.length()
```

## Classes
Fields and methods are private by default; a `public:` section exposes them (one for fields, one inside `functions:` for methods). No `this` / `self`: members are used by their plain name, and a parameter never shares a field's name (`CLASS008`).
```clean
start:
	Person p = Person("Alice", 30)
	print(p.greet())
	print(p.name)
	Point q = Point(x: 1, y: 2)
	print(q.x)

class Person
	integer age

	public:
		string name

	constructor(string nameParam, integer ageParam)
		name = nameParam
		age = ageParam

	functions:
		public:
			string greet()
				return "I'm {name}"

class Point
	public:
		integer x = 0
		integer y = 0
```
- A class with no constructor gets an automatic one taking its fields in order (parent's first); named arguments work. `Point()` needs a starting value on every field (`FUNC002`).
- A written constructor has a body and sets every field without a starting value on every path (`CLASS012`). One constructor per class.
- Static call: `ClassName.method()` works for a public method that uses no field (`CLASS009` otherwise).
- `ClassName.fromData(anyValue)` builds an object from a pairs (JSON) without running the constructor.

## Visibility
- **Classes:** members private unless in `public:`; private members are not inherited (`SEM005`). There is no `private:` section.
- **Files:** functions are private unless under `public:` in `functions:`; state is private unless under `public:` in `state:`. Classes are always public.
- **Imports:** a file uses another file's names only after `import:` (`import:` then `app/logic/tasks` on the next line). Functions and state are reached through the file name (`tasks.add()`, `cart.count`); classes keep their own name. Only the owner file changes its state (`STATE007`).

## Inheritance
```clean
start:
	Dog d = Dog("Rex", "lab")
	print(d.speak())
	Animal a = d
	print(a.speak())

class Animal
	public:
		string name

	constructor(string nameParam)
		name = nameParam

	functions:
		public:
			string speak()
				return name + " speaks"

class Dog is Animal
	public:
		string breed

	constructor(string nameParam, string breedParam)
		base(nameParam)
		breed = breedParam

	functions:
		public:
			string speak()
				return name + " barks"
```
When the parent has a written constructor, the child writes a constructor that calls `base(...)` (`CLASS011`). An override keeps the parameter and return types and stays public; `base.speak()` calls the parent's version.

## Capabilities (can)
A capability is a named list of method signatures (no bodies, `SYN002`) that a class claims with `can`. Nominal, not structural. Name them with bare verbs: `can Draw`, `can Close`.
```clean
start:
	list<Draw> things = [Circle(1.0), Square()]
	iterate item in things
		item.draw()

can Draw:
	void draw()

class Circle can Draw
	public:
		number radius

	functions:
		public:
			void draw()
				print("circle")

class Square can Draw
	functions:
		public:
			void draw()
				print("square")
```
Header order: `class Name is Parent can C1, C2`. The capability's methods sit under `functions: public:` (`SEM011` if missing or private). A capability name works as a type; calls dispatch on the object's own class.

## Environment Variables
`env.get("NAME")` gives a `string?`: give it a fallback.
```clean
string dbHost = env.get("DB_HOST") default "localhost"
string apiKey = env.get("API_KEY") default ""
```
Library config blocks use the same form (`secret = env.get("JWT_SECRET")` in `auth:`).

## State Management
File-level data that lives for the whole run. Changed by plain assignment; `watch` blocks run after every change. Private to the file unless under `public:`.
```clean
start:
	increment()
	setName("Ada", "Lovelace")
	print(fullName)
	reset count

state:
	integer count = 0
	string firstName = ""
	string lastName = ""

	computed:
		string fullName
			return firstName + " " + lastName

	always:
		count >= 0

functions:
	void increment()
		count = count + 1

	void setName(string first, string last)
		firstName = first
		lastName = last

watch count:
	print("count is now {count}")

watch (firstName, lastName):
	print("name changed")
```
- Every state variable has a starting value. `computed:` values are read-only and use `return`; `always:` (last in `state:`) is checked after every change.
- `reset name` / `reset state` go back to the starting values and run the watches.
- Another file watches public state as `watch cart.count:` after importing it.

## Tests
Tests live in a `tests:` block of the file they test. A one-line test is `expression == expected` (optionally named); a body test runs statements with `assert` lines. `error("message")` on the right side expects that failure.
```clean
functions:
	integer add(integer a, integer b)
		return a + b

	integer safeDivide(integer a, integer b)
		if b == 0
			error("Division by zero")
		return a / b

tests:
	"adds numbers": add(2, 3) == 5
	"hi".toUpperCase() == "HI"
	"fails on zero": safeDivide(1, 0) == error("Division by zero")
	"a queue serves in order":
		list<integer> queue = [1, 2]
		queue.add(3)
		assert queue.length() == 3
		assert queue == [1, 2, 3]
		assert safeDivide(1, 0) == error("Division by zero")
```
A one-line test is exactly one `==` comparison (wrap inner comparisons in brackets: `(a == b) == true`). There are no endpoint tests: test the handler's logic in a body test.

### Running tests
```bash
cln test file.cln              # the tests: block of one file
cln test src/                  # every .cln file in a folder
cln test file.cln square       # only tests whose name contains "square"
```
Only `cln test` builds tests in (a normal build leaves them out), and it does not run `start:`. Output:
```text
Running tests for file.cln...

✅ adds numbers: add(2, 3) == 5 (PASS)
❌ squares a number: square(4) == 16 (FAIL: expected 16, got 8)
✅ "hi".toUpperCase() == "HI" (PASS)

Test Results: 2 passed, 1 failed, 3 total
```
An unexpected failure or a trap fails only its own test; `cln test` exits 1 when any test fails.

## Contracts (before: / after: / always:)
```clean
start:
	print(divide(7, 2))
	Account acc = Account(10)
	acc.withdraw(4)

class Account
	always:
		balance >= 0

	public:
		integer balance

	constructor(integer opening)
		balance = opening

	functions:
		public:
			void withdraw(integer amount)
				before:
					amount > 0
				balance = balance - amount

functions:
	integer divide(integer a, integer b)
		description "Divides a by b"
		before:
			b != 0
		after:
			result * b <= a
		return a / b
```
- Function header order: `description`, `spec`, `before:`, `after:`, then code (`CLASS005`). `result` is the return value in `after:`.
- A class `always:` comes first in the class body; it is checked after the constructor and around every public method.
- Conditions have no side effects (`CLASS010`). A broken contract stops the program (`RUN005`); `onError` never sees it.
- `cln compile --release` or `stripChecks: true` in the package manifest removes `after:` and `always:`, never `before:`.
- The old one-line `require` / `ensure` were removed.

## Constants
A top-level `constant:` section (with `state:`, after `start:`), values fixed at build time.
```clean
start:
	print(MAX_USERS)
	print(API_VERSION)

constant:
	integer MAX_USERS = 100
	string API_VERSION = "v" + "2"
	integer DOUBLE = MAX_USERS * 2
```
Only `integer`, `number`, `string`, `boolean`; literals, operators and earlier constants (`SEM029` otherwise). Never assignable.

## Error Handling (onError)
`error("message")` raises a failure and ends the function. `onError` follows the one expression it handles: a fallback value, a statement, or a block. There is no `try` / `catch`. An unhandled failure passes up to the caller and ends the program at the top.
```clean
start:
	integer result = divide(10, 0) onError 0
	print(result)
	integer n = "x".toInteger() onError:
		print("caught: " + error.message)
		string code = error.code default "none"
		print(code)
		return
	print(n)

functions:
	integer divide(integer a, integer b)
		if b == 0
			error("Cannot divide by zero")
		return a / b

	string loadSettings()
		string raw = file.read("data/settings.txt") onError:
			error("cannot read settings: " + error.message)
		return raw
```
- Files: every `file.*` path starts with a folder name from the package manifest's `folders:` list (`data` when there is none): `file.read("data/settings.txt")`. `file.readBytes` / `file.writeBytes` handle `bytes`. A literal path outside the folders is `BLD012`, a write to a `read-only` folder `BLD013`; a bad `folders:` entry is `BLD014`.
- Folders: `file.list(path)` (a `list<string>` of the names inside), `file.isFolder(path)`, `file.makeFolder(path)`, `file.copy(from, to)`, `file.size(path)` (bytes, an `integer`). The folder calls accept the bare folder name (`file.list("data")`); `file.makeFolder` and the target of `file.copy` are writes. Each raises when the host cannot do it.
- Command-line programs (`start:` and no `endpoints:`): `env.args()` is the `list<string>` of words after the program's name (`cln run app.cln word1 word2`). `process.run(name, args)`, `process.run(name, args, folder)` and `process.runFor(seconds, name, args)` run a program listed under the manifest's `commands:` (`git: "git"`) and give a `ProcessResult` with `output`, `errors` and `code`; they raise `cannot run <name>: <reason>` when the program could not start. `process.exit(code)` ends the program with that status (0-255). A literal name that is not listed is `BLD016`, a bad `commands:` entry `BLD015`, and `env.args` / `process.*` in a program with `endpoints:` or in browser code is `BLD017`.
- In a handler, `error` is a value: `error.message` (string) and `error.code` (`string?`: `RUN006`–`RUN010` from `json.textToData`, `RUN021` from an `any` conversion, `none` otherwise). `"x" + error` is an error: write `error.message`.
- When the guarded value is used, the handler must leave: `return`, `break`, `continue` or `error(...)` (`SEM024`). `save() onError print(error.message)` is fine on a call whose value is not used.
- Program bugs are traps, not failures: integer division by zero, an index out of range, integer overflow, `!` on `none`, a broken contract. They stop the program and `onError` never sees them. Check first.
- After a library block expression (`User.findOrFail:` with `where:`), `onError:` goes on the line after its block.

## Background and Later
```clean
start:
	later integer total = start countUsers() onError 0
	background sendReport() onError print(error.message)
	print("working")
	print(total)

functions:
	integer countUsers()
		return 10

	void sendReport()
		print("report sent")
```
`later T name = start f()` runs `f()` the first time `name` is read; `background f()` runs after the entry point returns and drops the result. One task runs at a time (no races). Attach `onError` where the task starts.

## JSON and `any`
```clean
string text = "{\"user\": {\"name\": \"Ada\", \"age\": 36}, \"tags\": [\"a\"]}"
any data = json.textToData(text) onError none
string name = data.user.name.asString() onError ""
integer age = data.user.age.asInteger() onError 0
any firstTag = data.tags[0]
any missing = data.nothing
if data.user.age is integer
	print("age is a whole number")
string kind = data.typeName()
pairs<string, any> out = {}
out["name"] = name
out["ok"] = true
string compact = json.dataToText(out)
string pretty = json.prettyDataToText(out)
boolean same = [1, 2] == [1, 2]
```
- Read with dots and brackets (`data.items[0].id`, `data["first name"]`); each read is `any`, and a missing field or element is `none`. There are no path strings (`json.get` was removed).
- Use an `any` only by converting it (`asString()`, `asInteger()`, `asNumber()`, `asBoolean()`, `asList()`, `asPairs()`, `ClassName.fromData(v)`), testing it (`is integer`, `is none`), `typeName()`, `default`, or printing it. Anything else is `SEM023`. A tested variable is narrowed inside the branch.
- Conversions never parse text: an `any` holding `"42"` fails `asInteger()` with `RUN021`.
- `json.textToData` on bad JSON raises `RUN006`–`RUN010`; there is no `tryTextToData`, `encode` or `decode`.

## Description and AI Metadata
```clean
start:
	print(factorial(5))

functions:
	integer factorial(integer n)
		description "Calculates the factorial of n"
		spec "specs/math/factorial.md"
		before:
			n >= 0
		if n <= 1
			return 1
		return n * factorial(n - 1)
```
`description` is the first line of the body; `spec` (a path from the project root) follows it. A `source:` section (with `spec:` and `version:`) marks a whole file as generated from a document.

## Available MCP Tools
- `get_quick_reference` — this guide (call first)
- `get_stack_recommendation` — libraries and file layout for a project type (`web-app`, `api`, `game`, `cli`)
- `get_specification` / `get_feature_spec` — language and library docs (`language/functions`, `libraries/server`, ...)
- `get_architecture` — execution layers, host bridge, memory model
- `check` — type-check (fast, no WASM); `compile` — build WASM; `run` — compile and run; `validate`, `format`
- `parse` — AST as JSON; `diagnostics` — detailed errors; `explain_error`, `list_error_codes`
- `list_functions`, `list_types` — what a source declares; `list_builtins` — built-in functions and methods
- `list_plugins` — installed libraries with their block syntax; `list_ecosystem` — their blocks and bridge functions; `get_plugin_examples`, `list_examples`, `get_app_structure`
- `get_changelog`, `validate_docs`, `doc_coverage`
- `report_error` — draft a GitHub issue (label `compiler-old`) and its `gh issue create` command for a likely bug
- `list_server_diagnostics`, `show_server_diagnostic`, `publish_diagnostic` — runtime failures captured by clean-server

## Workflow
1. Call `get_quick_reference` (this tool).
2. Call `get_stack_recommendation` with the project type.
3. Call `list_plugins` before using any library block (`endpoints:`, `data`, `component:`, ...), and `get_plugin_examples` for real usage.
4. Write spec-correct `.cln` code with the patterns above; look up details with `get_feature_spec`.
5. Call `check` for fast feedback, `compile` / `run` when ready; `explain_error` for any code.
6. If spec-correct code does not compile, call `report_error` (with a minimal `start:` repro), give the user the returned `gh issue create` command, and do NOT write workaround code.
7. For a server runtime failure, call `list_server_diagnostics` first; with the user's OK, `publish_diagnostic` drafts the issue.

Bugs are tracked as GitHub issues labelled `compiler-old` in the repository that owns the fix (`Ivan-Pasco/clean-language-compiler-old`, `clean-server-old`, `cleen-framework-old`, `clean-language-manager-old`); a fixing commit says `fixes #N`.

## Library Syntax Discovery
Libraries (frame.* plugins) add blocks, keywords, types and functions. A single file names them in its first line: `libraries: server, data` (short names; the old `plugins:` block is removed). A project lists them in its `package:` manifest (`plugins: [frame.server, frame.data]` under a `target:`). `list_plugins` shows for each library:
- blocks: `endpoints:`, `data`, `component:`, `migrate`, `transaction:`, ...
- keywords and types: `find`, `where`, `Request`, `Response`, ...
- functions: `server.json`, `db.queryAs`, `ui.updateElement`, ...
- examples readable with `get_plugin_examples`

## Web Application Patterns

### Project layout
```text
main.cln                         package: manifest (targets, plugins, entry, stripChecks)
app/server/main.cln              server entry (start:)
app/server/api/users.cln         endpoints: for one resource
app/server/middleware/           middleware declarations
app/server/routes.cln            routes: (page guards, redirects, error pages)
app/entities/User.cln            domain class (persistence-ignorant)
app/data/UserData.cln            data companion: table, fields, queries:
app/data/reports/                report classes (raw SQL aggregates)
app/data/migrations/             migrate blocks
app/logic/                       business logic shared by endpoints and pages
app/ui/web/pages/                .html pages + .cln companions (load, guard)
app/ui/web/components/           component blocks
app/ui/web/layouts/              layouts with <slot></slot>
app/state/                       page state companions
```

### Endpoints and responses (frame.server)
```clean
libraries: server

class CreateUser
	public:
		string name

endpoints:
	GET "/api/users" :
		list<string> names = ["Ana", "Bo"]
		return server.json(names)

	GET "/api/users/:id" :
		integer userId = req.params.id.toInteger() onError:
			return server.badRequest("id must be a whole number")
		if userId > 1000
			return server.notFound()
		return server.json({ id: userId })

	POST "/api/users" :
		CreateUser input = req.json(CreateUser) onError:
			return server.badRequest("body must be a user")
		if input.name == ""
			return server.badRequest("name is required")
		return server.json({ name: input.name }, 201)

	GET "/api/report.csv" cache(300) :
		res.header("X-Trace", "abc")
		return res.text("a,b\n1,2", "text/csv")
```
- Route header: `METHOD "/path" [roles] cache() csrf() middleware() :` (modifiers optional, in that order). Methods: `GET POST PUT PATCH DELETE STREAM LIVE`.
- Request fields: `req.params.id` (string, checked against the path), `req.query.q` (`string?`), `req.headers`, `req.cookies`, `req.form` (`pairs<string, string>`), `req.body` (bytes), `req.method`, `req.path`, `req.ip`, `req.header(name)`, `req.json(Type)`.
- Responses: `server.json(data, status?)`, `server.html(text, status?)`, `server.redirect(url, status?)`, `server.notFound(msg?)`, `server.badRequest(msg?)`, `server.unauthorized()`, `server.forbidden()`, `server.error(status, msg)`, `res.text(text, type, status?)`, `res.binary(bytes, type)`. Headers: `res.header(name, value)` before the return.
- Every path of a handler returns a response (`FUNC004`).

### One resource per endpoints file
Split `endpoints:` by resource noun, never by HTTP verb. Split a file when it has more than 6 routes, more than 150 lines, or two unrelated resources. Shared middleware and types go in `_`-prefixed files.
```text
app/server/api/
	users.cln          GET/POST/PUT/DELETE /api/users, /api/users/:id
	orders.cln         all /api/orders routes
	auth.cln           login, logout, register
	_middleware.cln    shared guards and logging
	_types.cln         shared request/response classes
	admin/users.cln    /api/admin/users routes
```

### Data access (frame.data)
Three ways to touch persisted data:
1. Reads: `Entity.data.<query>(args)`, a method of the companion's `queries:`.
2. Writes: `Database.save(e)` (insert or update; sets `e.id`), `Database.delete(e)`, `Database.deleteOrFail(e)`, `Database.saveAll(list)`, `Database.deleteAll(list)`; atomic groups in `transaction:`.
3. Raw SQL escape hatch: `db.queryAs(Type):`, `db.query:`, `db.execute:` with `sql:` / `params:` (`$1`, `$2`, ...), used in report classes under `app/data/reports/`.

```clean
libraries: data

start:
	User newUser = User(email: "ana@example.com", status: "pending")
	Database.save(newUser)
	User? existing = User.data.findByEmail("ana@example.com")
	if existing isnt none
		existing.status = "active"
		Database.save(existing)
	list<StatusCount> counts = countByStatus()
	print(counts.length())

migrate "001_create_users":
	up:
		createTable("users", "integer id primary generated", "string email required unique", "string status required")
	down:
		dropTable("users")

class User
	public:
		integer? id
		string email
		string status

class StatusCount
	public:
		string status
		integer total

data UserData:
	table "users"
	fields:
		integer id primary generated
		string email required unique
		string status required
	queries:
		User? findByEmail(string emailAddress)
			return User.first:
				where:
					email == emailAddress

functions:
	list<StatusCount> countByStatus()
		return db.queryAs(StatusCount):
			sql: "SELECT status, COUNT(*) AS total FROM users GROUP BY status"
```
Update = load, change, `Database.save`. Removed forms (compile errors): one-class `data M:`, `M.migrate()`, `Model.insert:` / `update:` / `delete:` blocks, `join:` / `group:` / `having:`, `db.query(sql, json)`, `db.begin()` / `commit()` / `rollback()`. Never repeat a query another function already runs: call it and transform the result. Never build HTML in SQL: query data, render with `html:`.

### HTML generation (frame.ui)
Never build HTML by string concatenation. A function returns HTML with an `html:` block: `{name}` is escaped, `{!name}` inserts raw HTML (fragments from other `html:` blocks). Placeholders hold names or field paths only.
```clean
libraries: ui

start:
	list<string> titles = ["One", "Two"]
	string cards = ""
	iterate title in titles
		cards = cards + renderCard(title, "text")
	print(renderPage("Home", cards))

functions:
	string renderCard(string title, string description)
		html:
			<div class="card">
				<h3>{title}</h3>
				<p>{description}</p>
			</div>

	string renderPage(string title, string itemsHtml)
		html:
			<main>
				<h1>{title}</h1>
				<div class="grid">{!itemsHtml}</div>
			</main>
```
- `html:` ends the function and returns the HTML (code after it is `SEM028`); `html var="name":` stores it in a variable instead.
- Directive values are quoted (`cl-if="isOpen"`), never braced.

### Pages, components and events
Pages are `.html` files under `app/ui/web/pages/` (`blog/[slug].html` is `/blog/:slug`); `<page layout="main"></page>` picks a layout from `app/ui/web/layouts/`. A companion `.cln` with the same name gives the data: `load()` returns a pairs whose keys become template names, `guard()` returns `server.redirect(url)` to block or `none` to allow. Path values are text.
```text
app/ui/web/pages/blog/[slug].cln     companion (load, guard)
app/ui/web/pages/blog/[slug].html    <page layout="main"></page>
                                     <article><h1>{title}</h1></article>
```
```clean
libraries: ui, server

functions:
	any load(Request request)
		string slug = request.params.slug.asString() onError ""
		return { title: slug, published: true }
```
A component is a `component Name:` block (tag `<name>` in kebab case) with sections in order: settings (`client = "on"`), `inputs:`, `state:` (with `computed:`), `functions:` (event handlers too), `html:`. Event attributes name a function: `onclick="save"`, `onsubmit.prevent="save"`. There is no `events:` section and no JavaScript.
```clean
libraries: ui

component CounterButton:
	client = "on"

	state:
		integer clicks = 0

	functions:
		void increment()
			clicks = clicks + 1

	html:
		<button onclick="increment">Clicked {clicks} times</button>
```
