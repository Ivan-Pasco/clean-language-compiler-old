# UI — Events

**Status:** Old toolchain (compiler 0.33.198, plugin frame.ui 3.3.7, clean-server 1.9.129)
**Mirrors:** new specs components/framework/libraries/ui/events.md (working specs copied 2026-12-04)
**Audience:** Application developers building pages and components.
**Scope:** Event attributes, handlers, reading the event, modifiers, context menus and shortcuts.

## 6. Event Handling

### 6.1 Event Attributes

**An event attribute names the Clean function to run.**

```html
<button onclick="saveUser">Save</button>
<input oninput="updateSearch" type="text">
<form onsubmit="handleSubmit">
    ...
</form>
```

On the server the attribute is rendered as written (tested: `onclick="retry"`). The browser runtime finds the element by delegation and calls the exported function with that name (loader source; runtime test `test_event_dispatch.mjs`).

### 6.2 Event Handlers (Clean)

**A handler is a function of the component or page.** It reads its event through one typed parameter, or takes none.

```clean
component UserForm:
	client = "on"

	state:
		string name = ""

	functions:
		void updateName(InputEvent e)
			name = e.value default ""

		void saveUser()
			ui.updateElement("#status", "Saved " + name)

	html:
		<form onsubmit.prevent="saveUser">
			<input oninput="updateName">
			<p id="status"></p>
		</form>
```

`saveUser` needs nothing from the event, so it has no parameter; `updateName` reads the input's value from its `InputEvent`. The event types are in §6.8. A component's handlers are checked when it is built: a handler name that is no function of the component is `FRAME-UI-E053`, a parameter of another type `FRAME-UI-E054` (§6.8).

### 6.3 Event Modifiers

**A modifier is a suffix after the event name:** `onsubmit.prevent`. Several may follow each other; the plugin emits one `data-on-<event>-<modifier>` marker per modifier for the runtime (plugin source).

| Modifier | Effect |
|---|---|
| `.prevent` | Prevents the browser's default action |
| `.stop` | Stops propagation |
| `.once` | Runs the handler once only |
| `.enter`, `.escape`, `.space` | Run only for that key |
| `.passive` | Performance hint for `onwheel` |
| `.left`, `.right` | Run only for that pointer button |

```html
<form onsubmit.prevent="handleSubmit">
<button onclick.stop="handleClick">
<button onclick.once="initialize">
<input onkeydown.enter="submitForm">
<input onkeydown.escape="cancelEdit">
<div onwheel.passive="onZoom">
<div onpointerdown.left="startDraw">
```

> **Decided:** `.space` and `.right` are kept next to `.enter` and `.left` (decision UI-41).

### 6.4 Standard Events

**The plugin recognizes these event attributes** (`plugin.toml [html] events`).

#### Mouse events
| Event | Description |
|-------|-------------|
| `onclick` | Click/tap |
| `onmouseover` | Mouse over element |
| `onmouseenter` | Mouse entered element |
| `onmouseleave` | Mouse left element |
| `onmousedown` | Mouse button pressed |
| `onmouseup` | Mouse button released |
| `onmousemove` | Mouse moved over element |

#### Form and input events
| Event | Description |
|-------|-------------|
| `oninput` | Input value change |
| `onchange` | Input blur with change |
| `onsubmit` | Form submission |

#### Keyboard events
| Event | Description |
|-------|-------------|
| `onkeydown` | Key pressed |
| `onkeyup` | Key released |
| `onkeypress` | Key press |

#### Focus events
| Event | Description |
|-------|-------------|
| `onfocus` | Element focused |
| `onblur` | Element lost focus |

**There is no `onerror` attribute.** `onerror` (with or without modifiers) is `FRAME-UI-E050` in pages, components and `html:` blocks; a runtime error in a component is caught by an error boundary ([Components §30](components.md#30-error-boundaries)).

### 6.5 Drag Events

**Drag events handle drag-and-drop.** The source element needs `draggable="true"`.

| Event | Fires on |
|-------|----------|
| `ondragstart` | Source element when drag begins |
| `ondragend` | Source element when drag ends |
| `ondragenter` | Drop target when the item enters |
| `ondragover` | Drop target while the item is over it |
| `ondragleave` | Drop target when the item leaves |
| `ondrop` | Drop target when the item is released |

**Drag data transfer:** `ui.setDragData(key, value)` stores text in the drag source's handler; the drop handler reads it from the `data` field of its `DropEvent`. `ui.getDragData` is removed (a call is a compile error naming `e.data["key"]`).

```clean
component DragCanvas:
	client = "on"

	functions:
		void startDrag(Event e)
			ui.setDragData("component-tag", e.targetId)

		void handleDrop(DropEvent e)
			string tag = e.data["component-tag"] default ""
			ui.updateElement(".canvas-drop", tag)

	html:
		<div class="palette-item" draggable="true" id="nav-bar" ondragstart="startDrag">nav-bar</div>
		<div class="canvas-drop" ondrop="handleDrop" ondragover.prevent=""></div>
```

### 6.6 Pointer Events

**Pointer events treat mouse, touch and stylus input alike.**

| Event | Description |
|-------|-------------|
| `onpointerdown` | Pointer pressed / touch began |
| `onpointermove` | Pointer moved |
| `onpointerup` | Pointer released / touch ended |
| `onpointercancel` | Browser cancelled the pointer |
| `onpointerenter` | Pointer entered the element |
| `onpointerleave` | Pointer left the element |

**A pointer handler takes a `PointerEvent`** with the position (`x`, `y` in the viewport, `offsetX`, `offsetY` in the element's box), `button`, `pressure`, `pointerType`, `pointerId` and the modifier keys (§6.8). The `onmouse…` events and `oncontextmenu` give a `PointerEvent` too.

```clean
component SketchPad:
	client = "on"

	state:
		number lastX = 0.0
		number lastY = 0.0

	functions:
		void draw(PointerEvent e)
			if e.pointerType == "pen"
				lastX = e.offsetX
				lastY = e.offsetY

	html:
		<div id="pad" onpointermove="draw"></div>
```

### 6.7 Wheel and Scroll Events

| Event | Description |
|-------|-------------|
| `onwheel` | Wheel scrolled on this element |
| `onscroll` | Element's content was scrolled |

**A wheel handler takes a `WheelEvent`** with `deltaX`, `deltaY`, `deltaMode` (`"pixel"`, `"line"` or `"page"`), the position and the modifier keys. An `onscroll` handler takes an `Event`. Use `.passive` on `onwheel` when the handler never needs `.prevent`.

```clean
component ZoomView:
	client = "on"

	state:
		number zoom = 1.0

	functions:
		void onZoom(WheelEvent e)
			if e.ctrl
				number step = 0.1
				if e.deltaY > 0.0
					step = -0.1
				zoom = zoom + step

	html:
		<div onwheel="onZoom">{zoom}</div>
```

### 6.8 Reading the Event

**A handler reads its event through one typed parameter.** It declares either no parameter, when it needs nothing from the event, or exactly one parameter of the event's type. The browser runtime builds the event value (exports `_ui_event_of_<Type>`) and passes it to a handler that has the parameter.

| Type | Events | Own fields |
|---|---|---|
| `Event` | every event not listed below (`onclick`, `onfocus`, `onblur`, `onsubmit`, `onscroll`, drag events other than `ondrop`) | — |
| `InputEvent` | `oninput`, `onchange` | `value`, `checked` |
| `KeyEvent` | `onkeydown`, `onkeyup`, `onkeypress` | `key`, `code`, `repeat`, `ctrl`, `alt`, `shift`, `meta` |
| `PointerEvent` | `onpointer…`, `onmouse…`, `oncontextmenu` | `x`, `y`, `offsetX`, `offsetY`, `button`, `pressure`, `pointerType`, `pointerId`, `ctrl`, `alt`, `shift`, `meta` |
| `WheelEvent` | `onwheel` | `deltaX`, `deltaY`, `deltaMode`, `x`, `y`, `ctrl`, `alt`, `shift`, `meta` |
| `DropEvent` | `ondrop` | `data` |
| `ShortcutEvent` | shortcuts registered with `ui.shortcut` (§21) | the `KeyEvent` fields, plus `keys` |

**Every event type has the common fields** `kind`, `targetId` and `dataset`.

| Field | Type | Meaning |
|---|---|---|
| `kind` | `string` | The event name without `on`, such as `"click"` or `"input"` |
| `targetId` | `string` | The `id` of the element the handler is attached to; `""` when it has none |
| `dataset` | `pairs<string, string>` | That element's `data-*` attributes, names without the `data-` prefix |
| `value` | `string?` | The control's value; `none` when the control has no value |
| `checked` | `boolean?` | For checkboxes and radio buttons; `none` otherwise |
| `key`, `code`, `repeat` | `string`, `string`, `boolean` | The key as the browser names it, the physical key, and whether it repeats |
| `x`, `y` | `number` | Position in the viewport, in CSS pixels |
| `offsetX`, `offsetY` | `number` | Position in the target element's box |
| `button` | `integer` | `0` primary, `1` auxiliary, `2` secondary; `-1` when no button changed |
| `pressure`, `pointerType`, `pointerId` | `number`, `string`, `integer` | Pointer pressure, `"mouse"` / `"touch"` / `"pen"`, and the pointer's id |
| `deltaX`, `deltaY`, `deltaMode` | `number`, `number`, `string` | Scroll amounts and their unit (`"pixel"`, `"line"`, `"page"`) |
| `ctrl`, `alt`, `shift`, `meta` | `boolean` | Whether that modifier key is held |
| `data` | `pairs<string, string>` | The drag data stored with `ui.setDragData` |
| `keys` | `string` | The shortcut's key combination, as registered |

**The pairing is checked when a component is built** (tested). For each event attribute in a component's template, and each string literal naming a handler in the component's `ui.onEvent`, `ui.shortcut` and `ui.setTimeout` calls:

- a name that is no function of the component is `FRAME-UI-E053` ("names `x`, which is no function of the component");
- a parameter of another type, or more than one parameter, is `FRAME-UI-E054 UI002 HandlerEventTypeMismatch`, which names the allowed forms (`void typed()` or `void typed(InputEvent e)`); a timer handler takes no parameter.

**The `ui.event*` accessors are removed.** `ui.eventValue()`, `ui.eventAttr(name)`, `ui.eventClosestAttr(selector, name)` and `ui.eventType()` are compile errors naming the field to read instead (`e.value`, `e.dataset["name"]` / `e.targetId`, `e.kind`).

**Attaching a handler from code.** `ui.onEvent(selector, event, handler)` attaches `handler` (a string naming a function) to every element matching the selector, now or later.

```clean
libraries: ui

start:
	ui.onEvent(".search-input", "input", "search")

functions:
	void search(InputEvent e)
		string query = e.value default ""
		ui.filterByText(".card", "data-name", "data-desc", query)
```

#### Client-Side Code Pattern

A page or component registers its handlers in `start:` (or `onMount()`) and defines them in `functions:`. See [Architecture §14.2](architecture.md#142-loader-script) for a full example.

**Handler names are checked at build time.** Every string literal passed as a handler name to `ui.onEvent`, `ui.setTimeout`, `ui.setInterval`, `ui.shortcut`, `ui.clipboardWrite`, `ui.clipboardRead`, `ui.resizeObserve`, `ui.intersectObserve` or `ui.iframeOnMessage` must name a function of the program or a method of a class; anything else is a compile error, `SEM002 "tik" names no function of the program: a handler name is the name of a function` (tested). A handler name held in a variable is not checked. Two components that declare a handler of the same name are `FRAME-UI-E016`, because the runtime reaches a handler by its export name.

---

## 20. Context Menu Event (`oncontextmenu`)

**`oncontextmenu` fires on right-click or long-press.** Add `.prevent` to suppress the browser's own menu. **The handler receives a `PointerEvent`** (§6.8): `x` and `y` give the pointer position, and `targetId` the element.

```clean
component FileTree:
	client = "on"

	state:
		string menuFor = ""
		number menuX = 0.0
		number menuY = 0.0

	functions:
		void showMenu(PointerEvent e)
			menuFor = e.targetId
			menuX = e.x
			menuY = e.y

	html:
		<div id="tree" oncontextmenu.prevent="showMenu">
			<p>{menuFor}</p>
		</div>
```

---

## 21. Global Keyboard Shortcuts

**`ui.shortcut` registers an application-level shortcut.**

| Signature | Does |
|---|---|
| `integer ui.shortcut(keys, handler, scope)` | Registers the shortcut; returns an id |
| `ui.removeShortcut(id)` | Removes one |
| `ui.clearShortcuts()` | Removes all |

**`keys`** is the combination, such as `"mod+s"` (`mod` is ctrl on Windows/Linux, cmd on macOS). **`handler`** is a string naming the handler function, checked at build time (§6.8). **`scope`** is `"global"` or a CSS selector (focus inside it); a scope that is not valid CSS raises `invalid-selector`. `"focused"` is in the old prose spec but not verified.

**The handler receives a `ShortcutEvent`** (§6.8): the `KeyEvent` fields of the key press, plus `keys`, the combination as registered. It may also take no parameter.

```clean
component AppShell:
	client = "on"

	state:
		integer saveId = 0
		integer deleteId = 0
		string status = ""

	functions:
		void onMount()
			saveId = ui.shortcut("mod+s", "save", "global")
			deleteId = ui.shortcut("delete", "deleteSelected", "#canvas")

		void onUnmount()
			ui.removeShortcut(saveId)
			ui.removeShortcut(deleteId)

		void save(ShortcutEvent e)
			status = "Saved with " + e.keys

		void deleteSelected()
			status = "Deleted"

	html:
		<div id="canvas"><p>{status}</p></div>
```

A list literal holding a call inside a component method (`shortcuts = [ui.shortcut(...)]`, even `[one()]`) fails to expand (`SYN001` in the plugin) — old bug, so the ids are kept one by one here.

**A component's shortcuts end with it.** When an element unmounts, the runtime runs its `onUnmount()` and then removes the shortcuts its instance registered and did not remove (tested in `test_loader_runtime.mjs`). Removing them in `onUnmount()` with `ui.removeShortcut(id)`, as above, is still fine.
