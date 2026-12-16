# Console HTTP routes

The console's remaining HTTP surface, one row per method and path: **4 pairs over 4 paths** —
the 4 registered by the console's control role in `device/console/src/http/console.rs`
(`Console::control_route_table()`). The server-rendered Rust shell rows were removed; the React
page is the only operator surface.

**The console serves no page.** Since C5c-3 the device entry is the page origin: the entry serves
`/`, `/app`, the brand assets (`/favicon.ico`, `/assets/icon*.png`) and the `/events` stream, and it
owns `/next`. The console mounts none of them and answers every page-shaped path with a plain empty
404 — there is no page-shaped fallback redirect either (`device/console/src/http/middleware.rs`).
`device/console-page` is the embedded static page role the device links; the console does not link
it.

**The console keeps no browser session.** A browser signs in at the hub entry (`POST /auth`,
`GET /next`, `GET /session`, `POST /logout` on the entry's own rows), and the console trusts
nothing but the entry principal the entry verified and dispatched in-process. C5c-5 retired the
console's `/auth`, `/session`, `/logout` and `/join` rows together with `sessions.json`, the
`summrise_session` cookie, the CSRF-1 origin gate and the typed operator token; the console reads
no cookie, bearer or operator secret and answers those four paths with the closed 404.

This file is the map; the source is the contract. When a route is added, removed or re-gated,
change the router and this table together. [ARCHITECTURE.md](ARCHITECTURE.md) keeps the short
version and points here.

C3b of C5b M3b removed 34 control pairs over 30 paths from this surface: enrollment, registration,
grants, tokens, fleet, connections, static tools, workspace, members, peer resolution, mesh and the
principal-assertion mint now live in the control role (`summrise-control`,
`device/control/src/serve/`). S5 P2/P3 then retired the nine `/ops/*` rows, the console's three
`/mcp*` doors, the terminal stream, `/activity/shot` and `/fleet/:id/tools`. T4b retired the eight
console J rows (`/audit`, `/audit/export`, `/audit/source`, `/audit/day`, `/audit/join`,
`/journal/read`, `/journal/day`, `/denials`): the hub entry serves the seven J routes
(`device/device/src/entry/reads/`), `/denials` is retired, and the console mounts neither. C5c-5
then retired the four console session rows (`/auth`, `/session`, `/logout`, `/join`). This
document covers only what the console still mounts; the control role's routes, the hub entry's J
reads and the entry's own browser-session rows are their own contracts (see "Hub entry control
mount" below).

Scope: the **console** HTTP surface only. The device's own local server (MCP and the local page),
the enrollment and browse brokers and the mesh broker build their own axum routers and are covered
elsewhere ([mcp-endpoint.md](mcp-endpoint.md), [CONNECT-MCP.md](CONNECT-MCP.md)). The hub entry's
own `/mcp*` doors are also covered there; the console mounts none of them.

## Auth classes

Every row names the gate the request must pass. A handler that takes the `OperatorSession`
extractor is authenticated *before its body is read*.

| Class | What the caller presents | Decided by |
|---|---|---|
| `OperatorSession` | An entry principal the hub entry verified before dispatching in-process: the `EntryPrincipal` extension the entry's stream arm inserts. No header, cookie or route can produce it — no Access JWT, trusted-proxy or forwarded-user header is read, and the console keeps no session cookie or bearer to fall back to. | `OperatorSession` extractor → `Inner::identity_from` |
| `device token` | The channel token a machine received at enrollment (held in its registry hash, never re-served). | `AppState::device_authorized` inside the handler |
| `public` | Nothing. Diagnostics only; listed with their justification [below](#public-and-unauthenticated-routes). The page and its assets are the entry's, not the console's. | none |

## Routes

### Device channel (1)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| GET | `/devices/:id/channel` | `device token` | The machine's WebSocket channel; query carries `v` (version), `a`/`e` (last attempt), `n` (name). Device registration (`POST /devices`) is the control role's pre-auth route. | WebSocket upgrade (101); 401 JSON on a bad token |

The device channel is kept until S5 P4/C5d deletes it with the channel stack. After T4b it has no
remaining console wire consumer: the hub entry's `/audit/join`, `/journal/read` and `/journal/day`
reads go over the internal unary mesh read (`journal.get`, `journal.read`, `journal.day`), not the
console channel. The old Ops workspace, MCP doors, terminal stream, live tool catalogue and J reads
that once shared the channel are retired.

### Diagnostics and installer (3)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| GET | `/health` | public | Liveness for a supervisor or a person before any credential exists. | JSON `Health{status, devices, online, uptime_s, max_queued_frames, version, features{service_uri, assertion, resolve?}}` |
| GET | `/installer` | `OperatorSession` | Facts about the staged Windows installer the Add-a-machine flow offers. | JSON `{available:false}` or `{available, filename, version, size_bytes, sha256}` |
| GET | `/installer/download` | `OperatorSession` | The staged installer bytes as an attachment. | `application/octet-stream` `.exe`; JSON 404 `no_installer` if none |

## Public and unauthenticated routes

"Public" is a decision, not an omission. These routes answer without a credential, and each is
bounded in what it may say:

| Route | Why it is public | What it exposes |
|---|---|---|
| `GET /health` | A supervisor and a person need one route that answers before any credential has been presented. | Counts, liveness, uptime, version, queue high-water mark, the page capabilities it advertises (`service_uri` always; `assertion` while the mint is configured; `resolve` unless `SUMMRISE_P4_ROUTER=0`). No device details, no secrets. |

Everything else refuses an anonymous caller. The refusal is written to the denial log, never to
the operator's `audit.db`, so an unauthenticated caller cannot prune the audit history away.

## Retired routes

These paths left the console and are closed 404s (empty body, no `Location`, no `Set-Cookie`, no
`Allow`). Their owners, where they still exist, are elsewhere:

| Paths | Retired by | Where they live now |
|---|---|---|
| `/`, `/app`, `/favicon.ico`, `/assets/icon*`, `/events`, `/next` | C5c-3 | the device entry, which is the page origin; the entry owns `/next` |
| `/ops/*` (9 rows), `/mcp*` (3 doors), `/terminal/:device/:session/stream`, `/activity/shot`, `/fleet/:id/tools` | S5 P2/P3 | retired (the hub entry's `/mcp*` doors are S4's and separate) |
| `/audit`, `/audit/export`, `/audit/source`, `/audit/day`, `/audit/join`, `/journal/read`, `/journal/day`, `/denials` | T4b | the hub entry serves the seven J routes in-process; `/denials` is retired at the hub entry |
| `/auth`, `/session`, `/logout`, `/join` | C5c-5 | the hub entry keeps its own `/auth`, `/next`, `/session`, `/logout` rows; `/join` (member redemption) is retired per Q1 — `/members/join-codes` issuance remains at control, a join code is not an exchange credential, and no hub-entry `/join` exists |
| 30 control paths (34 pairs) | C3b of C5b M3b | `summrise-control`, mounted in-process by the hub entry |

A legacy `<data>/sessions.json` from an older console build is never read or written at runtime:
only `device/console/src/migration.rs` names the file, for snapshot/rollback (it dies with the
crate in C5e). Old console sessions die at cutover; hub browsers hold only the entry's
`entry-sessions.json` and the control role's `<control>/refresh.json`.

## Gates and layers

The assembled router is built with these layers. A request meets them in this order, outermost
first:

1. `CompressionLayer` — every JSON answer (the installer facts, `/health` and the refusals) meets
   the client's offered codings; only a JSON body over the size floor is compressed.
2. `no_store` — every answer is one request's answer (and carries the browser-mitigation headers:
   `x-frame-options: DENY`, `x-content-type-options: nosniff`, `referrer-policy: no-referrer` and
   the frame/plugin/base CSP).

There is no `origin_gate`: the console mints no session, sets no cookie and writes no cookie-ambient
state, so there is no CSRF-1 origin gate to run. There is no silent Access or trusted-proxy
auto-sign-in layer: the only operator identity is the entry principal the entry verified.

## Keeping this table true

- The router is the list. `routes_doc::every_registered_route_path_is_documented` compares the
  doc's paths against `Console::registered_route_paths()` (4 paths, 4 method+path pairs), and
  `routes_doc::the_moved_control_routes_are_not_mounted_here` proves the 30 control paths removed
  in C3b are absent from both the registered paths and the doc. T4b's eight retired J paths are
  proved absent the same way and at runtime by
  `routes_doc::the_retired_j_routes_are_not_mounted_here`; C5c-5's four retired session paths by
  `routes_doc::the_retired_session_routes_are_not_mounted_here` (each answers the closed 404 with
  no `Allow` header, no redirect and no cookie). The same file's runtime matrix drives every
  documented row against its documented auth class and pins each path's method set.
- A new route needs a row here and, if it is public, a justification in
  [Public and unauthenticated routes](#public-and-unauthenticated-routes).
- The router's fallback (`.fallback(not_found)`) is not a route: every unknown path — page-shaped,
  API-shaped, or under `/entry/*` — is a plain empty 404, with no redirect into any page.

## Hub entry control mount (C5b M3b)

The hub entry (`device/device/src/entry/`) mounts the control role's rows directly:

- `summrise_control::serve::router(state)` — the **32 control rows over 28 paths** in
  `device/control/src/serve/routes.rs` (`CONTROL_ROUTES`), behind the entry's assertion gate
  (root or chained epoch subkey), its existing origin/CSRF rule on state-changing methods, and
  one `entry_route` ingress row per dispatched control request (`target: "console"` until C5d).
  The entry verifies the cookie assertion once and inserts the control crate's
  `VerifiedPrincipal` extension; handlers never re-verify it.
- `summrise_control::preauth::router(state)` — the one pre-assertion row **`POST /devices`**
  (`PREAUTH_ROUTES`), mounted outside the assertion gate and still behind the door's host,
  hygiene and security layers. It also writes its one `entry_route` ingress row when dispatched.

The entry's own browser-session rows stay the entry's: `POST /auth` (`auth.login`), `GET /next`
(`auth.next`), `GET /session` (`session`, entry-local) and `POST /logout` (`auth.logout`). There is
no entry `/join` row: member redemption through a join code is retired (Q1) with the console
session path; `/members/join-codes` issuance remains a control row.

The entry's route matrix (`device/device/src/entry/routes/matrix.rs`) carries **58 rows**. The
**13 control rows** the M3b move added (`enroll.status`, `workspace.services{,.revoke}`,
`workspace.shares{,.revoke}`, `workspace.mesh` GET/POST/DELETE, `members.list`,
`members.join-codes` wire path `/members/join-codes` id `members.join_codes`, `members.role`,
`members.remove`, `principal/assertion` id `assertion.mint`) and **`devices.register`
(`POST /devices`) as `Enroll`** — the pre-assertion class, distinct from `Control`. A local/node
entry has no control state and mounts none of these rows: they keep the closed 501/`Refused`
answers of the matrix, and no control store is ever opened. S4's `/mcp*` doors are mounted at
the hub entry. **S4b's seven J rows are served there in-process** (`device/device/src/entry/reads/`):
`/audit`, `/audit/export`, `/audit/source` and `/audit/day` answer from the hub's audit index
(`<hub data>/audit.db`), and `/audit/join`, `/journal/read`, `/journal/day` read one target through
the internal unary mesh route (`journal.get`, `journal.read`, `journal.day`). They sit behind the
same operator-assertion gate as the control reads, write no ingress row for the four `/audit*`
rows, and write one `entry_route` row per remote dial for the three target rows. `/denials` is
**retired** at the hub entry: the matrix's `denials.list` row is removed (at S4b's base the entry
matrix went **70 → 69 rows**, 55 Control) and the route answers the door's unknown-route 404; no
console store is read. S5 P2/P3 then removed the nine `/ops/*` rows, `/fleet/:id/tools` and
`/activity/shot` from the entry matrix too (their console rows retired). T4b retired the console's
eight J rows: the console mounts no J route, the hub entry is the only origin that serves the seven,
and the entry matrix stays **58** (44 console pairs, 13 control rows and the one entry-local
identity row). C5c-5 changed no entry row: the entry keeps its own `auth.login`, `auth.next`,
`session` and `auth.logout` rows and has no `/join`. S5's retired rows and the console's retired J
and session rows are not mounted here.
