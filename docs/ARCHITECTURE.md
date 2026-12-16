# Architecture

The engineering map of the hub: what runs, what owns what, and where it lives. The product
statement is [PRODUCT.md](PRODUCT.md); the design record is [design/](design/) and the
decision records are [superpowers/specs/](superpowers/specs/). This page was moved out of
`README.md` so the README can stay a product front page.

## The hub

The hub is the device runtime:

- **`summrise-device`** advertises the built-in capabilities (terminal, files, browser, runs, screen,
  host, and the rest in `device/core/src/registry.rs`), executes their tools, writes the audit row and
  serves MCP over loopback and the console channel with one authorization check. It also hosts
  plugins: each installed plugin is an MCP server child process, and its tools are advertised behind
  the same endpoint as `<namespace>.<tool>`, under the same token and in the same record.
- **`summrise-launch`** starts, restarts, updates and repairs the app. It is the only process that
  writes `<install>/summrise-device.exe`, so an update cannot race the process it replaces.
- **`summrise-console`** is the remaining console service: the device channel, the staged
  installer and (until C5e retires it) the legacy stores. It keeps no browser session: a browser
  signs in at the hub entry, and the console believes only the entry principal the entry
  dispatched in-process. It does not serve the page, execute tools or own plugin state.
- **`summrise-helper`** is the Electron-owned Windows native child: it launches Chrome in the
  user's session and captures that session's screen, under a lease from the desktop host. The one
  visible desktop shell is Electron, **`device/desktop-electron`** (`SummriseDesktop.exe`, pinned
  Electron/Chromium, no WebView2 requirement): its tray and main window over the hub entry/local
  page, its helper host, browser sessions and embedded views. The old Rust desktop shell and
  its window-only fallback are gone.

## The console

The console has four global destinations and a workspace for the selected machine:

| Destination | What it is |
|---|---|
| **Overview** | The fleet at a glance: machine status, today's activity and access to the selected machine. |
| **Machines** | The fleet list, machine selection and **Add a machine**. |
| **Activity** | The record: every call, its sentence, its device and its result; a row opens the evidence behind it. |
| **Access** | **Endpoint** and **Clients and tokens** for connecting clients and managing their credentials. |
| **Device** | The selected machine's workspace: **Overview** · Terminal · Screen · Files · Runs · **Tools** · Memory · Machine; the **Events** journal is a section inside the workspace, not a tab. **Tools** is the whole catalogue — built-in and plugin, grouped by capability — with the plugin list as a section of the same page. |

**Connect a client** is also a quick sheet with **Endpoint** and **Clients and tokens**. It opens
from Overview, Device and the account menu. The account menu holds the console version, the console
URL, the docs link, Tokens and sign out.

Behind the page, the console owns one local workspace - the tenancy unit that owns its devices and
tokens. `workspace.json` persists its id and name, a principal count, explicit device
grants and an optional policy. The policy is `Open` (the single-owner default: a same-workspace
member may call every service) or `Strict` (the multi-principal default: a call needs an explicit
grant); the profile in force is an admin's explicit choice when set, else one principal is Open and
more than one is Strict, and a cross-workspace target is refused under both. The aggregate MCP door
checks the profile after resolving the target and refuses `-32001` with a `workspace_policy_denied`
audit row; the admin-only policy and grant setters write `workspace.policy` and `workspace.grant`
rows (#192).

A device announces the services it offers on its channel: its status frame carries an optional,
versioned registration of at most 64 validated names. The console keeps them in an in-memory
directory keyed by workspace and device id, bounded to 64 names per device and 4096 in total, and
drops a row once the channel is no longer online - a registration is the device's whole claim, so a
reconnect that offers less keeps nothing old (#185, #189). A service name resolves the aggregate MCP
`device` argument inside one workspace only: exact device id first, then a unique device name, then
a unique service; several machines offering the name are refused as ambiguous rather than guessed,
and the token's allow-list narrows the matches first (#190). The fleet list and the page's device
picker draw the same names under each machine (#191).

**The device entry is the page's origin.** `summrise-console-page` is the embedded static role: the
committed `dist/index.html` and the brand mark (plus its 16/32 px faces) are compiled in with
`include_str!`/`include_bytes!`, and `static_router` serves them at `/`, `/app`, `/favicon.ico` and
`/assets/icon*.png`. The hub entry serves that page at its public origin and every local entry at
its loopback address; the entry owns `/events` (gated on an entry assertion) and `/next` (the
login-code route: `summrise-device --login-link <entry-origin> --data <hub-data>` mints the
two-minute code under the hub control directory, and the hub control role spends it and mints the
entry assertion through the in-process identity). There is no page
directory, no signed page-subkey/manifest chain and
no runtime page override: a page change ships in the next signed device release. The console
mounts none of these paths and answers every page-shaped path with a plain 404 (C5c-3).

**The data-plane cutover is staged.** A node-to-node call can travel the console relay (the
console forwards every frame) or a mesh route (the caller dials the callee with a signed
`RouteGrant v1`; the route says *where*, and the callee still makes the one authorization
decision and writes the one audit row). `SUMMRISE_P6_CUTOVER` names the stage: `legacy` (the
rollback, and the default), `shadow` (the relay answers, a route is observed beside it) or
`cutover` (a route when one can be issued, the relay otherwise, so one call always falls back).
`GET /health` reports both the stage (`features.cutover`) and the plane a call actually takes
(`features.data_plane`). Until the P5 mesh data plane ships there is no route issuer, so every
call stays on the relay: the flag is staged, never a silent switch, and `legacy` is the rollback.

**Journal events (`/events`) are entry-local and console-free (S3b).** Each device's
`summrise-bus` journal is the only authority for its rows; no console process, console relay or
shared upstream feed sits on the path. The hub entry's `GET /events` (cookie-gated, one verify
per open) follows the hub's own journal in-process and, for every other workspace device the
control presence seam lists online, one `events.follow` stream over the mesh: the node's
`events.follow` internal route (`Kind::Req` open, `Kind::Stream` chunks carrying `hello` +
optional `reset` + verbatim journal `row` + `heartbeat`) is admitted by the target under
`journal.read` with the entry's portable principal credential (assertion from the browser cookie,
proof bound to `mcp:<device>` and `GET /events {"cursor":N}`). One `journal.read` allow begin/end
pair spans a follow; a refused open is one denied pair. The entry's merged stream is per viewer
and per cursor: the page's preserved wire (`snapshot` with no id, `device`, `reset`, `lagged`) with
a composite per-device `id: ev1.<base64url(map)>` (legacy `device:<d>:<seq>` tolerated, `?from=`
dropped). The entry writes one `entry_route` ingress row per remote dial attempt (`route:
events.follow`) and never a decision or a target audit pair. The local entry mounts the same
engine self-only behind the local gate (no cookie, no sign-in, no dials). `activity`, `started`,
`finished`, `fleet` and `token` are no longer emitted by the entry; the console page-host
`/events` glue that used to gate them is already gone (C5c-3), and the console's remaining relay
rows retire with S5/M2. The fleet seam (`entry/events/fleet.rs`) reads the hub control role's
registered devices + presence source (`control.presence()`) and mints routes through
`route_for_browser`; S4b's tri-state read presence maps `Online` to a follow and `Unknown` to a
real dial attempt (never a fabricated online row), and `Offline` to no dial. The hub entry
attaches self presence, so its own row is online and every remote row stays offline; until the
remote presence source and service directory are attached to the hub runtime (S4b/S5), the
production hub entry's event fleet is self-only — never a fabricated online device and never a
console fallback.

**Fleet reads are hub-entry reads (S4b).** The hub entry owns the hub's audit index
(`<hub data>/audit.db`, one `summrise-record` of 8 MiB, retention pruned in the same transaction,
no import from the console's old store). One `AuditLog` handle is the single writer: M3b's
`ControlAudit` rows, entry-auth rows and S4's `mcp`/`denied` rows through `McpAuditSink`; the
four `/audit*` routes and `/fleet`'s `today` (`FleetDay`) read it in-process, and none of them
writes a row. `/journal/read`, `/journal/day` and `/audit/join` are single-target reads over the
one internal unary mesh route (`journal.read`/`journal.day`/`journal.get`): the frame carries a
one-tool child grant, one-shot route and the additive `read` sibling, is admitted by
`remote::admit_mesh`, and runs `capabilities::journal::call` directly at the target under one
allow/deny audit pair — no MCP dispatch, no journal rows, no payload body in a row. The hub writes
one `entry_route` ingress row per remote attempt; its own device is read in-process with zero
rows or pair. Device resolution is ownership-only console parity and malformed/unknown/foreign ids
answer one identical 404; read presence is tri-state (`Online`/`Offline`/`Unknown`, production
`Unknown` until a presence source is wired, so the dial decides). `/denials` is retired at the hub
entry (unknown-route 404, no store read). The console's own eight J rows were retired in T4b: the
hub entry is the only J origin, and the console mounts no J route. No page source or bundle
changes.

**The console process location is staged too (P6-D2).** The live console this release is the
Windows task `SummriseConsole` on DESKTOP-9VH92BJ. A Linux staging instance
(`summrise-console-staging.service`) can run beside it on the always-on host, on a spare loopback
port and a separate data directory, so a passive mirror can compare page, `/health` and the MCP
door without serving a call. The flip to a Linux default is a separate operator-gated step after
the mirror soak; the Windows console stays the fallback until then.

**The broker hop is pinned over TLS, and only that hop changed.** In phase 2b a mesh client pins
the broker's Ed25519 key over TLS 1.3 (`https://` with `#pin=`, or a configured `BrokerTrust`);
there is no CA, hostname check or expiry, so the certificate is only an envelope for the key the
client already trusts. The pin authenticates the broker only: the QUIC peer pin and the
relay-splice pin are unchanged, and the relay and the STUN reflector stay untrusted/public. It
does not authenticate clients, hide metadata from the broker host, or rate-limit `/lookup`.

## Console roles (A2)

The console process plays three roles - directory, token minting and relay (the architecture
design, [2026-12-07-console-device-architecture-design.md](superpowers/specs/2026-12-07-console-device-architecture-design.md)
§8 A2); the page host is the device entry's, not the console's (C5c-3). They share one process, one
`Console` value and one `router()` (both in `device/console/src/http.rs`) and one audit record; the
boundary below is who owns which state, not yet a process boundary. Line numbers drift as the file
grows, so this section cites symbols, not lines (r48 audit m2).

| Role | What it answers | State it owns | Persisted |
|---|---|---|---|
| Directory | Which devices serve a service name, inside one workspace | The names each live channel registered, bounded 64 per device and 4096 total (`directory.rs`) | No |
| Token minting | Permanent API tokens: create, rotate, revoke; the grant they exchange for | `tokens.json` (hashes only), the Ed25519 grant key, the workspace policy and grants | Yes |
| Relay | MCP calls, terminal and frame streams to devices over their outbound channel | Device sockets and presence, in-flight calls, streams, transactions, frame feeds. The only stateful hop. | No |

- **Directory.** `device/console/src/directory.rs` is the in-memory map keyed by
  `(workspace, device)`, with `register`/`replace`/`remove`/`resolve`/`list`/`holders`. The
  relay's channel registry (`device/console/src/channels.rs`) feeds it from the device
  status frame, clears a device's row on close, and reads it through `services` and
  `route_service`; the console's `resolve_service` library seam (kept for the P4 router role; no
  route mounts it) is the consumer, and the entry's MCP doors resolve through the control role's
  directory. A
  registration exists only while the channel is online: presence is the evidence the name is still
  served. The device registry (`devices.rs`, persisted `devices.json`) is identity and outlives a
  restart; the directory is a claim that expires with the socket.
- **Token minting.** `device/console/src/tokens.rs` owns the store: `Token`, the mint `issue`,
  `hash_token`, and `Tokens` with `create`, `rotate`, `revoke`, `find_by_hash` and `mark_used`.
  The routes are in `device/console/src/http.rs` (`list_tokens`, `create_token`, `rotate_token`,
  `revoke_token`); a presented token is exchanged for a grant there (`live_token`,
  `token_scope`), and signed by `grants::sign` (`device/console/src/grants/`). The grant key is
  the console's (`Console::grant_key`), and the MCP door verifies it (`grants::verify_configured`).
- **Relay.** `device/console/src/channels.rs` (`ChannelRegistry`) holds the live sockets,
  in-flight calls, streams and the directory; the device channel route is `device_channel` in
  `device/console/src/http/registration.rs`. S5 P2/P3 retired the Ops workspace, the console's
  MCP doors, the terminal stream and the live tool catalogue; T4b retired the audit/journal read
  exchange that rode the channel; C5c-5 retired the console `/auth` exchange boundary and its
  browser session. After T4b/C5c-5 the channel has no remaining console wire consumer: it leaves
  with C5d's channel stack. The remaining bearer readers are `device/console/src/mcp.rs`
  (`bearer_value` for the denial log's credential fingerprint) and the channel's device-token
  check in `http/identity.rs`; the console keeps no transaction book (`TxnBook` left with T4b).

**Coupling points.** One `Inner` (in `device/console/src/http.rs`) holds every role's state, and one router table
registers every role's routes, so the roles are separated by state ownership rather than by
process. The directory's rows are a field of the relay's `ChannelRegistry` (`channels.rs`)
and expire on the relay's presence check, so the directory cannot be read without the relay.
The page host is not a console role: the static page crate (`summrise-console-page`) is mounted by
the device entry, which owns `/events` and `/next`. The console keeps no browser session either: a
browser signs in at the hub entry, whose own `entry-sessions.json` is the only browser-session
file; a legacy `<data>/sessions.json` is never read or written at runtime (the legacy reader in
`migration.rs` only names it for snapshot/rollback).

**Page host moved out (C5c-3).** The console's page glue — the mount of the page router, its reads
and the `/events` gate — is deleted with the console page; the entry serves the page and the static
role carries no reads, no directory stamp and no secret. The directory and token minting are not
split yet: the directory is presence-gated by the relay, and the minting route depends on the
relay and on the device registry, so a move now would either duplicate those facts or reach into
the relay - the service-directory step (A3/A4) is when that boundary is worth cutting. The relay
stays whole by design: it is the only stateful hop.

## The MCP interface

The hub entry carries one MCP endpoint per device (`/mcp/<device-id>`), the page's `POST /mcp`
door, and one aggregate endpoint (`/mcp/all`) for a token spanning several; S5 P3 retired the
console's own `/mcp*` rows, so these are the entry's doors, not the console's.
`docs/mcp-endpoint.md` covers the public door and `docs/CONNECT-MCP.md` is the client's long form.
Both routes speak MCP `2025-06-18` over streamable HTTP, answer JSON, and forward each call to the
device's own MCP server. Around that forwarding the entry shapes the interface:

- The aggregate route injects the `device` argument into every tool schema and marks it optional
  only when the token reaches exactly one registered machine; an omitted value defaults to that
  machine, and zero or several refuse with `-32602` naming the candidates (#173).
- `tools/list` on either route may be trimmed with `params.capability` / `params.capabilities`
  (a tool's group is its name before the first dot). The console answers the filter before the
  grant allow-list, and an unknown group is a `-32602` naming the advertised groups (#182).
- The aggregate list advertises a stable flattened alias beside each dotted tool name
  (`runs_exec` beside `runs.exec`). A call naming the alias is rewritten only when the credential
  does not permit the name exactly and exactly one permitted tool flattens to it; the device
  accepts the alias too, and the audit keeps the real name (#177).
- A client's bare `runs.exec` (no `session`, no `txn`) rides a one-shot session-bound transaction
  the console opens and ends under the caller's grant; the answer carries `txn`, `session` and
  `auto: true` (#176).
- A refusal carries `next` (`error.data.next`, or `structuredContent.next` for a tool-level
  error) naming the next call: `txn_ended` names `txn.begin`, and `session_required` names
  `terminal.create` (#175).

## Repository layout

```
device/
  core/              pure decisions: the state document, grants, sessions, the registry, the plugin manifest
  protocol/          the wire types shared by the device, console and plugin host
  record/            the record: one SQLite database per process, a row per event, one sequence
  bus/               the record's change feed: envelopes, sequence, replay-then-live subscription
  launch/            the supervisor and the only writer of the app binary
  device/            the app: capabilities, local HTTP/MCP, the console channel, the plugin host
  console/           the remaining console service: the device channel, the installer, legacy stores; no page, no browser session
  console-page/      the embedded static page role: the built page and its brand assets (the entry serves it)
  console-logic/     the console page's decisions, in Rust
  mesh/              the device-to-device mesh: pinned QUIC identities, frames, a signed rendezvous
  release/           the signed release document, channels, revocation lists, the signer
  plugin-host/       one MCP child per plugin, one lifecycle and one log
  plugin-sdk/        Rust client for the per-plugin capability broker
  kiln/              Summrise-owned remote compile orchestration
  helper/            the Electron-owned native child (summrise-helper.exe): Chrome launch, screen capture
  desktop-electron/  the Electron desktop shell: tray, hub/local main window, helper host, browser sessions
  summrise-shell-policy/  boot/menu/session/control/tray policy, committed wasm consumed by the Electron tree
  summrise-url-policy/    URL/origin/certificate policy, committed wasm consumed by the Electron tree
  ui/                the design tokens both surfaces render through
  winsec/            the DACL the device's files live under on Windows
  winsys/            the Windows calls safe crates cannot make
  activity-contract/ versioned activity schemas and fixtures (data, not a crate)
  run-limits/        the run-limit contract data
  installer/         the Windows installer (NSIS)
examples/
  plugins/hello/     the reference plugin: an MCP server in one PowerShell file
  plugins/kiln/      an optional example that compiles plugins
landing/             the public page, English and Chinese, checked by landing/check.mjs
```

## The console's URLs

The destination is the fragment. A reload keeps it, and the selected machine is stored separately:

```
#home                      #machines                  #activity
#access                    #device/terminal           #device/screen
#device/files              #device/runs               #device/tools
#device/tools/<tool>       #device/machine            #run/<device-id>/<run-id>
```

`#home` remains the address for **Overview**. The previous shell's fragments keep working as aliases:
`#terminal`, `#screen`, `#files`, `#runs`, `#system` and `#audit` open the matching section or
destination; `#devices` opens Overview. `#capabilities`, `#capabilities/<tool>` and `#plugins` open
**Device → Tools** when a machine is selected, or Overview when none is selected. There is one
navigation; the old names are bookmarks, not a second rail.

`#device/overview` and `#device/memory` are retired tab names and stay readable as bookmarks: the
first lands on **Device → Machine**, the second on **Device → Tools** (the memory section is
`#tools-memory`). The strip draws the six destinations, and the writer never emits a retired name,
so the address bar settles on the real destination after one navigation.

## Console HTTP routes

The console serves one HTTP surface from its control role in
`device/console/src/http/console.rs`: **4 method+path pairs over 4 paths** — `/health`,
`/devices/:id/channel`, `/installer` and `/installer/download` — after S5 P2/P3 retired the Ops
rows, the console MCP doors, the terminal stream, `/activity/shot` and `/fleet/:id/tools`, T4b
retired the eight J rows (`/audit*`, `/journal*`, `/denials`) and C5c-5 retired the four browser
session rows (`/auth`, `/session`, `/logout`, `/join`). The complete table — each row's auth class,
purpose and response shape,
grouped by area, plus every public route and its justification — is
[CONSOLE-ROUTES.md](CONSOLE-ROUTES.md). The router is the contract; that page is the map, kept in
step with it. The page and its brand assets are not console routes: the device entry is their
origin (see above).

## The C1 principal assertion

The workspace root key signs short-lived, portable principal assertions and a device verifies them
offline: a call can name a principal without the device trusting the console for the decision.
Since C5b M3b the assertion mint and its key live in the control role (`summrise-control`), mounted
in-process by the hub entry; the console no longer serves `POST /principal/assertion`, and
[CONSOLE-ROUTES.md](CONSOLE-ROUTES.md) carries no mint row. The console keeps only the forwarding
side of the credential on its MCP frame path (`SUMMRISE_C1_ASSERTIONS=1`), and a device reads the
credential frame member with `SUMMRISE_C1_VERIFY=1`; with either flag off the legacy path is
unchanged, and the token and grant paths are untouched. The console keeps no browser session
(C5c-5): `/auth`, `/session`, `/logout` and `/join` are closed 404s here, the entry owns browser
sign-in, and the console reads no cookie or operator token.

The page's own assertion mint (`POST /principal/assertion`, in the control role) derives
destructive consent from the verified browser session role: an operator or admin session's
assertion carries `allow_destructive: true` so the page's own terminal and workspace tools reach
the target's tool gate, while a member session's assertion keeps `false`. The entry's `/auth`
cookie assertion and every issued token and grant keep their own `allow_destructive` values; the
mint reads no destructive flag from the request.

| Hop | What moves | Proving tests |
|---|---|---|
| **forward** | The console carries the credential in one bounded header on both outbound frame senders, and never as a second local authority. | `a_principal_credential_is_forwarded_on_the_standard_mcp_frame`, `a_principal_request_carries_the_credential_and_no_grant_or_token`, `a_principal_follow_carries_the_credential_too`, `a_principal_header_is_read_whole_and_bound_to_its_holder`, `two_credential_values_are_refused_not_ranked`, `a_malformed_or_doubled_authority_is_refused_before_any_frame` |
| **verify** | The device checks the root signature, the holder proof, the pin and the claims offline; each refusal is a distinct fieldless code. | `a_root_signed_assertion_with_a_holder_proof_is_admitted`, `an_assertion_signed_by_another_key_is_refused`, `a_tampered_claim_breaks_the_signature`, `a_proof_for_another_assertion_is_refused`, `a_proof_signed_by_another_holder_key_is_refused`, `a_grant_signature_does_not_verify_as_an_assertion`, `every_refusal_has_a_distinct_code_and_no_id` |
| **audit pair** | One admitted call is one `authorize` pass, one journal pair (`call.started`/`call.finished`) and one audit pair (`begin`/`end`) at the callee; no credential or principal id is written. | `an_assertion_frame_is_one_policy_pass_and_one_call_record`, `a_principal_credential_is_not_a_second_local_authorize`, `the_principal_credential_is_never_written_to_the_audit_or_the_denial_log` |

## Presence and bounded credential age

Presence and revocation answer one question: what may the console or a device still believe about a
peer it cannot see? Three numbers bound it, and each is a constant in the code rather than a
policy:

| Bound | Value | Meaning |
|---|---|---|
| Presence window | 150 s (`PRESENCE_WINDOW`, `device/console/src/channels.rs`) | A device is online only while a frame arrives on its live channel inside the window. An open socket is not presence: a channel silent past the window is offline, its service-directory rows are dropped at read time, and it routes no call. |
| Epoch gate | 60 s (`CONTROL_GATE`; retried every 10 s, `CONTROL_RETRY_INTERVAL`) | Every epoch bump is queued for each device of the workspace and re-sent until the device acknowledges the epoch it applied. A fact still unapplied after the gate is counted stuck, never silently dropped. |
| Epoch credential age | 10 min (`MAX_EPOCH_CREDENTIAL_AGE_MS`) plus 5 min clock skew (`CLOCK_SKEW_MS`, `device/core/src/grant.rs`) | An epoch-bearing grant or assertion may not outlive the revocation window. The console refuses to sign one longer and clamps an assertion's TTL to it; a device refuses one whose remaining life or age proves it older, with the fieldless code `credential_age`. An epoch-0 credential keeps the legacy ceiling: it carries no revocation claim. |

Presence is one fact per (workspace, device), held by the process that owns the device's
WebSocket - the relay's `ChannelRegistry`. `online_for(workspace, device)` and
`presence_view(workspace)` in `device/console/src/channels.rs` are the only reads. A workspace
that does not own the channel gets the unknown device's answer - `online: false`, no services, no
error - so a foreign id is never an existence oracle. The view is bounded (`MAX_PRESENCE_ROWS` =
1024 rows; a larger fleet sets `truncated`), and `/fleet`/`/fleet/:id` serialise from it rather
than from a second walk of the channel map. The service directory stays derived: a registration
exists only while the channel is online.

`/health` is unauthenticated by design, so it is aggregate-only: counts, the presence window
(`presence_window_ms`), the epoch credential-age bound (`max_epoch_credential_age_ms`) and the
control ledger's totals (`control_pending`, `control_stuck`) - never a workspace, device, service
or principal name. The operator-scoped `/fleet` carries the per-device view: the epoch a device
reported applying (`epoch`), when that pin was confirmed (`epoch_confirmed_at_ms`, omitted when the
console never saw one) and whether a fact is still owed (`control_pending`).

A refusal names nothing either. `stale_epoch` (the credential's epoch is below the device's pin),
`epoch_unconfirmed` (equal to it, but no signed fact confirmed the pin after an offline bump) and
`credential_age` are closed codes; the denial audit row carries the code as its `detail` and no
principal id, workspace or epoch number. Control frames are not calls: they write no journal or
audit row. The device-side halves of the age and unconfirmed rules are behind
`SUMMRISE_C4_MAX_AGE=1` and `SUMMRISE_C4_EPOCH_CONFIRM=1`; `SUMMRISE_C4_CONTROL_ACK=0` is the
console's documented rollback to one best-effort control write.

**The C4 flags.** Two device flags bound what an epoch-bearing credential may claim, and both
default off. `SUMMRISE_C4_MAX_AGE=1` holds every epoch-bearing grant and assertion this device
admits to the console's one maximum age plus the clock skew (`MAX_EPOCH_CREDENTIAL_AGE_MS` +
`CLOCK_SKEW_MS`, `summrise-core::grant`), checked at the grant doors and the assertion and entry
doors (`device/device/src/remote.rs`, `principal.rs`). A legacy
epoch-0 grant makes no revocation claim to outlive, so it is never age-checked.
`SUMMRISE_C4_EPOCH_CONFIRM=1` refuses an equal-epoch credential while the device's pin has not
been confirmed by a signed fact. With either flag unset, admission is byte-for-byte unchanged.

The console's one C4 flag points the other way: `SUMMRISE_C4_CONTROL_ACK` is **on by default**,
because the epoch-delivery obligation (write the signed control frame, retry it every
`CONTROL_RETRY_INTERVAL`, stop once the device's status frame reports the epoch applied) is what
C4-4 promises. `SUMMRISE_C4_CONTROL_ACK=0` is the rollback: no retry, each fact written once as
before, while the device's status epoch member stays additive and ignored. The owed/applied
ledger is bounded by registration, not by process lifetime: a channel that closes or a device
that is revoked drops its entries (`device/console/src/channels.rs`).

**Peer revocation is a control-plane fact, never a mesh authority.** `PeerRevocations v1`
(`device/protocol/src/revocations.rs`) is a full, signed snapshot of revoked peer ids with its own
monotonic `revocation_epoch` - separate from the workspace grant epoch, so revoking one peer does
not invalidate every unrelated grant. The console grant key signs it; a device re-verifies the
signature and its pinned workspace on every load, persists it atomically at
`<data>/peer-revocations.json`, and replaces it only on a strictly higher epoch. A frame is a
control-only member: it writes no audit or journal row, and a frame with two control members (or a
control member beside a call) is dropped whole. Enforcement is one condition inside existing
passes, never a second authorization function: a revoked peer is closed at channel entry and
dropped at relay-note intake before a serve slot, `remote::admit` refuses it as `revoked_peer`
(one audit pair, `authorize` never reached), an outbound dial records one ingress row with
`refused: revoked_peer` and opens nothing, and the router issues no `RouteGrant` to a revoked
target (the caller sees the existing `Unknown` collapse, the console writes one denial row with
detail `revoked_peer`). Brokers and relays never enforce it: they hold no trust root. The device
rollback is `SUMMRISE_C2_REVOCATIONS=0` (frames ignored, file retained): inside that window an
unreadable pin opens, while a pin that verifies on load still refuses exactly its list; with no
key to verify with, no list is ever installed, so the same window reads open even over a healthy
file and must not be read as enforcement. The flag
is read on every call, so switching it takes a restart, and dropping it restores enforcement from
the retained file with no residue. Revocations issued inside the window are dropped unpersisted
and take effect only after the flag is removed, the device restarts and a snapshot is re-offered.
Fail-closed holds whenever a pin file is on disk: a boot that cannot verify it — no pinned key, no
workspace pin, or no console link — marks it unreadable at startup and refuses every peer until a
verified load clears the mark; only a build that has never pinned, with no file on disk, keeps the
unpinned fail-open semantics. Deleting `peer-revocations.json` while running clears nothing in
memory; the last-resort recovery is stop, delete, restart. The flag reaches only the device side's
gates: the console's own snapshot is a separate store with no such env, so its router, aggregate,
peer and register refusals are unaffected. The stale offline window is C4's bounded credential
age, not this snapshot.

## Looking at the page without a live console

The screenshot harness serves the built file from loopback, answers the JSON routes with fixtures,
and captures the destinations and the Device workspace in light and dark:

```bash
cd device/console-page/web
node scripts/screenshot.mjs r13
```

The gallery is `/tmp/console-react-shot/r13/index.html`.

## The mesh data plane (P5)

The device mesh (`device/mesh`) is a second transport to the same MCP surface: a peer reaches a
device over QUIC (direct) or the TCP relay, and the callee verifies the frame exactly as the console
channel does. The console relay stays live until P6; a mesh call is additive, and a device serves on
the mesh only when `--mesh-broker` is configured.

**Presence has one source.** The console's workspace-keyed directory and live device channels are
retired. The hub entry's control state attaches self presence
(`summrise_control::serve::SelfPresence`): the hub's own registered row is online for `/fleet` and
`/health`, and every other device gets the closed default (offline, no services, version, host or
tools). Remote presence — rendezvous freshness plus mesh session path state, per the final spec —
is the remaining follow-up: `/fleet` remote rows stay offline until it is, and
`features.presence_view` stays 0 (it is the C4-6 applied-epoch/delivery-ledger pair, not the fleet
online flag). Mesh registration and broker lookups are *candidate liveness* - they answer "can a
dial reach this peer", never "is this machine present" - and they write no audit row and add no
second online answer to the page. `GET /fleet/:id/mesh` is the registration read; `GET /fleet` is
presence.

**Broker health is liveness, and the endpoint view says only that.** The broker's `GET /health`
answers `{v, service, status}` - it names the service and nothing about its table: no peer id, no
registration count. The console's `GET /mesh` keeps the legacy `broker` and adds
`brokers: [{url, reachable}]`, one address-and-boolean per configured endpoint, and
`GET /fleet/:id/mesh` asks every broker: `reachable` is true when any holds a fresh registration,
a broker that does not answer is named per endpoint (`broker_unreachable`/`broker_timeout`), and a
stale registration is still only candidate liveness - never presence.

**A route is a routing fact, not an authorization.** `RouteGrant v1` names the caller, the target,
the service, an epoch floor, an expiry and at most eight signed candidates. The caller checks it and
writes one ingress row; the callee checks the binding inside its one `remote::admit` pass, then runs
one `authorize` and one journal/audit begin-end pair. A route never substitutes for a grant or
token: a call with a route and no grant is refused as `NoGrant`, exactly as today.

**The budgets are mirrored, never relaxed:**

| Layer | Bound |
|---|---|
| mesh frame | 1 MiB (`MAX_FRAME_BYTES`), refused from the length prefix before the body is read |
| mesh sessions | 64 served sessions; broker 64 KiB/row, 4096 rows, 32 requests/target, 4096 queued |
| relay | bounded duplex, TLS inside the splice, ciphertext only, pair cap and pair timeout: `Busy`, not a queue |
| console channel | 64 queued frames, 32 in flight per device, 5 s send, 30 s reply, 2 s reconnect wait |
| terminal stream | 64 live streams, 20 s parked read |

A slow reader applies backpressure; a full queue is a typed `Busy`, never unbounded growth. The
caller side is gated by `SUMMRISE_P5_DIAL=1`; the callee-side flag (`SUMMRISE_P5_MESH`) and the
route-binding fixtures are P5-3's slice (`r48-p5-callee-single-pass`), so this section describes the
contract, not a deployed enablement.

## Where things are

- [ENVIRONMENT.md](ENVIRONMENT.md) — every environment variable the product reads: where, its default, its allowed values, what it turns on, its safety class and its rollback, plus what needs a restart.
- [PROTOCOL-REFERENCE.md](PROTOCOL-REFERENCE.md) — the versioned wire shapes the console, the device and the plugin host share, one section per shape with its field table, compatibility rule, canonical message and error taxonomy.
- `docs/RELEASE.md` — how a release is published, deployed and verified against the world.
- `docs/superpowers/specs/` — the designs and decisions, including the ones that were reversed.
- `device/console-page/web/` — the React page and its screenshot harness; the built `dist/index.html` is
  committed and embedded in the device and console binaries (the console role remains until C5e).
- `device/device/src/panel.rs` — the device's panel vocabulary and standalone action pages; the rendered page retired in panel-retirement S4, and the local surface is the React page at `/`.
- `docs/OPERATIONS.md` — build, test, install, update and onboarding commands.

## The mesh trust root (C2)

C2 adds broker and relay redundancy without adding a trust root. The one root for console-signed
facts stays the console grant key, and everything the mesh pins is a service or peer pin that
authenticates a connection, never an authorization input.

**The grant key is pinned in the device at build time; its seed never leaves the console.**
`summrise-device` embeds the grant *public* key as `CONSOLE_GRANT_KEY_HEX`, taken from
`SUMMRISE_CONSOLE_GRANT_KEY` at compile time (`device/device/src/console.rs`); a build that pins
only the all-zero placeholder accepts no console frame, because `parse_console_key` refuses the
placeholder by name. The matching seed lives only with the console, read once at startup from the
required `--grant-key-file` by `load_grant_key` (`device/console/src/config.rs`), which refuses a
grant-key file another account can read. There is no runtime reload on the device side: rotating
this key means rebuilding devices with a new `SUMMRISE_CONSOLE_GRANT_KEY` — a new trust-root
ceremony, not a configuration change.

**A broker pin is a service pin, stored with its endpoint.** Each broker endpoint may carry its
Ed25519 pin as a `#pin=<64 lowercase hex>` fragment (`BrokerEndpoint` in
`device/mesh/src/rendezvous.rs`), and the client trusts the listed keys through `BrokerTrust`,
checked against the certificate's SPKI. The pin authenticates the broker endpoint for the
rendezvous hop; it never authorizes a peer, a grant or a revocation. The broker's own identity is
a hex-seed file minted only by an explicit `mint_identity` (`device/mesh/src/broker_tls.rs`),
created owner-only (0600) and never replaced in place — a second mint over a published identity is
refused, so a broker rotation mints a new identity and endpoint pin and drains the old endpoint
from configuration.

**Brokers are independent caches, not replicas.** The broker table is an in-memory, metadata-only
map (`device/mesh/src/broker.rs`): it stores signed registrations and connect notes and never a
frame or tool call. A peer publishes its registration at every configured broker and reads union
the answers (`device/mesh/src/session.rs`); there is no quorum, no broker-to-broker replication
and no shared broker secret. A peer can meet another only at a broker both can reach. One lying
broker can therefore deny service or leak metadata, but it cannot impersonate a peer — peers pin
each other's public keys (`peer_key_matches` in `device/mesh/src/endpoint.rs`), and there is no
CA: the public key is the peer's name (`device/mesh/src/keys.rs`). Nor can it forge a grant: grants
verify against the pinned console key above.

**The relay adds availability, not trust.** The relay is a splicer, not a party
(`device/mesh/src/relay.rs`): it pairs two clients by session id and copies opaque,
length-prefixed bodies without inspecting them. Relay choice can travel in the signed session id
(the `<32 hex>@<SocketAddr>` form parsed in `device/mesh/src/session.rs`, with the relay set from
`parse_relay_list` in `device/mesh/src/rendezvous.rs`), and the pinned TLS inside the splice runs
peer to peer (`RelayTlsSession::for_peer` in `device/mesh/src/relay_tls.rs`). A redundant relay
gives a pair another meeting place; it grants the relay no identity and no authority.

**Brokers and relays hold no trust root and enforce no revocation.** Neither broker nor relay code
carries the grant key or makes an authorization decision, so neither can enforce a peer
revocation; this record claims no peer-revocation snapshot on their behalf. The enforcing
peer-revocation fact is the console-signed `PeerRevocations v1` snapshot (C2-5, above), which
the device verifies, persists and enforces; brokers and relays hold none of it. A second
revocation hook is the signed release list (`Revocations` in
`device/release/src/revocations.rs`), verified against the separately pinned release key
(`RELEASE_PUBKEY_HEX` from `SUMMRISE_RELEASE_PUBKEY` in `device/device/src/update.rs`): a withdrawn
release artifact is refused before staging. A peer identity rotates the same way its pin does — a
new Ed25519 key is a new peer id, with the seed kept in the device's owner-only identity file
(`device/device/src/identity.rs`) — while broker pins rotate inside the two-key limit
`BrokerTrust` allows (the current key and the next one, trusted before it is presented).

**C2 does not make the control plane highly available.** The grant key above is a single
`SigningKey` loaded from one file by one console process, and C2 replicates neither that key nor
the signer. Broker and relay redundancy removes those components as single points of failure; signer
availability remains P6-D2 plus operator failover, and the key stays on one signing host.
