# PowerShell-free runtime and native Windows operations (v2.2.16)

**Status:** v2.2.16 design and implementation record, carried into v2.2.17. Phase 3 (the test-probe
migration and legacy 9VH console-kit retirement) started in v2.2.17; see §9.10. The operator required (2026-12-28) that the
Summrise product not depend on Windows' built-in PowerShell and that this design be part of
v2.2.16; on the scope question the operator chose **B** — implement Phase 1 (product runtime) and
Phase 2 (release/operator scripts) in v2.2.16 before publishing. **Both phases are implemented in
this release; §9 records what landed, how it was verified and what remains.** The line-level audit
behind the tables is in the release evidence (`audit-product-runtime.md`,
`audit-ops-scripts.md`). The runtime/launcher/helper/desktop/installer/task code never starts
`powershell.exe`, `pwsh.exe`, `cmd.exe`, `schtasks`, `sc`, `icacls`, `taskkill`, `tasklist`,
`findstr` or `curl.exe`, and no `.cmd`/`.ps1` runner is written; `scripts/check-no-command-host.mjs`
enforces that in CI. Build-stage tools, CI runner steps, caller-requested programs and the Windows
test harness (not shipped) are outside the boundary (§1, §8).

## 1. Scope: what "external" means

The operator's boundary is narrower than "nothing third-party": the product must not depend on
**Windows-provided command-line programs it shells out to**, PowerShell first, and not on
runtime downloads or a browser installed on the machine. Build-time tools (cargo, Node/npm, tar,
zip, NSIS, `signtool`, the build-time Chrome download) are explicitly out of scope.

**The rule for the installed product.** Summrise-owned runtime, launcher, helper, desktop,
installer and scheduled-task code never starts a Windows-provided command host or utility to do
its own work: `powershell.exe`, `pwsh.exe`, `cmd.exe`, `schtasks`, `sc`, `icacls`, `taskkill`,
`tasklist`, `findstr`, `curl.exe`, or the like. It calls Win32/COM/SCM/Cert/WinTrust/Job
Object/WinHTTP APIs in process, or starts a Summrise binary. No `.cmd` or `.ps1` runner is
installed or invoked by the product.

**What is not a dependency.**

- Programs the caller asks to run: `runs.exec` (`command`/`args`, and `shell:true` as an explicit
  shell-line opt-in), `terminal.create` with a caller- or operator-chosen shell, plugins installed
  by the operator, SSH/serial targets. Those are the capability's input, not an implementation
  detail; the product does not choose them.
- Components the product ships: Electron (Chromium + Node) for the desktop shell, our
  `summrise-helper.exe`/`summrise-launch.exe`/`summrise-device.exe`, and the pinned
  `chrome-headless-shell` pack. They are bundled and signed with the product.
- Windows itself: Win32 APIs compiled/linked into our binaries are the platform, not an external
  program.

## 2. Audit

### 2.1 Installed product: Windows programs it runs today

| Where (`device/...`) | What runs | Default path? | Replacement |
|---|---|---|---|
| `device/device/src/repair_task.rs:250-286` | `powershell.exe -EncodedCommand` for `SummriseRepair` health; `schtasks` query/create for the task | Yes — every start and `host.facts` | Task Scheduler COM (`ITaskService`/`IRegisteredTask`); one shared task module |
| `device/launch/src/win/repair.rs:16`; `device/launch/src/repair_task.rs:59-90`; `win/supervise.rs:34,71`; `win/commands.rs:101,203` | `schtasks` query/create of the same task from the launcher | Yes — service start, update apply | Same task module; expected action is the native runner |
| `device/installer/summrise.nsi:462-503,495` | Writes `repair.cmd` (`cmd` + `find` + `sc.exe` + `--install-service`) and registers it with `schtasks` | Yes — install/upgrade | Remove the script; task action is `summrise-ops.exe repair …`; Task Scheduler API |
| `device/installer/summrise.nsi:1062-1093` | Writes/runs `start-shell.cmd` via `schtasks` | Install start-shell step | Task action is `summrise-launch.exe --start-shell --install …`; no shim |
| `device/installer/summrise.nsi:185,336-351,391-395,543-572,1164-1168,1210-1225` | `schtasks` create/run/query/delete for relay, dormant and legacy tasks | Yes — install/uninstall | Task Scheduler API through `summrise-ops` |
| `device/installer/summrise.nsi:245,255,313,879`; `device/installer/runtime-stop.nsh:15,20,48` | `cmd /c sc.exe query … | findstr`, `sc.exe start/stop/query` | Yes — install, relay, stop, uninstall | SCM API (`OpenSCManager`/`QueryServiceStatusEx`/`StartService`/`ControlService`) |
| `device/installer/summrise.nsi:602,754` | `icacls.exe` helper-pointer and desktop ACLs | Yes | Win32 ACL via `summrise-winsec` |
| `device/installer/summrise.nsi:914` | `curl.exe -sf -m 2 http://127.0.0.1:<port>/api/health` | Yes — install health wait | WinHTTP in `summrise-ops` |
| `device/installer/runtime-stop.nsh:30,69,75,90,135-137,149,162`; `summrise.nsi:1195` | `tasklist`, `findstr`, `taskkill` for service/process stop and verification | Yes — upgrade/uninstall | Toolhelp32/`TerminateProcess`/wait APIs with install-path identity checks |
| `device/device/src/capabilities/runs/process.rs:67-82` | `taskkill /F /T /PID` on timeout/cancel | Every timed-out/cancelled `runs.exec` | Per-run Job Object (`TerminateJobObject` / kill-on-close) |
| `device/device/src/capabilities/runs/process.rs:24-28` | `cmd /C` when `shell:true` | Only when caller sets `shell:true` | Caller-requested; keep and document (no implicit use) |
| `device/device/src/capabilities/terminal/shell.rs:25-48` | Default shell picks `pwsh.exe → pwsh → powershell.exe → cmd.exe` | Yes — page and MCP calls omitting `shell` | No implicit Windows shell; caller/configured shell only (§4.5) |
| `device/helper/src/helper.rs:168-213`; `device/device/src/capabilities/browser/chrome.rs:17-55` | System Chrome/Edge for visible mode and as headless fallback | Visible only with `SUMMRISE_BROWSER_VISIBLE`; fallback when pack missing | Managed pack mandatory; explicit operator browser or drop visible mode (§4.6) |
| Test/fixture probes (`device/device/src/http/observe.rs:1047`, `device/launch/tests/windows_lifecycle/browser.rs:47`); `.github/workflows/installer.yml` (8 `shell: powershell` steps) | Test fixtures; CI runner setup/verification | Not product runtime | Cleanup scope; CI is build/verification only (§3) |

The desktop Electron runtime starts only our own `summrise-helper.exe` (`helper-host.ts:61`);
it has no PowerShell, `schtasks`, `cmd` or `taskkill`. The helper's screen capture and the page's
confirmed kill already use Win32 APIs (`winsys`). `device/launch` already registers and controls
the service through `windows-service`/SCM, not `sc.exe`.

**Dead code that still looks like a dependency.**
`device/summrise-shell-policy/src/lifecycle.rs:15-72` builds `schtasks` commands whose action
runs `powershell … -File start-desktop.ps1`, and exposes them through wasm. There is no caller in
`desktop-electron/src`; current autostart is the installer's `HKLM\…\Run` value for
`SummriseDesktop.exe`. Remove the `schtasks*`, auto-launch and watchdog exports and their tests.

### 2.2 Other product dependencies found by the audit

- **Runtime browser-pack download.** When the pack is missing/mismatched, startup downloads
  `chrome-headless-shell` from `registry.npmmirror.com` (`device/device/src/update/browser_pack.rs:22-35`).
  That is a third-party runtime dependency; the installer already bundles the pinned pack. Make
  the pack mandatory and refuse without it; do not download at runtime.
- **System Chrome/Edge.** The headless path falls back to an installed Chrome/Edge when the pack
  is absent; visible mode only launches a system browser. Neither is needed for the default
  headless capability; remove the discovery fallback and make visible mode explicit.
- **Caller/plugin-supplied programs.** `plugin-host` runs an operator-installed manifest command;
  the example plugin (`examples/plugins/hello/plugin.json:5`) uses PowerShell. The example should
  become a native plugin; the capability remains operator-supplied code.
- **Electron OS UI helpers.** `shell.openPath`/`shell.openExternal` open Explorer or Settings on
  a user action (`desktop-electron/src/main.ts:867,1079`); they are OS UI, not command
  dependencies, and can be removed if strict independence is wanted.
- **Bundled, not external.** Electron 45 (Chromium + Node), `summrise-helper.exe`, and the
  pinned Chromium pack are shipped by us. Removing them would replace a product capability, not
  remove an OS dependency. The pack stays bundled (~225 MB exe, ~129 MB zip).
- **Win32 API calls already in the product.** Screen capture, process list/terminate, Job
  Objects, ACL protection and service control already use `winsys`/`winsec`/`windows-service`.
  The installer and launcher are the places that still shell out instead.

### 2.3 Operator/release tooling (the MCP-driven flows)

All Windows-device work in the v2.2.16 evidence is PowerShell, and all of it is on the release
critical path: 10 files (9 Python + 1 `.ps1`), 9 direct `powershell.exe` sites, 12 `op.run_ps`
call sites, 4 task-registration shapes (5 task names), and env-chunked gzip/base64 PowerShell
payloads to fit the 8 KiB `runs.exec` command line (`e2a_trust.py:69-107`,
`d2/device_browser_check.py:490-533`). Every device call funnels through `op.py:147-161`.

The operations are: scheduled tasks as SYSTEM/interactive and their status; certificate-store
install and WinVerifyTrust/signer checks; process list with command line, session and owner;
ACL read; local HTTP GET/POST with `Origin`; file read/hash/tail/list/rm; composite device
inspection; page-marker checks; Setup download; detached rollback/cleanup; browser/CDP D2
checks; break-glass operator stop/resume; probe runs; and two composite flows
(`device_rollback_216.py`, `run_cleanup.py`). The mapping to `summrise-ops` is in §4.8.

Two live examples of the failure mode the operator named: the installer CI verify step failed
with a PowerShell parser error (`"$file:"` parsed as a drive-scoped variable) before verifying
anything, and `e2a_trust.py` had the same `"$store:installed"` shape. Both were changed to
`${file}`/`${store}` so the current release can proceed; the design removes the class of error.

There is also a manual `scripts/install-e2a-root.ps1` and `scripts/swap-device-payload.ps1`;
the legacy console rollback kit under `scripts/deploy/*.ps1` is not on the 2.2.16 path. Hub/oracle
bash and Python (registration, pointer, R-3, audit, policy hub half, cleanup receiver) are
Linux-native and stay as they are.

### 2.4 CI, tests and docs (not the product)

`.github/workflows/installer.yml` has 8 `shell: powershell` steps on `windows-latest` (archive,
NSIS install, browser pack, signature verify, install smoke, diagnostics, uninstall); no other
workflow uses PowerShell. CI is a build/verification environment and is out of the product rule,
per the operator's exclusion of build-stage tooling. The `verify` step could reuse `ops trust
verify` later. Device tests use PowerShell as a probe/fixture in a few places
(`http/observe.rs:1047`, `launch/tests/windows_lifecycle/browser.rs:47`, helper fixtures) and the
page shows recorded PowerShell strings; these are cleanup scope, not runtime dependencies.

## 3. Decision

Build one native operations surface for Windows and use it everywhere Summrise currently shells
out:

- **`summrise-ops`** — a signed Summrise binary (new `device/ops` crate, library + CLI) that owns
  the Task Scheduler, SCM service, certificate/WinVerifyTrust, ACL, process/job, WinHTTP, file,
  page and browser-check operations. It is the only new source of native Windows effects; the
  runtime, launcher and installer link its library or invoke the binary, never a Windows utility.
- **Native task actions.** `SummriseRepair` runs `summrise-ops.exe repair …`; `SummriseShellStart`
  runs `summrise-launch.exe --start-shell …`; the installer relay runs the Setup executable
  directly. No `.cmd`/`.ps1` runner is installed. Task `Path`/`Arguments` are separate fields, so
  the old `schtasks` quoting failure is structurally gone.
- **Registry of allowed spawns.** The only processes a 2.2.16 Summrise binary starts are: its own
  binaries (`summrise-launch.exe`, `summrise-device.exe`, `summrise-helper.exe`,
  `summrise-ops.exe`, Setup during upgrade), the bundled browser pack, and caller-requested
  programs (`runs.exec`, terminal shell, plugins, SSH/serial). Electron starts only the helper.

There is no off-the-shelf CLI that knows Summrise's repair task, trust root, install layout,
page markers or release flows. The foundation is mature crates (`windows`/`windows-sys`,
`serde_json`, the existing `winsec`/`winsys`/SCM code); the Summrise-specific subcommands are
ours. A general shell or a full Windows admin suite (e.g. a bundled shell, `nushell`, PowerShell)
is not the replacement; it would trade one external host for another.

## 4. Design

### 4.1 `summrise-ops` crate and interface

`device/ops` (`summrise-ops`): a library and a `summrise-ops.exe` binary. The library is the
Windows operations boundary; `summrise-device` and `summrise-launch` use it for task/service
operations instead of spawning utilities. It reuses `summrise-winsec` (ACL) and `summrise-winsys`
(process/job) and adds Task Scheduler COM, WinTrust/certificate, SCM, WinHTTP, file/page and
browser-check modules. `windows`/`windows-sys` are compiled in, so this is not a new external
runtime dependency. It builds with the same static CRT and is signed with the same E2a
certificate as the other executables.

**Output contract.** Every subcommand writes one JSON document to stdout and diagnostics to
stderr. Exit codes are stable: 0 done, 2 usage, 3 refused/not found (e.g. certificate mismatch,
task absent), 4 OS/API failure or timeout. Scripts parse JSON instead of text and never rely on
localized output. No signing key or password is handled by this tool.

**Privilege.** Certificate-store, task and service changes need elevation; the installer and the
SYSTEM service have it, an unprivileged operator gets a named refusal. The tool runs with the
caller's token and does not elevate itself or bypass UAC. Process termination verifies the image
path under the install root (or an explicit allowlist) before acting, so a name match alone
cannot kill an unrelated process.

**Command surface (v1).** Subcommands are argv arrays, never shell strings.

| Group | Subcommands |
|---|---|
| service | `service status|start|stop|wait --name SummriseLaunch` |
| tasks | `task status|list --match`, `task register`, `task start`, `task unregister`, `task wait` (register takes exe, args, principal `system`/`interactive`, run level, trigger/once, time limit) |
| trust | `cert install-root --file <cer> --sha256 <pin> --store root,trusted-publisher`; `trust verify --file <path>… --subject-contains <text>` |
| ACL | `acl read --path`; `acl apply --profile helper-pointers|desktop-read|public-pointer` |
| processes | `proc list [--name] [--cmdline] [--session] [--owner]`; `proc kill --pid|--match`; `proc wait --image --gone`; `session user` |
| HTTP/files | `http get|post` (`--origin`, `--header`, `--json`, `--timeout`); `http wait --url --expect-version`; `download --url --out --sha256`; `file read|hash|tail|stat|rm`; `fs list|rm` |
| product flows | `inspect --install <root> [--page]`; `page check --url --markers …`; `update status|rollback --port [--result]`; `operator stop|resume|status`; `probe echo|sleep|encoding`; `browser check --url --out`; `repair`; `release-cleanup` |
| self | `version` |

`inspect` returns the read-only composite the release scripts need (current/previous/versions,
service, health, panel/update, page markers, data counts, key files, ACL SDDL, desktop/browser
processes, Summrise/Lead tasks). `page check` evaluates marker literals on the device so the
128 KiB MCP frame ceiling never forces the whole HTML over the wire. `browser check` owns the
throwaway profile, CDP assertions, screenshot and cleanup for D2. `update rollback`,
`operator` and `release-cleanup` write their result atomically and are usable as detached task
actions where the device process may exit in flight.

### 4.2 Repair task and health

- `SummriseRepair` (5 minutes, SYSTEM, highest) has Path `<install>\summrise-ops.exe` and
  Arguments `repair --install … --data … --port … --migrate-from … --seed-sidecar …`.
  `repair` checks the service through SCM, starts it when stopped, and when the service is
  missing runs the existing tested `summrise-launch.exe --install-service …` (own binary) and
  appends a UTC-stamped line to `<install>\repair-task.log`.
- Task registration, query and the "is the action current?" decision move to one Task Scheduler
  COM module shared by the installer, device start and launcher start. The expected action is
  the ops path plus its arguments. A matching task is left alone **including a disabled one**
  (intentional stop remains possible); a missing or stale action is rewritten. The old
  `"<install>\repair.cmd"` action is stale and is replaced on install or at the next start.
- Health (`host.facts.repair_task`) reads the task through Task Scheduler COM (last run
  time/result, next run time), keeps the same JSON shape, cache windows and "unreadable omits
  the section" rule. No PowerShell starts and no localized text is parsed.
- The installer extracts `summrise-ops.exe` before registering the task, as it wrote
  `repair.cmd` before registering it today; the safety net is live before the stop/hand-off.
  Upgrade must account for the runner file being in use by a firing task (versioned runner or
  a short pause around replacement, covered by an upgrade test).
- **Rollback compatibility.** A 2.2.16→2.2.15 device rollback leaves `summrise-ops.exe` and the
  ops task in place; 2.2.15's task logic looks for `repair.cmd`, finds it absent and leaves the
  task alone, so the ops runner still starts the 2.2.15 service. 2.2.15's own health read still
  uses PowerShell (the rollback target predates this design); that is expected and recorded,
  not a 2.2.16 dependency. A re-upgrade restores the 2.2.16 native path. This is exercised in
  the rollback drill.
- `SummriseShellStart` uses Path/Arguments `<install>\summrise-launch.exe` /
  `--start-shell --install <install>`; `start-shell.cmd` is deleted.

### 4.3 Installer

The installer extracts `summrise-ops.exe` early and calls it with `nsExec` for every Windows
operation that is not already an own-binary call:

- tasks: relay create/run/delete, `SummriseRepair`, `SummriseShellStart`, dormant legacy task
  query/delete, uninstall task removal;
- service: `status`/`start`/`stop`/`wait` (replaces `sc.exe`, `cmd /c … findstr`);
- ACL: helper pointer dir, desktop payload, public pointer dir (`winsec`);
- processes: wait-gone, kill matched images, verify helper/desktop absent (replaces `tasklist`
  and `taskkill`);
- health wait: `http wait` (replaces `curl.exe`).

`repair.cmd` and `start-shell.cmd` are neither written nor used. Existing installs' old files are
removed on upgrade/uninstall. `signed Setup`, `summrise-launch.exe`, `summrise-device.exe`,
`summrise-helper.exe`, `SummriseDesktop.exe` are the own binaries the installer still starts.

### 4.4 `runs.exec` process trees and the shell mode

- Each timed/cancelled run gets a Job Object: create the job, start the child suspended, assign
  it, resume, and on cancel/timeout call `TerminateJobObject`; closing the last handle kills the
  tree. `winsys` already carries the job primitives; no `taskkill` process is created. The
  existing direct `child.kill()` remains a fallback. A Windows test must spawn a grandchild,
  cancel the run and assert both are gone.
- Calling `runs.exec` with `shell:true` explicitly asks for a shell line (`cmd /C` on Windows,
  `sh -c` on Unix). This is caller-requested capability, not a dependency; it stays, with the
  existing schema and page toggle. Without `shell:true`, `runs.exec` starts the named program
  directly and selects no host.

### 4.5 Terminal shell

`default_shell()`'s Windows auto-discovery (`pwsh` → `powershell` → `cmd`) is removed. A
Windows terminal starts only a shell named by the caller (`terminal.create.shell`) or configured
by the operator (`SUMMRISE_TERMINAL_SHELL`); with neither, it refuses with an actionable
`terminal_shell_required` error naming both inputs. The page reads the configured shell from
`host.facts.terminal_shell` and passes it, or shows the existing unavailable state with that
next action. The MCP schema text ("pwsh on Windows") is corrected. A caller may explicitly name
PowerShell; the product does not choose it. Unix keeps its `bash` default (outside this Windows
requirement).

*Open decision:* if the page terminal must always open without any configuration, the two
alternatives are an explicit `cmd.exe` fallback (still an OS shell dependency) or bundling a
shell (new third-party component). The recommendation is the caller/configured rule above.

### 4.6 Browser pack and system browsers

- The managed `chrome-headless-shell` pack becomes mandatory in the release: the installer
  always bundles it, startup verifies it and refuses the browser capability with a named error
  if it is missing or mismatched. The runtime download from `registry.npmmirror.com` is
  removed; there is no third-party runtime fetch.
- Headless browser discovery no longer falls back to installed Chrome/Edge. The product launches
  only the managed pack.
- Visible mode (`SUMMRISE_BROWSER_VISIBLE`) either is removed or requires an explicitly
  operator-configured browser executable; it never silently discovers or prefers a system
  browser. The recommendation is to keep it only as an explicit opt-in configuration.
- Test-only browser discovery may remain behind test configuration (explicit path), not on the
  product path.

### 4.7 Dead code, examples, tests

- Delete `summrise-shell-policy`'s `schtasks*`, auto-launch, watchdog, `SummriseDesktop`/
  `SummriseAgent` and PowerShell `-File` exports, the generated wasm glue for them, and the
  tests that pin them. Rebuild the wasm artifacts if the generated file changes.
- Replace the PowerShell example plugin with a small native example; update docs that present it
  as the reference. Operator plugins may still be any command they install.
- Replace PowerShell probes/fixtures in tests with own-binary probes or `summrise-ops probe`;
  where a test must exercise the shell feature, keep it explicit. Page strings that show a
  recorded `powershell.exe` run are display data and need no change.
- Update operator docs that instruct `install-e2a-root.ps1` to use `summrise-ops cert
  install-root`/`trust verify` after Phase 1.

### 4.8 Operator/release tooling

The release scripts stay Python/bash orchestration on the lead/hub; only device-side execution
moves from PowerShell strings to `summrise-ops` argv through `runs.exec` (`op.py` gains
`run_ops`; no env-chunked gzip/base64 PS bootstrap). Mapping (details in the audit):

| Today | Replaced by |
|---|---|
| `op.run_ps`, `payload_exec`, env-chunk bootstrap | `run_ops(dev, ["summrise-ops", …])`; plain argv |
| `Get-Service`, `sc.exe` parity | `service status`; `inspect` |
| `Register/Start/Get/Unregister-ScheduledTask` | `task register|start|status|unregister|wait` |
| `Get-FileHash`, `X509Certificate2`, `Import-Certificate`, `Get-AuthenticodeSignature` | `cert install-root`; `trust verify` |
| `Get-CimInstance Win32_Process`, `Get-Process`, `Stop-Process` | `proc list|kill|wait`; `session user` |
| `Get-Acl` / `icacls` | `acl read`; `acl apply` |
| `Invoke-WebRequest/RestMethod`, Setup download | `http get|post|wait`; `download --sha256` |
| `Get-ChildItem`, `Test-Path`, `Get-Content`, `Remove-Item` | `file`/`fs`/`inspect` |
| page `$html.Contains(...)` | `page check --markers` |
| PS break-glass tasks / `.ps1` scripts | `operator stop|resume|status`; task actions run `summrise-ops` |
| PS rollback/cleanup drivers and result files | `update rollback --result`; `release-cleanup`; task actions |
| PS browser/CDP D2 script | `browser check` |
| PS probe runs and encoding test | `probe echo|sleep|encoding` |

`r3/r3-prompt.md` stops telling the model to run `powershell.exe` and uses a native command.
`scripts/install-e2a-root.ps1` and `scripts/swap-device-payload.ps1` are retired in favour of
ops subcommands; the legacy console kit under `scripts/deploy/` is not on this path. Hub-side
Linux Python/bash (token mint, policy hub half, R-3 audit, receiver) stays.

**Bootstrap on 2.2.15 devices.** Pre-2.2.16 devices have no `summrise-ops`. The 2.2.16 migration
must deliver it before the release scripts can use it. Preferred path: keep the signed binary
small enough to upload through MCP `files.write` (1 MiB frame) or add a tiny signed
`summrise-ops-bootstrap.exe` (WinHTTP download + SHA-256 verify only) that fetches the full ops
binary from a signed release asset. In either case the bridge is signed and digest-pinned, is
used only while a device is still 2.2.15, and the steady-state tooling never invokes PowerShell.
The installer ships the full `summrise-ops.exe`; if the full binary is a public release asset,
the release role contract and publish/mirror steps gain it, otherwise it rides in the installer
artifact used by the migration.

### 4.9 CI

The 8 PowerShell steps in `installer.yml` are CI-only and stay out of scope for the product
rule; the current verify step is fixed (`${file}`) and the release can continue. Later, the
signature/install-smoke steps can call `summrise-ops` (`trust verify`, `service`, `acl`,
`page`) to exercise the same code on the runner; build steps (NSIS install, archive, browser
pack) remain CI tooling. In 2.2.17 the test probe was migrated and the legacy console kit was
retired (§9.10); the `installer.yml` steps themselves are unchanged, because migrating them
needs an installer-CI run and the build steps remain CI tooling by design.

## 5. Packaging, bootstrap and integration impact

- New workspace crate `device/ops` (`summrise-ops` bin + lib); update the architecture table and
  its counters (`device/xtask/src/architecture/rules.rs`, `scripts/check-architecture.mjs`,
  `device/xtask/tests/architecture_spawn.rs`), `device/Cargo.toml`, and `device/README.md`.
  Allowed dependencies: `summrise-core`, `summrise-winsec`, `summrise-winsys`; `summrise-launch`
  and `summrise-device` may use `summrise-ops` for task/service logic. `summrise-ops` owns
  `unsafe` for the new COM/WinTrust/WinHTTP calls with documented invariants; the safe crates
  stay safe.
- Installer payload/signing/verification: add `summrise-ops.exe` to `summrise.nsi` (early
  extract), the installer CI payload list and signing step, E2a verification (`e2a_trust.py`
  and CI verify list), `scripts/test-release-role-contract.py`/`device/release` role and asset
  lists if it is released as an asset, and `scripts/check-e2a-signing.mjs` if needed. Keep counts
  exact; the release role contract test is the guard.
- Repair task tests change from `repair.cmd` expectations to the ops action; the launcher/device
  unit tests keep a pure decision seam with an injected task backend (no Windows API in unit
  tests that run on Linux). Installer upgrade tests assert no `repair.cmd`/`start-shell.cmd` is
  produced and that old actions are rewritten.
- Browser tests: pack-present path; pack-missing refusal; no system-browser fallback; explicit
  test browser path still allowed for CI.

## 6. Verification and acceptance

1. **Static gate.** A new repository gate scans production sources (device crates excluding
   tests, installer `.nsi`/`.nsh`, shipped scripts) for banned command hosts/utilities and for
   generated `.cmd`/`.ps1` runners, with a narrow allowlist for the caller-requested seams
   (`runs` shell mode, terminal shell, plugin host) and own binaries. It is wired into the
   `device` job and `scripts/check.sh`; a regression test proves it catches a reintroduced
   `powershell.exe`/`schtasks` string.
2. **Windows CI.** Existing lifecycle/installer tests plus: repair task action/health on a
   real Windows runner; job-object tree kill; terminal missing/configured shell; browser pack
   refusal; ops CLI unit/integration tests (JSON shape, exit codes, cert/task/service/ACL/process
   paths where the runner permits); installer upgrade/uninstall with no `.cmd`/`.ps1` output.
3. **PowerShell-absent acceptance.** Run install/upgrade/uninstall, a forced repair-task tick,
   `host.facts` health, a timed-out `runs.exec`, a configured terminal, browser, and the ops
   CLI on a Windows host where Windows PowerShell is disabled/removed and `pwsh` is absent.
   Record the evidence. If that host is not available in CI, record it as an owned acceptance
   item; the design is not claimed verified until it runs. (The current CI runner has PowerShell,
   so its install smoke alone cannot prove this.)
4. **Tooling migration.** After Phase 2, run rollout/R-3/D2/rollback/cleanup through `ops` and
   show from the audit/journal and script logs that no `powershell.exe` command was issued from
   the 2.2.16 flows; update the release runbook and evidence.
5. **Rollback.** 2.2.16→2.2.15 drill: ops runner remains, old `repair.cmd` absent, service is
   started by the ops task, and re-upgrade works; record the 2.2.15 PowerShell health read as a
   rollback-target fact.
6. **Regression gates.** `cargo fmt/clippy/test`, xwin check, static gates, page/gate tests,
   installer CI, E2a signature verification, release role contract, docs gates.

## 7. Phases and operator decision

- **Phase 0 — done in the design commit.** Design and audit included in v2.2.16; CI verify
  `${file}` and `e2a_trust` `${store}` parser fixes so the release could continue.
- **Phase 1 — implemented in v2.2.16 (§9).** `summrise-ops` crate and the native repair chain,
  installer, `runs` job kill, terminal shell rule, mandatory browser pack, dead shell-policy
  removal, tests/static gate, packaging/signing/role updates.
- **Phase 2 — implemented in v2.2.16 (§9.7).** Migrated the evidence/release scripts and
  D2/rollback/cleanup/operator/probe/browser paths to `summrise-ops`; retired the PS1 operator
  scripts; updated the runbook and docs; proved the migrated scripts issue no PowerShell.
- **Phase 3 — optional, started in 2.2.17 (§9.10).** Test probes migrated (the lifecycle browser
  probe uses native `summrise-ops`), the legacy console kit retired, docs checked; the
  CI PowerShell steps stay CI-only (build/sign/install smoke) for a later installer-CI change.

**Operator scope decision (2026-12-28): option B.** The release is held until Phase 1 and Phase 2
are implemented, gated, green in CI and the tag is moved; the choice is recorded in the release
evidence `EVIDENCE.md`. Phase 1 and Phase 2 are **implemented in 2.2.16** (§9). Phase 3 remains
optional cleanup and is not part of this release.

**Product decisions (implemented, §4.5–4.6):** (a) terminal shell: caller/configured only — a
Windows pty needs an explicit caller `shell` or `SUMMRISE_TERMINAL_SHELL`; there is no hidden
`cmd.exe` fallback and the page surfaces the env-var next action; (b) visible browser: the managed
pack is mandatory and the only product browser; a visible browser needs an explicitly configured
executable (`SUMMRISE_CHROME` / `SUMMRISE_BROWSER_PATH`), and there is no system Chrome/Edge
discovery or fallback.

## 8. Not a dependency / excluded

- Build toolchain: cargo/rustc, Node/npm/Playwright, `tar`/`zip`, NSIS, `signtool`, choco,
  build-time Chromium download, CI runner PowerShell steps. The operator excluded these.
- GitHub Actions, the release origin/mirror, the hub/oracle Linux hosts, Tailscale/SSH, and
  DSH/DeepSeek for R-3 are infrastructure, not product dependencies.
- Windows OS itself and its Win32 APIs are the platform the product is built for; in-process
  API calls are not external programs.
- Caller-requested programs are not controlled or bundled by Summrise; the docs state that the
  product does not choose them.

## 9. Implementation record (v2.2.16)

Phase 1 and Phase 2 landed before publishing v2.2.16 (operator scope B). This section records the
shipped shape; the release evidence root holds the raw logs and run ids.

### 9.1 `summrise-ops` crate

- New workspace member `device/ops` (22 workspace packages, 32 dependency edges, 0 upward). It is a
  leaf owned by the product: `summrise-launch` and `summrise-device` (and the installer payload) use
  it; nothing below it depends on them. `summrise-ops` owns the documented `unsafe` for the native
  Win32/COM/WinTrust/SCM/WinHTTP calls; the safe crates stay safe.
- One binary, `summrise-ops.exe`, plus a migration-only second binary `summrise-ops-bootstrap.exe`
  in the same package (assembles uploaded parts, verifies SHA-256, writes atomically; never bundled
  by NSIS and never a release asset). The bootstrap exists because a 2.2.15 device has no ops runner
  and a single MCP `files.write` is size-bounded; it is uploaded once for the 2.2.16 rollout and is
  not a runtime component.
- Every ordinary subcommand prints one JSON object on stdout; clap usage errors go to stderr with
  exit 2; semantic refusals/OS failures are JSON with exit 2/3/4 (`0` done, `2` usage/refusal,
  `3` not found, `4` OS failure/timeout; `probe echo|sleep|encoding` are plain-output commands).
- Subcommands: `version service task repair cert trust acl proc session http download file fs page
  inspect update operator probe release-cleanup`. `repair` carries `--migrate-from` (default
  `C:\ProgramData\Summrise`, matching the installer's `${LEGACY_DATA_DIR}`); `release-cleanup`
  implements the release task cleanup natively (probe page/panel/tasks, pause and end the release's
  auto/leaked tasks via the local API, POST the result to the receiver, unregister `LeadCleanup216`).
- Task states are the PowerShell-cased names the scripts already parsed (`Ready|Running|Disabled|
  Queued|Unknown`); service states are lowercase. `task wait` for an absent task exits 0 with
  `gone:true`. `proc list/kill/wait` exclude the caller's own pid and refuse to kill self.
- Windows-only implementations are `#[cfg(windows)]`; non-Windows returns `unsupported_platform`
  (exit 4) so Linux unit tests exercise parsing/shape decisions without claiming Windows execution.

### 9.2 Repair task and health

- The `SummriseRepair` task now runs `<install>\summrise-ops.exe repair --install ... --data ...
  --port ... --migrate-from ... --seed-sidecar ...` (5-minute trigger, SYSTEM, highest level). The
  device writer is `device/device/src/repair_task.rs`; the launcher writer is
  `device/launch/src/repair_task.rs` (`launch/src/win/repair.rs`); both are thin wrappers over
  `summrise-ops::repair` (config, argv/action identity, ensure decision, health).
  `device/core/src/repair_task.rs` and its `pub mod` were removed.
- `ensure_task` leaves a matching task untouched, even disabled; a legacy `repair.cmd` action (or an
  action missing `--migrate-from`) is stale and re-registered; a mismatched `--migrate-from` is fixed.
  Health keeps the old shape and is read through the ops runner.
- `repair run` spawns `summrise-launch.exe --install-service --install I --data D --migrate-from M
  --seed-sidecar S --port N`; `repair register` and `repair run` both accept `--migrate-from`.

### 9.3 Installer

- `device/installer/summrise.nsi` and `runtime-stop.nsh` do every Windows operation through the
  bundled `summrise-ops.exe`: `service status|ensure-running|stop|wait`, `proc list|kill|wait`,
  `acl apply --profile helper-pointers|desktop-read`, `http wait`, `task register|start|wait|
  unregister`, `repair register`. The runner is extracted into the install root before the stop and
  again in the final payload; the NSIS image-release checks stay compiled Win32 `System::Call`
  calls. No `sc.exe`, `cmd /c`, `findstr`, `tasklist`, `taskkill`, `icacls` or PowerShell call is
  issued; no `repair.cmd`/`start-shell.cmd` is written (stale shims from older releases are deleted
  after the repair registration succeeds).
- The repair task is registered with `--migrate-from "${LEGACY_DATA_DIR}"` before any relayed setup
  or stop work. `SummriseShellStart` is a one-shot task whose action launches the installer itself
  (`--start-shell --install`); relay, reconnect/desktop tasks and the uninstaller use the same ops
  primitives. The helper pointer root `%APPDATA%\SummriseHelper` is pinned with
  `acl apply --profile helper-pointers` (protected: SYSTEM/Administrators full, Users RX) and
  `<install>\desktop` with `desktop-read` (Users RX, unprotected so a fresh desktop payload keeps
  inherited access).
- `windows_lifecycle`'s helper fixture simulates the ops `service`/`proc` commands; the fixture
  NSIS cases compile-check the same scripts.

### 9.4 `runs.exec` process trees

- On Windows every run is placed in a per-run Job Object **before it executes**: the child is spawned
  `CREATE_SUSPENDED | CREATE_NO_WINDOW`, assigned to the job (`KILL_ON_JOB_CLOSE`), then its primary
  thread is resumed (`summrise_winsys::resume_suspended_process`, Toolhelp snapshot + `ResumeThread`).
  Cancel and timeout use `TerminateJobObject`, with a direct-kill fallback and `wait`; the job stays
  in the child slot so closing the last handle kills lingering descendants. If creation/assignment/
  resume fails the run is refused (the child is killed and reaped), never run unowned. Normal run
  completion also closes the job, ending descendants a child left behind. Unix keeps its process
  group with `killpg`. `shell:true` still means `cmd /C` (Windows) / `sh -c` (Unix) — the caller
  asked for it; no `taskkill` process is created.
- New Windows-only test `device/device/src/capabilities/runs/tests/windows_tree.rs` proves a
  cancelled and a timed-out run kill a spawned grandchild (CI `device-windows` executes it;
  compilation is proven locally through `cargo xwin check`).

### 9.5 Terminal shell rule and host facts

- On Windows `resolve_shell(None)` no longer searches `PATH` or prefers `pwsh`. It takes a non-empty
  `SUMMRISE_TERMINAL_SHELL` or returns `TerminalShellRequired` (message contains
  `terminal_shell_required`, `shell`, `SUMMRISE_TERMINAL_SHELL`); a caller-supplied `shell` always
  wins; Unix keeps `bash`. `CreateTarget::label()` is fallible and `terminal.create` maps the
  refusal. `host.facts` always carries `terminal_shell` (configured string or `null`); the page reads
  it before a pty create, passes it as `shell`, and on Windows + `null` shows the error state with
  the env-var next action without calling `terminal.create`. An older device that omits the key
  keeps the previous omit-`shell` compatibility. `terminalTxn.ts`'s hidden session does the same.
- MCP schema and guide text no longer say "pwsh on Windows"; test fixtures pass explicit
  `cmd.exe`/`bash` where they spawn a pty.

### 9.6 Browser pack, helper, shell policy and plugin example

- The browser is the managed pack only: runtime download removed (no npmmirror URL in the pin; the
  fetcher is a refusing stub with no client), no system Chrome/Edge/PATH discovery in production
  (conventional paths are test-only), and pinned `chrome-headless-shell.exe` is size+SHA-256
  verified at resolution (`ChromeNotFound` for missing, `PackInvalid` for mismatch). Startup and
  the update check only verify and audit (`verify_browser_pack_audited`, and the startup source
  test forbids `BrowserPackFetcher`/`.fetch(`). An explicit `SUMMRISE_CHROME`/`SUMMRISE_BROWSER_PATH`
  executable remains the only override; visible mode needs one and the helper reads only those (no
  ProgramFiles/LocalAppData scan); the broker shares the resolver and
  `SUMMRISE_BROWSE_ALLOW_SYSTEM_BROWSER` is gone. The Windows lifecycle fixture resolves a
  conventional Chrome itself and passes it to the launcher as `SUMMRISE_CHROME`.
- `summrise-shell-policy` lost its dead `schtasks`/auto-launch/watchdog/`SummriseDesktop`/
  `SummriseAgent`/PowerShell exports and tests; the wasm was rebuilt from the remaining URL/control/
  tray/tripwire/retry/CDP decisions. `examples/plugins/hello` is a native Rust std-only MCP server
  (`main.rs`, manifest `./hello.exe`), replacing the old `plugin.ps1`; PLUGINS/QUICKSTART describe
  operator plugins as any command and ship no PowerShell sample.

### 9.7 Operator/release tooling (evidence root, not product code)

- `op.py` drives `summrise-ops` through `runs.exec` argv; `ensure_ops()` hash-checks the device
  copy and uploads the signed runner from the installer workflow artifact directly or via
  `summrise-ops-bootstrap.exe` + 512 KiB parts; `run_ps` is gone. `rollout216.py`,
  `e2a_trust.py` (native `cert install-root`/`trust verify`), `device_rollback_216.py`,
  `policy-216.py`, `page_markers_216.py`, `run_cleanup.py` (native `release-cleanup`),
  `live_verify_216.py` (interactive A1 break-glass tasks run `<install>\summrise-ops.exe`; native
  probes; no PowerShell) and `r3` are migrated. `scripts/install-e2a-root.ps1` and
  `scripts/swap-device-payload.ps1` were deleted; `investigate/cleanup_task_216.ps1` was replaced
  by `release-cleanup`. `fetch_ops_bridge.py` fetches the artifact's ops runner + bootstrap.
- D2 moved from a throwaway headless profile to the **product browser capability** over MCP
  (`browser.open/eval/click/screenshot/list/close/shutdown`), creating no device temp tree and
  issuing no command host; its evidence keys are unchanged so `live_verify_216.py::d2_summary`
  still reads them.

### 9.8 Static gate and CI

- `scripts/check-no-command-host.mjs` (+ 7 regression tests) scans Rust production sources under
  `device/{device,launch,helper,ops}/src`, desktop-electron JS, installer `.nsi`/`.nsh` and the
  shell policy for the banned hosts/utilities and generated `.cmd`/`.ps1` runners, with a narrow
  allowlist for the caller-requested `runs` shell mode (`runs/process.rs` `cmd`/`sh`), test-only
  path exclusions and installer `.cmd`/`.ps1` naming/deletion. It strips comments and inline
  `#[cfg(test)]` modules. Wired into CI's `device` job and replayed by `scripts/check.sh`.
- CI package lists for tests/clippy include `-p summrise-ops`; `installer.yml` builds both ops
  binaries, signs/verifies them with the payload exes (7 signed files: launch, device, helper, ops,
  bootstrap, Electron, Setup), uploads the runner + bootstrap with the run artifact for the
  2.2.15→2.2.16 bridge, and keeps the release role contract at **8 roles / 22 assets** (ops is not a
  role; bootstrap is never bundled). `publish-canary.bash` builds/copies/signs `summrise-ops.exe`
  into the NSIS payload; `scripts/test-helper-producers.mjs` mocks five exes. The orphaned
  `test-helper-producers.mjs` still has pre-existing environment failures (no CI caller); the
  maintained publisher test is `device/release/tests/installer_pipeline.rs`.
- Architecture bookkeeping (`device/xtask/src/architecture/rules.rs`, `scripts/check-architecture.mjs`,
  `device/xtask/tests/architecture_spawn.rs`, `device/README.md`) is updated; E2a static gate pins
  the ops/bootstrap workflow and publisher wiring.

### 9.9 Residuals and honest limits

- **PowerShell-absent host acceptance (§6.3) has not been run**: no managed test host disables or
  removes Windows PowerShell. Windows CI (which has PowerShell) executes `summrise-ops` unit tests
  and the OS-calling paths it can, plus the installer upgrade/uninstall smoke; the absence proof
  stays an owned acceptance item and is not claimed.
- **Device execution of the new Windows-only paths** — Task Scheduler COM, SCM, cert stores,
  WinVerifyTrust, ACL set/read, Toolhelp/ntdll, WinHTTP, repair spawn, the installer's ops calls and
  the Job Object tree kill — is proven on `windows-latest` CI and the 2.2.16 rollout, not on Linux;
  local `cargo xwin check` is compile-only.
- **Test harness only (not shipped):** `device/launch/tests/windows_lifecycle/**` uses
  `sc.exe`/`icacls`/`taskkill` in some Windows test setup, and
  `device/helper/tests/fixtures/run-helper-fixture.ps1` remains a Windows test harness; the
  browser lane's process probe now uses the native `summrise-ops` scan (§9.10);
  `device/installer/runtime-stop-fixture.nsi` is a test fixture. `installer.yml`'s build/verify
  steps still use PowerShell on the CI runner (build-stage, excluded). Caller-requested programs
  (`runs.exec` argv, `shell:true`, terminal caller/configured shell, plugins, SSH/serial) are not
  product dependencies.
- `scripts/test-helper-producers.mjs` is stale and uncalled; it was updated for the five-exe
  producers but still fails for pre-existing fixture reasons. `scripts/check.sh` replays only the
  single-line CI steps; multi-line CI fixtures and the Windows/macOS jobs run in CI. The operator
  scripts' real execution proof is the 2.2.16 rollout, recorded in the evidence root.

### 9.10 Phase 3 cleanup (started in v2.2.17)

- **Test probe.** `device/launch/tests/windows_lifecycle/browser.rs` reads the `chrome.exe`
  process list from `summrise_ops::proc::processes()` — the same native scan the product uses —
  instead of a PowerShell `Get-CimInstance Win32_Process` probe, so the lifecycle harness starts
  no PowerShell. The remaining `sc.exe`/`icacls` helpers stay test-only.
- **Legacy console kit retired.** `scripts/deploy/backup-console-host.ps1`,
  `restore-console-host.ps1`, `console-retire.ps1`, `test-ps-parse.ps1`,
  `verify-rollback-kit.py`, `snapshot-receiver.py` and the `run-console-real.cmd` fixture were
  removed, together with their static guards in `test-shell-tools.sh` and `test-python-tools.py`.
  Git history holds the old 9VH console migration kit; current hub backup/restore is
  `hub-state.py` + `deploy-hub.sh`. `docs/MAINTENANCE.md` records the retirement.
- **Docs.** Current operations docs carry no PowerShell command examples; remaining mentions are
  this audit record and history.
- **CI.** The 8 PowerShell steps in `installer.yml` are unchanged: they are Windows-runner
  build/sign/install-smoke infrastructure, and moving the signature/install-smoke steps to
  `summrise-ops` needs an installer-CI run; the build steps (NSIS install, archive, browser pack)
  remain CI tooling.
