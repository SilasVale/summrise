# C5b custody decision record — B1 ruled: operator-held root, revocable epoch subkey (2026-12-14)

Status: decision record for blocker B1 of
`2026-12-13-console-role-c-design.md` (§7, lines 300–306), which gates C5b in
`2026-12-13-console-binary-retirement-design.md` (§2 C5b, lines 73–84; §4 risk
"B1 custody slips C5b", lines 135–136). This document changes no code. Every
`file:line` below was re-measured against main `04d50d1f` in this worktree;
§8 lists where the custody report's citations had drifted at that tree.
Baseline analysis: `/mnt/build/c5b-custody-report.md` (tree `c38c84d1`).

## 0. The ruling

**Option B.** The workspace root stays offline with the operator holder and is
used only to certify epoch subkeys (and, in a disaster ceremony, to replace
itself). Device control roles sign routine facts with a revocable epoch
subkey whose certificate chains to the root pinned in every device build. A
compromised subkey is retired by issuing the next epoch's subkey and raising
the accepted epoch floor; the root never lives on a device, a console, or an
always-on service. This ratifies, explicitly, the shape the merged
`feat/c4-subkey-wire` chain already implements for assertions and route
answers (merge `759d196a`, now an ancestor of `04d50d1f`).

How this answers the seven questions the custody report §5 said the ruling
must answer:

| # | Report question | Answered in |
|---|---|---|
| 1 | One root key or several, per duty? | §1 — one root anchor; root / routine epoch subkey / page subkey tiers |
| 2 | Who holds the root in the end state? | §0, §3 — operator holder, offline; never a device |
| 3 | Who issues the subkey certificate, who raises the floor, how does an offline device learn it? | §2 |
| 4 | Compromise/recovery story per party | §4 |
| 5 | Availability when the holder is offline | §2, §5 — root is never needed online; a control device is |
| 6 | Where mutable stores live, single writer | §5 step M3, §7 |
| 7 | Permanent token: online lookup or signed credential? | §5 step M3 position, §7 follow-up |

## 1. Root split (question 1)

### 1.1 Today: one seed, every duty

The private root is a 32-byte Ed25519 seed, 64 lowercase hex characters in
`<data>/grant.seed` (`device/console/src/setup.rs:21`), created once by
`--setup` with a `create_new` 0600 write (`device/console/src/setup.rs:58-76`,
`device/console/src/setup.rs:97-114`), loaded at console startup
(`device/console/src/http/console.rs:59`,
`device/console/src/config/secrets.rs:151-154`) and held in process state
(`device/console/src/http/state.rs:27`). Every device pins only the public
half, compiled in from `SUMMRISE_CONSOLE_GRANT_KEY`
(`device/device/src/console.rs:102-109`), refused by name when it is the
all-zero placeholder (`device/device/src/console/endpoint.rs:358-359`).

That one key currently signs all of: enrollment credentials
(`device/console/src/control_plane.rs:27-49`, called with `&app.grant_key` at
`device/console/src/http/registration.rs:151-158`), principal assertions
(`device/console/src/assertion.rs:184-192` root path), grants
(`device/console/src/grants.rs:98-141`), route grants
(`device/console/src/router/grant.rs:139-168`, called with `&app.grant_key`
at `device/console/src/entry/route_grant.rs:205-219`), control-state epoch
frames (`device/console/src/http/c4.rs:20-41`), peer-revocation snapshots
(`device/console/src/revocations.rs:168-172`, appended on device removal at
`device/console/src/http/fleet.rs:216-225`), ops-frames upstream grants
(`device/console/src/ops/frames/upstream.rs:130-140`), and it is also the
public pin handed to the page host
(`device/console/src/http/console.rs:104-114`).

### 1.2 Decision: one anchor, three signing tiers

There is **one workspace root public key** — the pin devices already carry.
Splitting the *anchor* would force a fleet re-pin for no containment gain.
What splits is who may sign what, in three tiers:

| Tier | Key | Holder | Signs |
|---|---|---|---|
| Root | the existing seed's key | operator holder, offline (§3) | epoch-subkey certificates; page-subkey certificates; a replacement root's first epoch facts in the disaster ceremony (§3.3) |
| Routine epoch subkey | one Ed25519 key per epoch | device control role(s) only | principal assertions, grants, route grants, enrollment credentials, control-state frames, peer-revocation snapshots, ops-frames grants while that legacy form lives |
| Page subkey | one Ed25519 key per epoch, distinct from the routine subkey | page release tooling / operator, **not** a device | the page manifest only, under its existing separate certificate domain |

Concretely:

- **Routine duties share one epoch subkey.** The certificate semantics are
  already on main: the root signs `(epoch, subkey public key, issued_at_ms)`
  (`device/protocol/src/subkey.rs:103-118`, canonical message at
  `device/protocol/src/subkey.rs:161-165`), a verifier checks root signature →
  epoch floor → epoch equality → expiry, in that order
  (`device/protocol/src/subkey.rs:182-212`), and one producer spelling signs
  certificates (`device/protocol/src/subkey.rs:222-241`). Every routine
  document already names `grant_epoch`, so the epoch-equality check binds a
  subkey to exactly the facts of its epoch.
- **Page distribution keeps its own subkey and cert.** This is the B5
  precedent, unchanged: a different cert type
  (`device/console-page/src/manifest.rs:66-75`), a different domain line
  (`device/console-page/src/manifest.rs:184-187`), its own producer
  (`device/console-page/src/manifest.rs:212-220`), verified against the same
  pinned root with its own floor
  (`device/console-page/src/manifest.rs:265-280`). Because the domain lines
  differ (`summrise-subkey-v1` vs `summrise-page-subkey-v1`), a routine
  subkey compromised on a control device cannot sign a page manifest, and a
  page key cannot sign an assertion. The numeric epoch is the same workspace
  `grant_epoch` for both, so one floor raise retires both tiers (§2).
- **Revocation/epoch facts are routine-subkey facts, but floor-raising is
  root-only in effect.** Control-state frames and revocation snapshots are
  signed by the current epoch subkey, so revocation stays online and prompt.
  The subkey cannot raise the floor past its own epoch: a control fact naming
  epoch N+1 fails the epoch-equality check against an epoch-N certificate
  (`device/protocol/src/subkey.rs:202-207`). Only the root can create the
  epoch-N+1 certificate that makes N+1 facts believable. Device-side,
  snapshots are additionally monotonic in their own counter: only a strictly
  higher `revocation_epoch` replaces the stored snapshot, and a corrupt pin
  file refuses rather than un-revoking (`device/device/src/revocations.rs:1-12`,
  verification at `device/device/src/revocations/store.rs:24-42`).
- **Four separate online subkeys (grant/assertion, revocation, enrollment,
  routes) are rejected for C5b.** The certificate wire carries no purpose
  field (`device/protocol/src/subkey.rs:109-118`), the keys would be
  co-resident on the same control devices, and separation would rest only on
  presentation channel — complexity that buys nothing until a duty's key
  moves to a different holder. Revisit trigger recorded in §7.

The console already demonstrates the routine tier for one duty: with a
configured subkey it mints assertions with the subkey after chain-checking
(`device/console/src/assertion.rs:201-208`, `device/console/src/assertion.rs:279-297`),
carries the certificate to the caller
(`device/console/src/assertion.rs:35`, `device/console/src/assertion.rs:142-167`),
refuses startup on a broken chain instead of falling back to the root
(`device/console/src/config/secrets.rs:157-162`, loaded at
`device/console/src/http/console.rs:65-70`), and the entry verifies
subkey-signed assertions and route answers against its root pin
(`device/device/src/entry/subkey.rs:81-125`,
`device/device/src/entry/browser/route.rs:172-183`). §5 extends this pattern
to the remaining routine duties; no signed-document wire shape changes (C1
§4.3 invariant, carried in
`2026-12-13-console-binary-retirement-design.md:124-131`) — the certificate
travels beside the document, as it already does for assertions.

## 2. Issuance, floor authority, and offline learning (question 3)

### 2.1 Who issues, who raises

- **Only the root issues subkey certificates**, in the offline ceremony of
  §3.2, via the one producer spelling
  (`device/protocol/src/subkey.rs:222-241`). A control role generates its
  epoch keypair locally and exports only the public key to the ceremony.
- **Only the root can raise the effective floor.** Raising the floor means a
  verifier refuses epoch-N certificates: that becomes true fleet-wide only
  when the root has issued an epoch-N+1 certificate and verifiers learn it
  (§2.2). A control role holding epoch N can sign facts *at* N forever (until
  expiry, §2.3) but cannot mint believable N+1 facts.
- **A control role may initiate an epoch bump** in the workspace store — the
  existing bump sites (member/device removal) already do this and broadcast
  (`device/console/src/http/c4.rs:43-52`, `device/console/src/http/fleet.rs:196-203`)
  — but after a compromise the bump is only *real* once the ceremony lands
  the N+1 certificate; before that the bumped store simply has no lawful
  signer at N+1 for most duties (today's code, which still signs control
  frames with the root, is the M1 gap in §5).
- **Deployment floors are a backstop, not the mechanism.** Two env floors
  exist already: `SUMMRISE_ENTRY_SUBKEY_MIN_EPOCH`
  (`device/device/src/entry/subkey.rs:15-19`, malformed value revokes nothing,
  `device/device/src/entry/subkey.rs:36-40`) and
  `SUMMRISE_PAGE_MANIFEST_MIN_EPOCH`
  (`device/console-page/src/manifest.rs:31-43`, wired at
  `device/device/src/entry/mod.rs:220-225`). An operator may set them during a
  rotation; the protocol below is what makes the raise reach devices that
  nobody reconfigured.

### 2.2 How an offline device learns a new floor

Four existing paths, in the order a device normally meets them. All are
already implemented on main for at least one duty; C5b's work is extending
the signer, not inventing propagation.

1. **Signed control-state frame.** The console broadcasts the new epoch on
   every bump (`device/console/src/http/c4.rs:43-52`); the frame is a signed
   `ControlStateV1` fact (`device/console/src/http/c4.rs:20-41`). Device-side,
   `confirm` raises *and* confirms a higher epoch, confirms an equal epoch,
   and ignores a lower one as replay (`device/device/src/node/epoch.rs:79-116`).
   In the end state this frame is signed by the epoch-N+1 subkey with its
   certificate, chain-checked exactly as route answers are today
   (`device/device/src/entry/browser/route.rs:172-183`).
2. **Any higher-epoch signed fact.** `raise` moves the pin to a strictly
   higher epoch from any verified signed fact — assertion, grant, route,
   enrollment credential (`device/device/src/node/epoch.rs:44-77`). An equal
   epoch deliberately does **not** confirm the pin: a device offline during a
   bump cannot distinguish "current" from "stale"
   (`device/device/src/node/epoch.rs:17-20`, admission at
   `device/device/src/node/epoch.rs:125-143`; pin reseed semantics at
   `device/device/src/node/workspace_pin.rs:8-20`).
3. **Certificate carried with the fact.** Assertions already carry their
   subkey certificate to the verifier (`device/console/src/assertion.rs:142-167`);
   route answers carry it in the `subkey` member
   (`device/device/src/entry/browser/route.rs:172-183`). A device therefore
   learns the new subkey from the first N+1 fact it sees — no pre-pinned file
   needed on that path. The browser cookie path additionally pins
   `entry-subkey.json` in the entry's data directory, verified once at door
   start, floor included (`device/device/src/entry/subkey.rs:21-30`,
   `device/device/src/entry/subkey.rs:53-79`, wired at
   `device/device/src/entry/mod.rs:255-268`); a present-but-unverifiable pin
   is an error, never a silent fallback
   (`device/device/src/entry/subkey.rs:42-46`).
4. **Reconnect catch-up.** Bumps are owed, not fire-and-forget: the bump path
   retries an unacknowledged fact instead of waiting for reconnect
   (`device/console/src/http/fleet.rs:200-203`), and revocation snapshots
   persist on the device across offline restarts
   (`device/device/src/revocations.rs:5-12`). A device that was offline
   across a rotation converges on its next contact via paths 1–3 — and until
   then, §4's mixed-fleet failure mode applies.

### 2.3 Certificate lifetime

A certificate is believed for at most `MAX_SUBKEY_CERT_AGE_MS` (7 days)
after `issued_at_ms` (`device/protocol/src/subkey.rs:26-30`); expiry is a
closed refusal (`device/protocol/src/subkey.rs:54-55`,
`device/protocol/src/subkey.rs:208-210`). Expiry is the backstop, the floor
is the revocation lever — the seven days matches the longest credential
lifetime the control role mints (`device/protocol/src/subkey.rs:26-29`).
Consequence: **routine renewal must happen at least weekly or at every epoch
bump, whichever is sooner**, by offline ceremony (§3.2). An expired subkey
fails closed everywhere; there is no root fallback path in the loaders
(`device/console/src/config/secrets.rs:157-162`,
`device/device/src/entry/subkey.rs:42-46`).

## 3. Root storage at the operator holder (question 2)

### 3.1 Form

- The seed material is the existing 32-byte Ed25519 seed (64 hex chars,
  `device/console/src/setup.rs:21`). At migration step M4 (§5) it is exported
  from the console data directory to the holder and **deleted from every
  online machine**. The file format may stay hex-on-disk inside the holder's
  own custody; what changes is where it lives and that nothing online can
  read it.
- **Primary:** one offline holder surface under the operator's physical
  control (hardware-backed key store or an offline machine / sealed encrypted
  medium). The exact product is an operator choice (§7); the requirements are
  not: offline, no network service, no device data directory, access requires
  the operator's physical presence, and only certificate/fact *outputs* ever
  leave it.
- **No copy on any device.** Not as `grant.seed`, not as a console config
  file, not escrowed to a control device. Control devices hold only their
  epoch subkey seed in a private file — the shape the console's subkey config
  already requires (`device/console/src/config/types.rs:65-78`, both files or
  neither at `device/console/src/config/parse.rs:193-214`, private-file check
  at `device/console/src/config/secrets.rs:172-174`).
- **Public half is public.** The root public key stays pinned in device
  builds (`device/device/src/console.rs:105-109`), so anyone can verify a
  ceremony output without touching the seed.

### 3.2 Backup and the renewal ceremony

- **Backup:** at least two further offline copies in separate locations,
  sealed the same way, held for the same named operator(s). A backup that has
  never been restore-tested is assumed lost: each rotation ceremony includes
  a verify-only restore drill (read a backup copy on the ceremony machine,
  prove it produces the pinned public key, reseal). Paper/steel encoding of
  the seed is acceptable for a backup copy; the encoding is the operator's
  choice, the test is not.
- **Renewal ceremony** (routine, also the compromise response except where
  §4 adds steps):
  1. Control role generates the next epoch keypair, exports the public key.
  2. On the offline holder: sign the certificate for epoch N+1
     (`device/protocol/src/subkey.rs:222-241`) and a fresh page subkey
     certificate if the page key also rotates
     (`device/console-page/src/manifest.rs:212-220`).
  3. Distribute certificates + subkey seeds to control devices over a channel
     the operator controls (the seed files are 0600 private files; transport
     is an operational act, not a protocol feature).
  4. Control role bumps the workspace epoch, mints at N+1, broadcasts the
     control-state frame (§2.2 path 1).
  5. Confirm fleet floor: devices raise pins / accept N+1 facts; revoke N by
     deployment floor where reachable (§2.2).
  6. Destroy the epoch-N subkey seed on every control device; retain the
     epoch-N certificate (public) for audit of facts minted under it.

### 3.3 Root rotation and loss

There is no root-rotation path in main today: a new root is a new build of
every device, a coordinated re-pin that "must be designed, not improvised"
(`docs/superpowers/specs/2026-12-13-console-role-c-design.md:300-306`). This
record designs it minimally:

- **Planned rotation:** generate a new root on the holder, pin its public
  half in a new signed device release, enroll/seed devices at epoch ≥ old+1
  under the new root, retire the old build line. Epoch numbers never decrease
  across a re-pin (device pins are monotonic,
  `device/device/src/node/workspace_pin.rs:8-20`).
- **Lost root:** unrecoverable by cryptography. The fleet re-pins to a new
  root exactly as planned rotation, but every device must be re-reached and
  re-enrolled; builds pinning the lost root refuse new-root facts, which is
  the desired fail-closed behaviour during the window. This is the accepted
  cost of option B and the reason §3.2 backup discipline is mandatory, not
  advisory.
- **Compromised root:** same re-pin, treated as hostile: assume the attacker
  can certify subkeys for any epoch, so the new root's epoch continues from
  (highest observed epoch + 1) and old-pin builds are rolled forward on an
  emergency release, not trusted to converge on their own.

## 4. Revocation semantics and failure modes (question 4)

Revocation has two counters, both already on the wire: `grant_epoch` (every
credential) and `revocation_epoch` (peer snapshots, strictly monotonic
device-side, `device/device/src/revocations.rs:9-12`). Raising an epoch is the
revocation act; the floor is how verifiers enforce it
(`device/protocol/src/subkey.rs:196-201` → `RevokedEpoch`,
`device/protocol/src/subkey.rs:40-46`).

| Party compromised / lost | Attacker can | Cannot | Recovery |
|---|---|---|---|
| Routine epoch subkey (one epoch) | mint admin assertions, grants, enrollment credentials, routes; sign control frames at its epoch; sign an empty revocation snapshot at a higher `revocation_epoch` (un-revoke) until devices raise floor | sign facts for epoch N+1 (no certificate); sign page manifests (different cert domain, §1.2); extend its certificate past 7 days | ceremony §3.2 at N+1 + floor propagation §2.2; old facts die by epoch refusal (`device/device/src/node/epoch.rs:136-143`), cert expiry, and credential max-age |
| Page subkey | sign a page manifest for a directory it controls (doors hash-verify files against the manifest, `device/console-page/src/manifest.rs:265-300`) | sign assertions/grants (domain separation, §1.2) | reissue page cert at next epoch + raise `SUMMRISE_PAGE_MANIFEST_MIN_EPOCH` |
| Root | certify attacker subkeys at any epoch; sign anything | nothing — total | §3.3 emergency re-pin only |
| Subkey seed lost (not compromised) | — (availability loss) | — | reissue at same epoch with a fresh keypair (certificate supersedes by key, epoch unchanged) or at N+1 if loss may be theft; minting pauses until a control device holds a seed. The certificate is public, so no device-side state is lost with the seed. |
| Root lost | — (permanent loss) | — | §3.3; backups §3.2 are the mitigation |

Failure modes the ruling accepts explicitly:

- **Mixed fleet that never learned a floor.** A device offline across a
  rotation keeps accepting revoked-subkey facts until §2.2 paths reach it.
  Bounded, not eliminated: certificates expire in ≤7 days, epoch-bearing
  credentials are refused past the one maximum age
  (`device/console/src/grants.rs:122-126`), and an equal-epoch pin that was
  never confirmed by a signed control fact is refused where confirmation is
  enforced (`device/device/src/node/epoch.rs:139-141`). A device that learns
  nothing learns nothing — availability of the *revocation* cannot exceed
  reachability of the device. Operators must treat "floor raised" as
  "floor raised where reached" until acknowledgements say otherwise.
- **Split-brain subkeys.** Two control devices minting at the same epoch with
  different keys (one revoked-but-unreached, one current) both verify on
  unreached devices. The workspace store's single-writer rule (§5 M3, C1 §4.2
  at `docs/superpowers/specs/2026-12-13-console-role-c-design.md:226-228`) is
  what prevents two *lawful* writers; a stolen key is bounded by the floor
  row above.
- **Holder unavailable.** Routine operations need no root (§2), so enrollment,
  minting, refresh, routing and revocation proceed on the current subkey. The
  painful window is only "subkey compromised or expired while the holder is
  unreachable": minting with that subkey must stop (fail closed), and the
  fleet waits for the holder. That is the availability price of option B,
  stated plainly so it is chosen knowingly (question 5).

## 5. Migration sequence (each step shippable)

Rollback at every step is redeploy of the previous signed release
(`2026-12-13-console-binary-retirement-design.md:57-60`); no step retains a
dual path as its end state. "Today" below is main `04d50d1f`.

- **M0 — subkey wire and assertion/route chain (done).** Protocol certificate
  and chain check (`device/protocol/src/subkey.rs:1-30`), console optional
  subkey loading (`device/console/src/config/secrets.rs:163-214`, state at
  `device/console/src/http/state.rs:28-31`), assertion minting with
  certificate (`device/console/src/assertion.rs:279-306`), entry verification
  for assertions and route answers
  (`device/device/src/entry/subkey.rs:81-125`,
  `device/device/src/entry/browser/route.rs:172-183`), page chain
  (`device/console-page/src/manifest.rs:265-300`). Root-signed assertions and
  routes still verify (the `None` certificate arm,
  `device/device/src/entry/subkey.rs:115-125`).
- **M1 — console mints every routine duty with the configured subkey.**
  Parameterize the signer at the four remaining root call sites: grants
  (`device/console/src/grants.rs:98-141`), enrollment
  (`device/console/src/http/registration.rs:151-158`, today `&app.grant_key`),
  control frames (`device/console/src/http/c4.rs:20-41`, today
  `app.grant_key.sign` at line 22), revocation snapshots
  (`device/console/src/http/fleet.rs:216-225`, today `&app.grant_key`), plus
  ops-frames grants (`device/console/src/ops/frames/upstream.rs:130-140`).
  Certificates travel beside documents exactly as assertions already do
  (`device/console/src/assertion.rs:142-167`). Still console-hosted; the root
  is present but unused for routine signing whenever a subkey is configured,
  and a broken subkey refuses startup (M0 loaders). Gate: subkey-signed
  grant/enrollment/control/revocation facts verify offline at devices;
  root-signed pre-M1 facts still verify.
- **M2 — device verifiers chain-check every duty.** Extend the
  `assertion_key` pattern (`device/device/src/entry/subkey.rs:110-125`) to
  grant admission, enrollment credential verification (today root-only at
  `device/device/src/enroll/credential.rs:22-41`), control-frame handling,
  and revocation snapshot verification (today pinned-key-only at
  `device/device/src/revocations/store.rs:24-42`). No-certificate root-signed
  facts keep verifying during the window; the floor refusal is added per
  duty alongside. Gate: tamper/floor/expiry refusals per duty in tests.
- **M3 — minting and stores move to the device control role (C5b proper).**
  The control role loads subkey seed + certificate with the same config
  shapes (`device/console/src/config/types.rs:65-78`), hosts the workspace
  store as one unit — `StoredWorkspace` including `grant_epoch`
  (`device/console/src/workspace/model.rs:141-158`) — under a single-writer
  rule, and takes over enrollment issuance, registry/directory, router
  issuing, assertion/grant minting, and the permanent-token store, per the
  C5b slice (`2026-12-13-console-binary-retirement-design.md:73-84`). The
  entry's relay to the console (`device/device/src/entry/routes/matrix.rs:106-148`
  control rows; `device/device/src/entry/door.rs:411-414` upstream refusal)
  and the console's forwardable table
  (`device/console/src/entry/http_dispatch.rs:21-71`) delete as the control
  role lands. **Token position (question 7):** the permanent token remains an
  online bearer lookup against the control-role store for C5b — the C5b gate
  requires no *console* process, not no control device
  (`2026-12-13-console-binary-retirement-design.md:80-83`). Turning tokens
  into offline-verifiable signed credentials is B3 follow-up (§7), not a
  C5b-start blocker.
- **M4 — root leaves every online machine.** Export the seed to the operator
  holder (§3), run the first renewal ceremony, deploy console/control
  builds configured subkey-only (root file absent; loaders fail closed). The
  pre-M4 root-signed acceptance in M2 verifiers retires when those
  credentials age out (≤ credential max-age, §4). Gate: two-device fixture
  with no root on either device and no console process.
- **M5 — persistent floor on devices.** Today the epoch pin is memory-only
  and re-seeded from the enrollment credential at boot
  (`device/device/src/node/workspace_pin.rs:15-20`), so a restart forgets a
  learned floor raise. Persist the learned minimum epoch on the device (the
  revocation pin is the precedent: file-as-pin, re-verified on load,
  `device/device/src/revocations.rs:9-12`) before claiming a compromised
  subkey is dead fleet-wide. Gate: compromise drill — raise floor, restart
  devices, stale subkey still refused.
- **M6 — C5b gate, then C5c/C5d.** Enroll-second-device + mint + cross-device
  call + revoke scenario with no console process, pre-C5b token/grant still
  verifying (`2026-12-13-console-binary-retirement-design.md:80-83`); then
  page/identity and binary deletion per their slices (lines 86–105 there).

## 6. Rejected options

**Option A — root replicated on every enrolled device.** Rejected: compromise
of any one device is full workspace takeover (the holder can mint admin
assertions, sign an empty revocation snapshot, certify page subkeys), and
revocation becomes advisory because the revoked party may hold the root
itself. Rotation still needs a fleet re-pin after any single loss. This is
the outcome C1 warns against: forcing a default "replicates the single point
of failure C exists to remove"
(`docs/superpowers/specs/2026-12-13-console-role-c-design.md:254-256`).

**Option C — one always-on control device holds the root.** Rejected: it
recreates that same single point of failure under a device-process name —
every enrollment, refresh, route issuance and lookup fails when that machine
is down — and it seats the root on an always-on network-facing Windows
machine, a strictly worse custody surface than the offline holder. Smallest
code move, but it is a transitional shape that is hard to leave once the
stores live there.

## 7. Open follow-ups (none blocks C5b start)

1. **B3 — token offline behaviour.** Signed offline-verifiable token
   credentials vs control-role online lookup (§5 M3 takes the lookup position
   for C5b). Decides whether token clients must reach a control device.
2. **Store single-writer mechanism** among multiple control devices sharing
   one epoch subkey (lease/fencing/read-only replicas). The *rule* is decided
   here (§5 M3, §4); the mechanism is C5b implementation design.
3. **Holder product form** (hardware key vs offline machine vs sealed medium,
   §3.1) and a **root-rotation/re-pin tooling** pass (§3.3). Operational, not
   protocol, work.
4. **Duty-split trigger.** If revocation signing ever moves to a different
   holder than minting, the certificate needs a purpose field before the
   split (§1.2); until then one routine subkey stands.
5. **New-device bootstrap reachability.** Enrollment of a brand-new machine
   still needs contact with an issuer holding the current subkey; the
   ceremony/UX for first contact is undesigned (report §2.3).
6. **Ops-frames legacy grant retirement** rides C3's credential forms
   (C1 duty 14); until then it is just another routine-subkey duty (§1.2).
7. **Floor acknowledgement telemetry.** §2.2 propagation is eventual; C4
   observability follow-ups (epoch/control counters) should eventually prove
   "retired fleet-wide" rather than assume it.

## 8. Citation audit against the custody report

Re-measured at `04d50d1f`. Drift found (report tree `c38c84d1` → this tree):

| Report citation | Now | Drift |
|---|---|---|
| `device/console/src/http/console.rs:59` load grant key | `:59` unchanged | none |
| `device/console/src/http/console.rs:104-107` root public to page host | `:104-114` (root public at `:114`) | +7 lines (subkey load inserted above) |
| `device/device/src/entry/mod.rs:211-218` page trust pin | `:214-225` | +3…+7 lines |
| `device/console/src/assertion.rs:138-213` mint | root path `:184-192`; subkey path `mint_with` `:201-306` | function split by the subkey work |
| `device/console/src/router/grant.rs:79-166` | `issue_route` `:79-107`; `issue_route_for` `:139-168` | tail grew |
| `device/console/src/http/c4.rs:16-41` | `signed_control_frame` `:20-41` | +4 lines |
| `device/console/src/revocations.rs` via `http/console.rs:60-64` | load at `http/console.rs:71-75`; append `http/fleet.rs:216-225` | moved |
| `device/device/src/console.rs:90-108` pin | `:102-109` | +~12 lines |
| `device/device/src/console/endpoint.rs:333-360` | `parse_console_key:327`, `pinned_console_key:358-359` | shifted |
| "in main no device mints; subkey branch unmerged" (report §3.3) | merged `759d196a`; console optionally mints assertions with a subkey, entry verifiers chain-check (§5 M0); grants/enrollment/control/revocation still root-signed (M1) | **semantic drift, the material one** |

All other citations used in this record were grep-checked at `04d50d1f`
(86 unique `file:line` citations, 110 occurrences, in §§0–7; every target
file exists and every cited range lies within it — mechanically re-verified
after drafting). The two design documents' own line refs were read in full:
`2026-12-13-console-binary-retirement-design.md:73-84,124-131` and
`2026-12-13-console-role-c-design.md:226-228,254-256,300-306`.
