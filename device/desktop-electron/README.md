# summrise-desktop

The Electron desktop host: tray, main window, native menu, single instance, helper ownership and
CDP/browser-session host. It is the installed app's Run/shortcut target and the only desktop
surface: P2 removed the old Rust/WebView2 fallback, its tray row and its `--fallback` handling.

## What is different from the legacy copy

- **It finds the device's local entry on the device's own port.** `SUMMRISE_PORT` (7737 by default;
  18090 on the published canary) > the written `device.port` (`%ProgramData%\SummriseHelper\device.port`
  then `<data>\device.port`) > the pre-first-run `config.yaml` `server.port` > 7737. The retired
  18080 default and the hub-entry listener 7736 are never the fallback. The liveness probe asks the
  device's `/api/health`; the hub probe asks the hub origin's `/health`.
- **It loads the HUB first and falls back to the LOCAL entry.** By deployment record the hub is
  `https://console.saisi.online/`; `--hub-origin`, `SUMMRISE_HUB_ORIGIN`, the local entry's
  `GET /session` `hub_origin` and `<install>\etc\hub-origin.txt` can name another (precedence
  below). The local entry is `http://127.0.0.1:<device port>/`, local scope on every machine
  (including the hub host). The window shows at launch (`SUMMRISE_START_VISIBLE=0` restores
  tray-first start) and falls back to the static offline page when neither answers.
- **The tray carries the diagnostics trio.** `Open hub` targets the
  configured hub when it answers, else the local entry; `Open local page (this machine)` forces the
  local entry; neither opens the system browser. `Copy shell diagnostics` and `About Summrise`
  name the hub origin and local entry; `Open desktop data folder` opens `%LOCALAPPDATA%\Summrise`
  (where `desktop-window.json` lives). This host writes no log file.

## What is not done yet

The **local-scope page behaviour** is the hub-role/C5c lane's, not this host's: the page reads
`/session.scope` and renders local scope when it is served by the local entry. A canary may point
the window at a staging hub entry that answers `/session` (`hub_origin`) and `/health` (2xx JSON);
the deployment writes the recorded origin before the local entry answers. The console release
asset (`summrise-console`) is untouched by this host and retires in C5e.

## Hub entry and local fallback (G7)

`src/hub-entry.js` (hand-written CJS + `.d.ts` twin, no Electron import) owns the decisions and
`src/main.ts` only runs them:

- **Origin precedence:** `--hub-origin` argv (acceptance/debug only; Run/shortcut pass none) >
  `SUMMRISE_HUB_ORIGIN` env (present-but-empty = explicitly none) > local `GET /session`
  `hub_origin` (authoritative once the local entry answers) > `<install>\etc\hub-origin.txt` (one
  trimmed line) > `https://console.saisi.online/`. A present-but-invalid explicit value, or a
  broken recorded value, is "not configured" with a named log — it never silently falls through to
  production. No hub fetch is used to resolve the origin.
- **Probe:** `GET <hub-origin>/health`, 2.5 s bound, no credentials, only HTTP 2xx with a JSON
  object body; TLS/DNS/timeout/5xx/non-JSON/redirect all mean unreachable. The local probe is the
  device's `/api/health` (any HTTP answer = alive).
- **Target:** hub when configured and reachable; else local when the device answers; else the
  static offline page. On the local/offline fallback the policy backoff re-evaluates the hub first
  and returns to it when it answers; the explicit tray "local" choice is not overridden by that
  retry. A hub load that fails mid-load falls back once to the local entry; the next backoff tick
  probes the hub again. There is no periodic navigation watchdog while on the hub.
- **Document allowlist:** hub `/`, `/app` and (while the entry keeps the login-code redirect)
  `/next`; local `/` and `/app` only. `/console-app*` is retired and refused; `/session`, `/health`,
  `POST /auth`, `POST /logout` and `/entry/identity` are XHR/subresource routes, never documents.
  Origin equality is parsed, userinfo is refused, and foreign/lookalike/other-port navigations snap
  back to the selected entry with the policy tripwire log.
- **Offline page:** names the hub origin when configured, the local entry, the requested address
  and the retry behaviour; the Retry button reloads the page.

## Shortcut menu and tray (G8)

The desktop chrome has a ten-row shortcut table (`src/app-menu.ts`): Session — New
Terminal `Ctrl+Shift+T`, New SSH Connection `Ctrl+Shift+S`, New Serial Connection `Ctrl+Shift+P`,
New Browser Session `Ctrl+Shift+B`; Window — Close Window `Ctrl+W`, Reload Window `Ctrl+R`, Zoom In
`Ctrl+=`, Zoom Out `Ctrl+-`, Reset Zoom to 100% `Ctrl+0`, Open Developer Tools `Ctrl+Shift+I`. It is a
real application menu (`Menu.setApplicationMenu`), never a system-wide `globalShortcut`, and every
window hides the menu bar until Alt asks for it (`autoHideMenuBar` in `src/window-chrome.ts`).
Accelerators target the focused desktop window — main or host; a focused browser-session window is
never a shortcut target. `Close Window` calls `close()` on that window: the main and host windows
hide to the tray and never quit the app. Window zoom is the window's own 0.5–2.0 ten-percent range,
deliberately separate from the embedded views' policy-wasm range.

The tray carries the four Session rows first (same order as the menu: New Terminal, New SSH
Connection…, New Serial Connection…, New Browser Session…), then a separator and the existing rows:
`Open local page (this machine)`, `Open hub`, `Browser`, `Harness`, version/update, health,
diagnostics/About/desktop data folder and `Quit Summrise`. Both entry rows target the main window;
there is no remote-console row, no console window, no system-browser door for the hub/local
entries, and no fallback row.

The four Session rows deliver the deep-link fragments (`#device/terminal/new=local`,
`#device/terminal/new=ssh`, `#device/terminal/new=serial`, `#device/browser/open=about%3Ablank`) to
the main window. `src/console-links.ts` holds the fragments, the JSON-escaped
`window.location.hash = <JSON string>` script and the hash-vs-load decision: an admitted hub or
local entry page gets the hash through `executeJavaScript`; an offline, foreign or not-yet-loaded
main window is first loaded at the selected entry URL plus the fragment, then focused. Delivery never rewrites the hash
itself — consuming it is the page's job — so a repeat click triggers the form again.
`New Browser Session…` first opens a controlled browser-session window through the 9444
`browserOpen` door and only falls back to the main-window fragment when that door fails or is
refused.

## Window state (G9)

The main (hub/local entry) window and the host (Browser/Harness) window each remember their own place,
size, maximized/fullscreen state and page zoom in `%LOCALAPPDATA%\Summrise\desktop-window.json`
(falling back to `<userData>\desktop-window.json` when `LOCALAPPDATA` is unset or empty). The file
sits beside the device's own state but is a different file: the desktop and the device never share
geometry, and nothing here is scaled by a display's `scaleFactor` — all values are DIP. A missing,
unreadable, corrupt or wrong-version file falls back to the 1200x800 centred
default; a position whose rectangle does not overlap a single display's workArea by at least 64 DIP
on each axis is re-centred; a partly offscreen position is shifted back onto its workArea; sizes
are clamped to 800x600..workArea; a maximized window saves `getNormalBounds()`; fullscreen wins
over maximized; zoom is clamped to 0.5–2.0. The Windows record's `zoomFactor` is the legacy/default
factor and `zoomByOrigin` is an additive map (version stays 1, so old readers ignore it and old
records without it restore `zoomFactor`) from a loaded URL's origin to that origin's factor: http(s)
URLs key on their origin, file pages (the offline page) on `"file://"`, and an empty/about:blank/opaque
URL has no key and falls back to `zoomFactor`. Each window applies `zoomByOrigin[origin] ??
zoomFactor` on every top-level `did-finish-load` (once per load: `setZoomFactor` starts no
navigation, and a zoom the operator sets between loads is not overwritten); a flush stores the
current origin's factor in the map (and as `zoomFactor`) while merging over the other saved origins,
which are preserved; the map is capped at 16 origins, newest first. The format and placement rules
live in `src/window-state.js` (hand-written CJS with a `.d.ts` twin; no new dependency).
`SUMMRISE_WINDOW_STATE=0` is the field rollback switch: it disables both restoring and saving and
leaves the state file untouched. Deleting the file returns to the default. `--check-window` builds
its own fixed window and never reads or writes the state file (`--self-check` has no window).
Geometry is validated at window creation only; a monitor unplugged while the app runs is left to
the OS.

## Commands

```
npm install
npm run build:js    # tsc emit: src/*.js generated in place from src/*.ts (gitignored, never committed)
npm test            # builds the JS first (pretest), then node --test: shell policies, browser sessions, embedded views, device port
npm run typecheck   # tsc --noEmit
npm run dist -- --win dir   # dist/win-unpacked (no installer; no wine needed)
```

The tests read `device/tests/fixtures/embedded-bridge.json`.

`build:js` emits in place (`outDir: "src"`), so the generated `src/*.js` sit beside their `.ts`
sources and are gitignored — never commit them. `tsconfig.json` carries `"exclude": []` because
tsc otherwise excludes the output directory from its own inputs (TS18003) when `outDir` is `src`;
the `include` is already narrowed to `src/**/*.ts`, so nothing extra is pulled in. Hand-written
JS with no `.ts` twin (`host.js`, `tray-menu.js`, `device-page.js`, `device-port.js`,
`install-root.js`, `window-state.js`, `self-check.js`, the policy WASM loaders) stays tracked as
before; `window-state.d.ts` is its typed twin for `main.ts`, the same pattern as `device-port`.

## Release payload (version injection, face, sign)

The committed `package.json` is the `0.2.0` placeholder; CI and `publish-canary.bash` inject the
release version through electron-builder's `extraMetadata` (deep-merged into the packaged
`package.json`, so `app.getVersion()` and the tray About read `$VERSION`), build with
`-c.win.signAndEditExecutable=false`, then let `pe-face.mjs` write the brand icon and PE
`FileVersion`/`ProductVersion` `$VERSION.0`:

```
npm run dist -- --win dir -c.win.signAndEditExecutable=false -c.extraMetadata.version="$VERSION"
node scripts/pe-face.mjs --exe dist/win-unpacked/SummriseDesktop.exe --icon icon.ico --version "$VERSION"
node scripts/probe-pe-face.mjs --exe dist/win-unpacked/SummriseDesktop.exe --icon icon.ico --version "$VERSION.0"
python ../../scripts/check-windows-versioninfo.py --expect "$VERSION.0" dist/win-unpacked/SummriseDesktop.exe
```

`probe-pe-face.mjs` and the independent Python VERSIONINFO reader are the proof; the asar must
carry `package.json` at `$VERSION` and the built `src/*.js` (the CI/publish steps check both).
**Authenticode-sign `SummriseDesktop.exe` only after `pe-face.mjs`** — signing first would pin an
unfaced image whose icon/version resources are then stale. `installer.yml` and
`publish-canary.bash` own this pipeline; see `docs/OPERATIONS.md` ("The Electron desktop host
(P2)").

## CLI checks (`--self-check`, `--check-window`)

`--self-check` prints one JSON document and exits with its verdict; `--check-window` is the
installer's window smoke (session refusal by name, the LOCAL entry page, named failures). Neither
owns a tray, helper, browser slot or 9444 listener, and neither reads or writes
`desktop-window.json`; `--check-window` never probes the hub, and `--self-check` never fetches the
hub (it reads the local `/session` for the recorded origin, or argv/env/file decide). `--self-check`
adds `hub-origin` (valid shape or unset, with its source), `local-entry`, `entry-target`, and the
`hub-tripwire-*` items (required only when a hub origin is configured); it reports `helper-payload`
and no `shell-payload` (P2 retired it). An old shortcut that still passes `--fallback` is ignored:
the flag is not an intent, no fallback process is spawned, and `--self-check`/`--check-window`
precedence is unchanged. Both
end through `src/cli-exit.js`: stdout's flush barrier is awaited (empty write), with a 1.5 s unref'd
timeout fallback, and the process exits once with the unchanged code — because on Windows a piped
stdout write is asynchronous and an immediate exit can truncate the document/lines the installer CI
captures. Normal launch and quit paths are unchanged.
