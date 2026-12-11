# MCP

**Status:** Old toolchain (compiler clean-language-compiler 0.33.221, plugin frame.mcp 3.0.0)
**Mirrors:** new specs `components/framework/libraries/mcp.md` (working specs copied 2026-12-04)
**Audience:** Application developers exposing their own MCP tools.
**Scope:** The `frame.mcp` plugin: tools, resources and prompts an application serves over MCP.
**Old sources:** `clean-framework/plugins/frame.mcp/` (plugin.toml, `src/main.cln`, plugin 3.0.0), `foundation/docs/archive/spec/framework/frame-mcp-semantics.md`, `foundation/spec/framework/grammar/frame-mcp.ebnf`, `foundation/docs/archive/companions/framework-plugins/mcp.md`.
**Gap report:** `foundation/convergence/gaps/lib-mcp.md`

> This file is the plugin an application uses to expose its own MCP tools. The compiler's own MCP server (`cln mcp-server`, used by AI clients to query and check Clean code) is a different thing.

---

## 1. Purpose

**`frame.mcp` lets an application offer tools, data and prompt templates to AI agents over the Model Context Protocol.**

`frame.mcp` is the plugin for building **Model Context Protocol (MCP) servers** in Clean Language. MCP is an open protocol (built on JSON-RPC 2.0) that standardizes how AI agents talk to external tools, data and prompt templates. An MCP server exposes three kinds of primitives:

- **Tools** — functions the AI can call to take actions or get computed data
- **Resources** — read-only URIs the AI can read to get structured data
- **Prompts** — message templates with arguments that the AI can render

```clean
mcp "blog-tools":
	transport: stdio
	tool "get_post":
		description: "Get a single post by ID"
		params:
			integer id
		Post? post = Post.first:
			where:
				id == params.id
		if post is none
			return mcp.error("Post not found")
		return mcp.json(post)
```

> **Decided:** the response helpers carry the library name, `mcp.json()`, `mcp.text()` and `mcp.error()`, not the bare `json()`, `text()`, `error()` of the new doc: `json` is a module name and `error(...)` already raises a failure (decision 4.1, gap MCP-01). The old names `mcpJson`, `mcpText`, `mcpError` are a compile error; `cln migrate` rewrites them (rule `mcp-calls`).

- Each file declares its server in one `mcp:` block.
- The plugin generates the whole protocol: the initialize handshake, method dispatch, param checks and error formatting. It provides two transports: `stdio` for local servers started by the AI client, and `http` for remote servers (HTTP POST plus a Server-Sent Events endpoint).
- Developers write only the tool, resource and prompt bodies.
- The plugin compiles everything into the application's WASM module. The transport itself runs in `clean-server` through the `_mcp_*` bridge functions (§6).

**Goals**
- One obvious way to expose AI-callable tools, resources and prompts.
- MCP protocol support without JSON-RPC boilerplate.
- Works with `frame.data` for database-backed tools and resources.
- Switch between stdio and HTTP with one config line.

---

## 2. Library Scope

**MCP files live in `app/mcp/`, a folder the plugin owns; both transports run under `clean-server`.**

```text
app/mcp/                    // owned by frame.mcp (plugin.toml [paths] owns)
app/mcp/*.cln               // MCP server files using the mcp: block
app/mcp/blog-tools.cln      // example: blog tool definitions
```

The plugin is switched on in the file's `libraries:` line (`libraries: mcp, data`), or in the project manifest's `target:` block:

```clean
libraries: mcp, data
```

```clean
package: BlogApp
	version: "1.0.0"

	target: server
		plugins: [frame.mcp, frame.data]
		entry: app/mcp/blog-tools.cln
```

With a `package:` manifest, every `.cln` file in `app/mcp/` is compiled into the build without an import (`implicit_import = true`). A file with an `mcp:` block outside `app/mcp/` still compiles, with the warning `mcp: blocks must be in app/mcp/`.

> **Not ported (class D):** `clean.toml [dependencies]` and `[folders] "app/mcp"` need the new project manifest; the old toolchain switches the library on with `libraries:` (gap MCP-11).

A build holds **one** MCP server. A second `mcp:` block in the same build — a second file in `app/mcp/`, or a second block in one file — is a compile error:

```
FRAME-MCP-E004: mcp "second" is a second MCP server in this build — mcp "first" was declared first. A build serves one MCP server: put every tool, resource and prompt of the server in one mcp: block, in one file of app/mcp/ (MCP-B001)
```

> **Decided:** no file is silently dropped: a second server in the build is a compile error naming both servers, as the new doc's `MCP002` does for a second stdio server (decision MCP-08). Several `http` servers on distinct paths need the `path:` setting and the server's route table, which are not ported (class D, gap MCP-02), so a build serves one server.

### 2.1 Transport and World

Not available in the old toolchain. There are no worlds: every build is a WASM module run by `clean-server`, and both transports run in it:

- `stdio`: the plugin puts the transport loop at the end of the program's `start:` code. `clean-server` runs `start:`, which reads requests from standard input until end of input, then the server goes on to its normal HTTP startup.
- `http`, in a build without `frame.server` endpoints: `start:` opens a separate listener (§3.5.2) and then waits for requests forever, so `start:` never returns.
- `http`, in a build that also has `frame.server` endpoints: the MCP endpoint is the route `POST /mcp` on the app's own address, beside the app's routes, and `start:` returns as usual (§3.5.2).

There are no `MCP001` / `MCP002` codes.

> **Not ported (class D):** the new library ties `stdio` to the `cli` world and `http` to the `server` world, with codes `MCP001` (`TransportWorldMismatch`) and `MCP002` (`MultipleStdioServers`); the old toolchain has no worlds or library packages (gap MCP-10).

### 2.2 Responsibilities

**frame.mcp owns:**
- Processing the `mcp:` blocks of `app/mcp/*.cln`
- The transport: the stdio read/write loop, the HTTP accept/respond loop, or the `POST /mcp` route on the app's server
- The MCP initialize handshake and capability answer
- JSON-RPC 2.0 dispatch: `initialize`, `ping`, `tools/list`, `tools/call`, `resources/list`, `resources/read`, `prompts/list`, `prompts/get`
- Checking tool params and turning them into typed Clean values
- Turning Clean return values into MCP content blocks
- The API key check (when configured)

**frame.mcp does NOT own:**
- Database queries — done with `frame.data` calls in tool bodies
- Session or cookie authentication — MCP clients are AI agents; use `apiKey:` when auth is needed
- HTTP routing for application endpoints — use `frame.server`
- Browser-to-server calls — use `frame.client`

---

## 3. Blocks and API

**One `mcp:` block per file, holding `tool`, `resource` and `prompt` sub-blocks, a transport, and the response helpers `mcp.json`, `mcp.text` and `mcp.error`.**

### 3.1 The `mcp:` Block

Each `app/mcp/*.cln` file holds exactly one `mcp:` block, the container for all its tools, resources and prompts. The server name is a quoted string. A second `mcp:` block is a compile error on that block (`FRAME-MCP-E004 ... is a second MCP server in this build`, MCP-B001; §2).

#### 3.1.1 Syntax

```clean
mcp "server-name":
	version: "1.0.0"
	description: "Human-readable description for AI clients"
	transport: stdio
```

For HTTP transport:

```clean
mcp "server-name":
	version: "1.0.0"
	description: "Human-readable description for AI clients"
	transport: http:
		port: 3001
		host: "0.0.0.0"
```

With API key authentication:

```clean
mcp "secure-server":
	version: "1.0.0"
	description: "Authenticated MCP server"
	transport: http:
		port: 3001
		host: "0.0.0.0"
	apiKey: env.get("MCP_API_KEY")
```

The config fields must come before the first `tool`, `resource` or `prompt`. A field after a primitive is an error (`config field ... must appear before the first tool/resource/prompt declaration (MCP-B006)`), and any other line at this level is an error (`unknown member`).

`transport:` is required. A block without it is a compile error:

```
mcp "s": transport: is required — write transport: stdio (the AI client starts the program and talks over standard input and output) or transport: http: (MCP-03)
```

`cln migrate` (rule `mcp-calls`) writes `transport: stdio`, the old default, into a block that has none.

Under `transport: http:` only `port:` and `host:` may appear; any other line is a compile error naming it (`unknown setting 'path: "/x"' under transport: http: — the settings are port: and host:`). `transport: stdio` takes no settings.

> **Not ported (class D):** the new HTTP transport takes `path:` (default `/mcp`) and is mounted on the server world's route table; the old one takes `port:` and `host:` (gap MCP-02).

> **Decided:** the config fields come before the first tool, resource or prompt, in one fixed place, as sections do in a file (decision MCP-22).

#### 3.1.2 Top-Level Fields

| Field | Type | Required | Default | Description |
|-------|------|----------|---------|-------------|
| `version` | string | no | `"1.0.0"` | Server version sent in the initialize answer (`serverInfo.version`) |
| `description` | string | no | none | Sent in the initialize answer as `instructions`; left out when empty |
| `transport` | keyword | **yes** | — | `stdio` or `http:` with `port:` / `host:` lines |
| `apiKey` | string expression | no | — | HTTP only. Every request must send `Authorization: Bearer <key>`. Read the key with `env.get`. With `transport: stdio` it is a compile error (MCP-B004) |

> **Decided:** `transport` is required, with no default: it decides how the program runs (decision MCP-03). The new §3.5.1 wording "stdio is the default" goes; stdio is only the most common choice.

> **Decided:** a stdio server has no `apiKey`: its one client is the process that started it, so a key adds no protection and puts a secret in the client's configuration (decision MCP-04). The new doc's `x-api-key` field for stdio is not used.

#### 3.1.3 One `mcp:` Block Per File Rule

See [§3.1](#31-the-mcp-block): a second `mcp:` block in a build is a compile error (`FRAME-MCP-E004`, MCP-B001).

#### 3.1.4 Registration

Switching the plugin on is covered in [§2 Library Scope](#2-library-scope).

### 3.2 Tools

A `tool` sub-block declares a function the AI can call. On a `tools/call` request the plugin checks the params, runs the tool body, and returns the result as a content block.

Every tool must have a `description:` line; without it the build fails (`tool "a" must have a description: field`). Tool and prompt names may not contain spaces and use only ASCII letters, digits and ``/-._~!$&'()*+,;=:@%{}[]?#``. All tool, resource and prompt names in one block must be different (`duplicate name ... (MCP-X001)`).

> **Decided:** `description:` is required on every tool, resource and prompt, since AI clients choose tools by it (decision MCP-20); names use the character set above and are unique in the block, since dispatch is by name (decision MCP-21).

#### 3.2.1 Syntax

```clean
mcp "blog-tools":
	transport: stdio

	tool "list_posts":
		description: "List published posts, newest first"
		params:
			integer limit = 10
		list<Post> posts = Post.find:
			where:
				published == true
			order:
				id desc
			limit: params.limit
		return mcp.json(posts)
```

#### 3.2.2 `params:` Block

`params:` declares the inputs the tool accepts. Each line is:

```text
<type> <name>
<type> <name> = <default>
```

A parameter with a default is **optional**; the default is used when the AI leaves it out. A parameter without a default is **required**. Required parameters must come before optional ones (`required params y must be declared before optional ones (MCP-T005)`). The form `id: integer` is rejected with a message that shows `integer id`. A name declared twice, or an empty default, is an error.

```clean
tool "get_post":
	description: "Get a single post by ID"
	params:
		integer id
		boolean includeComments = false
	Post? post = Post.first:
		where:
			id == params.id
	if post is none
		return mcp.error("Post not found", code: "NOT_FOUND")
	return mcp.json(post)
```

A missing required param, or a value of the wrong JSON kind, is answered with JSON-RPC error `-32602` (`Missing required param: name`, `Param text must be a string`) before the body runs.

#### 3.2.3 Accessing Parameters

Inside a tool body, parameters are read as `params.<name>`. A bare name (`id`) is an undefined variable (`SEM002`).

```clean
tool "greet":
	description: "Greet someone"
	params:
		string name
		string language = "english"
	if params.language == "spanish"
		return mcp.text("Hola, " + params.name + "!")
	return mcp.text("Hello, " + params.name + "!")
```

#### 3.2.4 Parameter Type Rules

| Clean type | Accepted JSON value |
|-----------|---------------------|
| `string` | JSON string |
| `integer` | JSON number with no `.` or exponent |
| `number` | JSON number (whole or with decimals) |
| `boolean` | `true` or `false` |
| `list<string>` (any `list<T>`) | JSON array (the items are not checked) |
| `any` | Any JSON value |
| a class or data model | Any JSON value; the param is read as `any` (its schema, §4.1, lists a data model's fields) |

#### 3.2.5 Tool Body

The tool body is ordinary Clean code: variables, conditionals, loops, `frame.data` queries and calls to the file's own functions. Every `return` in a tool must be `return mcp.json(...)`, `return mcp.text(...)` or `return mcp.error(...)`; any other return is an error (`must return mcp.json(), mcp.text() or mcp.error() on every path (MCP-T003)`). A body that can reach its end without returning is an error that names the tool and the statement it falls through after (`tool "a" can reach the end of its body without returning — the path after `if params.x == 1` falls through ... (MCP-T003)`). Shapes the plugin does not follow (for example a `while true` loop that can `break`) are left to the compiler, which reports `FUNC004` on the generated function `__mcp_tool_<name>` without a source line (compiler-old #142).

`params.x` reads a field of a generated input object, so the lines of a tool body reach the compiler as written and its errors point at the user's line.

```clean
tool "create_post":
	description: "Create a new blog post in draft state"
	params:
		string title
		string content
	Post p = Post()
	p.title = params.title
	p.content = params.content
	p.published = false
	Database.save(p)
	return mcp.json(p)
```

Under the stdio transport, a body that contains `print(`, `printl(` or `println(` is an error (`must not print to stdout under transport: stdio (MCP-X003)`).

#### 3.2.6 Required vs Optional Parameters — Full Example

```clean
tool "publish_post":
	description: "Publish a draft post"
	params:
		integer id
	list<Post> found = Post.find:
		where:
			id == params.id
	if found.length() == 0
		return mcp.error("Post not found", code: "NOT_FOUND")
	Post post = found[0]
	if post.published
		return mcp.error("Post is already published", code: "ALREADY_PUBLISHED")
	post.published = true
	Database.save(post)
	return mcp.json(post)
```

### 3.3 Resources

A `resource` sub-block declares a read-only URI the AI can read. Use resources for data the AI needs as context (recent items, settings, counts).

#### 3.3.1 Syntax

```clean
mcp "blog-tools":
	transport: stdio

	resource "posts://recent":
		description: "The 10 most recently published posts"
		mimeType: "application/json"
		list<Post> posts = Post.find:
			where:
				published == true
			order:
				id desc
			limit: 10
		return mcp.json(posts)
```

#### 3.3.2 Resource URI Format

The resource name is the URI used in `resources/read`. It must have the form `scheme://path` with something on both sides and no spaces; `resource "recent":` is an error (`must be a scheme://path URI without spaces (MCP-R001)`).

| Pattern | Example | Meaning |
|---------|---------|---------|
| `scheme://noun` | `posts://recent` | Well-known dataset |
| `scheme://noun/sub` | `config://database` | Named sub-configuration |
| `scheme://collection` | `users://active` | Filtered collection |

URIs are matched exactly; there is no wildcard routing. An unknown URI is answered with JSON-RPC error `-32002` (`Resource not found: <uri>`).

#### 3.3.3 `mimeType:` Field

| Value | When to use |
|-------|-------------|
| `"application/json"` | Structured data |
| `"text/plain"` | Plain text |
| `"text/markdown"` | Markdown documents |
| `"text/csv"` | Tabular data |
| `"application/xml"` | XML payloads |

`mimeType:` is optional. When it is left out, a resource whose body uses `mcp.text(` and not `mcp.json(` is `"text/plain"`; every other resource is `"application/json"`. `mimeType:` on a tool or prompt is an error.

#### 3.3.4 Resource Body

The resource body is ordinary Clean code with the same `frame.data` access as tools. Resources take no parameters; a `params:` or `args:` section in a resource is an error (`resources are parameterless; use a tool (MCP-R002)`).

```clean
resource "stats://posts":
	description: "Number of stored posts"
	mimeType: "text/plain"
	integer total = Post.count
	return mcp.text(total.toString() + " posts")
```

When a resource body returns `mcp.error("message")`, the client gets the JSON-RPC error `-32603` with that message.

### 3.4 Prompts

A `prompt` sub-block declares a message template with arguments. On `prompts/get` the plugin runs the body and returns the string as one `user` message.

#### 3.4.1 Syntax

```clean
mcp "blog-tools":
	transport: stdio

	prompt "summarize_post":
		description: "Generate a social media summary for a blog post"
		args:
			integer postId
			string platform = "twitter"
		Post? post = Post.first:
			where:
				id == args.postId
		if post is none
			return mcp.error("Post not found")
		Post p = post!
		return "Summarize this post for {args.platform}:\n\nTitle: {p.title}\n\nContent: {p.content}"
```

The old compiler does not narrow `post` after `if post is none`; reading `post.title` there is `SEM001`, so the example unwraps it with `post!` first (see the expressions doc).

#### 3.4.2 `args:` Block

`args:` uses the same lines as `params:`: `<type> <name>` for a required arg and `<type> <name> = <default>` for an optional one. Args are read as `args.<name>`. A prompt with `params:` (or a tool with `args:`) is an error. A missing required arg is answered with `-32602` (`Missing required argument: postId`); arg values are not checked against their types.

#### 3.4.3 Prompt Body

The body may contain any Clean code that looks up data before building the text. The returned string uses the language's own `{name}` placeholders, evaluated when the `return` runs:

```clean
prompt "draft_outline":
	description: "Outline for a new blog post"
	args:
		string topic
		string audience = "general readers"
	return "Create an outline for a blog post about '{args.topic}' for {args.audience}."
```

The old second form `{{ expression }}` is a compile error in a prompt body that names the placeholder to write:

```
prompt "draft_outline": `{{ args.topic }}` is not a placeholder — write {args.topic} (the language's own placeholder, MCP-05)
```

`cln migrate` (rule `mcp-calls`) rewrites `{{ expr }}` in a prompt's text to `{expr}`.

#### 3.4.4 Prompt Return Value

A prompt body returns the prompt text as a string. `return mcp.json(...)` and `return mcp.text(...)` in a prompt are errors (`MCP-P002`). A prompt may `return mcp.error("message")`; the client then gets the JSON-RPC error `-32603` with that message.

### 3.5 Transport Configuration

#### 3.5.1 stdio Transport

`stdio` is the most common transport (it is written like any other: `transport:` is required). The plugin reads one JSON-RPC 2.0 message per line from standard input, writes each answer as one line to standard output, and writes logs to standard error.

```clean
mcp "my-server":
	transport: stdio
```

**Stdio lifecycle:**
1. `clean-server app.wasm` starts and runs the program's `start:` code.
2. The plugin's loop reads a line, answers it, and repeats. Messages without an `id` (notifications) get no answer.
3. At end of input the loop ends. `clean-server` then carries on with its normal startup and keeps running as an HTTP server on its port; it does not exit.

> **Not ported (class D):** in the new library the `cli` world returns `0` from `run` and the process exits at end of input; the old toolchain has no `cli` world (gap MCP-15).

**Stdio log safety:** `mcp.log()` writes to standard error. `clean-server`'s own log lines also go to standard error. Anything else written to standard output breaks the stream; a `print`, `printl` or `println` in a body is blocked at compile time (§3.2.5), and a failure in a body is answered as an error for that call (§4.2.2).

#### 3.5.2 HTTP Transport

The `http` transport answers JSON-RPC 2.0 requests sent by HTTP POST. Where it listens depends on the build:

- **No `frame.server` endpoints in the build:** it opens its **own listener**, separate from `clean-server`'s main port, configured with `port:` and `host:` below.
- **`frame.server` endpoints in the build:** the MCP endpoint is the route `POST /mcp` on the app's own address (`server: port:` / `clean-server --port`), served beside the app's routes. `port:` and `host:` do not apply there and are a compile error (`FRAME-MCP-E005 ... port: and host: under transport: http: do not apply in a build that serves frame.server endpoints`); `GET /sse` is not served.

```clean
mcp "my-server":
	transport: http:
		port: 3001
		host: "0.0.0.0"
```

| Field | Type | Default | Description |
|-------|------|---------|-------------|
| `port` | integer | `3001` | TCP port of the MCP listener; text that is not a whole number is an error |
| `host` | string | `"localhost"` | Interface to bind. `"0.0.0.0"` accepts all interfaces |

Any other line under `http:` (for example `path:`) is a compile error naming the setting (§3.1.1).

> **Not ported (class D):** the new transport has `path:` (default `"/mcp"`) and is always mounted on the server world's route table and address; old mounts it there (at the fixed path `/mcp`) only when the build has `frame.server` endpoints, and otherwise opens its own listener with `port:` / `host:` (gap MCP-02).

**HTTP transport protocol:**
- On its own listener, JSON-RPC requests arrive as HTTP POST; the path is not checked (`/` and `/mcp` both work). Mounted on the app's server, the endpoint is `POST /mcp`.
- Answers are HTTP 200 with `Content-Type: application/json` (an empty body for a notification).
- `GET /sse` on the MCP listener opens a Server-Sent Events stream (with an `mcp-session-id` header). The plugin sends no events on it today.
- On its own listener the accept loop runs inside `start:`, so `start:` never returns. Mounted on the app's server, `start:` returns and the app's routes are served too (§4.4.2).

**HTTP transport with API key:**

```clean
mcp "secure-server":
	transport: http:
		port: 3001
		host: "0.0.0.0"
	apiKey: env.get("MCP_API_KEY")
```

With `apiKey:` set, every request must send `Authorization: Bearer <key>` (exactly `Bearer`, one space, the whole key). Other requests get `401 Unauthorized` with the body `{"jsonrpc":"2.0","id":null,"error":{"code":-32001,"message":"Unauthorized"}}`, and nothing runs. The key is evaluated once at startup and handed to the host; the plugin checks the header again on each request it receives. If the key is empty (for example the variable is not set), the listener is **not started** (mounted on the app's server: the `POST /mcp` route is not registered) and `[frame.mcp] error: apiKey: is empty ...` goes to standard error.

The header is compared with the key in constant time, by the host (`_mcp_http_require_key`) and by the plugin's own check (`__mcp_authorized`, which also guards the mounted `POST /mcp` route): every character is compared, so the time taken does not tell how much of a wrong key matched.

> **Decided:** an empty key fails closed, never runs open, and the key is compared in constant time (decision MCP-30).

#### 3.5.3 Choosing a Transport

| Use case | Transport |
|----------|-----------|
| Desktop AI clients, local tools, editor extensions | `stdio` |
| Remote servers, multi-user setups, cloud deployments | `http` |
| CI pipelines, one-shot tool calls | `stdio` |
| Shared team MCP server behind a firewall | `http` with `apiKey:` |

### 3.6 Response Helpers

These functions exist only inside `tool`, `resource` and `prompt` bodies, without an import:

| Function | Returns | Description |
|----------|---------|-------------|
| `mcp.json(value)` | MCP text content block | Serializes the value with `json.encode` (models, classes, lists, pairs, numbers, text, booleans) and wraps it in `{"type":"text","text":...}` |
| `mcp.text(str)` | MCP text content block | Wraps a string as `{"type":"text","text":...}` |
| `mcp.error(message)` | MCP error result | `{"isError":true,"content":[{"type":"text","text":message}]}` |
| `mcp.error(message, code: "CODE")` | MCP error result | Same, plus `"_meta":{"errorCode":"CODE"}` |

**`mcp.json()` behavior:** compact JSON; models and classes give their fields, lists give arrays, a `number` keeps `.0` (`3.0`).

**`mcp.error()` behavior:** in a tool, the client gets a normal result with `isError: true`, and the server keeps running. In a resource or prompt it becomes a JSON-RPC error `-32603` (§3.3.4, §3.4.4).

```clean
tool "parse_number":
	description: "Read a whole number from text"
	params:
		string raw
	integer value = toWhole(params.raw) onError -1
	if value < 0
		return mcp.error("Not a whole number", code: "BAD_INPUT")
	return mcp.json(value)
```

Outside those bodies (for example in `start:`, `functions:` or an endpoint) the helpers do not exist, and a call is a compile error: `Function 'mcp.text' not found` (MCP-X004).

The old names `mcpJson(...)`, `mcpText(...)` and `mcpError(...)` are a compile error in a body that names the new form (`tool "a": mcpJson(...) was renamed — write mcp.json(...) (decision 4.1)`); `cln migrate` rewrites them.

> **Decided:** the helpers are `mcp.json()`, `mcp.text()`, `mcp.error()` (decision 4.1, gap MCP-01); see §1.

---

## 4. Semantics

**The plugin generates each tool's JSON Schema and runs the whole protocol; a failure inside a body is answered as an error for that call.**

### 4.1 Type Mapping

Each tool's `inputSchema` is generated from its `params:` block:

| Clean type | JSON Schema |
|-----------|-------------|
| `string` | `{"type": "string"}` |
| `integer` | `{"type": "integer"}` |
| `number` | `{"type": "number"}` |
| `boolean` | `{"type": "boolean"}` |
| `list<string>` | `{"type": "array", "items": {"type": "string"}}` |
| `list<integer>` | `{"type": "array", "items": {"type": "integer"}}` |
| `list<number>` | `{"type": "array", "items": {"type": "number"}}` |
| `list<boolean>` | `{"type": "array", "items": {"type": "boolean"}}` |
| any other `list<T>` | `{"type": "array"}` |
| `any` | `{}` |
| a `frame.data` model (e.g. `Post`) | `{"type": "object", "properties": {...}}` — one property per model field |
| any other class | `{"type": "object"}` |

A model's properties are typed by its fields: `string`, `integer`, `number`, `boolean`, `array` for a list, `object` for a nested class, and `{}` for an optional field. The schema is built when `tools/list` is answered, from the JSON of a new model value (every model field has a starting value), so it always matches the model, wherever the model's file sits in the build. The param itself is still read as `any` in the body (§3.2.4).

```json
"post": {
  "type": "object",
  "properties": {
    "id": { "type": "integer" },
    "title": { "type": "string" },
    "rating": { "type": "number" },
    "published": { "type": "boolean" }
  }
}
```

Parameters without a default go in the `required` array; parameters with a default do not. A tool with no params gets `{"type":"object","properties":{}}`.

**Example — generated inputSchema for `get_post`:**

```json
{
  "type": "object",
  "properties": {
    "id": { "type": "integer" },
    "includeComments": { "type": "boolean" }
  },
  "required": ["id"]
}
```

### 4.2 Error Handling

#### 4.2.1 `onError` Syntax

Use the language's `onError` on the expression that can fail:

```clean
tool "parse_number":
	description: "Read a whole number from text"
	params:
		string raw
	integer value = toWhole(params.raw) onError -1
	if value < 0
		return mcp.error("Not a whole number", code: "BAD_INPUT")
	return mcp.json(value)
```

The `onError:` block forms of the old language work here too (see the errors doc).

#### 4.2.2 Unhandled Exceptions

A failure that leaves a tool body without `onError` (`'abc' is not a valid integer`, `division by zero`) is caught by the plugin: the call answers an `isError: true` result whose text is `Internal error: <message>`, nothing is written to standard output, and the server keeps serving the next request. A failing resource or prompt body answers the JSON-RPC error `-32603` with the same message.

```json
{"jsonrpc":"2.0","id":1,"result":{"isError":true,"content":[{"type":"text","text":"Internal error: 'abc' is not a valid integer"}]}}
```

> **Decided:** an unhandled failure becomes an `isError` result and the server keeps running (decision MCP-07).

#### 4.2.3 JSON-RPC Protocol Errors

| Scenario | JSON-RPC error code | When it occurs |
|----------|--------------------|-|
| Unknown method | `-32601` | `Method not found: <method>` |
| Invalid params | `-32602` | Required param missing, wrong JSON kind, `arguments` not an object, unknown tool or prompt name |
| Parse error | `-32700` | The line is not a JSON object (answered with `id: null`) |
| Invalid request | `-32600` | A request with an `id` but no `method` |
| Resource not found | `-32002` | `resources/read` with an unknown URI |
| Resource or prompt error | `-32603` | The body returned `mcp.error(...)` |
| Unauthorized | `-32001` | HTTP request without the API key (HTTP status 401) |

> **Decided:** all seven codes are kept, so a client can tell "no such resource" from a crash (decision MCP-18); `mcp.error(...)` in a resource or prompt is the JSON-RPC error `-32603`, the only failure form `resources/read` and `prompts/get` have (decision MCP-17).

### 4.3 MCP Lifecycle

#### 4.3.1 Initialize Handshake

The `initialize` answer holds the protocol version, the capabilities, `serverInfo` (`name`, `version`) and, when `description:` is set, `instructions`:

```json
{
  "protocolVersion": "2025-06-18",
  "capabilities": {
    "tools": { "listChanged": false },
    "resources": { "subscribe": false, "listChanged": false },
    "prompts": { "listChanged": false }
  },
  "serverInfo": { "name": "blog-tools", "version": "1.0.0" },
  "instructions": "Tools for AI agents to read and manage blog content"
}
```

- `tools` is present only if at least one `tool` is declared; the same for `resources` and `prompts`.
- The client's `protocolVersion` is echoed when it is `2024-11-05`, `2025-03-26` or `2025-06-18`; any other value gets `2024-11-05`.

> **Decided:** `description:` travels as `instructions`, the three protocol versions above are accepted (others get `2024-11-05`), and `ping` is answered with `{}` (decision MCP-19).

#### 4.3.2 Method Dispatch

| Method | What the plugin does |
|--------|----------------------|
| `ping` | Answers `{}` |
| `tools/list` | All tools with name, description and generated `inputSchema` |
| `tools/call` | Checks params, runs the tool body, returns `{"content":[...]}` or the `isError` result |
| `resources/list` | All resources with `uri`, `name` (the URI), description and mimeType |
| `resources/read` | Runs the resource body, returns `{"contents":[{"uri","mimeType","text"}]}` |
| `prompts/list` | All prompts with name, description and `arguments` (`name`, `required`) |
| `prompts/get` | Checks required args, runs the prompt body, returns `description` and one `user` message |

#### 4.3.3 Session Isolation

Each call runs its body on its own: variables in a body are not shared between calls. Keep state that must last across calls in the database through `frame.data`.

### 4.4 Integration with Other Libraries

#### 4.4.1 frame.data — ORM Queries in Tool Bodies

`frame.data` queries, inserts and updates work in tool and resource bodies when both plugins are switched on:

```clean
libraries: mcp, data
```

Data models are available by name in variable declarations and in `params:`. Under `clean-server`, the database must be set with the `DATABASE_URL` environment variable for stdio tools: the `--database` option is applied only after `start:` has run, so stdio tools see `Database not configured`.

#### 4.4.2 frame.server — Coexistence

The two plugins can be switched on in the same project and do not depend on each other:

- With `stdio`, the MCP loop runs first, and the application's HTTP server starts after standard input ends.
- With `http`, when the build has `frame.server` endpoints, the MCP endpoint is the route `POST /mcp` on the app's own address, beside the application's routes; both are served. Without endpoints the MCP server opens its own listener (§3.5.2).

> **Not ported (class D):** the new library always mounts the MCP routes on the server world's own address, at a configurable `path:`; old mounts them only beside `frame.server` endpoints, at `/mcp` (gap MCP-02).

#### 4.4.3 frame.auth — Authentication Context

`frame.auth` sessions and JWT do not apply to MCP servers: MCP clients are AI agents, not browsers. Use `apiKey:` (HTTP only). For per-tool rules, check a database record tied to the key inside the tool body.

---

## 5. Configuration

**Everything is set in the `mcp:` block; there is no project-level MCP configuration.**

- The plugin is switched on in the `libraries:` line (§2).
- The transport, `port:`, `host:` and `apiKey:` are fields of the `mcp:` block (§3.1, §3.5).
- `clean-server`'s `--port` sets only the main server port, not the MCP listener.

Not available in the old toolchain: `clean.toml [mcp]` and backend selection.

> **Not ported (class D):** the new `clean.toml [mcp]` section picks the backend of the `clean:mcp` bridge; the old toolchain has neither (gap MCP-12).

---

## 6. Host Interfaces

**`frame.mcp` declares nine `_mcp_*` bridge functions, implemented by `clean-server`; only `mcp.log` is for application code.**

| Plugin operation | `stdio` | `http` |
|---|---|---|
| Receive a JSON-RPC message | `_mcp_stdio_read()` | `_mcp_http_accept()` |
| Send a JSON-RPC answer | `_mcp_stdio_write(message)` | `_mcp_http_respond(body)` (exactly once per accept, empty for notifications) |
| Start the listener | — | `_mcp_http_serve(port, host)` |
| API key | — | `_mcp_http_require_key(key)`, `_mcp_http_header("authorization")` |
| Server-initiated event | — | `_mcp_sse_send(clientId, event)` (declared, not used by the plugin) |
| `mcp.log(level, message)` | `_mcp_log` → standard error | `_mcp_log` → standard error |

All bridges are tagged `hosts = ["server"]`. A tool body that mentions `_mcp_`, `mcp.stdio_`, `mcp.http_` or `mcp.sse_` is an error (`MCP-X002`).

> **Not ported (class D):** the new library declares no host functions; it lowers onto the `cli` / `server` world interfaces and the `clean:mcp` bridge (`sessions`, `notify`) (gap MCP-13).

### 6.1 Log Routing

`mcp.log(level, message)` writes `[frame.mcp] <level>: <message>` to standard error under both transports, so it cannot break the stdio stream. The level is one of five: `trace`, `debug`, `info`, `warn`, `error`. A level written as text outside them in a tool, resource or prompt body is a compile error:

```
tool "a": mcp.log level "warning" is not one of trace, debug, info, warn, error (MCP-14)
```

A level held in a variable is written as given. `cln migrate` lists a written level outside the five as a to-do.

```clean
tool "diagnose":
	description: "Run server diagnostics"
	params:
		boolean verbose = false
	mcp.log("info", "Starting diagnostics")
	integer total = Post.count
	if params.verbose
		mcp.log("debug", "Post count: " + total.toString())
	return mcp.json({ postCount: total, status: "ok" })
```

> **Decided:** the five levels `trace`, `debug`, `info`, `warn`, `error`, checked at compile time (decision MCP-14).

> **Not ported (class D):** in the new library HTTP log lines are JSON tagged with the request id, the format of the `server` world's `clean:bridge/console` (gap MCP-13).

---

## 7. Library Contract

**Plugin `frame.mcp` 3.0.0, block `mcp`, owned folder `app/mcp/`, errors reported as `PLUGIN003`.**

- **Worlds required:** not available (no worlds); bridges run on the `server` host only.
- **Blocks:** `mcp` (plugin.toml `[handles] blocks = ["mcp"]`); `tool`, `resource`, `prompt`, `params`, `args` are parsed by the plugin inside it.
- **Diagnostic prefix:** none. Every rule violation is reported as `error[PLUGIN003]: Plugin error: Plugin 'frame.mcp' validation failed: <message>`, with the old rule id (for example `MCP-B004`) in the message. The CLI wrongly adds "This looks like a bug in the Clean Language toolchain" to these user errors.
- **plugin.toml:** `[paths] owns = ["app/mcp"]`, `implicit_import = true`; `[bridge]` with the nine `_mcp_*` functions and the five `frame.server` bridges the mounted `POST /mcp` route uses (`_http_route`, `_req_body`, `_req_header`, `_http_respond`, `_http_set_header`); `[aliases]` maps `mcp.log` to `_mcp_log`; `[enforcement]` warns when an `mcp:` block is outside `app/mcp/`.

> **Not ported (class D):** the new library ships a `library.toml` with `diagnosticPrefix = "MCP"` and the codes `MCP001`, `MCP002`; the old toolchain has no library packages (gap MCP-10).

---

## 8. Examples

**A blog MCP server with tools, resources and prompts (compiled and run with compiler 0.33.221, frame.mcp 3.0.0 and clean-server 1.9.142).**

### 8.1 Complete Example

```clean
// app/mcp/blog-tools.cln (models shown here so the file compiles alone)
libraries: mcp, data

class Post
	public:
		integer? id
		string title = ""
		string content = ""
		boolean published = false

data PostData:
	fields:
		integer id primary generated
		string title required
		string content required
		boolean published required

class Comment
	public:
		integer? id
		integer postId = 0
		string authorName = ""
		string body = ""

data CommentData:
	fields:
		integer id primary generated
		integer postId required
		string authorName required
		string body required

mcp "blog-tools":
	version: "1.0.0"
	description: "Tools for AI agents to read and manage blog content"
	transport: stdio

	// ─── TOOLS ────────────────────────────────────────────────

	tool "get_post":
		description: "Get a single post by ID"
		params:
			integer id
			boolean includeComments = false
		Post? post = Post.first:
			where:
				id == params.id
		if post is none
			return mcp.error("Post not found", code: "NOT_FOUND")
		return mcp.json(post)

	tool "list_posts":
		description: "List published posts, newest first"
		params:
			integer limit = 10
		list<Post> posts = Post.find:
			where:
				published == true
			order:
				id desc
			limit: params.limit
		return mcp.json(posts)

	tool "create_post":
		description: "Create a new blog post in draft state"
		params:
			string title
			string content
		Post p = Post()
		p.title = params.title
		p.content = params.content
		p.published = false
		Database.save(p)
		return mcp.json(p)

	tool "publish_post":
		description: "Publish a draft post"
		params:
			integer id
		list<Post> found = Post.find:
			where:
				id == params.id
		if found.length() == 0
			return mcp.error("Post not found", code: "NOT_FOUND")
		Post post = found[0]
		if post.published
			return mcp.error("Post is already published", code: "ALREADY_PUBLISHED")
		post.published = true
		Database.save(post)
		return mcp.json(post)

	tool "add_comment":
		description: "Add a comment to a blog post"
		params:
			integer postId
			string authorName
			string body
		Comment c = Comment()
		c.postId = params.postId
		c.authorName = params.authorName
		c.body = params.body
		Database.save(c)
		return mcp.json(c)

	tool "diagnose":
		description: "Run server diagnostics"
		params:
			boolean verbose = false
		mcp.log("info", "Starting diagnostics")
		integer total = Post.count
		if params.verbose
			mcp.log("debug", "Post count: " + total.toString())
		return mcp.json({ postCount: total, status: "ok" })

	tool "parse_number":
		description: "Read a whole number from text"
		params:
			string raw
		integer value = toWhole(params.raw) onError -1
		if value < 0
			return mcp.error("Not a whole number", code: "BAD_INPUT")
		return mcp.json(value)

	// ─── RESOURCES ────────────────────────────────────────────

	resource "posts://recent":
		description: "The 10 most recently published posts"
		mimeType: "application/json"
		list<Post> posts = Post.find:
			where:
				published == true
			order:
				id desc
			limit: 10
		return mcp.json(posts)

	resource "stats://posts":
		description: "Number of stored posts"
		mimeType: "text/plain"
		integer total = Post.count
		return mcp.text(total.toString() + " posts")

	// ─── PROMPTS ──────────────────────────────────────────────

	prompt "summarize_post":
		description: "Generate a social media summary for a blog post"
		args:
			integer postId
			string platform = "twitter"
		Post? post = Post.first:
			where:
				id == args.postId
		if post is none
			return mcp.error("Post not found")
		Post p = post!
		return "Summarize this post for {args.platform}:\n\nTitle: {p.title}\n\nContent: {p.content}"

	prompt "draft_outline":
		description: "Outline for a new blog post"
		args:
			string topic
			string audience = "general readers"
		return "Create an outline for a blog post about '{args.topic}' for {args.audience}."

functions:
	integer toWhole(string s)
		return s.toInteger()
```

Run it with `DATABASE_URL=sqlite://blog.sqlite clean-server app.wasm` and send JSON-RPC lines on standard input (the `posts` and `comments` tables must exist; the server does not create them).
