# Environment reference

Every environment variable the product reads, in one place: what reads it, what it does when it is
unset, what values it accepts, and how to roll it back. This page is a map of the source, not a
policy of its own; where a variable is described elsewhere, this page is the index and the other
page is the story.

**How to read the tables**

- **Read at** is `file:line` in this repository at the commit that added this page. A line number
  drifts; the flag name is the contract.
- **Default** is what happens when the variable is absent (or, for shell scripts, unset).
- **Values** are literal. Gates accept exactly the literal `1` unless the row says otherwise - no
  trimming, no case folding, so `true`, `on`, `01` and a padded `1 ` are all *off*. This is
  deliberate: a malformed value fails closed instead of being normalised into a rollout stage.
- **Class** is one of:

  | Class | Meaning |
  |---|---|
  | `operator` | A deployment fact (path, port, endpoint, key). Only an operator or an installer sets it. |
  | `operator-gate` | A rollout or authority gate. Enable only in a recorded operator window, with the rollback at hand; a gate whose default is on says so in its Default column. |
  | `system` | Set by the product itself for a child process. Not an operator's to set. |
  | `dev` | A developer or recovery convenience. Never a production default. |
  | `test` | Read only by a test or a test harness. |
  | `build` | Compile-time: read by `build.rs` or `option_env!`, baked into the binary. |
  | `client` | A convention for a client's own configuration. The server never reads it. |

- **Rollback** is `unset` when removing the variable (and restarting the process that read it, if it
  read it once at startup) restores the previous behaviour. `rebuild` means the value is compiled
  in and only a rebuild and re-release changes it. `n/a` means the product owns the value.

## Device runtime and deployment facts

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_INSTALL` | `device/device/src/config.rs:428`; `device/device/src/main.rs:437`; `device/device/src/enroll.rs:771` | none: `--install` or this variable is required | path | The install root the launcher owns; an alternative to `--install` for the serving app and for the update-stage invocation. | operator | unset |
| `SUMMRISE_DATA` | `device/device/src/config.rs:434`; `device/device/src/main.rs:709,797,836`; `device/device/src/enroll.rs:768`; `device/desktop-electron/src/device-port.js:23-26` | device: none, required; Electron desktop: `%ProgramData%\Summrise` | path | The data directory `state.json`, the token, the workspace, `console.json` (device/launcher) and `device.port` live under; also the fallback for `--data` in the maintenance subcommands, and how the desktop host (for `device.port`) finds the device. | operator | unset |
| `SUMMRISE_PORT` | `device/device/src/config.rs:441`; `device/desktop-electron/src/hub-entry.js:37`; `device/launch/src/win.rs:342` | `7737` | TCP port `0..=65535` for the device parser (0 = ephemeral bind); the desktop host reader refuses 0 | The loopback HTTP port the device serves on (and the port the desktop host and launcher look for). | operator | unset |
| `SUMMRISE_TOKEN_FILE` | `device/device/src/config.rs:447` | `<data>/token` | path | The file holding the device's bearer token. | operator | unset |
| `SUMMRISE_FILES_ROOT` | `device/device/src/config.rs:452` | `<data>/workspace` | path | The sandbox root the files tools may read and write. | operator | unset |
| `SUMMRISE_FILES_SHARED_ROOT` | `device/device/src/config.rs:455` | unset: no `shared` root | path | A second, named `shared` files root (for example a mounted volume). | operator | unset |
| `SUMMRISE_CONSOLE_URL` | `device/device/src/config.rs:458` | unset = console link off | `ws`, `wss`, `http` or `https` URL | The console this device registers with and serves over an outbound channel. Must be paired with the token file. The desktop host does **not** read it; it uses `SUMMRISE_HUB_ORIGIN` and the hub-origin file below. | operator | unset |
| `SUMMRISE_CONSOLE_TOKEN_FILE` | `device/device/src/config.rs:461` | unset: must be paired with the URL | path | The console registration response (`{id, token}` or `<id> <token>`). | operator | unset |
| `SUMMRISE_MESH_BROKER` | `device/device/src/config.rs:480` | unset: mesh link off | broker origin URL | The mesh rendezvous broker (legacy one-element spelling). | operator | unset |
| `SUMMRISE_MESH_BROKERS` | `device/device/src/config.rs:483` | unset | comma-separated broker origins | The broker set; must agree with the legacy spelling when both are given. | operator | unset |
| `SUMMRISE_MESH_RELAY` | `device/device/src/config.rs:486` | unset | `host:port` | The relay floor; refused without a broker. | operator | unset |
| `SUMMRISE_MESH_RELAYS` | `device/device/src/config.rs:489` | unset | comma-separated `host:port` | The relay set; must agree with the legacy spelling. | operator | unset |
| `SUMMRISE_MESH_STUN` | `device/device/src/config.rs:492` | unset | `host:port` | The STUN reflector that names this device's published address; refused without a broker. | operator | unset |
| `SUMMRISE_ENTRY_SUBKEY_MIN_EPOCH` | `device/device/src/entry/subkey.rs:19`; read through `device/device/src/node/epoch.rs:211` | unset: floor 0 (the persisted floor and `control.min_epoch` still apply) | decimal epoch `N` (a malformed value revokes nothing, floor 0) | The deployment floor for every epoch-subkey check (entry trust, principal/grant/control-fact admission, revocations); the effective floor is `max(this, persisted workspace-pin floor, control.min_epoch)`. Never lowers the persisted floor. | operator | unset + restart (raising only; the persisted floor is not lowered) |
| `SUMMRISE_SUPERVISED` | `device/device/src/config.rs:373`; read by the installer at `device/installer/summrise.nsi:293,316` | unset = not supervised | `1` | Marks a child started by the launcher, so it may exit after a panel enrolment and trust it will be restarted; the installer relays its stop instead of killing itself. | system | n/a |

## Hub role, root anchor and ceremony flags (M4a, B-7)

The hub role and its custody ceremony are CLI flags and `role.json` facts, not environment
variables; the procedure is in [OPERATIONS.md](OPERATIONS.md#the-hub-role-and-key-custody-m4a).
The flags are read once at startup (or by the one-shot ceremony mode) and have no env spelling.

| Flag / field | Read at | Values | What it does |
|---|---|---|---|
| `--root-public-key-file <file>` | `device/device/src/config/consts.rs:99`; `device/device/src/config/role_file.rs` (`ControlDeployment.root_public_key_file`) | path to one 64-lowercase-hex Ed25519 public key (optional trailing newline) | Configures the workspace root anchor for a hub (also the `--designate-hub` and `--control-bump-epoch` modes; **not** required by `--set-workspace-mesh`, whose mesh record is admin state rather than epoch custody). Precedence: flag > `control.root_public_key_file` > compiled build pin; a configured anchor and a real build pin must be equal (`root_anchor_mismatch`). A node carrying the flag is refused as a misplaced hub fact. |
| `control.root_public_key_file` | `device/device/src/config/role_file.rs` | path relative to `<data>` or absolute | The `role.json` form of the same configured anchor. |
| `control.subkey_key_file`, `control.subkey_certificate_file`, `control.min_epoch`, `control.store_dir` | `device/device/src/config/role_file.rs` | paths / epoch | The hub's epoch subkey seed, root-signed certificate, accepted epoch floor and control store directory (defaults `control/subkey.seed`, `control/subkey.cert.json`, `0`, `control`). |
| `--subkey-key-file`, `--subkey-certificate-file`, `--subkey-min-epoch` | `device/device/src/config/flags.rs` | hub role / ceremony only | Dev/test overrides of the custody paths and floor, fact by fact over `role.json`. |
| `--subkey-init --epoch N --key-out <file> [--pub-out <file>]` | `device/device/src/ceremony.rs:41` | epoch >= 1; new file | One-shot: generates the epoch-N subkey seed (`0600`, refuses an existing file), prints or writes the public key, exit 0/2. |
| `--sign-subkey --root-key-file <seed> --epoch N --subkey-public-key <64hex> [--issued-at-ms <ms>] --out <cert.json>` | `device/device/src/ceremony.rs:43` | holder root seed (owner-only), epoch, public key | Holder-side one-shot: signs the epoch certificate, writes `0600` JSON, never prints the seed. |
| `--control-bump-epoch --data <data> --expect-epoch N` | `device/device/src/ceremony.rs:45` | stopped hub data dir | One-shot offline bump N -> N+1: holds `control.lock`, requires the store to be at N and the N+1 subkey certificate to chain under the floor, persists `grant_epoch = N+1` plus one audit row, prints the new epoch. Never hot-reloads a running hub. |
| `--set-workspace-mesh --data <data> (--broker <URL> --pin <hex> [--pin <hex>] \| --clear)` | `device/device/src/ceremony.rs:47` | stopped hub data dir; 1-2 64-lowercase-hex Ed25519 pins for a set; `--clear` takes no broker/pin | One-shot offline workspace mesh record: holds `control.lock` (`hub_store_locked` if the hub is running), requires the store hub-bound to this hub (`hub_unbound`/`hub_mismatch`), validates through `Workspace::set_mesh` (the mesh crate's policy: distinct Ed25519 pins, at most two; `https` needs a pin; plaintext only loopback/private and with no pin) or clears via `Workspace::clear_mesh`, persists `workspace.json` atomically plus one `workspace.mesh` audit row, and prints the public broker/pins (or the cleared record). No root anchor, subkey chain or epoch check; the epoch never moves. Closed refusals: `hub_store_locked`, `hub_store_invalid`, `hub_unbound`, `hub_mismatch`, `invalid_mesh_broker`, `invalid_mesh_pin`, `too_many_mesh_pins`, `workspace_persist_failed`; exit 0/2. |
| `--designate-hub --data <data>` | `device/device/src/hub.rs` | hub data dir | One-shot: binds `workspace.hub` to this device's node id, self-enrolls the hub row, publishes the current epoch fact, prints the inventory and exits; no listener. |

**Deployment tooling around those flags** (all shell/Python under `scripts/deploy/`, no product
runtime change): `install-hub.sh` renders `role.json` with `control.root_public_key_file:
"secrets/root.pub"` (or `--no-root-anchor` for a build-pin-only deployment), copies a supplied
`--root-public-key-file` to `<data>/secrets/root.pub` (0600) and refuses a silent replacement;
`hub-ceremony.sh` wraps `--subkey-init`/`--sign-subkey`/`--install-cert`/`--control-bump-epoch`/
`--set-mesh`/`--clear-mesh`/`--check` (certificate JSON is `{"epoch","public_key","issued_at_ms","signature"}`, 7-day
`MAX_SUBKEY_CERT_AGE_MS`, no `signed_epoch` field; renewal is same-epoch `--sign --from-cert` +
`--install-cert`); `hub-state.py` backs up/verifies/restores the data dir (`control/`, `role.json`,
`secrets/`, `identity.key`, `entry-sessions.json`, `events.jsonl`, `workspace/`, `mesh/broker.key`);
`hub-acceptance.sh` B2 requires a named root anchor and a live 7-day certificate and allows
`identity.key`; its B2 also accepts only the verified post-import mesh record delta written by
`--set-mesh` (pre-mesh `workspace.json` bytes must still hash to the import manifest), while C1
stays strict (`mesh.broker` == broker URL; `--print-pin` in `mesh.pins`); `migrate-control-state.py`
is import-only and never synthesizes a `mesh` record; `mirror-pointer.py` verifies the static mirror
pointer/leaf set against the final
8-role/22-asset (or C5e 3/12 interim) shape. Procedures: `docs/OPERATIONS.md` "Deploying the 2.1.0
hub" and `deploy/runbooks/m6-cutover.md`. `SUMMRISE_MESH_RELAY` remains the only deployment env
fact in the hub unit; no secret is ever put in the unit or argv.

## Desktop host (P2)

The Electron desktop host (`device/desktop-electron`, `SummriseDesktop.exe`) is the one desktop
shell; the old Rust desktop shell and its window-only fallback are gone. The host reads the
device/deployment variables above (`SUMMRISE_DATA`, `SUMMRISE_PORT`, and for its helper the
`SUMMRISE_CHROME*` family, read by `device/helper/src/helper.rs`) plus these three:

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_HUB_ORIGIN` | `device/desktop-electron/src/hub-entry.js:34`; `device/desktop-electron/src/main.ts:252` | unset: the local entry's `GET /session` `hub_origin`, then `<install>\etc\hub-origin.txt`, then `https://console.saisi.online/`; an empty string means explicitly no hub | `http://` or `https://` origin (`scheme://host[:port]`, no path/query/userinfo); invalid values fail closed to the local entry | The hub page the main window opens first when `GET <hub>/health` answers a 2xx JSON object; otherwise the local entry is the fallback. Precedence is `--hub-origin` argv > this env > local `/session` > file > product default (the env is present-empty aware: present and empty removes the hub). The file is `<install>\etc\hub-origin.txt`, one origin, operator-written; no installer writes it. | operator | unset |
| `SUMMRISE_WINDOW_STATE` | `device/desktop-electron/src/main.ts:114` | on | `0` = off; anything else (including unset) = on | Persists and restores the main window position/size, maximized flag and per-origin zoom in `%LOCALAPPDATA%\Summrise\desktop-window.json`. Read once at process start; off never reads or writes the file. `--check-window` never reads or writes it regardless. | dev | unset |
| `SUMMRISE_START_VISIBLE` | `device/desktop-electron/src/main.ts:153` | on: the window is shown at launch | `0` = tray-first start; anything else (including unset) = shown | The normal launch shows the main window; `0` restores the previous tray-first behaviour. Closing the window hides to the tray in either mode. The Run value and shortcuts never pass `--show`; `--show` is tolerated on old links but no longer changes the start mode (the env alone decides). | operator | unset |

## Rollout gates (default off)

These are the flags a rollout turns on one at a time. Off is the legacy path, byte for byte. The
round that added the last group of them also added `SUMMRISE_NODE`,
`SUMMRISE_C1_ASSERTIONS`, `SUMMRISE_C1_VERIFY`, `SUMMRISE_C4_MAX_AGE`,
`SUMMRISE_C4_EPOCH_CONFIRM`, `SUMMRISE_P5_DIAL` and `SUMMRISE_P3_PRINCIPALS`.

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_NODE` | `device/device/src/console.rs:55,62` | off | `1` | The console-channel identity check: the channel's device id must name this node's identity. | operator-gate | unset |
| `SUMMRISE_P3_CLAIMS` | `device/console/src/control_plane.rs:20,24` | off | `1` | The console emits the signed enrolment credential in the registration answer and the token file. | operator-gate | unset |
| `SUMMRISE_P3_PRINCIPALS` | `device/console/src/http.rs:332` | off | `1` | The principal control plane: members, join codes, role revocation. | operator-gate | unset |
| `SUMMRISE_C1_ASSERTIONS` | `device/console/src/http.rs:334` | off | `1` | Mounts the principal-assertion mint (`POST /principal/assertion`). | operator-gate | unset |
| `SUMMRISE_CONSOLE_ALLOWED_ORIGINS` | `device/console/src/http.rs` (`parse_allowed_origins`) | unset: derive from the request Host | comma-separated whole origins, e.g. `https://console.example.com` (http/https only, no path, no wildcard; a bare host fails startup) | The only origins a cookie-ambient state-changing request may carry (CSRF-1 origin gate). Set it behind a public edge; derivation is a loopback/dev fallback. | operator-gate | unset |
| `SUMMRISE_CONSOLE_SECURE_COOKIE` | `device/console/src/http.rs` (`parse_secure_cookie`) | unset: automatic (Secure on, except plain-HTTP loopback) | `1` (always Secure), `0` (never Secure; startup warns) | The session cookie's `Secure` attribute. A plaintext LAN deployment needs `0` or browsers refuse the cookie and login is unavailable. | operator-gate | unset |
| `SUMMRISE_C1_VERIFY` | `device/device/src/remote.rs:34` | off | `1` | The device reads and verifies the principal credential carried in a frame. | operator-gate | unset |
| `SUMMRISE_C4_MAX_AGE` | `device/device/src/remote.rs:52` | off | `1` | Bounds the remaining life of every epoch-bearing credential this device admits to the console's maximum age plus the clock skew. | operator-gate | unset |
| `SUMMRISE_C4_EPOCH_CONFIRM` | `device/device/src/remote.rs:90` | off | `1` | Refuses an equal-epoch credential while the device's epoch pin has not been confirmed by a signed fact. | operator-gate | unset |
| `SUMMRISE_P5_DIAL` | `device/device/src/config.rs:115,126` | off | `1` | The device may dial a peer over the mesh on a second session; off joins no session and reads no route. | operator-gate | unset |
| `SUMMRISE_P5_ROUTE` | `device/console/src/router.rs:189` (`ROUTE_GRANT_FLAG`) | off | `1` | The console's peer door answers a signed `RouteGrant` naming the target's broker candidates, so an entry node can dial instead of answering `unavailable`; off answers exactly the pre-route resolution and device id. | operator-gate | unset |
| `SUMMRISE_P5_MESH` | `device/device/src/remote.rs:41`; `device/device/src/mesh.rs:116` (doc) | off | `1` | The P5 callee: a served frame's optional `route` member is read and bound inside the one admission pass; off ignores the member exactly as a device that predates P5. | operator-gate | unset |
## Default-on gates

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_C2_RELAY_SET` | `device/mesh/src/session.rs:1760` (read in `relay_channel`; the name is the const at `:1963`, predicate `:1969-1971`) | on | `0` = off; anything else (including unset) = on | The relay-set path: a pair meets on a relay chosen from the configured set and the session id carries it (`<32 hex>@<relay>`), so a target refuses a relay it does not configure. `0` restores the legacy random session id and the primary relay. | operator-gate | set `0` |
| `SUMMRISE_P4_ROUTER` | `device/console/src/router.rs:170,181`; `device/console/src/http.rs:9187` | on | `0` = off; anything else (including unset) = on | The MCP door resolves a `mcp://` `device` argument through the service router instead of its inline arm. `0` restores the inline arm byte for byte; a bare device id or name is unaffected either way. | operator-gate | set `0` |
| `SUMMRISE_P5_ENTRY` | `device/device/src/entry/browser/door.rs:24` (const), `:37` (read), `:85` (`from_config` facts gate) | on when the facts exist (resolved root anchor and a mesh broker); `0` disables | `0` = off; anything else (including unset) = on | Mounts the browser call door (`POST /entry/mcp`) on the hub entry when its facts exist: the entry verifies the page's assertion as a fact, writes one ingress/routing row, forwards the call over the mesh and relays the answer. Without the facts, or with `0`, the route is the closed `404 entry_route_unknown`. | operator-gate | set `0`; restart the hub |

## Console delivery and data-plane stage

Both are console-side and both change how a call's facts or frames are delivered. Neither
authorizes anything: the device still makes the one admission decision and writes the one audit row.

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_C4_CONTROL_ACK` | `device/console/src/channels.rs:326` (helper `:320-328`, retried at `:797`) | on | `0` = off; anything else (including unset) = on | The console's epoch delivery obligation: it waits for the device's acknowledgement and retries owed facts instead of one best-effort write. The device's status member stays additive and ignored. | operator-gate | set `0`; read once per process, so restart the console |
| `SUMMRISE_P6_CUTOVER` | `device/console/src/cutover.rs:22,88`; validated at startup at `device/console/src/main.rs:125`; re-read for `/health` at `device/console/src/cutover.rs:155` | `legacy` | `legacy`, `shadow`, `cutover` - exact lowercase only; anything else is a startup error | The staged data-plane cutover: `legacy` keeps every call on the console relay, `shadow` observes an issuable route beside the relay answer, `cutover` sends a call with an issuable route over the mesh and falls back to the relay per call. A stage authorizes nothing, and with no route issuer in this build (`cutover.rs:31`) a `cutover` stage is reported but never served. | operator-gate | unset or `legacy` |

## Browser and browsing

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_CHROME` | `device/device/src/capabilities/browser.rs:428`; `device/device/src/browse/broker.rs:1238`; `device/helper/src/helper.rs:196` | unset: the managed pack, then the conventional Chrome/Chromium/Edge paths | path to an existing file | Overrides the browser executable. A stale value falls through, it does not hide an installed browser. | dev | unset |
| `SUMMRISE_BROWSER_VISIBLE` | `device/device/src/capabilities/browser.rs:889` | headless | any value except `0` = visible | Opens the browser in the user's visible session instead of headless. | dev | unset |
| `SUMMRISE_CHROME_NO_SANDBOX` | `device/device/src/capabilities/browser.rs:900` (helper `:899-901`, used at `:1444`) | off: Chrome runs with its OS sandbox | any value except `0` = on | Adds `--no-sandbox` to the Chrome launch. Needed only on a host that cannot give Chrome a sandbox (no unprivileged user namespace and no setuid helper); it lowers the browser's isolation, so it is an explicit operator choice. | dev | unset |
| `SUMMRISE_BROWSE_BROKER` | `device/device/src/capabilities/browser.rs:4063,4087` | `off` | `off`, `shadow`, `on` (value is trimmed before matching; anything else = off) | The Rust CDP broker rollout: `shadow` records without taking over, `on` serves browsing through the broker. | operator-gate | unset |
| `SUMMRISE_BROWSE_TOKEN` | `device/device/src/browse/broker.rs:40,546`; set into the child at `device/device/src/capabilities/browser.rs:4065,4330` | none: the broker refuses to start without it | non-empty token | Authenticates the broker child the browser capability spawns. | system | n/a |
| `SUMMRISE_BROWSE_ALLOW_SYSTEM_BROWSER` | `device/device/src/browse/broker.rs:41,1239` | off | `1` | Lets the broker fall back to a system browser when the managed pack is missing. | dev | unset |
| `SUMMRISE_BROWSE_ALLOW_HOSTS` | `device/device/src/browse/broker.rs:42,1378` | empty | hosts separated by `,`, space or `;` | Extra hosts the URL policy allows beyond loopback. Widens what the browser may reach. | operator | unset |
| `SUMMRISE_BROWSE_ALLOW_UNLIMITED` | `device/device/src/winsys.rs:26,129` (Unix only) | off | `1` | Bypasses the browser's memory ceiling when the cgroup limit cannot be enforced. | dev | unset |

## Plugin host

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_PLUGIN_BROKER_ENDPOINT` | `device/plugin-sdk/src/lib.rs:103`; `device/kiln/src/bin/kiln-plugin.rs:28` | unset: no broker endpoint | endpoint string | The private per-plugin broker endpoint, injected by the host (`device/plugin-host/src/host.rs:664`). | system | n/a |
| `SUMMRISE_PLUGIN_BROKER_TOKEN` | `device/plugin-sdk/src/lib.rs:107` | unset: no token | token | The broker's per-plugin token, injected by the host (`host.rs:669`). | system | n/a |

## Build-time seams

These are read at compile time. A running process cannot change them, and the value is part of the
binary's identity.

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_LAUNCHER_PUBKEY` | `device/launch/src/lib.rs:69` | zero placeholder: every seed is refused by name | hex Ed25519 public key | Pins the launcher key - the install boundary. Changing it is a full-reinstall boundary. | build | rebuild |
| `SUMMRISE_RELEASE_PUBKEY` | `device/launch/src/lib.rs:81`; `device/device/src/update.rs:84` | zero placeholder: updates fail closed | hex Ed25519 public key | Pins the release key that signs manifests and artifacts. | build | rebuild |
| `SUMMRISE_CONSOLE_GRANT_KEY` | `device/device/src/console.rs:78`; resolved as the hub root anchor in `device/device/src/hub.rs` (`build_root_pin`) and `device/control/src/config.rs` (`load_root_anchor`) | all-zero placeholder: hub boot refuses `root_anchor_missing` unless `--root-public-key-file`/`control.root_public_key_file` names an anchor; the mesh link never arms without a real build pin | hex Ed25519 public key | Pins the workspace root anchor at build time: grants, assertions, enrollment credentials, the hub's epoch subkey certificate chain and mesh trust verify against it. A configured root anchor and a real build pin must agree (`root_anchor_mismatch`); a placeholder build with a configured anchor may boot a hub but does not arm the mesh. | build | rebuild |
| `SUMMRISE_BUILD_VERSION` | `device/console/build.rs:17`; `device/build/versioninfo.rs:155` | `CARGO_PKG_VERSION` | version string | Stamps the console and the Rust Windows VERSIONINFO. The Electron payload's version is not an environment variable: `installer.yml` and `publish-canary.bash` inject it through electron-builder's `extraMetadata` (packaged asar `package.json`/`app.getVersion()`), then `pe-face` stamps `$VERSION.0` into the PE; the committed `device/desktop-electron/package.json` stays `0.2.0`. | build | rebuild |
| `SUMMRISE_VERSIONINFO_FILENAME` | `device/build/versioninfo.rs:165` | `<crate>.exe` | file name | The executable file name embedded in the Windows VERSIONINFO (the resource file itself is `versioninfo.rc`). | build | rebuild |
| `WINDRES` | `device/build/versioninfo.rs:126` | unset: search for a resource compiler | path to an existing executable | The resource compiler used to stamp the Windows VERSIONINFO; a path that does not exist fails the build by name. | build | unset |

## Release, packaging and deploy scripts

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_BROWSER_SOURCE` | `scripts/publish-canary.bash:312` | unset: no browser pack source | directory | The browser pack source for a publish. | operator | unset |
| `SUMMRISE_SIGN_PFX` | `scripts/publish-canary.bash:105` | empty: unsigned | path | The signing certificate for the publish. | operator | unset |
| `SUMMRISE_SIGN_PASSWORD` | `scripts/publish-canary.bash:106` | empty | password | The signing certificate's password. Secret. | operator | unset |
| `SUMMRISE_SIGN_TIMESTAMP` | `scripts/publish-canary.bash:107` | `http://timestamp.digicert.com` | URL | The timestamp authority for signing. | operator | unset |
| `SUMMRISE_KEYS_DIR` | `scripts/rehearse-release.sh:17`; `scripts/release-canary.sh:23` | `$HOME/canary-kit-archive-2026-10-22/keys` | directory | The release key archive the canary reads. | operator | unset |
| `SUMMRISE_MIRROR` | `scripts/release-canary.sh:21` | required for a canary | URL | The public mirror the canary publishes to. | operator | unset |
| `SUMMRISE_MIRROR_DIR` | `scripts/release-canary.sh:22` | required for a canary | directory | The directory that mirror serves. | operator | unset |
| `SUMMRISE_CONSOLE` | `scripts/release-canary.sh:35` | unset: console verification skipped | URL | The console to verify against. | operator | unset |
| `SUMMRISE_CONSOLE_VERSION` | `scripts/release-canary.sh:37` | unset: any version | version | The console version the verification expects. | operator | unset |
| `SUMMRISE_CONSOLE_HOST_DEVICE` | `scripts/console-deploy.sh:29` | `4c718d6e…b11f687` (DESKTOP-9VH92BJ) | device id | The console host device a deploy targets. | operator | unset |
| `SUMMRISE_CONSOLE_HOST_NAME` | `scripts/console-deploy.sh:30` | `DESKTOP-9VH92BJ` | device name | The console host name a deploy targets. | operator | unset |
| `SUMMRISE_CONSOLE_ORIGIN` | `scripts/stage-console-deploy.bash:51` | `http://127.0.0.1:19000` | origin | The console origin the staged deploy must match. | operator | unset |
| `SUMMRISE_RELAY_HOST` | `scripts/push-via-relay.sh:11` | `100.79.21.110` | host | The SSH relay used to push. | operator | unset |
| `SUMMRISE_RELAY_USER` | `scripts/push-via-relay.sh:12` | `ubuntu` | user | The relay's SSH user. | operator | unset |
| `SUMMRISE_RELAY_KEY` | `scripts/push-via-relay.sh:13` | `$HOME/.ssh/imported/oci-ssh-key-2026-09-08.key` | path | The relay's SSH key. | operator | unset |
| `SUMMRISE_RELAY_SOCKS_PORT` | `scripts/push-via-relay.sh:14` | `1080` | port | The local SOCKS port the relay opens. | operator | unset |
| `SUMMRISE_ORPHAN_PROFILE_PREFIXES` | `scripts/kill-orphan-browsers.sh:121` | empty | colon-separated profile prefixes | Extra browser profile directories the orphan sweep may kill. | operator | unset |
| `SUMMRISE_LIVE_CONSOLE` | `scripts/mirror-proof-console.sh:22` | `https://console.saisi.online` | origin URL | The live console origin the mirror proof compares against. | operator | unset |
| `SUMMRISE_MIRROR_CONSOLE` | `scripts/mirror-proof-console.sh:23` | `http://127.0.0.1:17736` | origin URL | The staged mirror origin it compares. | operator | unset |
| `SUMMRISE_LIVE_ENTRY` | `scripts/mirror-proof-entry.sh:79` | none: `--live-origin` or this variable is required | `http://` or `https://` entry origin without a trailing slash | The live hub-entry origin the entry mirror proof compares against (plain `http://` for a local/CI hub entry; the proxy's `https://` name for a deployment). | operator | unset |
| `SUMMRISE_MIRROR_ENTRY` | `scripts/mirror-proof-entry.sh:80` | none: `--mirror-origin` or this variable is required | `http://` or `https://` entry origin without a trailing slash | The staged mirror hub-entry origin it compares; must differ from the live origin. | operator | unset |
| `SUMMRISE_LAUNCHER_SEED` | `.github/workflows/installer.yml:89` | unset: the CI build fails | hex seed | The launcher signing seed the release CI derives the public key from. Secret. | operator | unset |
| `SUMMRISE_RELEASE_SEED` | `.github/workflows/installer.yml:90` | unset: the CI build fails | hex seed | The release signing seed. Secret. | operator | unset |

## Test and dev harness

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_CHROME_PROFILE` | `device/launch/tests/windows_lifecycle.rs:1064,1068` | unset | path | The Chrome profile the Windows lifecycle test inspects. | test | unset |
| `SUMMRISE_FORWARD_VIA` | `device/device/tests/forward_wire.rs:244`; `scripts/measure-forward-concurrency.py:231` | unset: the ignored e2e refuses to start | `user@host:port` | The SSH server the real-sshd forward e2e connects through. | test | unset |
| `SUMMRISE_FORWARD_KEY` | `device/device/tests/forward_wire.rs:246`; `scripts/measure-forward-concurrency.py:232` | unset: the ignored e2e refuses to start | path | The client key for that e2e. | test | unset |
| `SUMMRISE_FORWARD_SSHD_CONFIG` | `scripts/measure-forward-concurrency.py:356` | `/etc/ssh/sshd_config` | path | The sshd config the measurement reads. | test | unset |
| `SUMMRISE_RELEASE_TEST_SIGNER` | `scripts/test-stage-release-bundle.py:41`; `.github/workflows/ci.yml:85` | empty | path | The signer binary the release-bundle test uses. | test | unset |
| `SUMMRISE_RELEASE_TEST_ROOT` | `scripts/test-stage-release-bundle.py:46`; `.github/workflows/ci.yml:86` | empty | directory | The test's working root. | test | unset |
| `SUMMRISE_RELEASE_TEST_LEGACY_SIGNER` | `scripts/test-stage-release-bundle.py:57` | empty | path | The legacy signer the test verifies against. | test | unset |

## Client-side conventions

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_TOKEN` | Not read by the server; documented for MCP clients at `device/console-page/web/src/ConnectSheet.tsx:68,71` | none | bearer token | The name a client (Codex and others) is told to put its bearer token in. The server reads the `Authorization` header, never this variable. | client | unset |
| `SUMMRISE_GRANT` | Not read by the server; an example at `docs/CONNECT-MCP.md:485,488-489` | none | hex grant | A client process's own variable in the grant example. | client | unset |

## Other product variables (no `SUMMRISE_` prefix)

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `KILN_STATE` | `device/kiln/src/build.rs:188` | `$HOME/.local/share/kiln/state` | directory | The Kiln job store root. | dev | unset |
| `KILN_SUPERVISOR_BIN` | `device/kiln/src/build.rs:318` | unset: the built binary | path | The supervisor binary Kiln starts. | dev | unset |
| `KILN_CONFIG` | `device/kiln/src/cli.rs:75` | `$XDG_CONFIG_HOME/kiln/projects.json`, else `$HOME/.config/kiln/projects.json` | path | The owner-only work configuration. | dev | unset |
| `CHROME` | `scripts/layout-gate.mjs:158`; `scripts/perf-gate.mjs:197,537`; `scripts/device-ui-a11y.test.mjs:123` | unset: search `google-chrome`, `chromium`, … | path | The browser executable the UI gates use. | test | unset |
| `CONSOLE_BROWSER` | `scripts/console-live-check.mjs:54`; `device/console-page/web/scripts/a11y-audit.mjs:1307` (use), `:1312` (message); `device/console-page/web/scripts/screenshot.mjs:2374` (use), `:2382` (message) | `/usr/bin/google-chrome` in the live check | path | The browser the console harnesses use. | test | unset |
| `PERF_GATE_CHROME` | `scripts/perf-gate.mjs:197` | unset: `CHROME` or the built-in default | path | A second browser override for the perf gate. | test | unset |
| `PLAYWRIGHT_BROWSERS_PATH` | `scripts/layout-gate.test.mjs:19` | `$HOME/.cache/ms-playwright` | directory | Where Playwright browsers are found. | test | unset |
| `HELLO_GREETING` | `examples/plugins/hello/plugin.ps1:11` | `hi` | string | The greeting the example plugin prints. | dev | unset |

## Names that are not flags

The product also uses `SUMMRISE_`-prefixed strings that are **not** environment variables. They are
markers written into test fixture pages, fake browser output, or pty output so a test can assert it
saw the right thing, plus a browser window global. They must not be documented as flags or set by an
operator:

`SUMMRISE_A_NAVIGATED`, `SUMMRISE_CDP_OK`, `SUMMRISE_CDP_SECOND`, `SUMMRISE_CDP_SLOW`,
`SUMMRISE_CONPTY_OK`, `SUMMRISE_CONPTY_OKESC`, `SUMMRISE_DURABLE_ACCEPT_9F3A`,
`SUMMRISE_EXIT_MARKER`, `SUMMRISE_EXIT_T7_WORKER_LIMIT_4C1D`, `SUMMRISE_FRAGMENT`,
`SUMMRISE_LEAKED_TAB`, `SUMMRISE_MACHINE_TARGET`, `SUMMRISE_MCP_TITLE`, `SUMMRISE_MISSING_OWNER`,
`SUMMRISE_PENDING_REFUSAL_7C2B`, `SUMMRISE_PROBE_MARKER`, `SUMMRISE_SHUTDOWN_FIRST`,
`SUMMRISE_SHUTDOWN_SECOND`, `SUMMRISE_TAB_*`, `SUMMRISE_TAB_ONE_TOO_MANY`, `SUMMRISE_UI_*`,
`SUMMRISE_UI_SEEDED_RUN`, `SUMMRISE_WORKER_CLOSE_ONCE_6B21`,
`SUMMRISE_WORKER_CREATION_FAILURE_8B4C`, `SUMMRISE_WORKER_DRAIN_4C77`,
`SUMMRISE_WORKER_SPAWN_REFUSAL_5D1E`, `SUMMRISE_WORKER_WINS_T4F1` (test markers), and
`SUMMRISE_ZH` (a `window` global on the landing page, not an environment variable).
`SUMMRISE_RUNTIME_STOP` and `SUMMRISE_RUNTIME_COMMAND_SHIMS` are NSIS defines, not environment
variables.

## Operator windows: what needs a restart

Environment changes do not reach a running process by themselves. What to restart depends on when
the value is read:

| Change | What to do |
|---|---|
| Device facts read at startup (`SUMMRISE_INSTALL`, `DATA`, `PORT`, `TOKEN_FILE`, `FILES_*`, `CONSOLE_*`, `MESH_*`, `P5_ENTRY`) | Set the variable in the service's environment, then restart the `SummriseLaunch` service (or the device process). A Machine-scope change needs the service restart to be seen. |
| Device gates read when a call needs them (`SUMMRISE_C4_MAX_AGE`, `SUMMRISE_C4_EPOCH_CONFIRM`, `SUMMRISE_BROWSE_*`, `SUMMRISE_CHROME`, `SUMMRISE_CHROME_NO_SANDBOX`, `SUMMRISE_BROWSER_VISIBLE`, `SUMMRISE_P5_DIAL`, `SUMMRISE_P5_MESH`, `SUMMRISE_C1_VERIFY`, `SUMMRISE_NODE`) | Takes effect on the next call; no restart. An already-running browser keeps the executable and sandbox it started with. |
| The mesh relay set (`SUMMRISE_C2_RELAY_SET`) | Takes effect on the next relay connection: it is read each time a relay channel is opened. No restart. |
| Console gates read at startup (`SUMMRISE_P3_PRINCIPALS`, `SUMMRISE_C1_ASSERTIONS`) | Restart the console: they shape its state before the first request. |
| Console gates read at the route (`SUMMRISE_P3_CLAIMS`, `SUMMRISE_P4_ROUTER`) | Takes effect on the next request; no restart. |
| Console delivery and cutover (`SUMMRISE_C4_CONTROL_ACK`, `SUMMRISE_P6_CUTOVER`) | Restart the console: `C4_CONTROL_ACK` is read once (a `OnceLock`) and `P6_CUTOVER` is parsed at startup, where a typo is refused. `/health` re-reads the stage, but that is a report, not the plane a call takes. |
| `SUMMRISE_BROWSE_*`, `SUMMRISE_CHROME`, `SUMMRISE_CHROME_NO_SANDBOX`, `SUMMRISE_BROWSER_VISIBLE` | Nothing for the next request or call; an already-running browser keeps the executable and sandbox it started with. |
| `SUMMRISE_HUB_ORIGIN`, `SUMMRISE_START_VISIBLE`, `SUMMRISE_WINDOW_STATE` for the Electron host | Restart `SummriseDesktop.exe` (quit from the tray and start it again, or sign out/in): all three are read once at process start. `--hub-origin` on a launch overrides the env for that process only; the Run value and shortcuts carry no arguments. |
| The hub-origin file (`<install>\etc\hub-origin.txt`) | Read at boot; restart `SummriseDesktop.exe` to change it. The local `/session` `hub_origin` is authoritative when the local device answers. |
| `SUMMRISE_LIVE_CONSOLE`, `SUMMRISE_MIRROR_CONSOLE` | Nothing: each invocation of `scripts/mirror-proof-console.sh` reads them. |
| `SUMMRISE_LIVE_ENTRY`, `SUMMRISE_MIRROR_ENTRY` | Nothing: each invocation of `scripts/mirror-proof-entry.sh` reads them. |
| Compile-time seams (`SUMMRISE_LAUNCHER_PUBKEY`, `SUMMRISE_RELEASE_PUBKEY`, `SUMMRISE_CONSOLE_GRANT_KEY`, `SUMMRISE_BUILD_VERSION`, `SUMMRISE_VERSIONINFO_FILENAME`, `WINDRES`) | Rebuild and re-release. Changing `SUMMRISE_LAUNCHER_PUBKEY` is a full-reinstall boundary, not an update. The Electron payload's version is injected by electron-builder `extraMetadata` and `pe-face` at build time (see `docs/OPERATIONS.md`), not by an environment variable at runtime. |

## Warnings

- **Never set `SUMMRISE_BROWSE_ALLOW_UNLIMITED` in production.** It is the dev escape hatch that
  accepts an unmeasured browser tree when the memory ceiling cannot be enforced.
- **Never enable the default-off gates in production as a default.** `SUMMRISE_C1_VERIFY`,
  `SUMMRISE_C1_ASSERTIONS`, `SUMMRISE_C4_MAX_AGE`, `SUMMRISE_C4_EPOCH_CONFIRM`,
  `SUMMRISE_P3_CLAIMS`, `SUMMRISE_P3_PRINCIPALS`, `SUMMRISE_P5_DIAL`, `SUMMRISE_P5_MESH` and
  `SUMMRISE_NODE` change admission or authority. They are rollout gates: enable one in a recorded
  operator window, watch it, and keep the rollback (unset) one restart away. `SUMMRISE_P5_ENTRY`
  is the exception that is now default-on once its facts exist: `=0` is the rollback lever for the
  browser call door.
- **`SUMMRISE_CHROME` is a recovery override, not a production setting.** Leave it unset in
  production and treat a missing managed pack as a pack problem, not a reason to point the device at
  some other browser.
- **Never set `SUMMRISE_CHROME_NO_SANDBOX` in production.** It adds `--no-sandbox` to Chrome: a
  browser without its OS sandbox is a lower-isolation browser. Use it only on a host that cannot
  sandbox (and record why); a host that can sandbox must not set it.
- **`SUMMRISE_P6_CUTOVER=cutover` is not a production setting yet.** The route issuer is not in this
  build (`device/console/src/cutover.rs:31`), so the stage is reported in `/health` while every call
  still takes the relay; the report is not proof the mesh plane works.
- **Leave `SUMMRISE_C4_CONTROL_ACK` on in production.** `=0` is the measured rollback for a delivery
  problem, not a tuning knob: it drops the acknowledgement wait and the retry of owed facts.
- **Secrets:** `SUMMRISE_SIGN_PASSWORD`, `SUMMRISE_LAUNCHER_SEED` and `SUMMRISE_RELEASE_SEED` are
  secrets. Never commit them, never echo them into logs, and prefer the CI secret store to a shell.
