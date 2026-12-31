# Documentation

This is the index of the **12 living documents** for Summrise at **v2.2.24** (2026-12-31).
Everything else that used to describe the product, an old release or a superseded design has been
removed from the working tree; read it in **git history** and treat it as a dated snapshot, not
current instruction. External evidence (release runs, acceptance reports) stays under
`/home/zss/lf-evidence/...` and `/mnt/build/...`.

> **Current state.** `v2.2.24` is the published canary pointer: source `main` `20893882`, tag
> `v2.2.24`, release `505128897`, 22 assets, E2a internal-trust signed. It makes operation
> records AI-only: the local page has no create/edit/save control and only views/maintains
> records, the AI writes through `records.save` or `task.end({record})`, and the MCP contract
> asks for the save automatically before `task.end`. The workbench keeps related-record chips
> and a quiet auto-save note. Page work-transaction coverage is 35 tools; page markers are 53
> keys / 50 required (the 2.2.23 rollback table is 56/53). AI surface 49 core + 19 full = 68
> advertised + 8 operator-only/internal (76 registry) unchanged; no protocol, mesh-topology,
> group-state or token-format change and no new AI tool. Hub and both devices (9VH, 84T) are on
> 2.2.24, group `Local` 3/3, rollback target `2.2.23`. Acceptance remains the signed 2026-12-20
> record: **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN on 2026-12-20; the 2.2.24 rerun
> is evidence only, not a new sign-off). Signing/trust is E2a internal trust only; E2b public
> trust is OWNER/open. See [RELEASE.md](RELEASE.md) and
> `/home/zss/lf-evidence/2.2.24-release/EVIDENCE.md`.

## Start here

| Document | What it answers |
|---|---|
| [../README.md](../README.md) | What Summrise is, in one page. |
| [MASTER-DESIGN.md](MASTER-DESIGN.md) | **The single design entry.** Requirements → Core Entities → API Design → High-Level Design (with C4-style context/container and task-sequence diagrams) → Deep Dives → Capacity, plus the 11-step checklist, open gaps and evidence map. |
| [PRODUCT.md](PRODUCT.md) | Canonical product statement: the model, the one local page and the 18 design rules. |
| [ARCHITECTURE.md](ARCHITECTURE.md) | Canonical engineering map: runtime, local page, hostless group, doors, release/trust, repository layout. |
| [RELEASE.md](RELEASE.md) | Release truth: the 2.2.24 release, rollback assets, acceptance boundary, tooling and signing. |
| [OPERATIONS.md](OPERATIONS.md) | Build, test, install, update/rollback, hostless hub and release-cut runbook. |
| [CONNECT-MCP.md](CONNECT-MCP.md) | Client contract: `/mcp` and `/mcp/all`, Task API, tool profiles, events, caps, errors and a quick check. |
| [QUICKSTART.md](QUICKSTART.md) | Short path from an installed machine to a first Task and first plugin. |
| [PROTOCOL-REFERENCE.md](PROTOCOL-REFERENCE.md) | Versioned wire shapes (`device/protocol`). |
| [PLUGINS.md](PLUGINS.md) | Writing, installing and debugging plugins. |
| [../AGENTS.md](../AGENTS.md) | Working rules and current-state pointers for agents and contributors. |
| [../device/README.md](../device/README.md) | The device runtime's workspace members and crate map. |

Supporting live fixtures remain in [contracts/](contracts/): `audit-buckets.json`,
`layout-contract.json` and `c6-contract-fixture.json`. Additional component READMEs
(`../device/desktop-electron/README.md`, `../device/console-logic/README.md`,
`../device/activity-contract/README.md`, `../landing/README.md`, `../tools/release/README.md`,
`../examples/plugins/hello/README.md`, `../examples/plugins/kiln/README.md`) describe the
component they sit in.

Designed page renders for the operation-record flow live in [assets/](assets/):
[operation-records-page.png](assets/operation-records-page.png) (Records dashboard) and
[operation-records-workbench.png](assets/operation-records-workbench.png) (Workbench). They are
HTML→PNG design renders with English copy and synthetic data — not real-device captures — and
are embedded with captions in [MASTER-DESIGN.md §3.13](MASTER-DESIGN.md#313-operation-records-and-repro-loops).

## What was removed, and how to read it

Under the operator decision of 2026-12-30 the scattered design and history records were deleted
from the current tree so a reader or an AI sees one design truth and one set of current
references. Removed paths include `docs/design/`, `docs/history/`, `docs/operations/`,
`docs/MAINTENANCE.md`, `docs/mcp-endpoint.md` and `docs/PILOT.md`. Their current design facts
are folded into [MASTER-DESIGN.md](MASTER-DESIGN.md); the old text remains in **git history**
(`git log --all -- <path>`), and dated evidence remains outside the repo. Do not recreate
parallel design archives or copy old historical blocks back into the living docs.

**Rule for new docs:** put current truth in one of the living documents and update this index
when the set changes. Prefer editing [MASTER-DESIGN.md](MASTER-DESIGN.md) over adding a new
design file. Release records are one current block in [RELEASE.md](RELEASE.md); superseded
blocks stay in git history.
