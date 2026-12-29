# Documentation

This index lists the documents that describe the product **now**. The 2026-12-17 docs cleanup
removed the old public-console, hub-entry, 2.1.0 and autonomous-loop records from the working tree;
they remain in **git history** only. When a sentence in an old commit or an external note disagrees
with these documents, these documents win.

> **2026-12-29 current state (v2.2.20).** `v2.2.20` is the published task-list ghost-fix patch
> release and live canary pointer (source `main` `475c0616743e1a9309a28ef7f95868ab0f056c5a`, tag `v2.2.20`, release `502181504`, source CI
> `52484220214`, installer `52488078066`, 22 assets, E2a internal-trust signed; rollback
> `2.2.19`; pointer `8e3d70913d79897602b8848217e5826ef33ec8feab459de4ca81c7799e058d03`; `verify-release` 67 PASS / 0 FAIL, VERDICT=PASS). It fixes cleared
> release/acceptance test tasks returning as ghost rows in the AI 工作台 task list: the
> `/events` opening tail is marked `replay: true` and ignored by the page's AI task state, the
> live `operator.tasks_cleared` event is applied, and authoritative task-list reads reconcile the
> list; protocol, topology, group state, data layout, token format and page layout are unchanged,
> and the 2.2.19 page fixes stand. Hub + 9VH/84T are on 2.2.20, group `Local` 3/3; cleanup
> `9VH and 84T: running_before=[], ended=[], running_after=[], leaked=[], preexisting=[]; clear-tests route cleared 9VH 9 / 84T 9 ended test records, kept_running=0, tasks_after total=0; hub loopback clear-tests cleared 6, kept_running=0; page 200 and panel 2.2.20; receiver stopped and probe token revoked (API revoked=True, local file missing); no MCP target call after cleanup; the unrelated real work task (`work.saisi.online`) expired by the 30-minute idle rule before the drill and was not cleared (see EVIDENCE)`; live verify `LIVE_VERIFY PASS (hub 2.2.20 role node; hard contract; A1/A2/A3; 9VH/84T page+C2+CP936+A4+A1; D2 summary; group 3/3; policy member_page_destructive=false)`; D2 `D2 both PASS (9VH 19.18 s / 62 product-browser calls; 84T 30.36 s / 62 calls; screenshots, quiet thread, browser-default language, clear-test-tasks conditional, legacy overlay from 高级, no console errors)`;
> device rollback `9VH and 84T PASS: official page rollback 2.2.20 -> 2.2.19 then roll-forward with the verified 2.2.20 Setup (9VH 52.1 s, 84T 39.1 s); data/ACL/keys preserved, E2a verified; both rollback POSTs returned a transport error (WinHttpReceiveResponse 0x80072EFE on 9VH, 0x80072EE2 on 84T) while wait_version confirmed 2.2.19; 84T drill ran after the unrelated real work task expired by idle timeout; see EVIDENCE`; R-3 2.2.20 rerun `PASS (14/14 checks; standard /api/group/audit fanout complete this run: rows=24, r3=21, task_rows=20, target=20, probe=0, gaps=0)`; evidence
> `/home/zss/lf-evidence/2.2.20-release/`.
> Acceptance remains **accepted canary, PARTIAL / WAIVED** (signed 2026-12-20; `R-3` NOT RUN on
> 2026-12-20); the
> [2026-12-29 v2.2.20 addendum](design/2026-12-29-acceptance-addendum-v2.2.20.md) records the
> 2.2.20 facts and is not a new sign-off. **Prior release/current blocks (2.2.19 and earlier)** are
> archived in [history/README.md](history/README.md).

## Start here — current truth

| Document | What it answers |
|---|---|
| [../README.md](../README.md) | What Summrise is, in one page. |
| [PRODUCT.md](PRODUCT.md) | The canonical product statement: the one sentence, the model, the pillars, the page shape and the design rules. |
| [design/2026-12-21-navigation-redesign.md](design/2026-12-21-navigation-redesign.md) | **Navigation redesign (historical navigation record: operator-approved 2026-12-21, feature `95336984`; page design completed and released in v2.2.8, 2026-12-22; the AI 工作台 body was amended by the 2.2.14 read-only desktop workbench, then the one-task page and 工作台 / 设置 rail shipped in 2.2.18 — see [2026-12-28-foolproof-pages.md](design/2026-12-28-foolproof-pages.md)):** four labelled rail destinations — AI 工作台 · 本机 · 群组 (only while joined) · 接入与策略 — with 本机 (工具/机器), 群组 (总览/机器/活动) and 接入与策略 as inline pages, the local-tools right drawer, the route table, page scope and implementation deviations (editable memory, remote read-only notice, real-data-only machine cards, 群组/接入 audit source limit), and verification/evidence. |
| [design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md) | **Current implementation status and handoff:** the 2.2.20 task-list ghost-fix patch release block (on 2.2.19; 2.2.19 page fixes, 2.2.18 foolproof pages, 2.2.17 fixes, 2.2.16 attribution/trust, 2.2.15 hardening and 2.2.14 read-only desktop workbench stand), what landed on `main`, open defects and known limits, and the acceptance boundary — **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN); the hostless cutover was executed on 2026-12-20 (vm2 `role: node`, group `Local` 3/3). The older release blocks below the 2.2.15 block are retained history. |
| [design/2026-12-18-mcp-api.md](design/2026-12-18-mcp-api.md) | **Final UI/MCP design and contract home (rewritten 2026-12-19 under operator decision D11; implemented at `211a5973`, candidate HEAD `d4eef5d6`; shipped in the 2.2.1 canary and carried through 2.2.20; not a release record).** One Task language (Task/Plan/Step/Call/Client/Holder; `txn` never visible to AI or page), Task API, events and connections first-class (no polling, `ai_detached`, `observe.follow`), lean AI surface (core 38 tools, full adds 19 management = 57 advertised; 7 operator-only/internal — `txn.*`, `browser.cast`, `plugins.add/remove/restart` — never advertised and refused on AI doors; AI-door-only image blocks/caps with `/mcp/all` 1 MiB frame ceilings; page/legacy raw), approvals on the target local page (A2: the 2.2.14+ page declares `approval_ui=0`; an Ask with only non-approval viewers fails fast `approval_unavailable`; a legacy approval-capable viewer keeps the flow), read-only observation, pause/takeover/handover, the Option D AI-operations page and security invariants. D1–D11 decisions: `/mnt/build/lanes24/lf-evidence/final-ui-mcp/design/DECISIONS.md`; the earlier faithful translation and annotations A1–A10 are background. |
| [design/2026-12-19-final-ui-mcp-acceptance.md](design/2026-12-19-final-ui-mcp-acceptance.md) | **Historical 2.2.1 closeout acceptance checklist (verification record):** 36 rows from the final contract/design (page, Task API, binding, approvals, observation, pause/takeover/handover, visual system, boundary, real-machine rows), FR map, evidence conventions and release boundary. Rows were filled 2026-12-19 from recorded evidence — local rows `PASS`/`PARTIAL` with named evidence paths, `[R]` rows and operator sign-off `NOT RUN — separate gate`; overall **PARTIAL / NOT RELEASABLE**. The 2.2.1 canary note: the operator-directed canary was published/deployed; it did not re-verify any row, `R-1`..`R-6` remain NOT RUN. The later 2026-12-20 acceptance is signed **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN); see the acceptance report. |
| [design/2026-12-17-local-first-group-architecture.md](design/2026-12-17-local-first-group-architecture.md) | The approved local-first page + self-hosted group architecture (dated design record: local-first/no-login principles stand; fixed-host parts were superseded by the 2026-12-18 hostless architecture and page/visual parts by the 2.2.14–2.2.18 page records). |
| [design/2026-12-18-hostless-group-architecture.md](design/2026-12-18-hostless-group-architecture.md) | **APPROVED for implementation 2026-12-18 — Slices 1–5 implemented and merged to `main` at `5ef77ce9`; shipped in the 2.2.1 canary; the hostless migration/cutover (R-2/S5) was executed on 2026-12-20 (vm2 hostless hub `role: node`, group `Local` 3/3).** The operator-chosen hostless (decentralized) group architecture: replicated admin-signed state, direct peer MCP, no fixed group host, 3 admins (hub+9VH+84T), offline recovery anchor, migration/rollback; decisions recorded in §13. |
| [design/2026-12-18-system-design.md](design/2026-12-18-system-design.md) | **System design consolidation (dated design record: written 2026-12-18, candidate closeout 2026-12-19; current-state note at top):** functional and non-functional requirements, core entities, high-level architecture diagrams, API design, deep dives, state flows, boundaries and traceability. Tags mark landed `[L]`, the hostless base `[C]` (merged at `5ef77ce9`, shipped in the 2.2.1 canary, cutover executed 2026-12-20), and the final MCP/UI direction `[F]` (functional code `211a5973`, shipped in the 2.2.1 canary); the 2026-12-20 acceptance is signed accepted canary, PARTIAL / WAIVED (`R-3` NOT RUN). Current release/page/AI-surface state is in `RELEASE.md`, `PRODUCT.md` and `2026-12-28-foolproof-pages.md`. |
| [design/2026-12-17-local-first-acceptance.md](design/2026-12-17-local-first-acceptance.md) | The 2.2.0 host-based acceptance checklist (historical; not executed as the 2.2.0 gate; the hostless candidate has its own checklist below). |
| [design/2026-12-20-next-step-plan.md](design/2026-12-20-next-step-plan.md) | **Historical next-step plan (2026-12-20):** hostless cutover closeout and MCP-first verification, operation-display desktop redesign, data consolidation under the install directory, unattended local authorization, and the evidence/verification matrix. Working plan at that date, not an acceptance record; the current working plan after 2.2.14 is [design/2026-12-27-hardening-plan.md](design/2026-12-27-hardening-plan.md). |
| [design/2026-12-20-data-layout.md](design/2026-12-20-data-layout.md) | **Windows data consolidation (W3; implemented in 2.2.3 and current):** Windows data under `<install>\data` with ACLs, automatic ProgramData migration/verify/rollback, upgrade/uninstall preservation; Linux hub evaluated. The interactive uninstall dialogs, `--install-service` rollback path on a real desktop, and `R-6` visual/a11y sign-off remain unrun. |
| [design/2026-12-27-hardening-plan.md](design/2026-12-27-hardening-plan.md) | **Hardening plan (2026-12-27; Phase 1 delivered in 2.2.15, Phase 2 delivered in 2.2.16, Phase 3 started in 2.2.17):** safety (break-glass A1, approval honesty A2, operator-only plugin mutation A3), acceptance/pilot (B1–B4), current-truth convergence (C1–C5), reliability/verification (D1–D6) and productisation (E1–E4). Not a design approval or acceptance record. |
| [design/2026-12-28-phase2-iteration-plan.md](design/2026-12-28-phase2-iteration-plan.md) | **Post-2.2.15 iteration plan, executed as one release v2.2.16:** attribution, E2a internal signing, the one-task/one-thread page and AI hard contract, page access + rollback, retirement/isolation/transport, and the OWNER items that stay open. |
| [design/2026-12-28-one-task-one-thread.md](design/2026-12-28-one-task-one-thread.md) | **Approved v2.2.16 UI/MCP design:** 2-rail page (工作台/设置), one task/one thread, page-managed DSH connect + invite/QR, and the AI client hard contract (required `X-Summrise-Client-*` headers, running task for work, optional plan, short instructions, executable errors). Its read-only workbench overlay is superseded by [design/2026-12-28-foolproof-pages.md](design/2026-12-28-foolproof-pages.md): the workbench is the task-thread record plus a `本机工具` drawer, and the 2.2.14 desktop view is only an Advanced debug entry. |
| [design/2026-12-28-foolproof-pages.md](design/2026-12-28-foolproof-pages.md) | **Foolproof pages (operator-directed 2026-12-28; 2026-12-29 feedback amendments; shipped in 2.2.18; quiet task thread, browser-language default and clear test tasks in 2.2.19):** one task-thread workbench + `本机工具` (the 2.2.14 workbench only under 高级 → 旧版桌面视图（调试）), a read-only `操作显示` card with `放大` inside a running task, onboarding recommendation + offline-key guidance, consolidated 更新 page (check/restart/rollback, compact no-previous and same-version states), folded device/group details and group-management panel, plain proposal labels and local timestamps, plain-Chinese activity refusals, and a Chinese `本机工具` drawer; §6 (v2.2.19) adds the quiet task thread, browser-language default and `清除测试任务 (N)` + clear-tests route; §7 (v2.2.20) is the task-list ghost fix with no page-shape change. Supersedes the live-view entry and the primary workbench shape in `2026-12-28-one-task-one-thread.md`; evidence in `/home/zss/lf-evidence/foolproof-pages-20261228/`. |
| [design/2026-12-28-ai-access-connect.md](design/2026-12-28-ai-access-connect.md) | **One-button AI access (operator-approved 2026-12-28; shipped in 2.2.18, carried in 2.2.19 and 2.2.20):** 设置 → AI 接入 gives one zero-input `连接 AI` action (this machine, long-lived, operating; auto-copied connection code + QR), one merged `已连接的 AI` list with `断开` (fleet revoke; install-token rotation), and a closed `高级选项` holding the 30-minute read-only connection, manual MCP facts and the approval/emergency-stop reference. Supersedes the page-access interaction in `2026-12-28-one-task-one-thread.md` §5.1; the DSH QR consumer and multi-device picker are deferred. |
| [design/2026-12-28-isolation-and-trust.md](design/2026-12-28-isolation-and-trust.md) | **v2.2.16 isolation/trust and transport record:** fresh per-launch browser profile, operator-installed unsandboxed plugins, page-holder destructive calls opt-in (`member_page_destructive=false` default), and the group transport decision with partition/rejoin/failover notes. |
| [design/2026-12-28-legacy-retirement.md](design/2026-12-28-legacy-retirement.md) | **v2.2.16 legacy retirement inventory:** retained hub-entry/approval-viewer/old-page components, owners, deprecation date and removal gates, plus the `check-no-console` allowlist mapping. |
| [design/2026-12-28-no-powershell-runtime.md](design/2026-12-28-no-powershell-runtime.md) | **v2.2.16 PowerShell-free runtime (Phase 1+2 in 2.2.16; Phase 3 started in 2.2.17):** audit of Windows command-host and other external runtime dependencies; native `summrise-ops` Task Scheduler/SCM/cert/ACL/process/HTTP/browser operations; installer and release-tooling migration; implementation record (§9) and residuals; Phase 3 test-probe migration and legacy console-kit retirement (§9.10). |
| [design/2026-12-29-acceptance-addendum-v2.2.20.md](design/2026-12-29-acceptance-addendum-v2.2.20.md) | **2026-12-29 v2.2.20 acceptance addendum (filled at the 2.2.20 task-list ghost-fix closeout):** replay-marked `/events` tail ignored by AI state, live `operator.tasks_cleared`, authoritative task-list reconciliation, R-3 rerun, device rollback drill and cleanup. Does not rewrite the 2026-12-20 signed record. |
| [design/2026-12-29-acceptance-addendum-v2.2.19.md](design/2026-12-29-acceptance-addendum-v2.2.19.md) | **2026-12-29 v2.2.19 acceptance addendum (filled at the 2.2.19 page-fix closeout):** the quiet task thread, browser-language default, `清除测试任务 (N)` + clear-tests route, release-cleanup ended-test clearing, R-3 rerun, device rollback drill and cleanup. Does not rewrite the 2026-12-20 signed record. |
| [design/2026-12-29-acceptance-addendum.md](design/2026-12-29-acceptance-addendum.md) | **2026-12-29 acceptance addendum (filled at the 2.2.18 page-fix closeout):** the in-task `操作显示` live card, Chinese `本机工具` drawer, same-version rollback state, refreshed page markers, R-3 rerun, device rollback drill and cleanup. Does not rewrite the 2026-12-20 signed record. |
| [design/2026-12-28-acceptance-addendum.md](design/2026-12-28-acceptance-addendum.md) | **2026-12-28 acceptance addendum (filled at the 2.2.17 patch closeout):** the four 2.2.17 fixes and Phase 3 start, the R-3 2.2.17 rerun, the device rollback drill and what remains PARTIAL / WAIVED / OWNER-pending. Does not rewrite the 2026-12-20 signed record. |
| [design/2026-12-27-v2.2.16-acceptance-addendum.md](design/2026-12-27-v2.2.16-acceptance-addendum.md) | **2026-12-27 acceptance addendum (filled at the 2.2.16 closeout):** the 2.2.16 release facts, the re-scoped R-3 rerun (PARTIAL), the hub/device rollback results and the 2.2.16 known defects. Does not rewrite the 2026-12-20 signed record. |
| [design/2026-12-27-acceptance-addendum.md](design/2026-12-27-acceptance-addendum.md) | **2026-12-27 acceptance addendum (filled at the 2.2.15 closeout):** what 2.2.14/2.2.15 prove, the re-scoped `R-3`/B1 entry, break-glass and hub rollback evidence, and what remains PARTIAL / WAIVED / OWNER-pending. Does not rewrite the 2026-12-20 signed record. |
| [PILOT.md](PILOT.md) | **External pilot kit (OWNER B4; not yet run):** the 30-minute script, success metrics, evidence layout, privacy rules and stop conditions; `scripts/pilot-report` turns a run into the metrics table. |
| [../tools/release/README.md](../tools/release/README.md) | **Release helpers (C4):** `tools/release/current-state` validates/renders the current-state facts; `tools/release/prune-evidence` applies the evidence-retention rule. |
| [QUICKSTART.md](QUICKSTART.md) | From an installed device to a first MCP call and a first plugin. |
| [CONNECT-MCP.md](CONNECT-MCP.md) | Connecting an AI client: local `/mcp`, the page's `/api/local/mcp` bridge, the local `/mcp/all` gateway, tokens and the group door status. |
| [PLUGINS.md](PLUGINS.md) | Writing, installing and debugging a plugin; the manifest, protocol and errors. |
| [contracts/](contracts/) | Live machine-read fixtures: `audit-buckets.json`, `layout-contract.json`, `c6-contract-fixture.json`. |

**Final UI/MCP delivery:** [design/2026-12-18-mcp-api.md](design/2026-12-18-mcp-api.md) is the final contract home; the implementation is functional code `211a5973` (candidate HEAD `d4eef5d6`, clippy-clean lint-only) shipped in the operator-directed `v2.2.1` canary (tag `v2.2.1`; release `489217009`) and carried through 2.2.20 (2.2.15 A3 makes `plugins.add`/`remove`/`restart` operator-only: the AI profile is 38 core + 19 full = 57 advertised + 7 operator-only/internal; the page catalogue stays 64). The hostless cutover was executed on 2026-12-20; the 2026-12-20 acceptance is signed **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN). [design/2026-12-19-final-ui-mcp-acceptance.md](design/2026-12-19-final-ui-mcp-acceptance.md) is a historical closeout verification record whose local rows are `PASS`/`PARTIAL`, whose `[R]` rows are `NOT RUN`, and whose overall verdict is **PARTIAL / NOT RELEASABLE** — the 2.2.1 canary did not re-verify any row.

## Operate, build and release

| Document | What it answers |
|---|---|
| [OPERATIONS.md](OPERATIONS.md) | Build, test, install, update, onboard and cut a release; the runbook index. |
| [operations/hostless-migration-runbook.md](operations/hostless-migration-runbook.md) | **Hostless migration/rollback/offline-anchor runbook (slice 5; the cutover was executed on 2026-12-20; kept as the operator record):** hostless migration bundle/genesis, offline anchor, retiring the 2.2.0 host authority and canary MCP workarounds, rollback option (b) and recovery ceremony. |
| [design/2026-12-18-hostless-acceptance-checklist.md](design/2026-12-18-hostless-acceptance-checklist.md) | **Design-time hostless candidate acceptance checklist:** M1–M8 MCP usability gates, migration/rollback gates, O8/O9/O10 and pilot sign-offs. The 2026-12-20 execution/sign-off is recorded in the acceptance report (**accepted canary, PARTIAL / WAIVED**; `R-3` NOT RUN). |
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
| [RELEASE.md](RELEASE.md) | Current release status: **2.2.20 task-list ghost-fix patch release** (tag `v2.2.20` = `475c0616`, release `502181504`, pointer `8e3d70913d79897602b8848217e5826ef33ec8feab459de4ca81c7799e058d03`, rollback 2.2.19, 22 assets, E2a internal-trust signed; hub/devices 2.2.20, group 3/3; acceptance remains accepted canary PARTIAL / WAIVED, `R-3` NOT RUN on 2026-12-20) plus the current tooling/signing notes; the 2.2.19 record is in [history/2026-12-29-v2.2.19-release.md](history/2026-12-29-v2.2.19-release.md) and earlier records in [history/README.md](history/README.md). 2.1.0 draft/tag deleted and the old 2.1.0 finalize/deploy procedures are in git history only. |
| [../examples/plugins/hello/README.md](../examples/plugins/hello/README.md) | The reference plugin. |
| [../examples/plugins/kiln/README.md](../examples/plugins/kiln/README.md) | Optional Kiln plugin example. |

## History archive

The 2026-12-27 C1 current-truth convergence moved the per-release "Prior state" stacks and older
prior records out of the living documents into [history/README.md](history/README.md):

- [history/2026-12-29-v2.2.19-release.md](history/2026-12-29-v2.2.19-release.md) — the 2.2.19
  page-fix current blocks moved from the living documents at the 2.2.20 closeout.
- [history/2026-12-29-v2.2.18-release.md](history/2026-12-29-v2.2.18-release.md) — the 2.2.18
  page-fix current blocks moved from the living documents at the 2.2.19 closeout.
- [history/2026-12-28-v2.2.17-release.md](history/2026-12-28-v2.2.17-release.md) — the 2.2.17
  patch current blocks moved from the living documents at the 2.2.18 closeout.
- [history/2026-12-27-v2.2.16-release.md](history/2026-12-27-v2.2.16-release.md),
  [history/2026-12-27-v2.2.15-release.md](history/2026-12-27-v2.2.15-release.md) and earlier
  release records — the 2.2.19 archive links them; see [history/README.md](history/README.md).
- [history/2026-12-26-release-history.md](history/2026-12-26-release-history.md) — prior release
  blocks and canary records moved from `RELEASE.md` (2.2.13–2.2.0, old release-tooling state).
- [history/2026-12-26-prior-state.md](history/2026-12-26-prior-state.md) — prior-state blocks and
  older records moved from `AGENTS.md`, `README.md`, `docs/PRODUCT.md`, `docs/OPERATIONS.md`,
  `docs/README.md`, `docs/CONNECT-MCP.md` and `docs/QUICKSTART.md` (2.2.13–2.2.1, old 2.2.0 runtime
  notes, old page-shape description).

They are dated records, not current instructions. Add new records there (or in a new dated file
linked from `history/README.md`) and keep at most one current release block in each living document.

## Removed in the 2026-12-17 cleanup

These are no longer in the working tree (use `git log --all -- <path>` / an earlier commit to read
them; they are not current instructions): the dated `docs/design/` records other than the
2026-12-17 three, `docs/superpowers/` (specs, plans, reviews, archive), the per-release notes
`docs/release-notes-*`, `docs/RELEASE-FINALIZE.md`, `docs/ENVIRONMENT.md`, `docs/ux-quality-bar.md`,
`console-runs-t9-report.md`, `round18/`, `.superpowers/`, the old M6 `deploy/` docs/runbooks and
`docs/verification/`. Old page gate/screenshot scripts, one-off perf/proof tools, and old ignored
installer EXEs were also removed; the live `c6-contract-fixture.json` moved to `docs/contracts/`.

**Rule for new docs:** put current truth in a living document and link it here. If a dated record is
needed, keep it short and label its status; move superseded per-release blocks to the history
archive instead of stacking them in current docs; do not reintroduce the retired console/hub-entry
or 2.1.0 procedures as if they were current.
