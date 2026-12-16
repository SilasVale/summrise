# nginx templates for the hub cutover

These files are **review mirrors and policy**, not drop-in replacements:

- `console-saisi.conf.template` — the public origin vhost (measured on `vm2` 2026-12-15). The
  cutover changes one line: `proxy_pass http://100.74.250.98:7736;` → `proxy_pass http://127.0.0.1:7736;`.
  The live file `/etc/nginx/sites-enabled/console-saisi.conf` is root-owned and stays the source of
  truth; Phase 0 survey copies it and the operator diffs it against this template. Apply the
  upstream flip with `scripts/deploy/hub-nginx-switch.sh`, which backs up, edits only the unique
  `proxy_pass` line, diffs, runs `nginx -t` and reloads (never restarts DSH/cloudflared).
- `summrise-static-artifacts.conf.template` — the static release-mirror policy and the **union**
  exact-leaf list. The live snippet is `/etc/nginx/snippets/summrise-static-artifacts.conf`; its
  directive layout is authoritative. During the rollback window it must serve both the old
  `console|shell` leaves (for v2.0.49/v2.0.50 rollback) and the v2.1.0 leaves
  (`helper|desktop|hub|broker|relay` + fixed leaves; final R1 set = 8 roles/22 assets, helper rev-9,
  Linux `hub`/`broker`/`relay`). C5e deleted the console from the repo, so the old leaves exist in
  the union only for the rollback window; prune old names and directories only after
  the rollback window closes (D11/D20), recording the date.
- **Canonical sidecar names** (release convention; `candidate-check.py` enforces the same):
  extension-bearing leaves replace the extension (`SummriseSetup-<v>-<ch>.sidecar.json`,
  `SummriseDesktop-<v>-<ch>.sidecar.json`, `release-<v>-<ch>.sidecar.json`,
  `inventory.sidecar.json`; Windows `.exe` → `<stem>.sidecar.json`), and extensionless Linux
  leaves append (`summrise-hub-<v>-<ch>-linux-x86_64.sidecar.json`). The union regex accepts
  exactly these and **rejects** the old appended names (`*.exe.sidecar.json`, `*.json.sidecar.json`)
  and mixed Linux/`.exe` shapes; `scripts/deploy/test-shell-tools.sh` compiles the regex to verify
  both directions.
- **Do not touch** `home-saisi.conf`, `cloudflared` ingress, `work.saisi.online` on `84T3LIN`,
  DSH, docker or pm2. The mirror snippet is the only other nginx file changed besides the one
  upstream line; `scripts/deploy/exposure-audit.sh` checks the live snippet and vhost and
  `deploy/runbooks/exposure-audit.md` records the evidence.

The checked-in templates are validated by `scripts/deploy/test-shell-tools.sh` (upstream line,
union role names + canonical sidecar regex, GET/HEAD, immutable, autoindex off, disable_symlinks,
404 fallback, no TLS/cert fields on the hub entry, no `0.0.0.0` hub upstream).
