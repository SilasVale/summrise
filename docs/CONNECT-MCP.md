# Connecting an AI client

> **Status (2026-12-18).** The local door is current: `POST /mcp` on this machine with the device
> install token, and the local page's own bridge `POST /api/local/mcp`. The group is being rebuilt
> hostless under the approved 2026-12-18 architecture: the page reaches a target directly through
> `POST /api/group/mcp`, and an AI client calls `/mcp/all` with a fleet token that the **target**
> verifies itself — one direct hop, with no host aggregate or router. The hostless candidate is
> not released or deployed yet; the 2.2.0 canary still runs the earlier host-based group until the
> operator-run migration and cutover. **The 2.2.0 canary's remote MCP through the `vm2` hub is
> currently unreliable (2026-12-18 incident):** do not rely on it; the cutover removes the hub
> relay and the temporary canary transport workarounds. Current state and the confirmed 2.2.0
> canary boundaries are in [the status document](design/2026-12-17-local-first-status.md); the
> short path is [`QUICKSTART.md`](QUICKSTART.md).

The local-first design has no public MCP origin and no operator sign-in. A client on a Summrise
machine talks to a **localhost** endpoint on that machine, with a token that is always an AI-client
credential and never a way into the page.

## The doors at a glance

| Door | Where | Credential | Reaches | Status |
|---|---|---|---|---|
| `POST /mcp` | local device, `http://127.0.0.1:<port>/mcp` | device install token (`<data>/token`) | this machine | **current** |
| `POST /api/local/mcp` | local device, same-origin page | none (loopback + same-origin page gate) | this machine, for the page's six Machine tabs | **current** (slice 1, committed) |
| `POST /mcp/all` | local device gateway → direct mesh call to the target | fleet token (`srm_…`) only; the target verifies caller, token, epoch and scope | the machines the token's explicit list names; target chosen by the tool call's `device` argument | **hostless contract** (slice 2/3); the 2.2.0 canary uses the earlier host-backed group |
| `POST /api/group/mcp` | local page group proxy → direct mesh call to the target | none from the page (loopback + same-origin gate); the caller device signs a short-lived page caller grant | a group machine, for the page's remote tabs | **hostless contract** (slice 2/3) |
| per-device route on a host listener | — | — | — | **retired for hostless**: there is no host listener and no device-kind token; re-mint as a fleet token or use local `/mcp` |

Retired with the public console and hub entry: `mcp.saisi.online`,
`https://console.saisi.online/mcp/...`, the hub entry's per-device MCP route, operator-minted grants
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
- Page calls audit on the local device. They are recorded like an install/loopback MCP call, so
  this machine's record does not yet distinguish the page's own actions from a local install-token
  client; separating that attribution is a known follow-up (status document). A page remote call
  audits at the caller and at the target with the page-grant credential; group Activity fans out
  group-scope rows from reachable members (bounded, partial).

## Tokens and credentials

- **Install token** — local `/mcp` only. The file is the credential; no signed grant and no
  `srm_…` token is accepted at local `/mcp`.
- **Fleet token (`srm_…`)** — the group credential. Minted and revoked by a group admin in
  **Fleet → Access** (or the group panel), scoped to an **explicit, non-empty list of group
  machines**, a tool set, destructive consent and an optional expiry. The value is shown once and
  stored only as a hash; the target verifies the hash and metadata from its merged group state on
  every call, and audit names the token's record id, never the secret. There is no all-machines
  scope: an empty selection is refused, and adding a machine does not widen an existing token.
  `last_used` is not tracked per call — Access says "Not tracked — see Activity". Removing a
  machine tombstones tokens scoped to it; an admin removal or leave advances the token epoch and
  all old fleet tokens must be re-minted. The hostless group path is the approved direction; the
  2.2.0 canary has not had a fleet token minted on a real group yet.
- **Grants are internal, not operator-facing.** The old hub-entry flow — sign in with an operator
  token, `POST /grants`, carry a hex grant — retired with the public console. Hostless page calls
  use a short-lived **page caller grant** signed by the caller device for one caller→target call
  (bound to group, caller, target, epoch, nonce, and a stable page-holder id that survives grant
  renewal); it is never an AI-client credential, never opens `/mcp/all`, and is never shown to the
  operator. `/mcp/all` accepts fleet tokens only: a page grant presented there is refused.
- **Tokens are not page login.** The local page takes no token and stores no secret; AI tokens
  never grant page admin rights. Group admin is a per-device role in the group's signed state;
  promoting a member needs the target machine's local acceptance plus admin quorum, and a pairing
  code is only delivery/correlation UX.

## The group doors (hostless architecture)

The approved design keeps one stable AI-client endpoint per joined machine (`/mcp/all`) and one
page door (`POST /api/group/mcp`); every group call is a **direct caller→target hop**. There is
no fixed host, no host aggregate/router and no host-minted per-call grant. The hostless candidate
is not released yet; the 2.2.0 canary still uses the earlier host-backed group until the
operator-run migration and cutover.

### `/mcp/all` — the AI-client group door

- `POST http://127.0.0.1:<port>/mcp/all` on a machine that has joined a group, with
  `Authorization: Bearer srm_…` (a fleet token). **Fleet tokens only**: a page caller grant, an
  install token or a legacy host grant is refused here.
- The calling machine resolves the target from the tool call's `device` argument (a device id or
  a name unique among the machines the token names), makes **one mesh call directly to that
  target**, and returns the target's answer. The target verifies **caller membership**, the token
  record and hash from its own merged group state, the token epoch, the explicit machine list,
  tool scope, destructive consent and expiry, then audits the call. No intermediate device
  authorizes, aggregates, forwards or mints a grant; a broker or relay in the path only forwards
  opaque bytes.
- `device` is injected into every tool schema and is optional only when the token names exactly
  one machine; omitted with zero or several machines is `-32602` naming the candidates; a device
  outside the token's list is refused before a frame is sent, and an ambiguous name is refused,
  never guessed. `tools/list` accepts `params.capability` / `params.capabilities`; every dotted
  tool gets a stable flattened alias (`runs_exec` beside `runs.exec`); a bare `runs.exec` rides a
  one-shot transaction whose answer carries `txn`, `session` and `auto: true`; `txn_ended` and
  `session_required` refusals carry a machine-readable `next` step. A bare device id or name is
  unaffected by the capability filter and alias rewriting.
- The target never forwards to a second device. A removed machine's gateway cannot forward any
  token, even an unrevoked fleet token; a removed machine keeps its local data and local tabs. A
  machine in a partition keeps its last merged state and may still accept a stale credential
  until it syncs — revocation is eventual at a partitioned target.
- There is no public MCP origin and no per-device host route: `mcp.saisi.online` and the old
  host-private listener are retired. Device-kind tokens are retired for hostless: re-mint as a
  fleet token with an explicit machine list, or use local `/mcp`.

### `POST /api/group/mcp` — the page's remote door

- The local page's remote machine tabs call `POST /api/group/mcp` on their own device with
  `{"device_id":"<target>","request":{…JSON-RPC 2.0…}}`; no bearer, token or grant is sent by the
  page. The device resolves the target in local canonical state and sends one direct mesh call to
  that target carrying a fresh page caller grant; the target verifies caller membership, grant
  signature, group/fence/epoch, replay nonce, expiry, scope (`page` or `tools_list`), tool allow
  and destructive policy, then answers. One hop only: no aggregate, router or relay authority in
  between. A former hub or `vm2` that is a member or admin is an ordinary peer with no special
  route.
- The grant is short-lived and renewed locally for the same page-holder id, so open sessions and
  transactions survive renewal; it is never logged or replicated. `/api/group/mcp` refuses
  unsupported authority in the wrapper (`400 unsupported_authority`, `400 device_in_wrapper`) and
  never opens AI-client doors.
- Error map (the page handles each as a named state): `401 stale_epoch` (sync and retry once,
  never loop), `403 not_a_member` / `legacy_grant_refused`, `404 unknown_device` (unknown, removed
  and non-member targets collapse to the same answer), `413 payload_too_large`, `429 rate_limited`
  + `Retry-After`, `503 target_unreachable` + `Retry-After` (or `not_joined` / `not_member`), and
  `504 timeout` with the structured timeout/cancel payload. O9 session/txn refusals
  (`session_not_owned`, `txn_required`, `session_required`) arrive in the JSON-RPC error body from
  the target; the page stops polling, backs off and shows a named state.

### What is not live yet

- The hostless group node/service and direct MCP path are slice-2/slice-3 work on the release
  branch; the 2.2.0 canary's group gateway is the earlier host-backed path. Do not configure a
  client against `/mcp/all` on a 2.2.0 canary install until the hostless candidate has passed its
  slice-3 and acceptance gates and the operator-run migration has cut over. Use local `/mcp` now.
  The 2.2.0 canary's remote MCP through the `vm2` hub is currently unreliable (2026-12-18
  incident); the cutover removes that hub relay and the temporary canary transport workarounds.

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

**Group `/mcp/all` (hostless contract; not live on the 2.2.0 canary).** The `/mcp/all` contract
keeps the AI-client credential rules: a fleet token cannot begin a device-scope transaction
without a session (`session_required`), a Required tool that names no terminal session must carry
`txn`, and a bare `runs.exec` (no `session`, no `txn`) rides a one-shot session-bound transaction
opened and ended under the caller's holder, with `txn`, `session` and `auto: true` beside the
answer. A refusal carries a `next` step (`txn_ended` names `txn.begin`; `session_required` names
`terminal.create`). A caller already holding a working transaction gets `txn_already_open` as
HTTP 502 `transaction_unavailable`. The target enforces the holder rules directly; the slice-3
tests and the hostless acceptance record cover this path.

## Deadlines, cancellation and retries (hostless contract; not live on the 2.2.0 canary)

One deadline hierarchy covers a group call. The caller sends the deadline; the target returns a
result or a structured timeout/cancel before the caller's limit, never a gateway failure while a
tool keeps running:

| Class | Gateway deadline | Caller HTTP floor | Target returns by | Tool budget inside target |
|---|---|---|---|---|
| non-`tools/call` (list/read/etc.) | 30 s | 35 s | 25 s | 20 s |
| ordinary `tools/call` | 60 s | 65 s | 55 s | 50 s |
| `runs.*` (long-running) | 630 s | 640 s | 625 s | 620 s; an explicit async run may return its run id by 625 s and be retrieved later |

- **Client timeout.** The client's own HTTP timeout must sit above the class (35 s / 65 s / 640 s).
  A client left on a 60 s default cuts a long `runs.*` call; configure the 640 s floor or use an
  explicit async run. A 43 s `runs.exec` must return its result or a structured timeout/cancel,
  not a gateway 502 at 31 s.
- **Target behaviour.** The target kills the process group on its own timeout. `runs.exec`
  defaults to cancel on caller disconnect; an explicit async run may continue and be retrieved
  through its run id. Caller disconnect sends a best-effort cancel over the mesh.
- **Failure responses.** Target offline/unreachable → `503 target_unreachable` + `Retry-After`
  (local tabs unaffected); rate limit → `429 rate_limited` + `Retry-After`; timeout → `504` with
  the structured timeout/cancel payload and a trace; stale epoch → `401 stale_epoch`; unknown,
  removed or non-member target → `404 unknown_device` (anti-oracle). Every 5xx/timeout carries a
  trace and cause.
- **Session and transaction ownership (O9).** A target binds a session/transaction to a **holder**:
  caller device + stable page-holder id for page workflows, or token id + caller for AI tokens.
  Only the holder may read, attach to, write or close its session, or use its transaction;
  `terminal.list` shows owner labels. A foreign read returns `session_not_owned` (not
  `txn_required`), and the page never auto-attaches to or polls a foreign session: it stops,
  backs off with jitter and shows a named state. Moving a bearer token to another caller/gateway
  creates a new holder and loses its sessions. `txn_required`, `session_required` and `txn_ended`
  reach the page in the JSON-RPC error body and use the same stop/retry UI.
- **Refusal storms.** Target per-caller/tool refusal rate limits, bounded refusal caching and
  audit aggregation keep a poller or attacker from storming the audit log; the page backs off
  with jitter instead of retrying in a loop.

## Backend failures and retries

The caller device relays the target's JSON-RPC answer for a call that reached the target. A
target resolution or tool refusal is a JSON-RPC error at HTTP 200 where possible, so an MCP client
shows the sentence instead of a transport error; DSH 0.3.0's streamable-HTTP client, for example,
reports any non-2xx status except 401 and a 403 scope step-up as `CLIENT_HTTP_NOT_IMPLEMENTED` and
hides the body. Transport and deadline failures use the HTTP statuses listed below.

- A target resolution refusal (`unknown device`, workspace policy, ambiguity, wrong door) is a
  JSON-RPC error (`-32602` / `-32001`) with the same `message` and `data`, moved from 400/403/404
  to 200.
- A target-answered `tools/call` failure or a structured timeout/cancel result returned inside
  the target's deadline is relayed as the target's JSON-RPC answer (`isError: true` content where
  the target raises one); its text names the machine and the tool, says whether the tool could
  have run, and gives the next action. A `tools/call` parameter error or refusal is a JSON-RPC
  error as above.
- A failure that never reaches a served target — no route/target offline (`503 target_unreachable`
  + `Retry-After`, never a gateway 502 while a tool keeps running), a gateway deadline overrun
  (`504` with the O10 structured timeout/cancel payload and trace), an oversized frame (`413
  payload_too_large` before dialing), or a rate limit (`429 rate_limited` + `Retry-After`) — is
  reported at the HTTP boundary. `tools/list` and `initialize` backend failures are JSON-RPC
  errors with code `-32000` and `data {code, target, retryable, retry_after_ms}` where the target
  answers.
- `unavailable` and `bad_gateway` mean no tool ran; `unreachable` means the call was sent and the
  answer did not arrive, so the tool may or may not have run — check the machine's Activity
  before retrying a non-idempotent call.
- The caller's outbound row and the target's ingress row join by trace and keep the transport
  outcome the call path measured (`502` for a failed dial or an unusable answer, `413` for an
  oversized frame), so Activity separates a transport failure from a tool result. A refusal
  before the dial (no route, resolution denied) writes no ingress row; the caller records the
  refusal. Activity reads only group-scope rows from reachable members (bounded fan-out, partial
  when a member does not answer) and merges caller/target rows by trace; it is advisory, not a
  complete record.
- HTTP statuses remain at the transport and protocol boundaries: 401 with `WWW-Authenticate` for
  a missing, stale or unknown bearer, 403 for a non-fleet credential on `/mcp/all` or a
  non-member caller, 404 for `unknown_device`, 415/406 for content-type/accept, 400 for a
  malformed JSON-RPC envelope, 413 for a body over 8 MiB or an over-1-MiB mesh frame, 429
  `rate_limited` + `Retry-After`, 503 `target_unreachable` + `Retry-After` / `not_joined` /
  `not_member`, and 504 `timeout` with the structured payload and trace. A 503 is a transport
  answer: the request never reached the target.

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

### Whole group (hostless contract; not live on the 2.2.0 canary)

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

One endpoint reaches the machines the fleet token names; each tool call names its target in the
`device` argument unless the token names exactly one machine. The target verifies the caller,
token, epoch and scope directly. A fleet token is minted in **Fleet → Access** with an explicit,
non-empty machine list, shown once and revocable there. **Do not use this configuration on a
2.2.0 canary install:** the hostless candidate is not released yet; the 2.2.0 canary uses the
earlier host-backed group until the operator-run migration and cutover.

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
- **The hostless group path is not live on the 2.2.0 canary.** Do not expose any group listener
  publicly or point a client at `/mcp/all` on a 2.2.0 canary install until the hostless candidate
  passes its slice-3 and acceptance gates and the operator-run migration has cut over. No public
  MCP origin is promised or required; `mcp.saisi.online` is retired.
- **Group credentials are verified at the target.** A fleet token is verified by the target on
  every call (caller membership, hash, epoch, explicit machine list, tool scope, destructive
  consent, expiry); page grants are refused on `/mcp/all`; a removed machine's gateway cannot
  forward any token. A partitioned target may accept a stale credential until it merges the
  revocation or removal.
- **Creating a group requires the offline recovery anchor.** Hostless create takes a group name
  and a required 64-hex recovery-anchor public key generated and kept offline (the slice-5 anchor
  tooling and runbook); there is no in-page keygen, no create-without-anchor and no
  `/api/group/anchor/setup`. The private key never lives on a runtime machine; the runtime stores
  only the public key. Losing the anchor removes break-glass recovery while normal admin quorum
  continues; anchor compromise is root compromise, and only an anchor-signed change can rotate
  the anchor. Admin changes are co-signed proposals; a conflicting pair pauses admin changes at
  the previous fence until an anchor-signed recovery resolves it, and every admin change clears
  outstanding invite codes, which must then be reissued.
- **Body and run limits.** The MCP body cap is 8 MiB (the device's own cap); files are base64 and
  capped at 1 MiB; a plugin call is one at a time per plugin and times out after 120 s with
  `PLUGIN_TIMEOUT`; `runs.exec` may block for its own timeout, up to ten minutes. Over the mesh,
  the 1 MiB frame limit applies on the group path.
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
[`QUICKSTART.md`](QUICKSTART.md#5-make-the-first-call). For the group endpoint, the same check
runs against `/mcp/all` with a fleet token once the hostless candidate is available; the hostless
acceptance record and the group review record what must pass first.

## Legacy and retired

- **The public MCP door (`mcp.saisi.online`)** — a Cloudflare tunnel to nginx in front of the hub
  entry's `/mcp*` — is retired. The hostname/vhost remains only as transitional legacy until the
  2.2.0 canary proves; teardown follows the canary (with the `:443` default-deny guard first). Do
  not configure clients against it; see [`mcp-endpoint.md`](mcp-endpoint.md).
- **The hub-entry MCP surface** — the per-device and all-machines routes at
  `console.saisi.online`, the page's principal-credential `POST /mcp` envelope, operator-session
  `POST /grants`, `srm_…` tokens minted by the hub entry's control role, the Cloudflare Access
  application and the operator sign-in — retired with the public console and the hub entry.
  Historical detail (grant hex, operator-session curl, token sheets, Cloudflare Access) is in git
  history; do not follow it.
- **The 2.2.0 host role and its MCP router/listener** are retained only for 2.2.0 rollback and
  history; hostless group traffic never uses them. Hostless targets refuse legacy
  console/root/subkey grants, old group routes and control facts (`legacy_grant_refused`); the
  device-kind token and the per-device route are retired; old `group-client.json`, `control/` and
  `group.json` files are not authority.
- **The old Connect sheet and hub-entry token lists** are gone with that page. The current page
  exposes **MCP access** in the avatar menu (and **Fleet → Access** when joined); the local
  install token is read from its file, not minted in the page.
- No public MCP origin is promised or required: the local `/mcp` door and, once the hostless
  candidate lands and the operator-run migration cuts over, `/mcp/all` are the client path.
