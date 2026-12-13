# Server

**Status:** Old toolchain (compiler clean-language-compiler 0.33.222)
**Mirrors:** new specs `components/framework/libraries/server.md` (working specs copied 2026-12-04)
**Audience:** Application developers; server host implementors.
**Scope:** The `frame.server` plugin: endpoints, routing, middleware, responses, streaming (STREAM), WebSockets (LIVE) and server configuration.
**Plugin:** `frame.server` 3.0.0, run by `clean-server` 1.9.143
**Old sources:** `clean-framework/plugins/frame.server/` (`plugin.toml`, `src/main.cln`), `foundation/docs/archive/spec/framework/frame-server-semantics.md`, `foundation/spec/framework/grammar/frame-server.ebnf`, `foundation/docs/archive/companions/framework-plugins/server.md`
**Gap report:** [`foundation/convergence/gaps/lib-server.md`](../../convergence/gaps/lib-server.md)
**Decisions:** [`foundation/convergence/decisions/04-libraries.md`](../../convergence/decisions/04-libraries.md) (4.1, 4.2 and the SRV-* recommendations of the gap report)

Every example on this page was compiled with the old compiler and, where it answers requests, run with `clean-server` and `curl`. Examples use tabs for indentation, as the old compiler requires. `cln migrate` rewrites the forms this page replaced (rules `server-response`, `request-fields`, `stream-endpoint`, `live-connection`, `middleware-response`, `route-sub-blocks`, `routes-to`, `server-static`, `email-send`; [CLI reference](../compiler/cli-reference.md)).

---

## 1. Purpose

**`frame.server` declares a server application's HTTP routes and gives handlers the request and the helpers that build the response.**

- Routes are declared with one declarative block, **`endpoints:`**.
- Handlers read the request through the fields of `req` and answer with the `server.*` helpers.
- The plugin also hands page guards to `frame.ui`, which renders SSR HTML.

```clean
// app/server/api/users.cln
endpoints:
	GET "/api/users/:id" :
		integer userId = req.params.id.toInteger() onError:
			return server.badRequest("id must be a whole number")
		if userId > 1000
			return server.notFound()
		return server.json({ id: userId })
```

> **Decided:** a path parameter is the field `req.params.id`, checked against the path's `:id` segment at compile time (gap SRV-04).

### 1.1 How the library runs

- **Build time.** The compiler calls the plugin's WASM (`expand_block_typed`) for each `endpoints:`, `server:`, `middleware` and `routes:` block. The plugin emits ordinary Clean code: one handler function per route, plus `_http_route(...)` registration calls placed in `start:`.
- **Run time.** `clean-server` loads the single compiled `.wasm`, runs `start:` (which registers the routes, CORS, rate limit, CSP and error handler through bridge calls), then matches each request and calls the handler function by name.
- **Lowering.** Handlers call the host through bridge functions declared in `plugin.toml` `[bridge]` (`_req_param`, `_http_respond`, `_sse_emit`, `_ws_send_to`, ...).

> **Not ported (class D):** there is no route table returned from `handler.init`, no `server` world and no WIT; routes are registered by calls in `start:`. Gap SRV-02.

### 1.2 Goals

- One obvious way to declare HTTP APIs.
- Readable, block-first, indentation-based route declarations.
- Typed request input: `req.json(Type)` reads the body as a class (§3.3).

> **Decided:** OpenAPI and SDK generation (`cln api spec`, `cln api sdk`) come with the new Manager CLI; the old toolchain has no `api` command (gap SRV-39).

### 1.3 Responsibilities

- Expand `endpoints:` declarations into handler functions and route registrations.
- Request access (path parameters, query, headers, cookies, body, form) through the fields of `req`.
- Responses through `server.json`, `server.html`, `server.redirect`, `server.error` and the named error helpers.
- Role guards on routes (with `frame.auth` sessions or bearer tokens).
- Hand `routes:` page guards, error pages and rewrites to `frame.ui` for SSR pages.
- Configure the listener, CORS, rate limit, CSP, mail, global middleware and the global error handler from the `server:` block (§5.1).

Loading and running the module is `clean-server`'s job, not the plugin's.

---

## 2. Library Scope

**The plugin processes the files under `app/server/`.**

```text
app/server/              // owned by frame.server
app/server/api/*.cln     // API modules using endpoints:
app/server/middleware/   // middleware declarations
app/server/routes.cln    // routes: block (page guards, redirects, error pages, rewrites)
```

The plugin is declared in the project's `main.cln` package manifest:

```clean
package: MyApp
	version: "0.1.0"

	target: server
		plugins: [frame.server]
		entry: app/server/main.cln
```

- With this manifest, every `.cln` file under `app/server/` is compiled into the one `.wasm`, with or without an `import:` line for it.
- A single file compiled on its own names the library in a `libraries:` line, the first section of the file: `libraries: server`.
- Placement rules are warnings, not errors: an `endpoints:` block outside `app/server/` gives `warning[frame.server]: endpoints: block should be in app/server/`; a `routes:` block outside `app/server/` gives "routes: block belongs in app/server/routes.cln".

> **Not ported (class D):** no `clean.toml`, no `[dependencies]` or `[folders]` table; the manifest's target lists the plugin by its full name `frame.server`. Gap SRV-01.

> **Decided:** the routing file is `app/server/routes.cln` (gap SRV-49).

---

## 3. Blocks and API

**The `endpoints:` block, its route modifiers, the request and response helpers, and the server-side features built on them.**

### 3.1 Declaring HTTP APIs with `endpoints:`

An API module holds an `endpoints:` block. Endpoints are declared by **METHOD + PATH**, and the indented body handles the request. Methods: `GET`, `POST`, `PUT`, `PATCH`, `DELETE`, plus `STREAM` (§3.10) and `LIVE` (§3.11).

```clean
// app/server/api/users.cln
class CreateUser
	public:
		string name

endpoints:
	GET "/api/users" :
		list<string> names = ["Ana", "Bo"]
		return server.json(names)

	POST "/api/users" :
		CreateUser input = req.json(CreateUser) onError:
			return server.badRequest("body must be a user")
		if input.name == ""
			return server.badRequest("name is required")
		return server.json({ name: input.name }, 201)

	GET "/api/users/:id" :
		integer userId = req.params.id.toInteger() onError:
			return server.badRequest("id must be a whole number")
		if userId > 1000
			return server.notFound("user not found")
		return server.json({ id: userId })
```

**Notes**
- Paths are quoted: `METHOD "/path" :`. The space before `:` is optional.
- Named segments are written `:name`.
- There are no wildcard segments. `*` in an endpoint path is a plugin error: "endpoints: route GET "/files/*": `*` wildcards are not supported in endpoint paths — declare each path, or match one segment with :name". (`*` patterns exist only in `routes:` `guard:` lines, §3.9.)
- Every path of a handler must `return` a response. A handler that can end without a return is a compile error: `FUNC004 Function '__route_handler_GET__sx' does not return a value on every path` (the name is the method and path of the route). `STREAM` and `LIVE` handlers are exempt.
- A route with no handler statements is `FRAME-SERVER-E008` "route GET "/x" has no handler".
- The same method and path declared twice is `FRAME-SERVER-E003` "route GET "/x" is declared more than once".
- Every line at the route indentation must be a route header. An unknown method word is a plugin error: "endpoints: `FETCH "/s" :`: unknown method FETCH — use GET, POST, PUT, PATCH, DELETE, STREAM or LIVE". `FEED` names its replacement: "FEED was renamed STREAM". An unquoted path is a plugin error: "endpoints: `GET /x :`: the route path must be a quoted string".

> **Decided:** a status is the optional second argument of the helper that builds the body, `return server.json(u, 201)`; there is no comma return and no `status(...)` (decision 4.1, gaps SRV-03, SRV-F2).

> **Decided:** a missing response is a compile error, reported as `FUNC004` naming the route handler (gaps SRV-48, SRV-F8).

### 3.2 Inline Route Modifiers

Route metadata sits on the route header line, and only there. All modifiers are optional and must appear in this fixed order: **`[guard] cache() csrf() middleware()`**. A different order is a plugin error, for example "endpoints: [guard] must appear before cache()".

```clean
endpoints:
	// no modifiers — open route
	GET "/api/public" :
		return server.json({ ok: true })

	// guard only — user must hold at least one listed role
	GET "/api/users" [admin, editor] :
		return server.json({ ok: true })

	// cache only — sets Cache-Control: max-age=300
	GET "/api/feed" cache(300) :
		return server.json({ ok: true })

	// guard + cache + middleware
	GET "/api/secure" [admin] cache(60) middleware(RateLimit, Audit) :
		return server.json({ ok: true })
```

A route body holding `guard:`, `cache:`, `middleware:`, `returns:` or `handle:` sub-blocks is a plugin error: "route sub-blocks (guard:, cache:, middleware:, returns:, handle:) were removed — put [roles] cache() middleware() on the route header and write the handler below it". An expression check (a role test, a permission) is written in the handler (§3.14).

> **Decided:** route metadata is written once, on the header line; the route sub-blocks are removed (gap SRV-24).

#### `[guard]` — Role-based access

A bracket-delimited list of role names (plain identifiers; `["admin"]` with quotes is a plugin error).

- Every role a guard names must be declared in the `auth:` block's `roles:` (or a top-level `roles:`): an undeclared role is `FRAME-SERVER-E009` "the guard role `editr` is not declared in auth: roles: — declare it there or fix its spelling". The check covers route guards, `LIVE` guards and `routes:` page guards.
- The plugin checks each role with `_auth_require_role` before the handler runs; the identity comes from the `frame.auth` session or a bearer token.
- An unauthenticated request gets `401` with the `AUTH_ERROR` envelope.
- A signed-in user (session or bearer token) holding none of the listed roles gets `403` with the `PERMISSION_DENIED` envelope. The same rule holds for a `routes:` page guard.

```clean
GET "/api/admin"         [admin] :          // single role
GET "/api/posts"         [admin, editor] :  // any of these roles
GET "/api/dashboard"     [admin, editor, viewer] :
```

> **Decided:** an undeclared guard role is a compile error, and a known user without the role gets 403 (gap SRV-27).

#### `cache()` — HTTP cache hints

The argument is a whole number of seconds or one text keyword.

| Form | Cache-Control sent |
|------|----------------------|
| `cache(300)` | `max-age=300` |
| `cache("5m")` | `max-age=300` |
| `cache("2h")` | `max-age=7200` |
| `cache("1d")` | `max-age=86400` |
| `cache("no-store")` | `no-store` |
| `cache("no-cache")` | `no-cache` |
| `cache("public")` | `public` |
| `cache("private")` | `private` |

Any other value (`cache(5min)`, `cache("5min")`, `cache("bogus")`) is a plugin error: "invalid cache() value — use integer seconds, or "no-store"/"no-cache"/"public"/"private"/"5m"/"2h"/"1d"".

What is written is what is sent: `no-cache` (store, but revalidate) and `no-store` (never store) are different policies, and no `public,` is added to `max-age`.

> **Decided:** a lifetime stays a number of seconds or `"5m"`-style text until durations are ported (batch 1 Group 3, gap SRV-25).

#### `csrf()` — CSRF policy of an unsafe route

In a program with the auth library every `POST`, `PUT`, `PATCH` and `DELETE` request must carry the client's CSRF token (auth library §3.4). A webhook or a bearer-only API route that a browser form never posts to declares `csrf("exempt")`; `csrf("enforce")` is the default. Any other value, or `csrf()` on a `GET` / `STREAM` / `LIVE` route, is a plugin error ("csrf() takes \"exempt\" or \"enforce\"", "csrf() applies to POST, PUT, PATCH and DELETE routes only").

```clean
endpoints:
	POST "/hooks/payments" csrf("exempt") :
		return server.json({ received: true })
```

#### `middleware()` — Per-route middleware

A comma-separated list of declared middleware names (§3.8), run in order before the handler. The first one that answers ends the request with its response.

```clean
GET "/api/data" middleware(RateLimit) :
GET "/api/admin" [admin] middleware(RateLimit, Audit) :
```

### 3.3 Request Access Helpers

Inside an endpoint handler, a middleware and the functions they call, the request is `req`. Its data are fields:

```clean
string id                     = req.params.id          // path segment :id
string? q                     = req.query.q            // none when absent
pairs<string, string> headers = req.headers
pairs<string, string> cookies = req.cookies
bytes raw                     = req.body               // the body's bytes
string text                   = req.body.toText()      // the body as text
pairs<string, string> form    = req.form               // form fields
string method                 = req.method
string path                   = req.path
string ip                     = req.ip
string agent                  = req.header("User-Agent")   // one header, "" when absent
CreateUser inputValue              = req.json(CreateUser)   // the JSON body as a class
```

| Field | Type | Value |
|---|---|---|
| `req.params.<name>` | `string` | The path segment `:<name>`. In a route handler, a name the path does not have is `FRAME-SERVER-E007` "req.params.idd — the path has no :idd segment". |
| `req.query.<name>` | `string?` | The query parameter, `none` when the URL does not carry it (`req.query.q default ""` for text). |
| `req.headers` | `pairs<string, string>` | Every request header, by lower-case name. |
| `req.cookies` | `pairs<string, string>` | Every cookie of the `Cookie` header. |
| `req.form` | `pairs<string, string>` | The form fields of the body (form-urlencoded, or the keys of a JSON object body). |
| `req.body` | `bytes` | The body, the exact bytes received. `req.body.toText()` reads it as text and raises an error when it is not valid UTF-8. |
| `req.bodySha256()` | `string` | The lowercase hex SHA-256 of the body, computed by the server from the bytes received. |
| `req.method`, `req.path`, `req.ip` | `string` | The method, the path and the client address. |
| `req.header(name)` | `string` | One header (any case), `""` when absent. |
| `req.json(Type)` | `Type` | `Type.fromData(json.textToData(req.body.toText()))`: a body that is not UTF-8, not JSON or does not fit the class raises an error `onError` handles. In route handlers. |

- Reading a field with brackets is FUNC001 naming the field form: "`req.body` is read like a field: write `req.body` without brackets", "`req.query` is read like a field: write `req.query.<name>`".
- `req.param(...)`, `req.cookie(...)`, `req.body_field(...)` and the other old shortcuts are FUNC001 naming their replacement ("`req.cookie` was removed: write req.cookies["name"]"). `req.body_bytes()` is FUNC001 naming `req.body`.
- A value of another type is converted explicitly: `req.params.id.toInteger()`. Text that does not convert is a failure `onError` handles.
- The body limit is the server's `--body-limit` flag (MB, default 10).
- `req.ip` is the first `X-Forwarded-For` address, else `X-Real-IP`, else the address of the connected client.

> **Decided:** request data are fields — `req.params.id` (checked against the path), `req.query.q` (`string?`), `req.headers`, `req.cookies` and `req.form` (`pairs<string, string>`), `req.body`, `req.method`, `req.path`, `req.ip` — one form for handlers and middleware, and `req.json(Type)` reads a typed body (gaps SRV-04 to SRV-08, SRV-10 to SRV-12, framework #59).

### 3.4 Response Helpers

A handler returns one of these. Each one carries the library name; the status is an optional last argument where a body has one.

```clean
return server.json({ ok: true })               // 200, application/json
return server.json(user, 201)                  // any data, any status
return server.html("<p>ok</p>")                // 200, text/html
return server.html(page, 404)
return server.redirect("/login")               // 302, Location: /login
return server.redirect("/moved", 301)          // 301, 302, 303, 307 or 308
return server.notFound()                       // 404
return server.badRequest("email already exists")   // 400
return server.unauthorized()                   // 401
return server.forbidden()                      // 403
return server.error(429, "slow down")          // any status, error envelope
return res.text(csv, "text/csv")               // text of any content type, 200
return res.text("Not found", "text/plain", 404)   // with a status
return res.binary(pdf, "application/pdf")      // bytes of any content type, 200
```

A response header is set with the statement `res.header(name, value)` before the `return`:

```clean
res.header("X-Trace", "abc")
return server.json({ ok: true })
```

- `server.json(data)` encodes its argument: a `string` is sent as a JSON string (`server.json("{\"ok\":true}")` sends `"{\"ok\":true}"`). JSON text you already have goes through `server.json(json.textToData(text))`.
- `server.json(...)` of a class value sends its public fields (`{"name":"Ana","age":30}`).
- `server.notFound` and `server.badRequest` take an optional message (defaults "Resource not found", "Invalid request").
- A handler that returns a plain value (`return "hello"`) sends it as a JSON body.
- Bare `json(...)` and `html(...)` in a server program are FUNC001 "`json(...)` is not a response: answer with `server.json(...)`". The old helpers (`jsonResponse`, `jsonResponseStatus`, `htmlResponse`, `status`, `httpStatus`, `httpError`, `redirect`, `redirectTo`, `redirectToStatus`, `notFound`, `notFoundMsg`, `badRequest`, `unauthorized`, `forbidden`, `httpHeader`, `resDownload`, `param`, `body`, `header`, `method`, `emailSend`, `emailSendFrom`, `emailLastError`) and the raw host forms `http.respond(status, type, body)`, `http.redirect(status, url)` and `http.setHeader(name, value)` are FUNC001 naming the form to write.

> **Decided:** response helpers carry the library name with an optional status — `server.json(x, 201)`, `server.html(text, 404)`, `server.error(404, "Not found")`, `server.redirect(url, 302)` — one name per operation, no plain `json(...)`, no `status(...)` (decision 4.1, gaps SRV-03, SRV-13, SRV-15, SRV-17, framework #58).

> **Decided:** response changes before the return are statements on `res`: `res.header(name, value)`, `res.download(name)` (gap SRV-14).

> **Decided:** every standard envelope code has its named helper, `server.forbidden()` included (gap SRV-16).

### 3.5 Errors (Standard Error Response)

The error helpers answer with this envelope:

```json
{ "ok": false, "err": { "code": "NOT_FOUND", "message": "Resource not found" } }
```

| Helper | Status | `err.code` | Default message |
|---|---|---|---|
| `server.notFound(message?)` | 404 | `NOT_FOUND` | "Resource not found" |
| `server.badRequest(message?)` | 400 | `VALIDATION_ERROR` | "Invalid request" |
| `server.unauthorized()` | 401 | `AUTH_ERROR` | "Authentication required" |
| `server.forbidden()` | 403 | `PERMISSION_DENIED` | "Access denied" |
| `server.error(status, message)` | `status` | `HTTP_ERROR` | — |

`server.json(data)` sends `data` as is; it does not wrap it in `{ "ok": true, "data": ... }`.

Errors the server answers itself use the same envelope: an unhandled failure is `500` `INTERNAL_ERROR` "Internal server error", the rate limiter `429` `RATE_LIMITED` "Too many requests", a protected route `401` `AUTH_ERROR` / `403` `PERMISSION_DENIED`, the CSRF check `403` `CSRF_FAIL`.

> **Decided:** one envelope for every error a client receives, the server's own 429/500 included; no helper sets `details` (gaps SRV-18, SRV-F3).

### 3.6 File Download Response (`res.download`)

- `res.download(filename)` makes the pending response a download: `Content-Disposition: attachment; filename="<filename>"`, with an RFC 6266 `filename*=UTF-8''...` form when the name is not plain ASCII.
- An empty name, or one holding `/`, `\` or a control character, raises an error ("res.download: the file name may not hold a slash, a backslash or a control character").
- Call it before the `return`; it returns nothing.

```clean
endpoints:
	GET "/api/data/export" :
		string csv = "id,total\n1,20\n"
		res.download("orders.csv")
		return res.text(csv, "text/csv")
```

`res.text(text, contentType, status)` answers with that content type and status (`200` unless given). `res.binary(data, contentType, status)` answers with `bytes`: the server sends them as they are, with the content type as given.

```clean
endpoints:
	GET "/api/reports/daily" :
		bytes pdf = file.readBytes("data/reports/daily.pdf")
		res.download("daily-report.pdf")
		return res.binary(pdf, "application/pdf")
```

> **Decided:** file names are checked and encoded per RFC 6266, and a text body of any type is `res.text(text, type, status)` (gap SRV-19, decision 4.1).

### 3.7 File Upload (Multipart)

The files of a `multipart/form-data` body are read with `req.files()` and `req.file(fieldName)`.

- `req.files()` returns every uploaded file as `list<UploadedFile>`, in body order; an empty list when the body is not multipart or holds no file.
- `req.file("fieldName")` returns the first file uploaded under that input name, or `none`.
- File contents are bytes held in memory; nothing is written to disk. The whole body is limited by the server's `--body-limit` flag.
- A part is a file when its `Content-Disposition` names a `filename`; the other parts are form fields.
- A body that says it is multipart but cannot be read raises an error ("req.files: the body is not a valid multipart form").
- The declared content type comes from the client and is untrusted: check the bytes before relying on it.

#### `UploadedFile` Fields

| Field | Type | Description |
|---|---|---|
| `fieldName` | `string` | The `<input name>` attribute |
| `fileName` | `string` | The file name the client sent, directory part removed |
| `declaredContentType` | `string` | The media type the client declared (`""` when none). Untrusted |
| `size` | `integer` | Length of `content` in bytes |
| `content` | `bytes` | The file's bytes |

#### Example

```clean
libraries: server

endpoints:
	POST "/api/avatar" :
		UploadedFile? upload = req.file("avatar")
		if upload is none
			return server.badRequest("Missing file")
		UploadedFile avatar = upload!
		if avatar.size > 5242880
			return server.badRequest("File too large")
		string hash = req.bodySha256()
		string path = "data/avatars/{hash}"
		file.writeBytes(path, avatar.content)
		return server.json({ path: path })
```

### 3.8 Middleware

Middleware declarations live in `app/server/middleware/` (a placement warning, not an error, elsewhere). A middleware has exactly one function, `Response? handle(Request req)`: it returns `none` to let the request go on, or a response to answer it.

```clean
// app/server/middleware/RateLimit.cln
middleware RateLimit
	functions:
		Response? handle(Request req)
			if req.path == "/api/limited"
				return server.error(429, "Too many requests")
			return none
```

**Contract.**
- `req` is the request being handled, with the fields of §3.3; it cannot be replaced.
- Returning a response ends the request with it; later middleware and the handler do not run.
- Returning `none` passes the request on to the next middleware or, after the last one, to the handler.
- The parameter may have another name (`Response? handle(Request r)`); `r.path` reads the same request.
- Any other function shape is a plugin error: `Request handle(Request req)` gives "handle returns Response?: return none to let the request go on, or a response to answer it".
- A middleware name in a list must be a `middleware` declaration: a plain function is not middleware.

Apply middleware per endpoint with `middleware()`, or to every route with `server: middleware: [A, B]` (§5.1):

```clean
endpoints:
	GET "/api/data" middleware(RateLimit) :
		return server.json({ ok: true })
```

> **Decided:** `handle` returns `Response?` — `none` goes on, a response stops (gap SRV-21).

> **Decided:** middleware is always a `middleware` declaration; a string-returning function is not (gap SRV-22).

> **Decided:** the `server: middleware: [...]` list runs on every route, and the `server:` block may sit anywhere in the program (decision 4.2, gap SRV-23).

### 3.9 Routing File (`app/server/routes.cln`)

The `routes:` block handles page routing that page files cannot express.

```clean
routes:
	redirect: "/old-about" to "/about"
	guard: "/admin/*" [admin]
```

**Directive reference**

| Directive | What the old toolchain does |
|-----------|---------|
| `redirect: <from> to <to>` | Registers a `301` redirect (`[302]` after the target picks another status) |
| `guard: <pattern> [roles]` | Passed to `frame.ui`, which wraps matching **page** routes with the role check; `endpoints:` routes are not guarded by it |
| `error: <status> to "<page>"` | The page answers the server's own errors with that status (400–599) to page requests |
| `rewrite: "<pattern>" to "<page>"` | Serves the page at the pattern; `resolve:` lines under it look up values first |

- The separator is `to`; `→` and `->` are a plugin error naming `to`.
- Any other line in `routes:` is a plugin error ("is not a routes: rule — use redirect:, guard:, error: or rewrite:").
- A page is named by its file under `app/ui/web/` (`"pages/not-found.html"`; the `.cln` companion names the same page). `error:` and `rewrite:` need the ui library: without it they are `FRAME-SERVER-E011`, and a page that does not exist is `FRAME-UI-E034`.

**Error pages.**

```clean
routes:
	error: 404 to "pages/not-found.html"
	error: 500 to "pages/oops.html"
```

- The page answers an error the server makes itself — a URL no route serves (404), an unhandled failure in a handler (500) — with that status.
- Only a page request gets it: `GET` or `HEAD` whose `Accept` header names `text/html`, as a browser sends. An API client keeps the JSON error envelope.
- A response a handler returns (`server.notFound()`, `server.error(500, ...)`) is not replaced.

**Rewrites.**

```clean
routes:
	rewrite: "/u/:username" to "pages/profile.html"
		resolve: username to findUser(username)

functions:
	string? findUser(string handle)
		if handle == "ann"
			return "Ann Lee"
		return none
```

- A `GET` of the pattern renders the page, with its guards, `guard()` and `load()`, as if it were requested at its own URL; `req.params` holds the pattern's segments.
- Each `resolve: <segment> to <expression>` line runs first. Inside the expression the segment's name is its text from the URL; the expression is compiled in the routes file, so it calls that file's functions and imports. Its value takes the segment's place in `req.params` of `guard()` / `load()` (`req.params.username` is `"Ann Lee"` above).
- A resolved value of none answers 404 — the `error: 404` page when there is one.
- A `resolve:` names a `:segment` of its rewrite's pattern, once.

> **Decided:** the routing file is `app/server/routes.cln` and the separator is `to` (gap SRV-49).

> **Decided:** `error:` pages and `rewrite:` rules with `resolve:` lines work as above (gap SRV-50).

### 3.10 Server-Sent Events (STREAM Endpoints)

Server-Sent Events use the **`STREAM`** method. The server answers `Content-Type: text/event-stream` and keeps the connection open until the handler calls `stream.close()` or returns.

**Bound values.**
- Inside a `STREAM` handler `req` works as in other handlers.
- `stream` is the open event stream of the request, an `EventStream`; every send is a method of `stream`.

```clean
endpoints:
	STREAM "/api/generate/:jobId" :
		string jobId = req.params.jobId
		stream.emit("started {jobId}")
		iterate step in 1 to 3
			if not stream.isConnected()
				return ""
			stream.emitEvent("task-complete", step.toString())
		stream.emitEvent("generation-complete", "\{\}")
		stream.close()
```

**Rules:**
- `STREAM` routes are registered as `GET` (`_http_sse_route`).
- Inline modifiers (`[guard]`, `cache()`, `middleware()`) are accepted in the same fixed order.
- `FEED` is a plugin error naming `STREAM`; `feed.*` calls in a route are a plugin error naming the `stream` methods.

`stream` is a value of type `EventStream`: the handler can pass it to the functions it calls. It is valid until the handler returns or calls `stream.close()`. A program that declares a `STREAM` route has the type.

```clean
endpoints:
	STREAM "/api/progress" :
		sendSteps(stream, 3)
		stream.close()

functions:
	void sendSteps(EventStream events, integer count)
		iterate step in 1 to count
			if not events.isConnected()
				return
			events.emitEvent("step", step.toString())
```

> **Decided:** the method is `STREAM` and the stream is the bound value `stream`, an `EventStream` that can be passed to functions (gap SRV-28).

#### 3.10.1 `EventStream` methods

| Method | Description |
|----------|-------------|
| `stream.emit(data)` | Send `data: {payload}\n\n` |
| `stream.emitEvent(name, data)` | Send `event: {name}\ndata: {payload}\n\n` |
| `stream.close()` | Close the stream |
| `stream.retry(milliseconds)` | Send `retry: {milliseconds}` |
| `stream.isConnected()` | `boolean`; `false` when the client has gone |

`emit`, `emitEvent` and `retry` raise an error when the client is gone ("stream.emit: the client is gone").

> **Decided:** a failed send raises an error (gap SRV-29).

> **Decided:** `retry` takes milliseconds until durations are ported (batch 1 Group 3, gaps SRV-25, SRV-29).

#### 3.10.2 Client-Side: `cl-stream` Directive

`frame.ui` provides the `cl-stream` attribute that opens an `EventSource` to a `STREAM` URL; `data:` events replace the element's content and named events are dispatched as `CustomEvent`s on the element. See the ui mirror.

### 3.11 WebSocket Endpoints

WebSocket endpoints are declared with the `LIVE` method inside `endpoints:`.

**Bound values.**
- The route body runs on connect; `req` works there (`req.params.room`).
- `conn` is the handler's connection, a `LiveConnection`, in every part of the route.
- Inside `onMessage:`, `message` is the message just received, a `LiveMessage`.
- The three parts (connect, message, close) are separate functions and share no local variables.

#### 3.11.1 Syntax

```clean
endpoints:
	LIVE "/ws/chat" :
		conn.join("lobby")

		onMessage:
			live.broadcast("lobby", message.text())

		onClose:
			conn.leave("lobby")
```

The sub-blocks are `onMessage:` and `onClose:`; `live.onMessage:` is a plugin error naming them. Route sub-blocks (`guard:`, `handle:`, ...) are not allowed on `LIVE` routes either.

> **Decided:** the connection is `conn` and the message `message`; the sub-blocks are `onMessage:` and `onClose:` (gap SRV-30).

#### 3.11.2 Lifecycle

| Phase | Handler | Bridge |
|-------|---------|---------------------|
| Connection established | Route body | `_http_ws_route` registers it |
| Message received | `onMessage:` | called per text or binary message |
| Connection closed | `onClose:` | called once |

#### 3.11.3 WebSocket Methods and Functions

All are server-only. `conn` and `message` are bound in `LIVE` handlers and may be passed on as `LiveConnection` and `LiveMessage` values.

**`conn`** (the handler's connection):

| Method | Parameters | Returns | Description |
|----------|-----------|---------|-------------|
| `conn.id()` | — | `string` | Id of the connection: UUIDv4 text |
| `conn.reply(text)` | `string` | — | Send a text message on this connection |
| `conn.replyBytes(data)` | `bytes` | — | Send a binary message on this connection |
| `conn.close(code, reason)` | `integer`, `string` | — | Close this connection; `code` is 1000 or 3000–4999, `reason` at most 123 bytes |
| `conn.join(room)` | `string` | — | Add this connection to a room |
| `conn.leave(room)` | `string` | `boolean` | Remove this connection from a room; `true` when it was in it |

**`message`** (in `onMessage:`):

| Method | Returns | Description |
|----------|---------|-------------|
| `message.isText()` | `boolean` | `true` for a text message |
| `message.text()` | `string` | Text of a text message; raises an error on a binary message |
| `message.bytes()` | `bytes` | Bytes of the message; a text message gives its UTF-8 bytes |

**Functions on any connection** (callable from any handler or job):

| Function | Parameters | Returns | Description |
|----------|-----------|---------|-------------|
| `live.server.send(id, message)` | `string`, `string` | — | Send a text message to the connection with this id |
| `live.server.closeClient(id, code, reason)` | `string`, `integer`, `string` | — | Close the connection with this id |
| `live.server.roomAdd(id, room)` | `string`, `string` | — | Add the connection with this id to a room |
| `live.server.roomRemove(id, room)` | `string`, `string` | `boolean` | Remove it from a room; `true` when it was in it |
| `live.broadcast(room, message)` | `string`, `string` | — | Send a text message to every connection in a room |

- A send or close on a connection that is gone, an unknown id, an empty room name and a close code outside 1000/3000–4999 raise an error ("live: no open connection ...").
- The old names (`live.clientId`, `live.message`, `live.send`, `live.close`, `live.roomJoin`, `live.roomLeave`, `live.roomBroadcast`) are FUNC001 naming their replacement.

> **Decided:** connection ids are UUIDv4 text, closes carry a code and reason, `leave` reports whether the connection was in the room, and other connections are reached through `live.server.*`; `live.broadcast` is the one room send (gaps SRV-31, SRV-32, SRV-33).

`conn` is a value of type `LiveConnection` and `message` of type `LiveMessage`: the handler can pass them to the functions it calls. A connection is valid until it closes, a message during its `onMessage:`. A program that declares a `LIVE` route has both types.

```clean
endpoints:
	LIVE "/ws/chat" :
		welcome(conn)

		onMessage:
			echo(conn, message)

functions:
	void welcome(LiveConnection c)
		c.join("lobby")
		c.reply("hello " + c.id())

	void echo(LiveConnection c, LiveMessage m)
		if m.isText()
			c.reply(m.text())
```

> **Decided:** `conn` is a `LiveConnection` and `message` a `LiveMessage` that can be passed to functions (gap SRV-30).

#### 3.11.4 Auth Guards

Role guards are accepted on `LIVE` routes:

```clean
endpoints:
	LIVE "/ws/admin" [admin] :
		conn.join("admin-channel")
```

The guard runs when the connection opens; a request without a matching role is closed (code 1000).

#### 3.11.5 Room System

- Rooms are in-memory sets of connections kept by `clean-server`.
- A connection may be in several rooms.
- Rooms live in one server process.

> **Not ported (class D):** no shared room backend across nodes and no separate realtime library. Gap SRV-32.

A complete chat-room example is in §8.3.

### 3.12 Server-Side HTTP Client

The server makes outbound HTTP requests with `http.*`, separate from browser-side `frame.client`.

```clean
endpoints:
	GET "/api/weather" :
		string city = req.query.city default "Lima"
		string body = http.get("https://weather.example.com/api?city={city}") onError:
			return server.error(502, "weather service unavailable")
		return server.json(json.textToData(body))
```

- Available: `http.get`, `http.post`, `http.put`, `http.patch`, `http.delete`, each with an optional last `headers` argument (`pairs<string, string>`), and `http.responseCode()`.
- A refused or failed request raises an error that `onError` handles; a loopback destination is refused.

> **Decided:** the five verbs with an optional headers argument; a failed request raises (batch 3 #3.7, stdlib-core STD-F5, gap SRV-34).

### 3.13 Email Sending — SMTP Core

**Scope:** transactional email only.

#### Configuration

SMTP settings are a `mail:` sub-block of `server:`. Text values may be `env.get("NAME")`, read at startup.

```clean
server:
	port: 3000
	mail:
		host: env.get("SMTP_HOST")
		port: 587
		secure: true
		username: env.get("SMTP_USER")
		password: env.get("SMTP_PASS")
		from: "no-reply@myapp.com"
```

`secure` is `true` (TLS, the default) or `false`; any other value is `FRAME-SERVER-E006`.

> **Not ported (class D):** mail is configured in the `server:` block, not in `clean.toml [mail]`. Gap SRV-35.

#### Functions

| Function | Returns | Description |
|---|---|---|
| `email.send(to, subject, html, text)` | `string` | Send from the configured `from`; returns the Message-ID |
| `email.sendFrom(sender, to, subject, html, text)` | `string` | Send from `sender`; returns the Message-ID |

A failed send raises an error carrying the reason ("email: SMTP send error: Connection error: ..."), handled with `onError`. `email.lastError()` is FUNC001.

> **Decided:** a send returns the Message-ID and a failure raises an error; `sendFrom` takes the sender first (gaps SRV-36, SRV-37).

#### Example — Magic Link

```clean
endpoints:
	POST "/auth/magic-link" :
		pairs<string, string> form = req.form
		string address = form["email"] default ""
		string link = "https://myapp.com/auth/verify?token=abc"
		email.send(address, "Your sign-in link", "<p><a href=\"{link}\">Sign in</a></p>", "Sign in: {link}") onError:
			return server.error(500, "Could not send login email")
		return server.json({ sent: true })
```

#### Non-Blocking Send

`background` dispatches the send without holding up the response:

```clean
background email.send("a@example.com", "Order confirmed", "<p>Confirmed</p>", "Confirmed")
```

### 3.14 Auth Integration

Auth lives in `app/auth/auth.cln` (`frame.auth`). Use the `[roles]` guard modifier for declarative role checks, or call auth helpers inside the handler.

```clean
endpoints:
	GET "/api/admin" [admin] :
		return server.json({ ok: true })

	GET "/api/content" [admin, editor] :
		return server.json({ ok: true })
```

For permission checks inside a handler, the auth library provides `auth.can(req, permission)`, which raises when nobody is signed in (the file names both libraries: `libraries: server, auth`):

```clean
endpoints:
	GET "/api/publish" :
		boolean allowed = auth.can(req, "post.publish") onError:
			return server.unauthorized()
		if not allowed
			return server.forbidden()
		return server.json({ ok: true })
```

The old `auth.getSession`, `auth.requireAuth`, `auth.requireRole` and `auth.hasAnyRole` shortcuts of the server library were removed (FUNC001 naming `auth.user(req)`, `auth.require(req)` or a `[roles]` guard); identity checks belong to the auth library.

> **Decided:** a refusal is `server.forbidden()` or `server.error(403, ...)` (gaps SRV-38, SRV-15).

### 3.15 OpenAPI & SDK Generation

Not available in the old toolchain. Neither `cln` nor `cleen` has an `api` command.

> **Decided:** OpenAPI and SDK generation come with the new Manager CLI (gap SRV-39).

### 3.16 SSR Pipeline (UI)

- Pages are rendered by `frame.ui` from `app/ui/web/pages/`; `frame.server` registers the routes and passes `routes:` guards to it.
- Output HTML is buffered by `clean-server` (no streaming body).
- `server: security: csp:` adds its policy to every HTML response (§5.1).

> **Not ported (class D):** no `set-body` / `set-body-stream` interface. Gap SRV-40.

#### 3.16.1 Soft Navigation Requests

A handler reads the `X-Clean-Navigate` header with `req.header(...)`:

```clean
endpoints:
	GET "/dashboard" :
		boolean isNav = req.header("X-Clean-Navigate") == "1"
		if isNav
			return server.json({ partial: true, title: "Dashboard" })
		return server.html("<h1>Dashboard</h1>")
```

### 3.17 CLI

```bash
cln compile main.cln -o app.wasm      # build the single server module
clean-server -p 3000 app.wasm         # run it (old binary: ~/.cleen/bin/clean-server)
cln serve main.cln                    # development server
cln migrate --write app/              # rewrite the forms this page replaced
```

`cleen frame build` / `cleen frame serve` need the separate `frame-cli` binary, which is not installed in the tested toolchain.

> **Not ported (class D):** no `cln dev`, `cln build` producing a component, or `cln api`. Gap SRV-41.

---

## 4. Semantics

**Security, performance and testing rules that apply to every server application.**

### 4.1 Security

- TLS is terminated in front of `clean-server`; add HSTS with `res.header(...)` as needed.
- Session cookies are set by `frame.auth`.
- CORS is **closed by default**: without a `cors:` block the server sends no CORS headers. List origins in `server: cors:` (§5.1) to allow them.
- `server: security: csp:` sends a Content-Security-Policy with every HTML response.
- Validate input at the endpoint and return `server.badRequest(...)` early.

> **Decided:** CORS is closed unless `cors:` lists what is allowed (gap SRV-42).

### 4.2 Performance & Logging

- Time hot paths with `time.now()`.
- Logging is `print(...)`, which goes to the server log.

### 4.3 Testing

- Integration: compile, start `clean-server` on a free port and call the endpoints with an HTTP client.
- There is no unit-test form for handlers (no endpoint-test syntax, batch 3 testing group).

---

## 5. Configuration

**The `server:` block configures the listener, CORS, rate limiting, CSP, mail, global middleware and the global error handler.**

### 5.1 Server Configuration — `server:` block

- The plugin expands `server:` into calls placed in `start:` (`_http_listen`, `_cors_configure`, `_rate_limit_configure`, `_security_configure`, `_http_set_global_error_handler`, `_email_configure`).
- All fields are optional; the block may sit in any file of the program.
- `clean-server -p` / `--host` override `port:` / `host:`.
- Every field and sub-block option is checked. An unknown one is a plugin error, for example "server: unknown field `bodyMaxBytes:` — server: takes port:, host:, mail:, cors:, rateLimit:, security:, middleware: and handle:" or "server: cors: unknown option `allowOrigins:` — ...".
- `port:` (also `mail: port:`) must be a whole number.

```clean
server:
	host: "127.0.0.1"
	port: 3000
	middleware: [RateLimit]

	cors:
		allowedOrigins:  ["https://example.com"]
		allowedMethods:  ["GET", "POST"]
		allowedHeaders:  ["Content-Type"]
		maxAge:          86400
		allowCredentials: true

	rateLimit:
		perMinute: 60

	security:
		csp: "default-src 'self'"

	handle:
		any err:
			return server.error(500, "internal: " + err.message)
```

> **Not ported (class D):** the block configures the running server directly; there is no `host.toml`. Gap SRV-43.

#### Top-level fields

| Field | Type | Default | Effect |
|---|---|---|---|
| `host:` | `string` | `0.0.0.0` | Bind address |
| `port:` | `integer` | `3000` | Listener port |
| `middleware:` | list of names | none | Middleware for every route, run before the route's guard and its own middleware |
| `mail:` | sub-block | none | SMTP settings (§3.13) |

`static:` is a plugin error: "server: static: was removed — the files in public/ are served at /public/". `clean-server` serves the project's `public/` folder at `/public/`.

> **Decided:** static files come from the one `public/` folder; `static:` goes (gap SRV-43).

#### `cors:` sub-block

| Field | Type | Effect |
|---|---|---|
| `allowedOrigins:` | list of text | Allowed origins; empty or missing means any |
| `allowedMethods:` | list of text | Allowed methods; empty or missing means any |
| `allowedHeaders:` | list of text | Allowed headers; empty or missing means any |
| `maxAge:` | `integer` seconds | Preflight cache time; `0` omits the header |
| `allowCredentials:` | `boolean` | Sends `Access-Control-Allow-Credentials: true` |

`maxAge:` must be whole seconds: `maxAge: 24h` is a plugin error "server: cors: maxAge: `24h` must be whole seconds, e.g. maxAge: 86400 (durations such as 24h are not supported)". `allowCredentials:` must be `true` or `false`.

> **Decided:** `maxAge` stays whole seconds until durations are ported (batch 1 Group 3, gap SRV-25).

#### `rateLimit:` sub-block

Fixed-window limiting per client address.

| Field | Window |
|---|---|
| `perSecond:` | 1s |
| `perMinute:` | 60s |
| `perHour:` | 3600s |

Requests over the limit get `429` with `Retry-After` (seconds of the window) and the standard envelope `{"ok":false,"err":{"code":"RATE_LIMITED","message":"Too many requests"}}`. A client is told apart by `X-Forwarded-For` / `X-Real-IP`, or by its connection address when it connects directly. Give exactly one of the three, as a whole number: two together are a plugin error "server: rateLimit: takes one of perSecond:, perMinute: or perHour: — `perHour:` is a second limit".

#### `security:` sub-block

| Field | Type | Effect |
|---|---|---|
| `csp:` | quoted text | Sent as `Content-Security-Policy` with every `text/html` response that has not set one |

Any other option is a plugin error ("server: security: unknown option `frameAncestors:` — security: takes csp:").

> **Decided:** `security: csp:` adds the policy to rendered HTML (gap SRV-45).

#### `handle:` sub-block — global error handler

Catches errors raised in any endpoint that did not handle them with `onError`. Only the `any <name>:` clause is used; `<name>.message` holds the error's message. The clause runs like a handler, so it returns a response.

```clean
handle:
	any err:
		return server.error(500, "internal: " + err.message)
```

- A raised error (`error("...")`, a failed conversion without `onError`, a failed outbound request) reaches this block with its own message.
- A trap (division by zero, an index out of range, running out of memory, a broken contract) never reaches it: the server logs the trap and answers `500` with `{"ok":false,"err":{"code":"INTERNAL_ERROR","message":"Internal server error"}}`. The trap kind and the WASM backtrace go only to the server log.
- `return error("...")` inside the clause raises again, and the server answers its own `500` body.
- Typed clauses (`NotFound:`, `ValidationError as e:`) are accepted and ignored.
- Without a `handle:` block the server answers `500` with the `INTERNAL_ERROR` envelope.

> **Decided:** traps are program bugs and never reach `handle:`; raised errors do (decision 2.1 of batch 2, gap SRV-46).

---

## 6. Host Interfaces

**The plugin lowers every run-time operation onto bridge functions declared in its `plugin.toml` `[bridge]` and implemented by `clean-server`.**

| Plugin surface | Bridge functions |
|---|---|
| Route registration, guards, STREAM and LIVE routes | `_http_route`, `_http_sse_route`, `_http_ws_route`, `_http_redirect_route`, `_auth_require_role`, `_auth_require_auth` |
| `req.*` | `_req_param`, `_req_query`, `_req_has_query`, `_req_header`, `_req_header_names`, `_req_cookie`, `_req_cookie_names`, `_req_body`, `_req_body_field`, `_req_form_names`, `_req_body_bytes` (`req.body`), `_req_file_count`, `_req_file_field`, `_req_file_name`, `_req_file_type`, `_req_file_content` (`req.files()`, `req.file()`), `_req_method`, `_req_path`, `_req_ip` |
| `server.*`, `res.*`, `cache()` | `_http_respond`, `_http_respond_bytes` (`res.binary`), `_http_redirect`, `_http_set_header`, `_res_download`, `_res_set_header`, `_res_body` |
| `stream.*` | `_sse_emit`, `_sse_emit_event`, `_sse_close`, `_sse_retry`, `_sse_is_connected` |
| `conn.*`, `message.*`, `live.*` | `_ws_conn_id`, `_ws_send_to`, `_ws_close_client`, `_ws_room_add`, `_ws_room_remove`, `_ws_broadcast`, `_ws_message`, `_ws_message_is_text`, `_ws_message_bytes`, `_ws_send_bytes_to` |
| `email.*` | `_email_configure`, `_email_send`, `_email_last_error` |
| `http.*` (outbound) | `http_get`, `http_post`, ... `http_get_response_code` |
| `server:` block | `_http_listen`, `_http_listen_on`, `_cors_configure`, `_rate_limit_configure`, `_security_configure`, `_http_set_global_error_handler` |
| `env.get`, `fs.write_bytes` | `_env_get`, `_fs_write_bytes` |

- Each bridge declares `hosts = ["server"]` (or `["all"]` for pure JSON/URL helpers) so browser builds do not import server-only functions. Application code calls the plugin surface, never the `_` bridge names.
- The compiled module exports `__raised_error`: `(message << 1) | 1` after an `error(...)` no `onError` handled ended the call, so the host tells a raised error from a trap (MEMORY_MODEL.md).

> **Not ported (class D):** bridge functions per plugin instead of `server`-world interfaces and capability bridges. Gap SRV-02.

---

## 7. Library Contract

**`frame.server` needs `clean-server`, expands its blocks at compile time, and always ships its response helpers.**

- **Host.** `plugin.toml` `[compatibility]` requires `clean-server` and compiler ≥ 0.33.215; it uses plugin expansion contract 3.0.0 (`expand_block_typed` for `endpoints`, `server`, `routes`, `middleware`).
- **Build and run.** The plugin's WASM runs only at compile time. The compiled application registers its routes when `start:` runs, and `clean-server` calls the handler functions by name.
- **Helpers.** The entry module's helpers (`__server_json`, `__server_error`, `__server_global_middleware`, ...) are emitted after every block of the program is expanded, so they see the whole program (the global middleware list, the declared roles). The language names (`server.json`, `req.query`, ...) reach them through `plugin.toml` `maps_to_helper`; `req.*` fields are `field = "value"` / `"keyed"` entries, and `server.json` encodes its data through `json_args` ([Plugin contract](../../spec/framework/plugin-contract.md)).
- **SSR component tags.** `frame.ui` expands custom component tags; `clean-server` calls `{tag}_render` exports for tags found in rendered HTML (a host callback).

> **Not ported (class D):** no world requirement or WIT check; SSR tags use a host callback. Gap SRV-02.

---

## 8. Examples

**Complete API modules that combine the blocks above.**

### 8.1 Simple CRUD

```clean
// app/server/api/users.cln
class CreateUser
	public:
		string name

endpoints:
	GET "/api/users" :
		list<string> names = ["Ana", "Bo"]
		return server.json(names)

	POST "/api/users" :
		CreateUser input = req.json(CreateUser) onError:
			return server.badRequest("body must be a user")
		if input.name == ""
			return server.badRequest("name is required")
		return server.json({ name: input.name }, 201)
```

(`POST {"name":"Ana"}` → `201 {"name":"Ana"}`; `POST xx` → `400 VALIDATION_ERROR`.)

### 8.2 Guard + Cache + Middleware

```clean
libraries: server, auth

roles:
	admin: ["*"]
	analyst: ["report.read"]

middleware Audit
	functions:
		Response? handle(Request req)
			print("audit {req.method} {req.path}")
			return none

endpoints:
	GET "/api/reports/daily" [admin] cache(300) :
		return server.json({ report: "daily" })

	GET "/api/reports/live" [admin, analyst] cache("no-store") middleware(Audit) :
		return server.json({ report: "live" })
```

### 8.3 Chat Room (WebSocket)

```clean
// app/server/api/chat.cln
endpoints:
	LIVE "/ws/chat/:room" :
		string room = req.params.room
		string me = conn.id()
		conn.join(room)
		live.broadcast(room, "joined {me}")

		onMessage:
			any msg = json.textToData(message.text()) onError:
				return
			string room = msg.room.asString() onError "lobby"
			string text = msg.text.asString() onError ""
			string sender = conn.id()
			live.broadcast(room, json.dataToText({ event: "message", from: sender, text: text }))

		onClose:
			conn.leave("lobby")
```

The message handler does not see the connect handler's `room`, so each message carries its room.
