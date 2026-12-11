# AI Integration

**Status:** Old toolchain (compiler 0.33.212)
**Mirrors:** new specs language/ai.md (working specs copied 2026-12-04)
**Audience:** Clean programmers and AI agents that link code to the specification documents it implements
**Scope:** The `spec` line, the `source:` block, and how AI agents reach the toolchain
**Related:** [Functions — Function Header](functions.md#function-header), [File Structure](syntax/file-structure.md), [MCP onboarding](../compiler/mcp-onboarding.md)

**In short:** a `spec` line links a function to the document that specifies it, and a `source:` block marks a whole file as generated from one. Both are metadata: they never change what the program does, but tools read them to trace code back to its specification.

All examples use tab indentation, which the old compiler requires (`SYN003` for spaces). The old compiler wants `start:` before `functions:` (`SYN007`), so examples put `start:` first.

## Overview

Three constructs link code to its specifications:

- **Traceability:** a `spec` line links a function to its specification document.
- **Purpose:** a `description` line says what a function is for ([Functions — Function Header](functions.md#function-header)).
- **Source attribution:** a `source:` block marks a generated file with its specification source.

There is no `intent` line: `intent "..."` is `SYN002` ("`intent` was removed: state the function's purpose with `description \"...\"` as the first line of its body"). `cln migrate` turns an `intent` that opens the body into its `description`.

> **Decided:** `intent` was removed; a function's purpose is its `description` line (AI-07).

## The `spec` Keyword

**The `spec` keyword links a function or method to its specification document.**

**Syntax:**
```text
spec "path/to/specification.md"
```

**Rules:**
- It is a line of a function or method header: after `description` and `input`, before `before:` / `after:` and any code. Anywhere else — after code, inside an `if`, in `start:` — it is `SYN002` ("`spec` links a function to its document: write it in the function's header, the first lines of its body"). At the top level of a file it is `SYN001` (`Unexpected token at top level: Spec`).
- The path must be a string literal; `spec` with nothing after it, or with a name such as `spec p`, is `SYN100` (`Expected string literal after 'spec'`).
- The path starts at the project root: an absolute path such as `spec "/abs/path.md"` is `SYN102` ("spec path `/abs/path.md` is absolute: write this path from the project root"). It may name a file of any type, and the compiler never checks that the file exists.
- Multiple `spec` lines are allowed (for referencing multiple specs).
- `spec` is a reserved word: `string spec = "a"` is `SYN009` ("`spec` is reserved and cannot be used as a name").

> **Decided:** `spec` only in a function header, with a path from the project root (AI-01, AI-02).

The header lines come in a fixed order: `description`, then `spec`, then `before:` / `after:`. A `description` anywhere but the first line of the body — after a `spec`, a second `description`, after code — is `CLASS005` ("`description` must come first in the function header, before `spec`, `before:`, `after:` and the code").

The example is in [Combined Usage Example](#combined-usage-example).

## The `source:` Block

**The `source:` block marks a file as generated from a specification document.**

**Syntax:**
```clean
source:
	spec: "path/to/specification.md"
	version: "commit-hash-or-version"
```

**Rules:**
- It has a fixed place: after `libraries:` and `import:`, before `start:` and every other section ([File Structure](syntax/file-structure.md)); out of place is `SYN007` ("`source:` must come before `start:`").
- A file has at most one; a second is `SYN002` (`` a file has at most one `source:` block ``).
- It holds the fields:
  - `spec`: Path to the source specification file
  - `version`: Version identifier (git hash, version number, etc.)
- Both fields are required and neither may be empty: a missing one is `SYN002` ("A `source:` block names both `spec` and `version`, neither empty: add `version: \"...\"`"). Each key is written with its `:`; `spec "a.md"` is `SYN002` ("Write the key with a colon"), which `cln migrate` adds. Any other key is `SYN001` (`Unknown key 'author' in source: block`). Each value must be a string in double quotes.
- Indicates the file was generated from a formal specification.

> **Decided:** both fields, each key with its `:` (AI-04, AI-05).

The example is in [Combined Usage Example](#combined-usage-example).

## Combined Usage Example

One file using `source:`, `spec` and `description` together. It builds, runs (prints `true`, then `false`) and its tests pass with `cln test`:

```clean
source:
	spec: "specs/authentication.md"
	version: "2.1.0"

start:
	print(authenticateUser("john", "SecurePass123"))
	print(authenticateUser("john", "WrongPass"))

functions:
	boolean authenticateUser(string username, string password)
		description "Authenticate a user with username and password credentials"
		spec "specs/authentication.md"
		before:
			username.length() > 0
			password.length() >= 8
		string? storedHash = loadPasswordHash(username)
		if storedHash isnt none
			return checkPassword(password, storedHash)
		return false

	string? loadPasswordHash(string username)
		description "Read the stored password hash of a user, or none when the user does not exist"
		spec "specs/authentication.md"
		if username == "john"
			return hashPassword("SecurePass123")
		return none

	string hashPassword(string password)
		description "Make a stand-in hash of a password (a real app uses the auth plugin)"
		spec "specs/authentication.md"
		before:
			password.length() >= 8
		return "hash:{password}"

	boolean checkPassword(string password, string storedHash)
		description "Check a password against its stored hash"
		spec "specs/authentication.md"
		before:
			storedHash.length() > 0
		return hashPassword(password) == storedHash

tests:
	"authenticate valid user": authenticateUser("john", "SecurePass123") == true
	"reject invalid password": authenticateUser("john", "WrongPass") == false
```

## Best Practices

**Write the header lines first, in the order `description`, `spec`, then `before:` and `after:`.** The old compiler enforces the place of the contract blocks only (see [The `spec` Keyword](#the-spec-keyword)), but readers and tools find the metadata faster when it opens the body.

**Keep the description to one clear sentence about the function's purpose.**

```text
description "Calculate compound interest over a given period"  // ✅ Good
description "This function does stuff with numbers"            // ❌ Too vague
```

**Use meaningful version identifiers in `source:` blocks.**

```clean
source:
	spec: "specs/payment.md"
	version: "a3f2c1d"    // ✅ Git hash
```

## Notes

**These constructs are metadata and do not affect runtime behavior.**

- The compiler drops `spec`, `intent` and `description` lines when it builds the program; the `source:` block produces no code.
- Tools can read them to check that implementations match their specifications.

A `spec` line without a path is `SYN100` ("Expected string literal after 'spec'"), defined in [Semantic Rules](semantics.md). An absolute `spec` path is `SYN102`. `SYN101` is retired with the `intent` line, which is `SYN002`.

## AI Agent Setup (MCP Server)

**AI agents reach the old toolchain through the MCP server built into the compiler.** `cln mcp-server` runs it over stdio (JSON-RPC 2.0). `cln mcp-config` prints the JSON an AI client needs to start it; `--format` picks the shape for a given client (see `cln mcp-config --help`). The server has 29 tools, among them `get_quick_reference` (call first), `check`, `compile`, `get_specification` and `explain_error`; the full list is in [MCP onboarding](../compiler/mcp-onboarding.md).

A plugin can give agents extra context with an `[ai]` section in its `plugin.toml` (description, examples, constraints, patterns), which the `list_plugins` and `get_plugin_examples` tools return.

> **Not ported (class D):** in new the one MCP server belongs to the Framework, not the compiler; it is run with `cln mcp` and registered with `cln mcp install`. Old has neither command (`cln mcp` is "unrecognized subcommand"); this needs the new Framework/Manager split. Gap AI-10.
