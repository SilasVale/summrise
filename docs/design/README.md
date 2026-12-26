# Design records

This directory contains the current local-first design pair, its status/handoff, the approved
hostless design and the final UI/MCP contract shipped in the operator-directed 2.2.1 canary
(release commit `339c84de`, tag `v2.2.1`; functional final code `211a5973`, candidate HEAD `d4eef5d6`
(clippy-clean lint-only); hostless cutover not executed; acceptance PARTIAL / NOT RELEASABLE,
`R-1`..`R-6` NOT RUN; see [../RELEASE.md](../RELEASE.md)). The earlier dated
design records (capability hub, architecture-of-record, console reviews, v1 notes, landing
explorations, forward/rules notes, program ledger) were removed from the working tree in the
2026-12-17 docs cleanup; they remain in git history only and are not current instructions.

## Current (2026-12-17)

- [2026-12-26-desktop-workbench.md](2026-12-26-desktop-workbench.md) — the 2.2.14 read-only desktop
  AI workbench: A multi-task / B single-task / C failure–disconnect–idle boards, the 320px
  operations sidebar, live strip, execution film, Dock, follow/pin, and the removal of every
  human-control entry from the workbench. It amends the AI 工作台 body of the 2.2.8 navigation
  redesign; the four rail destinations and the inline 本机/群组/接入与策略 pages are unchanged.
- [2026-12-17-local-first-group-architecture.md](2026-12-17-local-first-group-architecture.md) —
  the approved local-first page + self-hosted group architecture. Supersedes the hub-entry/public
  console operator surface of the earlier capability-hub plan.
- [2026-12-17-local-first-acceptance.md](2026-12-17-local-first-acceptance.md) — the 2.2.0 acceptance
  checklist (historical; the 2.2.1 canary record and closeout acceptance checklist supersede its status).
- [2026-12-17-local-first-status.md](2026-12-17-local-first-status.md) — current implementation
  status, paused work, known defects, canary boundaries and handoff.

## Approved for implementation (2026-12-18; shipped in the 2.2.1 canary, hostless cutover not executed)

- [2026-12-18-hostless-group-architecture.md](2026-12-18-hostless-group-architecture.md) — the
  operator-approved hostless (decentralized) group architecture: signed record replication,
  direct peer MCP, admin quorum/recovery, presence/audit, migration/rollback. Approved on
  2026-12-18 after independent review and two delta re-checks (no approval blockers); operator
  decisions are recorded in §13 (3 admins = hub+9VH+84T, offline anchor, explicit token scopes,
  pilot-first migration, rollback option b, copy scope, review gates). Slices 1–5 plus the M1–M8 /
  O8/O9/O10 work were implemented, independently reviewed and merged into `main` at `5ef77ce9`
  (2026-12-19; shipped in the 2.2.1 canary, **hostless cutover not executed**; vm2 runs 2.2.1 in
  legacy host mode). The real test-group pilot, `Local` cutover, real-browser joined-group run,
  Windows lifecycle and acceptance sign-off remain separate gates. It supersedes fixed-host parts
  of the approved architecture for the post-2.2.0 candidate; `v2.2.0` stays in history for rollback.

## Final UI/MCP contract (2026-12-18; shipped in the 2.2.1 canary: functional code `211a5973`, candidate HEAD `d4eef5d6`, release commit `339c84de`, tag `v2.2.1`; hostless cutover not executed; acceptance PARTIAL / NOT RELEASABLE)

- [2026-12-18-mcp-api.md](2026-12-18-mcp-api.md) — **final MCP/API contract; shipped in the 2.2.1 canary;
  this is a design record, not a release record.** **rewritten 2026-12-19
  under operator decision D11 as the final design** (the earlier faithful English translation and
  annotations A1–A10 are background/superseded). One Task language (Task/Plan/Step/Call/Client/
  Holder; `txn` never visible to AI or page; no old-client compat), events and connections
  first-class (no polling; `ai_detached`; `observe.follow`; page presence from `/events` SSE),
  layered interruption (30-min expiry only last-resort cleanup + capacity eviction), lean AI
  surface (core 38 tools, full adds 22 management, `txn.*`/`browser.cast` never advertised and
  refused on AI doors, AI-door-only image blocks/caps with `/mcp/all` 1 MiB frame ceilings and
  page/legacy raw answers), approvals on the target local page, read-only observation,
  pause/takeover/handover, and the Option D **Chinese AI-operations workbench** matching the D
  mockups. `v2.2.0` is untouched. The final acceptance checklist
  [2026-12-19-final-ui-mcp-acceptance.md](2026-12-19-final-ui-mcp-acceptance.md) is the closeout
  record (local `PASS`/`PARTIAL`, `[R]` rows `NOT RUN`; overall **PARTIAL / NOT RELEASABLE**;
  the 2.2.1 canary did not re-verify any row), and
  [2026-12-18-system-design.md](2026-12-18-system-design.md) records the final direction as `[F]`
  with traceability to this contract and checklist. The contract's page/AI-operations direction
  amends the page/visual parts of the earlier records; their local-first, no-login and hostless
  rules remain. The living docs were updated for the 2.2.1 canary: `PRODUCT.md`, `CONNECT-MCP.md`,
  `ARCHITECTURE.md`, `mcp-endpoint.md`, `QUICKSTART.md`, `OPERATIONS.md`, `AGENTS.md` and
  `RELEASE.md` record the 2.2.1 canary, the hostless cutover not executed, and acceptance
  PARTIAL / NOT RELEASABLE.

For the product statement see [../PRODUCT.md](../PRODUCT.md); for the full document index see
[../README.md](../README.md).
