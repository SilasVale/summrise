# Acceptance addendum — v2.2.14 workbench and the v2.2.15 hardening release (2026-12-27)

**Status:** dated addendum to the 2026-12-20 operator-signed `R-1`..`R-6` acceptance record
(`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). It does **not** rewrite that
record, convert any row, or start a new acceptance round. It records what the 2.2.14 read-only
workbench release and the 2.2.15 hardening release add to the acceptance picture, re-scopes the
`R-3` controls the 2.2.14 workbench deliberately removed, and states what remains
PARTIAL / WAIVED / not claimed.

**Closeout state.** This addendum was prepared in the 2026-12-27 hardening cycle and filled at
the 2.2.15 closeout from the evidence root
(`/mnt/build/lanes24/lf-evidence/2.2.15-hardening/`, host `/home/zss/lf-evidence/2.2.15-hardening/`)
and `docs/RELEASE.md`. The status cells in §3, the R-3 block in §4 and the rollback block in §5
carry the recorded results; a result is PASS only where the named evidence shows it.
`docs/RELEASE.md` is release truth; if this addendum and RELEASE.md disagree, RELEASE.md wins and
this addendum is corrected.

**Authority and related records:**

- Signed 2026-12-20 acceptance (operator sign-off 19:20 CST; **accepted as canary, PARTIAL /
  WAIVED**; `R-3` NOT RUN): `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md` and
  `OPERATOR-DECISIONS.md`.
- 2026-12-19 2.2.1 closeout checklist (historical; not converted by this addendum):
  [2026-12-19-final-ui-mcp-acceptance.md](2026-12-19-final-ui-mcp-acceptance.md).
- 2026-12-27 hardening plan (A1–A3, B1–B4, D1–D3, exit criteria):
  [2026-12-27-hardening-plan.md](2026-12-27-hardening-plan.md).
- External pilot kit (OWNER B4): [../PILOT.md](../PILOT.md).
- 2.2.14 evidence: `/mnt/build/lanes24/lf-evidence/2.2.14-release/` (`EVIDENCE.md`, `CLOSEOUT`).
- Release truth: [../RELEASE.md](../RELEASE.md).

**Closeout fill sources:** §3 and §4/§5 were filled from the 2.2.15 evidence root (the
`R-3-20261227/` transcript and audit JSON, the D3 rollback log and snapshots, the live-verification
JSON/screenshots and the gate logs) and from `docs/RELEASE.md`; the status cells and the two
recorded blocks are the result, not a placeholder.

## 1. The 2026-12-20 signed record (unchanged)

The operator signed the v2.2.4 canary acceptance at 19:20 CST on 2026-12-20: **accepted as canary,
PARTIAL / WAIVED — not "R-1..R-6 all PASS"**. Proven rows are PASS; rows that could not be fully
run are explicitly PARTIAL / WAIVED / NOT RUN. The dated decisions are in
`/mnt/build/lanes24/lf-evidence/acceptance-20261220/OPERATOR-DECISIONS.md`.

| Row | Signed 2026-12-20 verdict |
|---|---|
| `R-1` | PASS on proven items; **PARTIAL / WAIVED (visual + serial)**; F3 open follow-up |
| `R-2` | PASS on proven items; **PARTIAL / WAIVED (S5.2 pilot, operator clicks)**; topology move B accepted (84T broker retired; vm2 broker/relay + oracle STUN residual) |
| `R-3` | **NOT RUN (operator)** — no real DSH/work-client end-to-end transcript; approval card noted at the page is supporting only |
| `R-4` | PASS on proven items; **PARTIAL (operator visual/actions)** — 2.2.4 real 84T gate, 43 s run, joined page, remote 9VH read-only |
| `R-5` | PASS on proven items; **PARTIAL / WAIVED (scale/cold/load)** — 16-member fan-out, pure-cold and approval/observation load waived |
| `R-6` | **SIGNED (dated, with waivers/known issues)** — visual/serial waived, F3 follow-up accepted, topology/rollback residual accepted, S5.2 and R-5 scale waived |

The five operator decisions (S5.2 waiver as WAIVED not PASS; R-5 scale waiver; topology/lossy
rollback residual accepted; R-1 visual/serial + F3 follow-up; final verdict accepted as canary with
unrun items explicitly listed) stand unchanged. **Neither 2.2.14 nor this addendum converts any
row; only a new dated operator sign-off can revise the verdict.**

## 2. What v2.2.14 adds (verified 2026-12-26)

`v2.2.14` (`1880701c`, tag `v2.2.14`, release `498361205`) is a page/observation release under the
2026-12-20 accepted-canary acceptance, not a new `R-1`..`R-6` round. Its evidence is
`/mnt/build/lanes24/lf-evidence/2.2.14-release/EVIDENCE.md` + `CLOSEOUT`. What it adds to the
acceptance picture:

- **Workbench safety (read-only observation).** The AI 工作台 body is one read-only desktop
  workbench: a 320px operations sidebar, a main Run/Browser/Terminal window, an up-to-three-card
  live strip of other running tasks with bounded client-side observe tails, an execution film, a
  task Dock, 窗口总览 and follow/pin. It renders **no** pause/resume, approve/reject, approval card,
  takeover/handback, end, cancel or retry control and **no** screen/mouse/keyboard input (no CUA);
  `Esc` closes overlays or restores follow and never pauses. This is asserted by the rewritten
  workbench unit tests, the 7-leg real-browser `gate:local` (zero human-control hooks/copy/buttons
  and zero operator writes on every state) and the live verification (the hub's live workbench
  page checks assert 16 recorded markers per locale with no human-control hooks/copy and no
  operator writes; 9VH/84T report all required local-page markers, `missing=[]`).
- **Honest states and live observation.** Failure (`失败 · 退出码 N`, `含失败`, task still
  `运行中`), disconnect (frozen last-known frame/timer, no green live dot,
  `实时连接中断 · 正在重连`, recovery on reconnect) and idle are verified in the real-browser gate;
  the live verification on 2026-12-26 20:12:02–20:13:28 CST passed: hub health/panel/page 2.2.14
  with all 27 markers, idle/live workbench zh/en and the live workbench page checks; 9VH/84T local
  page 200 with all required markers, the C2 summary (`failures`/`last_tool`/`active_call`), CP936
  decode with no U+FFFD and live `runs.status` follow of a running `runs.exec`; screenshots
  recorded.
- **Local gates.** Rust workspace 4209 passed / 0 failed; page `TZ=UTC npm test` 4893 passed,
  2 expected fail; `gate:local` 7/7; static gates; live verification `LIVE_VERIFY PASS`; cleanup
  `running_after=[]` on both devices; docs closeout CI green.
- **No protocol/data change.** No MCP protocol/tool-profile change, group-state/data-layout
  migration, new dependency or DSH restart; active tokens unchanged; `GET /api/local/tasks` adds
  local-only `failures`, `last_tool`, `active_call` (MCP `task.list` unchanged).

What 2.2.14 does **not** add: no `R-1`..`R-6` row is re-run or converted; no `R-3` real-client
transcript; no rollback drill; no external pilot; no operator visual sign-off; no scale/soak. The
backend Task API, policy and pause/takeover/end routes remain for compatibility, explicit
`ask_tools` policies and rollback, but the 2.2.14 workbench offers no surface for them: a policy that still
lists `ask_tools` parked a call until timeout, F3 (upgrade probe vs a running browser engine) was
carried, plugin mutations were still in the AI full profile, and releases remain unsigned (R1/D2).
2.2.15 closes the A2 and A3 gaps and fixes F3 (§3); landing deploy is a separate manual dispatch.

## 3. What the v2.2.15 hardening release adds (closeout record)

The table was filled at the 2.2.15 closeout from the evidence root; an item is PASS only where the
named evidence shows it, not from a design statement or a screenshot alone. The scope is Phase 1
of the hardening plan; the OWNER items remain open.

| Item | What the evidence must show | Evidence expected | Status |
|---|---|---|---|
| **A1** break-glass stop outside the workbench | `POST /api/local/operator/stop` pauses all AI work, cancels in-flight calls and pending approvals, audits the stop and returns counts; `POST /api/local/operator/pause {scope:"all",paused:false}` resumes; desktop tray and application-menu **Stop AI Work** / **Resume AI Work** call the routes and report the result; `scripts/operator-stop` works on the hub (`:7737`) and a device (`:18080`) without the page; no system-wide hotkey; the workbench gains no control | Rust operator tests; Electron tray/menu tests; live CLI + page probe on the hub and one device | PASS — hub scripts/operator-stop live (stop rc 0, calls_cancelled 1, operator_paused true, run cancelled, resume rc 0, resumed call ok; revision 9->10) and 9VH/84T page-holder local stop/resume live (run cancelled, paused snapshot, AI calls refused while paused, resumed call ok); Rust operator tests and Electron tray/app-menu + operator-stop CLI tests (desktop 249 passed); no workbench control |
| **A2** approval policy honesty (no silent park) | the 2.2.14+ page declares `approval_ui=0` on its `/events` viewer; with only non-approval viewers an Ask (`ask_tools`, `browser_actions=ask|inherit`, authorization Ask) fails fast with `approval_unavailable` / cause `no_approval_surface`, zero pending rows and no 60 s wait; a legacy approval-capable `/events` viewer preserves pending/allow/deny; Access warns that such policies cannot be decided in this UI | Rust tests; page tests; live probe (ask policy → fast structured refusal, zero pending rows, zero waits); legacy approval test still passing | PASS — live A2 ask probe ok (real 2.2.15 page approval_ui=0, no approval surface, fast structured refusal, zero pending rows, no 60 s wait); legacy approval-capable /events viewer tests retained; page suite 4897 passed / 2 expected fail with DAccess warning; no workbench approval control |
| **A3** plugin mutation operator-only | `plugins.add`, `plugins.remove`, `plugins.restart` leave the AI full profile and become operator/page-only; AI profile = 38 core + 19 full (57 advertised) + 7 operator-only/internal; the page catalogue stays 64 and page plugin install still works; an AI call is refused (`-32602` / not advertised); docs updated (plugins run unsandboxed as the device user; operator installs only trusted code) | profile/token-scope/registry tests; page bridge install regression; docs diff | PASS — live AI tools/list 38 core tools and plugins.add refused -32602 with no side effect; full profile 38+19=57 by tests; plug-in mutations in neither AI profile; page 64-tool catalogue keeps them; Rust token-scope/profile/registry tests and page install regression pass; docs updated |
| **B1** `R-3` re-scoped real DSH end-to-end | see §4: real DSH client against the deployed hub/device — canonical `tools/list`, `task.begin` with a plan, terminal/files/runs calls, a ~43 s long call, live observation, `task.end`, audit rows with `client_name`/`client_version`, no 502/timeout, and an explicit no-approval call under the default policy | `R-3-20261227/` (transcript, audit JSON, screenshots/ids) | §4 R-3 status: PARTIAL (signed 2026-12-20 row NOT RUN; not claimed) |
| **D1** TZ determinism | `npm test` passes under a non-UTC system TZ and under UTC; CI's command is unchanged | non-UTC and UTC test logs | PASS — full page suite 208 files / 4897 passed + 2 expected fail under both TZ=UTC and TZ=America/Los_Angeles; test-guard pins TZ=UTC; CI command unchanged |
| **D2** Windows real-browser smoke | a headless browser loads the real 9VH/84T local page, asserts the workbench DOM and the absence of retired human-control hooks, and captures a screenshot/console result; fallback documented if the engine cannot run on the device | live-verify JSON + screenshot under the evidence root | PASS — 9VH PASS and 84T PASS (headless real browser on the local page; DOM/markers, retired-hooks absence, clean console, screenshot; evidence device-browser-215) |
| **C1** docs current/history | current truth is short and clear; prior-state stacks move to `docs/history/`; stale current-truth lines fixed; doc gates green | docs diff + gate logs | PASS — docs/history/ archive (2.2.14–2.2.0 release records + prior-state blocks), current-truth blocks shortened, stale hostless/cutover/2.2.1 lines fixed; doc-gate-map, hostless-copy, no-console, monolith ratchet and link scan exit 0 |
| **C4** release tooling and evidence retention | reusable current-state/rollout/live-verify/retention helpers under `tools/release/` with `--dry-run` and tests; an evidence retention rule/script and disk budget documented; the 2.2.15 evidence package stays under the evidence root | tool diff/tests; dry-run prune listing | PASS (Phase 1) — tools/release/current-state + prune-evidence + README with 45 tests; 2.2.15 dry-run lists only __pycache__ (38 KB) as safe prune; rollout/live-verify extraction remains Phase 2 |
| **E1** landing deploy (OWNER) | the 2.2.14/2.2.15 workbench OG card re-rendered, landing gates and fingerprint flow run, landing deployed and live hashes verified — only if approved; otherwise recorded as an OWNER item with the exact commands | landing deploy log / hashes, or an OWNER deferral note | OWNER — landing not deployed; deploy is a separate manual dispatch, the OG card is the earlier render; tree copy + landing gate updated |

**2.2.15 release and rollout facts (closeout record; matches `docs/RELEASE.md`):**

| Fact | Value |
|---|---|
| Release: source SHA, tag, GitHub release id/date, assets, source CI runs, installer run, `verify-release` result, mirror/pointer and previous, rollback target, pre-2.2.15 backup | Source `main` `515e8bfa118dd753785aff6ceac35a5e7a20def5` (tag `v2.2.15`), GitHub release `498685274` published `2026-12-26T17:45:16Z (01:45:16 CST 2026-12-27)`, 22 assets, unsigned R1/D2; source CI `51978029598` (attempt 1, all five jobs success, 16:50:20–17:12:22Z, run completed 17:12:23Z); installer `51980755738` (attempt 1, both jobs success, Linux hub/broker/relay 17:12:52–17:18:09Z and Windows installer 17:18:11–17:42:23Z, run completed 17:42:23Z, 22 assets in the draft release bundle); `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS; mirror `/installers/releases/v2.2.15/canary/`, pointer `2.2.15` (`48730d3a814941aa5f06be563e7850f910a2f78bf08fb172e3bf83e8c561eafe`, 605 bytes; previous `a2eb67618c251d40bee779290eac30db09c22d99450f264cd3f0f2375ae674b3`); rollback `2.2.14` (with 2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 retained); pre-2.2.15 hub backup `/var/backups/summrise-pre-2.2.15-20261226T174601Z`. MCP protocol unchanged; the AI tool profile changes by A3 only; no group-state, data-layout or token-format migration, no new dependency and no DSH restart. |
| Rollout: hub role/oracle forward/group 3/3; 9VH and 84T upgrade times, data/ACL preserved, `previous`, desktop/page/panel; policy preflight; post-upgrade live verification (window, result, evidence); cleanup (tasks ended, `running_after=[]`, no MCP call after cleanup); docs closeout CI | Hub on 2.2.15 `role: node`, oracle forward `100.85.163.159:34337` → `100.85.163.159:36708`, group `Local` 3/3; 9VH upgraded 2.2.14→2.2.15 (01:49:02–01:49:48 CST (Setup started 01:49:02; 2.2.15 observed 01:49:48; desktop restart + final verify 01:56:04)); 84T (01:57:57–01:58:34 CST (Setup started 01:57:57; 2.2.15 observed 01:58:34; desktop restart + final verify 01:59:17)); data/ACL preserved, desktop 5, page/panel 2.2.15, `previous=2.2.14`; A2 policy preflight and A3 plugin-mutation checks included in the live verification; live verification: LIVE_VERIFY PASS — hub 2.2.15 health/panel/page idle; A1 scripts/operator-stop stop/cancel/resume (calls_cancelled=1); A2 ask fast-fail; A3 38-tool core tools/list + plugins.add -32602; live C2 task + workbench; diagnostics; 9VH/84T state/page/C2, CP936 encoding, page-holder A1 stop/resume and live follow; D2 9VH PASS and 84T PASS; R-3/B1 separately PARTIAL; cleanup: 9VH task-4c718d6e44c83388-d13ce3-1 and 84T task-fe209fc2c119e368-29b735-1, task-fe209fc2c119e368-29b735-3 paused+completed; running_after=[] and leaked=[] on both; no MCP target call after cleanup; docs closeout CI: commit on main after the release; its CI run id/result is recorded in the evidence root (docs-ci-run.json, docs-ci-jobs.json, EVIDENCE.md). |

2.2.15 changes no acceptance-relevant contract: no group-state, data-layout, token-format or MCP
protocol-version migration; the rollback target is 2.2.14 (2.2.13 and older also
retained); and there are no new workbench features or page chrome. If the shipped 2.2.15 differs,
record the difference here and in RELEASE.md.

## 4. `R-3` re-scope and status

The 2026-12-20 `R-3` row reads: *real DSH/work client end-to-end: task call, approval
prompt/allow/deny, long call/deadline, observation/pause/takeover proof on the work box; name
normalization (dotted vs flat) verified.* Its signed verdict is **NOT RUN**.

The 2.2.14 read-only workbench renders no approval card, pause or takeover control. The old
control wording therefore cannot be satisfied through the workbench, and this addendum does **not**
claim it passed; the workbench controls are gone by design, not temporarily missing. What B1 ran
on 2.2.15 (recorded below):

- **Proven for the real client** (recorded below): the real DSH client (this DSH session's own Summrise
  MCP connection) against the deployed hub/device — canonical `tools/list` names; `task.begin`
  with a plan; terminal/files/runs calls; the ~43 s long call through the real client; live
  observation (read-only workbench); `task.end`; audit rows with `client_name`/`client_version`; no
  502 or timeout; an explicit no-approval call under the default (empty `ask_tools`) policy.
- **Covered only at the backend API level** (not UI proof): approval prompt / allow / deny on a
  legacy approval-capable `/events` viewer (old page, API-driven operator, tests); pause/resume,
  takeover/handback and end through the backend routes. Break-glass (A1) is the operator stop path
  outside the workbench. If the legacy approval flow is exercised only in tests/API, say so; do not
  write "operator clicked approve on the workbench".
- **Evidence:** `R-3-20261227/` under the 2.2.15 evidence root — transcript, audit JSON,
  screenshots/ids.

**R3_STATUS — R-3 re-scoped status (recorded 2026-12-27)**:

- **Verdict:** `PARTIAL` — the real DSH client's operations and task lifecycle passed, but audit attribution is incomplete: every audit row has `client_name: null` and `client_version: null` (stateless `/mcp/all` carries no clientInfo), audit rows have no `task_id` field and `run_id`/`session_id`/`txn_id` are null, and five `runs.exec` calls from a concurrent D2 headless-browser process using the same fleet token joined the task and cannot be separated in audit.
- **Proven for the real client:** this DSH session over `mcp-summrise` to `/mcp/all` (fleet token `local-dsh-mcp`) on 84T (2.2.15, `DESKTOP-84T3LIN`), with the 38-tool core `tools/list`: `task.begin` with a 5-step plan; `terminal.create/write/read/close` (session-11; output contained `r3-terminal-ok` and the cwd); `files.write`/`files.read` (`r3-20261227-note.txt`, 134 B, read back exactly); short `runs.exec` (1178 ms) and `runs.list`; a 44165 ms `runs.exec` observed `running` with partial output then `succeeded` (`exit_code: 0`, start+end output); `task.end` receipt `calls: 17`, `sessions: 9`, `duration_ms: 159810`, failures 0, refusals 0, approvals 0; live read-only workbench observation during the long run (headless real browser PASS, 7.03 s); no 502, timeout or refusal; the default policy (`ask_tools: []`, `browser_actions: allow`) allowed every call with no approval prompt.
- **Backend-API-only (not UI):** approval prompt/allow/deny on a legacy approval-capable `/events` viewer, pause/resume, takeover/handback and end remain backend/API and test coverage; the 2.2.14+ read-only workbench renders no approval, pause, takeover or end control. Break-glass A1 is the operator stop path outside the workbench.
- **Evidence:** `/mnt/build/lanes24/lf-evidence/2.2.15-hardening/R-3-20261227/` (`transcript.md`, `transcript.json`, `audit.json`, `audit-raw-500.json`, `task-end-receipt.json`, `tools-list-ai-core.json`, `live-84t/`); run 2026-12-27 02:25:57–02:28:37 CST; verifier Lead.
- **Re-scoped from 2.2.4:** the old R-3 approval/pause/takeover controls are not claimed in the workbench; the operator-signed 2026-12-20 R-3 row remains NOT RUN.

## 5. Break-glass and rollback evidence

**Break-glass (A1).** Break-glass lives outside the workbench: the desktop tray/application menu
**Stop AI Work** / **Resume AI Work**, the local operator routes (`POST /api/local/operator/stop`;
resume via `POST /api/local/operator/pause {scope:"all",paused:false}`), and `scripts/operator-stop`
on the hub or a device without the page. What its evidence must show is the A1 row in §3
(PASS — hub scripts/operator-stop live (stop rc 0, calls_cancelled 1, operator_paused true, run cancelled, resume rc 0, resumed call ok; revision 9->10) and 9VH/84T page-holder local stop/resume live (run cancelled, paused snapshot, AI calls refused while paused, resumed call ok); Rust operator tests and Electron tray/app-menu + operator-stop CLI tests (desktop 249 passed); no workbench control). It does not add a workbench control, and a passing A1 does not close `R-2`/`R-6`
operator items by itself.

**Rollback (D3).** Before this cycle rollback had never been drilled; the 2026-12-20 record accepted
the topology and lossy-rollback residuals. The plan's Phase 1 drill is hub-only and reversible:
rollback 2.2.15 → 2.2.14 (restore the backup drop-in/binary, retarget the oracle forward, verify
`/health`, group `Local` 3/3, page reachable), then roll forward to 2.2.15 and verify again; save
proof, timings and a device rollback runbook. A device rollback rehearsal that requires re-running
Setup is an OWNER window. No group-state, data-layout or token-format migration was made, so the
2.2.14 and 2.2.13 backups and old data still work.

**ROLLBACK_STATUS — D3 hub rollback drill (recorded 2026-12-27)**:

- **Drill:** hub 2.2.15 → 2.2.14 (the previous release; plan D3 names 2.2.14, and 2.2.13 remains retained) → 2.2.15; hub-only.
- **Result:** `PASS` — the controlled rollback and roll-forward completed and were verified at each step; this is a hub drill, not a device rollback rehearsal.
- **Proof points:** `/health` was 2.2.15 node before, 2.2.14 node after rollback, 2.2.15 node after roll-forward; group `Local` online 3/3 at each step; the page was served at each step (desktop-workbench marker present; A2 marker absent on 2.2.14 and present on 2.2.15); the oracle forward target was retargeted `100.85.163.159:36708` → `100.85.163.159:40082` (2.2.14) → `100.85.163.159:54051` (2.2.15); pre-2.2.15 hub backup used: `/var/backups/summrise-pre-2.2.15-20261226T174601Z`; the 2.2.14 drop-in `70-group-host-2.2.14.conf.used` was saved in the rollback evidence.
- **Timings:** rollback 2.2.15 → 2.2.14: 1145 ms; roll-forward 2.2.14 → 2.2.15: 1077 ms; whole drill `duration_ms: 23703`.
- **Device rollback rehearsal (9VH/84T):** not run — OWNER window (requires running an older Setup).
- **Residual:** rolling back to 2.2.14 gives up the 2.2.15 hardening changes (A1/A2/A3, F3 fix); no group-state, data-layout or token-format migration was made; 2.2.13 remains retained but was not the drill target.
- **Evidence:** `/mnt/build/lanes24/lf-evidence/2.2.15-hardening/rollback/` (`drill-facts.json`, health/panel/group/page snapshots, `oracle-target-*.txt`) and `rollback-drill.log`; drill 2026-12-27 01:46–01:47 CST; verifier Lead.

## 6. What remains PARTIAL / WAIVED / pending

**Carried unchanged from 2026-12-20** (only the operator can revise them):

- `R-1` visual/serial sign-off waived; native Windows visual/tray/serial review not run. F3 is
  fixed in 2.2.15 (D4: the Setup upgrade probe skips `chrome-profile`; the rollout no longer
  pre-stops the browser engine), so the old F3 follow-up is closed rather than carried.
- `R-2` S5.2 real pilot waived and operator click-through not run; topology residual accepted (84T's
  broker retired; the vm2 broker/relay and oracle STUN forwarder remain; S5.8 not met); lossy /
  rollback residual accepted.
- `R-4` operator visual/actions partial; `R-5` scale/cold/load waived (16-member fan-out,
  pure-cold, approval/observation load); `R-6` signed 2026-12-20 with waivers.
- Unsigned releases (R1/D2), macOS provisional smoke (E3), landing deploy as a separate manual
  dispatch (E1), legacy hub-entry code / old-mode tests / `check-no-console` allowlist retained
  (C2, Phase 2), page bundle weight (C5, Phase 2), no diagnostics bundle (D5) or soak/chaos/perf
  (D6), plugin/browser-profile trust design (A4/A5) — all still open unless the 2.2.15 closeout
  records otherwise.

**Changed in 2.2.15:**

- `R-3`: the signed 2026-12-20 row remains **NOT RUN**; the re-scoped B1 entry is recorded in §4
  (R-3 status: `PARTIAL`). The old workbench approval/pause/takeover UI evidence is not claimed
  and is not coming back (the workbench is read-only; the backend routes remain for
  compatibility/rollback).
- Approval policy: under A2 a non-empty `ask_tools` / `browser_actions=ask` on the 2.2.14+ page
  fails fast (`approval_unavailable`) instead of parking; the legacy approval-capable path remains
  for old pages/API/tests. A2 is a behavior change, not a restored approval card (PASS — live A2 ask probe ok (real 2.2.15 page approval_ui=0, no approval surface, fast structured refusal, zero pending rows, no 60 s wait); legacy approval-capable /events viewer tests retained; page suite 4897 passed / 2 expected fail with DAccess warning; no workbench approval control).
- Break-glass stops the operator need that the removed workbench pause/end controls used to serve,
  outside the workbench (PASS — hub scripts/operator-stop live (stop rc 0, calls_cancelled 1, operator_paused true, run cancelled, resume rc 0, resumed call ok; revision 9->10) and 9VH/84T page-holder local stop/resume live (run cancelled, paused snapshot, AI calls refused while paused, resumed call ok); Rust operator tests and Electron tray/app-menu + operator-stop CLI tests (desktop 249 passed); no workbench control).
- A3 moves plugin mutations to operator-only (PASS — live AI tools/list 38 core tools and plugins.add refused -32602 with no side effect; full profile 38+19=57 by tests; plug-in mutations in neither AI profile; page 64-tool catalogue keeps them; Rust token-scope/profile/registry tests and page install regression pass; docs updated).
- Rollback: the hub drill is recorded in §5 (PASS); a device rehearsal that
  re-runs Setup remains an OWNER window.

**External pilot (OWNER B4) — pending.** `docs/PILOT.md` and `scripts/pilot-report` (with its
sample test) are prepared, but **no external operator or independent machine has run the pilot**:
no pilot evidence, no one-week soak, no non-owner feedback, and no revised acceptance. The current
label therefore remains a canary / personal preview under the 2026-12-20 verdict. "Pending" is not
PASS; "waived" is not proven.

## 7. `R-1`..`R-6` mapping (delta view)

The signed 2026-12-20 verdict is in §1. This table records only what the 2.2.14/2.2.15 cycle adds
to each row; it does not convert any row.

| Row | Added by 2.2.14 / this cycle | Status after this addendum | Still open / owner |
|---|---|---|---|
| `R-1` | 2.2.14 page/live verification; 2.2.15 D2 headless real-browser DOM/absence smoke on 9VH/84T (DOM evidence, not native visual sign-off) | Signed verdict unchanged (PASS on proven items; visual/serial waived); D2 adds supporting real-browser DOM evidence: PASS — 9VH PASS and 84T PASS (headless real browser on the local page; DOM/markers, retired-hooks absence, clean console, screenshot; evidence device-browser-215) | Operator visual/serial; installer/lifecycle as before |
| `R-2` | Hostless group `Local` 3/3 on 2.2.14 and 2.2.15; no group-state/data-layout migration in 2.2.14/2.2.15; external pilot kit prepared; break-glass replaces the removed workbench stop/pause path outside the workbench (A1) | Signed verdict unchanged; S5.2 pilot waiver stands until an external pilot runs | OWNER pilot B4; operator sign-off; topology residual; operator click-through not run (no workbench controls) |
| `R-3` | 2.2.15 B1 real DSH client end-to-end, re-scoped controls (§4) | §4 R-3 status: PARTIAL; the signed 2026-12-20 `R-3` row remains NOT RUN and is not claimed | B1 run recorded; backend-only approval/pause/takeover coverage; approval UI not restored |
| `R-4` | 2.2.14 real workbench live page zh/en on the hub and local-page marker checks on 9VH/84T (read-only observation; the live workbench checks assert no human controls); no new joined-group browser run in 2.2.14/2.2.15 unless the pilot does it | Signed verdict unchanged; operator visual/actions still partial; D2 adds supporting DOM evidence: PASS — 9VH PASS and 84T PASS (headless real browser on the local page; DOM/markers, retired-hooks absence, clean console, screenshot; evidence device-browser-215) | Operator; optional pilot joined-group leg (not claimed unless run) |
| `R-5` | None in 2.2.14/2.2.15; the live verification is low-load, not scale (D6 is Phase 2) | Signed verdict unchanged; scale/cold/load still waived | Operator; Phase 2 soak/chaos/perf (D6) |
| `R-6` | No new sign-off; 2.2.15 closeout facts (§3) and this addendum; the pilot feedback form is input only | 2026-12-20 sign-off stands; only the operator can revise it; a fuller acceptance requires a new dated operator record after the external pilot/soak | Operator |

## 8. What is NOT claimed

- Not "`R-1`..`R-6` all PASS", not a full acceptance, not a stable/releasable-grade verdict: still a
  canary under the 2026-12-20 signed acceptance (unsigned R1/D2; personal preview unless the
  operator revises it).
- Not the old 2.2.4 `R-3` row converted: the signed row remains NOT RUN and the re-scoped B1 entry is
  recorded in §4 (PARTIAL). Not approval prompt/allow/deny, pause/resume,
  takeover/handback or end in the workbench (deliberately removed; backend-only/API compatibility),
  and not operator approval/pause/takeover clicks on the 2.2.14+ workbench.
- Not an external pilot, independent operator, independent machine or one-week soak (B4 pending).
- Not a device rollback drill: the hub drill 2.2.15 → 2.2.14 → 2.2.15 is recorded in §5
  (PASS); a 9VH/84T rehearsal that re-runs Setup remains an OWNER window, and the
  2.2.13/2.2.14 rollback material stays retained.
- Not new `R-1` native visual/serial sign-off, `R-4` operator visual sign-off, `R-5` scale (16-member
  fan-out, pure-cold, load) or `R-6` a11y/visual sign-off.
- Not signed releases (E2), macOS support (E3), a deployed landing beyond what E1 records
  (OWNER — landing not deployed; deploy is a separate manual dispatch, the OG card is the earlier render; tree copy + landing gate updated), diagnostics bundle (D5), soak/chaos/perf (D6), or
  plugin/browser-profile isolation (A4/A5).
- The 2.2.15 release/rollout facts are those in §3 and `docs/RELEASE.md`; `docs/RELEASE.md` wins on
  disagreement.
- Not that `ask_tools` works in the 2.2.14+ workbench: with A2 it is a fast refusal
  (`approval_unavailable`), not an approval surface (PASS — live A2 ask probe ok (real 2.2.15 page approval_ui=0, no approval surface, fast structured refusal, zero pending rows, no 60 s wait); legacy approval-capable /events viewer tests retained; page suite 4897 passed / 2 expected fail with DAccess warning; no workbench approval control); the legacy approval path is
  API/old-page only. Not that the workbench has any operator control or CUA.
- Not a new acceptance round and not a rewrite of the 2026-12-20 signed record.

## 9. Closeout record

This addendum was filled at the 2.2.15 closeout from the evidence root (`/mnt/build/lanes24/lf-evidence/2.2.15-hardening/`,
`EVIDENCE.md`, live-verification JSON/screenshots, `R-3-20261227/`, rollback log) and reconciled with
`docs/RELEASE.md`; `docs/RELEASE.md` wins on disagreement. The status cells in §3, the R-3 block in
§4 and the rollback block in §5 replace the preparation-time placeholders. No `R-1`..`R-6` row is
converted; the external pilot (B4) remains pending and the OWNER items (E1–E4, A4/A5, B4) remain
open. The draft banner and the placeholder legend were removed after the values were filled.

## Changelog

- 2026-12-27 — created as a dated addendum for the 2026-12-27 hardening cycle (B3), with the
  R-3/rollback results and the 2.2.15 facts marked as placeholders for the Lead (superseded at the
  closeout below).
- 2026-12-27 — filled at the 2.2.15 closeout from the evidence root and `closeout-values.json`;
  draft banner and placeholder legend removed.
