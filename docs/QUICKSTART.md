# Quick start: an installed device to a first call

The short path: install, open this machine's local page (use it alone or join a group), connect a
client, make a call, add a plugin. There is no browser console and no sign-in. The long forms are
[`CONNECT-MCP.md`](CONNECT-MCP.md) (the endpoint, tokens and grants) and
[`PLUGINS.md`](PLUGINS.md) (the plugin contract). The product statement is
[`PRODUCT.md`](PRODUCT.md). Current state is in
[`design/2026-12-17-local-first-status.md`](design/2026-12-17-local-first-status.md): the local
page, local MCP and desktop shell are landed on `main` (slice 1, `d86a90e8`) and the landing is
deployed (`0d46451d…`); slice 2 (group backend on the real mesh, page group contract, desktop tray
group state, real-process group e2e) is landed on `main` in the slice-2 commits (`git log --oneline
7e5bb167..main`). 2.2.0 is not released yet: the canary has not been installed, and the legacy
hub-entry runtime is still in the tree as a follow-up.

## 1. Install

Install from the release; the assets, the silent flags and the uninstall are in
[`OPERATIONS.md`](OPERATIONS.md#install-from-a-release):

```bat
SummriseSetup-<version>-<channel>.exe /S /D=C:\SummriseInstall
```

Since 2.0.0 the setup file is channel-qualified (older releases used the unqualified name). The
version to install is whatever the release pointer reports; the old `console.saisi.online` console
origin and its `/installers/release-canary.json` pointer are retired with the public console, and
the 2.2.0 candidate's release source/distribution URL is pending the 2.2.0 release plan. 2.0.50 is
the last published release; the 2.1.0 draft/tag is held and obsolete and 2.2.0 is not released
(see [`RELEASE.md`](RELEASE.md)). Do not treat a version pinned in these docs as current; read the
configured release source first.

The device's own page is loopback only and has no login — if you can read it, you are on the box.
Published canary devices listen on `127.0.0.1:18090`; the compiled default **7737** and the old
**18080** default are refused on those builds (18080 was the pre-1.3 installer default). The
authoritative value is the port in `<data>\device.port` (`%ProgramData%\Summrise\device.port`): the
service is up when `curl http://127.0.0.1:<port>/api/health` answers (`18090` on today's canary).
From another machine neither port is reachable; a joined group extends the same page to the group's
machines through the group host on the operator's private network.

The tray finds the port without a constant: the device writes `<data>\device.port` (SYSTEM-only)
**and** `%ProgramData%\SummriseHelper\device.port`, which inherits ProgramData's user-read ACL; the
shell reads the data file, then the user-readable copy, then the default. A shell that can read
neither dials 7737 — the symptom that looks like "the tray is dead and 7737 does not open".

## 2. Use it alone or join a group

A machine is usable on its own as soon as it is installed: open Summrise and choose **Use this
machine only** on the onboarding card. Nothing is enrolled and no network is needed.

To put it in a group, an admin opens **Add machine** on the group host's local page to mint a
one-time code, then on this machine choose **Join a group** and enter the group host's **Group
address** (the host's 64-hex peer id shown in the host's group panel) and that code. The join runs
over the operator's private network; there is no public hub entry URL and no browser console to
sign in to.

**Group state (2026-12-18, slice 2 landed).** The join flow is live in the tree: the page sends
`{host_peer_id, code}` to `POST /api/group/join`, the device dials the host over the mesh, and on
success writes `<data>/group-client.json` (`{host_peer_id, group_name, role, local_admin}`). An
IP:port or other non-64-hex input is refused in the page before any request is sent. The group
address is explicit — entered here or seeded into `group-client.json` by the upgrade — and is
never auto-learned from control facts. The join does not carry mesh facts: the device must already
have the workspace mesh record before it can dial the host. Confirmed 2.2.0 canary scope: the
group host is `vm2`; existing `9VH`/`84T` join with their existing identity; a fresh device cannot
enrol yet (`not_enrolled`); **Create a group** on a plain install answers `409
group_host_required`; host-private `/mcp/all` is deferred. The page has no join CLI; do not invent
an `--enroll` join command. The old hub-entry browser flow (`--enroll` as onboarding, `Device →
Machine → Enrol this machine`, the hub origin in `console.json`) is retired; `--enroll` remains
the `/devices` bootstrap in the tree, not a group join.

The app reads its configuration at boot; the workspace mesh record enables the mesh transport. The
machine appears in **Fleet → Machines** once it has joined and the group host reports it present;
real-machine presence is still to be observed at the canary.

## 3. Open the local page

Open Summrise (or `http://127.0.0.1:<port>/` on this machine). There is no sign-in, operator token
or session cookie: the page is served on loopback and guarded by the loopback/same-origin gate, so
if you can open it on the box, you are the operator.

One left rail, one page: **Machine** always, **Fleet** only while this machine is in a group.
**Machine** holds six tabs — **Terminal**, **Screen**, **Files**, **Runs**, **Tools** and
**Machine** — and works with no group at all. When joined, **Fleet** adds **Overview**, **Machines**,
**Activity** and **Access**, and group facts (topbar group chip, rail footer, group panel) appear on
the page.

Onboarding is a single card with three choices: **Use this machine only**, **Create a group**,
**Join a group**; create and join stay reachable from the group chip and the rail footer. The
local-first page is landed on `main` (slice 1, `d86a90e8`, plus the slice-2 group contract); the
local-origin browser gate `npm run gate:local` passes eight fixture legs (including `join`,
`host-down` and `group-remote`), the real-device leg was run on Linux in slice 1, and `--only
real` was not rerun in slice 2. The real group backend is landed and the real-process `group_e2e`
covers it; a real joined-group browser run and real-machine presence remain canary work. The old
five-destination hub console
(Overview · Machines · Activity · Access · Device) and its browser sign-in are retired.

## 4. Connect a client

The local page's **MCP access** card (in the avatar menu; also **Fleet → Access** when joined)
shows this machine's endpoint, the install-token path and read command, and a copyable client
configuration with the secret left out. What works today is local:

1. **Endpoint (current).** This machine's MCP URL is local: `http://127.0.0.1:<port>/mcp` with the
   install token from `<data>\token`:

   ```http
   POST http://127.0.0.1:<port>/mcp
   Authorization: Bearer <install token from <data>\token>
   ```

   For a joined group the stable endpoint is `http://127.0.0.1:<port>/mcp/all` with a fleet token;
   each tool call on `/mcp/all` names its target `device` in the tool call's `arguments` (optional
   when the token reaches one machine). The local `/mcp/all` gateway is **landed in slice 2**: the
   local device checks the token's shape, forwards the request over the group RPC, and the group
   host validates token/epoch/scope and resolves the target; the host-private `/mcp/all` listener
   stays deferred for the canary. Use it on a joined 2.2.0 group install once an admin has minted a
   fleet token; there is no public `https://console.saisi.online/mcp/<device-id>` endpoint any more.
2. **Tokens.** Local `/mcp` uses the install token file; nothing is minted in the page for it.
   Fleet tokens (`srm_` plus 64 lowercase hex characters) are the group credential, minted and
   revoked in **Fleet → Access** (or the group panel) by a group admin: a token covers a set of
   group machines, a tool set, destructive consent and an optional expiry; its value is shown once
   and stored only as a hash, so neither the list nor the audit can produce it again. A
   non-destructive preset is not a strict read-only guarantee; inspect tools whose destructive
   metadata is unknown before granting them. AI tokens are client credentials, never a way to sign
   in to the page or gain admin rights. No fleet token has been minted on a real canary group yet.

3. **Clients.** The MCP card offers DSH / Claude / Codex / Cursor configurations with `<token>` as
   the placeholder. Copy the endpoint and the token into the client you use. A fixed DeepSeek
   Harness block is in
   [`CONNECT-MCP.md#a-fixed-deepseek-harness-configuration`](CONNECT-MCP.md#a-fixed-deepseek-harness-configuration).
   The old hub-entry grant flow is retired: grants are no longer an operator-facing credential;
   [`CONNECT-MCP.md`](CONNECT-MCP.md) documents the current doors, tokens and the group status.

## 5. Make the first call

Any streamable-HTTP MCP client takes the endpoint and the bearer. With the token and the endpoint in
the shell:

```bash
TOKEN='<install token from <data>\token>'
ENDPOINT='http://127.0.0.1:<port>/mcp'
```

For a joined group, the gateway endpoint is `ENDPOINT='http://127.0.0.1:<port>/mcp/all'` with a
fleet token, adding `"device":"<target id or name>"` to each tool call's `arguments` when the
token reaches more than one machine; the host aggregate resolves the target within the token's
scope. The gateway is landed in slice 2; the host-private `/mcp/all` listener stays deferred for
the canary. The rest of this example uses the local `/mcp` door.

```bash
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}'
```

`result.tools` is the token's capability tool set, built-ins and plugin tools together: a tool
you did not select is absent. The protocol control tools `txn.begin`, `txn.commit` and `txn.abort`
are admitted independently of that allowlist. For an inspection-only first call, use `host.facts`
with `arguments: {}` and a token naming just that tool; no shell or transaction is needed. The full
request is in [`CONNECT-MCP.md#a-quick-check`](CONNECT-MCP.md#a-quick-check).

To drive a real shell, the token must explicitly name `terminal.create`, `terminal.write`,
`terminal.read` and `terminal.close`, with destructive consent for **create** and **write**. Close is
not marked destructive, but it still needs tool scope and a working transaction. An inspection-only
token should not gain a shell just to complete this example.

First create the terminal session:

```bash
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"terminal.create","arguments":{"kind":"pty"}}}'
```

The tool's answer carries the session `id`. Use it as `session` when beginning the unit of work:

```bash
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"txn.begin","arguments":{"session":"<session-id>","purpose":"Run the first shell command."}}}'
```

Keep the returned `txn` id. Calls naming this terminal session inherit its working transaction:

```bash
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"terminal.write","arguments":{"id":"<session-id>","data":"echo hello\r"}}}'

curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"terminal.read","arguments":{"id":"<session-id>","cursor":0,"wait_ms":1000}}}'
```

Close the terminal while its transaction is working, then commit the transaction:

```bash
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"terminal.close","arguments":{"id":"<session-id>"}}}'

curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"txn.commit","arguments":{"txn":"<txn-id>"}}}'
```

If the attempt fails after begin, close the terminal while the transaction is working and send
`txn.abort` instead of commit, using the same endpoint and headers:

```json
{"jsonrpc":"2.0","id":8,"method":"tools/call",
 "params":{"name":"txn.abort","arguments":{"txn":"<txn-id>","reason":"The first shell command did not complete."}}}
```

Commit declares the work done; abort declares that the attempt did not achieve its purpose. Neither
undoes side effects. These terminal sessions and work transactions are separate from MCP's HTTP
transport, which has no transport session.

A client token or grant must begin inside a live terminal session: `txn.begin` without `session` is
refused with `session_required`. A Required tool that names no terminal session, such as `files.read`
or `plugins.add`, must carry the returned id explicitly in its advertised `txn` argument. For example,
while the transaction is working, a token that also names `files.read` can send
`{"path":"notes.txt","txn":"<txn-id>"}` as that tool's arguments. Exempt reads such as `host.facts`,
`runs.list` and `runs.get` need no transaction and do not accept an extra `txn` argument.

Group calls appear in **Fleet → Activity** with their tool, token, device and result; local calls
remain on this machine's record (Machine → Machine shows local health and recent operations).
**Machine → Terminal** shows a live session and lets you take the keyboard back.

You can also skip the client for a first look: **Machine → Tools** lists every tool the machine
advertises with its schema. To call one, use the local `/mcp` door with the install token from the
MCP access card and a client (group fleet tokens are minted and revoked in Fleet → Access by a
group admin); the page does not run tools from the catalogue.

## 6. Add a plugin

A plugin adds a capability the built-ins do not have. It is an MCP server installed from a directory
on the device; its tools appear behind the same endpoint, under the same token, in the same record.

1. From the repository root, copy the reference to the Windows machine, for example:

   ```powershell
   New-Item -ItemType Directory -Force C:\SummrisePlugin | Out-Null
   Copy-Item -Recurse examples\plugins\hello C:\SummrisePlugin\hello
   ```

2. In the page, **Machine → Tools → Plugins → Add plugin**, paste `C:\SummrisePlugin\hello`. The path field calls
   `plugins.inspect`, which reads the manifest and starts nothing; **Add and run** stays disabled
   until the path is valid. The trust sentence is above the button:

   > This runs the plugin's code with this machine's privileges. Install only code you trust.

3. The row shows **Running**, its namespace and its tool count. The same page's catalogue lists
   `hello.greet` with its schema. On the local `/mcp` door the install token reaches every tool
   the machine advertises, so no token change is needed; a group fleet token's tool set is fixed
   at creation, so on a joined group a new token naming `hello.greet` (plus the `terminal.create` /
   `terminal.close` bootstrap tools and destructive consent for creating the shell) would be
   needed. Use step 5's create → begin
   flow, pass `{"name":"Ada","txn":"<txn-id>"}` to `hello.greet` while the transaction is working, then
close the session before committing or aborting. The audit records the call (group calls in
Fleet → Activity; local calls on the machine). The MCP installation example in
[`PLUGINS.md`](PLUGINS.md#installing-a-plugin-over-mcp) also passes `txn` to `plugins.add`.

**Remove** forgets the plugin and stops its process; it never deletes `C:\SummrisePlugin\hello`. The
full contract is [`PLUGINS.md`](PLUGINS.md). The old console-host end-to-end script retired with
the console crate in C5e; the page path above and the device's own tests are the current proof.

## 7. Revoke the token

The local `/mcp` credential is the install-token file `<data>\token`; it is this machine's password
and is read at device startup. The page has no revoke for it. Group fleet tokens are minted and
revoked in **Fleet → Access → Tokens** by a group admin on a joined machine: the next request with
a revoked token is `401`, and the value is never shown again (create a new token and update the
client's configuration). The 2.2.0 canary has not been installed, so this is not yet exercised on
a real group; the slice-2 `group_e2e` covers the gateway path. A token names the tools and the
destructive consent; revocation is the brake for the group credential.

## 8. Local only: this machine's own MCP door

A device is usable by the machine it runs on with no group at all. The install token at `<data>/token`
— `C:\ProgramData\Summrise\token` on a default Windows install — is the local owner credential:
reading that file (`Get-Content C:\ProgramData\Summrise\token`, as an administrator) is what proves
you own the box, and a call bearing it is authorized, including destructive tools, with no grant
and no approval prompt. Authorization does not waive transaction requirements: Required tools still
need a working transaction. The install owner may begin a device-scope transaction with
`txn.begin` and `{"purpose":"Inspect a local file."}`, then run a Required machine call with that
transaction. The file is protected to the service account and administrators; treat it as this
machine's password.

The local page's **MCP access** card (in the avatar menu; Fleet → Access when joined) shows the
loopback endpoint, built from the device's actual port (`http://127.0.0.1:<port>/mcp` — `18090`
on published 2.0.50 canary builds, not the old `18080` default), the token file's path and read
command, and a client configuration with the value left out — the page is served to anyone on
loopback, so it does not print the secret. Send the 64 characters as the bearer, without the
file's trailing newline. This door takes the install token only; a fleet token or a grant is
refused here:

```http
Authorization: Bearer <contents of C:\ProgramData\Summrise\token>
```

## 9. When it does not work

| What you see | What it means |
|---|---|
| `302` to `…cloudflareaccess.com` | Only for the old public MCP endpoint: the request hit a Cloudflare Access application before it. The local-first architecture promises no public MCP origin — use this machine's `http://127.0.0.1:<port>/mcp` or the group's `/mcp/all` — so a `302` here means an old public URL is still configured in the client. |
| `401` | The bearer was not accepted: the header is missing or not a bearer, or the value is not this machine's install token (local `/mcp` takes the install token only — a fleet token or a grant is refused there). Check the endpoint and the token file. For group fleet tokens, a revoked, expired or wrong-device token is also `401`; mint a new one. |
| `403`, JSON-RPC `-32001`, "tool not permitted by grant" | On the group path: the tool is outside the fleet token's (or grant's) set. A group token's tools and destructive consent are fixed at creation: create a token that includes the tool. The local `/mcp` door takes the install token only and does not use this gate. |
| `session_required` | On the group path: a client token or grant tried to begin without a live terminal session, or called a Required tool without its session-bound transaction. Create an authorized session, begin with `session` and `purpose`, then inherit it on terminal calls or pass its `txn` id to a Required tool that names no session. The local install token may instead begin a device-scope transaction with just `purpose` (§8). |
| `txn_ended` | The transaction was already committed or aborted. Begin a new transaction for new work; close the terminal while its transaction is working, before ending it. |
| `404`, `no_such_device` | On a group `/mcp/all`: the `device` argument names no machine in the token's group scope (or the machine was removed). The local `/mcp` door has no device id in its path. |
| `503` with `retry_after_ms` | On the group path: the target has no open mesh route or its queue is full — offline, between reconnects, or busy — or the group host is unreachable (the gateway answers `503 host_unreachable` with `Retry-After`). Retry after that many milliseconds; the machine's row in Fleet → Machines says whether it is back. |
| The machine says **offline** right after joining | Presence comes from the group host's mesh view; check that the group host is reachable and the machine is in Fleet → Machines. A machine that just (re)joined can take a refresh cycle to show present. |
| The machine stays **offline** after joining | The device cannot reach the group host on the operator's private network (mesh registration), or the join did not complete. **Last seen** is the last contact, and the retry sentence is one attempt behind, because a device cannot report the connection that failed. Check the group host's logs and the device's local health; no group-host diagnostics page is wired yet. |
| `http://<machine>:7737` does not open | The device binds `127.0.0.1` only, and the installer passes the publish's port (`18090` for these builds), not the compiled default 7737. Open this machine's local page; it is only for someone on the box. If the **tray** also points at 7737, the desktop host could not read its port file: check that `%ProgramData%\SummriseHelper\device.port` exists and is readable by the user. |
| No tray icon after an upgrade | The installer stops a stale `summrise-shell.exe` from an older release plus `SummriseDesktop.exe`/`summrise-helper.exe`, replaces `desktop\`, and refreshes the Run value (`SummriseShell`), both shortcuts and the one-shot `SummriseShellStart` task. The Run entry starts `<install>\desktop\SummriseDesktop.exe` with zero arguments at sign-in. In a signed-in session where the tray is still missing, run `summrise-launch.exe --start-shell --install <install>` or start `<install>\desktop\SummriseDesktop.exe` there. |
| `PLUGIN_TIMEOUT` from a plugin tool | The plugin did not answer inside 120 s. The call may still be running; read the plugin's log in **Machine → Tools → Plugins → Logs**, then retry. |
| Plugins says the machine needs a newer Summrise | The device build has no plugin host. The endpoint and the built-ins still work; update the device to add plugins. |
