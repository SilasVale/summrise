# Summrise — working rules

Summrise is the local-first AI workspace for real Windows machines. The runtime lives in
`device/`; the local page, landing page, gates and release tools live beside it
(`device/console-page/web`, `landing/`, `scripts/`, `tools/`). This file carries only the rules
that are not reliably discoverable from the tree and the pointers to the documents that own the
rest.

## Read first

| Document | Owns |
|---|---|
| `docs/MASTER-DESIGN.md` | **The single design entry** — requirements, core entities, API design, high-level architecture (context/container and request-flow diagrams), deep dives, capacity, open gaps, evidence map. |
| `docs/PRODUCT.md` | The product statement, the model, the one local page and the design rules. |
| `docs/ARCHITECTURE.md` | The engineering map: runtime, local page, hostless group, doors, release/trust, repository layout. |
| `docs/RELEASE.md` | Current release truth, rollback assets, acceptance boundary, signing and release tooling. |
| `docs/OPERATIONS.md` | Build, test, install, update/rollback, hostless hub and release-cut runbook. |
| `docs/CONNECT-MCP.md` | The client contract (`/mcp`, `/mcp/all`, Task API, profiles, caps, errors). |
| `docs/README.md` | The index of the 12 living documents and where removed records live. |

The repository is written in **English** — commits, comments, docs, tests. Talk to the operator
in **Chinese**. Never print or commit tokens, credentials or private keys.

## Current state (2026-12-31, v2.2.24)

- **Published canary:** `v2.2.24`, source `main` `20893882`, tag `v2.2.24`, release `505128897`
  (published `2026-12-31T09:04:42Z` = 17:04:42 +08), 22 assets, E2a internal-trust signed.
  Source CI `52928628350` (5/5 jobs) and installer CI `52931947532` (both jobs) succeeded;
  `verify-release` 67 PASS / 0 FAIL. Pointer
  `579230772c8b0f2ef932d5e586e0945052a7c7f6148dca231ed96b5e0e104393` (605 B; previous
  `d99eb5d0…`); rollback target `2.2.23`.
- **What 2.2.24 changes:** operation records are **AI-only**. The local page has no
  **保存为操作档案** / **再存一条**, no **新建** / **编辑** form and no page save/edit path; the AI
  writes through `records.save` (auto-links the running task; no `task_id` input; explicit
  `task_id` is an unknown-argument `-32602`) or `task.end({record})` (reserved
  `task-end:<task_id>` key; `record.task_id` rejected `record_invalid`). Automatic save is
  explicit in the MCP contract: the `initialize` SOP, every `task.begin` `next.hint`, the
  `records`/`task` guides and the `records.save`/`task.end` descriptions tell the AI to read
  `related_records` first and save a non-trivial or repeatable procedure before `task.end`
  without asking the operator. Workbench keeps task-row **档案 N** / **N record(s)**, chips that
  open `#records/<id>`, one `records.list({limit:50})` seed plus one
  `records.search({task_id, limit:50})` per selection/Retry, a quiet `data-lf-related-auto` note
  when a local task has no linked record, a remote static local-only note with zero records/loops
  fetch, and no polling/SSE; the thread stays read-only. 操作档案 is a read-only/cleanup
  dashboard: list/search/status+tag filters/sort, detail, Copy Markdown, repro/loop history,
  running-loop Stop, delete → recycle bin → restore → permanent delete (`records.manage`), with a
  top auto note and an AI-saves empty state; no manual write controls. `records.manage` stays
  operator-only; `records.update` stays an AI tool. AI surface unchanged: 49 core + 19 full =
  68 advertised + 8 operator-only/internal (76 registry); no new AI tool. Page work-transaction
  list **37 → 35** (drops `records.save`/`records.update`); page markers 2.2.24 = **53 keys / 50
  required** (removed `save_record`/`record_preset`/`record_saved`/`record_saved_open`; added
  `related_auto`; rollback table 2.2.23 is 56/53); `gate:local` 10 legs. No protocol,
  mesh-topology, group-state or token-format change. Records and loops stay device-local
  (`<data>/records.jsonl`, `<data>/loops.jsonl`), never group-synced and never a review queue.
  Two designed page renders are embedded in `docs/MASTER-DESIGN.md` §3.13 (English locale,
  synthetic data; design renders, not real-device captures).
- **Deployed:** hub (vm2) `role: node` on 2.2.24, group `Local` 3/3; oracle target
  `100.85.163.159:49684` → `45162`; 9VH and 84T on 2.2.24, `previous=2.2.23`. Rollout, Files
  live (248 / 1,172), the auto-record DSH proof (`AUTO_RECORD_RUN PASS`), D2 browser check
  (AI-saved record → chip → delete → purge, zero residue), live verify, the real-machine
  records/loops probe (save/verify/cleanup PASS; 6 bounded loop reports per device), device
  rollback drills (`2.2.24 → 2.2.23 → 2.2.24`; first attempt on both), R-3 rerun (15/15; attempt
  1 partial, attempt 2 complete) and cleanup (9VH 11, 84T 12, hub 6 probe-marked;
  `LeadCleanup224` self-unregistered; no real task cleared) with the probe token revoked passed;
  evidence is in `/home/zss/lf-evidence/2.2.24-release/EVIDENCE.md`. Known limits: the workbench
  keeps a cached chip/count after a records-page delete/purge until selection change, Retry or
  reload; on 84T the Setup restart interrupted a real non-probe operator task
  `task-fe209fc2c119e368-d1eda1-39` (present in the rollout preflight, not the earlier 17:03
  capture; disclosed, not claimed preserved; cleanup did not clear it); the pointer advance let
  the devices' scheduled update check apply 2.2.24 overlapping the rollout's Setup attempt 1
  (panel `update.lastCheck.trigger="schedule"`; the `update.applied` event carries no trigger);
  the A1 pause-refusal loop hit the refused-call rate limiter on **both** 9VH and 84T and both
  recovered; rollback POST returns a transport error on both devices (`0x80072EFE` /
  `0x80072EE2`), confirmed by observed health/install/page transitions (84T's read-back result
  carried a stale timestamp; the drill JSON `wait_2_2_22`/`wait_2_2_23` keys are misleadingly
  named); the 9VH roll-forward Setup cleanup returned `ok=false` (`task_removed=true`,
  `setup_removed=null`, `runs.exec` exit 4) while the drill passed and 84T cleanup was `ok=true`;
  R-3 audit attempt 1 timed out on 84T; cleanup's retained list held only probe-marked tasks (real tasks
  had aged out; `preexisting=[]`); each device keeps 6 bounded loop reports in `loops.jsonl`;
  `handed_over` legacy records need a legacy/debug path to appear; the R-3 fanout budget stays
  1.5 s per peer / 5 s overall; the docs closeout commit/CI is recorded in the 2.2.24 evidence
  root (this file makes no hash claim).
- **Acceptance is unchanged:** signed 2026-12-20, **accepted canary, PARTIAL / WAIVED** (`R-3`
  NOT RUN then; the 2.2.24 rerun and later reruns do not convert that row). `R-1`, `R-5`, `S5.2`, `B4` remain
  waived/pending; E2b public trust, E1 landing deploy, E3 macOS and E4 cadence remain OWNER/open.
  The signed 2026-12-20 report records **R-6 SIGNED** (dated, with waivers/known issues); R-1
  visual/serial and the independent visual/a11y audit remain limited/waived, and no full
  visual/a11y PASS is claimed. E2a signing is **internal trust only**.
- **Docs set:** exactly 12 living documents (`README.md`, `AGENTS.md`, `docs/README.md`,
  `docs/MASTER-DESIGN.md`, `docs/PRODUCT.md`, `docs/ARCHITECTURE.md`, `docs/RELEASE.md`,
  `docs/OPERATIONS.md`, `docs/CONNECT-MCP.md`, `docs/QUICKSTART.md`, `docs/PROTOCOL-REFERENCE.md`,
  `docs/PLUGINS.md`). The old design, history, operations, maintenance, endpoint and pilot
  records were removed under the operator decision of 2026-12-30; their text is in **git
  history** and external evidence is under `/home/zss/lf-evidence/...` and `/mnt/build/...`.
  Do not recreate parallel design archives or copy old blocks back into living docs.

## Product and architecture rules that are easy to break

- **One local page, no sign-in.** The operator page is served on loopback by this machine and
  gated to its own origin; the local OS account is the operator boundary. There is no sign-in
  page, operator token, operator session cookie, public console origin or vendor cloud in the
  runtime path. AI tokens are client credentials and never grant page/admin rights.
- **Current page shape.** Rail **工作台** / **操作档案** / **设置**; 设置 tabs **AI 接入**, **更新**,
  **设备与群组**, **高级**. The task thread is the read-only record, with the read-only **操作显示**
  card (newest real frame, one **放大** dialog), the **本机工具** drawer (终端 / 文件 / 运行 / 屏幕),
  and the 2.2.14 desktop workbench only under **高级 → 旧版桌面视图（调试）**. **操作档案** (`#records`,
  `#records/<id>`) is this machine's read-only/cleanup operation-record dashboard: list/search/
  status/tag filters, copy Markdown, delete to the recycle bin and restore/purge confirmations,
  repro actions and loop history, and a running-loop card whose only control is **停止**. It has
  no create/edit form and no save path; the AI writes records through MCP. The local task thread
  shows the task's related records as chips and, when none are linked, a quiet auto-save note; a
  remote machine shows a static local-only note and fetches nothing. It shows no review/approval
  control and calls nothing when a remote machine is selected. The page declares `approval_ui=0` and
  renders no pause, approval, takeover/handback, end, cancel or retry control; break-glass lives
  in the tray/menu **Stop AI Work** / **Resume AI Work** and `scripts/operator-stop`. See
  `docs/PRODUCT.md` for the 18 design rules.
- **AI doors and hard contract.** `POST /mcp` (install token) and `POST /mcp/all` (fleet token,
  explicit non-empty machine list) require `X-Summrise-Client-Id` + `X-Summrise-Client-Name`
  (optional `X-Summrise-Client-Version`) on every `tools/call` and a running task for non-ambient
  work (`client_identity_required` / `task_required`). `task.begin` requires a title, plan is
  optional. `txn` is internal and never shown to AI or the page. The AI surface is 49 core + 19
  full = 68 advertised + 8 operator-only/internal (`txn.*`, `browser.cast`,
  `plugins.add/remove/restart`, `records.manage`); the page/legacy catalogue stays 76. Records
  and loops ride the same task gate and audit, and `records.manage` is refused `-32602` on AI
  doors. Profiles filter
  `tools/list` only; authorization is unchanged.
- **Group is hostless.** No fixed group host, no host address, no host aggregate or host-minted
  grants. Members replicate admin-signed state, approve changes together, and call a target
  directly (one mesh hop); AI clients verify the fleet token at the target. The hostless cutover
  was executed 2026-12-20 (vm2 hub `role: node`, group `Local` 3/3). The 2.2.0 host role is
  retired. Do not reintroduce host-shaped wording or routes.
- **Events, not polling.** One `/events` SSE for the page; no polling or heartbeat; live task /
  session state is boot-scoped, audit is durable; opening-tail rows are marked replay and ignored
  by the page's AI state. `operator.tasks_cleared` and authoritative task-list reads reconcile the
  list (the 2.2.20 ghost-row fix).
- **Operation records and repro loops are device-local evidence, never a review queue.**
  `records.*` store structured procedures in `<data>/records.jsonl` and `loops.*` run a record's
  `repro.actions` as a background device job reported in `<data>/loops.jsonl`; both stay on the
  machine, never sync to a group, and never carry raw outputs, screenshots, file bodies or
  secrets (records apply conservative server-side redaction and mark `redacted: true`). Nothing
  requires an operator to review, approve or confirm a record or a loop: ordering comes from
  lexical relevance, the last loop result, use count and update time. `task.begin` may suggest up
  to 3 `related_records`; `task.end({record})` validates first (invalid → task stays running),
  saves under the reserved `task-end:<task_id>` key, and a storage failure never blocks ending.
  A loop never prompts for approval (a policy `ask_tools` entry makes the tool unloopable,
  `loop_tool_denied`), runs only the credential's already-allowed tools inside
  `repro.workspace_root`, is never resumed after a restart (`interrupted`), and outlives the task
  that started it. Operation records are **AI-only**: the AI writes them through `records.save` or
  `task.end({record})`; the local page has no create/edit/save control. The MCP contract asks for
  the save explicitly — the `initialize` SOP, `task.begin` `next.hint`, the `records`/`task`
  guides and the `records.save`/`task.end` descriptions tell the AI to save a non-trivial or
  repeatable procedure before `task.end` without asking the operator, and to read
  `related_records` first. `records.save` takes no `task_id` input: it auto-links the running task
  (server fills `task_id`/`run_ids`/`client`; `author` stays the calling holder), and an explicit
  `task_id` argument is rejected as an unknown argument. `task.end({record})` rejects
  `record.task_id` (`record_invalid`) and otherwise saves under the reserved
  `task-end:<task_id>` key. `records.manage` stays operator/page-only; `records.update` stays an
  AI tool. The page's work-transaction list covers all 35 required no-session tools (it no longer
  lists `records.save`/`records.update`), so a fresh page reads and maintains records without an
  earlier listed tool. Workbench reads are one `records.list({limit:50})` seed plus one
  `records.search({task_id, limit:50})` per selection or Retry — no polling and no records SSE;
  after a records-page delete/purge the workbench may keep a cached count/chip until the selection
  changes, Retry is used or the page reloads. The contract is
  [CONNECT-MCP.md](docs/CONNECT-MCP.md) "Operation records" and "Repro loops"; the design is
  [MASTER-DESIGN.md](docs/MASTER-DESIGN.md).
- **Approvals and operator control are page-only.** Approval, pause, resume, takeover, handback
  and end are decided on the executing machine's local page; the AI cannot self-approve,
  self-resume, edit policy or reclaim a session. With `approval_ui=0`, an Ask fails fast
  `approval_unavailable`; a legacy approval-capable viewer keeps the pending/allow/deny flow.
- **Plugins run unsandboxed as the device user.** `plugins.add`/`remove`/`restart` are
  operator/page-only and never advertised to AI; the warning appears where a plugin is installed.
- **Local tools stay operator-driven.** Terminal, Files, Runs and read-only Screen are local tools
  outside the AI workbench; no CUA, no screen/mouse/keyboard automation. Group pages observe
  remote Tasks read-only.
- **Release/trust.** The release shape is the 8-role / 22-asset staged bundle; E2a internal-trust
  Authenticode is the only signing claim; E2b public trust is open. Update/rollback only against a
  signed release document; a device rollback POST may report a transport error while the device
  restarts — confirm with health/install versions.
- **Repository gates and proof.** Prefer Rust; the local page is React 19 built into one embedded
  HTML file; Windows is the real target. Read exit codes, not output snippets. A local check that
  is not CI's check is not the same check. Never commit a broken tree or a stale page bundle.

## Docs hygiene

- Update the living doc that owns a behaviour when the behaviour changes; put cross-cutting design
  changes in `docs/MASTER-DESIGN.md` and reference it instead of creating a parallel design file.
- Do not link to removed docs. If old context is needed, cite **git history** or the external
  evidence path; do not present a dated record as current.
- Release records: one current block in `docs/RELEASE.md`; superseded blocks live in git history.
  The 2026-12-20 acceptance report stays outside the repo.
- Do not commit evidence directories, tokens or local machine paths that are not part of the repo.

## Gates (run from the repository root)

```sh
scripts/check.sh                  # the portable CI device-job steps; does not cover every CI job
scripts/check.sh --fast           # skip cargo test and the smokes; other gates still run
scripts/build-web.sh --check      # committed page bundle matches src and wasm freshness
node scripts/check-architecture.mjs
node scripts/check-no-console.mjs
node scripts/check-brand-assets.mjs
node scripts/doc-gate-map.mjs
node scripts/check-hostless-copy.mjs
node --test scripts/check-hostless-copy.test.mjs
```

The local page is React 19 built into `device/console-page/web/dist/index.html` and embedded by
the `console-page` crate. A page change is a change in `device/console-page/web` (source and the
committed bundle) followed by `scripts/build-web.sh --check`; CI's `console-web` job also runs the
freshness check and the real-browser local gate:

```sh
cd device/console-page/web && npm ci && npm run typecheck && npm test && npm run gate:local
```

`scripts/check.sh` replays every single-line `run:` step of the `device` job from
`.github/workflows/ci.yml`, including the no-console, brand, hostless-copy, doc-gate-map and
architecture gates above; multi-line CI blocks and the other CI jobs (`console-web`,
`desktop-electron`, `landing`, `device-windows`) are not replayed locally. The Windows lifecycle
suite runs on `windows-latest` only; `cargo xwin check --workspace --target x86_64-pc-windows-msvc`
is Linux-side compile proof, not execution proof. `device/target` grows large — keep the disk in
mind.

The doc gates read `docs/PRODUCT.md` and this file: every inline code path must exist and every
command presented as a gate must be wired into CI or `scripts/check.sh`. The hostless-copy gate
scans the current-copy surfaces (`docs/PRODUCT.md`, `README.md`, `docs/QUICKSTART.md`,
`docs/CONNECT-MCP.md`, `docs/ARCHITECTURE.md`, the landing page and the Chinese dictionary).

For commands, endpoints, limits and release/rollback procedures see `docs/OPERATIONS.md`,
`docs/CONNECT-MCP.md` and `docs/RELEASE.md`. For the full design rationale and diagrams see
`docs/MASTER-DESIGN.md`.
