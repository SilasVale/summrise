# 2026-12-20 — Windows data layout under the installation directory (W3)

**Status (updated 2026-12-20): implemented, verified on Windows CI and both real canary devices,
and shipped in `v2.2.3`.** Installer run `50592567070` built `SummriseSetup-2.2.3-canary.exe` and
passed the real Windows `/S` fresh install, same-root reinstall, silent-uninstall retention and
pointer SDDL/port assertions; 9VH and 84T then upgraded through the Setup leaf (84T migrating
`C:\ProgramData\Summrise` to `E:\Program Files\Summrise\data`; broker relocated to
`E:\SummriseBroker`; legacy root removed). The 2.2.2 pointer-ACL regression and its 2.2.3 fix are
recorded in §7. Still not run: interactive uninstall dialogs and the `--install-service` rollback
path on a real desktop. See [Verification](#verification) and
[Windows-only / unverified](#windows-only--unverified). Evidence:
`/mnt/build/lanes24/lf-evidence/2.2.3-release/` (and withdrawn 2.2.2: `.../2.2.2-release/`).

This document is the decision record for W3 ("Data consolidation under the installation
directory") of `docs/design/2026-12-20-next-step-plan.md`. It covers the layout, ACL plan,
install/upgrade/uninstall behaviour, the automatic migration and rollback, the evidence from
Linux, and the residual risks/decision points.

## 1. Decision

### Windows (implemented)

New Windows installs keep **all durable product data under `<install>\data`** (default
`C:\Program Files\Summrise\data`). The old machine-wide root `C:\ProgramData\Summrise` is only a
**migration source**: the installer passes it to the launcher on every install, the launcher
copies it into `<install>\data` (copy → verify → marker → atomic rename), and the installer
removes the old root only after the migrated service answers health.

One documented OS-required exception stays outside the data root: the narrow per-boot public
pointer directory `C:\ProgramData\SummriseHelper`, holding only `device.port` and `helper.token`
for the logged-in user's helper/desktop. It is not a data root; it was never where durable state
or credentials other than the per-boot helper token lived (checked against the tree and history).

### Linux hub (evaluated, deferred as an OS-specific exception)

The Linux hub is deployed as a systemd unit (`packaging/linux/summrise-hub.service`) with
`/opt/summrise-hub` as a **read-only** program location (`ProtectSystem=strict`) and
`/var/lib/summrise-hub` as the only `ReadWritePaths` data root; deploy scripts
(`scripts/deploy/**`) and acceptance tooling already name that data path. Moving it to
`/opt/summrise-hub/data` would also require changing the unit's `ReadWritePaths`, the deploy
scripts, `scripts/deploy/hub-acceptance.sh` and the vm2 cutover runbook. Those files are outside
this workstream's write scope and the running 2.2.1 canary must not be hot-patched (W3: "do not
hot-patch the live cutover data layout"). **Decision:** keep `/var/lib/summrise-hub` for the
current hub as a documented OS-specific exception, and fold
`/opt/summrise-hub/data` + `ReadWritePaths=/opt/summrise-hub/data` into the next Linux
hub/deploy change when that packaging is in scope. The Linux device binary already accepts an
explicit `--data`/`SUMMRISE_DATA`; no Linux runtime default was changed.

## 2. Layout

```text
<install>\                         program files (launcher, versioned device, helper, desktop, assets)
<install>\data\                    PRODUCT DATA ROOT — SYSTEM + Administrators only (inheritable)
  state.json                       device state document
  token                            install token (minted once, never rewritten)
  identity.key                     mesh/device identity
  console-token.json               boot credential
  console.json                     deployment link (legacy filename; mesh facts / shared root)
  group-client.json                group membership
  events.jsonl, audit.db, memory.jsonl, runs.jsonl, workspaces, chrome-profile, control/,
  workspace/, logs, ...            every other file the device/launcher owns
  data-layout.json                 layout marker: schema 1, layout "install-data", optional migration facts

<install>\baseline\                the launcher's baseline generations (unchanged)
<install>\versions\<version>\      versioned app pairs (unchanged)
<install>\current.txt, previous.txt, repair.log, ...   launcher files (unchanged)

C:\ProgramData\SummriseHelper\     NARROW PUBLIC POINTER (not product data; documented exception)
  device.port                      this boot's loopback port (user-readable)
  helper.token                     this boot's helper registration token (user-readable; per boot)

%LOCALAPPDATA%\Summrise\           desktop host's per-user window state only (not device data)
```

During migration only, the launcher writes a sibling staging directory
`<install>\.data.migrating-<pid>-<ms>-<nonce>\` on the same volume (so the commit is one rename)
and may leave `<install>\data-layout.json` in the new root. The legacy tree
`C:\ProgramData\Summrise` is left untouched until the post-health cleanup.

Runtime path wiring:

- **Launcher**: `parse_config` defaults `--data` to `<install>\data`
  (`summrise_launch::default_data_dir`); the service argv written by `--install-service` names the
  data directory explicitly. `--migrate-from <legacy>` is an install-service-only flag.
- **Device**: still requires explicit `--data` / `SUMMRISE_DATA` (the launcher passes it). It
  writes `<data>\device.port` and publishes the public pointer; `helper.token` remains in the
  public pointer directory.
- **Helper**: `device/helper/src/layout.rs` resolves the port in this order:
  `SUMMRISE_PORT` env → (if `SUMMRISE_DATA` is set: explicit data root, then public pointer) →
  public pointer `C:\ProgramData\SummriseHelper\device.port` → `<install>\data\device.port`
  (install root derived from `summrise-helper.exe`'s directory) → legacy
  `C:\ProgramData\Summrise\device.port` → default 7737. The public token pointer stays
  `C:\ProgramData\SummriseHelper\helper.token`.
- **Desktop host**: `main.ts` passes its computed `INSTALL_ROOT` to `readDevicePort`; the port
  file order is public pointer → `SUMMRISE_DATA`/`<install>\data` → legacy ProgramData.
- **Tests/operators**: explicit `--data`, `SUMMRISE_DATA`, `SUMMRISE_PORT`, and
  `SUMMRISE_HELPER_DATA` remain accepted and retain precedence for tests and non-default
  installs.

## 3. ACL plan

| Path | DACL | Why |
|---|---|---|
| `<install>\data` | protected, inheritable: **SYSTEM full + BUILTIN\Administrators full only** (`summrise_winsec::protect_dir`, read-back verified) | holds `token`, `identity.key`, `console-token.json`, state, workspace, group/control stores. Any third principal (Users, Everyone, owner) is refused by the read-back. |
| staging `<install>\.data.migrating-*` | created then protected with the same `summrise_winsec::protect_dir` **before** any file is copied | copied credentials must inherit the data root's protected DACL, not the install directory's. Copy failure removes staging. |
| `data-layout.json` and other files written later | inherit the protected `<install>\data` DACL (the launcher protects the directory on every install; `--install-service` also writes the layout marker after protection) | secrets never created under a weakly ACLed parent. |
| `C:\ProgramData\SummriseHelper` | installer pins before any stop/copy: `icacls /inheritance:r /grant:r *S-1-5-18:(OI)(CI)(F) /grant:r *S-1-5-32-544:(OI)(CI)(F) /grant:r *S-1-5-32-545:(OI)(CI)(RX) /T /C` (SYSTEM + Administrators full; BUILTIN\Users read+execute; inherited ACEs removed, existing files included). A failed `icacls` aborts the install while the old product is untouched. | the logged-in helper/desktop must read `device.port`/`helper.token`; users get read only (not write, not full). No Everyone/Anonymous/world ACE. The directory is not a data root; it contains only per-boot pointers, and uninstall deletes them. |
| `%LOCALAPPDATA%\Summrise` | per-user profile ACL (Windows default) | desktop window state only; not device data. |

The helper token is readable by `BUILTIN\Users` (authenticated local users) by design: the helper
runs as the logged-in user and must present it, while the persistent install token/identity stay
in the SYSTEM/Administrators-only data root. It is minted per boot and is not a durable product
credential. If the operator later wants per-session/just-in-time delivery instead of a
Users-readable pointer directory, that is a follow-up decision point (see §7).

## 4. Install, upgrade and uninstall behaviour

### Fresh install (no legacy root)

1. Installer copies files and pins the pointer-directory ACL.
2. `summrise-launch --install-service ... --data <install>\data --migrate-from <legacy> ...`:
   `migrate_data_dir` sees the legacy source absent → `NothingToMigrate` (no copy, no error).
3. Launcher seeds the baseline, creates/protects `<install>\data`, mints `<data>\token` if absent,
   writes `data-layout.json`, registers/starts `SummriseLaunch` with the new data root.
4. Installer starts the service and polls `/api/health`; on success it removes nothing (legacy
   absent) and finishes. First-run `--migrate-layout` (flat → versioned) still runs on mode 0
   with `--data <install>\data`.

### Upgrade from an existing 2.2.1/2.2.2 install (`C:\ProgramData\Summrise`)

1. Mode detection and the repair-task sweep happen as before. The repair script now invokes
   `--install-service ... --data <install>\data --migrate-from <legacy>` so a repair during the
   upgrade window is migration-aware.
2. **Probe data**: before `--install-version`, the installer resolves `$R2` = `<install>\data`
   when that directory is non-empty, else the legacy root when present, else `<install>\data`.
   The candidate probe therefore copies the data root the old install is still using.
3. `--install-version` verifies and probes the new version (pointer moved only on success); a
   failure stops before any data or service change.
4. `StopRuntime` stops the service/desktop/helper.
5. New binaries are copied; the pointer directory ACL is pinned earlier (before the stop).
6. `--install-service --data <install>\data --migrate-from <legacy>`:
   - `migrate_data_dir` preflights, stages, copies, verifies, writes the marker and renames the
     staging tree to `<install>\data`; the legacy root is untouched (the backup/rollback copy).
   - Launcher mints/keeps the token in the new root, writes the marker (kept if migration wrote
     it), re-registers the service with `--data <install>\data`, starts it, and requires two
     matching `/api/health` answers for the expected version/pid.
   - On any failure after migration, the launcher stops the service, restores the previous
     registration (`--data <legacy>`), starts it again and rolls back the new target; the legacy
     source was never modified. A fresh install with leftover legacy data deletes the newly
     created service instead.
7. Installer checks the health answer for the new version; **only then** removes the legacy
   `C:\ProgramData\Summrise` and logs whether removal succeeded. If removal fails the new data is
   already serving; the leftover path is named in the setup log (not fatal). Exception: when a
   temporary local mesh broker lives at `<legacy>\broker` (84T canary workaround), the legacy
   root is preserved and logged instead, so the running broker is not deleted (see §7 item 7).
8. Existing installs already on `<install>\data` hit `AlreadyMigrated` (marker present) → no
   copy; legacy is absent or cleaned after health.
9. The public pointer directory is pinned **without `/T`** before the stop; after
   `StopRuntime` the stale per-boot `device.port`/`helper.token` are deleted, so the restarted
   device creates fresh files that inherit the pinned `SYSTEM/Administrators` full and
   `BUILTIN\Users` read+execute ACEs. (`icacls /T` with `/inheritance:r` strips leaf file DACLs;
   rewriting those files would preserve the broken ACL — see §7 item 9.)

### Uninstall

- `uninstall.exe /S` (silent): stops/removes the service, removes program images and the
  per-boot pointer files, **keeps `<install>\data`** (and any legacy leftover).
- Interactive uninstall: asks before deleting `<install>\data`; if a legacy
  `C:\ProgramData\Summrise` leftover is present, asks separately. Data is never deleted without
  a Yes.
- Reinstall to the same root finds the existing data/marker and resumes it. Reinstall to a new
  root with a legacy ProgramData tree migrates that tree into the new root.

### Explicit `--data` / custom installs

The launcher/device/helper explicit-`--data` contracts are unchanged, so tests and non-default
installs keep working. The installer's automatic migration source is the fixed legacy root
`C:\ProgramData\Summrise`; an operator who installed with a custom `--data` and updates manually
should either keep passing `--data <their-root>` or pass `--migrate-from <their-root>` to
`--install-service` (which uses the same copy/verify/rollback transaction). This is called out as
a residual limitation.

## 5. Migration and rollback procedure (implemented)

`summrise_launch::data_layout::migrate_data_dir(source, target, host)` is pure `std` filesystem
logic with an injected `DataMigrationHost` for OS facts (free space, staging-dir DACL), so Linux
tests exercise the same decision code the Windows launcher runs.

1. **Source absent** → `NothingToMigrate`, nothing touched.
2. **Target has a valid `data-layout.json`** → `AlreadyMigrated`, nothing touched (idempotent;
   handles retry after a crash between commit and cleanup).
3. **Target non-empty without a marker** → **refuse**; existing target and source are untouched.
   Never overwrite or merge.
4. **Overlap/type checks**: source must be a directory, target absent/empty, neither inside the
   other. Symlinks and non-file/non-dir entries are refused before any write. Directory nesting is
   capped (64) to avoid loops.
5. **Free-space preflight**: sum source file bytes + 64 KiB margin against
   `GetDiskFreeSpaceExW` on the target volume (tests inject available bytes).
6. **Copy**: unique protected staging sibling; files copied through the launcher's synced
   atomic-copy helper; directories created; marker written (`schema`, `layout`, `migrated_from`,
   timestamp, file/byte counts).
7. **Verify**: both trees are walked again; the staging tree must be exactly the source entries
   plus the marker, every file's size and SHA-256 must match, and file/byte totals must match.
8. **Commit**: an existing empty target directory is removed, then staging is renamed to target
   (same volume, one rename); parent directory is flushed best-effort.
9. **Rollback (`DataMigration::rollback`)**: on a later service/health failure, remove the
   migrated target and recreate an initially empty target directory if one existed before;
   source stays intact. If restoring the legacy service registration itself fails, the migrated
   data is **kept** (not deleted) and both paths are reported for manual recovery, so a failure
   never strands the SCM pointing at removed data.
10. **Legacy cleanup**: only the installer, only after `/api/health` reported the expected
    version healthy, removes the legacy root. Until then it is the rollback/backup copy.

Source (legacy) is never modified or deleted by the migration module; `install()` reports
`NothingToMigrate`, `AlreadyMigrated` or `Migrated` in the setup log and `repair-task.log`.

## 6. Verification

Run on Linux, 2026-12-20, from `/home/zss/summrise-product` (Cargo target dir on `/mnt/build`,
toolchain from `~/.cargo/bin`):

| Command | Result |
|---|---|
| `cargo test --manifest-path device/Cargo.toml -p summrise-launch` | **exit 0** — 183 lib tests (12 new `data_layout` cases), 21 `installer_upgrade` static/argv tests (incl. new migration/default/ACL/uninstall test), 7 versioninfo |
| `cargo test --manifest-path device/Cargo.toml -p summrise-helper` | **exit 0** — 7 new `layout` path-decision tests (helper binary is Windows-only otherwise; layout module compiles/tests on Linux) |
| `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device config::` | **exit 0** — 65 tests |
| `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device helper` | **exit 0** — 12 tests |
| `cd device/desktop-electron && npm run build:js` | **exit 0** (TypeScript rebuild; `main.js` is ignored generated output) |
| `node --test test/device-port.test.mjs` (desktop) | **exit 0** — 7 pass (new `<install>\data`/public-pointer/legacy ordering cases) |
| `node --test test/*.mjs` (desktop) | **exit 0** — 238 pass |
| `WINDRES=/usr/bin/llvm-windres cargo xwin check --manifest-path device/Cargo.toml --target x86_64-pc-windows-msvc -p summrise-helper -p summrise-launch` | **exit 0** (compile check; one pre-existing `local_react_url` dead-code warning in the helper) |
| `WINDRES=/usr/bin/llvm-windres cargo xwin check --manifest-path device/Cargo.toml --target x86_64-pc-windows-msvc -p summrise-device` | **exit 0** (compile check; six pre-existing warnings in `winsys`/`lib.rs`/`group/store.rs`) |
| `cargo fmt --check` on the changed Rust files (`rustfmt --edition 2021 --check ...`) | **exit 0** after formatting |
| `cargo clippy -p summrise-device -p summrise-launch -p summrise-helper --all-targets -- -D warnings` | **exit 0** (`next-phase-20261220/w3-tests/clippy.log`; helper layout is dead-code-allowed on non-Windows because only the Windows helper calls it) |
| `git diff --check` | **exit 0** |

Logs (not committed): `/mnt/build/xwin-data-layout-target` build directory; command outputs are in
the workstream transcript. **`makensis` is not installed on the Linux host** (`which makensis`
empty), so the NSIS script was not compiled here; only the static tests in
`device/launch/tests/installer_upgrade.rs` parse its text.

What the Linux tests prove:

- new default data root = `<install>\data`; launcher `parse_config` default agrees;
- migration copies arbitrary data (including `state.json`, workspace and browser-profile files),
  writes the marker, preserves the legacy source, verifies bytes/tree, is idempotent
  (`AlreadyMigrated`), refuses a non-empty unmarked target, refuses insufficient free space,
  refuses symlinks/overlap, and rolls back to both "absent" and "pre-existing empty" target
  states;
- helper/desktop port discovery order and explicit-data precedence;
- installer text: old probe data resolution, `--migrate-from` on install-service and repair task,
  legacy cleanup after health only, pointer-directory ACL command/position, silent uninstall keeps
  `<install>\data`, interactive prompt names it (and legacy leftovers), pointer files removed on
  uninstall.

## 7. Windows-only / unverified, residual risks, decision points

**Verified on Windows CI / canary (2026-12-20):**

- installer workflow run `50582571702` built `SummriseSetup-2.2.2-canary.exe` with `makensis`
  and ran the full Windows `/S` fresh install (with a seeded legacy marker), same-root reinstall
  and silent uninstall. The new assertions passed: `<install>\data\{state.json,data-layout.json,
  workspace\legacy-marker.txt}`, legacy root removed after health, data ACL excludes
  Users/Everyone, silent uninstall retains `<install>\data` and removes pointer files. The
  workflow now also asserts both pointer files carry `BUILTIN\Users` in their SDDL and
  `device.port` names the serving port (added after the 2.2.2 finding below).
- the first real 9VH 2.2.2 Setup upgrade (2026-12-20 ~14:14 CST) exercised the real SCM
  migration/restart path: legacy root removed, 782 files / 256,125,527 bytes migrated with a
  `data-layout.json` marker, service `RUNNING`, health `2.2.2`, pointer files recreated. It also
  exposed the pointer ACL bug recorded as item 9 below; 2.2.2 was withdrawn and the fix shipped
  in 2.2.3, whose real 9VH/84T rollout evidence is recorded in `docs/RELEASE.md`.
- the real 2.2.3 rollout: 9VH Setup exit 0 at 15:18:48 CST (data root marker retained, legacy
  absent, pointer files created fresh with `BUILTIN\Users:(I)(RX)` and `device.port=18080`); 84T
  Setup exit 0 at 15:24:13 CST (1,666 files / 2,674,514,116 bytes migrated to
  `E:\Program Files\Summrise\data`; legacy root preserved because `broker` existed, then broker
  moved to `E:\SummriseBroker` and the legacy root and duplicate `data\broker` removed; group
  3/3 held). Both data roots' ACLs read back SYSTEM/Administrators only. Logs:
  `2.2.3-release/windows/{9vh,84t}/` and `installer-run-logs/`.
- real `GetDiskFreeSpaceExW`, `summrise_winsec::protect_dir` on the staging directory, `icacls`
  ACL pinning of `C:\ProgramData\SummriseHelper` (SDDL checked in CI/canary);
- Windows lifecycle tests (`cargo test -p summrise-launch --test windows_lifecycle`) execute in
  CI's Windows lifecycle job; they still use explicit temp `--data` paths and do not assert the
  old ProgramData layout (the installer job owns that assertion). A dedicated Windows-only
  migration/rollback lifecycle test remains a follow-up.

**Still not run:** the `--install-service` rollback path on a real Windows machine (service
restore to legacy data; fresh-install service deletion), interactive uninstall MessageBoxes and
directory removal on a real desktop, and a full operator visual/a11y sign-off (`R-6`).

**Residual risks / decision points:**

1. **Post-health legacy deletion is irreversible.** The legacy tree is the rollback copy only
   until the migrated service answers health; after the installer deletes it there is no
   automatic historical backup. Take an external copy of `C:\ProgramData\Summrise` before
   upgrading fleet canaries if a longer retention window is wanted. Decision point: retain a
   compressed backup under `<install>\data` or for one release?
2. **Repair task race.** `SummriseRepair` runs every 5 minutes; during the upgrade window it can
   call `--install-service --migrate-from ...`. The migration is idempotent and refuses
   conflict, and unique staging names avoid two writers clobbering each other, but two concurrent
   `--install-service` runs could still race the SCM/rename. The repair script was already a
   pre-existing upgrade actor; the migration flag removes the worse failure (minting a fresh
   token in the new root before legacy data moved).
3. **Pointer-directory ACL scope.** `helper.token`/`device.port` are read by `BUILTIN\Users` (all
   authenticated local users, read+execute only) because the helper runs as the logged-in user.
   This matches the previous ProgramData inheritance and is per-boot; it is not world-readable
   and not user-writable. Decision point: per-user/just-in-time token delivery if the threat
   model requires it.
4. **Custom `--data` installs** are not auto-detected by the installer (fixed legacy source);
   they must keep passing `--data` or pass an explicit `--migrate-from`.
5. **Legacy left-over after failed cleanup**: logged, not fatal; the new data is serving and the
   operator sees the path. A later install attempt retries removal after health.
6. **Linux hub**: documented OS-specific exception above (out of this write scope).
7. **Canary-only broker under the legacy root.** `docs/OPERATIONS.md` ("2.2.0 canary runtime
   notes") records 84T's temporary local mesh broker living at `C:\ProgramData\Summrise\broker`
   with scheduled task `SummriseLocalBroker`. That directory is inside the legacy data root, so
   the migration copies it to `<install>\data\broker`. The installer's post-health cleanup now
   **preserves the legacy root whenever `${LEGACY_DATA_DIR}\broker` exists** (and logs that
   reason), so a canary upgrade cannot delete the running broker out from under the group mesh.
   After the upgrade, relocate/update the broker task and remove the legacy root deliberately —
   this remains a canary-upgrade step, not a product data-layout change.
8. **Uninstaller program-file cleanup**: pre-existing uninstaller behaviour for `versions/` and
   pointer files is unchanged except pointer files are now removed; data preservation is the W3
   requirement and is tested statically.
9. **Pointer file ACL regression (found on real 9VH 2.2.2 upgrade; fixed in 2.2.3).** The 2.2.2
   installer ran `icacls "$APPDATA\SummriseHelper" /inheritance:r … /T /C`. On leaf files,
   `/inheritance:r` removes inherited ACEs and the `(OI)(CI)` grants do not apply, leaving
   `device.port` and `helper.token` with an empty protected DACL (`O:BAG:SYD:PAI`): even SYSTEM
   was denied. The device rewrote those existing files in place and Windows preserved the empty
   DACL, so a real upgrade left the user helper/desktop unable to read the per-boot pointer. The
   2.2.3 installer pins the directory only and deletes the stale pointer files after
   `StopRuntime` so the restarted device creates fresh inheriting files; CI asserts the pointer
   SDDL contains `BUILTIN\Users` and the port value. 2.2.2 was withdrawn; a manually repaired
   9VH was upgraded through 2.2.3 to verify the fix end to end.

## 8. Follow-ups for the Lead

- `docs/OPERATIONS.md` still describes defaults as `%ProgramData%\Summrise` in several places
  (see hand-off summary); update paths/defaults/upgrade/migration/uninstall/rollback and the
  example commands after this change is integrated.
- Add this document to `docs/README.md` (or the design index) if the Lead's docs pass owns the
  index.
- Run/record: `makensis` build, Windows installer `/S` fresh + upgrade + silent uninstall +
  interactive uninstall, SCM migration/rollback, ACL read-back (`icacls`), and a real Windows
  lifecycle test for `--migrate-from` on a Windows runner before the next candidate ships.
