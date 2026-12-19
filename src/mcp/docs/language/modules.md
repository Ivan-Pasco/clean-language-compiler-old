# Modules and Imports

**Status:** Old toolchain (compiler 0.33.211)
**Mirrors:** new specs `language/modules.md` (working specs copied 2026-12-04)
**Audience:** Clean programmers splitting a program into several files
**Scope:** Modules, the `import:` section, how a multi-file program is built, built-in modules, library scope, visibility and name clashes

**In short:** every `.cln` file is a module. A file uses another file by listing its path from the project root in its `import:` section: `app/utils`. Its public functions and state are then written with the file name in front: `utils.add()`. A file sees only what it imports. Libraries are never imported: they are named in the `libraries:` line. Only public names cross from one file to another.

**The `import:` section is only for Clean source files.**

- `import:` names other `.cln` files of the project, by their path from the project root.
- An import never names a library. `import: frame.server` is `IMPORT002`, with the help that libraries are named in the file's `libraries:` line.
- Libraries (`server`, `data`, `ui`, ...) are activated by the file's `libraries:` line, or by the `plugins:` list of a target in the package manifest ([Library Scope](#library-scope)).

## Module Definition

**Every `.cln` file is a module, named by its path from the project root.** The file `app/utils.cln` is imported as `app/utils`, and its file name `utils` is the prefix its public names are called with.

```clean
// file: app/utils.cln

functions:
	public:
		integer add(integer a, integer b)
			return a + b

		integer multiply(integer a, integer b)
			return a * b
```

> **Decided:** an imported file's names are called with its file name in front, `utils.add()` (decision 2.2, batch 2).

## Importing Modules

**An import line brings in a file's classes and its public functions and state.** Functions and state are written **through the file name**; the short name alone is not in scope:

```clean
// file: main.cln
import:
	app/utils

start:
	print(utils.add(5, 3))         // 8
	print(utils.multiply(4, 2))    // 8
```

Writing `add(5, 3)` here is `FUNC001` "Function 'add' is not in scope". Class names are used without a prefix.

### Import Section Syntax

**One path per indented line, from the project root, without quotes.** The `.cln` ending is optional: `app/utils` and `app/utils.cln` name the same file.

```clean
import:
	app/utils
	app/data/models.cln

start:
	print(utils.add(1, 2))
	print(models.describe(4))
```

**A nickname is only for two imports with the same file name, and then each needs one.** Two files `text/strings.cln` and `other/strings.cln` would both be called `strings`, so each gets a nickname with `as`:

```clean
import:
	app/text/strings as textStrings
	app/other/strings as otherStrings

start:
	print(textStrings.shout("hi"))
	print(otherStrings.shout("hi"))
```

These forms are errors:

| Import line | Error |
|-------------|-------|
| `"app/utils.cln"` | `SYN002` "Import paths are written without quotes, from the project root: write `app/utils` and call `utils.name()`" |
| `data.models` | `SYN002` "Import paths use `/`: write `data/models`" |
| `app/utils.add`, `app/utils.add as plus` | `SYN002` "Single-function imports were removed: import `app/utils` and call `utils.add()`" |
| `app/utils as U` (no other `utils`) | `SYN002` "A nickname is only for two imports with the same file name: write `app/utils` and call `utils.name()`, not `U.name()`" |
| two paths ending in `strings`, no nicknames | `SYN002` "Two imports end in the file name `strings`: give each a nickname, `... as stringsTwo`" |
| `math` | `IMPORT002` "`math` is a built-in module: it needs no import" |

**Other rules:**

- There is no single-line form: `import "utils.cln"` is `SYN002` "Expected ':' after 'import'. Use the block form". `import: utils` on one line is also `SYN002`.
- An item listed twice in one `import:` section is `IMPORT004` "Duplicate import item".
- Relative paths (`./utils`, `../lib/utils`) are not import paths.

> **Decided:** imports are unquoted paths from the project root, with no `../` and no single-function imports; a nickname (`as`) only, and then required, when two imports share a file name (decision 2.3, batch 2).

## Multi-File Compilation

**A program is the entry file plus every file its imports reach, plus every `.cln` file in the `shared:` folders of the package manifest.** The compiler starts from the file it is given and follows `import:` lines. Both `cln build` and `cln compile` resolve imports.

```bash
# Build a multi-file program from its entry file
cln build main.cln -o app.wasm

# compile also follows imports
cln compile main.cln -o app.wasm

# An optimization level
cln build main.cln -O3
```

When the file given is a package manifest (first line `package:`), the compiler reads its `entry:` and `shared:` settings and compiles the entry module; the manifest itself is never compiled. Its `stripChecks: true` line removes the `after:` and `always:` checks from every build of the project, whichever file the build starts from ([Contracts §6](types/contracts.md#6-runtime-cost-and-stripchecks)).

**`shared:` only says which folders are compiled with the program.** Their files are compiled, and libraries find their pages, components and data models there, but a file of a `shared:` folder is a file like any other: a file that uses its names lists it in `import:`, its functions are called through its file name (`utils.add()`), and its classes keep their names (`Box(2)`). A file of the program that uses a name of another file it does not import is `SEM020` ("Class 'Box' is declared in app/lib/Box, which this file does not import"); `cln migrate` adds the import and the file name.

> **Not ported (class D):** new compiles every `.cln` file under `app/` plus the library sources in `clean.lock`; `cln build` takes no file argument and has no `-L` or `-O` flags. This needs the new project model (batch 2 "Not ported"). Gap MOD-08.

### Named Folders

**The manifest's `folders:` list names the only folders the program's `file.*` calls can use** (decision 05). Each line is a name, a path from the project root, and `read-only` when the program may only read there:

```clean
package: PhotoApp
	version: "1.0.0"
	folders:
		uploads: "data/uploads"
		config: "config" read-only

	target: server
		plugins: [frame.server]
		entry: app/server/main.cln
```

- A file path starts with a folder name: `file.read("uploads/cat.jpg")`. How paths are checked is in [File Module](stdlib/core.md#file-module).
- With no `folders:` list, or with no manifest, the program has one writable folder: `data`, at `data/`. A list replaces it; `data` is only there when listed.
- A name is one lowercase word, listed once. A path is relative and has no `..`. Anything else is `BLD014`.
- The compiler writes the list into the program (a `clean:folders` section), and the server keeps every file call inside it. Where each folder is on disk can be changed by the operator ([File Module](stdlib/core.md#file-module)).

### Command-Line Programs

**A program with `start:` and no `endpoints:` is a command-line program** (decision 06, compiler 0.33.260 and clean-runner 0.2.16). There is no setting for it: the kind of program follows from its blocks. It runs with `cln run` (which runs it with clean-runner), starts at `start:` and ends when `start:` ends. Only a command-line program can read its command words (`env.args()`), run other programs and choose its exit code (`process.*`, [Process Module](stdlib/core.md#process-module)); a program with `endpoints:`, or browser code, that calls them is `BLD017`.

**The manifest's `commands:` list names the only programs it can run.** Each line is a name the code uses and the program it starts, found on the `PATH`:

```text
package: Specs
	version: "0.1.0"
	folders:
		here: "."
	commands:
		git: "git"
		cargo: "cargo"
```

- `process.run("git", ["status"])` starts `git`; a name not in the list is refused (`BLD016` when the name is a literal, a failure when it is built at run time).
- A name is one lowercase word, listed once; the program is a non-empty text with no spaces. Anything else is `BLD015`. With no `commands:` list the program can run nothing.
- The compiler writes the list into the program (a `clean:commands` section) and clean-runner refuses anything else.
- **Folders start where the program is run.** For a command-line program a folder's path is taken from the folder the user runs it in, not the project folder: `here: "."` above is "the folder I was started in". Paths still stay inside the named folders.

### Module Resolution

**An import path is looked up once, from the project root, exactly as written.** The project root is:

1. the folder of the package manifest the build starts from; otherwise
2. the nearest folder above the entry file that holds a manifest `main.cln` (first line `package:`); otherwise
3. the entry file's folder.

There are no other search folders: not the importing file's folder, the entry folder, `lib/`, `modules/`, `src/`, the manifest's `shared:` folders or `-L` folders, and no `name/mod.cln` or `name/index.cln`.

**A missing file is always `IMPORT002`.** "No file `app/nothere.cln` under the project root". When the file exists only under one of the old search folders, the message names the root path to write: "No file `x.cln` under the project root: imports are paths from the project root, write `lib/x`".

### Dependency Graph

**The compiler compiles dependencies first.** It builds a dependency graph of all modules and compiles them in topological order, dependencies before dependents.

```text
main.cln → mathHelpers.cln → utils.cln
         ↘ data.cln
```

Here `utils.cln` is compiled first, then `mathHelpers.cln` and `data.cln`, and finally `main.cln`.

**Only the program's entry file has `start:`.** Importing a file never runs code. A `start:` in an imported file is `IMPORT006` "Only the program's entry file has `start:`; `counter.cln` is imported", with the help "Move this code into a public function of the file and call it from the entry file's `start:`".

This holds for the files of the manifest's `shared:` folders and of a library's own folders (such as `app/server/`) too: only the entry file has `start:`. An app that creates its tables at start names its server file as the entry (`entry: app/server/main.cln`); its pages are still found in the `shared:` folders.

> **Decided:** `shared:` folders do not make names usable without an import, and `start:` only in the entry file applies to their files too (MOD-19, decision 2.4 of batch 2).

```clean
// file: app/counter.cln
functions:
	public:
		integer one()
			return 1
```

```clean
// file: main.cln
import:
	app/counter

start:
	print(counter.one())     // 1
```

**A file sees only what it imports.** If `main.cln` imports `app/mathHelpers`, and `mathHelpers.cln` imports `app/utils`, then `main.cln` cannot call `utils.add()` until it lists `app/utils` itself. Using it is `SEM002` "'utils' is not imported in this file, so 'utils.add' is not in scope".

> **Decided:** only the entry file may have `start:`; a `start:` in an imported file is an error (decision 2.4, batch 2).

### Circular Dependencies

**Two modules that import each other, directly or through others, are `IMPORT001`.**

```clean
// file: app/a.cln
import:
	app/b    // a imports b

// file: app/b.cln
import:
	app/a    // b imports a — IMPORT001
```

The message is `Circular dependency detected: a (...) -> b (...) -> a (...)`, with the help to remove one of the imports or move what both share into a third module.

## Built-in Modules

**Built-in modules need no import.** Their functions are available in every file by their module name.

| Module | Description |
|--------|-------------|
| `math` | Mathematical functions (sin, cos, sqrt, etc.) |
| `string` | String manipulation |
| `list` | List creation utilities |
| `file`, `fs` | File I/O operations |
| `http` | HTTP client functions |
| `time` | Current time |
| `json` | JSON parsing and serialization |
| `input` | Console input (`input.integer()`, `input.number()`, `input.yesNo()`) |
| `crypto`, `jwt` | Hashing and tokens |
| `validator` | Value checks |
| `env` | Environment variables |

```clean
start:
	print(math.sqrt(16.0))
	print("hello".toUpperCase())
	list<integer> nums = list.range(1, 3)
	print(nums.length())
```

**Listing a built-in module in `import:` is `IMPORT002`**: `import: math` gives "`math` is a built-in module: it needs no import".

> **Decided:** module names are reserved as names: `integer math = 3` is `SYN009` (decision 2.12, gap MOD-12).

## Library Scope

**A library's blocks and functions are usable in a file when the library is active for it.** Two things activate a library:

1. **The file's `libraries:` line**, the first section of the file, with short names:

    ```clean
    libraries: server, data
    ```

2. **A target in the package manifest.** A `main.cln` whose first line is `package:` lists plugins per target by their full names; they apply to the whole build:

    ```clean
    package: Demo
    	shared: [app/logic/]

    	target: server
    		plugins: [frame.server, frame.data]
    		entry: app/main/entry.cln
    ```

**A library is never imported.** An `import:` line naming one is `IMPORT002`.

> **Not ported (class D):** new uses `clean.toml [folders]` (libraries per folder, longest prefix wins), with `LIB017`, `LIB018`, `LIB020`. Old has neither `clean.toml` nor these errors; `[folders]` needs the new architecture (batch 2 "Not ported"). Gap MOD-13.

## Visibility Model

**Functions, fields and methods are private unless declared inside a `public:` sub-section; classes are always public.** The classes of an imported module are used by their own name (`Circle c = Circle(2.0)`). There is no `module.Type` syntax: `shapes.Circle c = ...` is `SYN001`.

**State is private unless declared under `public:` in `state:`.** A public state variable can be read and watched by an importing file; assigning it (`counter.limit = 20`) or changing it in place is `STATE007`, so the change goes through one of the owner's public functions. A private one is `SEM005`.

```clean
// file: app/counter.cln
state:
	integer calls = 0          // private
	public:
		integer limit = 10     // visible to importers
```

> **Decided:** state keeps `public:`; it means readable and watchable by importing files (decision 3.3, STA-03, settles the reading half of MOD-16).

```clean
// file: app/mymodule.cln
functions:
	public:
		integer publicFunc()
			return helperFunc() * 2

	// Private by default
	integer helperFunc()
		return 42
```

**Private names cannot be used from other modules:**

```clean
// cln migrate: keep (fails: SEM005)
// file: main.cln
import:
	app/mymodule

start:
	integer x = mymodule.publicFunc()    // OK
	integer y = mymodule.helperFunc()    // fails: SEM005 — 'helperFunc' is private and cannot be accessed from outside 'mymodule'
```

## Name Clashes

**Imported modules never clash.** Two modules may each declare a public `message()`; they are reached as `greetings.message()` and `farewells.message()`. A file's own `add` and an imported `utils.add` also live side by side.

**Files of the manifest's `shared:` folders are no exception.** Each is reached through its own file name, so two of them may each declare a public `message()`.

**Two files may each declare a class with the same name.** Classes are written without a file name, so the name a file writes reaches the one class it sees: its own, or the one of the file it imports. If `app/invoice.cln` and `app/report.cln` both declare `Row`, each file uses its own `Row`, and a file that imports only `app/invoice` uses that file's `Row`. A file that sees both, because it imports both files or declares `Row` itself and imports one of them, cannot use the name: each use is `IMPORT005` "'Row' is declared in both 'app/invoice.cln' and 'app/report.cln'". Importing both files without using `Row` is fine.

> **Decided:** both declarations are allowed and only a use of the shared name is an error, `IMPORT005` at the use; nothing is chosen silently (decision MOD-17, batch 2 Group 1).

## Example: Multi-File Project

```clean
// file: app/utils.cln
functions:
	public:
		integer add(integer a, integer b)
			return a + b

		integer multiply(integer a, integer b)
			return a * b

		integer doubleValue(integer n)
			return n * 2
```

```clean
// file: app/mathHelpers.cln
import:
	app/utils

functions:
	public:
		integer square(integer n)
			return utils.multiply(n, n)
```

```clean
// file: main.cln
import:
	app/utils
	app/mathHelpers

start:
	print(utils.add(10, 5))           // 15
	print(mathHelpers.square(4))      // 16
	print(utils.multiply(mathHelpers.square(4), 2))   // 32
```

Build it with:

```bash
cln build main.cln -o app.wasm
```
