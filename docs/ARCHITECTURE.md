# Architecture

The current engineering map: what runs, what owns what, and where it lives. It describes the
local-first page, the approved hostless group architecture (2026-12-18) and the 2.2.0 host role
retained only for rollback/history.

- Product statement and design rules: [`PRODUCT.md`](PRODUCT.md)
- Approved architecture: [`design/2026-12-18-hostless-group-architecture.md`](design/2026-12-18-hostless-group-architecture.md)
- Local page shape and product rules: [`design/2026-12-17-local-first-group-architecture.md`](design/2026-12-17-local-first-group-architecture.md) (fixed-host parts superseded)
- What is landed, retired, broken or next: [`design/2026-12-17-local-first-status.md`](design/2026-12-17-local-first-status.md)
- Build, test, install and operate: [`OPERATIONS.md`](OPERATIONS.md)
- Client configuration: [`CONNECT-MCP.md`](CONNECT-MCP.md) and [`mcp-endpoint.md`](mcp-endpoint.md)
- Documentation index and the current-versus-record split: [`README.md`](README.md)

The pre-2026-12-17 hub-entry architecture (public console origin, operator sign-in, the
`summrise-control` entry mounted on a public origin, the five-destination page) is retired. Its
detail is historical (git history); [Legacy and retired](#legacy-and-retired) names what it was.

## What runs

| Piece | Binary / tree | Owns |
|---|---|---|
| Device runtime | `summrise-device` (`device/device`) | the capabilities and their tools, the local HTTP surface, the local page, `/mcp` and `/api/local/mcp`, the mesh transport, plugins, local audit; when this machine belongs to a group, the hostless group node (fenced state, sync, direct peer calls, group-scope audit) |
| Supervisor / updater | `summrise-launch` (`device/launch`) | starting, restarting, updating and repairing the app; the only writer of `<install>/summrise-device.exe` and the baseline generations |
| Hostless group | fenced state core `device/device/src/group/fence/**` plus node `group/hostless/**` inside the device runtime | each member's signed group state (fence chain + operations), anti-entropy/sync, invites/join, admin co-sign/recovery, direct peer MCP; no host service, port or address |
| 2.2.0 host role (rollback only) | the same device binary with `"role": "hub"` in `<data>/role.json`, plus the mesh broker/relay binaries | the retained 2.2.0 control store and MCP router; loopback/private listeners only; no operator page; never consulted as hostless authority |
| Mesh broker / relay | `summrise-broker`, `summrise-relay` (`device/mesh`) | rendezvous and relay for the data plane; transport only, no trust root |
| Desktop shell | `SummriseDesktop.exe` (`device/desktop-electron`) | the local-page window, native Windows titlebar, tray, helper host, browser sessions |
| Native helper | `summrise-helper.exe` (`device/helper`) | the Electron-owned child: Chrome launch and screen capture |
| Local page | `device/console-page/web` (React 19), embedded by `summrise-console-page` | the operator UI: Machine's six tabs and Fleet when joined |
| Plugins | `device/plugin-host`, `device/plugin-sdk` | one MCP child process per plugin; its tools appear behind the device's own MCP surface |

The one-writer rules still hold: only the serving `device` app writes the state document; only
`launch` writes the app binary. `device/` is a Cargo workspace; its members and their write sets
are mapped in [`device/README.md`](../device/README.md).

## The local page

The page is always this machine's own page, served by the local device at
`http://127.0.0.1:<device-port>/`. The Electron main window loads only that origin; there is no
hub origin to prefer. That page is the whole operator UI:

- **No auth gate.** No login route (`/next`, `/auth`, `/logout`), no operator token entry, no
  operator session cookie, no `console.saisi.online` load. The loopback listener and the
  same-origin gate are the local proof; the local OS account is the operator boundary.
- **One rail, one page.** **Machine** with six tabs — Terminal, Screen, Files, Runs, Tools and
  Machine — always works, with no group and no network. **Fleet** with Overview, Machines, Activity
  and Access appears only while this machine belongs to a group, with a group chip, a rail footer
  and a group panel.
- **Onboarding** is one card with three choices: `Use this machine only`, `Create a group`,
  `Join a group`. The exact labels and layout live in `device/console-page/web/src/local/` and
  `local.css`; do not restate widths here.
- **Routes** are fragments under `#machine/<machine>/<tab>` and `#fleet/<page>`, with the last
  valid route remembered per machine and legacy fragments mapped onto the current ones. Fleet
  routes are never mounted when not joined.
- **States:** onboarding, local-only, in sync, out of sync / waiting for peers (cached canonical
  facts plus Sync now / Retry; local tabs keep working), peer unreachable, pending admin change,
  admin conflict / deadlock (recovery needed), recovery needed, removed (local-only, local data
  kept), migration/pilot, empty fleet, invite code, token reveal, error banners with one Retry,
  and no unbounded loading.

**How the page talks to the runtime:**

| Call | From the page | Notes |
|---|---|---|
| `POST /api/local/mcp` | the six Machine tabs | raw JSON-RPC 2.0, loopback + same-origin gate, no token; one channel for this machine's tools |
| local panel reads (`/api/panel*`, `/journal/read`, …) | Machine tabs, Files, Runs | the local snapshot and local read routes; no operator token |
| `/api/group/*` | Fleet pages, group panel, group chip, onboarding | local device's group surface over local canonical state + direct peer calls; `POST /api/group/mcp` carries the page's remote machine calls (direct caller→target, page caller grant only); never a host proxy |
| `POST /mcp` | an AI client on this machine | install token from `<data>/token`; not the page's door |
| `POST /mcp/all` | an AI client on this machine when joined | fleet token only; direct target call; never the page's door |
| `/events` | the page's live feed | self-only SSE on the loopback listener |

**Where it stands (2026-12-18).** The local-first page is landed and committed as slice 1
(`d86a90e8`): `src/local/` plus `localApi.ts` / `localDoor.ts` / `localRoutes.ts`; the O9 and O8
fixes landed (`a04959be`, `f6f8b769`). Slice 4 is implementing the hostless group read model,
states, onboarding/create/join/invite/admin/recovery UI, Fleet pages and copy across
`src/local/**`, `localApi.ts` and `landing/`. The hostless group backend is slice-2/slice-3 work
on the release branch; the 2.2.0 canary still runs the earlier host-backed group until the
operator-run migration and cutover. `dist/index.html` is rebuilt once by the Lead after the page
lanes merge (the committed bundle's sha256 is recorded with the slice-4 build). The local-origin
real-browser gate (`scripts/gate-local.mjs`, wired as `npm run gate:local` in `package.json` and
into CI's `console-web` job) currently covers the slice-2 fixture legs; slice 4 replaces the
host-shaped legs with hostless ones, and the real joined-group hostless browser run is a
slice-4/canary gate. The real-process `group_e2e` covers the group path; the hostless acceptance
record (slice 5) supersedes the host-shaped rows. The old `gate:browser` / `gate:device` /
`gate:destructive` / `gate:flow` / `gate:motion` scripts and the old five-surface screenshot
tooling were removed in the 2026-12-17 cleanup (git history only); they targeted the retired
sign-in or the pre-local-first page and are not current proof. CI's `console-web` job runs the
typecheck, jsdom suite, freshness check and `gate:local`. The legacy hub-entry page and old-mode
tests are still in the tree; retiring them and the `check-no-console` allowlist is a follow-up.
Remaining follow-ups are listed in the status document.

## The device runtime

`summrise-device` is the long-lived process the launcher supervises under a per-data-directory
lock. It:

- advertises and executes the built-in capabilities in `device/core/src/registry.rs` (57 tools in
  14 groups: files, memory, terminal, browser, monitor, runs, system, host, screen, forward,
  state, journal, plugins, txn), and hosts plugin MCP children behind the same MCP surface;
- serves the embedded local page and the local HTTP surface on the loopback listener: `/` (the
  page), `/session` (local scope plus this machine's `name` and `version`, no cookie), `/health`
  and `/api/health`, `/api/state`, the local panel and journal reads, `/events` (self-only SSE),
  `POST /api/local/mcp`, `POST /mcp` (install-token gate), `POST /mcp/all` (fleet-token gateway to
  the target) and `/api/group/*` (the page's local group surface). On the 2.2.0 host role's
  private listener (retained for rollback only) it serves `/health`, `/mcp`, `/mcp/all`, the
  per-device route and the pre-assertion `POST /devices`;
- runs the mesh transport when `--mesh-broker` is configured, with `<data>/identity.key` as its
  peer id;
- writes the local state document `state.json` and the local audit/record; when it has
  `"role": "hub"` it also opens the 2.2.0 control store under `<data>/control`, keeps the epoch
  subkey (never the root seed), and runs the retained 2.2.0 host role. Hostless state lives in a
  separate versioned namespace, `<data>/group-hostless/v1/`, which the 2.2.0 host never opens.

There are no operator sign-in routes or cookies on any listener. The only credential on the
loopback surface is the install token for `/mcp` (and the legacy `/api/state`), which is the
machine owner's credential; the page's own route does not take it.

**Audit.** Local calls (page and local `/mcp`) audit on the local device; group calls audit at the
caller and at the target device, and each row is tagged `scope: local` or `scope: group`.
Group-scope rows fan out from reachable members to Fleet Activity (bounded, partial); local-only
history stays on the machine. The local audit is one SQLite record (`<data>/audit.db`, through
`summrise-record`), capped at 8 MiB of row payloads with the oldest rows pruned in the same
transaction — one record, no rotated files, `rotations: 0`. Machine → Machine shows local health
and operations. Retention and export facts are in [`OPERATIONS.md`](OPERATIONS.md).

## The group (hostless)

A group is a set of machines that share one signed group state — members, admins, policy, epoch and
token metadata — each stored locally and merged peer-to-peer. There is no host service, port or
address: every member holds the canonical fence chain plus its operations, and every group call is
a direct caller→target mesh hop. Creating a group is local genesis; joining merges the signed
state through a bootstrap peer; admin changes are co-signed fence proposals. The hostless candidate
is not released yet; the 2.2.0 canary still runs the earlier host-backed group until the
operator-run migration and cutover. That canary's remote MCP through the `vm2` hub is currently
unreliable (2026-12-18 incident) and is not a path to rely on; the cutover removes the hub relay
and the temporary canary transport workarounds.

- **State and authority.** The state core is `device/device/src/group/fence/**` (slice 1): a
  hash-chained record ledger with hard state invariants. A **fence** carries a snapshot and its
  reason (`admin.add`, `admin.remove`, `admin.leave`, `settings.rename`, `policy`, `epoch.bump`,
  `compact`, `recovery`); admin changes are signed by the eligible admin quorum, and a newly added
  admin or re-admitted device must sign acceptance. Membership, admins, role, policy, epoch, token
  metadata, anchor public key and fence head are read from this machine's **local canonical
  state** (`GET /api/group/status`), never from a host RPC. The token epoch is monotonic: an admin
  removal, demotion or leave, a policy change or a recovery bumps it and invalidates lower-epoch
  tokens and page grants. Two valid admin fences at the same generation with different eligible
  signer sets are an **admin conflict / deadlock**: canonical state stays at the previous fence,
  admin changes pause, and only an anchor-signed recovery fence resolves it; operations or invites
  carried by the retracted branch are dropped and must be reissued.
- **Create and anchor (Lead decision, 2026-12-18).** `POST /api/group/create` is local genesis with
  a group name and a **required 64-hex recovery-anchor public key**; there is no in-page keygen, no
  `/api/group/anchor/setup` endpoint and no create-without-anchor. The operator generates the
  Ed25519 key pair with the slice-5 offline anchor tooling and runbook and keeps the private key
  off every runtime machine; the runtime and the genesis fence store only the public key. The
  anchor is the break-glass key: an anchor-signed recovery fence resets members and admins,
  re-admits removed devices, rotates the anchor and bumps the epoch. Only the anchor can rotate the
  anchor (admin quorum cannot); losing the anchor removes break-glass recovery while normal admin
  quorum continues; anchor compromise is root compromise.
- **Invite and join.** An admin mints a single-use member-only invite (`POST /api/group/invite`): a
  one-time code, an invite URI `summrise://join?g=…&i=…&c=…&h=…` and unsigned bootstrap hints
  (2–3 peer ids plus direct addresses or an optional broker URL/pin). The joining machine fetches
  the signed state from a bootstrap peer with the invite code, verifies it, signs `member.add` and
  merges; the group id and signed fence chain are the truth, and hints are only discovery data.
  There is no address field or 64-hex peer id input; a join payload that carries a host-shaped
  address field is rejected (`host_address_retired`). Every fence clears outstanding invite codes;
  the invite sheet warns to reissue them. A removed machine can re-join only with a fresh invite
  causally after the removal.
- **Admins, co-sign, promote, leave, remove.** A member is promoted to admin by picking a current
  member (`POST /api/group/promote`, or `pair` with a delivery/correlation code); the target
  accepts locally and the eligible admins sign. Non-admin removal is one admin op; admin removal
  or leave needs quorum and, in a 1–2 admin group, the anchor. With three or more admins, one
  lost or compromised admin can be removed anchor-free. Pending proposals list
  `required_signers`, `collected_signers`, `missing_signers`, target acceptance and expiry; admins
  can sign, withdraw or decline, and recover offline with exported/imported blobs. One admin change
  at a time: a second conflicting change at the same generation deadlocks until anchor recovery.
  A removal or leave merges peer-to-peer; an offline removed machine may remain reachable until it
  syncs.
- **Tokens.** Fleet tokens (`srm_…`) are opaque random bearers; only the SHA-256 hash and metadata
  are replicated (kind `fleet`, explicit non-empty `device_ids`, tools, `allow_destructive`,
  created/expiry, issuer, epoch, revocation). The retired `device`-kind tokens and per-device host
  route are not part of hostless: migrated device tokens are retired and re-minted as fleet tokens
  or replaced by local `/mcp`. Access is admin-only (`GET /api/group/tokens` refuses a member with
  `403 admin_required`); minting requires explicit `device_ids` and refuses an empty selection
  (`explicit_scope_required`), never auto-filling the fleet. Removing a member tombstones scoped
  tokens; an admin removal/leave, policy change or recovery bumps the epoch and invalidates all old
  tokens. `last_used` is not replicated per call: Access says "Not tracked — see Activity".
- **Direct page and AI calls.** `POST /api/group/mcp` is the page's remote door: the local page
  sends only `{device_id, request}`; its device resolves the target in local canonical state,
  signs a short-lived **page caller grant** bound to group, caller, target, epoch and nonce and to
  a stable page-holder id, and sends one direct mesh `group.mcp.call` to the target. The target
  verifies caller membership, grant signature, group/fence/epoch, replay, expiry, scope, tool
  allow and destructive policy, and answers; no intermediate device authorizes, aggregates,
  forwards or mints a grant. `/mcp/all` accepts **fleet tokens only**: the caller gateway forwards
  the opaque token to the target in one hop, and the target verifies caller membership, token
  record and hash, epoch, explicit scope, tools, destructive consent and expiry itself.
  `/api/group/mcp` never opens with an AI token; a page grant presented to `/mcp/all` is refused.
  A `vm2` or former hub that is a member or admin is an ordinary peer. Caller and target both
  audit; the target never forwards to a second device.
- **Deadlines, sessions and refusals.** One deadline hierarchy: non-`tools/call` gateway 30 s /
  caller floor 35 s / target return 25 s; ordinary `tools/call` 60/65/55 s; `runs.*` 630/640/625 s,
  where an explicit async run may return its run id by 625 s. The target returns a structured
  timeout/cancel before the caller's limit, never a gateway 502 while a tool keeps running; an
  unreachable target is `503 target_unreachable` + `Retry-After`, a rate limit is `429` +
  `Retry-After`, and a timeout is `504` with a trace and cause. Sessions and transactions are
  holder-bound (caller device + stable page-holder id for the page; token id + caller for AI
  tokens); a foreign read returns `session_not_owned`, distinct from `txn_required`,
  `terminal.list` shows owner labels, and the page never auto-attaches to or polls a foreign
  session — it stops and backs off with a named state. Target refusal rate limits, bounded
  refusal caching and audit aggregation keep a poller from storming the audit log; moving a
  bearer token to another caller/gateway loses its sessions.
- **Presence and Activity.** Presence is each machine's authenticated mesh observation ("as seen
  by this machine"), advisory and never authorizing; offline and last-seen are local observations,
  and partial peer failures are named. Fleet reads (`status`, `fleet`, `tokens`, `invites`,
  `proposals`, `recovery`) answer from local state without waiting on a peer; `fleet` reports
  per-peer observations. Activity (`GET /api/group/audit`) fans out only `scope: group` rows from
  reachable members over a member-authorized read RPC with bounded budgets (5 s overall, 1.5 s per
  peer, ≤200 rows per peer per page), merges caller/target rows by trace, and reports partial
  results and per-member availability. Local-only rows never leave the machine. Activity is
  advisory and not tamper-evident against a compromised member.
- **Transport and bootstrap.** The mesh keeps pinned TLS identity, signed hello/challenge, broker
  rendezvous, STUN and relay fallback; a broker or relay is untrusted transport and carries no
  authority. Invite/config hints name 2–3 peers plus direct addresses or a broker; group identity
  is never auto-learned from routed control facts.
- **Migration, rollback and the 2.2.0 host role.** The 2.2.0 canary keeps the earlier host-backed
  group (`EntryMode::GroupHost` and its control store, plus the host MCP router/listener) until the
  operator-run flag-day cutover. Hostless never treats that store, `group-client.json` or
  `role.json` as authority and uses a new versioned namespace (`<data>/group-hostless/v1/`). The
  migration is one-way: back up the 2.2.0 store, stop the old host before hostless writes, build
  genesis from a signed migration bundle at epoch E (explicit device scopes; 2.2.0 `device`-kind tokens
  excluded), converge members, and retire old authority to the offline backup. Rollback restores
  the backup, revokes the named pre-cutover tokens revoked during the hostless period, and
  requires every member to leave 2.2.0 host mode before hostless is retried. `v2.2.0` tag, mirror
  and canary are untouched; slice 5 owns the runbook and a pilot on a new test group before
  migrating `Local`. The cutover removes the old hub relay and the temporary canary transport
  workarounds; the work bridge itself stays.

**2.2.0 canary v1 boundaries (historical, retained for rollback).** The 2.2.0 canary keeps the
earlier host-backed group: `vm2` runs the 2.2.0 host role, `DESKTOP-9VH92BJ` and `DESKTOP-84T3LIN`
join with their existing identity, `DESKTOP-CPH4KB2` stays untouched and 84T's `work.saisi.online`
bridge is not touched; Create a group on a plain install and fresh-device enrolment are deferred;
2.2.0's host-private `/mcp/all` listener is deferred; 2.2.0 page remote MCP uses a host-minted
60 s child grant; 2.2.0 control-fact auto-learn stays removed. The hostless design supersedes
these boundaries; do not carry them into hostless copy or behavior.

## MCP doors

| Door | Where | Credential | Reaches | Status |
|---|---|---|---|---|
| `POST /api/local/mcp` | local device, same-origin page | none (loopback + same-origin gate) | this machine, for the page's six tabs | landed (slice 1, committed) |
| `POST /mcp` | local device | install token (`<data>/token`) | this machine, for an AI client on this machine | current; unchanged |
| `POST /api/group/mcp` | local device page surface → direct mesh call to the target | none (loopback + same-origin gate); the caller device signs the page caller grant | a group machine (admin or member) for the page's remote tabs | hostless contract (slice 2/3); 2.2.0 canary uses the earlier host-backed group |
| `POST /mcp/all` | local device gateway → direct mesh call to the target | fleet token only; the target verifies caller, token, epoch and scope | the machines the token's explicit list names; target chosen by the tool call's `device` argument | hostless contract (slice 2/3); 2.2.0 canary uses the earlier host-backed group |
| per-device route on a host listener | — | — | — | retired for hostless: no per-device route, no host listener, no device-kind token; re-mint as a fleet token or use local `/mcp` |

No public MCP origin exists in the architecture; `mcp.saisi.online` is retired (transitional
legacy hostname until the canary proves) and `console.saisi.online` is transitional legacy, not
part of the product. `CONNECT-MCP.md` is the client contract; `mcp-endpoint.md` is the door map.
The device's MCP surface is unchanged behind the doors: 57 built-in tools plus running plugin
tools, MCP `2025-06-18`, JSON answers, no SSE, 8 MiB body cap, and transaction gates on Required
tools.

## Mesh and trust

- **The mesh is the data plane.** A device serves on the mesh when `--mesh-broker` is configured;
  a peer reaches it over QUIC (direct) or through the TCP relay. `--mesh-stun` publishes a
  reflected address as a candidate; the relay remains the fallback. A node-to-node call travels a
  mesh route; the callee still makes the one authorization decision and writes the one audit row.
- **Pins, not a CA.** A client pins the broker's Ed25519 public key (TLS 1.3 with a pinned key, no
  CA fallback); peer identities are self-signed keys pinned to the peer id; the relay splices
  ciphertext and is not trusted. The broker is an in-memory rendezvous cache, not a replica; a
  lying broker can deny service or leak metadata but cannot impersonate a peer or forge a grant.
- **The trust root is the group's signed state and offline anchor.** Each member's device identity
  (`<data>/identity.key`) signs its records; admin authority is the fence chain signed by the
  eligible admin quorum, and the offline recovery-anchor public key is in the snapshot (the
  private key never lives on a runtime machine). The 2.2.0 control/grant key
  (`SUMMRISE_CONSOLE_GRANT_KEY`, the 2.2.0 host role's epoch subkey and root pin) is retained only
  for the 2.2.0 rollback path and is not hostless authority. Brokers and relays carry no trust
  root and enforce nothing; peer identity pins and signed records are verified independently.
- **Budgets are mirrored, never relaxed:** 1 MiB mesh frame, bounded sessions and queues (a full
  queue is `Busy`, not unbounded growth), bounded relay pairs and terminal streams. The full
  values are in [`OPERATIONS.md`](OPERATIONS.md); the wire shapes are in
  [`PROTOCOL-REFERENCE.md`](PROTOCOL-REFERENCE.md).

The mesh framing, hostless state/sync/join/direct-call frames and the retained 2.2.0 host/control
wiring are landed or in the slice-2/slice-3 work on the release branch; the pinned transport and
trust-root rules above remain the mesh contract. The mesh client-dial fix (`connect_as_client` in
`device/mesh/src/session/`) is part of that landed state.

## Release and brand

- **Version:** the 2.1.0 draft (`486080015`) and tag `v2.1.0` are held and obsolete (never
  published; do not reuse). The 2.2.0 canary is the current host-backed group (vm2 host, 9VH/84T
  join); the approved hostless architecture is the direction for the next candidate, after the
  slices, acceptance gates and the operator-run migration/cutover. 2.0.50 is the last published
  release still served by the public pointer. See [`RELEASE.md`](RELEASE.md) for the current
  release status and tooling state.
- **Brand:** one light mark — white rounded tile `#FFFFFF`, ink border and squared S `#121214`,
  orange sun arc `#e8590c` (canonical `device/console-page/web/src/logo.svg`). Device icons,
  installer and landing header/footer use it; the landing favicon
  (`landing/public/assets/favicon.f14f542bed.svg`), hostless design preview
  (`landing/public/assets/local-page-preview.ded1da9ffa.png`) and OG card
  (`landing/public/assets/og.835d0117e5.png`) are fingerprinted with their manifest/index
  references in sync, and `node scripts/check-brand-assets.mjs` is the cross-tree gate. **Not
  deployed since 2026-12-18:** live `summrise.saisi.online` still serves the 2026-12-17 deploy
  (`0d46451d…`, previous OG card `3d3c9fb2a7`); the hostless copy, preview and card in this tree
  await the Lead/operator deploy (held until the copy is reviewed and a release backs it). See
  [`landing/README.md`](../landing/README.md) and `lf-evidence/landing-redeploy-light-verify.txt`.
- **Files and environment:** the [`device/README.md`](../device/README.md) maps the install,
  update, identity and custody files; runtime facts and refusal codes are in
  [`OPERATIONS.md`](OPERATIONS.md) and [`PROTOCOL-REFERENCE.md`](PROTOCOL-REFERENCE.md).

## Repository layout

```text
device/
  core/            pure decisions: state document, grants, sessions, registry, plugin manifest
  protocol/        wire types shared by runtime, control role, plugin host and mesh
  record/ bus/     the record (one SQLite database per process) and its change feed
  launch/          supervisor/updater; only writer of the app binary and baseline generations
  device/          the app: capabilities, local HTTP/MCP, local page, mesh, plugins, group node
    src/group/     fence core (slice 1), hostless node/sync (slice 2), migration (slice 5); 2.2.0 host/client retained for rollback
    src/http/      local + entry routes; group.rs (hostless group surface + retained 2.2.0 handlers), group_client.rs (2.2.0, rollback only)
    src/entry/     hub-role entry + MCP doors; mcp/group.rs is the retained 2.2.0 host hook; direct hostless MCP is slice 3
  control/         the 2.2.0 host role's control stores: workspace, devices, tokens, grants, custody (rollback/migration only)
  mesh/            broker, relay, QUIC transport, rendezvous, peer pins
  console-page/    embedded page crate + assets; web/ is the React page source and built dist
  console-logic/   the page's pure decisions in Rust, built to wasm (own manifest)
  desktop-electron/  Electron shell: local window, titlebar, tray, helper host, browser sessions
  helper/          summrise-helper.exe (Chrome launch and screen capture)
  plugin-host/ plugin-sdk/ kiln/  plugin runtime, client SDK and optional compile example
  release/         signed release document, channels, revocations, signer
  ui/ winsec/ winsys/  tokens; Windows DACL and syscall helpers
  summrise-shell-policy/ summrise-url-policy/  Rust decisions as committed wasm for the shell
  xtask/           build and contract commands
  installer/       NSIS Windows installer (light icon)
  activity-contract/ run-limits/  versioned data contracts
examples/plugins/  the reference hello plugin and the optional kiln example
landing/           static landing page (English + Chinese), light brand, checked by landing/check.mjs
scripts/           check.sh, build-web.sh, check-hostless-copy.mjs, doc-gate-map.mjs, layout-gate.mjs, deploy/ (2.1.0/M6 helpers; audit before reuse)
tools/playwright/  pinned browser tooling for the real-browser gates
docs/              current truth + design records + index; see docs/README.md
```

## Where things are

- [`PRODUCT.md`](PRODUCT.md) — the product statement, model, page shape and design rules.
- [`design/2026-12-18-hostless-group-architecture.md`](design/2026-12-18-hostless-group-architecture.md) — the approved hostless architecture: fenced state, direct peer MCP, anchors, migration and operator decisions.
- [`design/2026-12-17-local-first-group-architecture.md`](design/2026-12-17-local-first-group-architecture.md) — the local page shape and product rules; fixed-host parts superseded by the 2026-12-18 design.
- [`design/2026-12-17-local-first-acceptance.md`](design/2026-12-17-local-first-acceptance.md) — the 2.2.0 acceptance checklist; host-shaped rows are superseded by the hostless acceptance record before the candidate is accepted.
- [`design/2026-12-17-local-first-status.md`](design/2026-12-17-local-first-status.md) — landed / retired / broken / next.
- [`OPERATIONS.md`](OPERATIONS.md) — build, test, install, update, onboarding, audit, group and anchor custody, release records.
- [`RELEASE.md`](RELEASE.md) — current release status: 2.2.0 canary state, hostless candidate/direction, 2.1.0 held/obsolete, tooling state.
- [`CONNECT-MCP.md`](CONNECT-MCP.md) and [`mcp-endpoint.md`](mcp-endpoint.md) — MCP client contract and door map.
- [`PROTOCOL-REFERENCE.md`](PROTOCOL-REFERENCE.md) — versioned wire shapes; [`MAINTENANCE.md`](MAINTENANCE.md) — build-host maintenance; [`operations/`](operations/) — device browser and gate-memory runbooks.
- [`../device/README.md`](../device/README.md) — the device runtime map, supervision, local page, group client, updates, keys and custody.
- [`../device/desktop-electron/README.md`](../device/desktop-electron/README.md) — the Electron shell; [`../landing/README.md`](../landing/README.md) — the landing page.
- [`README.md`](README.md) — the document index and the rule for current truth versus records.

## Legacy and retired

The 2026-12-17 local-first design supersedes the hub-entry / public-console architecture, and the
2026-12-18 hostless design supersedes the fixed host role for the group. Retired:

- the public console origin `console.saisi.online` and the hub-entry operator page (`/`, `/app`);
  the public MCP hostname `mcp.saisi.online`;
- the operator sign-in: `/next` login-code route, `POST /auth`, the `HttpOnly` entry cookies, the
  typed operator token (`control.operator_token_file`), `--login-link` and `<control>/login.code`,
  `entry-sessions.json` and `<control>/refresh.json`, `/logout` and the page assertion
  (`POST /principal/assertion`);
- the hub-entry MCP doors (per-device and all-machines routes) on a public origin,
  operator-minted grants (`POST /grants`) and hub-entry `srm_…` tokens, and the Cloudflare Access
  application;
- the five-destination page (Overview · Machines · Activity · Access · Device) and the
  Connect-a-client / Clients-and-tokens sheet; the old gates and the five-surface screenshot
  gallery were removed in the 2026-12-17 cleanup (git history only);
- the entry-asserted control API (`GET/POST/DELETE /workspace/mesh`, `/audit/*`, `/fleet*`,
  `/tokens*`, `/devices*` on the public origin) and the console service/crate/route table.
- the retired 2.2.0 host surfaces: a host service, port or address as group authority, a host
  aggregate or router, and the retired 2.2.0 host-minted per-call grants, host-private listener,
  per-device MCP route, `device`-kind group token and peer id join target. The 2.2.0 host role and
  its control store remain only for 2.2.0 rollback and history; hostless group traffic never uses
  them.

What the retired surface was and why: historical (git history; the old design records, release
notes and 2.1.0 release/M6 deploy procedures were removed from the tree in the 2026-12-17 cleanup
and are listed under "Removed in the 2026-12-17 cleanup" in [`README.md`](README.md)). Do not
restore an operator page, login route, operator token, session cookie, public console origin or
public MCP origin; hostless has no host page, and the local page needs no login.
