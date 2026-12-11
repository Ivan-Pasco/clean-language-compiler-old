# UI — Architecture

**Status:** Old toolchain (compiler 0.33.198, plugin frame.ui 3.3.7, clean-server 1.9.129)
**Mirrors:** new specs components/framework/libraries/ui/architecture.md (working specs copied 2026-12-04)
**Audience:** application developers building web interfaces with `frame.ui`, and framework maintainers.
**Scope:** how pages, components and layouts flow through a build, hydration modes, build output, DOM patching and plugin lifecycle.

## 2. Architecture Overview

**Pages are HTML, components are Clean, and the build turns both into a server renderer and, when needed, a browser module.**

```text
app/ui/web/pages/*.html          (HTML pages, handed to frame.ui by the compiler)
        │
        ▼
app/ui/web/components/*.cln      (Clean components define custom tags)
        │
        ▼ frame.ui expands the blocks
app.wasm                         (server renderer)  + frontend.wasm (browser, if any component hydrates)
        │
        ▼ clean-server
HTML + /loader.js                (browser receives the rendered page)
```

**Key principle**: Pages are HTML. Components are Clean. The plugin bridges them.

- The compiler gives each `.html` page to `frame.ui`, which turns it into a render function and a `GET` route (one per page file).
- `.html` files under `app/ui/web/layouts/` are not compiled: clean-server reads the layout file from disk when a page asks for it (§8).
- Text values in a page are filled in by clean-server at request time from the companion's `load()` result (`_ui_render_page`).

> **Not ported (class D):** pages and layouts as data files the Framework hands to the library's block handler; in the old toolchain the server reads layout files at request time (gap UI-02).

### 2.1 File Extensions

**Each kind of UI file has a fixed extension and folder.**

| Extension | Location | Purpose |
|-----------|----------|---------|
| `.html` | `app/ui/web/pages/` | All pages — file-based routing |
| `.cln` | `app/ui/web/pages/` | Companion loaders for pages (`load()`, `guard()`) |
| `.cln` | `app/ui/web/components/` | Reusable UI components |
| `.html` | `app/ui/web/layouts/` | Page layout wrappers |

**All pages go in `app/ui/web/pages/`.** Every page file gets a route (`about.html` → `/about`), with or without a companion. When an `endpoints:` block declares `GET` for the same path, the endpoint answers it.

The `public/` folder (project root) is for **assets only** (CSS, images, fonts). **clean-server serves it at the web root:** `public/css/main.css` answers at `/css/main.css` when no route matches the path. The folder name is not part of the URL; `/public/css/main.css` is not served.

**Static page optimization.** Not verified in the old toolchain: every page, static or not, is registered as a route with its own render function.

### 2.2 Project Structure

**The plugin owns its folders.** `frame.ui`'s `plugin.toml [paths] owns` lists `app/ui`, `app/ui/shared`, `app/ui/web`, `app/ui/web/pages`, `app/ui/web/components`, `app/ui/web/layouts` and `app/state` (page state companions, [Data Binding §5.2](data-binding.md#state-companion)). Files there get the plugin without an import (`implicit_import = true`). A manifest `shared:` list narrows which owned folders are compiled.

> **Not ported (class D):** scope declared in `clean.toml [folders]` instead of folders owned by the plugin (gap UI-02).

```text
app/
  ui/
    web/
      pages/                  # page templates + companion loaders
        index.html            # → /
        about.html            # → /about
        blog/
          [slug].html         # → /blog/:slug
          [slug].cln          # companion: load() and guard()
      components/             # custom HTML elements
        AppHeader.cln         # component AppHeader:  → <app-header>
        UserCard.cln          # component UserCard:   → <user-card>
      layouts/                # page layout wrappers
        main.html
  state/
    dashboard.cln             # state companion of pages/dashboard.html
  server/
    main.cln                  # manifest entry
  logic/                      # shared business logic
    posts.cln
public/                       # static assets, served at the web root (/css/...)
  css/
  images/
main.cln                      # package: manifest (target, plugins, entry)
```

**Build command:**

```bash
~/.cleen/bin/cln compile main.cln -o app.wasm
~/.cleen/bin/clean-server app.wasm --port 3000
```

---

## 7. Hydration & Client Rendering

**A component is server-rendered by default and becomes interactive in the browser only when asked.**

### 7.1 Default: SSR Only

**By default, components render on the server and send no browser code.**

```html
<user-profile user-id="123"></user-profile>
```

### 7.2 Hydration Modes

**The `client` attribute turns on browser behavior.** It can be written on the tag where the component is used, or as the component's `client` setting (§7.3).

```html
<counter-widget start="0" client="on"></counter-widget>
<data-chart dataset="sales" client="visible"></data-chart>
<notifications-panel client="idle"></notifications-panel>
<live-chat room="support" client="only"></live-chat>
```

| Mode | SSR | Hydrate when |
|------|-----|--------------|
| `client="off"` (default) | Yes | Never |
| `client="on"` | Yes | Page load |
| `client="visible"` | Yes | When the element first intersects the viewport |
| `client="idle"` | Yes | When the browser is idle (`requestIdleCallback`) |
| `client="only"` | No (empty island) | Page load; the client render fills the element |

**Each element hydrates on its own** (browser runtime test `test_loader_runtime.mjs`, a minimal DOM): the server renders the component inside `<div data-island='<tag>' data-client='<mode>'>`; the browser runtime gives every such element its own component instance when its mode says so, puts the instance's render into the element and calls its `onMount()`. An event inside a `visible` / `idle` element that has not hydrated yet hydrates it first. Elements added later (navigation, DOM updates) hydrate by their mode; a removed element gets `onUnmount()`. A `client="only"` element is an empty island everywhere, including `.html` pages clean-server renders at request time: no server render, and its children are not rendered on the server.

**`client` on a component tag is the only hydration attribute.** `cl-client` on a plain element is removed: it is `FRAME-UI-E042`, whose message says to use the `client` attribute or setting.

### 7.3 Component-Level Default

**A component sets its default mode with a `client = "…"` setting on the first lines of its body.**

```clean
component LiveEditor:
	client = "on"

	html:
		<div class="editor"></div>
```

The setting gives the component its hydration exports (§31.1) and is the mode of every tag written without a `client` attribute; `<live-editor></live-editor>` renders `<div data-island='live-editor' data-client='on'>…</div>` (tested). A `client` attribute on the tag where the component is used overrides the default. A value other than `off`, `on`, `visible`, `idle` or `only` is `FRAME-UI-E055`. Without the setting the default is `off`.

---

## 13. File Structure

**The UI folders of a project are shown in §2.2.** One build (one `target:` in the manifest) produces the server module; when at least one component tag is hydrated, the same compile also writes a browser module, `frontend.wasm`.

> **Not ported (class D):** one world per project (a `server` project and a separate `browser` project) (gap UI-08).

---

## 14. Build Output

**A build writes the server module plus side files declared in `frame.ui`'s `plugin.toml [[artifacts]]`.**

### 14.1 One Component and a Loader

**The old build writes these files next to the output module:**

| File | When | Purpose |
|---|---|---|
| `app.wasm` (the `-o` name) | always | server module: routes, page and component render functions |
| `frontend.wasm` | a component tag is hydrated | browser module with the handlers and hydration code |
| `loader.js` | always | the browser runtime; clean-server also serves it at `/loader.js` |
| `components.json` | the program has a component | manifest of tag, class, hydration mode and render export |
| `build-manifest.json` | always | list of artifacts and server callbacks |

> **Not ported (class D):** a build without per-plugin manifest files, where the browser component decides hydration from each element's `client` attribute (gap UI-08).

### 14.2 Loader Script

**`loader.js` is the single browser runtime.** Server-rendered pages that need it get `<script src='/loader.js' data-wasm='/frontend.wasm'></script>` appended by the plugin.

**Lifecycle (from the loader source; not run in a browser):**

1. Loads `frontend.wasm` with all bridge functions as imports.
2. Calls `_start()`. The `start:` block runs; it may register handlers with `ui.onEvent`.
3. Events are dispatched by document-level delegation.
4. Handlers update the page through `ui.*` bridge functions (`ui.updateElement`, `ui.toggleClass`, ...).

The client-side code pattern (compiles with `--target browser`):

```clean
libraries: ui

start:
	ui.onEvent(".btn-save", "click", "saveItem")
	ui.onEvent(".search-input", "input", "searchCards")

functions:
	void saveItem()
		ui.updateElement("#status", "Saved!")
		ui.setTimeout("clearStatus", 2000)

	void searchCards(InputEvent e)
		string query = e.value default ""
		ui.filterByText(".card", "data-name", "data-desc", query)

	void clearStatus()
		ui.updateElement("#status", "")
```

**Handler names are checked at build time** ([Events §6.8](events.md#68-reading-the-event)): a string that names no function is a compile error. At run time the loader reaches the handler by its export name and passes the event to a handler with one parameter.

---

## 18. Incremental DOM Patching

**`ui.patch(selector, html)` updates an element with a minimal diff instead of replacing its whole content.** It keeps scroll position, selection and focused inputs.

```clean
functions:
	void onSourceChange()
		string previewHtml = "<p>new</p>"
		ui.patch("#design-canvas-content", previewHtml)
```

**Behavioral guarantees (from the old spec; browser behavior not verified):**

- Text nodes are updated in place.
- Attributes are patched in place without touching children.
- Elements with `key="X"` are matched by key across reorders.
- The focused element is kept when it has a counterpart in the new HTML.
- Elements with `data-component` are compared by attributes only.

**Browser only.** A call reached from server code is a compile error (`BRIDGE-HOST-MISMATCH`, §31.3).

---

## 31. Library Lifecycle Integration

**`frame.ui` uses Plugin Contracts v2/v3: per-block expansion, build state shared between expansions, and lifecycle slots.**

### 31.1 Self-Registration

**Every component is registered with its tag** — the tag derived from a name of two or more words, or its `tag` setting ([Components §4.4](components.md#44-tag-names)). For `component UserList:` with `client = "visible"`, expansion records `tag,class,mode` in the build state key `frame.ui:components` and adds an entry to `components.json`. A component with a mode other than `off` also gets the exports the browser runtime hydrates it with: `<n>_mount()` (a new instance for one element, returning its render), `<n>_select(index)`, `<n>_mounted()` (its `onMount()`), `<n>_unmount()` (its `onUnmount()`, when declared) and, with `cl-bind`, `<n>_bind(field, value)` (`n` = the tag without hyphens). Event handlers run on the instance of the element the event came from.

```clean
component UserList:
	client = "visible"

	inputs:
		string title = ""

	state:
		string selected = ""

	functions:
		void onSelect(Event e)
			selected = e.dataset["id"] default ""

	html:
		<ul><li data-id="1" onclick="onSelect">{title}</li></ul>
```

> **Not ported (class D):** self-registration of each component in the browser instead of the build-time registry (gap UI-11).

### 31.2 The browser component

**The browser module is `frontend.wasm`, built by a nested client-only compile in the same build** (`[[artifacts]] emit = { from_module = "client_only_build" }`). clean-server serves it to the browser.

> **Not ported (class D):** the browser part compiled as its own `browser` project (gap UI-08).

### 31.3 One world per build

**The browser part of a component stays out of a server build.** A component's handler exports and hydration exports (`<n>_mount`, `<n>_select`, `<n>_mounted`, `<n>_refresh`, ...) are browser-only code: a server build leaves them out, and the browser module `frontend.wasm` holds them. A build is classified `server` or `browser` by `--target`, or by the bridge functions it reaches.

**A call to a browser function from server code is a compile error.** The browser functions (`ui.*` except the rendering helpers, `storage.local.*`, `storage.session.*`, `toast.*`) are declared `hosts = ["browser"]`. When code a server build runs (`start:`, an endpoint, a page companion, a function they call) reaches one, the build fails with `BRIDGE-HOST-MISMATCH: bridge function `_ui_add_class` is declared for hosts ["browser"], but this build targets host class `server``. A component's methods are compiled into the server module for rendering, but only the browser calls its handlers, so a handler may call browser functions. clean-server registers no stub for any browser function.

### 31.4 Typed signatures for tooling

**Each function the plugin exposes has `signature`, `params` and `returns` in `plugin.toml [language] functions`.** The compiler type-checks call sites from them. Actions (`ui.updateElement`, `ui.toggleClass`, `ui.setAttr`, `ui.onEvent`, `ui.setInput`, `ui.iframeSend`, ...) return `void`: write them as statements; using the result is a compile error ("returns nothing (void)"). Functions that create something return its `integer` id (timers, shortcuts, observers, focus traps, toasts). A failure raises an error caught with `onError` ([Browser APIs §16.5](browser-apis.md#165-changing-elements)). A function entry with `removed = "..."` is a removed name: a call is `FUNC001` naming the form to write.
