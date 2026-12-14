# Console/device roles - design (2026-12-07)

> **Status banner (added 2026-12-13, body below unedited):** the §3/§7 rulings
> on approach sequencing — §3's non-goal "Removing the console binary in this
> phase" and §7's "B is the target … C stays the long-term vision" — are
> superseded by the operator instruction of 2026-12-13 and by
> `docs/superpowers/specs/2026-12-13-console-role-c-design.md`, under which
> **C (console as a role, not a process) is the target of this phase**. All
> other rulings in this document (§2 goals, §4 anti-goals, §5 constraints, §9
> workspace model) stand. The banner is the only change made to this file.

Status: DRAFT for Lead/operator approval. Supersedes no earlier record; relates to
`docs/design/design-ia-alignment.md` (UI IA) and `docs/ARCHITECTURE.md` (the hub).

## 1. Intent and why

Today the operator console is a single Windows service on a desktop machine
(DESKTOP-9VH92BJ, task `SummriseConsole`, SYSTEM) with the React page compiled into the
binary (`device/console-page/src/lib.rs:59` `include_str!("../../console/web/dist/index.html")`).

Measured consequences (this round):

- **No web-only deploy.** A copy or CSS change needs a console rebuild and restart, and the
  console carries the MCP proxy, so the restart can 502 the operator. (`console-deploy-ready.md`)
- **Availability depends on a desktop.** If that machine sleeps or reboots, the door is shut.
- **The console proxies the data plane.** Frames and terminal traffic pass through it, which is
  where most Stage B complexity came from (per-target feeds, queue slots, a 64 MiB worst-case
  assertion, backpressure, retry backoff, switch rate limiting).
- **The device already has a console-like surface**: the local panel on the device's loopback
  port, `127.0.0.1:<port>` (Overview / Activity / Terminal / Machine). The compiled default is
  **7737** (`device/shell/src/port.rs`); a published canary install bakes `--port 18090`, so the
  deployed canary device serves 18090 (`docs/OPERATIONS.md`). The console is a separate process
  with its own port (`device/console/src/config.rs` defaults to 18082).
- **The mesh already has the hard transport**: `device/mesh/src` has Ed25519 identity, a
  self-signed cert, a pinned-cert QUIC endpoint, length-prefixed frames, a signed rendezvous
  address book, a broker, STUN, NAT hole punching (`punch.rs`), a TCP relay and `relay_tls`
  (the relay forwards ciphertext it cannot read).

## 2. Goals

- Remove the console as a single point of failure and as a UI deploy bottleneck.
- Keep the device-side invariant: one authorization check per call and one audit row, whichever
  door the call arrives through.
- Keep every device reachable without inbound ports.

## 3. Non-goals

- Replacing MCP, or changing the record/audit design.
- Any logo or brand change.
- Removing the console binary in this phase.

## 4. Anti-goals (failure even if it "works")

- Two sources of authorization truth.
- Breaking existing clients or tokens.
- Depending on an unsupported pre-1.0 external project.

## 5. Constraints

- Windows service packaging, signed releases, the S5 UI baseline, and operator windows for
  device-side changes.
- The mesh transport exists and is pinned; the console channel and the local panel already exist.
- Migration must be reversible at every step.

## 6. Approaches

**A. Reuse the mesh; add two thin layers (service directory + control plane).**
The console keeps its process but is re-roled: static page host, directory, token minting and
relay. Devices register service names; the page talks to the directory which routes to devices.

**B. Restructure into control plane / router / node (the Agent Mesh shape), transport unchanged.**
Each device runs a node abstraction; the console splits into a control plane (enrollment,
policy, credentials) and a router (discovery, relay). The service namespace (`mcp://`,
`panel://`) becomes the addressing model.

**C. Console as a role, not a process (the Tailscale-like end state).**
Any device can serve the operator page and proxy to the others over the mesh; the console
binary disappears. Cheapest conceptually, but it requires a fully working mesh, shared
operator identity across devices, a bigger exposure surface, and the browser can only reach
the one device it opened.

**Trade-offs.** A is the smallest change that removes the single point of failure and the
deploy bottleneck, and it touches no transport. B gives the clear long-term shape and makes the
service model explicit, at the cost of a larger migration. C is the most elegant end state but
has the most preconditions and risk.

## 7. Decided

- **B is the target shape and the operator asked for it directly** (2026-12-07). The first slice
  is the one B needs anyway: the page as a static client (A1), then the service namespace, then
  the control-plane/router split. A remains the fallback if B's migration stalls.
- C stays the long-term vision, not this phase.
- The device-side authorization/audit invariant is non-negotiable.
- No external mesh dependency (rules out adopting `google/agentmesh` directly).

## 8. The A design (what a builder would implement)

1. **A1 - page decoupling.** Serve `device/console/web/dist` as static assets from nginx (or a
   static route in the console), not `include_str!`. A page change deploys without a console
   restart. Rollback = restore the previous dist.
2. **A2 - console roles.** Document and (where needed) split the console into: page host,
   directory, token minting, relay. The relay stays the only stateful hop.
3. **A3 - service directory.** Devices register their service names with the console on
   connect; the page resolves a name through the directory. The wire shape is versioned in
   `device/protocol`.
4. **A4 - routing.** The browser talks to the directory; the directory routes to the device over
   the existing console channel (no new transport in A). Data-plane traffic keeps today's path
   until B moves it.
5. **A5 - evidence.** Per step: the deploy without a console restart, the service resolution
   test, the rollback test, and the unchanged audit row shape.

## 9. Workspace (tenancy) model - Lead's call

The **workspace** is the tenancy unit: the console already uses that word and its id space, and
one noun per thing is the rule. Tailscale's tailnet is the analogue.

- **A workspace** has: an opaque stable `id` (`ws_<base32>`, never reused), a name, members
  (nodes and principals), a policy profile, a grant epoch, and the control plane's trust-root
  reference.
- **Joining.** A node enrolls once: the control plane issues a node credential bound to
  `(workspace id, node id, peer public key)`. A principal joins by signing in; the session
  carries the workspace and the principal id.
- **Roles** (per principal, per workspace): `member` (visibility), `operator` (may call the
  services it is granted), `admin` (members, tokens, policy). A node is not a principal: it has
  its own credential and no role over other nodes.
- **Device-to-device.** Same workspace = visible, and by default callable (the Tailscale model:
  the workspace is the trust boundary, ACLs restrict when needed). ACL entries can narrow this;
  cross-workspace access exists only through an explicit share.
- **Token scopes** carry the workspace id, the allowed service set and the role claims. The
  device re-checks on every call and writes the audit row with `actor`, `workspace`, `node`,
  `service`, `outcome` - the single-check invariant is unchanged.
- **Policy profiles.** `open` is the default for a single-owner workspace (every member may call
  every service in it, Tailscale's default ACL), and `strict` is the default for a workspace with
  more than one principal (explicit grants only). An admin can set either explicitly, and the
  change is audited. A workspace never silently changes profile.
- **Isolation.** The router is default-deny by workspace id: it never routes across workspaces,
  the directory never returns another workspace's nodes, and error text never discloses another
  workspace's device names (the same rule the MCP P1 review checked).
- **Identity binding.** Node identity is the existing Ed25519 peer id; the control-plane
  credential binds it to the workspace. A node presenting a mismatched workspace is refused.
- **Revocation.** Removing a member bumps the workspace's grant epoch; tokens carry the epoch and
  a stale one is refused.
- **Open profile trade-off.** `open` is convenient for a personal workspace but removes the
  lateral-movement brake; it is a profile, chosen by the owner, and multi-principal workspaces
  default to `strict`.
- **Migration.** The existing workspace id space is kept; the per-token `allowed` set becomes the
  ACL; the operator token becomes a principal session. Each mapping is reversible until the old
  path is removed.

## 10. What is left to the builder

## 10. What is left to the builder

- The service-name schema and the policy model for A3/B.
- Whether the console process moves to the always-on Linux host (recommended for availability)
  or stays on the Windows desktop until B.
- The migration order for enrollment and tokens.
- The acceptance thresholds (deploy time, restart-free UI change, zero-downtime proxy).
