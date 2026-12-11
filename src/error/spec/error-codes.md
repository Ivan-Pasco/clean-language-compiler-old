# Clean Language Error Code Registry

**Authority:** This file is the master index of every diagnostic the compiler can emit.
**Version:** 1.2.0
**Date:** 2026-12-07

Every diagnostic the compiler emits carries a unique code. This file provides a navigable index of all codes, their categories, severity levels, and cross-references. For full rule definitions — conditions, examples, and messages — see `spec/semantic-rules.md`.

---

## Code Ranges

| Range | Category | Phase |
|-------|----------|-------|
| SYN001–SYN099 | Syntax | Parsing (lexer and parser) |
| SEM001–SEM099 | Semantic | HIR validation, resolver, type checker |
| SCOPE001–SCOPE099 | Scope | Resolver — name resolution and visibility |
| FUNC001–FUNC099 | Function | HIR validation — function definitions and calls |
| CLASS001–CLASS099 | Class | HIR validation — class definitions and inheritance |
| IDX001–IDX099 | Index | Type checker — collection access |
| STATE001–STATE099 | State | HIR validation and runtime — state management |
| IMPORT001–IMPORT099 | Import | Module resolver — imports and dependencies |
| PLUGIN001–PLUGIN099 | Plugin | Plugin loader — plugin registration and expansion |
| CONC001–CONC099 | Concurrency | HIR validation — request context (CONC001 is retired) |
| COM001–COM099 | Compilation | Code generation — WASM emission |
| RUN001–RUN099 | Runtime | WASM execution — runtime assertion failures |
| BLD001–BLD099 | Build configuration | Multi-file compiler — project layout (BLD001 is retired with the `build:` block) |
| VAL001–VAL009 | Validator | Parser and HIR builder — the `validator` block |
| BLD-* | Build | Multi-file compiler — project layout and discovery |

---

## Severity Levels

| Level | Meaning | Compiler behavior |
|-------|---------|-------------------|
| **Error** | Code is invalid and cannot be compiled | Compilation stops after the current phase |
| **Warning** | Code is valid but may be unintentional | Compilation continues; diagnostic is reported |
| **Runtime** | Condition is checked at runtime, not compile time | Raised during WASM execution |

---

## Full Code Index

### Syntax Codes (SYN)

Emitted during parsing. No semantic information is available at this stage — the compiler has only seen tokens.

| Code | Name | Short Description | Severity | Defined In |
|------|------|-------------------|----------|------------|
| SYN001 | `InvalidToken` | Character is not valid in any lexical context; a declared name that starts with `_` | Error | semantic-rules.md §SYN001 |
| SYN002 | `UnexpectedToken` | Token appears where the grammar does not allow it (includes a type/apply block at file top level, and a plugin block header attribute the block does not declare or that is given twice) | Error | semantic-rules.md §SYN002 |
| SYN003 | `InvalidIndentation` | Spaces used instead of tabs, inconsistent nesting level, or a line more than one tab deeper than the line that opens its block (decision 1.11) | Error | semantic-rules.md §SYN003 |
| SYN004 | `UnterminatedConstruct` | String literal, comment, or block not closed before end of file; a `(`, `[` or `{` left open at the end of its line, or a parenthesis never closed (EXP-03) | Error | semantic-rules.md §SYN004 |
| SYN005 | `MalformedConstruct` | Partial syntax structure is missing required elements | Error | semantic-rules.md §SYN005 |
| SYN006 | `IndentationError` | Tab/space mixing detected, or indentation level is wrong for the block | Error | semantic-rules.md §SYN006 |
| SYN007 | `SectionOutOfOrder` | Top-level sections appear out of the required order: `libraries → import → source → start → state and constant → can → class → functions → watch → tests` (decisions 1.11, 2.1, 2.2); a `build:` block after `start:`, or a second `build:` block in a file | Error | semantic-rules.md §SYN007 |
| SYN008 | `InvalidPrintBlock` | `print:` block contains no expressions, or a non-expression item | Error | semantic-rules.md §SYN008 |
| SYN009 | `ReservedNameUsed` | A reserved keyword, type name or module name is the name of a variable, parameter, constant, function or class; a value or operator word names a class member | Error | semantic-rules.md §SYN009 |
| SYN011 | `InvalidPlaceholder` | A placeholder holds more than a name or field path, or a `{` in text opens no valid placeholder (write `\{`) | Error | semantic-rules.md §SYN011 |
| SYN012 | `SecondStartBlock` | A second `start:` block in a program | Error | semantic-rules.md §SYN012 |
| SYN100 | `MissingSpecPath` | `spec` AI-metadata statement is missing its string-literal path | Error | semantic-rules.md §SYN100 |
| SYN102 | `AbsoluteSpecPath` | A `spec` path is absolute; spec paths are relative to the project root (AI-01) | Error | semantic-rules.md §SYN102 |
| SYN101 | `MissingIntentDescription` | Retired with the `intent` line (AI-07); `intent` is SYN002 | — | semantic-rules.md §SYN101 |

### Semantic Codes (SEM)

Emitted during HIR validation, name resolution, and type checking.

| Code | Name | Short Description | Severity | Defined In |
|------|------|-------------------|----------|------------|
| SEM001 | `TypeMismatch` | Expression type does not match the required type (assignment, declaration initializer, return, argument, ...); a condition that is not `boolean` ("A condition must be true or false; this `if` condition is <type>"); a range bound that is not an integer; `string` where `bytes` is expected or the reverse ("A value of type string cannot be used as bytes") | Error | semantic-rules.md §SEM001 |
| SEM002 | `UndefinedSymbol` | Variable, function or class referenced but not declared | Error | semantic-rules.md §SEM002 |
| SEM003 | `SymbolRedefinition` | Function, class, state, computed state or `external:` name declared twice, or a function named like the start function (files of one namespace count as one scope; modules imported by name do not). A variable redeclared in one scope is SCOPE002 | Error | semantic-rules.md §SEM003 |
| SEM004 | `InvalidOperationForType` | Operator or operation applied to an unsupported type (including an operator on a `T?`); a list type with both `.line` and `.pile`; `iterate` over something other than a list or text; a literal range `step 0`; on `bytes`: an operator other than `==` / `!=`, a comparison with `string`, a text form (`print`, `"{data}"`, `toString()`), an element assignment; inside a generic function, an operator, method call or field on a type-parameter value, or its use as another type (FUN-03) | Error | semantic-rules.md §SEM004 |
| SEM005 | `AccessViolation` | Private member accessed from outside its allowed scope | Error | semantic-rules.md §SEM005 |
| SEM006 | `InheritanceError` | A method override is invalid: its signature differs from the parent's public method, or it is not under `public:` (a `toString()` override included, STM-09) | Error | semantic-rules.md §SEM006 |
| SEM007 | `UnresolvedName` | A name out of reach where it is written: the short name of a function or state of a module imported whole (write `utils.add()`), a class, function or state of a file this file does not import (`shared:` folder files included, MOD-17, MOD-19), a function a module does not define, a namespace that is not imported; `req` / `res` / `session` outside an endpoint handler; another validation error with no specific code (a `break` / `continue` outside a loop is SEM027); a type parameter of a generic function that appears only in its return type (FUN-03) | Error | semantic-rules.md §SEM007 |
| SEM008 | `InheritanceCycle` | Class inherits from itself directly or indirectly | Error | semantic-rules.md §SEM008 |
| SEM009 | `InvalidTypeSpecification` | Type name does not refer to a valid type (`Undefined type '{name}'`) | Error | semantic-rules.md §SEM009 |
| SEM010 | `InvalidMatchPattern` | Argument to `string.matches()` is not a string literal naming a pattern of the one pattern list (a validator `match:` rule is VAL003) | Error | semantic-rules.md §SEM010 |
| SEM011 | `MissingCapabilityMethod` | A class claims `can C` but does not implement one of C's required methods | Error | semantic-rules.md §SEM011 |
| SEM012 | `UndefinedCapability` | A class claims a capability that is not declared | Error | semantic-rules.md §SEM012 |
| SEM013 | `CapabilityMethodSignatureMismatch` | A class implements a capability method with the wrong signature | Error | semantic-rules.md §SEM013 |
| SEM014 | `CapabilityDefaultUnknownMember` | Retired with capability default bodies (CLS-07): a body in a `can:` block is SYN002 | — | semantic-rules.md §SEM014 |
| SEM015 | `ReturnTypeMismatch` | A `T?` returned from a function whose return type is a plain `T` (other return mismatches are SEM001) (number taken from the new project, decision 1.10) | Error | semantic-rules.md §SEM015 |
| SEM016 | `ArgumentTypeMismatch` | A `T?` passed for a parameter of a plain type `T` (other argument mismatches are SEM001) (number taken from the new project, decision 1.10); arguments of a generic-function call that give a type parameter two types or none (FUN-03) | Error | semantic-rules.md §SEM016 |
| SEM022 | `NextItemWithoutBehavior` | `remove()` or `peek()` without an index on a list that is not `.line` or `.pile` (number taken from the new project) | Error | semantic-rules.md §SEM022 |
| SEM023 | `AnyUsedWithoutConversion` | An `any` value used without a conversion: an operator, a condition, a method other than `typeName()` / `asX()`, a typed declaration, assignment, argument, return or list item, an index, a range bound, an `iterate` source (number taken from the new project) | Error | semantic-rules.md §SEM023 |
| SEM024 | `OnErrorFallsThrough` | An `onError` handler guards a value that is used and can reach its end (ERR-06, ERR-07, ERR-09) | Error | semantic-rules.md §SEM024 |
| SEM025 | `ClassNameTooShort` | A class name is one letter; one-letter type names are type parameters (CLS-04) | Error | semantic-rules.md §SEM025 |
| SEM026 | `LiteralNeedsDeclaredType` | An empty or mixed list / pairs literal stands where no type is expected (LEX-17, EXP-12) | Error | semantic-rules.md §SEM026 |
| SEM027 | `BreakOutsideLoop` | `break` or `continue` outside a loop (CF-01) | Error | semantic-rules.md §SEM027 |
| SEM028 | `UnreachableAfterReturningBlock` | A statement follows a nested plugin block that returns from the function (an `html:` block without `var=`) (was SEM015 before 0.33.214) | Error | semantic-rules.md §SEM028 |
| SEM029 | `ConstantNotFixed` | A constant of the top-level `constant:` section has a value not known at build time (not literals, operators and earlier constants), overflows or divides by zero, or a type other than integer, number, string, boolean (was SEM016 before 0.33.214) | Error | semantic-rules.md §SEM029 |

### Scope Codes (SCOPE)

Emitted by the resolver during name resolution.

| Code | Name | Short Description | Severity | Defined In |
|------|------|-------------------|----------|------------|
| SCOPE001 | `UseBeforeDeclaration` | Variable referenced before it is declared | Error | semantic-rules.md §SCOPE001 |
| SCOPE002 | `RedeclarationInScope` | Variable redeclared in the same scope | Error | semantic-rules.md §SCOPE002 |
| SCOPE003 | `MaxScopeDepthExceeded` | Scope nesting depth exceeds implementation limit | Error | semantic-rules.md §SCOPE003 |
| SCOPE004 | `WatchTargetNotState` | Watch block target does not reference a `state:` variable | Error | semantic-rules.md §SCOPE004 |
| SCOPE005 | `ScreenStateAccess` | Retired with `screen` blocks (STA-02): a `screen Name:` block is SYN002 | — | semantic-rules.md §SCOPE005 |
| SCOPE006 | `ReadBeforeSet` | A variable declared without a value is read where some path has not set it (was `ConstantAssignment` before compiler 0.33.204) | Error | semantic-rules.md §SCOPE006 |
| SCOPE007 | `ReadOnlyAssignment` | Assignment to a constant (a `constant:` section or block) or to an `iterate` loop name inside its loop | Error | semantic-rules.md §SCOPE007 |

### Function Codes (FUNC)

Emitted during HIR validation of function definitions and call sites.

| Code | Name | Short Description | Severity | Defined In |
|------|------|-------------------|----------|------------|
| FUNC001 | `FunctionNotDefined` | Function called before it is defined, or a namespace function (`time.bogusThing`, `auth.hasPermission`) no built-in and no loaded plugin declares; a method `bytes` does not have ("`bytes` has no method 'x'"); a removed name such as `req.body_bytes()` | Error | semantic-rules.md §FUNC001 |
| FUNC002 | `ArgumentCountMismatch` | Argument count does not match parameter count | Error | semantic-rules.md §FUNC002 |
| FUNC003 | `CallOnNonFunction` | Parenthesis-invocation of a non-function symbol | Error | semantic-rules.md §FUNC003 |
| FUNC004 | `MissingReturn` | Non-void function has no return on some execution path, or ends with a value instead of `return` (automatic return was removed, decision 2.5 of batch 2) | Error | semantic-rules.md §FUNC004 |
| FUNC005 | `EmptyReturnInNonVoid` | `return` with no value in a non-void function (FUN-13) | Error | semantic-rules.md §FUNC005 |
| FUNC006 | `StartBlockHasParameters` | The `start:` entry point block declares parameters | Error | semantic-rules.md §FUNC006 |
| FUNC007 | `StartReturnsValue` | `return <value>` in `start:` (FUN-01); in another void function it is SEM001 | Error | semantic-rules.md §FUNC007 |
| FUNC008 | `UnknownNamedArgument` | Named argument label does not match any parameter name | Error | semantic-rules.md §FUNC008 |
| FUNC009 | `DuplicateNamedArgument` | Same named argument label appears more than once in a call | Error | semantic-rules.md §FUNC009 |
| FUNC010 | `PositionalAfterNamed` | Positional argument appears after a named argument in a call | Error | semantic-rules.md §FUNC010 |
| FUNC011 | `NamedArgCoverageError` | Named argument count or coverage does not match parameter count | Error | semantic-rules.md §FUNC011 |
| FUNC012 | `MethodCallOnStandaloneFunction` | Method syntax (`value.fn()`) used to call a function declared in a `functions:` block, on any receiver, built-in types included (FUN-10) | Error | semantic-rules.md §FUNC012 |
| FUNC013 | `DefaultBeforeRequired` | A parameter with a default comes before one without (FUN-09) | Error | semantic-rules.md §FUNC013 |

### Class Codes (CLASS)

Emitted during HIR validation of class definitions.

| Code | Name | Short Description | Severity | Defined In |
|------|------|-------------------|----------|------------|
| CLASS001 | `ParentClassNotFound` | Parent named in `is ParentName` is not a class defined in the program (also for a primitive such as `integer`) | Error | semantic-rules.md §CLASS001 |
| CLASS002 | `DuplicateField` | Two fields in the same class share a name | Error | semantic-rules.md §CLASS002 |
| CLASS003 | `DuplicateMethod` | Two methods in the same class share a name, a field and a method share a name (CLS-15), or a class declares a second constructor | Error | semantic-rules.md §CLASS003 |
| CLASS004 | `MissingConstructor` | Class with fields without starting values declares no constructor and gets no automatic one (parent in another file) | Warning | semantic-rules.md §CLASS004 |
| CLASS005 | `FunctionHeaderOutOfOrder` | A `description` is not the first line of a function body (FUN-06, AI-08); a `before:` / `after:` block is not at the top of a function body in that order, or is in `start:` or a test; an `ensure` after other statements | Error | semantic-rules.md §CLASS005 |
| CLASS006 | `AlwaysConditionNotBoolean` | Expression inside an `always:` invariant block is not boolean | Error | semantic-rules.md §CLASS006 |
| CLASS007 | `ResultNameTaken` | A parameter or variable is named `result` in a function with `after:` (CLASS011 before 0.33.231) | Error | semantic-rules.md §CLASS007 |
| CLASS008 | `ParameterShadowsField` | A method parameter, or a parameter of a constructor with a body, has the name of a field of its class (CLASS007 before 0.33.231) | Error | semantic-rules.md §CLASS008 |
| CLASS009 | `MethodNeedsObject` | `ClassName.method()` calls a method that uses the object it runs on (a field, or a method of the object that does) (CLASS008 before 0.33.231) | Error | semantic-rules.md §CLASS009 |
| CLASS010 | `ContractSideEffect` | A contract condition performs I/O or changes state, directly or through a call | Error | semantic-rules.md §CLASS010 |
| CLASS011 | `MissingBaseCall` | A child constructor does not call `base(...)` while the parent has a written constructor (decision 2.11 of batch 2), or a child of a parent with a constructor declares none (CLASS009 before 0.33.231) | Error | semantic-rules.md §CLASS011 |
| CLASS012 | `FieldNotSetByConstructor` | A written constructor leaves a field without a starting value unset on some path | Error | semantic-rules.md §CLASS012 |

### Index Access Codes (IDX)

Emitted by the type checker when bracket access is used.

| Code | Name | Short Description | Severity | Defined In |
|------|------|-------------------|----------|------------|
| IDX001 | `ArrayIndexNotInteger` | List or `bytes` bracket access uses a non-integer index | Error | semantic-rules.md §IDX001 |
| IDX002 | `MatrixIndexNotInteger` | Matrix bracket access uses a non-integer index | Error | semantic-rules.md §IDX002 |
| IDX003 | `PairsKeyNotString` | Pairs bracket access uses a non-string key, or a `pairs` type names a key type other than `string` (TYP-08) | Error | semantic-rules.md §IDX003 |
| IDX004 | `IndexOnNonIndexable` | Bracket access on a type that is not `list`, `matrix`, `pairs`, or `any` | Error | semantic-rules.md §IDX004 |
| IDX005 | `IndexOnNone` | Bracket access on a `T?` that may be `none` there (number taken from the new project, decision 1.10) | Error | semantic-rules.md §IDX005 |

### State Codes (STATE)

Emitted during HIR validation (compile-time) and during WASM execution (runtime).

| Code | Name | Short Description | Severity | Defined In |
|------|------|-------------------|----------|------------|
| STATE001 | — | Retired: `guard` was replaced by `always:` in `state:` (decision 3.4) | — | semantic-rules.md §STATE001 |
| STATE002 | — | Retired: `guard` was replaced by `always:` in `state:` (decision 3.4) | — | semantic-rules.md §STATE002 |
| STATE003 | `ComputedReturnTypeMismatch` | Computed state body returns a type that does not match the declared type, or circular dependency detected | Error | semantic-rules.md §STATE003 |
| STATE004 | `ComputedStateAssignment` | Assignment to a computed state variable (which is read-only) | Error | semantic-rules.md §STATE004 |
| STATE005 | `StateAlwaysNotBoolean` | A line of the `always:` block of `state:` is not boolean | Error | semantic-rules.md §STATE005 |
| STATE006 | `ComputedChangesState` | A computed state body assigns a state variable, writes one of its elements or changes it in place | Error | semantic-rules.md §STATE006 |
| STATE007 | `StateChangedOutsideItsFile` | Code in another file assigns, element-writes or changes in place a state variable of an imported file (MOD-16, STA-04) | Error | semantic-rules.md §STATE007 |

### Import Codes (IMPORT)

Emitted by the module resolver.

| Code | Name | Short Description | Severity | Defined In |
|------|------|-------------------|----------|------------|
| IMPORT001 | `CircularDependency` | Two or more modules import each other in a cycle (`Circular dependency detected: a -> b -> a`, with a help on breaking the cycle) | Error | semantic-rules.md §IMPORT001 |
| IMPORT002 | `ModuleNotFound` | The import names no file under the project root (a missing file is always IMPORT002, MOD-07), or names a built-in module (`math` needs no import, MOD-11) or a library | Error | semantic-rules.md §IMPORT002 |
| IMPORT003 | — | **Retired.** Single-function imports were removed (decision 2.3, batch 2); an import names a whole file. The code is not reused. | — | semantic-rules.md §IMPORT003 |
| IMPORT004 | `DuplicateImportItem` | Same item appears more than once in an import list | Error | semantic-rules.md §IMPORT004 |
| IMPORT005 | `AmbiguousImportedName` | A short name brought in by two single-name imports, or both declared in the file and imported, is used | Error | semantic-rules.md §IMPORT005 |
| IMPORT006 | `StartInImportedFile` | A `start:` block in an imported file: only the program's entry file has `start:` (decision 2.4, batch 2) | Error | semantic-rules.md §IMPORT006 |

### Plugin Codes (PLUGIN)

Emitted by the plugin loader.

| Code | Name | Short Description | Severity | Defined In |
|------|------|-------------------|----------|------------|
| PLUGIN001 | `PluginNotFound` | Referenced plugin is not installed | Error | semantic-rules.md §PLUGIN001 |
| PLUGIN002 | `PluginRegistrationConflict` | Two plugins handle the same block name, or declare the same bridge function name with different signatures (params, return type or `expand_strings`); the message names both plugins and the function. Identical redeclarations are accepted | Error | semantic-rules.md §PLUGIN002, plugin-contract.md §1.2 |
| PLUGIN003 | `PluginExpansionFailed` | A plugin could not expand a block: its `expand` (or `validate`) export returned an error for the block. The diagnostic points at the user's block (file, line and column), not at the top of the file | Error | semantic-rules.md §PLUGIN003, plugin-contract.md §5.4 |
| PLUGIN004 | `ArtifactBuildCycle` | Building a plugin artifact would build itself again (a nested artifact build cycle); the build stops and names the plugin | Error | plugin-contract.md §5 |
| PLUGIN006 | `UnsupportedExpansionVersion` | Plugin declares `expansion_version` higher than the compiler's `HIGHEST_SUPPORTED_EXPANSION_VERSION`; the compiler refuses to load it rather than silently falling back to a wrong ABI | Error | typed-emission.md §14 |
| PLUGIN007 | `BridgeHostClassMismatchInEmission` | `_emit_external` was called with a `host_class_lp` that does not match the active build target (e.g. a server-only bridge emitted for a browser build) | Error | typed-emission.md §14 |
| PLUGIN008 | `ConsumedHandleReuse` | A plugin passed a handle to a constructor that had already consumed it; typed-emission enforces single-ownership on every arena node | Error | typed-emission.md §14 |
| PLUGIN009 | `PluginTrapDuringTypedEmission` | The plugin's `expand_block_typed` WASM function trapped (unreachable, OOB memory access, etc.) during a v3 typed-emission call | Error | typed-emission.md §14 |
| PLUGIN010 | `LegacyV1PluginRejected` | A plugin built against the v1 string-emission ABI was refused by a compiler build mode that requires typed emission (e.g. strict mode or a future compiler release that drops v1 support) | Error | typed-emission.md §14 |
| PLUGIN011 | `ExpansionCycle` | A plugin's expansion keeps producing framework blocks: a block was still being expanded after 8 nested passes, typically because the plugin re-emits its own block. The message names the plugin and the block (`plugin 'frame.x' keeps producing framework blocks: the 'name:' block was still being expanded after 8 passes (a plugin must not re-emit its own block)`) | Error | plugin-contract.md §5.5 |
| PLUGIN012 | `ExpressionInStatementContext` | The user-authored source fragment passed to `_emit_stmt_from_source` parses as a valid expression but is not a valid statement in a statement context (e.g. bare `1 + 1`) | Error | typed-emission.md §3.11 |
| PLUGIN013 | `InvalidBatchSpec` | The JSON spec passed to `_emit_helpers_batch` or `_emit_class_full` is malformed, exceeds the 100-function batch limit, contains an unknown statement or expression `kind`, or references an unresolvable type or identifier | Error | typed-emission.md §3.12, §3.13 |
| PLUGIN014 | `StickyErrorTripped` | A typed-emission bridge failed (null / consumed / out-of-range handle, LP-string malformed, JSON invalid, etc.) and set the arena's sticky-error flag. All subsequent bridge calls short-circuit until the plugin queries `_ctx_had_error(ctx)` and returns, or calls `_ctx_clear_error(ctx)`. The auto-emitted diagnostic uses this code by default; plugins MAY override the (code, message) pair via `_ctx_set_error_context(ctx, code, message)` before the first failure to attribute the diagnostic to a plugin-authored code | Error | typed-emission.md §3.15 (Amendment 5) |
| PLUGIN015 | `InvalidExpressionSource` | The user-authored source fragment passed to `_emit_expr_from_source` is not a syntactically valid Clean expression | Error | typed-emission.md §3.16 (Amendment 6) |
| PLUGIN016 | `StatementInExpressionContext` | The user-authored source fragment passed to `_emit_expr_from_source` parses as a valid statement but is not a valid expression in an expression context (e.g. `return 42`, `x = 1`) — symmetric to PLUGIN012 | Error | typed-emission.md §3.16 (Amendment 6) |
| PLUGIN017 | `InvalidEmissionArgument` | A typed-emission bridge (`_emit_function`, `_emit_capability`) received an argument it cannot use: an invalid arena `ctx` (not called from an active expand/assemble slot), a pointer to unreadable memory or an empty name, a malformed `params_json`, or a type, default-value or body handle that does not resolve. The message names the bridge and, when known, the function (`` _emit_function for `name`: params_json is malformed: ... ``) | Error | typed-emission.md §3.1, §3.18 |
| PLUGIN018 | `AssembleTypedIllegalBridge` | A structural typed-emission bridge (`_emit_function`, `_emit_class_full`, `_emit_stmt_from_source`, etc.) was called from inside `assemble_typed`. Only `_inject_source_file` is legal in that slot | Error | assemble.md §6.2 |
| PLUGIN019 | `PluginHelperNotEmitted` | A program calls a plugin function whose `plugin.toml` entry has `maps_to_helper`, but no block of the program made the plugin emit that helper (for example `auth.consumeResetToken` without an `auth:` block). The diagnostic is at the call and names the function, the plugin and the helper | Error | semantic-rules.md §PLUGIN019 |

### Concurrency Codes (CONC)

Emitted during HIR validation.

| Code | Name | Short Description | Severity | Defined In |
|------|------|-------------------|----------|------------|
| CONC001 | — | **Retired.** A `state:` variable may be used in a `background` line: a program runs one task at a time and the call's arguments are taken where the line stands (specification 19). The code is not reused. | — | — |
| CONC002 | `RequestContextOutsideHandler` | A request-context call (`req.*`, `res.*`, `session.*`, `auth.*` except `auth.hashPassword`, `auth.verifyPassword`, `auth.hasPermission`, `auth.createResetToken` and `auth.consumeResetToken`, which take no request) outside a request handler: `"Request-context builtin '{ns}.{fn}' is used outside a request handler (CONC002). ..."`. A function is a handler when it is a generated route wrapper, has a parameter named `req` / `request` or of type `Request`, or is registered through a bridge that declares `registers_handler_at_arg`. A local variable of that name shadows the namespace. (A bare `req` / `res` / `session` variable outside a handler is SEM007.) | Error | plugin-contract.md §3.6 |

### Compilation Codes (COM)

Emitted during WASM code generation.

| Code | Name | Short Description | Severity | Defined In |
|------|------|-------------------|----------|------------|
| COM001 | `WasmGenerationError` | Code generator failed to produce valid WASM for a construct | Error | semantic-rules.md §COM001 |
| COM002 | `OptimizationError` | Optimization pass produced invalid code | Error | semantic-rules.md §COM002 |
| COM003 | `MemoryLayoutError` | Memory allocation or layout calculation failed | Error | semantic-rules.md §COM003 |
| COM004 | `ModuleResolutionError` | Multi-file compilation failed to resolve module dependencies (no longer used for a missing import, which is IMPORT002) | Error | semantic-rules.md §COM004 |
| COM005 | `TargetSpecificError` | Compilation target does not support a required feature | Error | semantic-rules.md §COM005 |
| COM006 | `FunctionNotFoundDuringCompilation` | Function passed semantic analysis but could not be located during code generation | Error | semantic-rules.md §COM006 |

### Validator Codes (VAL)

Emitted while reading a `validator` block (parser) and turning it into its class (HIR builder). See `stdlib-validator.md` and `docs/libraries/validator.md` §6.

| Code | Name | Short Description | Severity | Defined In |
|------|------|-------------------|----------|------------|
| VAL001 | `UnknownRule` | A line of a `validator` block that is no line of the block: an unknown rule word (`foo:`, the removed `oneOf:`, `length:`, `messages:`), a `message:` under a rule that never fails or out of place, a line under `extends:` / `check:` | Error | semantic-rules.md §VAL001 |
| VAL002 | `RuleValueInvalid` | A rule's value of the wrong form: `min:` with text, `type:` with an unknown type, `required: false` / `trim: false`, a bare pattern name, a quoted valid field name, an unknown placeholder or one its rule does not give, a second `check:` line, `sameAs:` / `requiredIf:` naming the field itself | Error | semantic-rules.md §VAL002 |
| VAL003 | `UnknownPattern` | `match:` names no pattern of the pattern list | Error | semantic-rules.md §VAL003 |
| VAL004 | `CustomCheckInvalid` | `custom:` names a class that does not claim the capability `Check` (or no class, in a file without imports) | Error | semantic-rules.md §VAL004 |
| VAL005 | `FieldNameMissing` | A `field` entry without a name or colon, a rule line outside a field entry, or `Rules.checkField("x", …)` with a field the block does not have | Error | semantic-rules.md §VAL005 |
| VAL006 | `InputCheckInvalid` | `check:` names a class that does not claim the capability `CheckInput` (or no class, in a file without imports) | Error | semantic-rules.md §VAL006 |
| VAL007 | `NestedRulesUnknown` | `rules:` names no `validator` block | Error | semantic-rules.md §VAL007 |
| VAL008 | `RulesConflict` | A field combines rules that cannot both hold: `default:` with `required: true`, `items:` without `type: list`, `rules:` without `type: pairs`, a rule on the wrong type, a rule or field written twice, `sameAs:` / `requiredIf:` under `items:` | Error | semantic-rules.md §VAL008 |
| VAL009 | `ExtendsInvalid` | `extends:` names no `validator` block, appears twice, or a chain of `extends:` comes back to its own block | Error | semantic-rules.md §VAL009 |

### Build Codes (BLD)

BLD001 is retired with the `build:` block (FS-11); the `BLD-*` codes are emitted by the multi-file compiler during project layout discovery.

| Code | Name | Short Description | Severity | Defined In |
|------|------|-------------------|----------|------------|
| BLD001 | `InvalidBuildConfiguration` | Retired with the `build:` block (FS-11): a `build:` block is SYN002; `stripChecks: true` is a package-manifest setting | — | semantic-rules.md §BLD001 |
| BLD-LAYOUT | `ObsoleteRenderTargetLayout` | Project still uses the pre-frame.ui-2.7 `app/web/` folder convention while the active plugins describe the nested `app/ui/web/` layout | Error | semantic-rules.md §BLD-LAYOUT |
| BLD-MANIFEST | `CodeAfterPackageManifest` | A `package:` manifest file contains a top-level line (`start:`, `functions:`, ...) after the manifest; that code would never be compiled | Error | semantic-rules.md §BLD-MANIFEST |

### Runtime Codes (RUN)

Not emitted by the compiler. Raised during WASM execution by the host runtime.

| Code | Name | Short Description | Severity | Defined In |
|------|------|-------------------|----------|------------|
| RUN001 | `MemoryViolation` | WASM execution accessed memory outside allocated bounds | Runtime | semantic-rules.md §RUN001 |
| RUN002 | `StackError` | WASM stack overflow or underflow during execution | Runtime | semantic-rules.md §RUN002 |
| RUN003 | `ArithmeticError` | Integer `/` or `%` by zero, or integer `^` with base 0 and a negative exponent ("division by zero"), and integer overflow ("integer overflow") stop the program and are not catchable (decision 2.1); a value that does not fit its integer type ("<v> does not fit in <type>") is a catchable failure; number arithmetic follows IEEE (inf/NaN) | Runtime | semantic-rules.md §RUN003 |
| RUN004 | `ReferenceError` | None or invalid reference accessed at runtime (raised by `expr!` on none) | Runtime | semantic-rules.md §RUN004 |
| RUN005 | `AssertionFailure` | A contract was false at runtime: `before:` / `require`, `after:` / `ensure`, a class's or a state's `always:` (not catchable) | Runtime | semantic-rules.md §RUN005 |
| RUN006 | `JsonParseError` | `json.textToData` on malformed JSON no other code covers ("JSON parse error: malformed JSON") — catchable, `error.code` is `"RUN006"` | Runtime | semantic-rules.md §RUN006 |
| RUN007 | `JsonInvalidNumber` | `json.textToData`: an invalid number, or one out of the 64-bit float range ("JSON parse error: invalid number") — catchable | Runtime | semantic-rules.md §RUN006 |
| RUN008 | `JsonInvalidString` | `json.textToData`: an invalid string (bad escape, control character, lone surrogate) or text that is not UTF-8 ("JSON parse error: invalid string") — catchable | Runtime | semantic-rules.md §RUN006 |
| RUN009 | `JsonInvalidStructure` | `json.textToData`: a misplaced or missing `,` `:` `]` `}`, or text after the value ("JSON parse error: invalid structure") — catchable | Runtime | semantic-rules.md §RUN006 |
| RUN010 | `JsonDepthExceeded` | `json.textToData`: nesting deeper than 1000 levels ("JSON parse error: nesting deeper than 1000 levels") — catchable | Runtime | semantic-rules.md §RUN006 |
| RUN021 | `AnyConversionFailed` | A conversion out of `any` (`asInteger()` and its siblings, including `asBytes()`, or `ClassName.fromData`) found a type tag it does not accept ("expected <T>, got <tag>") — catchable, `error.code` is `"RUN021"` | Runtime | semantic-rules.md §RUN021 |
| RUN022 | `IndexOutOfRange` | A list index outside `0` to `length() - 1` ("index <i> is outside a list of length <n>"), a `bytes` index outside `0` to `length() - 1` ("index <i> is outside bytes of length <n>") or a text position outside the text for `charAt`, `charCodeAt`, `substring` ("index <i> is outside a text of length <n>", "substring end <e> is before its start <s>") — stops the program, not catchable (was RUN006) | Runtime | semantic-rules.md §RUN022 |
| RUN023 | `MatrixSizeMismatch` | Matrix sizes that do not fit ("matrix sizes do not match", "matrix is not square", "matrix rows differ in length") — stops the program, not catchable; a singular matrix stays a catchable failure | Runtime | semantic-rules.md §RUN023 |

---

## Diagnostic Format

The command-line compiler prints each diagnostic in this form:

```
error[<CODE>]: <message>
  --> <file>:<line>:<column>
   |
 <n> | <source line>
     |         ^
     |         <message, shortened>
   |
  help: <hint, when there is one>
```

A warning starts with `warning[<CODE>]`. After the last diagnostic the compiler prints a summary (`Summary: 1 error found`).

**Example:**
```
error[SEM001]: Type annotation 'integer' contradicts the inferred type 'string' for variable 'x'
  --> main.cln:2:10
   |
   1 | start:
   2 | 	integer x = "hello"
     | 	        ^
     | 	        Type annotation 'integer' contradicts the infer...
   3 | 	print(x)
   |
  help: Change the type annotation to 'string' or change the initializer to produce a 'integer'
```

With `--json` (for example `cln check --json file.cln`), each diagnostic is an object with `severity`, `message`, `file`, `line`, `column`, `code` and, when known, `byte_start`.

Every compiler-produced diagnostic must include a code. A diagnostic without a code is incomplete and violates Principle 4. Known gaps: plugin errors carry their code inside the message text and `code` is `null` in JSON (finding A8-8). A failure reported by a plugin's own expansion is PLUGIN003; it is located at the user's block (plugin-contract.md §5.4), not at the top of the file.

---

## Reserved Ranges

The following code numbers are reserved for future use. Do not assign them without updating this registry and `spec/semantic-rules.md`.

| Range | Status |
|-------|--------|
| SYN010, SYN013–SYN099 | Reserved |
| SYN103–SYN199 | Reserved (extension range for AI-metadata syntax codes) |
| SEM017–SEM021, SEM030–SEM099 | Reserved (SEM015, SEM016 and SEM022–SEM027 take the new project's numbers) |
| SCOPE008–SCOPE099 | Reserved |
| FUNC014–FUNC099 | Reserved |
| CLASS013–CLASS099 | Reserved |
| IDX006–IDX099 | Reserved |
| STATE008–STATE099 | Reserved |
| IMPORT003 | Retired (single-function imports removed); never reassigned |
| IMPORT007–IMPORT099 | Reserved |
| PLUGIN003 | Assigned — `PluginExpansionFailed` (plugin-contract.md §5.4) |
| PLUGIN004 | Assigned — `ArtifactBuildCycle` (nested plugin artifact build) |
| PLUGIN005 | Reserved |
| PLUGIN006–PLUGIN010 | Assigned — typed-emission ABI errors (sub-cycle 2, typed-emission.md §14) |
| PLUGIN011 | Assigned — `ExpansionCycle` (plugin-contract.md §5.5) |
| PLUGIN012 | Assigned — `ExpressionInStatementContext` (typed-emission.md §3.11) |
| PLUGIN013 | Assigned — `InvalidBatchSpec` (typed-emission.md §3.12, §3.13; Amendment 3) |
| PLUGIN014 | Assigned — `StickyErrorTripped` (typed-emission.md §3.15; Amendment 5) |
| PLUGIN015 | Assigned — `InvalidExpressionSource` (typed-emission.md §3.16; Amendment 6) |
| PLUGIN016 | Assigned — `StatementInExpressionContext` (typed-emission.md §3.16; Amendment 6) |
| PLUGIN018 | Assigned — `AssembleTypedIllegalBridge` (assemble.md §6.2) |
| PLUGIN017 | Assigned — `InvalidEmissionArgument` (typed-emission.md §3.1, §3.18) |
| PLUGIN019 | Assigned — `PluginHelperNotEmitted` (semantic-rules.md §PLUGIN019) |
| PLUGIN020–PLUGIN099 | Reserved |
| CONC001 | Retired (state variables are allowed in `background` lines, specification 19); never reassigned |
| CONC003–CONC099 | Reserved |
| BLD002–BLD099 | Reserved |
| COM007–COM099 | Reserved |
| RUN011–RUN020, RUN024–RUN099 | Reserved (RUN006–RUN010 and RUN021–RUN023 take the new project's numbers; RUN006 was the catchable list index error before compiler 0.33.204) |
