# Connecting an AI client

> **Current: v2.2.24 (2026-12-31, operation records are AI-only).** The AI doors and the client
> contract below keep their shape: `POST /mcp` (install token) and `POST /mcp/all` (fleet token,
> explicit non-empty machine list, one direct hop to the target) require the identity headers and
> a running task for non-ambient work. 2.2.24 makes operation records AI-only: the local page has
> no create/edit/save control, the AI writes through `records.save` (auto-links the running task;
> no `task_id` input) or `task.end({record})`, and the contract asks for that save automatically
> before `task.end`; the workbench keeps related-record chips and a quiet auto-save note. The
> page work-transaction list is 35 tools (37 → 35) and page markers are 53 keys / 50 required (the
> 2.2.23 rollback table is 56/53). The AI surface is 49 core + 19 full = 68 advertised + 8
> operator-only/internal (76 registry) — unchanged, no new AI tool. No protocol, mesh-topology,
> group-state or token-format change. Hub (vm2, `role: node`) and 9VH/84T run 2.2.24, rollback
> target 2.2.23; E2a signing is **internal trust only** (E2b public trust is OWNER/open).
> Acceptance remains the signed 2026-12-20 **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN
> then; the 2.2.24 rerun is evidence, not a new sign-off). See [RELEASE.md](RELEASE.md),
> [MASTER-DESIGN.md](MASTER-DESIGN.md) and `/home/zss/lf-evidence/2.2.24-release/EVIDENCE.md`.

The current local page declares `approval_ui=0` and renders no pause, approval, takeover,
handback, end, cancel or retry control; approval and stop/resume are operator actions on the
target machine (desktop tray/menu **Stop AI Work** / **Resume AI Work**, `scripts/operator-stop`,
and the local operator API), as detailed in §Approvals. There is no public MCP origin and no
operator sign-in. An AI client on a Summrise machine talks to a **localhost** endpoint on that
machine with an AI-client token. The page and the AI share one language: **Task / Plan / Step /
Call / Client / Holder**. `txn` is never shown to the AI or the page.

This is the client contract for the two AI doors, shipped in the operator-directed `v2.2.1`
canary and carried through 2.2.24. The design rationale is
[MASTER-DESIGN.md](MASTER-DESIGN.md); release facts and the acceptance boundary are
[RELEASE.md](RELEASE.md); build/operations commands are [OPERATIONS.md](OPERATIONS.md); the
quickstart is [QUICKSTART.md](QUICKSTART.md); the wire shapes are
[PROTOCOL-REFERENCE.md](PROTOCOL-REFERENCE.md); plugin contract: [PLUGINS.md](PLUGINS.md).

## The doors at a glance

| Door | Where | Credential | Reaches | Role |
|---|---|---|---|---|
| `POST /mcp` | local device, `http://127.0.0.1:<port>/mcp` | install token (`<data>/token`) | this machine | **AI endpoint**; stateful MCP Streamable HTTP session (SSE + requests + `notifications/cancelled`) |
| `POST /mcp/all` | local device gateway → one direct mesh hop to the target | fleet token (`srm_…`) only; target verifies caller, token hash, epoch, scope and list | the machines the token's explicit non-empty list names | **AI endpoint**; stateless between calls; `device` chooses the target |
| `POST /api/local/mcp` | local device, same-origin page | none (loopback + same-origin gate) | this machine, for the page's tabs | **page bridge**; not an AI endpoint, never auto-tasked |
| `POST /api/group/mcp` | local page group proxy → one direct mesh hop | none from the page; caller device signs a short-lived page caller grant | group machines for the page's remote tabs | **page proxy**; not an AI endpoint |
| `/api/local/*`, `/api/group/*` | local device page surface | loopback + same-origin page gate; group member/epoch checked | page state, approvals, observation, operator controls | **page only**; never MCP tools; AI tokens cannot call them |

Retired and not part of the product: the public console (`console.saisi.online`), the public MCP
hostname (`mcp.saisi.online`), the hub-entry page/routes and the per-device door routes. The
retired 2.2.0 fixed-host mode and its private listener are kept only for 2.2.0 rollback; git
history holds the old records.

## The local door (`POST /mcp`)

`POST http://127.0.0.1:<port>/mcp` is this machine's AI-client door. It serves the device's own MCP
surface — built-in tools plus running plugin tools — behind the same authorization and audit.

```http
POST http://127.0.0.1:<port>/mcp
Authorization: Bearer <the 64 hex characters in <data>/token>
X-Summrise-Client-Id: dsh-local
X-Summrise-Client-Name: DeepSeek Harness
X-Summrise-Client-Version: 0.4.0-rc.2
Content-Type: application/json
Accept: application/json, text/event-stream
```

- **Port and token.** `<port>` is the value in `<data>\device.port` (e.g. `18080` on the 2.2.24
  devices, `7737` on the hub; compiled fallback `7737`). `<data>/token` (on a Windows install
  `<install>\data\token`; earlier releases used
  `C:\ProgramData\Summrise\token`) is the install token: 64 hex characters, protected to the service account and administrators,
  read at startup. Treat it as this machine's password: the page never prints it, and it must not go
  into a URL, repository, shell history or screenshot.
- **Transport.** MCP `2025-06-18` over streamable HTTP; JSON answers, no `Mcp-Session-Id` header;
  requests without the install token are refused `401` before the body is read; body cap 8 MiB.
  The MCP session is stateful: the server tracks the session/stream, honors
  `notifications/cancelled`, and treats stream/request close as caller disconnect (§6).
- **Identity headers and `initialize`.** Every `tools/call` must carry a valid
  `X-Summrise-Client-Id` and `X-Summrise-Client-Name` (optional
  `X-Summrise-Client-Version`); the gateway captures them, strips any client-supplied copy, and the
  target records `client_id` / `client_name` / `client_version` on audit rows, Call/Task events and
  the page's AI clients list. Missing or invalid headers are refused
  `client_identity_required` before side effects; `initialize` / `tools/list` work without them.
  `initialize.clientInfo` remains display attribution for connections without headers and never
  proof. All of it is display attribution, never identity proof and never a policy key.
- **Short instructions.** `initialize.instructions` carries the task / automatic-operation-record /
  identity / no-approval SOP (DSH injects it into the model's system prompt; other clients see the
  same rules in tool descriptions and executable errors): when a task finishes a non-trivial or
  repeatable procedure, automatically save an operation record before `task.end` with
  `records.save` or `task.end`'s `record`, without asking the operator, and read any
  `related_records` from `task.begin` with `records.get` first. Reconnect with `task.list` /
  `task.status` to recover a running task.
- **`tools/list` is the advertised AI profile.** The core profile (49 tools) is advertised by
  default; a credential assigned the **full** profile (the per-credential profile switch; the
  one-button **连接 AI** path uses the core default) also sees 19 management
  tools (68 advertised); the 8 operator-only/internal tools (`txn.*`, `browser.cast`,
  `plugins.add/remove/restart`, `records.manage`) are never advertised. The token's `tools` allowlist filters the list too. `txn.*` is never advertised and is
  refused at call time on AI doors (§4). On `/mcp/all`, a multi-machine token's standard
  `tools/list` (no `arguments.device`) lists the gateway's own catalogue when its device is in
  scope, otherwise the first in-scope machine's catalogue; pass
  `params.arguments.device` to list another machine's catalogue.
- **What the install token authorizes.** Standing permission for this machine's tools, including
  destructive ones, and for the core/full profile the credential is assigned. It does **not** waive
  approval: the current page declares `approval_ui=0`, so a Call that hits the confirmation policy
  fails fast `approval_unavailable` when only non-approval viewers are connected (a legacy
  approval-capable `/events` viewer keeps the pending/allow/deny flow; §7). It does not grant page
  access or admin rights.

## AI client hard contract

This applies to the two AI doors: local `/mcp` (install token) and `/mcp/all` (fleet token). The
page bridges (`/api/local/mcp`, `/api/group/mcp`) and retained legacy doors are not AI doors and
stay exempt.

| Element | Rule | Refusal |
|---|---|---|
| Identity headers | `X-Summrise-Client-Id` required on every `tools/call`; `X-Summrise-Client-Name` required; `X-Summrise-Client-Version` optional. The gateway stamps the accepted hint; the target reads only the stamped value. | `client_identity_required`, with the missing header named and the next step in `structuredContent.next`; no side effect, no task |
| Task | Any non-ambient call must belong to a running task owned by this holder (current or explicit `_meta.summrise.task`). `task.begin` starts one; `task.list` / `task.status` recover one after reconnect. | `task_required` before side effects, with `next: task.begin({title:"..."})`; no ad-hoc auto task is created |
| Operation records and repro loops | `records.*` and `loops.*` are non-ambient: they need a running task on the AI doors, and the task gate applies before any record or loop state changes. Operation records are AI-only: the AI writes them through `records.save` or `task.end({record})`; the local page only reads and maintains them. `records.manage` is operator-only and not part of any AI profile; the AI doors refuse it `-32602` before dispatch. | `task_required` / `-32602` (internal tool) |
| Ambient reads | Session-free read-only tools (`state.get`, `host.facts`, `runs.list/get/status`, `plugins.list/inspect`, `task.list/status`, `terminal.list`, `browser.list`, `monitor.list/status`, `forward.list`, `system.process_list`, `journal.get/read/day`) need no task, but still need identity. `records.get/search/list` and `loops.status/list` are read-only for approval-policy purposes but are **not** ambient: on the AI doors they still need a running task. | identity refusal only |
| Title / plan | `task.begin.title` is required and valid (1..=200 single line, no control characters); `plan` is optional (≤12 steps; invisible when absent). | `-32602` with `task_title_invalid`; no task |
| End | `task.end` requires `outcome: "completed"|"aborted"`; `reason` is optional. | `-32602` / task state refusal; no state change |
| Approval | No per-call approval surface on the page. A call that needs an Ask fails fast `approval_unavailable` / `no_approval_surface`; do not retry, tell the owner. | tool-level refusal |
| Stop / resume | Owner action only: desktop tray/menu **Stop AI Work** / **Resume AI Work**, `scripts/operator-stop` (`stop|resume|status`, `--task <id>` for one task), or the local operator API. The page and AI have no stop/pause control. | `operator_paused`; a paused task refuses with `task_paused` |
| Provenance | Audit rows carry the client id/name/version, task id, holder, target and (for runs/sessions/txn) run/session/txn ids. Client id scopes fleet-token task ownership; it never authorizes. | — |

**Error examples (model-readable: refusals are tool results with a clear sentence; the hard-contract
refusals below use the exact sentence as the content text and carry `structuredContent`, while the
other refusals prefix theirs with `<tool>: <code>: ` and also carry `structuredContent.code`):**

- `client_identity_required`: `This client has no identity. Add X-Summrise-Client-Id and X-Summrise-Client-Name in the MCP client config and reconnect.` (`structuredContent.next.action = "configure_mcp_client"`)
- `task_required`: `This call needs a running task. Call task.begin({title: "..."}) and retry.` (`structuredContent.next.tool = "task.begin"`)
- `task_title_invalid`: `-32602` error; `error.data.code = "task_title_invalid"` and `error.data.hint` asks for one non-empty line of 1..=200 characters without control characters (`plan` is optional).
- `task.end` without `outcome`: `-32602` error whose message says `outcome is required: "completed" or "aborted"`.
- `operator_paused`: `... the operator paused all AI work on this device; it resumes only when the operator resumes it`; `structuredContent.hint`: `The owner paused AI work. Do not retry; stop and tell the owner.`
- `approval_unavailable`: the sentence names why no page can decide (for example `no local page is connected to decide this call; open the local page and retry`, or a deadline too short to wait); do not retry it in a loop.
- `task_ended`: `... the task is <completed|aborted>; begin a new task with \`task.begin\`` (a call that raced an end while waiting says `the task ended (<state>) while the approval waited`).

`task.begin` answers a **work badge**: `{task_id, title, state, started_at_ms, plan, origin,
client?, idle_timeout_ms, idle_expires_at_ms, next, related_records?}`. `next` is
`{hint, end}`: the hint says how to continue under the task, to read `related_records` with
`records.get` first, to automatically save any repeatable procedure with `records.save` or
`task.end`'s `record` before ending, and how to end it; no per-call `task_id` is needed while it
is the current task.
`related_records` is an optional array of at most 3 summaries `{id, title, tags, use_count,
last_loop_state, updated_at_ms}` of this machine's operation records that lexically match the task
title and plan steps (scenario/steps/tags too; relevance, then a successful recent repro, then
`use_count`, then update time); it is omitted when nothing matches and carries no step bodies —
read one with `records.get`.

## Task API — the way new clients work

New clients use only the Task API. There is no legacy `txn.*` path, no alias mapping and no
old-client compatibility goal.

| Tool | Arguments | Answer / behavior |
|---|---|---|
| `task.begin` | `title` (required, one line 1..=200), `plan?` (≤12 steps, each `{title}` 1..=80; bare strings accepted, objects always returned), `key?` (idempotency key scoped to the holder), `idle_timeout_ms?` (5 min..2 h, default 30 min); on `/mcp/all` also `device?` | Work badge `{task_id, title, state:"running", started_at_ms, plan, origin, client?, idle_timeout_ms, idle_expires_at_ms, next, related_records?}`. The task lands on the target machine; holder = calling AI client (token + caller). Repeating `begin` with the same `key` and same title/plan returns the same task. Becomes the connection's/holder's current task. An invalid/missing title is `-32602` `task_title_invalid`. `related_records` suggests up to 3 locally matched operation records (see "Operation records"); it is omitted when none match. Every `next.hint` repeats the automatic-save instruction: read `related_records` with `records.get`, automatically save a repeatable procedure with `records.save` or `task.end`'s `record` before ending, without asking the operator. |
| `task.update` | `task_id`, `title?`, `plan?` (at least one; `plan: []` clears) | `{task_id, state, title, plan, current_step}`; holder only, while running; audited. |
| `task.end` | `task_id`, `outcome: "completed"\|"aborted"`, `reason?` (≤200), `record?` (the `records.save` content fields: `title`, `scenario`, `steps`, `verification?`, `notes?`, `tags?`, `repro?`; `key` accepted and ignored; `task_id` is rejected) | Receipt `{task_id, state, started_at_ms, ended_at_ms, calls, failures, refusals, approvals, sessions, duration_ms, records: {for_task}}` plus `browser_pages: {closed, kept, failed}` when the task-end browser sweep ran, `record` when a `record` was passed, and `record_hint` when a non-trivial task (a plan, or ≥3 calls/sessions, or ≥30 s) ends with no record for it. `record_hint` repeats the next-task action: read `related_records` with `records.get`, and before the next `task.end` automatically save a repeatable procedure with `records.save` or `task.end`'s `record`; do not ask the operator. `record` is validated first: an invalid record (including `record.task_id`, which is rejected) answers `record_invalid` and the task is **not** ended (fix it or omit it and retry). A valid record is saved under the reserved key `task-end:<task_id>` (task_id, client, run ids, machine and author filled by the device) and then the task ends; a storage refusal (`records_full`, `records_unwritable`) never blocks ending and the receipt carries `record: {saved:false, error:{code, message, next}}`. Success is `record: {saved:true, id, revision}`. Ends the task and its call permission; closes the task's browser pages (each page that really closed is announced as a closed `task.session`; kept/failed pages stay open and are reported honestly in `browser_pages`), keeps terminal Sessions and Runs for the operator. Ended task → `task_ended`. |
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

**Session quota and automatic-task rotation (2.2.11; retained for old/legacy auto tasks, not used
by the v2.2.16 AI doors).** Each Task may attribute at most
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
own catalogue when its device is in scope, otherwise the first in-scope machine's catalogue;
an explicit `arguments.device` still selects another machine's catalogue. A
non-list call without `device` on a multi-machine token remains `-32602` ambiguous.

**Call binding (Q1 = C).** Calls carry task context:

- **Current task.** On `/mcp` the current task is per MCP connection; on stateless `/mcp/all` it is
  per holder (token record + caller) — the last `task.begin` for that holder wins, with no
  cross-caller bleed. In v2.2.16 a fleet-token holder is additionally scoped by the verified
  client id (`token:<record>:<caller>#<client_id>`), so two clients sharing one fleet token do
  not share a current task; the local `/mcp` install holder stays connection-scoped. `task.begin`
  sets it; calls omit `_meta.summrise.task`.

> **Install-token limit.** The local install door keeps the legacy `install` holder (the page's
> install row and the operator tasks still read it), so two concurrent clients sharing the one
> install token still share `task.list`/`task.status` visibility on that door; their MCP
> connections' *current* tasks are separate. Use one install token per concurrent local client,
> or a fleet token for multi-client access (fleet holders are client-scoped).
- **Explicit `_meta.summrise`.** `{"task": "<task_id>", "plan_step": <0..n-1>}`; explicit `task`
  always wins over the current binding. `plan_step` maps the Call to a plan step (one step may
  contain several Calls). Malformed `_meta.summrise` (non-object, unknown key, wrong type) is
  JSON-RPC `-32602`; a valid task with a bad step is tool-level `plan_step_invalid`.
- **Session inheritance.** A call naming a Session belonging to a task inherits that task; an
  explicit task that conflicts with the inherited one → `task_session_mismatch`.
- **Task required (v2.2.16 default on the AI doors).** A bare non-ambient call with no running
  task is refused `task_required` before any side effect, with `next: task.begin({title:"..."})`;
  the AI doors do not auto-create a task. Ambient session-free reads stay task-free. The old
  auto-task path (`origin: "auto"`, title derived from the tool + scrubbed arguments) remains only
  for the retained legacy/raw bridge and older tasks; the page marks those as auto/no-plan. A full
  automatic task still rotates on the next bare session-creating call there; AI-door tasks are
  explicit or inherited and never rotate.
- **Strictness.** `task_required` is enforced on `/mcp` and `/mcp/all`; the page bridges and
  retained legacy doors keep their prior transaction behavior.
- **Errors.** Unknown/evicted → `task_unknown`; ended → `task_ended`; foreign holder →
  `task_not_owned`; paused → `task_paused`/`operator_paused`; handed-over → `task_handed_over`;
  foreign Session → `session_not_owned`; plan issue → `plan_step_invalid`; capacity →
  `too_many_tasks`; a Task at its 128-session attribution limit → `too_many_sessions` (data
  `max: 128`; legacy bare automatic session-creating calls rotate instead of refusing, AI-door
  tasks must be ended and a new one begun).

**States and limits.** States are exactly `running`, `handed_over`, `completed`, `aborted`,
`expired`; `paused` and `ai_detached` are flags on `running`. Live tasks share the working
capacity (20) with a per-holder cap of 8; ended tasks are retained (64, oldest evicted →
`task_unknown`). Idle expiry 30 min default (optional `idle_timeout_ms` [5 min, 2 h]) is
last-resort cleanup; paused and handed-over tasks are excluded. A Task holds at most 128 session
attributions; legacy bare automatic tasks rotate as above, while AI-door tasks do not. A device
restart loses live tasks, sessions, pending approvals and handover; old ids
answer `task_unknown`; no resurrection.

## Operation records

Operation records are this machine's durable, structured memory of reusable procedures: a title,
the scenario (when to use it), ordered steps, how to verify success, pitfalls/notes, tags,
provenance and an optional `repro` action list for `loops`. They are stored only on this machine
in `<data>/records.jsonl` and never sync to a group; `/mcp/all` writes a record on the **target**
device where the call runs. A record is operation guidance, not a log of tool output: raw outputs,
screenshots, file bodies and secrets do not belong in it.

Designed page renders (English locale, synthetic data; HTML→PNG renders, not real-device
captures): [Records dashboard](assets/operation-records-page.png) shows the read-only list/detail
with the AI auto-save note and no New/Edit control; [Workbench](assets/operation-records-workbench.png)
shows the task-row record count, related-record chips and the quiet auto-save note, with no save
control. Both are embedded in [MASTER-DESIGN.md §3.13](MASTER-DESIGN.md#313-operation-records-and-repro-loops).

- **AI-only authoring and automatic save.** The AI is the only author of operation records. It
  writes them through `records.save` or `task.end({record})`; the local page is a read-only/
  cleanup dashboard (list, search, detail, copy Markdown, delete to the recycle bin, restore,
  permanent delete via `records.manage`) with no create/edit form and no save path. The MCP
  contract makes the save automatic and explicit: `initialize.instructions`, `task.begin`'s
  `next.hint`, the `records` and `task` guides, and the `records.save` / `task.end` descriptions
  all tell the AI to save a non-trivial or repeatable procedure before `task.end` with
  `records.save` or `task.end`'s `record`, without asking the operator, and to read any
  `related_records` from `task.begin` with `records.get` first. A non-trivial task that ends with
  no record still gets `record_hint` in the receipt.
- **Linking.** `records.save` takes no `task_id` input. The device auto-links the running task:
  it fills `task_id`, `run_ids` and `client` from the call's task, and the author stays the
  calling holder. An explicit `task_id` argument is rejected as an unknown argument (`-32602`)
  at schema validation, so no caller can attach a record to another task. `task.end({record})`
  rejects `record.task_id` (`record_invalid`) and saves under the reserved
  `task-end:<task_id>` key; a valid record is linked to the ending task. `task_id` remains on
  the record's provenance and is a `records.search` filter; the workbench's chips come from
  `records.search({task_id})`. The workbench is **not required** for the record/loop flywheel:
  AI `records.save`, `task.begin` `related_records`, `task.end({record})`,
  `records.search({task_id})` and `loops.*` work without any page interaction. The page's
  required no-session work-transaction list covers 35 tools (it dropped `records.save` and
  `records.update` from the 37-tool 2.2.23 list and keeps `records.get/search/list/delete/
  restore/manage`, `loops.start/stop`, memory writes and the pre-existing page tools), so a
  fresh page reads and maintains records without first calling an unrelated listed tool; this
  is a page-bridge detail and does not change the AI Task gate.
- **Durability and limits.** The journal is append-only (one JSON line per `save`/`update`/
  `delete`/`restore`/`use`/`purge`) and replayed on boot; a corrupt line is skipped and counted
  (`usage.skipped_lines`) rather than failing the boot. When the journal exceeds
  `2 * (active + recycle-bin bytes) + 1 MiB` it is atomically compacted (a failed rewrite keeps
  the old journal, is counted in `usage.compaction_failures`, and is retried on the next write).
  Active records are capped at **5,000 records / 64 MiB**; the recycle bin at **200 records /
  8 MiB**, evicting the oldest deleted records automatically. One full record is at most
  **16 KiB**; title 1..=120 characters (one line), scenario 1..=1000, steps 1..=20 of 1..=500,
  verification/notes 0..=1000, tags up to 16 of 1..=64 (case-insensitively deduplicated).
- **Provenance and evidence.** The device fills `id` (`rec-<device16>-<boot>-<seq>`), `revision`
  (starts at 1; content edits, delete and restore increment it), `created_at_ms`, `updated_at_ms`,
  `machine_id`, `task_id`, `client`, `run_ids`, `author`, `source` (`ai` for AI saves; `operator`
  remains for existing/legacy operator-authored records),
  `use_count`, `last_used_at_ms`, `deleted` and `redacted`. The summary/evidence fields also
  include `last_loop_state` / `last_loop_at_ms` derived from `loops.jsonl`; `records.get` adds
  `last_loop` and `active_loop`. Nothing here is a human quality score: a failed loop is shown,
  never hidden, and a record needs no operator review or confirmation to be saved, used, updated,
  deleted or restored.
- **Search and ranking.** `records.search` is local lexical matching (ASCII runs ≥2 characters
  plus CJK bigrams) over title (weight 6), tags (4), scenario (3), steps (2 each, up to 3) and
  verification/notes (1), combined with `tags`, `task_id`, `from_ms`, `to_ms` filters. Results are
  ordered by relevance, then a recent successful loop (`last_loop_state: "ok"`), then `use_count`,
  then `updated_at_ms`; without a query, newest update first. `records.list` is the no-query form.
- **Redaction.** The tool text says not to paste secrets, and the device applies a conservative
  scan before storage (PEM private-key blocks, `Bearer <token>`, known token prefixes such as
  `sk-`/`ghp_`/`srm_`/`xox`, credential-like `name=value` / `"name": "value"` assignments and
  `Authorization` values, including inside repro arguments). Matches are replaced with
  `[已脱敏]` and the record is marked `redacted: true`. This is a safety net, not a secret
  detector: the client must not write secrets in the first place.
- **Audit.** Audit rows, action cards and events carry the tool name, the record id and the
  outcome — never the record title, scenario, steps, notes, repro arguments or body.

| Tool | Arguments | Answer / behavior |
|---|---|---|
| `records.save` | `title`, `scenario`, `steps` (required); `verification?`, `notes?`, `tags?`, `repro?`, `key?` (no `task_id` input) | Creates a record under the running task; server fills provenance and links the running task (`task_id`, `run_ids`, `client`; `author` stays the calling holder); answers `{saved:true, id, revision, title, redacted, created_at_ms, updated_at_ms, task_id, next}`. `key` (1..=200 characters) is an idempotency key: the same key with identical content returns the record it already saved (even after later updates); different content answers `record_key_conflict`. Keys beginning with `task-end:` are reserved for `task.end` and refused as `record_invalid`. An explicit `task_id` argument is not accepted (`-32602`, unknown argument). |
| `records.update` | `id`, `revision`, at least one of `title`,`scenario`,`steps`,`verification`,`notes`,`tags`,`repro` | AI tool; replaces the fields passed (omit a field to keep it; `repro: null` clears it); `revision` must be current. Answers `{updated:true, id, revision, redacted, updated_at_ms, use_count}`; a stale revision answers `record_conflict` with `current_revision`. The local page has no edit form and never calls it. |
| `records.delete` | `id`, `revision` | Moves an active record to the recycle bin (`deleted:true`, revision +1); a repeated delete naming the current revision is idempotent; stale revision → `record_conflict`. |
| `records.restore` | `id`, `revision` | Restores a deleted record (`deleted:false`, revision +1); restoring an active record at its current revision is idempotent; the active caps apply. |
| `records.get` | `id` | Full record plus `last_loop` and `active_loop` (null when none). An AI call counts one use (`use_count` +1, `last_used_at_ms`) and persists it; operator reads do not. Deleted records stay readable by id. |
| `records.search` | `query?`, `tags?`, `task_id?`, `from_ms?`, `to_ms?`, `limit?` (default 10, max 50), `deleted?` (default false) | `{records, count, total, limit, deleted, usage}` of summaries `{id, title, scenario_preview, tags, revision, source, author, use_count, last_used_at_ms, updated_at_ms, task_id, machine_id, deleted, redacted, has_repro, last_loop_state, last_loop_at_ms}`; no step bodies. |
| `records.list` | `tag?`, `limit?` (default 10, max 50), `deleted?` | The no-query form of `records.search`; summaries newest-updated first. |
| `records.manage` | `id`, `op: "purge"` | **Operator/page-only** permanent delete of a record in the recycle bin (it must already be deleted, else `record_state`). Never advertised to AI; AI doors refuse it `-32602`; a non-operator holder is refused `operator_only` as defense in depth. Automatic recycle-bin cleanup never depends on it. |

`records.save`, `records.update`, `records.delete` and `records.restore` are destructive tools for
authorization purposes; `records.get`, `records.search`, `records.list` and the loop read tools are
read-only (approval policy cannot ask for them), but all `records.*`/`loops.*` calls on the AI doors
still require a running task and are audited as `loop_id`/`started_by`-aware where applicable.

**Errors** (tool-level refusals; `structuredContent.code` and a model-readable sentence with the
next step):

| code | Cause | Next |
|---|---|---|
| `record_invalid` | a field is missing, too long, malformed, the full record exceeds 16 KiB, or an `expect` regex does not compile; `structuredContent.field` names it and `value`/`max` carry the measured number, never the content | fix the named field and retry; nothing was written |
| `operator_only` | a non-operator holder attempted an operator-page-only action such as `records.manage` purge (or another operator-only action) | use the AI-side `records.delete` / `records.restore`, or perform the action on the local page |
| `record_not_found` | no record with that id (or a malformed id); `well_formed` says which | use `records.search` / `records.list` to find the id |
| `record_conflict` | `update`/`delete`/`restore` used a stale revision or the wrong bucket (updating a deleted record) | `records.get` for the current revision and retry |
| `record_key_conflict` | the same idempotency key was used with different content (or different loop start parameters) | use a new key or resend the original content |
| `records_full` | active count/bytes or recycle-bin count/bytes would exceed the cap; `bucket`, `count`, `count_max`, `bytes`, `bytes_max` | delete old or low-value records (they move to the recycle bin, which auto-cleans the oldest); retry |
| `records_unwritable` | the journal append failed (permissions, disk) | check the data directory/disk, then retry; memory was not changed |
| `record_state` | the operation does not apply to the record's current bucket (purging an active record) | delete it first, then purge |

Repro actions inside a record are `repro: {workspace_root, actions: [{tool, arguments, expect?}]}`
with 1..=20 actions; `tool` must be a loop-whitelist tool, `arguments` is the tool's own argument
object and `expect` may carry `exit_code`, `output_matches`, `output_not_matches` or `ok: true`
(see "Repro loops"). A record may be saved without `repro`; `loops.start` then answers
`loop_not_ready`.

## Repro loops

A repro loop runs one record's `repro.actions` on this machine, repeatedly and serially, without
asking for a new approval on each iteration. It grants **no new permission**: the loop runs as the
credential that started it, and every action is re-checked at start and again before it executes.
A loop is a device job: it runs in the background after `loops.start` answers, it belongs to the
starting holder, and it is not stopped by `task.end` (it is stopped by `loops.stop`, the loop's own
time budget/failure rule, or the operator's global pause / **Stop AI Work**).

- **Start validation (synchronous, before any loop exists).** `loops.start` checks: the record
  exists, is active and has `repro.actions` (`loop_not_ready` otherwise); `iterations`
  1..=1000, `interval_ms` 0..=60,000, `max_duration_ms` 1,000..=28,800,000 (defaults 1, 0,
  3,600,000); at most **one running loop per device** (`loop_limit`, with the running `loop_id`
  when one exists); the `key` replay/conflict rules; every action's tool is in the loop
  whitelist — `runs.exec`, `runs.status`, `files.read/write/list`, `browser.open/navigate/eval/
  click/type/screenshot/close`, `screen.capture`, `terminal.create/read/write/close` — and for
  each action: the AI profile includes the tool, `authorize` allows it, the approval policy
  (`ask_tools` / `browser_actions`) does **not** ask for it (an Ask is refused
  `loop_tool_denied` with `reason: "requires_approval"` and never prompts; the operator's global
  pause counts the same way), the tool's own schema and semantic rules pass, and every path is
  inside `workspace_root`. A refusal registers no loop and runs nothing.
- **Workspace and path rules.** `repro.workspace_root` must be an existing directory inside this
  device's files root (relative paths resolve against the files root), or inside its shared root;
  it is captured at start. Every `files.*` path and `runs.exec.cwd` must resolve inside
  `workspace_root` (`..` and escapes are refused), and is rewritten for the tool's own convention
  before dispatch: `files.*` paths stay relative to the files/shared root and `runs.exec.cwd` to
  the files root. `runs.exec` can only run when `workspace_root` is in the files root (not the
  shared root). The workspace root is **not a sandbox**: paths are checked, but a command that
  runs may still touch anything its OS user can.
- **Execution.** Actions run one at a time, in order; an iteration is the whole list. Each action
  goes through the ordinary tool dispatch with its own audit `begin`/`end` pair carrying
  `loop_id`, `started_by`, `task_id`, the loop call trace (`loop-<loop_id>-it<iteration>-<audit>`)
  and the ordinary holder/credential/client facts, but no body or output. A failed action fails
  its iteration: with `stop_on_failure: true` (default) the loop stops after that iteration; with
  `false` it continues and ends `failed` once any iteration failed. `expect` is evaluated per
  action: an omitted/empty `expect` passes when the call succeeds and a `runs.exec` exits 0; a
  written `expect` requires every present field (`exit_code` exact; `output_matches` /
  `output_not_matches` case-insensitive regular expressions over the run's stdout+stderr, a
  `files.read` content or the raw tool answer; `ok: true` means the call itself did not fail).
- **States and lifecycle.** `running` → `ok` (every iteration passed) | `failed` (a failure, the
  time budget `max_duration`, or a start-time validation loss) | `stopped` (`loops.stop`, the
  operator's global pause / **Stop AI Work**) | `interrupted` (a device restart; a loop found
  `running` at boot is marked `interrupted` with `stop_reason: "restart"` and is **never**
  resumed). `loops.stop` is idempotent: on a running loop it sets the stop flag (the worker stops
  before the next action); on a terminal loop it returns the terminal state unchanged with
  `stop_requested: false`, `already_terminal: true`. `loops.status {wait_ms?}` waits up to 30 s
  for a terminal state.
- **Reports and bounds.** Reports live in `<data>/loops.jsonl` (newest 50 loops, at most 1 MiB;
  oldest loops leave first, and one oversized report's oldest iteration rows are dropped with
  `iterations_truncated: true`). A report carries identities, counters, timestamps, per-action
  `{tool, outcome, exit_code?, run_id?, error?}` and a **≤1 KiB** `failure_preview`; it never
  holds raw stdout/stderr, screenshots or file bodies — the `run_id` / terminal session is the
  pointer to the full output. A `loops.start` idempotency `key` (1..=200 characters) returns the
  same loop for the same start parameters (`replayed: true`, no second worker) and answers
  `record_key_conflict` for different parameters; the raw key is never stored.
- **Evidence back into records.** `loops.jsonl` is the source of `last_loop` / `last_loop_state` /
  `last_loop_at_ms` / `active_loop` on `records.get`, `records.search`/`list` summaries and
  `task.begin`'s `related_records`. A failed loop is shown as `failed` (with the failed iteration
  in `last_loop`) and remains searchable so the AI can fix the record; the record itself is not
  auto-edited.

| Tool | Arguments | Answer / behavior |
|---|---|---|
| `loops.start` | `record_id`; `iterations?` (1..=1000, default 1), `interval_ms?` (0..=60,000, default 0), `stop_on_failure?` (default true), `max_duration_ms?` (1,000..=28,800,000, default 3,600,000), `dry_run?`, `key?` | Validates synchronously, then starts the background worker and answers `{loop_id, state:"running", record_id, record_title, record_revision, iterations, interval_ms, stop_on_failure, max_duration_ms, actions_count, actions_hash, started_at_ms, started_by, task_id, next:{status, stop, hint}}`. `dry_run: true` answers `{loop_id, state:"dry_run", dry_run:true, ..., actions, estimated_calls}` and starts nothing (it does not register a loop or enter `loops.jsonl`). |
| `loops.status` | `loop_id`, `wait_ms?` (0..=30,000, default 0) | The loop view: `loop_id`, `state`, `iteration`, `iterations`, `completed_iterations`, `failures`, `failed_iteration`, `last_error`, `started_at_ms`, `ended_at_ms`, `stop_reason`, `record_id`, `record_title`, `record_revision`, `actions_hash`, `actions_count`, `started_by`, `task_id`, `interval_ms`, `stop_on_failure`, `max_duration_ms`, `iterations_log` (each `{iteration, started_at_ms, duration_ms, ok, actions:[...], failure_preview?}`), `iterations_truncated`, `failure_preview`. |
| `loops.stop` | `loop_id` | `{loop_id, state, stop_requested, already_terminal, completed_iterations, failures, next}`. Graceful: the current action finishes, then the loop stops `stopped`; a terminal loop is returned unchanged. |
| `loops.list` | `limit?` (default 10, max 50) | `{loops:[{loop_id, state, record_id, record_title, record_revision, iterations, completed_iterations, failures, failed_iteration, last_error, started_at_ms, ended_at_ms, stop_reason, started_by, task_id, actions_count, actions_hash, last_iteration?, failure_preview?}], count, limit, next}` newest first. |

A minimal record with a repro and a start:

```json
{
  "title": "Check the repository gates",
  "scenario": "Before pushing a change on this machine",
  "steps": ["Run scripts/check.sh --fast", "Read the summary"],
  "verification": "the script exits 0 and prints that every gate passed",
  "tags": ["runbook", "release"],
  "repro": {
    "workspace_root": ".",
    "actions": [
      {
        "tool": "runs.exec",
        "arguments": { "command": "sh", "args": ["-c", "scripts/check.sh --fast"] },
        "expect": { "exit_code": 0, "output_matches": "ok" }
      }
    ]
  }
}
```

```json
{ "record_id": "rec-…", "iterations": 3, "interval_ms": 1000, "key": "gate-check-1" }
```

**Errors:** `loop_not_ready` (unknown/removed record, inactive/deleted record, or no
`repro.actions`; `reason` says which), `loop_tool_denied` (tool not whitelisted, profile/scope/
grant does not allow it, or approval policy asks; `reason`: `not_whitelisted` / `not_allowed` /
`profile` / `requires_approval`, never a prompt), `loop_limit` (a loop is already running — data
names `loop_id` — or iterations/interval/max duration is out of bounds), `loop_not_found`
(`loops.status`/`loops.stop` named a loop outside the retained window; use `loops.list`),
`record_invalid` (action arguments fail the tool's schema/semantic rules, a regex does not
compile, or a path/`workspace_root` is outside the allowed root; `field` names the action path),
`record_key_conflict` (key reused with different start parameters), and the task gate's
`task_required` on the AI doors. A loop's `started_by`, `task_id` and `loop_id` appear on its
action audit rows; the loop does not stop when its task ends.

## AI tool profiles and the built-in catalogue

The device registry declares built-in tools in **17 capability groups** (`task`, `browser`,
`terminal`, `runs`, `files`, `memory`, `records`, `loops`, `monitor`, `system`, `host`, `screen`,
`forward`, `state`, `journal`, `plugins`, and the internal `txn` group). The **AI surface is
lean**:

- **Core profile (default, 49 tools):** `task.begin/update/end/status/list`;
  `browser.open/navigate/eval/click/type/screenshot/close/list`;
  `terminal.create/write/read/resize/close/list/screen/goal`; `runs.exec/status/list/get`;
  `files.read/write/mkdir/list`; `memory.append/update/delete/search/list/export`;
  `records.save/update/delete/restore/get/search/list`; `loops.start/status/stop/list`;
  `state.get`, `host.facts`, `screen.capture`.
- **Full profile (optional, per AI credential via the profile switch; the one-button **连接 AI** path uses the core default):** adds 19 management tools —
  `forward.add/remove/list`; `monitor.add/remove/list/probe/status`;
  `plugins.list/inspect/logs`; `system.process_list/process_kill/net_test`;
  `journal.get/read/day`; `host.restart`; `browser.shutdown`.
- **Never advertised to AI (8 operator-only/internal tools):** `txn.begin`, `txn.commit`,
  `txn.abort`, the page's `browser.cast`, the operator-only plugin mutations
  `plugins.add`/`plugins.remove`/`plugins.restart` (2.2.15 A3: installing a plugin runs
  unsandboxed code as the device user, so only the local page installs it), and the optional
  record purge `records.manage` (permanent deletion from the recycle bin; automatic recycle-bin
  cleanup never depends on it). The 76-tool registry is exactly 49 core + 19 full-only + 8
  operator-only/internal (`AI_CORE_TOOLS` / `AI_FULL_TOOLS` / `AI_INTERNAL_TOOLS` in
  `device/device/src/operator/access.rs`; the page's `GET /api/local/clients` `profiles` table is
  the same split). **AI doors refuse the eight at call time with JSON-RPC `-32602`** — the
  message names the tool and points at the advertised tools / Task API / operator page — before
  any task or transaction is created and before any target-side audit row (`/mcp` writes no audit
  row for the refusal; on `/mcp/all` the gateway records the refused attempt in its own
  caller-side audit); they are not callable on AI doors even if authorization alone would allow
  the token. A fleet token minted from the page gets the default scope of the 68 advertised tools
  (the 76-tool registry except these eight); none of the eight is in any AI profile. The page
  bridge, the local page and legacy/grant/principal doors keep internal paths; `txn` never
  appears on the page, no aliases map `txn.*` to Tasks, and there is no old-client compatibility.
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

Capability groups and what they do (the page's 设置 → 高级 → 工具目录 (Tool catalogue) lists the
authoritative schema of every tool the machine advertises):

| Group | Tools (names) | AI profile | Notes |
|---|---|---|---|
| `task` | `task.begin`, `task.update`, `task.end`, `task.status`, `task.list` | core | Task API; exempt from the legacy working-transaction gate |
| `browser` | `browser.list`, `browser.open`, `browser.navigate`, `browser.eval`, `browser.click`, `browser.type`, `browser.screenshot`, `browser.close`, `browser.cast`, `browser.shutdown` | core (browser actions/screenshot/close/list/open/navigate/eval/click/type); `browser.shutdown` full; `browser.cast` internal, never AI | one headless Chrome; first call starts it; screenshot returns an image block (default 512 KiB / 1280 px; `full` 8 MiB / 4096 px local `/mcp` only, refused over `/mcp/all`); `click {selector, button?}` and `type {selector, text, submit?}` take optional `target` |
| `terminal` | `terminal.create`, `terminal.write`, `terminal.read`, `terminal.resize`, `terminal.close`, `terminal.list`, `terminal.goal`, `terminal.screen` | core (terminal core subset; exact membership pinned by the registry profile table) | terminal Session = PTY/SSH/serial; `terminal.write`/`runs.exec`/`files.write`/`files.mkdir`/`host.restart` ask by default; `terminal.read` default page 64 KiB on a UTF-8 boundary, explicit `limit` up to 1 MiB local / 96 KiB over `/mcp/all` |
| `runs` | `runs.exec`, `runs.status`, `runs.list`, `runs.get` | core | a Run is not a PTY; output default 64 KiB, explicit `max_output_bytes` up to 1 MiB local / 128 KiB over `/mcp/all`; over-cap output is not retained (`next: null`, redirect to file, no re-run hint); history keeps previews only, past output not paged |
| `files` | `files.read`, `files.write`, `files.mkdir`, `files.list` | core | read default 64 KiB, paging with `cursor` / `max_bytes` up to 1 MiB local (128 KiB text / 640 KiB base64 over `/mcp/all`); a file >1 MiB is refused, not paged; `files.list` without `offset` returns an array and refuses a >1000-entry directory (the refusal message names `offset`); with `offset` it returns `{entries, offset, total, next_offset}` (≤1000 entries per page, `next_offset: null` at the end); `root` and `offset` are in the schema; writes/mkdir ask by default |
| `memory` | `memory.append`, `memory.update`, `memory.delete`, `memory.search`, `memory.list`, `memory.export` | core (memory core subset; exact membership pinned) | device-local memory store |
| `records` | `records.save`, `records.update`, `records.delete`, `records.restore`, `records.get`, `records.search`, `records.list`, `records.manage` | core (7: save/update/delete/restore/get/search/list); `records.manage` operator/page-only, never AI | device-local operation records in `<data>/records.jsonl`; append-only, compacted; active 5,000 / 64 MiB, recycle bin 200 / 8 MiB, 16 KiB per record; see "Operation records" |
| `loops` | `loops.start`, `loops.status`, `loops.stop`, `loops.list` | core | repro loops over one record's `repro.actions`: one running loop per device, serial actions, reports in `<data>/loops.jsonl` (newest 50 / 1 MiB); runs as the starting credential and never prompts; see "Repro loops" |
| `monitor` | `monitor.add`, `monitor.remove`, `monitor.list`, `monitor.probe`, `monitor.status` | full | up to 16 watched targets |
| `system` | `system.process_list`, `system.process_kill`, `system.net_test` | full | process inspection/kill, TCP test |
| `host` | `host.facts`, `host.restart` | `host.facts` core; `host.restart` full | host facts; restart through the launcher |
| `screen` | `screen.capture` | core | device screen capture via the helper; returns an image block (default 512 KiB / 1280 px; `full` 8 MiB / 4096 px local `/mcp` only, refused over `/mcp/all`), refused honestly when the helper/screen is unavailable |
| `forward` | `forward.add`, `forward.remove`, `forward.list` | full | local relay rules through SSH |
| `state` | `state.get` | core | device state document and health |
| `journal` | `journal.get`, `journal.read`, `journal.day` | full | reads this machine's record |
| `plugins` | `plugins.list`, `plugins.inspect`, `plugins.add`, `plugins.remove`, `plugins.restart`, `plugins.logs` | `plugins.list`/`inspect`/`logs` full; `plugins.add`/`remove`/`restart` operator/page-only (never AI; `-32602` on AI doors) | plugin host management; install only trusted (unsandboxed) code from the page |
| `txn` | `txn.begin`, `txn.commit`, `txn.abort` | **never advertised; refused on AI doors (`-32602`)** | internal legacy machinery only; page bridge/page/old tests; no aliases into Tasks; not shown on the page |

### Files listing and paging (shipped in 2.2.21; carried on 2.2.24)

`files.list` lists a directory under a declared root, name-sorted. Without `offset` it keeps the
old contract: an array of at most **1000** entries, and a directory over 1000 is refused with the
typed device error `files.list: the directory holds more than 1000 entries; files.list is capped
at 1000` — the message now tells the caller to pass `offset`. With a zero-based `offset`
(minimum 0) the answer is `{entries, offset, total, next_offset}`: at most 1000 sorted entries
from that position, `next_offset: null` at the end, and an offset past the end is an empty page
carrying the real `total`. `root` and `offset` are in the schema; `root` defaults to `workspace`
(always present), while `shared` is optional operator-configured storage and is refused when the
device was not launched with it.

The **Files tab** follows `next_offset` through a folder up to a **5000-entry display bound**.
Over that it reports the folder's real count and points to the terminal or a subfolder; it does
not silently truncate and does not call the folder unreadable. It keeps the total in the summary
(`N entries: F folders, M files`). A **typed device refusal** (the device answered; the folder
could not be read) says the machine could not read the folder/root, while only a **transport
failure** keeps the "check that the machine is online" sentence. The device itself can page any
folder; 5000 is only the page's display bound.

Live 2.2.24 evidence: 9VH `total=248`, 1 page, Files tab rows 248, summary `248 entries: 11
folders, 237 files.`; 84T `total=1172`, 2 pages, Files tab rows 1172, summary `1172 entries: 39
folders, 1133 files.`, no alert; the shared root is not configured on both and shows the typed
missing refusal. See `files-live-224.log` / `files_verify_224.py` and the 2.2.24 evidence root
`/home/zss/lf-evidence/2.2.24-release/`. (2.2.23: 9VH 247 and 84T 1,171.)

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
- **Explicit lifecycle.** AI `task.end`; operator backend end/pause/takeover/handback (the current
  page renders no such controls; break-glass stop/resume is the tray/menu and
  `scripts/operator-stop`); session close; browser pages close on task end; terminals/runs
  retained. The operator never has to wait for idle expiry to stop or steer a task.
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
floor 500 ms). **A2:** the current page declares `approval_ui=0` on its `/events` viewer —
when only non-approval viewers are connected, an Ask fails fast with `approval_unavailable` /
cause `no_approval_surface`, creates no pending row and does not wait; a legacy approval-capable
`/events` viewer keeps the flow below.

- **Default policy:** `ask_tools` is **empty** — routine terminal/files/runs/
  browser calls execute automatically under the token's scope; browser actions
  (`browser.open/navigate/eval/click/type`) default `allow`; read-only tools never ask (closed
  `READ_ONLY_TOOLS`; adding one is `invalid_policy`). Before 2.2.3 (the 2.2.1 canary) the default
  asked the five tools `terminal.write`, `runs.exec`, `files.write`, `files.mkdir`, `host.restart`;
  since 2.2.3 an operator-configured `ask_tools` entry still asks. A missing policy file uses the
  automatic
  defaults; a corrupt or unreadable file fails closed to the old five tools plus
  `browser_actions: "ask"` (never less asking).
  The device-local policy (`GET|POST /api/local/approvals/policy`) sets the default or a specific
  verified credential (`install`, `token:<record>`, `principal:<id>`, `grant` — never `clientInfo`):
  ask tools, browser actions `allow`/`ask`/`inherit`, revision CAS. The current page has no
  approval-policy editor (the product path has none; the page's 高级选项 only explains the
  no-approval-card posture). Changes are audited `approval.policy.updated`; the AI cannot change
  the policy; a corrupt policy falls back to built-in defaults (more asking, never less).
- **Flow:** `/events` pushes `approval.requested`; an approval-capable local page (a legacy
  approval-capable viewer, an API-driven operator or tests) shows the `等待确认` card with the
  tool, scrubbed argument summary, session and countdown, and the operator clicks `允许一次` or
  `拒绝`. **The current page renders no approval card**, so with only that page connected an Ask
  is not decided: A2 fails it fast with `approval_unavailable` (cause `no_approval_surface`) instead of
  parking; the supported default keeps `ask_tools` empty, and a legacy approval-capable `/events`
  viewer (old page, API-driven operator, tests) keeps the flow above.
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
  change or device stop. Page consumers live under `device/console-page/web/src/local/`
  (`observeApi.ts` / `observeState.ts` / `useTaskObserve.ts` / `useRemoteObserve.ts`), feeding
  the task thread's read-only `操作显示` card and its `放大` dialog; there is no editable
  cursor/input. The legacy `只读观察` overlay label belongs to the retained debug workbench.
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
- **Clear test tasks (probe-only, since 2.2.19; carried on 2.2.24).** `POST /api/local/operator/tasks/clear-tests {}` removes only
  *ended* release/acceptance probe tasks (explicit `api` tasks with the `Summrise Release Probe…`
  client or an `R-3 … probe` title; a bare `Release…` title is not a marker, so a real task that
  starts with that word stays) from this boot's retained task list and recent call cards;
  running probes, real tasks, audit rows and transactions stay. The page's
  `清除发布测试任务 (N)` button and `summrise-ops release-cleanup` use it; audited as
  `operator.tasks_cleared`.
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
- **Fleet token (`srm_…`)** — the group credential, minted/revoked by a group admin in **设置 → AI 接入**
  (or the group panel), scoped to an explicit non-empty list of group machines, a tool
  set, destructive consent and optional expiry. Shown once; stored only as a hash; the target
  verifies it from its merged group state on every call. Removing a machine tombstones tokens
  scoped to it; an admin removal or leave, a **policy change** or an explicit epoch bump advances
  the token epoch, and all old fleet tokens (including short-lived QR invite tokens) must be
  re-minted/re-onboarded. The policy response carries `tokens_revoked`/`revokes_fleet_tokens` and a
  `warning` that says so. `last_used` is not tracked per call; use Activity, whose rows can be
  searched by token name (`credential_name`) when the row was written after
  2.2.12. **A token's `tools` list is a snapshot from its mint time.** A page-minted token without
  an explicit list gets the *current default*: the 68 advertised AI tools — the 76-tool registry
  except the eight operator-only/internal tools (`txn.begin`, `txn.commit`, `txn.abort`,
  `browser.cast`, `plugins.add`, `plugins.remove`, `plugins.restart`, `records.manage`; earlier
  snapshots were 60 tools before the plugin hardening and 57 before records/loops were added).
  When a
  later release adds tools, older tokens keep their signed snapshot: they still work, and the
  credential API reports the token's tool count against the current default plus `missing_tools`,
  `extra_tools` and a stale-scope warning. Re-mint the token and update the client to pick up newer tools (for
  example `task.*`); the backend never rewrites an existing token's scope. Tokens minted before
  2.2.12 had older snapshots (the two then used by AI clients — `work-dsh-mcp`, `local-dsh-mcp` —
  had 57 tools, missing `task.*` and `browser.click`/`browser.type` and carrying the four internal
  entries; the other three had 39 or 52). They were not rotated automatically; on 2026-12-24 the
  five active tokens were re-minted to the 60-tool default with the same names and device scopes,
  the pre-2.2.12 snapshots were revoked, and the two DSH clients were updated. Later default
  changes (the 68-tool default) again leave older tokens on their signed snapshots until an
  operator re-mints them; `GET /api/group/tokens` reports `missing_tools` (for example
  `records.*`/`loops.*` on a 60-tool token) and `extra_tools`.
- **New tokens include `task.*`** (not in the internal control-plane exclusion; exempt from the
  working-transaction requirement but still subject to the token's `tools` allowlist). Old tokens
  without `task.*` need not work; no old-token control-plane bypass exists. A new token no longer
  includes the eight operator-only/internal tools by default (they were never advertised to AI and
  remain refused on AI doors); tokens minted before 2.2.15 keep their signed 60-tool snapshots and
  show `extra_tools` in **设置 → AI 接入** (the clients API) until re-minted. A token minted
  before records and loops (or from a 60-tool snapshot) keeps working for its existing tools; to
  let its client use `records.*`/`loops.*`, re-mint it or edit its tool scope.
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
  otherwise the first in-scope machine's catalogue; an explicit
  `params.arguments.device` selects another machine's catalogue. The target never forwards to a
  second device.
- `tools/list` accepts `params.capability` / `params.capabilities`; canonical dotted names are
  advertised; no duplicate flat aliases. `txn.*`, `browser.cast`, the operator-only plugin
  mutations (`plugins.add`/`remove`/`restart`) and `records.manage` are not advertised and are
  refused (`-32602`) at call time on this door. A default fleet token minted from the page
  excludes the eight operator-only/internal tools from its scope (68 tools).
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

The fanout has a **1.5 s per-peer / 5 s overall budget**, so a slow peer's target rows can be
missing from the merged answer (it is labelled partial/unreachable); that is a product limit,
not a defect. In the 2.2.24 R-3 run attempt 1 was `partial=true` (84T `timeout`); the R-3
evidence tooling reads `partial`/`unreachable`/`members` and retries a partial window up to 2
times (2 s apart), so attempt 2 was complete (`partial=false`, `unreachable=[]`,
`rows=21 r3=20 task_rows=19 target=19 probe=0 gaps=0`) and the standard window passed **15/15
checks** (the 14 attribution checks plus `group_window_complete`), with no explicit
`--extra-raw` target-authoritative merge needed. (2.2.23 history: attempt 2 complete with
`rows=23 r3=22 task_rows=21 target=21 probe=0 gaps=0`, 15/15.) A partial window is never a PASS
without an explicit merge; if rows remain missing after retries, read the target's local audit
(`GET /api/group/audit?limit=500` on the target) and merge target-authoritatively. Treat
Activity as advisory. See [RELEASE.md](RELEASE.md),
`/home/zss/lf-evidence/2.2.24-release/R-3-20261231/` and (2.2.23 history)
`/home/zss/lf-evidence/2.2.23-release/R-3-20261231/`.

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
      X-Summrise-Client-Id: dsh-local
      X-Summrise-Client-Name: DeepSeek Harness
      X-Summrise-Client-Version: 0.4.0-rc.2
    toolLoading: on-demand
```

Replace `<port>` with `<data>\device.port` and the bearer with the install token (on a Windows
install, `<install>\data\token`; earlier releases used `C:\ProgramData\Summrise\token`). Keep the header out of the repository or have
the deployment inject it from a secret. On the current page, **设置 → AI 接入 → 连接 AI** produces
one connection code: standalone it calls `POST /api/local/connect` (install token, endpoint
`/mcp`); in a joined group an admin's **连接 AI** mints a this-machine fleet token
(`POST /api/group/tokens`, explicit machine list) and the endpoint is `/mcp/all`. It copies the
`summrise://connect?…` URI and the same facts in plain language (endpoint, token, client id/name,
permission, expiry), and shows the same payload as a QR code. No token is rendered inline in the
page. Send the code to the AI; DSH does not yet consume the URI or QR directly, so the AI
configures its MCP client from the endpoint, bearer and identity headers above. The manual block
under **高级选项** shows the endpoint and token file/command. Tools appear under
`mcp__summrise-device__<tool>`.

For a joined group, the same client points at `http://127.0.0.1:<port>/mcp/all` with a fleet token
(`srm_…`), minted in **设置 → AI 接入 → 连接 AI** (or the group panel); every tool call names its
target in `device` unless the token names exactly one machine. The target verifies the caller,
token, epoch and scope directly. The same two identity headers apply to `/mcp/all`. A token's own
`allow_destructive` and the group policy gate destructive tools. On the current page, the default
**连接 AI** in a joined group mints one long-lived, this-machine-only, operating token
(`allow_destructive: true`, no expiry); **高级选项 → 临时只读连接** mints one this-machine,
core-tools, `allow_destructive: false` token with a 30-minute TTL. The page lists and
revokes/rotates both the fleet connections and the local install credential in **AI 连接**.
The final Task API and `/mcp/all` shipped in the 2.2.1 canary and are current in 2.2.24;
the hostless cutover was executed on 2026-12-20 and the 2026-12-20 acceptance is signed **accepted
canary, PARTIAL / WAIVED** (`R-3` NOT RUN on 2026-12-20).

## Security and limits

- **Local only by default.** The page and local `/mcp` are served on this machine's loopback
  listener; the OS account is the operator boundary. No public MCP origin is promised; the old
  public origins are retired.
- **The install token is the local AI credential, not a page login.** It authorizes this machine's
  AI surface, but the approval policy still applies per Call. Treat `<data>/token` as the machine's
  password; the page, audit and logs never print it.
- **The page has no secret to steal.** No login route, operator token, session cookie or public
  origin; the page bridge is gated by loopback + same-origin only. AI tokens never grant page admin
  rights; approval/pause/takeover/handover/end are decided only on the target's local page
  channels (the current page renders no such controls; break-glass is the tray/menu and
  `scripts/operator-stop`).
- **Group credentials are verified at the target on every call.** No aggregate/router authority;
  group pages observe remote Tasks read-only and cannot decide approvals or steer a remote machine.
- **Default policy and limits.** `ask_tools` default as in §Approvals; read-only tools never ask;
  browser actions allowed by default. MCP body cap 8 MiB; mesh frame 1 MiB; plugin call timeout
  120 s (`PLUGIN_TIMEOUT`); `runs.exec` up to ten minutes; pending approvals 32 / 4 per holder / 4
  per task; observation 8 connections / 4 per task / 16 sessions, ≤2 fps, browser frame ≤512 KiB,
  terminal/run ≤16 KiB; task slots 20 (8 per holder), ended retention 64; internal
  `txn.*`/`browser.cast`/`plugins.add`/`remove`/`restart` hidden and refused at call time on AI doors.
- **Implementation and acceptance.** The final Task API, profiles, approvals, observation and page
  shipped in the 2.2.1 canary and are carried through 2.2.24. The signed 2026-12-20 acceptance is
  **accepted canary, PARTIAL / WAIVED** (`R-3` NOT RUN then; 2.2.24 reruns are evidence, not a new
  sign-off). The signed report records **`R-6` SIGNED** (dated, with waivers/known issues);
  `R-1` visual/serial and the independent visual/a11y audit remain limited/waived, and no full
  visual/a11y PASS is claimed. E2a is internal trust only; E2b public trust is OWNER/open.

## A quick check

With the install token and endpoint in the shell (on the machine itself):

```bash
TOKEN="$(cat <data>/token)"    # <install>\data\token on a Windows install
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
  -H 'X-Summrise-Client-Id: curl-check' -H 'X-Summrise-Client-Name: Curl check' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"task.begin","arguments":{"title":"Inspect this machine","plan":[{"title":"Read host facts"}]}}}'

# 3. a call inside the current task (task is inherited; _meta.summrise.plan_step maps it to step 0)
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -H 'X-Summrise-Client-Id: curl-check' -H 'X-Summrise-Client-Name: Curl check' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"host.facts","arguments":{},"_meta":{"summrise":{"plan_step":0}}}}'

# 4. end the Task with a receipt
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -H 'X-Summrise-Client-Id: curl-check' -H 'X-Summrise-Client-Name: Curl check' \
  -d '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"task.end","arguments":{"task_id":"<task-id from step 2>","outcome":"completed"}}}'
```

`task.begin` answers the work badge (`task_id`, `title`, `state`, `started_at_ms`, `plan`,
`origin`, `client?`, `idle_timeout_ms`, `idle_expires_at_ms`, `next`). Step 3 has no `txn`
argument; the current task supplies the work context. An explicit task uses
`"_meta":{"summrise":{"task":"<task-id>","plan_step":0}}`. A bare non-ambient call with no task
is refused `task_required`; ambient reads need no task but still need the identity headers. A
request without the bearer is `401` before the body is read. `tools/list` needs no headers; the
example above adds them on `tools/call`.

`tools/list` returns the core profile (or full, if the credential is set to full), filtered by the
token's tools:

```bash
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":5,"method":"tools/list","params":{}}'
```

A Call that hits the confirmation policy fails fast with `approval_unavailable` / cause
`no_approval_surface` on the current page (there is no per-call approval surface); a legacy
approval-capable `/events` viewer keeps the bounded pending/allow/deny flow. For `/mcp/all`, use
a fleet token and add `device` to a call (or rely on
the single-machine token rule). The full quickstart is in [`QUICKSTART.md`](QUICKSTART.md).

## Legacy and retired

- **`txn.*` / legacy transactions** — internal machinery only; never advertised to AI or shown on
  the page; no aliases into the Task API; `approval_required` and `txn_*` codes are legacy-internal
  only. Old clients that expected the legacy model need not work (operator D6/D11).
- **The public console and hub-entry page** — `console.saisi.online`, the hub-entry operator page,
  login routes/cookies, operator-minted grants and hub-entry tokens are retired.
- **The public MCP door (`mcp.saisi.online`)** and the per-device door routes are retired; the
  2.2.0 fixed-host mode and its private listener are kept only for 2.2.0 rollback and are never
  hostless authority.
  Hostless targets refuse legacy console/root/subkey grants (`legacy_grant_refused`).
- **The old Connect sheet, hub-entry token lists and five-destination console** are gone with that
  page; the current page's 设置 → AI 接入 (connections, tokens, endpoints) and settings tabs replace them.
- **No old-client compatibility.** No legacy `txn.*` -> Task aliases, no old-token control-plane
  bypass, no `session_required` / `approval_required` / `-32002` requirements on new AI flows.

See [MASTER-DESIGN.md](MASTER-DESIGN.md) for the design, [ARCHITECTURE.md](ARCHITECTURE.md) for
the runtime map, [operators' runbook](OPERATIONS.md) for installation/update/hub procedures, and
[QUICKSTART.md](QUICKSTART.md) for the operator path.
