# P2 canary release notes — the Electron-only desktop surface (draft, historical)

> **Superseded.** The final 2.1.0 shape and notes are
> [release-notes-2026-12-17-2.1.0-canary.md](release-notes-2026-12-17-2.1.0-canary.md); this P2
> draft is kept as the P2 interim (4-role / 14-asset) record. Its "interim release asset set",
> "C5e handoff" and "Known limits" paragraphs describe the P2 state, not 2.1.0.
>
> **Status: DRAFT / not published.** This note is for the next internal canary that carries P2
> (`feat/electron-p2`, rebased on `73defa9f`). Fill the version, tag, source commit, CI/installer
> run IDs, asset SHA-256 values and real-Windows acceptance evidence at cut time; do not publish it
> before the P2 real-Windows acceptance checklist (lanes24 `electron-windows-acceptance.md` §C)
> passes. Index: [RELEASE.md](RELEASE.md).
>
> Draft field placeholders: version `2.0.xx`, source `________`, CI `________`, installer run
> `________`, acceptance evidence `/mnt/build/lanes24/electron-p2-exec.md` (P2 local) + `________`
> (real Windows).

## What changed

- **Electron is the one desktop shell.** `device/shell` is gone: no `summrise-shell.exe` is built,
  installed or shipped. The tray, main window, menu and session links are the Electron host
  (`<install>\desktop\SummriseDesktop.exe`, pinned Electron/Chromium). The setup no longer bundles
  or requires WebView2; it only logs the machine's WebView2 state as information.
- **One helper owner.** The helper family moved to `device/helper` (`summrise-helper.exe`); the
  Electron host starts it under a parent pin and holds the `Local\SummriseShell` lease. The helper
  admits only the Electron desktop parent (`root\desktop\SummriseDesktop.exe`). `summrise-launch
  --start-shell` starts only the desktop app and does not start a helper. Old Rust tray/helper
  processes are excluded by the lease and cleaned up.
- **Installer and autostart are Electron-owned.** The durable
  `HKLM\Software\Microsoft\Windows\CurrentVersion\Run\SummriseShell` value and both common shortcuts
  target `<install>\desktop\SummriseDesktop.exe` with zero arguments; `SummriseShellStart` is a
  one-shot task deleted on every path; the old `SummriseDesktop` task/Run value is removed at
  install (a failed delete aborts as a refusal to install a second owner); `SummriseAgent` remains
  a manual legacy task. Install and uninstall both defensively delete a stale `summrise-shell.exe`
  from an older release. Uninstall stops the desktop host/helper and removes `desktop\`, the flat
  binaries, the Run values and the installer tasks, keeping the data directory on a silent
  uninstall.
- **Hub-origin main window with local loopback fallback** (unchanged from P1). The main window opens
  the configured hub origin when `<hub>/health` answers, falls back to this machine's local entry
  (`http://127.0.0.1:<port>/`), and shows the local offline page when both are down. Origin
  precedence: `--hub-origin` argv > `SUMMRISE_HUB_ORIGIN` env > local `GET /session` `hub_origin` >
  `<install>\etc\hub-origin.txt` > `https://console.saisi.online/`.
- **The fallback row and fallback shell are gone.** The tray has no fallback row; the data-folder
  row is **Open desktop data folder**. An old shortcut passing `--fallback` is ignored: the flag is
  not an intent and no shell is spawned. The tray's diagnostics/About rows remain, naming the hub
  origin, local entry and desktop data folder (no credentials).
- **Diagnostics via Electron.** `SummriseDesktop.exe --self-check` prints one JSON document on
  stdout (`helper-payload` and `session` included; `shell-payload` removed). `SummriseDesktop.exe
  --check-window` remains the installer smoke (session 0 refused by name with exit 2; an
  interactive session builds the local-entry window and logs `window and view built`). The Electron
  host writes no `shell.log`; window state is `%LOCALAPPDATA%\Summrise\desktop-window.json` and the
  helper's note log is `%LOCALAPPDATA%\Summrise\shell.log`.
- **Interim release asset set: 4 roles / 14 assets.** The shell role retired; the roles are
  `launch`, `device`, `console`, `setup` plus the six fixed documents. The **console role/assets
  remain in this interim set** (Lead ruling: console removal is C5e, not P2); `verify-release.py`
  defaults to 14 assets and `--forbid-retired-roles` rejects `summrise-shell*`. The Electron payload
  and helper travel inside `SummriseSetup`.
- **Policy crates stay.** `device/summrise-shell-policy` and `device/summrise-url-policy` remain
  workspace members; the Electron tree ships their committed wasm/glue and pins the loaded surface;
  the Rust tests are the exercised record. No policy wasm was rebuilt.
- **Version injection and face proof** (unchanged from P1). `SummriseDesktop.exe` gets `$VERSION`
  from electron-builder `extraMetadata` (packaged asar `package.json`; `app.getVersion()`), and
  `FileVersion`/`ProductVersion` `$VERSION.0` plus the brand icon from `pe-face`; the PE is signed
  only after the face. The committed `package.json` stays the `0.2.0` placeholder.

## Upgrade from 2.0.50 / the P1 canary

Run the new Setup over the existing install (`/S /D=<install>` for silent). The setup stops
`SummriseDesktop.exe`, `summrise-helper.exe` and any stale `summrise-shell.exe`, removes the legacy
`SummriseDesktop` task/Run value, replaces `desktop\` as a whole, deletes a stale flat
`summrise-shell.exe` and refreshes the Run value and both shortcuts. The one-shot
`SummriseShellStart` task opens the surface and is deleted on every path. Existing
`%LOCALAPPDATA%\Summrise\desktop-window.json` (P1) is reused; the old Rust `window.json` is not
migrated and no longer exists in a new layout. An operator may write `<install>\etc\hub-origin.txt`
before first launch or let the local `/session` answer supply the hub origin; otherwise the product
default applies.

## Rollback

Rollback target is the previous signed 2.0.x release, whose installer and assets must stay on the
mirror. **Before** promoting the P2 canary pointer: stop the hub, restore the previous
console/state, and reinstall the previous signed Setup. **After** promotion: fix forward or
manually reinstall the previous signed release per `final-deploy` §6 phase 7/§8.2. Stop
`SummriseDesktop.exe` and `summrise-helper.exe` before running an older Setup that does not know
the Electron payload (or uninstall P2 first), so no second desktop owner remains. Data is preserved;
the previous release's installer still writes its own Rust tray if rolled back.

## C5e handoff

Console removal is **not** part of P2. The console role/assets and the console deploy tooling
remain, and these P2 touch points must move together in C5e: `device/installer/summrise.nsi` console
asset/auto-enrol/finish-page/uninstall; `.github/workflows/installer.yml` console build/sign/stage
loops and the 14-asset count assertion; `scripts/publish-canary.bash` console fields;
`scripts/stage-release-bundle.py` + `device/release` role/asset lists and fixtures/generators;
`scripts/finalize-release.py` names; `scripts/verify-release.py` default count and retired-role list
(add `summrise-console*`); the role-contract test; docs counts. `device/console/**`,
`device/console-page/**`, `scripts/console-deploy.sh`, `scripts/deploy/*` and nginx console handling
belong to the same change, along with `/api/host`'s `shell` fact
(`device/device/src/host/facts.rs`) and the stale `summrise-shell` prose in
`device/device/src/helper.rs`.

## Known limits

- Real Windows acceptance (`electron-windows-acceptance.md` §C: fresh install, upgrade from P1
  canary and 2.0.50, autostart, tray rows, helper lease/parent, `--self-check`, uninstall, rollback)
  is pending; no public release may rely on Linux-only evidence. Windows CI `installer` and
  `device-windows` jobs are pending at draft time.
- Pre-M4/M4 console state retained (Lead ruling): the console role and its 14-asset-set entries
  remain until C5e. The candidate-mode 8-role / 22-asset release tooling and final-deploy allowlists
  are release-lane work; `scripts/deploy/candidate-check.py` still forbids `summrise-shell*` and
  `summrise-console*`.
- G4/D10: the committed policy wasm was not rebuilt in P2; a future policy Rust change must rebuild
  the wasm and commit it with the pins (no freshness gate was added).
- `scripts/test-helper-producers.mjs` remains the pre-P1 five-PE producer harness (its list was
  updated; it is not in CI) and did not run as a P2 gate.
- `%LOCALAPPDATA%\Summrise\shell.log` remains the helper's note log (`device/helper/src/logging.rs`
  unchanged); the Electron host writes no log file of its own.

## Verification summary (fill at cut)

- Local P2 gates and ENVIRONMENT: see [RELEASE.md](RELEASE.md) P2 section and
  `/mnt/build/lanes24/electron-p2-exec.md`.
- Real Windows evidence: `________` (machine, session, operator, HEAD, version, SHA-256, per-item
  pass/fail).
