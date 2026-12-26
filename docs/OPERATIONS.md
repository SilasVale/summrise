# Operations

The runbook index and the everyday commands: build it, test it, install it, update it, onboard a
machine, cut a release. Each heavier operation has its own document, listed at the end. This page
was moved out of `README.md` so the README can stay a product front page.

> **Current state — 2026-12-26 (v2.2.14 read-only desktop workbench canary released;
> hostless cutover live; acceptance unchanged).** `v2.2.14` is the published release and live
> canary pointer (source `1880701cb7155795e4af8eae15ee64a863bed5de`, tag `v2.2.14`, release `498361205`, source CI `51937736578`, installer
> `51940696070`; pointer `a2eb67618c251d40bee779290eac30db09c22d99450f264cd3f0f2375ae674b3`, 605
> bytes; rollback **2.2.13**, with 2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 retained;
> `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS; see `docs/RELEASE.md`). The hub (`vm2`) runs 2.2.14 as a
> hostless node: `/health` answers `version: 2.2.14`, `role: node`; group `Local` 3/3 online; the
> static `summrise-hub` binary is 2.2.14; oracle target `100.85.163.159:34337` (was
> `100.85.163.159:32789`). Own MCP path is `http://127.0.0.1:7737/mcp/all` (standard `tools/list`
> needs no selector; `tools/call` passes `arguments.device`), the page bridge
> `POST /api/group/mcp`, and each device's local `/mcp`. 9VH (`C:\Program Files\Summrise`, data
> `C:\Program Files\Summrise\data`) and 84T (`E:\Program Files\Summrise`, data
> `E:\Program Files\Summrise\data`) run 2.2.14; data/ACL preserved and desktop relaunched; both
> serve the 2.2.14 page (`/api/panel` 2.2.14) with `previous=2.2.13`. 84T's local broker
> is retired (moved to vm2); the vm2 broker 8443 + relay 8444 and the oracle STUN forwarder remain
> required (**S5.8 not met**), accepted as residual. `console.saisi.online` is static
> release-artifacts only (`/installers/...`; `/` and `/health` return 404). **2.2.14 is the
> read-only desktop AI workbench release:** the AI 工作台 body is one read-only observation desktop
> (320px operations sidebar, main Run/Browser/Terminal window, live strip of up to three other
> running tasks, execution film, Dock, 窗口总览, follow/pin, failure/disconnect/idle); the workbench
> renders no pause/resume, approve/reject, approval cards, takeover/handback, end, cancel or retry
> control and no screen/mouse/keyboard input. The backend Task API, policy, pause, takeover/handover
> and end routes remain for compatibility, explicit `ask_tools` policies and rollback; the
> supported default keeps `ask_tools` empty with browser actions allowed. `GET /api/local/tasks`
> adds additive `failures`, `last_tool`, `active_call`; observation keeps `firstAtMs`; a task-list
> read older than events no longer regresses activity order or C2. The landing hero and copy are
> refreshed to the workbench (landing deploy is a separate manual dispatch). No MCP
> protocol/tool-profile change, group-state/data-layout migration, dependency or DSH restart;
> active tokens unchanged. Existing history rows remain readable; 2.2.13's decoder/live-Run/quiet
> probe, 2.2.12's Activity diagnostics and token-scope visibility, 2.2.11's session-cap 128 /
> auto-task rotation, 2.2.10's call-state labels and earlier work are carried forward. F1 fixed in
> 2.2.4 and F4 in 2.2.5; F2 test hardening; **F3 remains open:** Setup's upgrade probe cannot copy
> the live `chrome-profile` Cookies while the device's `chrome-headless-shell.exe` runs (`os error
> 32`, `current.txt` untouched); upgrade with the browser engine stopped and relaunch the desktop
> (done for 2.2.14). Acceptance for `R-1`..`R-6` was executed on 2026-12-20 and the operator signed
> off at 19:20 CST as **accepted canary, PARTIAL / WAIVED, not a full PASS** (R-3 NOT RUN; S5.2
> pilot and R-5 scale waived; R-1 visual/serial waived; topology and lossy rollback residuals
> accepted); 2.2.14 is a page/observation release, not a new R-1..R-6 round. Rollout-created auto
> tasks were ended after verification (9VH task-4c718d6e44c83388-a9fb64-1 and 84T task-fe209fc2c119e368-fd6e83-1 paused+completed; running_after=[] on both); the cleanup only targeted auto tasks started
> at/after the rollout cutoff. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.14-release/EVIDENCE.md`,
> `/mnt/build/lanes24/lf-evidence/2.2.14-release/CLOSEOUT`, and
> `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`; pre-2.2.14 hub backup at
> `/var/backups/summrise-pre-2.2.14-20261226T115911Z`. Sections below dated earlier describe prior records and remain as history.

> **Prior state — 2026-12-25 (v2.2.13 AI-call/desktop coordination canary; retained as history).** `v2.2.13` is the published release and live
> canary pointer (source `32320d608efe067eb1c7a6ec4b79b5b9c7b0b223`, tag `v2.2.13`, release `496540554`, source CI
> `51643461454`, installer `51650371113`; pointer `99b24d509751a7d4271cc0161dfa70a3bcfc3ba5dbe843a748cf68d8304e6d3f`, 605
> bytes; rollback **2.2.12**, with 2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 retained;
> `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS; see `docs/RELEASE.md`). The hub (`vm2`) runs 2.2.13 as a
> hostless node: `/health` answers `version: 2.2.13`, `role: node`; group `Local` 3/3 online; the
> static `summrise-hub` binary is 2.2.13; oracle target `100.85.163.159:32789` (was
> `100.85.163.159:49412`). Own MCP path is `http://127.0.0.1:7737/mcp/all` (standard `tools/list`
> needs no selector; `tools/call` passes `arguments.device`), the page bridge
> `POST /api/group/mcp`, and each device's local `/mcp`. 9VH (`C:\Program Files\Summrise`, data
> `C:\Program Files\Summrise\data`) and 84T (`E:\Program Files\Summrise`, data
> `E:\Program Files\Summrise\data`) run 2.2.13; data/ACL preserved and desktop relaunched; both
> serve the 2.2.13 page (`/api/panel` 2.2.13) with `previous=2.2.12`. 84T's local broker
> is retired (moved to vm2); the vm2 broker 8443 + relay 8444 and the oracle STUN forwarder remain
> required (**S5.8 not met**), accepted as residual. `console.saisi.online` is static
> release-artifacts only (`/installers/...`; `/` and `/health` return 404). **2.2.13 is an AI-call
> and desktop coordination follow-up:** `runs.exec` output is decoded with the active Windows
> console output code page (CP936) instead of lossy UTF-8, covering the recorded result, history
> previews, replay, `runs.status`/observe and the Run window; a running `runs.exec` is attributed to
> its task at accept time and publishes
> its output to the live-run store while it runs, so `runs.status` and the desktop Run window
> follow the tail before the call answers; a `server/discover` era probe is answered `-32601`
> without an Activity refusal row. Existing history rows remain readable and active tokens are
> unchanged. No MCP protocol/tool-profile change, data-layout migration, new dependency or
> DSH restart; 2.2.12's Activity diagnostics and token-scope visibility, 2.2.11's session-cap
> 128 / auto-task rotation, 2.2.10's call-state labels and earlier work are carried forward. F1
> fixed in 2.2.4 and F4 in 2.2.5; F2 test hardening; **F3 remains open:**
> Setup's upgrade probe cannot copy the live `chrome-profile` Cookies while the device's
> `chrome-headless-shell.exe` runs (`os error 32`, `current.txt` untouched); upgrade with the
> browser engine stopped and relaunch the desktop (done for 2.2.13). Acceptance for `R-1`..`R-6`
> was executed on 2026-12-20 and the operator signed off at 19:20 CST as **accepted canary, PARTIAL
> / WAIVED, not a full PASS** (R-3 NOT RUN; S5.2 pilot and R-5 scale waived; R-1 visual/serial
> waived; topology and lossy rollback residuals accepted); 2.2.13 is an AI-call/desktop coordination
> follow-up, not a new acceptance round. Evidence: `/mnt/build/lanes24/lf-evidence/2.2.13-release/EVIDENCE.md`,
> `/mnt/build/lanes24/lf-evidence/2.2.12-release/EVIDENCE.md`,
> `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`; pre-2.2.13 hub backup at
> `/var/backups/summrise-pre-2.2.13-20261224T194640Z`. Rollout-created auto tasks were ended after verification (9VH task-4c718d6e44c83388-907894-1 and 84T task-fe209fc2c119e368-2ffef2-1 paused+completed; running_after=[] on both); the
> cleanup only targeted auto tasks started at/after the rollout cutoff. Sections below dated
> earlier describe prior records and remain as history.

> **Prior state — 2026-12-22 (v2.2.9 page follow-up canary; retained as history).** `v2.2.9` is the published release and live canary pointer (source
> `8c22f4a1986de242c692c75a2a4fa65748350dae`, tag `v2.2.9`, release `492052839`, source CI `50929256894`,
> installer `50929697003`; pointer `3c24ba97933bf0d5a723c747dd60de67b76ea14e2b1a352a4a0c15d57926ae41`, 602 bytes; rollback **2.2.8**, with
> 2.2.7/2.2.6/2.2.5/2.2.4 retained; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS; see `docs/RELEASE.md`).
> The hub (`vm2`) runs 2.2.9 as a hostless node: `/health` answers `version: 2.2.9`, `role: node`;
> group `Local` 3/3 online; the static `summrise-hub` binary is 2.2.9; oracle target
> `100.85.163.159:38750` (was `100.85.163.159:36752`). Own MCP path is `http://127.0.0.1:7737/mcp/all`
> (standard `tools/list` needs no selector; `tools/call` passes `arguments.device`), the page bridge
> `POST /api/group/mcp`, and each device's local `/mcp`. 9VH (`C:\Program Files\Summrise`, data
> `C:\Program Files\Summrise\data`) and 84T (`E:\Program Files\Summrise`, data
> `E:\Program Files\Summrise\data`) run 2.2.9; data/ACL/console facts preserved and desktops
> relaunched; both serve the 2.2.9 page (marker `data-lf-task-run-tabs` present, page 11,043,304
> chars, `/api/panel` 2.2.9; the running-call copy is in the committed bundle and the 2.2.8 page
> markers are also present). 84T's local broker is retired (moved to vm2); the vm2 broker 8443 +
> relay 8444 and the oracle STUN forwarder remain required (attempt A rolled back; **S5.8 not met**),
> accepted as residual. `console.saisi.online` is static release-artifacts only (`/installers/...`;
> `/` and `/health` return 404). **2.2.9 is a page-only follow-up to 2.2.8:** each task run is one
> compact `运行 #N` tab (finished call `run_id` + run task session + observed frame merged), a
> running call shows its command and says output appears when the run finishes, and flat AI-ops
> call feeds list newest-first with top follow (planned steps keep plan order and list unplanned
> calls newest-first). No MCP/API/group-state/data migration; it carries 2.2.8's page-design
> completion and 2.2.7/2.2.6 fixes. F1 fixed in 2.2.4 and F4 fixed in 2.2.5; F2 test hardening;
> **F3 remains open:** Setup's upgrade probe cannot copy the live `chrome-profile` Cookies while
> the device's `chrome-headless-shell.exe` runs (`os error 32`, `current.txt` untouched); upgrade
> with the browser engine stopped and relaunch the desktop (done for 2.2.9). Acceptance for
> `R-1`..`R-6` was executed on 2026-12-20 and the operator signed off at 19:20 CST as **accepted
> canary, PARTIAL / WAIVED, not a full PASS** (R-3 NOT RUN; S5.2 pilot and R-5 scale waived; R-1
> visual/serial waived; topology and lossy rollback residuals accepted); 2.2.9 is a page bug-fix
> follow-up, not a new acceptance round. Evidence: `/mnt/build/lanes24/lf-evidence/2.2.9-release/EVIDENCE.md`,
> `/mnt/build/lanes24/lf-evidence/page-design-optimization-20261222/EVIDENCE.md`,
> `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`; pre-2.2.9 hub backup at
> `/var/backups/summrise-pre-2.2.9-20261222T002724Z`. The release-caused auto tasks were ended after verification (9VH task-4c718d6e44c83388-b7e1b9-1 and 84T task-fe209fc2c119e368-ec3303-1 ended completed after per-task pause; running_after=[]; no MCP call after cleanup).
> Sections below dated earlier describe prior records and remain as history.

> **Prior state — 2026-12-22 (v2.2.8 page-design completion canary; retained as history).** `v2.2.8` is the published release and live canary pointer (source
> `39af0f04ab38e32b9a618ef8edc60c4af549480c`, tag `v2.2.8`, release `491713691`, source CI `50865856013`,
> installer `50865882654`; pointer `90877d632143b09771954f8bbb07d59ab123f9bf029f7bdc04e0c2dd2973e04a`, 602 bytes; rollback
> **2.2.7**, with 2.2.6/2.2.5/2.2.4 retained; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS; see
> `docs/RELEASE.md`). The hub (`vm2`) runs 2.2.8 as a hostless node: `/health` answers
> `version: 2.2.8`, `role: node`; group `Local` 3/3 online; the static `summrise-hub` binary is
> 2.2.8; oracle target `100.85.163.159:36752` (was `100.85.163.159:36193`). Own MCP path is
> `http://127.0.0.1:7737/mcp/all` (standard `tools/list` needs no selector; `tools/call` passes
> `arguments.device`), the page bridge `POST /api/group/mcp`, and each device's local `/mcp`. 9VH
> (`C:\Program Files\Summrise`, data `C:\Program Files\Summrise\data`) and 84T
> (`E:\Program Files\Summrise`, data `E:\Program Files\Summrise\data`) run 2.2.8; data/ACL/console
> facts preserved and desktops relaunched; both serve the completed page (markers
> `data-lf-machine-update`, `data-lf-group-overview`, `data-lf-access-strip`; new 本机/群组/Access
> views). 84T's local broker is retired (moved to vm2); the vm2 broker 8443 + relay 8444 and the
> oracle STUN forwarder remain required (attempt A rolled back; **S5.8 not met**), accepted as
> residual. `console.saisi.online` is static release-artifacts only (`/installers/...`; `/` and
> `/health` return 404). **2.2.8 completes the approved page design:** 本机 · 工具 (real catalogue,
> plugin inspect/logs, editable memory through the real `memory.*` tools), 本机 · 机器 (four real
> status cards, update check with the 5 s settle rule, restart, network, recent operations + read-only
> log, facts with data dir/page URL, process kill), 群组 · 总览/机器/活动 (new read-only pages; invite
> link only from raw code+hints; audit source is direct-MCP call rows, so 群组/接入 buckets can be
> empty), 接入与策略 (status strip, copy-all, header refresh, install token) and the local-tools
> drawer (own chrome, focus trap, handed-over). No MCP/API/group-state/data migration; it carries
> 2.2.7's task-selection fix and 2.2.6's local-page fixes. F1 fixed in 2.2.4 and F4 fixed in 2.2.5;
> F2 test hardening; **F3 remains open:** Setup's upgrade probe cannot copy the live `chrome-profile`
> Cookies while the device's `chrome-headless-shell.exe` runs (`os error 32`, `current.txt` untouched);
> upgrade with the browser engine stopped and relaunch the desktop (done for 2.2.8). Acceptance for
> `R-1`..`R-6` was executed on 2026-12-20 and the operator signed off at 19:20 CST as **accepted
> canary, PARTIAL / WAIVED, not a full PASS** (R-3 NOT RUN; S5.2 pilot and R-5 scale waived;
> R-1 visual/serial waived; topology and lossy rollback residuals accepted); 2.2.8 is the page-design
> completion release, not a new acceptance round. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.8-release/EVIDENCE.md`,
> `/mnt/build/lanes24/lf-evidence/page-design-optimization-20261222/EVIDENCE.md`,
> `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`; pre-2.2.8 hub backup at
> `/var/backups/summrise-pre-2.2.8-20261221T192712Z`. The release-caused auto tasks were ended after verification (9VH task-4c718d6e44c83388-9e85ef-2 and 84T task-fe209fc2c119e368-b7cc7e-2 ended completed after per-task pause; tasks_after has only completed records and no running task).
> Sections below dated earlier
> describe prior records and remain as history.

**Next-candidate data layout (W3; see [`design/2026-12-20-data-layout.md`](design/2026-12-20-data-layout.md)).**
On Windows the durable data root is now **`<install>\data`** (default
`C:\Program Files\Summrise\data`), protected to SYSTEM + Administrators. The installer passes
`--data "$INSTDIR\data" --migrate-from "$APPDATA\Summrise"` to `--install-service` (and the same
`--migrate-from` in `repair.cmd`): the launcher copies the legacy `C:\ProgramData\Summrise` tree
to a protected staging sibling, verifies every file's size/SHA-256, writes `data-layout.json`,
renames it into place, re-registers the service, and requires two matching `/api/health` answers;
any failure restores the legacy registration and rolls back the new tree. The legacy root is
removed only after the migrated service answers healthy. Upgrade probes the legacy root until
`<install>\data` is non-empty. Silent uninstall keeps `<install>\data`; interactive uninstall asks
separately before deleting `<install>\data` or a legacy leftover. The only path outside the data
root is the narrow per-boot public pointer `C:\ProgramData\SummriseHelper` (`device.port`,
`helper.token`; SYSTEM/Administrators full, `BUILTIN\Users` read+execute, pinned by `icacls` before
any stop); the helper/desktop read the public pointer first, then `SUMMRISE_DATA`/`<install>\data`,
then legacy ProgramData; `SUMMRISE_PORT`/`SUMMRISE_DATA` remain authoritative for tests/custom
installs. If a temporary local broker lives under `C:\ProgramData\Summrise\broker` (84T's
`SummriseLocalBroker` workaround), the installer preserves that legacy root after health instead
of deleting it, so the upgrade cannot break the broker path; move/update the broker task and
remove the legacy root deliberately after the upgrade.
**Windows W3 evidence (2026-12-20):** installer run `50592567070` built `SummriseSetup-2.2.3-canary.exe`
and passed the real Windows `/S` fresh install (seeded legacy marker), same-root reinstall, silent
uninstall retention, and pointer SDDL/port assertions. Both canary devices then upgraded through the
Setup leaf: 9VH migrated to `C:\Program Files\Summrise\data` on 2.2.2 (782 files / 256,125,527
bytes; marker retained on 2.2.3), and 84T migrated to `E:\Program Files\Summrise\data`
(1,666 files / 2,674,514,116 bytes) on 2.2.3; legacy roots were removed after health/relocation,
pointer files were fresh and user-readable on both, and data ACLs read back SYSTEM/Administrators.
The interactive uninstall dialogs, `--install-service` rollback path on a real desktop, and
`R-6` visual/a11y sign-off remain unrun (see data-layout doc §7). Commands below that show the old
`C:\ProgramData\Summrise` data paths describe pre-W3 installs; current installs use
`<install>\data` (84T additionally keeps its broker at `E:\SummriseBroker`).

**Prior state (2026-12-19, after the operator-directed 2.2.1 canary; retained as history).** The local-first page,
local MCP (`POST /mcp` and the page bridge `POST /api/local/mcp`), the local-first desktop
shell, the hostless group base (Slices 1–5 plus M1–M8/O8/O9/O10; merged to `main` at `5ef77ce9`)
and the slice-2 group work are on release commit `339c84de` with annotated tag `v2.2.1` and shipped in
the `v2.2.1` canary (release `489217009`; 22 assets, unsigned R1/D2; pointer advanced D3;
vm2 deployed in legacy host mode and 9VH/84T updated from 2.2.0 to 2.2.1). The **final
UI/MCP work** — Task API, lean AI profiles, approvals on the target local page, read-only
observation, AI-door media shaping/caps and internal-tool gate, pause/takeover/handover,
events/connections first-class (no polling/heartbeat), the Option D Chinese AI-operations page and
Access — is at functional code `211a5973` / candidate HEAD `d4eef5d6` and shipped in that canary.
The hostless migration/cutover (R-2/S5) was **not** executed; vm2 runs the legacy host role in
legacy host mode until the operator's hostless flag day. Acceptance remains **PARTIAL / NOT
RELEASABLE** (`R-1`..`R-6` NOT RUN; the canary did not re-verify any row); the closeout record is
`docs/design/2026-12-19-final-ui-mcp-acceptance.md`. The `v2.2.0` canary (`b4bf79e1`) and its
mirror/assets stay in history for rollback. The 2.1.0 draft is held and obsolete;
`console.saisi.online` and `mcp.saisi.online` remain transitional legacy only and are not part of
the product. Read this page with [the status document](design/2026-12-17-local-first-status.md)
and [`RELEASE.md`](RELEASE.md).


## Build and test

Rust 1.98.1 (`rust-toolchain.toml`).

```bash
scripts/check.sh              # the device job's single-line cargo, ./scripts/* and node gate steps, read out of ci.yml
scripts/check.sh --fast       # skip the cargo test run and the smokes; the other gates still run
scripts/check.sh --windows    # also cross-compile the Windows target (needs cargo-xwin)
```

The static gates run before any build in CI's `device` job and are replayed by `scripts/check.sh`:

```bash
node scripts/check-no-console.mjs     # 5 rules: no retired public console/login/token/sign-in signals
node scripts/check-brand-assets.mjs   # one light mark across icons, landing favicon/OG and hashes
node --test scripts/check-no-console.test.mjs scripts/check-brand-assets.test.mjs
```

Windows is the target: the lifecycle suite only runs there (`ci.yml`'s `device-windows` job), and a
Linux `cargo test` proves the portable half. `--windows` compiles the Windows-only paths from Linux;
it proves they build, not that they pass. The separate `macos smoke` workflow
(`.github/workflows/macos-smoke.yml`) also carries a provisional `device-macos` job
(`continue-on-error: true`): it reports macOS smoke evidence without blocking a merge.

The page is **React 19** (`device/console-page/web`). Vite builds it into one self-contained HTML
file; `summrise-console-page` embeds that file with `include_str!` as a static role, and the device
runtime serves it on this machine's local origin `http://127.0.0.1:<device-port>/`. The maud pages
behind the old console shim were deleted on 2026-11-04, and C5e deleted the console crate: it served
no page (every page-shaped path was a closed 404 there, C5c-3), and the hub entry's `/installer*`
rows were closed 404s (the hub entry itself is retired by the local-first design). There is no Node
at runtime.

**Retired by the 2026-12-17 local-first architecture — do not put back:** the hub-entry page at `/`
and `/app`, the `/next` login-code route, `POST /auth`, the operator session cookie, `/logout`,
`summrise-device --login-link <entry-origin> --data <hub-data>` (and `<hub-data>/control/login.code`),
the typed operator-token sign-in and the `console.saisi.online` public console origin. The retired
console's own `--login-link` mode was already gone (C5c-5), and its old `<data>/login.code` is never
read or migrated. The page has
no login: the loopback listener and the same-origin gate are the local proof, and the local OS
account is the operator boundary. `GET /session` on the local device returns the local scope plus
`name` and `version`, with no cookie; the old hub-entry session shape is retired.

**Local-first page state (2026-12-19; final page shipped in the 2.2.1 canary).** The baseline
page (`src/local/` plus `localApi.ts` / `localDoor.ts` / `localRoutes.ts`) and
`POST /api/local/mcp` are on `main`; `dist/index.html` serves the page, and the **final Option D
Chinese AI-operations workbench** (topbar Task/status/pause, AI-ops sidebar, stage windows,
Approvals/Access, events-only live state) is at functional code `211a5973` (candidate HEAD
`d4eef5d6`; release commit `339c84de`, tag `v2.2.1`) and shipped in the 2.2.1 canary. Baseline
evidence and gates remain valid for the baseline only: the full jsdom suite, `--only real` not
rerun in slice 2, the baseline eight fixture legs (`local, join, unreachable, host-down,
fleet-error, joined, member, group-remote`) and the `group_e2e` path. The final-page evidence —
AI-operations fixture legs, approval/pause/takeover/observation legs, 1600×896 reference
comparison, 20+ refreshed screenshots, D1 palette/token extension — is recorded in the closeout
acceptance checklist (local `PASS`/`PARTIAL`, `[R]` rows NOT RUN; overall **PARTIAL / NOT
RELEASABLE**; the 2.2.1 canary did not re-verify any row). The canonical URLs use the literal
hash `#fleet/<page>`; the old `#fleet` hash is not a route. The page's route table and labels live
in the page source and `ARCHITECTURE.md`; `docs/PRODUCT.md` owns the final page shape.


```bash
cd device/console-page/web
npm ci && npm run typecheck && npm test && npm run build
cd ../../..
scripts/build-web.sh --check     # fail when the committed dist is stale
```

CI's `console-web` job runs the typecheck, the jsdom suite (a blocking gate, guarded by the
test-guard classification test), the freshness check and, after that check, `npm run gate:local`
(the local-origin real-browser gate). The browser tooling needs more than the page's `npm ci`:
install what CI installs first
(`cd tools/playwright && npm ci && npx playwright install --with-deps chromium`). The Rust suite
covers logic and the token contract.

**Current local-origin gate:**

```bash
cd device/console-page/web
npm run gate:local                          # fixture legs (baseline + final AI-operations; closeout record)
node scripts/gate-local.mjs --only local,fleet-error                # subset while iterating
node scripts/gate-local.mjs --only real --device-bin /path/to/summrise-device   # real-device leg
```

The gate script is committed with slice 1, extended in slice 2, wired into `package.json` and CI.
It drives the committed `dist/index.html` in real Chromium behind a gate-owned loopback fixture (or
a real local-role device with `--device-bin`), records every request and raw MCP body, and writes
screenshots plus `evidence.json` to `LOCAL_GATE_ROOT` (default
`/mnt/build/lanes24/lf-evidence/local-gate/` on the build host; the slice-2 run is under
`/mnt/build/lanes24/lf-evidence/slice2-page/gate-local/` with 36 PNGs). Exit 0 means every
requested leg passed; 1 a failed leg; 2 a usage/environment error. The old page gates
(`gate:browser`, `gate:device`, `gate:destructive`, `gate:flow`, `gate:motion`) and the old
five-surface screenshot tooling were removed in the 2026-12-17 cleanup; they are in git history
only, are not current proof, and must not be resurrected. The current visual evidence is the
fixture capture (20 PNGs at 1200×800 and 760 narrow, under
`/mnt/build/lanes24/lf-evidence/fixture/`) and the `gate-local` screenshots; the destination set
and widths, and a replacement screenshot tool, are still to be wired into `docs/PRODUCT.md` rule
11.

The old `dist`-only page refresh helper (`scripts/refresh-console-dist.sh`) was removed in the
2026-12-17 cleanup (git history only); a page change rebuilds `dist` through the normal
`npm run build` and `scripts/build-web.sh --check` path.

The public page is plain static assets, checked without dependencies:

```bash
node landing/check.mjs
node --test landing/check.test.mjs
```

It refuses a translation that exists on only one side, a broken anchor, a missing asset, a contrast
pair under WCAG AA, and a social card that is not 1200×630. CI's `landing` job runs the same check
and its negative suite (`node --test landing/check.test.mjs`) and `scripts/layout-gate.mjs` on the page.

**Landing state (2026-12-17 slice-1 pass):** the local-first copy, the light header/footer mark,
the fingerprinted light favicon (`landing/public/assets/favicon.f14f542bed.svg`) and the
re-rendered light-mark OG card (`landing/public/assets/og.3d3c9fb2a7.png`) are final in the tree;
`landing/public/assets/manifest.json` and the index references are in sync
(`node landing/fingerprint.mjs` re-runs with 0 renamed). `node landing/check.mjs`,
`node --test landing/check.test.mjs`, `node scripts/layout-gate.mjs landing/public 390 768 1280` and
`node scripts/check-brand-assets.mjs` pass (9 assets). **Deployed 2026-12-17T13:58Z** as Cloudflare
worker version `0d46451d-0a99-495a-8b00-f35bb20de6c4`: live `summrise.saisi.online` serves this
index (`sha256 c783accc…`, byte-identical to `landing/public/index.html`), its favicon
(`f14f542bed…`) and OG (`3d3c9fb2a7…`) match the tree, the old hashes return 404 and the index has
no console references (`lf-evidence/landing-redeploy-light-verify.txt`). The 2.2.0 canary release
is still pending; the landing describes the local-first product ahead of the published release.

## The Electron desktop host (P2)

The one desktop shell is the Electron app in `device/desktop-electron` (`SummriseDesktop.exe`, with
its pinned Electron/Chromium; no WebView2 requirement). The old Rust desktop shell and its
window-only fallback are gone. Its unit suite runs on Node builtins and needs no Electron binary:

```bash
cd device/desktop-electron
npm ci && npm run typecheck && npm test   # npm test runs build:js first (pretest)
```

CI's `desktop-electron` job runs the same steps. `npm run build:js` emits `src/*.js` beside the
hand-written JS; those generated files are gitignored and never committed.

**Payload build and version injection.** The installer and canary publisher build, face and prove
the payload before `makensis`; the committed `package.json` keeps its `0.2.0` placeholder and the
release version is injected without editing it:

```bash
cd device/desktop-electron
npm ci
npm run typecheck
npm test
npm run build:js
npm run dist -- --win dir -c.win.signAndEditExecutable=false -c.extraMetadata.version="$VERSION"
node scripts/pe-face.mjs --exe dist/win-unpacked/SummriseDesktop.exe --icon icon.ico --version "$VERSION"
node scripts/probe-pe-face.mjs --exe dist/win-unpacked/SummriseDesktop.exe --icon icon.ico --version "$VERSION.0"
python scripts/check-windows-versioninfo.py --expect "$VERSION.0" dist/win-unpacked/SummriseDesktop.exe
```

`extraMetadata` is deep-merged into the packaged `package.json`, so the asar's version (and
`app.getVersion()`) is `$VERSION`; `pe-face` writes the PE `FileVersion`/`ProductVersion`
`$VERSION.0` and the brand icon. Both CI and `publish-canary.bash` verify the asar carries
`package.json` at `$VERSION` and the required `src/*.js` files before use. Signing is **after**
pe-face only: never sign an unfaced `SummriseDesktop.exe`. `installer.yml` does all of this in its
`build the Electron payload` and `sign the payload exes` steps, then passes
`-DDESKTOP_SOURCE=<dist/win-unpacked>` to `makensis`; it also proves the three negative cases
(missing helper, missing `-DDESKTOP_SOURCE`, missing payload directory). `publish-canary.bash`
requires Node, npm and Python and builds the same payload for a canary.

**Install, autostart, uninstall.** The installer's durable autostart is
`HKLM\Software\Microsoft\Windows\CurrentVersion\Run\SummriseShell` =
`"<install>\desktop\SummriseDesktop.exe"` (zero arguments; the window shows at launch unless
`SUMMRISE_START_VISIBLE=0`). The shortcut targets are the same executable, zero arguments, with the
desktop directory as working directory. A same-root install replaces `desktop\` as a whole after
stopping `SummriseDesktop.exe` and `summrise-helper.exe` and proving both images are released; it
grants `BUILTIN\Users` RX on the tree before writing Run/shortcuts. `SummriseShellStart` is a
one-shot task that is deleted on every path; the old `SummriseDesktop` task and Run value are
removed at install (a failed task delete aborts as a refusal to create a second owner). The launcher
`--start-shell` starts the desktop app and does **not** start the helper; the Electron host owns it
(`summrise-helper.exe`, parent-pinned, `Local\SummriseShell` lease). The launcher no longer starts
any helper itself. Install and uninstall both defensively delete a stale Rust shell executable from
an older release, and no release ships one. Uninstall stops desktop/helper, deletes the flat
binaries and `desktop\`, removes all four tasks plus the relay task and the Run values, and
(silent uninstall) keeps the data directory.

**Local entry only.** The main window loads this machine's local entry
`http://127.0.0.1:<port>/` (port: `SUMMRISE_PORT` > `<data>\device.port` >
`etc\config.yaml server.port` > 7737) when the local entry answers; otherwise it shows the static
offline page. There is no hub origin to prefer: `--hub-origin`, `SUMMRISE_HUB_ORIGIN`,
`<install>\etc\hub-origin.txt`, the local `/session` `hub_origin` and the old
`https://console.saisi.online/` default are retired with the public console, and the window never
loads a public console origin or a `/next` login route. Navigation outside the admitted local pages
is snapped back.

**Desktop shell state (2026-12-18; slice 1 plus slice-2 tray group state):** the local-first shell
is landed: a local-only main window with a native Windows titlebar (drag, minimise, maximise, close
and resize by the OS; page content below the caption), the minimal four-item tray plus `New ▸`, and
the application-menu Help rows (About, diagnostics, data folder). Every window's first frame and
the host/offline documents use the white ground (`#ffffff`) and the light inline brand mark
(`host.html`/`offline.html`). The tray tooltip's group slot is **wired**: `tray-menu.js` formats
`Group: <name>` from the group name in `GET /api/group/status` when this machine is joined
(including a cached unreachable host) and `Local` otherwise, keeping the last good answer when a
read fails; the tooltip is `Summrise <version> · Group: <name>/Local · <state>`. `npm run typecheck`
exits 0, `npm test` is 231/231 (the tray format is pinned in `test/tray-menu.test.mjs`) and
`installer_upgrade` is 20/20; `icon-facts.test.mjs` is 5/5. The real Windows interactive behaviour
(titlebar drag, tray clicks, the joined tooltip) is not yet tested. Known open shell limit:
`icon.ico` stays at 7 sizes (16..256) while the installer carries 9 (20/40 px parity skipped for
slice 1). The tray copy and the self-check items are in `device/desktop-electron/README.md`.

**Window state and start mode.** The Electron host persists window position/size, maximized and
per-origin zoom in `%LOCALAPPDATA%\Summrise\desktop-window.json` (not the device's window
state). A missing, unreadable or wrong-version file falls back to a centred 1200×800 window;
`SUMMRISE_WINDOW_STATE=0` disables persistence. Closing the window hides to the tray in either
mode. `SUMMRISE_START_VISIBLE=0` restores tray-first start; the default shows the window.

**CLI checks and diagnostics.** `SummriseDesktop.exe --self-check` prints one JSON document on
stdout and exits with its verdict; it needs no window and works in session 0. Its items include
`install-root`, `app-payload`, `executable`, `local-entry`, `entry-target`, `helper-payload` and
`session` (no `shell-payload`: the Rust shell payload retired in P2). The hub-origin tripwire items
are removed; if the informational `hub-origin` item remains for the installer probe it reports the
retired state (no hub origin). `SummriseDesktop.exe --check-window` is the installer smoke: session
0 refuses with exit 2 and a named session line; an interactive session builds a visible window on
the local entry (never the hub, never the window state) and logs `window and view built`, exit 0.
**Never judge the Electron host by `shell.log`** — it writes none;
`%LOCALAPPDATA%\Summrise\shell.log` is the helper's note log, not the host's. The application
menu's Copy Shell Diagnostics prints the desktop build, health, local entry and desktop data folder
(no credentials, no remote origin); the tray no longer carries a Diagnostics row. The setup only
logs the WebView2 runtime state as information; the host carries its own Chromium and requires no
WebView2.

## Install (from a release)

A release carries the installer, the app binary and the signed release document:

| Asset | For |
|---|---|
| `SummriseSetup-<version>-<channel>.exe` | installing on a Windows machine |
| `summrise-device-<version>.exe` | the updater's artifact (a device fetches it, not a human) |
| `release-<version>.json` | the signed document the updater verifies |
| `SHA256SUMS` | checking what you downloaded |

Since 2.0.0 the installer name includes the channel; older releases used the unqualified
`SummriseSetup-<version>.exe`. The 2.1.0 draft/tag is held and obsolete; the published release is
the 2.2.4 canary (`956f05fd`, 22 assets; **2.2.3** mirror/assets are the rollback target; earlier
assets were removed by the 2026-12-20 minimal-keep cleanup) and the example asset is
`SummriseSetup-2.2.4-canary.exe`. Do not treat a version pinned here as current: release truth is
in `RELEASE.md`. (`console.saisi.online` is only the static installers host; the public console is
retired.)

```bat
:: interactive, or silent into a chosen directory (/D= must be last and unquoted)
SummriseSetup-<version>-<channel>.exe /S /D=C:\SummriseInstall

:: verify — <port> is the value in <data>\device.port (18080 on current 2.2.x canary builds)
curl http://127.0.0.1:<port>/api/health
summrise-launch.exe --self-check C:\SummriseInstall --data C:\SummriseInstall\data
"C:\SummriseInstall\desktop\SummriseDesktop.exe" --self-check
```

P2 installs the Electron desktop payload at `<install>\desktop\SummriseDesktop.exe` (+`resources\app.asar`,
+ the helper `summrise-helper.exe`); `SummriseShell` in `HKLM\...\Run` and both common shortcuts
start the desktop executable with zero arguments. No Rust shell binary is installed. The
Electron `--self-check` outputs one JSON document; see "The Electron desktop host (P2)" above for
its items and for the session rules of `--check-window`.

Defaults: install `%ProgramFiles%\Summrise` (or chosen `/D=`), data `<install>\data` since 2.2.3
(earlier data `%ProgramData%\Summrise`; migrated by the installer), service `SummriseLaunch`.
**Port:** current canary devices listen on `127.0.0.1:18080` — read the live value from
`<data>\device.port` (`18090` was the 2.0.50 canary default). Uninstall from Add/Remove Programs or
`uninstall.exe /S`; it removes the service and asks about the data directory only when interactive.

A device updates itself once it is given a source, and never without a verified document:

```bat
summrise-device.exe --set-update-source <document-url> --channel canary --interval 21600 ^
    --data C:\ProgramData\Summrise
```

`--allow-plaintext` is needed only for a plain-http mirror on a trusted tunnel; a device applies a
release only after checking the signature, the artifact's SHA-256, the channel and the revocation
list, and the supervisor rolls back to the previous generation if the new one fails its health probe.

## Onboarding a machine

**Retired by the 2026-12-17 local-first design:** the hub-entry onboarding *browser flow* —
`Machines → Add a machine`, `Device → Machine → Enrol this machine`, pasting a hub entry URL, and
writing a hub origin into `console.json`. There is no public hub entry or operator page any more.
The `--enroll <hub-url> <code>` CLI one-shot still exists: it is the `/devices` pre-assertion
bootstrap, still mounted on the group host and used by `device/device/tests/m5_drill.rs` and node
enrolment; it is not the group-join flow.

Under the approved architecture a machine is usable on its own as soon as it is installed
(**Use this machine only**). To put it in a group, the machine joins the group host over the
operator's private network with the group address (the host's 64-hex peer id) and a one-time code
from an admin; the local page is served on loopback `http://127.0.0.1:<port>/` (`<port>` from
`<data>\device.port`, e.g. `18080` on current 2.2.x canary builds) with no login and no per-boot operator token.

**Group state (2026-12-18, slice 2 landed).** The group join flow is live in the tree: the page's
`Join a group` sends `POST /api/group/join {host_peer_id, code}`; the local device dials the host
over the mesh, the host redeems the one-time code against its group store, and the device writes
`<data>/group-client.json` (`{host_peer_id, group_name, role, local_admin}`). The explicit
`host_peer_id` is the only way in (plus an upgrade-seeded `group-client.json`); control-fact
auto-learn of the host peer id is removed and must stay disabled. The join does not carry mesh
facts: the device must already have the workspace mesh record (in its deployment link
`<data>/console.json` or seeded by the upgrade) before it can dial the host. The group panel and
`Add machine` show the group address; a member redeems an admin pairing code in the group panel
(`POST /api/group/pair/redeem`) to become admin. The page has no join CLI and `--enroll` is not a
join flag; do not invent one. Fresh-device enrolment remains deferred for the canary.

**Confirmed 2.2.0 canary scope (2026-12-17):** for the canary the group host is `vm2`, migrated
from the 2.1.0 hub to the group host with a loopback-only private listener; the existing
`DESKTOP-9VH92BJ` (9VH) and `DESKTOP-84T3LIN` (84T) join as existing workspace devices with their
existing identity (`DESKTOP-CPH4KB2` stays untouched; 84T's `work.saisi.online` bridge is not
touched). Desktop **Create a group** is deferred: on a plain install it answers
`409 group_host_required`. Fresh-device enrolment is deferred (`not_enrolled`). The legacy on-disk
deployment link name `console.json` remains; `group-client.json` is the group membership file.

When a machine is in a group and the group host reports it present, it appears in **Fleet →
Machines**; choosing it opens **Machine → Terminal**. Presence is derived by the host from mesh
session state; real-machine presence is still to be observed at the canary.

**Mesh facts on an upgraded Windows device (2.2.0 pre-join runbook).** The group join does not
deliver mesh facts, and 2.2.0 ignores the retired `url` in `console.json`; never hand-edit the file.
An upgraded machine whose `<data>\console.json` already carries the workspace mesh record (9VH
does) needs nothing here. One that does not (84T's preflight) gets the facts from the installed
2.2.0 launcher, elevated on that machine, after the upgrade and before the page's `Join a group`:

```powershell
& 'C:\Program Files\Summrise\summrise-launch.exe' --install-service `
  --install 'C:\Program Files\Summrise' --data 'C:\ProgramData\Summrise' --port 18080 `
  --mesh-broker 'https://100.85.163.159:8443' --mesh-broker-pin '<broker pin, 64 hex>' `
  --mesh-relay '100.85.163.159:8444'
Restart-Service SummriseLaunch
```

`--install-service` rewrites `<data>\console.json` owner-only with those mesh facts and drops the
retired `url`/`token_file`/`allow_plaintext` members; running it without the mesh flags leaves an
existing link untouched. It updates the service configuration but does not restart a running
service, so restart `SummriseLaunch` and wait for `/health` to report the upgraded version before
joining. Pass the machine's actual install, data and port from its service record; the broker pin
is the broker's `--print-pin` value on vm2 (never print a token).

The two canary nodes do not share one install root: 9VH is `C:\Program Files\Summrise` (data
`C:\ProgramData\Summrise`, port 18080), while 84T is `E:\Program Files\Summrise` (data
`C:\ProgramData\Summrise`). Never copy the example paths between them; read the paths from the
running `SummriseLaunch` service (`Win32_Service.PathName`) and `<data>\device.port`.

Before joining, record a read-only preflight: the node's `<data>\workspace-pin.json` and the host's
workspace pin. If the node carries a **different** pinned workspace, STOP — 2.2.0 has no supported
rebind for a pinned node, and the host's control fact is refused by a node pinned to another
workspace. A node with no `workspace-pin.json` (legacy unpinned) adopts the host workspace from the
host's control fact on first contact; record that it was unpinned. A legacy `console-token.json`
that fails the 2.2.0 boot verification is a typed startup refusal: the installer's
`--install-version` probe aborts before stopping the old service, so STOP and report it — do not
delete or hand-edit the credential or the pin file.

The same preflight checks the host workspace's device rows and channel-token hashes for both 9VH
and 84T (compare hashes only; never print a token): a join needs the node's existing identity in
the migrated registry. If 84T's 2.0.50 row/hash is missing, its join returns the typed
`not_enrolled` refusal and there is **no in-band enrolment** in the v1 canary — STOP before
touching 84T and record the gap; a re-enrol through `--enroll` needs an operator-issued one-time
code on the host entry (fresh-device enrolment is deferred), and hand-editing the registry,
credential or pin files is never allowed.

## The mesh broker's key: provisioning and rotation

A client trusts the mesh broker by pinning its Ed25519 public key - there is no CA fallback. The
pin is a deployment fact: read it from the broker's identity file, never from the network on first
contact. The workspace record in `workspace.json` is the one provisioning source: an admin writes
it once, and every device enrolled afterwards receives it.

### Provisioning a workspace

1. Mint the broker identity once, on the broker host. It prints the pin and writes the key 0600; a
   second mint refuses rather than overwrite:

   ```bash
   summrise-broker --init-identity <data>/broker.key     # prints: pin <64 hex>
   ```

2. Start the broker with TLS. `stdout` is the address it serves on; `stderr` repeats the pin:

   ```bash
   summrise-broker --bind <addr:port> --tls-identity <data>/broker.key
   summrise-broker --print-pin --tls-identity <data>/broker.key   # the pin, any time
   ```

3. Write the workspace record once, with the hub **stopped** (the supported operator path;
   the old console admin-session `curl` to `127.0.0.1:19000` has no mesh route any more):

   ```bash
   PIN="$(summrise-broker --print-pin --tls-identity /var/lib/summrise-hub/mesh/broker.key \
     | grep -Eo '[0-9a-f]{64}' | head -n 1)"
   sudo -u summrise scripts/deploy/hub-ceremony.sh \
     --hub-data /var/lib/summrise-hub --role-json /var/lib/summrise-hub/role.json \
     --device-binary /opt/summrise-hub/summrise-device --user summrise \
     --set-mesh --broker https://100.85.163.159:8443 --pin "$PIN"
   ```

   This runs the offline `summrise-device --set-workspace-mesh` one-shot: it takes `control.lock`
   (a running hub refuses `hub_store_locked`), requires the hub-bound store, validates the record
   through `Workspace::set_mesh` (the mesh crate's policy: 1-2 pins for this path, distinct
   Ed25519 keys; `https` needs a pin; `http` is accepted only for a loopback/private address,
   never a public one and never with a pin), persists `workspace.json` atomically and writes one
   `workspace.mesh` audit row naming the broker origin and pin count, never a pin value. No root
   anchor or subkey chain is required. Migration is import-only — `migrate-control-state.py`
   preserves a source `mesh` record or its absence and never synthesizes one; the real 9VH source
   has none. Never hand-edit `workspace.json`; full sequence and refusal codes are in "Setting the
   workspace mesh record (B-7)" above.

   **Admin path:** the old control admin API (`GET/POST/DELETE /workspace/mesh`) was for
   page/assertion clients; under the local-first design there is no browser assertion or operator
   page. The group backend is landed, but no page or group-admin write path for the mesh record is
   wired yet; the offline `--set-workspace-mesh` / `hub-ceremony.sh` command above stays the
   operator path. The old API accepted 0-2 pins (an empty set only for plaintext loopback/private
   brokers; the offline CLI requires 1-2 pins).

4. Read it back: `hub-acceptance.sh` C1 runs `summrise-broker --print-pin`, requires the printed
   pin in `mesh.pins` and `mesh.broker` equal to the expected broker URL; `--set-mesh` also verifies
   `workspace.json` and prints the public broker/pins. The old `GET /workspace/mesh` read is
   retired with the hub-entry API; no page or group-admin read of the mesh record is wired yet, so
   the offline read-back and the broker's readiness checks are the current verification.

5. Join each device. The old hub-entry onboarding (`summrise-device.exe --enroll <hub-entry-url>
   <code> --data <data>`) is retired as an onboarding flow; the `--enroll` flag remains the
   `/devices` pre-assertion bootstrap and is not the group join. Under the local-first design a
   machine joins the group over the operator's private network with the group address (64-hex host
   peer id) and a one-time code; the page's `Join a group` posts `{host_peer_id, code}` to
   `/api/group/join` and the device writes `<data>/group-client.json`. The mesh facts
   (`mesh_broker`, `mesh_broker_pin`, `mesh_broker_pin_next`) live in the deployment link
   `<data>\console.json`; the group join does **not** deliver mesh facts, so a joining device must
   already carry the workspace mesh record before it can dial the host. A device that missed the
   record gets it from the launcher's `--install-service --mesh-broker … --mesh-broker-pin …
   --mesh-relay …` one-shot (see "Mesh facts on an upgraded Windows device" above); a delivery
   with no pins removes a stale `mesh_broker_pin`/`_pin_next` (a leftover pin beside a plaintext
   broker would make the app refuse to start).

6. Verify per host - there is no fleet-wide configuration read this round. On the group host,
   `hub-acceptance.sh` C1 is the authoritative record check and the broker's `/health` + `mesh`
   readiness routes report the mesh view; on a device, read the deployment link
   `<data>\console.json` (legacy name; group membership is separate in `<data>/group-client.json`);
   the app validates the pair at startup and refuses a pin/broker mismatch, so a running app is the
   check.

### Planned rotation (no node stranded)

The pin set is the rotation mechanism: a client accepts the primary **and** the next pin, while the
broker presents exactly one identity at a time.

1. Mint the next identity without using it; note its pin:

   ```bash
   summrise-broker --init-identity <data>/broker.next.key
   ```

2. Trust both pins, then update every node until each client trusts both (hub stopped for the
   offline record write; no page or group-admin write path for the mesh record is wired yet, so the
   offline record write is the operator path):

   ```bash
   sudo -u summrise scripts/deploy/hub-ceremony.sh \
     --hub-data /var/lib/summrise-hub --role-json /var/lib/summrise-hub/role.json \
     --device-binary /opt/summrise-hub/summrise-device --user summrise \
     --set-mesh --broker https://broker.example:8443 --pin "<old>" --pin "<new>"
   ```

   Verify per host (step 6): a node still on the old pin alone has not been updated.

3. Swap the identity and restart the broker. Clients that trusted both accept the new identity
   through `pin_next`:

   ```bash
   mv <data>/broker.key <data>/broker.old.key
   mv <data>/broker.next.key <data>/broker.key
   summrise-broker --bind <addr:port> --tls-identity <data>/broker.key
   ```

4. Drop the old pin in the record, then promote/drop it on the nodes (edit the deployment link
   `<data>\console.json`; the group join does not carry mesh facts):

   ```bash
   sudo -u summrise scripts/deploy/hub-ceremony.sh \
     --hub-data /var/lib/summrise-hub --role-json /var/lib/summrise-hub/role.json \
     --device-binary /opt/summrise-hub/summrise-device --user summrise \
     --set-mesh --broker https://broker.example:8443 --pin "<new>"
   ```

5. Delete the old identity file once no node lists it.

### Compromise: rotate now, reconnect after

If the broker key may be known to someone else, do not wait for every node. Swap the identity,
restart the broker, write the new pin to the record (host stopped, `--set-mesh --pin "<new>"`; no
page or group-admin write path for the mesh record is wired yet) and update nodes as fast as you
can. Broker connections
fail until a node is updated; peer mesh connections keep working (peer QUIC pins are independent of
the broker pin).

### A node that was missed

- It trusts only the old pin: broker lookups fail (it cannot find peers), existing peer
  connections are unaffected.
- While the old pin is still in the record, it reconnects as soon as the broker presents the old
  identity - which is why step 4 waits.
- Otherwise edit its deployment link (`<data>\console.json`, legacy name) when it is reachable;
  the group join does not carry mesh facts.

`workspace.json` is written whole: an older 2.0.x console ignores the `mesh` object on read but drops it
on its next write, so keep a copy before downgrading. `hub-ceremony.sh --clear-mesh` (offline, hub
stopped) clears the record (the old `DELETE /workspace/mesh` API retired with the hub entry; no page
or group-admin write path for the mesh record is wired yet); devices keep the last written
`console.json` until an operator edits it.

### Rolling back to plaintext-loopback

`https://` is additive: the plaintext path is still the default, so a rollback returns the broker
hop to the loopback/tailnet boundary the bind guard already enforces. Peer-to-peer security is
unchanged (the QUIC peer pins are untouched); only the broker hop changes.

1. Stop the app and the launcher service: `taskkill /F /IM summrise-device.exe` and
   `Stop-Service SummriseLaunch` (or the group host's equivalent), so no process re-reads
   `console.json` while it is being rewritten.
2. Rewrite `<data>\console.json`: set `mesh_broker` to `http://127.0.0.1:<port>` and remove
   `mesh_broker_pin`, `mesh_broker_pin_next` and `mesh_broker_allow_insecure`. **This step is
   required before an older binary starts**: the old device and launcher refuse unknown fields
   (`deny_unknown_fields`), and the old client refuses `https://` anyway.
3. Start the broker without TLS: `summrise-broker --bind 127.0.0.1:<port>`. The bind guard
   accepts loopback unchanged; a public bind is refused again unless `--allow-public-bind` (a
   plaintext control plane behind an explicitly accepted terminator).
4. Install the previous binaries. No credential rotates: the pin is public and the broker
   identity file is not read by the plaintext path.
5. Verify at the group host: the mesh readiness read reports the broker (the old hub-entry `/mesh`
   and `/fleet/<device-id>/mesh` routes retired with the hub entry; no page read of the mesh record
   is wired yet, so `workspace.json`, `hub-acceptance.sh` C1 and the broker's readiness checks are
   the verification).
6. If `workspace.json` holds a `mesh` record, keep a copy before downgrading: an older 2.0.x console
   ignores it on read but drops it on its next persist. `hub-ceremony.sh --clear-mesh` (hub
   stopped) clears it deliberately.

## Hostless group audit and Activity (current product path)

Under the hostless node (the product path since the 2026-12-20 cutover), group-scope direct-MCP
calls do **not** write `audit.db`. Each device appends its own rows to
`<data>/group-audit.jsonl` (one rotated generation, `<data>/group-audit.1.jsonl`, each capped at
8 MiB; a new line over the cap rotates the current file to `.1` and starts a fresh file). The
local `events.jsonl` journal is separate: local `/mcp` calls never enter the group audit file, so
Activity fanout cannot read them. Rows record the caller-side outbound attempt and the target-side
served row joined by `trace` (target authoritative within a pair), with role, tool, caller/target,
credential kind/id, holder, session/txn, epoch, duration, status, outcome (`ok`, `error`,
`refused`, `sent_unacked`, …), a bounded sentence and the 2.2.12 diagnostics: `credential_name`
(fleet-token display name, never a secret), `error_kind` (closed classification such as
`executed_failure`, `run_timeout`, `too_many_sessions`, `invalid_params`, `tool_error`), `run_id`
and `exit_code`. No arguments, command output, bearer token or grant signature is stored.

`GET /api/group/audit?limit=200` fans out over this device and every other canonical member
(`audit.read`), bounded to 200 rows per member/page and a 5 s overall / 1.5 s per-peer wait.
The hostless `window` carries `{limit, returned, before_ms, oldest_ms, has_more}`; pass
`before_ms=<oldest_ms>` to load strictly older rows (the page's `加载更早`), with an exact
per-store `has_more` and a merged-page check. Unreachable members are labelled and the answer is
`partial: true`; Activity is advisory, not a complete record. The feed carries group-scope
direct-MCP call rows only; group/admin/token-lifecycle events are not included, so 群组/接入
buckets can be empty. The `audit.db` sections below describe the legacy host-mode store kept in
the tree for history and old-mode tests, not what the hostless hub writes.

## The audit log and its rotation (legacy host mode; retained for history)

> **Legacy host mode only.** The hostless hub does not open this store; its current group audit is
> `<data>/group-audit.jsonl` above. The `audit.db` record, `/audit/source` and host HTTP read
> routes below document the retired host-entry path and remain as historical reference.

The group host's audit is **one record, not a set of rotated files**: `<data>/audit.db` (SQLite,
through `summrise-record`), one row per authenticated action, with `audit.db-wal` and
`audit.db-shm` beside it while the group host runs.

**The cap.** `max_bytes` is the retention budget on the rows' JSON payload bytes: 8 MiB
(`AUDIT_MAX_BYTES` in `device/device/src/entry/audit_log/record.rs`). Every append inserts the row and prunes the
oldest rows until the payload fits, in the same transaction, always keeping the newest row. A flood
therefore shortens the history but never splits it across files a reader has to stitch together.
That is what "rotation" means now: pruning under a cap, not renaming a file.

**Retained files.** Exactly one record. `rotations` is always `0` and `rotated` is omitted. The
pre-record files `<data>/audit.jsonl` and its one rotated generation `<data>/audit.1.jsonl` are
imported once at first open (the rotated generation first, then the current file, keeping each
line's moment), marked in the record's `meta` as `jsonl_import`, and left on disk untouched. A
record that already has rows skips the import.

**Sequence monotonicity.** Rows are identified by `seq`, assigned inside the insert transaction as
`MAX(seq)+1`: never reused, not even by a second connection. Pruning deletes only the oldest rows,
so `oldest_seq` and `last_seq` only rise, and the surviving rows keep their order. A gap at the
front (`oldest_seq > 1`) is retention, not loss. Every read — `/audit`, `/audit/day`,
`/audit/export`, the live activity stream — is by `seq`, newest first; a day read whose early lines
were pruned reports `since` instead of passing a partial day off as the whole day.

**What `/audit/source` reports.** `GET /audit/source` was the group host's audit read (the console
J rows retired in T4b); it was a hub-entry route gated by an entry assertion cookie, and under the
local-first design there is no operator sign-in or cookie. **Read path:** the page's Fleet → Activity
reads `GET /api/group/audit?limit=` (default 50, max 1000), which runs the host's `audit` group op
over the group RPC and answers the page's audit window (`{window, lines, …}`; windows newest, day
or range; the host op's default is 100, max 1000). The older host HTTP read routes (`/audit`,
`/audit/export`, `/audit/source`, `/audit/day`, the `/journal/*` reads) are legacy-entry code; the
group-host entry does not mount them (404 `entry_route_unknown`), so `/audit/source` has no HTTP
verification command on the group host yet. The audit-source facts below are the host record's read
truth and retention semantics (read-only: no audit row); the record and these retention facts are
unchanged. The source object is:

| Field | Meaning |
|---|---|
| `file` | `audit.db`, the record the audit reads |
| `bytes` | the file's on-disk size now (omitted when it cannot be read) |
| `oldest_ts_ms` / `newest_ts_ms` | the span of the retained rows (omitted on an empty record) |
| `max_bytes` | the retention budget |
| `rotations` | always `0` in the record build (kept for the page's shape) |
| `rotated` | omitted in the record build |

**Retired:** the old read-only check signed in at the public hub entry
(`https://console.saisi.online/auth`) with the typed operator token or a `--login-link` entry URL
whose `GET /next` set entry cookies, then read `/audit/source` at the hub origin. The 2026-12-17
local-first architecture retires that page, the operator token, `/auth`, `/next`, `/logout`, the
operator session cookies and the `--login-link` flow. The audit record and these retention facts
are unchanged; a host-side verification command for the audit source read is still pending ops
work and the console teardown. Do not script `console.saisi.online/auth` or `--login-link`; they
are not part of the current system.

**Expected steady state.** `rotations: 0`; `newest_ts_ms` at the last authenticated action;
`oldest_ts_ms` at the earliest retained row, moving forward whenever pruning runs; `bytes` may sit
above `max_bytes` with nothing stuck, because the budget counts row payloads while `bytes` counts
the whole SQLite file (pages, indexes, free pages left by deletes, and WAL). Judge retention by the
payload budget, not by the file size.

**How a stuck rotation looks.** `bytes > max_bytes` with `rotations: 0` was the JSONL build's
signature of a rotation that never ran: the current file had passed its cap and no rotated
generation existed. In the record build `rotations` is always `0`, so that pair alone proves
nothing. The `/audit/source` read is not mounted on the group host today (the audit source facts
are read host-side); when that read is wired, sample it twice, minutes apart, while the group host
is serving calls:

- healthy: `newest_ts_ms` advances, and `oldest_ts_ms` advances too once the budget is full (or
  `bytes` stays bounded while it does not);
- stuck: `newest_ts_ms` keeps advancing, `oldest_ts_ms` does not move, and `bytes` grows across
  samples.

On a stuck sample, keep both answers and the sizes of `audit.db` and `audit.db-wal`, then restart
the group host (the M6/2.1.0 deploy record is historical, git history; the 2.2.0 runbook is
pending). Never delete or rename `audit.db` by hand: it is the record, the host holds it open, and
the WAL is part of it.

## The group host (2.2.0 canary / rollback history; hostless supersedes)

**Status (2026-12-19, after the 2.2.1 canary).** This section records the legacy host-based
group and its rollback/history role. The **hostless group base** (Slices 1–5 + M1–M8/O8/O9/O10)
merged at `5ef77ce9` shipped in the 2.2.1 canary, but the hostless migration/cutover (R-2/S5) was
**not executed**: the 2.2.1 canary hub on vm2 runs in legacy host mode using the existing legacy
host role and its 2.2.0 control store until the operator's hostless flag day. The **final UI/MCP
direction** is shipped in that canary at code `211a5973` (candidate HEAD `d4eef5d6`; `main` at
`339c84de`); acceptance remains **PARTIAL / NOT RELEASABLE** (`R-1`..`R-6` NOT RUN). The current
door map is in [`mcp-endpoint.md`](mcp-endpoint.md).

**Retired by the 2026-12-17 local-first design:** the hub-entry operator page at `/` and `/app`,
the `/next` login-code route, `POST /auth`, the two `HttpOnly` entry cookies, the entry assertion
(the `/session` auth shape and `/logout`), the signed `/entry/identity` document, the `/entry/mcp`
browser call door, the cookie-gated `/events` entry feed and the public `console.saisi.online`
origin. No operator web page is served by the group host, no public listener is created, and no
browser session or operator token is accepted anywhere in the sign-in path.

The hub role survives as the **private group host**: it owns the group's registry, membership,
roles, tokens, grants, audit, epoch custody and presence, and runs the MCP router and broker/relay.
Its listeners bind loopback/private addresses only. The custody facts in `role.json` are described
under [The hub role and key custody](#the-hub-role-and-key-custody).

**State (2026-12-18, slice 2 landed).** The group backend is on `main` in the slice-2 commits: the
real hub boots through `EntryMode::GroupHost` and installs `GroupMcpHookImpl`
(`device/device/src/entry/mcp/group.rs`) over its `McpState`, control store and audit index, so the
host's MCP doors and the local page/gateway take one path. The real-process
`device/device/tests/group_e2e.rs` proves page remote MCP (by wire id, by unique name, to the host
itself, unknown target, non-static tool refusal), the node `/mcp/all` fleet-token gateway,
hub-local calls, audit actors/traces, no token leak, and host-down cached status plus 503 gateway.
The hub still requires an `entry` block in `role.json`: it is the private listener's bind/allowed-
host configuration (loopback-only in the 2.2.0 canary, with loopback `allowed_hosts`). The legacy
entry route list (page, auth, sessions, control, streams) is not mounted on the group-host entry
and answers 404; do not restore the page/login routes. The confirmed 2.2.0 canary boundaries are
in [the status document](design/2026-12-17-local-first-status.md).

**First-migration allowlist (OPS-1, 2.2.0 canary).** A first `GroupHost::open` seeds
`<data>/control/group.json` from every row in the control workspace's `devices.json`, which would
promote a stale or foreign row to `member`. Set `SUMMRISE_GROUP_MIGRATION_MEMBERS` to a
comma-separated allowlist of 64-hex device ids on the migration boot to seed only those rows; the
hub row is always kept as the admin and only rows already present in the control store can be
seeded. The variable affects only the first open that creates `group.json` (an existing group is
never re-seeded), never writes the control store and never advances `grant_epoch`; a malformed
value refuses startup. For the 2026-12-18 canary migration the allowlist is the hub `a2175256…`,
9VH `4c718d6e…` and 84T `fe209fc2…`; the two stale `DESKTOP-CPH4KB2` rows (`34451a54…`,
`99dab2e4…`) stay in the control store and do not become group roles. Put the value in the hub's
systemd drop-in (`Environment=SUMMRISE_GROUP_MIGRATION_MEMBERS=…`) for the migration boot, then
check `group.json` holds three roles (hub admin, 9VH/84T members) and `devices.json` is unchanged.

**MCP doors (2.2.0 canary state after slice 2 — historical; current map: [`mcp-endpoint.md`](mcp-endpoint.md)):**

| Door | Where | Credential | Reaches | Status |
|---|---|---|---|---|
| `POST /api/local/mcp` | local device, same-origin page | none (loopback page gate) | this machine, for the page's six tabs | landed (slice 1) |
| `POST /api/group/mcp` | local device page proxy, forwarded to the group host | none (loopback page gate) | a group machine (host or member) for the page's remote tabs; host RPC → 60 s child grant → mesh → target | landed (slice 2) |
| `POST /mcp` | local device | device install token | this machine, for an AI client on this machine | current; unchanged |
| `POST /mcp/all` | local device gateway, forwarded to the group host | fleet token (`srm_…`); shape checked locally, authority at the host | any machine in the group; target from the required `device` argument | landed (slice 2); the host aggregate validates token/epoch/scope and resolves the target |
| `POST /mcp`, `POST /mcp/all`, `POST /mcp/:device` | group host private listener (loopback only) | install token / fleet token / short-lived grant | the group router, for clients on the operator's private network | hub-local page and gateway use the same hook in-process; host-private `/mcp/all` is deferred for the canary (`D4`); `/mcp/:device` admits the host-minted grant |

Group control (fleet, audit, tokens, enrolment codes, admin pairing, rename, leave, remove, epoch
read) is device-authenticated at the group host over the mesh RPC: the page talks to its local
device's `/api/group/*` proxy, and the host maps the device identity to membership and role. No
public HTTP origin is involved, no private HTTP group API exists and no new nginx vhost is added
for the 2.2.0 canary. The old hub-entry control routes and assertion-cookie rows are retired. The
local proxy routes are live: `/api/group/status`, `/fleet`, `/audit`, `/tokens` (+ `/:id` revoke),
`/epoch`, `/join`, `/create`, `/enroll`, `/pair`, `/pair/redeem`, `/rename`, `/leave`,
`/machines/:id/remove` and `/api/group/mcp`. The host enforces the role/admin gates: token
create/revoke, enrolment codes, admin pairing issue, rename and machine removal are admin-only;
pairing redeem is how a member becomes admin; the last-admin rule is enforced at the host.

**Audit index and retention.** The group host's audit is one `summrise-record` at
`<host data>/audit.db`, capped at 8 MiB (`AUDIT_MAX_BYTES` in
`device/device/src/entry/audit_log/record.rs`), with the retention rule above (one record, oldest
rows pruned under the cap, `rotations: 0`, `file: "audit.db"`). It is written through one `AuditLog`
handle: control actions (`ControlAudit`) and MCP call/denial rows (`McpAuditSink`). Group calls
audit at the host and at the target device; local calls audit at the local device. Fleet Activity
reads the host audit through `GET /api/group/audit` (the host's `audit` group op). Audit rows carry
the actor (`group:<caller wire id>` for page calls, `gateway:<gateway wire id>` for the aggregate,
or the acting admin's identity for control actions) and the trace; the fleet token is never logged
or echoed. The older host read/export routes (`/audit`, `/audit/export`, `/audit/source`,
`/audit/day`, the `/journal/*` reads) are not mounted on the group-host entry (404
`entry_route_unknown`); their wire contracts, the 50,000-line export bound, the `entry_route`
ingress row and the `/denials`-retired fact are retained for the ops/read follow-up.

**History starts at cutover.** The hub index is not seeded from the console's `audit.db` or
`denials.db`; those old stores are archived, never imported. A fresh group-host audit therefore
reports an empty window and `since_ms` at its first retained row. The retired console's own
`<data>/audit.db` remained its record until C5e deleted the crate and its audit producers.

**Export and journal contract (legacy-entry read routes; not mounted on the group host).**
`GET /audit/export?from=<ms>&to=<ms>` keeps the file contract: chronological JSON Lines,
`Content-Disposition`, `x-audit-range`, `x-audit-since`, and `413 range_too_large` when the
50,000-line scan bound cannot prove the range (with `x-audit-bounded: 50000`). A full-range export
of an index holding more than 50,000 retained rows therefore needs range splitting; that is the
documented bound, not a partial file. `/journal/read`, `/journal/day` and `/audit/join` are
single-target reads over the internal unary mesh route
(`journal.read`/`journal.day`/`journal.get`), admitted with a one-tool child grant and a one-shot
route. Each remote attempt writes one `entry_route` ingress row to the host's `events.jsonl`
(`journal.read`, `journal.day`, `audit.join`); the target writes one allow/deny audit pair and
**no** journal rows; the host's own device is read in-process with zero rows or pair. Reads write
no host audit row. `/denials` is retired at the host (404); the old console `denials.db` is
archived with the console stores and no request reads it.

**Verify.** The local page and this machine's probe:

```bash
curl -s http://127.0.0.1:<port>/api/health     # <port> from <data>\device.port
curl -s http://127.0.0.1:<port>/session        # local scope + name/version, no cookie
```

The old verification commands (`/`, `/entry/identity`, `POST /auth`, `--login-link`) are retired
with the entry. The old entry smokes (`smoke-entry-door.sh`, `smoke-enroll-hub.sh`,
`mirror-proof-entry.sh`, `hub-entry-fixture.sh`) were removed in the 2026-12-17 cleanup (git
history only); the local smoke (`scripts/device-unix-smoke.sh`) covers the device's own loopback
APIs. Device function tests remain under `device/device/src/entry/**/tests`; the integration suite
includes `device/device/tests/mcp_hub.rs` (15 retained token/principal/fleet/aggregate/device/self
tests), `local_entry_scope.rs` (4/4), `local_mcp.rs` (3/3), `m5_drill.rs` (4/4) and the real-process
`group_e2e.rs` (1 passed, 40.93 s). The sign-in-only `login_link.rs`, `journal_fanout.rs` and
`terminal_stream_entry.rs` were retired. Full `cargo test -p summrise-device` on the final tree:
19 suites, 2067 passed, 0 failed, 1 ignored (`forward_wire`, needs sshd; CI runs it with
`--ignored`); mesh 284 passed; clippy `-D warnings` and the architecture check are clean. Evidence:
`group2-test-device.log`, `group2-test-mesh.log`, `group2-clippy-changed.log`, `group2-arch.log`,
`group2-e2e9.log` under `/mnt/build/lanes24/`. The `group_e2e` spawns real hub and member child
processes but runs its broker/relay in-process on loopback; no two-machine, IPv6 or real-network run
and no real joined-group browser run has been done.

**Rollback.** Stop the group host and remove `<data>/role.json` (or change `role` to `node`): the
next start binds only the device's local loopback listener and serves the local page; it serves no
group-host role and no public entry. No entry-owned certificate or key exists to clean up.

## The hub role and key custody

A device whose `<data>/role.json` names `"role": "hub"` is its group's control authority. It opens
the hosted control store under `<data>/control` (unless `control.store_dir` names another
directory), runs the **private group host** (no operator page; the old hub entry's page and sign-in
routes are retired), and keeps the group's **epoch subkey** — never the root seed. The root key
exists only on the holder's offline medium; the host is given the public root anchor and
certificates the holder signed.

**Group host:** a hub still requires both `entry` and `control` in `role.json` (a hub without
`entry` is refused at startup). The `entry` block is the private group-host listener's bind and
allowed-host configuration — loopback-only in the 2.2.0 canary, with loopback `allowed_hosts`; the
old typed-sign-in `control.operator_token_file` is not used for page sign-in (there is none). The
example below shows the facts a 2.2.0 group host carries. `role.json` (`0600`, owner `summrise`)
carries:

```json
{
  "role": "hub",
  "entry": {
    "bind": "127.0.0.1:7736",
    "allowed_hosts": ["127.0.0.1", "localhost"],
    "trusted_proxy": "127.0.0.1"
  },
  "control": {
    "store_dir": "control",
    "subkey_key_file": "secrets/epoch-1.seed",
    "subkey_certificate_file": "secrets/epoch-1.cert.json",
    "root_public_key_file": "secrets/root.pub",
    "min_epoch": 1
  }
}
```

- **Root anchor precedence:** `--root-public-key-file <file>` (flag, hub role/designate/ceremony
  only) > `control.root_public_key_file` (relative to `<data>` or absolute) > the compiled build
  pin (`SUMMRISE_CONSOLE_GRANT_KEY`). If a configured anchor and a real build pin are both present
  they must be equal (`root_anchor_mismatch`). A placeholder build (no build pin) with a configured
  anchor is allowed. The anchor file is one 64-lowercase-hex Ed25519 public key with an optional
  trailing newline; no ownership or mode requirement.
- **No operator sign-in credential.** The local page takes no token and sets no cookie. AI-client
  tokens — the install token for local `/mcp` (the file `<data>/token`) and a fleet token for group
  `/mcp/all` (minted and revoked in Fleet → Access by a group admin) — never grant page admin
  rights; group admin is a per-device role at the host. The old typed sign-in credential
  (`control.operator_token_file`, default `<data>/secrets/operator.token`, rendered by
  `install-hub.sh`; `bad_credential` on a missing/malformed/world-readable file) belongs to the
  retained legacy entry mode and is not used for group page access; its removal goes with the old
  entry/page retirement.
- **Subkey custody:** the hub holds only the epoch subkey seed (`0600`, owner `summrise`) and the
  root-signed certificate JSON (`secrets/epoch-N.cert.json`). A certificate lives at most 7 days
  (`MAX_SUBKEY_CERT_AGE_MS`); renew or rotate before it expires. Missing, unreadable, malformed,
  mismatched or expired custody files refuse startup with a closed code and no listener is bound.
- **Boot order and floor.** A group-host boot installs the persisted pin floor (`workspace-pin.json`)
  before opening the control role and before any group-host listener binds. The admission floor is
  `max(control.min_epoch, SUMMRISE_ENTRY_SUBKEY_MIN_EPOCH, persisted floor)` (the env name is legacy
  from the hub entry; it is still read as the floor override and remains part of the group host's
  admission floor). No root seed is read, written or required at boot; there is no root-signing
  fallback in the hub or control crate.
- **Closed boot codes** (printed once on stderr; detail repeats no code): `root_anchor_missing`,
  `root_anchor_unreadable`, `root_anchor_malformed`, `root_anchor_mismatch`, `subkey_key_unreadable`,
  `subkey_cert_unreadable`, `subkey_bad_secret`, `subkey_permissions`, `subkey_chain_invalid`,
  `subkey_key_mismatch`, `hub_store_locked`, `hub_store_invalid`, `hub_unbound`, `hub_mismatch`,
  `legacy_epoch0`, `refresh_store_unusable`. The same names prefix the refusal lines of
  `--designate-hub` and the ceremony modes (exit 2).

  `refresh_store_unusable` still comes from opening the legacy entry identity's refresh store
  (`<control>/refresh.json`) at hub boot; it remains a closed boot code while that adapter is
  opened. The other boot codes stay.

### Ceremony commands

Run `summrise-device --help` for the full list. Ceremony modes are one-shot: no listener, no
network, no secret in argv output, exit 0 on success and 2 on a refusal or usage error.

```bash
# On the hub host (user `summrise`, hub stopped): generate the epoch-N subkey seed (0600).
runuser -u summrise -- /opt/summrise-hub/summrise-device \
  --subkey-init --epoch N \
  --key-out /var/lib/summrise-hub/secrets/epoch-N.seed \
  --pub-out /tmp/epoch-N.pub

# On the holder's offline medium: sign the certificate with the root seed (never printed).
summrise-device --sign-subkey \
  --root-key-file <holder-root-seed> --epoch N \
  --subkey-public-key "$(cat epoch-N.pub)" \
  --out epoch-N.cert.json

# Back on the hub: install epoch-N.cert.json (0600, owner summrise) at the path role.json names.
# With the hub STOPPED, bump the store from epoch N to N+1 and print the new epoch:
runuser -u summrise -- /opt/summrise-hub/summrise-device \
  --control-bump-epoch --data /var/lib/summrise-hub --expect-epoch N

# With the hub STOPPED, write the workspace mesh record (broker origin + 1-2 public pins):
runuser -u summrise -- /opt/summrise-hub/summrise-device \
  --set-workspace-mesh --data /var/lib/summrise-hub \
  --broker https://100.85.163.159:8443 --pin <64-hex>
```

- `--control-bump-epoch` takes `control.lock` (`hub_store_locked` if the hub is still running),
  refuses an unbound/mismatched hub (`hub_unbound`, `hub_mismatch`), a legacy epoch-0 store
  (`legacy_epoch0`), an unexpected current epoch (`expect_epoch_mismatch`), and a missing or
  invalid N+1 subkey certificate under the floor (`subkey_*`). On success it persists
  `grant_epoch = N+1` with one `workspace.epoch` audit row and exits 0; the new epoch needs the
  N+1 files at the paths `role.json` names before the next start.
- **Rotation is restart, not hot reload.** Stop the hub, back up `control/` + `role.json` + the
  old seed/cert (private backup), install the pre-signed N+1 seed/cert and point `role.json` at
  them with `min_epoch >= N+1`, run `--control-bump-epoch --expect-epoch N`, then start the hub.
  The boot publishes the epoch fact and nodes confirm N+1 (see below). A running hub never
  reloads a swapped seed; `remove_device` is the live path that bumps and reloads the installed
  N+1 files.
- **Rollback boundary.** Before any node confirms N+1, restoring the backed-up `control/`,
  `role.json` and epoch-N custody and restarting restores epoch N. After a node has confirmed
  N+1 its pin floor and persisted `workspace-pin.json` refuse epoch-N facts and credentials:
  there is no downgrade path; restore N+1 state or fix forward. Do not delete or hand-edit pin
  files. `--control-bump-epoch` cannot be undone by code.
- **Tokens and epochs.** Legacy tokens without a `grant_epoch` remain valid across an epoch bump;
  a token minted at epoch N is what a stale-epoch `401 stale_epoch` proof needs (mint the old-N
  token before the bump, then prove it refused after N+1).
- **Historical (M4b/T0).** The old M4b cutover — retiring the device-side root-acceptance arms at
  a T0 boundary — is not part of the 2.2.0 canary and is in git history. A root-signed **subkey
  certificate** (`--sign-subkey`) is anchor-chain maintenance, not an acceptance document; because
  certificates live 7 days, the host must carry a certificate signed within the previous 7 days.

### Setting the workspace mesh record (B-7)

The workspace mesh record (`workspace.json` `mesh: {broker, pins}`) is the provisioning source
devices enroll from. Migration is import-only: it preserves the source record or its absence and
never synthesizes one. On the 2.2.0 group host the stopped-host operator path is the offline one-shot,
normally through the `hub-ceremony.sh` wrapper:

```bash
# Hub stopped. Broker URL from install-mesh-infra.sh; pin from the broker's --print-pin.
PIN="$(/opt/summrise-hub/summrise-broker --print-pin \
  --tls-identity /var/lib/summrise-hub/mesh/broker.key | grep -Eo '[0-9a-f]{64}' | head -n 1)"
sudo -u summrise scripts/deploy/hub-ceremony.sh \
  --hub-data /var/lib/summrise-hub --role-json /var/lib/summrise-hub/role.json \
  --device-binary /opt/summrise-hub/summrise-device --user summrise \
  --set-mesh --broker https://100.85.163.159:8443 --pin "$PIN"
# -> workspace mesh set: workspace=<id> hub=<hub> broker=https://... pins=<pin>
# -> hub-ceremony: MESH_OK workspace=<id> broker=https://... pins=<pin> (...)
```

- `summrise-device --set-workspace-mesh --data <data> --broker <URL> --pin <hex> [--pin <hex>]`
  (or `--clear`) takes `control.lock` (`hub_store_locked` if the hub is running), strict-loads
  the workspace and requires it hub-bound to this hub's node id (`hub_unbound`/`hub_mismatch`; an
  absent workspace is `hub_store_invalid`), then runs `Workspace::set_mesh` (the mesh crate's
  policy: at most two distinct Ed25519 pins; `https` needs a pin; plaintext only loopback/private
  and with no pin) or `Workspace::clear_mesh`. On success it persists `workspace.json` atomically
  and writes one `workspace.mesh` audit row naming the actor, workspace, broker origin and pin
  count (never a pin value). Closed refusal codes are `hub_store_locked`, `hub_store_invalid`,
  `hub_unbound`, `hub_mismatch`, `invalid_mesh_broker`, `invalid_mesh_pin`,
  `too_many_mesh_pins` and `workspace_persist_failed` (plus `hub_identity_unusable` and usage
  exits).
- The actor is the workspace's own admin principal (`Principal::admin(workspace.id)`); member
  rows and their roles do not gate the offline path. **No root anchor, subkey chain or epoch
  check is required** — the mesh record is admin state, not custody, and the epoch never moves.
- `--clear` (wrapper `--clear-mesh`) removes the record and writes a clear row; when no record
  exists it is an idempotent success (`cleared=false`, no write, no row). `--set-mesh --pin A
  --pin B` records a rotation trust set (current + next pin); after nodes carry both, re-run with
  the new pin alone.
- **Group admin path:** the entry-asserted admin API (`GET/POST/DELETE /workspace/mesh`) is
  retired with the hub-entry page and operator sign-in. There is no mesh editor on the page and no
  group-admin write path for the mesh record is wired yet; the offline one-shot (or the
  `hub-ceremony.sh` wrapper) is the operator path. Never hand-edit `workspace.json`.
- Verify with `hub-acceptance.sh` C1: the broker's `--print-pin` must be in `mesh.pins` and
  `mesh.broker` must equal the expected broker URL. Because the write changes `workspace.json`
  after the import report, B2 accepts exactly the verified post-import mesh delta (removing
  `mesh` must reproduce bytes hashing to the import manifest) and fails any other change.

### Control-state facts and the group host

- The group host verifies portable assertions/tokens under the **resolved root anchor** with the
  opened epoch subkey: the certificate chain must verify at the assertion's epoch, at or above the
  floor, within expiry, and the epoch must match the workspace pin. The old browser call door pinned
  the same resolved anchor and is retired with the hub-entry page.
- Every signed epoch fact the control role publishes — at boot, after a bump/`remove_device`,
  and on a re-join — is broadcast over the mesh to each registered node (M5 P7): a control-only
  `{control, subkey}` frame signed by the current epoch subkey, dialed on the hub's own serving
  session (no route, no grant). A node confirms the workspace pin, persists
  `confirmed_at_ms`/floor in `workspace-pin.json`, and writes no answer, refusal audit row or
  journal row (`Admitted::Control`). A forged or broken fact is still refused and audited.
  Revocation snapshots are not sent on this path; they stay on the existing revocation channel.
  A node offline at boot/bump receives the current epoch fact on its reconnect retry or the
  heartbeat (5 s); retries after a failed round run every 500 ms.

### Epoch-rotation drill (M5)

Before the live M6 B7 rotation (the M6/2.1.0 deploy record is historical, git history), the
rotation is proven end to end against real processes on loopback:

**Note (2026-12-18, after slice 2):** `device/device/tests/m5_drill.rs` is green (4/4) on the
group-host entry. The drill does not use the retired sign-in flow: it enrols its two nodes through
the pre-assertion `POST /devices` row (`--enroll`), which the group host still mounts, then
exercises the host ceremony and epoch facts over the mesh. The page's group join is separate and
is not exercised by this drill. The operator script `scripts/deploy/c5b-m4m5-drill.sh` and the
B7/custody facts remain host-side; the drill does not replace the 2.2.0 canary acceptance.

- **In-tree tests** — `device/device/tests/m5_drill.rs` (fixture in `tests/common/drill.rs`) starts a
  real hub and two real nodes over the loopback broker/relay, performs the real ceremony
  (`--subkey-init`, `--sign-subkey` for epochs 1 and 2, `--designate-hub`), enrolls both nodes
  through the hub entry's `POST /devices`, rotates 1→2 with
  `--control-bump-epoch --expect-epoch 1`, and asserts: P7 confirmation/pin persistence; no D3
  refusal row for an admitted control fact (a forged fact is audited, a foreign-workspace fact
  confirms nothing); pre-bump epoch-1 token 401 `stale_epoch` vs legacy 200 vs fresh epoch-2 200
  (R3); rollback before confirmation restores epoch 1, after confirmation the below-floor fact is
  refused `bad_grant` with the pin unchanged, and fix-forward restores epoch 2; a pin-write
  failure (`workspace-pin.json.tmp` blocked) degrades `/api/health` and `/api/status` to 503
  `pin: pin_io` and the drill verdict is fail until recovery with
  `SUMMRISE_ENTRY_SUBKEY_MIN_EPOCH=2`. `revocations/tests.rs` proves the revocation pin
  ratchet/floor across a rotation — revocation facts do not travel over P7 (R1).
- **Operator script** — `scripts/deploy/c5b-m4m5-drill.sh` performs the whole fixture drill with
  the real binaries and ceremony CLI, loopback ports `17736/17737/18443/18444` (or `--ports-auto`),
  enrolling two throwaway fixture nodes and writing machine-readable evidence under
  `/mnt/build/lanes24/c5b-m4m5-drill/<UTC>/`: `drill.jsonl` (one line per check),
  `drill-summary.json`, `custody-t0-readiness.json`, token-proof JSONs, pin snapshots, `role.json`
  and logs. It builds with `SUMMRISE_CONSOLE_GRANT_KEY=<public O23 fixture root pub>` and
  **refuses** a supplied binary that does not carry that pin, so a production/candidate binary is
  never exercised against a test root. It exits 0 and prints `DRILL OK` only when every check
  passed; a red run exits 1 and records the failed step. `--no-build --bin-dir DIR` reuses a
  fixture-pinned build; `--keep` keeps the temp workdir; the fixture root seed lives only in the
  temp workdir (0600, removed on exit) and never in the evidence. See `--help`.
- **T0 boundary (R2)** — the script records the fixture T0 readiness: only the two root-signed
  subkey certificates (`--sign-subkey`, anchor-chain maintenance) exist; there are zero root-signed
  acceptance documents (the enrollment credentials are subkey-signed, tokens are store records, and
  the fixture signs no revocation snapshot), so `last_root_signed_acceptance_issuance_utc` is
  `null` and the fixture T0 is the drill start. The real
  `/var/lib/summrise-hub/evidence/custody-t0.json` (`summrise-custody-t0-v1`) is written in the
  M6 window after Drill A/B and soak, not by this script; the M4b cutover also needs a
  holder-signed subkey certificate within the previous 7 days.
- **Scope** — fixture/loopback only: it does not prove Windows/Electron, real nginx/TLS/origin,
  systemd, holder custody, vm2/9VH or live fleet nodes. Pre-window Stage A (non-disruptive fixture
  on vm2) and window-only Stage B (live B7) are planned in the M5 drill record (historical; git
  history); do not run the script against live hub state or on the `7736/7737/8443/8444` ports.

```bash
# fixture drill (builds with the fixture pin; writes evidence under /mnt/build/lanes24/c5b-m4m5-drill/)
scripts/deploy/c5b-m4m5-drill.sh
# reuse an existing fixture-pinned build
scripts/deploy/c5b-m4m5-drill.sh --no-build --bin-dir /mnt/build/lanes24/target-m5drill/debug
# the tests behind it
cargo test --offline --manifest-path device/Cargo.toml -p summrise-device --test m5_drill
cargo test --offline --manifest-path device/Cargo.toml -p summrise-device revocations
bash scripts/deploy/test-shell-tools.sh
```

### Local page access (no sign-in)

**Retired by the 2026-12-17 local-first design:** browser sign-in at the hub entry, `POST /auth`,
`GET /next`, the `summrise_entry`/`summrise_entry_refresh` cookies, the typed operator token
(`control.operator_token_file`), `--login-link` and `<control>/login.code`, `entry-sessions.json`,
`<control>/refresh.json`, the page assertion consent (`POST /principal/assertion`) and the
owner/member facts minted on exchange. The hub-entry page and public console origin are retired;
there is no operator password, session cookie or login endpoint to steal, and no sign-in wall.

What holds instead:

- **The operator boundary is the local OS account.** The page is served on loopback
  (`http://127.0.0.1:<device-port>/`) behind the loopback listener and the same-origin gate. There
  is no operator-token input, no login route and no operator session cookie; a shared OS account is
  a shared operator (design §3.1/§5.2).
- **AI tokens are not page login.** The install token for local `/mcp` (the file `<data>/token`) and
  a fleet token for group `/mcp/all` (minted and revoked in Fleet → Access by a group admin) are
  AI-client credentials; they never grant page access or admin rights.
- **Group administration is per-device.** The group host authorises a device by its group
  membership and role over the private network; admin pairing is a one-time code issued by an
  admin and redeemed on the target machine's group panel, not browser sign-in. The last-admin rule
  is enforced at the host.
- **Local calls vs group calls.** Local page calls audit at the local device; group calls audit at
  the host and the target device.

**Group backend (slice-2 baseline; hostless base merged at `5ef77ce9`, shipped in the 2.2.1 canary with the hostless cutover not executed):** the group control proxy routes (`/api/group/*`) are live on
the local device; admin pairing redemption (`POST /api/group/pair/redeem`) and the page's group
panel and Fleet reads work through them. The retired browser-session and refresh stores
(`entry-sessions.json`, `<control>/refresh.json`) belong to the legacy entry mode, which is still
in the tree; the group host still opens the legacy entry identity's refresh store at boot, but no
page sign-in reads either store. Do not run `--login-link`, do not script `POST /auth` or
`GET /next`, and do not treat `entry-sessions.json` or `<control>/refresh.json` as current
operator state. The 2.2.0 canary has not been installed, so no joined-page run on real machines
has happened yet.

### Page browser gates

**Proof: `gate-local.mjs`; final AI-operations legs recorded in the closeout acceptance.** The baseline local-origin real-browser gate is
`npm run gate:local` in `device/console-page/web` (`scripts/gate-local.mjs`, committed with
slice 1 and extended in slice 2; wired into `package.json` and CI's `console-web` job). It drives
the committed `dist/index.html` in real Chromium behind a gate-owned loopback fixture, or a real
local-role `summrise-device` with `--device-bin`, and records every request, refusal and raw MCP
body. The slice-2 run passed all **eight fixture legs** on the final dist in 22.5 s: `local`
(onboarding → Use this machine only → six Machine tabs → pty through `POST /api/local/mcp` → MCP
access card → not-joined group panel → remembered route, with no login, cookie, `/fleet*` read or
`console.saisi.online` request), `join` (Group address label; IP:port refused locally; valid
address posts `{host_peer_id, code}`; joined panel shows the group address; one `aria-current` per
nav group), `unreachable` (cached group facts + explicit error + Retry inside the bound; local
Terminal still works; Retry recovers), `host-down` (boot from 200 `{joined:true,
reachable:false}` cached facts, zero Fleet reads, Retry while down, focus-driven refresh),
`fleet-error` (explicit error + Retry, never "Reading the fleet…" forever), `joined` (admin: chip,
Fleet nav, group panel, four Fleet pages from `/api/group/*`, tokens and both MCP endpoints),
`member` (Fleet and admin actions gated; pairing redeem: wrong code refused, valid code refreshes
the role to admin; Leave available), and `group-remote` (a joined page selects the other group
machine; its Terminal probe and Files `files.list` go through `/api/group/mcp`, and selecting this
machine back reads through `/api/local/mcp` without repeating the remote read). `--only real` (a
real local-role device) was run on Linux in slice 1 and was **not** rerun in slice 2; the `real`
leg and a real joined-group browser run remain canary work. Evidence: `LOCAL_GATE_ROOT`
(`/mnt/build/lanes24/lf-evidence/local-gate/` by default on the build host; the slice-2 run is in
`/mnt/build/lanes24/lf-evidence/slice2-page/gate-local/` with `evidence.json` and 36 PNGs).

**Old gates and screenshot tooling — removed.** `gate:browser`, `gate:device`, `gate:destructive`,
`gate:flow`, `gate:motion`, the a11y/keyboard/perf/reading-order scripts and the old five-surface
screenshot tooling were removed from `device/console-page/web/scripts/` in the 2026-12-17 cleanup;
they targeted the retired sign-in page or the old five-surface page, are in git history only, and
must not be resurrected. The current visual evidence is the fixture capture (20 PNGs at 1200×800
and 760 narrow, under `/mnt/build/lanes24/lf-evidence/fixture/`) and the `gate-local` screenshots;
the destination set and widths, and a replacement screenshot tool, still need to be wired into
`docs/PRODUCT.md` rule 11.

**Known open page checks (status doc):** the final Option D palette/token extension
(`local.css`, `layoutContract.test.ts`, `tokens.rs`/`device/ui`), the final D contrast audit, the
final AI-operations/Gate legs and refreshed screenshots, and the in-repo screenshot tool are in
progress; baseline audit results (0 contrast failures across 18 states) do not prove the final
page. See the status doc and the closeout acceptance checklist.


## Cutting a release

**Current release status is [RELEASE.md](RELEASE.md).** As of 2026-12-19 the operator-directed
**2.2.1 canary** (release commit `339c84de`, tag `v2.2.1`, release `489217009`, 22 assets, unsigned
R1/D2, pointer advanced D3) is published and deployed to vm2 (legacy host mode) and 9VH/84T; the
hostless group base (`5ef77ce9`) and final UI/MCP code (`211a5973`, candidate HEAD `d4eef5d6`) are
included, but the hostless migration/cutover (R-2/S5) was **not** executed. Acceptance remains
**PARTIAL / NOT RELEASABLE** (`R-1`..`R-6` NOT RUN; the canary did not re-verify any row). The
**2.2.0 canary** (`b4bf79e1`, release `487308970`) remains history with its mirror/assets for
rollback; the 2.1.0 draft (`486080015`, tag `v2.1.0`) is held and obsolete and must not be
published, finalized or deployed. No new release, tag, mirror/pointer move or deploy happens
without the operator and the acceptance gates.

## 2.2.0 canary runtime notes (2026-12-18, temporary)

The first 2.2.0 canary runs vm2 as the group host with 9VH/84T joined under group `Local`. The
canonical record is `docs/design/2026-12-17-local-first-status.md` §2.2.2; evidence is
`/mnt/build/lanes24/lf-evidence/2.2.0-acceptance/`. These are canary workarounds, not product
features:

- **84T local mesh broker.** Windows broker built from the 2.2.0 tree (`cargo xwin`, sha256
  `691161b3…`) at `C:\ProgramData\Summrise\broker`, identity `broker.key`, pin
  `fe8fbed727555903e4da1552d932195fbede50cb7d41c4cdfc7755b2d62efb43`; scheduled task
  `SummriseLocalBroker` (SYSTEM, AtStartup) binds `0.0.0.0:9443 --allow-public-bind`; firewall
  rule `Summrise Local Broker 9443` allows 100.64.0.0/10 + 127.0.0.1. 84T and 9VH `console.json`
  and the vm2 hub drop-in/workspace mesh record all point at it. Backups: `console.json.bak-20261218-localbroker`
  on both Windows nodes; `/var/backups/summrise-hub-rebroker-20261218T060102Z/` and
  `/var/backups/summrise-hub-stun-20261218T061231Z/` on vm2.
- **Hub mesh candidate via oracle.** Hub drop-in has `--mesh-stun 100.79.21.110:3479`; oracle runs
  `/home/ubuntu/mesh_stun.py` (advertises `100.79.21.110:45000`) and `mesh_proxy.py` (forwards to
  the hub QUIC port in `/home/ubuntu/hub_mesh_target.txt`, currently `100.85.163.159:51774`).
  **After any hub restart, update that target file to the new hub UDP listener port** (read it
  from `ss -lunp | grep summrise-device` on vm2) and wait ~1 s; the broker candidate stays
  `100.79.21.110:45000`. Logs: `/home/ubuntu/mesh_forward.log`.
- **84T work MCP tunnel.** `C:\ProgramData\SummriseBridge\bridge.ps1` starts
  `-R 127.0.0.1:18080:127.0.0.1:18080` to `zhengsaisi@10.10.61.83` (`Start-WorkMcpSsh` + watchdog;
  backup `bridge.ps1.bak-20261218-work-mcp`, hash changed `43906a68…` → `6efaa5e7…`).
  Work's `~/.dsh/profiles/web/cordis.patch.yml` uses `http://127.0.0.1:18080/mcp/all` with the
  dedicated fleet token `work-dsh-mcp` (id `8ab7f27a…`; backup `cordis.patch.yml.bak-20261218-work-mcp`).
  Existing 7738 forward and 7736/7735/7734 reverse forwards and nginx `bridge.conf` are unchanged.
- **Known 2.2.0 defects.** `READ_BUDGET`/`HEARTBEAT_BUDGET` 2 s and `ACTION_BUDGET` 4 s are too
  tight on DERP (occasional `reachable:false` cached read, join timeout, stale presence); upgraded
  nodes report `last_version: 2.0.50`; a desktop launched before join keeps onboarding until
  restarted; 84T Setup needed an Administrators ACL grant on `workspace\scp_mr17` and runs on
  port 18080; O8: the local page `GET /` lacks `X-Frame-Options`, CSP `frame-ancestors 'none'` and
  `Cache-Control: no-store`. Fix in 2.2.1; do not treat this topology as the 2.2.0 architecture.
- **Local DSH profile (`ssh-ws`, 18081).** Pointed from the dead 9VH tunnel
  `http://100.74.250.98:7736/mcp/all` to `http://127.0.0.1:7737/mcp/all` with the dedicated
  `local-dsh-mcp` fleet token (backup `cordis.patch.yml.bak-20261218-local-mcp` beside the
  profile). The running 18081 session needs a DSH reload/restart to pick it up.

## Where operations live

| Operation | Document |
|---|---|
| final UI/MCP design (contract home; D11 rewrite, shipped in the 2.2.1 canary), closeout acceptance checklist | [design/2026-12-18-mcp-api.md](design/2026-12-18-mcp-api.md), [design/2026-12-19-final-ui-mcp-acceptance.md](design/2026-12-19-final-ui-mcp-acceptance.md) |
| current state, the 2.2.1 canary record, landed/retired/open, canary boundaries, next steps | [design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md) |
| the approved local-first page + group architecture; acceptance checklist | [design/2026-12-17-local-first-group-architecture.md](design/2026-12-17-local-first-group-architecture.md), [design/2026-12-17-local-first-acceptance.md](design/2026-12-17-local-first-acceptance.md) |
| release status, 2.2.0 gates and the held 2.1.0 | [RELEASE.md](RELEASE.md) |
| MCP client contract and the door map | [CONNECT-MCP.md](CONNECT-MCP.md), [mcp-endpoint.md](mcp-endpoint.md) |
| hostless flag-day migration/rollback/offline-anchor runbook and acceptance checklist (slice 5; draft, not executed on the live canary) | [operations/hostless-migration-runbook.md](operations/hostless-migration-runbook.md), [design/2026-12-18-hostless-acceptance-checklist.md](design/2026-12-18-hostless-acceptance-checklist.md) |
| architecture, runtime map and repository layout | [ARCHITECTURE.md](ARCHITECTURE.md), [device/README.md](../device/README.md) |
| the local page and shell | [device/desktop-electron/README.md](../device/desktop-electron/README.md), [landing/README.md](../landing/README.md) |
| the device browser: pack, discovery, diagnostics | [operations/device-browser.md](operations/device-browser.md) |
| gate memory and process hygiene on the build host | [operations/gate-memory.md](operations/gate-memory.md) |
| build-host maintenance | [MAINTENANCE.md](MAINTENANCE.md) |
| versioned wire shapes | [PROTOCOL-REFERENCE.md](PROTOCOL-REFERENCE.md) |
| the product UX rules (design rules, page shape, visual tests) | [PRODUCT.md](PRODUCT.md), [AGENTS.md](../AGENTS.md) |
| 2.2.0 canary runtime workarounds/notes; full deployment/teardown/rollback runbook | §"2.2.0 canary runtime notes" above; full runbook **pending** |
| old designs, release notes, 2.1.0 release procedure and M6 deploy runbooks | git history only (removed in the 2026-12-17 cleanup) |
| the documentation index and the current-versus-record rule | [README.md](README.md) |
