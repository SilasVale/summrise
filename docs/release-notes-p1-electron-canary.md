# P1 canary release notes — the Electron desktop surface (draft)

> **Status: DRAFT / not published.** This note is for the next internal canary that carries the P1
> Electron desktop surface (`feat/electron-p1`). Fill the version, tag, source commit, CI/installer
> run IDs, asset SHA-256 values and real-Windows acceptance evidence at cut time; do not publish it
> before the P1 real-Windows acceptance checklist (lanes24 `electron-windows-acceptance.md` §B)
> passes. Index: [RELEASE.md](RELEASE.md).
>
> Draft field placeholders: version `2.0.xx`, source `________`, CI `________`, installer run
> `________`, acceptance evidence `/mnt/build/lanes24/electron-p1-exec.md` (P1 local) + `________`
> (real Windows).

## What changed

- **The Electron desktop app is the visible Windows surface.** The durable autostart
  `HKLM\...\Run\SummriseShell` and both common shortcuts now start
  `<install>\desktop\SummriseDesktop.exe` with **zero arguments**. The tray, main window, menu and
  session links come from the Electron host. The Rust `summrise-shell.exe` remains only a
  window-only `--panel` fallback in P1 (removed in P2).
- **Hub-origin main window with local loopback fallback.** The main window opens the configured hub
  origin when `<hub>/health` answers, and falls back to this machine's local entry
  (`http://127.0.0.1:<port>/`) when the hub is unreachable; both down shows the local offline page.
  Origin precedence: `--hub-origin` argv > `SUMMRISE_HUB_ORIGIN` env > local `GET /session`
  `hub_origin` > `<install>\etc\hub-origin.txt` > `https://console.saisi.online/`. A navigation
  tripwire snaps the window back to the admitted entry pages. The tray's `Open hub` and
  `Open local page (this machine)` rows are the two doors; the tray no longer probes the remote
  console. Hub origin, local entry and entry target are reported by `--self-check`; the tray
  diagnostics show the hub origin, local entry and log folder (no credentials).
- **One helper owner.** The Electron host starts and owns `summrise-helper.exe` (parent-pinned,
  `Local\SummriseShell` lease). `summrise-launch --start-shell` starts `SummriseDesktop.exe` and does
  not start the helper; the Rust fallback keeps its launcher-started helper. A second helper owner
  is refused by the lease rather than attaching.
- **WebView2 is no longer bundled.** The setup stops fetching/shipping the Evergreen bootstrapper
  and only logs the runtime state. The Electron surface ships its own Chromium; the Rust `--panel`
  fallback names an absent WebView2 runtime instead of bundling it.
- **Old second owner cleaned at install.** The legacy `SummriseDesktop` scheduled task and Run
  value are removed during a same-root install; a failed task delete aborts rather than leaving two
  starters. `SummriseShellStart` (one-shot) is deleted on every path and on uninstall. Uninstall
  removes `desktop\`, the flat binaries, the Run values and the installer tasks, while a silent
  uninstall keeps the device data.
- **Version injection and face proof.** `SummriseDesktop.exe` gets its release version from
  electron-builder `extraMetadata` (packaged asar `package.json`; `app.getVersion()`), and
  `FileVersion`/`ProductVersion` `$VERSION.0` plus the brand icon from `pe-face`; the PE is signed
  only after the face. The installer CI / canary publisher also prove the packaged asar carries
  `package.json` at `$VERSION`, the required `src/*.js`, and the `INTEGRITY(ELECTRONASAR)` hash
  matching the shipped asar header. The committed `package.json` stays the `0.2.0` placeholder;
  the shipped version is no longer `0.2.0`.
- **Diagnostics.** `SummriseDesktop.exe --self-check` prints one JSON document on stdout and exits
  with its verdict; `--check-window` is the window smoke (session 0 refuses by name with exit 2; an
  interactive session builds the local window). The Electron host writes no `shell.log`; window
  state is `%LOCALAPPDATA%\Summrise\desktop-window.json`. The Rust fallback still writes its own
  `shell.log`.
- **Unchanged in P1:** the console/operator page, the device runtime, the release asset roles and
  the M4 console removal are not part of this branch (pre-M4 base); P1 adds no release role or
  asset. See the C5d/C5e handoff in [RELEASE.md](RELEASE.md).

## Upgrade from 2.0.50

Run the new Setup over the existing install (`/S /D=<install>` for silent). The setup stops
`SummriseDesktop.exe` and `summrise-helper.exe` before replacing `desktop\`, removes the legacy
`SummriseDesktop` task/Run value, replaces the Run value and both shortcuts with the Electron
target, grants Users RX on the desktop tree, and deletes the one-shot `SummriseShellStart` task
after starting the surface. The first start after upgrade creates
`%LOCALAPPDATA%\Summrise\desktop-window.json`; the Rust shell's `window.json` is not migrated. An
operator may write `<install>\etc\hub-origin.txt` before first launch or let the local `/session`
answer supply the hub origin; otherwise the product default applies.

## Rollback

Rollback target is the previous signed **2.0.50** release, whose artifacts and installers must stay
on the mirror. **Before** promoting the P1 canary pointer: stop the hub, restore nginx to the 2.0.50
console/state, and reinstall the signed 2.0.50 Setup. **After** promotion: fix forward or reinstall
2.0.50 manually per `final-deploy` §6 phase 7/§8.2. The pre-P1 2.0.50 installer does not know
`SummriseDesktop.exe`: stop it (`taskkill /IM SummriseDesktop.exe /F`) before running the 2.0.50
Setup, or uninstall P1 first, so the rollback does not leave a second running desktop owner.
Internal R0/R1 drills and the 2.0.50 rollback rehearsal are recorded in the real-Windows P1
acceptance evidence before the canary is called accepted.

## Known limits

- Real Windows acceptance (lanes24 `electron-windows-acceptance.md` §B) is pending; no P2 or public
  release may rely on Linux-only evidence. Windows CI installer and `device-windows` runs for this
  branch are pending at draft time.
- P1 keeps the Rust `--panel` fallback; on a machine without WebView2 it degrades to naming its
  absence. P2 removes the fallback UI and `--panel`.
- Pre-M4 base: console handling, console assets and the console deploy scripts remain (C5d/C5e
  handoff). The release asset shape and candidate-mode release tooling are unchanged in P1.
- G4: the committed policy wasm was not rebuilt in P1; it still defaults to the legacy port/env and
  the host overrides via `setAgentPort`.
- `scripts/test-helper-producers.mjs` (not in CI) still models the pre-P1 five-PE producers; it
  needs a release-lane/P2 update to include the Electron payload.
- Windows installer CI timeout was raised from 45 to 60 minutes conservatively; the first P1 run
  measures the real duration.

## Verification summary (fill at cut)

- Local P1 gates and ENVIRONMENT: see [RELEASE.md](RELEASE.md) P1 section and
  `/mnt/build/lanes24/electron-p1-exec.md`.
- Real Windows evidence: `________` (machine, session, operator, HEAD, version, SHA-256, per-item
  pass/fail).
