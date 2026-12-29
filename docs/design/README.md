# Design records

This directory holds the current local-first design pair, the living status/handoff and the
approved hostless group and final UI/MCP design. Current release truth is `v2.2.20` (see
[../RELEASE.md](../RELEASE.md)); the hostless cutover was executed on 2026-12-20 (vm2 hostless hub
`role: node`, group `Local` 3/3) and the 2026-12-20 acceptance is signed **accepted canary,
PARTIAL / WAIVED** (`R-3` NOT RUN). The 2.2.1 canary shipped the hostless base (`5ef77ce9`) and the
final UI/MCP implementation (`211a5973`; candidate HEAD `d4eef5d6`, clippy-clean lint-only), and
that direction is carried through 2.2.14 into 2.2.15 (hardening: break-glass stop/resume,
approval honesty, operator-only plugin mutations, F3 fix, rollback drill, docs split), into 2.2.16
(attribution/trust, mandatory AI-client contract, one-task page, page access, device rollback) and
into 2.2.17 (the four 2.2.16 fixes and the start of Phase 3 cleanup), into 2.2.18 (the foolproof pages and the 2026-12-29 operator-feedback pass: in-task `操作显示` card, Chinese `本机工具` drawer, plain-Chinese refusals, same-version rollback state) and into 2.2.19 (the 2026-12-29 operator-feedback pass: quiet task thread, browser-language default on first visit, `清除测试任务 (N)` + `POST /api/local/operator/tasks/clear-tests {}`, and `release-cleanup` ended-test clearing; no protocol change) and into 2.2.20 (the task-list ghost fix: replay-marked `/events` tail ignored by AI state, live `operator.tasks_cleared`, authoritative task-list reconciliation; no protocol or page-layout change). The earlier dated design records (capability hub,
architecture-of-record, console reviews, v1 notes, landing explorations, forward/rules notes,
program ledger) were removed from the working tree in the 2026-12-17 docs cleanup; they remain in
git history only and are not current instructions. Prior release and prior-state records are in
[../history/README.md](../history/README.md).

## Current design records

- [2026-12-28-phase2-iteration-plan.md](2026-12-28-phase2-iteration-plan.md) — the approved
  post-2.2.15 plan, executed as **one release v2.2.16** (former 2.2.16/2.2.17/2.2.18 workstreams
  in one version); the follow-up patch **v2.2.17** fixed the four defects recorded against 2.2.16
  and started Phase 3; 2.2.18 and 2.2.19 are page-fix patches; 2.2.20 is a task-list fix patch. It records scope, decisions,
  verification and the OWNER items that stay open.
- [2026-12-28-one-task-one-thread.md](2026-12-28-one-task-one-thread.md) — the approved UI/MCP
  design implemented in v2.2.16: 2-rail page (工作台/设置), one task/one thread, read-only live
  workbench overlay, page-managed DSH connect + invite/QR, read-only page and the AI client hard
  contract (required `X-Summrise-Client-*` headers, running task for work, optional plan, short
  instructions and executable errors). Complex calls and page evidence stay in the page.
- [2026-12-28-foolproof-pages.md](2026-12-28-foolproof-pages.md) — the 2026-12-28
  foolproof-pages pass (shipped in 2.2.18; §5 operator-feedback pass), the 2026-12-29 v2.2.19
  pass (§6 quiet task thread, browser-language default, clear test tasks) and the 2026-12-29
  v2.2.20 task-list fix (§7; no page-shape change): one task-thread
  workbench + `本机工具` drawer, read-only `操作显示` card with `放大`, update/rollback states,
  folded device/group details, plain-Chinese refusals; supersedes the one-task-thread workbench
  and live-view entry.
- [2026-12-28-ai-access-connect.md](2026-12-28-ai-access-connect.md) — one-button AI access
  shipped in 2.2.18 and carried in 2.2.19 and 2.2.20: one zero-input `连接 AI` action (connection code + QR),
  one merged `已连接的 AI` list with `断开`, and a closed `高级选项`; supersedes
  one-task-one-thread §5.1.
- [2026-12-28-isolation-and-trust.md](2026-12-28-isolation-and-trust.md) — A4/A5 design and first
  enforcement: fresh per-launch browser profile, operator-installed unsandboxed plugins,
  page-holder destructive calls opt-in (`member_page_destructive=false` default), group
  transport decision and partition/rejoin/failover notes for the pilot.
- [2026-12-28-legacy-retirement.md](2026-12-28-legacy-retirement.md) — retained legacy hub-entry,
  approval-viewer and page-component inventory, owners, deprecation date and removal gates.
- [2026-12-28-no-powershell-runtime.md](2026-12-28-no-powershell-runtime.md) — the v2.2.16
  PowerShell-free runtime design and implementation record (Phase 1+2 implemented in 2.2.16;
  Phase 3 started in 2.2.17: test-probe migration and legacy console-kit retirement, §9.10):
  line-level audit of Windows command-host/runtime dependencies, the native
  `summrise-ops` CLI and library, repair task/health, installer, process-tree/terminal/browser
  changes, operator-tooling migration, verification and residuals.
- [2026-12-28-parking-lot.md](2026-12-28-parking-lot.md) — parked creative/distributed ideas,
  not commitments.
- [2026-12-26-desktop-workbench.md](2026-12-26-desktop-workbench.md) — historical 2.2.14
  read-only desktop AI workbench record: A multi-task / B single-task / C
  failure–disconnect–idle boards, the 320px operations sidebar, live strip, execution film,
  Dock and follow/pin. It amends the AI 工作台 body of the 2.2.8 navigation redesign; the four
  rail destinations and the inline 本机/群组/接入与策略 pages are unchanged. The workbench stood
  in 2.2.15 and was the "展开实时画面" overlay in 2.2.16; since 2.2.18 it is retained only under
  高级 → 旧版桌面视图（调试） ([2026-12-28-foolproof-pages.md](2026-12-28-foolproof-pages.md)).
  Break-glass stop/resume lives outside it (tray/menu + `scripts/operator-stop`), A2 adds
  `approval_ui=0` fast-fail and A3 makes plugin mutations operator-only.
- [2026-12-27-acceptance-addendum.md](2026-12-27-acceptance-addendum.md) — the 2026-12-27
  acceptance addendum filled at the 2.2.15 closeout (re-scoped `R-3`/B1, break-glass, hub rollback
  drill, OWNER items); it does not rewrite the 2026-12-20 signed record. The external pilot kit
  is [../PILOT.md](../PILOT.md).
- [2026-12-27-v2.2.16-acceptance-addendum.md](2026-12-27-v2.2.16-acceptance-addendum.md) — the
  2.2.16 closeout addendum: release facts, re-scoped R-3 rerun (PARTIAL), hub/device rollback
  results and the known defects fixed in 2.2.17.
- [2026-12-28-acceptance-addendum.md](2026-12-28-acceptance-addendum.md) — the 2.2.17 patch
  closeout addendum: the four fixes, Phase 3 start, R-3 2.2.17 rerun, device rollback drill and
  what remains PARTIAL / WAIVED / OWNER-pending.
- [2026-12-29-acceptance-addendum.md](2026-12-29-acceptance-addendum.md) — the 2.2.18 page-fix
  closeout addendum: the in-task `操作显示` live card, Chinese `本机工具` drawer, same-version
  rollback state, refreshed page markers, R-3 2.2.18 rerun, device rollback drill and cleanup.
- [2026-12-29-acceptance-addendum-v2.2.20.md](2026-12-29-acceptance-addendum-v2.2.20.md) — the
  2.2.20 task-list ghost-fix closeout addendum: replay-marked `/events` tail ignored by AI state,
  live `operator.tasks_cleared`, authoritative task-list reconciliation, R-3 2.2.20 rerun, device
  rollback drill and cleanup.
- [2026-12-29-acceptance-addendum-v2.2.19.md](2026-12-29-acceptance-addendum-v2.2.19.md) — the
  2.2.19 page-fix closeout addendum: the quiet task thread, browser-language default,
  `清除测试任务 (N)` + clear-tests route, `release-cleanup` ended-test clearing, R-3 2.2.19 rerun,
  device rollback drill and cleanup.
  None of the addenda rewrites the 2026-12-20 sign-off.
- [2026-12-21-navigation-redesign.md](2026-12-21-navigation-redesign.md) — historical
  navigation redesign record (feature `95336984`; page design completed in v2.2.8): four
  labelled rail destinations, inline pages, local-tools drawer, route table and implementation
  deviations. Its page shape was superseded by the v2.2.18 foolproof pages
  ([2026-12-28-foolproof-pages.md](2026-12-28-foolproof-pages.md)).
- [2026-12-27-hardening-plan.md](2026-12-27-hardening-plan.md) — the 2026-12-27 hardening plan
  (Phase 1 delivered in 2.2.15; Phase 2 delivered in 2.2.16; Phase 3 started in 2.2.17; not a
  design approval or acceptance record).
- [2026-12-17-local-first-group-architecture.md](2026-12-17-local-first-group-architecture.md) —
  the approved local-first page + self-hosted group architecture. Its local-first/no-login
  principles stand; fixed-host parts were superseded by the 2026-12-18 hostless architecture and
  page/visual parts by the 2.2.14–2.2.18 page records. Supersedes the hub-entry/public console
  operator surface of the earlier capability-hub plan.
- [2026-12-17-local-first-acceptance.md](2026-12-17-local-first-acceptance.md) — the 2.2.0 acceptance
  checklist (historical; the 2.2.1 closeout checklist and the 2026-12-20 acceptance supersede its
  status).
- [2026-12-17-local-first-status.md](2026-12-17-local-first-status.md) — the living handoff: the
  2.2.20 release block, what is landed, open defects, known limits and canary boundaries. Its
  older prior blocks are retained history.

## Approved hostless group design (2026-12-18; shipped in the 2.2.1 canary; cutover executed 2026-12-20)

- [2026-12-18-hostless-group-architecture.md](2026-12-18-hostless-group-architecture.md) — the
  operator-approved hostless (decentralized) group architecture: signed record replication,
  direct peer MCP, admin quorum/recovery, presence/audit, migration/rollback. Approved on
  2026-12-18 after independent review and two delta re-checks (no approval blockers); operator
  decisions are recorded in §13 (3 admins = hub+9VH+84T, offline anchor, explicit token scopes,
  pilot-first migration, rollback option b, copy scope, review gates). Slices 1–5 plus the M1–M8 /
  O8/O9/O10 work were implemented, independently reviewed and merged into `main` at `5ef77ce9`
  (2026-12-19; shipped in the 2.2.1 canary). The hostless migration/cutover (R-2/S5) was executed
  on 2026-12-20 (vm2 hostless hub `role: node`, group `Local` 3/3). The real test-group pilot,
  Windows lifecycle and acceptance sign-off remain separate gates (`R-3` NOT RUN; accepted canary,
  PARTIAL / WAIVED). It supersedes fixed-host parts of the approved architecture for the
  post-2.2.0 candidate; `v2.2.0` stays in history for rollback.

## Final UI/MCP contract (2026-12-18; shipped in the 2.2.1 canary: functional code `211a5973`, candidate HEAD `d4eef5d6`, release commit `339c84de`, tag `v2.2.1`; carried through 2.2.14 into 2.2.20; acceptance accepted canary, PARTIAL / WAIVED)

- [2026-12-18-mcp-api.md](2026-12-18-mcp-api.md) — **final MCP/API contract; shipped in the 2.2.1 canary;
  this is a design record, not a release record.** **rewritten 2026-12-19
  under operator decision D11 as the final design** (the earlier faithful English translation and
  annotations A1–A10 are background/superseded). One Task language (Task/Plan/Step/Call/Client/
  Holder; `txn` never visible to AI or page; no old-client compat), events and connections
  first-class (no polling; `ai_detached`; `observe.follow`; page presence from `/events` SSE),
  layered interruption (30-min expiry only last-resort cleanup + capacity eviction), lean AI
  surface (core 38 tools, full adds 19 management = 57 advertised; 7 operator-only/internal —
  `txn.*`, `browser.cast`, `plugins.add/remove/restart` — never advertised and refused on AI
  doors; AI-door-only image blocks/caps with `/mcp/all` 1 MiB frame ceilings and page/legacy raw
  answers), approvals on the target local page, read-only observation,
  pause/takeover/handover, and the Option D **AI-operations workbench** matching the D mockups
  (Chinese chrome originally; English default with a 中/EN switch since 2.2.3; first-visit language follows the browser since 2.2.19; the 2.2.14 AI 工作台
  body is the read-only desktop workbench). `v2.2.0` is untouched. The 2.2.1 closeout checklist
  [2026-12-19-final-ui-mcp-acceptance.md](2026-12-19-final-ui-mcp-acceptance.md) is the
  historical closeout record (local `PASS`/`PARTIAL`, `[R]` rows `NOT RUN`; overall **PARTIAL /
  NOT RELEASABLE**; the 2.2.1 canary did not re-verify any row; the later 2026-12-20 acceptance is
  signed **accepted canary, PARTIAL / WAIVED**, `R-3` NOT RUN), and
  [2026-12-18-system-design.md](2026-12-18-system-design.md) records the final direction as `[F]`
  with traceability to this contract and checklist. The contract's page/AI-operations direction
  amends the page/visual parts of the earlier records; their local-first, no-login and hostless
  rules remain. The living docs (`PRODUCT.md`, `CONNECT-MCP.md`, `ARCHITECTURE.md`,
  `mcp-endpoint.md`, `QUICKSTART.md`, `OPERATIONS.md`, `AGENTS.md` and `RELEASE.md`) carry the
  current 2.2.20 truth; the 2.2.1-canary-era text is history, with prior records in
  [../history/README.md](../history/README.md).

For the product statement see [../PRODUCT.md](../PRODUCT.md); for the full document index see
[../README.md](../README.md).
