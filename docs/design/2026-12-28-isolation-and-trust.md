# Isolation, page-holder trust and group transport (v2.2.16)

**Status:** design record and first enforcement for the v2.2.16 workstream A4/A5, the page-holder
destructive narrow and the group transport decision. It records what this release does **not**
build as plainly as what it does; no sandbox rewrite, plugin marketplace, self-hosted transport UI
or remote break-glass is added here. Plan: [2026-12-28-phase2-iteration-plan.md](2026-12-28-phase2-iteration-plan.md)
§4–§5. The approved group architecture remains
[2026-12-18-hostless-group-architecture.md](2026-12-18-hostless-group-architecture.md).

## 1. A4 — browser isolation

**What is enforced today (pinned in v2.2.16).** Every browser launch gets a fresh profile directory
`chrome-profile/run-<pid>-<nanos>-<counter>` under the device data root and passes it as
`--user-data-dir` (`device/device/src/capabilities/browser/chrome.rs` `profile_name`,
`launch.rs` `launch_once`). A profile is never reused by another launch, another task or another
process. The launched process tree is owned per launch (process group on Unix, kill-on-close job on
Windows) so closing the browser or ending the app takes its renderers with it. `sweep_profiles`
removes a profile older than a day, or one whose `SingletonLock` names no live process; a lock
naming a live process is kept so a browser the device can still observe is not broken. The
behaviour is covered by `capabilities/browser/tests/launch.rs`
(`a_launch_after_a_leaked_browser_uses_a_fresh_profile`, sweep tests) and the launch tests.

**Why this is the first enforcement.** Before v2.2.16 the fresh profile was an implementation
detail; it is now a stated product property: pages from one task do not inherit another task's
cookies, storage or sign-in state. The v2.2.16 evidence includes the existing tests and the
launch-profile review; no new browser dependency or sandbox mechanism is introduced.

**Limits and residuals (explicit):**

- Chrome's renderer sandbox stays on by default. `SUMMRISE_CHROME_NO_SANDBOX` (set and not `0`)
  adds `--no-sandbox` for hosts where the sandbox cannot run; that is an operator host decision and
  weakens page isolation.
- A fresh profile isolates browser state, not the device. Downloads and uploaded files share the
  device user's filesystem under the existing files rules, and a page can still reach any network
  the device can reach. There is no per-site allowlist, proxy pin or egress firewall.
- A browser process deliberately leaked outside the process tree can keep running until the sweep
  or the operator kills it; the sweep never deletes a profile whose lock names a live process.
- Browser-profile isolation is not a multi-tenant boundary between people sharing one OS account.
  The device user is the trust boundary (unchanged).

## 2. A5 — plugin trust and sandbox

**Trust model.** A plugin is a local MCP server installed by path. It runs as a child process with
the device user's permissions (SYSTEM when the service is SYSTEM) and can do everything that user
can do. There is no registry, signature check, capability subset or process sandbox today. The
product therefore treats plugins as **operator-installed trusted code**, not as untrusted apps.

**First enforcement (v2.2.16).**

- `plugins.add`, `plugins.remove` and `plugins.restart` are operator-only: they are never
  advertised on AI doors and are refused there before any side effect (v2.2.15 A3, kept). The
  local page and retained legacy/page doors keep the whole registry so the operator can install,
  inspect and remove a plugin. `plugins.list`, `plugins.inspect` and `plugins.logs` remain
  read-only observations.
- The page carries the warning that plugin code runs unsandboxed as the device user; the release
  notes, `docs/PRODUCT.md`, `docs/CONNECT-MCP.md` and the pilot kit repeat it.
- Every plugin add/remove/restart is an audited, attributed call. A plugin's own tool annotations
  (readOnly/destructive/idempotent) are hints the client shows and the gate still authorizes
  against the real registry rule; they are never an authorization input.
- No third-party marketplace, auto-update or remote install is added.

**Design for the next step (not built in v2.2.16).** A future release may add, in this order:
(1) a signed/allowlisted plugin manifest and a visible install warning tied to the exact bytes and
publisher; (2) a low-privilege helper process with an explicit capability set (files root, terminal,
browser, network destinations) and egress rules; (3) per-plugin audit attribution of the tools it
adds. Until then the operator-only installation rule and the unsandboxed warning are the boundary.
This is a design direction, not an approval or a commitment; the marketplace stays parked in
[2026-12-28-parking-lot.md](2026-12-28-parking-lot.md).

## 3. Page-holder destructive remote calls (`member_page_destructive`)

The group page bridge (`POST /api/group/mcp`) acts as the local page's holder on another member's
machine. In v2.2.15 its grant took `allow_destructive` directly from
`GroupPolicy::allow_member_destructive`, whose default was **true**: any member's page could run a
destructive tool on another member's machine without a per-call confirmation.

**v2.2.16 narrow:**

- `GroupPolicy::default()` now sets `allow_member_destructive: false`. A new group's page holder is
  therefore read-only toward other machines until a group admin explicitly opts in by proposing a
  policy change (`POST /api/group/policy` / hostless `policy` op). The policy field and the admin
  flow stay; only the default flips.
- The page bridge keeps minting the short-lived exact-tool grant with the effective policy value
  (`group/direct_mcp/caller.rs`), and admission still hard-denies a destructive page-grant call
  unless both the grant and the group policy allow it
  (`group/direct_mcp/admission.rs`). **Fleet tokens keep their own per-token consent:** the policy
  field narrows member *pages*, not a fleet token's `allow_destructive`, so a DSH fleet token
  minted with destructive consent keeps running `runs.exec`, `terminal.*` and `files.write` while
  the canary policy is false. The target receives the effective `allow_destructive` and applies
  its own authorization; a fleet call whose token lacks consent reaches that Ask, which on the
  2.2.14+ page fails fast `approval_unavailable` (no approval surface). Unclassified plugin tools
  stay hard-denied when the policy is false.
- Audit names the actor: page-holder rows use `page:<caller>:<page_holder>` (the caller device and
  the stable page holder), fleet rows use `token:<record>:<caller>` (plus the client-scoped
  `#<client_id>` in v2.2.16); the tool, decision and destructive refusal are on the same row.
  The page still shows the policy as "Allowed on the page" / "Not allowed on the page".
- **Applying a policy fence revokes existing fleet tokens.** The policy change advances
  `token_epoch` and drops every live fleet token — long-lived DSH tokens and outstanding QR invite
  tokens included — so the page's AI 接入 panel warns that a policy change needs a fresh invite/QR
  or a DSH reconnect, and `POST /api/group/policy` (and the epoch-bump route) returns
  `revokes_fleet_tokens: true`, `tokens_revoked` (applied or not) and a `warning` naming that
  re-onboarding step. The revocation is deliberate: a policy change is an admin boundary, and old
  standing tokens must not outlive it. (2.2.17)
- The remote machine page is read-only observation; the local workbench overlay and the page's
  own tools are for this machine. Stop/resume AI work remains local (tray, application menu,
  `scripts/operator-stop`), not a remote page control.

**Rollout check.** An existing group keeps its stored policy; the v2.2.16 canary `Local` group is
set to `member_page_destructive=false` during the rollout window and live verification reads it
back. An operator who wants the old behavior must turn it on explicitly; the release notes say so.

## 4. Group transport readiness

**Decision for v2.2.16: keep the accepted topology; document it and put it in the pilot runbook.**
The group runs over the private mesh with an untrusted broker/relay for rendezvous and NAT fallback
and the oracle STUN forwarder. The broker identity is pinned (see `docs/OPERATIONS.md`, "The mesh
broker's key: provisioning and rotation"). vm2 broker 8443 + relay 8444 and oracle STUN remain
required; **S5.8 is not met**. Self-hostable/configurable transport beyond the existing
`--mesh-broker`/`--mesh-relay` launch inputs is not added in this release, because the pilot can
run on the accepted topology and changing it would touch every member's deployment simultaneously.
This is an accepted residual, not a claim of readiness for arbitrary public infrastructure.

**Partition and rejoin.** Local work is local-first: a machine's page, tasks, tools, terminal,
browser and agent calls keep working with no group, no peer online and no broker reachable.
Membership, admin set, tokens and epoch changes are signed fence records that converge
deterministically after a partition heals; control operations (invite, token, policy, membership,
recovery) need the admin quorum online. A removed or offline device keeps its local data; the
remaining members enforce the newer epoch, and the removed device's changes are refused when it
rejoins. Presence and last-seen come from local observation, never from the broker. There is no
HA for an offline target, an offline admin quorum or a lost admin/recovery key.

**Failover.** A broker/relay outage stops new group rendezvous and direct group calls; local work
continues and group sync waits for the broker or a direct address. Broker key rotation follows the
dual-pin procedure in `docs/OPERATIONS.md`. Oracle STUN is a transport fallback only; no group
authority comes from it. The pilot runbook records how to check broker reachability, the pinned
identity and the local-only fallback before calling the group degraded.

**Pilot checkpoints.** The refreshed [docs/PILOT.md](../PILOT.md) asks the external operator to
observe (1) local work with the network/group unavailable, (2) a group read after reconnect, and
(3) that the policy page shows `member_page_destructive` as "not allowed" on a default group.

## 5. Residuals / OWNER

- No formal security review or penetration test; the B4 external pilot is an OWNER item.
- E2a is internal-trust signing only; public-trust Authenticode (E2b) is an OWNER decision.
- Plugin sandbox, per-site browser egress policy, self-hosted transport and remote break-glass are
  explicitly out of v2.2.16; the first two have a design direction above, the last two are parked.
