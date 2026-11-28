# Storage service (protocol v0)

> Status: **draft.** Builds on [protocol v0](v0.md) and the
> [files service](files.md); breaking changes are allowed until v1.
> License: CC BY 4.0.

Lets a PC browse and mount a phone's shared storage in File Explorer (Windows
Cloud Files API) or inspect it from the CLI: folders list on demand, files
hydrate when opened via ranged reads, files dropped in upload with resume, and
renames, folder creation and deletions round-trip to the phone.

## 1. Capabilities

| ID | Offered by | Meaning |
|---|---|---|
| `storage.read` | phone | Lists folders and reads file byte ranges in the phone's shared storage (or folders picked with the Storage Access Framework) |
| `storage.write` | phone | Creates folders, writes/uploads files, renames and deletes entries in the phone's shared storage (or picked SAF folders) |
| `storage.mount` | PC | Mounts the phone's shared storage in File Explorer |

Access is guarded by the `storage` per-device toggle (**off by default** on the
phone, and configurable per device on both sides). While `storage` is off on
the phone for a PC, the phone rejects every `storage.*` request with `DENIED`
and prompts the user once so they can allow that PC.

## 2. Relative paths

All paths in `storage.*` messages are UTF-8, `/`-separated, and relative to the
phone's shared storage root:

- `""` (empty string) names the storage root itself (valid in `storage.list`
  and `storage.changed`).
- Non-root paths (`"DCIM/Camera"`, `"Download/report.pdf"`) consist of 1 to 32
  `/`-separated segments, at most 1 024 UTF-8 bytes in total.
- Each segment is 1 to 255 UTF-8 bytes, never `"."` or `".."`, and contains no
  `/`, `\`, NUL (`\0`) or control characters.
- Leading or trailing `/` is rejected.
- The phone resolves paths strictly inside its shared root (rejecting symlinks
  pointing outside the canonical root) and never exposes `/data` or the app's
  private directories.

## 3. Control-stream messages

```
t = "storage.list"      id = n   b = { path: text, offset?: uint }
t = "storage.entries"   re = n   b = { entries: [ StorageEntry, ... ], more?: bool }
t = "storage.mkdir"     id = n   b = { path: text }
t = "storage.rename"    id = n   b = { from: text, to: text }
t = "storage.delete"    id = n   b = { path: text, confirmed?: bool }
t = "storage.changed"            b = { path: text }
```

```
StorageEntry = {
  name:     text,        // Entry name (single path segment, 1 to 255 bytes)
  size:     uint,        // Bytes (0 for directories)
  modified: int,         // Last-modified timestamp (Unix milliseconds)
  is_dir:   bool,        // True for directories, false for regular files
}
```

### 3.1 `storage.list`

Lists the immediate children of `path` (`""` for the root). Symlinks pointing
outside the shared root and unreadable/private entries are omitted. Entries come
directories first, then by name, ignoring case.

A folder whose entries don't fit one frame (`MAX_FRAME_LEN`) comes in pages:
an answer holds as many as fit, from `offset` (default 0), with `more: true`
when entries follow. The requester asks again with `offset` past the ones it
has, until `more` is absent or false. A device from before paging ignores
`offset` and never sends `more`, so it answers with the first page only, as
it always did; a requester from before paging reads the first page.

Errors: `NOT_FOUND` if `path` does not exist or is not a directory; `DENIED` if
`storage` is off or permission is not granted; `INVALID` if `path` is malformed.

### 3.2 `storage.mkdir`

Creates the directory `path` (and any missing parents inside the shared root).
Succeeds if `path` already exists as a directory.

### 3.3 `storage.rename`

Renames or moves `from` to `to` within the shared storage root.

### 3.4 `storage.delete`

Deletes `path`. On Android 11+, media items indexed by `MediaStore` are moved
to the system trash when possible; otherwise, deletion requires `confirmed =
true` (indicating the user confirmed deletion on the PC, e.g. in File Explorer
or the CLI).

### 3.5 `storage.changed`

Sent (debounced) by the phone to connected PCs that have listed `path` when
files or subfolders inside `path` change on the phone. Not answered.

## 4. Stream operations (`svc = "storage"`, `v = 1`)

File reads and writes use dedicated bidirectional QUIC streams opened by the PC
so large transfers and ranged hydrations never block the control stream.

### 4.1 `storage.read` (`op = "read"`)

```
PC -> phone:  t = "stream"             b = { svc: "storage", op: "read", v: 1 }
PC -> phone:  t = "storage.read" id=1  b = { path: text, offset: uint, length?: uint }
phone -> PC:  t = "storage.read.meta" re=1  b = { size: uint, modified: int, length: uint }
phone -> PC:  <length raw bytes, then FIN>
```

Reads `length` bytes (or until EOF when `length` is omitted) starting at byte
`offset`. The phone replies with `storage.read.meta` giving the total file
`size`, `modified` time (Unix ms), and the exact `length` of raw bytes that
follow on the stream, or an `error` frame (`NOT_FOUND`, `DENIED`, `INVALID`)
before any raw bytes.

### 4.2 `storage.write` (`op = "write"`)

```
PC -> phone:  t = "stream"              b = { svc: "storage", op: "write", v: 1 }
PC -> phone:  t = "storage.write" id=1  b = { id: text, path: text, size: uint, modified?: int }
phone -> PC:  t = "storage.write.accept" re=1  b = { have: uint }
PC -> phone:  <size - have raw bytes starting at offset have, then FIN>
phone -> PC:  t = "storage.write.done"         b = { size: uint, modified: int }
```

Uploads a file of `size` bytes to `path`. Like `files` ([files](files.md) §3),
writes are staged by `(peer, id, path, size)` so an interrupted upload retried
with the same `id` resumes from `have` bytes. Once all `size` bytes arrive, the
phone atomically commits the file to `path` (applying `modified` if given) and
sends `storage.write.done`.

## 5. Computers

A computer may also serve its folders to another paired computer (capability
`storage.read`; the matrix feature is `desktop.files`). The serving computer
treats it more narrowly than a phone:

- **Read only**, except in Drive (§5.1). `storage.list` and `storage.read`
  work; `storage.write`, `storage.mkdir`, `storage.rename` and
  `storage.delete` are answered with `denied` outside Drive.
- **Per computer, off by default.** The serving computer answers `denied`
  until its owner turns on `share_folders` for that peer (a device toggle,
  see [toggles](toggles.md)). Pairing alone shares nothing. The first refused
  request raises a single `StorageRequested` event so the owner can allow it.
- Turning the toggle off takes effect on the next request.

Phones are unaffected: they are gated by the PC's folder-sharing setting and
the `storage` toggle as before.

### 5.1 Drive

Drive is one folder (`Drive`, at the top of a computer's shared folders; on
the desktop app, `NoddyDrive` in the home folder) that paired computers keep
the same on each of them, with no server in between. It is the only place a
computer may change another computer's files:

- The `drive` device toggle (off by default, per computer) lets that peer
  `storage.list` and `storage.read` the `Drive` folder and everything in it,
  and `storage.write`, `storage.mkdir`, `storage.rename` and `storage.delete`
  **inside** it (never `Drive` itself, never a path outside it; a `rename` needs
  both ends inside). It doesn't need `share_folders`, and `share_folders` never
  allows a change. Anything else is `denied`.
- A phone never reaches `Drive`: it is answered with `denied` whatever its
  other settings.
- Each computer with Drive on for the other runs a two-way folder sync against
  the other's `Drive` folder (the sync of `docs/guide/files-and-transfers.md`):
  new and changed files go both ways, a file changed on both sides keeps both
  versions (the older gets a ` (conflict-…)` name), and each file is verified
  before it replaces another. Deleting a file doesn't delete it on the other
  computer (it comes back), so nothing is lost to a mistaken delete.

## 6. Security and privacy

- The phone never exposes `/data` or its own private app directories.
- Every path is validated before touching the filesystem, and canonical paths
  are checked to stay inside the shared storage root (or within the user's
  chosen SAF trees when full storage access is not granted).
- Paths and file contents are never logged (protocol v0 §11).
