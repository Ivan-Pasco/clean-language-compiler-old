# Storage Library (retired)

**Status:** Retired by decision 05 (named folders), compiler 0.33.247 and clean-server 1.9.152. frame.storage 3.0.0 still runs programs built before the change.

**`frame.storage` is replaced by the core `file.*` functions, which now keep every path inside a named folder.** Its rooted, checked file access is what every file call does now, so the language has one way to touch files ([File Module](../language/stdlib/core.md#file-module), [Named Folders](../language/modules.md#named-folders)).

| Before | Now |
|---|---|
| `storage.write(path, data)` | `file.writeBytes("data/" + path, data)` |
| `storage.read(path)` | `file.readBytes("data/" + path)` |
| `storage.exists(path)` | `file.exists("data/" + path)` |
| `storage.delete(path)` | `file.delete("data/" + path)` |
| `libraries: storage`, `plugins: [frame.storage]` | not needed |
| `FRAME_STORAGE_ROOT` | still sets where the `data` folder is |

`cln migrate` makes these changes. Paths that were relative to the storage root are now relative to the `data` folder, which the server places at `FRAME_STORAGE_ROOT` when that is set, so stored files stay where they are.

Programs built with an older compiler keep calling the storage bridges (`_fs_write_bytes`, `_fs_read_bytes`, `_fs_exists`, `_fs_delete`, `_fs_last_error`); the server resolves their paths inside the `data` folder. Those bridges go away in a later release.

The former page is in git history (`foundation/docs/libraries/storage.md` before 2026-12-13).
