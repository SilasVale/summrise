# Architecture

The engineering map of the hub: what runs, what owns what, and where it lives. The product
statement is [PRODUCT.md](PRODUCT.md); the design record is [design/](design/) and the
decision records are [superpowers/specs/](superpowers/specs/). This page was moved out of
`README.md` so the README can stay a product front page.

## The hub

The hub is the device runtime:

- **`summrise-device`** advertises the built-in capabilities (terminal, files, browser, runs, screen,
  host, and the rest in `device/core/src/registry.rs`), executes their tools, writes the audit row and
  serves MCP over loopback and the mesh (one MCP surface, one authorization check). It also hosts
  plugins: each installed plugin is an MCP server child process, and its tools are advertised behind
  the same endpoint as `<namespace>.<tool>`, under the same token and in the same record.
- **`summrise-launch`** starts, restarts, updates and repairs the app. It is the only process that
  writes `<install>/summrise-device.exe`, so an update cannot race the process it replaces.
- **`summrise-control`** is the control role the hub entry mounts in-process: the workspace, device
  registry, token store, grants and pre-auth enrollment behind the entry's verified browser
  principal. C5e retired the separate `summrise-console` service and binary, the console channel
  and relay, and the staged console deployment; the page is the embedded static role served by the
  device entry (below). The control role does not serve the page, execute tools or own plugin
  state.
- **`summrise-helper`** is the Electron-owned Windows native child: it launches Chrome in the
  user's session and captures that session's screen, under a lease from the desktop host. The one
  visible desktop shell is Electron, **`device/desktop-electron`** (`SummriseDesktop.exe`, pinned
  Electron/Chromium, no WebView2 requirement): its tray and main window over the hub entry/local
  page, its helper host, browser sessions and embedded views. The old Rust desktop shell and
  its window-only fallback are gone.

## The page

The page has five global destinations and a workspace for the selected machine:

| Destination | What it is |
|---|---|
| **Overview** | The fleet at a glance: machine status, today's activity and access to the selected machine. |
| **Machines** | The fleet list, machine selection and **Add a machine**. |
| **Activity** | The record: every call, its sentence, its device and its result; a row opens the evidence behind it. |
| **Access** | **Endpoint** and **Clients and tokens** for connecting clients and managing their credentials. |
| **Device** | The selected machine's workspace: **Overview** · Terminal · Screen · Files · Runs · **Tools** · Memory · Machine; the **Events** journal is a section inside the workspace, not a tab. **Tools** is the whole catalogue — built-in and plugin, grouped by capability — with the plugin list as a section of the same page. |

**Connect a client** is also a quick sheet with **Endpoint** and **Clients and tokens**. It opens
from Overview, Device and the account menu. The account menu holds the page version, the hub entry
URL, the docs link, Tokens and sign out.

Behind the page, the hub entry's control role (`summrise-control`) owns one local workspace - the
tenancy unit that owns its devices and tokens. `workspace.json` persists its id and name, a principal count, explicit device
grants and an optional policy. The policy is `Open` (the single-owner default: a same-workspace
member may call every service) or `Strict` (the multi-principal default: a call needs an explicit
grant); the profile in force is an admin's explicit choice when set, else one principal is Open and
more than one is Strict, and a cross-workspace target is refused under both. The aggregate MCP door
checks the profile after resolving the target and refuses `-32001` with a `workspace_policy_denied`
audit row; the admin-only policy and grant setters write `workspace.policy` and `workspace.grant`
rows (#192).

A device's node view announces the services it offers: an optional, versioned registration of at
most 64 validated names (`node::registration`). The console channel that used to stream that
registration and key an in-memory directory by workspace and device id retired in S5 P4; the
registration remains the device's own fact, and the control role's directory is the service-name
source the entry's MCP doors resolve through. A service name resolves the aggregate MCP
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
no runtime page override: a page change ships in the next signed device release. C5e deleted the
retired console crate, which mounted none of these paths and answered every page-shaped path with
a plain 404 (C5c-3); `/installer` and `/installer/download` were its last two rows and are closed
404s at the entry now.

**The mesh is the only data plane (S5 P4).** The console relay and the device→console channel it
served are gone: there is no outbound channel and no staged cutover.
A node-to-node call travels a mesh route (the caller dials the callee with a signed `RouteGrant
v1`; the route says *where*, and the callee still makes the one authorization decision and writes
the one audit row), and a device serves on the mesh when `--mesh-broker` is configured.
`SUMMRISE_P6_CUTOVER`, `ROUTE_ISSUER_AVAILABLE` and the `/health` `features.cutover` /
`features.data_plane` members were deleted with the cutover: there is no dual path and rollback is
the previous signed release. The retired console's `/health` and `/installer*` routes are gone with
its crate (C5e); the hub entry's `/health` is the one that reports the entry's aggregate facts, and
`/installer*` has no replacement hub read path until M5/R1.

**Journal events (`/events`) are entry-local (S3b).** Each device's
`summrise-bus` journal is the only authority for its rows; no separate service, console relay (retired
in S5 P4) or shared upstream feed sits on the path. The hub entry's `GET /events` (cookie-gated, one verify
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
`finished`, `fleet` and `token` are no longer emitted by the entry; the old console page-host
`/events` glue is gone (C5c-3) and the old console's route table went with its crate (C5e). The
fleet seam (`entry/events/fleet.rs`) reads the hub control role's
registered devices + presence source (`control.presence()`) and mints routes through
`route_for_browser`; S4b's tri-state read presence maps `Online` to a follow and `Unknown` to a
real dial attempt (never a fabricated online row), and `Offline` to no dial. The hub entry
attaches self presence, so its own row is online and every remote row stays offline; until the
remote presence source and service directory are attached to the hub runtime (S4b/S5), the
production hub entry's event fleet is self-only — never a fabricated online device.

**Fleet reads are hub-entry reads (S4b).** The hub entry owns the hub's audit index
(`<hub data>/audit.db`, one `summrise-record` of 8 MiB, retention pruned in the same transaction,
no import from the retired console store). One `AuditLog` handle is the single writer: M3b's
`ControlAudit` rows, entry-auth rows and S4's `mcp`/`denied` rows through `McpAuditSink`; the
four `/audit*` routes and `/fleet`'s `today` (`FleetDay`) read it in-process, and none of them
writes a row. `/journal/read`, `/journal/day` and `/audit/join` are single-target reads over the
one internal unary mesh route (`journal.read`/`journal.day`/`journal.get`): the frame carries a
one-tool child grant, one-shot route and the additive `read` sibling, is admitted by
`remote::admit_mesh`, and runs `capabilities::journal::call` directly at the target under one
allow/deny audit pair — no MCP dispatch, no journal rows, no payload body in a row. The hub writes
one `entry_route` ingress row per remote attempt; its own device is read in-process with zero
rows or pair. Device resolution is ownership-only and malformed/unknown/foreign ids
answer one identical 404; read presence is tri-state (`Online`/`Offline`/`Unknown`, production
`Unknown` until a presence source is wired, so the dial decides). `/denials` is retired at the hub
entry (unknown-route 404, no store read). The old console's eight J rows retired in T4b and its
crate in C5e: the hub entry is the only J origin. No page source or bundle changes.

**The console service is retired (C5e).** There is no `summrise-console` binary, service, staging
unit, deploy script or route table; the page and the control role are served by the hub entry. A
2.0.x console host is an M6/deploy migration concern, not a second runtime in this release: legacy
console files, units and scripts under `scripts/deploy/**` and `deploy/**` are outside C5e and
follow the M6 runbook.

**The broker hop is pinned over TLS, and only that hop changed.** In phase 2b a mesh client pins
the broker's Ed25519 key over TLS 1.3 (`https://` with `#pin=`, or a configured `BrokerTrust`);
there is no CA, hostname check or expiry, so the certificate is only an envelope for the key the
client already trusts. The pin authenticates the broker only: the QUIC peer pin and the
relay-splice pin are unchanged, and the relay and the STUN reflector stay untrusted/public. It
does not authenticate clients, hide metadata from the broker host, or rate-limit `/lookup`.

## Control roles (A2)

The control role plays the architecture design's A2 roles - directory, token minting and relay
([2026-12-07-console-device-architecture-design.md](superpowers/specs/2026-12-07-console-device-architecture-design.md)
§8 A2) - inside `summrise-control`, which the hub entry mounts in-process; the page host is the
device entry's, not a control role's (C5c-3). C5e deleted the separate console process: there is no
`Console` value, console router or console audit record; the roles are state ownership inside one
entry process and one audit record. Line numbers drift as the file grows, so this section cites
symbols, not lines (r48 audit m2).

| Role | What it answers | State it owns | Persisted |
|---|---|---|---|
| Directory | Which devices serve a service name, inside one workspace | The names a device registers, bounded 64 per device and 4096 total; the console channel that streamed them retired in S5 P4 | No |
| Token minting | Permanent API tokens: create, rotate, revoke; the grant they exchange for | `tokens.json` (hashes only), the Ed25519 grant key, the workspace policy and grants | Yes |
| Relay | Retired with the console channel (S5 P4): the relay no longer exists; the mesh is the transport | — | No |

- **Directory.** The console channel registry that used to feed the service directory from the
  device status frame retired in S5 P4, together with the console relay and the `resolve_service`
  library seam. The entry's MCP doors resolve through the control role's directory, and the
  device's registration (`node::registration`) remains the device's own claim of what it offers.
  The device registry (`device/control/src/store/devices.rs`, persisted `devices.json`) is identity
  and outlives a restart.
- **Token minting.** `device/control/src/store/tokens/` owns the store: `Token`, `hash_token`, and
  `Tokens` with `create`, `rotate`, `revoke`, `find_by_hash` and `mark_used`
  (`device/control/src/token/mod.rs` checks a presented token and exchanges it for a grant). The
  routes are in `device/control/src/serve/routes.rs` (`tokens.list`, `tokens.create`,
  `tokens.rotate`, `tokens.revoke`); grants are signed by `sign` / `sign_for_device`
  (`device/control/src/mint/grants/`). The grant key is the control root key
  (`device/control/src/config.rs`: root anchor `control.root_public_key_file`, else the build pin,
  minting through its epoch subkey), and the MCP door verifies it
  (`summrise_control::mint::grants::verify_configured`).
- **Relay (retired, S5 P4).** `ChannelRegistry` and the device channel route left with the console
  channel stack: the mesh is the only data plane and `/devices/:id/channel` is a plain 404 at the
  hub entry. S5 P2/P3 retired the Ops workspace, the console's MCP doors, the terminal stream and
  the live tool catalogue; T4b retired the audit/journal read exchange that rode the channel;
  C5c-5 retired the console `/auth` exchange boundary and its browser session; C5e deleted the
  console crate and its remaining routes (`/health`, `/installer`, `/installer/download`). The
  remaining bearer reader is the entry's `device/device/src/entry/mcp/credentials.rs`
  (`bearer_value`), and the token check is the control role's; there is no console transaction book
  (`TxnBook` left with T4b).

**Coupling points.** The entry's `Inner` holds every role's state, and one router table registers
every role's routes, so the roles are separated by state ownership rather than by process. The
directory is presence-gated by the control role's self-presence seam (S5 P4 retired the console's
channel registry and its 150 s presence window). The page host is not a control role: the static
page crate (`summrise-console-page`) is mounted by the device entry, which owns `/events` and
`/next`. The control role keeps no browser session either: a browser signs in at the hub entry,
whose own `entry-sessions.json` is the only browser-session file; a legacy `<data>/sessions.json` is
never read or written at runtime (the legacy reader in `migration.rs` only names it for
snapshot/rollback).

**Page host moved out (C5c-3).** The console's page glue — the mount of the page router, its reads
and the `/events` gate — is deleted with the console page; the entry serves the page and the static
role carries no reads, no directory stamp and no secret. C5e then deleted the console crate itself:
there is no console service, route table or process; the directory and token minting live in
`summrise-control`, mounted by the hub entry. The relay was retired in S5 P4: the mesh is the only
stateful hop, and the service-directory boundary (A3/A4) is now free to move.

## The MCP interface

The hub entry carries one MCP endpoint per device (`/mcp/<device-id>`), the page's `POST /mcp`
door, and one aggregate endpoint (`/mcp/all`) for a token spanning several; S5 P3 retired the
console's own `/mcp*` rows and C5e deleted its crate, so these are the entry's doors.
`docs/mcp-endpoint.md` covers the public door and `docs/CONNECT-MCP.md` is the client's long form.
Both routes speak MCP `2025-06-18` over streamable HTTP, answer JSON, and forward each call to the
device's own MCP server. Around that forwarding the entry shapes the interface:

- The aggregate route injects the `device` argument into every tool schema and marks it optional
  only when the token reaches exactly one registered machine; an omitted value defaults to that
  machine, and zero or several refuse with `-32602` naming the candidates (#173).
- `tools/list` on either route may be trimmed with `params.capability` / `params.capabilities`
  (a tool's group is its name before the first dot). The control role answers the filter before the
  grant allow-list, and an unknown group is a `-32602` naming the advertised groups (#182).
- The aggregate list advertises a stable flattened alias beside each dotted tool name
  (`runs_exec` beside `runs.exec`). A call naming the alias is rewritten only when the credential
  does not permit the name exactly and exactly one permitted tool flattens to it; the device
  accepts the alias too, and the audit keeps the real name (#177).
- A client's bare `runs.exec` (no `session`, no `txn`) rides a one-shot session-bound transaction
  the control role opens and ends under the caller's grant; the answer carries `txn`, `session` and
  `auto: true` (#176).
- A refusal carries `next` (`error.data.next`, or `structuredContent.next` for a tool-level
  error) naming the next call: `txn_ended` names `txn.begin`, and `session_required` names
  `terminal.create` (#175).

## Repository layout

```
device/
  core/              pure decisions: the state document, grants, sessions, the registry, the plugin manifest
  protocol/          the wire types shared by the device, control role and plugin host
  record/            the record: one SQLite database per process, a row per event, one sequence
  bus/               the record's change feed: envelopes, sequence, replay-then-live subscription
  launch/            the supervisor and the only writer of the app binary
  device/            the app: capabilities, local HTTP/MCP, the hub entry (mounting the control role in-process), the mesh transport, the plugin host
  control/           the control role the hub entry mounts: workspace, devices, tokens, grants, pre-auth enrollment
  console-page/      the embedded static page role: the built page and its brand assets (the entry serves it)
  console-logic/     the page's decisions, in Rust (crate name kept)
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

## Release shape (2.1.0)

The final release is **8 roles / 22 assets**: `launch`, `device`, `helper`, `desktop`, `hub`,
`broker`, `relay` and `setup` each ship as an artifact plus a `.sidecar.json` (16 role leaves), and
the six fixed documents are `release-<v>-<ch>.json` + sidecar, `inventory.json` + sidecar,
`SHA256SUMS` and `READY`. Windows roles are `summrise-launch|device|helper-<v>-<ch>.exe`,
`SummriseSetup-<v>-<ch>.exe` and `SummriseDesktop-<v>-<ch>.zip`; the Linux roles are extensionless
`summrise-hub|broker|relay-<v>-<ch>-linux-x86_64`, built natively by the `linux-artifacts` CI job.
`SummriseSetup` still bundles the desktop payload and helper. There is no console or shell role
asset. The `release` crate owns the role model, the signed document and the one update decision;
helper revision-9 and copy-2 CLI stage/sign the bundle, and the deploy gate accepts 8/22 plus the
D3 6/18 fallback and D16 7/20 shapes. See [RELEASE.md](RELEASE.md) and
[RELEASE-FINALIZE.md](RELEASE-FINALIZE.md).

## The page's URLs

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

## The entry's HTTP surface

The console route table retired with the console crate (C5e): there is no `summrise-console`
service, `/health` or `/installer*` surface, and the old console route map is deleted.
The hub entry's own surface is the route matrix in `device/device/src/entry/routes/matrix.rs`:
**55 rows over 54 method+path pairs** — 41 entry pairs plus 13 control rows plus the one
entry-local addition — after S5 P2/P3 retired the Ops rows, the console MCP doors, the terminal
stream, `/activity/shot` and `/fleet/:id/tools`, T4b retired the eight J rows (`/audit*`,
`/journal*`, `/denials`), C5c-5 retired the four browser session rows (`/auth`, `/session`,
`/logout`, `/join`), S5 P4 retired the device channel (`/devices/:id/channel`, now a plain 404),
and C5e removed the two installer rows. `/installer` and `/installer/download` are closed 404s
(`entry_route_unknown`) at the hub entry until M5/R1 adds a replacement hub read path. The matrix
is the contract; `docs/OPERATIONS.md` is the operator map. The page and its brand assets are the
entry's, not a console route: the device entry is their origin (see above).

## The C1 principal assertion

The workspace root key signs short-lived, portable principal assertions and a device verifies them
offline: a call can name a principal without the device trusting a console process for the decision.
Since C5b M3b the assertion mint and its key live in the control role (`summrise-control`), mounted
in-process by the hub entry; there is no `POST /principal/assertion` console route (the console crate
retired in C5e). S5 P4 retired the console channel that
forwarded the credential and the `SUMMRISE_C1_ASSERTIONS` / `SUMMRISE_C1_VERIFY` flags: a device
verifies the credential frame member unconditionally on every door, and the token and grant paths
are untouched. The control role keeps no browser session
(C5c-5): `/auth`, `/session`, `/logout` and `/join` are closed 404s at the entry, the entry owns
browser sign-in, and the control role reads no cookie or operator token.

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

Presence and revocation answer one question: what may the hub entry or a device still believe about
a peer it cannot see? S5 P4 retired the console's channel registry and its 150 s presence window.
The hub entry's control state attaches self presence (`summrise_control::serve::SelfPresence`): the
hub's own registered row is online for `/fleet` and `/health`, and every other device gets the
closed default (offline, no services, version, host or tools). Remote presence — rendezvous
freshness plus mesh session path state, per the final spec — is the remaining follow-up: `/fleet`
remote rows stay offline until it is, and `features.presence_view` stays 0 (it is the C4-6
applied-epoch/delivery-ledger pair, not the fleet online flag). Mesh registration and broker lookups
are *candidate liveness* - they answer "can a dial reach this peer", never "is this machine
present" - and they write no audit row and add no second online answer to the page. `GET
/fleet/:id/mesh` is the registration read; `GET /fleet` is presence.

**Broker health is liveness, and the endpoint view says only that.** The broker's `GET /health`
answers `{v, service, status}` - it names the service and nothing about its table: no peer id, no
registration count. The entry's `GET /mesh` keeps the legacy `broker` and adds
`brokers: [{url, reachable}]`, one address-and-boolean per configured endpoint, and
`GET /fleet/:id/mesh` asks every broker: `reachable` is true when any holds a fresh registration,
a broker that does not answer is named per endpoint (`broker_unreachable`/`broker_timeout`), and a
stale registration is still only candidate liveness - never presence.

The retired console's `/health` is gone (C5e). The hub entry's `/health` is unauthenticated by
design and aggregate-only: `status`, `version`, `role`, `scope` and the aggregate control facts
(`control_pending`, `control_stuck`, `features.presence_view`), never a workspace, device, service
or principal name. The operator-scoped `/fleet` carries the per-device epoch view (`epoch`,
`epoch_confirmed_at_ms`).

| Bound | Value | Meaning |
|---|---|---|
| Epoch gate | 60 s (`CONTROL_GATE`; retried every 10 s, `CONTROL_RETRY_INTERVAL`) | Every epoch bump is queued for each device of the workspace and re-sent until the device acknowledges the epoch it applied. A fact still unapplied after the gate is counted stuck, never silently dropped. S5 P4 retired the console channel's delivery obligation and `SUMMRISE_C4_CONTROL_ACK`; control delivery over the mesh is the C4/C5 follow-up. |
| Epoch credential age | 10 min (`MAX_EPOCH_CREDENTIAL_AGE_MS`) plus 5 min clock skew (`CLOCK_SKEW_MS`, `device/core/src/grant.rs`) | An epoch-bearing grant or assertion may not outlive the revocation window. The control role refuses to sign one longer and clamps an assertion's TTL to it; a device refuses one whose remaining life or age proves it older, with the fieldless code `credential_age`. An epoch-0 credential keeps the legacy ceiling: it carries no revocation claim. |

A refusal names nothing either. `stale_epoch` (the credential's epoch is below the device's pin),
`epoch_unconfirmed` (equal to it, but no signed fact confirmed the pin after an offline bump) and
`credential_age` are closed codes; the denial audit row carries the code as its `detail` and no
principal id, workspace or epoch number. Control frames are not calls: they write no journal or
audit row. The device-side halves of the age and unconfirmed rules are behind
`SUMMRISE_C4_MAX_AGE=1` and `SUMMRISE_C4_EPOCH_CONFIRM=1`.

**The C4 flags.** Two device flags bound what an epoch-bearing credential may claim, and both
default off. `SUMMRISE_C4_MAX_AGE=1` holds every epoch-bearing grant and assertion this device
admits to the control role's one maximum age plus the clock skew (`MAX_EPOCH_CREDENTIAL_AGE_MS` +
`CLOCK_SKEW_MS`, `summrise-core::grant`), checked at the grant doors and the assertion and entry
doors (`device/device/src/remote.rs`, `principal.rs`). A legacy
epoch-0 grant makes no revocation claim to outlive, so it is never age-checked.
`SUMMRISE_C4_EPOCH_CONFIRM=1` refuses an equal-epoch credential while the device's pin has not
been confirmed by a signed fact. With either flag unset, admission is byte-for-byte unchanged.
The console's `SUMMRISE_C4_CONTROL_ACK` flag retired with the console channel (S5 P4) and its crate
(C5e); the device's status epoch member remains additive and ignored.

**Peer revocation is a control-plane fact, never a mesh authority.** `PeerRevocations v1`
(`device/protocol/src/revocations.rs`) is a full, signed snapshot of revoked peer ids with its own
monotonic `revocation_epoch` - separate from the workspace grant epoch, so revoking one peer does
not invalidate every unrelated grant. The control grant key signs it; a device re-verifies the
signature and its pinned workspace on every load, persists it atomically at
`<data>/peer-revocations.json`, and replaces it only on a strictly higher epoch. A frame is a
control-only member: it writes no audit or journal row, and a frame with two control members (or a
control member beside a call) is dropped whole. Enforcement is one condition inside existing
passes, never a second authorization function: a revoked peer is closed at channel entry and
dropped at relay-note intake before a serve slot, `remote::admit` refuses it as `revoked_peer`
(one audit pair, `authorize` never reached), an outbound dial records one ingress row with
`refused: revoked_peer` and opens nothing, and the router issues no `RouteGrant` to a revoked
target (the caller sees the existing `Unknown` collapse, the control role writes one denial row with
detail `revoked_peer`). Brokers and relays never enforce it: they hold no trust root. The device
rollback is `SUMMRISE_C2_REVOCATIONS=0` (frames ignored, file retained): inside that window an
unreadable pin opens, while a pin that verifies on load still refuses exactly its list; with no
key to verify with, no list is ever installed, so the same window reads open even over a healthy
file and must not be read as enforcement. The flag
is read on every call, so switching it takes a restart, and dropping it restores enforcement from
the retained file with no residue. Revocations issued inside the window are dropped unpersisted
and take effect only after the flag is removed, the device restarts and a snapshot is re-offered.
Fail-closed holds whenever a pin file is on disk: a boot that cannot verify it — no pinned key or no
workspace pin — marks it unreadable at startup and refuses every peer until a verified load clears
the mark; S5 P4 moved that verified load from the retired console attach path into the router's
service construction (`arm_revocation_pin_from_disk`), where the build root pin and boot pin are
both present; only a build that has never pinned, with no file on disk, keeps the
unpinned fail-open semantics. Deleting `peer-revocations.json` while running clears nothing in
memory; the last-resort recovery is stop, delete, restart. The flag reaches only the device side's
gates: the retired console's own snapshot was a separate store with no such env, and that crate is
gone (C5e). The stale offline window is C4's bounded credential age, not this snapshot.

## Looking at the page without a running hub

The screenshot harness serves the built file from loopback, answers the JSON routes with fixtures,
and captures the destinations and the Device workspace in light and dark:

```bash
cd device/console-page/web
node scripts/screenshot.mjs r13
```

The gallery is `/tmp/console-react-shot/r13/index.html`.

## The mesh data plane (P5)

The device mesh (`device/mesh`) is the transport to the MCP surface now that the console channel
and relay retired (S5 P4): a peer reaches a device over QUIC (direct) or the TCP relay, and the
callee verifies the frame exactly as any other door does. The dial and the route binding are
unconditional (`SUMMRISE_P5_DIAL`/`SUMMRISE_P5_MESH` retired); a device serves on the mesh only when
`--mesh-broker` is configured.

**Presence has one source.** The retired console's workspace-keyed directory and live device
channels are gone (S5 P4/C5e). The hub entry's control state attaches self presence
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
registration count. The entry's `GET /mesh` keeps the legacy `broker` and adds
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
| terminal stream | 64 live streams, 20 s parked read |

A slow reader applies backpressure; a full queue is a typed `Busy`, never unbounded growth. The
caller dial and the callee-side route binding are unconditional since S5 P4 retired the
`SUMMRISE_P5_DIAL`/`SUMMRISE_P5_MESH` flags; rollback is the previous signed release.

## Where things are

- [ENVIRONMENT.md](ENVIRONMENT.md) — every environment variable the product reads: where, its default, its allowed values, what it turns on, its safety class and its rollback, plus what needs a restart.
- [PROTOCOL-REFERENCE.md](PROTOCOL-REFERENCE.md) — the versioned wire shapes the control role, the device and the plugin host share, one section per shape with its field table, compatibility rule, canonical message and error taxonomy.
- `docs/RELEASE.md` — how a release is published, deployed and verified against the world.
- `docs/superpowers/specs/` — the designs and decisions, including the ones that were reversed.
- `device/console-page/web/` — the React page and its screenshot harness; the built `dist/index.html` is
  committed and embedded in the device binary (the console binary retired in C5e).
- `device/device/src/panel.rs` — the device's panel vocabulary and standalone action pages; the rendered page retired in panel-retirement S4, and the local surface is the React page at `/`.
- `docs/OPERATIONS.md` — build, test, install, update and onboarding commands.

## The mesh trust root (C2)

C2 adds broker and relay redundancy without adding a trust root. The one root for control-signed
facts stays the grant key (its build pin keeps the `SUMMRISE_CONSOLE_GRANT_KEY` name), and
everything the mesh pins is a service or peer pin that authenticates a connection, never an
authorization input.

**The grant key is pinned in the device at build time; its seed stays with the hub entry.**
`summrise-device` embeds the grant *public* key as `CONSOLE_GRANT_KEY_HEX`, taken from
`SUMMRISE_CONSOLE_GRANT_KEY` at compile time (`device/device/src/build_pin.rs`, moved there from
the retired `console.rs` by S5 P4); a build that pins only the all-zero placeholder accepts no
control frame, because `parse_console_key` refuses the placeholder by name. The matching root
anchor and signing key live only with the hub entry's control role: the root-signed epoch subkey
seed and certificate (`control.subkey.key_file`, `control.subkey.certificate_file`) chain to
`control.root_public_key_file` or the build pin (`device/control/src/config.rs`), and a key file
another account can read is refused. There is no runtime reload on the device side: rotating this
key means rebuilding devices with a new `SUMMRISE_CONSOLE_GRANT_KEY` — a new trust-root ceremony,
not a configuration change.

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
verify against the pinned grant key above.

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
peer-revocation fact is the control-signed `PeerRevocations v1` snapshot (C2-5, above), which
the device verifies, persists and enforces; brokers and relays hold none of it. A second
revocation hook is the signed release list (`Revocations` in
`device/release/src/revocations.rs`), verified against the separately pinned release key
(`RELEASE_PUBKEY_HEX` from `SUMMRISE_RELEASE_PUBKEY` in `device/device/src/update.rs`): a withdrawn
release artifact is refused before staging. A peer identity rotates the same way its pin does — a
new Ed25519 key is a new peer id, with the seed kept in the device's owner-only identity file
(`device/device/src/identity.rs`) — while broker pins rotate inside the two-key limit
`BrokerTrust` allows (the current key and the next one, trusted before it is presented).

**C2 does not make the control plane highly available.** The grant key above is a single
`SigningKey` loaded from the control role's key files by the hub entry, and C2 replicates neither
that key nor the signer. Broker and relay redundancy removes those components as single points of
failure; signer availability remains operator failover, and the key stays on one signing host.
