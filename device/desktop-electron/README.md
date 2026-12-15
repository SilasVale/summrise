# summrise-desktop

The legacy Electron local surface, vendored into the product: tray, window, native menu, single
instance, CDP/browser-session host — the app the operator asked for instead of the Rust/WebView2
`summrise-shell`.

## What is different from the legacy copy

- **It finds the 2.0.0 device, not the legacy agent.** `src/device-port.js` reads
  `%ProgramData%\SummriseHelper\device.port` (the user-readable copy the device writes), then
  `<data>\device.port`, then falls back to the legacy `SUMMRISE_AGENT_PORT` / `config.yaml` /
  18080 path. The app's liveness probe asks the device's `/api/health`.
- **It loads the device-local page at `/`.** The legacy agent served the panel at `/desktop/`; the
  device served its own documents at `/activity` and `/panel` until 2026-12-14, when the local
  React page root-flipped to `/` (with `/app` and the `/console-app` alias). The window opens `/`
  today and shows at launch (`SUMMRISE_START_VISIBLE=0` restores tray-first start).
- **The tray carries the Rust shell's diagnostics trio, degraded.** "Open console" resolves the
  configured console (`SUMMRISE_CONSOLE_URL` / `<data>/console.json` / product default), probes it,
  and opens it in the system browser — or focuses the local page when nothing answers. "Copy shell
  diagnostics", "About Summrise" and "Open shell log folder" mirror the Rust tray's rows; this host
  writes no `shell.log` (the folder is where the fallback Rust shell's log lives).

## What is not done yet

The **legacy panel UI** (`panel-react`) is not wired up. Its pages call the legacy agent's
`/api/sessions`, `/api/settings`, `/api/workspace/*`, `/api/tools/*` and so on, which the 2.0.0
device does not serve; shipping it means building the SPA and adding a compatibility layer (or
mapping each page onto the device's capabilities). Until then the window shows the device's own
local page at `/`, and the tray/health facts come from the device.

## Shortcut menu and tray (G8)

The desktop chrome has the Rust shell's ten-row shortcut table (`src/app-menu.ts`): Session — New
Terminal `Ctrl+Shift+T`, New SSH Connection `Ctrl+Shift+S`, New Serial Connection `Ctrl+Shift+P`,
New Browser Session `Ctrl+Shift+B`; Window — Close Window `Ctrl+W`, Reload Window `Ctrl+R`, Zoom In
`Ctrl+=`, Zoom Out `Ctrl+-`, Reset Zoom to 100% `Ctrl+0`, Open Developer Tools `Ctrl+Shift+I`. It is a
real application menu (`Menu.setApplicationMenu`), never a system-wide `globalShortcut`, and every
window hides the menu bar until Alt asks for it (`autoHideMenuBar` in `src/window-chrome.ts`).
Accelerators target the focused shell window — main or host; a focused browser-session window is
never a shortcut target. `Close Window` calls `close()` on that window: the main and host windows
hide to the tray and never quit the app. Window zoom is the window's own 0.5–2.0 ten-percent range,
deliberately separate from the embedded views' policy-wasm range.

The tray carries the four Session rows first (same order as the menu: New Terminal, New SSH
Connection…, New Serial Connection…, New Browser Session…), then a separator and the existing rows:
`Open local page`, `Open console`, `Browser`, `Harness`, `Open fallback shell (window only)`,
version/update, health, diagnostics/About/log folder and `Quit Summrise`. `Open console` stays the
degraded remote-console probe (system browser, local fallback): **there is no console window and no
console-window code path** — the console's home is P1/G7.

The four Session rows deliver the Rust shell's deep-link fragments (`#device/terminal/new=local`,
`#device/terminal/new=ssh`, `#device/terminal/new=serial`, `#device/browser/open=about%3Ablank`) to
the main window. `src/console-links.ts` holds the fragments, the JSON-escaped
`window.location.hash = <JSON string>` script and the hash-vs-load decision: an admitted device page
gets the hash through `executeJavaScript`; an offline, foreign or not-yet-loaded main window is first
loaded at the device page URL plus the fragment, then focused. Delivery never rewrites the hash
itself — consuming it is the page's job — so a repeat click triggers the form again.
`New Browser Session…` first opens a controlled browser-session window through the 9444
`browserOpen` door and only falls back to the main-window fragment when that door fails or is
refused.

## Window state (G9)

The main (device page) window and the host (Browser/Harness) window each remember their own place,
size, maximized/fullscreen state and page zoom in `%LOCALAPPDATA%\Summrise\desktop-window.json`
(falling back to `<userData>\desktop-window.json` when `LOCALAPPDATA` is unset or empty). The file
sits beside the Rust shell's `%LOCALAPPDATA%\Summrise\window.json` but is a different file: the two
shells never share geometry, and nothing here is scaled by a display's `scaleFactor` — all values
are DIP. A missing, unreadable, corrupt or wrong-version file falls back to the 1200x800 centred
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

## CLI checks (`--self-check`, `--check-window`)

`--self-check` prints one JSON document and exits with its verdict; `--check-window` is the
installer's window smoke (session refusal by name, the default page, named failures). Neither owns a
tray, helper, browser slot or 9444 listener, and neither reads or writes `desktop-window.json`. Both
end through `src/cli-exit.js`: stdout's flush barrier is awaited (empty write), with a 1.5 s unref'd
timeout fallback, and the process exits once with the unchanged code — because on Windows a piped
stdout write is asynchronous and an immediate exit can truncate the document/lines the installer CI
captures. Normal launch and quit paths are unchanged.
