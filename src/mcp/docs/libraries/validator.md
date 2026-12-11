# Validator

**Status:** Old toolchain (compiler clean-language-compiler 0.33.217)
**Mirrors:** new specs `components/framework/libraries/validator.md` (working specs copied 2026-12-04)
**Audience:** Application developers.
**Scope:** The validator of the old toolchain: declaring rule sets with a `validator` block and checking input against them.
**Related:** [Validator module specification (archived)](../archive/spec/stdlib-validator.md), [Validator companion (archived)](../archive/companions/stdlib-validator.md), [Core library](../language/stdlib/core.md), [Grammar §7](../../spec/grammar/grammar.ebnf), [Classes — Capabilities](../language/types/classes.md), [Pattern Names](../language/stdlib/core.md#pattern-names).

In the old toolchain the validator is built into the compiler, not a plugin. A `validator Name:` block is turned into plain Clean code — a class `Name` and the classes it returns — and compiled into the program like any other class (`clean-language-compiler/src/hir/validator_gen.rs`).

## 1. Purpose

**The validator checks incoming data against rules you write once, and tells you which field is wrong and why.**

- It checks structured input at a system's edges — form submissions, API request bodies, configuration files — against rules written in a readable block.
- A rule set is declared once, as a `validator` block, and checked as often as needed.
- The check never fails and always returns a result the caller inspects, with every problem tied to the field it is about.

```clean
validator SignupRules:
	field email:
		required: true
		match: "email"
		maxLength: 254

start:
	pairs<string, any> form = {email: "ada@example"}
	ValidationResult result = SignupRules.check(form)
	if not result.ok
		iterate problem in result.errors
			print(problem.field + ": " + problem.message)
```

Prints `email: email must be a valid email address`.

**Goals:**
- One way to declare rules: the `validator` block.
- One result type, `ValidationResult`, whose errors name their field.
- Extensible where the fixed rules end: a custom check for one field, a whole-input check for rules across fields.
- Invalid input is a result, not an error.

**Non-goals:**
- Regular expressions or wildcard patterns: rules match the named patterns of the language ([Pattern Names](../language/stdlib/core.md#pattern-names)).
- Type generation: types are declared with `class`.
- Database-level constraints: those belong to `frame.data`. A check that needs the database — "is this email taken?" — is a custom check (§4.3) that calls it.

> **Not ported (class D):** pattern libraries that add pattern names (new §1, gap VAL-34). The old toolchain has the one built-in pattern list only.

---

## 2. Library Scope

**The validator is always available: no `libraries:` line, no import.**

- A `validator` block is written at the top level of a file. Inside `start:` or a function body it is `SYN002` ("a `validator` block is declared at the top level of a file").
- Its class is a class of the file: other files use it after importing the file, like any class.
- It owns no folders and runs wherever the compiled WASM runs (server, browser, command line); it imports no host function.

> **Not ported (class D):** the validator as a library brought into scope by the `libraries:` line (gap VAL-31). The old toolchain has it built into the compiler.

---

## 3. Blocks and API

**One block, `validator <Name>:`, which becomes a class with `check` and `checkField` returning a `ValidationResult`.**

### 3.1 The `validator` Block

A rule set is a top-level `validator <Name>:` block.

- Each `field name:` entry names one field of the input; the indented lines under it are its rules, one rule per line.
- The field name is written bare when it is a valid name (`field email:`) and in quotes only when it is not (`field "first-name":`). A quoted valid name is `VAL002`.
- A `check:` line directly under the block header adds a whole-input check (§4.4).
- An `extends:` line builds on another rule set (§4.5).
- The lines inside the block are the validator's own small language, not Clean statements. A line that is not one of them is `VAL001`; no line is ever dropped.

```clean
validator SignupRules:
	check: SignupConsistency
	field email:
		required: true
		trim: true
		type: string
		match: "email"
		maxLength: 254
	field role:
		allowedValues: "admin", "editor", "viewer"
		default: "viewer"
	field age:
		type: integer
		min: 13
		max: 120
			message: "{field} must be between 13 and {max}"
	field password:
		required: true
		minLength: 8
		custom: StrongPassword
	field confirmPassword:
		sameAs: "password"
	field vatNumber:
		requiredIf: "accountType", "business"
	field address:
		type: pairs
		rules: AddressRules
	field tags:
		type: list
		items:
			match: "slug"
			maxLength: 32

validator AddressRules:
	field city:
		required: true

class StrongPassword can Check
	functions:
		public:
			boolean check(any value)
				string text = value.asString() onError ""
				return text.length() >= 12

class SignupConsistency can CheckInput
	functions:
		public:
			list<ValidationError> checkInput(pairs<string, any> data)
				list<ValidationError> problems = []
				return problems
```

`AddressRules`, `StrongPassword` and `SignupConsistency` are shown in full in §4.2–§4.4.

> **Decided:** field names are bare when they are valid names and quoted only when they are not, the rule pairs keys follow (decision VAL-02).

### 3.2 Field Rules

| Rule | Value | Meaning |
|------|-------|---------|
| `required:` | `true` | The field must be present (§4.1). Without the line the field is optional. |
| `requiredIf:` | a field name in quotes, and a value | The field must be present when the named field of the input holds that value. |
| `default:` | a value | Placed in `result.value` when the field is absent; it is not checked against the other rules. Not allowed with `required: true` (`VAL008`). |
| `trim:` | `true` | Removes spaces around a text value before the other rules run; the trimmed text is what `result.value` holds. |
| `type:` | `string`, `integer`, `number`, `boolean`, `list` or `pairs` | The field's value has this type (§4.1). A field that fails it skips its other rules. Another name is `VAL002`. |
| `allowedValues:` | values separated by commas | The value is one of them (text with text, a number with a number). |
| `match:` | a pattern name in quotes | The whole text matches the named pattern. A bare name is `VAL002`; an unknown name is `VAL003`. |
| `min:` | a number | A numeric value is at least this. |
| `max:` | a number | A numeric value is at most this. |
| `minLength:` | a whole number | A text value has at least this many characters. |
| `maxLength:` | a whole number | A text value has at most this many characters. |
| `sameAs:` | a field name in quotes | The value equals the value of the named field. |
| `custom:` | a class name | The value passes the class's `check` (§4.3). |
| `rules:` | a `validator` block name | A `pairs` value is checked by that rule set (§4.2). Needs `type: pairs`. |
| `items:` | an indented block of field rules | Every element of a `list` value is checked by these rules (§4.2). Needs `type: list`. |
| `message:` | text in quotes | Written one level under a rule, it replaces that rule's message; it may use the placeholders of §4.6. |

Each rule appears at most once in a field. `required: false` and `trim: false` are `VAL002`: they write what a field is without the line.

A rule that never applies to the declared type is `VAL008`: `min:` / `max:` with a `type:` other than `integer` or `number`, `minLength:` / `maxLength:` / `match:` with a `type:` other than `string`. Without `type:`, a rule skips a value of the wrong kind: `min:` checks numbers only, `minLength:`, `maxLength:` and `match:` text only.

Patterns: the one pattern list of `text.matches()` — `email`, `url`, `uuid`, `slug`, `phone`, `date`, `time`, `integer`, `number`, `alpha`, `alphanumeric`, `numeric`, `ipv4`, `hexColor` — with the strict definitions of [Pattern Names](../language/stdlib/core.md#pattern-names).

> **Decided:** `required:` and `trim:` take only `true` (decision VAL-07 with gap F-1); a rule on the wrong value kind is `VAL008` when `type:` is given and skipped otherwise (gap F-10); one strict pattern list for every place a pattern is named (decisions STD-14, STD-15, VAL-35).

### 3.3 Rule-Set Lines

| Line | Value | Meaning |
|------|-------|---------|
| `extends:` | a `validator` block name | The block starts with every field rule and the `check:` of that rule set (§4.5). At most one (`VAL009`). |
| `check:` | a class name | The whole input is checked by the class's `checkInput` after every field rule (§4.4). At most one. |

The block that `extends:` or `rules:` names, and the class that `custom:` or `check:` names, is one of the file or of a file it imports.

### 3.4 The Generated Class

A `validator Name:` block becomes a class `Name` with two methods called on the class name:

| Call | Returns | Meaning |
|------|---------|---------|
| `Name.check(pairs<string, any> input)` | `ValidationResult` | Checks every field the block names, then the whole-input check |
| `Name.checkField(string field, any value)` | `ValidationResult` | Checks one field alone — for checking a form field as it is typed; rules that name another field (`sameAs:`, `requiredIf:`) and the whole-input check are skipped, nested `rules:` and `items:` run |

- `checkField` with a field name the block does not name, written as text, is `VAL005` at compile time ("validator SignupRules has no field emial"). A name known only at run time gives an error result whose error has the rule `"field"` and the message `"<field> is not a field of <Name>"`.
- The block name is a class name: another class, block or the names `ValidationResult`, `ValidationError`, `Check` and `CheckInput` in the same file is `SEM003`.
- The class has a few more methods whose names start with `__`; they let `extends:` and `rules:` reach a rule set of another file and are not part of the API.

> **Decided:** `checkField` with an unknown literal field name is a compile error, with a name known only at run time an error result; nested rules run (gap F-5).

> **Not ported (class D):** the request argument of `check` and `checkField` in the `server` world (new §3.4, §4.7, gap VAL-27): it exists only for translation through the `locale` library.

### 3.5 The Result

`ValidationResult` is a class whose fields are read directly:

| Field or method | Type | Holds |
|-----------------|------|-------|
| `ok` | `boolean` | `true` when every rule passed |
| `value` | `pairs<string, any>?` | The input, trimmed, converted (§4.1) and with its defaults, when `ok`; `none` otherwise |
| `errors` | `list<ValidationError>` | One per failed rule, in the order checked; empty when `ok` |
| `firstError` | `ValidationError?` | The first error, or `none` when `ok` |
| `errorsFor(string field)` | `list<ValidationError>` | The errors of one field — for showing them beside it |

Each `ValidationError` names what failed:

| Field | Type | Holds |
|-------|------|-------|
| `field` | `string` | The field's path: `"email"`, `"address.city"`, `"tags[2]"`; `""` for an error of the whole input that names no field |
| `rule` | `string` | The rule that failed: `"required"`, `"min"`, `"custom"`, … |
| `message` | `string` | The message ready to show: in English or as `message:` writes it; placeholders filled |

A check of your own builds an error with the automatic constructor: `ValidationError(field, rule, message)`.

```clean
validator SignupRules:
	field email:
		required: true
		match: "email"
	field age:
		type: integer
		min: 13

start:
	ValidationResult result = SignupRules.check({email: "ada", age: 9})
	if not result.ok
		iterate problem in result.errors
			print(problem.field + ": " + problem.message)
		list<ValidationError> emailProblems = result.errorsFor("email")
		print(emailProblems.length())
```

Prints `email: email must be a valid email address`, `age: age must be at least 13`, then `1`.

`value` and `firstError` are optional, so they are tested before use like any `T?` ([Optional and none](../language/types/type-system.md)). A check never fails and never stops the program.

> **Not ported (class D):** the `key` and `params` fields of `ValidationError` (new §3.5, gap VAL-27, F-7): they carry the translation key and its values for the `locale` library.

---

## 4. Semantics

**Fields are checked in the order written, every failing rule adds one error, and messages come back ready to show.**

### 4.1 Order of Checks

For each field, in the order the block writes them (with `extends:`, the parent's order first):

1. `trim:` removes the spaces around a text value.
2. An absent field — missing from the input, holding `none`, or holding empty text — gets its `default:` or fails `required:` / `requiredIf:`; an absent optional field is not checked further. After `trim:`, text of spaces only is empty, so it is absent.
3. Then `type:`. A field that fails it skips its other rules.
4. Then the other rules in the order written.

- Every failing rule adds one error; a field's rules all run, except after a failed `type:`.
- Fields the block does not name are passed through unchecked: `result.value` still holds them.
- `type: integer`, `type: number` and `type: boolean` accept text that converts exactly, and the value then holds the converted value: `"42"` is the integer `42`, `"9.5"` the number `9.5`, `"true"` the boolean `true`. Text that does not convert (`"42.5"` for `integer`, `"9,5"` for `number`, `"yes"` for `boolean`) fails. `type: integer` also accepts a whole number (`3.0` becomes `3`); `type: number` accepts an integer as it is. `type: string`, `list` and `pairs` accept only that kind of value.
- `min:` and `max:` compare the value after the conversion.

> **Decided:** empty text fails `required:` — an empty form field must fail without an extra rule (decision VAL-23, gap F-2).

> **Decided:** `type: integer`, `number` and `boolean` accept text that converts exactly and `value` holds the converted value; anything else fails — forms send text (decision VAL-24, gap F-3).

### 4.2 Nested Objects and Lists

- `rules: OtherRules` checks a field holding a `pairs` value with another rule set; its errors carry the path from the outer input, `address.city`.
- The other rule set's `check:` runs on the nested value too, after its fields; its errors carry the path under the field (`shipping.zip`, or `shipping` for an error that names no field).
- `items:` checks every element of a `list` value with the field rules indented under it; an element that is itself a `pairs` takes `type: pairs` and `rules:` there.
- An element's errors carry its index, counted from 0: `tags[2]`, `lines[1].sku`.
- `sameAs:` and `requiredIf:` under `items:` are `VAL008`: an element has no other field to compare with.

```clean
validator AddressRules:
	field street:
		required: true
	field city:
		required: true

validator OrderLineRules:
	field sku:
		required: true

validator OrderRules:
	field shipping:
		type: pairs
		rules: AddressRules
	field lines:
		type: list
		items:
			type: pairs
			rules: OrderLineRules
```

`rules:` without `type: pairs`, and `items:` without `type: list`, are `VAL008`.

> **Decided:** `rules:` and `items:` need `type: pairs` / `type: list` written in the field, so the examples carry it (gap F-6).

### 4.3 Custom Checks

A custom check on one field is a class that claims the validator's capability `Check`. The rule `custom: ClassName` calls its `check` with the field's value (after `trim:` and `type:`); `false` fails the rule with `"<field> is not valid"`. Functions are not values in Clean, so a capability is how code of yours plugs into the validator.

```clean
can Check:
	boolean check(any value)
```

The capability is declared by the compiler; a program writes only the class:

```clean
class StrongPassword can Check
	functions:
		public:
			boolean check(any value)
				string text = value.asString() onError ""
				return text.length() >= 12 or text.contains(" ")
```

The class is created with no arguments for each check. A class of the file that does not claim `Check` is `VAL004`, and so is a name that names no class when the file has no imports.

### 4.4 Checks Across Fields

`sameAs:` and `requiredIf:` cover the two most common rules between fields; the other field may be one the block does not name. Any other rule is a whole-input check: a class that claims the capability `CheckInput`, named by the block's `check:` line. Its `checkInput` receives the whole input after the field rules and returns the errors it finds, each naming its field.

```clean
can CheckInput:
	list<ValidationError> checkInput(pairs<string, any> data)
```

```clean
class SignupConsistency can CheckInput
	functions:
		public:
			list<ValidationError> checkInput(pairs<string, any> data)
				list<ValidationError> problems = []
				string country = data["country"].asString() onError ""
				string postcode = data["postcode"].asString() onError ""
				if country == "US" and postcode.length() != 5
					problems.add(ValidationError("postcode", "custom", "postcode must have 5 digits for the US"))
				return problems
```

A class of the file that does not claim `CheckInput` is `VAL006`. `sameAs:` compares with the other field's checked value (trimmed and converted) when that field comes earlier in the block, with its input value otherwise.

### 4.5 Extending a Rule Set

`extends: Parent` makes a rule set start from another one:

- It has every field of `Parent`, in `Parent`'s order, followed by its own new fields.
- A field it names again replaces `Parent`'s rules for that field entirely, in `Parent`'s position; rules are never merged.
- When both have a `check:` line, both whole-input checks run, the parent's first.
- A rule set extends at most one other, and a chain of `extends:` never comes back to itself (`VAL009`).

```clean
validator UserRules:
	field email:
		required: true
		match: "email"
	field password:
		minLength: 8

validator AdminRules:
	extends: UserRules
	field password:
		minLength: 16
	field adminCode:
		required: true
```

`AdminRules` checks `email` as `UserRules` does, `password` with its own rule, and adds `adminCode`.

### 4.6 Messages

When a rule has no `message:`, its message is:

| Rule | Message |
|------|---------|
| `required:`, `requiredIf:` | `"{field} is required"` |
| `type: string` | `"{field} must be a string"` |
| `type: integer` | `"{field} must be a whole number"` |
| `type: number` | `"{field} must be a number"` |
| `type: boolean` | `"{field} must be true or false"` |
| `type: list` | `"{field} must be a list"` |
| `type: pairs` | `"{field} must be an object"` |
| `allowedValues:` | `"{field} must be one of: {values}"` |
| `match:` | one message per pattern, below |
| `min:` | `"{field} must be at least {min}"` |
| `max:` | `"{field} must be at most {max}"` |
| `minLength:` | `"{field} must be at least {min} characters"` |
| `maxLength:` | `"{field} must be at most {max} characters"` |
| `sameAs:` | `"{field} must match {other}"` |
| `custom:` | `"{field} is not valid"` |

| Pattern | Message |
|---------|---------|
| `email` | `"{field} must be a valid email address"` |
| `url` / `uuid` / `phone` | `"{field} must be a valid URL"` / `"… a valid UUID"` / `"… a valid phone number"` |
| `date` | `"{field} must be a date in YYYY-MM-DD format"` |
| `time` | `"{field} must be a time in HH:MM or HH:MM:SS format"` |
| `ipv4` / `hexColor` | `"{field} must be a valid IPv4 address"` / `"{field} must be a hex color like #RGB or #RRGGBB"` |
| `integer`, `numeric` | `"{field} must contain only digits"` |
| `number` | `"{field} must be a number"` |
| `alphanumeric` / `alpha` | `"{field} must contain only letters and digits"` / `"… only letters"` |
| `slug` | `"{field} must contain only lowercase letters, digits, and hyphens"` |

A `message:` may use the same placeholders: `{field}` (the field's path), `{value}` (the value checked, as text), `{min}`, `{max}`, `{values}`, `{pattern}` and `{other}`, each where its rule gives it a value: `{min}` for `min:` and `minLength:`, `{max}` for `max:` and `maxLength:`, `{values}` for `allowedValues:`, `{pattern}` for `match:`, `{other}` for `sameAs:` and `requiredIf:`. Another name in braces, or a placeholder its rule does not give, is `VAL002`. Write `\{` and `\}` for a brace that is text.

```clean
validator Ages:
	field age:
		min: 13
			message: "{field} is {value}, under {min}"
```

> **Decided:** `match:` keeps one end-user message per pattern instead of the one formula `"{field} must be a valid {pattern}"`; the other default messages follow new (decision VAL-25, gap F-4).

### 4.7 Translation

Messages are in English, or as `message:` writes them.

> **Not ported (class D):** translation through the `locale` library, the `validator.<rule>` translation keys and the request argument (new §4.7, gap VAL-27).

---

## 5. Host Interfaces

**None: the validator is plain Clean compiled into the program.**

It imports no host function and runs wherever the program runs. Same as new.

---

## 6. Library Contract

The validator is built into the compiler: there is no `plugin.toml` or `library.toml`. Its mistakes have their own codes, every one an error:

| Code | Name | Meaning |
|------|------|---------|
| `VAL001` | UnknownRule | A line under a `field` entry, or under the block header, names no rule of the validator block (also the removed `messages:` and `oneOf:` / `length:` words) |
| `VAL002` | RuleValueInvalid | A rule's value has the wrong form: `min:` with text, `type:` with an unknown type, `required: false`, a bare pattern name, a quoted valid field name, an unknown placeholder |
| `VAL003` | UnknownPattern | `match:` names no pattern of the pattern list |
| `VAL004` | CustomCheckInvalid | `custom:` names a class that does not claim the capability `Check` |
| `VAL005` | FieldNameMissing | A `field` entry has no field name, a rule is not under a `field` entry, or `checkField` names a field the block does not have |
| `VAL006` | InputCheckInvalid | `check:` names a class that does not claim the capability `CheckInput` |
| `VAL007` | NestedRulesUnknown | `rules:` names no `validator` block |
| `VAL008` | RulesConflict | A field combines rules that cannot both hold: `default:` with `required: true`, `items:` without `type: list`, `rules:` without `type: pairs`, a rule on the wrong type, a rule written twice, `sameAs:` / `requiredIf:` under `items:` |
| `VAL009` | ExtendsInvalid | `extends:` names no `validator` block, appears twice, or a chain of `extends:` comes back to its own block |

The removed forms are errors that name the new one: the `validate name:` block and the `name.check input:` statement are `SYN002`, a `validator.*` function call is `FUNC001`. `cln migrate --rule validator-block` rewrites an old block that nothing else uses; a block with uses, a `custom:` function and a block inside a function are to-dos.

> **Decided:** one code per validator mistake, `VAL001`–`VAL009`, and no silent drops (decision VAL-32).

> **Not ported (class D):** the `library.toml` manifest with `[handles] blocks` and `diagnosticPrefix` (gap VAL-33).

---

## 7. Examples

**A form that shows errors beside each field, and a field checked as it is typed.**

`createAccount`, `showFieldError`, `showError` and `showValid` stand for the application's own functions; here they print.

### 7.1 A Form, with Errors Beside Each Field

```clean
validator SignupRules:
	field email:
		required: true
		match: "email"
	field password:
		required: true
		minLength: 8
	field confirmPassword:
		required: true
		sameAs: "password"

start:
	submitSignup({email: "ada", password: "secret", confirmPassword: "other"})

functions:
	void createAccount(pairs<string, any> account)
		print("account created")

	void showFieldError(string field, string message)
		print("{field}: {message}")

	void submitSignup(pairs<string, any> form)
		ValidationResult result = SignupRules.check(form)
		if result.ok
			createAccount(result.value!)
			return
		iterate field in ["email", "password", "confirmPassword"]
			list<ValidationError> problems = result.errorsFor(field)
			if not problems.isEmpty()
				showFieldError(field, problems[0].message)
```

### 7.2 Checking One Field as It Is Typed

```clean
validator SignupRules:
	field email:
		required: true
		match: "email"

start:
	onEmailTyped("ada@")

functions:
	void showError(string message)
		print(message)

	void showValid()
		print("ok")

	void onEmailTyped(string typed)
		ValidationResult check = SignupRules.checkField("email", typed)
		ValidationError? problem = check.firstError
		if problem isnt none
			showError(problem!.message)
		else
			showValid()
```
