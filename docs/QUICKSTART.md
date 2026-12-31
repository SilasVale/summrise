# Quick start: an installed device to a first Task

The short path: install, open this machine's local page (use it alone or join a group), connect an
AI client, begin a Task, make a call, add a plugin. There is no browser console and no sign-in. The
long forms are [`CONNECT-MCP.md`](CONNECT-MCP.md) (client contract, Task API, tools, approvals) and
[`PLUGINS.md`](PLUGINS.md) (plugin contract). The single design entry is
[`MASTER-DESIGN.md`](MASTER-DESIGN.md); the product statement is [`PRODUCT.md`](PRODUCT.md);
commands and release truth are in [`OPERATIONS.md`](OPERATIONS.md) and [`RELEASE.md`](RELEASE.md).

> **Current: v2.2.24 (2026-12-31).** Operation records are AI-only: the local page has no
> create/edit/save control, the AI writes through `records.save` or `task.end({record})`, and the
> MCP contract asks for the save automatically before `task.end`; the workbench keeps
> related-record chips and a quiet auto-save note. Page work-transaction coverage is 35 tools
> (37 → 35), and page markers are 53 keys / 50 required (the 2.2.23 rollback table is 56/53), with
> no new AI tool and no protocol, mesh-topology, group-state or token-format change. The AI
> surface stays 49 core + 19 full = 68 advertised + 8 operator-only/internal (76 registry). Hub
> and both devices (9VH, 84T) are on 2.2.24, group `Local` 3/3, rollback target `2.2.23`. E2a
> signing is **internal trust only** (E2b public trust is OWNER/open; SmartScreen may still
> warn). Acceptance remains the signed 2026-12-20 **accepted canary, PARTIAL / WAIVED** (`R-3`
> NOT RUN then; the 2.2.24 rerun is evidence, not a new sign-off).

## 1. Install

Install from a release; assets, silent flags, update source and uninstall are in
[`OPERATIONS.md`](OPERATIONS.md#3-install-from-a-release-silent-flags-and-uninstall):

```bat
SummriseSetup-<version>-<channel>.exe /S /D=C:\SummriseInstall
```

Install the version the release pointer reports; release truth is [`RELEASE.md`](RELEASE.md). The
published release is the **v2.2.24** canary (operation records are AI-only; rollback target
2.2.23). The old 2.1.0 draft/tag is
obsolete and must never be installed or published.

The device's own page is loopback only and has no login — if you can read it, you are on the box.
The authoritative port is the value in `<data>\device.port` (`%ProgramData%\Summrise\device.port`
for the helper copy). The 2.2.24 devices listen on `127.0.0.1:18080`; the hub node uses `7737`;
the compiled fallback is 7737. The service is up when `curl http://127.0.0.1:<port>/api/health`
answers. From another machine the page is not reachable; a joined group extends the same page to
the group's machines over the operator's private network (LAN, VPN, Tailscale, ZeroTier), with
the page calling a target through one direct hop.

The tray finds the port without a constant: the device writes `<data>\device.port` (SYSTEM-only)
**and** `%ProgramData%\SummriseHelper\device.port` (user-readable). The shell reads the data file,
then the user-readable copy, then the default; if it can read neither it dials 7737, which looks
like "the tray is dead and 7737 does not open".

## 2. Use it alone or join a group

A machine is usable on its own as soon as it is installed: open Summrise and choose **仅使用本机
（推荐）** / **Use this machine only** on the onboarding card. Nothing is enrolled and no network
is needed.

A group is the operator's own machines sharing one signed group state; there is no fixed group
host to create, run or keep online. To start one, choose **Create a group** on this machine: it
becomes the first admin. Creation asks for a group name and a **64-hex recovery-anchor public
key** generated and kept offline. On the offline medium run:

```text
summrise-device hostless-genesis anchor-keygen --out <offline-dir>
```

Keep the private seed off every runtime machine, and paste only the public key into the page.
There is no in-page keygen and no create-without-anchor; the page never asks for, shows or stores
the anchor private key. Losing the anchor removes break-glass recovery (normal admin quorum
continues), and anchor compromise is root compromise. See [`OPERATIONS.md`](OPERATIONS.md) §6 for
the offline anchor commands.

To add another machine, an admin creates an **invite** in this machine's group panel
(设置 → 设备与群组): a one-time code, an invite link (`summrise://join?…`) and bootstrap hints
(peers plus direct addresses or an optional broker). On the new machine choose **Join a group**
and paste the invite link or enter the code. There is no address field and no 64-hex peer id to
type; the invite link and code are all the joining machine needs. The join reaches a bootstrap
peer on the operator's private network and merges the signed group state from it; the group id
and the signed state are the truth, and the hints are only bootstrap data. The join answers with
a named error when the invite is expired, already used, cleared by an admin change, or not yet
merged on the peer it reached (`invite_not_synced` — try the other hint or Retry). A machine
belongs to at most one group. There is no public hub entry URL and no browser console to sign in
to.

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
re-minted/re-onboarded; removing a non-admin member tombstones the tokens scoped to that machine.
A removed machine keeps its local data and local tabs, shows a removed notice, and can re-join
only with a fresh invite from an admin. **Admin changes** and **Recovery** are sheets in the
group panel. A recovery prepared on a removed or offline machine must start from the canonical
head that an honest member (or backup) holds — a stale predecessor is invalid.

If this machine has not merged the latest group state the page says **out of sync**: it shows the
last state it merged, keeps local tabs working, and offers **Sync now** / Retry. Reachability and
Activity are this machine's observation and fan-out — as seen from here, from reachable machines
only — not a global claim.

The old 2.2.0 fixed-host mode and the legacy hub-entry browser flow are retired; git history
holds that record. Do not follow the retired 2.2.0 group-authority wording.

## 3. Open the local page

Open Summrise (or `http://127.0.0.1:<port>/` on this machine). There is no sign-in, operator
token or session cookie: the page is served on loopback and guarded by the loopback/same-origin
gate, so if you can open it on the box, you are the operator.

The page is one local page: one left rail **工作台** / **操作档案** / **设置**, one topbar; 设置 has tabs **AI 接入**,
**更新**, **设备与群组** and **高级**. The **工作台** is the one-task page's task-thread record: the
read-only `操作显示` card inside a running task (honest live/paused/disconnected badge, newest real
frame, one `放大` dialog with 画面/终端/命令 tabs; a watched task that ends keeps its final frame in
an `已结束` card, while frames are not persisted so a past task opened fresh has no card), the `本机工具` drawer (终端 / 文件 / 运行 / 屏幕 in
中文), and the 2.2.14 read-only desktop workbench only under 高级 → 旧版桌面视图（调试）. It
renders no pause/resume, approve/reject, approval cards, takeover/handback, end, cancel or retry
control and no screen/mouse/keyboard input; the operator observes and switches views, and local
Terminal/Files/Runs/Screen tools stay operator-driven. The task thread is quiet (no `· 只读`
suffix or `只读记录` footer; bookkeeping rows and repeated `runs.exec` arguments are suppressed),
first-visit language follows the browser (`zh` → 中文, else English; a manual 中/EN switch
persists), and Tasks offers `清除发布测试任务 (N)` / `Clear release test tasks (N)` when ended
release/acceptance test records exist.

**Operation records are saved by the AI (since 2.2.24).** A recent task row shows `档案 N` /
`N record(s)` when records are known for that task. With a local task selected, the thread shows
its related records as chips (one `records.list({limit:50})` seed plus one
`records.search({task_id, limit:50})` per selection or Retry; no polling or records SSE — a read
error is an inline failure with Retry). Clicking a chip opens `#records/<id>`. When no record is
linked yet, the thread shows a quiet note: `操作档案由 AI 通过 MCP 自动保存；保存后，相关档案会显示在这里。`
/ `Operation records are saved automatically by the AI through MCP; related records appear here once the AI saves them.`
The thread has no **保存为操作档案** / **再存一条**, no new/edit control and no page save path: the
AI writes records through MCP (`records.save` or `task.end({record})`), and the MCP instructions,
guides and tool descriptions tell it to do so automatically before `task.end` without asking the
operator. The task thread stays read-only: no pause, approval, end, cancel or retry control. A
remote machine shows a static note that records live only on the machine that ran the task; the
page fetches no records or loops for it. **Freshness limit:** after a records-page delete/purge
the cached chip/count on the workbench remains until a selection change, Retry or reload (there
is no save step to refresh it, and the page never polls).

**本机工具 → 文件 (Files paging, since 2.2.21; carried on 2.2.24).** The Files tab pages a large
folder through `files.list` `offset` up to a **5000-entry display bound**, and keeps the folder
total in the summary (`N entries: F
folders, M files`). Over 5000 entries it shows the real count and points to the terminal or a
subfolder instead of truncating or calling the folder unreadable. A typed device refusal says the
machine could not read the folder; only a transport failure says to check that the machine is
online. The device itself can page any folder.

**操作档案.** The third rail destination is this machine's read-only/cleanup operation-record
dashboard (`#records`, `#records/<record-id>`): search, last-loop status and tag filters, a
record's steps, verification, notes, tags, optional repro actions and provenance, loop history,
and copy Markdown. A top note and the empty state say the AI saves records automatically through
MCP and the page is for viewing and maintaining them. There is no create/edit form and no save
path. Delete moves a record to the recycle bin (restore or permanently delete from there); a
running repro loop shows a progress card with **停止**. The page never starts a loop, adds no
review/approval control and sends no records request when a remote machine is selected (records
stay on each machine). The task thread shows the task's related-record chips and opens each
chip's record; the records page remains the full dashboard. Designed page renders (English
locale, synthetic data, not real-device captures): [Records](assets/operation-records-page.png)
and [Workbench](assets/operation-records-workbench.png), embedded in
[MASTER-DESIGN.md §3.13](MASTER-DESIGN.md#313-operation-records-and-repro-loops).

Break-glass stop/resume is outside the page: the desktop tray/menu **Stop AI Work** / **Resume AI
Work** and `scripts/operator-stop` (§4 and [`OPERATIONS.md`](OPERATIONS.md)). The page declares
`approval_ui=0`, so an `ask_tools` / `browser_actions=ask` policy fails fast with
`approval_unavailable` while only this page is connected (a legacy approval-capable viewer keeps
the bounded allow/deny flow). The supported default keeps `ask_tools` empty and allows browser
actions.

Onboarding is one card with three choices: **Use this machine only**, **Create a group**, and
**Join a group**; while local there is no group entry, and joining later is via 设置 → 设备与群组
(the group panel) and onboarding. [`PRODUCT.md`](PRODUCT.md) owns the page shape and rules;
[`MASTER-DESIGN.md`](MASTER-DESIGN.md) owns the design rationale and page rules. The local-origin
real-browser gate is `npm run gate:local` in `device/console-page/web` (10 legs: local, home,
states, layout, access, update, devices, records, workbench, en).

## 4. Connect a client

The page's **设置 → AI 接入** tab is the one place to connect an AI. Its first level is one
zero-input **连接 AI** action (one connection code + QR), one merged **AI 连接** list with
**断开**, and a closed **高级选项** holding the 30-minute read-only connection, the manual MCP
facts and the approval/emergency-stop reference. The full client contract is
[`CONNECT-MCP.md`](CONNECT-MCP.md).

1. **Local endpoint.** This machine's MCP URL is `http://127.0.0.1:<port>/mcp` with the install
   token from `<data>\token` (on a Windows install `<install>\data\token`). Every `tools/call`
   must carry `X-Summrise-Client-Id` and `X-Summrise-Client-Name` (optional
   `X-Summrise-Client-Version`); `initialize` and `tools/list` work without them.

   ```http
   POST http://127.0.0.1:<port>/mcp
   Authorization: Bearer <install token from <data>\token>
   X-Summrise-Client-Id: dsh-local
   X-Summrise-Client-Name: DeepSeek Harness
   X-Summrise-Client-Version: 0.4.0-rc.2
   Content-Type: application/json
   Accept: application/json, text/event-stream
   ```

   **连接 AI** produces one connection code (a `summrise://connect?…` URI plus the same facts in
   plain language and a QR code); no token is rendered inline in the page. Standalone it calls
   `POST /api/local/connect` (install token, endpoint `/mcp`); in a joined group an admin's
   **连接 AI** mints a this-machine fleet token (`POST /api/group/tokens`, explicit machine list)
   and the endpoint is `/mcp/all`. DSH does not yet consume the URI/QR directly, so the AI
   configures its MCP client from the endpoint, bearer and identity headers. The install token is
   standing authorization for this machine's AI surface; the approval policy still applies per
   Call. Treat it as the machine's password. The manual block under **高级选项** shows the endpoint
   and how to read the token file.
2. **Group endpoint.** On a joined machine, `http://127.0.0.1:<port>/mcp/all` with a fleet token
   (`srm_…`). Each call names its target in `device` unless the token names exactly one machine.
   The calling machine sends the call **directly to the target** (one hop); the target verifies
   caller membership, the token record and hash, epoch, explicit machine list, tool scope,
   destructive consent and expiry itself. A page grant is refused on `/mcp/all`. The group is
   hostless: no intermediate machine authorizes or forwards the call.
3. **Task language.** New clients use only the Task API: `task.begin` → Calls → `task.end`; no
   `txn` argument, no legacy compatibility. Call binding and auto ad-hoc tasks are in
   [`CONNECT-MCP.md`](CONNECT-MCP.md#task-api--the-way-new-clients-work).
4. **Tokens.** Local `/mcp` uses the install-token file. Fleet tokens are minted and revoked in
   **设置 → AI 接入** (or the group panel) by a group admin: in a joined group the default
   **连接 AI** mints one long-lived, this-machine-only, operating token, **高级选项 → 临时只读连接**
   mints a 30-minute this-machine read-only token, and **AI 连接 → 断开** revokes a connection
   (or rotates the local install token). Existing multi-machine fleet tokens still carry an
   explicit non-empty machine list, a tool set, destructive consent and optional expiry; the
   value is shown once (connection code) and stored only as a hash. `last_used` is not tracked
   per call; use Activity to see calls. AI tokens are client credentials, never a way to sign in
   to the page or gain admin rights.
5. **Profiles.** By default an AI credential gets the lean **core** profile (49 tools); the
   **full** profile (assigned per credential; the one-button **连接 AI** path uses the core
   default) adds 19 management tools (68 advertised); 8 tools are operator-only/internal —
   `txn.*`, `browser.cast`, `plugins.add`/`remove`/`restart` and `records.manage` — and are never
   advertised to AI. The AI full profile keeps `plugins.list`/`inspect`/`logs`; the page/legacy
   catalogue stays at 76 tools. Profiles filter `tools/list` only (list-only: authorization is
   unchanged); the exact 49/19/8 split is pinned in `device/device/src/operator/access.rs`.
   A token minted before records and loops keeps its signed tool snapshot; re-mint it (or edit
   its tool scope) to give that client `records.*` / `loops.*`.
6. **Operation records and repro loops.** The core profile includes seven record tools
   (`records.save/update/delete/restore/get/search/list`) and four loop tools
   (`loops.start/status/stop/list`). They ride the task gate: the AI calls `task.begin` first;
   `task.begin` may return up to three `related_records`, and `task.end` accepts an optional
   `record` that is validated, saved and linked to the task before it ends (an invalid record
   leaves the task running; a storage failure still ends the task and reports `saved:false`).
   Records live only on this machine under `<data>/records.jsonl`; there is **no operator review,
   approval or confirmation step** for a record. A record's optional `repro.actions` can be run as
   a background loop (`loops.start`), which uses only tools the starting credential, profile and
   policy already allow, never prompts for approval, and is stopped by `loops.stop` or the
   tray/menu **Stop AI Work**. Schemas, caps and errors are in
   [`CONNECT-MCP.md`](CONNECT-MCP.md#operation-records) and
   [`CONNECT-MCP.md`](CONNECT-MCP.md#repro-loops).
   **Records are AI-only.** The MCP contract tells the AI to save a non-trivial or repeatable
   procedure automatically before `task.end` (initialize SOP, `task.begin` `next.hint`, the
   `records`/`task` guides and the `records.save`/`task.end` descriptions), without asking the
   operator. `records.save` takes no `task_id` input: it auto-links the running task and the
   device fills `task_id`/`run_ids`/`client`; an explicit `task_id` argument is rejected as an
   unknown argument. `task.end({record})` rejects `record.task_id` and saves under the reserved
   `task-end:<task_id>` key. The local page has no create/edit form and no save path; it only
   views the records and maintains them (delete to the recycle bin, restore, permanent delete via
   the operator-only `records.manage`). The workbench is not required for the flywheel: AI saves,
   `task.begin` `related_records`, `task.end({record})` and `loops.*` work without it.

## 5. Make the first call

Any streamable-HTTP MCP client takes the endpoint and the bearer. With the token and endpoint in
the shell:

```bash
TOKEN="$(cat <data>/token)"          # on Windows: <install>\data\token
ENDPOINT='http://127.0.0.1:<port>/mcp'
```

Initialize, begin a Task, make a call in it, and end it. Identity headers are required on every
`tools/call`; `initialize` does not need them. `task.begin` becomes this connection's current
task, so the call below inherits it:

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
  -H 'X-Summrise-Client-Id: curl' -H 'X-Summrise-Client-Name: curl' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"task.begin","arguments":{"title":"Inspect this machine","plan":[{"title":"Read host facts"}]}}}'

# 3. call inside the current task (_meta.summrise.plan_step maps it to step 0)
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -H 'X-Summrise-Client-Id: curl' -H 'X-Summrise-Client-Name: curl' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"host.facts","arguments":{},"_meta":{"summrise":{"plan_step":0}}}}'

# 4. end the Task and read the receipt
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -H 'X-Summrise-Client-Id: curl' -H 'X-Summrise-Client-Name: curl' \
  -d '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"task.end","arguments":{"task_id":"<task-id from step 2>","outcome":"completed"}}}'
```

- `task.begin` answers `{task_id, state:"running", started_at_ms, plan, ...}` and makes the task
  the connection's current task, so later calls omit `_meta.summrise.task`. A bare non-ambient
  call with no task is refused `task_required`; ambient read-only calls need no task but still
  need the identity headers. `task.list` recovers your own tasks after a disconnect;
  `task.update` changes title/plan; `task.status` reads state and counters.
- No `txn` argument is sent. `txn.*` is internal legacy machinery, never advertised to AI and
  never shown on the page. Old `txn.begin/commit/abort` flows are not a compatibility goal.
- The supported default keeps `ask_tools` empty, so routine Calls do not wait for approval;
  browser actions are allowed by default and read-only tools never ask. An operator-configured
  `ask_tools` policy asks on the target local page; the current page declares `approval_ui=0`
  and renders no approval card, so with only this page connected an Ask fails fast with
  `approval_unavailable` (cause `no_approval_surface`) and runs nothing; a legacy
  approval-capable `/events` viewer keeps the bounded allow/deny flow. The page's 高级选项
  explains this posture.
- Task `status` is `running` (with optional `paused` / `ai_detached` flags), `handed_over`,
  `completed`, `aborted` or `expired`; 30-min idle expiry is last-resort cleanup, and a full slot
  pool evicts the oldest idle running task. Device restart loses live tasks; old ids answer
  `task_unknown`.
- On `/mcp/all`, add `device` to calls unless the fleet token names exactly one machine; the
  same Task flow applies.
- Stop/resume is operator-only: the tray/menu **Stop AI Work** / **Resume AI Work** or
  `scripts/operator-stop` (`stop|resume|status --port <port>`). The page and AI have no pause
  control.

You can also skip the client for a first look: **设置 → 高级 → 工具目录 (Tool catalogue)** lists
every tool the machine advertises with its schema.

## 6. Add a plugin

A plugin adds a capability the built-ins do not have. It is an MCP server installed from a directory
on the device; its tools appear behind the same endpoint, under the same token, approval policy and
record.

1. On the Windows machine, copy the native reference from the repository root
   (`examples\plugins\hello`) to `C:\SummrisePlugin\hello`, then build its `hello.exe` there with
   `rustc -O main.rs -o hello.exe` (see
   [`examples/plugins/hello/README.md`](../examples/plugins/hello/README.md)). No plugin ships with
   the installer; the example is source you build and install yourself.

2. In the page, go to **设置 → 高级 → 已安装插件 (Installed plugins)** and click **+ 添加**
   (**+ Add**). Enter `C:\SummrisePlugin\hello` as the plugin directory path and click **添加**.
   The page shows the warning before adding:

   > Plugins run unsandboxed code as the device user (SYSTEM when the service runs as SYSTEM);
   > install only from directories you trust.

3. The row shows the plugin, its namespace and tool count; the same page's catalogue lists
   `hello.greet` with its schema. Use a row's **检查** / **日志** (inspect/logs) to read its manifest
   or recent log lines. **Remove** forgets the plugin and stops its process; it never deletes
   `C:\SummrisePlugin\hello`.

Plugin mutations are **operator-only**: the page installs, removes and restarts; an AI
full-profile credential keeps `plugins.list`/`inspect`/`logs` only, and an AI call to
`plugins.add`/`remove`/`restart` is refused with `-32602` (the AI surface is 49 core + 19 full =
68 advertised + 8 operator-only/internal). Plugin code runs unsandboxed as the device user —
install only code you trust. A plugin tool is a tool like any other: with the default empty
`ask_tools` it executes automatically; under an explicit ask policy it needs an approval-capable
local page to decide.

The full contract is [`PLUGINS.md`](PLUGINS.md). The old console-host end-to-end script retired
with the console crate; the page path and the device's own tests are the current proof.

## 7. Revoke the token

The local `/mcp` credential is the install-token file `<data>\token`; it is this machine's AI
credential and is read at device startup. **设置 → AI 接入 → AI 连接** can disconnect the
**本机 AI** row by rotating the install token (`POST /api/local/install-token/rotate` overwrites
the file in place and updates the running device): every local `/mcp` client using the old token
is refused on its next request, and a fresh **连接 AI** is needed to obtain the new value. Group
fleet tokens are minted and revoked in **设置 → AI 接入** (or the group panel) by a group admin:
the next request with a revoked token is `401` from the target, and the value is never shown again
(create a new token and update the client's configuration). A peer that has not yet merged a
revocation or removal may still accept the old credential until it syncs. Removing an admin or an
admin leaving, a policy change or an explicit epoch bump advances the token epoch and all existing
fleet tokens (and QR invite tokens) must be re-minted/re-onboarded; after a policy change the
page's AI 接入 help says the same.

## 8. Local only: this machine's own door

A device is usable by the machine it runs on with no group at all. The install token at
`<data>/token` — `<install>\data\token` on a Windows install — is the local AI credential: reading
that file (as an administrator) is what proves you own the box. It is standing authorization for
this machine's AI tools, including destructive ones, but it does **not** bypass an explicit
approval policy: a Call that hits the policy needs an approval-capable local page to decide
`允许一次` or `拒绝`; the current page declares `approval_ui=0` (no approval card, so an explicit
`ask_tools` policy fails fast `approval_unavailable`), and the supported default keeps `ask_tools`
empty. Treat the file as this machine's password; the page never prints it. **设置 → AI 接入**
shows the loopback endpoint via **连接 AI** (one connection code + QR) and the manual block under
**高级选项** (`http://127.0.0.1:<port>/mcp`, the token file's path and read command, and a client
configuration with the value left out). Send the 64 characters as the bearer, without the file's
trailing newline.

## 9. When it does not work

| What you see | What it means |
|---|---|
| The tool is outside the fleet token's scope (`tool_not_permitted`) | Mint a fleet token that includes the tool and names the machine; the local `/mcp` door takes the install token only. |
| `401` | The bearer was not accepted. On local `/mcp`, a fleet token or grant is refused there and only this machine's install token works. On `/mcp/all`, the fleet token may be revoked, expired, out of scope or stale-epoch; mint a new one. |
| `403` | On `/mcp/all`: a non-fleet credential or a caller that is not a member of the target's group state. |
| `approval_denied` / `approval_expired` / `approval_cancelled` / `approval_unavailable` | The operator denied the Call, the bounded wait expired, the pending approval was cancelled (disconnect, task end/pause/handover, page closed), or no approval-capable local page was connected to decide. The current page has no approval card (`approval_ui=0`), so an Ask fails fast with `approval_unavailable` / cause `no_approval_surface`; a legacy approval-capable page keeps the pending/allow/deny flow. No side effect ran. Re-issue the Call only if still appropriate. |
| `task_unknown` / `task_ended` / `task_not_owned` / `task_session_mismatch` | The task id is unknown/evicted/expired (or lost on a device restart), the task already ended, the caller does not own the task, or an explicit task conflicts with a Session-inherited task. Use `task.list` / `task.status`, or begin a new task. |
| `operator_paused` / `task_paused` / `task_handed_over` | The local operator paused all local AI or this task, or took the task's Sessions over. The AI cannot resume or reclaim; the operator resumes or hands back through the local operator API, the tray/menu **Resume AI Work**, or `scripts/operator-stop resume` (the page renders no such control). |
| `session_not_owned` | The Session belongs to another holder (another page, machine or AI client). The page never auto-attaches; use a Session this holder owns. |
| `plan_step_invalid` | `_meta.summrise.plan_step` is not an integer, has no plan, or is out of range. Fix the step or omit it. |
| `too_many_tasks` | Live task slots are full (20 total, 8 per holder) and none was evictable. End a finished task or retry after an idle task expires. |
| `429 rate_limited` | A target or refusal rate limit tripped. Back off with jitter after `Retry-After`; the page shows a named state and does not poll in a loop. |
| `504`, timeout payload | The call outlived its deadline class or the caller disconnected; the target returned a structured timeout/cancel before the caller limit. Check Activity for whether the tool ran; retry with the right class, or use the 640 s caller floor / an async run for `runs.*`. |
| `404 unknown_device` | On `/mcp/all`: the `device` names no machine in the token's explicit list (or the machine was removed). Unknown, removed and non-member targets answer the same refusal. |
| `503` with `retry_after_ms` | The target is unreachable from this machine (offline, between reconnects, no route, busy), or a join could not reach a bootstrap peer (`target_unreachable`, `join_unreachable`, `invite_not_synced`). Retry after that many milliseconds; 设置 → 设备与群组 → 机器 says whether this machine observes it back. |
| `AI 已断开` in the topbar | The stateful AI session disconnected; in-flight calls and pending approvals cancelled without side effects; the task stays resumable for the same holder. Reconnect the client or use `task.list` / `_meta.summrise.task`. `/mcp/all` is stateless between calls and does not report between-call disconnects. |
| The machine says **offline** right after joining | Presence is this machine's mesh observation, not a global view: a peer may be offline here while online elsewhere, and a machine that just (re)joined can take a refresh cycle to be observed. A machine in a partition keeps its last merged state and shows out of sync. |
| Files says the folder has more than 5000 entries | That is the page's display bound, not a device limit. Use the terminal to browse the folder or open a subfolder; `files.list` can page any folder. |
| `http://<machine>:<port>` does not open | The device binds `127.0.0.1` only. Open this machine's local page; it is only for someone on the box. Read the port from `<data>\device.port` (18080 on the 2.2.24 devices, 7737 on the hub); the compiled fallback is 7737. If the tray also points at the wrong port, check that `%ProgramData%\SummriseHelper\device.port` exists and is readable by the user. |
| No tray icon after an upgrade | The installer stops a stale shell process from an older release, replaces `desktop\`, and refreshes the Run value and shortcuts. In a signed-in session where the tray is still missing, run `summrise-launch.exe --start-shell --install <install>` or start `<install>\desktop\SummriseDesktop.exe` there. |
| `PLUGIN_TIMEOUT` from a plugin tool | The plugin did not answer inside 120 s. The call may still be running; read the plugin's log in **设置 → 高级 → 已安装插件 → 日志**, then retry. |
| Plugins says the machine needs a newer Summrise | The device build has no plugin host. The endpoint and the built-ins still work; update the device to add plugins. |

For build/test commands and the runtime map see [`OPERATIONS.md`](OPERATIONS.md) and
[`ARCHITECTURE.md`](ARCHITECTURE.md). For the design rationale and diagrams see
[`MASTER-DESIGN.md`](MASTER-DESIGN.md).
