# Summrise — Master Design (v2.2.24, 2026-12-31)

**One consolidated system design for the local-first AI-operations machine.** This document is the
single design entry point for Summrise at the **v2.2.24 canary** (2026-12-31) and the design half of
the final 12-file living documentation set. The older design, status, history, operations and pilot
records were removed from the current tree under the 2026-12-30 operator decision; git history
preserves them and the external evidence roots remain the evidence. This file is the map, the current contract summary and the design rationale in
one place.

## What this document is / how to use it

- **What it is.** A self-contained English design document structured after the **Hello Interview
  Delivery Framework**: 1 Requirements, 2 Core Entities, 3 API Design, 4 High-Level Design,
  5 Deep Dives, 6 Capacity Estimation. It records the **current** design at the v2.2.24 snapshot,
  with the decisions, trade-offs, failure modes and verification that matter.
- **What it is not.** It is not a release record and not a new acceptance sign-off. Release truth is
  `docs/RELEASE.md` in the repository plus the release evidence root; the living docs carry the
  2.2.24 current block and the release evidence is complete in
  `/home/zss/lf-evidence/2.2.24-release/EVIDENCE.md`. The acceptance
  truth remains the **2026-12-20 signed record**
  (`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`); the earlier dated addenda are
  in git history.
- **Where the facts come from.** Repository `/home/zss/summrise-product` at tag `v2.2.24`
  (`20893882cab16f47ea46cdf9082b56274b7e98c8`), the 2.2.24 release evidence
  `/home/zss/lf-evidence/2.2.24-release/` (source/installer CI, artifact, candidate, finalize,
  verify, hub, rollout, Files, D2, live verify, auto-record, records/loops probe, rollback, R-3
  and cleanup
  logs/JSON). The snapshot inside the release evidence root is **2026-12-31 +08**; the release
  evidence is complete in `/home/zss/lf-evidence/2.2.24-release/EVIDENCE.md`. The docs closeout was
  executed afterwards: this document and the 2.2.24 living-doc blocks. The 2.2.23 release evidence
  (`/home/zss/lf-evidence/2.2.23-release/`, the rollback target), the 2.2.22 release evidence
  (`2.2.22-release/`), the 2.2.21 local-tools/release evidence (`2.2.21-local-tools/`,
  `2.2.21-release/`) and the 2026-12-30 removal of the old doc tree are historical; earlier dated
  design, status and acceptance-addendum records are cited only as historical records in git
  history.
- **Conventions.** Repository paths are relative to `/home/zss/summrise-product`; evidence paths are
  absolute. Line numbers are approximate for the snapshot. No token, key, password or secret is
  reproduced; restricted files in the evidence root are referenced only. UI labels appear in Chinese
  with an English gloss where useful.
- **If two docs disagree.** This document states the resolved current fact and names the stale text;
  the full conflict list is in the companion `NOTES.md` in the evidence root. Where the operator's
  v2.2.24 request and the repo docs differ on the current release, this document follows the
  verified evidence root and says so explicitly.
- **Suggested reading paths.** 15 minutes: *Current status*, *1 Requirements*, *2 Core Entities*,
  *4 High-Level Design*. Changing a contract: *3 API Design* plus the relevant *5 Deep Dive* and the
  *How to verify* map. Changing the page: *5(a)–5(c)* and §4.3/§4.7. Capacity or a new feature:
  *6 Capacity Estimation* and *Open gaps / known limits*.
- **Status labels.** `[CURRENT]` shipped / current at the snapshot; `[HISTORICAL]` retained record;
  `[OPEN]` known limit or OWNER item; `[PROPOSED / PARKED]` not committed. Release work still in
  flight is named in *Current status* rather than labelled. Anything called proposed is labelled;
  everything else is implemented or documented as a constraint.

**Framework and diagram note.** The operator asked which system-design frameworks exist and whether
to keep Hello Interview. This master keeps the **six-phase Hello Interview Delivery Framework** as
the skeleton: it fits a contract-heavy, systems product and makes the requirements → entities →
contracts → architecture → decisions → limits story readable in one sitting. The High-Level Design
diagrams are deliberately **C4-style** at two levels — **System Context** and **Container** — not a
full C4 model (no component/code diagrams). Mermaid is used for the primary diagrams and a compact
ASCII fallback is provided so they render in plain Markdown. Other frameworks (for example 4+1
views, C4 alone, or arc42) are not adopted as the master skeleton; their concerns are represented
inside the six phases. Sequence diagrams show one task's request flow; entity diagrams live in
Phase 2. No new component is invented by a diagram: every node maps to a named tree or binary in
`docs/ARCHITECTURE.md` and the 2.2.24 evidence.

## 11-step execution checklist

The six-phase Hello Interview spine above is the document structure. This checklist is the
alternate execution and traceability view: each step maps to where the material lives here, so a
reader can audit coverage without changing the spine.

| # | Step | Where it is in this master |
|---|---|---|
| 1 | Functional requirements | §1.3 (FR-1..FR-14), §1.4 (operator UX), §1.6 (MUST / WON'T) |
| 2 | Non-functional requirements | §1.5 (NFR-1..NFR-11), §6 (caps and what they do not establish) |
| 3 | Assumptions & capacity | §1.2 (actors, environment and constraints), §6.1–6.3 |
| 4 | Core entities | §2.1 (entity table), §2.3 (ownership/authority) |
| 5 | API design | §3 (doors, hard contract, Task API, tools, events/approvals/operator, page/group APIs, files, output caps, update/rollback, error catalogue) |
| 6 | Data model / storage | §2.1–2.2 (entities and relationships), §3.8–3.10 (files, output, update state), §4.2 (containers), §4.4 (device runtime, journal/audit, one-writer rules) |
| 7 | High-level design | §4.1 (C4-style context), §4.2 (C4-style container), §4.3 (page IA), §4.4 (device runtime), §4.5 (hostless group), §4.6 (release/trust chain), §4.7 (one-task request flow), §4.8 (trust boundaries) |
| 8 | Deep dives | §5.1–5.7 (decision, alternatives, trade-offs, failure modes, how verified) |
| 9 | Scalability & bottlenecks | §6.1–6.2 (enforced caps, bounded queues, replay/viewers, page bundle), §3.5/§3.9 (observation and answer limits), §5.2/§5.3 (reconciliation and paging bounds) |
| 10 | Reliability / security / observability | §1.5 (NFRs), §3.11 (closed error catalogue), §4.8 (trust boundaries), §5.4 (trust/attribution/policy), §5.6 (update/rollback), §4.7 and §5.2 (events/recovery) |
| 11 | Trade-offs & wrap-up | §5 (trade-offs/failure modes), §6 (what is not specified), *Open gaps / known limits*, *How to verify / evidence map*, `NOTES.md` |

## Current status at a glance (2026-12-31, v2.2.24, acceptance boundary)

**Snapshot: 2026-12-31 +08.** The release evidence is complete in
`/home/zss/lf-evidence/2.2.24-release/EVIDENCE.md`: rollout, Files live, the auto-record DSH
proof, D2 (AI-saved record → chip/count → delete → restore → delete → purge), live verify, the
real-machine records/loops probe (save/verify/cleanup), the rollback drills, R-3 (partial then
complete window), cleanup (one cycle; the real task interrupted by the 84T Setup restart is
disclosed) and probe-token revoke are recorded. The living docs are the 2.2.24 set; the 2.2.23
current block is in git history and 2.2.23 is the rollback target.

| Area | State at the snapshot | Evidence |
|---|---|---|
| Product | Summrise local-first AI-operations machine: one local page (`http://127.0.0.1:<port>/`), local device runtime, AI clients through MCP, private hostless group. | `docs/PRODUCT.md`; `docs/ARCHITECTURE.md` |
| Current release | **v2.2.24 canary** (upgrading from 2.2.23): tag `v2.2.24`, source `20893882` (`20893882cab16f47ea46cdf9082b56274b7e98c8`), GitHub release `505128897`, published `2026-12-31T09:04:42Z` (2026-12-31 17:04:42 +08), prerelease, 22 assets, E2a internal-trust signed. | `release-published.json`; `release-meta-draft.json`; `EVIDENCE.md` |
| What 2.2.24 changes | Operation records are **AI-only**: the local page has no **保存为操作档案** / **再存一条**, no **新建** / **编辑** form and no save/edit path; the AI writes through `records.save` (auto-links the running task; no `task_id` input; an explicit `task_id` is rejected as an unknown argument) or `task.end({record})` (reserved `task-end:<task_id>` key; `record.task_id` rejected `record_invalid`). Automatic save is explicit in the MCP contract (`initialize` SOP, `task.begin` `next.hint`, the `records`/`task` guides, `records.save`/`task.end` descriptions). Workbench keeps **档案 N** counts, chips (open `#records/<id>`), one `records.list({limit:50})` seed + one `records.search({task_id,limit:50})` per selection/Retry, no polling/SSE, a quiet `related_auto` note when none is linked and a remote static note with zero records/loops fetch; 操作档案 is read-only/cleanup. AI surface **49 core + 19 full = 68 advertised / 8 operator-only/internal / 76 registry** unchanged; page work-transaction list **37 → 35**; page markers **53 keys / 50 required** (version 2.2.24; the 2.2.23 rollback table is 56/53); `gate:local` **10 legs**. **No new AI tool and no protocol, mesh-topology, group-state or token-format change**; records and loops stay device-local (`<data>/records.jsonl`, `<data>/loops.jsonl`), never group-synced. | `release-body-2.2.24.md`; `docs/MASTER-DESIGN.md §2.1, §3.4, §4.3, §5.1, §5.7`; `tools/release/page-markers.json` |
| Release pipeline | Source CI `52928628350` (attempt 1, 5/5 jobs: landing, device, console web, desktop electron, Windows lifecycle) success on `20893882`; installer CI `52931947532` (attempt 1, both jobs: Linux hub/broker/relay, Windows installer) success with a 22-asset draft; candidate-check `CANDIDATE_OK 22 assets (8 roles; signatures verified)`, pointer untouched; mirror `/installers/releases/v2.2.24/canary/`; pointer `579230772c8b0f2ef932d5e586e0945052a7c7f6148dca231ed96b5e0e104393` (605 B; previous `d99eb5d0f61e1cd731349eb94d6878d4b33f01bf8ceb30f5f281192b0847a1e1`); `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**; installer artifact verified 22 files byte-for-byte (`ARTIFACT_VERIFIED ok=22`, release `505128897`); pre-publication `check-inputs.sh` **157 PASS** (only `docs-ci-run`/`probe-token` pending). | `source-ci-*.log`; `installer-ci-*.log`; `candidate-check.log`; `publish-release.log`; `artifact-verified.log`; `verify-release.log`; `advance-pointer.log`; `check-inputs-prepublication.log` |
| Hub and group | Hub switched to **2.2.24** `role: node` (health `{"status":"ok","version":"2.2.24","role":"node","scope":"local"}`); group `Local` **3/3** online as observed at the hub; oracle target moved `100.85.163.159:49684` → `100.85.163.159:45162`; backup `/var/backups/summrise-pre-2.2.24-20261231T090508Z`; staged `/opt/summrise-hub/summrise-device-2.2.24` sha256 `b4cb1ffbed1ac0162493d34ff4bcbe3ec463379ae3ba93dbc70cfc8f4c45d564` (65,307,208 B); drop-in `70-group-host-2.2.24.conf`; `HUB_SWITCH_OK`; policy `member_page_destructive=false`. | `hub-switch.log`; `hub-health-after.json`; `hub-fleet-after.json`; `hub-stage.log`; `70-group-host-2.2.24.conf` |
| Rollout and live checks | **9VH and 84T both on 2.2.24** (`ROLLOUT_OK`; previous 2.2.23; page 11,412,326 B, 53/53 markers; F3 engine 4→0; keys/ACL/desktop ok; data 9VH 908 files / 302,499,408 B and 84T 2,593 files / 4,188,044,123 B). The pointer advance let each device's scheduled update check apply 2.2.24 in the same window (`update.applied`; the panel `update.lastCheck.trigger="schedule"`, the event itself carries no trigger), overlapping the rollout's Setup attempt 1; both were verified at 2.2.24 after attempt 1. **Auto-record DSH proof: PASS** (`AUTO_RECORD_RUN PASS`; headless DSH 0.4.0-rc.2, prompt never mentions records/档案/save; 9VH task `task-4c718d6e44c83388-06e15b-2` → `rec-4c718d6e44c83388-06e15b-8`; 84T task `task-fe209fc2c119e368-a6e481-2` → `rec-fe209fc2c119e368-a6e481-8`; `source_call=task.end.record`, linked=True). **D2 PASS** (9VH 57.54 s / 196 calls; 84T 69.64 s / 179 calls; auto-saved records shown linked; delete→restore→delete→purge with zero residue; manual write controls absent; remote selection fetched no records/loops). **Files live PASS** (9VH 248 = 11 folders + 237 files, 1 page; 84T **1172** = 39 folders + 1133 files, 2 pages, Files tab rows=1172; shared-root typed refusal). **LIVE_VERIFY PASS** (hub 2.2.24 role node; hard contract; A1/A2/A3 break-glass, fast-fail and plugin refusal; A4 page-holder destructive denial; 9VH/84T state+page+C2, CP936; group 3/3; policy `member_page_destructive=false`; the A1 pause-refusal loop hit the refused-call rate limiter on both 9VH and 84T (both recovered and A1 passed)). **Real-machine records/loops probe:** save/verify/cleanup PASS on both (AI `records.save` auto-linked the running task; `records.update`; `loops.start` benign echo; verify after rollback/roll-forward: rev 2, task_id matches, `use_count` 4, last loop state ok, 6 loop reports; cleanup delete→restore→delete→page-door `records.manage` purge; `remaining_probe_records=[]`, get after purge not ok; 6 bounded loop reports per device remain). **Rollback drills PASS on both, first attempt** (`DEVICE_ROLLBACK_DRILL PASS`): 9VH POST transport `0x80072EFE` (wall 9.2 s; `rollback_seconds=11.9`, wait 10.0 s) → 2.2.23 17:22:35 (page 11,438,803 B, 56/53) → roll-forward wait 45.9 s (`rollforward_seconds=53.4`) → 2.2.24 17:23:22; 9VH roll-forward Setup cleanup `ok=false` (`task_removed=true`, `setup_removed=null`, `runs.exec` exit 4) while the drill passed. 84T `0x80072EE2` (wall 10.3 s; `rollback_seconds=80.3`, wait 75.7 s) → 2.2.23 17:24:51 → roll-forward wait 125.1 s (`rollforward_seconds=144.1`) → 2.2.24 17:27:00; cleanup `ok=true` (84T read-back timestamp stale; observed transition used). Data/ACL/keys/desktop/E2a re-checked. **R-3 rerun: PASS** — DSH exit 0, task `task-fe209fc2c119e368-dec587-7` on 84T, title `R-3 2026-12-31 real DSH attribution probe (2.2.24)`, 17:27:35–17:28:53 (78.5 s); audit attempt 1 `partial=true` (84T timeout), attempt 2 `partial=false`, `unreachable=[]`; `rows=21 r3=20 task_rows=19 target=19 probe=0 gaps=0`; **15/15 checks PASS**; attribution rerun only, the signed row stays NOT RUN. **Cleanup/revoke complete:** cutoff `1798707992942`; 9VH **11**, 84T **12** (including the R-3 DSH task by title marker), hub clear-tests **6** (`ecc5eb-1..6`); `LeadCleanup224`, `unregistered=true`, `stale_unregistered=[]`, `stale_remaining=[]`, `leaked=[]`, `preexisting=[]`, `kept_running=0`, `tasks_after total=0`; no real task in any cleared list; 84T real task `task-fe209fc2c119e368-d1eda1-39` (started 16:49:50; in the rollout preflight, not the earlier 17:03 capture) was interrupted by the Setup restart and had aged out before cleanup (disclosed, not cleared); probe token `release-probe-224` minted 17:03, revoked 17:30:52 (HTTP 200, api revoked=True), token file removed, receiver stopped, port 18999 closed; no MCP target call after cleanup. Known limits: workbench keeps a cached chip/count after a records-page delete/purge until selection change, Retry or reload; the pointer advance's scheduled update check applied 2.2.24 overlapping the rollout Setup; the A1 pause-refusal loop hit the refused-call rate limiter on both 9VH and 84T (both recovered and A1 passed); rollback POST returns a transport error on both devices (confirmed by observed health/install/page; 84T stale timestamp; drill JSON `wait_2_2_22`/`wait_2_2_23` keys misleadingly named); the 9VH roll-forward Setup cleanup returned `ok=false` (`task_removed=true`, `setup_removed=null`, `runs.exec` exit 4) while the drill passed; R-3 attempt 1 timed out on 84T; cleanup retained list held only probe-marked tasks (`preexisting=[]`); each device keeps 6 bounded loop reports (no loop-delete API); `handed_over` legacy records need a legacy/debug path; R-3 fanout budget stays 1.5 s/peer, 5 s overall. | `EVIDENCE.md`; `rollout.log`; `auto-record.log`; `d2-browser-224.log`; `files-live-224.log`; `live-verify.log`; `records-probe-*.log`; `device-rollback-224.log`; `r3-run.log`; `R-3-20261231/`; `cleanup.log`; `probe-revoke.log` |
| Docs | The operator decision is a 12-file living set (`README.md`, `AGENTS.md`, `docs/README.md`, `docs/MASTER-DESIGN.md`, `docs/PRODUCT.md`, `docs/ARCHITECTURE.md`, `docs/RELEASE.md`, `docs/OPERATIONS.md`, `docs/CONNECT-MCP.md`, `docs/QUICKSTART.md`, `docs/PROTOCOL-REFERENCE.md`, `docs/PLUGINS.md`); the old `docs/design/`, `docs/history/`, `docs/operations/`, `docs/MAINTENANCE.md`, `docs/mcp-endpoint.md` and `docs/PILOT.md` were removed from the current tree in the 2.2.21 docs closeout (git history preserves them). The living docs carry the **2.2.24** current block; the 2.2.24 release `EVIDENCE.md` records the docs-closeout commit/CI (no hash claim here). Two designed page renders are embedded in §3.13. | `docs/README.md`; `docs/RELEASE.md`; `EVIDENCE.md`; `docs/assets/` |
| Page | Rail **工作台 / 操作档案 / 设置**; 设置 tabs **AI 接入 / 更新 / 设备与群组 / 高级**; one-task task thread (related-record chips, **档案 N** count, quiet `related_auto` note when none is linked; **no save/new/edit control**) + read-only **`操作显示`** card + **`本机工具`** drawer; machine-local operation-record dashboard (`#records`, `#records/<id>`) for read-only list/detail, copy Markdown, delete→recycle bin→restore→purge (`records.manage` operator-only), repro/loop history and Stop for a running loop; 2.2.14 desktop workbench only under **高级 → 旧版桌面视图（调试）**; no pause/approval/takeover/end control; `approval_ui=0`; bundle `dist/index.html` 11,412.34 kB build output (11,412,339 B on disk; live page 11,412,326 B; page markers 53 keys / 50 required). | `docs/MASTER-DESIGN.md §4.3, §5.1`; `device/console-page/web/dist/index.html` |
| AI doors and contract | `POST /mcp` (install token) and `POST /mcp/all` (fleet token); hard contract enforced: `X-Summrise-Client-Id` + `X-Summrise-Client-Name` on every `tools/call` and a running task for non-ambient work (`client_identity_required` / `task_required`); AI surface **49 core + 19 full = 68 advertised + 8 operator-only/internal** (76-tool registry). | `docs/CONNECT-MCP.md`; `docs/MASTER-DESIGN.md §3.2–3.4`; `device/device/src/operator/access.rs` |
| Trust | **E2a internal-trust Authenticode only** (root SHA-256 `6b67429e20201ba7a214cde0497c001898d3afc2d31084ad8331993d745adc40`; 7 payload files + Setup signed/verified in installer CI; root installed on 9VH/84T). **Not public trust**; E2b is OWNER/open; SmartScreen may still warn on machines without the root. | `docs/MASTER-DESIGN.md §5.6`; `release-body-2.2.24.md` |
| Acceptance | **Accepted canary, PARTIAL / WAIVED**, signed 2026-12-20; not a full `R-1`..`R-6` PASS. `R-3` NOT RUN on 2026-12-20; later R-3 reruns (2.2.18–2.2.24) are recorded separately and do not convert that row. `R-1` visual/serial, `R-5` scale, `S5.2` pilot and `B4` external pilot remain waived/pending; E2b public trust, E1 landing deploy, E3 macOS and E4 cadence remain OWNER/open. The 2.2.24 release is not a new sign-off. | `docs/RELEASE.md`; `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md` |
| Remaining work | **None for the 2.2.24 release**; the docs-closeout commit/CI is recorded in `EVIDENCE.md` (no hash claim here). The 2.2.24 docs pass updated the 12 living docs to 2.2.24, embedded the two designed page renders in §3.13 and ran the gates (`docs-gates-224.log`); the 2.2.23/2.2.22/2.2.21 closeouts updated earlier blocks and the 2.2.21 closeout removed the old doc tree (git history keeps it). All release checks — rollout, Files live, auto-record DSH proof, D2 (AI-saved record), live verify, real-machine records/loops probe, both rollback drills, R-3 (partial → complete), cleanup and probe-token revoke — are recorded in `/home/zss/lf-evidence/2.2.24-release/EVIDENCE.md`. Known limits are listed under Open gaps; open OWNER items remain as listed under Acceptance. | `EVIDENCE.md` |

**Reading the acceptance boundary correctly.** "Accepted canary" means the operator accepted the
agent-built canary with explicit waivers, not that the full acceptance matrix passed. The verified
canary is the current product; the unproven or waived rows are named everywhere they matter. In the
page, the no-human-control and read-only rules are **intentional product decisions**, not missing
features: the page declares `approval_ui=0` and renders no pause, approval, takeover, handback, end,
cancel or retry control; break-glass stop/resume lives in the desktop tray/menu and
`scripts/operator-stop`. The backend routes remain for API compatibility, explicit policy, legacy
approval viewers and rollback.

## Relationship to the other docs

This master is the single **design** entry and is itself one of the final living documents. The
operator decision of 2026-12-30 fixes the living documentation set at exactly **12 files**; there
are no parallel design archives in the final tree. The earlier design, history, operations and
pilot records were removed from the current tree under that decision — **git history preserves
them**, and the external evidence roots remain the evidence.

| Living document | Role relative to this master |
|---|---|
| `README.md` | Product front page and entry point. |
| `AGENTS.md` | Working rules and current-state pointers for agents. |
| `docs/README.md` | Index of the living document set. |
| `docs/MASTER-DESIGN.md` | **This file** — requirements, entities, API, HLD (C4-style context/container), deep dives, capacity and evidence map. |
| `docs/PRODUCT.md` | Canonical product statement, model, page shape and design rules. |
| `docs/ARCHITECTURE.md` | Canonical engineering map: binaries, modules, group, doors, repo layout. |
| `docs/RELEASE.md` | Release truth: current release, acceptance boundary, tooling and signing. |
| `docs/OPERATIONS.md` | Build, run, release, rollback and operations runbook. |
| `docs/CONNECT-MCP.md` | Client contract and setup guide (`/mcp`, `/mcp/all`, Task API, caps, quick check). |
| `docs/QUICKSTART.md` | Short operator/AI-client quick start. |
| `docs/PROTOCOL-REFERENCE.md` | Wire/JSON shapes and door reference. |
| `docs/PLUGINS.md` | Plugin install and operation reference. |

**What is removed, and where to find it.** Everything under `docs/design/`, `docs/history/`,
`docs/operations/`, and the files `docs/MAINTENANCE.md`, `docs/mcp-endpoint.md` and
`docs/PILOT.md` is deleted from the current tree under the operator decision. That includes the
dated design records (the
MCP/UI contract home, the foolproof-page and one-task records, AI access, isolation/trust, E2a
signing, hostless group architecture, parking lot, navigation and desktop-workbench records), the
acceptance addenda, the old current blocks, the legacy-retirement inventory and the pilot plan.
`docs/MASTER-DESIGN.md` absorbs the current facts from those records. If an old record is needed,
read it in **git history** and treat it as a dated snapshot, not current instruction. The 2026-12-20
signed acceptance report and all other release evidence remain outside the repo under
`/mnt/build/...` and `/home/zss/lf-evidence/...`.

**Current-truth note.** The 2.2.24 docs pass updated the repository's living docs to the
2.2.24 current block (operation records AI-only: no page create/edit/save path, AI saves through
`records.save` or `task.end({record})`, automatic save explicit in the MCP contract; page
work-transaction list 35 tools; 53/50 page markers; the two designed page renders embedded in
§3.13; `gate:local` 10 legs); the 2.2.23 current block is in git history. The 2026-12-30 removal
of the old doc set and the stale-body corrections noted in §3.12 (`PRODUCT.md`/`ARCHITECTURE.md`,
R-6 wording) were completed in the 2.2.21 closeout; the `DMachinePages.tsx` "core 38" tool-count
copy was fixed in 2.2.23. The remaining page-copy item (the landing hero preview still shows the
2.2.14 workbench capture) is outside the docs closeout and is listed under Open gaps.

---

# 1. Requirements

## 1.1 Product in one paragraph

Summrise is the local-first capability hub for AI on the operator's own machines: one local page
served by this machine's device runtime, one MCP door to this machine (`/mcp`) and one group door
through a hostless mesh (`/mcp/all`), with hands that work on the real machine (terminal, browser,
files, runs, screen and plugins) and a local page that shows the AI's Task as it runs. The operator
watches read-only, switches the view, opens local tools, and can stop or resume AI work from the
desktop tray; the AI executes automatically. A private group of the operator's own machines shares
one signed group state and reaches peers directly over the operator's private network; there is no
public site to log in to, no vendor control plane, and no host. The AI client brings a Task with an
optional plan, and Summrise is the operator's AI-operations surface around it: watch it, audit it,
bound it with standing authorization and policy, and keep the record. *(`docs/PRODUCT.md:76-105`)*

**Who it is for.** One operator, a small number of real Windows machines, and AI clients that do
work rather than describe it. Current canary scope: the `Local` group with vm2 as a hostless node
and 9VH/84T as members, on the operator's private network. Product group cap is 16 members.

**What it is not (summary; full list in 1.6).** Not a cloud IDE/sandbox, remote desktop, multi-tenant
SaaS, public console, plugin marketplace, agent orchestrator/chat, hosted control plane, per-device
public hostname, high-availability/multi-group service, public-trust-signed product (E2b open), or
a page with pause/approval/takeover/end controls.

## 1.2 Actors and context

| Actor | What it needs | Interface |
|---|---|---|
| Operator (the local OS account) | Open one page and see what the AI is doing now; connect an AI with no config; get truthful errors and a next step; keep local-only privacy; stop AI work without the page offering task controls. | Local page at `http://127.0.0.1:<port>/`; right-click the taskbar Summrise icon → **Stop AI Work** / **Resume AI Work**; `scripts/operator-stop`. |
| AI client (DeepSeek Harness, other MCP client) | One contract: Task API, client identity, tool catalogue, bounded outputs, executable errors, reconnect recovery. | `POST /mcp` (install token) or `POST /mcp/all` (fleet token) with MCP 2025-06-18 over streamable HTTP; identity headers on every `tools/call`. |
| Group member machine | Share signed membership/policy/epoch; reach peers directly; observe remote Tasks read-only; never approve/pause/take over remotely. | Hostless group node on each member; `observe.follow` stream; `/api/group/*` page surface; one-hop target verification. |
| Release pipeline / operator as maintainer | Build, sign, publish, mirror, verify, roll out and roll back a release without trusting a host or a public trust claim. | Installer CI, GitHub release, mirror + pointer, `candidate-check`, `verify-release`, rollout driver, Setup. |
| Probe / curl / test client | Call the same AI doors as a client and be attributed/refused honestly. | `/mcp`, `/mcp/all`; release probes use a fleet token minted for the run and revoked after. |

**Constraints external to the code.** Windows is the target (the lifecycle suite runs on
`windows-latest`); Linux runs the hub/hostless node, broker, relay and CI; macOS has only a
provisional, non-blocking smoke workflow and E3 is an OWNER item. The network may be bad or behind
NAT; the operator may be away from the machine. The group runs on the operator's private network
(LAN/VPN/Tailscale/ZeroTier) or via the mesh broker/relay/STUN; no public listener is promised.

## 1.3 Functional requirements

Statuses: `CURRENT` = shipped and live-proven in the 2.2.24 snapshot; `HISTORICAL` = kept as a
record. Evidence is the current doc or code path; the tests are mapped in *How to verify*.

| ID | Requirement | State | Where it lives / evidence |
|---|---|---|---|
| FR-1 | **One local page and one operator boundary.** Serve the embedded React 19 single-HTML page on loopback; rail **工作台 / 操作档案 / 设置**; settings tabs **AI 接入 / 更新 / 设备与群组 / 高级**; no login, operator token, cookie or public console; loopback + same-origin gate; local OS account is the operator boundary; one page works with no group and no network. | CURRENT | `device/console-page/web/src/local/`; `device/device/src/http/gate.rs`; `docs/PRODUCT.md`; `docs/MASTER-DESIGN.md §4.3, §5.1` |
| FR-2 | **One task, one thread, read-only.** The workbench body is the task list + selected task record; plan (optional), calls/activity, output, images, files, `操作显示` live card; the local task thread shows related-record chips and can save the task as a linked operation record; no chat input, no user bubbles, no human task control; remote group Tasks are read-only and a remote selection fetches no records; the 2.2.14 desktop workbench is only an Advanced debug entry. | CURRENT | `device/console-page/web/src/local/DHome.tsx`; `useWorkbenchRecords.ts`; `DShell.tsx`; `DLiveDisplay.tsx`; `docs/MASTER-DESIGN.md §4.3, §5.1` |
| FR-3 | **AI doors and access.** Local `/mcp` (install token) and group `/mcp/all` (fleet token) with MCP 2025-06-18; one-button **连接 AI** access (connection code + QR, merged connected list, `断开`); manual MCP and 30-minute read-only under **高级选项**; policy/epoch change requires re-issue. | CURRENT | `device/device/src/http/mcp` / `entry`; `docs/CONNECT-MCP.md`; `docs/MASTER-DESIGN.md §3.2–3.4, §4.3` |
| FR-4 | **Task API and hard contract.** `task.begin/update/end/status/list`; required identity headers and a running Task for non-ambient AI work; optional plan; holder ownership; no ad-hoc auto task on AI doors; exec-friendly errors; reconnect recovery via `task.list`/`task.status`. | CURRENT | `device/core/src/task.rs`; `device/device/src/mcp`; `docs/MASTER-DESIGN.md §3.2–3.3`; `docs/CONNECT-MCP.md` |
| FR-5 | **Capabilities and tool surface.** Built-in registry in 17 groups; AI **49 core + 19 full = 68 advertised**; 8 operator-only/internal never advertised and refused on AI doors (76 registry); plugins appear behind the same doors; AI-only answer shaping; operator-only plugin install. | CURRENT | `device/device/src/operator/access.rs`; `device/core/src/capabilities/`; `docs/CONNECT-MCP.md:257-373` |
| FR-6 | **Files and large folders.** `files.list` 1000/page; `offset` paging envelope; Files tab follows `next_offset` to 5000 entries then names the count and points to terminal/subfolder; device refusals are not reported as network failures; `files.read`/write caps. | CURRENT | `device/device/src/capabilities/files*`; `device/console-page/web/src/FilesPage.tsx`; `docs/MASTER-DESIGN.md §3.8`; `/home/zss/lf-evidence/2.2.24-release/`; `files-live-224.log` |
| FR-7 | **Live state and events.** One `/events` SSE per page (`?approval_ui=0`); replay tail marked `replay:true`; task/call/operator/observation events; page presence from active connections; no polling/heartbeat; bounded reads only on boot/reconnect/after unknown; disconnect shown immediately. | CURRENT | `device/device/src/http/events_local.rs`; `device/console-page/web/src/liveActivity.ts`; `localFeed.ts`; `docs/MASTER-DESIGN.md §3.5, §5.2` |
| FR-8 | **Truthful errors and next steps.** Stable codes; device sentences vs transport sentences; no misleading "check online" for a typed device refusal; activity rows show plain-language refusal labels, not raw codes; approval honesty (`approval_unavailable`); 404 handling does not resurrect ghosts. | CURRENT | `FilesPage.tsx`; `docs/MASTER-DESIGN.md §3.11, §5.1`; `docs/CONNECT-MCP.md` |
| FR-9 | **Device update, restart, rollback.** **更新** owns check, restart (confirmed, via `host.restart`), and restore previous; same-version / no-previous honest states; launcher verifies signed release and performs the handoff; data/ACL/keys preserved; rollback handshake and dedup. | CURRENT | `device/device/src/http/update_ops.rs`; `DUpdateRollback.tsx`; `docs/RELEASE.md`; `/home/zss/lf-evidence/2.2.24-release/` |
| FR-10 | **Private hostless group.** Create with offline recovery-anchor public key; join by invite; signed group state; admin co-sign/quorum; anchor recovery; direct one-hop calls; fleet tokens verified at target; group audit fanout; remote read-only observation; `member_page_destructive=false` default. | CURRENT | `device/device/src/group/**`; `docs/MASTER-DESIGN.md §4.5, §5.5`; `docs/ARCHITECTURE.md` |
| FR-11 | **Audit and activity.** Local audit on each call; group rows audit at caller and target; client identity + `task_id`/`run_id`/`session_id`/`txn_id`; plain-language refusals; group Activity fanout partial/read-only; admin/token lifecycle events not in the feed; local-only history stays local. | CURRENT | `device/device/src/http/audit_query.rs`; `docs/ARCHITECTURE.md:225-234`; `docs/CONNECT-MCP.md:662-680` |
| FR-12 | **Localization and responsive shell.** First-visit language follows the browser (`zh` → 中文, else English), manual 中/EN persists; Chinese chrome with technical nouns preserved; narrow/390 layouts; keyboard/Esc/focus; reduced motion. | CURRENT | `device/console-page/web/src/local/locale.ts`; `local.css`; `docs/MASTER-DESIGN.md §5.1`; `gate:local` 10 legs |
| FR-13 | **Break-glass and release test cleanup.** Tray/menu **Stop AI Work** / **Resume AI Work**, `scripts/operator-stop`, `POST /api/local/operator/stop` (pause all, cancel in-flight calls/pending approvals, audit `operator.paused` reason `operator_stop`); `清除发布测试任务 (N)` clears only ended release/acceptance probe tasks and states its scope, the kept running count and the result inline. | CURRENT | `DHome.tsx`; `device/device/src/http/operator.rs`; `docs/PRODUCT.md`; `docs/MASTER-DESIGN.md §5.1` |
| FR-14 | **Trust chain.** Signed release document + per-role sidecars; E2a internal-trust Authenticode for Windows payload and Setup; installer CI signs and verifies; managed devices import the internal root; release mirror/pointer/verify; rollback to previous. | CURRENT | `device/installer/signing/`; `.github/workflows/installer.yml`; `docs/MASTER-DESIGN.md §5.6`; `scripts/check-e2a-signing.mjs` |

**Requirements that are explicitly quality/evidence targets, not features:** `R-1` visual/serial
review, `R-5` scale, `S5.2` pilot, `B4` external pilot, `E2b` public trust, `E1` landing deploy,
`E3` macOS, `E4` cadence, Phase 3 no-PowerShell residuals and the independent visual/a11y audit.
These are open/waived; see *1.6.1 Acceptance boundary* and *Open gaps*.

## 1.4 Operator UX requirements

The operator's UX asks are part of the requirements, not decoration. The 2026-12-28 page audit
explicitly started from a novice user's first-run experience; the 2026-12-27 one-task design set the
"one task, one thread" rule; the 2026-12-29 operator feedback put the live display back inside the
task and removed English chrome from the drawer. The following table is the requirement checklist
the page and its tests are held to.

| UX requirement | What it means in Summrise | Current evidence |
|---|---|---|
| **Novice user** | A first-time operator can open the page and answer: what is the AI doing now, how do I watch it, how do I stop it. Onboarding leads with `仅使用本机（推荐）`; group options explain prerequisites in one sentence; no MCP jargon on the first level; the first screen should let the operator state what the AI is doing and how to stop it within ~10 seconds. | `docs/MASTER-DESIGN.md §4.3, §5.1`; `DOnboarding.tsx` |
| **Foolproof operation** | One primary action and one accent; zero-input **连接 AI**; connect code shown/copied once; destructive actions (restart, leave, remove) require explicit confirmation; no hidden dependency on the operator having read `docs/CONNECT-MCP.md`; rules are enforced server-side and errors tell the client what to do. | `docs/PRODUCT.md` (design rules); `docs/MASTER-DESIGN.md §3.8, §4.3`; `docs/CONNECT-MCP.md` |
| **Fast information acquisition** | The running task's `操作显示` card shows the current action, plan step, honest state badge, and the current step's real frame (an earlier call's frame is labelled `上一步`); a step without a live view says so instead of pretending the old frame is current; the topbar carries the machine and status; the recent-tasks list shows all tasks; activity rows are quiet (no bookkeeping `task.*`, no repeated `runs.exec` args); the thread uses up to 1080px and the first screen is at most four blocks at 1200×800. | `docs/MASTER-DESIGN.md §4.3, §5.1`; `DHome.tsx`; `DLiveDisplay.tsx`; `docs/PRODUCT.md` |
| **Truthful specific errors with a next step** | An error names what failed and the next action. Device refusals keep the machine's sentence (in the `title`), oversized folders name the count and point to the terminal/subfolder, and only transport failures say the machine may be offline. Activity maps known refusals to plain Chinese; unknown codes show `已拒绝` / `失败`. | `device/console-page/web/src/FilesPage.tsx`; `docs/MASTER-DESIGN.md §3.8, §3.11, §5.1`; `docs/CONNECT-MCP.md` |
| **No misleading generic "check that the machine is online"** | The old generic sentence (`无法读取文件根目录。请刷新列表，或检查机器是否在线。`) is now only for transport failures. A typed device refusal says the machine could not read the root/folder and keeps the device's own sentence as the detail; an over-5000 folder is a named, actionable message. | `FilesPage.tsx:230-250`; `/home/zss/lf-evidence/2.2.24-release/`; 2.2.23/2.2.22 roots historical |
| **No human-control on the page** | No pause/resume, approve/reject, takeover/handback, end/cancel/retry control on the workbench or group pages. `approval_ui=0` on the page's `/events` connection; an Ask fails fast `approval_unavailable` instead of parking. Break-glass is outside the page: tray/menu, `scripts/operator-stop`, local operator API. This is an operator decision (A1/A2), not an omission. | `docs/PRODUCT.md`; `docs/MASTER-DESIGN.md §4.3, §5.1`; `device/device/src/http/events_local.rs`; `liveActivity.ts` |
| **Read-only observation** | `操作显示` and its `放大` dialog are read-only; browser/terminal frames have no editable cursor/input; no CUA; `observe` has no input/write/close route; group pages observe remote Tasks read-only. | `docs/MASTER-DESIGN.md §3.5, §4.3, §5.1` |
| **Chinese / English** | First visit follows the browser (`zh` → 中文, else English; a stored manual 中/EN wins). Chinese chrome keeps technical nouns (`Terminal`, `Files`, `Runs`, tool names, paths, commands, IDs). The `本机工具` drawer is Chinese in 中文 and English in English; English default stays byte-identical. | `docs/MASTER-DESIGN.md §5.1`; `localAiCopy.ts`; `locale.ts` |
| **Task-to-record linkage** | Operation records are AI-only: the AI saves through `records.save` or `task.end({record})`, and the MCP contract (initialize SOP, `task.begin` `next.hint`, guides, tool descriptions) tells it to do so automatically before `task.end`. The selected local task's thread shows its related records as chips and a **档案 N** count, or a quiet auto-save note when none are linked; a chip opens `#records/<id>`. There is no page save/new/edit control. A remote machine shows a static local-only note and fetches nothing; the page never polls and the thread stays read-only. | `DHome.tsx`; `useWorkbenchRecords.ts`; `gate:local` `workbench` leg; `docs/MASTER-DESIGN.md §3.13, §4.3, §5.1` |
| **Responsive layout** | Gate checks at 1600/980/760/390; no horizontal scroll; the 390px drawer, `放大` dialog and legacy overlay are checked; no mobile bottom bar or second rail; one `aria-current="page"`; keyboard order and Esc/focus rules. | `gate:local` 10 legs; `DHome.test.tsx`; `DLiveDisplay.test.tsx`; `DMachinePages.test.tsx`; `local.css` |
| **Local-only privacy** | Page and `/mcp` are loopback; no login, operator token, cookie, public origin or vendor cloud in the runtime path. AI tokens are client credentials, never page rights. The page never reads group state just to draw itself; local work works with no group/network. Group Activity is advisory and partial; local-only rows never leave the machine. | `docs/PRODUCT.md:157-162,213-228`; `gate.rs`; `docs/ARCHITECTURE.md:336-344` |
| **Windows target** | Windows lifecycle suite on `windows-latest`; Electron shell, native titlebar/tray, NSIS Setup, signed `.exe`s, Windows code-page decoding for runs. Linux hosts the hub node/broker/relay; macOS is a provisional smoke only. | `.github/workflows/ci.yml`; `device/desktop-electron/`; `device/console-page/`; `docs/OPERATIONS.md` |
| **3-machine group** | The canary `Local` group is 3/3: vm2 hub node (`role: node`) and 9VH/84T; a group is a set of machines sharing one signed state, not a host/port. Product cap is 16 members. | `hub-fleet-after.json`; `docs/ARCHITECTURE.md`; `docs/MASTER-DESIGN.md §4.5` |
| **Low-friction onboarding** | One card with three choices: `仅使用本机（推荐）` / `创建群组` / `加入群组`. Create explains the offline 64-hex anchor key and the `summrise-device hostless-genesis anchor-keygen` command; join takes the invite link/code. One-button **连接 AI** asks no name/scope/lifetime/profile/endpoint/token type. | `DOnboarding.tsx`; `DInviteAccess.tsx`; `docs/MASTER-DESIGN.md §4.3, §5.1` |
| **Large folders** | 84T's workspace root had 1167 entries at diagnosis (1129 files + 38 dirs; live 2.2.24 check: 1,172 = 1,133 files + 39 folders), over the device's 1000-entry listing page. The Files tab pages through `next_offset`; up to 5000 entries display; past that it names the real count and points to terminal/subfolder. | `/home/zss/lf-evidence/2.2.24-release/`; `files-live-224.log`; `FilesPage.tsx` |

**The UX tension and its resolution.** The operator wants both "I can stop the AI" and "the page has
no human-control". The resolution is: the page shows state honestly and never offers a control that
would pretend to pause/approve/take over; the emergency path is the desktop tray/menu and
`scripts/operator-stop` (and the local operator API), which are outside the observed task thread.
The page's own buttons are access, maintenance, navigation and confirmation actions (connect,
disconnect, update, restart, rollback, clear test tasks, copy, open legacy view), not task control.
The page explicitly states this posture (`docs/MASTER-DESIGN.md §4.3, §5.1`).

## 1.5 Non-functional requirements

| ID | Requirement | Current design | Verification |
|---|---|---|---|
| NFR-1 | **Security and trust.** Standing tokens are not per-call approval; the target verifies every call; approval/pause/takeover/handback/end are local-page only; AI cannot self-approve/self-resume/reclaim/edit policy; client identity is attribution, never authorization; group membership/epoch checked at the target; policy fence revokes fleet tokens. | Hard contract + target verification + page gate + signed fence state; E2a internal signing; plugin/unsandboxed warning; fresh browser profile per launch. | Hard-contract tests; live A7 / R-3; `A1/A2/A3`; group tests; `check-no-console`; security review open. |
| NFR-2 | **Reliability and offline-first.** Local page, tasks, tools and terminal work with no group/network; a broker/relay outage stops new rendezvous, not local work; a partition keeps last merged state; no automatic retry of non-idempotent calls; lease/queue caps have explicit refusals; update is verified and rollback-able. | Local listener; local state; boot-scoped tasks; explicit errors (`target_unreachable`, `Retry-After`, `timeout`, `Busy`); launcher handoff; data/ACL preservation. | Partition/rejoin notes; group tests; rollback drills (2.2.24 recorded; 2.2.23/2.2.22/2.2.21 historical); `gate:local` offline/home legs. |
| NFR-3 | **Performance and latency.** Live updates are pushed, not polled; observation is coalesced ≤2 fps and bounded; deadlines are classed (30/60/630 s gateway); the page takes bounded reads only on boot/reconnect; UI motion 120–180 ms and reduced-motion complete. | `/events` + SSE; `observe.follow`; `CallControl`; deadline hierarchy; `bounded reads`; design rules. | Event tests; observation caps; `gate:local` states; live verify. |
| NFR-4 | **Capacity and bounded resources.** Every list/stream/queue is capped; a full queue/limit is an explicit `Busy`/limit error, not unbounded growth; task capacity and idle eviction are explicit; group caps bound all-to-all fan-out. | See Phase 6 for every cap. | Unit tests, cap checks, R-5 (waived), 16-member fan-out not proven (open). |
| NFR-5 | **Accessibility.** Keyboard-first: skip link, focus visible, Esc closes sheets/dialogs and restores focus, one `aria-current="page"`, tablist for window tabs, WCAG AA token contract, no horizontal overflow at 390, reduced motion. | Design rules 7–8, token test, `gate:local` 10 legs. | `cargo test -p summrise-console-page`; page tests; independent a11y audit evidence; R-1/R-6 waivers remain. |
| NFR-6 | **Localization.** Bilingual page and docs style; browser-language first visit; persisted manual choice; exact UI strings tested; no raw codes in visible activity copy. | `locale.ts`; copy tables; tests. | Page suite; `gate:local` `en` leg. |
| NFR-7 | **Maintainability and release integrity.** One-writer rules (only serving app writes state; only launcher writes app binary); signed release documents; sidecars; page markers; freshness checks; static gates; docs truth discipline; no stale current blocks. | Cargo workspace; `summrise-launch`; release 8-role/22-asset bundle; `page-markers.json`; `scripts/check.sh`; `build-web.sh --check`. | CI; release pipeline; this master's doc index. |
| NFR-8 | **Observability and auditability.** Every call audits; local and group scope; client/task/session/txn attribution; activity is partial but honest; no per-frame audit; task/session live state is boot-scoped and audit is durable. | Audit DB + journal; group audit fanout; events. | Audit tests; R-3; live verify. |
| NFR-9 | **Compatibility and evolution.** Contract-first; token tools are a snapshot; older tokens keep working; no `txn` aliases; hostless state namespace separate from 2.2.0; legacy components retained until retirement gates; one-way hostless migration. | Token snapshots; `AI_*_TOOLS`; `group-hostless/v1`; legacy retirement inventory; migration runbook. | Token-scope tests; group tests; retirement gates. |
| NFR-10 | **Trust honesty.** E2a is internal trust only; no public-trust claim; no "signed" claim without the qualifier; no claim of rollout/acceptance success without evidence. | Release notes and docs qualifiers; this document's labels. | `docs/RELEASE.md`; `docs/MASTER-DESIGN.md §5.6`; `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`; 2.2.24 release evidence. |

## 1.6 MoSCoW and explicit non-goals

**MUST — the committed product.** Local loopback page with no login and no
public origin; one-task read-only workbench with `操作显示` and `本机工具`; **工作台 / 操作档案 / 设置** rail and
the four settings tabs; `/mcp` and `/mcp/all`; the hard contract (headers + running task); the Task
API; 49/19/8 tool split (records + loops on the AI core profile, `records.manage` operator-only);
bounded outputs and image blocks; one `/events` stream with replay
marking; observation SSE; hostless 3-machine group with signed state, direct calls and anchor
recovery; truthful errors; files paging to 5000; operation records and repro loops with no review
queue; AI-only automatic operation-record saving and read-only task-to-record linkage on the page;
update/restart/rollback; one-button AI access;
clear test tasks; audit/activity; bilingual/responsive page; E2a-signed Windows artifacts; Windows
target; `approval_ui=0` and no task controls on the page; break-glass outside the page. These are
implemented and gated as described in this document.

**SHOULD — committed quality/evidence and hardening, currently open or waived (not claimed done).**
`R-1` visual/serial; `R-5` scale/load; `S5.2` pilot; `B4` external pilot; `E2b` public trust; `E1`
landing deploy; `E3` macOS; `E4` cadence; the Phase 3 no-PowerShell residuals; an independent
visual/a11y audit. These are
requirements of the product's quality bar in intent, but they are **not** proven or are explicitly
waived at this snapshot; treat as open work, not as shipped claims.

**COULD — parked ideas, not commitments.** The parked/parking-lot list (2026-12-28 record, now in
git history):
federated node network / task mesh, Task handoff/capsule/checkpoints, signed portable Task receipts,
Task contracts/subcontracting, witness quorum/attestation, dead-man switch/group brake, portable
agent passport, AI-operations insurance, MCP firewall/BYO agent, fleet mission control, signed
runbook packs, policy lab, time machine, third-party plugin marketplace, remote break-glass, any
approval UI, D5 diagnostics bundle, self-hostable transport beyond the current inputs, per-site
browser egress policy, and a plugin sandbox. These leave the parking lot only when a named pilot
user has the problem, it answers one of the five product questions, and it removes an existing path
or names what will not be built instead.

**WON'T — explicit non-goals.**

- **No page task controls.** No pause/resume, approve/reject, takeover/handback, end/cancel/retry,
  or CUA on the workbench or group pages. Backend routes remain for compatibility, policy and legacy
  viewers; the page declares `approval_ui=0`. Do not "fix" this by adding buttons.
- **No chat / agent orchestrator.** No chat input, conversation thread, model/agent selection, task
  planning/launching/coordination, agent-team or cloud orchestrator. The AI client brings the Task
  and its optional plan. The page is a read-only record.
- **No login, operator token, cookie, public console, public MCP origin or per-device public
  hostname.** The landing page is distribution/marketing only; the runtime never depends on it. The
  loopback listener + same-origin gate + local OS account are the operator boundary.
- **No public trust claim.** E2b (public-trust signing) is an OWNER decision; E2a is internal trust
  only. No "signed" claim without the qualifier. No SmartScreen/unknown-publisher guarantee.
- **No hosted console / cloud / multi-tenant SaaS / cloud IDE / remote desktop / HA / multi-group
  service.** One operator, a handful of machines, at most one group per machine, no public listener,
  no automatic failover/recovery.
- **No agent-facing page approval.** No always-allow or remembered approval; no remote approval,
  pause, takeover or end; no group/mesh route for decisions; no AI self-approval/self-resume.
- **No plugin marketplace.** v1 installs an MCP server from a directory the operator trusts; plugin
  code runs unsandboxed as the device user; install is operator/page-only. No registry, signature or
  sandbox; no auto-update/remote install.
- **No `txn` as a client concept.** `txn` is internal legacy machinery; never advertised to AI or
  shown on the page; no aliases into Tasks; no old-client compatibility.
- **No protocol/mesh-topology/group-state/token-format change in 2.2.24.** The release makes
  operation records AI-only: the page loses its create/edit form and its **保存为操作档案** /
  **再存一条** save controls, the AI writes records through `records.save` (auto-linked to the
  running task; no `task_id` input) or `task.end({record})`, and the MCP contract (initialize
  SOP, `task.begin` `next.hint`, guides, descriptions) asks for that save automatically before
  `task.end`. The workbench keeps task-row counts, related-record chips and a quiet auto-save
  note; the page's work-transaction list drops `records.save`/`records.update` (37 → 35); page
  markers move to 53 keys / 50 required (table version 2.2.24; the 2.2.23 rollback table is
  56/53). It does not add an AI tool or introduce a new MCP protocol, host role, group state or
  token format.
- **No local-only page that reads the group to draw itself.** Local work and page rendering must
  not depend on group reads; a failed group read is a named error, never a blocking skeleton.
- **No hidden `162` or other unestablished target.** Numbers used in design are the ones in Phase 6;
  anything not established there (for example a sustained-request target or a long-run memory
  budget) is "not specified" and must not be inferred from caps.

### 1.6.1 Acceptance boundary (2026-12-20 record, unchanged at 2.2.24)

- **Verdict:** **accepted as canary, PARTIAL / WAIVED** (operator sign-off 19:20 CST, 2026-12-20) —
  not "R-1..R-6 all PASS". Proven rows are PASS; rows that could not be fully run are explicitly
  PARTIAL / WAIVED / NOT RUN with the operator's dated decisions
  (`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`).
- **Signed `R-3` row:** **NOT RUN** on 2026-12-20. R-3 reruns for 2.2.18, 2.2.19, 2.2.20, 2.2.21,
  2.2.22 and 2.2.23 are recorded in the corresponding release evidence roots; they do not convert
  the signed row. The 2.2.24 rerun is recorded in `/home/zss/lf-evidence/2.2.24-release/EVIDENCE.md`:
  attempt 1 was partial (84T timeout); attempt 2 completed (`partial=false`, `unreachable=[]`)
  with `rows=21 r3=20 task_rows=19 target=19 probe=0 gaps=0` and **15/15 checks PASS** (the 14
  attribution checks plus `group_window_complete`; no `--extra-raw` merge was needed). The
  2.2.23 history: attempt 1 partial (84T timeout, target rows missing); attempt 2 complete with
  `rows=23 r3=22 task_rows=21 target=21 probe=0 gaps=0`, 15/15 checks. The signed row is unchanged.
- **Waived/pending evidence rows:** `R-1` visual/serial; `R-5` scale/cold/load (including a 16-member
  real fan-out, pure-cold and approval/observation load); `S5.2` pilot; `B4` external pilot.
- **OWNER items, not claimed done:** E2b public trust, E1 landing deploy, E3 macOS, E4 cadence.
- **R-6:** the 2026-12-20 report records R-6 as **SIGNED (dated, with waivers/known issues)**; the
  operator's sign-off is the canary acceptance. The 2.2.21 docs closeout aligned `docs/PRODUCT.md`
  and `AGENTS.md` with the signed report. The independent visual/a11y audit remains
  limited/waived — do not claim a full visual/a11y PASS.
- **Scope boundary for page/trust:** `approval_ui=0`; the page renders no pause/approval/takeover/
  end control and no CUA; the local page only, no login/cookie/operator token/public console; AI
  doors require client identity headers and a running task for non-ambient work; hostless group
  state/fence; policy fence revokes fleet tokens; E2a internal trust only.
- **What 2.2.23 changes about acceptance:** nothing. It is a feature canary on 2.2.22; it is not a
  new sign-off and does not convert any row. Its own live evidence (rollout on both devices, Files
  live, D2 fresh-page write path, live verify, real-machine records/loops probe, both rollback
  drills, R-3 partial → complete, two cleanup cycles with the stale sweep, both probe-token
  revokes) is recorded in `/home/zss/lf-evidence/2.2.23-release/EVIDENCE.md`; the 2.2.23 docs
  closeout followed as this document and the 12 living docs.
- **What 2.2.24 changes about acceptance:** nothing. Making operation records AI-only is a
  feature change, not a new sign-off and not a conversion of any row; any 2.2.24 checks are
  evidence only. The 2.2.24 release evidence (rollout on both devices, Files live, the auto-record
  DSH proof, D2 with an AI-saved record, live verify, the real-machine records/loops probe, both
  rollback drills first-attempt, R-3 attempt 1 partial → attempt 2 complete, cleanup with
  `preexisting=[]`, and the probe-token revoke) is in
  `/home/zss/lf-evidence/2.2.24-release/EVIDENCE.md`. It includes one disclosed non-probe impact:
  the 84T Setup restart interrupted a real operator task (`task-fe209fc2c119e368-d1eda1-39`),
  which is not claimed preserved and was not cleared by cleanup.

---

# 2. Core Entities

The model is task-centric: an AI client brings a Task, makes Calls under it, and those Calls create
or use Sessions; every Call leaves a Record; observation, pause, takeover/handover and approval are
modeled around the Task at the API level, but the current page exposes only read-only observation.
A group is **not** a sixth noun: it is a set of machines sharing one signed group state.

## 2.1 Entity table

| Entity | What it is | Key identity / fields | Owner / decider | Visible to |
|---|---|---|---|---|
| **Device** | The installed runtime on one machine: `summrise-device`, supervised by `summrise-launch`, with the Electron shell, helper, browser engine and roots. | Device id (64-hex, derived from `identity.key`); name; version; role (`node` in the hostless canary); data root. | Its own runtime; only the launcher writes the app binary. | Local page; AI via tools; group peers as a member/target. |
| **Machine / Hub** | A machine in the operator's fleet. A **hub** is not a central authority in the hostless design: vm2 is a node with `role: node`, an ordinary group peer. The legacy 2.2.0 `role: hub` + control store are retained for rollback only. | Device id, name, presence as observed by this machine, role in group state. | Itself; group role comes from signed group state. | Page machine selector/group views; peers. |
| **Group** | A set of machines sharing one signed group state — members, admins, policy, epoch, token metadata — merged peer-to-peer. | Group id; name; fence chain/head; generation; members/admins; policy; token epoch; anchor pubkey/fingerprint; invites. | Each member's local canonical state; admin quorum signs changes; the offline anchor resolves conflicts/recovers. No host. | Page group views; target verification on every group call. |
| **Policy** | Two distinct things with the same word: **(a) device-local approval policy** (`ask_tools`, `browser_actions`, per verified credential key; default `ask_tools` empty, browser actions allow; never keyed by `clientInfo`); **(b) group policy** (e.g. `member_page_destructive`, limits/settings), an admin-signed fence choice. | Approval policy revision + per-credential entries; group policy fields, epoch. | (a) the target device (local page route; default automatic; corrupt file fails closed to more asking); (b) group admins via fence; anchor for recovery. | Approval policy via local API/legacy UI; group policy via page. Current page has no approval-policy editor. |
| **Task** | One AI work unit on the target machine. Contains Calls, creates/attributes Sessions, and is the holder boundary. | `task_id` = `task-<device16>-<boot>-<seq>` (closed format); title; optional plan; state; origin (`api`; legacy `auto`/`legacy_txn` only on old paths); holder; client; counters; timestamps; `session_limit`; flags `paused`, `ai_detached`. | Target device (mints, owns store, enforces holder); AI holder acts through the Task API. | AI holder (`task.*`); local page (`/api/local/tasks`); remote group pages read-only via `observe.follow` summaries. |
| **Plan / Step** | Optional ordered plan (≤12 steps, each `{title}` 1..80, bare strings accepted on input, objects on output). A Step is one plan item; one Step may contain several Calls via `_meta.summrise.plan_step`. An AI declaration, not a fact. | `plan[]`, `current_step`, step index. | Task holder (`task.begin`/`task.update`); server validates bounds. | AI and page; absent plan shows no fraction. |
| **Operation record** | This machine's durable, structured procedure memory: scenario, ordered steps, verification, notes, tags, provenance and an optional `repro` action list. Append-only journal `<data>/records.jsonl`, replayed and self-compacting; device-local only, never synced to a group; no review/approval stage. Since 2.2.24 the AI is the sole author: the MCP contract tells it to save a non-trivial or repeatable procedure automatically before `task.end`; `records.save` auto-links the running task and takes no `task_id` input. | `id` (`rec-<device16>-<boot>-<seq>`); revision; content; `task_id`/`run_ids`/`client`/`machine_id`/`author`/`source`/times; `use_count`/`last_used_at_ms`; `deleted`/`redacted`; derived `last_loop_state`/`last_loop_at_ms`. | Target device stores, validates, redacts and ranks; the AI holder writes through `records.save`, `records.update`, `records.delete/restore` and `task.end({record})`; the local page only views and maintains: copy Markdown, delete to the recycle bin, restore, permanently purge a recycle-bin record (`records.manage`, operator-only). No page create/edit/save path. | AI via `records.*`, `task.begin` `related_records`, `task.end` receipt; local page; never group-synced. |
| **Repro loop** | A background device job that runs one record's `repro.actions` (1..=20 whitelisted tool calls) serially for 1..=1000 iterations, with a duration budget, expectations and a bounded report. At most one running loop per device; not nested; outlives the task that started it; a restart marks it `interrupted` and never resumes it. | `id` (`loop-<device16>-<boot>-<seq>`); record id/revision/title; actions hash/count; state (`running`/`ok`/`failed`/`stopped`/`interrupted`); counters; `started_by`/`task_id`; iteration log; `failure_preview` ≤1 KiB; key hash. Reports in `<data>/loops.jsonl` (newest 50 / 1 MiB). | Target device (`loops` capability + `mcp/loop_runner.rs`): start-time and per-action preflight under the starting credential; worker executes through the ordinary audited dispatch. | AI via `loops.*`; records evidence (`last_loop`/`active_loop`); audit rows carry `loop_id`/`started_by`; local page shows loop history and can Stop a running loop (it never starts one). |
| **Call** | One `tools/call`: one action card and one audit begin/end pair. | Trace; tool; scrubbed argument summary; task; session; optional plan step; duration; result/refusal. | Target device authorizes, executes and audits; title is server-derived from tool + normalized args, never AI display copy. | Page activity/calls; AI result; audit/Activity. |
| **Record / audit row** | Durable audit evidence in the local SQLite record and journal; group call rows also audit at caller and target. | `scope` (`local`/`group`), actor (client identity/token/page holder), tool, decision/outcome, `refusal`, `error_kind`, `credential_name`, `task_id`/`run_id`/`session_id`/`txn_id`, duration, trace. | Each device writes its own; group Activity fans out group-scope rows from reachable members; local-only rows never leave. | Page Activity; operators via `/api/group/audit`; not a public ledger. |
| **Session** | A live object a stateful tool returns and a window can show: terminal (PTY/SSH/serial), browser page, run; `Files` and `Screen` are not Sessions. | Session id/kind (`terminal`, `browser`, `run`); holder; task attribution; tool; state. `run:<run id>`, `browser:<target>`; each Task may attribute ≤128 Sessions. | Target device; holder owns read/write/close; foreign access refused. | AI holder; page observation; remote task summaries don't reveal holder/credential. |
| **Client (AI client)** | An MCP client connected over a door (DSH, other clients, probe). | `X-Summrise-Client-Id` (stable `[A-Za-z0-9._-]{1,64}`), `X-Summrise-Client-Name` (1..80), optional version; `initialize.clientInfo` fallback only on non-enforced/legacy doors; token. | Target device attributes; client id scopes fleet holder; never authorization. | Page `AI 连接`; audit/events; task summaries. |
| **Holder** | Owner of a Task, Session or working transaction: an AI client (token + caller), the local page operator (`panel` + stable page-holder id), the install door or a mesh peer. | `token:<record>:<caller>#<client_id>` for a fleet holder; connection-scoped install holder; `panel`/page-holder for page workflows; peer for mesh. | Target device binds/verifies; only the holder reads/writes/closes its Task/Session; moving a bearer to another caller loses Sessions. | Enforced in tools and observation; page never auto-attaches to a foreign Session. |
| **Capability / Tool** | A named group of tools with one job (17 groups incl. internal `txn`). Registry tools carry schema, required set, default-policy annotations. | Tool name (dotted canonical), group, profile (`core`/`full`/internal), token allowlist; page catalogue 76. | Device registry; profile filters `tools/list` only; token allowlist and policy still authorize; internal tools refused on AI doors. | AI `tools/list`; page Tools under Advanced; audit/action cards. |
| **Grant / Token** | Standing authorization, not per-call approval. Install token (64-hex local), fleet token (`srm_…`; explicit non-empty machine list, tools snapshot, `allow_destructive`, expiry, issuer, epoch, revocation hash), page caller grant (short-lived signed, never AI/page), and the recovery anchor key pair (offline, not a token). | Token kind/id/hash; scope; epoch; revocation; expiry; name. | Target verifies on every call; group admin mints/revokes; `GET /api/group/tokens` admin-only; policy fence/epoch bumps revoke fleet tokens. | Page access + group panel; target; never rendered inline as token text. |
| **Event / Stream** | The live signals: one local `/events` SSE (self-only), observation SSE (`/api/local/observe`), group `observe.follow` stream → `/api/group/observe`, and group task discovery (`observe.tasks`/`observe.task`). | Event name, task/call/session/trace, seq/at_ms, replay flag on opening tail; stream caps. | Target device pushes from source events; no polling/heartbeat; page consumes. | Page; group member pages read-only; bounded fallbacks. |
| **Update / Release / Rollback** | The release document, pointer, `SHA256SUMS`, `READY`, assets and per-role sidecars; the launcher's `current`/`previous` pointer state and verified apply; the page's rollback request. | Version, channel, source SHA, asset names/SHA-256, sidecars, signatures; pointer SHA (605 bytes); current/previous/rollback eligibility. | Release pipeline signs/verifies/publishes; launcher is the only writer of the app binary; page requests rollback on this machine only. | Page **更新**; launcher; release evidence. |
| **Files root / entry** | A declared root (`workspace` default; optional `shared`) and an entry (file/folder) under it. The page reads the root/folder and files; it cannot delete/rename (no such tools). | Root name; relative path; entry name/type; total count; page offset/`next_offset`; file size. | Device files capability enforces roots, caps and refusals; page displays. | AI `files.*`; page Files tab/drawer. |
| **Observation / Frame** | A read-only projection of a Task's Sessions to the page or a group member's page. Not a tool, Call or persisted record. | Source (`local`/`group`), task/session/kind/tool/call/client/state/seq/at_ms, frame body (browser image, terminal text, run tail), caps. | Target device producer; page subscriber; no input/write/close/holder change; no per-frame audit. | Page `操作显示`/`放大`; group read-only. |
| **Operator / page-holder** | The person at this machine and the page's holder identity for page workflows. No login; the OS account is the boundary; a stable page-holder id binds page grants and takeover sessions. | `panel` holder + page-holder id; local page tabs. | The local page (loopback + same-origin gate); OS account. | Local page only; group pages cannot decide for a remote machine. |
| **Supporting transport: broker / relay / STUN** | Rendezvous and NAT-traversal transport for the mesh; pinned TLS identity, signed hello/challenge, relay fallback. **Untrusted transport**: carries bytes, never authority. | Broker Ed25519 pin; peer identity pins; relay pairs; STUN-reflected candidates. | No authorization; target verifies each call independently. | Peers only; not an operator surface. |

**A group is not an entity above the machine.** It has no host service, port or address; group state
is replicated. The `Local` canary group is 3/3 (vm2 `a2175256…` as hub node, 9VH `4c718d6e…`, 84T
`fe209fc2…`; short prefixes as observed in the 2.2.24 evidence). The 16-member cap is the product
limit, not a claim that 16 machines have been exercised (R-5 scale is waived).

## 2.2 Entity relationships

```mermaid
erDiagram
    GROUP ||--o{ MACHINE : "signed membership via fence state"
    GROUP ||--o{ POLICY : "admin-signed policy"
    GROUP ||--o{ FLEET_TOKEN : "replicated metadata + hash"
    MACHINE ||--o{ TASK : "hosts and decides"
    MACHINE ||--o{ SESSION : "hosts"
    MACHINE ||--o{ AUDIT_ROW : "writes local record"
    MACHINE ||--o{ FILES_ROOT : "serves"
    MACHINE ||--o{ OBSERVATION : "produces read-only"
    AI_CLIENT ||--o{ TASK : "holds via holder"
    HOLDER ||--o{ TASK : "owns"
    TOKEN ||--o{ HOLDER : "standing authorization"
    TASK ||--o{ PLAN_STEP : "declares optional"
    TASK ||--o{ CALL : "contains"
    TASK ||--o{ SESSION : "attributes (max 128)"
    CALL ||--o{ AUDIT_ROW : "audited by"
    CALL ||--o{ OBSERVATION : "projects frames"
    RELEASE ||--o{ MACHINE : "launcher applies / rolls back"
    GROUP ||--o{ GROUP_FENCE : "chain of signed changes"
```

**ASCII fallback (task-centric view):**

```text
operator (OS account) ── local page (loopback, read-only) ── /events SSE
                                                  │ bounded reads
AI client ── Task (task_id, plan?, holder) ── Calls ── Sessions (terminal/browser/run)
             │                                  │
             │                                  ├── Record / audit row (local + group scope)
             │                                  └── Observation / frame (read-only, not persisted)
             └── Files root / entries, tools, plugins
Group: machines sharing one signed state (members, admins, policy, epoch, tokens) ── direct mesh calls
Release: signed artifact bundle ── launcher applies ── machine (current/previous) ── page rollback
```

## 2.3 Ownership and authority — who decides

| Decision | Decided by | Never decided by | Where it is enforced |
|---|---|---|---|
| Is this credential valid for this call? | Target device (install token locally; fleet token from its own merged group state: caller membership, hash, epoch, explicit machine list, tools, destructive consent, expiry). | Caller, hub, broker/relay, page, `clientInfo`, a display name. | Target MCP entry; group admission. |
| May this AI call run without a Task? | Target device: ambient session-free reads yes; non-ambient no (`task_required`). | AI client; page bridge contract. | AI doors before side effects. |
| Who owns this Task/Session? | Target device's holder model (token/caller/client-id or page-holder; `panel` after takeover). | Another caller with the same bearer? A moved bearer creates a new holder; no foreign access. | Tool execution, observation, browser shutdown, terminal reads. |
| Approval (if a policy asks) | The executing machine's local page (loopback + same-origin) with an approval-capable viewer; one-time, same args. Current page declares `approval_ui=0`, so an Ask with only it fails fast. | AI, remote group page, hub, caller. | Approval queue/policy; `/api/local/approvals/*`; legacy viewer. |
| Pause/stop/resume | The executing machine's operator, outside the page: tray/menu, `scripts/operator-stop`, local operator API (`/api/local/operator/*`); the current page only observes. | AI (self-resume forbidden), remote group page, hub. | Operator control; `operator_paused` / `task_paused`; break-glass cancels calls/approvals. |
| Takeover / handback / end | Target local page API holder (`panel`) only; AI cannot reclaim or self-restore. Current page renders no such control. | AI; remote page; group route. | `/api/local/operator/tasks/:id/takeover|handback|end`; holder transfer. |
| Task title/plan quality and Task end timing | The AI client (title required, plan optional; end expected; server idle expiry is only last-resort cleanup). | The server does not invent a plan or display copy. | `task.begin`/`task.update`/`task.end`; idle reaper. |
| Group membership, admins, roles, policy, epoch, recovery | Each member's local canonical signed state; changes require the eligible admin quorum; an anchor-signed recovery change resolves conflicts and resets. | No host, no hub authority, no AI token, no browser session. | Fence chain/state core; sync/admission; every target verifies current merged state. |
| Fleet token mint/revoke | Group admin (per-device role from local canonical state); policy/epoch change revokes fleet tokens. | Non-admin member; AI token; page login. | `GET/POST/DELETE /api/group/tokens*` (`admin_required`); target verification. |
| Local page origin and same-origin | The local listener: loopback peer, loopback `Host`, same-origin on state-changing methods. The OS account is the operator boundary. | A remote page, a DNS name resolving to the machine, a cross-site form, an AI token. | `gate.rs` middleware. |
| Update / rollback on this machine | The launcher on this machine, against a signed release; the page requests rollback; the launcher verifies/probes/stops/swaps. | Remote page, AI, hub, group route (no mirror). | `update_ops.rs`; launcher handoff; `current.txt`/`previous.txt`. |
| Release publication / signing | Installer CI signs with E2a and verifies; the release pipeline publishes and advances the mirror/pointer; `verify-release` verifies. | A device does not publish; a group does not authorize release. | Installer workflow; candidate-check; mirror-pointer; verify-release. |
| Audit content | Each device writes its own rows; target authoritative within a caller/target pair; group Activity is a bounded fan-out and advisory. | No central auditor; not tamper-evident against a compromised member. | Local audit DB/journal; group audit RPC. |
| Mesh transport | Pinned broker identity and peer identity; broker/relay route bytes; STUN suggests candidates. | No authority; a lying broker can deny/leak metadata but cannot forge an identity or grant. | Mesh pins/hello; target verification. |

**`txn` is internal legacy.** It is never advertised to AI, never shown on the page, has no aliases
into the Task API and carries no old-client compatibility. It may remain for the page bridge, the
local page's own internal calls and old tests. The AI and page vocabulary is Task / Plan / Step /
Call / Session / Client / Holder; the page's `_meta.summrise.task` is a Task id, not a `txn`.

**State ownership and lifecycle.** Live Tasks, Sessions, pending approvals, handover and observation
leases are **boot-scoped memory**; audit and journal are the durable record. A device restart loses
live state (old ids → `task_unknown`; no resurrection). Tasks are retained after end (capacity 64;
oldest evicted). The page's own state — selected task, route, locale, pinned task — is local page
state, not authority. The page never auto-attaches to or polls a foreign Session.

---

# 3. API Design

This section states the actual contracts that matter to a new engineer: the doors, the hard
client contract, the Task API, the tool surface, events/observation/operator channels, the local
page API, the group page API and tokens, the files contract, output/media caps, the release/update/
rollback contract, and the closed error catalogue. Request/response examples are illustrative;
placeholder values are in angle brackets. The living contract references are `docs/CONNECT-MCP.md`,
`docs/PROTOCOL-REFERENCE.md` and `docs/ARCHITECTURE.md`; this section is the consolidated contract
summary, resolves what is current, and marks stale historical text in 3.12.

**Base URLs and conventions.** Local base: `http://127.0.0.1:<port>/` (the port is in
`<data>/device.port`; an example canary port is 18090; the compiled default is 7737). MCP is
`2025-06-18` over streamable HTTP. JSON-RPC requests are JSON; `Accept` may include
`application/json` and `text/event-stream`. Tool results may be plain content plus
`structuredContent`; tool-level failures use `isError: true` + `structuredContent` with a closed
`code`; malformed arguments/`_meta` or an ambiguous target use JSON-RPC `-32602`. The MCP body cap is
8 MiB. No operator login, token or cookie exists on any listener.

## 3.1 Doors and channels

| Surface | Path | Credential / gate | Reaches | Role and current state |
|---|---|---|---|---|
| Local AI door | `POST /mcp` | install token (`<data>/token`, 64 hex); stateful MCP session | this machine | **AI endpoint**; Task API, core profile, events, observation, media shaping; hard contract enforced. Requests without the token are `401` before the body is read. |
| Group AI door | `POST /mcp/all` | fleet token (`srm_…`) **only**; target verifies caller, token hash, epoch, explicit machine list, tools, destructive consent/expiry | the machines the token's explicit non-empty list names | **AI endpoint**; stateless between calls; one direct mesh hop; `device` selects the target; hard contract enforced. |
| Page bridge | `POST /api/local/mcp` | none; loopback + same-origin page gate | this machine, for the page's tabs | **page only**, never an AI endpoint, never auto-tasked; raw capability answers and the page's legacy `txn` flow; exempt from the AI hard contract. |
| Page group proxy | `POST /api/group/mcp` | none from the page; caller device signs a short-lived **page caller grant** bound to group/caller/target/epoch/nonce and a stable page-holder id | group machines for the page's remote tabs | **page only**; one hop; never opens with an AI token; a page grant presented to `/mcp/all` is refused. |
| Local page channels | `/api/local/*`, `/events`, `/journal/read`, `/api/panel/update` | loopback + same-origin browser gate | this machine's page state | **page only**; not MCP tools; AI tokens can never call them. |
| Group page channels | `/api/group/*` | loopback + same-origin browser gate; member/epoch role checked where applicable | local group state and member-readable group data | **page only**; approvals, pause, takeover, handback and end have no group route; remote observation is read-only. |
| Retired | public console origin, public MCP origin, hub-entry page/routes, per-device host doors | — | — | not part of the product; 2.2.0 host role/private listener are rollback/history only. |

**Local gate (`device/device/src/http/gate.rs`).** Three checks in order, each a closed code:
(1) TCP peer must be loopback → `403 loopback_only`; (2) `Host` must normalize to `127.0.0.1`,
`localhost` or `::1` → `421 host_not_allowed` (DNS-rebinding/proxy guard); (3) a state-changing
browser method (`POST`/`PUT`/`PATCH`/`DELETE`) must carry the local origin in `Origin`, or, when a
browser omits `Origin`, `Sec-Fetch-Site: same-origin` → `403 origin_not_allowed`. Programmatic
doors (`/mcp`, `/helper`, `/api/state`, `/api/authorize`) keep their own bearer gates and are not
browser routes; the outer loopback/`Host` layer still covers them. Per-handler loopback checks
remain as defense in depth. **No login route, operator token, session cookie or public origin.**

**AI door versus page bridge.** The two AI doors enforce the hard contract; the page bridge, group
proxy and retained legacy/raw doors are exempt. This exemption is deliberate: the page is already
inside the loopback + same-origin boundary, and its `Files`/`Screen`/`Browser` parsers and legacy
`txn` flow expect raw capability answers. AI-only shaping (images, output paging, caps) applies
only to AI callers.

## 3.2 The AI hard contract (identity + Task)

Applies to `POST /mcp` and `POST /mcp/all` on every `tools/call`. It is enforced **before side
effects**. `initialize` and `tools/list` stay open.

| Element | Rule | Refusal |
|---|---|---|
| Identity headers | `X-Summrise-Client-Id` required: stable `[A-Za-z0-9._-]{1,64}`. `X-Summrise-Client-Name` required: display name 1..80 (bounded, control characters handled). `X-Summrise-Client-Version` optional. | `client_identity_required` with the missing header named and `structuredContent.next.action = "configure_mcp_client"`, `headers`, `reconnect: true`; no side effect, no Task. |
| Task | Any **non-ambient** call must belong to a running Task owned by this holder (current or explicit `_meta.summrise.task`). `task.begin` starts one; `task.list`/`task.status` recover one after reconnect. | `task_required` before side effects, with `next: task.begin({title:"..."})`; **no ad-hoc auto Task on AI doors**. |
| Ambient reads | Session-free read-only tools need no Task but still need identity. Current list (`docs/CONNECT-MCP.md:135`): `state.get`, `host.facts`, `runs.list/get/status`, `plugins.list/inspect`, `task.list/status`, `terminal.list`, `browser.list`, `monitor.list/status`, `forward.list`, `system.process_list`, `journal.get/read/day`. | identity refusal only. |
| Title / plan | `task.begin.title` required: one line 1..=200, no control characters. `plan` optional: ≤12 steps, each title 1..=80; bare strings accepted on input, objects always returned. | `-32602` `task_title_invalid`; no Task. An absent plan is never invented. |
| End | `task.end` requires `outcome: "completed"|"aborted"`; `reason` optional ≤200. | `-32602`; no state change. |
| Approval | The current page has no per-call approval surface. A call that needs an Ask fails fast `approval_unavailable` (`cause: "no_approval_surface"`). | tool-level refusal; do not retry in a loop. |
| Stop / resume | Owner action only: desktop tray/menu **Stop AI Work** / **Resume AI Work**, `scripts/operator-stop` (`stop|resume|status`, `--task <id>` for one Task), or the local operator API. The page and AI have no pause/stop control. | `operator_paused`; a paused Task refuses with `task_paused`. |
| Provenance | Audit rows carry client id/name/version, Task id, holder, target, and run/session/txn ids where the call has them. Client id scopes fleet-token ownership; it never authorizes. | — |

The `/mcp/all` gateway captures the headers, strips any client-supplied
`_summrise_gateway_client`, and stamps the verified hint and a contract marker into the forwarded
request; the target reads only the stamped value. On local `/mcp` the registry reads the request's
headers directly. Missing/invalid identity is refused before side effects. `initialize.clientInfo`
remains fallback attribution on non-enforced/legacy doors (session on `/mcp`; token record + caller
on `/mcp/all`, last initialize wins); when absent, the fallback is the token name or `本机 AI`. A
caller-supplied `_meta.summrise.client` is ignored. Identity is **display attribution and
task-holder scoping only — never authorization**.

Illustrative request headers (never commit a real token):

```http
POST http://127.0.0.1:<port>/mcp
Authorization: Bearer <install token from <data>/token>
X-Summrise-Client-Id: dsh-local
X-Summrise-Client-Name: DeepSeek Harness
X-Summrise-Client-Version: 0.4.0-alpha.1
Content-Type: application/json
Accept: application/json, text/event-stream
```

The client configuration shape (from `docs/CONNECT-MCP.md:682-697`; no real token shown):

```yaml
- id: mcp-summrise-device
  name: '@deepseek-ai/dsh-mcp-client'
  config:
    serverName: summrise-device
    transport: streamable-http
    url: http://127.0.0.1:<port>/mcp
    headers:
      Authorization: Bearer <install token>
      X-Summrise-Client-Id: dsh-local
      X-Summrise-Client-Name: DeepSeek Harness
      X-Summrise-Client-Version: 0.4.0-alpha.1
    toolLoading: on-demand
```

**Error examples** (model-readable; hard-contract refusals use the exact sentence as content text
and carry `structuredContent`; other refusals prefix theirs with `<tool>: <code>: ` and also carry
`structuredContent.code`):

- `client_identity_required` → `This client has no identity. Add X-Summrise-Client-Id and X-Summrise-Client-Name in the MCP client config and reconnect.`
- `task_required` → `This call needs a running task. Call task.begin({title: "..."}) and retry.`
- `task_title_invalid` → `-32602`; `error.data.code = "task_title_invalid"`, hint asks for one non-empty line of 1..=200 characters without control characters (`plan` optional).
- `task.end` without `outcome` → `-32602`; the message says `outcome is required: "completed" or "aborted"`.
- `operator_paused` → `... the operator paused all AI work on this device; it resumes only when the operator resumes it`; hint: `The owner paused AI work. Do not retry; stop and tell the owner.`
- `approval_unavailable` → sentence names why no page can decide (for example no local page connected, or a deadline too short to wait).
- `task_ended` → `... the task is <completed|aborted>; begin a new task with task.begin` (a raced end during approval wait says the task ended while the approval waited).

**Short instructions.** `initialize.instructions` carries the short SOP (task first, identity
headers, no per-call approval; stop in the tray). DSH injects it into the system prompt; other
clients see the same rules in tool descriptions and executable errors. The contract never assumes a
client read `docs/CONNECT-MCP.md`.

## 3.3 Task API and lifecycle

New clients use only the Task API. There is no legacy `txn.*` path, no alias mapping and no
old-client compatibility promise. `txn` is never advertised to AI or shown on the page.

### 3.3.1 Operations

| Tool | Arguments | Answer / behavior |
|---|---|---|
| `task.begin` | `title` required (one line 1..=200); `plan?` (≤12 steps, each title 1..=80); `key?` (idempotency key scoped to the holder); `idle_timeout_ms?` (5 min..2 h, default 30 min); on `/mcp/all` also `device?` | Work badge: `{task_id, title, state:"running", started_at_ms, plan, origin, client?, idle_timeout_ms, idle_expires_at_ms, next, related_records?}`. The Task lands on the target machine; holder = the calling AI client. Repeating with the same `key` + title/plan returns the same Task. Becomes the connection's/holder's current Task. No `_meta.summrise.task` on begin. `next` is `{hint, end}`; the hint tells the AI to read any `related_records` with `records.get` first, to automatically save any repeatable procedure with `records.save` or `task.end`'s `record` before ending, and to end with `task.end`. `related_records` suggests up to 3 locally matched operation records; omitted when none match. |
| `task.update` | `task_id`, `title?`, `plan?` (at least one; `plan: []` clears) | `{task_id, state, title, plan, current_step}`; holder only, while running; audited. |
| `task.end` | `task_id`, `outcome: "completed"|"aborted"`, `reason?` ≤200, `record?` (the `records.save` content fields; `key` accepted and ignored; `record.task_id` rejected) | Receipt `{task_id, state, started_at_ms, ended_at_ms, calls, failures, refusals, approvals, sessions, duration_ms, records:{for_task}}` plus `browser_pages: {closed, kept, failed}` when the browser sweep ran, `record` when passed, and `record_hint` when a non-trivial task (plan, or ≥3 calls/sessions, or ≥30 s) ends with no record. `record` is validated first; an invalid record (including `record.task_id`) answers `record_invalid` and the Task is **not** ended. A valid record is saved under the reserved `task-end:<task_id>` key, linked to the ending Task, then the Task ends; a storage refusal never blocks ending and the receipt carries `record:{saved:false, error}`. Ends the Task and its call permission; closes the Task's browser pages (each really-closed page is announced as a closed `task.session`; kept/failed pages stay open and are reported honestly); **keeps** terminal Sessions and Runs. An ended Task → `task_ended`. |
| `task.status` | `task_id` | State, title, plan, current step, sessions (`{id, kind, tool, state, started_at_ms, holder, target?}`; `kind` is `terminal`/`browser`/`run`), `session_limit` (128), counters, `last_activity_ms`, `idle_expires_at_ms`, `ai_detached`/`detached_at_ms`, `paused`. Read-only for the holder. |
| `task.list` | `limit?` | The caller's own Tasks, newest first; recovery after disconnect/context loss. Local page list reads use `GET /api/local/tasks?limit=64` (default 20, max 64). |

**Work-badge / end examples** (shape per `docs/CONNECT-MCP.md:154-169`; timestamps illustrative):

```json
// task.begin result (tool content / structured shape)
{
  "task_id": "task-<device16>-<boot>-<seq>",
  "title": "Inspect this machine",
  "state": "running",
  "started_at_ms": 0,
  "plan": [{ "title": "Read host facts" }],
  "origin": "api",
  "idle_timeout_ms": 1800000,
  "idle_expires_at_ms": 0,
  "next": {
    "hint": "Calls you make now run under this task; no task_id is needed per call. Read any related_records with records.get before starting; when done, automatically save any repeatable procedure with records.save or task.end's record, then call task.end. task.list or task.status recovers a task after reconnect.",
    "end": { "tool": "task.end", "arguments": { "task_id": "task-<device16>-<boot>-<seq>", "outcome": "completed" } }
  }
}
```

```json
// task.end result
{
  "task_id": "task-<device16>-<boot>-<seq>",
  "state": "completed",
  "started_at_ms": 0,
  "ended_at_ms": 0,
  "calls": 3,
  "failures": 0,
  "refusals": 0,
  "approvals": 0,
  "sessions": 2,
  "duration_ms": 0,
  "browser_pages": { "closed": 1, "kept": 0, "failed": 0 }
}
```

`task.begin` on `/mcp/all`: an explicit `device` resolves within the token's explicit machine list;
omitted → the gateway's own device if it is in scope, else the token's single in-scope machine, else
`-32602` ambiguous. `task.update`/`task.end`/`task.status` route by the Task id's 16-hex device
prefix when `device` is omitted; an explicit `device` must resolve to that same machine; a prefix
matching zero or several in-scope machines is `task_unknown` (never guessed). `device` is not a base
`task.*` schema field on `/mcp`; the gateway injects and strips it, and the target re-checks
existence and ownership.

### 3.3.2 Call binding and the Task-required rule

- **Current Task.** On `/mcp` it is per MCP connection; on stateless `/mcp/all` it is per holder
  (last `task.begin` for that holder wins). In v2.2.16 a fleet holder is additionally scoped by the
  verified client id (`token:<record>:<caller>#<client_id>`); two clients sharing one fleet token do
  not share current Task/visibility. The local install holder stays connection-scoped for current
  Tasks, but the install credential is one holder for `task.list`/`task.status` visibility (**use
  one install token per concurrent local client, or a fleet token for multi-client access**).
- **Explicit `_meta.summrise`.** `{"task": "<task_id>", "plan_step": <0..n-1>}`; explicit `task`
  always wins over the current binding. `plan_step` maps a Call to a plan step (one step may contain
  several Calls). Malformed `_meta.summrise` (non-object, unknown key, wrong type) is `-32602`; a
  valid Task with a bad step is tool-level `plan_step_invalid`.
- **Session inheritance.** A call naming a Session belonging to a Task inherits that Task; an
  explicit Task that conflicts with the inherited one → `task_session_mismatch`.
- **Task required (v2.2.16 default on AI doors).** A bare non-ambient call with no running Task is
  refused `task_required` before any side effect; the AI doors do **not** auto-create a Task. The
  old auto-Task path (`origin: "auto"`, title derived from tool + scrubbed args) remains only for
  retained legacy/raw bridge paths and older records; the page marks those as auto/no-plan. A full
  automatic Task rotates on the next bare session-creating call there; AI-door Tasks are explicit
  or inherited and never rotate.
- **Legacy contrast (stale in the pre-2.2.16 record, now in git history).** The old MCP/UI contract
  home (§3) described ad-hoc auto-Tasks and `task_required` as "strict mode only". That is **not**
  the current AI-door contract; see 3.12.
- **Errors.** Unknown/evicted → `task_unknown`; ended → `task_ended`; foreign holder →
  `task_not_owned`; paused → `task_paused` / `operator_paused`; handed over → `task_handed_over`;
  foreign Session → `session_not_owned`; plan issue → `plan_step_invalid`; capacity →
  `too_many_tasks`; at the 128-session attribution limit → `too_many_sessions` (data `max: 128`;
  legacy bare automatic session-creating calls rotate instead of refusing; AI-door Tasks must be
  ended and a new one begun).
- **Sessions attributed to a Task.** `runs.exec` attributes the run it created/replayed/stopped as
  `run:<run id>` (kind `run`), at **accept** time (2.2.13) so the live observation frame and Run
  window follow output while the command runs; a replay the Task already holds is idempotent.
  Browser pages are `browser:<target>`. `task.end` keeps run Sessions and closes browser pages as
  above. `browser.shutdown` applies holder + strict Task attribution to every live target/ownership
  row: foreign holder → `session_not_owned`; a Task-owned page/row requires that exact Task; a
  task-less AI caller is refused while any Task-owned page/row exists; operator Panel/Console doors
  still continue a Task's pages. Each Task may attribute at most **128** Sessions (closed records
  still count); the page shows `会话 N/128`.

### 3.3.3 States, interruption, capacity and clear-tests

**States are exactly** `running`, `handed_over`, `completed`, `aborted`, `expired`; `paused` and
`ai_detached` are flags on `running`, not states. Live Tasks, Sessions, pending approvals and
handover are boot-scoped memory; a restart loses them and old ids answer `task_unknown` (no
resurrection).

**Layered interruption (D9):**

1. **Immediate transport/cancel.** On `/mcp`, `notifications/cancelled`, request abort or stream
   close cancels the in-flight Call (`runs.exec`, approval waiter, observation); pending approvals
   cancel with no side effect; audit end records `cancelled` where observed; a drop guard prevents
   invoke after the caller is gone. On `/mcp/all`, per-call work is bounded by its deadline and
   approval by the 60 s TTL (best-effort cancellation; documented limit).
2. **Explicit lifecycle.** AI `task.end`; operator end/pause/takeover/handback; Session close;
   browser pages close on Task end; terminals/runs retained.
3. **Resume.** Task, Session and approval state survive connection loss; the same holder reconnects
   and continues via `_meta.summrise.task`, `task.list`, `task.status`, `task.begin.key`; no auto
   retry.
4. **Orphan cleanup.** Default 30-min idle expiry, renewed by any task-bound call/status; paused
   and handed-over Tasks excluded; optional `idle_timeout_ms` [5 min, 2 h]; emits `task.expired`.
5. **Capacity pressure.** Live Tasks share capacity 20 with a per-holder cap of 8. When full, evict
   the oldest idle running Task (no in-flight call, not paused/handed-over; prefer auto Tasks, idle
   ≥5 min) with `task.expired` reason `"capacity"`, then admit; if none is evictable →
   `too_many_tasks`. Ended-Task retention is 64 (oldest evicted → `task_unknown`). Idle reaper tick:
   5 min; idle expiry is last-resort cleanup, never the interruption mechanism.
6. **Device restart.** Live state is lost; audit remains; old ids → `task_unknown`.

**Disconnect detection (D10).** `/mcp` tracks its stateful MCP session/connection; stream/request
close cancels in-flight work and pending approvals, marks the Task additively `ai_detached: true` +
`detached_at_ms` (it stays `running` and resumable) and publishes `task.detached`; reconnect clears
it (`task.attached`). The hostless mesh treats channel close as caller disconnect; `CallControl` is
plumbed through the direct-target executor so channel close cancels then drains to an audit end
`cancelled`. `/mcp/all` is stateless between calls: no connection exists to observe, so no false
"disconnected" claim is made; `last_activity_ms` + idle TTL + operator end cover it.

**Clear test tasks (2.2.19).** `POST /api/local/operator/tasks/clear-tests {}` removes only *ended*
release/acceptance probe Tasks from this boot's retained Task list and recent call cards. A test
Task is an explicit (`api`) Task whose client name starts with `Summrise Release Probe` or whose
title is an `R-3 … probe`; a bare `Release…` title is not a probe marker (real Tasks can start with
that word and are kept). Running probes are kept and counted in `kept_running`; real/operator Tasks
are never touched; the Task's audit rows and transaction record stay. Core removes ended IDs and
returns `{v:1, ok:true, cleared, task_ids, kept_running, at_ms}`.
Audit row: `operator.tasks_cleared` with count/task_ids/kept_running. The page exposes
`清除发布测试任务 (N)` in the Tasks column, with an inline scope line (ended count; running test
tasks kept), a `测试` tag on test-task rows, and a success notice with the cleared/kept counts and
whether the selected task fell back; `summrise-ops release-cleanup` calls the same route after
ending its running probes. Running Tasks and operator work are never cleared.

## 3.4 Tool surface and profiles

The registry declares built-in tools in **17 capability groups**: `task`, `browser`, `terminal`,
`runs`, `files`, `memory`, `records`, `loops`, `monitor`, `system`, `host`, `screen`, `forward`,
`state`, `journal`, `plugins`, and the internal `txn` group. The AI surface is lean:

| Profile | Count | Tools |
|---|---|---|
| **Core** (default AI surface) | **49** | `task.begin/update/end/status/list` (5); `browser.open/navigate/eval/click/type/screenshot/close/list` (8); `terminal.create/write/read/resize/close/list/screen/goal` (8); `runs.exec/status/list/get` (4); `files.read/write/mkdir/list` (4); `memory.append/update/delete/search/list/export` (6); `records.save/update/delete/restore/get/search/list` (7); `loops.start/status/stop/list` (4); `state.get`, `host.facts`, `screen.capture` (3). |
| **Full** (optional per verified AI credential; the one-button **连接 AI** path uses core) | **19** | `forward.add/remove/list` (3); `monitor.add/remove/list/probe/status` (5); `plugins.list/inspect/logs` (3); `system.process_list/process_kill/net_test` (3); `journal.get/read/day` (3); `host.restart` (1); `browser.shutdown` (1). No tool appears in both profiles. |
| **Operator-only / internal** (never advertised to AI) | **8** | `txn.begin`, `txn.commit`, `txn.abort`; `browser.cast`; `plugins.add`, `plugins.remove`, `plugins.restart`; `records.manage`. |

**Counts:** 49 core + 19 full = **68 advertised AI tools**; 68 + 8 = **76-tool registry**. The
page/legacy catalogue stays 76. A fleet token minted from the page gets the default scope of the 68
advertised tools (the 76 registry except the eight); page-minted temporary read-only tokens use the
core profile; the page's token/profile API is `GET /api/local/clients`, `POST
/api/local/clients/profile`, `GET/POST /api/group/tokens` (admin-only). The split is pinned by
`AI_CORE_TOOLS`/`AI_FULL_TOOLS`/`AI_INTERNAL_TOOLS` in `device/device/src/operator/access.rs`.

**Refusal of the eight on AI doors.** The stateful `/mcp` and token-holding `/mcp/all` targets refuse
all eight at call time with JSON-RPC `-32602` naming the tool and pointing at the advertised tools /
Task API / operator page, **before any Task or transaction and before any target-side audit row**.
`/mcp` refuses at its protocol entry and writes no audit row; on `/mcp/all` the target refuses before
its own audit and the gateway records only the refused attempt in its caller-side audit. They stay
callable on the local page (`Caller::Panel`) and other legacy/grant/principal doors. No internal
tool is in any AI profile.

**Page work transactions (2.2.24).** The page's own tool calls run under the internal page
work-transaction (`txn`) flow, which is exempt from the AI hard contract but still requires the
tool set it needs to be declared. Since 2.2.24 `PAGE_REQUIRED_NO_SESSION_TOOLS` covers **35** tools:
it dropped `records.save` and `records.update` from the 37-tool 2.2.23 list (the page no longer
writes record content) and keeps `records.get/search/list/delete/restore/manage`,
`loops.start/stop`, the memory writes and the pre-existing page tools. A fresh page can therefore
read and maintain records without first opening a page transaction; the evidence probe borrows
the page txn when `records.manage` reports `txn_already_open`. The page's Advanced tool-count copy uses the same constants as the registry
(49 core + 19 full = 68 advertised, 8 operator-only/internal, 76 registry), so it cannot drift.

**Profile semantics.** Profiles filter `tools/list` only, never authorization; the token's `tools`
allowlist also filters the advertised list. A non-internal tool not listed for a profile still
follows existing authorization if called (list-only semantics, by design). Canonical dotted names
are advertised; flattened spellings may at most be accepted silently for robustness, never
advertised twice; `/mcp/all` does not advertise duplicate flat aliases.

**Capability groups** (summary; the authoritative schema is the registry and the page's Tools tab):

| Group | Tools | Profile | Notes |
|---|---|---|---|
| `task` | `task.begin/update/end/status/list` | core | Task API; exempt from the legacy working-transaction gate. |
| `browser` | `list/open/navigate/eval/click/type/screenshot/close/cast/shutdown` | core (actions/screenshot/close/list/open/navigate/eval/click/type); `browser.shutdown` full; `browser.cast` internal | One headless Chrome; first call starts it; fresh profile per launch; screenshot image block (default 512 KiB / 1280 px; `full` 8 MiB / 4096 px local `/mcp` only, refused over `/mcp/all`); `click`/`type` take optional `target`. |
| `terminal` | `create/write/read/resize/close/list/screen/goal` | core | Terminal Session = PTY/SSH/serial; write/runs.exec/files.write/files.mkdir/host.restart ask by default **only if an operator-configured policy asks** (default `ask_tools` empty); `terminal.read` default 64 KiB UTF-8 boundary, explicit `limit` ≤1 MiB local / 96 KiB group. |
| `runs` | `exec/status/list/get` | core | A Run is not a PTY; output default 64 KiB; explicit up to 1 MiB local / 128 KiB group; over-cap not retained (`next:null`); history keeps previews only. |
| `files` | `read/write/mkdir/list` | core | Read default 64 KiB, paging up to 1 MiB local (128 KiB text / 640 KiB base64 group); >1 MiB file refused, not paged; list 1000/page; writes/mkdir ask only if configured. |
| `memory` | `append/update/delete/search/list/export` | core | Device-local memory store. |
| `records` | `save/update/delete/restore/get/search/list/manage` | core (7: save/update/delete/restore/get/search/list); `manage` operator/page-only, never AI; `save` auto-links the running task and takes no `task_id` input | Device-local operation records (`<data>/records.jsonl`): append-only journal, atomic compaction, active 5,000 / 64 MiB, recycle bin 200 / 8 MiB, 16 KiB/record, conservative redaction; no review/approval stage. The AI is the only author (automatic save before `task.end`); the local page reads and maintains records only. See §3.13. |
| `loops` | `start/status/stop/list` | core | Repro loops run a record's `repro.actions` as a background device job; one running loop per device, serial actions, no new permission (a policy Ask is refused `loop_tool_denied`, never prompted), reports in `<data>/loops.jsonl` (50 / 1 MiB). See §3.13. |
| `monitor` | `add/remove/list/probe/status` | full | Up to 16 watched targets. |
| `system` | `process_list/process_kill/net_test` | full | Process inspection/kill, TCP test. |
| `host` | `facts/restart` | `host.facts` core; `host.restart` full | Host facts; restart through the launcher. |
| `screen` | `capture` | core | Device screen capture via the helper; image block, same caps; refused honestly when helper/screen unavailable. |
| `forward` | `add/remove/list` | full | Local relay rules through SSH. |
| `state` | `get` | core | Device state document and health. |
| `journal` | `get/read/day` | full | Reads this machine's record. |
| `plugins` | `list/inspect/add/remove/restart/logs` | `list`/`inspect`/`logs` full; `add`/`remove`/`restart` operator/page-only | Plugin host management; install only trusted (unsandboxed) code from the page. |
| `txn` | `begin/commit/abort` | **never advertised; refused on AI doors (`-32602`)** | Internal legacy; page bridge/old tests; no aliases into Tasks; not shown on the page. |

## 3.5 Events, observation, approvals and operator channels

### 3.5.1 One `/events` SSE for the page

The page has **one live channel: `GET /events` SSE** (self-only, loopback). The current page opens
`/events?approval_ui=0`; the flag declares that this viewer has no approval card. An absent flag or
`approval_ui=1` keeps the legacy approval-capable behavior for old pages/API-driven operators, so an
absent flag never accidentally hides an approval surface.

- **Page presence** is derived from active local `/events` SSE connections, not from a heartbeat.
  The old `/api/local/presence` heartbeat is removed. The listener's viewer cap is **16 tabs**
  (`MAX_VIEWERS_TOTAL`). No active page connection → an Ask does not park; a pending approval is
  cancelled (`approval_cancelled`, reason `page_closed`) when the last page connection closes.
- **Opening replay:** the stream opens with a bounded tail of the **newest 64 journal rows**;
  opening-tail `device` frames carry `"replay": true`; live rows carry no flag. The page ignores
  replayed rows for AI task/call state (the activity rail still draws them as history), applies
  the live `operator.tasks_cleared` event, and reconciles each authoritative
  `GET /api/local/tasks?limit=64` read (2.2.20).
- **Event families** (`docs/CONNECT-MCP.md:525-534`):
  - Task: `task.started` (`origin: "api"|"auto"`; internal legacy only on old paths), `task.updated`,
    `task.ended`, `task.expired` (with reason), `task.detached`, `task.attached`, `task.session`,
    `task.handed_over`, `task.handback`, `task.ended_by_operator`, `task.end_refused`.
  - Call: `call.started`, `call.finished`, `call.denied` (task/session/plan step/trace/tool/scrubbed
    args/duration/client/state).
  - Operator: `operator.paused`, `operator.resumed`, `approval.requested`, `approval.decided`,
    `approval.policy.updated`, `handover`, `handover.started`, `handover.refused`,
    `observe.started`, `observe.stopped`, `operator.tasks_cleared`, `update.rollback_requested`.
  - Observation: `observe.ready`, `observe.frame`, `observe.approval`, `observe.session_end`,
    `observe.lagged`, `observe.end`; with no task filter, group streams also push `observe.tasks`
    (initial read-only summaries) and `observe.task` (one changed summary, ≤32 tasks; no holder,
    credential or client).
- **Bounded reads only on boot/reconnect/after unknown/409:** `GET /api/local/operator`, `GET
  /api/local/tasks`, `GET /api/local/tasks/:task_id`, `GET /api/local/clients`,
  `GET /api/group/tasks?device=` (fallback only). **No polling** anywhere: no periodic timer polls
  task lists, approvals, presence or observation; `≤2 fps` is coalescing/throttling of pushed
  events, not a poll loop.
- **UI immediacy.** On a stateful disconnect the topbar shows `AI 已断开` immediately (and
  `AI 已暂停` when paused); observation failure states are named; `/mcp/all` between-call
  statelessness is documented, not disguised.
- **Write-ahead pairing.** Operator end writes intent (`task.ended_by_operator`) before the state
  change; a failure appends `task.end_refused`; a retry may append the intent twice. The outcome is
  the Task state + event (+ audit row on success), not a count of intent rows.

### 3.5.2 Read-only observation

| Channel | Contract |
|---|---|
| Local page | `GET /api/local/observe?task=<task_id>[&session=<session_id>]` SSE. |
| Group page | `GET /api/group/observe?device=<64-hex>[&task=<task_id>[&session=<session_id>]]`; caller bridge over the target's `observe.follow` mesh `Kind::Stream`. |
| Group fallback | `GET /api/group/tasks?device=<64-hex>` — bounded one-shot read only for reconnect/error. |

- **Strict params:** unknown/extra → `400 invalid_request`; `session` requires `task`; group `device`
  is a 64-hex id.
- **Pre-SSE refusals are JSON:** `404 task_unknown`, `409 task_ended`, `409 task_handed_over`,
  `404 observe_unknown_session`, `503 observe_limit` (`Retry-After: 2`), `503 audit_unavailable`,
  `403 loopback_only`. Group admission: mesh-authenticated caller, target is this device, caller is a
  current canonical member with matching group/epoch (a carried canonical proof may advance a lagging
  target; a bare higher epoch is never accepted; the merged view is re-checked for target-self,
  membership, group id and epoch before task resolution; a proof carrying the caller's removal is
  refused `not_a_member`).
- **Frames are pushed from source events** — process journal (task/call/approval/operator events),
  terminal output notifier, existing browser screencast frame notifier (started on first observer,
  stopped on last; never launches Chrome or a side-effect tool), boot-scoped live-run watch (a known
  run session is re-read on every live-run store change so it streams while still running). Signals
  are coalesced to at most **2 fps**; unchanged frames omitted; reconnect starts with fresh
  `observe.ready`.
- **Bounds:** 8 connections process-wide, 4 per Task, 16 observed sessions per connection; per-
  connection queue 32 drops oldest + `observe.lagged`; terminal text 80 lines / 16 KiB; browser
  JPEG/PNG ≤512 KiB and ≤1920×1200; Run output tail 16 KiB. `observe.ready` carries `source`,
  `device_id`, `task_id`, `state`, `paused`, `sessions`, `pending_approvals`, `fps: 2`,
  `max_frame_bytes: 524288` and the caps. `observe.end` reasons include `task_ended`, `task_expired`,
  `handed_over`, `task_removed`, `holder_changed`, `session_end`, `page_closed`,
  `subscriber_closed`, `server_stop`.
- **Strictly read-only:** no input/write/resize/close, no holder change, not a tool or Call record,
  no persistence/replay, no per-frame audit; Files and Screen are never observed. Ends on page
  close, subscriber close, Task end/handover/expiry, session end, holder change or device stop.
- **Page consumers:** `observeApi.ts`, `observeState.ts`, `useTaskObserve.ts`,
  `useRemoteObserve.ts`; UI labels `只读观察 · 终端会话 #1` / `浏览器会话` (read-only), no editable
  cursor/input. The current in-task `操作显示` card is a projection of this observation (active
  call/tool, honest badge, newest frame; `放大` dialog read-only).
- **Task Run tail:** the task Run window shows that Task's observed output tail; local Runs history
  keeps metadata only and never claims output bodies.

### 3.5.3 Approvals (backend / legacy viewer — not the current page)

Authorization and approval are two gates; `Deny` from token scope/policy is never bypassed by
approval. A Call that hits `Ask` or the target's approval policy creates a pending approval on the
target machine **without executing**; the Call waits at most `min(call deadline, 60 s)` (TTL floor
500 ms).

- **Policy:** per target machine, per verified credential key (`install`, `token:<record>`,
  `principal:<id>`, `grant`), **never `clientInfo`**. Default `ask_tools` is **empty** (since 2.2.3,
  the product's automation default); browser actions default `allow`; read-only tools never ask (a
  closed `READ_ONLY_TOOLS`; adding one is `400 invalid_policy`); `ask_tools` ≤64. Stored device-local
  in `<data>/approval-policy.json` (owner-only, atomic write, revision CAS); missing → automatic
  defaults; corrupt/unreadable → conservative fallback asking the old five tools plus browser
  actions, never less asking. The current page has no approval-policy editor; the device-local
  policy route remains (`GET|POST /api/local/approvals/policy`).
- **A2 (2.2.15):** the 2.2.14+ page declares `approval_ui=0`; with only non-approval viewers an Ask
  fails fast `approval_unavailable` (`cause: no_approval_surface`), creates no pending row and does
  not wait. A legacy approval-capable `/events` viewer (pre-2.2.14 page, API-driven operator, tests)
  keeps the pending/allow/deny flow.
- **Legacy flow:** `/events` pushes `approval.requested` (page-only `approval_id`, Task, call/trace,
  tool, args summary, session, expiry, client); the viewer shows `等待确认` and `允许一次` / `拒绝`.
  Allow executes **once** with the same exact arguments and returns the result; deny, expiry,
  disconnect, Task end/pause/handover, missing page or unavailable state is a structured refusal
  with no side effect. Pending cancels on caller disconnect, Task end, pause/handover or page close.
  No reuse, no argument change, no always-allow/remember.
- **Limits:** 32 pending process-wide, 4 per holder, 4 per Task, 10 decisions/s (`429
  rate_limited`), recent ring 32. `approval_id` is page-only and never sent to AI; summaries use
  redaction; audit/events carry no argument payloads or secrets.
- **Endpoints:** `GET /api/local/approvals?task_id=`; `POST /api/local/approvals/:id/decision
  {decision:"allow_once"|"deny"}`; `GET|POST /api/local/approvals/policy
  {client_key?, ask_tools?, browser_actions?, expected_revision?}`. Decision bodies are strict
  (extra fields refused).
- **Closed errors:** `approval_denied`, `approval_expired`, `approval_cancelled`,
  `approval_unavailable`; page: `404 approval_unknown`, `409 approval_not_pending` /
  `approval_expired` / `approval_cancelled`; `409 policy_conflict`, `400 invalid_policy`, `503` when
  audit cannot be written (no change). `approval_required`/`-32002` exist only on legacy internal
  paths, never on new AI flows.
- **Boundary:** only the target's loopback + same-origin page decides; group pages see
  waiting/result read-only; no group/mesh route for decisions; the AI cannot self-approve or edit
  policy.

### 3.5.4 Pause, takeover, handback and end (backend / break-glass)

These are operator channels on the executing machine's local API; the current page renders **no**
control for them. They remain for API compatibility, policy, rollback and break-glass.

- **Pause:** `POST /api/local/operator/pause {scope:"all"|"task", task_id?, paused, reason?}`. New AI
  Calls are refused `operator_paused` / `task_paused` with a retry hint; page Calls are exempt;
  in-flight Calls finish by default (cancel one via `POST
  /api/local/operator/calls/:trace/cancel {}`); only the operator resumes; no cross-machine pause.
  Audited; events `operator.paused` / `operator.resumed`.
- **Break-glass stop:** `POST /api/local/operator/stop` pauses all AI work, cancels every pending
  approval and every in-flight call, audits `operator.paused` with reason `operator_stop`, and
  returns counts; resume via `POST /api/local/operator/pause {scope:"all", paused:false}`. Called by
  the tray/menu **Stop AI Work** / **Resume AI Work**, `scripts/operator-stop`, and the local
  operator API. Loopback + same-origin, no bearer; no system-wide hotkey.
- **Takeover:** `POST /api/local/operator/tasks/:task_id/takeover {sessions?}` pauses the Task,
  cancels pending approvals, cancels/waits for in-flight Calls on the selected Sessions (default all
  active; drain ≤5 s else `409 calls_in_flight` with rollback), atomically transfers those Sessions
  to the page holder (`panel`), writes `handover` + `task.handed_over`, and ends observation. The
  page would continue in the same Terminal/Browser window (`你已接手`); handed-over Tasks are exempt
  from idle sweep and persist across page close/reload/reconnect (not device restart); the AI cannot
  reclaim or self-restore.
- **Handback / end:** `POST /api/local/operator/tasks/:task_id/handback {sessions?}` returns Sessions
  to the AI holder and resumes the Task (`task.handback`); `POST
  /api/local/operator/tasks/:task_id/end {outcome, reason?}` ends it (`task.ended_by_operator`).
  Page-only and audited; operator end requires a paused or handed-over Task (`task_not_paused`
  otherwise). Write-ahead pairing as in 3.5.1.
- **Group boundary:** target verifies membership/epoch on `observe.follow`; remote pages receive
  frames/approvals/Task summaries read-only. There is **no group/mesh route** for approval, pause,
  takeover, handback or end.

## 3.6 Local page API

All routes below are on the loopback listener and under the local browser gate unless stated. They
are page-only; no AI token can call them and none is an MCP tool.

| Route | Method | Purpose / notes |
|---|---|---|
| `/` | GET | The embedded local page (`dist/index.html`, React 19 single HTML bundle). |
| `/session` | GET | Local scope + this machine's name/version; no cookie. |
| `/health`, `/api/health`, `/api/state` | GET | Health/state (programmatic gates as documented). |
| `/events` | GET | One self-only SSE; the page uses `/events?approval_ui=0`; 16-tab viewer cap; opening replay newest 64 journal rows marked `replay:true`. |
| `/journal/read` | GET | This boot's journal window (local scope). |
| `/api/local/tasks` | GET | Bounded Task summaries, newest first; `limit` default 20, max 64; adds local-page `failures`, `last_tool`, `active_call`; response `{tasks, total}`. |
| `/api/local/tasks/:id` | GET | One Task's status document + recent call cards (max 64); unknown/malformed → `404 task_unknown`; never guesses. |
| `/api/local/clients` | GET | Known AI credentials/observations + `profiles` table. |
| `/api/local/clients/profile` | POST | Per-credential `core`/`full` profile choice (stored in `<data>/ai-tool-profiles.json`). |
| `/api/local/connect` | POST | Returns `{endpoint, token, config}` (no-store) for the current install token; missing token → `503 install_token_unavailable`. The page builds the connection code; it does not render the token inline. |
| `/api/local/install-token/rotate` | POST | Replaces the install token (overwrites the file, preserves ACL/ownership, updates memory) → `{rotated:true}` (no-store); no plaintext; missing token/file → `503`; write failure → `500 install_token_write_failed`. Every old `/mcp` client loses access on its next request. |
| `/api/local/update` | GET | `{current, previous, can_rollback, rollback_version?, reason?, install_root}` (no-store); current/previous facts + rollback eligibility. |
| `/api/local/update/rollback` | POST | Requests the launcher's verified previous-version handoff; `{status:"rollback_handed_off", version, handoff, in_progress:false, deduplicated:false}`; duplicate requests while in flight/accepted are deduplicated; refusals are structured (see 3.10). |
| `/api/panel/update` | POST | The **更新** tab's manual update check: a same-origin form POST that writes a request file the scheduler consumes; it does not contact the mirror itself. |
| `/api/local/approvals` | GET | Pending/recent approvals; page-only; legacy/operator use. |
| `/api/local/approvals/policy` | GET/POST | Device-local approval policy (revision CAS); not edited by the current page. |
| `/api/local/approvals/:id/decision` | POST | `allow_once`/`deny`; strict body; page-only; legacy viewer/API operator. |
| `/api/local/operator` | GET | Bounded operator snapshot (bounded boot/reconnect read). |
| `/api/local/operator/pause` | POST | Pause/resume all or one Task; operator channel. |
| `/api/local/operator/stop` | POST | Break-glass pause-all + cancel calls/approvals. |
| `/api/local/operator/calls/:trace/cancel` | POST | Cancel one in-flight Call. |
| `/api/local/operator/tasks/:id/takeover` | POST | Take over selected Sessions (`panel`). |
| `/api/local/operator/tasks/:id/handback` | POST | Return Sessions to the AI holder. |
| `/api/local/operator/tasks/:id/end` | POST | End a paused/handed-over Task. |
| `/api/local/operator/tasks/clear-tests` | POST | Body `{}` only (extra fields refused); clears ended release/acceptance probe Tasks; returns `{v:1, ok:true, cleared, task_ids, kept_running, at_ms}`; audited `operator.tasks_cleared`. |
| `/api/local/observe` | GET | Read-only observation SSE for one Task (and optional session); strict params. |
| `/api/local/mcp` | POST | The page bridge to this machine's tools; not an AI door; raw answers; used by the page's tools/legacy flows. |

**Gate failures:** `403 loopback_only`, `421 host_not_allowed`, `403 origin_not_allowed`. The local
page has no login/cookie; AI tokens never grant page access. `/api/local/operator` and the task
reads re-check loopback as defense in depth. Body parsing is strict where specified (for example
`clear-tests {}` and approval decision bodies).

**Page address table** (not API, but part of the page contract; `device/console-page/web/src/localRoutes.ts`):
`#home` (workbench), `#records` and `#records/<id>` (operation records), `#settings/access`, `#settings/update`, `#settings/devices`,
`#settings/advanced`. Legacy addresses redirect: `#access` / `#fleet/access` → `#settings/access`;
`#fleet/<page>` and `#machine/.../machine` → `#settings/devices`; `#machine/.../tools`,
`#capabilities`, `#plugins`, `#device/memory` → `#settings/advanced`; retired local tool tabs →
`#home`; unknown fragments are not routes (an in-page anchor such as `#updates` must not move the
page). Task selection is page state, not an address; selected task/pin/route/locale persist locally.
An invalid route falls back to the workbench; a valid remembered route is restored on boot.

## 3.7 Group page API, tokens and authority

Group page routes are local page routes under the local browser gate; the target of any remote call
verifies membership/credential itself. Route families (not exhaustive; authoritative routes are in
`device/device/src/http/router.rs` and `docs/ARCHITECTURE.md`):

| Family | Examples | Notes |
|---|---|---|
| Status/discovery | `GET /api/group/status`, `GET /api/group/fleet`, `GET /api/group/audit`, `GET /api/group/tasks?device=` | Local canonical status; per-peer observations (advisory); group audit fanout; one-shot remote Task read fallback. |
| Lifecycle | `POST /api/group/create`, `join`, `leave`, `invite`, `invites`, `invites/:id/revoke`, `promote`, `accept`, `pair`, `pair/redeem`, `rename`, `machines/:id/remove`, `sync`, `epoch`, `epoch/bump`, `compact` | Create needs a 64-hex recovery-anchor public key (no in-page keygen/no create-without-anchor); join uses invite link/code and signed state; admin operations need quorum/acceptance where required. |
| Policy/proposals/recovery | `POST /api/group/policy`, `proposals`, `proposals/:id/sign|withdraw|decline`, `proposals/export|import`, `recovery`, `recovery/export|import|accept`, `enroll` | Policy fence advances epoch and revokes fleet tokens; admin conflict pauses admin changes until anchor recovery; proposal/export blobs support offline recovery. |
| Tokens | `GET/POST /api/group/tokens`, `DELETE /api/group/tokens/:id` | Admin-only (`GET` refuses a member with `403 admin_required`); mint requires explicit non-empty `device_ids` (`explicit_scope_required`); shown once; stored as hash + metadata; tombstoned on member removal; policy/epoch changes invalidate all old fleet tokens. |
| Remote page tools | `POST /api/group/mcp` | The page's remote door; one direct hop; page caller grant; never an AI token; never opens with an AI token. |
| Observation | `GET /api/group/observe` | Read-only remote observation over `observe.follow`; see 3.5.2. |

**Token scopes and revocation.**

- **Install token:** local `/mcp` only; 64 hex in `<data>/token`; no `srm_…` or grant accepted at
  local `/mcp`; rotate via the page; treat as this machine's password; never in a URL/repo/shell
  history/screenshot.
- **Fleet token (`srm_…`):** the group credential. Opaque random bearer; only its SHA-256 hash and
  metadata are replicated (kind `fleet`, explicit non-empty `device_ids`, `tools`, `allow_destructive`,
  created/expiry, issuer, epoch, revocation). Minted/revoked by a group admin in **设置 → AI 接入**
  (or group panel); shown once. The target verifies caller membership, token record/hash, epoch,
  explicit machine list, tool allowlist, destructive consent and expiry on every call. A token's
  `tools` list is a **snapshot from its mint time**; a later release adding tools does not rewrite
  an existing token (the credential API reports tool count vs current default plus
  `missing_tools`/`extra_tools`/stale warning; re-mint to pick up new tools). The page's **连接 AI**
  default: `AI <n>`, `device_ids` this machine only, `allow_destructive: true`, no `tools` (current
  default 68 advertised tools), no expiry; **临时只读连接** (advanced): this machine,
  `tools = PINNED_PROFILES.core`, `allow_destructive: false`, 1800 s. A token is standing
  authorization, not per-call approval. **No `last_used` per call**; Activity rows carry
  `credential_name` when written after 2.2.12.
- **Page caller grant:** internal, short-lived, signed by the caller device for one page
  caller→target call, bound to group/caller/target/epoch/nonce and a stable page-holder id; never an
  AI credential, never shown to the operator, never accepted on `/mcp/all`.
- **Revocation:** member removal tombstones tokens scoped to that machine; an admin removal/leave,
  **policy change**, or explicit epoch bump advances `token_epoch` and invalidates all old fleet
  tokens (including outstanding QR invite tokens); re-mint/re-onboard. `POST /api/group/policy` and
  epoch-bump responses carry `revokes_fleet_tokens: true`, `tokens_revoked` and a `warning` that
  says so (2.2.17). The page's AI access panel warns accordingly.
- **Group state:** fleet reads (`status`, `fleet`, `tokens`, `invites`, `proposals`, `recovery`)
  answer from local state without waiting on a peer; `fleet` reports per-peer observations. Presence
  is each machine's authenticated mesh observation ("as seen by this machine"), advisory, never
  authorizing. Offline/last-seen are local observations; partial peer failures are named.
- **Activity fanout:** `GET /api/group/audit?limit=200` reads only `scope: group` rows from reachable
  members over a member-authorized read RPC with **5 s overall / 1.5 s per peer / ≤200 rows per peer
  per page**; merges caller/target rows by trace; reports partial results and per-member
  availability. `window {limit, returned, before_ms, oldest_ms, has_more}`; `before_ms=<oldest_ms>`
  pages strictly older. The merged page is capped at 200. Source is direct-MCP call rows only;
  group/admin/token-lifecycle events are not in the feed. Store: `<data>/group-audit.jsonl` with one
  rotated generation (`group-audit.1.jsonl`, 8 MiB each). Local `/mcp` calls never enter it. During
  a rolling upgrade, an older peer's `audit.read` may reject the paginated request and appear
  partial/unreachable; calls are unaffected.

**Group create/join/recovery rules (summary).** Creating a group is local genesis with a group name
and a required 64-hex recovery-anchor **public** key; the page runs
`summrise-device hostless-genesis anchor-keygen` guidance and accepts only the public key; the
private key stays offline. Invites are single-use member-only (one-time code + `summrise://join?...`
+ unsigned bootstrap hints of 2–3 peers/direct addresses or a broker URL/pin); the group id and
signed fence chain are truth; hints are discovery only; a host-shaped address field is rejected
(`host_address_retired`). Every fence clears outstanding invite codes; reissue after a change. A
removed machine keeps local data, shows a removed notice and can re-join only with a fresh invite
causally after removal. Three or more admins can remove a lost/compromised admin anchor-free;
admin removal/leave needs quorum; a member is promoted only with their own acceptance; two valid
conflicting admin fences at the same generation deadlock admin changes until an anchor-signed
recovery fence resolves it (retracted operations/invites are dropped). Only the anchor can rotate
the anchor; admin quorum cannot. Losing the anchor removes break-glass recovery; anchor compromise
is root compromise.

## 3.8 Files: listing, paging, reads and the 84T case

### 3.8.1 `files.list` — old and new contracts

`files.list` lists a directory under a declared root, sorted by name. The **old contract is
unchanged**: without `offset`, the answer is a plain array of at most **1000** entries, and a
directory over 1000 is a typed refusal (never a silent prefix). **2.2.21 added** an optional
zero-based `offset` (minimum 0) and the paged envelope:

```json
// Request (paged)
{ "name": "files.list", "arguments": { "path": "", "offset": 0 } }

// Response (2.2.21+, offset present)
{
  "entries": [
    { "name": "docs", "kind": "dir" },
    { "name": "notes.txt", "kind": "file" }
  ],
  "offset": 0,
  "total": 1167,
  "next_offset": 1000
}
```

- With `offset`, the answer is `{entries, offset, total, next_offset}` holding at most **1000**
  sorted entries from that zero-based position. `next_offset` is `null` at the end; an offset past
  the end is an empty page with the real `total` (not an error). The page checks pages are
  advancing (`next_offset > offset`) before continuing.
- The `root` argument (previously accepted by the parser but absent from the advertised schema) is
  now in the `files.list` schema, alongside `offset`. Root semantics: `workspace` is the default and
  the only root always present; `shared` is optional operator-configured storage exposed only when
  the device was launched with it (sending `shared` without it returns the device's sentence).
- The 1000-entry refusal now says to pass `offset`; the device pages any folder. **No protocol
  change beyond the additive paging envelope/schema**: old array answer and old refusal stay.
- **Page-side display bound:** the Files tab follows `next_offset` up to **5000** entries. Past that
  it does not silently truncate and does not call the folder unreadable: it reports the folder's
  real count and points to the terminal or a subfolder. The page parses the paged envelope; an
  unexpected shape is an error, never an empty folder.

**Device refusal versus transport failure (page copy).** The Files page classifies the failure:

- **Typed device refusal / machine answer** (`ToolError.fromDevice`): the device answered, so the
  machine *did* reach the folder and could not read it. A tool refusal (`result.isError`) and a
  JSON-RPC error object answered over HTTP below 500 both count as the machine answering; a lost
  response, a 5xx or a non-JSON proxy answer stays on the transport path. The visible sentence says
  the machine could not read the files root / folder and to refresh and try again; the machine's own
  answer is shown in the line's visible "machine's answer" disclosure. It does **not** say "check
  that the machine is online". JSON-RPC codes get a code-specific next step: `-32602` says the
  request's arguments did not fit and suggests refreshing in case the page and machine are
  different versions; `-32001` names the missing authorization and points at AI connection / group
  permissions; `-32603` names an internal machine error. Unknown codes keep the machine's sentence.
- **Transport failure:** the machine could not be reached; the visible sentence keeps the old
  `... check that the machine is online` wording.
- **Legacy console panels:** a machine answer (a tool refusal, `{ok:false,error}` over a delivered
  answer, or a JSON-RPC error) is quoted visibly in the failure line instead of only in a tooltip;
  the "check that the machine is online" sentence is reserved for transport failures. Shared copy
  lives in `legacyReadFailure.ts`.

Runs, Screen, Terminal (`jsonRpcFailure.ts`), and the legacy console panels that the local page does
not mount (`MemoryPanel`, `PluginList`, `ServicesWatched`, `SystemPage` via `legacyReadFailure.ts`)
apply the same machine-answer / transport split.
- **Folder over the page bound:** `此文件夹有 <total> 个条目，超过页面可显示的 5000 个。请使用终端浏览，或打开子文件夹。`
  (English: `This folder has <total> entries, more than the page lists (5000). Use the terminal to
  browse it, or open a subfolder.`). No `title`; the count is the action.

The exact current strings are in `device/console-page/web/src/FilesPage.tsx:220-250`. The earlier
generic sentence `The files root could not be read. Refresh the list, or check that the machine is
online.` is now only the transport branch; the 2.2.21 fix is that a device refusal no longer falls
through to it.

**84T case (the release trigger).** At diagnosis 84T's workspace root held **1167 entries = 1129
files + 38 directories**, above the device's `MAX_LIST_ENTRIES = 1000`. Before 2.2.21 the Files tab
showed the generic "could not read / check online" sentence, with the real device refusal only in
the `title`, so a large folder looked like an offline machine. After 2.2.21, the tab reads page 0
(1000 entries, `total`, `next_offset=1000`) and the last page, and lists the root. **Live proof on
2.2.24 (current, pass):** `files-live-224.log` reports on 84T `files.list total=1172`, 2 pages,
Files tab rows=1172, summary `1172 entries: 39 folders, 1133 files.`, no alert; 9VH `total=248`,
1 page, rows=248, summary `248 entries: 11 folders, 237 files.`; the shared root is not configured
and shows the typed missing refusal. The 2.2.23 live check (historical) observed 84T `total=1171`
(1132 files + 39 folders; `files-live-223.log`) and 9VH 247; 2.2.22 observed 1170 (1131 files + 39
folders; `files-live-222.log`); 2.2.21 observed 1168 (1129 files + 39 folders; `files-live-221.log`);
the diagnosed 1167 case became 1168, 1170, 1171, then 1172 as the workspace changed (NOTES.md). The paging path is the same (page 0 + remainder, well under the
5000-entry page bound), so the live runs prove the fix.

### 3.8.2 `files.read`, `files.write`, `files.mkdir`

- **`files.read`** default page: **64 KiB** (`OUTPUT_CAP_BYTES`); explicit `cursor` / `max_bytes`
  up to **1 MiB** per call on local `/mcp`; over `/mcp/all` clamped to **128 KiB raw text** or
  **640 KiB encoded base64** (480 KiB raw), with a `note`. Base64 pages decode independently
  (`floor(cap/4)*3` raw bytes per page; `next_cursor` is a raw byte offset; base64 `max_bytes` ≥4
  and above 1 MiB is invalid `-32602`). Text cuts back to a UTF-8 boundary (a cursor inside a
  character advances to the next boundary). A truncated answer is marked `truncated` with the
  cursor/`next` and byte counts (`bytes`, `returned_bytes`, `cap_bytes`, `available_bytes`); a
  whole-file page at cursor 0 is one plain text block, a truncated page is the text block plus a
  small JSON metadata block.
- **1 MiB file limit:** `files.read` / `files.write` refuse a file larger than **1 MiB**
  (`MAX_FILE_BYTES`) — a refusal, not a window. `cursor` does not turn a >1 MiB file into a page;
  base64 does not bypass the cap, so an over-cap file cannot be opened/downloaded. The page's Limits
  copy says this.
- **`files.write` / `files.mkdir`:** write/upload replaces the whole file (same-name upload
  replaces); both capped at 1 MiB; no delete or rename tools exist, so the page offers neither.
  Changes are audited calls and use the same holder/policy gates.
- **No `files.list` page beyond 5000 in the page UI:** the device can page any folder with
  `files.list offset`, but the page's display bound is 5000; the terminal/subfolder is the route
  beyond it.

## 3.9 Output, image and `/mcp/all` contracts

### 3.9.1 Output caps (AI doors)

| Tool | Default page | Explicit maximum | Group (`/mcp/all`) clamp | Notes |
|---|---|---|---|---|
| `files.read` | 64 KiB text / 64 KiB-encoded base64 | `max_bytes` ≤1 MiB (base64 min 4) | 128 KiB raw text; 640 KiB encoded base64 | >1 MiB file refused; cursors; base64 pages independently. |
| `runs.exec` | 64 KiB | `max_output_bytes` ≤1 MiB | 128 KiB raw stdout+stderr | Over-cap output **not retained**; `next:null`; redirect to a file and read with `files.read`; deterministic **no re-run hint**; `idempotency_key` never echoed; history previews 2,048 chars only. |
| `terminal.read` | 64 KiB | `limit` up to 1 MiB local; above ceiling **clamped** with `note` | 96 KiB raw (data + base64 copies) | `limit` below 1 invalid; default UTF-8 boundary; carries both `data` and `data_base64` (raw-cut invalid bytes: `data` lossy, `data_base64` exact). |
| `browser.eval` | 64 KiB | `max_bytes` ≤1 MiB | 128 KiB raw | Truncated answer carries `truncated`/cursor/bytes. |

Above the local ceiling (`files.read`/`runs.exec`/`browser.eval` `max_bytes` >1 MiB or <1) is
invalid `-32602`. `runs.*` long-call deadlines are 630 s gateway / 640 s caller floor / 625 s target
return / 620 s tool budget; an explicit async run may return its run id by 625 s and be retrieved
later. The caller's own HTTP timeout must sit above its class (35/65/640 s). An executed failure
keeps `isError: true` and its `structuredContent` is capped the same way.

### 3.9.2 Images (AI doors)

`browser.screenshot` and `screen.capture` return MCP **image content blocks** (base64 inside the
protocol, no base64 JSON in model text) plus a small metadata block (`mime`, `bytes`, `width`,
`height`, `full`, `scaled`, `truncated`, `next`, plus `original` when scaled).

- Default AI-facing cap: **512 KiB PNG / 1280 px longest side**.
- `full: true` opts into **8 MiB / 4096 px** on **local `/mcp` only**.
- Over `/mcp/all`, `full: true` is **refused up front, before the capture runs**, naming the 1 MiB
  group mesh frame; use the default capture or the target's local `/mcp`. A scaled default capture
  carries a note and **no `full` next step**.
- `format: "json"` returns a single JSON text block for non-vision clients. A capture that cannot
  fit is refused honestly.
- PNG input is decoded only when it exceeds the cap; IHDR dimensions are guarded **before
  allocation** (>40,000,000 px, or a decode buffer over 160,000,000 bytes, is over the safe decode
  limit; a malformed/oversized header never allocates the declared image).
- `browser.cast` is not advertised to AI; page observation uses the event-driven observation/cast
  subscription (existing browser only; no launch).

### 3.9.3 `/mcp/all` transport ceilings and failures

Answers over `/mcp/all` ride one **1 MiB group mesh frame** (`MAX_FRAME_BYTES`). The gateway clamps
explicit pages to reachable values and states the applied cap in a `note`:

- **128 KiB** raw text: text `files.read`, `runs.exec` stdout+stderr, `browser.eval`;
- **640 KiB** encoded: base64 `files.read` (480 KiB raw);
- **96 KiB** raw: `terminal.read` (answer carries both `data` and `data_base64`).

Default pages fit; every `next` hint asks for a reachable page and never points at `full`. A target
answer that still serializes over 1 MiB is **not relayed**: the gateway returns a structured MCP
tool error (`isError: true`, `structuredContent.code: "answer_too_large"`, `cause: "frame_limit"`,
`target`, `tool`, `may_have_run: true`, `frame_bytes`, `frame_limit`, `next_action`, plus `run_id`
when known). The tool may have run and the target's audit still records it, so the caller checks
Activity and, for runs, redirects to a file — never re-runs blindly. A target answer over 1 MiB is
not silently truncated; the error is explicit.

**Group deadlines** (one hierarchy; caller sends the deadline):

| Class | Gateway | Caller HTTP floor | Target returns by | Tool budget |
|---|---|---|---|---|
| non-`tools/call` (list/read/etc.) | 30 s | 35 s | 25 s | 20 s |
| ordinary `tools/call` | 60 s | 65 s | 55 s | 50 s |
| `runs.*` | 630 s | 640 s | 625 s | 620 s; explicit async may return run id by 625 s |

Failure responses: target offline/unreachable → `503 target_unreachable` + `Retry-After` (local
tabs unaffected); rate limit → `429 rate_limited` + `Retry-After`; timeout → `504` with structured
timeout/cancel payload and trace; stale epoch → `401 stale_epoch`; unknown/removed/non-member
target → `404 unknown_device` (anti-oracle). A `503` is a transport answer (never reached the
target); a failure that never reached a served target is never reported as a tool result. The
caller's outbound row and target's ingress row join by trace. **No automatic retry** of a
non-idempotent Call; `unavailable`/`bad_gateway` means no tool ran; an interrupted call may have
run — check Activity or the Task's calls before retrying; `task.begin.key` is for idempotent Task
creation. Backend statuses: `401` with `WWW-Authenticate` for missing/stale/unknown bearer; `403`
for a non-fleet credential on `/mcp/all` or a non-member; `404 unknown_device`; `415/406`;
`400` malformed JSON-RPC envelope; `413` oversized body/frame; `429`; `503`;
`504`.

## 3.10 Release, update and rollback contracts

### 3.10.1 Release artifacts and the pointer

The release shape is the **8-role / 22-asset** staged bundle:

- **8 roles:** `launch`, `device`, `helper`, `desktop`, `setup`, `hub`, `broker`, `relay`.
- **22 assets:** 8 role artifacts + `inventory.json` + `release-<version>-<channel>.json` + 10
  per-role/document sidecars + `READY` + `SHA256SUMS`. (The exact 2.2.24 list is in
  `/home/zss/lf-evidence/2.2.24-release/artifact-verified.json`; the 2.2.23 list is in its own
  evidence root.)
- **Mirror layout:** `/installers/releases/<version>/canary/` (e.g. 2.2.24: 22 files; origin
  `https://console.saisi.online/installers/releases/v2.2.24/canary/`).
- **Pointer:** `https://console.saisi.online/installers/release-canary.json` — 605 bytes; its
  SHA-256 is the pointer SHA (2.2.24: `579230772c8b0f2ef932d5e586e0945052a7c7f6148dca231ed96b5e0e104393`;
  previous/rollback 2.2.23: `d99eb5d0f61e1cd731349eb94d6878d4b33f01bf8ceb30f5f281192b0847a1e1`, whose
  previous was 2.2.22 `0bef945a…`).
  The pointer names the release document and the rollback/previous release.
- **Release document:** `release-2.2.24-canary.json` (605 bytes; internally signed with the
  release key) names the device asset and SHA; `inventory.json` lists the role names/sidecars;
  `SHA256SUMS` covers the leaves and `READY` is its SHA-256; 10 sidecars cover the 8 roles plus
  inventory and the release doc. `SummriseSetup-2.2.24-canary.exe` and the Windows payload carry
  E2a internal-trust Authenticode; the root is committed in `device/installer/signing/`.
- **Pipeline:** source CI (five jobs) → installer CI (build + E2a sign/verify) → draft GitHub
  release with 22 assets → `candidate-check` (asset set, no console/shell, canonical sidecars,
  SHA256SUMS, inventory, release doc, 10 sidecar signatures, release-document signatures, pointer
  untouched) → publish → install mirror → advance pointer → `verify-release` (mirror/pointer/
  rollback/git tag checks) → hub switch → device rollout → auto-record DSH proof → live verify/
  D2/Files/records-loops probe/R-3/rollback/cleanup → docs closeout. The full runbook for 2.2.24 is
  `/home/zss/lf-evidence/2.2.24-release/RELEASE-RUNBOOK-2.2.24.md`.

**2.2.24 observed state:** source CI `52928628350` (attempt 1, 5/5 jobs) success on `20893882`;
installer CI `52931947532` (attempt 1, both jobs: Linux hub/broker/relay, Windows installer)
success with a 22-asset draft; candidate `CANDIDATE_OK 22 assets (8 roles; signatures verified)`;
release published (`505128897`, 22 assets, prerelease, published `2026-12-31T09:04:42Z` =
17:04:42 +08); mirror installed 22 files; pointer advanced to 2.2.24 (`57923077…`, previous
2.2.23 `d99eb5d0…`); `verify-release` 67 PASS / 0 FAIL; installer artifact verified 22 files
byte-for-byte (`ARTIFACT_VERIFIED ok=22`); pre-publication `check-inputs.sh` 157 PASS (only
`docs-ci-run`/`probe-token` pending); hub switched to 2.2.24 `role: node`; group `Local` 3/3 at the
hub; oracle target `45162` (from `49684`); **9VH and 84T both `ROLLOUT_OK` on 2.2.24** (previous
2.2.23; data/ACL/keys/desktop preserved; F3 4→0; page 11,412,326 B, 53/53 markers). The pointer
advance let each device's scheduled update check apply 2.2.24 in the same window (`update.applied`;
the panel state labels the check `trigger="schedule"`, the event itself carries no trigger),
overlapping the rollout's verified Setup attempt 1; both still verified 2.2.24 after attempt 1.
**Auto-record DSH proof PASS** (`AUTO_RECORD_RUN PASS`: headless DSH 0.4.0-rc.2, prompt never
mentions records/档案/save; 9VH task `task-4c718d6e44c83388-06e15b-2` → record
`rec-4c718d6e44c83388-06e15b-8`; 84T task `task-fe209fc2c119e368-a6e481-2` → record
`rec-fe209fc2c119e368-a6e481-8`; `source_call=task.end.record`, `linked=True`). **D2 PASS** (9VH
57.54 s / 196 calls; 84T 69.64 s / 179 calls; AI-saved records shown linked → chip/count → delete →
restore → delete → purge with zero residue; manual write controls absent; remote selection fetched
no records/loops). **Files live PASS** (9VH 248 = 11 folders + 237 files, 1 page; 84T 1,172 = 39
folders + 1,133 files, 2 pages, Files tab rows=1172; shared-root typed refusal). **LIVE_VERIFY
PASS** (hub 2.2.24 role node; hard contract; A1/A2/A3/A4; 9VH/84T state+page+C2, CP936; group 3/3;
policy `member_page_destructive=false`; the A1 pause-refusal loop hit the refused-call rate
limiter on **both** 9VH and 84T (9VH 24 `rate_limited` lines up to ~49.8 s; 84T 23 lines up to
~49.3 s) and both recovered with A1 passing). **Real-machine records/loops probe:** save/verify/
cleanup PASS on both (AI `records.save` auto-linked the running task; `records.update` (rev 2);
`loops.start` benign echo `state=ok`; verify after rollback/roll-forward: rev 2, `task_id` matches,
`use_count` 4, `last_loop_state` ok, `loops_count` 6; cleanup delete→restore→delete→page-door
`records.manage` purge; `remaining_probe_records=[]`; 6 bounded loop reports per device remain).
**Rollback/roll-forward drills PASS on both, first attempt:** 9VH rollback POST
`0x80072EFE` (wall 9.2 s; `rollback_seconds=11.9`, wait to 2.2.23 10.0 s) → 2.2.23 17:22:35 (page
11,438,803 B, 56/53) → roll-forward wait 45.9 s (`rollforward_seconds=53.4`) → 2.2.24 17:23:22;
9VH's roll-forward Setup cleanup returned `ok=false` (`task_removed=true`, `setup_removed=null`,
`runs.exec` exit 4 in 68 ms) while the drill passed. 84T rollback POST `0x80072EE2` (wall 10.3 s;
`rollback_seconds=80.3`, wait 75.7 s) → 2.2.23 17:24:51 → roll-forward wait 125.1 s
(`rollforward_seconds=144.1`) → 2.2.24 17:27:00; cleanup `ok=true` (`task_removed`,
`setup_removed` true). Data/ACL/keys/desktop/E2a re-checked; 84T's read-back result carried a stale
timestamp and the drill JSON `wait_2_2_22`/`wait_2_2_23` keys are misleadingly named (they record
the waits for 2.2.23 and 2.2.24). **R-3 rerun PASS:** DSH exit 0, task
`task-fe209fc2c119e368-dec587-7` on 84T, title `R-3 2026-12-31 real DSH attribution probe
(2.2.24)`, 17:27:35–17:28:53 (78.5 s); attempt 1 partial (84T timeout), attempt 2 complete
(`partial=false`, `unreachable=[]`) with `rows=21 r3=20 task_rows=19 target=19 probe=0 gaps=0`,
**15/15 checks PASS** (14 attribution checks + `group_window_complete`); attribution rerun only,
the signed 2026-12-20 `R-3` NOT RUN row is unchanged. **Cleanup/revoke complete** (cutoff
`1798707992942`): 9VH cleared 11 probe-marked tasks, 84T 12 (including the R-3 DSH task by title
marker), hub clear-tests 6 (`ecc5eb-1..6`); both reported `task_name=LeadCleanup224`,
`unregistered=true`, `stale_unregistered=[]`, `stale_remaining=[]`, `leaked=[]`, `preexisting=[]`,
`kept_running=0`, `tasks_after total=0`; no real task in any cleared list. 84T's pre-existing
operator task `task-fe209fc2c119e368-d1eda1-39` (started 16:49:50; present in the rollout preflight
`windows/84t-before-224.json`, not the earlier 17:03 capture) was interrupted by the Setup restart
and had aged out of the retained list before cleanup; cleanup did not clear it. Retained logs show
the 84T delivery tasks `-34` (pre-logo) and `-36` (corrected); an aborted first attempt `-33`
appears only in working notes, not retained logs. Probe token `release-probe-224` minted 17:03
(14,400 s), revoked 17:30:52 (HTTP 200, api `revoked=True`), token file removed, receiver stopped,
port 18999 closed; no MCP target call after cleanup. Release `EVIDENCE.md` records all of this and
the docs-closeout status; the 2.2.24 docs pass followed. The 2.2.23/2.2.22/2.2.21/2.2.20 results
are **historical** and must not be presented as 2.2.24 results.

### 3.10.2 Device update, restart and rollback

- **Read:** `GET /api/local/update` → `{current, previous, can_rollback, rollback_version?, reason?,
  install_root}` (no-store). `current`/`previous` come from the launcher's `current.txt`/
  `previous.txt`; `previous` is the recorded previous version, not automatically a rollback target
  (it must be complete and verified).
- **Rollback eligibility:** a previous version is restorable only when the pointer is usable, the
  previous version's sidecar is readable and names that version, and the previous executable is on
  disk. Refusals (all `409 Conflict`, and all leave `current.txt` untouched): `no_previous_version`,
  `previous_pointer_unusable`, `previous_sidecar_unreadable`, `previous_sidecar_mismatch`,
  `previous_artifact_missing`; a refusal is structured and no launcher switch happens.
- **Rollback action:** `POST /api/local/update/rollback` (loopback + same-origin, no bearer). It
  claims the single rollback slot (duplicates while in flight or after acceptance are answered
  idempotently with `deduplicated: true`), audits `update.rollback_requested`, and hands the previous
  version to the launcher's verified handoff: re-verify the signed sidecar, probe the candidate on
  a scratch port, stop the owner, move `current.txt`/`previous.txt`, and start the older build
  again. **Rollback uses `--install-version ... --restart`** (accepting the Setup-installed
  previous version's launcher-key sidecar); it accepts both keys. Success returns
  `{status:"rollback_handed_off", version, handoff, in_progress:false, deduplicated:false}`; failure
  before the switch is `502 rollback_failed` and leaves the pointers untouched. A failed handoff
  frees the slot for a retry.
- **Transport caveat:** because the running process may exit while the request is in flight, a
  successful rollback can present as a **transport error** to the browser. The 2.2.24 drill observed
  `WinHttpReceiveResponse: 0x80072EFE` (9VH) / `0x80072EE2` (84T) while observed health/install/page
  transitions confirmed 2.2.23 and then 2.2.24; the page must treat "version confirmed" as the
  outcome, not the POST response alone. Do not retry blindly during the handoff; the slot dedupe
  and the version read cover it. In 2.2.24 both devices rolled back and forward on the first
  attempt; 84T's read-back result carried a stale timestamp (`2026-12-31T03:36:00Z`) and the drill
  JSON `wait_2_2_22`/`wait_2_2_23` keys are misleadingly named (they record the waits for 2.2.23 and
  2.2.24). The 2.2.23 history: an on-start update check re-applied 2.2.23 during attempt 1 and a
  locked `record.db-shm` made retry 1 return `502 rollback_failed`; retry 2 succeeded. The 2.2.22
  drill is historical.
- **Update check and restart:** the **更新** tab reads `GET /api/local/update`; its check action
  `POST /api/panel/update` (same-origin form POST) writes a request file for the scheduler; it does
  not contact the mirror itself. Restart is `host.restart` (tool door) behind an explicit
  confirmation step in the page. Both are local-page only; no group route mirrors them and no AI
  tool reaches `/api/local/update*`.
- **States:** no previous version → compact honest card with `不可恢复` (no disabled button/install
  path); update API reports the running version as `previous` → `当前已经是记录中的上一版...` with
  `已是上一版` and no restore button; a failed update check shows a named error; same-version
  restore is not offered. The launcher is the only writer of the app binary and the pointer
  transaction; the page never edits `current.txt`/`previous.txt`.
- **Data preservation:** the rollout/rollback must preserve data/ACL/keys and E2a payload
  verification. 2.2.24 recorded both devices: 9VH rollback drill OK (2.2.24→2.2.23→2.2.24, first
  attempt; JSON rollback POST wall 9.2 s, `rollback_seconds=11.9`, wait 10.0 s to 2.2.23; roll-forward
  wait 45.9 s, `rollforward_seconds=53.4`; roll-forward Setup cleanup `ok=false`: `task_removed=true`,
  `setup_removed=null`, `runs.exec` exit 4 in 68 ms) and 84T rollback drill OK (2.2.24→2.2.23→2.2.24,
  first attempt; POST wall 10.3 s, `rollback_seconds=80.3`, wait 75.7 s; roll-forward wait 125.1 s,
  `rollforward_seconds=144.1`; cleanup `ok=true`); data, ACL, keys, desktop, page markers (2.2.23
  56/53 after rollback, 2.2.24 53/53 after roll-forward; page 11,438,803 B → 11,412,326 B) and E2a
  were re-checked. The 2.2.23 drill needed retries on 84T; the 2.2.22/2.2.21 rollouts are
  historical.

## 3.11 Closed error and refusal catalogue

Surface abbreviations: **AI** = tool result on an AI door; **RPC** = JSON-RPC error; **HTTP** =
transport/HTTP status; **PAGE** = local page route; **GROUP** = group page/transport. This is a
design catalogue, not every diagnostic string; the authoritative code/tests are in the repo.

| Code / refusal | Surface | Meaning / next step |
|---|---|---|
| `client_identity_required` | AI | Missing/invalid `X-Summrise-Client-Id`/`-Name`; configure the client with both headers and reconnect; no side effect/Task. |
| `task_required` | AI | Non-ambient call with no running Task; call `task.begin({title:"..."})` and retry; no side effect. |
| `task_title_invalid` | RPC `-32602` | Missing/invalid `task.begin.title`; one line 1..=200, no control chars; no Task. |
| `task_unknown` | AI / PAGE `404` | Task id unknown, evicted, or minted before a restart; never guess. |
| `task_ended` | AI | Task already ended; begin a new one if needed. |
| `task_not_owned` | AI | Caller is not the Task holder. |
| `task_session_mismatch` | AI | Explicit Task conflicts with the Task inherited from a named Session. |
| `plan_step_invalid` | AI | A valid Task with an out-of-range plan step; check `_meta.summrise.plan_step`. |
| `too_many_tasks` | AI | Live Task capacity full and no evictable idle Task. |
| `too_many_sessions` | AI | Task at 128 attributed Sessions; end it and begin a new one (legacy bare automatic Tasks may rotate). |
| `task_paused` / `operator_paused` | AI | Task or all AI work paused by the operator; do not retry; AI cannot resume. |
| `task_handed_over` | AI | Sessions handed to the operator; AI cannot reclaim. |
| `session_not_owned` | AI | Foreign Session read/write/close; use the holder's Session or start a new one. |
| `client_identity_required` / `operator_paused` / `approval_unavailable` / `task_ended` | AI | See the error examples in 3.2; a failed call is not retried blindly. |
| `approval_denied` / `approval_expired` / `approval_cancelled` / `approval_unavailable` | AI | Per-call approval outcome / no approval surface; no side effect. |
| `approval_unknown` | PAGE `404` | Unknown approval id. |
| `approval_not_pending` / `approval_expired` / `approval_cancelled` | PAGE `409` | The approval is not in a decidable state. |
| `policy_conflict` | PAGE `409` | Revision CAS conflict on `approval.policy.updated`; re-read and retry. |
| `invalid_policy` | PAGE `400` | Malformed policy, read-only tool in `ask_tools`, over limit. |
| `audit_unavailable` | PAGE / GROUP `503` | Audit cannot be written; no change was made. |
| `invalid_request` | PAGE `400` | Strict params/body violation (unknown/extra fields, bad param). |
| `observe_unknown_session` | PAGE `404` | Observation names an unknown Session. |
| `observe_limit` | PAGE `503` + `Retry-After: 2` | Observation connection/session cap. |
| `loopback_only` | PAGE `403` | Peer is not loopback. |
| `host_not_allowed` | PAGE `421` | `Host` is not a loopback name (DNS-rebinding guard). |
| `origin_not_allowed` | PAGE `403` | State-changing browser request lacks this local origin/same-origin marker. |
| `install_token_unavailable` / `install_token_file_unavailable` | PAGE `503` | No usable install token / token file for connect or rotate. |
| `install_token_write_failed` | PAGE `500` | Rotation failed; in-memory token unchanged. |
| `no_previous_version` / `previous_pointer_unusable` / `previous_sidecar_unreadable` / `previous_sidecar_mismatch` / `previous_artifact_missing` | PAGE (rollback) | Rollback target cannot be verified; nothing changed. |
| `rollback_failed` | PAGE `502` | Launcher refused/failed the handoff; pointers untouched before the switch. |
| `answer_too_large` (`cause: frame_limit`, `may_have_run: true`) | AI | Target answer over the 1 MiB mesh frame was not relayed; check Activity; for runs redirect to a file; do not re-run blindly. |
| `target_unreachable` | HTTP `503` + `Retry-After` | Transport could not reach the target; local tabs unaffected. |
| `rate_limited` | HTTP `429` + `Retry-After` | Caller/target refusal or approval rate limit. |
| `stale_epoch` | HTTP `401` | Token epoch is stale (policy/epoch change); re-onboard/re-mint. |
| `unknown_device` | HTTP `404` | Unknown, removed or non-member target (anti-oracle). |
| `not_joined` / `not_member` | HTTP `503` / admission refusal | This machine is not joined / caller is not a current member. |
| `not_a_member` | GROUP admission/observation | A carried proof names the caller's removal; refused before task resolution. |
| `admin_required` | GROUP `403` | Fleet token metadata/mutation requires a group admin. |
| `explicit_scope_required` | GROUP refusal | Minting a fleet token requires an explicit non-empty `device_ids` list. |
| `host_address_retired` | GROUP refusal | A host-shaped address field is not accepted; hints are discovery only. |
| `legacy_grant_refused` | GROUP target | Hostless targets refuse legacy console/root/subkey grants. |
| `tool_not_permitted` | AI/Group refusal | The token/policy does not permit the tool. |
| `invalid_policy` / `explicit_scope_required` / `admin_required` | GROUP | Same meanings as above in the group page route. |
| `plugin_timeout` | plugin call | Plugin call exceeded the 120 s plugin timeout. |
| `401` / `403` / `404` / `413` / `415` / `406` / `400` | HTTP | Missing/stale/unknown bearer; non-fleet credential on `/mcp/all` or non-member; unknown device; oversized body/frame; content-type/accept; malformed JSON-RPC envelope. |

**Deliberately absent / legacy-only:** `txn_*`, `approval_required`, `-32002`, `session_required`
and no-old-client aliases are not part of new AI flows. `task_required` is **current on AI doors**
(not a strict-mode option); the legacy contrast in the pre-2.2.16 design record is stale. The
current page does not render approval/pause/takeover/end controls, so the corresponding errors
reach it only via the backend/legacy viewer or API operator.

## 3.13 Operation records and repro loops

**Why.** Work that succeeded on this machine is usually repeatable on it: run these checks, watch
these pitfalls, verify this output. The device keeps that as structured, queryable procedure memory
and can replay its captured actions, so the next AI task starts from evidence rather than from
scratch. The implementation is `device/device/src/capabilities/records` and
`.../capabilities/loops`, wired through `mcp/loop_runner.rs`; the full client contract (schemas,
field bounds, errors, `next` hints) is [CONNECT-MCP.md](CONNECT-MCP.md) "Operation records" and
"Repro loops".

**Operation record.** Content: `title` (one line 1..=120), `scenario` (1..=1000), 1..=20 `steps`
(1..=500 each), `verification`/`notes` (0..=1000), up to 16 tags (1..=64), optional `repro`
(`workspace_root` + 1..=20 actions `{tool, arguments, expect?}`). Server-owned: `id`
(`rec-<device16>-<boot>-<seq>`), `revision` (starts 1; content edit/delete/restore increment it),
`created_at_ms`/`updated_at_ms`, `machine_id`, `task_id`, `client`, `run_ids`, `author`/`source`
(`ai` or `operator`), `use_count`/`last_used_at_ms`, `deleted`, `redacted`. Active cap 5,000
records / 64 MiB; recycle bin 200 / 8 MiB with automatic oldest-first eviction; one record ≤16 KiB.
`<data>/records.jsonl` is append-only (`save`/`update`/`delete`/`restore`/`use`/`purge` lines);
boot replay skips and counts corrupt lines; compaction atomically rewrites the retained set when
the journal exceeds `2 * (active + bin bytes) + 1 MiB`, and a failed rewrite keeps the old journal
and retries on the next write. A write reaches memory only after the append succeeds. Optimistic
revisions return `record_conflict` with the current revision; an idempotency `key` (stored only as
a hash) returns the same record for identical content and `record_key_conflict` otherwise, and
keeps working after the record is updated. Conservative redaction replaces credential-shaped
spans (`Bearer …`, token prefixes, PEM private keys, credential assignments, including inside repro
arguments) with `[已脱敏]` and marks the record `redacted: true`. Records never hold raw outputs,
screenshots, file bodies or secrets, and audit rows/action cards never carry record bodies.

**AI-only authoring and automatic save (2.2.24).** Operation records are written only by the AI
through MCP: `records.save` under a running Task, or `task.end({record})`. `records.save` takes
**no `task_id` input**; it auto-links the running Task (the device fills `task_id`, `run_ids` and
`client`; `author` stays the calling holder), and an explicit `task_id` argument is rejected as
an unknown argument (`-32602`), so no caller can attach a record to another Task. `records.update`
stays an AI tool; `records.manage` (permanent purge) stays operator/page-only.
`task.end({record})` rejects `record.task_id` (`record_invalid`) and otherwise saves under the
reserved `task-end:<task_id>` key, validated before the Task ends. The save is explicit in the
MCP contract: the `initialize.instructions` SOP, every `task.begin` `next.hint`, the `records` and
`task` capability guides, and the `records.save` / `task.end` descriptions tell the AI to
automatically save a non-trivial or repeatable procedure before `task.end` **without asking the
operator**, and to read any `related_records` from `task.begin` with `records.get` first;
`record_hint` repeats that next-task instruction when a non-trivial Task ended with no record.
The local page never writes record content.

**Page: read-only linkage and cleanup (2.2.24).** The page has no create/edit form and no
**保存为操作档案** / **再存一条** modal; the 操作档案 page is a read-only/cleanup dashboard and the
task thread stays read-only. The task-row **档案 N** / **N record(s)** marker and related-record
chips come from AI-saved records linked by `task_id`: one `records.list({limit: 50})` seeds the
linked-record map and each task selection or Retry reads `records.search({task_id, limit: 50})`
once; there is **no polling and no SSE for records**. A chip opens `#records/<id>`; a local task
with no linked record shows a quiet note (`data-lf-related-auto`): "Operation records are saved
automatically by the AI through MCP; related records appear here once the AI saves them."
操作档案 offers list/search, status and tag filters, recent/most-used sort, detail with
provenance, steps, verification, notes, tags and optional repro actions, loop history, Copy
Markdown, delete to the recycle bin, restore, permanent delete of a recycle-bin record through
the operator-only `records.manage purge`, and a running-loop card whose only action is **停止**;
its top note and empty state say the AI saves records automatically through MCP and the page only
views and maintains them. A remote machine selection shows a static local-only note and fetches
no records and no loops. Known limit: after a records-page delete/purge the workbench may keep a
cached chip/count until the task selection changes, Retry is used or the page reloads (the record
itself is gone; there is no save step to refresh it).

**Designed page renders.** The two images below are **design page renders** (HTML→PNG, English
locale, synthetic data), not flow diagrams and not real-device captures; they mirror the shipped
2.2.24 layout, tokens and read-only record behavior. Source HTML, the render command and SHA-256
pins live in the evidence root `render/pages/` (`README.md`, `SHA256SUMS.txt`); the living docs
carry only these two PNGs under `assets/`.

![Records dashboard design render: the AI-only records list and detail, the AI auto-save note, and no New or Edit control](assets/operation-records-page.png)

*Figure 1 — Records dashboard **design render** (English locale, synthetic data; not a real-device
capture). The page is a read-only/cleanup surface: the top note says the AI saves records
automatically through MCP and this page only views and maintains them; list/detail expose Copy
Markdown, Delete (then recycle-bin restore or permanent delete) and loop history. There is no
New or Edit control.*

![Workbench design render: a task row with its record count, related-record chips, and the quiet auto-save note with no save control](assets/operation-records-workbench.png)

*Figure 2 — Workbench **design render** (English locale, synthetic data; not a real-device
capture). A task row shows its **档案 N** count; the selected local task shows related-record
chips that open `#records/<id>` (or the quiet auto-save note when no record is linked), with no
**保存为操作档案** / **再存一条** control and no write path.*

**Flywheel and ranking.** Records are device-local and never sync to a group; `/mcp/all` writes on
the target device. There is no review queue and no "operator approved" state: standing comes from
facts. `records.search` ranks by lexical relevance (ASCII runs ≥2 + CJK bigrams; title 6, tags 4,
scenario 3, each step 2 up to 3 steps, verification/notes 1), then a successful recent loop
(`last_loop_state: "ok"`), then `use_count`, then `updated_at_ms`; failed loops stay searchable and
visible. `records.get` from an AI holder counts one use. `task.begin` injects up to 3
`related_records` summaries (no step bodies) from the task title + plan steps with the same rank;
no match omits the field and matching failure is not fatal. `task.end` accepts `record`: validate
first (invalid → `record_invalid`, task not ended), save under the reserved `task-end:<task_id>` key
(so retries cannot duplicate), then end; `records_full`/`records_unwritable` never block ending and
the receipt carries `record: {saved:false, error}`; the receipt adds `record`, `records.for_task`
and `record_hint` when a non-trivial task (plan, or ≥3 calls/sessions, or ≥30 s) ends with no
record. A `records.save` key beginning with `task-end:` is refused so the reserved namespace stays
the task's. Audit rows, action cards and task events carry ids/outcomes, never bodies.

**Repro loop.** `loops.start {record_id, iterations?, interval_ms?, stop_on_failure?,
max_duration_ms?, dry_run?, key?}` validates synchronously, then runs in the background:
iterations 1..=1000 (default 1), interval 0..=60,000 ms (default 0), `stop_on_failure` default
true, `max_duration_ms` 1,000..=28,800,000 (default 3,600,000); one running loop per device (a
second start is `loop_limit`); serial non-nested actions; `dry_run` answers the parsed actions and
planned call count and starts nothing. **No new permission:** the loop runs as the starting
credential, and each action is preflighted at start and again before execution: whitelist
(`runs.exec/status`, `files.read/list/write`, `browser.open/navigate/eval/click/type/screenshot/
close`, `screen.capture`, `terminal.create/read/write/close`), AI profile, authorization, approval
policy (an Ask is refused `loop_tool_denied`, never prompted — a loop cannot wait for a person),
tool schema/semantic rules, and path containment. `workspace_root` must be an existing directory
inside the files root or shared root; every `files.*` path and `runs.exec.cwd` must resolve inside
it, and is rewritten for the tool's own root convention; `runs.exec` requires the files root, not
the shared root. This is path containment, not a sandbox: a command runs with the device user's OS
abilities. Each action goes through ordinary audited dispatch with `loop_id`, `started_by`,
`task_id` and a `loop-<loop_id>-it<n>-<audit>` trace; expectations are `exit_code` exact,
case-insensitive `output_matches`/`output_not_matches` regex over run output / `files.read` content
/ the raw answer, or `ok: true`; an omitted expectation passes a successful call (and exit 0 for a
run). States: `running` → `ok` | `failed` (failure, budget, start-time validation loss) | `stopped`
(`loops.stop`, operator pause/Stop AI Work) | `interrupted` (restart; never resumed). `loops.stop`
is idempotent and graceful (the current action finishes); `loops.status` can wait up to 30 s.
`<data>/loops.jsonl` keeps the newest 50 reports in ≤1 MiB (oldest loops leave first; an oversized
report drops old iteration rows and marks `iterations_truncated`), with per-action tool/outcome/
exit code/run id, a ≤1 KiB `failure_preview`, and no raw output. `loops.list`/`status`/`stop` and
`loops.start`'s key replay (`replayed: true`, no second worker) are bounded and audited; a loop is
not stopped by its task ending. Evidence flows back: `last_loop`/`active_loop` on `records.get`,
`last_loop_state`/`last_loop_at_ms` on summaries and `related_records`.

**Closed codes added:** `record_invalid`, `record_not_found`, `record_conflict`,
`record_key_conflict`, `records_full`, `records_unwritable`, `record_state`, `operator_only`
(defense in depth for `records.manage`; an explicit `records.save` `task_id` is now an
unknown-argument `-32602`, not `operator_only`),
`loop_not_ready`, `loop_tool_denied`, `loop_limit`, `loop_not_found`; `loops.start` key reuse with
different parameters answers `record_key_conflict`. All ride the existing refusal shape (sentence
+ `structuredContent.code` + `next`).

## 3.12 Stale or unverified contract text (do not copy blindly)

| Text | Status / resolution |
|---|---|
| Old MCP/UI contract home (deleted from the tree; git history) §3 "Call binding": ad-hoc auto-Task; `task_required` only in an optional strict mode; "Task required (v2.2.16 default)" is contradicted later in the same file by the 2.2.16 amendment. | **Stale for AI doors.** Current: no auto Task; `task_required` enforced on `/mcp` and `/mcp/all`; the auto path remains only for retained legacy/raw bridge and older records. |
| Old MCP/UI contract home (deleted; git history) §6 approval flow / §9 page: local page shows `等待确认` and allow/deny; pause/takeover controls on the page. | **Superseded by 2.2.14+ page and 2.2.15 A2.** Current page declares `approval_ui=0`, renders no approval/pause/takeover/end control; backend/legacy viewer flow remains. |
| `docs/PRODUCT.md` at the snapshot: "The surfaces" body had four-rail destinations (AI 工作台/本机/群组/接入与策略), AI-ops sidebar, 2.2.14 workbench primary, old approval/pause controls. | **Fixed in the 2.2.21 docs closeout:** PRODUCT was rewritten to the one-task/settings page; the 2.2.22 closeout updated it to the three-rail **工作台 / 操作档案 / 设置** page; the 2.2.23 closeout added the task-thread linkage; the 2.2.24 docs pass made operation records AI-only and removed the page write path; this master follows the current page. |
| `docs/ARCHITECTURE.md` at the snapshot: "hostless cutover has not been executed; the 2.2.1 canary hub runs legacy host mode". | **Fixed in the 2.2.21 docs closeout:** ARCHITECTURE was rewritten; the cutover was executed 2026-12-20 (vm2 `role: node`); the 2.2.20–2.2.23 hub runs the hostless node. |
| `docs/RELEASE.md`, `docs/PRODUCT.md`, `docs/ARCHITECTURE.md`, `docs/README.md`, `docs/CONNECT-MCP.md`, `AGENTS.md` current blocks at the 2.2.21 snapshot before closeout. | Said **2.2.20**. The 2.2.21 closeout updated them to 2.2.21; the 2.2.22 closeout updated them to 2.2.22; the 2.2.23 closeout updated them to 2.2.23. Each release is verified in its `EVIDENCE.md`. |
| `PAUSED-STATE.md` / `rollout221.py` header: 42 keys / 39 required. | **Stale script/docstring.** Canonical `tools/release/page-markers.json` is 53 keys / 50 required (2.2.24); the 2.2.23 rollback table was 56/53, the 2.2.22 rollback table 48/45, and the 2.2.21 rollback table 44/41. |
| `AGENTS.md` and `docs/PRODUCT.md` at the snapshot: "R-6 NOT RUN — separate gate". | **Fixed in the 2.2.21 docs closeout:** the signed 2026-12-20 report records **R-6 SIGNED** (dated, with waivers/known issues); `R-1` visual/serial and the independent visual/a11y audit remain limited/waived. The living docs now follow the signed report. |
| `device/console-page/web/src/local/DMachinePages.tsx` footnote: "by default the page asks for terminal.write, runs.exec, files.write, files.mkdir, host.restart". | **Fixed in the 2.2.22 page-audit fixes:** the footnote now says the default policy asks nothing per call. The Advanced catalogue copy's stale "core 38 ... full adds 19" was fixed in 2.2.23: the copy now uses the registry constants and says **49 core + 19 full = 68 advertised**. Runtime default since 2.2.3 is `ask_tools` **empty**; page declares `approval_ui=0`. |
| `docs/CONNECT-MCP.md` "five active tokens" / re-mint paragraph | **Historical** (2.2.12). No current client/token count is established in the snapshot; do not state one. |
| Release body placeholder tokens (`__SOURCE_SHA__`, etc.) | The published body is rendered; `release-published.json`/`release-body.rendered.md` are the checked copies. Evidence drafts are not verified until their finalize step reports PASS. |
| 2.2.24 rollout results | **Observed and recorded in `/home/zss/lf-evidence/2.2.24-release/EVIDENCE.md`:** publication `505128897` (22 assets, prerelease, published `2026-12-31T09:04:42Z`), mirror/pointer `57923077…` (605 B; previous `d99eb5d0…`), candidate `CANDIDATE_OK 22 assets`, verify-release 67 PASS / 0 FAIL, artifact 22 files byte-for-byte, hub switch (2.2.24 `role: node`, 3/3, oracle `49684` → `45162`, binary `b4cb1ffb…`, 65,307,208 B, drop-in `70-group-host-2.2.24.conf`), 9VH/84T `ROLLOUT_OK` (page 11,412,326 B, 53/53 markers; F3 4→0; data 908/302,499,408 B and 2,593/4,188,044,123 B), auto-record DSH proof PASS (`AUTO_RECORD_RUN PASS`), D2 PASS (9VH 57.54 s / 196 calls; 84T 69.64 s / 179 calls; AI-saved record → chip/count → delete → restore → delete → purge; zero residue; remote no-fetch), Files live PASS (9VH 248; 84T 1,172, 2 pages), live verify PASS (A1 pause-refusal rate limiter hit both devices and both recovered), records/loops real-machine probe PASS/verify/cleanup (rev 2, `use_count` 4, 6 loop reports; page-door purge; `remaining_probe_records=[]`), rollback drills PASS on both first attempt (9VH `0x80072EFE` wall 9.2 s, `rollback_seconds=11.9`, roll-forward 45.9 s / `rollforward_seconds=53.4`, Setup cleanup `ok=false`: `task_removed=true`, `setup_removed=null`, `runs.exec` exit 4; 84T `0x80072EE2` wall 10.3 s, `rollback_seconds=80.3`, roll-forward 125.1 s / `rollforward_seconds=144.1`, cleanup `ok=true`; 84T stale read-back timestamp; JSON wait keys misleadingly named), R-3 partial → complete with 15/15 checks (`rows=21 r3=20 task_rows=19 target=19 probe=0 gaps=0`), and cleanup/revoke complete (9VH 11, 84T 12, hub 6; `LeadCleanup224` self-unregistered; `preexisting=[]`; no real task cleared; 84T real task `task-…-d1eda1-39` interrupted by Setup and not cleared; token `release-probe-224` revoked 17:30:52). The 2.2.24 docs pass followed. The 2.2.23/2.2.22 results are historical. |
| 2.2.23 rollout results | **Observed and recorded in `EVIDENCE.md`:** publication `504828509`, mirror/pointer `d99eb5d0…`, candidate `CANDIDATE_OK`, verify-release 67/0, hub switch (2.2.23 `role: node`, 3/3, oracle `49684`), 9VH/84T `ROLLOUT_OK`, D2 PASS (fresh-page write path), Files live PASS (84T 1171), live verify PASS, records/loops real-machine probe PASS/verify/cleanup (`task_id` linked), rollback drills PASS on both devices (84T after retries), R-3 partial → complete with 15/15 checks, cleanup cycles 1–2 with stale sweep and the preexisting real task preserved, and both probe-token revokes complete; the 2.2.23 docs closeout followed. The 2.2.22 results are historical in `2.2.22-release/`. |
| "`RelatedRecordsChips`/`SaveAsRecordForm` are optional and not mounted in `DHome`" (2.2.22 statement) | **Superseded in 2.2.23; the save form removed in 2.2.24:** the chips and task-row count remain mounted on the local task thread and a chip opens `#records/<id>`, but **保存为操作档案** / **再存一条** and `SaveAsRecordForm` are gone; a task with no linked record shows the quiet `data-lf-related-auto` note and the remote selection stays read-only with no fetch. |
| 2.2.23 workbench save-as-record (`records.save` optional operator-only `task_id`, prefilled save modal, `save_record`/`record_preset`/`record_saved`/`record_saved_open` markers), page work-transaction 37 tools, page markers 56 keys / 53 required, and page-side create/edit on 操作档案 | **Superseded in 2.2.24:** operation records are AI-only. The page has no create/edit form and no save path; `records.save` takes no `task_id` input and auto-links the running task (an explicit `task_id` is rejected as an unknown argument); automatic save is explicit in the MCP contract; the page work-transaction list is 35 tools (drops `records.save`/`records.update`); page markers are 53 keys / 50 required with `related_auto` added and the four save markers removed. |

---

# 4. High-Level Design

This section is the C4-style context and container view, followed by the page information
architecture, the device runtime, the hostless group, the release/trust chain and one end-to-end
task request flow. The diagrams are **C4-style System Context and Container** diagrams; they are
not a full C4 model. Every box maps to a real tree/binary/component named in
`docs/ARCHITECTURE.md` or the evidence root.

## 4.1 C4-style System Context

Who uses Summrise, what external systems it touches, and where authority lives. The single
operator owns the machines and the group; AI clients are credentialed callers; the release pipeline
is a separate trust path; the group's broker/relay/STUN is untrusted transport.

```mermaid
flowchart LR
    subgraph People["People and AI clients"]
        Operator["Operator (local OS account)"]
        AI["AI client (DSH, other MCP client)"]
        Probe["Release probe / curl"]
    end

    subgraph Machine["This Windows machine (e.g. 9VH or 84T, with vm2 hosting the hub node)"]
        Shell["SummriseDesktop.exe + summrise-helper.exe"]
        Page["Local page (React 19 single HTML, loopback)"]
        Device["summrise-device runtime"]
        Launch["summrise-launch"]
    end

    subgraph Group["Hostless group Local (3 machines, no host)"]
        Peers["Other members: 9VH / 84T / vm2 hub node (role: node)"]
        Mesh["Mesh broker / relay / STUN (untrusted transport)"]
    end

    subgraph Release["Release and trust"]
        CI["Installer CI + E2a internal root"]
        GH["GitHub release v2.2.24 (22 assets)"]
        Mirror["Mirror /installers/... + pointer"]
    end

    Operator -->|loopback page| Shell
    Shell --> Page
    Page -->|HTTP + one /events SSE| Device
    AI -->|"POST /mcp (install token) or /mcp/all (fleet token) + identity headers"| Device
    Probe -->|same AI doors| Device
    Device <-->|"one mesh hop: group calls, observe.follow"| Peers
    Device <--> Mesh
    Peers <--> Mesh
    CI --> GH
    GH --> Mirror
    Mirror -->|"pointer + signed assets"| Launch
    CI -->|"E2a-signed payload + Setup"| Launch
    Launch -->|"only writer of app binary, verified apply/rollback"| Device
```

**ASCII fallback (System Context):**

```text
                      +---------------- Release and trust ----------------+
                      | Installer CI + E2a internal root                 |
                      | GitHub release v2.2.24 (22 assets)               |
                      | Mirror /installers/... + pointer (605 B)         |
                      +----------+-------------------------+--------------+
                                 | E2a-signed payload     | pointer + assets
                                 v                         v
   AI clients (DSH,      +-----------------------------------------+     +---------------------------+
   other MCP client,     |        This Windows machine             |     | Hostless group Local      |
   release probe/curl)   |  SummriseDesktop.exe + helper            |     |  3 machines, no host      |
        |                |  local page (loopback, read-only)        |     |  9VH / 84T / vm2 node     |
        | /mcp (install) |  summrise-device runtime (authority)     |<--->|  mesh: broker/relay/STUN  |
        | /mcp/all       |  summrise-launch (update/rollback)       |     |  (untrusted transport)    |
        +--------------->|  loopback listener + local gate          |     +---------------------------+
                         +-----------------------------------------+
                                   ^
                                   | loopback page + /events SSE
                              Operator (local OS account)
```

**Context facts that the diagram encodes.**

- The **authority** for a call is the target `summrise-device`, never the caller, hub or broker. The
  page is read-only observation of what the device and the AI do; it is not a controller for a
  running Task.
- The **page** is loaded by the Electron shell from the machine's own loopback origin; there is no
  public console origin to prefer or fall back to.
- The **group** has no server: `vm2` is a hub node (`role: node`) in the operator's topology, but
  hostless design makes it an ordinary peer. A group member reaches another in one hop; the mesh
  broker/relay/STUN carries bytes and never authority.
- The **release path** is separate from the group: installer CI signs with the E2a internal root,
  the GitHub release carries the 22-asset bundle, and the mirror/pointer is what a device's launcher
  reads for update/rollback. The landing page is distribution and is not in the runtime path.

## 4.2 C4-style Container view

The containers inside one Windows machine, the group peers, the mesh transport and the release
pipeline. The page's one SSE, the device's task engine/capabilities/audit, the hostless group node,
the update/rollback handoff and the launcher are shown as separate containers.

```mermaid
flowchart TB
    subgraph Clients["AI clients"]
        AI["DSH / other MCP client"]
        Probe["Probe / curl"]
    end

    subgraph Machine["One Windows machine (e.g. 84T, same shape on 9VH and vm2)"]
        Electron["SummriseDesktop.exe (Electron shell, native titlebar/tray)"]
        Helper["summrise-helper.exe (Chrome launch, screen capture)"]
        subgraph PageBox["Local page (React 19 single HTML, loopback origin)"]
            UI["工作台 / 操作档案 / 设置 ... 任务线程 / 操作显示 / 本机工具 / 档案与循环"]
            Events["/events?approval_ui=0 (one SSE)"]
        end
        subgraph Runtime["summrise-device runtime (loopback listener, browser gate)"]
            Gate["Local gate: loopback + Host + same-origin"]
            Doors["MCP doors: /mcp and /mcp/all, page bridge /api/local/mcp, group proxy /api/group/mcp"]
            Tasks["Task engine: task store, holder, plan, counters, idle/capacity, clear-tests"]
            Caps["Capabilities: files, terminal, browser, runs, memory, screen, state, host, ..."]
            Obs["Observation producer (source events, <=2 fps, caps)"]
            Audit["Journal + SQLite audit (local/group scope)"]
            GroupNode["Hostless group node: fence state, sync, direct calls, audit fanout"]
            Update["Update/rollback page routes + launcher handoff"]
        end
        Files["Files roots (workspace, optional shared)"]
        Launch["summrise-launch (supervisor, only writer of app binary)"]
    end

    subgraph Peers["Hostless group Local (3 machines)"]
        Other["Other members (9VH / 84T / vm2 hub node)"]
        Mesh["broker / relay / STUN (untrusted transport)"]
    end

    subgraph Rel["Release and trust"]
        CI["Installer CI + E2a internal root"]
        GH["GitHub release (22 assets)"]
        Mirror["Mirror + pointer (605 B)"]
    end

    AI -->|"identity headers + install/fleet token"| Doors
    Probe --> Doors
    Electron -->|loads| UI
    Electron --> Helper
    UI -->|"bounded reads, POST actions"| Gate
    UI <-->|SSE| Events
    Events --> Gate
    Gate --> Doors
    Gate --> Update
    Doors --> Tasks
    Tasks --> Caps
    Caps --> Files
    Tasks --> Audit
    Caps --> Audit
    Tasks --> Obs
    Obs -->|"SSE /api/local/observe"| Events
    Tasks --> GroupNode
    GroupNode <-->|"one mesh hop (direct calls)"| Other
    GroupNode <--> Mesh
    Other <--> Mesh
    Other -->|"observe.follow (read-only)"| GroupNode
    Update -->|"rollback request"| Launch
    Launch -->|"verified apply, stop/start"| Runtime
    CI --> GH
    GH --> Mirror
    Mirror -->|"pointer + assets"| Launch
    CI -->|"E2a-signed payload/Setup"| Launch
```

**ASCII fallback (Container view):**

```text
  AI client / probe
      | identity headers + token (install on /mcp, fleet on /mcp/all)
      v
  +------------------------- One Windows machine (e.g. 84T) --------------------------+
  | SummriseDesktop.exe (Electron shell) --> summrise-helper.exe (Chrome, screen)     |
  |        | loads                                                                    |
  |        v                                                                          |
  | Local page: React 19 single HTML (loopback)                                      |
  |   工作台 / 操作档案 / 设置 ... 任务线程 / 操作显示 / 本机工具 / 档案与循环 <--- /events SSE ----------+|
  |        | bounded reads + POST actions                                            |
  |        v                                                                          |
  | +----------------------- summrise-device runtime (loopback) -------------------+  |
  | | local gate (peer / Host / same-origin)                                       |  |
  | | MCP doors: /mcp, /mcp/all; page bridge /api/local/mcp; group proxy /api/group/mcp | |
  | | task engine (store, holder, plan, counters, idle/capacity)                   |  |
  | | capabilities: files terminal browser runs memory screen state host ...       |  |
  | | observation producer (source events, <=2 fps, caps)                          |  |
  | | journal + SQLite audit (local/group scope)                                   |  |
  | | hostless group node (fence, sync, direct calls, audit fanout)                |  |
  | | update/rollback routes + launcher handoff                                    |  |
  | +-----------------------------+------------------------------------------+------+  |
  |                               | one mesh hop                             | files  |
  |                               v                                          v        |
  |                         hostless peers                            files roots     |
  |                         (9VH / 84T / vm2 node)                                   |
  |                         <-- mesh: broker / relay / STUN (untrusted) -->           |
  +----------------------------------------------------------------------------------+
        ^                                                      ^
        | update/rollback apply (only writer of app binary)    | mirror + pointer
  summrise-launch  <---- pointer/assets ----  mirror  <----  GitHub release  <---- CI + E2a root
```

### 4.2.1 Container responsibilities

| Container | Owns | Interfaces / interactions | Does **not** own |
|---|---|---|---|
| **Local page** (`device/console-page/web`, embedded in `summrise-console-page`) | Operator UI: shell, workbench, settings, task thread, `操作显示`, `本机工具`, drawer, dialogs; page state (route, selected/pinned Task, locale); one `/events` SSE; observation consumers; page-side files/terminal/run/browser views. | Loads from `http://127.0.0.1:<port>/`; calls `/api/local/*`, `/api/group/*` (via port) under loopback + same-origin; consumes `/events?approval_ui=0`; opens local tools via the drawer. | No authority to approve/pause/takeover/end; no login or secret; no direct device filesystem or DB; no public origin. |
| **Electron shell** (`SummriseDesktop.exe`, `device/desktop-electron`) | One main window on the loopback page, native Windows titlebar, minimal tray, helper ownership, browser sessions. | Loads only this machine's local page (or offline page); tray/menu **Stop AI Work** / **Resume AI Work**; helper child. | No task/page authority; no public console; no WebView2 fallback; no legacy panes/preload bridges. |
| **Native helper** (`summrise-helper.exe`, `device/helper`) | Chrome launch and screen capture for the device runtime. | Owned by the Electron shell; invoked by capabilities. | No network authority; not an operator surface. |
| **Device runtime** (`summrise-device`, `device/device`) | Capabilities/tools, local HTTP + MCP doors, browser gate, Task engine, observation producer, journal + SQLite audit, policy, group node, plugins, update/rollback page routes, local page embedding. | Loopback listener; `/mcp`, `/mcp/all`, `/api/local/*`, `/api/group/*`, `/events`; mesh transport when `--mesh-broker` is configured; launcher-supervised. | Does not write its own app binary; no host authority; no page login; no task controls on the page. |
| **Launcher** (`summrise-launch`, `device/launch`) | Starting/restarting/updating/repairing the app; **the only writer** of `<install>/summrise-device.exe` and the baseline generations; verifies signed release; current/previous pointer transaction; rollback apply. | Subprocess supervision; release documents/sidecars; `--install-version ... --restart` rollback path; update status read by the device. | Does not decide tool authorization, tasks, group state or page UX. |
| **Group node** (`device/device/src/group/fence/**`, `group/hostless/**`) | Each member's signed group state (fence chain + operations), anti-entropy/sync, invites/join, admin co-sign/recovery, direct peer MCP, group audit fanout, group page surface. | One direct mesh hop to peers; `observe.follow`; `/api/group/*`; target verifies. | No host service/port/address; no central authority; no remote task control; no AI token minted by page grants. |
| **Mesh transport** (`summrise-broker`, `summrise-relay`, `device/mesh`) | Rendezvous, relay fallback, STUN candidate publication, QUIC direct transport, pinned identities, framed streams. | Broker/relay/STUN URLs/pins; 1 MiB frame; signed hello/challenge. | No trust root; no authorization; cannot impersonate a peer or forge a grant. |
| **Release pipeline** (CI, GitHub release, mirror, pointer, tools) | Build/verify source, sign E2a, 22-asset bundle, publish, mirror, pointer, verify-release, candidate-check, rollout/rollback evidence. | Installer/source CI; mirror/pointer; `summrise-ops`; rollout driver; evidence root. | Not a runtime dependency of the local page or group calls; no operator page. |
| **2.2.0 host role** (rollback only) | The retired host role and control store, retained for 2.2.0 rollback/history. | `"role": "hub"` + `<data>/control`; private listener only. | **Not hostless authority**; not the current hub; never consulted by hostless state. |

## 4.3 Local page information architecture

The page is one local origin (`http://127.0.0.1:<port>/`), one shell, one hash tree. The current
shape is **工作台 / 操作档案 / 设置**; 2.2.18–2.2.21 had 工作台 / 设置, and the 2.2.8 four-rail page is
historical. The exact rail/topbar dimensions
and breakpoints live in `device/console-page/web/src/local/local.css` (the approved shell comments
208px rail / 52px topbar; the page is checked at 1600/980/760/390). Do not treat CSS numbers as a
contract in this document; the layout gate is the proof.

**Topbar:** brand; machine selector (`本机 · <name>` or a remote machine, which opens its read-only
thread); one status chip; 中/EN language switch. It has no pause, approval, pending, group or avatar
menu (those belong to the earlier surfaces; the group panel is opened from 设备与群组). The page
title mirrors the route (`工作台` / `操作档案` / settings tab). The topbar status uses honest live states
(`AI 正在操作`, `AI 已暂停`, `AI 已断开`, `1 个任务运行中`, idle, reconnecting, remote read-only).

**Rail:** **工作台** (`#home`), **操作档案** (`#records`, `#records/<id>`) and **设置**
(`#settings/`). The rail has no brand/machine selector (those are in the topbar), no second rail,
no mobile bottom bar. Exactly one navigation item carries `aria-current="page"`; the settings tabs
are the second level. The 操作档案 item shows a small marker while a loop runs on this machine.

| Region | Content | Behaviour / states |
|---|---|---|
| **工作台** | Recent-tasks column (task-row **档案 N** / **N record(s)** marker) + selected Task thread; empty state with `连接 AI` and `本机工具`; `操作显示` card on a running Task; `本机工具` drawer; group panel/sheets when opened from 设备与群组; `清除发布测试任务 (N)` with inline scope and result when ended test records exist. | The thread is read-only. No chat input, no user-message bubbles, no pause/approval/takeover/end/cancel/retry control. The local thread shows related-record chips or a quiet auto-save note when none are linked; there is no save/new/edit control (the AI writes records through MCP). A remote machine's thread is read-only with a remote note, a static local-only records note, and no records/loops fetch. |
| **操作档案** (`#records`, `#records/<id>`) | This machine's operation records: search/debounce, last-loop state filter (all / failed / recycle bin), tag filter, recent/most-used sort, list with usage (active and recycle-bin counts), detail with provenance, steps, verification, notes, tags, repro actions, loop history and last-loop/active-loop facts, delete and permanent-delete confirmations, restore, copy Markdown, and a running-loop progress card with **停止**. A top note and the empty state say the AI saves records automatically through MCP and the page only views and maintains them. | Read-only/cleanup dashboard, not a review queue and not an authoring surface: no create/edit form, no save path, and no pending/reviewed/approved/enabled field or control. Delete uses the record's current revision; purge applies only to a recycle-bin record (`records.manage`). A remote machine shows a machine-local explanation and sends no records/loops request. The page never starts a loop. A loop's Stop ends the device job after the current action; a stop/read failure keeps its real reason visible. |
| **AI 接入** (`#settings/access`) | One-button **连接 AI** (zero inputs) → connection code auto-copied + QR; `AI 连接` merged list (a note distinguishes the built-in **本机 AI** credential from page-created **AI 1/AI 2** connections) with name, plain status (`已连接` / `等待连接` / `最近使用 HH:MM`), scope (`仅这台电脑` / `N 台电脑`), lifetime, permission, `断开`; **高级选项** (closed): 30-min read-only connection, manual MCP facts, approval/emergency-stop note. | Joined: mints a this-machine, long-lived, operating fleet token; standalone: `/api/local/connect` → local install schema. No client name/scope/lifetime/profile/endpoint/token-type inputs on the first level. No token rendered inline. Policy change requires re-issue. |
| **更新** (`#settings/update`) | Current version; update check; restart (`host.restart`, confirmed); restore previous version with honest no-previous/same-version states. | Update check is `POST /api/panel/update` + re-read `/api/local/update`; restart is explicit and disruptive; rollback is per device and starts the verified previous build. No AI task control. |
| **设备与群组** (`#settings/devices`) | Device card (name, version, group; machine ID/page URL/data dir folded under `技术信息`); group overview (online machines, my role; group name/ID/status/members/anchor folded under details); group sub-pages 总览/机器/活动; `群组管理` panel (invite, pending changes, recovery, promote/remove/rename/sync/pair/leave folded under `更多管理操作`). | Group pages appear only while joined; remote machine 本机 pages are read-only notices. Group activity is advisory/partial. Pending proposals show human titles/states and local times. No remote approve/pause/takeover/end. |
| **高级** (`#settings/advanced`) | Tool catalogue (searchable, grouped, policy tags), installed plugins (inspect/logs; install/remove/restart operator-only), memory, background processes (protected rows, confirmed kill), recent operations/logs, and **旧版桌面视图（调试）** → `打开旧版视图`. Connections and tokens are managed only under **AI 接入**; Advanced keeps no second token/revoke path. | The legacy view is explicit-click only, read-only, has no pause/approval/takeover/end controls/CUA; 390px overflow fixed. Plugin code runs unsandboxed; the warning is on the page. The legacy machine/tools components remain; the default-policy footnote was fixed in 2.2.22 and the Advanced tool-count copy in 2.2.23 (49 core + 19 full = 68 advertised). |

**Onboarding (first run):** one focused card: `仅使用本机（推荐）` / `创建群组` / `加入群组`. Local-only
enters the workbench with no group requirement; create explains the offline 64-hex recovery-anchor
key, the `summrise-device hostless-genesis anchor-keygen` command and the `复制命令` block (no key
generation/download in the page); join takes the invite link/code. The footer notes the local-only
exit and the tray stop. The same group create/join remains reachable from the group panel.

**Task thread (three-rail, one-task shape; `DHome.tsx`, `DLiveDisplay.tsx`):**

- **Eyebrow / header:** `AI 任务` when live, `历史任务` when past (no `· 只读` suffix, no footer
  `只读记录`); title; state; source (`本机 AI` / client name+version when present); one read-only
  explanation; remote note when remote.
- **`操作显示` card** (running Task; after banners, before the plan): one action line
  (`AI 正在：<call title>`), plan step (`第 N 步 / 共 M 步 · <step>`), honest badge (`实时` / `已暂停` /
  `已断开` / `正在重连` / `正在连接` / `暂不可用` / `已结束` / `等待中`, and `上一步` when the frame shown
  belongs to an earlier call), the current step's real frame (browser image or last 10 lines of
  terminal/run output), short read-only + located tray note, and one `放大` button. The running
  note says continuing the conversation happens in the AI app (DSH or another client) and names
  where Stop AI Work lives (right-click the Summrise icon in the taskbar at the lower right);
  finished tasks show only `只读记录；任务已结束。` with no stop/continue instruction. A frame from an earlier
  call (or another kind that does not match the running call's trace/session) is only a fallback:
  it is labelled `上一步` and a note says that the running step has no live view (or is still
  waiting for one); the placeholder names the running step instead of saying the AI is preparing
  the next step. A running remote group Task gets the same read-only card from
  `/api/group/observe`; its footer says this page cannot pause or end a remote Task and points
  Stop AI at the computer running it (the taskbar Summrise icon). A remote Task that has ended
  keeps no final-frame card here.
  A failed step keeps the Task running and says `最近一步失败`, keeping failed output visible.
  Paused/disconnected keep the last frame and say so; no frame shows an honest placeholder. `放大`
  opens a read-only dialog labelled by `操作显示` + Task title; when several frame kinds exist, tabs
  switch `画面` / `终端` / `命令` (arrow keys and Home/End move selection and focus); a single-kind
  Task has no tab row; Esc/backdrop closes and returns focus to `放大`; Tab/Shift+Tab are trapped in
  the dialog; 390px has no clipped/overflowing content. The screenshot lightbox is equally
  focus-trapped and returns focus to its thumbnail. When a watched local Task ends, the card stays
  in `已结束` with its final observed frame; frames are never persisted, so a past Task opened fresh
  has no final-frame card. **No pause/approval/takeover/end control is added.**
- **Plan:** compact steps with state words (done/current/paused/pending); no plan → no fraction.
- **Activity:** calls newest first or planned order; quiet thread (no `task.begin`/`task.update`/
  `task.status`/`task.end`/`task.list` rows; `runs.exec` shows the command once in the title, not
  repeated as args); outputs/screenshots/files inline; long output truncated with expand; failed
  calls marked; no fabricated user messages.
- **Footer:** only the single read-only explanation / tasks-column hint; no `复制任务 ID`, no
  `展开实时画面`, no legacy overlay entry from the thread.
- **Recent tasks:** title, state dot+word, client name/version/time; explicit Tasks only; ambient
  reads are not Tasks; `清除发布测试任务 (N)` appears conditionally; selected/pinned task persists.
- **Related records (2.2.24, local only):** a task row shows **档案 N** / **N record(s)**; the
  selected local Task's thread shows its related records as chips (each opens `#records/<id>`)
  or, when none are linked, a quiet auto-save note (`data-lf-related-auto`). There is **no**
  **保存为操作档案** / **再存一条** modal and no save/new/edit control: the AI writes records
  through MCP (`records.save` auto-links the running Task; `task.end({record})` links the ending
  Task), and the thread stays read-only. There is no polling and no SSE for records: one
  `records.list({limit: 50})` seed plus one `records.search({task_id, limit: 50})` per selection
  or Retry. A remote selection shows a static local-only note and fetches nothing. A records-page
  delete/purge can leave a cached chip/count until the selection changes, Retry is used or the
  page reloads; there is no save step to refresh it.
- **Other-running indicator:** a clickable button that selects another running Task; when exactly
  one Task is running and it is not selected, topbar says `1 个任务运行中`; when selected, it says
  `AI 正在操作`.
- **Paused / disconnected / failed / ended:** the card and topbar carry honest badges; the last
  frame stays; `最近一步失败` for a failed step; task state remains `运行中` with `含失败`; a watched
  ended Task keeps its final frame and says `已结束` (frames are not persisted, so a past Task opened
  fresh has no final-frame card); a fresh load with no running Task is idle; disconnect freezes
  timers, drops the live dot, shows `实时连接中断 · 正在重连` with the last-update age and
  `最后已知 N 个任务运行中`, and reconnects automatically. Before the first snapshot arrives the
  page says `连接中…` and never calls that a lost connection; only after a prior live period does a
  drop show the reconnect banner and "content from before the drop".

**Keyboard and accessibility:** first Tab stop is a **Skip to content** link; focus visible; Escape
closes a sheet/dialog and restores focus (and returns follow when the stage is fixed with no overlay
open; it never pauses a Task); the window strip is a tablist; exactly one `aria-current="page"`;
reduced-motion still complete; contrast/token contract is a Rust test and the page passes its
layout/a11y checks. The independent visual/a11y sign-off remains limited/waived (see open gaps).

**Address table** (see 3.6): `#home`, `#records`, `#records/<id>`, `#settings/access|update|devices|advanced`; legacy addresses
redirect; unknown fragments do not move the page. The selected Task and window focus are page state,
not addresses; switching machines creates no Task and opens that machine's thread (remote =
read-only).

**States the page must render honestly:** onboarding; no AI connection; idle; single Task; multiple
running Tasks; failed step; paused; AI detached; reconnecting; ended; remote read-only; group
removed; group out-of-sync/recovery-needed; pending change; update available/in progress; same
version / no previous version; empty/error with Retry; narrow/390; no unbounded loading.

## 4.4 Device runtime

`summrise-device` is the long-lived process supervised by `summrise-launch` under a per-data-directory
lock. It is the **authority** for everything local:

- **Capabilities and tools.** Seventeen groups: `files`, `memory`, `records`, `loops`, `terminal`,
  `browser`, `monitor`, `runs`, `system`, `host`, `screen`, `forward`, `state`, `journal`,
  `plugins`, `task`, internal `txn`. The registry owns schemas, required sets, policy annotations
  and the lean AI profiles (49 core / 19 full / 8 internal). Plugin tools appear behind the same MCP surface; plugin children
  run as the device user and are installed only from the local page.
- **MCP doors and page channels.** `/mcp` (install token, stateful), `/mcp/all` (fleet token,
  stateless, one mesh hop), `/api/local/mcp` (page bridge), `/api/group/mcp` (page group proxy),
  `/api/local/*`, `/api/group/*`, `/events`, `/journal/read` and the embedded page. The local gate
  (loopback peer, loopback `Host`, same-origin on state-changing browser methods) runs before the
  browser handlers; per-handler loopback checks are defense in depth.
- **Task engine.** Boot-scoped Task store, holder model, optional plan, counters, idle/capacity
  reaping, clear-tests, session attribution (terminal/browser/run), plan-step mapping, browser-page
  close on Task end. Live state is memory, not a new database; audit + journal are durable.
- **Observation producer.** Source-driven frames from the journal, terminal output notifier,
  existing browser screencast and live-run watch; bounded leases/queues and ≤2 fps coalescing; no
  polling.
- **Journal and audit.** One local SQLite record (`<data>/audit.db` via `summrise-record`), capped
  at 8 MiB of row payloads with the oldest rows pruned in the same transaction (no rotated files;
  `rotations: 0`). Group-scope rows also go to `<data>/group-audit.jsonl` (with one 8 MiB rotation).
  Additive attribution: client id/name/version, `task_id`, `run_id`, `session_id`, `txn_id`,
  `credential_name`, `error_kind`, `exit_code`, refusal/duration/outcome.
- **Policy, holders and sessions.** Target-side authorization; holder-bound Sessions; approval
  policy/queue; observation; operator control routes. Live Tasks/Sessions/approvals/handover are
  boot-scoped; a restart loses them and old ids are `task_unknown`.
- **Browser/files/runs/terminal/screen.** Browser: one headless Chrome per device; each launch gets
  a fresh profile directory `chrome-profile/run-<pid>-<nanos>-<counter>` (never reused by another
  launch/Task/process); process-tree ownership; stale-profile sweep; no per-site egress policy.
  Files: declared roots (workspace; optional shared), entry listing/paging, 1 MiB file read/write
  cap, no delete/rename. Runs: child-process execution with bounded output and metadata-only
  history; decoded with the active Windows console code page (2.2.13). Terminal: PTY/SSH/serial
  Sessions; Screen: helper capture. Plugins: one MCP child per plugin, 120 s call timeout,
  unsandboxed.
- **Update/rollback.** The device exposes the page's update read and rollback request; the launcher
  owns the pointer transaction and binary write. `GET /api/local/update` reports current/previous
  and eligibility; `POST /api/local/update/rollback` hands off the previous version; the launcher
  re-verifies the sidecar, probes on a scratch port, stops the owner, moves pointers and starts the
  older build. The 2.2.17 fix accepts the Setup-installed previous version's launcher-key sidecar
  through `--install-version ... --restart`.
- **Group node.** When joined, the device runs the hostless group node: local canonical fence state,
  sync/merge, invites/join, direct peer MCP, group-scope audit fanout, observation bridge and the
  group page surface. The former 2.2.0 host role (`role: hub` + `<data>/control`) is retained only
  for rollback and is never hostless authority; hostless state lives in
  `<data>/group-hostless/v1/`, which the 2.2.0 host never opens.
- **Windows data layout.** Windows data is consolidated under `<install>\data` with ACLs; automatic
  ProgramData migration/verify/rollback preserves data on upgrade/uninstall (W3, implemented in
  2.2.3). Keys/custody, token, audit, roots and group state live under the data root or the
  launcher-managed install; the exact map is in `docs/ARCHITECTURE.md` and `docs/OPERATIONS.md`.

**One-writer rules.** Only the serving device app writes the state document; only the launcher
writes the app binary and baseline generations. The page never edits pointers, audit, token files
or group state directly; it uses the local routes. The AI never edits policy, token files or group
state; it uses Task API/tools within authorization.

## 4.5 Hostless group

**The model.** A group is the operator's own machines sharing one signed group state — members,
admins, policy, epoch and token metadata — each stored locally and merged peer-to-peer. There is no
host service, port or address: every member holds the canonical fence chain plus its operations, and
every group call is a direct caller→target mesh hop. `vm2` is a `role: node` hub in the current
topology; that is an operational label, not authority. The 2.2.20/2.2.21/2.2.22 hubs ran this
hostless node; the current 2.2.24 hub also runs it; the 2.2.0 host role is rollback/history only.

**State and authority.**

- The state core is `device/device/src/group/fence/**`: a hash-chained record ledger with hard state
  invariants. A fence carries a snapshot and its reason (`admin.add`, `admin.remove`, `admin.leave`,
  `settings.rename`, `policy`, `epoch.bump`, `compact`, `recovery`); admin changes are signed by the
  eligible admin quorum; a newly added admin or re-admitted device must sign acceptance.
- Membership, admins, role, policy, epoch, token metadata, anchor pubkey and fence head are read
  from this machine's **local canonical state** (`GET /api/group/status`), never from a host RPC.
  The token epoch is monotonic: admin removal/demotion/leave, policy change or recovery bumps it and
  invalidates lower-epoch tokens and page grants.
- Two valid admin fences at the same generation with different eligible signer sets are an admin
  conflict/deadlock: canonical state stays at the previous fence, admin changes pause, and only an
  anchor-signed recovery fence resolves it; operations/invites carried by the retracted branch are
  dropped and must be reissued.
- The offline recovery-anchor public key is in the snapshot; the private key never lives on a
  runtime machine. Creating a group is local genesis with the required 64-hex anchor public key; no
  in-page keygen and no create-without-anchor. An anchor-signed recovery resets members/admins,
  re-admits removed devices, rotates the anchor and bumps the epoch; only the anchor can rotate the
  anchor; losing it removes break-glass recovery while normal admin quorum continues; anchor
  compromise is root compromise.
- Membership cap: 16 members, 16 live invites, 64 tokens including tombstones, snapshot ≤1 MiB; one
  group per machine; all-to-all sessions/fanout at 16 is the design envelope (scale proof is waived).

**Direct calls.**

- **Page:** `POST /api/group/mcp` sends only `{device_id, request}` to the local device; the device
  resolves the target in local canonical state, signs a short-lived page caller grant bound to
  group/caller/target/epoch/nonce and a stable page-holder id, and sends one direct mesh
  `group.mcp.call`. The target verifies caller membership, grant signature, group/fence/epoch,
  replay, expiry, scope, tool allow and destructive policy, then answers. No intermediate device
  authorizes, aggregates, forwards or mints a grant. Page grants are never AI credentials and are
  refused on `/mcp/all`.
- **AI (`/mcp/all`):** fleet tokens only. The caller gateway forwards the opaque token to the target
  in one hop; the target verifies caller membership, token record/hash, epoch, explicit scope, tools,
  destructive consent and expiry itself. No host aggregate/router.
- **`observe.follow`:** the group observation channel is one long-lived mesh subscription stream
  (`Kind::Stream`); caller admission re-checks the merged canonical view; events ride
  `{"observe_stream":{"v":1,"seq":n,"event":"observe.*","data":{...}}}` on the request frame id; the
  caller bridges to `GET /api/group/observe` SSE; read-only task summaries with no holder/credential/
  client fields.
- **Deadlines:** the one hierarchy in 3.9.3 (non-tools 30/35/25/20; ordinary 60/65/55/50; runs
  630/640/625/620). The target returns a structured timeout/cancel before the caller's limit; never
  a gateway 502 while the tool keeps running. Unreachable → `503 target_unreachable` + `Retry-After`;
  rate limit → `429`; stale epoch → `401`; unknown/removed/non-member → `404 unknown_device`
  (anti-oracle).
- **Holder ownership:** a target binds a Session/Task to a holder (caller device + stable page
  holder id for pages; token + caller + client id for AI); only the holder reads/attaches/writes/
  closes; foreign read is `session_not_owned`/`task_not_owned`; moving a bearer to another caller
  loses the Sessions; the page never auto-attaches or polls a foreign Session.

**Audit fanout and presence.** `GET /api/group/audit` fans out only `scope: group` rows from
reachable members through a member-authorized read RPC with 5 s overall / 1.5 s per peer / ≤200 rows
per peer per page; merges caller/target rows by trace; reports partial results and per-member
availability. Local-only rows never leave the machine. Activity is advisory and not tamper-evident
against a compromised member; its source is direct-MCP call rows only (group/admin/token-lifecycle
events are not in the feed). Presence is each machine's authenticated mesh observation ("as seen by
this machine"), advisory and never authorizing; offline/last-seen are local observations; partial
peer failures are named. Fleet reads answer from local state without waiting for a peer.

**Transport and bootstrap.** Mesh pins: broker Ed25519 public key pinned (TLS 1.3, no CA fallback),
peer identities self-signed and pinned to the peer id; broker is an in-memory rendezvous cache, not
a replica; relay splices ciphertext; a lying broker can deny service or leak metadata but cannot
impersonate a peer or forge a grant. Invite/config hints name 2–3 peers plus direct addresses or a
broker URL/pin; group identity is never auto-learned from routed control facts; a host-shaped
address field is rejected (`host_address_retired`).

**Partition, rejoin and failover (design and accepted residual).** Local work is local-first: page,
Tasks, tools, terminal, browser and AI calls keep working with no peer/group/broker. Membership,
admin set, tokens and epoch changes are signed fences that converge deterministically after a
partition heals; control operations (invite, token, policy, membership, recovery) need the admin
quorum online. A removed/offline device keeps local data; remaining members enforce the newer epoch
and refuse the removed device's changes when it rejoins. There is no HA for an offline target,
offline admin quorum or lost admin/recovery key. A broker/relay outage stops new rendezvous/direct
calls; local work continues and sync waits for the broker or a direct address. The accepted topology
(vm2 broker 8443/relay 8444, oracle STUN; S5.8 self-hostable transport **not met**) is a residual,
not a readiness claim for arbitrary public infrastructure; the broker pin rotation is a dual-pin
procedure in `docs/OPERATIONS.md`.

**Current topology (2.2.24 snapshot).** Group `Local` 3/3 at the hub; vm2 hub node on 2.2.24;
9VH and 84T both on 2.2.24 (`ROLLOUT_OK`, previous 2.2.23; data 908 files / 302,499,408 B and
2,593 files / 4,188,044,123 B; page 11,412,326 B, 53/53 markers) after rollback/roll-forward
drills performed first-attempt on both. Oracle target moved `100.85.163.159:49684` → `45162`
(`34558` in 2.2.22, `49684` in 2.2.23). Backup `/var/backups/summrise-pre-2.2.24-20261231T090508Z`;
drop-in `70-group-host-2.2.24.conf`; group policy `member_page_destructive=false`.

## 4.6 Release and trust chain

**Artifacts and roles.** 8 roles (`launch`, `device`, `helper`, `desktop`, `setup`, `hub`, `broker`,
`relay`), 22 assets (8 role artifacts + inventory + release doc + 10 sidecars + READY +
SHA256SUMS), mirror `/installers/releases/<version>/canary/`, pointer
`https://console.saisi.online/installers/release-canary.json` (605 bytes). `SHA256SUMS` covers the
leaves and `READY` is its SHA-256; the release document names the device asset/SHA and is internally
signed; sidecars carry per-role signatures; the 8 roles use the launcher key (Windows roles:
launch/device/helper/desktop/setup) and the release key (hub/broker/relay); inventory and release
doc use the release key. The pointer names the release document, the device asset and the previous
release.

**E2a internal-trust chain (not public trust).**

- Committed internal root: `device/installer/signing/summrise-internal-root.cer` / `.pem`
  (`C=CN, O=Summrise, CN=Summrise Internal Root CA`; SHA-256
  `6b67429e20201ba7a214cde0497c001898d3afc2d31084ad8331993d745adc40`; validity 2026-12-27 →
  2036-12-24). Leaf: `CN=Summrise Internal Code Signing` (SHA-256 `1b0e029b2c1a3dded37ac66123ebdcc8e9a473a9f52701eed79548b54a79d870`;
  RSA 4096; codeSigning; 2 years). Private keys live only in restricted release evidence/secrets,
  never in the repo/bundle/logs.
- Installer CI signs the seven Windows payload files (launch, device, helper, ops, ops-bootstrap,
  desktop) plus the Setup with Authenticode (SHA-256 timestamp) and verifies the chain to the
  committed root (`signtool verify /pa /all /v`, signer subject check); the no-certificate branch
  keeps local/unsigned builds working; a configured signer cannot silently ship unsigned. A static
  gate (`scripts/check-e2a-signing.mjs`) pins the root digest and workflow wiring.
- Managed devices (9VH, 84T) import the root into `LocalMachine\Root` and
  `LocalMachine\TrustedPublisher` via the native `summrise-ops` runner (`cert install-root` /
  `trust verify`), not via PowerShell/certutil; the root stays installed on managed devices and is
  **not** installed by the product installer on customer machines.
- **Not public trust:** no E2b certificate; SmartScreen/unknown-publisher warnings may appear on
  machines without the internal root; no public CRL/OCSP dependency; no marketing claim of public
  trust. E2b (SignPath Foundation vs SSL.com OV+eSigner; Azure Trusted Signing not viable without an
  eligible-country entity) is an OWNER decision. Renewal/revocation/compromise procedures are in
  `docs/MASTER-DESIGN.md §5.6` and `docs/RELEASE.md`.

**Pipeline (2.2.24 observed):**

| Step | 2.2.24 evidence |
|---|---|
| Source CI (five jobs: desktop, device Windows lifecycle, landing, console-web, device core) | `52928628350` attempt 1, 5/5 success on `20893882` (08:07:19–08:31:17Z; head `20893882`) |
| Installer CI (Linux hub/broker/relay + Windows installer; E2a sign/verify; 22-asset draft) | `52931947532` attempt 1, both jobs success (Linux 08:31:51–08:39:01Z; Windows installer 08:39:04–09:01:16Z); 22 assets |
| Candidate check (asset set/roles/sidecars/SHA256SUMS/inventory/release doc/signatures/pointer untouched) | `CANDIDATE_OK 22 assets (8 roles; signatures verified); pointer untouched`; pointer still 2.2.23 |
| Publication | release `505128897`, 22 assets, prerelease, published `2026-12-31T09:04:42Z` (17:04:42 +08) |
| Mirror install | 22 files in `/installers/releases/v2.2.24/canary/`; origin `https://console.saisi.online/installers/releases/v2.2.24/canary/`; previous 2.2.23 assets present |
| Pointer advance | pointer `579230772c8b0f2ef932d5e586e0945052a7c7f6148dca231ed96b5e0e104393` (605 B; previous `d99eb5d0…`); origin checks |
| Release verification | `verify-release` **67 PASS / 0 FAIL, VERDICT=PASS**; tag annotated, peeled `20893882`; rollback assets (2.2.23) verify; installer artifact 22 files byte-for-byte (`ARTIFACT_VERIFIED ok=22`, release `505128897`); pre-publication `check-inputs.sh` **157 PASS** (only `docs-ci-run`/`probe-token` pending) |
| Hub switch | hub on 2.2.24 `role: node`; health `{"status":"ok","version":"2.2.24","role":"node","scope":"local"}`; group `Local` 3/3 observed; oracle target `45162` (from `49684`); `HUB_SWITCH_OK`; staged binary sha256 `b4cb1ffbed1ac0162493d34ff4bcbe3ec463379ae3ba93dbc70cfc8f4c45d564` (65,307,208 B); backup `/var/backups/summrise-pre-2.2.24-20261231T090508Z` and `70-group-host-2.2.24.conf` drop-in |
| Device rollout | **9VH and 84T `ROLLOUT_OK`** on 2.2.24 (previous 2.2.23); the pointer advance's scheduled update check applied 2.2.24 in the same window (`update.applied`; panel `update.lastCheck.trigger="schedule"`, event carries no trigger), overlapping the rollout's Setup attempt 1; both observed 2.2.24 after attempt 1; data/ACL/keys preserved; E2a verified; desktop 5; F3 4→0; page 11,412,326 B, 53/53 markers. Disclosed: on 84T the Setup restart interrupted a real non-probe operator task `task-fe209fc2c119e368-d1eda1-39` (started 16:49:50; present in the rollout preflight `windows/84t-before-224.json`, not the earlier 17:03 capture); it was not cleared by cleanup |
| Auto-record DSH proof | **PASS** (`AUTO_RECORD_RUN PASS`): headless DSH 0.4.0-rc.2 under the `r3` profile, prompt never mentions records/档案/save; 9VH task `task-4c718d6e44c83388-06e15b-2` → record `rec-4c718d6e44c83388-06e15b-8`; 84T task `task-fe209fc2c119e368-a6e481-2` → record `rec-fe209fc2c119e368-a6e481-8`; `source_call=task.end.record`, `linked=True` |
| Live verify / D2 / Files live | **PASS**: `LIVE_VERIFY PASS` (hub 2.2.24; hard contract; A1/A2/A3/A4; diagnostics; group 3/3; policy false; the A1 pause-refusal loop hit the refused-call rate limiter on both 9VH and 84T and both recovered); D2 PASS (9VH 57.54 s / 196 calls; 84T 69.64 s / 179 calls; AI-saved record → chip/count → delete → restore → delete → purge with zero residue; manual controls absent; remote no-fetch); Files live 9VH 248 / 84T 1,172 (2 pages) |
| Records / loops probe (`records_probe_224.py`) | **PASS on both**: AI `records.save` auto-linked the running task; `records.update` (rev 2); one benign `loops.start` (`state=ok`); verify after rollback/roll-forward (rev 2, `task_id` matches, `use_count=4`, `last_loop_state=ok`, `loops_count=6`); cleanup delete→restore→delete→page-door `records.manage` purge (`remaining_probe_records=[]`; get after purge not ok); 6 bounded loop reports per device remain |
| Rollback drills | **PASS on both devices, first attempt**: 9VH 2.2.24→2.2.23→2.2.24 (POST `0x80072EFE`, wall 9.2 s, `rollback_seconds=11.9`, wait 10.0 s; roll-forward wait 45.9 s, `rollforward_seconds=53.4`; Setup cleanup `ok=false`: `task_removed=true`, `setup_removed=null`, `runs.exec` exit 4 in 68 ms); 84T (POST `0x80072EE2`, wall 10.3 s, `rollback_seconds=80.3`, wait 75.7 s; roll-forward wait 125.1 s, `rollforward_seconds=144.1`; cleanup `ok=true`: `task_removed`, `setup_removed` true); post-rollback 2.2.23 page 11,438,803 B / 56/53 markers, post-roll-forward 2.2.24 page 11,412,326 B / 53/53; data/ACL/keys/desktop/E2a re-checked; 84T read-back timestamp stale; drill JSON `wait_2_2_22`/`wait_2_2_23` keys misleadingly named |
| R-3 / cleanup / revoke | R-3 **PASS 15/15** (`task-fe209fc2c119e368-dec587-7` on 84T, title `R-3 2026-12-31 real DSH attribution probe (2.2.24)`, 17:27:35–17:28:53, 78.5 s, exit 0; attempt 1 partial — 84T timeout; attempt 2 complete `rows=21 r3=20 task_rows=19 target=19 probe=0 gaps=0`; attribution rerun only, signed row stays NOT RUN). Cleanup/revoke complete: cutoff `1798707992942`; 9VH 11 / 84T 12 / hub 6 probe-marked (`ecc5eb-1..6`); `LeadCleanup224`, `unregistered=true`, `stale_unregistered=[]`, `stale_remaining=[]`, `leaked=[]`, `preexisting=[]`, `tasks_after total=0`; 84T real task `task-…-d1eda1-39` interrupted by Setup and not cleared (aged out before cleanup); retained delivery logs show `-34` (pre-logo) and `-36` (corrected), aborted `-33` only in working notes; token `release-probe-224` minted 17:03, revoked 17:30:52 (HTTP 200, api `revoked=True`), token file removed; receiver stopped, port 18999 closed; no MCP target call after cleanup started |

**Rollback path.** The page's rollback asks the launcher to apply the previous version; the
launcher re-verifies the previous sidecar, probes it on a scratch port, stops the owner, moves
`current.txt`/`previous.txt` and starts the older build. A roll-forward after a rollback re-runs the
verified Setup (the 2.2.15 build had no rollback endpoint; 2.2.16+ has the page/API rollback). The
page shows the honest same-version/no-previous states. The 2.2.24 drill: both devices rolled back
and forward on the first attempt (`DEVICE_ROLLBACK_DRILL PASS`); rollback POSTs returned transport
errors (`0x80072EFE` / `0x80072EE2`) while observed health/install/page transitions confirmed
2.2.23 and then 2.2.24. 9VH JSON timings: rollback POST wall 9.2 s, `rollback_seconds=11.9`, wait
10.0 s; roll-forward wait 45.9 s, `rollforward_seconds=53.4`. 84T: wall 10.3 s,
`rollback_seconds=80.3`, wait 75.7 s; roll-forward wait 125.1 s, `rollforward_seconds=144.1`;
84T's read-back result carried a stale timestamp and the `wait_2_2_22`/`wait_2_2_23` JSON keys are
misleadingly named (they record the waits for 2.2.23 and 2.2.24). 9VH's roll-forward Setup cleanup
returned `ok=false` (`task_removed=true`, `setup_removed=null`, `runs.exec` exit 4) while the drill
passed; 84T's cleanup was `ok=true`. The 2.2.23 history: 9VH passed first try; 84T's first attempt
was undone by an on-start update check re-applying 2.2.23, retry 1 hit `502 rollback_failed` on a
locked `record.db-shm`, and retry 2 completed; both then rolled forward to 2.2.23. The
2.2.20/2.2.21/2.2.22 drills are historical.

**What the release pipeline does not do.** It does not make the runtime depend on the landing page
or a vendor cloud; it does not install a public root; it does not roll back group/data state; it
does not turn a canary release into acceptance. The 2.2.24 docs pass followed the release as a
separate step; its commit/CI is recorded in `EVIDENCE.md` (no hash claim here).

## 4.7 Request flow: one Task from `task.begin` to `task.end`

The sequence below is the normal path on `/mcp`; `/mcp/all` adds a caller gateway + one mesh hop to
the target, after which the target flow is the same. The page is read-only throughout.

```mermaid
sequenceDiagram
    autonumber
    participant OP as Operator (tray / CLI; no page task control)
    participant AI as AI client (DSH / curl)
    participant D as summrise-device (/mcp or /mcp/all)
    participant T as Task engine + capabilities
    participant A as Audit + journal
    participant P as Local page (/events?approval_ui=0)
    participant L as Legacy approval viewer / API operator
    participant O as Observation producer

    P->>D: GET /events?approval_ui=0 (one SSE; page presence)
    AI->>D: POST /mcp (Bearer install token; identity headers)
    Note over AI,D: initialize / tools/list need no identity; tools/call does.<br/>/mcp/all: caller gateway -> one mesh hop -> target verifies token/caller/epoch/scope.
    AI->>D: tools/call task.begin {title, plan?} (+ headers)
    D->>T: create Task (holder; origin api; title required)
    T->>A: audit + task.started
    A-->>P: SSE task.started
    D-->>AI: work badge {task_id, ...}
    AI->>D: tools/call files.list {path, offset} (+ headers)
    D->>T: identity + running Task + holder + policy + explicit scope
    T->>A: call.started
    A-->>P: SSE call.started
    T->>T: execute capability (bounded; source events)
    T->>A: call.finished + result
    A-->>P: SSE call.finished
    O-->>P: observe.frame / observe.ready (if page subscribed)
    D-->>AI: tool result (AI-door capped/shaped)
    opt repeatable procedure
        AI->>D: tools/call records.save {title, scenario, steps, ...} (auto-links this Task)
        T->>A: record saved + audit
    end
    AI->>D: tools/call task.end {outcome, record?}
    T->>A: task.ended + receipt
    A-->>P: SSE task.ended
    D-->>AI: receipt {calls, failures, refusals, approvals, sessions, duration, records, record_hint?}

    alt confirmation policy asks
        alt only the current page connected (approval_ui=0)
            T-->>AI: approval_unavailable (fail fast; no pending row)
        else legacy approval-capable viewer or API operator
            T->>A: approval.requested
            A-->>L: approval.requested
            L->>D: POST /api/local/approvals/:id/decision {allow_once|deny}
            D->>T: execute once with same args / deny
        end
    end

    alt operator pauses or stops
        OP->>D: tray Stop AI Work / scripts/operator-stop / local operator API
        D->>T: pause/stop; stop cancels in-flight calls + pending approvals
        T->>A: operator.paused / resumed
        A-->>P: SSE operator.paused / task.detached
        Note over P: topbar shows AI 已暂停 / AI 已断开; no page control is added
    end

    Note over O,P: observation is read-only; no input/write/close/holder change; no per-frame audit
```

**Step notes (mapped to the diagram).**

1. The operator opens the machine's local page. The page opens one `/events?approval_ui=0` SSE; this
   connection is also the local page-presence signal. It opens with the newest 64 journal rows
   marked `replay:true`; live rows carry no flag.
2. The AI client connects to `/mcp` (install token) or `/mcp/all` (fleet token). `initialize` and
   `tools/list` are open; every `tools/call` must carry the two identity headers.
3. `task.begin` creates the Task on the target. The work badge becomes the connection's/holder's
   current Task; `task.started` reaches the page over `/events`. The answer may carry up to three
   `related_records` summaries, and `next.hint` tells the AI to read them and to save a repeatable
   procedure automatically before `task.end`. The local page's task thread independently shows the
   task's linked records as chips (or the quiet auto-save note); it has no save path.
4. A working call (`files.list` here) is checked for identity, a running Task (or an ambient
   read), holder ownership, task/session binding, token scope and policy, then executed. The target
   audits `call.started`/`call.finished`; the page sees both. If the call has a stateful Session
   (terminal/browser/run), observation frames may follow.
5. The AI gets the capped/shaped result. On `/mcp/all`, the answer is clamped to the group
   ceilings; an answer over 1 MiB is `answer_too_large` with `may_have_run:true`.
6. `task.end` returns the receipt (same numbers the page shows) and closes the Task's browser pages
   (honestly reporting closed/kept/failed); terminals/runs remain for the operator. For a
   repeatable procedure the AI calls `records.save` first — it auto-links the running Task (no
   `task_id` input) — or passes `record` to `task.end`, which validates it, saves and links it to
   the ending Task under `task-end:<task_id>`, and then ends the Task. The page never issues
   `records.save`; its only record maintenance is delete/restore and the operator-only
   `records.manage purge`.
7. **Approval branch:** with only the current page connected, an Ask fails fast
   `approval_unavailable` (no pending row). A legacy approval-capable viewer or API operator can
   decide one Call (`allow_once`/`deny`) on the target loopback page; no group route exists.
8. **Pause/stop branch:** the operator uses the tray/menu, `scripts/operator-stop`, or the local
   operator API. `stop` pauses all AI work and cancels in-flight calls/pending approvals. The page
   shows the state honestly and offers no control.
9. **Observation branch:** the page subscribes to `/api/local/observe` (or `/api/group/observe` for
   a remote Task); frames are pushed at ≤2 fps, coalesced, bounded, read-only, never persisted.
10. **Group branch:** for `/mcp/all`, the caller's device resolves the target from the token's
    explicit list, sends one direct mesh hop and the target verifies/audits. A remote group page
    observes read-only via `observe.follow`; it cannot approve/pause/take over/end. `task.detached` /
    `AI 已断开` is shown for stateful `/mcp` disconnect; `/mcp/all` is stateless between calls and
    makes no false disconnect claim.

**Failure paths not drawn:** `client_identity_required` / `task_required` refuse before side
effects and before any target audit; unknown/removed target is `404 unknown_device`; unreachable is
`503 target_unreachable` + `Retry-After`; timeout is `504` with trace; a transport failure is never
reported as a tool result. An interrupted call may have run; check Activity/Task calls before
retrying. The full catalogue is 3.11.

## 4.8 Trust boundaries and deployment summary

| Boundary | What crosses it | What enforces it | What must never cross / be assumed |
|---|---|---|---|
| Operator ↔ local page | Operator input, page state, display copy | Loopback listener + `Host` + same-origin gate; OS account | No remote page, no login/cookie/operator token; no AI token as page rights. |
| AI client ↔ device AI door | Token, identity headers, Task/call arguments | Token gate (install/fleet), target verification, hard contract, policy, holder; profile filters list only | Client identity is attribution, not authorization; `clientInfo` is fallback; no AI self-approval/resume. |
| AI client ↔ group target | Fleet token, request, identity headers (one mesh hop) | Target verifies membership, token hash, epoch, explicit scope, tools, destructive consent, expiry | Caller/hub/broker does not authorize; a broker is untrusted transport. |
| Page ↔ group target | Page caller grant (short-lived, signed) | Caller signs; target verifies membership/grant/group/epoch/nonce/scope; destructive policy | No AI token used; no page grant on `/mcp/all`; no group route for task decisions. |
| Group member ↔ group member | Signed fence state/sync, direct calls, observation stream | Fence quorum/anchor; canonical merge; per-call target verification; `observe.follow` admission | No host authority; no auto-learned identity; stale/partitioned peer may lag, token epoch is the revocation boundary. |
| Device ↔ launcher / release | Release doc, sidecar, binary, pointer, Setup | Signed sidecars/doc; launcher re-verify/probe; E2a Authenticode for Windows images; mirror/pointer/verify-release | E2a is internal trust only; no public-trust claim; a device never publishes releases. |
| Device ↔ public internet | None required for runtime | Local-first; group over private network/mesh; landing not required | No public console/public MCP origin; no vendor cloud in the runtime path. |
| Plugin ↔ device | Plugin tools, plugin process (unsandboxed) | Operator-only install/remove/restart from the local page; attribution/audit; warning | Not an untrusted-app sandbox; plugin code runs as the device user; no marketplace/registry/signature. |
| Browser ↔ machine | Web pages, downloads/uploads, network | Fresh profile per launch; process-tree ownership; sandbox default (`SUMMRISE_CHROME_NO_SANDBOX` is an operator host decision) | Fresh profile isolates browser state, not the device; no per-site egress policy; shared OS account = shared operator. |

**Deployment shape.** One Windows machine installs the signed runtime + desktop shell; the operator
uses it locally or joins it to the group. The group is the operator's own machines (current canary:
vm2 hub node + 9VH + 84T) over the private network; the hub node is an ordinary peer. The release
pipeline is external CI + mirror/pointer; it is not a runtime dependency. The landing page is
optional distribution only and is not deployed by this design.

---

# 5. Deep Dives

Each deep dive records **Decision — Alternatives considered — Trade-offs — Failure modes — How
verified**. Alternatives are the ones recorded in the project docs or directly forced by a
documented constraint; unrecorded ideas are not presented as decisions. "Proposed / not in the
record" labels analysis or ideas that were not chosen/approved. Where a claim is historical (for
example the 2.2.23/2.2.22 live evidence), it is labelled. 2.2.24 live proof is recorded for
rollout, the auto-record DSH proof, D2 (AI-saved record → chip/count → delete/restore/delete/
purge), Files, live verify, the real-machine records/loops probe, both rollback drills, R-3
(attempt 1 partial → attempt 2 complete), cleanup (`preexisting=[]`; one real task interrupted by
the Setup restart and not cleared) and the probe-token revoke, and the 2.2.24 docs pass followed
as this document and the living docs.

## 5.1 (a) One-task-one-thread and the foolproof page rules

**Decision.** The workbench is one task thread plus a separate recent-tasks list and a `本机工具`
drawer. The first-level layout is **工作台 / 操作档案 / 设置** with settings tabs **AI 接入 / 更新 / 设备与
群组 / 高级**. 操作档案 is the machine-local read-only/cleanup procedure dashboard (records, repro
actions, loop history, and Stop for a running loop; no review/approval step, no loop start and no
create/edit/save path). The thread is a read-only record: no chat input, no user bubbles, no
pause/approval/takeover/end/cancel/retry control, no CUA. A running Task carries an inline,
read-only `操作显示` card (action line, plan step, honest badge, current step's real frame, `放大` dialog).
Operation records are AI-only: the AI saves them automatically before `task.end` through
`records.save` (auto-linked to the running task) or `task.end({record})`, as the MCP contract
states. The local task thread shows the linked records as related-record chips (task-row
**档案 N** count) or a quiet auto-save note when none are linked; there is no
**保存为操作档案** / **再存一条** modal and no page write path. A remote selection shows a static
local-only note, fetches nothing and keeps the thread read-only. The page never polls for records.
The 2.2.14 desktop workbench is retained only under **高级 → 旧版桌面视图（调试）**. The thread is
quiet: no `· 只读` suffix or footer `只读记录`, no bookkeeping `task.*` activity rows, no repeated
`runs.exec` command args. First-visit language follows the browser; a manual choice persists.
Errors are specific and actionable; a typed device refusal is never shown as "check online". The
page declares `approval_ui=0`; break-glass is outside the page. *(this section; §4.3;
`docs/PRODUCT.md`; `2.2.24-release/`; 2.2.23/2.2.22 roots historical)*

**Alternatives considered (recorded).**

- **Two workbenches:** keep the 2.2.14 read-only desktop as the live view and add `展开实时画面` as an
  overlay. **Rejected** (2.2.18 foolproof pages): the overlay added no decision information,
  duplicated the thread, and the operator's 2026-12-29 feedback asked for a live card **inside the
  thread**, not a second workbench. The 2.2.14 view was demoted to an explicit Advanced debug entry.
- **Approval / pause / takeover controls on the page** (the pre-2.2.14 design): **rejected** for the
  shipped page by operator decisions A1/A2 and the read-only rule; backend routes remain for
  API/legacy/rollback. Any approval UI is explicitly parked in the parking lot.
- **Page-generated recovery key** (the page audit's option A): **rejected**; the offline
  recovery-anchor boundary stays (public key only in the page; private key offline).
- **Auto-created Tasks / implicit work** (pre-2.2.16 AI behavior): **rejected on AI doors**; the
  hard contract requires `task.begin` and a running Task for non-ambient work. The legacy auto path
  remains only for retained raw/legacy bridge paths and old records.
- **Bookkeeping rows and a `只读` suffix** (2.2.18): **removed** in 2.2.19; the operator wanted a
  quiet record, not internal ceremony. `task.begin/update/status/end/list` leave the activity
  rows; `runs.exec` shows the command once.
- **English-first regardless of browser** (2.2.18): **changed** in 2.2.19 to browser-following
  first visit, with the manual 中/EN switch persisting.
- **Showing the raw refusal code in the activity row** (before 2.2.18): **replaced** by plain
  Chinese labels for known refusals; unknown codes stay at `已拒绝` / `失败`, and the raw code
  remains in the audit source.
- **Keep cleared test Tasks as history** vs a clear action: **clear** was chosen (2.2.19) because
  release/acceptance probes polluted the operator's task list; only ended probe Tasks are removed,
  audit rows/transactions stay.

**Trade-offs.**

- **Safety/honesty over control.** The operator cannot pause or approve from the page; the page
  cannot pretend to be a control surface. In exchange, no control can be misleading about what the
  backend actually does, and an AI cannot be "approved" by a stale page click. The cost is a
  separate emergency path (tray/CLI) and a page that cannot resolve an Ask; that is the intended
  posture (`ask_tools` empty by default; an Ask fails fast with `approval_unavailable`).
- **One thread over a cockpit.** Less at-a-glance parallelism: the page shows one selected Task's
  thread plus a recent list and a one-line other-running indicator; it does not restore the 2.2.14
  live strip/multi-window stage as the primary view. The inline `操作显示` card and the clickable
  running indicator recover the "what is it doing now" signal without a second workbench.
- **Quiet record over bookkeeping.** Hiding `task.*` rows makes the thread readable but means the
  page's activity list is not a complete journal; the audit and task/call records remain the
  complete evidence.
- **Browser-language default over an English-first brand.** The page adapts to a Chinese operator
  by default while keeping technical nouns; an English browser still gets English and a manual
  switch always wins. Tests pin both.
- **Read-only record over operator workflow.** The page will not retry, cancel, hand back or take
  over. Those are backend/legacy operations or tray/CLI break-glass; the page's value is watch,
  inspect, audit and local tools.

**Failure modes and honest limits.**

- The page cannot stop a runaway AI Task. Only the tray/menu, `scripts/operator-stop` or the local
  operator API can; if the operator expects a page button, that expectation is wrong by design.
  The page states the tray path.
- An Ask with only the current page connected fails fast rather than parking; an AI that expects an
  interactive approval must stop and tell the owner. There is no always-allow/remember.
- A Task may be cleared/evicted while the page shows it; the 404 path and reconciliation are the
  mitigation (5.2). The page can lose a row rather than show stale data.
- A failed step keeps the Task running (`最近一步失败`); the operator must decide via the AI/tray.
  The page does not auto-retry.
- The page is a single large embedded bundle (11,412.34 kB build / 11,412,339 B on disk) served on loopback; there is no Node
  runtime on the machine and no public CDN fallback. A stale committed bundle is a release-gate
  failure (`build-web.sh --check`), not a runtime option.
- A remote machine's thread is read-only and the remote page is a notice; a remote operator cannot
  steer it. The legibility cost is acceptable because remote decisions are not supported.
- **Stale copy risk:** the Advanced tool-catalogue copy's old "core 38 ... full adds 19" was fixed
  in 2.2.23 (the copy now uses the registry constants and says **49 core + 19 full = 68
  advertised**); the default-ask wording was fixed in 2.2.22 and the runtime default is
  `ask_tools` empty since 2.2.3. The landing page hero preview still shows the 2.2.14 workbench
  capture — a page-truth/presentation debt (NOTES.md), not a behavior change.
- **Workbench cache:** after a records-page delete/purge, the workbench can keep a cached chip or
  count until the task selection changes, Retry is used or the page reloads; the page never polls
  for records and there is no save step to refresh them. The record itself is deleted.
- **Visual/a11y limits:** R-1 visual/serial and an independent a11y audit are waived/limited; token
  contrast tests and `gate:local` cover a lot but are not a substitute for an independent audit.

**How verified.** Page typecheck, jsdom suite, `build-web.sh --check`, `gate:local` 10 fixture legs
(local, home, states, layout, access, update, devices, records, workbench, en), real-browser D2 on 9VH/84T
(**2.2.24 PASS**: 57.54 s / 196 calls and 69.64 s / 179 calls; AI-saved record → chip/count →
delete → restore → delete → purge with zero residue; manual write controls absent; remote
selection fetched no records/loops; 2.2.23 history: 40.86 s / 144 calls and 50.0 s / 135 calls
with the fresh-page save path; 2.2.22 and earlier historical), layout at
1600/980/760/390, `noClippedBoxes`/`noOverflowingContent`, live/legacy overlay checks and the
2.2.19 quiet-thread/browser-language/clear-tests tests. The `workbench` fixture covers the task
chip/count, record link, remote no-fetch and the quiet auto-save note with no save
control; 2.2.24 drops `records.save`/`records.update` from the page work-transaction list
(35 tools). 2.2.24 page tests: **225 files, 5168 passed + 2 expected fail**; `gate:local` 10/10.
Evidence: `/home/zss/lf-evidence/2.2.24-release/` (D2, live verify, auto-record proof, records
probe), with `/home/zss/lf-evidence/2.2.23-release/` and earlier roots historical.

## 5.2 (b) Events, task reconciliation and the ghost-row fix

**Decision.** The page has one `/events?approval_ui=0` SSE and bounded authoritative reads, not
polling. The opening tail is a bounded replay of the newest **64** journal rows; those opening rows
are marked `replay: true` on the `device` frame. The page ignores replayed rows for **AI task/call
state** (the activity rail still draws them as history). It applies the live
`operator.tasks_cleared` event by removing its `task_ids`, and it **reconciles** each authoritative
`GET /api/local/tasks?limit=64` read: rows absent from the list are dropped unless (a) a live event
added them after the read began or (b) they are the selected Task; newer live event rows win over
older read rows. The 2.2.19 404 path drops only the unknown row; switching machines creates no
Task. *(`docs/MASTER-DESIGN.md §3.5, §5.2`; 2.2.20 release evidence; `localFeed.ts`,
`localAiModel.ts`, `operatorApi.ts`)*

**Alternatives considered (recorded).**

- **Merge-only reads** (the pre-2.2.20 behavior: `listTasks` only merged into state): **rejected**
  because a cleared/restarted Task could come back as a ghost row from the replay. The new
  reconciliation is authoritative.
- **Rebuild Task state from replayed `task.started`/`task.ended` rows**: **rejected** for AI state;
  replay is history for the activity rail only. The replay was the source of the ghost row.
- **Drop the replay tail entirely**: not chosen; the activity rail still wants bounded history. The
  replay is kept and marked, not removed.
- **On 404, reload the whole list or retry**: **not chosen**; 2.2.19's 404 handling dropped just the
  row. 2.2.20's reconciliation prevents the ghost row from appearing in the first place; a later
  404 still drops only the row.
- **Timer/polling reconciliation**: **rejected**; the page has no polling. Reconciliation happens
  on boot/reconnect and on each authoritative read/event, not on a timer.
- **Clear the selected Task on any read**: **rejected**; the selected Task is kept (the operator is
  looking at it), and a live event added after the read began is protected.

**Trade-offs.**

- **Small race window.** A read begins; a live event adds a Task; the read response does not include
  it. The guard keeps that Task (live event after read began). Without the guard, an in-flight read
  could drop a just-started Task. With it, a Task that was actually removed concurrently may
  briefly survive until the next read/event; the next authoritative read settles it.
- **Selected Task is sticky.** A selected Task absent from the list is kept; if it was actually
  cleared, the page keeps showing it until the operator selects another Task or the detail read
  returns 404. This favors not yanking the view the operator is reading over instant removal.
- **Bounded replay.** Only the newest 64 journal rows are replayed; deeper history is in the
  authoritative reads/audit, not the live tail. A long-disconnected page does not reconstruct
  arbitrary history from the SSE tail.
- **Event ordering is best-effort.** The page uses event arrival and guards "after the read began";
  there is no global sequence across journal reads and SSE. The rule "newer event rows win over
  older read rows" is the ordering contract, not a distributed transaction.
- **No polling means a missed/lost stream needs reconnect.** The `/events` connection is the live
  signal; on reconnect the page re-reads authoritative state and starts from a fresh replay tail.
  A silent broken stream is detected by the SSE connection lifecycle, not a heartbeat.

**Failure modes.**

- **Ghost rows after clear/restart** — the bug fixed in 2.2.20: the replay's `task.started`/`task.ended`
  rebuilt a cleared Task; clicking it hit `404 task_unknown` and 2.2.19 dropped one row per click.
  Fixed by replay-marking + reconciliation. Evidence: 2.2.20 live checks and page tests.
- **Task evicted/ended between list and detail** — detail returns `404 task_unknown`; the page drops
  the row and keeps the rest. No resurrection.
- **Duplicate or out-of-order events** — the state reducer treats event rows as newer; duplicate
  `operator.tasks_cleared` is idempotent by id; an older read cannot overwrite a newer event row.
- **Server restart** — live Tasks are boot-scoped; the new boot returns `404 task_unknown` for old
  ids; the list reconciliation drops them. Audit remains.
- **A stale/partial `/api/local/tasks` response** — treated as authoritative for its read; the
  "live event added after read began" and selected-Task guards limit collateral. A transport
  failure is a named error, not an empty list (the page must not pretend zero Tasks).
- **More than 64 recent Tasks** — the page's list read uses `limit=64`; older ended records are not
  shown in the live list (retention is 64 ended anyway; audit remains). This is a display bound, not
  a data-deletion claim.
- **Selected Task evicted** — kept by the selected-Task guard until detail 404 or selection change;
  the page should surface that state honestly (no fabricated detail).
- **Offline/reconnect** — the page keeps the last state, shows `实时连接中断 · 正在重连`, and re-reads
  on reconnect; no fake "still running". An initial connection that has not gone live yet reads
  `连接中…` (or `实时连接尚未建立 · 正在重试` when offline), not a lost connection. A failed remote
  task-list read is named as the target machine's failure and keeps its real detail.

**How verified.** Rust frame/tail tests assert opening-tail rows carry `replay` and live rows do
not; page tests cover replay ignored for AI state, `operator.tasks_cleared`, reconciliation, the
`limit=64` read, 404 drop and selection guards (`localFeed.test.ts`, `localAiModel.test.ts`,
`operatorApi.test.ts`, `LocalApp.test.tsx`); 2.2.20/2.2.21 live verify (D2, page 200 markers, R-3)
and cleanup recorded no ghost rows (historical). 2.2.22 added the records rail and truthfulness
fixes; 2.2.23 added the workbench linkage (records fetched once on selection, no polling/SSE);
2.2.24 removes the page save path and keeps the same read pattern with the quiet auto-save note.
The 2.2.24 live verify and D2 PASS on both devices (57.54 s / 196 calls; 69.64 s / 179 calls) and
the 2.2.24 rollout passed with 53/53 required markers; the 2.2.23 live verify/D2 (40.86 s / 144
calls; 50.0 s / 135 calls) and 56/53 markers are historical; the current table is 53 keys / 50
required.

## 5.3 (c) Files listing, paging and large-folder UX

**Decision.** `files.list` keeps its **old** contract when `offset` is omitted: the entry array (up
to 1000), and a directory over 1000 is a typed refusal, never a silent prefix. With `offset`, it
returns `{entries, offset, total, next_offset}`: at most **1000** name-sorted entries from the
zero-based position; `next_offset` is `null` at the end; offset past the end is an empty page with
the real `total`. `root` (workspace default, optional shared) and `offset` (minimum 0) are in the
advertised schema. The page reads with `offset`, follows `next_offset` up to a **5000-entry display
bound**, then reports the real count and points to terminal/subfolder. A typed device refusal shows
the machine-could-not-read sentence (device sentence in `title`); only a transport failure keeps
"check that the machine is online". *(`2.2.24-release/`; `FilesPage.tsx`;
`files-live-224.log`; `device/device/src/capabilities/files/*`; §3.8; 2.2.23 `2.2.23-release/`
and 2.2.22 historical)*

**Alternatives considered (recorded/forced by the contract).**

- **Silent truncation at 1000**: **rejected** by the existing "never a silent prefix" rule; the old
  array answer is a refusal for over-cap directories, and the paged answer reports `total`.
- **Change the old array answer for every caller**: **rejected**; the additive `offset` path keeps
  existing callers/agents working. Old clients that omit `offset` on a >1000 directory still get
  the refusal (and are told to pass `offset`); the page uses the new path.
- **Unbounded page loading**: **rejected**; the page could chain an unbounded number of calls and
  DOM rows. The 5000 bound makes the failure explicit and points to the terminal, which can browse
  the folder. The device itself can page any folder; only the page view is bounded.
- **Treat a device refusal as a transport failure**: **rejected**; it made a large folder look like
  an offline machine (the 84T incident). The classification is now explicit.
- **Only fix the copy, not listing**: **insufficient**; the 84T root (1167 entries) still could not
  open. Paging is the fix; the copy change fixed the misleading diagnosis.

**Trade-offs.**

- **Two `files.list` shapes** (array vs paged object). The page only uses the paged shape; old
  callers/agents see the old shape. This is additive at the tool level (the docs call out no
  protocol/topology/group-state/data-layout/token-format/page-layout change; the page layout and
  markers are unchanged). The cost is that a caller must read the schema/docs to know which shape
  it gets, and the two shapes must stay consistent.
- **Page bound vs completeness.** 5000 entries is a display compromise; a folder of 6000 is
  browsable by the terminal/subfolder, not by the page. The device still pages; no data is lost.
- **Per-call 1000-entry cap.** Keeps each answer bounded (payload/render) but makes big folders
  take multiple round trips. 84T's 1167 needs 2 calls; a 5000-entry folder 5.
- **`total` can change while paging** (TOCTOU). The page uses the first page's `total` for the
  5000-bound check and follows `next_offset`; concurrent adds/removes can make pages inconsistent.
  This is a display of a live filesystem; the page cannot snapshot it. (Analysis; not a documented
  decision.)
- **The page's error line carries `detail` (device sentence) in `title`**, so the visible voice is
  the page's plain sentence while the device's exact words remain available as evidence. That is a
  deliberate split; some operators may still want the raw sentence inline.
- **Backward-compatible schema change** (`root`, `offset` added) requires the registry schema and
  parser required-set to agree; the 2.2.21 gate caught a stale required-set test listing only
  `["root"]` and fixed it to `["root", "offset"]`. That is exactly the kind of drift the tests are
  for.

**Failure modes.**

- **A folder >1000 used to look offline** (84T): the page fell through to the transport sentence.
  Now paging; the typed refusal path shows "machine could not read..." with the device title.
- **A folder >5000**: the page reports `有 <total> 个条目，超过页面可显示的 5000 个...` and points to the
  terminal/subfolder; it does not silently truncate or call the folder unreadable.
- **A non-advancing `next_offset`** (`next_offset <= offset`): the page throws rather than looping;
  a malformed paged answer is an error, never an empty folder.
- **A root not configured** (`shared` when not exposed): the device's sentence is shown as the
  detail; the page does not guess.
- **Old client with no `offset` on a >1000 folder**: still gets the old typed refusal; the refusal
  now tells it to pass `offset`. It does not get paging for free; that is the compatibility choice.
- **Page bound check uses `total` from the first page**: if the directory grows past 5000 after the
  first page, the page may follow up to the new total? The check `page.total > MAX_LISTED_ENTRIES`
  runs on each page, so a later page can trip it; if it shrinks, the page ends when
  `next_offset` is null. Inconsistent snapshots are a residual (analysis).
- **File read cap** remains separate: >1 MiB files are refused, not paged; base64 does not bypass it.
- **84T live proof (now PASS)**: `files-live-224.log` confirmed 1,172 entries (1,133 files + 39
  folders), 2 pages, Files tab rows=1172, no alert; 9VH 248, 1 page. The 2.2.23 run confirmed
  1171 (1,132 files + 39 folders), 2.2.22 confirmed 1170 and 2.2.21 confirmed 1168 (historical);
  the diagnosed case was 1167 (1129 + 38) and the small deltas are live filesystem changes
  (`NOTES.md`). The live runs prove the paging path.

**How verified.** On 2.2.24: `scripts/check.sh --fast` PASS; page typecheck PASS; `TZ=UTC npm
test` 225 files / 5168 passed + 2 expected fail; `gate:local` 10/10 legs (including the drawer Files
fixture split across two pages, the records fixture and the workbench fixture); `build-web.sh --check` exit 0; `git diff
--check`. Focused `files` list tests and registry schema tests were added on 2.2.21 and remain
green (2.2.21 local: `scripts/check.sh` exit 0, 97 binaries / 4340 passed; `FilesPage.test.tsx` 44
passed — historical). Live on 2.2.24: `files-live-224.log` — 84T `files.list total=1172`, 2 pages,
Files tab rows=1172, summary `1172 entries: 39 folders, 1133 files.`, no alert; 9VH 248, 1 page.
Evidence: `/home/zss/lf-evidence/2.2.24-release/`; 2.2.23 and 2.2.22 roots historical.

## 5.4 (d) Trust, attribution and policy

**Decision.** (1) Every `tools/call` on `/mcp` and `/mcp/all` needs `X-Summrise-Client-Id` +
`X-Summrise-Client-Name` (optional version); `clientInfo` is only a fallback on non-enforced/legacy
doors; client identity is attribution/task-holder scoping, never authorization. (2) Non-ambient AI
work needs a running Task (`task.begin`; no auto Task on AI doors). (3) The page declares
`approval_ui=0`; it renders no approval/pause/takeover/end control; break-glass is the tray/CLI/local
operator API. (4) E2a internal-trust signing only; E2b public trust is OPEN. (5) A group policy
change/epoch bump revokes all fleet tokens; responses carry `tokens_revoked`, `revokes_fleet_tokens`,
`warning`; the page warns to re-onboard. (6) `member_page_destructive` defaults **false**; a page
holder cannot run destructive tools on another member's machine unless the policy permits.
(7) Plugin install/remove/restart are operator-only; plugin code is unsandboxed. (8) Every target
verifies membership/credential itself. *(`docs/MASTER-DESIGN.md §3.2, §5.4`;
`docs/CONNECT-MCP.md`; `docs/PRODUCT.md`; `docs/ARCHITECTURE.md`)*

**Alternatives considered (recorded).**

- **`clientInfo` as identity / authorization**: **rejected**; it is display attribution. Headers are
  mandatory for the contract; a client-supplied `_meta.summrise.client` is ignored.
- **Auto Task / implicit work** (pre-2.2.16): **rejected on AI doors**; explicit Task or inherit a
  named Session's Task. The legacy auto path is retained only for old/raw bridge paths.
- **Approval UI on the page**: **not built**; A2 fail-fast + the parking lot (any approval UI is
  parked). The backend approval routes and legacy approval viewer remain for compatibility/tests.
- **Host-minted per-call grants / host authority**: **replaced** by hostless direct target
  verification (5.5). Page grants are only for page holder calls, never AI credentials.
- **Public trust now (E2b)**: **not claimed**; E2a internal trust was implemented as an interim
  managed-device decision; E2b (SignPath/SSL.com/others) is an OWNER decision.
- **Keep old fleet tokens after a policy change**: **rejected**; a policy change is an admin
  boundary, so old standing tokens must not outlive it. This deliberately forces re-onboarding.
- **Default `member_page_destructive=true`** (pre-2.2.16): **flipped to false**; a new group's page
  holder is read-only toward other machines until an admin opts in. Fleet tokens keep their own
  per-token destructive consent, so the policy narrows member pages, not a token's consent.
- **Let AI install plugins**: **rejected**; plugin code runs unsandboxed as the device user, so
  install/remove/restart are operator/page-only (`-32602` on AI doors).
- **Sandbox / plugin marketplace / signed plugin registry**: **not built**; parked/future design
  direction only.

**Trade-offs.**

- **Mandatory headers break anonymous/simple clients.** Every AI client must be configured with
  identity headers; that is the point (attribution + holder scoping), but it raises onboarding
  friction. Mitigation: the page's one-button connection code includes the identity; the DSH config
  and quick check show the headers; `initialize`/`tools/list` stay open.
- **No approval UI means `Ask` is not usable with only the current page.** The supported
  configuration is `ask_tools` empty; an operator who configures `ask_tools` must use a legacy
  approval-capable viewer or API. This is honest but limits per-call confirmation on the current
  page. It is the A2 decision.
- **Policy changes are disruptive.** Revoking all fleet tokens forces re-mint/re-onboard; the API
  and page name it. The alternative (old tokens survive a policy change) would make the policy
  boundary meaningless.
- **E2a is not public trust.** Managed devices import the root; ordinary machines may show an
  unknown publisher. The benefit is a verifiable internal chain without a public CA purchase; the
  cost is external trust (E2b/B4 open).
- **`member_page_destructive=false` narrows remote page power.** A page holder cannot perform
  destructive remote calls by default; the operator must opt in via policy. Fleet tokens are not
  narrowed by this field (their own consent applies). The old behavior is one admin policy change
  away.
- **Token tool snapshots require re-mint for new tools.** Tokens keep their signed snapshot; new
  tools need a re-mint. This protects existing tokens from surprise scope changes but means the
  operator must re-mint to get new tools (the credential API shows missing/extra/stale warnings).
- **Identity scoping and the install holder.** Fleet holders are client-scoped; the local install
  holder remains one holder for `task.list`/`task.status` visibility. Two concurrent local clients
  sharing one install token share that visibility; use one install token per client or a fleet
  token. Documented limit, not a bug.

**Failure modes.**

- **Missing headers** → `client_identity_required` before side effects; no Task. `initialize` and
  `tools/list` still work so the client can discover tools.
- **A client with no Task** → `task_required`; the AI must call `task.begin` and retry. The server
  does not auto-create (so the page never shows a mysterious auto Task).
- **DSH / client not configured** → errors point at the missing header/next step; the page's
  connection code carries the identity. DSH does not yet consume `summrise://connect`/QR directly;
  text copy is the working path (deferred).
- **Ask with only the current page** → `approval_unavailable`; no pending row. A caller that retries
  in a loop is misbehaving; the error says do not retry.
- **Policy/epoch change** → all old fleet tokens fail (`stale_epoch`/invalid); the page warns; the
  operator re-mints/re-onboards. A token on a partitioned target may be accepted until the target
  merges the revocation/removal (documented stale-accept window).
- **Moved bearer token** → a new holder; previous Sessions are not accessible (holder ownership).
  A stolen token still has its scope/expiry/epoch; revoke it.
- **Policy file corrupt** → conservative fallback (ask old five + browser actions), never less
  asking. `ask_tools` read-only entry is `invalid_policy`; `expected_revision` CAS conflict is
  `policy_conflict`.
- **E2a root absent** → SmartScreen/unknown publisher; the installer still installs; E2a is not a
  runtime dependency. Internal root compromise/revocation follows the E2a runbook.
- **Plugin installed by the operator** → code runs as the device user (SYSTEM if the service is
  SYSTEM); no sandbox, no signature/marketplace. The page warns; install is operator-only. A
  malicious plugin is a trusted-code compromise.
- **Browser profile isolation is not a tenant boundary** → fresh per-launch profile isolates
  cookies/storage between launches, but downloads/uploads/files/network share the device user;
  `SUMMRISE_CHROME_NO_SANDBOX` weakens renderer sandboxing by operator choice. A shared OS account
  is a shared operator.
- **Page origin/CSRF** → loopback peer + loopback `Host` + same-origin gate; a cross-site form or
  DNS-rebinding name is refused. No cookie to steal; no login to bypass.

**How verified.** Hard-contract tests (missing headers, missing Task, title/plan, no side effects),
DSH live A7/R-3 (2.2.20–2.2.23 historical; 2.2.24 R-3 PASS 15/15 after attempt 1 was partial,
attempt 2 complete on the standard fanout, no merge needed), A1/A2/A3/A4 checks,
approval fail-fast tests, policy-fence/revocation tests and the 2.2.17 response fields,
token-scope tests and stale-scope warnings, E2a installer CI sign/verify + 9VH/84T root/payload
checks, `check-no-console`, `check-hostless-copy`, and the 2.2.24 live verify. Key evidence:
`/home/zss/lf-evidence/2.2.24-release/` (`live-verify.log`, `R-3-20261231/`), `EVIDENCE.md`,
`docs/PRODUCT.md`, `docs/ARCHITECTURE.md`; the 2.2.23 and earlier roots are historical. 2.2.24
changes the operation-record authoring contract (AI-only; the page loses the write path;
`records.save` auto-links the running task and takes no `task_id` input; `records.manage` stays
page-only) but not the protocol or authorization area; its live contract/A1–A4 checks passed on
both devices (the A1 pause-refusal loop hit the refused-call rate limiter on both and both
recovered) and R-3 passed 15/15.

## 5.5 (e) Hostless group, fence and audit fanout

**Decision.** The group is **hostless**: each member holds the signed group state (fence chain +
operations) and merges peer-to-peer; there is no host service/port/address, no host aggregate/
router, no host-minted per-call grant. Every group call is a direct caller→target mesh hop; the
target verifies caller membership, token/grant, epoch, scope, destructive consent and expiry. Admin
changes are co-signed fences; a newly added admin/re-admitted device signs acceptance; an offline
anchor resolves admin conflicts/recovery and can rotate itself. Group audit fans out only
`scope: group` rows from reachable members with **5 s overall / 1.5 s per peer / ≤200 rows per peer
per page**; it is advisory, partial and not tamper-evident. Mesh pins broker/peer identities; the
broker/relay/STUN is untrusted transport. Current topology: vm2 `role: node` (ordinary peer),
9VH/84T members; group `Local` 3/3; cutover executed 2026-12-20. *(`docs/ARCHITECTURE.md`;
§4.5; this section; `2.2.24-release/hub-fleet-after.json`)*

**Alternatives considered (recorded).**

- **Fixed host role (2.2.0) / host aggregate/router**: **superseded** by the approved hostless
  architecture (2026-12-18) and the 2026-12-20 cutover; the 2.2.0 host role remains only for
  rollback/history and is never hostless authority.
- **Host-minted per-call grants / host-private MCP listener / per-device host route / `device`-kind
  tokens**: **retired** from the target design; page caller grants are short-lived page-only; fleet
  tokens are verified at the target. Migrated device tokens are retired/re-minted as fleet tokens or
  local `/mcp`.
- **A central audit store / complete fleet ledger**: **not chosen**; each device writes local audit
  and group-scope rows fan out with bounds. The price is partial/advisory Activity and no tamper
  evidence against a compromised member.
- **Trust the broker/relay or use a CA**: **rejected**; pins, signed hello/challenge, peer identity
  pins; broker is in-memory rendezvous, relay splices ciphertext. A lying broker can deny/leak
  metadata, not forge identity/grants.
- **Auto-learn group identity/routing from control facts**: **rejected**; the group id + signed
  fence chain are truth; hints are discovery only; a host-shaped address field is rejected.
- **No anchor / online key rotation only**: **rejected**; the offline recovery anchor is the
  break-glass boundary; no in-page keygen and no create-without-anchor.
- **Default `member_page_destructive=true`**: **flipped to false** (2.2.16) and the canary `Local`
  policy is set false in the rollout; an operator opts in via a policy fence.

**Trade-offs.**

- **No host means no easy answer for conflicts/HA.** An admin conflict pauses admin changes until
  the anchor resolves it; an offline admin quorum blocks control operations; an offline target has
  no HA; losing the anchor removes break-glass recovery. These are the price of no host and no
  trusted third party.
- **Direct one-hop calls** avoid a host bottleneck and host authority, but every caller must know
  the target and every target must verify; the mesh must handle NAT/relay (broker/relay/STUN,
  pinned). The accepted topology is an operational residual (S5.8 not met).
- **Replicated state** converges but can lag: a partitioned member keeps its last merged state and
  may accept a stale credential until it merges the revocation/removal. Honest, but not a
  linearizable revocation.
- **Bounded audit fanout** keeps Activity fast and bounded (5 s/1.5 s/200 rows) at the cost of
  partial results, named peer failures and no complete record. Local-only rows never leave.
- **The 3-machine canary is not the 16-member design envelope.** The caps are 16 members/16 invites/
  64 tokens/≤1 MiB snapshot; 16-member fanout/load was not run (R-5 waived). The canary proves the
  3/3 group and the paths, not the full-scale claim.
- **Policy changes revoke tokens** (5.4) — disruptive but deliberate; the page warns and the
  response names it.
- **Direct caller→target verification duplicates work** (each target verifies; caller has no
  authority) and means a caller cannot use a host as a single checkpoint; that is the security
  choice.

**Failure modes.**

- **Admin conflict/deadlock** — canonical state stays at the previous fence; admin changes pause;
  only an anchor-signed recovery resolves; retracted operations/invites are dropped/reissued.
- **Lost admin / lost anchor** — admin quorum still works if enough admins remain (three or more
  admins can remove a lost/compromised one anchor-free); losing the anchor removes break-glass
  recovery; anchor compromise is root compromise.
- **Removed machine offline** — keeps local data/pages, shows removed; may stay reachable until it
  syncs; it can re-join only with a fresh invite causally after removal; its old tokens are
  tombstoned/epoch-invalid.
- **Partition/rejoin** — local work continues; membership/tokens/epoch converge after heal; a
  stale target may accept an old credential until merge. Control ops need quorum online.
- **Broker/relay outage** — new rendezvous/direct calls stop; local work continues; sync waits for
  the broker or a direct address; `target_unreachable`/`Retry-After`; no HA.
- **Audit partial/lying member** — Activity reports per-member availability and partial; a
  compromised member can lie about/omit its own rows; not tamper-evident. Local audit still holds
  that machine's rows.
- **Rolling upgrade** — an older peer's `audit.read` may reject the paginated request, so it
  appears partial/unreachable in Activity; calls are unaffected.
- **Invite leakage/reissue** — every fence clears outstanding invite codes; reissue; single-use
  member-only invites; expiry; `max_invites` cap.
- **Policy change surprise** — old fleet/QR tokens stop; users must re-onboard; the page/response
  warns. A member without admin rights cannot mint; the page tells them to ask an admin or use
  manual setup.
- **Scale beyond 3** — 16-member fanout, cold start, observation/approval load are unproven (R-5
  waived); the caps/snapshot limit bound the design, not a measured SLO.
- **Transport residual** — self-hostable/configurable transport is not added; the accepted
  topology (vm2 broker/relay + oracle STUN) is an S5.8 gap; broker pin rotation is the operational
  procedure. Public-infrastructure readiness is not claimed.

**How verified.** Fence/state unit tests; direct-call/admission/token tests; `group_e2e` real-
process group path; 2026-12-20 cutover (vm2 `role: node`, `Local` 3/3; anchors/fences live);
2.2.20 R-3 rerun PASS 14/14 with standard `/api/group/audit` fanout (rows=24, r3=21, task_rows=20,
target=20, probe=0, gaps=0; historical); policy `member_page_destructive=false` read back in live
verify; rollback/hub backup; `check-hostless-copy`. 2.2.24 hub switch/3-3 observed (health 2.2.24
`role: node`; oracle target `45162`, moved from `49684`; backup `/var/backups/summrise-pre-2.2.24-
20261231T090508Z`; binary sha256 `b4cb1ffb…`, 65,307,208 B; drop-in `70-group-host-2.2.24.conf`;
`HUB_SWITCH_OK`); 2.2.24 R-3 PASS 15/15 on the standard `/api/group/audit` fanout after attempt 1
came back partial (84T timeout) and attempt 2 completed (`rows=21 r3=20 task_rows=19 target=19
probe=0 gaps=0`; 14 attribution checks + `group_window_complete`); the 2.2.23 hub switch/R-3
(`rows=23 r3=22 task_rows=21 target=21 probe=0 gaps=0`), the 2.2.22 target-authoritative merge
(14/14) and standard-fanout partial are historical. Evidence:
`/home/zss/lf-evidence/2.2.24-release/`, `EVIDENCE.md`, `docs/OPERATIONS.md`, the hostless
runbook; earlier roots historical.

## 5.6 (f) Update, rollback and the E2a-signed Setup

**Decision.** The launcher owns the app binary and `current.txt`/`previous.txt`; the device exposes
`GET /api/local/update` (current/previous/rollback eligibility) and `POST
/api/local/update/rollback` (a verified handoff to the launcher). Rollback eligibility requires a
usable previous pointer, a readable sidecar naming that version, and the executable on disk. The
handoff re-verifies the sidecar, probes the candidate on a scratch port, stops the owner, moves
pointers and starts the older version; rollback accepts the Setup-installed previous version via
`--install-version ... --restart`. Duplicate POSTs are deduped by a single-slot claim; a failed
handoff frees the slot. The page shows honest no-previous/same-version/`不可恢复`/`已是上一版` states
and offers no restore when the running version is the recorded previous one. E2a internal-trust
Authenticode signs the Windows payload + Setup; installer CI verifies; managed devices import the
root. The page/launcher do not edit data/group state on rollback; data/ACL/keys are preserved.
*(`device/device/src/http/update_ops.rs`; `DUpdateRollback.tsx`; `device-rollback-224.log`;
§5.6; 2.2.24 release evidence; 2.2.23 and earlier records historical)*

**Alternatives considered (recorded).**

- **Page edits the pointer / swaps binaries itself**: **rejected**; only the launcher writes the
  binary and owns the pointer transaction. The device only requests a handoff.
- **Rollback without verifying the previous version**: **rejected**; the launcher re-verifies the
  signed sidecar and probes the candidate; failures leave pointers untouched.
- **`--apply` only for rollback**: **rejected** after 2.2.16: a Setup-installed previous version
  carries a launcher-key sidecar; the 2.2.17 fix uses `--install-version ... --restart`, which
  accepts both keys and still stops/starts the owner.
- **Offer restore when the running version is the recorded previous**: **rejected**; the 2.2.19
  page state says `当前已经是记录中的上一版...` and offers no button instead of a fake restore.
- **Show a disabled button / empty previous row / install path**: **removed** in 2.2.18; a compact
  honest no-previous card (`不可恢复`) is shown.
- **Retry the rollback POST blindly after a transport error**: **rejected**; the process may exit
  while the request is in flight, so a transport error can coexist with a successful rollback.
  Dedupe + version confirmation (`wait_version`) are the contract; the operator checks the version
  and does not hammer the POST.
- **Public trust (E2b) for this release**: **not claimed**; E2a internal signing is the chosen
  interim. E2b options (SignPath, SSL.com, etc.) are an OWNER decision; no purchase/pipeline change
  was made.

**Trade-offs.**

- **Rollback is a process restart with a transport gap.** The browser may see a transport error even
  when rollback succeeded (2.2.20 observed WinHttpReceiveResponse `0x80072EFE`/`0x80072EE2` on 9VH/
  84T while `wait_version` confirmed 2.2.19). The page must be honest about confirmation, not
  judge by the POST response alone. Rollback takes tens of seconds (2.2.20: 52.1 s / 39.1 s).
- **Only the recorded previous version**, not arbitrary versions; roll-forward after rollback
  re-runs the verified Setup (2.2.16+ page/API rollback; earlier had no endpoint). Data/ACL/keys are
  preserved; tasks do not re-run (a rollback is not a task resume).
- **E2a internal trust** means managed devices can trust the chain while ordinary machines may
  still warn; the installer does not install the root on customer machines. That is a deliberate
  managed-device boundary with an open public-trust path.
- **Setup-installed previous versions needed the 2.2.17 fix**; without it the page rollback failed
  on 9VH/84T. The fix is in current builds; older rollback targets are not retroactively fixed.
- **One rollback at a time per process** (single slot). A duplicate while in flight/after
  acceptance is deduped; a failed attempt frees the slot. There is no queue; another attempt after
  a failure is a new request.
- **Update check is a local scheduler request**, not a mirror fetch from the page; the page shows
  the result via update state. No push update channel; the operator checks/updates or the rollout
  driver runs.

**Failure modes.**

- **No previous version / unusable pointer / unreadable or mismatched sidecar / missing previous
  exe** → structured `409` refusal, `current.txt` untouched; page shows the honest reason.
- **Launcher refuses/fails the handoff** → `502 rollback_failed`; pointers untouched before the
  switch; slot freed for a real retry.
- **Process exits during the POST** → transport error can be the only client-side signal; version
  read/dedupe confirm the outcome. Do not double-run.
- **Update check scheduler failure** → page names the error; no update state change.
- **Setup/installer failure** → rollout driver records the failure; no `ROLLOUT_OK`; the device
  stays on the prior version; retry per runbook. E2a missing/untrusted → installer verify fails
  when a signer is configured; unsigned branch is explicit.
- **ACL/data preservation** → W3 data layout + rollout checks; a failed preservation blocks the
  rollout. F3 browser-engine probe fixed in 2.2.15 D4; 2.2.20 Setup attempt 1 still saw the live
  browser engine on 9VH and the rollout accepted/recorded it (F3 follow-up context).
- **Rollback target already removed / disk missing** → refusal; operator can re-run the verified
  Setup (roll-forward) or use a retained version. No automatic repair.
- **E2a root compromise / leaf leak** → remove secrets (signing stops), remove root from managed
  devices, rotate/re-sign; internal trust has no public CRL/OCSP, the fleet trust store is the
  revocation boundary.
- **2.2.24 drill PASS on both devices, first attempt** — 9VH rolled back (POST `0x80072EFE`, wall
  9.2 s; `rollback_seconds=11.9`, wait 10.0 s) to 2.2.23 at 17:22:35 and rolled forward (wait
  45.9 s; `rollforward_seconds=53.4`) to 2.2.24 at 17:23:22; its roll-forward Setup cleanup
  returned `ok=false` (`task_removed=true`, `setup_removed=null`, `runs.exec` exit 4 in 68 ms)
  while the drill passed. 84T rolled back (POST `0x80072EE2`, wall 10.3 s; `rollback_seconds=80.3`,
  wait 75.7 s) to 2.2.23 at 17:24:51 and rolled forward (wait 125.1 s; `rollforward_seconds=144.1`)
  to 2.2.24 at 17:27:00; cleanup `ok=true`. Post-rollback page 11,438,803 B / 56/53 markers;
  post-roll-forward 11,412,326 B / 53/53; data/ACL/keys/desktop/E2a re-checked. 84T's read-back
  result carried a stale timestamp; the drill JSON `wait_2_2_22`/`wait_2_2_23` keys are
  misleadingly named. The 2.2.23 history: 9VH passed first try; 84T's first attempt was undone by
  an on-start update check re-applying 2.2.23, retry 1 returned `502 rollback_failed` on a locked
  `record.db-shm`, and retry 2 passed; the 2.2.22/2.2.21/2.2.20 drills are historical data points
  for the mechanism.

**How verified.** `update_ops.rs` unit tests (eligibility, dedupe, failure slot, pointer handling);
2.2.17 rollback fix + 2.2.20 Drills 9VH 52.1 s / 84T 39.1 s, data/ACL/keys preserved, E2a verified
(historical); 2.2.20 Setup/E2a 7/7 and root/payload checks; 2.2.24 installer CI `52931947532` E2a
sign/verify, candidate-check, release document, artifact verification (22 files); page
`DUpdateRollback.test.tsx` (same-version, update check, restart, rollback states); 2.2.24 rollback
drills on both devices PASS first attempt (timings above; 84T stale read-back timestamp; 9VH
roll-forward Setup cleanup `ok=false`). Evidence: `/home/zss/lf-evidence/2.2.24-release/`
(`device-rollback-224.log`, `rollback/`); historical roots `2.2.23-release/`,
`2.2.22-release/`, `2.2.21-release/`, `2.2.20-release/`.

## 5.7 (g) Release pipeline, 8-role/22-asset bundle and page markers

**Decision.** A release is a **staged, signed, verified 8-role/22-asset bundle** plus a 605-byte
pointer, not a single opaque installer. CI builds; installer CI signs with E2a and verifies the
chain; a draft GitHub release holds 22 assets;
`candidate-check` verifies the asset set, canonical sidecars, `SHA256SUMS`, inventory, release
document signatures and that the pointer is still untouched **before** publication; publication is
followed by mirror install, pointer advance and `verify-release` (mirror/pointer/rollback/git-tag
checks); then hub switch, device rollout, live verify, D2, R-3, rollback, cleanup and docs
closeout. The **page-marker table** (`tools/release/page-markers.json`) pins literal substrings of
the committed page bundle; a page change that changes the bundle must refresh the table and the
markers; the live page check asserts them. The 2.2.24 table is **53 keys / 50 required** (version
2.2.24; the 2.2.23 rollback table is 56 keys / 53 required, the 2.2.22 rollback table 48/45);
required subsets are `all` 50, `home` 12, `access` 8, `update` 6. 2.2.24 removed the four
save-record markers (`save_record`, `record_preset`, `record_saved`, `record_saved_open`) and
added the required `related_auto` marker for the quiet auto-save note; the remaining workbench
markers `task_record_count`, `related_records`, `related_record`, `related_remote` are required.
`build-web.sh --check` proves the committed page bundle is fresh. *(`docs/RELEASE.md`;
`docs/ARCHITECTURE.md`; `tools/release/page-markers.json`; 2.2.24 evidence root;
`release-body-2.2.24.md`, `docs-gates-224.log`)*

**Alternatives considered (recorded/forced).**

- **Publish straight from CI without a candidate check / mirror verify**: **rejected**; the
  pipeline verifies the staged bundle before publish and the mirror/pointer/rollback after. The
  2.2.24 evidence shows candidate-check `CANDIDATE_OK` with pointer untouched, then publication,
  then mirror/pointer, then `verify-release` 67/0 PASS.
- **A single installer/asset with the pointer pointing at it directly**: **not chosen**; the role
  bundles (hub/broker/relay/desktop/device/helper/launch/setup) and sidecars let each consumer
  verify the exact artifact it uses; the pointer/release doc/SHA256SUMS/READY chain is explicit.
- **Advance the pointer before publishing/verifying**: **rejected**; pointer stays at the previous
  release during candidate check; mirror install happens after publish; pointer advance after
  mirror; verify-release after advance. Rollback assets are checked by verify-release.
- **Trust a page change without refreshing markers**: **rejected**; `reconcile-page-markers.py`,
  `page-markers --require all`, and live page checks fail on drift. The 2.2.24 table removed the
  four save-record markers and added `related_auto` (56/53 → 53/50), after 2.2.23 added the eight
  workbench markers (48/45 → 56/53), 2.2.22 added the four records markers (44/41 → 48/45) and
  2.2.21 moved only the version field.
- **Keep parallel design/history archives in the tree**: **not chosen** under the operator decision
  of 2026-12-30; the old design/history/operations/pilot docs are deleted from the current tree
  (git history preserves them), and the living docs keep at most one current block. The 2.2.24 docs pass
  was a separate change after the release.
- **Treat a partially rolled-out release as complete**: **rejected by the project rule**; a release
  closeout names what is proven and what is pending. This document records R-3, cleanup and
  `EVIDENCE.md` because those results are in the record, and records the docs closeout separately.

**Trade-offs.**

- **More assets, more checks, more moving parts.** 22 assets, 10 sidecars, 67 verify checks,
  8 roles; the upside is per-role verification, rollback integrity, and a candidate/mirror/pointer
  chain that can be audited. The cost is pipeline complexity and more evidence to retain.
- **Staged, mostly manual runbook steps.** The 2.2.21 runbook (historical) recorded explicit steps
  and a pause at 09:05/resume at 11:11 (PAUSED-STATE/PREP); the 2.2.24 runbook records its own
  steps in the 2.2.24 evidence root. That makes the release inspectable but slower; a
  `PAUSED-STATE` is an operational reality, not a failure.
- **Page markers are literal bundle substrings**, not a semantic test. They catch a missing page
  hook/layout drift on the live page, but they cannot prove everything about the UI. The jsdom/
  browser gates are the deeper proof; 53/50 is a contract for the live check, not a UI test.
- **The bundle is one ~11.41 MB HTML file.** It is served locally, so no CDN/network cost; the
  cost is build size, parse time and the need for `build-web.sh --check` on every page change. The
  single-file/embedded design keeps the runtime free of Node and avoids a separate asset server.
- **Docs closeout followed the release by design.** The release evidence root was the interim
  truth; the 2.2.24 docs pass (this master and the 2.2.24 living docs) was executed after the
  release checks; the 2.2.23 closeout covered the prior block and the 2.2.21 closeout had removed
  the old doc tree. The cost was interim confusion if someone read the old living docs first; the
  docs pass and this master record the final state.
- **E2a internal trust** (also in 5.6): the signing chain is verifiable on managed devices but not
  publicly trusted; no E2b claim. The bundle still ships.
- **The rollout is fleet-shaped** (hub switch → 9VH/84T Setup → live verify/D2/R-3/rollback/cleanup).
  It is not a single atomic deploy; a partial rollout is possible and must be reported as such.

**Failure modes.**

- **Stale page bundle**: `build-web.sh --check` fails CI; the committed bundle is the source. A
  stale `LOGIC_SOURCE.sha256` also fails.
- **Marker drift**: live page check/marker reconciliation fails; the table must move with the
  bundle. The PAUSED-STATE/rollout script's 42/39 header is stale script text; the canonical table
  is 53/50 for 2.2.24 (2.2.23 rollback: 56/53; 2.2.22 rollback: 48/45). (This master uses 53/50.)
- **A draft release published too early / pointer moved early**: candidate-check explicitly checks
  the pointer is untouched; publish and pointer advance are separate steps. The 2.2.24 run kept
  them ordered.
- **Mirror partial/rollback asset missing**: mirror-pointer checks count/previous release/rollback
  leaves; `verify-release` verifies the rollback assets. A missing asset would FAIL.
- **CI green but release not verified**: source CI and installer CI are not permission to claim
  rollout; live verify/D2/records-loops probe/R-3/rollback/cleanup are separate evidence. 2.2.24
  has reached the auto-record DSH proof, live verify, D2 (AI-saved record path), Files, the
  real-machine records/loops probe, both rollback drills, R-3 (partial → complete), cleanup and
  the probe-token revoke; the 2.2.24 docs pass followed.
- **Rollout complete but closeout open**: both 9VH and 84T logged `ROLLOUT_OK` on 2.2.24 and the
  hub topology checks pass. R-3, cleanup and revoke are recorded in `EVIDENCE.md`; do not treat
  the rollout as a docs closeout or a new acceptance sign-off.
- **Docs stale after release**: before closeout the living docs still said 2.2.23. The 2.2.24
  docs pass updated the 2.2.24 blocks; earlier closeouts rewrote PRODUCT/ARCHITECTURE, aligned
  R-6 and removed the old doc tree; the remaining page-copy item (the landing hero preview) is
  listed under Open gaps.
- **Evidence root complete**: `2.2.24-release/EVIDENCE.md` records rollout, the auto-record DSH
  proof, Files, D2 (AI-saved record path), live verify, the real-machine records/loops probe,
  rollback drills, R-3 (partial then complete), cleanup (one cycle, `preexisting=[]`; the real
  task interrupted by the Setup restart was not cleared), the probe-token revoke and docs-pass
  status; 2.2.24 page evidence is under the same root, and the 2.2.23 and earlier evidence roots
  are historical. Drafts are still not verified until their step reports PASS.
- **E2a no-cert branch**: a local/unsigned build still works, but a configured signer cannot
  silently ship unsigned; verification fails if a cert is configured and missing/untrusted.
- **Rollout driver pre-state mismatch** (seen in 2.2.20 and again on 84T in 2.2.23 when its
  on-start update check auto-applied 2.2.23 right after the pointer advance): the driver records
  the unexpected pre-state and does not claim `ROLLOUT_OK`; 84T was rolled back to 2.2.22 and
  freshly rolled out. Check the log before assuming an ordering.

**Page marker table (2.2.24, 53 keys / 50 required).** `data-lf-*` hooks in the committed bundle;
the full map is `tools/release/page-markers.json`. Grouped for reading:

| Group | Marker keys |
|---|---|
| Shell / navigation / topbar | `shell`, `home`, `rail`, `rail_btn`, `topbar`, `locale`, `live_chip`, `machine_selector`, `settings`, `settings_tabs`, `settings_tab` |
| Workbench / task thread | `recent_tasks`, `recent_task`, `thread`, `thread_title`, `readonly_note`, `thread_eyebrow`, `clear_test_tasks`, `live_display`, `live_expand`, `live_overlay`, `local_tools`; related records: `task_record_count`, `related_records`, `related_record`, `related_remote`, `related_auto` |
| Operation records | `records_rail`, `records_page`, `records_row`, `records_loop` |
| AI access | `invite_access`, `ai_connect`, `ai_connect_copy`, `ai_connect_qr`, `ai_advanced` |
| Update | `update`, `update_current`, `update_previous`, `update_rollback` |
| Legacy desktop view | `overlay`, `overlay_close`, `overlay_open`, `desktop`, `ops`, `body`, `stage`, `dock`, `idle`, `follow`, `live_strip`, `run_tail`, `film_item` |

The 50 required keys are the `all` set (the 53 keys include `live_strip`, `run_tail`, `film_item`);
the 12 `home` keys are shell/home/rail/topbar/live_chip/
recent_tasks/readonly_note/live_display/live_expand/local_tools/clear_test_tasks/thread_eyebrow;
the 8 `access` keys are shell/settings/settings_tabs/invite_access/ai_connect/ai_connect_copy/
ai_connect_qr/ai_advanced; the 6 `update` keys are shell/settings/update/update_current/
update_previous/update_rollback. A marker change is a page change; a page change with no layout
change can keep the table and move only the version (as 2.2.21 did); 2.2.22 added the four records
markers (48/45), 2.2.23 added the eight workbench-linkage markers (56/53), and 2.2.24 removed the
four save-record markers and added `related_auto` (53/50).

**How verified (2.2.24).** Source CI `52928628350` (attempt 1, 5/5) success on `20893882`;
installer CI `52931947532` (attempt 1, both jobs) success; candidate-check `CANDIDATE_OK` (22
assets, 8 roles, signatures verified, pointer untouched); publish `505128897` (22 assets,
prerelease, `2026-12-31T09:04:42Z`); installer artifact verified 22 files byte-for-byte
(`ARTIFACT_VERIFIED ok=22`); mirror 22 files; pointer `57923077…` (605 B; previous `d99eb5d0…`);
`verify-release` 67 PASS / 0 FAIL; pre-publication `check-inputs.sh` 157 PASS (only
`docs-ci-run`/`probe-token` pending); hub switch to 2.2.24 `role: node`; group `Local` 3/3 at hub;
9VH/84T both `ROLLOUT_OK` (page 11,412,326 B, 53/53 markers); auto-record DSH proof PASS; D2
(AI-saved record → chip/count → delete → restore → delete → purge), Files live (248 / 1,172) and
live verify PASS; real-machine records/loops probe save/verify/cleanup PASS (rev 2, `use_count`
4, 6 loop reports; page-door purge; `remaining_probe_records=[]`); both rollback drills PASS
first attempt (84T stale read-back timestamp; 9VH roll-forward Setup cleanup `ok=false` while
the drill passed); R-3 15/15 (attempt 1 partial, attempt 2 complete); cleanup (9VH 11, 84T 12,
hub 6; `LeadCleanup224` self-unregistered; `preexisting=[]`; 84T real task `task-…-d1eda1-39`
interrupted by Setup and not cleared) and the probe-token revoke (`release-probe-224`, 17:30:52).
Page evidence: typecheck PASS; 225 files / 5168 passed + 2 expected fail; `gate:local` 10/10;
build; `build-web.sh --check`; `dist/index.html` 11,412,339 B (build 11,412.34 kB, gzip
7,416.53 kB; live 11,412,326 B); `scripts/check.sh --fast` PASS; targeted local Rust runs
`summrise-core --lib` 199 passed, `summrise-device --bin` 2512 passed, targeted records_loops 9 /
mcp::contract 3 / tests::contract 8 / tests::task 21 / tests::registry 12 / capabilities::task 1,
and the release tools 49 tests (full CI is the authority). The 2.2.24 docs pass followed. The
2.2.23 history: CI `52882379915` / `52885822125`, publish `504828509`, pointer `d99eb5d0…`,
225 files / 5187 passed / 2 expected fail, `dist/index.html` 11,438,816 B / live 11,438,803 B,
selected local Rust runs as recorded then. Historical 2.2.22/2.2.21/2.2.20 results are in their
evidence roots; they are not 2.2.24 results.

---

# 6. Capacity Estimation

Only limits that affect a design decision are listed. They are not performance targets: the
project has no established latency SLO, sustained-request target or long-run memory budget
(**not specified**), and the R-5 scale/cold/load row is waived. The numbers below are the enforced
caps/limits at the v2.2.24 snapshot, with why each matters.

## 6.1 Limits and why they matter

| Area | Limit / value | Where enforced | Why it matters for design |
|---|---|---|---|
| Page bundle | **~11.41 MB** single HTML (`dist/index.html`; build output 11,412.34 kB / gzip 7,416.53 kB; committed dist measured 11,412,339 B; 2.2.23 was 11,438.82 kB / 11,438,816 B) | Vite build; embedded via `include_str!` in `summrise-console-page`; served on loopback | One file, no Node runtime on the machine, loaded from the local origin. The size is why the page is local-only and why bundle freshness (`build-web.sh --check`) is a release gate. The small byte differences between build output, disk size and the served page are noted, not design-relevant. |
| Files listing page | **1000 entries per `files.list` call** | `MAX_LIST_ENTRIES = 1000`; schema offset min 0 | Bounds one tool answer and DOM page. A larger folder needs multiple calls (offset/`next_offset`); old callers without offset get a typed refusal. |
| Files page display bound | **5000 entries** | `MAX_LISTED_ENTRIES = 5000` in `FilesPage.tsx` | Bounds page calls/DOM. Past 5000 the page names the real count and points to terminal/subfolder; the device still pages any folder. |
| 84T large-folder case | Diagnosed: **1167 entries = 1129 files + 38 folders**; live 2.2.21 check: **1168 = 1129 files + 39 folders**; live 2.2.22 check: **1170 = 1131 files + 39 folders**; live 2.2.23 check: **1171 = 1132 files + 39 folders**; live 2.2.24 check: **1,172 = 1,133 files + 39 folders**, 2 pages (9VH 248) | Diagnosis in `2.2.21-local-tools/EVIDENCE.md`; live in `files-live-224.log` (`files-live-223.log`, `files-live-222.log` historical) | The release trigger. All are above 1000 and below 5000, so they require paging and fit the page bound. The small deltas are live-filesystem changes between runs (NOTES). |
| Files read/write | Default **64 KiB** page; explicit up to **1 MiB** (`OUTPUT_MAX_BYTES`); a file **>1 MiB** is refused (`MAX_FILE_BYTES`), not paged; base64 has the same 1 MiB cap | `device/core/src/capabilities/mod.rs`, `device/device/src/mcp.rs` | Keeps a single answer bounded; over-cap files must use another tool/divide the work (no paging past 1 MiB). The page cannot open/download an over-cap file by either encoding. |
| `runs.exec` output | Default **64 KiB**; explicit up to **1 MiB** local / **128 KiB** over `/mcp/all`; history preview **2,048 chars**; output past the page cap is **not retained** | `OUTPUT_CAP_*`, `runs` capability, `mcp/media.rs` | Prevents unbounded context/log storage. A cut answer has `next:null` and a redirect-to-file note; no re-run hint; history keeps metadata/previews only. |
| `/mcp/all` frame | **1 MiB** mesh frame; clamps **128 KiB** raw text / **640 KiB** base64 (480 KiB raw) / **96 KiB** raw terminal; `answer_too_large` if a target answer still serializes over 1 MiB | `MAX_FRAME_BYTES`; gateway clamping | Group answers must fit one frame; the target may have run the tool, so `may_have_run:true` and the redirect-to-file path are required. |
| MCP request body | **8 MiB** | MCP body cap; `413` oversized | Bounds one request; large files/images use blocks/caps, not a giant argument. |
| Screenshot / capture | Default **512 KiB PNG / 1280 px** longest side; `full` **8 MiB / 4096 px** on local `/mcp` only; `/mcp/all` refuses `full` before capture; decode guard **40,000,000 px** or **160,000,000 bytes** | `mcp/media.rs`; `png` 0.17 | Keeps images in model context bounded; the frame ceiling is why group doors refuse `full`; guards prevent allocation on a malicious header. |
| Observation | **8** connections process-wide, **4** per Task, **16** observed sessions; queue **32** (drop oldest + `observe.lagged`); **≤2 fps** coalescing; terminal **80 lines / 16 KiB**; Run tail **16 KiB**; browser frame **≤512 KiB** and **≤1920×1200** | `observe/`, `observe.ready` caps | Bounds server work and page rendering; read-only projection, no per-frame audit, no persistence. |
| `/events` | One SSE per page; **16** viewer tabs max; opening replay **newest 64 journal rows**; replay flag | `entry/stream.rs` (`MAX_VIEWERS_TOTAL`), `events_local.rs` | Bounds the live tail and page connections; deep history is via bounded reads/audit, not SSE. Page presence is derived from these connections. |
| Task list / detail | `GET /api/local/tasks`: default **20**, max **64**; Task detail call cards max **64**; `/events` groups | `TASKS_LIST_MAX`, `TASK_CALLS_MAX` | Bounds the page's snapshot; the page requests `limit=64`; older calls are in the Task/audit record. |
| Tasks | Live capacity **20**, per-holder **8**; ended retention **64**; **128** Sessions per Task; idle default **30 min** [5 min, 2 h]; reaper tick **5 min** | Task store/operator | Bounds live memory and browser pages; capacity eviction is explicit (`task.expired` reason `capacity`); idle expiry is last-resort, not interruption. |
| Operation records | Active **5,000 records / 64 MiB**; recycle bin **200 / 8 MiB** (oldest deleted evicted automatically); one record **≤16 KiB**; journal compacts at **2 × retained + 1 MiB**; compaction failure keeps the old file and retries | `device/core/src/capabilities/records.rs` constants; `capabilities/records/store.rs` | Bounds the device-local procedure memory and its append-only journal without manual cleanup; cap overflow is `records_full` (delete then retry), a failed compaction never loses a write. |
| Repro loops | **1 running loop per device**; iterations **1..=1000**; interval **0..=60,000 ms**; duration **1,000..=28,800,000 ms**; actions **1..=20** per record; `loops.jsonl` **newest 50 / 1 MiB**; failure preview **≤1 KiB** | `capabilities/loops`; `mcp/loop_runner.rs` | A loop must not monopolize the device or grow unbounded; concurrency is refused (`loop_limit`), reports stay bounded and never hold raw output, and a restart marks a running loop `interrupted`. |
| Approvals | **32** pending process-wide, **4** per holder, **4** per Task; **10 decisions/s**; recent ring **32**; wait `min(call deadline, 60 s)` (TTL floor **500 ms**); `ask_tools` **≤64**; read-only tools never ask | Approval queue/policy | Bounds parking and abuse; with no approval viewer, an Ask fails fast. Policy edits are CAS/revision; corrupt policy fails to more asking. |
| Access observations | Install **64** sessions, fleet **256** observed tokens, fleet active window **60 s**; no per-call `last_used` | `operator/access.rs` | Bounds the Access page's in-memory observations; active tokens are not individually tracked per call (Activity carries `credential_name` after 2.2.12). |
| Group size | Current canary **3/3**; product cap **16 members**, **16 live invites**, **64 tokens including tombstones**, snapshot **≤1 MiB**, **one group per machine** | Fence/state caps; hostless architecture | Bounds all-to-all sync/fanout and state size. 16-member fanout/cold/load was not run (R-5 waived); 3/3 is proven, 16 is a design envelope. |
| Group audit fanout | **5 s overall**, **1.5 s per peer**, **≤200 rows per peer per page**, merged page **200** | `GET /api/group/audit`; read RPC | Keeps Activity fast and bounded; results are partial/advisory and name unreachable peers. Local audit store **8 MiB** payload-cap (oldest pruned); group audit **8 MiB** per generation (one rotation). |
| Group mesh / deadlines | Mesh frame **1 MiB**; class deadlines: non-`tools/call` **30/35/25/20 s**, ordinary **60/65/55/50 s**, `runs.*` **630/640/625/620 s**; plugin timeout **120 s** | Gateway/target; mesh | The target must answer/cancel before the caller's limit; a gateway must not 502 while a tool keeps running. `runs.*` needs a 640 s client floor or async run. |
| Release bundle | **22 assets**, **8 roles**, **10 sidecars**; pointer **605 B**; **67** verify checks; page-marker table **53 keys / 50 required** | Release pipeline/verify | Per-role verification, rollback integrity and live page-marker checks. Selected 2.2.24 sizes: Setup **226,092,253 B** (~215.6 MiB), hub **65,307,208 B** (~62.3 MiB); 2.2.23 historical: Setup 224,939,552 B (~214.5 MiB), hub 65,341,280 B (~62.3 MiB), desktop zip 159,497,197 B, device 61,309,104 B; 2.2.22/2.2.21 sizes are historical. |
| 2.2.24 page markers | **53 keys / 50 required**; required subsets all **50**, home **12**, access **8**, update **6**; `related_auto` added and the four save-record markers `save_record`, `record_preset`, `record_saved`, `record_saved_open` removed; required workbench markers `task_record_count`, `related_records`, `related_record`, `related_remote`, `related_auto` | `tools/release/page-markers.json` (version 2.2.24) | A page change must refresh the table/bundle; live page checks assert the markers. The 2.2.23 rollback table is 56/53 and the 2.2.22 rollback table 48/45. The 42/39 text in the paused runbook/script header is stale. |
| 2.2.24 page bundle | Live page **11,412,326 B** with **53/53** required markers on 9VH and 84T; 9VH Files **248 entries** 1 page, 84T 1,172 entries 2 pages | `rollout.log`, `files-live-224.log` | Confirms the committed page (11,412,339 B) is the one served; page size is part of rollout observability. |
| 2.2.23 page bundle (historical) | Live page reported **11,438,803 B** and all 53 required markers (9VH and 84T); 9VH Files **247 entries** 1 page, 84T 1171 entries 2 pages | `rollout.log`, `rollout-84t.log`, `files-live-223.log` | 2.2.23 rollout evidence (historical). |

## 6.2 What these limits imply for design

- **No unbounded growth.** Every stream has a queue cap; every list has a page cap; every Task/
  Session/connection has a cap; a full queue/limit is an explicit error or a named drop
  (`observe.lagged`, `too_many_tasks`, `observe_limit`, `answer_too_large`), never silent growth.
- **The page is a bounded reader.** It uses `limit=64` and a 5000-entry Files display bound; deep
  history is in the audit/Task/call record, not the live page. The one SSE tail is 64 rows.
- **The 1 MiB frame is the group's hard constraint.** It drives the 128/640/96 KiB clamps, the
  no-`full` image rule on `/mcp/all`, the `answer_too_large` error and the "check Activity, redirect
  to a file, don't re-run blindly" guidance.
- **The 1 MiB file cap is a refusal, not a paging window.** Large files require a different
  approach; `files.read` cursor paging is only within ≤1 MiB.
- **Task capacity is a working set, not a database.** Live Tasks/Sessions/approvals are boot-scoped;
  ended Tasks are retained for 64; a restart loses live state and old ids become `task_unknown`.
- **Group scale is 16 by design, 3 in the canary.** The audit fanout and state caps are sized for
  that envelope; the 16-member real scale/load remains unproven (R-5 waived).
- **Release size is dominated by Windows artifacts** (2.2.24 Setup **226,092,253 B** / ~215.6 MiB;
  2.2.23 history: Setup 224,939,552 B / ~214.5 MiB, 84T Setup download ~30.5 s, 9VH ~7.9 s), not
  the 605-byte pointer. The pointer/mirror/SHA256SUMS/sidecar chain keeps verification cheap; the
  rollout's download/Setup time is the dominant operational cost.

## 6.3 Numbers explicitly not established

The following are **not specified** in the repository/docs at this snapshot; do not derive targets
from the caps or invent them: a sustained requests/second target; a p95/p99 latency SLO; a maximum
number of concurrent AI clients (the install/fleet observation caps are not a client-count SLO);
long-run memory/disk growth beyond the caps; a 16-member-group live fanout measurement; a
token/session throughput budget; a 162-style design figure (no such limit exists in the current
docs). The only proven group size is the 3-machine `Local` canary. Capacity claims should cite the
cap/limit above and the evidence, not an inferred service-level target.

---

## Open gaps / known limits

### Acceptance, evidence and release status

- **Acceptance remains accepted canary, PARTIAL / WAIVED** (signed 2026-12-20): not a full
  `R-1`..`R-6` PASS. The signed `R-3` row is **NOT RUN**; 2.2.18–2.2.24 reruns are recorded
  separately, and the 2.2.24 feature change is not a new sign-off. `R-1` visual/serial,
  `R-5` scale/cold/load, `S5.2` pilot and `B4` external pilot remain
  waived/pending. R-6 is recorded **SIGNED with waivers** in the 2026-12-20 report; the independent
  visual/a11y audit and R-1 visual/serial are not a full PASS. E2b public trust, E1 landing deploy,
  E3 macOS and E4 cadence remain **OWNER** items and are not claimed done.
- **2.2.24 release status at the snapshot:** publication (`505128897`, 22 assets, prerelease,
  published `2026-12-31T09:04:42Z`), mirror, pointer `57923077…` (605 B; previous `d99eb5d0…`),
  verify-release 67/0, hub switch (2.2.24 `role: node`, 3/3, oracle `49684` → `45162`), 9VH/84T
  rollout (`ROLLOUT_OK`, previous 2.2.23; page 11,412,326 B, 53/53 markers; data 908/302,499,408 B
  and 2,593/4,188,044,123 B), auto-record DSH proof PASS (`AUTO_RECORD_RUN PASS`), D2 PASS
  (AI-saved record → chip/count → delete → restore → delete → purge with zero residue; manual
  write controls absent; 9VH 57.54 s / 196 calls, 84T 69.64 s / 179 calls), Files live PASS (9VH
  248; 84T 1,172, 2 pages), live verify PASS (the A1 pause-refusal loop hit the refused-call rate
  limiter on both devices and both recovered), real-machine records/loops probe (save/verify/
  cleanup PASS; rev 2, `use_count` 4, 6 loop reports per device; page-door purge;
  `remaining_probe_records=[]`), both rollback/roll-forward drills PASS first attempt, R-3 PASS
  15/15 (attempt 1 partial → attempt 2 complete), cleanup (9VH 11, 84T 12, hub 6; `LeadCleanup224`
  self-unregistered; `preexisting=[]`; no real task cleared; 84T real task `task-…-d1eda1-39`
  interrupted by the Setup restart and not cleared) and the probe-token revoke are recorded in
  `/home/zss/lf-evidence/2.2.24-release/EVIDENCE.md`. The 2.2.24 docs pass followed; the
  docs-closeout commit/CI is recorded in `EVIDENCE.md` (no hash claim here). No 2.2.24 result
  converts the signed acceptance. The 2.2.23 status (publish `504828509`, pointer `d99eb5d0…`,
  84T retry drill, cleanup cycles 1–2 with the preexisting real task preserved, 5 loop reports)
  and the 2.2.22 and earlier results are historical in their evidence roots.
- **Disclosed non-probe impact (84T, 2.2.24):** the Setup restart during rollout interrupted a
  real operator task `task-fe209fc2c119e368-d1eda1-39` (client DSH; started 16:49:50; present in
  the rollout preflight `windows/84t-before-224.json`, not the earlier 17:03 capture; title
  `同步 Summrise 两页大图版（16 页）与 P10/P11/P13 层级调整到 F:\述职报告`). It is not a probe, was
  not cleared by cleanup (it had aged out of the retained list by then), and is **not** claimed
  to have been preserved running. The rollout itself resumed and verified normally.
- **R-3 fanout residual (2.2.24):** attempt 1 was partial — 84T's target rows were missing at the
  1.5 s per-peer budget, so attempt 1 was not treated as PASS; evidence tooling retried the window
  read (bounded, 2 s apart) and attempt 2 was complete (`partial=false`, `unreachable=[]`,
  `rows=21 r3=20 task_rows=19 target=19 probe=0 gaps=0`), passing **15/15** checks on the standard
  `/api/group/audit` fanout with no `--extra-raw` merge needed. The 14 attribution checks plus
  `group_window_complete` are all PASS in `R-3-20261231/audit.json` and `r3-run.log`. It is an
  attribution rerun, not a new sign-off. Product fanout budget stays 1.5 s/peer, 5 s overall,
  advisory. The 2.2.23 run (`rows=23 r3=22 task_rows=21 target=21 probe=0 gaps=0`, 15/15, attempt
  1 partial then attempt 2 complete), the 2.2.22 target-authoritative merge (14/14) and 2.2.21
  partial are historical.
- **Docs lag closed:** the 2.2.24 docs pass updated the living docs to 2.2.24 (operation records
  AI-only: no page create/edit/save path, AI saves through `records.save`/`task.end({record})`,
  automatic save explicit in the MCP contract; page work-transaction 37 → 35; 53/50 markers; the
  two designed page renders embedded in §3.13; docs gates logged at `docs-gates-224.log`). The
  2.2.23 closeout updated the previous blocks (workbench linkage, 24 → 37, cleanup `--task-name`/
  stale sweep, 56/53 markers). Earlier closeouts rewrote `docs/PRODUCT.md` and
  `docs/ARCHITECTURE.md`, aligned the R-6 wording with the signed report, and removed the old
  design/history/operations/pilot docs (git history keeps them). The old MCP/UI contract-home
  paragraphs are only in git history and are not current.
- **Stale page copy:** the Advanced tool-catalogue copy now uses the registry constants and says
  **49 core + 19 full = 68 advertised** (fixed in 2.2.23); the default-ask wording was fixed in
  2.2.22 and the runtime `ask_tools` default is empty. The **landing page hero preview** still
  shows the 2.2.14 workbench capture — a page-truth/presentation debt, not a behavior change.
- **84T root count delta:** the diagnosis recorded 1167 (1129 files + 38 folders); 2.2.21 observed
  1168 (1129 files + 39 folders); 2.2.22 observed 1170 (1131 files + 39 folders); 2.2.23 observed
  1171 (1132 files + 39 folders); 2.2.24 observed 1,172 (1,133 files + 39 folders). All page
  correctly; the small changes are live-filesystem changes between runs (NOTES).
- **Page bundle byte variance:** 2.2.24 committed dist 11,412,339 B (build output 11,412.34 kB,
  gzip 7,416.53 kB), live page 11,412,326 B; 2.2.23 was 11,438.82 kB / 11,438,816 B with a live
  page of 11,438,803 B. Minor, noted; not design-relevant.
- **Workbench freshness limit:** the task thread does not poll or subscribe to records. After a
  records-page delete/purge it can show a cached chip/count until the selection changes, Retry is
  used or the page reloads; the record itself is deleted. The page never polls for records and,
  since 2.2.24, there is no save step to refresh them. A remote selection fetches nothing.
- **Rollback reliability follow-up (2.2.24):** both devices rolled back and forward on the first
  attempt; the rollback POST still returned a transport error on both (`0x80072EFE` / `0x80072EE2`)
  and success rests on observed health/install/page transitions. 84T's read-back result carried a
  stale timestamp (`2026-12-31T03:36:00Z`), and the drill JSON `wait_2_2_22`/`wait_2_2_23` keys
  are misleadingly named (they record the waits for 2.2.23 and 2.2.24). 9VH's roll-forward Setup
  cleanup returned `ok=false` (`task_removed=true`, `setup_removed=null`, `runs.exec` exit 4 in
  68 ms) while the drill passed; 84T's cleanup was `ok=true`; the downloaded Setup temp file may
  remain on 9VH. The 2.2.23 history (84T's on-start update check re-applying the pointer release
  and a locked `record.db-shm` returning `502 rollback_failed`, handled by retry) remains an
  operational reliability note, not a 2.2.23 regression; the page treats version-confirmed as the
  outcome.
- **Pointer advance / auto-update overlap:** the pointer advance let each device's scheduled update
  check apply 2.2.24 in the same window (`update.applied`; the panel state labels the check
  `trigger="schedule"`, the event itself carries no trigger), overlapping the rollout's Setup
  attempt 1; both devices still verified 2.2.24 after attempt 1 with F3, keys/ACL/data/desktop
  intact.
- **A1 pause-refusal rate limiter:** the live-verify A1 pause-refusal loop made repeated refused
  `runs.exec` calls on both 9VH and 84T; the refused-call rate limiter answered `rate_limited`
  (9VH 24 lines, up to ~49.8 s; 84T 23 lines, up to ~49.3 s). After the window each loop succeeded
  and A1 passed on both devices; this is a verifier-retry artifact, not a product failure.
- **Probe loop residue:** the 2.2.24 real-machine probe left 6 bounded benign loop reports per
  device in `loops.jsonl` (5 earlier + 1 from 2.2.24; persisted across rollback/restart); there is
  no loop-delete API. No probe records or probe tasks remain. The probe token is revoked.
- **Cleanup self-unregister (2.2.24):** `release-cleanup --task-name NAME` unregisters its own
  task and sweeps stale `LeadCleanup*` registrations; `LeadCleanup224` unregistered itself with no
  POST-first fallback and left `stale_unregistered=[]`/`stale_remaining=[]`. Cleanup cleared only
  ended probe-marked tasks (9VH 11, 84T 12 including the R-3 DSH task by its title marker, hub 6
  `ecc5eb-1..6`); `preexisting=[]` on both, `tasks_after total=0`, `leaked=[]`. Retained real
  tasks had aged out of the boot-scoped list (84T's `task-…-d1eda1-39` was interrupted by the
  Setup restart and not cleared); the 84T delivery tasks show in retained logs as `-34` (pre-logo)
  and `-36` (corrected), with `-33` aborted only in working notes. The 2.2.23 cycle 1–2 history
  preserved a still-retained real operator task (`-d1eda1-12`, `leaked=[]`); the 2.2.22
  `LeadCleanup216` caveat is historical.
- **Legacy `handed_over` display:** honest display is fixed for legacy records, but a real legacy
  `handed_over` record still needs a real legacy/debug path to appear (not exercised).
- **Probe coverage boundary (2.2.24):** D2 exercised the AI-saved path through the UI — the
  auto-record DSH task's record shown as task-row count + chip → `#records/<id>` → delete →
  recycle bin → restore → delete → permanent purge, zero residue, workbench chip/count gone after
  purge — plus the quiet auto-save note and the remote no-fetch path; manual write controls were
  absent. The real-machine probe exercises AI-door `records.save`/`update`/`get`/`search`,
  `loops.start` and the page-door `records.manage` purge (`records_probe_224.py`); loops are
  started only via the AI door (the page never starts a loop). The 2.2.23 D2 fresh-page UI save
  path is removed in 2.2.24 and is historical.
### Product / page limits

- **No page task controls by design:** no pause/resume, approve/reject, takeover/handback, end,
  cancel or retry; `approval_ui=0`; an Ask fails fast `approval_unavailable`; no CUA. Break-glass is
  the tray/menu, `scripts/operator-stop` and the local operator API. The current page has no
  approval-policy editor; the supported configuration is `ask_tools` empty. Any approval UI is
  parked.
- **No chat, user prompt, agent planning or model selection.** The thread is an action record, not
  a conversation; the original user question is not recorded/displayed.
- **Legacy components remain** (DWorkbench, DDesktopOps, DDesktopStage, DAccess, DFleet,
  LocalGroup*, the hub-entry/old-mode code, and the `check-no-console` allowlist exemptions). They
  are retained for compatibility/rollback/legacy viewers. `DAccess` has no production reference in
  the served local page; it keeps the old approval-policy editor for legacy viewers, so its
  `DEFAULT_ASK_TOOLS` list is an editor convenience, not a current default-policy claim. The
  retirement gates are recorded in the 2026-12-28 legacy-retirement record (git
  history); it is not a current-tree document.
- **Page bound:** folders over 5000 entries are not fully listed by the page; the terminal/subfolder
  is the route. Files >1 MiB cannot be opened/downloaded by the page (or `files.read`); no delete/
  rename tools.
- **Visual/a11y:** R-1 visual/serial and the independent a11y audit are waived/limited; token
  contrast/layout gates pass but are not an independent sign-off. `R-5` scale is waived.
- **Accessibility/remote:** remote machine pages are read-only notices; no remote control. Narrow
  390px checks cover the existing layouts; no phone-specific workflow/vertical is added.

### Trust, security and group limits

- **E2a only, no public trust:** internal root installed only on managed devices; ordinary machines
  may show an unknown publisher; SmartScreen may warn. E2b is an OWNER decision. No public trust
  claim; no "signed" without the qualifier.
- **Plugin trust:** unsandboxed trusted code, operator-only install/remove/restart; no registry/
  signature/marketplace; a plugin can do anything the device user (SYSTEM when the service is
  SYSTEM) can. The page warns. Future signed manifest/helper/per-plugin attribution is a design
  direction, not built.
- **Browser isolation:** fresh profile per launch; no per-site allowlist/proxy/egress firewall;
  downloads/uploads/files share the device user; `SUMMRISE_CHROME_NO_SANDBOX` weakens renderer
  sandbox; profile isolation is not a multi-tenant boundary. The OS account is the trust boundary.
- **Group transport:** S5.8 self-hostable/configurable transport **not met**; accepted topology
  (vm2 broker 8443 / relay 8444, oracle STUN) is a residual. No HA for offline target/admin quorum;
  no lost-key recovery beyond the anchor. Admin conflict pauses changes until anchor recovery.
  A partitioned member may accept a stale credential until merge; no linearizable revocation.
- **Activity:** direct-MCP call rows only; partial/advisory; not tamper-evident; group/admin/token-
  lifecycle events are not in the feed; `群组`/`接入` buckets may be empty; rolling-upgrade old
  peers may look partial. Local-only rows never leave.
- **No remote break-glass, per-call grep/approval, plugin sandbox, egress policy, marketplace,
  federation, task handoff, portable receipts, etc.** — all parked (see §1.6 COULD). No formal
  security review/penetration test; B4 external pilot open.

### Protocol / data / lifecycle limits

- **Live state is boot-scoped:** Tasks/Sessions/pending approvals/handover vanish on restart; only
  audit/journal are durable. `/mcp/all` has no connection to observe between calls and makes no
  false `AI 已断开` claim; `last_activity_ms` + idle + operator end cover it. An interrupted call may
  have run; no automatic retry; check Activity/Task calls before retrying.
- **Idle expiry is last-resort:** 30 min default, 5 min–2 h optional; paused/handed-over excluded;
  capacity eviction can also expire a Task. A real work Task can expire if left idle (observed with
  the unrelated `work.saisi.online` Task in the 2.2.20 drill; it was not cleared).
- **Install-token holder visibility:** one install token shared by concurrent local clients shares
  `task.list`/`task.status` visibility; use one install token per client or a fleet token.
- **Token snapshots:** old tokens keep their signed tool list; new tools need a re-mint. Old tokens
  may show `missing_tools`/`extra_tools`/stale warnings. `last_used` is not tracked per call.
  A moved bearer creates a new holder and loses Sessions.
- **Policy changes revoke fleet/QR tokens:** intentional, but disruptive; re-onboard. A member
  cannot mint; the page tells them to ask an admin or use manual setup. DSH does not yet consume
  `summrise://connect`/QR; text copy is the primary path.
- **No old-client compatibility:** `txn` never advertised/shown; no aliases into Tasks;
  `approval_required`/`-32002` legacy-only; page bridges are exempt from AI contract and never
  auto-tasked.
- **Hostless migration:** one-way; backup old store, build genesis from a signed bundle, retire old
  authority; 2.2.0 host role/control store are rollback/history only and never hostless authority.
- **Phase 3 no-PowerShell residuals** remain (interactive uninstall dialogs, service rollback on a
  real desktop, installer CI PowerShell steps, etc.). macOS is a non-blocking provisional smoke,
  not a supported target; E3 open.
- **Docs and page-truth debt (remaining):** the 2.2.24 docs pass resolved the 2.2.23 docs lag
  (living docs at 2.2.24 with the AI-only operation-record contract, the 35-tool page
  work-transaction list, 53/50 page markers, the two designed page renders in §3.13 and the docs
  gates log `docs-gates-224.log`; the old doc tree was removed earlier and stale
  PRODUCT/ARCHITECTURE/R-6 text corrected). Remaining page-truth debt: the landing hero preview
  still shows the 2.2.14 workbench capture; the `DMachinePages.tsx` "core 38" count copy was fixed
  in 2.2.23; R-6 waivers and the open OWNER items remain.

## How to verify / evidence map

**Guiding rule:** an old pass is not current proof; use the 2.2.24 snapshot evidence for 2.2.24
claims, and label 2.2.23/2.2.22/2.2.21/2.2.20 results as historical. No secret/token is printed by
these checks; do not copy protected evidence files.

| What to verify | Command / artifact | What it proves |
|---|---|---|
| Rust local checks | `scripts/check.sh --fast` (2.2.24: PASS; `2.2.24-release/check-fast.log`); targeted local Rust runs: `summrise-core --lib` 199 passed, `summrise-device --bin` 2512 passed, targeted records_loops 9 / `mcp::contract` 3 / `tests::contract` 8 / `tests::task` 21 / `tests::registry` 12 / `capabilities::task` 1; `tools/release` 49 tests OK; full CI is the authority (`52928628350`, 5/5) | Portable gates and Rust tests; earlier replays (2.2.23, 2.2.22, 2.2.21) are historical. |
| Format / lint / Windows compile | `cargo fmt --all -- --check`; workspace clippy `-D warnings`; `cargo xwin check --workspace --target x86_64-pc-windows-msvc` | Format/lint and Linux-side compile check (not Windows execution). |
| Page typecheck / tests | `cd device/console-page/web && npm run typecheck && TZ=UTC npm test` (2.2.24: **225 files, 5168 passed, 2 expected fail**; 2.2.23: 225 files / 5187 passed historical) | jsdom page behavior, including records read/cleanup/loop, paging/error/replay/reconcile/quiet-thread and the AI-only workbench tests. |
| Page build freshness | `npm run build`; `scripts/build-web.sh --check` (2.2.24 exit 0; `dist/index.html` 11,412,339 B; 11,412.34 kB / gzip 7,416.53 kB; live page 11,412,326 B) | The committed bundle is fresh and matches the source/logic. |
| Real-browser page gate | `cd device/console-page/web && npm run gate:local -- --evidence <dir>` (**10/10 legs**: local, home, states, layout, access, update, devices, records, workbench, en) | Local-origin browser behavior at 1600/980/760/390, drawer Files paging, records read/cleanup and loop Stop (no page create/edit/save), workbench chip/quiet-note/remote-no-fetch, live card, legacy overlay, etc. |
| Page markers | `tools/release/page-markers.json` (version 2.2.24); `reconcile-page-markers.py`; live `page 200` with **50/50** markers required, **53** keys | Page hooks/layout are present in the committed/served page; the live check asserts them; the 2.2.23 rollback table is 56/53 and the 2.2.22 rollback table is 48/45. |
| Static gates | `node scripts/check-no-console.mjs`, `check-hostless-copy.mjs`, `check-brand-assets.mjs`, `doc-gate-map.mjs`, `python3 scripts/check-monolith-ratchet.py`, `scripts/check-e2a-signing.mjs`, their node tests | No retired console/login/token-cookie paths; hostless copy; brand; doc/gate map; repo size ratchet; E2a root/workflow wiring. |
| Docs gates | `node scripts/doc-gate-map.mjs`, `node scripts/check-hostless-copy.mjs`, `node scripts/check-architecture.mjs`, `node scripts/check-brand-assets.mjs`, `node --test scripts/check-hostless-copy.test.mjs`, `git diff --check`; 2.2.24 log at `2.2.24-release/docs-gates-224.log` | Every inline path exists, presented gates are wired, hostless copy is clean, architecture constraints hold, assets are consistent, and the diff has no whitespace errors. |
| Source CI | 2.2.24 run `52928628350` (attempt 1, 5/5 jobs) on `20893882` — all success (landing, device, console web, desktop electron, Windows lifecycle) | The authoritative full test suites; installer authority. |
| Installer CI | 2.2.24 run `52931947532` (attempt 1, both jobs) success on `20893882` — Linux hub/broker/relay and Windows installer; E2a sign/verify | 22-asset draft; E2a chain. |
| Candidate / release verification | `candidate-check` (`CANDIDATE_OK 22 assets (8 roles; signatures verified); pointer untouched`), `verify-release` (**67 PASS / 0 FAIL, VERDICT=PASS**), `artifact-verified.json` (`ok=22`, release `505128897`), pre-publication `check-inputs` **157 PASS** (only `docs-ci-run`/`probe-token` pending), `verify-manifest-2.2.24.json`/tag peeled `20893882` | Asset set/roles/sidecars/signatures, pointer untouched, then mirror/pointer/rollback/git-tag verification. |
| Hub / group | `hub-switch.log`, `hub-health-after.json`, `hub-fleet-after.json`, `hub-status-after.json`; live verify hub checks; `70-group-host-2.2.24.conf`; staged binary `b4cb1ffb…` sha256 (65,307,208 B) | Hub on 2.2.24 `role: node`; group `Local` 3/3; policy `member_page_destructive=false`; oracle target `45162` (from `49684`); backup `/var/backups/summrise-pre-2.2.24-20261231T090508Z`. |
| Rollout | `rollout.log`, `windows/{9vh,84t}-before-224.json`, `windows/{9vh,84t}-final-224.json` (`ROLLOUT_OK` 9VH and 84T), page 200/53 required markers on both (11,412,326 B) | Both devices on 2.2.24, previous 2.2.23; F3 4→0; data/ACL/keys preserved; E2a verified; desktop 5; page update check applied 2.2.24 overlapping the Setup attempt 1 (panel `trigger="schedule"`); disclosed: 84T real task `task-…-d1eda1-39` interrupted by the Setup restart (in preflight, not the 17:03 capture). |
| Auto-record DSH proof | `auto-record.log`, `auto-record-state.json`, `auto-record/`: `AUTO_RECORD_RUN PASS`; prompt never mentions records/档案/save; 9VH task `-06e15b-2` → rec `-06e15b-8`; 84T task `-a6e481-2` → rec `-a6e481-8`; `source_call=task.end.record`, `linked=True` | The AI saves a record autonomously before `task.end` and the record links to the task. |
| D2 browser check | `d2-browser-224.log` + `device-browser-224/`: 9VH 57.54 s / 196 calls; 84T 69.64 s / 179 calls; PASS | Product-browser drive of the live 2.2.24 page: three rails, task-row count/chips, AI-saved record → chip/count → delete → restore → delete → purge with zero residue, no manual write controls, quiet auto-save note, remote no records/loops fetch, no overflow; screenshots under `device-browser-224/{9vh,84t}/`. |
| Files live proof | `files-live-224.log`: 9VH total 248, 1 page; 84T **total 1,172, 2 pages**, Files tab rows=1172, no alert; shared root typed missing refusal | Files paging works live on 2.2.24 (84T 1,133 files + 39 folders). |
| Live verify | `live-verify.log`, `live-verification-224.json`: **LIVE_VERIFY PASS**; hub hard contract/A1/A2/A3/diagnostics, 9VH/84T state+page+C2+CP936+A4, live follow, D2 PASS, group 3/3, policy false; A1 pause-refusal loop hit the refused-call rate limiter on both 9VH and 84T and both recovered | End-to-end live checks; see the log for exact subchecks. |
| Records / loops probe | `records-probe-save.log`, `records-probe-verify.log`, `records-probe-cleanup.log`, `records-probe-224-state.json` | Save (AI `records.save` auto-linked; `records.update` rev 2; benign 1-iteration loop state ok) → verify after rollback/restart (rev 2, `task_id` matches, `use_count=4`, `last_loop_state=ok`, `loops_count=6`) → delete→restore→delete→page-door `records.manage` purge (`remaining_probe_records=[]`, get after purge not ok); 6 bounded loop reports per device remain. |
| Rollback drill | `device-rollback-224.log`, `rollback/`: **9VH and 84T `DEVICE_ROLLBACK_DRILL PASS`** first attempt. 9VH `0x80072EFE`, wall 9.2 s, `rollback_seconds=11.9`, wait 10.0 s → 2.2.23 17:22:35; roll-forward wait 45.9 s, `rollforward_seconds=53.4` → 2.2.24 17:23:22; Setup cleanup `ok=false` (`task_removed=true`, `setup_removed=null`, `runs.exec` exit 4 in 68 ms). 84T `0x80072EE2`, wall 10.3 s, `rollback_seconds=80.3`, wait 75.7 s → 2.2.23 17:24:51; roll-forward wait 125.1 s, `rollforward_seconds=144.1` → 2.2.24 17:27:00; cleanup `ok=true`. Post-rollback page 11,438,803 B / 56/53; post-roll-forward 11,412,326 B / 53/53. 84T stale read-back timestamp; drill JSON `wait_2_2_22`/`wait_2_2_23` keys misleadingly named. | Verified previous-version handoff, data/ACL/keys preserved, E2a, page markers, roll-forward; the 2.2.23 retry drill is historical. |
| R-3 attribution | `R-3-20261231/audit.json`, `audit-attempts.json`, `r3-run.log`, `EVIDENCE.md` | DSH exit 0, title `R-3 2026-12-31 real DSH attribution probe (2.2.24)`, task `task-fe209fc2c119e368-dec587-7` on 84T, 17:27:35–17:28:53 (78.5 s); attempt 1 partial (84T timeout), attempt 2 complete (`partial=false`, `unreachable=[]`); `rows=21 r3=20 task_rows=19 target=19 probe=0 gaps=0`; 15/15 checks PASS (14 attribution + `group_window_complete`); 2026-12-20 R-3 NOT RUN unchanged. |
| Cleanup / revoke | `cleanup.log`, `investigate/result-9vh`, `investigate/result-84t`, `hub-clear-tests.json`, `probe-mint.log`, `probe-revoke.log`, `probe-status-after-revoke.log` | 9VH 11 / 84T 12 / hub 6 probe-marked tasks; `LeadCleanup224`, `unregistered=true`, `stale_unregistered=[]`, `stale_remaining=[]`, `leaked=[]`, `preexisting=[]`, `kept_running=0`, `tasks_after total=0`; no real task in any cleared list; 84T real task `task-…-d1eda1-39` interrupted by Setup and not cleared; delivery logs show `-34`/`-36` (`-33` only in notes). Probe token `release-probe-224` minted 17:03, revoked 17:30:52 (HTTP 200, api `revoked=True`); receiver stopped (port 18999 closed); no MCP target call after cleanup. |
| Acceptance | `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`; `/home/zss/lf-evidence/2.2.24-release/EVIDENCE.md`; 2.2.24 docs pass executed (this document and the living docs) | Signed canary verdict, waivers and R-3 status; 2.2.24 live evidence (rollout, auto-record proof, Files, D2 AI-saved-record path, live verify, records/loops probe, rollback drills, R-3 partial → complete, cleanup/revoke); later reruns do not convert the signed row or create a new sign-off. |
| Fix / feature evidence | `/home/zss/lf-evidence/2.2.24-release/` (`auto-record/`, `d2-browser-224/`, `files-live-224/`, `device-rollback-224.log`, `live-verify.log`, `R-3-20261231/`, `render/pages/`); 2.2.23 and earlier roots are historical | The 2.2.24 feature set (operation records AI-only, 37 → 35 page work-transaction tools, 53/50 markers, two embedded design renders), tests, build freshness, gates, real-browser fixtures and screenshots. |
| Release evidence | `/home/zss/lf-evidence/2.2.24-release/EVIDENCE.md` and the root's logs/JSON (`source/CI`, artifact, candidate, publish, verify, hub, rollout, auto-record, Files, D2, live, records probe, rollback, `R-3-20261231/`, cleanup, probe-revoke; `PREP.md`, `PLAN.md`, `DESIGN.md`, `RELEASE-RUNBOOK-2.2.24.md`, `release-body-2.2.24.md`, `docs-gates-224.log`) | Complete release record (2026-12-31 +08); the docs pass commit/CI is recorded in `EVIDENCE.md` (no hash claim here). |
| Document index | `docs/README.md`, `AGENTS.md`, `docs/RELEASE.md`, `docs/MASTER-DESIGN.md` (the 12-file living set) | The living doc index and the single design entry; the 2.2.24 current block is in the living docs; the 2.2.23 block is in git history. |

**Commands that must not be treated as current proof:** the retired `gate:browser`/`gate:device`/
`gate:destructive` scripts and old five-surface screenshots; the public console/hub-entry/login
paths; 2.2.14/2.2.15-only gates as if current; `rollout221.py`'s stale 42/39 header; 2.2.23's
56/53 marker table, 37-tool page list or page save path; 2.2.22's 48/45 marker table or 9-leg
`gate:local`; drafts in the evidence root before their finalize step PASSes. The in-repo browser
gates are now `gate:local` (fixture) with optional `--device-bin <summrise-device>` (real device)
and the live D2 check.

## Doc consolidation (operator decision, 2026-12-30)

**Decision.** The old scattered docs are **deleted from the current tree**; git history preserves
them. The living documentation set is exactly **12 files**: `README.md`, `AGENTS.md`,
`docs/README.md`, `docs/MASTER-DESIGN.md` (this file), `docs/PRODUCT.md`, `docs/ARCHITECTURE.md`,
`docs/RELEASE.md`, `docs/OPERATIONS.md`, `docs/CONNECT-MCP.md`, `docs/QUICKSTART.md`,
`docs/PROTOCOL-REFERENCE.md` and `docs/PLUGINS.md`. Everything under `docs/design/`,
`docs/history/`, `docs/operations/`, plus `docs/MAINTENANCE.md`, `docs/mcp-endpoint.md` and
`docs/PILOT.md` is removed from the current tree. External evidence
(`/home/zss/lf-evidence/...`, `/mnt/build/...`) stays and is referenced by path.

**Role of each living document.** `docs/MASTER-DESIGN.md` is the single design entry and the place
for requirements, entities, API summary, C4-style HLD, deep dives and capacity. `README.md` is the
product front page; `AGENTS.md` carries working rules and current-state pointers; `docs/README.md`
is the index of the 12-file set; `docs/PRODUCT.md` owns the product statement, model, page shape
and design rules; `docs/ARCHITECTURE.md` owns the engineering map; `docs/RELEASE.md` is release
truth and the acceptance boundary; `docs/OPERATIONS.md` is the build/run/release/rollback runbook;
`docs/CONNECT-MCP.md` is the client contract and setup guide; `docs/QUICKSTART.md`,
`docs/PROTOCOL-REFERENCE.md` and `docs/PLUGINS.md` cover quick start, wire shapes and plugins.

**What the master absorbs from the removed records.** Current facts from the deleted design and
status records now live here: page shape/UX and proof rules (§4.3, §5.1); one-task/one-thread and
the AI hard contract (§3.2–3.3, §4.7, §5.1–5.2); MCP/tool/observation/approval contracts (§3,
§5.2–5.4); hostless group, fence and audit fanout (§4.5, §5.5); E2a trust, release and rollback
(§4.6, §5.6–5.7); parked ideas and non-goals (§1.6). Historical rationale and acceptance detail
that is not current contract remains available in **git history** and in the external evidence
roots; it is not a current-tree document.

**Docs closeout — executed in the 2.2.21 docs closeout (2026-12-30).**

1. This master is at `docs/MASTER-DESIGN.md` and is linked from `docs/README.md`, `AGENTS.md` and
   `README.md` as the single design entry, with `PRODUCT.md`/`ARCHITECTURE.md`/`RELEASE.md`/
   `OPERATIONS.md`/`CONNECT-MCP.md`/`QUICKSTART.md`/`PROTOCOL-REFERENCE.md`/`PLUGINS.md` as the
   other living references.
2. The old doc tree listed above was removed (git history keeps it); `docs/README.md` lists only
   the 12 living files, and no living doc links to a removed path.
3. The 2.2.21 current block is in `docs/RELEASE.md`, `AGENTS.md`, `README.md`, `docs/PRODUCT.md`,
   `docs/ARCHITECTURE.md`, `docs/README.md` and `docs/CONNECT-MCP.md`; one current block per
   living doc (superseded blocks stay in git history, not in a `docs/history/` folder).
4. Stale body text fixed: `PRODUCT.md` and `ARCHITECTURE.md` were rewritten for the current page
   and hostless group (2.2.21 closeout), and the R-6 wording in `PRODUCT.md`/`AGENTS.md` follows
   the signed report. The old `DMachinePages.tsx` default-ask footnote was fixed in the 2.2.22
   page-audit fixes; its "core 38" count copy was fixed in the 2.2.23 page-truth change, and
   the landing hero preview remains the page-copy debt listed under Open gaps.
5. The 2.2.21 release `EVIDENCE.md` (191 lines) records the rollout, Files, D2, live verify,
   rollback, R-3 (both standard fanout and target-authoritative merge), cleanup and probe-token
   revoke results, plus the docs commit/CI. No separate acceptance-addendum file was created: the
   signed 2026-12-20 report
   (`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`) remains the acceptance
   boundary and the 2.2.21 release evidence root is the live evidence.
6. `docs/RELEASE.md` remains release truth and the signed 2026-12-20 report remains the signed
   boundary; the master is a design snapshot, not a replacement for either. When 2.2.24+ changes
   the design, update the master with the same release-dated section and keep one current block
   per living doc.

**2.2.22 docs closeout (2026-12-31).** The living docs were updated to the 2.2.22 current block:
`docs/RELEASE.md` (one current block; the 2.2.21 block stays in git history), `README.md`,
`AGENTS.md`, `docs/PRODUCT.md`, `docs/ARCHITECTURE.md`, `docs/MASTER-DESIGN.md`,
`docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md` and `docs/QUICKSTART.md`. The
2.2.22 facts recorded are operation records and repro loops, the third rail **操作档案**, the
49/19/8 tool split (76 registry), 48/45 page markers (2.2.21 rollback table 44/41), the 24
page-audit truthfulness/Files/legacy fixes, hub/9VH/84T on 2.2.22, rollback target 2.2.21, the
real-machine probe and rollback drills, the R-3 target-authoritative rerun, cleanup/revoke and
the known limits (optional workbench linkage not mounted, `LeadCleanup222` registration caveat,
4 bounded probe loop reports per device, `handed_over` legacy path, R-3 fanout advisory, E2a
internal trust only, no full visual/a11y PASS). The 12-file living set is unchanged and no living
doc links to a removed path. The local gates `node scripts/doc-gate-map.mjs`,
`node scripts/check-hostless-copy.mjs`, `node scripts/check-architecture.mjs` and
`git diff --check` were run; logs are under
`/home/zss/lf-evidence/2.2.22-release/docs-closeout/`. The 2.2.22 `EVIDENCE.md` records the docs
closeout commit/CI; at closeout time that commit/CI was pending and no hash is invented here.

**2.2.23 docs closeout (2026-12-31).** The living docs were updated to the 2.2.23 current block:
`docs/RELEASE.md` (one current block; the 2.2.22 block stays in git history), `README.md`,
`AGENTS.md`, `docs/PRODUCT.md`, `docs/ARCHITECTURE.md`, `docs/MASTER-DESIGN.md`,
`docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md` and `docs/QUICKSTART.md`. The
2.2.23 facts recorded are workbench operation-record linkage (task-row counts, chips, save modal,
operator-only `records.save` `task_id`), page work-transaction coverage 24 → 37 and Advanced
tool-count copy truth, `release-cleanup --task-name` with self-unregister and the stale
`LeadCleanup*` sweep, 56/53 page markers (2.2.22 rollback table 48/45), `gate:local` 10 legs,
hub/9VH/84T on 2.2.23, rollback target 2.2.22, the D2 fresh-page write path and remote no-fetch
proof, the real-machine records/loops probe and rollback drills (84T after retries), R-3 15/15
(attempt 1 partial → attempt 2 complete), cleanup cycles 1–2 with the preexisting real operator
task preserved, and the known limits (workbench cached chip/count until refresh, 84T
auto-re-update race + `record.db-shm` lock retry, 5 bounded probe loop reports per device,
`handed_over` legacy path, R-3 fanout advisory, E2a internal trust only, landing hero preview,
no full visual/a11y PASS). The 12-file living set is unchanged and no living doc links to a
removed path. The local gates `node scripts/doc-gate-map.mjs`,
`node scripts/check-hostless-copy.mjs`, `node scripts/check-architecture.mjs`,
`python3 scripts/test-release-role-contract.py` and `git diff --check` were run; logs are under
`/home/zss/lf-evidence/2.2.23-release/docs-gates-223.log`. The 2.2.23 `EVIDENCE.md` records the docs
closeout commit/CI; at closeout time that commit/CI was pending and no hash is invented here.

**2.2.24 docs pass (2026-12-31).** The living docs were updated to the 2.2.24 current block:
`docs/RELEASE.md` (one current block; the 2.2.23 block stays in git history), `README.md`,
`AGENTS.md`, `docs/PRODUCT.md`, `docs/ARCHITECTURE.md`, `docs/MASTER-DESIGN.md`,
`docs/OPERATIONS.md`, `docs/README.md`, `docs/CONNECT-MCP.md` and `docs/QUICKSTART.md`
(`PROTOCOL-REFERENCE.md` and `PLUGINS.md` were already current). The 2.2.24 facts recorded are
operation records **AI-only** (no page create/edit/save path; AI saves through `records.save` or
`task.end({record})`; automatic save explicit in the MCP contract), page work-transaction tools
37 → 35, 53/50 page markers (2.2.23 rollback table 56/53; 2.2.22 48/45), the two designed page
renders (English locale, synthetic data; HTML→PNG, not real-device captures) embedded in §3.13,
hub/9VH/84T on 2.2.24, rollback target 2.2.23, the auto-record DSH proof (`AUTO_RECORD_RUN PASS`),
D2 with an AI-saved record, Files live (248 / 1,172), live verify (the A1 pause-refusal loop hit
the refused-call rate limiter on both devices and both recovered), the real-machine records/loops
probe, first-attempt rollback drills (9VH roll-forward Setup cleanup `ok=false`; 84T stale
read-back timestamp; JSON wait keys misleadingly named), R-3 15/15 (attempt 1 partial → attempt 2
complete; rerun only), and cleanup (9VH 11, 84T 12, hub 6; `LeadCleanup224` self-unregistered;
`preexisting=[]`; 84T real task `task-…-d1eda1-39` interrupted by the Setup restart and not
cleared; delivery logs show `-34`/`-36`, aborted `-33` only in working notes) with the probe
token revoked. The 12-file living set is unchanged and no living doc links to a removed path. The
docs gates `node scripts/doc-gate-map.mjs`, `node scripts/check-hostless-copy.mjs`,
`node --test scripts/check-hostless-copy.test.mjs`, `node scripts/check-architecture.mjs`,
`node scripts/check-brand-assets.mjs` and `git diff --check` were run; log at
`/home/zss/lf-evidence/2.2.24-release/docs-gates-224.log`. The 2.2.24 `EVIDENCE.md` records the
docs-pass commit/CI; no hash is invented here.

**Doc-hygiene rule carried forward:** one current block per living document; superseded blocks and
old design/history records are removed from the tree and live in git history; external evidence is
immutable and referenced by path; stale sentences are corrected or marked, not left to mislead; no
retired console/hub-entry/2.1.0 procedure is reintroduced as current.

## Glossary

| Term | Exact meaning / UI label |
|---|---|
| **Summrise** | The local-first AI-operations machine: one local page, local device runtime, AI clients over MCP, hostless private group. |
| **Task / 任务** | One AI work unit: `task_id` (`task-<device16>-<boot>-<seq>`), title, optional plan, state, holder, client, target machine. Page eyebrow `AI 任务` / `历史任务`. |
| **Plan / 计划** | Optional ≤12 ordered steps declared by the Task; `plan` / `current_step`; absent → no fraction. |
| **Step / 步骤** | One plan item; several Calls may map to one step via `_meta.summrise.plan_step`. |
| **Call / 调用** | One `tools/call`; action card + audit begin/end; tool, scrubbed args, trace, duration, result, Task/session/optional step. |
| **Session / 会话** | A live object: terminal (PTY/SSH/serial), browser page, or run; `run:<run id>`, `browser:<target>`; not Files/Screen. |
| **Client / AI 客户端** | An MCP client; identity headers + token; `clientInfo` fallback only on legacy/raw doors; display attribution, never authorization. |
| **Holder / 持有者** | Owner of a Task/Session/working transaction: AI client, page `panel` + page-holder id, install door, mesh peer. |
| **Record / 记录** | Durable audit/journal; local + group scope; client/Task/run/session/txn attribution. |
| **Operation record / 操作档案** | Device-local structured procedure in `<data>/records.jsonl`: title, scenario, steps, verification, notes, tags, optional `repro` actions; no review/approval queue; never group-synced. Since 2.2.24 records are AI-only: the AI writes them through `records.save` (auto-links the running Task, no `task_id` input) or `task.end({record})`; the local page only views and maintains them. |
| **Automatic record save / AI 自动保存** | The MCP contract makes saving part of the task workflow: the `initialize` SOP, `task.begin` `next.hint`, the `records`/`task` guides and the `records.save`/`task.end` descriptions tell the AI to save a non-trivial or repeatable procedure before `task.end` without asking the operator, and to read `related_records` first; `record_hint` repeats the next-task action. |
| **Repro loop / 循环** | Background device job replaying a record's `repro.actions`; reports in `<data>/loops.jsonl`; one running per device; never asks for approval; restart marks `interrupted`. |
| **Approval / 确认** | Backend one-time decision on one Call (`allow_once`/`deny`), target local page only; **no approval UI on the current page**; a legacy approval viewer/API operator can decide. |
| **Observation / 只读观察** | Read-only frame/stream projection (SSE) of a Task's Sessions; not a tool/Call, no persistence, no control. |
| **Pause / 暂停** | Backend operator pause of a Task or all AI; AI cannot self-resume; current page renders no pause control; break-glass stop cancels calls/approvals. |
| **Takeover / 接手; Handback / 交还; End** | Backend holder transfer/return/end operations on the target local page; AI cannot reclaim; current page renders no such control; group pages read-only. |
| **Break-glass stop** | Tray/menu **Stop AI Work** / **Resume AI Work**, `scripts/operator-stop`, `POST /api/local/operator/stop` (and pause/resume API): pause all AI, cancel in-flight calls/pending approvals, audit `operator.paused` reason `operator_stop`. |
| **`txn`** | Internal legacy machinery only; never advertised to AI, never shown on the page, no aliases into Tasks, no old-client compatibility. The page's work-transaction tool list (`PAGE_REQUIRED_NO_SESSION_TOOLS`) covers 35 tools (dropped `records.save`/`records.update` from the 37-tool 2.2.23 list; 24 before 2.2.23), so a fresh page reads and maintains records without an earlier listed tool. |
| **Page / 本机页面** | The local page at `http://127.0.0.1:<port>/`, embedded React 19 single HTML; no login/cookie/operator token; loopback + same-origin gate. |
| **工作台** | `#home`; the one-task workbench: recent Tasks + task thread + `操作显示` + `本机工具`. A local task shows **档案 N** and related-record chips, or a quiet auto-save note when none are linked; there is no save control. A remote task shows a static local-only records note and fetches nothing. |
| **操作档案** | `#records`, `#records/<id>`; the machine-local read-only/cleanup operation-record dashboard (search/filter/sort, detail, recycle bin, restore/purge, copy Markdown, loop history, Stop for a running loop; never starts a loop; no create/edit form and no save path). |
| **保存为操作档案 / 再存一条** | **Removed in 2.2.24** (2.2.23 historical): the workbench's prefilled save modal that saved a linked record through `records.save` with the operator-only `task_id` (`data-lf-record-saved`, `data-lf-record-saved-open`). Current behavior is the AI-only automatic save above; the page has no save control. |
| **设置** | `#settings/*`; tabs **AI 接入**, **更新**, **设备与群组**, **高级**. |
| **AI 接入** | `#settings/access`; one-button **连接 AI**, connection code/QR, `AI 连接`, `断开`, **高级选项** (30-min read-only, manual MCP, approval/stop notes). |
| **更新** | `#settings/update`; current version, update check, restart, restore previous (`更新`, no-previous/same-version states). |
| **设备与群组** | `#settings/devices`; device card, folded technical facts, group overview/sub-pages, `群组管理`. |
| **高级** | `#settings/advanced`; tool catalogue, plugins, memory, processes, recent operations/logs, **旧版桌面视图（调试）** (`打开旧版视图`). |
| **本机工具** | The right-side local-tools drawer: **终端 / 文件 / 运行 / 屏幕** (Terminal/Files/Runs/Screen); works with or without a Task, no address change. |
| **操作显示** | The in-thread read-only live card on a running Task: action line, plan step, honest badge, the current step's real frame (an earlier call's frame is labelled `上一步`), `放大` dialog (`画面`/`终端`/`命令` tabs when several kinds). |
| **Badges** | `实时` / `上一步` / `已暂停` / `已断开` / `正在重连` / `正在连接` / `暂不可用` / `已结束` / `等待中`; `最近一步失败`; `进行中 · 有失败步骤` on running rows/chips; topbar `AI 正在操作` / `AI 已暂停` / `AI 已断开` / `1 个任务运行中` / `当前任务有失败步骤` / `N 个任务运行中 · 有失败步骤`. Running rows and the thread chip show `已暂停` while the local operator pause is active; remote tasks keep their own state. |
| **清除发布测试任务 (N)** | Button in the Tasks column for ended release/acceptance probe Tasks; calls `POST /api/local/operator/tasks/clear-tests {}`; inline scope + `测试` row tag + success counts; never clears running/real Tasks; audit stays. |
| **`approval_ui=0`** | The page's `/events` declaration that this viewer has no approval card; with only such viewers, an Ask fails fast `approval_unavailable` (`no_approval_surface`). |
| **`/mcp`** | Local AI door; install token (`<data>/token`, 64 hex); stateful MCP 2025-06-18; this machine. |
| **`/mcp/all`** | Group AI door; fleet token (`srm_…`) only; stateless between calls; one direct mesh hop; target verifies. |
| **`/api/local/mcp` / `/api/group/mcp`** | Page bridge / page group proxy; not AI doors; raw answers/page grants; exempt from the AI hard contract. |
| **`/events`** | The page's one self-only SSE (`/events?approval_ui=0`); opening replay newest 64 journal rows (marked `replay:true`); bounded reads on boot/reconnect; no polling. |
| **`/api/local/observe` / `/api/group/observe`** | Local/group read-only observation SSE; group is bridged from `observe.follow`. |
| **`observe.follow`** | The group's long-lived mesh observation stream (task discovery + read-only frames). |
| **`task.begin` / `task.end` / `task.status` / `task.list` / `task.update`** | The Task API. `task.begin` title required, plan optional; `task.end` outcome required; `task.status` recovers after reconnect. |
| **`client_identity_required` / `task_required` / `task_unknown` / `task_ended`** | Hard-contract and Task refusals; see 3.2/3.11. |
| **`approval_unavailable` / `answer_too_large` / `target_unreachable`** | Failed Ask with no approval surface / group answer over the 1 MiB frame (`may_have_run:true`) / transport could not reach the target (`503` + `Retry-After`). |
| **`files.list` / `files.read` / `runs.exec`** | Directory listing (1000/page, `offset` paging, `{entries, offset, total, next_offset}`; page 5000 bound), file read (64 KiB default, 1 MiB max, >1 MiB refused), command run (64 KiB default, 1 MiB local / 128 KiB group, 2048-char preview, over-cap not retained). |
| **`member_page_destructive`** | Group policy field, default `false`; narrows member-page destructive remote calls; fleet tokens keep their own consent. |
| **`Local` group** | The current canary group (3/3): vm2 hub node (`role: node`), 9VH, 84T; product cap 16; one group per machine. |
| **E2a / E2b** | E2a = internal-trust Authenticode (root `6b67429e…`, managed devices only); E2b = public trust (OWNER/open, not claimed). |
| **R-1..R-6 / B4 / S5.2 / OWNER** | Acceptance rows/waivers (`R-1` visual/serial, `R-5` scale, `S5.2` pilot, `B4` external pilot) and OPEN-owner items (`E2b`, `E1` landing, `E3` macOS, `E4` cadence). Acceptance remains **accepted canary, PARTIAL / WAIVED**. |
| **OWNER** | An item requiring the operator's decision/action; not claimed done. |
| **canary** | The operator-accepted pre-release channel; the current canary is 2.2.24. "Accepted canary, PARTIAL/WAIVED" is not a full PASS. |

---

*End of Master Design v2.2.24 (2026-12-31). This document is a design snapshot; release truth is
`docs/RELEASE.md` + the evidence roots, and the acceptance boundary is the 2026-12-20 signed record
(`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). Conflicts and open questions found
while writing are in the companion `NOTES.md` in the evidence root.*
