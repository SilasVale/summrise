# Quick start: an installed device to a first Task

The short path: install, open this machine's local page (use it alone or join a group), connect an
AI client, begin a Task, make a call, add a plugin. There is no browser console and no sign-in. The
long forms are [`CONNECT-MCP.md`](CONNECT-MCP.md) (client contract, Task API, tools, approvals) and
[`PLUGINS.md`](PLUGINS.md) (plugin contract). The product statement is [`PRODUCT.md`](PRODUCT.md);
the final design is [`design/2026-12-18-mcp-api.md`](design/2026-12-18-mcp-api.md).

> **2026-12-29 update (current canary `v2.2.20`).** `v2.2.20` is a task-list ghost-fix patch
> release on 2.2.19 — no protocol, topology, group-state, data-layout, token-format or
> page-layout change. The local `/events` opening tail is marked as replay and ignored by the
> page's AI task state, the live `operator.tasks_cleared` event is applied, and authoritative
> `/api/local/tasks` reads reconcile the list, so cleared release/acceptance test tasks no longer
> come back as ghost rows. The 2.2.19 page-fix pass (quiet task thread, browser-following
> first-visit language, `清除测试任务 (N)` + `POST /api/local/operator/tasks/clear-tests {}`,
> `summrise-ops release-cleanup` ending and clearing test records) and the 2.2.18/2.2.17/2.2.16
> rules stand (E2a internal-trust signing only; E2b public trust OWNER/open; SmartScreen may
> still warn).
> Rollback target **`2.2.19`** (also retained: 2.2.18/2.2.17/2.2.16/2.2.15/2.2.14/2.2.13/2.2.12/2.2.11/2.2.10/2.2.9/2.2.8/2.2.7/2.2.6/2.2.5/2.2.4); see
> [RELEASE.md](RELEASE.md) and the 2026-12-29 v2.2.20 acceptance addendum.

## 1. Install

Install from a release; assets, silent flags and uninstall are in
[`OPERATIONS.md`](OPERATIONS.md#install-from-a-release):

```bat
SummriseSetup-<version>-<channel>.exe /S /D=C:\SummriseInstall
```

The version to install is what the release pointer reports; do not treat a version pinned in these
docs as current — read the configured release source and [`RELEASE.md`](RELEASE.md) first. The
2.1.0 draft/tag is held and obsolete; the published release is the 2.2.20 task-list ghost-fix patch canary.
The hostless cutover was executed on 2026-12-20, and the 2026-12-20 acceptance is **accepted
canary, PARTIAL / WAIVED** (`R-3` NOT RUN); see [`RELEASE.md`](RELEASE.md) and the 2026-12-29
v2.2.20 addendum.

The device's own page is loopback only and has no login — if you can read it, you are on the box.
Published canary devices listen on `127.0.0.1:18090`; the compiled default **7737** and the old
**18080** default are refused on those builds. The authoritative value is the port in
`<data>\device.port` (`%ProgramData%\Summrise\device.port`): the service is up when
`curl http://127.0.0.1:<port>/api/health` answers. From another machine neither port is reachable;
a joined group extends the same page to the group's machines directly over the operator's private
network (LAN, VPN, Tailscale, ZeroTier) — the page calls a target through one direct hop.

The tray finds the port without a constant: the device writes `<data>\device.port` (SYSTEM-only)
**and** `%ProgramData%\SummriseHelper\device.port`, which inherits ProgramData's user-read ACL; the
shell reads the data file, then the user-readable copy, then the default. A shell that can read
neither dials 7737 — the symptom that looks like "the tray is dead and 7737 does not open".

## 2. Use it alone or join a group

A machine is usable on its own as soon as it is installed: open Summrise and choose **Use this
machine only** on the onboarding card. Nothing is enrolled and no network is needed.

A group is the operator's own machines sharing one signed group state; there is no host machine to
create, run or keep online. To start one, choose **Create a group** on this machine: it becomes
the first admin. Creation asks for a group name and a **64-hex recovery-anchor public key**
generated and kept offline. The operator generates the key pair with the offline anchor tooling
and runbook (slice 5), keeps the private key off every runtime machine, and pastes only the public
key here. There is no in-page keygen and no create-without-anchor; the page never asks for, shows
or stores the anchor private key. Losing the anchor removes break-glass recovery (normal admin
changes continue by quorum), and anchor compromise is root compromise.

To add another machine, an admin creates an **invite** in this machine's group panel: a one-time
code, an invite link (`summrise://join?…`) and bootstrap hints (peers plus direct addresses or an
optional broker). On the new machine choose **Join a group** and paste the invite link or enter
the code. There is no address field and no 64-hex peer id to type; the invite link and code are
all the joining machine needs. The join reaches a bootstrap peer on the operator's private
network and merges the signed group state from it; the group id and the signed state are the
truth, and the hints are only bootstrap data. The join answers with a named error when the invite
is expired, already used, cleared by an admin change, or not yet merged on the peer it reached
(`invite_not_synced` — try the other hint or Retry). A machine belongs to at most one group. There
is no public hub entry URL and no browser console to sign in to.

**Admin changes and warnings.** Admin changes (promote, remove, rename, leave, policy, epoch and
recovery) are proposals that the admins sign together; a member is promoted only with that
machine's own acceptance, and a pairing code only correlates the request — it never grants admin
by itself. Finish one admin change before starting another. Every admin change clears outstanding
invite codes and may drop in-flight token, invite or rename changes: **reissue them**. Two valid
admin changes at the same generation with different eligible signer sets pause admin changes at
the previous group state (a **deadlock**) until an **anchor-signed recovery** change resolves it;
any changes or invites carried by the retracted change are dropped and must be reissued. With one
admin, removing or losing that admin needs the anchor; with two admins, every admin change needs
both and neither can remove the other without the anchor; with three or more admins, the other
admins can remove one lost or compromised admin without the anchor. A rogue admin quorum cannot
rotate the anchor. Removing an admin or an admin leaving, a policy change or an explicit epoch
bump advances the token epoch, so existing fleet tokens (and QR invite tokens) must be
re-minted/re-onboarded; removing a non-admin member tombstones the tokens scoped to that
machine. A removed machine keeps its local data and local tabs, shows a removed notice, and can
re-join only with a fresh invite from an admin. **Admin changes** and **Recovery** are sheets in
the group panel. A recovery prepared on a removed or offline machine must start from the canonical
head that an honest member (or backup) holds — a stale predecessor is invalid.

If this machine has not merged the latest group state the page says **out of sync**: it shows the
last state it merged, keeps local tabs working, and offers **Sync now** / Retry. Reachability and
Activity are this machine's observation and fan-out — as seen from here, from reachable machines
only — not a global claim.

**2.2.0 canary record (historical).** The 2.2.0 canary keeps the earlier host-based group: the
`vm2` machine runs the 2.2.0 group role, existing `9VH`/`84T` join with their existing identity, a
fresh device cannot enrol, Create a group is deferred, and the 2.2.0 group role's private
MCP listener is deferred. Those boundaries belong to 2.2.0 and are superseded by the approved 2026-12-18 design and the operator-run migration / rollback runbook; do not treat them as
current behavior. The legacy hub-entry browser flow (operator sign-in and console-origin
enrolment) is retired; `--enroll` remains only the `/devices` bootstrap, not a group join.

## 3. Open the local page

Open Summrise (or `http://127.0.0.1:<port>/` on this machine). There is no sign-in, operator token
or session cookie: the page is served on loopback and guarded by the loopback/same-origin gate, so
if you can open it on the box, you are the operator.

The page is one local page: one left rail **工作台** / **设置**, one topbar; 设置 has tabs **AI 接入**,
**更新**, **设备与群组** and **高级**. The **工作台** is the one-task page's task-thread record:
the read-only `操作显示` card inside a running task (honest live/paused/disconnected badge, newest
real frame, one `放大` dialog with 画面/终端/命令 tabs), the `本机工具` drawer, and the 2.2.14
read-only desktop workbench only under 高级 → 旧版桌面视图（调试）. It renders no pause/resume,
approve/reject, approval cards, takeover/handback, end, cancel or retry control and no
screen/mouse/keyboard input; the operator observes and switches views, and local
Terminal/Files/Runs/Screen tools stay operator-driven. Since 2.2.19 the task thread is quiet (no
`· 只读` suffix or `只读记录` footer, no bookkeeping activity rows, `runs.exec` args not repeated),
first-visit language follows the browser (`zh` → 中文, else English; a manual 中/EN switch
persists), and Tasks offers `清除测试任务 (N)` when ended release/acceptance test records exist.
Break-glass stop/resume is outside the page: the tray/menu **Stop AI Work** / **Resume AI Work**
and `scripts/operator-stop`. The page declares `approval_ui=0`, so an `ask_tools` /
`browser_actions=ask` policy fails fast with `approval_unavailable` while only this page is
connected (a legacy approval-capable page keeps the flow).

Onboarding is one card with three choices: **Use this machine only**, **Create a group**, and
**Join a group**; while local there is no group panel entry, and joining later is via
设置 → 设备与群组 (the group panel) and onboarding. [`PRODUCT.md`](PRODUCT.md) owns the page shape and rules; the
navigation design record is
[`design/2026-12-21-navigation-redesign.md`](design/2026-12-21-navigation-redesign.md); the
current page records are
[`design/2026-12-28-foolproof-pages.md`](design/2026-12-28-foolproof-pages.md) and
[`design/2026-12-28-ai-access-connect.md`](design/2026-12-28-ai-access-connect.md), and the
2.2.14 workbench record (historical; retained only under 高级 → 旧版桌面视图（调试）) is
[`design/2026-12-26-desktop-workbench.md`](design/2026-12-26-desktop-workbench.md). The
local-origin real-browser gate is `npm run gate:local` in `device/console-page/web` (8 legs since
2026-12-28: local, home, states, layout, access, update, devices, en; the 2.2.14 and 2.2.15
releases had 7).

## 4. Connect a client

The page's **设置 → AI 接入** tab shows the endpoints, the install-token path and the AI
connections. Since 2.2.18 its first level is one zero-input **连接 AI** action (one connection
code + QR), one merged **已连接的 AI** list with **断开**, and a closed **高级选项** holding the
manual MCP facts, the 30-minute read-only connection and the approval/emergency-stop reference.
The client contract is [`CONNECT-MCP.md`](CONNECT-MCP.md).

1. **Local endpoint.** This machine's MCP URL is
   `http://127.0.0.1:<port>/mcp` with the install token from `<data>\token`:

   ```http
   POST http://127.0.0.1:<port>/mcp
   Authorization: Bearer <install token from <data>\token>
   ```

   The install token is standing authorization for this machine's AI surface; the approval policy
   still applies per Call. Treat it as the machine's password.
2. **Group endpoint.** On a joined machine, `http://127.0.0.1:<port>/mcp/all` with a fleet token
   (`srm_…`): each call names its target in `device` unless the token names exactly one machine.
   The calling machine sends the call **directly to the target** (one hop); the target verifies
   caller membership, the token record and hash, epoch, explicit machine list, tool scope,
   destructive consent and expiry itself. A page grant is refused on `/mcp/all`. The hostless
   transport shipped in the 2.2.1 canary (merged at `5ef77ce9`) with the final Task API on this
   door; the hostless cutover was executed on 2026-12-20 and the acceptance is **accepted canary,
   PARTIAL / WAIVED** (`R-3` NOT RUN).
3. **Task language.** New clients use only the Task API: `task.begin` → Calls → `task.end`; no
   `txn` argument, no legacy compatibility. Call binding and auto ad-hoc tasks are in
   [`CONNECT-MCP.md`](CONNECT-MCP.md#task-api--the-way-new-clients-work).
4. **Tokens.** Local `/mcp` uses the install-token file. Fleet tokens are minted and revoked in
   **设置 → AI 接入** (or the group panel) by a group admin: in a joined group the default
   **连接 AI** mints one long-lived, this-machine-only, operating token, **高级选项 → 临时只读连接**
   mints a 30-minute this-machine read-only token, and **已连接的 AI → 断开** revokes a connection
   (or rotates the local install token). Existing multi-machine fleet tokens still carry an
   explicit non-empty machine list, a tool set, destructive consent and optional expiry; the
   value is shown once (connection code) and stored only as a hash. `last_used` is not tracked
   per call; use Activity to see calls. AI tokens are client credentials, never a
   way to sign in to the page or gain admin rights.
5. **Profiles.** By default an AI credential gets the lean **core** profile (38 tools); the
   **full** profile (assigned per credential; the one-button **连接 AI** path uses the core default) adds 19 management tools (57 advertised);
   7 tools are operator-only/internal — `txn.*`, `browser.cast` and `plugins.add`/`remove`/
   `restart` — and are never advertised to AI. The AI full profile keeps `plugins.list`/`inspect`/
   `logs`; the page/legacy catalogue stays at 64 tools. Profiles filter `tools/list` only
   (list-only: authorization is unchanged); the exact 38/19/7 split is pinned in
   `device/device/src/operator/access.rs`.

## 5. Make the first call

Any streamable-HTTP MCP client takes the endpoint and the bearer. With the token and endpoint in
the shell:

```bash
TOKEN="$(cat <data>/token)"
ENDPOINT='http://127.0.0.1:<port>/mcp'
```

Initialize (this captures `clientInfo` for display attribution), begin a Task, make a call in it,
and end it:

```bash
# 1. initialize
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"curl","version":"0"}}}'

# 2. begin a Task — becomes this connection's current task
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"task.begin","arguments":{"title":"Inspect this machine","plan":[{"title":"Read host facts"}]}}}'

# 3. call inside the current task (_meta.summrise.plan_step maps it to step 0)
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"host.facts","arguments":{},"_meta":{"summrise":{"plan_step":0}}}}'

# 4. end the Task and read the receipt
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"task.end","arguments":{"task_id":"<task-id from step 2>","outcome":"completed"}}}'
```

- `task.begin` answers `{task_id, state:"running", started_at_ms, plan}` and makes the task the
  connection's current task, so later calls omit `_meta.summrise.task`. A bare call with no task
  creates an ad-hoc task (`origin: "auto"`, no plan). `task.list` recovers your own tasks after a
  disconnect; `task.update` changes title/plan; `task.status` reads state and counters.
- No `txn` argument is sent. `txn.*` is internal legacy machinery, never advertised to AI and
  never shown on the page. Old `txn.begin/commit/abort` flows are not a compatibility goal.
- The supported default keeps `ask_tools` empty, so routine Calls do not wait for approval;
  browser actions are allowed by default and read-only tools never ask. An operator-configured
  `ask_tools` policy asks on the target local page: an approval-capable page (pre-2.2.14 UI,
  API-driven operator or tests) can choose `允许一次` or `拒绝` within the bounded wait (60 s TTL),
  and with no active page the call returns `approval_unavailable`. The 2.2.14+ workbench renders
  no approval card and declares `approval_ui=0`: 2.2.15 A2 fails an Ask fast with
  `approval_unavailable` / cause `no_approval_surface` (no pending row, no 60 s wait) while only
  non-approval viewers are connected; a legacy approval-capable `/events` viewer keeps the flow.
  The page's 高级选项 explains the no-approval-card posture (a call that needs confirmation does
  not run and does not wait). The policy itself is device-local (`GET|POST
  /api/local/approvals/policy`); the 2.2.18 page has no policy editor.
- Task `status` is `running` (with optional `paused` / `ai_detached` flags), `handed_over`,
  `completed`, `aborted` or `expired`; 30-min idle expiry is last-resort cleanup, and a full slot
  pool evicts the oldest idle running task. Device restart loses live tasks; old ids answer
  `task_unknown`.
- On `/mcp/all`, add `device` to calls unless the fleet token names exactly one machine; the
  same Task flow applies.

You can also skip the client for a first look: **设置 → 高级** lists every tool the machine
advertises with its schema.

## 6. Add a plugin

A plugin adds a capability the built-ins do not have. It is an MCP server installed from a directory
on the device; its tools appear behind the same endpoint, under the same token, approval policy and
record.

1. On the Windows machine, copy the native reference from the repository root
   (`examples\plugins\hello`) to `C:\SummrisePlugin\hello`, then build its `hello.exe` there with
   `rustc -O main.rs -o hello.exe` (see
   [`examples/plugins/hello/README.md`](../examples/plugins/hello/README.md)). No plugin ships with
   the installer; the example is source you build and install yourself.

2. In the page, **设置 → 高级 → Plugins → Add plugin**, paste `C:\SummrisePlugin\hello`. The
   path field calls `plugins.inspect`, which reads the manifest and starts nothing; **Add and run**
   stays disabled until the path is valid. The trust sentence is above the button:

   > This runs the plugin's code with this machine's privileges. Install only code you trust.

3. The row shows **Running**, its namespace and its tool count. The same page's catalogue lists
   `hello.greet` with its schema. Plugin mutations are **operator-only** in 2.2.15: the page
   (设置 → 高级 → Plugins) installs, removes and restarts; an AI full-profile credential keeps
   `plugins.list`/`inspect`/`logs` only, and an AI call to `plugins.add`/`remove`/`restart` is
   refused with `-32602` (the AI surface is 38 core + 19 full = 57 advertised + 7
   operator-only/internal). Plugin code runs unsandboxed as the device user — install only code
   you trust. A plugin tool is a tool like any other: under an explicit ask policy it needs an
   approval-capable local page to decide; with the default empty `ask_tools` it executes
   automatically. **Remove** forgets the plugin and stops its process; it never deletes
   `C:\SummrisePlugin\hello`.

The full contract is [`PLUGINS.md`](PLUGINS.md). The old console-host end-to-end script retired
with the console crate; the page path and the device's own tests are the current proof.

## 7. Revoke the token

The local `/mcp` credential is the install-token file `<data>\token`; it is this machine's AI
credential and is read at device startup. Since 2.2.18, **设置 → AI
接入 → 已连接的 AI** can disconnect the **本机 AI** row by rotating the install token
(`POST /api/local/install-token/rotate` overwrites the file in place and updates the running
device): every local `/mcp` client using the old token is refused on its next request, and a
fresh **连接 AI** is needed to obtain the new value. (2.2.17 and earlier had no install
disconnect.) Group fleet tokens are minted and revoked in **设置 → AI 接入** (or the group
panel) by a group admin: the next request with a revoked token is `401` from the target, and the
value is never shown again (create a new token and update the client's configuration). A peer
that has not yet merged a revocation or removal may still accept the old credential until it
syncs. Removing an admin or an admin leaving, a policy change or an explicit epoch bump advances
the token epoch and all existing fleet tokens (and QR invite tokens) must be
re-minted/re-onboarded; after a policy change the page's AI 接入 help says the same.

## 8. Local only: this machine's own door

A device is usable by the machine it runs on with no group at all. The install token at
`<data>/token` — `<install>\data\token` on a Windows install (W3 data layout) — is the local AI
credential: reading that file (as an administrator) is what proves you own the box. It is standing
authorization for this machine's AI tools, including destructive ones, but it does **not** bypass
an explicit approval policy: a Call that hits the policy needs an approval-capable local page to
decide `允许一次` or `拒绝`; the current page declares `approval_ui=0` (no approval card, so an
explicit `ask_tools` policy fails fast `approval_unavailable`), and the supported default keeps
`ask_tools` empty. Treat the file as this machine's password; the page never prints it.
**设置 → AI 接入** shows the loopback endpoint via **连接 AI** (one connection code + QR) and the
manual block under **高级选项** (`http://127.0.0.1:<port>/mcp`, the token file's path and read
command, and a client configuration with the value left out). Send the 64 characters as the bearer, without the file's trailing newline.

## 9. When it does not work

| What you see | What it means |
|---|---|
| `402`/`403`/`-32001` on a group call | The tool is outside the fleet token's tool set, the token is stale/revoked, or the target refused the caller (non-member, stale epoch, legacy grant). Mint a token that includes the tool and names the machine; the local `/mcp` door takes the install token only. |
| `401` | The bearer was not accepted: missing/not a bearer, or not this machine's install token on local `/mcp` (a fleet token or grant is refused there). For `/mcp/all`, a revoked, expired, out-of-scope or stale-epoch fleet token is also `401`; mint a new one. |
| `approval_denied` / `approval_expired` / `approval_cancelled` / `approval_unavailable` | The operator denied the Call, the bounded wait expired, the pending approval was cancelled (disconnect, task end/pause/handover, page closed), or no approval-capable local page was connected to decide. On the 2.2.14+ workbench (no approval card, `approval_ui=0`) an Ask fails fast with `approval_unavailable` / cause `no_approval_surface`; a legacy approval-capable page keeps the pending/allow/deny flow. No side effect ran. Re-issue the Call only if still appropriate. |
| `task_unknown` / `task_ended` / `task_not_owned` / `task_session_mismatch` | The task id is unknown/evicted/expired (or lost on a device restart), the task already ended, the caller does not own the task, or an explicit task conflicts with a Session-inherited task. Use `task.list` / `task.status`, or begin a new task. |
| `operator_paused` / `task_paused` / `task_handed_over` | The local operator paused all local AI or this task, or took the task's Sessions over. The AI cannot resume or reclaim; the operator resumes or hands back through the local operator API, the desktop tray/menu **Resume AI Work**, or `scripts/operator-stop resume` (the 2.2.14+ workbench renders no such control). |
| `session_not_owned` | The Session belongs to another holder (another page, machine or AI client). The page never auto-attaches; use a Session this holder owns. |
| `plan_step_invalid` | `_meta.summrise.plan_step` is not an integer, has no plan, or is out of range. Fix the step or omit it. |
| `too_many_tasks` | Live task slots are full (20 total, 8 per holder) and none was evictable. End a finished task or retry after an idle task expires. |
| `429 rate_limited` | A target or refusal rate limit tripped. Back off with jitter after `Retry-After`; the page shows a named state and does not poll in a loop. |
| `504`, timeout payload | The call outlived its deadline class or the caller disconnected; the target returned a structured timeout/cancel before the caller limit. Check Activity for whether the tool ran; retry with the right class, or use the 640 s caller floor / an async run for `runs.*`. |
| `404 unknown_device` | On `/mcp/all`: the `device` names no machine in the token's explicit list (or the machine was removed). Unknown, removed and non-member targets answer the same refusal. |
| `503` with `retry_after_ms` | The target is unreachable from this machine (offline, between reconnects, no route, busy), or a join could not reach a bootstrap peer (`target_unreachable`, `join_unreachable`, `invite_not_synced`). Retry after that many milliseconds; 群组 · 机器 says whether this machine observes it back. |
| `AI 已断开` in the topbar | The stateful AI session disconnected; in-flight calls and pending approvals cancelled without side effects; the task stays resumable for the same holder. Reconnect the client or use `task.list` / `_meta.summrise.task`. `/mcp/all` is stateless between calls and does not report between-call disconnects. |
| The machine says **offline** right after joining | Presence is this machine's mesh observation, not a global view: a peer may be offline here while online elsewhere, and a machine that just (re)joined can take a refresh cycle to be observed. A machine in a partition keeps its last merged state and shows out of sync. |
| `http://<machine>:7737` does not open | The device binds `127.0.0.1` only, and the installer passes the publish's port (`18090` for these builds), not the compiled default 7737. Open this machine's local page; it is only for someone on the box. If the **tray** also points at 7737, the desktop shell could not read its port file: check that `%ProgramData%\SummriseHelper\device.port` exists and is readable by the user. |
| No tray icon after an upgrade | The installer stops a stale shell process from an older release, replaces `desktop\`, and refreshes the Run value and shortcuts. In a signed-in session where the tray is still missing, run `summrise-launch.exe --start-shell --install <install>` or start `<install>\desktop\SummriseDesktop.exe` there. |
| `PLUGIN_TIMEOUT` from a plugin tool | The plugin did not answer inside 120 s. The call may still be running; read the plugin's log in **设置 → 高级 → Plugins → Logs**, then retry. |
| Plugins says the machine needs a newer Summrise | The device build has no plugin host. The endpoint and the built-ins still work; update the device to add plugins. |

For build/test commands and the runtime map see [`OPERATIONS.md`](OPERATIONS.md) and
[`ARCHITECTURE.md`](ARCHITECTURE.md).
