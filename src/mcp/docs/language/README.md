# Clean Language

**Status:** Old toolchain (compiler 0.33.236) — the single source of truth for the language
**Mirrors:** new specs language/README.md (working specs copied 2026-12-04)
**Audience:** Clean programmers, and anyone building a tool that must agree on what an old-toolchain program means
**Scope:** The reading order of the language chapters and where the reference pages are

**In short:** this folder is the specification of the language the old compiler implements, in the layout of the new specs. Start with [design](design.md), then read the chapters in the order below; the reference pages at the end are for looking things up. Libraries (`frame.*` plugins) are in [`../libraries/`](../libraries/). Concrete syntax is also in `foundation/spec/grammar/grammar.ebnf` (the parser contract). The previous chapters (`specification 1.0`) are archived in [`../archive/`](../archive/README.md).

## Syntax
- [File structure](syntax/file-structure.md) — how a `.cln` file is organized
- [Expressions](syntax/expressions.md) — arithmetic, logical and comparison expressions
- [Statements](syntax/statements.md) — declarations, assignments, blocks
- [Control flow](syntax/control-flow.md) — `if`, `iterate`, `while`
- [Method-style syntax](syntax/method-syntax.md) — method vs. namespace calls
- [Apply-blocks](syntax/apply-blocks.md) — the apply-block DSL
- [Block handlers](syntax/block-handlers.md) — how libraries (plugins) define new DSL blocks

## Types
- [Type system](types/type-system.md) — primitive and composite types, conversions
- [Classes and objects](types/classes.md) — class syntax, inheritance, methods
- [Contracts](types/contracts.md) — `require`, `ensure`, `always:`

## Meaning
- [Functions](functions.md) — declaration, parameters, return values
- [Modules and imports](modules.md) — file-level imports and library scope
- [Error handling](errors.md) — `onError` and error propagation
- [Asynchronous programming](async.md) — `start`, `later`, `background`
- [State management](state.md) — declaration, mutation, observation
- [Testing](testing.md) — the `tests:` block
- [AI integration](ai.md) — `spec`, `source:`

## Reference
- [Lexical structure](syntax/lexical.md) — tokens, keywords, whitespace
- [Semantic rules](semantics.md) — every check the compiler makes beyond syntax, by error code
- [Error codes](../platform/error-codes.md) — the registry of every diagnostic code
- [Glossary](../glossary.md) — terms

### Standard library
- [Core](stdlib/core.md) — built-in modules: `math`, `string`, `list`, `file`, `http`, `time`, `json`, `input`; matrices; pattern names
