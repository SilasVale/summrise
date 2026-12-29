# Hostless (decentralized) group architecture — approved design (2026-12-18)

> **Status note (updated 2026-12-29, v2.2.20):** this is the operator-approved hostless group
> architecture (2026-12-18) and remains the group base. It was implemented (Slices 1–5 plus
> M1–M8/O8/O9/O10), merged to `main` at `5ef77ce9`, shipped in the 2.2.1 canary, and the hostless
> cutover (R-2/S5) was executed on 2026-12-20 (vm2 hub `role: node`, group `Local` 3/3 online); it
> is carried through `v2.2.20`, the current release ([RELEASE.md](../RELEASE.md)). Acceptance
> remains **accepted canary, PARTIAL / WAIVED** (signed 2026-12-20; `R-3` NOT RUN on 2026-12-20;
> the 2.2.15–2.2.20 acceptance addenda record the later reruns, rollbacks and cleanup). The
> status banners and state sentences below dated 2026-12-18/19/20 are the design record of that
> time, not current state; where they say a candidate is unreleased or the cutover was not
> executed, they describe the date written.

> **Historical status banner (2026-12-19).** This approved architecture remains the group base: the candidate
> (Slices 1–5 plus M1–M8/O8/O9/O10) was merged into `main` at `5ef77ce9` (local merge; not pushed,
> not released or deployed). The **final UI/MCP direction** (Task API, lean profiles, approvals,
> read-only observation, pause/takeover/handover, events/connections first-class with no polling,
> Option D Chinese AI-operations page) is implemented on top of it **in progress on branch
> `final-ui-mcp`** (not merged/released/verified); its contract home is
> [2026-12-18-mcp-api.md](2026-12-18-mcp-api.md) and its draft acceptance is
> [2026-12-19-final-ui-mcp-acceptance.md](2026-12-19-final-ui-mcp-acceptance.md) (all rows
> `NOT RUN — verification pending`). No group-state migration is added unless approval policy is
> made signed state (decision R2). Nothing below is rewritten; `v2.2.0` is untouched.

**Approval status (2026-12-18): APPROVED for implementation by the operator on 2026-12-18**
(after two independent reviews and two narrow re-check rounds reporting no remaining approval
blockers). Implementation started with Slice 1 and is complete since the 2.2.1 canary (see the
status note at the top). The operator
confirmed all 13 decisions in §13. This record supersedes the fixed "one group host" parts of
[2026-12-17-local-first-group-architecture.md](2026-12-17-local-first-group-architecture.md)
as the design for the post-2.2.0 hostless candidate; the shipped 2.2.0 runtime, its published
`v2.2.0` tag/mirror and the running canary stay unchanged until the replacement is proven and
migrated. The local-first page, private mesh, one data plane, no public console/vendor
dependency and no sign-in stay as approved. Product copy in
[../PRODUCT.md](../PRODUCT.md) may now be changed in the approved copy slice (not Slice 1).
Operator decision (2026-12-18): **keep Electron and the embedded React page unchanged in this
cycle**; no Rune UI/Tauri/native-UI rewrite is bundled with hostless group work.

Two independent reviews (security/distributed-systems and product/implementation-fit) and two
narrow re-check rounds reviewed this record on 2026-12-18. The first round's blockers (hard
fence, admin quorum/last-admin, admission/pairing, legacy-authority/rollback, target predicate,
O9/O10 budgets, page contract, scope/reuse) and the re-check blockers (batched admin removal,
record-id conflict arbitration, anchor scope/rotation, pre-removal invite re-admission) are
resolved; the final delta re-checks report **no remaining approval blockers**. Non-blocking
pins from the delta checks (re-fold on conflicting fences, canonical-head source for anchor
recovery, page deadlock state, `/mcp/all` vs `/api/group/mcp`, token-scope copy) are applied.
**Operator approval was recorded on 2026-12-18 (§13–§14); implementation has started with Slice
1, subject to its independent security review before merge.**

## 1. Intent

The operator chose a **fully hostless (decentralized) group**: a group has no fixed group host,
no host role and no host process that owns group state or routes every remote MCP call. A group
is the set of member machines; any member can create the group, invite another machine, operate
its local page, and call tools on reachable members directly over the private mesh.

The current 2.2.0 canary depends on a host role (`vm2`) and, for the 84T/9VH network, on temporary
reachability workarounds. Those are canary facts, not requirements of this design. A hostless
group still runs over the operator's private mesh and may use an untrusted mesh broker/relay for
rendezvous and NAT fallback, but no machine's group authority comes from being that broker, being
a "host", or holding a group-wide runtime subkey.

**Prerequisites carried from the 2.2.0 canary (not caused by this redesign; must be fixed in the
next candidate and covered by its acceptance records):** O8 — the local page `GET /` lacks
`X-Frame-Options`, CSP `frame-ancestors 'none'` and `Cache-Control: no-store`; O9 — the page's
`terminal.read` poll loop and refusal/audit storm (5,234 `txn_required` denies on 84T; 36 MB audit
file) and session ownership; O10 — remote MCP latency/timeout mismatch (p50 4 s, p95 15 s, 43 s
run vs 31 s gateway 502) and the 2 s/4 s client budgets. The hostless design must not repeat O9
or O10; §6.5/§6.7/§12 make them explicit gates.

## 2. What "hostless" means here

**Removed from the target architecture**

- The `hub`/group-host role as owner of membership, roles, tokens, grants, epoch custody, audit
  and presence.
- The host MCP router: group MCP calls are not forwarded through one machine.
- The host-side B7 ceremony as the only runtime signer: no machine holds an epoch subkey that all
  group authorization depends on.
- The host package/installation as the prerequisite for `Create a group`. Any installed machine
  can create a hostless group locally.

**Kept**

- One local-origin page per machine and the same page shape: six Machine tabs always, Fleet
  (Overview, Machines, Activity, Access) only when joined.
- Device identity (Ed25519 peer id), pinned mesh transport, private-mesh reachability, no public
  console origin, no login/cookie/operator token.
- Admin devices as the group's authority. "Hostless" does not mean "adminless": a closed group
  still needs admin-signed state changes and a one-time admin invitation to admit a machine.
- The local `/mcp/all` gateway as the stable AI-client endpoint on a member machine; `/mcp` and
  `/api/local/mcp` keep their local jobs.
- The mesh broker/relay/STUN as optional **untrusted transport infrastructure** (rendezvous,
  relay fallback, address discovery). It can run on a peer machine, the operator's box, or another
  private host without gaining group authority; peer identity and every group record are verified
  independently of the broker.

## 3. Goals, non-goals, anti-goals

**Goals**

1. Group state (membership, admins, invites, tokens, revocations, epoch) is replicated among
   members as signed records with hard, deterministic safety rules; no singleton owns it.
2. Remote group MCP calls travel directly device-to-device over the mesh; the target verifies
   authorization itself and audits; the caller's local gateway is not a trusted authority.
3. Any member can create a group, issue an invite (admin), join from an invite, leave or be
   removed, and use the page without a host machine.
4. Local machine tabs keep working with no group, no peers online, and no broker reachable.
5. Membership, admin-set, token and epoch changes converge deterministically after partitions
   and replay, with an explicit fence: a removed or compromised admin cannot have its concurrent
   or later output applied; the admin set can never become empty through admin records.
6. Preserve the local-first security posture: no public origin, no cloud, no browser login, no
   plaintext token in logs or replicated state, no group-wide signing secret at runtime.
7. Fix the carried canary defects the redesign would otherwise inherit (O8 local page headers,
   O9 session ownership/refusal loop, O10 end-to-end deadlines and budgets).

**Non-goals (v1)**

- No public federation, public discovery, phone/browser client or vendor cloud. Groups are closed
  and operator-administered on a private network.
- No proof-of-work/blockchain/crypto-economic Sybil resistance; admission is by admin invite.
- No Byzantine fault tolerance or linearizability of concurrent admin actions. Fences provide
  safety (stale-branch records are not applied), not availability; a fence may drop concurrent
  operations, which must be reissued.
- No consensus/global order on every MCP call; each tool call is authorized and executed at its
  target; local tabs never depend on group agreement.
- No HA for an offline target, an offline admin quorum, or a lost admin/recovery key.
- No automatic group-wide audit completeness when a member is unreachable; Fleet Activity shows
  the union of reachable members' group-scoped records and names gaps.
- No automatic migration or automatic downgrade; no cross-group operation; no per-user login
  inside a shared OS account; no anonymity.
- No promise that NAT traversal works without some reachable transport (direct private network,
  broker/relay, or STUN); broker/relay availability is an operator concern.
- **No UI-shell or UI-framework change in this cycle:** Electron and the embedded React page stay.

**Anti-goals**

- Rebuilding a "host" under another name (for example a privileged coordinator every call must
  pass through, or a permanently privileged admin machine required for ordinary MCP).
- Making a member's local data or local tools unavailable because the group is partitioned.
- Storing a group-wide secret on every member so a single compromised machine can sign as the
  group without an admin role.
- Trading the local-first page/no-console/no-sign-in rules for a web control plane.

## 4. Threat model and assumptions

- The operator's private network (LAN/Tailscale/ZeroTier/VPN) limits reachability; it is not a
  trust boundary. Device identities are pinned; the mesh authenticates peer ids.
- Members and admins are operator-controlled machines. A compromised member must not become an
  admin or forge another member's records; a compromised admin can exercise its admin role only
  within the canonical fence it has merged, and its stale-branch operations are not applied after
  a removal fence.
- Removed or offline machines may be hostile/stale: they keep local data, but remaining members
  refuse them once they have merged the fence; a removed machine cannot forge records without an
  admin key; a removed admin cannot mint/invite/remove in a branch that a later fence supersedes.
- The broker/relay/STUN are untrusted for authority: they may lie about addresses or drop/relay
  traffic, but cannot forge a peer's TLS identity or a signed record. Bounded work and rate
  limits apply; network DoS is out of scope.
- Clock skew is bounded for TTL checks (invite/code/grant expiry); causal record validity does
  not rely on wall-clock order. Replay of a signed record is idempotent by content id; replay of a
  bearer token is inherent and bounded by scope, expiry and revocation propagation.
- The local OS account is the operator boundary for a machine's page; local page calls stay
  loopback/same-origin gated.

## 5. Approaches considered

### A. Rotating coordinator (leader lease over the existing host code)

Reuse the 2.2.0 host store/router, elect a coordinator, transfer state on failure. Pros: reuses
`GroupHost`/control store/epoch-subkey code. Cons: still a host at any instant; needs leader
election, leases, fencing, state transfer; an offline quorum blocks control ops; not "fully
hostless". Rejected as target (only a fallback if the operator later asks).

### B. Fenced checkpoints + direct peer MCP (recommended)

Group state is a chain of **quorum-signed fence checkpoints** (full state snapshots) plus signed
operations referencing the current fence. There is no host; every member verifies and applies the
same deterministic state. Remote MCP is direct device-to-device; tokens/caller grants are verified
by the target against its merged state; presence is local observation; audit is local with
group-scoped fanout.

- Pros: hard safety fence; compact state (snapshot bounds growth); no consensus log; matches
  peer-to-peer mesh and local-first product; `Create a group` becomes local; partitions keep local
  tabs working; target always authorizes/audits its own tools; small closed group state.
- Cons: no linearizability; concurrent operations not included in a fence's snapshot are dropped
  and must be reissued; revocation/epoch propagation to an offline target is delayed; presence and
  audit are partial; more sync/UI state than a single host store; a single admin is still a trust
  and availability concentration (not a host).

### C. Consensus replicated state machine (Raft/PBFT) for group state

All members or a fixed committee agree on an ordered log. Pros: strong consistency. Cons: quorum
availability blocks control ops when a minority is offline; PBFT is heavy for a closed group of
1–16 machines; a committee can become a de facto host set; MCP calls do not need ordering.
Rejected for all state; quorum signatures are used only for fence checkpoints.

### D. Device-local autonomy only (no replicated group state)

Per-device config plus self-contained signed tokens; no shared membership/fleet/audit/presence.
Cannot provide join/remove, token list/revoke or group audit without per-machine manual work.
Rejected; it does not deliver a group.

**Recommendation: B**, with the fence rules in §6.2 and the admin policy in §9.

## 6. Architecture overview

```text
Every member machine (no host box, no host role)
┌──────────────────────────────────────────────────────────────────────┐
│ Electron shell → local page http://127.0.0.1:<port>/ (loopback only) │
│   Machine tabs · Fleet (joined) · group panel · Access               │
│        │ same-origin                                                  │
│ device runtime                                                        │
│   local APIs · local page MCP (/api/local/mcp)                       │
│   local /mcp (install token) · local /mcp/all gateway (fleet token)   │
│   group state replica (fence checkpoint + ops + local audit)          │
│   peer client: direct mesh RPC to members for MCP / sync / join/audit │
└──────────────────────────────────────────────────────────────────────┘
        │ pinned mesh sessions, one hop per call, peer id = device key
        ▼
   other members ── optional untrusted broker/relay/STUN (transport only)
```

There is no group host box. The mesh broker/relay may live on any machine (including a member),
but group authority never comes from that role.

### 6.1 Identity, records and domains

- Each device's identity is its Ed25519 key pair; the peer id is its public key hex. No new
  group-wide signing key exists on members.
- A **group id** is `SHA-256("summrise-group-id-v1" || canonical unsigned genesis body)`; genesis
  carries a random 32-byte nonce so two creates by the same device/name/second cannot collide.
- Group data is a set of signed records with a **content-derived id**. Canonical JSON (sorted
  keys, no floats), `record_id = SHA-256("summrise-group-record-id-v1" || canonical unsigned
  record)` where the unsigned record is `{v, group_id, kind, parents, body}`; signatures cover
  `"summrise-group-record-v1" || record_id`. Parents are sorted/deduplicated; signatures are
  sorted by signer device id. The id is stable before signatures are collected; multi-signature
  collection never changes it.
- **Domain separation:** distinct tags for group records, fence/recovery signatures, page caller
  grants, admin-acceptance signatures, token proof/migration bundles and mesh hello. Existing
  console `Grant` messages and mesh handshake signatures are never reused for group authority.
- Unknown future kinds are retained/ignored; unknown fields are not trusted. Orphans (missing
  parents) are pending, never applied; a member fetches missing parents or refuses; invalid
  ancestors never become valid later.
- Every record, token and call is for exactly one group and one machine: one group per machine
  remains the product rule. Creating or joining another group leaves the current one first.

### 6.2 Canonical fence checkpoints and the hard state rules

This is the safety core. The previous draft's "validate against causal ancestors, never delete"
left removed admins unfenced; the following rules replace it.

**Fence chain.** Administrative authority changes (admin set, policy, epoch, anchor) are
**fence records** that form one canonical chain; membership, invite and token changes are
**signed operations** referencing the current fence:

- Genesis is fence generation 0 (admins, name, members, anchor pubkey, epoch).
- A fence carries: `prev_fence` (must equal the current canonical fence id), `generation` =
  previous + 1, a **complete post-state snapshot** (no live invites — a fence clears them; group name; member set; admin set, a non-empty
  subset of members; token epoch; anchor public key; active token records and revocations; policy
  rules), a reason (`admin.add`, `admin.remove`, `admin.leave`, `policy`, `epoch.bump`,
  `compact`, `recovery`), and signatures.
- **At most one admin is removed/demoted by a fence** (`|T| <= 1`). Removing two admins takes two
  sequential fences (the second under the new admin set) or an anchor recovery fence. Removing
  one admin and adding an admin in the same fence is allowed only when the one-removal quorum
  below is met.
- **Eligible signer sets.** For a fence, `T` is the one admin removed/demoted (`admin.remove`) or
  leaving (`admin.leave`), or empty. `E(A, T)` is `A` when `T` is empty or the target is a
  voluntary `admin.leave` (the target's own signature counts), and `A \ T` for non-consensual
  removal/demotion (the target's signature does not count).
- **Canonical winner under concurrency:** at the same generation, a valid anchor-signed recovery
  fence wins over every admin fence; if several anchor fences exist, the lexicographically
  smallest `record_id` wins (anchor compromise is root compromise). Otherwise, let the valid
  admin fences at that generation each have an eligible set. If all valid admin fences have the
  **same eligible set**, the lexicographically smallest `record_id` wins; selecting among fences
  authorized by the same eligible set cannot add authority. If two valid admin fences have
  **different eligible sets** (for example removal of X vs removal of Y, removal vs no-removal,
  or a leave vs a non-consensual removal), **none is canonical** at that generation: the chain
  stays at the previous fence (a deadlock) until a recovery fence resolves it. A fence naming a
  losing or non-canonical fence as `prev_fence` is invalid; descendants are retained as history
  but never applied. The canonical chain can only extend from its head.
- **Re-foldable canonical state:** if a member applied an admin fence F1 at generation g and
  later receives a conflicting valid fence F2 at the same generation, F1 is retracted: the
  member re-folds canonical state to the previous fence (the common head), drops F1 and every
  operation included in or derived from it (they must be reissued), and stays at the previous
  fence until an anchor recovery fence resolves the conflict. If an anchor recovery fence at
  generation g is applied, it is canonical regardless of an admin fence already applied at g; the
  admin branch and its descendants become non-canonical and its ops are dropped. Applied state is
  therefore tentative at the latest generation until conflict-free; the state core snapshots
  pre-fence state (or can reconstruct it) to make re-folding deterministic.
- **Quorum (validated against the previous fence's admin set `A`, `q(A) = floor(|A|/2)+1`):**
  - **No admin removed** (add admins, policy, epoch bump, compact): `q(A)` distinct signatures
    from `A`. Every added admin must be a current member and must sign the fence body with an
    admin-acceptance signature (proof of key possession and consent); a non-member or
    unaccepted promotion is invalid.
  - **Non-consensual admin removal/demotion:** `q(A)` distinct signatures from `A \ {target}`
    (the target's signature is not counted). If `A \ {target}` has fewer than `q(A)` admins
    (one or two current admins), no admin fence can remove an admin; only the recovery anchor
    can. With `A = 3`, both other admins must sign; with `A = 4`, all three others; with `A = 5`,
    three of the four others.
  - **Voluntary admin leave:** `q(A)` distinct signatures from `A`, including the leaving
    admin's; the result must still contain at least one admin. With `A = 1` a sole admin cannot
    leave (anchor only); with `A = 2` both sign; with `A = 3` the leaver plus one other.
  - **Anchor rotation is not an admin fence power.** Only an anchor-signed recovery fence can
    set a different anchor public key; admin fences carry the current anchor key unchanged.
    This keeps a rogue admin quorum from disabling the offline break-glass; anchor compromise is
    root compromise (§9/§13).
- **Zero-admin invariant:** every valid fence snapshot has at least one admin; no sequence of
  admin fences can produce an empty admin set. Competing same-generation fences either resolve
  by the same-eligible-set rule or deadlock at the previous fence; losing branches are never
  applied.
- **Epoch rules:** a fence sets `token_epoch >= previous`. It must increase (at least +1) when an
  admin is removed/demoted/leaves, the policy changes, or recovery runs; pure admin additions and
  compaction may keep the epoch. Tokens/caller grants from older epochs are stale; the operator
  re-mints after an epoch bump. `epoch.bump` is a no-removal fence (`q(A)`); a sole admin can
  bump normally without the anchor.
- **Anchor recovery fence:** signed by the current anchor key, `prev_fence` = canonical head,
  `generation` = previous + 1. It may set a complete member set and a non-empty admin set
  (admins ⊆ members), set/rotate the anchor public key, and must bump the epoch. Any device
  newly added or re-admitted to the member set must sign an acceptance signature on the fence;
  keeping an existing member needs none. It may remove members (for example devices installed
  by a compromised quorum) and re-admit previously removed honest devices with their acceptance.
  It wins over concurrent admin fences at the same generation; it carries no live tokens because
  the epoch bumps and the operator re-mints. The anchor private key is generated and kept
  offline, never by the runtime; recovery is prepared as a fence body, signed on the offline
  medium, imported and verified against the anchor public key. Honest members accept a valid
  anchor fence even on a device that had been removed, and it can be used to rebuild the group
  from named known devices; a rogue quorum cannot rotate the anchor, and a rogue partition that
  ignores the anchor fence is outside the recovered group until it accepts it. Losing the anchor
  removes break-glass recovery; anchor compromise is root compromise.
  When recovery is prepared on a removed/offline device, its `prev_fence` must be the canonical
  head that device has verified; import the canonical head from an honest member/backup or sync
  first, and re-verify before signing. A recovery fence naming a stale or losing `prev_fence` is
  invalid (deadlock remains); the runbook names the canonical-head source.

**Operations (between fences).** Non-fence records are signed operations that reference
`fence_id` = the current canonical fence. An operation is applied only if its `fence_id` is the
canonical head (older-fence operations are ignored after a fence; concurrent operations not
included in a new fence's snapshot are dropped and must be reissued). The applied state is the
canonical fence snapshot plus valid operations referencing it.

| Operation | Signer / authorization | Rule |
|---|---|---|
| `invite` | current admin | single-use; role `member` only; random 128-bit code, hash stored; short TTL (proposed 10 min); `epoch` must equal current; live-invite cap; issuer must be admin in the current fence; a fence snapshot carries no live invites, so every fence invalidates outstanding invites and a fresh invite is issued after it; for a previously removed device the invite record's causal parents must include that device's latest removal/leave record; optionally bound to an expected device id |
| `invite.revoke` | current admin | cancels an unused invite |
| `member.add` | **joining device** (self-signed; exception to admin-signing) | references a valid unused, unexpired invite of the current fence and its `invite_id`; device must not already be a member; a re-joining device's invite must be causally after its latest removal/leave (pre-removal invites are rejected); author id = device id |
| `member.remove` | current admin | target must be a current non-admin member; removing an admin (or self-leave by an admin) requires a fence |
| `leave` | non-admin member (self-signed) | removes the author; admin leave requires a fence |
| `token.mint` | current admin | explicit non-empty device id list only (no all-machines wildcard); every scoped device must be a current member; token epoch = current epoch; hash-only metadata; tools/allow_destructive/expiry; live token cap |
| `token.revoke` | current admin | monotonic tombstone; never reversed by replay |
| `settings.rename` | current admin | caused-last rename; concurrent renames resolved by record id |
| `admin.accept` | added admin device | acceptance signature is carried on the fence; no standalone record |

- **Invite single-use under concurrency:** among valid `member.add` operations referencing the
  same `invite_id`, the one with the lexicographically smallest `record_id` is applied; all others
  are ignored (history retained) and do not consume the invite; a losing device retries with a
  fresh invite. Re-joining after removal requires a fresh invite whose `parents`/causal ancestry
  includes that device's latest removal/leave record; a pre-removal unused invite cannot re-admit
  the removed device. Every fence clears outstanding invites (no live invites in a fence
  snapshot), and operations
  referencing an older fence are ignored. Invites are always one-time; binding an invite to an
  expected device id is available when the operator knows the machine, while a bearer invite's
  stolen-code race remains an operator risk (single-use, short TTL, rate limits).
- **Member removal/leave effects:** removes the device from the member set; invalidates (tombstones)
  every token whose scope includes that device; a pre-removal unused invite cannot re-admit that
  device (the fresh invite must be causally after the removal/leave); other outstanding invites
  keep their own issuer/epoch rules; holds the device's roles (admin handled only by fence).
  Re-admission needs a fresh invite and does not revive old tokens. A removed device's local
  `/mcp/all` cannot forward: every remote target requires the caller device to be a current
  member, not just a valid token.
- **Token/epoch effects of fences:** a fence snapshot carries active tokens at the new epoch only
  when the epoch is unchanged; when the epoch bumps, old-epoch tokens are dropped/stale and the
  operator re-mints. Removing/demoting an admin bumps the epoch, so that admin's earlier and
  concurrent tokens/invites/grants are stale; removing a non-admin member revokes only tokens
  scoped to it (membership check also applies), and its pre-removal unused invite cannot re-admit
  it. Token mint/revoke concurrent with a fence and not included in its snapshot is dropped and
  must be reissued; the page warns during admin changes.
- **Tie-break / last writer:** concurrent ops of the same kind apply in deterministic
  `(causal order, record_id)` order; revokes/removals win over concurrent adds/mints; a later op
  causally after a revoke may re-add only with a fresh invite/token; renames use causal last
  writer, `record_id` tie-break. A record in a non-canonical fence branch is never applied.
- **Fence snapshot integrity:** signers reconstruct the post-state snapshot deterministically from
  the previous fence snapshot plus the operations in the fence's causal ancestry, verify the
  snapshot hash before signing, and reject unknown/conflicting content. Verifiers check the
  canonical chain, snapshot shape/invariants (`validate` rules: non-empty admins ⊆ members, caps,
  epoch monotonicity) and signatures; snapshot size stays within one mesh frame (1 MiB).
- **Caps and growth:** state is bounded by the fence snapshot and live operation caps (proposed:
  16 members, 16 live invites, 64 tokens including tombstones; group size 16; operator decision).
  When a cap is reached, new operations that would exceed it are refused with a named
  `state_cap_reached`; an admin quorum can run a `compact` fence to prune expired tokens/tombstones.
  Concurrent operations crossing a cap are resolved deterministically by `record_id`; excess is
  ignored. Pending/inbound buffers and per-peer rate limits are local (not part of valid state)
  and never affect convergence.

### 6.3 Group lifecycle without a host

- **Create:** any installed machine creates a group locally: generates genesis (nonce, name,
  anchor public key provided/imported, itself as first admin, epoch 1) and shows an invite panel.
  No host service, port, address or package is created. The recovery anchor key pair is generated
  offline (external tool or a one-shot setup command whose private key is exported and removed
  from the runtime machine); the runtime stores only the public key. No host install path exists.
- **Invite format:** the signed `invite` record lives in group state (code hash only). The
  operator-facing **invite token/URI** contains the group id (64-hex), invite id, one-time code
  and **unsigned bootstrap hints** (2–3 member peer ids plus either direct addresses or broker
  URL(s) with their trust pin/config, or a pointer to local config). Hints are hints, never truth:
  the joiner pins each peer's identity (peer id), verifies the genesis hash and signed state, and
  only needs a reachable address/relay path; a broker hint is untrusted transport and its TLS
  trust must be configured/pinned for TLS brokers. A new group recommends including the admin
  machine and one or two online members; if only the admin is listed and it is asleep, join fails
  with a named error and the operator can add another bootstrap hint (or direct address) from any
  member's group panel.
- **Join before membership:** a non-member may only use a pre-membership join RPC (`join.fetch` /
  `join.submit`, names final at implementation), rate-limited per invite/peer/IP, capped in size,
  and only after presenting the invite code and invite id. It exchanges the genesis/fence
  chain/invite/members needed to verify the join; it never exposes tokens, audit, MCP or general
  state. A contacted member that has not merged the invite answers `invite_not_synced`; the joiner
  tries another bootstrap hint or retries with backoff. On success the joiner signs `member.add`
  and submits it; members verify invite signature/hash/epoch/TTL/unused status, verify the joining
  device is the author, and merge it; the joiner stores group state and becomes a member. If the
  invite is expired/used/revoked/old-epoch or the group id/state fails verification, no state
  changes and the page shows a named error.
- **Admin promotion (pairing):** only a current **member** can be promoted. An admin selects the
  member from Fleet (no bare 64-hex typing); the target's page receives a promotion request and
  its local operator confirms, producing the target's **admin-acceptance signature** on the fence
  body. The promoting admin collects that signature plus the current-admin quorum `q(A)` (the sole
  admin in a 1-admin group; both admins in a 2-admin group; two of three in a 3-admin group) and
  publishes the fence. The target becomes admin only when
  the fence is applied; an unaccepted/non-member promotion is invalid. A one-time pairing code
  may correlate delivery/UX, but possession of a code alone never grants admin. If the target is
  offline, the request waits; the page shows pending-signature state. Promoting the target in a
  1-admin group needs only the existing admin (plus target acceptance); in a 2-admin group both
  existing admins must sign; in a 3-admin group any two existing admins. A compromised admin in a
  2-admin group cannot be removed by the other admin's fence; the anchor is the break-glass.
  This replaces the 2.2.0 host-side `pair`/`pair.redeem` semantics.
- **Leave:** a non-admin member signs `leave`; peers merge it. An admin leaving uses an
  `admin.leave` fence in which the target's own signature counts toward `q(A)`; with 2 admins
  both sign, with 3 admins the leaver plus one other; a sole admin cannot leave without the
  anchor. The page refuses/warns with the exact next action.
- **Remove:** a non-admin member is removed by a current admin op; removing/demoting an admin is
  an `admin.remove` fence (`q(A)` signatures from the other admins; two admins cannot remove one
  another without the anchor, three admins need both others), with optional membership removal in
  the same fence snapshot. Once merged, peers refuse the removed device's group RPC/MCP calls;
  its page shows local-only after sync (`not joined`), keeps local data, and any tokens scoped to
  it are tombstoned. It may remain reachable in a partition until it syncs; peers enforce on
  their side.
- **Rename:** `settings.rename` op; fence snapshots carry the name. Page copy and group id do not
  change.
- **Co-signing and pending proposals:** a fence body/snapshot hash can be proposed by any admin
  over mesh (`fence.propose`) or exchanged as a signed blob for offline admins. Recipients verify
  the previous fence, snapshot reconstruction and hash before signing; signatures are returned
  and assembled; signatures never change the record id. The page shows pending proposals, who
  signed, expiry/withdraw, and "waiting for another admin"; no privileged proposer exists. The
  recovery anchor signs the same way on the offline medium. Every signature request/response is
  audited locally; a proposal is not authority until the threshold is met.
- **Minimum admins (recommendation):** 3 admins is the recommended minimum for **anchor-free**
  recovery: any two can remove/demote a compromised or lost third (and add admins/policy/epoch by
  two), while one compromised admin cannot remove either other or rotate the anchor. With 2
  admins, all admin-set/policy/epoch changes and voluntary leave need both; **non-consensual
  removal of an admin is impossible without the anchor**, so a lost or compromised admin requires
  the break-glass anchor. With 1 admin, normal operations, epoch bumps, invites and adding an
  admin work (plus target acceptance), but self-removal/leave/loss requires the anchor. Create
  should offer adding admins before invites; the page warns about 1-admin/anchor, 2-admin/anchor
  and 3-admin/2-of-3 behavior.

### 6.4 Presence

No host derives presence. Each member keeps the member peer set from its canonical fence
snapshot and bootstrap/direct address configuration; it opens/keeps mesh sessions or handshake
probes and records **local observation** time. Fleet presence is this machine's observation:
online when an authenticated mesh session/probe succeeds within a short window (proposed 45 s);
offline/last-seen from the last local observation. Peer-reported timestamps are not treated as
observations; if a peer hint is shown at all it is labelled peer-reported. Presence is advisory
and never authorizes a call or changes group state. The page says "as seen by this machine"; the
group chip/tray state reflects whether this machine has reachable members, not a global claim.
With no mesh broker, members need configured direct addresses (LAN/Tailscale MagicDNS/hosts).
Probes are bounded and back off; they do not run at 1 Hz.

### 6.5 Remote MCP routing, verification, sessions and deadlines

The MCP door shapes stay compatible at the edge; the host aggregate/router is removed:

| Door | Where | Credential | Reaches |
|---|---|---|---|
| `POST /api/local/mcp` | local device, loopback same-origin | none | this machine, page tabs |
| `POST /mcp` | local device | device install token (`<data>/token`) | this machine, local AI client |
| `POST /mcp/all` | local device gateway | fleet token only (AI clients) | a group member named by `device` (required; single-device default preserved: if omitted and token scope resolves to one device, that target is used; ambiguous/empty → refusal) |
| `POST /api/group/mcp` | local page group proxy | loopback page gate; caller device signs page grant | remote machine tabs/tools; same direct path; never opened by an AI token |

- **Direct one-hop call:** the caller resolves the target against the canonical member set
  (unknown/removed/non-member collapse to `unknown_device`, anti-oracle), opens a mesh session
  directly to the target peer (advertised candidates, relay, or direct address), and sends a
  mesh `group.mcp.call` frame carrying the target, trace, JSON-RPC body, caller device id, epoch,
  and **exactly one** credential: a fleet token (presented unchanged) or a **page caller grant**
  signed by the caller device. Page caller grants are accepted only on `/api/group/mcp`;
  `/mcp/all` accepts fleet tokens only. The target never forwards to a second device.
- **Page caller grant (for multi-call page workflows):** the local page is loopback-authenticated;
  its device issues a short-lived (proposed 5 min, renewable) signed grant binding domain
  `summrise-group-page-grant-v1`, group id, caller device id, target device id, target epoch,
  issue/expiry, nonce/jti, a **stable page-holder id** (derived from the page tab/device/target,
  independent of the grant nonce/jti and surviving renewal), `allow_destructive` per page policy (members can operate group
  machines from the page, matching the 2.2.0 page; see decision), and scope `page` (registry tools)
  or `tools_list`. It is not a fleet token and never opens AI-client doors. Calls carry the grant
  plus the exact target/tool/trace; the target verifies the grant signature by the mesh caller id,
  caller membership, group/fence/epoch, nonce replay cache, expiry with bounded skew, and scope
  (exact tool; `tools/list` requires the catalogue scope). A page grant is bound to the caller
  and target, so it cannot be replayed by another member; it enables create→txn.begin→read/write→
  commit workflows under one holder identity. Renewal reissues a fresh jti/expiry for the **same
  page-holder id**, so open sessions/transactions are not orphaned when a 5-minute grant is
  renewed. Grants are cached/refreshed locally, never logged or replicated.
- **AI token calls:** the caller gateway forwards the opaque token. The target verifies: the
  **caller device is a current member** (every remote call, not only page calls), token record is
  in its merged canonical state (or attached `token.mint`/fence proof records verify and are
  merged), hash matches, not revoked/expired, epoch equals the target's current canonical epoch
  (or the caller attaches a verifiable canonical fence/epoch chain proving the same; a caller
  cannot assert a higher epoch without proof), scope includes target, tool is covered,
  `allow_destructive` for destructive tools, and token kind/door rules. A removed machine's
  gateway therefore cannot forward any token, even an unrevoked fleet token. A token minted
  concurrently with a fence is dropped/reissued per §6.2.
- **Epoch proofs:** a caller may carry the canonical fence record (and ancestors missing at the
  target) that establishes a newer epoch; the target verifies the fence chain/signatures/invariants
  and merges it before deciding. If it cannot verify, it refuses stale/unknown or syncs and
  retries; it never lowers its epoch or accepts a bare epoch number. Missing-parent pending rules
  apply.
- **Failure responses:** target offline/unreachable → `503` + `Retry-After`, local tabs
  unaffected; unknown/removed/non-member caller or target → generic refusal; stale epoch → `401`
  stale-epoch; oversize/oversize-after-encoding → `413` before mutation; malformed frame → closed
  refusal; one device only, no second hop.
- **Session and transaction ownership (O9):** target sessions and transactions are bound to a
  **holder** = caller device + stable holder identity (page-holder id for page workflows, token
  id + caller for token calls). Only the
  holder may read/attach/write/close its session or use its transaction; `terminal.list` shows
  owner labels; `terminal.read` on a foreign session returns a distinct `session_not_owned` (not
  `txn_required`), and the page must never auto-attach/poll a foreign session. On
  `session_not_owned`/`txn_required`/`session_required` the page stops polling, backs off with
  jitter, and shows a named state; target per-caller/tool refusal rate limits and bounded refusal
  caching/audit aggregation prevent a refusal storm. AI tokens have a stable holder per token id
  + caller; page holder is the stable page-holder id per page tab/device/target and survives grant
  renewal (renewal never changes the holder id). Moving a bearer token to another gateway/caller
  creates a new holder and therefore loses its sessions (documented); a member cannot read another
  member's or AI client's session. `terminal.close` and diagnostic reads work for the owner without forcing a
  new txn where the session owner is already authenticated. Audit rows include tool, caller,
  credential id/kind (never secret), session/txn id, duration and outcome.
- **Deadlines/cancellation/budgets (O10):** one deadline hierarchy: caller HTTP timeout > caller
  gateway deadline > target return-or-timeout point > tool budget. Pin the class table (the
  client's own timeout must be set above the class; a client using a short default must raise it
  or use an async run):

  | Class | Gateway deadline | Caller HTTP timeout (min) | Target returns result/timeout by | Tool budget inside target |
  |---|---|---|---|---|
  | non-`tools/call` (list/read/etc.) | 30 s | 35 s | 25 s | 20 s |
  | ordinary `tools/call` | 60 s | 65 s | 55 s | 50 s |
  | `runs.*` (long-running) | 630 s | 640 s | 625 s | 620 s; explicit async run may return a run id by 625 s and be retrieved later |

  The caller sends the deadline; the target must return a structured timeout/cancel result before
  the gateway deadline, never a gateway 502 while a tool keeps running. A 43 s `runs.exec` must
  return its result or a structured timeout/cancel, not trigger a gateway 502; an explicit async
  run returns its run id within the budget. Target kills the process group on its own timeout.
  The long-`runs.exec`/gateway-timeout regression (43 s, and an attempted over-budget call) stays
  an acceptance gate; a caller configured with a 60 s HTTP timeout is documented as insufficient
  for `runs.*` and must use the 640 s floor or async. Caller disconnect/cancel sends
  a best-effort cancel over the mesh: a not-yet-started tool is refused; a running tool is
  cancelled when supported; `runs.exec` defaults to cancel on caller disconnect, while an explicit
  async run may continue and be retrievable through its run id. Stage timings are recorded:
  caller gateway (auth/verify, peer lookup/dial, send/wait, response) and target (admission/auth,
  tool execute, encode/return); every 5xx/timeout carries a trace and error cause; target offline
  is 503, timeout is 504/timeout payload. The page's local status is local (no 2 s host RPC);
  peer probes/fanout have separate short budgets (§6.7). The 2 s READ/HEARTBEAT and 4 s action
  budgets are replaced/retuned from measured hostless latency before the candidate is accepted
  (2.2.1).

### 6.6 Tokens, epoch custody, metadata and removal coupling

- **Tokens** stay opaque random bearers (`srm_…`); only SHA-256 hash + metadata are replicated.
  `token.mint` records carry id, name, kind (`fleet`; see device-token decision), device ids,
  tools, `allow_destructive`, created/expiry, issuer, epoch and admin signature. Plaintext is
  shown once on the minting machine and never replicated, logged or synced. Token lists show
  issuer/scope/expiry/epoch; `last_used` is **not replicated per call** — hostless Access does not
  promise per-token last-used (it is dropped/relabelled "not tracked; see Activity" unless a
  bounded local observation exists); this avoids a replicated write per call.
- **Device scope is an explicit non-empty list, never an all-machines wildcard.** A fleet token
  lists the exact member device ids it may reach; adding a member does not silently widen it
  (the operator mints/updates a token for it). Any removal tombstones tokens whose scope includes
  the removed device; other scopes are unaffected. This keeps revocation and target checks
  deterministic and avoids "all current members" ambiguity.
- **Metadata visibility:** every member's device stores replicated token metadata (names are not
  plaintext tokens). Page Access token management remains admin-only (member calls refused);
  audit/Activity may show token ids/names to members as needed for traceability; operator
  decision in §13. The page is not a confidentiality boundary against the member's own OS account.
- **Token kinds/doors:** v1 hostless group calls use **fleet tokens** on `/mcp/all` and the local
  install token on `/mcp`; the legacy `device` kind / host-private `/mcp/<device>` door is retired
  for hostless (migrated device tokens are re-minted as fleet tokens or replaced by local
  `/mcp`). `/api/group/mcp` is the page's remote door, never opened by an AI token.
- **Epoch custody (B7-equivalent):** genesis/fence admin keys sign authority; there is no runtime
  epoch subkey or root seed. A fence's `token_epoch` is monotonic; epoch bumps (admin removal/
  demotion/leave, policy change, recovery, explicit bump) invalidate lower-epoch tokens
  and page grants. Targets enforce the highest canonical epoch they have merged; callers may
  carry proof to accelerate; partitioned targets eventually sync (eventual revocation, explicitly
  accepted). The offline **recovery anchor** replaces the offline root: public key in the fence
  snapshot; private key held off runtime machines; an anchor-signed recovery fence resets the
  member/admin sets (a non-empty admin set; newly added/re-admitted devices sign acceptance),
  rotates the anchor and bumps the epoch. **Only an anchor-signed recovery fence can change or
  rotate the anchor public key; admin-quorum fences cannot**, so a rogue admin quorum cannot
  disable the offline break-glass. Losing the anchor and all admin keys makes the group
  unadministrable (new group/restore); losing the anchor alone means normal operations continue
  by admin quorum but no break-glass recovery remains (operator decision: back up/rotate the
  anchor via an anchor-signed ceremony).
- **Coupling summary:** member.remove/leave (non-admin) → membership removed + scoped tokens
  tombstoned + caller-membership check blocks its gateway + pre-removal invites cannot re-admit
  it; no global epoch bump. Admin remove/demote/leave (quorum `q(A)` from the other admins for
  non-consensual removal; target-included for voluntary leave), policy change, recovery → fence
  + global epoch bump, all old tokens stale; operator re-mints. Re-admission requires a fresh
  invite (causally after removal) and new tokens. Retiring a device is a collective act: with
  3+ admins the other admins can remove a compromised one; with 1–2 admins a compromised admin
  requires the anchor (2 admins cannot remove one another without it).

### 6.7 Audit and fanout

- Each machine keeps local audit for calls it served and calls it forwarded. Every row is tagged
  `scope: local` (page/local MCP) or `scope: group` (group MCP served/forwarded), with tool,
  outcome, caller/peer, credential id/kind (never plaintext), session/txn id, epoch, trace and
  duration. No payloads.
- **Fleet Activity fanout reads only `scope: group` rows** from reachable members over a
  member-authorized read RPC; local-only history never leaves the machine. Merge by trace/time;
  caller and target rows for one call join by trace (target row authoritative for served result;
  caller outbound row shows sent/unacknowledged when target unreachable); duplicate pairs are
  collapsed; refusals included with error kind; observation time and unreachable member names are
  shown. Activity is advisory ("from reachable machines, not a complete record"), not
  tamper-evident against a compromised member. Retention is per-device; fanout reads are bounded
  (proposed: page 5 s overall, 1.5 s per peer, at most 200 rows/peer/page; parallel fanout with
  jitter/backoff; only while Activity is open or on manual refresh, not 1 Hz). A member sees group
  rows; audit metadata visibility is an operator decision (§13).
- The page's Fleet Overview/Machines reads local canonical state immediately; presence and audit
  are separate optional observations with per-peer errors and Retry, never blocking local tabs.

### 6.8 Transport, discovery and bootstrap

- Mesh transport keeps pinned TLS identity, signed hello/challenge, broker rendezvous, STUN and
  relay fallback. No group authority attaches to broker/relay state. Broker/relay may be hosted
  on any peer/operator box; it is untrusted transport.
- Address discovery without a broker requires configured direct addresses: Tailscale
  MagicDNS/100.x, LAN addresses, or an operator hosts list. Recommended small-operator default:
  direct private mesh addressing (for example Tailscale) plus an optional broker/relay on an
  always-on peer/box for NAT fallback; state which machine runs it, and that if it is removed or
  offline direct addresses must still work or another broker configured. The current canary
  transport workarounds (84T local broker, oracle STUN proxy, bridge reverse tunnel) are
  temporary; the bridge/work path stays untouched, and the broker/STUN forwarder remains only as
  long as needed for the canary and is retired when hostless direct reachability is proven (§10).
- Invite bootstrap hints are unsigned data (2–3 peer ids + either direct addresses or broker
  URL(s) with their TLS pin/trust configuration); genesis hash and signed fence chain are the
  truth; a broker hint is untrusted transport and must not be trusted without configured/pinned
  TLS. No auto-learn of group identity from routed control facts (the 2.2.0 host_peer_id
  auto-learn removal stays).
- All-to-all peer sessions acceptable at the proposed cap of 16 members; presence/sync/audit
  fanout load is measured at N=16 before fixing budgets. No public listener/DNS/TLS.

## 7. Page and product impact

The page shape stays one local page: Machine six tabs always, Fleet only when joined, same rail
and group panel patterns; Electron and React remain (operator decision). The **group contract**
changes from host-shaped to local-state + peer-observation:

**Read model (names final at implementation; shape pinned before UI code):**

- `GET /api/group/status`: local canonical state, always available even with no peer reachable:
  `{joined, group:{id,name}, role, admins:[...], policy, token_epoch, members, sync:{last_merged_fence,
  last_synced_ms, state:"fresh|stale|syncing|waiting_for_peers", reachable_peers, total_peers,
  pending_proposals, admin_conflict?}, removed?}`. `admin_conflict` is present when the member
  has seen valid conflicting admin fences at one generation: canonical state stays at the
  previous fence, admin changes are paused, and the page shows the recovery-needed state. No
  host address/host-peer-id; `joined` comes from local fence
  state, not a host RPC. If a removal fence is merged, `joined:false, removed:true` and local
  data remains; a device in a partition keeps its last local state and shows sync stale.
- `/api/group/fleet`: local member/admin facts plus per-peer presence observations ("as seen by
  this machine") and last-seen; partial peer failures named.
- `/api/group/audit`: group-scope fanout result with per-member availability, observation time
  and partial warning.
- `/api/group/tokens…`: admin-only list/mint/revoke from local state + sync; member calls refused.
  The scope picker lists explicit current member devices and refuses an empty selection; the
  legacy "all group machines" scope label is removed (migration materializes legacy scopes to
  explicit ids or the operator re-mints; §10).
- Invite/create/join: local actions; invite code/URI + bootstrap hints; no host address input.
  Any fence (admin change/policy/epoch/compaction/recovery) clears outstanding invites; the
  invite page warns that existing codes must be reissued after an admin change.
- Admin promote/pair: pick a current member; target accepts locally; pending/signature states.
- Fence proposals/co-sign/recovery: admin-only pending list, sign/withdraw, offline blob
  import/export, anchor recovery import (namespace/execution per §10/§11); no host-only ceremony.
- Remote MCP: `/api/group/mcp` local page proxy → page caller grant → direct target call.

**State table (page and tray must distinguish):** not joined (local-only); joined fresh with
peers; joined with zero peers reachable (still a member; local tabs work; cached Fleet facts +
peer-unreachable error + Retry); joined stale/syncing (last merged fence/time; pending actions
may need reissue); specific peer unreachable; pending co-signature (admin action waiting); target
admin acceptance pending; removed after sync (local-only, local data preserved); removal pending
sync (cached membership until sync); admin-change conflict/deadlock (two valid admin fences at
the same generation with different eligible signer sets: chain stays at the previous fence,
admin changes paused, page explains only an anchor recovery fence resolves it and that
fence-included ops/invites are reissued); recovery needed (lost admin/anchor states). The old
"Group host is not answering"/`Host unreachable` state and `host` field disappear.

**Copy and assets after approval (not before):** start at `docs/PRODUCT.md` (Record, Reachability,
group definition, operator boundary, grants, pillars 2/3/6, surfaces, "Not a public service",
"Not highly available"), then `README.md`, `docs/QUICKSTART.md`, `docs/CONNECT-MCP.md`,
`docs/ARCHITECTURE.md`, page/onboarding/join/create/panel/footer/Access/Activity/tray strings,
and landing copy (English + `lang-zh`, content-hash/fingerprint flow). Copy must remove the
current "all group machines" token-scope label and the host/host-address framing, and explain
invite reissue after admin changes, co-sign pending/deadlock, and recovery. The 2026-12-17 acceptance
checklist is host-shaped; a hostless acceptance record supersedes affected rows (GRP, ROL, MCP,
OFF, UPG and v1 boundaries) before implementation. This draft leaves those files unchanged.

## 8. Security analysis and limits

| Threat / failure | Rule / mitigation |
|---|---|
| Non-member or removed device calls MCP | Target verifies caller membership and token/page grant in canonical state; removed peer refused once fence merged; page/token paths both require caller member. |
| Removed/compromised admin's stale-branch records | Canonical fence checkpoints: only the canonical chain applies; ops reference current fence; a removal fence drops/epoch-bumps old admin authority; operations not in the new snapshot are ignored; anchor recovery resets membership/admins from named devices with acceptance. |
| Forged membership/token/role | Fence/operation signatures verified with domain tags; admin quorum/acceptance rules; no host/broker assertion trusted. |
| Zero admins / admin lockout | Non-empty admin set invariant in every fence snapshot; at most one admin removed per fence; non-consensual removal needs `q(A)` signatures from the other admins (1–2 admin groups: anchor only); self-leave needs `q(A)` including self and leaving one admin; competing fences with identical eligible sets resolve by `record_id`, different eligible sets deadlock until anchor recovery. |
| Sybil device joins | Member-only invites are admin-signed, one-time, 128-bit code hash, short TTL, epoch-bound, single-use with deterministic winner; admin promotion requires target acceptance + member + quorum; no admin-role invites. |
| Invite race / replay | Lowest `record_id` among valid `member.add` for one invite wins; losers ignored; every fence clears outstanding invites and old-fence ops are ignored; re-join needs an invite causally after the latest removal/leave; pre-membership RPC rate-limited and exposes only join data; optional binding to the expected device id. |
| Compromised admin | With 3+ admins the other admins' `q(A)` removal fence bumps epoch and invalidates its tokens/invites; 1–2 admin groups need the offline anchor because no admin fence can remove an admin; admin fences cannot rotate the anchor; anchor recovery can reset members/admins with acceptance; anchor compromise is root compromise. |
| Stolen bearer token | Hash-only registry; scope/device/tools/expiry/allow_destructive/epoch at target; caller must be member; revoke monotonic; epoch bumps fence old tokens once merged; plaintext never replicated/logged. |
| Replay of records/grants | Content ids, idempotent merge, monotonic tombstones, fence epoch, single-use invite/grant nonces, bounded replay cache; page grants bound to caller/target/group/epoch. |
| Mesh/broker attacker | Pinned peer identity + signed hello; broker only address hints; forged records fail signature/fence checks; relay sees ciphertext only. |
| Stale/partitioned target | Eventual revocation documented; sync/anti-entropy and caller-carried canonical proof reduce window; target shows last-merged fence/time; no silent host check. |
| O9 refusal storm / foreign session | Holder-bound sessions/txns (stable page-holder id survives grant renewal; token holder = token id + caller); foreign reads refused `session_not_owned`; page stops/backs off on txn/session errors; target refusal rate-limit/cache; audit end rows carry tool/duration/caller; regression test. |
| O10 timeout/cancel | Single deadline hierarchy with pinned 30/60/630 s classes, 35/65/640 s caller HTTP floors, target return by 25/55/625 s; target returns structured timeout/cancel before gateway limit; caller cancel propagates; stage timings; offline 503; hold 2 s/4 s budgets re-derived; regression for 43 s and over-budget `runs.exec`. |
| O8 page headers | Local page must send anti-framing/CSP/no-store headers; fix in next candidate; acceptance gate. |
| Malicious/oversized data | Frame/body caps, pre-mutation 413, snapshot/ops/state caps, pending/inbound/per-peer rate limits, unknown-kind handling; caps deterministic from canonical state. |
| Privacy | Private mesh only; audit stores no payloads; tokens hash-only; no vendor/public origin; replicated state contains ids/names, roles, token metadata, invite hashes; operator decides token/audit metadata visibility. |

**Honest limits:** closed admin-governed group, not Byzantine consensus. Fence safety costs
availability: concurrent operations may be dropped by a fence and must be reissued; same-generation
conflicting admin fences deadlock until the anchor resolves them; an offline admin quorum blocks
admin changes; a partitioned target accepts only what it has merged. With one admin, that machine
is a trust/availability concentration (not a host: normal MCP still does not route through it) and
self-removal/loss needs the anchor. Two admins are 2-of-2 for adding an admin, policy, epoch or
voluntary leave, and **neither can remove the other without the anchor**; the anchor is the
break-glass. Three admins tolerate one lost/compromised admin: the other two remove it, and one
compromised admin cannot remove either other or rotate the anchor. Four admins need all three
others to remove one. A compromised admin quorum (majority) can govern until the offline anchor
recovers the group (the anchor key cannot be rotated by admins); losing the anchor removes that
recovery. All-to-all presence/sync/fanout is bounded by the group cap (16).

## 9. Admin policy, recovery and co-signing (operator decision)

- **Quorum law (proposed):** `q(A) = floor(|A|/2)+1`; at most one admin removed/demoted per
  fence. No-removal fences (add admin, policy, epoch bump, compact) need `q(A)` distinct admin
  signatures; non-consensual removal needs `q(A)` signatures from the admins other than the
  target (never the target's); voluntary leave needs `q(A)` including the leaver and must leave
  at least one admin. Added admins must be current members and sign acceptance. Same-generation
  conflicting admin fences with identical eligible sets resolve by lowest `record_id` (same
  signer authority); different eligible sets deadlock until an anchor recovery fence. `A = 1`
  cannot remove/leave itself; `A = 2` cannot remove an admin (all admin-set changes need both,
  anchor for removing one); `A = 3` needs both others to remove one (any two for add/policy/leave);
  `A = 4` needs all three others to remove one. Operations need one current admin (except
  join/leave self-signed as in §6.2).
- **Minimum admins:** recommended **3** for anchor-free removal of a lost/compromised admin and
  one-loss tolerance; 2 admins is workable but needs the anchor to remove either admin (and
  both for add/policy/leave); 1 admin works for normal ops/add-admin/epoch-bump but
  self-removal/leave/loss needs the anchor. Create should surface this tradeoff and prompt adding
  admins. This is an operator decision; migration should promote a second/third admin (prefer a
  Windows member) before exporting if the operator wants quorum before cutover.
- **Recovery anchor:** offline Ed25519 key pair generated off runtime (import public key into
  genesis/fence; private key on operator-held offline medium). **Only an anchor-signed recovery
  fence can set/rotate the anchor public key; admin quorum cannot.** A recovery fence resets the
  member set and a non-empty admin set (admins ⊆ members), bumps epoch, may rotate the anchor,
  and requires acceptance signatures from every newly added/re-admitted device; it can remove
  rogue members and restore removed honest devices, and it can be prepared/imported on an honest
  device (including a removed one) then merged by honest members. It carries no tokens (epoch
  bump; re-mint). Recovery procedure/runbook and offline signing tool are part of slice 4/5; no
  runtime stores the anchor seed. Alternatives: backups only / no anchor (accept permanent
  lockout; a same-generation admin-fence conflict also cannot resolve, so recovery is restore/
  new group) — operator decision.
- **Co-signing:** mesh proposals + offline signed blob exchange; pending/accept/withdraw/expiry
  states in page; signers verify prev fence + reconstructed snapshot before signing; no host or
  privileged proposer. Operators should finish one admin change before starting another and
  avoid concurrent admin/token/invite ops during a fence (may be dropped/reissued). Two valid
  same-generation admin fences with different eligible signer sets deadlock at the previous fence
  until an anchor recovery fence; the page warns before proposing a second conflicting change.
  Every fence clears outstanding invites, so reissue invite codes after an admin change.
- **Epoch bump:** explicit `epoch.bump` fence (no admin change) with `q(A)`; also required on
  admin removal/demotion/leave, policy change, and recovery. A sole admin can bump without the
  anchor. Operator UI warns that bump invalidates existing AI tokens/page grants and requires
  re-minting.
- **Member removal:** non-admin removal is one admin op + scoped token revocation; no global
  epoch bump by default (decision; alternative is global bump on any removal).
- **Token metadata/visibility and `last_used`:** Access admin-only; replicated metadata accepted;
  `last_used` not replicated (dropped/relabelled). Operator decision.
- **Audit metadata visibility:** group-scope Activity rows visible to members; token names/tool
  names/session ids/trace are group metadata; local-only rows stay local. Operator decision.

## 10. Migration and rollback from the 2.2.0 host-based group

One-way, operator-run cutover, only after approval and on a post-2.2.0 candidate; `v2.2.0` tag,
mirror and evidence are never moved. The running canary remains until the replacement is proven.

1. **Pre-cutover preparation:** back up the 2.2.0 host control store (`control/`), `group.json`,
   audit DB, custody files. Confirm the intended member set (OPS-1 allowlist excludes stale
   `DESKTOP-CPH4KB2` rows; hub + 9VH + 84T). Decide post-migration admins; if the operator wants
   anchor-free compromise recovery at genesis, promote a **second and third admin** on the
   2.2.0 host first (prefer a Windows member; current group `Local` has only the headless Linux
   hub as admin). With 1 admin, self-removal/loss needs the anchor; with 2, neither admin can
   remove the other without the anchor and both must sign add/policy/leave. Prepare the offline
   recovery anchor key pair (public key for genesis; private key stays off runtime). Name in the
   runbook where a recovery prepared on a removed/offline device obtains the canonical head
   (`prev_fence`) — an honest member's synced state or the backup — and require re-verification
   before signing; a stale/losing `prev_fence` recovery is invalid. Export a
   **signed migration bundle** from the host: group name, member device ids/names/roles, workspace
   epoch E, token records valid at E (id, hash, name, kind, scope device ids, tools including
   plugin tool names, `allow_destructive`, created/expiry; `grant_epoch` must equal E; legacy
   `None` maps to epoch 1 only if E == 1, otherwise excluded; revoked/expired excluded), audit
   snapshot (read-only evidence), and the host's signature. Token scopes are explicit device-id
   lists (any legacy "all machines" scope is materialized to the allowlist ids or rejected for
   operator decision); `device`-kind tokens are excluded from migration and re-minted as fleet
   tokens or replaced by local `/mcp` (test `work-dsh-mcp` as the fleet case). Record the
   pre-cutover token ids/hashes for rollback accounting. Bundle hash recorded.
2. **Stop the old authority before hostless writes (flag-day barrier):** disable/stop the 2.2.0
   host process and verify `/mcp/all`/group RPC is not answering. The post-2.2.0 candidate does
   not treat 2.2.0 host authority as valid; a maintenance window with all members upgraded is the
   recommended cutover (no dual-running authority). Do not generate hostless state while the old
   host is serving. Keep old subkey/root/control files only in the offline rollback backup, not
   in the live hostless data path.
3. **Hostless genesis:** run the migration/genesis builder (can run on the headless hub or chosen
   machine) from the bundle: new 64-hex group id, genesis nonce, `epoch = E` (not always 1),
   anchor pubkey, post-migration admins (all sign genesis), members from the allowlist, and the
   migrated token records carried as genesis snapshot at epoch E. The old host may be a member
   and/or admin only if the operator chooses; it has no special authority. If the old host is not
   an admin, its bundle signature authorizes export, while the new admins sign genesis.
4. **Upgrade and converge:** install the post-2.2.0 candidate on members (Linux headless member
   support for a former hub; Windows members); they join the hostless state/genesis, converge on
   the canonical fence, verify migrated tokens (existing fleet tokens keep working via the same
   hash; `work-dsh-mcp` path unchanged), verify direct peer MCP, presence and group-scope audit;
   stop the canary transport workarounds only when direct reachability is proven (the work bridge
   is not group authority and stays).
5. **Retire old authority:** move old `control/`, `group.json`, `role.json`, epoch subkey/root
   files, and legacy tokens/grants to the offline backup; old `GroupHost`/aggregate code paths are
   not used by hostless group traffic; hostless targets explicitly refuse legacy console/root/
   subkey grants, control facts and old group routes (tests required). Old host role
   (`EntryMode::GroupHost`) is retained only for 2.2.0 rollback/backup, not the hostless runtime.
   Hostless state uses a **new versioned store namespace** (for example `<data>/group-hostless/`
   with `v1` marker); 2.2.0 binaries must not be able to interpret it, and hostless ignores the
   old `control/`/`group.json`/`group-client.json` as authority.
6. **Rollback:** before any hostless admin write, restore the 2.2.0 host backup and revert members
   (clean). After hostless writes, rollback discards them: restore the backup, reinstall/start
   2.2.0 binaries (downgrade is not assumed automatic; reinstall path must be tested), stop
   hostless, re-enroll members; **pre-cutover tokens revoked during the hostless period can be
   revived by restoring the backup**, so rollback must bump the epoch/re-mint tokens and re-enroll
   or explicitly account for those revocations. Executable rollback options: (a) restored 2.2.0
   host has epoch `E+1` subkey custody and runs a real epoch bump, or (b) if that custody is not
   available, the runbook revokes each named pre-cutover token recorded above on the restored
   host and re-enrolls every member, and requires **every member to leave 2.2.0 host mode**
   (remove host-mode config/credentials, disable `/mcp/all` host service) before hostless is
   retried; a rollback that cannot do either is not approved. Fresh tokens minted hostless are
   lost. Record cutover window, bundle/genesis hashes, last hostless fence and rollback decision
   in evidence. Dry-run migration and rollback on a new test group before migrating `Local`.
7. **Legacy grant refusal test:** a hostless target must reject old-host/console/root/subkey
   signed grants, routes, control facts and token frames for group traffic; a 2.2.0 host must not
   be able to serve or authorize hostless members after cutover; a 2.2.0 binary must not open or
   interpret the hostless store namespace as authority.

## 11. Implementation scope, reuse and slices (after approval; not started)

**Reuse map (honest):**

| Area | Reuse | New / replace |
|---|---|---|
| Identity/transport | Ed25519 identity, pinned QUIC/TLS hello, mesh frame/relay/STUN/broker, route channels | direct group sync/join/MCP ops on all members (plain member no longer `group_disabled` for these), bootstrap/join RPC, address config without broker |
| Page/local doors | React page shell/design, loopback/same-origin gate (add O8 headers), `/api/local/mcp`, local `/mcp`, tool registry/capabilities, local audit store, atomic file writes | page group read model/state/copy/tests, `/api/group/mcp` direct path, page caller grants, session ownership/refusal behavior, invite/join/promote/co-sign/recovery UI |
| Group authority | token hash/scope/destructive checks concept, OPS-1 member allowlist mechanics, audit record shape | remove `GroupHost`/`GroupStore`/`ControlState` as authority, host aggregate/router, host token store/epoch subkey custody, host-derived presence/audit index, host client dial; new fence/op state core, canonical store, merge/tie-break, epoch/anchor, co-sign tooling, target hostless admission |
| Presence/audit | per-device audit storage and local reads | local observation directory, group-scope tagging/fanout/dedupe/partials, token metadata/last-used policy |
| Verification | `group_e2e` harness bones, page jsdom/fixture/gate:local patterns, Windows lifecycle | hostless multi-device real-process tests, partition/replay/fence/invite-race/target-auth/migration tests, page state/gate extensions, O8/O9/O10 regressions |

Slices (each keeps the 2.2.0 canary green and `v2.2.0` immutable; independent security review of
the state core happens before/during slice 1, not at the end):

1. **State core + security review:** record envelope/domains/canonicalization, fence chain/
   snapshots/quorum/acceptance/anchor recovery, operations/conflict/tie-break, invite winner,
   token/epoch/removal coupling, caps/compaction, pending/sync storage; property/fuzz tests for
   every rule in §6.2/§6.3/§8; independent security review sign-off of this core before merge.
2. **Membership/transport:** create, invite/join pre-membership RPC, promote/accept/co-sign,
   leave/remove, peer sync/anti-entropy, canonical fence convergence, local presence, broker/
   direct/bootstrap; real-process multi-device tests (3+ members, partitions, offline join,
   replay, removed admin, invite race, recovery vs old branch).
3. **Direct MCP/audit:** local gateway direct peer calls, page grant + token target verification,
   session/txn holder ownership, refusal rate-limit/backoff (O9), deadlines/cancel/stage timing
   (O10), group-scope audit fanout/dedupe/partials; tests for each failure mode and long-run
   timeout.
4. **Page/product:** state model + group contract, onboarding/create/invite/join, admin
   promotion/co-sign/recovery, Access/Activity/Fleet/tray states, O8 headers; jsdom tests,
   `typecheck/build`, `gate:local` extension with real-browser joined-group path; copy starts at
   PRODUCT.md after approval, landing EN/zh fingerprint; no Electron change.
5. **Migration/canary:** bundle export, genesis builder, flag-day runbook, rollback/downgrade dry
   runs, legacy-grant refusal, canary transport retirement; pilot on a new test group, then
   migrate `Local`; Windows lifecycle/upgrade, low-load gates, new hostless acceptance checklist,
   operator sign-off; independent review sign-off recorded.

## 12. Verification requirements (before claiming any slice/candidate)

- **State/fence:** forge/non-admin/non-member records; duplicate/replayed records; concurrent
  competing fences; identical-eligible-set tie by `record_id`; different-eligible-set conflict
  deadlock (removal X vs Y, removal vs no-removal, leave vs non-consensual removal) until an
  anchor fence; re-fold test: apply F1 at generation g, then receive conflicting valid F2 at g
  (or an anchor recovery fence at g) and assert state returns to the previous fence, drops F1
  and its included/derived ops, and reissues them; stale-branch/removed-admin ops (invite, member.add, token.mint, rename, remove,
  epoch) ignored; admin removed concurrently with token/role/invite ops; anchor recovery vs old
  branch; anchor fence preferred over admin fences at same generation; anchor tie; zero-admin
  attempt via concurrent leaves/removals; one admin removing two others in one fence invalid;
  3-admin removal requires both others; 4-admin removal requires all three others; 2-admin
  non-consensual removal invalid without anchor; 2-admin leave/policy/add needs both; sole admin
  leave/self-removal invalid; added-admin acceptance/member check; admin fence attempting anchor
  rotation invalid; anchor recovery resetting members/admins with acceptance, removing rogue
  members and restoring removed honest devices; snapshot reconstruction/invalid snapshot;
  caps/compaction determinism.
- **Admission/pairing:** invite expiry/used/wrong-group/old-epoch; concurrent same-invite
  redemption winner; loser retry; every fence clears outstanding invites and old-fence
  member.add/invite ops are ignored; re-add after removal needs a fresh invite causally after
  removal (pre-removal unused invite rejected); optional invite-to-device binding; admin
  promotion of member with target acceptance; rejection of non-member/unaccepted promotion;
  pairing code alone cannot grant; bootstrap hints wrong/untrusted/stale including broker hint
  without pin; joiner hits un-synced member and retries.
- **Target auth/sessions:** caller membership on every token/page call; removed gateway with
  valid fleet token refused; token hash/scope/tools/destructive/expiry/epoch/kind checks; page
  grant bound to caller/target/group/epoch/nonce/stable holder; caller cannot assert epoch
  without proof; explicit device-scope list (no wildcard); token scope not widened when a member
  is added; tools/list catalogue scope; foreign session `session_not_owned` and no poll loop;
  owner read/write/close/txn; create→renew page grant→read/txn survives renewal (holder id
  stable); token moved to another gateway loses sessions; `terminal.close` without extra txn;
  refusal rate-limit/backoff; audit rows include caller/tool/duration/outcome and no secrets.
- **O8/O9/O10:** local page anti-framing/CSP/no-store headers; 1 Hz foreign-session poll does not
  recur; budget table enforced (30/60/630 s gateway, 25/55/625 s target return, 35/65/640 s caller
  HTTP floor); a 43 s `runs.exec` returns target result or structured timeout/cancel before
  gateway limit, no silent 502; an over-budget call returns structured timeout before the caller
  limit; cancel propagates; stage timings and 5xx cause; 2 s/4 s budgets re-derived and measured
  under direct peer/DERP/relay cases; fanout at N=16 measured with partial/backoff.
- **Audit/privacy:** local-only rows never leave the machine; group fanout only group-scope;
  caller/target trace join/dedupe; unreachable partial labeling; token hashes only; no payloads;
  metadata visibility matches the operator decision.
- **Partition/availability/recovery:** concurrent admin leaves/removals, policy change, epoch
  bump, token mint/revoke, rename; partition heal convergence; offline target 503/Retry; admin
  quorum/offline states; anchor-only rotation (admin fence rejected); anchor recovery ceremony;
  rogue admin quorum cannot rotate anchor; lost-anchor/all-admin limits; anchor recovery after a
  rogue quorum removed honest admins (re-admitted devices sign acceptance); recovery prepared on
  a removed/offline device with the canonical-head source names/imports `prev_fence`; stale
  `prev_fence` recovery rejected; recovery fence at a generation where an admin fence was applied
  re-folds and drops that admin branch.
- **Migration/rollback:** bundle signature/allowlist/epoch/token mapping (`None`, plugin tools,
  `work-dsh-mcp` preserved, `device`-kind tokens excluded/re-minted, explicit device scopes);
  genesis admins (1 vs 3)/epoch/group id; old host stopped barrier; legacy grant rejection;
  old-host state ignored/different store namespace and 2.2.0 cannot open hostless namespace;
  rollback clean before writes and lossy/token-rotation after writes, with executable epoch
  bump or named-token revocation and all members leaving 2.2.0 host mode; dry run on new test
  group; `v2.2.0` tag/mirror unchanged.
- **Product/security gates:** no-console/no-login/cookie checks preserved; page jsdom/typecheck/
  build; real browser `gate:local` joined-group/hostless run; Windows lifecycle/upgrade; load;
  page state/copy checks for admin-conflict deadlock, invite-cleared warning, explicit token
  scope (no "all group machines"); new hostless acceptance checklist executed; independent
  review sign-offs (state core + final);
  operator approval recorded before implementation.

## 13. Operator decisions (resolved 2026-12-18)

The operator confirmed the approach and all 13 decisions one by one on 2026-12-18; the choices
below are binding for implementation. The original decision brief is kept in §13.1 for context.

| # | Decision | Operator choice (2026-12-18) |
|---|---|---|
| 1 | Approach | **Approve B**: fenced checkpoints + direct peer MCP, with the revisions in this record. |
| 2 | Admin count and quorum | **3 admins: hub + 9VH + 84T.** Promote 9VH and 84T on the 2.2.0 host before migration. Quorum/conflict/anchor rules as in §6.2/§9 (at most one removal per fence; `q(A)` from non-targets; leave includes leaver; same-eligible tie by `record_id`; different eligible sets deadlock until anchor; sole admin can bump/normal ops). |
| 3 | Recovery anchor | **Adopted.** Offline Ed25519 anchor; **only an anchor-signed recovery fence can set/rotate it**; recovery resets member/admin sets with acceptance from newly added/re-admitted devices, removes rogue members, restores removed honest devices, bumps epoch, carries no tokens; anchor compromise = root compromise; losing it removes break-glass. Operator generates and holds the private key offline + keeps an offline backup; runtime stores only the public key. |
| 4 | Co-signing UX | **Both** online mesh proposals with pending/sign/withdraw/expiry page states **and** offline signed-blob exchange; no privileged proposer. |
| 5 | Admission/pairing | **Recommended model**: single-use member-only admin invite; joiner-signed `member.add`; every fence clears outstanding invites; re-join after removal needs a fresh invite causally after the removal/leave; invite-to-device binding optional; admin promotion via target acceptance + current-admin `q(A)`; pairing code only as correlation UX, never authority. |
| 6 | Removal/token/epoch coupling | **As designed**: non-admin removal tombstones scoped tokens, blocks pre-removal invites for that device, no global epoch bump; admin removal/demotion/leave, policy change and recovery bump epoch and invalidate old tokens; re-add needs fresh invite/tokens; **explicit non-empty device scope lists (no all-machines wildcard)**; migration materializes a legacy all-machines scope only to explicitly confirmed allowlist ids, otherwise re-mints. |
| 7 | Members' page authority and sessions | **Keep 2.2.0 behavior**: members may invoke destructive tools on group targets from their own page with page caller grants; stable page-holder id survives grant renewal; holder-bound sessions/txns; `tools/list` member catalogue; moving a token to another gateway loses its sessions. |
| 8 | Tokens/metadata | **As designed**: `device` tokens/host-private `/mcp/<device>` retired for hostless (excluded from migration; re-mint as fleet or use local `/mcp`); Access admin-only; replicated metadata visible to members' devices; `last_used` dropped/relabelled (not replicated per call); audit metadata (token/tool names, trace) visible to members in group Activity. |
| 9 | Migration/cutover | **Flag-day**; promote 9VH+84T to admins on 2.2.0 first; stop old host before hostless writes; genesis epoch = bundle epoch E; `None` epoch mapping and plugin tool names preserved; `device`-kind excluded; **pilot migration + rollback on a new test group first, then migrate `Local`**; anchor recovery canonical-head source in the runbook. **Rollback choice (b):** restore 2.2.0 backup/reinstall, revoke the named pre-cutover tokens revoked during the hostless period, and require every member to leave 2.2.0 host mode and re-enroll; no dependency on `E+1` B7 custody. |
| 10 | Transport/broker | **Direct private mesh first** (Tailscale/LAN/direct addresses) + **optional untrusted broker/relay** for NAT fallback; invite/config hints carry 2–3 peer ids plus direct addresses or broker URL(s) with TLS pin/trust; hints are not truth. Keep the temporary 84T broker/oracle forwarder until hostless direct reachability is proven, then retire it; the work bridge stays untouched. |
| 11 | Size/caps | **16 members, 16 live invites, 64 tokens including tombstones, snapshot ≤1 MiB**; compaction fence; one group per machine; all-to-all sessions/fanout at 16. |
| 12 | Page/product copy scope | **Approved copy scope**: `docs/PRODUCT.md` first, then README/QUICKSTART/CONNECT-MCP/ARCHITECTURE/page/tray/onboarding/panel/footer/Access/Activity strings and landing EN + `lang-zh` fingerprint; remove the "all group machines" scope label; add admin-conflict deadlock, invite-reissue and recovery states. **Electron and embedded React page unchanged.** |
| 13 | Acceptance/review gates | **As designed**: new hostless acceptance checklist supersedes host-shaped rows; independent security review sign-off of the state core **before merge** of Slice 1 + final-candidate review; O8/O9/O10 and 2 s/4 s budget fixes are prerequisites/gates; pilot before `Local`; `v2.2.0` tag/mirror and canary untouched. |

### 13.1 Decision brief (pre-approval context)

1. **Approach:** approve B (fenced checkpoints + direct peer MCP) with the revisions here; or
   choose an alternative/adjust scope.
2. **Admin count and quorum:** recommend **3** admins (the other two can remove a lost/compromised
   admin without the anchor; one-loss tolerance). With 2, both must sign add/policy/leave and
   **neither can remove the other without the anchor**; with 1, self-removal/leave/loss needs the
   anchor. Confirm: at most one admin removed per fence; non-consensual removal needs `q(A)`
   signatures from the admins other than the target; voluntary leave needs `q(A)` including the
   leaver and leaves ≥1 admin; added admins need target acceptance; same-eligible-set ties by
   `record_id`, different eligible sets deadlock until anchor recovery; a sole admin may bump
   epoch/normal ops without anchor. Decide whether to promote a second/third admin (prefer
   Windows) before migration.
3. **Recovery anchor:** offline Ed25519 anchor with anchor-signed break-glass recovery fence
   (resets member/admin sets from named devices, newly added/re-admitted devices sign
   acceptance; rotates anchor; bumps epoch; wins same-generation conflicts) vs backups only/no
   anchor. Only the anchor can rotate the anchor; admin quorum cannot. Anchor compromise is root
   compromise; losing it removes break-glass (normal admin quorum continues). Decide who
   generates/holds it, rotation custody, backup, and whether recovery may re-admit/remove members.
   Runbook must name the canonical-head source (`prev_fence`) when recovery is prepared on a
   removed/offline device (honest member/backup + re-verify); stale recovery is invalid.
4. **Co-signing UX:** mesh proposal + pending/sign/withdraw/expiry in page, offline signed-blob
   exchange, or both; expected behavior when an admin is offline; no privileged proposer.
5. **Admission/pairing:** confirm joiner-signed `member.add` under single-use member-only invite
   with deterministic lowest-id winner; every fence clears outstanding invites; re-join after
   removal needs a fresh invite causally after the removal/leave; optional binding of an invite
   to the expected device id; no admin-role invites; admin promotion via target acceptance +
   current-admin `q(A)`; pairing code only as correlation UX (not authority); pre-membership RPC
   exposes join data only.
6. **Removal/token/epoch coupling:** confirm non-admin member removal revokes scoped tokens and
   blocks pre-removal invites for that device without global epoch bump; admin
   removal/demotion/leave, policy change, recovery bump epoch and invalidate all old tokens;
   re-add needs fresh invite/tokens; token device scopes are explicit lists (no all-machines
   wildcard; the existing "all group machines" scope is removed from the page/copy and migration
   materializes it only to explicitly confirmed allowlist ids, otherwise re-mints); operator
   pays re-mint cost and sees warnings.
7. **Members' page authority and sessions:** confirm members may invoke destructive tools on group
   targets from their own page (as 2.2.0 page does) with page caller grants; stable page-holder id
   across grant renewal; holder-bound sessions/txns; `tools/list` member catalogue; token moved to
   another gateway loses its sessions; or restrict destructive actions to admins.
8. **Tokens/metadata:** retire `device` tokens/host-private `/mcp/<device>` in hostless (excluded
   from migration; re-mint as fleet or use local `/mcp`); explicit device scope lists; Access
   admin-only, replicated metadata visible to members' devices, `last_used` dropped/relabelled
   (not replicated per call); audit metadata visibility for members.
9. **Migration/cutover:** flag-day maintenance window (old host stopped before hostless genesis/
   writes; no dual-running authority); genesis epoch = bundle epoch E, `None` mapping,
   post-migration admins/genesis signers (3 recommended vs hub-only); `device`-kind tokens
   excluded; explicit scopes (legacy all-machines materialized only to confirmed allowlist ids,
   otherwise re-mint); recovery-anchor canonical-head source in the runbook; rollback options
   (a) epoch `E+1` B7 custody on restored 2.2.0 host
   or (b) revoke the named pre-cutover tokens and make every member leave 2.2.0 host mode before
   retry, plus revive-token warning/re-mint/re-enroll; pilot on new test group first.
10. **Transport/broker:** recommended direct private-mesh addressing + optional untrusted
    broker/relay (operator box/always-on peer; any peer can host; what happens when it is down/
    removed); invite/config bootstrap includes 2–3 peer ids plus direct addresses or broker
    URL(s)/trust pin; broker hints are untrusted transport; retire 84T local broker/oracle
    forwarder only after hostless reachability proven; work bridge stays.
11. **Size/caps:** group cap 16 (and token/invite/tombstone caps, compaction fence); accept no
    cross-group/one-group-per-machine; all-to-all sessions/fanout at 16.
12. **Page/product copy scope:** approve the state model and post-approval copy/landing/README/
    PRODUCT rewrite, including removal of "all group machines" token scope, the admin-conflict
    deadlock/recovery state, invite reissue after a fence, and co-sign warnings; Electron/UI
    framework unchanged in this cycle (already decided).
13. **Acceptance supersession:** new hostless acceptance checklist supersedes host-shaped rows;
    independent security review gates state core and final candidate; O8/O9/O10 and 2 s/4 s budget
    fixes are prerequisites/gates in the next candidate.

## 14. Independent review record and approval status

- **Security/distributed-systems review** (`review-security`, 2026-12-18; evidence
  `/mnt/build/lanes24/lf-evidence/hostless-design/review-security.md`): verdict **approve the
  approach (B), not the previous draft as written**. Blockers: P0-1 no revocation/recovery fence
  (removed admin's causal-past records survive); P0-2 admin quorum/last-admin not a merge
  invariant (concurrent leaves/removals → zero admins; 2-admin 2-of-2 deadlock; target's own
  signature needed); P0-3 contradictory/raceable admission and undefined pairing; P0-4 no
  migration fence against retained old-host authority/epoch/rollback revival. P1s: target-side
  token/grant predicate underspecified; O9 session ownership/multi-call grants; O10 deadlines;
  state-core protocol details; scope/reuse. **Resolution in this revision:** fence checkpoints
  with canonical chain + target-excluded removal quorum + target acceptance + non-empty admin
  invariant (the target-excluded removal quorum was superseded by the re-check fixes below);
  joiner-signed member.add with invite winner; pairing via member selection and
  target acceptance; migration namespace/legacy-grant refusal/flag-day/rollback; target predicate
  (§6.5), holder-bound sessions, deadlines/budgets, audit metadata and page contract; reuse map
  and slice gates; caps/compaction; operator decisions expanded (§13).
- **Product/implementation-fit review** (`review-product`, 2026-12-18; evidence
  `/mnt/build/lanes24/lf-evidence/hostless-design/review-product.md`): verdict **approve with
  changes** — direction sound; previous draft not implementation-ready. P0s: state machine
  contradictions/unspecified rules; admin quorum/recovery unusable (single-admin canary,
  headless hub, no co-sign flow/anchor ceremony); join/pairing not end-to-end. P1s: reuse/scope
  understated; page contract/states/copy; token/epoch/removal/epoch-proof/last-used/device-token
  holes; O8/O9/O10 and fanout privacy/load; migration authority/epoch/dual-running/rollback;
  acceptance/checklist/review timing. **Resolution in this revision:** §6.2/§6.3 hard rules and
  co-sign/anchor flow; §6.5 target predicate/sessions/deadlines; §6.6–§6.7 token/audit semantics;
  §7 page read model/state table/copy inventory; §10 migration/fence/rollback; §11 reuse map/
  slices/gates incl. security review before slice 1; §12 hostless acceptance gates; §13 decisions.
- **Operator approval (2026-12-18): APPROVED.** After the final delta re-checks reported no
  remaining approval blockers, the operator confirmed the design and all 13 decisions in §13
  (3 admins = hub + 9VH + 84T; offline anchor held by operator; member destructive tools keep
  2.2.0 behavior; explicit token scopes/device-token retirement; pilot-first migration; rollback
  via named revocations + all members leaving 2.2.0 host mode; mesh + offline co-sign; direct
  mesh + optional broker; 16/16/64 caps; copy scope; security/acceptance gates). Slice 1
  implementation starts under the state-core security-review gate.
- **Baseline invariants:** `v2.2.0` tag `b4bf79e1`, mirror and the running 2.2.0 canary stay
  untouched; product copy changes start in the approved copy slice (not Slice 1); Electron and
  the embedded React page stay unchanged.
- **Re-check round (same reviewers, revised draft):** security re-check
  (`recheck-security.md`, 2026-12-18) verdict: do not approve until the fence arbitration is
  fixed — P0-1/P0-2 partially resolved: `E = A\T` allowed one admin to remove all others in one
  fence (`A=3`), and same-generation conflicting fences decided by smallest `record_id` were
  grindable; P0-3/P0-4 resolved in design; O9 need stable holder id across page-grant renewal;
  O10 design resolved with budget table/client-timeout pin; pins: invite lifetime/fresh invite,
  executable rollback. Product re-check (`recheck-product.md`, 2026-12-18) verdict: close to
  approval-ready; blockers: batched admin removal, pre-removal invite not enforceable, anchor
  scope vs rogue admin quorum (anchor only sets admins from current members and admins can
  rotate it); residual notes: rollback `E+1` custody, `device`-kind tokens, page renewal holder,
  all-machines token scope, broker-hint trust, docs nit.
  **Fixes in this revision:** at most one admin removed/demoted per fence; non-consensual removal
  needs `q(A)` signatures from admins other than the target (so `A=3` needs both others,
  `A=4` all three others; `A<=2` anchor only); voluntary leave needs `q(A)` including leaver and
  leaves an admin; same-eligible-set ties by `record_id`, different eligible sets deadlock until
  anchor recovery; admin fences cannot rotate the anchor — only anchor-signed recovery, which may
  reset member/admin sets from named devices with acceptance and restore removed honest devices;
  every fence clears invites and re-join needs a fresh invite causally after removal; optional
  invite target binding; anchor recovery/tie-break, explicit device-scope lists, `device`-kind
  exclusion in migration, stable page-holder renewal, O10 class table/floors, executable
  rollback options (epoch `E+1` custody or named revocations + all members leave 2.2.0 host
  mode), and one-removal/fresh-invite/anchor tests added (§12).
- **Delta re-check 2 (final gate, same reviewers):** security
  (`recheck2-security.md`, 2026-12-18) verdict: **no remaining approval blocker in the seven
  deltas**; one-removal/quorum, conflict/deadlock, anchor-only rotation/recovery, invites,
  O9/O10 pins, rollback, tests verified. Non-blocking pins: re-fold rule/test when a conflicting
  same-generation fence arrives after one was applied; name the canonical-head/`prev_fence`
  source for anchor recovery prepared on a removed/offline device. Product
  (`recheck2-product.md`, 2026-12-18) verdict: **no remaining approval blockers in the five
  deltas; ready for operator approval from the product/implementation-fit side**. Non-blocking
  notes: add the admin-conflict deadlock state/copy and invite-reissue warning; state
  `/mcp/all` = fleet token only and page grants only on `/api/group/mcp`; remove the current
  "all group machines" token-scope label; add anchor-fence reorg wording. **All applied in this
  revision** (§6.2 re-fold/canonical-head text, §6.5 door table, §7 state/copy, §9 co-sign,
  §10 runbook, §12 tests, §13 decisions). Both reviewers' final verdicts: no approval blockers;
  operator approval was recorded on 2026-12-18 (§13), Slice 1 implementation started, and
  `v2.2.0`/mirror/canary remain untouched.
