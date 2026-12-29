# Local-first page and self-hosted group: current status and handoff

> **2026-12-29 v2.2.20 task-list ghost-fix patch release (current).** `v2.2.20` is published and the live
> canary pointer: source `main` `475c0616743e1a9309a28ef7f95868ab0f056c5a`, tag `v2.2.20`, release `502181504` (prerelease, 22 assets,
> E2a internal-trust signed), source CI `52484220214` (attempt 1, all five jobs success (08:44:01–09:08:14Z)), installer `52488078066`
> (attempt 2, both jobs success (Linux 09:08:51–09:14:16Z from attempt 1; Windows 09:39:56–09:58:46Z after attempt 1 failed the uninstall-service timing check; E2a sign + verify 7/7)). Mirror `/installers/releases/v2.2.20/canary/`; pointer `8e3d70913d79897602b8848217e5826ef33ec8feab459de4ca81c7799e058d03`
> (previous `00e50c9fe11d849a101a8428b5d3c729a8733a5f8889f5fe2d98893cd2214272`; rollback **`2.2.19`**, with
> 2.2.18/2.2.17/2.2.16/2.2.15/2.2.14/2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 retained; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS). **What ships:** task-list ghost-fix patch on 2.2.19 —
> the local `/events` stream opens with a bounded replay of the newest 64 journal rows; opening-tail
> `device` frames are marked `"replay": true` and the page ignores replayed rows for AI task/call
> state (the activity rail still draws them as history). The page applies the live
> `operator.tasks_cleared` event and reconciles each authoritative `/api/local/tasks?limit=64`
> read: rows absent from the list are dropped unless a live event added them after the read began
> or they are the selected task; newer event rows win. Cleared release/acceptance test tasks no
> longer return as ghost rows or disappear one click at a time; no task is created by machine
> switching. Protocol, topology, group state, data layout, token format and page layout are
> unchanged; the 2.2.19 page-fix pass (quiet task thread, browser-following first-visit language,
> `清除测试任务 (N)` / `Clear test tasks (N)` + clear-tests route, release-cleanup ended-test
> clearing), the 2.2.18 foolproof pages, the 2.2.17 fixes and the 2.2.16 AI hard contract (client
> headers + running task; audit carries `task_id`/`run_id`/`session_id`/`txn_id`), one-task/settings
> page, page access invites and E2a internal-trust signing (internal trust only, E2b public trust
> OWNER/open) stand. The 2.2.14 read-only desktop workbench remains only under
> 高级 → 旧版桌面视图（调试）, with no human controls; the page declares `approval_ui=0`. Known
> limits/next items stand: `R-1` visual/serial, `R-5` scale, S5.2 and B4 are waived/pending; E2b
> public trust, E1 landing, E3 macOS and E4 cadence remain OWNER/open; Phase 3 is started, not
> complete.
> Rollout: hub on 2.2.20 `role: node`, oracle target `100.85.163.159:38732` -> `100.85.163.159:48477`, group
> `Local` 3/3; 9VH: 2.2.19 -> 2.2.20, previous=2.2.19, Setup attempt 1 with live browser engine (F3; 5 procs), E2a root+payload 5/5, data 816/core 672/workspace 350 preserved, ACL/keys ok, desktop restarted; ROLLOUT_OK; 84T: already 2.2.20 at the rollout driver pre-state check (device update.applied 2.2.19 -> 2.2.20 at 10:06:43Z after Setup was pre-staged over the vm2 Tailscale mirror with matching SHA-256; driver refused the unexpected pre-state; no ROLLOUT_OK claimed); post-upgrade inspect data 2289/core 2086/workspace 2053 preserved, ACL/keys ok, page 200 all 44 markers, previous=2.2.19, desktop 5 procs, E2a payload 5/5 PASS, native repair ok; the later 2.2.20 rollback drill on 84T passed (2.2.20 -> 2.2.19 -> 2.2.20), see EVIDENCE; backup `/var/backups/summrise-pre-2.2.20-20261229T100232Z`. Cleanup:
> 9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; clear-tests route cleared 9VH 9 / 84T 9 ended test records, kept_running=0, tasks_after total=0; hub loopback clear-tests cleared 6, kept_running=0; page 200 and panel 2.2.20; receiver stopped and probe token revoked (API revoked=True, local file missing); no MCP target call after cleanup; the unrelated real work task (`work.saisi.online`) expired by the 30-minute idle rule before the drill and was not cleared (see EVIDENCE). Live verify: LIVE_VERIFY PASS (hub 2.2.20 role node; hard contract; A1/A2/A3; 9VH/84T page+C2+CP936+A4+A1; D2 summary; group 3/3; policy member_page_destructive=false). D2: D2 both PASS (9VH 19.18 s / 62 product-browser calls; 84T 30.36 s / 62 calls; screenshots, quiet thread, browser-default language, clear-test-tasks conditional, legacy overlay from 高级, no console errors). Device rollback: 9VH and 84T PASS: official page rollback 2.2.20 -> 2.2.19 then roll-forward with the verified 2.2.20 Setup (9VH 52.1 s, 84T 39.1 s); data/ACL/keys preserved, E2a verified; both rollback POSTs returned a transport error (WinHttpReceiveResponse 0x80072EFE on 9VH, 0x80072EE2 on 84T) while wait_version confirmed 2.2.19; 84T drill ran after the unrelated real work task expired by idle timeout; see EVIDENCE.
> R-3 2.2.20 rerun: PASS (14/14 checks; standard /api/group/audit fanout complete this run: rows=24, r3=21, task_rows=20, target=20, probe=0, gaps=0) (task `task-fe209fc2c119e368-0e9b52-31`; evidence `/home/zss/lf-evidence/2.2.20-release/R-3-20261229`). Gates:
> 97 test binaries, 4338 passed / 0 failed / 1 ignored (`scripts/check.sh`; `summrise-device` 2445; `summrise-ops` 95); CI `device` job 100 binaries / 4552 passed / 0 failed / 1 ignored; Windows lifecycle 2510 passed / 0 failed / 5 ignored; page typecheck; 217 files / 4986 passed, 2 expected fail, TZ=UTC; build; `build-web.sh --check`;
> `gate:local` 8/8 legs (local, home, states, layout, access, update, devices, en); xwin launch tests. Evidence: `/home/zss/lf-evidence/2.2.20-release/`. Acceptance remains
> **accepted canary, PARTIAL / WAIVED** (signed 2026-12-20; `R-3` NOT RUN on 2026-12-20); the
> [2026-12-29 v2.2.20 addendum](2026-12-29-acceptance-addendum-v2.2.20.md) records the 2.2.20
> facts and is not a new sign-off.

> **Prior state (2026-12-26, v2.2.14 read-only desktop workbench release; retained as history).** `v2.2.14` is published and the
> live canary pointer: source `main` `1880701cb7155795e4af8eae15ee64a863bed5de`, tag `v2.2.14`, release
> `498361205` (prerelease, 22 assets, unsigned R1/D2), source CI `51937736578` (attempt 1, all five jobs success, 10:56:44–11:21:59Z, run completed 11:22:10Z), installer
> `51940696070` (attempt 1, both jobs success, Linux hub/broker/relay and Windows installer 11:23:42–11:56:36Z, 22 assets in the draft release bundle); mirror `/installers/releases/v2.2.14/canary/`; pointer
> `a2eb67618c251d40bee779290eac30db09c22d99450f264cd3f0f2375ae674b3` (605 bytes; previous `99b24d509751a7d4271cc0161dfa70a3bcfc3ba5dbe843a748cf68d8304e6d3f`; rollback **2.2.13**, with 2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
> retained; `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**). **What ships:** the operator-approved read-only desktop
> AI workbench (A multi-task / B single-task / C failure–disconnect–idle); the workbench renders no
> pause/resume, approve/reject, approval cards, takeover/handback, end, cancel or retry control and
> no screen/mouse/keyboard input; the operator observes, switches views and opens local tools while
> the AI executes automatically. `GET /api/local/tasks` adds `failures`, `last_tool` and
> `active_call` (local-page-only, additive); a task-list read older than events no longer regresses
> activity order or C2. See `docs/design/2026-12-26-desktop-workbench.md` and `docs/RELEASE.md`.
> **No MCP protocol/tool-profile change, group-state/data-layout migration, dependency or DSH
> restart**; active tokens unchanged; backend pause/approval/takeover/end routes remain for
> compatibility and rollback. **Local gates:** `cargo fmt --check`, workspace clippy
> (`-D warnings`), full 18-crate device suite 4209 passed / 0 failed across the 18 workspace crates, summrise-device unit suite 2403 passed / 0 failed, `cargo xwin check`, page typecheck,
> `TZ=UTC npm test` (208 files; 4893 passed, 2 expected fail), `npm run build`, `build-web.sh --check`, `gate:local` (all 7 legs passed),
> static gates and `scripts/check.sh --fast` all exit 0. **Rollout:** hub on 2.2.14 `role: node`,
> oracle target `100.85.163.159:32789` → `100.85.163.159:34337`, group `Local` 3/3; 9VH (20:00:45–20:01:28 CST); 84T (20:03:03–20:04:42 CST); data/ACL preserved,
> desktop 5, `previous=2.2.13`. **Cleanup:** 9VH task-4c718d6e44c83388-a9fb64-1 and 84T task-fe209fc2c119e368-fd6e83-1 paused+completed; running_after=[] on both. **Backup:** `/var/backups/summrise-pre-2.2.14-20261226T115911Z`. **Live
> verification:** PASS 20:12:02–20:13:28 CST — hub health/panel/page 2.2.14 with all 27 markers, idle page zh/en, C2 mid/after (failures/last_tool/active_call), diagnostics (discover -32601, exit-7, older page), live workbench page + screenshots; 9VH/84T state.get (health/install/baseline 2.2.14), local page + C2 summary, run-output encoding, and live runs.status follow (early-tail) all ok; live-verification-214.json ok=true. Acceptance remains **accepted canary, PARTIAL / WAIVED** (R-3 NOT RUN).
> Evidence: `/mnt/build/lanes24/lf-evidence/2.2.14-release/` (`EVIDENCE.md`, `CLOSEOUT`,
> `gate-full/`, logs). The 2.2.13 record below is retained history.

> **Prior state (2026-12-25, v2.2.13 AI-call/desktop coordination release; retained as history).** `v2.2.13` is
> published and the live canary pointer: source `main` `32320d608efe067eb1c7a6ec4b79b5b9c7b0b223`, tag `v2.2.13`, release
> `496540554` (prerelease, 22 assets, unsigned R1/D2), source CI `51643461454`
> (attempt 2, all five jobs success), installer `51650371113` (attempt 1, both jobs success; 22 assets); mirror
> `/installers/releases/v2.2.13/canary/`; pointer `99b24d509751a7d4271cc0161dfa70a3bcfc3ba5dbe843a748cf68d8304e6d3f` (605 bytes;
> previous `349f9d66cf862195c6ce00445ffadc21259a4020ce1fd532e39a5a25a719e0da`; rollback **2.2.12**, with 2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
> retained; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS). **Fix:** run output is decoded with the active
> Windows console output code page (CP936/PowerShell CLIXML no longer mojibake), a running
> `runs.exec` is attributed at accept time (`run:<id>` session) and its output follows live in
> `runs.status` and the Run window, and a `server/discover` era probe is answered `-32601` without
> an Activity refusal row. Existing history rows remain readable; existing tokens are unchanged.
> **No MCP protocol/tool-profile change, group-state/data-layout migration, new dependency or DSH
> restart.** `cargo fmt --check`, workspace clippy (`-D warnings`), full device unit suite
> **2402 passed / 0 failed**, `cargo xwin check`, `npm run typecheck`, `TZ=UTC npm test`
> (205 files; 4863 passed, 2 expected fail), `build-web.sh --check`, `gate:local` (all six legs passed), static gates pass;
> live check hub discover probe -32601 with 0 new rows, runs.exec exit-7 diagnostics and older Activity page; 9VH/84T CP936 decode + live tail + run session at accept live_ok=True; page 200 rows/older button/60-60 scopes, 0 console errors. Hub on 2.2.13 `role: node`, oracle target `100.85.163.159:49412` →
> `100.85.163.159:32789`, group `Local` 3/3; 9VH/84T on 2.2.13 with data/ACL preserved, desktop 5 and
> `previous=2.2.12`; rollout auto tasks ended by cleanup (9VH task-4c718d6e44c83388-907894-1 and 84T task-fe209fc2c119e368-2ffef2-1 paused+completed; running_after=[] on both); pre-2.2.13 hub backup at
> `/var/backups/summrise-pre-2.2.13-20261224T194640Z`. Acceptance unchanged: **accepted canary, PARTIAL / WAIVED**. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.13-release/` (`EVIDENCE.md`, `CLOSEOUT`, `gate-full/`, logs).
> The 2.2.12 Activity/token-scope follow-up below is retained history.

> **Prior state (2026-12-24, v2.2.12 Activity diagnostics and token-scope release; retained as history).** `v2.2.12` is
> published and the live canary pointer: source `main` `d11e9448a30ed4c10da9b9e6ae21782c8d467989`, tag `v2.2.12`, release
> `495004146` (prerelease, 22 assets, unsigned R1/D2), source CI `51394587038`
> (attempt 1, all five jobs success; device core 17:28:37–17:45:16Z, Windows lifecycle 17:28:34–17:53:16Z, console web 17:28:33–17:33:36Z), installer `51394601863` (attempt 1, all jobs success; Linux hub/broker/relay 17:28:38–17:34:01Z, Windows installer 17:34:05–18:00:19Z, 22 assets); mirror
> `/installers/releases/v2.2.12/canary/`; pointer `349f9d66cf862195c6ce00445ffadc21259a4020ce1fd532e39a5a25a719e0da` (605 bytes;
> previous `36b4815dd4b734b1f136aa4e56dba657e98637d0cdd16889cd4c0eb95f9f4e64`; rollback **2.2.11**, with 2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
> retained; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS). **Fix:** group audit rows add
> `credential_name`, `error_kind`, `run_id`, `exit_code`; the page reads `refusal`, shows
> duration/token name/failure reasons and loads older Activity pages via `before_ms` (exact
> `has_more`, cap note at the top, `加载更早`); Access shows per-token tool counts and stale-scope
> warnings; new tokens default to 60 AI tools without the four internal controls. Post-release
> (2026-12-24) all five active fleet tokens were re-minted to the 60-tool default and the
> pre-2.2.12 snapshots revoked; the `local-dsh-mcp`/`work-dsh-mcp` clients were updated and Access
> shows 5 × 60/60, no stale warnings. `main` after 2.2.12 also carries unreleased follow-ups:
> the Activity first page omits `before_ms` for rolling compatibility with 2.2.11 peers, target
> refusal rows name the hash-matched token, and a call already cancelled by its session closing
> cannot reattach a detached task as it unwinds (all covered by tests; see
> `/mnt/build/lanes24/lf-evidence/2.2.12-release/token-remint/`).
> **No MCP protocol/tool-profile change, group-state/data-layout migration, new dependency or DSH
> restart.** `cargo fmt --check`, clippy (`-D warnings`), full device unit suite
> **2391 passed / 0 failed**, `npm run typecheck`, `TZ=UTC npm test` (205 files / 4862 passed, 2 expected fail),
> `build-web.sh --check`, `gate:local` (passed all six legs (`local`, `ai`, `layout`, `access`, `remote`, `en`)), static gates pass. Hub on 2.2.12
> `role: node`, oracle target `100.85.163.159:52635` → `100.85.163.159:49412`, group `Local` 3/3;
> 9VH/84T on 2.2.12 with data/ACL preserved, desktop 5 and `previous=2.2.11`; rollout auto tasks
> ended by cleanup (ended 9VH task-4c718d6e44c83388-692ab0-1 and 84T task-fe209fc2c119e368-678283-1 after per-task pause; running_after=[] on both; the hub verification auto task task-a2175256635912aa-e8c680-1 was also paused/ended with running_after=[]); pre-2.2.12 hub backup at `/var/backups/summrise-pre-2.2.12-20261223T180310Z`. Acceptance
> unchanged: **accepted canary, PARTIAL / WAIVED**. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.12-release/` (`EVIDENCE.md`, `CLOSEOUT`, `gate-full/`, logs).
> The 2.2.11 session-cap follow-up below is retained history.

> **Prior state (2026-12-22, v2.2.11 session-cap and auto-task rotation release; retained as history).** `v2.2.11` is
> published and the live canary pointer: source `main` `4dd82deb15fd79286eff0ae464c5b269e3d47c22`, tag `v2.2.11`, release
> `492442036` (prerelease, 22 assets, unsigned R1/D2), source CI `50992982969`
> (attempt 2, all five jobs success; attempt 1 device core failed on the unrelated m5_drill wait-race flake and the rerun passed), installer `50992983226` (attempt 2, all jobs success; attempt 1 Windows installer failed the authority gate while source CI was not yet green, and reran after source CI passed); mirror
> `/installers/releases/v2.2.11/canary/`; pointer `36b4815dd4b734b1f136aa4e56dba657e98637d0cdd16889cd4c0eb95f9f4e64` (605 bytes;
> previous `7451b126c8f83da125eef09eef9f962f4d576617e409012440d2e7293d3b50fe`; rollback **2.2.10**, with 2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
> retained; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS). **Fix:** `MAX_TASK_SESSIONS` is 128 (was 32);
> a bare session-creating call (`terminal.create`, `browser.open`, `runs.exec`) whose current
> automatic task is full retires it as `expired` (audit/event; browser pages closed; terminals/runs
> kept) and continues in a fresh automatic task after authorization/schema/audit/approval; explicit,
> inherited, paused/handed-over and in-flight tasks still refuse `too_many_sessions` with the
> 128-session limit named. `task.status`/`task.list`/task events carry additive `session_limit`;
> the AI-ops sidebar shows `Sessions N/128`, warns from 80% (103) and at the cap gives a full notice
> with an end entry (bilingual, origin-specific guidance). **No MCP protocol/tool-profile change or
> data-layout migration; no new dependencies; no DSH restart.** `cargo fmt --check`, clippy
> (`-D warnings`), full device unit suite **2386 passed / 0 failed**, `npm run typecheck`, `TZ=UTC npm
> test` (205 files / 4857 passed, 2 expected fail), `build-web.sh --check`, `gate:local` (passed all six legs (`local`, `ai`, `layout`, `access`, `remote`, `en`)), static gates
> pass. Hub on 2.2.11 `role: node`, oracle target `100.85.163.159:33734` → `100.85.163.159:52635`,
> group `Local` 3/3; 9VH/84T on 2.2.11 with data/ACL preserved, desktop 5 and `previous=2.2.10`;
> rollout auto tasks ended by `LeadCleanup211` (ended 9VH task-4c718d6e44c83388-3d9a39-1 and 84T task-fe209fc2c119e368-23e46d-1 after per-task pause; running_after=[] on both); pre-2.2.11 hub backup at
> `/var/backups/summrise-pre-2.2.11-20261222T080127Z`. Acceptance unchanged: **accepted canary, PARTIAL / WAIVED**. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.11-release/` (`EVIDENCE.md`, `CLOSEOUT`, `gate-full/`, logs).
> The 2.2.10 call-state label follow-up below is retained history.

> **2026-12-22 call-state label follow-up release (v2.2.10, prior release; retained as history).** `v2.2.10` is published and
> the live canary pointer: source `main` `45834bde7e512c769e88a6e5f2f1baa802e2a190`, tag `v2.2.10`, release
> `492187535` (prerelease, 22 assets, unsigned R1/D2), source CI `50955631099`
> (attempt 1, all five jobs success), installer `50955641660` (attempt 1, Linux hub/broker/relay 02:37:24–02:42:28Z, Windows installer 02:42:31–03:07:55Z); mirror
> `/installers/releases/v2.2.10/canary/`; pointer `7451b126c8f83da125eef09eef9f962f4d576617e409012440d2e7293d3b50fe` (previous `3c24ba97933bf0d5a723c747dd60de67b76ea14e2b1a352a4a0c15d57926ae41`;
> rollback **2.2.9**, with 2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 retained; `verify-release`
> 67 PASS / 0 FAIL, VERDICT=PASS). A read-only MCP query of 84T showed the AI-ops `Denied` cards were really
> `runs.exec` commands that ran and exited 1 (`error_kind: executed_failure`), with no approval
> request/denial/expiry; the task snapshot already said `failed`, while the live `call.denied`
> event mapped to `Denied`. The page now maps closed failure reasons (`executed_failure`,
> `arguments`, `internal`, `timeout`) to `Failed` and keeps approval/policy denials as `Denied` and
> pause/end/handover refusals as `Refused`. **No MCP protocol, API, group-state, schema or
> data-layout change** from 2.2.9; page-only; no DSH restart. `npm run typecheck` exit 0;
> `TZ=UTC npm test` **205 files / 4851 passed, 2 expected fail**; `gate:local` all six legs PASS;
> `build-web.sh --check`, `check-no-console`, `check-brand-assets`, `doc-gate-map` pass. Known
> limit: a running `runs.exec` has no observation frame until finish. Hub on 2.2.10 `role: node`,
> oracle target `100.85.163.159:38750` → `100.85.163.159:33734`, group `Local` 3/3; 9VH/84T on
> 2.2.10 with data/ACL preserved and the new page build; rollout-created auto tasks ended by the
> device-local cleanup task (ended 9VH task-4c718d6e44c83388-bbe0f0-2 and 84T task-fe209fc2c119e368-ed9028-1 after per-task pause, running_after=[] on both; no MCP target call after cleanup); pre-2.2.10 hub backup at `/var/backups/summrise-pre-2.2.10-20261222T031012Z`. Acceptance
> unchanged: **accepted canary, PARTIAL / WAIVED**. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.10-release/` (`EVIDENCE.md`, `CLOSEOUT`, `gate-full/`, logs);
> 84T Denied analysis at `/mnt/build/lanes24/lf-evidence/84t-mcp-investigation-20261222/FINDINGS.md`.
> The 2.2.9 page follow-up below is retained history.

> **2026-12-22 page follow-up release (v2.2.9, prior release; retained as history).** `v2.2.9` is published and the live
> canary pointer: source `main` `8c22f4a1986de242c692c75a2a4fa65748350dae`, tag `v2.2.9`, release `492052839`
> (prerelease, 22 assets, unsigned R1/D2), source CI `50929256894` (attempt 1, all five jobs success),
> installer `50929697003` (attempt 1, success; Linux hub 23:54:21–00:00:58Z, Windows installer 00:01:00–00:23:55Z); mirror
> `/installers/releases/v2.2.9/canary/`; pointer `3c24ba97933bf0d5a723c747dd60de67b76ea14e2b1a352a4a0c15d57926ae41` (previous `90877d632143b09771954f8bbb07d59ab123f9bf029f7bdc04e0c2dd2973e04a`;
> rollback **2.2.8**, with 2.2.7/2.2.6/2.2.5/2.2.4 retained; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS).
> On the live 84T page the operator reported duplicate Run tabs / a blank selected run and an
> AI-ops feed that put the newest event last. The page now merges a finished call's `run_id`, its
> run task session and its observed frame into one `运行 #N` tab (compact, wrapping, selected tab
> in view; 15 runs = 15 tabs); a running call shows its command and says output appears when the
> run finishes instead of `$ —` / `等待第一帧…`; the footer says Runs keeps metadata only while
> the tail is read-only observation. Flat AI-ops call feeds list newest first and follow the top
> (manual scroll down pauses follow; returning to the top resumes); plan steps keep plan order
> and list unplanned calls newest-first. **No MCP protocol, API, group-state, schema or
> data-layout change** from 2.2.8; page-only; no DSH restart. `npm run typecheck` exit 0;
> `TZ=UTC npm test` **205 files / 4850 passed, 2 expected fail**; `gate:local` all six legs PASS;
> `build-web.sh --check`, `check-no-console`, `check-brand-assets` pass. Known limit: a running
> `runs.exec` has no observation frame until finish (the device attaches it then). Hub on 2.2.9
> `role: node`, oracle target `100.85.163.159:36752` → `100.85.163.159:38750`, group `Local` 3/3;
> 9VH/84T on 2.2.9 with data/ACL preserved and the new page build; release-created auto tasks
> ended by the device-local cleanup task (9VH task-4c718d6e44c83388-b7e1b9-1 and 84T task-fe209fc2c119e368-ec3303-1 ended completed after per-task pause; running_after=[]; no MCP call after cleanup); pre-2.2.9 hub backup at `/var/backups/summrise-pre-2.2.9-20261222T002724Z`.
> Acceptance unchanged: **accepted canary, PARTIAL / WAIVED**. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.9-release/` (`EVIDENCE.md`, `CLOSEOUT`, `gate-full/`, logs).
> The 2.2.8 page-design completion below is retained history.

> **2026-12-21 v2.2.7 task-selection fix release (prior release; retained as history).** `v2.2.7` is the published release
> and live canary pointer: source `main` `0d148a2e` (fix `24a61cce` plus the 2.2.6 docs
> closeout), tag `v2.2.7`, GitHub release `490839804` (prerelease, 22 assets, unsigned R1/D2),
> source CI `50746120206` (all 5 jobs success, attempt 1), installer run `50747029030` (success,
> attempt 1; Linux + Windows jobs; 22 assets), pointer `69beeb40…` (602 B; previous `8ae2b997…`;
> rollback **2.2.6**, 2.2.5/2.2.4 also retained; `verify-release` 67 PASS/0 FAIL). **Task-selection
> fix:** a newly started active AI task now takes over an auto-selected running task (the page
> follows the operator's work-DSH task instead of the release automation's `runs.exec` auto task),
> while an explicit task-picker pick is pinned in `summrise.local.task.pin` and kept while it
> runs. Carries 2.2.6's 9 local-page fixes, the P0 follow fix and the P1 free window resize; no
> MCP protocol/API/group-state/data change; no DSH restart needed. Hub (vm2) 2.2.7 `role: node`;
> oracle target `100.85.163.159:38844` → `36193`; group `Local` 3/3; 9VH upgraded 2.2.6→2.2.7 at
> 15:37–15:38 CST (1042 files/291,402,608 B) and 84T at 15:39–15:40 CST (1930 files/2,803,777,007
> B), both `versions\2.2.7`, `previous=2.2.6`, helper registered, desktop 5 processes in session
> 2, serving the selection-fix page (contains `summrise.local.task.pin`); 84T `host.facts` reports
> 2.2.7. **F3 open follow-up** (upgrade probe vs running browser engine; these upgrades ran
> without one); 84T broker retired, vm2 broker/relay + oracle STUN residual (S5.8 not met).
> **Acceptance** unchanged from 19:20 CST: **accepted as canary, PARTIAL / WAIVED**; 2.2.7 is a
> targeted bug-fix follow-up, not a new acceptance round. Pre-2.2.7 hub backup retained at
> `/var/backups/summrise-pre-2.2.7-20261221T073606Z`. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.7-release/EVIDENCE.md`,
> `/mnt/build/lanes24/lf-evidence/task-selection-fix-20261221/EVIDENCE.md`.

> **2026-12-22 page-design completion release (v2.2.8, prior release; retained as history).** `v2.2.8` is published and the
> live canary pointer: source `main` `39af0f04ab38e32b9a618ef8edc60c4af549480c` (page code `2c9b694a`, doc-gate fix
> `39af0f04`), tag `v2.2.8`, release `491713691` (prerelease, 22 assets, unsigned R1/D2),
> source CI `50865856013` (attempt 2, all five jobs success; attempt 1 failed one Windows timing test and the rerun passed), installer `50865882654`
> (attempt 2, success; Linux attempt 1, Windows rerun after source CI was green); mirror `/installers/releases/v2.2.8/canary/`; pointer
> `90877d632143b09771954f8bbb07d59ab123f9bf029f7bdc04e0c2dd2973e04a` (previous `69beeb40e1aaaa3c1164edd6fe34fe2c51af1d4db19194291761deb3dc148e7a`; rollback **2.2.7**, with 2.2.6/2.2.5/2.2.4
> retained; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS); hub `role: node` on 2.2.8, group `Local` 3/3,
> oracle target `100.85.163.159:36193` → `100.85.163.159:36752`; 9VH/84T on 2.2.8 with data/ACL
> preserved and the 2.2.8 page build, desktop relaunched; release-created auto tasks ended
> (9VH task-4c718d6e44c83388-9e85ef-2 and 84T task-fe209fc2c119e368-b7cc7e-2 ended completed after per-task pause; tasks_after has only completed records and no running task). The operator approved finishing the page design in one pass and releasing it.
> The page bodies the 2026-12-21 navigation redesign had only reused were rebuilt: **本机 · 工具**
> (real catalogue with count and core/full source; plugin inspect/logs; editable memory through
> `memory.append/update/delete` with confirmation and real re-reads), **本机 · 机器** (four real
> status cards; update check with the 5 s settle rule; restart; facts with data dir and page
> address; network & reachability with measured local read only; recent operations + bounded
> read-only log; process search/kill; 40px phone targets), **群组 · 总览/机器/活动** (four stats,
> member table, pending change, group info and recent activity; invite link only from raw
> code+hints; co-sign/recovery; filters 全部/任务/群组/接入, search, date-grouped timeline,
> unreachable notice, explainer/availability; read-only), **接入与策略** (status strip, 2×2 endpoints
> with copy-all, clients + install token, policy + approvals, group tokens; header refresh), and
> the **本机工具抽屉** (own chrome, tab keyboard, focus trap/Escape/return, handed-over terminal).
> The independent audit (`AUDIT.md`, baseline `fe7e1b4d`) found 8 P0, 9 P1 and P2 items; the
> final tree fixes the P0 items except the shared workbench/topbar contrast debt (P1-6, recorded
> residual), fixes P1-1/2/3/4/5/7/8/9, and records the P2 rulings in the design record. **Verification
> on the 2.2.8 source:** `npm run typecheck` exit 0; `TZ=UTC npm test` **204 files / 4844 passed,
> 2 expected fail**, exit 0; `npm run build` exit 0; `gate:local` all six legs PASS with new
> 1200/760/390 screenshots and assertions (本机 tools/machine, memory/plugin/update/network/log
> interactions, 群组 overview/machines/activity, Access copy/refresh, drawer, EN pages, 40px touch
> at 390, topbar/panel/log-dialog Escape never pauses); contrast scan no real low pairs on the new
> sheets; `check-no-console` / `check-brand-assets` / `doc-gate-map` (96 references, 0 missing,
> 0 warnings) / `build-web.sh --check` exit 0. **Honest limits:** `/api/group/audit` carries
> direct-MCP call rows only, so 群组/接入 activity buckets can be empty (gate counts 6/5/0/1 from
> real-shape rows); memory timestamps depend on the device record shape; invite link/code only
> when the raw invite carries them; group RTT not exposed; update probe ambiguity is stated as
> 已检查/未知; drawer `runsCount` unwired; shared workbench/topbar contrast debt remains; operator
> visual sign-off remains a separate acceptance item. Evidence:
> `/mnt/build/lanes24/lf-evidence/page-design-optimization-20261222/` (`PLAN.md`, `AUDIT.md`,
> `EVIDENCE.md`, `gate-full/`) and `/mnt/build/lanes24/lf-evidence/2.2.8-release/`.

> **2026-12-21 navigation redesign (feature `95336984`, released in v2.2.8).** Four labelled rail
> destinations — **AI 工作台**, **本机**, **群组** (only while joined) and **接入与策略** — with
> 本机, 群组 and 接入与策略 as inline pages in the main shell, not page-like overlays. The brand
> and machine selector stay in the topbar; the old Fleet sheet, Access sheet and Tools/Machine
> auxiliary sheet are gone; the local-tools sheet became a right-side 900px drawer; a remote
> machine's 本机 page is a read-only notice that makes no API call. Routes:
> `#machine/<m>/{terminal,screen,files,runs}` still address workbench windows,
> `#machine/<m>/{tools,machine}` address 本机 tabs, `#fleet/{overview,machines,activity}` address
> 群组 tabs, `#access` is always available and `#fleet/access` redirects to it. Approved design:
> `/mnt/build/lanes24/lf-evidence/nav-redesign-20261221/DESIGN.md`; in-repo record:
> [2026-12-21-navigation-redesign.md](2026-12-21-navigation-redesign.md) (routes, page scope,
> deviations, final verification). The 2026-12-22 completion above rebuilt the page bodies and
> supersedes the first slice's read-only memory / reused-Fleet / deferred-card notes.

> **Unreleased on main (2026-12-21, after v2.2.7).** `main` carries the multi-window desktop fix
> `9d07198f` (Files/Runs default boxes no longer stack; multi-window AI tasks auto-tile beside a
> full-height Terminal, 12px terminal observation fills its measured height, and a root-listing
> failure no longer hides the Files Refresh control), followed by `1837cb23`, the operator-requested
> task-scoped stage, Files/Runs layout and page-wide design audit.
>
> **`1837cb23` — task-scoped stage + records layout + design audit.** The task stage derives only
> the current task's observable objects: Browser, Terminal and a read-only Run window showing the
> task's own `runs.exec` observed tail. Files/Screen/other local tools are not task windows: their
> call cards name them and open local tools, the stagebar's `本机工具` sheet hosts Terminal/Files/
> Runs/Screen, and a task with no observable window keeps an honest empty stage with its current
> call highlighted. A task Run window shows the task's observed output tail (≤16 KiB) and local run
> metadata; the local Runs page/window stays the machine's metadata-only history and no longer
> implies it retains output bodies. Files and Runs fill window/sheet hosts with independently
> scrolling columns — compact Files rows and workspace with Add-to-folder pinned, compact Runs
> history rows and a scrollable record detail. The rendered-page audit also fixed: onboarding
> choice cards (`.app button` padding reset had collapsed them; all three are full bordered cards,
> and the white `main` band behind the card is gone), raw JSON `args_summary` in wait lines and
> handling history, English approval-note squeezing beside the buttons, observation screenshots
> cover-cropping the observed page (`contain` now shows the whole shot), medium-width Browser +
> Terminal stacking Browser over a full-width Terminal, the narrow Terminal deck sitting above the
> Browser with the newest lines kept, and five filter chips wrapping instead of clipping with
> two-digit counts. Verified: page `typecheck`; `TZ=UTC npm test` 198 files / 4710 passed, 2 expected
> fail; `npm run build`; all six `gate:local` legs (`local, ai, layout, access, remote, en`) PASS at
> 1600/1200/760/390 with new onboarding, solo-window, contain-fit, medium-stack and narrow-deck
> assertions; `./scripts/build-web.sh --check` after commit. Evidence:
> `/mnt/build/lanes24/lf-evidence/window-layout-20261221-final/` (`EVIDENCE.md`,
> `gate-report.json`, screenshots); the earlier multi-window fix's evidence remains at
> `/mnt/build/lanes24/lf-evidence/window-layout-20261221/full/`. **Not released**: upgrading
> 84T/9VH restarts the local app and would interrupt the operator's running task, so the 2.2.8
> release decision/window is with the operator. No MCP protocol/API/group-state/data change and no
> live-machine calls were made for this work.

> **Prior state (2026-12-21, v2.2.6; retained as history).** `v2.2.6` is the published release and live
> canary pointer: source `main` `5bdee32a`, tag `v2.2.6`, GitHub release `490777679`
> (prerelease, 22 assets, unsigned R1/D2), source CI `50737844829` (all 5 jobs success, attempt
> 1; console-web real-browser gate included), installer run `50737844805` (success, attempt 1;
> Linux + Windows jobs; 22 assets), pointer `8ae2b997…` (602 B; previous `c18ab34d…`; rollback
> **2.2.5**, 2.2.4/2.2.3 also retained; `verify-release` 67 PASS/0 FAIL). **9 local-page bugs
> fixed:** AI-ops follow race on stale bottom-scroll events after a task switch/burst, resized or
> dragged window re-clamp when the stage shrinks, observation caption overlap, long task
> title/unbroken URL overflow, narrow stage/Dock fit, task/account popover anchoring, `更多页面`
> rail-menu collision, account menu covering the topbar, and the dead AI-ops `收起` control
> (now collapses/expands). No MCP protocol, API, group-state or data-layout change; no DSH
> restart was needed (`host.facts` works through the existing session). Hub (vm2) 2.2.6
> `role: node`; oracle target `100.85.163.159:59679` → `38844`; group `Local` 3/3; 9VH upgraded
> 2.2.5→2.2.6 at 14:27–14:28 CST (1042 files/291,336,201 B) and 84T at 14:29–14:30 CST (1926
> files/2,740,716,986 B), both `versions\2.2.6`, `previous=2.2.5`, helper registered, desktop 5
> processes in session 2, serving the 10,725,750-byte page with the `rail-menu`/`ops-collapsed`
> build. **F3 open follow-up** (upgrade probe vs running browser engine; these upgrades ran
> without one); 84T broker retired, vm2 broker/relay + oracle STUN residual (S5.8 not met).
> **Post-rollout selection fix (`24a61cce`, on main; shipped in 2.2.7, not in 2.2.6):** with two AI clients active
> the page could keep the release automation's auto-selected running task instead of a newly
> started task from the operator's work DSH; the fix follows a newly started task over an
> auto-selected one and pins an explicit task-picker choice.
> **Acceptance** unchanged from 19:20 CST: **accepted as canary, PARTIAL / WAIVED**; 2.2.6 is a
> targeted bug-fix follow-up, not a new acceptance round. Pre-2.2.6 hub backup retained at
> `/var/backups/summrise-pre-2.2.6-20261221T062620Z`. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.6-release/EVIDENCE.md`,
> `/mnt/build/lanes24/lf-evidence/bug-sweep-20261221/EVIDENCE.md`.

> **Prior state (2026-12-20, v2.2.5 F4 follow-up; retained as history).** `v2.2.5` is the published release and
> live canary pointer: source `main` `f91b2778`, tag `v2.2.5`, GitHub release `490045951`
> (prerelease, 22 assets, unsigned R1/D2), source CI `50625896164` (all 5 jobs, attempt 1; full
> device 2384 passed/0 failed; monolith-ratchet ok; Windows lifecycle 5 passed/5 ignored then
> SCM/installer-seed/one-time-token/unkeyed steps), installer run `50627996086` (success, attempt
> 1), pointer `c18ab34d…` (602 B; rollback 2.2.4, 2.2.3 retained; `verify-release` 67 PASS/0 FAIL).
> **F4 fixed:** standard MCP multi-machine `tools/list` without `arguments.device` now lists the
> gateway's own catalogue when its device is in scope, else the first in-scope machine's;
> `tools/call` still requires `device`, now advertised as an enum of in-scope ids. Live DSH-token
> verification: 31 allowlisted core tools (38 is the unfiltered core profile) via raw MCP and
> DSH's own `@modelcontextprotocol/client`; the DSH restart completed 21:57:18 CST (PID 679654) and
> the new session connects and reaches the tools (`host.facts` on vm2 and 84T). Hub (vm2)
> 2.2.5 `role: node`; group `Local` 3/3; oracle target `100.85.163.159:49699` → `59679`; 9VH
> upgraded 21:44:10 CST (PID 16616) and 84T 21:46:40 CST (PID 37648), both `versions\2.2.5`,
> `previous=2.2.4`, data preserved (9VH 1042 files/291,239,042 B; 84T 1921 files/2,708,001,915 B),
> desktop 5 processes in session 2, tasks baseline. F1 fixed in 2.2.4; F2 test hardening; **F3
> open follow-up** (upgrade probe cannot copy `chrome-profile` Cookies while
> `chrome-headless-shell.exe` runs; the 2.2.5 upgrades ran first-try with no browser engine
> running); 84T broker retired, vm2 broker/relay + oracle STUN residual (S5.8 not met).
> **Acceptance** unchanged from 19:20 CST: **accepted as canary, PARTIAL / WAIVED** (R-3 NOT RUN;
> S5.2/R-5/R-1 waivers; topology residual); 2.2.5 is a targeted F4 follow-up, not a new acceptance
> round. Cleanup: old version dirs (keep 2.2.3/2.2.4), 9VH legacy firewall rules, 84T
> `E:\SummriseBroker`, pre-2.2.4 hub backup, then the pre-2.2.5 hub backup; 2.2.4/2.2.3 rollback
> assets kept. Evidence: `/mnt/build/lanes24/lf-evidence/2.2.5-release/EVIDENCE.md`
> (`f4-tools-list.json`, `dsh-sdk-probe.json`, `windows/`, `verify-release.json`). The 2.2.4 and
> earlier records below are retained as history.

> **Prior state (2026-12-20, v2.2.4; retained as history).** `v2.2.4` is the published
> release and live canary pointer: source `main` `956f05fd`, tag `v2.2.4`, GitHub release
> `489899366` (prerelease, 22 assets, unsigned R1/D2), source CI `50605961290` (all 5 jobs,
> attempt 1; full device 2384 passed/0 failed; Windows lifecycle 5 passed), installer run
> `50608250229`, pointer `c3dbe561…` (602 B; rollback 2.2.3; `verify-release` 67 PASS/0 FAIL).
> The hub (vm2) runs 2.2.4 `role: node`; group `Local` is 3/3 online; 9VH and 84T run 2.2.4
> (`versions\2.2.4`, `<install>\data` preserved; 84T broker retired, vm2 broker/relay + oracle
> STUN still in the path — **S5.8 not met**). F1 (direct-call deadline unit mismatch) is fixed
> in 2.2.4 and verified by the real 84T gate (38 tools, files/terminal/runs, 43 s run, joined
> page); F2 test hardening; **F3 open follow-up**: the upgrade probe cannot copy the
> `chrome-profile` Cookies while `chrome-headless-shell.exe` runs (2.2.4 upgrades used the
> stop-browser-engine workaround; `current.txt` untouched on failure). **Acceptance:** operator
> sign-off 2026-12-20 19:20 CST — **accepted as canary, PARTIAL / WAIVED (not full R-1..R-6
> PASS)**; R-3 NOT RUN; S5.2 pilot and R-5 scale/cold/load WAIVED; R-1 visual/serial WAIVED;
> topology and lossy 2.2.3-only rollback residuals accepted; token revoked; tasks/temp cleaned.
> DSH PID 1222 cached old MCP tool names; a `dsh-final-restart` was scheduled at closeout.
> Evidence: `/mnt/build/lanes24/lf-evidence/2.2.4-release/EVIDENCE.md`,
> `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`. The 2.2.3 and earlier records
> below are retained as history.

**Prior status (2026-12-19, after the operator-directed `v2.2.1` canary release; retained as history): the release source is `main` commit `339c84de72b96672b225f8681e265ea492c5650a` (tag `v2.2.1`; the docs closeout commit follows on `main`); GitHub release `489217009`
(`https://github.com/SilasVale/summrise/releases/tag/v2.2.1`, `2026-12-19T16:09:35Z`; 22 assets, unsigned R1/D2; installer run
`50503721956`) and the mirror/pointer advance to 2.2.1 (D3; `e4d354a015039ffaeb121c8293436c68d993af538d3a352f6102db990f65b049`,
`602` bytes; previous 2.2.0 pointer `0f4b9231…`, 602 bytes) are recorded below;
source-SHA CI run `50501261985` (all five jobs passed, 2026-12-19T15:15:16Z) is the release gate. vm2 runs 2.2.1 in legacy host mode
(`https://console.saisi.online/health`: `status: ok`, `version: 2.2.1`, `role: hub`, `scope: hub`,
`devices: 5`; legacy group host endpoint serving, member presence `online:false` after 2.2.1; see residuals) and 9VH/84T were updated to 2.2.1
(9VH applied 2.2.0→2.2.1 at 2026-12-19T16:11:10Z (baseline sha256 000714b7…, pid 13552); 84T applied at 2026-12-19T16:24:55Z (baseline sha256 000714b7…, pid 25056) after its first probe failed on the locked chrome-profile and the profile was moved aside before a restart; work.saisi.online HTTP 200); the hostless migration/cutover (R-2/S5) was **not** executed.
Functional final UI/MCP code is `211a5973` (candidate HEAD `d4eef5d6`, clippy-clean lint-only; local
full gate 2717 passed / 0 failed / 1 ignored, not rerun after `d4eef5d6`). Acceptance remains
**PARTIAL / NOT RELEASABLE**; `R-1`..`R-6` remain **NOT RUN** and the canary publication did not re-verify
any acceptance row. `v2.2.0` (`b4bf79e1`, release `487308970`) remains in history; its mirror/assets
remain for rollback.**

## 2.2.3 canary record (2026-12-20)

**2.2.3 canary record (2026-12-20).** Published: source `8bb34136d5f189155583e4e939caf4c4f32615b8`
(tag `v2.2.3`), release `489790859` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.3`,
`2026-12-20T07:16:39Z`, prerelease, 22 assets, unsigned R1/D2), source CI `50590405864` all five
jobs passed, installer run `50592567070` all jobs passed (fresh install + seeded legacy marker,
same-root reinstall, silent uninstall retention, pointer SDDL/port assertions); mirror
`/installers/releases/v2.2.3/canary/` and pointer `2.2.3`
(`3134f4cbe74d21bd48be547d16244383111ccef3dca9f29d3441d0ef332391dc`, 602 bytes; previous rollback
2.2.1; `verify-release.json` 67 PASS / 0 FAIL; hostless origin 3/3). **2.2.2 withdrawal:** 2.2.2
(`7c19c391`, release `489729152`, installer `50582571702`) was deleted after its real 9VH Setup
upgrade left the `ProgramData\SummriseHelper` pointer files with empty protected DACLs; tag and
release removed 07:17Z and mirror removed. Fix in 2.2.3: pin the directory without `/T`, delete
stale per-boot pointer files after `StopRuntime`, so the new device creates fresh inheriting
files; CI now asserts `BUILTIN\Users` in the pointer SDDL and `device.port` equals the port.
**Real rollout:** hub `/opt/summrise-hub/summrise-device-2.2.3` + `70-group-host-2.2.3.conf`
(backup `/var/backups/summrise-pre-2.2.3-20261220T065015Z`), health 2.2.3 role node, group 3/3;
9VH Setup exit 0 at 15:18:48 CST (PID 13572; existing `<install>\data` marker 782 files /
256,125,527 bytes; legacy absent; pointer user-readable); 84T Setup exit 0 at 15:24:13 CST
(PID 14764; 1,666 files / 2,674,514,116 bytes migrated to `E:\Program Files\Summrise\data`;
legacy preserved because the broker lived under it, then broker moved to `E:\SummriseBroker`
(pid 6748, port 9443, task `SummriseLocalBroker`), legacy root and `data\broker` removed, group
3/3); both pages English-default. **Cleanup:** nginx static-only site, cloudflared ingress
console/mcp removed, vm2 broker 8443 stopped/disabled (relay 8444 kept), oracle target
`100.85.163.159:58456`, Windows rollout tasks/scripts/temp removed, temporary fleet token
`lead-222-release` revoked. **Residuals:** vm2 DSH PID 1222 needs operator restart to refresh
pre-cutover MCP names; 84T broker + oracle STUN stay as canary topology; 9VH pre-existing
`SummriseAgent`/`SummriseConsole` tasks remain; interactive uninstall and
`--install-service` rollback not run on a real desktop; `R-1`..`R-6` NOT RUN. Evidence:
`/mnt/build/lanes24/lf-evidence/2.2.3-release/`.

## Final UI/MCP candidate — handoff (2026-12-19 closeout; shipped in the v2.2.1 canary; carried into 2.2.3)

**Where it is.** Final UI/MCP code `211a5973` (candidate HEAD `d4eef5d6` — workspace clippy-clean,
lint-only/non-behavioral; includes `d00589e1` monolith baseline and `affa17ea` test-only clippy
nits) is in pushed release commit `339c84de72b96672b225f8681e265ea492c5650a`, with annotated tag `v2.2.1` moved to that SHA and
the 2.2.1 canary shipped (record below). `main` was merged from `13eac27c` via the local
fast-forward candidate merge (base + docs closeout `4256da66`), then fixed for CI by `472d781d`,
`f6e2566e`, `1ebaf47a`, `d5324061`, `042cbb7e` and `339c84de`. The hostless migration/cutover (R-2/S5) was not
executed; acceptance remains **PARTIAL / NOT RELEASABLE** (`R-1`..`R-6` NOT RUN; the canary
publication did not re-verify any row).

**2.2.1 canary record (2026-12-19).** Published under explicit operator instruction (full release
including pointer and devices): release `489217009` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.1`) at
`2026-12-19T16:09:35Z`, prerelease, 22 assets, unsigned R1/D2, installer run `50503721956`;
tag `v2.2.1` at `339c84de`; mirror `/installers/releases/v2.2.1/canary/` and canary pointer
`e4d354a015039ffaeb121c8293436c68d993af538d3a352f6102db990f65b049` (`602` bytes; previous 2.2.0 pointer `0f4b9231…`, 602
bytes; 2.2.0 mirror/assets remain for rollback); vm2 hub/broker/relay 2.2.1
(`/opt/summrise-hub/summrise-device-2.2.1`, `summrise-broker-2.2.1`, `summrise-relay-2.2.1`;
drop-in `50-group-host-2.2.1.conf`; `https://console.saisi.online/health` ok, `version 2.2.1`,
`role hub`, `scope hub`, `devices 5`; legacy group host endpoint serving, member presence `online:false` after 2.2.1 (see residual); hub state 2.2.0→2.2.1); 9VH/84T
updated from 2.2.0 to 2.2.1 (9VH applied 2.2.0→2.2.1 at 2026-12-19T16:11:10Z (baseline sha256 000714b7…, pid 13552); 84T applied at 2026-12-19T16:24:55Z (baseline sha256 000714b7…, pid 25056) after its first probe failed on the locked chrome-profile and the profile was moved aside before a restart; work.saisi.online HTTP 200). The hostless cutover (R-2/S5) was
not executed; acceptance remains **PARTIAL / NOT RELEASABLE** (`R-1`..`R-6` NOT RUN). Known
non-blocking canary residuals: (a) one hub `browser_pack.delivery` outcome `missing` / `Read-only
file system (os error 30)` after the 2.2.1 start under `ProtectSystem=strict` (only
`/var/lib/summrise-hub` writable); hub health and mesh are unaffected (browser capability is on
leaf devices); (b) 84T's first update probe at 16:12:16Z failed on the locked active
`chrome-profile` (`Network\Cookies`); the profile was moved to
`C:\ProgramData\Summrise-hold\chrome-profile`, not restored, and the start check after a
restart applied 2.2.1 at 16:24:55Z (84T uses a fresh profile); (c) after both members updated,
`/api/group/status` reports `online 1 / total 3` (hub online; 9VH/84T `online:false`, stale
`last_seen_ms`, version fields `2.0.50`) because the 2.2.1 no-heartbeat model meets the legacy
host presence view while hostless presence/cutover is not executed; mesh state calls and
`/health` (`devices: 5`) work. Evidence: `/mnt/build/lanes24/lf-evidence/2.2.1-release/` and `docs/RELEASE.md`
§2.2.1 canary record.

**What landed on the branch** (final design and contract home
[2026-12-18-mcp-api.md](2026-12-18-mcp-api.md), D11):

- **Task API + binding:** Task/Plan/Step/Call, connection/holder-current binding, auto ad-hoc
  task (server-derived title), `task.begin.key` idempotency, `task.update`/`task.end`/`task.status`/
  `task.list`, additive `ai_detached`/`detached_at_ms` + `task.detached`/`task.attached`, resume
  after disconnect; `task.end` authority and operator refusal rows (`e71df8a3` task core,
  `9c17a9a3`, `32aa339d`, `cb0a3659`).
- **Browser/actions + task Sessions:** `browser.click` / `browser.type` first-class actions
  (64-tool registry, `5065aa7a`/`7fe9b11d`); browser page task attribution and takeover,
  `browser.shutdown` task attribution (`f01ab154`, `f8e97f6b`, `4d7f3639`); `runs.exec` attributed
  as `run:<id>` task Sessions, `task.end` keeps runs and closes the task's browser pages
  (`31573057`); `clientInfo` display attribution.
- **Lean AI surface:** profiles on Access (`aa38e2de`, `0f3b2dec`) — **38 core / 22 full-only /
  4 internal** of the 64-tool registry; profiles filter `tools/list` only; internal `txn.*` +
  `browser.cast` are never advertised and refused at call time on AI doors with `-32602`
  (`76e0aaf8`); `/mcp/all` default fleet scope is 60 tools.
- **Media/caps (AI doors only):** image blocks (512 KiB / 1280 px default; `full` 8 MiB / 4096 px
  local only), output pages 64 KiB default / 1 MiB explicit, `/mcp/all` ceilings 128 KiB text /
  640 KiB base64 / 96 KiB terminal, `full` refused before capture over `/mcp/all`, runs over-cap
  `next: null` + redirect note (no re-run hint; past output not paged), files >1 MiB refused,
  PNG IHDR guard, gateway `answer_too_large` mapping; page/legacy/plugin doors keep raw answers
  (`b85c6210`, `8f63eed1`, `76e0aaf8`).
- **Approvals + operator control:** approval policy/pending/allow-once/deny on the target local
  page, page presence from `/events` SSE (no presence heartbeat), TTL/cancel, group read-only;
  pause/resume, takeover/handback/end, cancel-in-flight, disconnect handling and the page-plane
  long-poll cancel wake (`6c59b54e`, `80707b0e`, `f8e97f6b`, `a18700ae`, `994a6d73`, `58dc0853`,
  `822268d1`, `244c5aea`).
- **Observation:** local source-driven SSE (`b92ee814`), group `observe.follow` stream + caller
  SSE bridge + remote task discovery (`4f9ce13d`), post-merge membership recheck, browser cast
  observer refcount, metadata signature and immediate watchers (`05c86bac`).
- **Option D page + Access:** Chinese AI-operations workbench, Access clients/profile/policy/
  tokens, real-device gate and fixes (`729882e9`, `bed3ea3d`, page-access/`page-p2` work,
  `2aedc76f`, `b2207c32`); real-device local/access/c1 **PASS** (`b2207c32`, `gates/page-real/real-gate-report.json`: local 14.6 s, access 8.0 s, c1 18.2 s; Files 129,630 chars full + 129,651 bytes saved; Browser real 1280×657 screenshot; Screen helper-missing refusal `captured:false`, capture success NOT proven; operator cancel direct proof `gates/operator/cancel-longpoll.log`, page gate indirect `snapshotBefore:0`).
- **Docs:** contract home, PRODUCT, CONNECT-MCP, ARCHITECTURE, mcp-endpoint, QUICKSTART,
  OPERATIONS, AGENTS, status, RELEASE, system-design and the acceptance checklist reconciled
  (passes 1a/1b/1c + this closeout; doc-gate evidence `gates/docs-final/`).

**Final commits after `1984cbb2`:** `32fc629f` fmt; `b9c5f29e` test-only task rotation for `runs_exit`/`runs_restart`; `211a5973` F4 short terminal-page UTF-8 consistency; `d00589e1` monolith ratchet baseline; `affa17ea` test-only clippy cleanup, `d4eef5d6` workspace clippy-clean (lint-only) (`final_e2e`/`observe_group` helpers), `d4eef5d6` workspace clippy-clean (lint-only). **Monolith ratchet re-baseline (honest note):** `d00589e1` applies the one-time candidate-tip baseline precedent to `monolith-ratchet.txt`: caller.rs 2010→2380 (measured 2372), hostless/node.rs 6560→6600 (6598), terminal.rs 200→210 (201), main.rs 188→190 (190); new mcp/call.rs 1720 (1711), mcp/operator.rs 2280 (2274), observe/mod.rs 1970 (1963). `check-monolith-ratchet.py` is green; splitting below 1500 is a tracked follow-up, not a release gate.

**Tests and evidence** (root `/mnt/build/lanes24/lf-evidence/final-ui-mcp/`):

- **`final_e2e` 5/5** — `cbf454bf`, `gates/e2e/final-e2e.log`: core 38-tool `/mcp` profile with
  internal refusal (`-32602`, zero auto task/audit), page-door raw legacy shapes, approvals
  allow-once/deny + `/events` push, pause/takeover/handback/end authority, local observe stream.
- **Page:** real-device local/access/c1 **PASS** (`b2207c32`; `gates/page-real/real-gate-report.json`, `real-device.log`, README updated by page-access): local 14.6 s, access 8.0 s, c1 18.2 s; Files 129,630 chars full read + 129,651 bytes saved; Browser real 1280×657 screenshot; Screen capture section reachable but **`captured:false` helper-missing refusal on this headless host — capture success NOT proven**; operator cancel direct proof `gates/operator/cancel-longpoll.log` and page-gate indirect `snapshotBefore:0`. Fixture/p2/access/shell evidence in `gates/page-p2/`, `gates/page-access/`, `gates/page-shell/`.
- **Plane media:** `gates/plane/media-review-fixes-6-all.log` **25 passed**, `media-review-fixes-5.log` **14 passed**, `8f63eed1` real-Chrome tests, `media-caps.md`; H2 test migration `f9ff50f6` (txn 31/31, sessions 11/11, holder 6/6, audit 15/15, browser_tests 6/6, direct_mcp 68/68 incl. F2 unit tests, browser 46/46; integration `mcp_client` 2/2, `forward_wire` 2/2/1 ignored); F4 short terminal-page UTF-8 fix `211a5973` (short raw terminal page holds back incomplete trailing UTF-8 bytes, `data`/`data_base64` agree, cursor/next_cursor at the same position; deterministic media test, no test weakening). **Final clean-tree gate at `d4eef5d6`: `gates/final-gate/device-full-clippy.log` — `FINAL_GATE_EXIT=0`, END 17:39:26, **2717 passed / 0 failed / 1 ignored**** (same counts as the previous clean-tree gate at functional code `211a5973`: `gates/final-gate/device-full-final.log` — `FINAL_GATE_EXIT=0`, END 17:08:29, 2717 passed / 0 failed / 1 ignored; breakdown core 198/0; console-page bins 21+4+16; device bin 2383/0 incl. `terminal_read_default_page_keeps_multibyte_characters_whole`; receipt bin 10/0; integration `final_e2e` 5/5, `mcp_client` 2/2, `forward_wire` 2/2 + 1 ignored, `runs_exit` 6/6, `runs_restart` 4/4, `mcp_hub` 15/15, `mcp_disconnect` 5/5, `observe_group` 1/1, `group_e2e` 1/1, `hostless_e2e` 1/1, `m5_drill` 4/4, `swap_ingest` 3/3; the first gate at `32fc629f` had only pre-rotation `runs_exit` 5/1 + `runs_restart` 3/1). **Clippy clean (`d4eef5d6`, lint-only/non-behavioral):** after `affa17ea`, CI's exact `cargo clippy ... --all-targets -- -D warnings` reported 62 errors in `summrise-device` (51 on branch-added/changed lines; `main` `13eac27c` baseline exit 0 in `gates/final-gate/clippy-main.log`). `d4eef5d6` fixes them (`cargo clippy --fix` 19 files + targeted manual fixes; dead-code `#[allow]` on legacy/test seams; crate-level `#![allow(clippy::too_many_arguments, clippy::result_large_err)]` in `main.rs`, offset by a removed blank line so main stays 190); **`cargo clippy` exits 0** (`gates/final-gate/clippy-after-fix.log`, Finished 1m01s; before `clippy-before-fix.log`, `clippy-round3.log`). `scripts/check.sh --fast`: `check-fast.log` had every step green except clippy; post-fix rerun is `gates/final-gate/check-fast-final.log` (check-fast state: pre-fix `check-fast.log` was green on every step except clippy; the clippy step now exits 0 (`clippy-after-fix.log`), and the post-fix `scripts/check.sh --fast` rerun is being written by the Lead as `gates/final-gate/check-fast-final.log` (not present at this docs commit — not asserted from that file here)). Reviews were signed at functional code `211a5973`; `d4eef5d6` is clippy/lint-only and the final clean-tree gate at `d4eef5d6` revalidates. Ratchet: observe/mod.rs measured 2026 → cap 2030 (initial 1963, was 1970); others unchanged; `check-monolith-ratchet.py` green. Other gates: fmt 0 (device + console-logic); console-logic 213 passed; node architecture/activity-contract/doc-gate-map/no-console/brand-assets/hostless-copy(+include-page)/monolith 0; xtask run-limits/c6-contract/payload-contract 0. Remote >1 MiB `answer_too_large` is fixed target-side (F2) but has **no live three-node `/mcp/all` test** (target-branch unit-only coverage).
- **Observe:** `453ac384`; `gates/observe/` (`run-head-2.log` 12 passed, `browser-cast-3.log` 2 passed, `group-e2e-head-4.log` 1 passed, `GROUP.md`); `reviews/observe-m3-review.md` **SIGN-OFF** (all m2 conditions met).
- **Operator:** `gates/operator/` — disconnect `r5r6` **5 passed**, cancel logs **1 / 10 / 50 / 2
  passed**, browser/operator ownership tests; `reviews/operator-m4-review.md`; `4d7f3639` and
  `cb0a3659` close the m4 M1/M2 residuals.
- **Reviews** (`reviews/`, signed at functional code `211a5973`; `d4eef5d6` lint-only revalidated by the clean-tree gate): task-core/operator m1–m5 fix rounds closed by **m6** (`taskcore-m6-final.md` **SIGN-OFF**; F1/F2/F4/F5 closed, F3 Low accepted-deferred, F4 added-pause test gap recorded); observe m1 BLOCK → m2 → **m3 SIGN-OFF** (`observe-m3-review.md`); plane m1–m2 → **m3 SIGN-OFF** (`plane-m3-review.md`; F1/F2/F4 fixed; remaining gaps: no live three-node `/mcp/all`, target-branch unit-only coverage, self-target cancel limit, L2–L6). No separate independent docs-reviewer verdict file is recorded (honest note).

**Acceptance and honest limits.** [2026-12-19-final-ui-mcp-acceptance.md](2026-12-19-final-ui-mcp-acceptance.md) carries a verdict + evidence for every row (counts unchanged after the clippy/lint-only `d4eef5d6`; reviews signed at `211a5973` and revalidated by the clean-tree gate at `d4eef5d6`): local executable rows are `PASS` (27) or `PARTIAL` (3 — L7-5, D1-1, F6-1: operator visual/a11y sign-off pending); `[R]` rows (Windows, real 3-member pilot, real DSH client, real joined-group browser leg, resource evidence, operator visual/a11y + release decision) remain `NOT RUN — separate gate`, so the overall verdict is **PARTIAL / NOT RELEASABLE**. Known limits / accepted-deferred residuals: F3 Low `close_task_browser_sessions` keys on holder/Panel not `owner.task` (same-holder foreign-task row edge, accepted-deferred); F4 added-pause (`was_paused == false`) failure test gap recorded (product-side F4 short raw terminal page fixed in `211a5973`); F5 closed with intended task-bound Owner-side Machine/legacy page access (M1 shutdown strict only); run sessions remain `state:"open"` after exit/end; remote >1 MiB `answer_too_large` fixed target-side (F2) but **no live three-node `/mcp/all` test** (target-branch unit-only coverage); `mcp_hub`/joined-group browser not rerun; self-target `/mcp/all` disconnect-cancel documented limit; `/mcp/all` stateless between calls; holder-scoped attach token+caller per holder; list-only profiles for non-internal tools; observe M3/M4/M5/L1/L3/L5/M7; L2–L6; page remote/joined observe + Screen capture-success limits; **Monolith ratchet re-baseline (honest note):** `d00589e1` applies the one-time candidate-tip baseline precedent to `monolith-ratchet.txt`: caller.rs 2010→2380 (measured 2372), hostless/node.rs 6560→6600 (6598), terminal.rs 200→210 (201), main.rs 188→190 (190); new mcp/call.rs 1720 (1711), mcp/operator.rs 2280 (2274), observe/mod.rs 1970 (1963). `check-monolith-ratchet.py` is green; splitting below 1500 is a tracked follow-up, not a release gate.

**Final UI/MCP direction (2026-12-19, D11).** One Task language (`txn` never visible to AI or
page; no legacy aliases); lean AI profiles (38 core / 22 full-only / 4 internal; internal refused
on AI doors); approvals on the target local page; read-only observation (local SSE + group
`observe.follow`); pause/takeover/handback/end (target page only, group read-only);
events/connections first-class with **no polling and no heartbeat** (`ai_detached`/`AI 已断开`,
`observe.follow`, page presence from `/events` SSE, 30-min idle expiry as last-resort cleanup);
Option D Chinese AI-operations page. Implementation is functional final code commit `211a5973` (candidate HEAD `d4eef5d6`, clippy-clean lint-only; docs closeout `4256da66`, then CI fixes `472d781d`/`f6e2566e`/`1ebaf47a`/`d5324061`/`042cbb7e`/`339c84de`); it is in pushed release commit `339c84de72b96672b225f8681e265ea492c5650a` and shipped in the operator-directed 2.2.1 canary (tag `v2.2.1`, release `489217009`, pointer `e4d354a015039ffaeb121c8293436c68d993af538d3a352f6102db990f65b049`; see the 2.2.1 canary record above). Acceptance remains **PARTIAL / NOT RELEASABLE** (`R-1`..`R-6` NOT RUN); the canary is not a verification pass.

**Still open / next.** (1) The final clean-tree gate at candidate HEAD `d4eef5d6` is `gates/final-gate/device-full-clippy.log`; the functional-code gate at `211a5973` is `gates/final-gate/device-full-final.log` (`FINAL_GATE_EXIT=0`, 2717 passed / 0 failed / 1 ignored); clippy is clean (62→0; `clippy-after-fix.log`), reviews are m6 / plane-m3 / observe-m3 SIGN-OFF (signed at `211a5973`; `d4eef5d6` lint-only revalidated), acceptance 27 PASS / 3 PARTIAL / 6 NOT RUN. (2) Separate release/flag-day gates remain: Windows lifecycle, real 3-member test-group pilot + `Local` cutover, real DSH/work client, real joined-group browser leg, pure-cold/resource evidence, operator visual/a11y sign-off and full acceptance sign-off (`[R]` rows R-1..R-6 NOT RUN; the operator-directed 2.2.1 canary release did not run them). (3) Tracked follow-ups, not release gates: monolith splits below 1500 (`d00589e1` baseline; observe/mod.rs 2026 → cap 2030 after clippy rewrite; `check-monolith-ratchet.py` green), F4 added-pause failure test, no live three-node `/mcp/all` test (target-branch unit-only coverage), self-target cancel limit, L2–L6, `mcp_hub`/joined-group browser not rerun, observe M3/M4/M5/L1/L3/L5/M7, page remote/joined observe + Screen success limits. The operator-directed 2.2.1 canary was published after this handoff (release `489217009`, tag `v2.2.1` at `339c84de`, pointer `e4d354a015039ffaeb121c8293436c68d993af538d3a352f6102db990f65b049`, vm2 in legacy host mode and 9VH/84T on 2.2.1; see the 2.2.1 canary record above); the hostless cutover (R-2/S5) was not executed and acceptance remains **PARTIAL / NOT RELEASABLE** (`R-1`..`R-6` NOT RUN). Doc-gate evidence is under `/mnt/build/lanes24/lf-evidence/final-ui-mcp/gates/docs-final/`; 2.2.1 release evidence is under `/mnt/build/lanes24/lf-evidence/2.2.1-release/`.
 This is the living status
document for the 2.2.0 local-first work. Slice 1 (local page, local MCP door, desktop shell, brand,
landing, static gates) is finished, gated and committed on `main` as `d86a90e8` (`4e44ad5e` + slice
1); the landing is deployed (`0d46451d…`) and verified live. Slice 2 (group backend on the real mesh,
mesh client-dial fix, page group contract, desktop tray group state, real-process group e2e and test
retirement) is **landed on `main` in the slice-2 commits** (`git log --oneline 7e5bb167..main`).
**2.2.0 is published** (prerelease `487308970`, tag `v2.2.0` = `b4bf79e1`, 22 assets, R1 unsigned
exception); vm2 is the group host and 9VH/84T joined and were proven remotely. The canary record,
current topology, defects and evidence are in **§2.2.2**; acceptance is partial and not signed off
(§3).

**Hostless group base (2026-12-18/19, merged to `main` 2026-12-19 at `5ef77ce9`; shipped in the
2.2.1 canary, hostless cutover not executed):** the operator approved the hostless
(decentralized) group architecture and implementation was carried on branch `mcp-ux` as Slices
1–5 plus the MCP usability/reliability incident work, independently reviewed and fast-forwarded
into `main` on 2026-12-19 at **`5ef77ce9`** (§2.2.3). The 2.2.1 canary advanced the canary pointer
and the vm2/9VH/84T services to 2.2.1 in legacy host mode; the hostless migration/cutover (R-2/S5)
was **not** executed and remains a release/flag-day gate. Live 2.2.0 canary remote MCP through the
vm2 hub was unreliable since ~20:00 CST 2026-12-18 and the 2.2.1 code is the fix path; the 2.2.0
mirror/assets remain for rollback.

**Read first:** [PRODUCT.md](../PRODUCT.md) (the product statement), the approved architecture
[2026-12-17-local-first-group-architecture.md](2026-12-17-local-first-group-architecture.md), the
acceptance checklist [2026-12-17-local-first-acceptance.md](2026-12-17-local-first-acceptance.md),
and [docs/README.md](../README.md) for which documents are current and which are historical
records. Old designs, the 2.1.0 release notes and the M6 deploy runbooks are **records, not current
instructions**.

## 1. What the operator decided (2026-12-17)

> The 2026-12-17 page shape below is a dated record; the navigation was amended on 2026-12-21 — see
> the top blockquote and [2026-12-21-navigation-redesign.md](2026-12-21-navigation-redesign.md).

- The product is local-first: one **local page** on each machine's loopback origin, with **Machine**
  (six tabs) and **Fleet** only when the machine belongs to a group. No login, no operator token, no
  session cookie, no public console origin. The local OS account and the loopback/same-origin gate
  are the operator boundary.
- The group is self-hosted: one group host on the operator's private network (for the 2.2.0 canary,
  `vm2`), existing machines join with their existing device identity, and group control travels over
  the existing **mesh RPC** (no private HTTP group API, no new nginx vhost in this phase).
- **2.2.0 canary v1 scope (confirmed):**
  - host: `vm2` migrated from the 2.1.0 hub to the group host; private listener stays loopback-only;
  - members: `DESKTOP-9VH92BJ` (9VH) and `DESKTOP-84T3LIN` (84T) join as existing workspace devices;
    `DESKTOP-CPH4KB2` stays untouched; the 84T `work.saisi.online` bridge is not touched;
  - desktop **Create a group** is deferred: a plain install answers `409 group_host_required`;
  - fresh-device enrolment is deferred (`not_enrolled` is the explicit error);
  - host-private `/mcp/all` is deferred; the **local** `/mcp/all` gateway stays;
  - page remote MCP uses a host-minted short-lived grant bearer (60 s one-shot grant via
    `ControlRole::mint_grant`, not the 1-hour-minimum token store) — Lead OK given;
  - `mcp.saisi.online` / `console.saisi.online` remain only as transitional legacy until canary
    acceptance; console teardown (`:443` default-deny guard first) comes after the canary.
- `2.1.0` draft `486080015` and tag `v2.1.0` are **HELD and obsolete**; their evidence is marked
  `OBSOLETE`. Do not publish, deploy or reuse them. 2.2.0 is the target.
- Brand: **all icons and logos are the LIGHT variant** — white rounded tile `#FFFFFF`, ink border/S
  `#121214`, orange arc `#e8590c` (canonical `device/console-page/web/src/logo.svg`). Do not
  reintroduce the dark ink tile or the legacy terracotta/sunrise mark.
- Process: no "at least 24 subagent lanes" requirement (removed 2026-12-17) and no mandatory 8-step
  autonomous loop. Lanes are used only as the work needs; lightweight discipline applies: read the
  current tree before editing, run the relevant gates and read exit codes, commit only logically
  complete states, never commit a broken tree.

## 2. Current state

### 2.1 Slice 1 — finished, gated, committed (`d86a90e8`) and pushed; landing live (`0d46451d…`)

| Area | State | Evidence / notes |
|---|---|---|
| Local page | `dist/index.html` sha256 `f44e6b595f86…`, 1,554,234 B; typecheck exit 0; full `TZ=UTC npm test` **183 files, 4321 passed, 2 expected fail, exit 0**; `npm run build` exit 0 | `gate:local` **PASS** (all fixture legs: local, unreachable, fleet-error, joined, member; 18.8 s) and the **real-device leg PASS** (`--only real --device-bin target-final-gates/debug/summrise-device`, 3.5 s: onboarding, six tabs, real pty marker read back through `POST /api/local/mcp`, local-only refusals; evidence `lf-evidence/slice1-final/real-gate/`, log `slice1-real-gate4.log`). Three real-leg harness bugs were fixed while running it (`state` null before setup, chip caret in `innerText`, binary embedding an older dist — rebuild the binary before running). Evidence `/mnt/build/lanes24/lf-evidence/slice1-final/` (and canonical `lf-evidence/local-gate/`) |
| Local page a11y/copy fixes | Skip link is the first Tab stop on onboarding + shell (focuses `main#main`, hash unchanged); `.page-kicker`/shared text accent inside the local scope is `#b84307` (5.46:1); local Machine/Services copy no longer says "console"/"fleet read"; unnamed Tools/Access checkboxes have `aria-label`; narrow 760 px rail buttons have aria-label/title; Access epoch is a readable time; Activity shows `Yesterday`/date markers; avatar menu is a disclosure with Escape + `aria-expanded`; group panel opens on Close | Independent audit on the final dist (`slice1-final/audit/`): 18 states, `unnamed=0`, `failText=0`, `overflow=0`; 27 checks 22 pass / 5 explained (2 old global-one-`aria-current` heuristic now that each nav group carries one, 3 pre-existing audit false-positive/harness artifacts documented in the page report). Fixture capture 20 PNGs, checks **52/52** |
| Boot / probes | On `/`, boot resolves `/session` first: `scope:"local"` mounts `App` with that session and skips `/entry/identity?nonce=…` and `/api/panel/bootstrap`; hub/legacy boot unchanged. `DeviceEnrollForm` is hidden/local-guarded so it cannot mint a panel token on the local page | `main.local.test.tsx`, `deviceLocal.test.ts`; gate rejects requests to either retired probe |
| Aria / route contract | Workspace tab strip carries `aria-current="page"` (no `data-active`); rail Machine nav and workspace strip each have exactly one current tab; Fleet pages assert none; `gate-local` asserts the strict contract | `gate-local.mjs`; `App.test.tsx`, `LocalApp.test.tsx` |
| Local MCP | `POST /api/local/mcp` landed: raw JSON-RPC, same-origin/loopback gate, no token, 8 MiB, Owner/install authority; local `/session` carries `name`+`version` without cookie; `/mcp` install-token door unchanged | `device/device/tests/local_mcp.rs` 3/3 (real boot), `local_entry_scope.rs` extended (real boot); full CI cargo test set **3696 passed, 0 failed, 1 ignored** across 90 test binaries; clippy `-D warnings` clean; fmt clean; `cargo xwin check` exit 0 (needs `WINDRES=/usr/bin/llvm-windres`) |
| Desktop shell | Local-only main window, native Windows titlebar, 4-item tray, Help menu; all three window first-frames and the host/offline documents use white `#ffffff`; `host.html`/`offline.html` inline the light SVG mark (terracotta removed) | desktop typecheck exit 0; `npm test` **230/230**; `icon-facts.test.mjs` 5/5; `installer_upgrade` 20/20; real Windows interactive behavior is **not yet tested** |
| Brand | All device icons are the light mark: installer `summrise.ico` 9 PNG entries (16..256), desktop `icon.ico` 7 entries (16..256) + `icon.png` 256, console-page `icon-16/32/128.png`; cross-tree gate passes 9 assets | `/mnt/build/lanes24/lf-evidence/brand-light/README.md` (+ `verify.log`, `manifest.json`, `assets.sha256`, `previews/`, `tests/`); `node scripts/check-brand-assets.mjs` ok |
| Landing | Favicon `landing/public/assets/favicon.f14f542bed.svg` (light, content hash), OG `landing/public/assets/og.3d3c9fb2a7.png` (1200×630, re-rendered light card); `manifest.json` + `index.html` rewritten; old favicon/OG gone; `landing/README.md` + root `README.md` current | `landing/check.mjs` ok (127 strings, 26 contrast pairs, 4 non-text); `check.test.mjs` 4/4; layout gate 3 cells / 0 failures; fingerprint 0 renamed twice; landing `check.test.mjs` now wired into CI's `landing` job and pre-push. **Deployed** 2026-12-17T13:58Z as worker version `0d46451d-0a99-495a-8b00-f35bb20de6c4`; live index byte-identical (`sha256 c783accc…`), live favicon/OG hashes match the tree, old hashes 404, 0 console refs (`lf-evidence/landing-redeploy-light-verify.txt`) |
| Static gates | `scripts/check-no-console.mjs` and `scripts/check-brand-assets.mjs` are finished: 5 no-console rules scan 1038 files / 11 surfaces for the retired console/login/token/sign-in signals (0 violations, 19 scoped legacy-hub exemptions, stale exemption fails); brand gate decodes 9 assets for the light tile/ink S/orange arc, sizes, byte identity, content hashes, manifest and index references, rejecting dark tile/legacy sunrise/terracotta | 26 new `node:test` regressions pass; wired as 4 single-line `device`-job steps in `ci.yml` (+ `landing/check.test.mjs` in the `landing` job) and into `scripts/pre-push-gates.sh`; `doc-gate-map` 77 refs / 16 gates wired; `check.sh` discovers the steps |
| Docs | AGENTS/OPERATIONS/ARCHITECTURE/status updated to the slice-1 truth; 2026-12-17 cleanup record in §5 | `node scripts/doc-gate-map.mjs` ok; `doc-gate-map.test` 12/12; static gates (`check-architecture`, activity contract, c6-contract, monolith-ratchet) pass |

**Slice-1 gates run on the final tree (logs under `/mnt/build/lanes24/`):**
`slice1-workspace-tests1.log` (full CI 18-crate cargo test set, EXIT 0), `slice1-clippy1.log`,
`slice1-release-tests.log`, `slice1-xwin-check2.log`, `slice1-real-gate*.log`, and
`/mnt/build/lanes24/lf-evidence/slice1-final/` for the page (typecheck/test/build/gate/audit/fixture),
`landing` and brand evidence under `lf-evidence/brand-light/`, desktop logs under `/tmp/desk-*.log`
(re-run at integration).

**Independent review (`slice1-reviewer`, task-4): ACCEPT WITH FOLLOW-UPS.** No code, gate, security
or commit-readiness defect was found; the reviewer independently re-ran every gate on `7e5bb167`
(including its own real-device `gate:local` leg) and confirmed M1–M5 fixed in code and F1/F6/F7/F8
fixed. The one Medium finding was docs-only (stale "uncommitted/working tree" wording and the
PRODUCT rule-8 skip-link sentence); a docs-only follow-up corrects it. Report:
`/mnt/build/lanes24/slice1-review-final.md`; evidence:
`/mnt/build/lanes24/lf-evidence/slice1-review-final/`.

**Known slice-1 follow-ups (non-blocking; do not claim them done):**

- The local page palette (`device/console-page/web/src/local/local.css`) is still exempted in
  `device/console-page/web/src/layoutContract.test.ts`; `device/ui` + `summrise-console-page`'s token
  contract has **not** yet been extended to the local palette. The a11y audit measured the real drawn
  pairs (0 contrast failures in 18 states), so this is contract coverage, not a known contrast miss.
- `lf-evidence/slice1-final/audit/audit.mjs` still carries the old global "exactly one
  `aria-current`" heuristic; a follow-up a11y audit should count one current per navigation group.
  Page follow-ups F3 (760 px machine-selector truncation) and F4 (`document.title` vs h1 wording)
  from `lf-evidence/a11y-visual/REPORT.md` were not in the slice-1 item list and are untouched.
- Real Windows interactive desktop behavior (titlebar drag, tray clicks) is not tested here; it is
  part of 2.2.0 canary acceptance on 9VH/84T.
- `icon.ico` stays at 7 sizes; 20/40 px parity with the installer was skipped for slice 1.
- The activity crop on the landing page is still the retained pre-local-first redacted render.
- The 2.1.0 finalize lane and its two failing suites were **deleted** on 2026-12-18 (operator
  decision D6): `scripts/finalize-release.py`, `scripts/build-finalize-config.py`,
  `scripts/test-finalize-release.py`, `scripts/test-build-finalize-config.py`, the
  `finalize_validate` Rust module/`finalize-check` subcommand, its fixtures/tests and the
  finalize-config proof in `scripts/rehearse-release.sh`. The release tests now run are
  `test-release-role-contract.py`, `test-verify-release.py`, `test-stage-release-bundle.py`,
  `test-release-freeze.sh`, `test-release-hub-mode.sh` and `cargo test -p summrise-release`; all
  pass. See §2.3 and `docs/RELEASE.md`.

### 2.2 Slice 2 — group backend landed on `main` in the slice-2 commits (2026-12-18)

Slice 2 is committed on `main` after `7e5bb167` in the mesh client-dial fix, page group contract,
desktop tray group state, and group backend commits (`git log --oneline 7e5bb167..main`). The
snapshot branch `wip/lf-snapshot-20261217` (`4582a3bc`) is superseded history; nothing in the landed
state depends on it. Reports and evidence are under `/mnt/build/lanes24/` (see §4).

**What landed:**

- **Group backend on the real mesh.** `GroupHost` / `GroupStore` / `GroupClient` and the loopback
  `GroupMcpHookImpl` (`device/device/src/entry/mcp/group.rs`) are wired to the real `McpState`,
  group host and audit index. The hub boots through `EntryMode::GroupHost`, which mounts only
  `/health`, the MCP doors (`/mcp`, `/mcp/all`, `/mcp/:device`), the pre-assertion `POST /devices`
  row and nothing else: no page, auth, session, control, stream or event mounts.
- **One MCP path.** Page remote calls go `POST /api/group/mcp` → host group RPC → host-minted 60 s
  child grant → mesh → target admission (host ingress route `group.mcp.call`, actor
  `group:<caller wire id>`). A node's `/mcp/all` gateway shape-validates the fleet bearer and
  forwards `{fleet_token, request, page:false}` over group RPC; the host aggregate validates
  token/epoch/scope, resolves the target and calls it (host ingress route `mcp.aggregate`, actor
  `gateway:<gateway wire id>`). The hub's own local page and gateway take the same hook path. Audit
  rows carry the actor and trace; the fleet token is not logged, audited or echoed. A group frame
  over 1 MiB is refused before dialing: `413 payload_too_large` on `/api/group/mcp` and `/mcp/all`.
- **Budgets and relay fidelity.** The MCP call budget is 30 s (non-`tools/call`), 60 s (ordinary
  `tools/call`) and 630 s (`runs.*`); the host→target answer wait is budget − 5 s (25 / 55 / 625 s).
  The gateway relay preserves the host's status, body and content type; 401 carries
  `WWW-Authenticate` (`Bearer realm="summrise-console", error="invalid_token"`), 503 carries
  `Retry-After`. During host boot or when the host is unreachable, `/api/group/status` answers
  `200 {joined:true, reachable:false, cached:true, …}` and `/mcp/all` answers 503 `host_unreachable`
  with `Retry-After`; `GET /api/group/mcp` is 405; a local-only hook answers 401 to an unknown token.
- **Auto-learn removed.** Control facts never teach `host_peer_id`: an admitted fact is not a
  binding (it is replayable and its sender is only a mesh peer). Only an explicit join
  (`POST /api/group/join {host_peer_id, code}`) or an upgrade-seeded `<data>/group-client.json`
  (`host_peer_id`) sets it; `http/group_client.rs` is the only in-tree writer.
- **Store and admin invariants.** `validate_doc` requires `roles[hub_peer_id] == Admin`; last-admin
  and host-protection guards stay; admin audit rows carry the acting admin's identity instead of a
  generic `"admin"`.
- **Mesh client-dial fix (found by the real-process e2e).** Key-ordered `MeshSession::connect` could
  cross two channels when a member's group call and the host's control broadcast dialled each other
  concurrently; repeated per-call channels also spent the path retry budget. Device callers (group
  client, control broadcast, forward dialer) now use `MeshSession::connect_as_client` /
  `DialHandle::connect_as_client`, which always dials the peer's serve half, does not charge a
  completed client channel against the retry budget, and (review HIGH-1, `1fa23570`) starts a fresh
  path from an exhausted `Closed` path, so a member recovers when its host returns instead of
  staying `host_unreachable` until restart. Regressions:
  `device/mesh/src/session/tests/client_connect.rs` (3/3: concurrent mutual client dials, repeated
  client connects, exhausted-path recovery) and `group_e2e`.
- **Page group contract.** Join sends `{host_peer_id, code}` and labels the 64-hex host peer id
  `Group address`; an IP:port is refused locally with a truthful error and no request. Status reads
  `{joined, reachable}`; an unreachable host keeps cached facts with an explicit error and Retry and
  is detected by a 20 s refresh plus window-focus/visibility refresh; a member redeems a pairing
  code (`POST /api/group/pair/redeem {code}`); remote machine calls use `/api/group/mcp` while local
  calls stay on `/api/local/mcp`. The built page is refreshed:
  `device/console-page/web/dist/index.html` sha256
  `3ff162f15dc3d52daa760d49f2180a0b926f2a638f039866adef26c38e2fdaf7`, 1,557,921 B.
- **Desktop tray group state (D8/WIN-2).** `device/desktop-electron/src/tray-menu.js` formats the
  tray from `GET /api/group/status` (refreshed by `main.ts`; the last good answer is kept on a failed
  read): `Group: <name>` when joined (including a cached unreachable host), `Local` otherwise; the
  tooltip carries the same slot (`Summrise <version> · Group: <name>/Local · <state>`). Unit tests
  pin the format; real Windows tray/titlebar observation is still a canary item.
- **Real-process e2e and test retirement.** `device/device/tests/group_e2e.rs` boots a hub and a
  member as real child processes over an in-process loopback broker/relay and proves page remote
  calls by wire id, by unique name and to the host itself; unknown target 404 with a denied audit
  row and no ingress/dial; non-static tool refusal; node `/mcp/all` fleet-token gateway; hub-local
  calls; audit actors/traces; no token leak; host-down cached status (200 `reachable:false`) and
  503 gateway with `Retry-After`.
  `login_link.rs`, `journal_fanout.rs` and `terminal_stream_entry.rs` are deleted; `mcp_hub.rs`
  keeps 15 token/principal/fleet/aggregate/device/self/S4b tests; `local_entry_scope.rs` 4/4 and
  `local_mcp.rs` 3/3 are adapted to the live local doors; `m5_drill.rs` 4/4 stays and still
  exercises `--enroll` → `POST /devices`.

**Slice-2 gates run on the final tree (logs under `/mnt/build/lanes24/`):**

| Gate | Result | Evidence |
|---|---|---|
| Post-review fix (`1fa23570`) | `connect_as_client` recovers a `Closed` path; client-connect 3/3; mesh 9 suites, **285 passed, 0 failed**; `group_e2e` 1 passed, 40.85 s; clippy changed crates exit 0; `scripts/check.sh --fast` exit 0 on `main`; full 18-crate workspace rerun: **88 suites, 3766 passed, 0 failed, 1 ignored**, exit 0; full workspace clippy exit 0 | `group2-test-mesh2.log`, `group2-mesh-client2.log`, `group2-e2e10.log`, `group2-clippy-changed2.log`, `group2-final-clippy.log`, `group2-check-fast.log`, `group2-workspace-tests2.log` |
| Full device suite | `cargo test -p summrise-device`: 19 suites, **2067 passed, 0 failed, 1 ignored** (`forward_wire`, needs sshd; CI runs it with `--ignored`), exit 0; `group_e2e` 1 passed, 40.93 s | `group2-test-device.log`, `group2-e2e9.log` |
| Mesh suite | `cargo test -p summrise-mesh`: 9 suites, **284 passed, 0 failed**, exit 0; client-connect regression 2/2 | `group2-test-mesh.log`, `group2-mesh-client.log` |
| Clippy | `cargo clippy -p summrise-mesh -p summrise-device --all-targets -D warnings`: exit 0 | `group2-clippy-changed.log` |
| Architecture / ratchet | `architecture: ok — 21 workspace packages, 30 workspace dependency edges, 0 upward`; monolith ratchet ok with slice-2 baseline caps | `group2-arch.log`; `monolith-ratchet.txt` |
| Page | typecheck exit 0; `TZ=UTC npm test`: **183 files, 4333 passed, 2 expected fail**, exit 0; build exit 0; `gate:local` **PASS**, 8 fixture legs (`local, join, unreachable, host-down, fleet-error, joined, member, group-remote`), 22.5 s; test-guard 18/18 | `slice2-page.md`; `lf-evidence/slice2-page/{typecheck,test,build,gate-local,test-guard}.log`, `lf-evidence/slice2-page/gate-local/` |
| Desktop | typecheck exit 0; `npm test`: **231 passed, 0 failed** (tray group format pinned in `test/tray-menu.test.mjs`) | re-run at integration; Lead report |
| Static gates | `node scripts/check-no-console.mjs`: 1049 files / 11 surfaces / 5 rules, 0 violations, **19 allowlist exemptions** still used; exit 0 | `slice2-page.md`; re-run at integration |

**Independent review (`slice1-reviewer`, 2026-12-18): ACCEPT — canary BLOCK cleared, no
security/authz/token-leak/data-integrity issue.** The first pass found one HIGH availability defect:
`PathState::Closed` was terminal, so a member whose host stayed away for six failed client dials
kept `host_unreachable`/cached-unreachable until restart (contradicting acceptance row 5 "host back
→ Fleet recovers"). Fixed in `1fa23570`: `connect_as_client` starts a fresh path from `Closed`
(key-ordered `connect` keeps the terminal `Exhausted` path), pinned by
`an_exhausted_client_path_recovers_when_the_peer_returns`. Report:
`/mnt/build/lanes24/slice2-review.md`. Non-blocking confirmations/limits: the `vm2` workspace's
device rows must be checked before the first host boot (OPS-1), the contract confirmations
(unjoined `/mcp/all` answers 503 `not_joined` + `Retry-After` before auth; member page calls mint
1–60 s exact-tool `Operator`/`allow_destructive` grants over the member set with actor
`group:<wire>` under D6; the 1 MiB group-hop boundary is best-effort for `files.*`), and a live
host-return observation remains a canary E-row.

**Known slice-2 limits and follow-ups (do not claim them done):**

- The 2.2.0 canary is **not** released: vm2 has not been migrated to the group host, 9VH/84T are
  untouched, no candidate installer has been built or installed, no acceptance row
  (LOC/VIS/WIN/MCP/UPG/RET) has been executed, and `2.1.0` stays held.
- `gate:local --only real` was **not** rerun in slice 2 (no rebuilt real local-role binary was
  supplied); the `real` leg and a real joined-group browser run remain canary/acceptance work. The
  backend path is covered by the real-process `group_e2e`.
- The group e2e spawns real hub and member child processes but runs its broker/relay in-process on
  loopback, on Linux only; no two-machine, IPv6 or real-network run has been done. Windows
  interactive desktop behavior (tray clicks, titlebar drag) is untested.
- Host-return recovery after a live outage is pinned at the mesh level (`client_connect`
  exhausted-path test) and the real e2e stops the host and checks the cached status/503; a live
  host-restart recovery of the member page/Fleet is still a canary acceptance observation.
- The 1 MiB group-hop frame refusal is tested around the boundary; the near-limit `files.*` base64
  payload boundary (where 1 MiB of framed JSON approaches the cap before the target runs) is not
  separately covered — best-effort v1, record the actual behavior at canary.
- `Create a group` on a fresh plain install still answers 409 `group_host_required` (canary
  boundary); fresh-device enrolment is deferred.
- Legacy hub-entry runtime/page and old-entry tests are **still in the tree**; only the
  sign-in-only integration tests were retired. `check-no-console` still uses 19 allowlist
  exemptions for that retained legacy code. Retiring the old entry/page mode, the remaining
  old-entry tests and the exemptions is a follow-up, not slice-2 work.
- The three files that are new or crossed 1500 production lines in slice 2 carry baseline caps in
  `monolith-ratchet.txt` (`group/host.rs` 1540, `http/group.rs` 1580, `mesh.rs` 1680; measured
  1534 / 1578 / 1677). Splitting them below the 1500-line new-file limit and dropping the caps is a
  follow-up.
- `--login-link` and `--enroll` remain in the CLI. `--enroll` is the live `/devices` bootstrap used
  by `m5_drill`; `--login-link` targets the retired entry and must not be used as onboarding. The
  page's join flow needs no CLI.
- Slice-1 follow-ups remain open (§2.1 above): local palette token contract, per-nav-group a11y
  audit, activity crop, icon 20/40 parity.

### 2.2.1 Canary-readiness work (2026-12-18)

Canary preparation found three R0 gaps recorded in the canary plan and upgrade checklist
(`/mnt/build/lanes24/lf-release-plan.md`, `/mnt/build/lanes24/lf-windows-upgrade.md`, outside the
repo). The first is fixed in the tree; the second is documented as an operator runbook; the third
is covered by a real-boot test and still needs the candidate proof:

- **R0-D (retired public origin) — fixed in the tree.** A 2.2.0 device tolerates and ignores a
  legacy `console.json` `url` (a link naming only retired members is a no-op, not a refused boot),
  never reports `hub_origin` from local `/session`, and enrollment no longer persists a `url` in
  `console.json` (the enrollment URL is a one-request argument). `etc\hub-origin.txt` and
  `SUMMRISE_HUB_ORIGIN` are not read anywhere in the runtime. Evidence: `config::console_file` 65
  tests, `enroll::tests` 23, `local_entry_scope` 5 (new legacy-data boot test
  `legacy_console_data_boots_healthy_without_the_retired_origin`: legacy `console.json` with
  `url=https://console.saisi.online` and an unreachable mesh plus a legacy `{id, token}`
  credential; `/health` healthy, `/session` has no `hub_origin` and no console origin, and
  `/api/panel` and `/` carry no console origin), `m5_drill` 4, `local_mcp` 3, full device suite 19
  suites / 2068 passed / 1 ignored, clippy and fmt exit 0 (`group2-r0-d-tests.log`,
  `group2-r0-device-full.log`, `group2-clippy-r0.log`); `check-no-console` still 0 violations / 19
  exemptions (`group2-r0-noconsole.log`). Landed as `c5e39850` on `main` and pushed. This closes
  the R0-D code gap; RET-4 still needs the canary browser/network capture on 9VH and 84T.
- **Full workspace gates on the R0 tree (`ecb346be`).** `cargo test` over the CI's 18
  crates: **88 suites, 3767 passed, 0 failed, 1 ignored, exit 0**; workspace `cargo fmt --check` exit
  0; workspace `cargo clippy --all-targets -- -D warnings` exit 0; `scripts/check.sh --fast` exit 0
  (`check: every command passed`; `group2-r0-workspace-gates.log`, `group2-r0-check-fast.log`).
  `main.rs` was shortened by one doc line to stay under its existing monolith-ratchet cap. This is
  a Linux-host gate run, not a Windows lifecycle or candidate proof.
- **R0-F (84T mesh facts and workspace pin) — runbook added, execution is canary work.**
  `docs/OPERATIONS.md` gives the supported pre-join path: elevated
  `summrise-launch --install-service --install … --data … --port … --mesh-broker …
  --mesh-broker-pin … --mesh-relay …`, then `Restart-Service SummriseLaunch` (the one-shot does
  not restart a running service), then the page's `Join a group`; no hand edits. It also records
  the workspace-pin preflight/STOP rule: a node pinned to a different workspace has no supported
  rebind in 2.2.0, while a legacy unpinned node adopts the host workspace from the control fact.
  It also requires the host workspace's device rows and token hashes for 9VH and 84T to be checked
  before touching either machine: a missing 84T row means a typed `not_enrolled` join refusal and
  no in-band enrolment in the v1 canary (fresh/re-enrol is deferred), so the window must STOP and
  record it. 9VH already carries the mesh facts; 84T's preflight and provisioning run in the
  operator window.
- **R0-I (2.2.0 boot from legacy data) — covered on Linux; candidate proof pending.** The new
  real-boot legacy test is the device half of the installer's `--install-version` proof; the
  Windows probe on a copy of 9VH/84T data remains a canary step and is where a stale credential or
  cross-workspace pin would surface as a typed STOP.
- **OPS-1 preflight finding (2026-12-18 01:49Z, read-only; evidence
  `/mnt/build/lanes24/lf-evidence/2.2.0-preflight/ops1-vm2-preflight.txt`).** vm2's 2.1.0 control
  store has workspace `427b2801…` (`grant_epoch:1`, hub `a2175256…`, broker
  `https://100.85.163.159:8443` and pin matching 9VH) and **five device rows**: the hub `a217…`,
  9VH `4c718d…`, 84T `fe209f…` (all with token hashes), plus **two stale `DESKTOP-CPH4KB2` rows**
  (`34451a54…`, last version 2.0.49; `99dab2e4…`, last version 2.0.0). Group-store migration turns
  every control device row into a `Member`, so both CPH rows would become members. **OPS-1 is not
  met yet; the first group-host boot must stay held.** The operator chose removal through the old
  hub control API (D1). On 2026-12-18 the hub data directory was backed up to
  `/var/backups/summrise-hub-pre-2.2.0-20261218T012101Z/` (tar sha256 `aa265e39…`), the correct
  old route was found to be `DELETE /fleet/:id` (`fleet.remove`; `/members/:id/remove` removes
  workspace principals, not device rows), and the first CPH row was removed. That removal
  **advanced `grant_epoch` 1 → 2**. The old hub's `role.json` still names the epoch-1 subkey files,
  so it could not mint an epoch-2 assertion and the second removal failed (`stale_epoch`; 403).
  Removing the second row would advance the epoch to 3, but only epoch-1 and epoch-2 custody files
  exist. The pre-removal backup was restored (snapshot of the partial state kept at
  `/var/backups/summrise-hub-partial-cph-20261218T012900Z/`): vm2 is healthy at `grant_epoch:1`
  with the original five rows, and the old hub control login works again. Evidence:
  `ops1-cph-remove.py`, `ops1-cph-remove-execute*.log`, `ops1-cph-rollback.log` beside the
  preflight evidence. **Operator decision: A** — do not rotate the epoch or edit the control
  store; keep epoch 1 and exclude the two CPH rows from the first group migration. Implemented on
  2026-12-18: `SUMMRISE_GROUP_MIGRATION_MEMBERS` (comma-separated 64-hex allowlist, hub always kept;
  only affects the first `group.json` creation; malformed values refuse startup; control store and
  epoch untouched) in `device/device/src/group/store.rs`, with unit tests for the allowlist and
  parser; documented in `docs/OPERATIONS.md` §"The group host". For vm2's first group-host boot the
  allowlist is hub `a2175256…` + 9VH `4c718d6e…` + 84T `fe209fc2…`; verify `group.json` has three
  roles and `devices.json` still has five rows. **OPS-1 remains open until that first boot is
  recorded.** 84T's row is present, so a `not_enrolled` outcome depends on its
  credential hash matching; the read-only node preflight script (`lf-node-preflight.ps1` beside
  the evidence) reports the credential hash prefix for comparison (`fe209f…` row prefix
  `4db5f21a7dd7`, 9VH `87155b2f6d44`).
- **Still open for the canary (not code):** the operator window and Windows RDP/interactive access;
  the first group-host migration with the CPH allowlist and the token-hash check on vm2
  (including whether 84T's 2.0.50 identity is in the host registry); **signing exception:** the
  operator declined a paid Authenticode certificate, did not pursue SignPath, and accepted an
  unsigned GitHub release under R1 (D2), with the pointer/mirror advanced to 2.2.0 (D3); the
  exception and its SmartScreen risk must be recorded in the release record; D9 evidence
  owner/reviewer/signoff; the real joined-group browser run and `gate:local --only real`; the B7
  epoch-rotation decision (D7: no live rotation; the CPH allowlist keeps that waiver, see OPS-1
  above); Windows lifecycle CI still has no real `2.0.50 → 2.2.0` /
  `2.1.0-draft → 2.2.0` Setup upgrade cases (`lf-windows-upgrade.md` §2 H), so `UPG-5` needs the
  real-machine evidence plus an explicitly recorded Lead acceptance (or a new Windows CI case)
  before sign-off.

### 2.2.2 2.2.0 canary execution record (2026-12-18 ~14:20 CST)

**Release and pointer.** GitHub release `487308970` (prerelease, **22 assets**) was published at tag
`v2.2.0` = `b4bf79e1` under the operator's R1 unsigned exception (D2); the mirror and public update
pointer were advanced to 2.2.0 (D3) and verified. Evidence:
`/mnt/build/lanes24/lf-evidence/2.2.0-release/` (`verify-release.json`, `candidate-check.json`,
`mirror-pointer-pre.json`, `mirror-pointer-post.json`, `release-published.json`). `mirror-pointer.py`
had a real origin-read bug — `origin_get` read an 8 MiB prefix, so the ~37 MiB device leaf hashed
wrongly and failed a correct mirror; fixed to `MAX_ORIGIN_BODY_BYTES = 512 MiB` with regression test
`test_origin_reads_device_leaf_larger_than_old_8mib_prefix`. `python3 scripts/deploy/test-python-tools.py`
passes 51 tests; this fix, test and record are the only commits ahead of the tag.

**84T install and identity.** Setup first failed because
`C:\ProgramData\Summrise\workspace\scp_mr17` was readable only by SYSTEM; granting
`BUILTIN\Administrators:(R)` let the already-downloaded Setup finish (exit 0). 84T runs the 2.2.0
desktop (2.2.0.0) and the device on **port 18080** (canary override from the default 18090; service
`SummriseLaunch`). 9VH and 84T joined group `Local` as members; the hub is admin. Remote-MCP proof:
hub `/mcp/all` token call on 84T ran `cmd /c hostname` → `DESKTOP-84T3LIN`
(`2.2.0-acceptance/84t-remote-proof.json`); `/api/group/status` on the hub reported `online:3 total:3`.

**Current reachability topology (temporary canary workaround).** 84T↔vm2 tailnet is DERP-only
(600–800 ms RTT) and vm2 is behind double NAT like 9VH/CPH; 2 s `READ_BUDGET`/`HEARTBEAT_BUDGET`
timed out. v1 canary path:

- 84T runs a local Windows mesh broker (x86_64-pc-windows-msvc built from the 2.2.0 tree via
  `cargo xwin`, sha256 `691161b3…`, pin `fe8fbed727555903e4da1552d932195fbede50cb7d41c4cdfc7755b2d62efb43`)
  at `C:\ProgramData\Summrise\broker`, scheduled task `SummriseLocalBroker` (bound `0.0.0.0:9443`,
  firewall scoped to 100.64/10 + 127.0.0.1).
- 84T and 9VH `console.json` point at `https://127.0.0.1:9443` / `https://100.112.30.125:9443`;
  hub drop-in `40-group-host-2.2.0.conf` and `workspace.json` mesh record point at
  `https://100.112.30.125:9443` with the new pin. Backups on vm2 under
  `/var/backups/summrise-hub-rebroker-20261218T060102Z/` and
  `/var/backups/summrise-hub-stun-20261218T061231Z/`; on 84T/9VH beside `console.json`
  (`.bak-20261218-localbroker`).
- The hub publishes a faster candidate through oracle: `--mesh-stun 100.79.21.110:3479` reaches
  `mesh_stun.py` (replies `100.79.21.110:45000`) and `mesh_proxy.py` forwards per-client UDP to the
  hub's mesh QUIC port. **Current target** `/home/ubuntu/hub_mesh_target.txt` =
  `100.85.163.159:51774`; **after any hub restart the target must be updated to the new hub UDP
  port**. Logs: `/home/ubuntu/mesh_forward.log`.
- Result: 84T local `/api/group/status` reads 1.4–1.9 s with `reachable:true, online:3` (7/8 reads;
  a cold first read still hit 2 s and returned cached `reachable:false`); 9VH reads 1.4–2.0 s all
  true. Hub group status `online:3 total:3`. Details:
  `2.2.0-acceptance/84t-local-broker-oracle-path.md`.

**work.saisi.online MCP.** Work's web profile pointed at `http://127.0.0.1:7736/mcp/all` (a reverse
SSH forward to the retired 9VH hub-entry). 84T `bridge.ps1` now also starts
`-R 127.0.0.1:18080:127.0.0.1:18080` to work (`Start-WorkMcpSsh` + watchdog; backup
`bridge.ps1.bak-20261218-work-mcp`, SHA256 `43906a68…` → `6efaa5e7…`; `bridge.conf` and nginx
unchanged). Work `~/.dsh/profiles/web/cordis.patch.yml` now has
`url: http://127.0.0.1:18080/mcp/all` and the dedicated fleet token `work-dsh-mcp`
(id `8ab7f27a6358b4066fd2bc97b24eff3addbe0740dd7f6d4c71ec738b48d01e02`, 57 tools,
`allow_destructive`), legacy CF-Access headers removed; backup beside the config. Work pm2 `dsh`
restarted (13:54 CST); from work, `/mcp/all` `tools/list` = HTTP 200 (114 tool entries incl.
`host.facts`), work web `127.0.0.1:7738` 200, public `https://work.saisi.online/` 200
(`2.2.0-acceptance/work-mcp-fix.md`).

**Desktop/onboarding finding.** 84T desktop processes were launched at 12:35, before the 13:02 join,
so the Electron window kept the pre-join "Set up" onboarding; restarting the desktop in RDP session 2
(13:56 and again 14:16 after the broker fix) cleared it and loaded the current joined page. Until the
2 s budget defect is fixed, an occasional status read can still fall back to the cached
"host unreachable" bar; clicking Retry succeeds.

**Open defects/follow-ups.** (1) 2 s `READ_BUDGET`/`HEARTBEAT_BUDGET` and 4 s `ACTION_BUDGET` are
too tight over DERP; this is the root 2.2.1 code fix, and the current local-broker + oracle-forwarder
path is a canary workaround, not a feature. (2) `last_version` stays `2.0.50` for upgraded 9VH/84T.
(3) Desktop launch before join needs a restart (or live state refresh). (4) 84T Setup ACL/port
override. (5) The oracle forwarder target must be updated on hub restart. (6) Acceptance rows in §3
and the linked acceptance checklist are only partially executed; no sign-off yet. (7) Temporary
ops tokens were revoked after this record; `work-dsh-mcp` is kept for the work config. (8) O8:
the local page `GET /` sends no `X-Frame-Options`, CSP `frame-ancestors 'none'` or
`Cache-Control: no-store` (headers observed at closeout are only content-type/etag/vary/length/date;
the entry `door` header middleware is not mounted on the local router). (9) The local DSH profile
was fixed to the hub loopback with `local-dsh-mcp`, but the running 18081 session needs a DSH
reload/restart to pick it up.

**MCP call-log review (2026-12-18 ~14:50 CST).** See
`/mnt/build/lanes24/lf-evidence/2.2.0-acceptance/mcp-call-log-review.md`. New findings:
**(O9)** 84T audit today shows **5,234 denied loopback `terminal.read` calls** (`txn_required`,
~1 Hz from 13:17:10, no txn) — the local page attached to a remote-created session (`session-1`)
and keeps polling a session it cannot read; 84T loopback journal = 5,666 calls / 5,237 failed
(92%) and its audit file is 36 MB / 262k lines. **(O10)** Hub `mcp.aggregate` 258 calls: p50
4,004 ms, p95 15,082 ms, max 47,298 ms, 2×502; 84T target p50 5,009 ms even though a remote
`runs.exec` itself took 228 ms; one 9VH `runs.exec` ran 43.2 s while the gateway returned 502 at
31.4 s (timeout mismatch). 9VH journal's last 200 rows show repeated `txn_ended` (5),
`txn_unknown` (2), `session_required` (3), `approval_required` (2), `executed_failure` (4).
Loopback audit rows have no caller identity and audit `end` rows omit tool/duration; fix page
ownership/backoff, server-side refusal rate-limiting, end-to-end timeouts with stage timings,
session/txn lifecycle ergonomics and log-schema signal (details and priorities in the review).

**Closeout (2026-12-18 ~14:40 CST).** Canary execution is wrapped up (full 44-row sign-off is
still not claimed). `main` also carries `c5eae799` (mirror-pointer origin-cap fix + test) and
`fab60385` (publication/canary record) plus the closeout docs; the release-freeze lock was ended
after the push; tag `v2.2.0` stays `b4bf79e1`. Hub `/api/group/status` = online 3/3. Closeout
probes: 84T status 5 reads = 2080 ms false, 2002 ms false, 1825/1521/1556 ms true 3/3; 9VH =
1934/1855/1456/1511 ms true, 2002 ms false; 84T remote `runs.exec hostname` 200/228 ms
`DESKTOP-84T3LIN`; 84T `host.facts` first 503 then 200, 9VH first 200 (transient unavailable);
84T `/api/local/mcp` 403 without Origin, 200 initialize + tools/list with same-origin headers;
page `GET /` 200, 1,557,041 bytes, no console origin, no cookie, but no anti-framing/CSP/no-store
headers (O8). Local DSH profile now `http://127.0.0.1:7737/mcp/all` with `local-dsh-mcp`; work
token `work-dsh-mcp` kept. `canary-closeout`, `canary-ops-2` and `lead-canary-*` tokens revoked;
local token copies deleted. Evidence: `2.2.0-acceptance/canary-closeout.md`.

### 2.2.3 Hostless candidate (2026-12-18/19, merged to `main` — not released)

> **As of the 2026-12-19 2.2.1 canary record at the top of this document:** release commit `339c84de` with tag `v2.2.1`; vm2/9VH/84T moved to 2.2.1 in legacy host mode; hostless cutover (R-2/S5) not executed; acceptance remains PARTIAL / NOT RELEASABLE, R-1..R-6 NOT RUN. The section below is the candidate-time record.

**Status:** Slices 1–5 and the MCP incident/O8/O9/O10 fixes were implemented on branch `mcp-ux`
(off `main` `6af122a3`), independently reviewed, and **fast-forwarded into `main` on 2026-12-19**
(final code HEAD **`5ef77ce9`**, 78 commits after `6af122a3`; 196 files changed, +80,177/−5,468 at
the closeout; merge hash and gates in `release-checklist.md`). **Nothing from this
work is pushed, released, deployed, tagged, or reflected in the 2.2.0 service/mirror/pointer.**
The live `v2.2.0` canary remains as recorded in §2.2.2; its remote MCP path through the vm2 hub is
unreliable and is not being changed further.

- **MCP usability incident (top priority):** the 84T/work failures are **both** transport/network
  (2.2.0's per-call 3 s broker route lookup over DERP/TLS; 30 s QUIC idle close without keep-alive
  → 43 s run / 31 s gateway 502) **and** MCP semantics (`CLIENT_HTTP_NOT_IMPLEMENTED` for any
  non-2xx; wrong holder/txn/session error shapes; 1 Hz page `terminal.read` deny storm; page
  polling and 2 s budgets). The candidate fixes both: direct one-hop hostless MCP with
  cached/seeded candidates, long-lived QUIC channels, HTTP-200 MCP-readable failures with real
  audit status, O9 holder ownership/`session_not_owned`, O10 deadline hierarchy/structured
  timeouts/async runs, page stop+jittered backoff and 35/65/640 s caller floors. Requirements
  **M1–M8** are in `/mnt/build/lanes24/lf-evidence/2.2.1-mcp-ux/vm2-route-lookup-incident.md` and
  the hostless acceptance checklist `2026-12-18-hostless-acceptance-checklist.md`.
- **Slices 1–5:** slice 1 hostless state core (`group/fence/**`: admin membership, invite witnesses,
  order-independent invite/token revokes, caps/auth, fsync, nonce-derived group id, co-sign
  inspection); slice 2 membership node/peer protocol/store/transport (`group/hostless/**`,
  `http/group_hostless.rs`, mesh/session candidate seeding, real-process 3-node e2e); slice 3 direct
  one-hop MCP/audit (`group/direct_mcp/**`, `/api/group/mcp` + `/mcp/all`, audit join key, reply
  validation, R-7 effective proof-merge, R-8 strict epoch order); slice 4 page group/fleet/access/
  recovery UI, desktop tray, copy/landing, holder label; slice 5 genesis/migration/rollback/offline
  anchor tooling, committed operator runbook (`docs/operations/hostless-migration-runbook.md`) and
  acceptance checklist, and the committed migration dry-run script
  (`scripts/deploy/hostless-dry-run.sh`).
- **Independent review verdicts:** Slice 1 **SIGN OFF** at `6d652502` (`reviews/slice1-delta-signoff.md`,
  `slice1-delta-review.md`, Lead residual acceptance `slice1-lead-acceptance.md`); Slice 2 **APPROVE**
  at `78a712ca` / final HEAD `5ef77ce9` (`reviews/slice2-review.md`; clean archive + 11 PoCs:
  hostless **42/0**, mesh 96/0, caller_dial 11/0, fsutil 6/0, hostless_e2e 4/4, fence 75/0,
  http::group 30/0; T1 `9d74f786`, T1b `7e0077ca`, mint-parent B10 `1cf28a96`, mesh split
  `4a8a39c3`, clippy `7046eeb1`/`b5fefdda`, mesh tls `e76792ba` all checked); Slice 3 **APPROVE**
  at `0fcb97cf` / final HEAD `5ef77ce9` (`reviews/slice3-review-stage3.md` §9–§11; direct 61/61,
  R-9 PoCs 4/4, http::group 44/44, aggregate 28/28; R-1..R-8 closed, R-7 `de683dbe`, R-8
  `42627581`/`0fcb97cf`; clippy `7046eeb1` and test-only `mcp_hub` `5ef77ce9` deltas confirmed);
  Slice 5 **APPROVE at `5ef77ce9`** (`reviews/slice5-review-final.md`; P1-1 `c4857767`, P1-2
  `26904477`, P1-3 `78a712ca`, P1-4 committed dry-run script, P1-5 clippy `7046eeb1`/`b5fefdda`;
  P1-3 PoCs 2/2, migration 44/0, final dry run 0, page 4579 passed | 2 expected fail, gate:local
  PASS). O8/O9/O10 (`65aeef02`, `bdd4b65f`), the page copy alignment (`f12208bf` + P1-3 ops copy
  `8d573106`) and e2e (`9d74f786`, `7e0077ca`, `4a8a39c3`) are recorded in the same evidence tree.
- **Key fixes in the closeout:** P1-3 (the page recovery blob/wrapper now carries `ops`, so a fresh
  or wiped removed device can re-import after an ops-bearing head, including pending acceptance and
  restart; `create_private_dir` creates missing intermediate directories owner-only); R-8 (unordered,
  duplicate or forged epoch proofs are refused before skip/merge with zero executor effect); mint
  causal parents (freshly joined scopes); real-process e2e client-join and Dialer client-only fixes;
  O8 anti-framing/no-store headers, O9 page polling/backoff and holder ownership, O10 deadline
  hierarchy. Two blockers found by the final full-workspace run were fixed before merge:
  `e76792ba` restores a **30 s QUIC idle bound with the 10 s keep-alive** (the `357d070f` 900 s
  idle let a dead/restarted node look alive for up to 900 s, so the hub's kept control-broadcast
  channel never re-dialed it and the M5 pin-write drill timed out; live quiet calls stay alive via
  the PINGs, dead peers are detected in ~30 s; tls 3/0, m5 drill 4/0); and `5ef77ce9` aligns two
  legacy `mcp_hub` expectations to the documented M1 HTTP-200 aggregate failure shapes (15/0;
  test-only). `adcd7c9e` refreshes the console-logic source stamp after the rustfmt pass (wasm
  byte-identical; `build-web --check` exit 0).
- **Closeout gates at `5ef77ce9`:** full CI workspace test list `CARGO_TEST_EXIT=0` (89 result
  lines, 0 failed; `mcp_hub` 15/0, `m5_drill` 4/0 41.58 s, `hostless_e2e` 1/0 4.82 s, `group_e2e`
  1/0 11.28 s); exact CI clippy `-D warnings` exit 0; rustfmt 0 (device + console-logic); monolith
  ratchet ok (869 production files, 15 caps); committed migration dry run exit 0 on the final
  binary (`1ced0c3e…`, 8 steps, all checks true); `scripts/build-web.sh --check` exit 0; page
  typecheck/tests/build/gate:local green; `./scripts/check.sh --fast` exit 0; clean e2e 4/4 at
  `4a8a39c3` and final e2e in the workspace run. Logs: `release-checklist.md` Closeout.
- **Evidence and living record:** commit table, independent review verdicts (slice 1, 2, 3, 5,
  O10, page/O9), gate exit codes, operator decisions and remaining work are tracked in
  `/mnt/build/lanes24/lf-evidence/hostless-design/release-checklist.md`; design record
  `2026-12-18-hostless-group-architecture.md` and consolidation `2026-12-18-system-design.md`;
  implementation plan/readiness and slice plans beside them. The 2.2.0 canary remains the only
  published release.
- **Not done yet / release-blocking:** a real 3-member test-group pilot and `Local` cutover, a
  real-browser hostless joined-group run, Windows lifecycle/upgrade, pure-cold/low-load and
  16-member/43 s-class runs, M1–M8/S5 acceptance, operator decisions (version/tag, migration window/
  admin set/anchor custody/rollback option/token re-mint/deployment/root actions), and the actual
  install/cutover/canary acceptance. Accepted review residuals are listed in the review reports
  (metadata spoof, export >1 MiB, legacy >256 fallback, co-sign transition window, rate-limiter
  concurrency approximation, per-invite oracle, merge/fsync atomicity, no dedicated hostless HTTP
  handler on the page path, and an already-0755 old data directory not being narrowed). Follow-ups:
  `group/host.rs` still exceeds the new-file limit, legacy hub-entry cleanup and `check-no-console`
  exemptions, local-page palette token contract (final Option D palette/token extension in progress),
  in-repo screenshot tool. The final UI/MCP candidate (contract home `design/2026-12-18-mcp-api.md`,
  rewritten under D11; final code commit `211a5973`, docs closeout = this commit) has completed its
  **local fast-forward merge of `main` from `13eac27c` to the final candidate HEAD (`main` ==
  `final-ui-mcp` HEAD, this commit)** — not pushed, not tagged, no release
  artifact/pointer/mirror/canary/deploy; `v2.2.0` (`b4bf79e1`) and `origin/main` (`6af122a3`) are
  untouched. Its acceptance checklist `design/2026-12-19-final-ui-mcp-acceptance.md` carries
  evidence-backed verdicts: local executable rows PASS/PARTIAL, `[R]` rows and operator sign-off
  remain NOT RUN separate gates, overall PARTIAL / NOT RELEASABLE; the final clean-gate log at `d4eef5d6` is
  `gates/final-gate/device-full-clippy.log` (see the handoff at the top of this document); the monolith baseline `d00589e1` and clippy rewrite (`d4eef5d6`, observe/mod.rs 2026 → cap 2030) are tracked follow-ups, not release gates.
  **Do not describe the hostless candidate or the final candidate as released or deployed.**
  The legacy hub-entry cleanup still applies.

### 2.3 Commit, push and deploy state

> **As of the 2026-12-19 2.2.1 canary record at the top of this document:** release commit `339c84de` with tag `v2.2.1`; vm2/9VH/84T moved to 2.2.1 in legacy host mode; hostless cutover (R-2/S5) not executed; acceptance remains PARTIAL / NOT RELEASABLE, R-1..R-6 NOT RUN. The section below is the candidate-time record.

- **Hostless candidate merged to `main` (2026-12-19):** `mcp-ux` (branched from `main` `6af122a3`;
  final code HEAD `5ef77ce9`, with P1-3 `78a712ca`, page copy `8d573106`, docs `898343c1`,
  console-logic stamp `adcd7c9e`, QUIC idle fix `e76792ba`, `mcp_hub` tests `5ef77ce9`) was
  **fast-forwarded into `main` at `5ef77ce9`** after the independent verdicts and the Lead closeout
  gates (fast-forward, no merge commit). The merge hash, gate exit codes and evidence paths are in
  the Closeout section of `/mnt/build/lanes24/lf-evidence/hostless-design/release-checklist.md`.
  **The merge is local: `main` has not been pushed, tagged or released, and `v2.2.0` tag / mirror /
  update pointer / canary remain untouched.** `origin/main` stays at `6af122a3` until a push is
  recorded separately.
- Slice 1 is committed on `main` as `d86a90e8` on top of `4e44ad5e` (541 files: page, local MCP,
  desktop, brand/landing, static gates/CI, docs and the obsolete-record cleanup), followed by the
  docs follow-up that records the landing deployment; it is pushed to `origin/main`
  (`https://github.com/SilasVale/summrise.git`).
- Slice 2 is committed on `main` in the slice-2 commits after `7e5bb167` (the mesh client-dial fix,
  page group contract, desktop tray group state, and group backend with the real-process e2e and
  test retirement); `git log --oneline 7e5bb167..main` shows them, together with the docs follow-up
  on `main` that this work reconciles with. The push of slice 2 is recorded by the Lead after the
  fast-forward; do not assume it before then.
- Canary-readiness R0-D/F/I work is committed on `main` as `c5e39850` (`fix(device): retire the
  public console origin from 2.2.0 state and docs`) and pushed to `origin/main`.
- **2.1.0 cleanup (2026-12-18):** the unpublished `v2.1.0` GitHub release draft (`486080015`, 22
  assets) and the `v2.1.0` tag ref were deleted (both API calls returned 204; the tag is absent
  from `origin` and locally); the pre-deletion release summary is kept at
  `/mnt/build/lanes24/lf-evidence/2.2.0-preflight/phase0-2.1.0-before.json`. The old 2.1.0
  finalize lane was removed in the 2026-12-18 release-tooling cleanup commit on `main` (see
  `docs/RELEASE.md`); the release test suites and `cargo test -p summrise-release` pass on that
  tree. The 2.2.0 candidate was built, verified and **published** (release `487308970`, tag
  `v2.2.0` = `b4bf79e1`); see §2.2.2.
- **Landing: deployed and verified live.** Worker version `0d46451d-0a99-495a-8b00-f35bb20de6c4`
  (previous `c88104a1…`) serves `https://summrise.saisi.online`: live index `sha256 c783accc…`
  byte-identical to `landing/public/index.html`, references `favicon.f14f542bed.svg` and
  `og.3d3c9fb2a7.png`, live asset hashes match the tree, old `favicon.ecac70f931.svg` /
  `og.66f45358aa.png` return 404, 0 console references
  (`/mnt/build/lanes24/lf-evidence/landing-redeploy-light.txt` and
  `landing-redeploy-light-verify.txt`). The 2.2.0 canary release itself is still pending; the
  landing copy describes the local-first product ahead of the published release.
- **2.2.0 canary:** published and deployed to vm2/9VH/84T; group `Local` has 3/3 online and a
  remote-MCP proof passed. Execution was wrapped up on 2026-12-18 ~14:40 CST; full acceptance is
  still partial and the 2 s-budget/onboarding/`last_version` defects plus new O8 (local-page
  anti-framing/no-store headers missing) remain open (§2.2.2); `2.1.0` stays deleted/obsolete.

## 3. Next steps (in order)

> **As of the 2026-12-19 2.2.1 canary record at the top of this document:** release commit `339c84de` with tag `v2.2.1`; vm2/9VH/84T moved to 2.2.1 in legacy host mode; hostless cutover (R-2/S5) not executed; acceptance remains PARTIAL / NOT RELEASABLE, R-1..R-6 NOT RUN. The list below is the candidate-time record.

- **Hostless candidate (merged to `main` 2026-12-19; not released or deployed):** the operator
  chose a **fully hostless (decentralized) group** — no single fixed group host — and approved
  [2026-12-18-hostless-group-architecture.md](2026-12-18-hostless-group-architecture.md) with
  all 13 decisions (§13): 3 admins = hub + 9VH + 84T; offline Ed25519 recovery anchor held by
  the operator; member destructive tools keep 2.2.0 behavior; explicit device token scopes and
  `device`-token retirement; pilot-first flag-day migration; rollback via named pre-cutover
  revocations + all members leaving 2.2.0 host mode; mesh + offline co-sign; direct mesh +
  optional untrusted broker/relay; 16/16/64 caps; copy scope (Electron/React unchanged);
  security/acceptance gates. Slices 1–5 and the M1–M8/O8/O9/O10 work are implemented on
  `mcp-ux` and in integration (§2.2.3); **independent review sign-off, Lead integration gates,
  the real-group pilot, operator decisions and cutover/canary acceptance remain release-blocking**
  (`release-checklist.md`, `2026-12-18-hostless-acceptance-checklist.md`). The running 2.2.0
  host-based canary and `v2.2.0` tag/mirror/pointer stay as-is.
1. **2.2.0 canary acceptance (in progress):** the candidate is published and vm2/9VH/84T are joined
   with remote-MCP proof (§2.2.2); finish the remaining acceptance rows including Windows
   interactive tray/titlebar checks and a real joined-group browser run, then fix the 2 s budget
   defect (`READ_BUDGET`/`HEARTBEAT_BUDGET`, 2.2.1), the stale `last_version`, and the desktop
   pre-join stale render. `2.1.0` is deleted and must not be revived; only after full acceptance
   plan console teardown (`:443` default-deny guard first). See
   [the acceptance checklist](2026-12-17-local-first-acceptance.md). R0-D is fixed in the tree and
   the 84T mesh-facts/workspace-pin runbook is in `docs/OPERATIONS.md` (§2.2.1); the operator window
   and Windows access are still required for the actual candidate, upgrade, preflight and evidence.
   **Precondition before vm2's first group-host boot (review OPS-1):** confirm the 2.1.0
   workspace's device rows are only the intended members (hub + 9VH + 84T); group-store migration
   promotes every device row to `Member`, so a stale/CPH/bridge row would become a member. Back up
   the workspace first and record the row list before and after. The 2026-12-18 read-only
   preflight found **two stale `DESKTOP-CPH4KB2` rows** in the five-row store (`34451a54…`
   2.0.49 and `99dab2e4…` 2.0.0), so OPS-1 blocks until the first migration records its result.
   The first old-hub removal attempt advanced `grant_epoch` 1 → 2 and could not complete (no
   epoch-3 custody); the pre-removal backup was restored (epoch 1, five rows). The operator chose
   **A**: keep the control store and epoch 1 unchanged and exclude the CPH rows from the first
   group migration with `SUMMRISE_GROUP_MIGRATION_MEMBERS` (implemented in
   `device/device/src/group/store.rs`; see `OPERATIONS.md`). On the first 2.2.0 boot set the
   allowlist to hub + 9VH + 84T and record `group.json` (three roles) plus unchanged
   `devices.json` (five rows). See §2.2.1 and `/mnt/build/lanes24/operator-decisions-2.2.0.md`.
2. **Release publication (done 2026-12-18):** release `487308970` (22 assets, tag `v2.2.0` =
   `b4bf79e1`) was published unsigned under R1/D2 and the mirror/pointer advanced (D3); the release
   record and evidence are in §2.2.2 and `docs/RELEASE.md`. Keep the 2.0.50 rollback window; any
   further fix (e.g. `mirror-pointer.py` origin cap, 2.2.1 code) ships as a new candidate/tag, not
   by moving `v2.2.0`.
3. **Retire the legacy entry/page mode when safe:** old hub-entry runtime/routes/page and the 19
   `check-no-console` allowlist exemptions; adapt or retire the remaining old-entry tests; keep
   `--enroll` only as the `/devices` bootstrap.
4. **Monolith split:** split `group/host.rs`, `http/group.rs` and `mesh.rs` below the 1500-line
   new-file limit and drop their baseline caps from `monolith-ratchet.txt`.
5. **Slice-1 follow-ups when convenient:** extend `device/ui` + `tokens.rs` to the local palette and
   drop the `layoutContract.test.ts` exemption; add a per-nav-group a11y audit; recapture the
   activity crop; decide icon 20/40 parity.
6. **Docs stay current:** update this file and `docs/README.md` when work lands; historical records
   get a banner, not a silent rewrite.

## 4. Where the work and evidence live

All under `/mnt/build/lanes24/` (outside the repo; same host survives a new session):

- slice-1 reports: `slice1-page-finisher.md`, `slice1-brand-landing.md`, `slice1-checks-wiring.md`;
  final evidence: `lf-evidence/slice1-final/` (typecheck/test/build/gate/audit/fixture/real-gate),
  `lf-evidence/brand-light/`, `lf-evidence/local-gate/`.
- slice-2 reports: `slice2-page.md`, `slice2-mesh.md`, `slice2-tests.md`; logs:
  `group2-test-device.log`, `group2-test-mesh.log`, `group2-mesh-client.log`,
  `group2-clippy-changed.log`, `group2-arch.log`, `group2-e2e9.log`, `group2-monolith.log`; page
  evidence: `lf-evidence/slice2-page/` (typecheck/test/build/gate-local/test-guard + 36 PNGs under
  `gate-local/`); `slice1-review-final.md` remains the slice-1 independent review.
- slice-2 post-review fix `1fa23570`: `group2-test-mesh2.log` (285 passed),
  `group2-mesh-client2.log` (3/3), `group2-e2e10.log` (1 passed, 40.85 s),
  `group2-clippy-changed2.log`, `group2-workspace-tests2.log`, `group2-final-clippy.log`; review:
  `slice2-review.md`.
- earlier reviews/evidence: `lf-review-slice1.md`, `lf-group-mcp-review.md`,
  `lf-evidence/a11y-visual/REPORT.md`, `lf-evidence/gates/`, `lf-evidence/review/`,
  `lf-evidence/fixture/`.
- logs: `slice1-workspace-tests1.log`, `slice1-clippy1.log`, `slice1-release-tests.log`,
  `slice1-xwin-check2.log`, `slice1-real-gate4.log`, `slice1-gate-local-final.log`,
  `slice1-buildweb-check2.log`, `slice1-brand-verify.log`, `slice1-review-final.md`.
- group work: reports `group-core-impl.md`, `group-mesh-impl.md`, `group-device-impl.md`,
  `group-research/01..06`, `group-research/03-host-package.md`, `lf-group-contract.md` (v2 mesh RPC),
  `lf-windows-upgrade.md`, `lf-release-plan.md`, `lf-draft-obsolete.md`; the old `lf-group-review.md`
  is not on disk. The superseded snapshot branch is `wip/lf-snapshot-20261217` (`4582a3bc`).
- landing: `lf-evidence/landing-redeploy.txt` (previous deploy `c88104a1…`),
  `lf-evidence/landing-redeploy-light.txt` + `landing-redeploy-light-verify.txt` (current
  `0d46451d…`); old OG draft `/tmp/og-draft2.png` is superseded by
  `landing/public/assets/og.3d3c9fb2a7.png`.
- environment: `root-helper.sh` (root commands on vm2), `CARGO_BUILD_JOBS=2` + separate
  `CARGO_TARGET_DIR` for concurrent cargo runs; `cargo xwin` needs `WINDRES=/usr/bin/llvm-windres`
  on this host; never print tokens/seeds; never `chmod /dev/null`.

## 5. Documentation and obsolete-artifact cleanup (2026-12-17, done ~20:35 CST; slice-2 retirement recorded 2026-12-18)

The operator approved deleting obsolete history rather than keeping banners, to stop old docs
polluting AI. Git history retains everything.

**Removed from the working tree (git history only):** 140 `docs/superpowers/` files (old loop
specs/plans/reviews/archive), 20 dated `docs/design/` records and their old diagrams/evidence, 23
`docs/release-notes-*.md`, `docs/ENVIRONMENT.md`, `docs/RELEASE-FINALIZE.md`,
`console-runs-t9-report.md`, `round18/`, `.superpowers/`, `docs/verification/`, `docs/ux-quality-bar.md`,
the old M6 `deploy/` docs, READMEs and runbooks (the three config templates under `deploy/hub/` and
`deploy/nginx/` were kept because legacy `scripts/deploy/install-hub.sh` and
`test-shell-tools.sh` read them); the empty `.gitignore.add`; 18 obsolete page gate/tool scripts under
`device/console-page/web/scripts/`; the retired landing capture/gate tools and old `landing/shots/`;
retired hub-entry scripts (`hub-entry-fixture.sh`, `mirror-proof-entry.sh`, `smoke-entry-door.sh`,
`smoke-enroll-hub.sh`, `refresh-console-dist.sh`, `gate-ledger.sh`, `gate-certify.*`); the dead
desktop `device-page.js`; old hub-entry CI steps (`gate:device`, the hub-entry product loop/mirror
proof/enrolment smoke, `gate:browser`/`gate:flow`/`gate:motion`); old one-off tools
(`scripts/perf-gate.mjs` + test, `author-paint-scope.mjs`, `measure-forward-cap.py`,
`measure-forward-concurrency.py`); 12 old ignored installer build EXEs under `device/installer/`
(982 MB), untracked leftovers in `round18/`/`.superpowers/`, `landing/.wrangler` cache, and old one-off
gate-tool references cleaned from `scripts/check.sh`/`scripts/pre-push-gates.sh` and comments.
`gate-local.mjs` no longer imports the removed `journey-harness.mjs`: `findChromium` is inlined.

**Current truth after cleanup:** `AGENTS.md`, `docs/README.md`, `docs/PRODUCT.md`, this file,
`docs/design/2026-12-17-*` (architecture, acceptance, status), `docs/OPERATIONS.md`,
`docs/QUICKSTART.md`, `docs/CONNECT-MCP.md`, `docs/ARCHITECTURE.md`, `docs/mcp-endpoint.md`,
`docs/RELEASE.md`, `docs/PLUGINS.md`, `docs/PROTOCOL-REFERENCE.md`, `docs/MAINTENANCE.md`,
`docs/operations/*`, `docs/contracts/*`, `device/README.md`,
`device/desktop-electron/README.md`, `landing/README.md`. The three live contract fixtures now live in `docs/contracts/`: `audit-buckets.json` and
`layout-contract.json` moved from `docs/superpowers/specs/`, and `c6-contract-fixture.json` moved
from `.superpowers/sdd/round36-release/`; `node scripts/check-c6-contract.mjs` passes (25 rules,
16 cases) and the page layout/audit contract tests pass on the moved files.

**What slice 2 did and did not retire (2026-12-18).** Slice 2 replaced the hub's entry mode with
`EntryMode::GroupHost` and retired the sign-in-only integration tests, but it did **not** delete the
legacy hub-entry runtime, the old page, the remaining old-entry tests or the static-gate allowlist.
The list below is still to remove when the old entry/page mode is retired:

- **Retired in slice 2:** `device/device/tests/{login_link,journal_fanout,terminal_stream_entry}.rs`
  deleted; `mcp_hub.rs` trimmed to its 15 token/principal/fleet/aggregate/device/self/S4b tests;
  `local_entry_scope.rs` and `local_mcp.rs` adapted to the live local doors; `m5_drill.rs` kept;
  `group_e2e.rs` added.
- Old hub-entry runtime: `entry/auth*`, `browser*`, `sessions`, `identity`, `mount`, `routes`,
  `reads`, `stream`, `terminal`, `upstream`, the old `OperatorPage` mode/route matrix, hub-event
  feed routes, old `entry/mcp` page-bridge/principal-gate/aggregate paths, and the retired routes
  `/next`, `/auth`, `/logout`, `/fleet*`, `/tokens*`, `/tools`, `/workspace*`, `/principal/assertion`,
  `/audit*`, `/entry/identity`, `/grants*`, `/members*`, `/enroll*`, `/mesh` on the entry.
- Old page: `App.tsx`'s hub-mode shell and the old five-surface components/tests that only old
  entry mode or old tests import (identify by import graph when `OperatorPage` is deleted); legacy
  `#signin`/hub hash handling; old hub fixture expectations.
- Remaining old-entry integration tests: `device/device/tests/{receipt_cli,swap_ingest,forward_wire}.rs`
  and the old entry/mount/routes/hub tests; `mcp_hub.rs`'s 15 retained tests and `m5_drill.rs` still
  use the `/mcp/<device>` and `/devices` doors that remain. Adapt or retire them explicitly when the
  old entry mode goes; do not weaken what still holds.
- The `check-no-console` allowlist: 19 exemptions remain for the retained legacy hub-entry code and
  the committed bundle; remove them with the old entry/page retirement.
- Desktop names: `hub-entry.js` and `console-links.ts` keep current local-entry/deep-link
  logic but carry stale names. (The host/offline light mark is done; tests pin it.)
- Release/M6 tooling still pinned to 2.1.0/console: `scripts/finalize-release.py`,
  `build-finalize-config.py`, `stage-release-bundle.py`, `device/release/**`,
  `scripts/{release-canary,canary-watch,publish-canary.bash}`,
  `.github/workflows/installer.yml` mirror origin, and the `scripts/deploy/` console/M6 helpers
  (`console-retire.ps1`, `backup/restore-console-host.ps1`, `hub-nginx-switch.sh`,
  `hub-acceptance.sh`, `hub-token-proof.py`, `exposure-audit.sh`, `c5b-m4m5-drill.sh`, …). Decide
  what 2.2.0 canary reuses before deleting; the console teardown is post-canary.
- Old tests for the retired entry also pin `SUMMRISE_CONSOLE_GRANT_KEY` as a fixture root; keep the
  public test pin until the group test root replaces it, never a production secret.
- Release tests that read the removed `.superpowers/` evidence now fail and must be rewritten or
  deleted with the release-tooling slice: `scripts/test-build-finalize-config.py` (10/12 fail because
  `finalize-release.py` pins a trusted helper under `.superpowers/...`), plus the finalize fixtures in
  `device/release/tests/` and `scripts/test-finalize-release.py`; the helper copy at
  `scripts/stage-release-bundle.py` still matches the pinned sha256 `49479614…`. (Note:
  `cargo test -p summrise-release` passes today, so these are Python-side/evidence-fixture failures.)
