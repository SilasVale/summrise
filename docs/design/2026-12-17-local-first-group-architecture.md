# Local-first page and self-hosted group: the operator-approved architecture

> **Status note (2026-12-19):** this is a pre-release/candidate-time design record. The operator-directed 2.2.1 canary (see [RELEASE.md](../RELEASE.md)) shipped final code `211a5973` / `339c84de`; the hostless cutover (R-2/S5) was not executed; acceptance remains **PARTIAL / NOT RELEASABLE** (`R-1`..`R-6` NOT RUN).

> **Status banner (2026-12-19).** This record's local-first and no-login principles remain. Its
> fixed-host parts are superseded by the 2026-12-18 hostless architecture (candidate merged to
> `main` at `5ef77ce9`; not released). Its page and visual shape are amended/superseded by the
> final MCP/UI design [2026-12-18-mcp-api.md](2026-12-18-mcp-api.md) (rewritten 2026-12-19 under
> operator D11) and the final page design (`.../final-ui-mcp/design/page.md`, DECISIONS D1/D3):
> the Option D Chinese AI-operations workbench adds the topbar Task/status/pause and the AI-ops
> sidebar + stage, makes ink the functional accent and reserves orange for brand and confirmation,
> and keeps the one-page/no-login/local-first rules. The final direction is **in progress on
> branch `final-ui-mcp`** at final code `211a5973` (candidate `d4eef5d6` (clippy-clean lint-only; functional code `211a5973`); local fast-forward merged; not pushed/tagged/released, not verified as a release; acceptance rows carry verdicts); history below
> is not rewritten.

**Status:** operator-approved direction (2026-12-17). Supersedes the earlier hub-entry/public-console
operator-surface design record (kept in git history). Slice 1 (local page, local MCP, desktop
shell, light brand, landing, static gates) is committed on `main` as `d86a90e8` and the landing is
live (`0d46451d…`); the group backend is preserved WIP on `wip/lf-snapshot-20261217` — see
**Implementation status (2026-12-17)** below. The
unpublished 2.1.0 draft is **held and must not be published**; it carries the broken local page, the
operator-token sign-in wall, the old shell icons, and the public-console dependency this design
removes.

**Decision record:** the operator's review on 2026-12-17 fixed the product direction in this order:
remove the runtime dependency on `console.saisi.online` and any public/vendor console; make the
local page the operator surface; make a group a private, self-hosted thing that any set of machines
can form; keep a generic group-wide MCP; hold the release until the new design is built and
re-accepted. The design below is the Lead's concrete answer.

| Decision | Ruling |
|---|---|
| Operator page origin | one local origin: `http://127.0.0.1:<device-port>/`, served by the device runtime, rendered in the Electron shell |
| Sign-in / operator tokens | none on the local page; no operator-token input, no operator session cookie, no login link for the page |
| Public console | `console.saisi.online` operator page, login, cookies and nginx vhost retired; hub role remains a private group service |
| Group | one self-hosted **group host** (hub role + mesh broker/relay) run on one of the operator's machines or a small box; devices join over the private mesh |
| Group membership in the UI | group info is visible on the local page: topbar chip, rail footer, group panel, Fleet Overview, Access |
| Navigation | one left rail: **Machine** (Terminal · Screen · Files · Runs · Tools · Machine) + **Fleet** (Overview · Machines · Activity · Access, only when joined) |
| Local scope | full six-tab machine workspace on the local origin; no fleet reads when not joined; never a "Reading the fleet…" skeleton on the local page |
| Landing | remember the last page; first run opens Terminal |
| Group MCP | generic `/mcp/all` for the whole group: a localhost device gateway plus an optional private host endpoint |
| Window | native Windows titlebar for the desktop main window (drag, maximise, close, resize are the OS's; page starts below the caption area) |
| Tray | minimal top-level rows: Open Summrise · New ▸ (Terminal, SSH, Serial, Browser Session) · Check for updates… · Quit Summrise |
| Visual | white background and the existing ink/orange palette retained; structure, hierarchy and components redone, not recoloured |
| Release | old 2.1.0 draft discarded/unpublished; the new architecture ships as **2.2.0** (2.1.0 is already installed on 9VH, so the upgrade needs a higher version) |
| Version | 2.2.0, canary channel first, then the normal promotion |

The approved system drawing and page drawing live beside this document:

- `docs/design/assets/2026-12-17-no-console-architecture.png`
- `docs/design/assets/2026-12-17-page-architecture-v2.png`

## Implementation status (2026-12-17)

This is the approved architecture, not a record of a finished build. The living state, open
defects, evidence and next steps are in
[2026-12-17-local-first-status.md](2026-12-17-local-first-status.md); the acceptance checklist is
[2026-12-17-local-first-acceptance.md](2026-12-17-local-first-acceptance.md). `main` now carries
slice 1 on top of `4e44ad5e` (`d86a90e8`, pushed); the landing is deployed (`0d46451d…`, verified
live). Slice 2 is preserved on `wip/lf-snapshot-20261217` (`4582a3bc`, parent `4e44ad5e`):

- **Slice 1 (local page, local MCP, desktop shell, light brand, landing):** landed and committed
  (`d86a90e8`), with fixture/real-device browser-gate and unit evidence; **not yet installed-
  candidate accepted** (no acceptance row has been run on a candidate). `gate:local` is wired into
  the page's npm scripts and CI's `console-web` job; its five fixture legs and its Linux real-device
  leg pass, the full page suite passes on the final tree (183 files, 4321 passed, 2 expected fail),
  and the landing is live. A real joined-group fixture e2e is a slice-2 gate.
- **Slice 2 (group backend):** preserved WIP on `wip/lf-snapshot-20261217` — not on `main`, not
  compiling, group-MCP hook absent; none of the group surface is claimed live or gated.

2.2.0 canary as-built deltas and v1 boundaries (the target design above is unchanged; these narrow
what the canary promises):

- **Host:** `vm2` is the only group host, migrated from the 2.1.0 hub (its workspace becomes the
  first group). 9VH and 84T join as existing workspace devices (the 84T bridge and
  `DESKTOP-CPH4KB2` stay untouched); a device not already registered gets `not_enrolled`. Desktop
  **Create a group** is deferred: a plain install answers `group_host_required` (409). Create/Join
  remain the target product promises; fresh host packaging and fresh-device enrolment are
  carry-forwards.
- **Control:** group control is mesh RPC to the group host peer id; there is no private HTTP group
  API and the hub entry is loopback-only. Control-fact auto-learn of `host_peer_id` is replayable
  and stays disabled: the group address is explicit in the join/config or seeded by the upgrade.
- **MCP doors:** the host-private `/mcp/all` listener is deferred/disabled; the local `/mcp/all`
  gateway is the group AI-client path. Page remote MCP is designed to use a host-minted 60 s
  one-shot grant bearer (`ControlRole::mint_grant`), not the 1-hour-minimum token store; confirm in
  slice 2.
- **Legacy console:** `console.saisi.online` and `mcp.saisi.online` remain transitional legacy only
  until canary acceptance; the 2.2.0 runtime does not use them, and teardown (`:443` default-deny
  guard first) is a post-canary closeout.
- **Release:** 2.1.0 draft `486080015` and tag `v2.1.0` are held and obsolete; 2.2.0 is the target.

## 1. Product shape

Summrise is installed on each machine. Opening the desktop app always opens **this machine's local
page**. That page is the whole operator UI: six machine tabs that work with no group and no network,
plus a Fleet layer when this machine has joined a group. There is no sign-in page, no operator token
entry, no browser console, and no vendor cloud in the runtime path.

A **group** is the set of machines that share one group host. It is the workspace of the final
architecture, now under the operator's own roof. A group host is any machine the operator chooses
(including a small always-on box); it runs the hub role and the mesh broker/relay. Devices join a
group with the host's private address and a one-time code from an admin. A machine belongs to at
most one group. A machine without a group is fully usable locally.

The AI client path is a first-class part of the product: a client on a machine running Summrise
calls `http://127.0.0.1:<device-port>/mcp/all` with a fleet token; one endpoint, any machine in the
group. A client on a machine without Summrise may call the group host's private `/mcp/all` over the
operator's own private network. The public `console.saisi.online` is not part of either path.

## 2. System architecture

```text
                operator's machine (every enrolled machine)
        ┌──────────────────────────────────────────────────────────────┐
        │ Electron shell (one window, native titlebar, tray, updates)  │
        │        │ loads                                              │
        │        ▼                                                      │
        │ local page  http://127.0.0.1:<device-port>/  (no login)      │
        │   Machine tabs · Fleet (joined) · group panel · Access       │
        │        │ loopback same-origin                                │
        │        ▼                                                      │
        │ device runtime                                               │
        │   local machine APIs · local page MCP (/api/local/mcp)       │
        │   AI local MCP (/mcp, install token)                          │
        │   group proxy (/api/group/*) · group MCP (/mcp/all)          │
        └───────────────▲──────────────────────────────────────────────┘
                        │ outbound mesh session (pinned TLS; device identity + workspace pin)
                        │
      ┌─────────────────┴──────────────── private network ─────────────────┐
      │ LAN · Tailscale · ZeroTier · VPN — no vendor DNS or relay needed   │
      └─────────────────▲──────────────────────────────────────────────────┘
                        │
        ┌───────────────┴──────────────────────────────────────────────┐
        │ GROUP HOST (one of the operator's machines or a small box)   │
        │   hub role — group registry, membership, roles, tokens,      │
        │              grants, audit, B7 epoch custody, presence       │
        │   MCP router — /mcp/all, /mcp/<device-id>                    │
        │   group control RPC over the mesh (no operator web page,     │
        │   no login, no cookies, no public listener)                  │
        │   mesh broker + relay (devices always dial out)              │
        │   optional private MCP listener for clients outside the      │
        │   group's machines (operator's VPN/TLS, never public)        │
        └──────────────────────────────────────────────────────────────┘
```

**Reused:** the device runtime and its embedded React page; the hub control store (devices,
workspace, tokens, grants, audit, epoch custody); the mesh broker/relay, workspace pin and
enrolment admission; per-device grants and dual-side audit; the Electron shell and the local
loopback gate. Nothing here revives a console crate, console binary, console service, console route
or separate operator front-end.

**New, named honestly:**

1. **Group host packaging** — the hub role, broker and relay are installed and run as a private
   "group host" role, with no nginx/operator page. The desktop "Create a group" path can install or
   start this role on this machine; a headless install is the always-on option.
2. **Group control RPC over the mesh** — the local device's group proxy talks to the group host over
   the device's existing mesh session. Group fleet, audit, tokens, enrolment, admin pairing and
   remote MCP enter here; no public HTTP origin is involved. The host authorises by device
   membership/role, not by a browser session.
3. **Local page MCP + local `/mcp/all` gateway** — the page's six tabs get a same-origin page MCP
   route on the local device; `POST /mcp/all` on the local device accepts a fleet token and forwards
   the call over the mesh to the group host's MCP router for the target machine selected by the
   `device` argument.
4. **Presence from mesh sessions** — the group host derives member online/last-seen from mesh
   registration/session state (the current hub only wires self presence). No stale migrated rows or
   duplicate devices in a new group.
5. **Admin roles and pairing** — the creator/host device is the initial admin; an admin can issue a
   one-time pairing code that makes another member machine an admin; admin-only actions are enforced
   at the host and audited.
6. **Local full six tabs** — the page receives its local machine data from the local device without
   a login; the old local-scope half-migration (missing `/api/panel/bootstrap`, no fleet, broken
   skeleton) is replaced, not patched.
7. **Visual and shell work** — native Windows titlebar, simplified tray, new brand icons on
   tray/taskbar/installer and the landing favicon, and the white-palette layout refresh.

## 3. Page architecture

### 3.1 One origin, no auth gate

- The page is always served by this machine at `http://127.0.0.1:<device-port>/`; the Electron main
  window loads only that origin. There is no `/next`, no `/auth`, no `/logout`, no operator session
  cookie, no `console.saisi.online` load.
- The loopback listener and same-origin gate are the local operator's proof, as they already are for
  the local page. The local OS account is the operator boundary; a shared OS account is a shared
  operator (documented).
- The page has three top-level states: **onboarding** (first run / not in a group), **machine**
  (always), **fleet** (only while joined).

### 3.2 Route and state tree

```text
Local page
├─ onboarding            first run or not joined; [Use this machine only] [Create a group] [Join a group]
├─ #machine/<machine>/<tab>   tab ∈ terminal|screen|files|runs|tools|machine
│                             <machine> = this | <short-device-id>
├─ #fleet/overview       joined only
├─ #fleet/machines       joined only
├─ #fleet/activity       joined only
├─ #fleet/access         joined only
└─ group panel           overlay on the topbar chip (not a destination)
```

- **Remember the last page**: the last valid route is stored locally per machine and restored on
  launch; first run lands on `#machine/this/terminal`.
- Legacy hashes: `#home` → `#fleet/overview` when joined, else `#machine/this/terminal`; `#machines`
  → `#fleet/machines`; `#activity` → `#fleet/activity`; `#access` → `#fleet/access`;
  `#device/<tab>` → `#machine/this/<tab>`.
- The topbar machine selector changes the selected machine; on a machine tab the selection may
  point at another group machine. Selecting a fleet page keeps the selected machine in context.
- Fleet routes are never mounted when not joined; unknown/invalid routes fall back to the machine
  Terminal rather than an empty page.

### 3.3 Shell

```text
┌ native Windows titlebar (drag / min / max / close) ─────────────────────┐
├ rail 208px ─────────┬ topbar 52px ───────────────────────────────────────┤
│ brand               │ <machine> / <surface>      [status] [group chip] [avatar] │
│ machine selector    ├──────────────────────────────────────────────────┤
│ MACHINE             │ page content                                      │
│  Terminal … Machine │                                                   │
│ FLEET · group name  │                                                   │
│  Overview … Access  │                                                   │
│ group footer        │                                                   │
└─────────────────────┴──────────────────────────────────────────────────┘
```

- **Rail**: brand, machine selector card (`name ▾`, `this machine · Online/Local`), `MACHINE` group
  with the six tabs, then `FLEET · group "<name>"` only when joined, then a footer with group name /
  host / role / member count when joined, or `Not in a group — Create or join →` when not.
- **Topbar**: current machine / surface breadcrumb; right side only: one status pill (Online/local/
  offline), the group chip (`Group: home ▾` or `Local only`), and the avatar/account menu. The old
  trio `All machines` / `No machine` / `Alerts off` is removed; an alert pill appears only when the
  attention count is non-zero. No duplicate role pill in the topbar; role lives in the group panel
  and footer.
- **Group info is on the page**:
  - topbar group chip: name + state; opens the group panel;
  - rail footer: group name, host, role, member count;
  - group panel: group ID, host private address, your role, members (online/offline), this machine,
    both MCP endpoints, and actions (`Add machine`, `Admin pairing`, `Rename group`, `Leave group`);
  - Fleet Overview: group facts + machine summary + recent activity;
  - Fleet Access: AI-client tokens, MCP endpoints, admin pairing, epoch/custody state.
- **Onboarding**: a single focused card with three choices — `Use this machine only`, `Create a
  group`, `Join a group`. `Use this machine only` enters the machine workspace; create/join are
  reachable again from the group chip and from `Create or join`.
- **Group states**: `online` (host answers), `unreachable` (cached group info shown; Fleet pages show
  an explicit error with Retry; local tabs unaffected), `not joined` (no Fleet nav). Group panels and
  Fleet never render an unbounded "Reading…" skeleton: a read that does not answer within its bound
  turns into a named error with Retry.
- **Access/MCP card**: for this machine `http://127.0.0.1:<port>/mcp` with the local install token;
  for the group `http://127.0.0.1:<port>/mcp/all` with a fleet token; copyable client config and
  token scope. Tokens are AI-client credentials, not operator sign-in.

### 3.4 Machine workspace (all six tabs, local and remote)

| Tab | Local machine | Remote group machine |
|---|---|---|
| Terminal | local shell through local `/api/local/mcp` | same component via group MCP |
| Screen | local browser/screen state | same component via group MCP |
| Files | local workspace files | same component via group MCP |
| Runs | local run history | same component via group MCP |
| Tools | local tools/plugins/memory | same component via group MCP |
| Machine | local health, update, host facts, recent local operations | machine facts from group fleet + remote MCP |

The page components are the same for both; only the transport target differs. The local page never
calls a fleet endpoint to draw a local tab. This is the concrete answer to "why are console and
device separate pages": the console is not a page; the machine workspace is the page, and the fleet
is a layer that is present exactly when this machine belongs to a group.

### 3.5 Fleet pages

- **Overview**: group info + verdict line (online/offline/attention/machines), machine list with
  state/version/last seen and one `Open` action, recent group activity, `Add machine`.
- **Machines**: group members, presence, version, role hints, add/remove; the join address and
  one-time code live in `Add machine`.
- **Activity**: group audit (calls, failures, tokens, devices, traces) with the existing timeline
  and filters; local-only history stays on the machine.
- **Access**: AI-client tokens (mint / reveal once / revoke / rotate), MCP endpoints, admin pairing,
  epoch/custody facts; admin-only actions are visibly gated for members.

## 4. MCP: local, group-wide, generic

Three doors, each with one job:

| Door | Where | Credential | Reaches |
|---|---|---|---|
| `POST /api/local/mcp` | local device, same-origin page | none (loopback page gate) | this machine, for the page's six tabs |
| `POST /mcp` | local device | device install token | this machine, for an AI client on this machine |
| `POST /mcp/all` | local device gateway → mesh → group host MCP router | fleet token | any machine in the group; target chosen by the required `device` argument |
| `POST /mcp/all` | group host private listener (optional) | fleet token | same group router, for clients on the operator's private network without Summrise |

- **Generic group MCP**: `POST http://127.0.0.1:<device-port>/mcp/all` with a fleet token is the one
  stable endpoint an AI client on a Summrise machine configures. The local device forwards the call
  over its mesh session to the group host; the host verifies token scope, epoch and grant, selects
  the target from the `device` argument, routes over mesh, and records hub + device audit. The
  existing `/mcp/all` contract (required `device`, per-call per-device grant, token `device_ids`) is
  preserved.
- **Scope**: a fleet token may cover some or all group machines (`device_ids`); a device token uses
  `/mcp/<device-id>` (or local `/mcp` for this machine). Tokens are minted and revoked in Access;
  expiry and B7 epoch semantics stay at the group host. Old-epoch tokens get the existing stale
  refusal.
- **Local-only MCP**: `POST /mcp` on the local device keeps its install-token door, so a machine
  with no group still gives its AI client a working localhost MCP endpoint.
- **Private host door**: the group host's `/mcp/all` is not a public page. It is reachable over the
  operator's private network (LAN/VPN/Tailscale) or not exposed at all; the localhost gateway is
  the default. No `console.saisi.online` path is required for any MCP call.

## 5. Group lifecycle, roles and trust

### 5.1 Create, join, add, leave, remove

1. **Create group** (on the chosen host machine): gives the group a name and starts the private
   group host role; that machine is the initial admin; the host's private address and a one-time
   join code are shown in the group panel.
2. **Join group** (on another machine): enter the host private address + one-time code from an
   admin. The device enrols through the mesh, receives the workspace pin/grant, appears in the
   group, and the local page gains the Fleet group. No browser, no account, no public URL.
3. **Add machine**: an admin opens `Add machine` on the page; the panel shows the private host
   address and a fresh one-time code (single use, short TTL). The same details are entered in
   `Join a group` on the new machine.
4. **Leave group**: from the group panel on a member; the host removes membership; the page returns
   to `Local only` and keeps local data. An admin leaving requires another admin (or host) to remain.
5. **Remove machine**: admin-only; the machine is removed from the group, its tokens/grants for the
   group stop working, and its next local page load sees `not joined` (or cached group unreachable).
6. **Rename group**: admin-only; updates the page's group labels.

### 5.2 Roles and admin pairing

- **Member**: sees group info, Fleet Overview/Machines/Activity, operates this machine and other
  group machines from the page through the group proxy (subject to group policy), and uses AI
  tokens; cannot mint/revoke tokens, enrol/remove machines, issue admin pairing or rename.
- **Admin**: all member powers plus tokens, enrolment codes, admin pairing, rename, remove machine.
  The creator/host machine is the initial admin. Admin grants are per-device records at the host and
  are audited.
- **Admin pairing**: an admin issues a one-time pairing code (short TTL, single use) and enters it
  on the target machine's group panel (`Admin pairing` → redeem); the host marks that device admin.
  This is local-machine pairing, not a browser sign-in and not an AI token.
- **Last-admin rule**: the host refuses to remove/demote the last admin; a host machine losing its
  device role must transfer admin first.
- **Operator boundary**: the local OS account is the local operator; the page's loopback
  same-origin gate is the local proof. There is no cookie or operator password to steal, and no
  public login endpoint. AI tokens do not grant page admin rights.

### 5.3 Group control API over the mesh

The local device's group proxy exposes page-friendly local routes; each becomes a device-authenticated
request to the host over the mesh. The host maps the device identity to membership + role and answers.

| Local group proxy (page) | Host action | Role |
|---|---|---|
| `GET /api/group/status` | membership, group facts, host reachability | member |
| `GET /api/group/fleet` | machines + presence + version/last-seen | member |
| `GET /api/group/audit` | group audit window / day | member |
| `POST /api/group/mcp` | remote machine tool call (group MCP) | member |
| `GET/POST/DELETE /api/group/tokens…` | list/mint/revoke AI tokens | admin |
| `POST /api/group/enroll` | one-time join code | admin |
| `POST /api/group/pair` / `POST /api/group/pair/redeem` | issue / redeem admin pairing | admin / target |
| `POST /api/group/rename` | rename group | admin |
| `POST /api/group/machines/:id/remove` | remove member; revoke its group access | admin |
| `POST /api/group/leave` | leave the group | member |
| `GET /api/group/epoch` | epoch/custody facts (read); ceremony stays host-side (B7) | member/admin |

The host remains the single owner of group state, tokens/grants, epoch custody, audit and presence.
The local page never reads a public origin and never receives a cookie.

### 5.4 Presence and audit

- Presence is derived by the group host from mesh registration/session state and bumps on
  join/leave/heartbeat; the page shows `online`, `offline` and last-seen. A new group has no legacy
  stale rows or duplicated machines.
- Group calls audit at the host and at the target device; local calls audit at the local device.
  The host audit is what Fleet Activity shows; Machine > Machine shows local health/ops facts.

## 6. Frontend architecture

```text
src/
  app/            App, AppShell, routes, remembered-route, onboarding state
  shell/          Topbar, Rail, MachineSwitcher, GroupChip, GroupPanel, AvatarMenu
  onboarding/     UseAlone, CreateGroup, JoinGroup
  machine/        MachineWorkspace, Terminal, Screen, Files, Runs, Tools, MachineTab
  fleet/          Overview, Machines, Activity, Access, AddMachine, AdminPairing, McpCard
  data/           DeviceClient (local), GroupClient (proxy), MachineSource, caches/events
  ui/             panels, buttons, pills, empty/error/loading, dialog/sheet primitives
  routes.ts       hash routes, legacy redirects, validation
```

- `App` owns the four facts: onboarding state, group state (joined/unreachable/not joined + cached
  facts), selected machine, and route. Everything else derives from them.
- `MachineSource` is the one interface for the six tabs; `LocalMachineSource` talks to the local
  device (`/api/local/mcp`, `/api/panel`, `/api/terminal`, `/events`), `GroupMachineSource` talks to
  the local group proxy for a remote selected machine. No component branches on "console vs device".
- `GroupClient` is the only caller of `/api/group/*`; it caches last group facts for the
  `unreachable` state and enforces read bounds so a slow/absent host becomes an error + Retry.
- Local page never issues `/fleet` directly; Fleet is hydrated through `/api/group/fleet` only when
  joined. A failed local read never blocks a tab; a failed group read never blanks local tabs.
- Route persistence is local; machine selection is local; no browser storage holds secrets (tokens
  are shown once in memory/one-time reveal; AI client tokens are copied by the operator).
- Keyboard/ARIA from the current page components is preserved; new dialogs/sheets are focus-trapped
  and labelled. Mobile/bottom bar is no longer a target for the desktop-only page; responsive
  degradation to a narrow window remains readable.

## 7. Visual and desktop shell

- **Palette**: unchanged white ground, ink `#121214`, orange accent `#e8590c`, neutral lines and
  `#fafafa` surfaces. No beige or new brand tint.
- **Layout**: rail 208px, topbar 52px, content max-width ~1160px; page title 20px with a one-line
  description; one primary action per page; cards only for actionable blocks; tables for lists.
- **Topbar**: machine/surface breadcrumb + status + group chip + avatar. No duplicate chips; role in
  the group panel/footer; alerts only when non-zero.
- **Window**: native Windows titlebar on the main (and host/browser-session) windows; page content
  begins below it; dragging, maximise, close and resize are the OS's. No hidden titlebar overlay and
  no page-drawn caption collision. Linux/macOS keep their native frames.
- **Tray** (top-level rows, minimal):
  `Open Summrise` · `New ▸` (`New Terminal`, `New SSH Connection…`, `New Serial Connection…`,
  `New Browser Session…`) · `Check for updates…` · `Quit Summrise`. Tooltip carries
  `Summrise <version> · <Group or Local> · <state>`. About, version, diagnostics and data folder
  live in the application menu (Help/About), not the tray.
- **Icons**: the final brand mark on tray, taskbar/executable, shortcuts and installer; the landing
  favicon is regenerated and the live landing build verified (no stale hashed favicon). The landing
  is distribution/marketing only and is not a runtime dependency.
- **States**: onboarding; local-only; group online; group unreachable (cached info + Retry); empty
  fleet; add machine code; admin pairing; token reveal; error banners with one Retry; no infinite
  loading skeletons.

## 8. Removing the public console and deploying

- **Retired**: `console.saisi.online` DNS/nginx vhost, the hub-entry operator page, `/auth`,
  `/session`, `/logout`, `/next` login routes, operator session cookies, login-link-for-page flow,
  and any runtime reference to a public console origin. No operator web page is served by the group
  host. The `console` crate/binary/service/route stays absent as the final architecture requires.
- **Group host**: the hub control role + broker/relay installed as a private group host. On Windows
  it can be started by `Create a group` on this machine (service) or installed headless on an
  always-on box. Listeners bind loopback/private interfaces only; the mesh broker/relay are reachable
  on the operator's private network; no public listener is created. TLS pins and workspace
  admission stay as they are.
- **Distribution**: installers and updates are operator-controlled; the landing/installer download
  page may remain as optional distribution, but the runtime, group creation, MCP and page never
  require it. Update checks read a configurable release source; offline/side-loaded installs are
  supported. No telemetry or vendor account is required.
- **AI client remote access**: a client on a machine without Summrise reaches the group only over
  the operator's private network (VPN/Tailscale/LAN) to the host's private MCP listener or via an
  installed local gateway. No public MCP origin is promised or required.

## 9. Migration and release

- The unpublished **2.1.0 draft is discarded** (draft release, tags and evidence marked obsolete);
  the architecture change is material and 2.1.0 is already installed on 9VH, so the new candidate is
  **2.2.0** (canary first, then promotion by the usual runbook).
- **Existing workspace can become the first group**: the current hub workspace's registry, tokens,
  grants, audit and epoch custody can be retained by the group host with the operator page/login
  removed; enrolled machines upgrade to 2.2.0 and load their local page as group members. Fresh
  installs get `Create a group` / `Join a group`. Tokens keep their scope/epoch semantics; the B7
  rotation procedure stays at the host.
- **Upgrade paths**: 2.0.50 → 2.2.0 and 2.1.0 draft → 2.2.0 must be covered by the Windows lifecycle
  tests; 9VH and 84T3LIN are the canary targets (84T is still on 2.0.50 and must be upgraded in the
  same pass; its `work.saisi.online` bridge must remain untouched and verified).
- **Acceptance** (new evidence required; old hub-entry browser acceptance does not satisfy this
  design):
  1. Local-alone: six tabs work; no fleet calls; no console origin request; no login; local `/mcp`.
  2. Group create/join on a private network with no public DNS/TLS; second machine joins; group
     info visible on the page (chip, footer, panel, Overview, Access); presence online.
  3. Roles: admin pairing; member gated; token mint/reveal/revoke; last-admin refusal; leave/remove.
  4. Group MCP: local `/mcp/all` with fleet token reaches selected machines; private host `/mcp/all`;
     per-call audit at host and target; stale epoch/token refusal.
  5. Failure states: host offline → cached group info + explicit error + Retry; local tabs work;
     no stuck "Reading the fleet…"; host back → Fleet recovers.
  6. No-public check: no `console.saisi.online` request or vhost; no operator cookie/auth routes;
     loopback/mesh gates hold; token never logged/printed.
  7. Visual/shell: native titlebar drag/max/close; no topbar collision; tray rows; new tray/taskbar
     icon and landing favicon; white palette; group info placement; remember-last-page/first-run
     Terminal.
  8. Upgrade/migration: 2.0.50 and 2.1.0 draft → 2.2.0; existing tokens/audit/workspace retained or
     clean join; Windows lifecycle CI, installer verification, soak, low-load gates.
- **Release hold**: nothing from the old 2.1.0 draft is published. Only the new candidate, after
  independent review and the gates above, is released.

## 10. Limits and non-goals (v1)

- No browser or phone operator page; the app is the desktop shell. A read-only web view is not in
  scope.
- One group host is a single point for group routing/MCP; local machine tabs keep working when it is
  down. No HA or automatic host transfer in v1; backup/restore and host migration are operator tasks.
- One group per machine. Multiple groups need separate hosts or a future change.
- A shared local OS account is a shared operator; per-user login on a machine is not introduced.
- AI clients on machines without Summrise need the operator's private network to reach the host's
  private MCP door; the default is the localhost gateway on a Summrise machine.
- B7 epoch rotation/custody stays a host-side ceremony; the page shows state and requires the host
  procedure (no browser ceremony).
- Legacy console/workspace data not part of the migrated group is not imported; stale duplicate
  device rows are not carried into a new group.
