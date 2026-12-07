# Naming renames applied (lane r30-naming-renames, round 18)

Branch `fix/r30-naming-renames` in worktree `.superpowers/worktrees/r30-naming`, cut from
`origin/main` `9b9e6f56` (2026-12-07). PR: #187 https://github.com/SilasVale/summrise/pull/187

Glossary: `.superpowers/sdd/round36-release/round18/naming-glossary.md` (round 18/21).
Rule: `machine` = the managed computer; `device` only for the product/API concept; `host` only for
network/OS hosts. Copy only: no API identifier, JSON field, wire code or test selector changed.

## Item -> files -> state

| # | Item | Files | State |
|---|---|---|---|
| 1 | O20 empty state: "Only steps the machine reported itself. No calls through the console were recorded in this window." | `device/console/web/src/opsTypes.ts:160`, `device/device/src/panel_workspace.rs:295`, `device/device/assets/panel-workspace.js:497` | Already on main (#172/#179). Verified: 0 occurrences of the old jargon string in `device/` + `scripts/`. No change in this lane. |
| 2 | `OpsStatusBar` device/host reasons -> machine ("machine has not reported source state", "machine stopped sending", "machine facts unavailable", "machine facts stale", "machine source state unknown") | `device/console/web/src/OpsStatusBar.tsx:34-40`, `OpsStatusBar.test.tsx` | Already on main. No change in this lane. |
| 3 | `OpsWorkspace` "The device stopped sending." -> machine | `device/console/web/src/OpsWorkspace.tsx:238`, `OpsWorkspace.test.tsx:236` | Already on main. No change in this lane. |
| 4 | Panel "on this device" / "Check the device connection" -> machine | `device/device/assets/panel-workspace.js:18,30,1303` (applied); `:819,1252,1294,1401` (already "Check the machine connection") | **APPLIED** in `15e8f674`: `loopback_only: "this panel is available only on this machine"` (3 sites). The `loopback_only` code itself is unchanged. |
| 5 | Rail labels Ops -> Activity, Fleet -> Machines, Machine -> Machine details | `OpsRail.tsx`, `OpsWorkspace.tsx` appbar, `.superpowers/sdd/round36-release/o1-contract-fixture.json` | Already on main (#172). No change in this lane. |

Remaining P1 backlog entries not in this lane's top-5 (untouched): `panel_ops.rs:191` "Read
device state", `panel-workspace.js:231` "No operations recorded in Machine work.",
`opsFixture.ts:52` "reported by host", enrollment errors device -> app.

## Tests

- `node --test scripts/panel-workspace.test.mjs` - pre-existing red in this environment, unchanged by
  this lane: node 26 gives 34 pass / 53 fail lines; node 24.22.3 gives 60 tests, 34 pass, 26 fail;
  a `git stash` run on clean HEAD gives the identical 34/53. No test asserts the loopback copy
  (`loopback_only` appears in tests only as an `http.rs` wire code).
- `cargo fmt --check` (from `device/`): rc 0.
- `bash scripts/build-web.sh --check`: rc 0 (console web untouched, committed page not stale).
- `cargo test -p summrise-device panel`: not run - no Rust source changed.
- vitest: no console web suite touched (no console web source changed).

## PR / merge

- PR #187 https://github.com/SilasVale/summrise/pull/187 - opened 2026-12-07T19:47Z.
- CI run 47904750784: landing PASS, macOS smoke PASS, console web FAIL, device core and Windows
  lifecycle still running at the time this lane stopped.
- The console web failure is the browser gate's rendered UI matrix (4 measurements:
  `activity-evidence` labels "Outcome/Status/Input/Call context/Tool/Token" contrast
  4.410 < 4.5 minimum). It is **pre-existing on main**, not caused by this copy change: the latest
  main run at the same base `9b9e6f56` has console web, device core and landing all red too.
- **Not merged** - the rule is merge only when checks are green, and main itself is red at the
  base commit (plus GitHub Actions is in a partial outage per githubstatus.com, Actions
  `major_outage`). This lane's change is copy-only and touches no console web source.
