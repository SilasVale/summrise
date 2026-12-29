# Release status

> **2026-12-29 v2.2.20 task-list ghost-fix patch release (current).** `v2.2.20` is the published release
> and live canary pointer: source `main` `475c0616743e1a9309a28ef7f95868ab0f056c5a` (`475c0616`), annotated tag `v2.2.20`,
> GitHub release `502181504` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.20`,
> published `2026-12-29T10:02:00Z`, prerelease, 22 assets, E2a internal-trust signed — **not
> public trust**), source-SHA CI run `52484220214` (attempt 1, all five jobs success (08:44:01–09:08:14Z)) and installer
> run `52488078066` (attempt 2, both jobs success (Linux 09:08:51–09:14:16Z from attempt 1; Windows 09:39:56–09:58:46Z after attempt 1 failed the uninstall-service timing check; E2a sign + verify 7/7)). Mirror `/installers/releases/v2.2.20/canary/`;
> pointer `8e3d70913d79897602b8848217e5826ef33ec8feab459de4ca81c7799e058d03` (605 bytes; previous `00e50c9fe11d849a101a8428b5d3c729a8733a5f8889f5fe2d98893cd2214272`; rollback
> **`2.2.19`**, with 2.2.18/2.2.17/2.2.16/2.2.15/2.2.14/2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 retained;
> `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**).
> **Task-list ghost-fix patch on 2.2.19 — protocol/topology/group state/data layout/token format and page layout unchanged.**
> The local `/events` stream opens with a bounded replay of the newest 64 journal rows; the page's
> AI state used to rebuild tasks from replayed `task.started`/`task.ended` rows, and
> `GET /api/local/tasks` only merged into state. A test task removed by `clear-tests` (or a
> restart) could therefore return as a ghost row; clicking it hit `404 task_unknown` and 2.2.19's
> 404 handling dropped only that row. v2.2.20 marks opening-tail `device` frames `"replay": true`
> and the page ignores replayed rows for AI state (the activity rail still draws them as
> history), handles the live `operator.tasks_cleared` event by removing its `task_ids`, and
> reconciles every authoritative task-list read (`GET /api/local/tasks?limit=64`): rows absent
> from the list are dropped unless a live event added them after the read began or they are the
> selected task, and newer event rows win over older read rows. No task is created by switching
> machines. The 2.2.19 page fixes (quiet task thread, browser-language default,
> `清除测试任务 (N)` + clear-tests route, release-cleanup ended-test clearing), the 2.2.18
> foolproof pages, the 2.2.17 fixes and the 2.2.16 Attribution & Trust / one-task page / page
> access rules stand; page markers are unchanged (44 keys / 41 required; table version 2.2.20);
> E2a remains internal trust only (E2b public trust OWNER/open; SmartScreen may still warn
> without the root).
> Rollout: hub on 2.2.20 `role: node`, oracle target `100.85.163.159:38732` -> `100.85.163.159:48477`, group
> `Local` 3/3; 9VH: 2.2.19 -> 2.2.20, previous=2.2.19, Setup attempt 1 with live browser engine (F3; 5 procs), E2a root+payload 5/5, data 816/core 672/workspace 350 preserved, ACL/keys ok, desktop restarted; ROLLOUT_OK; 84T: already 2.2.20 at the rollout driver pre-state check (device update.applied 2.2.19 -> 2.2.20 at 10:06:43Z after Setup was pre-staged over the vm2 Tailscale mirror with matching SHA-256; driver refused the unexpected pre-state; no ROLLOUT_OK claimed); post-upgrade inspect data 2289/core 2086/workspace 2053 preserved, ACL/keys ok, page 200 all 44 markers, previous=2.2.19, desktop 5 procs, E2a payload 5/5 PASS, native repair ok; the later 2.2.20 rollback drill on 84T passed (2.2.20 -> 2.2.19 -> 2.2.20), see EVIDENCE; backup `/var/backups/summrise-pre-2.2.20-20261229T100232Z`.
> Cleanup: 9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; clear-tests route cleared 9VH 9 / 84T 9 ended test records, kept_running=0, tasks_after total=0; hub loopback clear-tests cleared 6, kept_running=0; page 200 and panel 2.2.20; receiver stopped and probe token revoked (API revoked=True, local file missing); no MCP target call after cleanup; the unrelated real work task (`work.saisi.online`) expired by the 30-minute idle rule before the drill and was not cleared (see EVIDENCE). Live verify: LIVE_VERIFY PASS (hub 2.2.20 role node; hard contract; A1/A2/A3; 9VH/84T page+C2+CP936+A4+A1; D2 summary; group 3/3; policy member_page_destructive=false). D2: D2 both PASS (9VH 19.18 s / 62 product-browser calls; 84T 30.36 s / 62 calls; screenshots, quiet thread, browser-default language, clear-test-tasks conditional, legacy overlay from 高级, no console errors).
> Device rollback: 9VH and 84T PASS: official page rollback 2.2.20 -> 2.2.19 then roll-forward with the verified 2.2.20 Setup (9VH 52.1 s, 84T 39.1 s); data/ACL/keys preserved, E2a verified; both rollback POSTs returned a transport error (WinHttpReceiveResponse 0x80072EFE on 9VH, 0x80072EE2 on 84T) while wait_version confirmed 2.2.19; 84T drill ran after the unrelated real work task expired by idle timeout; see EVIDENCE.
> R-3 2.2.20 rerun: PASS (14/14 checks; standard /api/group/audit fanout complete this run: rows=24, r3=21, task_rows=20, target=20, probe=0, gaps=0) (task `task-fe209fc2c119e368-0e9b52-31`; evidence `/home/zss/lf-evidence/2.2.20-release/R-3-20261229`); the signed
> 2026-12-20 R-3 row remains NOT RUN and the
> [2026-12-29 v2.2.20 acceptance addendum](design/2026-12-29-acceptance-addendum-v2.2.20.md)
> records the rerun without changing that verdict.
> Gates: 97 test binaries, 4338 passed / 0 failed / 1 ignored (`scripts/check.sh`; `summrise-device` 2445; `summrise-ops` 95); CI `device` job 100 binaries / 4552 passed / 0 failed / 1 ignored; Windows lifecycle 2510 passed / 0 failed / 5 ignored; page typecheck; 217 files / 4986 passed, 2 expected fail, TZ=UTC; build; `build-web.sh --check`;
> `gate:local` 8/8 legs (local, home, states, layout, access, update, devices, en); xwin launch tests. Docs closeout `the docs closeout commit on main after the release (commit id recorded in EVIDENCE.md and docs-commit.txt)`
> (CI `recorded in the evidence root (docs-ci-run.json, docs-ci-jobs.json, EVIDENCE.md)`). Evidence: `/home/zss/lf-evidence/2.2.20-release/`.

> **Prior release records (2026-12-29 and earlier; historical, not current):** the 2.2.19 page-fix
> patch release record is in
> [docs/history/2026-12-29-v2.2.19-release.md](history/2026-12-29-v2.2.19-release.md); the 2.2.18 page-fix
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
| **2.2.20 task-list ghost-fix patch release (current)** | Published 2026-12-29; source `main` `475c0616`, tag `v2.2.20`, release `502181504`, 22 assets, E2a internal-trust signed; hub/9VH/84T on 2.2.20; group `Local` 3/3. Details in the block above. |
| **2.2.19 page-fix patch release (rollback)** | Retained pointer/mirror and assets; record: [2026-12-29-v2.2.19-release.md](history/2026-12-29-v2.2.19-release.md). |
| **2.2.18 page-fix patch release (retained)** | Retained pointer/mirror and assets; record: [2026-12-29-v2.2.18-release.md](history/2026-12-29-v2.2.18-release.md). |
| **2.2.17 patch release (retained)** | Retained pointer/mirror and assets; record: [2026-12-28-v2.2.17-release.md](history/2026-12-28-v2.2.17-release.md). |
| **2.2.16 single release (retained)** | Retained pointer/mirror and assets; record: [2026-12-27-v2.2.16-release.md](history/2026-12-27-v2.2.16-release.md). |
| **2.2.15 hardening canary (retained)** | Retained pointer/mirror and assets; record: [2026-12-27-v2.2.15-release.md](history/2026-12-27-v2.2.15-release.md). |
| **2.2.14 (retained)** | Retained pointer/mirror and assets (2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained). Record: [2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md). |
| **2.2.13 / 2.2.2 / 2.1.0 / 2.2.0 / 2.2.1** | Withdrawn and deleted, or historical; see the [history archive](history/2026-12-26-release-history.md) and git history. |

**Acceptance (signed 2026-12-20; unchanged):** **accepted canary, PARTIAL / WAIVED** — not a full
`R-1`..`R-6` PASS (`R-3` NOT RUN on 2026-12-20; waivers in
`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). The
[2026-12-29 v2.2.20 acceptance addendum](design/2026-12-29-acceptance-addendum-v2.2.20.md)
records the 2.2.20 task-list ghost-fix facts, the R-3 2.2.20 rerun, the device rollback drill and
the cleanup facts; the
[2026-12-29 v2.2.19 addendum](design/2026-12-29-acceptance-addendum-v2.2.19.md) records the
2.2.19 page-fix closeout; the [2026-12-29 2.2.18 addendum](design/2026-12-29-acceptance-addendum.md)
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
screenshots, reports and scripts; the 2.2.20 evidence package stays under the evidence root. The
retired 2.1.0 Root finalizer lane and its history are recorded in the
[history archive](history/2026-12-26-release-history.md).

**Signing status (2.2.20):** E2a internal-trust Authenticode signing is in place for the
Windows payload and `SummriseSetup-2.2.20-canary.exe`; installer CI signs and verifies the
chain to the committed internal root, and 9VH/84T import the root during the rollout.
This is **internal trust only**, not public trust: E2b (SignPath Foundation primary,
SSL.com OV + eSigner fallback per `e2b-signing-options.md`; Azure Trusted Signing is not
viable without an eligible-country entity) is an OWNER decision and is not claimed; machines
without the internal root and SmartScreen on ordinary machines may still show an unknown
publisher. Earlier releases through 2.2.15 were unsigned (R1/D2 accepted exception); 2.2.16,
2.2.17, 2.2.18 and 2.2.19 carried the same E2a internal-trust signing; that historical fact is
kept in the archive.

## Adding a new release (next closeout)

1. At the top of this file, add the new dated current block (source/tag/release/CI/installer,
   pointer, rollback, verification, rollout, cleanup, known limits, acceptance, evidence) above
   the existing block.
2. Move the superseded current block into a new dated file in `docs/history/` linked from
   [docs/history/README.md](history/README.md) (2.2.19 did this in
   [docs/history/2026-12-29-v2.2.19-release.md](history/2026-12-29-v2.2.19-release.md)), and update
   the "Where the release stands" rows and rollback assets in the new current block.
3. Update the matching current blocks in `README.md`, `AGENTS.md`, `docs/PRODUCT.md`,
   `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md` and `docs/QUICKSTART.md`; keep
   older facts in the archive, not in the current blocks.

For build/test commands and the runtime map see [OPERATIONS.md](OPERATIONS.md) and
[device/README.md](../device/README.md). For the current status see
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md).
