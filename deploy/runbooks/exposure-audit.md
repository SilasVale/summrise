# Exposure audit (A6–A9, B2 static) — after the origin switch, before publishing

`scripts/deploy/exposure-audit.sh` is the read-only exposure/ingress audit for the hub cutover.
(For the static mirror pointer and leaf set use `scripts/deploy/mirror-pointer.py`; for the hub's
M4a custody/root-anchor/certificate lifetime use `scripts/deploy/hub-ceremony.sh --check` and
`hub-acceptance.sh` B2. `exposure-audit.sh` owns listeners, nginx vhost/snippet, cert expiry, host
gate and forged-header/unauth probes.) It
runs in **deployment mode** on `vm2` (real `ss`, `ps`, `systemctl`, nginx files, origin/loopback probes
and `openssl`); there is no dry-run. It fails closed: missing inputs, unreadable nginx files, a missing
cert file, a failed probe or a fixture flag without `--fixture` is an error, never a silent skip.

Run it after Phase E (hub started, origin switched, loopback health verified) and before Phase J
(pointer advance). Re-run after any nginx/unit/firewall change. Fixture mode (`--fixture`) is for
`scripts/deploy/test-shell-tools.sh` only and its evidence is marked `mode: "fixture"` — never cite it
as acceptance evidence.

`--device-id` is a real registered device id (the fleet node the unauthenticated `POST /mcp/<id>`
probe targets). Using an unknown id can produce an anti-oracle 404 instead of 401 and fail the check.

## Run

```bash
TS=$(date -u +%Y%m%dT%H%MZ)
EV=/var/lib/summrise-hub/evidence
sudo scripts/deploy/exposure-audit.sh \
  --origin https://console.saisi.online \
  --loopback-entry http://127.0.0.1:7736 \
  --host-header console.saisi.online \
  --tailnet-ip 100.85.163.159 \
  --device-id <84-hex or 64-hex registered device id> \
  --cert-file /home/zss/.config/dsh-tls-console/fullchain.pem \
  --evidence-dir "$EV/exposure-$TS"
```

Defaults hold the site values (`deploy/site-values.md`): ports 7736/7737/8443/8444/443, nginx
`/etc/nginx/sites-enabled/console-saisi.conf`, snippet
`/etc/nginx/snippets/summrise-static-artifacts.conf`, cert path above, `--min-cert-days 30`.
Override only from the Phase 0 survey and record the drift. The live host paths/ports may be
overridden with `--nginx-config`, `--nginx-snippet`, `--cert-file`, `--entry-port`, `--local-port`,
`--broker-port`, `--relay-port`, `--proxy-port`, `--tailnet-ip`, `--host-header`.

Exit codes: `0` every executed row PASS (`EXPOSURE_OK`), `1` any FAIL (`EXPOSURE_FAIL`; see the FAIL
rows), `2` usage/config. Evidence in `--evidence-dir`: `exposure-<TS>.json` (`mode: "deployment"`,
rows, `failed`, no secrets) and `.tsv`.

## Rows and expectations

| Row | Check | PASS means |
|---|---|---|
| `A6-listener-entry` | `ss -ltnp` for :7736 | only `127.0.0.1:7736` |
| `A6-listener-local` | :7737 | only `127.0.0.1:7737` |
| `A6-listener-broker` | :8443 | only `100.85.163.159:8443` |
| `A6-listener-relay` | :8444 | only `100.85.163.159:8444` |
| `A6-listener-proxy` | :443 | only `100.85.163.159:443` (tailnet-only nginx; never `0.0.0.0`) |
| `A6-nginx-upstream` | live vhost | exactly one active `proxy_pass http://127.0.0.1:7736;`; no old console upstream on an active line; `server_name` includes the origin host; TLS cert/key present; `Host`, `X-Forwarded-User $tailnet_login`, `X-Forwarded-Proto` pass-through; `proxy_buffering off`; `gzip off` |
| `B2-nginx-snippet` | live mirror snippet | leaf union (console/shell + launch/device/helper/desktop/hub/broker/relay + `SummriseSetup`; pointer `release-canary.json`) with canonical sidecar names (extension replaced for `.exe`/`.zip`/`.json` — `SummriseSetup-<v>-<ch>.sidecar.json`, `SummriseDesktop-<v>-<ch>.sidecar.json`, `release-<v>-<ch>.sidecar.json`, `inventory.sidecar.json`; Linux names append — `summrise-hub-<v>-<ch>-linux-x86_64.sidecar.json`; old appended `*.exe.sidecar.json`/`*.json.sidecar.json` not matched), `immutable`, GET/HEAD only, `autoindex off`, `disable_symlinks`, `/installers/` 404 fallback, mirror root `/var/lib/summrise/`; never `/var/lib/summrise-hub`. The final v2.1.0 leaf set is **8 roles/22 assets** (helper rev-9, Linux `hub`/`broker`/`relay`); the old `console|shell` leaves stay in the union only while the v2.0.50 rollback window is open (C5e deleted the console from the repo) and are pruned in Phase K |
| `A6-no-console` | `ps` + `systemctl list-units --all --type=service` | no `summrise-console*` process and no console/staging unit; C5e deleted the console crate and `summrise-console-staging.service` from the repo, so a live console/staging unit on the host is leftover from the 2.0.50 deployment (Phase K removes it) |
| `A7-host-gate` | `Host: evil.example` to loopback entry `/` | 421 |
| `A7-origin-fleet-no-session` | origin `/fleet` without a session | 401 (not 200, not 404) |
| `A7-forged-header` | origin `/fleet` with `X-Forwarded-User: attacker`, no session | 401/403 — never 200 (nginx overwrites the header; no header login) |
| `A8-unauth-mcp` | `POST /mcp/<device-id>` with `{}` and no bearer | 401/403 — never 200/2xx |
| `A7-direct-nonloopback` | `curl` to `100.85.163.159:7736` and `:7737` from `vm2` | connection refused; any HTTP status fails |
| `A9-cert` | `openssl x509 -enddate` on the cert | expiry ≥ 30 days; records days + expiry date |

Notes on what the script does **not** prove:

- **A5 (9VH console absent)** is not part of this audit: run it on 9VH (`schtasks`, `Get-Service`,
  `Get-Process`, `Test-Path`, direct `curl http://100.74.250.98:7736/`) and after retirement
  `console-retire.ps1`; record `no-console-9vh.txt`.
- The direct tailnet probe is from `vm2` to its own tailnet IP; additionally probe from a **second
  tailnet host** (`curl --max-time 5 http://100.85.163.159:7736/` and `:7737` must fail) and record
  that output — it is not automated here.
- The audit checks the cert expiry, not the renewal mechanism or TLS protocol/ciphers. Record the
  renewal mechanism (timer/certbot/manual) and cert paths in `cert.txt` (survey B-12); if it is
  unknown at cutover, record that as a known gap and set a follow-up owner/date — do not assume
  auto-renewal. **Survey 2026-12-16: the scheduler is ABSENT** (root/zss crontabs empty, no
  `/etc/cron.d` acme entry, no `~/.acme.sh/*.cron`, no systemd timer; `Le_ReloadCmd`=`sudo -n systemctl
  reload nginx` fails for zss); cert expires 2027-02-02, next renew 2027-01-02T14:53:56Z. The operator
  must install a root cron/timer doing acme renewal + reload before cutover (not a deploy-script
  change), and record owner/date in `cert.txt`.
- It verifies the *active* config files on `vm2`; it does not scan the public internet or tailnet ACLs.
  Rely on the tailnet-only binds plus a from-outside-tailnet check recorded in `exposure.txt`.
- The `--tailnet-ip`/port/probe expectations are site values; if the survey finds a different bind
  address (e.g. nginx on `0.0.0.0:443` or IPv6), STOP and update the parameter/template in one commit
  after confirming the exposure decision — do not run the audit with widened expectations silently.

## Handling failures

- Any FAIL: **do not advance the pointer**; fix the config/bind/listener/cert and re-run. Keep the
  failing evidence JSON. For a legacy console listener/process: stop/remove it (Phase E/F/K) before
  re-running.
- `A6-nginx-upstream`/`B2-nginx-snippet` failure after `hub-nginx-switch.sh`: inspect the switch
  backup, restore with `hub-nginx-switch.sh --restore <backup>`, and re-apply only after `nginx -t`.
- `A9-cert` failure: renew (per the survey mechanism) before publishing; record the new expiry.
- The fixture tests in `scripts/deploy/test-shell-tools.sh` exercise the good path, cert expiry, and a
  negative run (wildcard bind, console process/unit, old upstream, snippet drift, ignored Host,
  forged-header acceptance, 200 on unauth MCP); they also compile the snippet's union regex and assert
  the canonical sidecar names match while old appended suffixes are rejected. They prove the checks
  trip; they are not host evidence.

## Evidence

`exposure-<TS>.json` + `.tsv` (`mode: deployment`, all rows PASS), plus manual `no-console-9vh.txt`,
second-tailnet-host probe output and `cert.txt` (renewal mechanism). Record the evidence directory in
the acceptance matrix A6/A7/A8/A9 and in `RELEASE.md`.
