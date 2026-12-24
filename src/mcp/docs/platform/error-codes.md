# Error Code Registry

**Status:** Old toolchain (compiler 0.33.238)
**Mirrors:** new specs platform/error-codes.md (working specs copied 2026-12-04)
**Audience:** Anyone who emits, looks up or adds a diagnostic code in the old toolchain
**Scope:** Every diagnostic code the old compiler, its plugins and the old runtime (`clean-server`) use: family, owner, severity, phase and where the rule is described
**Related:** [Semantic Rules](../language/semantics.md), [Error Handling](../language/errors.md), [Error Reporting](../../spec/platform/ERROR_REPORTING_SPECIFICATION.md), [Host Bridge](../../spec/platform/HOST_BRIDGE.md)

This file is the registry of every diagnostic code of the old Clean toolchain. It covers the compiler (`~/.cleen/bin/cln`, including its plugin loader and the `validator` block), the old runtime (`clean-server` and the `cln run` runner) and the code the runtime gives a failure (`error.code`). It replaces the old `spec/error-codes.md` and its companion `docs/errors/error-codes.md`.

The full rule behind each compile-time code — its condition, message and a failing example — is in [Semantic Rules](../language/semantics.md). How failures and traps behave at run time is in [Error Handling](../language/errors.md).

---

## 1. Code Format

**A core code is `PREFIX` followed by exactly three decimal digits: `PREFIX###`.**

- `PREFIX` is an uppercase family name from [§2](#2-families): `SYN`, `SEM`, `SCOPE`, `FUNC`, `CLASS`, `IDX`, `STATE`, `IMPORT`, `PLUGIN`, `CONC`, `COM`, `RUN`, `VAL`, `BLD`.
- The number is `001` to `999`. `000` is never shown to a user.
- The compiler prints the code in brackets: `error[SEM001]: ...`. With `--json` it is the `code` field of the diagnostic.

**Every compiler and runtime code follows this form.** The old project-layout codes `BLD-LAYOUT` and `BLD-MANIFEST` are now `BLD010` and `BLD011`, the three plugin-loader codes written in the message text are now `PLUGIN020`–`PLUGIN022`, `BRIDGE-HOST-MISMATCH` is `PLUGIN026`, `PLUGIN-ARTIFACT-EMIT-FAILED` is `PLUGIN027` and the plugin-sandbox trap `BRIDGE-WRONG-CONTEXT` is `PLUGIN017` (decision 1.10, compiler 0.33.238).

**Plugin diagnostics.** A plugin reports a problem with one of your blocks as `PLUGIN003`, and the plugin's own code (`FRAME-UI-E012`, ...) is part of the message text. Plugin errors carry their `PLUGIN` code in the text form (`error[PLUGIN003]: Plugin error: ...`) and in the JSON `code` field, with the line of the block.

> **Not ported (class D):** the plugins' own codes keep the plugin name and a hyphen (`FRAME-UI-E001`, `FRAME-DATA-E028`, `FRAME-SERVER-E003`, ...). New libraries declare a `diagnosticPrefix` and list their codes in `library.toml`; old plugins have neither, and library packages are new-architecture work (decision batch 4 Group 1).

**Stability.** A code keeps its meaning once assigned. A code no longer used is listed in [§6](#6-reserved-codes) and is not given a new meaning. Convergence (decision 1.10, "error codes aligned to new codes") moved some numbers to the new registry's meaning on purpose; each move is noted in the code's row.

---

## 2. Families

**Each family has one owning component.** The owner decides which codes the family assigns and keeps each rule's text.

| Prefix | Family | Owning component | Described in |
|--------|--------|------------------|--------------|
| `SYN` | Syntax | compiler | [Semantic Rules](../language/semantics.md), [grammar.ebnf](../../spec/grammar/grammar.ebnf) |
| `SEM` | Semantics: types, names, access | compiler | [Semantic Rules](../language/semantics.md) |
| `SCOPE` | Scope | compiler | [Semantic Rules](../language/semantics.md) |
| `FUNC` | Functions and calls | compiler | [Semantic Rules](../language/semantics.md) |
| `CLASS` | Classes and contracts | compiler | [Semantic Rules](../language/semantics.md) |
| `IDX` | Index access | compiler | [Semantic Rules](../language/semantics.md) |
| `STATE` | State | compiler | [Semantic Rules](../language/semantics.md) |
| `IMPORT` | Imports | compiler | [Semantic Rules](../language/semantics.md) |
| `COM` | Code generation | compiler | [Semantic Rules](../language/semantics.md) |
| `REQ` | — | — | Not available in the old toolchain |
| `BLD` | Project layout | compiler | [Semantic Rules](../language/semantics.md) |
| `LIB` | — | — | Not available in the old toolchain (see `PLUGIN`) |
| `CFG` | — | — | Not available in the old toolchain |
| `FRM` | — | — | Not available in the old toolchain |
| `MGR` | — | — | Not available in the old toolchain |
| `REP` | — | — | Not available in the old toolchain |
| `MEM` | — | — | Not available in the old toolchain |
| `RUN` | Runtime: failures and traps | runtime (`clean-server`, `cln run` runner) | [Error Handling](../language/errors.md), [Semantic Rules](../language/semantics.md) |
| `SRV` | — | — | Not available in the old toolchain |
| `BRG` | — | — | Not available in the old toolchain |
| `EMB` | — | — | Not available in the old toolchain |
| `PLUGIN` | Plugin loading and expansion (old only) | compiler | [Semantic Rules](../language/semantics.md) |
| `CONC` | Request context (old only) | compiler | [Semantic Rules](../language/semantics.md) |
| `VAL` | `validator` block (old only) | compiler | [Validator](../libraries/validator.md) |

> **Decided:** old keeps three families new does not have, because the features behind them are old's own: `PLUGIN` (plugin loading and expansion — the plugin system is old's library mechanism), `CONC` (request data used outside a handler, SMB-02) and `VAL` (the `validator` block, built into the compiler). Feedback asks new to define them (feedback-to-new, error codes).

> **Not ported (class D):** new's families for the compiler request, libraries, project manifest, framework, manager, reporting, memory tiers, hosts, bridges and the embedded world belong to the new architecture.

**Internal errors.** The compiler reports a broken internal rule — a check that has no code of its own, an invariant the compiler itself violated — as `COM009` (`InternalCompilerError`). A Rust panic still prints a panic message. A runtime fault in `clean-server` prints its own log line.

> **Not ported (class D):** new's internal-error codes for the framework, manager and runtime (`FRM004`, `MGR013`, `RUN019`) belong to components old does not have.

### 2.1 Reserved core prefixes

The old toolchain reserves the family prefixes above for the compiler and runtime. Plugins do not use them; they use `FRAME-<NAME>-E###` codes inside `PLUGIN003` messages ([§1](#1-code-format)).

---

## 3. Severity and Phase

**Severity** is `error` or `warning`; the compiler prints it before the code (`error[SEM001]`) and in the JSON `severity` field. A code has one fixed severity. Every code of the old toolchain is an `error`. There is no `info` or `help` severity; a hint is printed as a `help:` line under the diagnostic.

**Phase** says when the code is produced and so who produces it. The old toolchain has two:

| Phase | When | Emitted by |
|-------|------|------------|
| `compile` | Inside `cln compile`, `cln check`, `cln build`, `cln test` or the language server: parsing, plugin loading and block expansion, checking and code generation | compiler |
| `runtime` | While the compiled program runs | `clean-server` (host functions, JSON parsing) or the generated code itself (traps) |

A diagnostic does not carry its phase as a field. With `--json` a diagnostic has `severity`, `message`, `file`, `line`, `column`, `code` and, when known, `byte_start`.

A run-time code reaches the program in one of two ways. A **failure** (`RUN006`–`RUN010`, `RUN021`) is handled with `onError`, and the handler reads its code as `error.code`. A **trap** (`RUN001`–`RUN005`, `RUN012`, `RUN022`, `RUN023`) stops the program and prints its code with its message, such as `error[RUN003]: division by zero`; a stack overflow or an out-of-bounds memory access still prints only the WebAssembly trap.

> **Not ported (class D):** new has the severities `info` and `help` and eleven phases; old has `error` and `warning` and the two phases above. The other phases belong to the new architecture.

---

## 4. Adding a Code

**A code is added in four steps, and its number is never reused.**

1. Take the next unused number in the family. A number in §5 or [§6](#6-reserved-codes) is never taken again.
2. Add the row to [§5](#5-code-index) with name, meaning, severity and phase.
3. Write the rule in [Semantic Rules](../language/semantics.md): condition, message, a failing and a passing example, and the fix.
4. Add a test under `clean-language-compiler/tests/cln/` that triggers the code, and update the copies the compiler embeds for `cln explain` and the MCP `explain_error` tool (`clean-language-compiler/src/error/spec/`).

Every code in §5 has one rule, and every rule has a row in §5.

---

## 5. Code Index

**Every code of the old toolchain has one row, grouped by family.** Rows were checked against compiler 0.33.236 and updated for the code changes of 0.33.238: each SYN, SEM, SCOPE, FUNC, CLASS, IDX, STATE and IMPORT code marked as emitted was triggered by a test program (scratch folder in the gap report). Where the compiler never produces a documented code, the row says so.

### 5.1 Syntax (SYN)

`SYN100`–`SYN199` is the range of the AI-metadata statements ([AI Metadata](../language/ai.md)).

*Every code in this table: severity `error`, phase `compile`.*

| Code | Name | Meaning |
|---|---|---|
| SYN001 | `InvalidToken` | A character valid in no lexical context (`$`, `'`, `&`, a non-ASCII letter such as `é`); a declared name that starts with `_` |
| SYN002 | `UnexpectedToken` | A token where the grammar does not allow it (`Unexpected token in expression`, `Expected identifier`, `Unexpected token at top level`), including the forms the parser checks by name: a removed form (`plugins:`, `intent`, `guard`, `build:`, a single-function import, `+x`), an expression that goes on to the next line outside brackets, a block header attribute that is unknown or given twice |
| SYN003 | `InvalidIndentation` | Spaces instead of tabs, inconsistent nesting, or a line more than one tab deeper than the line that opens its block |
| SYN004 | `UnterminatedConstruct` | A string or comment not closed; a `(` `[` `{` never closed (`this parenthesis is never closed`) |
| SYN005 | `MalformedConstruct` | A construct missing a required part: `if` or `while` without a condition (``incomplete `if`: the condition is missing``), an empty name, a number literal that cannot be read, such as an integer literal above the 64-bit range (`Invalid number format '...'`) or a number literal above about 1.8e308 (`Number literal '...' is too large`) |
| SYN007 | `SectionOutOfOrder` | Top-level sections out of the order `libraries → import → source → start → state and constant → can → class → functions → watch → tests` |
| SYN008 | `InvalidPrintBlock` | A `print:` block with no expressions, or with an item that is not an expression |
| SYN009 | `ReservedNameUsed` | A reserved word, keyword, type name or module name used as the name of a variable, parameter, constant, function or class (`` `list` is reserved ``, `` `for` is reserved and cannot be used as a name ``); a value or operator word used as a class member name |
| SYN010 | — | Not available in the old toolchain: there are no duration literals |
| SYN011 | `PlaceholderNotAName` | A `{…}` placeholder holds more than a name or field path, or a `{` in text opens no valid placeholder (write `\{`) |
| SYN012 | `DuplicateStartBlock` | A second `start:` block in a program |
| SYN100 | `MissingSpecPath` | A `spec` line without its string path |
| SYN102 | `AbsoluteSpecPath` | A `spec` path that is absolute; spec paths are written from the project root |

A removed form gives one `SYN002`; the parser then skips to the next top-level line, so no cascade of follow-up errors is printed.

> **Decided:** `SYN010` (duration literals) does not exist in old; durations are not ported (decision batch 1 Group 3).

### 5.2 Semantics (SEM)

*Every code in this table: severity `error`, phase `compile`.*

| Code | Name | Meaning |
|---|---|---|
| SEM001 | `TypeMismatch` | A value's type does not fit where it is used: a declaration or assignment (`Type annotation 'integer' contradicts the inferred type 'string'`), a field initializer; `none` stored into a plain type; an implicit narrowing; a void call used as a value; a condition that is not `boolean`; a non-integer range bound; `string` used as `bytes` and the reverse. Returns, arguments and state initializers have their own codes (`SEM015`–`SEM017`) |
| SEM002 | `UndefinedSymbol` | A variable, state or namespace name that is not declared (`Undefined variable 'x'`); `req` / `res` / `session` used as a variable outside a handler |
| SEM003 | `SymbolRedefinition` | A function, class, state, computed state or `external:` name declared twice in one file; a key written twice in a pairs literal |
| SEM004 | `InvalidOperationForType` | An operator or operation on a type that does not support it (`"a" - "b"`, an operator on a `T?`, `+` joining text with a non-text value, `== none`, `.line.pile`, iterating a non-list, a literal `step 0`, most operations on `bytes`, operations on a type-parameter value) |
| SEM005 | `AccessViolation` | A private member (not under `public:`) used from outside its class or file, or by a subclass |
| SEM006 | — | Reserved ([§6](#6-reserved-codes)); an invalid override is `CLASS013` |
| SEM007 | `GenericTypeError` | A type parameter of a generic function used in a way the rules forbid, such as one that appears only in the return type. Its old catch-all uses moved: a name out of reach is `FUNC001` or `SEM002`, `base()` misuse is `CLASS014`, a check without its own code is `COM009` |
| SEM008 | `InheritanceCycle` | A class inherits from itself, directly or through other classes |
| SEM009 | `InvalidTypeSpecification` | A type name that names no type (`Undefined type 'FooBar'`) |
| SEM010 | `InvalidMatchPattern` | The argument of `text.matches()` is not a string literal naming a pattern of the pattern list |
| SEM011 | `MissingCapabilityMethod` | A class claims `can C` but does not implement one of C's methods, or implements it as private |
| SEM012 | `UndefinedCapability` | A `can` clause names a capability that is not declared |
| SEM013 | `CapabilityMethodSignatureMismatch` | A class implements a capability method with another signature |
| SEM014 | `CapabilityBodyNotAllowed` | A method in a `can:` block has a body; a capability lists signatures only |
| SEM015 | `ReturnTypeMismatch` | A returned value's type does not match the declared return type (a `T?` returned where plain `T` is declared included) |
| SEM016 | `ArgumentTypeMismatch` | An argument's type does not match its parameter (a `T?` passed for plain `T` included); the arguments of a generic call give one type parameter two types, or none |
| SEM017 | `StateInitializerTypeMismatch` | A `state:` initializer's type does not match the declared state type |
| SEM020 | `UndefinedClass` | `Name()` where no class `Name` is declared in the file or its imports (`Class 'Nope' is not declared`) |
| SEM022 | `UndefinedMethod` | A method the receiver's type or class does not have (`Method 'nope' not found on class 'Box'`); `remove()` or `peek()` without an index on a list that is not `.line` or `.pile` |
| SEM023 | `AnyUsedWithoutConversion` | An `any` value used where a typed value is needed, before `asX()`, `is` or `ClassName.fromData` |
| SEM024 | `OnErrorBlockFallsThrough` | An `onError` handler guards a value that is used and can reach its end |
| SEM025 | `ClassNameTooShort` | A one-letter class name |
| SEM026 | `LiteralNeedsType` | An empty or mixed list or pairs literal where no type is expected (`[].length()`) |
| SEM027 | `BreakOutsideLoop` | `break` or `continue` outside an `iterate` or `while` loop |
| SEM028 | `UnreachableAfterReturningBlock` | A statement after a nested plugin block that returns from the function (an `html:` block without `var=`). Was `SEM015` before 0.33.214 |
| SEM029 | `ConstantNotFixed` | A top-level `constant:` value not known at build time, one that overflows or divides by zero, or a constant type other than integer, number, string, boolean. Was `SEM016` before 0.33.214 |

> **Decided:** `SEM028` and `SEM029` exist only in old: the returning `html:` block and top-level constants are old features kept by decision (SMR-15, SMR-16). Feedback asks new to define the codes (feedback-to-new, error codes).

### 5.3 Scope (SCOPE)

*Every code in this table: severity `error`, phase `compile`.*

| Code | Name | Meaning |
|---|---|---|
| SCOPE001 | `UseBeforeDeclaration` | A variable used before its declaration (`Variable 'x' is used before its declaration`) |
| SCOPE002 | `RedeclarationInScope` | A variable declared twice in one scope |
| SCOPE003 | `MaxScopeDepthExceeded` | Blocks nested more than 50 levels deep (`cln check` reports it too) |
| SCOPE004 | `WatchTargetNotState` | A `watch` target that is not a state variable |
| SCOPE005 | — | Retired ([§6](#6-reserved-codes)) |
| SCOPE006 | `ReadBeforeSet` | A variable declared without a value is read where some path has not set it. (Was constant assignment before 0.33.204) |
| SCOPE007 | `ReadOnlyAssignment` | Assignment to a constant, or to the loop name of `iterate` inside its loop |

> **Decided:** `SCOPE007` exists only in old: assigning a constant or a loop name is an error by decision (SMR-19); feedback CF-F9 asks new for a read-only-assignment code.

### 5.4 Functions (FUNC)

*Every code in this table: severity `error`, phase `compile`.*

| Code | Name | Meaning |
|---|---|---|
| FUNC001 | `FunctionNotDefined` | A function that is not defined in scope: a plain undefined function, the short name of an imported file's function (write `utils.add()`), a namespace function no built-in and no loaded plugin declares (`time.bogusThing`), a removed name (`string.length(t)`, `.size()`, `.push()`, `math.pow`, `json.encode`, ...) |
| FUNC002 | `ArgumentCountMismatch` | Argument count does not match parameter count (also `Class()` when a field has no starting value) |
| FUNC003 | `CallOnNonFunction` | `x(...)` where `x` is not a function |
| FUNC004 | `MissingReturn` | A non-void function that does not return a value on every path, or ends with a value instead of `return` |
| FUNC005 | `EmptyReturnInNonVoid` | A bare `return` in a non-void function |
| FUNC006 | `StartBlockHasParameters` | `start(...)` with parameters |
| FUNC007 | `StartBlockReturnsValue` | `return <value>` in `start:` |
| FUNC008 | `UnknownNamedArgument` | A named argument whose label is no parameter name |
| FUNC009 | `DuplicateNamedArgument` | The same named argument given twice |
| FUNC010 | `PositionalAfterNamed` | A positional argument after a named one |
| FUNC011 | `NamedArgCoverageError` | A parameter given twice (by position and by name) or not given |
| FUNC012 | `MethodCallOnStandaloneFunction` | `value.fn()` where `fn` is a function of a `functions:` block |
| FUNC013 | `DefaultBeforeRequired` | A parameter with a default before one without |
| FUNC014 | — | Not available in the old toolchain: `background` is written at the call, never on a function (`background` before a non-call is `SYN002`) |

> **Decided:** new `FUNC014` checks `background` functions; old has no `background` mark on functions (batch 2 decision 2.7, Old, feedback sent).

### 5.5 Classes (CLASS)

*Every code in this table: phase `compile`. Severity `error` unless the row says otherwise.*

| Code | Name | Meaning |
|---|---|---|
| CLASS001 | `ParentClassNotFound` | The parent in `is ParentName` is not a class of the program (also `is integer`) |
| CLASS002 | `DuplicateField` | Two fields of a class share a name |
| CLASS003 | `DuplicateMethod` | Two methods share a name, a field and a method share a name, or a second constructor |
| CLASS004 | — | Retired ([§6](#6-reserved-codes)): every class has a constructor, its own or the automatic one |
| CLASS005 | `HeaderOutOfOrder` | Function header lines out of order: `description` not first, `before:` / `after:` after code or in the wrong order, a contract block in `start:` or a test |
| CLASS006 | `ContractConditionNotBoolean` | A line of a `before:`, `after:` or a class's `always:` block is not boolean (`before: condition must be boolean, found integer`) |
| CLASS007 | `ResultNameTaken` | A parameter or variable named `result` in a function with `after:` (CLASS011 before 0.33.231) |
| CLASS008 | `ParameterNamedLikeField` | A parameter of a method, or of a constructor with a body, named like a field of its class (CLASS007 before 0.33.231) |
| CLASS009 | `StaticCallUsesFields` | `ClassName.method()` calls a method that uses the object (CLASS008 before 0.33.231) |
| CLASS010 | `ContractHasSideEffect` | A contract condition performs I/O or changes state, directly or through a call |
| CLASS011 | `MissingBaseCall` | A child constructor does not call `base(...)` while the parent has a written constructor, or the child declares no constructor in that case (CLASS009 before 0.33.231) |
| CLASS012 | `FieldNotSetByConstructor` | A written constructor leaves a field without a starting value unset on some path |
| CLASS013 | `InvalidOverride` | An invalid method override: a different signature than the parent's public method, an override that is not `public:`, a private `toString()`. Was `SEM006` before 0.33.238 |
| CLASS014 | `BaseCallMisplaced` | `base(...)` outside the constructor of a child class, or used in a way the base-call rules forbid. Was `SEM007` before 0.33.238 |

> **Decided:** `CLASS011`–`CLASS014` exist only in old. Constructors and base calls follow decisions 2.10 and 2.11; the override rules were kept by decision CLS-17. Feedback asks new to define the codes (feedback-to-new, error codes).

### 5.6 Index Access (IDX)

*Every code in this table: severity `error`, phase `compile`.*

| Code | Name | Meaning |
|---|---|---|
| IDX001 | `ArrayIndexNotInteger` | List or `bytes` bracket access with a non-integer index |
| IDX002 | `MatrixIndexNotInteger` | Matrix bracket access with a non-integer index |
| IDX003 | `PairsKeyNotString` | Pairs bracket access with a non-string key, or a `pairs` type whose key type is not `string` |
| IDX004 | `IndexOnNonIndexable` | Bracket access on a type that is not `list`, `matrix`, `pairs`, `bytes` or `any` |
| IDX005 | `IndexOnNone` | Bracket access on a `T?` that may be `none` there |

### 5.7 State (STATE)

*Every code in this table: severity `error`, phase `compile`.*

| Code | Name | Meaning |
|---|---|---|
| STATE001 | — | Retired ([§6](#6-reserved-codes)) |
| STATE002 | — | Retired ([§6](#6-reserved-codes)) |
| STATE003 | `ComputedReturnTypeMismatch` | A computed state body returns another type than declared, or computed values depend on each other in a circle |
| STATE004 | `ComputedStateAssignment` | Assignment to a computed state variable |
| STATE005 | — | Reserved ([§6](#6-reserved-codes)) |
| STATE006 | — | Reserved ([§6](#6-reserved-codes)) |
| STATE007 | `StateWrittenOutsideFile` | Code in another file assigns, element-writes or changes in place a state variable |
| STATE008 | `StateAlwaysNotBoolean` | A line of the `always:` block of `state:` is not boolean. Was `STATE005` before 0.33.238 |
| STATE009 | `ComputedChangesState` | A computed state body assigns, element-writes or changes in place a state variable. Was `STATE006` before 0.33.238 |

> **Decided:** `STATE008` and `STATE009` exist only in old, for the state `always:` block (decision 3.4) and the rule that a computed body may not change state (STA-14). New retired `STATE005` / `STATE006` for ever, so old took fresh numbers; feedback ECR-F3 asks new to register them.

### 5.8 Imports (IMPORT)

*Every code in this table: severity `error`, phase `compile`.*

| Code | Name | Meaning |
|---|---|---|
| IMPORT001 | `CircularDependency` | Files import each other in a cycle (`Circular dependency detected: a -> b -> a`) |
| IMPORT002 | `ModuleNotFound` | An import names no file under the project root, or names a built-in module (`math`) or a library |
| IMPORT003 | — | Retired ([§6](#6-reserved-codes)) |
| IMPORT004 | `DuplicateImportItem` | The same file listed twice in one `import:` section, or the same library twice in `libraries:` (`` `server` is listed twice in `libraries:` ``) |
| IMPORT005 | `AmbiguousImportedName` | A name used in a file that sees two declarations of it: a class two files declare (`'Row' is declared in both 'app/invoice.cln' and 'app/report.cln'`), or a symbol the file both declares and imports. Reported at the use; the declarations themselves are allowed |
| IMPORT006 | `StartInImportedFile` | A `start:` block in an imported file |

> **Decided:** a clash of two imported names is allowed and only a use of the shared name is an error, `IMPORT005` at the use (MOD-17, MOD-19; compiler 0.33.241). `IMPORT006` exists only in old (decided: 2.4, feedback MOD-10 sent).

### 5.9 Compilation (COM)

*Every code in this table: severity `error`, phase `compile`.*

| Code | Name | Meaning |
|---|---|---|
| COM001 | `WasmGenerationError` | The code generator could not produce valid WebAssembly for a construct |
| COM002 | `OptimizationError` | An optimization pass produced invalid code. Never emitted by 0.33.236 |
| COM003 | `MemoryLayoutError` | Memory allocation or layout calculation failed |
| COM004 | `ModuleResolutionError` | Multi-file compilation could not resolve module dependencies (a missing import is `IMPORT002`) |
| COM005 | `TargetSpecificError` | The compilation target does not support a feature the source uses. Not available in the old toolchain: no target check exists (see `COM015` for an unreadable entry file) |
| COM006 | `FunctionNotFoundDuringCompilation` | A function passed checking but was not found in code generation. Never emitted by 0.33.236 |
| COM009 | `InternalCompilerError` | The compiler broke one of its own rules: a check without a code of its own failed, or emitted code failed validation; always a compiler bug |
| COM015 | `SourceFileUnreadable` | The entry file given on the command line or in the package manifest cannot be read (`Failed to read entry file: No such file or directory`) |

> **Not ported (class D):** new's `COM007`, `COM008` and `COM010`–`COM014` (component model, WIT linking, size budgets) need the new architecture.

> **Decided:** `COM015` exists only in old: new's `COM005` is a target-feature check, so old moved its unreadable-file case to a fresh number (decision 1.10). Feedback asks new to register it.

### 5.10 Compiler Request (REQ)

Not available in the old toolchain. The old compiler reads `.cln` files and command-line flags; there is no request document.

### 5.11 Build Limits (BLD)

*Every code in this table: severity `error`, phase `compile`.*

| Code | Name | Meaning |
|---|---|---|
| BLD001 | — | Retired ([§6](#6-reserved-codes)) |
| BLD010 | `ObsoleteRenderTargetLayout` | The project uses the old `app/web/` folder while the loaded plugins expect `app/ui/web/`. Was `BLD-LAYOUT` before 0.33.238 |
| BLD011 | `CodeAfterPackageManifest` | A `package:` manifest file has a top-level section (`start:`, `functions:`, ...) after the manifest. Was `BLD-MANIFEST` before 0.33.238 |
| BLD012 | `PathOutsideFolders` | A literal `file.*` path that does not start with a folder named in the manifest (`data` by default), climbs out with `..`, or is absolute (decision 05) |
| BLD013 | `WriteToReadOnlyFolder` | A literal path given to `file.write`, `file.writeBytes`, `file.append` or `file.delete` in a `read-only` folder (decision 05) |
| BLD014 | `InvalidFolderEntry` | A `folders:` entry with a bad name (not one lowercase word, or listed twice) or a bad path (empty, absolute, `..`) (decision 05) |
| BLD015 | `InvalidCommandEntry` | A `commands:` entry with a bad name (not one lowercase word, or listed twice) or a bad program (empty, or with a space) (decision 06) |
| BLD016 | `CommandNotListed` | A literal name given to `process.run` / `process.runFor` that is not in the manifest's `commands:` list (decision 06) |
| BLD017 | `CommandLineOnly` | `env.args`, `process.run`, `process.runFor` or `process.exit` in a program with `endpoints:` or in browser code (decision 06) |

> **Not ported (class D):** new `BLD001`–`BLD004` are build limits (file size, import depth, compile time, edge provider) of the new architecture.

> **Decided:** `BLD010`–`BLD017` exist only in old: the `app/web/` layout check and the `package:` manifest are old's project layout (SMB-04). Feedback asks new to register them.

### 5.12 Libraries (LIB)

Not available in the old toolchain. Libraries are plugins (`frame.server`, ...); loading and expanding them is reported under `PLUGIN` ([§5.22](#522-plugins-plugin-old-toolchain-only)). Resolution, versions, compile-time functions and host-function declarations of new libraries are new-architecture work (class D).

### 5.13 Project Manifest (CFG)

Not available in the old toolchain. The old package manifest is a `main.cln` file that starts with `package:`; code after it is `BLD011`. There is no `clean.toml`.

### 5.14 Framework (FRM)

Not available in the old toolchain. The MCP server is part of the compiler (`cln mcp-server`); its tool errors are plain messages without a code.

### 5.15 Manager (MGR)

Not available in the old toolchain. The manager `cleen` prints plain error messages without codes (for example a version that is not found or a binary that is missing).

### 5.16 Error Reporting (REP)

Not available in the old toolchain. `cln report` and the MCP `report_error` tool only print a `gh issue create` command; nothing is sent, so there are no reporting errors ([Error Reporting](../../spec/platform/ERROR_REPORTING_SPECIFICATION.md)).

### 5.17 Memory (MEM)

Not available in the old toolchain. There are no memory error codes: `cln compile --memory-tier` only sets the memory budget of the module, and running out of memory is a trap of the runtime without a code.

### 5.18 Runtime (RUN)

*Every code in this table: severity `error`, phase `runtime`.*

| Code | Name | Kind | Meaning |
|---|---|---|---|
| RUN001 | `MemoryViolation` | trap | Memory accessed outside its bounds. Not reachable from source in the old compiler: index and position errors are `RUN022` |
| RUN002 | `StackError` | trap | Stack overflow, for example endless recursion (prints only the backtrace) |
| RUN003 | `ArithmeticError` | trap | Integer `/` or `%` by zero, integer `^` with base 0 and a negative exponent (`error[RUN003]: division by zero`) |
| RUN004 | `ReferenceError` | trap | `!` applied to `none` (``error[RUN004]: Reference error: `!` was applied to none``) |
| RUN005 | `AssertionFailure` | trap | A contract was false: `before:`, `after:`, a class's or a state's `always:` (`error[RUN005]: Contract violation: before failed at f:7`) |
| RUN006 | `JsonParseError` | failure | `json.textToData` on malformed JSON no other code covers, including text that ends where a value should start (`{"a":`) |
| RUN007 | `JsonInvalidNumber` | failure | `json.textToData`: an invalid number, or one outside the 64-bit float range |
| RUN008 | `JsonInvalidString` | failure | `json.textToData`: a bad escape, a control character, a lone surrogate, or text that is not UTF-8 |
| RUN009 | `JsonInvalidStructure` | failure | `json.textToData`: a misplaced or missing `,` `:` `]` `}` (also when the text ends where one should come, `{"a":1`), or text after the value |
| RUN010 | `JsonDepthExceeded` | failure | `json.textToData`: nesting deeper than 1000 levels |
| RUN012 | `IntegerOverflow` | trap | Integer overflow of `+`, `-`, `*`, `^`, unary `-`, `math.abs` and `MIN / -1` (`error[RUN012]: integer overflow`) |
| RUN013 | `InvalidIntegerConversion` | failure | `.toInteger()` of a number that is NaN or does not fit the integer type (`NaN does not fit in integer`); `onError` handles it and `error.code` is `"RUN013"` |
| RUN021 | `AnyConversionFailed` | failure | A conversion out of `any` (`asInteger()` and its siblings, `ClassName.fromData`) found a type tag it does not accept (`expected integer, got string`) |
| RUN022 | `IndexOutOfRange` | trap | A list or `bytes` index outside `0` to `length() - 1`, `first()` / `last()` of an empty list; a text position outside the text for `charAt`, `charCodeAt`, `substring` (`error[RUN022]: index 5 is outside a list of length 3`); a matrix row or column index outside the matrix (`row index 5 is outside a matrix of 2 rows`) |
| RUN023 | `MatrixSizeMismatch` | trap | Matrix sizes that do not fit (`error[RUN023]: matrix sizes do not match`, `matrix is not square`, `matrix rows differ in length`) |

A failure with one of these codes gives `error.code` the code as text (`"RUN006"`, `"RUN013"`, `"RUN021"`). Every other failure — `error(...)`, a failed `file.*` or `http.*` call — has `error.code` equal to `none`. A host function's failure is a failure of the call ([Host Bridge](../../spec/platform/HOST_BRIDGE.md)); the bridge's own result codes (`VALIDATION_ERROR`, `FS_ERROR`, `CONNECTION_ERROR`, ...) stay inside the host and are not `RUN` codes.

> **Decided:** `RUN012` covers every integer overflow, not only signed division (batch 2 decision 2.1: overflow is a trap), and `RUN013` is a failure `onError` handles, not a trap (TYP-05). Feedback ECR-F1 and the overflow row ask new to match.

> **Not ported (class D):** new's `RUN011` and `RUN014`–`RUN020` (component instantiation, other trap kinds, deadlines, start-up, the reload socket, the internal error) belong to the new runtime.

### 5.19 Server, Worker and Edge Hosts (SRV)

Not available in the old toolchain. `clean-server` reports bad flags, a missing `.wasm` file or a failed start as plain log messages without codes. A `file.*` path the server refuses (outside the named folders, or a write to a read-only folder, decision 05) is a failure of the call (`cannot read the file <path>: not inside a named folder`), not a coded diagnostic.

### 5.20 Capability Bridges (BRG)

Not available in the old toolchain. A host function that cannot reach its backend (database, HTTP) raises a failure in the calling code; inside the host the result carries an uppercase code such as `CONNECTION_ERROR` or `TIMEOUT` ([Host Bridge](../../spec/platform/HOST_BRIDGE.md)).

### 5.21 Embedded (EMB)

Not available in the old toolchain. There is no embedded world.

### 5.22 Plugins (PLUGIN, old toolchain only)

*Every code in this table: severity `error`, phase `compile`.*

| Code | Name | Meaning |
|---|---|---|
| PLUGIN001 | `PluginNotFound` | A plugin named in `libraries:` is not installed (`Plugin 'frame.nosuch' not found`) |
| PLUGIN002 | `PluginRegistrationConflict` | Two plugins handle the same block, or declare one bridge function with different signatures |
| PLUGIN003 | `PluginExpansionFailed` | A plugin's `expand` or `validate` export returned an error for one of your blocks, trapped, ran past its time limit, or called a function the plugin sandbox does not offer (`` `file.read` is not available inside a plugin ``); points at the block. The plugin's own code (`FRAME-UI-E012`) is in the message |
| PLUGIN004 | `ArtifactBuildCycle` | Building a plugin artifact would build itself again |
| PLUGIN006 | `UnsupportedExpansionVersion` | A plugin declares a higher `expansion_version` than the compiler supports, or was built against other typed-emission ops |
| PLUGIN007 | `BridgeHostClassMismatchInEmission` | A plugin emitted a host import for another build target (a server-only bridge in a browser build) |
| PLUGIN008 | `ConsumedHandleReuse` | A plugin reused a typed-emission handle that was already consumed |
| PLUGIN009 | `PluginTrapDuringTypedEmission` | The plugin's `expand_block_typed` function trapped |
| PLUGIN010 | `LegacyV1PluginRejected` | A plugin without a `[lifecycle]` section (string-emission ABI) was refused |
| PLUGIN011 | `ExpansionCycle` | A block was still being expanded after 8 nested passes (a plugin re-emits its own block) |
| PLUGIN012 | `ExpressionInStatementContext` | Source given to `_emit_stmt_from_source` is an expression, not a statement |
| PLUGIN013 | `InvalidBatchSpec` | A JSON spec given to `_emit_helpers_batch` or `_emit_class_full` is malformed or too large |
| PLUGIN014 | `StickyErrorTripped` | A typed-emission bridge failed and set the arena's error flag |
| PLUGIN015 | `InvalidExpressionSource` | Source given to `_emit_expr_from_source` is not a valid expression |
| PLUGIN016 | `StatementInExpressionContext` | Source given to `_emit_expr_from_source` is a statement, not an expression |
| PLUGIN017 | `InvalidEmissionArgument` | A typed-emission bridge got an argument it cannot use, or was called in the wrong pass (was `BRIDGE-WRONG-CONTEXT`) (bad context, empty name, malformed `params_json`, unresolvable handle) |
| PLUGIN018 | `AssembleTypedIllegalBridge` | A structural typed-emission bridge was called inside `assemble_typed` |
| PLUGIN019 | `PluginHelperNotEmitted` | A call to a plugin function whose helper no block of the program emitted (`auth.consumeResetToken` without an `auth:` block) |
| PLUGIN020 | `ArtifactKindUnsupported` | A plugin artifact declares a source kind the compiler does not support. Was `PLUGIN-ARTIFACT-UNSUPPORTED` |
| PLUGIN021 | `CallbackTargetMissing` | A bridge declares a callback whose `plugin_target` plugin is not loaded. Was `PLUGIN-CALLBACK-TARGET-MISSING` |
| PLUGIN022 | `CallbackConflict` | Two plugins declare a callback for the same bridge function and purpose. Was `PLUGIN-CALLBACK-CONFLICT` |
| PLUGIN023 | `BlockNameUnresolved` | A block no loaded library handles (``No library handles block 'x:'. Name the owning library in the file's `libraries:` line or remove the block``). Was `PLG000` or `SYN001` |
| PLUGIN024 | `ReservedBlockName` | A plugin registers a block name that is reserved: a keyword, a section name or a core type name; reported when the plugin loads |
| PLUGIN025 | `PluginManifestInvalid` | A `plugin.toml` is broken: one given with `--plugin-override` is not valid TOML, a bridge function's `params` / `returns` names a type that is not a type (`"strng"`), `[plugin] name` is not a plugin name (`Acme_Greet`), or an expand / validate export the manifest names is missing from `plugin.wasm`. Stands where new has `LIB004` |
| PLUGIN026 | `BridgeHostMismatch` | A call reaches a bridge function declared for other hosts than the build target (a browser-only `ui.*` function in server code). Was `BRIDGE-HOST-MISMATCH`; stands where new has `LIB012` |
| PLUGIN027 | `ArtifactEmissionFailed` | A plugin artifact could not be produced. Was `PLUGIN-ARTIFACT-EMIT-FAILED` |

> **Decided:** the `PLUGIN` family exists only in old: plugins are old's library mechanism, and library packages with `LIB` codes are new-architecture work (class D). `PLUGIN023`, `PLUGIN024`, `PLUGIN025` and `PLUGIN026` stand where new has `LIB020`, `LIB021`, `LIB004` and `LIB012`. Feedback asks new to define the codes.

### 5.23 Request Context (CONC, old toolchain only)

*Every code in this table: severity `error`, phase `compile`.*

| Code | Name | Meaning |
|---|---|---|
| CONC001 | — | Retired ([§6](#6-reserved-codes)) |
| CONC002 | `RequestContextOutsideHandler` | A request-context call (`req.*`, `res.*`, `session.*`, most `auth.*`) outside a request handler. A field of the request (`req.path`, `req.headers`) outside a handler is `CONC002` too. A bare `req` / `res` / `session` variable outside a handler is `SEM002` |

### 5.24 Validator (VAL, old toolchain only)

The `validator` block is described in [Validator](../libraries/validator.md).

*Every code in this table: severity `error`, phase `compile`.*

| Code | Name | Meaning |
|---|---|---|
| VAL001 | `UnknownRule` | A line that is no line of the block: an unknown rule word, a misplaced `message:`, a line under `extends:` / `check:` |
| VAL002 | `RuleValueInvalid` | A rule value of the wrong form (`min:` with text, an unknown `type:`, `required: false`, a bad placeholder, a second `check:`, `sameAs:` naming its own field) |
| VAL003 | `UnknownPattern` | `match:` names no pattern of the pattern list |
| VAL004 | `CustomCheckInvalid` | `custom:` names a class that does not claim `Check` |
| VAL005 | `FieldNameMissing` | A `field` entry without a name or colon, a rule outside a field, or `checkField` with a field the block does not have |
| VAL006 | `InputCheckInvalid` | `check:` names a class that does not claim `CheckInput` |
| VAL007 | `NestedRulesUnknown` | `rules:` names no `validator` block |
| VAL008 | `RulesConflict` | Rules that cannot both hold (`default:` with `required: true`, `items:` without `type: list`, a rule written twice, ...) |
| VAL009 | `ExtendsInvalid` | `extends:` names no `validator` block, appears twice, or forms a cycle |

---

## 6. Reserved Codes

Retired — never reused with another meaning.

| Code | Name | Use instead |
|------|------|-------------|
| `SYN006` | `IndentationError` | `SYN003` (the compiler never emits `SYN006`) |
| `SYN101` | `MissingIntentDescription` | none: `intent` was removed, it is `SYN002`; a function's purpose is its `description` line |
| `SEM006` | `InheritanceError` | `CLASS001` for a missing parent; an invalid override is `CLASS013` (old only) |
| `CLASS004` | `MissingConstructor` | none: every class has a constructor, its own or the automatic one |
| `STATE005` | `RulesExpressionNotBoolean` | none (new's meaning); old's state `always:` check is `STATE008` |
| `STATE006` | `ScreenStateShadows` | none (new's meaning); old's computed-body rule is `STATE009` |
| `PLG000` | — | `PLUGIN023`; `PLG000` was never a registered code |
| `SCOPE005` | `ScreenStateAccess` | none: `screen` blocks were removed (`SYN002`) |
| `STATE001` | `GuardConditionNotPure` | none: `guard` was replaced by the `always:` block of `state:` (`SYN002`) |
| `STATE002` | `GuardRejection` | none: as `STATE001` |
| `IMPORT003` | `SymbolNotInModule` | none: an `import:` line names a whole file; a single-function import is `SYN002` |
| `CONC001` | — | none: a `state:` variable may be used in a `background` line |
| `BLD001` | `InvalidBuildConfiguration` | none: the `build:` block was removed (`SYN002`); `stripChecks` is a package-manifest setting |
| `PLUGIN005` | — | none: never assigned |

New also reserves `SEM018`, `SEM019`, `SEM021`, `COM007`, `LIB005`, `LIB010`, `LIB015`, `CFG011` and `SRV005`; old never assigned those numbers and does not use them.
