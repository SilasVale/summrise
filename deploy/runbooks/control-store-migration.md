# Control-store migration: 2.0.50 console store → hub control store

Copy-based, **one-way**, **no live dual-run**. Source is the 9VH console data snapshot taken while the
console is stopped (taskbook §4, §5.2, Phase E). Destination is `vm2` `/var/lib/summrise-hub/control/`
(owner `summrise`, dir `0700`, files `0600`). `workspace.hub` is **not** set by the copy: production
binds the hub in a separate `summrise-device --designate-hub` run while `summrise-hub.service` is
stopped (B-1). `--hub-node-id` is fixture/recovery only and must not be used in production.

Read `deploy/interfaces-pending.md` (B-1, B-2, B-5) and the Phase 0 survey first — if the source store
has files beyond the 7 allowlisted below, or the shapes differ, **STOP** and report rather than
stretching the allowlist.

## Allowlist (all that is copied)

`workspace.json`, `tokens.json`, `devices.json`, `codes.json`, `join-codes.json`,
`connections.json`, `peer-revocations.json` (7 files; `control.lock` is tolerated as a runtime lock
and never copied). Everything else is reported and skipped, never copied:

- **B-5 note (Lead ruling):** M3b will land the console-shape store names above under
  `<data>/control`. Do **not** migrate through M3a's narrowed names (`control-devices.json`,
  `control-codes.json`, `control-joins.json`; taskbook §1.5.2/§4.2); this allowlist stays until M3b
  lands, then re-verify B-5 on the landed tree and update the allowlist/tests in one commit if the
  contract changed (STOP on any mismatch).
- `sessions.json` / session stores — **not migrated** (B8; testers re-sign-in at the hub origin);
- `audit.db*`, `denials.db*`, `p3-migration.json`, `login.code`, `page/`, `installer/`, `console.log`,
  `.bak*`, `operator.token`, seed files (`grant.key`/`*.seed`), and any unknown file.

`operator.token` is handled separately: `--operator-token-dest /var/lib/summrise-hub/secrets/operator.token`
copies it to the custody dir (0600, never in `control/`, never printed). The old console's operator
token remains the hub sign-in credential unless C5c/M4 defines a new one (B-3, B-10).
The root seed stays with the offline holder; the epoch-`N` **subkey** seed/cert are generated on the
hub in Phase C (`secrets/epoch-N.seed`, `secrets/epoch-N.cert.json`; see the C5b-M4/M5 runbook).

## 0. Preconditions

- `summrise-console` on 9VH is stopped and quiesced (no process, no `:7736` listener); the snapshot
  `snapshot\data` was copied to `vm2` `/var/lib/summrise-hub/import/console-2.0.50-<TS>/`, owner
  `summrise`, mode `0700` (snapshot is secret: token hashes/device keys).
- Phase C done: `install-hub.sh` installed the hub binary + unit + `/var/lib/summrise-hub/role.json`
  and created `control/`, `secrets/`, `mesh/`, `import/`, `evidence/`; custody files for epoch `N`
  exist (0600) and `min_epoch` matches; `summrise-hub.service` is **not running** and `control/` is
  empty.
- Run the tools as the `summrise` user (`sudo -u summrise`) so the created files are owned `summrise`;
  if run as root, `chown -R summrise:summrise /var/lib/summrise-hub/control` afterwards and re-check
  B2. The snapshot/report dirs must be readable/writable by that user.
- `N` = the migrated workspace `grant_epoch` from the survey. Do **not** bump it in migration; do not
  use `--allow-epoch-0` unless the survey/Lead explicitly accepts a 0-epoch store.

Set shell variables for the steps:

```bash
TS=$(date -u +%Y%m%dT%H%MZ)
REPO=/home/zss/summrise-product
SNAP=/var/lib/summrise-hub/import/console-2.0.50-$TS
EV=/var/lib/summrise-hub/evidence
N=<migrated workspace grant_epoch>
```

## 1. Inventory (read-only; secrets never printed)

```bash
sudo -u summrise python3 "$REPO/scripts/deploy/migrate-control-state.py" inventory \
  --source "$SNAP" --report "$EV/inventory-2.0.50-$TS.json"
```

Expected report (`schema: 1`, `kind: console-control-inventory`): `workspace` id hash, policy,
principals, `grant_epoch`, members/service_grants/shares counts, mesh present; `tokens` total,
by_kind, by_role, epoch_present/absent, expired/live; `devices` count+ids; `codes`
total/unspent/expired; `joins` total/outstanding/spent; `connections` count; `revocations`
epoch/count; `excluded.skipped` lists sessions/audit/page/installer/logs/backups; `excluded.custody`
lists seeds/operator token; `operator_token.present: true`; `files.manifest` hashes. The report
contains no token hashes/names, no device private material, no seed/token values.

Check before continuing:

- compare the counts with the Phase 0 survey (especially `tokens`, `devices`, `codes`, `joins`,
  `workspace.grant_epoch`, `workspace.mesh`); a mismatch is a **STOP**;
- `excluded.unknown`/`warnings` must be empty of unknown files (if a new file exists, resolve B-5;
  `--allow-unknown` is for review only and never makes import copy it);
- `operator_token.present` must be true (needed for `--operator-token-dest`);
- save `inventory-*.json` as evidence (B1).

Optional dry run (writes only the report; no destination files, no designate):

```bash
sudo -u summrise python3 "$REPO/scripts/deploy/migrate-control-state.py" import \
  --source "$SNAP" --hub-data /var/lib/summrise-hub \
  --role-json /var/lib/summrise-hub/role.json \
  --dry-run --report "$EV/migrate-dryrun-2.0.50-$TS.json"
```

`--dry-run` fails if `workspace.grant_epoch` is 0 (unless `--allow-epoch-0`), if the role.json
custody paths are missing/unsafe, or if the destination has non-state entries.

## 2. Import + designate (the cutover write; `summrise-hub.service` stopped)

```bash
sudo -u summrise python3 "$REPO/scripts/deploy/migrate-control-state.py" import \
  --source "$SNAP" --hub-data /var/lib/summrise-hub \
  --role-json /var/lib/summrise-hub/role.json \
  --operator-token-dest /var/lib/summrise-hub/secrets/operator.token \
  --designate-hub --device-binary /opt/summrise-hub/summrise-device \
  --report "$EV/migrate-import-2.0.50-$TS.json"
```

What it does, in order: validates source/destination/role.json/custody (key + cert exist, owner-only,
`min_epoch <= workspace.grant_epoch`; store dir matches); copies the 7 files to `control/` atomically
(0600), leaving `workspace.hub` **unset**; copies `operator.token` to `secrets/operator.token` (0600,
outside the control store); runs `/opt/summrise-hub/summrise-device --designate-hub --data
/var/lib/summrise-hub` and requires exit 0; re-inventories the destination and compares it with the
source; writes the report (no secrets). If designate fails, the command exits 1 and **does not** write
a passing report — the hub stays unbound; do not start it; fix the designate cause and restore the
fresh destination (see below) before retrying.

Refusals to expect (all exit 1, destination untouched or left for inspection):

- destination `control/` non-empty without `--force` (never hand-edit/`rm` a live store; for a fresh
  retry in the cutover window, move the partial directory to `control.failed-<TS>/` and record it);
- unknown file in the source (STOP, B-5);
- `control/` already contains a `hub` different from the one `--designate-hub` binds;
- `role.json` mismatch: `store_dir` != `control`, custody file missing or not owner-only,
  `min_epoch > workspace.grant_epoch`;
- `--operator-token-dest` inside `control/`.

Production never uses `--hub-node-id` (that sets `hub` in JSON without the device's self-enrollment;
fixture/recovery only). `--designate-hub` and `--hub-node-id` are mutually exclusive.

## 3. Verify the copy and the report pair

```bash
SNAP_INV=$(ls -t "$EV"/inventory-2.0.50-*.json | head -1)
IMPORT=$(ls -t "$EV"/migrate-import-2.0.50-*.json | head -1)
python3 "$REPO/scripts/deploy/migrate-control-state.py" compare --before "$SNAP_INV" --after "$IMPORT"
```

`compare` must exit 0 (`compare OK`); it ignores only the documented volatile fields and the
`hub` addition. Any `DIFF` is a **STOP**.

On `vm2` check the destination (B2): exactly the 7 state files in `/var/lib/summrise-hub/control`,
dir `0700`, files `0600`, owner `summrise`; `workspace.json` has `hub` set by designate and its `mesh`
unchanged from the source; no `sessions.json`, no seeds, no `operator.token` in `control/`; custody
files in `secrets/` are 0600 and the epoch seed is not a root seed. `hub-acceptance.sh` re-checks
all of this (B1/B2/B6/B8) with the two reports:

```bash
sudo scripts/deploy/hub-acceptance.sh \
  --origin https://console.saisi.online --device-id <fleet device id> \
  --token-file /run/summrise/acceptance-token \
  --control-dir /var/lib/summrise-hub/control --hub-data /var/lib/summrise-hub \
  --inventory-report "$SNAP_INV" --migration-report "$IMPORT" \
  --evidence-dir "$EV/acceptance-$(date -u +%Y%m%dT%H%MZ)"
```

## 4. What "keeps working" and what does not

- Tokens, device rows, unspent codes/joins, connections and peer revocations are copied byte-for-byte;
  existing tokens (minted before cutover) authenticate at the hub origin at the same epoch (B3, B5,
  B10). Re-sign-in at the origin is fresh: no console session is migrated (B8).
- Audit rows are not migrated into the control store as a second truth; continuity is proven by the
  hub fan-out/export evidence (B9, taskbook §4.5) and the archived console audit export in the kit.
- The old console tree/kit is never a live store: do not restart the console while the hub is running.

## 5. If the window is aborted after import

Stop, record the report/state, and follow `deploy/runbooks/rollback.md` (Drill A / first-release
rollback) with the holder seed. A fresh cutover attempt must start from a **fresh destination**
(move the partial `control/` aside, re-run inventory→import→compare) — never copy over a populated
control store without `--force` review, and never hand-edit live state.
