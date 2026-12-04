# Fix — Forward B1 review findings (task-439)

Date 2026-12-04. Base `87c64b7c04a6f1491d81c9d8e6c050d2d9ecb6b0` (`feat/forward-b1`, worktree
`.superpowers/worktrees/forward-b1`). Reviewer: `review-forward-b1.md` (verdict REQUEST CHANGES).
Single writer on `device/device/src/capabilities/forward.rs`; `device/device/src/store.rs` only for
the named secondary; `forward_allowlist.rs` for the named allowlist-mode secondary. No push.

## What was fixed (TDD: RED observed, then GREEN)

1. **BLOCKING — one timeout, one `select!` (taskbook §3).** The carried probe and the dedicated
   `health.target` dial each had their own `select!` + `tokio::time::timeout`, awaited sequentially
   by `run_supervisor` → worst case 2×`config.timeout()`. Extracted `carried_work`/`target_work`
   (raw work, no timeout, no cancel) and added `probe_both`: both futures are `tokio::join!`ed under
   ONE `tokio::time::timeout(config.timeout(), …)` inside ONE cancellation `select!`. A timeout or
   cancel now drops both works together (SSH handle/stream are RAII). `run_supervisor` calls
   `probe_both` once per poll.
   Test `b1_one_timeout_bounds_both_probe_halves`: both test gates held without an answer; elapsed
   must stay under one 150 ms budget (threshold 240 ms) with two `timeout` verdicts. RED was
   `cannot find function probe_both` (feature missing); GREEN after implementation.
   Test-only single-half wrappers `probe_through_tunnel`/`probe_health_target` are `#[cfg(test)]`
   and keep the direct timeout/cancel and divergent-target tests working.
   Fixture adjustment: the two gated supervisor tests' 250 ms windows were raised to 2000 ms because
   the gate is now inside the real timeout; the cancelled-generation test now asserts the old
   prober's in-flight verdict is DROPPED (cancellation precedence), while its sibling no-cancel test
   still exercises the generation guard with a delivered verdict.

2. **BLOCKING — one normalization/default for load validation and dial.** `validate_loaded`
   validated a clone with `rule.target` as the default but never wrote it back, while the dial
   recheck treated `health_host = None` as "an unparseable endpoint" and emitted `failed`/`policy`.
   Added `effective_health_target` (absent ⇒ `rule.target`) and `endpoint_refusal`; BOTH load-time
   validation and the dial-time recheck call the same two functions, and `probe_health_target` uses
   the same normalization for the dedicated dial. A row that validates is now dialed with the same
   endpoint; an invalid/wildcard/unlisted target still refuses.
   Test `b1_hand_edited_row_without_health_target_is_validated_and_dialed`: a hand-edited row with
   omitted `health.target` loads unblocked and reaches the carried-probe gate (a policy refusal
   would return first). RED: gate wait elapsed (policy refusal) → GREEN: gate reached in ~5 s.

3. **Secondary — reason from the event fact.** Deleted `probe_reason`, which re-derived the carried
   half's class from `config.health.kind` at the call site. Each probe work returns a `ProbeVerdict`
   carrying the reason of the probe that actually ran; `run_supervisor` uses `carried.reason`.
   Test `b1_carried_failure_reason_is_carried_by_the_verdict`: gated http failure yields
   `ReasonKind::ProbeHttp` in the verdict, with no dedicated dial for an equal target. RED:
   `cannot find function probe_both` → GREEN.

4. **Secondary — `store.rs` missing directory.** Restored `create_dir_all(data)` in
   `append_update_event` before `event_log::append_line(..., None)`; failure is loud but best effort.
   Test `store::tests::update_audit_creates_a_missing_data_directory`: a row written under a
   non-existent `<data>` creates the dir and leaves a readable `update.applied` row. RED:
   `No such file or directory (os error 2)` → GREEN.

5. **Secondary — allowlist mode.** `Allowlist::load` now calls `owner_only(path)` and fails closed
   when the file is group/other-writable or has setuid/setgid/sticky bits. Unix enforces 0600
   (owner execute accepted); Windows documents that std cannot read a DACL without a dependency, so
   the operator must restrict the file with an ACL (`icacls`) — only the fail-closed content check is
   cross-platform. Test `a_group_or_world_writable_allowlist_is_not_trusted` (Unix): 0666 refused,
   0600 accepted. RED: `left: Ok(())`, `right: Err(Policy)` → GREEN. A `#[cfg(not(unix))]` test pins
   the Windows split; the existing listed-IP fixture was chmod'ed 0600 to match the new contract.

## Gates (exact counts, logs `/tmp/forward-b1-fix-gates.log`, `/tmp/forward-b1-fix-npm.log`)

| Command | Result |
|---|---|
| `cargo test -p summrise-device --offline -j2 forward` | 54 passed; 0 failed; 1173 filtered (was 50 + 4 new) |
| `cargo test -p summrise-device --offline -j2 event_log` | 6 passed; 0 failed |
| `cargo test -p summrise-device --offline --test forward_wire` | 2 passed; 1 ignored |
| `cargo fmt --manifest-path device/Cargo.toml --all -- --check` | exit 0 |
| `cargo clippy -p summrise-device --all-targets --offline -- -D warnings` | exit 0, no warnings |
| `npm --prefix device/console/web run typecheck` | exit 0 |
| `npm --prefix device/console/web test` | 94 files passed; 1922 tests passed |

Commit: `fix(forward): address B1 review findings` (no push).
