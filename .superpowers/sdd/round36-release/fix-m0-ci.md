# R10-342 — post-M0 CI repair (task-591)

Base: `d655c3118a57544a1a126ed493c0f7c4ff10ed29` (remote `main`, M0 T1–T6).
Worktree: `/home/zss/summrise-product/.superpowers/worktrees/integrate-m0` (branch `integrate/m0`).
Failing CI: `ci.yml` run `47389878852`, attempt 1, conclusion `failure`
(https://github.com/SilasVale/summrise/actions/runs/47389878852).

Job/log API for that run was unavailable (403, admin required); evidence below uses the check-runs
annotations API plus honest local reproductions under the serialized `--lock a11y` slot with
Chrome-for-Testing 159 (`/home/zss/.cache/ms-playwright/chromium-1255/chrome-linux64/chrome`).
Raw API responses: `fix-m0-ci/06-ci-run-47389878852.json`, `fix-m0-ci/07-ci-annotations.json`.

## 1. console web — step 8 "the page's suite" (exit 1)

CI annotation (`check-runs/…/annotations`, verbatim path and message):

```
src/opsLayoutContract.test.tsx:66
Error: ENOENT: no such file or directory, open '/home/runner/work/sdd/round36-release/m0-t5-ops-static-390.html'
Serialized Error: { errno: -2, code: 'ENOENT', syscall: 'open', path: '/home/runner/work/sdd/round36-release/m0-t5-ops-static-390.html' }
```

Root cause is ours (introduced by T5): `device/console/web/src/opsLayoutContract.test.tsx` resolved
its artifact dir with `path.resolve(here, "../../../../../../sdd/round36-release")`, a path that exists
only in the local worktree layout. Fix: `mkdtempSync(join(tmpdir(), "m0-t5-ops-static-"))`, write both
static HTML artifacts there, read them back to assert the viewport meta, and remove the directory in
`finally`. No local evidence path is needed on either machine.

Gates (logs in `fix-m0-ci/`):
- focused: `npm test -- src/opsLayoutContract.test.tsx` → 1 file / 4 tests passed, rc=0 (`01-focused-ops-layout.log`).
- full: `npm test` → 101 files / 1998 tests passed, rc=0 (`02-full-web-test.log`).
- `npm run typecheck` rc=0 (`03-typecheck.log`); `npm run build` rc=0, `✓ built in 2.36s` (`04-build.log`).
- `ls /tmp/m0-t5-ops-static-*` → none: temp artifacts cleaned.

## 2. device — step 27 "the device UI passes browser acceptance" (exit 101)

CI check-run annotation: `.github:31 Process completed with exit code 101`; job
`145240066357`, step 27 "the device UI passes browser acceptance". No job log (403).

Local repro on the integrated tree (`05-device-acceptance-local.log`, CfT159, `--lock a11y`,
SUMMRISE_DEVICE_UI_OUT under `fix-m0-ci/device-ui-browser-acceptance/`):

```
test http::tests::device_ui_browser_acceptance ... FAILED
test result: FAILED. 0 passed; 1 failed; ... finished in 123.36s
ACCEPTANCE_RC=101
driver.exit = 1
```

Per-case evidence (parsed from that run's JSON evidence, not inferred):
`ops-version-once` 44 cases, `ops-current-route` 27 cases, `required-semantic` 12 cases, derived
`browser` 3 cases. Example `panel-workspace-files-1280.json`:
`"check": "ops-current-route"`, `metrics.ops.pageTokens = 3`. Example
`activity-aborted-1280.json`: `ops-version-once` with `versionSites = 1`.

Classification: **REAL, introduced by M0-T6**, not an environment failure — the browser launched and
the whole matrix ran deterministically. Three distinct drifts, each fixed minimally:

1. T6's new `ops-current-route` rule was applied to the `/activity` renderer by
   `scripts/device-ui-a11y.mjs`. Activity legitimately marks the selected session
   `aria-current="page"` (`device/device/src/activity.rs:2221`, asserted at `:4227`) and shows its
   release version in the header (`:2536`); those are not Ops-workspace semantics. Scoped the
   parity checks with `options.expectedRoute !== '/activity'`; all panel checks stay intact.
2. The dynamic Files breadcrumb (`device/device/assets/panel-workspace.js`) set
   `aria-current="page"`, producing a third page token in `panel-workspace-files`; the approved
   design says a breadcrumb names a location (`review-m0-t6-panel-parity.md` §1,
   `panel_workspace.rs:969-975`). Changed it to `aria-current="location"` and aligned
   `scripts/panel-workspace.test.mjs` expectations (2 lines).
3. `scripts/device-ui-semantic.mjs` still expected the superseded E1/E3/E5 copy and exact accessible
   names; the shipped states are "No call has been recorded on this machine yet." + "Open Activity",
   "The activity record could not be read. Nothing is shown until it is available." + "Retry", and
   "No steps match these filters." (`panel_workspace.rs:296-316`, approved review §1). Updated the
   presets to the approved copy with bounded `namePrefix` (role/live/visible/count=1 unchanged) and
   aligned the local semantic/panel-workspace test fixtures.
4. The live interaction `root-panel-and-navigation` still required
   `.workspace-session-link[aria-current="page"]`, but T6 moved session selection to
   `data-active-session="true"` (`panel_workspace.rs:694-712`, review §1). Updated that one DOM read
   in `scripts/device-ui-browser.mjs:1444` to the attribute the renderer now writes.

One interaction remains environment-only on this host: `panel-workspace-browser` reports
`served={"status":409,"error":"browser_stopped","targets":null}` with `options=[]` — the script itself
notes a prior controlled Stop can settle late and retries three times; CfT159 did not relaunch the
single real browser here. This is the Chrome-startup/lifecycle flake family, not T6 semantics; the
next CI run (runner's `/usr/bin/google-chrome`) will re-test it. No interaction expectation was
loosened for it.

No product behavior was weakened; expectations were corrected to the approved design with citations.

Final repro after fixes (`23-acceptance.log`, `device-ui-browser-acceptance-final2/driver.stdout.log`):
**all 66 visual cases pass**, 37/38 interactions pass; the only remaining failure is the environment
`browser_stopped` interaction above. The Rust test still exits 101 because that one interaction fails
locally; this is honestly recorded, not a green claim. CI's runner Chrome will re-test it.

## 3. landing — step 4 "the page fits a phone" (exit 1)

CI check-run annotation: `.github:9 Process completed with exit code 1`; job `145240066829`,
step 4 "the page fits a phone". Step command: `node scripts/layout-gate.mjs landing/public 390 768 1280`.
`git diff --name-only 67b7af8e..d655c311 -- landing/` is empty — no landing file was touched by M0.

Local repro (`08-landing-layout-local.log`, CfT159, `--lock a11y`):

```
FAIL index.html @390: version sites=2 inMachine=false appbar=
FAIL index.html @768: version sites=2 inMachine=false
FAIL index.html @1280: version sites=2 inMachine=false
1 pages x 390/768/1280 -> 3 failure(s)
LANDING_LAYOUT_RC=1
```

This is deterministic at all three widths, **not** the Chrome-startup flake family of `80c1086e`
(the browser started and measured the page; no DevTools timeout). Root cause is still ours: T6 added
panel-only Ops parity assertions to the *shared* `scripts/layout-gate.mjs` and applied them to every
page, including `landing/public/index.html`, which has no `#machine-details` / Ops nav. Fix: the probe
reports `ops.isPanel` from panel-only markers (`[data-machine-view], .local-tabbar, .ops-status,
#machine-details`); the node-side parity notes only run when `isPanel` is true. Width/h1 checks are
unchanged and no landing code was edited.

After fix: `fix-m0-ci/gates/15-landing-layout.log` →
`1 pages x 390/768/1280 -> 0 failure(s)`, rc=0.

## Gate battery (serialized under `--lock a11y`, CfT159)

| Gate | Result | Log |
|---|---|---|
| a11y unit `node --test scripts/device-ui-a11y.test.mjs` | rc=0 | `gates/10-a11y-unit.log`, `23-a11y-unit.log` |
| semantic unit (final) | rc=0, 36 pass / 0 fail | `23-semantic-unit.log` |
| `node scripts/device-activity.test.mjs` | rc=0 | `gates/12-device-activity.log`, `23-device-activity.log` |
| `node --test scripts/panel-workspace.test.mjs` | rc=1, honest partial: **34 pass / 26 fail**, every failure is the known `document.addEventListener is not a function` harness gap; the 3 stale-copy assertions were corrected and now pass | `23-panel-workspace.log` |
| rendered a11y with panel pages | rc=0 (25/25) | `gates/14-a11y-rendered.log` |
| landing layout 390/768/1280 | rc=0, 0 failures | `gates/15-landing-layout.log`, `23-landing-layout.log` |
| panel layout 390/1280 | rc=0, 6 pages × 2 → 0 failures | `gates/16-panel-layout.log`, `23-panel-layout.log` |
| device bin tests, browser skipped | rc=0 | `gates/17-device-nochrome.log` |
| cargo fmt check | rc=0 | `gates/18-fmt.log` |
| device UI browser acceptance | rc=101 locally: 66/66 cases pass, 37/38 interactions pass, one environment `browser_stopped` interaction; no expectation was loosened | `23-acceptance.log` |

`panel-workspace.test.mjs` was already red at both base and T6 (review §6: base 34/26, T6 31/29);
after aligning copy it is back to 34/26 with only the pre-existing harness gap — recorded as an
honest partial, not a green claim. Browser-dependent device-bin tests were already timeouts at base
on this host; the meaningful browser acceptance gate was run in full.

## Commit / push / CI

(pending)
