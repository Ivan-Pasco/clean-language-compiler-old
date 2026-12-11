# Jobs

**Status:** Old toolchain (compiler 0.33.220, clean-server 1.9.141, frame.jobs 2.0.0)
**Mirrors:** new specs `components/framework/libraries/jobs.md` (working specs copied 2026-12-04)
**Audience:** Application developers; server host implementors.
**Scope:** The `frame.jobs` plugin: background jobs, retries and schedules.
**Old sources:** `clean-framework/plugins/frame.jobs/` (plugin.toml, `src/main.cln`, `patterns/`), `foundation/spec/framework/grammar/frame-jobs.ebnf`, `foundation/docs/archive/companions/framework-plugins/jobs.md`, host code `clean-server/src/jobs.rs` and `clean-server/src/bridge.rs`.
**Plugin:** `frame.jobs` (version 2.0.0)

---

## 1. Purpose

**`frame.jobs` runs work in the background, retries it when it fails, and runs tasks on a schedule.**

- `frame.jobs` provides background job processing and cron scheduling for Clean Language server applications. Jobs are declared as named handlers inside `jobs:` blocks.
- The plugin turns each handler into a function `__job_handler_<name>` and adds a `_job_register(...)` (or `_schedule_cron(...)`) call to program start. `clean-server` keeps the queue, runs a worker loop inside the same process (polled every second) and calls the handler function.
- Schedules are kept in memory by the same server process, which fires them.

```clean
libraries: server, jobs

jobs:
	sendWelcomeEmail:
		retry:
			maxAttempts: 3
			backoff: exponential
			delay: 5
		string address = job.args
		email.send(address, "Welcome!", "<p>Welcome to our service.</p>", "Welcome to our service.")

endpoints:
	POST "/register":
		string address = req.form["email"] default ""
		string jobId = queue.enqueue("sendWelcomeEmail", address)
		return server.json({jobId: jobId})
```

> **Decided:** `delay` and `timeout` stay whole seconds — durations are not ported (class D, batch 1 Group 3, gap JOB-02).

> **Not ported (class D):** a separate worker host and the `clean:jobs` bridge (gap JOB-20).

**Goals:**
- Asynchronous task execution outside the HTTP request/response cycle.
- Fixed or exponential retry backoff.
- Cron scheduling for periodic tasks.
- Inspect and cancel jobs by ID.

---

## 2. Library Scope

**Jobs live in `app/jobs/`; the plugin runs only in `clean-server`.**

```text
app/jobs/           // owned by frame.jobs
  welcome.cln       // Welcome email job
  digest.cln        // Daily digest scheduled job
  reports.cln       // Report generation jobs
```

- plugin.toml declares `[paths] owns = ["app/jobs"]`, `auto_create = true`, `implicit_import = true`: files there are processed by the plugin and need no import (not verified in a project build; a `jobs:` block in any other file also compiles, with no warning).
- The old docs say each file holds one `jobs:` block, but a file with two blocks compiles, and so do two handlers with the same name (see gap report).
- The program names the library in its `libraries:` line (`jobs`, usually with `server`: `libraries: server, jobs`).
- Every `queue.*`/`job.*` bridge is tagged `hosts = ["server"]`.

> **Not ported (class D):** `clean.toml [dependencies]`/`[folders]` and the `server`/`worker` worlds (gaps JOB-20, JOB-21). The program names the library on its `libraries:` line (batch 1 2.2).

---

## 3. Blocks and API

**One `jobs:` block holding job handlers and `schedule` entries, plus the `job.*` context calls and the `queue.*` functions.**

### 3.1 The `jobs:` Block

```clean
libraries: server, jobs

functions:
	string buildReport(string reportId)
		return "report " + reportId

jobs:
	sendWelcomeEmail:
		retry:
			maxAttempts: 3
			backoff: exponential
			delay: 5
		timeout: 30
		queue: "email"
		string address = job.args
		email.send(address, "Welcome!", "<p>Welcome to our service.</p>", "Welcome to our service.")

	generateReport:
		retry:
			maxAttempts: 2
			backoff: fixed
			delay: 10
		timeout: 120
		string reportId = job.args
		string built = buildReport(reportId)
		job.succeed("{\"reportId\": \"" + reportId + "\"}")
```

### 3.2 Job Handler Format

```clean
libraries: server, jobs

jobs:
	handlerName:
		retry:
			maxAttempts: 3
			backoff: fixed
			delay: 1
		timeout: 0
		queue: "default"
		// handler body — any Clean statements
		// job.args, job.id, job.attempt, job.scheduledAt are available
		print("working")
```

All configuration lines are optional and come before the body:

| Field | Default | Description |
|-------|---------|-------------|
| `retry: maxAttempts` | `1` | Total attempts before the job is marked failed, 1 to 100. Without a `retry:` block a job runs once: a failed attempt is final |
| `retry: backoff` | `fixed` | `fixed` or `exponential`; anything else is `FRAME-JOBS-E007` |
| `retry: delay` | `1` | Base delay, whole seconds |
| `timeout` | `0` | Whole seconds each attempt may run; a handler still running then is stopped and the attempt counts as failed (`queue.result` reads `Job handler ... timed out after N ms`). `0` means the worker ceiling, 300 seconds |
| `queue` | `"default"` | Queue name; quoted or bare. Each named queue is worked on its own, so a long job in one queue does not hold up the jobs of another; inside a queue jobs run one at a time |

- **Names.** A handler or schedule name is an identifier (`[A-Za-z_][A-Za-z0-9_]*`, checked by the plugin, `FRAME-JOBS-E004`/`E002`). The name is used exactly as written by `queue.enqueue`; `send-mail:` is rejected.
- **Times are whole seconds.** `delay: 5s` or `timeout: 2min` fail with `FRAME-JOBS-E007` ("must be a whole number of seconds").
- **Retry policy.** The settings are registered once at start with `_job_register(name, handler, maxAttempts, backoff, delay, timeout, queue)` and copied into each job when it is enqueued.
- Unknown keys under `retry:` are `FRAME-JOBS-E007`; a `maxAttempts` outside 1–100 (`0`, `500`) is `FRAME-JOBS-E007`.
- **One block per file.** A file may declare one `jobs:` block; a second one in the same file is `FRAME-JOBS-E009`, which names the file and the line of the second block and the line of the first. `jobs:` blocks in different files are fine. The plugin learns the file from the compiler (the reserved block attributes `__file` and `__line`).
- **Unique names.** A job or schedule name may be declared once in the whole application — in one `jobs:` block or across blocks and files. A second declaration is `FRAME-JOBS-E008` ("job `report` is declared twice").

> **Decided:** no `retry:` block means one attempt; `maxAttempts` is 1 to 100 (decision 04-libraries JOB-03).

> **Not ported (class D):** `duration` literals for times (batch 1 Group 3, gap JOB-02), the worker ceiling as a worker setting (JOB-05) and lowercase/kebab manifest names (JOB-04).

#### 3.2.1 Retry Configuration

```clean
libraries: server, jobs

jobs:
	flaky:
		retry:
			maxAttempts: 5
			backoff: exponential
			delay: 2
		print("try")
```

With `backoff: exponential` and `delay: 2`, the waits between attempts are 2 s, 4 s, 8 s, 16 s (`delay * 2^(attempt-1)`, capped at 24 hours).

With `backoff: fixed` and `delay: 5`, every retry waits 5 s.

### 3.3 Handler Context

Inside a job handler body these values describe the current job (decision JOB-01):

| Value | Type | Description |
|------------|------|-------------|
| `job.id` | `string` | UUID of the running job (`""` inside a `schedule` body) |
| `job.args` | `string` | Text passed to `queue.enqueue()` (JSON by convention) |
| `job.attempt` | `integer` | 1-based attempt number |
| `job.scheduledAt` | `integer` | Unix seconds the job was scheduled for: its enqueue time, or the time given to `queue.enqueueAt`; the same on every retry. Inside a `schedule` body, the firing minute (JOB-07) |

They are values: `job.args()` is `FUNC001` ("`job.args` is read like a field: write `job.args` without brackets"); `cln migrate` rewrites the old call form.

#### 3.3.1 Controlling Execution

| Function | Signature | Description |
|----------|-----------|-------------|
| `job.retryAfter(seconds)` | `(integer)` | Ends this attempt and retries the job after `seconds` instead of the backoff; on the last attempt the job is `failed` |
| `job.fail(reason)` | `(string)` | Ends the job as `failed` with `reason`; no more retries |
| `job.succeed(result)` | `(string)` | Ends the job as `succeeded`; `queue.result` gives `result` |

- Each call ends the handler at once: no line after it runs, and the call is the job's outcome (decisions JOB-08, JOB-09). The host stops the handler after recording the outcome; that stop is not a failure, and an `onError` in the handler does not catch it.
- A handler that returns normally without calling one succeeds with an empty result.
- Outside a job (an endpoint, a `schedule` body) the three calls log a warning and do nothing.
- `cln migrate` deletes the `error(...)` that used to follow `job.retryAfter(n)` and the `return` after `job.fail(reason)`; they can no longer run.

### 3.4 Enqueuing Jobs

```clean
libraries: server, jobs

jobs:
	sendDigest:
		print(job.args)

endpoints:
	POST "/digest/:id":
		// Immediate execution
		string jobId = queue.enqueue("sendDigest", req.params.id)

		// Deferred execution (Unix timestamp in seconds)
		integer tomorrow = time.unixSeconds() + 86400
		string digestId = queue.enqueueAt("sendDigest", req.params.id, tomorrow)
		return server.json({now: jobId, tomorrow: digestId})
```

- Both return the job's UUID text.
- The arguments are text (`queue.enqueue("j", 42)` is `SEM001`).
- A job name written as a string literal that no `jobs:` block of the program declares is a compile error at the call: `SEM002` "queue.enqueue: no job named 'sendDigst' is declared in a jobs: block". A name computed at run time that no block registers raises that error when the call runs (handle it with `onError`).

> **Decided:** an unknown literal job name is a compile error, any other unknown name a run-time failure (decision JOB-10).


### 3.5 The `schedule` Declaration

```clean
libraries: server, jobs

jobs:
	schedule dailyDigest "0 8 * * *":
		string id = queue.enqueue("sendDigest", "all")

	sendDigest:
		print(job.args)
```

- Form: `schedule <identifier> "<cron>":`. The plugin checks the whole expression at compile time (fields, names, ranges, §4.2.1) with the rules the server applies; an invalid one is `FRAME-JOBS-E002`, for example `schedule nightly: "0 8 * * 9" — day-of-week `9` is outside 0-7`.
- At start the program calls `_schedule_cron(name, cron, "__job_handler_<name>")`.
- The server keeps schedules in memory per process; each running server fires its own copy. There is no catch-up for firings missed while the server was down.
- A schedule body is called directly, not as a job: no retries, no job ID, no result; `job.scheduledAt` is the firing minute.
- A schedule exists only as its declaration: removing a schedule means removing its entry. `schedule.cron(...)` and `schedule.cancel(...)` were removed (decision JOB-13); a call is `FUNC001` ("`schedule.cron` was removed: write a `schedule <name> "<cron>":` entry in a jobs: block"), and `cln migrate` lists each as a to-do.

| Expression | Meaning |
|------------|---------|
| `"0 8 * * *"` | Daily at 08:00 UTC |
| `"*/15 * * * *"` | Every 15 minutes |
| `"0 0 * * 1"` | Every Monday at midnight UTC |
| `"0 */4 * * *"` | Every 4 hours |

> **Not ported (class D):** schedules registered with the `clean:jobs` bridge, fired once for the whole application and run as jobs (gaps JOB-11, JOB-12).

### 3.6 Inspecting Jobs

```clean
libraries: server, jobs

jobs:
	work:
		print("x")

endpoints:
	GET "/jobs/:id":
		string id = req.params.id
		string status = queue.status(id)
		string result = queue.result(id) default ""
		string reason = queue.error(id) default ""
		boolean cancelled = queue.cancel(id)
		return server.json({status: status, result: result, error: reason, cancelled: cancelled})
```

- `queue.status(id)` returns `"pending"`, `"running"`, `"succeeded"`, `"failed"`, `"cancelled"`, or `"not_found"` for an unknown ID.
- `queue.result(id)` returns `string?`: the `job.succeed` text of a succeeded job (`""` when it returned normally), `none` for any other status.
- `queue.error(id)` returns `string?`: why a failed job failed (the `job.fail` reason or the error of its last attempt), `none` for any other status.
- `queue.cancel(id)` affects only a `pending` job: it returns `true` when this call cancelled it, `false` when the job is unknown or no longer pending.
- A cancelled job's status reads `"cancelled"`, with or without a database. Finished jobs stay in memory when there is no database.

> **Decided:** the status word is `"succeeded"` (decision JOB-14).


> **Decided:** `queue.result` is `string?`, and a failed job's reason is `queue.error(id)` (decision JOB-15).

---

## 4. Semantics

**An unhandled error means "retry"; cron runs in UTC; one server process runs everything.**

### 4.1 Error Handling

If a handler stops with an error (an `error(...)` call, a trap such as divide by zero), the server counts the attempt as failed and schedules the next one with the backoff. When all attempts are used, the job is `failed` and `queue.error` gives the error text.

```clean
libraries: server, jobs

functions:
	boolean chargeCard(string paymentId)
		return paymentId.length() > 3

jobs:
	processPayment:
		retry:
			maxAttempts: 3
			backoff: exponential
			delay: 10
		string paymentId = job.args
		boolean ok = chargeCard(paymentId)
		if not ok
			if job.attempt < 3
				job.retryAfter(30)
			job.fail("Card charge failed after 3 attempts")
		job.succeed("{\"paymentId\": \"" + paymentId + "\", \"charged\": true}")
```

`job.retryAfter(30)` ends the attempt and retries in 30 seconds; `job.fail(...)` ends the job; neither needs an `error(...)` or `return` after it.

### 4.2 Scheduling Semantics

#### 4.2.1 Cron Expression Format

Five fields: `minute hour day-of-month month day-of-week`.

| Field | Range | Special |
|---|---|---|
| minute | 0–59 | `*`, `*/n`, `a,b,c`, `a-b` |
| hour | 0–23 | same |
| day-of-month | 1–31 | same |
| month | 1–12, or `jan`–`dec` | same |
| day-of-week | 0–7 (0 and 7 = Sunday), or `sun`–`sat` | same |

- Names are case-insensitive and work in lists and ranges (`mon-fri`, `jan,jul`). A step also works over a range (`8-18/2`); `*/n` counts from the field's lowest value (`*/10` in day-of-month is 1, 11, 21, 31).
- All expressions are evaluated in **UTC**.
- Every value must lie in its field's range, names only in their own field, and a range must not run backwards; a step is a whole number ≥ 1 (`*/n`, `a-b/n`, `a/n`). `"0 8 * * 9"`, `"60 * * * *"`, `"0 0 * mon *"` and `"5-1 * * * *"` are compile errors (`FRAME-JOBS-E002`); `"0 8 * * mon-fri"` compiles.
- When both day-of-month and day-of-week are restricted (not `*`), a minute matches when **either** matches, as in classic cron: `"0 0 1 * 1"` fires on the 1st of each month and on every Monday (gap JOB-17, F item JOB-F6).
- A schedule fires exactly once per matching minute.


#### 4.2.2 Execution Guarantees

| Property | Old behavior |
|---|---|
| Cron firing | In-process timer; missed firings (server down) are not run later. Each server process fires its own copy |
| Enqueued job | Stored in memory, and also in the `__clean_jobs` SQLite table when the server's database is SQLite. A job `running` at a crash is reset to `pending` on restart, so it may run twice — handlers should be idempotent. Without SQLite, jobs are lost on restart |
| Concurrent runs | Each queue runs its jobs one after another (up to 20 picked per one-second poll); different queues run at the same time; a schedule's own runs do not overlap |
| Ordering | Within a queue: by scheduled time, then enqueue time |

> **Not ported (class D):** at-least-once with catch-up and one firing for the whole application, from the durable bridge (gaps JOB-12, JOB-19).

#### 4.2.3 Backoff Strategies

`fixed` — every retry waits exactly `delay`.

`exponential` — each retry doubles the previous wait:

| Attempt | Wait | Example (`delay: 2`) |
|---|---|---|
| 1 → 2 | `delay` | 2 s |
| 2 → 3 | `delay * 2` | 4 s |
| 3 → 4 | `delay * 4` | 8 s |

Each wait is capped at 24 hours. `job.retryAfter(n)` ends the attempt and replaces the computed wait for the next attempt only.

> **Not ported (class D):** the cap as the worker setting `worker.retryDelayMaxMs` (default one hour); old keeps its fixed 24-hour cap (gap JOB-05).

#### 4.2.4 Choosing a Strategy

| Use case | Strategy |
|---|---|
| Transient network errors | `exponential`, `delay: 1`, `maxAttempts: 5` |
| Rate-limited APIs | `fixed`, `delay: 60`, `maxAttempts: 10` |
| Heavy work needing manual intervention | `fixed`, `delay: 300`, `maxAttempts: 2` |

---

## 5. Configuration

**There is no jobs configuration; storage follows the server's database.**

- No configuration file or block selects a backend. `clean-server` keeps jobs in memory and writes them through to SQLite when it is started with a SQLite database (`--database sqlite://app.db` or `DATABASE_URL`); other databases or none mean memory only.
- Finished jobs are kept in the table for 7 days (fixed in the server) and then removed.

### 5.1 Job Storage

Jobs live in the `__clean_jobs` table of the server's SQLite database, created by the server at start. A program that uses `frame.jobs` with no database still compiles and runs.

> **Not ported (class D):** `clean.toml [jobs] backend` with `CFG005`, and jobs kept outside application tables (gap JOB-20).

---

## 6. Host Interfaces

**`frame.jobs` lowers onto `_job_*` and `_schedule_*` bridge imports that `clean-server` implements.**

| Plugin surface | Bridge import |
|---|---|
| `jobs:` entries | `_job_register(name, handler, maxAttempts, backoff, delaySeconds, timeoutSeconds, queue)` in start |
| `schedule` entries | `_schedule_cron(name, cron, handler)` in start |
| `queue.enqueue`, `queue.enqueueAt` | generated `__jobs_enqueue` / `__jobs_enqueue_at`, which call `_job_enqueue`, `_job_enqueue_at` (time as `number` seconds) and raise on an unknown job name |
| `queue.status`, `queue.cancel` | `_job_status`, `_job_cancel` |
| `queue.result`, `queue.error` | generated `__jobs_result` / `__jobs_error`, which read `_job_status` and `_job_result` and return `string?` |
| `job.id`, `job.args`, `job.attempt`, `job.scheduledAt` | `_job_current_id`, `_job_current_args`, `_job_current_attempt`, `_job_scheduled_at` |
| `job.retryAfter`, `job.fail`, `job.succeed` | `_job_retry_after`, `_job_fail`, `_job_succeed` (each ends the handler) |

An unknown job name in `queue.enqueue` / `queue.enqueueAt` raises; `queue.status` answers `"not_found"` for an unknown ID and `queue.cancel` `false`. No language name reaches `_schedule_cancel`. Browser code cannot use these (`hosts = ["server"]`); it calls an `endpoints:` route.

The compile-time check comes from plugin.toml: `queue.enqueue` and `queue.enqueueAt` declare `registered_literal = { arg = 0, registered_by = "_job_register", registered_arg = 0, ... }`, so the compiler compares a literal job name with the names the `jobs:` blocks register through `_job_register` (plugin-contract.md §3).

> **Not ported (class D):** the `clean:jobs` bridge, the worker world's `job-runner` export and its `jobs-error` cases (gap JOB-20).

---

## 7. Library Contract

**One block, `jobs:`, for the server host.**

- **Host required:** `clean-server`.
- **Blocks:** `jobs:` (`[blocks] jobs = { expand = "expand_block_typed", version = 3 }`), holding handlers and `schedule` entries.
- **Names:** identifiers; checked by the plugin.
- **Diagnostics:** the plugin reports `FRAME-JOBS-E001`..`E007` (syntax errors in bodies, bad schedule line or cron expression, bad entry, bad configuration value), `E008` (a job or schedule name declared twice), `E009` (a second `jobs:` block in one file) and `E010`..`E024` (internal emission failures).
- **Extra names:** plugin.toml also declares types `Job` and `JobStatus` (accepted as type names, with no documented fields).

> **Not ported (class D):** manifest names and the library manifest (gaps JOB-04, JOB-21).

---

## 8. Examples

**A welcome-email job with a daily digest, and an endpoint that enqueues the job.**

### 8.1 Welcome Email Job + Daily Digest Cron

```clean
libraries: server, jobs

jobs:
	sendWelcomeEmail:
		retry:
			maxAttempts: 3
			backoff: exponential
			delay: 3
		timeout: 15
		queue: "email"
		string recipient = job.args
		boolean sent = true
		email.send(recipient, "Welcome to MyApp!", "<h1>Welcome!</h1><p>Your account is ready.</p>", "Welcome! Your account is ready.") onError:
			sent = false
			job.fail("Email error: " + error.message)
		if sent
			job.succeed("{\"sent\": true}")

	schedule dailyDigest "0 8 * * *":
		string id = queue.enqueue("sendWelcomeEmail", "team@example.com")
```

### 8.2 Enqueueing from an Endpoint

```clean
libraries: server, jobs

jobs:
	sendWelcomeEmail:
		print(job.args)

endpoints:
	POST "/api/auth/register":
		string address = req.form["email"] default ""
		string jobId = queue.enqueue("sendWelcomeEmail", address)
		return server.json({ok: true, jobId: jobId})
```

