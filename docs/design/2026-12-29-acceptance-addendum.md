# Acceptance addendum — v2.2.18 page-fix patch release (2026-12-29)

**Status:** dated addendum to the 2026-12-20 operator-signed `R-1`..`R-6` acceptance record
(`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). It does **not** rewrite that
record, convert any row, or start a new acceptance round. The signed verdict remains **accepted
canary, PARTIAL / WAIVED** (`R-3` NOT RUN on 2026-12-20). This addendum records what the v2.2.18
page-fix release ships, what it re-ran, and what remains open. Release truth is
[docs/RELEASE.md](../RELEASE.md); if this addendum and RELEASE.md disagree, RELEASE.md wins.

## 1. What v2.2.18 adds

`v2.2.18` (`54f73663a28a1c3c5153c234792cd850761c76bf`) is a **page-fix patch release on 2.2.17**: protocol, topology,
group state, data layout and token format are unchanged, and the 2.2.17/2.2.16 rules (AI hard
contract, audit attribution, one-task page, page access, E2a internal trust, isolation) stand.
It ships the 2026-12-28 foolproof-pages pass and the 2026-12-29 operator-feedback pass:

1. **操作显示 inside the running task.** A read-only card shows what the AI is doing now, the
   current plan step, an honest `实时`/`已暂停`/`已断开`/`正在重连`/`正在连接`/`暂不可用`/`已结束`/
   `等待中` badge, and the newest real observe frame (browser picture or the last 10 lines of
   terminal/run output), with one `放大` control. The expanded dialog has `画面/终端/命令` tabs
   only when the task has several kinds of frames, closes on Esc/backdrop and returns focus, and
   renders no pause/approval/takeover/end control. The paused/disconnected states keep the last
   frame with the honest badge.
2. **Chinese 本机工具 drawer.** Tabs `终端/文件/运行/屏幕` and the legacy Terminal/Files/Runs/
   Screen pages are Chinese in 中文; the English default is unchanged. The terminal button
   padding regression was fixed.
3. **Plain-Chinese activity refusals and error mapping.** Known refusal/error codes render as
   Chinese labels; unknown codes are not leaked. The same-version rollback state offers no
   restore, the group member/info copy drops raw machine IDs and shows `令牌世代 N`, and pending
   copy is clearer.
4. **Release tooling.** `tools/release/page-markers.json` is refreshed (42 table keys / 39
   required) with a reconciled `dist/index.html`; `summrise-ops release-cleanup` ends any explicit
   `Release…` probe task regardless of version; the 390 legacy debug-view overflow is fixed.

Design record and page evidence: [2026-12-28-foolproof-pages.md](2026-12-28-foolproof-pages.md)
(§5 is the 2026-12-29 amendment) and `/home/zss/lf-evidence/foolproof-pages-20261228/`.

## 2. Release facts

| Item | Value |
|---|---|
| Source | `main` `54f73663a28a1c3c5153c234792cd850761c76bf` (`54f73663`), tag `v2.2.18` |
| Release | GitHub release `501711942` published `2026-12-29T01:29:31Z` (prerelease, 22 assets, E2a internal-trust signed only) |
| CI | source-SHA run `52418789040` (attempt 1, all five jobs success (00:40:24–01:00:23Z)); installer run `52421568009` (attempt 1, both jobs success (Linux 01:01:03–01:07:47Z; Windows 01:07:49–01:25:57Z; E2a sign + verify 7/7)) |
| Mirror / pointer | `/installers/releases/v2.2.18/canary/`; pointer `bb0ffa5b05556801d657f420693db4336ba7d2cde1cc5ae6d5bf354c6c767dd6` (605 bytes; previous `548c149121ea7d90072dd998b60012b75ae8d43d8743db35cf5a1d1ac8097b4f`) |
| Rollback | **`2.2.17`** (also retained: 2.2.16/2.2.15/2.2.14/2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4) |
| Verify | `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS |
| Hub | 2.2.18 `role: node`, group `Local` 3/3, oracle target `100.85.163.159:51698` -> `100.85.163.159:44810`; backup `/var/backups/summrise-pre-2.2.18-20261229T012950Z` |
| Rollout | 9VH: 2.2.17 -> 2.2.18, previous=2.2.17, Setup attempt 1 with live browser engine (F3; 5 procs), E2a root+payload 5/5, data 768/core 672/workspace 350 preserved, ACL/keys ok, desktop restarted; `ROLLOUT_OK`; 84T: 2.2.17 -> 2.2.18, previous=2.2.17, Setup attempt 1 with live browser engine (F3; 5 procs), E2a root+payload 5/5, data 2341/core 2240/workspace 2208 preserved, ACL/keys ok, desktop restarted; `ROLLOUT_OK` (pre-staged Setup reused) |
| D2 | D2 both PASS (9VH 19.4 s / 59 product-browser calls; 84T 26.6 s / 59 calls; screenshots, in-task live card, legacy overlay from 高级, no console errors) |
| R-3 2.2.18 rerun | PASS (14/14 checks; standard /api/group/audit fanout complete this run: rows=37, r3=20, task_rows=19, target=19, probe=16, gaps=0) (task `task-fe209fc2c119e368-1abfd4-12`; evidence `/home/zss/lf-evidence/2.2.18-release/R-3-20261229`) |
| Device rollback drill | 9VH and 84T PASS: official page rollback 2.2.18 -> 2.2.17 then roll-forward with the verified 2.2.18 Setup (9VH 40.7 s, 84T 81.3 s); data/ACL/keys preserved, E2a verified; 84T re-run once after the startup auto-update race (see EVIDENCE) |
| Cleanup | 9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; page 200 and panel 2.2.18; receiver stopped and probe token revoked; no MCP target call after cleanup |
| Live verify | LIVE_VERIFY PASS (hub 2.2.18 role node; hard contract; A1/A2/A3; 9VH/84T page+C2+CP936+A4+A1; D2 summary; group 3/3; policy member_page_destructive=false) |
| Gates | 97 test binaries, 4335 passed / 0 failed / 1 ignored (`scripts/check.sh`; `summrise-device` 2442; `summrise-ops` 95); CI `device` job 100 binaries / 4549 passed; Windows lifecycle 2507 passed; page typecheck; 215 files / 4965 passed, 2 expected fail, TZ=UTC; build; `build-web.sh --check`; `gate:local` 8/8 legs (local, home, states, layout, access, update, devices, en); xwin launch tests |
| Docs closeout | `the docs closeout commit on main after the release (commit id recorded in EVIDENCE.md §13)` (docs CI `recorded in the evidence root (docs-ci-run.json, docs-ci-jobs.json, EVIDENCE.md §13)`) |

Evidence root: `/home/zss/lf-evidence/2.2.18-release/`.

## 3. What the 2.2.18 reruns prove

- **Rollout and page.** 9VH and 84T upgraded from 2.2.17 to 2.2.18 through the live fleet door;
  data, ACLs, keys, workspace and the 2.2.17 rollback version were preserved; the 2.2.18 Setup
  was E2a-verified; the 2.2.18 page served with the refreshed markers; `/api/panel` reports 2.2.18.
  **84T deviation (recorded):** 84T's startup update check auto-applied 2.2.18 at 09:30:42 after
  the pointer moved and before the explicit rollout began. To keep the pre-state, F3 (live-engine
  Setup attempt 1) and E2a proofs, 84T was rolled back to 2.2.17 (page rollback action) and then
  upgraded by the planned rollout using the pre-staged, SHA-pinned, E2a-verified Setup (attempt 1
  with live engine; data/ACL preserved). The staging download itself completed in about two
  minutes from the vm2 Tailscale mirror.
- **D2 browser check** (migrated to the 2.2.18 page): home live card, expanded `操作显示` dialog,
  Chinese 本机工具 drawer, settings tabs, advanced legacy debug view (opened through 高级), no
  horizontal overflow, no console errors, no human controls.
- **Live verify and cleanup.** The release probe token (separate from the DSH token) and live
  checks ran; cleanup left both devices with `running_before=[]`, `ended=[]`,
  `running_after=[]`, `leaked=[]`, `preexisting=[]`; the page answered 200 and the panel reported
  2.2.18; the receiver was stopped and the probe token revoked; no MCP target call was made after
  revocation.
- **Live-verify helper fix.** The first live-verify attempt failed only in the evidence helper:
  `live_page_check_218.mjs` (not product code) still asserted the old idle markers and did not
  know the 2.2.18 home CTA `data-lf-home-connect`, so its idle check reported `连接 AI entry
  missing` although the page rendered the CTA. The helper was corrected to include the new marker,
  its idle check passed, and the full rerun passed (`LIVE_VERIFY PASS`; `live-verify.log`, first
  attempt kept as `live-verify-attempt1.log`).
- **Device rollback drill.** 9VH and 84T rolled 2.2.18 -> 2.2.17 through the official page
  action and rolled forward to 2.2.18 with the verified Setup; data/ACL/keys were preserved and
  E2a was re-verified (9VH roll-forward 40.7 s; 84T 81.3 s). 84T's first drill attempt raced with
  the post-rollback startup update check, which auto-applied 2.2.18 before the Setup roll-forward;
  the drill was re-run inside the 10-minute check-spacing window so the service start skipped the
  check and the Setup roll-forward passed. Both attempts are kept in the evidence root.
- **R-3.** The 2.2.18 rerun used the DSH headless `r3` profile with a separate task; the standard
  `/api/group/audit` fanout was complete this run (no target-authoritative fallback needed), 14/14
  checks passed, and the result is recorded above. The signed 2026-12-20 `R-3` row remains NOT
  RUN; this addendum does not convert it.

## 4. What remains open (unchanged)

- Acceptance remains **accepted canary, PARTIAL / WAIVED** (2026-12-20). `R-1` visual/serial,
  `R-5` scale, S5.2 pilot and B4 external pilot remain waived/pending. E2b public trust, E1
  landing deploy, E3 macOS and E4 cadence remain OWNER items and are not claimed done.
- E2a is **internal trust only**; SmartScreen may still warn on machines without the internal
  root. The E2b options memo remains `e2b-signing-options.md` (decision pending).
- Phase 3 is started, not complete: the remaining no-PowerShell residuals in
  `docs/design/2026-12-28-no-powershell-runtime.md` §9 and the installer CI PowerShell steps
  stay open.
- The separate provisional `macos smoke` run on the release commit was cancelled at 15 minutes
  (macOS runner allocation/cancellation, the condition `macos-smoke.yml` isolates so it cannot
  block a release). It is not a gate; no macOS claim is made and E3 macOS remains OWNER.
- No protocol, topology, group-state, data-layout or token-format change is part of 2.2.18; no
  approval/pause/takeover/end control is added to the page.
