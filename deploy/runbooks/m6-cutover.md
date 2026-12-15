# M6 cutover — executable Phase A–L checklist (repo-tooling deltas)

Design reference: `/mnt/build/lanes24/final-deploy-taskbook.md` §6 (Phases A–L) and §7 (acceptance).
This runbook is the **executable checklist** with the repo tooling and the deltas recorded by the
deploy-tooling lane; where it differs from the taskbook's example command, follow this file and record
the delta in `RELEASE.md`/the lane report. Every host change is an operator action; nothing here is
run by CI or a merge. Detailed procedures live in the sibling runbooks:
`control-store-migration.md`, `candidate-release.md`, `rollback.md`, `exposure-audit.md`,
`acceptance.md`, `hub-move.md`.

Conventions: `$TS` = one UTC timestamp for the window; `$REPO=/home/zss/summrise-product` on `vm2`;
`$EV=/var/lib/summrise-hub/evidence/$TS` (0700, owner `summrise`); `$N` = migrated workspace
`grant_epoch`; 9VH = `DESKTOP-9VH92BJ`; 84T = `DESKTOP-84T3LIN`; origin = `https://console.saisi.online`.
Record commands, outputs (redacted), timestamps and who for every step. No secret in argv/stdout/logs.

## Deltas from the taskbook examples (read first)

1. **Migration** is copy-based with `workspace.hub` unset, then a separate
   `summrise-device --designate-hub --data /var/lib/summrise-hub` (service stopped). `migrate-control-state.py
   import --designate-hub` does both in one command; `--hub-node-id` is fixture/recovery only (B-1).
2. **Custody paths**: `role.json` (at `/var/lib/summrise-hub/role.json`, 0600) uses `store_dir: "control"`,
   `subkey_key_file: "secrets/epoch-<N>.seed"`, `subkey_certificate_file: "secrets/epoch-<N>.cert.json"`,
   `operator.token` in `secrets/operator.token` — not the taskbook's example `control/subkey.*` (B-2).
3. **Acceptance `--token-file`** is an existing pre-cutover **device bearer token** (`srm_...`) for
   `POST /mcp/<id>` (B3) — never `secrets/operator.token` (the sign-in credential).
4. **Origin switch** uses `hub-nginx-switch.sh` (one active `proxy_pass` line only, exact backup,
   `nginx -t`, reload, optional probe, no auto-revert on probe mismatch), not hand `cp`/`sed`.
5. **9VH rollback kit** is two-step: `backup-console-host.ps1 -ExportAuditOnly` while the console is
   running (non-disruptive), then stop and **quiesce** the console (no process, no `:7736`; `tokens.json`
   drifts while running), then the full backup (refuses while running) or `-StateOnly` for a
   **state-only snapshot kit** (no `console\`, not restorable). The real 9VH data root is
   `C:\SummriseConsole` itself, not `...\data`: live `run-console.cmd` does `set DIR=C:\SummriseConsole`
   and passes `--data %DIR%` (also `%DIR%\grant.seed`, `%DIR%\operator.token`); both PS scripts expand
   `%VAR%` from the file's `set` lines (restore/D0 would misplace the seed otherwise; `-DataDir` is
   only an override). The
   snapshot copies only present allowlist state files (5/7 on 9VH: absent `join-codes.json`/
   `peer-revocations.json` mean empty/0) plus `sessions.json`/`operator.token`/`console-token.json`/
   `audit.db*`. 9VH has **no Python**: verify with `verify-rollback-kit.py --require-audit` on `vm2`
   over a restricted copy (or `backup-console-host.ps1 -VerifyOnly` natively). `restore-console-host.ps1`
   injects the holder seed (`C:\SummriseConsole\grant.seed`) and archives the old tree; it refuses a
   state-only kit. `console-retire.ps1` is Phase K.
   - **Audit export is bounded:** default `/audit/export?from=0&to=4102444800000` (`[from,to)` ms);
     bare `/audit/export` is HTTP 400 `invalid_range`; HTTP 413 `range_too_large` (50,000-line scan
     bound) → export consecutive narrower ranges and concatenate. The exact route/bounds/sha/lines/
     headers are recorded in `audit\audit-export.meta.json` and `backup.json`.
   - **Kit ACL:** the script hardens the kit dir (`icacls ... /inheritance:r /grant:r "SYSTEM:(OI)(CI)F"
     "BUILTIN\Administrators:(OI)(CI)F"`), verifies recursively, records `acl_secured`/`icacls` in the
     receipt. **Operator before window:** tighten the parent `C:\SummriseRollback` (survey: inherited
     Users/Authenticated Users) and verify.
   - **Snapshot transfer (no SSH/Python on 9VH):** push `snapshot.sha256`, `backup.json`, `snapshot\data\*`
     with `Invoke-WebRequest -Method Put` + `X-Upload-Token` to `scripts/deploy/snapshot-receiver.py`
     on vm2 (`100.85.163.159:39444`, one-shot tailnet-only); receiver stops on `POST /done`; vm2 runs
     `sha256sum -c snapshot.sha256`. See `rollback.md` §2.2/E3.
   - **Rehearsal evidence:** `C:\SummriseRollback\2.0.50-20261215T1850Z\audit\audit-export.jsonl`
     = 9,370,928 B, sha256 `295C255C0618F9838445E00318C53FF78157EE71AEB3509E59E636A41C0D1027`,
     27,518 lines (`/mnt/build/m6-prep/evidence/9vh-audit-export.md`); re-export at the window.
6. **Exposure/acceptance** are deployment-mode scripts (`exposure-audit.sh`, `hub-acceptance.sh`);
   `--fixture` output is test-only. They assert settled semantics and record the actual JSON/status
   for pending shapes (B-4); `/next`, `/auth` and other C5c/M3b-owned responses are recorded actual.
7. **Candidate gate**: `candidate-check.py` runs before the pointer CAS; the release lane owns the
   finalizer/verifier/asset map/pointer CAS (B-11). `candidate-check` after the pointer advances is
   expected to fail. It verifies canonical sidecar names (extension replaced for `.exe`/`.zip`/`.json`;
   Linux names append) and per-role signatures: Windows artifacts with the **launcher** public key,
   Linux artifacts plus the release document/inventory with the **release** public key
   (`--launcher-public-key`, `--release-public-key`, `--release-cmd`; see `candidate-release.md`).
   The D3 fallback shape is 6 roles / 18 assets (`launch,device,setup,hub,broker,relay`).
8. **No STUN in 2.1.0** (D8): `--mesh-stun`/`MESH_STUN` stay unset; record as a known limit (C5) — no
   reflector is installed or claimed.
9. **PowerShell scripts** are not executed on the dev/CI host; their `-DryRun`/`-VerifyOnly` runs happen
   on 9VH in Phase 1/Phase K and are recorded there.
10. **Docs/CI handoff**: live docs (`docs/OPERATIONS.md`, `RELEASE*`, `ENVIRONMENT.md`,
    `MAINTENANCE.md`, `docs/console-deploy.md`) and `.github/workflows/**` are owned by other lanes;
    this lane's handoff deltas are in the lane report, not edits there.
11. **Hub release facts**: the hub unit carries the existing `summrise-device` flags
    `--release-version <v> --release-sha <hub artifact sha> --release-channel <channel>`.
    `install-hub.sh` renders the `packaging/linux/summrise-hub.service` template placeholders;
    `deploy-hub.sh` updates the installed unit in place on deploy/rollback (backup
    `summrise-hub.service.bak-<prev>`), so `/health.version` is `2.1.0`, not the crate version.
    `hub-acceptance.sh --expected-release-sha` defaults to the installed
    `/opt/summrise-hub/summrise-device` sha and unit-scan asserts the ExecStart flags.

## Phase A — Preconditions (no host change)

- [ ] `main` has the final architecture and the M6 gate set green (taskbook A.1–A.4); the tree you
      deploy is that commit; record git HEAD/tag and candidate sha.
- [ ] Release lane asset map/`ROLES` consistent (8 roles/22 assets default; D3 fallback 6 roles/18
      assets = `launch,device,setup,hub,broker,relay` only with recorded Lead approval);
      `summrise-broker`/`summrise-relay` are in the signed release; no console/shell assets (B-11).
- [ ] `deploy/interfaces-pending.md` B-1…B-12 re-verified on the landed tree + Phase 0 survey; any
      material contradiction reported to Lead before continuing.
- [ ] Phase 0 survey completed (2026-12-16): live console exe `bf55e3a4…` (15,832,064 B); `run-console.cmd`
      `set DIR=C:\SummriseConsole` + flags `--data %DIR%`, `--grant-key-file %DIR%\grant.seed`; live
      nginx vhost upstream `http://100.74.250.98:7736`; cert expires 2027-02-02, **renewal scheduler
      ABSENT** (root/zss crontabs empty, no `/etc/cron.d` acme, no systemd timer; `Le_ReloadCmd` fails
      for zss) → operator must install renewal + reload before cutover/2027-01-02; state root
      `C:\SummriseConsole` with **5/7** allowlist files (`workspace.json`
      minimal → effective epoch 1; `tokens.json` 14 = 4 live/10 expired; `devices.json` 4; `codes.json`
      `[]` → **0 unspent codes, mint a fresh code for B5**; `connections.json` `[]`; `join-codes.json`/
      `peer-revocations.json` absent → 0/0); node `console.json` has no mesh/broker/pins; local port
      18090; **no Python and no SSH on 9VH**; `C:\SummriseRollback` ACL loose (operator tightens);
      vm2 Phase 1 backup includes `tls/key.pem` (root 0600 in 0700 dir) + fullchain; audit-export
      rehearsal 9,370,928 B/27,518 lines (see delta 5). Drift → STOP/reconcile.
- [ ] Deploy-tooling self-tests green on the dev host and recorded (not host evidence):
      `bash scripts/deploy/test-shell-tools.sh` → `SHELL_TOOLS_OK`;
      `python3 scripts/deploy/test-python-tools.py -v` → `OK`.
- [ ] Maintenance window booked (fleet management paused; local entries keep working); holder,
      witness, operator and rollback owner available; backups/keys arranged (O1–O6).
- [ ] Evidence dirs exist (`$EV` on vm2; `C:\SummriseRollback\2.0.50-$TS` on 9VH); mirror v2.0.50
      (16 assets) and `SummriseSetup-2.0.50-canary.exe` retained; rollback window owner/date recorded.
- [ ] 9VH pre-flight: `backup-console-host.ps1 -DryRun`; `restore-console-host.ps1 -DryRun -KitDir …`
      once a kit exists; confirm seed name from `run-console.cmd` and holder copy.

## Phase B — Candidate 2.1.0 build/sign (release lane; no pointer)

- [ ] Release lane builds/signs the candidate (taskbook Phase B); candidate dir + S4 evidence; pointer
      remains 2.0.50.
- [ ] Run `candidate-check.py` per `candidate-release.md` with the launcher + release public keys and
      pinned `--release-cmd`; save report; fix/re-run on FAIL; record pointer raw sha +
      `--previous-version 2.0.50`. Do not advance the pointer. (Signature rows SKIPPED via
      `--skip-signature-check` are offline review only, never acceptance evidence.)

## Phase C — Hub install and custody (vm2)

- [ ] `install-hub.sh --check-only` then `--dry-run` then apply (root), with the candidate Linux hub
      artifact, its sha256, `--version 2.1.0`, `--min-epoch $N`; add `--sidecar`/`--release-public-key`
      if landed (the Linux hub sidecar verifies with the **release** key). It refuses mirror-root
      overlap, differing existing binary/role; renders the hub unit from the packaging template with
      `--release-version 2.1.0 --release-sha <hub sha> --release-channel canary`; installs
      `/opt/summrise-hub/summrise-device`, unit, `/var/lib/summrise-hub/{control,secrets,mesh,import,evidence}`,
      `role.json` (0600), enables (does **not** start) `summrise-hub.service`.
- [ ] Custody ceremony (C5b-M4/M5 runbook; not invented here): epoch-`N` subkey
      `secrets/epoch-N.seed` + signed `secrets/epoch-N.cert.json` (0600, owner `summrise`); optional
      `N+1`; root seed stays with the holder — **never** on the hub. `role.json` `min_epoch` matches.
- [ ] Review `systemctl cat summrise-hub` / `show -p ExecStart`: it must include
      `--release-version 2.1.0 --release-sha <hub sha> --release-channel canary` and no
      `__RELEASE_*__` placeholders (no secret/root-seed/page-dir flags; no `--allow-public-bind`),
      modes/ownership, `nginx -t`; nothing listens on 7736/7737 yet.
- [ ] Evidence: install output, role/secret modes, redacted unit, `ss` before start, custody statement.

## Phase D — Mesh infrastructure (vm2; no origin impact)

- [ ] `install-mesh-infra.sh --check-only`/`--dry-run`/apply with broker+relay artifacts, sha256s,
      `--version 2.1.0`, defaults (`100.85.163.159:8443`, `:8444`, identity
      `/var/lib/summrise-hub/mesh/broker.key`), optional sidecars/`--pin-out`, `--expect-pin` if
      rotating. First run mints the identity once (never overwrites); prints the public pin; enables
      and starts broker/relay; never emits `--allow-public-bind`/STUN.
- [ ] Verify `ss -ltnp` tailnet-only for 8443/8444; `summrise-broker --print-pin --tls-identity …`
      equals the recorded pin; `curl -k https://100.85.163.159:8443/health` answers; units active+enabled.
- [ ] After the control store is up (Phase E), set the workspace `mesh` record to
      `{"broker":"https://100.85.163.159:8443","pins":["<pin>"]}` through the landed control admin path
      (no console `POST /workspace/mesh`; never hand-edit a live store) if the migrated record is absent/stale;
      verify via the control/directory read. Node `console.json` delivery + `SUMMRISE_MESH_RELAY` in Phase H/D.
- [ ] Record known limit: no STUN/reflector in 2.1.0; relayed-vs-direct call path in C3.

## Phase E — Cutover window (stop console, migrate, start hub, switch origin)

1. [ ] Announce the window; pause fleet management; note local entries keep working; record UTC start.
2. [ ] **9VH preflight (read-only):** `backup-console-host.ps1 -DryRun -KitDir $K` with the round-4
       script and no `-DataDir` must PASS: `data root=C:\SummriseConsole`, state plan 10 files
       (`workspace.json tokens.json devices.json codes.json connections.json sessions.json
       operator.token audit.db audit.db-shm audit.db-wal`), audit route
       `GET http://127.0.0.1:7736/audit/export?from=0&to=4102444800000`, ACL plan, quiesce `NO`.
       Operator has tightened `C:\SummriseRollback`; the round-4 `backup-console-host.ps1` and
       `restore-console-host.ps1` (+ `console-retire.ps1`) are staged together.
3. [ ] **9VH**: while console is running, export audit to the kit
       (`backup-console-host.ps1 -KitDir $K -ExportAuditOnly`; default bounded route; writes
       `audit\audit-export.jsonl` + `audit\audit-export.meta.json`; ~9.37 MB/27,518 lines at rehearsal);
       then stop it
       (`schtasks /end /tn SummriseConsole`), confirm no `summrise-console` process and no `:7736`
       listener (quiesce; `tokens.json` drifts until then); run the full backup
       (`backup-console-host.ps1 -KitDir $K`) — refuses while running; it copies the quiesced
       `console\`, state-only `snapshot\data\`, both manifests, audit + meta, and receipt; hardens/
       verifies the kit ACL; validates the kit with its own check.
       (For a migration snapshot without the console tree use `-StateOnly`; it is not restorable.)
       Record the stop time; transfer the snapshot with the tailnet receiver
       (`scripts/deploy/snapshot-receiver.py`; `rollback.md` §2.2) to `vm2`
       `/var/lib/summrise-hub/import/console-2.0.50-$TS/` (`summrise`, 0700; secret); vm2 runs
       `sha256sum -c snapshot.sha256`.
4. [ ] Verify the kit: `verify-rollback-kit.py --kit <kit> --expected-console-sha <live sha>
       --require-audit --out verify-kit.json` on `vm2` in a restricted copy, then remove (9VH has **no
       Python**; `backup-console-host.ps1 -VerifyOnly` is the native alternative and checks the live
       ACL + audit meta/route). Copy `audit-export.jsonl` to evidence.
5. [ ] **vm2**: `migrate-control-state.py inventory` → check counts vs survey → `import` with
       `--designate-hub --device-binary /opt/summrise-hub/summrise-device`,
       `--operator-token-dest /var/lib/summrise-hub/secrets/operator.token`, `--role-json
       /var/lib/summrise-hub/role.json` → `compare` OK. (Details: `control-store-migration.md`.)
       On any diff/refusal: STOP, do not start the hub.
6. [ ] Start hub: `sudo systemctl enable --now summrise-hub`; wait; loopback
       `curl -sS -H 'Host: console.saisi.online' http://127.0.0.1:7736/health` → 200
       `status=ok, version=2.1.0, role=hub, scope=hub` (the version comes from the unit's
       `--release-version` fact); `ss -ltnp` shows 7736/7737 on 127.0.0.1 only;
       wrong Host → 421; journal has no root-seed load. If it fails → recovery/rollback; do not switch
       origin.
7. [ ] Switch origin: `hub-nginx-switch.sh --to hub --check`; then apply with
       `--backup-dir /var/backups/summrise-2.0.50-$TS --probe-origin https://console.saisi.online
       --expect-version 2.1.0 --expect-role hub --expect-scope hub`; verify origin `/health` = 2.1.0
       hub, page meta 2.1.0, existing token call 200. Record `T_cutover`. On switch failure, restore
       the backup / `--to console` and stop (no pointer).
8. [ ] Record evidence: migration reports/compare, loopback health, `ss`, nginx switch evidence,
       origin checks, kit verification, audit export, timestamps.

## Phase F — Legacy session/route checks (read-only)

- [ ] `hub-token-proof.py` (existing device token; never printed) → 200 JSON-RPC; record target/device.
- [ ] Origin route matrix (inside `hub-acceptance.sh` A10): `/installer*`, `/ops/*`, `/peer/resolve`,
      `/devices/x/channel` retired (404/410); `/fleet` `/tokens` `/workspace` `/members` unauth 401;
      `/auth` typed error; `/next` redirect/typed refusal (record actual, C5c); `/session` hub scope.
- [ ] No `sessions.json`/`sessions.db*` under hub data; old console cookie does not authenticate;
      browser fresh sign-in works (manual, redacted).
- [ ] Run `exposure-audit.sh` in deployment mode (`exposure-audit.md`); fix failures before proceeding.
- [ ] Optional baseline `hub-acceptance.sh` run (37 rows) before devices/drills; pass
      `--expected-release-sha <hub sha> --expected-release-channel canary` (or let it default to the
      installed hub binary sha); A2 checks `/health.version`, A11 unit-scan checks the hub ExecStart
      release flags. Record FAILs (drills G/H may temporarily switch origin — re-run after re-cutover).

## Phase G — Drill A (origin/console rollback) and re-cutover (before devices upgrade)

- [ ] Execute `rollback.md` §4: hub stop/disable; `hub-nginx-switch.sh --to console`; restore console
      from the kit + holder seed (`restore-console-host.ps1 -Force -Start`); if the hub binary/unit
      changed, roll back through `deploy-hub.sh --rollback --previous` (it restores both binary and
      unit release facts); verify 2.0.50 origin
      health/page meta/token/`/installer`; record timings.
- [ ] Re-cutover: stop console; remove and re-seal the seed; fresh control-store import/designate/
      compare (or recorded pre-drill restore); start hub; `hub-nginx-switch.sh --to hub`; verify
      2.1.0 origin health/page/token; `T_cutover` final; write `rollback-drill-A.md` (F1).
- [ ] Drill A red → STOP; fix; repeat. No pointer advance before it is green.

## Phase H — Upgrade operator devices and Electron (canary first)

- [ ] Taskbook Phase H / D1–D8: 9VH first, then 84T; install 2.1.0 Setup; Electron main/fallback,
      local-first under hub outage, update state, no console; 84T `work.saisi.online` untouched; CPH
      left offline; Drill B (2.1.0 → 2.0.50 → 2.1.0); node mesh delivery (`console.json` broker/pins/
      relay; `/fleet` online).
- [ ] Evidence: `install-9vh.txt`, `install-84t.txt`, `update-*.txt`, `electron-9vh.md`,
      `local-scope.txt`, `no-console-all.txt`, `84t.txt`, `cph.txt`, `rollback-device.txt` (D rows,
      `acceptance.md`).

## Phase I — Acceptance (deployment mode; before publishing)

- [ ] Re-run `exposure-audit.sh` and `hub-acceptance.sh` in deployment mode after re-cutover/devices;
      all rows PASS (37 acceptance + exposure rows), evidence `mode: deployment`.
- [ ] Manual rows in `acceptance.md`: B4 audit pair (one auth+audit pair at target, one ingress at hub,
      no hub auth row), B5 enroll/mint/call/revoke, B6 custody scans, B7 epoch rotation (C5b-M4/M5),
      B9 audit continuity, B10 revocations, C3 mesh path, C4 node delivery, D rows, E2/E3 release checks,
      F1–F4.
- [ ] Any FAIL/STOP → do not publish; follow the decision tree in `rollback.md` §1.

## Phase J — Publish, verify, soak, record (release lane; pointer CAS)

- [ ] S6 pointer CAS (release lane) to 2.1.0; E1 pointer checks (version, raw sha/bytes = S4,
      `artifactUrl` v2.1.0/canary device exe, previous 2.0.50 raw sha); E2 `verify-release.py` all PASS
      (22 assets, or the approved 18-asset D3 fallback, hub checks, no console/shell, tag/source);
      E3 mirror 22/22 (or 18/18 fallback) + console URL 404 + v2.0.50 16/16 intact.
- [ ] `candidate-check.py` now fails (`candidate-before-pointer violated`) — expected; do not use as a
      post-advance gate.
- [ ] Soak ≥ 60 min: pointer stable, 2 devices 2.1.0 online, one update each, no restart loop, page
      meta 2.1.0, hub uptime increasing, `.bak` exists, no console (`soak/`).
- [ ] E5 `RELEASE.md`: 22 pins (or 18 for the approved fallback), tag/source, topology, migration,
      rollback/kit/retention, known limits
      (no STUN 2.1.0, Electron fallback, pending shapes), evidence paths; E6 docs/CI gates (other lanes).

## Phase K — Decommission the old console (after S6 PASS)

- [ ] 9VH: `console-retire.ps1 -KitDir C:\SummriseRollback\2.0.50-$TS -DryRun` then `-VerifyOnly`
      (origin must be 2.1.0 hub; kit must verify; console quiesced); then `-ConfirmRetire` → ends/deletes
      `SummriseConsole` task, verifies gone, moves `C:\SummriseConsole` to
      `C:\SummriseRollback\retired-<TS>\console`, writes `retire.json`, verifies live path absent,
      preserves device/Electron. Record `decommission-9vh.txt`; scan for console exe in the checked
      paths; no process/listener.
- [ ] vm2: no `summrise-console-staging` unit/paths; `nginx -T` no console upstream; mirror regex pruned
      of `console|shell` **only after** the rollback window closes (and v2.0.50/v2.0.49 dirs only if the
      kit is fully held offline); record `decommission-vm2.txt`.
- [ ] Do **not** edit `cloudflared`/DNS during the cutover; `mcp.saisi.online` retirement is a separate
      approved follow-up (D9).
- [ ] E7 evidence; git grep for console scripts/docs (other lanes/C5e).

## Phase L — Closeout

- [ ] Evidence index complete (paths/hashes, who/when); `RELEASE.md` matches live; rollback window
      owner/date and destruction plan; holder custody statement.
- [ ] Fold corrections found by drills/acceptance back into the taskbook/runbooks (F4) — record deltas,
      including any surveyed values that differed from `deploy/site-values.md`.
- [ ] Known limits recorded honestly: no STUN (D8); pending B-4 wire shapes and B-1/B-2/B-7/B-9/B-10/B-11
      statuses; PS scripts dry-run/verified on 9VH (not on CI/dev); test evidence is fixture-only;
      fixture-mode output never cited as acceptance.
- [ ] Sign-off: Lead/operator/witness; stop conditions closed; next steps (mirror prune after window,
      follow-ups).

## STOP conditions (any → stop, do not advance pointer)

Migration count/field/hash mismatch or designate failure; existing token fails at the hub origin;
exposure/acceptance FAIL; audit continuity not proven; two authorization rows or missing target audit
pair; stale-epoch refusal not demonstrated (B7); Electron/device drill red; origin/TLS/ingress not
proven; old console still running or second control truth; missing/unsafe custody; root seed on a hub;
operator/Lead stop. On a stop: follow `rollback.md`; record state/timings; never hand-edit the pointer,
never run console and hub together, never paste secrets into evidence/chat.
