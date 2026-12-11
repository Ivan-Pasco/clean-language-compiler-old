# UI — Browser APIs

**Status:** Old toolchain (compiler 0.33.198, plugin frame.ui 3.3.7, clean-server 1.9.129)
**Mirrors:** new specs components/framework/libraries/ui/browser-apis.md (working specs copied 2026-12-04)
**Audience:** application developers writing client-side `frame.ui` code.
**Scope:** the browser-side functions of `frame.ui` — DOM queries and changes, timers, iframe messaging, browser storage, downloads, clipboard, observers, toasts and client-side navigation.

All examples on this page compile with `~/.cleen/bin/cln compile --target browser` (tested). Browser behavior is read from `runtime/loader.js` and was not run.

## 16. DOM Query Functions

**These functions read and change the live DOM inside client-side handlers.**

- Each is a bridge function declared in `frame.ui`'s `plugin.toml` and implemented in `loader.js`.
- They are browser-only: a call reached from server code is a compile error ([Architecture §31.3](architecture.md#313-one-world-per-build)).

### 16.1 Bounding Box

**`ui.getBounds` and `ui.getOffsetBounds` return the element's box as a `BoundsResult`.**

```clean
functions:
	void measure()
		BoundsResult box = ui.getBounds("#my-panel")
		number area = box.width * box.height
```

| `BoundsResult` field | Type | Meaning |
|---|---|---|
| `x`, `y` | `number` | Position of the element's box |
| `width`, `height` | `number` | Size of the element's box |
| `top`, `left` | `number` | Same as `y` and `x` |
| `right`, `bottom` | `number` | `x + width` and `y + height` |

`ui.getBounds` measures against the viewport. `ui.getOffsetBounds` measures against the element's offset parent (`offsetLeft`, `offsetTop`, `offsetWidth`, `offsetHeight`).

### 16.2 Scroll Position

**`ui.getScroll` returns a `ScrollResult` (`scrollX`, `scrollY`, both `number`); `ui.setScroll(selector, x, y)` takes two `number`s and returns nothing.**

```clean
functions:
	void scrollDown()
		ScrollResult scroll = ui.getScroll("#content-area")
		ui.setScroll("#content-area", 0.0, scroll.scrollY + 500.0)
```

### 16.3 Query and Attributes

**`ui.queryAll` returns a `list<string>`: one `"#<id>"` per match, in document order, and `""` for a match without an id.** A selector that matches nothing gives an empty list.

```clean
functions:
	void markCards()
		list<string> items = ui.queryAll(".card")
		iterate id in items
			if id != ""
				ui.addClass(id, "seen")
		string href = ui.getAttr("a.active", "href")
		string color = ui.getComputedStyle("#header", "background-color")
```

`ui.getAttr` gives `""` when the element has no such attribute.

### 16.4 Usage: Selection Overlay

**The clicked element's id comes from the handler's `Event` parameter** ([Events §6.8](events.md#68-reading-the-event)).

```clean
functions:
	void selectElement(Event e)
		string id = e.targetId
		BoundsResult box = ui.getBounds("#" + id)
		ui.setStyle("#overlay", "top", box.top.toString() + "px")
		ui.setStyle("#overlay", "left", box.left.toString() + "px")
```

### 16.5 Changing Elements

**These functions change the first element that matches a CSS selector. They return nothing.** Write the call as a statement; using its result (`integer s = ui.addClass(...)`) is a compile error ("returns nothing (void)").

| Signature | What it does |
|---|---|
| `void ui.updateElement(string selector, string html)` | Replaces the element's content with `html` |
| `void ui.patch(string selector, string html)` | Like `updateElement`, but updates the content in place, keeping focus and input state ([§18](architecture.md#18-incremental-dom-patching)) |
| `void ui.addClass(string selector, string className)` | Adds a class |
| `void ui.removeClass(string selector, string className)` | Removes a class |
| `void ui.toggleClass(string selector, string className)` | Adds the class if missing, removes it if present |
| `void ui.setAttr(string selector, string name, string value)` | Sets an attribute |
| `void ui.removeAttr(string selector, string name)` | Removes an attribute |
| `void ui.setStyle(string selector, string property, string value)` | Sets one CSS property |

```clean
functions:
	void saved()
		ui.updateElement("#status", "Saved!")
		ui.toggleClass("#menu", "open")
		ui.setStyle("#bar", "width", "40%")
		ui.setAttr("#next", "href", "/page/2")
		ui.removeAttr("#submit", "disabled")
```

**Errors.** A call that fails raises an error with the text `<function>: <case>: <detail>`, for example `ui.addClass: no-match: no element matches "#menu"`. `onError` catches it:

```clean
functions:
	void openMenu()
		ui.addClass("#menu", "open") onError print("no menu on this page")
```

| Case | When |
|---|---|
| `invalid-selector` | The selector is not valid CSS |
| `no-match` | No element matches the selector |
| `wrong-element` | The element is not the kind the function needs (an input for `ui.setInput`, an iframe for `ui.iframeSend`, ...) |
| `forbidden-attribute` | `ui.setAttr` with an event attribute (`onclick`, ...) |
| `unsafe-url` | `ui.setAttr` with a `javascript:`, `vbscript:` or non-image `data:` URL in a URL attribute (`href`, `src`, `action`, ...) |
| `invalid-argument` | An empty attribute name, a negative timer delay, an interval under 1 ms, an observer threshold outside 0.0–1.0 |

Every function that takes a selector raises `invalid-selector` for a selector that is not CSS. Most also raise `no-match`; `ui.queryAll`, `ui.onEvent` (later elements count) and `ui.filterByText` do not. `ui.focus`, `ui.blur`, `ui.setCssVarOn`, `ui.focusTrap`, the observers and a `ui.shortcut` scope are checked the same way. In a server build the stubs answer `0` or `""`, so nothing is raised and reads give empty values.

**Inserted HTML is made safe.** `ui.updateElement` and `ui.patch` parse the markup in an inert document first: an `on*` attribute stays only when its value is a bare handler name (`onclick="save"`, the delegation marker), `javascript:`, `vbscript:` and non-image `data:` URLs are dropped, and inserted `<script>` elements are removed, so they never run. Component renders, navigation, `cl-stream` content and fallbacks are cleaned the same way ([Security §12.3](security.md#123-content-security-policy)).

**`ui.filterByText(selector, nameAttr, descAttr, query)` shows the matches whose `nameAttr` or `descAttr` attribute contains `query` (ignoring case) and hides the others with the `hidden` attribute.** An empty query shows them all. It returns nothing.

```clean
functions:
	void search(InputEvent e)
		ui.filterByText(".card", "data-name", "data-desc", e.value default "")
```

**Removed functions.** These names are compile errors (`FUNC001`) that name the form to write:

| Removed | Write instead |
|---|---|
| `ui.updateAttr(selector, attr, value)` | `ui.setAttr(selector, name, value)`; `ui.removeAttr(selector, name)` removes one |
| `ui.queryAddClass(selector, className)` | iterate `ui.queryAll(selector)` and call `ui.addClass(id, className)` for each |
| `ui.queryRemoveClass(selector, className)` | iterate `ui.queryAll(selector)` and call `ui.removeClass(id, className)` for each |
| `ui.filterByAttr(selector, attr, value)` | iterate `ui.queryAll(selector)`; show or hide each element with `ui.getAttr` and `ui.setAttr` / `ui.removeAttr` of `hidden` |
| `ui.observeVisible(selector, className)` | `ui.intersectObserve(selector, handler, threshold)` with `ui.addClass` in the handler |
| `ui.getSelection(selector)` | no replacement; read the field with `ui.inputValue(selector)` |
| `ui.insertAtCursor(selector, before, after)` | no replacement; build the text and set it with `ui.setInput(selector, value)` |
| `ui.textDiff(selectorA, selectorB, selectorOut)` | no replacement; compute the difference in Clean and show it with `ui.updateElement` |
| `ui.setState(id, json)`, `ui.getState(id)` | component `state:` fields, or `storage.session.set` / `storage.session.get` |

### 16.6 Timers

**A timer calls a named function later, once or repeatedly.** The handler is a string naming a function.

| Signature | What it does |
|---|---|
| `integer ui.setTimeout(string handler, integer delayMs)` | Calls `handler` once, after `delayMs` milliseconds; returns the timer's id |
| `integer ui.setInterval(string handler, integer periodMs)` | Calls `handler` every `periodMs` milliseconds; returns the timer's id |
| `void ui.clearTimeout(integer id)` | Cancels a timer started with `setTimeout` |
| `void ui.clearInterval(integer id)` | Stops a timer started with `setInterval` |

```clean
functions:
	void startTimers()
		integer once = ui.setTimeout("clearStatus", 2000)
		integer tick = ui.setInterval("refresh", 1000)
		ui.clearInterval(tick)

	void clearStatus()
		ui.updateElement("#status", "")

	void refresh()
		print("tick")
```

- Ids start at 1. Clearing an id that has already run or does not exist does nothing.
- A negative delay, or a period under 1 ms, raises `invalid-argument`.
- A timer started by a component's code runs its handler on the same component instance.

> **Decided:** delays and periods are `integer` milliseconds, not `duration` values; durations are not ported to the old toolchain (batch 1 group 3, UI-60).

---

## 17. iframe Communication Bridge

**A page can exchange `postMessage` messages with an `<iframe>` it embeds.**

### 17.1 `cl-preview` Directive

**`cl-preview` on an `<iframe>` in a page adds `data-cl-preview='true'`; the loader then injects a click-interceptor script into the iframe** that posts `designer-select` messages to the parent. In a component's `html:` block the marker is not added (plugin source).

```html
<iframe id="preview-frame" cl-preview srcdoc="{previewHtml}"></iframe>
```

### 17.2 Receiving Messages

**`ui.iframeOnMessage(handler, origins)` names the function that receives messages and lists the exact origins allowed to send them.** `origins` is a `list<string>`. The handler gets `(origin, message)`. The call returns nothing.

```clean
functions:
	void onMount()
		ui.iframeOnMessage("onPreviewMessage", ["https://preview.example.com", "null"])

	void onPreviewMessage(string origin, string message)
		ui.updateElement("#status", message)
```

- Messages from origins not in the list are ignored.
- A `srcdoc` iframe has an opaque origin: its messages arrive only when the list holds `"null"`.
- An empty list, `""` or `"*"` raises `invalid-origin`. The one-argument form is a compile error.

### 17.3 Sending Messages

**`ui.iframeSend(selector, message, origin)` posts to the iframe, delivered only if the iframe's page has that exact origin.** It returns nothing.

```clean
functions:
	void sendHello()
		ui.iframeSend("#preview-frame", "hello", "https://preview.example.com")
```

- `origin` is required. `"*"` or `""` raises `invalid-origin` and nothing is sent.
- A selector that matches nothing raises `no-match`; an element that is not an `<iframe>` raises `wrong-element`.
- There is no function that runs a script inside an iframe (JavaScript is never part of a Clean app).
- `ui.iframeGetBounds(iframeSelector, innerSelector)` is removed (compile error). The iframe reads its own positions and answers a `ui.iframeSend` message.

---

## 24. Browser Storage

**`storage.local.*` persists between sessions; `storage.session.*` is cleared when the tab closes.**

| Function | Description |
|---|---|
| `string? storage.local.get(string key)` | Read a value; `none` when not set |
| `void storage.local.set(string key, string value)` | Write a value |
| `boolean storage.local.remove(string key)` | Delete a key; `true` when it existed |
| `void storage.local.clear()` | Delete all of this application's keys |
| `storage.session.get/set/remove/clear` | Same, session-scoped |

**The runtime stores every key under the prefix `clean:`.** So keys need no application prefix, and `clear` deletes only `clean:` keys, never other keys of the origin. A value stored before under a key without the prefix is not found.

**When storage is disabled or full, the call raises an error.** Disabled storage (private mode, blocked site data) gives the case `unavailable`; a full quota gives `quota-exceeded` (`storage.local.set: quota-exceeded: browser storage is full`).

```clean
functions:
	void loadPrefs()
		string? stored = storage.local.get("theme") onError none
		string theme = "light"
		if stored isnt none
			theme = stored
		ui.setAttr("html", "data-theme", theme)

	void savePrefs()
		storage.local.set("theme", "dark")
```

---

## 25. File Download Trigger

**Two client-side functions trigger a download:**

- `ui.downloadText(filename, content, mimeType)` — builds a Blob and saves it.
- `ui.downloadUrl(url, filename)` — downloads a URL.

```clean
functions:
	void exportCsv()
		ui.downloadText("export.csv", "a,b\n1,2", "text/csv")
```

Serving a generated file from an endpoint uses frame.server's `res.download(filename)`.

---

## 26. Clipboard API

**`ui.clipboardWrite` and `ui.clipboardRead` report the outcome through named callbacks.** Pass `""` to ignore an outcome. Both return nothing.

| Signature | Description |
|---|---|
| `ui.clipboardWrite(text, onSuccess, onError)` | Write text; calls `onSuccess()` or `onError(reason)` |
| `ui.clipboardRead(onSuccess, onError)` | Read text; calls `onSuccess(text)` or `onError(reason)` |

`reason` is one fixed case: `permission-denied`, `needs-user-gesture` (the call did not follow a click or key press) or `not-supported` (no clipboard in this browser).

```clean
functions:
	void copyApiKey()
		ui.clipboardWrite("sk-123", "onCopied", "onFailed")

	void onCopied()
		ui.updateElement("#copy-label", "Copied!")

	void onFailed(string reason)
		if reason == "needs-user-gesture"
			ui.updateElement("#copy-label", "Click to copy")
		else
			ui.updateElement("#copy-label", "Copy failed")
```

`ui.clipboardWriteRaw(text)` is removed (compile error); write `ui.clipboardWrite(text, "", "")`.

---

## 27. Resize and Intersection Observers

**Observers call a named function when an element's size or visibility changes.** The handler receives JSON text.

| Signature | Description |
|---|---|
| `integer ui.resizeObserve(selector, handler)` | Observe size changes |
| `ui.resizeUnobserve(id)` | Stop observing |
| `integer ui.intersectObserve(selector, handler, threshold)` | Observe visibility; `threshold` is a `number` 0.0–1.0 |
| `ui.intersectUnobserve(id)` | Stop observing |

`ResizeEntry` JSON: `{"width": number, "height": number, "selector": string}`. `IntersectionEntry` JSON: `{"selector": string, "ratio": number, "isVisible": boolean}` (old prose spec).

```clean
functions:
	void watchValue()
		integer id = ui.intersectObserve("#img", "onVisible", 0.1)

	void onVisible(string entry)
		any data = json.textToData(entry)
```

Same as new. An observer registered from a component's `onMount()` runs its handler on the same element's instance, and `onUnmount()` runs when the element is removed.

---

## 28. Toast Notification System

**Toasts need no setup.** The loader creates `#toast-container` on first use and styles toasts from the page's CSS variables. Text is set as plain text.

| Signature | Description |
|---|---|
| `integer toast.success(text)` | Success toast, 4 s, bottom-right |
| `integer toast.error(text)` | Error toast, 4 s, bottom-right |
| `integer toast.warning(text)` | Warning toast, 4 s, bottom-right |
| `integer toast.info(text)` | Info toast, 4 s, bottom-right |
| `integer toast.show(text, variant, durationMs = 4000, position = "bottom-right")` | Full control |
| `toast.dismiss(id)` | Remove one toast |
| `toast.dismissAll()` | Remove all toasts |

**The shortcuts take only the text** (tested in the browser runtime test `test_loader_runtime.mjs`). `toast.show` needs a variant; duration and position are optional. Durations are `integer` milliseconds, `0` = stays until dismissed. Variants: `"success"`, `"error"`, `"warning"`, `"info"`. Positions: `"top-right"`, `"top-center"`, `"top-left"`, `"bottom-right"` (default), `"bottom-center"`, `"bottom-left"`. An unknown variant or position is an error raised by the browser runtime (`toast: unknown variant "loud"; use one of success, error, warning, info`); no toast is shown. There is no application-wide default setting (the old `ui: toast:` block was removed with `ui:`).

```clean
functions:
	void notify()
		integer id = toast.show("Link copied", "success", 2000, "bottom-center")
		integer saved = toast.success("Saved")
```

> **Not ported (class D):** application-wide toast defaults in `host.toml [browser]`; the old toolchain has no host configuration file and the defaults are fixed (gap UI-64).

---

## 29. Client-Side Navigation

**The loader includes a client-side router that intercepts link clicks** (loader source; not run).

### 29.1 Link Interception

**A click on an `<a href>` is intercepted when** it is a primary-button click with no modifier key that no handler has already taken, the link has no `target` or `target="_self"`, no `download` and no `data-reload`, the `href` is not `#…`, `mailto:` or `tel:`, it points to the same origin, and its last path segment is not a file name with an extension other than `.html` / `.htm`. The router then fetches the page with `X-Clean-Navigate: 1` and swaps the content of `<main>` (or `#app`); a non-HTML answer falls back to a full navigation.

**To opt out on one link, add `data-reload`:**

```html
<a href="/full-reload-page" data-reload>Force full reload</a>
```

`cl-external` is no longer read: a link with it is intercepted like any other.

### 29.2 Programmatic Navigation

**Code can navigate and move through history directly.**

```clean
functions:
	void go()
		ui.navigate("/dashboard")
		ui.historyPush("/checkout/step-2", "Checkout — Step 2")
		ui.historyReplace("/login", "Sign In")
		ui.historyBack()
		ui.historyForward()
		string path = ui.currentPath()
```

`ui.currentPath()` gives the path and the query string. These names are removed (compile errors):

| Removed | Write instead |
|---|---|
| `ui.locationHref(url)` | `ui.navigate(path)` for a page of this site; a link (`<a href>`, with `data-reload` for a full load) for another site |
| `ui.locationPath()` | `ui.currentPath()` (it includes the query string) |
| `ui.locationQuery(param)` | read the parameter on the server (the page companion's `load(request)`, `request.query`) and pass it to the page |

### 29.3 View Transition Animations

**`cl-transition="name"` gives an element a `view-transition-name`.** The plugin renders it as `data-cl-transition='name'`, and the runtime sets the element's `view-transition-name` to the value. When the browser has the View Transitions API, each navigation swap runs inside `document.startViewTransition`, so elements with the same name in the old and new page morph; otherwise the content is swapped without animation.

```html
<img src="/hero.jpg" cl-transition="hero-image">
```

### 29.4 Server-Side Handling

**A server handler can detect a soft navigation by the `X-Clean-Navigate: 1` header** (frame.server; see its mirror).
