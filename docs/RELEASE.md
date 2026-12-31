# Release status

> **Current: v2.2.23 — workbench operation-record linkage, page transaction coverage and release-cleanup self-unregister (released and deployed 2026-12-31 +08).**
> Source `main` `2e1361aa22e162b2a462fea6376d42d33f2f20dd` (`2e1361aa`), annotated tag `v2.2.23`,
> GitHub release `504828509` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.23`;
> published `2026-12-31T02:59:32Z` = 10:59 +08, prerelease, **22 assets**, E2a internal-trust
> signed — **not public trust**). Source CI `52882379915` (5/5 jobs success); installer CI
> `52885822125` (Linux hub/broker/relay and Windows installer, both success). Source history:
> feature commit `c81517a7`, registry schema-test fix `fba6111c`, rustfmt fix `2e1361aa`; earlier
> source runs `52877237400` (one failing registry test: `records.save` optional `task_id`
> unclassified) and `52879324172` (cargo fmt) failed and were fixed before the final green run.
> Mirror `/var/lib/summrise/releases/v2.2.23/canary` (22 assets; origin URL
> `https://console.saisi.online/installers/releases/v2.2.23/canary/`); pointer
> `/var/lib/summrise/channels/release-canary.json` (sha256
> `d99eb5d0f61e1cd731349eb94d6878d4b33f01bf8ceb30f5f281192b0847a1e1`; previous
> `0bef945a2055a602afd8191ddaf2b4ac5c8a97046e064b7cce5707e8e3727297`); rollback target **`2.2.22`**
> (source `dce2eb11b2e5841602a598287ac8553e294a0b43`, release `504328424`, mirror/assets 2.2.22,
> `SHA256SUMS` in the 2.2.22 evidence root; 2.2.21 and earlier retained). `verify-release`: **67
> PASS / 0 FAIL, VERDICT=PASS**; candidate-check `CANDIDATE_OK 22 assets (8 roles; signatures
> verified)`; the installer artifact was verified 22 files byte-for-byte (`ok=22`, release
> `504828509`).
>
> **What ships.** Workbench operation-record linkage (related-record chips and save-as-record
> linked to the task), release-cleanup self-unregister with a stale `LeadCleanup*` sweep, page
> work-transaction coverage (24 → 37) and tool-count copy truth. **No protocol, mesh-topology,
> group-state or token-format change; no new AI tool.**
> - **Workbench operation-record linkage.** Task-row **档案 N** / **N record(s)** markers come
>   from one `records.list({limit:50})` seed; the selected local task's thread shows its related
>   records as chips from `records.search({task_id, limit:50})` (one call per selection, plus
>   after an operator save or inline Retry). A chip opens `#records/<id>`. **保存为操作档案** /
>   **再存一条** opens a prefilled `SaveAsRecordForm` modal (title from the task, localized
>   scenario template, steps from the plan); a save links the record to the task, shows a success
>   line with a **查看档案** link (`data-lf-record-saved`, `data-lf-record-saved-open`) and
>   refreshes the chips. The page uses a unique idempotency key per form opening
>   (`operator-task:<task_id>:<timestamp>-<nonce>`). A remote selected machine shows a static
>   local-only note and never fetches records or offers save. No polling or SSE is added for
>   records; an inline read failure offers Retry. The task thread stays read-only — no
>   pause/approval/end/retry control and no task-state change is added.
> - **`records.save` optional `task_id` (operator page only).** The schema accepts an optional
>   `task_id` (1–128 characters) only from an operator page holder: the server validates that the
>   task exists on this machine, stores `task_id`, fills `run_ids`/`client` from the task, keeps
>   `author` as operator, and refuses an AI caller supplying `task_id` with `operator_only`; an
>   unknown task is `record_invalid` (field `task_id`). AI `records.save` and `task.end({record})`
>   are unchanged (`task.end` with `task_id` is rejected).
> - **Page work-transaction coverage and copy truth.** `PAGE_REQUIRED_NO_SESSION_TOOLS` grows
>   **24 → 37** (added `memory.append/update/delete`, `records.save/update/delete/restore/get/
>   search/list/manage`, `loops.start/stop`), so a fresh page operates the records page and the
>   workbench save without relying on an earlier listed tool. Advanced tool-catalogue copy now
>   renders **49 core + 19 full = 68 advertised**, **8 operator-only/internal**, **76-tool
>   registry** (surface unchanged).
> - **Release cleanup `--task-name` and stale sweep.** `summrise-ops release-cleanup` requires
>   `--task-name NAME` (the actual registered cleanup task, e.g. `LeadCleanup223`), unregisters
>   that task, sweeps leftover `LeadCleanup*` tasks, and posts a result carrying `task_name`,
>   `unregistered`, `stale_unregistered`, `stale_remaining` and error fields; success requires
>   its own unregister and `stale_remaining == []`. The sweep is scoped to `LeadCleanup*` only.
>   First real 2.2.23 cleanup self-unregister worked (the result POST followed the unregister), so
>   the POST-first fallback was not needed.
> - **Counts and markers.** AI **49 core + 19 full = 68 advertised / 8 operator-only/internal /
>   76 registry** (unchanged). Page-marker table version **2.2.23**, **56 keys / 53 required** (new
>   `task_record_count`, `related_records`, `related_record`, `related_remote`, `save_record`,
>   `record_preset`, `record_saved`, `record_saved_open`); the 2.2.22 rollback table is **48 keys /
>   45 required**. `gate:local` has **10 legs** (new `workbench` leg; was 9).
> - **Evidence tooling (not product).** The 2.2.23 D2 check covers the fresh-page write path
>   (workbench save → chip → records delete → purge, zero residue; remote no records/loops fetch);
>   the records probe asserts the `task_id` link and uses the page local door + page txn for
>   `records.manage` purge; the R-3 tooling reads `/api/group/audit` `partial`/`unreachable`/
>   `members`, retries a partial window up to 2 times (2 s apart), and never makes a partial
>   window PASS without an explicit `--extra-raw` merge. The product fanout budget stays 1.5 s
>   per peer / 5 s overall.
>
> **Deployed.** Hub (vm2) switched to 2.2.23 `role: node`; health
> `{"status":"ok","version":"2.2.23","role":"node","scope":"local"}`, group `Local` 3/3 online,
> group policy `member_page_destructive=false`, oracle STUN target
> `100.85.163.159:34558` → `100.85.163.159:49684`; backup
> `/var/backups/summrise-pre-2.2.23-20261231T025949Z`; staged binary
> `/opt/summrise-hub/summrise-device-2.2.23` sha256
> `beb15d18f87a4fd4def63de624a281e9745594d0416d882a542c89ae9d5c5dee` (65,341,280 B); drop-in
> `70-group-host-2.2.23.conf` (old 2.2.22 drop-in backed up as `.before-2.2.23`); `HUB_SWITCH_OK`.
> 9VH and 84T both **`ROLLOUT_OK`**, `current=2.2.23 previous=2.2.22`; E2a internal root installed
> and the installed payload verified (launch/device/helper/desktop/ops); data, ACL, keys and
> workspace preserved; desktop count 5; the Setup ran from the release asset and was cleaned (84T
> kept it through the rollback drill, then cleaned it). 84T auto-updated through its scheduled
> update check (`update.applied` 2.2.22→2.2.23) right after the pointer advance, so the rollout
> preflight initially rejected it; it was rolled back to 2.2.22 and then rolled out again
> (`ROLLOUT_OK`). Files live check: 9VH `FILES_VERIFY PASS` total/rows **247/247**; 84T **1171/1171**
> (2 pages), both with the shared-root missing refusal. D2 real-browser check **PASS** both (9VH
> 144 calls, 84T 135 calls; six screenshots each: home-en, home-zh, overlay, records,
> workbench-saved, workbench-after-purge; under `device-browser-223/`): fresh-page workbench save
> created a linked record, the chip opened `#records/<id>`, delete → purge left zero residue,
> remote selection fetched no records/loops, all 8 new markers observed. Live verify:
> **`LIVE_VERIFY PASS`** (hub hard contract identity/task/title/badge/end; A1 break-glass
> stop+resume on hub/9VH/84T; A2 approval fast-fail; A3 49 core and `plugins.add` refusal; A4
> page-holder destructive denial; 9VH/84T state/page/C2/CP936; group 3/3; policy; D2 summary
> PASS).
>
> **Workbench freshness note (observed in D2, kept as a known limit).** Immediately after
> returning home from the records-page purge, the workbench kept its cached chip/count until a
> selection change, save, Retry or reload. D2 records this as `stale_before_refresh=true` and then
> proves zero residue by switching tasks and back (`refresh.method=task-switch`). There is no
> records push/poll; a page refresh or the listed actions re-read.
>
> **Real-machine records/loops probe (`records_probe_223.py`).** Save PASS both: AI
> `records.save`/`search`/`get`/`update` (rev1 → rev2), the `task_id` link asserted, a benign
> 1-iteration loop (`runs.exec` echo) reached `state=ok`, the record read from a new task, and the
> `task.end` receipt `records.for_task=1`. Verify after the rollback/roll-forward PASS both:
> record revision 2, `last_loop_state=ok`, `loops_count=5` per device, and the record/loop
> persisted across the restarts. Cleanup PASS both: delete → restore → delete → `records.manage`
> purge through the device local page door in the page's work transaction; `records.get` after
> purge is not found, remaining probe records `[]`, `task_id` link asserted. The first cleanup
> attempt hit `txn_already_open` because the freshly opened page already held a page transaction;
> the evidence script was fixed to borrow the page's txn from the error's structuredContent, and
> the rerun passed (evidence-only fix). Each device keeps 5 bounded probe loop reports in
> `loops.jsonl` (no loop-delete API).
>
> **Device rollback drills (2.2.23 → 2.2.22 → 2.2.23; PASS on both after retry on 84T).** 9VH
> passed first try: rollback POST transport error `WinHttpReceiveResponse: 0x80072EFE` (wall 9.1 s)
> while health/install confirmed 2.2.22; roll-forward wait 48.7 s; final `current=2.2.23
> previous=2.2.22`; post-rollback page 2.2.22 (48/45), post-roll-forward 2.2.23 (56/53); data,
> ACL, keys, E2a and desktop verified. 84T's full drill passed on retry 2: the first attempt's
> rollback POST returned `0x80072EE2` (36.2 s) but the device auto re-applied 2.2.23 on the next
> start (`update.check`/`update.applied`) before the post-rollback inspection, so that attempt
> reported FAIL honestly; retry 1 was refused `502 rollback_failed` because the launcher could not
> copy `data\record.db-shm` (locked by a running process, os error 33); retry 2 rolled back
> (`0x80072EE2`, wall 41.2 s, wait 2.2.22 ok), rolled forward (wait 85.7 s) and passed with
> `current=2.2.23 previous=2.2.22` and data/ACL/keys/E2a verified. The auto re-update race and the
> intermittent locked `record.db-shm` rollback failure are recorded as reliability follow-ups, not
> product regressions introduced by 2.2.23 (the `record.db` is the existing bus SQLite file; the
> rollback path copies data while the WAL shm can be locked).
>
> **R-3 attribution rerun (2.2.23 evidence, not a new sign-off).** `R3_RUN OK` 2026-12-31: title
> `R-3 2026-12-31 real DSH attribution probe (2.2.23)`, task
> `task-fe209fc2c119e368-d1eda1-7`, audit window rows=23, r3=22, task_rows=21, target=21, probe=0,
> gaps=0. Audit attempt 1 was `partial=true` with 84T `timeout` and `target_rows_missing`; the
> retry tooling retried 2 s apart and attempt 2 was complete (`partial=false`,
> `unreachable=[]`). The standard window is **PASS** with **15/15 checks** (the 14 attribution
> checks plus `group_window_complete`), and no explicit `--extra-raw` target-authoritative merge
> was needed. The signed 2026-12-20 `R-3` **NOT RUN** row is unchanged; fanout remains advisory.
>
> **Cleanup and revocation.** Cycle 1 `run_cleanup.py 9vh 84t` (receiver port 18999): 9VH cleared
> **10** ended probe tasks, 84T cleared **11**; both `task_name=LeadCleanup223`,
> `unregistered=true`, `stale_remaining=[]`, `unregister_error`/`stale_error` null,
> `stale_unregistered=['LeadCleanup217'..'LeadCleanup222']` (the 2.2.22 leftover registrations were
> swept), `leaked=[]`, `preexisting=[]`; hub loopback clear-tests cleared **6**. Probe token
> `436dcc0d…` revoked (`PROBE_TOKEN_REVOKE OK`). The first records-probe cleanup attempt failed on
> page `txn_already_open`; after the evidence-script fix it passed on both devices and created new
> probe tasks, so cycle 2 `run_cleanup.py 9vh 84t` cleared **6** on each device (hub **0**), again
> `unregistered=true`, `stale_remaining=[]`, `stale_unregistered=[]`, `leaked=[]`; 84T preserved a
> preexisting real operator task `task-fe209fc2c119e368-d1eda1-12` (running; client
> `work.saisi.online`), reported as `preexisting`, proving real work is not cleared. The second
> probe token `8ec44902…` was revoked; the receiver was stopped and port 18999 closed;
> `probe-token.txt` was removed; **no MCP target calls were made after each cleanup started**.
>
> **Local gates (on `2e1361aa`).** Page: typecheck PASS; `npm test` **225 files, 5187 passed + 2
> expected fail**; `npm run gate:local` **10/10** legs (local, home, states, layout, access, update,
> devices, records, workbench, en); `scripts/build-web.sh --check` PASS;
> `device/console-page/web/dist/index.html` **11,438.82 kB** (build output; 11,438,816 B on disk,
> live page 11,438,803 B). `scripts/check.sh --fast` exit 0; targeted Rust: `summrise-core`
> records 4 passed, `summrise-device` records 81 passed, `summrise-ops` 98 passed; `tools/release`
> 48 tests OK; page-markers `--require all` 53 required OK; `check-inputs.sh --package-only`
> 153 PASS. Full source CI `52882379915` 5/5 green (device Linux 2510+ tests, Windows lifecycle,
> console web, desktop electron, landing); installer CI `52885822125` 2/2 green. Evidence:
> `/home/zss/lf-evidence/2.2.23-release/EVIDENCE.md` (release root
> `/home/zss/lf-evidence/2.2.23-release/`).
>
> **Known limits.** E2a internal trust only (no public trust; machines without the internal root
> and SmartScreen may still warn); acceptance remains the signed 2026-12-20 record — see below —
> and no full visual/a11y PASS is claimed. Workbench chip/count freshness: after a records-page
> delete/purge the cached chip/count stays until a selection change, save, Retry or reload (no
> records push/poll). 84T rollback reliability: the lock on `record.db-shm` can make a rollback
> attempt return `502 rollback_failed` and need a retry, and an on-start update check can
> re-apply the pointer release before inspection; record as a reliability follow-up, not a 2.2.23
> regression. Each device keeps 5 bounded probe loop reports in `loops.jsonl` (no delete API);
> `handed_over` legacy records still need a legacy/debug path to appear (not exercised); the
> `/api/group/audit` fanout stays at 1.5 s per peer / 5 s overall (Activity is advisory/partial;
> the R-3 retry tooling handles a partial window), and the product fanout budget is not changed.
> Docs closeout commit/CI: **recorded in
> `/home/zss/lf-evidence/2.2.23-release/EVIDENCE.md`; this file makes no hash claim**.

## Where the release stands

| Stream | State |
|---|---|
| **2.2.23 workbench operation-record linkage + cleanup self-unregister (current)** | Published 2026-12-31 +08; source `2e1361aa`, tag `v2.2.23`, release `504828509`, **22 assets**, E2a internal-trust signed; hub/9VH/84T on 2.2.23; group `Local` 3/3. Rollback target `2.2.22`. Details above; evidence in `/home/zss/lf-evidence/2.2.23-release/`. |
| **2.2.22 records/loops + page-truthfulness (rollback)** | Retained pointer/mirror/assets; **rollback target** for 2.2.23; source `dce2eb11`, release `504328424`; page-marker table 48 keys / 45 required. |
| **2.2.21 and earlier (retained)** | Retained pointer/mirror and assets under the mirror; records are in **git history**. |
| **Withdrawn/deleted (historical)** | 2.2.13, 2.2.2, 2.1.0, 2.2.0 and 2.2.1 are historical; **git history** holds the old records. The 2.1.0 draft/tag must never be published or deployed. |

Prior releases are in **git history**; 2.2.22 is the rollback target. The release history archive is
not part of the living docs.

**Acceptance (signed 2026-12-20; unchanged at 2.2.23):** **accepted canary, PARTIAL / WAIVED** —
not a full PASS across `R-1`..`R-6`. `R-3` was NOT RUN on 2026-12-20; the 2.2.23 R-3 rerun is recorded
above and does not convert that row. `R-1` visual/serial, `R-5` scale, `S5.2` pilot and `B4`
external pilot remain waived/pending; E2b public trust, E1 landing deploy, E3 macOS and E4 cadence
remain OWNER/open. The signed 2026-12-20 report records **`R-6` SIGNED** (dated, with
waivers/known issues); `R-1` visual/serial and the independent visual/a11y audit remain
limited/waived, and no full visual/a11y PASS is claimed. The 2.2.23 checks are recorded
in `/home/zss/lf-evidence/2.2.23-release/EVIDENCE.md` and are **not a new operator sign-off**. The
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
screenshots, reports and scripts. The 2.2.23 evidence package stays under its evidence root.

**Signing status (2.2.23):** E2a internal-trust Authenticode signing covers the Windows payload and
`SummriseSetup-2.2.23-canary.exe`; installer CI signs and verifies the chain to the committed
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
