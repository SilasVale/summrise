# Release status

> **2026-12-26 canary release — v2.2.14 (current).** `v2.2.14` is the published release and
> live canary pointer: source `main` `1880701cb7155795e4af8eae15ee64a863bed5de`, annotated tag `v2.2.14`, GitHub release
> `498361205` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.14`, published
> `2026-12-26T11:58:39Z (19:58:39 CST 2026-12-26)`, prerelease, 22 assets, unsigned R1/D2), source-SHA CI run `51937736578`
> (attempt 1, all five jobs success, 10:56:44–11:21:59Z, run completed 11:22:10Z) and installer run `51940696070` (attempt 1, both jobs success, Linux hub/broker/relay and Windows installer 11:23:42–11:56:36Z, 22 assets in the draft release bundle). The mirror `/installers/releases/v2.2.14/canary/`
> is installed and the pointer is `2.2.14` (`a2eb67618c251d40bee779290eac30db09c22d99450f264cd3f0f2375ae674b3`, 605 bytes; previous `99b24d509751a7d4271cc0161dfa70a3bcfc3ba5dbe843a748cf68d8304e6d3f`;
> rollback pointer/mirror **2.2.13**, with 2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
> also retained; `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**). **Read-only desktop AI workbench (operator-approved
> A/B/C desktop design):** the AI 工作台 body is one read-only observation desktop — a 320px
> operations sidebar, a main Run/Browser/Terminal window, an up-to-three-card live strip for other
> running tasks (bounded client-side observe tails), an execution film, a task Dock, 窗口总览,
> follow/pin and honest failure/disconnect/idle states. The workbench renders no pause/resume,
> approve/reject, approval cards, takeover/handback, end, cancel or retry control and no
> screen/mouse/keyboard input (no CUA); `Esc` restores follow, never pauses. The backend Task API,
> approval policy, pause, takeover/handover, handback and end routes remain for API compatibility,
> explicit `ask_tools` policies and rollback; the supported default keeps `ask_tools` empty with
> browser actions allowed. `GET /api/local/tasks` adds additive local summary fields `failures`,
> `last_tool` and `active_call` (task.list/MCP summaries unchanged); observation keeps `firstAtMs`
> for first-line latency; a task-list read older than events no longer regresses activity order or
> the C2 extras. The public landing hero and copy are refreshed to the workbench. **No MCP
> protocol version, tool-profile, group-state/schema or data-layout change, no new dependency and
> no DSH restart**; active fleet tokens are unchanged and none was revoked or rotated.
> **Verification:** `cargo fmt --check`; workspace clippy (`-D warnings`); full 18-crate device suite
> 4209 passed / 0 failed across the 18 workspace crates, summrise-device unit suite 2403 passed / 0 failed (serial, matching CI); `cargo xwin check` for Windows; page `npm run typecheck`,
> `TZ=UTC npm test` (208 files; 4893 passed, 2 expected fail), `npm run build` and `./scripts/build-web.sh --check`; real-browser
> `gate:local` (all 7 legs passed); live verification on the hub and both Windows machines (PASS 20:12:02–20:13:28 CST — hub health/panel/page 2.2.14 with all 27 markers, idle page zh/en, C2 mid/after (failures/last_tool/active_call), diagnostics (discover -32601, exit-7, older page), live workbench page + screenshots; 9VH/84T state.get (health/install/baseline 2.2.14), local page + C2 summary, run-output encoding, and live runs.status follow (early-tail) all ok; live-verification-214.json ok=true); static
> gates `check-monolith-ratchet`, `check-architecture`, `check-activity-contract`, `doc-gate-map`,
> `check-no-console`, `check-brand-assets`, `check-hostless-copy`, `check-run-limits`,
> `scripts/check.sh --fast` and `git diff --check` pass. **Rollout:** hub on 2.2.14 `role: node`,
> oracle forward target `100.85.163.159:32789` → `100.85.163.159:34337`, group `Local` 3/3; 9VH upgraded 2.2.13→2.2.14
> (20:00:45–20:01:28 CST); 84T (20:03:03–20:04:42 CST); both preserve data/ACL, relaunch the desktop (5 processes), serve the 2.2.14
> page and keep `2.2.13` as previous. **Post-release cleanup:** 9VH task-4c718d6e44c83388-a9fb64-1 and 84T task-fe209fc2c119e368-fd6e83-1 paused+completed; running_after=[] on both; no MCP target call after
> cleanup. The pre-2.2.14 hub backup is at `/var/backups/summrise-pre-2.2.14-20261226T115911Z`. **Known limits:** the live strip's latest
> lines come from at most three bounded client-side observe streams (no new backend tail endpoint;
> reconnect starts from fresh frames, no replay); a browser-only task honestly shows
> `等待最新输出`; there is no task-level `failed` state and no retry control; a policy that still
> lists `ask_tools` parks a call until timeout because the workbench has no approval card; remote
> non-main live tails are not fetched; the stage is view-only (no dragging/tiling); the landing
> deploy workflow is a separate manual dispatch not run here (the repo copy and CI landing gate are
> updated; the social card is the earlier render); carried from 2.2.13: decoder code-page heuristic
> with lossy fallback, raw-byte history counts, F3 (upgrade probe vs a running browser profile; the
> rollout stops the browser engine first). **Acceptance unchanged from 2026-12-20:** **accepted
> canary, PARTIAL / WAIVED** (R-3 NOT RUN; waivers in the acceptance report); 2.2.14 is a
> page/observation release, not a new R-1..R-6 round. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.14-release/` (`EVIDENCE.md`, `CLOSEOUT`, `gate-full/`, logs,
> `windows/`, `investigate/`).

> **Prior state (2026-12-25, v2.2.13 AI-call/desktop coordination release; retained as history).** `v2.2.13` is the published release and
> live canary pointer: source `main` `32320d608efe067eb1c7a6ec4b79b5b9c7b0b223`, annotated tag `v2.2.13`, GitHub release
> `496540554` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.13`, published
> `2026-12-24T19:46:21Z (03:46:21 CST 2026-12-25)`, prerelease, 22 assets, unsigned R1/D2), source-SHA CI run `51643461454`
> (attempt 2, all five jobs success) and installer run `51650371113` (attempt 1, both jobs success; 22 assets). The mirror `/installers/releases/v2.2.13/canary/` is installed and the pointer is
> `2.2.13` (`99b24d509751a7d4271cc0161dfa70a3bcfc3ba5dbe843a748cf68d8304e6d3f`, 605 bytes; previous `349f9d66cf862195c6ce00445ffadc21259a4020ce1fd532e39a5a25a719e0da`; rollback
> pointer/mirror **2.2.12**, with 2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained;
> `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**). **AI MCP calls ↔ the desktop app (driven by the
> 2.2.12 live check of recent calls as the desktop client displays them):** captured `runs.exec`
> stdout/stderr is decoded with the active Windows console output code page instead of
> `String::from_utf8_lossy` (CP936 `NP系列` had rendered as `NPϵ��` and PowerShell's CLIXML
> `正在准备首次使用模块。` as replacement characters), shared by the recorded result, history
> previews, replay, `runs.status`/observe and the Run window; a running `runs.exec` is attributed to
> its task at accept time (`task.session` open + `run:<id>`) and its captured output is published to
> the live-run store while it runs, so `observe`/`runs.status` and the desktop Run window follow the
> tail before the call answers (the running note says `命令仍在运行，尚未产生输出。` and that the
> tail updates live); and a modern MCP client's `server/discover` protocol-era probe is answered
> `-32601` with no call/refusal row, so Activity no longer shows `已拒绝 · 不支持的方法` for
> handshake negotiation (ordinary unsupported methods still leave their refused row). **No MCP
> protocol version or tool-profile change, group-state/schema migration, new dependency or DSH
> restart**; active fleet tokens are unchanged and none was revoked or rotated. **Verification:**
> `cargo fmt --check`; workspace clippy (`-D warnings`); full device unit suite
> **2402 passed / 0 failed** (serial, matching CI); `cargo xwin check` for the Windows target; page
> `npm run typecheck`, `TZ=UTC npm test` (**205 files; 4863 passed, 2 expected fail**), `npm run build` and
> `./scripts/build-web.sh --check` exit 0; real-browser `gate:local` all six legs passed; live
> verification on the hub and both Windows machines (`hub discover probe -32601 with 0 new rows, runs.exec exit-7 diagnostics and older Activity page; 9VH/84T CP936 decode + live tail + run session at accept live_ok=True; page 200 rows/older button/60-60 scopes, 0 console errors`); static gates
> `check-monolith-ratchet`, `check-architecture`, `check-activity-contract`, `doc-gate-map`,
> `check-no-console`, `check-brand-assets`, `check-hostless-copy`, `check-run-limits` and
> `git diff --check` pass. **Rollout:** hub on 2.2.13 `role: node`, oracle forward target
> `100.85.163.159:49412` → `100.85.163.159:32789`, group `Local` 3/3; 9VH upgraded
> 2.2.12→2.2.13 (03:47:36–03:49:19 CST); 84T (03:49:31–03:52:54 CST); both preserve data/ACL, relaunch
> desktop (5 processes), serve the 2.2.13 page and keep `2.2.12` as previous. **Post-release
> cleanup:** the device-local cleanup task paused/ended only auto tasks started at/after the rollout
> cutoff (9VH task-4c718d6e44c83388-907894-1 and 84T task-fe209fc2c119e368-2ffef2-1 paused+completed; running_after=[] on both); no MCP target call after cleanup. The pre-2.2.13 hub backup is at
> `/var/backups/summrise-pre-2.2.13-20261224T194640Z`. **Known limits:** the decoder's code-page choice is a per-host heuristic
> (console output code page, else ANSI, else OEM; ASCII/valid UTF-8 pass through) and history byte
> counts remain raw stream lengths rather than decoded lengths; the desktop page does not move the
> rail destination on its own when a task produces a call (windows/tabs follow the task inside
> AI 工作台; browsing another page stays the operator's choice); F3 (upgrade probe versus a running
> browser profile) remains open and the rollout stopped the browser engine first. **Acceptance
> unchanged from 2026-12-20:** **accepted canary, PARTIAL / WAIVED** (R-3 NOT RUN; waivers in the
> acceptance report); 2.2.13 is an AI-call/desktop coordination follow-up, not a new R-1..R-6 round.
> Evidence: `/mnt/build/lanes24/lf-evidence/2.2.13-release/` (`EVIDENCE.md`, `CLOSEOUT`,
> `gate-full/`, logs, `windows/`, `investigate/`).

> **Prior state (2026-12-24, v2.2.12 Activity-diagnostics and token-scope release; retained as history).** `v2.2.12` is the published release and
> live canary pointer: source `main` `d11e9448a30ed4c10da9b9e6ae21782c8d467989`, annotated tag `v2.2.12`, GitHub release
> `495004146` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.12`, published
> `2026-12-23T18:02:45Z (02:02:45 CST 2026-12-24)`, prerelease, 22 assets, unsigned R1/D2), source-SHA CI run `51394587038`
> (attempt 1, all five jobs success; device core 17:28:37–17:45:16Z, Windows lifecycle 17:28:34–17:53:16Z, console web 17:28:33–17:33:36Z) and installer run `51394601863` (attempt 1, all jobs success; Linux hub/broker/relay 17:28:38–17:34:01Z, Windows installer 17:34:05–18:00:19Z; 22 assets). The mirror `/installers/releases/v2.2.12/canary/` is installed and the pointer is
> `2.2.12` (`349f9d66cf862195c6ce00445ffadc21259a4020ce1fd532e39a5a25a719e0da`, 605 bytes; previous `36b4815dd4b734b1f136aa4e56dba657e98637d0cdd16889cd4c0eb95f9f4e64`; rollback
> pointer/mirror **2.2.11**, with 2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained;
> `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**). **Activity diagnostics and token-scope visibility
> (driven by the 2.2.11 call logs and a live page review):** group audit rows now carry additive
> `credential_name` (fleet-token display name, never a secret), `error_kind` (closed words such as
> `executed_failure`, `run_timeout`, `too_many_sessions`, `invalid_params`, `tool_error`), `run_id`
> and `exit_code`; the page reads the wire `refusal` field, so `sent_unacked` and `refused` rows
> show `超时`/`目标不可达`/`tool_not_permitted` instead of a bare label. 群组 · 活动 shows per-row
> duration, token name (when known), failure exit code/run id, and now loads older pages through
> `GET /api/group/audit?limit=200&before_ms=` (strict cursor, exact per-member `has_more`, cap note
> above the list, `加载更早`), while the `任务` bucket is labelled `调用`. Access now shows each
> token's tool count against the current default, lists missing/extra tools and warns on a stale
> mint-time scope with re-mint guidance. New fleet tokens without an explicit list get the
> documented **60 AI tools** excluding the four internal controls (`txn.begin/commit/abort`,
> `browser.cast`), not all 64; existing tokens keep their signed snapshot and stay valid (all five
> active tokens minted before 2.2.12 keep their snapshots; the two used by the current AI clients
> are 57-tool snapshots — missing `task.*` and `browser.click`/`browser.type`, carrying the four
> internal entries — and the other three are 39/52 tools; none was rotated automatically).
> **Post-release (2026-12-24):** all five active fleet tokens were re-minted to the 60-tool default
> with the same names and device scopes; the five pre-2.2.12 snapshots were revoked and the
> `local-dsh-mcp`/`work-dsh-mcp` clients updated (Access shows 5 × 60/60, no stale warnings).
> **No MCP protocol/tool-profile change, group-state/schema migration, new dependency or
> DSH restart.** **Verification:** `cargo fmt --check`; clippy on modified crates (`-D warnings`);
> full device unit suite **2391 passed / 0 failed** (serial, matching CI); page `npm run typecheck`,
> `TZ=UTC npm test` (**205 files / 4862 passed, 2 expected fail**), `npm run build` and `./scripts/build-web.sh --check`
> exit 0; real-browser `gate:local` passed all six legs (`local`, `ai`, `layout`, `access`, `remote`, `en`); static gates `check-monolith-ratchet`
> (Activity/token-scope/query modules split out; caps lowered), `check-architecture`,
> `check-activity-contract`, `doc-gate-map`, `check-no-console`, `check-brand-assets`,
> `check-hostless-copy` and `git diff --check` pass. **Rollout:** hub on 2.2.12 `role: node`, oracle
> forward target `100.85.163.159:52635` → `100.85.163.159:49412`, group `Local` 3/3; 9VH upgraded
> 2.2.11→2.2.12 (02:04:52–02:05:36 CST, quick start; data 1042 files / 292,144,333 B → 292,441,906 B with ACL unchanged, desktop 5, previous 2.2.11, page/panel 2.2.12 with all new markers); 84T (02:07:07–02:08:54 CST, quick start (one state probe at 02:08:40 saw the service restarting; health reported 2.2.12 at 02:08:54); data 2064 files / 3,168,324,621 B → 3,168,651,527 B with ACL unchanged, desktop 5, previous 2.2.11, page/panel 2.2.12 with all new markers); both preserve data/ACL, relaunch
> desktop (5 processes), serve the 2.2.12 page (`data-lf-group-activity-window`,
> `data-lf-token-scope` present) and keep `2.2.11` as previous. **Post-release cleanup:** the
> device-local cleanup task paused/ended only auto tasks started at/after the rollout cutoff
> (ended 9VH task-4c718d6e44c83388-692ab0-1 and 84T task-fe209fc2c119e368-678283-1 after per-task pause; running_after=[] on both; the hub verification auto task task-a2175256635912aa-e8c680-1 was also paused/ended with running_after=[]); no MCP target call after cleanup. The pre-2.2.12 hub backup is at `/var/backups/summrise-pre-2.2.12-20261223T180310Z`.
> **Known limits:** existing live tokens keep their mint-time scope snapshots until re-minted;
> during a mixed-version rollout a 2.2.12 member's `before_ms` Activity cursor is rejected by a
> still-2.2.11 peer, so that peer shows partial/unreachable until it upgrades (calls are unaffected;
> both devices were upgraded before final verification, after which Activity was `partial: false`
> with 3/3 members); `last_used` remains untracked (Activity is searchable by token name); Activity still carries
> group-scope direct-MCP call rows only (group/admin/token-lifecycle events are not in the feed);
> F3 (upgrade probe versus a running browser profile) remains open and the rollout stopped the
> browser engine first. **Acceptance unchanged from 2026-12-20:** **accepted canary, PARTIAL /
> WAIVED** (R-3 NOT RUN; waivers in the acceptance report); 2.2.12 is a diagnostics/visibility
> follow-up, not a new R-1..R-6 round. Evidence: `/mnt/build/lanes24/lf-evidence/2.2.12-release/`
> (`EVIDENCE.md`, `CLOSEOUT`, `gate-full/`, logs, `windows/`, `investigate/`).

> **Prior state (2026-12-22, v2.2.11 session-cap and automatic-task rotation release; retained as history).** `v2.2.11` is the published release and
> live canary pointer: source `main` `4dd82deb15fd79286eff0ae464c5b269e3d47c22`, annotated tag `v2.2.11`, GitHub release
> `492442036` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.11`, published
> `2026-12-22T08:01:05Z (16:01:05 CST 2026-12-22)`, prerelease, 22 assets, unsigned R1/D2), source-SHA CI run `50992982969`
> (attempt 2, all five jobs success; attempt 1 device core failed on the unrelated m5_drill wait-race flake and the rerun passed) and installer run `50992983226` (attempt 2, all jobs success; attempt 1 Windows installer failed the authority gate while source CI was not yet green, and reran after source CI passed;
> 22 assets). The mirror `/installers/releases/v2.2.11/canary/` is installed and the pointer is
> `2.2.11` (`36b4815dd4b734b1f136aa4e56dba657e98637d0cdd16889cd4c0eb95f9f4e64`, 605 bytes; previous `7451b126c8f83da125eef09eef9f962f4d576617e409012440d2e7293d3b50fe`; rollback
> pointer/mirror **2.2.10**, with 2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained;
> `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**). **Session cap and automatic-task rotation:** 2.2.10's
> 84T first rollout attempt showed a task could attribute at most 32 sessions, and a bare
> fleet-token client shared one auto task and had no `task.*` tool to end it, so a probe loop
> filled the task and blocked every bare call (`too_many_sessions`) until idle expiry. 2.2.11
> raises `MAX_TASK_SESSIONS` to **128**; a bare session-creating call (`terminal.create`,
> `browser.open`, `runs.exec`) whose current automatic task is full retires that task as `expired`
> (audit row + `task.expired` event; open browser pages closed; terminals/runs kept) and continues
> in a fresh automatic task, only after the call passes authorization/schema/semantic/audit/approval
> gates. Explicit `_meta.task`, inherited/session, paused/handed-over and in-flight tasks keep
> `too_many_sessions` with the 128-session limit in `data.max` and the message. `task.status`,
> `task.list` summaries and task events carry the additive `session_limit`; the AI-ops sidebar
> shows `Sessions N/128`, warns from 80% (103) with origin-specific guidance, and at the cap shows
> a full notice with an end entry on the local page. **No MCP protocol/tool-profile change or
> data-layout migration; no new dependencies; no DSH restart.** **Verification:** `cargo fmt --check`;
> clippy on the modified crates (`-D warnings`); full device unit suite **2386 passed / 0 failed**;
> page `npm run typecheck`, `TZ=UTC npm test` (**205 files / 4857 passed, 2 expected fail**), `npm run build` and
> `./scripts/build-web.sh --check` exit 0; real-browser `gate:local` passed all six legs (`local`, `ai`, `layout`, `access`, `remote`, `en`); static gates
> `check-monolith-ratchet`, `check-architecture`, `check-activity-contract`, `doc-gate-map`,
> `check-no-console`, `check-brand-assets`, `check-hostless-copy` and `git diff --check` pass.
> **Rollout:** hub on 2.2.11 `role: node`, oracle forward target `100.85.163.159:33734` →
> `100.85.163.159:52635`, group `Local` 3/3; 9VH upgraded 2.2.10→2.2.11 (16:02:15–16:04:35 CST, Setup start response lost while the service restarted and state.get showed 2.2.11, recovery pass verified; data 1042 files / 292,067,486 B → 292,117,825 B with ACL unchanged, desktop 5, previous 2.2.10); 84T
> (16:05:15–16:08:16 CST, quick register-then-poll with one diag probe timing out during the restart; data 1849 files / 2,890,789,557 B → 2,890,850,692 B with ACL unchanged, desktop 5, previous 2.2.10); both preserve data/ACL, relaunch desktop (5 processes), serve the 2.2.11
> page (`data-lf-session-quota` present) and keep `2.2.10` as previous. **Post-release cleanup:**
> device-local `LeadCleanup211` paused/ended only auto tasks started at/after the rollout cutoff
> (ended 9VH task-4c718d6e44c83388-3d9a39-1 and 84T task-fe209fc2c119e368-23e46d-1 after per-task pause; running_after=[] on both); `/api/local/tasks` shows no running task left; no MCP target call after
> cleanup. The pre-2.2.11 hub backup is at `/var/backups/summrise-pre-2.2.11-20261222T080127Z`. **Known limits:** closed sessions still
> count toward a task's quota (rotation is the automatic way out for bare auto tasks; explicit
> tasks end and begin anew); rotation refuses while a call is in flight on the full automatic task;
> F3 (upgrade probe vs a running browser profile) remains open (rollout stopped the browser engine
> first). **Acceptance unchanged from 2026-12-20:** **accepted canary, PARTIAL / WAIVED** (R-3 NOT
> RUN; waivers in the acceptance report); 2.2.11 is a task/session-cap follow-up, not a new
> R-1..R-6 round. Evidence: `/mnt/build/lanes24/lf-evidence/2.2.11-release/` (`EVIDENCE.md`,
> `CLOSEOUT`, `gate-full/`, logs, `windows/`, `investigate/`).
> **Prior state (2026-12-22, v2.2.10 call-state label follow-up; retained as history).** `v2.2.10` is the published release and
> live canary pointer: source `main` `45834bde7e512c769e88a6e5f2f1baa802e2a190`, annotated tag `v2.2.10`, GitHub release
> `492187535` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.10`, published
> `2026-12-22T03:09:56Z (11:09:56 CST 2026-12-22)`, prerelease, 22 assets, unsigned R1/D2), source-SHA CI run `50955631099`
> (attempt 1, all five jobs success) and installer run `50955641660` (attempt 1, Linux hub/broker/relay 02:37:24–02:42:28Z, Windows installer 02:42:31–03:07:55Z;
> 22 assets). The mirror `/installers/releases/v2.2.10/canary/` is installed and the pointer is
> `2.2.10` (`7451b126c8f83da125eef09eef9f962f4d576617e409012440d2e7293d3b50fe`, 605 bytes; previous `3c24ba97933bf0d5a723c747dd60de67b76ea14e2b1a352a4a0c15d57926ae41`; rollback pointer/mirror
> **2.2.9**, with 2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained; `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**).
> **Call-state label fix (found by a read-only 84T MCP query):** the AI-ops cards showed `Denied`
> for `runs.exec` commands that actually ran and exited nonzero. 84T task
> `task-fe209fc2c119e368-ec3303-2` had 18 `runs.exec` calls (13 completed, 5 failed with
> `exit_code: 1`, `error_kind: executed_failure`) plus 5 `runs.get`; `/api/local/approvals` had
> `pending: []` and `recent: []` — no approval was requested, denied, expired or cancelled. The
> task snapshot recorded the failed calls as `failed`/`executed_failure`, but the live event for a
> failed call is still named `call.denied` with `reason: executed_failure`, and the page mapped
> every `call.denied` to `Denied`. The reducer now maps the closed failure reasons
> `executed_failure`, `arguments`, `internal` and `timeout` to `failed` (setting `rawState:
> "failed"` and `errorKind`), matching the snapshot; `aiCallState` applies the same mapping.
> Approval/policy denials (`approval_denied`, `approval_expired`, …) keep `Denied`; pause/end/
> handover refusals keep `Refused`. **No protocol or backend change:** no MCP protocol, API,
> group-state, schema or data-layout change from 2.2.9; page-only (model, tests, embedded bundle),
> no new dependencies, no DSH restart. **Verification:** `npm run typecheck` exit 0; `TZ=UTC npm
> test` **205 files / 4851 passed, 2 expected fail**, exit 0; `npm run build` and
> `./scripts/build-web.sh --check` exit 0; `gate:local` all six legs PASS; `check-no-console`,
> `check-brand-assets`, `doc-gate-map` pass. **Known limit unchanged:** a running `runs.exec` has
> no observation frame until the run finishes (2.2.9's honest running-tail note). **Rollout:** hub
> on 2.2.10 `role: node`, oracle forward target `100.85.163.159:38750` → `100.85.163.159:33734`,
> group `Local` 3/3; 9VH upgraded 2.2.9→2.2.10 (11:12:05 CST; data 1042 files / 291,992,539 B → 292,039,942 B; desktop 5; tasks SummriseRepair:Ready); 84T (2.2.9→2.2.10 at 12:08:58 CST after the first attempt was blocked by the shared auto task's 32-session cap (recovered by idle expiry with no operator click, then read-only state.get polling); data 1849 files / 2,889,518,666 B → 2,890,199,306 B; desktop 5; previous 2.2.9);
> both preserve data/ACL, relaunch desktop (5 processes) and serve the 2.2.10 page build.
> **Post-release cleanup:** only auto tasks started at/after the rollout cutoff were paused/ended
> through the device-local operator routes (`LeadCleanup210`; ended 9VH task-4c718d6e44c83388-bbe0f0-2 and 84T task-fe209fc2c119e368-ed9028-1 after per-task pause, running_after=[] on both; no MCP target call after cleanup);
> `/api/local/tasks` shows no running task left. The pre-2.2.10 hub backup is at `/var/backups/summrise-pre-2.2.10-20261222T031012Z`
> (pre-2.2.9/2.2.8/2.2.7/2.2.6 backups also retained). **Acceptance unchanged from 2026-12-20:**
> **accepted canary, PARTIAL / WAIVED** (R-3 NOT RUN; S5.2/R-5/R-1 waivers; topology residual);
> 2.2.10 is a call-state label bug-fix release, not a new R-1..R-6 round. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.10-release/` (`EVIDENCE.md`, `CLOSEOUT`, `gate-full/`, logs,
> `windows/`, `investigate/`); 84T Denied analysis:
> `/mnt/build/lanes24/lf-evidence/84t-mcp-investigation-20261222/FINDINGS.md`.
> **Prior state (2026-12-22, v2.2.9 page follow-up; retained as history).** `v2.2.9` is the published release and live
> canary pointer: source `main` `8c22f4a1986de242c692c75a2a4fa65748350dae`, annotated tag `v2.2.9`, GitHub release
> `492052839` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.9`, published
> `2026-12-22T00:27:06Z (08:27:06 CST 2026-12-22)`, prerelease, 22 assets, unsigned R1/D2), source-SHA CI run `50929256894`
> (attempt 1, all five jobs success) and installer run `50929697003` (attempt 1, success; Linux hub 23:54:21–00:00:58Z, Windows installer 00:01:00–00:23:55Z;
> 22 assets). The mirror `/installers/releases/v2.2.9/canary/` is installed and the pointer is
> `2.2.9` (`3c24ba97933bf0d5a723c747dd60de67b76ea14e2b1a352a4a0c15d57926ae41`, 602 bytes; previous `90877d632143b09771954f8bbb07d59ab123f9bf029f7bdc04e0c2dd2973e04a`; rollback pointer/mirror
> **2.2.8**, with 2.2.7/2.2.6/2.2.5/2.2.4 also retained; `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**).
> **Page follow-up (operator-reported on the live 84T page):** a completed `runs.exec` call was
> shown twice in the task Run strip (a call-only tab plus its run tab — 28 tabs for 15 calls) and
> the selected call-only tab was blank; the page now keeps the finished call's `run_id` and the
> task session's `call` trace (including across task reads), so the call, its run session and its
> observed frame form one `运行 #N` tab. Tabs are compact numbered labels that wrap, the selected
> tab stays in view, and a running call shows its command with an honest "output appears when the
> run finishes" note instead of `$ —` / `等待第一帧…`; the footer states Runs keeps metadata only
> while the tail on this page is read-only observation. **AI-ops order:** a flat (no-plan) call
> feed lists newest first and follows the top; scrolling down pauses following and a new call
> does not yank the reader back until the top is reached again. Planned steps keep plan order and
> list unplanned calls newest-first. **No protocol or backend change:** no MCP protocol, API,
> group-state, schema or data-layout change from 2.2.8; page-only, no new dependencies, no DSH
> restart. **Verification:** `npm run typecheck` exit 0; `TZ=UTC npm test` **205 files / 4850
> passed, 2 expected fail**, exit 0; `npm run build` and `./scripts/build-web.sh --check` exit 0;
> `gate:local` all six legs PASS (layout carries 15 runs attributed only by `run_id` + session
> `call`, checking one compact tab per run, `运行 #15` selected and visible, no horizontal tab
> overflow; the AI leg checks newest-first order and top-follow through manual scroll and
> 1600/1200/760/390 layouts); `check-no-console` / `check-brand-assets` pass. **Known limit:** a
> running `runs.exec` has no observation frame until the run finishes (the device attaches the
> run session/frame at finish); the page now says so instead of promising a frame. **Rollout:**
> hub on 2.2.9 `role: node`, oracle forward target `100.85.163.159:36752` → `100.85.163.159:38750`,
> group `Local` 3/3, `verify-hostless-origin` ok; 9VH upgraded 2.2.8→2.2.9 (08:29:20 CST; data 1042 files / 291,902,614 B → 291,949,112 B),
> 84T (08:32:03 CST; data 1626 files / 2,859,139,697 B → 2,859,201,804 B); both preserve data/ACL, relaunch desktop (5 processes) and serve the
> 2.2.9 page build (`data-lf-task-run-tabs` present; page 11,043,304 chars; `/api/panel` 2.2.9;
> the running-call copy is in the committed bundle and covered by the Run window tests).
> **Post-release cleanup:**
> the release token's verification calls left auto tasks; the device-local scheduled task
> (`LeadCleanup229`) paused/ended them through the local operator routes and resumed
> (9VH task-4c718d6e44c83388-b7e1b9-1 and 84T task-fe209fc2c119e368-ec3303-1 ended completed after per-task pause; running_after=[]; no MCP call after cleanup); `/api/local/tasks` shows no running task left. The hub backup before 2.2.9 is
> at `/var/backups/summrise-pre-2.2.9-20261222T002724Z` (pre-2.2.8/2.2.7/2.2.6 backups also retained). **Acceptance:** unchanged from
> 2026-12-20 — **accepted canary, PARTIAL / WAIVED** (R-3 NOT RUN; S5.2/R-5/R-1 waivers; topology
> residual); 2.2.9 is a page bug-fix follow-up, not a new R-1..R-6 round. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.9-release/` (`EVIDENCE.md`, `CLOSEOUT`, `gate-full/`, logs,
> `windows/`, `investigate/`). Everything below is retained history unless dated later.
> **Prior state (2026-12-22, v2.2.8; retained as history).** `v2.2.8` is the published release and live
> canary pointer: source `main` `39af0f04ab38e32b9a618ef8edc60c4af549480c` (page-design completion `2c9b694a` plus the
> doc-gate fix `39af0f04`), annotated tag `v2.2.8`, GitHub release `491713691`
> (`https://github.com/SilasVale/summrise/releases/tag/v2.2.8`, published `2026-12-21T19:26:55Z (03:26:55 CST 2026-12-22)`,
> prerelease, 22 assets, unsigned R1/D2), source-SHA CI run `50865856013` (attempt 2, all five jobs success; attempt 1 failed one Windows timing test and the rerun passed)
> and installer run `50865882654` (attempt 2, success; Linux attempt 1, Windows rerun after source CI was green; 22 assets). The mirror
> `/installers/releases/v2.2.8/canary/` is installed and the pointer is `2.2.8`
> (`90877d632143b09771954f8bbb07d59ab123f9bf029f7bdc04e0c2dd2973e04a`, 602 bytes; previous `69beeb40e1aaaa3c1164edd6fe34fe2c51af1d4db19194291761deb3dc148e7a`; rollback
> pointer/mirror **2.2.7**, with 2.2.6/2.2.5/2.2.4 also retained; `verify-release`
> **67 PASS / 0 FAIL, VERDICT=PASS**). **Page-design completion:** the operator directed finishing the
> approved 2026-12-21 page design in one pass and releasing it. The pages the navigation
> redesign had only reused were rebuilt: **本机 · 工具** (real catalogue with count and
> core/full source, plugin inspect/logs, editable memory through `memory.append/update/delete`
> with confirmation and real re-reads), **本机 · 机器** (four real status cards, update check
> with the 5 s settle rule, confirmed restart, host facts with data dir and page URL, network &
> reachability, recent operations + bounded read-only log, process kill, 40px phone targets),
> **群组 · 总览/机器/活动** (new read-only pages: stats, member table, pending change, group info,
> recent activity; invite link only from raw code+hints; co-sign/recovery; filters/search/date
> groups/unreachable notice/explainer; audit counts 6/5/0/1 from real-shape rows), **接入与策略**
> (page-mode status strip, 2×2 endpoints with copy-all, clients + install token, policy +
> approvals, group tokens; header refresh), and the **本机工具抽屉** (own chrome, ARIA tabs,
> focus trap/Escape/return, handed-over terminal). The independent audit's P0 items were fixed
> except the shared workbench/topbar contrast debt (audit P1-6, retained residual); P1-1/2/3/4/5/7/8/9
> were fixed; the design record, PRODUCT, status, README index and AGENTS were updated.
> **No protocol or backend change:** no MCP protocol, API, group-state, schema or data-layout
> change from 2.2.7; no new dependencies; no DSH restart needed. **Known residuals recorded:**
> `/api/group/audit` currently carries group-scope direct-MCP call rows (plus refusals), so
> 群组/接入 activity buckets can be empty; memory dates depend on the device record shape;
> invite links require raw code+hints; update probe failure and "no source" cannot always be
> distinguished (the page says 已检查/未知, never a fake "已是最新"); group RTT is not exposed;
> drawer `runsCount` is unwired; Files/Runs window chrome stays English; shared workbench/topbar
> contrast debt remains. **Rollout:** hub on 2.2.8 `role: node`, oracle forward target
> `100.85.163.159:36193` → `100.85.163.159:36752`, group `Local` 3/3, `verify-hostless-origin`
> ok; 9VH upgraded 2.2.7→2.2.8 at 03:28:58 CST (data 1042 files / 291,858,692 B (before 291,816,323 B)), 84T at
> 03:31:45 CST (data 1626 files / 2,858,855,522 B (before 2,858,799,296 B)); both `versions\2.2.8`, `previous=2.2.7`, data/ACL
> preserved, desktop 5 processes, helpers registered, serving the 2.2.8 page build (`data-lf-machine-update`,
> `data-lf-group-overview`, `data-lf-access-strip` present). **Post-release cleanup:** the release
> token's verification calls left auto tasks on both devices; a device-local scheduled task
> (`LeadCleanup228`) called the local operator pause/end routes, and both tasks were ended
> (9VH task-4c718d6e44c83388-9e85ef-2 and 84T task-fe209fc2c119e368-b7cc7e-2 ended completed after per-task pause; tasks_after has only completed records and no running task); `/api/local/tasks` showed no running task left. The hub backup before 2.2.8
> is at `/var/backups/summrise-pre-2.2.8-20261221T192712Z`; pre-2.2.7/2.2.6 backups are retained. **Acceptance:** unchanged from
> 2026-12-20 — **accepted canary, PARTIAL / WAIVED** (R-3 NOT RUN; S5.2/R-5/R-1 waivers; topology
> residual); 2.2.8 is the page-design completion release, not a new R-1..R-6 round. Evidence:
> `/mnt/build/lanes24/lf-evidence/page-design-optimization-20261222/` (`EVIDENCE.md`, `AUDIT.md`,
> `gate-full/`) and `/mnt/build/lanes24/lf-evidence/2.2.8-release/` (`EVIDENCE.md`, `CLOSEOUT`,
> logs, `windows/`, `investigate/`). Everything below is retained history unless dated later.

> **Prior state (2026-12-21, v2.2.7; retained as history).** `v2.2.7` was the published release and live
> canary pointer: source `main` `0d148a2e436df0d9a67883bb8db48a34af1a10fa` (the task-selection fix
> `24a61cce` plus the 2.2.6 docs closeout), annotated tag `v2.2.7`, GitHub release `490839804`
> (`https://github.com/SilasVale/summrise/releases/tag/v2.2.7`, published `2026-12-21T07:35:38Z`,
> prerelease, 22 assets, unsigned R1/D2), source-SHA CI run `50746120206` (all five jobs success,
> attempt 1; console web with `gate:local` finished 14:57 CST, Windows lifecycle 15:13 CST) and
> installer run `50747029030` (success, attempt 1; Linux job 14:56–15:03 CST, Windows job
> 15:03–15:26 CST). The mirror `/installers/releases/v2.2.7/canary/` is installed and the pointer
> is `2.2.7` (`69beeb40e1aaaa3c1164edd6fe34fe2c51af1f4db19194291761deb3dc148e7a`, 602 bytes;
> previous `8ae2b997…`; rollback pointer/mirror **2.2.6**, with 2.2.5 and 2.2.4 also retained;
> `verify-release` **67 PASS / 0 FAIL**). **Fix (AI-ops task selection):** a newly started task
> now takes over an auto-selected running task, so a second AI client's task is followed instead
> of staying on the release/automation auto task; an explicit task-picker choice is pinned
> (`summrise.local.task.pin`) and kept while it runs. Carries the 9 local-page bug-sweep fixes,
> the P0 follow fix and the P1 free window resize from 2.2.6. **No MCP protocol, API, group-state
> or data-layout change** from 2.2.6; no DSH restart was needed. **F3 remains open** (upgrades ran
> with no browser engine). **Rollout:** vm2 hub 2.2.7 `role: node` (oracle forward target
> `100.85.163.159:38844` → `36193`); group `Local` 3/3; 9VH upgraded 2.2.6→2.2.7 at 15:37–15:38 CST
> (data 1042 files/291,402,608 B), 84T at 15:39–15:40 CST (1930 files/2,803,777,007 B); both
> `versions\2.2.7`, `previous=2.2.6`, helpers registered, desktop 5 processes in session 2, tasks
> baseline, serving the selection-fix page build (contains `summrise.local.task.pin`).
> **Acceptance:** unchanged from 19:20 CST — **accepted canary, PARTIAL / WAIVED**, not a full
> R-1..R-6 PASS; R-3 NOT RUN; S5.2/R-5/R-1 waivers; topology residual; 2.2.7 is a targeted
> bug-fix follow-up, not a new acceptance round. **Post-release note (16:06 CST):** the release
> token's verification calls left auto tasks on 84T (`task-…-ebe1a9-1`, 15:40:25) and 9VH
> (`task-…-5eb6a7-1`, 15:37:52); both were ended via the local operator pause/end routes at
> 16:06 CST (84T `completed`, 9VH `completed`, no running task left). 84T's operator Terminal
> task had last called 14:39:34 and already idle-expired 15:10:42; the 15:40 upgrade restart
> cleared it, and `work-dsh-mcp` made no call after that. Future rollouts must end their
> release-caused auto tasks after verification (or verify post-restart through a device-local
> callback); the release token does not expose `task.*`. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.7-release/EVIDENCE.md`; diagnosis/fix evidence
> `/mnt/build/lanes24/lf-evidence/task-selection-fix-20261221/EVIDENCE.md`. Everything below is
> retained history unless dated later.

> **Prior state (2026-12-21, v2.2.6; retained as history).** `v2.2.6` is the published release and live
> canary pointer: source `main` `5bdee32adcdbecd4ce84d2345b80e2189ed3b6bc`, annotated tag `v2.2.6`,
> GitHub release `490777679` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.6`, published
> `2026-12-21T06:25:57Z`, prerelease, 22 assets, unsigned R1/D2), source-SHA CI run `50737844829`
> (all five jobs success, attempt 1: device core/app/launcher/mesh/release, console web with the
> real-browser `gate:local`, desktop electron, landing, Windows lifecycle) and installer run
> `50737844805` (success, attempt 1; Linux and Windows jobs; 22 assets). The mirror
> `/installers/releases/v2.2.6/canary/` is installed and the pointer is `2.2.6`
> (`8ae2b99727c786140b7b3e5567bac19c9f650fa39399c87fb523113712167f8d`, 602 bytes; previous
> `c18ab34d…`; rollback pointer/mirror **2.2.5**, with 2.2.4 and 2.2.3 also retained;
> `verify-release` **67 PASS / 0 FAIL**). **Fixes (9, local page only):** AI-ops follow no longer
> pauses on a stale bottom-scroll event after a task switch and call burst; resized/dragged windows
> re-clamp into a shrinking stage (viewport resize, breakpoint, ops collapse); the observation
> caption no longer overlaps the first terminal line; long task titles and unbroken URL/token text
> no longer overflow the topbar or sidebar; the stage and Dock fit narrow viewports; task/account
> menus anchor below the topbar and the `更多页面` menu no longer inherits the left rail's 44 px
> width; the AI-ops `收起` control now collapses to a slim strip with an `展开` toggle. **No MCP
> protocol, API, group-state or data-layout change** from 2.2.5; no DSH restart was needed (the
> existing DSH session's `host.facts` succeeds after the hub switch). **F3 remains open** (the 2.2.6
> upgrades ran with no browser engine). **Post-rollout follow-up (fixed on `main` in `24a61cce`,
> not in 2.2.6):** with two AI clients active (the release automation's `local-dsh-mcp` token and
> the operator's `work-dsh-mcp`), the page could keep an auto-selected running task when the
> second AI's task started — 84T showed the 8-call `runs.exec: Run powershell.exe` automation
> task while the operator's AI was driving `terminal.list`/terminal calls in a newer task.
> `24a61cce` follows a newly started task over an auto-selected running task and pins an explicit
> task-picker choice; it shipped in 2.2.7. **Rollout:** vm2 hub 2.2.6 `role: node` (oracle forward
> target `100.85.163.159:59679` → `38844`); group `Local` 3/3; 9VH upgraded 2.2.5→2.2.6 on
> 2026-12-21 at 14:27–14:28 CST (data 1042 files/291,336,201 B), 84T at 14:29–14:30 CST (1926
> files/2,740,716,986 B); both `versions\2.2.6`, `previous=2.2.5`, helpers registered, desktop 5
> processes in session 2, tasks baseline, and each serves the 10,725,750-byte page containing the
> new `rail-menu`/`ops-collapsed` build. **Acceptance:** unchanged from 19:20 CST — **accepted as
> canary, PARTIAL / WAIVED**, not a full R-1..R-6 PASS; R-3 NOT RUN; S5.2/R-5/R-1 waivers;
> topology residual; 2.2.6 is a targeted bug-fix follow-up, not a new acceptance round. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.6-release/EVIDENCE.md`; bug reproductions and before/after
> screenshots `/mnt/build/lanes24/lf-evidence/bug-sweep-20261221/EVIDENCE.md`. Everything below is
> retained history unless dated later.

> **Prior state (2026-12-20, v2.2.5; retained as history).** `v2.2.5` is the published release and live
> canary pointer: source `main` `f91b2778fde0bbec8e042f06254912da5b6db2bb`, annotated tag `v2.2.5`,
> GitHub release `490045951` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.5`, published
> `2026-12-20T13:40:55Z`, prerelease, 22 assets, unsigned R1/D2), source-SHA CI run `50625896164`
> (all five jobs success, attempt 1; full device **2384 passed / 0 failed**; monolith-ratchet ok;
> Windows lifecycle 5 passed/5 ignored then SCM/installer-seed/one-time-token/unkeyed steps) and
> installer run `50627996086` (success, attempt 1; 22 assets). The mirror
> `/installers/releases/v2.2.5/canary/` is installed and the pointer is `2.2.5`
> (`c18ab34d4d1e9f755dae405c10f6480478e7dbb3b3b01591efb644a4445014aa`, 602 bytes; rollback
> pointer/mirror **2.2.4**, with 2.2.3 also retained; `verify-release` **67 PASS / 0 FAIL**).
> **F4 fixed:** a standard MCP `tools/list` (no `arguments.device`) on a multi-machine fleet
> token now lists the gateway's own catalogue when its device is in scope, else the first
> in-scope machine's; `tools/call` still requires `device`, now advertised as an `enum` of
> in-scope ids. Source `51f1eff7`/`1a1224a2`/`f91b2778`; `caller.rs` production lines 2374 (cap
> 2380). On the live DSH token (31 allowlisted core tools; 38 is the unfiltered core profile), raw
> MCP and DSH's own `@modelcontextprotocol/client` 2.2.0 both list the 31 tools with the
> three-machine enum; the DSH restart completed 21:57:18 CST (PID 679654) and the new session
> reaches the tools (`host.facts` on vm2 and 84T). **F3 remains open** (upgrade
> probe vs running `chrome-headless-shell.exe`); the 2.2.5 upgrades ran first-try with no browser
> engine running. **Rollout:** vm2 hub 2.2.5 `role: node` (oracle forward target
> `100.85.163.159:49699` → `59679`); group `Local` 3/3; 9VH upgraded 21:44:10 CST (PID 16616),
> 84T 21:46:40 CST (PID 37648); both `versions\2.2.5`, `previous=2.2.4`, data preserved (9VH 1042
> files/291,239,042 B; 84T 1921 files/2,708,001,915 B), desktop 5 processes in session 2, tasks
> baseline. **Cleanup:** 9VH 60 old version dirs (keep 2.2.3/2.2.4), 3 legacy firewall rules; 84T
> 31 old version dirs (keep 2.2.3/2.2.4), `E:\SummriseBroker`; pre-2.2.4 hub backup — then the
> pre-2.2.5 hub backup was removed after success; 2.2.4/2.2.3 hub binaries, mirrors and tags
> remain. **Acceptance:** unchanged from 19:20 CST — **accepted as canary, PARTIAL / WAIVED**,
> not a full R-1..R-6 PASS; R-3 NOT RUN; S5.2/R-5/R-1 waivers; topology residual; 2.2.5 is a
> targeted F4 follow-up, not a new acceptance round. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.5-release/EVIDENCE.md` (`f4-tools-list.json`,
> `dsh-sdk-probe.json`, `windows/`, `verify-release.json`). Everything below is retained history
> unless dated later.

> **Prior state (2026-12-20, v2.2.4; retained as history).** `v2.2.4` is the published release and live
> canary pointer: source `main` `956f05fda716157348da00d598a7d202fe8b846f`, annotated tag `v2.2.4`,
> GitHub release `489899366` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.4`, published
> `2026-12-20T10:20Z`, prerelease, 22 assets, unsigned R1/D2), source-SHA CI run `50605961290`
> (all five jobs success, attempt 1; full device **2384 passed / 0 failed**; Windows lifecycle
> 5 passed/5 ignored then SCM/installer-seed/one-time-token/unkeyed steps) and installer run
> `50608250229` (success; Windows install/uninstall/stage-verify; draft 22 assets). The mirror
> `/installers/releases/v2.2.4/canary/` is installed and the pointer is `2.2.4`
> (`c3dbe56114c93c14061c1ebc9d0de43de3e488f4ae1c0c8418d7dd086b1456b4`, 602 bytes; rollback
> pointer/mirror is **2.2.3**; `verify-release` 67 PASS / 0 FAIL). **Fixes:** F1 — group/direct
> call deadline unit mismatch (relative budget compared as absolute Unix ms; every group
> `runs.exec` failed and approval-gated calls were refused) fixed in `c73f1aa6` and verified on
> the real 84T gate; F2 — approval/Windows-lifecycle timing flakes hardened test-only in
> `956f05fd`. **F3 (new, open follow-up, pre-existing):** Setup's upgrade probe cannot copy
> `data\chrome-profile\run-<device-pid>\…\Cookies` while the device's browser engine
> (`chrome-headless-shell.exe`) runs (`os error 32`); `current.txt` is left untouched. The real
> 2.2.4 upgrades were completed with the documented workaround (close pages, stop the browser
> engine, Setup `/S`, relaunch the Electron desktop). **Rollout:** vm2 hub 2.2.4 `role: node`
> (F1 fix, backup `/var/backups/summrise-pre-2.2.4-20261220T102033Z`); oracle forward target moved
> to `100.85.163.159:49699`; group `Local` 3/3 online; 9VH upgraded 18:45:26 CST (PID 20744) and
> 84T 18:46:06 CST (PID 19468), both `versions\2.2.4`, data preserved, ACLs intact, desktop
> relaunched in session 2. **Topology:** 84T's local broker is retired (Step B moved the broker to
> vm2); vm2 broker 8443/relay 8444 and the oracle STUN forwarders remain required (attempt A
> rolled back; **S5.8 not met**), accepted as residual. **Acceptance:** operator sign-off
> 2026-12-20 19:20 CST — **accepted as canary, PARTIAL / WAIVED, not a full R-1..R-6 PASS**:
> proven items PASS (real 2.2.4 gate 38 tools/files/terminal/runs, 43 s long run, joined page,
> hostless anchors equal `da217748…`, rollback checks clean, approval card, real upgrades);
> **R-3 NOT RUN**; S5.2 real pilot and R-5 scale/cold/load **WAIVED**; R-1 native visual/serial
> **WAIVED**; F3 known issue for follow-up; lossy option-b / 2.2.3-only rollback accepted.
> Acceptance token revoked; Lead* tasks/temp files cleaned; the vm2 DSH PID 1222 cached old MCP
> tool names and a `dsh-final-restart` was scheduled at closeout. Evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.4-release/EVIDENCE.md`,
> `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`. Everything below is retained
> history unless dated later.

> **Prior state (2026-12-19, after the operator-directed `v2.2.1` canary release and its deployment to vm2 and the Windows canary devices; retained as history):** the release source is `main` commit `339c84de72b96672b225f8681e265ea492c5650a` (tag `v2.2.1`; the docs closeout commit follows on `main`); GitHub release `489217009` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.1`) was published `2026-12-19T16:09:35Z` as a prerelease (22 assets, unsigned R1/D2; installer run `50503721956`); the mirror and canary pointer were advanced to 2.2.1 (D3; `e4d354a015039ffaeb121c8293436c68d993af538d3a352f6102db990f65b049`, `602` bytes; previous 2.2.0 pointer `0f4b9231…`, 602 bytes; the 2.2.0 mirror/assets remain for rollback); source-SHA CI run `50501261985` and the installer lane are the release gates; the vm2 hub/broker/relay run 2.2.1 in legacy host mode (`https://console.saisi.online/health` reports `status: ok`, `version: 2.2.1`, `role: hub`, `scope: hub`, `devices: 5`; hub state 2.2.0→2.2.1) and 9VH/84T were updated to 2.2.1 (9VH applied 2.2.0→2.2.1 at 2026-12-19T16:11:10Z (baseline sha256 000714b7…, pid 13552); 84T applied at 2026-12-19T16:24:55Z (baseline sha256 000714b7…, pid 25056) after its first probe failed on the locked chrome-profile and the profile was moved aside before a restart; work.saisi.online HTTP 200); the hostless migration/cutover (R-2/S5) was **not** executed; acceptance remains **PARTIAL / NOT RELEASABLE** (`R-1`…`R-6` NOT RUN; the canary publication did not re-verify any acceptance row); functional final code is `211a5973`, candidate HEAD `d4eef5d6` (clippy-clean lint-only; local full gate 2717 passed / 0 failed / 1 ignored, not rerun after `d4eef5d6`); `v2.2.0` (`b4bf79e1`, release `487308970`) remains in history. This page replaces the 1,500-line 2.1.0/M6
> release manual that lived here; the old manual (and `RELEASE-FINALIZE.md`, the release notes and
> the M6 deploy runbooks) is in git history only and must not be run as the 2.2.0 procedure.

## Where the release stands

| Stream | State |
|---|---|
| **2.2.7 canary** (tag `v2.2.7` = `0d148a2e436df0d9a67883bb8db48a34af1a10fa`) | **Published 2026-12-21 and current (prerelease, unsigned R1/D2); pointer, hub and both Windows canary devices updated.** Release `490839804`; source CI `50746120206`, installer run `50747029030`; 22 assets; pointer `69beeb40…`; rollback 2.2.6; task-selection fix `24a61cce`. |
| **2.2.6 canary** (tag `v2.2.6` = `5bdee32adcdbecd4ce84d2345b80e2189ed3b6bc`) | **Prior release; rollback target for 2.2.7 (published 2026-12-21; superseded by 2.2.7 at 15:35 CST on 2026-12-21).** Release `490777679`; source CI `50737844829`, installer run `50737844805`; 22 assets; pointer `8ae2b997…`; rollback 2.2.5; 9 local-page fixes. |
| **2.2.5 canary** (tag `v2.2.5` = `f91b2778fde0bbec8e042f06254912da5b6db2bb`) | **Older rollback retained alongside 2.2.6 (published 2026-12-20; superseded by 2.2.6 at 14:25 CST, then by 2.2.7 at 15:35 CST on 2026-12-21).** Release `490045951`; source CI `50625896164`, installer run `50627996086`; 22 assets; pointer `2.2.5` (`c18ab34d…`, 602 bytes; rollback `2.2.4`; `2.2.3` also retained; `verify-release` 67 PASS / 0 FAIL); **F4 fixed** (standard MCP multi-machine `tools/list` default + in-scope `device` enum; live DSH token lists 31 allowlisted core tools through DSH's own SDK client); hub 2.2.5 `role: node`, group 3/3; 9VH `21:44:10`/84T `21:46:40` CST first-try Setup exit 0 with `versions\2.2.5`, `previous=2.2.4`, data preserved, desktop 5 processes session 2; F3 open; 84T broker retired, vm2 broker/relay + oracle STUN residual. Acceptance unchanged from 19:20 CST: **PARTIAL / WAIVED, not full R-1..R-6 PASS** (`acceptance-20261220/REPORT.md`). |
| **2.2.4 canary** (tag `v2.2.4` = `956f05fda716157348da00d598a7d202fe8b846f`) | **Older rollback retained alongside 2.2.5 (published 2026-12-20; superseded by 2.2.5 at 21:41 CST, then by 2.2.6 at 14:25 CST on 2026-12-21).** Release `489899366`; source CI `50605961290`, installer run `50608250229`; 22 assets; pointer `2.2.4` (`c3dbe561…`, 602 bytes; rollback 2.2.3; `verify-release` 67 PASS / 0 FAIL); hub 2.2.4 `role: node`, group 3/3; 9VH/84T Setup exit 0 with `versions\2.2.4`, `<install>\data` and ACLs preserved (F3 workaround documented); F1 fixed/verified, F2 hardened, F3 open follow-up; 84T broker retired, vm2 broker/relay + oracle STUN residual. **Accepted as canary 2026-12-20 19:20 CST — PARTIAL / WAIVED, not full R-1..R-6 PASS** (`acceptance-20261220/REPORT.md`). |
| **2.2.3 canary** (tag `v2.2.3` = `8bb34136d5f189155583e4e939caf4c4f32615b8`) | **Prior release; older rollback retained alongside 2.2.4 (published 2026-12-20; superseded by 2.2.4 at 18:20 CST, then 2.2.5 at 21:41 CST).** Release `489790859`; source CI `50590405864`, installer run `50592567070`; 22 assets; pointer `2.2.3` (`3134f4cb…`, 602 bytes; rollback 2.2.1; `verify-release` 67 PASS / 0 FAIL); vm2 hub 2.2.3 `role: node`, group 3/3; 9VH/84T Setup exit 0 with `<install>\data`, fresh user-readable pointer files, data ACL SYSTEM/Administrators, 84T broker relocated to `E:\SummriseBroker` and legacy root removed. Acceptance remains **PARTIAL / NOT RELEASABLE** (`R-1`..`R-6` NOT RUN). |
| **2.2.2 canary** (tag `v2.2.2` = `7c19c391`) | **Withdrawn and deleted 2026-12-20.** Published earlier on 2026-12-20 (`489729152`, 22 assets, installer `50582571702`; vm2/9VH upgraded), then a real 9VH Setup upgrade exposed the pointer-ACL regression: `icacls /T` + `/inheritance:r` left the two `ProgramData\SummriseHelper` pointer files with empty protected DACLs, unreadable even by SYSTEM. GitHub release and tag deleted at `07:17Z`, mirror removed; superseded by 2.2.3. Evidence kept at `/mnt/build/lanes24/lf-evidence/2.2.2-release/` and in git history. |
| **2.1.0 canary draft** (`486080015`, tag `v2.1.0`) | **Deleted 2026-12-18.** The unpublished draft and its tag were removed after the operator approved cleanup; the old evidence is obsolete. Do not publish, finalize or deploy 2.1.0. |
| **2.2.0 canary** | **Published 2026-12-18 (prerelease, unsigned R1/D2); canary execution wrapped up ~14:40 CST.** Tag `v2.2.0` = `b4bf79e1`; GitHub release `487308970`; **22 assets** staged/verified byte-for-byte, unsigned by D2; mirror + update pointer advanced to 2.2.0 (D3) and verified. The vm2 hub was migrated to the 2.2.0 group host (CPH rows excluded via the D1/A allowlist), and 9VH/84T were upgraded, joined to group `Local`, and proven with a remote-MCP call on 84T (`/mnt/build/lanes24/lf-evidence/2.2.0-acceptance/`). The full acceptance checklist is **not signed off**; the open items, 2 s-budget defect, new O8 (local page anti-framing/CSP/no-store headers missing), workarounds and closeout probes are in `docs/design/2026-12-17-local-first-status.md` §2.2.2 and `2.2.0-acceptance/canary-closeout.md`. At the close of the 2.2.0 canary, `main` was ahead of the tag only by the mirror-pointer origin-cap fix (`MAX_ORIGIN_BODY_BYTES = 512 MiB`), its regression test, the publication/canary record and the closeout docs; the canary pointer was later advanced to 2.2.1 (D3, 2026-12-19) and the 2.2.0 mirror/assets remain for rollback. |
| **2.2.1 canary** (tag `v2.2.1` = `339c84de`; release commit; docs closeout follows on `main`) | **Published 2026-12-19 under explicit operator instruction (full release including pointer and devices; prerelease, unsigned R1/D2).** Source release commit `339c84de72b96672b225f8681e265ea492c5650a` (pushed to `main`); annotated tag `v2.2.1` moved to that SHA; GitHub release `489217009` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.1`, `2026-12-19T16:09:35Z`), installer run `50503721956`; **22 assets** staged/verified byte-for-byte; mirror `/installers/releases/v2.2.1/canary/` populated and canary pointer advanced to 2.2.1 (D3; `e4d354a015039ffaeb121c8293436c68d993af538d3a352f6102db990f65b049`, `602` bytes; previous 2.2.0 pointer `0f4b9231…`, 602 bytes); the 2.2.0 mirror/assets remain for rollback. **Scope:** 152 commits since `v2.2.0` — the hostless-group base merged at `5ef77ce9` (Slices 1–5 + M1–M8/O8/O9/O10; migration/cutover **not executed**) and the final UI/MCP direction (Task API, 38 core / 22 full-only / 4 internal tools, approvals, observation, pause/takeover/handback/end, Option D Chinese AI-operations page), plus CI/test fixes `472d781d`, `f6e2566e`, `1ebaf47a`, `d5324061`, `042cbb7e`, `339c84de` on top of functional final code `211a5973` and docs closeout `4256da66`. **Verification:** source-SHA CI run `50501261985` and the installer lane are the release gates; the local full gate at candidate HEAD `d4eef5d6` was 2717 passed / 0 failed / 1 ignored and was not rerun after it. **Deployment:** vm2 hub/broker/relay upgraded to 2.2.1 in legacy host mode (`https://console.saisi.online/health` reports `status: ok`, `version: 2.2.1`, `role: hub`, `scope: hub`, `devices: 5`; legacy group host endpoint serving, member presence `online:false` after 2.2.1 (see residuals); hub state 2.2.0→2.2.1); Windows canary devices 9VH and 84T updated from 2.2.0 to 2.2.1 (9VH applied 2.2.0→2.2.1 at 2026-12-19T16:11:10Z (baseline sha256 000714b7…, pid 13552); 84T applied at 2026-12-19T16:24:55Z (baseline sha256 000714b7…, pid 25056) after its first probe failed on the locked chrome-profile and the profile was moved aside before a restart; work.saisi.online HTTP 200). **Acceptance remains PARTIAL / NOT RELEASABLE** (`R-1`…`R-6` NOT RUN; hostless M1–M8/S5 and 2.2.0-era canary acceptance remain release/flag-day gates). See the 2.2.1 canary record below. |
| **2.0.50** | Rollback window retained in the mirror and previous-version checks; the public update pointer now targets 2.2.5; the 2.2.4 and 2.2.3 mirrors/assets/tags remain as rollback (2.2.4 is the immediate rollback; 2.2.1 and earlier/2.2.2 assets were removed by the 2026-12-20 minimal-keep cleanup; history above). |

### 2.2.7 canary record (2026-12-21)

- **Release:** source `main` `0d148a2e436df0d9a67883bb8db48a34af1a10fa` (tag `v2.2.7`, containing
  the selection fix `24a61cce` and the 2.2.6 docs closeout `0d148a2e`); release `490839804`
  published `2026-12-21T07:35:38Z` (15:35:38 CST; prerelease, unsigned R1/D2, 22 assets); source CI
  `50746120206` all five jobs success, attempt 1 (created 14:50 CST; console web 14:57 CST;
  device core 15:12 CST; Windows lifecycle 15:13:59 CST); installer run `50747029030` success,
  attempt 1 (Linux 15:03:22 CST; Windows 15:26:18 CST; artifact `17415989374`, 436,346,640 B).
  The earlier CI run on `24a61cce` (`50745857265`) was cancelled by the docs-closeout push's
  concurrency; the tagged commit is `0d148a2e` with the successful run above.
- **Fix:** AI-ops task auto-follow (`24a61cce`): a newly started active task takes over an
  auto-selected running task; an explicit task-picker pick is pinned in `summrise.local.task.pin`
  and kept while it runs, then a fresh task takes over. Found after the 2.2.6 rollout: on 84T the
  page showed the release automation's 8-call `runs.exec: Run powershell.exe` auto task
  (`local-dsh-mcp`, started 14:30:47 CST) instead of the operator's newer `work-dsh-mcp`
  `terminal.list` task (started 14:31:09 CST). Diagnosis and before/after task reads:
  `/mnt/build/lanes24/lf-evidence/task-selection-fix-20261221/EVIDENCE.md`. Tests: 4 files / 94
  passed targeted; full page suite 196 files / 4696 passed / 2 expected fail; `gate:local` PASS
  local/ai/access/remote/en; `scripts/build-web.sh --check` exit 0.
- **Candidate/mirror/pointer/verify:** direct release downloads were not used; the installer
  artifact `SummriseRelease-2.2.7-canary` id `17415989374` (436,346,640 B) was downloaded,
  extracted and all 22 files verified against `SHA256SUMS` and the draft's GitHub sha256 digests
  (`artifact-verified.log`, 22/22; `artifact-download.log`), then `finalize-steps.sh` ran
  (`finalize.log`): `CANDIDATE_OK 22 assets (8 roles; signatures verified); pointer untouched`;
  mirror installed 22 files under `/var/lib/summrise/releases/v2.2.7/canary/` (2.2.6/2.2.5/2.2.4
  leaves retained); pointer `8ae2b997…` → `69beeb40…`; `verify-release` **67 PASS / 0 FAIL,
  VERDICT=PASS** (mirror, pointer, 2.2.6 rollback assets, git tag, origin).
- **Hub deploy (vm2):** hub binary SHA `70ff67e3…` (62,934,904 B) staged to
  `/opt/summrise-hub/summrise-device-2.2.7`; backup `/var/backups/summrise-pre-2.2.7-20261221T073606Z`
  retained; drop-in `70-group-host-2.2.7.conf`; health `2.2.7`, `role: node`, active; oracle
  forward target `100.85.163.159:38844` → **`36193`**; fleet 3/3 online (`hub-stage.log`,
  `hub-switch.log`, `hub-health-after-227.json`, `fleet-after-227.json`). Rollback: run
  `/opt/summrise-hub/summrise-device-2.2.6` with `70-group-host-2.2.6.conf.before-2.2.7` (old
  oracle target `38844`).
- **Windows rollout:** `rollout227.py`; Setup SHA `a8bba66c…` matched on both; first `/S` attempt
  each, no browser engine running; 9VH 15:37–15:38 CST (data 1042 files/291,402,608 B), 84T
  15:39–15:40 CST (1930 files/2,803,777,007 B); both current 2.2.7, previous 2.2.6, helper
  registered, desktop 5 processes in session 2, tasks baseline (`windows/*-227.json`,
  `windows/rollout227-report.json`, `rollout.log`). Both serve the selection-fix page build
  (`post-rollout-page-and-facts.json`: HTTP 200, 10,726,118-char content, `rail-menu`,
  `ops-collapsed` and `summrise.local.task.pin` present; update current 2.2.7 / previous 2.2.6);
  MCP `host.facts` on 84T returns `2.2.7` after the switch; no DSH restart was required.
- **Post-release follow-up (16:05–16:10 CST):** seeing 84T's page on the release automation's
  `runs.exec` task again, queried 84T's journal/tasks/clients and the work-DSH host. The only 84T
  task at 15:49 was ours (`task-fe209fc2c119e368-ebe1a9-1`, 7 calls = 5 `runs.exec` + 2
  `host.facts`, 15:40:25–15:41:52), and the only 9VH task was ours
  (`task-4c718d6e44c83388-5eb6a7-1`, 15:37:52). The operator's `work-dsh-mcp` Terminal task
  (`task-…-1f427d-2`) had last called 14:39:34 and idle-expired at 15:10:42; `work-dsh-mcp` had
  no calls after 14:39:34 and is not connected; no recent work-DSH session made a Summrise tool
  call after that. The 15:40 upgrade restart cleared old in-memory tasks. Both release tasks were
  paused and ended by the local operator routes at 16:06:12 (84T) / 16:06:16 (9VH), both
  `completed`; `/api/local/tasks` then showed no running task (84T `task-…-ebe1a9-1` completed;
  9VH `task-…-5eb6a7-1` completed). Evidence: `investigate2/` (journal/task/client snapshots,
  `cleanup-result-84t.json`, `cleanup-result-9vh.json`, `84t-after-cleanup-desktop.png`, receiver
  log). **Rule for future releases:** do not leave release-token MCP tasks on canary devices —
  either end auto tasks after verification via the local operator pause/end routes while the
  page is paused, or perform post-restart checks through a device-local callback so no
  release MCP task is created; the release token's tool set has no `task.*` tools.
- **Evidence:** `/mnt/build/lanes24/lf-evidence/2.2.7-release/` (release, CI, artifact/draft,
  mirror/pointer, verify, hub, rollout logs/JSON, post-release `investigate2/`),
  `/mnt/build/lanes24/lf-evidence/task-selection-fix-20261221/` (diagnosis, fix logs, gate),
  `/mnt/build/lanes24/lf-evidence/2.2.6-release/EVIDENCE.md` (carried-over page fixes).

### 2.2.6 canary record (2026-12-21)

- **Release:** source `main` `5bdee32adcdbecd4ce84d2345b80e2189ed3b6bc` (tag `v2.2.6`); release
  `490777679` published `2026-12-21T06:25:57Z` (14:25:57 CST; prerelease, unsigned R1/D2, 22
  assets); source CI `50737844829` all five jobs success, attempt 1 (console web, including the
  real-browser `gate:local`, finished 13:50 CST; Windows lifecycle 14:03 CST; overall 14:08 CST);
  installer run `50737844805` success, attempt 1 (Linux job 13:52 CST; Windows job 14:12 CST).
- **Fixes:** 9 local-page bugs from the post-2.2.5 bug sweep, commit `5bdee32a` and its parent
  fixes: (1) AI-ops follow race on stale bottom scroll events (narrow layouts); (2) resized/dragged
  window re-clamp on stage shrink; (3) observation caption overlap; (4) long task titles and
  unbroken URL/token text overflow; (5) narrow stage/Dock fit; (6) task/account popover anchoring;
  (7) `更多页面` rail-menu class collision (44 px menu); (8) account menu covering the topbar;
  (9) dead AI-ops `收起` control now collapses/expands. Unit tests: DWorkbench 22, localDesign 9;
  gate-local AI leg adds caption, collapse, re-clamp, popover, follow-burst, long-title and narrow
  fit assertions; full jsdom suite 196 files / 4694 passed / 2 expected fail.
- **Asset transfer fallback:** direct GitHub release asset downloads stalled on three files
  (`summrise-device`, `summrise-helper`, `summrise-hub`). Fetched installer workflow artifact
  `SummriseRelease-2.2.6-canary` id `17412905514` (436,319,358 B), extracted its `release-bundle/`,
  verified all 22 files against `SHA256SUMS` and the draft's GitHub sha256 digests, populated
  `draft/` and reran `finalize-steps.sh` (its download step then verified 22/22 without
  re-downloading).
- **Candidate/mirror/pointer/verify:** `candidate-check` `CANDIDATE_OK 22 assets (8 roles;
  signatures verified); pointer untouched`; mirror installed 22 files under
  `/var/lib/summrise/releases/v2.2.6/canary/` (2.2.5/2.2.4/2.2.3 leaves retained);
  pointer `c18ab34d…` → `8ae2b997…`; `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**
  (mirror, pointer, 2.2.5 rollback assets, git tag, origin). `logs`: `candidate-check.json`,
  `mirror-pointer-*.json`, `verify-release.json`, `finalize.log`, `artifact-verified.log`.
- **Hub deploy (vm2):** staged hub binary SHA `441986cb…` (62,934,904 B) to
  `/opt/summrise-hub/summrise-device-2.2.6`; backup `/var/backups/summrise-pre-2.2.6-20261221T062620Z`
  (retained); drop-in `70-group-host-2.2.6.conf`; hub health `2.2.6`, `role: node`, active;
  oracle forward target `100.85.163.159:59679` → `38844`; fleet 3/3 online (`hub-switch.log`,
  `hub-stage.log`, `hub-health-after-226.json`, `fleet-after-226.json`). Rollback: run
  `/opt/summrise-hub/summrise-device-2.2.5` with `70-group-host-2.2.5.conf.before-2.2.6`.
- **Windows rollout:** `rollout226.py`; Setup SHA `a7953a69…` matched on both; first `/S` attempt
  each, no browser engine running; 9VH 14:27–14:28 CST, 84T 14:29–14:30 CST; both current 2.2.6,
  previous 2.2.5, helper registered, desktop 5 processes (session 2), data preserved
  (`windows/*-226.json`, `rollout226-report.json`). Both serve the 10,725,750-byte page with
  `rail-menu`/`ops-collapsed` (`post-rollout-page-and-facts.json`); MCP `host.facts` succeeds on
  both after the switch (`post-rollout-mcp.json`); no DSH restart was required.
- **Post-rollout selection follow-up:** on 84T the page showed the release automation's auto task
  (`local-dsh-mcp`, `runs.exec: Run powershell.exe`, 8 calls, started 14:30:47 CST) instead of the
  operator's newer work-DSH AI task (`work-dsh-mcp`, `terminal.list: List terminals`, started
  14:31:09 CST). Both clients were connected with concurrent running auto tasks; the page's
  auto-follow only switched when the selected task was not active. Fixed on `main` in `24a61cce`
  (follow a newly started task over an auto-selected running task; persist and respect an explicit
  task-picker pin), with model/UI/localRoutes tests and `gate:local` PASS; not in 2.2.6.
- **Evidence:** `/mnt/build/lanes24/lf-evidence/2.2.6-release/` (release, CI, draft, mirror/pointer,
  verify, hub, rollout logs/JSON), `/mnt/build/lanes24/lf-evidence/bug-sweep-20261221/EVIDENCE.md`
  (bug reproductions, before/after screenshots, full gate and npm test logs).

### 2.2.5 canary record (2026-12-20)

- **Release:** source `f91b2778fde0bbec8e042f06254912da5b6db2bb` (tag `v2.2.5`); release
  `490045951` published `2026-12-20T13:40:55Z` (prerelease, unsigned R1/D2, 22 assets); source CI
  `50625896164` (all 5 jobs, attempt 1; full device 2384 passed/0 failed; monolith-ratchet ok;
  Windows lifecycle 5 passed/5 ignored then SCM/installer-seed/one-time-token/unkeyed); installer
  run `50627996086` (success attempt 1; Windows job `13:00:48Z`–`13:25:54Z`, fresh
  install/seeded legacy/pointer SDDL/port/silent uninstall, 22 assets staged/verified). The
  GitHub release CDN stalled on the large assets, so the 22 files were taken from the workflow
  artifact `SummriseRelease-2.2.5-canary` (`17368027261`, 436,309,847 B) and verified against
  `SHA256SUMS` and each draft asset's GitHub digest; release body was corrected after live
  verification to state the real DSH-token count (31 allowlisted core tools; 38 unfiltered).
- **F4:** `/mcp/all` multi-machine `tools/list` without `params.arguments.device` now returns the
  gateway's own catalogue when its device is in scope, else the first in-scope machine's
  (`tools/call` still requires `device`); the advertised `device` schema enumerates the in-scope
  ids. Source `51f1eff7`, `1a1224a2`, `f91b2778`; `caller.rs` production lines 2374 (cap 2380).
  Tests: `fleet_tools_list_default_and_selector_for_multi_device_tokens` (default first-in-scope,
  explicit selector, ambiguous call, local preference, enum, single-machine optional schema).
  Live verification: `f4-tools-list.json` (no-params and empty-params `tools/list` = 31 tools;
  each explicit selector = same 31; `host.facts` call ok) and `dsh-sdk-probe.json`
  (`@modelcontextprotocol/client` 2.2.0 from DSH lists the same 31 tools with the 3-machine enum).
- **Mirror/pointer:** `/installers/releases/v2.2.5/canary/` installed keeping 2.2.4/2.2.3;
  pointer `c3dbe561…` → `c18ab34d…`; `verify-release` **67 PASS / 0 FAIL** (rollback 2.2.4 assets,
  pointer, tag); evidence `/mnt/build/lanes24/lf-evidence/2.2.5-release/`.
- **Hub:** `hub-stage.sh` backup `/var/backups/summrise-pre-2.2.5-20261220T134120Z` (removed after
  success; 2.2.4/2.2.3 binaries and 2.2.4 drop-in backup retained); `hub-switch.sh` installed only
  `70-group-host-2.2.5.conf`, restarted to 2.2.5 `role: node`, moved oracle target 49699 → 59679,
  fleet 3/3; rollback on failure scripted.
- **Windows:** `rollout225.py`; Setup SHA `00a1eb70…` matched on both; both upgrades were
  first-try `Setup /S` with no `chrome-headless-shell.exe` running (F3 remains open for the
  running-browser case), task result 0; 9VH 21:44:10 CST (PID 16616), 84T 21:46:40 CST (PID
  37648); data 9VH 1042 files/291,239,042 B, 84T 1921 files/2,708,001,915 B; desktop 5 processes
  session 2; tasks baseline; `Lead*` tasks/Setup files removed; evidence
  `2.2.5-release/windows/`.
- **Cleanup:** pre-release old version dirs (keep 2.2.3/2.2.4), 9VH legacy firewall rules, 84T
  `E:\SummriseBroker`, pre-2.2.4 hub backup; after success the pre-2.2.5 hub backup and artifact
  archive were removed; 2.2.4/2.2.3 rollback assets kept.
- **DSH:** the `dsh-final-restart-225` timer fired at 21:57:17–21:57:18 CST (new PID 679654;
  `dsh-restart-225.log`); the new session connected the `summrise` MCP server and `host.facts`
  succeeded for vm2 and 84T. The SDK probe remains the pre-restart proof that the client path
  succeeds.
- **Docs CI:** the docs push run `50633729514` failed on the pre-existing random-genesis flake
  `group::hostless::tests::mint_scoped_to_fresh_member_is_order_independent` (the random group id
  could put `member_add.id` too low to find adversarial token ids); the test now searches member
  keys for an upper-half add id and token ids (20/20 local passes) and the follow-up CI re-runs it.

### 2.2.4 canary record (2026-12-20)

- **Release:** source `956f05fda716157348da00d598a7d202fe8b846f` (tag `v2.2.4`); release
  `489899366` published `2026-12-20T10:20Z` (prerelease, unsigned R1/D2, 22 assets); source CI
  `50605961290` (all 5 jobs, attempt 1; full device 2384 passed/0 failed; Windows lifecycle 5
  passed/5 ignored in 196.74 s then SCM/installer-seed/one-time-token/unkeyed; new
  `direct_call_control_deadline_is_absolute_unix_ms` passes); installer run `50608250229`
  (success attempt 1; Windows job 17:39:52–18:06 CST; fresh install/seeded legacy/pointer
  SDDL/port/silent uninstall); 22 assets verified against `SHA256SUMS` and the draft's digests.
- **Mirror/pointer:** `/installers/releases/v2.2.4/canary/` installed keeping 2.2.3; pointer
  `3134f4cb…` → `c3dbe561…`; `verify-release` **67 PASS / 0 FAIL** (rollback 2.2.3 assets,
  pointer, tag); evidence `/mnt/build/lanes24/lf-evidence/2.2.4-release/`.
- **Hub:** `hub-stage.sh` backup `/var/backups/summrise-pre-2.2.4-20261220T102033Z` (27 MB);
  `hub-switch.sh` installed only `70-group-host-2.2.4.conf`, restarted to 2.2.4 `role: node`,
  moved the oracle target 42718 → 49699, fleet 3/3; rollback on failure was scripted.
- **Windows:** first Setup attempts failed on F3 (above); with the browser engine stopped both
  `Setup /S` runs exited 0 (downloads from published mirror, SHA `5b2fc08d…` matched); data
  counts 9VH 1043 files/290,277,776 B, 84T 1861 files/2,697,815,227 B; ACLs preserved; desktop
  restarted; evidence `acceptance-20261220/R-1-windows/`.
- **Acceptance:** `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`; real 84T gate
  PASS on 2.2.4 (38 tools, real windows, files/terminal/runs, 2 screenshots, token revoked);
  43 s real run 44.26 s; joined page; anchors equal `da217748…`; rollback checks clean
  (lossy option b, `hostless_ops_applied` 11→12 after token revoke, minted_lost 0); approval card
  shown; **operator sign-off 19:20 CST: accepted as canary PARTIAL / WAIVED** (S5.2 pilot and
  R-5 scale waived, R-1 visual/serial waived, R-3 NOT RUN, F3 known issue, topology/rollback
  residuals accepted). Token `3782d817…` revoked; Lead* tasks/temp removed; DSH restart
  scheduled at closeout.

### 2.2.3 canary record (2026-12-20)

- **Release:** source `8bb34136d5f189155583e4e939caf4c4f32615b8` (tag `v2.2.3`); release
  `489790859` published `2026-12-20T07:16:39Z` (prerelease, unsigned R1/D2, 22 assets); source CI
  `50590405864` all five jobs success (14:42:28 CST); installer run `50592567070` success at
  15:14:59 CST (`installer-run-logs/`), including fresh install with seeded legacy marker,
  same-root reinstall, silent uninstall retention, and the new pointer-file assertions. The
  assembled artifact matched all 22 GitHub asset sizes/digests before publication
  (`verify-manifest-2.2.3.json`). Candidate check: 22 assets / 8 roles signed; mirror + pointer
  verified; `verify-release.json` 67 PASS / 0 FAIL; hostless origin `role: node`, 2.2.3, 3/3
  online. Evidence: `/mnt/build/lanes24/lf-evidence/2.2.3-release/`.
- **2.2.2 withdrawal:** 2.2.2 was published and rolled to vm2/9VH before a real Setup upgrade on
  9VH exposed empty protected DACLs on `C:\ProgramData\SummriseHelper\device.port` and
  `helper.token` (the directory-pinning `icacls` had been applied with `/T`; inherited ACEs were
  stripped from the leaf files and never recreated). The manual ACL repair on 9VH restored
  `SYSTEM:F`/`Administrators:F`/`Users:RX`, the 2.2.3 installer pins the directory only and
  deletes stale per-boot pointer files after `StopRuntime` so the restarted device creates fresh
  inheriting files, and CI asserts the pointer SDDL contains `BUILTIN\Users` and the port matches.
  Release `489729152` and tag `v2.2.2` were deleted at 07:17Z, the mirror moved out and removed;
  evidence is under `2.2.2-release/`.
- **Hub:** staging `/opt/summrise-hub/summrise-device-2.2.3` (hub binary SHA `0572565c…`, same
  bytes as the 2.2.2 hub build), drop-in `70-group-host-2.2.3.conf`, backup
  `/var/backups/summrise-pre-2.2.3-20261220T065015Z`; health `2.2.3` `role: node`; group `Local`
  3/3 online; `/mcp/all` 38 tools with a device-scoped fleet token (the temporary
  `lead-222-release` token was revoked at closeout; 6 pre-existing tokens remain). Oracle
  forwarder target updated to `100.85.163.159:58456` and STUN binding/forward lines confirmed
  (06:50Z/07:18Z/07:24Z in `/home/ubuntu/mesh_forward.log`).
- **9VH:** Setup `/S` exit 0 at 15:18:48 CST (PID 13572); `C:\Program Files\Summrise\data`
  with existing migration marker (782 files / 256,125,527 bytes; legacy absent); pointer files
  recreated readable (`BUILTIN\Users:(I)(RX)`, `device.port=18080`, token 64), data ACL
  SYSTEM/Administrators; page English default; desktop/helper on the new install.
- **84T:** Setup `/S` exit 0 at 15:24:13 CST (PID 14764); migration from `C:\ProgramData\Summrise`
  to `E:\Program Files\Summrise\data` (1,666 files / 2,674,514,116 bytes); legacy root preserved
  by the installer because `C:\ProgramData\Summrise\broker` existed; broker moved to
  `E:\SummriseBroker` (same exe/key hashes, dir ACL SYSTEM/Administrators, task
  `SummriseLocalBroker` boot/SYSTEM updated, pid 6748, listening 9443); legacy root and duplicate
  `data\broker` removed; pointer fresh/readable, port 18080, data ACL SYSTEM/Administrators; group
  3/3 held. A stale 4-day-old test script (`T1124870_v423\cr_race_acs.ps1`, pid 6996) running from
  the legacy workspace blocked its removal and was stopped before deleting the root.
- **Cleanup:** nginx `console.saisi.online` now static-artifacts-only (backup
  `cleanup/console-saisi.conf.before`; pointer 200, `/` and `/health` 404, 2.2.3 and 2.2.1 setup
  leaves 200, 2.2.2 leaf 404); cloudflared `console`/`mcp` ingress removed (backup
  `cleanup/cloudflared-config.yml.before`; tunnel healthy, `zss-dsh`/`home-dsh` return Cloudflare
  Access 302, mcp 404); vm2 `summrise-broker.service` stopped/disabled (8443 closed, relay 8444
  kept; group 3/3 confirmed after); 84T `SummriseHostlessCutover`/`SummriseRestart84T` tasks and
  `SummriseHostlessCutover`, `Summrise-hold`, `SummriseRetire`, `SummriseHelperFixture`, and our
  `LeadRollout*` tasks/scripts/temp setup files removed; 9VH `LeadRollout222*`/`LeadRollout223*`
  and old drill/test/hostless-cutover tasks removed (remaining: `SummriseAgent`,
  `SummriseConsole`, `SummriseRepair`); all temporary MCP tasks/tabs ended; evidence
  `cleanup/`, `windows/`.
- **Residuals / not done:** old vm2 DSH PID 1222 caches pre-cutover MCP tool names — operator
  restart needed; 84T broker on `E:\SummriseBroker` and the oracle UDP forwarder remain canary
  topology; 9VH legacy `SummriseAgent`/`SummriseConsole` tasks and 84T's `SummriseBridge` work
  tunnel are untouched; interactive uninstall dialogs and the `--install-service` rollback path
  were not exercised on a real Windows desktop; `R-1`..`R-6` remain NOT RUN.

### 2.2.0 canary record (2026-12-18)

- **Release and pointer:** published release `487308970` (prerelease, 22 assets; evidence
  `/mnt/build/lanes24/lf-evidence/2.2.0-release/`); pointer/mirror verified; R1 unsigned exception
  (D2) and D3 pointer advance executed and recorded there. The mirror probe exposed a real
  `mirror-pointer.py` bug: `origin_get` read only 8 MiB, so hashing the ~37 MiB device leaf
  failed a correct mirror; fixed to a 512 MiB bound with regression test
  `test_origin_reads_device_leaf_larger_than_old_8mib_prefix`; full
  `python3 scripts/deploy/test-python-tools.py` = 51 tests OK.
- **84T install:** Setup first failed because `C:\ProgramData\Summrise\workspace\scp_mr17` was
  readable only by SYSTEM; granting `BUILTIN\Administrators:(R)` let Setup finish (exit 0). 84T runs
  on **port 18080** (canary override from default 18090); desktop is 2.2.0.0.
- **Join and remote proof:** vm2 hub (admin) + 9VH + 84T joined group `Local`; hub `/api/group/status`
  reported `online:3 total:3`; a hub `/mcp/all` call on 84T ran `cmd /c hostname` and returned
  `DESKTOP-84T3LIN` (evidence `2.2.0-acceptance/84t-remote-proof.json` and `work-mcp-fix.md`).
- **Canary-only reachability workaround:** 84T↔vm2 is DERP-only (600–800 ms RTT), so the 2 s
  READ/HEARTBEAT budgets timed out. A local Windows broker on 84T (`C:\ProgramData\Summrise\broker`,
  pin `fe8fbed7…`, scheduled task `SummriseLocalBroker`) now serves the group; the hub's mesh
  candidate is published through a temporary STUN/UDP forwarder on oracle
  (`100.79.21.110:3479` → `100.79.21.110:45000` → hub UDP port). 84T local status reads then
  returned `reachable:true, online:3` in 1.4–1.9 s (7/8 reads; one cold read still hit 2 s) and 9VH
  in 1.4–2.0 s. This is a canary workaround, **not** a 2.2.0 feature; details/caveats are in the
  status document and `2.2.0-acceptance/84t-local-broker-oracle-path.md`.
- **work.saisi.online MCP:** the work box profile pointed at dead `127.0.0.1:7736`; `bridge.ps1`
  (backup `bridge.ps1.bak-20261218-work-mcp`) now also runs
  `-R 127.0.0.1:18080:127.0.0.1:18080`, work's `cordis.patch.yml` points at
  `http://127.0.0.1:18080/mcp/all` with the dedicated `work-dsh-mcp` fleet token (57 tools,
  `allow_destructive`, id `8ab7f27a…`), legacy CF headers removed, work pm2 `dsh` restarted.
  Verified from work: `tools/list` HTTP 200 (114 tool entries, includes `host.facts`); public
  `https://work.saisi.online/` 200. `bridge.ps1` SHA256 changed `43906a68…` → `6efaa5e7…`
  (`2.2.0-acceptance/work-mcp-fix.md`).
- **Closeout (2026-12-18 ~14:40 CST):** canary execution was wrapped up at operator request before
  starting the hostless (decentralized) group design. Hub group status online 3/3; closeout probes
  recorded 84T status 5 reads (2 cold/timeout false at 2.0–2.1 s, 3 true 1.5–1.8 s), 9VH 4/5 true,
  84T remote `runs.exec hostname` 200/228 ms `DESKTOP-84T3LIN`, transient MCP `503 unavailable`
  that succeeds on retry, and `/api/local/mcp` 403 without Origin / 200 initialize+tools/list with
  same-origin headers. **New finding O8:** the local page `GET /` carries no `X-Frame-Options`, CSP
  `frame-ancestors 'none'` or `Cache-Control: no-store`. Local DSH `ssh-ws` profile was moved to
  `http://127.0.0.1:7737/mcp/all` with `local-dsh-mcp` (backup beside the config; running 18081
  session needs reload/restart). Frozen lock ended after push; `v2.2.0` remains `b4bf79e1`.
  Evidence: `2.2.0-acceptance/canary-closeout.md`.
- **Open defects/follow-ups (2.2.1 candidates):** 2 s `READ_BUDGET`/`HEARTBEAT_BUDGET` (and 4 s
  join) are too tight over DERP and locally caused the intermittent page/desktop "host unreachable"
  state; `last_version` stays `2.0.50` for upgraded 9VH/84T; the desktop launched before join kept
  first-run onboarding until restarted in the RDP session; the oracle forwarder's hub UDP port
  target must be updated after a hub restart; 84T Setup ACL/port change; the canary topology
  (84T local broker + oracle STUN/proxy) is temporary; **O8** local page missing anti-framing/CSP/
  no-store headers; **O9/O10** from the MCP call-log review: local page's 1 Hz denied
  `terminal.read` poll loop (5,234 `txn_required` denies; 36 MB audit) and remote-MCP latency/502
  timeout mismatch (hub `mcp.aggregate` p50 4.0 s, p95 15.1 s; 43 s run vs 31 s gateway 502) —
  see `2.2.0-acceptance/mcp-call-log-review.md`. Acceptance rows not yet run/signed off are listed
  in the status document §3.
  Next architecture direction chosen by the operator: fully hostless/decentralized group, starting
  with design + independent review (not a host migration).

### 2.2.1 canary record (2026-12-19)

- **Release and pointer:** published release `489217009` (`https://github.com/SilasVale/summrise/releases/tag/v2.2.1`) at
  `2026-12-19T16:09:35Z` as a prerelease under the operator's explicit instruction for the full
  release including pointer and devices; source release commit `339c84de72b96672b225f8681e265ea492c5650a` (pushed to `main`) with
  annotated tag `v2.2.1` moved to that SHA; installer workflow run `50503721956`; **22
  assets** staged and verified byte-for-byte (`/mnt/build/lanes24/lf-evidence/2.2.1-release/`);
  R1 unsigned exception (D2) accepted (Ed25519 artifact sidecars and a signed release document, no
  Authenticode signature; Windows may show "Unknown publisher"). The mirror
  `/installers/releases/v2.2.1/canary/` was populated and the canary update pointer advanced from
  2.2.0 (`0f4b9231f17500f42c0958156d6909fc9f7a59f6d02c72bf2c9b6f444fd7dd22`, 602 bytes) to 2.2.1
  (D3; `e4d354a015039ffaeb121c8293436c68d993af538d3a352f6102db990f65b049`, `602` bytes); the 2.2.0 mirror and assets remain
  for rollback.
- **Scope and CI history:** 152 commits since `v2.2.0` — the hostless-group base merged to `main`
  at `5ef77ce9` (Slices 1–5 + M1–M8/O8/O9/O10), the final UI/MCP direction (Task API; 64-tool
  registry with 38 core / 22 full-only / 4 internal tools; approvals; observation;
  pause/takeover/handback/end; Option D Chinese AI-operations page), and CI/test fixes `472d781d`,
  `f6e2566e`, `1ebaf47a`, `042cbb7e`, `339c84de` after functional final code `211a5973` and docs
  closeout `4256da66`. CI history on 2026-12-19: run `50490039609` (`4256da66`) failed on 6
  POSIX-shell operator tests and 3 observe parallel races on Windows plus 3 Linux
  browser/terminal/observe flakes; `472d781d` made device suites single-threaded and gated the 6
  POSIX operator tests `#[cfg(unix)]`; run `50492825969` (`472d781d`) failed on the Linux
  terminal-cancel shell-startup race and the Windows lifecycle MCP expectations; `f6e2566e`
  drained shell startup output before the cancellable wait and `1ebaf47a` drove the Windows
  lifecycle MCP round trips through the Task API (core 38 names, `task.begin` + bare calls, seeded
  empty approval policy; Windows launch test compile check exit 0); run `50495874628` (`1ebaf47a`)
  failed on (a) the Windows lifecycle `mcp_files` audit line count (9 lines because disconnect
  appends `task.detached`; fixed by filtering `begin`/`end` pairs in `042cbb7e`) and (b) the Linux
  ignored `forward_wire` `task.end` receipt asserting a nonexistent `outcome` (fixed by
  `d5324061`); `042cbb7e` finished the Windows lifecycle Task API round trips — the browser lane
  stays on the default core profile, asserts `browser.screenshot` from the media-capped
  `image/png` base64 block, and stops Chrome through the local page's raw door
  `POST /api/local/mcp` with `txn.begin` → `browser.shutdown` → `txn.commit` (task-bound AI
  shutdown is refused `task_session_mismatch` while machine startup pages exist). Run
  `50498552366` (`042cbb7e`): the Windows lifecycle job passed every step; Linux unit tests passed
  2382 / failed 1 on a real-Chrome race — clicking a just-closed target could connect to its stale
  endpoint and receive CDP `WebSocket { message: "HTTP error: 500 Internal Server Error" }` instead
  of `UnknownTarget`; `339c84de` re-lists briefly on a WebSocket connect error and answers
  `UnknownTarget` once the target is gone (local actions suite 12 passed; the flaky test passed 6/6
  in isolation; device clippy clean). Source-SHA CI run `50501261985` on `339c84de` passed all five jobs (completed
  success 2026-12-19T15:15:16Z) and is the release verification gate; the local full gate at candidate HEAD `d4eef5d6` was 2717 passed / 0 failed /
  1 ignored (`/mnt/build/lanes24/lf-evidence/final-ui-mcp/gates/final-gate/device-full-clippy.log`)
  and was not rerun after `d4eef5d6`.
- **vm2 deployment (legacy host mode):** installed `/opt/summrise-hub/summrise-device-2.2.1`
  (sha256 `f4e827bda71bf01be95eb4968eb6032f6b2d0778d99817fa878df2291178bb24`),
  `summrise-broker-2.2.1` and `summrise-relay-2.2.1`, with drop-in `50-group-host-2.2.1.conf`;
  `https://console.saisi.online/health` reports `status: ok`, `version: 2.2.1`, `role: hub`, `scope: hub`, `devices: 5`; the legacy host group endpoint is serving (the hub is online; after both members updated to 2.2.1 `/api/group/status` reports `online 1 / total 3` with 9VH and 84T `online:false` and stale `last_seen_ms`, see residuals), and the hub state records
  2.2.0→2.2.1. The hostless migration/cutover (R-2/S5) was **not** executed: vm2 stays in legacy
  host mode and the hostless group path is not a released or verified capability.
- **Windows canary devices:** 9VH (`DESKTOP-9VH92BJ`) and 84T (`DESKTOP-84T3LIN`) were on 2.2.0
  and were updated to 2.2.1 after the pointer advance:
  9VH applied 2.2.0→2.2.1 at 2026-12-19T16:11:10Z (baseline sha256 000714b7…, pid 13552); 84T applied at 2026-12-19T16:24:55Z (baseline sha256 000714b7…, pid 25056) after its first probe failed on the locked chrome-profile and the profile was moved aside before a restart; work.saisi.online HTTP 200.
- **Known non-blocking residuals:** (a) after the 2.2.1 start the hub journal recorded one
  `browser_pack.delivery` outcome `missing` with reason `Read-only file system (os error 30)`,
  because the unit runs with `ProtectSystem=strict` and only `/var/lib/summrise-hub` is writable;
  hub health and mesh are unaffected (the browser capability is on leaf devices). (b) 84T's first
  update check at 16:12:16Z staged `versions\2.2.1` but its candidate probe hit the locked
  `C:\ProgramData\Summrise\chrome-profile\...\Network\Cookies` of an active
  `chrome-headless-shell`, so `current.txt` stayed 2.2.0; after stopping the Summrise headless
  browser, moving `chrome-profile` to `C:\ProgramData\Summrise-hold\chrome-profile` and
  restarting the device, the start check applied 2.2.1 at 16:24:55Z. Restoring the old profile via
  the 2.2.1 mesh door requires a local-page approval and was not performed; the old profile is
  preserved in the hold directory and 84T uses a fresh profile. The candidate probe copying the
  whole data directory (browser profile and multi-GB workspace) is a follow-up. (c) after both
  members updated to 2.2.1, `/api/group/status` reports `online 1 / total 3`: the hub is online
  while 9VH and 84T are `online:false` with stale `last_seen_ms` (version fields still `2.0.50`);
  in the 2.2.1 no-heartbeat model, with hostless presence/cutover not executed (`R-2`/S5), the
  legacy host presence view is not refreshed by 2.2.1 members. Mesh state calls to both devices
  and `/health` (`devices: 5`) work; group remote actions remain `R-2`..`R-6` NOT RUN. These are
  canary residuals, not release blockers under the operator's partial-acceptance boundary.
- **Acceptance boundary:** [design/2026-12-19-final-ui-mcp-acceptance.md](design/2026-12-19-final-ui-mcp-acceptance.md)
  remains **PARTIAL / NOT RELEASABLE** — the `[R]` rows `R-1`…`R-6` remain `NOT RUN`, and the
  operator-directed canary publication did not re-run, re-verify or convert any acceptance row.
  Hostless M1–M8/S5 and the 2.2.0-era canary acceptance remain release/flag-day gates; no claim is
  made that `v2.2.1` is a stable or fully verified release.

### 2.2.1 / hostless candidate (branch `mcp-ux`, 2026-12-18/19 — merged to `main`; shipped in the 2.2.1 canary; hostless cutover not executed)

- **MCP usability incident (top priority).** The 2026-12-18 84T/work MCP failures have **two**
  causes that both have to be fixed: (1) transport/network — the 2.2.0 hub's per-call 3 s broker
  route lookup over DERP/TLS made remote calls return HTTP 503 `unavailable` at ~3.0 s, and the
  30 s QUIC idle close without keep-alive produced the 43 s `runs.exec` / 31 s gateway 502 pair;
  (2) MCP semantics/error shapes — DSH maps non-2xx responses to opaque
  `CLIENT_HTTP_NOT_IMPLEMENTED`, the page's 1 Hz denied `terminal.read` loop produced 5,234
  `txn_required` denies, foreign session/txn use was reported as the wrong error, and page polling
  and 2 s budgets amplified the failures. The candidate replaces the relay with direct one-hop
  hostless delivery, caches/seeds candidates (no per-call 3 s cliff), keeps QUIC channels alive
  (900 s idle / 10 s keep-alive), and shapes every backend failure as a DSH-readable HTTP-200 MCP
  error/`isError` result (audit keeps the real status). Acceptance requirements are **M1–M8** in
  `2.2.1-mcp-ux/vm2-route-lookup-incident.md` and the hostless acceptance checklist.
- **Slices 1–5 on `mcp-ux` (merged to `main` 2026-12-19):** slice 1 hostless state core + independent review fixes (admin
  membership, invite witnesses, order-independent revokes, caps/auth, fsync, nonce-derived group
  id, co-sign inspection); slice 2 membership node/peer protocol/store/transport; slice 3 direct
  one-hop `/api/group/mcp` + `/mcp/all` with audit join and MCP-readable failures; slice 4 page
  (hostless group/fleet/access/recovery), tray, copy/landing; slice 5 genesis/migration/
  rollback/anchor tooling, runbook and acceptance checklist, and the committed dry-run script.
  Review verdicts (Slice 1 SIGN OFF `6d652502`; Slice 2 APPROVE `78a712ca`; Slice 3 APPROVE
  `0fcb97cf`; Slice 5 APPROVE `5ef77ce9`), the commit table, closeout gates and open items are the
  living Lead record
  `/mnt/build/lanes24/lf-evidence/hostless-design/release-checklist.md`.
- **Closeout at `5ef77ce9` (merged to `main`):** full CI workspace tests `CARGO_TEST_EXIT=0` (89
  result lines, 0 failed; `mcp_hub` 15/0, `m5_drill` 4/0, `hostless_e2e` 1/0, `group_e2e` 1/0);
  exact CI clippy `-D warnings` exit 0; rustfmt/ratchet ok; committed migration dry run exit 0 on
  the final binary; `build-web --check` exit 0; page suite 4579 passed | 2 expected fail and
  `gate:local` PASS. Two post-review blockers were fixed before merge: `e76792ba` (mesh QUIC idle
  900 s → 30 s while keeping the 10 s keep-alive, so a restarted node is detected and the M5
  pin-write drill passes) and `5ef77ce9` (`mcp_hub` expectations aligned to the documented M1
  HTTP-200 shapes). See the Closeout section of `release-checklist.md`.
- **Not yet done (flag-day release gates):** real-group pilot and `Local` cutover, real-browser
  joined-group run, Windows lifecycle/upgrade, pure-cold/low-load and 16-member/43 s-class runs,
  M1–M8/S5 acceptance, operator decisions (migration window, admin set, anchor custody, rollback
  option, token re-mint, deployment/root actions), and the actual hostless install/cutover
  acceptance. The code shipped in the 2.2.1 canary (`v2.2.1`), but the hostless migration/cutover
  (R-2/S5) was **not** executed: vm2 stays in legacy host mode and the hostless group path is not
  a released or verified capability.
- **At candidate merge time the live canary was untouched.** `v2.2.0` = `b4bf79e1`, its
  release/mirror and the running vm2/9VH/84T services were not modified by candidate work; the
  only live change after the 20:16 vm2 reboot was re-pointing the oracle forwarder target file at
  the hub's new UDP port `58151` (`/home/ubuntu/hub_mesh_target.txt`). The 2.2.1 canary record
  above supersedes this state: the pointer and vm2/9VH/84T services moved to 2.2.1, while the
  2.2.0 mirror/assets remain for rollback and the canary workarounds stay in place until a hostless
  flag day removes them (`docs/operations/hostless-migration-runbook.md` §1/§4.7).

The 2.2.0 canary boundaries are recorded in
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md) and
[design/2026-12-17-local-first-acceptance.md](design/2026-12-17-local-first-acceptance.md):
group host on `vm2`, existing 9VH/84T identities joining, desktop **Create a group** deferred
(`409 group_host_required`), fresh-device enrolment deferred, host-private `/mcp/all` deferred,
the local `/mcp/all` gateway landed, legacy hub-entry runtime/page and its 19 static-gate
exemptions still present until retired, 2.1.0 held, and `console.saisi.online` kept only
transitionally until the canary proves.

The release asset shape is unchanged from 2.1.0 through 2.2.1: **8 roles / 22-asset** set.

## Release tooling state (do not assume complete)

**The old 2.1.0 Root finalizer lane was deleted on 2026-12-18 (operator decision D6).** Removed:
`scripts/finalize-release.py`, `scripts/build-finalize-config.py`, `scripts/test-finalize-release.py`,
`scripts/test-build-finalize-config.py`, the Rust `device/release/src/finalize_validate/**` module,
the `summrise-stage finalize-check` subcommand, its CLI test and fixtures, and the finalize-config
offline proof in `scripts/rehearse-release.sh`. The 2.2.0 and 2.2.1 release flows use the staged 22-asset
bundle with `scripts/deploy/candidate-check.py`, `scripts/verify-release.py`,
`scripts/deploy/mirror-pointer.py`, the GitHub API (release draft/publish) and the controlled
mirror/pointer steps — not the retired finalizer. `scripts/stage-release-bundle.py` and
`device/release/src/release_bundle/**` remain as the staging/verification layer.

Verified on 2026-12-18 after the deletion: `python3 scripts/test-release-role-contract.py`
(`ROLE_CONTRACT_OK 8 roles / 22 assets`), `python3 scripts/test-verify-release.py`,
`bash scripts/test-release-freeze.sh`, `bash scripts/test-release-hub-mode.sh`,
`python3 scripts/test-stage-release-bundle.py` (with `SUMMRISE_RELEASE_TEST_SIGNER` pointing at the
built `summrise-release`), `cargo test --manifest-path device/Cargo.toml -p summrise-release`
(10 test binaries/suites, all ok) and `cargo clippy -p summrise-release --all-targets -- -D warnings`
all pass; `cargo fmt --check` is clean. `scripts/rehearse-release.sh` still needs `makensis` and a
Linux build host, so it was not run in this pass. The 2.2.0 candidate was separately built, verified,
published and deployed (release `487308970`, tag `v2.2.0`); the release and pointer evidence is in
`/mnt/build/lanes24/lf-evidence/2.2.0-release/`. The 2.2.1 canary was built and verified (installer
run `50503721956`), published as release `489217009` on `2026-12-19T16:09:35Z` (tag
`v2.2.1` = `339c84de`; 22 assets; unsigned R1/D2), and its mirror/pointer advanced
(D3); evidence is in `/mnt/build/lanes24/lf-evidence/2.2.1-release/`. Acceptance itself is not
complete; treat old commands as historical.

**Signing exception (operator decision D2, 2026-12-18; accepted again for the 2026-12-19 canary):**
the Actions repository has `SUMMRISE_LAUNCHER_SEED` and `SUMMRISE_RELEASE_SEED` (Ed25519
sidecars) but no `WINDOWS_SIGNING_PFX` / `WINDOWS_SIGNING_PFX_PASSWORD`; `installer.yml` therefore
builds an unsigned installer and payload. The operator explicitly declined a paid Authenticode
certificate, did not pursue SignPath, and accepted an **unsigned GitHub release exception** under
R1 for 2.2.0 and again for the 2.2.1 canary. This exception must be recorded in the release
record; Windows may show "Unknown publisher" in SmartScreen. The operator also approved (D3)
advancing the update pointer/mirror to 2.2.0 on 2026-12-18 and to 2.2.1 on 2026-12-19 so existing
canary devices auto-update to the unsigned builds; the risk is accepted and must be recorded in
the release and acceptance records.

## What the 2.2.0 canary must prove first

1. Slice 1 — **done:** committed `d86a90e8` on `main` and pushed, landing live (`0d46451d…`), with
   the slice-1 follow-ups recorded in the status document (non-blocking).
2. Slice 2 — **landed on `main`** in the slice-2 commits: group/mesh/device tests, group-MCP hook,
   explicit group address (auto-learn removed), audit/attribution, adapted old-entry tests, the
   real two-process `group_e2e` and the page group UI fixture legs. Evidence: device 19 suites /
   2067 passed / 1 ignored, mesh 284 passed, clippy and architecture clean, page 183 files / 4333
   passed with eight `gate:local` fixture legs, desktop 231 tests. Not rerun in slice 2: the page's
   `--only real` leg and a real joined-group browser run.
3. 2.2.0 release tooling and candidate — **published 2026-12-18:** the 22-asset candidate was built
   and verified (unsigned R1/D2), GitHub release `487308970` / tag `v2.2.0` (`b4bf79e1`) published,
   and the mirror/pointer advanced (D3); see §2.2.0 canary record above and
   `lf-evidence/2.2.0-release/`. `main` carries the follow-up mirror-pointer origin-cap fix + test.
4. `vm2` CPH-row handling — **operator chose A (no epoch rotation); implemented and applied on the
   first group-host boot.**
   OPS-1 found two stale `DESKTOP-CPH4KB2` rows in the five-row 2.1.0 control store. Removing a
   device through the old hub control API (`DELETE /fleet/:id`) advances the workspace
   `grant_epoch` (1 → 2 → 3 for two rows); only the epoch-1 and epoch-2 subkey custody files exist,
   and the old hub's `role.json` points at the epoch-1 subkey, so after the first removal the old
   hub could not mint an epoch-2 assertion and the second removal failed (`stale_epoch`). The
   pre-removal backup was restored (vm2 healthy at `grant_epoch:1` with the five original rows).
   The operator chose **A**: keep the epoch-1 control store untouched and make the first group
   migration seed only the hub, 9VH and 84T via `SUMMRISE_GROUP_MIGRATION_MEMBERS` (the two CPH
   rows remain in the control registry and never become group roles); the implementation and
   tests are in the same 2026-12-18 release-tooling commit. The first group-host boot must set that
   allowlist and record `group.json` (three roles) plus the unchanged `devices.json` (five rows).
5. `vm2` migrated to the group host (loopback-only listener; no nginx console vhost change yet),
   `9VH`/`84T` upgraded and joined, remote-MCP proof done; **acceptance checklist partially executed,
   not signed off** (see status §2.2.2/§3), `2.1.0` still held.
   R0-D is fixed (`c5e39850`); the R0-F pre-join provisioning and workspace/registry preflight
   rules are in `OPERATIONS.md`; R0-I is covered by the Linux legacy-data boot test and still needs
   the Windows `--install-version` proof on the candidate.
6. Console teardown (`:443` default-deny guard first, then the public origin) only after the canary
   is accepted; `84T`'s `work.saisi.online` bridge stays untouched throughout.

For build/test commands and the runtime map see [OPERATIONS.md](OPERATIONS.md) and
[device/README.md](../device/README.md). For the current status see
[design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md).
