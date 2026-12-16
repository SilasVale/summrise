# Console HTTP routes

The console's remaining HTTP surface, one row per method and path: **16 pairs over 16 paths** —
the 16 registered by the console's control role in `device/console/src/http/console.rs`
(`Console::control_route_table()`). The server-rendered Rust shell rows were removed; the React
page is the only operator surface.

**The console serves no page.** Since C5c-3 the device entry is the page origin: the entry serves
`/`, `/app`, the brand assets (`/favicon.ico`, `/assets/icon*.png`) and the `/events` stream, and it
owns `/next`. The console mounts none of them and answers every page-shaped path with a plain empty
404 — there is no page-shaped fallback redirect either (`device/console/src/http/middleware.rs`).
`device/console-page` is the embedded static page role the device links; the console does not link
it.

This file is the map; the source is the contract. When a route is added, removed or re-gated,
change the router and this table together. [ARCHITECTURE.md](ARCHITECTURE.md) keeps the short
version and points here.

C3b of C5b M3b removed 34 control pairs over 30 paths from this surface: enrollment, registration,
grants, tokens, fleet, connections, static tools, workspace, members, peer resolution, mesh and the
principal-assertion mint now live in the control role (`summrise-control`,
`device/control/src/serve/`). S5 P2/P3 then retired the nine `/ops/*` rows, the console's three
`/mcp*` doors, the terminal stream, `/activity/shot` and `/fleet/:id/tools`. This document covers
only what the console still mounts; the control role's routes are its own contract. The hub entry
mounts the control role's rows in-process behind its assertion/CSRF gate (see "Hub entry control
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
| `OperatorSession` | A console session token (`Authorization: Bearer <64 hex chars>`), the `summrise_session` cookie, or an entry principal the hub entry verified before dispatching in-process. A request header never becomes an identity: no Access JWT, trusted-proxy or forwarded-user header is read. | `OperatorSession` extractor → `Inner::operator_from` → `identity_from` |
| `device token` | The channel token a machine received at enrollment (held in its registry hash, never re-served). | `AppState::device_authorized` inside the handler |
| `credential in body` | No session yet: an operator token/login code (`/auth`) or a one-time join code (`/join`). | handler |
| `public` | Nothing. Diagnostics and the session probe; listed with their justification [below](#public-and-unauthenticated-routes). The page and its assets are the entry's, not the console's. | none |

## Routes

### Authentication and session (3)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| POST | `/auth` | credential in body | Exchange an operator token or login code for a session. | JSON `{token, expires_at_ms}` + `Set-Cookie: summrise_session=…` (401 on a bad code) |
| GET | `/session` | public | Identity probe for the sign-in UI: who, if anyone, this request is. | JSON `{authenticated, email?, via?}` (no Access report) |
| POST | `/logout` | `OperatorSession` | End the session and clear the cookie. | JSON `{}` + clearing `Set-Cookie` |

### Device channel and join (2)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| GET | `/devices/:id/channel` | `device token` | The machine's WebSocket channel; query carries `v` (version), `a`/`e` (last attempt), `n` (name). Device registration (`POST /devices`) is the control role's pre-auth route. | WebSocket upgrade (101); 401 JSON on a bad token |
| POST | `/join` | credential in body | Spend a join code and mint a new principal's session; needs no prior session. Join codes are minted by the control role's `/members/join-codes`. | JSON `{token, expires_at_ms}` + `Set-Cookie` |

The device channel is kept through S5 because the S4b audit/journal reads still ask the machine over
it. Its on-the-wire consumers are only the S4b `/audit*`, `/journal*` and `/denials` reads; the old
Ops workspace, MCP doors, terminal stream and live tool catalogue that once shared the channel are
retired. The channel itself leaves with C5d.

### Audit, journal and denials (8)

> S4b note: the hub entry now serves seven of these eight at the hub origin (the four `/audit*`
> over its own `<hub data>/audit.db`, and `/audit/join`, `/journal/read`, `/journal/day` over the
> internal journal read); `/denials` is retired at the hub entry. The console rows below are its
> current 16/16 surface (S5 P2/P3) until the deferred T4b removal lands; see "The hub entry" at the
> end of this file.

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| GET | `/audit` | `OperatorSession` | The audit window, bounded. | JSON lines / `AuditRangeView` |
| GET | `/audit/export` | `OperatorSession` | The same range as a file, oldest first. | JSON-Lines attachment + `x-audit-range` header |
| GET | `/audit/source` | `OperatorSession` | Facts about the file the window came from: size, ends, retention. | JSON `SourceFacts` |
| GET | `/audit/day` | `OperatorSession` | The local calendar day's counters, not a moving window. | JSON `DaySummary` |
| GET | `/audit/join` | `OperatorSession` | Join console lines with the machine's journal pairs by trace; read-only, writes no audit line. | JSON join rows |
| GET | `/journal/read` | `OperatorSession` | Relay a window from the machine's own journal, for calls that never passed the console. | JSON journal rows |
| GET | `/journal/day` | `OperatorSession` | The machine's day summary, relayed. | JSON |
| GET | `/denials` | `OperatorSession` | The unauthenticated-refusal log, read-only (100-row window). | JSON `Vec<Value>` |

### Diagnostics and installer (3)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| GET | `/health` | public | Liveness for a supervisor or a person before any credential exists. | JSON `Health{status, devices, online, uptime_s, max_queued_frames, version, features{service_uri, assertion, resolve?}}` |
| GET | `/installer` | `OperatorSession` | Facts about the staged Windows installer the Add-a-machine flow offers. | JSON `{available:false}` or `{available, filename, version, size_bytes, sha256}` |
| GET | `/installer/download` | `OperatorSession` | The staged installer bytes as an attachment. | `application/octet-stream` `.exe`; JSON 404 `no_installer` if none |

## Public and unauthenticated routes

"Public" is a decision, not an omission. These routes answer without a session, and each is
bounded in what it may say:

| Route | Why it is public | What it exposes |
|---|---|---|
| `GET /health` | A supervisor and a person need one route that answers before any credential has been presented. | Counts, liveness, uptime, version, queue high-water mark, the page capabilities it advertises (`service_uri` always; `assertion` while the mint is configured; `resolve` unless `SUMMRISE_P4_ROUTER=0`). No device details, no secrets. |
| `GET /session` | The sign-in UI must be able to ask "am I signed in?" before it can draw a login box; it reports `authenticated:false` rather than refusing. | The caller's own identity on this request. Never another caller's data. |
| `POST /auth` | A session cannot exist before this exchange; the credential is in the body. | A session token, only for a valid operator token or login code. |
| `POST /join` | A member has no session yet; the join code is the credential, spent atomically. | A session token, only for a valid unspent join code. |

Everything else refuses an anonymous caller. The refusal is written to the denial log, never to
the operator's `audit.db`, so an unauthenticated caller cannot prune the audit history away.

## Gates and layers

The assembled router is built with these layers. A request meets them in this order, outermost
first:

1. `CompressionLayer` — every answer, from the installer's to the audit reads', meets the client's
   offered codings; only a JSON body is compressed.
2. `origin_gate` — the CSRF-1 origin gate: a cross-origin write answers `csrf_origin_refused`
   before any session minting.
3. `no_store` — every answer is one request's answer.

The console mounts no page router: the entry serves the page and its assets. There is no silent
Access or trusted-proxy auto-sign-in layer: the only ways to an operator identity are an explicit
`/auth` or `/join` exchange and the entry's verified assertion principal.

## Keeping this table true

- The router is the list. `routes_doc::every_registered_route_path_is_documented` compares the
  doc's paths against `Console::registered_route_paths()` (16 paths, 16 method+path pairs), and
  `routes_doc::the_moved_control_routes_are_not_mounted_here` proves the 30 control paths removed
  in C3b are absent from both the registered paths and the doc. The same file's runtime matrix
  drives every documented row against its documented auth class and pins each path's method set.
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

The entry's route matrix (`device/device/src/entry/routes/matrix.rs`) gains the **13 control
rows** the M3b move added (`enroll.status`, `workspace.services{,.revoke}`,
`workspace.shares{,.revoke}`, `workspace.mesh` GET/POST/DELETE, `members.list`,
`members.join-codes` wire path `/members/join-codes` id `members.join_codes`, `members.role`,
`members.remove`, `principal/assertion` id `assertion.mint`) and classifies **`devices.register`
(`POST /devices`) as `Enroll`** — the pre-assertion class, distinct from `Control`. A local/node
entry has no control state and mounts none of these rows: they keep the closed 501/`Refused`
answers of the matrix, and no control store is ever opened. S4's `/mcp*` doors are mounted at
the hub entry. **S4b's seven J rows are served there in-process** (`device/device/src/entry/reads/`):
`/audit`, `/audit/export`, `/audit/source` and `/audit/day` answer from the hub's audit index
(`<hub data>/audit.db`), and `/audit/join`, `/journal/read`, `/journal/day` read one target through
the internal unary mesh route (`journal.get`, `journal.read`, `journal.day`). They sit behind the
same operator-assertion gate as the control reads, write no ingress row for the four `/audit*`
rows, and write one `entry_route` row per remote dial for the three target rows. `/denials` is
**retired** at the hub entry: the matrix's `denials.list` row is removed (entry matrix **70 → 69
rows**, 55 Control) and the route answers the door's unknown-route 404; no console store is read.
S5 P2/P3 then removed the nine `/ops/*` rows, `/fleet/:id/tools` and `/activity/shot` from the entry
matrix too (their console rows retired), leaving **58 rows**: 44 console pairs, 13 control rows and
the one entry-local identity row. The console's eight J rows in the table above remain part of its
16/16 surface until the deferred T4b deletion lands; S5's retired rows are not mounted here.
