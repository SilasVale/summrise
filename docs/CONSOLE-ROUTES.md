# Console HTTP routes

The console's remaining HTTP surface, one row per method and path: **39 pairs over 39 paths** —
32 registered by the console's control role in `device/console/src/http/console.rs`
(`Console::control_route_table()`) and 7 by the page role in
`device/console-page/src/events.rs` (`router()`). The server-rendered Rust shell rows were removed;
the React page is the only operator surface.

This file is the map; the source is the contract. When a route is added, removed or re-gated,
change the router and this table together. [ARCHITECTURE.md](ARCHITECTURE.md) keeps the short
version and points here.

C3b of C5b M3b removed 34 control pairs over 30 paths from this surface: enrollment, registration,
grants, tokens, fleet, connections, static tools, workspace, members, peer resolution, mesh and the
principal-assertion mint now live in the control role (`summrise-control`,
`device/control/src/serve/`). This document covers only what the console still mounts; the control
role's routes are its own contract. The hub entry mounts the control role's rows in-process
behind its assertion/CSRF gate (see "Hub entry control mount" below).

Scope: the **console** HTTP surface only. The device's own local server (MCP and the local page),
the enrollment and browse brokers and the mesh broker build their own axum routers and are covered
elsewhere ([mcp-endpoint.md](mcp-endpoint.md), [CONNECT-MCP.md](CONNECT-MCP.md)).

## Auth classes

Every row names the gate the request must pass. A handler that takes the `OperatorSession`
extractor is authenticated *before its body is read*; the MCP doors authenticate the bearer
themselves, and the `/ops/*` namespace is gated by middleware.

| Class | What the caller presents | Decided by |
|---|---|---|
| `OperatorSession` | One of: a Cloudflare Access JWT (`Cf-Access-Jwt-Assertion`, when Access is configured); the trusted-proxy identity header, **only** when the connecting peer is exactly the configured `--trusted-proxy` address; a console session token (`Authorization: Bearer <64 hex chars>`); or the `summrise_session` cookie. | `OperatorSession` extractor → `Inner::operator_from` → `identity_from` |
| `OperatorSession + operator role` | A valid session, and the workspace principal may call device services: an operator or an admin. A member is authenticated but read-only and is refused. | `require_operator` inside the handler |
| `OperatorSession (page gate)` | A valid session; the page role cannot authenticate anyone, so the console wraps `/events` with `page_operator_gate`. | `OperatorSession` in `page_host::operator_gate` |
| `OperatorSession + ops view grant` | A valid session whose principal holds the ops read grant. | `ops_capability_gate` → `ops::capability::authorize` |
| `OperatorSession + takeover grant` | A valid session whose principal holds the ops takeover grant. | `ops_capability_gate` → `ops::capability::authorize` |
| `verified bearer + heartbeat grant` | A bearer that verifies as an operator principal; the heartbeat grant is derived from that identity, never from the bearer's presence. | `ops_capability_gate` → `ops::capability::authorize` |
| `device token` | The channel token a machine received at enrollment (held in its registry hash, never re-served). | `AppState::device_authorized` inside the handler |
| `fleet token` | A permanent API token (`srm_…`) scoped to several machines. Grants are refused on this door. | `crate::mcp::bearer_from_headers` + `live_token` |
| `device token or grant` | A permanent device token, or a signed one-device grant envelope. | same, with `verify_presented` for grants |
| `credential in body` | No session yet: an operator token/login code (`/auth`) or a one-time join code (`/join`). | handler |
| `one-time code in query` | A login code issued by `--login-link` (`/next`). | handler |
| `public` | Nothing. Page bootstrap, assets and diagnostics; listed with their justification [below](#public-and-unauthenticated-routes). | none |

`/ops/*` adds a second decision after the session: the viewer's capability set, derived from the
authenticated principal and the server's ops policy, checked against the route
(`ops::capability::authorize`).

## Routes

### Page and public assets (6)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| GET | `/` | public | The React workspace; a `?code` query is forwarded to `/next` instead. | HTML (committed `dist`, or `SUMMRISE_CONSOLE_PAGE_DIR`) |
| GET | `/app` | public | Same page HTML, without the `?code` special case. | HTML |
| GET | `/favicon.ico` | public | The console icon at the path a browser asks for. | PNG |
| GET | `/assets/icon.png` | public | The same icon. | PNG (`no-store`, like every answer) |
| GET | `/assets/icon-16.png` | public | The same icon at tab size. | PNG (`no-store`, like every answer) |
| GET | `/assets/icon-32.png` | public | The same icon at tab size. | PNG (`no-store`, like every answer) |

**`/entry/*` is the device entry door's namespace, never a console page.** The device serves
`/entry/identity` and `/entry/mcp` (`device/device/src/entry/`); the console registers none of the
prefix and the React page has no destination there. The page-shaped fallback therefore never
claims it: the whole prefix answers a plain 404 (`NOT_A_PAGE` in
`device/console/src/http/middleware.rs`). That 404 is a boot contract, not a nicety — the page reads
`GET /entry/identity?nonce=…` as `not-entry-origin` on exactly 404, while a page answer (the
fallback's 303, then 200 HTML) is read as `entry_identity_invalid` and replaces the whole app,
sign-in included, with the identity warning (2.0.50 regression; guarded by
`routes_doc::the_entry_namespace_is_never_a_page_destination`).

### Authentication and session (4)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| POST | `/auth` | credential in body | Exchange an operator token or login code for a session. | JSON `{token, expires_at_ms}` + `Set-Cookie: summrise_session=…` (401 on a bad code) |
| GET | `/next` | one-time code in query | Redeem the `--login-link` code, set the session cookie and land on `/`; no code just goes home. | 303 → `/` + `Set-Cookie`; 401 text for a spent/unknown code |
| GET | `/session` | public | Identity probe for the sign-in UI: who, if anyone, this request is. | JSON `{authenticated, email?, via?, access:{configured, header, error?}}` |
| POST | `/logout` | `OperatorSession` | End the session and clear the cookie. | JSON `{access_logout: url\|null}` + clearing `Set-Cookie` |

### Device channel, join and live catalogue (3)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| GET | `/devices/:id/channel` | `device token` | The machine's WebSocket channel; query carries `v` (version), `a`/`e` (last attempt), `n` (name). Device registration (`POST /devices`) is the control role's pre-auth route. | WebSocket upgrade (101); 401 JSON on a bad token |
| GET | `/fleet/:id/tools` | `OperatorSession` | The selected machine's live `tools/list`, read over its channel; no cache, no copy. The static `/tools` catalogue and the fleet's other rows moved to the control role. | JSON live tool list (`builtin`/namespace, `destructive`); a refusal is a sentence |
| POST | `/join` | credential in body | Spend a join code and mint a new principal's session; needs no prior session. Join codes are minted by the control role's `/members/join-codes`. | JSON `{token, expires_at_ms}` + `Set-Cookie` |

### MCP doors (3)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| POST | `/mcp` | `OperatorSession + operator role` (optional legacy grant in body) | The console's own MCP proxy for the page: `device_id` plus a JSON-RPC request. | JSON-RPC reply |
| POST | `/mcp/all` | `fleet token` | Aggregate MCP over every machine the token reaches; the `device` argument is injected into each tool schema. | JSON-RPC reply |
| POST | `/mcp/:id` | `device token or grant` | Standard MCP for one machine; a token must be a device token for that machine. | JSON-RPC reply |

All three require JSON content type and an `Accept` that allows JSON, and forward the call to the
device's own MCP server. `docs/mcp-endpoint.md` covers the public door, `docs/CONNECT-MCP.md` the
client's long form. Token issuance and management (`/tokens`, `/tokens/:id/rotate`) and grant
minting (`/grants`) are the control role's routes; the doors above keep accepting the credentials
they issue.

### Ops (9)

Every `/ops/*` route passes `ops_capability_gate` first. Except for `/ops/health` (public) and
`/ops/heartbeat` (verified bearer), the caller needs an operator principal plus an ops read grant;
streaming routes additionally need `SUMMRISE_OPS_STREAM` on. `POST /ops/takeover` needs the
takeover grant, not just a read grant.

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| GET | `/ops/query` | `OperatorSession` + ops view grant | Snapshot of the ops buffer, redacted per viewer. | JSON; 400 `invalid_query` |
| GET | `/ops/events` | `OperatorSession` + ops view grant | Live ops event stream. | SSE; 400 `invalid_query` |
| POST | `/ops/capability` | `OperatorSession` + ops view grant | Report what this viewer may do; an empty body is read-only. | JSON capability report; 400 `invalid_body` |
| POST | `/ops/heartbeat` | verified bearer + heartbeat grant | A host pushes its heartbeat. | JSON ack; 400 `invalid_body` |
| GET | `/ops/frames` | `OperatorSession` + ops view grant | Live device frame feed (`?mode=live`). | WebSocket upgrade; 501 JSON `not_implemented` without one |
| GET | `/ops/replay` | `OperatorSession` + ops view grant | Replay a recorded seq slice of the ops buffer (`?from_seq=&to_seq=`, optional `?device=&limit=`), redacted per viewer. | JSON frames + gaps; 400 `invalid_range` / `invalid_query` |
| GET | `/ops/frames/pack` | `OperatorSession` + ops view grant | Pack a recorded seq slice of the ops buffer as frames (`?from_seq=&to_seq=`, optional `?device=&limit=`), redacted per viewer. | JSON frames + gaps; 400 `invalid_range` / `invalid_query` |
| GET | `/ops/health` | **public** (diagnostic exemption) | Whether the ops stream is deliberately dark; see [below](#opshealth). | JSON diagnostic |
| POST | `/ops/takeover` | `OperatorSession` + takeover grant | Operator takeover action. | JSON result or refusal; 400 `invalid_body` |

### Audit, journal and denials (8)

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

### Events, activity and terminal (3)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| GET | `/events` | `OperatorSession` (page gate) | The audit as server-sent events: one `snapshot`, then each appended line. | SSE (`snapshot` / `activity` / `device` / `lagged`) |
| GET | `/activity/shot/:device/:id` | `OperatorSession` | The PNG behind an Activity row's screenshot event; memory-only store. | PNG (`private, max-age=60`) or JSON 404 |
| GET | `/terminal/:device/:session/stream` | `OperatorSession + operator role` | The terminal's output as one open stream instead of long polls. | SSE (a `fault` event on refusal) |

`/events` is the only page-role route that is not public: the page role cannot authenticate
anyone, so the control role wraps it with `page_operator_gate`, which applies `OperatorSession`
to that path only.

### Diagnostics and installer (3)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| GET | `/health` | public | Liveness for a supervisor or a person before any credential exists. | JSON `Health{status, devices, online, uptime_s, access_configured, max_queued_frames, version, features{service_uri, assertion, resolve?}}` |
| GET | `/installer` | `OperatorSession` | Facts about the staged Windows installer the Add-a-machine flow offers. | JSON `{available:false}` or `{available, filename, version, size_bytes, sha256}` |
| GET | `/installer/download` | `OperatorSession` | The staged installer bytes as an attachment. | `application/octet-stream` `.exe`; JSON 404 `no_installer` if none |

## Public and unauthenticated routes

"Public" is a decision, not an omission. These routes answer without a session, and each is
bounded in what it may say:

| Route | Why it is public | What it exposes |
|---|---|---|
| `GET /health` | A supervisor and a person need one route that answers before any credential has been presented. | Counts, liveness, uptime, version, queue high-water mark, whether Access is configured, the page capabilities it advertises (`service_uri` always; `assertion` while the mint is configured; `resolve` unless `SUMMRISE_P4_ROUTER=0`). No device details, no secrets. |
| `GET /ops/health` | The ops diagnostic shape: the first question about a dark stream is "is it deliberately dark?" — so it must answer even at `off`. See [below](#opshealth). | Ops mode and state, buffer counts, configured frame target, uptime, source states. No viewer, no credential, no event payloads. |
| `GET /session` | The sign-in UI must be able to ask "am I signed in?" before it can draw a login box; it reports `authenticated:false` rather than refusing. | The caller's own identity on this request, and Access configuration facts. Never another caller's data. |
| `GET /next` | It *is* the credential exchange: the one-time code in the query is the secret, and it is spent atomically. | A session cookie on success, a 401 sentence on failure. |
| `GET /`, `/app`, `/favicon.ico`, `/assets/icon.png`, `/assets/icon-16.png`, `/assets/icon-32.png` | The page shell and its assets are the same bytes for everyone and carry no data; every fact they display is fetched from an authenticated route. | Static HTML/PNG. |
| `POST /auth` | A session cannot exist before this exchange; the credential is in the body. | A session token, only for a valid operator token or login code. |
| `POST /join` | A member has no session yet; the join code is the credential, spent atomically. | A session token, only for a valid unspent join code. |

Everything else refuses an anonymous caller. The refusal is written to the denial log, never to
the operator's `audit.db`, so an unauthenticated caller cannot prune the audit history away.

### `/ops/health`

`/ops/health` is the **intentional unauthenticated diagnostic exemption** in the ops namespace.
Two places state it, and both must agree:

- `ops_capability_gate` skips the "no operator → 401" branch for this path (and for the heartbeat,
  which authenticates differently);
- `ops::capability::authorize` returns `Ok(())` for `/ops/health` before any grant check.

It is the only `/ops/*` door without a verified principal; every sibling requires one. It is kept
public so that a stream that is deliberately off can be told apart from one that is broken. Its
body is configuration and counters (mode, state, buffer sizes, configured frame target, uptime),
never an event payload, a credential or a viewer identity.

## Gates and layers

The assembled router is built with these layers. A request meets them in this order, outermost
first:

1. `CompressionLayer` — every answer, from the page's to the MCP door's, meets the client's
   offered codings; only a JSON body is compressed.
2. `origin_gate` — the CSRF-1 origin gate: a cross-origin write answers `csrf_origin_refused`
   before any session minting or capability decision.
3. `ops_capability_gate` — only `/ops/*`; derives the viewer from the authenticated principal and
   the ops policy, then checks the route's grant. Writes an audit line for every subscribe,
   resume and refusal.
4. `access_sign_in` — on `GET /next` only: if Cloudflare Access already signed the request in,
   mint the console session cookie before the handler runs.
5. `no_store` — every answer is one request's answer; the one exception is `/activity/shot`, which
   sets its own private one-minute cache.
6. `page_operator_gate` — only `/events`; applies `OperatorSession` to the page role's single
   private route.

The page role's router is merged in and holds no credential; it cannot authenticate anyone.

## Keeping this table true

- The router is the list. `router()` asserts that every `ops::OPS_ROUTES` entry stays inside the
  `/ops/*` namespace, and `ops/mod.rs` asserts the table has nine unique paths, so an ops route
  cannot be registered without a test seeing it. `routes_doc::every_registered_route_path_is_documented`
  compares the doc's paths against `Console::registered_route_paths()` (39 paths, 39 method+path
  pairs), and `routes_doc::the_moved_control_routes_are_not_mounted_here` proves the 30 control
  paths removed in C3b are absent from both the registered paths and the doc.
- A new route needs a row here and, if it is public, a justification in
  [Public and unauthenticated routes](#public-and-unauthenticated-routes).
- The router's fallback (`.fallback(not_found)`) is not a route: a path-shaped 404 becomes a
  `/#<path>` redirect, an API-shaped one stays an empty or JSON 404.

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
answers of the matrix, and no control store is ever opened. S4's `/mcp*` doors, S5's retired
rows, and S4b's `/audit*`/`/journal/*`/`/denials` are not mounted here.
