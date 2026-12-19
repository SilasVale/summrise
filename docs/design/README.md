# Design records

This directory contains the current local-first design pair, its status/handoff, and one hostless
design approved for implementation (2026-12-18; Slice 1 in progress, not yet implemented). The earlier dated
design records (capability hub, architecture-of-record, console reviews, v1 notes, landing
explorations, forward/rules notes, program ledger) were removed from the working tree in the
2026-12-17 docs cleanup; they remain in git history only and are not current instructions.

## Current (2026-12-17)

- [2026-12-17-local-first-group-architecture.md](2026-12-17-local-first-group-architecture.md) —
  the approved local-first page + self-hosted group architecture. Supersedes the hub-entry/public
  console operator surface of the earlier capability-hub plan.
- [2026-12-17-local-first-acceptance.md](2026-12-17-local-first-acceptance.md) — the 2.2.0 acceptance
  checklist (not executed yet).
- [2026-12-17-local-first-status.md](2026-12-17-local-first-status.md) — current implementation
  status, paused work, known defects, canary boundaries and handoff.

## Approved for implementation (2026-12-18; Slice 1 in progress)

- [2026-12-18-hostless-group-architecture.md](2026-12-18-hostless-group-architecture.md) — the
  operator-approved hostless (decentralized) group architecture: signed record replication,
  direct peer MCP, admin quorum/recovery, presence/audit, migration/rollback. Approved on
  2026-12-18 after independent review and two delta re-checks (no approval blockers); operator
  decisions are recorded in §13 (3 admins = hub+9VH+84T, offline anchor, explicit token scopes,
  pilot-first migration, rollback option b, copy scope, review gates). Not yet implemented or
  validated; Slice 1 state core is in progress under its security-review gate. It supersedes
  fixed-host parts of the approved architecture for the post-2.2.0 candidate; the shipped 2.2.0
  runtime/canary stay unchanged.

## Final UI/MCP contract (2026-12-18; delivery in progress — not released)

- [2026-12-18-mcp-api.md](2026-12-18-mcp-api.md) — **final MCP/API contract; delivery in progress
  on branch `final-ui-mcp`; not released and not a release record.** English translation of the
  operator's 2026-12-18 Chinese contract with dated repository annotations: operator-approved
  amendments Q1=C (connection/holder-current task binding + auto ad-hoc task), Q2=B (core/full
  tool profiles), Q3 (image blocks and lower caps), Q4 (interruption: 30 min idle expiry, no
  restart resurrection), D6 (no legacy AI-client compatibility), plus operator-layer, page and
  task-model pins. `v2.2.0` is untouched. The final acceptance checklist
  `2026-12-19-final-ui-mcp-acceptance.md` is proposed in the plan and not yet in the tree. The
  contract's page/AI-operations direction amends the page/visual parts of the earlier records;
  their local-first, no-login and hostless rules remain.

For the product statement see [../PRODUCT.md](../PRODUCT.md); for the full document index see
[../README.md](../README.md).
