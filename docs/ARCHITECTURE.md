# Architecture

The current engineering map: what runs, what owns what, and where it lives. It describes the
local-first page, the approved hostless group architecture (2026-12-18), the hostless node the
hub runs (cutover executed 2026-12-20), and the final UI/MCP code shipped from the
operator-directed `v2.2.1` canary (functional code `211a5973`, candidate HEAD `d4eef5d6`) and
carried through `v2.2.14` into the current **`v2.2.20` task-list ghost-fix patch** (on 2.2.19). Acceptance is
**accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN on 2026-12-20; the 2026-12-27 and 2026-12-28
addenda plus the 2026-12-29 2.2.18, 2.2.19 and 2.2.20 addenda record the re-scoped `R-3`/B1 entry,
the rollback drills and the 2.2.19/2.2.20 reruns, none a new sign-off).

> **2026-12-29 current release update (v2.2.20 task-list ghost-fix patch on 2.2.19).** The hostless cutover
> was executed on 2026-12-20: vm2 runs the hostless hub (`role: node`), group `Local` is 3/3
> online, and the own MCP paths are `/mcp/all` (57-tool advertised AI surface per machine: 38 core
> + 19 full; 7 operator-only/internal in the 64-tool registry) and `/api/group/mcp` (page hop).
> `v2.2.20` is the current canary (`475c0616`, release `502181504`) on hub/9VH/84T;
> pointer `8e3d70913d79897602b8848217e5826ef33ec8feab459de4ca81c7799e058d03`; rollback is `2.2.19`. It fixes cleared
> release/acceptance test tasks returning as ghost rows in the AI 工作台 list: the local `/events`
> opening tail (newest 64 journal rows) is marked `replay: true` and ignored by the page's AI task
> state (the activity rail still draws it), the live `operator.tasks_cleared` event is applied, and
> each authoritative `/api/local/tasks?limit=64` read reconciles the list. Protocol, topology,
> group state, data layout, token format and page layout are unchanged. The page is the
> one-task/settings surface: 工作台 / 设置 (tabs AI 接入, 更新, 设备与群组, 高级), the task-thread
> record with the read-only `操作显示` card and `本机工具` drawer, and the 2.2.14 desktop workbench
> only as 高级 → 旧版桌面视图（调试）; it renders no pause/approval/takeover/end control and no CUA.
> 2.2.18 shipped the foolproof pages; 2.2.19 added the quiet task thread, browser-following
> first-visit language and `清除测试任务 (N)` + `POST /api/local/operator/tasks/clear-tests {}`
> (with `summrise-ops release-cleanup` clearing ended test records too); those fixes stand. The
> 2.2.18/2.2.17/2.2.16 rules stand (AI hard contract, `approval_ui=0`, operator-only plugin
> mutations, F3 probe fix, E2a internal trust only). R-3 2.2.20 rerun: PASS (14/14 checks; standard /api/group/audit fanout complete this run: rows=24, r3=21, task_rows=20, target=20, probe=0, gaps=0);
> the device rollback drill and cleanup are recorded. Acceptance remains **accepted canary,
> PARTIAL / WAIVED** (signed 2026-12-20, unchanged) — see `docs/RELEASE.md`, the 2026-12-29
> v2.2.20 addendum and the earlier addenda. Statements below that call an earlier canary current,
> or describe the pre-2.2.18 page, are earlier records; the historical release blocks are in
> `docs/history/`.

**Shipped in the 2.2.1 canary:** local source-driven observation (`b92ee814`), group
`observe.follow` stream + caller bridge + remote task discovery (`4f9ce13d`), run attribution as
task Sessions (`31573057`), browser shutdown attribution (`4d7f3639`), AI profiles/Access
(`aa38e2de`, `0f3b2dec`), media image blocks/output caps (`b85c6210`, `8f63eed1`), AI-door media
shaping + `/mcp/all` ceilings + internal-tool gate (`76e0aaf8`), and page/operator fixes
(`2aedc76f`, `cb0a3659`), and follow-ups/tests (`05c86bac`, `244c5aea`, `cbf454bf`). The hostless
cutover (R-2/S5) was executed on 2026-12-20; acceptance is **accepted canary, PARTIAL / WAIVED**
(`R-3` NOT RUN on 2026-12-20).

- Product statement and design rules: [`PRODUCT.md`](PRODUCT.md)
- Final UI/MCP design and contract home (rewritten 2026-12-19 under operator D11): [`design/2026-12-18-mcp-api.md`](design/2026-12-18-mcp-api.md)
- Final UI/MCP acceptance checklist (closeout; local `PASS`/`PARTIAL`, `[R]` rows NOT RUN; overall PARTIAL / NOT RELEASABLE; the 2.2.1 canary did not re-verify any row): [`design/2026-12-19-final-ui-mcp-acceptance.md`](design/2026-12-19-final-ui-mcp-acceptance.md)
- Approved group architecture: [`design/2026-12-18-hostless-group-architecture.md`](design/2026-12-18-hostless-group-architecture.md)
- Local page shape and product rules: [`PRODUCT.md`](PRODUCT.md) and [`design/2026-12-28-foolproof-pages.md`](design/2026-12-28-foolproof-pages.md); earlier group/page design: [`design/2026-12-17-local-first-group-architecture.md`](design/2026-12-17-local-first-group-architecture.md) (fixed-host parts superseded)
- What is landed, retired, broken or next: [`design/2026-12-17-local-first-status.md`](design/2026-12-17-local-first-status.md)
- Build, test, install and operate: [`OPERATIONS.md`](OPERATIONS.md)
- Client configuration: [`CONNECT-MCP.md`](CONNECT-MCP.md) and [`mcp-endpoint.md`](mcp-endpoint.md)
- Documentation index and the current-versus-record split: [`README.md`](README.md)

The pre-2026-12-17 hub-entry architecture (public console origin, operator sign-in, the
`summrise-control` entry mounted on a public origin, the five-destination page) is retired. Its
detail is historical (git history); [Legacy and retired](#legacy-and-retired) names what it was.

## What runs

| Piece | Binary / tree | Owns |
|---|---|---|
| Device runtime | `summrise-device` (`device/device`) | the capabilities and their tools, the local HTTP surface, the local page, `/mcp`, `/mcp/all` and `/api/local/mcp`, `/events` SSE, the mesh transport, plugins, local audit; when this machine belongs to a group, the hostless group node (fenced state, sync, direct peer calls, group-scope audit); **final at code `211a5973` (candidate HEAD `d4eef5d6`; shipped from the 2.2.1 canary, current in 2.2.20; hostless node live since 2026-12-20; acceptance accepted canary, PARTIAL / WAIVED):** in-memory Task store, approval queue/policy, operator control (pause/takeover/handback/end; break-glass stop/resume outside the workbench), read-only observation streams and the page-only `/api/local/*` channels (no new database) |
| Supervisor / updater | `summrise-launch` (`device/launch`) | starting, restarting, updating and repairing the app; the only writer of `<install>/summrise-device.exe` and the baseline generations |
| Hostless group | fenced state core `device/device/src/group/fence/**` plus node `group/hostless/**` inside the device runtime | each member's signed group state (fence chain + operations), anti-entropy/sync, invites/join, admin co-sign/recovery, direct peer MCP; no host service, port or address |
| 2.2.0 host role (rollback only) | the same device binary with `"role": "hub"` in `<data>/role.json`, plus the mesh broker/relay binaries | the legacy host role and its 2.2.0 control store/MCP router, retained for 2.2.0 rollback/history only (the hub has run the hostless node since the 2026-12-20 cutover); loopback/private listeners only; no operator page; not hostless authority and not the hostless target design |
| Mesh broker / relay | `summrise-broker`, `summrise-relay` (`device/mesh`) | rendezvous and relay for the data plane; transport only, no trust root |
| Desktop shell | `SummriseDesktop.exe` (`device/desktop-electron`) | the local-page window, native Windows titlebar, tray, helper host, browser sessions |
| Native helper | `summrise-helper.exe` (`device/helper`) | the Electron-owned child: Chrome launch and screen capture |
| Local page | `device/console-page/web` (React 19), embedded by `summrise-console-page` | the operator UI: the one-task/settings page (rail 工作台 / 设置; 设置 tabs AI 接入 / 更新 / 设备与群组 / 高级; task-thread record + `本机工具` drawer; read-only `操作显示` card with `放大` dialog on a running task; no pause/approval/takeover/end control and no CUA; the 2.2.14 read-only desktop workbench only under 高级 → 旧版桌面视图（调试）; language follows the browser on first visit since 2.2.19 — Chinese for `zh` browsers, English otherwise — with a persisted 中/EN switch) |
| Plugins | `device/plugin-host`, `device/plugin-sdk` | one MCP child process per plugin; its tools appear behind the device's own MCP surface |

The one-writer rules still hold: only the serving `device` app writes the state document; only
`launch` writes the app binary. `device/` is a Cargo workspace; its members and their write sets
are mapped in [`device/README.md`](../device/README.md).

## The local page

The page is always this machine's own page, served by the local device at
`http://127.0.0.1:<device-port>/`. The Electron main window loads only that origin; there is no
hub origin to prefer. That page is the whole operator UI:

> **Current page (2.2.18–2.2.20).** The AI 工作台 body is the one-task task-thread record plus a
> `本机工具` drawer; the rail is 工作台 / 设置, and the settings tabs are AI 接入 / 更新 /
> 设备与群组 / 高级; a running task carries the read-only `操作显示` card and the 2.2.14 desktop
> workbench is retained only under 高级 → 旧版桌面视图（调试）; the quiet task thread,
> browser-following first-visit language and `清除测试任务 (N)` shipped in 2.2.19; 2.2.20
> reconciles the task list against authoritative reads (no page-shape change). See
> [2026-12-28-foolproof-pages.md](design/2026-12-28-foolproof-pages.md), [PRODUCT.md](PRODUCT.md)
> and the historical 2.2.14 record [2026-12-26-desktop-workbench.md](design/2026-12-26-desktop-workbench.md).
> The paragraphs below describe the 2.2.1–2.2.13 page and remain the API/IA background; where
> they name approval cards, pause, takeover, a draggable stage, four rail destinations or the
> 2.2.14 workbench as current, they are earlier surfaces.

- **No auth gate.** No login route, no operator token entry, no operator session cookie, no
  retired public-console origin load. The loopback listener and the same-origin gate are the local
  proof; the local OS account is the operator boundary.
- **Final direction (shipped from the 2.2.1 canary: functional code `211a5973`, candidate HEAD `d4eef5d6`, release commit `339c84de`; the 2.2.14 page replaced this body; the description below is the pre-2.2.14 page record):** the **Option D Chinese
  AI-operations workbench** matching the D mockups (1600×896): coherent Chinese chrome with
  technical nouns preserved (`Browser`, `Terminal`, `Files`, `Runs`, `Local`, `Group`, tool names);
  white ground `#ffffff`, ink `#121214` as the functional accent, orange `#e8590c` for brand and
  confirmation only (`等待确认` / `允许一次` `#c2410c`), neutral glass stage, monochrome Dock; no
  blue functional accent, no dark mode. Layout: rail + topbar (task chip `任务 / <title>`, pending
  chip, live chip `AI 正在操作` / `AI 已暂停` / `AI 已断开` / `只读观察`, pause, group chip,
  avatar) + **AI-ops sidebar (320px)** + **display stage** (windows for Browser, Terminal, Files,
  Runs and Screen, window strip, Dock, Mission Control, follow/lock). The AI-ops sidebar is a
  workspace pane, not a destination: tasks, plan/steps, Call action cards, approval cards
  (`允许一次` / `拒绝`), pause, `接手操作`, handback/end, recent tasks and AI clients; no-task state
  `当前没有 AI 任务` + `查看接入方式`. Observation windows are labelled `只读观察 · 终端会话 #1` /
  `浏览器会话` and have no editable cursor/input; after takeover the handed-over Terminal/Browser
  window is interactive (`你已接手`).
- **IA kept:** one rail, one page. **Machine** with six tabs — Terminal, Screen, Files, Runs, Tools
  and Machine — always works, with no group and no network. **Fleet** with Overview, Machines,
  Activity and Access appears only while this machine belongs to a group, with a group chip, a rail
  footer and a group panel. Access carries AI clients (name/version attribution, last seen, recent
  Task), tokens (unchanged mint/reveal/revoke semantics), tool profile (`core` default / `full`),
  confirmation policy and the four endpoints.
- **Onboarding** is one card with three choices: `Use this machine only`, `Create a group`,
  `Join a group`. The exact labels and layout live in `device/console-page/web/src/local/` and
  `local.css`; do not restate widths here.
- **Routes** are fragments under `#machine/<machine>/<tab>` and `#fleet/<page>`, with the last
  valid route remembered per machine and legacy fragments mapped onto the current ones. Task
  selection and window focus are page state, not addresses. Fleet routes are never mounted when
  not joined.
- **States:** onboarding, local-only, no task, running, waiting for confirmation, paused, AI
  detached, handed over, ended/expired, read-only remote, in sync, out of sync / waiting for peers,
  peer unreachable, pending admin change, admin conflict / recovery needed, removed, token reveal,
  offline, error with one Retry, and no unbounded loading. The live channel is one `/events` SSE;
  bounded reads happen only on boot/reconnect/after unknown; there is no polling or heartbeat, and
  local page presence is derived from active `/events` SSE connections.
- **Data flow (final direction shipped in the 2.2.1 canary; observation `b92ee814`/`4f9ce13d` and page-only channels):**
  page-only channels `GET /events` (single live SSE), `GET /api/local/tasks`,
  `/api/local/operator`, `/api/local/clients`, `/api/local/approvals*`, `/api/local/operator/*`
  (pause, cancel, takeover, handback, end), `GET /api/local/observe?task=&session=` (source-driven
  SSE, committed) and `GET /api/group/observe?device=&task=&session=` (caller bridge over the
  `observe.follow` mesh stream, committed); read-only group task discovery is pushed by
  `observe.follow` (`observe.tasks`/`observe.task`; `GET /api/group/tasks?device=` is reconnect
  fallback only). The page consumes observation through `observeApi.ts` / `observeState.ts` /
  `useTaskObserve.ts` / `useRemoteObserve.ts`. Approvals, pause, takeover, handback and end are
  target-local-page only; group pages observe remote Tasks read-only. `txn` never appears on the
  page.

**Where it stands (2026-12-29, after the 2.2.20 task-list ghost-fix patch).** `v2.2.20` (source `475c0616`,
release `502181504`, rollback `2.2.19`) is the current canary on hub/9VH/84T. It fixes
cleared release/acceptance test tasks returning as ghost rows in the AI 工作台 list: the local
`/events` opening tail is marked `replay: true` and ignored by the page's AI task state, the live
`operator.tasks_cleared` event is applied, and each authoritative `/api/local/tasks?limit=64`
read reconciles the list. It ships the 2.2.19 one-task/settings page (工作台 / 设置; 设置 tabs
AI 接入 / 更新 / 设备与群组 / 高级), the in-task read-only `操作显示` card with its `放大`
dialog, the Chinese `本机工具` drawer, plain-Chinese activity refusals, the same-version rollback
state, the quiet task thread, browser-language default on first visit and `清除测试任务 (N)`
with `POST /api/local/operator/tasks/clear-tests {}`; the 2.2.14 read-only desktop workbench is
only the 高级 debug view. Break-glass stop/resume lives outside the page (tray/menu +
`scripts/operator-stop`), approval honesty (`approval_ui=0`) and operator-only plugin mutations
stand from 2.2.15, and the AI hard contract / E2a internal signing from 2.2.16. The hostless
cutover was executed on 2026-12-20 (vm2 `role: node`, group `Local` 3/3); functional code
`211a5973` (candidate HEAD `d4eef5d6`) shipped from the 2.2.1 canary. The local-origin
real-browser gate (`device/console-page/web/scripts/gate-local.mjs`, wired as `npm run gate:local`
into CI's `console-web` job) covers 8 fixture legs since 2026-12-28 (the 2.2.14/2.2.15 releases had
7); real-process `group_e2e` covers the group path. The 2026-12-20 acceptance is **accepted
canary, PARTIAL / WAIVED** (`R-3` NOT RUN on 2026-12-20); the 2026-12-27/28/29 addenda record the
re-scoped `R-3`/B1 entry, the hub and device rollback drills and the 2.2.19/2.2.20 R-3 reruns
without a new sign-off. Release truth: `docs/RELEASE.md`; prior records: `docs/history/`.

`summrise-device` is the long-lived process the launcher supervises under a per-data-directory
lock. It:

- advertises and executes the built-in capabilities in the device registry (15 capability groups:
  files, memory, terminal, browser, monitor, runs, system, host, screen, forward, state, journal,
  plugins, `task`, and the internal `txn`). The AI surface is lean: the core profile (default,
  38 tools) advertises the Task API, browser actions incl. `browser.click`/`browser.type`/
  `browser.screenshot`, terminal core, runs, files, memory core, `state.get`, `host.facts` and
  `screen.capture`; the full profile (per credential on Access) adds 19 management tools
  (`forward.*`, `monitor.*`, `plugins.list/inspect/logs`, `system.*`, `journal.*`, `host.restart`,
  `browser.shutdown`); 7 tools are operator-only/internal (`txn.begin/commit/abort`,
  `browser.cast`, `plugins.add/remove/restart`) and are never advertised to AI. The 38/19/7 split
  (57 advertised; 64-tool registry) is pinned in `device/device/src/operator/access.rs`
  (`AI_CORE_TOOLS`/`AI_FULL_TOOLS`/`AI_INTERNAL_TOOLS`). AI doors refuse the seven at call time
  (`-32602`, before any task/transaction and before any target audit row; the gateway records only
  its own caller-side refused attempt for `/mcp/all`), and `/mcp/all`'s default fleet scope
  excludes them (57 tools).
  `device/device/src/mcp/media.rs` shapes **AI-door answers only** (install `/mcp`, fleet-token
  `/mcp/all`): image content blocks (default 512 KiB / 1280 px, `full` 8 MiB / 4096 px local only,
  `format:"json"`, PNG header guard before allocation), 64 KiB default output pages with explicit
  pages up to 1 MiB locally, runs over-cap `next: null` + redirect-to-file note (no re-run hint),
  and `/mcp/all` transport ceilings (128 KiB raw text, 640 KiB base64, 96 KiB terminal; `full`
  refused before capture; reachable `next` hints). The local page and legacy doors keep raw
  capability answers and the page's `txn` flow; the gateway maps an oversized target answer to a
  structured `answer_too_large` tool error (`b85c6210`, `76e0aaf8`; `png` 0.17 in
  `device/device/Cargo.toml`). It hosts plugin MCP children behind the same MCP surface;
- serves the embedded local page and the local HTTP surface on the loopback listener: `/` (the
  page), `/session` (local scope plus this machine's `name` and `version`, no cookie), `/health`
  and `/api/health`, `/api/state`, the local panel and journal reads, `/events` (self-only SSE; the
  page's one live channel), `POST /api/local/mcp`, `POST /mcp` (install-token gate; stateful MCP
  session), `POST /mcp/all` (fleet-token gateway to the target) and `/api/group/*` (the page's
  local group surface). **Final direction shipped in the 2.2.1 canary (code `211a5973`, candidate HEAD `d4eef5d6`, release commit `339c84de`; acceptance PARTIAL / NOT RELEASABLE, `R-1`..`R-6` NOT RUN):** page-only channels `GET
  /api/local/tasks`, `/api/local/tasks/:id`, `/api/local/operator`, `/api/local/clients`,
  `/api/local/approvals*`, `/api/local/operator/*`, `/api/local/observe`,
  `/api/group/observe` and `/api/group/tasks`, plus the Task API on `/mcp`/`/mcp/all`; in-memory
  task store, approval policy/queue, operator control, and the committed (`b92ee814`, `4f9ce13d`)
  **source-driven observation** — `device/device/src/observe/` owns the shared producer (process
  journal task/call/approval/operator events, terminal output notifier, existing-browser
  screencast frames, live-run watch; ≤2 fps coalescing, no polling), bounded leases (8
  connections / 4 per task / 16 observed sessions, queue 32 + `observe.lagged`), the local SSE
  stream, and the group `observe.follow` target/caller bridge + `observe.tasks` fallback + remote
  task discovery (`http/observe.rs`, `observe/group.rs`); group admission re-checks membership on
  the merged canonical view (`05c86bac`). Run attribution (`31573057`) turns
  `runs.exec` into `run:<id>` task Sessions; `task.end` keeps runs and closes the task's browser
  pages (`browser_pages: {closed, kept, failed}`), with browser shutdown attribution (`4d7f3639`).
  No new database; no polling or presence heartbeat. On the 2.2.0 host role's private listener
  (retained for rollback only) it serves `/health`, `/mcp`, `/mcp/all`, the per-device route and
  the pre-assertion `POST /devices`;
- runs the mesh transport when `--mesh-broker` is configured, with `<data>/identity.key` as its
  peer id;
- writes the local state document `state.json` and the local audit/record; when it has
  `"role": "hub"` it also opens the 2.2.0 control store under `<data>/control`, keeps the epoch
  subkey (never the root seed), and runs the retained 2.2.0 host role. Hostless state lives in a
  separate versioned namespace, `<data>/group-hostless/v1/`, which the 2.2.0 host never opens.

There are no operator sign-in routes or cookies on any listener. The only credential on the
loopback surface is the install token for `/mcp` (and the legacy `/api/state`), which is the
machine owner's credential; the page's own route does not take it.

**Audit.** Local calls (page and local `/mcp`) audit on the local device; group calls audit at the
caller and at the target device, and each row is tagged `scope: local` or `scope: group`.
Group-scope rows fan out from reachable members to Fleet Activity (bounded, partial); local-only
history stays on the machine. The local audit is one SQLite record (`<data>/audit.db`, through
`summrise-record`), capped at 8 MiB of row payloads with the oldest rows pruned in the same
transaction — one record, no rotated files, `rotations: 0`. **Final direction shipped in the 2.2.1 canary:**
additive `task_id`, `plan_step`, `client_name`, `client_version`, task/approval/handover/observe
rows and audit end `cancelled`; live tasks/sessions/approvals/handover are boot-scoped memory,
never a new operations database. Machine → Machine shows local health and operations. Retention
and export facts are in [`OPERATIONS.md`](OPERATIONS.md).

## The group (hostless)

**Status (2026-12-29, after the v2.2.20 release).** The hostless group base (Slices 1–5 plus
M1–M8/O8/O9/O10) merged into `main` at `5ef77ce9` and shipped in the operator-directed 2.2.1
canary; the hostless migration/cutover (R-2/S5) was **executed on 2026-12-20** (vm2 runs the
hostless hub with `role: node`, group `Local` 3/3; the legacy 2.2.0 host role is not in use). The
final UI/MCP direction sits on this base at functional code `211a5973` (candidate HEAD
`d4eef5d6`; shipped in the same canary): approvals, pause, takeover, handback and end are
target-local-page only and the 2.2.14+ page renders no such control, group member pages observe
remote Tasks read-only (`observe.follow` → page SSE), and no group/mesh route exists for decisions.
2.2.15 adds break-glass stop/resume outside the workbench, approval honesty (`approval_ui=0`) and
operator-only plugin mutations. Acceptance is **accepted canary, PARTIAL / WAIVED** (signed
2026-12-20; `R-3` NOT RUN on 2026-12-20; the 2026-12-27, 2026-12-28 and 2026-12-29 addenda
record the re-scoped `R-3`/B1 entry, the hub and device rollback drills and the 2.2.19/2.2.20 reruns,
none a new sign-off). The sections below describe the landed
group base.

A group is a set of machines that share one signed group state — members, admins, policy, epoch and
token metadata — each stored locally and merged peer-to-peer. There is no host service, port or
address: every member holds the canonical fence chain plus its operations, and every group call is
a direct caller→target mesh hop. Creating a group is local genesis; joining merges the signed
state through a bootstrap peer; admin changes are co-signed fence proposals. The hostless cutover (R-2/S5) has **not** been executed: the 2.2.1 canary hub on vm2 still runs
in legacy host mode and uses the existing legacy host role/2.2.0 control store until the
operator's hostless flag day. Acceptance remains **PARTIAL / NOT RELEASABLE** (`R-1`..`R-6` NOT
RUN). The cutover remains the separate gate that retires the hub relay and temporary canary
transport workarounds.

- **State and authority.** The state core is `device/device/src/group/fence/**` (slice 1): a
  hash-chained record ledger with hard state invariants. A **fence** carries a snapshot and its
  reason (`admin.add`, `admin.remove`, `admin.leave`, `settings.rename`, `policy`, `epoch.bump`,
  `compact`, `recovery`); admin changes are signed by the eligible admin quorum, and a newly added
  admin or re-admitted device must sign acceptance. Membership, admins, role, policy, epoch, token
  metadata, anchor public key and fence head are read from this machine's **local canonical
  state** (`GET /api/group/status`), never from a host RPC. The token epoch is monotonic: an admin
  removal, demotion or leave, a policy change or a recovery bumps it and invalidates lower-epoch
  tokens and page grants. Two valid admin fences at the same generation with different eligible
  signer sets are an **admin conflict / deadlock**: canonical state stays at the previous fence,
  admin changes pause, and only an anchor-signed recovery fence resolves it; operations or invites
  carried by the retracted branch are dropped and must be reissued.
- **Create and anchor (Lead decision, 2026-12-18).** `POST /api/group/create` is local genesis with
  a group name and a **required 64-hex recovery-anchor public key**; there is no in-page keygen, no
  `/api/group/anchor/setup` endpoint and no create-without-anchor. The operator generates the
  Ed25519 key pair with the slice-5 offline anchor tooling and runbook and keeps the private key
  off every runtime machine; the runtime and the genesis fence store only the public key. The
  anchor is the break-glass key: an anchor-signed recovery fence resets members and admins,
  re-admits removed devices, rotates the anchor and bumps the epoch. Only the anchor can rotate the
  anchor (admin quorum cannot); losing the anchor removes break-glass recovery while normal admin
  quorum continues; anchor compromise is root compromise.
- **Invite and join.** An admin mints a single-use member-only invite (`POST /api/group/invite`): a
  one-time code, an invite URI `summrise://join?g=…&i=…&c=…&h=…` and unsigned bootstrap hints
  (2–3 peer ids plus direct addresses or an optional broker URL/pin). The joining machine fetches
  the signed state from a bootstrap peer with the invite code, verifies it, signs `member.add` and
  merges; the group id and signed fence chain are the truth, and hints are only discovery data.
  There is no address field or 64-hex peer id input; a join payload that carries a host-shaped
  address field is rejected (`host_address_retired`). Every fence clears outstanding invite codes;
  the invite sheet warns to reissue them. A removed machine can re-join only with a fresh invite
  causally after the removal.
- **Admins, co-sign, promote, leave, remove.** A member is promoted to admin by picking a current
  member (`POST /api/group/promote`, or `pair` with a delivery/correlation code); the target
  accepts locally and the eligible admins sign. Non-admin removal is one admin op; admin removal
  or leave needs quorum and, in a 1–2 admin group, the anchor. With three or more admins, one
  lost or compromised admin can be removed anchor-free. Pending proposals list
  `required_signers`, `collected_signers`, `missing_signers`, target acceptance and expiry; admins
  can sign, withdraw or decline, and recover offline with exported/imported blobs. One admin change
  at a time: a second conflicting change at the same generation deadlocks until anchor recovery.
  A removal or leave merges peer-to-peer; an offline removed machine may remain reachable until it
  syncs.
- **Tokens.** Fleet tokens (`srm_…`) are opaque random bearers; only the SHA-256 hash and metadata
  are replicated (kind `fleet`, explicit non-empty `device_ids`, tools, `allow_destructive`,
  created/expiry, issuer, epoch, revocation). The retired `device`-kind tokens and per-device host
  route are not part of hostless: migrated device tokens are retired and re-minted as fleet tokens
  or replaced by local `/mcp`. Access is admin-only (`GET /api/group/tokens` refuses a member with
  `403 admin_required`); minting requires explicit `device_ids` and refuses an empty selection
  (`explicit_scope_required`), never auto-filling the fleet. Removing a member tombstones scoped
  tokens; an admin removal/leave, policy change or recovery bumps the epoch and invalidates all old
  tokens. `last_used` is not replicated per call (not tracked; see Activity).
- **Direct page and AI calls.** `POST /api/group/mcp` is the page's remote door: the local page
  sends only `{device_id, request}`; its device resolves the target in local canonical state,
  signs a short-lived **page caller grant** bound to group, caller, target, epoch and nonce and to
  a stable page-holder id, and sends one direct mesh `group.mcp.call` to the target. The target
  verifies caller membership, grant signature, group/fence/epoch, replay, expiry, scope, tool
  allow and destructive policy, and answers; no intermediate device authorizes, aggregates,
  forwards or mints a grant. `/mcp/all` accepts **fleet tokens only**: the caller gateway forwards
  the opaque token to the target in one hop, and the target verifies caller membership, token
  record and hash, epoch, explicit scope, tools, destructive consent and expiry itself.
  `/api/group/mcp` never opens with an AI token; a page grant presented to `/mcp/all` is refused.
  A `vm2` or former hub that is a member or admin is an ordinary peer. Caller and target both
  audit; the target never forwards to a second device.
- **Deadlines, sessions and refusals.** One deadline hierarchy: non-`tools/call` gateway 30 s /
  caller floor 35 s / target return 25 s; ordinary `tools/call` 60/65/55 s; `runs.*` 630/640/625 s,
  where an explicit async run may return its run id by 625 s. The target returns a structured
  timeout/cancel before the caller's limit, never a gateway 502 while a tool keeps running; an
  unreachable target is `503 target_unreachable` + `Retry-After`, a rate limit is `429` +
  `Retry-After`, and a timeout is `504` with a trace and cause. Sessions and transactions are
  holder-bound (caller device + stable page-holder id for the page; token id + caller for AI
  tokens); a foreign read returns `session_not_owned`, distinct from `txn_required`,
  `terminal.list` shows owner labels, and the page never auto-attaches to or polls a foreign
  session — it stops and backs off with a named state. Target refusal rate limits, bounded
  refusal caching and audit aggregation keep a poller from storming the audit log; moving a
  bearer token to another caller/gateway loses its sessions.
- **Presence and Activity.** Presence is each machine's authenticated mesh observation ("as seen
  by this machine"), advisory and never authorizing; offline and last-seen are local observations,
  and partial peer failures are named. Fleet reads (`status`, `fleet`, `tokens`, `invites`,
  `proposals`, `recovery`) answer from local state without waiting on a peer; `fleet` reports
  per-peer observations. Activity (`GET /api/group/audit`) fans out only `scope: group` rows from
  reachable members over a member-authorized read RPC with bounded budgets (5 s overall, 1.5 s per
  peer, ≤200 rows per peer per page), merges caller/target rows by trace, and reports partial
  results and per-member availability. Local-only rows never leave the machine. Activity is
  advisory and not tamper-evident against a compromised member.
- **Transport and bootstrap.** The mesh keeps pinned TLS identity, signed hello/challenge, broker
  rendezvous, STUN and relay fallback; a broker or relay is untrusted transport and carries no
  authority. Invite/config hints name 2–3 peers plus direct addresses or a broker; group identity
  is never auto-learned from routed control facts.
- **Migration, rollback and the 2.2.0 host role.** The 2.2.0 canary keeps the earlier host-backed
  group (`EntryMode::GroupHost` and its control store, plus the host MCP router/listener) until the
  operator-run flag-day cutover. Hostless never treats that store, `group-client.json` or
  `role.json` as authority and uses a new versioned namespace (`<data>/group-hostless/v1/`). The
  migration is one-way: back up the 2.2.0 store, stop the old host before hostless writes, build
  genesis from a signed migration bundle at epoch E (explicit device scopes; 2.2.0 `device`-kind tokens
  excluded), converge members, and retire old authority to the offline backup. Rollback restores
  the backup, revokes the named pre-cutover tokens revoked during the hostless period, and
  requires every member to leave 2.2.0 host mode before hostless is retried. `v2.2.0` tag, mirror
  and canary are untouched; slice 5 owns the runbook and a pilot on a new test group before
  migrating `Local`. The cutover removes the old hub relay and the temporary canary transport
  workarounds; the work bridge itself stays.

**2.2.0 canary v1 boundaries (historical, retained for rollback).** The 2.2.0 canary keeps the
earlier host-backed group: `vm2` runs the 2.2.0 host role, `DESKTOP-9VH92BJ` and `DESKTOP-84T3LIN`
join with their existing identity, `DESKTOP-CPH4KB2` stays untouched and 84T's `work.saisi.online`
bridge is not touched; Create a group on a plain install and fresh-device enrolment are deferred;
2.2.0's host-private `/mcp/all` listener is deferred; 2.2.0 page remote MCP uses a host-minted
60 s child grant; 2.2.0 control-fact auto-learn stays removed. The hostless design supersedes
these boundaries; do not carry them into hostless copy or behavior.

## MCP doors

The final direction (code `211a5973`, candidate HEAD `d4eef5d6`, shipped from the 2.2.1 canary,
current in 2.2.20; hostless cutover executed 2026-12-20; acceptance accepted canary, PARTIAL /
WAIVED) makes events and
connections first-class: Task API first, `txn` never visible to AI or page, one Task language, no
old-client compatibility. The door map is [`mcp-endpoint.md`](mcp-endpoint.md); the client
contract is [`CONNECT-MCP.md`](CONNECT-MCP.md).

| Door | Where | Credential | Reaches | Status |
|---|---|---|---|---|
| `POST /mcp` | local device | install token (`<data>/token`); stateful MCP session | this machine, for an AI client | **AI endpoint**; Task API/core profile/events/observation/media shaping shipped in the 2.2.1 canary |
| `POST /mcp/all` | local device gateway → one direct mesh hop to the target | fleet token (`srm_…`) only; target verifies caller, token, epoch, scope, explicit list | the machines the token's explicit list names | **AI endpoint**; hostless transport merged at `5ef77ce9` and Task API/lean profile/stateless-between-calls/media shaping shipped in the 2.2.1 canary; hostless transport live since the 2026-12-20 cutover |
| `POST /api/local/mcp` | local device, same-origin page | none (loopback + same-origin gate) | this machine, for the page's tabs | **page bridge**, not an AI endpoint; never auto-tasked; raw capability answers and legacy `txn` |
| `POST /api/group/mcp` | local page proxy → one direct mesh hop | none from the page; caller device signs a short-lived page caller grant | group machines for the page's remote tabs | **page proxy**, not an AI endpoint; hostless transport shipped in the 2.2.1 canary; live since the 2026-12-20 cutover |
| `/api/local/*`, `/api/group/*` page channels | local device page surface | loopback + same-origin page gate; member/epoch for group | approvals, observation, operator controls, page reads | **page only**, never MCP tools; shipped in the 2.2.1 canary |
| per-device route / listener on the legacy host role | legacy host mode (2.2.1 canary hub on vm2) | legacy credentials | — | used until the operator's hostless flag day; not hostless authority / not the hostless target design |

No public MCP origin exists in the architecture; `mcp.saisi.online` and `console.saisi.online` are
retired and remain only as transitional legacy hostnames until the canary proves. Group member
pages observe remote Tasks read-only through `observe.follow` and cannot approve, pause, take over,
hand back or end a remote Task. The device's MCP surface is behind the doors; `txn.*` is internal
legacy only and never advertised to AI.



- **The mesh is the data plane.** A device serves on the mesh when `--mesh-broker` is configured;
  a peer reaches it over QUIC (direct) or through the TCP relay. `--mesh-stun` publishes a
  reflected address as a candidate; the relay remains the fallback. A node-to-node call travels a
  mesh route; the callee still makes the one authorization decision and writes the one audit row.
- **Pins, not a CA.** A client pins the broker's Ed25519 public key (TLS 1.3 with a pinned key, no
  CA fallback); peer identities are self-signed keys pinned to the peer id; the relay splices
  ciphertext and is not trusted. The broker is an in-memory rendezvous cache, not a replica; a
  lying broker can deny service or leak metadata but cannot impersonate a peer or forge a grant.
- **The trust root is the group's signed state and offline anchor.** Each member's device identity
  (`<data>/identity.key`) signs its records; admin authority is the fence chain signed by the
  eligible admin quorum, and the offline recovery-anchor public key is in the snapshot (the
  private key never lives on a runtime machine). The 2.2.0 control/grant key
  (`SUMMRISE_CONSOLE_GRANT_KEY`, the legacy host role's epoch subkey and root pin) remains in use
  by the 2.2.1 canary hub on vm2 in legacy host mode until the operator's hostless flag day; it
  is not hostless authority and must not be treated as the hostless target design. Brokers and relays carry no trust
  root and enforce nothing; peer identity pins and signed records are verified independently.
- **Budgets are mirrored, never relaxed:** 1 MiB mesh frame, bounded sessions and queues (a full
  queue is `Busy`, not unbounded growth), bounded relay pairs and terminal streams. The full
  values are in [`OPERATIONS.md`](OPERATIONS.md); the wire shapes are in
  [`PROTOCOL-REFERENCE.md`](PROTOCOL-REFERENCE.md).

The mesh framing, hostless state/sync/join/direct-call frames and the retained 2.2.0 host/control
wiring are landed or in the slice-2/slice-3 work on the release branch; the pinned transport and
trust-root rules above remain the mesh contract. The mesh client-dial fix (`connect_as_client` in
`device/mesh/src/session/`) is part of that landed state.

## Release and brand

- **Version:** the 2.1.0 draft (`486080015`) and tag `v2.1.0` are held and obsolete (never
  published; do not reuse). **`v2.2.20`** is the current published canary (task-list ghost-fix patch on
  2.2.19; source `475c0616`, release `502181504`) on the hub, 9VH and 84T; the hostless group base
  (`5ef77ce9`) and final UI/MCP code (`211a5973`, candidate HEAD `d4eef5d6`) shipped from the
  operator-directed 2.2.1 canary, and the hostless migration/cutover (R-2/S5) was executed on
  2026-12-20. Acceptance is **accepted canary, PARTIAL / WAIVED** (signed 2026-12-20; `R-3` NOT
  RUN on 2026-12-20); the 2026-12-27/28/29 addenda record the closeouts, the re-scoped `R-3`/B1
  entry, the hub and device rollback drills and the 2.2.19/2.2.20 reruns. Rollback is 2.2.19
  (2.2.18 and older also retained; the 2.2.0 canary `b4bf79e1` remains history). See
  [`RELEASE.md`](RELEASE.md) for release truth and tooling state.
- **Brand:** one light mark — white rounded tile `#FFFFFF`, ink border and squared S `#121214`,
  orange sun arc `#e8590c` (canonical `device/console-page/web/src/logo.svg`). Device icons,
  installer and landing header/footer use it; the landing favicon
  (`landing/public/assets/favicon.f14f542bed.svg`), the 2.2.14 workbench design preview
  (`landing/public/assets/local-page-preview.24694d5c4a.png`, a labelled gate capture; the earlier
  hostless preview is in git history) and OG card
  (`landing/public/assets/og.835d0117e5.png`) are fingerprinted with their manifest/index
  references in sync, and `node scripts/check-brand-assets.mjs` is the cross-tree gate. **Not
  deployed since 2026-12-18:** live `summrise.saisi.online` still serves the 2026-12-17 deploy
  (`0d46451d…`, previous OG card `3d3c9fb2a7`); the hostless copy, preview and card in this tree
  await the Lead/operator deploy (held until the copy is reviewed and a release backs it). See
  [`landing/README.md`](../landing/README.md) and `lf-evidence/landing-redeploy-light-verify.txt`.
- **Files and environment:** the [`device/README.md`](../device/README.md) maps the install,
  update, identity and custody files; runtime facts and refusal codes are in
  [`OPERATIONS.md`](OPERATIONS.md) and [`PROTOCOL-REFERENCE.md`](PROTOCOL-REFERENCE.md).

## Repository layout

```text
device/
  core/            pure decisions: state document, grants, sessions, registry, plugin manifest
  protocol/        wire types shared by runtime, control role, plugin host and mesh
  record/ bus/     the record (one SQLite database per process) and its change feed
  launch/          supervisor/updater; only writer of the app binary and baseline generations
  device/          the app: capabilities, local HTTP/MCP, local page, mesh, plugins, group node
    src/group/     fence core (slice 1), hostless node/sync (slice 2), migration (slice 5); 2.2.0 host/client retained for rollback
    src/http/      local + entry routes; group.rs (hostless group surface + retained 2.2.0 handlers), group_client.rs (2.2.0, rollback only)
    src/entry/     hub-role entry + MCP doors; mcp/group.rs is the retained 2.2.0 host hook; direct hostless MCP is slice 3
  control/         the 2.2.0 host role's control stores: workspace, devices, tokens, grants, custody (rollback/migration only)
  mesh/            broker, relay, QUIC transport, rendezvous, peer pins
  console-page/    embedded page crate + assets; web/ is the React page source and built dist
  console-logic/   the page's pure decisions in Rust, built to wasm (own manifest)
  desktop-electron/  Electron shell: local window, titlebar, tray, helper host, browser sessions
  helper/          summrise-helper.exe (Chrome launch and screen capture)
  plugin-host/ plugin-sdk/ kiln/  plugin runtime, client SDK and optional compile example
  release/         signed release document, channels, revocations, signer
  ui/ winsec/ winsys/  tokens; Windows DACL and syscall helpers
  summrise-shell-policy/ summrise-url-policy/  Rust decisions as committed wasm for the shell
  xtask/           build and contract commands
  installer/       NSIS Windows installer (light icon)
  activity-contract/ run-limits/  versioned data contracts
examples/plugins/  the reference hello plugin and the optional kiln example
landing/           static landing page (English + Chinese), light brand, checked by landing/check.mjs
scripts/           check.sh, build-web.sh, check-hostless-copy.mjs, doc-gate-map.mjs, layout-gate.mjs, deploy/ (2.1.0/M6 helpers; audit before reuse)
tools/playwright/  pinned browser tooling for the real-browser gates
docs/              current truth + design records + index; see docs/README.md
```

## Where things are

- [`PRODUCT.md`](PRODUCT.md) — the product statement, model, page shape and design rules.
- [`design/2026-12-18-hostless-group-architecture.md`](design/2026-12-18-hostless-group-architecture.md) — the approved hostless architecture: fenced state, direct peer MCP, anchors, migration and operator decisions.
- [`design/2026-12-17-local-first-group-architecture.md`](design/2026-12-17-local-first-group-architecture.md) — local-first principles; fixed-host parts superseded by the 2026-12-18 design and page/visual shape amended by the final design.
- [`design/2026-12-17-local-first-acceptance.md`](design/2026-12-17-local-first-acceptance.md) — the 2.2.0 acceptance checklist (historical); host-shaped rows are superseded by the hostless acceptance record and the 2026-12-20 accepted-canary record (the hostless cutover was executed that day).
- [`design/2026-12-18-mcp-api.md`](design/2026-12-18-mcp-api.md) — final UI/MCP design (D11 rewrite); [`design/2026-12-19-final-ui-mcp-acceptance.md`](design/2026-12-19-final-ui-mcp-acceptance.md) — closeout final acceptance (local `PASS`/`PARTIAL`, `[R]` rows NOT RUN; overall PARTIAL / NOT RELEASABLE).
- [`design/2026-12-17-local-first-status.md`](design/2026-12-17-local-first-status.md) — landed / retired / open / next, with the 2.2.20 release block.
- [`OPERATIONS.md`](OPERATIONS.md) — build, test, install, update, onboarding, audit, group and anchor custody, release records.
- [`RELEASE.md`](RELEASE.md) — current release status: the 2.2.20 task-list ghost-fix patch release, rollback assets, 2.2.0 history, 2.1.0 held/obsolete, tooling state.
- [`CONNECT-MCP.md`](CONNECT-MCP.md) and [`mcp-endpoint.md`](mcp-endpoint.md) — MCP client contract and door map.
- [`PROTOCOL-REFERENCE.md`](PROTOCOL-REFERENCE.md) — versioned wire shapes; [`MAINTENANCE.md`](MAINTENANCE.md) — build-host maintenance; [`operations/`](operations/) — device browser and gate-memory runbooks.
- [`../device/README.md`](../device/README.md) — the device runtime map, supervision, local page, group client, updates, keys and custody.
- [`../device/desktop-electron/README.md`](../device/desktop-electron/README.md) — the Electron shell; [`../landing/README.md`](../landing/README.md) — the landing page.
- [`README.md`](README.md) — the document index and the rule for current truth versus records.

## Legacy and retired

The 2026-12-17 local-first design supersedes the hub-entry / public-console architecture, and the
2026-12-18 hostless design supersedes the fixed host role for the group. Retired:

- the public console origin `console.saisi.online` and the hub-entry operator page (`/`, `/app`);
  the public MCP hostname `mcp.saisi.online`;
- the operator sign-in: `/next` login-code route, `POST /auth`, the `HttpOnly` entry cookies, the
  typed operator token (`control.operator_token_file`), `--login-link` and `<control>/login.code`,
  `entry-sessions.json` and `<control>/refresh.json`, `/logout` and the page assertion
  (`POST /principal/assertion`);
- the hub-entry MCP doors (per-device and all-machines routes) on a public origin,
  operator-minted grants (`POST /grants`) and hub-entry `srm_…` tokens, and the Cloudflare Access
  application;
- the five-destination page (Overview · Machines · Activity · Access · Device) and the
  Connect-a-client / Clients-and-tokens sheet; the old gates and the five-surface screenshot
  gallery were removed in the 2026-12-17 cleanup (git history only);
- the entry-asserted control API (`GET/POST/DELETE /workspace/mesh`, `/audit/*`, `/fleet*`,
  `/tokens*`, `/devices*` on the public origin) and the console service/crate/route table.
- the retired 2.2.0 host surfaces: a host service, port or address as group authority, a host
  aggregate or router, and the retired 2.2.0 host-minted per-call grants, host-private listener,
  per-device MCP route, `device`-kind group token and peer id join target. The 2.2.0 host role and
  its control store remain only for 2.2.0 rollback and history; hostless group traffic never uses
  them.

What the retired surface was and why: historical (git history; the old design records, release
notes and 2.1.0 release/M6 deploy procedures were removed from the tree in the 2026-12-17 cleanup
and are listed under "Removed in the 2026-12-17 cleanup" in [`README.md`](README.md)). Do not
restore an operator page, login route, operator token, session cookie, public console origin or
public MCP origin; hostless has no host page, and the local page needs no login.
