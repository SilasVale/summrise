# The product

> **This file is the canonical statement of what Summrise is.** The landing page, the README and the
> design records point here instead of restating it, because a product story told in four places is
> four stories that drift. The approved architecture that makes this statement true is
> `docs/design/2026-12-18-hostless-group-architecture.md` (operator decisions 2026-12-18); its local
> page shape builds on `docs/design/2026-12-17-local-first-group-architecture.md`, whose fixed-host
> parts are superseded and whose local-page and product rules remain the reference. The capability
> model and plugin contract it builds on were planned in the 2026-11-02 capability-hub record, now
> superseded and kept only as a historical record in git history.
>
> **Where it stands (2026-12-18).** The hostless group is the approved direction for the next
> candidate; the 2.2.0 canary still runs the earlier host-based group and stays the current canary
> until the operator-run, one-way migration and cutover. That canary's remote MCP through the
> `vm2` hub is currently unreliable (2026-12-18 incident) and is not a path to rely on; the
> hostless candidate is not deployed. The cutover removes the hub relay and the temporary canary
> transport workarounds, replacing them with direct caller→target calls. Nothing here claims a
> hostless release is deployed or that the canary works via the hub. The living status is
> `docs/design/2026-12-17-local-first-status.md`, and `docs/RELEASE.md` carries the release record.

## One sentence

> **Summrise is the local-first capability hub for AI on your own machines: one MCP door with hands
> that work on install, plugins when one is missing, a local page that shows every call and lets its
> owner take the keyboard back, and a private group of your own machines when the work spans more
> than one machine.**

The second half is the product. Every tool in this space can give an agent a shell; what almost none
do is make handing a real machine over **something a person can watch and reverse**, on the
operator's own machine and without a public service to log in to. A hub that cannot be watched is a
remote shell with branding; a page that cannot extend the hub is a monitoring page. Summrise is the
two halves in one runtime, installed on every machine it operates.

## Who it is for

One operator, a small number of real Windows machines, and AI clients that need to do work rather
than describe it. The machine may be on a bad network and behind a NAT; the operator may be nowhere
near it. A machine works on its own: opening the app shows its own page. A **group** — the
operator's own machines, each holding the same signed group state and reaching the others directly
over the operator's private network (LAN, VPN, Tailscale, ZeroTier) — puts the operator's other
machines behind the same page. Creating a group requires a recovery-anchor public key generated and
kept offline; the anchor private key never lives on a runtime machine. No vendor account, public
console or cloud is required. The free path must stay free.

**Not for:** multi-tenant teams that need policy and compliance evidence, people who want a hosted
sandbox or a hosted console, or people who want an agent orchestrator with tasks, plans and teams.
Those are different products.

## The model

```
Capability ── declares ──▶ Tool ── called by ──▶ Call ── recorded as ──▶ Record
     built-in (Rust) or plugin (MCP server)      on a Device, reached through Reachability
```

The original four nouns are kept (Device, Session, Record, Reachability); **Capability** is the
object the hub organizes.

| noun | what it is | the failure when it is wrong |
|---|---|---|
| **Capability** | a named group of tools with one job: e.g. `terminal`, `files`, `screen`, `browser`, `runs`, `host`, or a plugin's namespace | a catalogue nobody can explain, or a plugin that is a second product |
| **Device** | a real Windows machine: `summrise-launch` supervises `summrise-device`; it serves its own page and may join one group | an update that cannot be recalled, or a machine that cannot repair itself |
| **Session** | the live object a stateful tool returns: a terminal, an SSH or serial link, a browser page, a run | "it said it ran it" with no evidence |
| **Record** | the audit row every call leaves, and the token scope that allowed it; local calls audit at the device, group calls audit at the caller and the target device (group-scope rows fan out from reachable members) | an action nobody can attribute, or a permission nobody can revoke |
| **Reachability** | how the operator gets to the device: the local page the machine serves at `127.0.0.1`, and — when it has joined a group — the other machines in the group on the operator's private network, which extend the same page to the group's machines. Every group call is direct from the caller to the target, one hop; no machine is required to be the host. There is no public origin and no sign-in | a device unreachable exactly when it is wanted, or a page that depends on someone else's server |

A **group** is not a sixth noun; it is a set of machines that share one signed group state
(members, admins, policy, epoch and token metadata), each stored locally and merged peer-to-peer.
No host service, port or address is created. Creating a group requires a recovery-anchor public key
generated and kept offline: the operator generates the key pair with the offline anchor tooling and
runbook, keeps the private key off every runtime machine, and pastes only the public key into the
page; there is no in-page keygen and no create-without-anchor. A machine creates a group (it becomes
the first admin) or joins with an invite link — group id, one-time code and bootstrap hints — from
an admin, and belongs to at most one group. Admins approve administrative changes together: one
admin can remove a non-admin member, admin changes need a quorum, a member is promoted only with
their own acceptance, and every admin change clears outstanding invite codes, which must then be
reissued. Two valid admin changes at the same generation with different eligible signer sets pause
admin changes at the previous group state until an anchor-signed recovery change resolves the
conflict; any changes or invites carried by the retracted change are dropped and must be reissued.
The recovery anchor is the break-glass key: an anchor-signed recovery change resets members and
admins, re-admits removed devices and rotates the anchor; losing the anchor removes break-glass
recovery while normal admin quorum continues, and anchor compromise is root compromise. Only an
anchor-signed change can rotate the anchor; admin quorum cannot.

**The operator boundary is the local OS account.** The page is served on loopback behind a
same-origin gate; there is no operator password, session cookie or login to steal. A device
authorises a group action by its group membership and role, read from this machine's local canonical
group state, not by a browser session; every target verifies the caller's membership and credential
itself. AI tokens are credentials for clients and never grant page access or admin rights. A shared
OS account is a shared operator.

A **grant** is an internal wire format between a caller and a target, not a noun the operator
manages: for a page call the page's own device signs a short-lived page caller grant for that
caller→target call, and for an AI client the target verifies the fleet token itself. The consent the
operator gives is the **token**: which tools, which machines — an explicit, non-empty list of the
machines the token reaches — destructive or not. Tokens are for AI clients — an install token for
this machine's `/mcp`, a fleet token for the group's `/mcp/all`; a group call names its target
machine — not an operator sign-in. There is no approval queue and no ninety-second hold; the
decision happens when the token is minted, and the record shows every call it made. Group token
metadata does not track per-call use: Access says "Not tracked — see Activity".

## The pillars

Six promises, in the order an operator feels them. Each names the code that keeps it.

1. **Hands — the agent operates the real machine.** Terminal, SSH, serial, Chrome on the device's
   own network and profile, files under a declared root. Not a lookalike. *(device/device
   capabilities; the tool catalogue the device serves.)*
2. **One door — the hub is extendable without a fork.** One MCP contract: `/mcp` reaches this
   machine; `/mcp/all` reaches the machines a fleet token names, directly from the calling machine
   to the target with no host in the middle. A call that cannot reach its target answers a named
   error with `Retry-After`; a call that outruns its deadline class returns a structured timeout or
   cancel before the caller's limit — never a gateway 502 while the tool keeps running — and
   `runs.*` uses the 640 s caller floor or an explicit async run. The built-ins come first; a
   missing capability is a plugin away, and its tools appear behind the same doors, under the same
   token scope, in the same record. *(the MCP surface; the plugin host; `plugins.*`.)*
3. **Record and brake — handing it over stays reversible.** Every call leaves an audit row; a token
   names its tools, its explicit list of machines and whether destructive calls are allowed, and is
   revoked in one action. Removal of an admin advances the token epoch, so old tokens are re-minted.
   Sessions and transactions belong to the caller's holder (the page holder or the token + caller):
   the page never attaches to or polls another holder's session, a foreign read stops with
   `session_not_owned`, and refusals back off with a named state instead of looping. The operator
   opens the machine's own workspace — Terminal, Screen — and takes the keyboard back; the
   workspace is the brake, not a queue that asks permission after the fact. *(the audit record;
   token scope; holder ownership; the Machine workspace.)*
4. **Operations — the machine maintains itself.** The launcher owns the app binary: verifies at
   boot, repairs what is missing, swaps only against a signed release document. A bad network is a
   design input. *(summrise-launch; release signatures; the repair path.)*
5. **Local first — the page is this machine's.** The app opens the page served by this machine at
   `127.0.0.1`, with no sign-in, operator token, session cookie, public console or vendor cloud in
   the runtime path. The six machine tabs work with no group and no network; a local tab never
   reads the fleet to draw itself, and a read that does not answer becomes a named error with
   Retry, never a stuck "Reading the fleet…" skeleton. *(the local entry; the embedded React page;
   the local same-origin gate.)*
6. **One roof — a group is private and stays on your own machines.** A group is the operator's own
   machines sharing signed group state; no machine is the host and no public listener exists. Group
   state and calls travel over the device's mesh session and the operator's private network; no
   browser session, public origin or AI token is involved. The page gains Fleet only while joined;
   when peers are unreachable or the group is out of sync, the page keeps the last merged group
   facts, says so with a named error and Retry, and every local tab keeps working. Reachability and
   Activity are advisory — as seen by this machine, from reachable machines only — and any target
   verifies the caller and credential directly. No vendor DNS is required. *(the fenced group state;
   direct peer MCP; the Fleet layer.)*

## The surfaces

There is one operator surface: the **local page**, served by this machine's device runtime at
`http://127.0.0.1:<device-port>/` and loaded by the Electron shell in one window. It has one rail
and two scopes:

**Machine** — Terminal · Screen · Files · Runs · Tools · Machine (always)
**Fleet** — Overview · Machines · Activity · Access (only while this machine has joined a group)

- **Machine** is the selected machine's workspace, for this machine or another machine in the group.
  The six tabs are the same components in both cases; only the transport target differs. The rail
  labels the section **Machine**, and the sixth tab is also named **Machine** — the machine's own
  health and operations, not a second workspace. Terminal, Screen, Files and Runs work on the
  selected machine; Tools is every tool the machine advertises, built-in and plugin, grouped by
  capability, with the plugin list and memory as sections of the same answer; Machine shows health,
  update, host facts and recent local operations.
- **Fleet** is the group layer, present only while joined. **Overview** is what the group is doing:
  group facts (admins, your role, sync state, recovery state, anchor and token epoch), the machine
  list with presence as seen by this machine, pending admin changes, recovery state and Invite a
  machine. **Machines** is the members, their role, presence and reachability as seen by this
  machine, with promote and remove; admin changes need co-signatures and, for an admin removal or
  leave in a 1–2 admin group, the recovery anchor. **Activity** is group activity from reachable
  machines — not a complete record: calls, failures, credentials, machines and traces; local-only
  history stays on the machine. **Access** (joined only) is the group's AI-client card: this
  machine's `/mcp` with an install token, the group's `/mcp/all` with a fleet token, copyable client
  config and token scope, token mint/reveal/revoke with an explicit non-empty machine list, and
  epoch/anchor/migration facts. Admin changes and Recovery live in the group panel. The same MCP
  client card is reachable from the local page without a group — MCP access in the avatar menu — so
  a local-only operator can read this machine's `/mcp` endpoint and install-token file without a
  sign-in. Tokens are AI-client credentials, never a way to enter the page.
- **Onboarding** is a single focused card on a first run: Use this machine only · Create a group ·
  Join a group. Use this machine only enters the Machine workspace with no Fleet; Create a group
  makes this machine the first admin and asks for the group name plus the 64-hex recovery-anchor
  public key generated and kept offline; Join a group takes the invite link or one-time code from
  an admin. Create and join stay reachable from the group chip and the rail footer. A removed
  machine keeps its local data and local tabs, shows a removed notice, and can re-join only with a
  fresh invite from an admin.
- **Group facts live on the page, not in a destination.** The topbar carries the machine/surface
  breadcrumb, one status pill and the group chip (group name and state — out of sync, pending or
  recovery needed — or Local only); the rail footer carries the group name, admins, role and member
  count, or Not in a group — Create or join. The chip opens the group panel: group ID, group name,
  your role, admins, members, sync state and last merged time, recovery-anchor fingerprint, token
  epoch, both MCP endpoints, and the actions Invite a machine, Promote member, Admin changes,
  Recovery, Rename group and Leave group. The group panel and its sheets are sheets, not
  destinations.
- **No Fleet when not joined.** Fleet routes are never mounted on a local-only machine; no fleet
  read leaves the machine to draw a local tab. A capability the AI reaches through MCP does not
  earn a rail seat. Unknown or invalid routes fall back to this machine's Terminal, and legacy
  addresses resolve to their canonical route.
- **The route tree.** `#machine/<machine>/<tab>` addresses the six machine tabs, where `<machine>`
  is `this` or the short id of a group machine; `#fleet/<page>` addresses the four Fleet
  destinations. First run lands on this machine's Terminal; the last valid route and selected
  machine are remembered locally and restored on launch. The complete route and legacy table is in
  the design doc.
- **The window is the desktop shell's.** The Electron main window loads only this machine's local
  page (or the offline page when it does not answer) and uses the native Windows titlebar; the tray
  is minimal and the brand is one mark (rule 18). There is no public console origin for the shell
  to open.

## What the product is not

- **Not a cloud IDE or sandbox.** The work happens on the machine the work belongs to.
- **Not remote desktop.** A person does not watch a person; an agent works and a person can
  intervene.
- **Not multi-tenant SaaS.** One operator, a handful of machines, each enrolled deliberately.
- **Not a public service or hosted console.** There is no public operator page, public login,
  public MCP origin or vendor-operated control plane. The landing page is distribution and
  marketing only; the runtime never depends on it. A group has no public listener: members reach
  each other directly over the operator's private network, and any broker or relay is untrusted
  transport that carries bytes and never authority.
- **Not a per-device public hostname.** A tunnel per device is the shape this replaces.
- **Not a plugin marketplace.** v1 installs an MCP server from a directory the operator trusts.
  There is no registry, signature or sandbox, and installing is trusting; the product says so
  plainly.
- **Not an orchestrator.** Tasks, plans, teams and conversation threads belong to the agent client.
- **Not a browser or phone operator page, and not a highly available or multi-group service.** The
  app is the desktop shell; a machine belongs to at most one group. Group state is replicated and
  merged by the members, so no machine is a single point of authority for membership or routing: a
  machine in a partition keeps its last merged state, shows out of sync, and may still be reachable
  until its peers merge a removal. A group runs on the operator's own private network; an
  admin-change conflict or lost-admin state is resolved by an anchor-signed recovery change, and
  removal or leave of an admin advances the token epoch so old tokens are re-minted. No automatic
  recovery or failover ships.
- **No runtime Node on the machine; one desktop shell.** One launcher, one app, one local page, one
  desktop shell. The operator page is React 19 built at build time into one HTML file and embedded
  in the signed runtime artifacts; the device runtime serves it at the local origin, so there is no
  npm install or Node runtime on the machine. The one desktop shell is Electron
  (`SummriseDesktop.exe`, built from `device/desktop-electron`, with its pinned Electron/Chromium):
  one main window on the local page with a native Windows titlebar and a minimal tray, plus the
  helper (`summrise-helper.exe`) it owns as its native child. No WebView2 runtime is required, and
  no Rust desktop shell, window-only fallback or legacy Electron panes and preload bridges ship.
  The 9444 control-door policy stays Rust (`device/summrise-shell-policy`), loaded as wasm by the
  Electron host, which is a client of the loopback route the old shell host used to bind, not its
  listener.

## What is retired

The local-first architecture removes the public console and the two-origin hub console rather than
hiding them. These are retired, not optional:

- **The public console.** `console.saisi.online` and any vendor console origin: its operator page
  (the hub-entry page), DNS/nginx/TLS vhost, login, operator session cookies, `/auth`, `/session`,
  `/logout` and `/next` login routes, the login-link-for-page flow and every runtime reference to a
  public console origin. The landing page and installers remain optional distribution; the runtime,
  group, MCP and page never require them.
- **The sign-in wall.** No operator-token entry, password, sign-in page or Account/Sign out flow on
  the page, and no operator session cookie or login link. Tokens shown in the UI are AI-client
  credentials, never a way to enter the page.
- **The separate console service, second operator page and 2.2.0 host role.** No console
  crate, binary, service or route, and no operator web page served by any group member. The
  hostless group has no host service, port or address, no host aggregate/router, no host-minted
  per-call grant and no host-private MCP listener: group state is replicated peer-to-peer and
  every group call is a direct caller→target hop. The 2.2.0 host role and its control store remain
  only for 2.2.0 rollback and history, and are never consulted as hostless authority.
- **The five-destination hub console and its two origins.** Overview · Machines · Activity ·
  Access · Device as top-level destinations, the separate hub/console page, the Account menu's
  console URL and sign-out actions, and the old local-versus-hub scope split are replaced by one
  local page with Machine's six tabs and Fleet only while joined. Group facts live on the page, not
  in a destination of their own.
- **The old desktop chrome.** The hidden-titlebar/frameless window overlay and page-drawn caption
  area, the old tray rows (Open local page, Open hub, Browser, Harness, version/status, diagnostics,
  About, data folder) and the old brand mark on tray, taskbar, executable and installer are replaced
  by the native Windows titlebar, the minimal tray and the final brand mark.

## The design rules

The operator asked for the Apple register. These are the rules that register reduces to here — each
one is a constraint on a change, not a mood.

1. **The product is the subject.** A screen shows the machine, the capability or the call before it
   explains anything about itself. Chrome recedes; group chrome recedes too.
2. **One primary action, one accent.** The accent marks the action you want taken. If two things
   carry the accent, one of them is wrong. Destructive actions are never the accent fill.
3. **One type scale, one spacing rhythm.** The `--fs-*` scale, 14px body; space comes from a named
   scale, so two screens built at different times still line up.
4. **Progressive disclosure.** Machine → capability → tool → call, or Fleet → machine → capability
   → tool → call when joined. A first run shows the onboarding choice and lands on this machine's
   Terminal; the catalogue appears once a machine is chosen; a tool's form appears when asked for.
   Disclosure starts from an answer, not a menu: at 1200×800 the first screen already holds the
   current state and the one next action, in at most four blocks, without scrolling.
5. **States are visible without hovering.** Focus, hover, current, disabled, empty, loading,
   waiting, offline, failed, local-only, in sync, out of sync, pending admin change, recovery
   needed. Every state has words and a next action; an empty state teaches the first step; a read
   that does not answer within its bound becomes a named error with Retry, not an unbounded
   skeleton.
6. **Motion explains change, and nothing else.** 120–180 ms; with `prefers-reduced-motion`, the
   product is still complete.
7. **Copy is the interface.** Verb-first buttons, sentence case, no jargon before it is defined, no
   policy language. An error names the next action.
8. **The keyboard is a first-class surface.** Every action is reachable by Tab, focus is visible,
   and Escape closes a sheet. The page opens keyboard order on **Skip to content** (the first Tab
   stop on onboarding and on the shell; it focuses the main content and leaves the hash alone) —
   verified by the local-origin browser gate and the slice-1 a11y audit.
9. **Trust is stated, not implied.** "Installing a plugin runs its code with this machine's
   privileges" appears where the install happens.
10. **Deletion is part of the design.** Every addition names what it replaces. The default answer
    to "and also" is no.
11. **Measured, not argued.** Contrast and type are a Rust test for the shared token contract; the
    local page's palette is not in that contract yet (the independent a11y audit measures the drawn
    pairs directly: 0 contrast failures across its 18 states; extending the token contract is a
    pending follow-up in the status doc). Landing is `scripts/layout-gate.mjs`. The local page's
    current visual evidence is the fixture capture at 1200×800 and 760 narrow (onboarding, the six
    Machine tabs, the four Fleet pages, group panel, out-of-sync/Retry) and the local-origin
    browser gate (`device/console-page/web/scripts/gate-local.mjs`, run by the page's `gate:local`
    script in CI's `console-web` job; a `--device-bin` real-device leg also runs against a built
    local-role `summrise-device`). The real-process `group_e2e` covers the group path, and the
    hostless acceptance record (slice 5) is the group gate before the candidate is accepted; a real
    joined-group browser run is canary work. The old five-surface screenshot and legacy gate
    scripts are retired with the hub page and are not current proof; there is no in-repo screenshot
    tool yet — the capture script is evidence tooling outside the repo. The six Machine tabs and
    four Fleet pages are pinned by
    `device/console-page/web/src/local/localRoutes.test.ts` and
    `device/console-page/web/src/local/LocalApp.test.tsx`. A change that moves a page nobody meant
    to touch is a finding.
12. **One destination, one question.** A destination answers exactly one question its operator
    arrived with, and its name is that question: Terminal asks what this machine is executing and
    how to take over, Screen what it is displaying, Files what is on its disk, Runs what it has
    executed, Tools what it can do and how to call it, Machine how it is running and what needs
    fixing; when joined, Overview asks what the group is doing, Machines which machines are in it,
    Activity what happened in the group, and Access who may connect and how. If a sentence cannot
    state a destination's task, it is a section of another destination, not a destination. A
    destination that needs two sentences is two destinations, the count does not grow without a
    deletion (rule 10), and the number of tabs is a consequence of this rule, not a target. The
    Machine workspace holds six tabs (Terminal, Screen, Files, Runs, Tools, Machine); Fleet holds
    four destinations (Overview, Machines, Activity, Access) only while joined. The list and the
    counts are pinned in `device/console-page/web/src/local/localRoutes.test.ts` and the shell
    labels in `device/console-page/web/src/local/LocalApp.test.tsx`.
13. **A common task is three steps.** From the destination where a common task starts to the
    result the operator wanted, the count is at most three actions: one to open, one to choose,
    one to confirm. Typing is not a step but submitting is, a sheet is the step that opened it,
    and a jump to another destination is a step.
14. **One intention, one path.** A task has exactly one way in, and the path is one of three
    shapes: finish in place, expand in place (sheet, drawer, inline), or jump to a destination
    that offers a one-click return. A second path to the same task is deleted, not documented; a
    legacy address may resolve to the canonical one, but it is never a second control on screen.
    `device/console-page/web/src/surfaceLinkWasm.test.ts` holds the canonical address round-trip.
15. **White ground.** The page is white: `#ffffff` ground, ink `#121214`, orange accent `#e8590c`,
    neutral lines and `#fafafa` surfaces. Structure, hierarchy and components are redesigned on
    that palette; it is not recoloured. No beige, no new brand tint, no dark mode.
16. **The page is local; there is no sign-in.** The operator page is served on loopback by this
    machine and gated to its own origin; the local OS account is the operator boundary. There is
    no sign-in page, operator token, operator session cookie, public console origin or vendor cloud
    in the runtime path. Tokens shown on the page are AI-client credentials, never an operator
    login.
17. **The group is a layer, not a second product.** One page and one rail: Machine's six tabs
    always; Fleet's four destinations only while joined. Group facts live on the page (chip,
    footer, panel, Overview, Access), not in a destination of their own. The local page never reads
    the fleet when not joined; a failed group read never blanks a local tab, and a group state that
    is out of sync or does not answer becomes a named state or error with Retry — never an
    unbounded "Reading the fleet…" skeleton. The page calls a target directly; it never opens
    `/mcp/all` and never uses an AI token.
18. **The desktop shell stays the OS's.** The main window uses the native Windows titlebar — drag,
    minimise, maximise, close and resize are the OS's, and page content starts below the caption
    area; no page-drawn caption or hidden-titlebar overlay. The tray is minimal — Open Summrise ·
    New ▸ (New Terminal, New SSH Connection…, New Serial Connection…, New Browser Session…) ·
    Check for updates… · Quit Summrise — with `Summrise <version> · <group state> · <health>` in the
    tooltip, where the group state is `Local`, `Group: <name>`, `Group: <name> (out of sync)` or
    `Group: <name> (recovery needed)`; About, version, diagnostics and data folder live in the
    application menu. The
    final brand mark ships on tray, taskbar, executable, shortcuts, installer and landing favicon.

## How we know it works

Numbers read from the world, not from the repository:

- minutes and steps from a clean machine to a first successful MCP call, alone and in a group;
- share of sessions that end with a recorded call rather than an unattributed action;
- plugin installs that reach a healthy `tools/list`, and the time to get there;
- calls that needed the operator to take over, and whether the takeover worked;
- install and upgrade success on a real machine, and incidents within 24 h of an upgrade;
- how many devices run the current release, and how many can say what they run;
- audit completeness: calls that left a row, and calls that did not — including group calls that
  left both a caller and a target row;
- remote MCP calls that answer inside their deadline class or return a structured timeout/cancel —
  never a gateway failure while the tool keeps running — with `runs.*` surviving the 640 s caller
  floor or returning an async run id, and a page that stops and backs off on a foreign session;
- local-only pages that reach a first call with no group and no network, and group pages that keep
  cached group facts and show out of sync while a peer is unreachable, then recover when it comes
  back.

The free path stays free, and no process listens on a non-loopback socket on a development box; a
group member's backend listens only on loopback and the operator-configured mesh endpoints, never a
public listener.

## Where the words live

- **This file** — the product, its model, its pillars, its surfaces and its rules.
- `docs/design/2026-12-18-hostless-group-architecture.md` — the approved hostless architecture
  (operator decisions 2026-12-18): fenced group state, direct peer MCP, anchors and migration.
- `docs/design/2026-12-17-local-first-group-architecture.md` — the local page shape and product
  rules; its fixed-host parts are superseded by the 2026-12-18 design and kept as history.
- `docs/design/2026-12-17-local-first-acceptance.md` — the 44-row A–I operator acceptance checklist
  for the 2.2.0 canary; its host-shaped rows (GRP, ROL, MCP, OFF, UPG and v1) are superseded by the
  hostless acceptance record before the hostless candidate is accepted.
- `docs/design/2026-12-17-local-first-status.md` — the living handoff: what is landed in the
  working tree, what is in progress, open defects and the confirmed 2.2.0 canary boundaries.
- `device/console-page/web/src/local/localRoutes.test.ts` and
  `device/console-page/web/src/local/LocalApp.test.tsx` — the local page's six Machine tabs, four
  Fleet pages, route table and shell.
- Historical records — the 2026-11-02 capability-hub design (the capability model, plugin contract
  and tool catalogue this architecture builds on), earlier designs, loop specs/plans and old
  release notes — are kept in git history, not as current links.
- `landing/` — the public page, distribution and marketing only; English in
  `landing/public/index.html`, Chinese in the hashed `assets/lang-zh.js` under
  `landing/public/assets/`, both checked by `landing/check.mjs`.
- `scripts/check-hostless-copy.mjs` — the copy ban-list gate: retired host-shaped wording must not
  return to the product statement, README, quickstart, client/architecture docs or landing copy.
- `README.md`, `docs/QUICKSTART.md`, `docs/CONNECT-MCP.md`, `docs/PLUGINS.md` — how to install,
  connect and write a plugin.
- `device/console-page/web/` — the React page; `device/console-page/` — the embedded static role
  the device entry serves.

When the story changes, it changes here first; everything else points at it.
