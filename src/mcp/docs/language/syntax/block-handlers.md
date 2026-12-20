# Block Handlers

**Status:** Old toolchain (compiler 0.33.236)
**Mirrors:** new specs language/syntax/block-handlers.md (working specs copied 2026-12-04)
**Audience:** Plugin authors, and app developers who want to know what happens to a block such as `endpoints:`
**Scope:** How a plugin declares the blocks it handles, how the compiler finds the plugin for a block, what the plugin receives and returns, the errors around expansion, and how to test a plugin
**Related:** [Plugin Compiler Contract](../../../spec/framework/plugin-contract.md), [Plugin contracts v2/v3](../../../spec/framework/contracts/), [Typed emission](../../../spec/framework/contracts/typed-emission.md), [Modules — Library Scope](../modules.md#library-scope), [File structure](file-structure.md), [Apply-blocks](apply-blocks.md), [Error codes](../../platform/error-codes.md)

**In short:** in the old toolchain a library is a **plugin** (`frame.server`, `frame.data`, …). A plugin adds its own block syntax, such as `endpoints:` or `data UserData:`, by listing the block names in its `plugin.toml` and exporting an `expand` function from its `plugin.wasm`. The plugin is a Clean program compiled to WebAssembly. The compiler runs it at build time, inside the compiler, hands it the block as text and puts the code it returns in place of the block. That code is then type-checked like code written by hand.

A **block** is a top-level or nested `name:` section whose name a loaded plugin registers. The compiler does not parse the block's body; it hands the body to the plugin.

**Where plugins run.** Plugins run inside the compiler, in a WebAssembly sandbox. There are three steps, all in one `cln compile`:

1. The parser keeps each plugin block as raw text with its name, header attributes and location.
2. For each block, in source order, the compiler calls the plugin's `validate` export (if it has one), then its expand export.
3. The returned code is spliced in and compiled with the rest of the program. A block the returned code contains is expanded on the next pass.

The formal interface (manifest fields, WASM signatures, v3 typed emission, lifecycle slots) is in the [Plugin Compiler Contract](../../../spec/framework/plugin-contract.md) and [`contracts/`](../../../spec/framework/contracts/). This page describes what a plugin author and an app developer see.

---

## 1. Declaring a Block Handler

**A plugin declares its blocks in `plugin.toml`, not in Clean source.** `[handles].blocks` lists the block names; `[exports]` names the WASM exports that handle them.

```toml
[plugin]
name = "acme.greet"
version = "0.1.0"

[compatibility]
min_compiler_version = "0.33.236"

[handles]
blocks = ["greet"]

[blocks.greet]
attributes = ["style"]       # allows `greet style="loud":`

[exports]
expand = "expand"
validate = "validate"

[lifecycle]
module_helpers_are_roots = true
```

The plugin source is ordinary Clean. The simplest form (the v1 string ABI) exports two functions that each take three strings — the block name, the attributes and the body — and return a string:

```clean
// src/main.cln of the acme.greet plugin
functions:
	string validate(string blockName, string attributes, string body)
		if body.trim() == ""
			return "greet: write a name below greet:"
		return ""

	string expand(string blockName, string attributes, string body)
		string who = body.trim()
		if attributes.contains("loud")
			who = who.toUpperCase()
		return "print(\"Hello, {who}!\")"

tests:
	"expands to a print": expand("greet", "", "Ana") == "print(\"Hello, Ana!\")"
	"reads the style attribute": expand("greet", "\{\"style\":\"loud\"\}", "Ana") == "print(\"Hello, ANA!\")"
	"rejects an empty body": validate("greet", "", "") == "greet: write a name below greet:"
```

`cln compile src/main.cln -o plugin.wasm` builds it; when `plugin.toml` sits beside the output, the compiler also stamps `[build] built_with_compiler`. The plugin is installed under `~/.cleen/plugins/<name>/<version>/` (`plugin.toml` + `plugin.wasm`).

**Rules:**

- `[handles].blocks` lists every block name the plugin handles. If it is not empty, `[exports].expand` must name an export of `plugin.wasm`.
- `[exports].validate` is optional. It takes the same three strings as `expand` and returns `""` when the block is fine, or an error message.
- The words the editor highlights and completes come from the `[language]` section of `plugin.toml`; no export provides them.
- A plugin must have a `[lifecycle]` section; without one the loader refuses it with `PLUGIN010` ("has no [lifecycle] section").
- **v1 and v3.** The v1 ABI above returns Clean source text. Every official `frame.*` plugin uses the v3 ABI instead: `[compatibility] expansion_version = "3.0.0"`, one export `expand_block_typed` named per block in `[blocks]`, and the program built through compiler-provided emission functions ([Typed emission](../../../spec/framework/contracts/typed-emission.md)). A plugin is all v1 or all v3. A plugin that declares a newer `expansion_version` than the compiler supports is `PLUGIN006`.
- The plugin name is a dotted lower-case identifier. The `frame.` prefix is for the official plugins.

> **Not ported (class D):** new declares a handler in library source with `compiletime function IR name(BlockAST source)` and `handles block "name" with name`. Old has neither keyword; declarations live in `plugin.toml` (batch 1, Group 3; gaps FS-08, FUN-15). Gap BH-01.

---

## 2. Block Name Resolution

**A block resolves through the plugins loaded for the build, never through an import.** A plugin is loaded when it is named in:

1. **the file's `libraries:` line**, the first section of the file. A short name means the official plugin `frame.<name>`: `libraries: server, data`. A third-party plugin is named by its full dotted name: `libraries: acme.greet`. Writing `frame.server` there is `SYN002` ("a library is named by its short name").
2. **a target of the package manifest** (`main.cln` starting with `package:`), as `plugins: [frame.server, frame.data]`, for the whole build ([Library Scope](../modules.md#library-scope)).

A plugin that is named but not installed is `PLUGIN001` ("Plugin 'frame.nosuch' not found"). Naming a plugin in `import:` is `IMPORT002`.

```clean
libraries: server

endpoints:
	GET "/hi" :
		return server.json({ ok: true })
```

Resolution then follows these rules:

1. **Single plugin.** If one loaded plugin registers the name, its handler runs.
2. **Several plugins.** If two loaded plugins register the same block name, the build stops when the plugins are loaded, whether or not the block is used: `PLUGIN002` "Registration conflict for 'greet:': already handled by 'frame.greet', cannot register 'acme.dup'".
3. **No plugin.** A top-level block that no loaded plugin handles is `PLUGIN023` at the block, whether or not the file has a `libraries:` line: "No library handles block 'greet:'. Name the owning library in the file's `libraries:` line or remove the block".
4. **Empty body.** A block with no indented lines has an empty body; the next top-level section is never taken as its body.

```clean
// cln migrate: keep (fails: PLUGIN023)
greet:
	World

start:
	print("x")
```

Inside `start:` or a function body, a `name:` line is a plugin block only when a loaded plugin registers `name`; otherwise it is an [apply-block](apply-blocks.md) that calls a function `name` for each line.

> **Decided:** plugins are old's library mechanism, so the codes are old's `PLUGIN` codes where new has `LIB` codes: an unresolved block is `PLUGIN023` (new `LIB020`), two plugins claiming a name is `PLUGIN002` at plugin load (new `LIB018`), a reserved name is `PLUGIN024` (new `LIB021`). Decision 1.10; feedback asks new to define them.

> **Not ported (class D):** new checks name conflicts per folder scope (`clean.toml [folders]`, gap MOD-13); library packages and `library.toml` need the new architecture.

**Block headers.** Besides `name:`, a block header may carry:

- a name or text after the block keyword: `data UserData:`, `greet "Title":`. The plugin receives it as the attribute `model_name`. A plugin keyword may also open a block with no colon (`data User` in frame.data);
- header attributes `name="value"` before the colon, only those the block lists in `[blocks.<name>].attributes` (`html var="card":`), also after header text (`greet "Title" style="loud":`). Any other `name=` there, or the same one twice, is `SYN002` ("`color` is not a header attribute of the `greet` block").

**Qualified names.** Not available in the old toolchain. A block name is one word; `hello.query:` at the top level is `SYN002` ("An apply block like `hello.query:` must be inside `start:` or a function body").

> **Not ported (class D):** new looks up dotted block names (`data.query UserQuery:`) as one exact string, a name a library package registers; old plugins register one-word names.

**Name reservation.** The core sections (`import`, `start`, `state`, `functions`, `tests`, `class`, `watch`, `source`, `external`, …), every keyword and every core type name are reserved. A `plugin.toml` that registers one is refused when the plugin loads: `PLUGIN024` ("Plugin 'acme.dup' registers the block name 'state:', which the language reserves").

---

## 3. The `BlockAST` Type

Not available in the old toolchain. A plugin receives the block as **text**, not as a typed tree. A v1 `expand` (and `validate`) gets three strings:

| Argument | Content |
|---|---|
| block name | The registered name, without the colon: `"greet"`. |
| attributes | `""` when the block has none; otherwise a JSON object of the header text, header attributes and `@` attributes (§3.1): `{"style":"loud"}`, `{"model_name":"Title"}`. |
| body | The block's lines as written, with the block's own indentation removed (deeper lines keep their extra tabs). The body is not parsed, but it is tokenized with the rest of the file, so an unterminated string inside it is `SYN004`. |

A v3 plugin's `expand_block_typed` receives the same name, attributes and body, plus an emission context, and its attributes also hold `"__file"` and `"__line"` of the block header ([Typed emission §2.2](../../../spec/framework/contracts/typed-emission.md)). There are no data files passed in; the plugin cannot read project files (§7).

> **Not ported (class D):** new passes a typed `BlockAST` (`name`, `arguments`, `body` of `BlockNode`s, `attributes`, `span`, `files`). It needs the new block-handler architecture. Gap BH-07.

### 3.1 Block Attributes

A block's attributes reach the plugin in the attributes JSON. The old toolchain has three sources:

- **Header attributes** before the colon, declared by the plugin (§2): `greet style="loud":` gives `"style":"loud"`.
- **Header text** after the block keyword: `greet "Title":` gives `"model_name":"Title"`.
- **`@` lines** above the block: `@auth` gives `"auth":true`; `@cache(ttl: 300)` gives `"cache":"ttl: 300"` (the text inside the parentheses).

```clean
libraries: acme.greet

@cache(ttl: 300)
greet style="loud":
	Ana
```

Here the plugin receives `{"cache":"ttl: 300","style":"loud"}`. No official `frame.*` plugin reads `@` attributes.

> **Not ported (class D):** new writes an attribute as a keyword line at the top of the block body (`deprecated "Use X instead"`) and has no `@` sigil; those lines reach the handler through the typed `BlockAST` (§3), which needs the new block-handler architecture. Header attributes before the colon stay (`html var="card":`, decided Old, gap UI-26).

### 3.2 Structured Lines (`BlockLine`)

Not available in the old toolchain. The body arrives as one string; the plugin splits and reads the lines itself (the official plugins scan the text line by line).

> **Not ported (class D):** new hands each DSL line over as tokens. Gap BH-09.

---

## 4. The `IR` Return Type

Not available in the old toolchain. What a plugin returns depends on its ABI:

- **v1:** Clean source text. It may be statements (`print("Hello, Ana!")`) or a small program with its own sections (`functions:` with helper functions the user's code then calls). `""` means the block adds nothing. The compiler parses the text and inserts it where the block was. If the text does not parse, the block fails with `PLUGIN003` "plugin output is neither a program (…) nor statements (…)", quoting the output.
- **v3:** nothing as a value. The plugin builds functions, classes, statements and expressions by calling the compiler's emission functions (`_emit_function`, `_emit_class_full`, `_emit_statement_into_start`, `_emit_stmt_from_source`, …), whose set is fixed by [Typed emission](../../../spec/framework/contracts/typed-emission.md); its return value is `0` for success.

**Rules:**

- The expansion is type-checked after it is inserted, exactly like code written by hand; the compiler never type-checks the raw block body.
- A top-level block's code runs at program start, **before** the user's `start:` body, in block order, so registrations (routes, jobs, migrations) are in place when `start:` runs. A block inside `start:` or a function body is replaced in place.
- Code the plugin returns may itself contain plugin blocks; they are expanded on the next pass. A block still being produced after 8 passes is `PLUGIN011` ("keeps producing framework blocks … a plugin must not re-emit its own block").

```clean
libraries: acme.greet

start:
	print("start")

greet:
	Ana
```

With the plugin of §1 this prints `Hello, Ana!` and then `start`.

> **Not ported (class D):** new returns a typed `IR` value built only through the closed `ir.*` builder API. Old v3 typed emission is the nearest equivalent. Gap BH-10.

---

## 5. Span Preservation

Not available in the old toolchain as a plugin-controlled feature.

- An error in validating or expanding a block is placed at the block header (file, line, column).
- In a v3 plugin, a user-written fragment the plugin passes through (`_emit_stmt_from_source` with its offset) keeps the user's location: `return server.json({ ok: true }, "x")` inside a route is `SEM001` at that line and column.
- An error in code the plugin generated (a v1 plugin's returned code, a v3 plugin's emitted statements) is placed at the header of the block it was generated for, with a note naming the plugin and the line of its output: `in the code plugin 'acme.greet' generated for this block (line 3:11 of its output)`.

> **Not ported (class D):** new carries a span on every IR node and lets the handler set it with `ir.withSpan`. Gap BH-11.

---

## 6. Diagnostics from Compile-Time Functions

**A plugin reports a problem with the user's block as an error; it has no warnings of its own in v1.**

- **v1:** `validate` returns a message: `error[PLUGIN003]: Plugin error: Plugin 'acme.greet' validation failed: greet: write a name below greet:`, at the block header. The message has no code of the plugin's own.
- **v3:** the plugin calls `_emit_error(ctx, severity, code, message, span)` with severity `0` info, `1` warning, `2` error and a code of its own, such as `FRAME-SERVER-E003`. An error fails the block; the compiler reports it as `PLUGIN003` with the plugin's code in the message: "Plugin 'frame.server' failed to expand 'endpoints:': … [FRAME-SERVER-E003] route GET "/hi" is declared more than once".
- A failed block fails the build.

**Codes around expansion:**

| Code | When |
|---|---|
| `PLUGIN001` | A named plugin is not installed, or its manifest cannot be loaded. |
| `PLUGIN002` | Two loaded plugins handle the same block name (or declare one bridge function with different signatures). |
| `PLUGIN003` | `validate` or expand rejected the block, its output does not parse, or the plugin trapped or ran past its time limit (§7). |
| `PLUGIN006` | The plugin declares an `expansion_version` the compiler does not support. |
| `PLUGIN009` | A v3 plugin trapped during typed emission. |
| `PLUGIN010` | The plugin's manifest has no `[lifecycle]` section. |
| `PLUGIN011` | Expansion still produces blocks after 8 passes. |
| `PLUGIN023` | A block no loaded plugin handles (§2). |
| `PLUGIN024` | A plugin registers a reserved block name (§2). |
| `SYN002` | An undeclared or repeated header attribute; a full name in `libraries:`. |

The v3 emission errors (`PLUGIN007`, `PLUGIN008`, `PLUGIN012`–`PLUGIN018`) are listed in [Typed emission](../../../spec/framework/contracts/typed-emission.md) and [Error codes](../../platform/error-codes.md).

> **Not ported (class D):** new has `error` / `warning` / `info` calls in `compiletime` bodies, library codes checked against `library.toml [mcp.diagnostics]` (`LIB026`), and expansion of every block before the build stops. These need the new library package. Gap BH-12.

---

## 7. Compile-Time Execution Environment

**A plugin runs inside the compiler, in a wasmtime sandbox.** Each call gets a fresh instance.

- **Time limit.** Each plugin call has 30 seconds (`CLN_PLUGIN_TIMEOUT_SECS`, `0` turns the limit off). Running past it is `PLUGIN003` "plugin call … did not finish within the configured timeout (30 s)", with a note on raising the limit; any other trap is `PLUGIN003` "Plugin trap in …".
- **No outside world.** The sandbox gives the plugin no files or network: a `file.*` call inside a plugin fails the block with `PLUGIN003` ("`file.read` is not available inside a plugin: the plugin sandbox has no file access").
- **Shared build state.** Plugins may keep text in a build-wide key store (`_build_state_set` / `_build_state_get`) that lasts for one compilation, so one block can leave a note another block or plugin reads.
- The compiler calls `validate` once and expand once per block, in source order, and does not cache results between builds.

> **Not ported (class D):** new runs handlers in the Framework, not the compiler, with no shared state, configurable time, memory and IR limits (`LIB009`, `LIB014`), traps isolated per block (`LIB022`) and a compile-time check for side effects (`LIB007`). Gap BH-13.

### 7.1 The Handler Component

Not available in the old toolchain. The old equivalent is `plugin.wasm`, a core WebAssembly module whose exports are named in `plugin.toml` ([Plugin Compiler Contract §1, §5](../../../spec/framework/plugin-contract.md)).

> **Not ported (class D):** new compiles handlers into a component with no imports exporting `registrations` and `expand` (three strings in, one JSON document out). Gap BH-14.

---

## 8. Host Function Typechecking

**Functions a plugin offers to user code are declared in `plugin.toml` and type-checked at every call.**

- `[bridge].functions` declares each host function the plugin's generated code or the user calls (name, parameter types, return type). The compiler emits a WASM import only for those actually reached.
- `[language].functions` gives such a function its Clean name and signature (`server.json(data, status = 200)`). A call with a wrong argument type is `SEM001` at the call: `server.json({ ok: true }, "x")` → "A value of type string cannot be used as integer".
- Inside plugin source, the functions the plugin itself imports are declared in an `external:` block.
- There is no link-time check against a host's interface; the host reports a missing import when it loads the program.

> **Not ported (class D):** new declares host functions in `host_bridge.cln` and checks them against the target world's WIT (`LIB011`, `LIB012`, `COM010`–`COM012`). Gap BH-15.

---

## 9. Testing Block Handlers

**A v1 handler is a plain Clean function, so it is tested with a `tests:` block in the plugin source** and `cln test` ([Testing](../testing.md)); the example in §1 runs three passing tests with `cln test src/main.cln`.

- To test the whole path, install the plugin and compile a small app that uses the block (§4 example). During development `cln compile --plugin-override acme.greet=./plugin.wasm app.cln -o app.wasm` uses a local build instead of the installed one ([Plugin Compiler Contract §12](../../../spec/framework/plugin-contract.md)); `cln check` and `cln lint` take the same flag.
- A v3 handler calls the compiler's emission functions, which exist only inside the compiler, so it is tested through apps that use its blocks; its plain helper functions can still be unit-tested.

> **Not ported (class D):** new has `test.blocks.parseBlock`, `collectDiagnostics` and IR inspectors (`LIB027`), and `cln library build` runs the tests. They need `BlockAST` and `IR`. Gap BH-16.

---

## 10. Interaction with Other Language Features

- **Imports and library scope** ([Modules](../modules.md#library-scope)). A plugin is never imported; it is loaded by `libraries:` or the package manifest.
- **Contracts, async.** There are no `compiletime` functions; a plugin's expand call is one synchronous call during compilation.
- **State and classes.** Expanded code may declare classes, functions and state like hand-written code, and is checked by the same rules (frame.data emits classes; frame.server emits route handler functions).
- **Error handling** ([Error Handling](../errors.md)). Plugin source may use `onError` like any Clean code. A failure the plugin does not handle traps the expansion, which is `PLUGIN003`.

---

## 11. Boundary Rules

1. **One plugin per block name.** A block name has one owner (§2); a block's handler interprets its own nested lines. Blocks of other plugins that appear in its output are expanded by their owners on the next pass.
2. **No new emission kinds.** A v3 plugin builds code only through the fixed set of emission functions.
3. **No caching.** Every block is expanded on every build.
