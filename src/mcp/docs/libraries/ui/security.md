# UI — Security

**Status:** Old toolchain (compiler 0.33.198, plugin frame.ui 3.3.7, clean-server 1.9.129)
**Mirrors:** new specs components/framework/libraries/ui/security.md (working specs copied 2026-12-04)
**Audience:** application developers securing `frame.ui` pages.
**Scope:** XSS prevention, CSRF protection and the Content Security Policy for `frame.ui` pages.

## 12. Security

**`frame.ui` escapes output by default; the host checks CSRF tokens and frame.server sets the Content Security Policy.**

### 12.1 XSS Prevention

**`{expression}` is HTML-escaped; `{!expression}` is not.** Tested: `{lang}` with `<en>` gives `&lt;en&gt;`, and `{!navItemsHtml}` inserts `<li>x</li>` as is. In `.html` pages, `{name}` values from `load()` are escaped the same way.

- Use `{!expression}` only for trusted, sanitized HTML.
- Never use raw HTML with user input.
- `<script>` in a compiled template is `FRAME-UI-E004`.
- Raw HTML in attribute position (`<option {!sel}>`) is `FRAME-UI-E003`.

### 12.2 CSRF Protection

**The host checks the CSRF token of every unsafe request before any handler runs** (clean-server, in a program that uses the auth library). For `POST`, `PUT`, `PATCH` and `DELETE`:

- **Every client has one token,** kept in its `cl_csrf` cookie, with or without a session; forms served to visitors who are not signed in (login, register) are checked too.
- The request carries the token in the `X-CSRF-Token` header or the `_csrf` form field, and it must equal the cookie's token (compared in constant time); otherwise clean-server answers `403` with the code `CSRF_FAIL` and no handler runs.
- A request with neither the `cl_csrf` cookie nor a session cookie is refused only when a browser marks it cross-site (`Sec-Fetch-Site`, or an `Origin` that is not this host); `Authorization: Bearer` requests and routes declared `csrf("exempt")` are not checked.

**A form carries the token as a hidden `_csrf` input.** `auth.csrf.token(req)` gives the client's token (and sets the `cl_csrf` cookie when the client has none); the page or function that builds the form embeds it:

```clean
libraries: server, auth, ui

auth:
	session:
		cookie = "app.sid"
		timeoutMinutes = 60

endpoints:
	GET "/register":
		return server.html(registerForm(auth.csrf.token(req)))

functions:
	string registerForm(string csrfToken)
		html:
			<form method="post" action="/register">
				<input type="text" name="name">
				<input type="hidden" name="_csrf" value="{csrfToken}">
				<button type="submit">Create</button>
			</form>
```

frame.ui adds the hidden input by itself only to the non-`GET` forms of an HTML entry page it compiles (`<input type='hidden' name='_csrf' value='…'>`); `.html` pages that clean-server renders at request time get no input added, so a form there takes its token from `load()` (tested: the page answers with the `cl_csrf` cookie and the same token in the input):

```clean
// app/ui/web/pages/about.cln
functions:
	any load(Request req)
		return { csrf: auth.csrf.token(req) }
```

```html
<!-- app/ui/web/pages/about.html -->
<form method="post" action="/contact">
    <input type="hidden" name="_csrf" value="{csrf}">
    <button>Send</button>
</form>
```

`auth.csrf.token` takes the request parameter by the name `req` (another name is `FUNC011`).

> **Decided:** the token belongs to the client (its `cl_csrf` cookie), not to the session, so anonymous forms are checked too (decision AUT-32).

### 12.3 Content Security Policy

**CSP is configured in the `server:` block (frame.server), with a `security:` / `csp:` sub-block** (old prose spec; this mirror did not test the header).

```clean
server:
	security:
		csp:
			default-src: "'self'"
			script-src: "'self'"
			style-src: "'self' 'unsafe-inline'"
```

**Inserted markup is made safe.** Templates still render `onclick="name"` attributes; the loader turns them into its delegation markers. Markup inserted at run time (`ui.updateElement`, `ui.patch`, component renders, navigation, `cl-stream` content, fallbacks) is parsed in an inert document first:

- an `on*` attribute stays only when its value is a bare handler name (`onclick="save"`); any other value is dropped;
- a `javascript:`, `vbscript:` or non-image `data:` URL in a URL attribute (`href`, `src`, `action`, `formaction`, ...) is dropped;
- `<script>` elements are removed, so inserted script never runs.

**`ui.setAttr` refuses unsafe attributes with an error.** An event attribute (`onclick`, ...) raises `forbidden-attribute` (attach the handler with `ui.onEvent`); an unsafe URL in a URL attribute raises `unsafe-url` ([Browser APIs §16.5](browser-apis.md#165-changing-elements)).
