# R28 service-directory slice (A3/A4, first slice)

## Identity
- Branch `feat/r28-service-names`; base `origin/main` = `3aad251a` ("feat(console): filter tools/list by capability group on request (#182)").
- Code commit `524ee6483f3bd7dd792410ba49e1bca7a3ada7fd`; PR #185 (<https://github.com/SilasVale/summrise/pull/185>).
- Worktree `.superpowers/worktrees/r28-service-names`; single writer. Merge sha is recorded in the implementer's report after the merge (it cannot exist inside the merged commit).

## Types
- `summrise_protocol::ServiceName` (`device/protocol/src/service.rs`): newtype over `String`; `parse`, `FromStr`, `TryFrom<&str>`, `TryFrom<String>`, `as_str`, `Display`; serde as a bare string, and `Deserialize` re-validates instead of trusting the wire. Typed `ServiceNameError::{Empty, TooLong{len}, InvalidChar{index,ch}, EmptySegment{index}}` (`Display` + `std::error::Error`). `MAX_SERVICE_NAME_LEN = 64`.
- Rules: 1..=64 bytes, only `[a-z0-9.-]`, dot-separated with no empty segment - so `..`, `/`, uppercase, a leading dot and a trailing dot are all rejected.
- `summrise_console::directory::ServiceDirectory` (`device/console/src/directory.rs`, beside the device registry and following its in-memory-map pattern): `register(device_id, &[ServiceName]) -> Result<(), DirectoryError>`, `resolve(device_id, &ServiceName) -> Option<&ServiceName>`, `list(device_id) -> Vec<&ServiceName>`, `total()`.
- In memory only (a device re-registers on every connect, so persistence would only keep stale rows); not yet wired to the channel - the module carries `#![allow(dead_code)]` for that reason.

## Storage bounds
- Per device: `MAX_SERVICES_PER_DEVICE = 64`. Total: `MAX_SERVICES_TOTAL = 4096`.
- A row exists only while it holds at least one name, so device rows are bounded by the total cap too.
- `register` is all-or-nothing: a batch that would cross either cap stores nothing. Duplicates (already held, or repeated inside the batch) count once and are idempotent; an empty batch creates no row.

## Tests (TDD: red watched first - `todo!()` panics - then green)
- Protocol, 15 unit tests: valid plain / multi-segment / maximum length; invalid empty, 65 bytes, uppercase, `/`, `_`, space, `..`, `a..b`, leading dot, trailing dot; `Display`; serde round-trip and re-validation on deserialize; error messages.
- Console, 7 directory tests: register/list/resolve; per-device isolation; unknown device; duplicate idempotence; empty batch; per-device cap atomicity; total cap across devices.
- Acceptance from `device/`, all exit 0:
  - `cargo test -p summrise-console -p summrise-protocol` - 0 failed (protocol 15 unit + 5 integration; console 371 lib + 314 + 16 + 7 + 1).
  - `cargo fmt --check`
  - `cargo clippy -p summrise-console -p summrise-protocol --all-targets -- -D warnings`

## Follow-ups
- Register a device's `ServiceName`s when its channel opens (the wire shape stays versioned in `device/protocol`); no wire change in this slice.
- Resolve a service to its device for routing (A4), and scope the directory by workspace (§9: never return another workspace's nodes).
- Decide the reconnect/expiry policy for a device's row (the channel close path is the natural hook).
