# Acceptance addendum — v2.2.20 task-list ghost-fix patch release (2026-12-29)

**Status:** dated addendum to the 2026-12-20 operator-signed `R-1`..`R-6` acceptance record
(`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). It does **not** rewrite that
record, convert any row, or start a new acceptance round. The signed verdict remains **accepted
canary, PARTIAL / WAIVED** (`R-3` NOT RUN on 2026-12-20). This addendum records what the v2.2.20
task-list ghost-fix release ships, what it re-ran, and what remains open. Release truth is
[docs/RELEASE.md](../RELEASE.md); if this addendum and RELEASE.md disagree, RELEASE.md wins. The
prior 2.2.19 addendum is
[2026-12-29-acceptance-addendum-v2.2.19.md](2026-12-29-acceptance-addendum-v2.2.19.md) (not
modified here).

## 1. What v2.2.20 adds

`v2.2.20` (`475c0616743e1a9309a28ef7f95868ab0f056c5a`) is a **task-list ghost-fix patch release on 2.2.19**: protocol,
topology, group state, data layout, token format and page layout are unchanged, and the
2.2.19/2.2.18/2.2.17/2.2.16 rules (AI hard contract, audit attribution, one-task page, quiet task
thread, browser-following language, `清除测试任务 (N)`, read-only `操作显示` card, page access,
E2a internal trust, `approval_ui=0` and no human controls) stand. It fixes one operator-visible
defect:

1. **Ghost task rows after a clear.** The local `/events` stream opens with a bounded replay of
   the newest 64 journal rows (the activity rail's history). The page's AI reducer rebuilt tasks
   from replayed `task.started`/`task.ended` rows, while `GET /api/local/tasks` only merged into
   state, so a test task that `clear-tests` (or a service restart) had removed could return as a
   row; clicking it read `/api/local/tasks/:id`, got `404 task_unknown`, and 2.2.19's 404 handling
   dropped just that row — so each click removed one ghost. Switching machines does not create
   tasks; it only reloads/reconnects the stream.
2. **The fix.**
   - Rust marks opening-tail rows as replay (`FollowItem::Replay`) and writes `"replay": true` on
     the `device` frame wrapper for those rows only; live rows carry no flag.
   - The page passes the flag through `liveActivity.ts`; `localFeed.ts` ignores replayed rows for
     AI task/call state while the activity rail still draws them as history.
   - The page applies the live `operator.tasks_cleared` journal event by removing its `task_ids`.
   - `listTasks` reads `GET /api/local/tasks?limit=64`; `aiReconcileTaskList` reconciles each
     authoritative read: rows absent from the list are dropped unless a live event added them
     after the read began or they are the selected task, and newer event rows win over older read
     rows.
   - No task storage, clear-tests semantics, route shape, page layout or marker changes; the
     2.2.20 page-marker table keeps the 2.2.19 hooks (44 keys / 41 required) with the version field
     set to 2.2.20.
3. **Tests.** Rust frame/tail tests assert opening-tail rows carry `replay` and live rows do not;
   page tests cover replay being ignored for AI state, `operator.tasks_cleared`, task-list
   reconciliation and the `limit=64` read (`localFeed.test.ts`, `localAiModel.test.ts`,
   `operatorApi.test.ts`, `LocalApp.test.tsx`).

Design record and evidence:
[2026-12-28-foolproof-pages.md](2026-12-28-foolproof-pages.md) (§6 is the 2.2.19 pass, §7 the
2.2.20 task-list fix) and `/home/zss/lf-evidence/2.2.20-release/`.

## 2. Release facts

| Item | Value |
|---|---|
| Source | `main` `475c0616743e1a9309a28ef7f95868ab0f056c5a` (`475c0616`), tag `v2.2.20` |
| Release | GitHub release `502181504` published `2026-12-29T10:02:00Z` (prerelease, 22 assets, E2a internal-trust signed only) |
| CI | source-SHA run `52484220214` (attempt 1, all five jobs success (08:44:01–09:08:14Z)); installer run `52488078066` (attempt 2, both jobs success (Linux 09:08:51–09:14:16Z from attempt 1; Windows 09:39:56–09:58:46Z after attempt 1 failed the uninstall-service timing check; E2a sign + verify 7/7)) |
| Mirror / pointer | `/installers/releases/v2.2.20/canary/`; pointer `8e3d70913d79897602b8848217e5826ef33ec8feab459de4ca81c7799e058d03` (605 bytes; previous `00e50c9fe11d849a101a8428b5d3c729a8733a5f8889f5fe2d98893cd2214272`) |
| Rollback | **`2.2.19`** (also retained: 2.2.18/2.2.17/2.2.16/2.2.15/2.2.14/2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4) |
| Verify | `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS |
| Hub | 2.2.20 `role: node`, group `Local` 3/3, oracle target `100.85.163.159:38732` -> `100.85.163.159:48477`; backup `/var/backups/summrise-pre-2.2.20-20261229T100232Z` |
| Rollout | 9VH: 2.2.19 -> 2.2.20, previous=2.2.19, Setup attempt 1 with live browser engine (F3; 5 procs), E2a root+payload 5/5, data 816/core 672/workspace 350 preserved, ACL/keys ok, desktop restarted; ROLLOUT_OK; 84T: already 2.2.20 at the rollout driver pre-state check (device update.applied 2.2.19 -> 2.2.20 at 10:06:43Z after Setup was pre-staged over the vm2 Tailscale mirror with matching SHA-256; driver refused the unexpected pre-state; no ROLLOUT_OK claimed); post-upgrade inspect data 2289/core 2086/workspace 2053 preserved, ACL/keys ok, page 200 all 44 markers, previous=2.2.19, desktop 5 procs, E2a payload 5/5 PASS, native repair ok; the later 2.2.20 rollback drill on 84T passed (2.2.20 -> 2.2.19 -> 2.2.20), see EVIDENCE |
| D2 | D2 both PASS (9VH 19.18 s / 62 product-browser calls; 84T 30.36 s / 62 calls; screenshots, quiet thread, browser-default language, clear-test-tasks conditional, legacy overlay from 高级, no console errors) |
| R-3 2.2.20 rerun | PASS (14/14 checks; standard /api/group/audit fanout complete this run: rows=24, r3=21, task_rows=20, target=20, probe=0, gaps=0) (task `task-fe209fc2c119e368-0e9b52-31`; evidence `/home/zss/lf-evidence/2.2.20-release/R-3-20261229`) |
| Device rollback drill | 9VH and 84T PASS: official page rollback 2.2.20 -> 2.2.19 then roll-forward with the verified 2.2.20 Setup (9VH 52.1 s, 84T 39.1 s); data/ACL/keys preserved, E2a verified; both rollback POSTs returned a transport error (WinHttpReceiveResponse 0x80072EFE on 9VH, 0x80072EE2 on 84T) while wait_version confirmed 2.2.19; 84T drill ran after the unrelated real work task expired by idle timeout; see EVIDENCE |
| Cleanup | 9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; clear-tests route cleared 9VH 9 / 84T 9 ended test records, kept_running=0, tasks_after total=0; hub loopback clear-tests cleared 6, kept_running=0; page 200 and panel 2.2.20; receiver stopped and probe token revoked (API revoked=True, local file missing); no MCP target call after cleanup; the unrelated real work task (`work.saisi.online`) expired by the 30-minute idle rule before the drill and was not cleared (see EVIDENCE) |
| Live verify | LIVE_VERIFY PASS (hub 2.2.20 role node; hard contract; A1/A2/A3; 9VH/84T page+C2+CP936+A4+A1; D2 summary; group 3/3; policy member_page_destructive=false) |
| Gates | 97 test binaries, 4338 passed / 0 failed / 1 ignored (`scripts/check.sh`; `summrise-device` 2445; `summrise-ops` 95); CI `device` job 100 binaries / 4552 passed / 0 failed / 1 ignored; Windows lifecycle 2510 passed / 0 failed / 5 ignored; page typecheck; 217 files / 4986 passed, 2 expected fail, TZ=UTC; build; `build-web.sh --check`; `gate:local` 8/8 legs (local, home, states, layout, access, update, devices, en); xwin launch tests |
| Docs closeout | `the docs closeout commit on main after the release (commit id recorded in EVIDENCE.md and docs-commit.txt)` (docs CI `recorded in the evidence root (docs-ci-run.json, docs-ci-jobs.json, EVIDENCE.md)`) |
| Prior release | 2.2.19: source `82a0b3d2a7a949cdd0d205c0776fc2f4d1f58bd0`, release `501955463`, pointer `00e50c9fe11d849a101a8428b5d3c729a8733a5f8889f5fe2d98893cd2214272`; evidence `/home/zss/lf-evidence/2.2.19-release/` |

Evidence root: `/home/zss/lf-evidence/2.2.20-release/`.

## 3. What the 2.2.20 reruns prove

- **Rollout and page.** 9VH: 2.2.19 -> 2.2.20, previous=2.2.19, Setup attempt 1 with live browser engine (F3; 5 procs), E2a root+payload 5/5, data 816/core 672/workspace 350 preserved, ACL/keys ok, desktop restarted; ROLLOUT_OK; 84T: already 2.2.20 at the rollout driver pre-state check (device update.applied 2.2.19 -> 2.2.20 at 10:06:43Z after Setup was pre-staged over the vm2 Tailscale mirror with matching SHA-256; driver refused the unexpected pre-state; no ROLLOUT_OK claimed); post-upgrade inspect data 2289/core 2086/workspace 2053 preserved, ACL/keys ok, page 200 all 44 markers, previous=2.2.19, desktop 5 procs, E2a payload 5/5 PASS, native repair ok; the later 2.2.20 rollback drill on 84T passed (2.2.20 -> 2.2.19 -> 2.2.20), see EVIDENCE. Both devices were
  upgraded from 2.2.19 to 2.2.20 (9VH through the live fleet rollout driver; 84T auto-applied
  after the verified Setup was pre-staged over the vm2 Tailscale mirror and before the driver's
  pre-state check — see EVIDENCE); backup `/var/backups/summrise-pre-2.2.20-20261229T100232Z`. The 2.2.20
  page was served with the unchanged markers and `/api/panel` reports 2.2.20; screenshots and
  timings are in `/home/zss/lf-evidence/2.2.20-release/` (including any deviation recorded in `EVIDENCE.md`).
- **D2 browser check** (on the 2.2.20 page): D2 both PASS (9VH 19.18 s / 62 product-browser calls; 84T 30.36 s / 62 calls; screenshots, quiet thread, browser-default language, clear-test-tasks conditional, legacy overlay from 高级, no console errors). The page-shape checks are the 2.2.19
  ones; for this patch the task list is checked to show no ghost rows after a clear/reload.
- **Live verify and cleanup.** LIVE_VERIFY PASS (hub 2.2.20 role node; hard contract; A1/A2/A3; 9VH/84T page+C2+CP936+A4+A1; D2 summary; group 3/3; policy member_page_destructive=false). Cleanup: 9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; clear-tests route cleared 9VH 9 / 84T 9 ended test records, kept_running=0, tasks_after total=0; hub loopback clear-tests cleared 6, kept_running=0; page 200 and panel 2.2.20; receiver stopped and probe token revoked (API revoked=True, local file missing); no MCP target call after cleanup; the unrelated real work task (`work.saisi.online`) expired by the 30-minute idle rule before the drill and was not cleared (see EVIDENCE). The 2.2.20 release
  cleanup also cleared the hub's ended test tasks through the vm2 loopback after verification and
  cleared ended test records on 9VH/84T; the clear matches `R-3 … probe` titles, `Summrise
  Release Probe…` clients and `Release…` titles, keeps running probes and real/operator tasks
  plus audit rows/transactions, records `cleared_tests`, and would not report `ok` if the clear
  failed. The receiver was stopped and the probe token revoked; no MCP target call was made after
  cleanup.
- **Device rollback drill.** 9VH and 84T PASS: official page rollback 2.2.20 -> 2.2.19 then roll-forward with the verified 2.2.20 Setup (9VH 52.1 s, 84T 39.1 s); data/ACL/keys preserved, E2a verified; both rollback POSTs returned a transport error (WinHttpReceiveResponse 0x80072EFE on 9VH, 0x80072EE2 on 84T) while wait_version confirmed 2.2.19; 84T drill ran after the unrelated real work task expired by idle timeout; see EVIDENCE. Expected shape: official page rollback
  2.2.20 -> 2.2.19 (post-rollback page checked with `page_markers_219.py`) then roll-forward with
  the verified 2.2.20 Setup; data/ACL/keys preserved and E2a re-verified. Any deviation is recorded
  in `/home/zss/lf-evidence/2.2.20-release/EVIDENCE.md`.
- **R-3.** PASS (14/14 checks; standard /api/group/audit fanout complete this run: rows=24, r3=21, task_rows=20, target=20, probe=0, gaps=0) (task `task-fe209fc2c119e368-0e9b52-31`; evidence `/home/zss/lf-evidence/2.2.20-release/R-3-20261229`). The signed 2026-12-20
  `R-3` row remains NOT RUN; this addendum does not convert it. The 2.2.19 rerun is recorded in the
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
- The separate provisional `macos smoke` workflow remains non-blocking; it is not a gate, no macOS
  claim is made and E3 macOS remains OWNER.
- No protocol, topology, group-state, data-layout, token-format or page-layout change is part of
  2.2.20; no approval/pause/takeover/end control is added to the page.
