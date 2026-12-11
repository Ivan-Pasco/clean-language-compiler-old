# UI — Forms

**Status:** Old toolchain (compiler 0.33.198, plugin frame.ui 3.3.7, clean-server 1.9.129)
**Mirrors:** new specs components/framework/libraries/ui/forms.md (working specs copied 2026-12-04)
**Audience:** application developers building forms with `frame.ui`.
**Scope:** form markup, two-way binding, form helper functions and form validation.

## 9. Forms

**Forms are plain HTML forms, with `frame.ui` attributes for binding, submission and validation.**

### 9.1 Basic Forms

**A form names its submit handler with an event attribute and binds each field with `cl-bind`.**

```html
<form onsubmit.prevent="createUser">
    <label>
        Name
        <input type="text" name="name" cl-bind="name">
    </label>

    <label>
        Email
        <input type="email" name="email" cl-bind="email">
    </label>

    <button type="submit">Create User</button>
</form>
```

**`cl-bind` names one field of the component's `state:` or `inputs:`.** A field path such as `cl-bind="formData.name"` is `FRAME-UI-E013` (tested).

> **Decided:** `cl-bind` targets a field of `state:` or `inputs:`; a field path is `FRAME-UI-E013` until the new spec defines what a path binds to (decision UI-47).

### 9.2 Two-Way Binding

**`cl-bind` connects a field to a state value.** On the server the field gets the value (`value='…'`, or a selected option); in the browser, edits are written back to the hydrated component (loader source; not run).

**`cl-bind` needs client hydration.** Without an active `client` mode the field shows the value but edits are not written back.

```html
<search-widget client="on"></search-widget>
```

```clean
component SearchWidget:
	client = "on"

	state:
		string searchQuery = ""
		string content = ""
		string selectedCountry = "es"

	html:
		<input type="text" cl-bind="searchQuery">
		<textarea cl-bind="content"></textarea>
		<select cl-bind="selectedCountry">
			<option value="es">Spain</option>
			<option value="fr">France</option>
		</select>
```

Binding a computed value (`state:` → `computed:`) is `FRAME-UI-E010`.

### 9.3 Form Helpers

**These functions read and write form state from client-side handlers.** They belong to `frame.ui` (no other plugin needed).

| Clean Syntax | Returns | Description |
|-------------|---------|-------------|
| `ui.inputValue(selector)` | `string` | Value of an input, textarea or select |
| `ui.formJson(selector)` | `string` | Named fields of a form as JSON text (files excluded) |
| `ui.formData(selector)` | `string` | Named fields as a URL-encoded string (files excluded) |
| `ui.checked(selector)` | `boolean` | Whether the checkbox or radio button is checked |
| `ui.setInput(selector, value)` | nothing | Sets the value of an input, textarea or select |

**A selector that does not fit raises an error** (`<function>: <case>: <detail>`, caught with `onError`): `invalid-selector` when it is not valid CSS, `no-match` when no element matches, `wrong-element` when the element is not an input, textarea or select (`inputValue`, `setInput`), not a form (`formJson`, `formData`) or not a checkbox or radio button (`checked`). See [Browser APIs §16.5](browser-apis.md#165-changing-elements).

`ui.formSubmit(selector)` is removed (compile error): call the function the form's `onsubmit` names, or send the fields with `api.post(url, ui.formJson(selector))`.

```clean
functions:
	void submitForm()
		string body = ui.formJson("#my-form")
		boolean agreed = ui.checked("#agree")
		if agreed
			ui.setInput("#name", "")
			ui.updateElement("#status", body)
```

HTTP calls from the browser belong to the client library (`api.get`, `api.post`, ...). `ui.fetch` is removed (compile error naming `api.get(url, headers)`).

### 9.4 Form Validation

**Fields are validated with a `validator` rule set.** There is no validation directive: `cl-validate` and `error-message` are `FRAME-UI-E044` in pages, components and `html:` blocks, with a message naming the rule-set form. The rules are written once; the server checks the submitted values against them, and a hydrated component can check the same rule set before it sends anything with frame.client's `form:` section (`rules = RegisterRules`, which gives `<name>Errors`).

```clean
libraries: ui, server, auth

auth:
	session:
		cookie = "app.sid"
		timeoutMinutes = 60

validator RegisterRules:
	field name:
		required: true
	field email:
		required: true
		match: "email"

endpoints:
	GET "/register":
		return server.html(registerForm(auth.csrf.token(req), "", "", {}))

	POST "/register":
		pairs<string, string> form = req.form
		string name = (form["name"] default "").trim()
		string email = (form["email"] default "").trim()
		ValidationResult result = RegisterRules.check({name: name, email: email})
		if not result.ok
			pairs<string, string> errors = {}
			iterate problem in result.errors
				if not errors.has(problem.field)
					errors[problem.field] = problem.message
			return server.html(registerForm(auth.csrf.token(req), name, email, errors), 422)
		return server.redirect("/welcome")

functions:
	string registerForm(string csrfToken, string name, string email, pairs<string, string> errors)
		string emailError = errors["email"] default ""
		boolean hasEmailError = emailError != ""
		html:
			<form method="post" action="/register">
				<input type="hidden" name="_csrf" value="{csrfToken}">
				<input name="name" value="{name}">
				<input name="email" type="email" value="{email}">
				<span class="field-error" cl-if="hasEmailError">{emailError}</span>
				<button type="submit">Create account</button>
			</form>
```

(From the plugin's `form-with-validation` pattern.) Each error is prepared in a variable first, because a placeholder holds a name only.
