# Prior-state records (2026-12-26 and earlier)

**Historical record — not current instructions.** This archive preserves the dated prior-state
blocks moved out of the living documents on 2026-12-27 during the C1 current-truth/history split
(`docs/design/2026-12-27-hardening-plan.md`). Each section keeps its original source and text;
relative links were adjusted for this directory. Current truth lives in [docs/RELEASE.md](../RELEASE.md),
[docs/PRODUCT.md](../PRODUCT.md), [docs/OPERATIONS.md](../OPERATIONS.md), [README.md](../../README.md),
[AGENTS.md](../../AGENTS.md), [docs/README.md](../README.md) and the 2.2.14 block at the top of the
[status handoff](../design/2026-12-17-local-first-status.md).

## Moved from AGENTS.md

Published prior-state block (2026-12-25, v2.2.13) and the hostless/UI-MCP release narrative that
preceded the 2.2.14 current block.


**Prior state (2026-12-25, v2.2.13):** the hostless group base (`5ef77ce9`) was cut over on 2026-12-20 (vm2 is a
hostless hub, role `node`; group `Local` 3/3 online), and **`v2.2.13` is the published release and
live canary pointer** (source `main` `32320d608efe067eb1c7a6ec4b79b5b9c7b0b223`, tag `v2.2.13`, release `496540554`,
source CI `51643461454`, installer `51650371113`; pointer `99b24d509751a7d4271cc0161dfa70a3bcfc3ba5dbe843a748cf68d8304e6d3f`, rollback
**2.2.12** with 2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained; `verify-release`
67 PASS / 0 FAIL, VERDICT=PASS). **2.2.13 is an AI-call/desktop coordination follow-up from the 2.2.12 live
check of recent MCP calls as the desktop client displays them:** `runs.exec` stdout/stderr is decoded
with the active Windows console output code page instead of `String::from_utf8_lossy` (CP936
`NP系列`/PowerShell CLIXML no longer mojibake), shared by the recorded result, history previews,
replay, `runs.status`/observe and the Run window; a running `runs.exec` is attributed to its task at
accept time (`run:<id>` session before the call answers) and the capture threads publish decoded
output to the live-run store while it runs, so `runs.status` and the desktop Run window follow the
tail live; and a `server/discover` protocol-era probe on `/mcp/all` is answered `-32601` without a
call/refusal row (ordinary unsupported methods still audited). **No MCP protocol/tool-profile
change, group-state/data-layout migration, new dependency or DSH restart**; active tokens are
unchanged. 2.2.12's Activity diagnostics/token-scope work, 2.2.11's session-cap 128 /
automatic-task rotation / `Sessions N/128`, 2.2.10's call-state labels, 2.2.9's Run-window/AI-ops
feed, 2.2.8's page-design completion and earlier page fixes are carried forward. **F4 fixed in
2.2.5** and **F1 fixed in 2.2.4**; F2 test hardening; **F3 open follow-up** (Setup's upgrade probe
cannot copy the live `chrome-profile` Cookies while the browser engine runs; upgrade with the
browser engine stopped — done for 2.2.13). 9VH/84T run 2.2.13 with Windows data under
`<install>\data`, `previous=2.2.12`; 84T's local broker is retired and the vm2 broker/relay +
oracle STUN remain residual (S5.8 not met). Rollback is **2.2.12** (2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
also retained); the pre-2.2.13 hub backup is retained at `/var/backups/summrise-pre-2.2.13-20261224T194640Z` (pre-2.2.12 backup at
`/var/backups/summrise-pre-2.2.12-20261223T180310Z`, earlier backups also retained). Acceptance for
`R-1`..`R-6` remains as signed on 2026-12-20: **accepted as canary, PARTIAL / WAIVED** — not a full
PASS (R-3 NOT RUN; S5.2 pilot, R-5 scale and R-1 visual/serial waived; topology and lossy rollback
residuals accepted); 2.2.13 is an AI-call/desktop coordination follow-up, not a new acceptance
round. **Post-release cleanup:** the device-local cleanup task ended only auto tasks started at/after
the rollout cutoff (9VH task-4c718d6e44c83388-907894-1 and 84T task-fe209fc2c119e368-2ffef2-1 paused+completed; running_after=[] on both); `/api/local/tasks` showed no leftover rollout task. Known
residuals are in `docs/RELEASE.md`, the status doc and the 2.2.13 evidence: the decoder's code-page
choice is a per-host heuristic (console output code page, else ANSI, else OEM) with lossy fallback
for undecodable bytes; history byte counts remain raw stream lengths; the page does not move the
rail destination on its own when a task produces a call; `last_used` untracked, Activity source
carrying group-scope call rows only (群组/接入 buckets can be empty), memory timestamps, invite-link
raw-code dependency, update-probe ambiguity, group RTT not exposed, unwired drawer `runsCount`,
shared workbench/topbar contrast debt, Files/Runs window chrome in English, operator visual
sign-off; plus 2.2.11's limits (closed sessions count toward the quota; a full auto task with a
call in flight refuses rather than rotating; plan-bearing work should use an explicit task).
Cleanup: old version dirs (keep 2.2.3/2.2.4), 9VH legacy firewall rules, 84T `E:\SummriseBroker`
and the pre-2.2.4 hub backup were removed earlier; pre-2.2.6/2.2.7/2.2.8/2.2.9/2.2.10/2.2.11/2.2.12


<!-- Original AGENTS.md "THE HOSTLESS GROUP BASE IS MERGED AND CUT OVER..." paragraph; its current-truth summary remains in AGENTS.md. -->


**THE HOSTLESS GROUP BASE IS MERGED AND CUT OVER; THE FINAL UI/MCP LAYER IS LANDED — FUNCTIONAL CODE `211a5973`, CANDIDATE HEAD `d4eef5d6` (CLIPPY-CLEAN; SHIPPED IN 2.2.1, NOW 2.2.13; ACCEPTED AS CANARY — PARTIAL / WAIVED).** The approved hostless group (Slices 1–5 + M1–M8/O8/O9/O10) was merged into `main` at `5ef77ce9` on 2026-12-19 and shipped in the 2.2.1 canary; the hostless migration/cutover (R-2/S5) was executed on 2026-12-20 (vm2 hub `role: node`, group `Local` 3/3, hostless ledger/fence live). `v2.2.13` is the current canary release (`32320d60`, tag `v2.2.13`, release `496540554`, source CI `51643461454`, installer `51650371113`: AI-call/desktop coordination — decode run output, live Run follow, quiet protocol probe; 9VH/84T on 2.2.13 with `<install>\data`; 84T local broker retired, vm2 broker/relay + oracle STUN residual). The 2.2.12 Activity-diagnostics/token-scope release (`d11e9448`, tag `v2.2.12`, release `495004146`, source CI `51394587038`, installer `51394601863`) is retained as the rollback; the session-cap work described in this paragraph was the prior `v2.2.11` release (`4dd82deb`, tag `v2.2.11`, release `492442036`, source CI `50992982969`, installer `50992983226`; session cap 32→128, automatic-task rotation on a full auto task, `session_limit` in task status/list/events, AI-ops `Sessions N/128` counter with near/full guidance and end entry), retained as prior-prior; `v2.2.10` is retained as the prior call-state-label release (executed failures show Failed, approval denials stay Denied, pause refusals stay Refused) and `v2.2.9` (page follow-up `8c22f4a1`: one Run tab per execution, compact Run tabs, honest running-call note, newest-first flat AI-ops feed with top follow)/`v2.2.8` (page-design completion `2c9b694a` + doc-gate fix `39af0f04`)/`v2.2.7`/`v2.2.6`/`v2.2.5`/`v2.2.4` are also retained (2.2.2 was withdrawn after its real 9VH upgrade exposed the pointer-ACL bug). The 2026-12-20 `R-1`..`R-6` acceptance execution and the operator's sign-off (accepted as canary, PARTIAL / WAIVED; R-3 NOT RUN; S5.2 pilot, R-5 scale and R-1 visual/serial waived; F3 open follow-up) are in `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`; [docs/design/2026-12-18-hostless-acceptance-checklist.md](../design/2026-12-18-hostless-acceptance-checklist.md) remains the design-time checklist. The final UI/MCP direction — Task API, one Task language (`txn` never visible to AI or page; no legacy aliases/old-client compatibility), lean AI profiles (core 38 tools default; full adds 22 management on Access; `txn.*` never advertised and refused at call time on AI doors; no `browser.cast` to AI; AI-door-only image blocks/caps with `/mcp/all` 1 MiB frame ceilings; page/legacy raw), approvals on the target local page (policy, `允许一次`/`拒绝`, TTL, cancel on disconnect), read-only observation (local SSE pushed by source events; group `observe.follow` mesh stream), pause/takeover/handback/end (target-local-page only; group pages read-only), events/connections first-class with **no polling and no heartbeat** (one `/events` SSE for the page; local page presence from active `/events` connections; `ai_detached` + `AI 已断开` on stateful disconnect; 30-min idle expiry only last-resort cleanup + capacity eviction; `/mcp/all` stateless-between-calls limit honest) and the Option D Chinese AI-operations page (English default with 中/EN switch in 2.2.3) — is at functional final code commit `211a5973`, candidate HEAD `d4eef5d6` (workspace clippy-clean, lint-only/non-behavioral; on top of `d00589e1`/`affa17ea`; shipped in 2.2.1 at `339c84de` and carried into 2.2.3 at `8bb34136`; clippy 62→0; clean-tree gates: functional `211a5973` 2717 passed / 0 failed / 1 ignored, candidate HEAD `d4eef5d6` `gates/final-gate/device-full-clippy.log`; monolith baseline `d00589e1`, observe/mod.rs 2026→cap 2030 after clippy rewrite; reviews signed at `211a5973`, `d4eef5d6` lint-only revalidated by the gate). Acceptance was executed on 2026-12-20 and the operator signed off as **accepted canary, PARTIAL / WAIVED** (not a full PASS; R-3 NOT RUN; waivers/known issues in the report); see [docs/RELEASE.md](../RELEASE.md), the status doc and the acceptance report. The legacy hub-entry page/runtime, its old-mode tests and the `check-no-console` allowlist exemptions are still retained; retiring them is a follow-up. The legacy host role and its 2.2.0 control store are no longer what vm2 serves; the hostless node is the product path.


## Moved from docs/PRODUCT.md

The 2026-12-20 v2.2.3 update and the 2026-12-19 "Where it stands" block (both superseded by the
2026-12-26 v2.2.14 update and the 2026-12-21 navigation redesign note kept in PRODUCT.md).


> **2026-12-20 v2.2.3 update (shipped; supersedes the 2.2.1 defaults below).** The operator directed
> full automation and a real operation desktop on 2026-12-20. The next candidate therefore:
> (1) defaults routine MCP calls (terminal, files, runs, browser and other token-authorized tools)
> to **automatic execution** — `ask_tools` defaults to empty and no per-call `允许一次` click is
> required; token scope / destructive consent remains the standing authorization gate, and an
> operator-configured ask policy or `browser_actions=ask` still creates a local-page approval card;
> (2) defaults the local page to **English with a 中/EN switch** (both locales keep the same Option
> D visual system and technical nouns); (3) renders a **real operation desktop** where windows are
> created only from actual task calls/sessions, with drag/clamp, focus/z-order, minimize, maximize,
> close/restore from the Dock and Mission Control over real windows — never fabricated Browser or
> Terminal windows and never the local session manager inside the AI stage; (4) fixes the page so
> a new task takes over from a stale ended selection. The hostless cutover was executed on
> 2026-12-20 (3/3 online, own `/mcp/all` and `/api/group/mcp` working). Full acceptance remains
> **PARTIAL / NOT RELEASABLE** (`R-1`..`R-6` NOT RUN); the 2026-12-20 verification is in
> `docs/design/2026-12-20-next-step-plan.md`. **`v2.2.3` is now the published release and live
> canary pointer** (source `8bb34136`, release `489790859`, installer `50592567070`; 9VH/84T on
> 2.2.3 with `<install>\data`, 84T broker at `E:\SummriseBroker`; pointer `3134f4cb…`, rollback
> 2.2.1). `v2.2.2` was withdrawn after its real 9VH upgrade exposed the pointer-ACL bug; 2.2.3
> carries the same feature set plus the fix. Statements below that say the page chrome is
> Chinese-only, that approvals are the default for routine calls, or that the hostless cutover was
> not executed are the 2026-12-19 record.
>
> **Where it stands (2026-12-19, after the operator-directed 2.2.1 canary).** The **final UI/MCP
> direction** — the Task API, lean AI tool profiles, approvals, read-only observation,
> pause/takeover/handover, the Option D Chinese AI-operations page and Access — shipped in the
> `v2.2.1` canary: release commit `339c84de` with tag `v2.2.1`, release `489217009`. The hostless
> group base merged at `5ef77ce9` is included, but the hostless migration/cutover (R-2/S5) was
> **not** executed, so vm2 stays in legacy host mode until the operator's hostless flag day. The
> acceptance checklist `docs/design/2026-12-19-final-ui-mcp-acceptance.md` remains **PARTIAL / NOT
> RELEASABLE**: local rows are `PASS`/`PARTIAL`, `R-1`..`R-6` are NOT RUN, and the canary did not
> re-verify any row. `v2.2.0` (`b4bf79e1`, release `487308970`) remains in history with its
> mirror/assets for rollback. The live status is `docs/design/2026-12-17-local-first-status.md`,
> the contract home is `docs/design/2026-12-18-mcp-api.md`, and `docs/RELEASE.md` carries the
> release record. Nothing here claims that the hostless cutover ran or that a final-acceptance
> row was re-verified.


## Moved from docs/OPERATIONS.md

The 2026-12-25/2026-12-22/2026-12-19 prior-state blocks, the 2026-12-19 "Cutting a release" text
and the 2026-12-18 2.2.0 canary runtime notes.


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


### Moved from docs/OPERATIONS.md — 2026-12-19 prior state (2.2.1 canary)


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
the product. Read this page with [the status document](../design/2026-12-17-local-first-status.md)
and [`RELEASE.md`](../RELEASE.md).


### Moved from docs/OPERATIONS.md — old "Cutting a release" text (2026-12-19)


**Current release status is [RELEASE.md](../RELEASE.md).** As of 2026-12-19 the operator-directed
**2.2.1 canary** (release commit `339c84de`, tag `v2.2.1`, release `489217009`, 22 assets, unsigned
R1/D2, pointer advanced D3) is published and deployed to vm2 (legacy host mode) and 9VH/84T; the
hostless group base (`5ef77ce9`) and final UI/MCP code (`211a5973`, candidate HEAD `d4eef5d6`) are
included, but the hostless migration/cutover (R-2/S5) was **not** executed. Acceptance remains
**PARTIAL / NOT RELEASABLE** (`R-1`..`R-6` NOT RUN; the canary did not re-verify any row). The
**2.2.0 canary** (`b4bf79e1`, release `487308970`) remains history with its mirror/assets for
rollback; the 2.1.0 draft (`486080015`, tag `v2.1.0`) is held and obsolete and must not be
published, finalized or deployed. No new release, tag, mirror/pointer move or deploy happens
without the operator and the acceptance gates.


### Moved from docs/OPERATIONS.md — 2.2.0 canary runtime notes (2026-12-18)


### 2.2.0 canary runtime notes (2026-12-18, temporary)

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


## Moved from docs/README.md

The 2026-12-25/2026-12-24/2026-12-22 prior-state blocks (2.2.13, 2.2.12 and 2.2.11).


> **Prior state (2026-12-25, v2.2.13).** `v2.2.13` is the published AI-call/desktop
> coordination release and live canary pointer: source `main` `32320d608efe067eb1c7a6ec4b79b5b9c7b0b223`, tag `v2.2.13`,
> release `496540554`, source CI `51643461454` (attempt 2, all five jobs success), installer
> `51650371113` (attempt 1, both jobs success; 22 assets); pointer `99b24d509751a7d4271cc0161dfa70a3bcfc3ba5dbe843a748cf68d8304e6d3f` (605
> bytes; previous `349f9d66cf862195c6ce00445ffadc21259a4020ce1fd532e39a5a25a719e0da`; rollback **2.2.12**, with 2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
> also retained; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS). Captured `runs.exec` output is decoded with
> the active Windows console output code page (CP936) instead of lossy UTF-8; a running `runs.exec`
> is attributed to its task at accept time and its output follows live in `runs.status` and the Run
> window; a modern client's `server/discover` protocol-era probe is answered `-32601` and writes no
> Activity refusal row. No MCP protocol/tool-profile change, group-state/data-layout migration, new
> dependency or DSH restart; active tokens are unchanged. The hub runs 2.2.13 `role: node`, group
> `Local` 3/3; 9VH/84T run 2.2.13 with `<install>\data` preserved, desktop 5 and
> `previous=2.2.12`. Acceptance for `R-1`..`R-6` remains **accepted as canary, PARTIAL / WAIVED**
> (R-3 NOT RUN; waivers in `REPORT.md`); 2.2.13 is an AI-call/desktop coordination follow-up, not a
> new acceptance round. Known residuals: lossy decoder fallback for undecodable bytes and
> per-host code-page heuristic, raw-byte history counts, no automatic rail-destination navigation,
> `last_used` untracked, `/api/group/audit` carrying call rows only (群组/接入 buckets can be empty),
> shared workbench/topbar contrast debt, memory timestamps, invite-link raw-code dependency,
> update-probe ambiguity, unwired drawer `runsCount`, F3 open follow-up; see `RELEASE.md` and the
> status doc. 2.2.12 and earlier records remain as history. Acceptance report:
> `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`; 2.2.13 evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.13-release/`.

> **Prior state (2026-12-24, v2.2.12).** `v2.2.12` is the published Activity-diagnostics and
> token-scope release and live canary pointer: source `main` `d11e9448a30ed4c10da9b9e6ae21782c8d467989`, tag `v2.2.12`,
> release `495004146`, source CI `51394587038` (attempt 1, all five jobs success; device core 17:28:37–17:45:16Z, Windows lifecycle 17:28:34–17:53:16Z, console web 17:28:33–17:33:36Z), installer
> `51394601863` (attempt 1, all jobs success; Linux hub/broker/relay 17:28:38–17:34:01Z, Windows installer 17:34:05–18:00:19Z, 22 assets); pointer `349f9d66cf862195c6ce00445ffadc21259a4020ce1fd532e39a5a25a719e0da` (605
> bytes; previous `36b4815dd4b734b1f136aa4e56dba657e98637d0cdd16889cd4c0eb95f9f4e64`; rollback **2.2.11**, with 2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
> also retained; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS). Group audit rows now carry additive
> `credential_name`, `error_kind`, `run_id` and `exit_code`; 群组 · 活动 shows durations, token
> names, failure/refusal reasons and loads older pages through `before_ms` (200-row page cap noted
> above the list); Access shows token tool scope against the 60-tool default and warns when a
> token's mint-time snapshot is stale. New tokens get the 60 AI tools without the four internal
> controls; on 2026-12-24 the five active tokens were re-minted to that default and the pre-2.2.12
> snapshots revoked (same names/scopes; local/work DSH updated). No MCP protocol/tool-profile change,
> group-state/data-layout migration, new dependency or DSH restart. The hub runs 2.2.12
> `role: node`, group `Local` 3/3; 9VH/84T run 2.2.12 with `<install>\data` preserved, desktop 5 and
> `previous=2.2.11`. Acceptance for `R-1`..`R-6` remains **accepted as canary, PARTIAL / WAIVED**
> (R-3 NOT RUN; waivers in `REPORT.md`); 2.2.12 is a diagnostics/visibility follow-up, not a new
> acceptance round. Known residuals: `last_used`
> untracked, `/api/group/audit` still carries
> call rows only (群组/接入 buckets can be empty), shared workbench/topbar contrast debt, memory
> timestamps, invite-link raw-code dependency, update-probe ambiguity, unwired drawer `runsCount`,
> F3 open follow-up; see `RELEASE.md` and the status doc. 2.2.11 and earlier records remain as
> history. Acceptance report: `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`;
> 2.2.12 evidence: `/mnt/build/lanes24/lf-evidence/2.2.12-release/`.

> **Prior state (2026-12-22, v2.2.11).** `v2.2.11` is the published session-cap and automatic-task
> rotation release and live canary pointer: source `main` `4dd82deb15fd79286eff0ae464c5b269e3d47c22`, tag `v2.2.11`,
> release `492442036`, source CI `50992982969` (attempt 2, all five jobs success; attempt 1 device core failed on the unrelated m5_drill wait-race flake and the rerun passed), installer
> `50992983226` (attempt 2, all jobs success; attempt 1 Windows installer failed the authority gate while source CI was not yet green, and reran after source CI passed); pointer `36b4815dd4b734b1f136aa4e56dba657e98637d0cdd16889cd4c0eb95f9f4e64` (605
> bytes; previous `7451b126c8f83da125eef09eef9f962f4d576617e409012440d2e7293d3b50fe`; rollback **2.2.10**, with 2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
> also retained). `MAX_TASK_SESSIONS` is 128 (was 32); a bare session-creating call on a full
> current automatic task rotates that task to `expired` and continues in a fresh automatic task,
> while explicit/inherited/paused/handed-over/in-flight tasks keep `too_many_sessions` with the
> limit named. `task.status`/`task.list`/task events expose `session_limit`; the AI-ops sidebar
> shows `Sessions N/128`, warns from 80% (103) and at the cap gives a full notice with an end
> entry. No MCP protocol/tool-profile or data-layout change. The hub runs 2.2.11 `role: node`,
> group `Local` 3/3; 9VH/84T run 2.2.11 with `<install>\data` preserved, desktop 5, and the new
> page (`data-lf-session-quota`). `v2.2.10` is retained history (call-state labels: executed
> failures show `Failed`, approval denials stay `Denied`, pause/end/handover refusals stay
> `Refused`); `v2.2.9` (Run tabs and newest-first flat feed) and `v2.2.8` (page-design completion)
> also remain in history. Acceptance for `R-1`..`R-6` remains **accepted as canary, PARTIAL /
> WAIVED** (R-3 NOT RUN; waivers in `REPORT.md`); 2.2.11 is a task/session-cap follow-up, not a new
> acceptance round. Known residuals: shared workbench/topbar contrast debt (audit P1-6),
> `/api/group/audit` event coverage (群组/接入 buckets can be empty), memory timestamps,
> invite-link raw-code dependency, update-probe ambiguity, unwired drawer `runsCount`, F3 open
> follow-up; see `RELEASE.md` and the status doc. Index rows below that say "2.2.1 canary",
> "2.2.3 current" or "hostless cutover not executed" describe earlier records; [RELEASE.md](../RELEASE.md),
> the status doc and `OPERATIONS.md` carry the current state. Acceptance report:
> `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`; 2.2.11 evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.11-release/`; 2.2.10 evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.10-release/`.


## Moved from docs/CONNECT-MCP.md

The 2026-12-25 prior update (2.2.13 and earlier release notes).


> **Prior update (2026-12-25, current canary `v2.2.13`; rollback `2.2.12`; `2.2.11`, `2.2.10`,
> `2.2.9`, `2.2.8`, `2.2.7`, `2.2.6` and `2.2.5` also retained).** The hostless cutover was executed on
> 2026-12-20 and the own fleet door is the hostless hub's `http://127.0.0.1:7737/mcp/all` (a fleet
> token names an explicit machine list). **2.2.13 is an AI-call/desktop coordination follow-up:**
> captured `runs.exec` output is decoded with the active Windows console output code page (CP936
> and PowerShell CLIXML no longer mojibake; the recorded result, previews, replay, `runs.status` and
> the Run window share the decoding); a running `runs.exec` is attributed to its task at accept
> time and its output follows live in `runs.status` and the desktop Run window; a
> `server/discover` protocol-era probe is answered `-32601` without an Activity refusal row. No MCP
> protocol/tool-profile change, group-state/data-layout migration, new dependency or DSH restart;
> existing tokens are unchanged. **2.2.12 is the prior Activity-diagnostics and token-scope
> release:** group audit rows add `credential_name`, `error_kind`, `run_id` and `exit_code`; Activity
> shows duration, token name, failure/refusal reasons and run id, and loads older pages through
> `GET /api/group/audit?limit=200&before_ms=`; Access shows token tool scope against the 60-tool
> default and warns on stale mint-time snapshots; new fleet tokens default to the 60 AI tools without
> the four internal controls. **2.2.11 is a task/session-cap and
> automatic-task rotation release:** a Task may attribute at most 128 Sessions (was 32); a bare
> session-creating call on a full current automatic task retires it as `expired` and continues in a
> fresh automatic task, while explicit/inherited/paused/handed-over/in-flight tasks keep
> `too_many_sessions` naming the limit. `task.status`, `task.list` summaries and task events carry
> additive `session_limit`; the page shows `Sessions N/128` with near/full guidance and an end entry
> at the cap. **2.2.10 and 2.2.9 are page-only follow-ups:** 2.2.10 maps an executed failure
> (`executed_failure` on a live `call.denied`) to `Failed` while approval/policy denials stay
> `Denied` and pause/end/handover refusals stay `Refused`; 2.2.9 gives one `运行 #N` tab per
> execution, compact Run tabs, an honest running-call note and newest-first flat AI-ops feeds with
> top follow. **2.2.8 completed the approved page design. 2.2.7/2.2.6 were page follow-ups; F4
> fixed in 2.2.5:** standard MCP `tools/list` cannot carry a machine argument, so a multi-machine
> token without `arguments.device` lists the gateway's own catalogue when its device is in scope,
> else the first in-scope machine's; `tools/call` still picks the target with `arguments.device`,
> now advertised as an `enum` of in-scope machine ids. `params.arguments.device` on `tools/list`
> still chooses another machine's catalogue. **Routine calls execute by default:** `ask_tools`
> defaults to empty, so terminal/files/runs/browser calls run without a per-call approval card;
> token scope / `allow_destructive` remains the authorization gate, an operator-configured
> `ask_tools` or `browser_actions=ask` still asks on the target local page (`允许一次`/`拒绝`), and
> every call stays audited and visible. The local page defaults to English with a 中/EN switch. F1
> (group/direct call deadline unit mismatch) was fixed in 2.2.4 (`c73f1aa6`) and verified on the
> real 84T gate; F3 is an open follow-up; acceptance was executed on 2026-12-20 and operator-signed
> as **accepted canary, PARTIAL / WAIVED** (R-3 NOT RUN; waivers in
> `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). See
> `docs/design/2026-12-18-mcp-api.md` §6 and `docs/RELEASE.md`. On `tools/call` pass
> `arguments.device` alongside the tool arguments; a standard `tools/list` needs no selector. The
> 2.2.4 and earlier records below are retained as history where they differ.


## Moved from docs/QUICKSTART.md

The 2026-12-20 prior update, the 2026-12-19 "Where it stands" block, and the 2.2.1 page-shape
description (old six-tab rail and the 2.2.1 Chinese AI-operations workbench) that preceded the
2.2.14 read-only desktop workbench.


> **Prior update (2026-12-20, hostless cutover executed; next candidate in tree; retained as history).** The hostless cutover
> ran on 2026-12-20: the hub is a hostless node (`role: node`), group `Local` has 3/3 machines
> online, and `/mcp/all` / `POST /api/group/mcp` are the working own paths (no public aggregator).
> The next candidate in this tree makes routine MCP calls **automatic by default** (`ask_tools`
> empty, no per-call `允许一次`; configured ask policy still asks), defaults the local page to
> **English with a 中/EN switch**, shows a real operation desktop, and moves Windows data under
> `<install>\data` (old `C:\ProgramData\Summrise*` paths below are 2.2.1 history; see
> `docs/design/2026-12-20-data-layout.md`). Verified in
> `docs/design/2026-12-20-next-step-plan.md`; **no new release was published**, so the canary
> devices still run 2.2.1 and acceptance stays PARTIAL / NOT RELEASABLE (`R-1`..`R-6` NOT RUN).
> The 2026-12-19 status below is retained as history.

**Where it stands (2026-12-19, after the operator-directed 2.2.1 canary).** The **final UI/MCP
direction** — Task API, lean AI profiles, approvals on the target local page, read-only
observation, pause/takeover/handover, the Option D Chinese AI-operations page — is at functional
code `211a5973` (candidate HEAD `d4eef5d6`) and shipped in the `v2.2.1` canary: `main` at
`339c84de` with tag `v2.2.1`, release `489217009`. The hostless group base merged at
`5ef77ce9` is included, but the hostless migration/cutover (R-2/S5) was **not** executed and vm2
stays in legacy host mode until the operator's hostless flag day. `v2.2.0` (`b4bf79e1`) remains
in history with its mirror/assets for rollback. Steps below describe that final direction.
Acceptance in
[`design/2026-12-19-final-ui-mcp-acceptance.md`](../design/2026-12-19-final-ui-mcp-acceptance.md)
is a closeout record: local rows `PASS`/`PARTIAL`, `R-1`..`R-6` NOT RUN, overall **PARTIAL / NOT
RELEASABLE**; the canary did not re-verify any row. The living status is
[`design/2026-12-17-local-first-status.md`](../design/2026-12-17-local-first-status.md); release
truth is [`RELEASE.md`](../RELEASE.md).


### Moved from docs/QUICKSTART.md — old page-shape description


One left rail, one topbar, one page. The rail carries **Machine** with six tabs — **Terminal**,
**Screen**, **Files**, **Runs**, **Tools** and **Machine** — and, only while joined, **Fleet**
with **Overview**, **Machines**, **Activity** and **Access**. The topbar carries the Task, status,
pending count, live state (`AI 正在操作` / `AI 已暂停` / `AI 已断开` / `只读观察`) and pause.

**Final direction (shipped in the 2.2.1 canary: functional code `211a5973`, candidate HEAD `d4eef5d6`, release commit `339c84de`; hostless cutover not executed; acceptance PARTIAL / NOT RELEASABLE):** the page is the Option D
**Chinese AI-operations workbench** matching the D mockups — white ground, ink as the functional
accent, orange brand arc and confirmation only; coherent Chinese chrome with `Browser`, `Terminal`,
`Files`, `Runs`, `Local`, `Group` and tool names preserved. In the machine workspace the middle is
the **AI-ops sidebar** (tasks, plan/steps, Call action cards, approval cards `等待确认` with
`允许一次` / `拒绝`, pause, `接手操作`, handback/end, recent tasks and AI clients) and the right is
the **display stage** (Browser, Terminal, Files, Runs and Screen windows). With no AI Task the
sidebar shows `当前没有 AI 任务` + recent tasks + `查看接入方式`, while the stage keeps this
machine's normal Terminal/Screen/Files/Runs functionality. Observation windows are labelled
`只读观察 · 终端会话 #1` / `浏览器会话`; after takeover the handed-over window is interactive
(`你已接手`). **Access** (Fleet → Access when joined; the local MCP access sheet when local-only)
holds AI clients, tokens, tool profile (`core` default / `full`), confirmation policy and the four
endpoints.

Onboarding is a single card with three choices: **Use this machine only**, **Create a group**,
**Join a group**; create and join stay reachable from the group chip and the rail footer.
[`PRODUCT.md`](../PRODUCT.md) owns the page shape and rules; the page source and
`device/console-page/web/src/local/localRoutes.test.ts` / `LocalApp.test.tsx` hold the routes and
labels. The local-origin browser gate is `npm run gate:local` in `device/console-page/web`; the
baseline fixture legs and `gate-local` screenshots are supporting evidence, and the final
AI-operations legs, 1600×896 reference capture and 20+ refreshed screenshots are recorded in
the closeout evidence (local `PASS`/`PARTIAL`; `[R]` rows NOT RUN; overall PARTIAL / NOT
RELEASABLE; the 2.2.1 canary did not re-verify any row). The old five-destination hub console is retired.

## Moved from docs/OPERATIONS.md — local page access and page browser gates (slice 2)

The slice-2 local-page access and browser-gate description (superseded by the 2.2.14 gate and the
2.2.14 page).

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

## Moved from docs/OPERATIONS.md — 2.2.1 page state and slice-2 gate description (2026-12-19)

The 2026-12-19 page-state paragraph and the slice-2 local-origin gate description.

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


## Moved from docs/OPERATIONS.md — landing state (2026-12-17 slice-1 pass)

The 2026-12-17 light-mark landing redeploy record.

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


## Moved from docs/OPERATIONS.md — 2.2.1 group state and 2.2.0 canary onboarding runbook

The 2026-12-18 slice-2 group-state paragraph, the confirmed 2.2.0 canary scope and the 2.2.0 pre-join runbook.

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

