# Documentation

This index lists the documents that describe the product **now**. The 2026-12-17 docs cleanup
removed the old public-console, hub-entry, 2.1.0 and autonomous-loop records from the working tree;
they remain in **git history** only. When a sentence in an old commit or an external note disagrees
with these documents, these documents win.

> **2026-12-27 current state (v2.2.15).** `v2.2.15` is the published hardening release and live
> canary pointer: source `main` `515e8bfa118dd753785aff6ceac35a5e7a20def5`, tag `v2.2.15`, release `498685274`, source CI
> `51978029598` (attempt 1, all five jobs success, 16:50:20–17:12:22Z, run completed 17:12:23Z), installer `51980755738` (attempt 1, both jobs success, Linux hub/broker/relay 17:12:52–17:18:09Z and Windows installer 17:18:11–17:42:23Z, run completed 17:42:23Z, 22 assets in the draft release bundle); pointer
> `48730d3a814941aa5f06be563e7850f910a2f78bf08fb172e3bf83e8c561eafe` (605 bytes; previous `a2eb67618c251d40bee779290eac30db09c22d99450f264cd3f0f2375ae674b3`; rollback
> **`2.2.14`**, with 2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4 also retained; `verify-release`
> **67 PASS / 0 FAIL, VERDICT=PASS**). It ships on the 2.2.14 read-only desktop workbench: break-glass stop/resume
> outside the workbench (desktop tray/menu + `scripts/operator-stop`), approval honesty
> (`approval_ui=0`; an Ask fails fast with `approval_unavailable` when only non-approval viewers
> are connected; a legacy approval-capable viewer keeps the flow), operator-only plugin mutations
> (AI profile 38 core + 19 full = 57 advertised + 7 operator-only/internal; page catalogue 64;
> unsandboxed install warning), the F3 upgrade-probe fix (probe skips `chrome-profile`; the rollout
> no longer pre-stops the browser), a pinned page-test TZ, Windows real-browser smoke, the hub
> rollback drill and the current/history docs split. No MCP protocol-version, group-state,
> data-layout or token-format migration; no new dependency or DSH restart; older tokens keep their
> signed snapshots. Hub on 2.2.15 `role: node`, group `Local` 3/3; 9VH/84T on 2.2.15 with
> `<install>\data` preserved and `previous=2.2.14`. Acceptance remains **accepted
> canary, PARTIAL / WAIVED** (`R-3` NOT RUN on 2026-12-20); the
> [2026-12-27 addendum](design/2026-12-27-acceptance-addendum.md) records the re-scoped `R-3`/B1
> entry (`R3_STATUS`: PARTIAL), the hub rollback drill (`ROLLBACK_STATUS`: PASS)
> and the open OWNER items, and is not a new sign-off. Evidence: `/mnt/build/lanes24/lf-evidence/2.2.15-hardening/`; the 2.2.14 release
> record is [history/2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md);
> 2.2.13 and earlier records remain in [history/README.md](history/README.md).

## Start here — current truth

| Document | What it answers |
|---|---|
| [../README.md](../README.md) | What Summrise is, in one page. |
| [PRODUCT.md](PRODUCT.md) | The canonical product statement: the one sentence, the model, the pillars, the page shape and the design rules. |
| [design/2026-12-21-navigation-redesign.md](design/2026-12-21-navigation-redesign.md) | **Navigation redesign (operator-approved 2026-12-21, feature `95336984`; page design completed and released in v2.2.8, 2026-12-22; the AI 工作台 body is amended by the 2.2.14 read-only desktop workbench):** four labelled rail destinations — AI 工作台 · 本机 · 群组 (only while joined) · 接入与策略 — with 本机 (工具/机器), 群组 (总览/机器/活动) and 接入与策略 as inline pages, the local-tools right drawer, the route table, page scope and implementation deviations (editable memory, remote read-only notice, real-data-only machine cards, 群组/接入 audit source limit), and verification/evidence. |
| [design/2026-12-17-local-first-status.md](design/2026-12-17-local-first-status.md) | **Current implementation status and handoff:** the 2.2.15 release block (hardening; the 2.2.14 read-only desktop workbench stands), what landed on `main`, open defects and known limits, and the acceptance boundary — **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN); the hostless cutover was executed on 2026-12-20 (vm2 `role: node`, group `Local` 3/3). The older release blocks below the 2.2.15 block are retained history. |
| [design/2026-12-18-mcp-api.md](design/2026-12-18-mcp-api.md) | **Final UI/MCP design and contract home (rewritten 2026-12-19 under operator decision D11; implemented at `211a5973`, candidate HEAD `d4eef5d6`; shipped in the 2.2.1 canary and carried through 2.2.15; not a release record).** One Task language (Task/Plan/Step/Call/Client/Holder; `txn` never visible to AI or page), Task API, events and connections first-class (no polling, `ai_detached`, `observe.follow`), lean AI surface (core 38 tools, full adds 19 management = 57 advertised; 7 operator-only/internal — `txn.*`, `browser.cast`, `plugins.add/remove/restart` — never advertised and refused on AI doors; AI-door-only image blocks/caps with `/mcp/all` 1 MiB frame ceilings; page/legacy raw), approvals on the target local page (A2: the 2.2.14+ page declares `approval_ui=0`; an Ask with only non-approval viewers fails fast `approval_unavailable`; a legacy approval-capable viewer keeps the flow), read-only observation, pause/takeover/handover, the Option D AI-operations page and security invariants. D1–D11 decisions: `/mnt/build/lanes24/lf-evidence/final-ui-mcp/design/DECISIONS.md`; the earlier faithful translation and annotations A1–A10 are background. |
| [design/2026-12-19-final-ui-mcp-acceptance.md](design/2026-12-19-final-ui-mcp-acceptance.md) | **Historical 2.2.1 closeout acceptance checklist (verification record):** 36 rows from the final contract/design (page, Task API, binding, approvals, observation, pause/takeover/handover, visual system, boundary, real-machine rows), FR map, evidence conventions and release boundary. Rows were filled 2026-12-19 from recorded evidence — local rows `PASS`/`PARTIAL` with named evidence paths, `[R]` rows and operator sign-off `NOT RUN — separate gate`; overall **PARTIAL / NOT RELEASABLE**. The 2.2.1 canary note: the operator-directed canary was published/deployed; it did not re-verify any row, `R-1`..`R-6` remain NOT RUN. The later 2026-12-20 acceptance is signed **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN); see the acceptance report. |
| [design/2026-12-17-local-first-group-architecture.md](design/2026-12-17-local-first-group-architecture.md) | The approved local-first page + self-hosted group architecture. |
| [design/2026-12-18-hostless-group-architecture.md](design/2026-12-18-hostless-group-architecture.md) | **APPROVED for implementation 2026-12-18 — Slices 1–5 implemented and merged to `main` at `5ef77ce9`; shipped in the 2.2.1 canary; the hostless migration/cutover (R-2/S5) was executed on 2026-12-20 (vm2 hostless hub `role: node`, group `Local` 3/3).** The operator-chosen hostless (decentralized) group architecture: replicated admin-signed state, direct peer MCP, no fixed group host, 3 admins (hub+9VH+84T), offline recovery anchor, migration/rollback; decisions recorded in §13. |
| [design/2026-12-18-system-design.md](design/2026-12-18-system-design.md) | **System design consolidation (2026-12-18, updated 2026-12-19):** functional and non-functional requirements, core entities, high-level architecture diagrams, API design, deep dives, state flows, boundaries and traceability. Tags mark landed `[L]`, the hostless base `[C]` (merged at `5ef77ce9`, shipped in the 2.2.1 canary, cutover executed 2026-12-20), and the final MCP/UI direction `[F]` (functional code `211a5973`, shipped in the 2.2.1 canary); the 2026-12-20 acceptance is signed accepted canary, PARTIAL / WAIVED (`R-3` NOT RUN). |
| [design/2026-12-17-local-first-acceptance.md](design/2026-12-17-local-first-acceptance.md) | The 2.2.0 host-based acceptance checklist (historical; not executed as the 2.2.0 gate; the hostless candidate has its own checklist below). |
| [design/2026-12-20-next-step-plan.md](design/2026-12-20-next-step-plan.md) | **Historical next-step plan (2026-12-20):** hostless cutover closeout and MCP-first verification, operation-display desktop redesign, data consolidation under the install directory, unattended local authorization, and the evidence/verification matrix. Working plan at that date, not an acceptance record; the current working plan after 2.2.14 is [design/2026-12-27-hardening-plan.md](design/2026-12-27-hardening-plan.md). |
| [design/2026-12-20-data-layout.md](design/2026-12-20-data-layout.md) | **Windows data consolidation (W3; implemented in 2.2.3 and current):** Windows data under `<install>\data` with ACLs, automatic ProgramData migration/verify/rollback, upgrade/uninstall preservation; Linux hub evaluated. The interactive uninstall dialogs, `--install-service` rollback path on a real desktop, and `R-6` visual/a11y sign-off remain unrun. |
| [design/2026-12-27-hardening-plan.md](design/2026-12-27-hardening-plan.md) | **Hardening plan (2026-12-27; Phase 1 delivered in 2.2.15, Phase 2 open):** safety (break-glass A1, approval honesty A2, operator-only plugin mutation A3), acceptance/pilot (B1–B4), current-truth convergence (C1–C5), reliability/verification (D1–D6) and productisation (E1–E4). Not a design approval or acceptance record. |
| [design/2026-12-28-phase2-iteration-plan.md](design/2026-12-28-phase2-iteration-plan.md) | **Post-2.2.15 iteration plan, executed as one release v2.2.16:** attribution, E2a internal signing, the one-task/one-thread page and AI hard contract, page access + rollback, retirement/isolation/transport, and the OWNER items that stay open. |
| [design/2026-12-28-one-task-one-thread.md](design/2026-12-28-one-task-one-thread.md) | **Approved v2.2.16 UI/MCP design:** 2-rail page (工作台/设置), one task/one thread, read-only workbench overlay, page-managed DSH connect + invite/QR, and the AI client hard contract (required `X-Summrise-Client-*` headers, running task for work, optional plan, short instructions, executable errors). |
| [design/2026-12-28-isolation-and-trust.md](design/2026-12-28-isolation-and-trust.md) | **v2.2.16 isolation/trust and transport record:** fresh per-launch browser profile, operator-installed unsandboxed plugins, page-holder destructive calls opt-in (`member_page_destructive=false` default), and the group transport decision with partition/rejoin/failover notes. |
| [design/2026-12-28-legacy-retirement.md](design/2026-12-28-legacy-retirement.md) | **v2.2.16 legacy retirement inventory:** retained hub-entry/approval-viewer/old-page components, owners, deprecation date and removal gates, plus the `check-no-console` allowlist mapping. |
| [design/2026-12-28-no-powershell-runtime.md](design/2026-12-28-no-powershell-runtime.md) | **v2.2.16 PowerShell-free runtime (implemented in 2.2.16, Phase 3 optional):** audit of Windows command-host and other external runtime dependencies; native `summrise-ops` Task Scheduler/SCM/cert/ACL/process/HTTP/browser operations; installer and release-tooling migration; implementation record (§9) and residuals. |
| [design/2026-12-27-acceptance-addendum.md](design/2026-12-27-acceptance-addendum.md) | **2026-12-27 acceptance addendum (filled at the 2.2.15 closeout):** what 2.2.14/2.2.15 prove, the re-scoped `R-3`/B1 entry, break-glass and hub rollback evidence, and what remains PARTIAL / WAIVED / OWNER-pending. Does not rewrite the 2026-12-20 signed record. |
| [PILOT.md](PILOT.md) | **External pilot kit (OWNER B4; not yet run):** the 30-minute script, success metrics, evidence layout, privacy rules and stop conditions; `scripts/pilot-report` turns a run into the metrics table. |
| [../tools/release/README.md](../tools/release/README.md) | **Release helpers (C4):** `tools/release/current-state` validates/renders the current-state facts; `tools/release/prune-evidence` applies the evidence-retention rule. |
| [QUICKSTART.md](QUICKSTART.md) | From an installed device to a first MCP call and a first plugin. |
| [CONNECT-MCP.md](CONNECT-MCP.md) | Connecting an AI client: local `/mcp`, the page's `/api/local/mcp` bridge, the local `/mcp/all` gateway, tokens and the group door status. |
| [PLUGINS.md](PLUGINS.md) | Writing, installing and debugging a plugin; the manifest, protocol and errors. |
| [contracts/](contracts/) | Live machine-read fixtures: `audit-buckets.json`, `layout-contract.json`, `c6-contract-fixture.json`. |

**Final UI/MCP delivery:** [design/2026-12-18-mcp-api.md](design/2026-12-18-mcp-api.md) is the final contract home; the implementation is functional code `211a5973` (candidate HEAD `d4eef5d6`, clippy-clean lint-only) shipped in the operator-directed `v2.2.1` canary (tag `v2.2.1`; release `489217009`) and carried through 2.2.15 (2.2.15 A3 makes `plugins.add`/`remove`/`restart` operator-only: the AI profile is 38 core + 19 full = 57 advertised + 7 operator-only/internal; the page catalogue stays 64). The hostless cutover was executed on 2026-12-20; the 2026-12-20 acceptance is signed **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN). [design/2026-12-19-final-ui-mcp-acceptance.md](design/2026-12-19-final-ui-mcp-acceptance.md) is a historical closeout verification record whose local rows are `PASS`/`PARTIAL`, whose `[R]` rows are `NOT RUN`, and whose overall verdict is **PARTIAL / NOT RELEASABLE** — the 2.2.1 canary did not re-verify any row.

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
| [RELEASE.md](RELEASE.md) | Current release status: **2.2.15 hardening canary** (tag `v2.2.15` = `515e8bfa`, release `498685274`, pointer `48730d3a814941aa5f06be563e7850f910a2f78bf08fb172e3bf83e8c561eafe`, rollback 2.2.14, 22 assets, unsigned R1/D2; hub/devices 2.2.15, group 3/3; acceptance remains accepted canary PARTIAL / WAIVED, `R-3` NOT RUN on 2026-12-20) plus the current tooling/signing notes; the 2.2.14 record is in [history/2026-12-26-v2.2.14-release.md](history/2026-12-26-v2.2.14-release.md) and earlier records in [history/2026-12-26-release-history.md](history/2026-12-26-release-history.md). 2.1.0 draft/tag deleted and the old 2.1.0 finalize/deploy procedures are in git history only. |
| [../examples/plugins/hello/README.md](../examples/plugins/hello/README.md) | The reference plugin. |
| [../examples/plugins/kiln/README.md](../examples/plugins/kiln/README.md) | Optional Kiln plugin example. |

## History archive

The 2026-12-27 C1 current-truth convergence moved the per-release "Prior state" stacks and older
prior records out of the living documents into [history/README.md](history/README.md):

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
