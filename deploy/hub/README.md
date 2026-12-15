# Hub data layout, role file and custody (deployment contract)

The hub is **one** `summrise-device` process under systemd. Its role and paths come from a private
operator-written `<data>/role.json`; absent = node. This file records the deployment layout the
tooling in `scripts/deploy/` assumes and marks what must be re-verified against landed code.

## Layout on `vm2`

| Path | Owner / mode | Contents |
|---|---|---|
| `/opt/summrise-hub/summrise-device` | root:root 0755 | verified signed hub binary (Linux build of `summrise-device`); `.bak-<prev>` kept by `deploy-hub.sh` |
| `/opt/summrise-hub/summrise-broker`, `summrise-relay` | root:root 0755 | verified signed mesh binaries (installed by `install-mesh-infra.sh`) |
| `/var/lib/summrise-hub` | `summrise:summrise` 0700 | hub data root (`--data`) |
| `/var/lib/summrise-hub/role.json` | `summrise:summrise` 0600 | hub role; written by `install-hub.sh` from `deploy/hub/role.json.template` or copied with `--role-json` |
| `/var/lib/summrise-hub/control/` | `summrise:summrise` 0700 (files 0600) | **only** the 7 migrated state files (`workspace.json`, `tokens.json`, `devices.json`, `codes.json`, `join-codes.json`, `connections.json`, `peer-revocations.json`) + `control.lock` |
| `/var/lib/summrise-hub/secrets/` | `summrise:summrise` 0700 | `epoch-<N>.seed` (0600), `epoch-<N>.cert.json` (0600 or 0640 public cert), `operator.token` (0600); never in git, logs, chat or argv |
| `/var/lib/summrise-hub/mesh/` | `summrise:summrise` 0700 | `broker.key` (0600, Ed25519 identity; the pin is public) |
| `/var/lib/summrise-hub/import/` | `summrise:summrise` 0700 | read-only console snapshot `console-2.0.50-<TS>/` while migrating; archived after cutover |
| `/var/lib/summrise-hub/evidence/` | `summrise:summrise` 0700 | migration/acceptance/deploy evidence; never contains token/seed values |

`/var/lib/summrise` is the **static release mirror root** and must never be the hub data dir or
inside it; `install-hub.sh` refuses that collision.

## `role.json`

`deploy/hub/role.json.template` is rendered by `install-hub.sh --render-role-json` /
`--role-json`. The deployment values chosen here (Lead-approved, to be re-verified against the
landed hub-role / M3b / M4 config contract):

```json
{
  "role": "hub",
  "entry": {
    "bind": "127.0.0.1:7736",
    "allowed_hosts": ["console.saisi.online"],
    "trusted_proxy": "127.0.0.1"
  },
  "control": {
    "store_dir": "control",
    "subkey_key_file": "secrets/epoch-<N>.seed",
    "subkey_certificate_file": "secrets/epoch-<N>.cert.json",
    "min_epoch": "<N>"
  }
}
```

- `entry.bind` **must be loopback**; the reverse proxy owns TLS (no TLS fields on the entry).
  `127.0.0.1:7736` keeps the vhost change to one upstream line; `7737` is the local entry port
  (`--port 7737` on the unit), where the page shows local scope.
- `control.store_dir` is relative to `<data>` (`control`). Custody lives **outside** the store in
  `secrets/` so `migrate-control-state.py` can copy into an empty `control/` first and the hub
  still works; if landed code requires `control/subkey.seed` etc., either move custody paths after
  import or adjust in one commit (see `deploy/interfaces-pending.md` B-2).
- **Root anchor:** the hub-role design says the root anchor is the build pin (M4a re-points it);
  no root anchor appears in this template. If M4a lands a root-public-key config flag or file
  field, `migrate-control-state.py --role-json`/`install-hub.sh --root-public-key-file` records it
  and the unit's `ExecStart` gains the flag **only** when the landed CLI requires it (B-1/B-3).
- **`operator.token`:** the hub's typed sign-in credential/config secret (not a client `srm_`
  token; never a control-store file). Proposed location `secrets/operator.token`; if landed
  config names a different path/field, pass it explicitly. Never printed, never in argv.
- **Unit release facts (`/health.version`):** the hub has no launcher, so the unit passes the
  existing `summrise-device` flags `--release-version <v> --release-sha <hub artifact sha>
  --release-channel <canary|stable>`; `/health.version` then reports the release version (2.1.0).
  `packaging/linux/summrise-hub.service` is a template for those three placeholders (plus paths,
  user/group, port, relay, optional root key). `install-hub.sh` renders it; `deploy-hub.sh` updates
  the installed unit in place on deploy/rollback and keeps `<unit>.bak-<prev>` alongside the binary
  backup; `hub-acceptance.sh` A11 unit-scan asserts the flags and absence of `__RELEASE_*__`.
  Never install the raw template.
- **Control-store names (B-5):** migration currently copies the 7 console-shape files
  (`workspace.json`, `tokens.json`, `devices.json`, `codes.json`, `join-codes.json`,
  `connections.json`, `peer-revocations.json`) into `control/`. Lead ruling: M3b lands those names;
  do not migrate through M3a's narrowed `control-*.json` names; re-verify B-5 after M3b lands.

## Ordering (migration before first start)

1. `install-hub.sh` installs binary/dirs/unit/role.json and enables (not starts) the unit.
2. Custody files are placed under `secrets/` (0600, holder ceremony per C5b-M4).
3. `migrate-control-state.py` copies the 7 console state files into `control/` with `workspace.hub`
   still unset, then runs `summrise-device --designate-hub --data /var/lib/summrise-hub` (service
   stopped) to bind `workspace.hub`, self-enroll the hub's own node row and pin.
4. `systemctl enable --now summrise-hub`; verify loopback health (`Host: console.saisi.online`) and
   the journal (no root-seed load).
5. Existing-token proof against loopback then the origin (`scripts/deploy/hub-token-proof.py`).

`migrate-control-state.py --hub-node-id` (transform-set `hub`) exists only as a fixture/dry-run/
recovery option; production uses `--designate-hub` (Lead decision, B-1).

## Secrets rules

- Never print, copy to repo/chat/log or put in argv: root seed, subkey seed, operator token,
  token hashes, private keys. Scripts read from files/env and report only presence/counts.
- The root seed never lives on the hub; it stays with the offline holder (≥2 sealed backups).
- Evidence is redacted; `control/` and `secrets/` are 0700/0600 owned `summrise`.
