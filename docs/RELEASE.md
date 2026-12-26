# Release status

> **2026-12-27 hardening release — v2.2.15 (current).** `v2.2.15` is the published release and
> live canary pointer: source `main` `515e8bfa118dd753785aff6ceac35a5e7a20def5`, annotated tag `v2.2.15`, GitHub release
> `498685274` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.15`, published
> `2026-12-26T17:45:16Z (01:45:16 CST 2026-12-27)`, prerelease, 22 assets, unsigned R1/D2), source-SHA CI run `51978029598`
> (attempt 1, all five jobs success, 16:50:20–17:12:22Z, run completed 17:12:23Z) and installer run `51980755738` (attempt 1, both jobs success, Linux hub/broker/relay 17:12:52–17:18:09Z and Windows installer 17:18:11–17:42:23Z, run completed 17:42:23Z, 22 assets in the draft release bundle). The mirror
> `/installers/releases/v2.2.15/canary/` is installed and the pointer is `2.2.15` (`48730d3a814941aa5f06be563e7850f910a2f78bf08fb172e3bf83e8c561eafe`,
> 605 bytes; previous `a2eb67618c251d40bee779290eac30db09c22d99450f264cd3f0f2375ae674b3`; rollback pointer/mirror
> **`2.2.14`**, with 2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained; `verify-release`
> **67 PASS / 0 FAIL, VERDICT=PASS**). **Hardening release — the 2.2.14 read-only desktop AI workbench stands; no
> new workbench feature and no new page chrome.** Safety: **A1 break-glass** lives outside the
> workbench — desktop tray and application-menu **Stop AI Work** / **Resume AI Work** and
> `scripts/operator-stop` (`stop|resume|status --port`) call the local operator API
> (`POST /api/local/operator/stop`; resume is `POST /api/local/operator/pause` with
> `scope:"all",paused:false`); stop pauses all AI work, cancels in-flight calls and pending
> approvals, audits the existing `operator.paused` row with reason `operator_stop` and returns
> counts; the workbench gains no control and no system-wide hotkey is added. **A2 approval
> honesty** — the 2.2.14+ page declares `approval_ui=0` on its single `/events` viewer and the Access
> page warns on `ask_tools` / `browser_actions=ask`; when only non-approval viewers are connected
> an Ask fails fast with `approval_unavailable` and cause `no_approval_surface` (no pending row,
> no 60 s wait), while a legacy approval-capable `/events` viewer keeps the pending/allow/deny
> flow. **A3 plugin mutation operator-only** — `plugins.add`, `plugins.remove` and
> `plugins.restart` are out of the AI full profile and never advertised to AI (`-32602` on AI
> doors); the AI profile is 38 core + 19 full = 57 advertised plus 7 operator-only/internal
> (`txn.*`, `browser.cast`, `plugins.add/remove/restart`), the page/legacy 64-tool catalogue keeps
> them and page install still works. Plugins run unsandboxed code as the device user (SYSTEM when
> the service is SYSTEM); install only trusted code. **D4/F3 fixed** — the Setup upgrade probe
> skips the live `chrome-profile` at the data root, so a rollout no longer pre-stops the browser
> engine. **D1** page tests pin `TZ=UTC` in the test wrapper so `npm test` passes under a non-UTC
> system TZ; **D2** a headless real browser loads the 9VH/84T local page and asserts the workbench
> DOM and the absence of retired human-control hooks (84T PASS; 9VH PASS; DOM/markers/absence/screenshot
> pass; see `D2_STATUS`); **D3** the hub rollback drill
> (`PASS`) is recorded; **C1** split current truth from history; **C4** reused
> `tools/release/` helpers; **B2/B3** pilot kit and acceptance addendum. **MCP protocol version
> unchanged; the A3 counts above change the AI tool profile only — no group-state/schema,
> data-layout or token-format migration, no new dependency and no DSH restart**; active fleet
> tokens keep their signed snapshots (older tokens carrying plugin mutations show `extra_tools`
> until re-minted). **Verification:** `cargo fmt --check`; workspace clippy (`-D warnings`); full
> 18-crate device suite 4218 passed / 0 failed across the 18 workspace crates, summrise-device unit suite 2412 passed / 0 failed; `cargo xwin check` for Windows; desktop Electron suite
> 249 passed / 0 failed (Electron shell suite); page `npm run typecheck`, `npm test` (`TZ` pinned in the test wrapper; also run
> under a non-UTC system TZ and UTC) (208 files; 4897 passed, 2 expected fail (TZ=UTC and TZ=America/Los_Angeles runs)), `npm run build` and
> `./scripts/build-web.sh --check`; real-browser `gate:local` (all 7 legs passed (local, ai, states, layout, access, remote, en)); live verification on
> the hub and both Windows machines (LIVE_VERIFY PASS — hub 2.2.15 health/panel/page idle; A1 scripts/operator-stop stop/cancel/resume (calls_cancelled=1); A2 ask fast-fail; A3 38-tool core tools/list + plugins.add -32602; live C2 task + workbench; diagnostics; 9VH/84T state/page/C2, CP936 encoding, page-holder A1 stop/resume and live follow; D2 9VH PASS and 84T PASS; R-3/B1 separately PARTIAL); static gates `check-monolith-ratchet`,
> `check-architecture`, `check-activity-contract`, `doc-gate-map`, `check-no-console`,
> `check-brand-assets`, `check-hostless-copy`, `check-run-limits`, `scripts/check.sh --fast` and
> `git diff --check` pass. **Rollout:** hub on 2.2.15 `role: node`, oracle forward target
> `100.85.163.159:34337` → `100.85.163.159:36708`, group `Local` 3/3; 9VH upgraded
> 2.2.14→2.2.15 (01:49:02–01:49:48 CST (Setup started 01:49:02; 2.2.15 observed 01:49:48; desktop restart + final verify 01:56:04)); 84T (01:57:57–01:58:34 CST (Setup started 01:57:57; 2.2.15 observed 01:58:34; desktop restart + final verify 01:59:17)); both preserve data/ACL,
> relaunch the desktop (5 processes), serve the 2.2.15 page and keep `2.2.14` as
> previous. **Post-release cleanup:** 9VH task-4c718d6e44c83388-d13ce3-1 and 84T task-fe209fc2c119e368-29b735-1, task-fe209fc2c119e368-29b735-3 paused+completed; running_after=[] and leaked=[] on both; no MCP target call after cleanup. The pre-2.2.15
> hub backup is at `/var/backups/summrise-pre-2.2.15-20261226T174601Z`. **Docs closeout:** commit on main after the release; its CI run id/result is recorded in the evidence root (docs-ci-run.json, docs-ci-jobs.json, EVIDENCE.md). **Known limits:** the read-only
> workbench carries its 2.2.14 limits (live strip at most three bounded client-side observe
> streams; no task-level `failed` state or retry; remote non-main live tails not fetched; view-only
> stage; landing: not deployed (OWNER; landing deploy is a separate manual dispatch; tree copy and landing gate are current; OG card is the earlier render)); `ask_tools` / `browser_actions=ask` cannot be decided in this
> UI and now fail fast; plugin installation is operator-only and unsandboxed; releases remain
> unsigned (R1/D2) and macOS is not a supported platform; the external pilot (B4) and the Phase 2
> hardening items (A4/A5, C2, C5, D5, D6, E2–E4) remain open. **Acceptance:** the signed 2026-12-20
> verdict stands — **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN on 2026-12-20; waivers in
> the acceptance report) — and 2.2.15 is a hardening release, not a new `R-1`..`R-6` round. The
> [2026-12-27 acceptance addendum](design/2026-12-27-acceptance-addendum.md) records the closeout
> facts, the re-scoped `R-3`/B1 entry (`R3_STATUS`: PARTIAL; `R-3` was NOT RUN on 2026-12-20)
> and the hub rollback drill (`ROLLBACK_STATUS`: PASS); it is not a new operator
> sign-off. Evidence: `/mnt/build/lanes24/lf-evidence/2.2.15-hardening/` (`EVIDENCE.md`, `CHECKLIST.md`, gate logs, live-verification
> JSON and screenshots, `R-3-20261227/`, rollback log, `gate-full/`).

> **Prior release records (2026-12-26 and earlier; historical, not current):** the 2.2.14 release
> record is in
> [docs/history/2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md); the
> 2.2.13–2.2.0 per-release prior-state blocks, the old "Where the release stands" table, the
> 2.2.7–2.2.0 canary records, the 2.2.1 hostless candidate record, the old release-tooling state and
> the 2.2.0 canary checklist are preserved in
> [docs/history/2026-12-26-release-history.md](history/2026-12-26-release-history.md).

## Where the release stands

| Stream | State |
|---|---|
| **2.2.15 hardening canary (current)** | Published 2026-12-27; source `main` `515e8bfa`, tag `v2.2.15`, release `498685274`, 22 assets, unsigned R1/D2; hub/9VH/84T on 2.2.15; group `Local` 3/3. Details in the block above. |
| **2.2.14 (rollback)** | Retained pointer/mirror and assets; 2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained. Record: [2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md). |
| **2.2.13 / 2.2.2 / 2.1.0 / 2.2.0 / 2.2.1** | Withdrawn and deleted, or historical; see the [history archive](history/2026-12-26-release-history.md) and git history. |

**Acceptance (signed 2026-12-20; unchanged):** **accepted canary, PARTIAL / WAIVED** — not a full
`R-1`..`R-6` PASS (`R-3` NOT RUN on 2026-12-20; waivers in
`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). The
[2026-12-27 acceptance addendum](design/2026-12-27-acceptance-addendum.md) records the 2.2.15
closeout facts, the re-scoped `R-3`/B1 entry (`R3_STATUS`: PARTIAL) and the hub rollback drill
(`ROLLBACK_STATUS`: PASS); it is not a new operator sign-off and does not change the
signed verdict. `R-1` visual/serial, `R-5` scale, `S5.2` pilot and the external pilot (B4) remain
waived/pending; 2.2.15 is a hardening release, not a new `R-1`..`R-6` round.

## Release tooling and signing (current)

The release shape is the **8-role / 22-asset** staged bundle: `scripts/stage-release-bundle.py`
stages and verifies it; `scripts/deploy/candidate-check.py`, `scripts/verify-release.py`,
`scripts/deploy/mirror-pointer.py`, the GitHub API (release draft/publish) and the controlled
mirror/pointer steps run the candidate/mirror/pointer/verify flow. Reusable helpers live in
[`tools/release/`](../tools/release/README.md): `tools/release/current-state` validates and
renders the current-state facts from a closeout-values file, and `tools/release/prune-evidence`
prints (and with `--apply` prunes) large intermediate release artifacts while keeping JSON, logs,
screenshots, reports and scripts; the 2.2.15 evidence package stays under the evidence root. The
retired 2.1.0 Root finalizer lane and its history are recorded in the
[history archive](history/2026-12-26-release-history.md).

**Signing exception (operator decision D2; accepted for the 2.2.x canaries through 2.2.15):** the
Actions repository has the Ed25519 release/launcher seeds but no Windows Authenticode certificate;
installers and payloads are unsigned (R1/D2) and Windows may show "Unknown publisher". Each
release record states the unsigned exception; the operator owns any change.

## Adding a new release (next closeout)

1. At the top of this file, add the new dated current block (source/tag/release/CI/installer,
   pointer, rollback, verification, rollout, cleanup, known limits, acceptance, evidence) above
   the existing block.
2. Move the superseded current block into a new dated file in `docs/history/` linked from
   [docs/history/README.md](history/README.md) (2.2.15 did this in
   [docs/history/2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md)), and update
   the "Where the release stands" rows and rollback assets in the new current block.
3. Update the matching current blocks in `README.md`, `AGENTS.md`, `docs/PRODUCT.md`,
   `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md` and `docs/QUICKSTART.md`; keep
   older facts in the archive, not in the current blocks.

For build/test commands and the runtime map see [OPERATIONS.md](OPERATIONS.md) and
[device/README.md](../device/README.md). For the current status see
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md).
