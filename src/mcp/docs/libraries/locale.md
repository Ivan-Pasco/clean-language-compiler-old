# Locale (i18n)

**Status:** Old toolchain (compiler clean-language-compiler 0.33.223, plugin frame.locale 2.0.0, frame.ui 3.4.0, clean-server 1.9.144)
**Mirrors:** new specs `components/framework/libraries/locale.md` (working specs copied 2026-12-04)
**Audience:** Application developers.
**Scope:** The `frame.locale` plugin: translations, plurals, locale detection and locale-aware formatting.
**Project:** Clean Framework
**Plugin:** `frame.locale` 2.0.0 (`clean-framework/plugins/frame.locale/`)
**Related:** [frame.locale prose spec (archived)](../archive/companions/framework-plugins/locale.md), [frame-locale grammar](../../spec/framework/grammar/frame-locale.ebnf), [Host Bridge](../../spec/platform/HOST_BRIDGE.md).

In the old toolchain `locale` is the **plugin** `frame.locale`. A file names it in its `libraries:` line (`libraries: locale`). Translation files are checked at build time and read by the server at startup; plural rules and formatting are implemented by the server (`clean-server/src/locale.rs`, `bridge.rs`) and, in the browser, by frame.ui's runtime.

---

## 1. Purpose

**`frame.locale` translates your app's text and formats numbers, prices and dates for each language.**

It covers translation key lookup, plural form selection, locale detection per request, and locale-aware formatting of numbers, currencies and dates.

```clean
libraries: server, locale

locale:
	default = "en"
	fallback = "en"

endpoints:
	GET "/api/summary":
		list<string> users = ["ana", "ben", "eva"]
		string label = t("common.save")
		string count = tc("users.count", users.length())
		string price = locale.formatCurrency(49.99, "USD")
		return "{label} {count} {price}"
```

With `app/locale/en.json` as in §3.2 this answers `Save 3 users $49.99`.

- **Catalogs are checked at build time and read at startup.** A package build checks every `app/locale/<tag>.json` (§3.2). The `locale:` block becomes one call in `start:`, `_i18n_configure(default, fallback, detection, "app/locale")`; the server then reads every catalog from disk, and a broken one stops the program from starting.
- **Plural rules and formatting live in the host.** The server implements CLDR plural categories and number, currency and date formatting itself; the browser uses `Intl`.
- **Hosts.** `t`, `tc`, `locale.current`, `locale.set` and `locale.format*` work on every host; the `locale:` block (and so loading the files) is server-only. The browser reads the catalogs the server puts in each page (§3.5).

> **Decided:** no request argument: the server keeps the active locale per request by itself, so `t`, `tc` and `locale.*` have one form in every world and in templates (decision LOC-01).

> **Not ported (class D):** catalogs compiled into the program as data files; they are files the server reads at startup (gaps LOC-03, LOC-23).

**Goals:**
- Simple `t(key, {name: value})` API for translators and developers.
- Plural forms without special syntax — just key suffixes.
- Locale detection from the query, a cookie and the HTTP header in one fixed order, or by explicit `locale.set`.
- Locale-aware formatting done by the host.

---

## 2. Library Scope

**Translation files live in `app/locale/`; the library is named in the `libraries:` line of each file that calls `t`, `tc` or `locale.*`.**

The translation files are JSON files named by their BCP 47 tag:

```text
app/locale/
  en.json           // English translations
  fr.json           // French translations
  es-MX.json        // Mexican Spanish translations
```

- The folder is fixed: `app/locale/`, relative to where the program runs. The plugin's `[paths]` claims it (`auto_create = true`, `*.json`).
- Each file that calls the functions names `locale` in its `libraries:` line.

```clean
libraries: server, locale
```

> **Decided:** one fixed folder named after the library, `app/locale/`; the `path` setting was removed (`FRAME-LOCALE-E013` names the folder; `cln migrate` lists it as a to-do) (decision LOC-07).

> **Not ported (class D):** scope from `clean.toml [dependencies]` / `[folders]`; the old toolchain uses the `libraries:` line (gap LOC-24).

---

## 3. Blocks and API

**One `locale:` block with settings, the translation files, and the functions `t`, `tc`, `locale.current`, `locale.set` and `locale.format*`.**

### 3.1 The `locale:` Block

The `locale:` block holds the settings:

```clean
locale:
	default = "en"
	fallback = "en"
	detection = "auto"
```

- Every field is optional: `default` `"en"`, `fallback` = the default locale, `detection` `"auto"`. An empty `locale:` compiles and uses these values.
- `detection` is `"auto"` or `"manual"` (§4.2). The old single-source values `"header"`, `"cookie"` and `"query"` are a compile error `FRAME-LOCALE-E012` that names the chain; anything else is `E012` too.
- Every line is `name = value` with one of the three names. An unknown name (`colour = "blue"`), `path`, a setting with no value, or another form (`default: "en"`) is a compile error `FRAME-LOCALE-E013`.
- An application has one `locale:` block. A second one, in the same file or in another file of the build, is a compile error `FRAME-LOCALE-E014`.
- The block emits one `_i18n_configure(...)` call into `start:`. That bridge is server-only, so a browser build with a `locale:` block fails with `BRIDGE-HOST-MISMATCH`.
- A malformed translation file is a build error `FRAME-LOCALE-E015` (§3.2), and the server refuses to start on one too: `<file>: <problem>`.

> **Decided:** a broken catalog never reaches users: `FRAME-LOCALE-E015` at build time, and the server does not start (decision LOC-05).

> **Not ported (class D):** an empty `locale:` marker with the settings in `clean.toml [locale]`; the old toolchain keeps the settings in the block (gap LOC-02).

### 3.2 Translation File Format

A translation file is one JSON object with `"schema_version": 1`; nested objects form dot-separated key paths:

```json
{
    "schema_version": 1,
    "common": { "save": "Save" },
    "users": {
        "greeting": "Hello, {name}!",
        "count_zero": "No users",
        "count_one": "One user",
        "count_other": "{count} users"
    }
}
```

- `schema_version` is required and is the integer `1`; a higher value is a newer format this toolchain does not read. It is not a translation key (`t("schema_version")` gives `"schema_version"`).
- Every other leaf is text. A number, boolean, `null` or list leaf is an error naming its path (`"tasks.count" is a number; every translation is text`).
- The checks run in the plugin's `assemble` step of a package build (`FRAME-LOCALE-E015`, one per file) and again when the server loads the files.

> **Decided:** a versioned catalog format with only text leaves, checked before it is used (decisions LOC-04, LOC-06).

#### 3.2.1 Interpolation

`{placeholder}` in a translation is replaced by the value of the same key in the params, a `pairs<string, string>`. A placeholder with no value is left as written:

```clean
string greeting = t("users.greeting", {name: userName})
// "Hello, Ana!"
string raw = t("users.greeting")
// "Hello, {name}!"
```

#### 3.2.2 Plural Forms

Plural keys append a CLDR category suffix to the base key:

| Suffix | CLDR category | When used |
|--------|--------------|-----------|
| `_zero` | zero | count == 0, in any language, when the locale that supplies the key has it (an optional override, tried first) |
| `_one` | one | CLDR "one" for that language |
| `_two` | two | CLDR "two" (Arabic, ...) |
| `_few` | few | CLDR "few" (Polish 2–4, 22, ...; Arabic 3–10) |
| `_many` | many | CLDR "many" (Polish 5+, 11; Arabic 11–99) |
| `_other` | other | catch-all |

Measured: Arabic 0/1/2/3/5/11/22/100 → zero/one/two/few/few/many/many/other; Polish 1/2/3/5/11/22/100 → one/few/few/many/many/few/many.

All plural forms of one key come from one locale: the active locale when it has any form of the key, otherwise the fallback locale as a whole. French with `count_one` / `count_other` but no `count_zero` gives `0 utilisateur` (French `one`), never the English `count_zero`.

> **Decided:** `_zero` is an optional override for 0 in any language, looked up only in the locale that supplies the key; a key missing from the active locale falls back to the fallback locale as a whole, never one form at a time (decision LOC-08).

### 3.3 The `t()` Function

```clean
string label = t("common.save")
string greeting = t("users.greeting", {name: userName})
```

Signature: `string t(string key, pairs<string, string> params = {})`.

- `key` — dot-separated key path into the translation JSON.
- `params` — the placeholder values. A value that holds a quote or a brace needs no escaping.
- Returns the translation from the active locale (its exact tag, then its language, `fr-CA` → `fr`), else from the fallback locale, else the `key` itself (also when the key names an object, not a text).
- JSON text as params (`t(k, "{\"name\": \"Ana\"}")`) is a type error; `cln migrate --rule locale-calls` rewrites a literal one, and `json.dataToText({...})`, to the pairs literal.

> **Decided:** placeholder values are a `pairs` literal, `t("users.greeting", {name: user.name})`, not JSON text; no request argument (decisions LOC-01, LOC-10).

### 3.4 The `tc()` Function — Plurals

```clean
string count = tc("users.count", 3)
// "3 users"
```

Signature: `string tc(string key, integer count, pairs<string, string> params = {})`. A `number` count is `SEM001`; the count is 64-bit.

1. Pick the locale: the active locale (exact tag, then its language) if it has any plural form of `key`, otherwise the fallback locale. All forms below come from that one locale.
2. If `count` is 0, try `key_zero`.
3. Otherwise (or when there is no `key_zero`) pick the CLDR category of that locale and try `key_<category>` (`zero`, `one`, `two`, `few`, `many`).
4. Fall back to `key_other`, then to the key itself.
5. `count` is always available as `{count}` in the template.

> **Decided:** no request argument (decision LOC-01).

### 3.5 Locale Management Functions

```clean
locale.set("fr")
string tag = locale.current()
// "fr"
```

- `locale.current()` returns the active BCP 47 tag.
- `locale.set(tag)` changes it; it returns nothing (`string a = locale.set("fr")` is `SEM001`). On the server the change lasts for the current request only (the next request is back to the detected locale). In `start:` it sets the default locale.
- Only a locale with a catalog is accepted (its exact tag, or its language): `locale.set("xx")` raises "locale.set: no translations are loaded for "xx"" and changes nothing.
- `i18n.t`, `i18n.tc`, `i18n.locale`, `i18n.setLocale` and `i18n.format*` are `FUNC001` errors naming the one name (`cln migrate` renames them).
- **In the browser** the active locale is the document root's `lang`, which the server writes (§4.3); the catalogs are the ones the server puts in the page (`window.__CLEAN_I18N__`, with the fallback tag). `locale.set(tag)` sets `lang` and `dir` on the root, fires a `cl-locale-change` event on the window whose `detail` is `{"locale": "<tag>"}`, and renders the hydrated components again so they read their texts anew (frame.ui runtime test `locale: ...`).

> **Decided:** one name per function (the `i18n.*` names were removed); `locale.set` accepts only loaded locales; in the browser it re-renders and fires `cl-locale-change` (decisions LOC-01, LOC-12, LOC-13, LOC-20).

### 3.6 Locale-Aware Formatting

**The tag is the last argument and optional: left out, it is the active locale. `""` is an error.**

#### 3.6.1 Numbers

```clean
string n = locale.formatNumber(1234567.89)
// en: "1,234,567.89"   (de-DE: "1.234.567,89")
string n2 = locale.formatNumber(0.1234, {minimumFractionDigits: 2, maximumFractionDigits: 2}, "en-US")
// "0.12"
string p = locale.formatNumber(0.5, {style: "percent"})
// en: "50%"
```

Signature: `string locale.formatNumber(number value, pairs<string, any> options = {}, string tag = locale.current())`. `options` holds `style` (`"decimal"` or `"percent"`), `minimumFractionDigits` / `maximumFractionDigits` (whole numbers 0–20, minimum ≤ maximum) and `useGrouping` (boolean). Without fraction digits a decimal has 2 and a percent 0. `"percent"` multiplies by 100 and adds the locale's sign (`0.5` → `"50%"` in en, `"50 %"` in de-DE). An unknown tag (`"zz-ZZ"`), `""`, an unknown option or a bad value is a failure (handle it with `onError`).

> **Decided:** options as pairs, the tag an optional last argument (omitted = the active locale, `""` always an error); invalid input fails loudly (decisions LOC-14, LOC-17).

#### 3.6.2 Currencies

```clean
string price = locale.formatCurrency(49.99, "USD")
// en: "$49.99"
string euros = locale.formatCurrency(1299.0, "EUR", "de-DE")
// "1.299,00 €"
```

Signature: `string locale.formatCurrency(number value, string currency, string tag = locale.current())`. The sign is placed as CLDR does: after the amount in de, fr, it, pl, sv and other European locales (`1.299,00 €`), before it with a space in nl, de-AT and de-CH (`€ 1.299,00`), before it in en and the rest (`$1,299.00`). An unknown currency code (`"XXQ"`, not ISO 4217), an unknown tag or `""` is a failure, like a bad `formatNumber` tag.

#### 3.6.3 Dates

```clean
integer now = 1780358400000
string date = locale.formatDate(now, "medium")
// en: "Jun 2, 2026"
string full = locale.formatDate(now, "full", "fr-FR")
// "mardi, 2 juin 2026"
```

Signature: `string locale.formatDate(integer timestamp, string style, string tag = locale.current())`. The timestamp is **Unix milliseconds**, in UTC, as `time.unixMillis()` gives it.

| Style | Example (en) |
|-------|----------------|
| `"short"` | `6/2/26` |
| `"medium"` | `Jun 2, 2026` |
| `"long"` | `June 2, 2026` |
| `"full"` | `Tuesday, June 2, 2026` |

Another style, an unknown tag or `""` is a failure.

> **Decided:** the timestamp is an `integer` of Unix milliseconds (64-bit since decision 2.9); `cln migrate` rewrites a seconds literal and lists a computed one as a to-do (decision LOC-16).

### 3.7 Using `t()` in HTML Templates

`t` and `tc` are called in the handler like anywhere else. A placeholder holds a name or a field path only (decision UI-32), so each translated text is computed first and the template names it:

```clean
libraries: server, ui, locale

locale:
	default = "en"

endpoints:
	GET "/dashboard":
		integer userCount = 3
		string greeting = t("users.greeting", {name: "Ana"})
		string countText = tc("users.count", userCount)
		string saveLabel = t("common.save")
		html:
			<h1>{greeting}</h1>
			<p>{countText}</p>
			<button>{saveLabel}</button>
```

> **Decided:** `t` is called like any code; there is no request argument for the page compiler to add (decision LOC-01). What a template placeholder may hold is the ui library's rule ([UI — Interpolation Syntax](ui/data-binding.md#51-interpolation-syntax)).

---

## 4. Semantics

**The active locale belongs to the request on the server; it comes from the detection chain, else the default.**

### 4.1 The request argument

Not needed in the old toolchain. The server keeps the active locale in the request's own state: a `locale.set` in one request does not affect another, and `t`, `tc`, `locale.current` and the formatting functions read it implicitly.

> **Decided:** no request argument in any world (decision LOC-01).

### 4.2 Locale Detection

With `detection = "auto"` (the default, also without a `locale:` block) the server checks, in order:

1. the `?locale=` query parameter;
2. the `cl_locale` cookie;
3. the `Accept-Language` header, entries in preference order;
4. the default locale.

Every source's value is checked against the loaded catalogs — its exact tag, else its language (`fr-CA` → `fr`); a value with no catalog is skipped and the next source is tried (`?locale=xx` with no `xx.json` → the cookie). With `detection = "manual"` no source is read: only `locale.set`, else the default. A `locale.set` in the request always wins.

> **Decided:** the new chain with every source checked against the loaded locales, and `detection` reduced to `"auto"` / `"manual"` (decision LOC-11).

### 4.3 RTL Language Support

- The right-to-left languages are `ar`, `he`, `fa`, `ur` (primary subtag).
- When the server sends an HTML page of a program that has catalogs, it writes `lang="<active tag>"` and `dir="rtl"` or `dir="ltr"` on the page's `<html>` element (replacing those attributes), for a detected locale and after `locale.set` alike.
- In the browser, `locale.set` sets `lang` and `dir` on the document root (§3.5).

> **Decided:** the standard `dir` attribute on the document root, written by the server and changed by `locale.set` in the browser (decision LOC-19).

---

## 5. Configuration — `[locale]`

**The settings are fields of the `locale:` block (§3.1), not a `clean.toml` section.**

| Field | Default | Description |
|-------|---------|-------------|
| `default` | `"en"` | Locale used when detection finds nothing |
| `fallback` | the `default` value | Locale whose catalog is used for a key the active locale does not have |
| `detection` | `"auto"` | `auto` or `manual` (§4.2) |

> **Not ported (class D):** a `clean.toml [locale]` section; the settings stay in the block (gap LOC-02).

---

## 6. Host Interfaces

**Every function is a bridge function implemented by the server and by frame.ui's browser runtime; `t`, `tc`, `locale.set` and `locale.format*` reach them through helpers the plugin emits.**

| Library surface | Bridge function | Hosts |
|---|---|---|
| `t` | `_i18n_t(key, params JSON)` | all |
| `tc` | `_i18n_t_count(key, count, params JSON)` | all |
| `locale.current` | `_i18n_locale()` | all |
| `locale.set` | `_i18n_set_locale(tag) -> integer` (1: no catalog) | all |
| `locale.formatNumber` | `_i18n_format_number(value, tag, options JSON)` | all |
| `locale.formatCurrency` | `_i18n_format_currency(value, currency, tag)` | all |
| `locale.formatDate` | `_i18n_format_date(milliseconds, style, tag)` | all |
| `locale:` block | `_i18n_configure(default, fallback, detection, "app/locale")` | server |
| (internal) | `_i18n_load(tag, file)` | server |

> **Not ported (class D):** a `clean:i18n` capability bridge; key lookup is a host call (gap LOC-24).

---

## 7. Library Contract

**`plugin.toml` declares the `locale` block, nine bridge functions and the language functions; errors use `FRAME-LOCALE-E0xx`.**

- **Block:** `[blocks] locale = { expand = "expand_block_typed", version = 3 }`.
- **Paths:** `[paths] owns = ["app/locale"]`, `patterns = ["*.json"]`; the `assemble` step checks those files.
- **Types:** none; a locale tag is a `string` (`Locale tag = "fr"` is `SEM009 Undefined type`).
- **Codes:** `FRAME-LOCALE-E012` (bad `detection`), `E013` (bad `locale:` line, `path`), `E014` (second `locale:` block), `E015` (a catalog that is not valid) and internal build errors `E001`–`E006`, `E009`.

> **Not ported (class D):** a `library.toml` with `diagnosticPrefix = "LOCALE"`; the catalog error is `FRAME-LOCALE-E015`, the new `LOCALE001` (gap LOC-25).

---

## 8. Examples

**Two translation files, endpoints that use the detected locale, and a formatted price.**

### 8.1 Translation Files

`app/locale/en.json`:

```json
{
    "schema_version": 1,
    "common": { "save": "Save" },
    "products": {
        "count_zero": "No products found",
        "count_one": "One product found",
        "count_other": "{count} products found",
        "price": "Price: {price}"
    }
}
```

`app/locale/fr.json`:

```json
{
    "schema_version": 1,
    "common": { "save": "Enregistrer" },
    "products": {
        "count_zero": "Aucun produit trouvé",
        "count_one": "Un produit trouvé",
        "count_other": "{count} produits trouvés",
        "price": "Prix : {price}"
    }
}
```

### 8.2 Endpoint Using Locale Detection

```clean
libraries: server, locale

locale:
	default = "en"
	fallback = "en"

endpoints:
	GET "/api/products":
		list<string> products = ["lamp", "desk"]
		string countMsg = tc("products.count", products.length())
		string tag = locale.current()
		return server.json({products: products, message: countMsg, lang: tag})
```

With `Accept-Language: fr` (and no `?locale=` or `cl_locale` cookie) this answers `{"products":["lamp","desk"],"message":"2 produits trouvés","lang":"fr"}`.

### 8.3 Formatted Price

```clean
	GET "/api/products/price":
		number price = 49.99
		string priceStr = locale.formatCurrency(price, "USD")
		string label = t("products.price", {price: priceStr})
		return server.json({priceLabel: label})
```

Answers `{"priceLabel":"Price: $49.99"}`.
