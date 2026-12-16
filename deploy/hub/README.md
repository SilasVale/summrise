# Hub role deployment — `vm2`, console-free 2.1.0

The hub is one `summrise-device` process on `vm2` (Linux, always-on) that opens the **hub role**:
the public entry on loopback (`127.0.0.1:7736`, TLS terminated by nginx), the in-process control
role (`control/`), the epoch subkey custody and the local runtime. It is the only control writer
after cutover; the old console on 9VH is stopped before the hub starts and never runs alongside it.

Paths and facts (see `deploy/site-values.md`): install `/opt/summrise-hub/summrise-device`, data
`/var/lib/summrise-hub`, unit `summrise-hub.service`, static mirror `/var/lib/summrise` (never the
data dir), entry `127.0.0.1:7736` with `Host: console.saisi.online`, local port `7737`, mesh relay
`SUMMRISE_MESH_RELAY=100.85.163.159:8444`.

## Files under `<data>`

| Path | Mode | Purpose |
|---|---|---|
| `role.json` | 0600 | hub role, entry bind/hosts/trusted proxy, control store dir, custody paths, root anchor, operator token path, `min_epoch` |
| `control/` | 0700 | control store (state files, `workspace.json`, `refresh.json`, `login.code`, `control.lock`); the single writer |
| `control/refresh.json` | 0600 | C5c-1 live browser refresh hashes (hash-only rows, schema `control.refresh.v1`); hub-only, written after the first sign-in, included in hub-state kits, never in the import manifest |
| `control/login.code` | 0600 | C5c-2 one-time login code (hash-only, 120 s TTL, spent on use); transient — never backed up/restored/migrated; re-mint with `summrise-device --login-link <origin> --data <data>` |
| `control/control.lock` | - | advisory lock held while the hub runs; never backed up or migrated |
| `secrets/epoch-<N>.seed` | 0600 | epoch-`N` subkey seed (never the root seed) |
| `secrets/epoch-<N>.cert.json` | 0600 | root-signed epoch certificate (7-day lifetime, renew before expiry) |
| `secrets/root.pub` | 0600 | public root anchor (64 lowercase hex) named by `control.root_public_key_file` |
| `secrets/operator.token` | 0600 | operator sign-in credential (migrated from the console); never printed |
| `identity.key` | 0600 | hub node identity (Ed25519 seed); `workspace.hub` names this node id |
| `entry-sessions.json` | 0600 | browser refresh-session hashes (the hub's own sessions) |
| `workspace/` | 0700 | the device's files root (`--files-root` default under data) |
| `events.jsonl` | 0600 | audit journal |
| `workspace-pin.json` | 0600 | persisted epoch pin, if written by a node role |
| `mesh/broker.key` | 0600 | broker TLS identity (if the broker runs on this host) |
| `import/`, `evidence/` | 0700 | console snapshot archive and reports; excluded from hub-state kits |

`role.json` (`0600`, owner `summrise`) — M4a shape with the root anchor:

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
    "subkey_key_file": "secrets/epoch-1.seed",
    "subkey_certificate_file": "secrets/epoch-1.cert.json",
    "root_public_key_file": "secrets/root.pub",
    "operator_token_file": "secrets/operator.token",
    "min_epoch": 1
  }
}
```

`entry.bind` is loopback-only; nginx owns TLS and the public port. `root_public_key_file` is
optional: when absent the compiled build pin is the anchor (a configured anchor and a real build pin
must be equal, or the hub refuses `root_anchor_mismatch`). `install-hub.sh` renders the field as
`secrets/root.pub` by default (`--root-public-key-file FILE` installs the source there; `--no-root-anchor`
omits it). `operator_token_file` is an optional relative path under `<data>` (outside `control/`)
that defaults to `secrets/operator.token`; `install-hub.sh` renders `secrets/operator.token` and
the typed sign-in reads only that file. The unit passes no secret and no role flag: the role and
all custody facts come from `role.json`.

## Lifecycle

1. **Install** (root): `scripts/deploy/install-hub.sh --check-only` → `--dry-run` → apply with the
   signed Linux hub artifact, its sha256, `--version 2.1.0`, `--min-epoch <N>` and optionally
   `--root-public-key-file <holder-pub-key-file>`. It verifies sha/sidecar, creates user/dirs, copies
   the anchor to `secrets/root.pub` (0600), writes `role.json` and the unit with
   `--release-version/--release-sha/--release-channel`, enables but **never starts** the unit.
2. **Custody** (M4a CLI; see `docs/OPERATIONS.md#the-hub-role-and-key-custody-m4a`):
   `scripts/deploy/hub-ceremony.sh --init --epoch N` on the hub (subkey seed 0600; public key only
   leaves the host), `--sign --epoch N --root-key-file <holder-seed> --subkey-public-key <hex> --out
   epoch-N.cert.json` on the holder's offline medium (never the hub), then `--install-cert --epoch N
   --cert epoch-N.cert.json` on the hub. Pre-generate epoch `N+1` the same way (cert only until the
   rotation window). The root seed never lives on the hub; `hub-ceremony.sh --check` verifies flags,
   role, anchor, modes, certificate epoch and the 7-day lifetime.
3. **Migrate**: copy the 7 present console state files into `control/` (workspace.hub unset) with
   `scripts/deploy/migrate-control-state.py import`, then run the stopped-hub
   `summrise-device --designate-hub --data /var/lib/summrise-hub` (or `import --designate-hub`)
   against the resolved root anchor and epoch-`N` certificate. See
   `deploy/runbooks/control-store-migration.md`.
4. **Start** and verify loopback health with `Host: console.saisi.online`, `ss` (only `127.0.0.1`
   on 7736/7737), no root-seed load in the journal; then `scripts/deploy/hub-acceptance.sh`.
5. **Origin switch**: `scripts/deploy/hub-nginx-switch.sh --to hub --probe-origin ...` changes only
   the active `proxy_pass` line from the 9VH console upstream to `http://127.0.0.1:7736`, backs up
   the exact vhost and rolls back on a failed `nginx -t`/reload/probe. `--to console` returns to the
   old upstream for the 2.0.50 rollback; `--restore <backup>` replays exact bytes.
6. **Mirror/pointer**: the static mirror is root-owned `/var/lib/summrise`, served by the same vhost
   snippet. `scripts/deploy/mirror-pointer.py` checks the pointer, the 8-role/22-asset leaf set (or
   the approved 6-role/18-asset D3 fallback; C5e's 3/12 is historical), `READY`/`SHA256SUMS`, the
   retained `2.0.50` directory (16/16), and optionally the origin's `no-store`/`immutable`/404
   behavior without editing anything.
7. **Backup/rollback**: `scripts/deploy/hub-state.py backup --hub-data ... --kit ...` refuses while
   `control.lock` is held by a running hub, verifies custody allowlists and the 7-day certificate,
   and writes a 0700/0600 kit with a manifest; `verify` re-checks it; `restore` is dry-run unless
   `--apply`, archives existing managed state to a sibling `<data>.pre-restore-<TS>/` and restores
   with rollback modes. `deploy-hub.sh --rollback` covers binary/unit release rollback; the 9VH
   console kit and origin rollback switch are in `deploy/runbooks/rollback.md`.
8. **Decommission 9VH** only after acceptance and soak: `console-retire.ps1 -DryRun`/`-VerifyOnly`
   then `-ConfirmRetire` (deletes the `SummriseConsole` task, moves `C:\SummriseConsole` to
   `C:\SummriseRollback\retired-<TS>\`); prune the 2.0.50 mirror directory and console/shell snippet leaves only
   after the rollback window closes (`mirror-pointer.py --previous-version ""` verifies the pruned
   state). Never run console and hub against the same origin or state.

## Secrets rules

- Never print, copy to repo/chat/log or put in argv: root seed, subkey seed, operator token, token
  hashes, private keys, refresh tokens. Scripts report presence/counts only; evidence is redacted.
- The root seed never lives on the hub; it stays with the offline holder (≥2 sealed backups). A
  root seed found under hub data stops the backup and acceptance (`B6`).
- `secrets/` and `control/` are 0700/0600 owned `summrise`; the static mirror is a separate tree.
- Subkey certificates live at most 7 days (`MAX_SUBKEY_CERT_AGE_MS`). Renew with the holder before
  expiry (`hub-ceremony.sh --sign --from-cert <old cert> ...` then `--install-cert`); a stale cert
  fails `--check`, `hub-acceptance.sh` B2 and `hub-state.py`.
