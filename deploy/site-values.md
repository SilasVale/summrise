# Deployment site values — candidate values from the 2026-12-15 measurements

No secrets in this file. Every row marked **survey** must be confirmed by the Phase 0 read-only
survey before any host change; the runbook stops on drift that changes a step.

| Name | Value | Used by | Notes |
|---|---|---|---|
| Hub host | `vm2` (Ubuntu, Linux) | all | D1/D15: operator must confirm it is the managed always-on VM |
| Hub tailnet IP | `100.85.163.159` | `exposure-audit.sh`, broker/relay binds | `console.saisi.online` A → this address; no DNS change |
| Public origin | `https://console.saisi.online` | acceptance, token proof, retire script | `Host` header for the loopback entry |
| Hub entry bind | `127.0.0.1:7736` | `role.json`, unit, nginx, acceptance | loopback HTTP only; TLS terminates at nginx |
| Hub local entry | `127.0.0.1:7737` | unit `--port`, acceptance | device default `SUMMRISE_PORT`; confirm in survey (canary installers used 18090) |
| Hub install dir | `/opt/summrise-hub` | `install-hub.sh`, `deploy-hub.sh`, units | binary, mesh binaries, `.bak-*`, `.rollback-*`; **absent at survey** (Phase C installs it) |
| Hub data dir | `/var/lib/summrise-hub` | `install-hub.sh`, role.json, migration | `control/`, `secrets/`, `mesh/`, `import/`, `evidence/`; **absent at survey** |
| Hub release facts | `--release-version 2.1.0 --release-sha <hub artifact sha256> --release-channel canary` | `packaging/linux/summrise-hub.service` (template placeholders), `install-hub.sh` render, `deploy-hub.sh` update, `hub-acceptance.sh` A2/A11 | existing `summrise-device` flags (`device/device/src/config/flags.rs:60-62`); makes `/health.version` = 2.1.0; sha = installed binary sha; never a placeholder in the installed unit; `hub-acceptance --expected-release-sha` defaults to `/opt/summrise-hub/summrise-device` sha |
| Mirror root | `/var/lib/summrise` | nginx snippet, `install-hub.sh` collision guard | **not** the hub data dir; owned `zss`; contains `channels/release-canary.json`, `releases/v2.0.50/canary` (16), `releases/v2.0.49/canary` |
| Broker | `100.85.163.159:8443` | `install-mesh-infra.sh`, workspace mesh record | TLS 1.3, Ed25519 pin; identity `/var/lib/summrise-hub/mesh/broker.key`; pin via `--print-pin` |
| Relay | `100.85.163.159:8444` | `install-mesh-infra.sh`, `Environment=SUMMRISE_MESH_RELAY` | opaque TCP; no TLS at relay; no STUN in 2.1.0 (D8) |
| Broker health | `GET https://100.85.163.159:8443/health` (`-k`) | acceptance C2 | broker serves `{v, service, status}`; pin is identity |
| nginx site | `/etc/nginx/sites-enabled/console-saisi.conf` | `hub-nginx-switch.sh`, exposure | root-owned; pre-cutover upstream `http://100.74.250.98:7736` (survey: direct 9VH console; post-cutover `127.0.0.1:7736`) |
| nginx snippet | `/etc/nginx/snippets/summrise-static-artifacts.conf` | exposure, operator | union regex while rollback window open; canonical sidecars only (extension replaced for `.exe`/`.zip`/`.json`; Linux names append) |
| TLS cert | `/home/zss/.config/dsh-tls-console/fullchain.pem` (key `key.pem`, 0600 zss) | exposure A9 | LE cert `CN=console.saisi.online`, expires **2027-02-02**; acme.sh `dns_cf`, next renew 2027-01-02T14:53:56Z, scheduler (root cron) unverified — operator confirm |
| Mirror pointer | `/var/lib/summrise/channels/release-canary.json` | candidate check, release lane | current: 2.0.50, 605 B, raw sha `c6be6109…`; never hand-edit |
| Old console host | `DESKTOP-9VH92BJ` (`100.74.250.98`) | 9VH scripts, `runbooks/rollback.md` | console task `SummriseConsole`, root **`C:\SummriseConsole`**; `run-console.cmd --data C:\SummriseConsole` — the state root is the console dir itself, there is **no** `C:\SummriseConsole\data` (survey 2026-12-16) |
| Old console exe | live bytes sha256 `bf55e3a46b720dd9623aa854e5acf8e658a560d6e5b4af2a7575d69638775303` (15,832,064 B) | `backup-console-host.ps1 -ExpectedConsoleSha256`, `restore-console-host.ps1`, `verify-rollback-kit.py` | **survey re-hash**; differs from the mirrored 2.0.50 asset (`1a9d8207…`, 16,553,472 B) |
| Old console seed | **`C:\SummriseConsole\grant.seed`** (65 B; run-console.cmd `--grant-key-file`); root custody material; one older `grant.seed.bak-24b2472b`, plus two online copies under `deploy-canary-20261125-r2\{before-stop,after-stop}\` (survey; operator decides handling) | backup/restore exclusion and holder injection | never copied into the kit; never printed; restore re-injects from holder |
| Old console state (survey) | state root `C:\SummriseConsole`: **5 of 7 allowlist files present** — `workspace.json` (`{"id","name"}` only; effective `grant_epoch` 1, Open for 1 principal), `tokens.json` (14 rows: 13 fleet/1 device, 10 expired/**4 live**, legacy no role/epoch), `devices.json` (4 rows), `codes.json` (`[]`; **0 unspent** → fresh code at B5), `connections.json` (`[]`); **absent** `join-codes.json`, `peer-revocations.json` (lazy-created; treat as empty/0); `sessions.json` / `operator.token` present (not migrated; token to custody) | backup, migration, acceptance B2/B5/B10 | absent allowlist files are empty, not drift; non-state files in the root (exe, `page/`, `installer/`, `.bak*`, `grant.seed*`, audit DBs, `console.json`, `console-token.json`, `access-jwks.json`) are **ignored** by inventory and never copied into `snapshot\data`; `tokens.json` drifts while the console runs (`last_used_ms`) → snapshot only after quiesce |
| Rollback root | `C:\SummriseRollback\2.0.50-<TS>\` | 9VH scripts, drills | full kit (`console\`, `snapshot\data\`, both manifests, audit, receipt; seed-free) or `-StateOnly` snapshot kit (no `console\`; not restorable); absent at survey |
| Acceptance device token | existing pre-cutover `srm_...` device bearer token (operator-held; **survey** where stored) | `hub-acceptance.sh --token-file`, `hub-token-proof.py` | never printed; 0600 file outside the repo (e.g. `/run/summrise/acceptance-token`) or `SUMMRISE_TOKEN` env; **not** `secrets/operator.token` (sign-in credential); remove the file after the run |
| Node 2 | `DESKTOP-84T3LIN` (`100.112.30.125`) | runbook | 2.1.0 node + Electron; its nginx/ssh-forward for `work.saisi.online` untouched |
| Node offline | `DESKTOP-CPH4KB2` (`100.79.123.140`) | runbook | offline ~30d; left untouched (D13) |
| 2.0.50 Setup for Drill B | `SummriseSetup-2.0.50-canary.exe` from `releases/v2.0.50/canary` | Drill B | retain until rollback window closes |
| Release version | `2.1.0` (canary); tag `v2.1.0` | candidate/release scripts | **default 8 roles / 22 assets**; D3 fallback **6 roles / 18 assets** = `launch,device,setup,hub,broker,relay` (only with recorded Lead approval; D16 omit-desktop 7 roles/20 assets is a separate option, not the fallback); release R1 lands the map after P1/P2/C5e |
| Release signing keys (public) | launcher key (`SUMMRISE_LAUNCHER_PUBKEY`) and release key (`SUMMRISE_RELEASE_PUBKEY`), 64-hex public keys from release evidence | `candidate-check.py --launcher-public-key/--release-public-key --release-cmd`, `deploy-hub.sh --sidecar/--release-public-key`, `install-mesh-infra.sh` | Windows artifact sidecars (`launch`,`device`,`helper`,`desktop`,`setup`) → **launcher**; Linux (`hub`,`broker`,`relay`) → **release**; `release-<v>-<ch>.json` + sidecar + `inventory.json` + sidecar → **release**; public keys are never secrets; seeds (`SUMMRISE_LAUNCHER_SEED`, `SUMMRISE_RELEASE_SEED`) are CI/holder-only and never passed to deploy tools |
| Sidecar names | canonical release convention | `candidate-check.py`, nginx snippet, runbooks | `.exe`/`.zip`/`.json` replace extension (`SummriseSetup-2.1.0-canary.sidecar.json`, `SummriseDesktop-2.1.0-canary.sidecar.json`, `release-2.1.0-canary.sidecar.json`, `inventory.sidecar.json`); extensionless Linux append (`summrise-hub-2.1.0-canary-linux-x86_64.sidecar.json`); old appended `*.exe.sidecar.json`/`*.json.sidecar.json` are rejected |
| Rollback window | recommended 30 days, minimum 7 days after soak (D20) | decommission/prune | record owner and date |

## Environment / tooling assumptions

- **Python 3** is available on `vm2` (required by `verify-release.py` and the release tools).
- **`systemctl`, `ss`, `curl`, `nginx`, `sha256sum`, `install`** are on `vm2`; `systemd-analyze` is on
  CI/dev hosts for unit tests (not needed on `vm2`).
- **`jq`** is not required by the scripts here (Python stdlib does JSON); runbook commands may use
  it where measured.
- **PowerShell 5.1** on the 9VH console host; Python 3 on 9VH is **absent** (survey: no
  `python`/`python3`/`py` on PATH), so run `verify-rollback-kit.py` on `vm2` over a restricted copy
  (or use `restore-console-host.ps1 -VerifyOnly` / `backup-console-host.ps1 -VerifyOnly` natively).
  The three `.ps1` files are static-guarded only on the dev/CI host (no PowerShell there); their
  `-DryRun`/`-VerifyOnly` runs are Phase 1/Phase K on 9VH and are not claimed executed by the test suite.
- The 9VH kit is two-step (taskbook §5.2): `backup-console-host.ps1 -ExportAuditOnly` while the console
  is running (audit export is non-disruptive; operator token read in memory), then stop the console
  (quiesce: no `summrise-console` process, no `:7736` listener; `tokens.json` drifts until then), then
  the full backup or `-StateOnly` snapshot against the same `-KitDir` (both refuse while the console is
  live). Audit route defaults to `/auth` + `/audit/export`; confirm response count/bytes in the backup
  log. Data root is parsed from `run-console.cmd --data` (`C:\SummriseConsole`) or `-DataDir`; a
  state-only snapshot copies present allowlist state files + `sessions.json`/`operator.token`/
  `console-token.json`/`audit.db*` only.
- **vm2 backups (non-disruptive, needs root; survey §7)**: back up the nginx vhost/snippet, tailnet
  login map, cloudflared config, mirror `channels/` + `releases/v2.0.50` + `releases/v2.0.49`, git HEAD
  and tags into `/var/backups/summrise-2.0.50-<TS>` (0700), plus `sha256sum` manifest, `nginx -T` and
  cert path/expiry/`stat` (do **not** copy the TLS private key or acme.sh account secrets). Commands are
  in the survey §7; `zss` has no passwordless sudo, so an operator runs them. Do not use `/mnt/build`
  for backups. The 9VH side is *not* non-disruptive for a state snapshot (needs the console stopped).
- The shell/Python tools here are deliberate tooling exceptions per `AGENTS.md` (gate/deploy scripts);
  no product runtime gains a new language.
