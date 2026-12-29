# Release status

> **2026-12-29 v2.2.18 page-fix patch release (current).** `v2.2.18` is the published release
> and live canary pointer: source `main` `54f73663a28a1c3c5153c234792cd850761c76bf` (`54f73663`), annotated tag `v2.2.18`,
> GitHub release `501711942` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.18`,
> published `2026-12-29T01:29:31Z`, prerelease, 22 assets, E2a internal-trust signed — **not
> public trust**), source-SHA CI run `52418789040` (attempt 1, all five jobs success (00:40:24–01:00:23Z)) and installer
> run `52421568009` (attempt 1, both jobs success (Linux 01:01:03–01:07:47Z; Windows 01:07:49–01:25:57Z; E2a sign + verify 7/7)). Mirror `/installers/releases/v2.2.18/canary/`;
> pointer `bb0ffa5b05556801d657f420693db4336ba7d2cde1cc5ae6d5bf354c6c767dd6` (605 bytes; previous `548c149121ea7d90072dd998b60012b75ae8d43d8743db35cf5a1d1ac8097b4f`; rollback
> **`2.2.17`**, with 2.2.16/2.2.15/2.2.14/2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 retained;
> `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**).
> **Page-fix patch on 2.2.17 — protocol/topology/group state/token format unchanged.** Carries
> the 2026-12-28 foolproof-pages pass and the 2026-12-29 operator-feedback pass: the read-only
> `操作显示` card inside a running task (action line, plan step, honest badge, newest real
> browser/terminal/run frame, `放大` dialog with `画面/终端/命令` tabs, Esc/backdrop close, focus
> return, no human control), the Chinese `本机工具` drawer (`终端/文件/运行/屏幕`; English default
> unchanged), plain-Chinese activity refusals, the same-version rollback state (no restore),
> group member/info copy and the 390 legacy debug-view overflow fix. The page markers table is
> refreshed and `summrise-ops release-cleanup` matches any `Release…` probe title. The 2.2.17
> fixes and the 2.2.16 Attribution & Trust / one-task page / page access rules stand; E2a remains
> internal trust only (E2b public trust OWNER/open; SmartScreen may still warn without the root).
> Rollout: hub on 2.2.18 `role: node`, oracle target `100.85.163.159:51698` -> `100.85.163.159:44810`, group
> `Local` 3/3; 9VH: 2.2.17 -> 2.2.18, previous=2.2.17, Setup attempt 1 with live browser engine (F3; 5 procs), E2a root+payload 5/5, data 768/core 672/workspace 350 preserved, ACL/keys ok, desktop restarted; `ROLLOUT_OK`; 84T: 2.2.17 -> 2.2.18, previous=2.2.17, Setup attempt 1 with live browser engine (F3; 5 procs), E2a root+payload 5/5, data 2341/core 2240/workspace 2208 preserved, ACL/keys ok, desktop restarted; `ROLLOUT_OK` (pre-staged Setup reused); backup `/var/backups/summrise-pre-2.2.18-20261229T012950Z`.
> Cleanup: 9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; page 200 and panel 2.2.18; receiver stopped and probe token revoked; no MCP target call after cleanup. Live verify: LIVE_VERIFY PASS (hub 2.2.18 role node; hard contract; A1/A2/A3; 9VH/84T page+C2+CP936+A4+A1; D2 summary; group 3/3; policy member_page_destructive=false). D2: D2 both PASS (9VH 19.4 s / 59 product-browser calls; 84T 26.6 s / 59 calls; screenshots, in-task live card, legacy overlay from 高级, no console errors).
> Device rollback: 9VH and 84T PASS: official page rollback 2.2.18 -> 2.2.17 then roll-forward with the verified 2.2.18 Setup (9VH 40.7 s, 84T 81.3 s); data/ACL/keys preserved, E2a verified; 84T re-run once after the startup auto-update race (see EVIDENCE).
> R-3 2.2.18 rerun: PASS (14/14 checks; standard /api/group/audit fanout complete this run: rows=37, r3=20, task_rows=19, target=19, probe=16, gaps=0) (task `task-fe209fc2c119e368-1abfd4-12`; evidence `/home/zss/lf-evidence/2.2.18-release/R-3-20261229`); the signed
> 2026-12-20 R-3 row remains NOT RUN and the
> [2026-12-29 acceptance addendum](design/2026-12-29-acceptance-addendum.md) records the rerun
> without changing that verdict.
> Gates: 97 test binaries, 4335 passed / 0 failed / 1 ignored (`scripts/check.sh`; `summrise-device` 2442; `summrise-ops` 95); CI `device` job 100 binaries / 4549 passed; Windows lifecycle 2507 passed; page typecheck; 215 files / 4965 passed, 2 expected fail, TZ=UTC; build; `build-web.sh --check`;
> `gate:local` 8/8 legs (local, home, states, layout, access, update, devices, en); xwin launch tests. Docs closeout `the docs closeout commit on main after the release (commit id recorded in EVIDENCE.md §13)`
> (CI `recorded in the evidence root (docs-ci-run.json, docs-ci-jobs.json, EVIDENCE.md §13)`). Evidence: `/home/zss/lf-evidence/2.2.18-release/`.

> **Prior release records (2026-12-28 and earlier; historical, not current):** the 2.2.17 patch
> release record is in [docs/history/2026-12-28-v2.2.17-release.md](history/2026-12-28-v2.2.17-release.md);
> the 2.2.16 single-release record is in [docs/history/2026-12-27-v2.2.16-release.md](history/2026-12-27-v2.2.16-release.md);
> the 2.2.15 hardening record is in [docs/history/2026-12-27-v2.2.15-release.md](history/2026-12-27-v2.2.15-release.md);
> the 2.2.14 workbench record and the earlier prior-state/release-history blocks are in
> [docs/history/2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md),
> [docs/history/2026-12-26-release-history.md](history/2026-12-26-release-history.md) and
> [docs/history/2026-12-26-prior-state.md](history/2026-12-26-prior-state.md).

## Where the release stands

| Stream | State |
|---|---|
| **2.2.18 page-fix patch release (current)** | Published 2026-12-29; source `main` `54f73663`, tag `v2.2.18`, release `501711942`, 22 assets, E2a internal-trust signed; hub/9VH/84T on 2.2.18; group `Local` 3/3. Details in the block above. |
| **2.2.17 patch release (rollback)** | Retained pointer/mirror and assets; record: [2026-12-28-v2.2.17-release.md](history/2026-12-28-v2.2.17-release.md). |
| **2.2.16 single release (retained)** | Retained pointer/mirror and assets; record: [2026-12-27-v2.2.16-release.md](history/2026-12-27-v2.2.16-release.md). |
| **2.2.15 hardening canary (retained)** | Retained pointer/mirror and assets; record: [2026-12-27-v2.2.15-release.md](history/2026-12-27-v2.2.15-release.md). |
| **2.2.14 (retained)** | Retained pointer/mirror and assets (2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained). Record: [2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md). |
| **2.2.13 / 2.2.2 / 2.1.0 / 2.2.0 / 2.2.1** | Withdrawn and deleted, or historical; see the [history archive](history/2026-12-26-release-history.md) and git history. |

**Acceptance (signed 2026-12-20; unchanged):** **accepted canary, PARTIAL / WAIVED** — not a full
`R-1`..`R-6` PASS (`R-3` NOT RUN on 2026-12-20; waivers in
`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). The
[2026-12-29 acceptance addendum](design/2026-12-29-acceptance-addendum.md) records the
2.2.18 page-fix facts, the R-3 2.2.18 rerun, the device rollback drill and the cleanup facts; the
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
screenshots, reports and scripts; the 2.2.18 evidence package stays under the evidence root. The
retired 2.1.0 Root finalizer lane and its history are recorded in the
[history archive](history/2026-12-26-release-history.md).

**Signing status (2.2.18):** E2a internal-trust Authenticode signing is in place for the
Windows payload and `SummriseSetup-2.2.18-canary.exe`; installer CI signs and verifies the
chain to the committed internal root, and 9VH/84T import the root during the rollout.
This is **internal trust only**, not public trust: E2b (SignPath Foundation primary,
SSL.com OV + eSigner fallback per `e2b-signing-options.md`; Azure Trusted Signing is not
viable without an eligible-country entity) is an OWNER decision and is not claimed; machines
without the internal root and SmartScreen on ordinary machines may still show an unknown
publisher. Earlier releases through 2.2.15 were unsigned (R1/D2 accepted exception); 2.2.16
and 2.2.17 carried the same E2a internal-trust signing; that historical fact is kept in the
archive.

## Adding a new release (next closeout)

1. At the top of this file, add the new dated current block (source/tag/release/CI/installer,
   pointer, rollback, verification, rollout, cleanup, known limits, acceptance, evidence) above
   the existing block.
2. Move the superseded current block into a new dated file in `docs/history/` linked from
   [docs/history/README.md](history/README.md) (2.2.17 did this in
   [docs/history/2026-12-28-v2.2.17-release.md](history/2026-12-28-v2.2.17-release.md)), and update
   the "Where the release stands" rows and rollback assets in the new current block.
3. Update the matching current blocks in `README.md`, `AGENTS.md`, `docs/PRODUCT.md`,
   `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md` and `docs/QUICKSTART.md`; keep
   older facts in the archive, not in the current blocks.

For build/test commands and the runtime map see [OPERATIONS.md](OPERATIONS.md) and
[device/README.md](../device/README.md). For the current status see
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md).
