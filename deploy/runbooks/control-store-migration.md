# Control-store migration: 2.0.50 console store → hub control store

> **C5e context:** the console crate/routes/deploy scripts are gone from the repo; this migration
> applies only to the pre-cutover **9VH 2.0.50** host and its state-only snapshot. The final 2.1.0
> release is the console-free 8-role/22-asset set; the hub entry answers `/installer*` 404 and
> serves the embedded page (legacy `<data>/console.json` and `<data>/console-token.json` on-disk names
> are kept for 2.1.0 devices).

Copy-based, **one-way**, **no live dual-run**. Source is the 9VH console **state-only** snapshot
(`snapshot\data` from `backup-console-host.ps1`, full or `-StateOnly`) taken while the console is
stopped and quiesced (taskbook §4, §5.2, Phase E; `tokens.json` drifts while it runs). The real 9VH
data root is `C:\SummriseConsole` itself (`run-console.cmd` sets `DIR=C:\SummriseConsole` and passes
`--data %DIR%`, expanded by the PS tools), **not**
`C:\SummriseConsole\data`; state files sit beside the exe. Destination is `vm2` `/var/lib/summrise-hub/control/`
(owner `summrise`, dir `0700`, files `0600`). `workspace.hub` is **not** set by the copy: production
binds the hub in a separate `summrise-device --designate-hub` run while `summrise-hub.service` is
stopped (B-1). `--hub-node-id` is fixture/recovery only and must not be used in production.

Read `deploy/interfaces-pending.md` (B-1, B-2, B-5) and the Phase 0 survey first — if a **required
state file is malformed** (`workspace.json`, `tokens.json`, `devices.json`) or the shapes differ from
the contract, **STOP** and report rather than stretching the allowlist. Non-state files in the source
are ignored and reported, never copied.

## Allowlist (all that is copied)

`workspace.json`, `tokens.json`, `devices.json`, `codes.json`, `join-codes.json`,
`connections.json`, `peer-revocations.json` (the 7-name allowlist; `control.lock` is tolerated as a
runtime lock and never copied). Two hub-only names are never migrated: `control/refresh.json` (the
C5c-1 signed-in browser refresh store: hash-only rows, 0600, never copied into or over a hub store)
and `control/login.code` (C5c-2 transient one-time code, ≤2 min TTL); both are recorded under
`excluded.skipped` and are accepted at the destination as hub-only non-migrated state by
`hub-acceptance.sh` B2 (which validates `refresh.json`'s hash-only shape and skips `login.code`).
Only **present** files are copied: on the real 9VH store **5 of 7**
exist — `workspace.json`, `tokens.json`, `devices.json`, `codes.json` (`[]`), `connections.json`
(`[]`); `join-codes.json` and `peer-revocations.json` are **absent** (lazy-created) and mean empty/0,
not drift. Everything else is reported and skipped, never copied:

- **B-5 note (Lead ruling, re-verified by survey 2026-12-16):** the filenames above are the contract;
  the source root has many non-state extras (`grant.seed*`, `.bak*`, `page/`, installer, audit DBs,
  `sessions.json`, `operator.token`, `console.json`, `console-token.json`, `access-jwks.json`). They
  are ignored (reported under `excluded.unknown`/`excluded.custody`/`excluded.skipped`), never copied
  and never a STOP. M3b will land the console-shape store names above under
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
The root seed stays with the offline holder; the epoch-`N` **subkey** seed/cert and the public root
anchor are installed on the hub in Phase C (`secrets/epoch-N.seed`, `secrets/epoch-N.cert.json`,
`secrets/root.pub`; M4a CLI, wrapped by `scripts/deploy/hub-ceremony.sh` — see
`docs/OPERATIONS.md#the-hub-role-and-key-custody-m4a` and `m6-cutover.md`). The certificate lives at
most **7 days** (`MAX_SUBKEY_CERT_AGE_MS`); sign it on ceremony day and renew with the holder before
expiry. `role.json` names `control.root_public_key_file: "secrets/root.pub"` (public); the root seed
never reaches the hub.

Legacy workspace defaults (console `workspace/model.rs`): a row with only `id`+`name` is read as
`grant_epoch` **1**, `principals` 1, policy **Open** (for ≤1 principal), and no
`granted`/`members`/`service_grants`/`shares`/`mesh`/`hub`. The inventory report records the absent
fields and their effective values (`grant_epoch_present`, `policy_present`, `policy_effective`,
`principals_present`, `principals_effective`, `defaults_applied`) and preserves absent fields rather
than inventing data; migration keeps `hub` unset until designate.

**Mesh is never synthesized.** The real 9VH source has no `workspace.mesh` record (the old console
used `--mesh-broker` flags); migration preserves that absence, so `hub-acceptance.sh` C1 fails
until the record is set with the offline one-shot in §2b. If a source does carry a `mesh` record it
is copied byte-for-byte and C1 still requires `mesh.broker` and a `mesh.pins` entry to match the
broker's `--print-pin`.

## 0. Preconditions

- `summrise-console` on 9VH is stopped and quiesced (no process, no `:7736` listener); the snapshot
  `snapshot\data` was transferred to `vm2` `/var/lib/summrise-hub/import/console-2.0.50-<TS>/` (9VH has
  no SSH/Python: tailnet upload receiver `scripts/deploy/snapshot-receiver.py`, `rollback.md` §2.2;
  `sha256sum -c snapshot.sha256` on vm2), owner `summrise`, mode `0700` (snapshot is secret: token
  hashes/device keys). `backup-console-host.ps1` wrote `audit\audit-export.meta.json` for the audit
  export route/bounds; that file is evidence, not migration input. The real `run-console.cmd` `set
  DIR=C:\SummriseConsole` + `--data %DIR%` is expanded by the backup/restore scripts; the migration
  source is the state-only snapshot directory, not the console root.
- Phase C done: `install-hub.sh` installed the hub binary + unit + `/var/lib/summrise-hub/role.json`
  and created `control/`, `secrets/`, `mesh/`, `import/`, `evidence/`; custody files for epoch `N`
  exist (0600), the public root anchor `secrets/root.pub` is one 64-lowercase-hex key (or the role
  omits the field and the compiled build pin is the anchor), `min_epoch` matches, and
  `hub-ceremony.sh --check` prints `CHECK_OK`; `summrise-hub.service` is **not running** and
  `control/` is empty.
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
principals, `grant_epoch`, members/service_grants/shares counts, mesh present, and the
present/effective/defaults fields above; `tokens` total,
by_kind, by_role, epoch_present/absent, expired/live; `devices` count+ids; `codes`
total/unspent/expired; `joins` total/outstanding/spent; `connections` count; `revocations`
epoch/count; `excluded.skipped` lists sessions/audit/page/installer/logs/backups; `excluded.custody`
lists seeds/operator token; `excluded.unknown` lists ignored non-allowlist entries;
`operator_token.present: true`; `files.manifest` hashes. The report
contains no token hashes/names, no device private material, no seed/token values.

Check before continuing:

- compare the counts with the Phase 0 survey (2026-12-16: `workspace` effective `grant_epoch` 1,
  absent policy/principals/members/grants/shares/mesh; `tokens` 14 = 13 fleet/1 device, 10 expired/
  **4 live**; `devices` 4; `codes` 0; `joins` 0 (absent); `connections` 0; `revocations` 0 (absent);
  `tokens.epoch_present` 0). A mismatch is a **STOP**;
- `warnings` should list only the expected legacy-default and absent-join/revocation notices;
  `excluded.unknown` lists ignored non-state entries (e.g. `console-token.json`, `console.json`), not
  an error; `--allow-unknown` remains accepted for compatibility but is a no-op (unknown source files
  are never copied);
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

What it does, in order: validates source/destination/role.json/custody (key + cert exist, owner-only;
`root_public_key_file` when named exists and is one 64-lowercase-hex key; `min_epoch <=
workspace.grant_epoch`; store dir matches); copies the **present allowlist files** to
`control/` atomically (0600; on 9VH 5 files — absent `join-codes.json`/`peer-revocations.json` are
not fabricated, the hub reads them as empty), leaving `workspace.hub` **unset**; copies
`operator.token` to `secrets/operator.token` (0600,
outside the control store); runs `/opt/summrise-hub/summrise-device --designate-hub --data
/var/lib/summrise-hub` and requires exit 0; re-inventories the destination and compares it with the
source; writes the report (no secrets). If designate fails, the command exits 1 and **does not** write
a passing report — the hub stays unbound; do not start it; fix the designate cause and restore the
fresh destination (see below) before retrying.

Refusals to expect (all exit 1, destination untouched or left for inspection):

- destination `control/` non-empty without `--force` (never hand-edit/`rm` a live store; for a fresh
  retry in the cutover window, move the partial directory to `control.failed-<TS>/` and record it);
- malformed required source state file (`workspace.json`/`tokens.json`/`devices.json`) or an invalid
  allowlisted JSON file (STOP; unknown/non-state source files are ignored, not a refusal);
- `control/` already contains a `hub` different from the one `--designate-hub` binds;
- `role.json` mismatch: `store_dir` != `control`, custody file missing or not owner-only, named root
  anchor missing/malformed, `min_epoch > workspace.grant_epoch`;
- `--operator-token-dest` inside `control/`.

Production never uses `--hub-node-id` (that sets `hub` in JSON without the device's self-enrollment;
fixture/recovery only). `--designate-hub` and `--hub-node-id` are mutually exclusive.

## 2b. Workspace mesh record (B-7; `summrise-hub.service` still stopped)

Migration is import-only: it does not synthesize `workspace.mesh`. After §2 (the store is hub-bound
and the hub is still stopped) and Phase D (`install-mesh-infra.sh` minted `mesh/broker.key` and
printed the pin), write the record through the offline wrapper:

```bash
PIN="$(/opt/summrise-hub/summrise-broker --print-pin \
  --tls-identity /var/lib/summrise-hub/mesh/broker.key | grep -Eo '[0-9a-f]{64}' | head -n 1)"
sudo -u summrise "$REPO/scripts/deploy/hub-ceremony.sh" \
  --hub-data /var/lib/summrise-hub --role-json /var/lib/summrise-hub/role.json \
  --device-binary /opt/summrise-hub/summrise-device --user summrise \
  --set-mesh --broker https://100.85.163.159:8443 --pin "$PIN"
```

Expected: `workspace mesh set: workspace=<id> hub=<hub> broker=https://100.85.163.159:8443
pins=<pin>` followed by `hub-ceremony: MESH_OK workspace=<id> broker=... pins=...`. The wrapper
validates the URL and 1-2 64-lowercase-hex pins, runs
`summrise-device --set-workspace-mesh --data /var/lib/summrise-hub --broker ... --pin ...`, then
reads `control/workspace.json` back and prints the public broker/pins. The device takes
`control.lock` (a running hub refuses `hub_store_locked`), requires the store hub-bound
(`hub_unbound` if unbound, `hub_mismatch` if bound to another node), validates the record through
`Workspace::set_mesh` (the mesh crate's broker/pin policy: at most two pins; https needs a pin;
plaintext only for loopback/private with no pin), persists `workspace.json` atomically and writes
one `workspace.mesh` audit row in `events.jsonl`. Refusals are closed codes:
`hub_store_locked`, `hub_store_invalid`, `hub_unbound`, `hub_mismatch`, `invalid_mesh_broker`,
`invalid_mesh_pin`, `too_many_mesh_pins`, `workspace_persist_failed`. **No root anchor, subkey chain
or epoch check is required** for this admin write; the hub still needs valid custody to boot.

Never hand-edit `workspace.json`. The entry admin API (`GET`/`POST`/`DELETE /workspace/mesh`,
entry-asserted admin) still exists for page/assertion clients, but the offline one-shot is the
supported stopped-hub operator path. For a pin rotation run with two pins while both are trusted
(`--pin "$OLD" --pin "$NEW"`), then repeat with the new pin alone after nodes carry the rotation;
`--clear-mesh` removes the record (idempotent when already absent). Because the record write
changes `workspace.json` after the import report, `hub-acceptance.sh` B2 accepts exactly the
verified post-import mesh delta (the pre-mesh bytes still hash to the import manifest) and C1
stays strict. The subsequent `hub-state.py` kit in §3 captures the record; to undo, clear/re-set
with the hub stopped or restore the pre-write kit.

## 3. Verify the copy and the report pair

```bash
SNAP_INV=$(ls -t "$EV"/inventory-2.0.50-*.json | head -1)
IMPORT=$(ls -t "$EV"/migrate-import-2.0.50-*.json | head -1)
python3 "$REPO/scripts/deploy/migrate-control-state.py" compare --before "$SNAP_INV" --after "$IMPORT"
```

`compare` must exit 0 (`compare OK`); it ignores only the documented volatile fields and the
`hub` addition. Any `DIFF` is a **STOP**.

**Before starting the hub**, take the verified state kit for rollback and hub-move
(`scripts/deploy/hub-state.py`; service still stopped):

```bash
HUBKIT=/var/backups/summrise-hub-$TS
sudo python3 scripts/deploy/hub-state.py backup --hub-data /var/lib/summrise-hub --kit "$HUBKIT" \
  --out "$EV/hub-state-backup-$TS.json"      # BACKUP_OK; 0700 kit / 0600 files, manifest.json
sudo python3 scripts/deploy/hub-state.py verify --kit "$HUBKIT"   # VERIFY_OK
```

The kit holds `control/`, `role.json`, `secrets/` (epoch seed/cert, root anchor, operator token),
`identity.key`, `entry-sessions.json`, `events.jsonl`, `state.json`, `mesh/broker.key` and
`workspace/`; `control/refresh.json` is included when a browser has signed in (hash-only rows,
0600), while `control/control.lock` and the transient `control/login.code` are excluded; `import/`
and `evidence/` are excluded. It refuses a held `control.lock`, a root seed
under hub data, unknown files under `control/` or `secrets/`, and a stale (>7-day) certificate unless
`--allow-stale-cert`. Treat the kit as secret custody material (0700/0600, outside the repo/mirror);
`restore` is dry-run unless `--apply`, archives existing state to a sibling
`<hub-data>.pre-restore-<TS>/`, and never touches nginx/mirror/pointer.

On `vm2` check the destination (B2): every file in the import report's after-manifest is present with
matching sha256/bytes — on 9VH **5 state files** (`workspace.json`, `tokens.json`, `devices.json`,
`codes.json`, `connections.json`; absent `join-codes.json`/`peer-revocations.json` are not created),
no extra files; dir `0700`, files `0600`, owner `summrise`; `workspace.json` has `hub` set by
designate and either its source `mesh` unchanged or the verified post-import mesh record written
in §2b (B2 re-derives the pre-mesh bytes by removing `mesh` and requires them to hash/count to the
import manifest; any other `workspace.json` change fails); no `sessions.json`, no seeds, no
`operator.token` in `control/`; custody files in `secrets/` are 0600 and the epoch seed is not a
root seed. `hub-acceptance.sh` re-checks all of this (B1/B2/B6/B8/C1) with the two reports:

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
