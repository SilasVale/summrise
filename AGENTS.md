# Summrise

`device/` is the runtime; the approved design record is `docs/design/` and the old dated loop
records were removed in the 2026-12-17 cleanup (git history only); the local page, landing page,
gates and tools live beside them
(`device/console-page/web`, `landing/`, `scripts/`, `tools/`) — see `device/README.md` for the
runtime map.

**THE PRODUCT STATEMENT IS `docs/PRODUCT.md`** — the one sentence, the model (Capability, Device,
Session, Record, Reachability + Task, Plan/Step, Call, Client, Holder, Authorization, Approval,
Observation, Pause, Takeover/Handover; `txn` internal only), the final page shape (one local page:
rail 工作台 / 设置; 设置 tabs AI 接入 / 更新 / 设备与群组 / 高级; the one-task task-thread record
with the read-only `操作显示` card and the `本机工具` drawer; the 2.2.14 workbench only under
高级 → 旧版桌面视图（调试）) and the design rules (2/15 Option D: ink functional, orange
brand/confirmation). A UI change that has not read it is a guess. The current page shape is owned
by `docs/design/2026-12-28-foolproof-pages.md` and `docs/design/2026-12-28-one-task-one-thread.md`
(the 2026-12-21 navigation redesign is the earlier record). The approved group architecture is
`docs/design/2026-12-18-hostless-group-architecture.md`; the final UI/MCP design and contract home is
`docs/design/2026-12-18-mcp-api.md` (D11 rewrite; final code commit `211a5973`; shipped in the 2.2.1 canary at `339c84de` and carried through 2.2.3 (`8bb34136`), 2.2.5 (`f91b2778`) and 2.2.6 (`5bdee32a`) into the 2.2.8 page-design completion canary (`39af0f04`), the 2.2.9 page follow-up canary (`8c22f4a1`), the 2.2.10 call-state label follow-up canary (`45834bde`), the 2.2.11 session-cap follow-up canary (`4dd82deb`), the 2.2.12 Activity-diagnostics/token-scope follow-up canary (`d11e9448`; 2.2.2 withdrawn), the 2.2.13 AI-call/desktop coordination canary (`32320d60`) the 2.2.14 read-only desktop workbench canary (`1880701c`) and the 2.2.15 hardening canary (`515e8bfa`); acceptance was executed on 2026-12-20 and operator-signed as **accepted canary, PARTIAL / WAIVED** — see [docs/RELEASE.md](docs/RELEASE.md) and `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). Both supersede the
hub-entry and public-console operator surface of the earlier capability-hub plan (removed from the
tree; git history only). The build/run map is
`docs/OPERATIONS.md`, not the README (the README is the product front page). This file carries only
the rules that are not reliably discoverable from the tree, plus one-line pointers to the files that
now own the rest.

**CURRENT STATE (2026-12-29, after the v2.2.20 task-list ghost-fix patch release).** `v2.2.20` is the
published release and live canary pointer: source `main` `475c0616743e1a9309a28ef7f95868ab0f056c5a`, tag `v2.2.20`, release
`502181504`, source CI `52484220214`, installer `52488078066`, 22 assets,
E2a internal-trust signed; pointer `8e3d70913d79897602b8848217e5826ef33ec8feab459de4ca81c7799e058d03` (previous `00e50c9fe11d849a101a8428b5d3c729a8733a5f8889f5fe2d98893cd2214272`), rollback
**`2.2.19`**, with 2.2.18/2.2.17/2.2.16/2.2.15/2.2.14/2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
retained; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS. **Task-list ghost-fix patch on 2.2.19**: the
local `/events` opening tail (newest 64 journal rows) is marked `replay: true` on the `device`
frame and the page ignores replayed rows for AI task/call state (the activity rail still draws
them as history); the page applies the live `operator.tasks_cleared` event and reconciles each
authoritative `/api/local/tasks?limit=64` read (rows absent from the list are dropped unless a
live event added them after the read began or they are the selected task; newer live rows win).
This fixes cleared release/acceptance test tasks returning as ghost rows and disappearing one by
one through the 404 detail path; no task is created by machine switching. The 2.2.19 page-fix
features (quiet task thread, browser-language default, `清除测试任务 (N)` / `Clear test tasks (N)`
and the clear-tests route, release-cleanup ended-test clearing), the 2.2.18 foolproof pages, the 2.2.17
fixes and the 2.2.16 rules stand. Protocol, topology, group state, data layout, token format and
page layout are unchanged; page markers are unchanged (44 keys / 41 required). Client headers and
`task.begin` are required before non-ambient AI work; audit rows carry client identity and
`task_id`/`run_id`/`session_id`/`txn_id`; one-task/settings page (the 2.2.14 desktop view is only
the Advanced debug entry); read-only `操作显示` card and `本机工具` drawer; page access invites;
`approval_ui=0`; E2a internal trust only (E2b public trust OWNER/open); operator-only plugin
mutations; `member_page_destructive=false` on `Local`. Rollout: hub `role: node`, oracle target
`100.85.163.159:38732` -> `100.85.163.159:48477`, group `Local` 3/3; 9VH/84T on 2.2.20 (`previous=2.2.19`);
backup `/var/backups/summrise-pre-2.2.20-20261229T100232Z`; cleanup `9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; clear-tests route cleared 9VH 9 / 84T 9 ended test records, kept_running=0, tasks_after total=0; hub loopback clear-tests cleared 6, kept_running=0; page 200 and panel 2.2.20; receiver stopped and probe token revoked (API revoked=True, local file missing); no MCP target call after cleanup; the unrelated real work task (`work.saisi.online`) expired by the 30-minute idle rule before the drill and was not cleared (see EVIDENCE)`; live verify `LIVE_VERIFY PASS (hub 2.2.20 role node; hard contract; A1/A2/A3; 9VH/84T page+C2+CP936+A4+A1; D2 summary; group 3/3; policy member_page_destructive=false)`; D2 `D2 both PASS (9VH 19.18 s / 62 product-browser calls; 84T 30.36 s / 62 calls; screenshots, quiet thread, browser-default language, clear-test-tasks conditional, legacy overlay from 高级, no console errors)`;
device rollback `9VH and 84T PASS: official page rollback 2.2.20 -> 2.2.19 then roll-forward with the verified 2.2.20 Setup (9VH 52.1 s, 84T 39.1 s); data/ACL/keys preserved, E2a verified; both rollback POSTs returned a transport error (WinHttpReceiveResponse 0x80072EFE on 9VH, 0x80072EE2 on 84T) while wait_version confirmed 2.2.19; 84T drill ran after the unrelated real work task expired by idle timeout; see EVIDENCE`; R-3 2.2.20 rerun `PASS (14/14 checks; standard /api/group/audit fanout complete this run: rows=24, r3=21, task_rows=20, target=20, probe=0, gaps=0)` (task `task-fe209fc2c119e368-0e9b52-31`;
evidence `/home/zss/lf-evidence/2.2.20-release/R-3-20261229`). Acceptance remains as signed on 2026-12-20: **accepted canary,
PARTIAL / WAIVED** (`R-3` NOT RUN on 2026-12-20); the
[2026-12-29 v2.2.20 acceptance addendum](docs/design/2026-12-29-acceptance-addendum-v2.2.20.md)
records the 2.2.20 rerun/rollback facts and is not a new sign-off. `R-1`, `R-5`, S5.2 and B4 remain
waived/pending; E2b public trust, E1 landing, E3 macOS and E4 cadence remain OWNER items (not
claimed done). Evidence: `/home/zss/lf-evidence/2.2.20-release/`; gates: 97 test binaries, 4338 passed / 0 failed / 1 ignored (`scripts/check.sh`; `summrise-device` 2445; `summrise-ops` 95); CI `device` job 100 binaries / 4552 passed / 0 failed / 1 ignored; Windows lifecycle 2510 passed / 0 failed / 5 ignored; page typecheck;
217 files / 4986 passed, 2 expected fail, TZ=UTC; build; `build-web.sh --check`; `gate:local` 8/8 legs (local, home, states, layout, access, update, devices, en); xwin launch tests.

**2.2.20 TASK-LIST GHOST-FIX AMENDMENT (2026-12-29; on the 2.2.19 page-fix patch release).** The
2.2.19 page rules stand; this patch adds no protocol, page layout, marker or token change. The
local `/events` opening tail (newest 64 journal rows) is marked `replay: true` on the `device`
frame; the page ignores replayed rows for AI task/call state (the activity rail still draws them
as history). The page handles the live `operator.tasks_cleared` event and reconciles each
authoritative `/api/local/tasks?limit=64` read: rows absent from the list are dropped unless a
live event added them after the read began or they are the selected task; newer live rows win.
This fixes cleared release/acceptance test tasks returning as ghost rows (and disappearing one
by one on click through the 404 path). No task is created by machine switching. Refresh the
release markers table only when the built page changes; `approval_ui=0` and the
no-human-control/read-only page rules stand. E2a internal trust only; E2b public trust, B4
external pilot, E1 landing deploy, E3 macOS and E4 cadence remain OWNER/open.

**2.2.19 PAGE-FIX AMENDMENT (2026-12-29; on the 2.2.18 page-fix patch release).** The 2.2.18
foolproof-page rules stand; this patch adds no protocol. The task thread is quieter (eyebrow
`AI 任务`/`历史任务` without `· 只读`, no footer `只读记录`, one read-only explanation kept;
`task.begin`/`task.update`/`task.status`/`task.end`/`task.list` leave the activity rows and
`runs.exec` no longer repeats `command=…`; the other-running indicator is a clickable button and
the topbar says `1 个任务运行中` / `1 task running` when the only running task is not selected;
`.dh-thread` max-width 1080 px). First-visit language follows the browser (`zh` → 中文, else
English; a manual 中/EN still persists and wins). Tasks shows `清除测试任务 (N)` / `Clear test
tasks (N)` when ended release/acceptance test records exist, calling
`POST /api/local/operator/tasks/clear-tests {}` (loopback + same-origin, empty object only; ended
test records only; audit `operator.tasks_cleared` with `count`/`task_ids`/`kept_running`; audit
rows and transactions stay; page updates immediately). `summrise-ops release-cleanup` clears
those ended records too (R-3 probes, probe clients, `Release…` titles; records `cleared_tests`;
requires the clear for `ok`). Refresh the release markers table when the built page changes;
`approval_ui=0` and the no-human-control/read-only page rules stand. E2a internal trust only;
E2b public trust, B4 external pilot, E1 landing deploy, E3 macOS and E4 cadence remain OWNER/open.

**2.2.18 PAGE-FIX AMENDMENT (2026-12-29; on the 2.2.17 patch release).** The foolproof-pages
paragraphs below now describe the shipped page; this patch adds no new protocol. Refresh the
release markers table when the built page changes and keep `summrise-ops release-cleanup`
matching any `Release…` probe title. E2a internal trust only; E2b public trust, B4 external
pilot, E1 landing deploy, E3 macOS and E4 cadence remain OWNER/open.

**2.2.17 PATCH AMENDMENT (2026-12-28; on the 2.2.16 single release).** The 2.2.16
rules stand; this patch changes four behaviours: (1) the device rollback page action
(`POST /api/local/update/rollback`, loopback + same-origin) now uses
`--install-version ... --restart`, accepting the Setup-installed previous version's
launcher-key sidecar, so the page drill back to 2.2.16 succeeds on 9VH and 84T; (2)
`summrise-ops session user` and `proc list --owner` keep the account name's last character;
(3) terminal audit rows (`terminal.write/read/close/...`) carry the terminal `session_id`;
(4) a policy/epoch change still revokes existing fleet tokens and its responses now carry
`tokens_revoked`, `revokes_fleet_tokens` and `warning`, with re-onboard guidance on the page
and in the docs. Phase 3 cleanup started: the lifecycle browser probe is native
(`summrise_ops::proc::processes()`) and the legacy 9VH console kit is retired (offline kit
and git history are the record, not a current procedure). Installer CI PowerShell steps are
CI infrastructure, unchanged.

**2.2.16 ATTRIBUTION & TRUST / ONE-TASK PAGE AMENDMENT (2026-12-27; on the 2.2.15 hardening release).**
The 2.2.15 A1/A2/A3/D1-D4 rules stand. **Hard contract:** AI doors `/mcp` and `/mcp/all` require
`X-Summrise-Client-Id` + `X-Summrise-Client-Name` (optional version) and a running task for any
non-ambient call (`client_identity_required` / `task_required` before side effects; ambient reads
are exempt; `task.begin` title is required, plan optional); current status: **enforced (headers + task required; live A7 checks and the R-3 DSH run)**.
**E2a** is internal trust only: the committed internal root is imported on 9VH/84T and the signed
payload/Setup are verified there; no public-trust or SmartScreen claim is made. **Page (amended 2026-12-28):** the
one-task home/settings page is the operator surface; the workbench body is the task-thread record
plus a `本机工具` drawer ([docs/design/2026-12-28-foolproof-pages.md](docs/design/2026-12-28-foolproof-pages.md)).
The old 2.2.14 read-only desktop workbench is retained only behind 设置 → 高级 → 旧版桌面视图（调试）
and still renders no pause/approval/takeover/end controls and no CUA; the local page declares
`approval_ui=0` and an Ask fails fast. **Device rollback** is per device
through the local page/API; a roll-forward after a rollback re-runs the verified Setup (the
2.2.15 build has no rollback endpoint). **OWNER items are not claimed done:** E2b public trust,
B4 external pilot, E1 landing deploy, E3 macOS, E4 cadence.

**READ THE CURRENT STATUS FIRST.** [docs/design/2026-12-17-local-first-status.md](docs/design/2026-12-17-local-first-status.md)
is the living handoff; [docs/RELEASE.md](docs/RELEASE.md) is release truth; [docs/README.md](docs/README.md)
is the document index. Prior release and prior-state records (2.2.19 and earlier) are kept in
[docs/history/README.md](docs/history/README.md). The final design and contract home is
[docs/design/2026-12-18-mcp-api.md](docs/design/2026-12-18-mcp-api.md) (rewritten 2026-12-19 under
operator decision D11); its closeout acceptance checklist is
[docs/design/2026-12-19-final-ui-mcp-acceptance.md](docs/design/2026-12-19-final-ui-mcp-acceptance.md)
(a historical 2.2.1 closeout record: local PASS/PARTIAL, `[R]` rows NOT RUN — separate gates,
overall PARTIAL / NOT RELEASABLE). The later 2026-12-20 acceptance is signed **accepted canary,
PARTIAL / WAIVED** (`R-3` NOT RUN on 2026-12-20); 2.2.15 is a hardening release, not a new
`R-1`..`R-6` round, and the
[2026-12-27 acceptance addendum](docs/design/2026-12-27-acceptance-addendum.md) records the 2.2.15
closeout facts without changing the signed verdict. [docs/README.md](docs/README.md) lists the current documents and the history archive; the old
dated designs, superpowers plans/specs/reviews, per-release notes, the 2.1.0 release procedures and
the M6 `deploy/` runbooks were removed from the tree in the 2026-12-17 cleanup and survive only in
git history — they are not current instructions. In particular: the public console / hub-entry
sign-in, the 2.1.0 draft (`486080015`, tag `v2.1.0`, held and obsolete), and the M6
nginx/private-HTTP cutover are retired or held; do not follow old docs or old code paths for them.
`console.saisi.online` is now only a static release-artifacts origin (`/installers/...`; `/` and
`/health` return 404), not a product surface.


**2.2.15 HARDENING AMENDMENT (2026-12-27; on the 2.2.14 read-only workbench).** The workbench
shape and its no-human-control rule stand. Break-glass lives outside it: desktop tray and
application menu **Stop AI Work** / **Resume AI Work** and `scripts/operator-stop` call
`POST /api/local/operator/stop` (pause all AI work, cancel in-flight calls and pending approvals,
audit `operator.paused` with reason `operator_stop`, return counts; resume via
`POST /api/local/operator/pause` with `scope:"all", paused:false`; loopback + same-origin, no
bearer; no system-wide hotkey). **A2:** the page declares `approval_ui=0`; with only non-approval
viewers an Ask fails fast `approval_unavailable` / `no_approval_surface`, a legacy
approval-capable `/events` viewer keeps the pending/allow/deny flow, and Access warns. **A3:**
`plugins.add`/`remove`/`restart` are operator/page-only (never advertised to AI; `-32602` on AI
doors) — the AI profile is 38 core + 19 full = 57 advertised + 7 operator-only/internal
(`txn.begin/commit/abort`, `browser.cast`, `plugins.add/remove/restart`), the page/legacy
catalogue stays 64; plugin code runs unsandboxed as the device user (SYSTEM when the service is
SYSTEM). **D4:** F3 is fixed (the Setup upgrade probe skips `chrome-profile` at the data root; a
rollout no longer pre-stops the browser engine). **D1:** page tests pin `TZ=UTC` in the test
wrapper; **D2:** headless real-browser check on 9VH/84T (84T PASS; 9VH PASS); **D3:** hub rollback drill recorded
(device rehearsal OWNER); **C1:** current truth split into `docs/history/`; **C4:**
`tools/release/` helpers; **B2/B3:** [docs/PILOT.md](docs/PILOT.md) and
[docs/design/2026-12-27-acceptance-addendum.md](docs/design/2026-12-27-acceptance-addendum.md).

**THE REPOSITORY IS WRITTEN IN ENGLISH** — commits, comments, docs. **TALKING TO THE OPERATOR IS IN CHINESE.**

**READ THE EXIT CODE, NOT THE OUTPUT.** Pass lines differ per suite — cargo: `test result: ok. N passed`;
npm/vitest have their own lines — and grepping for the wrong line returns nothing, which looks exactly
like a suite that passed silently. `.github/workflows/ci.yml` (header, lines 2–3) owns this fact; the
`console-web` job also runs the classification test for `device/console-page/web/scripts/test-guard.mjs`
because a vitest summary can print pass counts and still exit 1.

**RUN THE COMMAND THE OTHER END RUNS.** A local check that is not CI's check is not the same check.
`scripts/check.sh` reads the `device` job's single-line steps — cargo, `./scripts/*`, and the node
gates including `node scripts/check-no-console.mjs` and `node scripts/check-brand-assets.mjs` — out
of `ci.yml` instead of copying them, so those cannot drift behind CI (multi-line `run: |` blocks are
not replayed); for
the local page the other end is the `console-web` job including its real-browser gate
(`npm run gate:local`, wired into CI's `console-web` job), not a jsdom run alone. The old
`gate:browser` / `gate:device` / `gate:destructive` scripts were removed in the 2026-12-17 cleanup;
they targeted the retired sign-in or the pre-local-first page and are not current proof.

**PREFER RUST.** The runtime is Rust (`device/` workspace); a change that adds another language needs
a reason, not a habit. The deliberate exceptions are the local page (`device/console-page/web`, React/TypeScript),
the landing checks (`landing/`) and the gate/tooling scripts (`scripts/*.mjs`, `tools/playwright`).

**WINDOWS IS THE TARGET.** The lifecycle suite runs on `windows-latest` only (the `device-windows` job
in `.github/workflows/ci.yml`). `cargo xwin check --workspace --target x86_64-pc-windows-msvc` is the
Linux-side compile check (see `device/README.md`), not execution proof. Full statement: `ci.yml` header
and `docs/OPERATIONS.md`. A provisional `device-macos` job in the separate `macos smoke` workflow
(`.github/workflows/macos-smoke.yml`; `continue-on-error: true`) reports macOS smoke evidence
without blocking a merge.

**THE DISK IS THE CONSTRAINT, NOT THE CPU.** `device/target` grows after a full run; clean it. Owned
by the `.github/workflows/ci.yml` header.

**LANES AND PROCESS ARE LEAN.** No fixed subagent count and no mandatory autonomous-loop ceremony:
use only the lanes the work needs, read the current tree before editing, run the relevant gates and
read exit codes, and commit only logically complete states. Never commit a broken tree.

**THE LOCAL PAGE IS REACT 19, BUILT INTO ONE HTML FILE.** `device/console-page/web` is the operator's page
(`device/console-page/web/package.json`); Vite builds `dist/index.html`, the `console-page` crate embeds it
with `include_str!` (`device/console-page/src/stamp.rs`, `REACT_PAGE`) as its embedded static page role,
the device runtime serves it on this machine's local origin
`http://127.0.0.1:<device-port>/`, and there is no Node at runtime. A page change is a change in that
tree followed by `scripts/build-web.sh --check` — CI's `console-web` job runs the same freshness check
and fails on a stale committed bundle. There is no login route (`/next`, `/auth`, `/logout`), no
operator token or session cookie, and no public console origin; the loopback listener and the
same-origin gate are the local proof. The maud pages behind the old console shim were deleted on
2026-11-04 (`docs/OPERATIONS.md`); do not resurrect them — the flag-gated server-rendered shell that
briefly sat behind `SUMMRISE_CONSOLE_RUST_PAGE=1` was removed when the React page became the only
operator surface. The local-first page is landed on `main` (`device/console-page/web/src/local/` +
`device/console-page/web/src/local/local.css` + `device/console-page/web/src/localApi.ts`,
`device/console-page/web/src/localDoor.ts`, `device/console-page/web/src/localRoutes.ts`), and the
legacy hub-entry page and old-mode tests in the same tree are still retained; retiring them and the
`check-no-console` allowlist is a follow-up (slice 2 did not remove them).

**BRAND: ONE LIGHT MARK.** The approved brand mark is the **light** variant — white rounded tile
`#FFFFFF`, ink border and squared S `#121214`, orange sun arc `#e8590c` (canonical
`device/console-page/web/src/logo.svg`). Landing favicon/header/footer/OG, desktop tray/taskbar/
window/package icons, the installer icon and the embedded page icons all use this light mark; do
not reintroduce the dark ink tile or the old orange sunrise. Landing assets are content-addressed:
change an asset only through the fingerprint flow, and never deploy while the fingerprint/OG/check
state is pending (see the status doc). The cross-tree brand gate is
`node scripts/check-brand-assets.mjs` (regressions:
`node --test scripts/check-brand-assets.test.mjs`): it decodes the desktop/installer/page icons for
the light tile, ink S and orange arc plus byte identity, verifies the landing favicon/OG content
hashes against their names, `landing/public/assets/manifest.json` and the index references, and
rejects the dark tile and the legacy sunrise/terracotta palette. It runs in CI's `device` job and
`scripts/pre-push-gates.sh`.

**THE PAGE'S LOOK IS TESTED, NOT ARGUED.** A styling change that skips these is a guess:

- `cd device/console-page/web && npm ci && npm run typecheck && npm test && npm run build` — CI's
  `console-web` job gates the typecheck, the jsdom suite (a blocking gate, guarded by the test-guard
  classification test), the freshness check and the browser gate. jsdom alone is not a browser proof.
  The page's `npm ci` installs no browser: install the locked tooling and a Chromium first, as CI
  does (`cd tools/playwright && npm ci && npx playwright install --with-deps chromium`).
- `npm run gate:local` in `device/console-page/web` (the script is
  `device/console-page/web/scripts/gate-local.mjs`) — the **local-origin real-browser gate** for the
  landed local-first page:
  onboarding (use-alone, create-group guidance) → AI 工作台 task-thread workbench (empty/connect,
  running/paused/disconnected/failure states, `本机工具` drawer) → 高级 legacy debug overlay →
  设置 tabs AI 接入 / 更新 / 设备与群组 / 高级 (update check, restart and rollback; folded
  device/group details; group-management panel) → remote read-only machine → narrow window/390
  rail, with no login, cookie, public origin or `/fleet*` reads on the local leg. It needs the built
  `dist/index.html` and a Chromium, runs against a fixture backend; CI's `console-web` job runs it
  after the page build. The optional `--device-bin <summrise-device>` real-device leg boots a real
  local-role device and drives the same page against it (run on Linux in slice 1; not part of the CI
  command). The fixture run has eight legs (`local, home, states, layout, access, update, devices,
  en`), all eight passed on 2026-12-28; the real-process `device/device/tests/group_e2e.rs` proves the group path
  end to end. The 2.2.15 hardening evidence is in `/mnt/build/lanes24/lf-evidence/2.2.15-hardening/`; the
  2.2.14 evidence is in `/mnt/build/lanes24/lf-evidence/2.2.14-release/`; the navigation redesign's evidence is in
  `/mnt/build/lanes24/lf-evidence/nav-redesign-20261221/` (its EVIDENCE.md and `gate-full/`); earlier
  runs remain in `/mnt/build/lanes24/lf-evidence/slice2-page/`,
  `/mnt/build/lanes24/lf-evidence/slice1-final/` and `lf-evidence/local-gate/`.
- **Old page gates and screenshot tooling were removed** in the 2026-12-17 cleanup — the old
  browser/device/destructive/flow/motion/a11y/keyboard/perf/reading-order scripts and the old
  screenshot gallery under `device/console-page/web/scripts/` are in git history only. They targeted
  the retired sign-in page or the old five-surface page; do not resurrect them. The current visual
  evidence is the navigation redesign's `gate-local` screenshots and the earlier fixture capture
  (under `/mnt/build/lanes24/lf-evidence/nav-redesign-20261221/gate-full/` and
  `/mnt/build/lanes24/lf-evidence/slice1-final/fixture/`); there is no in-repo screenshot tool yet,
  and the capture script lives outside the repo. Look at the rendered page; a change that moves a
  page nobody meant to touch is the finding.
- `scripts/build-web.sh --check` — the committed page is the source; the binary cannot ship
  yesterday's UI silently. It *verifies* the committed wasm through the Rust xtask first (a stale
  `LOGIC_SOURCE.sha256` fails the check); rebuilding it is `./device/console-logic/build.sh`.
- `cargo test -p summrise-console-page` — the token contract
  (`device/console-page/tests/tokens.rs`): the generated sheet must match `device/ui`, and the type
  sizes, spacing rhythm, radii, palette and every text pair the page draws are measured against WCAG
  AA in both themes. The test is the source of truth for the counts — do not restate them here.
  The local page's Option D palette (`device/console-page/web/src/local/local.css`; D1: white ground,
  ink functional accent, orange brand/confirmation only) landed with the page at `b2207c32`; local
  palette/design tests and screenshots are in `gates/page-p2/` (and `gates/page-real/`), but the
  **operator visual/a11y sign-off remains R-6 (NOT RUN — separate gate)** — a passing token test
  does not replace that sign-off.
- `cargo test --manifest-path device/console-logic/Cargo.toml` and
  `cargo run --manifest-path device/Cargo.toml -p summrise-xtask -- console-logic` — the page's pure
  decisions are Rust/wasm, the artifact is committed, and the check fails when a source edit was not
  rebuilt (CI `device` job). `node scripts/check-console-logic.mjs` survives only as `build-web.sh`'s
  fallback when cargo is absent.
- `node scripts/layout-gate.mjs <pages-dir> <width…>` — CI runs it on `landing/public`
  (390, 768, 1280); a page that scrolls sideways fails. The rendered device panel that used to be
  its second subject retired with Panel S4.

**2026-12-28 FOOLPROOF-PAGES AMENDMENT (updated 2026-12-29; shipped in 2.2.18, quiet-thread/browser-language/clear-tests pass in 2.2.19; 2.2.20 is a task-list fix with no page-shape change; supersedes the page-shape statements below):** the rail is
**工作台** / **设置**; 设置 has tabs **AI 接入**, **更新**, **设备与群组** and **高级**. The AI 工作台 body
is the task-thread record (no `展开实时画面` entry, no live-view overlay, no `复制任务 ID`); `本机工具`
opens this machine's local tools drawer directly (in 中文: 终端/文件/运行/屏幕, Chinese chrome).
A running task carries the read-only `操作显示` card in its thread — action line, plan step,
honest live/paused/disconnected badge, newest real frame (tail or browser picture), and one
`放大` dialog with `画面/终端/命令` tabs when several kinds exist; Esc/backdrop close it and
return focus, and it renders no pause/approval/takeover/end control. While paused/disconnected
the last frame stays with the honest badge. The 2.2.14 read-only desktop
workbench is retained only under 高级 → 旧版桌面视图（调试）. 更新 owns update check, restart and
restore-previous (a same-version state says so and offers no restore); device/group technical
fields fold behind explicit details; activity rows show plain-Chinese refusal labels, never raw
codes; the group-management
panel folds technical info and secondary actions and renders proposal kinds/states in plain
language with local timestamps. The design record and evidence are
[docs/design/2026-12-28-foolproof-pages.md](docs/design/2026-12-28-foolproof-pages.md) and
`/home/zss/lf-evidence/foolproof-pages-20261228/`. Where the paragraphs below describe the
four-destination rail, the 本机/群组/接入与策略 inline pages, the old approval/pause/takeover cards,
or the 2.2.14 desktop workbench as the primary workbench, they are earlier surfaces.

**2.2.14 PAGE AMENDMENT:** the AI 工作台 body is the read-only desktop workbench
(`docs/design/2026-12-26-desktop-workbench.md`): a 320px read-only operations sidebar, a main
Run/Browser/Terminal window, a live strip of up to three other running tasks, an execution film, a
task Dock, 窗口总览 and idle local tools. The workbench renders no pause/approval/takeover/end/
cancel/retry control and no CUA; the backend routes remain for compatibility and rollback. The
four rail destinations and the 本机/群组/接入与策略 inline pages below stand. Where the paragraph
below describes the AI-ops approval/pause/takeover cards, a draggable window stage, Mission
Control, or the old topbar pause/approval/group/Local chips, that is the pre-2.2.14 page.

**THE PAGE'S SHAPE IS ONE LOCAL PAGE — LABELLED RAIL + INLINE PAGES + AI-OPS WORKSPACE (NAVIGATION REDESIGN, 2026-12-21; FEATURE `95336984`; PAGE DESIGN COMPLETED IN v2.2.8, 2026-12-22).** One left rail, one page, one topbar; no page-like overlays. The rail has four labelled destinations: **AI 工作台**, **本机**, **群组** (only while joined) and **接入与策略**. It is 68px at desktop, icon-only 56/48/44 at ≤1000/≤860/≤620; the brand and machine selector live in the topbar, not the rail; there is no `…` menu, gear, Mission Control entry or shortcut hint. **本机** is an inline page with **工具** (real tool catalogue with search/count, plugins with inspect/logs, editable memory through `memory.*` with confirmation) and **机器** (status/update/network/recent-operations cards, update check with the 5 s settle rule, app restart, host facts with data dir/page URL, protected processes and confirmed kill) tabs; **群组** is an inline page with **总览/机器/活动** tabs rendered by `DGroupPages` over the real read-only group reads (invite link only from raw code+hints; `/api/group/audit` currently carries direct-MCP call rows only, so 群组/接入 activity buckets can be empty); **接入与策略** is an inline page, always available (`#access`; `#fleet/access` redirects) and reuses `DAccess` in page mode; a remote group machine's 本机 page is a read-only notice. **AI 工作台** keeps the **AI-ops sidebar (320px)** — a workspace pane, not a destination: tasks, plan/steps, Call action cards (a flat feed lists newest first and follows the top; a plan keeps planned step order and lists unplanned calls newest-first), approval cards (`允许一次` / `拒绝`), pause, `接手操作`, handback/end, recent tasks and AI clients — and the **display stage** with Browser/Terminal/Run windows, window strip, Dock, Mission Control and follow; Terminal/Screen/Files/Runs are its windows and local tools. The local-tools drawer is a right-side 900px drawer; only it, Mission Control, approvals/end dialogs, menus and the group panel remain overlays. The topbar carries the machine breadcrumb, the Task chip (`任务 / <title>`), pending chip (`等待确认 N`), status, live chip (`AI 正在操作` / `AI 已暂停` / `AI 已断开` / `只读观察`), pause (`暂停`/`恢复`), the group chip and the avatar menu. There is no second navigation rail, no mobile bottom bar and no separate Ops tree. The page is the **Option D AI-operations workbench** (English default with a 中/EN switch; Chinese chrome keeps technical nouns): coherent chrome with technical nouns preserved (`Browser`, `Terminal`, `Files`, `Runs`, `Local`, `Group`, tool names); white ground `#ffffff`; **ink `#121214`/`#121318` is the functional accent**; orange `#e8590c` is brand and confirmation only (`等待确认`, `允许一次` `#c2410c` white text, pending badge); small semantic colours only with text labels; no blue functional accent, no blue-purple stage; neutral silver/white glass stage; monochrome Dock; no dark mode. Observation windows are labelled `只读观察 · 终端会话 #1` / `浏览器会话` and have no editable cursor/input; after takeover the handed-over window is interactive (`你已接手`). No-task state: `当前没有 AI 任务` + recent tasks + `查看接入方式`; the Dock opens local Terminal/Screen/Files/Runs. Onboarding is one card with three choices — `Use this machine only`, `Create a group`, `Join a group`; while local there is no 群组 rail entry, and joining later is via the account menu's `群组面板` and onboarding. There is no sign-in page, no operator token input or session cookie, no public console origin, no second navigation rail, no mobile bottom bar and no separate Ops tree. The navigation design record (routes, page scope, deviations: editable memory, remote read-only notice, real-data-only machine cards, audit source limits) is `docs/design/2026-12-21-navigation-redesign.md`; the 2.2.8 page-design completion's evidence is `/mnt/build/lanes24/lf-evidence/page-design-optimization-20261222/` (its EVIDENCE.md and AUDIT.md plus `gate-full/`); the exact widths and breakpoints live in `device/console-page/web/src/local/local.css`, `d.css`, `dNavPages.css`, `dMachinePages.css` and the components under `device/console-page/web/src/local/` (the retained legacy hub-mode/legacy styling lives in `device/console-page/web/src/app.css` and `device/console-page/web/src/Rail.tsx`) — do not restate the numbers here; re-read the local files before relying on this paragraph. Exactly one `aria-current="page"` marks the active rail destination (the workbench's window strip is a tablist and never uses it); `gate:local` asserts this strictly.

**THE HOSTLESS GROUP BASE IS MERGED AND CUT OVER; THE FINAL UI/MCP LAYER IS LANDED — FUNCTIONAL CODE `211a5973`, CANDIDATE HEAD `d4eef5d6` (CLIPPY-CLEAN; SHIPPED IN 2.2.1, NOW 2.2.15; ACCEPTED AS CANARY — PARTIAL / WAIVED).** The approved hostless group (Slices 1–5 + M1–M8/O8/O9/O10) was merged into `main` at `5ef77ce9` on 2026-12-19 and shipped in the 2.2.1 canary; the hostless migration/cutover (R-2/S5) was executed on 2026-12-20 (vm2 hub `role: node`, group `Local` 3/3, hostless ledger/fence live) and is current in 2.2.15. The final UI/MCP layer — Task API, one Task language (`txn` never visible to AI or page; no legacy aliases/old-client compatibility), lean AI profiles (core 38 tools default; full adds 19 management on Access, 57 advertised; 7 operator-only/internal — `txn.*`, `browser.cast`, `plugins.add/remove/restart` — never advertised and refused at call time on AI doors; the page/legacy 64-tool catalogue keeps plugin mutations; AI-door-only image blocks/caps with `/mcp/all` 1 MiB frame ceilings; page/legacy raw), approvals on the target local page (policy, TTL, cancel on disconnect; 2.2.15 A2 declares `approval_ui=0` on the page's `/events` viewer so an Ask with only non-approval viewers fails fast with `approval_unavailable`; a legacy approval-capable viewer keeps the flow; the 2.2.14 workbench renders no approval control), read-only observation (local SSE pushed by source events; group `observe.follow` mesh stream), pause/takeover/handback/end (local-page channels; the 2.2.14 workbench renders no such control; group pages read-only), events/connections first-class with **no polling and no heartbeat** (one `/events` SSE for the page; local page presence from active `/events` connections; `ai_detached` + `AI 已断开` on stateful disconnect; 30-min idle expiry only last-resort cleanup + capacity eviction; `/mcp/all` stateless-between-calls limit honest) and the Option D AI-operations page (English default with a 中/EN switch since 2.2.3; the 2.2.14 AI 工作台 body is the read-only desktop workbench) — shipped in the 2.2.1 canary and is carried through 2.2.15. Acceptance was executed on 2026-12-20 and the operator signed off as **accepted canary, PARTIAL / WAIVED** (not a full PASS; `R-3` NOT RUN; waivers/known issues in the report); see [docs/RELEASE.md](docs/RELEASE.md), the status doc and `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`; [docs/design/2026-12-18-hostless-acceptance-checklist.md](docs/design/2026-12-18-hostless-acceptance-checklist.md) remains the design-time checklist. The legacy hub-entry page/runtime, its old-mode tests and the `check-no-console` allowlist exemptions are still retained; retiring them is a follow-up. The legacy host role and its 2.2.0 control store are no longer what vm2 serves; the hostless node is the product path. Release-by-release records (2.2.1–2.2.14) are preserved in [docs/history/2026-12-26-prior-state.md](docs/history/2026-12-26-prior-state.md), [docs/history/2026-12-26-release-history.md](docs/history/2026-12-26-release-history.md) and [docs/history/2026-12-26-v2.2.14-release.md](docs/history/2026-12-26-v2.2.14-release.md).


**NO LOGIN, NO OPERATOR TOKEN, NO COOKIE, NO PUBLIC CONSOLE.** The page is served only on this
machine's loopback origin behind the loopback/same-origin gate; the local OS account is the operator
boundary. Never reintroduce an operator-token input, login route, operator session cookie or
`console.saisi.online` runtime reference. AI tokens are AI-client credentials (the install token for
local `/mcp`, a fleet token for group `/mcp/all`) and never grant page admin rights; group admin is a
per-device role read from local canonical group state. Tokens are standing authorization only:
approval, pause, resume, takeover, handback and end are decided only on the executing machine's
local page (loopback + same-origin); the AI cannot self-approve, self-resume, edit policy or reclaim
a Session; group pages observe remote Tasks read-only. `txn` is internal legacy machinery only —
never advertised to AI, never shown on the page, no aliases into Tasks, no old-client compatibility.
No polling or heartbeat: events and connections are the live signals (one `/events` SSE for the
page; `observe.follow` for group observation; local page presence from active `/events`
connections; `ai_detached`/`AI 已断开` on stateful disconnect; server pushes frames/approvals rather
than polling). The static gate is `node scripts/check-no-console.mjs` (regressions:
`node --test scripts/check-no-console.test.mjs`): five rules scan the active runtime, page, desktop,
landing and CI surfaces for the retired public console origin, console service, operator login
routes, token/cookie/login-link stores and sign-in UI. Its allowlist is scoped to the retained
legacy hub-entry code (and the committed bundle that still includes it); retiring those exemptions
with the old entry/page mode is a follow-up. An exemption that matches nothing fails the gate. It
runs in CI's `device` job and `scripts/pre-push-gates.sh`.
