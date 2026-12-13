# Console as a role, not a process — design C (2026-12-13)

Status: C1 design of record for implementation slices C2–C5. Written against
tree tip `8d6570e8` (main at authoring time); every `file:line` below was
measured in that tree.

## 0. Supersession record (read first)

The operator instructed on **2026-12-13** that approach **C is the work of this
phase**: *"C 就是本期要做的"* — and, by the same instruction set of
2026-12-13, that there is nothing to legacy-keep: the end-state design is the
target, with no compatibility dual-track retained as the end state.

This overrides exactly two rulings in
`docs/superpowers/specs/2026-12-07-console-device-architecture-design.md`
(Dec07), which is **not edited** by this document:

- Dec07 §3 non-goal "Removing the console binary in this phase" (Dec07:41) —
  superseded: removing the console binary is in scope (slice C5).
- Dec07 §7 "B is the target shape … C stays the long-term vision, not this
  phase" (Dec07:80–83) — superseded: C is the target shape of this phase.
  B-slice vocabulary already landed (service namespace, router, directory
  wire types) is reused as C's substrate, not kept as an end state.

Everything else in Dec07 stands, in particular: §2 goals (Dec07:32–35), §4
anti-goals (Dec07:45–47), §5 constraints including "Migration must be
reversible at every step" (Dec07:54) and §9's workspace model
(Dec07:103–139). Under the 2026-12-13 supplemental ruling, per-slice
reversibility is a **deployment** property (redeploy the prior signed
release), never a retained dual implementation in the end state.

## 1. Console duties — inventory and ruling per duty

Approach C (Dec07:67–71): any device serves the operator page and proxies to
the others over the mesh; the console binary disappears. The ruling column
uses three destinations only: **device role** (the entry/control role every
device process already carries), **mesh** (broker/relay/session layer), or
**retire** (the duty or its current form ceases to exist).

| # | Duty (today) | Code anchor (measured) | Ruling |
|---|---|---|---|
| 1 | Page hosting, embedded default | `device/console-page/src/lib.rs:62` `include_str!` of `dist/index.html`; stamped at `:72`; `static_router` at `:414`. The device entry already mounts the same router: `device/device/src/entry/door.rs:203` | **Retire the embedded default** (C2); the page role becomes the device entry role. The from-directory server already exists (`lib.rs:289`) and becomes the only mode |
| 2 | Operator session & login link | `device/console/src/auth.rs:3-10,28` (30-day cookie, hash on disk); `/next` login-link redeem only at `device/console/src/http/console.rs:233-237`; sessions in `http/session.rs:2-5` | **Retire** (C4). Browser identity becomes the portable principal assertion verified offline at the entry (`device/device/src/entry/auth.rs:643`, `entry/proxy.rs:113`), minted per §3-C4. No console-local session store survives |
| 3 | Device registry (persistent) | `device/console/src/devices.rs:11-19` (`devices.json`, owner-keyed rows); registration proof at `:5-6` | **Retire the central file.** Node admission becomes the enrollment credential bound to `(workspace, node, peer_key)` (`device/console/src/control_plane.rs:27-46`) plus directory registrations (§9 below); reachability comes from the signed rendezvous address book (`device/mesh/src/lib.rs:13-15`), never from a persisted central list |
| 4 | Enrollment codes | `device/console/src/codes.rs` (one-time codes, TTL); door row `enroll.create` at `device/console/src/entry/http_dispatch.rs:27` | **Device control role** (C4): code issuance moves with the control role (§2 minting audit); the code *shape* is unchanged so enrollment UX is unchanged |
| 5 | Grant signing | `device/console/src/grants.rs:98-141` `sign()`; key is "the same key the device pins at build time" (`control_plane.rs:5`); device verifies offline (`grants.rs:43-68`) | **Device control role** (C4), custody per BLOCKER B1. Verification side is unchanged: offline verify against the pinned workspace root — this is what makes the migration safe (§4) |
| 6 | Permanent tokens (mint/list/rotate/revoke) | Routes in `device/console/src/http/access.rs:5`; token-scoped assertion mint reads the token's reach (`assertion.rs:53,173-183`); bearer shapes in `device/console/src/mcp.rs:1-21` | **Device control role** (C4) for the store; semantics retire-proof: bearer format is unchanged, so existing clients/tokens keep working (§4). Central store file retires with the binary (C5) |
| 7 | MCP proxy (single + aggregate) | `device/console/src/http/mcp.rs:88` `proxy_mcp`; forward leg `channels/request.rs:3`; aggregate resolution `http/aggregate_resolution.rs:288` | **Mesh via entry device** (C3). The forwarder pattern already exists device-side: `device/device/src/entry/browser.rs:1-10` — entry forwards, target runs the one authorization. Aggregate/fleet calls fan out from the entry using the directory (§9) |
| 8 | Service directory (in-memory registry) | `device/console/src/directory.rs:1-11` (bounded, not persisted, re-register on connect); caps `:23-25` | **Device role + protocol wire** (C4): registrations are announced to the entry/control role; the versioned wire is `device/protocol/src/directory.rs` (isolation + revocation enforced at type level, `:13-22`). Note the wire type currently has no caller (`directory.rs:3-5`) — C4 activates it |
| 9 | Router / route grants | Pure resolver `device/console/src/router.rs:1-11` (dormant P4); signed route issued at `router.rs:376`, called from `device/console/src/entry.rs:596` and `http/workspace.rs:878`; entry consumes it at `entry/browser.rs:82-85` | **Device control role** (C4) issues; **entry device** verifies and dials. The router stops being console-hosted; its pure decision code moves unchanged |
| 10 | Frames / terminal relay | Live subscriptions `channels.rs:266`; terminal stream `http/terminal_stream.rs:204`; ops-frames upstream config `config.rs:84-97`; device-side relay halves `device/device/src/entry/stream.rs:13`, `entry/terminal.rs:14` | **Mesh via entry device** (C3) over mesh channel `Stream` frames (`device/mesh/src/frame.rs:38`). Session *ownership* stays at the target device; only the transport changes |
| 11 | Audit aggregation & journal join | `http/audit.rs:489` `audit_join`, `:871` `journal_read` (asks device over channel, `:1243`); join semantics `audit.rs:149` | **Entry device** (C3/C4): the aggregating reader becomes the entry role fanning `journal.read` out over the mesh and merging with the same merge rules the page already applies. The console's central audit *store* retires (C5); each device journal stays the authority for its own rows |
| 12 | Presence / fleet views | Registry `last_seen_ms` `devices.rs:52-56`; presence writers `channels/status.rs:3`; mesh path state `device/mesh/src/session.rs:393` | **Mesh + directory** (C4): presence is rendezvous freshness + session path state (`session.rs:393-401`); no central presence clock survives |
| 13 | Mesh broker hosting | Broker router `device/mesh/src/broker.rs:251`; standalone bins exist (`device/mesh/src/bin/summrise-broker.rs:241-247`); console also hosted one (`device/console/src/entry.rs:1814`) | **Mesh infra binaries** (already standalone). Console hosting retires at C5; who operates broker/relay is BLOCKER B4 |
| 14 | Ops-frames upstream grant | Console signs a short-lived frames-only grant (`config.rs:97`); device refuses it as a panel credential (`device/device/src/http.rs:739`) | **Retire** the legacy frames grant form; frames travel under the principal/route credentials of duties 7/9/10 (C3) |
| 15 | Installer / release route | `device/console/src/http/installer.rs` (mounted from `http.rs`); device update stager already serves on loopback (`device/device/src/main.rs:1422-1455`) | **Retire the console route** (C5); release distribution is the device/launch updater's, signed as today (§4) |

## 2. Precondition audit (against Dec07 §6-C's preconditions)

Dec07:69–71 names four preconditions for C. Measured state at `8d6570e8`:

### 2.1 "A fully working mesh" — transport yes, call semantics no

Present and exercised: Ed25519 identity, self-signed cert, pinned-cert QUIC
endpoint with signed hello, length-prefixed frames capped at 1 MiB before
allocation (`device/mesh/src/frame.rs:3-11,18`), signed rendezvous address
book (`lib.rs:13-15`), HTTP/JSON broker that stores candidates and connect
notes only (`lib.rs:16-17`), STUN (`lib.rs:18-19`), NAT punch (`lib.rs:20-21`),
TCP relay pairing by session id (`lib.rs:22-23`), TLS-inside-relay where the
relay forwards ciphertext it cannot read (`lib.rs:24-26`), and a session
object that joins, refreshes registration, and dials direct-or-relayed
(`lib.rs:27-29`; `session.rs:249` join, `session/channel.rs:248` dial,
`:310-322` send/recv). Device-side dialing exists behind
`SUMMRISE_P5_DIAL` (`device/device/src/mesh.rs:287,353,393,949`).

Gaps C3 must close (none is a transport gap):
- **Frames carry opaque JSON, not MCP calls** (`frame.rs:8,50`): there is no
  mesh payload convention for MCP request/response/streaming, result
  chunking above the 1 MiB frame cap, or call deadlines. This is C3's core
  design work (§3).
- **Rendezvous deliberately excludes service names and workspace facts**
  (`device/mesh/src/rendezvous.rs:33`; the exclusion is test-pinned at
  `rendezvous/tests.rs:244-276`). The directory therefore lives *above* the
  rendezvous (protocol `directory.rs`), and entries must not leak service
  names into the address book (§4 isolation).
- **Door flags**: the browser entry door is opt-in (`SUMMRISE_P5_ENTRY=1`,
  `entry/browser.rs:9,31`) and the mesh dial is opt-in (`SUMMRISE_P5_DIAL`,
  `mesh.rs:353`). C2 flips defaults per deployment; the flags as *compat*
  switches retire with their slices (§6).

### 2.2 "Shared operator identity across devices" — mechanism present, authority still console-hosted

Present: portable principal assertion with holder proof, audience, policy,
workspace epoch (`device/console/src/assertion.rs:29-38`; mint at `:138`,
default life 5 min at `:31`); offline verification at the device entry
(`entry/auth.rs:643`, `entry/proxy.rs:113` — "No refresh-then-retry", expired
assertions are refused, not renewed in place); panel door admits a verified
principal as an alternative to the loopback panel token
(`device/device/src/http.rs:781-787`), behind `SUMMRISE_C1_VERIFY` (`:740`);
strict/workspace audiences and token-scoped minting (`assertion.rs:173-195`).

Still console-shaped: minting is a console route (`assertion.rs:134-210`);
the browser's primary credential is still the console session cookie
(`auth.rs:28`, 30 days); enrollment credentials and grants sign with the
console grant key (`control_plane.rs:5,27-32`). C4 moves the *minting*
authority to the device control role; verification was already offline and
device-side, which is why this move does not disturb the invariant (§4).
Custody of the signing root is BLOCKER B1.

### 2.3 Exposure surface — widens at the entry, bounded by existing gates

Today: console listens on its own port (`DEFAULT_PORT 18082`,
`device/console/src/config.rs:104`; bind at `device/console/src/main.rs:140`)
behind Cloudflare Access + operator token (noted at `auth.rs:23`); the device
panel token is served only in loopback HTML and cross-site pages cannot read
it (`device/device/src/http.rs:703-705`, `:252`).

In C every entry device serves the page beyond loopback. Bounds that already
exist and are relied on: host gate + hygiene layers in front of every door
(`entry/door.rs:225-232`); the page role holds no secret and cannot mint or
check a credential (`device/console-page/src/lib.rs:9-12`, test-pinned);
mesh dial requires pinned cert + signed hello (`frame.rs:8-11`); relay sees
ciphertext only (`lib.rs:24-26`). Residual exposure is BLOCKER B2 (bind
policy for the entry door). No new unauthenticated route is introduced by
any slice; `/events` stays behind the operator gate (`console-page/lib.rs:9-11`
today — in C behind the entry's principal check).

### 2.4 "Browser can only reach the one device it opened" — solved by the entry pattern

The browser opens one device (the entry). The entry verifies the assertion
as a fact, writes one ingress row, dials the target over the mesh and relays
(`entry/browser.rs:1-10,423`); the target's single admission pass still runs
the one `authorize` and writes the one audit begin/end pair (`browser.rs:4-7`).
No browser-side multi-connection is needed, and no second authorization
point is created. The cost is entry availability for that browser session
only — any device can be the entry, and reopening on another device is the
operator-visible remedy (§5).

## 3. Slice sequence C2 → C5

C1 is this document. Each slice ends with the acceptance commands; expected
output is the CI line, not silence (`cargo`: `test result: ok. N passed`).
Rollback at every slice is deployment-only: redeploy the previous signed
release and repoint the operator at the prior door (Dec07:54 as narrowed by
the 2026-12-13 supplemental ruling). No slice leaves a dual code path as its
end state.

### C2 — Entry-default page, assertion-default identity, embedded default retired

- Goal: every device serves the React page from its entry door as the normal
  case; the browser authenticates with a principal assertion; the embedded
  page and the console session stop being defaults.
- Change surface: device entry defaults (`SUMMRISE_P5_ENTRY`,
  `SUMMRISE_C1_VERIFY` become default-on behaviour, flag code deleted with
  the slice); console-page serving mode (directory-served signed dist only,
  `console-page/lib.rs:289`); page sign-in exchange at the entry
  (`entry/auth.rs` door). Console remains reachable during the slice only as
  the previous signed release (§6 deployment rollback), not as a parallel
  shell in the tree.
- Acceptance:
  - `cargo test --manifest-path device/Cargo.toml -p summrise-device -p summrise-console-page -p summrise-console` → `test result: ok`
  - `cd device/console/web && npm run typecheck && npm test && npm run gate:browser` (browser gate against a *device* origin) → exit 0
  - `scripts/build-web.sh --check` → exit 0; page-only dist change deploys with no process restart (Dec07 A1 evidence, Dec07:89-91)
- Rollback: redeploy previous signed release; reopen the console origin.

### C3 — Data plane over mesh (calls, frames, terminal)

- Goal: MCP calls, aggregate calls, live frames and terminal streams travel
  entry → mesh → target; the console channel proxy leaves the path.
- Change surface: mesh payload convention for MCP req/res/stream over
  `frame.rs` kinds (chunking above 1 MiB at `:18`, deadlines, ordering) in
  `device/mesh` + `device/protocol`; entry forwarder becomes the default
  call path (`entry/browser.rs` un-flagged in C2 carries it); terminal/frame
  relay re-homed on mesh `Stream` frames (duty 10); console
  `channel` proxy code deleted in-tree at slice end.
- Acceptance:
  - `cargo test --manifest-path device/Cargo.toml -p summrise-mesh -p summrise-device -p summrise-protocol` → `test result: ok`, including new mesh-carried MCP call + stream tests and the tamper/dial tests (`device/device/src/mesh/tests.rs:432-503` pattern)
  - audit invariant check: one target-side begin/end pair per call and no entry-side authorization row beyond the ingress row (`entry/browser.rs:4-7` shape) — asserted in the new tests, counted in the fixture journal
  - `cargo test --manifest-path device/Cargo.toml -p summrise-device --test forward_wire` (CI job line) → ok; lifecycle suite on `windows-latest` green
- Rollback: redeploy previous signed release (entry flag state is deployment
  configuration, not retained code).

### C4 — Control plane on devices (directory, router, minting, enrollment, tokens)

- Goal: directory store, router/`RouteGrant` issuing, principal-assertion
  minting, enrollment-code issuance + credential signing, grant signing and
  the permanent-token store are hosted by the device control role; protocol
  directory wire is activated; rendezvous stays address-only.
- Change surface: `device/console/src/directory.rs`, `router.rs`,
  `assertion.rs`, `control_plane.rs`, `grants.rs`, `tokens`/`access.rs`
  logic re-homed into the device control role (custody per B1); console
  becomes a thin client of the same doors during the slice only. Wire shapes
  (bearer, grant, assertion, enrollment) are unchanged — §4.
- Acceptance:
  - `cargo test --manifest-path device/Cargo.toml` (full workspace line, CI `device` job) → `test result: ok` for every crate
  - scenario test: enroll a second device, mint token + assertion via the entry/control device, call across mesh, revoke (epoch bump) → stale credential refused (`grants.rs:63-67` refusal spelling), audit rows show actor/workspace/node/service/outcome (Dec07:120-122)
  - existing-client compatibility: pre-C4 permanent token and grant verify unchanged against the pinned root (offline verify, `grants.rs:43-68`)
- Rollback: redeploy previous signed release; token/registry data files are
  additive (hash-only stores), so the prior release reads them.

### C5 — Console binary retirement

- Goal: delete `summrise-console` as a shipped binary and its Windows
  service; delete the console-only surfaces inventoried in §1/§6.
- Change surface: `device/console` binary + service install path; console
  audit aggregator/session/login-link stores; challenge-response channel
  (`channels/*`) whose last user was the proxy. `summrise-console-page`
  remains as the page-role crate consumed by the device door
  (`entry/door.rs:25`) — it is not the console binary.
- Acceptance:
  - full CI: `device` job cargo line + `console-web` job (`npm run typecheck`, `npm test`, `scripts/build-web.sh --check`, `npm run gate:browser`) green with the console crate absent from the workspace
  - end-to-end on a two-device fixture (one relay-only): page from device A entry, call to device B over mesh, one audit pair at B, journal read merged at A
  - install check: no `SummriseConsole` service is registered by the installer; device service installs alone
- Rollback: redeploy the last signed release that still contains the binary.
  After C5's acceptance window closes, rollback is a release operation, not
  a code path (§6).

## 4. Invariant rules (non-negotiable at every slice)

1. **One authorization + one audit pair per call, whichever door.**
   Dec07:33-34. The entry is a forwarder, never an authorization point
   (`entry/browser.rs:4-7`); the target runs the one admission
   (`device/device/src/http.rs:735-737` one-pass verify) and writes the one
   begin/end pair. A slice that needs a second check is wrong by
   construction — stop (§5).
2. **No two sources of authorization truth** (Dec07:45). Directory, router
   and minting move together to one control role; a device never trusts a
   second minting authority.
3. **Existing clients and tokens keep working.** Bearer shapes
   (`device/console/src/mcp.rs:1-21`), grant canonical message (shared type
   in `summrise-core`, `grants.rs:8-11`), assertion and enrollment wire
   shapes are unchanged by every slice. The one permitted break is a
   credential *retirement* with an explicit migration: loopback panel token
   (§6) and console session cookie (duty 2) — each retires only when its
   assertion-based replacement passes the slice acceptance, and the
   replacement speaks to the same page flows.
4. **Offline verification is the migration's safety property.** Devices
   verify grants/assertions against pinned roots without asking the issuer
   (`grants.rs:3-6`, `entry/proxy.rs:113`). Any change to who issues must
   preserve reconstructible canonical messages and pinned verification.
5. **Signed releases and Windows packaging** (Dec07:51; service packaging in
   `device/launch/src/win.rs:53-58`). Page/dist changes ship as signed
   artifacts; C2's directory-served page must carry a signed manifest so a
   mutable directory never becomes an unsigned code path (B5).
6. **Workspace isolation** (Dec07:127-129): the router is default-deny by
   workspace, the directory never returns another workspace's node, and
   refusal spellings name nothing the caller did not send
   (`protocol/directory.rs:15-22`; `router.rs:50-59` closed refusal set).

## 5. Risks and stop conditions

Stop the current slice (and return to the operator) if any of these fires:

- **B1 custody undecided at C4 entry.** If the workspace signing root's home
  is not ruled, C4 cannot start; forcing a default replicates the single
  point of failure C exists to remove.
- **MCP-over-mesh needs a second transport.** If C3's payload convention
  cannot express MCP streaming within the frame discipline (1 MiB cap,
  `frame.rs:18`, chunk kind at `:38`), stop and redesign the convention —
  do not widen the frame cap silently or bolt a parallel transport on.
- **Invariant breach in evidence.** Any acceptance run showing two
  authorization rows, a missing target audit pair, or a call answered
  without target admission stops the slice regardless of green tests
  elsewhere.
- **Revocation lag exceeds its bound.** Assertion life is short by design
  (5 min default, `assertion.rs:31`; epoch age capped, `grants.rs:124`), but
  grants may live 7 days (`grants.rs:24`) pinned to an epoch (`grants.rs:65`).
  If a slice cannot demonstrate stale-epoch refusal on every door, stop.
- **Entry exposure audit fails.** If C2's entry door is found reachable
  without assertion/host-gate protection on a non-loopback bind, stop until
  B2's ruling is implemented (see §2.3 bounds).
- **Windows lifecycle red.** Device lifecycle runs only on `windows-latest`
  (CI header); a slice that cannot go green there does not merge, however
  green Linux checks are.

Known accepted risks (documented, not stop conditions): entry-device
availability bounds a browser session (§2.4); relay-only devices pay relay
latency on terminal streams; the open policy profile's lateral-movement
trade-off (Dec07:134-136) is inherited unchanged.

## 6. Legacy retirement list (2026-12-13 supplemental ruling)

Nothing below is retained as an end state. "Retire" = deleted from the tree
at the named slice; per-slice rollback is redeploy-only (§3).

| Legacy item | Anchor | Retires at | Retirement condition | Acceptance evidence |
|---|---|---|---|---|
| Console binary + `SummriseConsole` Windows service | `device/console/src/main.rs:140` bind; port `config.rs:104` | C5 | C2–C4 acceptance green incl. relay-only device | CI green with crate absent; installer registers no console service (§3-C5) |
| Console shell (console-hosted page+gate as a distinct surface) | `device/console/src/http.rs:1-11` | C2 | Device entry serves page+identity as default | `gate:browser` against device origin |
| Loopback device panel (separate HTML surface) + panel token | `device/device/src/http.rs:706-715,252` | C4 (token path), surface with C2 default | Principal admission is the only panel credential (`http.rs:781` becomes the sole gate) | Panel routes answer via assertion only; token-header code deleted; audit rows unchanged |
| Page default embedded (`include_str!`) | `device/console-page/src/lib.rs:62` | C2 | Directory-served signed dist is default (`lib.rs:289`) | Page-only deploy without restart; `build-web.sh --check` green |
| Console session store + `/next` login-link | `auth.rs:28`; `http/console.rs:237` | C4 | Entry sign-in exchange covers browser login | No `/next` route; no `sessions.json`; sign-in e2e against entry |
| Console device channel (proxy leg) | `channels/request.rs:3`; `channels/*` | C3 | Mesh carries calls/streams (duty 7/10) | Mesh e2e + invariant tests; channel code deleted |
| Legacy frames-only grant | `config.rs:97`; refused at `http.rs:739` | C3 | Frames under principal/route credentials | No frames-grant mint or verify path remains |
| TS copies of migrated pure decisions (dual-implementation residue) | `device/console-logic` family pattern; oracle files e.g. `serviceUriWasm.test.ts` | Per family at its slice | TS retains only platform adapters (Date fields, `URLSearchParams`, `localeCompare`, ICU sort) — seams, not decisions | No pure decision implemented twice: pre-existing suite runs through wasm, oracle copy deleted after that family's suite is green through wasm |
| Opt-in door flags left as permanent switches (`SUMMRISE_P5_ENTRY`, `SUMMRISE_P5_DIAL`, `SUMMRISE_C1_VERIFY`) | `entry/browser.rs:31`; `mesh.rs:353`; `http.rs:740` | C2/C3 | Behaviour is default; flags deleted, not kept as compat | Doors mounted unconditionally in tests; flag names absent from tree |

## 7. Blockers — operator rulings required before the named slice

- **B1 (gates C4): signing-root custody.** Who holds the workspace
  grant/assertion/enrollment signing key in the end state — every enrolled
  device (replicated root), a designated control device, or signing
  performed only with the operator's holder key relayed through an entry?
  Rotation and revocation semantics follow from this choice; devices pin
  the root today (`control_plane.rs:5`), so rotation is a coordinated
  re-pin and must be designed, not improvised.
- **B2 (gates C2 default-on): entry bind policy.** May the entry door bind a
  non-loopback interface by default, or only behind an explicit deployment
  choice (policy, not compat)? Bounds exist (§2.3) but the default posture
  is an exposure decision.
- **B3 (gates C4): token-store home and offline behaviour.** Control-device
  store vs replicated workspace store; what revocation/minting does when
  the control device is unreachable, given revocation lag is bounded by
  credential life (`assertion.rs:33-35`).
- **B4 (gates C5 operations): broker/relay operation.** Standalone bins
  exist (`mesh/src/bin/`); which machines operate them for relay-only
  devices is an availability/ownership ruling, not a code question.
- **B5 (gates C2 acceptance): signed-dist integrity.** Directory-served page
  (§6) needs its signed-manifest shape ruled so page deployment stays
  inside the signed-release invariant (§4.5).
