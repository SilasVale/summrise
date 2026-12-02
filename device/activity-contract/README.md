# Activity Contract V1

This directory is **versioned data, not a Cargo crate**. It contains the
language-neutral schemas and sanitized fixtures shared by the Rust contract,
the Node checker, and the TypeScript guard. It has no package or Cargo
dependencies and generates no runtime artifacts.

## Identity and compatibility

- A device call is identified by `(source_boot, call_id)`. The serialized
  workspace key is exactly `"{source_boot}:{call_id}"`.
- `source_boot` and `key` are required on every v1 workspace event. Reusing a
  call id after a restart produces a different key; a running-to-finished
  update keeps the same key.
- Bare `id` remains a compatibility/display field and must not be used as a
  cross-snapshot React key.
- `schema_version`, `WorkspaceEventV1.source_boot`, and
  `WorkspaceEventV1.key` are additive. No existing workspace field is renamed
  or removed, and existing panel routes, headers, checks, and DOM hooks remain
  unchanged.
- Missing attribution stays missing. Refusal and failure are distinct, and
  unknown tools/statuses remain visible.
- `TxnFactV1.work_session` is additive: `#[serde(default)]` in Rust, absent
  from JSON `required`, and `string | null` in TypeScript. Historical audit
  rows and transactions without the field are unchanged and stay Machine
  work; no old record is reclassified. Its wire spelling is
  `work-<boot_nonce>-<counter>`, a namespace disjoint from `session-<n>`
  Terminal ids. The device records the id at transaction begin; the contract
  never guesses attribution from text, time, token, or URL.

## Profiles and windows

The profiles share semantic vocabulary, not paging or count semantics.

| Profile | Window and identity |
| --- | --- |
| `device-workspace` | Projects the supplied bounded audit facts, returns at most 50 events, and reports counts over the whole filtered window rather than only the returned page. Device rows use boot-scoped call identity. |
| `device-transcript` | Keeps its existing boot/sequence cursor, turn assignment, receipts, and orphan-end handling. The Activity adapter changes no transcript wire behavior. |
| `console-live` | Keeps its separate console window, day counts, caller buckets, and source/trace identity. It does not inherit device paging or synthesize call ids. |

The explicit legacy adapter mappings are part of v1:

| Canonical fact | Workspace wire | Activity wire |
| --- | --- | --- |
| `browser.*` | `group: "browser"` | `group: "other"` |
| ended refusal | `status: "refused"` | `status: "failed"`, original `decision` retained |
| ended success | `status: "ok"` | `status: "ok"` |
| ordinary failure | `status: "failed"` | `status: "failed"` |
| no end | `status: "running"` | `status: "running"` |

Changing either mapping requires a new fixture and an explicit compatibility
decision.

## Deterministic time

Epoch milliseconds and source sequence are authoritative. Display time is
injected through `TimeFormatter`; the pure Rust module does not read a wall
clock, process environment, timezone, or `TZ`. Each fixture supplies fixed
`time_labels` for the timestamps it displays, so expected output is identical
on every host. Future elapsed-time fields must use `WorkspaceFactsV1.now_ms`.

## Fixtures and validation

`v1/fixtures/manifest.json` is the canonical sorted fixture list. The checker
requires exact set equality with the JSON files on disk and rejects missing,
extra, duplicate, or unsorted entries. Projection fixtures contain facts,
query, fixed labels, and the expected workspace view. Adapter fixtures contain
a canonical record and the complete expected legacy row.

Run from the repository root:

```bash
node scripts/check-activity-contract.mjs
node --test scripts/check-activity-contract.test.mjs
```

The dependency-free checker supports this deliberate JSON Schema subset:
`type`, `properties`, `required`, `additionalProperties`, `enum`, `const`,
`minimum`, `maximum`, `minItems`, `maxItems`, `uniqueItems`, `items`,
`prefixItems`, `items: false`, `pattern`, and local `$ref`. Unsupported schema
keywords fail rather than being silently ignored. With `prefixItems`, `items`
applies only after the positional prefix; `items: false` forbids extras.

Cross-field checks cover identity, duplicate keys, closed enums, whole-window
counts, page caps, truncation, Session/Machine selection, fixed time labels,
and exact Workspace/Activity adapter output. Nested `sessions`, `txns`,
`audit`, and `events` elements are validated individually.

## Production purity gate

The same checker scans `device/device/src/activity_contract.rs` after removing
comments and literals and explicitly excluding its `#[cfg(test)]` module. It
allows only `self`, safe prelude/local paths, `serde`, `serde_json`, and these
`std` modules: `collections`, `cmp`, `convert`, `error`, `fmt`, `iter`,
`marker`, `mem`, `num`, `ops`, `option`, `result`, `slice`, `str`, `string`,
and `vec`.

All `crate::` and `super::` paths are rejected. Unlisted `std` modules are
rejected, including filesystem, network, process, environment, wall-clock,
I/O, thread, sync, path, FFI, and OS access. Reader/writer helpers (including
`serde_json::from_reader` / `to_writer`), runtime/UI imports, clock types, and
credential/policy/registry identifiers are also denied. This is a source
boundary check, not a replacement for the Cargo architecture gate.
