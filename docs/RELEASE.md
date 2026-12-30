# Release status

> **Current: v2.2.22 — operation records, repro loops and page truthfulness (released and deployed 2026-12-31 +08).**
> Source `main` `dce2eb11b2e5841602a598287ac8553e294a0b43` (`dce2eb11`), annotated tag `v2.2.22`,
> GitHub release `504328424` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.22`;
> published `2026-12-30T18:14:54Z` = 2026-12-31 02:14 +08, prerelease, **22 assets**, E2a
> internal-trust signed — **not public trust**). Source CI `52801133410` (attempt 1, 5/5 jobs
> success) is the installer authority; installer CI `52805413873` (Linux hub/broker/relay and
> Windows installer, both success). Mirror `/installers/releases/v2.2.22/canary/` under origin
> `https://console.saisi.online`; pointer `/var/lib/summrise/channels/release-canary.json` (605 B,
> sha256 `0bef945a2055a602afd8191ddaf2b4ac5c8a97046e064b7cce5707e8e3727297`; previous
> `668fbe3ab89d23e0ef5e1052997ec75001f8860385e9f1a0652c914bfd10377f`); rollback target **`2.2.21`**
> (2.2.20 and earlier retained). `verify-release`: **67 PASS / 0 FAIL, VERDICT=PASS**;
> candidate-check `CANDIDATE_OK 22 assets (8 roles; signatures verified)`; the installer artifact
> was verified 22 files byte-for-byte (`ARTIFACT_VERIFIED ok=22 release_id=504328424`).
>
> **What ships.** Operation records and repro loops on the device, the third rail **操作档案**, and
> 24 page-audit truthfulness/Files/legacy fixes carried on 2.2.21. **No protocol, mesh-topology,
> group-state or token-format change.**
> - **Operation records (`records.*`).** Seven AI core tools — `save`, `update`, `delete`, `restore`,
>   `get`, `search`, `list` — plus operator/page-only `records.manage(purge)`; append-only
>   `<data>/records.jsonl`; recycle bin, automatic eviction, conservative redaction, revision
>   conflict and idempotency key. Records are device-local, never group-synced, and never a review
>   queue. `task.begin` may suggest up to 3 `related_records`; `task.end({record})` saves a validated
>   record and storage failure never blocks ending.
> - **Repro loops (`loops.*`).** Four AI core tools — `start`, `status`, `stop`, `list`;
>   `<data>/loops.jsonl`; loop whitelist and path preflight; one running loop per device; restart
>   marks a running loop `interrupted` and never resumes it; global **Stop AI Work** ends a loop;
>   `last_loop` is evidence, not a score.
> - **Third rail 操作档案** (`#records`, `#records/<id>`): list/search/status/tag filters,
>   create/edit with revision-conflict reload, delete to the recycle bin with restore/purge
>   confirmations, copy Markdown, repro actions and loop history, and a running-loop card whose
>   only control is **停止**. A selected remote machine shows an explanation and sends no records
>   request. No review or approval controls.
> - **Counts and markers.** AI **49 core + 19 full = 68 advertised / 8 operator-only/internal /
>   76 registry**. Page-marker table version **2.2.22**, **48 keys / 45 required** (new
>   `records_rail`, `records_page`, `records_row`, `records_loop`); the 2.2.21 rollback table is
>   44 keys / 41 required.
> - **Optional workbench linkage.** `RelatedRecordsChips` / `SaveAsRecordForm` are implemented and
>   tested but **not mounted in `DHome`**; this is an optional fallback, not a shipped-enabled
>   feature.
>
> **Deployed.** Hub (vm2) switched to 2.2.22 `role: node`, health
> `{"status":"ok","version":"2.2.22","role":"node"}`, group `Local` 3/3 online, oracle STUN target
> `100.85.163.159:59730` → `100.85.163.159:34558`; backup
> `/var/backups/summrise-pre-2.2.22-20261230T181521Z`; staged
> `/opt/summrise-hub/summrise-device-2.2.22` sha256
> `1a8fe44cd7e8f91cc0640940a51e92f3d625f9f840748e65714a9fe0b4a00ad0` (65,305,264 B); drop-in
> `/etc/systemd/system/summrise-hub.service.d/70-group-host-2.2.22.conf` (old
> `70-group-host-2.2.21.conf` backed up as `.before-2.2.22`); `HUB_SWITCH_OK`; group policy
> `member_page_destructive=false`. 9VH and 84T both **`ROLLOUT_OK`**, `current=2.2.22
> previous=2.2.21`; data, ACL, keys, E2a root, native repair, desktop and page markers were
> verified. 9VH data 768 files / 273,589,967 B (core 672 / 269,987,439 B; workspace 350);
> 84T 2,864 files / 4,216,839,827 B (core 2,293 / 4,152,251,031 B; workspace 2,260; F3 browser
> engine 4→0). Files live check: 9VH `files.list total=247`, 1 page, Files tab rows 247, summary
> `247 entries: 11 folders, 236 files.`; 84T `total=1170`, 2 pages, rows 1170, summary `1170
> entries: 39 folders, 1131 files.`; shared root not configured with the typed missing refusal
> shown; no alert. D2 real-browser check **PASS** both (9VH 28.9 s / 79 calls; 84T 34.1 s / 79
> calls; screenshots under `device-browser-222/`): three rails, home/overlay/settings, `#records`
> read-only with no approval/review controls and no destructive click, remote records explanation
> with zero `records.*`/`loops.*` requests, first-connect no reconnect copy, quiet thread, locale,
> clear-tests label (not clicked), no horizontal overflow (one D2 rerun after fixing a >80-char
> probe plan step). `LIVE_VERIFY PASS` (hub 2.2.22 role node; hard contract; A1/A2/A3;
> diagnostics discover/exit-7; 9VH/84T state 2.2.22 page+C2, CP936, A4 page destructive denied;
> live follow; D2 summary; group 3/3; policy `member_page_destructive=false`).
>
> **Real-machine records / loops probe (`records_probe_222.py`).** On both 9VH and 84T: `save`
> rev1 → search found → `get` use_count 1 → `update` rev2 → `loops.start` (1 iteration of benign
> `runs.exec` `cmd /c echo summrise-loop-probe`) → `loops.status` state=ok,
> `completed_iterations=1`, `failures=0` → `get` `last_loop_state=ok`, `active_loop=null`; task A
> ended (7 calls, 0 failures, `records.for_task=1`), and a new task B returned the record id in
> `related_records`, found it by search and `get` returned the rev2 notes (use_count 3). After the
> rollback drill, **`RECORDS_PROBE_VERIFY PASS`** both: records survived the two restarts with
> revision 2 and updated notes, `last_loop_state=ok`, `last_loop_id` matches, `loops.list` shows
> `loops_count=4`, search by query+tag finds the record, use_count=4. **`RECORDS_PROBE_CLEANUP
> PASS`** both: delete → restore → delete, then `records.manage {op:"purge"}` through the device
> local page door in a page `txn.begin`/`txn.abort` (the operator-only tool requires an operator
> txn); response `{"id": "...", "purged": true}`, `records.get` → `record_not_found`, active and
> deleted searches for tag `release-probe-2.2.22` return no records. The first purge attempt after
> the rollback hit `txn_required` and was fixed by using the page transaction (not a product
> defect). Bounded residue: each device keeps 4 probe loop reports in `loops.jsonl` (two failed
> setup attempts plus two ok runs; no loop-delete API). No probe records or probe tasks remain.
>
> **Device rollback drills (both PASS, 2.2.22 → 2.2.21 → 2.2.22).**
> `DEVICE_ROLLBACK_DRILL PASS` both: 9VH rollback POST returned transport error
> `WinHttpReceiveResponse: 0x80072EFE` while health/install confirmed 2.2.21 (JSON drill timings:
> rollback 15.6 s, roll-forward 51.7 s; log wait-2.2.22 wall 44.3 s); 84T rollback POST returned
> `WinHttpReceiveResponse: 0x80072EE2` (POST result wall 37.5 s; JSON drill: rollback 64.8 s,
> roll-forward 133.6 s; log wait-2.2.22 wall 115.0 s). Post-rollback page checked 2.2.21 table
> 44/41; post-roll-forward 2.2.22 table 45/45; data/ACL/keys/E2a/desktop verified; previous 2.2.21
> retained. Evidence under `rollback/`.
>
> **R-3 attribution rerun (2.2.22 evidence, not a new sign-off).** `r3/run_r3.py --date 2026-12-31
> --audit --task-key r3-20261231-v222-a1`: DSH exit 0, completed,
> `R-3 2026-12-31 real DSH attribution probe (2.2.22)` on 84T, task
> `task-fe209fc2c119e368-a59ccd-9`, runs `run-1798655902674-9` / `run-1798655907968-10`, session
> `session-1`, 20 calls, 0 refusals, 74.3 s. The standard `/api/group/audit` window **FAIL**
> (fanout timeout): `rows=21 r3=20 task_rows=0 target=0 gaps=5` (`R-3-20261231/audit.json`,
> `r3-run.log`, kept as-is). 84T's local audit was read directly via its page API (200 rows,
> 263,508 B, 19 R-3 task rows) and merged target-authoritatively: `rows=19 r3=19 task_rows=19
> target=19 probe=0 gaps=0`, **14/14 checks PASS** (`R-3-20261231/r3-audit-direct.log`,
> `direct/audit.json`, `AUDIT-NOTE.md`); a second hub Activity fetch at 02:43 already returned
> target rows. The signed 2026-12-20 `R-3` **NOT RUN** row is unchanged; fanout remains advisory.
>
> **Cleanup and revocation.** `run_cleanup.py 9vh 84t` (receiver port 18999): 9VH
> `cleared_tests=12` (`task-4c718...-afded9-1..12`), 84T `cleared_tests=64`
> (`task-fe209...-a59ccd-35..98`), `kept_running=0`, `leaked=[]`, `preexisting=[]`,
> `tasks_after=[]`; page/panel present with the 2.2.22 page bytes; no failure lines. No real
> operator task was running on 9VH/84T before rollout; no real task was cleared (84T's earlier
> stuck `work.saisi.online` task from 2.2.21 was already absent before this window). Hub loopback
> clear-tests cleared 6. Probe token `release-probe-222` revoked (HTTP 200,
> `PROBE_TOKEN_REVOKE OK`, file removed); receiver stopped and port 18999 closed; **no MCP target
> call after cleanup**. Known caveat: repo `device/ops/src/release_cleanup.rs` still unregisters
> `LeadCleanup216` while this lane registered `LeadCleanup222`; earlier one-shot
> `LeadCleanup217..221` Ready registrations were observed on both devices before upgrade, and the
> post-cleanup scheduled-task list was not queried — a leftover-registration risk / candidate
> next-release fix, not claimed cleaned.
>
> **Local gates (on `dce2eb11`).** Page: typecheck PASS; `npm test` 224 files / **5167 passed / 2
> expected fail**; `npm run gate:local` **9/9** legs (local, home, states, layout, access, update,
> devices, records, en); `scripts/build-web.sh --check` PASS; `device/console-page/web/dist/index.html`
> **11,427,525 B** (11,427.53 kB / gzip 7,420.10 kB). `scripts/check.sh --fast` PASS; earlier
> local Rust runs: core 197, device 2510 plus the new `mcp/tests/records_loops.rs` 8 — full CI is
> the authority (`52801133410`, 5/5). Evidence: `/home/zss/lf-evidence/2.2.22-release/EVIDENCE.md`
> (release root `/home/zss/lf-evidence/2.2.22-release/`).
>
> **Known limits.** E2a internal trust only (no public trust; machines without the internal root
> and SmartScreen may still warn); acceptance remains the signed 2026-12-20 record — see below —
> and no full visual/a11y PASS is claimed; the `/api/group/audit` fanout is bounded (5 s overall /
> 1.5 s per peer), so Activity is advisory/partial and attribution evidence may need a direct
> target audit read (the standard 2.2.22 R-3 fanout was FAIL; the target-authoritative merge
> passed); optional workbench linkage (`RelatedRecordsChips` / `SaveAsRecordForm`) is
> implemented/tested but not mounted in `DHome`; `LeadCleanup222` scheduled-task registration may
> remain because the cleanup unregister constant is `LeadCleanup216` (earlier one-shot
> `LeadCleanup217..221` were observed; the post-cleanup list was not queried); each device keeps 4
> bounded benign probe loop reports in `loops.jsonl` (no loop-delete API); `handed_over` legacy
> records display honestly but a real legacy record still needs a legacy/debug path to appear (not
> exercised); the records page/D2/live checks do not exercise save/loop through the UI (the
> real-machine probe used the AI door and cleanup used the page operator door); docs closeout
> commit/CI: **recorded in `/home/zss/lf-evidence/2.2.22-release/EVIDENCE.md`; this file makes no
> hash claim**.

## Where the release stands

| Stream | State |
|---|---|
| **2.2.22 records/loops + page-truthfulness (current)** | Published 2026-12-31 +08; source `dce2eb11`, tag `v2.2.22`, release `504328424`, **22 assets**, E2a internal-trust signed; hub/9VH/84T on 2.2.22; group `Local` 3/3. Rollback target `2.2.21`. Details above; evidence in `/home/zss/lf-evidence/2.2.22-release/`. |
| **2.2.21 Files paging patch (rollback)** | Retained pointer/mirror/assets; **rollback target** for 2.2.22; source `ce9f3d65`, release `503276635`; page-marker table 44 keys / 41 required. |
| **2.2.20 and earlier (retained)** | Retained pointer/mirror and assets under the mirror; records are in **git history**. |
| **Withdrawn/deleted (historical)** | 2.2.13, 2.2.2, 2.1.0, 2.2.0 and 2.2.1 are historical; **git history** holds the old records. The 2.1.0 draft/tag must never be published or deployed. |

Prior releases are in **git history**; 2.2.21 is the rollback target. The release history archive is
not part of the living docs.

**Acceptance (signed 2026-12-20; unchanged at 2.2.22):** **accepted canary, PARTIAL / WAIVED** —
not a full PASS across `R-1`..`R-6`. `R-3` was NOT RUN on 2026-12-20; the 2.2.22 R-3 rerun is recorded
above and does not convert that row. `R-1` visual/serial, `R-5` scale, `S5.2` pilot and `B4`
external pilot remain waived/pending; E2b public trust, E1 landing deploy, E3 macOS and E4 cadence
remain OWNER/open. The signed 2026-12-20 report records **`R-6` SIGNED** (dated, with
waivers/known issues); `R-1` visual/serial and the independent visual/a11y audit remain
limited/waived, and no full visual/a11y PASS is claimed. The 2.2.22 checks are recorded
in `/home/zss/lf-evidence/2.2.22-release/EVIDENCE.md` and are **not a new operator sign-off**. The
signed 2026-12-20 acceptance report stays outside the repo at
`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`. Docs closeout commit/CI is
recorded in `EVIDENCE.md`; this file makes no docs-closeout hash claim.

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
screenshots, reports and scripts. The 2.2.22 evidence package stays under its evidence root.

**Signing status (2.2.22):** E2a internal-trust Authenticode signing covers the Windows payload and
`SummriseSetup-2.2.22-canary.exe`; installer CI signs and verifies the chain to the committed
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
