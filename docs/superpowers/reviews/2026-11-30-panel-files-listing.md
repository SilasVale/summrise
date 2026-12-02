# Panel Files Listing — Design and Security Ruling

- **Date:** 2026-11-30
- **Scope:** Task 56, `GET /api/panel/files?path=<relative path>`
- **Status:** V1 read-only listing contract

## Ruling

The panel exposes exactly one filesystem root: `AppState.files_root`, copied from
`app.config.files_root`. The wire label is always the literal `workspace`. The shared root is not
stored in `AppState`, is not selectable by a query parameter, and is never named in a response or
refusal.

All path validation, canonicalization, directory reads, entry classification, sorting, and entry
limits are delegated to `capabilities::files::list`. The HTTP layer does not implement a second
sandbox. Its responsibilities are authorization, strict query parsing, the bounded wire projection,
normalized path echo, and mapping typed capability refusals to stable panel errors.

V1 lists metadata only. It does not read file bytes, preview content, follow a listed symlink to
report its target, or expose any create, write, delete, rename, upload, or download operation.

## Success contract

A successful request returns HTTP 200 and JSON with exactly these fields:

```json
{
  "root": "workspace",
  "path": "subdirectory",
  "entries": [
    { "name": "notes.txt", "kind": "file", "len": 12 },
    { "name": "images", "kind": "directory", "len": 0 }
  ],
  "truncated": false
}
```

- `root` is always `"workspace"`.
- `path` is the requested directory after normalization. The root is `""`; `.` components and
  redundant separators are omitted, and separators are `/` on every host.
- `entries` is sorted by name by `capabilities::files::list`.
- `name` is one UTF-8 path component, never a path.
- `kind` is one of `"file"`, `"directory"`, or `"other"`.
- `len` is the byte length of a regular file and `0` for a directory or other entry.
- `truncated` is always `false` in V1.

## Authorization and query parsing

The handler checks the connected peer before the panel token. A non-loopback peer receives
`403 {"error":"loopback_only"}`. A loopback peer without this boot's valid panel token receives
`403 {"error":"unauthorized"}`. Both refusals omit `detail`. The comparison uses the panel's
existing constant-time token check; the token is accepted only in the panel header, not in the
query string.

The raw query accepts one `path` parameter. Missing `path` means the root. Unknown parameters,
duplicate `path` parameters, malformed percent escapes, and percent-encoded non-UTF-8 bytes are
refused as `bad_query`; they are never ignored or decoded lossily. `+` is decoded as a space using
normal form-query semantics. A decoded NUL is refused as `bad_path` before the path reaches the
capability.

## Sandbox and privacy rules

`capabilities::files::list` rejects absolute paths, every `..` component, non-UTF-8 path
components, and canonical paths outside the configured root. It also preserves the capability's
Windows alternate-spelling protections. The HTTP layer never returns the capability's display
sentence because filesystem errors can contain host details.

Directory entries are inspected without following symlinks: a symlink is reported as `other` with
length `0`, under its own name only. Requesting a symlinked directory still goes through capability
canonicalization; an escaping target is refused as `bad_path` without naming the target. An internal
symlink target is never echoed in place of the requested relative path.

The typed canonicalization preflight is followed by handle-based enumeration: `cap-std` opens the
configured root once as a directory capability, opens the preflight's canonical root-relative directory
through that capability, and iterates the resulting directory handle. This preserves relative and
absolute internal symlinks while preventing a concurrent workspace writer from replacing a checked
pathname with an escaping symlink between the containment check and the directory read. A post-preflight
swap is refused without returning outside-root names, kinds, or lengths; the regression test performs
that swap deterministically.

If any entry name is not UTF-8, the whole listing fails with `invalid_name`; no partial prefix is
returned. Successful and refused responses carry no absolute host path, shared-root path, file
bytes, or symlink target.

## Stable refusal contract

Every refusal uses the panel's existing `{error,detail}` shape. `detail` is present only for the
request/filesystem refusals below and is fixed text, not an OS error.

| HTTP | `error` | `detail` |
| --- | --- | --- |
| 403 | `loopback_only` | omitted |
| 403 | `unauthorized` | omitted |
| 400 | `bad_query` | `the request named an unknown or malformed parameter` |
| 400 | `bad_path` | `the path must stay inside the workspace` |
| 400 | `invalid_name` | `a name in the directory cannot be listed` |
| 404 | `not_found` | `the workspace has no such directory` |
| 400 | `not_a_directory` | `the path is not a directory` |
| 400 | `too_many_entries` | `the directory has too many entries to list` |
| 500 | `files_unavailable` | `the workspace could not be read` |

## Why over-cap is refused rather than truncated

`MAX_LIST_ENTRIES` is 1000. A directory containing a 1001st entry produces
`FilesError::TooManyEntries`, which the endpoint maps to `too_many_entries`.

A truncated prefix would look like a complete directory. A user could reasonably conclude that an
absent file does not exist, while a client could cache or render the prefix as authoritative. That is
a correctness and trust failure, not merely missing convenience. V1 has no pagination or resume
cursor with which to distinguish a prefix from the whole directory, so it fails closed and returns
no entries. This also keeps invalid-name and over-cap failures atomic: neither can leak a partial
listing.

## Why `truncated` remains `false`

The field is part of the stable V1 response shape so a later paginated version can report a partial
window without changing the document type. In V1 there are only two outcomes: a complete listing
of at most 1000 entries, or a refusal with no `entries` field. Therefore every successful response
has `truncated: false`; setting it to `true` would falsely describe a success response that V1 never
produces.

## Verification coverage

The focused `panel_files_api` suite exercises the real router, real panel-token extraction, and real
temporary filesystem fixtures. It covers:

- loopback and panel-token enforcement;
- literal root labeling, sorted entries, normalized subdirectory paths, and absence of host paths;
- `..`, absolute paths, NUL, malformed/duplicate/unknown queries, missing paths, and files used as
  directories;
- escaping symlinks and non-UTF-8 entry names without target/name disclosure;
- over-cap refusal with no partial entries;
- exact success/entry fields and exact refusal-object shapes;
- shared-root isolation and rejection of a `root` selector.

Baseline and post-audit focused runs each passed all 8 tests. Full formatting, lint, and device-suite
evidence is recorded in the Task 56 implementer report.
