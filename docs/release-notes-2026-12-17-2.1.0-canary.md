# Summrise 2.1.0 (canary) — release notes draft

> **Status: DRAFT / not published.** This note is the final 2.1.0 release shape. Fill the tag,
> source commit, CI/installer run IDs and published SHA-256 values at cut time; real Windows
> acceptance and a green installer workflow are still required before the pointer moves. This note
> supersedes the interim [P2 draft](release-notes-p2-electron.md) and the C5e interim 3-role/12-asset
> record. Index: [RELEASE.md](RELEASE.md); finalize runbook: [RELEASE-FINALIZE.md](RELEASE-FINALIZE.md).

## What changed

- **The final release shape is 8 roles / 22 assets.** `launch`, `device`, `helper`, `desktop`, `hub`,
  `broker`, `relay` and `setup` each ship as an asset with a `.sidecar.json` (16 role leaves), plus
  the six fixed documents (`release-<v>-<ch>.json` + sidecar, `inventory.json` + sidecar,
  `SHA256SUMS`, `READY`). The 2.1.0 manifest is closed at 22 assets.
- **The hub, broker and relay are first-class Linux assets.** `summrise-hub`, `summrise-broker` and
  `summrise-relay` are built natively by the new `linux-artifacts` job and uploaded as extensionless
  `summrise-<role>-<v>-<ch>-linux-x86_64` files. They are not Windows executables and carry no
  Windows signature; the release document signs them with the release key, and each has a sidecar.
  The hub remains the Linux service that serves the embedded page, `/health` and the device
  control plane; deploying it is the M6 operator step, not part of installing the Windows app.
- **The helper and desktop are standalone assets as well as installer contents.**
  `summrise-helper-<v>-<ch>.exe` and `SummriseDesktop-<v>-<ch>.zip` (`SummriseDesktop.exe` +
  `resources/app.asar`) ship beside `SummriseSetup`, which still bundles both so one install brings
  them. The helper revision-9 stages all eight roles, signs Windows/desktop/setup sidecars with the
  launcher key and Linux sidecars with the release key, and writes 18 staged files / 20 sums rows.
- **Installer and CI.** `linux-artifacts` runs the role contract and builds the three native Linux
  assets; `windows-installer` needs it, downloads the artifact, builds launch/device/helper (xwin),
  Electron and NSIS, archives the desktop payload, stages all eight roles and asserts a 22-asset
  draft. No signing secret is used in `linux-artifacts`.
- **The console role is gone.** C5e retired `summrise-console` and the separate console service; the
  operator page is the React 19 page embedded in the runtime binary, served by the hub. There is no
  `summrise-console-*` and no `summrise-shell-*` asset, and `--forbid-retired-roles` refuses both.
  The old console deploy path and nginx override are legacy 2.0.x history.
- **Electron-only desktop (P2).** One desktop shell, one helper owner: `SummriseDesktop.exe` is the
  tray/shortcut target, the helper admits only that parent under the `Local\SummriseShell` lease,
  WebView2 is informational only, and the fallback Rust shell is gone. Diagnostics are
  `SummriseDesktop.exe --self-check` plus the tray's Copy shell diagnostics / About rows.
- **Publishing and proof tooling.** `publish-canary.bash` builds, signs, verifies the page, stages
  and mirrors the 22 assets without touching a pointer or tag. `rehearse-release.sh` rehearses the
  same path on loopback with a clearly-labelled fake desktop/helper payload and real Linux binaries,
  then proves it with `verify-release.sh --hub`, `verify-release.py --manifest
  --forbid-retired-roles --hub-url`, `candidate-check` (8/22 and the D3 6/18 fallback),
  `mirror-pointer` (8/22 and 6/18, with a 2.0.50 rollback directory) and an offline finalize-config
  build + validation. `verify-release.py` now defaults to 22 assets; deploy D3 accepts 8/22 and the
  six-role / 18-asset fallback (`launch,device,setup,hub,broker,relay`) and D16 accepts 7/20.

## Asset set (22)

| # | asset | notes |
|---|---|---|
| 1 | `summrise-launch-2.1.0-canary.exe` | Windows launcher |
| 2 | `summrise-device-2.1.0-canary.exe` | Windows runtime; also the Linux verifier binary |
| 3 | `summrise-helper-2.1.0-canary.exe` | Electron-only helper; also inside Setup |
| 4 | `SummriseDesktop-2.1.0-canary.zip` | `SummriseDesktop.exe` + `resources/app.asar`; also inside Setup |
| 5 | `summrise-hub-2.1.0-canary-linux-x86_64` | Linux hub (embedded page, `/health`, control plane) |
| 6 | `summrise-broker-2.1.0-canary-linux-x86_64` | Linux broker |
| 7 | `summrise-relay-2.1.0-canary-linux-x86_64` | Linux relay |
| 8 | `SummriseSetup-2.1.0-canary.exe` | NSIS installer; bundles helper + desktop |
| 9–16 | the eight `.sidecar.json` files | sidecars for assets 1–8 |
| 17–18 | `release-2.1.0-canary.json` + sidecar | signed release document |
| 19–20 | `inventory.json` + sidecar | source pins, tool pins, artifact map |
| 21–22 | `SHA256SUMS`, `READY` | leaf closure |

The previous signed 2.0.50 release has 16 assets (console + shell); the C5e interim had 12 and the
P2 interim 14. Rollback targets the previous signed 2.0.x release, not the interim shapes.

## Upgrade from 2.0.50 / the P2 canary

Run the 2.1.0 Setup over the existing install (`/S /D=<install>` for silent). It stops
`SummriseDesktop.exe`, `summrise-helper.exe` and any stale `summrise-shell.exe`, removes the legacy
`SummriseDesktop` task/Run value, replaces `desktop\` as a whole, deletes a stale flat
`summrise-shell.exe` and refreshes the Run value and both shortcuts. Data under `%LOCALAPPDATA%`
and the device data directory is preserved. The Linux hub is deployed separately by the M6 operator
procedure; a Windows device update does not replace the hub. Old console hosts follow the legacy
2.0.x rollback path until the hub swap.

## Rollback

Rollback target is the previous signed 2.0.x release (its installer and 16 assets stay on the
mirror). Before pointer promotion, stop and restore the previous hub/state and reinstall the
previous signed Setup; after promotion, fix forward or reinstall the previous signed release per
`final-deploy` §6 phase 7/§8.2. Stop the desktop and helper before running an older Setup that does
not know the Electron payload (or uninstall first) so no second desktop owner remains. Data is
preserved. The rehearsal keeps a 16-leaf 2.0.50 directory beside the candidate for the local
mirror-pointer rollback check; it uses fixture bytes and proves only the layout/count logic.

## Known limits (at draft time)

- **Not yet run on real infrastructure.** No 2.1.0 tag, GitHub `linux-artifacts` or
  `windows-installer` run, signed draft, finalize phase, pointer CAS, M6 hub deploy, Windows install
  or real-Windows acceptance is recorded. Local rehearsal uses cargo-xwin for Windows binaries, the
  local NSIS, a loopback mirror/hub origin and clearly-labelled fake desktop/helper payloads.
- **Rehearsal fake payloads.** The desktop zip and helper in `rehearse-release.sh` are labelled
  fixtures; the 22-asset layout, signatures, hashes and verifier checks are real, but their bytes are
  not release binaries. Real Windows acceptance (fresh install, upgrade from 2.0.50/P2, autostart,
  tray/helper lease, `--self-check`, uninstall, rollback) remains required before any public release.
- **Rehearsal SKIPs.** `candidate-check` pointer checks are skipped (`--skip-pointer-check`);
  `mirror-pointer` runs on loopback fixture layouts; the rehearsal's finalize-config proof builds
  and validates offline from a production-origin copy of the staged 22 (inventory mirror rewritten and
  re-signed) and does not execute the GitHub finalize phases.
- **Linux hub deploy is operator-gated (M6).** `linux-artifacts` proves the binaries build; it does
  not deploy or accept the hub. `--login-link` and `--set-workspace-mesh` are device/hub one-shot
  commands carried by the Linux hub asset, not helper flags.
- **Policy wasm was not rebuilt.** `device/summrise-shell-policy` and `device/summrise-url-policy`
  still ship the committed wasm/glue; a policy Rust change must rebuild and re-pin.
- **`scripts/test-helper-producers.mjs`** is a stale local pre-P1 (five-role) harness, not in CI; it
  was already red before R1, and R1's 8-role publisher now fails earlier in that synthetic non-git
  temp root (`git -C "$root" rev-parse HEAD`, `fatal: not a git repository`). It is not an R1 gate;
  updating or retiring it is a post-2.1.0 test-debt follow-up.
- **Loopback HTTP exception.** Helper rev-9 allows an `http://` mirror only for loopback hosts for
  the local rehearsal; any other non-HTTPS mirror is still refused.

## Evidence at draft time

- Implementation report: `/mnt/build/lanes24/r1-impl.md`
- Rehearsal: `/mnt/build/lanes24/r1-rehearse.log` (PASS, loopback only; no publish, no tag, no pointer)
- Role contract: `ROLE_CONTRACT_OK 8 roles / 22 assets`
- Source pins: helper revision-9 sha256 `49479614e46da554677f73f03d9789f7c98d4a7351f8bb4b51114a38a9df5486`
  (19,615 B); copy-2 CLI `699b0763…` (1,229,752 B); six release-source files + sibling `Cargo.lock`.
