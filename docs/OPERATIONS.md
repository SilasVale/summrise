# Operations

The runbook index and the everyday commands: build it, test it, install it, update it, onboard a
machine, cut a release. Each heavier operation has its own document, listed at the end. This page
was moved out of `README.md` so the README can stay a product front page.

## Build and test

Rust 1.98.1 (`rust-toolchain.toml`).

```bash
scripts/check.sh              # the device job's single-line cargo and ./scripts/* steps, read out of ci.yml
scripts/check.sh --fast       # skip the cargo test run and the smokes; the other gates still run
scripts/check.sh --windows    # also cross-compile the Windows target (needs cargo-xwin)
```

Windows is the target: the lifecycle suite only runs there (`ci.yml`'s `device-windows` job), and a
Linux `cargo test` proves the portable half. `--windows` compiles the Windows-only paths from Linux;
it proves they build, not that they pass. The separate `macos smoke` workflow
(`.github/workflows/macos-smoke.yml`) also carries a provisional `device-macos` job
(`continue-on-error: true`): it reports macOS smoke evidence without blocking a merge.

The page is **React 19** (`device/console-page/web`). Vite builds it into one self-contained HTML
file; `summrise-console-page` embeds that file with `include_str!` as a static role, and the **device
entry** serves it (`/` and `/app`, plus the brand assets and the entry's `/events` stream). C5e
deleted the console crate: it served no page (every page-shaped path was a closed 404 there,
C5c-3), and its `/installer*` rows are closed 404s at the entry now. `GET /next`
is the entry's login-code route (the entry forwards a `?code=` query on `/` to it); the hub control
role spends the code and mints the entry assertion through its `auth.exchange` seam, and
`summrise-device --login-link <entry-origin> --data <hub-data>` mints `<hub-data>/control/login.code`
(hash-only, two-minute TTL) and prints the ready-to-open entry URL. The retired console had no
`--login-link` mode (C5c-5 removed it): its old `<data>/login.code` is never read or migrated, and
any code it left expires within two minutes. Sign in with the typed operator token or the printed link.
The maud pages behind the old console shim were deleted on 2026-11-04. There is no Node at runtime.

```bash
cd device/console-page/web
npm ci && npm run typecheck && npm test && npm run build
cd ../../..
scripts/build-web.sh --check     # fail when the committed dist is stale
```

CI's `console-web` job runs the typecheck, the jsdom suite (a blocking gate, guarded by the
test-guard classification test), the freshness check and the browser gate. The browser gate needs
more than the page's `npm ci`: install what CI installs first
(`cd tools/playwright && npm ci && npx playwright install --with-deps chromium`). The Rust suite
covers logic and the token contract.

A page PR that is dirty only in `dist/index.html`: `scripts/refresh-console-dist.sh --worktree <worktree> --push` merges main, rebuilds the page once, verifies the committed page is the build output (running `--check` only when it differs) and pushes (a real run refuses a dirty worktree or any conflict beyond `dist`; `--dry-run` reports dirtiness instead of refusing).

The public page is plain static assets, checked without dependencies:

```bash
node landing/check.mjs
```

It refuses a translation that exists on only one side, a broken anchor, a missing asset, a contrast
pair under WCAG AA, and a social card that is not 1200×630. CI's `landing` job runs the same check
and `scripts/layout-gate.mjs` on the page.

## The Electron desktop host (P2)

The one desktop shell is the Electron app in `device/desktop-electron` (`SummriseDesktop.exe`, with
its pinned Electron/Chromium; no WebView2 requirement). The old Rust desktop shell and its
window-only fallback are gone. Its unit suite runs on Node builtins and needs no Electron binary:

```bash
cd device/desktop-electron
npm ci && npm run typecheck && npm test   # npm test runs build:js first (pretest)
```

CI's `desktop-electron` job runs the same steps. `npm run build:js` emits `src/*.js` beside the
hand-written JS; those generated files are gitignored and never committed.

**Payload build and version injection.** The installer and canary publisher build, face and prove
the payload before `makensis`; the committed `package.json` keeps its `0.2.0` placeholder and the
release version is injected without editing it:

```bash
cd device/desktop-electron
npm ci
npm run typecheck
npm test
npm run build:js
npm run dist -- --win dir -c.win.signAndEditExecutable=false -c.extraMetadata.version="$VERSION"
node scripts/pe-face.mjs --exe dist/win-unpacked/SummriseDesktop.exe --icon icon.ico --version "$VERSION"
node scripts/probe-pe-face.mjs --exe dist/win-unpacked/SummriseDesktop.exe --icon icon.ico --version "$VERSION.0"
python scripts/check-windows-versioninfo.py --expect "$VERSION.0" dist/win-unpacked/SummriseDesktop.exe
```

`extraMetadata` is deep-merged into the packaged `package.json`, so the asar's version (and
`app.getVersion()`) is `$VERSION`; `pe-face` writes the PE `FileVersion`/`ProductVersion`
`$VERSION.0` and the brand icon. Both CI and `publish-canary.bash` verify the asar carries
`package.json` at `$VERSION` and the required `src/*.js` files before use. Signing is **after**
pe-face only: never sign an unfaced `SummriseDesktop.exe`. `installer.yml` does all of this in its
`build the Electron payload` and `sign the payload exes` steps, then passes
`-DDESKTOP_SOURCE=<dist/win-unpacked>` to `makensis`; it also proves the three negative cases
(missing helper, missing `-DDESKTOP_SOURCE`, missing payload directory). `publish-canary.bash`
requires Node, npm and Python and builds the same payload for a canary.

**Install, autostart, uninstall.** The installer's durable autostart is
`HKLM\Software\Microsoft\Windows\CurrentVersion\Run\SummriseShell` =
`"<install>\desktop\SummriseDesktop.exe"` (zero arguments; the window shows at launch unless
`SUMMRISE_START_VISIBLE=0`). The shortcut targets are the same executable, zero arguments, with the
desktop directory as working directory. A same-root install replaces `desktop\` as a whole after
stopping `SummriseDesktop.exe` and `summrise-helper.exe` and proving both images are released; it
grants `BUILTIN\Users` RX on the tree before writing Run/shortcuts. `SummriseShellStart` is a
one-shot task that is deleted on every path; the old `SummriseDesktop` task and Run value are
removed at install (a failed task delete aborts as a refusal to create a second owner). The launcher
`--start-shell` starts the desktop app and does **not** start the helper; the Electron host owns it
(`summrise-helper.exe`, parent-pinned, `Local\SummriseShell` lease). The launcher no longer starts
any helper itself. Install and uninstall both defensively delete a stale Rust shell executable from
an older release, and no release ships one. Uninstall stops desktop/helper, deletes the flat
binaries and `desktop\`, removes all four tasks plus the relay task and the Run values, and
(silent uninstall) keeps the data directory.

**Hub origin and local entry.** Precedence, highest first: `--hub-origin` argv (acceptance/debug
only; Run/shortcuts pass none) > `SUMMRISE_HUB_ORIGIN` env (an empty value means explicitly no hub)
> the local entry's `GET /session` `hub_origin` (authoritative once the local answer arrives; an
invalid value fails closed to local) > `<install>\etc\hub-origin.txt` (one origin, operator-written;
no installer writes it) > the product default `https://console.saisi.online/`. The main window
loads the hub origin when `GET <hub>/health` answers HTTP 2xx with a JSON object (2.5 s bound, no
credentials), else the local entry `http://127.0.0.1:<port>/` (port: `SUMMRISE_PORT` >
`<data>\device.port` > `etc\config.yaml server.port` > 7737), else the offline page. Navigation
outside the admitted entry pages (hub `/`, `/app`, `/next`; local `/`, `/app`) is snapped back and a
failed hub load falls back to local; see `device/desktop-electron/README.md`.

**Window state and start mode.** The Electron host persists window position/size, maximized and
per-origin zoom in `%LOCALAPPDATA%\Summrise\desktop-window.json` (not the device's window
state). A missing, unreadable or wrong-version file falls back to a centred 1200×800 window;
`SUMMRISE_WINDOW_STATE=0` disables persistence. Closing the window hides to the tray in either
mode. `SUMMRISE_START_VISIBLE=0` restores tray-first start; the default shows the window.

**CLI checks and diagnostics.** `SummriseDesktop.exe --self-check` prints one JSON document on
stdout and exits with its verdict; it needs no window and works in session 0. Its items include
`install-root`, `app-payload`, `executable`, `hub-origin`, `local-entry`, `entry-target`, the hub
tripwire items (required only when a hub origin is configured), `helper-payload` and `session`
(no `shell-payload`: the Rust shell payload retired in P2). `SummriseDesktop.exe --check-window`
is the installer smoke: session 0 refuses with exit 2 and a named session line; an interactive
session builds a visible window on the local entry (never the hub, never the window state) and
logs `window and view built`, exit 0. **Never judge the Electron host by `shell.log`** — it writes
none; `%LOCALAPPDATA%\Summrise\shell.log` is the helper's note log, not the host's. Tray
"Diagnostics" shows the hub origin, local entry and desktop data folder (no credentials). The
setup only logs the WebView2 runtime state as information; the host carries its own Chromium and
requires no WebView2.

## Install (from a release)

A release carries the installer, the app binary and the signed release document:

| Asset | For |
|---|---|
| `SummriseSetup-<version>-<channel>.exe` | installing on a Windows machine |
| `summrise-device-<version>.exe` | the updater's artifact (a device fetches it, not a human) |
| `release-<version>.json` | the signed document the updater verifies |
| `SHA256SUMS` | checking what you downloaded |

Since 2.0.0 the installer name includes the channel; older releases used the unqualified
`SummriseSetup-<version>.exe`. The version is whatever `release-canary.json` reports — at 2.0.50 the
example asset is `SummriseSetup-2.0.50-canary.exe` (see `docs/RELEASE.md` for the latest published release).

```bat
:: interactive, or silent into a chosen directory (/D= must be last and unquoted)
SummriseSetup-<version>-<channel>.exe /S /D=C:\SummriseInstall

:: verify — <port> is the value in <data>\device.port (18090 on published canary builds)
curl http://127.0.0.1:<port>/api/health
summrise-launch.exe --self-check C:\SummriseInstall --data C:\ProgramData\Summrise
"C:\SummriseInstall\desktop\SummriseDesktop.exe" --self-check
```

P2 installs the Electron desktop payload at `<install>\desktop\SummriseDesktop.exe` (+`resources\app.asar`,
+ the helper `summrise-helper.exe`); `SummriseShell` in `HKLM\...\Run` and both common shortcuts
start the desktop executable with zero arguments. No Rust shell binary is installed. The
Electron `--self-check` outputs one JSON document; see "The Electron desktop host (P2)" above for
its items and for the session rules of `--check-window`.

Defaults: install `%ProgramFiles%\Summrise`, data `%ProgramData%\Summrise`, service
`SummriseLaunch`. **Port:** published canary devices listen on `127.0.0.1:18090` — read the live
value from `<data>\device.port`. `18080` was the pre-1.3/legacy-installer default and is refused on
those builds, where it would collide with the pre-1.3 agent. Uninstall from Add/Remove Programs or
`uninstall.exe /S`; it removes the service and asks about the data directory only when interactive.

A device updates itself once it is given a source, and never without a verified document:

```bat
summrise-device.exe --set-update-source <document-url> --channel canary --interval 21600 ^
    --data C:\ProgramData\Summrise
```

`--allow-plaintext` is needed only for a plain-http mirror on a trusted tunnel; a device applies a
release only after checking the signature, the artifact's SHA-256, the channel and the revocation
list, and the supervisor rolls back to the previous generation if the new one fails its health probe.

## Onboarding a machine

The page's **Machines → Add a machine** mints a one-time code for this machine (it works once,
for 15 minutes) and prints the command. Either path spends that code once and writes the deployment
link `console.json` (hub origin and mesh facts) and the boot credential `console-token.json` under
the data directory. The running app reads the credential directly at boot (S5 P4 retired the
console link).

- **From the machine's local page (a person at the machine).** Open `http://127.0.0.1:<port>/` on the
  device, where `<port>` is the value in `<data>\device.port` (`18090` on the published canary
  builds; `18080` was the legacy pre-1.3 default). In the page go to **Device → Machine → Enrol
  this machine**, paste the hub entry URL and the one-time code, then press **Enroll**. The page is
  served on loopback only and carries a per-boot token the endpoint requires, so enrollment needs
  no command line and no login. Tick **Replace an existing enrollment** only to rotate this
  machine's token: the old token stops working. On a supervised install, a successful enrollment
  asks the launcher to restart the app and the page says so.
- **From a command line:**

  ```bat
  summrise-device.exe --enroll <hub-entry-url> <code> --data C:\ProgramData\Summrise
  ```

  Add `--force` to replace an existing registration, and `--allow-plaintext` only for a hub entry on
  a trusted plaintext tunnel. `--data` defaults to the running executable's parent plus `data`,
  which on an installed binary is **not** the service's store — so pass
  `--data C:\ProgramData\Summrise`, as above. After command-line enrollment, restart the
  `SummriseLaunch` service yourself.

The machine appears online in **Machines** when it joins the hub's mesh. Choosing it opens
**Device → Terminal**.

## The mesh broker's key: provisioning and rotation

A client trusts the mesh broker by pinning its Ed25519 public key - there is no CA fallback. The
pin is a deployment fact: read it from the broker's identity file, never from the network on first
contact. The workspace record in `workspace.json` is the one provisioning source: an admin writes
it once, and every device enrolled afterwards receives it.

### Provisioning a workspace

1. Mint the broker identity once, on the broker host. It prints the pin and writes the key 0600; a
   second mint refuses rather than overwrite:

   ```bash
   summrise-broker --init-identity <data>/broker.key     # prints: pin <64 hex>
   ```

2. Start the broker with TLS. `stdout` is the address it serves on; `stderr` repeats the pin:

   ```bash
   summrise-broker --bind <addr:port> --tls-identity <data>/broker.key
   summrise-broker --print-pin --tls-identity <data>/broker.key   # the pin, any time
   ```

3. Write the workspace record once, with the hub **stopped** (the 2.1.0 supported operator path;
   the old console admin-session `curl` to `127.0.0.1:19000` has no mesh route any more):

   ```bash
   PIN="$(summrise-broker --print-pin --tls-identity /var/lib/summrise-hub/mesh/broker.key \
     | grep -Eo '[0-9a-f]{64}' | head -n 1)"
   sudo -u summrise scripts/deploy/hub-ceremony.sh \
     --hub-data /var/lib/summrise-hub --role-json /var/lib/summrise-hub/role.json \
     --device-binary /opt/summrise-hub/summrise-device --user summrise \
     --set-mesh --broker https://100.85.163.159:8443 --pin "$PIN"
   ```

   This runs the offline `summrise-device --set-workspace-mesh` one-shot: it takes `control.lock`
   (a running hub refuses `hub_store_locked`), requires the hub-bound store, validates the record
   through `Workspace::set_mesh` (the mesh crate's policy: 1-2 pins for this path, distinct
   Ed25519 keys; `https` needs a pin; `http` is accepted only for a loopback/private address,
   never a public one and never with a pin), persists `workspace.json` atomically and writes one
   `workspace.mesh` audit row naming the broker origin and pin count, never a pin value. No root
   anchor or subkey chain is required. Migration is import-only — `migrate-control-state.py`
   preserves a source `mesh` record or its absence and never synthesizes one; the real 9VH source
   has none. Never hand-edit `workspace.json`; full sequence and refusal codes are in "Setting the
   workspace mesh record (B-7)" above.

   The control admin API still exists for page/assertion clients: `GET /workspace/mesh` (any
   member) answers `{configured, broker, pins}`; `POST /workspace/mesh` (entry-asserted admin, body
   `{"broker":"...","pins":["<64 hex>"]}`) writes the record and `DELETE /workspace/mesh` clears it,
   each writing the same `workspace.mesh` audit row. `pins` has 0-2 entries there (the API accepts
   an empty set only for plaintext loopback/private brokers; the offline CLI requires 1-2 pins).

4. Read it back: `hub-acceptance.sh` C1 runs `summrise-broker --print-pin`, requires the printed
   pin in `mesh.pins` and `mesh.broker` equal to the expected broker URL; `--set-mesh` also verifies
   `workspace.json` and prints the public broker/pins. `GET /workspace/mesh` answers
   `{configured, broker, pins}` to an authenticated member.

5. Enroll each device. The registration answer carries the record, and `--enroll` merges it into
   `<data>\console.json` (`mesh_broker`, `mesh_broker_pin`, `mesh_broker_pin_next`) with the same
   owner-only atomic write as the boot credential:

   ```bat
   summrise-device.exe --enroll <hub-entry-url> <code> --data <data>
   ```

   A device enrolled before the record existed keeps its file: re-enroll with `--force`, or edit
   `console.json` by hand. A delivery with no pins removes a stale `mesh_broker_pin`/`_pin_next`
   (a leftover pin beside a plaintext broker would make the app refuse to start).

6. Verify per host - there is no fleet-wide configuration read this round. On the hub,
   `hub-acceptance.sh` C1 is the authoritative record check and the broker's `/health` + `mesh`
   readiness routes report the mesh view; on a device, read `<data>\console.json`; the app
   validates the pair at startup and refuses a pin/broker mismatch, so a running app is the check.

### Planned rotation (no node stranded)

The pin set is the rotation mechanism: a client accepts the primary **and** the next pin, while the
broker presents exactly one identity at a time.

1. Mint the next identity without using it; note its pin:

   ```bash
   summrise-broker --init-identity <data>/broker.next.key
   ```

2. Trust both pins, then update every node until each client trusts both (hub stopped for the
   offline record write; an entry-asserted admin client may instead `POST /workspace/mesh`):

   ```bash
   sudo -u summrise scripts/deploy/hub-ceremony.sh \
     --hub-data /var/lib/summrise-hub --role-json /var/lib/summrise-hub/role.json \
     --device-binary /opt/summrise-hub/summrise-device --user summrise \
     --set-mesh --broker https://broker.example:8443 --pin "<old>" --pin "<new>"
   ```

   Verify per host (step 6): a node still on the old pin alone has not been updated.

3. Swap the identity and restart the broker. Clients that trusted both accept the new identity
   through `pin_next`:

   ```bash
   mv <data>/broker.key <data>/broker.old.key
   mv <data>/broker.next.key <data>/broker.key
   summrise-broker --bind <addr:port> --tls-identity <data>/broker.key
   ```

4. Drop the old pin in the record, then promote/drop it on the nodes (re-enroll `--force` or edit
   `console.json`):

   ```bash
   sudo -u summrise scripts/deploy/hub-ceremony.sh \
     --hub-data /var/lib/summrise-hub --role-json /var/lib/summrise-hub/role.json \
     --device-binary /opt/summrise-hub/summrise-device --user summrise \
     --set-mesh --broker https://broker.example:8443 --pin "<new>"
   ```

5. Delete the old identity file once no node lists it.

### Compromise: rotate now, reconnect after

If the broker key may be known to someone else, do not wait for every node. Swap the identity,
restart the broker, write the new pin to the record (hub stopped, `--set-mesh --pin "<new>"`, or an
entry-asserted admin `POST /workspace/mesh`) and update nodes as fast as you can. Broker connections
fail until a node is updated; peer mesh connections keep working (peer QUIC pins are independent of
the broker pin).

### A node that was missed

- It trusts only the old pin: broker lookups fail (it cannot find peers), existing peer
  connections are unaffected.
- While the old pin is still in the record, it reconnects as soon as the broker presents the old
  identity - which is why step 4 waits.
- Otherwise re-enroll it (`--force`) or edit its `console.json` when it is reachable.

`workspace.json` is written whole: an older 2.0.x console ignores the `mesh` object on read but drops it
on its next write, so keep a copy before downgrading. `hub-ceremony.sh --clear-mesh` (offline, hub
stopped) or `DELETE /workspace/mesh` clears the record; devices keep the last written
`console.json` until an operator edits it.

### Rolling back to plaintext-loopback

`https://` is additive: the plaintext path is still the default, so a rollback returns the broker
hop to the loopback/tailnet boundary the bind guard already enforces. Peer-to-peer security is
unchanged (the QUIC peer pins are untouched); only the broker hop changes.

1. Stop the app and the launcher service: `taskkill /F /IM summrise-device.exe` and
   `Stop-Service SummriseLaunch` (or the hub entry's equivalent), so no process re-reads
   `console.json` while it is being rewritten.
2. Rewrite `<data>\console.json`: set `mesh_broker` to `http://127.0.0.1:<port>` and remove
   `mesh_broker_pin`, `mesh_broker_pin_next` and `mesh_broker_allow_insecure`. **This step is
   required before an older binary starts**: the old device and launcher refuse unknown fields
   (`deny_unknown_fields`), and the old client refuses `https://` anyway.
3. Start the broker without TLS: `summrise-broker --bind 127.0.0.1:<port>`. The bind guard
   accepts loopback unchanged; a public bind is refused again unless `--allow-public-bind` (a
   plaintext control plane behind an explicitly accepted terminator).
4. Install the previous binaries. No credential rotates: the pin is public and the broker
   identity file is not read by the plaintext path.
5. Verify at the hub entry: `GET /mesh` reports the broker and `GET /fleet/<device-id>/mesh`
   answers.
6. If `workspace.json` holds a `mesh` record, keep a copy before downgrading: an older 2.0.x console
   ignores it on read but drops it on its next persist. `hub-ceremony.sh --clear-mesh` (hub
   stopped) or `DELETE /workspace/mesh` clears it deliberately.

## The audit log and its rotation

The hub entry's audit is **one record, not a set of rotated files**: `<data>/audit.db` (SQLite,
through `summrise-record`), one row per authenticated action, with `audit.db-wal` and
`audit.db-shm` beside it while the hub entry runs.

**The cap.** `max_bytes` is the retention budget on the rows' JSON payload bytes: 8 MiB
(`AUDIT_MAX_BYTES` in `device/device/src/entry/audit_log/record.rs`). Every append inserts the row and prunes the
oldest rows until the payload fits, in the same transaction, always keeping the newest row. A flood
therefore shortens the history but never splits it across files a reader has to stitch together.
That is what "rotation" means now: pruning under a cap, not renaming a file.

**Retained files.** Exactly one record. `rotations` is always `0` and `rotated` is omitted. The
pre-record files `<data>/audit.jsonl` and its one rotated generation `<data>/audit.1.jsonl` are
imported once at first open (the rotated generation first, then the current file, keeping each
line's moment), marked in the record's `meta` as `jsonl_import`, and left on disk untouched. A
record that already has rows skips the import.

**Sequence monotonicity.** Rows are identified by `seq`, assigned inside the insert transaction as
`MAX(seq)+1`: never reused, not even by a second connection. Pruning deletes only the oldest rows,
so `oldest_seq` and `last_seq` only rise, and the surviving rows keep their order. A gap at the
front (`oldest_seq > 1`) is retention, not loss. Every read — `/audit`, `/audit/day`,
`/audit/export`, the live activity stream — is by `seq`, newest first; a day read whose early lines
were pruned reports `since` instead of passing a partial day off as the whole day.

**What `/audit/source` reports.** `GET /audit/source` is the hub entry's read (the console J rows
retired in T4b): it needs the entry assertion cookie of a signed-in hub operator and is read-only
(it writes no audit row). It answers one JSON object:

| Field | Meaning |
|---|---|
| `file` | `audit.db`, the record the audit reads |
| `bytes` | the file's on-disk size now (omitted when it cannot be read) |
| `oldest_ts_ms` / `newest_ts_ms` | the span of the retained rows (omitted on an empty record) |
| `max_bytes` | the retention budget |
| `rotations` | always `0` in the record build (kept for the page's shape) |
| `rotated` | omitted in the record build |

The read-only check, at the hub origin:

```bash
# sign in at the hub entry with the typed operator token, then read the source facts
curl -s -c jar -X POST https://console.saisi.online/auth -H 'content-type: application/json' \
  -d "{\"token\":\"$(cat <hub-data>/secrets/operator.token)\"}" >/dev/null
curl -s -b jar https://console.saisi.online/audit/source
```

A login link signs a browser in the same way: `summrise-device --login-link <entry-origin> --data
<hub-data>` prints an entry URL whose `GET /next` sets the two HttpOnly entry cookies, and the
browser then reads `/audit/source` at the hub origin. The retired console has no `/auth`, `/session`,
`/logout` or session cookie any more (C5c-5), and its crate is gone (C5e), so only the hub entry's
`/auth` can perform this read.

**Expected steady state.** `rotations: 0`; `newest_ts_ms` at the last authenticated action;
`oldest_ts_ms` at the earliest retained row, moving forward whenever pruning runs; `bytes` may sit
above `max_bytes` with nothing stuck, because the budget counts row payloads while `bytes` counts
the whole SQLite file (pages, indexes, free pages left by deletes, and WAL). Judge retention by the
payload budget, not by the file size.

**How a stuck rotation looks.** `bytes > max_bytes` with `rotations: 0` was the JSONL build's
signature of a rotation that never ran: the current file had passed its cap and no rotated
generation existed. In the record build `rotations` is always `0`, so that pair alone proves
nothing. Sample `/audit/source` twice, minutes apart, while the hub is serving calls:

- healthy: `newest_ts_ms` advances, and `oldest_ts_ms` advances too once the budget is full (or
  `bytes` stays bounded while it does not);
- stuck: `newest_ts_ms` keeps advancing, `oldest_ts_ms` does not move, and `bytes` grows across
  samples.

On a stuck sample, keep both answers and the sizes of `audit.db` and `audit.db-wal`, then restart
the hub ([deploy/runbooks/m6-cutover.md](../deploy/runbooks/m6-cutover.md) and
[deploy/hub/README.md](../deploy/hub/README.md) have the start and rollback commands). Never
delete or rename `audit.db` by hand: it is the record, the hub holds it open, and the WAL is part
of it.

## The hub entry (page, identity and doors)

Only a **hub-role** device serves the entry: `<data>/role.json` names `"role": "hub"` and its
`entry` block. The custody facts in the same file are described under
[The hub role and key custody](#the-hub-role-and-key-custody-m4a). TLS is the reverse proxy's,
never the entry's: `entry.bind` is loopback-only and the entry speaks plain HTTP behind the proxy.
There is no `entry.json`, no `--entry-cert`/`--entry-key` flag and no page directory — the page is
compiled into the binary and served by the entry.

```json
{
  "role": "hub",
  "entry": {
    "bind": "127.0.0.1:7736",
    "allowed_hosts": ["console.example"],
    "trusted_proxy": "127.0.0.1"
  }
}
```

- `entry.allowed_hosts` are the `Host` names answered (lowercase; the port is not part of the
  name). Every other `Host` is refused with `421 {"error":"host_not_allowed"}` before a handler
  runs — the DNS-rebinding guard.
- `entry.trusted_proxy` is optional. Only that peer's `x-forwarded-user`/`x-forwarded-proto` survive
  the hygiene layer; those headers are never an operator identity (the entry signs in only through
  its own `/auth` exchange).
- Development overrides: `--entry-bind`, `--entry-host` (repeatable), `--entry-trusted-proxy`,
  `--role hub`. There are no TLS flags and no page-directory override.
- The page is the hub page at `/` and `/app` (a `?code=` query on `/` forwards to `/next`), with
  `/favicon.ico` and `/assets/icon{,-16,-32}.png`; every answer carries `cache-control: no-store`
  and the page hardening (`x-frame-options: DENY`, `x-content-type-options: nosniff`,
  `referrer-policy: no-referrer`, and a CSP that forbids framing, a foreign base, foreign form
  posts and plugins).
- `GET /health` is the entry's probe:
  `{"status":"ok","entry":true,"role":"hub","scope":"hub","version":"…","uptime_s":N,"devices":N,
  "online":N,"control_pending":N,"control_stuck":N,"features":{"assertion":N,"service_uri":N,
  "resolve":N,"data_plane":N,"presence_view":N,"control_ack":N}}`. `devices` counts the workspace
  registry (the hub row plus enrolled nodes); `online` counts the rows the presence seam reports
  online — the hub entry's self presence reports the hub's own row, and remote rows stay offline
  until remote presence is wired (`presence_view` stays 0: it is the applied-epoch/delivery-ledger
  flag, not fleet online).
- `GET /session` without a session answers `{"authenticated":false,"email":null,"via":"entry",
  "scope":"hub"}` and clears both cookies; an authenticated session adds `principal_id`,
  `workspace`, `role` and `expires_at_ms`. `POST /logout` clears both cookies and answers `{}`.
- `GET /entry/identity?nonce=<32..128 lowercase hex>` is the signed proxy-mode identity document:
  `{"schema":"entry.identity.v1","device_id":"<64 hex>","tls":{"mode":"proxy","spki_sha256":null},
  "host":"<allowed host>","nonce":"<echo>","issued_at_ms":<ms>,"signature":"<128 hex>"}`. The
  device signs the newline-joined lines `entry.identity.v1`, device id, `proxy`, empty spki, host,
  nonce, `issued_at_ms` with its mesh identity key (`<data>/identity.key`); a page pins
  `device_id`. `tls.mode` is `proxy` because TLS is the proxy's; the entry never reads a
  certificate. A missing nonce is `400 nonce_required`.
- `POST /auth` (`{"token":"<64 hex>"}` or `{"code":"<64 hex>"}`) and `GET /next?code=<64 hex>` are
  the entry's sign-in routes, origin-checked; `/auth` requires `Content-Type: application/json`.
  A typed operator token or a live one-time login code is exchanged through the hub control
  identity for a workspace assertion and a refresh credential: `POST /auth` answers `200 {token,
  expires_at_ms}` and `GET /next` answers `303 /`, both carrying the two `HttpOnly; Secure;
  SameSite=Lax; Path=/` cookies (`summrise_entry`, `summrise_entry_refresh`). A wrong, expired,
  spent or foreign-workspace credential answers `401 entry_auth_required` with no cookie. `GET
  /next` without a code (or with an empty one) is a plain navigation and answers `303 /` with no
  cookie and no exchange. A cross-site `GET /next` or `POST /auth` is `403 entry_cross_origin`
  before the code is spent; a malformed body or a missing JSON content type answers 400/415
  `bad_request`. The operator routes that mint codes and tokens are the in-process control
  mount, behind the assertion cookie.
- `GET /events` is the entry-local event feed; without the assertion cookie it answers
  `401 {"error":"entry_auth_required","route":"events.stream","status":401}`.
- Control rows (`/workspace`, `/workspace/policy`, …) and the MCP doors are mounted in-process on
  the hub entry. A control request from a foreign origin is `403 entry_cross_origin` before
  verification; a missing or bad assertion is `401 entry_auth_required`. The principal door
  `POST /mcp` without a credential is `401 {"error":"unauthorized"}`; the bearer doors
  (`/mcp/all`, `/mcp/<device>`) answer `401` with `WWW-Authenticate: Bearer
  realm="summrise-console"`. `POST /devices` is the one pre-auth route (enrollment).
  `POST /entry/mcp` is the browser call door: it mounts whenever a resolved root anchor and a
  mesh broker exist (the `SUMMRISE_P5_ENTRY` flag retired with S5 P4; rollback is the previous
  signed release), and without the mesh facts the route is the closed `404 entry_route_unknown`.
  Loopback APIs (`/api/panel`, `/api/health`) are never merged into the entry; they answer
  `404 entry_route_unknown` there.
- `GET /devices/:id/channel` is retired (S5 P4): the console channel and the entry's device stream
  carrier were removed, so the path is a plain `404 entry_route_unknown` at the hub entry with no
  `Allow`, no WebSocket upgrade and no denial row.

**The hub's audit index (S4b).** At the hub origin the audit is the **hub entry's** index:
`<hub data>/audit.db`, one `summrise-record` capped at 8 MiB
(`AUDIT_MAX_BYTES` in `device/device/src/entry/audit_log/record.rs`), with the same retention rule
as above (one record, oldest rows pruned under the cap, `rotations: 0`, `file: "audit.db"`). It is
written through one `AuditLog` handle: control actions (`ControlAudit`) and the hub entry's MCP
call/denial rows (`McpAuditSink`). `/audit`, `/audit/export`, `/audit/source`
and `/audit/day` at the hub origin read it in-process; `/fleet`'s `today` counts the same day through
the control role's `FleetDay` seam, so the fleet row and `/audit/day` cannot disagree.

**History starts at cutover.** The hub index is not seeded from the console's `audit.db` or
`denials.db`; those old stores are archived, never imported. A fresh hub index therefore reports an
empty window and `since_ms` at its first retained row. The retired console's own `<data>/audit.db`
remained its record until C5e deleted the crate and its audit producers.

**Export at the hub origin.** `GET /audit/export?from=<ms>&to=<ms>` keeps the file contract:
chronological JSON Lines, `Content-Disposition`, `x-audit-range`, `x-audit-since`, and
`413 range_too_large` when the 50,000-line scan bound cannot prove the range (with
`x-audit-bounded: 50000`). A full-range export of an index holding more than 50,000 retained rows
therefore needs range splitting; that is the documented bound, not a partial file.

**Journal reads and `/denials`.** `/journal/read`, `/journal/day` and `/audit/join` at the hub origin
are single-target reads over the internal unary mesh route (`journal.read`/`journal.day`/`journal.get`,
admitted with a one-tool child grant and a one-shot route). Each remote attempt writes one
`entry_route` ingress row to the hub's `events.jsonl` (`journal.read`, `journal.day`, `audit.join`);
the target writes one allow/deny audit pair and **no** journal rows; the hub's own device is read
in-process with zero rows or pair. Reads write no hub audit row. `/denials` is retired at the hub
entry (404); the old console `denials.db` is archived with the console stores and no request reads
it.

**Verify** (dev host, plain HTTP; through the proxy use `https://<allowed host>`):

```bash
curl -s http://localhost:7736/health
curl -s http://localhost:7736/ | head -c 200
curl -s 'http://localhost:7736/entry/identity?nonce=<64 hex>'
curl -s -X POST -H 'content-type: application/json' -d '{}' http://localhost:7736/auth
# mint a two-minute one-time login link for the hub entry (run as the hub data-dir owner)
summrise-device --login-link http://localhost:7736 --data <hub-data>   # prints http://localhost:7736?code=<64 hex>
```

The smokes (`scripts/smoke-entry-door.sh`, `scripts/smoke-enroll-hub.sh`,
`scripts/mirror-proof-entry.sh`) start their own hub fixtures through
`scripts/hub-entry-fixture.sh` (the public test root `[0x31;32]`, never a production key) and drive
these doors over loopback HTTP. The same loopback entry on a node still serves the device's own
`/api/panel`, `/mcp` and local page (see `scripts/device-unix-smoke.sh`); the function-level
assertions live in `device/device/src/entry/**/tests` and `device/device/tests/mcp_hub.rs`.

**Rollback.** Stop the hub and remove `<data>/role.json` (or change `role` to `node`): the next
start binds only the loopback listener and serves no entry. No entry-owned certificate or key
exists to clean up.

## The hub role and key custody (M4a)

A device whose `<data>/role.json` names `"role": "hub"` is its workspace's control authority. It
opens the hosted control store under `<data>/control` (unless `control.store_dir` names another
directory), serves the hub entry (default `127.0.0.1:7736`), and keeps the workspace's **epoch
subkey** — never the root seed. The root key exists only on the holder's offline medium; the hub
is given the public root anchor and certificates the holder signed.

`role.json` (`0600`, owner `summrise`) carries the control facts:

```json
{
  "role": "hub",
  "entry": { "bind": "127.0.0.1:7736", "allowed_hosts": ["console.saisi.online"], "trusted_proxy": "127.0.0.1" },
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

- **Root anchor precedence:** `--root-public-key-file <file>` (flag, hub role/designate/ceremony
  only) > `control.root_public_key_file` (relative to `<data>` or absolute) > the compiled build
  pin (`SUMMRISE_CONSOLE_GRANT_KEY`). If a configured anchor and a real build pin are both present
  they must be equal (`root_anchor_mismatch`). A placeholder build (no build pin) with a configured
  anchor is allowed. The anchor file is one 64-lowercase-hex Ed25519 public key with an optional
  trailing newline; no ownership or mode requirement.
- **Operator token path:** `control.operator_token_file` is optional and relative to `<data>`
  (no `..`, outside `control.store_dir`); omitted it defaults to
  `<data>/secrets/operator.token`. `install-hub.sh` renders
  `operator_token_file: "secrets/operator.token"`. The file is the typed sign-in credential
  (`0600`, 64 lowercase hex); a missing, malformed or world-readable file refuses
  `bad_credential` without naming the fault on the wire.
- **Subkey custody:** the hub holds only the epoch subkey seed (`0600`, owner `summrise`) and the
  root-signed certificate JSON (`secrets/epoch-N.cert.json`). A certificate lives at most 7 days
  (`MAX_SUBKEY_CERT_AGE_MS`); renew or rotate before it expires. Missing, unreadable, malformed,
  mismatched or expired custody files refuse startup with a closed code and no listener is bound.
- **Boot order and floor.** A hub boot installs the persisted pin floor (`workspace-pin.json`)
  before opening the control role and before any entry listener binds. The admission floor is
  `max(control.min_epoch, SUMMRISE_ENTRY_SUBKEY_MIN_EPOCH, persisted floor)`. No root seed is read,
  written or required at boot; there is no root-signing fallback in the hub or control crate.
- **Closed boot codes** (printed once on stderr; detail repeats no code): `root_anchor_missing`,
  `root_anchor_unreadable`, `root_anchor_malformed`, `root_anchor_mismatch`, `subkey_key_unreadable`,
  `subkey_cert_unreadable`, `subkey_bad_secret`, `subkey_permissions`, `subkey_chain_invalid`,
  `subkey_key_mismatch`, `hub_store_locked`, `hub_store_invalid`, `hub_unbound`, `hub_mismatch`,
  `legacy_epoch0`, `refresh_store_unusable`. The same names prefix the refusal lines of
  `--designate-hub` and the ceremony modes (exit 2).

### Ceremony commands

Run `summrise-device --help` for the full list. Ceremony modes are one-shot: no listener, no
network, no secret in argv output, exit 0 on success and 2 on a refusal or usage error.

```bash
# On the hub host (user `summrise`, hub stopped): generate the epoch-N subkey seed (0600).
runuser -u summrise -- /opt/summrise-hub/summrise-device \
  --subkey-init --epoch N \
  --key-out /var/lib/summrise-hub/secrets/epoch-N.seed \
  --pub-out /tmp/epoch-N.pub

# On the holder's offline medium: sign the certificate with the root seed (never printed).
summrise-device --sign-subkey \
  --root-key-file <holder-root-seed> --epoch N \
  --subkey-public-key "$(cat epoch-N.pub)" \
  --out epoch-N.cert.json

# Back on the hub: install epoch-N.cert.json (0600, owner summrise) at the path role.json names.
# With the hub STOPPED, bump the store from epoch N to N+1 and print the new epoch:
runuser -u summrise -- /opt/summrise-hub/summrise-device \
  --control-bump-epoch --data /var/lib/summrise-hub --expect-epoch N

# With the hub STOPPED, write the workspace mesh record (broker origin + 1-2 public pins):
runuser -u summrise -- /opt/summrise-hub/summrise-device \
  --set-workspace-mesh --data /var/lib/summrise-hub \
  --broker https://100.85.163.159:8443 --pin <64-hex>
```

- `--control-bump-epoch` takes `control.lock` (`hub_store_locked` if the hub is still running),
  refuses an unbound/mismatched hub (`hub_unbound`, `hub_mismatch`), a legacy epoch-0 store
  (`legacy_epoch0`), an unexpected current epoch (`expect_epoch_mismatch`), and a missing or
  invalid N+1 subkey certificate under the floor (`subkey_*`). On success it persists
  `grant_epoch = N+1` with one `workspace.epoch` audit row and exits 0; the new epoch needs the
  N+1 files at the paths `role.json` names before the next start.
- **Rotation is restart, not hot reload.** Stop the hub, back up `control/` + `role.json` + the
  old seed/cert (private backup), install the pre-signed N+1 seed/cert and point `role.json` at
  them with `min_epoch >= N+1`, run `--control-bump-epoch --expect-epoch N`, then start the hub.
  The boot publishes the epoch fact and nodes confirm N+1 (see below). A running hub never
  reloads a swapped seed; `remove_device` is the live path that bumps and reloads the installed
  N+1 files.
- **Rollback boundary.** Before any node confirms N+1, restoring the backed-up `control/`,
  `role.json` and epoch-N custody and restarting restores epoch N. After a node has confirmed
  N+1 its pin floor and persisted `workspace-pin.json` refuse epoch-N facts and credentials:
  there is no downgrade path; restore N+1 state or fix forward. Do not delete or hand-edit pin
  files. `--control-bump-epoch` cannot be undone by code.
- **Tokens and epochs.** Legacy tokens without a `grant_epoch` remain valid across an epoch bump;
  a token minted at epoch N is what a stale-epoch `401 stale_epoch` proof needs (mint the old-N
  token before the bump, then prove it refused after N+1).
- **T0 and the M4b boundary.** T0 is `max(M4a deployment record, last root-signed acceptance
  document issuance)` — grants, assertions, routes, revocations and enrollment credentials,
  i.e. the root-acceptance arms M4b retires. A root-signed **subkey certificate**
  (`--sign-subkey`) is anchor-chain maintenance, **not** an acceptance document and does not move
  T0; because certificates live 7 days, the hub must carry a certificate signed within the
  previous 7 days at the M4b cutover. Until M4b lands, the device-side root-acceptance arms stay
  in place (isolated and named for deletion); M4a adds no new root-accept path.

### Setting the workspace mesh record (B-7)

The workspace mesh record (`workspace.json` `mesh: {broker, pins}`) is the provisioning source
devices enroll from. Migration is import-only: it preserves the source record or its absence and
never synthesizes one. On a 2.1.0 hub the stopped-hub operator path is the offline one-shot,
normally through the `hub-ceremony.sh` wrapper:

```bash
# Hub stopped. Broker URL from install-mesh-infra.sh; pin from the broker's --print-pin.
PIN="$(/opt/summrise-hub/summrise-broker --print-pin \
  --tls-identity /var/lib/summrise-hub/mesh/broker.key | grep -Eo '[0-9a-f]{64}' | head -n 1)"
sudo -u summrise scripts/deploy/hub-ceremony.sh \
  --hub-data /var/lib/summrise-hub --role-json /var/lib/summrise-hub/role.json \
  --device-binary /opt/summrise-hub/summrise-device --user summrise \
  --set-mesh --broker https://100.85.163.159:8443 --pin "$PIN"
# -> workspace mesh set: workspace=<id> hub=<hub> broker=https://... pins=<pin>
# -> hub-ceremony: MESH_OK workspace=<id> broker=https://... pins=<pin> (...)
```

- `summrise-device --set-workspace-mesh --data <data> --broker <URL> --pin <hex> [--pin <hex>]`
  (or `--clear`) takes `control.lock` (`hub_store_locked` if the hub is running), strict-loads
  the workspace and requires it hub-bound to this hub's node id (`hub_unbound`/`hub_mismatch`; an
  absent workspace is `hub_store_invalid`), then runs `Workspace::set_mesh` (the mesh crate's
  policy: at most two distinct Ed25519 pins; `https` needs a pin; plaintext only loopback/private
  and with no pin) or `Workspace::clear_mesh`. On success it persists `workspace.json` atomically
  and writes one `workspace.mesh` audit row naming the actor, workspace, broker origin and pin
  count (never a pin value). Closed refusal codes are `hub_store_locked`, `hub_store_invalid`,
  `hub_unbound`, `hub_mismatch`, `invalid_mesh_broker`, `invalid_mesh_pin`,
  `too_many_mesh_pins` and `workspace_persist_failed` (plus `hub_identity_unusable` and usage
  exits).
- The actor is the workspace's own admin principal (`Principal::admin(workspace.id)`); member
  rows and their roles do not gate the offline path. **No root anchor, subkey chain or epoch
  check is required** — the mesh record is admin state, not custody, and the epoch never moves.
- `--clear` (wrapper `--clear-mesh`) removes the record and writes a clear row; when no record
  exists it is an idempotent success (`cleared=false`, no write, no row). `--set-mesh --pin A
  --pin B` records a rotation trust set (current + next pin); after nodes carry both, re-run with
  the new pin alone.
- The entry admin API still exists for page/assertion clients: `GET /workspace/mesh` (any member)
  returns `{configured, broker, pins}`, `POST /workspace/mesh` (admin, body `{broker, pins}`)
  writes it and `DELETE /workspace/mesh` clears it, each with the same `workspace.mesh` audit row.
  It requires an entry-asserted admin principal; there is no mesh editor on the page, so the
  offline one-shot is the practical stopped-hub operator path. Never hand-edit `workspace.json`.
- Verify with `hub-acceptance.sh` C1: the broker's `--print-pin` must be in `mesh.pins` and
  `mesh.broker` must equal the expected broker URL. Because the write changes `workspace.json`
  after the import report, B2 accepts exactly the verified post-import mesh delta (removing
  `mesh` must reproduce bytes hashing to the import manifest) and fails any other change.

### Control-state facts and the hub entry

- The hub entry verifies portable assertions under the **resolved root anchor** with the opened
  epoch subkey: the certificate chain must verify at the assertion's epoch, at or above the floor,
  within expiry, and the epoch must match the workspace pin. The browser call door pins the same
  resolved anchor (never a second build-pin read).
- Every signed epoch fact the control role publishes — at boot, after a bump/`remove_device`,
  and on a re-join — is broadcast over the mesh to each registered node (M5 P7): a control-only
  `{control, subkey}` frame signed by the current epoch subkey, dialed on the hub's own serving
  session (no route, no grant). A node confirms the workspace pin, persists
  `confirmed_at_ms`/floor in `workspace-pin.json`, and writes no answer, refusal audit row or
  journal row (`Admitted::Control`). A forged or broken fact is still refused and audited.
  Revocation snapshots are not sent on this path; they stay on the existing revocation channel.
  A node offline at boot/bump receives the current epoch fact on its reconnect retry or the
  heartbeat (5 s); retries after a failed round run every 500 ms.

### Epoch-rotation drill (M5)

Before the live M6 B7 rotation (see [deploy/runbooks/m6-cutover.md](../deploy/runbooks/m6-cutover.md)),
the rotation is proven end to end against real processes on loopback:

- **In-tree tests** — `device/device/tests/m5_drill.rs` (fixture in `tests/common/drill.rs`) starts a
  real hub and two real nodes over the loopback broker/relay, performs the real ceremony
  (`--subkey-init`, `--sign-subkey` for epochs 1 and 2, `--designate-hub`), enrolls both nodes
  through the hub entry's `POST /devices`, rotates 1→2 with
  `--control-bump-epoch --expect-epoch 1`, and asserts: P7 confirmation/pin persistence; no D3
  refusal row for an admitted control fact (a forged fact is audited, a foreign-workspace fact
  confirms nothing); pre-bump epoch-1 token 401 `stale_epoch` vs legacy 200 vs fresh epoch-2 200
  (R3); rollback before confirmation restores epoch 1, after confirmation the below-floor fact is
  refused `bad_grant` with the pin unchanged, and fix-forward restores epoch 2; a pin-write
  failure (`workspace-pin.json.tmp` blocked) degrades `/api/health` and `/api/status` to 503
  `pin: pin_io` and the drill verdict is fail until recovery with
  `SUMMRISE_ENTRY_SUBKEY_MIN_EPOCH=2`. `revocations/tests.rs` proves the revocation pin
  ratchet/floor across a rotation — revocation facts do not travel over P7 (R1).
- **Operator script** — `scripts/deploy/c5b-m4m5-drill.sh` performs the whole fixture drill with
  the real binaries and ceremony CLI, loopback ports `17736/17737/18443/18444` (or `--ports-auto`),
  enrolling two throwaway fixture nodes and writing machine-readable evidence under
  `/mnt/build/lanes24/c5b-m4m5-drill/<UTC>/`: `drill.jsonl` (one line per check),
  `drill-summary.json`, `custody-t0-readiness.json`, token-proof JSONs, pin snapshots, `role.json`
  and logs. It builds with `SUMMRISE_CONSOLE_GRANT_KEY=<public O23 fixture root pub>` and
  **refuses** a supplied binary that does not carry that pin, so a production/candidate binary is
  never exercised against a test root. It exits 0 and prints `DRILL OK` only when every check
  passed; a red run exits 1 and records the failed step. `--no-build --bin-dir DIR` reuses a
  fixture-pinned build; `--keep` keeps the temp workdir; the fixture root seed lives only in the
  temp workdir (0600, removed on exit) and never in the evidence. See `--help`.
- **T0 boundary (R2)** — the script records the fixture T0 readiness: only the two root-signed
  subkey certificates (`--sign-subkey`, anchor-chain maintenance) exist; there are zero root-signed
  acceptance documents (the enrollment credentials are subkey-signed, tokens are store records, and
  the fixture signs no revocation snapshot), so `last_root_signed_acceptance_issuance_utc` is
  `null` and the fixture T0 is the drill start. The real
  `/var/lib/summrise-hub/evidence/custody-t0.json` (`summrise-custody-t0-v1`) is written in the
  M6 window after Drill A/B and soak, not by this script; the M4b cutover also needs a
  holder-signed subkey certificate within the previous 7 days.
- **Scope** — fixture/loopback only: it does not prove Windows/Electron, real nginx/TLS/origin,
  systemd, holder custody, vm2/9VH or live fleet nodes. Pre-window Stage A (non-disruptive fixture
  on vm2) and window-only Stage B (live B7) are planned in the M5 drill record and
  [deploy/runbooks/m6-cutover.md](../deploy/runbooks/m6-cutover.md); do not run the script against
  live hub state or on the `7736/7737/8443/8444` ports.

```bash
# fixture drill (builds with the fixture pin; writes evidence under /mnt/build/lanes24/c5b-m4m5-drill/)
scripts/deploy/c5b-m4m5-drill.sh
# reuse an existing fixture-pinned build
scripts/deploy/c5b-m4m5-drill.sh --no-build --bin-dir /mnt/build/lanes24/target-m5drill/debug
# the tests behind it
cargo test --offline --manifest-path device/Cargo.toml -p summrise-device --test m5_drill
cargo test --offline --manifest-path device/Cargo.toml -p summrise-device revocations
bash scripts/deploy/test-shell-tools.sh
```

### Browser sign-in, refresh and login-code custody

A hub's browser signs in at the **hub entry**, never through a console link: there is no separate
console process, console URL or console token in the sign-in path, and no console `/auth`, `/next`,
`/session` or `/logout` dependency. The entry keeps `entry-sessions.json` as its only browser
session file; `sessions.json` is never created. The console crate retired in C5e; the last console
build (C5c-5) kept no browser session of its own: `/auth`, `/session`, `/logout` and `/join`
answered a closed 404 there (no `Allow`, no `Location`, no `Set-Cookie`), it read no
`summrise_session` cookie or bearer as an operator, and it never read, wrote or migrated
`sessions.json` (the legacy reader in `device/console/src/migration.rs` named it only for
snapshot/rollback and retired with the crate). A legacy console `<data>/sessions.json` is therefore
ignored at cutover; old console sessions die, and hub browsers hold only the entry's
`entry-sessions.json` plus control's `<control>/refresh.json`. `/join` (member redemption) is retired (Q1): `/members/join-codes`
issuance remains at control, no hub-entry `/join` exists, and a join code is not an exchange
credential.

- **Credentials.** `POST /auth` takes exactly one of `{"token": "<64 hex>"}` or
  `{"code": "<64 hex>"}`; `GET /next?code=` redeems the same one-time code and lands on `/`
  (`303 /` with both cookies). A `GET /next` with no code or an empty code is a plain `303 /`
  with no cookie and no exchange; a wrong, expired, replayed or foreign-workspace code answers
  `401 entry_auth_required` with no cookie. A cross-site `GET /next` or `POST /auth` is
  `403 entry_cross_origin` before any code is spent.
  The typed token is the operator token at `control.operator_token_file` (relative to `<data>`;
  default `<data>/secrets/operator.token`, `0600`, 64 hex, compared in constant time; a missing,
  malformed or world-readable file refuses `bad_credential` without naming the fault on the
  wire).
- **Login-code custody.** `<control>/login.code` (hash-only, `0600`, atomic, no `.bak`) holds one
  one-time code: 64 random hex, two-minute TTL (`120_000` ms), the issuing workspace, and its
  SHA-256. A wrong code or a code from another workspace is refused without burning it; an
  expired code is removed; a successful spend removes the file before a replay could read it.
  Mint one with `summrise-device --login-link <entry-origin> --data <hub-data>` (through
  `summrise-control::identity::mint_login_code`): it resolves `<data>/role.json` (the hub role is
  required; a node or absent role file is refused, exit 2, nothing written), reads
  `<control>/workspace.json` (`no control workspace at <path>; run --designate-hub first` when
  absent), and writes `<control>/login.code` without taking `control.lock` — the serving hub
  holds that lock, so the one-shot never opens or waits on the control role. It prints
  `<entry-origin>?code=<64 hex>` (or `&code=` when the origin already carries a `?`) on stdout and
  `summrise-device: wrote <path> (valid two minutes)` on stderr. One waiting code exists at a
  time: a second mint replaces the first. The old console `--login-link` mode is gone; the legacy
  `<data>/login.code` at the data root is never read and is not migrated — a code left by an older
  build expires within two minutes, and the hub never mints one there.
  `<control>/login.code` is transient deploy state: `hub-state.py` never backs it up or restores
  it, `migrate-control-state.py` never migrates it, and `hub-acceptance.sh` B2 skips it; a kit
  never carries it. Re-mint with `--login-link` after a restore or move.
- **Exchange.** The control role's `Identity` verifies the credential, then mints one
  workspace-audience assertion under the current epoch subkey only (`mint_subkey_only`; root
  anchor, certificate chain and floor are the M4a ones, and no root acceptance is added or
  removed — M4b owns that). Operator-token and login-code exchanges mint the **owner** facts
  (`Principal::admin(workspace.id)`, role `admin`, owner principal `00…00`); a join code is not
  an exchange credential (Q1 — member redemption is retired with the console session path).
  The answer is the existing wire: `{assertion, refresh, expires_at_ms, principal_id, workspace,
  role, epoch, subkey}`; the assertion default lifetime is five minutes and never outlives its
  refresh row.
- **Page assertion consent.** After signing in, the page mints its own page assertion at
  `POST /principal/assertion`; an operator/admin session's assertion carries
  `allow_destructive: true` for the page's own terminal and workspace tools, while a member
  session's keeps `false`. The `/auth` cookie assertion above stays `allow_destructive: false`;
  issued tokens and grants keep their own flags.
- **Refresh custody.** `<control>/refresh.json` is the control role's authority for live refresh
  credentials (`0600`, atomic write, no `.bak`, hash-only). Each row is
  `{refresh_hash, principal_id, workspace, role, expires_at_ms, created_at_ms}` with
  `refresh_hash = sha256(64-hex refresh)` and a thirty-day window. Rotation replaces the hash in
  one atomic write and **preserves the window**, so refreshing cannot extend a session forever;
  the old hash dies immediately in the control store (no grace copy there — the entry's own
  `entry-sessions.json` grace and single-flight lock make one browser rotation one upstream
  call). Expired rows are pruned and live rows are capped at 256. `revoke: true` removes the row
  and answers `{revoked: true}`; an unknown, expired, rotated or revoked refresh answers
  `bad_refresh` for rotate and revoke alike.
  Deploy tooling treats `<control>/refresh.json` as hub-only non-migrated state: `migrate-control-state.py`
  skips it (never copied into or over a hub store), `hub-state.py` includes it in backup/verify/restore
  only in its hash-only 0600 shape (row values never printed), and `hub-acceptance.sh` B2 accepts it
  after the first sign-in only with exact schema `control.refresh.v1`, exact row keys and 0600 — a
  plaintext/extra field, loose mode, or listing it in the import manifest fails.
- **Member safety.** A refresh re-mints the row's own `workspace`, `role` and `principal_id`;
  a member row stays `member` with its own principal and never becomes `admin` or the owner, and
  a row naming another workspace is refused `bad_refresh` without being rotated or revoked.
- **Token store untouched.** C5c-1 adds no field to `tokens.json` and changes no `srm_` token
  door: existing `srm_` tokens keep working at the hub origin, and the token store's bytes are
  identical before and after exchanges/refreshes.
- **Closed codes.** `bad_credential` (wrong/malformed token or code), `bad_refresh` (every
  non-live refresh), `invalid_holder` (malformed holder key), `control_identity_unavailable`
  (identity/refresh store fault), `control_op_unsupported` (an entry call that is not
  `auth.exchange`/`auth.refresh`), `bad_request` (malformed call body). A corrupt
  `refresh.json` refuses hub startup with `refresh_store_unusable`; it is never silently reset.
  Nothing in this path audits or logs an assertion, refresh credential, login code or operator
  token.

### Device-origin browser gate (`gate:device`)

`npm run gate:device` (in `device/console-page/web`, `scripts/device-gate.mjs`) certifies the device
origin itself, beside `gate:browser` (which drives the console's loopback fixture). It boots a
throwaway hub-role `summrise-device` fixture whose entry is signed in with a real one-time login code
(`--login-link` → `<data>/control/login.code`, hash-only, spent), then drives the built page in real
Chromium: the first-visit identity notice and pin, `/entry/identity`, `/session`, the stamped page
bytes, the fleet row and its `Open hub` door, a real pty `New session` with a typed marker read back,
the audit join (one ingress + one allow begin/end row per `terminal.create`/`terminal.write`, on the
hub, no console binary or console store), and the `/audit` view. It then drives the page's B2b work
umbrella: the Files tab uploads a marker through `files.write` on the hidden work pty's persistent
work transaction (the first `files.list` lazily creates that session and `txn.begin`; the upload and
the refresh ride the same top-level `txn`), the gate verifies the uploaded bytes on disk and removes
them, proves the hidden work session is absent from the page's tabs/cards/dialog, and joins the work
audit one-to-one. It also proves the console is gone from the path: no console process, no console
arguments or channel request, no `sessions.json`, one hash-only `entry-sessions.json`, a spent login
code, no console/entry-token stores under the hub data dir, no console field in `role.json`, and
`/installer` answering closed 404. Its local leg (`--local-only`, or
part of the whole run) boots a plain local-role device and proves the local page: rail and phone bar
without Access, the hub-only `#access` copy, zero hub/control/forward reads, the closed hub-route
table (35 routes) answering 404 `not_found`, `/mcp` 401 or 404, device-only journal and events, and
no session/token/control/audit store in the data directory. Pass the `GATE_DEVICE_BIN` you built with the public test root pin:

```bash
export PATH="$HOME/.nvm/versions/node/v22.23.1/bin:$HOME/.cargo/bin:$PATH" TZ=UTC
unset NODE_OPTIONS
export SUMMRISE_CONSOLE_GRANT_KEY=48075a597e721a156e2e0799de5cc0c5324dc6e7eaf1cdd46250868ec53215dd
export GATE_DEVICE_BIN="$PWD/device/target/debug/summrise-device"
export PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH="$HOME/.cache/ms-playwright/chromium-1228/chrome-linux64/chrome"
scripts/gate-certify.sh --root "$PWD" --label gate-device --attempts 2 --load-max 6 --lock gate \
  --min-mib 1536 --timeout 600 --artifacts /tmp/gate-device-certify --summary /tmp/gate-device.summary \
  -- bash -lc 'cd device/console-page/web && npm run gate:device'
```

CI's `device` job runs `npm run gate:device` with the runner's preinstalled Chrome
(`PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=/usr/bin/google-chrome`) and the binary the job built
(`GATE_DEVICE_BIN` at `device/target/debug/summrise-device`); `npm ci` in `device/console-page/web`
supplies Playwright. When `GATE_DEVICE_BIN` is missing or stale, the gate rebuilds it with the pin
into its target directory unless `GATE_DEVICE_NO_BUILD=1`. Evidence (`evidence.json`,
`failure-<leg>.json`, `failure-<leg>.png`, server logs, screenshots) lands under
`CONSOLE_GATE_ROOT` (default: a fresh temp directory); a red leg prints
`GATE:DEVICE FAIL <leg>:<phase> <reason>` and a pass prints `GATE:DEVICE OK …`. It does not replace
`gate:browser` (console fixture), `gate:motion`, or `gate:destructive`, and it never starts a
console process: the page it drives is served by the device entry.

## Deploying the 2.1.0 hub (final, console-free architecture)

The final architecture puts the hub on the always-on Linux host `vm2`; the old Windows console host
`DESKTOP-9VH92BJ` is retired. This is an operator window with a rollback window; the executable
checklist is [deploy/runbooks/m6-cutover.md](../deploy/runbooks/m6-cutover.md), the tooling map is
[deploy/README.md](../deploy/README.md), and site facts are in
[deploy/site-values.md](../deploy/site-values.md). Nothing in the deploy scripts runs from CI or a
merge; the M6 deployment is operator-run with evidence.

### Target topology

| Piece | Where | Notes |
|---|---|---|
| Hub (`summrise-device`) | `vm2`, systemd `summrise-hub.service` | `/opt/summrise-hub/summrise-device`, data `/var/lib/summrise-hub`, role from `role.json`; one process serves the hub entry, control role and local runtime |
| Public entry | `127.0.0.1:7736` (loopback only) | `Host: console.saisi.online`, `trusted_proxy: 127.0.0.1`; TLS terminates at nginx; local entry/API on `127.0.0.1:7737` |
| Origin | nginx on `vm2` (`console.saisi.online`, LE cert) | one active `proxy_pass` line → `http://127.0.0.1:7736`; tailnet-only bind; `hub-nginx-switch.sh` changes only that line and backs up the vhost |
| Static mirror | `/var/lib/summrise` on `vm2` | separate from the hub data dir; nginx snippet serves `/installers/...` immutable; `channels/release-canary.json` pointer |
| Mesh | broker `100.85.163.159:8443`, relay `:8444` (tailnet only) | `SUMMRISE_MESH_RELAY` in the hub unit; no STUN in 2.1.0 |
| Devices | 84T and fleet on 2.1.0 | Electron/helper/Setup (P2/R1); the old console's `:7736` on 9VH is closed before the hub starts |
| Retired | `DESKTOP-9VH92BJ` console | stop/quiesce before hub start, restore only for rollback (2.0.50 kit), retire after acceptance + soak (`console-retire.ps1`) |

### Install, custody and cutover (short form)

1. **Install** (root; console still running): `scripts/deploy/install-hub.sh --check-only` → `--dry-run`
   → apply with the signed Linux hub artifact (the 2.1.0 release is 8 roles/22 assets and includes the
   `hub`, `broker`, `relay` Linux binaries built by `linux-artifacts`; C5e's 3/12 interim and P2's
   4/14 are historical),
   `--sha256`, `--version 2.1.0`, `--min-epoch <N>` and `--root-public-key-file <holder-pub-key>` (copied
   to `secrets/root.pub`, 0600). It writes `role.json` (entry/control/root anchor/operator token
   path, `min_epoch`), renders
   `summrise-hub.service` with `--release-version 2.1.0 --release-sha <sha> --release-channel canary`,
   enables but never starts the unit. See [deploy/hub/README.md](../deploy/hub/README.md).
2. **Custody (M4a)** — no root seed on the hub, no secret in argv/logs:
   `scripts/deploy/hub-ceremony.sh --init --epoch N --pub-out /tmp/epoch-N.pub` on the hub;
   holder offline signs the epoch-`N` certificate (`summrise-device --sign-subkey --root-key-file
   <holder-seed> --epoch N --subkey-public-key "$(cat epoch-N.pub)" --out epoch-N.cert.json`);
   `hub-ceremony.sh --install-cert --epoch N --cert epoch-N.cert.json` installs it 0600. Pre-generate
   `N+1` the same way. `hub-ceremony.sh --check` verifies flags, role, root anchor, custody modes,
   certificate epoch and the **7-day** certificate lifetime (`MAX_SUBKEY_CERT_AGE_MS`; the certificate
   JSON is `{"epoch","public_key","issued_at_ms","signature"}` — there is no `signed_epoch` field).
   Renew before expiry with the holder (`--sign --epoch N --from-cert <old cert>` + `--install-cert`).
3. **Migrate** — stop/quiesce the console, take the 9VH kit (bounded audit export first), transfer the
   state snapshots with `snapshot-receiver.py`, then `migrate-control-state.py inventory` → `import`
   (`--designate-hub`, `--operator-token-dest secrets/operator.token`, `--role-json role.json`) →
   `compare`; details in [deploy/runbooks/control-store-migration.md](../deploy/runbooks/control-store-migration.md).
3b. **Mesh record (B-7)** — with the hub still stopped, write `workspace.mesh` from the Phase D broker
   URL/pin: `scripts/deploy/hub-ceremony.sh --set-mesh --broker https://100.85.163.159:8443 --pin
   "$PIN"` (see "Setting the workspace mesh record" above; migration does not synthesize it). Verify
   C1 in acceptance.
4. **Back up hub state before first start**: `scripts/deploy/hub-state.py backup --hub-data
   /var/lib/summrise-hub --kit /var/backups/summrise-hub-<TS>` and `verify` (refuses a running hub,
   a root seed, unknown files under `control/`/`secrets/`, and a stale certificate); keep the 0700/0600
   kit as custody material. Restore is dry-run unless `--apply`; `--force` archives replaced state to a
   sibling `<hub-data>.pre-restore-<TS>/`. The kit covers control store, workspace dir, `role.json`,
   refresh store (`entry-sessions.json`), hub-only `control/refresh.json` when a browser has signed in
   (hash-only rows, 0600), custody seeds/certs/anchor/token, `identity.key`, journal and broker key;
   the transient `control.lock`/`control/login.code` and `import/`/`evidence/` are excluded. A kit taken
   on a signed-in hub is therefore complete; re-mint `control/login.code` with
   `summrise-device --login-link` after restore.
5. **Start and verify**: `systemctl enable --now summrise-hub`; loopback
   `curl -sS -H 'Host: console.saisi.online' http://127.0.0.1:7736/health` → 200 `status=ok`,
   `version=2.1.0`, `role=hub`, `scope=hub`; `ss -ltnp` shows 7736/7737 on `127.0.0.1` only; wrong Host
   → 421; no root-seed load in the journal. Then `hub-nginx-switch.sh --to hub --probe-origin
   https://console.saisi.online --expect-version 2.1.0 --expect-role hub --expect-scope hub`.
6. **Accept and publish**: `exposure-audit.sh` and `hub-acceptance.sh` in deployment mode
   ([deploy/runbooks/acceptance.md](../deploy/runbooks/acceptance.md)), then release-lane pointer CAS
   and `mirror-pointer.py --version 2.1.0 --origin https://console.saisi.online` (`MIRROR_POINTER_OK`;
   pointer, 8/22 leaves, `READY`/`SHA256SUMS`, retained 2.0.50 16/16, console 404; parameterize
   `--roles`/`--expect-assets` only for the approved D3 6/18 fallback or the D16 7/20 option).
7. **Retire 9VH** only after acceptance and soak: `console-retire.ps1 -DryRun`/`-VerifyOnly` then
   `-ConfirmRetire`; prune the mirror's 2.0.50 directory and console/shell snippet leaves only after
   the rollback window closes, then re-run `mirror-pointer.py --previous-version ""`.

### Rollback

| Trigger | Action |
|---|---|
| Origin/console rollback before pointer CAS (Drill A) | stop/disable `summrise-hub`; `hub-nginx-switch.sh --to console`; restore 9VH console from kit + holder seed (`restore-console-host.ps1 -Force -Start`); verify 2.0.50; re-cutover per `m6-cutover.md` (fresh import/designate, or `hub-state.py restore --apply --force` when the pre-drill kit applies and no newer epoch was confirmed) |
| Bad 2.1.x binary/unit | `deploy-hub.sh --rollback --previous` (restores binary + unit release facts, verifies health); restore the matching `hub-state.py` kit if the store schema changed |
| Store/epoch mistake | before any node confirms N+1: stop hub, restore pre-bump `hub-state.py` kit, restart; after confirmation there is **no downgrade** (pin floor + `workspace-pin.json`) — restore N+1 state or fix forward; `--control-bump-epoch` cannot be undone by code |
| Mirror/pointer problem | pointer is forward-only; never hand-edit it; roll back origin to console if required and fix forward per [deploy/runbooks/rollback.md](../deploy/runbooks/rollback.md) |
| Ceremony/secret incident | holder ceremony + `hub-ceremony.sh --bump` to a fresh epoch; broker/operator token rotation; treat the old host as untrusted (hub-move §1.3) |

Full procedures and evidence: [deploy/runbooks/rollback.md](../deploy/runbooks/rollback.md) and
[deploy/runbooks/hub-move.md](../deploy/runbooks/hub-move.md). C5e retired the console docs
(the old console deploy guide and route map); the legacy deploy tree (`scripts/deploy/**`,
`deploy/**`) remains the M6 operator record, untouched by C5e. R1's 2.1.0 release shape is
8 roles / 22 assets with the hub/broker/relay Linux assets built by `linux-artifacts`; the deploy
gate (`scripts/deploy/candidate-check.py` and `mirror-pointer.py`) accepts 8/22 and, per D3, the
6-role / 18-asset fallback (`launch,device,setup,hub,broker,relay`), and D16 accepts 7/20.

## Cutting a release

1. **Rehearse, then build and sign**: before cutting 2.1.0, run `scripts/rehearse-release.sh` — it
   proves the 8-role / 22-asset path on loopback with the revision-9 helper, real Linux binaries, a
   labelled fake desktop/helper payload, a loopback mirror/hub origin, `verify-release.sh --hub`,
   `verify-release.py --manifest --forbid-retired-roles --hub-url`, `candidate-check` (8/22 and the
   D3 6/18 fallback), `mirror-pointer` and an offline finalize-config build; it never publishes or
   writes a pointer. Then `scripts/publish-canary.bash --version <v> --channel canary --mirror <url>
   --launcher-key <seed> --release-key <seed> --out <dir>` builds the Windows launch/device/helper
   (cargo-xwin), the Electron desktop payload, the native Linux hub/broker/relay and the installer;
   it injects the version (`extraMetadata`; packaged asar `$VERSION`, PE face `$VERSION.0`), faces
   and proves `SummriseDesktop.exe`, signs the payload exes, the setup, every role sidecar and the
   release document, and builds the installer with `-DDESKTOP_SOURCE`. Windows/desktop/setup
   sidecars use the launcher key; hub/broker/relay sidecars use the release key. It requires Node,
   npm and Python, and fails closed when a public key is missing — an installer built without its
   keys cannot verify its own seed. Signing runs after pe-face; never sign an unfaced
   `SummriseDesktop.exe`.
2. **Prove the installer, not just the build**: run it on a canary machine (`/S /D=<dir>`), then
   `summrise-launch --self-check <dir> --data <data>`, `<dir>\desktop\SummriseDesktop.exe
   --self-check` and `curl http://127.0.0.1:<port>/api/health`. All must pass (with the
   `electron-windows-acceptance.md` §B/§C real-machine checklist for P2) before the version is
   called released. The staged draft is checked by `scripts/verify-release.py` against the current
   asset set — **8 roles / 22 assets** in 2.1.0 (`launch`, `device`, `helper`, `desktop`, `hub`,
   `broker`, `relay`, `setup`; C5e's 3/12 and P2's 4/14 are historical; see `docs/RELEASE.md`).
3. **Tag and publish**: `git tag -a v<v> -m "..." && git push origin v<v>`. `installer.yml` runs
   `linux-artifacts` (role contract + native hub/broker/relay) and then `windows-installer`
   (`needs: linux-artifacts`): it downloads the Linux artifact, builds launch/device/helper, the
   Electron payload and NSIS, stages all eight roles, and creates/uploads the 22-asset draft on the
   tag. When Actions cannot start a job, assemble the release from the local build and say so in the
   notes.
4. **Publish the checksums** and point the mirror's README at the new version. `--login-link` and
   `--set-workspace-mesh` are device/hub one-shot commands carried by the Linux hub asset (and
   `hub-ceremony.sh --set-mesh`), not helper flags.

The full procedure, the evidence it must produce and the rollback are in [RELEASE.md](RELEASE.md).

## Where operations live

| Operation | Document |
|---|---|
| publishing, deploying and proving a release | [RELEASE.md](RELEASE.md) |
| deploying the 2.1.0 hub on `vm2`, switching origin, retiring 9VH, rolling back | this section; [deploy/runbooks/m6-cutover.md](../deploy/runbooks/m6-cutover.md), [rollback.md](../deploy/runbooks/rollback.md), [deploy/hub/README.md](../deploy/hub/README.md) |
| rotating the workspace epoch (M5 fixture drill; M6 B7 live procedure) | [Epoch-rotation drill (M5)](#epoch-rotation-drill-m5); `scripts/deploy/c5b-m4m5-drill.sh`; [m6-cutover.md](../deploy/runbooks/m6-cutover.md) |
| migrating the 9VH console state and backing up/restoring hub state | [control-store-migration.md](../deploy/runbooks/control-store-migration.md); `scripts/deploy/hub-state.py` |
| the device browser: pack, discovery, diagnostics | [operations/device-browser.md](operations/device-browser.md) |
| gate memory and process hygiene on the build host | [operations/gate-memory.md](operations/gate-memory.md) |
| the public MCP door (`mcp.saisi.online`) | [mcp-endpoint.md](mcp-endpoint.md) |
| the product UX standard every UI lane is held to | [ux-quality-bar.md](ux-quality-bar.md) |
| the runtime map and repository layout | [ARCHITECTURE.md](ARCHITECTURE.md) |
| the documentation index | [README.md](README.md) |
