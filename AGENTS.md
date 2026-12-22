# Summrise

`device/` is the runtime; the approved design record is `docs/design/` and the old dated loop
records were removed in the 2026-12-17 cleanup (git history only); the local page, landing page,
gates and tools live beside them
(`device/console-page/web`, `landing/`, `scripts/`, `tools/`) — see `device/README.md` for the
runtime map.

**THE PRODUCT STATEMENT IS `docs/PRODUCT.md`** — the one sentence, the model (Capability, Device,
Session, Record, Reachability + Task, Plan/Step, Call, Client, Holder, Authorization, Approval,
Observation, Pause, Takeover/Handover; `txn` internal only), the final page shape (one local page:
the labelled rail — AI 工作台, 本机, 群组 only while joined, 接入与策略 — with 本机/群组/接入与策略
as inline pages, and the AI-ops sidebar + stage for a client-supplied Task) and the design rules
(2/15 Option D: ink functional, orange brand/confirmation). A UI change that has not read it is a
guess. The navigation shape is owned by `docs/design/2026-12-21-navigation-redesign.md`. The approved group architecture is
`docs/design/2026-12-18-hostless-group-architecture.md`; the final UI/MCP design and contract home is
`docs/design/2026-12-18-mcp-api.md` (D11 rewrite; final code commit `211a5973`; shipped in the 2.2.1 canary at `339c84de` and carried through 2.2.3 (`8bb34136`), 2.2.5 (`f91b2778`) and 2.2.6 (`5bdee32a`) into the 2.2.8 page-design completion canary (`39af0f04`), the 2.2.9 page follow-up canary (`8c22f4a1`) and the current 2.2.10 canary (`45834bde`; 2.2.2 withdrawn); acceptance was executed on 2026-12-20 and operator-signed as **accepted canary, PARTIAL / WAIVED** — see [docs/RELEASE.md](docs/RELEASE.md) and `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). Both supersede the
hub-entry and public-console operator surface of the earlier capability-hub plan (removed from the
tree; git history only). The build/run map is
`docs/OPERATIONS.md`, not the README (the README is the product front page). This file carries only
the rules that are not reliably discoverable from the tree, plus one-line pointers to the files that
now own the rest.

**READ THE CURRENT STATUS FIRST.** [docs/design/2026-12-17-local-first-status.md](docs/design/2026-12-17-local-first-status.md)
is the living handoff. Current state (2026-12-22, after the v2.2.10 call-state label follow-up release): the hostless
group base (`5ef77ce9`) was cut over on 2026-12-20 (vm2 is a hostless hub, role `node`; group
`Local` 3/3 online), and **`v2.2.10` is the published release and live canary pointer** (source
`main` `45834bde7e512c769e88a6e5f2f1baa802e2a190`, tag `v2.2.10`, release `492187535`, source CI `50955631099`,
installer `50955641660`; pointer `7451b126c8f83da125eef09eef9f962f4d576617e409012440d2e7293d3b50fe`, rollback **2.2.9** with
2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS). **2.2.10 is a
page-only call-state label fix**, found by a read-only 84T MCP query: the AI-ops `Denied` cards were
`runs.exec` commands that ran and exited nonzero (`error_kind: executed_failure`), with no approval
request/denial/expiry; the task snapshot already recorded them `failed`, while the live
`call.denied` event with reason `executed_failure` mapped to `Denied`. The page now maps the closed
failure reasons `executed_failure`, `arguments`, `internal` and `timeout` to `Failed` (setting
`rawState: "failed"` and `errorKind`, matching the snapshot); approval/policy denials keep `Denied`
and pause/end/handover refusals keep `Refused`. **No MCP protocol, API, group-state, schema or
data-layout change** from 2.2.9; no new dependencies; no DSH restart. **2.2.9 is a page-only
follow-up to 2.2.8** (operator-reported on the live 84T page): a finished `runs.exec` call's
`run_id`, its run task session and its observed frame form one `运行 #N` tab (compact tabs that
wrap, selected tab kept in view; 15 runs = 15 tabs, no blank call-only duplicate); a running call
shows its command and says output appears when the run finishes instead of `$ —` / `等待第一帧…`;
the footer says Runs keeps metadata only while the tail is read-only observation. Flat AI-ops call
feeds list newest first and follow the top (manual scroll down pauses follow; returning to the top
resumes); planned steps keep plan order and list unplanned calls newest-first. **2.2.8 completed the
approved 2026-12-21 page design:** 本机 · 工具/机器 (real catalogue + plugin inspect/logs + editable
memory through `memory.*`, four real status cards, update check with the 5 s settle rule, network &
reachability, recent operations with a bounded read-only log, facts with data dir and page URL,
40px phone targets), 群组 · 总览/机器/活动 (new read-only pages; invite link only from raw
code+hints; `/api/group/audit` currently carries direct-MCP call rows only, so 群组/接入 buckets
can be empty), 接入与策略 (page-mode status strip, copy-all, header refresh, install token) and the
本机工具抽屉 (own chrome, focus trap, handed-over); the independent audit's P0 items are fixed
except the shared workbench/topbar contrast debt (recorded residual), and P1-1/2/3/4/5/7/8/9 are
fixed. **F4 fixed in 2.2.5** and **F1 fixed in 2.2.4**; F2 test hardening; **F3 open follow-up**
(Setup's upgrade probe cannot copy the live `chrome-profile` Cookies while the browser engine
runs; upgrade with the browser engine stopped — the 2.2.10 upgrades ran without one). 9VH/84T run
2.2.10 with Windows data under `<install>\data`; 84T's local broker is retired and the vm2
broker/relay + oracle STUN remain residual (S5.8 not met). Rollback is **2.2.9** (2.2.8/2.2.7/
2.2.6/2.2.5/2.2.4 also retained); the pre-2.2.10 hub backup is retained at `/var/backups/summrise-pre-2.2.10-20261222T031012Z`
(pre-2.2.9/2.2.8/2.2.7/2.2.6 backups also retained). Acceptance for `R-1`..`R-6` remains as signed
on 2026-12-20: **accepted as canary, PARTIAL / WAIVED** — not a full PASS (R-3 NOT RUN; S5.2 pilot,
R-5 scale and R-1 visual/serial waived; topology and lossy rollback residuals accepted); 2.2.10 is
a call-state label bug-fix follow-up, not a new acceptance round. **Post-release cleanup:** the
release token's verification calls left auto tasks on 9VH and 84T; the device-local scheduled task
(`LeadCleanup210`) paused and ended only auto tasks started at/after the rollout cutoff through the
local operator pause/end routes (ended 9VH task-4c718d6e44c83388-bbe0f0-2 and 84T task-fe209fc2c119e368-ed9028-1 after per-task pause, running_after=[] on both; no MCP target call after cleanup); `/api/local/tasks` showed no running task left.
Known residuals are in `docs/RELEASE.md`, the status doc and the 2.2.10 evidence (its EVIDENCE.md):
audit source limit for 群组/接入 activity, memory timestamps, invite-link raw-code dependency,
update-probe ambiguity, group RTT not exposed, unwired drawer `runsCount`, shared workbench/topbar
contrast debt, Files/Runs window chrome in English, operator visual sign-off. Cleanup: old version
dirs (keep 2.2.3/2.2.4), 9VH legacy firewall rules, 84T `E:\SummriseBroker` and the pre-2.2.4 hub
backup were removed earlier; after 2.2.5 the pre-2.2.5 hub backup was removed;
pre-2.2.6/2.2.7/2.2.8/2.2.9 backups are retained, and the pre-2.2.10 backup is at
`/var/backups/summrise-pre-2.2.10-20261222T031012Z`. The final design and contract home is
[docs/design/2026-12-18-mcp-api.md](docs/design/2026-12-18-mcp-api.md) (rewritten 2026-12-19 under
operator decision D11); its closeout acceptance checklist is
[docs/design/2026-12-19-final-ui-mcp-acceptance.md](docs/design/2026-12-19-final-ui-mcp-acceptance.md)
(verdicts + evidence per row: local PASS/PARTIAL, `[R]` rows NOT RUN — separate gates, overall
PARTIAL / NOT RELEASABLE). [docs/README.md](docs/README.md) is the document
index: it lists the current documents; the old dated designs, superpowers plans/specs/reviews,
per-release notes, the 2.1.0 release procedures and the M6 `deploy/` runbooks were removed from
the tree in the 2026-12-17 cleanup and survive only in git history — they are not current
instructions. In particular: the public console / hub-entry sign-in, the 2.1.0 draft (`486080015`,
tag `v2.1.0`, held and obsolete), and the M6 nginx/private-HTTP cutover are retired or held; do not
follow old docs or old code paths for them. `console.saisi.online` is now only a static
release-artifacts origin (`/installers/...`; `/` and `/health` return 404), not a product surface.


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
  onboarding → Use this machine only → AI 工作台 (idle Dock, live task, windows, Mission Control) →
  本机 工具/机器 pages → 群组 overview/machines/activity (joined) → 接入与策略 (always; inline page,
  never a sheet) → local-tools right drawer → remote read-only 本机 page → narrow window/390 rail,
  with no login, cookie, public origin or `/fleet*` reads on the local leg. It needs the built
  `dist/index.html` and a Chromium, runs against a fixture backend; CI's `console-web` job runs it
  after the page build. The optional `--device-bin <summrise-device>` real-device leg boots a real
  local-role device and drives the same page against it (run on Linux in slice 1; not part of the CI
  command). The fixture run now has six legs (`local, ai, layout, access, remote, en`); the
  real-process `device/device/tests/group_e2e.rs` proves the group path end to end. The navigation
  redesign's evidence is in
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

**THE PAGE'S SHAPE IS ONE LOCAL PAGE — LABELLED RAIL + INLINE PAGES + AI-OPS WORKSPACE (NAVIGATION REDESIGN, 2026-12-21; FEATURE `95336984`; PAGE DESIGN COMPLETED IN v2.2.8, 2026-12-22).** One left rail, one page, one topbar; no page-like overlays. The rail has four labelled destinations: **AI 工作台**, **本机**, **群组** (only while joined) and **接入与策略**. It is 68px at desktop, icon-only 56/48/44 at ≤1000/≤860/≤620; the brand and machine selector live in the topbar, not the rail; there is no `…` menu, gear, Mission Control entry or shortcut hint. **本机** is an inline page with **工具** (real tool catalogue with search/count, plugins with inspect/logs, editable memory through `memory.*` with confirmation) and **机器** (status/update/network/recent-operations cards, update check with the 5 s settle rule, app restart, host facts with data dir/page URL, protected processes and confirmed kill) tabs; **群组** is an inline page with **总览/机器/活动** tabs rendered by `DGroupPages` over the real read-only group reads (invite link only from raw code+hints; `/api/group/audit` currently carries direct-MCP call rows only, so 群组/接入 activity buckets can be empty); **接入与策略** is an inline page, always available (`#access`; `#fleet/access` redirects) and reuses `DAccess` in page mode; a remote group machine's 本机 page is a read-only notice. **AI 工作台** keeps the **AI-ops sidebar (320px)** — a workspace pane, not a destination: tasks, plan/steps, Call action cards (a flat feed lists newest first and follows the top; a plan keeps planned step order and lists unplanned calls newest-first), approval cards (`允许一次` / `拒绝`), pause, `接手操作`, handback/end, recent tasks and AI clients — and the **display stage** with Browser/Terminal/Run windows, window strip, Dock, Mission Control and follow; Terminal/Screen/Files/Runs are its windows and local tools. The local-tools drawer is a right-side 900px drawer; only it, Mission Control, approvals/end dialogs, menus and the group panel remain overlays. The topbar carries the machine breadcrumb, the Task chip (`任务 / <title>`), pending chip (`等待确认 N`), status, live chip (`AI 正在操作` / `AI 已暂停` / `AI 已断开` / `只读观察`), pause (`暂停`/`恢复`), the group chip and the avatar menu. There is no second navigation rail, no mobile bottom bar and no separate Ops tree. The page is the **Option D AI-operations workbench** (English default with a 中/EN switch; Chinese chrome keeps technical nouns): coherent chrome with technical nouns preserved (`Browser`, `Terminal`, `Files`, `Runs`, `Local`, `Group`, tool names); white ground `#ffffff`; **ink `#121214`/`#121318` is the functional accent**; orange `#e8590c` is brand and confirmation only (`等待确认`, `允许一次` `#c2410c` white text, pending badge); small semantic colours only with text labels; no blue functional accent, no blue-purple stage; neutral silver/white glass stage; monochrome Dock; no dark mode. Observation windows are labelled `只读观察 · 终端会话 #1` / `浏览器会话` and have no editable cursor/input; after takeover the handed-over window is interactive (`你已接手`). No-task state: `当前没有 AI 任务` + recent tasks + `查看接入方式`; the Dock opens local Terminal/Screen/Files/Runs. Onboarding is one card with three choices — `Use this machine only`, `Create a group`, `Join a group`; while local there is no 群组 rail entry, and joining later is via the account menu's `群组面板` and onboarding. There is no sign-in page, no operator token input or session cookie, no public console origin, no second navigation rail, no mobile bottom bar and no separate Ops tree. The navigation design record (routes, page scope, deviations: editable memory, remote read-only notice, real-data-only machine cards, audit source limits) is `docs/design/2026-12-21-navigation-redesign.md`; the 2.2.8 page-design completion's evidence is `/mnt/build/lanes24/lf-evidence/page-design-optimization-20261222/` (its EVIDENCE.md and AUDIT.md plus `gate-full/`); the exact widths and breakpoints live in `device/console-page/web/src/local/local.css`, `d.css`, `dNavPages.css`, `dMachinePages.css` and the components under `device/console-page/web/src/local/` (the retained legacy hub-mode/legacy styling lives in `device/console-page/web/src/app.css` and `device/console-page/web/src/Rail.tsx`) — do not restate the numbers here; re-read the local files before relying on this paragraph. Exactly one `aria-current="page"` marks the active rail destination (the workbench's window strip is a tablist and never uses it); `gate:local` asserts this strictly.

**THE HOSTLESS GROUP BASE IS MERGED AND CUT OVER; THE FINAL UI/MCP LAYER IS LANDED — FUNCTIONAL CODE `211a5973`, CANDIDATE HEAD `d4eef5d6` (CLIPPY-CLEAN; SHIPPED IN 2.2.1, NOW 2.2.10; ACCEPTED AS CANARY — PARTIAL / WAIVED).** The approved hostless group (Slices 1–5 + M1–M8/O8/O9/O10) was merged into `main` at `5ef77ce9` on 2026-12-19 and shipped in the 2.2.1 canary; the hostless migration/cutover (R-2/S5) was executed on 2026-12-20 (vm2 hub `role: node`, group `Local` 3/3, hostless ledger/fence live). `v2.2.10` is the current canary release (`45834bde`, tag `v2.2.10`, release `492187535`, source CI `50955631099`, installer `50955641660`; call-state label fix: executed failures show Failed, approval denials stay Denied, pause refusals stay Refused; 9VH/84T on 2.2.10 with `<install>\data`; 84T local broker retired, vm2 broker/relay + oracle STUN residual); `v2.2.9` is the rollback target (page follow-up `8c22f4a1`: one Run tab per execution, compact Run tabs, honest running-call note, newest-first flat AI-ops feed with top follow) and `v2.2.8` (page-design completion `2c9b694a` + doc-gate fix `39af0f04`)/`v2.2.7`/`v2.2.6`/`v2.2.5`/`v2.2.4` are also retained (2.2.2 was withdrawn after its real 9VH upgrade exposed the pointer-ACL bug). The 2026-12-20 `R-1`..`R-6` acceptance execution and the operator's sign-off (accepted as canary, PARTIAL / WAIVED; R-3 NOT RUN; S5.2 pilot, R-5 scale and R-1 visual/serial waived; F3 open follow-up) are in `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`; [docs/design/2026-12-18-hostless-acceptance-checklist.md](docs/design/2026-12-18-hostless-acceptance-checklist.md) remains the design-time checklist. The final UI/MCP direction — Task API, one Task language (`txn` never visible to AI or page; no legacy aliases/old-client compatibility), lean AI profiles (core 38 tools default; full adds 22 management on Access; `txn.*` never advertised and refused at call time on AI doors; no `browser.cast` to AI; AI-door-only image blocks/caps with `/mcp/all` 1 MiB frame ceilings; page/legacy raw), approvals on the target local page (policy, `允许一次`/`拒绝`, TTL, cancel on disconnect), read-only observation (local SSE pushed by source events; group `observe.follow` mesh stream), pause/takeover/handback/end (target-local-page only; group pages read-only), events/connections first-class with **no polling and no heartbeat** (one `/events` SSE for the page; local page presence from active `/events` connections; `ai_detached` + `AI 已断开` on stateful disconnect; 30-min idle expiry only last-resort cleanup + capacity eviction; `/mcp/all` stateless-between-calls limit honest) and the Option D Chinese AI-operations page (English default with 中/EN switch in 2.2.3) — is at functional final code commit `211a5973`, candidate HEAD `d4eef5d6` (workspace clippy-clean, lint-only/non-behavioral; on top of `d00589e1`/`affa17ea`; shipped in 2.2.1 at `339c84de` and carried into 2.2.3 at `8bb34136`; clippy 62→0; clean-tree gates: functional `211a5973` 2717 passed / 0 failed / 1 ignored, candidate HEAD `d4eef5d6` `gates/final-gate/device-full-clippy.log`; monolith baseline `d00589e1`, observe/mod.rs 2026→cap 2030 after clippy rewrite; reviews signed at `211a5973`, `d4eef5d6` lint-only revalidated by the gate). Acceptance was executed on 2026-12-20 and the operator signed off as **accepted canary, PARTIAL / WAIVED** (not a full PASS; R-3 NOT RUN; waivers/known issues in the report); see [docs/RELEASE.md](docs/RELEASE.md), the status doc and the acceptance report. The legacy hub-entry page/runtime, its old-mode tests and the `check-no-console` allowlist exemptions are still retained; retiring them is a follow-up. The legacy host role and its 2.2.0 control store are no longer what vm2 serves; the hostless node is the product path.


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
