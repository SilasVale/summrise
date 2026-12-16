# Acceptance runbook — matrix A–F mapped to commands and evidence

Design reference: taskbook §7 (the authoritative expected outputs). This runbook says which rows are
automated by the deploy tools here, which are manual/other-lane, and where the evidence goes.
`hub-acceptance.sh` and `exposure-audit.sh` run in **deployment mode** for acceptance; their
`--fixture` modes are test harnesses only (`mode: "fixture"`, never acceptance evidence, never cited).

No row may be skipped silently: a missing input/flag in deployment mode is a usage error or a FAIL.
Where the hub-role/M3b/C5c wire shape is still pending (B-4), the scripts assert the settled semantics
(`status=ok`, version, `role=hub`, `scope=hub`; local `authenticated:true/via:local/scope:local/device_id`;
401/403/421/404 statuses) and **record the actual JSON**; compare the recorded actual against the landed
tree and paste it into the evidence — do not invent keys.

**Final-architecture context (C5e + R1, `165becde`):** the console crate/service/binary/routes are
gone; the entry serves the embedded page and answers `/installer*` **404** (the page's installer
action reads failed until the M5/R1 page), so A10 asserts a closed 404 rather than a console page.
The release is **8 roles/22 assets** (`launch,device,helper,desktop,hub,broker,relay,setup`; helper
revision-9; Linux `hub`/`broker`/`relay` from `linux-artifacts`); C5e's 3/12 interim and P2's 4/14
are historical; rollback keeps the 2.0.50 mirror **16/16**. Legacy on-disk `console.json` (hub origin
+ mesh facts) and `console-token.json` (0600 boot credential) names are kept; `--login-link` and
`--set-workspace-mesh` are device CLI one-shots (not helper flags); `--allow-plaintext` is only for a
plain-http mirror/hub on a trusted tunnel; `SUMMRISE_CONSOLE_GRANT_KEY` is the build-time root-anchor
pin (real candidate root; public test root for fixtures/`gate:device`).

## 0. Prerequisites and the two command runs

Run after Phase E/F (hub + origin up, migration reports saved) and Phase G/H (drills + devices), before
Phase J (pointer advance). Host: `vm2`. Evidence root: `/var/lib/summrise-hub/evidence/<TS>/` (0700,
owner `summrise`; no secrets). Operator runs the commands elevated; token/seed values never appear in
argv/stdout/evidence.

Inputs:

- `--device-id`: a registered fleet device id (e.g. 9VH/84T; the same id is used for `/session` local
  and `/mcp/<id>` probes — run once per node with that node's id and evidence for A3/D4).
- `--token-file`: an **existing pre-cutover device bearer token** (`srm_...`) in a 0600 file outside
  the repo (e.g. `/run/summrise/acceptance-token`), used only for B3/B5 token proof; it is **not**
  `secrets/operator.token` (the sign-in credential) and is never printed. Remove the file after the
  run. `hub-token-proof.py --token-env SUMMRISE_TOKEN` is the alternative if a file is undesirable.
- `--inventory-report` (migrate inventory JSON) and `--migration-report` (migrate import JSON): B1/B2
  compare the live control store against the import report's after-manifest.
- Live control store `/var/lib/summrise-hub/control`, data dir `/var/lib/summrise-hub`, `role.json`
  (`/var/lib/summrise-hub/role.json`, 0600), custody files under `secrets/`.
- Broker print-pin command (`--broker-print-pin-cmd`, default `/opt/summrise-hub/summrise-broker
  --print-pin --tls-identity /var/lib/summrise-hub/mesh/broker.key`) and broker TLS health URL
  (`--broker-health-url`, default `https://100.85.163.159:8443/health`).
- Hub release facts: `--expected-release-sha HEX` (default: sha256 of the installed hub binary
  `--hub-binary`, default `/opt/summrise-hub/summrise-device`; the same sha the hub unit passes as
  `--release-sha`) and `--expected-release-channel canary|stable` (default `canary`). A2 compares
  release sha/channel fields when the health body exposes them; A11 `unit-scan` requires the hub
  ExecStart to carry `--release-version <expected> --release-sha <expected> --release-channel
  <expected>` with no template placeholders. Fixture mode requires explicit `--expected-release-sha`.

```bash
TS=$(date -u +%Y%m%dT%H%MZ); EV=/var/lib/summrise-hub/evidence/$TS
sudo scripts/deploy/hub-acceptance.sh \
  --origin https://console.saisi.online --device-id <device id> \
  --token-file /run/summrise/acceptance-token \
  --control-dir /var/lib/summrise-hub/control --hub-data /var/lib/summrise-hub \
  --inventory-report /var/lib/summrise-hub/evidence/inventory-2.0.50-<TS>.json \
  --migration-report /var/lib/summrise-hub/evidence/migrate-import-2.0.50-<TS>.json \
  --expected-release-sha <sha256 of /opt/summrise-hub/summrise-device> \
  --expected-release-channel canary \
  --expected-owner summrise \
  --evidence-dir "$EV/acceptance"

sudo scripts/deploy/exposure-audit.sh --device-id <device id> \
  --cert-file /home/zss/.config/dsh-tls-console/fullchain.pem \
  --evidence-dir "$EV/exposure"
```

Expected: `hub-acceptance: ACCEPTANCE_OK` with **37 PASS rows** (0 FAIL), `exposure-audit:
EXPOSURE_OK` with all rows PASS (deployment mode has no SKIPs), evidence JSON `mode: "deployment"`.
Exit codes: 0 pass, 1 FAIL, 2 usage; on 1, read the FAIL rows, record the actual JSON/status from the
evidence files, fix, re-run — **do not advance the pointer while any row fails**.

`hub-acceptance.sh` rows: A1 hub unit active+enabled; A2 loopback entry health (Host header); A3 local
entry `/api/health`, `/`, `/session` (local scope + own `device_id`), local control rows closed
(403/404), `/mcp/all` → 403 `hub_only`, local Host gate 421; A4 origin `/health` + `/` page meta;
A10 origin `/session` hub scope unauthenticated, retired `/installer*` `/ops/*` `/peer/resolve`
`/devices/x/channel` (**closed 404**; C5e), `/fleet` `/tokens` `/workspace` `/members` unauth 401, POST `/auth`
typed error (not a console session), `/next` redirect or typed refusal (never a 200 page), unauth
`POST /mcp/<id>` 401/403, loopback `/session` hub scope; A11 journal scan (root-seed/page-dir/panic/
ERROR counts, redacted), unit scan (no secret/root-seed/page-dir/public-bind/STUN flags; hub
ExecStart carries the expected `--release-version/--release-sha/--release-channel` with no template
placeholders; ExecStart recorded), data dir separate from `/var/lib/summrise`; B1 migrate compare
inventory==import; B2
control hashes vs import after-manifest (every present allowlist file: 5 on the real 9VH store —
`workspace.json`, `tokens.json`, `devices.json`, `codes.json`, `connections.json`; absent
`join-codes.json`/`peer-revocations.json` are empty/0 and not created; when the source had no mesh
record (the real 9VH case), `workspace.json` may differ only by the verified post-import `mesh`
record added with `--set-mesh`, whose pre-mesh bytes still hash/count to the import manifest; a
source mesh must match the manifest exactly and any other change fails; the hub-only
`control/refresh.json` written after the first browser sign-in is accepted only as hash-only C5c-1
rows — schema `control.refresh.v1`, exact row keys, 0600, never in the import manifest — and the
transient `control.lock`/`control/login.code` are skipped, never migrated state), 0600/0700/owner, role/custody
store_dir/min_epoch/
subkey owner-only; B3 token call; B6 no root seed under hub data; B8 no sessions store; C1 broker
print-pin ∈ workspace.mesh.pins + `mesh.broker`; C2 mesh units active+enabled, tailnet-only binds,
broker TLS `/health`; C5 no `mesh-stun`/`MESH_STUN` in units/hub data (2.1.0 known limit recorded).

`exposure-audit.sh` rows: A6 listener binds (7736/7737 loopback; 8443/8444/443 tailnet only), vhost
upstream/headers/TLS, mirror snippet union/immutable/GET-HEAD/404, no console process/unit; A7 wrong
Host 421, origin `/fleet` no-session 401, forged `X-Forwarded-User` 401/403, direct tailnet-IP
connection to 7736/7737 refused; A8 unauth `POST /mcp/<id>` 401/403; A9 cert expiry ≥ 30 days.

## 1. A — Hub, origin, exposure

| # | Automated by | Manual / other evidence |
|---|---|---|
| A1 | `hub-acceptance` | `systemctl status summrise-hub` saved in evidence |
| A2 | `hub-acceptance` (`A2-health-loopback`; `/health.version` + any exposed release sha/channel fields) | health JSON saved (`health-loopback.json`); `/health.version` comes from the hub unit's `--release-version` |
| A3 | `hub-acceptance` (`A3-*` rows, per node device id) | `local-scope.txt`: local page/session/control probes, no cookie/sign-in, no state change, no mesh dial; repeat on 84T |
| A4 | `hub-acceptance` (`A4-*`) | `origin-health.txt` + `page.html` (record bytes; page == 2.1.0 embedded; `SUMMRISE_CONSOLE_PAGE_DIR`/`--page-dir` absent — A11 unit/journal scan covers flags; record no page-dir override) |
| A5 | — (`console-retire.ps1 -VerifyOnly`/preconditions; `backup-console-host.ps1`) | 9VH: `schtasks /query /tn SummriseConsole`, `Get-Service SummriseConsole`, `Get-Process summrise-console`, `Test-Path C:\SummriseConsole\summrise-console.exe`, `curl http://100.74.250.98:7736/` refused → `no-console-9vh.txt`; `retire.json` after Phase K |
| A6 | `exposure-audit` | second-tailnet-host probe refused (`exposure.txt`); no staging unit on vm2 |
| A7 | `exposure-audit` | second-host direct probe; operator browser sign-in through entry assertion exchange (not header login) recorded in `origin-auth.txt` |
| A8 | `exposure-audit` (`A8-unauth-mcp`), `hub-acceptance` (`A10-mcp-unauth`) | no operator page without sign-in; record actual 401 body |
| A9 | `exposure-audit` (`A9-cert`) | `cert.txt`: expiry + renewal mechanism/timer/owner; **survey 2026-12-16: scheduler ABSENT — operator must install root cron/timer renewal + nginx reload before cutover/2027-01-02** (cert expires 2027-02-02); do not assume auto-renewal |
| A10 | `hub-acceptance` (`A10-*`) | real `POST /auth` exchange with the operator sign-in credential (browser/operator script; typed JSON or cookie exchange recorded, no token in evidence); `/next` actual status (C5c pending B-10); console session store absent |
| A11 | `hub-acceptance` (`A11-journal`, `A11-unit-scan`, `A11-data-separate`; release flags + `--release-sha` matched to expected) | redacted `systemctl cat`/`show -p ExecStart` showing `--release-version 2.1.0 --release-sha <hub sha> --release-channel canary` and no `__RELEASE_*__`; `/var/lib/summrise-hub` not inside mirror; `ps` no console; counts only in `journal-scan.txt` |

## 2. B — Migration, controls, custody

| # | Automated by | Manual / other evidence |
|---|---|---|
| B1 | `migrate-control-state.py compare` (also inside `hub-acceptance` B1 row) | `inventory-*.json`, `migrate-dryrun-*.json`, `migrate-import-*.json`; compare OK; save `compare.txt` |
| B2 | `hub-acceptance` (`B2-control-hashes`, `B2-control-perms`, `B2-role-custody`; `B2-control-hashes` also accepts only the verified post-import mesh-record delta from `hub-ceremony.sh --set-mesh` — removing `mesh` must reproduce bytes hashing/counting to the import manifest — and fails any other `workspace.json` change; accepts the hub-only `control/refresh.json` only as hash-only C5c-1 rows (schema `control.refresh.v1`, exact row keys, 0600, not in the import manifest) and skips the transient `control.lock`/`control/login.code` — a plaintext/extra refresh field, wrong schema, loose mode, non-regular transient entry or manifest listing fails; the last also requires the M4a root anchor file when `control.root_public_key_file` is named and checks the epoch certificate fills its 7-day `MAX_SUBKEY_CERT_AGE_MS` lifetime, prints `cert_epoch`/`age_h`/`left_h`, and counts `identity.key` as an allowed hub key by B6) | `control-files-<TS>.txt` (mode owner bytes sha256 name); `hub-ceremony.sh --check` output (`CHECK_OK`, `workspace grant_epoch`, cert age); source snapshot unchanged (hash manifest on vm2 after transfer); record `migration-files.txt`; `hub-state.py verify --kit <pre-cutover kit>` → `VERIFY_OK` |
| B3 | `hub-acceptance` (`B3-token-call`) + `hub-token-proof.py` | `token-call.txt`: HTTP 200 JSON-RPC result, token minted before cutover, target + device id, `last_used`/audit evidence; token never printed |
| B4 | — | `audit-pair.txt`: same call to a **node** target; exactly one authorization+audit begin/end at target, one ingress row at hub entry, **no** authorization row at hub; target admission; real device facts |
| B5 | — | `enroll-grant-revoke.txt`: unspent pre-cutover code or fresh code (**9VH survey: 0 unspent codes → mint a fresh enrollment code before B5**; operator page session for the admin mint comes from `summrise-device --login-link <origin> --data <hub data>`, C5c-2); enroll spare node; mint at epoch `N`; call; revoke → refused; re-mint; exact API/page path |
| B6 | `hub-acceptance` (`B6-no-root-seed`, `A11-unit-scan`, `A11-journal`), `hub-ceremony.sh --check`, `hub-state.py verify` | `custody.txt`: scans on hub/9VH for seed names/content (no printing; hub allows `identity.key`, `mesh/broker.key`, `secrets/epoch-N.seed`, `secrets/*.cert.json`, `secrets/root.pub`, `secrets/operator.token` only), holder custody statement, root anchor pubkey matches holder/build pin, subkey-only start, missing/bad/stale cert refuses start on a throwaway data dir or `hub-ceremony.sh --check` refuses, root seed never on hub |
| B7 | `hub-ceremony.sh --bump --expect-epoch N --apply` (stopped-hub M4a `--control-bump-epoch`; `hub-ceremony.sh --check` post-check); `hub-acceptance` B2 confirms the new cert epoch | `epoch-rotation.txt`: pre-install N+1 seed + holder-signed cert, archive the pre-bump `hub-state.py` kit, stop hub, run the bump (refuses a running hub `hub_store_locked`; restores `role.json` on refusal), restart, mint N+1, call; old N refused at entry/target/panel/local (`401 stale_epoch`); N+1 works; floor persists; record the rollback boundary (before any node confirms N+1 the pre-bump kit restores epoch N; after confirmation there is no downgrade). T0 + age-out plan; certificate 7-day renewal schedule recorded |
| B8 | `hub-acceptance` (`B8-no-sessions`) | browser fresh sign-in; old console cookie does not authenticate (`sessions.txt`) |
| B9 | — (M6/M2 fixture + audit export) | `audit-continuity.md`: hub fan-out joined view row-for-row vs central store; export manifest + DB copy hashes; central store not yet deleted; archived `audit-export.jsonl` bytes non-empty. 9VH audit export: bounded `GET /audit/export?from=0&to=4102444800000` (bare route = 400 `invalid_range`; 413 `range_too_large` → split ranges and concatenate); receipt/meta record route, `[from,to)`, bytes, sha256, lines, `x-audit-range`/`x-audit-since`; rehearsal was 9,370,928 B / 27,518 lines (sha256 `295C255C…`), re-export at window |
| B10 | `controls` (`revocations` count/epoch in inventory/compare) | `revocations.txt`: read control store revocations + a revoked peer/credential refusal; no revocation lost |

## 3. C — Mesh infrastructure

| # | Automated by | Manual / other evidence |
|---|---|---|
| C1 | `install-mesh-infra.sh --print-pin`, `hub-ceremony.sh --set-mesh --broker <url> --pin <pin>` (offline, hub stopped), `hub-acceptance` (`C1-print-pin`, `C1-workspace-mesh`) | `broker.txt`: pin equals workspace `mesh.pins`; broker origin; record public pins; `--set-mesh` output `MESH_OK`; one `workspace.mesh` audit row; an absent record fails C1 with the supported command (never hand-edit `workspace.json`) |
| C2 | `hub-acceptance` (`C2-mesh-units`, `C2-mesh-binds`, `C2-broker-health`), `exposure-audit` | `mesh-binds.txt`: `ss -ltnp`; no `0.0.0.0`; no `--allow-public-bind`; broker `/health` answer |
| C3 | — | `mesh-path.txt`: node registration visible at broker (`/lookup`,`/health` per mesh API), call over mesh, direct or relay path recorded; relay sees opaque only |
| C4 | — | `node-mesh.txt`: `console.json` on 9VH/84T has broker/pins/relay config (redact token); service env/flag; node online at hub `/fleet` |
| C5 | `hub-acceptance` (`C5-no-stun`) | known-limit note in `RELEASE.md`: no STUN/reflector in 2.1.0; `--mesh-stun` unset; record no false B4 claim |

## 4. D — Devices and Electron (manual, 9VH/84T; `console-retire.ps1` for D5/K)

D1–D6 are Windows real-machine checks (taskbook §7 D): installer fresh+upgrade, update.json/state,
Electron main+fallback, hub-unreachable local-first, no console anywhere, 84T `work.saisi.online`
untouched; D7 CPH offline/untouched; D8 device rollback drill (Drill B, `rollback.md`).
Evidence: `install-9vh.txt`, `install-84t.txt`, `update-9vh.txt`, `electron-9vh.md`, `local-scope.txt`,
`no-console-all.txt`, `84t.txt`, `cph.txt`, `rollback-device.txt`. `console-retire.ps1` is the
Phase K retirement tool for D5; `backup-console-host.ps1`/`restore-console-host.ps1` for D0/D8.

## 5. E — Release, verification, soak, evidence (release/docs lanes own most)

| # | Owner / tool |
|---|---|
| E1 | Release lane pointer CAS; verify `curl $ORIGIN/installers/release-canary.json` version 2.1.0, raw sha/bytes = S4, `artifactUrl` v2.1.0/canary device exe; previous 2.0.50 sha; `pointer.txt` |
| E2 | Release lane `verify-release.py` (all PASS, 22 assets or the approved 18-asset D3 fallback, hub checks, git tag/source); deploy `candidate-check.py` is the pre-pointer gate (`candidate-release.md`; per-role launcher/release keys) |
| E3 | Release lane mirror `SHA256SUMS` 22/22 (or 18/18 D3 fallback), console URL 404, v2.0.50 mirror 16/16 intact (`mirror-2.1.0.txt`); deploy read-only cross-check `mirror-pointer.py --version 2.1.0 --origin https://console.saisi.online` → `MIRROR_POINTER_OK` (pointer, leaves, READY/SHA256SUMS, inventory roles, previous 16/16, origin no-store/immutable/404; use `--roles`/`--expect-assets` only for the approved D3 6/18 fallback or D16 7/20 option) |
| E4 | Phase J soak ≥60 min (`SOAK-GREEN`: pointer stable, 2 devices 2.1.0 online, one update each, no restart loop, page meta 2.1.0, hub uptime increasing, `.bak` exists, no console) |
| E5 | Release lane `RELEASE.md` record: 22 pins (or 18 for the approved fallback), tag/source, topology, migration, rollback, known limits (no STUN), evidence paths |
| E6 | Docs/CI lanes: `git grep` live docs/scripts, doc gates, CI green, deleted console routes/scripts, `build-web.sh --check`, verifier self-tests |
| E7 | Decommission: `console-retire.ps1` output + `retire.json` (task deleted, live tree absent, archive outside live path, device/Electron preserved), vm2 no staging unit/console upstream, mirror regex pruned only after the window, `decommission-*.txt` |

## 6. F — Rollback rehearsal evidence (must exist before pointer advance)

| # | Evidence | Tool / runbook |
|---|---|---|
| F1 | `rollback-drill-A.md` | `rollback.md` §4: nginx `--to console`, `restore-console-host.ps1 -Force -Start`, verify 2.0.50, re-cutover `--to hub`, verify 2.1.0; timings/commands/outputs. If the pre-drill `hub-state.py` kit is used for re-cutover, include its dry-run + `restore --apply --force` output and archive path |
| F2 | `rollback-drill-B.md` | `rollback.md` §5: 9VH 2.1.0 → 2.0.50 Setup → coherent 2.0.50 → 2.1.0 Setup → re-verified |
| F3 | `backup-restore.md`, `verify-kit.json` | D0 restore; round-4 `backup-console-host.ps1` (export bounded audit → stop/quiesce → full backup; kit ACL hardened/verified/recorded) and `restore-console-host.ps1` (expands real `set DIR`/`%DIR%` cmd; refuses state-only kits); `verify-rollback-kit.py --require-audit` on vm2 (or native `-VerifyOnly` on 9VH, which also checks live ACL); snapshot transfer via `snapshot-receiver.py`; kit location/owner/retention and seed-holder procedure. Hub side: `hub-state.py backup`/`verify` pre-start and post-acceptance kits (`hub-state-backup-*.json`), and a restore dry-run (`restore --kit ... --force` without `--apply`) recorded |
| F4 | taskbook §8 / `RELEASE.md` corrections | fold any drill findings (paths, tasks, residue, timings) back into the runbook/record |

## 7. Fixture/self-tests (not acceptance evidence)

- `bash scripts/deploy/test-shell-tools.sh` — units/templates, install/deploy (root anchor
  render/install/refusal), mesh/nginx switch, M4a `hub-ceremony.sh` (check/init/sign/install-cert/
  bump/dry-run/refusal/rollback of role.json), exposure + acceptance positive/negative runs against
  loopback fixtures, PS static guards.
- `python3 scripts/deploy/test-python-tools.py -v` — migration (incl. root anchor checks), token
  proof, rollback-kit verifier, hub-state backup/verify/restore (live lock/root seed/tamper/stale
  cert/archive), mirror-pointer (8/22 + 6/18 D3 + historical C5e 3/12, origin, previous retention, failure
  modes), candidate check (22-asset default and 6-role/18-asset fallback fixtures, canonical sidecar
  names, per-role launcher/release key verification, skipped-signature marking).
Main's smoke-hub suite (`scripts/smoke-entry-door.sh`, `scripts/smoke-enroll-hub.sh`,
`scripts/mirror-proof-entry.sh`, via `scripts/hub-entry-fixture.sh`) drives plain-HTTP hub entries
with a public test root on a dev host; it proves the entry/enrollment doors, not the deployed host,
and is never acceptance evidence. These run on the dev host with `--fixture`/temp dirs only; their
output is never a host acceptance record. The PowerShell scripts are **not** executed on this host (no PowerShell); their `-DryRun`/
`-VerifyOnly` runs are Phase 1/Phase K on 9VH and must be recorded from there.

## 8. Evidence hygiene

No seeds, root seed content, token values (`srm_...`), operator sign-in tokens/passwords, private keys,
or token hashes in evidence/argv/stdout/logs. Scripts print counts/presence/actual JSON only; journal
evidence contains counts only. Evidence dirs `0700`, files `0600`; record commands/time/who; keep
failing runs too. Secret-bearing material (snapshot, kit, migration reports) stays in restricted
locations and is not pasted into docs/chat; cite paths and hashes.
