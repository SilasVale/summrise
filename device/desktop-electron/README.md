# summrise-desktop

The Electron desktop host: tray, main window, native menu, single instance, helper ownership and
CDP/browser-session host. It is the installed app's Run/shortcut target and the only desktop
surface: P2 removed the old Rust/WebView2 fallback, its tray row and its `--fallback` handling.
Local-first slice 1 (`docs/design/2026-12-17-local-first-group-architecture.md` §7) replaced the
hub-first main window and the full-size tray with this machine's local entry, native window
frames, a minimal tray and the approved light brand icons. The local-first shell, the group tray state and the 2.2.15 break-glass AI rows are landed; the
desktop suite is 249 passed / 0 failed (Electron shell suite) (`node --test test/*.mjs`, no Electron; real Windows interactive
behavior remains an operator item). See
`docs/design/2026-12-17-local-first-status.md`.

## Local-first main window and offline fallback

The main window opens THIS machine's local entry (`http://127.0.0.1:<device port>/`) whenever it
answers, and the static `offline.html` when it does not. There is no hub origin, no public
console origin, no login page and no hub-origin precedence: `--hub-origin`, `SUMMRISE_HUB_ORIGIN`,
`<install>\etc\hub-origin.txt` and the local `/session` `hub_origin` read are retired, and the
host never reads `/session` or probes a hub.

- **Port:** `SUMMRISE_PORT` > the written `device.port` (`%ProgramData%\SummriseHelper\device.port`
  is the narrow user-readable per-boot pointer; then `<install>\data\device.port`, with
  `SUMMRISE_DATA` as the explicit override; then the legacy `%ProgramData%\Summrise\device.port`
  until an upgrade migrates) > the pre-first-run `config.yaml` `server.port` > 7737. A custom-port
  install writes its port to `device.port`; the retired 18080 default and the hub-entry listener
  7736 are never the fallback. The durable device data root is `<install>\data` (not
  ProgramData); `%LOCALAPPDATA%\Summrise` is only this host's per-user window state.
- **Liveness:** the host asks the device's `GET /api/health`; any HTTP answer means the local entry
  is alive. The chosen target is local when it answers, the offline page otherwise.
- **Offline page:** names the requested address and this machine's local entry, says the local
  page opens as soon as the device on this machine answers, and its Retry button reloads the
  page. Automatic bounded retries re-probe the local entry and leave the offline page as soon as
  it answers; a local page that fails mid-load falls to the offline page once, and the next retry
  tick re-probes. A device that stops answering while the local page is showing re-enters the
  same loop.
- **Documents:** the main window admits only local `/` and `/app`; the offline `file:` page is
  the one other admitted document. `/console-app*` is retired; `/next`, `/session`, `/health`,
  `/auth`, `/logout` and `/entry/identity` are never main-frame documents. Origin equality is
  parsed, userinfo is refused, and a foreign, lookalike, userinfo or other-port navigation is
  snapped back to the selected local entry and logged as a blocked stray navigation. The main
  window has no preload; a `target=_blank` from it opens a sandboxed browser session instead.
- **Source:** `src/hub-entry.js` (hand-written CJS + `.d.ts` twin, no Electron import; the module
  keeps its legacy name) owns the pure decision tables; `src/main.ts` owns when they run.
  `test/hub-entry.test.mjs` pins the tables and `test/main-lifecycle.test.mjs` pins the
  window/load loop.
- **Visibility:** the window shows at launch (`SUMMRISE_START_VISIBLE=0` restores tray-first);
  closing hides to the tray with a one-time notification. A second instance with no flags focuses
  the main window; `--browser`/`--harness` on launch or on a second instance also open the host
  window on that tab.

## Native window frames and application menu

Every shell window — main, host, browser-session and the `--check-window` smoke — uses the
platform's native frame (`windowChrome()`): `{ autoHideMenuBar: true }` on Windows/Linux and `{}`
on macOS. The OS draws the title bar, drag region, minimise/maximise/close, resize edges and the
Alt+Space system menu; page content begins below the caption. There is no hidden titlebar
overlay, no frameless fallback, no page-drawn caption cluster and no caption IPC; `host.html` and
`preload.ts` exposes only the browser/harness bridges; `host.html` carries no titlebar or caption
markup.

The application menu (`src/app-menu.ts`) is the shortcut table, installed once with
`Menu.setApplicationMenu` and never a system-wide `globalShortcut`. `autoHideMenuBar` keeps the
bar hidden until Alt asks for it. It has fifteen rows in four sections:

- **Session:** New Terminal `Ctrl+Shift+T`, New SSH Connection… `Ctrl+Shift+S`, New Serial
  Connection… `Ctrl+Shift+P`, New Browser Session… `Ctrl+Shift+B`.
- **Window:** Close Window `Ctrl+W`, Reload Window `Ctrl+R`, Zoom In `Ctrl+=`, Zoom Out
  `Ctrl+-`, Reset Zoom to 100% `Ctrl+0`, Open Developer Tools `Ctrl+Shift+I`.
- **AI:** Stop AI Work, Resume AI Work (no chords; they call the local operator routes
  `POST /api/local/operator/stop` and `POST /api/local/operator/pause {scope:"all",paused:false}`
  and report the result — the break-glass stop/resume outside the read-only workbench).
- **Help:** About Summrise, Copy Shell Diagnostics, Open Desktop Data Folder (no chords; these
  moved out of the tray).

Accelerators target the focused shell window and never a browser-session window (an AI-driven
page is not an operator surface). `Close Window` calls `close()` on the target; the main and host
windows hide to the tray rather than quit. Window zoom steps 10% within 0.5–2.0, separate from
the embedded views' policy range. About names the build, local entry and data folder; diagnostics
copies the build, the last health observation, the local entry and the data folder (no token,
grant or device identity); the data folder is `%LOCALAPPDATA%\Summrise`, holding
`desktop-window.json` (this host writes no log file).

## Minimal tray, deep links and the host window

The tray's top-level rows are exactly `Open Summrise`, `New ▸`, `Stop AI Work`, `Resume AI Work`,
`Check for updates…` and `Quit Summrise` (separators between groups); `New ▸` carries the four
Session rows above. **Stop AI Work** / **Resume AI Work** call the local operator API and report
the result; they are the break-glass control outside the read-only workbench. The same stop/resume
is available without the page through `scripts/operator-stop` (`stop|resume|status --port`; the
hub default is `:7737`, a device passes its `<data>/device.port`; loopback + same-origin, no
bearer).
`Open Summrise` (or a tray click) focuses the main window and re-enters local-entry selection; it
never opens the system browser. The old rows are gone, not hidden: `Open local page (this
machine)`, `Open hub`, `Browser`, `Harness`, the version/health rows, `Copy shell diagnostics`,
`About Summrise`, `Open desktop data folder`, `Open console` and the fallback rows.

The tooltip carries the facts the tray no longer shows as rows:
`Summrise <version> · <Local or Group> · <state>`. The group slot comes from this machine's
`GET /api/group/status` (`Local` when not joined, `Group: <name>`, `Group: <name> (out of sync)` or
`Group: <name> (recovery needed)`), so the tooltip reads `Summrise <version> · <Local or Group> ·
<state>`.
`<state>` is the live observation the policy crate computes from the 30 s status poll ("starting"
before the first poll). `Check for updates…` opens a dialog naming the running version and states
that updates are installed by the Summrise setup, not downloaded by the app; this host has no
update check or download. On Windows 11, a once-per-profile hint points at Settings →
Personalization → Taskbar → Other system tray icons when the tray icon may be hidden.

The four Session rows deliver deep-link fragments (`#device/terminal/new=local`,
`#device/terminal/new=ssh`, `#device/terminal/new=serial`,
`#device/browser/open=about%3Ablank`) to the main window. `src/console-links.ts` holds the
fragments, the JSON-escaped hash script and the hash-vs-load decision: an admitted local entry
page gets the hash through `executeJavaScript`; an offline, foreign or not-yet-loaded main window
is first loaded at the local entry URL plus the fragment, then focused. Delivery never rewrites
the hash itself — consuming it is the page's job — so a repeat click triggers the form again.
At the 2026-12-17 pause the local page's route table maps legacy `#device/<tab>` fragments to a
Machine tab and does not yet consume `new=`/`open=`, so a fallback fragment opens the tab without
starting a session (open follow-up — see `docs/design/2026-12-17-local-first-status.md`).
`New Browser Session…` first calls `browserOpen` — the same operation the 9444 `browser-open`
control route exposes — and only falls back to the main-window fragment when that refuses or
fails.

The host window (`Summrise Browser`) is hidden at boot and is the only frame with `preload.js`.
It hosts the Browser view (the page an AI also drives over CDP `:9333`) and the Harness view
(loopback); the browser view is created at startup at `about:blank` with no eager navigation.
It has no tray rows: `--browser`/`--harness` on launch, or a second instance carrying one, opens
it; closing hides it, and a crashed host renderer hides its views. Browser-session windows are
separate AI-driven windows created by `browserOpen` (the 9444 control API and `New Browser
Session…`), capped by the policy crate and never shortcut targets. The 9444 loopback control API
keeps browser-open/close/list and icon-status; it is a control API, not a page server.

## Icons

`icon.ico` is the approved **light** brand mark (white `#FFFFFF` rounded tile, ink `#121214` border
and squared S, orange `#e8590c` sun arc) as seven PNG entries: 16, 24, 32, 48, 64, 128 and 256 px.
`icon.png` is the same 256 px render, byte-identical to the ICO's 256 px entry. The tray resolves
`icon.ico` on Windows and `icon.png` on Linux/macOS; the main, host and browser-session windows and
electron-builder's Windows executable use the same assets. The 16/32/128 rasters match
`device/console-page/assets`, and the installer icon is `device/installer/assets/summrise.ico`. The
light mark is the one brand mark on tray, taskbar/window, package executable, Start-menu shortcut,
installer and landing favicon; the earlier dark ink tile and the legacy orange sunrise are retired.
`test/icon-facts.test.mjs` decodes the ICO/PNG and pins the light palette (white-dominant tile),
geometry, asset match and wiring; `GET /api/shell/icon-status` reports the resolved paths and what
`nativeImage` decoded for tray and window.

The host window (`src/host.html` + `src/host.css`) and the offline fallback (`src/offline.html`)
inline the same light mark as an SVG (white tile, ink border/S, orange arc, `aria-hidden="true"`)
beside the Summrise wordmark; neither shell draws the retired terracotta text monogram.

## Window state (G9)

The main (local entry or offline page) window and the host (Browser/Harness) window each remember
their own place, size, maximized/fullscreen state and page zoom in
`%LOCALAPPDATA%\Summrise\desktop-window.json` (falling back to `<userData>\desktop-window.json`
when `LOCALAPPDATA` is unset or empty). The file sits beside the device's own state but is a
different file: the desktop and the device never share geometry, and nothing here is scaled by a
display's `scaleFactor` — all values are DIP. A missing, unreadable, corrupt or wrong-version file
falls back to the 1200x800 centred default; a position whose rectangle does not overlap a single
display's workArea by at least 64 DIP on each axis is re-centred; a partly offscreen position is
shifted back onto its workArea; sizes are clamped to 800x600..workArea; a maximized window saves
`getNormalBounds()`; fullscreen wins over maximized; zoom is clamped to 0.5–2.0. The Windows
record's `zoomFactor` is the legacy/default factor and `zoomByOrigin` is an additive map (version
stays 1, so old readers ignore it and old records without it restore `zoomFactor`) from a loaded
URL's origin to that origin's factor: http(s) URLs key on their origin, file pages (the offline
page) on `"file://"`, and an empty/about:blank/opaque URL has no key and falls back to
`zoomFactor`. Each window applies `zoomByOrigin[origin] ?? zoomFactor` on every top-level
`did-finish-load` (once per load: `setZoomFactor` starts no navigation, and a zoom the operator
sets between loads is not overwritten); a flush stores the current origin's factor in the map
(and as `zoomFactor`) while merging over the other saved origins, which are preserved; the map is
capped at 16 origins, newest first. The format and placement rules live in `src/window-state.js`
(hand-written CJS with a `.d.ts` twin; no new dependency). `SUMMRISE_WINDOW_STATE=0` is the field
rollback switch: it disables both restoring and saving and leaves the state file untouched.
Deleting the file returns to the default. `--check-window` builds its own fixed window and never
reads or writes the state file (`--self-check` has no window). Geometry is validated at window
creation only; a monitor unplugged while the app runs is left to the OS.

## Commands

```
npm ci
npm run build:js    # tsc emit: src/*.js generated in place from src/*.ts (gitignored, never committed)
npm test            # builds the JS first (pretest), then node --test test/*.mjs
npm run typecheck   # tsc --noEmit
npm run dist -- --win dir   # dist/win-unpacked (no installer; no wine needed)
```

The suite runs on Node builtins, needs no Electron binary or display, and covers the local-first
entry, native chrome, tray/menu (including the break-glass Stop/Resume AI Work rows and the
operator-stop CLI), icons, browser sessions, embedded views, device port, CLI checks and window
state. It reads `device/tests/fixtures/embedded-bridge.json`.

`build:js` emits in place (`outDir: "src"`), so the generated `src/*.js` sit beside their `.ts`
sources and are gitignored — never commit them. `tsconfig.json` carries `"exclude": []` because
tsc otherwise excludes the output directory from its own inputs (TS18003) when `outDir` is `src`;
the `include` is already narrowed to `src/**/*.ts`, so nothing extra is pulled in. Hand-written JS
with no `.ts` twin (`host.js`, `hub-entry.js`, `shell-diagnostics.js`, `tray-menu.js`,
`device-port.js`, `install-root.js`, `window-state.js`, `self-check.js`,
`cli-exit.js`, the policy WASM loaders) stays tracked as before; each typed twin is its `.d.ts`
(for example `tray-menu.d.ts`, `window-state.d.ts`, `hub-entry.d.ts`), the same pattern as
`device-port`.

## Release payload (version injection, face, sign)

The committed `package.json` is the `0.2.0` placeholder; CI and `scripts/publish-canary.bash`
inject the release version through electron-builder's `extraMetadata` (deep-merged into the packaged
`package.json`, so `app.getVersion()` and the About dialog read `$VERSION`), build with
`-c.win.signAndEditExecutable=false`, then let `pe-face.mjs` write the brand icon (from
`icon.ico`) and PE `FileVersion`/`ProductVersion` `$VERSION.0`:

```
npm run dist -- --win dir -c.win.signAndEditExecutable=false -c.extraMetadata.version="$VERSION"
node scripts/pe-face.mjs --exe dist/win-unpacked/SummriseDesktop.exe --icon icon.ico --version "$VERSION"
node scripts/probe-pe-face.mjs --exe dist/win-unpacked/SummriseDesktop.exe --icon icon.ico --version "$VERSION.0"
python ../../scripts/check-windows-versioninfo.py --expect "$VERSION.0" dist/win-unpacked/SummriseDesktop.exe
```

`probe-pe-face.mjs` and the independent Python VERSIONINFO reader are the proof; the asar must
carry `package.json` at `$VERSION` and the built `src/*.js` (the CI/publish steps check both).
**Authenticode-sign `SummriseDesktop.exe` only after `pe-face.mjs`** — signing first would pin an
unfaced image whose icon/version resources are then stale.
`.github/workflows/installer.yml` and `scripts/publish-canary.bash` own this pipeline; see
`docs/OPERATIONS.md` ("The Electron desktop host (P2)").

## CLI checks (`--self-check`, `--check-window`)

`--self-check` prints one JSON document and exits with its verdict. It opens no window, tray,
helper, browser slot or 9444 listener, and — unlike `--check-window` — it never refuses session
0. Its items include
`install-root`, `app-payload`, `executable`, `config` (reported, not failed), `shell-policy`,
`url-policy`, `agent-port`, `dsh-port`, `default-page`, `tripwire-admits-default-page`,
`tripwire-rejects-foreign-page`, `tripwire-rejects-lookalike-host`, `tripwire-rejects-userinfo`,
`hub-origin` (informational only: "not configured (local-first; the hub entry is retired)"; the
installer probe reads the name), `local-entry` (required: bare loopback
`http://127.0.0.1:<device port>/`, never 7736 or a remote origin), `entry-target` (informational:
the local entry when it answers; the offline page otherwise), `helper-payload` and `session`.
It probes no hub, reads no `/session` and reads no window state.

`--check-window` is the installer's window smoke. Session 0 (or an unreadable session name) is
refused by name with exit 2 before a window exists; an interactive session builds a visible,
native-framed window on the local entry (no hub probe, no window-state read), evaluates the local
document tripwire decisions and waits for the page load (15 s bound). It exits 0 only when the
loaded document is the local entry page, and 1 on a window-build or load failure. Its named lines
are `check-window: opening <url>` and `check-window: window and view built for <url>`, plus the
refusal and failure lines.

Both checks run before the single-instance lock, helper, tray and 9444 listener, and both end
through `src/cli-exit.js`: stdout's flush barrier is awaited (empty write), with a 1.5 s unref'd
timeout fallback, because on Windows a piped stdout write is asynchronous and an immediate exit
can truncate the document/lines the installer CI captures. Normal launch and quit paths are
unchanged. A stale shortcut that still passes `--fallback` is ignored: the flag is not an intent
and no fallback process is spawned; `--check-window` still wins over `--self-check`.
