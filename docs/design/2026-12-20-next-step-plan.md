# Next-step work plan (2026-12-20)

**Status (historical working plan, 2026-12-20; updated 2026-12-29):** work plan requested by the
operator on 2026-12-20; the next candidate was released as **`v2.2.3`** (`8bb34136`, release
`489790859`, installer run `50592567070`) and rolled out to hub/9VH/84T. 2.2.2 was withdrawn
after its real 9VH upgrade exposed the pointer-ACL regression (fixed and re-verified in 2.2.3;
see `docs/RELEASE.md` and `/mnt/build/lanes24/lf-evidence/2.2.3-release/`). That release is
historical: `v2.2.20` is the current release ([RELEASE.md](../RELEASE.md)) and acceptance is
signed **accepted canary, PARTIAL / WAIVED** (2026-12-20; the 2.2.15–2.2.20 addenda record the
later reruns, rollbacks and cleanup). This remains a working record, not an acceptance record.

Evidence root for this plan:
`/mnt/build/lanes24/lf-evidence/next-phase-20261220/`
Hostless cutover evidence (already recorded):
`/mnt/build/lanes24/lf-evidence/hostless-cutover-20261220/`

## 1. What is already done (2026-12-20 01:19–01:22 CST)

- The operator-directed hostless cutover was executed on the hub (`vm2`) and both Windows
  members (`DESKTOP-84T3LIN`, `DESKTOP-9VH92BJ`). The hub import ran at 01:20:17; both
  Windows agents imported and restarted.
- The hub first failed to open its hostless group store because the import ran as `root`
  while the service runs as `summrise`: `/var/lib/summrise-hub/group-hostless` was
  `root:root 0700`. Fixed with `chown -R summrise:summrise` and a service restart at
  01:21:01.
- Verified after the fix: hub `/health` `role:"node"` version `2.2.1`; `/api/group/status`
  `joined:true`, group `Local` (`36bf5974…`), genesis fence `da217748…`, 3 members / 3
  admins; `/api/group/fleet` online 3/3, sync `fresh`, `reachable_peers:2` / `total_peers:2`.
  The group is on the hostless ledger at `/var/lib/summrise-hub/group-hostless/v1/ledger.json`.
- Rollback material exists under
  `hostless-cutover-20261220/rollback-backup/` (including the stopped-hub backup) and the
  bundle/genesis/fence records under `hostless-cutover-20261220/flag-day/`.
- Verified in the closeout pass (02:07–02:55 CST, evidence under
  `next-phase-20261220/`): the hostless hub `/health` reports `role: node`, version 2.2.1;
  `/api/group/status` shows group `Local`, 3/3 members and admins, fence `da217748…`;
  `/api/group/fleet` shows 3/3 online. The hub's own `/mcp/all` door returns the 38-tool core
  profile for each machine (`topology-final/mcp-all-tools.json`), and the page-to-member hop
  `POST /api/group/mcp` reaches 84T and returns the 64-tool page catalogue
  (`topology-final/page-group-mcp-84t.json`). A real MCP-driven task through the local `/mcp`
  completed terminal/files/runs/browser calls with zero approvals, real windows and page
  screenshots (`mcp-ui-final/`). The cutover HTTP server on port 8765 was stopped (port closed).
  Residual cleanup items: the old `nginx` `console-saisi.conf` site, the `console`/`mcp` ingress
  entries in `~/.cloudflared/config.yml`, and the legacy local broker/relay ports 8443/8444 are
  left in place for now (the `zss-dsh` tunnel and DSH session depend on cloudflared; the broker /
  relay may still serve legacy mesh peers until the operator removes them); see W5 below.
  The 2.2.1 canary itself did not re-verify any acceptance row.

## 2. Operator requirements collected 2026-12-20

1. **Operation display must be a real simulated desktop, not a static mock.** Multiple
   independent windows; windows can be dragged freely by the title bar, focused/brought to
   front, closed/minimized/maximized; a working Dock restores/reopens them; window overview
   (Mission Control) reflects real windows. It must not feel like a pasted screenshot.
2. **Honest, useful window content.**
   - Before an AI task/session exists, do not render fake `浏览器会话` or `终端会话 #1`
     windows, do not render the generic TerminalWorkspace session manager
     (`Sessions on this machine` / `New session` / `Connect…` / `Refresh`) inside the AI
     operation display, and do not render empty `暂无画面` placeholders as if sessions existed.
   - A Terminal window must correspond to a real AI terminal session and show that session's
     live observation output (or the real interactive view after takeover). Multiple real
     terminal sessions are separate windows. Browser/Files/Runs/Screen windows appear only
     when the task actually uses them or has content for them.
   - The idle desktop states clearly what it is waiting for and how to connect an AI client;
     local machine tools are explicit, separately labeled (e.g. `本机终端`) and opened only
     on purpose, never auto-shown as an AI session.
3. **Test the pages ourselves, with real browsers, and fix what we find.** Do not ask the
   operator to refresh, screenshot or inspect pages. Drive the pages with Playwright, capture
   screenshots/logs, and fix display or operation defects found in the same pass.
4. **Prefer testing through the MCP we designed.** Use the product's own MCP surfaces
   (local `/mcp`, group `/mcp/all`, page `/api/group/mcp`, task/tool calls and observation)
   to exercise the real machines and pages; repair the hostless MCP path where it is broken
   instead of bypassing it with ad-hoc requests. Frontend tests should be driven through
   MCP; add MCP page-screenshot support if the existing browser/screen tools cannot capture
   the local page, so the test loop does not rely on a human taking screenshots. Report
   evidence from MCP calls plus the page.
5. **Consolidate data under the installation directory.** The operator dislikes scattered
   data (`C:\ProgramData\Summrise`, `C:\ProgramData\SummriseHelper`,
   `C:\ProgramData\SummriseBridge`, `C:\ProgramData\Summrise-hold`, plus the install tree).
   Product data should live under `<install>\data` (Windows; Linux hub evaluated the same
   way), with installer/update/uninstall/ACL/migration/rollback handled; pages and onboarding
   must show the real path. Do not hot-patch the live cutover data layout; land it on the
   next version candidate with a verified migration.
6. **Operations must be fully automated; manual/access-control design is deferred.** The
   operator directed on 2026-12-20 that operations must run end-to-end without manual
   intervention; do not build manual access/approval controls for now. Routine AI calls
   (`terminal.*`, `files.*`, `runs.*`, `browser.*`, …) must execute automatically without a
   per-call `允许一次` click or operator presence; the next candidate defaults to automated
   execution and records everything in the audit/event streams for display. Human-control
   surfaces in the page remain compatible where they exist, but they are not a required
   step for automation. Cutover/upgrade/migration/health-check/rollback steps must also be
   automated with checks and rollback instead of operator commands/refreshes.
7. **Finish the hostless closeout honestly.** Update docs/RELEASE/acceptance for the
   executed cutover, record skipped rows and risks, retire obsolete topology/helpers, and do
   not claim more than verified evidence supports.

## 3. Workstreams and order

### W0 — Plan, baseline, evidence (this document)

- Create the goal and this plan; create evidence directory.
- Capture baseline of the current live pages (hub local page and, through the restored MCP/
  page path, 84T/9VH) and of the current page at the repo HEAD before UI changes.
- Keep the goal and this document in sync as facts change.

Done when: this document is committed/linked from [docs/README.md](../README.md), the goal
is active, and baseline evidence is stored.

### W1 — Hostless closeout + MCP-first verification path (do first)

Tasks:
1. Re-verify hub, 84T and 9VH after the hub restart through our own tooling: group status/
   sync/presence, direct local pages (real browser), and the device status APIs. No operator
   action.
2. Restore a self-service hostless MCP verification path:
   - Current facts: `mcp.saisi.online` → Cloudflare tunnel → vm2 nginx → old hub entry
     (7736) is dead after cutover (502); the harness MCP token is not valid for the hostless
     group, and the old `mcp__summrise__*` tools cannot reach 84T/9VH. The hub hostless
     `/mcp/all` door is reachable on loopback; member doors are loopback-only by design.
   - Establish the designed hostless path for tests: migrate/re-mint the harness fleet token
     on the hostless hub, point the harness at the hub's direct `/mcp/all` door, and use the
     designed group/page or direct-member path for 84T/9VH (including verifying the work DSH
     bridge that reaches 84T). Do not resurrect the old hub-entry aggregator.
     The designed page-to-member hop `POST /api/group/mcp` on the hub is the likely
     operator-free way to reach 84T/9VH through the hostless mesh from this harness; fleet
     tokens still cover `/mcp/all` for AI clients (core/full profile tests), and the work
     bridge covers the AI door on 84T.
   - Verify MCP `initialize`, `tools/list` (core profile), a task created through
     `task.*`/AI tools, observation frames, and the approval lifecycle; use this path to
     drive the page checks in W2 and record MCP request/response evidence.
   - Fix MCP/scope/tool defects found (e.g. stale token scopes, device scope errors, missing
     hostless routes) and add/refresh a regression test or documented operator-free check.
3. Record the current topology and retire what is obsolete only after the direct path works:
   old hub-entry nginx routes, legacy local broker/scheduled tasks, STUN forwarder, unused
   reverse tunnels, work DSH config, temporary cutover agents/tasks, askpass, coordination
   server, old MCP sessions/tabs. Keep the rollback backups until the operator signs off.
4. Update the hostless/cutover record: release/acceptance status rows, executed cutover,
   skipped S5.2 real-group pilot, rollback plan, residual risks. Keep honest gaps.

Done when: status/fleet and the pages are verified by us; the designed MCP path works and
has evidence; obsolete topology is removed or explicitly listed with owner/follow-up; docs
reflect what was verified.

### W2 — Operation desktop redesign (frontend; user-facing priority)

Design decisions (default; adjust only with evidence or operator input):

- **Mode 1 — no AI task: idle desktop.** No pre-created AI windows. The stage shows a calm
  idle desktop with a short explanation + `查看接入方式`; a dock/entry gives explicit access
  to local tools if needed (`本机终端` etc.) and never masquerades as an AI session. No fake
  browser chrome/menu bar or decorative Wi-Fi/time strip; no "Sessions on this machine"
  unless the operator explicitly opened the local Terminal tool.
- **Mode 2 — active AI task: AI operation desktop.** Windows are materialized only from
  actual task calls/sessions/observation. Each window is bound to its real session/tool and
  labeled honestly; multiple sessions of the same kind (especially terminal) are separate
  windows. With no calls/sessions yet, show a desktop-level `AI 已接入，等待首个操作`
  state, not fake windows. Windows remain read-only observation until takeover; after
  takeover the relevant window becomes interactive (`你已接手`).
- **Window manager:** open/minimize/close/maximize state; top-most active window with
  z-order; drag from title bar with pointer capture, clamped inside the desktop, smooth
  (1:1 pointer tracking), responsive to resize; double-click title bar toggles maximize;
  Escape/closing behaves predictably; keyboard-accessible window buttons and arrow-key move
  when title bar is focused. Controls are real buttons with Chinese aria-labels and visible
  hover/focus states (replace purely decorative traffic lights with working
  close/minimize/maximize controls). Bring-to-front and switching via title bar, Dock, tabs
  or Mission Control must stay consistent with `跟随 AI`.
- **Dock / window overview:** Dock buttons open or focus windows and show open/active state;
  closed windows remain reachable from the Dock (or an explicit window list). Mission
  Control shows only real windows (or a clear none state), never invented session cards.
  Remove the duplicated `更多` window menu or make it use the same controller.
- **Copy & states:** no `暂无画面`/`终端会话 #1` in idle; honest waiting/error/ended/offline/
  read-only/takeover labels; no English session-manager copy inside AI windows. Keep local
  tools' own UI out of the AI stage unless explicitly opened as a local tool.
- **Code direction:** introduce a focused desktop/window-manager component or hook (state,
  drag, controls, geometry, focus) used by `DWorkbench`; rework `DStage`, `LocalApp`
  window focus/follow plumbing, `aiTaskWindows` (derive actual windows instead of
  unconditional Browser/Terminal/Files), `localAiCopy.ts`, `local.css`/`d.css`; remove or
  rewrite obsolete Mission Control/more-menu expectations.
- **Verification:** update vitest/jsdom tests and `gate-local.mjs`; run real-browser tests
  ourselves: initial idle state has no session windows; MCP task brings real windows;
  drag changes geometry (and persists while switching); close removes and Dock restores;
  minimize/maximize; multiple windows focus/z-order; takeover/read-only; narrow viewport;
  no console errors; attach screenshots under the evidence root. Build the page and verify
  `scripts/build-web.sh --check` (or refresh the committed bundle per repo rules).
- **Delivery:** implement and prove in the repo first; then prepare the next version
  candidate with the page change. Do not mutate the running 2.2.1 binaries in place.

Done when: the real-browser checks above pass with evidence; tests/gates are green; docs
describe the new stage; no fake pre-created session windows or session-manager UI remain in
the AI stage.

### W3 — Data consolidation under the installation directory (next-version candidate)

- Define layout: Windows device data under `<install>\data` (state, identity, token, group,
  workspace, browser profile, record, logs, helper port/token, etc.); the helper's public
  pointer stays reachable to the desktop shell with the right ACL. Linux hub evaluated for
  the same rule (e.g. `/opt/summrise-hub/data` + systemd `ReadWritePaths`) or documented
  OS-specific exception if a safe install-dir layout is not workable.
- Change installer defaults/build, launcher data default/discovery, desktop helper path,
  onboarding/access-card path display, settings/backups/update/uninstall behavior, ACL
  protection, and the update candidate probe. Upgrade must never overwrite/delete data;
  silent uninstall keeps data; interactive uninstall asks before deleting.
- Automatic migration from the old `C:\ProgramData\Summrise` + `SummriseHelper` state:
  stop service, backup, move/copy, verify, update service registration/launcher hints,
  restart; idempotent; rollback on failure. Session/browser data preserved.
- Tests: Windows lifecycle/installer tests where available (and Linux-side equivalence),
  migration/rollback tests, ACL/read-only checks, uninstall/upgrade preservation. Update
  docs/OPERATIONS and user-facing paths.

Done when: tests prove install under one directory, upgrade and silent uninstall keep data,
migration is verified with rollback recorded, and no product data remains scattered outside
the chosen root (except documented OS-required pointers).

**Status (2026-12-20 15:40 CST): verified on Windows CI and both real canary devices; shipped in
2.2.3.** The decision record and exact test matrix are in
[`2026-12-20-data-layout.md`](2026-12-20-data-layout.md): Windows durable data moves to
`<install>\data` with SYSTEM/Administrators ACLs; the installer passes `--migrate-from` for an
automatic copy → SHA-256 verify → marker → atomic rename migration, post-health legacy cleanup,
rollback on failure, data-preserving silent uninstall, and an explicit interactive delete prompt.
The only outside pointer is `C:\ProgramData\SummriseHelper` (`device.port`, `helper.token`), whose
directory is pinned without `/T`; stale per-boot files are deleted after `StopRuntime` so the
restarted device creates fresh inheriting files (fix for the 2.2.2 `icacls /T` empty-DACL
regression; CI asserts `BUILTIN\Users` in the SDDL and `device.port` equals the serving port).
Linux hub keeps `/var/lib/summrise-hub` as a documented OS-specific exception
(`ProtectSystem=strict`). **Verified:** installer run `50592567070` built `SummriseSetup-2.2.3-canary.exe`
and passed fresh `/S` install with seeded legacy marker, same-root reinstall, silent-uninstall
data retention, ACLs and pointer readability (`installer-run-logs/`, `2.2.3-release/`); 9VH
upgraded through Setup from 2.2.2 to 2.2.3 (782-file marker retained, legacy absent, pointer
recreated readable); 84T upgraded from 2.2.1 to 2.2.3 (1,666 files / 2,674,514,116 bytes migrated
from `C:\ProgramData\Summrise` to `E:\Program Files\Summrise\data`; legacy preserved while
`broker` existed, broker relocated to `E:\SummriseBroker`, legacy root and duplicate `data\broker`
removed; group 3/3 held). **Not verified:** interactive uninstall dialogs, the `--install-service`
rollback path on a real desktop, and a dedicated Windows-only migration lifecycle test (tracked
follow-up); `R-6` visual/a11y sign-off remains unrun.

### W4 — Full automation; defer manual access control (next-version candidate)

- Operator direction (2026-12-20): operations must be fully automated; do not consider
  manual access/approval control for now. The next candidate defaults to **automatic
  execution**: routine AI calls execute without per-call approval or an operator click,
  including terminal/files/runs/browser operations; no manual grant is required.
- Implement this as an explicit runtime/policy default (e.g. approval policy `ask_tools`
  empty / auto mode for the automated phase) rather than deleting the underlying
  mechanisms silently; every call still lands in events/audit and is displayed on the
  page. Keep the page capable of rendering pending approvals if an existing policy or test
  fixture emits them, but automation must not depend on them. The local operator-grant
  design is recorded as deferred follow-up, not implemented now.
- Automation must cover the whole loop we control: MCP task start → operations →
  observation/page display → task end, plus cutover/upgrade/health checks, with preflight,
  verification and automatic rollback where a change can fail. Pages update live through
  events; no manual refresh.
- Tests: automated MCP-driven task with terminal/files/runs/browser calls completes without
  approvals or clicks; audit/events/display correct; negative tests that approval-required
  policy still works if configured; docs update the automation decision and deferred
  access-control risks.

Done when: with default policy, an MCP-driven task executes terminal/files/runs/browser
operations end-to-end without any local-page click, observation and page show it, and no
operator action is required; manual approval/grant controls are explicitly deferred.

**Status: done (02:55 CST).** `DEFAULT_ASK_TOOLS` is now empty in
`device/device/src/operator/policy.rs`; configured `ask_tools`/`browser_actions=ask` still asks
and read-only tools never ask. Evidence: policy tests and configured-approval-flow tests in
`mcp-ui-final/`; `mcp-ui-final/mcp-ui-gate-report.json` records 38 tools, a completed task with
`calls=29, approvals=0, failures=0, refusals=0, sessions=4`, real windows
`browser,terminal,files,runs`, 0 approval cards on the page and two page screenshots captured
through `browser.screenshot`. The page auto-follow fix (`82ba0813`) ensures a new task takes over
from a stale ended selection; gate-local caught and the MCP gate re-verified it. The local
operator-grant design is deferred and not implemented.

### W5 — Integration, verification, release candidate, cleanup

- Rebuild affected artifacts (page → embedded, binaries for candidate), run the full
  relevant gates: Rust workspace tests/clippy, page typecheck/vitest/build-web check,
  `gate-local` real-browser gate (and the real joined-group browser run where applicable),
  Windows lifecycle CI-equivalent where boots are available; rerun integration via our MCP.
- Update docs/RELEASE/acceptance/status with evidence paths and honest residuals; commit in
  logical units only after each unit's checks pass. Prepare/roll out the next canary only
  after verification and with rollback; leave 2.2.1 as rollback until then.
- Clean up: stop the old cutover HTTP server, remove askpass, unregister cutover scheduled
  tasks, close stale sessions/tabs/processes; keep evidence and rollback archives.

Done when: verification matrix is attached, docs match reality, commits are pushed/landed
as agreed, and residual risks/blockers are listed.

**Status at 15:40 CST (after the 2.2.3 release and rollout):** 2.2.3 published and deployed;
cutover HTTP server stopped; temp MCP fleet token `lead-222-release` revoked; nginx
`console.saisi.online` static-artifacts-only; cloudflared `console`/`mcp` ingress removed;
vm2 legacy broker 8443 stopped/disabled (relay 8444 kept); oracle forwarder target updated to
`100.85.163.159:58456`; Windows rollout tasks/scripts/temp removed and all temporary MCP
tasks/tabs ended; evidence and rollback archives kept (`2.2.3-release/`, `2.2.1` rollback mirror).
See `docs/RELEASE.md` §2.2.3 canary record and `docs/OPERATIONS.md` for the live state.

## 4. Verification matrix (to fill with evidence)

| ID | Check | Method | Status |
|---|---|---|---|
| W1-1 | Hub hostless group status + fleet online 3/3 after restart | own API + page | PASS — `topology-final/health.json`, `api-group-status.json`, `api-group-fleet.json` |
| W1-2 | 84T/9VH hostless status + sync after hub up | MCP/device API + page | PASS — fleet 3/3 online; page hop to 84T `topology-final/page-group-mcp-84t.json` |
| W1-3 | Hostless MCP harness: initialize/tools/list/task/observe/approval | designed MCP path | PASS — `/mcp/all` 38 core tools per machine + `/api/group/mcp` 64-tool page catalogue; local `/mcp` full task in `mcp-ui-final/` |
| W2-1 | Idle desktop has no fake session windows, clear next action | real browser + screenshot | PASS — `gate-final-20261220/en-idle-desktop-1600x896.png`; gate-local `local`/`en` legs |
| W2-2 | Windows drag freely and stay clamped; focus/z-order | real browser pointer drag + assertions | PASS — gate-local `local`/`ai` legs in `gate-final-20261220` |
| W2-3 | Close hides, Dock restores; minimize/maximize work | real browser clicks | PASS — gate-local `local`/`ai` legs; `desktop-maximized-1600x896.png` |
| W2-4 | Real AI task opens only real session windows; terminal shows live output | MCP-driven task + browser | PASS — `mcp-ui-final/` (windows `browser,terminal,files,runs`, 29 calls, 4 sessions); `ai-1600x896.png` |
| W2-5 | No `Sessions on this machine`/`New session` in AI stage | DOM assertions + screenshot | PASS — gate-local assertions + screenshots; page tests 4,687 passed / 2 expected fail |
| W2-6 | Page tests/typecheck/build-web/gate-local green | commands + logs | PASS — `tsc=0`; `npx vitest run` 196 files/4,687 passed; `gate-local` 5/5 legs; `build-web.sh --check` after commit |
| W3-1 | Data under install dir; upgrade/silent uninstall preserve data; ACL | Windows CI installer run + real 9VH/84T upgrades | PASS — installer run `50592567070` fresh/reinstall/silent-uninstall + pointer SDDL/port; real 2.2.3 upgrades on 9VH/84T with `<install>\data`, data ACL SYSTEM/Administrators, legacy removed (`2.2.3-release/installer-run-logs/`, `windows/`) |
| W3-2 | Old ProgramData migration + rollback | migration tests + real Windows migration/health/legacy cleanup | PASS with caveat — 12 transaction tests + 9VH (2.2.2-era migration marker) and 84T real migration (1,666 files / 2,674,514,116 bytes, health-gated, legacy cleanup, broker preserved then relocated); `--install-service` rollback path itself not exercised on a real desktop |
| W4-1 | Default policy runs routine terminal/files/runs/browser calls without approval/click | MCP-driven task + page/events | PASS — `mcp-ui-final/mcp-ui-gate-report.json`: 29 calls, 0 approvals, 0 approval cards |
| W4-2 | Audit/events/display correct; configured ask-policy still honored; deferred controls documented | tests + docs | PASS — `operator::` 43 tests, `mcp::tests::operator::` 10 tests, full `summrise-device` 2,383 passed; audit events 10 with 0 approval events; docs updated |
| W5-2 | MCP page screenshot (existing browser/screen tools or added tool) drives page tests | MCP call returning image | PASS — `gate-mcp-ui.mjs` uses `browser.screenshot`; `mcp-ui-final/page-{before,after}.png` (1280×657) |
| W5-1 | Gates + docs/acceptance/RELEASE truthful; cleanup done | command logs/evidence | PASS for release/cleanup — CI `50590405864`, installer `50592567070`, `verify-release.json` 67/0, hub/9VH/84T rollout evidence, cleanup logs (`2.2.3-release/`); acceptance rows `R-1`..`R-6` remain NOT RUN |

## 5. Invariants and constraints

- No login, operator token, cookie, public console origin, or old hub-entry route is
  resurrected. The local page stays loopback + same-origin; group admin is local group state.
- AI tokens never grant page admin; AI cannot self-approve or self-grant. Approvals and the
  new unattended grant are decided on the target machine's local page only.
- Events/connections stay first-class; no polling/heartbeat, no manual refresh requirement.
- Keep product/brand rules and both Option D locales (English default with a 中/EN switch,
  technical nouns preserved); repo docs/commits English; talk to the operator in Chinese.
- Do not hot-edit the running 2.2.1 cutover state/topology without backups. Product changes
  (data layout, unattended policy, UI redesign beyond verified emergency fixes) land on the
  next verified candidate with rollback.
- Test through the designed MCP surfaces and report MCP + page evidence; do not treat a
  passing HTTP smoke or a single browser screenshot as proof of the full flow.

## 6. Working artifacts

- Hostless cutover evidence and rollback material:
  `/mnt/build/lanes24/lf-evidence/hostless-cutover-20261220/`
- New evidence: `/mnt/build/lanes24/lf-evidence/next-phase-20261220/`
- 2.2.3 release/rollout/cleanup evidence: `/mnt/build/lanes24/lf-evidence/2.2.3-release/`
  (withdrawn 2.2.2: `/mnt/build/lanes24/lf-evidence/2.2.2-release/`)
- Page source: `device/console-page/web/src/local/`; gates: `device/console-page/web/scripts/gate-local.mjs`;
  design/contract: `docs/design/2026-12-18-mcp-api.md`, `docs/PRODUCT.md`, `docs/RELEASE.md`,
  `docs/design/2026-12-19-final-ui-mcp-acceptance.md`.
- Temporary items from the flag day: cutover HTTP server 8765, `/tmp/.askpass-lead`, Windows
  `SummriseHostlessCutover` tasks/scripts, old harness MCP sessions/tabs, obsolete topology
  services — **removed 2026-12-20** (nginx/cloudflared/broker cleanup and token revoke recorded in
  `2.2.3-release/cleanup/`; 84T broker relocated, relay 8444 kept as fallback, vm2 DSH restart
  still pending as operator follow-up).

## 7. Expected effort (working estimate, 2026-12-20 01:35 CST)

Assumes no new scope, uninterrupted agent work, and the Windows/CI runners being available
when called. Cross-machine live checks and the Windows lifecycle/installer runs are the
long poles; estimates are wall-clock, not hands-on time.

| Deliverable | Estimate |
|---|---|
| Operation-display redesign in source + real-browser proof/screenshots + updated tests/gate | 2–4 hours (first usable build in ~1–2 hours) |
| Cut a candidate with the page fix and get it visible on hub/84T/9VH | +1–2 hours after the page build is verified (rebuild, update, re-check) |
| Hostless closeout: own-MCP live verification of hub/84T/9VH, topology retirement, cleanup, docs/acceptance correction | 4–8 hours, partly parallel with the UI work |
| Data consolidation under `<install>\data`: installer/launcher/helper/update/uninstall/ACL, migration + rollback, tests, docs | 0.5–1 day |
| Unattended local authorization: design addendum, runtime policy/audit, page UI, negative/positive tests | 0.5–1 day |
| Full gates, Windows lifecycle verification, evidence, docs/RELEASE, release candidate and handoff | 2–4 hours |
| **Total through a verified next candidate** | **~2–3 working days (roughly 24–36 focused hours)** |

Fastest useful checkpoint: the redesigned operation display + real-browser evidence in
source (~2–4 hours), then the live candidate update. The quickest operator-visible result is
the page fix; data relocation and unattended authorization are the parts that make the full
goal a multi-day next-version effort rather than a same-hour patch. If the operator wants
the page fix shipped on its own first, that is the first candidate; data/policy changes
follow as verified increments.
