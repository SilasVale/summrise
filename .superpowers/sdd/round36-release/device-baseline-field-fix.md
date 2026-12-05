# Device baseline/previous field fix — task-672 / R10-421

Window: 2026-12-05T08:00–Z. Offline, serialized (`CARGO_BUILD_JOBS=1 nice -n 10`), no device touched, no push.
Evidence source: `device-baseline-warn-investigation.md` (BUG verdict, verified against both real devices).

## Root cause (file:line, before the fix)

1. **`device/device/src/capabilities/state.rs:94-113`** `baseline_facts()` hashes exactly
   `state.baseline.exe`. **`device/device/src/store.rs:119-125`** `baseline_exe_path()` hardcoded
   `<install>/baseline/current/summrise-device.exe`; **`store.rs:304-309`** wrote that path into the
   document on every `initial()`/`refresh_start()` (`store.rs:207-211`). On a versioned install the
   supervisor boots `versions/<current.txt>/summrise-device.exe`, but the legacy
   `baseline/current` exe was never rotated (2.0.19 on both devices) while `baseline.sha256` was
   refreshed to the 2.0.42 digest. Result: fresh digest hashed against a stale file →
   `baseline.matches=false` false alarm.
2. **`device/device/src/host.rs:252-259`** `update_state()` read `update.previous` from
   **`host.rs:364-379`** `generation_state(install,"previous")`, i.e. the stale
   `<install>/baseline/previous/baseline.json` (2.0.17), never rotated by forward-only version
   swaps, instead of the launcher's real rollback pointer `<install>/previous.txt` (2.0.41).

## RED — failing tests written first

Command (this repo is a **bin** crate: `cargo test --lib` is not available; equivalent `--bin` used):

```
cd /home/zss/summrise-product/device
PATH=/home/zss/.cargo/bin:$PATH CARGO_BUILD_JOBS=1 nice -n 10 \
  cargo test --offline -p summrise-device --bin summrise-device -- \
  state_get_hashes_the_real_current_version_exe_not_the_stale_legacy_baseline \
  the_baseline_exe_follows_the_current_version_pointer \
  previous_is_the_pointer_version_not_the_stale_baseline_sidecar --nocapture
```

```
running 3 tests

thread 'store::tests::the_baseline_exe_follows_the_current_version_pointer' panicked at device/src/store.rs:1092:9:
assertion `left == right` failed
  left: ".../install/baseline/current/summrise-device.exe"
 right: ".../install/versions/2.0.42/summrise-device.exe"

thread 'host::tests::previous_is_the_pointer_version_not_the_stale_baseline_sidecar' panicked at device/src/host.rs:608:9:
assertion `left == right` failed: the wire shape is unchanged; only the previous values follow the pointer
  left: Object {..., "previous": Object {"channel": String("stable"), "version": String("2.0.17")}, ...}
 right: Object {..., "previous": Object {"channel": String("canary"), "version": String("2.0.41")}, ...}

thread 'capabilities::state::tests::state_get_hashes_the_real_current_version_exe_not_the_stale_legacy_baseline' panicked at device/src/capabilities/state.rs:225:9:
assertion `left == right` failed: the reported path is the file actually hashed:
{"baseline":{"file":"7ba9342f...","matches":false,
 "path":".../install/baseline/current/summrise-device.exe",
 "recorded":"ed2e5c11..."}, ...}
  left: String(".../install/baseline/current/summrise-device.exe")
 right: ".../install/versions/2.0.42/summrise-device.exe"

test result: FAILED. 0 passed; 3 failed; 0 ignored; 910 filtered out
```

## GREEN — same focused command after the fix

```
running 3 tests
test store::tests::the_baseline_exe_follows_the_current_version_pointer ... ok
test host::tests::previous_is_the_pointer_version_not_the_stale_baseline_sidecar ... ok
test capabilities::state::tests::state_get_hashes_the_real_current_version_exe_not_the_stale_legacy_baseline ... ok

test result: ok. 3 passed; 0 failed; 0 ignored; 910 filtered out
```

## Fix

- `store.rs`: added pointer parsing that mirrors `device/launch/src/lib.rs::parse_pointer` (one line,
  optional `versions/` prefix, no path traversal), `baseline_exe_for(install, legacy)` and a
  public `install_dir()`. `baseline_exe_path()` now resolves
  `<install>/versions/<current.txt>/summrise-device.exe`, with the legacy
  `<install>/baseline/current/summrise-device.exe` only when `current.txt` is absent. An unusable
  pointer resolves to a directory path that cannot be hashed, so a missing version never silently
  matches a stale file. `initial()`/`refresh_start()` therefore persist the real path on the next
  claimed start.
- `capabilities/state.rs`: `state.get` resolves the recorded path through the version tree before
  `baseline_facts()` hashes it, so even a document written by the old build is judged against the
  booted binary immediately, without waiting for a restart. Key set unchanged.
- `host.rs`: `update.previous` now comes from `<install>/previous.txt`, with the channel read from
  `versions/<v>/summrise-device.json`; the legacy `baseline/previous/baseline.json` is consulted
  only for a channel fallback, and supplies the whole answer only when `previous.txt` is absent.
  Unusable pointer → `null`, never a stale version. `update` key set unchanged.

## Gates (offline, `CARGO_BUILD_JOBS=1 nice -n 10`, `PATH=/home/zss/.cargo/bin:$PATH`)

| Gate | Result |
|---|---|
| focused RED (3 tests) | FAILED 0 passed / 3 failed, as expected above |
| focused GREEN (3 tests) | ok — 3 passed, 0 failed |
| `cargo test --offline -p summrise-device --bin summrise-device` (full crate) | 897 passed, 14 failed, 2 ignored |
| `cargo fmt --all -- --check` | exit 0 |
| `cargo check --offline` (workspace) | exit 0 |
| `cargo clippy --offline --all-targets -- -D warnings` | exit 0 |

The 14 full-suite failures are pre-existing environment failures, not in the touched modules:
13 `capabilities::browser::tests::*` / `mcp::tests::browser_tools_round_trip_through_mcp`
("chrome did not answer http://127.0.0.1:<port>/json/version within 60000 ms"), plus
`capabilities::monitor::tests::an_http_200_without_the_expected_text_is_down_only_when_expect_is_set`.
`state`, `store` and `host` tests all pass. Note: `cargo test --lib` is unavailable — this crate
has only a `bin` target, so the equivalent `--bin summrise-device` filter was used.

## Expected change on the real devices (not applied — no device touched)

After this build is installed and the app starts under the claimed release, on **both**
DESKTOP-9VH92BJ (`C:\Program Files\Summrise`) and DESKTOP-84T3LIN (`E:\Program Files\Summrise`):

- `state.get.baseline.path`: `<install>\versions\2.0.42\summrise-device.exe` instead of the stale
  `<install>\baseline\current\summrise-device.exe`.
- `state.get.baseline.file`: `c6bef6719f12dc918a1af858e96df4bb269072ecef88205f1de1848c80d931da`
  (the 2.0.42 asset) instead of `a3ab79a0…` (the 2.0.19 file); `baseline.matches`: `true` instead
  of `false`. No binary is replaced.
- `host.facts.update.previous.version`: `2.0.41` (from `previous.txt`) instead of `2.0.17`
  (from the stale `baseline/previous/baseline.json`); `channel` comes from the 2.0.41 version
  sidecar. The `update` block's key set and the `baseline` block's key set do not change.
- `state.json` records the versioned `baseline.exe` path on the next claimed start, so the two
  surfaces agree; a pre-versioned install with no `current.txt` keeps the legacy layout and its
  previous behavior.
