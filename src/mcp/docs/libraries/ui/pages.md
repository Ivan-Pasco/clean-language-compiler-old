# UI — Pages and Layouts

**Status:** Old toolchain (compiler 0.33.198, plugin frame.ui 3.3.7, clean-server 1.9.132)
**Mirrors:** new specs components/framework/libraries/ui/pages.md (working specs copied 2026-12-04)
**Audience:** application developers writing `frame.ui` pages and layouts.
**Scope:** page files, file-based routing, page metadata and the `<page>` element, and layouts with slots.

## 3. Page Structure (HTML)

**Pages are `.html` files in `app/ui/web/pages/`.** File paths map to URL routes.

### 3.1 Basic Page

**A page is an ordinary HTML document that may use component tags.**

```html
<!-- app/ui/web/pages/index.html → / -->
<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <title>Welcome</title>
</head>
<body>
    <app-header></app-header>

    <main>
        <h1>Welcome to Clean</h1>
    </main>
</body>
</html>
```

Every component renders in a page by its tag: `component AppHeader:` gives `<app-header>` ([Components §4.4](components.md#44-tag-names)). A tag with no component is sent to the browser unchanged.

### 3.2 File-Based Routing

**A page's path under `app/ui/web/pages/` is its URL.** `index.html` maps to its folder's path, and a `[name]` segment matches any value as the route parameter `name`.

| File Path | URL Route |
|-----------|-----------|
| `app/ui/web/pages/index.html` | `/` |
| `app/ui/web/pages/about.html` | `/about` |
| `app/ui/web/pages/blog/index.html` | `/blog` |
| `app/ui/web/pages/blog/[slug].html` | `/blog/:slug` |
| `app/ui/web/pages/users/[id]/posts.html` | `/users/:id/posts` |

Every page file gets a `GET` route, with or without a companion. Files in `layouts/` and `components/` are never routed. An `endpoints:` block that declares `GET` for the same path answers it instead of the page.

### 3.3 Page Metadata

**Use standard HTML `<meta>` tags, and a special `<page>` element for page configuration.**

```html
<page layout="main"></page>
<h1>Dashboard</h1>
<user-stats></user-stats>
```

`<page>` is configuration, like `<meta>`: write it empty (`<page …></page>` or `<page … />`) and the page content after it. Content written inside `<page …>…</page>` also works.

**Page attributes the old toolchain reads:**

- `layout` — layout to wrap the page: the name of a file in `app/ui/web/layouts/`, without `.html` (§8).
- `cache` — `Cache-Control` for the page response: a whole number with a unit `s`, `m`, `h` or `d` sends `max-age=<seconds>` (`cache="1h"` → `Cache-Control: max-age=3600`); `cache="no-store"` sends `no-store`. Any other value sends no header and clean-server logs an error. Without `cache` no `Cache-Control` header is added.
**A page declares no access rules.** `auth` and `roles` on `<page>` are `FRAME-UI-E049` when the program is built; the message says to guard the URL in `app/server/routes.cln` (`guard: "/admin/*" [admin]`) and to check resource ownership in the companion's `guard()` ([Data Binding §5.2](data-binding.md#access-control)).

**There are no `page` blocks.** A page is an `.html` file; `page Name:` (and `page Name at "/path":`) in a `.cln` file is `FRAME-UI-E048`. The `<screen>` tag is removed too (`FRAME-UI-E047`): place a component by its tag instead.

> **Decided:** `cache` takes the text `"1h"` / `"no-store"`; Clean duration values are not ported to the old toolchain (decision UI-18, batch 1 group 3).

---

## 8. Layouts

**A layout is an `.html` file in `app/ui/web/layouts/` that wraps pages.**

### 8.1 Layout Definition

**A layout marks where the page's content goes with `<slot></slot>`** (also `<slot />` or `<slot/>`).

```html
<!-- app/ui/web/layouts/main.html -->
<!DOCTYPE html>
<html>
<head>
    <meta charset="UTF-8">
    <title>MyApp</title>
    <link rel="stylesheet" href="/css/main.css">
</head>
<body>
    <main>
        <slot></slot>
    </main>
</body>
</html>
```

clean-server reads the layout file from disk on each request and puts the page content in place of the unnamed slot. If the file is missing, the page content is sent unwrapped.

### 8.2 Using Layouts

**A page picks its layout with `<page layout="…"></page>` and writes its content after it.**

```html
<!-- app/ui/web/pages/about.html -->
<page layout="main"></page>
<h1>About Us</h1>
<p>We build great software.</p>
```

Result for `/about` (tested):

```html
<main><h1>About Us</h1>
<p>We build great software.</p></main>
```


### 8.3 Named Slots

**A layout can have named slots, and the page fills each one with a `<slot name="…">` block.** Everything else on the page fills the unnamed slot.

```html
<!-- app/ui/web/layouts/dashboard.html -->
<div class="dashboard">
    <aside><slot name="sidebar"></slot></aside>
    <main><slot></slot></main>
</div>

<!-- app/ui/web/pages/dashboard.html -->
<page layout="dashboard"></page>
<slot name="sidebar"><nav>side</nav></slot>
<h1>Dashboard</h1>
```

Result: `<aside><nav>side</nav></aside>` and `<main><h1>Dashboard</h1></main>`. A named slot the page does not fill shows the layout's own content between `<slot name="…">` and `</slot>` (nothing for an empty slot).
