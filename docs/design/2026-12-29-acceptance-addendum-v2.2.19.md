# Acceptance addendum — v2.2.19 page-fix patch release (2026-12-29)

**Status:** dated addendum to the 2026-12-20 operator-signed `R-1`..`R-6` acceptance record
(`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). It does **not** rewrite that
record, convert any row, or start a new acceptance round. The signed verdict remains **accepted
canary, PARTIAL / WAIVED** (`R-3` NOT RUN on 2026-12-20). This addendum records what the v2.2.19
page-fix release ships, what it re-ran, and what remains open. Release truth is
[docs/RELEASE.md](../RELEASE.md); if this addendum and RELEASE.md disagree, RELEASE.md wins. The
prior 2.2.18 addendum is [2026-12-29-acceptance-addendum.md](2026-12-29-acceptance-addendum.md)
(not modified here).

## 1. What v2.2.19 adds

`v2.2.19` (`82a0b3d2a7a949cdd0d205c0776fc2f4d1f58bd0`) is a **page-fix patch release on 2.2.18**: protocol, topology,
group state, data layout and token format are unchanged, and the 2.2.18/2.2.17/2.2.16 rules (AI
hard contract, audit attribution, one-task page, read-only `操作显示` card, page access, E2a
internal trust, `approval_ui=0` and no human controls) stand. It ships the 2026-12-29
operator-feedback pass:

1. **Quiet task thread.** The eyebrow is `AI 任务` / `历史任务` (`AI task` / `Past task`) without
   the `· 只读` suffix; the footer `只读记录` note is removed; one read-only explanation stays (a
   remote machine keeps its stronger remote note); the Tasks foot says only
   `点一条任务回看记录。` / `Pick a task to review its record.` Bookkeeping calls `task.begin`,
   `task.update`, `task.status`, `task.end` and `task.list` no longer render as activity rows, and
   a `runs.exec` row shows its command once in `Run <command>` with no repeated `command=…` arg;
   other calls keep their args and output. The other-running indicator is a clickable button that
   selects another running task; the topbar says `1 个任务运行中` / `1 task running` when exactly
   one task is running and it is not the selected task (it keeps `AI 正在操作` / `AI is working`
   when the selected task is running). `.dh-thread` max-width moves from 900 px to 1080 px. Still
   no human controls; `approval_ui=0` stays.
2. **First-visit language follows the browser.** With no stored `summrise.locale`, a browser whose
   preferred language starts with `zh` opens the page in 中文; any other browser keeps English. A
   manual `中/EN` switch still persists and wins on reload. This affects the local page chrome only.
3. **Clear test tasks.** The Tasks column offers `清除测试任务 (N)` / `Clear test tasks (N)` when
   `N` ended release/acceptance test records exist (local machine only). It calls
   `POST /api/local/operator/tasks/clear-tests {}` (loopback + same-origin, empty object only),
   removes only ended `origin=api` test tasks (client starts `Summrise Release Probe`, title
   starts `Release`, or title is `R-3 … probe`), keeps running probes and real/operator tasks,
   keeps the task's audit rows and transactions, audits `operator.tasks_cleared` (`count`,
   `task_ids`, `kept_running`), and updates the page immediately.
4. **`summrise-ops release-cleanup` clears ended test records.** After ending matching running
   probes, it calls the same clear-tests route, matches `R-3 … probe` titles, the `Summrise
   Release Probe…` probe clients and `Release…` titles, records `cleared_tests` in its result
   document, and requires the clear to succeed for `ok`. The 2.2.19 release cleanup also clears
   the hub's ended test tasks (vm2 loopback) after verification.
5. **Release tooling and docs.** `tools/release/page-markers.json` and the versioned marker table
   are refreshed for the built page in the release commit. The 2.2.19 source edits already on
   `main` — the `### 6. Operator feedback (2026-12-29, v2.2.19)` section in
   [2026-12-28-foolproof-pages.md](2026-12-28-foolproof-pages.md), the browser-language default
   in `docs/PRODUCT.md` and `docs/ARCHITECTURE.md`, and `POST /api/local/operator/tasks/clear-tests`
   in `docs/design/2026-12-18-mcp-api.md`, `docs/CONNECT-MCP.md` and `docs/mcp-endpoint.md` — are
   preserved by this closeout.

Design record and evidence: [2026-12-28-foolproof-pages.md](2026-12-28-foolproof-pages.md) (§5 is
the 2.2.18 pass, §6 the 2.2.19 pass) and `/home/zss/lf-evidence/2.2.19-release/`.

## 2. Release facts

| Item | Value |
|---|---|
| Source | `main` `82a0b3d2a7a949cdd0d205c0776fc2f4d1f58bd0` (`82a0b3d2`), tag `v2.2.19` |
| Release | GitHub release `501955463` published `2026-12-29T06:23:30Z` (prerelease, 22 assets, E2a internal-trust signed only) |
| CI | source-SHA run `52456320811` (attempt 1, all five jobs success (05:25:38–05:45:24Z)); installer run `52458952982` (attempt 1, both jobs success (Linux 05:45:55–05:52:50Z; Windows 05:52:52–06:20:42Z; E2a sign + verify 7/7)) |
| Mirror / pointer | `/installers/releases/v2.2.19/canary/`; pointer `00e50c9fe11d849a101a8428b5d3c729a8733a5f8889f5fe2d98893cd2214272` (605 bytes; previous `bb0ffa5b05556801d657f420693db4336ba7d2cde1cc5ae6d5bf354c6c767dd6`) |
| Rollback | **`2.2.18`** (also retained: 2.2.17/2.2.16/2.2.15/2.2.14/2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4) |
| Verify | `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS |
| Hub | 2.2.19 `role: node`, group `Local` 3/3, oracle target `100.85.163.159:44810` -> `100.85.163.159:38732`; backup `/var/backups/summrise-pre-2.2.19-20261229T062355Z` |
| Rollout | 9VH: 2.2.18 -> 2.2.19, previous=2.2.18, Setup attempt 1 with live browser engine (F3; 5 procs), E2a root+payload 5/5, data 816/core 672/workspace 350 preserved, ACL/keys ok, desktop restarted; `ROLLOUT_OK`; 84T: 2.2.18 -> 2.2.19, previous=2.2.18, Setup attempt 1 with live browser engine (F3; 5 procs), E2a root+payload 5/5, data 2234/core 2085/workspace 2052 preserved, ACL/keys ok, desktop restarted; `ROLLOUT_OK` (pre-staged Setup reused over the vm2 Tailscale mirror; one transient mesh runs.exec retry during the restart) |
| D2 | D2 both PASS (9VH 19.23 s / 62 product-browser calls; 84T 30.0 s / 62 calls; screenshots, quiet thread, browser-default language, clear-test-tasks conditional, legacy overlay from 高级, no console errors) |
| R-3 2.2.19 rerun | PASS (14/14 checks; target-authoritative merge of 84T local audit after partial 1.5 s /api/group/audit fanout: rows=19, r3=19, task_rows=19, target=19, probe=0, gaps=0; standard fanout audit.json kept FAIL) (task `task-fe209fc2c119e368-fd4885-6`; evidence `/home/zss/lf-evidence/2.2.19-release/R-3-20261229`) |
| Device rollback drill | 9VH and 84T PASS: official page rollback 2.2.19 -> 2.2.18 then roll-forward with the verified 2.2.19 Setup (9VH 45.9 s, 84T 81.3 s); data/ACL/keys preserved, E2a verified; 84T rollback POST transport timeout recovered (wait_version confirmed 2.2.18), see EVIDENCE |
| Cleanup | 9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; clear-tests route cleared 9VH 9 / 84T 64 ended test records, kept_running=0, tasks_after total=0; hub loopback clear-tests cleared 6, kept_running=0, total=0; page 200 and panel 2.2.19; receiver stopped and probe token revoked; no MCP target call after cleanup |
| Live verify | LIVE_VERIFY PASS (hub 2.2.19 role node; hard contract; A1/A2/A3; 9VH/84T page+C2+CP936+A4+A1; D2 summary; group 3/3; policy member_page_destructive=false) |
| Gates | 97 test binaries, 4337 passed / 0 failed / 1 ignored (`scripts/check.sh`; `summrise-device` 2444; `summrise-ops` 95); CI `device` job 100 binaries / 4551 passed / 0 failed / 1 ignored; Windows lifecycle 2509 passed / 0 failed / 5 ignored; page typecheck; 217 files / 4982 passed, 2 expected fail, TZ=UTC; build; `build-web.sh --check`; `gate:local` 8/8 legs (local, home, states, layout, access, update, devices, en); xwin launch tests |
| Docs closeout | `the docs closeout commit on main after the release (commit id recorded in EVIDENCE.md and docs-commit.txt)` (docs CI `recorded in the evidence root (docs-ci-run.json, docs-ci-jobs.json, EVIDENCE.md)`) |
| Prior release | 2.2.18: source `54f73663a28a1c3c5153c234792cd850761c76bf`, release `501711942`, pointer `bb0ffa5b05556801d657f420693db4336ba7d2cde1cc5ae6d5bf354c6c767dd6`; evidence `/home/zss/lf-evidence/2.2.18-release/` |

Evidence root: `/home/zss/lf-evidence/2.2.19-release/`.

## 3. What the 2.2.19 reruns prove

- **Rollout and page.** 9VH: 2.2.18 -> 2.2.19, previous=2.2.18, Setup attempt 1 with live browser engine (F3; 5 procs), E2a root+payload 5/5, data 816/core 672/workspace 350 preserved, ACL/keys ok, desktop restarted; `ROLLOUT_OK`; 84T: 2.2.18 -> 2.2.19, previous=2.2.18, Setup attempt 1 with live browser engine (F3; 5 procs), E2a root+payload 5/5, data 2234/core 2085/workspace 2052 preserved, ACL/keys ok, desktop restarted; `ROLLOUT_OK` (pre-staged Setup reused over the vm2 Tailscale mirror; one transient mesh runs.exec retry during the restart). Both devices were
  upgraded from 2.2.18 to 2.2.19 through the live fleet door; backup `/var/backups/summrise-pre-2.2.19-20261229T062355Z`. The 2.2.19
  page was served with the refreshed markers and `/api/panel` reports 2.2.19; screenshots and
  timings are in `/home/zss/lf-evidence/2.2.19-release/` (including any deviation recorded in `EVIDENCE.md`). The
  live page carries the quiet task thread, browser-default first-visit language and
  `清除测试任务 (N)`.
- **D2 browser check** (on the 2.2.19 page): D2 both PASS (9VH 19.23 s / 62 product-browser calls; 84T 30.0 s / 62 calls; screenshots, quiet thread, browser-default language, clear-test-tasks conditional, legacy overlay from 高级, no console errors). The check covers the quiet task thread
  (`AI 任务`/`历史任务` without `· 只读`, no `只读记录` footer, Tasks foot, lifecycle rows hidden,
  clickable other-running indicator), first-visit language, `清除测试任务 (N)` only when ended
  test records exist, the 2.2.18 live card/drawer/legacy-overlay paths and no console errors.
- **Live verify and cleanup with clear-tests.** LIVE_VERIFY PASS (hub 2.2.19 role node; hard contract; A1/A2/A3; 9VH/84T page+C2+CP936+A4+A1; D2 summary; group 3/3; policy member_page_destructive=false). Cleanup: 9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; clear-tests route cleared 9VH 9 / 84T 64 ended test records, kept_running=0, tasks_after total=0; hub loopback clear-tests cleared 6, kept_running=0, total=0; page 200 and panel 2.2.19; receiver stopped and probe token revoked; no MCP target call after cleanup. The
  2.2.19 release cleanup also cleared the hub's ended test tasks through the vm2 loopback after
  verification and cleared ended test records on 9VH/84T; the clear matches `R-3 … probe` titles,
  `Summrise Release Probe…` clients and `Release…` titles, keeps running probes and real/operator
  tasks plus audit rows/transactions, records `cleared_tests`, and would not report `ok` if the
  clear failed. The receiver was stopped and the probe token revoked; no MCP target call was made
  after cleanup.
- **Device rollback drill.** 9VH and 84T PASS: official page rollback 2.2.19 -> 2.2.18 then roll-forward with the verified 2.2.19 Setup (9VH 45.9 s, 84T 81.3 s); data/ACL/keys preserved, E2a verified; 84T rollback POST transport timeout recovered (wait_version confirmed 2.2.18), see EVIDENCE. Expected shape: official page rollback
  2.2.19 -> 2.2.18 (post-rollback page checked with `page_markers_218.py`) then roll-forward with
  the verified 2.2.19 Setup; data/ACL/keys preserved and E2a re-verified. Any deviation is recorded
  in `/home/zss/lf-evidence/2.2.19-release/EVIDENCE.md`.
- **R-3.** PASS (14/14 checks; target-authoritative merge of 84T local audit after partial 1.5 s /api/group/audit fanout: rows=19, r3=19, task_rows=19, target=19, probe=0, gaps=0; standard fanout audit.json kept FAIL) (task `task-fe209fc2c119e368-fd4885-6`; evidence `/home/zss/lf-evidence/2.2.19-release/R-3-20261229`). The signed 2026-12-20
  `R-3` row remains NOT RUN; this addendum does not convert it. The 2.2.18 rerun is recorded in the
  prior addendum.

## 4. What remains open (unchanged)

- Acceptance remains **accepted canary, PARTIAL / WAIVED** (2026-12-20). `R-1` visual/serial,
  `R-5` scale, S5.2 pilot and B4 external pilot remain waived/pending. E2b public trust, E1
  landing deploy, E3 macOS and E4 cadence remain OWNER items and are not claimed done.
- E2a is **internal trust only**; SmartScreen may still warn on machines without the internal
  root. The E2b options memo remains `e2b-signing-options.md` (decision pending).
- Phase 3 is started, not complete: the remaining no-PowerShell residuals in
  `docs/design/2026-12-28-no-powershell-runtime.md` §9 and the installer CI PowerShell steps stay
  open.
- The separate provisional `macos smoke` workflow remains non-blocking; its 2.2.19 run
  `52456320790` on the release commit completed success (unlike the 2.2.18 runner-allocation
  cancellation), but it is not a gate, no macOS code claim is made and E3 macOS remains OWNER.
- No protocol, topology, group-state, data-layout or token-format change is part of 2.2.19; no
  approval/pause/takeover/end control is added to the page.
