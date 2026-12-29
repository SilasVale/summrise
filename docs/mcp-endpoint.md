# MCP doors and page channels

**Status: current release `v2.2.20` (task-list ghost-fix patch on 2.2.19);
carried from the operator-directed `v2.2.1` canary (functional code `211a5973`, candidate HEAD
`d4eef5d6`) through 2.2.20.** The design home is
[`design/2026-12-18-mcp-api.md`](design/2026-12-18-mcp-api.md) (rewritten under D11); the client
contract is [`CONNECT-MCP.md`](CONNECT-MCP.md); the runtime map is
[`ARCHITECTURE.md`](ARCHITECTURE.md). The hostless group base merged at `5ef77ce9` is included,
and the hostless migration/cutover (R-2/S5) was executed on 2026-12-20: vm2 runs the hostless hub
(`role: node`, version `2.2.20`), group `Local` is 3/3 online; 84T's local broker is retired and
the vm2 broker/relay + oracle STUN remain residual. F1 is fixed/verified (2.2.4), F4 in 2.2.5,
and in 2.2.15 the D4 F3 fix makes the Setup upgrade probe skip the live `chrome-profile` so the
rollout no longer pre-stops the browser engine. 2.2.15 A2 adds `approval_ui=0` fast-fail
(`approval_unavailable`) and A3 moves `plugins.add`/`remove`/`restart` to operator/page-only; the
AI profile is 38 core + 19 full = 57 advertised + 7 operator-only/internal in the 64-tool
registry. 2.2.18 is a page-fix patch: the in-task read-only `操作显示` card with its `放大` dialog,
the Chinese `本机工具` drawer, plain-Chinese refusals, the same-version rollback state and the 390
debug-view overflow fix. 2.2.19 is a page-fix patch on 2.2.18: the quiet task thread, first-visit
language following the browser, `清除测试任务 (N)` + `POST /api/local/operator/tasks/clear-tests {}`
for ended test records, and `release-cleanup` ended-test clearing; no AI-door, protocol, topology,
group-state or token-format change. 2.2.20 is a task-list ghost-fix patch on 2.2.19: the local
`/events` opening tail is marked `replay: true` and ignored by the page's AI task state, the
live `operator.tasks_cleared` event is applied, and authoritative `/api/local/tasks?limit=64` reads
reconcile the list; no AI-door, protocol, topology, group-state, data-layout, token-format or
page-layout change. Acceptance was executed on 2026-12-20 and operator-signed as **accepted canary,
PARTIAL / WAIVED** (R-3 NOT RUN on 2026-12-20; waivers/known issues in
`/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`); the 2026-12-27 addendum records
the 2.2.15 closeout, the re-scoped R-3/B1 entry and the hub rollback drill, and the 2026-12-29
2.2.18, v2.2.19 and v2.2.20 addenda record the 2.2.18/2.2.19/2.2.20 reruns, rollback drills and cleanup; none is
a new sign-off.
Current state: [status doc](design/2026-12-17-local-first-status.md), [RELEASE.md](RELEASE.md).
Shipped in the 2.2.1 canary: observation (`b92ee814`, `4f9ce13d`), task Sessions/run attribution
(`31573057`, `4d7f3639`), profiles (`aa38e2de`, `0f3b2dec`), media/caps and AI-door shaping,
transport ceilings and the internal-tool gate (`b85c6210`, `8f63eed1`, `76e0aaf8`).

## Doors at a glance

| Surface | Where | Credential | Reaches | Role / status |
|---|---|---|---|---|
| `POST /mcp` | local device, `http://127.0.0.1:<port>/mcp` | install token (`<data>/token`) | this machine | **AI endpoint**; stateful MCP Streamable HTTP session; Task API; AI-door media shaping/caps; core profile default, full profile via Access; shipped in the 2.2.1 canary |
| `POST /mcp/all` | local device gateway → one direct mesh hop to the target | fleet token (`srm_…`) only; target verifies caller/token/epoch/scope | machines the token's explicit non-empty list names | **AI endpoint**; stateless between calls; AI-door media shaping with 1 MiB frame ceilings; final Task API and hostless transport live since the 2026-12-20 cutover |
| `POST /api/local/mcp` | local device, same-origin page | none (loopback + same-origin gate) | this machine, for the page's tabs | **page bridge**; never an AI endpoint; never auto-tasked; raw capability answers and legacy `txn` |
| `POST /api/group/mcp` | local page proxy → one direct mesh hop | none from the page; caller device signs a short-lived page caller grant | group machines for the page's remote tabs | **page proxy**; never an AI endpoint; raw capability answers; hostless transport live since the 2026-12-20 cutover |
| `GET /events` | local device, same-origin page | none (loopback + same-origin gate) | page's single live SSE channel | **page only**; task/call/approval/operator/handover/observation events; presence derived from active `/events` connections |
| `/api/local/approvals*`, `/api/local/operator*`, `/api/local/observe`, `/api/local/tasks*`, `/api/local/clients` | local device page surface | none (loopback + same-origin gate) | page state, decisions, read-only observation | **page only**, never MCP tools; observation and page channels shipped in the 2.2.1 canary |
| `GET /api/group/observe?device=&task=&session=`, `GET /api/group/tasks?device=` | local page group surface | page caller + member/epoch check | remote read-only observation via `observe.follow`; one-shot task list fallback | **page only**; committed (`4f9ce13d`); no remote decisions |
| `POST /mcp`, `POST /mcp/all`, `POST /mcp/:device` on a host listener | 2.2.0 host role (rollback/history only) | 2.2.0 credentials | 2.2.0 group | **retained only for 2.2.0 rollback/history**; hostless has no host listener or per-device route |
| `mcp.saisi.online`, `console.saisi.online`, hub-entry `/mcp*` | old public edge | old grants/tokens | — | **retired**; transitional legacy hostnames only until the canary proves |

No public MCP origin is promised or required. The local `/mcp` door and, once verified and
released, `/mcp/all` are the client path. An AI token can never open the page or manage a group.

## Local `/mcp` — the local AI door

`POST http://127.0.0.1:<port>/mcp` with `Authorization: Bearer <the 64 hex characters in
<data>/token>`:

- MCP `2025-06-18` over streamable HTTP; stateful MCP session (SSE + JSON answers); no
  `Mcp-Session-Id` header; requests without the install token are `401` before the body is read;
  body cap 8 MiB. `<port>` is in `<data>\device.port` (`18090` on published canary builds; compiled
  default `7737`).
- The AI surface is the lean **core profile** (38 tools: Task API, browser actions incl.
  `browser.click`/`browser.type`/`browser.screenshot`/`browser.close`, terminal core,
  `runs.exec/status/list/get`, files, memory core, `state.get`, `host.facts`, `screen.capture`).
  The **full profile** (per AI credential via the profile switch; the one-button **连接 AI** path uses the core default) adds 19 management tools
  (`forward.*`, `monitor.*`, `plugins.list/inspect/logs`, `system.*`, `journal.*`, `host.restart`,
  `browser.shutdown`). Seven operator-only/internal tools — `txn.begin`/`txn.commit`/`txn.abort`,
  `browser.cast` and `plugins.add`/`plugins.remove`/`plugins.restart` (2.2.15 A3: plugin install
  runs unsandboxed code as the device user) — are never advertised to AI and **AI doors refuse
  them at call time with JSON-RPC `-32602`** before any task or transaction and before any target
  audit row (`/mcp` writes no audit row; `/mcp/all` records the refused attempt only in the
  gateway's caller-side audit); a page-minted fleet token gets the default scope of the 57
  advertised tools (the 64-tool registry except these seven). Profiles and the token's `tools`
  allowlist filter `tools/list` only (list-only: authorization is unchanged for non-internal
  tools); the 38/19/7 split (57 advertised) is pinned by
  `AI_CORE_TOOLS`/`AI_FULL_TOOLS`/`AI_INTERNAL_TOOLS` in `device/device/src/operator/access.rs`
  (64-tool registry).
- **AI doors get shaped answers; page and legacy doors stay raw.** Image blocks, output
  paging/caps and shaping arguments apply only to the install-token `/mcp` and fleet-token
  `/mcp/all` callers; `/api/local/mcp`, `/api/group/mcp`, legacy/grant/principal doors and plugin
  tools receive raw capability arguments/answers and keep the page's `txn` flow.
- **Images and output caps:** `browser.screenshot`/`screen.capture` return image blocks (default
  512 KiB PNG / 1280 px longest side; `full` 8 MiB / 4096 px on local `/mcp` only, refused before
  capture over `/mcp/all`; `format:"json"` fallback; oversized PNG headers refused before pixel
  allocation). `files.read`, `runs.exec`, `terminal.read` and `browser.eval` default to 64 KiB and
  accept an explicit page up to 1 MiB per call on local `/mcp` (`cursor`/`max_bytes`,
  `max_output_bytes`, `limit`), marked `truncated` with cursor/`next` metadata. Over `/mcp/all`
  pages clamp to 128 KiB raw text / 640 KiB base64 / 96 KiB terminal with a note and reachable
  `next` hints; an answer over the 1 MiB mesh frame becomes a structured `answer_too_large` tool
  error. `runs.exec` over-cap output is not retained (`next: null`, redirect-to-file note, no
  re-run hint; past runs not paged); `files.read` refuses a file >1 MiB instead of paging it;
  `terminal.read`'s default page cuts on a UTF-8 boundary. Detail:
  [CONNECT-MCP.md](CONNECT-MCP.md).
- `initialize.clientInfo.name/version` is captured per stateful session (or per token+caller on
  `/mcp/all`, last initialize wins) and carried as attribution on audit/events/Access; never
  identity or policy.
- Calls bind to a Task (current task, explicit `_meta.summrise.task`, session inheritance, or an
  auto ad-hoc task); `_meta.summrise.plan_step` maps a Call to a step. No `txn` argument is sent by
  new clients.
- Streaming/event behavior: `notifications/cancelled`, request abort and stream close cancel the
  in-flight Call and pending approvals immediately; the Task is marked `ai_detached` (resumable)
  and shown as `AI 已断开` on the page; reconnect with the same holder resumes the Task.
- The page's **MCP access** card / **Fleet → Access** shows the endpoint, token path, client
  configuration and the AI clients/policy/profile/token controls. Client contract:
  [`CONNECT-MCP.md`](CONNECT-MCP.md).

Minimal check from the machine:

```bash
TOKEN="$(cat <data>/token)"
curl -sS -X POST http://127.0.0.1:<port>/mcp \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'
```

The Task flow (`initialize` → `task.begin` → call → `task.end`) is in
[`CONNECT-MCP.md#a-quick-check`](CONNECT-MCP.md#a-quick-check).

## Local `/mcp/all` — the group AI door

`POST http://127.0.0.1:<port>/mcp/all` on a joined machine with a fleet token (`srm_…`): fleet
tokens only (a page grant, install token or legacy host grant is refused). The calling machine
resolves the target from the call's `device` argument (optional only when the token names one
machine) and makes **one direct mesh hop**; the target verifies caller membership, token record
and hash from its own merged group state, epoch, explicit machine list, tool scope, destructive
consent and expiry, then audits. `tools/list` is standard MCP and has no selector argument: a
multi-machine token's plain `tools/list` lists the gateway's own catalogue when its device is in
scope, otherwise the first in-scope machine's catalogue (2.2.5, F4); `tools/call` still requires
`device` for a multi-machine token. No aggregate/router/relay authority sits in between. Stateless
between calls: in-flight calls are cancelled on channel close, but there is no persistent
connection to mark a between-call disconnect; `last_activity_ms`, idle TTL and explicit operator
end cover that documented limit. Tasks bind per holder (token + caller). The hostless transport (merged at `5ef77ce9`) and the final Task API and lean profiles (`211a5973`, candidate HEAD `d4eef5d6`) shipped from the 2.2.1 canary (release commit `339c84de`) and are current in 2.2.15; the hostless cutover was executed on 2026-12-20 and acceptance is **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN on 2026-12-20).

## Page-only channels (never AI endpoints or tools)

- **Approvals:** `GET /api/local/approvals?task_id=`, `POST
  /api/local/approvals/:id/decision {decision:"allow_once"|"deny"}`, `GET|POST
  /api/local/approvals/policy`. Only the target's loopback + same-origin page decides; page
  presence is derived from active local `/events` SSE connections (no `/api/local/presence`
  heartbeat); pending approvals cancel on caller disconnect, task end/pause/handover or page close.
  Group pages see waiting/result read-only; there is no group decision route.
- **Operator controls:** `GET /api/local/operator`; `POST /api/local/operator/pause`; `POST
  /api/local/operator/calls/:trace/cancel`; `POST /api/local/operator/tasks/:task_id/takeover`;
  `POST /api/local/operator/tasks/:task_id/handback`; `POST
  /api/local/operator/tasks/:task_id/end`; `POST /api/local/operator/tasks/clear-tests {}` (2.2.19:
  clears only ended release/acceptance probe records from the retained task list; running probes
  and real tasks stay). Local page only; no remote/group route.
- **Observation (shipped in the 2.2.1 canary: `b92ee814` local, `4f9ce13d` group):**
  `GET /api/local/observe?task=<task_id>[&session=<session_id>]` SSE pushed by source events
  (terminal output notifier, existing-browser screencast frames, live-run watch, process
  journal; ≤2 fps coalesced, unchanged frames omitted) and
  `GET /api/group/observe?device=<64-hex>[&task=<task_id>[&session=<session_id>]]` bridged from
  the `observe.follow` long-lived mesh `Kind::Stream` (member + epoch admitted, then re-checked on
  the merged canonical view; a carried proof naming the caller's removal is refused
  `not_a_member`; each pushed event rides
  `{"observe_stream":{"v":1,"seq":n,"event":"observe.*","data":{...}}}`; pre-open
  refusal is one `Kind::Res` error). Target pushes frames
  (`observe.ready`/`frame`/`approval`/`session_end`/`lagged`/`end`), plus with no task filter the
  read-only task summaries `observe.tasks` (initial) / `observe.task` (on change; ≤32 tasks; never
  holder/credential/client); `GET /api/group/tasks?device=` is a bounded reconnect-only fallback
  read. Subscriber close stops the producer; queue 32 + `observe.lagged`. Pre-open refusals
  before the first SSE byte: `404 task_unknown`, `409 task_ended`, `409 task_handed_over`, `404
  observe_unknown_session`, `503 observe_limit` (`Retry-After: 2`), `503 audit_unavailable`;
  unknown/extra params are `400 invalid_request`; `session` requires `task`. Caps: 8 connections
  process-wide, 4 per task, 16 observed sessions; terminal 80 lines/16 KiB, browser JPEG/PNG
  ≤512 KiB and ≤1920×1200, run tail 16 KiB. Read-only; no input/write/resize/close; not a tool
  or Call record; nothing persisted; Files/Screen never observed; one
  `observe.started`/`observe.stopped` audit row per lease; no 500 ms `observe.read` polling and
  no `/api/local/presence` heartbeat.
- **Page reads (boot/reconnect only, not polled):** `GET /api/local/tasks`, `GET
  /api/local/tasks/:task_id`, `GET /api/local/clients`; `GET /api/group/tasks?device=` is
  reconnect fallback only (remote discovery is pushed by `observe.follow`).
- **Live channel:** the page has one `/events` SSE; task/call/approval/operator/handover/observe
  updates arrive as events; no periodic timer polls task lists, approvals, presence or
  observation.

## Checks that define "working"

For the current local door, on the machine:

```bash
# no bearer -> 401 before the body is read
curl -s -o /dev/null -w '%{http_code}\n' -X POST http://127.0.0.1:<port>/mcp \
  -H 'content-type: application/json' -d '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'

# with the install token -> tools/list answers the advertised AI profile
TOKEN="$(cat <data>/token)"
curl -sS -X POST http://127.0.0.1:<port>/mcp \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'
```

The local page must load on `http://127.0.0.1:<port>/` with no retired public origin request, no
sign-in and no public console; the page bridge and the AI-operations states are exercised by
`npm run gate:local` in `device/console-page/web` (8 legs since 2026-12-28: local, home, states, layout,
access, update, devices, en; the 2.2.18 gate evidence is
`/home/zss/lf-evidence/foolproof-pages-20261228/gate-local/`; the 2.2.14/2.2.15 workbench legs and
screenshots are historical evidence; the earlier baseline legs and the real-device leg are
supporting evidence only). Acceptance rows for Task API, approvals, observation, pause/takeover/handover and
the page are in [`design/2026-12-19-final-ui-mcp-acceptance.md`](design/2026-12-19-final-ui-mcp-acceptance.md)
and are a closeout record (local `PASS`/`PARTIAL`, `[R]` rows NOT RUN; overall **PARTIAL / NOT RELEASABLE**; the 2.2.1 canary did not re-verify any row). Hostless M1–M8/S5, the real test-group pilot and the
`Local` cutover were separate release gates; the cutover was executed on 2026-12-20 and the
external pilot remains pending (OWNER B4).

## Legacy and retired

- **`mcp.saisi.online`, `console.saisi.online`, the hub-entry `/mcp*` doors** — retired; the DNS/
  vhost remain only as transitional legacy until the canary proves. Do not configure clients
  against them.
- **2.2.0 host role and private listener** — retained only for 2.2.0 rollback/history; the
  hostless group has no host service, port, address or per-device route, and never reads the 2.2.0
  control store as authority. Hostless targets refuse legacy console/root/subkey grants
  (`legacy_grant_refused`); old `group-client.json`, `control/` and `group.json` are not authority.
- **`txn.*` and legacy approval/transaction codes** — internal legacy machinery only; never
  advertised to AI, never shown on the page, no aliases into Tasks, no old-client compatibility.
- **The old Connect sheet, hub-entry token lists and five-destination console** — gone with that
  page; the current page exposes MCP access (avatar menu and Fleet → Access).

See [`CONNECT-MCP.md`](CONNECT-MCP.md) for the client contract and [`ARCHITECTURE.md`](ARCHITECTURE.md)
for the runtime map.
