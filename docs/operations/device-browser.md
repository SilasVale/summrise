# Device browser: pack, discovery, and diagnostics

This is the operator/developer reference for the device's `browser.*` capability. The browser runs **on
the device**, not on the hub entry: the Rust device process starts a headless Chromium and drives it over the
Chrome DevTools Protocol (CDP) with a hand-rolled WebSocket/JSON-RPC client — no Playwright or Puppeteer,
no Node runtime. Release notes and the visible-vs-headless default live in
[RELEASE.md](../RELEASE.md) (sections "The browser comes from the installer" and "The browser is
headless unless someone asks to watch").

**Scope of this document:** what ships today is the installer-bundled browser pack plus the single-process
CDP path in [`browser.rs`](../../device/device/src/capabilities/browser.rs). The separate Rust broker /
sidecar lifecycle work is **PENDING — not shipped** (see the last section). Do not plan operations around
it yet. **Historical: 2.0.42 had a managed-pack-delivery defect on a version transition; it was
fixed in the post-tag 2.0.43 work, so current releases are not affected** — see §3 (PB-1/PB-2).

## 1. Managed pack layout

The supported browser is the product's own pinned Chromium, installed by the setup under the device's
install root:

```
<install>/browser/current/
    chrome-headless-shell.exe     # Windows pack (Chrome for Testing headless shell)
    ...                           # the rest of the unpacked archive
```

`discover_chrome` resolves the pack as `<install>/browser/current` and accepts, in this order of file
names: `chrome-headless-shell.exe`, `chrome.exe`, `chrome-headless-shell`, `chrome`, `Chromium`. The first
existing file wins; both spellings are probed on every platform so the same resolver serves Windows,
Linux, and macOS. The NSIS installer writes the pack with `SetOutPath "$INSTDIR\browser\current"` and
`File /r "${BROWSER_SOURCE}\*"` under `!ifdef BROWSER_SOURCE`
([`summrise.nsi`](../../device/installer/summrise.nsi)). The installer preserves `current` across
upgrades; a missing pack is a fallback, not a fatal install error.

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
without; about 326 MB installed. **Current (2.0.42)** figures, from the
[2.0.42 release notes](../release-notes-2026-12-05-2.0.42.md) and the published asset list: pack zip
**129,166,143 B**, setup `SummriseSetup-2.0.42-canary.exe` **187,174,165 B**, pack executable
**224,965,632 B** (~225 MB). Budget roughly +129 MB of zip / +225 MB of exe over a packless build.
Chrome for Testing is Chrome-branded and used for the internal canary; a public distribution should
substitute a redistributable Chromium build. The runtime contract does not change — a headless
Chromium with CDP under `browser/current`.

The P0 pack pipeline landed on `main` as `2094257e` (`build(installer): always carry the pinned
headless-shell browser pack`); the local build/hash/unzip dry run and the fail-closed check are recorded
in `.superpowers/sdd/round36-release/browser-pack-pipeline.md` and
`integrate-browser-pack.md` in the working tree.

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

```powershell
SummriseSetup-2.0.42-canary.exe /S /D=C:\SummriseInstall
```

The example names the current 2.0.42 canary asset; install whatever `release-canary.json` names
when you run this. The 0.3.254 example in earlier revisions was historical.
Every CI-built setup is the clean-machine story: the pack is already inside the installer's LZMA
payload, so no separate browser download or system Chrome is required. Verify after install that
`C:\SummriseInstall\browser\current\chrome-headless-shell.exe` exists and that the device answers
`/api/health`.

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

A setup built by hand without `BROWSER_SOURCE` is still small and still works, but it falls back to a
system browser (§4–§7). That is a developer's own-machine path, not a supported clean-machine install.

### Auto-update delivery of the pack

> **Known defect in 2.0.42: managed pack delivery on a version transition fails; fixed only in
> post-tag 2.0.43 work.** In the real 2.0.41→2.0.42 test on `DESKTOP-84T3LIN` the version changed but
> the pack stayed missing and no delivery event was written. Do not expect a 2.0.42 device to heal a
> missing pack after an update; restore the pack by hand or reinstall the pack-carrying setup. These
> are PB-1 (delivery fails) and PB-2 (the failure is not durable in `<data>/events.jsonl`).

The update payload itself is unchanged: it still carries only the signed device exe and sidecar. Since
2.0.40 the **setup** bundles the pack, but a 2.0.37→2.0.40 **auto-update** only replaced exe/json, so
`<install>\browser\current` never appeared and the device reported `browser_pack_missing`. The
staging-time check below (option B, chosen over putting a 129 MB zip in every update payload) is what
2.0.42 runs — it is **not** sufficient on a version transition:

1. After a release is verified and staged, the device checks `<install>/browser/current`. It hashes
   the installed executable and compares both size and SHA-256 with the pin. A match means
   `Present` — **no download**, including packs that a setup installed years ago.
2. Only when the pack is missing or wrong does the device fetch the pack as its own asset. The URL,
   zip SHA-256, zip size, executable name, executable SHA-256 and executable size are compile-time
   pins in [`update.rs`](../../device/device/src/update.rs), kept identical to the `BROWSER_PACK_*`
   pins in [`installer.yml`](../../.github/workflows/installer.yml) and the rehearsal script. The GET
   is bounded by the pinned zip size; an overlong body is refused while it is read. The pinned
   registry may redirect to its CDN on another **https** host (the digest gate, not the host, is the
   trust boundary); a scheme downgrade or a chain over the configured cap is refused. This cross-host
   redirect allowance is **2.0.43, not shipped in 2.0.42** — see the 2.0.42 release notes (~line 85);
   in 2.0.42 a cross-host CDN redirect was still refused.
3. The device refuses the whole pack on a size or SHA-256 mismatch, unpacks it under a temporary
   sibling (rejecting path traversal), re-verifies the extracted executable's digest, and renames it
   into `browser/current`. An existing `current` is moved aside first and moved back if the new tree
   cannot be put in place. There is no half-installed pack at any point.
4. A download or disk failure is reported as `Missing(<reason>)`, not silently as success. The
   staged/updated device executable is still installed, and the previous browser tree is preserved.
   An offline device with a correct pack is unaffected; an offline device with no pack keeps working
   with whatever system browser discovery finds (§4), and the reason says the download failed.
5. **2.0.43, not shipped in 2.0.42 — the post-swap / start-recheck.** Staging's answer is only a
   snapshot: in the measured 2.0.42 transition the 23:09 check saw a correct pack (`Present`, no
   download), the pack was moved away at 23:27, and the 23:32 launcher swap left the new version with
   no pack and no delivery event. **In 2.0.42 there is no re-check after the swap.** The post-tag
   (2.0.43) work adds: **every service start — the first one under a new version — re-runs the same
   check once, unconditionally** (one exception: if `BrowserPackFetcher::new` cannot build the
   transport client, the start logs that on stderr and no check runs). It is idempotent: a sha match
   is still `Present` with no download; a missing or wrong pack is fetched and verified exactly as at
   staging. Staging's call remains an early heal; the 2.0.43 start call guarantees only that the
   delivery decision is re-checked and audited, not that a pack is on disk. The task is a detached
   spawn, not awaited: an offline device with a missing pack ends as `Missing`, and the event can
   appear minutes after the start. **None of this paragraph describes shipping 2.0.42 behavior.**

**2.0.43, not shipped in 2.0.42:** each audited attempt appends one `browser_pack.delivery` row to
`<data>/events.jsonl` (inside the same tail the panel shows; an append failure is logged on stderr
and does not stop the check), for example:

```json
{"event":"browser_pack.delivery","ts_ms":1796...,"version":"2.0.43","pack_version":"158.0.8120.0","exe_sha256":"b61a280f...","outcome":"installed","reason":null,"reason_kind":"none","run_id":null}
```

`outcome` is `present`, `installed` or `missing`; a `Missing(<reason>)` is persisted in `reason`
with `reason_kind: "pack_delivery"`, never only on service stderr. **Known defect PB-2 in 2.0.42:**
no `browser_pack.delivery` row is written at all, so the failure is invisible in
`<data>/events.jsonl`; on 2.0.42 the `summrise-device: managed browser pack: ...` stderr line is the
only trace. This is **not** a `/api/health` field (§5); it is an update-path audit row.

**Verification of a real transition (2.0.43, not shipped in 2.0.42)** must assert all three, not just
the version: (i) `current.txt`
and `previous.txt` show the new and old versions; (ii) `<install>\browser\current\chrome-headless-shell.exe`
exists and its SHA-256 equals the pinned `exe_sha256`; (iii) `events.jsonl` has a `browser_pack.delivery`
row for the new `version` whose `ts_ms` is not earlier than `state.json`'s `service.startedAt`
(converted to ms), whose outcome is `present` or `installed`, and whose `exe_sha256` equals
`b61a280fd7c690eb5d1d7f28bde3473ea1286c4657e96c5696aabafda94be665`; and **no** `missing` row for
that version at or after that start. A `browser_pack_missing` observation is an `ApiError` code
from a `browser.*` call ([`broker.rs`](../../device/device/src/browse/broker.rs)), not a numeric
field named `browser_pack_missing=1`. Missing any one assertion is a FAIL. **On 2.0.42 this
verification FAILS:** the version changes but the pack stays missing (PB-1) and no
`browser_pack.delivery` row exists (PB-2).

Operating constraints: the write stays under the install root, so it needs the same ACL as exe
staging — no elevation, no user profile, no registry. Peak transient disk use is the pinned 129 MB
zip plus the unpacked tree (~326 MB) while the old `current` is still present; a full disk is a
fail-closed write error with the old tree intact. `UpdateConfig::deliver_browser_pack` gates the
fetch so explicit-key/mock update paths do not contact the pack host; the device's production paths
enable it.

**Hidden costs of the 2.0.43 start re-check (not shipped in 2.0.42).**
`browser_pack_matches` reads the whole ~225 MB pinned
executable and hashes it on every start ([`update.rs`](../../device/device/src/update.rs)), occupying
one runtime worker for seconds. With an intact pack there is zero network traffic. With a missing
pack the detached task may spend up to the 10-minute `DEFAULT_TOTAL_TIMEOUT` (10 s connect) fetching;
serving is not blocked, but the delivery event can lag — possibly past a quick restart — and the
task is cancelled if the process exits first. The in-service start check
([`main.rs`](../../device/device/src/main.rs)) also enables `deliver_browser_pack`, so if it finds a
new release at the same moment both paths may install the same pack concurrently (unique temporary
directories, no mutex between them).

## 4. Discovery order

`discover_chrome` picks exactly one executable, in this order:

1. **`SUMMRISE_CHROME`**, but only when it names an existing file. A stale value falls through, so an
   operator's shell variable cannot hide an installed browser.
2. **The managed pack** at `<install>/browser/current` (when the device knows its install root).
3. **System candidates**, first existing file wins:

   - Linux: `/usr/bin/google-chrome`, `/usr/bin/google-chrome-stable`, `/usr/bin/chromium`,
     `/usr/bin/chromium-browser`, `/snap/bin/chromium`
   - macOS: `/Applications/Google Chrome.app/Contents/MacOS/Google Chrome`,
     `/Applications/Chromium.app/Contents/MacOS/Chromium`
   - Windows: `C:\Program Files\Google\Chrome\Application\chrome.exe`,
     `C:\Program Files (x86)\Google\Chrome\Application\chrome.exe`,
     `C:\Program Files\Microsoft\Edge\Application\msedge.exe`,
     `C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe`

All candidate paths are listed for all platforms; a path for another OS simply costs one `is_file`.
Edge is a candidate because it is Chromium (same flags and CDP) and Windows 11 ships it without Chrome —
a machine with only Edge used to answer `ChromeNotFound`, which was a missing *candidate*, not a missing
browser.

### `SUMMRISE_CHROME` semantics

It is a development override holding the **full path to the executable** (not a directory, not an
argument string). It wins over the managed pack only if the file exists; otherwise discovery silently
continues to the pack and system candidates. It is read from the process environment **at process
start**, and it is not an allowlist or a production configuration mechanism.

```powershell
# on the device, as an administrator
[Environment]::SetEnvironmentVariable('SUMMRISE_CHROME', 'C:\Chromium\chrome-win\chrome.exe', 'Machine')
sc stop SummriseLaunch
sc start SummriseLaunch
```

Two measured traps:

* The service is **`SummriseLaunch`**, not `SummriseDevice`. Stopping the wrong name is a silent no-op and
  looks like "the variable did not take".
* The **launcher must be restarted**: it spawns the app, and the child inherits the launcher's
  environment. Restarting only the app re-reads nothing.

`SUMMRISE_BROWSER_VISIBLE=1` is a separate switch: any value except `0` asks for a visible browser in the
operator's session and falls back to headless if the helper cannot start it. The default stays headless.

## 5. Health and failure classes

The shipped 2.0.42 build **does** have a minimal `browse` block in `/api/health`:
`{"browse":{"mode":"off","state":"off","pid":null,"rss_mb":null,"contexts":0,"pages":0,"last_error":null}}`
— the fields are null/zero when the broker is off. It reports the capability surface, not success:
health still answers `ok` for the device process even when a browser call will fail. The full
sidecar/context/takeover surface is **PENDING** (§7). Diagnose a browse failure by making a browser
tool call (e.g. `browser.open`) and reading the typed error that comes back; the tool's error text is
the rendered `BrowserError` from [`browser.rs`](../../device/device/src/capabilities/browser.rs).

| Class | What it means | Error text |
|---|---|---|
| `ChromeNotFound` | Neither `SUMMRISE_CHROME` nor any conventional path named an existing executable. The pack is missing *and* there is no system browser. | `no Chrome, Chromium or Edge was found; install one or set SUMMRISE_CHROME to its executable` |
| `Spawn { path, message }` | The executable exists but the OS could not start it. | `cannot start <path>: <message>` |
| `Launch` (**start failed**) | The process started but did not open its CDP debugger endpoint within the readiness window (also covers a debugger port taken between selection and bind, retried a bounded number of times). | `the browser did not start: <message>` |
| `Timeout` / `Protocol` / `WebSocket` / `Http` / `Screenshot` / `Io` | The browser answered incorrectly or the command/profile failed after a successful start. | `... did not answer within ... ms`, `... failed: ...`, etc. |

**Windows service-session Edge 1002.** Measured on `DESKTOP-14RJCR8`: Edge 156 exits **1002** when a
SYSTEM service launches it headless, even with `--no-sandbox`, while the managed headless shell answers
immediately. This is a `Launch` / **"browser did not start"** case, **not** `ChromeNotFound` — the
executable was found. The remedy is to install the CI-built pack (or seed `<install>/browser/current`),
not to keep pointing `SUMMRISE_CHROME` at Edge and adding flags.

**Linux sandbox abort.** A Chrome that dies with `SIGABRT` and
`FATAL:sandbox/linux/services/credentials.cc` never reached CDP: the host gave it neither an
unprivileged user namespace nor a usable sandbox helper (Ubuntu 24.04 restricts unprivileged
namespaces through AppArmor). `SUMMRISE_CHROME_NO_SANDBOX=1` (any value except `0`) launches it with
`--no-sandbox`; the default stays sandboxed, and dropping the sandbox lowers the browser's isolation,
so set it only where you trust the pages the browser visits.

Triage order:

1. Confirm the install root and that `browser/current/<executable>` exists (§1).
2. Confirm `SUMMRISE_CHROME` is not set at **Machine** level to a stale/unsuitable executable; restart
   `SummriseLaunch` after any change (§4).
3. Call a browser tool and read the class from its error text; `ChromeNotFound` means provision a pack,
   "did not start" means the chosen binary cannot serve CDP from the service session.
4. Check the device's process tree and logs for a browser child that exited; clean-profile/retry logic
   already handles a port race and stale profile locks boundedly.

## 6. Without a pack: fallback and clean-machine recommendation

A packless (hand-built) setup discovers a system Chrome, then Chromium, then Edge; with
`SUMMRISE_CHROME` set, that override wins. This path works on a developer's desktop with a usable Chrome
and is convenient for debugging, but it is **not** the clean-machine story: on a Windows device whose
only browser is Edge, a SYSTEM service gets exit 1002 and `browser did not start` instead of a working
capability.

**Recommendation:** deploy the CI-built installer (pack always bundled), keep `<install>/browser/current`
intact across upgrades, leave `SUMMRISE_CHROME` unset in production, and treat a missing pack as an
install defect rather than relying on whatever browser happens to be on the machine. For an offline or
Unix device, seed the pack with `scripts/install-browser-pack.sh` after verifying the archive hash.

## 7. PENDING — not shipped

The following are **proposals / in-flight work only**; none of it is available in the shipped build, and
this document does not claim operational support for it:

* A separate Rust `summrise-browse` broker sidecar that owns browser lifecycle and gives each MCP
  session its own `BrowserContext` on one long-lived headless shell, with idle (60 s) and hard (15 min)
  deadlines, a 1 GB OS-enforced limit (Windows Job Object / Linux cgroup v2), one crash restart, and a
  per-boot loopback token (`SUMMRISE_BROWSE_BROKER` / `SUMMRISE_BROWSE_TOKEN`).
* The **full** browse surface beyond the shipped minimal block: live `state`, `pid`, `rss_mb`,
  `contexts`, `pages`, `last_error` values (`/api/health` ships null/zero values when the broker is
  off), plus `browser_pack_missing` / `browse_*` journal diagnostics and sidecar-owned context
  takeover.
* Layered routing (`browse.fetch` / `browse.read` / session tools / `browse.attach`) with a11y snapshots
  as the default response.

The design is in `.superpowers/sdd/round36-release/browse-design-v2.md`; the adapter implementation
exists in an isolated worktree (`0fa009f`, flag default `off`, not on `main`). Until it lands, the
shipped behavior is the one described in §1–§6.
