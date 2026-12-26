# Quick start: an installed device to a first Task

The short path: install, open this machine's local page (use it alone or join a group), connect an
AI client, begin a Task, make a call, add a plugin. There is no browser console and no sign-in. The
long forms are [`CONNECT-MCP.md`](CONNECT-MCP.md) (client contract, Task API, tools, approvals) and
[`PLUGINS.md`](PLUGINS.md) (plugin contract). The product statement is [`PRODUCT.md`](PRODUCT.md);
the final design is [`design/2026-12-18-mcp-api.md`](design/2026-12-18-mcp-api.md).

> **2026-12-26 update (current canary `v2.2.14`).** The local page's AI 工作台 is the read-only
> desktop workbench: the AI runs automatically and the operator observes (main stage, live strip,
> execution film, Dock, honest failure/disconnect/idle states); there is no pause, approval,
> takeover, end or retry control in the workbench. The MCP contract in this document is unchanged
> (`ask_tools` defaults to empty; a client-supplied plan still drives `task.begin` →
> calls → `task.end`); the 2026-12-20 note below is retained history. See
> `docs/design/2026-12-26-desktop-workbench.md` and `docs/RELEASE.md`.

> **Prior update (2026-12-20, hostless cutover executed; next candidate in tree; retained as history).** The hostless cutover
> ran on 2026-12-20: the hub is a hostless node (`role: node`), group `Local` has 3/3 machines
> online, and `/mcp/all` / `POST /api/group/mcp` are the working own paths (no public aggregator).
> The next candidate in this tree makes routine MCP calls **automatic by default** (`ask_tools`
> empty, no per-call `允许一次`; configured ask policy still asks), defaults the local page to
> **English with a 中/EN switch**, shows a real operation desktop, and moves Windows data under
> `<install>\data` (old `C:\ProgramData\Summrise*` paths below are 2.2.1 history; see
> `docs/design/2026-12-20-data-layout.md`). Verified in
> `docs/design/2026-12-20-next-step-plan.md`; **no new release was published**, so the canary
> devices still run 2.2.1 and acceptance stays PARTIAL / NOT RELEASABLE (`R-1`..`R-6` NOT RUN).
> The 2026-12-19 status below is retained as history.

**Where it stands (2026-12-19, after the operator-directed 2.2.1 canary).** The **final UI/MCP
direction** — Task API, lean AI profiles, approvals on the target local page, read-only
observation, pause/takeover/handover, the Option D Chinese AI-operations page — is at functional
code `211a5973` (candidate HEAD `d4eef5d6`) and shipped in the `v2.2.1` canary: `main` at
`339c84de` with tag `v2.2.1`, release `489217009`. The hostless group base merged at
`5ef77ce9` is included, but the hostless migration/cutover (R-2/S5) was **not** executed and vm2
stays in legacy host mode until the operator's hostless flag day. `v2.2.0` (`b4bf79e1`) remains
in history with its mirror/assets for rollback. Steps below describe that final direction.
Acceptance in
[`design/2026-12-19-final-ui-mcp-acceptance.md`](design/2026-12-19-final-ui-mcp-acceptance.md)
is a closeout record: local rows `PASS`/`PARTIAL`, `R-1`..`R-6` NOT RUN, overall **PARTIAL / NOT
RELEASABLE**; the canary did not re-verify any row. The living status is
[`design/2026-12-17-local-first-status.md`](design/2026-12-17-local-first-status.md); release
truth is [`RELEASE.md`](RELEASE.md).

## 1. Install

Install from a release; assets, silent flags and uninstall are in
[`OPERATIONS.md`](OPERATIONS.md#install-from-a-release):

```bat
SummriseSetup-<version>-<channel>.exe /S /D=C:\SummriseInstall
```

The version to install is what the release pointer reports; do not treat a version pinned in these
docs as current — read the configured release source and [`RELEASE.md`](RELEASE.md) first. The
2.1.0 draft/tag is held and obsolete; the published release is the 2.2.1 canary, which includes the hostless group base and
the final UI/MCP code; the hostless cutover (R-2/S5) is **not executed** and acceptance remains
PARTIAL / NOT RELEASABLE (see [`RELEASE.md`](RELEASE.md)).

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
rotate the anchor. Removing an admin or an admin leaving advances the token epoch, so existing
fleet tokens must be re-minted; removing a non-admin member tombstones the tokens scoped to that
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

One left rail, one topbar, one page. The rail carries **Machine** with six tabs — **Terminal**,
**Screen**, **Files**, **Runs**, **Tools** and **Machine** — and, only while joined, **Fleet**
with **Overview**, **Machines**, **Activity** and **Access**. The topbar carries the Task, status,
pending count, live state (`AI 正在操作` / `AI 已暂停` / `AI 已断开` / `只读观察`) and pause.

**Final direction (shipped in the 2.2.1 canary: functional code `211a5973`, candidate HEAD `d4eef5d6`, release commit `339c84de`; hostless cutover not executed; acceptance PARTIAL / NOT RELEASABLE):** the page is the Option D
**Chinese AI-operations workbench** matching the D mockups — white ground, ink as the functional
accent, orange brand arc and confirmation only; coherent Chinese chrome with `Browser`, `Terminal`,
`Files`, `Runs`, `Local`, `Group` and tool names preserved. In the machine workspace the middle is
the **AI-ops sidebar** (tasks, plan/steps, Call action cards, approval cards `等待确认` with
`允许一次` / `拒绝`, pause, `接手操作`, handback/end, recent tasks and AI clients) and the right is
the **display stage** (Browser, Terminal, Files, Runs and Screen windows). With no AI Task the
sidebar shows `当前没有 AI 任务` + recent tasks + `查看接入方式`, while the stage keeps this
machine's normal Terminal/Screen/Files/Runs functionality. Observation windows are labelled
`只读观察 · 终端会话 #1` / `浏览器会话`; after takeover the handed-over window is interactive
(`你已接手`). **Access** (Fleet → Access when joined; the local MCP access sheet when local-only)
holds AI clients, tokens, tool profile (`core` default / `full`), confirmation policy and the four
endpoints.

Onboarding is a single card with three choices: **Use this machine only**, **Create a group**,
**Join a group**; create and join stay reachable from the group chip and the rail footer.
[`PRODUCT.md`](PRODUCT.md) owns the page shape and rules; the page source and
`device/console-page/web/src/local/localRoutes.test.ts` / `LocalApp.test.tsx` hold the routes and
labels. The local-origin browser gate is `npm run gate:local` in `device/console-page/web`; the
baseline fixture legs and `gate-local` screenshots are supporting evidence, and the final
AI-operations legs, 1600×896 reference capture and 20+ refreshed screenshots are recorded in
the closeout evidence (local `PASS`/`PARTIAL`; `[R]` rows NOT RUN; overall PARTIAL / NOT
RELEASABLE; the 2.2.1 canary did not re-verify any row). The old five-destination hub console is retired.

## 4. Connect a client

The page's **MCP access** card (avatar menu) and **Fleet → Access** show the endpoints, the
install-token path, a copyable client configuration and the AI clients/policy/profile/token
controls. The client contract is [`CONNECT-MCP.md`](CONNECT-MCP.md).

1. **Local endpoint (in the 2.2.1 canary; final Task API shipped).** This machine's MCP URL is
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
   transport is in the 2.2.1 canary (merged at `5ef77ce9`) with the final Task API on this
   door; the hostless cutover is not executed and acceptance remains PARTIAL / NOT RELEASABLE.
3. **Task language.** New clients use only the Task API: `task.begin` → Calls → `task.end`; no
   `txn` argument, no legacy compatibility. Call binding and auto ad-hoc tasks are in
   [`CONNECT-MCP.md`](CONNECT-MCP.md#task-api--the-way-new-clients-work).
4. **Tokens.** Local `/mcp` uses the install-token file. Fleet tokens are minted and revoked in
   **Fleet → Access** (or the group panel) by a group admin: an explicit non-empty list of group
   machines, a tool set, destructive consent and optional expiry; the value is shown once and
   stored only as a hash. `last_used` is not tracked per call: Access says "Not tracked — see
   Activity". AI tokens are client credentials, never a way to sign in to the page or gain admin
   rights.
5. **Profiles.** By default an AI credential gets the lean **core** profile (38 tools); the
   **full** profile (toggled per credential in Access) adds 22 management tools; the four internal
   tools (`txn.*`, `browser.cast`) are never advertised to AI. Profiles filter `tools/list` only
   (list-only: authorization is unchanged); the exact 38/22/4 split is pinned in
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
- A Call that hits the confirmation policy does not return its result until the local page
  operator chooses `允许一次` or `拒绝` (bounded wait, 60 s TTL); with no active page the call
  returns `approval_unavailable`. Default ask tools: `terminal.write`, `runs.exec`, `files.write`,
  `files.mkdir`, `host.restart`; browser actions are allowed by default; read-only tools never
  ask. The operator can adjust the policy per verified credential on the Access page.
- Task `status` is `running` (with optional `paused` / `ai_detached` flags), `handed_over`,
  `completed`, `aborted` or `expired`; 30-min idle expiry is last-resort cleanup, and a full slot
  pool evicts the oldest idle running task. Device restart loses live tasks; old ids answer
  `task_unknown`.
- On `/mcp/all`, add `device` to calls unless the fleet token names exactly one machine; the
  same Task flow applies.

You can also skip the client for a first look: **Machine → Tools** lists every tool the machine
advertises with its schema.

## 6. Add a plugin

A plugin adds a capability the built-ins do not have. It is an MCP server installed from a directory
on the device; its tools appear behind the same endpoint, under the same token, approval policy and
record.

1. From the repository root, copy the reference to the Windows machine:

   ```powershell
   New-Item -ItemType Directory -Force C:\SummrisePlugin | Out-Null
   Copy-Item -Recurse examples\plugins\hello C:\SummrisePlugin\hello
   ```

2. In the page, **Machine → Tools → Plugins → Add plugin**, paste `C:\SummrisePlugin\hello`. The
   path field calls `plugins.inspect`, which reads the manifest and starts nothing; **Add and run**
   stays disabled until the path is valid. The trust sentence is above the button:

   > This runs the plugin's code with this machine's privileges. Install only code you trust.

3. The row shows **Running**, its namespace and its tool count. The same page's catalogue lists
   `hello.greet` with its schema. Plugin management tools (`plugins.*`) are in the **full** AI
   profile; on the local `/mcp` door an AI credential set to full sees them, subject to the token's
   own `tools` allowlist and the approval policy (a plugin tool is a tool like any other: a Call
   that hits the policy waits for `允许一次` on the local page). **Remove** forgets the plugin and
   stops its process; it never deletes `C:\SummrisePlugin\hello`.

The full contract is [`PLUGINS.md`](PLUGINS.md). The old console-host end-to-end script retired
with the console crate; the page path and the device's own tests are the current proof.

## 7. Revoke the token

The local `/mcp` credential is the install-token file `<data>\token`; it is this machine's AI
credential and is read at device startup. The page has no revoke for it. Group fleet tokens are
minted and revoked in **Fleet → Access** by a group admin: the next request with a revoked token is
`401` from the target, and the value is never shown again (create a new token and update the
client's configuration). A peer that has not yet merged a revocation or removal may still accept
the old credential until it syncs. Removing an admin or an admin leaving advances the token epoch
and all existing fleet tokens must be re-minted.

## 8. Local only: this machine's own door

A device is usable by the machine it runs on with no group at all. The install token at
`<data>/token` — `C:\ProgramData\Summrise\token` on a default Windows install — is the local AI
credential: reading that file (as an administrator) is what proves you own the box. It is standing
authorization for this machine's AI tools, including destructive ones, but it does **not** bypass
the approval policy: a Call that hits the policy still waits for the operator's `允许一次` or
`拒绝` on this machine's local page. Treat the file as this machine's password; the page never
prints it. The **MCP access** card shows the loopback endpoint
(`http://127.0.0.1:<port>/mcp`), the token file's path and read command, and a client configuration
with the value left out. Send the 64 characters as the bearer, without the file's trailing newline.

## 9. When it does not work

| What you see | What it means |
|---|---|
| `402`/`403`/`-32001` on a group call | The tool is outside the fleet token's tool set, the token is stale/revoked, or the target refused the caller (non-member, stale epoch, legacy grant). Mint a token that includes the tool and names the machine; the local `/mcp` door takes the install token only. |
| `401` | The bearer was not accepted: missing/not a bearer, or not this machine's install token on local `/mcp` (a fleet token or grant is refused there). For `/mcp/all`, a revoked, expired, out-of-scope or stale-epoch fleet token is also `401`; mint a new one. |
| `approval_denied` / `approval_expired` / `approval_cancelled` / `approval_unavailable` | The operator denied the Call, the bounded wait expired, the pending approval was cancelled (disconnect, task end/pause/handover, page closed), or no local page was connected to decide. No side effect ran. Re-issue the Call only if still appropriate; the operator can allow once on the local page. |
| `task_unknown` / `task_ended` / `task_not_owned` / `task_session_mismatch` | The task id is unknown/evicted/expired (or lost on a device restart), the task already ended, the caller does not own the task, or an explicit task conflicts with a Session-inherited task. Use `task.list` / `task.status`, or begin a new task. |
| `operator_paused` / `task_paused` / `task_handed_over` | The local operator paused all local AI or this task, or took the task's Sessions over. The AI cannot resume or reclaim; the operator resumes or hands back. |
| `session_not_owned` | The Session belongs to another holder (another page, machine or AI client). The page never auto-attaches; use a Session this holder owns. |
| `plan_step_invalid` | `_meta.summrise.plan_step` is not an integer, has no plan, or is out of range. Fix the step or omit it. |
| `too_many_tasks` | Live task slots are full (20 total, 8 per holder) and none was evictable. End a finished task or retry after an idle task expires. |
| `429 rate_limited` | A target or refusal rate limit tripped. Back off with jitter after `Retry-After`; the page shows a named state and does not poll in a loop. |
| `504`, timeout payload | The call outlived its deadline class or the caller disconnected; the target returned a structured timeout/cancel before the caller limit. Check Activity for whether the tool ran; retry with the right class, or use the 640 s caller floor / an async run for `runs.*`. |
| `404 unknown_device` | On `/mcp/all`: the `device` names no machine in the token's explicit list (or the machine was removed). Unknown, removed and non-member targets answer the same refusal. |
| `503` with `retry_after_ms` | The target is unreachable from this machine (offline, between reconnects, no route, busy), or a join could not reach a bootstrap peer (`target_unreachable`, `join_unreachable`, `invite_not_synced`). Retry after that many milliseconds; Fleet → Machines says whether this machine observes it back. |
| `AI 已断开` in the topbar | The stateful AI session disconnected; in-flight calls and pending approvals cancelled without side effects; the task stays resumable for the same holder. Reconnect the client or use `task.list` / `_meta.summrise.task`. `/mcp/all` is stateless between calls and does not report between-call disconnects. |
| The machine says **offline** right after joining | Presence is this machine's mesh observation, not a global view: a peer may be offline here while online elsewhere, and a machine that just (re)joined can take a refresh cycle to be observed. A machine in a partition keeps its last merged state and shows out of sync. |
| `http://<machine>:7737` does not open | The device binds `127.0.0.1` only, and the installer passes the publish's port (`18090` for these builds), not the compiled default 7737. Open this machine's local page; it is only for someone on the box. If the **tray** also points at 7737, the desktop shell could not read its port file: check that `%ProgramData%\SummriseHelper\device.port` exists and is readable by the user. |
| No tray icon after an upgrade | The installer stops a stale shell process from an older release, replaces `desktop\`, and refreshes the Run value and shortcuts. In a signed-in session where the tray is still missing, run `summrise-launch.exe --start-shell --install <install>` or start `<install>\desktop\SummriseDesktop.exe` there. |
| `PLUGIN_TIMEOUT` from a plugin tool | The plugin did not answer inside 120 s. The call may still be running; read the plugin's log in **Machine → Tools → Plugins → Logs**, then retry. |
| Plugins says the machine needs a newer Summrise | The device build has no plugin host. The endpoint and the built-ins still work; update the device to add plugins. |

For build/test commands and the runtime map see [`OPERATIONS.md`](OPERATIONS.md) and
[`ARCHITECTURE.md`](ARCHITECTURE.md).
