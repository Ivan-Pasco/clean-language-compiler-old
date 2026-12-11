# Storage

**Status:** Old toolchain (compiler 0.33.222, clean-server 1.9.143, frame.storage 3.0.0)
**Mirrors:** new specs `components/framework/libraries/storage.md` (working specs copied 2026-12-04)
**Audience:** Application developers; server host implementors.
**Scope:** The `frame.storage` plugin: writing byte files under a host-configured root.
**Old sources:** `clean-framework/plugins/frame.storage/` (plugin.toml, `src/main.cln`, `patterns/`), `foundation/docs/archive/spec/framework/frame-storage-semantics.md`, `foundation/spec/framework/grammar/frame-storage.ebnf`, `foundation/docs/archive/companions/framework-plugins/storage.md`, host code `clean-server/host-bridge/src/wasm_linker/file_io.rs`.
**Plugin:** `frame.storage` (version 3.0.0)

## 1. Purpose

**`frame.storage` lets server code save and read raw files inside one folder the operator chooses.**

- `frame.storage` gives server-side Clean Language code a way to write raw artifacts to disk under a host-configured root: uploaded files, generated documents, cached exports.
- It is a thin plugin over host bridge functions (`_fs_write_bytes`, `_fs_read_bytes`, `_fs_exists`, `_fs_delete`, `_fs_last_error`) that `clean-server` implements. The host resolves every path against the storage root and refuses paths that leave it.
- Every failure raises an error that names its case; `onError` handles it.
- The root is a host setting (the `FRAME_STORAGE_ROOT` environment variable), never a value in Clean code.

```clean
libraries: server, storage

endpoints:
	POST "/save":
		bytes body = req.body
		// Write the bytes to a path under the storage root. Raises on failure.
		storage.write("uploads/abc123.bin", body) onError:
			return server.error(500, "storage failed: {error.message}")
		// Read them back. A missing file raises notFound.
		bytes contents = storage.read("uploads/abc123.bin")
		return server.json({size: contents.length()})
```

**Goals (as in the old plugin):**
- A small, boring surface for content-addressed artifact storage.
- Every path stays inside the storage root — the host checks it.
- Ship as a bridge-only plugin — no new syntax, no DSL block.

**Non-goals:**
- Structured records with query semantics — use `frame.data`.
- Distributed or object storage backends (S3, GCS).
- General file access: the stdlib `file.*` functions read and write any path the server process can reach (no root, no checks).

> **Not ported (class D):** `file.*` limited to the preopens of the `cli` world; old `file.*` is plain host file access with no confinement (gap STO-12).

---

## 2. Library Scope

**`frame.storage` owns no folders; any server code that lists the plugin can call it.**

- The plugin owns no project folders (no `[paths]` section in plugin.toml).
- Its four functions are tagged `hosts = ["server"]` in plugin.toml. They work in `endpoints:` handlers, in plain functions and in `start:` of a program run by `clean-server`.
- There is no separate worker process in the old toolchain; jobs from `frame.jobs` run inside the same `clean-server` process and can call `storage.*` too.

> **Not ported (class D):** the `server` and `worker` worlds; old has one server host (gap STO-11).

### 2.1 When to Use storage vs. Alternatives

| You want to... | Use |
|----------------|-----|
| Persist a binary artifact keyed by its content hash | `frame.storage` |
| Persist structured, queryable records | `frame.data` |
| Store per-request session data | `frame.auth` sessions |
| Store per-user browser preferences | `frame.ui` browser storage (`_storage_local_*`) |

---

## 3. Blocks and API

**There is no block: every use of `frame.storage` is a plain function call.**

### 3.1 Functions

```clean
libraries: storage

start:
	// Write: returns nothing; raises on failure (see §4.1).
	storage.write("uploads/abc123.txt", "hello".toBytes())

	// Read: the file's bytes; a missing file raises notFound.
	bytes contents = storage.read("uploads/abc123.txt")
	string text = contents.toText()

	// Test for a regular file without reading it.
	if storage.exists("uploads/abc123.txt")
		print("present")

	// Remove: true when a file was removed, false when there was none.
	boolean removed = storage.delete("uploads/abc123.txt")
```

| Function | Returns | Description |
|---|---|---|
| `storage.write(path, content)` | nothing | Write `content` (`bytes`) to `path`, creating missing parent folders and replacing an existing file. Raises on failure |
| `storage.read(path)` | `bytes` | The file's bytes; an empty file has length 0. Raises `notFound` for a missing file |
| `storage.exists(path)` | `boolean` | `true` when a regular file is at `path`; a missing file or a folder is `false` |
| `storage.delete(path)` | `boolean` | `true` when the file was removed; `false` when there was no file |

- **Content type.** The content is `bytes`, the same type as `req.body` and `UploadedFile.content` (server library §3.3, §3.7), so received bytes are stored with no conversion. Text is written with `text.toBytes()` and read back with `data.toText()`; a string, an integer or a boolean as content is `SEM001` ("A value of type string cannot be used as bytes"). Each name maps to a helper the plugin emits (`__storage_write`, ...), which calls the `_fs_*` bridge and raises its failure.

### 3.2 Paths

A path:

- is resolved against the storage root;
- uses `/` as separator;
- is refused (`invalidPath`) when it is empty, starts with `/` (absolute), contains a `..` segment or a NUL byte, or (after following symbolic links) resolves outside the root.

An absolute path is refused even when it lies inside the root: one way to name a file, relative to the root (decision STO-04).

Old strings have no `\u` escape, so a NUL byte cannot be written in a literal; the host refuses NUL bytes in any case.

---

## 4. Semantics

**Every failure raises an error that names its case.**

### 4.1 Errors

A failed call raises an error whose message is `storage.<name>: <case>: <detail>`, for example `storage.read: notFound: no file at files/a.txt` (decision STO-02; old errors are text, so the case is the word after the function name):

| Case | When |
|------|------|
| `invalidPath` | Empty or absolute path, a `..` segment, a NUL byte, or a path that leads outside the root |
| `notFound` | `storage.read` of a missing file (or a folder) |
| `tooLarge` | A write over the cap (§5) |
| `notADirectory` | A parent of the path is a file |
| `permissionDenied` | The operating system refused access |
| `noSpace` | The disk is full |
| `unavailable` | No storage root is configured (STO-06) |
| `io` | Any other failure; the detail is the system's message |

- `storage.exists` and `storage.delete` answer `false` for a missing file instead of raising: for them a missing file is an answer. Every other failure raises.
- Writes are atomic: the host writes `<path>.tmp` and renames it, so a reader never sees half a file.
- `exists` is a point-in-time answer, not a lock: two uploaders may both see `false`. That is harmless for content-addressed paths (the same bytes land at the same path).
- `onError` after a `storage.*` call handles its failure (the interim rule that rejected it, issue #125, is gone).

```clean
libraries: server, storage

endpoints:
	POST "/save":
		bytes body = req.body
		storage.write("files/a.txt", body) onError:
			return server.json({error: "storage failed: {error.message}"}, 500)
		return server.json({ok: true})
```

---

## 5. Host Configuration

**The operator sets the storage root with an environment variable; Clean code never does.**

- The root is the `FRAME_STORAGE_ROOT` environment variable of the `clean-server` process. The earlier name `CLEAN_FS_WRITE_ROOT` is still read when `FRAME_STORAGE_ROOT` is not set.
- Without a root, every call raises `unavailable`.
- The host checks every path against the root itself (string check for an empty or absolute path, `..` and NUL, then canonical path compare). Refusals are logged as warnings with the codes `SRV009` (bad path) and `SRV010` (outside the root).
- A single write larger than the cap raises `tooLarge` and writes nothing; the host logs it with `SRV011`. The cap is 200 MB, or `FRAME_STORAGE_MAX_WRITE_MB` megabytes when that environment variable is set. The request body limit (`--body-limit`, default 10 MB) still bounds uploads.

```bash
FRAME_STORAGE_ROOT=/srv/app/storage clean-server --port 3000 app.wasm
```

> **Not ported (class D):** the root as `storage.root` in `host.toml`, preopened as `storage` through `wasi:filesystem`, and the cap as `storage.writeMaxBytes`; old uses the environment variables above (gaps STO-05, STO-07). There is no `app.toml [storage] root` key.

---

## 6. Host Interfaces

**`frame.storage` uses four `_fs_*` bridge functions and nothing else.**

| Clean name | Bridge import | Signature (WASM) |
|---|---|---|
| `storage.write` | `_fs_write_bytes` | `(path_ptr, path_len, bytes_ptr) -> i32` — a `bytes` value is one pointer to `[4-byte LE length][bytes]`; 0 or a failure code |
| `storage.read` | `_fs_read_bytes` | `(path_ptr, path_len) -> bytes_ptr` to a length-prefixed buffer |
| `storage.exists` | `_fs_exists` | `(path_ptr, path_len) -> i32` (boolean) |
| `storage.delete` | `_fs_delete` | `(path_ptr, path_len) -> i32` (boolean) |
| (every helper) | `_fs_last_error` | `() -> ptr` — the failure of the last `_fs_*` call as `<case>: <detail>`, `""` after a success |

Each name maps to a helper the plugin emits (`maps_to_helper`): it calls its bridge, then `_fs_last_error()`, and raises the failure. All bridges are tagged `hosts = ["server"]`, so a browser build that uses them fails with `BRIDGE-HOST-MISMATCH`.

> **Not ported (class D):** no host functions, `wasi:filesystem` on a preopen (gap STO-10).

---

## 7. Library Contract

**`frame.storage` is a bridge-only plugin for the server host.**

- **Host required:** `clean-server` (`hosts = ["server"]`).
- **Blocks:** none — `[handles] blocks = []`; the plugin adds four function names (`[handles] expressions`).
- **Lifecycle:** its `emit_module_helpers_typed` slot emits the four helpers; a `get_keywords` export serves completions.
- **Diagnostics:** `FRAME-STORAGE-E001` (a helper could not be built); host refusals are logged with `SRV009`–`SRV011`.

> **Not ported (class D):** the `server` and `worker` worlds (gap STO-10).

---

## 8. Examples

**An upload endpoint that dedupes by content hash.**

### 8.1 Content-Addressed Upload Endpoint

```clean
libraries: server, storage

endpoints:
	POST "/api/files":
		bytes body = req.body
		string hash = req.bodySha256()
		string dest = "files/" + hash

		if storage.exists(dest)
			return server.json({sha256: hash, deduplicated: true})

		storage.write(dest, body) onError:
			return server.json({error: "storage failed: {error.message}"}, 500)

		return server.json({sha256: hash, deduplicated: false}, 201)
```

`req.bodySha256()` is the host's SHA-256 (lowercase hex) of the exact bytes received (gap STO-13). The response uses the server library forms (`server.json(x, 201)`, decision 4.1). The body is stored as the exact bytes received.
