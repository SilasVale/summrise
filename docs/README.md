# Documentation

This index lists the documents that describe the product **now**. The 2026-12-17 docs cleanup
removed the old public-console, hub-entry, 2.1.0 and autonomous-loop records from the working tree;
they remain in **git history** only. When a sentence in an old commit or an external note disagrees
with these documents, these documents win.

## Start here — current truth

| Document | What it answers |
|---|---|
| [../README.md](../README.md) | What Summrise is, in one page. |
| [PRODUCT.md](PRODUCT.md) | The canonical product statement: the one sentence, the model, the pillars, the page shape and the design rules. |
| [design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md) | **Current implementation status and handoff**: what landed on `main` (slice 1 `d86a90e8` with the landing deployed `0d46451d…`; slice 2 in the slice-2 commits; **hostless candidate merged to `main` at `5ef77ce9`, not pushed/released**), the 2.2.0 canary record and boundaries, the **final UI/MCP candidate on branch `final-ui-mcp` (local fast-forward merge to `main` completed (`main` == `final-ui-mcp` HEAD (this commit); `origin/main` `6af122a3` and `v2.2.0` `b4bf79e1` untouched; not pushed, not tagged, no release artifact/pointer/mirror/canary/deploy); not pushed/released/verified; closeout handoff above)**, known defects and next steps. |
| [design/2026-12-18-mcp-api.md](design/2026-12-18-mcp-api.md) | **Final UI/MCP design and contract home (rewritten 2026-12-19 under operator decision D11; candidate implemented on branch `final-ui-mcp`; local fast-forward merge to `main` completed (`main` == `final-ui-mcp` HEAD (this commit); `origin/main` `6af122a3` and `v2.2.0` `b4bf79e1` untouched; not pushed, not tagged, no release artifact/pointer/mirror/canary/deploy); not pushed, released or verified; not a release record).** One Task language (Task/Plan/Step/Call/Client/Holder; `txn` never visible to AI or page), Task API, events and connections first-class (no polling, `ai_detached`, `observe.follow`), lean AI surface (core 38 tools, full adds 22 management; 4 internal never advertised and refused on AI doors; AI-door-only image blocks/caps with `/mcp/all` 1 MiB frame ceilings; page/legacy raw), approvals on the target local page, read-only observation, pause/takeover/handover, the Option D Chinese AI-operations page and security invariants. D1–D11 decisions: `/mnt/build/lanes24/lf-evidence/final-ui-mcp/design/DECISIONS.md`; the earlier faithful translation and annotations A1–A10 are background. |
| [design/2026-12-19-final-ui-mcp-acceptance.md](design/2026-12-19-final-ui-mcp-acceptance.md) | **Final UI/MCP acceptance checklist (closeout):** 36 rows from the final contract/design (page, Task API, binding, approvals, observation, pause/takeover/handover, visual system, boundary, real-machine rows), FR map, evidence conventions and release boundary. Rows were filled 2026-12-19 from recorded evidence — local rows `PASS`/`PARTIAL` with named evidence paths, `[R]` rows and operator sign-off `NOT RUN — separate gate`; overall **PARTIAL / NOT RELEASABLE**. Final fill applied 2026-12-19: final code commit `211a5973`, local fast-forward merge complete (`main` == `final-ui-mcp` HEAD (this commit); `origin/main` `6af122a3` and `v2.2.0` `b4bf79e1` untouched; not pushed/tagged/no release artifact/pointer/mirror/canary/deploy); C1 real-device page PASS (`b2207c32`); H2 migration/F1–F2 `f9ff50f6`, F4 short terminal-page UTF-8 `211a5973`, monolith baseline `d00589e1`, test-only clippy `affa17ea`, workspace clippy-clean `d4eef5d6` (candidate HEAD), clippy 62→0 (`clippy-after-fix.log`), observe/mod.rs 2026→cap 2030; clean-tree gate at `d4eef5d6`: `gates/final-gate/device-full-clippy.log` — `FINAL_GATE_EXIT=0`, END 17:39:26, **2717 passed / 0 failed / 1 ignored** (previous gate at `211a5973`: `device-full-final.log`, 2717 passed / 0 failed / 1 ignored, exit 0). |
| [design/2026-12-17-local-first-group-architecture.md](design/2026-12-17-local-first-group-architecture.md) | The approved local-first page + self-hosted group architecture. |
| [design/2026-12-18-hostless-group-architecture.md](design/2026-12-18-hostless-group-architecture.md) | **APPROVED for implementation 2026-12-18 — candidate Slices 1–5 implemented on branch `mcp-ux` under independent review/integration; not released or deployed.** The operator-chosen hostless (decentralized) group architecture: replicated admin-signed state, direct peer MCP, no fixed group host, 3 admins (hub+9VH+84T), offline recovery anchor, migration/rollback; decisions recorded in §13. |
| [design/2026-12-18-system-design.md](design/2026-12-18-system-design.md) | **System design consolidation (2026-12-18, updated 2026-12-19):** functional and non-functional requirements, core entities, high-level architecture diagrams, API design, deep dives, state flows, boundaries and traceability. Tags mark landed `[L]`, the hostless candidate merged to `main` `[C]` (not released), and the final MCP/UI direction `[F]` (implementation in progress on `final-ui-mcp`; not merged/released/verified). |
| [design/2026-12-17-local-first-acceptance.md](design/2026-12-17-local-first-acceptance.md) | The 2.2.0 host-based acceptance checklist (not executed yet); the hostless candidate has its own draft checklist below. |
| [QUICKSTART.md](QUICKSTART.md) | From an installed device to a first MCP call and a first plugin. |
| [CONNECT-MCP.md](CONNECT-MCP.md) | Connecting an AI client: local `/mcp`, the page's `/api/local/mcp` bridge, the local `/mcp/all` gateway, tokens and the group door status. |
| [PLUGINS.md](PLUGINS.md) | Writing, installing and debugging a plugin; the manifest, protocol and errors. |
| [contracts/](contracts/) | Live machine-read fixtures: `audit-buckets.json`, `layout-contract.json`, `c6-contract-fixture.json`. |

**Final UI/MCP delivery:** [design/2026-12-18-mcp-api.md](design/2026-12-18-mcp-api.md) is the final contract home; the candidate is implemented on branch `final-ui-mcp` (base `main` `13eac27c`, contract `affa75ac`); **local fast-forward merge of `main` from `13eac27c` to this final candidate HEAD is complete (`main` == `final-ui-mcp` HEAD; `origin/main` `6af122a3` and `v2.2.0` `b4bf79e1` untouched; not pushed, not tagged, no release artifact/pointer/mirror/canary/deploy); not pushed, tagged, released or verified**; `v2.2.0` is untouched. The docs in this index (PRODUCT, CONNECT-MCP, ARCHITECTURE, mcp-endpoint, QUICKSTART, OPERATIONS, AGENTS, RELEASE, status, system design) were reconciled to the final direction by the docs lane and mark delivery as in progress; [design/2026-12-19-final-ui-mcp-acceptance.md](design/2026-12-19-final-ui-mcp-acceptance.md) is a **draft checklist whose rows are all `NOT RUN — verification pending`**. A later closeout lane flips landed/verified status when the gates and independent reviews actually run.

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
| [RELEASE.md](RELEASE.md) | Current release status: 2.2.0 published canary and its recorded incident/defects; the hostless candidate merged to `main` (`5ef77ce9`) is **not released**; final UI/MCP candidate is on `final-ui-mcp` (local fast-forward merge to `main` completed (`main` == `final-ui-mcp` HEAD (this commit); `origin/main` `6af122a3` and `v2.2.0` `b4bf79e1` untouched; not pushed, not tagged, no release artifact/pointer/mirror/canary/deploy); **not pushed/released**); 2.1.0 draft/tag deleted and the old 2.1.0 finalize/deploy procedures are in git history only. |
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
