# Client

**Status:** Old toolchain (compiler clean-language-compiler 0.33.223, plugin frame.client 2.0.0, frame.ui 3.4.0, clean-server 1.9.144)
**Mirrors:** new specs `components/framework/libraries/client.md` (working specs copied 2026-12-04)
**Audience:** Application developers building browser pages.
**Scope:** The `frame.client` plugin: HTTP requests, the `load:`, `form:` and `send:` sections of a component, WebSocket connections and server-sent event streams.
**Project:** Clean Framework
**Plugin:** `frame.client` 2.0.0 (`clean-framework/plugins/frame.client/`)
**Related:** [frame.client prose spec (archived)](../archive/companions/framework-plugins/client.md), [frame-client grammar](../../spec/framework/grammar/frame-client.ebnf), [frame.server](server.md), [frame.ui](ui/README.md).

In the old toolchain `client` is the **plugin** `frame.client`. A file names it in its `libraries:` line (usually next to `ui`: `libraries: ui, client`). Its functions run in the browser.

> Form-reading helpers (`ui.inputValue`, `ui.formJson`, `ui.formData`, `ui.checked`, `ui.setInput`) belong to **frame.ui**, not frame.client.

---

## 1. Purpose

**`frame.client` is the plugin for all communication from the browser to the server.**

- It provides three namespaces (`api.*`, `live.client.*`, `stream.client.*`) and three sections of a component (`load:`, `form:`, `send:`).
- An HTTP request is written `later ApiResponse result = start api.get(url)`: the rest of the function runs when the response arrives (§4.1).
- Every call runs in the browser; the server side lives in `frame.server`.

```clean
libraries: ui, client

functions:
	void loadUser()
		later ApiResponse result = start api.get("/api/users/1")
		if result.ok
			string name = result.data().name.asString() onError "?"
			print(name)
```

| Namespace / Section | Protocol | What it does |
|-----------|----------|-------------|
| `api.*` | HTTP | Send requests and read their responses |
| `live.client.*` | WebSocket | Two-way real-time connections, one per URL |
| `stream.client.*` | SSE | Server-push event streams, one per URL |
| `load:` | HTTP | Component section: fetches data when the component mounts |
| `form:` | HTTP | Component section: field state, validation and a submit function |
| `send:` | HTTP | Component section: one action with pending / success / error state |

### 1.1 Library Map

```text
frame.ui      → What you SEE       (DOM, events, components, state, timers)
frame.client  → What you SEND      (api, live.client, stream.client, load:, form:, send:)
frame.server  → What you SERVE     (endpoints, request context, response helpers)
frame.data    → What you STORE     (models, queries, migrations)
frame.auth    → What you SECURE    (login, sessions, roles)
frame.canvas  → What you DRAW      (graphics, animation, sprites)
```

### 1.2 Why client

| Principle | Decision |
|-----------|----------|
| Library name = what it does | `client` = "I'm the client talking to the server" |
| No namespace collision | Server uses `http.*` (outgoing, returns directly). Client uses `api.*` (browser, answer arrives later). |
| One library, three protocols | `client` gives you `api.*`, `live.client.*`, `stream.client.*` |
| The host in the name | `live.client` / `stream.client` are the browser side of the server's `LIVE` / `STREAM` endpoints |

### 1.3 Naming Rationale

| Name | Why this word |
|------|--------------|
| `api` | Every developer says "call the API." |
| `live` | Everyone understands "live connection." |
| `stream` | The browser side of a `STREAM` endpoint. |

### 1.4 Server vs Client — No Confusion

```clean
// Server-side (frame.server): returns directly
string data = http.get("https://external-api.com/data")

// Client-side (frame.client): the lines after `later` run when the response arrives
later ApiResponse result = start api.get("/api/users")
if result.ok
	string name = result.data().name.asString() onError "?"
```

---

## 2. Library Scope

**`frame.client` is available in any file that names `client` in its `libraries:` line.**

- A file names the library in its `libraries:` line. Without it, `api.get` is an unknown function.
- The plugin's `[paths]` section claims the folder `app/ui/web/client` (`auto_create = true`).
- The functions run in the browser. They also compile in a server build, because a component's code (its sections and handlers) is compiled into the server program that renders it; there a request or connection raises "`<name>` runs in the browser only".

```clean
libraries: ui, client
```

> **Not ported (class D):** scope from `clean.toml [dependencies]` and `[folders]`; the old toolchain uses the file's `libraries:` line and the plugin's `[paths]` (gap CLI-21).

---

## 3. Blocks and API

**The `api.*` requests, the `load:`, `form:` and `send:` sections of a component, and the `live.client.*` and `stream.client.*` connections.**

### 3.1 `api.*` — HTTP Functions

Every request is the value of a `later` declaration (§4.1): `later ApiResponse result = start api.<verb>(...)`. The type is always `ApiResponse` (another type is `SEM001`); a `later` without the type or without `start` is `SYN002`, and `cln migrate` writes both. A request written anywhere else — `api.get(url)` on its own line, or as a value — is `SEM001` "`api.get` is a request the browser answers later: start it on a `later` line".

> **Decided:** `later ApiResponse r = start api.get(url)` is the one form of a request (batch 3, ASY-01/ASY-07, CLI-01, CLI-08).

#### 3.1.1 ApiResponse Object

The response variable is not a real object; its members are read on the lines after the `later`:

| Access | Type | Description |
|--------|------|-------------|
| `result.ok` | `boolean` | `true` when the status is 2xx |
| `result.status` | `integer` | HTTP status code |
| `result.text` | `string` | The body as text |
| `result.error` | `string` | `""` for a 2xx response; otherwise the message the server sent — the `err.message`, `error` or `message` text of a JSON body (frame.server's error envelopes) — else `"HTTP <status>"` |
| `result.data()` | `any` | The body parsed as JSON, read with `.asX()` (`result.data().name.asString()`); text that is not JSON raises |
| `result.header(name)` | `string` | A response header (case-insensitive name), `""` when absent |

- `ok`, `status`, `text` and `error` are read once when the response arrives, so each response variable keeps its own values, also after another `later`. `header(name)` reads the live response: it works until the next `later`, and after it it is `SEM001` ("result.header(...) reads the response only until the next `later`"; read it into a variable first).
- Any other member is `SEM002` naming it: "'size' is not a member of the api response 'result'". The old `result.body` is `SEM002` "`result.body` was renamed: write `result.text`" and `result.json(path)` names `result.data()`; `cln migrate --rule client-calls` rewrites `body` and lists each `json(...)` as a to-do.

> **Decided:** one way to read JSON — `result.data()` returning `any`, typed at the read — plus `result.text` and `result.error`; `json(key)` / `jsonNumber` / `jsonBool` are not ported (gaps CLI-03, CLI-04).

#### 3.1.2 GET

```clean
later ApiResponse users = start api.get("/api/users")
later ApiResponse page2 = start api.get("/api/users?page=2&limit=20")
```

#### 3.1.3 POST

The body is a `string`, sent as JSON (`Content-Type: application/json` unless the headers argument says otherwise).

```clean
later ApiResponse created = start api.post("/api/users", json.dataToText({name: "Alice", email: "alice@example.com"}))
later ApiResponse submitted = start api.post("/api/users", ui.formJson("#user-form"))
```

#### 3.1.4 PUT

```clean
later ApiResponse result = start api.put("/api/users/42", json.dataToText({name: "Alice Updated"}))
```

#### 3.1.5 DELETE

```clean
later ApiResponse result = start api.delete("/api/users/42")
```

#### 3.1.6 PATCH

```clean
later ApiResponse result = start api.patch("/api/users/42", json.dataToText({status: "active"}))
```

#### 3.1.7 Upload (multipart)

```clean
// Upload the files selected in one <input type="file"> element
later ApiResponse avatar = start api.upload("/api/avatar", "#avatar-input")
later ApiResponse named = start api.upload("/api/avatar", "#avatar-input", "avatar")  // field name sent to the server

// Upload every field of a <form>, files included
later ApiResponse profile = start api.upload("/api/profile", "#profile-form")
later ApiResponse files = start api.upload("/api/profile", "#profile-form", "avatar")  // only the files of this field
```

Signature: `api.upload(url, selector, field = "", headers = {})`.

- The selector names either a file input or a `<form>`.
- For a file input the files are sent under the third argument, or under the input's `name` when it is `""`.
- For a form every field is sent; with a field name, only the files of that field.
- The body is posted as `multipart/form-data` (the browser writes the content type).
- Any other element (or no element) is a request with no response: its `onError:` block runs with "api.upload: "#x" is not a file input or a form (wrong-element)" (§4.1).

> **Decided:** `api.upload` sends files; plain form fields go as JSON with `api.post(url, ui.formJson(selector))`, so `api.submit` was removed (gap CLI-06). The per-file size limit `browser.formFileMaxBytes` is not ported (class D, browser world).

#### 3.1.8 Custom Headers

Every request takes its headers as an optional last argument, `pairs<string, string>`:

```clean
later ApiResponse result = start api.get("/api/protected", {Authorization: "Bearer " + token, "X-Request-Id": requestId})
later ApiResponse saved = start api.post("/api/notes", body, {"X-CSRF-Token": csrf})
```

There is no hidden request state: nothing set by an earlier call applies to a later request. `api.header`, `api.timeout`, `api.auth` and `api.clearAuth` are `FUNC001` errors naming the headers argument; `cln migrate` lists each as a to-do.

> **Decided:** an optional `headers` argument on each verb, as for `http` (batch 3, 3.7); no trailing `with` clause and no "next request" or stored auth state; requests have no client-side timeout (gaps CLI-07, CLI-23).

A complete component using `api.*` is in §7.1.

### 3.2 `load:` Section — Declarative Page Fetch

A `load:` section declares data a component fetches when it mounts. It is written inside the component, next to its `state:` and `functions:`; at the top level of a file it is `FRAME-CLIENT-E206`.

#### 3.2.1 Syntax

```clean
component PostsPage:
	client = "on"

	load: "/api/posts" as posts
		method = "GET"
		onSuccess = onPostsLoaded
		onError = onPostsError

	state:
		list<string> titles = []

	functions:
		void onPostsLoaded(string data)
			any parsed = json.textToData(data)
			titles = []
			iterate item in parsed.items.asList() onError []
				titles.add(item.title.asString() onError "")

		void onPostsError(string message)
			print("posts: " + message)

	html:
		<div>
			<div cl-if="postsLoading">Loading posts...</div>
			<div cl-if="postsError.length() > 0">{postsError}</div>
			<article cl-iterate="title in titles">{title}</article>
		</div>
```

`load: "<url>" as <name>` generates, in the component:

- the state `boolean <name>Loading = true`, `string <name>Error = ""` and `string <name>Data = ""` (the body text) — the section declares them; the component does not;
- `void load<Name>()`: sets `<name>Loading`, sends the request, and when the response arrives stores the body in `<name>Data` (2xx) or the message in `<name>Error`, clears `<name>Loading` and calls the handler;
- a call to `load<Name>()` at the start of `onMount()` (written when the component declares none). Call `load<Name>()` again to reload.

Settings, one per line, names written bare: `method` (`"GET"`, the default, or `"POST"`), `onSuccess` (a method of the component taking `(string response)`, the body) and `onError` (a method taking `(string message)`: the response's `error`, or why no response arrived). A handler that is not such a method is `FRAME-UI-E033`; an unknown setting `FRAME-UI-E031`; another method `FRAME-UI-E032`. Several sections may share a component, each with its own name and state.

> **Decided:** `load: "<url>" as <name>` inside the component that shows it, the name bare, per-load `<name>Loading` / `<name>Error` / `<name>Data`, handlers that receive the body or the message (gaps CLI-09, CLI-11, CLI-16). The handler reads what it needs from the body; there are no `at` paths.

#### 3.2.2 Shorthand and URL placeholders

A section with no settings is a GET with no handlers:

```clean
component ProductCard:
	client = "on"

	inputs:
		string productId

	load: "/api/products/{productId}" as product

	html:
		<div>
			<div cl-if="productLoading">Loading...</div>
			<div cl-if="productLoading == false">{productData}</div>
		</div>
```

`{name}` in any request URL of these sections is a name in scope (an input or state field, or a field path) and is percent-encoded (`a/b` → `a%2Fb`). A placeholder holding anything else is `FRAME-UI-E030`. A value from the page's query string is read with frame.ui (`ui.locationQuery("page")`) into state first.

> **Decided:** one placeholder rule for every request URL: a name in scope, percent-encoded; no `{query.X}` (gap CLI-10).

### 3.3 `form:` Section — Declarative Form Wiring

#### 3.3.1 Syntax

```clean
component SignupForm:
	client = "on"

	form: "/api/register" as registration
		method = "POST"
		fields = [email, password, name]
		onSuccess = onRegistered
		onError = onRegisterError

	functions:
		void onRegistered(string response)
			registrationFormSuccess = "Account created!"

		void onRegisterError(string message)
			registrationFormError = message

	html:
		<form onsubmit.prevent="submitRegistration">
			<input type="email" cl-bind="email" placeholder="Email">
			<input type="password" cl-bind="password" placeholder="Password">
			<input type="text" cl-bind="name" placeholder="Your name">
			<div cl-if="registrationFormError.length() > 0" class="error">{registrationFormError}</div>
			<div cl-if="registrationFormSuccess.length() > 0" class="success">{registrationFormSuccess}</div>
			<button type="submit" cl-if="registrationSubmitting == false">Create Account</button>
			<button type="button" disabled cl-if="registrationSubmitting">Creating...</button>
		</form>
```

`form: "<url>" as <name>` generates one `string` state per field (starting `""`; give another starting value in `onMount()`), `boolean <name>Submitting`, `string <name>FormError`, `string <name>FormSuccess`, and the event handler `void submit<Name>()`. `submit<Name>()` does nothing while a submit is pending; it clears `<name>FormError` and `<name>FormSuccess`, sends the fields as a JSON object of text (`POST`, the default, `PUT`, `PATCH`), or as query parameters for `GET` and `DELETE`, and when the response arrives clears `<name>Submitting` and calls `onSuccess` with the body, or sets `<name>FormError` to the message and calls `onError`. `fields = [...]` is required (`FRAME-UI-E031`).

> **Decided:** named forms written `form: "<url>" as <name>`, several per component, prefixed state and `submit<Name>()`; clearing fields and success texts are written in the handler — no `clear`, `optional` or `show` words (gaps CLI-12, CLI-13, CLI-16, CLI-F5, CLI-F9).

#### 3.3.2 Validating before submit

**`rules` names a `validator` rule set the form checks before it sends anything.** It is optional.

```clean
validator SignupRules:
	field email:
		required: true
		match: "email"

component SignupForm:
	client = "on"

	form: "/api/register" as registration
		fields = [email, password, name]
		rules = SignupRules
		onSuccess = onRegistered
```

- **With `rules`, the section also generates `pairs<string, string> <name>Errors`**: for each field that failed, the message of its first problem ([Validator — The Result](validator.md#35-the-result)).
- **`submit<Name>()` checks first.** It runs `SignupRules.check({email: email, ...})` on the field values. If the result is not ok, it fills `<name>Errors` and sends nothing. If it is ok, it clears `<name>Errors` and sends.
- The rule set is a class of the program (the validator is built in, [Validator — Library Scope](validator.md#2-library-scope)).

> **Decided:** one validation system — a validator rule set named by `rules` (gap CLI-14).

### 3.4 `send:` Section — Declarative Single-Action Mutation

#### 3.4.1 Syntax

```clean
component LikeButton:
	client = "on"

	inputs:
		string postId

	state:
		integer likeCount = 0
		string reaction = "like"

	send: "/api/posts/{postId}/like" as like
		method = "POST"
		body = [reaction]
		onSuccess = onLiked
		onError = onLikeError

	functions:
		void onLiked(string response)
			likeCount = likeCount + 1

		void onLikeError(string message)
			print(message)

	html:
		<button onclick="like" cl-if="likePending == false">Like ({likeCount})</button>
		<button disabled cl-if="likePending">Liking...</button>
		<div cl-if="likeError.length() > 0" class="error">{likeError}</div>
```

`send: "<url>" as <name>` generates `boolean <name>Pending`, `boolean <name>Success`, `string <name>Error` and the event handler `void <name>()`. The function does nothing while pending; it sends the request (`POST` by default; `PUT`, `PATCH`, `DELETE`, `GET`), then clears `<name>Pending`, sets `<name>Success` or `<name>Error` and calls the handler. `body = [a, b]` sends that state as a JSON object with each value's own type (`{"reaction":"like","count":3}`); without it a `POST` / `PUT` / `PATCH` sends `{}`.

> **Decided:** `send: "<url>" as <name>` with the function `<name>()` (a plain call, gap CLI-F5) and a `body = [a, b]` list sent with the values' own types (gaps CLI-15, CLI-16).

### 3.5 `live.client.*` — WebSocket Connections

`live.client.*` provides two-way real-time connections to `LIVE` endpoints declared in `server` ([Server §3.11](server.md#311-websocket-endpoints)). The library keeps one connection per URL; the URL is the key every function takes.

#### 3.5.1 Connecting

```clean
functions:
	void onMount()
		live.client.connect("/ws/chat")

	void onUnmount()
		live.client.disconnect("/ws/chat")
```

A relative URL is opened on the page's host (`ws://` or `wss://` after the page's scheme).

#### 3.5.2 Sending Messages

```clean
live.client.send("/ws/chat", json.dataToText({text: messageText, from: userId}))
```

Sending on a connection that is not open raises "live.client.send: the connection to /ws/chat is not open".

#### 3.5.3 Receiving Messages

```clean
component ChatWindow:
	client = "on"

	state:
		list<string> messages = []
		string currentMessage = ""

	functions:
		void onMount()
			live.client.onMessage("/ws/chat", "onChatMessage")
			live.client.onClose("/ws/chat", "onChatClosed")
			live.client.connect("/ws/chat")

		void onUnmount()
			live.client.disconnect("/ws/chat")

		void onChatMessage(string payload)
			messages.add(payload)

		void onChatClosed(integer code, string reason)
			if code != 1000
				live.client.reconnect("/ws/chat", 2000)

		void sendMessage()
			live.client.send("/ws/chat", json.dataToText({text: currentMessage}))
			currentMessage = ""

	html:
		<div class="chat">
			<div class="messages">
				<div cl-iterate="msg in messages">{msg}</div>
			</div>
			<div class="input-row">
				<input type="text" cl-bind="currentMessage" onkeydown.enter="sendMessage">
				<button onclick="sendMessage">Send</button>
			</div>
		</div>
```

A handler is named with a text literal: a top-level function, or a method of the hydrated component that registers it (it runs on that instance, and the component is rendered again afterwards). The names are checked at compile time: an unknown name is `FRAME-CLIENT-E204`; a function with other parameters is `FRAME-CLIENT-E205` (`onMessage` handlers take `(string message)`, `onClose` handlers `(integer code, string reason)`). A name held in a variable is not checked.

#### 3.5.4 `live.client.*` Functions

| Function | Description |
|----------|-------------|
| `live.client.connect(url)` | Open a WebSocket connection to the server endpoint |
| `live.client.disconnect(url)` | Close the connection |
| `live.client.send(url, message)` | Send a text message to the server; raises when not open |
| `live.client.onMessage(url, handler)` | Register a handler called with each incoming message |
| `live.client.onClose(url, handler)` | Register a handler called with the close code and reason |
| `live.client.isConnected(url)` | Returns `true` if the connection is currently open |
| `live.client.reconnect(url, delayMs)` | Connect again after `delayMs` milliseconds |

> **Decided:** `live.client.*` keyed by URL; handlers receive the message, and `onClose` receives the close code and reason instead of context functions (gaps CLI-17, CLI-18). The delay of `reconnect` is an `integer` of milliseconds: the `duration` type is not ported (batch 1, group 3).

### 3.6 `stream.client.*` — Server-Sent Events

`stream.client.*` opens a server-sent event stream to a `STREAM` endpoint declared in `server`. One stream per URL; the browser reconnects by itself after a network error.

#### 3.6.1 Connecting

```clean
functions:
	void onMount()
		stream.client.onMessage("/api/notifications", "onNotification")
		stream.client.open("/api/notifications")

	void onUnmount()
		stream.client.close("/api/notifications")

	void onNotification(string payload)
		any parsed = json.textToData(payload)
		string title = parsed.title.asString() onError ""
		notifications.add(title)
```

#### 3.6.2 Named Events

When the server uses `stream.emitEvent("event-name", data)` ([Server §3.10](server.md#310-server-sent-events-stream-endpoints)), subscribe with:

```clean
stream.client.on("/api/generate", "task-complete", "onTaskComplete")
stream.client.on("/api/generate", "generation-complete", "onGenerationComplete")
```

Handlers take `(string data)`; the names are checked like those of `live.client` (§3.5.3).

#### 3.6.3 `stream.client.*` Functions

| Function | Description |
|----------|-------------|
| `stream.client.open(url)` | Open an EventSource connection |
| `stream.client.close(url)` | Close the connection |
| `stream.client.onMessage(url, handler)` | Register handler for unnamed `data:` events |
| `stream.client.on(url, eventName, handler)` | Register handler for a named event |
| `stream.client.isOpen(url)` | Returns `true` if the connection is currently open |

> **Decided:** `stream.client.*` keyed by URL, handlers that receive the event data, no error handler (the browser reconnects by itself) (gaps CLI-19, CLI-20).

A complete feed component is in §7.2.

---

## 4. Semantics

**How a `later` request continues the function, what a failed request is, and the security rules for browser-side calls.**

### 4.1 Deferred Requests: `start`, `later` and the Result Object

`later ApiResponse result = start api.<verb>(...)` starts the request and continues the function when the response arrives:

```clean
functions:
	void loadUsers()
		later ApiResponse result = start api.get("/api/users") onError:
			loadError = "No connection: " + error.message
			return
		if result.ok
			users = result.data().data.asList() onError []
		else
			loadError = "Failed to load users: " + result.error
```

- Everything in scope before the `later` line stays in scope after it: the function's parameters and locals, module state, and in a component method the component's state and fields. Two calls of one function that overlap each continue with their own values.
- A `later` inside `if` / `else` waits in that branch; a `later` inside a `while` loop waits on each iteration; `break` and `continue` keep their meaning. A `later` inside `iterate`, a counting loop or an `onError` block is `SYN002`.
- A function that waits with `later` ends when the request starts, so it cannot return a value: a non-`void` function containing `later` is `SEM001` "Function 'f' waits for an api response with `later`, so it cannot return a value".
- **Any HTTP status is a response**: a 404 or a 500 runs the lines after the `later` with `ok` false and `error` holding the server's message.
- **No response at all** (network, DNS, CORS, a bad upload element) is a failure. An `onError:` block on the `later` line runs instead of the lines after it, with `error` holding the reason. Without one, the first read of the response (`result.ok`, `result.text`, ...) raises it, so `onError` on that read handles it; otherwise it goes on like any other failure. The block form is the only one: a response has no fallback value, so `onError <value>` on an api `later` is `SYN002`.
- In a hydrated component, the component is rendered again after the lines that follow the `later` have run, so state changes show; a `load:` / `form:` / `send:` section shows its pending state as soon as the request starts.

> **Decided:** any HTTP status is a normal response (`ok` false for non-2xx, `error` the message); only "no response" is a failure, handled by an `onError:` block on the `later` line (gaps CLI-05, CLI-F8).

> **Not ported (class D):** requests as background tasks whose first read waits; the old toolchain continues the function in a compiler-generated continuation (`later_cps.rs`) and needs the browser world's tasks for the new model (gap CLI-02).

### 4.2 Security Considerations

- All `api.*`, `live.client.*` and `stream.client.*` calls run in the browser through the `/frame-client.js` runtime; on the server (where a component is rendered) they raise "`<name>` runs in the browser only".
- CSRF tokens are handled at the server endpoint (`frame.auth`); send the CSRF header in the request's headers argument when the server requires it.
- Never put credentials or API keys in client code; they are visible in the browser.
- Use `auth` session cookies for authenticated calls, or pass a token in each request's headers; no credential is kept between requests.

---

## 5. Host Interfaces

**Every call lowers to a bridge function declared in `plugin.toml` and implemented by `runtime/bridge.js`**, which the build copies next to the output as `frame-client.js` (`[[artifacts]]`, served after frame.ui's `/loader.js`):

| Library surface | Bridge functions | Notes |
|---|---|---|
| `api.get/post/put/patch/delete`, `load:`, `form:`, `send:` | `_api_request(method, url, body, headers)` | Carried by the browser's `fetch`; the headers travel as a JSON object |
| `api.upload` | `_api_send_files(url, selector, field, headers)` | Reads the file input or form with `FormData` |
| `result.*` | `_api_ok`, `_api_status`, `_api_text`, `_api_error`, `_api_responseHeader` | The response being handled; status `0` means no response |
| `later` (compiler) | — | The runtime reads the response handler and the token from the exported `__later_entry()` / `__later_token()` when a request starts |
| `live.client.*` | `_live_connect`, `_live_disconnect`, `_live_send`, `_live_on_message`, `_live_on_close`, `_live_is_connected`, `_live_reconnect` | Browser `WebSocket`, one per URL |
| `stream.client.*` | `_stream_open`, `_stream_close`, `_stream_on_message`, `_stream_on`, `_stream_is_open` | Browser `EventSource`, one per URL; reconnects by itself |
| Component re-render | frame.ui `<tag>_refresh` export | Called by the runtime after a response or message handler ran in a hydrated component |

The bridges are declared for the server too (`hosts = ["browser", "server"]`): clean-server links stubs that answer 0, on which every library function raises.

> **Not ported (class D):** the browser world's `wasi:http/client`, `ws-client` and `event-source` interfaces and the `browser.wsMessageMaxBytes` limit; the plugin ships its own JavaScript runtime (gap CLI-22).

---

## 6. Library Contract

**`frame.client` declares its bridge functions, one helper per library function and three section names in its `plugin.toml`.**

- **Hosts.** Every `[bridge]` entry is `hosts = ["browser", "server"]` (see §5).
- **Functions.** `api.*`, `live.client.*` and `stream.client.*` map to helpers the plugin emits into each module that names the library (`maps_to_helper`). The removed names (`api.submit`, `api.header`, `api.timeout`, `api.auth`, `api.clearAuth`, `live.open` / `send` / `close` / `state` / `message`, `feed.*`) are `FUNC001` errors that name the new form.
- **Sections.** `load:`, `form:` and `send:` inside a component are written by frame.ui (`FRAME-UI-E030` – `E033`); at the top level they reach this plugin, which reports `FRAME-CLIENT-E206`.
- **Errors.** `FRAME-CLIENT-E204` / `E205` from the `assemble` step (handler names), `E206` (top-level section), `E002` (internal). Messages start with `<file>:<line>:` where a line is known.

> **Not ported (class D):** a library contract with no host functions on the `browser` world (gap CLI-24).

---

## 7. Examples

**A component that loads and shows a list, and one that follows a server feed.**

### 7.1 User List (`api.*`)

```clean
libraries: ui, client

component UserList:
	client = "on"

	state:
		list<string> names = []
		boolean loading = false
		string loadError = ""

	functions:
		void onMount()
			loadUsers()

		void loadUsers()
			loading = true
			loadError = ""
			later ApiResponse result = start api.get("/api/users") onError:
				loading = false
				loadError = "No connection: " + error.message
				return
			loading = false
			if result.ok
				names = []
				iterate user in result.data().data.asList() onError []
					names.add(user.name.asString() onError "?")
			else
				loadError = "Failed to load: " + result.error

	html:
		<div>
			<div cl-if="loading">Loading...</div>
			<div cl-if="loadError.length() > 0">{loadError}</div>
			<ul>
				<li cl-iterate="name in names">{name}</li>
			</ul>
		</div>
```

### 7.2 Generation Log (`stream.client.*`)

```clean
libraries: ui, client

component GenerationLog:
	client = "on"

	inputs:
		string jobId

	state:
		string status = "Waiting..."
		boolean complete = false

	functions:
		void onMount()
			string url = "/api/generate/" + jobId.encodeUrl()
			stream.client.onMessage(url, "onLog")
			stream.client.on(url, "task-complete", "onTask")
			stream.client.on(url, "generation-complete", "onDone")
			stream.client.open(url)

		void onLog(string line)
			status = line

		void onTask(string task)
			status = "Running: " + task

		void onDone(string data)
			complete = true
			status = "Complete!"
			stream.client.close("/api/generate/" + jobId.encodeUrl())

	html:
		<p class="status">{status}</p>
```
