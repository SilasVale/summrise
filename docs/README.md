# Documentation

This index lists the documents that describe the product **now**. The 2026-12-17 docs cleanup
removed the old public-console, hub-entry, 2.1.0 and autonomous-loop records from the working tree;
they remain in **git history** only. When a sentence in an old commit or an external note disagrees
with these documents, these documents win.

> **2026-12-26 current state (v2.2.14).** `v2.2.14` is the published desktop AI workbench
> release and live canary pointer: source `main` `1880701cb7155795e4af8eae15ee64a863bed5de`, tag `v2.2.14`, release
> `498361205`, source CI `51937736578` (attempt 1, all five jobs success, 10:56:44–11:21:59Z, run completed 11:22:10Z), installer `51940696070` (attempt 1, both jobs success, Linux hub/broker/relay and Windows installer 11:23:42–11:56:36Z, 22 assets in the draft release bundle); pointer
> `a2eb67618c251d40bee779290eac30db09c22d99450f264cd3f0f2375ae674b3` (605 bytes; previous `99b24d509751a7d4271cc0161dfa70a3bcfc3ba5dbe843a748cf68d8304e6d3f`; rollback **2.2.13**, with 2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
> also retained; `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**). The AI 工作台 is now a read-only desktop workbench
> (320px operations sidebar, main Run/Browser/Terminal window, live strip of up to three other
> running tasks, execution film, Dock, 窗口总览, follow/pin, failure/disconnect/idle); it renders no
> pause/resume, approve/reject, approval cards, takeover/handback, end, cancel or retry control and
> no screen/mouse/keyboard input. The Task API, policy, pause/takeover/end routes remain for
> compatibility and rollback; the supported default keeps `ask_tools` empty with browser actions
> allowed. `GET /api/local/tasks` adds `failures`, `last_tool`, `active_call`; no MCP
> protocol/tool-profile change, group-state/data-layout migration, dependency or DSH restart;
> active tokens unchanged. The landing hero/copy are refreshed to the workbench (landing deploy
> remains a separate manual dispatch). Hub on 2.2.14 `role: node`, group `Local` 3/3; 9VH/84T on
> 2.2.14 with `<install>\data` preserved and `previous=2.2.13`. Acceptance remains **accepted
> canary, PARTIAL / WAIVED** (R-3 NOT RUN). Design record:
> [design/2026-12-26-desktop-workbench.md](design/2026-12-26-desktop-workbench.md); evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.14-release/` (`EVIDENCE.md`, `CLOSEOUT`, `gate-full/`).
> 2.2.13 and earlier records remain as history.

> **Prior state (2026-12-25, v2.2.13).** `v2.2.13` is the published AI-call/desktop
> coordination release and live canary pointer: source `main` `32320d608efe067eb1c7a6ec4b79b5b9c7b0b223`, tag `v2.2.13`,
> release `496540554`, source CI `51643461454` (attempt 2, all five jobs success), installer
> `51650371113` (attempt 1, both jobs success; 22 assets); pointer `99b24d509751a7d4271cc0161dfa70a3bcfc3ba5dbe843a748cf68d8304e6d3f` (605
> bytes; previous `349f9d66cf862195c6ce00445ffadc21259a4020ce1fd532e39a5a25a719e0da`; rollback **2.2.12**, with 2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
> also retained; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS). Captured `runs.exec` output is decoded with
> the active Windows console output code page (CP936) instead of lossy UTF-8; a running `runs.exec`
> is attributed to its task at accept time and its output follows live in `runs.status` and the Run
> window; a modern client's `server/discover` protocol-era probe is answered `-32601` and writes no
> Activity refusal row. No MCP protocol/tool-profile change, group-state/data-layout migration, new
> dependency or DSH restart; active tokens are unchanged. The hub runs 2.2.13 `role: node`, group
> `Local` 3/3; 9VH/84T run 2.2.13 with `<install>\data` preserved, desktop 5 and
> `previous=2.2.12`. Acceptance for `R-1`..`R-6` remains **accepted as canary, PARTIAL / WAIVED**
> (R-3 NOT RUN; waivers in `REPORT.md`); 2.2.13 is an AI-call/desktop coordination follow-up, not a
> new acceptance round. Known residuals: lossy decoder fallback for undecodable bytes and
> per-host code-page heuristic, raw-byte history counts, no automatic rail-destination navigation,
> `last_used` untracked, `/api/group/audit` carrying call rows only (群组/接入 buckets can be empty),
> shared workbench/topbar contrast debt, memory timestamps, invite-link raw-code dependency,
> update-probe ambiguity, unwired drawer `runsCount`, F3 open follow-up; see `RELEASE.md` and the
> status doc. 2.2.12 and earlier records remain as history. Acceptance report:
> `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`; 2.2.13 evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.13-release/`.

> **Prior state (2026-12-24, v2.2.12).** `v2.2.12` is the published Activity-diagnostics and
> token-scope release and live canary pointer: source `main` `d11e9448a30ed4c10da9b9e6ae21782c8d467989`, tag `v2.2.12`,
> release `495004146`, source CI `51394587038` (attempt 1, all five jobs success; device core 17:28:37–17:45:16Z, Windows lifecycle 17:28:34–17:53:16Z, console web 17:28:33–17:33:36Z), installer
> `51394601863` (attempt 1, all jobs success; Linux hub/broker/relay 17:28:38–17:34:01Z, Windows installer 17:34:05–18:00:19Z, 22 assets); pointer `349f9d66cf862195c6ce00445ffadc21259a4020ce1fd532e39a5a25a719e0da` (605
> bytes; previous `36b4815dd4b734b1f136aa4e56dba657e98637d0cdd16889cd4c0eb95f9f4e64`; rollback **2.2.11**, with 2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
> also retained; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS). Group audit rows now carry additive
> `credential_name`, `error_kind`, `run_id` and `exit_code`; 群组 · 活动 shows durations, token
> names, failure/refusal reasons and loads older pages through `before_ms` (200-row page cap noted
> above the list); Access shows token tool scope against the 60-tool default and warns when a
> token's mint-time snapshot is stale. New tokens get the 60 AI tools without the four internal
> controls; on 2026-12-24 the five active tokens were re-minted to that default and the pre-2.2.12
> snapshots revoked (same names/scopes; local/work DSH updated). No MCP protocol/tool-profile change,
> group-state/data-layout migration, new dependency or DSH restart. The hub runs 2.2.12
> `role: node`, group `Local` 3/3; 9VH/84T run 2.2.12 with `<install>\data` preserved, desktop 5 and
> `previous=2.2.11`. Acceptance for `R-1`..`R-6` remains **accepted as canary, PARTIAL / WAIVED**
> (R-3 NOT RUN; waivers in `REPORT.md`); 2.2.12 is a diagnostics/visibility follow-up, not a new
> acceptance round. Known residuals: `last_used`
> untracked, `/api/group/audit` still carries
> call rows only (群组/接入 buckets can be empty), shared workbench/topbar contrast debt, memory
> timestamps, invite-link raw-code dependency, update-probe ambiguity, unwired drawer `runsCount`,
> F3 open follow-up; see `RELEASE.md` and the status doc. 2.2.11 and earlier records remain as
> history. Acceptance report: `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`;
> 2.2.12 evidence: `/mnt/build/lanes24/lf-evidence/2.2.12-release/`.

> **Prior state (2026-12-22, v2.2.11).** `v2.2.11` is the published session-cap and automatic-task
> rotation release and live canary pointer: source `main` `4dd82deb15fd79286eff0ae464c5b269e3d47c22`, tag `v2.2.11`,
> release `492442036`, source CI `50992982969` (attempt 2, all five jobs success; attempt 1 device core failed on the unrelated m5_drill wait-race flake and the rerun passed), installer
> `50992983226` (attempt 2, all jobs success; attempt 1 Windows installer failed the authority gate while source CI was not yet green, and reran after source CI passed); pointer `36b4815dd4b734b1f136aa4e56dba657e98637d0cdd16889cd4c0eb95f9f4e64` (605
> bytes; previous `7451b126c8f83da125eef09eef9f962f4d576617e409012440d2e7293d3b50fe`; rollback **2.2.10**, with 2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4
> also retained). `MAX_TASK_SESSIONS` is 128 (was 32); a bare session-creating call on a full
> current automatic task rotates that task to `expired` and continues in a fresh automatic task,
> while explicit/inherited/paused/handed-over/in-flight tasks keep `too_many_sessions` with the
> limit named. `task.status`/`task.list`/task events expose `session_limit`; the AI-ops sidebar
> shows `Sessions N/128`, warns from 80% (103) and at the cap gives a full notice with an end
> entry. No MCP protocol/tool-profile or data-layout change. The hub runs 2.2.11 `role: node`,
> group `Local` 3/3; 9VH/84T run 2.2.11 with `<install>\data` preserved, desktop 5, and the new
> page (`data-lf-session-quota`). `v2.2.10` is retained history (call-state labels: executed
> failures show `Failed`, approval denials stay `Denied`, pause/end/handover refusals stay
> `Refused`); `v2.2.9` (Run tabs and newest-first flat feed) and `v2.2.8` (page-design completion)
> also remain in history. Acceptance for `R-1`..`R-6` remains **accepted as canary, PARTIAL /
> WAIVED** (R-3 NOT RUN; waivers in `REPORT.md`); 2.2.11 is a task/session-cap follow-up, not a new
> acceptance round. Known residuals: shared workbench/topbar contrast debt (audit P1-6),
> `/api/group/audit` event coverage (群组/接入 buckets can be empty), memory timestamps,
> invite-link raw-code dependency, update-probe ambiguity, unwired drawer `runsCount`, F3 open
> follow-up; see `RELEASE.md` and the status doc. Index rows below that say "2.2.1 canary",
> "2.2.3 current" or "hostless cutover not executed" describe earlier records; [RELEASE.md](RELEASE.md),
> the status doc and `OPERATIONS.md` carry the current state. Acceptance report:
> `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`; 2.2.11 evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.11-release/`; 2.2.10 evidence:
> `/mnt/build/lanes24/lf-evidence/2.2.10-release/`.

## Start here — current truth

| Document | What it answers |
|---|---|
| [../README.md](../README.md) | What Summrise is, in one page. |
| [PRODUCT.md](PRODUCT.md) | The canonical product statement: the one sentence, the model, the pillars, the page shape and the design rules. |
| [design/2026-12-21-navigation-redesign.md](design/2026-12-21-navigation-redesign.md) | **Navigation redesign (operator-approved 2026-12-21, feature `95336984`; page design completed and released in v2.2.8, 2026-12-22):** four labelled rail destinations — AI 工作台 · 本机 · 群组 (only while joined) · 接入与策略 — with 本机 (工具/机器), 群组 (总览/机器/活动) and 接入与策略 as inline pages, the local-tools right drawer, the route table, page scope and implementation deviations (editable memory, remote read-only notice, real-data-only machine cards, 群组/接入 audit source limit), and verification/evidence. |
| [design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md) | **Current implementation status and handoff**: what landed on `main` (slice 1 `d86a90e8` with the landing deployed `0d46451d…`; slice 2 in the slice-2 commits; hostless group base merged at `5ef77ce9`, shipped in the 2.2.1 canary, hostless cutover not executed), the 2.2.0 and **2.2.1 canary records**, the **final UI/MCP implementation (`211a5973`, candidate HEAD `d4eef5d6`, clippy-clean lint-only) shipped in the operator-directed `v2.2.1` canary** (release commit `339c84de` pushed to `main`, tag `v2.2.1`, release `489217009`, pointer advanced D3; vm2 legacy host mode + 9VH/84T on 2.2.1; acceptance remains **PARTIAL / NOT RELEASABLE**, R-1..R-6 NOT RUN), known defects and next steps. |
| [design/2026-12-18-mcp-api.md](design/2026-12-18-mcp-api.md) | **Final UI/MCP design and contract home (rewritten 2026-12-19 under operator decision D11; implemented at `211a5973`, candidate HEAD `d4eef5d6`; shipped in the operator-directed 2.2.1 canary — tag `v2.2.1` = `339c84de`, release `489217009`, pointer advanced D3; not a release record; acceptance remains PARTIAL / NOT RELEASABLE).** One Task language (Task/Plan/Step/Call/Client/Holder; `txn` never visible to AI or page), Task API, events and connections first-class (no polling, `ai_detached`, `observe.follow`), lean AI surface (core 38 tools, full adds 22 management; 4 internal never advertised and refused on AI doors; AI-door-only image blocks/caps with `/mcp/all` 1 MiB frame ceilings; page/legacy raw), approvals on the target local page, read-only observation, pause/takeover/handover, the Option D Chinese AI-operations page and security invariants. D1–D11 decisions: `/mnt/build/lanes24/lf-evidence/final-ui-mcp/design/DECISIONS.md`; the earlier faithful translation and annotations A1–A10 are background. |
| [design/2026-12-19-final-ui-mcp-acceptance.md](design/2026-12-19-final-ui-mcp-acceptance.md) | **Final UI/MCP acceptance checklist (closeout; verification record):** 36 rows from the final contract/design (page, Task API, binding, approvals, observation, pause/takeover/handover, visual system, boundary, real-machine rows), FR map, evidence conventions and release boundary. Rows were filled 2026-12-19 from recorded evidence — local rows `PASS`/`PARTIAL` with named evidence paths, `[R]` rows and operator sign-off `NOT RUN — separate gate`; overall **PARTIAL / NOT RELEASABLE**. Final fill applied 2026-12-19: final code commit `211a5973`, candidate HEAD `d4eef5d6` (clippy-clean lint-only), clean-tree gate at `d4eef5d6`: `gates/final-gate/device-full-clippy.log` — `FINAL_GATE_EXIT=0`, END 17:39:26, **2717 passed / 0 failed / 1 ignored** (previous gate at `211a5973`: `device-full-final.log`, 2717 passed / 0 failed / 1 ignored, exit 0); C1 real-device page PASS (`b2207c32`); H2 migration/F1–F2 `f9ff50f6`, F4 short terminal-page UTF-8 `211a5973`, monolith baseline `d00589e1`, test-only clippy `affa17ea`, clippy 62→0 (`clippy-after-fix.log`), observe/mod.rs 2026→cap 2030. **2.2.1 canary note:** the operator-directed `v2.2.1` canary was published/deployed (release `489217009`, tag `v2.2.1` at `339c84de`, pointer advanced D3, vm2 legacy host mode + 9VH/84T on 2.2.1, hostless cutover not executed); it did not re-verify any row, `R-1`..`R-6` remain NOT RUN, and the checklist remains **PARTIAL / NOT RELEASABLE**. |
| [design/2026-12-17-local-first-group-architecture.md](design/2026-12-17-local-first-group-architecture.md) | The approved local-first page + self-hosted group architecture. |
| [design/2026-12-18-hostless-group-architecture.md](design/2026-12-18-hostless-group-architecture.md) | **APPROVED for implementation 2026-12-18 — Slices 1–5 implemented and merged to `main` at `5ef77ce9`; shipped in the 2.2.1 canary, but the hostless migration/cutover was not executed and remains a release/flag-day gate.** The operator-chosen hostless (decentralized) group architecture: replicated admin-signed state, direct peer MCP, no fixed group host, 3 admins (hub+9VH+84T), offline recovery anchor, migration/rollback; decisions recorded in §13. |
| [design/2026-12-18-system-design.md](design/2026-12-18-system-design.md) | **System design consolidation (2026-12-18, updated 2026-12-19):** functional and non-functional requirements, core entities, high-level architecture diagrams, API design, deep dives, state flows, boundaries and traceability. Tags mark landed `[L]`, the hostless base `[C]` (merged at `5ef77ce9`; shipped in the 2.2.1 canary, cutover not executed), and the final MCP/UI direction `[F]` (functional code `211a5973`; shipped in the 2.2.1 canary; acceptance PARTIAL / NOT RELEASABLE). |
| [design/2026-12-17-local-first-acceptance.md](design/2026-12-17-local-first-acceptance.md) | The 2.2.0 host-based acceptance checklist (not executed yet); the hostless candidate has its own draft checklist below. |
| [design/2026-12-20-next-step-plan.md](design/2026-12-20-next-step-plan.md) | **Active next-step plan (2026-12-20):** hostless cutover closeout and MCP-first verification, operation-display desktop redesign (real draggable/closable windows, honest AI session content), data consolidation under the install directory, unattended local authorization, and the evidence/verification matrix. Working plan, not an acceptance record. |
| [design/2026-12-20-data-layout.md](design/2026-12-20-data-layout.md) | **Next-candidate data consolidation (W3):** Windows data under `<install>\data` with ACLs, automatic ProgramData migration/verify/rollback, upgrade/uninstall preservation; Linux hub evaluated; Windows-only parts still unverified. |
| [QUICKSTART.md](QUICKSTART.md) | From an installed device to a first MCP call and a first plugin. |
| [CONNECT-MCP.md](CONNECT-MCP.md) | Connecting an AI client: local `/mcp`, the page's `/api/local/mcp` bridge, the local `/mcp/all` gateway, tokens and the group door status. |
| [PLUGINS.md](PLUGINS.md) | Writing, installing and debugging a plugin; the manifest, protocol and errors. |
| [contracts/](contracts/) | Live machine-read fixtures: `audit-buckets.json`, `layout-contract.json`, `c6-contract-fixture.json`. |

**Final UI/MCP delivery:** [design/2026-12-18-mcp-api.md](design/2026-12-18-mcp-api.md) is the final contract home; the implementation is functional code `211a5973` (candidate HEAD `d4eef5d6`, clippy-clean lint-only) on pushed release commit `339c84de`, shipped in the operator-directed `v2.2.1` canary (tag `v2.2.1`; release `489217009`; pointer advanced to 2.2.1; vm2 legacy host mode; hostless cutover not executed; 9VH/84T updated). The docs in this index (PRODUCT, CONNECT-MCP, ARCHITECTURE, mcp-endpoint, QUICKSTART, OPERATIONS, AGENTS, RELEASE, status, system design) record that direction; [design/2026-12-19-final-ui-mcp-acceptance.md](design/2026-12-19-final-ui-mcp-acceptance.md) is a closeout verification record whose local rows are `PASS`/`PARTIAL`, whose `[R]` rows are `NOT RUN`, and whose overall verdict is **PARTIAL / NOT RELEASABLE** — the 2.2.1 canary did not re-verify any row.

## Operate, build and release

| Document | What it answers |
|---|---|
| [OPERATIONS.md](OPERATIONS.md) | Build, test, install, update, onboard and cut a release; the runbook index. |
| [operations/hostless-migration-runbook.md](operations/hostless-migration-runbook.md) | **Draft operator flag-day runbook (slice 5):** hostless migration bundle/genesis, offline anchor, retiring the 2.2.0 host authority and canary MCP workarounds, rollback option (b) and recovery ceremony. Not executed on the live canary. |
| [design/2026-12-18-hostless-acceptance-checklist.md](design/2026-12-18-hostless-acceptance-checklist.md) | **Draft hostless candidate acceptance checklist:** M1–M8 MCP usability gates, migration/rollback gates, O8/O9/O10 and pilot sign-offs. Not executed/signed off yet. |
| [ARCHITECTURE.md](ARCHITECTURE.md) | The current engineering map: device runtime, local page, group host, mesh, MCP doors and repository layout. |
| [mcp-endpoint.md](mcp-endpoint.md) | The MCP doors today: local `/mcp`, local `/mcp/all`, the retired `mcp.saisi.online` public door. |
| [../device/README.md](../device/README.md) | The device runtime: workspace members, supervision, local page, group client, updates and keys. |
| [../device/desktop-electron/README.md](../device/desktop-electron/README.md) | The Electron desktop shell: local entry, native window, tray, icons, diagnostics. |
| [../landing/README.md](../landing/README.md) | The public landing page: local-first assets, light brand, checks, fingerprint and deploy. |
| [../device/console-logic/README.md](../device/console-logic/README.md) | The console page's decisions, in Rust (`summrise-console-page` pure logic). |
| [../device/activity-contract/README.md](../device/activity-contract/README.md) | Activity Contract V1: schemas, fixtures and compatibility. |
| [MAINTENANCE.md](MAINTENANCE.md) | Maintenance runbook for the build host (`vm2`). |
| [PROTOCOL-REFERENCE.md](PROTOCOL-REFERENCE.md) | The versioned wire shapes (`device/protocol`). |
| [operations/device-browser.md](operations/device-browser.md) | The device browser: pack, discovery and diagnostics. |
| [operations/gate-memory.md](operations/gate-memory.md) | Gate memory and process hygiene on the build host. |
| [RELEASE.md](RELEASE.md) | Current release status: **2.2.7 canary** (tag `v2.2.7` = `0d148a2e`, release `490839804`, pointer `69beeb40…`, rollback 2.2.6; task-selection fix `24a61cce`; 22 assets, unsigned R1/D2; hub/devices 2.2.7, group 3/3; acceptance remains accepted canary PARTIAL / WAIVED) plus the retained 2.2.4, 2.2.3 and earlier records; 2.1.0 draft/tag deleted and the old 2.1.0 finalize/deploy procedures are in git history only. |
| [../examples/plugins/hello/README.md](../examples/plugins/hello/README.md) | The reference plugin. |
| [../examples/plugins/kiln/README.md](../examples/plugins/kiln/README.md) | Optional Kiln plugin example. |

## Removed in the 2026-12-17 cleanup

These are no longer in the working tree (use `git log --all -- <path>` / an earlier commit to read
them; they are not current instructions): the dated `docs/design/` records other than the
2026-12-17 three, `docs/superpowers/` (specs, plans, reviews, archive), the per-release notes
`docs/release-notes-*`, `docs/RELEASE-FINALIZE.md`, `docs/ENVIRONMENT.md`, `docs/ux-quality-bar.md`,
`console-runs-t9-report.md`, `round18/`, `.superpowers/`, the old M6 `deploy/` docs/runbooks and
`docs/verification/`. Old page gate/screenshot scripts, one-off perf/proof tools, and old ignored
installer EXEs were also removed; the live `c6-contract-fixture.json` moved to `docs/contracts/`.

**Rule for new docs:** put current truth in a living document and link it here. If a dated record is
needed, keep it short and label its status; do not reintroduce the retired console/hub-entry or
2.1.0 procedures as if they were current.
