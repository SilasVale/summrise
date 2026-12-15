# Final architecture and delivery: console as a role, Electron as the shell (2026-12-15)

Status: design of record for the delivery. This revision (20:25) applies the
"just right" simplification: size the architecture to the product statement —
one operator, a handful of real machines — reuse what is built and tested,
delete rather than port. Operator rulings of 2026-12-15: go **directly** to the
final architecture, with no intermediate or dual-track form as an end state;
the Lead holds interpretation and decision authority; history may be deleted
where the end state does not need it; the final product must actually be
delivered. This supersedes the 19:25 "freeze C5 and ship the current
architecture" proposal (withdrawn) and ratifies C1
(`2026-12-13-console-role-c-design.md`) and C5
(`2026-12-13-console-binary-retirement-design.md`) with the explicit
supersessions in §2.4.

End state in one line: **one hub role (the public origin + the control home),
local entries that are loopback-only and local scope, one embedded page, one
data plane, one record, one Electron shell, one signed release**.

Diagram: `docs/design/assets/final-architecture-2026-12-15.png` (the HTML
source beside it regenerates the board).

## 1. End state (what ships)

### 1.1 What runs

- **`summrise-device` — the hub role.** One designated device in the workspace
  runs the hub: the **entry role** (the single public origin, the operator page,
  browser identity, ingress), the **control role** (directory, router, minting,
  enrollment, tokens, epoch subkey — §1.4) and its local runtime (capabilities,
  one MCP door, the plugin host, its journal, its loopback local entry).
- **`summrise-device` — node role.** Every other machine in the fleet runs the
  same binary as a node: local capabilities, one local MCP door, the plugin
  host, its journal/audit, its **local entry** (loopback only, local scope —
  §1.2), and offline verification against the pinned root. A node never proxies
  another device and never hosts control.
- **`summrise-launch`** — the supervisor and only writer of the app binary.
- **`SummriseDesktop`** (Electron, `device/desktop-electron`, with
  `desktop\resources\app.asar`) plus **`summrise-helper.exe`** — the one
  desktop shell on Windows and the one helper, owned by the shell. The shell
  is the operator's desktop surface; it can run on the hub or on any machine.
- **Mesh infrastructure binaries** — broker, relay, STUN and the signed address
  book, standalone, operated on the operator's always-on host.
- **A static release mirror** — installers, release pointers and `SHA256SUMS`;
  no process.
- **No `summrise-console` binary, crate, service, scheduled task, systemd unit
  or deploy template.** No Rust shell UI. No gated Ops workspace, ops routes or
  `/ops/frames`. No signed page-directory service or page-only deploy path.
  The page is not a separate product; the console is a role the hub device
  plays.

### 1.2 One origin: the hub's entry; local entries are local scope

- A workspace designates **exactly one hub device**. The hub's entry is the
  **only public origin** and the only cross-device forwarder. Any device can be
  designated the hub (a role, not a binary); moving the hub is a deliberate
  procedure recorded in the deployment taskbook — control store and custody
  material move, ingress re-points, devices are re-verified. There is no live
  replication and no second control truth (B6).
- The page is the existing `summrise-console-page` crate built from
  `device/console-page/web/dist/index.html` and **embedded in the device
  binary** (`include_str!`). The hub entry serves it at the public origin; a
  node's loopback entry serves the same page in **local scope**.
- **Local scope:** a loopback local entry operates that machine only — its
  local MCP door, capabilities, journal, terminal and screen. It has no fleet
  view, no aggregate, no cross-device proxy, no token store, no control role;
  fleet and control surfaces are hub-only and a local entry points the operator
  to the hub origin. Its operator proof follows the local-workspace trust
  boundary; a local entry never mints assertions or tokens, never enrolls,
  revokes or issues grants, and never reaches another device.
- **Embedded page only.** The signed page-directory override (page subkey
  certificate + manifest + epoch floor), `SUMMRISE_CONSOLE_PAGE_DIR`, page-only
  deploy/hot reload and the B5 signing producer are **deleted**. A page change
  ships in the signed device release; the device artifact (and the installer
  that carries it) is the page of record. This supersedes C1 duty 1, C2 and B5
  (§2.4): the page is one HTML, a second signing root plus mutable directory
  was net complexity with no producer, and device updates are already the
  routine signed path.
- **Browser identity** is the portable principal assertion exchanged at the
  hub entry (C1 duty 2, C4, C5c-1/2): the entry holds its own browser session;
  there is no console session store, no `sessions.json`, no `/next` login-link
  redeem, no Access silent mint. The Access page stays; silent sign-in retires
  (C5c-4).
- The Electron shell's main window loads the hub's public origin; when the hub
  is unreachable it falls back to the local loopback entry on its own machine
  (local scope). There is no separate remote-console window (G7 is resolved by
  the architecture).

### 1.3 One data plane: entry → mesh → target

- **Only the hub entry forwards across devices.** MCP calls, aggregate/fleet
  calls, `/events` and terminal streams travel **hub entry → mesh → target** as
  the only cross-device path. Local MCP calls on a device stay on that device's
  local door.
- A `RouteGrant` is a routing fact, never an authorization: the hub entry
  verifies the caller, writes **one ingress row** and forwards; the target runs
  the one `remote::admit`/`authorize` pass and writes the **one authorization +
  audit begin/end pair**. The entry is never an authorization point.
- **Aggregate/fleet calls** resolve at the hub entry from the token scope and
  the local directory and fan out over the mesh; each target admits, authorizes
  and audits its own part; the entry shapes/merges results. There is **no
  cross-entry `aggregate.plan`**, no federation resolution protocol and no
  fleet resolution on a node (supersedes the S4 rev-3 plan machinery, §2.4).
- The **Ops surface is retired entirely**: the Ops workspace tree, ops unary
  routes, `/ops/frames`, the frames relay/upstream and the ops modules are
  deleted. Streams are `/events` and the terminal stream only; S3's scope
  shrinks accordingly (supersedes S5's kept `/ops/frames` viewer, §2.4).
- `SUMMRISE_P6_CUTOVER`, `ROUTE_ISSUER_AVAILABLE`, `SUMMRISE_P4_ROUTER`, the
  entry/dial/mesh opt-in flags (`SUMMRISE_P5_ENTRY`, `SUMMRISE_P5_DIAL`,
  `SUMMRISE_P5_MESH`, `SUMMRISE_C1_VERIFY`) and the `legacy`/`shadow`/`cutover`
  staging are deleted: the mesh path is the only path, not a stage. The console
  relay (`channels/*`, proxy/stream handlers, ops mux), the device console
  channel and the legacy frames-only grant go with them.

### 1.4 One control home and custody: the hub's control role

- The hub device's **control role** hosts the workspace's service directory and
  registrations, the router that issues `RouteGrant`s, principal-assertion and
  grant minting, enrollment-code issuance and credential signing, and the
  permanent-token store (hash-only). One workspace has one control home and no
  replica; no central `devices.json`, `codes.json`, token store, presence clock
  or session store survives in another process (B3, B6).
- **Custody (B1, ratified):** the workspace root stays offline with the
  operator and only certifies epoch subkeys (and replaces itself in a disaster
  ceremony). The control role signs routine facts with a revocable epoch subkey
  whose certificate chains to the root pinned in every device build. Rotation
  is a new epoch subkey plus a raised accepted floor; a compromised subkey is
  retired the same way. The root never lives on a device, in a console, or in
  an always-on service.
- A node verifies grants and assertions **offline against the pinned root**;
  revocation is the epoch floor and its propagation bound is documented and
  tested on every door. While the hub is unreachable, existing grants and
  assertions keep working; mint, enroll and revoke return a typed refusal until
  it is reachable. A node never mints.
- **Presence** is rendezvous freshness plus mesh session path state — never a
  central clock. The signed address book stays address-only (no service names,
  no workspace facts).
- Wire shapes (bearer, grant, assertion, enrollment) are unchanged, so existing
  clients and tokens keep working through the cutover and the hub's control
  store is the migration target for the console's workspace state.

### 1.5 Record

- Each device's journal/audit remains the authority for its own rows. The hub
  entry aggregates fleet views by fanning journal reads out over the mesh and
  merging with the existing merge rules; a local entry reads its own journal
  only. The console's central audit store (`audit.db`, `denials.db`) deletes
  with the crate. The audit export stream stays.
- One authorization + one audit begin/end pair per call, whichever door it
  arrives through, is the non-negotiable invariant. The hub entry writes one
  ingress row per forwarded attempt and no authorization row.

### 1.6 Shell: Electron is the desktop shell

- Electron is the one desktop surface; the Rust shell UI (`device/shell`), its
  `--panel` fallback, the WebView2 bootstrapper and any standing dual-shell
  path are retired. `summrise-helper.exe` stays and is owned solely by the
  Electron shell (the helper ownership fix, G3, is part of the switch).
- The installer, launcher, Run key, shortcut, start-shell task and update path
  point at Electron. The main window loads the hub origin with the local
  loopback fallback of §1.2; there is no separate remote-console window.
- Window state/zoom persistence, `--self-check`/`--check-window` equivalence,
  shortcuts/session deep-link (G8), version injection (G10), installer/
  launcher/autostart (G1) and the desktop CI gate (G11) are Electron's.
  `docs/PRODUCT.md`'s "Not an Electron/npm runtime" paragraph and the matching
  shell paragraphs in ARCHITECTURE/OPERATIONS/RELEASE are superseded and
  rewritten with this design.
- The Rust policy crates (`summrise-shell-policy`, `summrise-url-policy`) the
  Electron shell consumes remain; the Rust shell UI and its asset/probe residue
  do not.

### 1.7 Deployment topology

- The public operator origin (`https://console.saisi.online` or a successor
  recorded in the deployment taskbook) is a TLS reverse proxy in front of the
  **hub device's loopback entry** on the always-on host. No console service,
  task or systemd unit is deployed on any host.
- The same public host serves the static release mirror; the retired console
  `/installer` route and its facts are replaced by the mirror and the
  launcher/updater's signed release document.
- The hub host also operates the standalone mesh infrastructure binaries (B4)
  and the hub's supervision. A node on another machine joins the workspace
  (enrollment) and reaches other devices only over the mesh through the hub
  entry; its own entry is loopback-only.
- The installer installs `summrise-device.exe`, `summrise-launch.exe`,
  `SummriseDesktop.exe` + `desktop\`, and `summrise-helper.exe`, and registers
  the device service and Electron autostart only. It registers no
  `SummriseConsole` service, no WebView2 dependency, and installs no page
  directory.
- The cutover migrates the existing workspace state (tokens, device
  registrations, grants, revocations, service directory) from the console store
  to the hub control store with a before/after inventory; an existing token
  keeps working against the hub origin. The old console host/process and its
  ingress are retired (not left running). The deployment taskbook records exact
  hosts/hostnames/ports, task names, asset list, migration steps, deploy
  commands, verification and rollback rehearsal; rollback is redeploying the
  previous signed release (for the first final-architecture release, the last
  signed 2.0.x artifact set and its recorded deploy procedure), never a
  retained dual implementation.

### 1.8 Deleted, kept, rewritten

| Deleted (with the slice named in §3) | Kept |
|---|---|
| `device/console` crate + binary + `SummriseConsole` service; all console routes (61 mounts + mint), session/login-link stores, `channels/*`, relay/ops handlers, central audit/denial stores, page mount/glue, embedded-default flags | `device/device` (hub entry + control role + node runtime), `device/launch`, `device/desktop-electron`, helper, `device/mesh` infra bins, `device/console-page` (page role, embedded), `device/console-logic`, `device/core`, `device/protocol`, `device/record`, `device/bus`, `device/plugin-*`, `device/release`, `device/installer`, `device/run-limits`, `device/ui`, `device/activity-contract`, `device/kiln` |
| Signed page directory override + page subkey/manifest/epoch chain + B5 producer + page-only deploy path + `SUMMRISE_CONSOLE_PAGE_DIR`/page-host glue | Embedded page served from the signed device artifact; the existing page build and freshness gates (`build-web.sh --check`, console-logic/xtask) |
| Ops surface: Ops workspace tree, ops unary routes, `/ops/frames`, frames relay/upstream, ops modules, `opsFlag` residue | The five surfaces (Overview, Machines, Activity, Access, Device) and the gated Ops workspace's retirement as already staged in `integration/stage1` |
| Rust shell UI (`device/shell`), `--panel` fallback, WebView2 bootstrapper, Rust-shell policy wasm probe residue | `summrise-helper.exe`; the Rust policy crates the Electron shell consumes; `device/launch`'s `--start-shell` path (now starting Electron) |
| Entry/dial/mesh/cutover/route flags in §1.3; legacy frames-only grant; loopback panel token; cross-entry `aggregate.plan`; TS copies of migrated pure decisions (per family) | Bearer/grant/assertion/enrollment wire shapes; offline verification; workspace model (`Open`/`Strict`, grants, workspace isolation); token scope; the record; aggregate/fleet semantics at the hub entry |
| `docs/CONSOLE-ROUTES.md` and console deploy templates/scripts (`deploy-console*`, `stage-console-deploy.bash`, console systemd/task facts); stale console deploy/route docs; console-only dev stories and tests | `docs/PRODUCT.md` (rewritten shell paragraph), ARCHITECTURE (console-as-role, hub/local entries), OPERATIONS, ENVIRONMENT, MAINTENANCE, RELEASE/RELEASE-FINALIZE (updated release/asset list and deploy step), CONNECT-MCP/mcp-endpoint (hub origin), ux-quality-bar, landing gates |
| Dual-shell/console-process test fixtures and assertions that exercised a console process | Two-device mesh fixture (hub entry → node), device-origin browser/destructive/motion gates, Windows lifecycle suite, all existing cargo/node gates |

## 2. Rulings

### 2.1 Architecture rulings

- **B1 — custody (ratified):** operator-held root offline; revocable epoch
  subkey at the hub's control role; devices pin the root; root only certifies
  subkeys or replaces itself; rotation = new epoch + raised floor; revocation
  = epoch floor; stale-epoch refusal must be demonstrated on every door.
- **B2 — entry exposure:** the entry binds loopback by default. The hub's public
  origin exists only as an explicit deployment choice: TLS reverse proxy in
  front of the loopback entry + host gate + assertion; local entries are
  loopback-only. No unauthenticated public entry, ever. The entry-exposure
  audit is a stop condition.
- **B3 — token store and offline behaviour:** the hub's control role is the one
  control home per workspace: token store (hash-only), enrollment/registry
  facts, directory, router and the epoch subkey; no replica and no second
  authorization truth. Existing grants/assertions verify offline and calls
  continue when the hub is unreachable; mint/enroll/revoke return a typed
  refusal until it is reachable. Revocation is the epoch floor; its
  propagation bound is documented and tested.
- **B4 — broker/relay operation:** standalone mesh infrastructure binaries on
  the operator's always-on host(s); never hosted inside a console; relays see
  ciphertext only; deployed through the release channel; self-hosting stays
  possible.
- **B5 — retracted (signed page dist):** there is no signed page-directory
  chain, no B5 signing producer, and no page-only deploy. The embedded page is
  the only page and ships with the signed device release (§1.2).
- **B6 — hub role:** one workspace has exactly one hub device holding the
  public origin and the control home; any device can be designated; moving the
  hub is a deliberate, recorded procedure (no live replication, no automatic
  failover). Local entries are loopback-only and local scope. There is no
  cross-entry fleet resolution or proxying. If the hub is down, remote access
  and fleet operations stop while each machine's local entry keeps working.
- **Access (C5c-4):** the Access page stays; the silent Access sign-in
  (`GET /next` minting Admin/OWNER) retires with the console session.
- **No intermediate form:** every slice deletes the old path in the same
  slice; rollback is redeploying the previous signed release, never a retained
  dual implementation. No public release of an intermediate-architecture
  version: the next version is the final architecture. Push, deployment,
  device upgrades and publishing are permitted (the earlier "no push / no
  deploy / no upgrade / no publish" lines were loop-charter only), and follow
  the canary-first, evidence-recorded procedure in
  `RELEASE.md`/`RELEASE-FINALIZE.md`.

### 2.2 "Just right" — the cuts this design makes

- **Size to the product statement** (one operator, a handful of real
  machines): cut anything that only serves a hypothetical second product — a
  second public origin, a signed page-directory product, an ops console, a
  cross-entry resolution federation, extra shells or transports.
- **Reuse what is built and tested:** the mesh transport (broker/relay/STUN,
  pinned identities, RouteGrant), the entry door, the page and its wasm/xtask
  gates, the custody/subkey wire, the Electron restore branch and window
  state, the release tooling. Do not rewrite them for style.
- **Delete rather than port:** console routes/stores/relay/channel, Ops,
  page-directory chain, Rust shell UI, staging flags and legacy/shadow
  cutovers are removed with their consumers; no compatibility shim, shadow
  path or emulation mode is kept.
- **One of each:** one public origin (the hub's entry), one data plane
  (entry → mesh → target), one control home (the hub's control role), one
  record (each device's journal; hub fan-out), one shell (Electron), one signed
  release (device + launch + Electron + helper + embedded page together).
- **Not in this delivery:** rewriting the mesh transport or the page/wasm
  pipeline; hub replication or high availability; page-only deploy;
  multi-tenant/teams/SSO; console emulation; a second shell or a second
  transport; an app-store/plugin marketplace; new console-logic features.
  Windows is the acceptance target; macOS/Linux Electron builds follow the
  existing packaging unless they block delivery.

### 2.3 Gate, review and order

- A slice lands on `main` only after its tests, an independent review and a
  low-load gate certification with evidence. Heavy gates and browser gates run
  one at a time through the recorded resource guard; the final gate set is run
  on the final `main` at low load (§3 M6).
- `main` has one writer at a time; Stage4 lands into `integration/stage1` under
  its single executor, is independently verified, passes the final stage1 gate
  set, and then merges to `main` as M0. C5/Electron slices are rebased on the
  resulting `main` (or land in dependency order with the same gate rule).

### 2.4 Supersessions relative to C1/C2/C5 and the earlier slice designs

| Earlier design | Decision of this document | Why |
|---|---|---|
| C1 duty 1 "signed page directory default, embedded default retired"; C2; B5 | Embedded page is the only page; signed directory/subkey/manifest/epoch chain, override, page-only deploy and the B5 producer are deleted; the page ships with the signed device release | One HTML; a second signing root and mutable page dir were complexity with no producer; routine device releases are signed; page-only deploy is not a product requirement |
| C1 "any device's entry serves the page and proxies the others; the operator may open any entry" | One hub role per workspace = public origin + control home; local entries are loopback-only and local scope; no cross-entry fleet resolution/proxy | One origin, one session story, one control home; matches "console from anywhere, the local page on the machine"; removes fleet proxy/token/plan work from every node |
| C5a S4 rev 3 cross-entry `aggregate.plan`, federation resolution kinds, Q11–Q13 | Aggregate/fleet resolves at the hub entry from the local directory + token scope and fans out; no plan protocol; the slim S4 design is re-scoped to this | The hub holds the directory and token store; a federation protocol exists only to serve non-hub entries |
| C5a S5 Q1/Q9/Q10 (keeping `/ops/frames` and the Ops viewer) | Ops is fully retired: no Ops workspace, ops routes, `/ops/frames`, frames relay or ops modules; S3 streams = `/events` + terminal | Ops is operator-internal diagnostics outside the five surfaces; a frames viewer without Ops is a stream and code for no product surface |
| C5c-3 taskbook page-dir + manifest stamp work | Re-scoped to origin-of-record cutover: devices serve the embedded page, the console stops mounting the page and serves no page; identity/pages move to the entry. Page-dir/manifest work is dropped | Follows the embedded-page decision |
| C5c-4 Access page stays; silent Access sign-in retires | Unchanged, adopted | Operator ruling |
| C5b B3 control home, custody B1 | Adopted as the hub's control role (B6) | One control home, co-located with the one public origin |

C5a S4/S5 designs and taskbooks are being revised slim to this document; where
older text conflicts with §1, this document wins. The C5c-0 red fixture, the
C5c-1/2 exchange/login-code work and C5c-5/C5c-6 are adopted under the hub and
embedded-page shape.

## 3. Direct path and delivery milestones

Parallel slices land in dependency order; each lands on `main` only after its
tests, independent review and the low-load gate certification.

- **M0 — integration base.** Stage4 is at 18/18 (`integration/stage1` =
  `9ef2163e`): independently verify steps 14–18 (structure, patch-id,
  regressions, rebuilt assets), run the final stage1 gate set at low load
  (typecheck, full vitest, `build-web.sh --check`, console-logic/xtask, browser
  gate, destructive, motion with the 6-tab fixture fix, layout), then land
  `stage1 → main`. Exit: clean `main` with the integrated page/asset base and
  green gates.
- **M1 — control and custody leave the console; the hub role exists.** C5b
  remaining: M3a control-role core, M3b control door/serving (the hub entry's
  control surfaces; from M3a's finding that the serving slice was outside its
  file list), Step7 assertion gate, helper convergence, M4 subkey/custody, M5
  enroll/grant/route-revoke; C5c-0 red fixture, C5c-4 identity default; hub
  role designation/config and local-scope entry auth/default (B6); C5c-3
  re-scoped origin-of-record cutover (devices serve the embedded page, the
  console stops mounting it). Exit: a hub device with the control role;
  enroll-second-device + mint + cross-device call + revoke (epoch bump ⇒ stale
  refused) with no console process; the page origin cutover proven; Access
  default implemented.
- **M2 — data plane leaves the console.** C5a S2a route key; S3 `/events` +
  terminal mesh streams (no `/ops/frames`); slim S4 aggregate at the hub entry;
  slim S5 deletion of the console F/G/I routes, `channels/*`, console mcp/
  aggregate/ops modules, frames relay, legacy frames-only grant; mesh call/
  stream defaults; delete the staging flags of §1.3. Exit: two-device
  mesh-only fixture — page from the hub entry, call to the node over mesh,
  exactly one audit pair at the node; no console proxy/stream/ops/mcp handler
  or device console channel in-tree; no Ops surface or `/ops/frames`.
- **M3 — page and identity leave the console.** C2 re-scoped: embedded page
  only, entry serves it, local-scope entries, assertion-default identity, page
  directory override/page-subkey chain/B5/flags deleted; C5c-1 exchange
  minting, C5c-2 login-code custody, C5c-5 console session/page glue/
  `sessions.json`/`/next` deleted, C5c-6 device-origin browser-gate leg. Exit:
  sign-in → page → call flow with no console process; `gate:browser` PASS
  against the hub device origin at low load; no `sessions.json`; local
  fallback (hub unreachable → local loopback entry, local scope) proven; no
  page-directory override exists.
- **M4 — console deleted; deployment switched.** C5d: delete `device/console`
  crate/binary, watchdog/service pieces, console routes and stores, install
  route and catalogue facts; audit fan-out and journal merge proven. C5e:
  deployment surfaces — Windows task, systemd/templates, deploy scripts, CI
  console line, installer console service; public origin → hub device entry on
  the always-on host + static release mirror + mesh infra; state migration from
  the console store to the hub control store; release tooling/asset list
  updated; docs rewritten (`ARCHITECTURE`, `PRODUCT`, `OPERATIONS`,
  `ENVIRONMENT`, `MAINTENANCE`, `RELEASE`, `RELEASE-FINALIZE`, `CONNECT-MCP`,
  `mcp-endpoint`, `ux-quality-bar`; `CONSOLE-ROUTES.md` deleted; stale console
  docs deleted). Exit: workspace builds with the console crate absent;
  installer registers no console service and no WebView2; public origin and
  mirror served by the new topology; an existing token works against the hub
  origin; old console host/process retired; rollback path recorded and
  rehearsed.
- **M5 — Electron switch and Rust shell retirement.** P0: merge prep (restore
  branch, desktop CI gate, window state, gaps G8, tray/autostart, self-check/
  check-window; G7 resolved as §1.6). P1: launcher `shell_executable` →
  Electron; installer payload/Run/shortcut/autostart; remove WebView2;
  installer.yml build/sign/assemble/verify; finalize/verify asset names; helper
  single ownership (G3). Canary acceptance on a real Windows machine: install,
  autostart/tray, window state, sign-in at the hub entry, call to a second
  device over mesh with one audit pair, revoke, upgrade, rollback. P2: delete
  `device/shell` UI, `--panel`, WebView2/helper residue and any standing
  dual-shell path; docs say Electron. Exit: one shell, one helper owner, no
  Rust shell UI in the tree or installer.
- **M6 — final delivery.** On final `main`: full gates (cargo workspace CI line
  incl. Windows lifecycle, console-web typecheck/vitest/`build-web.sh --check`,
  browser gate against the hub device origin, destructive, motion, layout,
  xtask console-logic, doc gates) at low load with evidence; version bump and
  tag (proposed `2.1.0`); push; CI builds/signs the installer/asset set; publish
  canary; deploy the hub topology (entry device + release mirror + mesh infra)
  and migrate state; upgrade the operator hosts/devices (verify no console
  service/process/binary; old endpoints gone); real-machine acceptance;
  `verify-release.py` PASS; `RELEASE.md` record; rollback rehearsal or
  documented redeploy of the prior signed release; cleanup branches/worktrees/
  ledger/docs.

## 4. Delivery definition (done means delivered)

1. **Final architecture on `main`:** no console crate/binary/service/route/
   store/channel; no Rust shell UI; no Ops surface or `/ops/frames`; no signed
   page-directory chain or override; Electron is the start surface; the hub
   entry serves the embedded page at the public origin and local entries serve
   it loopback-only in local scope; data plane hub entry→mesh→target only;
   control/custody on the hub's control role; flags/legacy/dual paths deleted;
   docs match the tree.
2. **Gates green on final `main`:** the full gate set of M6, including the
   device-origin browser gate, destructive and motion gates, Windows lifecycle
   CI, `build-web.sh --check`, and the low-load certification record.
3. **Real-machine acceptance of the canary build:** on Windows, install and
   autostart/tray/window state, self-check/check-window, sign-in at the hub
   entry, a call to a second device over the mesh with exactly one audit pair,
   revoke/refusal, upgrade, and rollback drill; evidence retained.
4. **Published release:** signed installer/asset set on the public mirror,
   pointer published, `verify-release.py` PASS, `RELEASE.md` record, no
   console artifact in the asset list; origin served by the hub entry with no
   console service on any host; operator hosts/devices upgraded.
5. **No intermediate architecture shipped:** the released version is the end
   state; any earlier main state was not published as a version.
6. **Clean closeout:** branches/worktrees/ledger/docs cleaned; remaining
   carry-forwards (if any) explicit; rollback path proven.

## 5. Risks and stop conditions

- Any acceptance run showing two authorization rows, a missing target audit
  pair, or a call answered without target admission stops the slice.
- Custody/revocation: stale-epoch refusal must be demonstrated on every door;
  if a slice cannot, stop.
- Hub role: if a slice introduces a second control truth, a replica, a
  cross-entry fleet resolver or a second public origin, stop. If the hub is
  down, remote/fleet stops while local entries continue — do not "fix" that
  with implicit replication.
- Local scope: if a local loopback entry can mint/enroll/revoke, reach another
  device, or proxy the fleet, stop; its operator proof and scope checks must be
  tested.
- Audit continuity: the hub entry's fan-out must reproduce the joined view
  row-for-row before the central store is deleted; otherwise stop C5d.
- Entry exposure audit fails → stop until B2's bounds are enforced.
- Windows lifecycle red on CI → that slice does not merge.
- Page: if a deployed device's embedded page does not match the signed release
  artifact, or a page-directory override remains reachable, stop M3.
- Deployment host: the taskbook names the host and checks occupancy/ports of
  unrelated services before switching; no unrelated service is disturbed. TLS/
  ingress not proven → the public origin is not claimed done.
- Migration: before the old console store is retired, inventory tokens/devices/
  grants and prove an existing token works against the hub origin; a failed
  migration stops cutover and rolls back to the previous signed release.
- Electron real-machine acceptance or rollback drill red → no Electron switch,
  no Rust shell deletion.
- No hidden second transport, no widened frame cap, no weakened assertion, no
  tolerated dual path; if a slice needs one, stop and redesign.

## 6. Attribution

C1 (`2026-12-13-console-role-c-design.md`), C5
(`2026-12-13-console-binary-retirement-design.md`), B1
(`2026-12-14-c5b-custody-decision.md`), C5c
(`2026-12-14-c5c-execution-plan.md`), the Electron restore/switch/parity
assessments and the Lead rulings of 2026-12-15 underpin this design. Where they
disagree with this document on the end state, defer to the operator rulings of
2026-12-15 recorded in §2 and the delivery plan in §3; the explicit
supersessions are listed in §2.4.
