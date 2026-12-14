# Bold P4 — service router on by default (`SUMMRISE_P4_ROUTER=0` rolls back)

- Worktree: `/home/zss/wt-bold-p4` from main `3d2dbbc9`, branch `feat/p4-default-on`
  (this lane only; no subagents derived, no MCP/device tools used).
- Target dir for every cargo run: `/home/zss/.cache/bold-p4-target`
  (`cargo`/`rustc` from `~/.cargo/bin`, workspace at `device/`).
- User-authorized bold change: the P4 router is no longer flag-gated on. It is on by
  default; only an explicit `SUMMRISE_P4_ROUTER=0` restores the inline arm. The flag is
  still read per request at the one door site (`device/console/src/http.rs:9187`), plus
  the `/health` capability member (`http.rs:2930`), so rollback is set-`0`, no restart.

## Semantics flipped

| Value | Before | After |
|---|---|---|
| unset | off (inline) | **on (router)** |
| `0` | off | off (inline, rollback) |
| `1` | on | on |
| anything else (`true`, …) | off | **on** |

One predicate carries it: `router_enabled` in `device/console/src/router.rs` is now
`value != Some("0")` (mirrors the documented `SUMMRISE_C2_RELAY_SET` default-on shape).
No other door, wire answer, or audit mapping changed.

## Audit-detail discrepancy in the task bullet (resolved by evidence, not by changing semantics)

The task bullet asked for revoked → 404 with audit `detail=device_not_permitted`. That
pair does not match the shipped mapping for a revoked holder, and the new e2e pins the
actual designed behavior instead of rewriting it:

- In-scope revoked holder: `RouteDecision::Revoked` (router.rs `route()`, revoked check
  before the one permits pass) → `DeviceResolution::Revoked` → **404**, wire
  unknown-device (`-32602`), exactly one denial row **`detail=revoked_peer`**
  (`http.rs` Revoked arm). This is the documented contract: router.rs `Revoked` variant
  doc says "the door writes its one denial row with detail `revoked_peer`", and the
  pre-existing legacy-door test `a_revoked_peer_is_unknown_at_the_legacy_aggregate_door`
  already pins `revoked_peer` for the bare-id path. Flag on/off must not diverge here.
- `device_not_permitted` + 404 is the router's `OutOfScope` arm (holder exists in this
  workspace, none the token reaches): same unknown-device wire answer, operator row
  names the scope. The new test pins that arm too, with a revoked out-of-scope holder,
  so both details are covered end to end and the `OutOfScope` row proves the router —
  not the inline arm (`unknown_device`) — took the call.

## Changes

| File | Change |
|---|---|
| `device/console/src/router.rs` | `router_enabled`: exactly-`1` → anything-but-`0`. Module/`ROUTER_FLAG`/`enabled()` docs updated to default-on/`0`-rolls-back. Unit test renamed `the_router_flag_is_on_unless_it_is_exactly_zero` (unset/`1`/`true` on, `0` off). |
| `device/console/src/http.rs` | Comments only: `features.resolve` member doc and the P4-3 door comment now state default-on / explicit-`0` rollback. No code change (the gate already calls `router::enabled()` per request). |
| `device/console/tests/console.rs` | New e2e `a_revoked_holder_is_unknown_through_the_router_default_on` (below). `RouterEnv::set(false)` now sets `"0"`; `router_env()` baseline is explicit `"0"` (was remove-var = off; unset would now mean on); Drop comment notes clearing restores default-on. Health capability test renamed `the_health_capability_is_absent_only_when_the_flag_is_explicitly_zero`, now pins unset/`true` → `resolve: 1`, `0` → absent. `health_advertises_the_service_uri_capability` comment updated (holds the lock + explicit `0` for its exact flag-off shape). |
| `device/console/tests/workspace.rs` | `RouterFlag` Drop comment only: clearing now restores the default-on state. |
| `docs/ENVIRONMENT.md` | `SUMMRISE_P4_ROUTER` moved from "Rollout gates (default off)" to a renamed "Default-on gates" section (with `SUMMRISE_C2_RELAY_SET`): default `on`, values "`0` = off; anything else (including unset) = on", rollback `set 0`. Removed from the default-off intro list and the "never enable default-off gates" warning list. `SUMMRISE_P5_ROUTE` read-at line bumped `188`→`189` for the one added doc line above it. |
| `docs/CONNECT-MCP.md`, `docs/CONSOLE-ROUTES.md` | Same wording update: router on by default, `features.resolve` advertised unless `SUMMRISE_P4_ROUTER=0`; only `0` takes the pre-router path. |

### New e2e (the missing flag-on + `mcp://` + revoked case)

`a_revoked_holder_is_unknown_through_the_router_default_on` (console.rs, P4 door section,
holds `ROUTER_ENV_LOCK`): seeds a signed revocation snapshot naming both devices
(sorted — wire peers are strictly ascending), reopens both channels, registers
`files` (victim, in the aggregate token's scope) and `terminal` (other, outside it).

1. **Unset (default on):** `/health` advertises `features.resolve: 1`;
   `mcp://files` → 404, `-32602`, "unknown device", victim id nowhere on the wire,
   exactly one audit row (`denied` / `revoked_peer` / `device_id=mcp://files` /
   token id), no forwarded call.
2. **Explicit `1`:** identical 404 and row, no forward.
3. **Explicit `0` (rollback):** identical 404 and `revoked_peer` row via the inline
   arm's own revocation guard, no forward.
4. **Revoked out-of-scope holder (`mcp://terminal`, token lists only the victim):**
   404 unknown-device wire answer, victim/other ids never named, exactly one row
   `denied` / **`device_not_permitted`** / `device_id=mcp://terminal`, no forward to
   either device. This distinguishes router from inline (inline: `unknown_device`).

## Verification — counts before vs after

Baseline measured at `3d2dbbc9` before any edit; post-change on this branch.
Same commands, `CARGO_TARGET_DIR=/home/zss/.cache/bold-p4-target`.

| Suite | Before (`3d2dbbc9`) | After |
|---|---|---|
| `cargo test -p summrise-console --lib router::` | 30 passed (626 filtered of 656) | **30 passed** (1 renamed, same count) |
| `cargo test -p summrise-console --lib` | 656 passed | **656 passed** |
| P4 door integration, filtered (flag-off byte-identical, v1 drives door, refusal rows, resolved one-pass, standard door, fleet/picker, `p4_end_to_end…`, ambiguous cap, health capability) | 9 passed (377 in binary) | **10 passed** for the same set (health test renamed) **+1 new revoked e2e** included in the 10; the invoked run also included `health_advertises_the_service_uri_capability` → 11 passed, 367 filtered (378 in binary) |
| Workspace P4 filtered (`a_foreign_workspace_name…`, `a_stale_epoch…`) | 2 passed (55 in binary) | **2 passed** |
| `cargo test -p summrise-console --test workspace` (full) | — (55 total) | **55 passed** |
| `cargo test -p summrise-console --test tokens` (full) | — (17 total) | **17 passed** |
| `cargo test -p summrise-console --test console` (full) | 377 total | 378 total: **375 passed, 1 failed, 2 ignored** — see below |

Full-console failure classification (pre-existing, not this change):
`every_registered_route_path_is_documented` fails because the router serves
`/assets/icon-16.png` + `/assets/icon-32.png` (L3045) which `docs/CONSOLE-ROUTES.md`
does not list. Reproduced identically at base `3d2dbbc9` in a detached pristine
worktree (same left/right sets, same assertion) before classifying it; this diff
touches no icon route or route-doc row. All other 375 pass under default-on,
including the non-locked `mcp://` service-URI tests (wire-equivalent by design).

Style gates:

- `cargo fmt -p summrise-console` applied; `cargo fmt -p summrise-console -- --check` → exit 0, no diff.
- `cargo clippy -p summrise-console --all-targets -- -D warnings` → exit 0 (`Finished`, no warnings).

## Rollback

Set `SUMMRISE_P4_ROUTER=0` in the console's environment. Read per request at the door
and per `/health` call; no restart, no rebuild. Unsetting it returns to the new
default-on. Bare device id/name resolution is unaffected in both states.

Commit on `feat/p4-default-on` (this report included), not pushed.

verdict:DONE
