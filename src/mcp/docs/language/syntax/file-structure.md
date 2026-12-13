# File Structure

**Status:** Old toolchain (compiler 0.33.211)
**Mirrors:** new specs language/syntax/file-structure.md (working specs copied 2026-12-04)
**Audience:** Clean developers, compiler maintainers.
**Scope:** The top-level sections of a `.cln` file and the order they must appear in.
**Related:** [Semantic Rules — SYN007](../semantics.md), [Specification 08 — File Structure (archived)](../../archive/specification-1.0/08-file-structure.md), [Specification 09 — Build Configuration (archived)](../../archive/specification-1.0/09-build-configuration.md), [Modules and Imports](../modules.md).
**Gap report:** [convergence/gaps/file-structure.md](../../../convergence/gaps/file-structure.md)

**In short:** a `.cln` file is a list of top-level sections, such as `libraries:`, `import:`, `start:` and `functions:`. Every section is optional. Sections with a fixed place must appear in a fixed order; plugin blocks and a few old-only sections may sit anywhere at the top level. No loose code may sit outside a section.

**Sections that are present appear in this order.** A section out of order is `SYN007` ([Semantic Rules](../semantics.md)).

| Order | Section | Purpose |
|-------|---------|---------|
| 1 | `libraries:` | The libraries this file uses, on one line: `libraries: server, data` |
| 2 | `import:` | Other `.cln` files of the project, one path per indented line ([Modules](../modules.md)) |
| 3 | `source:` | AI-integration provenance (at most one per file) |
| 4 | `start:` | Where your program begins running (entry file only) |
| 5 | `state:` and `constant:` | Variables that persist and can be watched, and named values fixed at build time (at most one of each per file, in either order) |
| 6 | `can <Name>:` | Capabilities |
| 7 | `class` | Your own types |
| 8 | `functions:` | Reusable helper functions. Several `functions:` blocks are allowed |
| 9 | `watch <name>:` | Reactive observer of a `state:` variable |
| 10 | `tests:` | Test blocks run by `cln test` (several are allowed) |

> **Decided:** `start:` stays after `libraries:`, `import:` and `source:` (decision 2.1).

**`libraries:` names the libraries a file uses.** It is one line, the first section of the file. Each name is a short name meaning the plugin `frame.<name>`: `server`, `data`, `ui`, `auth`, `canvas`, `client`, `jobs`, `locale`, `mcp` (`storage` is retired: its functions are now `file.*`, decision 05).

```clean
libraries: server, data
```

- The old `plugins:` block is removed. Writing it is `SYN002`: "`plugins:` was removed: write `libraries: server` as the first section".
- A full name is `SYN002`: `libraries: frame.server` gives "a library is named by its short name: write `server`, not `frame.server`".
- The package manifest's `target:` `plugins: [frame.ui, ...]` list is not a source file and keeps its form ([Modules — Library Scope](../modules.md#library-scope)).

**Some blocks have no fixed place.** They may appear anywhere at the top level, before, between or after the sections above:

| Section | Purpose |
|---------|---------|
| plugin blocks | Blocks contributed by the libraries in `libraries:`, such as `endpoints:`, `data` and `component:` |
| `external:` | WASM import declarations (plugin source) |
| `validator <Name>:` | A rule set, checked with `Name.check(input)` ([Validator](../../libraries/validator.md)) |

> **Not ported (class D):** the new spec lets each library's `library.toml` fix the position of its blocks, defaulting to between `functions:` and `watch`. The old toolchain has no `library.toml` and no position rule for plugin blocks; it already accepts the default position. Gap FS-09.

**Build settings live in the package manifest, not in a code file.** `stripChecks: true` in the manifest (the `main.cln` whose first line is `package:`) removes the `after:` and `always:` checks from the whole project; `cln compile --release` does the same for one build ([Contracts §6](../types/contracts.md#6-runtime-cost-and-stripchecks)). The old `build:` block is `SYN002` ("The `build:` block was removed: write `stripChecks: true` in the package manifest ..."); `cln migrate` deletes a `build:` block that sets `stripChecks = false` and lists one that sets `true` as a to-do (rule `build-block`). A `screen Name:` block is `SYN002` too: a screen is a file of its own ([State](../state.md)).

> **Decided:** `stripChecks` is a package-manifest setting and the `build:` block is removed (decision 01, later decisions 2026-12-10, FS-11). `external:` stays: it is how plugin source declares the host functions it imports (new's library declarations are class D).

**`constant:` is a top-level section** with `state:`, after `start:` ([Apply-Blocks — Constants](apply-blocks.md#constants)). A second `constant:` section is `SYN002`.

> **Decided:** the top-level `constant:` section is ported; its place follows the old order: after `start:`, with `state:` (decision 3.1, FS-04; batch 1 2.1 keeps `start:` near the top).

**A file has at most one `start:` block.** A second `start:` block is `SYN012`: `A program has one 'start:' block; the first is declared at line 1`, with the help `Merge the statements into a single 'start:' block`.

**Only the program's entry file has `start:`.** A `start:` in an imported file is `IMPORT006` ([Modules — Dependency Graph](../modules.md#dependency-graph)); a file joined by the manifest's `shared:` folders is not imported and keeps its `start:`. A file with no `start:` block still compiles; running it fails with `No start/main function found`.

**Plugin blocks sit at the top level too.** Libraries listed in `libraries:` contribute blocks such as `endpoints:`, `data` and `component:`. They may appear at any position in the file.

**Library declarations do not exist in the old toolchain.** `compiletime function`, `handles block` and `host interface` are not accepted in any file (`compiletime function ...` inside `functions:` and `host interface` at the top level are syntax errors). Plugins in the old toolchain are written as plugin source plus a `plugin.toml`, outside the language's section model.

> **Not ported (class D):** the new spec allows these three declarations, between `functions:` and `watch`, in a library's own files; they need the new library architecture (batch 1, Group 3). Gap FS-08.

## Why Order Matters

Clean Language enforces section order to keep code consistent and readable. When you open any `.cln` file, you always know where to find each section.

If a section is out of order, the compiler reports `SYN007`, names both sections, and repeats the expected order in the help line:

```text
error[SYN007]: `libraries:` must come before `import:`
error[SYN007]: `can` must come before `class`
error[SYN007]: `functions:` must come before `tests:`
  help: Expected section order: libraries:, import:, source:, start:, state: and constant:, can, class, functions:, watch, tests:
```


## A Complete Example

A file that uses several sections in the correct order (compiles with 0.33.211 when `app/utils.cln` and `app/mathHelpers.cln` exist; `cln test` passes):

```clean
libraries: server

import:
	app/utils
	app/mathHelpers

start:
	print("Hello, World!")
	integer result = utils.add(5, 3)
	print(result)
	print(mathHelpers.square(4))

state:
	integer count = 0
	string username = ""

class Point
	integer x = 0
	integer y = 0

functions:
	integer double(integer n)
		return n * 2

tests:
	"double doubles a number": double(2) == 4
```

## What Can't Go at the Top Level

**Only the sections listed above can appear at the top level.** Loose statements — assignments, function calls, loops — go inside a block.

```clean
// cln migrate: keep (fails: SYN002)
// ❌ Invalid - can't have loose code at top level
integer x = 5
print("hello")

// ✅ Valid - code goes inside start: block
start:
	integer x = 5
	print("hello")
```

The invalid form is reported as `SYN002: Unexpected identifier at top level: "integer"`, with the help `Expected 'functions:', 'class', 'start:', or framework block`.
