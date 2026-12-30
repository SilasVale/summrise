# Release status

> **Current: v2.2.21 — Files paging patch on 2.2.20 (released and deployed 2026-12-30).**
> Source `main` `ce9f3d65eb1f469c64433140b3e7bf26ca901344` (`ce9f3d65`), annotated tag `v2.2.21`,
> GitHub release `503276635` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.21`;
> published `2026-12-30T03:15:25Z`, prerelease, **22 assets**, E2a internal-trust signed — **not
> public trust**). Source CI `52559443813` (5 jobs, all success); installer CI `52650614246`
> (Linux + Windows success). Mirror `/installers/releases/v2.2.21/canary/` under origin
> `https://console.saisi.online`; pointer `/var/lib/summrise/channels/release-canary.json` (605 B,
> sha256 `668fbe3ab89d23e0ef5e1052997ec75001f8860385e9f1a0652c914bfd10377f`; previous
> `8e3d70913d79897602b8848217e5826ef33ec8feab459de4ca81c7799e058d03`); rollback target **`2.2.20`**
> (2.2.19 and earlier retained). `verify-release`: **67 PASS / 0 FAIL, VERDICT=PASS**.
>
> **What ships.** A Files paging patch on 2.2.20 with **no protocol, topology, group-state,
> data-layout, token-format or page-layout change**; the 2.2.20/2.2.19/2.2.18 rules stand and
> page markers keep their shape (44 keys / 41 required; marker table version 2.2.21).
> - **`files.list` paging.** Without `offset`, the old contract is unchanged: an array of at most
>   1000 name-sorted entries, and a directory over 1000 is refused with the typed error
>   `files.list: the directory holds more than 1000 entries; files.list is capped at 1000`; the
>   message now tells the caller to pass `offset`. With `offset`, the answer is
>   `{entries, offset, total, next_offset}`: at most 1000 entries from that zero-based position,
>   `next_offset: null` at the end. `root` and `offset` are in the schema.
> - **Files page.** Follows `next_offset` through a folder up to a **5000-entry display bound**;
>   over that it names the folder's real count and points to the terminal or a subfolder. It keeps
>   the total in the summary (`N entries: F folders, M files`) and no longer shows a typed device
>   refusal as "check that the machine is online" — a device refusal says the machine could not
>   read the folder; only a transport failure keeps the online hint.
>
> **Deployed.** Hub (vm2) switched to 2.2.21 `role: node`, group `Local` 3/3 online, oracle STUN
> target `100.85.163.159:48477` → `100.85.163.159:59730`; backup
> `/var/backups/summrise-pre-2.2.21-20261230T031545Z`. 9VH and 84T both report `current=2.2.21
> previous=2.2.20`; data, ACL, keys, E2a root, native repair task, desktop and page markers were
> verified. Files live check: 9VH `total=247`, 1 page, Files tab rows 247, summary `247 entries:
> 11 folders, 236 files.`; 84T `total=1168`, 2 pages (1000 + 168), Files tab rows 1168, summary
> `1168 entries: 39 folders, 1129 files.`, no alert. The 2.2.20 incident state was 1167 entries
> (1129 files + 38 folders); one folder was added before this run. D2 real-browser check **PASS**
> both (9VH 18.66 s / 62 calls; 84T 26.84 s / 62 calls); `LIVE_VERIFY PASS` (hub 2.2.21 role
> node; hard contract; A1/A2/A3; 9VH/84T page + C2 + CP936 + A4 + A1; D2 summary; group 3/3;
> policy `member_page_destructive=false`).
>
> **Device rollback drills (both PASS, 2.2.21 → 2.2.20 → 2.2.21).** 9VH: rollback POST returned
> transport error `WinHttpReceiveResponse: 0x80072EFE` (wall 9.1 s) while health/install confirmed
> 2.2.20; roll-forward 52.8 s. 84T: rollback POST returned transport error `0x80072EE2` (wall
> 39.8 s) while health/install confirmed 2.2.20; roll-forward 115.8 s. Both ended `current=2.2.21
> previous=2.2.20` with data, ACL, keys, E2a, page markers and desktop verified.
>
> **R-3 attribution rerun (2.2.21 evidence, not a new sign-off).** DSH exit 0, task
> `task-fe209fc2c119e368-626b4c-7`, runs `run-1798601746170-11` / `run-1798601751214-12`, session
> `session-1`, 72.8 s, 19 calls, 0 refusals. The standard `/api/group/audit` fanout missed 84T's
> target rows at the 1.5 s per-peer budget: `rows=20 r3=19 task_rows=0 target=0 probe=0 gaps=5
> verdict=FAIL`. 84T's local audit was read directly (263,211 B, 200 rows) and merged
> target-authoritatively: `rows=20 r3=19 task_rows=18 target=18 probe=0 gaps=0 verdict=PASS`,
> **14/14 checks PASS** (`R-3-20261230/AUDIT-NOTE.md`). The signed 2026-12-20 `R-3` **NOT RUN**
> row is unchanged.
>
> **Cleanup and revocation.** 9VH: `cleared_tests=4`, `tasks_after=0`. 84T: `cleared_tests=4`,
> `kept_running=0`, and one unrelated real work task `task-fe209fc2c119e368-626b4c-6` ("Chile VoIP
> board verification and WebUI capture", client `work.saisi.online`, started `1798601531985`) was
> deliberately preserved. An earlier unrelated 84T task `task-fe209fc2c119e368-48b8e1-21`
> ("Chile VoIP TAPD board verification (COM4/COM3 via D1)") was interrupted by the required
> upgrade restart and is not in the post-upgrade list. Hub loopback clear-tests cleared 6; probe
> token `release-probe-221` revoked (HTTP 200, file removed); cleanup receiver stopped; no MCP
> target call after cleanup.
>
> **Local gates on `ce9f3d65`.** `scripts/check.sh` exit 0: **97 test binaries, 4340 passed / 0
> failed / 1 ignored** (`summrise-device` 2447; `summrise-ops` 95). Page: 217 files / 4990 passed
> / 2 expected fail; typecheck PASS; `npm run gate:local` **8/8** legs; `scripts/build-web.sh
> --check` exit 0; `device/console-page/web/dist/index.html` 11,262,621 B. Evidence:
> `/home/zss/lf-evidence/2.2.21-release/EVIDENCE.md` (release root
> `/home/zss/lf-evidence/2.2.21-release/`).
>
> **Known limits.** E2a internal trust only (no public trust; machines without the internal root
> and SmartScreen may still warn); the `/api/group/audit` fanout is bounded (5 s overall / 1.5 s
> per peer), so Activity is advisory/partial and attribution evidence may need a direct target
> audit read; 5000 entries is the page's display bound, not a device limit (the device pages any
> folder); the unrelated 84T real work task was preserved and the interrupted one was not
> restored.

## Where the release stands

| Stream | State |
|---|---|
| **2.2.21 Files paging patch (current)** | Published 2026-12-30; source `ce9f3d65`, tag `v2.2.21`, release `503276635`, **22 assets**, E2a internal-trust signed; hub/9VH/84T on 2.2.21; group `Local` 3/3. Rollback target `2.2.20`. Details above; evidence in `/home/zss/lf-evidence/2.2.21-release/`. |
| **2.2.20 task-list ghost-fix patch (rollback)** | Retained pointer/mirror/assets; **rollback target** for 2.2.21; source `475c0616`, release `502181504`. |
| **2.2.19 and earlier (retained)** | Retained pointer/mirror and assets under the mirror; records are in **git history**. |
| **Withdrawn/deleted (historical)** | 2.2.13, 2.2.2, 2.1.0, 2.2.0 and 2.2.1 are historical; **git history** holds the old records. The 2.1.0 draft/tag must never be published or deployed. |

Prior releases are in **git history**; 2.2.20 is the rollback target. The release history archive is
not part of the living docs.

**Acceptance (signed 2026-12-20; unchanged at 2.2.21):** **accepted canary, PARTIAL / WAIVED** —
not a full PASS across `R-1`..`R-6`. `R-3` was NOT RUN on 2026-12-20; the 2.2.21 R-3 rerun is recorded
above and does not convert that row. `R-1` visual/serial, `R-5` scale, `S5.2` pilot and `B4`
external pilot remain waived/pending; E2b public trust, E1 landing deploy, E3 macOS and E4 cadence
remain OWNER/open. The signed 2026-12-20 report records **`R-6` SIGNED** (dated, with
waivers/known issues); `R-1` visual/serial and the independent visual/a11y audit remain
limited/waived, and no full visual/a11y PASS is claimed. The 2.2.21 checks are recorded
in `/home/zss/lf-evidence/2.2.21-release/EVIDENCE.md` and are **not a new operator sign-off**. The
signed 2026-12-20 acceptance report stays outside the repo at
`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`. Docs closeout commit/CI (if any)
is recorded in `EVIDENCE.md`; this file makes no docs-closeout hash claim.

## Release tooling and signing

The release shape is the **8-role / 22-asset** staged bundle: roles `launch`, `device`, `helper`,
`desktop`, `hub`, `broker`, `relay` and `setup` (2 artifacts per role + 6 fixed files). The
candidate/mirror/pointer/verify flow uses `scripts/stage-release-bundle.py` (stage and verify),
`scripts/deploy/candidate-check.py` (pre-publish candidate gate), `scripts/verify-release.py`
(post-publish release/mirror/pointer/rollback/git-tag verifier; 67 checks) and
`scripts/deploy/mirror-pointer.py` (mirror/pointer state), plus GitHub API release draft/publish
and the release lane steps. Reusable helpers live in
[`tools/release/README.md`](../tools/release/README.md): `tools/release/current-state` validates
and renders current-state facts from a closeout-values file, and `tools/release/prune-evidence`
prints (and with `--apply` prunes) large intermediate release artifacts while keeping JSON, logs,
screenshots, reports and scripts. The 2.2.21 evidence package stays under its evidence root.

**Signing status (2.2.21):** E2a internal-trust Authenticode signing covers the Windows payload and
`SummriseSetup-2.2.21-canary.exe`; installer CI signs and verifies the chain to the committed
internal root, and 9VH/84T import the root during the rollout. This is **internal trust only**,
not public trust: E2b (SignPath Foundation primary, SSL.com OV + eSigner fallback) is an OWNER
decision and is not claimed; machines without the internal root and SmartScreen on ordinary
machines may still warn. E2b public trust, E1 landing deploy, E3 macOS and E4 cadence remain
OWNER/open.

## Adding a new release (next closeout)

1. At the top of this file, add the new dated current block (source/tag/release/CI/installer,
   pointer, rollback, verification, rollout, cleanup, known limits, acceptance, evidence) and make
   it the only current block. **Do not move the superseded block into a new docs file**; keep one
   current block in `docs/RELEASE.md` and let superseded blocks live in **git history**.
2. Update the "Where the release stands" rows (current, rollback, retained, withdrawn/historical)
   and the rollback target in the new block. Do not copy old release blocks back into living docs.
3. Update the matching current blocks in `README.md`, `AGENTS.md`, `docs/PRODUCT.md`,
   `docs/MASTER-DESIGN.md`, `docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md` and
   `docs/QUICKSTART.md`; keep older facts in git history, not in current text.
4. Record the docs closeout commit and docs CI in `/home/zss/lf-evidence/<version>-release/EVIDENCE.md`
   (do not invent a commit hash or CI run); leave the signed acceptance verdict unchanged unless
   the operator signs a new one.

For build/test commands and the runtime map see [OPERATIONS.md](OPERATIONS.md) and
[ARCHITECTURE.md](ARCHITECTURE.md). For the single design entry see
[MASTER-DESIGN.md](MASTER-DESIGN.md); for the client contract see [CONNECT-MCP.md](CONNECT-MCP.md).
