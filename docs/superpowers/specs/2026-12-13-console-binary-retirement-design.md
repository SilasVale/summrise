# C5 — retiring the console binary: execution design (2026-12-13)

Status: execution design for the C5 slice of
`2026-12-13-console-role-c-design.md` (C1). Baseline tree: main `468366ce`.
Every `file:line` was measured there. This document changes no code.

## 0. End state, stated once

When C5 completes, the repository contains **no console binary, no console
crate, and no console service surface**: `device/console` (package
`summrise-console`, `device/console/Cargo.toml:2`) is deleted, the CI cargo
line no longer builds it (`.github/workflows/ci.yml:83`), and no installer,
scheduled task, systemd unit, or deploy script starts it. The operator page,
the control plane and the data plane are served by device processes and by
mesh infrastructure binaries that never were the console (justified in §5).

Preconditions already in flight and not re-decided here: C2 page decoupling
(branch `feat/c2-page-decoupling`, ready), C3 shared-identity/mesh data
plane (in main), C4 cross-device routing/control plane (in flight). Each
inventory row below names the slice it waits on; a row whose prerequisite
has not landed is not startable, and §3 orders the work accordingly.

## 1. Responsibility inventory of the `summrise-console` binary

Twelve surfaces. "Destination" is one of: **device control role** (moves
into the device process's control/entry role), **mesh infra** (standalone
mesh binaries), or **delete** (the duty or its console form ceases).

| # | Surface | Measured anchor | Destination | Waits on |
|---|---|---|---|---|
| A | Binary + CLI lifecycle (`--setup`, `--p3-migrate snapshot\|rollback`, serve loop) | `main.rs:22-60` migrate switch; `setup.rs:1-14` never-overwrite setup; lib surface `lib.rs:56-65` | **Delete** with the crate; setup duties that remain (first-boot secrets) belong to the device control role's enrollment fact, designed in C4 | C4, C5d |
| B | Page hosting glue (stamp, page-dir override, operator gate over `/events`) | `http/page_host.rs:76-103` build; gate `:115-131`; page role itself is the separate `summrise-console-page` crate (`lib.rs:1-12` of that crate) | **Device entry role**; the crate survives (§5), this glue deletes | C2 (done, ready) |
| C | Operator session + login link (`/auth`, `/session`, `/logout`, `/next`, `--login-link` codes) | routes `http/console.rs:232-239`; session store `auth.rs:3-10`; entry exchange reuses these handlers (`entry.rs:1-16`) | **Delete**; browser identity is the principal assertion verified at the entry (`device/device/src/entry/auth.rs`) | C4 (minting custody, B1) |
| D | Enrollment + device registry + workspace/member administration (`/enroll*`, `/devices*`, `/workspace*`, `/members*`, `/join`) | routes `console.rs:240-323`; stores `devices.rs:11-19`, codes/tokens/connections per `lib.rs:7-10`; credential signing `control_plane.rs:27-46` | **Device control role**; central `devices.json`/`codes.json` stores delete with the crate | C4 |
| E | Token & grant minting (`/grants`, `/tokens*`, `/principal/assertion` mint, frames grant) | routes `console.rs:273-278,401`; mint `assertion.rs:134-213`; grant sign `grants.rs:98-141`; key custody `config.rs:773` load | **Device control role** under B1 custody (root at operator holder, revocable epoch subkey at control); bearer/grant/assertion wire shapes unchanged (§4) | C4 + B1 ruling |
| F | MCP data plane (`/mcp`, `/mcp/all`, `/mcp/:id`) | routes `console.rs:324-326`; proxy forward leg `channels/request.rs:3`; aggregate resolution `http/aggregate_resolution.rs:288` | **Mesh via entry device**; console proxy routes delete | C3 (mesh call semantics) |
| G | Device channel (one outbound WS per device: calls, presence, service registration, subscriptions) | `channels.rs:1-40` contract; registration `channels/status.rs:52`, `serve/read.rs:90` | **Delete**; replaced by mesh sessions + protocol directory announcements | C3 + C4 |
| H | Directory & router serving (service registry, resolve, signed route grants, peer door) | `directory.rs:1-11`; `router.rs:1-11,376`; peer answers `entry.rs:596`, `http/workspace.rs:831-890`; route `/peer/resolve` `console.rs:305` | **Device control role** issues; entry verifies and dials (pattern live at `device/device/src/entry/browser.rs:1-10`) | C4 |
| I | Frames/ops relay (`/ops/*` family, terminal stream, frames upstream) | routes `console.rs:387-395`; upstream type `config.rs:84-97`; stream `http/terminal_stream.rs:204`; ops modules `ops/{frames,frames_pack,query,events,capability,heartbeat,replay,health,takeover}.rs` | **Mesh via entry device** (C3 stream frames); console relay + upstream-grant form delete | C3 |
| J | Audit aggregation + journal fan-out (`/audit*`, `/journal/*`, `/denials`, export) | routes `console.rs:335-380`; join `http/audit.rs:489`; journal read leg `http/audit.rs:871,1243`; stores `audit.db`/`denials.db` (`lib.rs:8-10`) | **Entry device** aggregates by fan-out; central console audit store deletes; each device journal remains its rows' authority | C3 + C4 |
| K | Mesh status/broker coupling (`/mesh`, `/fleet/:id/mesh` readiness probes; broker hosted in tests/entry paths) | `console.rs:251-252`; broker router `device/mesh/src/broker.rs:251`; standalone bins `device/mesh/src/bin/summrise-broker.rs:241-247` | **Mesh infra binaries** (already standalone); console probe routes delete | C5e (ops ownership B4) |
| L | Installer facts/download route + fleet/tools catalogue reads | `console.rs:341-342,266,272`; catalogue `http/tools*` via `http.rs:87` | **Delete**; release distribution is the device updater's, catalogue reads move to directory-driven entry reads (C4) | C4 |

Route count measured: 61 `.route(...)` mounts in `http/console.rs` plus the
flag-gated mint route at `:401` — the full enumeration is
`docs/CONSOLE-ROUTES.md` (257 lines) and its `routes_doc` test; C5d deletes
both together (§3), never the doc alone.

Dependency fact that makes deletion mechanical: nothing outside
`device/console` consumes the `summrise_console` library (zero external
`summrise_console::` users measured); the device depends only on
`summrise-console-page` (`device/device/Cargo.toml:90`). Deletion is
therefore a crate removal plus internal moves, not a cross-crate surgery.

## 2. Slices (each ends shippable; rollback is redeploy-only)

Rollback rule inherited from C1 §3: redeploy the previous signed release.
Hash-only stores (`lib.rs:7-10`) are read by the prior release, so data
rollback needs no migration code. No slice ends with the old path retained
in-tree.

### C5a — data plane leaves the console (routes F, G, I)

- Moves: MCP calls, aggregate calls, terminal and frame streams run
  entry→mesh→target as the only path; console proxy/stream handlers and the
  device channel are deleted from the router in this slice's final commit.
- Gate: two-device fixture with **no console process** started: page from
  device A's entry, call to device B over mesh, B writes exactly one
  authorization + audit begin/end pair; `cargo test -p summrise-device`
  (entry + mesh suites) and `npm run gate:browser` green.
- Waits on: C3 mesh call semantics.

### C5b — control plane leaves the console (routes D, E-store, H)

- Moves: enrollment issuance, registry/directory store, router issuing,
  assertion/grant minting and the permanent-token store move to the device
  control role under B1 custody; console `/tokens*`, `/grants`,
  `/principal/assertion`, `/enroll*`, `/devices*`, `/workspace*`,
  `/members*`, `/join`, `/peer/resolve` handlers delete.
- Gate: enroll-second-device + mint + cross-device call + revoke (epoch
  bump ⇒ stale refused) scenario green with no console process; pre-C5
  permanent token and grant still verify (offline verify unchanged);
  `cargo test` workspace line (ci.yml:83 shape) green.
- Waits on: C4 + B1 custody ruling.

### C5c — page & identity leave the console (routes B-glue, C)

- Moves: console session store, `/auth` `/session` `/logout` `/next` and
  the entry exchange's console handlers delete; browser sign-in is the
  entry assertion exchange only; page served by device entries (C2).
- Gate: sign-in → page → call flow with no console process; `gate:browser`
  PASS against a device origin; no `sessions.json` is created anywhere.
- Waits on: C2 (ready) + C5b minting.

### C5d — binary and crate deletion (routes A, J-store, L)

- Moves: delete `device/console` whole crate; remove it from the workspace
  cargo test/clippy lines (ci.yml:83,154); delete `docs/CONSOLE-ROUTES.md`
  with its `routes_doc` test (the test dies with the crate's tests);
  delete `summrise-console` from every package list (e.g.
  `scripts/publish-canary.bash:180-185`).
- Gate: full CI `device` + `console-web` jobs green with the crate absent;
  `scripts/build-web.sh --check` green; two-device no-console fixture and
  browser gate re-run green on the deletion commit.
- Waits on: C5a + C5b + C5c.

### C5e — deployment surface removal (route K leftovers, service face)

- Moves: uninstall the `SummriseConsole` scheduled task (templates at
  `scripts/deploy-console.cmd.template:22-30` run the inverse);
  `packaging/linux/summrise-console-staging.service` deleted (the
  `summrise-device.service` unit beside it is the device's own and stays);
  `scripts/deploy-console-*`, `deploy-console-page.ps1.template`,
  `mirror-proof-console.sh`, `smoke-local.sh`'s console leg
  (`smoke-local.sh:31,228`) and `real-*-check.ps1` console references
  removed or repointed at device entries; `docs/OPERATIONS.md` console
  sections rewritten to the entry-door operating picture.
- Gate: deployment regression — fresh device install (Windows service via
  launch, Linux systemd, macOS launchd) brings up page + call with no
  console artifact anywhere on disk; mirror-proof successor (entry-origin
  proof) passes; `scripts/check.sh` green.
- Waits on: C5d + B4 (broker/relay operation ownership).

## 3. Invariants carried through every slice

One authorization + one audit pair per call at the target (C1 §4.1);
bearer/grant/assertion wire shapes unchanged (§4.3 there); offline
verification against pinned roots (§4.4); signed releases only (§4.5);
workspace isolation in directory/router refusals (C1 §4.6). A slice that
fails the no-console-process fixture gate does not merge, however green
unit suites are.

## 4. Risks and stop conditions

- **B1 custody slips C5b**: without the root/subkey ruling, minting has no
  lawful home; stop C5b, do not re-centralize on a "temporary" device.
- **Channel-dependent devices**: any device build that can only speak the
  console channel (surface G) blocks C5a for that fleet cohort; stop and
  ship the cohort update first — dual channel support is not retained.
- **Audit continuity**: if the no-console fixture cannot reproduce the
  joined audit view (surface J) row-for-row, stop C5d; the central store
  deletes only behind a proven fan-out.
- **Installer regression**: if a fresh signed install cannot reach a page
  and a call on Windows or Linux/systemd, stop C5e and fix deployment
  before deleting templates.

## 5. What legitimately survives (and why it is not the console binary)

- **`summrise-console-page` crate** — the page role (static page, icon,
  `/events` seam, manifest verifier). It holds no secret and no listener of
  its own (`device/console-page/src/lib.rs:1-12`); the device entry mounts
  it (`device/device/src/entry/door.rs:25,203`). It is a library the
  device role consumes, not a process or a service surface.
- **`summrise-broker` / `summrise-relay` binaries** (`device/mesh/src/bin/`)
  — mesh infrastructure: signed address book and ciphertext relay. They
  hold no operator credential, mint nothing, and are operated as infra
  (B4), like any relay; they predate and outlive the console.
- **`summrise-ui`** — shared token/style sheet consumed by the device
  panel as well as the (deleted) console tests
  (`device/device/Cargo.toml:16`); a style crate is not a service.
- **Device entry/control role inside `summrise-device`** — the role C
  creates; it is the device binary doing console-*role* work, which is the
  point of the migration.

## 6. Appendix: stores that delete with the crate

Measured in `device/console/src/lib.rs:7-10` and `auth.rs:6-10`: `devices.json`,
`codes.json`, `tokens.json`, `connections.json`, `login.code`, `sessions.json`,
plus SQLite `audit.db` / `denials.db` under the console data directory.
At C5d the operator exports any audit history still needed (the existing
`/audit/export` shape) before the data directory is retired; hash-only
stores contain no usable credential and need no secret migration (§3
rollback rule).
