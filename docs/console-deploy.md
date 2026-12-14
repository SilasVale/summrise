# Deploying the console

> **Status: verified, 2026-11-02 — `0.3.251` deployed to `DESKTOP-9VH92BJ` with this runbook.** The
> canary device was upgraded to the same build through a signed release document. `/health` named it,
> the served page was the committed `dist/index.html` byte for byte, and the real terminal, plugin and
> live-catalogue checks passed. `0.3.246` is kept below as the previous baseline.

## Console fleet at the 2.0.31 measurement (2026-12-02)

This is a dated measurement, not the current state: the console and the devices have moved on
several releases since. The current release is the top of [RELEASE.md](RELEASE.md).

| machine | console | note |
|---|---|---|
| DESKTOP-9VH92BJ | **2.0.31** | moved 2.0.24 → 2.0.31 in one authorized run from `https://console.saisi.online/installers/releases/v2.0.31/canary/summrise-console-2.0.31-canary.exe` (8,591,872 B, sha256 `727c98085b1103e6945fad9711eb39eaee557c1425b186903a945c1eaab160ac`); local + public `/health` and the public page meta all report 2.0.31; backup `summrise-console.exe.bak-2.0.24` kept |
| DESKTOP-84T3LIN | none | console not deployed here — unchanged; its device was upgraded to 2.0.31/canary, but no console binary was touched |
| DESKTOP-CPH4KB2 | offline | offline at its pre-existing `2.0.0` console — unchanged, untouched |

The device half on both online machines is 2.0.31/canary from the official HTTPS pointer
`https://console.saisi.online/installers/release-canary.json`. Evidence:
`.superpowers/sdd/round36-release/console-2.0.31.md` and `devices-2.0.31.md`.

## The interim path (measured 2026-11-04)

**The procedure below cannot run on this box as written.** Measured today: `cargo-xwin` is not
installed, nothing serves `100.85.163.159:18100` (`/tmp/canary-mirror` still holds installer images),
and the console builds shipped from `0.3.271-ux17` through `0.3.271-ux31` were made for
`x86_64-pc-windows-gnu`, not `x86_64-pc-windows-msvc`. Restore the tool and the mirror and the runbook
applies again unchanged.

Until then, a deploy is three steps on this side and one on the host:

```bash
cd device
SUMMRISE_BUILD_VERSION=<version> cargo build --release -p summrise-console --target x86_64-pc-windows-gnu
sha256sum target/x86_64-pc-windows-gnu/release/summrise-console.exe
mkdir -p /tmp/console-deploy
cp target/x86_64-pc-windows-gnu/release/summrise-console.exe /tmp/console-deploy/summrise-console-<version>.exe
(cd /tmp/console-deploy && nohup python3 -m http.server 8099 --bind 100.85.163.159 &)
```

On the host, fetch the binary through the device's `runs.exec` and check the digest:

```powershell
$dst='C:\SummriseConsole\summrise-console.exe.new'; if (Test-Path $dst) { Remove-Item $dst -Force }
curl.exe -fsS --retry 2 -o $dst http://100.85.163.159:8099/summrise-console-<version>.exe
' sha=' + (Get-FileHash $dst -Algorithm SHA256).Hash.ToLower()
```

Then swap it from a **detached** process, because the swap stops the task that serves the shell it was
started from: `schtasks /end /tn SummriseConsole`, copy the live binary to
`summrise-console.exe.bak-<previous>`, `Move-Item` the `.new` over it, `schtasks /run`, sleep eight
seconds, and append `curl /health` to `C:\SummriseConsole\swap-<version>.log`. Poll `/health` from
Linux until it names the new version.

**What this path does not do:** it skips `scripts/build-web.sh --check`, the dirty-tree refusal and the
SHA-256 check the `.cmd` performs before touching the live binary. From the repository root, run
`scripts/build-web.sh --check` by hand before the build, and compare the digest the host reports with
the one `sha256sum` printed; nothing here verifies that `HEAD` contains `origin/main`.

## 0.3.271-ux32 — deployed 2026-11-04

Built here for `x86_64-pc-windows-gnu` (sha256 `59dce01660e9eb605cee2d34df8aca4c4372d08e9091862fdd1aff6738d187e7`),
fetched by the host itself, and swapped by `C:\SummriseConsole\swap-0.3.271-ux32.ps1` after copying
the live binary to `summrise-console.exe.bak-0.3.271-ux31`. The task's action was already
`run-console.cmd` on `--port 7736 --bind 0.0.0.0 --trusted-proxy 100.85.163.159`; the swap only
replaced the binary, so the tunnel, the data directory and the Access settings are the ones that
were there.

Verified live:

- `/health` names `0.3.271-ux32`, and the served `/` is byte-identical to
  `device/console/web/dist/index.html` (md5 `1cc4f9f9c41adc314d92416d078be24a`; that tree has since
  moved to `device/console-page/web/dist`, and the md5 is the 2026-11-04 artifact's, not today's).
  The swap log's own
  `127.0.0.1:7736/health` line says the same thing.
- A real browser (Playwright on the Linux box, which is the console's trusted proxy) signed in
  without a token, opened `DESKTOP-9VH92BJ`'s Terminal, opened a pty, typed
  `echo accept-1793806176412` and read the echo back from a real PowerShell; the session was ended
  afterwards. No page error and no failed request.
- The page made **one** `GET /terminal/<device>/<session>/stream` and **zero** `terminal.read`
  calls from the browser: the stream is the live path, not the polling fallback.
- Three devices registered, two online; `DESKTOP-14RJCR8` was offline before the deploy and stayed
  offline.

**The device-side push was not active on the fleet measured here (2026-11-04).** Those devices ran
`0.3.271`, whose host frame carries no capabilities, so the console served the same stream with the
parked-read pump. That is a dated reading, not a current one: by 2026-12-02 the public canary pointer
had advanced to **2.0.31**, DESKTOP-9VH92BJ and DESKTOP-84T3LIN were both verified on that build
against the official HTTPS pointer, and the 9VH92BJ console was upgraded to **2.0.31**; re-check the
pointer and each device before relying on this paragraph. The push begins when a device build that
advertises `terminal.stream` is released and the devices update — that release also carries the
in-flight port work (device default `7737`, console `7736`, the `device.port` file), so it is a
device release, not a console one.

## Why the console deploys differently from a device

Three version streams ship from this repository and none of them is deployed by the same act:

| stream | how it reaches a machine |
|---|---|
| device runtime | the installer, or the device's own update check against the mirror |
| **console** | **built here, fetched by the host over the tailnet, swapped by a `.cmd`** |
| console page | React 19, built into one HTML file and embedded in the console binary by default; an operator may opt into serving it from `<data>\page` (see "The page directory deploy") — then a UI change deploys without a console restart |

The console host has **no Rust toolchain**: `cargo`, `rustc` and `git` are absent (measured
2026-10-28). So the binary is built on the Linux box for `x86_64-pc-windows-msvc`, staged on the
canary mirror the operator already serves, and fetched by the host itself. No inbound port is opened
on the host; no bytes pass through an AI context.

## What is where

| thing | value |
|---|---|
| host task | `SummriseConsole` (SYSTEM), action `C:\SummriseConsole\run-console.cmd` |
| live binary | `C:\SummriseConsole\summrise-console.exe` |
| log | `C:\SummriseConsole\console.log`, previous run in `console.log.1` (the wrapper rotates) |
| operator token | `C:\SummriseConsole\operator.token` — read by the verification script, never printed |
| mirror directory | `/tmp/canary-mirror` on the Linux box |
| mirror address the host uses | `http://100.85.163.159:18100` (tailnet) |
| version source | `SUMMRISE_BUILD_VERSION` at build time (`device/console/build.rs`); without it the binary reports `CARGO_PKG_VERSION` |
| operator page | `/` — the React page; `/next` is the login-code shim (303 to `/`), useful only for a `code` query |

## Before you deploy

- **There is no approval queue to check.** A deploy restarts the console, so a call that is in flight
  fails once and the operator retries it; nothing is waiting on a person.
- Device channels reconnect on their own; no device needs to be touched.
- The **aggregate MCP goes through the console**, so restarting it drops the AI's own MCP connection
  for a few seconds. A deploy may surface one `fetch failed`; the deploy script does not depend on
  MCP, so it completes regardless.
- **Stage checks provenance first.** It refuses a dirty worktree, a `HEAD` that does not contain the
  fetched `origin/main`, and a page that does not match its source (`scripts/build-web.sh --check`).
  Build from a clean tree that contains current `main`.
- **Stage the setup with the console.** The 2.0.31 deploy replaced the console binary but `/installer`
  kept serving `0.3.291` because nothing refreshed `<data>\installer\`. Installer staging is opt-in
  (`--installer-base`/`--installer-url`) so an existing console deploy is unchanged; once requested,
  a missing expected digest, a download or digest failure, or an insecure installer URL is fatal
  rather than silently shipping a stale or unverified setup.
- **The console may ship before the device half.** The page degrades on an older device: no
  `plugins.*` in the live catalogue means Plugins states that the machine needs a newer Summrise and
  the Add button is not shown. The endpoint and built-ins are unchanged. Acceptance 12 in
  `docs/design/capability-hub-2026-11-02.md` is the check.
- **The page is new.** The five destinations, Home, Capabilities, Plugins, Connect and the Device tabs
  are a page change, so the deploy is the first place the whole shell is read against a real device.
  Do not deploy a device feature the device build does not have.

## The procedure

Replace `<version>` with the release being deployed in every command below. The staging script
accepts digits and dots only.

1. **Stage** (Linux, once per version, from a clean tree):

   ```bash
   SUMMRISE_BUILD_VERSION=<version> \
     scripts/stage-console-deploy.bash <version> --mirror-dir /tmp/canary-mirror \
     --console-origin http://127.0.0.1:7736 \
     --installer-base https://console.saisi.online/installers/releases
   ```

   Installer staging is **opt-in**: without `--installer-base` or `--installer-url` the script warns
   and skips the setup, and the console-only deploy is unchanged. With `--installer-base` it fetches
   `<base>/v<version>/canary/SummriseSetup-<version>-canary.exe`; `--installer-url` takes the full URL
   instead (the two are mutually exclusive). Installer URLs must be **https**; plain http is accepted
   only for a loopback test server, or with the explicit `--allow-insecure-installer-url` flag (an
   insecure transport lets a MITM supply both the file and its digest). The expected digest must come
   from `--installer-sha256` **or** that channel's `SHA256SUMS` (downloaded over the same https URL and
   deleted after parsing); the hash of the staging-time download is **never** promoted to be its own
   expected value. A missing expected digest, a download or digest mismatch is **fatal here (exit 2,
   no `.cmd` is published)**, so an unverified or stale setup is never shipped silently. For a known
   release (2.0.31: 93,378,003 B) a size drift of over 1% warns; the digest stays authoritative.
   `--console-data DIR` must be an absolute Windows path such as `C:\SummriseConsole` — it is rejected
   if it contains `.` or `..` components; pass it when the console's `--data` is not the default.

   Before the Rust build it runs `scripts/build-web.sh --check`; a dirty or stale page aborts here
   instead of shipping. It then builds with `cargo xwin`, refuses a binary whose bytes do not contain
   the version string, copies it and `deploy-console-<version>.cmd` to the mirror directory, publishes
   `real-device-check.ps1` beside them, and prints the binary's size and sha256. The `.cmd` bakes in
   that digest. When installer staging is requested it also publishes
   `SummriseSetup-<version>-canary.exe` and `stage-installer-<version>.cmd` on the mirror.

2. **Swap the console binary on the host**:

   ```bat
   curl.exe -f -sS -o C:\Windows\Temp\deploy-<version>.cmd http://100.85.163.159:18100/deploy-console-<version>.cmd
   cmd /c C:\Windows\Temp\deploy-<version>.cmd
   ```

   The script downloads, verifies SHA-256 against the staged digest, reads the live version from
   `/health`, **stops the task**, backs up to `summrise-console.exe.bak-<previous>`, replaces, starts
   the task, waits, and prints `/health`. It aborts on a hash mismatch before touching the live
   binary.

3. **Stage the setup package on the host** (skip only if step 1 did not request an installer):

   ```bat
   curl.exe -f -sS -o C:\Windows\Temp\stage-installer.cmd http://100.85.163.159:18100/stage-installer-<version>.cmd
   cmd /c C:\Windows\Temp\stage-installer.cmd
   ```

   Run this **after** the binary swap; it needs **no console restart** because `GET /installer`
   re-reads `<data>\installer\` on every request. The cmd downloads the setup from the mirror, checks
   the staged digest, copies it to `<data>\installer\SummriseSetup-<version>-canary.exe` without
   deleting any older setup file, and then checks the endpoint. A bad digest aborts before the copy
   (exit 2); an endpoint that does not name the new file reports a distinct error (exit 4). The
   console's `installer_version` strips `-canary`, so `/installer` reports `version=<version>`.

4. **Verify**:

   ```bash
   curl -sS http://100.74.250.98:19000/health
   # {"status":"ok","devices":<n>,...,"version":"<version>"}

   curl -sS http://100.74.250.98:19000/ -o /tmp/live.html
   wc -c < /tmp/live.html
   stat -c %s device/console-page/web/dist/index.html   # must be the same number

   curl -s -D - -o /dev/null 'http://100.74.250.98:19000/?v=<version digits>' | head -1
   # HTTP/1.1 200 OK — only a `code` query goes to /next

   # installer endpoint: the generated stage cmd checks filename and version (exit 4 otherwise);
   # compare size_bytes/sha256 by hand against the staged artifact from step 1
   curl -sS https://console.saisi.online/installer
   # {"available":true,"filename":"SummriseSetup-<version>-canary.exe",
   #  "version":"<version>","size_bytes":...,"sha256":"..."}
   ```

   `console.log` has the `listening on http://0.0.0.0:19000` line. The page is the committed
   `dist/index.html`, not a stale embedded copy: a mismatch means the binary and the built page came
   from different trees. Record the version, the served page's byte count and the binary's sha256 in
   the Measured table; do not copy the previous version's numbers. If `/installer` still names an
   older setup, step 3 either did not run or its endpoint check did not pass — fix that before closing
   the deploy; never edit the installer directory by hand to make the number match.

## The page directory deploy (A1) — opt in with `--page-dir`

By default the page is compiled into the console binary (`include_str!`) and a UI change needs a
rebuild and a console restart. With `SUMMRISE_CONSOLE_PAGE_DIR=<data>\page` the console reads
`index.html` and `icon.png` from disk on every request instead (`device/console/src/http.rs:311`,
`device/console-page/src/lib.rs:264-310`); the page is stamped with the running build's version at
read time, and a configured but missing directory is a loud 500, never a silent fallback. The
capability is proven on the device, but it turns one signed artifact into two, so permanent
enablement was NO-GO until four guardrails existed. They are implemented by
`scripts/stage-console-deploy.bash --page-dir` and the generated PowerShell:

| guardrail | what it does |
|---|---|
| **G1 lockstep** | The page must be the bytes embedded in the very exe being staged. ONE manifest (`deploy-console-<version>.manifest.json`) carries the exe sha256 and every page file's sha256; the host re-checks the manifest's pinned hash, the bundle hash, every file hash and the running exe's hash before touching the page. A page from another build is refused at staging and again on the host. |
| **G2 ACL** | Every page file and directory is set to SYSTEM + Administrators only (by SID, inheritance removed) and read back item by item; `icacls` pins the owner to SYSTEM. The data directory is checked for foreign write/delete rights, because a writable parent can replace the whole directory. |
| **G3 atomic swap** | The bundle is extracted to a temp directory and hash-verified file by file; the live directory is moved aside and the new one moved in with `Move-Item`. A failed check swaps the old directory back. A half-written page is never served; a request in the two-rename window gets the console's 500 "page is unreadable", never partial bytes. |
| **G4 planned record** | The deploy cmd writes `<data>\deploys\planned-<version>.json` and appends to `deploy.log` before the restart; the page script writes `page-<version>.json` with its outcome. A mirror copy `planned-deploy-<version>.json` is staged so the soak can see the deploy was planned. |

### Enable

1. Stage as in step 1 above, adding the page directory:

   ```bash
   scripts/stage-console-deploy.bash <version> --mirror-dir /tmp/canary-mirror \
     --console-origin http://127.0.0.1:7736 --page-dir device/console-page/web/dist
   ```

   Besides the exe and deploy cmd, this publishes `console-page-<version>.zip`,
   `deploy-console-<version>.manifest.json`, `deploy-console-page-<version>.ps1` and
   `planned-deploy-<version>.json`, and extends the deploy cmd with the page steps. Without
   `--page-dir` nothing changes: the deploy is exactly the embedded-page one.
2. Run the printed deploy cmd as before, in the elevated/SYSTEM context the console task uses:
   after G2 the page directory is readable only by SYSTEM and Administrators. It downloads and
   verifies the binary, records the planned deploy, restarts once, checks `/health`, then verifies
   and swaps the page directory (the page step restarts nothing).
3. Enable the override: back up `<data>\run-console.cmd`, then add exactly one line

   ```bat
   set SUMMRISE_CONSOLE_PAGE_DIR=<data>\page
   ```

4. Restart the task once, from a detached process (the console serves the MCP connection that
   started it), and verify.

### Verify

- `console.log` has `console page served from <data>\page`.
- `curl /health` names the staged version; `curl /` is 200 and carries
  `<meta name="console-version" content="<version>">`; `curl /assets/icon.png` is 200 (with the
  override on, the icon also comes from the page directory).
- On the host, `<data>\deploys\page-<version>.json` says `"outcome":"ok"`, and
  `icacls <data>\page` lists only `NT AUTHORITY\SYSTEM` and `BUILTIN\Administrators`.
- The page files hash-equal the manifest.

### Rollback

- **Page only (no restart):** rename `<data>\page` aside and rename the newest `page.bak-*` back to
  `page`. Keep the last two backups, like the exe backups.
- **Disable the override:** restore the backed-up `run-console.cmd`, restart the task detached; the
  embedded page is served again and the page directory is left unused.
- **Binary:** the ordinary rollback above. If the page step failed after the binary swap, roll the
  binary back too, or fix the page before the next request: the page and the binary must be the
  same build.

### Soak attribution (G4)

A planned restart must not be scored as an incident. Before the restart the deploy cmd writes
`<data>\deploys\planned-<version>.json` (start time, previous version, both hashes) and appends a
line to `deploy.log`; the page script then records its outcome in `page-<version>.json`. The soak
reads them through the host device's shell (`runs.exec` on `DESKTOP-9VH92BJ`):

```powershell
Get-Content C:\SummriseConsole\deploys\deploy.log -Tail 20
```

It may also fetch `planned-deploy-<version>.json` from the mirror, which only says a deploy was
staged; the host record carries the actual restart time. A restart covered by a planned record is a
deploy; a restart outside one is still an incident.

## The data-plane cutover (P6-D1) — staged with `SUMMRISE_P6_CUTOVER`

Node-to-node calls can travel two planes: the **console relay** (today: the console forwards
every frame between a caller and a device) or the **mesh route** (the caller dials the callee
with a signed `RouteGrant v1`; the route is a routing fact, and the callee still makes the one
authorization decision and writes the one audit row). The move is staged, not a switch:

| `SUMMRISE_P6_CUTOVER` | Stage | What a call does |
|---|---|---|
| unset, `legacy` | **rollback** | the console relay carries every call, exactly as today |
| `shadow` | observe | the relay still answers; a route, when one can be issued, is observed beside it |
| `cutover` | cut over | a call with an issuable route takes the mesh; one without still takes the relay |

Only the exact lowercase words parse: `1`, `true`, `on`, `LEGACY` or a padded value is a startup
error, never a guess. The flag is read at startup, and `GET /health` reports it as
`features.cutover` (`0` legacy, `1` shadow, `2` cutover) and `features.data_plane`
(`0` console relay, `1` mesh route).

**GATED until the P5 mesh data plane ships (P5-2 caller dial, P5-3 callee binding).** This build has
no route issuer, so `shadow` and `cutover` are reported but every call stays on the relay
(`features.data_plane` is `0`); flipping them early changes no traffic. The signed device binaries
and the device-side flags are their own operator window (P5-2/P5-3), not this one.

### Enable (console side; GATED on P5-2/P5-3)

1. On the console host, elevated, back up `C:\SummriseConsole\run-console.cmd` and add exactly one
   line: `set SUMMRISE_P6_CUTOVER=cutover` (or `shadow` for the observe stage).
2. Restart the task from a detached process:

   ```bat
   schtasks /end /tn SummriseConsole
   schtasks /run /tn SummriseConsole
   ```

3. Device side (a separate operator window, owned by P5-2/P5-3): deploy the signed device binaries
   that carry the dial and the callee binding, then set `SUMMRISE_P5_MESH=1` (callee) and
   `SUMMRISE_P5_DIAL=1` (caller) on each device and restart it staggered — one device at a time,
   with a soak between, never both at once.

### Verify

- `curl.exe -s http://127.0.0.1:7736/health` carries `"features":{"service_uri":1,"cutover":2,"data_plane":1}`
  in the cutover stage (`cutover: 1` in shadow).
- `C:\SummriseConsole\console.log` carries `data-plane cutover stage cutover (mesh_route)`.
- One same-workspace node-to-node call: one authorization decision and one audit row at the
  callee, and no console relay row for it; a cross-workspace call is refused at the callee with no
  device names disclosed.
- 0 MCP 5xx, p95 ≤ +10 % of the pre-cutover baseline, `/health` version unchanged.

### Rollback (per-call, no state migration)

- Console: change the line to `set SUMMRISE_P6_CUTOVER=legacy` (or restore the backed-up
  `run-console.cmd`) and restart the task detached; the console relay answers again with no state
  migration.
- Device, per call: `SUMMRISE_P5_MESH=0` and `SUMMRISE_P5_DIAL=0`.
- If a signed binary is the problem, redeploy the previous signed device binary; no mesh schema,
  route, credential or signed artifact is deleted.
- Verify `features.cutover` is `0` and `features.data_plane` is `0`.

## Real-device checks after a deploy

The browser gate proves the page's shape against an echo; it runs in CI (`npm run gate:browser`).
The real device needs the other half.

**Terminal, through the console's own API.** The stage step publishes `real-device-check.ps1` next
to the binary. On the console host:

```bat
curl.exe -f -sS -o C:\Windows\Temp\real-device-check.ps1 http://100.85.163.159:18100/real-device-check.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File C:\Windows\Temp\real-device-check.ps1
```

`scripts/real-device-check.ps1` reads the operator token file, mints a session through `/auth`,
picks the first online device from `/fleet`, opens a pty through `/mcp`, writes a unique
`echo <marker>`, reads it back, closes the pty, and prints:

```
device=<name> id8=<8 hex> online=True
terminal_created=session-<n>
marker_seen=True bytes=<n> cursor=<n>
REAL_TERMINAL_OK
```

It never prints the operator token, the session token or the command output.

**Plugins, when the device carries the plugin host.** Stage the example on the device host at
`C:\SummrisePlugin\hello` (copy `examples/plugins/hello` there). The staging step publishes the
terminal check only, so copy the plugin check to the mirror first:

```bash
cp scripts/real-plugin-check.ps1 /tmp/canary-mirror/
```

Then, on the console host:

```bat
curl.exe -f -sS -o C:\Windows\Temp\real-plugin-check.ps1 http://100.85.163.159:18100/real-plugin-check.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File C:\Windows\Temp\real-plugin-check.ps1
```

It adds the plugin through the deployed console,
lists it, calls `hello.greet`, reads its log, removes it, proves the tool disappeared, and prints
`REAL_PLUGIN_OK`. It reads the operator token from its file and never prints it. If the device build
does not carry the plugin host yet, record the deferral and verify the old-build state on Plugins
instead: the page says the machine needs a newer Summrise and shows no Add button. Do not report a
plugin success the device cannot produce.

**The page, by hand.** Open `/` in a browser on the host and sign in with the operator token. The
React page keeps its bearer **in memory**, not in a cookie or storage; a reload asks for the token
again. Do not quote the token into a shell, an MCP call or this document.

Read these against a real machine, in the order a first visit takes them:

- **Home** with no machine chosen: the fleet, one row per machine, **Add a machine** as the only
  accent. With a machine chosen: the status line, the endpoint with Copy, the counts line, the last
  three calls, and the two actions **Connect a client** / **Add a capability**.
- **Capabilities**: the device's live tools grouped by capability, built-ins first, plugin tools with
  their source badge; a tool sheet shows the schema, annotations and **Try it**.
- **Plugins**: the empty state, or the running `hello` row with its tool count; **Add plugin** opens
  the sheet, the trust sentence is above the button, and a bad path is refused before anything runs.
- **Activity**: the record, one row per call, the device's name rather than its id, and the token
  that made the call.
- **Device**: Terminal · Screen · Files · Runs · Machine in one workspace; the header never loses the
  machine, and Terminal is the default tab.
- **Connect**: Endpoint / Clients / Tokens in one sheet. The token is shown once, and closing the
  sheet drops it.
- **The five destinations are the only rail items.** There is no status strip and no second machine
  picker inside Device.

## The ops live viewport (O1 frame relay)

Off by default: with no flag the console serves the legacy shell byte for byte. The live viewport
needs both halves configured, and the page flag is injected by the console itself (the same
one-time stamp that writes the build version into the page), so there is no separate page setting
to edit or rebuild.

- **Device:** `SUMMRISE_OPS_STREAM=local` (or `on`), the managed Chrome pack, and a live browser
  (CDP) target. The device refuses a frame request with an empty `target`.
- **Console:** `SUMMRISE_OPS_STREAM=local` plus
  `--ops-frame-upstream "ws://127.0.0.1:<device-port>/ops/frames?target=<CDP target>&mode=live"`
  and `--ops-device-token-file <0600 file holding this boot's device panel token>`.

Notes that have bitten before:

- The console accepts only `local`/`relay`; `on` parses as off there. Use `local` on both sides.
- The upstream URL must carry `?target=`; without it the device answers E6/empty and the viewport
  has nothing honest to show. The target is a CDP target id, not a session id.
- The device panel token is minted per device boot and served only in the device's loopback page;
  a stale token file means the relay cannot attach. A configured upstream without its token (or the
  reverse) is a startup error, not a runtime surprise.
- `GET /ops/health` reports `frames.configured` and `frames.target` (the target the configured
  upstream names); it answers at every mode and needs no capability header. A viewport that says
  "not wired" is stating that no target reached it, not that the machine has no browser.

## The Linux console (P6-D2 staging)

**Staged, not flipped.** The live console stays the Windows task `SummriseConsole` on
DESKTOP-9VH92BJ, with `SUMMRISE_CONSOLE_PAGE_DIR` enabled as described above. This section stages a
**second** console instance on the always-on Linux host, on a spare loopback port (17736) and its own
data directory, for a passive mirror proof. The flip to a Linux default - port 7736, the proxy/DNS
switch, retiring the Windows fallback - is a separate operator-gated step after the mirror soak and
is **not** covered by these scripts. The standing ruling is in `arch-p6-briefs.md` (D2).

### What gets staged

| artifact | what it is |
|---|---|
| `summrise-console-<version>` | the Linux console binary, built on the Linux build box |
| `console-page-<version>.tar.gz` | a deterministic bundle of `index.html` + `icon.png` |
| `deploy-console-<version>.manifest.json` | G1: the exe digest and every page file digest |
| `summrise-console-staging.service` | the staging unit, rendered with the chosen paths and port |
| `deploy-console-linux-<version>.sh` | the GATED host installer (G1-G4) |
| `mirror-proof-console.sh` | the read-only page/health/MCP comparison |
| `planned-deploy-<version>.json` | G4: the facts a soak attributes a restart to |

### G1-G4, the Windows guardrails on Linux

| gate | Windows (page directory deploy) | Linux (this staging) |
|---|---|---|
| G1 lockstep | manifest carries the exe sha and every page file sha; the page bytes must be **embedded in the very exe** staged | same: `scripts/stage-console-linux.py lockstep` refuses a page the binary does not embed, and writes the manifest + deterministic bundle |
| G2 permissions | per-item ACL rewrite to SYSTEM + Administrators | owner/group/mode: install `0755` root, data/page `0750` service user, page files `0640`; a world-writable directory is refused |
| G3 atomic swap | extract to a temp dir, verify file by file, rename the live dir aside and the new one in, swap back on failure | same: `page.new` verified then renamed over `page` with `page.bak-<timestamp>`; the binary keeps `summrise-console.bak-<previous>-<timestamp>`; a failed health check rolls both back |
| G4 records | planned record before the restart, outcome record after | same: `planned-<version>-<ts>.json` before the restart, `outcome-<version>-<ts>.json` after |

### The GATED sequence

Run every step in an operator window. The staging instance never answers `console.saisi.online` and
none of these commands touch the Windows console. `<mirror>` is the mirror address the Linux host
can reach (`http://100.85.163.159:18100` on the tailnet).

1. **Build and stage** (Linux build box, no host contact):

   ```bash
   scripts/stage-console-linux.bash <version> --mirror-dir /tmp/console-linux-staging
   ```

   It refuses a dirty tree, a `HEAD` without `origin/main`, a stale page, a binary without the
   version string and a page the binary does not embed; it prints the gated commands when it is
   done. `--check` validates and prints the plan without writing anything.

2. **Create the staging instance's identity and secrets** on the Linux host (GATED; the console
   prints the operator token once - store it where the page expects it, never in a log):

   ```bash
   sudo useradd --system --home-dir /var/lib/summrise-console-staging --shell /usr/sbin/nologin summrise 2>/dev/null || true
   curl -f -sS -o /tmp/summrise-console-<version> <mirror>/summrise-console-<version>
   sudo install -d -o summrise -g summrise -m 0750 /var/lib/summrise-console-staging
   sudo install -m 0755 /tmp/summrise-console-<version> /usr/local/bin/summrise-console-<version>
   sudo -u summrise /usr/local/bin/summrise-console-<version> --setup /var/lib/summrise-console-staging
   sudo rm -f /usr/local/bin/summrise-console-<version>
   ```

   A staging instance that must shadow live calls instead of starting empty can be given a copy of
   the console data directory; that copy contains the operator token and the grant seed, so treat it
   as a secret transfer (operator-owned, not scripted here).

3. **Dry run** (GATED but read-only - it fetches, verifies every digest and prints each change):

   ```bash
   curl -f -sS -o /tmp/deploy-console-linux-<version>.sh <mirror>/deploy-console-linux-<version>.sh
   bash /tmp/deploy-console-linux-<version>.sh --dry-run
   ```

4. **Execute** (GATED - installs the staging unit, swaps the binary and page, restarts only
   `summrise-console-staging.service`):

   ```bash
   sudo bash /tmp/deploy-console-linux-<version>.sh --yes
   ```

   It ends with `STAGE_DEPLOY_OK <version>` or rolls back and prints `ROLLED_BACK`.

5. **Mirror proof** (read-only; run it on the Linux host):

   ```bash
   curl -f -sS -o /tmp/mirror-proof-console.sh <mirror>/mirror-proof-console.sh
   bash /tmp/mirror-proof-console.sh \
       --mirror-origin http://127.0.0.1:17736 \
       --live-origin https://console.saisi.online \
       --out /tmp/mirror-proof-<version>.jsonl
   ```

   It compares the served page bytes, `/health` status+version, and the MCP door's unauthenticated
   answer (status, body, challenge), writes one JSONL record per check and ends with
   `MIRROR_PROOF_OK` or `MIRROR_PROOF_FAILED <checks>`. `devices`/`online` are recorded but not
   compared: the staging instance has its own data directory. A soak that shadows live calls and
   compares audit rows belongs to the D4 acceptance lane, not this proof.

### Rollback and what is not touched

The staging instance is disposable: `sudo systemctl disable --now summrise-console-staging.service`
returns the host to its previous state, and the installer's `.bak-*` binary and page restore a
previous staging version. The Windows console's own rollback is the section below and is unchanged;
no command here stops, restarts or reconfigures it.

### UNVERIFIED in this lane

The Linux host (10.10.61.83) is not reachable from this box, so the steps above were not executed:
the unit is syntax-verified, the installer's verification half is exercised against a loopback
mirror, and the mirror proof is exercised against loopback stubs. A real staging run and the real
mirror proof need the operator window; browser gates stay UNVERIFIED here (CDP unavailable).

## Rollback

The previous binary is beside the live one. Rollback is the same three steps with the backup:

```bat
schtasks /end /tn SummriseConsole
taskkill /F /IM summrise-console.exe
copy /Y C:\SummriseConsole\summrise-console.exe.bak-<previous> C:\SummriseConsole\summrise-console.exe
schtasks /run /tn SummriseConsole
```

Then the same `/health` check; the version line must name the backup's version. Rollback is a console
rollback only: a device already running the new plugin host keeps it, and the console's page must
still speak to it. If the page and the device disagree, roll the console back first, then decide the
device half separately (it has its own backup and update document).

**Installer rollback.** Never delete the old setup files while staging — they are the fallback. If
`/installer` names the new file but the setup itself is wrong, delete only the newly staged file on
the host; no console restart is needed and the newest-mtime selection falls back to the previous
setup:

```bat
del <data>\installer\SummriseSetup-<version>-canary.exe
curl.exe -f -sS https://console.saisi.online/installer
```

Here `<data>` is the console's data directory — the value passed to `--console-data` at step 1
(default `C:\SummriseConsole`), not a hardcoded path. Confirm the answer names the previous filename
and version before closing the incident. Archive the old `0.3.x` setups only after `/installer` has
served the new release through a full deploy cycle.

## What the script deliberately does not do

- It does not leave the task stopped: a stopped task is a dead console.
- It does not deploy a binary whose version string is not in the bytes — a build that ignored
  `SUMMRISE_BUILD_VERSION` would report yesterday's release.
- It does not copy the binary through an MCP message.
- It does not delete older setups from `<data>\installer\`: `/installer` selects by newest mtime, so
  the previous setup stays the fallback and rollback is a single file delete.
- It does not deploy the device runtime. The plugin host is a device build; the console half degrades
  when the device does not have it.
- It does not enable `SUMMRISE_CONSOLE_PAGE_DIR`: the page swap stages and verifies the directory;
  adding the env line and restarting is a separate, visible operator step.
- It does not delete old page directories: keep the last two `page.bak-*` like the exe backups.

## Measured

**Last verified: `0.3.246`, 2026-11-02.** Kept as the baseline for comparison; these are not this
build's numbers.

| step | 0.3.246 |
|---|---|
| binary | 6,976,000 B, sha256 `fd83ead5…ffa27d` |
| page | 786,744 B |
| stop → `/health` | ~20 s (the task's own restart) |
| after | version `0.3.246`, 3 devices, 3 online; `REAL_TERMINAL_OK` |

**Last verified: `0.3.251`, 2026-11-02.**

| step | 0.3.251 |
|---|---|
| binary | 7,130,112 B, sha256 `ffb92bb5…f24122` |
| page (`dist/index.html`) | 851,346 B |
| stop → `/health` | ~20 s (the task's own restart; uptime was 17 s at the first answer) |
| `/health` after restart | `{"status":"ok","devices":3,"online":2,"version":"0.3.251"}` |
| real terminal check | `REAL_TERMINAL_OK` (DESKTOP-9VH92BJ, pty marker) |
| real plugin check | `REAL_PLUGIN_OK` (add → 48 tools, `hello.greet` answered, 11 log lines, removed, no `plugin.ps1` child; after `host.restart` the registered plugin came back `running` with 2 tools and exactly one child, and removing it left zero) |
| real console check | `REAL_CONSOLE_OK` (live `/fleet/:id/tools` = 46 tools incl. `plugins.list`; a `hello.greet` token minted and revoked) |
| page by hand | not opened on the host; the served page is the committed `dist/index.html` byte for byte (851,346 B), the browser gate passed against that bundle, and the gallery was read at 360/390/800/1280 in both themes |
| rollback binary kept | `summrise-console.exe.bak-0.3.250` and `.bak-0.3.251`; the directory was trimmed from 93 backups to these two |

**Device half, same session.** `summrise-device` 0.3.218 → **0.3.251** through the signed
`release-0.3.251.json` (artifact sha256 `919aa0f8…8a0f`; the launcher kept 0.3.218 as `previous`).
The example plugin was added, called, logged and removed through the console; the registry ended
empty and the plugin process was gone.

The directory accumulates `summrise-console.exe.bak-0.3.x` files; `docs/RELEASE.md` asks for two.
Keep the last two and delete the rest as part of a deploy.

## Incident: console `/installer` served 0.3.291 after the 2.0.31 deploy — fixed 2026-12-02

- **Symptom and cause.** After the 2.0.31 console binary swap on DESKTOP-9VH92BJ,
  `GET https://console.saisi.online/installer` still answered `SummriseSetup-0.3.291.exe`
  (6,645,395 B, sha256 `0adcbd7c…5c34`, version `0.3.291`). The deploy swapped only
  `summrise-console.exe`; `<data>\installer\` (`C:\SummriseConsole\installer\`) had not been refreshed
  since 2026-11-08 and held twelve 0.3.280–0.3.291 setups, with no 2.0.x setup ever staged. The route
  picks the newest-mtime file under `<data>/installer` and re-reads the directory on every request
  (`device/console/src/http.rs:60-74,1736-1839`), so neither the binary swap nor its restart
  repopulates it. This was an operational omission in the deploy runbook/script, not a routing,
  hard-coded version, pointer or release-artifact bug: the public canary pointer and the 2.0.31 setup
  on the release mirror were correct, and OTA device updates were unaffected.
- **Fix executed 2026-12-02 (~20:37Z).** Downloaded the official setup from
  `https://console.saisi.online/installers/releases/v2.0.31/canary/SummriseSetup-2.0.31-canary.exe`,
  gated size **93,378,003 B** and SHA-256
  **119382e869476451846e3c05ee6e2ccf7c2d66209df4ada7e662ca1563f4fb5f** (both OK), then copied it to
  `C:\SummriseConsole\installer\SummriseSetup-2.0.31-canary.exe`. No old setup was deleted or changed,
  and there was **no console restart** (pid 59860 before and after) — the route re-reads the directory.
- **Verified.** `GET /installer` → `{"available":true,"filename":"SummriseSetup-2.0.31-canary.exe","sha256":"119382e8…fb5f","size_bytes":93378003,"version":"2.0.31"}`;
  `GET /installer/download` returned the same bytes (93,378,003 B, sha256 `119382e8…fb5f`);
  `/health` stayed 200 with `version=2.0.31`.
- **Prevention (review/integration pending).** Branch `fix/console-installer-stage`, commit
  `8ff30b8c834882984e17946c99df9186296c70ff`, adds `--installer-base`, `--installer-url` and
  `--installer-sha256` (plus `--console-data`) to `scripts/stage-console-deploy.bash` and documents
  the staging step in this runbook: it downloads and digest-checks the setup with the console release
  and verifies `/installer` afterwards. It is not yet integrated, so step 1 above does not stage a
  setup by default. See `.superpowers/sdd/round36-release/console-deploy-installer-fix.md`.
- **Rollback.** Delete only the newly staged `SummriseSetup-2.0.31-canary.exe`; the newest-mtime
  selector then falls back to `SummriseSetup-0.3.291.exe`. No console action is needed. Do not delete
  the older setups until the new `/installer` answer has been verified.
- **Evidence.** `.superpowers/sdd/round36-release/console-installer-fix.md` (execution),
  `installer-endpoint-stale.md` (root cause) and `console-deploy-installer-fix.md` (script/docs fix);
  device runs `run-1796243827785-28` … `run-1796243893098-31` on DESKTOP-9VH92BJ
  (session-11, txn `txn-4e71d5-14`).
