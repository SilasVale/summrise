# Project hardening plan (2026-12-27)

**Status:** active working plan — Phase 1 delivered in the `v2.2.15` hardening canary; Phase 2
delivered in the `v2.2.16` single release, with its OWNER items (B4, E1–E4) still open; Phase 3
started in the `v2.2.17` patch and carried through the `v2.2.18` and `v2.2.19` page-fix patches and the `v2.2.20` task-list fix patch (not a design approval and not an acceptance record). It turns the 2026-12-27
whole-project review into a phased, verifiable program after the shipped v2.2.14 read-only
desktop workbench canary.

**Baseline (end of 2.2.14, 2026-12-26):** `v2.2.14` at `1880701c`, release `498361205`, hub/9VH/84T
on 2.2.14; acceptance from 2026-12-20 is **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN;
`R-1` visual/serial, `R-5` scale and `S5.2` pilot waived); 14 canary releases since 2.2.0 in nine
days; 4,209 Rust tests and 4,893 page tests; the embedded page is about 11 MB; the core docs are
about 5,500 lines and each release prepends another "prior state" block.

**Evidence root:** `/mnt/build/lanes24/lf-evidence/2.2.15-hardening/` (host:
`/home/zss/lf-evidence/2.2.15-hardening/`; host symlink from `/mnt/build/lanes24/lf-evidence/`).
The 2.2.14 evidence remains at `/mnt/build/lanes24/lf-evidence/2.2.14-release/`.

## Delivery status at the 2.2.15 closeout (2026-12-27)

Phase 1 was delivered in the v2.2.15 hardening canary (`515e8bfa`, release `498685274`); Phase 2
was delivered in v2.2.16 (`ea62f4e7`, release `499538954`) and Phase 3 started in v2.2.17
(`7b79afe6`, release `500453603`); B4 and E1–E4 remain OPEN. A checked box means the item's evidence is in the 2.2.15 evidence root
(`/mnt/build/lanes24/lf-evidence/2.2.15-hardening/`) or the closeout records; it is not an acceptance sign-off. The external pilot
(B4) has **not** been run. The checkboxes below are the 2.2.15 closeout state; the later 2.2.16, 2.2.17/2.2.18
, 2.2.19 and 2.2.20 closeouts are in [../RELEASE.md](../RELEASE.md), [2026-12-28-acceptance-addendum.md](2026-12-28-acceptance-addendum.md), [2026-12-29-acceptance-addendum.md](2026-12-29-acceptance-addendum.md), [2026-12-29-acceptance-addendum-v2.2.19.md](2026-12-29-acceptance-addendum-v2.2.19.md) and [2026-12-29-acceptance-addendum-v2.2.20.md](2026-12-29-acceptance-addendum-v2.2.20.md).

- [x] A1 — break-glass stop/resume outside the workbench (backend route + Electron tray/menu + `scripts/operator-stop`; live probe on the hub and a device)
- [x] A2 — approval honesty: `approval_ui=0`, fast `approval_unavailable` / `no_approval_surface`, legacy viewer keeps the flow, Access warning
- [x] A3 — plugin mutations operator-only; AI profile 38 core + 19 full = 57 advertised + 7 operator-only/internal; page catalogue 64
- [x] B1 — re-scoped `R-3` real DSH client run recorded in the [2026-12-27 addendum](2026-12-27-acceptance-addendum.md) (`PARTIAL`; the 2026-12-20 `R-3` row remains NOT RUN)
- [x] B2 — [../PILOT.md](../PILOT.md) + `scripts/pilot-report` (external pilot B4 still pending, OWNER)
- [x] B3 — [2026-12-27-acceptance-addendum.md](2026-12-27-acceptance-addendum.md) filled at closeout
- [x] C1 — current truth split from history into `docs/history/`
- [x] C4 — `tools/release/` current-state + prune-evidence helpers; full rollout/live-verify extraction stays Phase 2
- [x] D1 — page tests pin `TZ=UTC`; `npm test` passes under a non-UTC system TZ and UTC
- [x] D2 — headless real-browser smoke on the 9VH/84T local page (DOM + absence of retired controls + screenshot; 84T PASS; 9VH PASS, recorded in the live-verification evidence)
- [x] D3 — hub rollback drill 2.2.15 → `2.2.14` → 2.2.15 (`PASS`); device rehearsal is an OWNER window
- [x] D4 — F3 fixed: the Setup upgrade probe skips `chrome-profile`; the rollout no longer pre-stops the browser engine
- [ ] A4, A5 — browser-profile isolation and plugin trust/threat-model design (Phase 2)
- [ ] C2 — legacy hub-entry retirement (Phase 2)
- [ ] C5 — page weight/perf budget (Phase 2)
- [ ] D5, D6 — diagnostics bundle and soak/chaos/perf (Phase 2)
- [ ] B4 — external pilot and operator sign-off (OWNER, not run)
- [ ] E1–E4 — landing deploy, code signing, macOS decision, release cadence (OWNER; E1 at closeout: OWNER — landing not deployed; deploy is a separate manual dispatch, the OG card is the earlier render; tree copy + landing gate updated)

| Item | Phase 1 status | Evidence / note |
|---|---|---|
| A1 break-glass | Delivered | Rust operator tests, Electron tray/menu tests, live CLI + page probe; addendum `A1_STATUS`: PASS — hub scripts/operator-stop live (stop rc 0, calls_cancelled 1, operator_paused true, run cancelled, resume rc 0, resumed call ok; revision 9->10) and 9VH/84T page-holder local stop/resume live (run cancelled, paused snapshot, AI calls refused while paused, resumed call ok); Rust operator tests and Electron tray/app-menu + operator-stop CLI tests (desktop 249 passed); no workbench control |
| A2 approval honesty | Delivered | Rust/page tests + live probe; addendum `A2_STATUS`: PASS — live A2 ask probe ok (real 2.2.15 page approval_ui=0, no approval surface, fast structured refusal, zero pending rows, no 60 s wait); legacy approval-capable /events viewer tests retained; page suite 4897 passed / 2 expected fail with DAccess warning; no workbench approval control |
| A3 plugin operator-only | Delivered | profile/token-scope/registry/page tests + docs; addendum `A3_STATUS`: PASS — live AI tools/list 38 core tools and plugins.add refused -32602 with no side effect; full profile 38+19=57 by tests; plug-in mutations in neither AI profile; page 64-tool catalogue keeps them; Rust token-scope/profile/registry tests and page install regression pass; docs updated |
| B1 `R-3` re-scoped | PARTIAL | `R-3-20261227/`; §4 of the addendum |
| B2 pilot kit | Delivered | `docs/PILOT.md`, `scripts/pilot-report`; external pilot B4 pending |
| B3 acceptance addendum | Delivered | 2026-12-27 addendum, filled from the closeout values |
| C1 docs split | Delivered | `docs/history/` + living-doc fixes; doc gates green |
| C4 release tools | Delivered (Phase 1) | `tools/release/` current-state + prune-evidence; full conductor extraction is Phase 2 |
| D1 TZ | Delivered | non-UTC and UTC `npm test` logs; CI command unchanged |
| D2 Windows browser | Delivered | headless-browser DOM/screenshot evidence on 9VH/84T; addendum `D2_STATUS`: PASS — 9VH PASS and 84T PASS (headless real browser on the local page; DOM/markers, retired-hooks absence, clean console, screenshot; evidence device-browser-215) |
| D3 rollback drill | PASS (hub) | rollback log + snapshots; device rehearsal OWNER |
| D4 F3 probe | Delivered (fixed) | probe skips `chrome-profile`; rollout no longer pre-stops the browser |
| E1 landing | OWNER — landing not deployed; deploy is a separate manual dispatch, the OG card is the earlier render; tree copy + landing gate updated | OWNER; landing deploy remains a separate manual dispatch |

## 1. What this program fixes

The 2.2.14 review named six project-level gaps. This plan addresses them in two phases so the
safety and verification items reach the running machines first and the larger structural work does
not block them:

1. **Acceptance and real-user loop** — canary acceptance has stayed PARTIAL/WAIVED; R-3 is not run;
   only the hub and two operator-owned Windows machines are exercised; there are no product metrics.
2. **Safety after automation** — the workbench deliberately has no controls and `ask_tools` is
   empty by default, but the backend still has approval/pause/takeover/end routes; a non-empty ask
   policy parks a call with no approval surface; there is no break-glass stop outside the
   workbench; plugin mutations are available to full-profile AI tokens while plugins run without a
   sandbox; AI browser sessions use the device's real browser profile.
3. **Scope and legacy convergence** — legacy hub-entry/public-console code, old-mode tests and the
   `check-no-console` allowlist exemptions remain in the tree and the page bundle; several backend
   control routes have no UI; plugins, memory, group admin, browser, desktop, landing and installer
   all live on one product line; docs history is layered into current-truth documents.
4. **Reliability of the operational base** — the hostless group is three operator-owned machines;
   vm2's broker/relay and the oracle STUN forwarder remain single points (S5.8 not met); F3 makes
   every rollout stop the browser engine first; rollback has never been drilled; release scripts
   are one-off per version; evidence keeps a ~418 MB artifact zip per release while `/mnt/build`
   is full.
5. **Verification realism and observability** — the real-browser gate runs on a Linux fixture; the
   Windows live check reads HTML markers without a real browser; macOS smoke is provisional and
   cancelled; page tests depend on `TZ=UTC`; long CI and occasional timing flakes; no soak, chaos,
   scale or performance budgets; no local diagnostics bundle; group audit/activity coverage and
   `last_used` remain incomplete.
6. **Productisation** — releases are unsigned (R1/D2), landing deploy is a separate manual
   dispatch (the 2.2.14 hero/copy are in the tree but not live; the OG card is the old render), and
   macOS is neither supported nor cleanly excluded.

## 2. Rules for the program

- **No new workbench features and no new page chrome in 2.2.15.** The approved read-only desktop
  design stands. Break-glass lives outside the workbench (desktop shell, local operator API/CLI);
  the workbench still renders no pause/approval/takeover/end/cancel/retry control.
- **2.2.13 rollback remains.** No group-state, data-layout or token-format migration unless
  explicitly noted; old data and the 2.2.13 backup must still work.
- **Backend compatibility is explicit.** Routes kept for compatibility are named; where the
  read-only page cannot fulfill a legacy path, the call fails fast with a named error instead of
  parking, and a legacy approval-capable page still works.
- **Every item has a test or a recorded probe.** No item is marked done from a design statement or
  a screenshot alone.
- **External/operator decisions are OWNER items.** They are prepared and listed, never faked.

## 3. Workstreams

### A. Safety (P0)

- **A1 — Break-glass stop outside the workbench.**
  - Backend: `POST /api/local/operator/stop` (loopback + same-origin): pause all AI work, cancel
    in-flight AI calls, cancel pending approvals, audit the existing `operator.paused` row with
    `reason:"operator_stop"`, return counts;
    `POST /api/local/operator/pause {scope:"all", paused:false}` remains the resume path.
  - Desktop: tray and application-menu rows **Stop AI work** / **Resume AI work** call the local
    operator routes and report the result; no system-wide hotkey (keeps the existing desktop
    policy).
  - Local CLI: `scripts/operator-stop` works on the hub (`:7737`) and a device (`:18080`) without
    the page; documented in OPERATIONS/README.
  - Acceptance: one action stops new AI calls and cancels in-flight calls; resume restores
    service; tests in Rust + Electron; live probe on hub and one device.
- **A2 — Approval policy honesty (no silent park).**
  - The 2.2.14+ page declares it has no approval surface on its `/events` viewer connection
    (`approval_ui=0`). When only non-approval viewers are present, an Ask (policy `ask_tools`,
    `browser_actions=ask|inherit`, or an authorization Ask) fails fast with
    `approval_unavailable` and cause `no_approval_surface` — no pending approval is created and no
    60 s wait.
  - A legacy approval-capable `/events` viewer (old page, API-driven operator, tests) preserves
    the existing pending/allow/deny flow. The decision routes remain for compatibility.
  - Access page: warn that `ask_tools` / `browser_actions=ask` cannot be decided in this UI and
    that such calls fail fast; keep the policy editor functional for compatibility.
  - Acceptance: new page + ask policy → immediate structured refusal, zero pending rows, zero
    waits; legacy approval tests still pass; docs amended (PRODUCT, CONNECT-MCP, design record).
- **A3 — Plugin mutation is operator-only.**
  - Move `plugins.add`, `plugins.remove` and `plugins.restart` out of the AI full profile into the
    operator/page-only set (the page's 本机工具 plugin install still works; the 64-tool page
    catalogue is unchanged). AI full keeps `plugins.list`/`inspect`/`logs` and its other management
    tools; the AI profile becomes 38 core + 19 full (57 advertised, plus 7 operator-only/internal).
  - Update Access/PLUGINS/CONNECT-MCP docs: plugin installation runs unsandboxed code as the device
    user (SYSTEM when the service is SYSTEM); operator installs only trusted code; a full token
    cannot install a plugin over MCP after this change.
  - Acceptance: AI call to `plugins.add`/`remove`/`restart` is refused (`-32602`/not advertised);
    page bridge install regression test; token-scope and registry tests updated.
- **A4 — Browser profile isolation and plugin sandbox/signing (Phase 2 design).**
  - Decision record for an AI browser profile separated from the operator's profile (cookies/
    logins), redaction/egress rules; plugin trust model (signed allowlist or sandbox). No code
    change in 2.2.15 beyond the A3 guard.
- **A5 — Threat-model refresh.** A short 2026-12-27 threat model covering autonomous execution,
  break-glass, browser/file/network access, plugin trust, token profiles and operator boundaries
  (Phase 2 document; Phase 1 records the decisions made in A1–A3).

### B. Acceptance and pilot (P0)

- **B1 — R-3 real DSH end-to-end transcript on 2.2.15.**
  - Run from this DSH session's own Summrise MCP connection against the deployed hub/device:
    `tools/list` canonical names, `task.begin` with a plan, terminal/files/runs calls, a ~43 s
    long call through the real client, live observation, `task.end`, audit rows with
    `client_name`/`client_version`, no 502/timeout, and an explicit no-approval call under the
    default policy. Evidence under `R-3-20261227/` (`transcript`, audit JSON, screenshots/ids).
  - Re-scope the 2.2.4 R-3 approval/pause/takeover controls: 2.2.14+ deliberately renders none in
    the workbench. Record what is proven for the real client and what is covered only at the
    backend API level; do not claim the old row passed.
- **B2 — Pilot kit and metrics.**
  - `docs/PILOT.md`: operator/participant prerequisites, a 30-minute script, success metrics
    (first successful task, tool/call success, failure and disconnect recovery, upgrade result,
    operator confidence, break-glass drill), data to collect, privacy notes, stop conditions and a
    feedback form.
  - A small `scripts/pilot-report` (or documented template) that turns a run's evidence into the
    metrics; external pilot itself is an OWNER item (needs a non-owner operator and a spare
    machine).
- **B3 — Acceptance addendum.**
  - A dated 2026-12-27 addendum to the acceptance record: what 2.2.14/2.2.15 prove, what remains
    waived, R-3 status, break-glass evidence, pilot pending; no rewrite of the signed 2026-12-20
    record.
- **B4 — External pilot and operator sign-off (OWNER, Phase 2).** Recruit at least one external
  operator/independent machine, run R-3 + a one-week soak, then either sign a fuller acceptance or
  formally keep the personal-preview label.

### C. Convergence and documentation (P1)

- **C1 — Current truth vs history.**
  - Move per-release "prior state" stacks out of AGENTS.md, README.md, docs/PRODUCT.md,
    docs/OPERATIONS.md, docs/README.md, docs/CONNECT-MCP.md, docs/QUICKSTART.md, docs/RELEASE.md
    and docs/design/README.md into a history archive (`docs/history/`), leaving a short current
    state plus the latest release block and links. Fix stale current-truth lines found in the
    review (e.g. the docs index still saying hostless cutover was not executed).
  - Keep doc-gate-map and hostless-copy green; no dead links.
- **C2 — Legacy hub-entry retirement (Phase 2).** Inventory the legacy hub-entry/public-console
  code, old-mode tests, CSS and `check-no-console` exemptions; produce a removal order and a
  bundle-size estimate, then remove behind gates (page shrinks; allowlist shrinks; no runtime
  surface change).
- **C3 — Product boundaries and backend-control status.** Add an explicit "v2 non-goals" list and
  mark approval/pause/takeover/end as backend-compatibility/break-glass operations (no workbench
  UI), with the A1/A2 behavior; stop adding surfaces during the hardening window.
- **C4 — Release tooling and evidence retention.**
  - Move reusable release steps (current-state rendering, rollout/live-verify/cleanup helpers,
    evidence index/retention) into `tools/release/` with `--dry-run` and tests; keep the 2.2.15
    evidence package under the evidence root.
  - Add an evidence retention rule/script: keep JSON/logs/screenshots/reports; prune the large
    artifact zip/extracted/draft copies after verification; document the disk budget.
- **C5 — Page weight/perf measurement (Phase 2).** Record page boot/size/SSE/memory baselines and
  a budget; track the 11 MB single HTML while legacy code is retired.

### D. Reliability and verification (P1)

- **D1 — TZ determinism.** Fix the page test suite so `npm test` passes without a `TZ=UTC`
  environment (set the timezone in the Vitest config/test script or fake timers), and keep CI's
  command unchanged. Acceptance: `npm test` passes with a non-UTC system TZ and the UTC run.
- **D2 — Windows real-browser smoke.** Add a headless-browser pass against the real 9VH/84T local
  page (Chrome/headless shell already on the device) that loads the rendered page, asserts the
  workbench DOM/absence of retired controls and captures a screenshot/console result; include it
  in the 2.2.15 live verification and save the evidence. Fallback documented if the browser engine
  cannot run on the device.
- **D3 — Rollback drill (hub-only).** Controlled hub rollback to the previous release (2.2.15 →
  2.2.14; restore the saved drop-in/binary, retarget the oracle forward, verify
  `/health`, group 3/3 and page reachable), then roll forward to 2.2.15 and verify again. Save
  proof, timings and a device rollback runbook; device rollback rehearsal (9VH/84T) stays an
  OWNER window if it requires re-running Setup. The 2.2.14 and 2.2.13 rollback material stays
  retained and documented. Closeout: the hub drill is recorded (result: PASS);
  the device rehearsal was not run.
- **D4 — F3 upgrade probe (evaluate/fix; fixed in 2.2.15).** The Setup upgrade probe now skips the
  live `chrome-profile` at the data root (`device/launch/src/probe.rs`), so the rollout no longer
  pre-stops the browser engine; tests are in `device/launch/src/tests.rs`. Stopping the browser
  engine first remains a safe optional step; the 2.2.4–2.2.14 residual is recorded history.
- **D5 — Diagnostics bundle (Phase 2).** A local-only diagnostics export (versions, service/page
  health, recent audit/call tails, data/ACL status, redacted tokens) that the operator can collect
  without ad-hoc scripts.
- **D6 — Soak/chaos/performance (Phase 2).** Add repeatable probes for peer restart, network flap,
  hub restart, disk pressure, the 128-session boundary and multi-day runs; record page/SSE
  baselines against a budget; add a client compatibility matrix beyond DSH.

### E. Productisation (P2 / OWNER)

- **E1 — Landing:** redraw/re-render the OG card for the 2.2.14+ workbench, run the landing gates
  and fingerprint flow, and deploy the 2.2.14/2.2.15 tree (workflow dispatch or the documented
  local wrangler flow); verify live index/preview/OG hashes. Deploy is an operator-approved
  production change. At the 2.2.15 closeout: OWNER — landing not deployed; deploy is a separate manual dispatch, the OG card is the earlier render; tree copy + landing gate updated.
- **E2 — Code signing (OWNER):** obtain a certificate and wire the existing signing hooks so
  releases are not unsigned; SmartScreen/installer verification is a productisation gate.
- **E3 — macOS decision (OWNER):** either commit to a real macOS lifecycle or remove the
  provisional `macos smoke` noise and state Windows-only support.
- **E4 — Release cadence/channels:** define when a canary becomes a beta/stable, avoid a release
  per small follow-up where possible, and use the release tools from C4.

## 4. Phases and exit criteria

### Phase 1 — 2.2.15 hardening candidate (delivered)

Delivered: A1, A2, A3, B1 (re-scoped), B2, B3, C1, C4 (Phase-1 helpers), D1, D2, D3 (hub),
D4 (F3 fixed); E1 remained an OWNER item (see its closeout status). The full gates, the 2.2.15
canary publish, the hub/9VH/84T rollout, live verification (including the Windows browser
check and R-3) and docs closeout were run; see `docs/RELEASE.md`.

Exit criteria: all five source jobs and installer jobs green; `gate:local` 7 legs; Rust/page/
static gates; `verify-release` PASS; hub/9VH/84T on 2.2.15; R-3 transcript stored; break-glass and
no-approval probes PASS; rollback drill recorded; no leaked rollout tasks; docs closeout CI green.

### Phase 2 — structural hardening (next cycle)

C2 legacy retirement, C4 release conductor full extraction, D5 diagnostics, D6 soak/chaos/perf,
A4/A5 trust design, C5 page weight/perf, B4 external pilot/sign-off, E1–E4 operator items. Exit
criteria are set per item when Phase 1 closes.

## 5. Verification matrix

| Item | Test / probe | Evidence |
|---|---|---|
| A1 stop/resume | Rust operator tests; Electron tray/menu tests; live CLI + page probe | logs/JSON/screenshots |
| A2 no silent park | page connect → ask-policy call fails fast; legacy approval test still passes | Rust tests, page tests, live probe |
| A3 plugin operator-only | AI profile list/refusal tests; page install test; token-scope tests | Rust/page tests, docs diff |
| B1 R-3 | real DSH client task/calls/long run/audit | `R-3-20261227/` |
| B2 pilot kit | doc + script dry-run | `docs/PILOT.md`, script output |
| C1 docs | doc-gate-map, hostless-copy, links, review | docs diff, gate logs |
| D1 TZ | `npm test` under a non-UTC TZ and UTC | test logs |
| D2 Windows browser | headless browser on 9VH/84T page | live-verify JSON + screenshot |
| D3 rollback | hub 2.2.15→2.2.14→2.2.15 health/group/page | rollback log + snapshots |
| C4 retention | dry-run prune listing | script output, docs |

## 6. OWNER decisions and external blockers

- External pilot operator + independent machine (B4) — cannot be self-supplied; the kit and internal
  R-3 run were prepared in Phase 1 and the pilot itself was not run (see `docs/PILOT.md`).
- Operator acceptance sign-off changes — only the operator can revise the 2026-12-20 verdict.
- Landing deploy (E1), code-signing certificate (E2), macOS support (E3), and the Phase 2
  plugin/browser-profile product decisions (A4) — prepared here, decided by the operator.
- Any production rollback drill on 9VH/84T that requires running an older Setup is an OWNER window;
  the Phase 1 drill is hub-only and reversible.
