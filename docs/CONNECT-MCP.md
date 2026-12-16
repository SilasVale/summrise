# Connecting an AI client

> In a hurry? [`QUICKSTART.md`](QUICKSTART.md) is the five-minute path from an installed device to a working client; this document is the long form.

The hub entry carries a standard streamable-HTTP MCP endpoint for each device, plus one aggregate
endpoint for a token that spans several. It is **not** the page's `POST /mcp` envelope: that route
on the same hub-entry origin belongs to the page and takes its principal credential. This endpoint
is for an MCP client (DeepSeek Harness, any `StreamableHTTPClientTransport`), and its credential
is a bearer the hub entry accepts: a signed grant for a session, or a permanent token for a
configuration that must not change. S5 P3 retired the console's own `/mcp*` rows and C5e
deleted its crate; the doors are the hub entry's (`device/device/src/entry/mcp/`), and the path
and bearer are unchanged. In the examples below, `<hub>` names the hub-entry origin that serves
the page and the MCP door.

What can appear behind the endpoint is larger than the static registry. The device advertises its
built-in tools plus every running plugin's tools; the endpoint forwards `tools/list` to the device
so the client sees the same catalogue. A plugin tool is called exactly like a built-in, with the
same token scope and the same audit row.

## The page's own `/mcp` call

The operator page's `callTool` posts the `{device_id, request}` wrapper to the exact `/mcp` path
(never `/mcp/<device-id>` or `/mcp/all`) with its per-load principal credential in
`x-summrise-principal-credential` instead of a grant or token bearer. The page credential is a
page-door credential: its assertion is control-signed, and its holder proof names the page's own
per-load `page:<32 hex>` target and binds `PageApi` over the exact wrapper. The entry verifies it
offline (workspace pin, root/subkey chain, holder proof, audience, time, epoch, policy, role ceiling
and replay) and then bridges it to a short-lived child assertion under the hub's epoch subkey for an
ephemeral holder key. The child copies the verified principal, role, services, destructive consent,
workspace and expiry (never beyond the parent's) and narrows the audience to the one resolved target
device; it is then a normal portable principal bound to `mcp:<target peer>` over the inner JSON-RPC
request, so target and hub self-execution admission are unchanged. A member page credential is
refused at the entry (the MCP services door is operator/admin only), and tampered wrappers or
proofs, wrong targets, expired assertions and replayed proofs are closed `403` refusals that write
no ingress row or target pair. The bridge never signs with the root; the hub control role mints
with its epoch subkey only.

A page assertion is minted for the signed-in browser session at `POST /principal/assertion`: an
operator or admin session's page assertion carries `allow_destructive: true` (the page's own
terminal and workspace actions are the operator's own browser), while a member session's
assertion keeps `false`. Issued tokens and grants, and the entry's `/auth` cookie assertion, keep
their own `allow_destructive` flags; the child copies the page assertion's destructive consent
unchanged.

## The endpoint

```
POST https://<hub>/mcp/<device-id>
Authorization: Bearer <lowercase hex of the GrantEnvelope JSON, or srm_… for a token>
Content-Type: application/json
Accept: application/json, text/event-stream
```

The path is the device id: 64 lowercase hex characters, the registered public key. The endpoint speaks
MCP `2025-06-18`; it answers JSON (no SSE), and every request carries a grant, or a token the hub
entry turns into one. HTTP is stateless: there is no **MCP transport session** or `Mcp-Session-Id`. Terminal
sessions and work transactions still exist on the device; they are separate from the transport.

The page has the same flow without the curl for the token half: **Access → Tokens**, or
**Connect a client → Tokens** from Overview, Device or the account menu, mints a permanent token
through the page's own operator session and shows the endpoint and the header. Access and the quick
sheet both have two tabs: **Endpoint**, and **Clients and tokens** (the client configuration and the
token list in one tab). They do not mint grants — those are one API call with the operator session,
below. The curl is for a script or an operator on a machine without the page.

## Mint a grant

A grant is minted by the hub entry's control role and signed with its grant key. It names one device, the tools the
client may call, an expiry and whether destructive tools are pre-approved. Use the operator token:

```bash
HUB=https://hub.example.com
SESSION=$(curl -sS -X POST "$HUB/auth" \
  -H 'content-type: application/json' \
  -d '{"token":"<the 64-hex operator token>"}' | python3 -c 'import json,sys; print(json.load(sys.stdin)["token"])')

GRANT_JSON=$(curl -sS -X POST "$HUB/grants" \
  -H "authorization: Bearer $SESSION" -H 'content-type: application/json' \
  -d '{"device_id":"<device-id>","tools":["host.facts"],
       "expires_in_s":3600,"allow_destructive":false}')

GRANT_HEX=$(printf '%s' "$GRANT_JSON" | python3 -c 'import json,sys; print(json.dumps(json.load(sys.stdin),separators=(",",":")).encode().hex())')
```

The hex is the envelope's JSON bytes. Re-serializing the JSON is safe: the signature is over the
grant's canonical message, not over this byte encoding. The grant is a **bearer**: whoever holds the
hex until `expires_at_ms` can call the tools it names on that one device. A one-hour grant is a
reasonable interactive session; a seven-day grant is not.

`allow_destructive` is the operator's signed consent. Leave it `false` and a destructive tool still
reaches the device, which answers with its `Ask` refusal naming the flag; set it `true` only for the
window in which you want a destructive call to run without a per-call prompt.

This minimal grant can call `host.facts` with `{}` without a terminal session or transaction. File
work needs a different scope and the full
[`QUICKSTART.md` lifecycle](QUICKSTART.md#5-make-the-first-call): allow `terminal.create`,
`terminal.close` and the file tools you need, with destructive consent for creating the session;
then call `terminal.create`, `txn.begin` with `session` and `purpose`, and pass the returned `txn`
explicitly to `files.read` or another Required tool that names no terminal session. Close the
terminal while the transaction is working, then commit, or abort on failure. Abort declares
non-success and undoes nothing. The `txn.begin`, `txn.commit` and `txn.abort` control tools are
admitted independently of the capability allowlist; bootstrap and file tools still need scope.
A client token or grant cannot use a device-scope `txn.begin` without `session` (`session_required`).
Beyond `terminal.create` (the bootstrap call) and the twenty exempt tools, a call needs a working
transaction. The exempt tools take no extra `txn` argument: `txn.begin`, `txn.commit`, `txn.abort`,
`terminal.list`, `terminal.goal`, `state.get`, `host.facts`, `browser.list`, `monitor.list`,
`monitor.status`, `forward.list`, `plugins.list`, `plugins.inspect`, `runs.list`, `runs.get`,
`runs.status`, `system.process_list`, `journal.get`, `journal.read` and `journal.day`. The
exemption is not read-only: `txn.begin`, `txn.commit`, `txn.abort` and `terminal.goal` write
records or claims.

## Permanent tokens

A grant expires, so a configuration built around one has to be rebuilt. A **permanent token** is the
hub entry's answer for a client whose configuration must stay fixed: the control role issues it
once, the client sends it on every request, and the hub entry turns it into a short grant each time.

Create it in the page: **Access → Tokens** or **Connect a client → Tokens**. Choose **this machine**
for `/mcp/<device-id>`, name it, choose the tools it names,
tick the destructive consent (the same `allow_destructive` a grant carries — unticked means a
destructive call is refused immediately, and the refusal names the consent it needs), and press
**Create token**. The token is `srm_` followed by 64 lowercase hex characters (68 in all), returned
once at creation:

```
srm_<64 lowercase hex characters>
```

The hub entry stores only the token's SHA-256 hash, so the page cannot show it again — not in the list,
not in a later session, not in the audit. It is a **bearer**: treat it like a password. Do not commit
it, and keep it out of a URL, a shell history and a screenshot.

The endpoint is the same; only the bearer changes:

```
POST https://<hub>/mcp/<device-id>
Authorization: Bearer srm_<64 lowercase hex characters>
```

The hub entry hashes the token, finds the record and checks that the record's device is the path's
device. The control role then mints a **60-second grant** naming exactly the token's tools and
carrying the token's destructive consent, and runs the existing grant path. The device receives an ordinary signed grant
and verifies it offline; a token never reaches it. An unknown or revoked token, or one created for
another device, is a `401`, and no frame is forwarded.

### A fixed DeepSeek Harness configuration

```yaml
- id: mcp-summrise-device
  name: '@deepseek-ai/dsh-mcp-client'
  config:
    serverName: summrise-device
    transport: streamable-http
    url: https://hub.example.com/mcp/<device-id>
    headers:
      Authorization: Bearer srm_<64 lowercase hex characters>
```

Replace the placeholder with the token the page showed you. The value is fixed: it does not change
when a grant expires, because this configuration holds no grant — the hub entry mints one per request,
so there is nothing here to renew. The only edit it ever needs is a new value after you revoke a token
and create another. Keep the file that holds it out of the repository (or have the deployment inject
the literal from a secret); the header is the password. Behind Cloudflare Access, add the same
`CF-Access-*` headers as the grant configuration below — the token is the endpoint's credential, not
the edge's.

### Scope and revocation

A **device** token is bound to **one device**, a **non-empty tool set**, and the destructive consent
it was created with. An **aggregate** token is bound to the list of devices it was created with; see
[One endpoint for several devices](#one-endpoint-for-several-devices). The path must match: a device token for device A sent to `/mcp/<device B>` is refused with `401`, and
a tool outside its set never reaches the device, because the minted grant does not name it.
A token is not an operator session: it cannot mint grants, list devices, read the audit, or create
another token. The control role accepts at most 64 tokens per workspace.

### Plugin tools in the scope

A plugin tool enters a token's scope the same way a built-in does, with one device-side fact the
control role checks first. When a token names a tool outside the built-in registry, the control role
reads the machine's advertised tools from the presence seam at mint time: the name is accepted only
if the device advertises it. If the machine is offline the request is refused with `unknown_tool`
and "connect the machine, then mint the token" — rather than minting a scope that may be a typo.
An **aggregate** token stays on the static registry in v1: a plugin tool is per-device, so it is
refused with a sentence that says so.

The page no longer reads a per-device catalogue. Its one catalogue is the control role's static
`GET /tools` registry, which answers `{name, destructive, description}` for the built-in tools; the
page caches that answer for the session, and when the registry cannot be read (an empty answer or a
transport failure) it keeps the embedded built-in fallback list and never prints a destructive count
it did not read.
**Device → Tools**, the plugin section and the token form all count that static catalogue; an offline
machine still lists its built-in tools and is named as offline in the token form's coverage. The old
per-device `GET /fleet/:id/tools` read is retired. A machine's own `tools/list` over MCP remains the live
per-machine list: a client reads it from the machine, and the tool sheet says so instead of drawing an
input schema the static registry does not carry.

A token is **permanent by default**. Creation may give it an **expiry** between one hour and 365
days; the sheet's **Expires** select offers never, 30, 90 and 365 days, and the list's Expires column
says the date (with its year) or `never`. An expired token is refused with `401` (the denial log keeps `expired_api_token`) before it
can mint a grant; expiry is checked before the device match. **Rotate** keeps the lifetime policy —
the new value gets the same duration counted from the rotation, not the old absolute date.

Revocation is the only withdrawal for a permanent token. Connect's token list shows each token's
name, creation date, tool set, expiry and **last use** (`last used <date>`, or `never used`) —
never the token — and **Revoke** asks for confirmation. The in-memory list is current; the file is
written at most once a minute, so a reload may show a last-use value up to a minute old. After it, the next request with that token is
`401` and the token is gone from the list: neither the page nor the audit can show it again.

The audit names the token's **record id** (`token_id`, not the secret) on every MCP line that token
authenticated, so a call can be attributed to the credential that made it; the grant-authenticated
path and the page's operator route carry no `token_id`. The audit table resolves that id to the
token's name when the token list has it, shows the short id otherwise, and its **Token** filter
narrows the window to one credential. The `srm_…` value never enters the audit.

**Rotate** on the same row replaces a token in one action: the new value keeps the name, device,
tools and destructive consent, the old value stops working the moment the replacement succeeds, and
the new value is shown once. The audit records the change as a `token` creation and a `token_revoke`
with detail `rotated`, both naming the device. Rotation writes the new record and drops the old in a
single atomic file replacement.

### Which one to use

- **Grant** — an interactive session you start and end. It expires on its own, so there is no
  revocation step, and a short lifetime limits a leak. Mint a fresh one when it expires; the config
  changes, and that is the cost.
- **Permanent token** — a client whose configuration cannot be rewritten: an unattended agent, a CI
  job, a workstation assistant. Configure once, then manage access by creating and revoking tokens. It
  is a long-lived password, so scope it narrowly and revoke it when the client is retired.

If the client can be handed a fresh grant each session, that is the safer default. A token is for the
configurations that cannot.

## One endpoint for several devices

`POST https://<hub>/mcp/all` is the aggregate transport: one MCP server whose tools take a
`device` argument. Its bearer is an **aggregate token** (`srm_…`) whose scope is a list of
devices. `initialize` answers from the token's device list; `tools/list` is answered by the first
allowed device that is online and every tool's schema gains the `device` property (optional when
the token reaches exactly one machine); a `tools/call` resolves `device` — an id, or a name unique
among the token's devices — strips it, and signs an ordinary sixty-second grant for that device.
The device sees exactly the grant `/mcp/<id>` sends; the token never reaches it.

Create one with the operator session from the previous section:

```bash
curl -sS -X POST "$HUB/tokens" \
  -H "authorization: Bearer $SESSION" -H 'content-type: application/json' \
  -d '{"name":"dsh","device_ids":["<id>","<id>"],"tools":["host.facts"],
       "allow_destructive":false}'
```

The answer carries the plaintext once. Use it as the bearer on `/mcp/all`:

```json
{"mcpServers": {"summrise": {
  "type": "http",
  "url": "https://<hub>/mcp/all",
  "headers": {"Authorization": "Bearer srm_…"}
}}}
```

The device list is the scope: a call naming a device outside it is refused before a frame is sent,
and a name shared by two allowed devices is ambiguous and refused, never guessed. A device token is
refused on `/mcp/all`; an aggregate token is refused on `/mcp/<device-id>`. In **Access → Tokens** or
**Connect a client → Tokens**, choose **all machines** to mint an aggregate token for the machines
enrolled now; choose **this machine** for a one-device token. The account menu's **Tokens** opens
the same controls. The API operations are `POST /tokens` with `device_ids`, `GET /tokens` and
`DELETE /tokens/<id>`. Grants remain limited to one device.

### Service URIs and the P4 router

A `device` argument may also be a service URI, `mcp://<service>`, when `/health` advertises
`features.service_uri: 1`: the control role asks its service directory which machines in the token's
list offer that name. `panel://` is the device panel's address and is refused at this MCP door.

That argument routes through the service resolver (the `SUMMRISE_P4_ROUTER` flag retired with
S5 P4: routing is unconditional, rollback is the previous signed release). The resolver keeps the
same rules the rest of this door keeps: the lookup is scoped to the caller's verified workspace, the token's device list
narrows the candidates, and the workspace profile decides the one device left. A name held by no
reachable machine in scope, a machine that went offline, and a name that exists only in another
workspace all answer the same `unknown device` 404 - the hub entry does not tell a caller which of
them happened. Several in-scope holders are refused as ambiguous with at most ten candidates
named, and a device the workspace profile refuses is a `workspace_policy_denied` 403.

A bare device id or name is unaffected: the resolver path applies only to a service URI, and there
is no switch back to the pre-router inline arm in this build.

### Omitting the device argument

When the token reaches exactly one registered machine, `device` is optional: the `tools/list`
schema leaves it out of `required` (its description says it defaults to the only device in scope),
and the `initialize` instructions say the same. A `tools/call` that omits it is sent to that
machine, and the argument is never forwarded to the device:

```json
{"jsonrpc":"2.0","id":3,"method":"tools/call",
 "params":{"name":"host.facts","arguments":{}}}
```

With no registered machine in scope the call is refused, HTTP 400 and JSON-RPC `-32602`:

```
invalid params: tools/call omitted params.arguments.device, and no device is registered in
this token's scope; connect or register a device, or pass params.arguments.device
```

With several it is refused the same way, naming the candidates as `id (name)`, capped at ten with
`and N more`:

```
invalid params: tools/call omitted params.arguments.device, and this token reaches 2 devices:
<id> (ALPHA), <id> (BETA); pass the device id or a unique device name
```

An explicit `device` is unchanged: a known id or unique name resolves; an unknown one is 404
`-32602`; one outside the token or an ambiguous name is 403 `-32001`; `""` or a non-string is 400
`-32602` `invalid params: tools/call requires params.arguments.device`.

### Stable tool aliases

On `/mcp/all`, `tools/list` advertises a flattened alias beside every dotted tool name whose alias
does not collide with a real name: `runs.exec` stays, and `runs_exec` is added with the description
``Stable alias of `runs.exec`: the same tool and arguments.`` followed by the original text. A
harness registers the alias verbatim, so the model can call the name an error sentence uses.

A `tools/call` naming the alias works too: the hub entry rewrites `runs_exec` to `runs.exec` only
when the credential does not permit the presented name itself and exactly one permitted tool
flattens to it. An exact (or wildcard) permission always wins, so a real tool that happens to look
flattened is never redirected; an alias that matches two permitted tools is left alone and refused
by the ordinary permission check. The device also accepts the flattened alias on every door,
resolving it only when exactly one registry tool matches; the audit and journal keep the real tool
name. The per-device `/mcp/<device-id>` list is unchanged: no aliases are added there.

### Trimming the tool list

`tools/list` accepts an optional capability filter in its params:

- `capability` — one group name (non-empty string)
- `capabilities` — several group names (array of non-empty strings)

They are one union, in first-seen order, duplicates dropped. A tool's group is the segment before
its first dot: `memory.append` is `memory`, a plugin's `kiln.compile` is `kiln`. The filter is
removed before the request is forwarded, and it trims the device's answer before the grant
allow-list filter, so "unknown group" means the device does not advertise it, not that the token
cannot see it. No filter (or an empty `capabilities` array) is the whole surface, exactly as
before:

```json
{"jsonrpc":"2.0","id":5,"method":"tools/list","params":{"capability":"memory"}}
```
```json
{"jsonrpc":"2.0","id":6,"method":"tools/list","params":{"capabilities":["memory","txn"]}}
```

A group no tool names is a `-32602` error that lists the advertised groups, so a client can plan
its next request without a second full list:

```
invalid params: unknown capability `foo`; this endpoint advertises: files, memory, terminal, browser, monitor, runs, system, host, screen, forward, state, journal, plugins, txn
```

A malformed filter is refused rather than silently returning everything: ``invalid params:
`capability` must be a non-empty string``, ``invalid params: `capabilities` must be an array of
capability names``, or ``invalid params: `capabilities` must be an array of non-empty strings``.
The filter is read only from a `tools/list`; a `tools/call` argument of the same name is the
tool's own and is untouched.

## The built-in catalogue

The device's built-in surface is 57 tools in 14 capability groups, listed here in `tools/list`
order. A running plugin adds its own `<namespace>.<tool>` entries to the same list; this table is
the built-in registry (`device/core/src/registry.rs`), and a name outside it is not a built-in.

| Tool | Capability | Required arguments | Transaction |
|---|---|---|---|
| `files.read` | files | `path` | required |
| `files.write` | files | `path`, `content` | required |
| `files.mkdir` | files | `path` | required |
| `files.list` | files | `path` | required |
| `memory.append` | memory | `text` | required |
| `memory.update` | memory | `id`, `text`, `tags` | required |
| `memory.delete` | memory | `id` | required |
| `memory.search` | memory | `query` | required |
| `memory.list` | memory | — | required |
| `memory.export` | memory | — | required |
| `terminal.create` | terminal | `kind` | bootstrap |
| `terminal.write` | terminal | `id`, `data` | required |
| `terminal.read` | terminal | `id` | required |
| `terminal.resize` | terminal | `id`, `rows`, `cols` | required |
| `terminal.close` | terminal | `id` | required |
| `terminal.list` | terminal | — | exempt |
| `terminal.goal` | terminal | `id`, `action` | exempt |
| `terminal.screen` | terminal | `id` | required |
| `browser.list` | browser | — | exempt |
| `browser.open` | browser | `url` | required |
| `browser.navigate` | browser | `target`, `url` | required |
| `browser.eval` | browser | `target`, `expression` | required |
| `browser.screenshot` | browser | `target` | required |
| `browser.cast` | browser | `target` | required |
| `browser.close` | browser | `target` | required |
| `browser.shutdown` | browser | — | required |
| `monitor.add` | monitor | `kind`, `host`, `port`, `interval_ms` | required |
| `monitor.remove` | monitor | `id` | required |
| `monitor.list` | monitor | — | exempt |
| `monitor.probe` | monitor | `id` | required |
| `monitor.status` | monitor | `id` | exempt |
| `runs.exec` | runs | `command` | required |
| `runs.list` | runs | — | exempt |
| `runs.get` | runs | `id` | exempt |
| `runs.status` | runs | `id` | exempt |
| `system.process_list` | system | — | exempt |
| `system.process_kill` | system | — | required |
| `system.net_test` | system | `host`, `port` | required |
| `host.facts` | host | — | exempt |
| `host.restart` | host | — | required |
| `screen.capture` | screen | — | required |
| `forward.add` | forward | `name`, `listen`, `target`, `via`, `auth` | required |
| `forward.remove` | forward | `name` | required |
| `forward.list` | forward | — | exempt |
| `state.get` | state | — | exempt |
| `journal.get` | journal | `traces` | exempt |
| `journal.read` | journal | `limit` | exempt |
| `journal.day` | journal | `day_start_ms`, `day_end_ms` | exempt |
| `plugins.list` | plugins | — | exempt |
| `plugins.inspect` | plugins | `path` | exempt |
| `plugins.add` | plugins | `path` | required |
| `plugins.remove` | plugins | `namespace` | required |
| `plugins.restart` | plugins | `namespace` | required |
| `plugins.logs` | plugins | `namespace` | required |
| `txn.begin` | txn | `purpose` | exempt |
| `txn.commit` | txn | `txn` | exempt |
| `txn.abort` | txn | `txn` | exempt |

`required` means the call needs a working transaction (the gate refuses `txn_required`
otherwise); `exempt` means it takes none, which is not a claim that it is read-only; `bootstrap`
is the one call that creates a session and so cannot require a transaction. `terminal.create` is
also destructive: the token's consent still covers creating a process. `system.process_kill`
takes exactly one of `pid` or `name`; neither is schema-required, and the device refuses a call
naming both or neither.

On `/mcp/<device-id>` this is the list (plus plugin tools). On `/mcp/all` every entry gains a
`device` argument, required unless the token reaches exactly one machine, and a flattened alias
beside its dotted name (`runs_exec` beside `runs.exec`). `txn` is an optional schema property on
the 36 `required` tools, but a call that names no session must carry it; the 20 `exempt` tools and
`terminal.create` do not. `txn.begin`'s schema requires only `purpose`, yet a client credential
must also pass `session` (see [Runs and transactions from a client](#runs-and-transactions-from-a-client)).

## Runs and transactions from a client

### A bare runs.exec

A client credential cannot begin a device-scope transaction, and a session-less machine call
without one is refused `session_required`. For a `runs.exec` with neither `session` nor `txn` (an
empty `txn` counts as absent), when the credential permits `terminal.create`, the control role opens a
PTY session and a session-bound transaction under the caller's own grant, tags the call with the
transaction, and ends it after the answer: commit on success; abort and close the session when the
run failed or the exchange timed out. The run's answer keeps its facts and gains the ids beside
them, in both the text JSON and `structuredContent`:

```
"txn": "<txn id>", "session": "<session id>", "auto": true
```

An explicit `txn` or `session` is forwarded exactly as before, with no session created. A grant
that cannot reach `terminal.create` is unchanged too: the call is forwarded untagged and the
device's own gate answers. If the caller already holds a working transaction, `txn.begin` is
refused `txn_already_open`: the hub entry returns that refusal as HTTP 502
`transaction_unavailable`, closes the session it opened, and does not abort the caller's record.

### When a transaction has ended

A refusal saying `txn_ended` or `session_required` carries a machine-readable next step beside its
sentence, on every forwarded path. A JSON-RPC error gets it under `error.data.next`; a tool-level
`isError` answer under `result.structuredContent.next`. Existing fields are kept, an existing
`next` is not overwritten, and any other answer is byte-identical:

```json
{"action":"begin_txn","tool":"txn.begin","reason":"txn_ended",
 "hint":"the transaction this call rode has ended; begin a new one with txn.begin, then retry the call"}
```

For `session_required` the next step names the session to create:

```json
{"action":"create_session","tool":"terminal.create","reason":"session_required",
 "hint":"this call must ride a session: create one with terminal.create, begin a transaction inside it, and pass that transaction on calls that name no session"}
```

`action` and `hint` are always present; a key the fix needs joins them. `tool` and `reason` are in
the example above. `retry_after_ms` is on a rate-limited in-band target switch: the milliseconds
to wait before sending the same switch again (one switch per second, so `1000` today). The whole
refusal, exact:

```json
{"control":"target","applied":false,"reason":"target_switch_rate_limited",
 "next":{"action":"wait_and_retry","hint":"a target switch may start a new cast on the device; wait a second and send the same switch again","retry_after_ms":1000}}
```

## Older devices

A device running a build without the plugin host advertises no `plugins.*` tools. The endpoint, the
bearer and the built-in tools are unchanged; **Device → Tools → Plugins** says *This machine
needs a newer Summrise to host plugins* and shows no Add button. A token cannot name a plugin tool,
because the device never advertises one. Nothing about `/mcp/<device-id>` or `/mcp/all` changes.

## DeepSeek Harness

Below is the grant path, for a session. For the same client with a fixed credential, see
[A fixed DeepSeek Harness configuration](#a-fixed-deepseek-harness-configuration) above.

```yaml
- id: mcp-summrise-device
  name: '@deepseek-ai/dsh-mcp-client'
  config:
    serverName: summrise-device
    transport: streamable-http
    url: https://hub.example.com/mcp/<device-id>
    headers:
      Authorization: !!js '`Bearer ${process.env.SUMMRISE_GRANT}`'
```

Put the hex in `SUMMRISE_GRANT` for that process; do not commit it. The tools appear under
`mcp__summrise-device__<tool>`. A new grant means a new `SUMMRISE_GRANT`; the token form above has no
grant to renew.

Both forms need the two edge headers if the hub entry is behind Cloudflare Access with a
**service-token** policy for the endpoint:

```yaml
      CF-Access-Client-Id: <the service-token id>
      CF-Access-Client-Secret: <the service-token secret>
```

## Cloudflare Access

The endpoint must be its own Access application for `hub.example.com/mcp/*` — the wildcard path,
**not** the exact `/mcp`, which is the hub entry page's own envelope and takes the page's principal
credential rather than an MCP bearer:

- **bypass** — the bearer (a signed grant or an `srm_` token) is the credential; the client sends no
  Access headers; or
- **service token** — the client sends the two `CF-Access-*` headers, and the bearer is still required.

Do **not** add the AI client to the operator application. Any verified Access JWT, including a
service token, is a full operator on this hub entry: it can mint any grant, read the audit and delete
devices. The bearer would then be a hint rather than a boundary. The endpoint's app-level authorization
is the bearer — grant or token — never the Access identity.

A loopback or tunnel deployment without Access needs no dashboard step.

## Security

- **A grant or a device token names one device.** A grant names the device id and the path must
  match it; a device token is bound to one device at creation, and the hub entry refuses a path that
  names another. An aggregate token names a list and is accepted only on `/mcp/all`.
- **Tool scope is enforced twice:** the hub entry refuses a `tools/call` outside the grant before the
  frame leaves (for a token, outside the token's tool set), and the device re-verifies the same signed
  bytes offline.
- **Grants cannot be revoked before expiry.** Rotate by minting a new grant and letting the old one
  expire. A token is permanent unless created with an expiry; **Revoke** in Connect withdraws
  it, and its next request is
  `401`.
- **A plugin tool has no separate policy.** It is authorized by the same token scope and destructive
  flag as a built-in, and the audit names the namespaced tool (`hello.greet`), so the call is
  attributable. Installing the plugin is the trust decision; the token is the runtime brake.
- **HTTPS only.** The bearer is a secret in a header; never put it in a URL, a shell history, a
  repository or a screenshot.
- **A frame runs once.** Every grant carries a signed nonce; the device remembers the ones it has
  admitted and refuses a repeat (`error_kind:"replay"`), so a captured frame cannot re-run a call.
  A grant signed before this existed (no nonce) is still accepted.
- **The device checks, in order:** the grant's signature against the hub entry's grant key, that the grant
  names this device, the expiry (with five minutes of clock skew), the tool against the grant's list,
  and the nonce. A failure in any of them is a JSON-RPC `-32001` and a `deny` line in
  `events.jsonl`; none of them reaches the capability.
- **The device's audit names the credential.** A hub-entry call authorized by a permanent token
  records that token's `id` (never the secret); calls through the device's own page record
  `transport:"panel"`; a mesh peer records its public key.

## Limits

- A per-device endpoint reaches one device; `/mcp/all` reaches the aggregate token's device list.
- No SSE: a `GET` on the path is `405`, and the official client tolerates that.
- `tools/list` is answered by the device, so an offline device cannot list its tools. A plugin's
  tools are in that list only while it is `running`. The optional capability filter and the stable
  aliases are answered by the hub entry around that answer.
- A plugin call is one at a time per plugin and times out after 120 s with `PLUGIN_TIMEOUT`; the
  device stays healthy and the plugin is not killed for a slow call.
- The body cap is 8 MiB (the device's own `/mcp` cap); files are base64 and capped at 1 MiB.
- `runs.exec` may block for its own timeout, up to ten minutes.
- 57 built-in tools per device in main: 20 exempt from the transaction gate, 1 bootstrap
  (`terminal.create`), 36 transaction-required; the aggregate list adds one flattened alias per
  dotted name. An older deployed device may advertise fewer. UNVERIFIED: a 2.0.47 device seen
  through one client advertised 55, without `runs.status` and `terminal.goal`; whether that is a
  version boundary or token scope has not been verified.

## A quick check

```bash
curl -sS -X POST "https://hub.example.com/mcp/<device-id>" \
  -H "authorization: Bearer $GRANT_HEX" \
  -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"curl","version":"0"}}}'
```

The result carries `"protocolVersion":"2025-06-18"`, `"serverInfo":{"name":"summrise-entry",...}`,
and instructions naming the one device. Send `tools/list` to see the grant's capability tools
(for a token, the token's tools) and the transaction control tools. Then make the standalone read
permitted by the minimal grant above:

```bash
curl -sS -X POST "https://hub.example.com/mcp/<device-id>" \
  -H "authorization: Bearer $GRANT_HEX" \
  -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"host.facts","arguments":{}}}'
```

For `files.read`, first complete the authorized session bootstrap and begin described above; while
that transaction is working, the file call's arguments include both `path` and `txn`. A bare file
read is not the first-call path for this inspection-only grant.

The credential above is a grant. Send an `srm_…` token instead to exercise the permanent-token path:
the hub entry mints the 60-second grant behind the request, and the response is the same.

The transport shape was verified with the official DeepSeek Harness MCP client
(`@modelcontextprotocol/client`, `StreamableHTTPClientTransport`) against this endpoint itself, with a
fake device behind it: `initialize`, `tools/list` (filtered to the grant) and `tools/call` all
succeeded, with no `Mcp-Session-Id` and with the client's post-initialize `GET` (SSE) answered `405`
and tolerated. The old console-suite canary (`the_official_mcp_client_can_connect`) retired with
the console crate in C5e; the entry's MCP tests (`device/device/src/entry/mcp/tests/`) cover the
same transport shapes against a fake device.

On 2026-10-26 the deployed endpoint was verified with the same client against a real device:
`initialize`, `tools/list` (filtered to the grant) and `tools/call host.facts` answered through the
then-console's public Access edge, with the operator's service token for the test and the grant
still the endpoint's authorization. The first public call failed at the edge and the same grant answered on
retry; see `RELEASE.md` for the tunnel caveat. The AI client's own gate is the separate `/mcp/*`
application described above.
