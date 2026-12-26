# Hostless migration and flag-day runbook (slice 5)

Status: **historical procedure (2026-12-18); the cutover was executed on 2026-12-20 and
`v2.2.15` is the current canary release (see [RELEASE.md](../RELEASE.md)).** Kept as the operator-facing
flag-day record and rollback reference.
It is the operator-facing half of slice 5 (design §10/§11/§12, decisions §13): how to move group
`Local` from the 2.2.0 host-based topology to the hostless design once a post-2.2.0 candidate is
approved. The tooling is offline/one-shot (`summrise-device hostless-genesis ...`, wrapper
`scripts/deploy/hostless-genesis.sh`); it never starts the hostless runtime and never changes the
running 2.2.0 canary by itself. All live steps (service stop/start, installs, removing the canary
workarounds, operator sign-off) are operator actions.

The `v2.2.0` tag (`b4bf79e1`), its mirror/pointer and the running canary are untouched by this
slice. Roll back decisions use the backup and the executable plan, never a moved tag.

## 1. Topology change: what flag day removes and what replaces it

The 2.2.0 canary's MCP path is the failure being retired (incident:
`/mnt/build/lanes24/lf-evidence/2.2.1-mcp-ux/vm2-route-lookup-incident.md`). Flag day removes the
canary topology, not just the host process:

| Canary workaround (remove at flag day) | Hostless post-cutover path (prove before removing) |
|---|---|
| Oracle STUN/UDP forwarder (`100.79.21.110:3479` → hub UDP port) | Direct member↔member mesh (Tailscale/LAN/direct addresses); optional untrusted broker only for NAT fallback |
| 84T Windows local broker (`C:\ProgramData\Summrise\broker`, scheduled task `SummriseLocalBroker`, pin `fe8fbed7…`) | Each member dials peers from configured direct/bootstrap addresses and cached candidates; no per-call broker dependency for delivery |
| `/home/ubuntu/hub_mesh_target.txt` (hub UDP port target, re-pointed to `58151` after the 20:16 reboot) | No hub UDP target file; no hub route source in the MCP path |
| Work bridge reverse tunnel `-R 127.0.0.1:18080:127.0.0.1:18080` and work's `cordis.patch.yml` pointing at `127.0.0.1:18080/mcp/all` (relayed through the hub's `/mcp/all`) | Work DSH talks to a direct member `/mcp/all` door (or the page `/api/group/mcp`) with no hub/vm2 relay; the work bridge itself is not group authority and stays |
| Hub `/mcp/all` aggregate/relay and every per-call 3 s broker route lookup (`ROUTE_LOOKUP_TIMEOUT = 3 s` in `v2.2.0`) | Direct one-hop delivery on every member: page `/api/group/mcp` and AI `/mcp/all` reach the target directly; fleet tokens only on `/mcp/all`, page grants only on `/api/group/mcp`; a slow/unavailable lookup yields a fast named error + `Retry-After`, never a 3 s 503 or a hang |

Post-cutover topology to record in evidence (member/address/role, which broker if any, which
member serves which door, no hub/vm2 component in the MCP data path, work bridge unchanged).
The old `GroupHost`/aggregate code and the hub role remain in the tree for 2.2.0 rollback only; the
hostless runtime does not use them. Old host-mode membership files (`group-client.json`, hub
`control/`, `role.json`, `secrets/`) are retired into the offline backup; hostless state lives in
the new `<data>/group-hostless/v1/` namespace, which 2.2.0 cannot interpret as authority.

## 2. Operator decisions this runbook assumes (design §13)

- Final genesis admins: **hub + 9VH + 84T** (3 admins; promote 9VH and 84T on the 2.2.0 host
  before migration; `--min-admins 3` is the export default). A one-admin or two-admin test group
  must pass an explicit lower `--min-admins` and is only for the new test-group pilot.
- Member allowlist: **hub + 9VH + 84T** (OPS-1); stale `DESKTOP-CPH4KB2` rows are excluded by the
  explicit allowlist, never by editing `devices.json`.
- Offline recovery anchor: generated and backed up on the offline medium; only its public key
  goes into the bundle and genesis. Runtime devices and the migration tool's runtime data
  directories never hold the anchor seed.
- Rollback choice: **option (b)** — restore the 2.2.0 backup/reinstall, revoke each named
  pre-cutover token, and require every member to leave 2.2.0 host mode and re-enroll; no
  dependency on `E+1` custody. Option (a) is reported as unavailable in the plan.
- Pilot on a **new test group first**, then migrate `Local`; no invite codes or invitation links
  are in the migration bundle or genesis. Fresh members join after cutover through the new
  invite flow.
- Canary state is recorded honestly: the 2.2.0 canary's MCP via the hub is unreliable after
  ~20:00 CST and no hostless candidate is deployed. `docs/RELEASE.md` must say this until the
  candidate is installed and proven; this runbook does not claim the canary is fixed.

## 3. Pre-cutover preparation (no live authority change yet)

Evidence directory for the window: `/mnt/build/lanes24/lf-evidence/hostless-design/slice5/` plus
the pilot's own directory. Record command lines, exit codes, JSON reports and hashes.

1. **Resource and canary preflight (M7).** Record `free -h`, `uptime`, `df -h /mnt/build` before
   and after; no acceptance runs alongside cargo builds; at most two cargo commands through
   `/mnt/build/bin/cargo-slot`, `CARGO_BUILD_JOBS=1`. Check the current canary honestly
   (`/api/group/status`, direct remote call, work DSH); if MCP is unreliable, stop there for
   live debugging and do not present a workaround retarget as a fix.
2. **Promote the second and third admins on the 2.2.0 host** (9VH and 84T) and verify the host's
   group status/roles before export. This must happen before the bundle so the exported admin set
   is three. Use the 2.2.0 admin path (`group.json` roles / page promote) and record the result.
3. **Offline recovery anchor.** On the offline medium only:
   `scripts/deploy/hostless-genesis.sh anchor-keygen --out <offline-dir>`; inspect the seed and
   record the public key and fingerprint (`anchor-inspect --seed-file ...`); make an offline
   backup of `anchor.seed`; never copy it into a runtime data directory. If the anchor is lost,
   break-glass recovery is lost; if it is compromised, the group is compromised (root).
4. **Backup the 2.2.0 host immediately before cutover.** Stop or pause writes and copy
   `control/` (`group.json`, `workspace.json`, `devices.json`, `tokens.json`, `subkey.seed`),
   the old `secrets/` custody directory, `role.json`, `audit.db` and the old topology notes to
   the offline **rollback backup** (`<offline-rollback-backup>`). This backup is the restore
   source for rollback. Record its path and file digests. Keep it off the live data path. It is
   a copy: the old authority files stay in place until `import --retire-legacy` moves them into
   a **separate** `<offline-retirement-dir>` (which must be empty or absent and outside every
   data directory; never point `--retire-legacy` at the rollback backup or at a data directory).
5. **Export the signed migration bundle** (read-only on the host store):
   `export-bundle --data <hub-data> --allowlist <hub-id,9vh-id,84t-id> --anchor-file <offline>/anchor.pub --out bundle.json --min-admins 3`
   (the allowlist carries the members' 64-lowercase-hex device ids, not display names)
   and `verify-bundle --bundle bundle.json --host-pubkey <hub-id>`; the pinned host id is the
   pre-cutover 2.2.0 `control/group.json` `hub_device_id`, recorded out of band before cutover
   (never read from the bundle being verified — every bundle/genesis command requires it, and a
   bare `verify-bundle` is a usage refusal). Export refuses while the old host's recorded device
   port is accepting connections. Check the report:
   members = 3 (CPH rows absent), admins = 3, `work-dsh-mcp` migrated with its `plugin.work` and
   other tools and `allow_destructive` preserved, `future-fleet` expiry preserved,
   `legacy-fleet` (`grant_epoch: None`) mapped at epoch 1, `local-84t` (`device` kind) excluded
   for re-mint as fleet/local door, `expired-fleet` excluded, and all five pre-cutover token
   ids/hashes recorded for rollback. The bundle carries token hashes only, never bearers, never
   invite codes and never old host credentials. Record the bundle hash.
6. **Build and co-sign the genesis.** `prepare --bundle ... --host-pubkey <hub-id> --out genesis-unsigned.json
   --genesis-nonce <32 random bytes hex> --as-of-ms <ms>`; each of the three admins signs locally
   (`sign --in <file> --host-pubkey <hub-id> --key-file identity.key --out <partial>`), then
   assemble `sign --in ... --host-pubkey <hub-id> --out genesis.json --require-complete` or use
   `build --bundle ... --host-pubkey <hub-id> --key-file ... --out genesis.json` with all three
   key files. `verify --genesis genesis.json --host-pubkey <hub-id>`. Confirm the report: 3
   admins signed, 3 tokens, epoch = E (1
   for `Local`), group id derived from the nonce, no revocations, and the genesis fence equals
   the state-core `build_genesis` result. The old host may be a member/admin only if the operator
   chose it; its bundle signature authorizes export, it is never a genesis signature by itself.
   Record bundle hash, genesis id, group id, nonce, epoch, admin set.
7. **Dry-run on a new test group.** Before touching `Local`, run the whole flow
   (`scripts/deploy/hostless-dry-run.sh` for the CLI paths, then a real 3-member test group:
   create, invite/join, partition, recovery/rotation, direct page/AI MCP with the host stopped,
   rollback clean and rollback option (b)). Record evidence. Do not migrate `Local` until the
   pilot passes and the operator signs off.

## 4. Flag-day sequence

Run in this order; stop and restore on any unexpected refusal. The migration tool prints one JSON
report on success and a named refusal (`code: detail`) on failure; exit 0 success, 1 refusal, 2
usage. Record every exit code.

1. **Announce and freeze.** Final member set, token set, admins and anchor are frozen. Remove
   stale rows from consideration only through the allowlist; do not edit the live group store.
2. **Back up again immediately before stopping the old host** (if anything changed since step 3
   of §3), including the audit DB and old topology files, into the offline rollback backup.
   Record digests. Keep the retirement directory for step 4 separate and empty/absent.
3. **Stop the old host authority (flag-day barrier).** Stop the 2.2.0 hub/group-host service and
   verify `/mcp/all` and group RPC are not answering. The candidate does not treat 2.2.0 host
   authority as valid; do not write hostless state while the old host is serving. A maintenance
   window with all members upgraded is recommended; no dual-running authority.
4. **Retire old authority and import genesis on the ex-hub** (this device's identity becomes a
   hostless member):
   `import --genesis genesis.json --host-pubkey <hub-id> --data <hub-data> --retire-legacy <offline-retirement-dir>`.
   The retirement moves `control/`, `secrets/`, `role.json`, a root `group.json` and the old
   `group-client.json` when present into the offline backup, writes a private retirement manifest,
   and leaves `identity.key`, `audit.db`, the mesh transport pointer and `group-hostless/`. The
   retirement target must be outside the data directory and empty or absent; the rollback backup
   from §3.4 stays untouched as the restore source.
   Import refuses with `legacy_authority_present` if old authority is still present and no
   `--retire-legacy` was given; never bypass that by deleting files by hand. Verify `inspect
   --data <hub-data>` reports no hard legacy files and hostless state present.
5. **Import the other members.** 9VH: `import --genesis ... --host-pubkey <hub-id> --data
   <9vh-data> --retire-legacy <offline-9vh-retirement-dir>` (its `group-client.json` moves out;
   rollback backup and retirement dir are separate). 84T: `import --genesis ... --host-pubkey
   <hub-id> --data <84t-data>` (clean) or with `--retire-legacy <offline-84t-retirement-dir>` if
   an old client file exists. All members must
   leave 2.2.0 host mode (old host config/credentials removed, old `/mcp/all` host service
   disabled); the retirement report is the evidence. Import is idempotent for the same genesis
   and refuses a different genesis over an existing ledger (`hostless_state_exists`).
6. **Plan rollback and check members.**
   `rollback-plan --bundle bundle.json --genesis genesis.json --host-pubkey <hub-id> --data <hub-data> --out rollback-plan.json`
   and `rollback-check --bundle bundle.json --genesis genesis.json --host-pubkey <hub-id> --data
   <hub-data> --data <9vh-data> --data <84t-data>`. `rollback-check` exits 1 while printing its
   report when a data directory is missing, has no readable identity, or still carries 2.2.0
   host-mode authority; a typo or a pre-import directory is `not_clean`, never `clean`. With no hostless
   admin writes the plan is `clean` / `clean_restore`; after any hostless admin write it is
   `lossy` / option `b`, names every pre-cutover token, the tokens revoked during the hostless
   period (with copied expiry/tombstone), hostless-minted tokens that would be lost, `device`-kind
   replacements and members to re-enroll / leave host mode. Check the rollback decision before
   declaring cutover complete.
   **Mandatory cross-member head check:** `rollback-plan` is hub-data-centric and
   `rollback-check` only verifies each directory's identity, legacy-authority and hostless
   cleanliness — neither proves every member shares the hub's canonical head. For the hub and
   every member run
   `anchor-head --data <dir> --out <member-head.json> --proof-out <member-proof.json>` and compare
   each canonical head fence id and epoch with the hub plan's `last_hostless_fence` (and each
   other). Any divergence or mismatch (for example a partitioned member applied an admin write
   the hub has not merged) means the hub plan's `hostless_admin_writes: false` is **not**
   authoritative: stop, record the divergence, reconcile, and treat the rollback as lossy option
   (b). Record the compared head ids/epochs in the window evidence.
7. **Retire the canary transport workarounds and record the topology.** Only after direct
   reachability is proven with the host/hub process stopped and the old host keys retired:
   disable/remove the 84T local broker task and broker files, stop the oracle STUN/UDP forwarder,
   remove `/home/ubuntu/hub_mesh_target.txt`, remove the work reverse tunnel `-R ...:18080` and
   point work's `cordis.patch.yml` at the direct member `/mcp/all` door. Keep the work bridge
   (`bridge.ps1`/nginx) as transport, not authority. Record the post-cutover topology and the
   removed-workaround list with evidence; no oracle/broker/hub-UDP/tunnel remains in the hostless
   MCP path.
8. **Prove MCP usability before sign-off.** With hub/host stopped, a page call via
   `/api/group/mcp` and an AI `/mcp/all` call from one member reach another member directly, with
   no second forwarder; a slow (≥4 s) or unavailable broker/lookup does not turn a reachable
   target into a 3 s 503; the DSH client shows readable named errors (target, tool, trace,
   `may_have_run`, retry advice, `Retry-After`); a 43 s `runs.exec` returns its result before any
   gateway limit; 640 s async behavior is documented and the client timeout floor is set; no
   `session_required`/`txn_required` storm occurs for foreign sessions. Record the evidence and
   the M1–M8 checklist items (see `docs/design/2026-12-18-hostless-acceptance-checklist.md`).
9. **Fresh invitations after cutover.** Existing invite codes are not in the bundle and are not
   accepted as hostless authority. Invite users through the new hostless invite flow; every
   fence clears outstanding invites; re-adding a removed member needs a fresh invite causally
   after the removal. Never paste a raw invite code into a proposal/bundle or a shared evidence
   file.
10. **Record and sign off.** Cutover window, bundle/genesis/group/nonce hashes, last hostless
    fence, rollback plan/decision, topology before/after, removed workarounds, canary state and
    operator sign-off go in the evidence record. Publish/update only after the acceptance
    checklist and independent reviews are signed off; `v2.2.0` tag/mirror stay untouched.

## 5. Rollback decision and execution

Decide explicitly; record the decision and timestamp.

Rollback classification is hub-data-centric; run the cross-member `anchor-head` comparison in
§4.6 first and record it. `rollback-check` is a per-directory integrity check (directory present,
readable identity, no legacy authority, hostless namespace), **not** a cross-member proof that
all members share the hub's head.

- **Before any hostless admin write (clean):** stop hostless, restore the 2.2.0 host backup
  (control/secrets/role/audit from the offline rollback backup, not the retirement directory)
  and the 2.2.0 binaries, restart the old host, restore members'
  old `group-client.json`/role from the same backup or re-enroll them, and reinstall/verify the
  old process. `rollback-plan` reports `clean` / `clean_restore`, `hostless_admin_writes: false`.
  Do not restore old authority into a data directory that still has hostless state; remove/move
  the hostless ledger aside first (retry requires a clean directory).
- **After any hostless admin write (lossy, option b selected):** hostless state is discarded;
  restore the backup and reinstall/start 2.2.0 (downgrade is not assumed automatic; test the
  reinstall path). On the restored host, **revoke each named pre-cutover token** listed in
  `rollback_plan.revoke_on_restored_host` (all five for the canary fixture; every pre-cutover
  token so nothing revoked hostless revives), including the subset revoked during the hostless
  period (`revoked_during_hostless`, with the copied expiry/tombstone metadata). **Re-enroll every
  member** and require **every member to leave 2.2.0 host mode** (remove host-mode config/
  credentials, disable the old `/mcp/all` host service) before hostless is retried. Tokens minted
  hostless are lost; `device`-kind tokens must be re-minted as fleet or replaced by local `/mcp`.
  Do not roll back to a state that cannot do either option (a) E+1 custody or (b) named
  revocations + all members leave host mode.
- **Forbidden rollback shortcuts:** moving the `v2.2.0` tag/mirror/pointer, relying on an
  auto-downgrade, reading the hostless ledger as 2.2.0 authority, or restoring the old host
  while hostless members are still serving group traffic.

## 6. Offline anchor: backup, rotation and recovery ceremony

- **Custody:** the anchor seed lives only on the offline medium (owner-only file) plus offline
  backups; runtime devices and the migration bundle hold only the public key. Fingerprint the
  public key and verify it matches on both media before relying on it. The anchor is separate
  from every member/host key; an anchor equal to a current or removed member (including the old
  2.2.0 host identity when it was a member) is refused. `anchor-keygen --out <offline-dir>`
  refuses a target that is, or is under, a runtime device data directory.
- **Canonical-head source for a recovery prepared off-device:** an honest member's synced ledger
  (or the offline backup's ledger). Either export the head and its chain proof on the member:

  ```
  summrise-device hostless-genesis anchor-head --data <synced-member-data> \
    --out canonical-head.json --proof-out canonical-head-proof.json
  ```

  or export the recovery head on the page's Recovery panel and move the base64url
  `recovery_head` blob (`recovery-head.blob`) to the offline medium. A plain
  `canonical-head.json` is a head display, not a chain proof: a non-genesis bare head passed as
  `--prev-fence` is refused (`prev_fence_unverified`). Use `--prev-fence
  <canonical-head-proof.json | recovery-head.blob>` or `--data <synced-member-data>`; a genesis
  head is self-proving. A stale or losing `prev_fence`, or a proof/ledger that resolves to a
  different head, is rejected (`stale_prev_fence`/`prev_fence_not_canonical`). Never take the
  head from a device you are recovering from. **Operation-carrying heads:** when the canonical
  head fence includes operations (for example a committed token revocation), the state core
  needs those operations to re-resolve the chain. The `anchor-head --proof-out` proof, the
  `--data` ledger path, and the page `recovery_head` blob all carry them (the page export
  includes the stored `ops`); `anchor-verify --import-out`/`--blob-out` writes them into the
  wrapper/blob. `recovery_import` parses wrapper/raw/blob `ops` and inserts them before resolving
  `prev_fence`, so a fresh or wiped removed machine can import an operation-carrying wrapper or
  blob directly: `--allow-pending-acceptances` stores the wrapper and its operations in the
  pending proof, and `recovery_accept` rebuilds the base chain with them (including across a
  restart). An older page blob, or a proof exported without `--data`, may still lack operations;
  the anchor tools then refuse it with a message naming the missing operations — re-export the
  head on an honest synced member with `anchor-head --data <synced-member-data> --proof-out
  canonical-head-proof.json` and use that as `--prev-fence` / import source. A pure epoch-bump /
  membership head needs no operations and imports on a fresh machine from the wrapper/blob as
  before.
- **Recovery proposal (`anchor-prepare`):** build the unsigned recovery fence from the verified
  canonical head; no record id is computed by hand:

  ```
  summrise-device hostless-genesis anchor-prepare --prev-fence recovery-head.blob \
    --out recovery-proposal.json
  ```

  (or `--prev-fence canonical-head-proof.json` or `--data <synced-member-data>`). Options:
  `--members <csv>`, `--admins <csv>`, `--epoch <n>`, `--anchor-pubkey <64hex>`/`--anchor-file
  <path>`, `--as-of-ms <ms>`. Defaults keep the previous member/admin/anchor sets and set
  `epoch = previous + 1`. The proposal is self-contained:
  `{format: "summrise-hostless-recovery-proposal", version: 1, prev_fence, prev_proof,
  acceptance_spec, fence}` (the signed fence is the same fence body + anchor signature). It
  carries no live tokens and copies exactly the unexpired prior tombstones
  (`retained_revocations` of the previous snapshot, controlled by `--as-of-ms`), so a recovery
  after a committed token revocation keeps its tombstone; a hand-edited empty-revocation recovery
  is refused (`recovery_invalid`). A recovery must bump the epoch strictly.
- **R9 acceptance rules (match the state core):** newly added/re-admitted devices sign member
  acceptance; an added admin that was already a member (promotion by recovery) needs no admin
  acceptance; an added admin that was not already a member signs both member and admin
  acceptance. Current members need no acceptance. `anchor-prepare` lists exactly who must accept
  in `report.acceptance_spec`. By default `anchor-sign`/`anchor-verify` require those acceptances
  to be attached to the proposal already. For a recovery that adds or re-admits devices (or adds
  a non-member admin), add `--allow-pending-acceptances` to `anchor-sign` and `anchor-verify`:
  the signed fence is imported as pending and each named device accepts on its Recovery page
  (`/api/group/recovery/accept`); the fence applies once every named device accepted. Attached
  acceptances are still verified and a new non-member admin without admin acceptance is refused
  (`admin_acceptance`).
- **Sign and verify:** with the proposal on the offline medium:

  ```
  summrise-device hostless-genesis anchor-sign --fence recovery-proposal.json \
    --seed-file <offline>/anchor.seed --out signed-recovery-fence.json
  summrise-device hostless-genesis anchor-verify --fence signed-recovery-fence.json \
    --prev-fence recovery-head.blob --import-out recovery-import.json \
    --blob-out recovery-import.blob
  ```

  (`--prev-fence <canonical-head-proof.json | recovery-head.blob>` or `--data
  <synced-member-data>`; the proposal's embedded `prev_proof` already covers the prepared head,
  and the override is re-checked. Add `--allow-pending-acceptances` for the deferred-acceptance
  case above.) The outgoing anchor signs a rotation; after a rotation only the new anchor signs
  the next recovery. A recovery fence is only valid as a full chain (`genesis -> ... ->
  recovery`); `anchor-sign`/`anchor-verify` validate it through the state core against the
  proof/ledger, and a non-genesis prev without a chain proof or ledger is refused.
- **Import into the Recovery panel:**
  - A member (or removed device) that already has a ledger whose canonical chain contains the
    recovery's `prev_fence` pastes the plain signed fence JSON (`signed-recovery-fence.json`);
    the page wraps it as `{blob}` for `/api/group/recovery/import`. A base64url blob works too.
  - A fresh or removed machine with no usable ledger (or whose last head is not the recovery's
    `prev_fence`) needs the chain proof: paste `recovery-import.blob` (base64url) or the
    `{fence, genesis, fences[, ops]}` wrapper JSON written by `anchor-verify --blob-out`/`--import-out`
    (the same helper is `anchor-blob --in signed-recovery-fence.json --prev-fence
    recovery-head.blob --out recovery-import.blob [--json-out recovery-import.json]`). A plain
    signed fence alone on a fresh device is refused (`invalid_recovery_blob`). For an offline
    relay, carry the proof wrapper/blob; no raw invite codes, secrets or bearer tokens travel in
    the proposal or blob.
  - After import, any outstanding acceptances appear on the named devices' Recovery pages; when
    every named device accepted, the recovery applies and the epoch bumps (tokens are re-minted).
- **Rotation:** generate a new offline anchor pair (`anchor-keygen --out <fresh-offline-dir>`),
  prepare a recovery that changes `anchor_pubkey` to the new public key (keeping members, or
  adding with acceptance), sign it with the outgoing anchor, verify/import it, then distribute the
  new public key and its fingerprint. The new anchor cannot be a current or removed member's key
  or the old host identity (history is checked from the chain; `anchor_is_member`). Destroy/retire
  the old seed only after the new anchor is backed up and the fence is verified; the next
  recovery/rotation must be signed with the new seed. Record old/new anchors, generation, prev
  fence, accepted members/admins and the evidence hashes. Losing both anchor copies removes
  break-glass; a rogue admin quorum cannot rotate the anchor without the anchor key.

## 7. Evidence to retain

Per window: preflight resource/canary records; backup manifest/digests; old topology and removed
workarounds; bundle JSON + report + verify; unsigned/signed genesis + reports + genesis/group ids
and nonce; retirement manifests; member import reports and rollback-check; rollback plan and
decision; post-cutover topology; M1–M8/A1–A8 proof; canary state statement; operator sign-off.
The slice-5 synthetic dry run (no live host) is
`scripts/deploy/hostless-dry-run.sh`; its final record (exit 0, 2026-12-19) is
`/mnt/build/lanes24/lf-evidence/hostless-design/slice5-fixes/dry-run-final.{log,json}` — it runs
the pinned-host `verify-bundle` usage refusal, bundle export/verify, genesis build/verify, the
legacy-authority refusal then retirement import, member imports, rollback plan/check, canonical
head + chain proof, and the offline anchor prepare → sign → verify → wrapper/blob → decode
ceremony. The executable CLI safety tests are
`cargo test -p summrise-device --bin summrise-device group::migration` (bundle mapping/refusals,
genesis/co-sign/import, legacy refusal/namespace isolation, anchor recovery/rotation, rollback
clean/lossy, CLI-shaped refusal paths). They do not replace the real test-group pilot or the
M1–M8 acceptance gates; they prove the migration/refusal rules and the operator tool surface.
