# Device browser: pack, resolution, and diagnostics

This is the operator/developer reference for the device's `browser.*` capability. The browser runs **on
the device**, not on the hub entry: the Rust device process starts a headless Chromium and drives it over the
Chrome DevTools Protocol (CDP) with a hand-rolled WebSocket/JSON-RPC client — no Playwright or Puppeteer,
no Node runtime. Release notes and the visible-vs-headless default live in
[RELEASE.md](../RELEASE.md) (sections "The browser comes from the installer" and "The browser is
headless unless someone asks to watch").

**Scope of this document:** the supported browser is the installer-bundled pack at
`<install>/browser/current`, launched by the single-process CDP path in
[`browser.rs`](../../device/device/src/capabilities/browser.rs). The product does **not** discover or
fall back to a system Chrome/Edge; an explicitly configured executable is a development/test override
(§4). The optional in-tree broker (`SUMMRISE_BROWSE_BROKER`) is off by default and outside the
supported surface (§7). **Historical: 2.0.42 had a managed-pack-delivery defect on a version
transition; it was fixed in the post-tag 2.0.43 work, and in 2.2.16 the runtime no longer downloads
the pack at all** — see §2–§3.

## 1. Managed pack layout

The supported browser is the product's own pinned Chromium, installed by the setup under the device's
install root:

```
<install>/browser/current/
    chrome-headless-shell.exe     # Windows pack (Chrome for Testing headless shell)
    ...                           # the rest of the unpacked archive
```

`resolve_chrome` reads the pack as `<install>/browser/current` and accepts, in this order of file
names: `chrome-headless-shell.exe`, `chrome.exe`, `chrome-headless-shell`, `chrome`, `Chromium`. The first
existing file wins; both spellings are probed on every platform so the same resolver serves Windows,
Linux, and macOS. When the chosen file is the pinned `chrome-headless-shell.exe`, its size and
SHA-256 are verified against the release pin before launch. The NSIS installer writes the pack with
`SetOutPath "$INSTDIR\browser\current"` and `File /r "${BROWSER_SOURCE}\*"` under
`!ifdef BROWSER_SOURCE` ([`summrise.nsi`](../../device/installer/summrise.nsi)). The installer
preserves `current` across upgrades. Installer CI always passes `BROWSER_SOURCE`, so the release
setup always carries the pack; a pack that is missing or does not match the pin refuses browser
calls with an actionable error (there is no system-browser fallback).

The pack is `chrome-headless-shell`: same Blink/V8 and CDP as full Chrome, no UI. That matters in a
Windows service session, where a regular browser can start and then exit instead of opening its
debugger endpoint.

## 2. Pack provenance and size

The CI installer **always** carries the pack. The workflow's `prepare browser pack` step
([`installer.yml`](../../.github/workflows/installer.yml), `BROWSER_PACK_*`) downloads the pinned zip,
verifies its SHA-256 and **throws on mismatch** (fail closed), extracts `chrome-headless-shell-win64`,
asserts `chrome-headless-shell.exe` exists, and records version/sha/bytes/path as a build-manifest line.
The real makensis call passes the extracted directory as `-DBROWSER_SOURCE`.

| Item | Value |
|---|---|
| Binary | Chrome for Testing `chrome-headless-shell`, Win64 |
| Version | `158.0.8120.0` |
| Source zip | `https://registry.npmmirror.com/-/binary/chrome-for-testing/158.0.8120.0/win64/chrome-headless-shell-win64.zip` |
| SHA-256 | `1bdd1b02c008e69d8fdf013a2832fb0ff637a96f4b18e58f46a7ae07b28cc736` |

**Size consequence:** **historical (0.3.254)** figures: 100,152,244 B with the pack versus ~6.8 MB
without; about 326 MB installed. **Current (2.0.42 measured)** figures, from the
2.0.42 release notes (git history only) and the published asset list: pack zip
**129,166,143 B**, setup `SummriseSetup-2.0.42-canary.exe` **187,174,165 B**, pack executable
**224,965,632 B** (~225 MB). Budget roughly +129 MB of zip / +225 MB of exe over a packless build.
Chrome for Testing is Chrome-branded and used for the internal canary; a public distribution should
substitute a redistributable Chromium build. The runtime contract does not change — a headless
Chromium with CDP under `browser/current`.

**Current (2.2.16) pack delivery: the installer carries it; the runtime only verifies.** The pin in
[`browser_pack.rs`](../../device/device/src/update/browser_pack.rs) carries the version, the zip
digest/size (build-time and offline helper) and the executable digest/size (the installed tree). The
old runtime download is gone: the pin has no URL and `BrowserPackFetcher` is a refusing stub with no
HTTP client. The Unix `scripts/install-browser-pack.sh` and the offline
`install_verified_browser_pack` helper remain for a locally supplied archive; nothing on the runtime
path calls them. A missing or mismatched pack is recorded as `browser_pack.delivery` with outcome
`missing` and is never fetched or silently treated as present.

The P0 pack pipeline landed on `main` as `2094257e` (`build(installer): always carry the pinned
headless-shell browser pack`); the local build/hash/unzip dry run and the fail-closed check were
recorded in the removed local scratch notes (deleted 2026-12-17).

**Pre-release rehearsal:** run [`scripts/rehearse-browser-pack.sh`](../../scripts/rehearse-browser-pack.sh)
on the build host before cutting a release. It re-checks the three `BROWSER_PACK_*` pins against
`installer.yml`, downloads the pinned zip with `curl -fL`, fails closed on a SHA-256 mismatch, extracts
it and asserts `chrome-headless-shell.exe` exists and is larger than 200 MiB; the summary prints the
sha, zip bytes, exe bytes and version dir. Use `--skip-download <zip>` to rerun the same checks offline
against a local copy of the pinned zip. All temporary files, including the download, are removed by an
EXIT trap. This rehearses CI rather than replacing it: it catches pin drift and a bad archive before
the installer is built.

## 3. Install paths

### CI-built installer (the supported path)

Run the channel-qualified setup as an administrator, for example:

```text
SummriseSetup-2.2.16-canary.exe /S /D=C:\SummriseInstall
```

The example names the current 2.2.16 canary asset; install whatever `release-canary.json` names
when you run this. **Every CI-built setup is the clean-machine story:** the pack is already inside the
installer's LZMA payload, so no separate browser download or system Chrome is required. Verify after
install that `C:\SummriseInstall\browser\current\chrome-headless-shell.exe` exists and that the
device answers `/api/health`.

### Unix / hand-seeded pack

The repository ships [`scripts/install-browser-pack.sh`](../../scripts/install-browser-pack.sh) for a
Linux/macOS device or a developer machine:

```bash
scripts/install-browser-pack.sh \
  --archive /path/to/chrome-headless-shell-linux64.zip \
  --install-dir /opt/summrise
```

It requires an absolute `--install-dir` and `unzip`, unpacks into a temporary directory first (a
truncated download must not destroy the working pack), prefers `chrome-headless-shell` over `chrome`,
`chmod +x` the executable, replaces `<install-dir>/browser/current`, and prints a
`BROWSER_PACK_INSTALLED path=... executable=... size=...` line. **The script does not verify the
archive's hash** — check it yourself against the pin in §2 before installing. On Windows, a hand-seeded
pack is simply the extracted directory placed at `<install>\browser\current`.

A setup built by hand without `BROWSER_SOURCE` is still small, but it carries no pack; browser
calls then refuse with the missing-pack error until a pack is seeded at `<install>/browser/current`.
That is a developer's own-machine path, not a supported clean-machine install; there is no
system-browser fallback.

### Runtime verification of the pack

The update payload carries only the signed device exe and sidecar; `<install>/browser/current` is
delivered by the installer and preserved across updates. The device checks it twice, and **neither
check downloads anything**:

1. **After a release is verified and staged**, the device checks the installed pack: it hashes the
   executable and compares both size and SHA-256 with the pin. A match means `Present`, including
   packs a setup installed years ago.
2. **On every service start** — the first one under a new version — the same check runs once,
   unconditionally, as a detached task. A sha match is `Present`; a missing or wrong pack is
   `Missing(reason)`. This is the post-swap guarantee: staging's answer is only a snapshot, so the
   start check re-verifies and audits what the new version actually booted with. It does not block
   serving, and the event can appear minutes after the start.

Each audited attempt appends one `browser_pack.delivery` row to `<data>/events.jsonl` (inside the
same tail the panel shows; an append failure is logged on stderr and does not stop the check), for
example:

```json
{"event":"browser_pack.delivery","ts_ms":1796...,"version":"2.2.16","pack_version":"158.0.8120.0","exe_sha256":"b61a280f...","outcome":"present","reason":null,"reason_kind":"none","run_id":null}
```

`outcome` is `present` or `missing`; a missing pack persists its reason with
`reason_kind: "pack_delivery"`. This is **not** a `/api/health` field (§5); it is an update-path
audit row. A `browser.*` call on a missing/mismatched pack answers `browser_pack_missing` /
`PackInvalid` with the same reason and an actionable message.

**Historical (2.0.42 / 2.0.43):** the 2.0.41→2.0.42 transition on `DESKTOP-84T3LIN` changed the
version while the pack stayed missing and wrote no delivery row (PB-1/PB-2); post-tag work added the
start re-check and the delivery row above. Those releases tried to re-download the pack from the
pinned mirror; 2.2.16 removed that download, so a missing pack is now a hard, audited refusal rather
than a heal-from-network attempt.

The in-service start check ([`main.rs`](../../device/device/src/main.rs)) and the start path in
[`serve/startup.rs`](../../device/device/src/serve/startup.rs) both run the verification; hashing
the ~225 MB executable occupies a runtime worker for seconds, with zero network traffic. The offline
`install_verified_browser_pack` helper still verifies a locally supplied archive before staging it,
for tests and hand-seeded installs only.

## 4. Resolution order

`resolve_chrome` picks exactly one executable, in this order:

1. **An explicitly configured executable** — `SUMMRISE_CHROME` or `SUMMRISE_BROWSER_PATH` — but only
   when it names an existing file. A stale value falls through, so an operator's shell variable cannot
   hide the managed pack.
2. **The managed pack** at `<install>/browser/current` (when the device knows its install root). The
   pinned `chrome-headless-shell.exe` is size- and SHA-256-verified before launch.

There is no step 3. The product never searches `/usr/bin`, `Program Files`, the registry or `PATH`
for Chrome/Edge/Chromium. Conventional installs are used only by test builds and by the Windows
lifecycle lane, which resolves one itself and passes it to the launcher as `SUMMRISE_CHROME` (§3).
The broker shares this resolver; `SUMMRISE_BROWSE_ALLOW_SYSTEM_BROWSER` no longer exists.

### `SUMMRISE_CHROME` semantics

It is a development/test override (and the visible-browser configuration) holding the **full path to
the executable** (not a directory, not an argument string). It wins over the managed pack only if the
file exists; otherwise resolution silently continues to the pack. It is read from the process
environment **at process start**, and it is not an allowlist or a production configuration mechanism.
`SUMMRISE_BROWSER_PATH` is the equivalent spelling read after it.

To try a different executable on a Windows device, set the machine environment variable outside the
product and restart the launcher through the native ops runner, for example from an elevated prompt:

```text
setx /M SUMMRISE_CHROME "C:\Chromium\chrome-win\chrome.exe"
summrise-ops service stop --name SummriseLaunch
summrise-ops service start --name SummriseLaunch
```

Two measured traps:

* The service is **`SummriseLaunch`**, not `SummriseDevice`. Stopping the wrong name is a silent no-op and
  looks like "the variable did not take".
* The **launcher must be restarted**: it spawns the app, and the child inherits the launcher's
  environment. Restarting only the app re-reads nothing.

`SUMMRISE_BROWSER_VISIBLE=1` is a separate switch: any value except `0` asks for a visible browser in the
operator's session. Visible mode needs an explicit executable (`SUMMRISE_CHROME` or
`SUMMRISE_BROWSER_PATH`); the helper refuses clearly without one and the capability falls back to the
managed headless browser. The default stays headless.

## 5. Health and failure classes

`/api/health` carries a `browse` block:
`{"browse":{"mode":"off","state":"off","pid":null,"rss_mb":null,"contexts":0,"pages":0,"last_error":null}}`
— the fields are null/zero when the broker is off (the default; §7). It reports the capability
surface, not success: health still answers `ok` for the device process even when a browser call will
fail. Diagnose a browse failure by making a browser tool call (e.g. `browser.open`) and reading the
typed error that comes back; the tool's error text is the rendered `BrowserError` from
[`browser.rs`](../../device/device/src/capabilities/browser.rs).

| Class | What it means | Error text |
|---|---|---|
| `ChromeNotFound` | No managed pack is installed under `<install>/browser/current` and no explicit `SUMMRISE_CHROME` / `SUMMRISE_BROWSER_PATH` names an existing file. | `the managed browser pack is missing: no browser executable under <install>/browser/current. The release installer bundles it, so reinstall Summrise; for development, set SUMMRISE_CHROME to an explicit executable` |
| `PackInvalid { reason }` | The managed pack exists but its pinned executable's size/SHA-256 does not match the release pin. | `the managed browser pack does not match the pinned release: <reason>. Reinstall Summrise; the installer bundles <install>/browser/current` |
| `Spawn { path, message }` | The executable exists but the OS could not start it. | `cannot start <path>: <message>` |
| `Launch` (**start failed**) | The process started but did not open its CDP debugger endpoint within the readiness window (also covers a debugger port taken between selection and bind, retried a bounded number of times). | `the browser did not start: <message>` |
| `Timeout` / `Protocol` / `WebSocket` / `Http` / `Screenshot` / `Io` | The browser answered incorrectly or the command/profile failed after a successful start. | `... did not answer within ... ms`, `... failed: ...`, etc. |

**Windows service-session Edge 1002 (historical).** Measured on `DESKTOP-14RJCR8`: Edge 156 exits
**1002** when a SYSTEM service launches it headless, even with `--no-sandbox`, while the managed
headless shell answers immediately. This is why the product does not treat a system browser as a
fallback: an installed Edge is not a working service-session browser. A `Launch` /
**"browser did not start"** for an explicitly configured executable is not `ChromeNotFound`; the
remedy is to let the installer place the managed pack.

**Linux sandbox abort.** A Chrome that dies with `SIGABRT` and
`FATAL:sandbox/linux/services/credentials.cc` never reached CDP: the host gave it neither an
unprivileged user namespace nor a usable sandbox helper (Ubuntu 24.04 restricts unprivileged
namespaces through AppArmor). `SUMMRISE_CHROME_NO_SANDBOX=1` (any value except `0`) launches it with
`--no-sandbox`; the default stays sandboxed, and dropping the sandbox lowers the browser's isolation,
so set it only where you trust the pages the browser visits.

Triage order:

1. Confirm the install root and that `browser/current/chrome-headless-shell.exe` exists and matches
   the pin (§1).
2. Confirm `SUMMRISE_CHROME` / `SUMMRISE_BROWSER_PATH` is not set at **Machine** level to a
   stale/unsuitable executable; restart `SummriseLaunch` through `summrise-ops service stop|start`
   after any change (§4).
3. Call a browser tool and read the class from its error text; `ChromeNotFound`/`PackInvalid` means
   install or repair the pack, "did not start" means the chosen binary cannot serve CDP from the
   service session.
4. Check the device's process tree and logs for a browser child that exited; clean-profile/retry logic
   already handles a port race and stale profile locks boundedly.

## 6. Without a pack: refusal and clean-machine recommendation

There is no system-browser fallback. A setup without a pack (or an install whose
`<install>/browser/current` is missing/corrupt) refuses browser calls with `ChromeNotFound` /
`PackInvalid`, records a `missing` delivery row, and leaves the rest of the device serving. A
developer's own-machine path is to point `SUMMRISE_CHROME` at an explicit executable (§4); that is
never a clean-machine install.

**Recommendation:** deploy the CI-built installer (pack always bundled), keep `<install>/browser/current`
intact across upgrades, leave `SUMMRISE_CHROME` unset in production, and treat a missing pack as an
install defect. For an offline or Unix device, seed the pack with
`scripts/install-browser-pack.sh` after verifying the archive hash.

## 7. Optional in-tree broker — off by default, not the supported surface

The repository also carries a broker supervisor (`device/device/src/capabilities/browser/broker/`)
selected by `SUMMRISE_BROWSE_BROKER`: absent or any value other than `shadow`/`on` means `off`, and
the supported product path in §1–§6 is the direct single-process capability. The broker is in-tree
and shares the managed-pack resolver (no system-browser override), but it is not part of the
supported operator surface:

* The broker has its own health block (`mode`, `state`, `pid`, `rss_mb`, `contexts`, `pages`,
  `last_error`); `/api/health` always carries that object, with null/zero values when the broker is
  off. It reports the capability surface, not success.
* A per-boot loopback token (`SUMMRISE_BROWSE_TOKEN`) is passed in the environment, never in argv.
* Layered routing (`browse.fetch` / `browse.read` / session tools / `browse.attach`) with a11y
  snapshots as the default response was never merged (it sat in an isolated worktree, flag default
  `off`); the direct capability is the shipped behaviour.

The design note lived in the removed local scratch tree (deleted 2026-12-17).
