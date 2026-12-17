# Deferred Calls

**Status:** Old toolchain (compiler 0.33.212)
**Mirrors:** new specs language/async.md (working specs copied 2026-12-04)
**Audience:** Clean programmers who need work to run in the background
**Scope:** The `start` expression, `later` bindings, `background` calls, and how failures in background tasks behave
**Related:** [Functions — Background Functions](functions.md#background-functions), [Error Handling](errors.md)

**In short:** `later T name = start f()` puts the call `f()` off and the program carries on. The call runs the first time the program reads `name`. `background f()` puts a call off and drops its result; it runs after the entry point (`start:`, a request handler or an event handler) returns. A program runs one task at a time: "in the background" means *later*, never *at the same time* as other code. Clean has no `async` functions and no `await`: a call is deferred where it is made, never by marking the function.

Two words are used throughout:

- A **future** is a placeholder for a value that does not exist yet. A `later` binding holds one until its call has run.
- To **block** is to stop and wait. In the old toolchain nothing truly waits: reading a `later` name simply runs its call there, if it has not run yet.

All examples use tab indentation and put `start:` before `functions:`, as the old compiler requires. They were run with the old `clean-server`; `cln run` cannot load async programs (`unknown import env::_async_fire_slot`).

## Two Uses of the `start` Keyword

**The keyword `start` has two unrelated meanings, told apart by where it is written.**

| Context | Syntax | Purpose |
|---------|--------|---------|
| Entry point | `start:` | The block where the program begins (top level only) |
| Start expression | `later T name = start functionCall()` | Marks the call that `later` puts off |

A `start` at the beginning of a statement line (`start work()`) is `SYN002` "Unsupported statement type: Start".

## Start Expression

**`start` before a call, as the value of a `later` declaration, puts that call off until its result is read.**

```clean
start:
	later string data = start fetchData("url")
	print("Working...")
	print(data)

	background logAction("login")
	print("done")

functions:
	string fetchData(string url)
		return "payload from " + url

	void logAction(string what)
		print("logged " + what)
```

This prints `Working...`, `payload from url`, `done`, `logged login`.

- `later T name = start f()` binds a future to `name`. The type `T` is written like in every declaration, and the call's result is checked against it (`SEM001` when it does not fit). A name already declared in the same scope (a variable or another `later`) is `SCOPE002` ("Variable 'x' is already declared in this scope").
- The receiver and the arguments are evaluated right away, where the line stands. Only the call itself is put off.
- Reading `name` runs `f()` there if it has not run yet. Every read gets the same value. Assigning to `name` first runs the call, then replaces the value.
- `background f()` puts `f()` off and discards its result, whatever its return type. No future is created.
- Every call not yet run — each `background` call and each `later` never read — runs in the order written once the current entry point returns. This holds for `later` and `background` lines inside functions too: they run after `start:` ends, not after the function ends. A request's response is sent without waiting for them.

> **Decided:** the type is written, `later T name = start f()` (ASY-01).

> **Not ported (class D):** new starts the call at once on the runtime's scheduler, independently of the starter, and a read waits for it to finish. Old runs nothing until the read or until the entry point returns, one task at a time; real concurrency needs the new runtime's scheduler. Programs that do not depend on timing give the same results. Gap ASY-02.

The forms around it are fixed:

- A `later` without a type is `SYN002` ("A `later` declaration names its type: write `later T x = start f()`").
- A `later` value that is not started, `later integer n = f()`, is `SYN002` ("A `later` value is a started call").
- `start` is only the value of a `later` declaration: `integer n = start double(4)` and `background start f()` are `SYN002` ("`start` only gives a `later` its value"). `cln migrate` writes the type and `start`, and removes a `start` elsewhere (the call already ran right away there).
- `start` and `background` go before a function call: `later integer x = start 3 + 4` and `background 3 + 4` are `SYN002` ("`start` goes before a function call: only a call can run in the background or later").
- A `later` needs a value: `later integer x = start logLine()` on a `void` call is `SEM001` ("`later x` needs a value, but this call returns nothing"); run it with `background logLine()` instead.

> **Decided:** `start` is required in a `later` declaration and valid nowhere else (ASY-07, ASY-08).

## Background Functions

**There is no background mark on a function. Work runs in the background only when the call says `background f()`.**

```clean
start:
	background syncCache()
	print("after")

functions:
	void syncCache()
		print("cache synced")
```

This prints `after`, then `cache synced`. Writing `void syncCache() background` is `SYN002` ("A function cannot be marked `background`: write `background f()` where you call it").

> **Decided:** only the call-site form exists (decision 2.7 of batch 2, ASY-03).

## Background Task Error Handling

**Errors in background tasks do not reach the code that started them, but they are never silent.** A failing task stops and the rest of the program goes on. The task calls the host function `_async_task_failed(name, message)`, which logs the failure on stderr: `[ERROR] background task '<name>' failed: <message>` (clean-server 1.9.131 and later, the browser runtimes, the test runner).

A `later` call can carry a one-line `onError` fallback value, written where `start` is used:

```clean
start:
	later integer count = start countUsers() onError 0
	print(count)

functions:
	integer countUsers()
		error("database offline")
		return 10
```

This prints `0`. The fallback must have the call's type (`onError "none"` on an `integer` call is `SEM001`). Without `onError` on the `later` line, the failure surfaces at the first read of the name, as an ordinary failure there: `onError` on the read handles it, otherwise it goes on like any other failure.

```clean
start:
	later integer count = start countUsers()
	integer n = count onError -1
	print(n)              // prints -1 (and the host logs the failed task)
```

> **Decided:** a failed `later` with no `onError` surfaces at the first read; a failed task is always logged (decision ASY-06, issue #137).

An `api.*` request (frame.client) has no fallback value; a request that gets no response is handled by an `onError:` block on its `later` line, which runs instead of the lines after it ([Client §4.1](../libraries/client.md#41-deferred-requests-start-later-and-the-result-object)).

**A `later` line can also take an `onError:` block.** The block runs when the call fails, and it must leave (`return`, `break`, `continue` or `error(...)`), like any block whose value is used. With a block, the call runs at the `later` line and the name holds its value after it (decision ASY-05):

```clean
functions:
	void report()
		later integer count = start countUsers() onError:
			print("count failed: " + error.message)
			return
		print(count)
```

The form needs the type: `later x = start f() onError:` is `SYN002`.

**`onError` attaches to a `background` call where it starts**, in either form (decisions ASY-04, ERR-18). The handler runs inside the task when the call fails, and `error` is the task's failure:

```clean
start:
	background sendReport() onError:
		print("report not sent: " + error.message)
	background sync() onError print(error.message)
```

A `return` in the handler ends the task; `break` and `continue` are `SEM024`. A handled failure is not logged.

**A `loading` flag set around background work is cleared in an `onError` block too.** The failure can be handled where it happens, inside the function:

```clean
start:
	background fetchUser(0)
	background fetchUser(42)
	print("started")

state:
	string username = ""
	boolean loading = false

functions:
	void fetchUser(integer id)
		loading = true
		string name = loadName(id) onError:
			loading = false
			print("fetch failed, loading = " + loading.toString())
			return
		username = name
		loading = false
		print("user " + username)

	string loadName(integer id)
		if id <= 0
			error("Failed to fetch user")
		return "user" + id.toString()
```

This prints `started`, `fetch failed, loading = false`, `user user42`. Without the `onError` block, a failed `loadName` would leave `loading` set to `true` and the UI stuck in a loading state.

State variables may be used in a `background` line. The argument is taken where the line stands: after `count = 5`, `background report(count)`, `count = 6`, the report still sees `5`. Because one task runs at a time, there is no unsafe shared access.
