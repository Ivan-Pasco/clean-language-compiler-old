# State Management

**Status:** Old toolchain (compiler 0.33.202)
**Mirrors:** new specs `language/state.md` (working specs copied 2026-12-04)
**Audience:** Clean programmers keeping data that outlives a function call
**Scope:** Declaring, reading, changing, watching, deriving and resetting state, and which file may change it
**Related:** [Modules and Imports](modules.md), [Functions](functions.md), [Errors](errors.md)

**In short:** state is data declared in a file's `state:` block that lives for the whole run of the program, while a variable ends with its function. State is changed by plain assignment, the changes are applied one at a time in order, and `watch` blocks react to them. State lives in memory only and is not saved to disk. State is private to its file unless it is listed under `public:` inside `state:`; an importing file may read and watch public state, and changes it only through the owner's public functions.

## State Declaration

**State variables are declared in a `state:` block at the top level of a file.** This file-level state persists for the whole run of the program, until it is reset.

```clean
start:
	print(count)

state:
	integer count = 0
	string username = ""
	boolean isLoggedIn = false
```

`start:` comes before `state:` in the old toolchain (the place batch 1 kept), so every example here puts it there.

**Rules:**
- State is declared at the top level of a file. A `state:` block inside a function is a syntax error (`SYN002`). A UI screen that keeps its own data is a file of its own with its own `state:`: the `screen Name:` block was removed (`SYN002`, ``screen` blocks were removed: move screen `Home` to a file of its own...``; `cln migrate` lists it as a to-do, rule `screen-block`).
- A file has at most one top-level `state:` block; a second one is `SYN002` ("a file has at most one `state:` block").
- State is **private to its file** by default. Declarations inside a `public:` sub-section of `state:` can be used by files that import this one; reading or writing private state from another file is `SEM005`. A `state:` block has at most one `public:` section; a second one is `SYN002`.
- Initial values are required for all state variables. A missing one fails to parse (`SYN002` "Expected Assign, found Dedent"; new names no code for this, gap STA-01). The initial value may be any expression, including a call to a function of the file.
- State names are unique within a file, and may not repeat the name of a function or another top-level symbol (`SEM003` "State variable 'count' conflicts with existing symbol").
- State lives in memory for the lifetime of the program. It is not automatically persisted to disk.
- The compiler recognizes state and checks its use; the runtime enforces it.

> **Decided:** state is private unless it is under `state: public:`; public state is readable and watchable by importing files (decision 3.3, STA-03). Whether an importer may change it is the State Ownership note below.

## State Access

**Access state directly by name.** Inside its file a state variable is used by its plain name; no prefix is needed.

```clean
start:
	showStatus()

state:
	integer count = 0
	string username = ""

functions:
	void showStatus()
		integer current = count
		string name = username
		print("User: " + name + ", Count: " + current.toString())
```

From another file, public state is reached the same way as a public function: `cart.count` after `import: app/cart`. See [Modules and Imports](modules.md).

## State Mutation

**Change state with ordinary assignment.** State changes are processed in order, one at a time, so they never race.

```clean
start:
	increment()
	increment()
	print(count)
	resetCount()
	print(count)

state:
	integer count = 0

functions:
	void increment()
		count = count + 1

	void resetCount()
		count = 0
```

Assigning a value of the wrong type is `SEM001`, as for any variable.

## State Ownership

**State belongs to the file that declares it, and only that file changes it.** Only state under `state: public:` is visible to an importing file, which may read and watch it. Assigning it (`cart.count = 10`), writing one of its elements (`cart.items[0] = "x"`) or changing it in place (`cart.items.add("x")`) from another file is `STATE007` ("state `count` belongs to `cart`; change it through that file's functions").

```clean
// file: app/cart.cln
state:
	integer changes = 0
	public:
		list<string> items = []
		integer count = 0

functions:
	public:
		void addItem(string item)
			items.add(item)
			count = count + 1
			changes = changes + 1
```

```clean
// file: main.cln
import:
	app/cart

start:
	cart.addItem("book")      // the owner changes its state
	print(cart.count)         // reading public state is allowed
```

Here `cart.changes` is private: `print(cart.changes)` in `main.cln` is `SEM005`.

`reset` works only on the file's own state. `reset cart.count` does not parse (`SYN002`).

## Observing State Changes

**A `watch` block runs automatically after the state it names changes.** It runs after **every** assignment to the watched variable, even when the new value equals the old one, and after `reset` of that variable or `reset state`.

```clean
start:
	increment()          // prints: Count changed to: 1
	count = 1            // prints: Count changed to: 1 (same value, the watch still runs)
	reset count          // prints: Count changed to: 0

state:
	integer count = 0

functions:
	void increment()
		count = count + 1

watch count:
	print("Count changed to: " + count.toString())
```

What counts as a change:
- Every assignment, `reset`, a call that changes a list or pairs in place (`items.add(x)`, `items.remove(0)`) and an index assignment (`items[0] = x`, `ages["a"] = 2`) run the watch, even when the value stays the same.
- Setting the declared starting value when the program starts is not a change: no watch runs for it.
- A change made inside a watch (to its own variable or to other state) is queued: the watches it asks for run after the current watch ends, in order, and read the values state has then. A watch that keeps changing state stops the program with the run-time error "watch loop: the watches keep changing state (more than 10000 watch runs after one change)".

Targets:
- A watch target must be a state variable (`SCOPE004` "Watch target 'local' is not a state variable") or a computed value. A watch on a computed value runs after a change to any state the computed value reads (directly or through other computed values; a body that calls a function of the program counts as reading all state).
- An importing file watches another file's public state by the name it uses everywhere else: `watch cart.count:` after `import: app/cart`. The bare `watch count:` is then `SEM002` ("Variable 'count' is not in scope"), as any other use of the short name.
- `watch` has a fixed place at the top level: after `functions:` and before `tests:` ([File Structure](syntax/file-structure.md)); out of place is `SYN007`. It may not sit inside the `state:` block (`SYN002`).

> **Decided:** every change runs the watch — assignment, reset, in-place change and index write — and a computed value can be watched (decisions STA-10, STA-12). Another file's state is watched as `watch cart.count:` (decision STA-06).

> **Decided:** a change made inside a watch is queued and its watches run after the current one ends; a runaway loop is a run-time error (decision STA-11).

**One `watch` block can name several state variables,** as a list in parentheses. Writing them separated by spaces (`watch firstName lastName:`) is a syntax error (`SYN002` "Expected ':' after the watch target").

```clean
start:
	firstName = "Ada"        // prints: Name changed
	lastName = "Lovelace"    // prints: Name changed

state:
	string firstName = ""
	string lastName = ""

watch (firstName, lastName):
	print("Name changed")
```

## Computed State

**Computed state is a read-only derived value that is automatically re-evaluated when its dependencies change.** Declare computed values inside a `computed:` block within `state:`.

```clean
start:
	setName("Alice", "Smith")
	print(fullName)    // prints: Alice Smith

state:
	string firstName = ""
	string lastName = ""

	computed:
		string fullName
			return firstName + " " + lastName

functions:
	void setName(string first, string last)
		firstName = first
		lastName = last
```

**Rules:**
- Computed state is **read-only** — assigning it is `STATE004` ("Cannot assign to computed state variable 'fullName': it is read-only"). `reset fullName` is `SEM002`.
- The value is always current when read: after a dependency changes, the next read gives the new value, including when the body calls a function of the file.
- **Circular dependencies between computed state variables are a compile error** (`STATE003` "Circular dependency in computed state: 'a' depends on itself", with the chain `a → b → a` in the help).
- The type of the computed body must match the declared type (`STATE003` "Computed state 'total' body returns string, expected integer", reported at the body's `return`).
- The body gives its value with `return`; a last line that is a value is `FUNC004` ("A function returns its result with `return`"), which `cln migrate` rewrites.
- The body only reads state: assigning a state variable, writing one of its elements or changing it in place (`items.add(x)`) is `STATE009` ("Computed state 'fullName' changes state variable 'first'").

> **Decided:** a computed body may not change state (decision STA-14).

> **Decided:** a computed body writes `return` like a function (decision 2.5 of batch 2, STA-13).

## State Invariants (`always:`)

**An `always:` block at the end of `state:` lists conditions the file's state keeps at all times.** They are checked right after every change to the state — an assignment, an element write (`items[0] = x`), a `reset` — before any `watch` reacts to it. A false condition is a contract failure: the program prints the violation and stops (`RUN005`); `onError` does not catch it.

```clean
start:
	deposit(5)
	withdraw(9)                // stops: balance would be -4
	print("not reached")

state:
	integer balance = 0
	integer limit = 100

	always:
		balance >= 0
		balance <= limit

functions:
	void deposit(integer amount)
		balance = balance + amount

	void withdraw(integer amount)
		balance = balance - amount
```

```text
error[RUN005]: Contract violation: always failed in state after balance changed
  Expression: balance >= 0
  Actual: balance = -4
```

**Rules:**
- `always:` is the last part of `state:`; one condition per line, each a boolean (`STATE008`).
- The conditions name the state; a local variable with the same name does not hide it.
- A condition has no side effects (`CLASS010`), like every contract.
- The starting values are not checked; the first change is.
- `stripChecks` (`stripChecks: true` in the package manifest, or `cln compile --release`) removes the checks.
- `guard <condition> else "message"` under a state variable and a `rules:` block in `state:` are `SYN002`; write the condition under `always:`.

> **Decided:** `guard` and state `rules:` are replaced by an `always:` block in `state:`, checked after every change (decision 3.4, STA-16, STA-17). This also settles issue #112 (a rejected `guard` stopped the program).

## State Reset

**`reset` returns state to its initial value.** `reset name` resets one state variable; `reset state` resets all state of the file. Both run the matching `watch` blocks.

> **Decided:** `reset state` resets all state of the file; with screens gone a file is the only scope state has (gap STA-07; new's "all state in scope" was sent back as feedback).

```clean
start:
	count = 7
	username = "bob"
	clearCount()
	print(count)                // prints: 0
	clearAll()
	print(username.length())    // prints: 0

state:
	integer count = 0
	string username = ""

functions:
	void clearCount()
		reset count

	void clearAll()
		reset state
```

`reset` of a name that is not a state variable (a local variable, a computed value, an unknown name) is `SEM002` ("'reset x' names no state variable").

## State with Background Tasks

**Background functions can update state when they complete.** Their updates stay sequential, so they never race. A function started with `background` runs after the current code, and the watch for any state it changes runs then.

Errors in background tasks do not reach the caller, so a background function that updates state handles its errors itself with `onError`, so cleanup happens even on failure (see [Errors](errors.md)).

## Summary

| Syntax | Purpose |
|--------|---------|
| `state:` (top level) | File-level state, private to its file |
| `state:` → `public:` | State that importing files may read (and, in old, change) |
| `fieldName` | Access state by name |
| `fieldName = value` | Mutate state |
| `watch fieldName:` | React to state changes |
| `watch (a, b):` | React to multiple state changes |
| `watch cart.count:` | React to another file's public state |
| `computed:` | Define derived state |
| `always:` (end of `state:`) | State invariants, checked after every change |
| `reset fieldName` | Reset to initial value |
| `reset state` | Reset all state of the file |
