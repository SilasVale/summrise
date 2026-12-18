# Quick start: an installed device to a first call

The short path: install, open this machine's local page (use it alone or join a group), connect a
client, make a call, add a plugin. There is no browser console and no sign-in. The long forms are
[`CONNECT-MCP.md`](CONNECT-MCP.md) (the endpoint, tokens and credentials) and
[`PLUGINS.md`](PLUGINS.md) (the plugin contract). The product statement is
[`PRODUCT.md`](PRODUCT.md).

**Where it stands (2026-12-18).** The hostless group architecture — fenced group state shared by
every member, direct caller→target calls, offline-anchor recovery and an operator-run migration —
is approved and is being implemented on the release branch; the hostless candidate is not released
or deployed. The current 2.2.0 canary still runs the earlier host-based group, and keeps that
group role until the operator-run migration and cutover. Its remote MCP through the `vm2` hub is
currently unreliable (2026-12-18 incident) and is not a path to rely on; the cutover removes the
hub relay and the temporary canary transport workarounds. The living status is
[`design/2026-12-17-local-first-status.md`](design/2026-12-17-local-first-status.md), and
[`RELEASE.md`](RELEASE.md) carries the release record. The rest of this guide describes the
hostless product; where a step belongs to 2.2.0 history or to still-pending slice-5 tooling, the
text says so.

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
From another machine neither port is reachable; a joined group extends the same page to the
group's machines directly over the operator's private network (LAN, VPN, Tailscale, ZeroTier).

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
the group panel: they show pending proposals, who still has to sign or accept, the recovery head
at the current fence, and the offline anchor flow (export the head, sign it offline with the
anchor key, import the signed recovery change). A recovery prepared on a removed or offline
machine must start from the canonical head that an honest member (or backup) holds — a stale
predecessor is invalid.

If this machine has not merged the latest group state the page says **out of sync**: it shows the
last state it merged, keeps local tabs working, and offers **Sync now** / Retry. Reachability and
Activity are this machine's observation and fan-out — as seen from here, from reachable machines
only — not a global claim.

**2.2.0 canary record (historical).** The current 2.2.0 canary keeps the earlier host-based group:
the `vm2` machine runs the group role, existing `9VH`/`84T` join with their existing identity, a
fresh device cannot enrol yet, Create a group on a plain install is deferred, and the `/mcp/all`
listener on the 2.2.0 host is deferred (the local `/mcp/all` gateway stays). Those boundaries
belong to 2.2.0 and are superseded for hostless by the approved 2026-12-18 design and the
operator-run migration / rollback runbook (slice 5); do not treat them as hostless behavior. The
legacy hub-entry browser flow (operator sign-in and console-origin enrolment) is retired;
`--enroll` remains only the `/devices` bootstrap, not a group join. **The 2.2.0 canary's remote MCP
path through the `vm2` hub is currently unreliable (2026-12-18 incident):** do not rely on it; the
hostless candidate is not deployed, and the cutover removes the hub relay and the temporary
canary workarounds (the work bridge itself stays).

The app reads its configuration at boot; the workspace mesh record enables the mesh transport. The
machine appears in **Fleet → Machines** once it has joined and this machine observes it online (or
"Not observed yet"); presence is advisory and never authorizes a call.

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
local-first page is landed on `main` (slice 1, `d86a90e8`, plus the slice-2 page group contract);
the page is being rewritten for the hostless group states in slice 4. The local-origin browser
gate `npm run gate:local` covers the fixture legs (the slice-2 run covered eight, including
`join`, the old unreachable-host state and `group-remote`; slice 4 replaces the host-shaped legs
with hostless ones),
the real-device leg was run on Linux in slice 1, and a real joined-group hostless browser run is
slice-4/canary work. The real-process `group_e2e` covers the group path; the hostless acceptance
record (slice 5) supersedes the host-shaped rows before the candidate is accepted. The old
five-destination hub console (Overview · Machines · Activity · Access · Device) and its browser
sign-in are retired.

## 4. Connect a client

The local page's **MCP access** card (in the avatar menu; also **Fleet → Access** when joined)
shows this machine's endpoint, the install-token path and read command, and a copyable client
configuration with the secret left out. The local door is current; the hostless group doors follow
the approved architecture and are being landed in slices 2/3:

1. **Endpoint (current).** This machine's MCP URL is local: `http://127.0.0.1:<port>/mcp` with the
   install token from `<data>\token`:

   ```http
   POST http://127.0.0.1:<port>/mcp
   Authorization: Bearer <install token from <data>\token>
   ```

   For a joined group the stable endpoint is `http://127.0.0.1:<port>/mcp/all` with a fleet token;
   each tool call on `/mcp/all` names its target `device` in the tool call's `arguments` (optional
   when the token names one machine). The calling machine sends the call **directly to the
   target** (one hop): the target verifies the caller's membership, the token record and hash,
   epoch, the token's explicit machine list, tool scope, destructive consent and expiry itself.
   There is no aggregate or router in the path, and a page grant is refused on `/mcp/all` (AI
   clients only). The `/mcp/all` listener on the 2.2.0 host is deferred for the canary; there is
   no public console MCP endpoint any more.
2. **Tokens.** Local `/mcp` uses the install token file; nothing is minted in the page for it.
   Fleet tokens (`srm_` plus 64 lowercase hex characters) are the group credential, minted and
   revoked in **Fleet → Access** (or the group panel) by a group admin: a token covers an
   **explicit, non-empty list of group machines**, a tool set, destructive consent and an optional
   expiry; its value is shown once and stored only as a hash, so neither the list nor the audit
   can produce it again. The machine list is always explicit: an empty selection is refused, and
   adding a machine does not widen an existing token. Removing a machine tombstones tokens scoped
   to it; removing an admin or an admin leaving advances the token epoch and all existing fleet
   tokens must be re-minted. `last_used` is not tracked per call: Access says "Not tracked — see
   Activity". A non-destructive preset is not a strict read-only guarantee; inspect tools whose
   destructive metadata is unknown before granting them. AI tokens are client credentials, never a
   way to sign in to the page or gain admin rights. The 2.2.0 canary has not had a fleet token
   minted on a real group yet.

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

For a joined group, the group endpoint is `ENDPOINT='http://127.0.0.1:<port>/mcp/all'` with a
fleet token, adding `"device":"<target id or name>"` to each tool call's `arguments` when the
token names more than one machine; with a single-machine token the `device` may be omitted. The
calling machine sends the call directly to the target, which verifies the caller, the token, the
epoch, the token's machine list, tool scope and destructive consent itself; no aggregate or
router sits in between. The rest of this example uses the local `/mcp` door.

**Deadlines, cancellation and retries (candidate architecture; not live on the 2.2.0 canary).**
One deadline hierarchy covers a group call:

- **non-`tools/call`** (list/read): gateway deadline 30 s, caller HTTP floor 35 s, target returns by 25 s;
- **ordinary `tools/call`**: gateway deadline 60 s, caller HTTP floor 65 s, target returns by 55 s;
- **`runs.*`**: gateway deadline 630 s, caller HTTP floor 640 s, target returns by 625 s; an explicit
  async run may return its run id by 625 s and be retrieved later.

The client's own HTTP timeout must sit above the class (35 s / 65 s / 640 s). A client left on a
shorter default, such as 60 s, will cut a long `runs.*` call — configure the 640 s floor or use an
explicit async run. The target returns a result or a structured timeout/cancel before the caller's
limit, never a gateway failure while the tool keeps running; an unreachable target is `503
target_unreachable` + `Retry-After`, a rate limit is `429 rate_limited` + `Retry-After`, and a
timeout is `504` with the structured payload and a trace. On caller disconnect the target cancels a
running `runs.exec` by default (an explicit async run may continue and be retrieved by id). The
page never auto-attaches to or polls another holder's session: a foreign read stops with
`session_not_owned`, and the page backs off with a named state instead of looping; `txn_required`,
`session_required` and `txn_ended` use the same stop/retry UI.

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

Group calls appear in **Fleet → Activity** with their tool, credential, caller, target and result —
from reachable machines only, not a complete record; local calls remain on this machine's record
(Machine → Machine shows local health and recent operations).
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
a revoked token is `401` from the target, and the value is never shown again (create a new token
and update the client's configuration). A peer that has not yet merged a revocation or removal may
still accept the old credential until it syncs — revocation and removal reach a partitioned
machine when it merges the state. The 2.2.0 canary has not been installed; the slice-2 `group_e2e`
covers the group path, and the hostless direct path is a slice-3/slice-4 gate. A token names the
tools, the machines and the destructive consent; revocation is the brake for the group credential.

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
| `401` | The bearer was not accepted: the header is missing or not a bearer, or the value is not this machine's install token (local `/mcp` takes the install token only — a fleet token or a grant is refused there). Check the endpoint and the token file. For group fleet tokens, a revoked, expired, out-of-scope or stale-epoch token is also `401`; mint a new one. |
| `403`, JSON-RPC `-32001`, "tool not permitted by grant" | On the group path: the tool is outside the fleet token's tool set, or the target refused the caller (not a member, stale epoch, legacy grant refused, or a page action that needs an admin). A group token's tools and destructive consent are fixed at creation: create a token that includes the tool. The local `/mcp` door takes the install token only and does not use this gate. |
| `session_required` | On the group path: an AI client's token tried to begin without a live terminal session, or called a Required tool without its session-bound transaction. Create an authorized session, begin with `session` and `purpose`, then inherit it on terminal calls or pass its `txn` id to a Required tool that names no session. The local install token may instead begin a device-scope transaction with just `purpose` (§8). |
| `session_not_owned` | On a group target: the session belongs to another holder (another page tab, machine or AI client). The page never auto-attaches to it: the read stops and shows a named state instead of polling. Use a session this holder owns, or the owner's page; do not retry in a loop. |
| `txn_ended` | The transaction was already committed or aborted. Begin a new transaction for new work; close the terminal while its transaction is working, before ending it. |
| `429 rate_limited` | A target or join/refusal rate limit tripped. Back off with jitter after `Retry-After`; the page shows a named state and does not poll in a loop. |
| `504`, timeout payload | The call outlived its deadline class or the caller disconnected; the target returned a structured timeout/cancel before the caller limit — no gateway failure was raised while a tool kept running. Check Activity for whether the tool ran; retry with the right class, or use the 640 s caller floor / an async run for `runs.*`. |
| `404`, `no_such_device` | On a group `/mcp/all`: the `device` argument names no machine in the token's explicit machine list (or the machine was removed). Unknown, removed and non-member targets answer the same refusal. The local `/mcp` door has no device id in its path. |
| `503` with `retry_after_ms` | On the group path: the target is unreachable from this machine — offline, between reconnects, no route, or busy — or a join/action could not reach a bootstrap peer (`target_unreachable`, `join_unreachable`, `invite_not_synced`). Retry after that many milliseconds; the target's row in Fleet → Machines says whether this machine observes it back. A join whose invite has not yet merged on the peer it reached says `invite_not_synced`: try another bootstrap hint or Retry. |
| The machine says **offline** right after joining | Presence is this machine's mesh observation, not a host's view: a peer may be offline here while online elsewhere, and a machine that just (re)joined can take a refresh cycle to be observed. A machine in a partition keeps its last merged state and shows out of sync. |
| The machine stays **offline** after joining | The device cannot reach any bootstrap peer or hint on the operator's private network, or the join did not complete. **Last seen** is this machine's last contact; check the candidate peer and device logs — there is no group-wide diagnostics page. |
| `http://<machine>:7737` does not open | The device binds `127.0.0.1` only, and the installer passes the publish's port (`18090` for these builds), not the compiled default 7737. Open this machine's local page; it is only for someone on the box. If the **tray** also points at 7737, the desktop host could not read its port file: check that `%ProgramData%\SummriseHelper\device.port` exists and is readable by the user. |
| No tray icon after an upgrade | The installer stops a stale `summrise-shell.exe` from an older release plus `SummriseDesktop.exe`/`summrise-helper.exe`, replaces `desktop\`, and refreshes the Run value (`SummriseShell`), both shortcuts and the one-shot `SummriseShellStart` task. The Run entry starts `<install>\desktop\SummriseDesktop.exe` with zero arguments at sign-in. In a signed-in session where the tray is still missing, run `summrise-launch.exe --start-shell --install <install>` or start `<install>\desktop\SummriseDesktop.exe` there. |
| `PLUGIN_TIMEOUT` from a plugin tool | The plugin did not answer inside 120 s. The call may still be running; read the plugin's log in **Machine → Tools → Plugins → Logs**, then retry. |
| Plugins says the machine needs a newer Summrise | The device build has no plugin host. The endpoint and the built-ins still work; update the device to add plugins. |
