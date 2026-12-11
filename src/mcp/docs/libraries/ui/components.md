# UI — Components

**Status:** Old toolchain (compiler 0.33.198, plugin frame.ui 3.3.7, clean-server 1.9.129)
**Mirrors:** new specs components/framework/libraries/ui/components.md (working specs copied 2026-12-04)
**Audience:** application developers writing `frame.ui` components.
**Scope:** custom tags and the `component` block, the `html:` template block, tag names, live streaming elements and error boundaries.

## 4. Custom Tags (Components)

**Custom HTML tags are defined by Clean Language components.** Tags follow the Web Components naming convention: **lowercase with hyphens, must contain a hyphen**.

### 4.1 Using Custom Tags

**A page uses a component by writing its tag.** Attributes pass inputs.

```html
<user-card user-id="123" count="3" class="big"></user-card>
```

Tested rules:

- A kebab-case attribute fills the camelCase input: `user-id` → `userId`.
- Text values are converted to the input's type: `count="3"` fills an `integer count`.
- `{expr}` is evaluated when the page renders and keeps its type.
- `class` is not an input. Its classes are put in front of the classes of the component's outer element: `<div class="user-card">` becomes `<div class='big user-card'>`.
- Attributes that are not inputs (`id`, `data-*`) are not passed.

Nested content and named `<slot>` blocks at the usage site are described in the old prose spec, but were not verified.

> **Decided:** both rules stay — `class` merges into the outer element and text attribute values are converted to the input type (decision UI-19).

### 4.2 Component Definition (Clean)

**Components are defined in `app/ui/web/components/*.cln`.** A component is declared `component <Name>:`; that is the only header form.

- **Settings are the first lines of the body**, one `key = "value"` per line: `tag = "…"` (the custom element tag, §4.4) and `client = "…"` (the default hydration mode, [Architecture §7.3](architecture.md#73-component-level-default)).
- **Settings after the colon are removed.** `component: tag="user-card"` and `component UserCard: tag="user-card" client="on"` are `FRAME-UI-E035`; the message lists the body lines to write instead.
- `css = "…"` is `FRAME-UI-E023` ([Styling §10.2](styling.md#102-component-css)); any other setting name is `FRAME-UI-E055`.
- A component without an `html:` section is `FRAME-UI-E055`.

```clean
// app/ui/web/components/UserCard.cln
component UserCard:
	inputs:
		string userId
		string name = ""

	state:
		boolean expanded = false

		computed:
			string displayName
				if name == ""
					return userId
				return name

	html:
		<div class="user-card">
			<img src="/avatars/{userId}.png" alt="">
			<h3>{displayName}</h3>
		</div>
```

`<user-card user-id="u1" class="big"></user-card>` renders (tested):

```html
<div class="big user-card">
	<img src="/avatars/u1.png" alt="">
	<h3>u1</h3>
</div>
```

**Every component is registered** (tested): `component ClockTicker:` gets the tag `<clock-ticker>`, the request-time render export `clockticker_render` and a `components.json` entry, with no setting.

**Inside a component, inputs, state and functions are referred to by plain name** (`{userId}`, `displayName`). There is no `this`.

**The body has a fixed order** (the language's section order):

1. settings (`tag`, `client`);
2. `inputs:` — `type name` or `type name = default`;
3. `state:` — `type name = value`, with an optional `computed:` inside it (below); frame.client's `load:`, `form:` and `send:` sections sit next to `state:`;
4. `functions:` — methods, event handlers included ([Events §6.2](events.md#62-event-handlers-clean));
5. `html:` — the template;
6. `fallback:` — the error fallback (§30).

A section out of order, or a setting after a section, is `FRAME-UI-E038`. The removed sections are `FRAME-UI-E037`, each with a message naming the form to write: `events:` (handlers are functions in `functions:`), a component-level `computed:` (computed values go inside `state:`) and `render:` (the template is `html:`). A line that is no setting and no section is `FRAME-UI-E055`.

**Computed values live in `state:`, as in the language.** Under `computed:`, each entry is `type name` with a body that gives the value with `return`. A computed value reads the component's state, its inputs and other computed values; it is evaluated when read, so each instance shows the value for its own inputs. It is read like a field, in the template (`{displayName}` in text and in attribute values such as `src="{avatarUrl}"`, `cl-if`) and in methods. Assigning it or binding it with `cl-bind` is `FRAME-UI-E010`, a cycle `FRAME-UI-E011`, a malformed entry `FRAME-UI-E012`.

**Lifecycle functions.** Each hydrated element has its own instance. `onMount()` runs on it once the element holds the client render (when it hydrates, by its `client` mode); `onUnmount()` runs on it when the element is removed from the document (tested in the browser runtime test `test_loader_runtime.mjs`). Timers and callbacks registered from `onMount()` run on the same element's instance.

The new example's `ui.setInterval("tick", 1s)` takes `integer` milliseconds in the old toolchain (durations are not ported, [Browser APIs §16.6](browser-apis.md#166-timers)):

```clean
component ClockTicker:
	client = "on"

	state:
		integer timerId = 0
		integer seconds = 0

	functions:
		void onMount()
			timerId = ui.setInterval("tick", 1000)

		void onUnmount()
			ui.clearInterval(timerId)

		void tick()
			seconds = seconds + 1

	html:
		<span class="clock">{seconds} s</span>
```

**What expansion produces.** `frame.ui` turns each `component` block into a class whose fields are the inputs and state and whose methods include `render()` (from `html:`), plus an exported `<tag-without-hyphens>_render` function that clean-server calls to render the tag inside `.html` pages. A component rendered without hydration is its template alone; a hydrated one is wrapped in `<div data-island='<tag>' data-client='<mode>'>` ([Architecture §7.2](architecture.md#72-hydration-modes)).

### 4.3 The `html:` Template Block

**The `html:` block writes an HTML template inside a component or a function.** It uses `{expression}` interpolation and the `cl-*` directives.

#### In Functions

**Use `html:` inside any function that returns a string:**

```clean
functions:
	string buildNav(string lang, string navItemsHtml)
		html:
			<nav class="navbar">
				<a href="/">{lang}</a>
				{!navItemsHtml}
			</nav>
```

`buildNav("<en>", "<li>x</li>")` gives (tested):

```html
<nav class="navbar">
	<a href="/">&lt;en&gt;</a>
	<li>x</li>
</nav>
```

**The template text is kept as written** (tested): attribute quotes stay as the author wrote them (`title='x'` keeps its single quotes), and the line breaks and indentation between tags stay, relative to the block's own indentation. Only the placeholders are replaced.

**Without attributes, `html:` returns the HTML it builds.** It ends the function: a statement written after it in the same body is `SEM028` ("This code never runs: the 'html:' block before it returns from the function"). To run code after the template, write `html var="page":` and return `page` at the end.


#### Named Variable Mode

**To build several fragments in one function, write `var="name"` before the colon:** `html var="name":`.

```clean
functions:
	string buildPage(string title, string itemsHtml)
		html var="header":
			<header>
				<h1>{title}</h1>
			</header>
		html var="footer":
			<footer>
				<p>Copyright 2026</p>
			</footer>
		return header + itemsHtml + footer
```

**Rules:**

- `html:` returns the built HTML.
- `html var="name":` puts the built HTML in a new `string` variable `name`, with no return.
- `html: var="name"` (attribute after the colon) is rejected: "html: attributes go before the colon" (`FRAME-UI-E018`). `var` is the only `html` attribute.

> **Decided:** the attribute goes before the colon, `html var="name":` (decision Nov 2026, frame.ui #26; gap UI-26).

#### Interpolation Syntax

**Braces escape by default; braces with `!` insert raw HTML.**

| Syntax | Meaning | Generated Code |
|--------|---------|---------------|
| `{expression}` | Escaped interpolation | `_html_escape(expression)` |
| `{!expression}` | Raw interpolation | direct output |

`{ name }` with spaces works too. `{{ name }}` is not interpolation: it is output literally.

**A placeholder holds a name or a field path** (`{title}`, `{user.name}`), in components, `html:` blocks and `.html` pages alike. Anything else — a call, an operator, a method — is a compile error, `FRAME-UI-E039` (tested: `{tries + 1}` fails with "the placeholder {tries + 1} holds an expression"). Prepare the value first and write its name: a computed value of the component's state (§4.2), a local variable of the function, or a name returned by a page's `load()` ([Data Binding §5.1](data-binding.md#51-interpolation-syntax)).

> **Decided:** a placeholder holds a name or a field path only, everywhere, the batch 1 (2.5) placeholder rule for strings; computed values and `load()` prepare the rest (decision UI-32).

> **Not ported (class D):** the escape is the `_html_escape` bridge, not the library function `ui.escapeHtml` (gap UI-27).

#### Attribute Interpolation

**Interpolation works inside attribute values:**

```clean
html:
	<div class="badge-{difficulty}" data-id="{id}">
		<span>{label}</span>
	</div>
```

A lone `{name}` in attribute position is the attribute `name` with the variable's value (`<input {name}>` gives `<input name="n">`). A directive value is written in quotes only; `cl-if={n > 1}` is `FRAME-UI-E045` ([Data Binding §5.3](data-binding.md#53-conditional-rendering)). Raw HTML in attribute position (`<option {!sel}>`) is `FRAME-UI-E003`. A `<script>` element anywhere in a template is `FRAME-UI-E004`.

#### Build-Time Transformation

**The `html:` block is expanded at build time.** The input:

```clean
html:
	<h3 class="title">{title}</h3>
	<p>{description}</p>
```

becomes, in effect (generated code, which may use `_` names that a program cannot declare):

```text
string __html = ""
__html = __html + "<h3 class=\"title\">" + _html_escape(title) + "</h3>"
__html = __html + "\n"
__html = __html + "<p>" + _html_escape(description) + "</p>"
return __html
```

### 4.4 Tag Names

**The tag comes from the component's name, or from a `tag = "…"` setting on the first lines of the body.** `component ClockTicker:` gets `<clock-ticker>` (its PascalCase words in kebab case); `tag = "top-bar"` replaces the derived tag. A tag is lowercase and contains a hyphen; a `tag` value that is not one is `FRAME-UI-E022`. Inside compile-time `html:` blocks, a hyphenated tag is matched to a class by turning it into PascalCase (`<user-card>` → `UserCard`); a tag whose class does not exist is an error (`SEM009 Undefined type 'AppCard'`).

| File | Component | Tag |
|---|---|---|
| `UserCard.cln` | `component UserCard:` | `<user-card>` |
| `SiteHeader.cln` | `component SiteHeader:` with `tag = "top-bar"` | `<top-bar>` |
| `Card.cln` | `component Card:` with `tag = "app-card"` | `<app-card>` |
| `Card.cln` | `component Card:` | compile error `FRAME-UI-E022` |

```clean
component SiteHeader:
	tag = "top-bar"
	client = "on"

	state:
		integer visits = 1

	html:
		<header>{visits}</header>
```

**A one-word name without a `tag` setting is a compile error,** because a custom element tag needs a hyphen: `FRAME-UI-E022: component Card: a one-word component name gives no custom element tag …; use two words or set a tag`, at the component's line (tested). There is no hidden prefix.

> **Decided:** a one-word name without a tag is a compile error ("use two words or set a tag"); no hidden `app-` prefix (decision 4.6, gap UI-21).

**Two components may not have the same tag.** The second is `FRAME-UI-E036 UI001 DuplicateComponentTag`, naming the tag and both components with their files: `component AppCard:` and `component Card:` with `tag = "app-card"` in one program fail with "two components have the tag <app-card>: AppCard … and Card …" (tested).

**There is no registry file.** A component's tag comes from the component itself; a `tags:` block is `FRAME-UI-E046`, whose message says to use the name or a `tag` setting.

---

## 19. Live Streaming Elements (`cl-stream`)

**`cl-stream` connects any element to a Server-Sent Events endpoint.** The attribute is rendered on the server with its value interpolated; the browser runtime reads the stream while the element is in the document.

```html
<div class="generation-log" cl-stream="/api/generate/{jobId}">
    Loading...
</div>
```

How it works (plugin and loader source; browser runtime tested with the loader test script):

- In an `.html` page, a component's `html:` and a function's `html:` block the plugin replaces the attribute with `data-cl-stream='<url>'` (a component gives `data-cl-stream='/api/feed/u1'`). The runtime connects every `[data-cl-stream]` element, including those in islands hydrated later or added by navigation.
- An unnamed event (`data:` only, frame.server `stream.emit`) replaces the element's content, made safe ([Security §12.3](security.md#123-content-security-policy)).
- A named event (`event: <name>`, frame.server `stream.emitEvent`) is dispatched on the element as a bubbling `CustomEvent` whose `detail` is the data. A name without a hyphen gets the prefix `cl-stream-` (`progress` → `cl-stream-progress`); a name with a hyphen is used as is.
- frame.server's `stream.close()` sends the event `cl-close` before it ends the stream; the runtime then closes the stream and does not reconnect.
- When the connection drops, or the server handler returns without `close()`, the runtime reconnects after the server's `retry:` value (`stream.retry(ms)`) or 3 seconds, sending `Last-Event-ID` with the last id it saw.
- An answer that is not `200` with `text/event-stream` ends the stream and logs `[ui] cl-stream "<url>" ended: ...` to the console.
- The stream is closed when the element leaves the document (a component unmounts, navigation replaces it).
- The runtime reads the stream with `fetch` (same-origin credentials), not `EventSource`.

---

## 30. Error Boundaries

**An error boundary catches a runtime error in a hydrated component and shows the component's fallback instead of breaking the page.**

### 30.1 Declaring a Boundary

**Any element with `cl-boundary` is the boundary for the components inside it.** The plugin renders the attribute as `data-cl-boundary='true'` in pages, components and `html:` blocks.

```html
<section cl-boundary>
    <user-widget></user-widget>
</section>
```

- A runtime error in a hydrated component (mount, event handler, timer or callback, render) is caught by the nearest `cl-boundary` element around the component.
- Without one, the component's own element is its boundary.
- The boundary's content is set aside (the component is kept, not unmounted) and the component's fallback is shown in its place. A component without a `fallback:` section shows no fallback; the boundary still gets `cl-error` and the error is logged.
- An error thrown by `start:` belongs to no single component: every component fallback on the page is shown, each in its boundary.

### 30.2 Component Fallback Section

**A component declares its fallback UI in a `fallback:` section holding an `html:` block.** Handlers in the fallback run on the failed component's instance.

```clean
component UserWidget:
	client = "on"

	state:
		integer tries = 0
		string name = ""

	functions:
		void retry()
			reset state

	html:
		<div>
			<h2>Tries: {tries}</h2>
		</div>

	fallback:
		html:
			<div>
				<p>Could not load user information.</p>
				<button onclick="retry">Try again</button>
			</div>
```

- The fallback markup is exported as `<n>_fallback()` (`n` = the tag without hyphens) for the runtime, and is also stored in the `data-fallback` attribute of the component's wrapper when it renders.
- **Recovery:** after each of the failed component's handlers runs, the runtime renders the component again. When the render succeeds, the saved content comes back with the new render and `cl-error` is removed. When it fails again, the fallback stays.

**`reset state` in a component's function resets the component's own `state:` fields to their declared starting values.** `reset <field>` resets one field. A field without a written value gets its type's zero value (`none` for `any` and optional types). The file's own `state:` is not touched.

- `FRAME-UI-E061`: a field has no starting value to return to (a type with no zero value and no written value, e.g. `pairs<string, string> tags`).
- `FRAME-UI-E062`: `reset state` in a component that declares no `state:` fields.

### 30.3 CSS Class

**When the fallback is shown, the `cl-error` class is added to the boundary element; it is removed when the component recovers** (loader source).

```css
.cl-error {
    border: 1px solid #f00;
    padding: 1rem;
    background: #fff5f5;
}
```

### 30.4 Error Logging

**Caught errors are logged to the browser console as:**

```text
[ui] Error boundary caught in <ComponentName>: <error message>
```

followed by the stack trace, one frame per line.
