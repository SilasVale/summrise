# Acceptance addendum — v2.2.14 workbench and the v2.2.15 hardening candidate (2026-12-27)

**Status:** dated addendum to the 2026-12-20 operator-signed `R-1`..`R-6` acceptance record
(`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). It does **not** rewrite that
record, convert any row, or start a new acceptance round. It records what the 2.2.14 read-only
workbench release and the 2.2.15 hardening candidate add to the acceptance picture, re-scopes the
`R-3` controls the 2.2.14 workbench deliberately removed, and states what remains
PARTIAL / WAIVED / not claimed.

**Draft state — placeholders are for the Lead.** This addendum was prepared in the 2026-12-27
hardening cycle before the 2.2.15 canary was published. At preparation the B1 `R-3` run, the D3
rollback drill and the 2.2.15 release/rollout had not been recorded, and the OWNER items (external
pilot B4, landing E1, signing E2, macOS E3) were pending. Every `*_STATUS` token and the
`V215_RELEASE` / `V215_ROLLOUT` facts below are filled by the Lead from the 2.2.15 evidence root
(`/mnt/build/lanes24/lf-evidence/2.2.15-hardening/`, host `/home/zss/lf-evidence/2.2.15-hardening/`)
and `docs/RELEASE.md` at closeout. A placeholder is **not** a result and must not be read as PASS.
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

**Placeholders to fill at the 2.2.15 closeout:**

| Token | Section | Fill from |
|---|---|---|
| `R3_STATUS` | §4 | `R-3-20261227/` transcript, audit JSON, screenshots/ids (B1) |
| `ROLLBACK_STATUS` | §5 | D3 hub rollback log, snapshots and timings |
| `V215_RELEASE` | §3 | 2.2.15 closeout + RELEASE.md: source SHA/tag, release id, CI, installer, verify-release, pointer/rollback, backup |
| `V215_ROLLOUT` | §3 | 2.2.15 closeout: hub/9VH/84T rollout, live verification, cleanup, docs closeout CI |
| `A1_STATUS`, `A2_STATUS`, `A3_STATUS` | §3 | safety evidence per item (Rust/Electron/page tests, live probes) |
| `D1_STATUS`, `D2_STATUS`, `C1_STATUS`, `C4_STATUS`, `E1_STATUS` | §3 | hardening evidence per item (or an OWNER deferral note) |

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
`ask_tools` policies and rollback, but the workbench offers no surface for them: a policy that still
lists `ask_tools` parks a call until timeout (the 2.2.15 A2 item targets this; see §3). F3 (upgrade
probe vs a running browser engine) is carried; plugin mutations are still in the AI full profile
(the 2.2.15 A3 item targets this; see §3); releases remain unsigned (R1/D2); landing deploy is a
separate manual dispatch.

## 3. What the v2.2.15 hardening candidate must add (fill at closeout)

**Nothing in this table is a result at preparation.** The 2.2.15 closeout fills each `Status` cell
from the evidence root; an item is PASS only when the named evidence shows it, not from a design
statement or a screenshot alone. The planned scope is Phase 1 of the hardening plan.

| Item | What the evidence must show | Evidence expected | Status |
|---|---|---|---|
| **A1** break-glass stop outside the workbench | `POST /api/local/operator/stop` pauses all AI work, cancels in-flight calls and pending approvals, audits the stop and returns counts; `POST /api/local/operator/pause {scope:"all",paused:false}` resumes; desktop tray and application-menu **Stop AI Work** / **Resume AI Work** call the routes and report the result; `scripts/operator-stop` works on the hub (`:7737`) and a device (`:18080`) without the page; no system-wide hotkey; the workbench gains no control | Rust operator tests; Electron tray/menu tests; live CLI + page probe on the hub and one device | `A1_STATUS` |
| **A2** approval policy honesty (no silent park) | the 2.2.14+ page declares `approval_ui=0` on its `/events` viewer; with only non-approval viewers an Ask (`ask_tools`, `browser_actions=ask|inherit`, authorization Ask) fails fast with `approval_unavailable` / cause `no_approval_surface`, zero pending rows and no 60 s wait; a legacy approval-capable `/events` viewer preserves pending/allow/deny; Access warns that such policies cannot be decided in this UI | Rust tests; page tests; live probe (ask policy → fast structured refusal, zero pending rows, zero waits); legacy approval test still passing | `A2_STATUS` |
| **A3** plugin mutation operator-only | `plugins.add`, `plugins.remove`, `plugins.restart` leave the AI full profile and become operator/page-only; AI profile = 38 core + 19 full (57 advertised) + 7 operator-only/internal; the page catalogue stays 64 and page plugin install still works; an AI call is refused (`-32602` / not advertised); docs updated (plugins run unsandboxed as the device user; operator installs only trusted code) | profile/token-scope/registry tests; page bridge install regression; docs diff | `A3_STATUS` |
| **B1** `R-3` re-scoped real DSH end-to-end | see §4: real DSH client against the deployed hub/device — canonical `tools/list`, `task.begin` with a plan, terminal/files/runs calls, a ~43 s long call, live observation, `task.end`, audit rows with `client_name`/`client_version`, no 502/timeout, and an explicit no-approval call under the default policy | `R-3-20261227/` (transcript, audit JSON, screenshots/ids) | `R3_STATUS` |
| **D1** TZ determinism | `npm test` passes under a non-UTC system TZ and under UTC; CI's command is unchanged | non-UTC and UTC test logs | `D1_STATUS` |
| **D2** Windows real-browser smoke | a headless browser loads the real 9VH/84T local page, asserts the workbench DOM and the absence of retired human-control hooks, and captures a screenshot/console result; fallback documented if the engine cannot run on the device | live-verify JSON + screenshot under the evidence root | `D2_STATUS` |
| **C1** docs current/history | current truth is short and clear; prior-state stacks move to `docs/history/`; stale current-truth lines fixed; doc gates green | docs diff + gate logs | `C1_STATUS` |
| **C4** release tooling and evidence retention | reusable current-state/rollout/live-verify/retention helpers under `tools/release/` with `--dry-run` and tests; an evidence retention rule/script and disk budget documented; the 2.2.15 evidence package stays under the evidence root | tool diff/tests; dry-run prune listing | `C4_STATUS` |
| **E1** landing deploy (OWNER) | the 2.2.14/2.2.15 workbench OG card re-rendered, landing gates and fingerprint flow run, landing deployed and live hashes verified — only if approved; otherwise recorded as an OWNER item with the exact commands | landing deploy log / hashes, or an OWNER deferral note | `E1_STATUS` |

**2.2.15 release and rollout facts (fill at closeout; must match `docs/RELEASE.md`):**

| Fact | Value |
|---|---|
| Release: source SHA, tag, GitHub release id/date, assets, source CI runs, installer run, `verify-release` result, mirror/pointer and previous, rollback target, pre-2.2.15 backup | `V215_RELEASE` |
| Rollout: hub role/oracle forward/group 3/3; 9VH and 84T upgrade times, data/ACL preserved, `previous`, desktop/page/panel; policy preflight; post-upgrade live verification (window, result, evidence); cleanup (tasks ended, `running_after=[]`, no MCP call after cleanup); docs closeout CI | `V215_ROLLOUT` |

The closeout also states whether 2.2.15 changes any acceptance-relevant contract: the plan says no
group-state, data-layout or token-format migration, 2.2.13 rollback remains, and no new workbench
features or page chrome. If the shipped 2.2.15 differs, record the difference here and in
RELEASE.md.

## 4. `R-3` re-scope and status

The 2026-12-20 `R-3` row reads: *real DSH/work client end-to-end: task call, approval
prompt/allow/deny, long call/deadline, observation/pause/takeover proof on the work box; name
normalization (dotted vs flat) verified.* Its signed verdict is **NOT RUN**.

The 2.2.14 read-only workbench renders no approval card, pause or takeover control. The old
control wording therefore cannot be satisfied through the workbench, and this addendum does **not**
claim it passed; the workbench controls are gone by design, not temporarily missing. What B1 runs
on 2.2.15 (to be recorded in `R3_STATUS`):

- **Proven for the real client** (planned): the real DSH client (this DSH session's own Summrise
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

**R3_STATUS** — fill from `R-3-20261227/` at the 2.2.15 closeout:

- Verdict: `PASS` / `PARTIAL` / `NOT RUN` (a PARTIAL row must name the missing item; if B1 was not
  run, record `NOT RUN` and keep `R-3` NOT RUN — never a partial PASS)
- Proven for the real client: …
- Backend-API-only (not UI): …
- Evidence: `<path>`; date/time; verifier (Lead)
- Re-scoped from 2.2.4: approval/pause/takeover controls are not claimed in the workbench

## 5. Break-glass and rollback evidence

**Break-glass (A1).** Break-glass lives outside the workbench: the desktop tray/application menu
**Stop AI Work** / **Resume AI Work**, the local operator routes (`POST /api/local/operator/stop`;
resume via `POST /api/local/operator/pause {scope:"all",paused:false}`), and `scripts/operator-stop`
on the hub or a device without the page. What its evidence must show is the A1 row in §3
(`A1_STATUS`). It does not add a workbench control, and a passing A1 does not close `R-2`/`R-6`
operator items by itself.

**Rollback (D3).** Before this cycle rollback had never been drilled; the 2026-12-20 record accepted
the topology and lossy-rollback residuals. The plan's Phase 1 drill is hub-only and reversible:
rollback 2.2.15 → 2.2.13 (restore the backup drop-in/binary, retarget the oracle forward, verify
`/health`, group `Local` 3/3, page reachable), then roll forward to 2.2.15 and verify again; save
proof, timings and a device rollback runbook. A device rollback rehearsal that requires re-running
Setup is an OWNER window. No group-state, data-layout or token-format migration is planned, so the
2.2.13 backup and old data must still work.

**ROLLBACK_STATUS** — fill from the D3 evidence at the 2.2.15 closeout:

- Drill: hub 2.2.15 → 2.2.13 → 2.2.15
- Result: `PASS` / `PARTIAL` / `NOT RUN` (if not run, rollback remains undrilled and the residual
  stays open; a pilot readiness check is not a drill)
- Proof points: `/health` version at each step; group `Local` 3/3; page reachable; oracle forward
  retargeted and restored; backup used (path)
- Timings: rollback → 2.2.13: …; roll-forward → 2.2.15: …
- Device rollback rehearsal (9VH/84T): not run / OWNER window (requires Setup) — state which
- Residual: … (e.g. rolling back to 2.2.13 gives up 2.2.15 behavior; no data migration)
- Evidence: `<path>`; date/time; verifier (Lead)

## 6. What remains PARTIAL / WAIVED / pending

**Carried unchanged from 2026-12-20** (only the operator can revise them):

- `R-1` visual/serial sign-off waived; native Windows visual/tray/serial review not run; F3 open
  follow-up (rollouts stop the browser engine first; D4 is Phase 2 unless the closeout says
  otherwise).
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

**Changed or newly targeted in this cycle:**

- `R-3`: still **NOT RUN** on 2026-12-20; 2.2.15 B1 targets it with the re-scoped controls above.
  Its status is `R3_STATUS`; the old workbench approval/pause/takeover UI evidence is not claimed
  and is not coming back (the workbench is read-only; the backend routes remain for
  compatibility/rollback).
- Approval policy: under A2 a non-empty `ask_tools` / `browser_actions=ask` on the 2.2.14+ page
  fails fast (`approval_unavailable`) instead of parking; the legacy approval-capable path remains
  for old pages/API/tests. A2 is a behavior change, not a restored approval card (`A2_STATUS`).
- Break-glass stops the operator need that the removed workbench pause/end controls used to serve,
  outside the workbench (`A1_STATUS`).
- A3 moves plugin mutations to operator-only (`A3_STATUS`).
- Rollback transitions from never drilled to the D3 hub drill (`ROLLBACK_STATUS`).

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
| `R-1` | 2.2.14 page/live verification; 2.2.15 D2 headless real-browser DOM/absence smoke on 9VH/84T (DOM evidence, not native visual sign-off) | Signed verdict unchanged (PASS on proven items; visual/serial waived); `D2_STATUS` may add supporting real-browser evidence | Operator visual/serial; F3 follow-up (D4); installer/lifecycle as before |
| `R-2` | Hostless group `Local` 3/3 on 2.2.14; no group-state/data-layout migration in 2.2.14/2.2.15; external pilot kit prepared; break-glass replaces the removed workbench stop/pause path outside the workbench (A1) | Signed verdict unchanged; S5.2 pilot waiver stands until an external pilot runs | OWNER pilot B4; operator sign-off; topology residual; operator click-through not run (no workbench controls) |
| `R-3` | 2.2.15 B1 real DSH client end-to-end, re-scoped controls (§4) | `R3_STATUS` (placeholder; NOT RUN at 2026-12-20; do not claim the old row) | Lead B1 run; backend-only approval/pause/takeover coverage; approval UI not restored |
| `R-4` | 2.2.14 real workbench live page zh/en on the hub and local-page marker checks on 9VH/84T (read-only observation; the live workbench checks assert no human controls); no new joined-group browser run in 2.2.14/2.2.15 unless the pilot does it | Signed verdict unchanged; operator visual/actions still partial; `D2_STATUS` adds supporting DOM evidence | Operator; optional pilot joined-group leg (not claimed unless run) |
| `R-5` | None in 2.2.14/2.2.15; the live verification is low-load, not scale (D6 is Phase 2) | Signed verdict unchanged; scale/cold/load still waived | Operator; Phase 2 soak/chaos/perf (D6) |
| `R-6` | No new sign-off; 2.2.15 closeout facts (`V215_RELEASE`, `V215_ROLLOUT`); the pilot feedback form is input only | 2026-12-20 sign-off stands; only the operator can revise it; a fuller acceptance requires a new dated operator record after the external pilot/soak | Operator |

## 8. What is NOT claimed

- Not "`R-1`..`R-6` all PASS", not a full acceptance, not a stable/releasable-grade verdict: still a
  canary under the 2026-12-20 signed acceptance (unsigned R1/D2; personal preview unless the
  operator revises it).
- Not `R-3` passed — until `R3_STATUS` is filled from `R-3-20261227/`, `R-3` is NOT RUN. Not approval
  prompt/allow/deny, pause/resume, takeover/handback or end in the workbench (deliberately removed;
  backend-only/API compatibility), and not operator approval/pause/takeover clicks on the 2.2.14+
  workbench.
- Not an external pilot, independent operator, independent machine or one-week soak (B4 pending).
- Not a rollback drill — until `ROLLBACK_STATUS` is filled from the D3 evidence, rollback is
  undrilled; not a device rollback rehearsal (OWNER window if Setup must be re-run).
- Not new `R-1` native visual/serial sign-off, `R-4` operator visual sign-off, `R-5` scale (16-member
  fan-out, pure-cold, load) or `R-6` a11y/visual sign-off.
- Not signed releases (E2), macOS support (E3), a deployed landing (E1 unless `E1_STATUS` says so),
  diagnostics bundle (D5), soak/chaos/perf (D6), or plugin/browser-profile isolation (A4/A5).
- Not 2.2.15 release, rollout or live-verification facts until `V215_RELEASE` / `V215_ROLLOUT` are
  filled and agree with `docs/RELEASE.md`.
- Not that `ask_tools` works in the 2.2.14+ workbench: with A2 it is a fast refusal
  (`approval_unavailable`), not an approval surface (`A2_STATUS`); the legacy approval path is
  API/old-page only. Not that the workbench has any operator control or CUA.
- Not a new acceptance round and not a rewrite of the 2026-12-20 signed record.

## 9. Closeout checklist for the Lead

- [ ] Replace every token in this file from the 2.2.15 evidence root and closeout:
  `R3_STATUS`, `ROLLBACK_STATUS`, `V215_RELEASE`, `V215_ROLLOUT`, `A1_STATUS`, `A2_STATUS`,
  `A3_STATUS`, `D1_STATUS`, `D2_STATUS`, `C1_STATUS`, `C4_STATUS`, `E1_STATUS` (the legend table
  and the fill instructions keep the token names; the result cells must not).
- [ ] Reconcile every 2.2.15 fact with `docs/RELEASE.md` and the 2.2.15 evidence index; RELEASE.md
  wins on disagreement.
- [ ] Do not convert any `R-1`..`R-6` row; record only what the named evidence shows. If B1 was not
  run, keep `R-3` NOT RUN; if D3 was not run, keep rollback undrilled.
- [ ] Record the external pilot as pending (OWNER B4) unless it actually ran; if a pilot run exists,
  cite its evidence path, the operator's confidence reading and any stop condition, and keep the
  operator's sign-off separate from the pilot report.
- [ ] Add index links for `docs/PILOT.md` and this addendum in `docs/README.md` and
  `docs/design/README.md` in the docs/closeout pass (prepared here; existing docs were not edited
  in this lane).
- [ ] Add the B2 test (`python3 scripts/test-pilot-report.py`) to CI / `scripts/check.sh` if the
  Lead wants it gated; the kit's verification is currently the doc + `scripts/pilot-report
  --sample` dry-run + the test run.
- [ ] Remove the "Draft state" banner and mark this addendum final only after the tokens above are
  filled and the exit criteria of the hardening plan are met.

## Changelog

- 2026-12-27 — created as a dated addendum for the 2026-12-27 hardening cycle (B3), with
  `R3_STATUS`, `ROLLBACK_STATUS` and the 2.2.15 facts marked as placeholders for the Lead.
