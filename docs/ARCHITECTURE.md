# Architecture

The current engineering map: what runs, what owns what, and where it lives. It describes the
local-first page and the self-hosted group as approved on 2026-12-17.

- Product statement and design rules: [`PRODUCT.md`](PRODUCT.md)
- Approved architecture: [`design/2026-12-17-local-first-group-architecture.md`](design/2026-12-17-local-first-group-architecture.md)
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
| Device runtime | `summrise-device` (`device/device`) | the capabilities and their tools, the local HTTP surface, the local page, `/mcp` and `/api/local/mcp`, the mesh transport, plugins, local audit; as a **group host**, the group registry, roles, tokens, grants, audit and epoch custody |
| Supervisor / updater | `summrise-launch` (`device/launch`) | starting, restarting, updating and repairing the app; the only writer of `<install>/summrise-device.exe` and the baseline generations |
| Group host | the same device binary with `"role": "hub"` in `<data>/role.json`, plus the mesh broker/relay binaries | the private group's control store and MCP router; loopback/private listeners only; no operator page |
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
- **States:** onboarding, local-only, group online, group unreachable (cached group facts plus an
  explicit error and Retry; local tabs keep working), empty fleet, add-machine code, admin pairing,
  token reveal, error banners with one Retry, and no unbounded loading.

**How the page talks to the runtime:**

| Call | From the page | Notes |
|---|---|---|
| `POST /api/local/mcp` | the six Machine tabs | raw JSON-RPC 2.0, loopback + same-origin gate, no token; one channel for this machine's tools |
| local panel reads (`/api/panel*`, `/journal/read`, …) | Machine tabs, Files, Runs | the local snapshot and local read routes; no operator token |
| `/api/group/*` | Fleet pages, group panel, group chip | only when joined; the local device's group proxy, which becomes a device-authenticated request to the group host over the mesh (landed, slice 2); `POST /api/group/mcp` carries the page's remote machine calls |
| `POST /mcp` | an AI client on this machine | install token from `<data>/token`; not the page's door |
| `/events` | the page's live feed | self-only SSE on the loopback listener |

**Where it stands (2026-12-18, after slice 2).** The local-first page is landed and committed as
slice 1 (`d86a90e8`): `src/local/` plus `localApi.ts` / `localDoor.ts` / `localRoutes.ts`; slice 2
adds the page group contract (`{host_peer_id, code}` join, `{joined, reachable}` status with cached
facts and Retry, member pairing redemption, remote calls through `/api/group/mcp`) and refreshes
the built page. `dist/index.html` is `3ff162f15dc3…` (1,557,921 B; sha256
`3ff162f15dc3d52daa760d49f2180a0b926f2a638f039866adef26c38e2fdaf7`). The local-origin real-browser
gate (`scripts/gate-local.mjs`, wired as `npm run gate:local` in `package.json` and into CI's
`console-web` job) passes eight fixture legs (`local, join, unreachable, host-down, fleet-error,
joined, member, group-remote`); its `real` leg (`--device-bin`, a real local-role
`summrise-device`) was run on Linux in slice 1 and not rerun in slice 2; a real joined-group
browser run remains canary work. The old `gate:browser` / `gate:device` / `gate:destructive` /
`gate:flow` / `gate:motion` scripts and the old five-surface screenshot tooling were removed in the
2026-12-17 cleanup (git history only); they targeted the retired sign-in or the pre-local-first
page and are not current proof. CI's `console-web` job runs the typecheck, jsdom suite, freshness
check and `gate:local`. The legacy hub-entry page and old-mode tests are still in the tree;
retiring them and the `check-no-console` allowlist is a follow-up. The slice-1 fixes (skip link,
aria-current per nav group, retired boot probes, first-frame colour, local text accent) are in the
tree; remaining follow-ups are listed in the status document.

## The device runtime

`summrise-device` is the long-lived process the launcher supervises under a per-data-directory
lock. It:

- advertises and executes the built-in capabilities in `device/core/src/registry.rs` (57 tools in
  14 groups: files, memory, terminal, browser, monitor, runs, system, host, screen, forward,
  state, journal, plugins, txn), and hosts plugin MCP children behind the same MCP surface;
- serves the embedded local page and the local HTTP surface on the loopback listener: `/` (the
  page), `/session` (local scope plus this machine's `name` and `version`, no cookie), `/health`
  and `/api/health`, `/api/state`, the local panel and journal reads, `/events` (self-only SSE),
  `POST /api/local/mcp`, `POST /mcp` (install-token gate), `POST /mcp/all` (fleet-token gateway)
  and `/api/group/*` (the page's group proxy). On the private group-host listener it serves
  `/health`, `/mcp`, `/mcp/all`, `/mcp/:device` and the pre-assertion `POST /devices`;
- runs the mesh transport when `--mesh-broker` is configured, with `<data>/identity.key` as its
  peer id;
- writes the local state document `state.json` and the local audit/record; when it has
  `"role": "hub"` it also opens the group's control store under `<data>/control`, keeps the epoch
  subkey (never the root seed), and runs the private group host.

There are no operator sign-in routes or cookies on any listener. The only credential on the
loopback surface is the install token for `/mcp` (and the legacy `/api/state`), which is the
machine owner's credential; the page's own route does not take it.

**Audit.** Local calls (page and local `/mcp`) audit on the local device; group calls audit at
the group host and at the target device. The group host's audit is one SQLite record
(`<data>/audit.db`, through `summrise-record`), capped at 8 MiB of row payloads with the oldest
rows pruned in the same transaction — one record, no rotated files, `rotations: 0`. Fleet
Activity reads the host audit; Machine → Machine shows local health and operations. Retention and
export facts are in [`OPERATIONS.md`](OPERATIONS.md).

## The group (landed in slice 2)

A group is the set of machines that share one **group host** on the operator's private network
(LAN, Tailscale, ZeroTier or VPN). One host per group, one group per machine, one group host
process: the hub role, the MCP router and the mesh broker/relay, with loopback/private listeners
only, no operator web page, no login and no public listener.

- **Create, join, leave, remove, rename.** The group host machine is the initial admin and shows
  the group's address (its 64-hex peer id) and one-time codes in the group panel; another machine
  joins with that address and a one-time code from an admin (`POST /api/group/join
  {host_peer_id, code}`), and the device writes `<data>/group-client.json`. Admin pairing is a
  one-time code issued by an admin and redeemed on the target machine's group panel; the last
  admin cannot be removed or demoted, and `validate_doc` requires the hub peer to hold an admin
  role. A machine without a group is fully usable locally; **Create a group** on a plain node
  install answers `409 group_host_required` (canary boundary).
- **Roles.** Members see group facts, Fleet and operate machines; admins additionally manage
  tokens, join codes, admin pairing, rename and remove. Admin is a per-device role at the host; AI
  tokens never grant page admin rights.
- **Group control over mesh RPC.** The page calls its local device's `/api/group/*` proxy; each
  call becomes a device-authenticated request to the group host over the device's existing mesh
  session. The host maps the device identity to membership and role. There is no private HTTP
  group API and no browser session or cookie; no new nginx vhost is added for the 2.2.0 canary.
  The local proxy routes are live: status, fleet, audit, tokens, epoch,
  join/create/enroll/pair/pair-redeem/rename/leave/remove and `/api/group/mcp`.
- **One MCP path.** A page remote call goes `POST /api/group/mcp` → host group RPC → host-minted
  60 s child grant → mesh → target admission (ingress route `group.mcp.call`, actor
  `group:<caller wire id>`). A node's `/mcp/all` gateway shape-validates the fleet bearer and
  forwards `{fleet_token, request, page:false}` over group RPC; the host aggregate validates
  token/epoch/scope, resolves the target and calls it (route `mcp.aggregate`, actor
  `gateway:<gateway wire id>`). The hub's local page and gateway use the same hook path. The
  gateway relay preserves status, body and content type; 401 carries `WWW-Authenticate`, 503
  carries `Retry-After`; a group frame over 1 MiB is refused with `413 payload_too_large` before
  dialing. Call budgets are 30 s (non-`tools/call`), 60 s (ordinary `tools/call`) and 630 s
  (`runs.*`), with answer waits of 25/55/625 s; client read/action budgets are 2 s/4 s.
- **Auto-learn is removed.** Control facts never teach `host_peer_id`; the group address is
  explicit (join or upgrade-seeded `<data>/group-client.json`) because a control fact is
  replayable and its sender is only a mesh peer.
- **Presence and audit.** Presence is derived by the host from mesh registration/session state
  (the old self-only presence is retired). Group calls audit at the host and at the target, with
  actor and trace; Fleet Activity reads `GET /api/group/audit` (the host's `audit` group op). A
  group frame over 1 MiB and a missing group backend answer closed errors (`413`, 503
  `host_unreachable` with `Retry-After`); the page's `/api/group/status` reports cached facts with
  `reachable:false` while the host is not answering. The audit record and operations facts are in
  [`OPERATIONS.md`](OPERATIONS.md).

**2.2.0 canary v1 boundaries (confirmed):** the host is `vm2`, migrated from the 2.1.0 hub to the
group host with a loopback-only private listener; `DESKTOP-9VH92BJ` (9VH) and `DESKTOP-84T3LIN`
(84T) join as existing workspace devices with their existing identity; `DESKTOP-CPH4KB2` stays
untouched and 84T's `work.saisi.online` bridge is not touched. Desktop **Create a group** is
deferred: a plain install answers `409 group_host_required`. Fresh-device enrolment is deferred
(`not_enrolled`). Host-private `/mcp/all` is deferred; the local `/mcp/all` gateway stays. Page
remote MCP uses a host-minted short-lived 60 s child grant (landed). Host-private `/mcp/all` is
deferred; the local `/mcp/all` gateway is landed. Control-fact auto-learn of `host_peer_id` is
removed and must stay disabled for 2.2.0: the group address is explicit (upgrade-seeded config or
operator entry).

**State after slice 2.** The group backend, page group contract, desktop tray group state and
real-process `group_e2e` are landed on `main` in the slice-2 commits
(`git log --oneline 7e5bb167..main`). The hub installs `GroupMcpHookImpl`
(`device/device/src/entry/mcp/group.rs`) over its `McpState`, control store and audit index and
mounts only `/health`, `/mcp`, `/mcp/all`, `/mcp/:device`, `POST /devices`. The mesh client-dial
fix (`MeshSession::connect_as_client`) makes concurrent host/member dials and per-call channels
reach the peer's serve half without spending the retry budget. Remaining work: the 2.2.0 canary
(migration of `vm2`, 9VH/84T upgrade/join, real-machine acceptance, Windows interactive tray),
retiring the legacy entry/page mode and its allowlist, and splitting the three files that carry
slice-2 baseline caps (`group/host.rs`, `http/group.rs`, `mesh.rs`) below the 1500-line limit. The
`group_e2e` spawns the real hub and member binaries but runs its broker/relay in-process on
loopback; no two-machine/IPv6/real-network run has been done. Details and evidence: the status
document.

## MCP doors

| Door | Where | Credential | Reaches | Status |
|---|---|---|---|---|
| `POST /api/local/mcp` | local device, same-origin page | none (loopback + same-origin gate) | this machine, for the page's six tabs | landed (slice 1, committed) |
| `POST /mcp` | local device | install token (`<data>/token`) | this machine, for an AI client on this machine | current; unchanged |
| `POST /api/group/mcp` | local device page proxy → host group RPC → mesh → target | none (loopback + same-origin gate) | a group machine (host or member) for the page's remote tabs | landed (slice 2) |
| `POST /mcp/all` | local device gateway → mesh → group host MCP router | fleet token (`srm_…`); shape checked locally, authority at the host | any machine in the group; target resolved by the host aggregate from the tool call's `device` argument and token scope | landed (slice 2) |
| `POST /mcp/all`, `POST /mcp/:device` | group host private listener | fleet token / short-lived grant | the group router, for clients on the operator's private network | loopback listener; host-private `/mcp/all` deferred for the canary (`D4`); `/mcp/:device` admits the host-minted grant |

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
- **The trust root is the control/grant key.** The device embeds the workspace root anchor's
  public key at build time (`SUMMRISE_CONSOLE_GRANT_KEY`); the group host holds an epoch subkey
  (7-day certificate) and never the root seed. The root anchor may be configured on the host
  (`role.json` / `--root-public-key-file`) and is cross-checked against the build pin. Peer
  revocations are a control-signed snapshot; brokers and relays carry no trust root and enforce
  nothing. Credential age and epoch floors bound what a stale snapshot can claim.
- **Budgets are mirrored, never relaxed:** 1 MiB mesh frame, bounded sessions and queues (a full
  queue is `Busy`, not unbounded growth), bounded relay pairs and terminal streams. The full
  values are in [`OPERATIONS.md`](OPERATIONS.md); the wire shapes are in
  [`PROTOCOL-REFERENCE.md`](PROTOCOL-REFERENCE.md).

The mesh framing, group frames and the host/control wiring are landed (slice 2); the pinned
transport and trust-root rules above remain the mesh contract. The mesh client-dial fix
(`connect_as_client` in `device/mesh/src/session/`) is part of that landed state.

## Release and brand

- **Version:** the 2.1.0 draft (`486080015`) and tag `v2.1.0` are held and obsolete (never
  published; do not reuse). The local-first/group architecture ships as **2.2.0**: canary first
  (vm2 host, 9VH/84T join), then promotion. 2.0.50 is the last published release still served by
  the public pointer. The 2.2.0 release procedure, asset shape and upgrade evidence are pending;
  the 2.1.0 release and M6 deploy procedures are historical (git history). See
  [`RELEASE.md`](RELEASE.md) for the current release status and tooling state.
- **Brand:** one light mark — white rounded tile `#FFFFFF`, ink border and squared S `#121214`,
  orange sun arc `#e8590c` (canonical `device/console-page/web/src/logo.svg`). Device icons,
  installer and landing header/footer use it; the landing favicon
  (`landing/public/assets/favicon.f14f542bed.svg`) and OG card
  (`landing/public/assets/og.3d3c9fb2a7.png`) are fingerprinted with their manifest/index
  references in sync, and `node scripts/check-brand-assets.mjs` is the cross-tree gate. **Still
  deployed** (`0d46451d…`, 2026-12-17T13:58Z): live `summrise.saisi.online` serves the light-brand
  index and bytes matching the tree (old favicon/OG hashes 404). See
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
  device/          the app: capabilities, local HTTP/MCP, local page, mesh, plugins, group client
    src/group/     group store/host/client (landed in slice 2; host.rs carries a baseline cap)
    src/http/      local + entry routes; group.rs / group_client.rs (landed, slice 2)
    src/entry/     hub-role entry + MCP doors; mcp/group.rs is the loopback group hook (landed)
  control/         the hub role's control stores: workspace, devices, tokens, grants, custody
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
scripts/           check.sh, build-web.sh, doc-gate-map.mjs, layout-gate.mjs, deploy/ (2.1.0/M6 helpers; audit before reuse)
tools/playwright/  pinned browser tooling for the real-browser gates
docs/              current truth + design records + index; see docs/README.md
```

## Where things are

- [`PRODUCT.md`](PRODUCT.md) — the product statement, model, page shape and design rules.
- [`design/2026-12-17-local-first-group-architecture.md`](design/2026-12-17-local-first-group-architecture.md) — the approved architecture (design §4 MCP doors, §5 group lifecycle/control, §7 shell, §8 removal and deployment, §9 migration/acceptance).
- [`design/2026-12-17-local-first-acceptance.md`](design/2026-12-17-local-first-acceptance.md) — the 2.2.0 acceptance checklist (not executed).
- [`design/2026-12-17-local-first-status.md`](design/2026-12-17-local-first-status.md) — landed / retired / broken / next.
- [`OPERATIONS.md`](OPERATIONS.md) — build, test, install, update, onboarding, audit, group host and custody, release records.
- [`RELEASE.md`](RELEASE.md) — current release status: 2.2.0 canary pending, 2.1.0 held/obsolete, tooling state.
- [`CONNECT-MCP.md`](CONNECT-MCP.md) and [`mcp-endpoint.md`](mcp-endpoint.md) — MCP client contract and door map.
- [`PROTOCOL-REFERENCE.md`](PROTOCOL-REFERENCE.md) — versioned wire shapes; [`MAINTENANCE.md`](MAINTENANCE.md) — build-host maintenance; [`operations/`](operations/) — device browser and gate-memory runbooks.
- [`../device/README.md`](../device/README.md) — the device runtime map, supervision, local page, group client, updates, keys and custody.
- [`../device/desktop-electron/README.md`](../device/desktop-electron/README.md) — the Electron shell; [`../landing/README.md`](../landing/README.md) — the landing page.
- [`README.md`](README.md) — the document index and the rule for current truth versus records.

## Legacy and retired

The 2026-12-17 design supersedes the hub-entry / public-console architecture. Retired:

- the public console origin `console.saisi.online` and the hub-entry operator page (`/`, `/app`);
  the public MCP hostname `mcp.saisi.online`;
- the operator sign-in: `/next` login-code route, `POST /auth`, the `HttpOnly` entry cookies, the
  typed operator token (`control.operator_token_file`), `--login-link` and `<control>/login.code`,
  `entry-sessions.json` and `<control>/refresh.json`, `/logout` and the page assertion
  (`POST /principal/assertion`);
- the hub-entry MCP doors `/mcp/<device-id>` and `/mcp/all` on a public origin, operator-minted
  grants (`POST /grants`) and hub-entry `srm_…` tokens, and the Cloudflare Access application;
- the five-destination page (Overview · Machines · Activity · Access · Device) and the
  Connect-a-client / Clients-and-tokens sheet; the old gates and the five-surface screenshot
  gallery were removed in the 2026-12-17 cleanup (git history only);
- the entry-asserted control API (`GET/POST/DELETE /workspace/mesh`, `/audit/*`, `/fleet*`,
  `/tokens*`, `/devices*` on the public origin) and the console service/crate/route table.

What the retired surface was and why: historical (git history; the old design records, release
notes and 2.1.0 release/M6 deploy procedures were removed from the tree in the 2026-12-17 cleanup
and are listed under "Removed in the 2026-12-17 cleanup" in [`README.md`](README.md)). Do not
restore an operator page, login route, operator token, session cookie, public console origin or
public MCP origin; the group host serves no operator page, and the local page needs no login.
