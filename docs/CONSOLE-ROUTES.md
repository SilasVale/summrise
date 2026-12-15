# Console HTTP routes

The console's complete HTTP surface, one row per method and path: **73 pairs** — 66 registered
by the control role in `device/console/src/http/console.rs` (`router()`) and 7 by the page role in
`device/console-page/src/events.rs` (`router()`). One of the 73 is flag-gated: the C1 mint row is
mounted only when `SUMMRISE_C1_ASSERTIONS=1` (it is not a route at all when its flag is off).
The server-rendered Rust shell rows were removed; the React page is the only operator surface.

This file is the map; the source is the contract. When a route is added, removed or re-gated,
change the router and this table together. [ARCHITECTURE.md](ARCHITECTURE.md) keeps the short
version and points here.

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
| `OperatorSession + admin` | A valid session, and the workspace principal is an admin. | `admin_principal` inside the handler |
| `OperatorSession + operator role` | A valid session, and the workspace principal may call device services: an operator or an admin. A member is authenticated but read-only and is refused. | `require_operator` inside the handler |
| `C1 mint` (flag-gated) | A console session (the cookie or a bearer session token), or a permanent API token (`srm_…`); one authority per request, never both. | `MintCaller` extractor in `http.rs`; the route exists only when `SUMMRISE_C1_ASSERTIONS=1` |
| `device token` | The channel token a machine received at enrollment (held in its registry hash, never re-served). | `AppState::device_authorized` inside the handler |
| `fleet token` | A permanent API token (`srm_…`) scoped to several machines. Grants are refused on this door. | `crate::mcp::bearer_from_headers` + `live_token` |
| `device token or grant` | A permanent device token, or a signed one-device grant envelope. | same, with `verify_presented` for grants |
| `verified bearer + heartbeat grant` | A bearer that verifies as an operator principal; the heartbeat grant is derived from that identity, never from the bearer's presence. | `ops_capability_gate` |
| `credential in body` | No session yet: an operator token/login code (`/auth`) or a device key signature plus a one-time code (`/devices`). | handler |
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

### Principal assertion (1, flag-gated)

`POST /principal/assertion` is the C1 mint: the console is the one holder of the workspace root
key, so it is the one place that can say *who a caller is* in a form a device verifies offline.
It is additive and optional — mounted only when `SUMMRISE_C1_ASSERTIONS=1`; with the flag off
the path is not a route at all (the page-shaped fallback answers 303 and no method is allowed).
Nothing is persisted: the response is the credential's only copy, and the client keeps its
holder key.

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| POST | `/principal/assertion` | `OperatorSession` or `srm_` token (C1 mint) | Mint one root-signed portable assertion for the verified caller; the claims come from console state, never from the request body. | JSON `AssertionEnvelope` `{assertion, signature}`; 401 anonymous, 422 malformed body, 400/403 named refusals |

### Enrollment and device channel (3)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| POST | `/enroll` | `OperatorSession` | Mint a one-time code a machine may enroll with. | JSON `{code, expires_at_ms, outstanding_codes, earliest_expires_at_ms}`; a full store answers 429 `too_many_codes` with the same capacity fields and `retry_after_ms` |
| GET | `/enroll/status` | `OperatorSession` | The live, non-secret pairing-code capacity: how many codes are outstanding and when the first slot frees. | JSON `{outstanding_codes, earliest_expires_at_ms}` |
| POST | `/devices` | credential in body | A machine proves its Ed25519 key and spends the one-time code; it receives the token its channel uses. | JSON `RegisterResponse` (flattened `Device` + one-time `token`) |
| GET | `/devices/:id/channel` | `device token` | The machine's WebSocket channel; query carries `v` (version), `a`/`e` (last attempt), `n` (name). | WebSocket upgrade (101); 401 JSON on a bad token |

### Grants and tokens (5)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| POST | `/grants` | `OperatorSession + operator role` | Mint a signed one-device grant envelope. | JSON `GrantEnvelope` |
| GET | `/tokens` | `OperatorSession` | List permanent API tokens (metadata only, no secrets). | JSON `Vec<TokenMeta>` |
| POST | `/tokens` | `OperatorSession + admin` | Create a permanent API token; the secret is shown once. | 201 JSON `CreatedToken` |
| DELETE | `/tokens/:id` | `OperatorSession + admin` | Revoke a token. | Status (no body) |
| POST | `/tokens/:id/rotate` | `OperatorSession + admin` | Replace a token's secret; the new one is shown once. | JSON `CreatedToken` |

### Fleet, tools and workspace (22)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| GET | `/fleet` | `OperatorSession` | List the machines this console knows. | JSON `Vec<DeviceView>` |
| DELETE | `/fleet/:id` | `OperatorSession` | Forget a machine. | Status (no body) |
| POST | `/fleet/:id/name` | `OperatorSession` | Rename a machine. | JSON `DeviceView` |
| GET | `/fleet/:id/connections` | `OperatorSession` | List the selected machine's saved connections. | JSON `Vec<Connection>` |
| POST | `/fleet/:id/connections` | `OperatorSession` | Save a connection for the machine. | 201 JSON `Connection` |
| DELETE | `/fleet/:id/connections/:connection` | `OperatorSession` | Remove one saved connection. | Status (no body) |
| GET | `/fleet/:id/tools` | `OperatorSession` | The selected machine's live `tools/list`, read over its channel; no cache, no copy. | JSON live tool list (`builtin`/namespace, `destructive`); a refusal is a sentence |
| GET | `/fleet/:id/mesh` | `OperatorSession` | Mesh readiness of one machine, asked of every configured broker. | JSON `{configured, reachable, candidates, brokers}` (each broker `{url, reachable[, error]}`), or a refusal |
| GET | `/mesh` | `OperatorSession` | Mesh configuration as the console sees it, with one reachability probe per endpoint. | JSON `{configured, broker, brokers, pinned, pins}`; a stored broker value that does not parse is refused whole with 502 `invalid_broker_configuration` (named with its detail, no endpoint probed) |
| GET | `/tools` | `OperatorSession` | The static built-in tool registry the grant form reads. | JSON `Vec<ToolView>` |
| GET | `/workspace` | `OperatorSession` | The workspace trust profile. | JSON `WorkspaceView` |
| POST | `/workspace/policy` | `OperatorSession + admin` | Set the workspace policy explicitly. | JSON `WorkspaceView` |
| POST | `/workspace/grants` | `OperatorSession + admin` | Grant one device to the workspace. | JSON `WorkspaceView` |
| POST | `/workspace/grants/revoke` | `OperatorSession + admin` | Revoke one device's grant from the workspace. | JSON `WorkspaceView` |
| GET | `/workspace/mesh` | `OperatorSession` | The workspace's mesh broker record: the provisioning source for enrolled devices. | JSON `{configured, broker, pins}` |
| POST | `/workspace/mesh` | `OperatorSession + admin` | Set it: a broker origin and 0-2 pins, validated by the mesh broker policy. | JSON `{configured, broker, pins}` |
| DELETE | `/workspace/mesh` | `OperatorSession + admin` | Clear it; devices keep their last file. | JSON `{configured, broker, pins}` |
| GET | `/members` | `OperatorSession` | Read the workspace's members (principal ids, roles, join times). | JSON `MembersView` |
| POST | `/members/join-codes` | `OperatorSession + admin` | Mint a one-time member/operator join code; `admin` is never minted. | JSON `{code, expires_at_ms}` |
| POST | `/join` | credential in body | Spend a join code and mint a new principal's session; needs no prior session. | JSON `{token, expires_at_ms}` + `Set-Cookie` |
| POST | `/members/:id/role` | `OperatorSession + admin` | Change one member's role; bumps the epoch and drops that member's sessions. | JSON `MembersView` |
| POST | `/members/:id/remove` | `OperatorSession + admin` | Remove one member; bumps the epoch and drops that member's sessions. | Status (no body) |

The device grant is one-way: `POST /workspace/grants` adds a device and no route removes one. The
service ACL and shares each pair their grant with a revoke (`/workspace/services/revoke`,
`/workspace/shares/revoke`); a device grant goes away only with the device itself
(`DELETE /fleet/:id`), so the Access page lists granted devices without a revoke control. A revoke
route is a product API addition that needs its own design first (route shape, grant-epoch
semantics, audit row); until that exists there is no row to add here.

### MCP doors (3)

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| POST | `/mcp` | `OperatorSession + operator role` (optional legacy grant in body) | The console's own MCP proxy for the page: `device_id` plus a JSON-RPC request. | JSON-RPC reply |
| POST | `/mcp/all` | `fleet token` | Aggregate MCP over every machine the token reaches; the `device` argument is injected into each tool schema. | JSON-RPC reply |
| POST | `/mcp/:id` | `device token or grant` | Standard MCP for one machine; a token must be a device token for that machine. | JSON-RPC reply |

All three require JSON content type and an `Accept` that allows JSON, and forward the call to the
device's own MCP server. `docs/mcp-endpoint.md` covers the public door, `docs/CONNECT-MCP.md` the
client's long form.

### Peer routing and shares (5)

The node-to-node door and the workspace objects that narrow or open it. Same-workspace services are
callable by default under `open`; `strict` admits only the service ACL rows; another workspace is
admitted only by one explicit share, which is audited when recorded and revoked. A refusal is a
bare wire code and names no node, service or workspace beyond what the caller sent.

| Method | Path | Auth | Purpose | Response |
|---|---|---|---|---|
| POST | `/peer/resolve` | `OperatorSession` (a node's permanent token is also accepted) | One node asks to reach a service another node registered in this workspace. | JSON `{resolution, device}` or a bare wire code |
| POST | `/workspace/services` | `OperatorSession + admin` | Add one `(device, service)` row to the workspace ACL. | JSON `WorkspaceView` |
| POST | `/workspace/services/revoke` | `OperatorSession + admin` | Remove one `(device, service)` row from the workspace ACL. | JSON `WorkspaceView` |
| POST | `/workspace/shares` | `OperatorSession + admin` | Share one service of one local device with one peer workspace. | JSON `WorkspaceView` |
| POST | `/workspace/shares/revoke` | `OperatorSession + admin` | Revoke one share by its opaque id. | JSON `WorkspaceView` |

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
| GET | `/health` | public | Liveness for a supervisor or a person before any credential exists. | JSON `Health{status, devices, online, uptime_s, access_configured, max_queued_frames, version, features{service_uri, resolve?}}` |
| GET | `/installer` | `OperatorSession` | Facts about the staged Windows installer the Add-a-machine flow offers. | JSON `{available:false}` or `{available, filename, version, size_bytes, sha256}` |
| GET | `/installer/download` | `OperatorSession` | The staged installer bytes as an attachment. | `application/octet-stream` `.exe`; JSON 404 `no_installer` if none |

## Public and unauthenticated routes

"Public" is a decision, not an omission. These routes answer without a session, and each is
bounded in what it may say:

| Route | Why it is public | What it exposes |
|---|---|---|
| `GET /health` | A supervisor and a person need one route that answers before any credential has been presented. | Counts, liveness, uptime, version, queue high-water mark, whether Access is configured, the page capabilities it advertises (`service_uri` always; `resolve` unless `SUMMRISE_P4_ROUTER=0`). No device details, no secrets. |
| `GET /ops/health` | The ops diagnostic shape: the first question about a dark stream is "is it deliberately dark?" — so it must answer even at `off`. See [below](#opshealth). | Ops mode and state, buffer counts, configured frame target, uptime, source states. No viewer, no credential, no event payloads. |
| `GET /session` | The sign-in UI must be able to ask "am I signed in?" before it can draw a login box; it reports `authenticated:false` rather than refusing. | The caller's own identity on this request, and Access configuration facts. Never another caller's data. |
| `GET /next` | It *is* the credential exchange: the one-time code in the query is the secret, and it is spent atomically. | A session cookie on success, a 401 sentence on failure. |
| `GET /`, `/app`, `/favicon.ico`, `/assets/icon.png`, `/assets/icon-16.png`, `/assets/icon-32.png` | The page shell and its assets are the same bytes for everyone and carry no data; every fact they display is fetched from an authenticated route. | Static HTML/PNG. |
| `POST /auth` | A session cannot exist before this exchange; the credential is in the body. | A session token, only for a valid operator token or login code. |
| `POST /devices` | A machine has no session yet; it proves its key and spends a one-time code, in that order. | A channel token, only after the signature verifies and the code is consumed. |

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

The control router is built with four layers. A request meets them in this order, outermost
first:

1. `ops_capability_gate` — only `/ops/*`; derives the viewer from the authenticated principal and
   the ops policy, then checks the route's grant. Writes an audit line for every subscribe,
   resume and refusal.
2. `access_sign_in` — on `GET /next` only: if Cloudflare Access already signed the request in,
   mint the console session cookie before the handler runs.
3. `no_store` — every answer is one request's answer; the one exception is `/activity/shot`, which
   sets its own private one-minute cache.
4. `page_operator_gate` — only `/events`; applies `OperatorSession` to the page role's single
   private route.

The page role's router is merged in and holds no credential; it cannot authenticate anyone.

## Keeping this table true

- The router is the list. `router()` asserts that every `ops::OPS_ROUTES` entry stays inside the
  `/ops/*` namespace, and `ops/mod.rs` asserts the table has nine unique paths, so an ops route
  cannot be registered without a test seeing it.
- A new route needs a row here and, if it is public, a justification in
  [Public and unauthenticated routes](#public-and-unauthenticated-routes).
- The router's fallback (`.fallback(not_found)`) is not a route: a path-shaped 404 becomes a
  `/#<path>` redirect, an API-shaped one stays an empty or JSON 404.
