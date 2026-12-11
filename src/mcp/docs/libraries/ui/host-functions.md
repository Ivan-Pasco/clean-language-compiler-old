# UI — Host Interfaces

**Status:** Old toolchain (compiler 0.33.198, plugin frame.ui 3.3.7, clean-server 1.9.129)
**Mirrors:** new specs components/framework/libraries/ui/host-functions.md (working specs copied 2026-12-04)
**Audience:** host implementers and maintainers of the `frame.ui` plugin.
**Scope:** how each browser-side `ui`, `storage` and `toast` function reaches the host, and how server-side rendering reaches clean-server.

## 32. Host Interface Reference

**In the old toolchain every `ui.*`, `storage.*` and `toast.*` call reaches a bridge function, directly or through a helper.** `frame.ui`'s `plugin.toml` declares each language function with its `params` and `returns`, and either the bridge it calls directly (`maps_to`) or a helper the plugin emits into the module (`maps_to_helper`, from `emit_ui_api_helpers` in `src/main.cln`). The `[bridge]` table declares the imports (name, parameter types, return type, `hosts`). Convention: `ui.toggleClass` → helper `__ui_toggleClass` → bridge `_ui_toggle_class`; `storage.local.get` → `__storage_local_get` → `_storage_local_get`; `toast.show` → `_ui_toast` (direct).

- The browser host is `runtime/loader.js`, which implements every browser bridge as a WASM import.
- clean-server implements the server bridges and stubs the browser-only ones (`0` or `""`).
- Strings cross as `(ptr, len)` pairs.

> **Not ported (class D):** the browser half lowering onto the `browser` world interfaces (`dom`, `nav`, `storage`, `toast`) of the Browser Interface instead of declaring bridge functions (gap UI-68).

**Selectors and failures.** Each bridge resolves the selector itself with `document.querySelector` or `querySelectorAll` and answers with a status the helper turns into a Clean error (`<function>: <case>: <detail>`, caught with `onError`):

- An integer bridge answers `0` or more when done (a value or an id) and a negative case otherwise: `-1` `invalid-selector`, `-2` `no-match`, `-3` `wrong-element`, `-4` `forbidden-attribute`, `-5` `unsafe-url`, `-6` `invalid-argument`, `-7` `unavailable`, `-8` `quota-exceeded`.
- A string bridge answers `"=" + value`, `"!" + case`, or `"-"` for "not set" (storage `get`).
- Some checks happen in the helper before the bridge runs: an empty attribute name, a negative delay, an `"*"` origin (`invalid-origin`).
- The server stubs answer `0` or `""`, which the helpers read as success or an empty value.

See [Browser APIs §16.5](browser-apis.md#165-changing-elements) for which functions raise which case.

**Handlers.** Event, timer, observer, shortcut, clipboard and message handlers are passed as function-name strings. The loader calls `instance.exports[name]` when the event fires.

**Integer ids.** Timers, observers, shortcuts, focus traps and toasts return integer ids kept by the loader.

### DOM Manipulation

| Clean surface | Bridge |
|---|---|
| `ui.updateElement(selector, html)` | `_ui_update_element` (markup made safe; status) |
| `ui.patch(selector, html)` | `_ui_patch` (markup made safe; status) |
| `ui.addClass`, `ui.removeClass`, `ui.toggleClass` | `_ui_add_class`, `_ui_remove_class`, `_ui_toggle_class` (status) |
| `ui.setAttr(selector, name, value)` | `_ui_update_attr` (status; `on*` names and unsafe URLs refused) |
| `ui.removeAttr(selector, name)` | `_ui_update_attr` with the name `"-" + name` (status) |
| `ui.setStyle` | `_ui_set_style` (status) |
| `ui.filterByText(selector, nameAttr, descAttr, query)` | `_ui_filter_by_text` (status; the `hidden` attribute) |

### Events

| Clean surface | Bridge |
|---|---|
| `on<event>` attributes, `ui.onEvent(selector, event, handler)` | `_ui_on_event` (document-level delegation; status, `invalid-selector` only) |
| a handler's event parameter (`Event`, `InputEvent`, ...) | no bridge: the loader builds the value with the module's export `_ui_event_of_<Type>(json)` and passes it to the handler |
| `ui.setDragData` | `_ui_set_drag_data` (the drop handler reads the data from `DropEvent.data`) |

### Query and Layout

| Clean surface | Bridge |
|---|---|
| `ui.queryAll(selector)` → `list<string>` | `_ui_query_all` (`"="`, then `"\n#id"` or `"\n"` per match; the helper splits it) |
| `ui.getText`, `ui.getAttr`, `ui.getComputedStyle` | `_ui_get_text`, `_ui_get_attr`, `_ui_get_computed_style` (text) |
| `ui.getBounds`, `ui.getOffsetBounds` → `BoundsResult` | `_ui_get_bounds`, `_ui_get_offset_bounds` (`"=x,y,width,height"`; the helper fills the record) |
| `ui.getScroll` → `ScrollResult`, `ui.setScroll` | `_ui_get_scroll` (`"=scrollX,scrollY"`), `_ui_set_scroll` (status) |

### Focus

| Clean surface | Bridge |
|---|---|
| `ui.focus`, `ui.blur` | `_ui_query_all` (selector check), then `_ui_focus`, `_ui_blur` |
| `ui.getFocus` | `_ui_get_focus` (`"#id"` or `""`) |
| `ui.focusTrap`, `ui.focusTrapRelease` | `_ui_focus_trap` (id or status), `_ui_focus_trap_release` |

### CSS Variables

| Clean surface | Bridge |
|---|---|
| `ui.setCssVar`, `ui.getCssVar` | `_ui_set_css_var`, `_ui_get_css_var` |
| `ui.setCssVarOn` | `_ui_query_all` (selector check), then `_ui_set_css_var_on` |
| `ui.applyCssVars(tokensJson)` | `_ui_apply_css_vars` |

### Navigation

| Clean surface | Bridge |
|---|---|
| Link interception | loader `initNavigation` (no bridge) |
| `ui.navigate(path)` | `_ui_navigate` |
| `ui.historyPush`, `ui.historyReplace` | `_ui_history_push`, `_ui_history_replace` |
| `ui.historyBack`, `ui.historyForward` | `_ui_history_back`, `_ui_history_forward` |
| `ui.currentPath()` | `_ui_current_path` |

### Timers

| Clean surface | Bridge |
|---|---|
| `ui.setTimeout(handler, delayMs)` | `_ui_set_timeout(handler, delayMs)` (browser `setTimeout`; returns the id, from 1) |
| `ui.setInterval(handler, periodMs)` | `_ui_set_timeout(handler, -periodMs)` (a negative delay repeats: browser `setInterval`) |
| `ui.clearTimeout(id)`, `ui.clearInterval(id)` | `_ui_set_timeout("", id)` (an empty handler cancels timer `id`) |

The helpers raise `invalid-argument` for a negative delay or a period under 1 ms before calling the bridge.

> **Decided:** the old library uses the browser's timers with `integer` milliseconds; durations are not ported (batch 1 group 3, UI-60).

### Keyboard Shortcuts

| Clean surface | Bridge |
|---|---|
| `ui.shortcut(keys, handler, scope)` | `_ui_shortcut_register` (id, or `invalid-selector` for a scope that is not CSS) |
| `ui.removeShortcut(id)`, `ui.clearShortcuts()` | `_ui_shortcut_remove`, `_ui_shortcut_clear` |

### Browser Storage

| Clean surface | Bridge |
|---|---|
| `storage.local.get/set/remove/clear` | `_storage_local_get`, `_set`, `_remove`, `_clear` |
| `storage.session.get/set/remove/clear` | `_storage_session_get`, `_set`, `_remove`, `_clear` |

Keys are stored under `clean:`; `_clear` removes only those keys. `get` answers `"=" + value`, `"-"` when not set (the helper gives `none`) or `"!" + case`. `set`, `remove` and `clear` answer nothing: a failure is kept and reported by the `get` the helper calls right after (`unavailable`, `quota-exceeded`). `remove` returns whether that `get` found the key.

### Clipboard and Download

| Clean surface | Bridge |
|---|---|
| `ui.clipboardWrite`, `ui.clipboardRead` | `_ui_clipboard_write_cb`, `_ui_clipboard_read_cb` (`onError` gets `permission-denied`, `needs-user-gesture` or `not-supported`) |
| `ui.downloadText`, `ui.downloadUrl` | `_ui_download_text`, `_ui_download_url` |

### Observers

| Clean surface | Bridge |
|---|---|
| `ui.resizeObserve`, `ui.resizeUnobserve` | `_ui_resize_observe` (id or status), `_ui_resize_unobserve` |
| `ui.intersectObserve`, `ui.intersectUnobserve` | `_ui_intersect_observe` (id or status; threshold checked by the helper), `_ui_intersect_unobserve` |

### Toast

| Clean surface | Bridge |
|---|---|
| `toast.success`, `toast.error`, `toast.warning`, `toast.info`, `toast.show` | `_ui_toast(text, variant, duration, position)` |
| `toast.dismiss`, `toast.dismissAll` | `_ui_toast_dismiss`, `_ui_toast_dismiss_all` |

### iframe Messaging

| Clean surface | Bridge |
|---|---|
| `ui.iframeOnMessage(handler, origins)` | `_ui_iframe_on_message` (one text: the handler, then one origin per line; only those exact origins are delivered) |
| `ui.iframeSend(selector, message, origin)` | `_ui_iframe_send` (status; exact target origin, `"*"` and `""` refused by the helper as `invalid-origin`) |

Removed functions have no bridge: `ui.updateAttr`, `ui.clipboardWriteRaw`, `ui.iframeGetBounds`, `ui.fetch`, `ui.queryAddClass`, `ui.queryRemoveClass`, `ui.filterByAttr`, `ui.observeVisible`, `ui.getSelection`, `ui.insertAtCursor`, `ui.textDiff`, `ui.setState`, `ui.getState`, `ui.formSubmit`, `ui.locationHref`, `ui.locationPath` and `ui.locationQuery` are compile errors that name the form to write ([Browser APIs §16.5](browser-apis.md#165-changing-elements)).

### Server-Side Rendering

**Compiled templates call one bridge: `_html_escape`** (declared `hosts = ["all"]`). `.html` pages are rendered at request time by clean-server's `_ui_render_page(name, dataJson)`: it reads the page file, applies the layout, fills `{name}` values from the JSON data, expands `cl-if` / `cl-else` / `cl-show` / `cl-iterate`, and renders component tags by calling the exported `<tag-without-hyphens>_render(attrs_json)` function (the `component_tag_render` callback in `build-manifest.json`). The rendered HTML is the response body.

> **Not ported (class D):** pages rendered by code the library generates into the server component, with no host function for rendering (gap UI-68).
