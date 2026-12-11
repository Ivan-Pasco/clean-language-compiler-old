# UI — Accessibility

**Status:** Old toolchain (compiler 0.33.198, plugin frame.ui 3.3.7, clean-server 1.9.129)
**Mirrors:** new specs components/framework/libraries/ui/accessibility.md (working specs copied 2026-12-04)
**Audience:** application developers building accessible `frame.ui` pages and components.
**Scope:** semantic HTML, ARIA attributes and programmatic focus management.

## 11. Accessibility

**Accessible pages use semantic HTML and ARIA attributes, written as in any HTML page.**

### 11.1 Semantic HTML

**Always use semantic elements:**

```html
<!-- Good -->
<nav>
    <ul>
        <li><a href="/">Home</a></li>
    </ul>
</nav>

<main>
    <article>
        <h1>{post.title}</h1>
    </article>
</main>

<!-- Avoid -->
<div class="nav">
    <div class="nav-item" onclick="goHome">Home</div>
</div>
```

### 11.2 ARIA Attributes

**ARIA attributes are ordinary attributes and may hold interpolated values.**

```html
<button aria-label="Close dialog" aria-expanded="{isOpen}" onclick="toggleMenu">
    <icon-x></icon-x>
</button>

<div role="alert" aria-live="polite" cl-if="hasNotification">
    {message}
</div>
```

---

## 23. Focus Management

**Code can move, read and trap keyboard focus.** Browser only; in a server build these compile and do nothing.

| Signature | Description |
|---|---|
| `ui.focus(selector)` | Move focus to the first matched element |
| `ui.blur(selector)` | Remove focus from the first matched element |
| `string ui.getFocus()` | `"#<id>"` of the focused element, or `""` |
| `integer ui.focusTrap(selector)` | Trap Tab/Shift+Tab inside the container; returns a trap id |
| `ui.focusTrapRelease(id)` | Remove the trap and restore the earlier focus |

- `ui.getFocus` returns `""` when the body has focus or the focused element has no `id`.
- `ui.focus`, `ui.blur` and `ui.focusTrap` raise `invalid-selector` or `no-match` when the selector is not valid CSS or matches nothing ([Browser APIs §16.5](browser-apis.md#165-changing-elements)).
- Traps can be stacked and are released last-in, first-out (old prose spec; not run).

```clean
component ConfirmModal:
	client = "on"

	state:
		integer trapId = 0

	functions:
		void open()
			trapId = ui.focusTrap("#confirm-modal")
			ui.focus("#confirm-modal-primary-button")

		void close()
			ui.focusTrapRelease(trapId)

	html:
		<div id="confirm-modal">
			<button id="confirm-modal-primary-button" onclick="close">OK</button>
		</div>
```
