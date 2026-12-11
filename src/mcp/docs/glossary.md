# Glossary

**Status:** Old toolchain (compiler 0.33.236)
**Mirrors:** new specs glossary.md (working specs copied 2026-12-04)
**Audience:** Anyone reading the old toolchain's language and library docs
**Scope:** The language and library terms an app developer meets, with their meaning in the old toolchain

Each entry gives the term's meaning in the old toolchain in one or two sentences and the page that defines it. Where the old toolchain uses another name, both are given. Terms of the new project's architecture (components, worlds, WIT, hosts, the Framework, the Manager, packaging, error reporting) are not listed: the old toolchain has no equivalent an app developer meets.

**any**  
A type whose value carries its type tag. It must be converted (`asInteger()`, `ClassName.fromData(...)`) or narrowed with `is` before it is used as a typed value.  
Defined in: [Type System — The `any` type](language/types/type-system.md#the-any-type)

**block**  
A section of Clean source that a library adds, such as `endpoints:`, `data UserData:` or `component:`. The library's plugin expands it into ordinary Clean code when the program is compiled.  
Defined in: [Block Handlers](language/syntax/block-handlers.md)

**block handler**  
The code that turns one block into Clean code. In the old toolchain it is the `expand` export of a plugin's `plugin.wasm` (`expand_block_typed` in the official plugins), named in its `plugin.toml`; there is no `compiletime` function.  
Defined in: [Block Handlers](language/syntax/block-handlers.md)

**capability**  
A named contract of methods, declared with `can Name:`, that a class claims with `can`. A class that claims it can be used wherever the capability's type is expected.  
Defined in: [Classes — Capabilities](language/types/classes.md#capabilities-can)

**companion**  
A type reached through a class name instead of an instance. The old toolchain has one: the data library's `User.data`, which reaches the `UserData` companion; there is no general companion access.  
Defined in: [Classes — Companion Access](language/types/classes.md#companion-access), [Data](libraries/data.md)

**diagnostic**  
One message from the compiler, printed as `error[CODE]: message` with the file, line and column, and often a `help:` line.  
Defined in: [Error Codes](platform/error-codes.md)

**duration**  
Not available in the old toolchain: there is no `duration` type or `500ms`-style literal. Time spans are plain `integer` values (milliseconds for delays, seconds for `time.*` timestamps).  
Defined in: [Type System — The `duration` type](language/types/type-system.md#the-duration-type)

**error code**  
The stable identifier of a diagnostic or a runtime failure, such as `SYN001`, `SEM001`, `PLUGIN003` or `RUN021`. A library's own codes look like `FRAME-SERVER-E003`.  
Defined in: [Error Codes](platform/error-codes.md)

**error response**  
The standard JSON body the server library's error helpers send for an HTTP error: `{ "ok": false, "err": { "code": ..., "message": ... } }`.  
Defined in: [Server — Errors](libraries/server.md#35-errors-standard-error-response)

**expand**  
Turning a block into Clean code at compile time; also the name of the plugin export that does it. In the old toolchain the compiler runs the expansion itself, inside its own sandbox.  
Defined in: [Block Handlers](language/syntax/block-handlers.md)

**failure**  
An expected way for an operation to go wrong, raised by `error(...)` or by the runtime. `onError` can handle it.  
Defined in: [Error Handling — Failures and traps](language/errors.md#failures-and-traps)

**future**  
The placeholder a `later` declaration holds while its call has not run. In the old toolchain reading it runs the call there, if it has not run yet.  
Defined in: [Asynchronous Programming — Start Expression](language/async.md#start-expression)

**host function**  
In the old toolchain a **bridge function**: a function the runtime (`clean-server`) implements and a plugin declares in its `plugin.toml` `[bridge]` section, or in an `external:` block of its source. There is no `host function` declaration.  
Defined in: [Block Handlers — Host Function Typechecking](language/syntax/block-handlers.md#8-host-function-typechecking), [Functions](language/functions.md)

**library**  
A package that adds blocks, functions and types to Clean. The old toolchain calls it a **plugin**: `frame.server`, `frame.data` and the other `frame.*` plugins, each a `plugin.toml` plus a `plugin.wasm` installed under `~/.cleen/plugins/`.  
Defined in: [Block Handlers](language/syntax/block-handlers.md), [Libraries](libraries/server.md)

**library scope**  
Where a library's blocks and functions can be used: in a file whose first section is the one-line `libraries:` list (`libraries: server, data`), or in a whole build when a package-manifest target lists the plugin (`plugins: [frame.server]`). A library is never imported.  
Defined in: [Modules and Imports — Library Scope](language/modules.md#library-scope)

**none**  
The absent value of an optional type. There is no `null`.  
Defined in: [Type System — Optional and none](language/types/type-system.md#optional-and-none)

**optional (`T?`)**  
The type of a value that is either a `T` or `none`. A plain `T` never holds `none`.  
Defined in: [Type System — Optional and none](language/types/type-system.md#optional-and-none)

**project manifest**  
In the old toolchain the **package manifest**: the `main.cln` whose first line is `package:`, listing targets, their plugins and entry files, and settings such as `stripChecks`. There is no `clean.toml`.  
Defined in: [Modules and Imports — Library Scope](language/modules.md#library-scope), [File Structure](language/syntax/file-structure.md)

**trap**  
A bug in the program, such as integer division by zero or an index out of range, that ends it at once; `onError` never sees it.  
Defined in: [Error Handling — Failures and traps](language/errors.md#failures-and-traps)
