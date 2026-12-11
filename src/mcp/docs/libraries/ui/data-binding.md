# UI — Data Binding

**Status:** Old toolchain (compiler 0.33.198, plugin frame.ui 3.3.7, clean-server 1.9.129)
**Mirrors:** new specs components/framework/libraries/ui/data-binding.md (working specs copied 2026-12-04)
**Audience:** Application developers building pages and components.
**Scope:** How pages and components get data and bind it to templates: companions, access control, directives.

## 5. Data Binding

### 5.1 Interpolation Syntax

**Curly braces put a value into a page template.** In an `.html` page, write a **name or a field path** between `{` and `}`:

```html
<h1>Hello, {user.name}</h1>
<p>You have {notifications.count} notifications</p>
```

`.html` pages are filled in by clean-server at request time from the `load()` result. `{post.title}` works and is escaped. **The page templates are checked when the program is built** (frame.ui checks every page and layout; tested with `test_page_checks.mjs`):

- anything that is not a name or field path (`{count + 1}`, `{post.title.toUpperCase()}`) is `FRAME-UI-E039`, naming the file and the placeholder; this holds for layouts too;
- a name the page has no data for is `FRAME-UI-E040` (§5.2).

Compute values in `load()` and return them by name. The same rule holds in `html:` blocks of components and functions ([Components §4.3](components.md#interpolation-syntax)). Write `{{` and `}}` for literal braces (for example in inline CSS).

> **Decided:** a placeholder holds a name or a field path only, in pages and `html:` blocks alike, the batch 1 (2.5) rule for strings; computed values come from `load()` or the state's `computed:` (decision UI-32).

### 5.2 Page Data (Companion File Pattern)

**A page gets its server data from a companion `.cln` file with the same name** in the same folder: `profile.html` is paired with `profile.cln`.

**The companion is the only way to give data to an HTML page.** Page templates contain no `<script>` tags (in compiled templates `<script>` is `FRAME-UI-E004`).

**Three layers take part in serving a page:**

| Layer | Location | Responsibility |
|-------|----------|----------------|
| Business logic | `app/logic/` | Data-fetching queries, shared |
| Web adapter | `app/ui/web/pages/name.cln` | URL params, guard, calls `app/logic/` |
| Page state | `app/state/` | State companion: starting values and computed values of the page |

```text
app/logic/
└── users.cln            # getById(), ...

app/ui/web/pages/
├── profile.html         # template (HTML + { } + cl-*)
└── profile.cln          # web adapter: params + guard
```

#### Companion contract

**A companion may export two functions, `load` and `guard`. Both are optional and both go in a `functions:` block.**

| Function | Required | Purpose |
|----------|----------|---------|
| `any load(Request request)` | Optional | Loads data; the returned pairs become template variables |
| `any guard(Request request)` | Optional | Runs before `load()`; return `server.redirect(url)` to block, `none` to allow |

**`request` describes the incoming request:** `request.params` (one entry per `[param]` segment), `request.path`, `request.method`, `request.headers`, `request.ip`, `request.body` and `request.auth` (`loggedIn`, `userId`, `role`). Path values are text.

The plugin renames each companion's functions per page (`<page>_load`, `<page>_guard`), so several companions do not clash.

**Rules (tested where marked):**

- The `.html` file holds no logic.
- The companion is optional; a page without one gets no data.
- A guard-only companion is valid (tested: `guard` returning `server.redirect("/403")` gives `302` with `location: /403`).
- What `load()` returns becomes template variables.
- **Path parameters arrive as text.** Convert explicitly: `string id = request.params.id.asString() onError "0"`, then `id.toInteger()`, as in the example below (tested).
- **The names a template reads are checked against the companion** (tested). The page's data names are the keys of the pairs literals its `load()` returns, the values of its state companion and the `cl-iterate` variables of the enclosing elements. The first name of each placeholder, and each name a `cl-if`, `cl-show` or `cl-iterate` expression reads, must be one of them; otherwise the build fails with `FRAME-UI-E040`, which lists the page's data names. A page with no `load()` reads no load data. A `load()` that returns anything other than a pairs literal (or `none`), such as a variable, is not checked.
- **Where the type of a data name is known, it must fit its use** (tested). The type is known for a state value (its declared type) and for a `load()` key whose value is a literal (text, number, `true` / `false`, a list or pairs literal) or a local variable of `load()` declared with its type (`list<Post> posts = ...`); `any` is not checked. A `cl-iterate` goes through a list, a `cl-if` / `cl-show` that reads one name reads a boolean, a field path (`{user.name}`) starts at a value that has fields (not text, a number or a boolean), and a text placeholder (`{posts}`) holds no list or pairs. Anything else is `FRAME-UI-E056`, naming the placeholder or directive, the name and its type. The fields of a field path are not checked.

#### Access control

**Access is checked at two levels: once for a group of routes, then per page.** The front door (`routes.cln` guards) checks "are you logged in?" for all matching routes; the room door (companion `guard()`) checks page-specific ownership. A page declares no access rules itself: `auth` and `roles` on `<page>` are `FRAME-UI-E049` ([Pages §3.3](pages.md#33-page-metadata)).

**Example — a profile page.**

```clean
// app/logic/users.cln (frame.data)
functions:
	User? getById(integer wantedId)
		return User.first:
			where:
				id == wantedId
```

`User.first:` may find nothing, so the old type checker requires `User?` (tested: `User` as the return type is `SEM001`).

> **Decided:** a query that may find nothing returns `T?`, so `getById` returns `User?` (decision UI-35).

```clean
// app/ui/web/pages/users/[id]/posts.cln — room door
functions:
	any guard(Request request)
		string id = request.params.id.asString() onError ""
		if id == "0"
			return server.redirect("/403")
		return none

	any load(Request request)
		string id = request.params.id.asString() onError "0"
		integer n = id.toInteger()
		return { id: n }
```

```html
<!-- app/ui/web/pages/users/[id]/posts.html -->
<h1>Posts of {id}</h1>
```

`/users/7/posts` gives `<h1>Posts of 7</h1>`; `/users/0/posts` gives a `302` to `/403` (tested).

Imports in a companion follow the old import rules (see the modules mirror; batch 2 decision 2.3 settles the form).

#### State companion

**A state companion `app/state/<page>.cln` pairs with the page of the same path** under `app/ui/web/pages/` (`app/state/dashboard.cln` with `pages/dashboard.html`). It holds a `state:` block, with an optional `computed:` inside it. Its values — the fields and the computed values — are template variables of the page, next to the names `load()` returns; the page renders them with their starting values (tested).

```clean
// app/state/dash.cln
state:
	string userName = ""
	boolean loading = true

	computed:
		string displayName
			if userName == ""
				return "Guest"
			return userName
```

```clean
// app/ui/web/pages/dash.cln
functions:
	any load(Request request)
		return { greeting: "Hello" }
```

```html
<!-- app/ui/web/pages/dash.html -->
<page layout="main"></page>
<p>{greeting}, {displayName}</p>
<p cl-if="loading">loading</p>
```

`/dash` gives `<p>Hello, Guest</p><p>loading</p>`. A name that both `load()` and the state companion give is `FRAME-UI-E041`: a template name has one source.

### 5.3 Conditional Rendering

**Every directive starts with `cl-`.**

**`cl-if` renders an element only when its expression is true; `cl-else` on the next sibling is the alternative.** **`cl-show` always renders the element and adds `style="display:none;"` when false** (tested in pages).

```html
<div cl-if="user.isAdmin">
    <admin-panel></admin-panel>
</div>
<div cl-else>
    <p>Access denied</p>
</div>

<div cl-show="isLoading">Loading...</div>
```

**A directive value is written in quotes only.** A braced value (`cl-if={n > 1}`) is `FRAME-UI-E045` in pages, components and `html:` blocks (tested). A text literal inside the quoted value (`cl-if="name == \"x\""`, or with single quotes) does not compile (`FRAME-UI-E001`); compare against a prepared value instead, such as a boolean returned by `load()` or a computed value.

> **Decided:** directive values are quoted only; how to write a text literal inside one is open in the new spec too (decision UI-38, feedback F-10).

### 5.4 List Rendering

**`cl-iterate` repeats an element once per item.** Write `item in items`, or `item, index in items` (zero-based index).

```html
<ul>
    <li cl-iterate="post in posts">
        <a href="/blog/{post.slug}">{post.title}</a>
    </li>
</ul>
```

Both forms work in pages and `html:` blocks.

### 5.5 Directive Reference

**Every `cl-` directive the old plugin recognizes:**

| Directive | Purpose | Example | Status in old |
|-----------|---------|---------|------------|
| `cl-if` | Conditional rendering | `<div cl-if="isVisible">` | works |
| `cl-else` | Alternative branch | `<div cl-else>` | works |
| `cl-show` | CSS visibility toggle | `<div cl-show="isLoading">` | works |
| `cl-iterate` | Iteration | `<li cl-iterate="item in items">` | works |
| `cl-bind` | Two-way binding | `<input cl-bind="username">` | must name a state or input field (`FRAME-UI-E013`) |
| `cl-stream` | Server stream | `<div cl-stream="/api/feed">` | works ([§19](components.md#19-live-streaming-elements-cl-stream)) |
| `cl-boundary` | Error boundary | `<div cl-boundary>` | works ([§30](components.md#30-error-boundaries)) |
| `cl-preview` | Preview iframe | `<iframe cl-preview>` | pages only |
| `cl-transition` | Page transition | `<img cl-transition="hero">` | see [§29.3](browser-apis.md#293-view-transition-animations) |

**Removed directives are compile errors** whose messages name the form to write: `cl-client` is `FRAME-UI-E042` (use the `client` attribute or setting), `cl-slot` is `FRAME-UI-E043` (use the `<slot>` element), `cl-validate` and `error-message` are `FRAME-UI-E044` (use a `validator` rule set through frame.client's `form:` section, [Forms §9.4](forms.md#94-form-validation)).
