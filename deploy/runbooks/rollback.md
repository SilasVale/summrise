# Rollback: console kit, Drill A/B, and later 2.1.x releases

Design reference: taskbook §8. This runbook records the repo-tooling path (`backup-console-host.ps1`,
`restore-console-host.ps1`, `verify-rollback-kit.py`, `hub-nginx-switch.sh`) and the drill order.
Nothing here runs automatically.

> **First-release rollback uses the 9VH kit, not the repo (C5e):** C5e deleted the console crate,
> routes, assets and deploy scripts; the final 2.1.0 release is the console-free **8-role/22-asset**
> set (helper revision-9, Linux `hub`/`broker`/`relay` from `linux-artifacts`). The 2.0.50 console is
> restored only from the pre-cutover 9VH kit plus the retained `SummriseSetup-2.0.50-canary.exe` and
> the retained v2.0.50 mirror **16/16** — never rebuilt or re-staged from the tree. The hub's own
> rollback is the `hub-state.py` kit (E6) and `deploy-hub.sh --rollback --previous`; after the
> pointer CAS (2.1.0) the product is forward-only (2.1.1).

## 1. Decision tree (short)

| Situation | Action |
|---|---|
| Before the pointer CAS (pointer still 2.0.50) | First-release rollback: switch origin back to the 2.0.50 console (`hub-nginx-switch.sh --to console`), restore the kit + holder seed (`restore-console-host.ps1`). Devices already upgraded are reinstalled from the retained `SummriseSetup-2.0.50-canary.exe`. No pointer change. |
| After the pointer CAS (pointer = 2.1.0) | The pointer is **forward-only** (`OlderThanInstalled`; never hand-edit/delete/re-tag). The delivery "rollback" is fix-forward **2.1.1**. An emergency 2.0.50 console may be restored for operator access only; devices need a manual 2.0.50 Setup reinstall and report `OlderThanInstalled` until the fix-forward lands. Record which case applies. |
| Any red acceptance stop condition (§11), migration diff, exposure failure, missing audit continuity, drill failure | STOP before pointer advance; roll back / fix; do not publish. |

Never: run the old console and the hub against the same workspace at the same time; hand-edit
`release-canary.json`; copy a seed into a rollback kit; restore over a running console; delete the
v2.0.50 mirror before the rollback window closes; edit `cloudflared`/DNS during the cutover.

## 2. The rollback kit (Phase 1, 9VH; seed-free)

The kit lives at `C:\SummriseRollback\2.0.50-<TS>\` (outside `C:\SummriseConsole`):

- `console\` — the **live** console binary (`bf55e3a4…`, not the mirror asset), `run-console.cmd`,
  `operator.token`, the **present state files at the root** (real 9VH layout: `run-console.cmd --data
  %DIR%` where `set DIR=C:\SummriseConsole`; there is no `data\` dir), `.bak-*`; **never** a seed
  (`grant.seed`/`*.seed`),
- `snapshot\data\` — **state-only** snapshot of the `--data` root: all present allowlist state files
  (`workspace.json`, `tokens.json`, `devices.json`, `codes.json`, and `join-codes.json`/
  `connections.json`/`peer-revocations.json` when present) plus `sessions.json`, `operator.token`,
  `console-token.json`, `audit.db*`; **no** `page/`, exe, `.bak*`, installer or seed. Absent
  `join-codes.json`/`peer-revocations.json` is normal on 9VH (5/7 state files present; absent means
  empty/0). Treat as secret (token hashes/device keys),
- `audit\audit-export.jsonl` — console audit export (non-empty; needed for B9/F3),
- `audit\audit-export.meta.json` — export route, `[from,to)` epoch-ms bounds, bytes, sha256, lines,
  response headers (`x-audit-range`/`x-audit-since`/`x-audit-bounded`) and ACL facts; no secrets,
- `console.sha256` — `<sha256>  console/<path>` over `console\`; `snapshot.sha256` —
  `<sha256>  snapshot/data/<path>` over `snapshot\data\`; `backup.json` — receipt (mode, data_dir,
  hashes of both manifests, parsed flags, excluded seed **names**, state files present/absent, audit
  route/bounds/sha/lines, ACL command/verification; no secrets),
- optional `console-console.log` outside `console\` (not in the manifest).

**ACL:** the script hardens each kit dir to owner-only (`icacls.exe "<kit>" /inheritance:r /grant:r
"SYSTEM:(OI)(CI)F" "BUILTIN\Administrators:(OI)(CI)F"`), verifies every kit path recursively, and
records the command + `icacls` output + checked-path count in `backup.json` (`acl_secured=true`).
`-VerifyOnly` re-checks the live ACL. **Operator, before the window:** tighten the parent
`C:\SummriseRollback` (survey 2026-12-16: inherited Users read + Authenticated Users modify):
`icacls C:\SummriseRollback /inheritance:r /grant:r "SYSTEM:(OI)(CI)F" "BUILTIN\Administrators:(OI)(CI)F"`
(keep the account that runs the backup; MCP tests ran as SYSTEM), then verify. Also stage the new
`backup-console-host.ps1`, `restore-console-host.ps1` and `console-retire.ps1` together (restore/retire
invoke `backup-console-host.ps1 -VerifyOnly` beside them) — restore is fixed for `%DIR%`.

`-StateOnly` writes only `snapshot\data\`, `snapshot.sha256`, `audit\` and `backup.json`
(`mode=state-only`): the migration snapshot without the 2.67 GB console tree. It is **not** a
restorable kit — `restore-console-host.ps1` refuses it; use a full kit (default) for D0/Drill A.

`verify-rollback-kit.py --kit DIR --expected-console-sha HEX --require-audit` checks mode/layout,
exe hash (or the receipt-recorded live sha for a state-only kit), console + snapshot manifests,
cmd flags **expanded from the real `set DIR`/`%DIR%` lines**, seed-free scan (including the seed basename named by `run-console.cmd`), operator-token
presence/size only, state-only snapshot allowlist + JSON decode + legacy workspace defaults (absent
`grant_epoch` = 1), audit export + route/bounds/meta, receipt ACL fields and receipt consistency.
The PowerShell scripts never print token/seed contents. (The Python verifier runs on vm2 and cannot
read Windows ACLs: it checks the receipt's `acl_secured` + allowed SIDs; native `-VerifyOnly` checks
the live ACL on 9VH.)

### 2.1 Export audit (console RUNNING), then stop, then copy the quiesced tree

Audit export is non-disruptive and runs while the console is live. The state snapshot is **not**:
`tokens.json` drifts (`last_used_ms`) while the console runs, so stop the console and confirm
quiescence (no `summrise-console` process, no `:7736` listener) before the full backup / `-StateOnly`
snapshot; both refuse while it is live. The default export route is bounded:
`GET /audit/export?from=0&to=4102444800000` (`[from,to)` epoch ms; the console rejects bare
`/audit/export` with HTTP 400 `invalid_range`). Rehearsal 2026-12-15: 27,518 rows / 9,370,928 B
(sha256 `295C255C…`), `x-audit-range: from=0; to=4102444800000`, `x-audit-since: 1794349750039`, not
bounded. If the range hits the 50,000-line `DAY_SCAN_LIMIT`, the console answers HTTP 413
`range_too_large`: export consecutive narrower ranges (`-AuditFromMs`/`-AuditToMs`, e.g. `0..mid`,
`mid..4102444800000`) and concatenate chronologically; record each range.

```powershell
$K = "C:\SummriseRollback\2.0.50-$(Get-Date -Format yyyyMMddTHHmmZ)"
# 0. read-only preflight (no files written, no request sent): default DryRun must PASS on the real
#    run-console.cmd (%DIR% is expanded from `set DIR=C:\SummriseConsole`); -DataDir is optional
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\deploy\backup-console-host.ps1 -DryRun -KitDir $K
#    expect: `run-console.cmd: data=C:\SummriseConsole ... seed=--grant-key-file -> grant.seed`;
#    `data root=C:\SummriseConsole`; state plan 10 files; audit route
#    `GET http://127.0.0.1:7736/audit/export?from=0&to=4102444800000`; ACL plan (with a WARN if the
#    parent C:\SummriseRollback is still loose); console-quiesced=NO: summrise-console process running
# 1. audit export while the console is still running (operator token stays in memory; never printed)
#    default route: /audit/export?from=0&to=4102444800000; writes audit\audit-export.jsonl + meta
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\deploy\backup-console-host.ps1 -KitDir $K -ExportAuditOnly
# 2. stop the console and confirm quiescence (record UTC time); a state snapshot MUST be quiesced
schtasks /end /tn SummriseConsole
Start-Sleep -Seconds 3
Get-Process summrise-console -ErrorAction SilentlyContinue
Get-NetTCPConnection -State Listen -LocalPort 7736 -ErrorAction SilentlyContinue   # must be empty
# 3. full backup (refuses while the console is running; copies the console tree + state-only snapshot;
#    hardens the kit dir ACL; uses the pre-exported audit + meta; verifies the kit). For a migration
#    snapshot only, add -StateOnly.
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\deploy\backup-console-host.ps1 -KitDir $K
```

Options: `-DryRun` prints the plan without writing/network; `-VerifyOnly` re-verifies an existing
full or state-only kit; `-StateOnly` writes a state-only snapshot kit (no `console\`; cannot combine
with `-ExportAuditOnly`); `-DataDir <path>` overrides the data root parsed from `run-console.cmd
--data` (must equal or be under `-ConsoleDir`; default on 9VH is `C:\SummriseConsole` itself; with
the `%DIR%` expansion it is only needed for a deliberate override);
`-AuditFromMs` / `-AuditToMs` set the export bounds (default `0..4102444800000`), `-AuditExportRoute`
overrides the route but must carry `from=` and `to=` (bare route is refused early);
`-AuditExportFile <pre-exported file>` copies an audit export made another way;
`-SkipAuditExport` records the gap (would fail `--require-audit` and is **not** acceptable for the
drill/acceptance). Do not put the kit or snapshot inside `C:\SummriseConsole`. Seed files found in the
console tree (`grant.seed`, `grant.key`, `*.seed`, …) are excluded and recorded by name only; the
holder keeps the seed (`C:\SummriseConsole\grant.seed` on 9VH) or its sealed backup.

Copy `snapshot\data` to `vm2` `/var/lib/summrise-hub/import/console-2.0.50-<TS>/` (`summrise` owner,
`0700`; treat as secret) — see §2.2 for the no-SSH/no-Python transfer — and run the migration per
`control-store-migration.md`. Copy `audit\audit-export.jsonl` to evidence (B9) and keep the kit on 9VH
until the rollback window closes.

### 2.2 Snapshot transfer 9VH → vm2 (no SSH, no Python on 9VH)

9VH has no SSH server (`100.74.250.98:22` refused from vm2) and no Python, and `C:\SummriseRollback`
is not shared. Push the kit's `snapshot.sha256`, `backup.json` and `snapshot\data\*` with PowerShell
`Invoke-WebRequest -Method Put` into the one-shot, tailnet-only `scripts/deploy/snapshot-receiver.py`
on vm2. The receiver refuses wildcards, requires `X-Upload-Token` from a 0600 token file, accepts
only the snapshot allowlist (state files + sessions/operator.token/console-token/audit.db* +
snapshot.sha256/backup.json), writes atomically 0600 with 128 MiB/file and 256 MiB total caps, and
stops on `POST /done`; token/session values are never printed. `snapshot\data` is secret; keep the
destination 0700.

```bash
# vm2 (zss): fresh 0700 staging dir (zss-writable; NOT the live path) + 0600 ephemeral token
TS=$(date -u +%Y%m%dT%H%MZ); T=/mnt/build/m6-prep/transfer-$TS; install -d -m 0700 /mnt/build/m6-prep
install -d -m 0700 "$T"; (umask 077; openssl rand -hex 16 > "$T.token"); chmod 600 "$T.token"
python3 scripts/deploy/snapshot-receiver.py --dest "$T" --token-file "$T.token" --max-seconds 900 &
RPID=$!; sleep 1; ss -ltn | grep 39444   # must be 100.85.163.159:39444 only, never 0.0.0.0
```

```powershell
# 9VH (PowerShell 5.1): PUT the exact allowlist, then POST /done; token read into a variable only
$K = "C:\SummriseRollback\2.0.50-<TS>"; $tok = '<ephemeral token>'; $base = 'http://100.85.163.159:39444'
$h = @{ 'X-Upload-Token' = $tok }
$files = @('snapshot.sha256', 'backup.json') + @(Get-ChildItem "$K\snapshot\data" -File | ForEach-Object { 'snapshot/data/' + $_.Name })
foreach ($rel in $files) { Invoke-WebRequest -UseBasicParsing -Method Put -Uri "$base/$rel" -Headers $h -InFile (Join-Path $K ($rel -replace '/', '\')) -TimeoutSec 120 | Out-Null }
Invoke-WebRequest -UseBasicParsing -Method Post -Uri "$base/done" -Headers $h -TimeoutSec 30 | Out-Null
```

```bash
# vm2: receiver stops itself; verify the manifest in staging
wait $RPID || true; ss -ltn | grep 39444 || echo UPLOAD_RECEIVER_STOPPED
(cd "$T" && sha256sum -c snapshot.sha256)   # all snapshot/data files OK
# operator/root: copy staging snapshot into the import dir (0700, summrise; files 0600)
install -d -m 0700 -o summrise -g summrise /var/lib/summrise-hub/import/console-2.0.50-$TS
cp -a "$T/snapshot/data/." /var/lib/summrise-hub/import/console-2.0.50-$TS/
chown -R summrise:summrise /var/lib/summrise-hub/import/console-2.0.50-$TS; chmod 0600 /var/lib/summrise-hub/import/console-2.0.50-$TS/*
# remove the staging copy/token after the verified copy (or keep 0700 until closeout)
python3 scripts/deploy/migrate-control-state.py inventory --source /var/lib/summrise-hub/import/console-2.0.50-$TS --report "$T/inventory-2.0.50-$TS.json"
```

`backup.json` is transferred for the record/receipt; the migration source is the copied
`/var/lib/summrise-hub/import/console-2.0.50-$TS` (the state-only snapshot). Verify hashes against
`snapshot\data` on 9VH (the kit stays there), and remove or lock down the staging copy + token after
the transfer. If the transfer is interrupted, re-run the receiver on a new port/dir and re-push
(atomic writes; no partial file is visible under the final name). The 9VH-side kit check remains
native `backup-console-host.ps1 -VerifyOnly -KitDir $K`.

Verification (F3): 9VH has **no Python** (survey), so either use the native
`backup-console-host.ps1 -VerifyOnly -KitDir $K` on 9VH or copy the kit to a restricted 0600 area on
`vm2` and run `verify-rollback-kit.py --kit <copy> --expected-console-sha bf55e3a4… --require-audit
--out verify-kit.json` there (remove the copy afterwards). `--require-audit` is the acceptance gate;
without it an absent audit export is a warning. `-VerifyOnly` on 9VH also re-checks the live kit ACL
and the audit meta/route; the vm2 verifier checks the receipt's ACL facts and the meta. Do this
before relying on the kit.

## 3. D0 — backup-restore drill (Phase 1, before cutover)

Restore the kit over a stopped console, with the seed sourced from the holder, then re-seal/remove the
seed and stop the task again. The existing tree is archived, not deleted:

```powershell
$K = "C:\SummriseRollback\2.0.50-<TS>"
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\deploy\restore-console-host.ps1 -KitDir $K -SeedSource <holder-seed-copy> -DryRun
# ^ prints `DRY-RUN run-console.cmd: data=C:\SummriseConsole seed=--grant-key-file->C:\SummriseConsole\grant.seed`
#   (expanded, no literal %DIR%) and the archive target; then the read-only pre-checks:
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\deploy\restore-console-host.ps1 -KitDir $K -SeedSource <holder-seed-copy> -VerifyOnly
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\deploy\restore-console-host.ps1 -KitDir $K -SeedSource <holder-seed-copy> -Force -Start
# verify: /health 2.0.50, page meta 2.0.50, existing token call 200 -> record
schtasks /end /tn SummriseConsole
# remove the injected seed and re-seal it with the holder; scan the live tree for seed names
```

`restore-console-host.ps1` refuses while a `summrise-console` process or `:7736` listener exists,
refuses a seed source inside the kit, verifies the kit via `backup-console-host.ps1 -VerifyOnly`,
archives a non-empty target as `C:\SummriseConsole.pre-restore-<TS>`, copies the kit, injects the seed
to the path named by `run-console.cmd`, and restricts the seed ACL (warning if `icacls` cannot be
confirmed). It expands `%VAR%` from the kit's own `run-console.cmd` `set` lines, so the real
`set DIR=C:\SummriseConsole` + `--data %DIR%` + `%DIR%\grant.seed` resolves to
`C:\SummriseConsole\grant.seed` and `--data` equal to `-ConsoleDir` is accepted; an unknown `%VAR%`
fails clearly instead of writing to a literal `%VAR%` path. It never touches the Electron/device
install. Record stop→restore→start timings.

Before D0: stage the **round-4** `backup-console-host.ps1` + `restore-console-host.ps1` beside each
other, and run `restore-console-host.ps1 -KitDir $K -SeedSource <holder-seed-copy> -VerifyOnly` against
the full kit (reads the kit cmd, expands `%DIR%`, checks seed/data paths and the live ACL; writes
nothing). `-VerifyOnly` on a state-only kit is refused (not restorable). The full kit must be built by
the same round (it contains `audit\audit-export.meta.json`, `snapshot.sha256`, `console.sha256`, and
`acl_secured=true`); a legacy round-3 kit fails verification with a re-run instruction.

## 3.1 Hub binary and unit rollback (`deploy-hub.sh`, vm2)

The hub unit carries the release facts behind `/health.version`: `install-hub.sh` renders
`packaging/linux/summrise-hub.service` with `--release-version <v> --release-sha <hub sha>
--release-channel <channel>`; a first install or re-provision must leave no `__RELEASE_*__`
placeholders. `deploy-hub.sh` updates the installed unit in place on deploy, backs up both binary
(`summrise-device.bak-<prev>`) and unit (`<unit>.bak-<prev>`), records `previous.channel` /
`previous.unit_backup` in `.deploy-state.json`, runs `daemon-reload` + restart and checks health.

- **Rollback**: `sudo scripts/deploy/deploy-hub.sh --rollback --previous --unit-dir /etc/systemd/system`
  (or `--rollback --to <binary backup> --version <prev> [--channel canary|stable]`) restores the
  target binary and unit, reloads/restarts and verifies health. The target unit is the matching
  recorded/versioned unit backup; if none exists, the script derives the target release flags from
  the installed unit (preserving install paths, user/group, port and root-key flags) and refuses an
  old unit backup whose recorded release facts disagree with the rollback target. The replaced
  current binary/unit are kept as `.rollback-<cur-version>`.
- **Auto-rollback**: a failed deploy health poll or restart restores both binary and unit before
  re-health-checking. `--no-auto-rollback` leaves both candidate binary and unit installed and prints
  the exact `install_atomic`/`daemon-reload`/`restart` recovery commands.
- **check-only**: fails when the installed unit is missing, lacks valid release flags, or its
  `--release-version`/`--release-sha` disagree with health / the installed binary sha.
- If the installed unit predates the template/placeholders (or is an unrendered template), re-run
  `install-hub.sh` with the same binary sha to render it before deploying/rolling back.
- Evidence: deploy/rollback JSON includes the binary and unit backup paths and release facts; keep
  redacted `systemctl cat`/`show -p ExecStart`. After rollback, `hub-acceptance.sh` A11 unit-scan
  must pass with `--expected-release-sha` (default: installed hub binary sha) and
  `--expected-release-channel`. This path does not touch the 9VH rollback kit, mirror, pointer or
  nginx.

## 3.2 Hub state backup/restore (`hub-state.py`, vm2)

The hub's state is `/var/lib/summrise-hub`: `control/` (the workspace and control store), `role.json`,
`secrets/` (epoch subkey seed + root-signed certificate, public root anchor, operator token),
`identity.key` (the hub node identity that `workspace.hub` names), `entry-sessions.json` (the browser
refresh store), `events.jsonl`, `state.json`, `workspace/` (files root) and `mesh/broker.key`.
`scripts/deploy/hub-state.py` handles it; it never edits nginx, the mirror, the pointer, units or
release files.

```bash
# backup (hub stopped; refuses while control.lock is held, any root seed under hub data, or an
# unknown file under control/ or secrets/). 0700 kit / 0600 files + manifest.json:
sudo python3 scripts/deploy/hub-state.py backup --hub-data /var/lib/summrise-hub \
  --kit /var/backups/summrise-hub-$TS --out /var/lib/summrise-hub/evidence/hub-state-backup-$TS.json
sudo python3 scripts/deploy/hub-state.py verify --kit /var/backups/summrise-hub-$TS   # VERIFY_OK
# restore (dry-run by default; --apply writes; --force archives existing managed state to a sibling
# <hub-data>.pre-restore-<TS>/ and replaces it; --owner summrise when run as root):
sudo python3 scripts/deploy/hub-state.py restore --kit /var/backups/summrise-hub-$TS \
  --hub-data /var/lib/summrise-hub --apply --force --owner summrise
```

The kit is secret (custody seeds, operator token, refresh hashes, node identity): keep it 0700/0600
outside the repo and the mirror. It is the hub-side rollback/hub-move source: take one after
migration/designate and before the hub starts (Phase E.6), again after acceptance, and again on the
same day as any later 2.1.x binary deploy. `import/` and `evidence/` are excluded (the console kit is
the separate 9VH object). A certificate older than 7 days is refused unless `--allow-stale-cert`
(recorded as a warning); renew before restoring an old kit, or the restored hub will refuse boot.

**Workspace mesh record (B-7).** The kit carries `control/workspace.json` including the workspace
`mesh` record written with `hub-ceremony.sh --set-mesh` (hub stopped). Restoring a pre-write kit
reverts the record with the rest of the control store. To revert only the mesh write, stop the hub
and run `hub-ceremony.sh --clear-mesh` or re-run `--set-mesh --broker <old-origin> --pin <old-pin>`
(both are audited `workspace.mesh` admin rows and leave `grant_epoch`/custody untouched; the device
refuses `hub_store_locked` if the hub is still running). Never hand-edit `workspace.json`; a mesh
set/clear does not move the epoch and is independent of the epoch rollback boundary below.

**Epoch rollback boundary (M4a).** Restoring the `hub-state.py` kit restores `control/`, `role.json`
and the epoch-N seed/certificate. That is safe only while no node has confirmed epoch N+1 (the node
pin floor and `workspace-pin.json` then refuse epoch-N facts): before any confirmation, stop the hub,
restore the kit, and restart; after a node confirmed N+1 there is no downgrade — restore N+1 state or
fix forward. Never delete/hand-edit a pin file; `--control-bump-epoch` cannot be undone by code.

## 4. Drill A — origin/console rollback and re-cutover (Phase G, before devices are upgraded)

Run while devices are still 2.0.50; do not advance the pointer.

1. **Stop the hub; switch origin back to the console** (vm2):
   ```bash
   sudo systemctl stop summrise-hub && sudo systemctl disable summrise-hub
   # optional if fully reverting: sudo systemctl stop summrise-broker summrise-relay
   sudo scripts/deploy/hub-nginx-switch.sh --to console --check
   sudo scripts/deploy/hub-nginx-switch.sh --to console --backup-dir /var/backups/summrise-drill-a
   sudo nginx -t && sudo systemctl reload nginx     # reload only; do not restart DSH/cloudflared
   ```
   `hub-nginx-switch.sh` edits only the unique active `proxy_pass` line, keeps an exact backup, runs
   `nginx -t`, reloads, and (without `--probe-origin`) does not probe; verify the console next.
2. **Restore the console on 9VH** (console stopped since Phase E; holder seed available):
   ```powershell
   powershell -NoProfile -ExecutionPolicy Bypass -File scripts\deploy\restore-console-host.ps1 -KitDir C:\SummriseRollback\2.0.50-<TS> -SeedSource <holder-seed-copy> -Force -Start
   ```
   Verify `http://127.0.0.1:7736/health` = 2.0.50, page meta 2.0.50, `https://console.saisi.online/health`
   = 2.0.50, an existing token call → 200, `/installer` → 200, the old console sees the fleet.
   Record timings/commands/output.
3. **Re-cutover to the hub**:
   - stop `SummriseConsole`; remove the injected seed and re-seal it with the holder; scan the live
     tree to confirm no seed/`summrise-console` is running;
   - rebuild the hub control store **fresh** (move the drill copy aside; re-run inventory → import →
     designate → compare from the frozen snapshot, then B-7 `hub-ceremony.sh --set-mesh` while the
     hub is still stopped so C1 holds) — or, when the pre-drill `hub-state.py` kit was
     taken and no node confirmed a newer epoch, restore it with `restore --apply --force`
     (dry-run first; it archives the replaced state to a sibling dir, refuses a held `control.lock`,
     and leaves the 9VH/console origin rollback untouched) — never copy over a live store;
   - `sudo systemctl enable --now summrise-hub`; `ss -ltnp` shows 7736/7737 only on 127.0.0.1;
   - `sudo scripts/deploy/hub-nginx-switch.sh --to hub --backup-dir /var/backups/summrise-drill-a`;
   - verify origin `/health` = 2.1.0 hub, page meta 2.1.0, token call 200, loopback wrong Host → 421.
4. Any failure → STOP; fix and repeat before upgrading devices or publishing. No pointer advance until
   Drill A is green and recorded (`rollback-drill-A.md`).

## 5. Drill B — device/Electron rollback (Phase H, 9VH)

With the pointer still 2.0.50: on 9VH install 2.1.0 Setup (canary) → verify the 2.1.0 device/shell/
Electron service coherent → reinstall `SummriseSetup-2.0.50-canary.exe` from the retained v2.0.50
mirror → verify 2.0.50 device/shell/service (Rust shell; no 2.1.0 residue; Run/task coherent) →
reinstall 2.1.0 Setup → re-verify. Record timing and residue checks (`rollback-drill-B.md`, D2/D8).
No Electron switch during the drill; do not advance the pointer.

## 6. First-release rollback after cutover (before pointer CAS)

Same as Drill A steps 1–2, but record it as a real rollback: stop/disable the hub, switch origin to
console, restore console+seed, verify 2.0.50; reinstall upgraded devices from the 2.0.50 Setup; keep
the pointer at 2.0.50; record the reason and evidence. To return to the hub, follow the fresh cutover
sequence (Phase E/F) and re-run the exposure audit + acceptance.

## 7. Later 2.1.x releases

- The pointer is forward-only: do not restore a lower pointer, re-tag, delete a release or hand-edit
  `release-canary.json`. A bad delivery is fixed forward (2.1.1) after the trigger is recorded.
- Emergency operator access: the 2.0.50 console can be restored from the kit + holder seed for operator
  access only (stop the hub first; switch nginx to console; keep the pointer at 2.1.x). Devices on
  2.1.0 keep working locally; a manual 2.0.50 Setup reinstall is a deliberate break-glass step and
  reports `OlderThanInstalled` while the pointer is newer.
- The newer release's own rollback kit must be built/tested the same way (same scripts; new expected
  sha/version); an older kit is not a rollback for a newer state without a recorded plan.
- Hub binary/unit rollout on a later release uses the same `deploy-hub.sh` path with the new
  `--version`, candidate `--sha256`, `--channel` and (if signed) `--sidecar`/`--release-public-key`;
  the unit release facts move with the binary and rollback restores both (§3.1). Take a
  `hub-state.py` kit before the rollout (§3.2) — a newer state may not be readable by the old binary
  or a restored older store may not be valid after an epoch bump; restore the matching kit or fix
  forward.
- Deploy mirror/pointer check after any rollback/redeploy: `mirror-pointer.py --version <current>
  --origin https://console.saisi.online` must stay `MIRROR_POINTER_OK`; never hand-edit the pointer.
  After the rollback window closes and the old release directory is pruned, verify with
  `--previous-version ""`.

## 8. Retention and cleanup

Record owner and dates: rollback window recommended 30 days, minimum 7 days after soak (D20); the
v2.0.50 mirror (16 assets) and `SummriseSetup-2.0.50-canary.exe` stay until the window closes. After
the window: destroy/archive per holder/retention policy and record; only then prune `console|shell`
from the nginx snippet regex and remove v2.0.50/v2.0.49 dirs (Phase K). The old console live tree is
retired only after S6 PASS (`console-retire.ps1 -ConfirmRetire`; archives to
`C:\SummriseRollback\retired-<TS>` and writes `retire.json`).

## 9. Evidence checklist

- `backup-console-host.ps1 -ExportAuditOnly` + full backup output, `backup.json`, `console.sha256`,
  `snapshot.sha256`, `verify-kit.json` (F3; or `-VerifyOnly` output on 9VH);
- D0 restore log and re-seal/scan confirmation;
- Drill A: nginx switch backups/`nginx -t`/reload, timings, origin health/page/token before and after,
  re-cutover commands, `rollback-drill-A.md` (F1);
- Drill B: install/rollback timings, service/process/version checks, `rollback-drill-B.md` (F2);
- Hub-state: pre-cutover kit + `verify` evidence (`hub-state-backup-*.json`), restore dry-run/apply
  evidence for Drill A if used; hub-state-kit location/retention recorded;
- F4: corrections folded into taskbook §8 / `RELEASE.md` record.
