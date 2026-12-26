# Connecting an AI client

> **2026-12-26 update (current canary `v2.2.14`; rollback `v2.2.13`, with 2.2.12, 2.2.11, 2.2.10,
> 2.2.9, 2.2.8, 2.2.7, 2.2.6 and 2.2.5 also retained).** `v2.2.14` is the read-only desktop AI
> workbench release: the local page's AI 工作台 is now a read-only observation desktop (320px
> operations sidebar, main Run/Browser/Terminal window, live strip of up to three other running
> tasks, execution film, Dock, 窗口总览, follow/pin, failure/disconnect/idle); it renders no
> pause/resume, approve/reject, approval cards, takeover/handback, end, cancel or retry control and
> no screen/mouse/keyboard input. **The MCP contract in this document is unchanged:** the Task
> API, approval policy, pause, takeover/handover, handback and end routes remain for compatibility,
> explicit `ask_tools` policies and rollback, and the supported default keeps `ask_tools` empty
> with browser actions allowed (routine calls run without a per-call confirmation; a policy that
> lists `ask_tools` parks a call until timeout because the page has no approval card).
> `GET /api/local/tasks` adds additive local-page-only `failures`, `last_tool` and `active_call`;
> `task.list` and MCP summaries are unchanged; no protocol/tool-profile change, group-state/data
> layout migration, dependency or DSH restart; active tokens unchanged. Hub on 2.2.14 `role: node`,
> group `Local` 3/3; 9VH/84T on 2.2.14 with `<install>\data` preserved and `previous=2.2.13`.
> Evidence: `/mnt/build/lanes24/lf-evidence/2.2.14-release/`; page design
> `docs/design/2026-12-26-desktop-workbench.md`.

> **Prior update (2026-12-25, current canary `v2.2.13`; rollback `2.2.12`; `2.2.11`, `2.2.10`,
> `2.2.9`, `2.2.8`, `2.2.7`, `2.2.6` and `2.2.5` also retained).** The hostless cutover was executed on
> 2026-12-20 and the own fleet door is the hostless hub's `http://127.0.0.1:7737/mcp/all` (a fleet
> token names an explicit machine list). **2.2.13 is an AI-call/desktop coordination follow-up:**
> captured `runs.exec` output is decoded with the active Windows console output code page (CP936
> and PowerShell CLIXML no longer mojibake; the recorded result, previews, replay, `runs.status` and
> the Run window share the decoding); a running `runs.exec` is attributed to its task at accept
> time and its output follows live in `runs.status` and the desktop Run window; a
> `server/discover` protocol-era probe is answered `-32601` without an Activity refusal row. No MCP
> protocol/tool-profile change, group-state/data-layout migration, new dependency or DSH restart;
> existing tokens are unchanged. **2.2.12 is the prior Activity-diagnostics and token-scope
> release:** group audit rows add `credential_name`, `error_kind`, `run_id` and `exit_code`; Activity
> shows duration, token name, failure/refusal reasons and run id, and loads older pages through
> `GET /api/group/audit?limit=200&before_ms=`; Access shows token tool scope against the 60-tool
> default and warns on stale mint-time snapshots; new fleet tokens default to the 60 AI tools without
> the four internal controls. **2.2.11 is a task/session-cap and
> automatic-task rotation release:** a Task may attribute at most 128 Sessions (was 32); a bare
> session-creating call on a full current automatic task retires it as `expired` and continues in a
> fresh automatic task, while explicit/inherited/paused/handed-over/in-flight tasks keep
> `too_many_sessions` naming the limit. `task.status`, `task.list` summaries and task events carry
> additive `session_limit`; the page shows `Sessions N/128` with near/full guidance and an end entry
> at the cap. **2.2.10 and 2.2.9 are page-only follow-ups:** 2.2.10 maps an executed failure
> (`executed_failure` on a live `call.denied`) to `Failed` while approval/policy denials stay
> `Denied` and pause/end/handover refusals stay `Refused`; 2.2.9 gives one `运行 #N` tab per
> execution, compact Run tabs, an honest running-call note and newest-first flat AI-ops feeds with
> top follow. **2.2.8 completed the approved page design. 2.2.7/2.2.6 were page follow-ups; F4
> fixed in 2.2.5:** standard MCP `tools/list` cannot carry a machine argument, so a multi-machine
> token without `arguments.device` lists the gateway's own catalogue when its device is in scope,
> else the first in-scope machine's; `tools/call` still picks the target with `arguments.device`,
> now advertised as an `enum` of in-scope machine ids. `params.arguments.device` on `tools/list`
> still chooses another machine's catalogue. **Routine calls execute by default:** `ask_tools`
> defaults to empty, so terminal/files/runs/browser calls run without a per-call approval card;
> token scope / `allow_destructive` remains the authorization gate, an operator-configured
> `ask_tools` or `browser_actions=ask` still asks on the target local page (`允许一次`/`拒绝`), and
> every call stays audited and visible. The local page defaults to English with a 中/EN switch. F1
> (group/direct call deadline unit mismatch) was fixed in 2.2.4 (`c73f1aa6`) and verified on the
> real 84T gate; F3 is an open follow-up; acceptance was executed on 2026-12-20 and operator-signed
> as **accepted canary, PARTIAL / WAIVED** (R-3 NOT RUN; waivers in
> `/mnt/build/lanes24/lf-evidence/acceptance-20261220/REPORT.md`). See
> `docs/design/2026-12-18-mcp-api.md` §6 and `docs/RELEASE.md`. On `tools/call` pass
> `arguments.device` alongside the tool arguments; a standard `tools/list` needs no selector. The
> 2.2.4 and earlier records below are retained as history where they differ.

**Status: final client contract, shipped in the operator-directed `v2.2.1` canary; final code
`211a5973`, candidate HEAD `d4eef5d6`, release commit `339c84de` with tag `v2.2.1` (release
`489217009`).** The design home is
[`design/2026-12-18-mcp-api.md`](design/2026-12-18-mcp-api.md) (rewritten under operator decision
D11; earlier annotations are superseded background). Decisions D1–D11 are in
`/mnt/build/lanes24/lf-evidence/final-ui-mcp/design/DECISIONS.md`; acceptance rows are in
[`design/2026-12-19-final-ui-mcp-acceptance.md`](design/2026-12-19-final-ui-mcp-acceptance.md)
(closeout record: local rows `PASS`/`PARTIAL`, `[R]` rows `NOT RUN`, overall **PARTIAL / NOT
RELEASABLE**; the canary did not re-verify any row). The hostless group base merged to `main` at
`5ef77ce9` is included in the 2.2.1 canary, but the hostless migration/cutover (R-2/S5) was
**not** executed; vm2 stays in legacy host mode and `v2.2.0` (`b4bf79e1`) remains in history with
its mirror/assets for rollback. Current state:
[status document](design/2026-12-17-local-first-status.md), [RELEASE.md](RELEASE.md).

There is no public MCP origin and no operator sign-in. An AI client on a Summrise machine talks to
a **localhost** endpoint on that machine with an AI-client token. The page and the AI share one
language: **Task / Plan / Step / Call / Client / Holder**. `txn` is never shown to the AI or the
page.

## The doors at a glance

| Door | Where | Credential | Reaches | Role |
|---|---|---|---|---|
| `POST /mcp` | local device, `http://127.0.0.1:<port>/mcp` | install token (`<data>/token`) | this machine | **AI endpoint**; stateful MCP Streamable HTTP session (SSE + requests + `notifications/cancelled`) |
| `POST /mcp/all` | local device gateway → one direct mesh hop to the target | fleet token (`srm_…`) only; target verifies caller, token hash, epoch, scope and list | the machines the token's explicit non-empty list names | **AI endpoint**; stateless between calls; `device` chooses the target |
| `POST /api/local/mcp` | local device, same-origin page | none (loopback + same-origin gate) | this machine, for the page's tabs | **page bridge**; not an AI endpoint, never auto-tasked |
| `POST /api/group/mcp` | local page group proxy → one direct mesh hop | none from the page; caller device signs a short-lived page caller grant | group machines for the page's remote tabs | **page proxy**; not an AI endpoint |
| `/api/local/*`, `/api/group/*` | local device page surface | loopback + same-origin page gate; group member/epoch checked | page state, approvals, observation, operator controls | **page only**; never MCP tools; AI tokens cannot call them |

Retired and not part of the product: the public console (`console.saisi.online`), the public MCP
hostname (`mcp.saisi.online`), the hub-entry page/routes and per-device host doors. The 2.2.0 host
role and its private listener are retained only for 2.2.0 rollback/history.

## The local door (`POST /mcp`)

`POST http://127.0.0.1:<port>/mcp` is this machine's AI-client door. It serves the device's own MCP
surface — built-in tools plus running plugin tools — behind the same authorization and audit.

```http
POST http://127.0.0.1:<port>/mcp
Authorization: Bearer <the 64 hex characters in <data>/token>
Content-Type: application/json
Accept: application/json, text/event-stream
```

- **Port and token.** `<port>` is the value in `<data>\device.port` (e.g. `18090` on published
  canary builds; compiled default `7737`). `<data>/token` (default `C:\ProgramData\Summrise\token`)
  is the install token: 64 hex characters, protected to the service account and administrators,
  read at startup. Treat it as this machine's password: the page never prints it, and it must not go
  into a URL, repository, shell history or screenshot.
- **Transport.** MCP `2025-06-18` over streamable HTTP; JSON answers, no `Mcp-Session-Id` header;
  requests without the install token are refused `401` before the body is read; body cap 8 MiB.
  The MCP session is stateful: the server tracks the session/stream, honors
  `notifications/cancelled`, and treats stream/request close as caller disconnect (§6).
- **`initialize` captures `clientInfo`.** `clientInfo.name` / `version` are recorded on the
  session (or on `/mcp/all`, per token record + caller; last `initialize` wins) and appear as
  `client_name` / `client_version` on audit rows, Call/Task events and the page's AI clients list.
  They are display attribution only — never identity proof and never a policy key. Fallback: token
  name or `本机 AI`.
- **`tools/list` is the advertised AI profile.** The core profile (38 tools) is advertised by
  default; a credential switched to the **full** profile on the Access page also sees management
  tools. The token's `tools` allowlist filters the list too. `txn.*` is never advertised and is
  refused at call time on AI doors (§4). On `/mcp/all`, a multi-machine token's standard
  `tools/list` (no `arguments.device`) lists the gateway's own catalogue when its device is in
  scope, otherwise the first in-scope machine's catalogue (2.2.5, F4); pass
  `params.arguments.device` to list another machine's catalogue.
- **What the install token authorizes.** Standing permission for this machine's tools, including
  destructive ones, and for the core/full profile the credential is assigned. It does **not** waive
  approval: a Call that hits the confirmation policy still creates a pending approval decided on
  this machine's local page (§7). It does not grant page access or admin rights.

## Task API — the way new clients work

New clients use only the Task API. There is no legacy `txn.*` path, no alias mapping and no
old-client compatibility goal.

| Tool | Arguments | Answer / behavior |
|---|---|---|
| `task.begin` | `title` (required, one line 1..=200), `plan?` (≤12 steps, each `{title}` 1..=80; bare strings accepted, objects always returned), `key?` (idempotency key scoped to the holder), `idle_timeout_ms?` (5 min..2 h, default 30 min); on `/mcp/all` also `device?` | `{task_id, state:"running", started_at_ms, plan}`. The task lands on the target machine; holder = calling AI client (token + caller). Repeating `begin` with the same `key` and same title/plan returns the same task. Becomes the connection's/holder's current task. |
| `task.update` | `task_id`, `title?`, `plan?` (at least one; `plan: []` clears) | `{task_id, state, title, plan, current_step}`; holder only, while running; audited. |
| `task.end` | `task_id`, `outcome: "completed"\|"aborted"`, `reason?` (≤200) | Receipt `{task_id, state, started_at_ms, ended_at_ms, calls, failures, refusals, approvals, sessions, duration_ms}` plus `browser_pages: {closed, kept, failed}` when the task-end browser sweep ran. Ends the task and its call permission; closes the task's browser pages (each page that really closed is announced as a closed `task.session`; kept/failed pages stay open and are reported honestly in `browser_pages`), keeps terminal Sessions and Runs for the operator. Ended task → `task_ended`. |
| `task.status` | `task_id` | State, title, plan, current step, sessions (each `{id, kind, tool, state, started_at_ms, holder, target?}`; `kind` is `terminal`, `browser` or `run`, and `target` is the page target or run id), `session_limit` (the per-task attribution cap, 128), counters, `last_activity_ms`, `idle_expires_at_ms`, `ai_detached`/`detached_at_ms`, `paused`. Read-only for the holder. `task.list` summaries and task events carry the same additive `session_limit`. |
| `task.list` | `limit?` | The caller's own tasks, newest first; recovery after disconnect or context loss. |

**Runs and browser pages are task Sessions (committed: `31573057`, `4d7f3639`).** `runs.exec` under
a task (explicit, inherited or auto) attributes the run it created, replayed or stopped to that
task before the Call is reported, whatever the run's exit status, as Session `run:<run id>`
(`kind: "run"`, `target`: run id, tool `runs.exec`); replaying a run the task already holds is
idempotent and emits no duplicate `task.session`. `task.end` keeps run Sessions (it does not kill
the run). Browser pages are `browser:<target>` task Sessions and close on task end as above.
`browser.shutdown` applies the same holder + strict task attribution to every live target and
ownership row: a foreign holder → `session_not_owned`; a task-owned page/row requires that exact
task (a task-bound caller cannot destroy machine/legacy pages or another task's pages; a
task-less AI caller is refused while any task-owned page/row exists; operator Panel/Console doors
still continue a task's pages).

**Session quota and automatic-task rotation (2.2.11).** Each Task may attribute at most
`MAX_TASK_SESSIONS = 128` Sessions (`terminal.create`, `browser.open`, `runs.exec`; closed
records remain counted). When a bare AI call that creates a session resolves to its current
task, that task is `origin=auto`, running and unpaused, has reached the per-task limit, and
has no call in flight, the device retires the full task only after the new call has passed
authorization, schema/semantic validation, audit preflight and any approval gate: the old
task expires (`task.expired` event plus a synthetic `task.expired` audit row, state
`expired`, reason naming the 128-session limit), its open browser pages are closed and
announced as closed `task.session` rows, and its terminals/runs stay for the operator; the
call then runs in a fresh automatic task. A malformed or denied call rotates nothing. An
explicit `_meta.summrise.task`, a named/inherited session task, a paused or handed-over task,
or a task with an in-flight call still refuses `too_many_sessions` (data `max`; message says
to end the task and begin a new one). The AI-ops page shows the task's count against
`session_limit`, warns from 80% (103/128) and at the cap gives a full notice with an end
entry on the local page; automatic tasks explain that the next session call rotates,
explicit tasks that they must be ended and a new one begun.

**Target routing on `/mcp/all`.** `task.begin` with explicit `device` resolves within the token's
explicit machine list; omitted → the gateway's own device if it is in scope, else the token's
single in-scope machine, else `-32602` ambiguous. `task.update`/`task.end`/`task.status` route by
the task id's 16-hex device prefix when `device` is omitted; an explicit `device` must resolve to
that same machine; a prefix matching zero or several in-scope machines is `task_unknown` (never
guessed). `device` is not a base `task.*` field on `/mcp`. For `tools/list`, which has no business
arguments in standard MCP, a multi-machine token without `arguments.device` lists the gateway's
own catalogue when its device is in scope, otherwise the first in-scope machine's catalogue
(2.2.5, F4); an explicit `arguments.device` still selects another machine's catalogue. A
non-list call without `device` on a multi-machine token remains `-32602` ambiguous.

**Call binding (Q1 = C).** Calls carry task context:

- **Current task.** On `/mcp` the current task is per MCP connection; on stateless `/mcp/all` it is
  per holder (token record + caller) — the last `task.begin` for that holder wins, with no
  cross-caller bleed. `task.begin` sets it; calls omit `_meta.summrise.task`.
- **Explicit `_meta.summrise`.** `{"task": "<task_id>", "plan_step": <0..n-1>}`; explicit `task`
  always wins over the current binding. `plan_step` maps the Call to a plan step (one step may
  contain several Calls). Malformed `_meta.summrise` (non-object, unknown key, wrong type) is
  JSON-RPC `-32602`; a valid task with a bad step is tool-level `plan_step_invalid`.
- **Session inheritance.** A call naming a Session belonging to a task inherits that task; an
  explicit task that conflicts with the inherited one → `task_session_mismatch`.
- **Auto ad-hoc task.** A bare call with no task context creates an ad-hoc task for that
  connection/holder (`origin: "auto"`; title derived server-side from the first tool + scrubbed
  argument summary; no plan; default 30-min idle timeout) and binds subsequent calls to it until an
  explicit `task.begin`/`task.end` or expiry. The page marks auto tasks as auto/no-plan. A
  full automatic task rotates to a fresh one on the next bare session-creating call (see
  "Session quota and automatic-task rotation" above); explicit and inherited tasks do not.
- **Strict mode.** `task_required` exists only in an optional strict mode; it is not the default.
- **Errors.** Unknown/evicted → `task_unknown`; ended → `task_ended`; foreign holder →
  `task_not_owned`; paused → `task_paused`/`operator_paused`; handed-over → `task_handed_over`;
  foreign Session → `session_not_owned`; plan issue → `plan_step_invalid`; capacity →
  `too_many_tasks`; a Task at its 128-session attribution limit → `too_many_sessions` (data
  `max: 128`; bare automatic session-creating calls rotate instead of refusing).

**States and limits.** States are exactly `running`, `handed_over`, `completed`, `aborted`,
`expired`; `paused` and `ai_detached` are flags on `running`. Live tasks share the working
capacity (20) with a per-holder cap of 8; ended tasks are retained (64, oldest evicted →
`task_unknown`). Idle expiry 30 min default (optional `idle_timeout_ms` [5 min, 2 h]) is
last-resort cleanup; paused and handed-over tasks are excluded. A Task holds at most 128 session
attributions; a bare session-creating call on a full automatic task rotates to a fresh task as
above. A device restart loses live tasks, sessions, pending approvals and handover; old ids
answer `task_unknown`; no resurrection.

## AI tool profiles and the built-in catalogue

The device registry declares built-in tools in **15 capability groups** (`task`, `browser`,
`terminal`, `runs`, `files`, `memory`, `monitor`, `system`, `host`, `screen`, `forward`, `state`,
`journal`, `plugins`, and the internal `txn` group). The **AI surface is lean**:

- **Core profile (default, 38 tools):** `task.begin/update/end/status/list`;
  `browser.open/navigate/eval/click/type/screenshot/close/list`;
  `terminal.create/write/read/resize/close/list/screen/goal`; `runs.exec/status/list/get`;
  `files.read/write/mkdir/list`; `memory.append/update/delete/search/list/export`;
  `state.get`, `host.facts`, `screen.capture`.
- **Full profile (optional, per AI credential on the Access page):** adds 22 management tools —
  `forward.add/remove/list`; `monitor.add/remove/list/probe/status`;
  `plugins.add/remove/restart/list/inspect/logs`; `system.process_list/process_kill/net_test`;
  `journal.get/read/day`; `host.restart`; `browser.shutdown`.
- **Never advertised to AI (4 internal tools):** `txn.begin`, `txn.commit`, `txn.abort` and the
  page's `browser.cast`. The 64-tool registry is exactly 38 core + 22 full-only + 4 internal
  (`AI_CORE_TOOLS` / `AI_FULL_TOOLS` / `AI_INTERNAL_TOOLS` in
  `device/device/src/operator/access.rs`; the page's `GET /api/local/clients` `profiles` table is
  the same split). **AI doors refuse the four at call time with JSON-RPC `-32602`** — the message
  names the tool and points at the advertised tools / Task API / operator page — before any task
  or transaction is created and before any target-side audit row (`/mcp` writes no audit row for
  the refusal; on `/mcp/all` the gateway records the refused attempt in its own caller-side
  audit); they are not callable on AI doors even if authorization alone
  would allow the token. A fleet token minted from the page gets the default scope of every static
  registry tool except the four (60 tools); the four are in no AI profile either. The page bridge,
  the local page and legacy/grant/principal doors keep internal paths; `txn` never appears on the
  page, no aliases map `txn.*` to Tasks, and there is no old-client compatibility.
- **Profiles filter `tools/list` only**, never authorization; the token's `tools` allowlist also
  filters the list. A non-internal tool not listed for a profile still follows existing
  authorization if called (list-only semantics, by design). Internal tools are not advertised at
  all.
- **AI doors get shaped answers; the page and legacy doors stay raw.** Image blocks, output
  paging/caps, `next` hints and the shaping arguments (`full`, `format`, `cursor`, `max_bytes`,
  `max_output_bytes`) apply only to AI callers — the install token on `/mcp` and fleet-token
  holders on `/mcp/all`. The local page (`/api/local/mcp`), legacy/grant/principal doors, legacy
  VM/group page doors and plugin tools receive the raw capability arguments and raw answer exactly
  as before, so the page's Screen/Browser/Files parsers and the page's `txn` flow are unchanged.
- **Names:** canonical dotted names are advertised; flattened spellings may at most be accepted
  silently for robustness and are never advertised twice. `/mcp/all` does not advertise duplicate
  flat aliases. Verify the real client's name handling before relying on aliases.

Capability groups and what they do (the Tools tab lists the authoritative schema of every tool the
machine advertises):

| Group | Tools (names) | AI profile | Notes |
|---|---|---|---|
| `task` | `task.begin`, `task.update`, `task.end`, `task.status`, `task.list` | core | Task API; exempt from the legacy working-transaction gate |
| `browser` | `browser.list`, `browser.open`, `browser.navigate`, `browser.eval`, `browser.click`, `browser.type`, `browser.screenshot`, `browser.close`, `browser.cast`, `browser.shutdown` | core (browser actions/screenshot/close/list/open/navigate/eval/click/type); `browser.shutdown` full; `browser.cast` internal, never AI | one headless Chrome; first call starts it; screenshot returns an image block (default 512 KiB / 1280 px; `full` 8 MiB / 4096 px local `/mcp` only, refused over `/mcp/all`); `click {selector, button?}` and `type {selector, text, submit?}` take optional `target` |
| `terminal` | `terminal.create`, `terminal.write`, `terminal.read`, `terminal.resize`, `terminal.close`, `terminal.list`, `terminal.goal`, `terminal.screen` | core (terminal core subset; exact membership pinned by the registry profile table) | terminal Session = PTY/SSH/serial; `terminal.write`/`runs.exec`/`files.write`/`files.mkdir`/`host.restart` ask by default; `terminal.read` default page 64 KiB on a UTF-8 boundary, explicit `limit` up to 1 MiB local / 96 KiB over `/mcp/all` |
| `runs` | `runs.exec`, `runs.status`, `runs.list`, `runs.get` | core | a Run is not a PTY; output default 64 KiB, explicit `max_output_bytes` up to 1 MiB local / 128 KiB over `/mcp/all`; over-cap output is not retained (`next: null`, redirect to file, no re-run hint); history keeps previews only, past output not paged |
| `files` | `files.read`, `files.write`, `files.mkdir`, `files.list` | core | read default 64 KiB, paging with `cursor` / `max_bytes` up to 1 MiB local (128 KiB text / 640 KiB base64 over `/mcp/all`); a file >1 MiB is refused, not paged; writes/mkdir ask by default |
| `memory` | `memory.append`, `memory.update`, `memory.delete`, `memory.search`, `memory.list`, `memory.export` | core (memory core subset; exact membership pinned) | device-local memory store |
| `monitor` | `monitor.add`, `monitor.remove`, `monitor.list`, `monitor.probe`, `monitor.status` | full | up to 16 watched targets |
| `system` | `system.process_list`, `system.process_kill`, `system.net_test` | full | process inspection/kill, TCP test |
| `host` | `host.facts`, `host.restart` | `host.facts` core; `host.restart` full | host facts; restart through the launcher |
| `screen` | `screen.capture` | core | device screen capture via the helper; returns an image block (default 512 KiB / 1280 px; `full` 8 MiB / 4096 px local `/mcp` only, refused over `/mcp/all`), refused honestly when the helper/screen is unavailable |
| `forward` | `forward.add`, `forward.remove`, `forward.list` | full | local relay rules through SSH |
| `state` | `state.get` | core | device state document and health |
| `journal` | `journal.get`, `journal.read`, `journal.day` | full | reads this machine's record |
| `plugins` | `plugins.list`, `plugins.inspect`, `plugins.add`, `plugins.remove`, `plugins.restart`, `plugins.logs` | full | plugin host management |
| `txn` | `txn.begin`, `txn.commit`, `txn.abort` | **never advertised; refused on AI doors (`-32602`)** | internal legacy machinery only; page bridge/page/old tests; no aliases into Tasks; not shown on the page |

**Images and caps.** `browser.screenshot` and `screen.capture` return MCP **image content blocks**
(base64 inside the protocol; no base64 JSON in model text) plus a small JSON metadata block
(`mime`, `bytes`, `width`, `height`, `full`, `scaled`, `truncated`, `next`, plus `original` when
scaled). The default AI-facing cap is **512 KiB PNG / 1280 px longest side**; `full: true` opts
into **8 MiB / 4096 px** on **local `/mcp` only**; `format: "json"` returns a single JSON text
block for non-vision clients; a capture that cannot fit is refused honestly. Over `/mcp/all`,
`full: true` is refused **before the capture runs** (tool error naming the 1 MiB group mesh
frame; use the default capture or the target's local `/mcp`); a scaled default capture carries a
note and no `full` next step. PNGs are decoded only when over the cap; the IHDR dimensions are
guarded before any pixel allocation (>40,000,000 px or a decode buffer over 160,000,000 bytes is
refused as over the safe decode limit). `browser.cast` is not advertised to AI.

**Output caps.** `files.read`, `runs.exec`, `terminal.read` and `browser.eval` carry **64 KiB** by
default (`OUTPUT_CAP_BYTES`) and accept an explicit page up to **1 MiB** (`OUTPUT_MAX_BYTES`) on
local `/mcp`: `files.read {cursor, max_bytes}` (plus existing `encoding`; base64 `max_bytes` ≥ 4),
`runs.exec {max_output_bytes}`, `terminal.read` existing `cursor` / `limit` (default 64 KiB when
no `limit`), `browser.eval {max_bytes}`. `files.read` `max_bytes`, `runs.exec` `max_output_bytes`
and `browser.eval` `max_bytes` above 1 MiB (or below 1; a base64 `files.read` `max_bytes` below 4)
are invalid arguments (`-32602`); a `terminal.read` `limit` above the ceiling is clamped to it
(1 MiB local, 96 KiB over `/mcp/all`) with a `note`, and a limit below 1 is invalid. Truncated
answers are `truncated` with the applicable cursor /
`next` hint and byte counts (`bytes` / `returned_bytes` / `cap_bytes` / `available_bytes`);
`terminal.read` carries both `data` and `data_base64`. Text cuts back up to a UTF-8 character
boundary (the default `terminal.read` page included; a `files.read` cursor inside a character
advances to the next boundary); invalid binary terminal bytes are raw-cut (`data` lossy,
`data_base64` exact); base64 `files.read` pages decode independently (`floor(cap/4)*3` raw bytes
per page, `next_cursor` a raw byte offset). Whole-file `files.read` pages at cursor 0 stay one
plain text block; a truncated page is the page text block plus a small JSON metadata block.

- **`/mcp/all` ceilings** (answers ride one 1 MiB group mesh frame): explicit pages above the
  ceiling are clamped, a `note` names the applied cap, and every `next` hint asks for a reachable
  page — **128 KiB** raw text (`files.read` text, `runs.exec` stdout+stderr, `browser.eval`),
  **640 KiB** encoded base64 (`files.read`; 480 KiB raw), **96 KiB** raw `terminal.read` (text +
  base64 copies). Default pages fit; `next` never points at `full`. A target answer that still
  serializes over 1 MiB is not relayed: the gateway answers a structured tool error
  (`isError: true`, `structuredContent.code: "answer_too_large"`, `cause: "frame_limit"`,
  `target`, `tool`, `may_have_run: true`, `frame_bytes`, `frame_limit`, `next_action`, and
  `run_id` when known); the tool may have run — check Activity and, for runs, redirect to a file
  rather than re-running blindly.
- **`runs.exec` never offers a re-run hint.** Output past the cap is not retained: a cut answer has
  `next: null` and a note redirecting the command to a file and `files.read`; the
  `idempotency_key` is never echoed; history keeps redacted previews only (2,048 chars), so past
  run output is not paged. Executed failures keep `isError: true` with capped
  `structuredContent`.
- **`files.read` refuses a file larger than 1 MiB** (`MAX_FILE_BYTES`) rather than paging it;
  `cursor` pages only within a ≤1 MiB file. **`terminal.read`'s default page** backs up to a UTF-8
  boundary so a multi-byte character is not split.

`browser.click` / `browser.type` with an omitted `target` resolve only when exactly one page
target exists for the caller's task/holder; otherwise `target_required` / `target_unknown`.

## Events, connections and interruption

Events and connections are first-class; nothing is detected by polling or a heartbeat.

- **Immediate disconnect/cancel.** On `/mcp` (stateful session) an MCP `notifications/cancelled`,
  request abort or stream close cancels the in-flight Call (`CallControl`: `runs.exec`, approval
  waiter, observation) immediately; pending approvals cancel with no side effect; audit end records
  `cancelled` where observed; a drop guard ensures an allow-vs-disconnect race never invokes after
  the caller is gone. The task stays `running` and resumable with additive `ai_detached: true` +
  `detached_at_ms`, and `task.detached` is published; reconnecting the same holder clears it
  (`task.attached`). The page shows `AI 已断开` immediately for stateful doors; operator controls
  remain available.
- **`/mcp/all` is stateless between calls (documented limit).** In-flight calls are cancelled when
  their channel closes (hostless channel close = caller disconnect; `CallControl` is plumbed through
  the hostless executor, cancel then drain to audit end `cancelled`); between calls there is no
  persistent connection to observe. No false `AI 已断开` is claimed there: `last_activity_ms`,
  idle TTL and explicit operator end cover it.
- **Explicit lifecycle.** AI `task.end`; operator page end/pause/takeover/handback; session close;
  browser pages close on task end; terminals/runs retained. The operator never has to wait for
  idle expiry to stop or steer a task.
- **Resume.** Task, session and approval state survive MCP connection loss; the same holder
  reconnects and continues via `_meta.summrise.task`, `task.list`, `task.status`, `task.begin.key`.
  No automatic retry is performed by the server or assumed of the client.
- **Orphan cleanup and capacity.** Default idle expiry 30 min (optional `task.begin
  {idle_timeout_ms}` in [5 min, 2 h]), renewed by any task-bound call/status; paused and
  handed-over tasks excluded; emits `task.expired`. When task slots are full, the oldest idle
  running task (no in-flight call, not paused/handed-over; prefer auto tasks, idle ≥5 min) is
  evicted with `task.expired` reason `"capacity"` (browser pages closed, terminals/runs kept) and
  new work admitted; if none is evictable → `too_many_tasks`.
- **No polling.** Local observation is SSE pushed by source events; group observation is the
  long-lived `observe.follow` mesh stream; the page has one `/events` SSE and uses bounded reads
  only on boot/reconnect/after unknown. The page countdown is a local UI timer. There is no
  `/api/local/presence` heartbeat: local page presence is derived from active `/events` SSE
  connections.

## Approvals (确认) — target local page only

Authorization and approval are two gates. `Deny` from token scope or group policy can never be
bypassed by approval. A Call that hits `Ask` or the approval policy creates a pending approval on
the **target machine** without executing; the Call waits at most `min(call deadline, 60 s)` (TTL
floor 500 ms).

- **Default policy (next candidate):** `ask_tools` is **empty** — routine terminal/files/runs/
  browser calls execute automatically under the token's scope; browser actions
  (`browser.open/navigate/eval/click/type`) default `allow`; read-only tools never ask (closed
  `READ_ONLY_TOOLS`; adding one is `invalid_policy`). The 2.2.1 canary asked the five tools
  `terminal.write`, `runs.exec`, `files.write`, `files.mkdir`, `host.restart` by default; an
  operator-configured `ask_tools` entry still asks. A missing policy file uses the automatic
  defaults; a corrupt or unreadable file fails closed to the old five tools plus
  `browser_actions: "ask"` (never less asking).
  The operator edits the default or a specific verified credential (`install`, `token:<record>`,
  `principal:<id>`, `grant` — never `clientInfo`) on the Access page: ask tools, browser actions
  `allow`/`ask`/`inherit`, revision CAS. Changes are audited `approval.policy.updated`; the AI
  cannot change the policy; a corrupt policy falls back to built-in defaults (more asking, never
  less).
- **Flow:** `/events` pushes `approval.requested`; the local page shows the `等待确认` card with the
  tool, scrubbed argument summary, session and countdown; the operator clicks `允许一次` or `拒绝`.
  Allow executes **once** with the same exact arguments and returns the result. Deny, expiry,
  disconnect, task end/pause/handover or an absent page is a structured refusal with no side
  effect. Pending approvals cancel immediately on caller disconnect (no 30-min wait) and when the
  last local `/events` page connection closes. There is no always-allow or remembered approval.
- **Only the target's local page decides.** Group member pages see waiting/result read-only; no
  remote approve/deny, no remote pause/takeover, no group route for decisions. The `approval_id` is
  page-only and never sent to the AI.
- **Limits:** 32 pending process-wide, 4 per holder, 4 per task, 10 decisions/s (`429
  rate_limited`), recent ring 32. Page endpoints: `GET /api/local/approvals?task_id=`; `POST
  /api/local/approvals/:id/decision {decision:"allow_once"|"deny"}`; `GET|POST
  /api/local/approvals/policy`.
- **Closed errors:** `approval_denied`, `approval_expired`, `approval_cancelled`,
  `approval_unavailable` (tool-level `isError` + structured payload). Page errors: 404
  `approval_unknown`; 409 `approval_not_pending` / `approval_expired` / `approval_cancelled`; 409
  `policy_conflict`; 400 `invalid_policy`; 503 when audit cannot be written (no change).
  `approval_required` / `-32002` exist only on legacy internal paths, never on new AI flows.

## Observation, pause, takeover and handover — page channels, not AI tools

These are operator channels of the executing machine's local page. Group member pages can observe
remote Tasks read-only and cannot act on them.

- **Observation (read-only subscription; shipped in the 2.2.1 canary: `b92ee814` local,
  `4f9ce13d` group, `05c86bac` review follow-up).** Local page
  `GET /api/local/observe?task=<task_id>[&session=<session_id>]` SSE;
  group `GET /api/group/observe?device=<64-hex>[&task=<task_id>[&session=<session_id>]]` bridged
  from the target's `observe.follow` long-lived mesh `Kind::Stream` (member + epoch admitted,
  then re-checked on the merged canonical view; a carried proof naming the caller's removal is
  refused `not_a_member`; each
  pushed event rides `{"observe_stream":{"v":1,"seq":n,"event":"observe.*","data":{...}}}`
  on the request frame id; pre-open refusal is one `Kind::Res` error). With no task filter the
  stream also pushes the target's read-only task summaries (`observe.tasks` initial,
  `observe.task` on change, ≤32 tasks: task_id/title/state/plan/paused/ai_detached/counters/
  sessions/started_at_ms/updated_at_ms; never holder/credential/client); `GET
  /api/group/tasks?device=` is a bounded one-shot fallback for reconnect/error only. Params are
  strict (unknown/extra → `400 invalid_request`; `session` requires `task`). Before the first SSE
  byte, refusals are JSON: `404 task_unknown`, `409 task_ended`, `409 task_handed_over`, `404
  observe_unknown_session`, `503 observe_limit` (`Retry-After: 2`), `503 audit_unavailable`, `403
  loopback_only`. Frames are pushed from source events — terminal output notifier, existing
  browser's screencast frame notifier (started on first observer, stopped on last; never launches
  Chrome or a side-effect tool), boot-scoped live-run watch, and the process journal
  (task/call/approval/operator events) — then coalesced to ≤2 fps with unchanged frames omitted; a
  maintenance tick only re-checks state and keeps a screencast alive, never emitting a frame;
  reconnect starts with a fresh `observe.ready`. `observe.ready` carries source (`local`/`group`),
  device_id, task_id, state, paused, sessions, pending_approvals, `fps: 2`, `max_frame_bytes:
  524288` and caps (`connections: 8`, `per_task: 4`, `sessions: 16`, `queue: 32`,
  `terminal_lines: 80`, `terminal_bytes: 16384`, `run_bytes: 16384`, `image_bytes: 524288`,
  `image_width: 1920`, `image_height: 1200`). Frames carry task, session, kind, tool, call, client,
  state, seq, at_ms and the frame body; `observe.approval` carries task_id/session_id/call/tool/
  args_summary/state/expires_at_ms; `observe.session_end` carries task_id/session_id/reason;
  `observe.lagged` reports drops; `observe.end` names the reason (e.g. `task_ended`, `task_expired`,
  `handed_over`, `task_removed`, `holder_changed`, `session_end`, `page_closed`,
  `subscriber_closed`, `server_stop`). Terminal text 80 lines/16 KiB; browser JPEG/PNG ≤512 KiB and
  ≤1920×1200; run tail 16 KiB. Caps: 8 connections process-wide, 4 per task, 16 observed sessions
  per connection; queue 32 drops oldest + `observe.lagged`; subscriber close stops the producer;
  one `observe.started`/`observe.stopped` audit row per lease. Strictly read-only: no
  input/write/resize/close, no holder change, not a tool or Call record, no persistence/replay, no
  per-frame audit; Files and Screen are never observed; there is no `/api/local/presence`
  heartbeat. Ends on page close, subscriber close, task end/handover/expiry, session end, holder
  change or device stop. Page consumers: `observeApi.ts` / `observeState.ts` /
  `useTaskObserve.ts` / `useRemoteObserve.ts`. UI label: `只读观察 · 终端会话 #1` / `浏览器会话`;
  no editable cursor/input.
- **Pause.** `POST /api/local/operator/pause {scope:"all"|"task", task_id?, paused, reason?}`.
  New AI Calls are refused `operator_paused` / `task_paused` with a retry hint; page Calls are
  exempt; in-flight Calls finish by default (cancel one via `POST
  /api/local/operator/calls/:trace/cancel {}`); only the operator resumes; no cross-machine pause.
  Audited; events `operator.paused` / `operator.resumed`.
- **Takeover.** `POST /api/local/operator/tasks/:task_id/takeover {sessions?}`: pause the task,
  cancel pending approvals, cancel/wait for in-flight Calls on the selected Sessions (default all
  active; drain ≤5 s else `409 calls_in_flight` with rollback), atomically transfer those Sessions
  to the page holder (`panel`), write `handover` + `task.handed_over`, end observation; the page
  continues in the same Terminal/Browser window (`你已接手`). Handed-over Sessions are exempt from
  idle sweep and persist across page close/reload/reconnect (not device restart). The AI cannot
  reclaim or self-restore them.
- **Handback / end.** `POST /api/local/operator/tasks/:task_id/handback {sessions?}` returns
  Sessions to the AI holder and resumes the task (`task.handback`); `POST
  /api/local/operator/tasks/:task_id/end {outcome, reason?}` ends it
  (`task.ended_by_operator`). Page-only, audited.
- **Page reads and events.** One live channel: `GET /events` SSE (self-only, loopback). Events:
  `task.started` (`origin: "api"|"auto"`; internal `legacy_txn` only for old machinery),
  `task.updated`, `task.ended`, `task.expired`, `task.detached`, `task.attached`, `task.session`,
  `task.handed_over`, `task.handback`, `task.ended_by_operator`, `call.started`, `call.finished`,
  `call.denied`, `approval.requested`, `approval.decided`, `approval.policy.updated`,
  `operator.paused`, `operator.resumed`, `handover`, `handover.started`, `handover.refused`,
  `observe.started`, `observe.stopped`, `observe.ready`, `observe.frame`, `observe.approval`,
  `observe.session_end`, `observe.lagged`, `observe.end`. Bounded reads only on boot/reconnect:
  `GET /api/local/operator`, `GET /api/local/tasks`, `GET /api/local/tasks/:task_id`,
  `GET /api/local/clients`, `GET /api/group/tasks?device=` (fallback only).

## Tokens and credentials

- **Install token** — local `/mcp` only; read from `<data>/token`; no `srm_…` token or grant is
  accepted at local `/mcp`.
- **Fleet token (`srm_…`)** — the group credential, minted/revoked by a group admin in **Fleet →
  Access** (or the group panel), scoped to an explicit non-empty list of group machines, a tool
  set, destructive consent and optional expiry. Shown once; stored only as a hash; the target
  verifies it from its merged group state on every call. Removing a machine tombstones tokens
  scoped to it; an admin removal or leave advances the token epoch and all old fleet tokens must be
  re-minted. `last_used` is not tracked per call: Access says "Not tracked — see Activity", and
  Activity rows can be searched by token name (`credential_name`) when the row was written after
  2.2.12. **A token's `tools` list is a snapshot from its mint time.** A page-minted token without
  an explicit list gets the *current default*: the registered AI tools except the four internal
  controls (`txn.begin`, `txn.commit`, `txn.abort`, `browser.cast`; 60 tools in 2.2.12). When a
  later release adds tools, older tokens keep their signed snapshot: they still work, and Access
  shows the token's tool count against the current default plus `missing_tools`, `extra_tools`
  and a stale-scope warning. Re-mint the token and update the client to pick up newer tools (for
  example `task.*`); the backend never rewrites an existing token's scope. Tokens minted before
  2.2.12 had older snapshots (the two then used by AI clients — `work-dsh-mcp`, `local-dsh-mcp` —
  had 57 tools, missing `task.*` and `browser.click`/`browser.type` and carrying the four internal
  entries; the other three had 39 or 52). They were not rotated automatically; on 2026-12-24 the
  five active tokens were re-minted to the 60-tool default with the same names and device scopes,
  the pre-2.2.12 snapshots were revoked, and the two DSH clients were updated. A later default
  change again leaves older tokens on their signed snapshots until an operator re-mints them.
- **New tokens include `task.*`** (not in the internal control-plane exclusion; exempt from the
  working-transaction requirement but still subject to the token's `tools` allowlist). Old tokens
  without `task.*` need not work; no old-token control-plane bypass exists. A new token no longer
  includes the four internal tools by default (they were never advertised to AI and remain refused
  on AI doors).
- **Page caller grant** — internal, short-lived, signed by the caller device for one page
  caller→target call; never an AI credential, never accepted on `/mcp/all`, never shown to the
  operator. A page grant presented to `/mcp/all` is refused.
- **Tokens are not page login.** The page takes no token and stores no secret; AI tokens never
  grant page admin rights. Group admin is a per-device role in signed group state; partner
  acceptance for promotion and co-signatures for admin changes apply.

## The group door (`/mcp/all`)

`POST http://127.0.0.1:<port>/mcp/all` on a joined machine with `Authorization: Bearer srm_…`.
Fleet tokens only. The calling machine resolves the target from the call's `device` argument and
makes **one mesh hop directly to that target**; the target verifies caller membership, the token
record and hash from its own merged group state, the token epoch, explicit machine list, tool
scope, destructive consent and expiry, then audits the call. No intermediate device authorizes,
aggregates, forwards or mints a grant; a broker or relay forwards opaque bytes only. A removed
machine cannot forward any token; a partitioned target may accept a stale credential until it
merges the revocation/removal.

- `device` is injected into every tool schema on this door as an `enum` of the in-scope machine
  ids and is optional only when the token names exactly one machine. On `tools/call`, omitting it
  with zero or several machines is `-32602` naming the candidates; a device outside the token's
  list is refused before a frame is sent; an ambiguous name is refused, never guessed. On
  `tools/list` there is no standard selector argument: a multi-machine token without
  `params.arguments.device` receives the gateway's own catalogue when its device is in scope,
  otherwise the first in-scope machine's catalogue (2.2.5, F4); an explicit
  `params.arguments.device` selects another machine's catalogue. The target never forwards to a
  second device.
- `tools/list` accepts `params.capability` / `params.capabilities`; canonical dotted names are
  advertised; no duplicate flat aliases. `txn.*` and `browser.cast` are not advertised and are
  refused (`-32602`) at call time on this door. A default fleet token minted from the page excludes
  the four internal tools from its scope.
- **Answers over `/mcp/all` are capped for the 1 MiB mesh frame.** Explicit pages clamp to 128 KiB
  raw text (`files.read` text, `runs.exec`, `browser.eval`) / 640 KiB encoded base64
  (`files.read`) / 96 KiB raw (`terminal.read`) with a `note`, and every `next` hint asks for a
  reachable page. `full: true` images are refused before the capture runs; a default image fits.
  Any target answer that still serializes over 1 MiB is not relayed: the gateway returns a
  structured `answer_too_large` tool error (`may_have_run: true`, `run_id` when known) — check
  Activity instead of re-running blindly.
- Tasks on `/mcp/all` bind per holder (token + caller) as described in the Task API; pending
  approvals are decided only on the target's local page; observation of a remote Task is read-only
  (`observe.follow` → `/api/group/observe`); pause/takeover/handback/end are not available
  remotely.

## Deadlines, cancellation and retries

One deadline hierarchy covers a group call. The caller sends the deadline; the target returns a
result or a structured timeout/cancel before the caller's limit — never a gateway failure while a
tool keeps running:

| Class | Gateway deadline | Caller HTTP floor | Target returns by | Tool budget inside target |
|---|---|---|---|---|
| non-`tools/call` (list/read/etc.) | 30 s | 35 s | 25 s | 20 s |
| ordinary `tools/call` | 60 s | 65 s | 55 s | 50 s |
| `runs.*` (long-running) | 630 s | 640 s | 625 s | 620 s; an explicit async run may return its run id by 625 s and be retrieved later |

- **Client timeout.** The client's own HTTP timeout must sit above its class (35 / 65 / 640 s). A
  client left on a 60 s default cuts a long `runs.*` call; configure the 640 s floor or use an
  explicit async run.
- **Cancellation.** Caller disconnect sends a best-effort cancel over the mesh; `runs.exec`
  defaults to cancel on caller disconnect; an explicit async run may continue and be retrieved by
  run id. On `/mcp`, `notifications/cancelled`, request abort and stream close cancel the in-flight
  Call and pending approvals immediately; a cancelled call writes audit end `cancelled`.
- **Failure responses.** Target offline/unreachable → `503 target_unreachable` + `Retry-After`
  (local tabs unaffected); rate limit → `429 rate_limited` + `Retry-After`; timeout → `504` with
  structured timeout/cancel payload and trace; stale epoch → `401 stale_epoch`; unknown, removed
  or non-member target → `404 unknown_device` (anti-oracle). Every 5xx/timeout carries a trace and
  cause.
- **Holder ownership (O9 extended).** A target binds a Session/task to a holder: caller device +
  stable page-holder id for page workflows, or token + caller for AI clients. Only the holder may
  read, attach to, write or close its Session, or use its Task. Foreign read returns
  `session_not_owned` / `task_not_owned`, never `txn_required`; the page never auto-attaches or
  polls. Moving a bearer to another caller creates a new holder and loses its Sessions.
- **No automatic retry.** Neither the server nor the contract retries a non-idempotent Call.
  `unavailable`/`bad_gateway` mean no tool ran; an interrupted call may have run — check Activity
  or the Task's calls before retrying. Reuse `task.begin.key` for idempotent task creation.

## Backend failures and retries

A target resolution or tool refusal is a JSON-RPC error at HTTP 200 where possible (so an MCP
client shows the sentence, not a transport error); task/approval refusals are tool-level
`isError: true` with `structuredContent` closed codes. Transport/deadline failures use HTTP statuses:
`401` with `WWW-Authenticate` for a missing/stale/unknown bearer; `403` for a non-fleet credential
on `/mcp/all` or a non-member; `404 unknown_device`; `415/406` content-type/accept; `400` malformed
JSON-RPC envelope; `413` oversized body/frame; `429 rate_limited` + `Retry-After`; `503
target_unreachable` + `Retry-After` / `not_joined` / `not_member`; `504 timeout` with structured
payload and trace. A `503` is a transport answer: the request never reached the target. A failure
that never reached a served target is never reported as a tool result. The caller's outbound row
and the target's ingress row join by trace and keep the measured transport outcome; refusal rows
before a dial record at the caller only. Fleet Activity reads only group-scope rows from reachable
members (bounded, partial) and is advisory, not a complete record.

**Activity rows and older pages (2.2.12).** Each group-scope row carries `outcome` (`ok`, `error`,
`refused`, `sent_unacked`, …), `duration_ms`, `refusal` (the transport or policy refusal kind on
`refused`/`sent_unacked` rows, e.g. `timeout`, `target_unreachable`, `tool_not_permitted`), and
additive diagnostics: `credential_name` (the fleet token's display name, never a secret),
`error_kind` (a closed word such as `executed_failure`, `run_timeout`, `too_many_sessions`,
`invalid_params`, `tool_error`), `run_id` and `exit_code` for `runs.exec`. The page renders
`失败 · 退出码 N` / `失败 · 超时` / `已发送，未确认 · 超时` / `已拒绝 · <kind>` instead of a
generic failure, and rows written before 2.2.12 remain readable (they simply lack the new fields).
`GET /api/group/audit?limit=200` returns the newest page with `window.{limit,returned,before_ms,
oldest_ms,has_more}`; `before_ms=<oldest_ms>` returns rows **strictly older** than that timestamp,
so the page's `加载更早` walks backwards without repeating a row. Each member reads at most 200
rows per page; the merged page is capped at 200 and `has_more` is exact for that member/merged
page. The Activity source is still direct-MCP call rows only (caller/target/refusal, target
authoritative within a pair); group/admin/token-lifecycle events are not in the feed, so
群组/接入 buckets can stay empty. During a rolling upgrade a 2.2.12 member's paginated
`audit.read` request (including the default first page) is rejected by a still-2.2.11 peer's older
`audit.read`, so that peer appears partial/unreachable until it upgrades; calls are unaffected. The
hostless store is `<data>/group-audit.jsonl` with one rotated generation (`group-audit.1.jsonl`,
8 MiB each); local `/mcp` calls never enter it.

## A fixed DeepSeek Harness configuration

```yaml
- id: mcp-summrise-device
  name: '@deepseek-ai/dsh-mcp-client'
  config:
    serverName: summrise-device
    transport: streamable-http
    url: http://127.0.0.1:<port>/mcp
    headers:
      Authorization: Bearer <the 64 hex characters in <data>/token>
```

Replace `<port>` with `<data>\device.port` and the bearer with the install token (on a default
Windows install, `C:\ProgramData\Summrise\token`). Keep the header out of the repository or have
the deployment inject it from a secret. Tools appear under `mcp__summrise-device__<tool>`.

For a joined group, the same client points at `http://127.0.0.1:<port>/mcp/all` with a fleet token
(`srm_…`), minted in **Fleet → Access**; every tool call names its target in `device` unless the
token names exactly one machine. The target verifies the caller, token, epoch and scope directly.
The final Task API and `/mcp/all` are in the 2.2.1 canary; the hostless cutover (R-2/S5)
is not executed, and full acceptance is not verified (**PARTIAL / NOT RELEASABLE**; `R-1`..`R-6`
NOT RUN).

## Security and limits

- **Local only by default.** The page and local `/mcp` are served on this machine's loopback
  listener; the OS account is the operator boundary. No public MCP origin is promised; the old
  public hostnames are retired.
- **The install token is the local AI credential, not a page login.** It authorizes this machine's
  AI surface, but the approval policy still applies per Call. Treat `<data>/token` as the machine's
  password; the page, audit and logs never print it.
- **The page has no secret to steal.** No login route, operator token, session cookie or public
  origin; the page bridge is gated by loopback + same-origin only. AI tokens never grant page admin
  rights; approval/pause/takeover/handover/end are page-only.
- **Group credentials are verified at the target on every call.** No aggregate/router authority;
  group pages observe remote Tasks read-only and cannot decide approvals or steer a remote machine.
- **Default policy and limits.** `ask_tools` default as in §Approvals; read-only tools never ask;
  browser actions allowed by default. MCP body cap 8 MiB; mesh frame 1 MiB; plugin call timeout
  120 s (`PLUGIN_TIMEOUT`); `runs.exec` up to ten minutes; pending approvals 32 / 4 per holder / 4
  per task; observation 8 connections / 4 per task / 16 sessions, ≤2 fps, browser frame ≤512 KiB,
  terminal/run ≤16 KiB; task slots 20 (8 per holder), ended retention 64; internal
  `txn.*`/`browser.cast` hidden and refused at call time on AI doors.
- **Implementation shipped in the 2.2.1 canary.** The final Task API, profiles, approvals,
  observation and page are in the 2.2.1 canary; verification is recorded in the closeout
  acceptance checklist (overall **PARTIAL / NOT RELEASABLE**; `[R]` rows NOT RUN; the canary did
  not re-verify any row).

## A quick check

With the install token and endpoint in the shell (on the machine itself):

```bash
TOKEN="$(cat <data>/token)"    # C:\ProgramData\Summrise\token on a default Windows install
ENDPOINT='http://127.0.0.1:<port>/mcp'
```

Initialize, begin a Task, make a call inside it, and end it:

```bash
# 1. initialize (captures clientInfo for attribution)
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"curl","version":"0"}}}'

# 2. begin a Task — it becomes this connection's current task
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"task.begin","arguments":{"title":"Inspect this machine","plan":[{"title":"Read host facts"}]}}}'

# 3. a call inside the current task (task is inherited; _meta.summrise.plan_step maps it to step 0)
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"host.facts","arguments":{},"_meta":{"summrise":{"plan_step":0}}}}'

# 4. end the Task with a receipt
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"task.end","arguments":{"task_id":"<task-id from step 2>","outcome":"completed"}}}'
```

`task.begin` answers `{task_id, state:"running", started_at_ms, plan}`. Step 3 has no `txn`
argument; the current task supplies the work context. An explicit task uses
`"_meta":{"summrise":{"task":"<task-id>","plan_step":0}}`. A bare call with no task creates an
ad-hoc task automatically. A request without the bearer is `401` before the body is read.

`tools/list` returns the core profile (or full, if the credential is set to full), filtered by the
token's tools:

```bash
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":5,"method":"tools/list","params":{}}'
```

A Call that hits the confirmation policy does not return a result until the local page operator
chooses `允许一次` or `拒绝` within the bounded wait; without an active page it returns
`approval_unavailable`. For `/mcp/all`, use a fleet token and add `device` to a call (or rely on
the single-machine token rule). The full quickstart is in [`QUICKSTART.md`](QUICKSTART.md).

## Legacy and retired

- **`txn.*` / legacy transactions** — internal machinery only; never advertised to AI or shown on
  the page; no aliases into the Task API; `approval_required` and `txn_*` codes are legacy-internal
  only. Old clients that expected the legacy model need not work (operator D6/D11).
- **The public console and hub-entry page** — `console.saisi.online`, the hub-entry operator page,
  login routes/cookies, operator-minted grants and hub-entry tokens are retired.
- **The public MCP door (`mcp.saisi.online`)** and the per-device host routes are retired; the
  2.2.0 host role and its private listener are rollback/history only and never hostless authority.
  Hostless targets refuse legacy console/root/subkey grants (`legacy_grant_refused`).
- **The old Connect sheet, hub-entry token lists and five-destination console** are gone with that
  page; the current page's Access/AI clients/tokens/policy/endpoints replace them.
- **No old-client compatibility.** No legacy `txn.*` -> Task aliases, no old-token control-plane
  bypass, no `session_required` / `approval_required` / `-32002` requirements on new AI flows.

See [`mcp-endpoint.md`](mcp-endpoint.md) for the door map and [`ARCHITECTURE.md`](ARCHITECTURE.md)
for the runtime map.
