# Releasing, and proving it landed

Three version streams ship from this repository and none of them is deployed by the same act:

| stream | what it is | how it reaches a machine |
|---|---|---|
| **device runtime** | `summrise-launch` + `summrise-device`, the Windows service (and the Linux hub role) | the installer, or the device's own update check against the mirror |
| **page** | React 19, built into one HTML file and embedded in the signed runtime binary (device local page + hub entry page; the separate console role retired in C5e) | inside the device binary — no separate deploy, no Node at runtime |

The device runtime and the embedded page share a version number because they are released together in
the same signed artifacts; C5e retired the separate `summrise-console` service, so there is no console
deploy stream any more. Deploying the hub (M6) is a separate operator step; a device release does not
touch it.

Three library crates ship inside those binaries rather than as artifacts of their own: `summrise-bus` (the
journal and its sequence), `summrise-plugin-host` (the supervised plugin host) and `summrise-console-page` (the
page role). The workspace's unit-test and clippy jobs name every crate, and the installer builds the three exes
— `summrise-launch`, `summrise-device`, `summrise-helper` — with an existence check before
`makensis` runs. It also builds and packages the Electron desktop payload (`SummriseDesktop.exe` +
`resources\app.asar`, owned by `device/desktop-electron`), which is the Run/shortcut target and the only
desktop shell; no Rust tray binary ships (P2 retired the old role; the installer and uninstaller still delete
a stale `summrise-shell.exe` from an older release). `verify-release.sh` and `scripts/verify-release.py` keep
those facts straight (see "Proving it landed"). The current 2.1.0 release asset set is **8 roles /
22 assets** (`launch`, `device`, `helper`, `desktop`, `hub`, `broker`, `relay`, `setup` plus the six
fixed documents; see "R1 — final release shape" below). C5e was the interim 3-role / 12-asset set and
the 4-role / 14-asset P2 set is pre-C5e history.

> **2026-12-12 前瞻注记（L3047）**：下一版 release 记录的 known limits 若沿用 2.0.46 节句式，须写明：`runs_exit` 的 `:863` refusal-marker flake 已在 main 修复（`05442aba`），不再适用 rerun-once 条款；`finalize_check_cli` 的 stdin EPIPE flake 已修复（`4f155a4b`）。以当版 release notes 的 known limits 为准。（2.0.46 节原文为发布时记录，不回写。）

## R1 — final release shape (2.1.0): 8 roles / 22 assets (branch `feat/r1-console-free-release`)

> **Status: release tooling implemented and locally verified; the 2.1.0 tag, installer workflow,
> real Windows acceptance, finalize lane and pointer are pending.** This section records the release
> shape; the published-release record is written at S10. Evidence: `/mnt/build/lanes24/r1-impl.md`;
> rehearsal log `/mnt/build/lanes24/r1-rehearse.log`; draft notes:
> [2.1.0 canary release notes](release-notes-2026-12-17-2.1.0-canary.md).

**The 2.1.0 asset set is 8 roles / 22 assets.** Every role has an artifact and a `.sidecar.json`
(16 role leaves); the six fixed leaves are `release-<v>-<ch>.json` + sidecar, `inventory.json` +
sidecar, `SHA256SUMS` and `READY`.

| role | 2.1.0 asset | built by |
|---|---|---|
| `launch` | `summrise-launch-<v>-<ch>.exe` | `windows-installer` (cargo-xwin) |
| `device` | `summrise-device-<v>-<ch>.exe` | `windows-installer` (cargo-xwin) |
| `helper` | `summrise-helper-<v>-<ch>.exe` | `windows-installer` (cargo-xwin) |
| `desktop` | `SummriseDesktop-<v>-<ch>.zip` (`SummriseDesktop.exe` + `resources/app.asar`) | `windows-installer` (Electron) |
| `hub` | `summrise-hub-<v>-<ch>-linux-x86_64` | `linux-artifacts` (native) |
| `broker` | `summrise-broker-<v>-<ch>-linux-x86_64` | `linux-artifacts` (native) |
| `relay` | `summrise-relay-<v>-<ch>-linux-x86_64` | `linux-artifacts` (native) |
| `setup` | `SummriseSetup-<v>-<ch>.exe` | `windows-installer` (NSIS) |

The Linux assets are extensionless and none is a Windows executable; `SummriseSetup` still bundles
the desktop payload and the helper, so one install brings both even though each also ships as its
own asset. There is no `summrise-shell-*` and no `summrise-console-*` asset or role.

**What R1 changes in the release lane.**

- **Helper revision-9** (`49479614e46da554677f73f03d9789f7c98d4a7351f8bb4b51114a38a9df5486`,
  19,615 bytes, 2026-12-17): eight roles, desktop zip and Linux names, sidecars for every role,
  two signing seeds (Windows/desktop/setup with the launcher seed; hub/broker/relay with the release
  seed), 22 assets / 18 staged files / 20 `SHA256SUMS` rows. The only mirror scheme loosened is
  loopback HTTP for the rehearsal fixture (`localhost`, `127.*`, `::1`); any other non-HTTPS mirror
  is still refused with the same message. The trusted CLI stays copy-2
  (`699b0763…`, 1,229,752 bytes); it accepts the 8-role names for sidecar/verify-artifact.
  The pinned path is
  `/home/zss/summrise-product/.superpowers/sdd/continuation-cad0a3a9/full-product-ui-refactor/a3-redesign/continuation-e7a56696/release-bundle-prep/revision-9/helper/stage-release-bundle.py`
  (mode 555, immutable); a clean clone restores the byte-identical repo copy
  `scripts/stage-release-bundle.py` there and verifies the sha256 before finalize. A host backup
  lives at `/mnt/build/r1-revision-9-helper/stage-release-bundle.py` (same bytes, 555).
- **Release-source pins are six files**: `src/verify.rs`, `src/lib.rs`, `src/document.rs`,
  `src/bin/summrise-release/main.rs`, `src/bin/summrise-release/commands.rs`, `tests/cli.rs` (plus
  `Cargo.lock`). The entry split into `main.rs`/`commands.rs` on 2026-12-15; R1's end-to-end
  rehearsal caught that the old five-file pin still named the deleted `summrise-release.rs`, so both
  halves are now pinned and the corpora were regenerated.
- **CI** (`.github/workflows/installer.yml`): a new `linux-artifacts` job runs
  `scripts/test-release-role-contract.py` and builds the three native Linux assets on
  `ubuntu-latest` (Rust 1.98.1), uploading `summrise-linux-<v>-<ch>`; `windows-installer` needs it,
  downloads that artifact with `gh run download`, builds launch/device/helper (xwin), Electron and
  NSIS, archives the desktop payload as a zip, and stages all eight roles in ROLES order. The draft
  count assertion is 22. No signing secrets are used in `linux-artifacts`.
- **Publishing** (`scripts/publish-canary.bash`) builds/signs everything, verifies the page, serves
  the hub origin for the origin check, stages 22 assets and mirrors them on request; it never writes
  a pointer or a tag. `scripts/rehearse-release.sh` proves the same path on loopback with real
  Linux binaries and a clearly-labelled fake desktop/helper payload, then runs `verify-release.sh
  --hub`, `verify-release.py --manifest --forbid-retired-roles --hub-url`, `candidate-check` at
  8/22 and the D3 6/18 fallback, `mirror-pointer` at 8/22 and 6/18 (with a 2.0.50 rollback
  directory), and an offline `build-finalize-config` + `validate_config` proof from a
  production-origin copy of the staged 22 (only the inventory mirror is rewritten and re-signed).
- **Deploy handoff**: D3 accepts 8 roles / 22 assets and the 6-role / 18-asset fallback
  (`launch,device,setup,hub,broker,relay`); D16 accepts 7 roles / 20 assets with `desktop`
  omitted (hub/broker/relay/helper retained; it is a separate, unselected option).
  `candidate-check.py` and `mirror-pointer.py` already take `--roles` /
  `--expect-assets`; the rehearsal records pointer checks as SKIP rather than pretending to run
  them. `--login-link` and `--set-workspace-mesh` are device/hub one-shot commands carried by the
  Linux hub asset (and hub ceremony tooling), not helper flags; their help text is unchanged.
- **Finalizer**: pins the revision-9 helper and copy-2 CLI, recognizes 22 assets, and validates the
  regenerated finalize-check corpus (108 cases). `verify-release.py` defaults to 22 assets and
  `verify-release.sh --device` resolves the 2.1.0 `release-<v>-<ch>.json` document (legacy
  `release-<v>.json` remains the fallback).

**Not run / limits.** No 2.1.0 tag, GitHub workflow, draft, finalize phase, pointer CAS, real
Windows install, or M6 hub deploy was run by R1. The full local matrix and its SKIPs are in
`/mnt/build/lanes24/r1-impl.md`. Rollback remains the previous signed 2.0.x release; the rehearsal
keeps a 16-leaf 2.0.50 directory next to the 22-asset candidate for the mirror-pointer check.

## P2 — the Electron-only desktop surface (branch `feat/electron-p2`; canary pending)

> **Status: implemented and locally gated; real Windows acceptance and the P2 canary are pending.**
> This section is the P2 handoff record, not a published-release record. The branch is
> `feat/electron-p2` rebased onto `main` `73defa9f` (P1 landed plus M5 P6). Evidence:
> `/mnt/build/lanes24/electron-p2-exec.md`; logs `/mnt/build/lanes24/electron-p2-logs/`. Draft
> release notes: [P2 canary release notes draft](release-notes-p2-electron.md). The P1 section
> below remains the P1 handoff record; this section supersedes its fallback, shell-payload and
> asset notes.

**One desktop shell, one helper owner.**

- `device/shell` is gone. The helper family moved to `device/helper` (`summrise-helper.exe`,
  Electron-only: it finds `root\desktop\SummriseDesktop.exe` before registering, then takes the
  `Local\SummriseShell` lease so a stale old tray is excluded). The launcher `--start-shell` starts
  only `desktop\SummriseDesktop.exe`; it starts no helper.
- `SummriseShellStart` opens the surface once after install and is deleted on every path; the
  durable `HKLM\Software\Microsoft\Windows\CurrentVersion\Run\SummriseShell` value and both
  common shortcuts target `<install>\desktop\SummriseDesktop.exe` with **zero arguments**; the
  old `SummriseDesktop` task/Run value is removed at install (a failed delete aborts as a refusal
  to install a second owner); `SummriseAgent` stays a manual legacy task. Uninstall stops
  `SummriseDesktop.exe` and `summrise-helper.exe`, removes `desktop\`, the flat binaries (including
  a stale `summrise-shell.exe`), the Run values and the installer tasks, and keeps the data
  directory on a silent uninstall.
- Install and uninstall both defensively delete a stale flat `summrise-shell.exe`; no release
  ships one.

**Installer, WebView2 and smoke.**

- `summrise.nsi` no longer copies, registers or guards a Rust shell. WebView2 is informational
  only (no bundled bootstrapper, no requirement; the host ships Chromium). The installer's smoke
  is Electron-only: `SummriseDesktop.exe --check-window` (session 0 refuses by name with exit 2; an
  interactive session builds the local-entry window and logs `window and view built`).
- `--self-check` items include `install-root`, `app-payload`, `executable`, `hub-origin`,
  `local-entry`, `entry-target`, the hub tripwire items (required only when a hub origin is
  configured), `helper-payload` and `session`. `shell-payload` is gone; `--fallback` is ignored
  (the Electron host never spawns a Rust shell; it focuses the main window or applies
  `--browser`/`--harness`).
- The tray has no fallback row; the data-folder row is **Open desktop data folder**
  (`%LOCALAPPDATA%\Summrise`, which holds `desktop-window.json` and the helper's note log
  `shell.log`). The Electron host writes no `shell.log` of its own; diagnostics are
  `SummriseDesktop.exe --self-check` on stdout plus the tray's **Copy shell diagnostics** and
  **About Summrise** rows (no credentials). `--check-window` remains local-entry only.

**Release roles and assets (interim P2 set; historical — C5e superseded it with 3 roles / 12 assets,
and R1 superseded both with the final 8 roles / 22 assets; see the R1 section above).**

- The shell role retired: `scripts/stage-release-bundle.py`, `scripts/finalize-release.py`,
  `scripts/verify-release.py` (`DEFAULT_EXPECTED_COUNT=14`), the Rust release-bundle
  model/consts/stage CLI/asset names, the finalize-check and release-bundle fixtures, and the role
  contract cover **`launch`, `device`, `console`, `setup`** (14 assets; the six fixed documents are
  unchanged). `builtin-2042` still expects its historical 16-asset set.
- The **console role/assets remained** in the P2 interim set (Lead ruling: keep the pre-M4/M4 state;
  console removal was not part of P2). C5e removed the console role and assets and R1 completed the
  final 8-role / 22-asset set; the handoff notes below are kept as the P2 record. `scripts/deploy/*` and nginx retain their shell forbidden/legacy rollback allowlists
  (final-deploy lane).
- Policy crates `device/summrise-shell-policy` and `device/summrise-url-policy` remain workspace
  members. The Electron tree ships the committed wasm/glue built from these crates and its Node
  pin tests check the loaded surface; the Rust tests are the exercised record of the decisions.
  There is no in-tree build/freshness gate (D10 accepted): a policy Rust change must rebuild the
  wasm and commit it with the updated pins (recover the old build script from `3502c9a4` if
  needed).
- Version injection is unchanged: electron-builder `extraMetadata` injects `$VERSION` into the
  packaged asar `package.json`, and `pe-face.mjs` writes PE `FileVersion`/`ProductVersion`
  `$VERSION.0` and the brand icon; the PE is signed only after the face. The installer default
  port remains unchanged; Electron resolves the device port from `device.port`.

**Rollback.** Target the previous signed 2.0.x release (the last published signed release plus its
installer and assets, kept on the mirror). Before pointer promotion: stop the hub, restore the
previous console/state, and reinstall the previous signed Setup. After promotion: fix forward or
manually reinstall the previous signed release per `final-deploy` §6 phase 7/§8.2. Stop
`SummriseDesktop.exe`/`summrise-helper.exe` before running an older Setup that does not know the
Electron payload (or uninstall P2 first), so no second desktop owner remains. Data is preserved.

**C5e handoff (console/asset removal; exact P2 touch points — completed in C5e, branch
`feat/c5e-console-retire`; kept as the P2 record).**

- `device/installer/summrise.nsi`: flat `summrise-console.exe` copy/guards, console asset
  (`/CONSOLE=`/`/CODE=`) auto-enrol and finish-page console copy/text, uninstall delete, console
  service handling; the test `the_finish_page_names_both_console_and_local_enrollment_next_steps`.
- `.github/workflows/installer.yml`: `-p summrise-console` runtime build and existence/sign loops,
  console build-web check, release-stage `--console`, console assertions, and the asset-count
  assertion (`test "$names" = 14` → the post-C5e count).
- `scripts/publish-canary.bash`: console build/sign and release-document console fields;
  `scripts/stage-release-bundle.py` `ROLES`, `device/release/src/release_bundle/{consts,model}.rs`,
  `device/release/src/bin/summrise-stage/release_bundle.rs`,
  `device/release/src/finalize_validate/assets.rs`, `scripts/finalize-release.py` role names,
  `scripts/verify-release.py` default count and `--forbid-retired-roles` list (add
  `summrise-console*`); the release-bundle and finalize-check fixtures/generators and the
  role-contract test (`EXPECTED_ROLES`, `COUNT`, `RETIRED`); docs (`RELEASE.md`,
  `RELEASE-FINALIZE.md`) counts and role lists.
- `device/console/**` (deleted in C5e), `device/console-page/**` (kept as the page role),
  `scripts/console-deploy.sh` (deleted in C5e), `scripts/deploy/*` (handoff, untouched) and nginx
  console handling (M6 operator work); `/api/host`'s `shell` fact (`device/device/src/host/facts.rs`)
  reports `shell.present: false` after P2 and belongs to the device/console cleanup follow-up, as
  does the stale `summrise-shell` prose in `device/device/src/helper.rs`.
- `scripts/deploy/candidate-check.py` still forbids `summrise-shell*` and `summrise-console*`
  assets; after C5e the console entry belongs in the final-deploy allowlist cleanup.

**Known limits / not run in P2 local gates.** Real Windows acceptance
(`electron-windows-acceptance.md` §C: fresh/upgrade/uninstall/autostart/tray/helper lease/rollback)
was not run; it needs real Windows machines/operators and is the final-deploy phase-8 precondition.
The installer CI job and `device-windows` job have not run on this branch; the NSIS fixture compile
here is compile-only on Linux. `scripts/test-helper-producers.mjs` remains the pre-P1 five-PE
harness (only its producer list was updated; not in CI). The helper `shell.log` remains the helper's
note log (logging.rs unchanged), and `%LOCALAPPDATA%\Summrise` also holds `desktop-window.json`.

## P1 — the Electron desktop surface (historical handoff record; branch `feat/electron-p1`)

> **Status: implemented and locally gated; real Windows acceptance and the P1 canary are pending.**
> This section is the P1 handoff record, not a published-release record. The branch is
> `feat/electron-p1` rebased onto current main (`a5ec546b`, which already carries P0, M5/M5-P6, P3
> completion and the deploy/R0 release tooling): commits `1639506f` (G3 helper owner), `fbc5466a`
> (G7 hub/local entry), `5e3c6f16` (G1/G10 installer, launcher, CI, publish), plus this docs commit. M4/C5d/C5e (console/asset removal) had not landed at that base; C5e has
> since retired the console role and `scripts/console-deploy.sh`. P1's Electron switch is additive. Evidence:
> `/mnt/build/lanes24/electron-p1-exec.md`; logs `/mnt/build/lanes24/electron-p1-logs/`. Draft
> release notes: [P1 canary release notes draft](release-notes-p1-electron-canary.md).

**Owner and autostart.**

- The durable autostart is `HKLM\Software\Microsoft\Windows\CurrentVersion\Run\SummriseShell` =
  `"<install>\desktop\SummriseDesktop.exe"` with **zero arguments** (the window shows at launch;
  `SUMMRISE_START_VISIBLE=0` is the per-user tray-first switch). Both common shortcuts target the
  same executable, zero arguments, working directory `<install>\desktop`.
- `SummriseShellStart` is a one-shot task created/run by the setup and deleted on every path; it
  must not survive a failed run or a reboot. Uninstall deletes it too.
- The old `SummriseDesktop` login task and Run value are removed at install; a failed task delete
  aborts with `refusing to install a second owner` (no warning-only downgrade). `SummriseAgent`
  remains a manual legacy task; this installer neither installs nor removes it.
- The Electron host owns `summrise-helper.exe`: it starts it under a parent pin and holds the
  `Local\SummriseShell` lease. `summrise-launch --start-shell` starts `SummriseDesktop.exe` and does
  **not** start the helper. The P1 Rust fallback still ships; `--start-shell` starts its helper only
  when the fallback is the surface.
- Install replaces `desktop\` as a whole after stopping `SummriseDesktop.exe` and
  `summrise-helper.exe` and proving both images released; it grants `BUILTIN\Users` RX on the tree
  before writing Run/shortcuts, and refuses an incomplete payload (desktop exe or `app.asar`
  missing). Uninstall stops both, removes `desktop\`, the flat runtime binaries, the Run values, the
  installer tasks (`SummriseRepair`, `SummriseShellStart`, `SummriseShellOnReconnect`,
  `SummriseDesktop`) and the relay task; silent uninstall keeps the data directory.

**Diagnostics and repair.** Use `SummriseDesktop.exe --self-check` on stdout: one JSON document
(`ok`, `check`, `schema`, `exit_code`, `failed`, `checks`), no window needed and usable in session
0; items include `install-root`, `app-payload`, `executable`, `hub-origin`, `local-entry`,
`entry-target`, the hub tripwire items (required only when a hub origin is configured),
`helper-payload`, `shell-payload`, `session`. `SummriseDesktop.exe --check-window` is the window
smoke: session 0 refuses with exit 2 and a named session line; an interactive session builds a
visible window on the local entry and logs `window and view built`. **The Electron host writes no
`shell.log`** — `%LOCALAPPDATA%\Summrise\shell.log` belongs to the Rust fallback; the Electron window
state is `%LOCALAPPDATA%\Summrise\desktop-window.json` (not the fallback's `window.json`).

**P1 fallback and WebView2.** `summrise-shell.exe` remains a window-only `--panel` fallback in P1
and is removed in P2. The setup no longer fetches or bundles `MicrosoftEdgeWebview2Setup.exe`;
WebView2 is not required by the Electron surface (it ships Chromium), and `--panel` on a machine
without WebView2 degrades to naming the absence. The setup logs the machine's WebView2 state; the
installer CI treats it as informational.

**Version.** The release version is no longer `0.2.0`. The committed
`device/desktop-electron/package.json` stays the `0.2.0` placeholder; CI and
`publish-canary.bash` inject `$VERSION` through electron-builder `extraMetadata` into the packaged
asar `package.json` (`app.getVersion()`), then `pe-face.mjs` writes PE `FileVersion`/`ProductVersion`
`$VERSION.0` and the brand icon. `probe-pe-face.mjs` and
`scripts/check-windows-versioninfo.py --expect "$VERSION.0"` prove the face; the asar check proves
`package.json` version `$VERSION`, required `src/*.js`, and that the `INTEGRITY(ELECTRONASAR)` hash
equals the shipped asar header. Signing runs **after** pe-face only; never sign an unfaced
`SummriseDesktop.exe`. The installer default `PORT` remains `18080` in P1 (unchanged;
final-deploy/canary pass `--port`; Electron resolves the actual device port from `device.port`).

**Canary and rollback.** P1 is an internal canary only: no public release, no public dual-shell
release, no release-asset role change (the 8-role/22-asset candidate shape remained release-lane
R0/M6 at that cut; R1 has since implemented it; the pre-M4 console asset stayed in the P1/P2
interim list). The P1 canary is not accepted until
`electron-windows-acceptance.md` §B passes on a real Windows machine with evidence paths, HEAD,
version, SHA-256, machine, session and operator. Before pointer promotion: stop the hub, restore
nginx to the 2.0.50 console/state and reinstall the signed 2.0.50 Setup; after pointer promotion:
fix forward or manually reinstall 2.0.50 (per `final-deploy` §6 phase 7/§8.2). Internal R0/R1 drills
and the previous signed 2.0.50 rollback rehearsal are still to be run and recorded in the P1
acceptance evidence before the canary is called accepted.

**C5d/C5e handoff (pre-M4 base; completed in C5e — kept as the P1 record).** Console handling and
`scripts/console-deploy.sh` remained in the tree at that base because M4 had not landed; C5e removed
them. The P1-touched console
items while preserving the P1 desktop/helper/WebView2/Run assertions:

- `device/installer/summrise.nsi`: flat `summrise-console.exe` copy/guards, console asset
  (`/CONSOLE=`/`/CODE=`) auto-enrol and finish-page console copy/text, uninstall delete, console
  service handling; the test `the_finish_page_names_both_console_and_local_enrollment_next_steps`.
- `.github/workflows/installer.yml`: `-p summrise-console` runtime build and existence/sign loops,
  console build-web check, release-stage `--console`, and any console assertions.
- `scripts/publish-canary.bash`: console build/sign and release-document console fields;
  `scripts/stage-release-bundle.py`/`finalize-release.py` role/asset lists (P1 adds no role or
  asset; candidate mode/role-contract/8-role/22-asset changes are owned by main's release lane
  R0/M6, not by P1).
- `device/launch`/`device/installer` console flags/assets and the console deploy scripts are
  untouched by P1 and belong to the M4/C5d/C5e change.

**Known limits / not run in P1 local gates.**

- Real Windows acceptance (`electron-windows-acceptance.md` §B) is **not run** — it needs a real
  Windows session/operator and is a P2/canary precondition.
- `installer.yml` was edited and YAML-validated, `summrise.nsi` was compiled locally with fake
  payloads (and its three negative compiles fail as designed), and `dist --win dir` + `pe-face` +
  `probe-pe-face` + `check-windows-versioninfo` were executed locally against the cached Electron
  45.6.1 payload; the Windows CI installer job itself has **not** run.
- The Windows `helper_lifecycle` fixture was cross-compiled (`cargo xwin rustc --cfg test`) but not
  executed; macOS/live Windows are unrun here.
- G4: the committed policy wasm was not rebuilt (no `build.sh` revival); it still defaults to the
  legacy port/env and the host overrides via `setAgentPort`; recorded as a carry-forward.
- `scripts/test-helper-producers.mjs` is a local pre-P1 five-PE producer harness (not in CI); P1's
  producers now build/sign/package the Electron payload too, so that harness needs a
  release-lane/P2 update. It was not run as a P1 gate.
- Windows CI timeout was raised from 45 to 60 minutes conservatively; the real duration is
  unmeasured until the first P1 run.

## Release 2.0.50 (2026-12-14) — PUBLISHED (canary / pre-release); console deployed 2026-12-15

The artifact publish succeeded: the canary pointer advanced from 2.0.49 and all **16** assets are
live at `https://console.saisi.online/installers/releases/v2.0.50/canary/`, live-read again after
the console deploy (S6 verifier re-run below). Frozen source `70433cacf5f314deb178d9b3cbae383d2da1a9a9`,
annotated `v2.0.50` tag object `62bb18754ebf26eedefff36efd9a48a6edbe28f0` (peeled = source), public
pointer `c6be610981c1f51177e01b2741299c21cd6420d2fcfb702bf61e73c257e7e630` / `605` B (previous
`9d475bf543651b8417b9e59c15797452653bbb8f22739736375ef3663ddb7f27`, the 2.0.49 pointer), channel
`canary`, pointer `sha256` field `8c0343294a42aa2de4d3993084a6f292ac54b7622dcfda25ac302dcfe391e11f`
(the device exe). S4 receipts are in `E/evidence-2.0.50/release-final-59br80sg/`.

**Finalize receipt gap (recorded as fact, not repaired).** The finalizer stopped at the
pointer-public proof — the last step before writing its terminal receipt — and its only terminal
record is `failure.json` (`STOPPED`, "native proof requires direct 200 without Location";
`pointer_unchanged: null` because the promote had already happened). There is **no**
`result.json` and none was reconstructed or forged: that file is the finalizer's own terminal
declaration, the CAS `expected_previous` no longer matches the live pointer so a re-promote is
refused, and the runbook forbids hand-editing the pointer. Root cause, established by the
postmortem: the mirror adapter's `_promote_locked` wrote the pointer through `tempfile.mkstemp`
(0600) + `os.replace` with no `chmod`, so nginx (`www-data`) read 403 and the proof reported a
transport failure. The pointer file was chmodded 0644 afterwards and the adapter fixed and
re-pinned at `dc53ba88` (on `main` after the tag; not in the tagged source). Independent
verifier evidence for the live pointer (200, 0 redirects, 605 B, sha256 above, byte-identical to
`/var/lib/summrise/channels/release-canary.json`) plus the post-deploy console proofs are in
`E/evidence-2.0.50/release-final-59br80sg-posthoc/` (`README.md` states the provenance honestly:
reconstructed/verifier-written, not finalizer output). Publish verdict split, plainly: **release
live, S4 receipt unclosed.**

**Console deployment (2026-12-15, DESKTOP-9VH92BJ).** Staged from a clean isolated worktree at
`dc53ba88` (main had advanced past it mid-lane; the staged tree is the 2.0.50 source plus the
adapter re-pin, not current main): console exe 15,832,064 B, sha256
`bf55e3a46b720dd9623aa854e5acf8e658a560d6e5b4af2a7575d69638775303`, page lockstep against the
embedded bytes verified at staging, Setup digest taken from the channel `SHA256SUMS`. The deploy
cmd swapped the binary (`.bak-2.0.49` kept beside the live exe; host re-hash matches), and its
page step **failed and self-rolled-back the page directory**: 2.0.50 serves a configured page
directory only behind a signed `page-subkey.json` + `page-manifest.json` chain (C2/B5, absent in
2.0.49), the staged page zip carries only `index.html` + `icon.png`, and no signing producer
exists at this baseline — every page request answered 500 (`os error 2`). Per the (now retired)
console deploy runbook ("Disable the override") the `SUMMRISE_CONSOLE_PAGE_DIR` line was removed from `run-console.cmd`
(backup `run-console.cmd.bak-rel2050-20261215` on the host) and the task restarted; the console now
serves the embedded page, byte-identical to the staged page by the lockstep manifest. The deploy
cmd was not re-run and the binary was not rolled back. `stage-installer-2.0.50.cmd` copied the
verified Setup (host copy sha256 `9d07f6f2…`) and exited 4 on its direct-origin endpoint check
only (`http://100.74.250.98:7736/installer` answers `unauthorized` without the trusted proxy);
the public endpoint below is the verified one. Old setups remain in `<data>\installer\` as the
newest-mtime fallback.

Verification (2026-12-15T02:00Z, Linux side): direct `GET /health` → `version":"2.0.50"`;
public `GET /` → 200, `<meta name="console-version" content="2.0.50" />`; public
`GET /installer` → `SummriseSetup-2.0.50-canary.exe`, version `2.0.50`. S6 verifier re-run in its
original form (`verify-release.py` + `verify-manifest-2.0.50.json` + `--pointer-previous`):
**41 PASS / 0 FAIL** (exit 0). The two console FAILs of the pre-deploy run (health version and page
meta, both 2.0.49) pass; the other 39 checks are unchanged. Two intermediate re-runs failed only
writing temp downloads (curl 23, full `/tmp` tmpfs) and are not asset failures.

| item | value |
|---|---|
| source / tag | `70433cacf5f314deb178d9b3cbae383d2da1a9a9`; annotated `v2.0.50` tag object `62bb18754ebf26eedefff36efd9a48a6edbe28f0` (peeled = source) |
| public pointer | `c6be610981c1f51177e01b2741299c21cd6420d2fcfb702bf61e73c257e7e630`, `605`, channel `canary`; `pointer_previous` = 2.0.49 raw sha `9d475bf543651b8417b9e59c15797452653bbb8f22739736375ef3663ddb7f27` |
| finalize receipt | **gap**: stopped at pointer-public proof, `failure.json` `STOPPED` in `E/evidence-2.0.50/release-final-59br80sg/`; no `result.json` exists or was forged; independent proof in `E/evidence-2.0.50/release-final-59br80sg-posthoc/` |
| console deployment | `2.0.50` on `DESKTOP-9VH92BJ` 2026-12-15 (exe `bf55e3a4…`, `.bak-2.0.49` retained); page-directory swap failed on the missing signed chain and was auto-rolled-back by its own script, override then disabled per the (now retired) console deploy runbook and the embedded (lockstep-identical) page served; installer staged `9d07f6f2…`, old setups kept |
| verdict | `41 PASS / 0 FAIL` / `PASS` (S6 verifier re-run 2026-12-15T02:00Z); `/health`, page meta and `/installer` all read `2.0.50` |
| known limits | page-directory serving is broken at this baseline for any version until a signing producer for `page-subkey.json`/`page-manifest.json` exists — the host runs on the embedded page (re-enable the override only with a signed directory); adapter pointer-permission fix (`dc53ba88`) is post-tag on main, not in the `v2.0.50` source; S4 terminal receipt unclosed (see above); device services are a separate lane and were not touched by this console deploy |

| asset (16) | bytes | sha256 |
|---|---:|---|
| `READY` | `65` | `56e01c088abf733e9755be253ff31a39f08f83a0c78836b000a322db54904571` |
| `SHA256SUMS` | `1405` | `ecd2b5fcd1c21c862585ee27f73c6e312c8fbba70cc0530889c859fefb0f0a5b` |
| `SummriseSetup-2.0.50-canary.exe` | `109185187` | `9d07f6f218d9ac91c685923557d1ea7294dbb2dd0b5c9cdf16cd4e60a5589cbd` |
| `SummriseSetup-2.0.50-canary.sidecar.json` | `276` | `2898d4920cdc54d59ea1de645f48898ce660438bee419092653f215ea668d757` |
| `inventory.json` | `3134` | `029c8040f6bc6f6c850e5a99c814156e7c3cac7ff1159d425af61da81f74ecbe` |
| `inventory.sidecar.json` | `276` | `8725231bc54810f246ef07a41e3f57874b1f60dc031b9acf813e2336de619b2f` |
| `release-2.0.50-canary.json` | `605` | `c6be610981c1f51177e01b2741299c21cd6420d2fcfb702bf61e73c257e7e630` |
| `release-2.0.50-canary.sidecar.json` | `276` | `ba39cac47016103f3fe67e1081a7954a2ee2bf8999116851e5f87f65d0bb1d0a` |
| `summrise-console-2.0.50-canary.exe` | `16553472` | `1a9d82076408781e7efbfa442c72926e2f9b8b0e05835f9758f8a8d7b28da740` |
| `summrise-console-2.0.50-canary.sidecar.json` | `276` | `97ce9329cbf8bc7bd53e8488f5d384e7c187385f0059f6536fd926e5471bafbb` |
| `summrise-device-2.0.50-canary.exe` | `33359360` | `8c0343294a42aa2de4d3993084a6f292ac54b7622dcfda25ac302dcfe391e11f` |
| `summrise-device-2.0.50-canary.sidecar.json` | `276` | `1bc4c215c428921dc5a9dc635baba6ee6db2d2cfcc389f6006c01d6ba140d57e` |
| `summrise-launch-2.0.50-canary.exe` | `1171968` | `5fe9476a709b808d6498b466cb5b778322c1897233cc16fdcfbc7e74fa2fcecc` |
| `summrise-launch-2.0.50-canary.sidecar.json` | `276` | `8bbfbe946d19c2980ed1aaa270da8d28ea67daac10cb2ea4e51b78df9f230b54` |
| `summrise-shell-2.0.50-canary.exe` | `1790976` | `4d83393efb035f122492a627b672445d119fc7a8f2e69863c4fae6392dc03df7` |
| `summrise-shell-2.0.50-canary.sidecar.json` | `276` | `6c7880a441011f0bb86b8d201cddab5bb9843cb68ec1866e4bf2f51c6a840311` |

## Release 2.0.49 (2026-12-08) — PUBLISHED (canary / pre-release)

The canary (pre-release) that carries the round-48 architecture wave (the console/device namespace, P2 node
view, P3 control plane and P4 resolve router), the security fixes merged since 2.0.47, and the dependency-audit
reductions: `cargo audit` on the device lockfile went **27 → 5 vulnerabilities** (27 → 14 with russh 0.65,
14 → 6 with zip 9.9.0, 6 → 5 with rusqlite 0.41), with no new advisory introduced at any step. It is the
**re-cut of 2.0.48**, which was blocked at GO because `main` advanced past its pushed tag, making the
finalizer's authority tuple stale; the S3 pointer phase never ran (no lock, pointer untouched). The v2.0.48 tag
and draft `473406270` are kept as superseded artifacts and were **never published**; the public pointer moved
from 2.0.47 straight to 2.0.49. Frozen source `3db1b358644a4fb5739f99f256ce88527c3bad31`, annotated `v2.0.49`
tag object `c429149eb6f2bff07f3ec64fafcfaacabc772462` (**not signed**), CI `48141414454`, installer
`48145169773`, draft/finalize `474259758` / `E/evidence-2.0.49/release-final-umw9t4xm/` and public pointer
`9d475bf543651b8417b9e59c15797452653bbb8f22739736375ef3663ddb7f27` / `605` are all produced by the release
lane and were live-read after publish. Every one of the **16** asset pins below is 2.0.49's own live-read pin;
no 2.0.47 pin is reused. The bilingual release notes are in the
[2.0.49 canary release notes](release-notes-2026-12-08-2.0.49-canary.md); scope and verification are in
`E/round18/release-2.0.49-record.md` (`E/` = `.superpowers/sdd/round36-release/`, local draft evidence, not
part of the published docs tree).

| item | value |
|---|---|
| source / tag | `3db1b358644a4fb5739f99f256ce88527c3bad31`; annotated `v2.0.49` tag object `c429149eb6f2bff07f3ec64fafcfaacabc772462` (peeled = source; **not signed**) |
| CI / installer | `48141414454` (final main `ci.yml`, attempt-1 5/5 incl. Windows lifecycle) / `48145169773` (installer.yml push, attempt 1 success 19:57:44Z) |
| draft / release | `474259758`, 16/16 assets; draft receipt `E/evidence-2.0.49/release-final-jefq2q1b/` (`DRAFT_VERIFIED`, `published:false`); finalize receipt `E/evidence-2.0.49/release-final-umw9t4xm/` (`PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`, `pointer_last:true`); published as pre-release 20:28:49Z |
| public pointer | `9d475bf543651b8417b9e59c15797452653bbb8f22739736375ef3663ddb7f27`, `605`, channel `canary`; `pointer_previous` = 2.0.47 raw 605 B sha `f8bf19708260c606b83d4af7a4b95398b78c3aa0cd2e0c219ab62ceb1f56293c`, never hand-edited |
| deployment / verdict | `console 9VH single swap 2.0.48→2.0.49 at 20:48:20Z (exe 07aadbca…c266f, page a5b4ac3b…47109, one planned restart, rollback not used); devices auto-applied 2.0.49 (84T 20:37:36Z pid 5748, 9VH 20:48:33Z pid 63128), current/previous 2.0.49/2.0.47 on both, rolledBack=[]`; `wire matrix §(a)–(f) NOT RUN`; `41 PASS / 0 FAIL` / `PASS` (S6 public verifier); `SOAK-GREEN 5 rounds / 71.08 min` (S8); CPH4KB2 `offline/unupgraded, fleet version 2.0.0, not part of this release` |
| known limits | `G0.5 local O1 gates, G7b wrapper self-test and G10 wire matrix not run; G11 notes page not verified; 5 cargo-audit advisories remain (rmcp ×2, url, cookie, curve25519-dalek); broker control plane TLS is opt-in (`--tls-identity`) and the pinned client is landed, but no public broker deployment is verified; O1 default off with the real-frame witness UNVERIFIED; P3/C1 features behind default-off gates; no natural 41 m gap witness; Windows runtime not exercised on the Linux host (A1 PowerShell mechanics UNVERIFIED); CPH4KB2 offline 2.0.0; /audit/source within 34–291 B of its 8 MiB cap during soak` |

| asset (16) | bytes | sha256 |
|---|---:|---|
| `READY` | `65` | `ede6e93916ae15172b0d336c328fa5fe6ba865c73e07ca98ad1113d273482b13` |
| `SHA256SUMS` | `1405` | `7a5a6ebbfb76510c97f6b601a6f4bb02147fbb2f222f128a213432700a9821bd` |
| `SummriseSetup-2.0.49-canary.exe` | `217570790` | `dcf07e4dd629ea28223b5da8194293d7f28c64ba339d4ea55448477ae26bd75a` |
| `SummriseSetup-2.0.49-canary.sidecar.json` | `276` | `1df92baddb021e4d5dc70f628e6de7e159ec9ee82b44a3531113f05ef8641c2b` |
| `inventory.json` | `3134` | `c8157bbf993643b3c2810bac6ad9d47514679e53eb5e60182695121d4a162457` |
| `inventory.sidecar.json` | `276` | `1d1642574419e9339c16614c896d1750bb7b0dd58cc5cf30ebd0601b3a838180` |
| `release-2.0.49-canary.json` | `605` | `9d475bf543651b8417b9e59c15797452653bbb8f22739736375ef3663ddb7f27` |
| `release-2.0.49-canary.sidecar.json` | `276` | `d14ded3d5b0668fe450192c0c62df92c39e191b12a9999bf0f35daed45c7102b` |
| `summrise-console-2.0.49-canary.exe` | `12454400` | `96c9b3420e121e9eb4d2ed13eb916e699094ffd41a6b39eada7c26a715ba99db` |
| `summrise-console-2.0.49-canary.sidecar.json` | `276` | `ea227f5c02d648d73b2a48d140ca9043d3adfe55ea0c45b7329f404d0b5cf6a2` |
| `summrise-device-2.0.49-canary.exe` | `27244032` | `ebd17ae32c73deeeccf8866db88b8eb1ac86a75d2898c206bccd45ef8fbf48bc` |
| `summrise-device-2.0.49-canary.sidecar.json` | `276` | `2e8031d1042fee93f21b3f25018f1e78441f0ac5c449727dca95c6692823c4a0` |
| `summrise-launch-2.0.49-canary.exe` | `1140736` | `65ab0f6fa294d8287fb771d7a41d00325798c211559b9bbf6344279dad8aac95` |
| `summrise-launch-2.0.49-canary.sidecar.json` | `276` | `48381f8636154803a45ce375c1d0eb92bbdc4885173da2352aa86b13d611b5c0` |
| `summrise-shell-2.0.49-canary.exe` | `1800192` | `3561e09fb84457e7684ddf17eb26e2c46caadebeb7c840b7f19b9028a059a791` |
| `summrise-shell-2.0.49-canary.sidecar.json` | `276` | `aeeac68f15e75faa6e65c4da852e6b88b2a3d506948d663e0fe4376a39e0c242` |

## Release 2.0.47 (2026-12-06) — PUBLISHED (canary / pre-release)

The canary (pre-release) that collects the CI and release-tooling fixes merged since 2.0.46: the
`verify-release.sh` pointer-filename P2 (PR #123), the browser-gate fixes (#121/#122) and the `runs_exit`
shutdown/SIGTERM fix (#120). The C6 recovery-gap disclosure carries over unchanged from 2.0.46 (no behaviour
change); O1 is **not** in this version (`POST /ops/takeover` contract conflict unresolved), so no §(f) flag
matrix is claimed. Frozen source `99392dd749fcd360ddd81f878a5be1a6f3bf85a4`, annotated `v2.0.47` tag object
`197d6de4b7d24c0ed0787e37505beeea71cb5bec` (**not signed**), CI `47652501242`, installer `47666873200`,
draft/finalize `471338773` / `E/evidence-2.0.47/release-final-t16ppcvn/` and public pointer
`f8bf19708260c606b83d4af7a4b95398b78c3aa0cd2e0c219ab62ceb1f56293c` / `605` are all produced by the release
lane and were live-read after publish. Every one of the **16** asset pins below is 2.0.47's own live-read
pin; no 2.0.46 pin is reused. The bilingual release notes are in the
[2.0.47 canary release notes](release-notes-2026-12-06-2.0.47-canary.md); scope and verification are in
`E/release-2.0.47-plan.md` (`E/` = `.superpowers/sdd/round36-release/`, local draft evidence, not part of
the published docs tree).

| item | value |
|---|---|
| source / tag | `99392dd749fcd360ddd81f878a5be1a6f3bf85a4`; annotated `v2.0.47` tag object `197d6de4b7d24c0ed0787e37505beeea71cb5bec` (peeled = source; **not signed**; main was force-restored to this commit after PR #129 advanced it) |
| CI / installer | `47652501242` (final main `ci.yml`, attempt-1 5/5) / `47666873200` (attempt 2 success; attempt 1 failed `authority source SHA differs`) |
| draft / release | `471338773`, 16/16 assets; finalize receipts `E/evidence-2.0.47/release-final-t16ppcvn/` (the finalize wrapper hit a 900 s timeout during public-asset re-verification; the pointer CAS was completed through the finalizer's own `MirrorClient.promote`, end state HOLD OK / draft phase verified) |
| public pointer | `f8bf19708260c606b83d4af7a4b95398b78c3aa0cd2e0c219ab62ceb1f56293c`, `605`, channel `canary`; `pointer_previous` = 2.0.46 raw 605 B sha `ec18e86c65dd9974708178f2b9c1452e26a935f6ac2e22a4720760610c01f00a`, never hand-edited |
| deployment / verdict | `9VH single swap 2.0.46→2.0.47, .bak-2.0.46 created (9373765b…a19a, 9,228,800 B), leaf 86736dbe…ab41/9,228,800 B, loopback+public /health 2.0.47, page meta 2.0.47, 2.0.46 residual 0, rollback NO, 0 FAIL (swap-2.0.47.log)`; `device auto-update: 84T applied 2.0.47 17:29:41Z, 9VH 18:19:25Z, verdict ok each; current/previous 2.0.47/2.0.46 on both, 9VH rolledBack=[] and exactly 1 update.applied`; `wire §(a)–(e) PASS E1–E5 on both devices (9VH 26 rows: 24 PASS / 2 FAIL, both §(f); 84T 26 rows: 25 PASS / 1 N/A / 0 FAIL)`; `41 PASS / 0 FAIL` / `PASS` (verifier run 2); wrapper `rc 0`; CPH4KB2 `offline/unupgraded, fleet version 2.0.0, not part of this release` |
| known limits | `device_ui_browser_acceptance` remains a P1 flake and the pty exit test is FLAKE-SUSPECT (no rerun-once policy was invoked: release CI was attempt-1 5/5); 9VH §(f) F-3/F-5 FAIL because `SUMMRISE_OPS_STREAM=local` is set in its Machine environment (no flag change was made; 84T unset PASS; O1 is not in 2.0.47); the soak was 7 rounds / 30 min, not the planned ≥60 min (16/16 assets HEAD 200, 0 size mismatch, both devices online); no natural 41 m gap witness (only induced 1065 ms / 1108 ms); `browse.mode=off` on both devices, so the live `browser_pack_missing` drill is not a 2.0.47 gate; Windows runtime behaviour is not exercised on the Linux host; root runtime exes keep empty `VersionInfo` and the strict `--expect 2.0.47.0` setup check reports mismatch (raw setup string `2.0.47`); console V-12 (optional `/installer`, 401) and V-13 (`local` leg) UNVERIFIED by design |

| asset (16) | bytes | sha256 |
|---|---:|---|
| `READY` | `65` | `53fccc2969b4704fa16ba8a4df415c80b57475ca186200cdecab5ea77ab686be` |
| `SHA256SUMS` | `1405` | `187b7b5c872088e936d01ab21fdf98f2ff158d29dc9a6022a0e2f3a183d0dbb1` |
| `SummriseSetup-2.0.47-canary.exe` | `187291408` | `12cfdde527bc24e9e390f9d0d6f8c6ae7db5a0b6f045cb766f60851b444641c9` |
| `SummriseSetup-2.0.47-canary.sidecar.json` | `276` | `274692f7a1bb967f9c649323588e8be29adbb33070ecf5d1aff7ad6b4c50a1db` |
| `inventory.json` | `3133` | `60d785a1f14b475347eab2aee6365b73a25eecedb030e9db529f0b22d055054b` |
| `inventory.sidecar.json` | `276` | `aeb09b47ebe3d9d1fded49405b34679fe613be92e47ece14bd58ff6574b760a2` |
| `release-2.0.47-canary.json` | `605` | `f8bf19708260c606b83d4af7a4b95398b78c3aa0cd2e0c219ab62ceb1f56293c` |
| `release-2.0.47-canary.sidecar.json` | `276` | `c355f4bf0357bc52b82f068fdcb00c2dff4bec3215e9605ef5e8145f8983a862` |
| `summrise-console-2.0.47-canary.exe` | `9228800` | `86736dbef8245fcfdac09a1bf1ceed8de224221349ecd9819ee35bfae601ab41` |
| `summrise-console-2.0.47-canary.sidecar.json` | `276` | `d5583f03757c7951cb84e51d4c715c4fa9cb53b7e7a006af784cd9bd38813846` |
| `summrise-device-2.0.47-canary.exe` | `25924608` | `2d14ea2e4eef2247570a44d5d61045cd3f6af8adef044e7266fd33ff69eed560` |
| `summrise-device-2.0.47-canary.sidecar.json` | `276` | `ebd06fdd281b958e6cd61e4f8287967b193b70030f7999c79cda7b40d4a610c7` |
| `summrise-launch-2.0.47-canary.exe` | `1135616` | `d72bf5f9c1a210aa28191c1f50d11c19ea8d92bdb51206d290b9921e6f14446b` |
| `summrise-launch-2.0.47-canary.sidecar.json` | `276` | `2413d8d5a80ba2a443ff925b6ac7fc61a8854e0a32b4eedf4b439f25731301a3` |
| `summrise-shell-2.0.47-canary.exe` | `1785344` | `ff21897f8ad0219a29e3bf2c82dac77bfe702d5f75aed888acba55e7633be734` |
| `summrise-shell-2.0.47-canary.sidecar.json` | `276` | `4bec3c3cc6c478bb2b447d633c2177f683c0631ff7a7b14639521bb7d43af977` |

## Release 2.0.46 (2026-12-06) — PUBLISHED (canary / pre-release)

The canary (pre-release) whose sole scope is **C6 recovery-gap disclosure** (device top-level `channel_gap_ms` → console `/fleet*` `last_outage={away_ms,back_at_ms,source}` → web `back after N` with `data-recovery-source`) plus PR #117 `test/browser-pack-missing` (code proof only, no product change). Precedence is console pair > device measurement > journal, with no estimate and no `audit.jsonl` row change; it is the only user-visible copy change. Frozen source `80a132e7a65e05514b9e91178225d050c9b0e825`, annotated `v2.0.46` tag object `78318c294b053a72d282b1d0b609ad742acdced8`, CI `47608392074`, installer `47609590880`, draft/finalize `470915976` / `E/evidence-2.0.46/release-final-3x50t2wp/ (one HOLD/draft/finalize CAS, pointer-promote.json sha ec18e86c…00a, second-attempt refusal pointer_unchanged=true)` and public pointer `ec18e86c65dd9974708178f2b9c1452e26a935f6ac2e22a4720760610c01f00a` / `605` are all produced by the release lane and were live-read after publish. C6's dist rebuild changes **all 16 pins**, so no 2.0.45 pin is reused and every row is live-read. The bilingual release notes are in the [2.0.46 canary release notes](release-notes-2026-12-06-2.0.46-canary.md); scope and verification are in `E/release-2.0.46-plan.md` (`E/` = `.superpowers/sdd/round36-release/`, local draft evidence, not part of the published docs tree).

| item | value |
|---|---|
| source / tag | `80a132e7a65e05514b9e91178225d050c9b0e825`; annotated `v2.0.46` tag object `78318c294b053a72d282b1d0b609ad742acdced8` (peeled = source; **not signed**) |
| CI / installer | `47608392074` (final main `ci.yml`, attempt-1 5/5) / `47609590880` |
| draft / release | `470915976`, 16/16 assets; one finalize CAS → `E/evidence-2.0.46/release-final-3x50t2wp/ (one HOLD/draft/finalize CAS, pointer-promote.json sha ec18e86c…00a, second-attempt refusal pointer_unchanged=true)` |
| public pointer | `ec18e86c65dd9974708178f2b9c1452e26a935f6ac2e22a4720760610c01f00a`, `605`, channel `canary`; `pointer_previous` = live-read 2.0.45 raw sha `d9b1266b…fa18`, never hand-edited |
| deployment / verdict | `9VH single swap 2.0.45→2.0.46, .bak-2.0.45 created, leaf 9373765b…533a19a/9,228,800 B, loopback+public /health 2.0.46, page meta 2.0.46, 2.0.45 residual 0 (C:\SummriseConsole\swap-2.0.46.log)`; `one sc.exe stop per device; 9VH pid 63152 @05:46:17Z, 84T pid 18612 @05:47:18Z; exactly 1 update.applied→2.0.46 each, rolledBack=0 (E/release-2.0.46-phase2.md:24-37)`; `PASS §(a)–(e) E1–E5 (run-1796537094955-10); live witness source=device away_ms=1066 back_at_ms=1796536605118 induced by console swap; file wire-evidence-2.0.46-9VH92BJ.md` / `PASS §(a)–(e) E1–E5 (run-1796537029221-12); live witness source=device away_ms=1145 back_at_ms=1796536605206 induced by console swap; file wire-evidence-2.0.46-84T3LIN.md`; `41 PASS / 0 FAIL` / `PASS`; CPH4KB2 `offline/unupgraded, fleet version 2.0.0, not part of this release` |
| known limits | `browse.mode=off` on 9VH/84T keeps the live `browser_pack_missing` drill out of the gate (standalone ops window; `not run (standalone ops window; Lead GO required)` only if it actually ran); `runs_exit.rs:863 "the refusal leaves no marker process"` is a known pre-existing flake → rerun failed jobs once only for that test, any other failure = NO-GO; `verify-release.sh` P2 name mismatch (generic `release-canary.json` vs versioned asset), Python verifier authoritative; Windows cross-target compile unavailable on the Linux host; `SUMMRISE_OPS_STREAM` default off, no runtime enablement claimed; `SummriseSetup-2.0.46-canary.exe` VERSIONINFO: fixed FileVersion/ProductVersion `2.0.46.0` and StringFileInfo `(2.0.46, 2.0.46)`; the strict `--expect 2.0.46.0` string-mode checker reports mismatch (no `2.0.46.0` string literal in setup). |

| asset (16) | bytes | sha256 |
|---|---:|---|
| `READY` | `65` | `7c0fad746c1942f86077fc957354314be4f7c11414f1f6327657eb4b6773b156` |
| `SHA256SUMS` | `1405` | `f425eb91e61dc940bbb98a6756dc2765e8072e5bb45e358dededc2bc50fe1394` |
| `SummriseSetup-2.0.46-canary.exe` | `187262559` | `5ee011739fa7eb49365654352ed56e2e749a8c3b7ae57a73027e99240067339a` |
| `SummriseSetup-2.0.46-canary.sidecar.json` | `276` | `a65f0fab22a6c4ad1fa1e24590acc0104c754462153df42d646987f0d6b04c9d` |
| `inventory.json` | `3133` | `08fdef55a0b37098a9e52f73e6274491338fa0b7352d0b9f3a4b5a52a78a409c` |
| `inventory.sidecar.json` | `276` | `d71d8d8686c50e12f065b7ae32e20a46637a1a69d4e1ebdbad0106571a645ab6` |
| `release-2.0.46-canary.json` | `605` | `ec18e86c65dd9974708178f2b9c1452e26a935f6ac2e22a4720760610c01f00a` |
| `release-2.0.46-canary.sidecar.json` | `276` | `ce3b2407eb83f0eebc479f58b6292e78c21ef3a8184f2667ac838f08925b4052` |
| `summrise-console-2.0.46-canary.exe` | `9228800` | `9373765b5c9611cfe8cb17a9e2070b21013af3634f5df3fe63ee694ec533a19a` |
| `summrise-console-2.0.46-canary.sidecar.json` | `276` | `c4acbe06a7f1f414a17a18fdbbd8c6312dd5b240a6c186d2159ac9b68549e66f` |
| `summrise-device-2.0.46-canary.exe` | `25924608` | `6512e4c3e612e9b75b27c157c0d6f3c9b0aec2f62650bd21a43f5924b8177348` |
| `summrise-device-2.0.46-canary.sidecar.json` | `276` | `b42f36cbcd69287ce00b91979ca67ba0a534af5be4c3bb8fb2e09f44ccabd4bc` |
| `summrise-launch-2.0.46-canary.exe` | `1135616` | `a64f9d4a1760cf9ff788a8ff62af11c122d7f26d5adba61da64aff651e90081a` |
| `summrise-launch-2.0.46-canary.sidecar.json` | `276` | `ab9bf04f75420f8aa000485c00e5558eae5adeefeff1a0eff87c1e283f6b4b94` |
| `summrise-shell-2.0.46-canary.exe` | `1783296` | `add77b4ff7e709c586e4b9174e4ef23940b139fc837664fc72a010a5f9666835` |
| `summrise-shell-2.0.46-canary.sidecar.json` | `276` | `ce49650f8f5487d63b63737588c5c831eb0d14c71cd02b88c9bfe710e0aeb93d` |

## Release 2.0.45 (2026-12-06) — PUBLISHED (canary / pre-release)

A canary (pre-release) built from frozen `main` `616d08e893a39ab0bbca33a1baf5c98426e7755f`, the
configurable-run-limit / **CRL** merge (PR #114, `feat/crl-r13`); attempt-1 CI `47584273276` was green
5/5 on that exact commit and the installer run `47586358551` succeeded. This release ships the
**client-facing run-limit disclosure**: the one stable sentence set (accepted runs are boot-scoped and
not exit-durable; an unknown result is never a success/failure/zero exit; do not retry to find out; a
finished record lives in `runs.get`) is carried verbatim in the Rust `runs.exec` guide/description and
in the console's `runLimitDetail`, rendered at `data-run-limit="form"` and `data-run-limit="history"`
with resolved variant `dedupe=durable512 / exit=supervisor / worker=typedRefusal`. `VERSIONINFO`
`2.0.45.0` is verified on every released Rust executable and on both devices' authoritative
`versions\2.0.45\summrise-device.exe`. `SUMMRISE_OPS_STREAM` remains default off. The console and both
reachable devices were rolled forward to `2.0.45`; `DESKTOP-CPH4KB2` was offline and not upgraded.
The bilingual summary is in the
[2.0.45 canary release notes](release-notes-2026-12-06-2.0.45-canary.md).

| item | value |
|---|---|
| source / tag | frozen `main` `616d08e893a39ab0bbca33a1baf5c98426e7755f`; annotated `v2.0.45` tag object `934540373dfe0121267d921c6e26a8b49a308a31`, **not signed**, peeled = source, pushed through the relay |
| CI / installer | `47584273276` (attempt 1 success, 5/5 jobs on `616d08e8…`) / `47586358551` (installer success, `build-web.sh --check` green) |
| draft / release | `470768278`, 16/16 assets; one finalize CAS → `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`, `pointer_last:true`; a second finalize was refused before mutation (`no_old_files_deleted`, pointer unchanged) |
| public pointer | `2.0.45`, 605 B, sha256 `d9b1266b4f525a837b9fe51c84068a0b79201c4f2fabe0a22fc3143d4c14fa18` (previous 2.0.44 `7a0e05f7…bedde`), channel `canary`; `sha256` field = device exe `e6080735…f6d7`; local and public pointers identical, never hand-edited |
| deployment / verdict | console `2.0.45` on `DESKTOP-9VH92BJ` with a single swap (`.bak-2.0.44` created and verified, `.bak-2.0.43` retained); loopback + public `/health` and page meta `2.0.45`, residual `2.0.44` count 0. Both devices `2.0.45 / previous 2.0.44`, versioned device EXE sha `e6080735…`, browser pack unchanged. Wire contract (a)–(d) PASS on both devices; `verify-release --version 2.0.45`: **41 PASS / 0 FAIL**. |
| known limits | root runtime exes keep empty `VersionInfo` and `SummriseDesktop.exe` stays at `2.0.19.0` (not released Rust assets); the 84T pack-move-before-stop / ApiError `browser_pack_missing` drill is **N/A** this release (`browse.mode=off` on both devices) and was not executed or claimed — recorded as a deviation in the phase-3 evidence; `browser_pack_missing` is unproven-on-device unless the parallel lane proved it at code level; Windows cross-target compile remains unavailable on the Linux host; `SUMMRISE_OPS_STREAM` runtime enablement not claimed; `verify-release.sh` still expects generic `release-canary.json` vs the versioned asset (P2 tooling limitation, Python verifier authoritative). |

| asset (16) | bytes | sha256 |
|---|---:|---|
| `READY` | 65 | `ae8051038aad344812ba91345fd28dfc78267ec45601555058bbabc471230be3` |
| `SHA256SUMS` | 1,405 | `6b186313aa0a8343d7ebb6255cfa758861ed46eae30e6923b7754dc03b539c34` |
| `SummriseSetup-2.0.45-canary.exe` | 187,277,233 | `0568b1c56c0ee31a8f0e898bf08ff6026edac727b7f35e0c797de0cde8bb4db6` |
| `SummriseSetup-2.0.45-canary.sidecar.json` | 276 | `577e94bb3343cc0b1e51d3c35b8170ea88c4c0e89e2c6c5e82b43c86b61601cb` |
| `inventory.json` | 3,133 | `f1d493dfc7b1bbe718cb449378a0a9e3e3fc2498c38662090b3eddcafa6f0784` |
| `inventory.sidecar.json` | 276 | `24299e79e5e9cc53e51e90cfeaab5091ec1401b7c8657371fbc59327357e2d16` |
| `release-2.0.45-canary.json` | 605 | `d9b1266b4f525a837b9fe51c84068a0b79201c4f2fabe0a22fc3143d4c14fa18` |
| `release-2.0.45-canary.sidecar.json` | 276 | `54dbf29c1dfffef165e5b9e42ce15614c455a57a9226e8ac57a1cb2ce90c8564` |
| `summrise-console-2.0.45-canary.exe` | 9,209,856 | `ac4b4e5e8f4cb87086fc5b8e22b359627b80a293924b398fdb997c90c97b1795` |
| `summrise-console-2.0.45-canary.sidecar.json` | 276 | `b12e0c3f46c89c700619b55a609d5dca91290c4b1362735e10be5edafd54d4ed` |
| `summrise-device-2.0.45-canary.exe` | 25,843,200 | `e6080735a337ed6eaf93ba253bac8ec393aed07922bf2327b681c03a2f9fd6d7` |
| `summrise-device-2.0.45-canary.sidecar.json` | 276 | `f0535ecaa9503d6dd482a2ddf44858588a604d65aaf180a28dcbaca514804385` |
| `summrise-launch-2.0.45-canary.exe` | 1,135,616 | `1abae7d265121c816b04c57d0f7ff989dce03e70389e3de309beb40596d11806` |
| `summrise-launch-2.0.45-canary.sidecar.json` | 276 | `af064cc8a3ca97ec454b1d58fb8202f81b92ebc845f6160eb330216d7e332469` |
| `summrise-shell-2.0.45-canary.exe` | 1,783,296 | `8e9b43e8cae3e9f4616fccb3484808f2f3a4529f7bfa6d2d0d7a215b474f8448` |
| `summrise-shell-2.0.45-canary.sidecar.json` | 276 | `fe139e50ec49b8ced1ba05cce0a0030d6211e1cca4c5eb4c9b4c496c8cace93c` |

## Release 2.0.44 (2026-12-06) — PUBLISHED (canary / pre-release)

A canary (pre-release) built from frozen `main` `be0b2af11150d7e57e2422a210db4e6aaae61e6f`, the browser-acceptance-determinism merge; attempt-1 CI `47570057560` was green 5/5 on that exact commit and the installer run `47571623851` succeeded. It carries the first Windows `VERSIONINFO` stamp: every released Rust executable now embeds `FileVersion`/`ProductVersion` `2.0.44.0` (the 2.0.43 gap is closed), alongside four merges since 2.0.43 — deterministic 200% zoom a11y (PR #109), S5 P2 visual polish (PR #111), the pty-exit projection race (PR #112) and browser-acceptance determinism (PR #113). Configurable rate limiting (CRL) was **held to 2.0.45** and is not in this canary. `SUMMRISE_OPS_STREAM` remains default off. The console and both reachable devices were rolled forward to `2.0.44`; `DESKTOP-CPH4KB2` was offline and not upgraded. The bilingual summary is in the
[2.0.44 canary release notes](release-notes-2026-12-06-2.0.44-canary.md).

| item | value |
|---|---|
| source / tag | frozen `main` `be0b2af11150d7e57e2422a210db4e6aaae61e6f`; annotated `v2.0.44` tag object `1cc0cb2e…`, **not signed**, peeled = source, pushed through the relay |
| CI / installer | `47570057560` (attempt 1 success, 5/5 jobs on `be0b2af1…`) / `47571623851` (installer success) |
| draft / release | `470681886`, 16 assets; one HOLD, one draft, one finalize → `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`, `pointer_last:true`; one refused second finalize attempt changed nothing |
| public pointer | `2.0.44`, 605 B, sha256 `7a0e05f7fe44f540177700e18521346ad324c084c0c6bd6f91416a6f459bedde` (previous 2.0.43 `654e3548…`), channel `canary`; local and public pointers identical; never hand-edited |
| deployment / verdict | console `2.0.44` on `DESKTOP-9VH92BJ` (`.bak-2.0.43` rollback copy retained); `DESKTOP-9VH92BJ` and `DESKTOP-84T3LIN` at `2.0.44` (current/previous `2.0.44`/`2.0.43`, installed device exe sha `10998f33…`, browser pack unchanged); `DESKTOP-CPH4KB2` offline. Post-deploy `verify-release --version 2.0.44`: **41 PASS / 0 FAIL**. Wire contract re-run on both devices: (a)–(d) PASS; `versions\2.0.44\summrise-device.exe` reports `FileVersion`/`ProductVersion` `2.0.44.0` on both. |
| known limits | root runtime exes keep empty `VersionInfo` and `SummriseDesktop.exe` stays at `2.0.19.0` (not a released Rust asset); the 84T pack-move-before-stop / `browser_pack_missing` drill was **not executed** (launcher self-applied 2.0.44 first) — recorded as a deviation in the phase-3b and phase-3c evidence; Windows cross-target compile remains unavailable on the Linux host; `SUMMRISE_OPS_STREAM` runtime enablement not claimed. |

| asset (16) | bytes | sha256 |
|---|---:|---|
| `READY` | 65 | `39626c02088f644c4c221cfde7ba68d220c960b744acd1ab897698f41e55827c` |
| `SHA256SUMS` | 1,405 | `61f9f764648f650cef0f5e333119a7dd37dc46155a5e2d1130707d26fb39da74` |
| `SummriseSetup-2.0.44-canary.exe` | 187,271,335 | `3a7454447ee2b50a461920408721c2a264c72a54577c1edba9f2ddaee96c96cd` |
| `SummriseSetup-2.0.44-canary.sidecar.json` | 276 | `dbe5b2ccb3eb2ff666cc892851bac5d597e358002c5ffc6279fdcd5a3e192585` |
| `inventory.json` | 3,133 | `b558a9ea44359703c49c74ce3e609bf1f0976042787f446e069b033e75aaba25` |
| `inventory.sidecar.json` | 276 | `20808201235692991472bad7c2c33e2ed575d70ed8cf3b9cd2d5e8f3f783c58e` |
| `release-2.0.44-canary.json` | 605 | `7a0e05f7fe44f540177700e18521346ad324c084c0c6bd6f91416a6f459bedde` |
| `release-2.0.44-canary.sidecar.json` | 276 | `4bc51e241b16e14cd494c45f1ffeb905a138e5cdf4a683fc66a5760becf2d162` |
| `summrise-console-2.0.44-canary.exe` | 9,201,664 | `ac7f5d0533438cf9a8e93dc01ce7041d02b5043fcb4d22bbde01a9cca9375327` |
| `summrise-console-2.0.44-canary.sidecar.json` | 276 | `803ea36c29f222690623d5997cfd5467db0dff2a3acdf492b62f0eedfacc52ea` |
| `summrise-device-2.0.44-canary.exe` | 25,830,912 | `10998f33c75ea400a26fc2f3b5bc1c034bc11affcbe49b1c361f17658e47b7ce` |
| `summrise-device-2.0.44-canary.sidecar.json` | 276 | `2b07b6e4a65c83ca6158ba3ff2ef1da018ed02924d3bc91e493ee732a1907101` |
| `summrise-launch-2.0.44-canary.exe` | 1,135,616 | `39be4b34075e1ede82a7d1ce74c1a0c7e6917234e711685b4a8c2a5fab55b2c9` |
| `summrise-launch-2.0.44-canary.sidecar.json` | 276 | `2950d4b4ef5040e0bbd68ccb07c9e8eba3a0ac32264c6d093579455fa1ef2161` |
| `summrise-shell-2.0.44-canary.exe` | 1,783,296 | `51a3ee9e077f5df3284ce30bf28f0283a24667014b19dc9b531753d8261fa624` |
| `summrise-shell-2.0.44-canary.sidecar.json` | 276 | `56cac6913954a6181951cbc6626fdaf028d78cbd3410554544741c2c44f3c409` |

## Release 2.0.43 (2026-12-05) — PUBLISHED (canary / pre-release)

A canary (pre-release) built from frozen main at `0a91d5eff2dc08e70df9a77af8e6d291b52a39ed`, the console contrast gate fix; CI run `47523668166` was green on that exact commit. It carries the four fixes queued after 2.0.42: the post-swap fix for managed browser-pack delivery on version updates, the M1-T4 frame publisher with its hot-spin fix, the xterm v5 `setOption` re-theme fix, and the panel Overview/IA cleanup. **Terminology:** as in 2.0.42, "AI Ops" in docs and release notes is the panel's Ops + Timeline views; `SUMMRISE_OPS_STREAM` is default off and this record does not claim runtime enablement. This is a **canary / pre-release** on the `canary` channel; **the console and both reachable devices were rolled forward to 2.0.43** (console `2.0.43` verified via `/health` and the page meta; `DESKTOP-9VH92BJ` and `DESKTOP-84T3LIN` at `2.0.43` with the three install assertions; `DESKTOP-CPH4KB2` was offline and was not upgraded). The published bilingual summary and facts are in the
[2.0.43 canary release notes](release-notes-2026-12-05-2.0.43-canary.md).

| item | value |
|---|---|
| source / tag | frozen `main` `0a91d5eff2dc08e70df9a77af8e6d291b52a39ed` (console contrast gate fix); annotated `v2.0.43` tag created with `-a`, **not signed**, pushed through the relay (`* [new tag] v2.0.43 -> v2.0.43`); commit verification `verified=false` |
| CI / installer | `47523668166` (attempt 1 success, 5/5 jobs green on `0a91d5ef…`) / `47524862060` (installer success) |
| draft / release | `470354487`, 16 assets; published `2026-12-05T15:35:06Z` as a pre-release/canary; setup sha `41c367ec…`; device exe `6e097a8f…`; console exe `27c67e4e…` |
| finalize | one draft then one finalize → `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`, `pointer_last:true` (evidence `evidence-2.0.43/release-final-4_c3kjma/result.json`); the frozen finalizer ran unmodified (`finalize-release.py` sha256 `f60e3d2e…`, config `7ab14a97…`) under a transport-injection wrapper against a one-time prefetch cache whose 16 assets (225,391,419 B) were each sha256-verified against the draft's GitHub digests; the cache-backed transport is disclosed in the round-12 ledger, and the published bytes were independently re-verified over public HTTPS from a Windows device |
| public pointer | `2.0.43`, 605 B, sha256 `654e35483b344e1ef7c3340ce13095548d68215648ddc9968a1ee708c95ff32d` (previous 2.0.42 `4b25fdc6…`), channel `canary`, `min_version` `0.1.0`; release-body API digests match all 16 assets |
| deployment / verdict | console `2.0.43` deployed on `DESKTOP-9VH92BJ` (`.bak-2.0.42` rollback copy retained) and public `/health` + page meta read `2.0.43`; `DESKTOP-9VH92BJ` and `DESKTOP-84T3LIN` upgraded to `2.0.43` (current/previous `2.0.43`/`2.0.42`, service running, device exe sha256 `6e097a8f…`); `DESKTOP-CPH4KB2` offline and not upgraded. Post-release `verify-release --version 2.0.43`: **41 PASS / 0 FAIL**; release-body known limits retained (Windows cross-target compile unavailable on this Linux host, local-only `panel_browser_api::*` failures, M1 frame-channel measured evidence absent from the v13.2 pack) |
| post-tag backlog | none claimed for this canary; the four items queued in the 2.0.42 record — pack post-swap fix, M1-T4 frame publisher + hot-spin fix, xterm v5 `setOption` fix, panel Overview/IA cleanup — are the fixes carried in this release body |

## Release 2.0.42 (2026-12-05) — PUBLISHED

The first release whose tag tree carries M0 T1–T6 (AI-Ops event / timeline / typed cards / panel
parity) and M1 T1–T2 (frame channel / viewport / takeover), both behind `SUMMRISE_OPS_STREAM` and
**default off**. **Terminology:** "AI Ops" in docs and release notes is the panel's **Ops + Timeline**
views; that stream is behind `SUMMRISE_OPS_STREAM`, **default off**.
Browse P1, update-delivered managed pack (plan B), panel/a11y gates and the finalize
authority precheck are in the tag tree. Finalize ran once, cleanly, with no Refusal. The honest
deployment record — including a **FAILED** real-device pack-delivery-on-update test on 84T, whose
post-swap fix is queued for 2.0.43 — is in the
[2.0.42 release notes](release-notes-2026-12-05-2.0.42.md).

| item | value |
|---|---|
| source / tag | `main` `be3b2697ae81b0bf76f68648e8304fdd1d430153`; annotated `v2.0.42` object `619ceb11964f370cbd9372188e676a33684937a2` → peeled `be3b2697` |
| CI / installer | `47439722773` (attempt 1 success) / `47441671747` (attempt 1 success, pack-carrying setup `187,174,165` B) |
| draft / release | `469818338`, 16/16 assets; setup sha `b3f89023…`; device exe `c6bef671…`; console exe `445c8bea…` |
| finalize | `release-2.0.42-finalize.md`: `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`, `pointer_last=true`; one draft + one finalize, no Refusal |
| public pointer | `2.0.42`, 605 B, sha256 `4b25fdc609e527226f3641b4947f4edd504172b3a064ae5bab4e40f933c6660a` (previous 2.0.41 `3cc8539f…`); 16/16 leaves verified |
| deployment / verdict | console 9VH92BJ on 2.0.42 (`.bak-2.0.41`), both devices 2.0.42 / previous 2.0.41; 9VH sha-match/no-redownload PASS; **84T pack-delivery-on-update real test FAIL** (valid 2.0.41→2.0.42 transition, pack moved aside before update, not reinstalled; old pack restored). Post-release **5 PASS / 0 FAIL / 1 UNVERIFIED** |
| post-tag backlog | pack post-swap fix, M1-T4 frame publisher + hot-spin fix, xterm v5 `setOption` fix, panel Overview/IA cleanup — all unreleased, for 2.0.43 |

## Release 2.0.41 (2026-12-04) — PUBLISHED

A fresh cycle on frozen green main after the 2.0.40 pack-recovery work: browse P1, update-delivered
managed pack (plan B), panel 390/menu fixes, a11y gates, finalize authority precheck, Forward B1/B2
and the rebuilt console dist landed in the tag tree. Finalize succeeded after a fully documented,
Lead-authorized recovery chain. Full record, including the one unverified item, is in the
[2.0.41 release notes](release-notes-2026-12-04-2.0.41.md). Its deferred pack-delivery test was
retried in 2.0.42 and **failed**; see [2.0.42 release notes](release-notes-2026-12-05-2.0.42.md).

| item | value |
|---|---|
| source / tag | `main` `67b7af8e9e3a8db19bf87d6ac4ef8d7ea0b34d86`; annotated `v2.0.41` object `9793dcf6726938f6d48507f82c4fc8395b0f9a49` → `67b7af8e` |
| CI / installer | `47350024488` (attempt 1 success) / `47361050073` (attempt 1 success, setup `187,155,844` B) |
| draft / release | `469346734`, 16/16 assets; setup sha `604708fa…`; device exe `d99d9f5f…`; console exe `a05c9e19…` |
| finalize | `release-2.0.41-finalize.md`: `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`, `pointer_last=true`; full recovery chronicle in `release-2.0.41-finalize-BLOCKED.md` |
| public pointer | `2.0.41`, 605 B, sha256 `3cc8539f39852b69f3269ba97fc580f436776afa33417f3fb7b650bba08dd146`; 16/16 leaves verified |
| deployment / verdict | console + both devices on 2.0.41 (previous 2.0.40); post-release **5 PASS / 0 FAIL / 1 UNVERIFIED** — pack-delivery-on-update not proven on a real device, deferred to 2.0.42 |
| post-tag M0 | M0 (T1–T6) merged to main `d655c311` (CI initially red), CI fixed by `b107b8b3` with run `47398411739` attempt-1 success — now green; still post-tag, not in this release |

## Release 2.0.40 (2026-12-04) — PUBLISHED

The release that the 2.0.38/2.0.39 cycles could not complete. A reviewed trusted-signer revision
bump removed the old 128 MiB cap, a 512 MiB-capable release/console verifier accepted the first
pack-carrying setup, and finalize published the 16-asset draft to the canary pointer. Full account,
including what was and was not inside the tag tree, is in the
[2.0.40 release notes](release-notes-2026-12-04-2.0.40.md).

| item | value |
|---|---|
| source / tag | `main` `3e126e389096da182228b6687ef72cf06af5b3b2`; annotated `v2.0.40` object `8bae35c0d09d1ed3024d061cfae5e0a8e61228fb` → `3e126e38` |
| CI / installer | `47299621966` (attempt 1 success) / `47302032380` (attempt 1 success, browser pack + 186,863,273 B setup accepted) |
| draft / release | `468925293`, 16/16 assets; setup sha `92abbcd9…`; device exe `53d355a5…`; console exe `170a60f9…` |
| finalize | `release-2.0.40-finalize.md`: `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`, `pointer_last=true`; config sha `9089ecb5…`; one draft phase + one finalize phase |
| public pointer | `2.0.40`, 605 B, sha256 `5e09d2a07a69ca6af4d6d797b75219c4a291a97f0556e971d47fd80aac912951`, issuedAtMs `1796375893791`; 16/16 leaves verified |
| deployment | console 9VH92BJ deployed & verified; both devices auto-upgraded to 2.0.40 and, after a **manual operational recovery**, have the managed headless-shell pack verified (sha `b61a280f…`, 158.0.8120.0) with L1 `browser.*` passing; post-release **6/6 PASS**. First-round STOP/FAIL retained as history; in-place auto-update still does not deliver the pack (product fix target 2.0.41). See the release notes and [deployment addendum](docs-addendum-2.0.40-deploy-pass.md) |
| retained failures | `v2.0.38` and `v2.0.39` tags retained; both cycles' NO-GO records preserved |

## Release 2.0.39 (2026-12-04) — NOT PUBLISHED / BLOCKED

The 2.0.39 cycle reached a 16-asset draft but **stopped at the finalize HOLD gate**: the frozen trusted
signer still enforced the old 128 MiB artifact cap, so no finalize, publication or pointer promotion
occurred. As of 2026-12-04T08:20Z the public canary pointer is still **2.0.37** (`bf37d515…`, 605 B)
and no device or console was upgraded. Verified facts and unblock conditions are in the
[2.0.39 blocked/pending record](release-notes-2026-12-04-2.0.39-blocked.md).

| item | value |
|---|---|
| source / tag | `main` `27cb4839482e95fbf0606d45ac637c3b61a0aaab`; annotated `v2.0.39` object `33408c6e48c440fd7f69541db7be1789b89a8f33` → `27cb4839` |
| CI / installer | `47281606367` (attempt 1 success) / `47284335581` (attempt 1 success) |
| draft | release `468805648`, 16/16 assets; setup `186,837,260` B, sha256 `55ffe973…` |
| finalize | **NOT EXECUTED** — HOLD smoke refused by the pinned 128 MiB signer; canonical `release-2.0.39-finalize.md` absent |
| pointer / fleet | still 2.0.37 / `bf37d515…`; devices and console unchanged; deployment **PENDING** |

## Release 2.0.37 (2026-12-03)

This is the first window where the S5 work actually shipped, and the one where a tag had to be moved before a
draft existed. The short verified record is below; the full account, including the five regressions fixed on the
way, is in the [2.0.37 release notes](release-notes-2026-12-03-2.0.37.md).

| item | value |
|---|---|
| source / tag | released from `main` `c74be770d22b9108d898979a2e69bfea3fcebeca`; annotated `v2.0.37` tag object `4857053855e934c923f42e1bfb32f974d0a6702e` → `c74be770` |
| CI | run `47209676021` success |
| installer | run `47212310329` success |
| release | draft `468422098`, 16 assets / 16 leaves |
| finalize | `.superpowers/sdd/round36-release/evidence-2.0.37/release-final-ggfdxyty`: state `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`, `pointer_last=true` |
| public pointer | `2.0.37`, 605 B, sha256 `bf37d515fbb9aff80860852f3b2bedd3eaebf55123620b563bf8ab558aa63533`; device exe sha `7889a5e99f3a3db7cf486fbaae7c2031c891b8dfcb6b46a3b3e557a9d99eb958` |
| devices | DESKTOP-9VH92BJ pid `22576`, DESKTOP-84T3LIN pid `16680` on 2.0.37 (current 2.0.37, previous 2.0.36, update applied with trigger `start`) |
| console | 2.0.37 live sha `1d63046c95111328a9100fad6ce9008a4e7473114750713828972719442659d3` / 8,620,032 B, page meta `2.0.37` with zero 2.0.36 residual; `/installer` staged `SummriseSetup-2.0.37-canary.exe` sha `518818ee080c09179efab8fd40afd79e97e60e3e9e19400c61677e243c2171c3` / 93,484,808 B, backup `.bak-2.0.36` present |
| shipped | S5 flat panel (Overview / Work / Live / Machine, light terminal; browser acceptance 66/66 cases and 36/37 interactions with one proven host-CDP case), console S5 + SegmentedTabs + a11y, landing v2 (real redacted hero/activity plus Chinese i18n), platform-native window titlebar (security APPROVE), a11y gate extension |
| regressions | five real ones found and fixed during the window: browser acceptance semantics, landing 390 overflow, console S5 gate alignment, console spacing tokens and Electron `src/*.js` twins |
| tag move | one-time `e8cfdcf5` → `c74be770`, before publication (installer payload failure, no draft) |

The deploy order above is unchanged: a device release does not redeploy a console, and the page is still embedded
in the console binary.

## When GitHub's TLS endpoint drops: push through the tailnet relay

Direct pushes to `github.com` from the build host sometimes fail with
`GnuTLS recv error (-110): The TLS connection was non-properly terminated`, while the same host
reaches GitHub through the tailnet relay fine. `scripts/push-via-relay.sh` opens a SOCKS tunnel to
`oracle-phx` (100.79.21.110, `ubuntu@`, the Oracle Cloud key under `~/.ssh/imported/`) for the
duration of the push and runs `next` plus `next:main` through it:

```
scripts/push-via-relay.sh              # next and next:main
scripts/push-via-relay.sh --host … --key … next
```

The tunnel is per-run and dies with the script; the refs are printed after the push so a failed
second refspec is visible. Override the host, user, key or SOCKS port with the flags or
`SUMMRISE_RELAY_HOST` / `_USER` / `_KEY` / `_SOCKS_PORT`.

## An installer names its channel

Since 2.0.0 the setup file is `SummriseSetup-<version>-<channel>.exe`, not `SummriseSetup-<version>.exe`:
one version can publish canary and stable, and the two artifacts must not overwrite each other on the
mirror. `publish-canary.bash` builds and signs the qualified name, `verify-release.sh` checks the
channel's own file (falling back to the unqualified name for older releases), and the console's
`/installer` route accepts both spellings and reports the version in the middle. Any deploy or
download link that hardcodes the old name needs the channel suffix.

## The browser is headless unless someone asks to watch

`browser.*` used to launch Chrome in the operator's session first, headless only as a fallback: the visible
browser has their profile and GPU, and the person at the machine can take it over. For automation that default is
backwards — windows open on their desktop, an unlocked session is required, and any page the tool visits can read
their signed-in cookies.

The order is now the other way round. `SUMMRISE_BROWSER_VISIBLE=1` (any value except `0`) asks for the visible
browser and falls back to headless if the helper cannot start it; without the variable every call is served by the
service's own headless Chrome and nobody's screen changes.

## Catching a window that flashes on an operator's desktop

"The screen blinks" has three plausible authors and only one of them is the product: a console child of a GUI
process (see `CREATE_NO_WINDOW`), a deployment script (a download holds a window open for minutes), and any
other automation on the machine. A sampler answers it in three minutes — a SYSTEM task running `wmic process` in
a loop, one snapshot every ~400 ms, then `findstr` for the suspects:

```bat
for /L %%i in (1,1,120) do (
  wmic process where "name='cmd.exe' or name='schtasks.exe' or name='powershell.exe'" get Name,ProcessId,ParentProcessId,CommandLine /format:csv
  ping -n 1 -w 400 127.0.0.1 >nul
)
```

Measured on DESKTOP-14RJCR8 over three minutes (2026-10-28, 19:00): **no** `schtasks` and **no** `powershell`
process appeared, which is what retired the "the tray registers its reconnect task repeatedly" hypothesis after
the `CREATE_NO_WINDOW` fix. The sampler's own `cmd.exe` dominates the `cmd.exe` rows — filter by command line,
not by name.

## The public download and the canary in flight

The landing page (`landing/`, live at `https://summrise.saisi.online`) reads the newest **published**
GitHub release at load and links to it; it never hardcodes a version. Readings measured
**2026-12-03T17:28–18:41Z, recorded 2026-12-03** — re-check before relying on them; the full record is the
[2.0.36 release notes](release-notes-2026-12-03-2.0.36.md):

| what | reading |
|---|---|
| tag / CI / installer | annotated **v2.0.36** (tag object `1dc2d2f8407fa3baf6e7162f9866d23356f4709e`, peeled **`79f84087fd34feb22dc323029a985ee07d30f398`**); ci.yml [`47162853829`](https://github.com/SilasVale/summrise/actions/runs/47162853829) completed **success** at that SHA (5/5 jobs green); installer.yml [`47165359158`](https://github.com/SilasVale/summrise/actions/runs/47165359158) completed **success** from the tag (single Windows-installer job) |
| public canary installer pointer | `https://console.saisi.online/installers/release-canary.json` → HTTP 200, **605 B**, `version 2.0.36`, channel `canary`; pointer bytes sha256 `d68cfeda90971d21ca7fc3a7ba54fce91fe1bc1857e8307b02b432dc2c3afcc4`, device exe sha256 `e3d44c0ad018cd4810cd0ca090baa89f9b2f7cdd93113020da698e7256d0b9e1` (24,614,912 B); promoted from the 2.0.35 pointer `d04847ae…`, `issuedAtMs=1796320637937` |
| public canary installer leaves | base `https://console.saisi.online/installers/releases/v2.0.36/canary/`; **16/16** leaves HEAD 200 with exact declared sizes, incl. `SummriseSetup-2.0.36-canary.exe` (93,461,974 B, sha `4fb529fb…846a2`) and 7 sidecars; full GET of device/console/setup binaries matches their pinned sha256, and the device exe matches the pointer's `sha256`; `public-asset-source.json` records 16/16 assets (11 web + 5 api, all bytes sha-pinned) |
| devices | DESKTOP-9VH92BJ and DESKTOP-84T3LIN both on **2.0.36/canary**, `online=true`, `host.update.current.version=2.0.36`, `pending=null`, `last_swap=null` from the official HTTPS pointer (upgraded 2026-12-03); DESKTOP-CPH4KB2 remains offline at 2.0.0, untouched |
| console | 9VH92BJ console **2.0.36**: loopback `/health` `status=ok devices=3 online=2 version=2.0.36`, page meta `console-version=2.0.36`; `/installer` reports `2.0.36` with staged `SummriseSetup-2.0.36-canary.exe` (93,461,974 B, sha `4fb529fb…846a2`) |
| published GitHub release | **v2.0.36**, release **`468135786`** (draft id from the installer run, published: `publish.json` `draft=false`), **16 assets** incl. `SHA256SUMS` (1,405 B) and `READY` (65 B). One finalize: `result.json` state `PUBLISHED_DELIVERED_AND_POINTER_VERIFIED`, `pointer_last=true`, `release_id=468135786`, `source_sha=79f84087…`; no Refusal or retry |
| failed attempts (retained) | Plan A tagged the pre-revert green ancestor `5a26fced`; installer run `47159152980` failed at step 20 because `main` (`936e9d01`) did not equal the tag target; after four forward reverts made `79f84087` the tip, the tag was recreated at that SHA and the retry above went green. Earlier failed tags **v2.0.27 / v2.0.28 / v2.0.29** are kept forward-only, never rewritten |
| shipped content (2.0.36) | `79f84087` carries the panel work up to `5a26fced` (visual redesign, AA contrast, status bar, browser-acceptance/mobile-scroll and canonical-CSS fixes) plus the four reverts. **The S5 flat-sidebar / four-view / light-terminal panel did not ship**: browser acceptance failed at `936e9d01` (33/66 cases and 27/37 interactions in both CI and a local reproduction), and `321dba2c`/`4aeb77b4`/`5d1e68e0`/`936e9d01` were forward-reverted in `435f2856`/`8b194e52`/`0339ea64`/`79f84087`; the fix branch `495df8a1` was not merged and re-land is planned for 2.0.37 |
| private canary mirror (historical) | `http://100.85.163.159:18100/release-canary.json` still names **2.0.24**; no device polls it any more |

The 2026-10-28 table that used to sit here is history only: it named `v0.3.12` as the published
release, `0.3.152` on the canary mirror and `0.3.153` on the console, and noted this branch was 226
commits ahead of `origin/main`. None of those 0.3.x numbers describes what is live today. Current
device and console rollout detail was tracked separately in the retired console deploy runbook; C5e
deleted it, and the M6 runbooks under `deploy/runbooks/` own the hub deployment record.

## The console's stderr is a file now

The console task used to run the binary with nothing attached, so its own diagnostics went nowhere: the two
lines that explain a missing answer — `device answered unknown request id N` and `device sent a malformed
frame` — were written to a handle nobody could read. `C:\SummriseConsole\run-console.cmd` now appends the
console's stdout and stderr to `C:\SummriseConsole\console.log`, rotating the previous run to `console.log.1`
first. On the machine that hosts the console, that is the first file to open when a call is reported as
"the device did not answer" (before it, only the device's `events.jsonl` could be read).

The same directory had accumulated **seventy** `summrise-console.exe.bak-0.3.x` files — one per deploy, about
half a gigabyte. Two are kept now (the two newest), and a deploy that keeps making them should delete the
rest as part of the deploy.

## Where to look when the console says the device did not answer

Two logs, and the order matters.

- **The device's `events.jsonl`** carries `begin` and `end` rows per call with `ts_ms` either side, the tool
  name, and `ok`/`error_kind`. A call that looks slow in the console is usually milliseconds here
  (measured: `terminal.screen` `begin` 1793180839310, `end` 1793180839312, `ok:false`, `error_kind:refused` —
  2 ms). If the device answered, the console's thirty-second wait failed for a console-side reason: a channel
  that was replaced mid-call, or a reply that never reached the waiter.
- **The console's audit** (`/audit`, and the dashboard's Recent activity) has one row per proxied call with
  `status` and `ts_ms`. A `denied 504` there is the console's own bound expiring — it is not Cloudflare's
  504, which arrives as an HTML error page with a ray id.

Filter by time before drawing a conclusion: a `504` in a window that starts before a deploy may be older
than the fix you are testing. After 0.3.148 reached both machines, 22 audited calls in the first minutes had
zero 504s, against four-in-six before it.

## Why a proxied call is cut at ninety seconds

The operator's console is reached through Cloudflare Access, and Cloudflare gives the origin about a
hundred seconds before it renders its own 504 page — with a ray id, not the console's message. On
2026-10-28 two long calls came back that way (a `browser.eval` and a `runs.exec`), and the audit showed the
console had never answered: the run proxy was allowed to wait the run's own ten minutes.

`run_wait` now caps the wait at `RUNS_MAX_PROXY_WAIT` (90 s), which sits under the proxy's ceiling and over
any tool that answers in milliseconds. A run that needs longer keeps running on the device; the console
answers with its own 504 ("the device accepted the request and did not answer inside the console's bound;
it may still be working on it") and the run is collected through `runs.list` / the Runs page.

## Another automation on the operator's machine edits `C:\Windows\Temp`

DESKTOP-14RJCR8 carries tasks this project did not create — `SummriseAgent`, `SummriseDSH`,
`SummriseHop7738/7739/7801`, `SummriseTbCap`, `SummriseZssTunnel`, `SummriseSetup048…053` — and something
there deletes `C:\Windows\Temp` scripts and `Summrise*` scheduled tasks. On 2026-10-28 an install script
verified present (`dir` showed `1,134 i146c.cmd`) had vanished before its task ran, twice: the task reported
`成功` and then the file it named was gone.

What to do about it: name deployment tasks something other than `Summrise*` (a `Z` prefix survived), keep
the script out of `C:\Windows\Temp` if the machine is that busy, and check the file still exists at the
moment the task runs rather than at the moment it was written.

## A second instance is a request, not a mistake (2026-10-28)

The tray is per-session, and Windows re-creates the notification area when a disconnected session comes
back; an icon added before that is simply not there afterwards. The session-reconnect task starts this
binary again for exactly that reason — but the running instance holds the `Local\SummriseShell` mutex, so
the new one used to exit at the check, before its first log line, and the icon stayed missing.

The mutex is now a hand-off. The running instance creates `Local\SummriseShell.Wake` and waits on it; a
second instance opens it, sets it, and exits. The waiter posts a `Repaint` event and the loop rebuilds the
tray (menu, icon, tooltip, in that order — a tray without its menu is a tray whose items do nothing).

Measured on DESKTOP-14RJCR8, running a second copy in the same session:

```
tray built: pid=20168
another instance owns the tray; asked it to re-add the icon
tray re-added after a wake signal
```

## The seed path, exercised (2026-10-28)

Every install until now replaced an existing `baseline/current`; the path a machine with NO generations
takes — the one an uninstall followed by an install, or a genuinely new machine, goes through — had never
run. It does now, on DESKTOP-14RJCR8:

```
uninstall exit 0
install exit 0
STATE : 4  RUNNING
{"status":"ok","version":"0.3.145"}
baseline\current: baseline.json summrise-device.exe
baseline\         current            <- no `previous`, which is what a seed means
```

Two facts worth keeping:

- **the uninstaller stops the Electron desktop host and helper** (`StopDesktopHelper`), and the
  installer's `.onInit` also stops them (plus a stale `summrise-shell.exe` from an older release)
  before replacing `desktop\`. A surface started from an image the uninstall has since deleted can
  still keep running until it is stopped; `SummriseDesktop.exe` is the P2 tray, not the retired Rust
  shell, so stop it after an uninstall/install cycle before starting the new one.
- **`baseline/previous` absent is the signature of a seed.** A replace always rotates the old generation
  into `previous`; a first generation has nothing to rotate.

## Two traps in driving a silent install from a batch file

Both cost a round on 2026-10-28, and both are cmd's, not the installer's.

- **`start /wait setup.exe /S /D=C:\path` does not pass `/D` to the installer.** `start` has its own
  `/D <dir>` (the startup directory), so it eats the switch and the installer runs with `/S` alone — a
  silent install into the default directory, or a dialog with nobody to click it. Call the installer
  directly; cmd waits for it anyway.
- **`curl` to this build box is not fast from every device.** The same 6 MB installer took 8 s to
  DESKTOP-9VH92BJ and 5 min 35 s to DESKTOP-14RJCR8 (~18 KB/s, a relayed tailnet path). A script that
  downloads with no progress line looks hung; write a line before and after the download, and do not
  diagnose a slow link as a stuck installer.

## When an install leaves a machine with no runtime

An install that fails after the old service was removed leaves a machine that cannot be reached at all
— no device channel, no MCP, nothing to ask. This happened on DESKTOP-CPH4KB2 on 2026-10-28, with
installer 0.3.130: the service was removed in `.onInit`, then `--install-service --replace-baseline`
failed while rotating `baseline/current`, and the device went silent. The installer builds since 0.3.131
keep the registration and kill the app before rotating, so the failure mode is closed; the recovery
below is what works on a machine that is already in it.

Two steps, in this order. The first one needs nothing but the launcher that is already installed:

```bat
:: 1. RECOVER: register and start the generation that is already there, without replacing it.
::    ensure_baseline keeps `current` (it is consistent), so this is safe to run on a live install too.
C:\<install>\summrise-launch.exe --install-service --install C:\<install> --data <data> ^
    --seed-sidecar C:\<install>\summrise-device.sidecar.json --port 18090
curl http://127.0.0.1:18090/api/health          :: the device answers again, at the old version
```

```powershell
# 2. UPGRADE (only after step 1 answers): the installer replaces the files and the launcher.
powershell -NoProfile -Command "iwr -UseBasicParsing http://<mirror>/SummriseSetup-<version>.exe -OutFile C:\Windows\Temp\s.exe; Start-Process C:\Windows\Temp\s.exe -ArgumentList '/S','/D=C:\<install>' -Wait; 'exit=' + $LASTEXITCODE"
```

Installers from 0.3.132 on also leave a boot-time repair task, `SummriseRepair`, which re-registers the
service when it is missing — the one failure a machine cannot leave from inside, because the process
that would rebuild the service IS the service. Its script is `repair.cmd` and its log is
`repair-task.log` in the install directory (NOT `repair.log`: the launcher writes that one as a JSON
journal of the generations it restored, and the 2026-10-28 rehearsal proved the two collide), and the
uninstaller deletes both along with the task.

```powershell
```

If step 2 fails, `%TEMP%\summrise-setup.log` names the stage it reached — the file is appended by both
`.onInit` and the install section. Step 1 is verified on a live machine, twice: run against DESKTOP-9VH92BJ it answered `exit=0` and the
health endpoint kept serving the same version throughout, and on 2026-10-28 the service was removed
outright (`--uninstall-service`) and the same command brought the device back — `/api/health` answered
`0.3.139` and the fleet page showed it online again. That is the command the `SummriseRepair` boot task
runs; the task itself was then exercised end to end on DESKTOP-9VH92BJ on 2026-10-28 — the service was
removed by a scheduled task (not by the device's shell, which dies with it), `SummriseRepair` was run, and
its log reads `… the SummriseLaunch service is missing; re-registering` / `service SummriseLaunch is
installed` / `repair exit 0`, with `/api/health` answering again 1.2 s later. The boot TRIGGER is the one
part still unexercised, and it is a Windows guarantee rather than this project's code.

A rehearsal that REMOVES the service cannot be driven from the device's own shell: the shell dies with
the service (its process tree goes too), so the step that would run the repair never executes. Run it from
a scheduled task with a repeating dead-man switch — `schtasks /sc minute /mo 5` running the step-1
command — and delete that task once the device answers.

## The notification icon: what an app can ask for, and what it cannot

The shell draws a tray icon and the operator has asked, repeatedly, where it should sit. On
2026-10-28 the answer was settled by the operator, not by the code: **the icon belongs in the overflow
(the `^` flyout), like the other applications' icons, and not in the visible taskbar area.**

- **The shell no longer asks for a place.** It used to write `IsPromoted = 1` into its own
  `HKCU\Control Panel\NotifyIconSettings` entry, which moves the icon into the visible area — measured
  on DESKTOP-14RJCR8, confirmed by the operator, and rejected: the visible area is where the system
  icons live. That write is gone, and with it the `winreg` dependency; the shell now touches no
  notification-icon setting at all.
- **An application cannot choose its position inside the flyout.** The order lives in
  `HKCU\Control Panel\NotifyIconSettings\UIOrderList`, a binary list Explorer owns; a new icon is
  appended, so it takes the last slot in the grid (five per row) no matter what the app does. Pinning
  or reordering is the operator's one-off action, and Windows remembers it.
- **`IsPromoted` is read when the icon is ADDED.** An icon added before the value changed keeps the
  old placement for the life of that Explorer session; the next add (logon, reconnect, or an Explorer
  restart) reads the new value. This is why the placement seemed to fight back.
- **A force-killed shell leaves a ghost icon.** `taskkill /F` gives the process no chance to remove its
  icon, and Explorer keeps drawing it until it is restarted. Restarting Explorer (`taskkill /f /im
  explorer.exe` from a task in the user's own session, then `start explorer.exe`) removed the duplicate
  and brought the desktop back in about three seconds; doing it from a SYSTEM context would kill the
  shell and start the replacement in session 0, which is why the restart is scheduled as the user.
- **The tray is per-session, and a disconnected session has none.** Windows refuses to start an
  interactive process in a disconnected session at all: `schtasks /run` for a `/IT` task answered
  `0x80070005` on DESKTOP-9VH92BJ. The shell registers `SummriseShellOnReconnect`, triggered by the
  TerminalServices session-reconnection event (25), as the user it runs as, so the icon returns when the
  operator does.

What follows for support: the icon lives in the `^` flyout by design. If there are two of them, one is a
ghost — restart Explorer. If there is none, check the session is connected before blaming the shell.

## Retiring the legacy runtime on a machine

> **P2 update (see the P2 section above):** the setup removes the `SummriseDesktop` scheduled
> task and Run value itself (a failed delete aborts as a refusal to install a second owner) and
> starts the Electron surface from `HKLM\...\Run\SummriseShell`. `SummriseAgent` remains a
> manual legacy task. The procedure below is the historical manual cleanup for machines that
> predate the installer.

An older laptop can carry both runtimes at once: `summrise-device` (the new one, as a service) and the
legacy `SummriseDesktop` / `SummriseAgent` pair, which live as **scheduled tasks**, not services. Two
tray icons then sit in the notification area, and the old one sorts first because it was registered
first — the new icon cannot take its place (Windows owns that order), so the way to have one Summrise
icon is to stop the old ones.

What the legacy pair is, observed on all three canaries (2026-10-28):

| task | runs | what it is |
|---|---|---|
| `SummriseDesktop` | `D:\Summrise\scripts\summrise-launch.exe powershell ensure-desktop.ps1`, as the logged-in user | the Electron desktop app (`electron.exe`, 4–5 processes per session) — this is the old tray icon |
| `SummriseAgent` | `summrise-agent.exe`, one in the user session (the tray) and one in session 0 | the legacy agent |

```bat
:: as SYSTEM / an elevated prompt; the tasks are per-machine, the processes per-session
schtasks /end /tn SummriseDesktop
schtasks /change /tn SummriseDesktop /disable
schtasks /end /tn SummriseAgent
schtasks /change /tn SummriseAgent /disable
taskkill /F /IM electron.exe
```

The new runtime is untouched by this (its service is `SummriseLaunch`, which runs `summrise-device` as
its child), and the new tray starts at logon from `HKLM\...\Run\SummriseShell`. Reversing it is one
command per task: `schtasks /change /tn SummriseDesktop /enable` (and the same for `SummriseAgent`).

If the desktop surface is not running in a session, start it there — a process started from a SYSTEM
shell puts no icon on anyone's taskbar. At logon `HKLM\...\Run\SummriseShell` starts
`<install>\desktop\SummriseDesktop.exe` with zero arguments; to start it by hand in the user's own
session:

```powershell
Start-Process "<install>\desktop\SummriseDesktop.exe"
```

On 2026-10-28 all three canaries ended with only the new runtime serving, the new tray running in the
logged-in session, and every device answering `0.3.129` on the console's fleet page.

## The tray is installer-owned

`<install>\desktop\SummriseDesktop.exe` — the tray and the main window — is the one piece the canary
update does **not** carry. The update path stages and swaps `summrise-device.exe`; the Electron
desktop payload and `summrise-helper.exe` are installed by `SummriseSetup`, started at logon from
`HKLM\Software\Microsoft\Windows\CurrentVersion\Run\SummriseShell` (zero arguments) and replaced
only by running a newer installer. A desktop change therefore reaches a machine through the
installer, never through a canary document; `verify-release.sh` reports whether the publish even has
one, because a publish without NSIS (`makensis`) can update the app and silently leave every desktop
behind.

Repairing the tray is running a newer signed installer (`SummriseSetup-<version>-<channel>.exe
/S /D=<install>`): its `.onInit` stops `SummriseDesktop.exe` and `summrise-helper.exe` (and a stale
`summrise-shell.exe` from an older release), proves both images were released, replaces `desktop\` as
a whole, refreshes the Run value and both shortcuts, and removes the old `SummriseDesktop` task/Run
value (a failed delete aborts as a refusal to install a second owner). `SummriseShellStart` is the
one-shot task that opens the surface after install and is deleted on every path. `SummriseAgent`
remains a manual legacy task. The `--panel` fallback and its hand repair from a mirror retired with
the Rust tray.

What follows for support: start `<install>\desktop\SummriseDesktop.exe` in the logged-in user's
session; a process started from a SYSTEM shell puts no icon on anyone's taskbar. The Electron host
writes no log file (`%LOCALAPPDATA%\Summrise` holds `desktop-window.json` and the helper's
`shell.log`); diagnose it with `SummriseDesktop.exe --self-check` on stdout or `--check-window` for
the window smoke. A pre-P2 mix of the old flat binaries can be removed with a current installer,
which stops the desktop host/helper and deletes a stale `summrise-shell.exe`; an uninstall does the
same.

## Before anything

* The three public keys are compile-time: `SUMMRISE_LAUNCHER_PUBKEY`, `SUMMRISE_RELEASE_PUBKEY`,
  `SUMMRISE_CONSOLE_GRANT_KEY`. A build without them produces a binary that trusts nothing, so a publish
  exports them rather than relying on a shell profile.
* The signing keys live outside the repository: `--launcher-key`, `--release-key` (seed files).
* The mirror directory is the one the public URL serves. Pass it as `--mirror-dir`; the publish copies
  there itself, because a copy left to a human is a copy that eventually is not made.

## Publishing a device release

```bash
export SUMMRISE_LAUNCHER_PUBKEY=… SUMMRISE_RELEASE_PUBKEY=… SUMMRISE_CONSOLE_GRANT_KEY=…

scripts/publish-canary.bash \
    --version 0.3.21 --channel canary --port 18090 \
    --mirror http://<dev-box>:18100 \
    --mirror-dir /path/that/the/mirror/serves \
    --launcher-key …/launcher.seed --release-key …/release.seed \
    --out /tmp/canary-mirror \
    --console http://<console-host>:19000   # optional: verify the world at the end
```

For a hand-built installer the browser pack is optional but is the supported clean-machine path;
CI-built installers always bundle it (see "The browser comes from the installer"):

```bash
export SUMMRISE_BROWSER_SOURCE=/path/to/chrome-headless-shell-win64
```

With it, the installer carries `chrome-headless-shell` under `browser\current` (the 0.3.254 installer
measured 100,152,244 B and 326,202,576 B of install data; without a pack the installer stays ~6.8 MB).
Without it, a hand install still discovers system Chrome/Edge and `SUMMRISE_CHROME`.

The pack used by 0.3.254 is pinned and reproducible from the mirror:

```bash
mkdir -p /tmp/browser-pack && cd /tmp/browser-pack
curl -fL -o chrome-headless-shell.zip \
  https://registry.npmmirror.com/-/binary/chrome-for-testing/158.0.8120.0/win64/chrome-headless-shell-win64.zip
echo "1bdd1b02c008e69d8fdf013a2832fb0ff637a96f4b18e58f46a7ae07b28cc736  chrome-headless-shell.zip" | sha256sum -c
unzip -q chrome-headless-shell.zip
export SUMMRISE_BROWSER_SOURCE=/tmp/browser-pack/chrome-headless-shell-win64
```

This is Chrome for Testing (Chrome-branded) for the internal canary; a public distribution should
replace it with a redistributable Chromium build. The runtime contract is the same: a headless
Chromium with CDP under `browser/current`.

The page is React 19 built to one `dist/index.html` and embedded in the signed runtime binaries (the
device's local page and, until C5e removes the console role, the console binary), so there is no
separate page artifact at runtime; `scripts/build-web.sh --check` refuses a stale committed bundle
before a build. What the publish still checks is the version it signs and the mirror it names.

What it produces:

* `summrise-device-<version>.exe` and `release-<version>.json` — the signed document naming the artifact
  URL and its sha256;
* `SummriseSetup-<version>-<channel>.exe` — the installer, which carries the Electron desktop payload
  (`desktop\SummriseDesktop.exe` + `resources\app.asar`), `summrise-helper.exe` and the runtime
  binaries, and registers `<install>\desktop\SummriseDesktop.exe` (zero arguments) under
  `HKLM\Software\Microsoft\Windows\CurrentVersion\Run\SummriseShell` so each interactive login
  shows the desktop surface. The service is headless; the Electron desktop shell is the visible half.
  No Rust tray ships;
* `release-<channel>.json` — the **channel pointer**, the file a device's `update.json` names, always the
  newest document for that channel;

### If a device build goes wrong

The launcher's swap is the safety net, and it is worth knowing exactly how far it reaches before
publishing (all of this is `device/launch/src/lib.rs`, not a hope):

1. **The update is staged, probed twice, then committed.** `pending` is written and flushed to disk,
   the app is replaced from it, and **two consecutive** build-bound health probes must pass — the
   answer must name the *expected version* and the *expected pid*. Only then do `current` and
   `previous` rotate. A build that cannot answer `/api/health` with its own version is discarded and
   the old generation stays current: the update fails closed.
2. **A build that passes the probes but misbehaves is the operator's call.** The probes prove it
   boots and reports itself, not that it is good. There is no automatic revert for that case, and the
   updater only moves forward — so the fix is a **new higher version** (the previous code re-published
   as `0.3.N+1`), or a manual reinstall of the previous signed installer on the affected machine.
3. **A crash loop is bounded.** At most three *consecutive* restarts; a child that stays up for the
   launcher's stability window resets the budget. After three it gives up — which is why the console's
   Restart copy now says "after three consecutive restarts the launcher gives up".
4. **Startup self-repairs from a trusted generation.** Every start verifies the app's hash against
   `current`, then `previous`, then a human; a mismatch is copied back from the trusted generation
   and recorded in `repair.log`.

So a bad publish that fails to start is contained by the device; a bad publish that starts is
contained by the next version. What the release must never do is ship a binary whose version string
disagrees with the document — that build fails its own probe and the device quietly stays on the old
one, which looks exactly like "the update did not arrive".

### Where the keys actually are, and how to rehearse a publish

Measured 2026-10-28 on the dev box: the three seed files are **not** in `~/.keys` (that directory does
not exist) — they are in an archive directory:

```
/home/zss/canary-kit-archive-2026-10-22/keys/{launcher,release,console}.seed
```

The three public keys are derived from them, never typed from memory:

```bash
cargo build --release -p summrise-release
target/release/summrise-release pubkey --key-file <seed>     # prints the hex public key
```

A rehearsal publishes to a temporary directory with a **loopback** mirror URL, so no channel pointer
on a real mirror moves and no device sees it:

```bash
V=2.0.46    # the version being rehearsed
scripts/publish-canary.bash --version "$V" --channel canary --port 18080     --mirror http://127.0.0.1:18111 --out /tmp/canary-rehearsal     --launcher-key "$K/launcher.seed" --release-key "$K/release.seed"

python3 -m http.server 18111 --bind 127.0.0.1 --directory /tmp/canary-rehearsal &
scripts/verify-release.sh "$V" --mirror http://127.0.0.1:18111
```

Add `--device <path> --device-data <dir> --device-install <dir>` to that verify (a device binary built
from the same release public key, and the data/install of a device that has booted once) and the tool runs
the device's own `--check-update`: a document whose signature no longer covers it fails here, with the
device's refusal, instead of on the machine. The sidecar is checked against the signed pointer when the
mirror serves it. `scripts/rehearse-release.sh` does all of this in one command.

Run 2026-10-28: the build produced `SummriseSetup-0.3.167.exe` (6 175 057 B),
`summrise-device-0.3.167.exe` (15 967 232 B) and the signed documents; `verify-release` answered
`ok` on the pointer, the artifact digest and the installer. A real publish is the same command with
the real mirror and `--mirror-dir`: a publish is the step that **advances** `release-canary.json`
(the script copies `release-$version.json` to `release-$channel.json` and mirrors both). It does not
write a rollback copy. That copy is made outside the publish: `scripts/canary-watch.sh --withdraw`
keeps the outgoing pointer as `release-canary.json.withdrawn-<timestamp>` before replacing it
atomically, and the 2026-12-02 local publish saved one by hand as `release-canary.json.prev-2.0.24`
(the pre-move 2.0.21 pointer) alongside `cp release-2.0.24.json release-canary.json`. Keep it:
restoring a pointer does not roll back a device already on the newer version (2.x is forward-only).

**The seeds are the product's signing identity.** Losing the archive means no future release can be
signed for the devices already in the field; it should live somewhere backed up, not only in `/home`.

### The private canary mirror (historical, 2026-11-04)

**Superseded 2026-12-02.** The private mirror still serves **2.0.24**, but both devices were
re-pointed to the official public pointer and no longer poll it:

```
C:\ProgramData\Summrise\update.json    (DESKTOP-9VH92BJ + DESKTOP-84T3LIN, 2026-12-02)
{"url":"https://console.saisi.online/installers/release-canary.json","channel":"canary",
 "interval_s":3600,"allow_plaintext":true}
```

The historical 2026-11-04 setting — three canary devices polling one private pointer — was:

```
C:\ProgramData\Summrise\update.json
{"url":"http://100.85.163.159:18100/release-canary.json","channel":"canary",
 "interval_s":900,"allow_plaintext":true}
```

The runbook below is kept for the record (and for any future private rehearsal); it no longer
describes the fleet's update source. Back then `100.85.163.159:18100` — this box, over the tailnet —
was the channel, and it had to be served by something that survives a reboot. It is a pm2 app:

```bash
pm2 start /usr/bin/python3 --name canary-mirror -- \
    -m http.server 18100 --bind 0.0.0.0 --directory /home/zss/canary-mirror
pm2 save
```

`/home/zss/canary-mirror` holds the artifact, `release-0.3.N.json` and the channel pointer. A publish
points `--out` at a staging directory and `--mirror-dir` at this one.

**THE ONE FAILURE THAT LOOKED LIKE A DEAD CHANNEL.** Nothing listened on 18100 for days, and the
pointer it would have served named `http://127.0.0.1:18120/summrise-device-0.3.270.exe` — a loopback
URL, because that document was signed during a local rehearsal. A device that reached such a pointer
would download from its own loopback. Both halves have to be right, and only one of them is visible
from `ss -ltn`; the other is inside the signature. `--mirror` is what the device will fetch from, so a
rehearsal must not write a document a real mirror will later serve.

Repairing the pointer for a release whose artifact has not changed is a re-sign, not a rebuild. The
artifact digest and the artifact signature stay the same; only the policy signature moves:

```bash
K=/home/zss/canary-kit-archive-2026-10-22/keys
# from device/, with the signer built once into its own target dir:
CARGO_TARGET_DIR=/home/zss/build/signer cargo build --release -p summrise-release
/home/zss/build/signer/release/summrise-release sign \
    --key-file "$K/release.seed" \
    --artifact /home/zss/canary-mirror/summrise-device-0.3.270.exe \
    --version 0.3.270 --channel canary \
    --url http://100.85.163.159:18100/summrise-device-0.3.270.exe \
    --min-version 0.1.0 --allow-plaintext \
    --out /home/zss/canary-mirror/release-0.3.270.json
cp /home/zss/canary-mirror/release-0.3.270.json /home/zss/canary-mirror/release-canary.json
```

Then prove it from both ends — the mirror's own files, and a device that has to believe them:

```bash
scripts/verify-release.sh 0.3.270 --mirror http://100.85.163.159:18100
#   ok  the canary pointer names 0.3.270
#   ok  the artifact matches its signed digest
#   warn SummriseSetup-0.3.270.exe is not served   (no installer was published for this version)

# on a device (the install directory differs per machine: C:\SummriseInstall or C:\SummriseCanary)
& C:\SummriseInstall\summrise-device.exe --check-update http://100.85.163.159:18100/release-canary.json \
    --channel canary --allow-plaintext --data C:\ProgramData\Summrise --install C:\SummriseInstall
#   up_to_date 0.3.270
```

`up_to_date` is the proof: the device fetched the document, verified it against the key compiled into
its own binary, and compared versions. Measured on all three devices on 2026-11-04.

**The installer is the other half, and 0.3.258–0.3.270 were published without one.** Everything that
lives in `summrise-shell.exe` (tray, window) reaches a machine only through `SummriseSetup`, so those
versions could not carry a shell change. `makensis` is needed for it and is not on `PATH`; the tree
from the Debian package is kept at `~/tools/nsis` (`publish-canary.bash` looks there as well as
`/tmp/nsis`), which makes it survive a reboot. A publish from this box that omits the installer is
therefore a choice the script makes silently — read `ls -l` on the staging directory before moving the
pointer.

## Deploying the console

```powershell
# on the console host
copy console.exe  C:\SummriseConsole\summrise-console.exe
taskkill /F /IM summrise-console.exe
C:\SummriseConsole\run-console.cmd     # or: schtasks /run /tn SummriseConsole
curl http://<console-host>:19000/health   # console binds 100.74.250.98:19000; loopback is refused
```

The version comes from the build (`build.rs` reads `SUMMRISE_BUILD_VERSION`), not from a flag: a label
typed into a launcher script drifted once and reported a superseded release for a day. `/health` is the
only version that matters.

### The console's run script, and the rollback

`run-console.cmd` is the service's whole definition, and the flags it passes are the console's data
identity: a redeploy replaces the **binary**, never the script.

```bat
@echo off
"C:\SummriseConsole\summrise-console.exe" ^
  --operator-token-file C:\SummriseConsole\operator.token ^
  --grant-key-file      C:\SummriseConsole\grant.key ^
  --data                C:\SummriseConsole\data ^
  --bind                0.0.0.0 ^
  --port                19000
:: optional, when the fleet has a mesh broker:
::  --mesh-broker https://<broker-or-ip>:<port> --mesh-broker-pin <64 hex>
::  (a plaintext loopback broker is the local-development form:
::   --mesh-broker http://127.0.0.1:<port>)
::  the pin is the broker's Ed25519 key; there is no CA fallback
```

- `--data` holds `devices.json`, `codes.json`, `audit.db` and `denials.db`: the registry and the audit
  are that directory, so a redeploy that changes it is a different console, not an upgrade. A legacy
  `audit.jsonl`/`denials.jsonl` is imported once on first open and never updated afterwards.
- `--operator-token-file` (64 hex characters) and `--grant-key-file` (a 32-byte seed as hex) are runtime
  secrets, mode 0600, not build inputs.
- `--bind 0.0.0.0` is what the tunnel needs to reach port 19000; the Windows firewall and Cloudflare Access
  are what keep that bind from being public. Bind the tailnet interface instead if the host has one.
- There is no Access or trusted-proxy auto-sign-in flag: the console signs in only through an explicit
  `/auth` exchange of the operator token or a one-time login code (or `/join` for a member), and the
  entry verifies its own assertion. An Access edge in front of the deployment is transport protection,
  never an operator identity.
- `--mesh-broker` is optional: without it `/mesh` reports `configured: false` and the device card says so.

**A public broker bind: the checklist.** A broker bound outside loopback/private/tailnet must serve
TLS (the bind refuses otherwise, unless `--allow-public-bind` accepts an external terminator). Before
it is exposed:

- [ ] **TLS identity present**: `summrise-broker --bind <addr>:<port> --tls-identity <data>/broker.key`
  (mint it once with `--init-identity`; the identity is the pin, the certificate is only its
  envelope).
- [ ] **Pin distributed**: the broker's pin is in every client's trust before the bind is public -
  the workspace record (`POST /workspace/mesh`) or each node's `console.json`
  (`mesh_broker_pin`, plus `mesh_broker_pin_next` during a rotation). Never read a pin off the
  network on first contact.
- [ ] **Firewall**: only the broker port is reachable from where clients are; the console and the
  devices are not exposed by the same rule.
- [ ] **Monitoring**: something watches the broker port and the console's `/mesh` and
  `/fleet/<device-id>/mesh` answers; a broker that stops answering looks like a mesh outage, not
  like an authentication failure.
- [ ] **Accepted residuals**: the broker host still sees metadata (who meets whom, poll URLs,
  timings); `/lookup` stays anonymous and unrate-limited; a poll URL is replayable inside the
  broker's skew window; TLS authenticates the broker, not clients, and not payloads (the mesh is
  already end-to-end). No document claims TLS fixes these.

**Upgrade order.** Deliver a pin only after the app **and** the launcher on every node are versions
that know the pin fields. An older launcher's `ConsoleLink` rewrite replaces `console.json` and
drops fields it does not know, so a pin delivered first can vanish on the next rewrite; an older
device refuses that file (`deny_unknown_fields`) and does not start.

**The rollback is the previous binary, not a code revert:**

```powershell
taskkill /F /IM summrise-console.exe
copy /Y C:\SummriseConsole\summrise-console.exe.bak-<old> C:\SummriseConsole\summrise-console.exe
C:\SummriseConsole\run-console.cmd
curl http://<console-host>:19000/health   # the old version answers
```

### Proving the standard MCP endpoint after a deploy

The console binary carries the page and, for every registered device, the standard MCP endpoint
`/mcp/<device-id>`. After a redeploy, prove all three without an AI client:

1. `curl http://<console-host>:19000/health` — the version must be the one just built, and `devices`
   the registry size. The console binds `100.74.250.98:19000`; loopback is refused (`os error 10061`),
   so use that bind address or the public console URL — never `127.0.0.1`.
2. The page at `http://<console-host>:19000/` (or `https://console.saisi.online/`): sign in, open
   **Home → Connect a client** (or the account menu), open the **Clients and tokens** tab and press **New token** (the form is **Create a token**); it shows the endpoint and the header once.
   A session grant is the same call through `POST /grants`, not a page.
3. The endpoint: use the card's header (or a grant minted through the loopback `/grants`) and send
   `initialize`, `tools/list` and one `tools/call`. The data directory's `audit.db` records
   `{"kind":"mcp","tool":"<tool>","status":200}` for the call (read it through `GET /audit` or with
   sqlite); `initialize`/`tools/list` are not a tool call and carry no tool name.

An AI client on another machine also has to cross the console's edge. The endpoint needs its **own
Cloudflare Access application at `/mcp/*`** — a bypass, or a service token scoped to that application —
and never the operator application: a verified Access JWT there (a service token included) is a full
operator in this console. Access decides who may reach the path; the signed grant remains the
endpoint's authorization. `CONNECT-MCP.md` has the grant, the header and the Access details.

A public `fetch failed` while the loopback call succeeds is the edge/tunnel leg, not the endpoint:
retry once and then look at the console host's tunnel. The first public canary on 2026-10-26 failed one
`tools/call` that way and the same grant answered on the retry; the official DeepSeek Harness client
then completed `initialize`, `tools/list` (filtered to the grant) and `tools/call` against the real
device. The public `/health` is a `302` to Access, not the console's health JSON; the loopback
`/health` is the version that matters.

## Updating a device

A device with `update.json` pointing at the channel pointer updates itself on its interval (15 minutes in
the canary). To make it check now:

```powershell
C:\SummriseInstall\summrise-device.exe --check-update http://…/release-canary.json \
    --channel canary --allow-plaintext --data C:\ProgramData\Summrise --install C:\SummriseInstall
```

`--allow-plaintext` is required for an `http://` mirror that is not loopback. The device then verifies the
document's signature, fetches the artifact, checks the digest, stages it, and asks the supervisor to swap;
the supervisor swaps, health-checks, and rolls back if the new build does not answer.

## The browser comes from the installer

`browser.*` drives a real Chromium **on the device**, not in the console. CI now **always** bundles the
pack: the installer workflow's "prepare browser pack" step downloads the pinned zip, verifies its SHA-256
(failing closed on a mismatch), extracts `chrome-headless-shell-win64` under the runner's temp directory,
and the real makensis call passes that path as `-DBROWSER_SOURCE`. `SummriseSetup` then writes the shell
to `<install>\browser\current`, and the device prefers it over any system browser. There is no longer a
packless CI installer: every CI-built setup is the clean-machine story. The pack is a headless shell
(same Blink/V8 and CDP, no UI), carried in the installer's LZMA payload; its version and source zip's
SHA-256 are recorded here and in `.github/workflows/installer.yml` (`BROWSER_PACK_*`).

The pin is **Chrome for Testing 158.0.8120.0**, `chrome-headless-shell-win64`, source
`https://registry.npmmirror.com/-/binary/chrome-for-testing/158.0.8120.0/win64/chrome-headless-shell-win64.zip`,
SHA-256 `1bdd1b02c008e69d8fdf013a2832fb0ff637a96f4b18e58f46a7ae07b28cc736`. The size consequence is real:
the 0.3.254 setup measured 100,152,244 B with a pack versus ~6.8 MB without — budget **~+100 MB** for
the installer and ~326 MB of installed data. This is Chrome for Testing (Chrome-branded) for the
internal canary; a public distribution should replace it with a redistributable Chromium build. The
runtime contract is unchanged: a headless Chromium with CDP under `browser/current`.

A **hand install** built without a pack still works — it falls back to system Chrome/Chromium/Edge and
`SUMMRISE_CHROME` (below). That is a developer's own-machine path, not the clean-machine story.

`DESKTOP-14RJCR8` measured why the fallback is not enough: Edge 156 exits **1002** when a SYSTEM service
launches it headless, even with `--no-sandbox`, while the managed shell answers immediately. The
capability now reports `browser did not start` for that case, not `ChromeNotFound`.

`SUMMRISE_CHROME` remains the development override:

```
# on the device, as an administrator
[Environment]::SetEnvironmentVariable('SUMMRISE_CHROME', 'C:\Chromium\chrome-win\chrome.exe', 'Machine')
sc stop SummriseLaunch
sc start SummriseLaunch
```

Two traps, both measured:

* **The service is `SummriseLaunch`**, not `SummriseDevice`. Stopping the wrong name is a silent no-op and
  looks like "the variable did not take".
* **The variable is read when the process starts.** The launcher must be restarted, not just the app: it
  is the launcher that spawns the app, and a child inherits the launcher's environment.
* Google's `ChromeStandaloneSetup64.exe` link returns **404** now. For a hand-seeded pack, the Chromium
  snapshot (`https://storage.googleapis.com/chromium-browser-snapshots/Win_x64/LAST_CHANGE` then
  `.../<rev>/chrome-win.zip`, ~369 MB) needs no installer: unzip it anywhere and point `SUMMRISE_CHROME`
  at `chrome-win\chrome.exe`. Do not use the 871 MB Chromium test tree on `DESKTOP-9VH92BJ` as a pack;
  `interactive_ui_tests.exe` alone is 374 MB.

For the full operator/developer reference — pack layout, provenance, install paths, discovery order,
`SUMMRISE_CHROME` semantics, and failure classes — see
[docs/operations/device-browser.md](operations/device-browser.md).

## Onboarding a machine

The path was walked end to end against the live console, from a throwaway data directory so the installed
device was untouched:

```
console: POST /auth   → a session
console: POST /enroll → a code, 900 s
device:  summrise-device.exe --enroll http://<console> <code> --allow-plaintext \
             --data <scratch>/data --install <scratch>/install
console: GET /devices → the new id is listed
```

That is the whole onboarding story for a machine the operator can reach: mint a code, run one command.
The installer's own `/CONSOLE=` and `/CODE=` flags are **not** part of it — `GetOptions` truncates
`/CONSOLE=http://…` at the `//`, so those flags have never worked and are parked. A deployment that cannot
run a command line leaves `<data>/console-bootstrap.json` instead; the app reads it once at first start and
deletes it as the receipt.

## What the public URL exposes

| path | through the tunnel | why |
|---|---|---|
| `/` | 302 to Cloudflare Access | the console is the operator's, not the internet's |
| `/next` | 302 to Cloudflare Access | a 303 shim that redeems a login code and redirects to `/`; the maud pages are gone |
| `/health` | 302 to Cloudflare Access | same: it names the build and the device count |
| `/devices` | reaches the console, 401 without a session | the device channel uses this path and bypasses Access |
| `/mcp/<device-id>` | its own Access application (`/mcp/*`, not the exact `/mcp`): bypass, or a service token; the console still requires the grant | the standard MCP endpoint an AI client uses; see `CONNECT-MCP.md` |

A monitor that needs an unauthenticated health check has to be added to the bypass application — that is a
deliberate act, not an accident of the configuration.

## Finalizing a release (RC → channel pointer)

Publishing the bytes is half the job. The other half - verifying the signed 16-asset draft, the
authority tuple `main == tag == source == draft_target`, the HOLD-first finalizer, the pointer CAS, the
operator window, the soak and the evidence pack - is [`RELEASE-FINALIZE.md`](RELEASE-FINALIZE.md).

## Proving it landed

```bash
scripts/verify-release.sh 2.0.46 \
    --mirror http://<dev-box>:18100 \
    --console http://<console-host>:19000 \
    --console-version 2.0.46
```

It checks three things the repository cannot see: the channel pointer names this version, the artifact
the signed document names hashes to the digest it declares, and the console answering `/health` is running
the build the operator deployed. `--console` without `--console-version` checks liveness and the device
count only — a device release does not redeploy a console, and claiming it does would make a correct
publish fail.

The mutation proof (a historical 0.3.x example): asking for `0.3.17` while `0.3.18` was live reported
two failures and exited 1. That was a real state for a day.

## The page itself

The operator page is React 19 in `device/console-page/web`: Vite builds one `dist/index.html` and
`summrise-console` embeds it with `include_str!`. There is no Node at runtime. To look at the
destinations without a live console:

```bash
node device/console-page/web/scripts/screenshot.mjs <tag>
```

`GET /next` is a 303 shim for login-code redemption (`?code=…`); it renders nothing. The maud pages,
assets and tests behind it were deleted on 2026-11-04, and the screenshots of the operator's pages
come from the React page's own harness (`device/console-page/web/scripts/screenshot.mjs`).

## Rolling back

* **One device, a bad release**: the supervisor keeps `baseline/previous`; a build that fails its health
  check is rolled back automatically and `state.json` records `rolledBack`.
* **A release that must not spread**: publish a revocations list and point devices at it
  (`--revocations` on the update check). A revoked version is refused before its artifact is fetched.
* **A console that misbehaves**: keep the previous binary; the page is inside it, so restoring the binary
  restores the page.

## Traps this document exists for

* **NSIS `/D=` must be last.** Before it, the rest of the command line becomes the install path — measured:
  a directory literally named `C:\SummriseCanary CONSOLE=http… CODE=…` and a service pointing at it.
* **PowerShell writes a BOM** with `Set-Content -Encoding utf8`, and JSON forbids one. The device tolerates
  a leading BOM now and quarantines a source it cannot read instead of refusing to start.
* **A device reconnects on its own backoff** (1 s → 60 s). A check that runs right after a console restart
  must wait for the channels; the smoke script does.
* **A grant without its signature is not a grant.** Send the whole envelope; the device checks it.

## Signing the setup (Authenticode)

The release is signed with the project's Ed25519 keys for updates; that is a different signature from
Windows' Authenticode. A certificate cannot be kept in this repository, so the publish path reads it
from the environment:

| variable | meaning |
|---|---|
| `SUMMRISE_SIGN_PFX` | path to a `.pfx`/`.p12` code-signing certificate |
| `SUMMRISE_SIGN_PASSWORD` | its password, when it has one |
| `SUMMRISE_SIGN_TIMESTAMP` | RFC 3161 timestamp URL; defaults to DigiCert's |

With `SUMMRISE_SIGN_PFX` set, `publish-canary.bash` signs `summrise-launch.exe`,
`summrise-device.exe`, `summrise-console.exe`, `summrise-shell.exe` and the finished
`SummriseSetup-<version>.exe` with `signtool` (Windows) or `osslsigncode` (Linux). With it unset, the
publish prints one line saying the build is unsigned; it does not pretend otherwise. Sign the binaries
before the installer packages them — that is what the script does — or the setup carries unsigned
payloads inside a signed envelope.
