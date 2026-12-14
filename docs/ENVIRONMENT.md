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
| `SUMMRISE_DATA` | `device/device/src/config.rs:434`; `device/device/src/main.rs:709,797,836`; `device/device/src/enroll.rs:768`; `device/shell/src/port.rs:35`; `device/desktop-electron/src/device-port.js:24` | device: none, required; shell: `C:\ProgramData\Summrise`; desktop: `%ProgramData%\Summrise` | path | The data directory `state.json`, the token, the workspace, `console.json` and `device.port` live under; also the fallback for `--data` in the maintenance subcommands, and how the shell and desktop find the device. | operator | unset |
| `SUMMRISE_PORT` | `device/device/src/config.rs:441`; `device/shell/src/port.rs:44`; `device/launch/src/win.rs:342` | `7737` | TCP port `0..=65535` for the device parser (0 = ephemeral bind); shell/desktop readers refuse 0 | The loopback HTTP port the device serves on (and the port the shell and launcher look for). | operator | unset |
| `SUMMRISE_TOKEN_FILE` | `device/device/src/config.rs:447` | `<data>/token` | path | The file holding the device's bearer token. | operator | unset |
| `SUMMRISE_FILES_ROOT` | `device/device/src/config.rs:452` | `<data>/workspace` | path | The sandbox root the files tools may read and write. | operator | unset |
| `SUMMRISE_FILES_SHARED_ROOT` | `device/device/src/config.rs:455` | unset: no `shared` root | path | A second, named `shared` files root (for example a mounted volume). | operator | unset |
| `SUMMRISE_CONSOLE_URL` | `device/device/src/config.rs:458`; `device/shell/src/console.rs:30,43` | device: unset = console link off; shell: unset = the default console or `console.json`, and an empty string means "no console" | `ws`, `wss`, `http` or `https` URL | The console this device registers with and serves over an outbound channel. Must be paired with the token file. | operator | unset |
| `SUMMRISE_CONSOLE_TOKEN_FILE` | `device/device/src/config.rs:461` | unset: must be paired with the URL | path | The console registration response (`{id, token}` or `<id> <token>`). | operator | unset |
| `SUMMRISE_MESH_BROKER` | `device/device/src/config.rs:480` | unset: mesh link off | broker origin URL | The mesh rendezvous broker (legacy one-element spelling). | operator | unset |
| `SUMMRISE_MESH_BROKERS` | `device/device/src/config.rs:483` | unset | comma-separated broker origins | The broker set; must agree with the legacy spelling when both are given. | operator | unset |
| `SUMMRISE_MESH_RELAY` | `device/device/src/config.rs:486` | unset | `host:port` | The relay floor; refused without a broker. | operator | unset |
| `SUMMRISE_MESH_RELAYS` | `device/device/src/config.rs:489` | unset | comma-separated `host:port` | The relay set; must agree with the legacy spelling. | operator | unset |
| `SUMMRISE_MESH_STUN` | `device/device/src/config.rs:492` | unset | `host:port` | The STUN reflector that names this device's published address; refused without a broker. | operator | unset |
| `SUMMRISE_SUPERVISED` | `device/device/src/config.rs:373`; read by the installer at `device/installer/summrise.nsi:293,316` | unset = not supervised | `1` | Marks a child started by the launcher, so it may exit after a panel enrolment and trust it will be restarted; the installer relays its stop instead of killing itself. | system | n/a |

## Rollout gates (default off)

These are the flags a rollout turns on one at a time. Off is the legacy path, byte for byte. The
round that added the last group of them also added `SUMMRISE_CONSOLE_PAGE_DIR`, `SUMMRISE_NODE`,
`SUMMRISE_C1_ASSERTIONS`, `SUMMRISE_C1_VERIFY`, `SUMMRISE_C4_MAX_AGE`,
`SUMMRISE_C4_EPOCH_CONFIRM`, `SUMMRISE_P5_DIAL`,
`SUMMRISE_P3_PRINCIPALS` and `SUMMRISE_OPS_STREAM`.

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_NODE` | `device/device/src/console.rs:55,62` | off | `1` | The console-channel identity check: the channel's device id must name this node's identity. | operator-gate | unset |
| `SUMMRISE_OPS_STREAM` | `device/device/src/http.rs:1052,1059`; `device/console/src/ops/mod.rs:48,148` | off | device: `on`, `local`, `relay`; console: `local`, `relay` (an `on` is off for the console) | The Ops stream rollout: `on` opens the legacy wire keys, `local`/`relay` open the frames and the Ops route table (`/ops/health` always answers). | operator-gate | unset |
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
| `SUMMRISE_P5_ENTRY` | `device/device/src/entry/browser.rs:31` (const), `:44` (read), `:158` (armed at startup) | off | `1` | Mounts the browser call door (`POST /entry/mcp`) on the public entry: the entry verifies the page's assertion as a fact, writes one ingress/routing row, forwards the call over the mesh and relays the answer. Off serves only the page and the identity document. | operator-gate | unset |

## Default-on gates

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_C2_RELAY_SET` | `device/mesh/src/session.rs:1760` (read in `relay_channel`; the name is the const at `:1963`, predicate `:1969-1971`) | on | `0` = off; anything else (including unset) = on | The relay-set path: a pair meets on a relay chosen from the configured set and the session id carries it (`<32 hex>@<relay>`), so a target refuses a relay it does not configure. `0` restores the legacy random session id and the primary relay. | operator-gate | set `0` |
| `SUMMRISE_P4_ROUTER` | `device/console/src/router.rs:170,181`; `device/console/src/http.rs:9187` | on | `0` = off; anything else (including unset) = on | The MCP door resolves a `mcp://` `device` argument through the service router instead of its inline arm. `0` restores the inline arm byte for byte; a bare device id or name is unaffected either way. | operator-gate | set `0` |

## Console delivery and data-plane stage

Both are console-side and both change how a call's facts or frames are delivered. Neither
authorizes anything: the device still makes the one admission decision and writes the one audit row.

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_C4_CONTROL_ACK` | `device/console/src/channels.rs:326` (helper `:320-328`, retried at `:797`) | on | `0` = off; anything else (including unset) = on | The console's epoch delivery obligation: it waits for the device's acknowledgement and retries owed facts instead of one best-effort write. The device's status member stays additive and ignored. | operator-gate | set `0`; read once per process, so restart the console |
| `SUMMRISE_P6_CUTOVER` | `device/console/src/cutover.rs:22,88`; validated at startup at `device/console/src/main.rs:125`; re-read for `/health` at `device/console/src/cutover.rs:155` | `legacy` | `legacy`, `shadow`, `cutover` - exact lowercase only; anything else is a startup error | The staged data-plane cutover: `legacy` keeps every call on the console relay, `shadow` observes an issuable route beside the relay answer, `cutover` sends a call with an issuable route over the mesh and falls back to the relay per call. A stage authorizes nothing, and with no route issuer in this build (`cutover.rs:31`) a `cutover` stage is reported but never served. | operator-gate | unset or `legacy` |

## Console page and Ops stamp

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_CONSOLE_PAGE_DIR` | `device/console/src/http/page_host.rs:84` | unset: the embedded page | directory path (an empty value is ignored) | Serves the console page and icon from a runtime directory instead of the embedded build, re-reading it on every request; an unreadable directory is a request-time error, never a silent fallback. | operator | unset |
| `SUMMRISE_OPS_STREAM_MODE` | `device/console-page/web/src/opsFlag.ts:32` | off | `local`, `relay`, anything else = off | A console-web host/test override for the ops flag when the page was not stamped; no Rust process reads it. | test | unset |

## Browser and browsing

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_CHROME` | `device/device/src/capabilities/browser.rs:428`; `device/device/src/browse/broker.rs:1238`; `device/shell/src/helper.rs:281` | unset: the managed pack, then the conventional Chrome/Chromium/Edge paths | path to an existing file | Overrides the browser executable. A stale value falls through, it does not hide an installed browser. | dev | unset |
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

## Shell, launcher and desktop

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_START_VISIBLE` | `device/desktop-electron/src/main.ts:115` | hidden until ready | `1` | Shows the desktop window when it is ready instead of leaving it hidden. | dev | unset |
| `SUMMRISE_CUSTOM_CAPTION` | `device/desktop-electron/src/window-chrome.ts:35,44` | off | `1` | Forces the frameless custom-caption host window on Windows 11 (Windows 10 uses it anyway). | dev | unset |
| `SUMMRISE_AGENT_PORT` | `device/desktop-electron/src/main.ts:151` | the agent's configured port | TCP port | Explicit override of the agent bind port (the legacy agent port). | dev | unset |
| `SUMMRISE_DSH_PORT` | `device/desktop-electron/src/main.ts:491` | the URL policy's default | TCP port | Explicit override of the DSH port. | dev | unset |
| `SUMMRISE_SHELL_EXE` | `device/desktop-electron/src/fallback-shell.ts:45` | the sibling `summrise-shell.exe` derivation | path to an existing executable | Explicit shell executable override for dev machines. | dev | unset |
| `SUMMRISE_HELPER_DATA` | `device/desktop-electron/src/device-port.js:23` | `%ProgramData%\SummriseHelper` | path | The helper data root searched for the user-readable `device.port` (with `SUMMRISE_DATA` as the second root). | dev | unset |

## Build-time seams

These are read at compile time. A running process cannot change them, and the value is part of the
binary's identity.

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_LAUNCHER_PUBKEY` | `device/launch/src/lib.rs:69` | zero placeholder: every seed is refused by name | hex Ed25519 public key | Pins the launcher key - the install boundary. Changing it is a full-reinstall boundary. | build | rebuild |
| `SUMMRISE_RELEASE_PUBKEY` | `device/launch/src/lib.rs:81`; `device/device/src/update.rs:84` | zero placeholder: updates fail closed | hex Ed25519 public key | Pins the release key that signs manifests and artifacts. | build | rebuild |
| `SUMMRISE_CONSOLE_GRANT_KEY` | `device/device/src/console.rs:78` | all-zero placeholder: no console frame is accepted | hex Ed25519 public key | Pins the console grant key. | build | rebuild |
| `SUMMRISE_BUILD_VERSION` | `device/console/build.rs:17`; `device/build/versioninfo.rs:155`; `device/shell/src/app.rs:60` | `CARGO_PKG_VERSION` | version string | Stamps the console, the Windows VERSIONINFO and the shell's About/tray version. | build | rebuild |
| `SUMMRISE_VERSIONINFO_FILENAME` | `device/build/versioninfo.rs:165` | `<crate>.exe` | file name | The executable file name embedded in the Windows VERSIONINFO (the resource file itself is `versioninfo.rc`). | build | rebuild |
| `WINDRES` | `device/build/versioninfo.rs:126` | unset: search for a resource compiler | path to an existing executable | The resource compiler used to stamp the Windows VERSIONINFO; a path that does not exist fails the build by name. | build | unset |

## Release, packaging and deploy scripts

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_DESKTOP_SOURCE` | `scripts/publish-canary.bash:96` | unset: no Electron payload in the publish | directory with `SummriseDesktop.exe` | The desktop payload source for a publish. | operator | unset |
| `SUMMRISE_BROWSER_SOURCE` | `scripts/publish-canary.bash:261` | unset: no browser pack source | directory | The browser pack source for a publish. | operator | unset |
| `SUMMRISE_SIGN_PFX` | `scripts/publish-canary.bash:108` | empty: unsigned | path | The signing certificate for the publish. | operator | unset |
| `SUMMRISE_SIGN_PASSWORD` | `scripts/publish-canary.bash:109` | empty | password | The signing certificate's password. Secret. | operator | unset |
| `SUMMRISE_SIGN_TIMESTAMP` | `scripts/publish-canary.bash:110` | `http://timestamp.digicert.com` | URL | The timestamp authority for signing. | operator | unset |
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
| `SUMMRISE_LAUNCHER_SEED` | `.github/workflows/installer.yml:89` | unset: the CI build fails | hex seed | The launcher signing seed the release CI derives the public key from. Secret. | operator | unset |
| `SUMMRISE_RELEASE_SEED` | `.github/workflows/installer.yml:90` | unset: the CI build fails | hex seed | The release signing seed. Secret. | operator | unset |

## Test and dev harness

| Flag | Read at | Default | Values | What it turns on | Class | Rollback |
|---|---|---|---|---|---|---|
| `SUMMRISE_PANEL_DIR` | `device/device/src/panel.rs:3245` | unset: the ignored test returns | directory | Writes the review panel HTML (`render_panel_for_review`). | test | unset |
| `SUMMRISE_DEVICE_UI_OUT` | `device/device/src/http.rs:9826` | `$CARGO_TARGET_DIR/device-ui-browser-acceptance`, else the temp dir | directory | Where the browser-acceptance gate keeps its evidence. | test | unset |
| `SUMMRISE_A11Y_DUMP` | `scripts/device-ui-browser.mjs:1247` | off | any non-empty value | Dumps the accessibility artifacts of the browser gate. | test | unset |
| `SUMMRISE_A11Y_PANEL_DIR` | `scripts/device-ui-a11y-rendered.test.mjs:22` | unset: the test cannot resolve panel assets | directory | Panel pages the rendered a11y test serves read-only. | test | unset |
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
| `CHROME` | `scripts/device-ui-browser.mjs:621`; `scripts/layout-gate.mjs:158`; `scripts/perf-gate.mjs:192,532`; a11y harnesses | unset: search `google-chrome`, `chromium`, … | path | The browser executable the UI gates use. | test | unset |
| `CONSOLE_BROWSER` | `scripts/console-live-check.mjs:54`; `device/console-page/web/scripts/a11y-audit.mjs:1307` (use), `:1312` (message); `device/console-page/web/scripts/screenshot.mjs:2176` | `/usr/bin/google-chrome` in the live check | path | The browser the console harnesses use. | test | unset |
| `PERF_GATE_CHROME` | `scripts/perf-gate.mjs:192` | unset: `CHROME` or the built-in default | path | A second browser override for the perf gate. | test | unset |
| `PLAYWRIGHT_BROWSERS_PATH` | `scripts/layout-gate.test.mjs:19` | `$HOME/.cache/ms-playwright` | directory | Where Playwright browsers are found. | test | unset |
| `DEVICE_UI_BROWSER_NO_RETRY` | `scripts/device-ui-browser.mjs:3757` | retry on | `1` | Disables the browser gate's one retry. | test | unset |
| `PANEL_FIX_CDP_TIMEOUT_MS` | `scripts/device-ui-browser.mjs:726` | `45000` | milliseconds | The CDP command timeout for the panel fix harness. | test | unset |
| `VITE_SUMMRISE_OPS_STREAM` | `device/console-page/web/src/opsFlag.ts:32` | off | `local`, `relay` | Build-time fallback for the console page's ops flag when the page was not stamped. | test | rebuild |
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
| Device gates read when a call needs them (`SUMMRISE_C4_MAX_AGE`, `SUMMRISE_C4_EPOCH_CONFIRM`, `SUMMRISE_OPS_STREAM`, `SUMMRISE_BROWSE_*`, `SUMMRISE_CHROME`, `SUMMRISE_CHROME_NO_SANDBOX`, `SUMMRISE_BROWSER_VISIBLE`, `SUMMRISE_P5_DIAL`, `SUMMRISE_P5_MESH`, `SUMMRISE_C1_VERIFY`, `SUMMRISE_NODE`) | Takes effect on the next call; no restart. An already-running browser keeps the executable and sandbox it started with. |
| The mesh relay set (`SUMMRISE_C2_RELAY_SET`) | Takes effect on the next relay connection: it is read each time a relay channel is opened. No restart. |
| Console gates read at startup (`SUMMRISE_P3_PRINCIPALS`, `SUMMRISE_C1_ASSERTIONS`, `SUMMRISE_OPS_STREAM`) | Restart the console: they shape its state and the page's ops stamp before the first request. |
| Console gates read at the route (`SUMMRISE_P3_CLAIMS`, `SUMMRISE_P4_ROUTER`) | Takes effect on the next request; no restart. |
| Console delivery and cutover (`SUMMRISE_C4_CONTROL_ACK`, `SUMMRISE_P6_CUTOVER`) | Restart the console: `C4_CONTROL_ACK` is read once (a `OnceLock`) and `P6_CUTOVER` is parsed at startup, where a typo is refused. `/health` re-reads the stage, but that is a report, not the plane a call takes. |
| The page directory (`SUMMRISE_CONSOLE_PAGE_DIR`) | Restart the console to change the variable: it is read once at startup (`page_host.rs:84`, called from `http.rs:342`). Staged files inside the directory need no restart: the page re-reads the directory on every request (an unreadable directory is a request-time error, never a silent fallback). |
| `SUMMRISE_OPS_STREAM` on the device, `SUMMRISE_BROWSE_*`, `SUMMRISE_CHROME`, `SUMMRISE_CHROME_NO_SANDBOX`, `SUMMRISE_BROWSER_VISIBLE` | Nothing for the next request or call; an already-running browser keeps the executable and sandbox it started with. |
| `SUMMRISE_CONSOLE_URL` for the shell | Nothing for the next window; the shell re-reads it on each window open. |
| `SUMMRISE_LIVE_CONSOLE`, `SUMMRISE_MIRROR_CONSOLE` | Nothing: each invocation of `scripts/mirror-proof-console.sh` reads them. |
| Desktop flags (`SUMMRISE_START_VISIBLE`, `SUMMRISE_CUSTOM_CAPTION`, `SUMMRISE_AGENT_PORT`, `SUMMRISE_DSH_PORT`, `SUMMRISE_SHELL_EXE`, `SUMMRISE_HELPER_DATA`) | Restart the desktop app. |
| Compile-time seams (`SUMMRISE_LAUNCHER_PUBKEY`, `SUMMRISE_RELEASE_PUBKEY`, `SUMMRISE_CONSOLE_GRANT_KEY`, `SUMMRISE_BUILD_VERSION`, `SUMMRISE_VERSIONINFO_FILENAME`, `WINDRES`) | Rebuild and re-release. Changing `SUMMRISE_LAUNCHER_PUBKEY` is a full-reinstall boundary, not an update. |

## Warnings

- **Never set `SUMMRISE_BROWSE_ALLOW_UNLIMITED` in production.** It is the dev escape hatch that
  accepts an unmeasured browser tree when the memory ceiling cannot be enforced.
- **Never enable the default-off gates in production as a default.** `SUMMRISE_C1_VERIFY`,
  `SUMMRISE_C1_ASSERTIONS`, `SUMMRISE_C4_MAX_AGE`, `SUMMRISE_C4_EPOCH_CONFIRM`,
  `SUMMRISE_P3_CLAIMS`, `SUMMRISE_P3_PRINCIPALS`, `SUMMRISE_P5_DIAL`,
  `SUMMRISE_P5_MESH`, `SUMMRISE_P5_ENTRY` and `SUMMRISE_NODE` change admission or authority. They
  are rollout gates: enable one in a recorded operator window, watch it, and keep the rollback
  (unset) one restart away.
- **`SUMMRISE_OPS_STREAM` is not one value set.** The device accepts `on`, `local` and `relay`; the
  console accepts `local` and `relay` (an `on` does not stamp the console page); the React page mounts
  the Ops views only for `local`. Set the value the process you are configuring understands.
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
