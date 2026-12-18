# Connecting an AI client

> **Status (2026-12-17 ~22:00 CST).** What works is local and committed with slice 1 (`d86a90e8`):
> `POST /mcp` on this machine with the device install token, and the local page's own bridge
> `POST /api/local/mcp`. The group backend is preserved WIP on `wip/lf-snapshot-20261217` (not on
> `main`), green nowhere; the group MCP doors (`/mcp/all`, `/mcp/:device`) are **not usable** and
> must not be configured yet. Current state and the confirmed 2.2.0 canary boundaries are in
> [the status document](design/2026-12-17-local-first-status.md); the short path is
> [`QUICKSTART.md`](QUICKSTART.md).

The local-first design has no public MCP origin and no operator sign-in. A client on a Summrise
machine talks to a **localhost** endpoint on that machine, with a token that is always an AI-client
credential and never a way into the page.

## The doors at a glance

| Door | Where | Credential | Reaches | Status |
|---|---|---|---|---|
| `POST /mcp` | local device, `http://127.0.0.1:<port>/mcp` | device install token (`<data>/token`) | this machine | **current** |
| `POST /api/local/mcp` | local device, same-origin page | none (loopback + same-origin page gate) | this machine, for the page's six Machine tabs | **current** (slice 1, committed) |
| `POST /mcp/all` | local device gateway → mesh → group host MCP router | fleet token (`srm_…`) | any machine in the group; target chosen by the required `device` argument | **canary v1 target**; paused WIP on the snapshot branch, not usable |
| `POST /mcp/all`, `POST /mcp/:device` | group host private listener | fleet token / short-lived grant | the group router, for clients on the operator's private network | **deferred** for the 2.2.0 canary; private listener loopback-only |

Retired with the public console and hub entry: `mcp.saisi.online`,
`https://console.saisi.online/mcp/...`, the hub entry's `/mcp/<device-id>`, operator-minted grants
and hub-entry tokens. `mcp.saisi.online` and `console.saisi.online` remain only as transitional
legacy until the 2.2.0 canary proves; neither is part of the product. See
[Legacy and retired](#legacy-and-retired) and [`mcp-endpoint.md`](mcp-endpoint.md).

## The local door (`POST /mcp`)

`POST http://127.0.0.1:<port>/mcp` is this machine's AI-client door. It serves the device's own
MCP surface: built-in tools plus every running plugin's tools, behind the same authorization check
and the same local audit.

```http
POST http://127.0.0.1:<port>/mcp
Authorization: Bearer <the 64 hex characters in <data>/token>
Content-Type: application/json
Accept: application/json, text/event-stream
```

- **Endpoint and port.** `<port>` is the value in `<data>\device.port` (e.g. `18090` on the
  published 2.0.50 canary builds; the compiled default is `7737`). The listener is loopback-only;
  the page's **MCP access** card shows this URL, the install-token path and a copyable client
  configuration.
- **Install token.** `<data>/token` (default `C:\ProgramData\Summrise\token`), 64 hex characters,
  the same secret as the local `/api/state` door and protected to the service account and
  administrators. The device reads it at startup. Treat it as this machine's password: the page
  never prints it, and it must not go into a URL, a repository, a shell history or a screenshot.
- **Transport.** MCP `2025-06-18` over streamable HTTP; answers JSON, no SSE; no
  `Mcp-Session-Id`. Terminal sessions and work transactions are device state, separate from the
  transport. A `GET` is not an MCP transport on this door. The body cap is 8 MiB; a request without
  the install token is refused `401` before its body is read.
- **What the install token authorizes.** It is the machine owner's credential: a call bearing it
  is authorized, including destructive tools, with no grant and no per-call approval prompt. It
  does **not** waive transaction requirements: Required tools still need a working transaction
  (see [Runs and transactions](#runs-and-transactions)).
- **Tool surface.** `tools/list` is answered by the device, so it is the live list: the built-in
  tools below plus one entry per running plugin tool (`<namespace>.<tool>`). **Machine → Tools**
  shows the same catalogue with each tool's schema. `host.facts` is the simple inspection call;
  see [The built-in catalogue](#the-built-in-catalogue).

## The page bridge (`POST /api/local/mcp`)

The local page's six Machine tabs do not call `/mcp`: they call the page bridge on the same local
origin.

- `POST /api/local/mcp` takes **one raw JSON-RPC 2.0 request** — the same body an MCP client sends,
  not a `{device_id, request}` wrapper — and answers as this machine's owner.
- It needs **no token, no principal credential and no cookie**. The loopback peer and the
  same-origin browser gate are the proof: it is mounted under the browser gate, like the rest of
  the local page API.
- The same 8 MiB body cap and the same device tool handlers apply. Terminal, Screen, Files, Runs,
  Tools and Machine all read and act through this one route.
- It is **not an external client endpoint**: there is no bearer, and an MCP client cannot satisfy
  the page's same-origin gate. Use `/mcp` for AI clients.
- Page calls audit on the local device. At the pause they are recorded like an install/loopback
  MCP call, so this machine's record does not yet distinguish the page's own actions from a local
  install-token client; separating that attribution is a known follow-up (status document).

## Tokens and credentials

- **Install token** — local `/mcp` only. The file is the credential; no signed grant and no
  `srm_…` token is accepted at local `/mcp`.
- **Fleet token (`srm_…`, canary target)** — the group credential. A fleet token is intended to be
  minted and revoked by a group admin in **Fleet → Access** (or the group panel), scoped to a set
  of group machines, a non-empty tool set, destructive consent and an optional expiry. The value
  is shown once and stored only as a hash; the audit names the token's record id, never the
  secret. **Not live**: the group backend is preserved WIP on `wip/lf-snapshot-20261217`, not on
  `main`; token minting/revocation exists only there. Until it lands and is verified, there is no
  fleet token to configure.
- **Grants are no longer an operator-facing credential.** The old hub-entry flow — sign in with an
  operator token, `POST /grants`, carry a hex grant — retired with the public console. On the
  group path the host mints a short-lived per-call grant internally and a fleet token is
  exchanged for it; the client only carries the token. For page remote MCP the target is a
  host-minted short-lived grant bearer through the host's loopback `/mcp/:device` (recommended:
  a 60 s one-shot grant; to be confirmed when the group backend lands). None of this is proven at the pause.
- **Tokens are not page login.** The local page takes no token and stores no secret; AI tokens
  never grant page admin rights. Group admin is a per-device role at the group host, and admin
  pairing is local-machine pairing.

## The group doors (paused WIP; canary target)

The approved design keeps one stable AI-client endpoint per joined machine, plus an optional
private door on the group host. Neither is live at the 2026-12-17 pause.

### Local `/mcp/all` gateway

The target contract (2.2.0 canary v1; **not usable at the pause**):

- `POST http://127.0.0.1:<port>/mcp/all` on a machine that has joined a group, with
  `Authorization: Bearer srm_…` (a fleet token). One endpoint, any machine in the group: the local
  device forwards the call over its existing mesh session to the group host's MCP router.
- The host verifies the token's scope, epoch and per-call grant, resolves the target from the
  required `device` argument (a device id or a name unique among the token's machines), strips
  the argument and routes the call over the mesh to that device. The target sees a normal
  per-call grant, never the fleet token. Host and target audit the call.
- The existing `/mcp/all` contract is preserved: `device` is injected into every tool schema and
  is optional only when the token reaches exactly one machine; omitted with zero or several
  machines is `-32602` naming the candidates; a device outside the token's list is refused before
  a frame is sent, and an ambiguous name is refused, never guessed. `tools/list` accepts
  `params.capability` / `params.capabilities`; every dotted tool gets a stable flattened alias
  (`runs_exec` beside `runs.exec`); a bare `runs.exec` rides a one-shot transaction whose answer
  carries `txn`, `session` and `auto: true`; `txn_ended` and `session_required` refusals carry a
  machine-readable `next` step. A bare device id or name is unaffected by the capability filter
  and alias rewriting.
- Later, for a client on a machine without Summrise: the group host's **private** `/mcp/all` over
  the operator's private network. That host-private door is **deferred** for the 2.2.0 canary and
  the host's listener stays loopback-only.

**Why it is not usable yet:**

- The group backend (`device/device/src/group/**`, `http/group.rs`, `http/group_client.rs`,
  `mesh.rs` group frames) is preserved on `wip/lf-snapshot-20261217`, not on `main`; it was not
  compiling at the pause and no group suite is green.
- The group MCP hook is absent: `entry/mcp/group.rs` does not exist and the host is opened without
  an MCP hook, so the host answers `mcp_unavailable` for every call.
- The gateway and host contracts disagree: the gateway sends aggregate calls with no `device`
  while the host requires `params.device` before the hook, so a real gateway call fails with
  `400 invalid_request` even before the missing hook.
- The 1 MiB mesh frame limit is not yet mapped to `413 payload_too_large`, and page remote MCP
  (short-lived host-minted grant through `/mcp/:device`) is not wired or proven.

Three further must-fixes are open before the gateway can be called working: the replayable
`host_peer_id` auto-learn must stay disabled (the 2.2.0 path uses an explicit group address or an
upgrade-seeded host peer id), group MCP audit rows need caller/target/actor attribution, and
`runs.*` budgets need a deliberate v1 limit. The full list is in the status document and the
group review under `/mnt/build/lanes24/`. Do not configure `/mcp/all` in a client until the group
backend lands and is verified; use local `/mcp`.

## The built-in catalogue

The device's built-in surface is 57 tools in 14 capability groups, listed in `tools/list` order. A
running plugin adds its own `<namespace>.<tool>` entries to the same list; the table is the
built-in registry (`device/core/src/registry.rs`), and a name outside it is not a built-in.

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
also destructive: it creates a process. `system.process_kill` takes exactly one of `pid` or
`name`; neither is schema-required, and the device refuses a call naming both or neither.

The 20 exempt tools are `txn.begin`, `txn.commit`, `txn.abort`, `terminal.list`, `terminal.goal`,
`state.get`, `host.facts`, `browser.list`, `monitor.list`, `monitor.status`, `forward.list`,
`plugins.list`, `plugins.inspect`, `runs.list`, `runs.get`, `runs.status`,
`system.process_list`, `journal.get`, `journal.read` and `journal.day`. On local `/mcp` these and
`terminal.create` take no `txn` argument. On the group `/mcp/all` target contract every entry also
gains a `device` argument and a flattened alias beside its dotted name, and `txn` is an optional
schema property on the 36 Required tools.

## Runs and transactions

**Local `/mcp` (install token).** The install owner may begin a device-scope transaction directly:

```json
{"jsonrpc":"2.0","id":3,"method":"tools/call",
 "params":{"name":"txn.begin","arguments":{"purpose":"Inspect a local file."}}}
```

Then pass the returned `txn` on a Required call that names no terminal session — for example
`files.read` with `{"path":"notes.txt","txn":"<txn-id>"}` — or create a terminal first, begin with
`{"session":"<session-id>","purpose":"..."}`, and let the terminal's calls inherit its transaction.
Close the terminal while its transaction is working, then commit; on failure close it and abort.
`txn.begin` returns `txn_already_open` if the caller already holds a working transaction. Commit
declares the work done; abort declares that the attempt did not achieve its purpose. Neither
undoes side effects. Exempt reads need no transaction and take no extra `txn` argument. The
full walkthrough is in [`QUICKSTART.md`](QUICKSTART.md#5-make-the-first-call).

**Group `/mcp/all` (canary target; not live).** The preserved `/mcp/all` contract keeps the
client-credential rules: a client token or grant cannot begin a device-scope transaction without a
session (`session_required`), a Required tool that names no terminal session must carry `txn`, and
a bare `runs.exec` (no `session`, no `txn`) rides a one-shot session-bound transaction opened and
ended under the caller's grant, with `txn`, `session` and `auto: true` beside the answer. A
refusal carries a `next` step (`txn_ended` names `txn.begin`; `session_required` names
`terminal.create`). A caller already holding a working transaction gets `txn_already_open` as
HTTP 502 `transaction_unavailable`. All of this is target contract to preserve and test when the
group backend lands; it is not exercised at the pause.

## Backend failures and retries

`POST /mcp/all` answers every request-level failure at HTTP 200, so an MCP client shows the
sentence instead of a transport error. DSH 0.3.0's streamable-HTTP client, for example, reports
any non-2xx status except 401 and a 403 scope step-up as `CLIENT_HTTP_NOT_IMPLEMENTED` and hides
the body.

- A target resolution refusal (`unknown device`, workspace policy, ambiguity, wrong door) is a
  JSON-RPC error (`-32602` / `-32001`) with the same `message` and `data`, moved from 400/403/404
  to 200.
- A backend failure — the gateway could not prepare a route (`unavailable`), the mesh dial or
  answer failed (`unreachable`), the target answered an unusable shape (`bad_gateway`), or the
  request exceeds one 1 MiB frame (`payload_too_large`) — is an `isError: true` result for
  `tools/call`. Its text names the machine and the tool, says whether the tool could have run,
  and gives the next action; a `tools/call` parameter error or refusal is a JSON-RPC error as
  above. `tools/list` and `initialize` backend failures are JSON-RPC errors with code `-32000`
  and `data {code, target, retryable, retry_after_ms}`.
- `unavailable` and `bad_gateway` mean no tool ran; `unreachable` means the call was sent and the
  answer did not arrive, so the tool may or may not have run — check the machine's Activity
  before retrying a non-idempotent call.
- The target and ingress audit rows keep the transport outcome the forward path measured (`502`
  for a failed dial or an unusable answer, `413` for an oversized frame), so Activity separates a
  gateway failure from a tool result. A refusal before the dial (route unavailable, resolution
  denied) writes no ingress row; control records the denial.
- HTTP statuses remain at the transport and protocol boundaries: 401 with `WWW-Authenticate` for
  a missing or unknown bearer, 403 for a non-aggregate token on `/mcp/all`, 415/406 for
  content-type/accept, 400 for a malformed JSON-RPC envelope, 413 for a body over 8 MiB, and 503
  `host_unreachable` / `not_joined` from a node gateway before the group host has the request.
  On a node gateway, the 503 is a transport answer: the request never reached the host.

## A fixed DeepSeek Harness configuration

### This machine (current; local `/mcp`)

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

Replace `<port>` with the value in `<data>\device.port` and the bearer with the install token
from `<data>/token` (on a default Windows install, `C:\ProgramData\Summrise\token`). The header
is the password: keep it out of the repository, or have the deployment inject the literal from a
secret. The tools appear under `mcp__summrise-device__<tool>`.

### Whole group (canary target; only after the group backend lands)

```yaml
- id: mcp-summrise-group
  name: '@deepseek-ai/dsh-mcp-client'
  config:
    serverName: summrise
    transport: streamable-http
    url: http://127.0.0.1:<port>/mcp/all
    headers:
      Authorization: Bearer srm_<64 lowercase hex characters>
```

One endpoint reaches any machine in the group; each tool call names its target in the `device`
argument unless the token reaches exactly one machine. A fleet token is minted in **Fleet →
Access**, shown once and revocable there. **Do not use this configuration at the pause:** the
group backend and the `/mcp/all` gateway are paused WIP and not usable.

## Security and limits

- **Local only by default.** The page and local `/mcp` are served on this machine's loopback
  listener; the local OS account is the operator boundary. A client on another machine cannot
  reach them.
- **The install token is the local owner credential.** It authorizes this machine's tools,
  including destructive ones, with no per-call prompt. Treat `<data>/token` as the machine's
  password; the page, audit and logs never print it. A secret never belongs in a URL, a shell
  history, a repository or a screenshot.
- **The page has no secret to steal.** No operator token input, no login route, no session cookie;
  the page bridge is gated by loopback + same-origin only. AI tokens never grant page admin
  rights.
- **The group path is not live.** Do not expose any group listener publicly or configure a client
  against `/mcp/all` until the group backend lands, its must-fixes close and its acceptance runs.
  No public MCP origin is promised or required; `mcp.saisi.online` is retired.
- **Body and run limits.** The MCP body cap is 8 MiB (the device's own cap); files are base64 and
  capped at 1 MiB; a plugin call is one at a time per plugin and times out after 120 s with
  `PLUGIN_TIMEOUT`; `runs.exec` may block for its own timeout, up to ten minutes. Over the mesh,
  the 1 MiB frame limit applies (group path, pending).
- **57 built-in tools** per device: 20 exempt from the transaction gate, 1 bootstrap
  (`terminal.create`), 36 transaction-required. An older deployed device may advertise fewer.
- **Plugin tools** are ordinary tools behind the same endpoint, tool scope and audit; installing
  the plugin is the trust decision.

## A quick check

With the install token and endpoint in the shell (on the machine itself):

```bash
TOKEN="$(cat <data>/token)"    # C:\ProgramData\Summrise\token on a default Windows install
ENDPOINT='http://127.0.0.1:<port>/mcp'
```

```bash
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"curl","version":"0"}}}'
```

The result carries `"protocolVersion":"2025-06-18"` and the device's `serverInfo` and
instructions. Then list the tools and make the standalone read:

```bash
curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}'

curl -sS -X POST "$ENDPOINT" \
  -H "authorization: Bearer $TOKEN" \
  -H 'content-type: application/json' \
  -H 'accept: application/json, text/event-stream' \
  -d '{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"host.facts","arguments":{}}}'
```

A request without the bearer is `401`; the bearer is required before the body is read. A shell
call needs a transaction: follow [Runs and transactions](#runs-and-transactions) and
[`QUICKSTART.md`](QUICKSTART.md#5-make-the-first-call). For the group endpoints, the check is
pending the group backend; the status document and the group review record what must pass first.

## Legacy and retired

- **The public MCP door (`mcp.saisi.online`)** — a Cloudflare tunnel to nginx in front of the hub
  entry's `/mcp*` — is retired. The hostname/vhost remains only as transitional legacy until the
  2.2.0 canary proves; teardown follows the canary (with the `:443` default-deny guard first). Do
  not configure clients against it; see [`mcp-endpoint.md`](mcp-endpoint.md).
- **The hub-entry MCP surface** — `/mcp/<device-id>` and `/mcp/all` at `console.saisi.online`, the
  page's principal-credential `POST /mcp` envelope, operator-session `POST /grants`, `srm_…` tokens
  minted by the hub entry's control role, the Cloudflare Access application and the operator
  sign-in — retired with the public console and the hub entry. Historical detail (grant hex,
  operator-session curl, token sheets, Cloudflare Access) is in git history; do not follow it.
- **The old Connect sheet and hub-entry token lists** are gone with that page. The current page
  exposes **MCP access** in the avatar menu (and **Fleet → Access** when joined); the local
  install token is read from its file, not minted in the page.
- No public MCP origin is promised or required: the local `/mcp` door and, once the group backend
  lands, the local `/mcp/all` gateway are the client path.
