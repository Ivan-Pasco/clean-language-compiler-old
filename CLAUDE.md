# CLAUDE.md

Development guidance for the Clean Language compiler.

## Mandatory Requirements

- **NEVER mention Claude Code in any documents, git commits, or any part of the code**

## Project Goal

100% compilation and execution success for all test files in `tests/cln/`. No placeholders, no workarounds, no hidden failures. Fix root causes, not symptoms. Never modify tests to pass — fix the compiler instead.

## MCP Server — Use It First

**CRITICAL: Before writing ANY Clean Language code, call `get_quick_reference` from the clean-language MCP server.** This gives you the correct, up-to-date syntax. Do NOT write Clean code from memory — always verify against the MCP tools.

Main MCP tools: `get_quick_reference`, `check`, `compile`, `parse`, `get_specification`, `list_functions`, `list_types`, `list_builtins`, `list_plugins`, `get_architecture`, `explain_error`. The server has 29 tools; the full list is in [`foundation/docs/compiler/mcp-onboarding.md`](../foundation/docs/compiler/mcp-onboarding.md).

The MCP server is configured in `.mcp.json` (this folder and the parent folder); it runs `~/.cleen/bin/cln mcp-server`.

## Language Specification

The **single source of truth** for the Clean Language is:
- **[Language docs](../foundation/docs/language/README.md)** — the language, in the new project's layout, describing what this compiler does: every chapter, every check by error code in [`semantics.md`](../foundation/docs/language/semantics.md), the core library in [`stdlib/core.md`](../foundation/docs/language/stdlib/core.md)
- **[Library docs](../foundation/docs/libraries/)** — the `frame.*` libraries (plugins)
- **[Error code registry](../foundation/docs/platform/error-codes.md)** and **[glossary](../foundation/docs/glossary.md)**
- **[`foundation/spec/grammar/grammar.ebnf`](../foundation/spec/grammar/grammar.ebnf)** and **[`foundation/spec/framework/grammar/`](../foundation/spec/framework/grammar/)** — formal EBNF (authoritative for concrete syntax only)
- **Convergence mode:** every decision in `foundation/convergence/decisions/` is implemented (0.33.236 and later) and the docs switch-over (Phase 6) is done; status per page in `foundation/convergence/STATUS.md`, plan in `ROADMAP.md`. New work is bug fixes or new recorded decisions.
- `foundation/docs/archive/` holds the retired `specification 1.0` and the former `foundation/spec/*.md` references (semantic-rules, error-codes, type-system, stdlib-reference). Never cite them.

`build.rs` vendors `docs/platform/error-codes.md` + `docs/language/semantics.md` into `src/error/spec/` (for `cln explain`, `list_error_codes`, `explain_error`) and the language/library pages into `src/mcp/docs/` (for `get_specification`, `get_feature_spec`); commit the refreshed copies with the change. The `get_quick_reference` text is `src/mcp/quick_reference.md` — every ```clean block in it must compile (test `quick_reference_examples_compile`).

When resolving syntax ambiguity, the EBNF takes precedence; on meaning, the language docs win. If something is not in the docs, propose a doc change before implementing it. When something is added, update both the language docs and the EBNF.

See also: **[KNOWLEDGE.md](./KNOWLEDGE.md)** — known fragile areas in compiler code.

## Platform Architecture

The compiler generates WASM imports — it does NOT implement runtime functions.

- **[Execution Layers](../foundation/spec/platform/EXECUTION_LAYERS.md)** — read FIRST before implementing any function
- **[Host Bridge](../foundation/spec/platform/HOST_BRIDGE.md)** — Layer 2 portable functions
- **[Memory Model](../foundation/spec/platform/MEMORY_MODEL.md)** — WASM memory layout
- **[Server Extensions](../foundation/spec/platform/SERVER_EXTENSIONS.md)** — Layer 3 HTTP functions
- **[Architecture Boundaries](../foundation/docs/governance/ARCHITECTURE_BOUNDARIES.md)** — component responsibilities

**Rule of thumb:** If a function needs I/O, network, or database, it belongs in a plugin declaration, NOT in the compiler registry.

### Compiler Built-ins (`src/resolver/symbol_table.rs`) — What Belongs Here

The built-in functions and namespaces are registered in the resolver's global symbol table (`GlobalSymbolTable::add_builtins`); MCP `list_builtins` reads the same table. `src/builtins/registry.rs` only holds the `BuiltinType` enum used by the bridge-function ABI.

- Global functions: print, printl, println, input, input_integer, input_number, input_string, input_yesNo, error (bare abs/sqrt/pow/min/max/toString are not built-ins — use `math.*` and `.toString()`, spec 17 one-name rule)
- No built-in classes: text becomes a number with `.toInteger()` / `.toNumber()` (`Integer.parse` was removed, #183)
- Lowercase namespaces (18 in 0.33.189): math.*, string.*, list.*, json.*, validator.*, input.*, file.*, fs.*, http.*, crypto.*, jwt.*, db.*, auth.*, req.*, session.*, server.*, env.*, time.*
- Mostly pure WASM (implemented in the module): string.*, list.*, json.*, validator.*, math.* — but some math functions are host imports (e.g. `math.sin` → `math_sin`), as are `print`, `input` and number/text conversions (`float_to_string`, ...)
- I/O namespaces (file.*, fs.*, http.*, crypto.*, jwt.*, db.*, ...) are names the compiler registers so it can type calls; they lower to bridge imports that the host implements. The compiler emits the import, never the implementation.

Run MCP `list_builtins` for the current list. Everything else comes from plugin `[bridge]` declarations in `plugin.toml`.

### Bridge Function Call-Site Resolution

Bridge function call sites (e.g. `db.query(...)`) are syntactic sugar resolved during compilation to the canonical import name defined in `foundation/spec/platform/function-registry.toml`. The compiler emits exactly **one** WASM import per bridge function — the canonical `_namespace_fn` name. Hosts register only canonical names.

Dual emission of both `_namespace_fn` and `namespace.fn` as separate WASM imports is a **bug**, not a feature. The test in `tests/test_dual_naming_imports.rs` guards against this regression.

### WAT Spec Compliance

The compiler must generate WASM imports matching host bridge signatures exactly:
- String parameters use `(ptr: i32, len: i32)` pairs
- Integer values use `i64` for: `print_integer`, `int_to_string`, `string_to_int`
- Reference: `clean-server/host-bridge/tests/spec_compliance.wat`

## Common Commands

```bash
# Build
cargo build

# Test
cargo test
cargo test --lib
cargo test --test <name>        # one file from tests/*.rs, e.g. specification_parser_tests
python3 scripts/check_regressions.py

# Compile a file
cargo run --bin cln -- compile file.cln -o output.wasm

# Debug
cargo run --bin cln -- debug file.cln --show-ast
cargo run --bin debug_wasm -- file.wasm
```

Every `cln` subcommand, flag, environment variable and exit code: [`foundation/docs/compiler/cli-reference.md`](../foundation/docs/compiler/cli-reference.md).

## Automated Workflows

- **"comita"** → CI/CD workflow. See [scripts/CI_CD_WORKFLOW.md](./scripts/CI_CD_WORKFLOW.md)
- **"test"** → Unified testing strategy. See [tests/UNIFIED_TESTING_STRATEGY.md](./tests/UNIFIED_TESTING_STRATEGY.md)

## Architecture Overview

| Component | Location | Purpose |
|-----------|----------|---------|
| Lexer | `src/lexer/` | Token stream with indentation tokens |
| Parser | `src/parser/` | Token-driven recursive-descent parser (`token_parser/`); the Pest grammar only parses fragments |
| HIR | `src/hir/` | High-level intermediate representation |
| Resolver | `src/resolver/` | Name resolution and symbol management |
| Type Checker | `src/typechecker/` | Type inference and checking |
| MIR | `src/mir/` | Mid-level IR, optimization target |
| Code Generation | `src/codegen/` | WASM output via `wasm-encoder` |
| Builtins | `src/builtins/` | `BuiltinType` enum for the bridge ABI (built-ins are registered in `src/resolver/symbol_table.rs`) |
| Plugins | `src/plugins/` | Plugin system (plugin.toml parsing) |

Full documentation: [`foundation/docs/compiler/`](../foundation/docs/compiler/) (start with `compilation-pipeline.md`)

## Development Workflow

1. Update the token parser in `src/parser/token_parser/` if needed (`src/parser/grammar.pest` only for fragment parsing)
2. Extend AST in `src/ast/mod.rs`
3. Add parsing logic in `src/parser/`
4. Implement semantic analysis in `src/hir/` (validation), `src/resolver/` and `src/typechecker/`
5. Add code generation in `src/codegen/`
6. Write tests, update documentation and spec
7. Errors found → file a GitHub issue (`cln report` prints the command)

## Code Quality Rules

- No placeholder implementations — all code must be functional
- No `todo!()` macros in production code
- Strict semantic versioning: `MAJOR.MINOR.PATCH` only
- Track bugs as GitHub issues labeled `compiler-old`
- Fix root causes, not symptoms
- No backwards compatibility hacks needed — the spec is the source of truth

## Testing

- All test files: `tests/cln/` (organized by category)
- All compiled output: `tests/output/`
- Future/unimplemented features: `tests/cln/future/`
- Full methodology: [tests/UNIFIED_TESTING_STRATEGY.md](./tests/UNIFIED_TESTING_STRATEGY.md)

## MCP Ecosystem Catalog

The MCP `list_ecosystem` tool reads the installed plugin manifests (`~/.cleen/plugins/*/plugin.toml`) at call time; there is no hardcoded catalog to update.

## Cross-Component Work Policy

Do NOT directly edit code in other components. You CAN read other components to understand interfaces. You MUST NOT modify their code.

**When you discover something in another component, choose ONE channel:**

| What you found | Channel | Why |
|---|---|---|
| A **bug** (crash, wrong output, spec violation, regression) | **GitHub issue** — MANDATORY: `gh issue create --repo Ivan-Pasco/<repo>-old --label bug --label compiler-old` in the repo that owns the fix (`cln report` and the MCP `report_error` tool print the exact command) | The errors dashboard is offline; GitHub issues are the bug tracker, closed with `fixes #N` in the fixing commit. |
| A **design proposal, directive change, schema/API request, architectural ask** | Markdown file in `../foundation/management/cross-component-prompts/` | Requires discussion, not auto-fix. Not a bug. |

**Never** write a markdown prompt for something that is a bug. Bug reports that sit in a markdown file are not tracked; file a GitHub issue.

If in doubt: it's a bug → GitHub issue.

## Documentation Sync Protocol

Facts about the language live in `foundation/docs/language/` and `foundation/docs/libraries/` (concrete syntax in `foundation/spec/grammar/`). Facts about the platform live in `foundation/spec/platform/`. Do not duplicate them here — link to them instead.

**When you make a change in this component, update the corresponding spec file in the same commit:**

| Change type | Update required |
|-------------|-----------------|
| New language syntax | The chapter in `foundation/docs/language/` + `foundation/spec/grammar/grammar.ebnf` |
| New semantic rule or error code | `foundation/docs/language/semantics.md` + `foundation/docs/platform/error-codes.md` |
| New or changed type rule | `foundation/docs/language/types/type-system.md` |
| New or changed built-in function | `foundation/docs/language/stdlib/core.md` |
| New or changed library (plugin) block or API | `foundation/docs/libraries/<name>.md` + `foundation/spec/framework/grammar/frame-<name>.ebnf` |
| New or changed AST node | `foundation/spec/ast.md` |
| New or changed plugin contract | `foundation/spec/framework/plugin-contract.md` |
| New or changed host bridge function | `foundation/spec/platform/HOST_BRIDGE.md` |
| New or changed execution layer | `foundation/spec/platform/EXECUTION_LAYERS.md` |

The language and library docs are the single source of truth. Component documentation explains implementation — it does not redefine language rules.

## Cross-component prompts

The team publishes cross-component prompts, change requests, and handoffs at https://errors.cleanlanguage.dev/prompts.

- `/team-prompt` publishes a prompt. Use it when this session discovered something a session in a **different** component must know before working: a required change there, a discovered contract, a blocker needing a decision from another maintainer, or a session-end handoff whose next reader is in a different repo.
- `/team-prompts-list` fetches open prompts addressed to this component (inferred from `$PWD`). Consider running it at session start if the user asks for status.

Do **not** use these skills for:
- Compiler/plugin/runtime bug reports — those go through `report_error` via the MCP server.
- Same-component notes — use `TASKS.md` or a session-handoff markdown file.
- Chat.

The API token lives at `~/.config/clean-errors/api_token` (mode 600). Team members without it get it from the team vault.
