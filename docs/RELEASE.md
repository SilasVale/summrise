# Release status

> **2026-12-29 v2.2.19 page-fix patch release (current).** `v2.2.19` is the published release
> and live canary pointer: source `main` `82a0b3d2a7a949cdd0d205c0776fc2f4d1f58bd0` (`82a0b3d2`), annotated tag `v2.2.19`,
> GitHub release `501955463` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.19`,
> published `2026-12-29T06:23:30Z`, prerelease, 22 assets, E2a internal-trust signed — **not
> public trust**), source-SHA CI run `52456320811` (attempt 1, all five jobs success (05:25:38–05:45:24Z)) and installer
> run `52458952982` (attempt 1, both jobs success (Linux 05:45:55–05:52:50Z; Windows 05:52:52–06:20:42Z; E2a sign + verify 7/7)). Mirror `/installers/releases/v2.2.19/canary/`;
> pointer `00e50c9fe11d849a101a8428b5d3c729a8733a5f8889f5fe2d98893cd2214272` (605 bytes; previous `bb0ffa5b05556801d657f420693db4336ba7d2cde1cc5ae6d5bf354c6c767dd6`; rollback
> **`2.2.18`**, with 2.2.17/2.2.16/2.2.15/2.2.14/2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 retained;
> `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**).
> **Page-fix patch on 2.2.18 — protocol/topology/group state/token format unchanged.** Carries
> the 2026-12-29 operator-feedback pass: the quiet task thread (eyebrow `AI 任务`/`历史任务` without
> the `· 只读` suffix, footer `只读记录` removed, one read-only explanation kept, Tasks foot
> `点一条任务回看记录。`; `task.begin`/`task.update`/`task.status`/`task.end`/`task.list` no longer
> render as activity rows and `runs.exec` no longer repeats `command=…`; the other-running
> indicator is a clickable button and the topbar says `1 个任务运行中` / `1 task running` when the
> only running task is not selected; `.dh-thread` max-width 900→1080 px); first-visit language
> follows the browser (`zh` → 中文, else English; a stored manual 中/EN still wins); Tasks
> `清除测试任务 (N)` / `Clear test tasks (N)` calling
> `POST /api/local/operator/tasks/clear-tests {}` (ended release/acceptance test records only;
> running probes, real/operator tasks, audit rows and transactions stay; audited
> `operator.tasks_cleared`); and `summrise-ops release-cleanup` clearing ended test records
> (R-3 probes, probe clients, `Release…` titles; records `cleared_tests`; requires the clear for
> `ok`), with the hub's ended test tasks cleared through the vm2 loopback after verification. The
> 2.2.18 page-fix features (in-task read-only `操作显示` card with `放大` dialog, Chinese `本机工具`
> drawer, plain-Chinese activity refusals, same-version rollback state, 390 legacy debug-view
> overflow fix), the 2.2.17 fixes and the 2.2.16 Attribution & Trust / one-task page / page access
> rules stand; page markers are refreshed; E2a remains internal trust only (E2b public trust
> OWNER/open; SmartScreen may still warn without the root).
> Rollout: hub on 2.2.19 `role: node`, oracle target `100.85.163.159:44810` -> `100.85.163.159:38732`, group
> `Local` 3/3; 9VH: 2.2.18 -> 2.2.19, previous=2.2.18, Setup attempt 1 with live browser engine (F3; 5 procs), E2a root+payload 5/5, data 816/core 672/workspace 350 preserved, ACL/keys ok, desktop restarted; `ROLLOUT_OK`; 84T: 2.2.18 -> 2.2.19, previous=2.2.18, Setup attempt 1 with live browser engine (F3; 5 procs), E2a root+payload 5/5, data 2234/core 2085/workspace 2052 preserved, ACL/keys ok, desktop restarted; `ROLLOUT_OK` (pre-staged Setup reused over the vm2 Tailscale mirror; one transient mesh runs.exec retry during the restart); backup `/var/backups/summrise-pre-2.2.19-20261229T062355Z`.
> Cleanup: 9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; clear-tests route cleared 9VH 9 / 84T 64 ended test records, kept_running=0, tasks_after total=0; hub loopback clear-tests cleared 6, kept_running=0, total=0; page 200 and panel 2.2.19; receiver stopped and probe token revoked; no MCP target call after cleanup. Live verify: LIVE_VERIFY PASS (hub 2.2.19 role node; hard contract; A1/A2/A3; 9VH/84T page+C2+CP936+A4+A1; D2 summary; group 3/3; policy member_page_destructive=false). D2: D2 both PASS (9VH 19.23 s / 62 product-browser calls; 84T 30.0 s / 62 calls; screenshots, quiet thread, browser-default language, clear-test-tasks conditional, legacy overlay from 高级, no console errors).
> Device rollback: 9VH and 84T PASS: official page rollback 2.2.19 -> 2.2.18 then roll-forward with the verified 2.2.19 Setup (9VH 45.9 s, 84T 81.3 s); data/ACL/keys preserved, E2a verified; 84T rollback POST transport timeout recovered (wait_version confirmed 2.2.18), see EVIDENCE.
> R-3 2.2.19 rerun: PASS (14/14 checks; target-authoritative merge of 84T local audit after partial 1.5 s /api/group/audit fanout: rows=19, r3=19, task_rows=19, target=19, probe=0, gaps=0; standard fanout audit.json kept FAIL) (task `task-fe209fc2c119e368-fd4885-6`; evidence `/home/zss/lf-evidence/2.2.19-release/R-3-20261229`); the signed
> 2026-12-20 R-3 row remains NOT RUN and the
> [2026-12-29 v2.2.19 acceptance addendum](design/2026-12-29-acceptance-addendum-v2.2.19.md)
> records the rerun without changing that verdict.
> Gates: 97 test binaries, 4337 passed / 0 failed / 1 ignored (`scripts/check.sh`; `summrise-device` 2444; `summrise-ops` 95); CI `device` job 100 binaries / 4551 passed / 0 failed / 1 ignored; Windows lifecycle 2509 passed / 0 failed / 5 ignored; page typecheck; 217 files / 4982 passed, 2 expected fail, TZ=UTC; build; `build-web.sh --check`;
> `gate:local` 8/8 legs (local, home, states, layout, access, update, devices, en); xwin launch tests. Docs closeout `the docs closeout commit on main after the release (commit id recorded in EVIDENCE.md and docs-commit.txt)`
> (CI `recorded in the evidence root (docs-ci-run.json, docs-ci-jobs.json, EVIDENCE.md)`). Evidence: `/home/zss/lf-evidence/2.2.19-release/`.

> **Prior release records (2026-12-29 and earlier; historical, not current):** the 2.2.18 page-fix
> patch release record is in
> [docs/history/2026-12-29-v2.2.18-release.md](history/2026-12-29-v2.2.18-release.md); the 2.2.17
> patch release record is in [docs/history/2026-12-28-v2.2.17-release.md](history/2026-12-28-v2.2.17-release.md);
> the 2.2.16 single-release record is in [docs/history/2026-12-27-v2.2.16-release.md](history/2026-12-27-v2.2.16-release.md);
> the 2.2.15 hardening record is in [docs/history/2026-12-27-v2.2.15-release.md](history/2026-12-27-v2.2.15-release.md);
> the 2.2.14 workbench record and the earlier prior-state/release-history blocks are in
> [docs/history/2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md),
> [docs/history/2026-12-26-release-history.md](history/2026-12-26-release-history.md) and
> [docs/history/2026-12-26-prior-state.md](history/2026-12-26-prior-state.md).

## Where the release stands

| Stream | State |
|---|---|
| **2.2.19 page-fix patch release (current)** | Published 2026-12-29; source `main` `82a0b3d2`, tag `v2.2.19`, release `501955463`, 22 assets, E2a internal-trust signed; hub/9VH/84T on 2.2.19; group `Local` 3/3. Details in the block above. |
| **2.2.18 page-fix patch release (rollback)** | Retained pointer/mirror and assets; record: [2026-12-29-v2.2.18-release.md](history/2026-12-29-v2.2.18-release.md). |
| **2.2.17 patch release (retained)** | Retained pointer/mirror and assets; record: [2026-12-28-v2.2.17-release.md](history/2026-12-28-v2.2.17-release.md). |
| **2.2.16 single release (retained)** | Retained pointer/mirror and assets; record: [2026-12-27-v2.2.16-release.md](history/2026-12-27-v2.2.16-release.md). |
| **2.2.15 hardening canary (retained)** | Retained pointer/mirror and assets; record: [2026-12-27-v2.2.15-release.md](history/2026-12-27-v2.2.15-release.md). |
| **2.2.14 (retained)** | Retained pointer/mirror and assets (2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained). Record: [2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md). |
| **2.2.13 / 2.2.2 / 2.1.0 / 2.2.0 / 2.2.1** | Withdrawn and deleted, or historical; see the [history archive](history/2026-12-26-release-history.md) and git history. |

**Acceptance (signed 2026-12-20; unchanged):** **accepted canary, PARTIAL / WAIVED** — not a full
`R-1`..`R-6` PASS (`R-3` NOT RUN on 2026-12-20; waivers in
`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). The
[2026-12-29 v2.2.19 acceptance addendum](design/2026-12-29-acceptance-addendum-v2.2.19.md)
records the 2.2.19 page-fix facts, the R-3 2.2.19 rerun, the device rollback drill and the
cleanup facts; the [2026-12-29 2.2.18 addendum](design/2026-12-29-acceptance-addendum.md)
records the 2.2.18 page-fix closeout, the
[2026-12-28 addendum](design/2026-12-28-acceptance-addendum.md) records the 2.2.17 patch
closeout, and the [2026-12-27 addendum](design/2026-12-27-v2.2.16-acceptance-addendum.md)
records the 2.2.16 closeout. None is a new operator sign-off, and none changes the signed
verdict. `R-1` visual/serial, `R-5` scale, `S5.2` pilot, B4 external pilot, E2b public trust,
E1 landing and E3 macOS remain waived/pending/OWNER; the 2.2.15 hardening addendum
(`docs/design/2026-12-27-acceptance-addendum.md`) remains the 2.2.15 record.

## Release tooling and signing (current)

The release shape is the **8-role / 22-asset** staged bundle: `scripts/stage-release-bundle.py`
stages and verifies it; `scripts/deploy/candidate-check.py`, `scripts/verify-release.py`,
`scripts/deploy/mirror-pointer.py`, the GitHub API (release draft/publish) and the controlled
mirror/pointer steps run the candidate/mirror/pointer/verify flow. Reusable helpers live in
[`tools/release/`](../tools/release/README.md): `tools/release/current-state` validates and
renders the current-state facts from a closeout-values file, and `tools/release/prune-evidence`
prints (and with `--apply` prunes) large intermediate release artifacts while keeping JSON, logs,
screenshots, reports and scripts; the 2.2.19 evidence package stays under the evidence root. The
retired 2.1.0 Root finalizer lane and its history are recorded in the
[history archive](history/2026-12-26-release-history.md).

**Signing status (2.2.19):** E2a internal-trust Authenticode signing is in place for the
Windows payload and `SummriseSetup-2.2.19-canary.exe`; installer CI signs and verifies the
chain to the committed internal root, and 9VH/84T import the root during the rollout.
This is **internal trust only**, not public trust: E2b (SignPath Foundation primary,
SSL.com OV + eSigner fallback per `e2b-signing-options.md`; Azure Trusted Signing is not
viable without an eligible-country entity) is an OWNER decision and is not claimed; machines
without the internal root and SmartScreen on ordinary machines may still show an unknown
publisher. Earlier releases through 2.2.15 were unsigned (R1/D2 accepted exception); 2.2.16,
2.2.17 and 2.2.18 carried the same E2a internal-trust signing; that historical fact is kept in
the archive.

## Adding a new release (next closeout)

1. At the top of this file, add the new dated current block (source/tag/release/CI/installer,
   pointer, rollback, verification, rollout, cleanup, known limits, acceptance, evidence) above
   the existing block.
2. Move the superseded current block into a new dated file in `docs/history/` linked from
   [docs/history/README.md](history/README.md) (2.2.18 did this in
   [docs/history/2026-12-29-v2.2.18-release.md](history/2026-12-29-v2.2.18-release.md)), and update
   the "Where the release stands" rows and rollback assets in the new current block.
3. Update the matching current blocks in `README.md`, `AGENTS.md`, `docs/PRODUCT.md`,
   `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md` and `docs/QUICKSTART.md`; keep
   older facts in the archive, not in the current blocks.

For build/test commands and the runtime map see [OPERATIONS.md](OPERATIONS.md) and
[device/README.md](../device/README.md). For the current status see
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md).
