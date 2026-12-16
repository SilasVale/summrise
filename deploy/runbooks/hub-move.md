# Moving the hub (B6) — deliberate, recorded, not part of M6

Design reference: taskbook §2.7. The final architecture allows any device to be the hub, but there is
**no live replication and no automatic failover**. Moving the hub is a recorded maintenance operation,
not a hot migration. The moved-to host must satisfy the same deployment target as `vm2` (Linux, managed
always-on host, tailnet address, Python 3, `systemctl`/`ss`/`curl`/`nginx`, no public 7736/7737).

The identity binding landed in M3b/M4a: `workspace.hub` is the hub's node id (its `identity.key`), set
by `summrise-device --designate-hub --data <data>` (service stopped; resolves the root anchor and
epoch chain). A clean move keeps the same identity by restoring the hub-state kit (which carries
`identity.key`, `role.json`, `control/`, `secrets/` and the refresh store) on the new host; a
compromise move generates a new identity and re-binds through the supported procedure. Never
hand-edit `workspace.hub` and never copy state onto a running hub.

## 0. Record the move before touching anything

Record: who/when/why (planned vs compromise), old/new host names + tailnet IPs, source artifact version
and sha, `control/` manifest sha256, `workspace.id` hash, `grant_epoch`, device list/count, mesh record
`{broker, pins}` (public), current pointer version/raw sha, whether broker/relay move, whether the origin
IP/DNS/TLS moves, the maintenance window, and the rollback owner. Freeze control changes for the window
(no mint/enroll/revoke; note start/end). Announce that local entries keep working.

## 1. Snapshot the old hub (one control home)

1. Stop `summrise-hub` (and `summrise-broker`/`summrise-relay` only if they move): `systemctl stop
   summrise-hub`; confirm no `:7736`/`:7737` listener; record UTC time. Never run two hubs against the
   same workspace.
2. Take a verified **hub-state kit** while `summrise-hub` is stopped (`scripts/deploy/hub-state.py`;
   0700 kit / 0600 files + `manifest.json`, outside any live path and outside the data dir/mirror; it
   refuses a held `control.lock`, a root seed and unknown files under `control/`/`secrets/`):
   ```bash
   sudo python3 scripts/deploy/hub-state.py backup --hub-data /var/lib/summrise-hub \
     --kit /var/backups/summrise-hub-move-$TS --out /var/lib/summrise-hub/evidence/hub-state-move-$TS.json
   sudo python3 scripts/deploy/hub-state.py verify --kit /var/backups/summrise-hub-move-$TS
   ```
   The kit carries `control/` (present allowlist files; absent `join-codes.json`/`peer-revocations.json`
   = empty/0; `control.lock` never; `refresh.json` when a browser has signed in, hash-only rows 0600;
   the transient `login.code` never — re-mint a link with `summrise-device --login-link <origin>
   --data <new-data>` after the move), `role.json`, `secrets/` (epoch subkey seed + root-signed cert for
   the current epoch; pre-provisioned `N+1`; public root anchor `root.pub`; `operator.token` — **never**
   a root seed; a root seed on the hub is a STOP/custody breach), `identity.key`, `entry-sessions.json`,
   `events.jsonl`, `state.json`, `workspace/` and `mesh/broker.key` (when present). `import/` and
   `evidence/` are excluded; copy migration/acceptance evidence separately. Keep the root seed offline
   with the holder. Note the certificate's 7-day lifetime (`MAX_SUBKEY_CERT_AGE_MS`): renew before the
   kit restores if needed (`hub-ceremony.sh --check` on the new host).
3. If the reason is a compromise: treat the old host as untrusted — do not reuse its keys; rotate the
   broker identity/operator token/epoch subkey per the M4a runbook (`hub-ceremony.sh --bump` with a
   fresh epoch; `--sign-subkey` with the holder), do not restore `identity.key` from the old host
   (generate a new hub identity and re-bind/recover through the supported procedure), and do not copy
   device keys from it except through the sanctioned state copy.

## 2. Prepare the new host

1. Same install path: `scripts/deploy/install-hub.sh --check-only` then apply with the **same signed
   artifact/sha/version** and `--min-epoch N`; it creates `/opt/summrise-hub`, `/var/lib/summrise-hub`
   (`control/`, `secrets/`, `mesh/`, `import/`, `evidence/`), `role.json` (0600, `store_dir: "control"`,
   `secrets/epoch-N.seed`, `secrets/epoch-N.cert.json`), renders the unit with the release facts
   `--release-version 2.1.0 --release-sha <hub artifact sha> --release-channel <canary|stable>` (no
   `__RELEASE_*__` placeholders), and enables (does not start) the unit. On a moved host the hub
   binary/sha may differ from the old host; record the new sha and pass it to acceptance.
2. Stop the old hub, then restore the verified kit on the new host (dry-run first; `--force` archives
   the fresh install's empty/placeholder managed state to a sibling `pre-restore-<TS>` dir; `--owner
   summrise` chowns when run as root). It writes `control/`, `role.json`, `secrets/`, `identity.key`,
   `entry-sessions.json`, `events.jsonl`, `state.json`, `workspace/` and `mesh/broker.key` with
   rollback modes and re-verifies every hash. Do not start the hub yet.
   ```bash
   sudo python3 scripts/deploy/hub-state.py restore --kit /var/backups/summrise-hub-move-$TS \
     --hub-data /var/lib/summrise-hub --owner summrise                 # dry-run: plans + verifies only
   sudo python3 scripts/deploy/hub-state.py restore --kit /var/backups/summrise-hub-move-$TS \
     --hub-data /var/lib/summrise-hub --owner summrise --force --apply
   ```
3. With the kit restored the hub keeps its node identity (`identity.key`) and `workspace.hub` binding —
   no re-designate is needed. Verify with `scripts/deploy/hub-ceremony.sh --check` (role/anchor/custody/
   cert) and a stopped-hub `--designate-hub` only if `workspace.hub` is unset (a clean move from a
   designated store leaves it set). If the move deliberately changes identity (compromise), or if an
   older/newer state shape requires it, follow the supported procedure: re-bind via `--designate-hub`
   with the root anchor + epoch certificate (`migrate-control-state.py` / hub-role docs), record
   `workspace.hub` before/after and how the old hub's own device row is handled (revoked/removed via
   the supported control path), and re-verify nodes' peer state. Never hand-edit `workspace.hub`.
4. Broker/relay: if they stay on the old host, keep the workspace `mesh` record unchanged and ensure
   the new hub unit has the recorded `SUMMRISE_MESH_RELAY=<relay>` (deployment fact, no secret). If
   they move, move `mesh/broker.key` (0600), re-run `summrise-broker --print-pin --tls-identity …`,
   update the workspace `mesh` record and each node's delivered `console.json` through the supported
   path (not hand-edited); the pin is public, the key is not.

## 3. Cut over ingress and start the new hub

1. If the new host takes over the origin role: move/duplicate the nginx vhost + mirror snippet +
   mirror content + TLS material per the taskbook §2.3/§5.2 backups. Keep 7736/7737 loopback-only;
   `proxy_pass http://127.0.0.1:7736;` must point at the new host's entry (the loopback is host-local;
   a remote nginx cannot reach another host's loopback — the origin host and hub entry must be
   co-located, or the topology change is recorded separately). If the origin name moves to a new
   tailnet IP, update the A record/tailnet name and TLS cert validation; do not widen the listener.
2. Start `summrise-hub` (and broker/relay if they moved); `systemctl is-active`/`is-enabled`; confirm
   `ss -ltnp` shows 7736/7737 only on 127.0.0.1 and mesh ports only on the tailnet IP; `curl` loopback
   `/health` with the origin `Host` → 200 hub/2.1.0 (from the unit's `--release-version` fact); wrong
   Host → 421; `systemctl cat summrise-hub` shows the release flags matching the new hub binary sha.
3. Repoint clients/origin and reload nginx (`nginx -t` first); never restart DSH/cloudflared.

## 4. Re-verify (same acceptance bar as the cutover)

- `scripts/deploy/exposure-audit.sh --device-id <device>` passes in deployment mode;
- `scripts/deploy/hub-acceptance.sh` passes with the migration reports (or fresh inventory/compare of
  the restored store), control-dir hashes and role/custody checks, and `--expected-release-sha
  <new hub binary sha> --expected-release-channel <channel>` (A11 unit-scan + A2 `/health.version`);
- an existing pre-move device token works at the origin (`hub-token-proof.py` / B3), `/fleet` shows
  nodes online, a cross-device call produces exactly one authorization + audit pair, enroll/mint/
  revoke/refusal works, page meta 2.1.0, fresh operator sign-in works, no sessions store;
- if broker moved: nodes carry the new pin/origin and `/lookup`+call path works (direct/relay recorded).

## 5. Retire the old hub (no second truth)

Stop and disable `summrise-hub` on the old host; archive then remove its `/var/lib/summrise-hub/control`
and custody files (do not leave a live or restorable copy on an untrusted host; if kept as a sealed
backup, record where/owner and why); remove the old nginx upstream/origin role if ingress moved; scan
for listeners/processes; record the old host is no longer a hub.

## 6. Rollback and state divergence

Reversing the move (stop new, start old, restore ingress/backup) is possible only before control
writes diverge; the old host's own `hub-state.py` kit restores its exact state, and the M4a epoch rule
applies — once a node confirms a newer epoch, a lower-epoch store is refused by the pin floor and
there is no downgrade path (restore N+1 state or fix forward). Any mint/enroll/revoke/token/device/workspace change made on the new hub after
cutover is **not** merged back automatically: reconcile by replaying/revoking through the control API
and recording the divergence, or keep the new hub. Do not run both to "compare".

## 7. Evidence and STOP conditions

Evidence: before/after control manifest, `workspace.hub` binding record, role/secret modes, exposure
and acceptance outputs, token proof, cross-device audit pair, mesh pin record (if moved), ingress
diff, timestamps, rollback note, removal/archive of the old hub store.

STOP on: any root seed found on a hub; two hubs reachable for the same workspace; new hub cannot bind
the workspace / designate; `workspace.hub` differs without a recorded identity procedure; a restored
certificate is past its 7-day lifetime or a node already confirmed a newer epoch; duplicate
authorization or missing target audit pair; exposure failure; lost token/device/code rows; any
unrecorded control write during the window.
