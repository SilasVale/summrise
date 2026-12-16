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
2. **Custody (M4a landed `0a6c1ac9`)** — `role.json` (at `/var/lib/summrise-hub/role.json`, 0600) uses
   `store_dir: "control"`, `subkey_key_file: "secrets/epoch-<N>.seed"`,
   `subkey_certificate_file: "secrets/epoch-<N>.cert.json"`,
   `root_public_key_file: "secrets/root.pub"`, `min_epoch: <N>`; `operator.token` stays in
   `secrets/operator.token` (B-2). The root anchor is public; the root seed never leaves the holder.
   `scripts/deploy/hub-ceremony.sh` wraps the M4a one-shot CLI (`--subkey-init`, `--sign-subkey`,
   `--control-bump-epoch`, `--designate-hub`) and the B-7 offline mesh write (`--set-mesh`/
   `--clear-mesh`):
   ```bash
   C="scripts/deploy/hub-ceremony.sh --hub-data /var/lib/summrise-hub --role-json /var/lib/summrise-hub/role.json"
   # C3 root anchor (public key; --root-public-key-file on install-hub copies it to secrets/root.pub):
   sudo -u summrise $C --check                       # flags/role/anchor/custody/cert lifetime
   sudo -u summrise $C --init --epoch $N --pub-out /tmp/epoch-$N.pub     # subkey seed 0600; pub only leaves
   # holder offline (root seed never on the hub):
   summrise-device --sign-subkey --root-key-file <holder-seed> --epoch $N \
     --subkey-public-key "$(cat epoch-$N.pub)" --out epoch-$N.cert.json
   sudo -u summrise $C --install-cert --epoch $N --cert epoch-$N.cert.json   # 0600, backs up a renewal
   # optional pre-generated epoch N+1 (same init/sign/install-cert --epoch N+1); do not bump yet
   ```
   The certificate JSON is `{"epoch","public_key","issued_at_ms","signature"}` and lives at most
   **7 days** (`MAX_SUBKEY_CERT_AGE_MS`) — there is no `signed_epoch` field in the JSON. Renew with the
   holder before expiry: `--sign --epoch $N --from-cert <current cert> --root-key-file <holder-seed>
   --out renew.json` then `--install-cert --epoch $N --cert renew.json`. Rotation is **offline**:
   stop the hub, `$C --bump --expect-epoch $N` (dry-run) then `--apply` (backs up `role.json`, points it
   at N+1 with `min_epoch: N+1`, runs `--control-bump-epoch --expect-epoch $N` under `control.lock`,
   restores `role.json` on refusal), restart. `--check` fails a stale cert or a missing anchor.
   Canonical token bytes and holder handoff remain the offline ceremony; `hub-ceremony.sh` never
   prints a seed or the operator token.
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
   **R1 landed (`165becde`): the 2.1.0 default is 8 roles / 22 assets** (`launch,device,helper,
   desktop,hub,broker,relay,setup`; per role artifact+sidecar = 16, fixed 6 = release doc+sidecar,
   inventory+sidecar, `SHA256SUMS` with **20 entries**, `READY`); helper revision-9
   (`49479614e46da554677f73f03d9789f7c98d4a7351f8bb4b51114a38a9df5486`, 19,615 B); six
   release-source pins; the `linux-artifacts` CI job builds native `hub`/`broker`/`relay` and
   `windows-installer` (`needs: linux-artifacts`) stages the 22-asset draft. The D3 fallback is
   **6 roles / 18 assets** (`launch,device,setup,hub,broker,relay`) only with recorded Lead approval
   (D16 7/20 no-desktop separate). C5e's 3-role/12-asset interim and P2's 4-role/14-asset set are
   historical; rollback keeps the 2.0.50 mirror **16/16**.
8. **No STUN in 2.1.0** (D8): `--mesh-stun`/`MESH_STUN` stay unset; record as a known limit (C5) — no
   reflector is installed or claimed.
9. **PowerShell scripts** are not executed on the dev/CI host; their `-DryRun`/`-VerifyOnly` runs happen
   on 9VH in Phase 1/Phase K and are recorded there.
10. **Docs/CI handoff**: live docs (`docs/OPERATIONS.md`, `RELEASE*`, `ENVIRONMENT.md`,
    `MAINTENANCE.md`) and `.github/workflows/**` are owned by other lanes; `docs/console-deploy.md`
    was deleted by C5e. This lane's handoff deltas are in the lane report
    (`/mnt/build/lanes24/c5d-final.md`), not edits there.
11. **Hub release facts**: the hub unit carries the existing `summrise-device` flags
    `--release-version <v> --release-sha <hub artifact sha> --release-channel <channel>`.
    `install-hub.sh` renders the `packaging/linux/summrise-hub.service` template placeholders;
    `deploy-hub.sh` updates the installed unit in place on deploy/rollback (backup
    `summrise-hub.service.bak-<prev>`), so `/health.version` is `2.1.0`, not the crate version.
    `hub-acceptance.sh --expected-release-sha` defaults to the installed
    `/opt/summrise-hub/summrise-device` sha and unit-scan asserts the ExecStart flags.
12. **Workspace mesh record (B-7)** — migration stays import-only: `migrate-control-state.py`
    preserves the source `mesh` absence and synthesizes nothing. After import/designate and once
    Phase D has minted the broker pin, write the record with the **hub stopped** through the
    offline one-shot wrapper (broker URL from `install-mesh-infra.sh`, pin from
    `summrise-broker --print-pin --tls-identity /var/lib/summrise-hub/mesh/broker.key` or
    `evidence/mesh-broker-pin.txt`):
    ```bash
    PIN="$(/opt/summrise-hub/summrise-broker --print-pin \
      --tls-identity /var/lib/summrise-hub/mesh/broker.key | grep -Eo '[0-9a-f]{64}' | head -n 1)"
    sudo -u summrise scripts/deploy/hub-ceremony.sh \
      --hub-data /var/lib/summrise-hub --role-json /var/lib/summrise-hub/role.json \
      --device-binary /opt/summrise-hub/summrise-device --user summrise \
      --set-mesh --broker https://100.85.163.159:8443 --pin "$PIN"
    ```
    Expected: `workspace mesh set: workspace=<id> hub=<hub> broker=https://100.85.163.159:8443
    pins=<pin>` and `hub-ceremony: MESH_OK ...`. The device takes `control.lock` (a running hub
    refuses `hub_store_locked`), requires the store hub-bound (`hub_unbound`/`hub_mismatch`),
    validates through `Workspace::set_mesh` (mesh crate policy, 1-2 pins; repeat `--pin` for a
    rotation), persists `workspace.json` atomically and appends one `workspace.mesh` audit row.
    **No root anchor/subkey chain is required** for this admin write. The entry admin API
    (`GET`/`POST`/`DELETE /workspace/mesh`, entry-asserted admin) still exists for page/assertion
    clients; the offline path is the practical stopped-hub operator path. Never hand-edit
    `workspace.json`. Because the write changes `workspace.json` after the import report,
    `hub-acceptance.sh` B2 accepts exactly this verified mesh delta (the pre-mesh bytes still
    hash to the import manifest) and C1 stays strict. Undo: `--clear-mesh` (or a previous
    `--pin`/`--pin` set) with the hub stopped, or restore the pre-write `hub-state.py` kit.

13. **Final console-free topology (C5e, landed) + R1 interfaces**:
    - The console crate/service/binary/routes and console deploy scripts are **gone**. The entry
      serves the embedded page at `/` and `/app` and answers `/installer*` with a **closed 404**;
      the page's installer action reads failed until the M5/R1 page. A10 asserts 404, never a page.
    - Hub entry routes: `/`, `/app`, `/next` (login-code exchange; `?code=` on `/` forwarded),
      `/auth`, `/session`, `/logout`, `/events`, `/health`, `/mcp*`, `/audit*`, `/journal*`, plus the
      control mount. Local entry stays `127.0.0.1:7737`; public entry loopback `127.0.0.1:7736`.
    - **Legacy on-disk names are kept for 2.1.0:** `console.json` (hub origin + mesh facts) and
      `console-token.json` (0600 boot credential) under the device data dir; do not rename them.
    - **`SUMMRISE_CONSOLE_GRANT_KEY`** is the build-time root-anchor pin (real candidate root for
      deployment; public test root for fixtures and `npm run gate:device`); **`--allow-plaintext`**
      is only for a plain-http mirror or hub entry on a trusted tunnel.
    - **`--login-link`** and **`--set-workspace-mesh`** are `summrise-device` CLI one-shots carried
      by the Linux hub asset (wrapped for ops by `hub-ceremony.sh --set-mesh`), **not** helper
      revision-9 flags; helper rev-9 is the Windows helper binary family only.
    - Phase K removes the old 9VH console: `SummriseConsole` task + `C:\SummriseConsole` dir, the
      v2.0.50 mirror/console-snippet leaves, and any leftover `summrise-console-staging` unit.

## Phase A — Preconditions (no host change)

- [ ] `main` has the final architecture and the M6 gate set green (taskbook A.1–A.4); the tree you
      deploy is that commit; record git HEAD/tag and candidate sha.
- [ ] Release lane asset map/`ROLES` consistent (8 roles/22 assets default; D3 fallback 6 roles/18
      assets = `launch,device,setup,hub,broker,relay` only with recorded Lead approval; D16 7/20
      no-desktop separate); helper revision-9 pin `49479614…` (19,615 B), six release-source pins,
      `SHA256SUMS` 20 entries; the `linux-artifacts` job produced the native `summrise-hub`/
      `summrise-broker`/`summrise-relay` Linux artifacts; no console/shell assets (B-11 resolved).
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
      remains 2.0.50. The candidate is the final **22-asset** set (8 roles + 6 fixed + 16 sidecars;
      helper revision-9; Linux artifacts from `linux-artifacts`); rejected shapes are C5e 3/12 and
      P2 4/14 unless reproducing an interim review.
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
- [ ] Custody ceremony (M4a; exact commands in the deltas above and `docs/OPERATIONS.md`): install
      the holder's public root anchor as `secrets/root.pub` (or pass `--root-public-key-file` to
      `install-hub.sh`), generate the epoch-`N` subkey seed on the hub (`hub-ceremony.sh --init
      --epoch $N`), sign the certificate on the holder's offline medium (`--sign-subkey`), install it
      (`hub-ceremony.sh --install-cert --epoch $N`), and pre-generate `N+1` seed + signed cert for the
      rotation step. Root seed stays with the holder — **never** on the hub. `role.json` `min_epoch`
      matches `N`; `hub-ceremony.sh --check` prints `CHECK_OK` and the certificate expiry. Note the
      certificate's 7-day lifetime — sign it on ceremony day, not days before the window; schedule
      renewal before expiry (holder `--sign --from-cert` + `--install-cert`).
- [ ] Review `systemctl cat summrise-hub` / `show -p ExecStart`: it must include
      `--release-version 2.1.0 --release-sha <hub sha> --release-channel canary` and no
      `__RELEASE_*__` placeholders (no secret/root-seed/page-dir flags; no `--allow-public-bind`; no
      `--role`; the root anchor comes from `role.json`, not ExecStart), modes/ownership, `nginx -t`;
      nothing listens on 7736/7737 yet. B7 `migrate-control-state.py --role-json` validates anchor +
      custody + `min_epoch <= workspace.grant_epoch`.
- [ ] Evidence: install output, role/secret modes, `hub-ceremony.sh --check`, redacted unit, `ss`
      before start, custody statement.

## Phase D — Mesh infrastructure (vm2; no origin impact)

- [ ] `install-mesh-infra.sh --check-only`/`--dry-run`/apply with broker+relay artifacts, sha256s,
      `--version 2.1.0`, defaults (`100.85.163.159:8443`, `:8444`, identity
      `/var/lib/summrise-hub/mesh/broker.key`), optional sidecars/`--pin-out`, `--expect-pin` if
      rotating. First run mints the identity once (never overwrites); prints the public pin; enables
      and starts broker/relay; never emits `--allow-public-bind`/STUN.
- [ ] Verify `ss -ltnp` tailnet-only for 8443/8444; `summrise-broker --print-pin --tls-identity …`
      equals the recorded pin; `curl -k https://100.85.163.159:8443/health` answers; units active+enabled.
- [ ] Record the broker origin and pin for the workspace `mesh` record: the record itself is written
      in Phase E step 5b, with the hub still stopped after import/designate, through
      `hub-ceremony.sh --set-mesh --broker https://100.85.163.159:8443 --pin <pin>` (the offline
      `--set-workspace-mesh` one-shot; never hand-edit `workspace.json`, and migration stays
      import-only — it does not synthesize a `mesh` record). The entry admin API `GET`/`POST`/
      `DELETE /workspace/mesh` still exists for page/assertion clients. Node `console.json`
      delivery + `SUMMRISE_MESH_RELAY` in Phase H/D.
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
5b. [ ] **Workspace mesh record (B-7), hub still stopped**: with the broker URL from Phase D and the
       pin from `summrise-broker --print-pin --tls-identity /var/lib/summrise-hub/mesh/broker.key`
       (or `evidence/mesh-broker-pin.txt`), run:
       ```bash
       sudo -u summrise scripts/deploy/hub-ceremony.sh \
         --hub-data /var/lib/summrise-hub --role-json /var/lib/summrise-hub/role.json \
         --device-binary /opt/summrise-hub/summrise-device --user summrise \
         --set-mesh --broker https://100.85.163.159:8443 --pin "$PIN"
       ```
       Expect `workspace mesh set: workspace=<id> hub=<hub> broker=https://100.85.163.159:8443
       pins=<pin>` and `hub-ceremony: MESH_OK ...`; `control/workspace.json` now carries `mesh`,
       and `events.jsonl` has one `workspace.mesh` audit row. A running hub refuses
       `hub_store_locked` (`control.lock`); an unbound/foreign store refuses
       `hub_unbound`/`hub_mismatch`. Migration remains import-only (it does not synthesize a mesh
       record); the entry admin API `GET`/`POST`/`DELETE /workspace/mesh` still exists for
       page/assertion clients. Never hand-edit `workspace.json`. Phase F acceptance C1 verifies
       `mesh.broker` and that `--print-pin` is in `mesh.pins`; B2 accepts only this verified
       post-import mesh delta (pre-mesh bytes still match the import manifest). Any refusal
       (`hub_store_locked`, `hub_unbound`, `hub_mismatch`, `invalid_mesh_*`,
       `too_many_mesh_pins`, `workspace_persist_failed`) is a STOP; do not hand-edit the record.
6. [ ] **Hub-state kit before start** (rollback/hub-move source; service still stopped):
       `sudo python3 scripts/deploy/hub-state.py backup --hub-data /var/lib/summrise-hub --kit
       /var/backups/summrise-hub-$TS --out $EV/hub-state-backup-$TS.json` → `BACKUP_OK`;
       `verify --kit ...` → `VERIFY_OK`. It includes control/workspace, role, refresh store
       (`entry-sessions.json`), `control/refresh.json` when a browser has signed in (hash-only rows
       0600; not `control.lock`/transient `login.code`), custody certs/seeds/anchor/operator token and
       `identity.key`; refuses a live `control.lock` and any root seed. Keep the 0700/0600 kit with
       custody material. After a restore, re-mint a login link with `summrise-device --login-link
       <origin> --data /var/lib/summrise-hub` (the transient `login.code` is never restored).
7. [ ] Start hub: `sudo systemctl enable --now summrise-hub`; wait; loopback
       `curl -sS -H 'Host: console.saisi.online' http://127.0.0.1:7736/health` → 200
       `status=ok, version=2.1.0, role=hub, scope=hub` (the version comes from the unit's
       `--release-version` fact); `ss -ltnp` shows 7736/7737 on 127.0.0.1 only;
       wrong Host → 421; journal has no root-seed load. If it fails → recovery/rollback; do not switch
       origin.
8. [ ] Switch origin: `hub-nginx-switch.sh --to hub --check`; then apply with
       `--backup-dir /var/backups/summrise-2.0.50-$TS --probe-origin https://console.saisi.online
       --expect-version 2.1.0 --expect-role hub --expect-scope hub`; verify origin `/health` = 2.1.0
       hub, page meta 2.1.0, existing token call 200. Record `T_cutover`. On switch failure, restore
       the backup / `--to console` and stop (no pointer).
9. [ ] Record evidence: migration reports/compare, loopback health, `ss`, nginx switch evidence,
       origin checks, kit verification, audit export, timestamps, hub-state backup/verify.

## Phase F — Legacy session/route checks (read-only)

- [ ] `hub-token-proof.py` (existing device token; never printed) → 200 JSON-RPC; record target/device.
- [ ] Origin route matrix (inside `hub-acceptance.sh` A10): `/installer*`, `/ops/*`, `/peer/resolve`,
      `/devices/x/channel` closed **404** (C5e; `/installer*` was the console installer route);
      `/fleet` `/tokens` `/workspace` `/members` unauth 401; `/auth` typed error; `/next` redirect or
      typed refusal (C5c-2: `?code=` exchange; record actual); `/session` hub scope. The page
      installer action reads failed until the M5/R1 page — record the actual page bytes.
- [ ] No `sessions.json`/`sessions.db*` under hub data; old console cookie does not authenticate;
      browser fresh sign-in works (manual, redacted) via a C5c-2 link minted on the hub host:
      `summrise-device --login-link https://console.saisi.online --data /var/lib/summrise-hub`
      (device CLI one-shot, 120 s; never a helper rev-9 flag).
- [ ] Run `exposure-audit.sh` in deployment mode (`exposure-audit.md`); fix failures before proceeding.
- [ ] Dev/CI smoke-hub checks (B-8 closed): `bash scripts/smoke-entry-door.sh`,
      `scripts/smoke-enroll-hub.sh`, `scripts/mirror-proof-entry.sh` and the CI `smoke-hub` steps
      exercise the plain-HTTP entry/enrollment doors against `scripts/hub-entry-fixture.sh`; record
      if run, but they never replace deployment-mode acceptance/exposure on the real host.
- [ ] Optional baseline `hub-acceptance.sh` run (37 rows) before devices/drills; pass
      `--expected-release-sha <hub sha> --expected-release-channel canary` (or let it default to the
      installed hub binary sha); A2 checks `/health.version`, A11 unit-scan checks the hub ExecStart
      release flags. Record FAILs (drills G/H may temporarily switch origin — re-run after re-cutover).

## Phase G — Drill A (origin/console rollback) and re-cutover (before devices upgrade)

- [ ] Execute `rollback.md` §4: hub stop/disable; `hub-nginx-switch.sh --to console`; restore console
      from the **9VH 2.0.50 kit** + holder seed (`restore-console-host.ps1 -Force -Start`) — the repo
      console is gone (C5e), so never rebuild/re-stage 2.0.50 from the tree; if the hub binary/unit
      changed, roll back through `deploy-hub.sh --rollback --previous` (it restores both binary and
      unit release facts); verify 2.0.50 origin health/page meta/token/`/installer` and the retained
      2.0.50 mirror **16/16**; record timings.
- [ ] Re-cutover: stop console; remove and re-seal the seed; fresh control-store import/designate/
      compare — or, when the hub state was not modified during the drill, restore the pre-drill
      `hub-state.py` kit (`restore --kit ... --apply --force`; dry-run first; it archives the replaced
      state to a sibling `*.pre-restore-<TS>/` and refuses a held `control.lock`); start hub;
      `hub-nginx-switch.sh --to hub`; verify 2.1.0 origin health/page/token; `T_cutover` final; write
      `rollback-drill-A.md` (F1).
- [ ] Drill A red → STOP; fix; repeat. No pointer advance before it is green.

## Phase H — Upgrade operator devices and Electron (canary first)

- [ ] Taskbook Phase H / D1–D8: 9VH first, then 84T; install 2.1.0 Setup; Electron main/fallback,
      local-first under hub outage, update state, no console; 84T `work.saisi.online` untouched; CPH
      left offline; Drill B (2.1.0 → 2.0.50 → 2.1.0); node mesh delivery (`console.json` broker/pins/
      relay; `/fleet` online; legacy `console-token.json` boot credential kept). Helper revision-9
      (`49479614…`, 19,615 B) and the Electron payload are the Windows payload; `gate:device` /
      `gate:browser` remain CI/browser gates, not deployment evidence. Setup 2.1.0 installs the
      desktop zip + helper; `--allow-plaintext` is not used for the real hub origin.
- [ ] Evidence: `install-9vh.txt`, `install-84t.txt`, `update-*.txt`, `electron-9vh.md`,
      `local-scope.txt`, `no-console-all.txt`, `84t.txt`, `cph.txt`, `rollback-device.txt` (D rows,
      `acceptance.md`).

## Phase I — Acceptance (deployment mode; before publishing)

- [ ] Re-run `exposure-audit.sh` and `hub-acceptance.sh` in deployment mode after re-cutover/devices;
      all rows PASS (37 acceptance + exposure rows), evidence `mode: deployment`.
- [ ] Manual rows in `acceptance.md`: B4 audit pair (one auth+audit pair at target, one ingress at hub,
      no hub auth row), B5 enroll/mint/call/revoke, B6 custody scans (`hub-ceremony.sh --check` +
      `hub-state.py verify` + no root seed under hub data), B7 epoch rotation (M4a: `--control-bump-epoch`
      through `hub-ceremony.sh --bump --expect-epoch N --apply`; prove a stale-epoch token refused after
      N+1; rollback boundary), B9 audit continuity, B10 revocations, C3 mesh path, C4 node delivery,
      D rows, E2/E3 release checks, F1–F4.
- [ ] Any FAIL/STOP → do not publish; follow the decision tree in `rollback.md` §1.

## Phase J — Publish, verify, soak, record (release lane; pointer CAS)

- [ ] S6 pointer CAS (release lane) to 2.1.0; E1 pointer checks (version, raw sha/bytes = S4,
      `artifactUrl` v2.1.0/canary device exe, previous 2.0.50 raw sha); E2 `verify-release.py` all PASS
      (22 assets, or the approved 18-asset D3 fallback, hub checks, no console/shell, tag/source);
      E3 mirror 22/22 (or 18/18 fallback) + console URL 404 + v2.0.50 16/16 intact.
- [ ] **Deploy read-only pointer check** after S6: `python3 scripts/deploy/mirror-pointer.py
      --mirror-root /var/lib/summrise --version 2.1.0 --channel canary --origin
      https://console.saisi.online --out $EV/mirror-pointer-2.1.0.json` → `MIRROR_POINTER_OK` (pointer,
      8-role/22-asset leaves, `READY`/`SHA256SUMS`, inventory roles, no console leaf, retained 2.0.50
      16/16, origin `no-store` pointer / `immutable` leaves / console 404 / unknown 404). Replace
      `--roles`/`--expect-assets` only for the approved D3 6/18 fallback (or D16 7/20 option); the
      C5e 3/12 interim is historical.
- [ ] `candidate-check.py` now fails (`candidate-before-pointer violated`) — expected; do not use as a
      post-advance gate. `mirror-pointer.py` is the post-advance mirror/pointer check. Take a fresh
      `hub-state.py backup` kit after acceptance for the rollback window.
- [ ] Soak ≥ 60 min: pointer stable, 2 devices 2.1.0 online, one update each, no restart loop, page
      meta 2.1.0, hub uptime increasing, `.bak` exists, no console (`soak/`).
- [ ] E5 `RELEASE.md`: 22 pins (or 18 for the approved fallback; helper rev-9), tag/source, topology, migration,
      rollback/kit/retention, known limits
      (no STUN 2.1.0, Electron fallback, pending shapes), evidence paths; E6 docs/CI gates (other lanes).

## Phase K — Decommission the old console (after S6 PASS)

- [ ] 9VH: `console-retire.ps1 -KitDir C:\SummriseRollback\2.0.50-$TS -DryRun` then `-VerifyOnly`
      (origin must be 2.1.0 hub; kit must verify; console quiesced); then `-ConfirmRetire` → ends/deletes
      `SummriseConsole` task, verifies gone, moves `C:\SummriseConsole` to
      `C:\SummriseRollback\retired-<TS>\console`, writes `retire.json`, verifies live path absent,
      preserves device/Electron. Record `decommission-9vh.txt`; scan for console exe in the checked
      paths; no process/listener.
- [ ] vm2: no `summrise-console-staging` unit/paths (C5e deleted the unit from the repo — any live
      one is leftover from 2.0.50); `nginx -T` no console upstream; mirror regex pruned of
      `console|shell` **only after** the rollback window closes (and v2.0.50/v2.0.49 dirs only if the
      kit is fully held offline and the 2.0.50 16/16 rollback copy is no longer needed); after pruning
      re-run `mirror-pointer.py --previous-version ""` (or the pruned previous) → `MIRROR_POINTER_OK`;
      record `decommission-vm2.txt`.
- [ ] Do **not** edit `cloudflared`/DNS during the cutover; `mcp.saisi.online` retirement is a separate
      approved follow-up (D9).
- [ ] E7 evidence; git grep for console scripts/docs (other lanes/C5e).

## Phase L — Closeout

- [ ] Evidence index complete (paths/hashes, who/when); `RELEASE.md` matches live; rollback window
      owner/date and destruction plan; holder custody statement.
- [ ] Fold corrections found by drills/acceptance back into the taskbook/runbooks (F4) — record deltas,
      including any surveyed values that differed from `deploy/site-values.md`.
- [ ] Known limits recorded honestly: no STUN (D8); `deploy/interfaces-pending.md` opens at the
      window (B-7/B-8/B-11 are resolved on the landed tree; record any candidate-shape drift found in
      Phase A); page installer action failed-read until the M5/R1 page; `/installer*` closed 404;
      PS scripts dry-run/verified on 9VH (not on CI/dev); test evidence is fixture-only; fixture-mode
      output never cited as acceptance; certificate 7-day renewal cadence and holder availability
      recorded; hub-state kit location/retention recorded; C5e console deletion means 2.0.50 rollback
      depends on the 9VH kit + retained 16/16 mirror.
- [ ] Sign-off: Lead/operator/witness; stop conditions closed; next steps (mirror prune after window,
      follow-ups).

## STOP conditions (any → stop, do not advance pointer)

Migration count/field/hash mismatch or designate failure; mesh-record set failure or C1 failure;
existing token fails at the hub origin;
exposure/acceptance FAIL; audit continuity not proven; two authorization rows or missing target audit
pair; stale-epoch refusal not demonstrated (B7); Electron/device drill red; origin/TLS/ingress not
proven; old console still running or second control truth; missing/unsafe custody; root seed on a hub;
operator/Lead stop. On a stop: follow `rollback.md`; record state/timings; never hand-edit the pointer,
never run console and hub together, never paste secrets into evidence/chat.
