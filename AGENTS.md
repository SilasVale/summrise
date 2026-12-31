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

## Current state (2026-12-31, v2.2.23)

- **Published canary:** `v2.2.23`, source `main` `2e1361aa`, tag `v2.2.23`, release `504828509`,
  22 assets, E2a internal-trust signed. Source CI `52882379915` (5/5 jobs) and installer CI
  `52885822125` (both jobs) succeeded; `verify-release` 67 PASS / 0 FAIL. Pointer
  `d99eb5d0f61e1cd731349eb94d6878d4b33f01bf8ceb30f5f281192b0847a1e1` (previous `0bef945a…`);
  rollback target `2.2.22`.
- **What 2.2.23 changes:** workbench operation-record linkage (task-row **档案 N** / **N record(s)**
  markers, related-record chips, and a prefilled **保存为操作档案** / **再存一条** modal linked to
  the task through `records.save`'s optional operator-only `task_id`; remote selected machines
  show a static local-only note and fetch nothing; no records polling), page work-transaction
  coverage (`PAGE_REQUIRED_NO_SESSION_TOOLS` 24 → 37), Advanced tool-count copy truth
  (49 core + 19 full = 68 advertised), and `summrise-ops release-cleanup --task-name NAME` with
  self-unregister plus a stale `LeadCleanup*` sweep. AI surface 49 core + 19 full = 68 advertised
  + 8 operator-only/internal (76 registry) unchanged; no new AI tool. Page markers 56 keys / 53
  required (table version 2.2.23; the 2.2.22 rollback table is 48/45); `gate:local` 10 legs (new
  `workbench`). No protocol, mesh-topology, group-state or token-format change. Records and loops
  stay device-local (`<data>/records.jsonl`, `<data>/loops.jsonl`), never group-synced and never
  a review queue.
- **Deployed:** hub (vm2) `role: node` on 2.2.23, group `Local` 3/3, oracle target
  `100.85.163.159:49684`; 9VH and 84T on 2.2.23, `previous=2.2.22`. Rollout, Files live
  (247 / 1171), D2 browser check (fresh-page write path), live verify, the real-machine
  records/loops probe (save/verify/cleanup PASS, `task_id` linked), device rollback drills
  (`2.2.23 → 2.2.22 → 2.2.23`; 9VH first try, 84T after retry), R-3 rerun (15/15; attempt 1
  partial, attempt 2 complete) and cleanup (cycle 1: 9VH 10, 84T 11, hub 6, stale
  `LeadCleanup217..222` swept; cycle 2: 6/6, hub 0) with both probe tokens revoked passed;
  evidence is in `/home/zss/lf-evidence/2.2.23-release/EVIDENCE.md`. Known limits: the workbench
  keeps a cached chip/count after a records-page delete/purge until selection change, save, Retry
  or reload; on 84T an on-start update check can re-apply the pointer release during a rollback
  and `record.db-shm` locking can make a rollback attempt return `502 rollback_failed` (retry
  needed; reliability follow-up, not a 2.2.23 regression); each device keeps 5 bounded probe loop
  reports in `loops.jsonl`; `handed_over` legacy records need a legacy/debug path to appear; the
  R-3 fanout budget stays 1.5 s per peer / 5 s overall; the docs closeout commit/CI is recorded in
  the 2.2.23 evidence root (this file makes no hash claim).
- **Acceptance is unchanged:** signed 2026-12-20, **accepted canary, PARTIAL / WAIVED** (`R-3`
  NOT RUN then; later reruns do not convert that row). `R-1`, `R-5`, `S5.2`, `B4` remain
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
  `#records/<id>`) is this machine's operation-record dashboard: list/search/status/tag filters,
  create/edit with revision conflict reload, delete to the recycle bin and restore/purge
  confirmations, copy Markdown, repro actions and loop history, and a running-loop card whose only
  control is **停止**. The local task thread shows the task's related records as chips and offers
  **保存为操作档案** / **再存一条** (a prefilled modal that saves a linked record); a remote
  machine shows a static local-only note and no save. It shows no review/approval control and
  calls nothing when a remote machine is selected. The page declares `approval_ui=0` and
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
  that started it. `records.save` takes an optional `task_id` (1–128) from an operator page holder
  only: it links an existing task, fills `run_ids`/`client` from it and keeps `author` as operator;
  an AI caller supplying `task_id` is refused `operator_only`, an unknown task is `record_invalid`
  (field `task_id`), and AI `records.save` / `task.end({record})` are unchanged (`task.end` with
  `task_id` is rejected). The page's work-transaction list covers all 37 required no-session
  tools, so records and the workbench save work on a fresh page. The contract is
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
