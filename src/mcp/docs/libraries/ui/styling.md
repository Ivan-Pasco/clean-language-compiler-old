# UI — Styling

**Status:** Old toolchain (compiler 0.33.198, plugin frame.ui 3.3.7, clean-server 1.9.129)
**Mirrors:** new specs components/framework/libraries/ui/styling.md (working specs copied 2026-12-04)
**Audience:** application developers styling `frame.ui` pages and components.
**Scope:** standard CSS, per-component CSS, theme variables, CSS frameworks and runtime CSS variable functions.

## 10. Styling

**Styling is plain CSS: files in `public/css/`, theme values as CSS variables.**

### 10.1 Standard CSS

**Use standard CSS files in `public/css/` (project root).** clean-server serves `public/` at the web root, so `public/css/main.css` is `/css/main.css` ([Architecture §2.1](architecture.md#21-file-extensions)):

```html
<head>
    <link rel="stylesheet" href="/css/main.css">
</head>
```

### 10.2 Component CSS

**Component CSS is a plain file, linked by hand.** frame.ui injects no `<link>`: keep a component's styles in `public/css/components/<tag>.css` and link the file from the page or layout:

```html
<link rel="stylesheet" href="/css/components/user-card.css">
```

A `css = "…"` setting on a component is a compile error with this guidance (tested): `FRAME-UI-E023: component <Name>: the css setting is not supported; frame.ui links no stylesheet by itself. Link the component's CSS file in the page or layout <head>, e.g. <link rel="stylesheet" href="/css/shared/cards.css">`.

> **Decided:** no automatic stylesheet links; component CSS and the theme are plain files linked with `<link>` (decision 4.5). Gap UI-52.

**There is no style element in components.** `<style scoped>` is `FRAME-UI-E051` in pages, components and `html:` blocks; the message says to put the CSS in a file under `public/css/` and link it.

### 10.3 CSS Variables (Theming)

**The theme is a plain CSS file, `public/css/theme.css`, linked in the layout.** Theme values are CSS custom properties on `:root`; other stylesheets read them with `var(--…)`:

```css
/* public/css/theme.css */
:root {
	--color-primary: #2563eb;
	--spacing-md: 1rem;
}
body { margin: 0; }
```

```html
<head>
    <link rel="stylesheet" href="/css/theme.css">
</head>
```

There is no Clean theme block and nothing is linked automatically. A `styles <Name>:` block is a compile error at its line (tested): `FRAME-UI-E020: styles blocks are removed. Put the theme in a plain CSS file, public/css/theme.css …, and link it in the layout's <head> with <link rel="stylesheet" href="/public/css/theme.css">` (the message still names the old `/public/` URL; the file answers at `/css/theme.css`). The `ui: theme:` block of the old prose spec does not exist either (`ui:` is "No plugin registered for block type 'ui:'").

> **Decided:** the theme is a plain CSS file with CSS variables, linked explicitly with `<link>` in the layout; no Clean theme block, no auto-linking (decision 4.5). Gap UI-53.

### 10.4 Framework Compatibility

**Use any CSS framework.** No adapters are needed:

```html
<button class="bg-blue-500 hover:bg-blue-700 text-white font-bold py-2 px-4 rounded">Save</button>
<button class="btn btn-primary">Save</button>
```

---

## 22. CSS Variable Runtime Manipulation

**These functions read and write CSS custom properties at runtime.** Browser only; in a server build a call still compiles and does nothing ([Architecture §31.3](architecture.md#313-one-world-per-build)).

| Signature | Description |
|---|---|
| `ui.setCssVar(name, value)` | Set on `:root` |
| `ui.setCssVarOn(selector, name, value)` | Set on a specific element |
| `string ui.getCssVar(name)` | Read computed value |
| `ui.applyCssVars(tokensJson)` | Set several variables from a JSON object in one call |

**Every name starts with `--`.** A text literal given as the name to `ui.setCssVar`, `ui.getCssVar` or `ui.setCssVarOn` is checked at compile time: `ui.setCssVar("color-x", "red")` is `SEM002 "color-x" is not a CSS custom property name: it starts with --` (tested). A name held in a variable is not checked.

They are browser-only: a call reached from server code is a compile error ([Architecture §31.3](architecture.md#313-one-world-per-build)).

```clean
libraries: ui

functions:
	void applyDarkMode()
		ui.setCssVar("--color-surface-base", "oklch(8% 0 0)")
		ui.setCssVar("--color-text-primary", "oklch(95% 0 0)")

	void previewDesignSystem(string tokens)
		ui.applyCssVars(tokens)

	string readCurrentBrand()
		return ui.getCssVar("--color-brand-primary")
```
