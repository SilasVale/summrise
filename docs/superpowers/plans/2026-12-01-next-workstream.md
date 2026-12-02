# Per-user Helper Restoration Under the Shipped Electron Desktop Implementation Plan

STATUS (2026-12-01): code-complete + APPROVED at 2e862365; Task 7 done; Task 8 operator-gated (H1 NOT closed).

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the installed-device H1 acceptance gap by shipping `summrise-helper.exe` as a dedicated native child of the lock-winning Electron desktop, so `screen.capture` and real-window browser launch work again on canary desktops without changing helper authority, tray count, or the launch path.

**Architecture:** Direction **D** (controller-adopted, no new product choice): add a second `[[bin]]` to the existing `summrise-shell` package. Rust owns registration, auth, capture, browser and parent/lease/lifetime checks; Electron owns the child process and admits normal UI only on Windows `ready`. Shared registration/lease/logging modules are compiled into both the full tray and the helper; the helper is strictly headless and takes no arguments. Two installer producers carry a **fifth** executable, and NSIS proves the old helper released its image before copy/delete. This plan takes over a nearly-complete, 12-day-old WIP; each task first proves its test RED against the base tree, then keeps only reviewed code.

**Tech Stack:** Rust 2021 (`summrise-shell`, `summrise-winsys`, windows-sys 0.52 with ToolHelp/RemoteDesktop), Electron 33 / TypeScript 5 / checked-in CommonJS, Node `node:test`, NSIS (+ bundled System plugin), cargo-xwin cross-build, PowerShell fixture runner.

**Spec:**
- `.superpowers/sdd/round27/helper-design.md` — adopted direction D, goals, non-goals, required properties, acceptance (git-ignored but present in this checkout).
- `.superpowers/sdd/round27/helper-plan.md` — exact native interfaces, file map, commands, R1–R4/P1 resolutions.
- `.superpowers/sdd/round27/helper-plan-review.md` — REQUEST CHANGES findings R1–R4 + P1 that the WIP must satisfy.
- `.superpowers/sdd/evidence/round27/84T3LIN-2017-report.md` and `84T3LIN-preflight.txt:198-199` — the live regression and its acceptance line.

## Workstream choice and evidence

**Picked: scout candidate 2 (rank 2) — restore the per-user helper under the shipped Electron desktop.** The scout's own ranking (§6) puts it above the workspace trust boundary (rank 3); its pick of rank 1 is Panel Stage 3, which is in flight in `.superpowers/worktrees/panel-stage3` and out of scope here.

- **User-visible value now.** On DESKTOP-84T3LIN the shipped 2.0.17 is health-green, the Electron tray runs in session 2, and `host.facts` reports no registered helper (`84T3LIN-2017-report.md:1-3`); preflight explicitly requires a registered helper in the active session and says service health alone is insufficient (`84T3LIN-preflight.txt:198-199`). Without it `screen.capture` is an honest refusal (`device/device/src/capabilities/screen.rs:28-39`) and browser launch falls back to headless — the operator cannot take the keyboard back, which is a product pillar (`docs/PRODUCT.md:12-17`). This is a regression in an accepted upgrade contract, not a new feature.
- **Risk.** Lower than the trust boundary in product terms: the controller already ruled that the Electron desktop still ships and adopted direction D (`helper-design.md` Status/Engineering choice), so no product decision blocks work. The risk is operational (Windows-only proof, stale WIP, both producers) and is itemized below.
- **Effort.** **M to take over the WIP** vs **L** for the trust boundary (scout §6: design S/M + enforcement slice M + denial matrix). The main worktree already carries 11 modified tracked files (+404/−324) plus the new helper sources, tests and scripts — an implemented, reviewed-in-direction slice needing re-review, not a greenfield build.
- **Why not the trust boundary now.** Its required design doc `docs/superpowers/specs/2026-11-23-hosted-workspace-boundary-design.md` does not exist; the roadmap says design-first and that a same-process demo is not proof (`2026-11-23-user-first-product-roadmap.md:49-59`); and `docs/PRODUCT.md:22-25` explicitly says the product is *not* for multi-tenant teams or hosted sandboxes, so opening the hosted entry needs its own product ruling. It deserves a dedicated milestone, not this loop iteration.

## Dependency and execution precondition

This plan is written against main HEAD `8a6092cf`. **Do not touch `.superpowers/worktrees/panel-stage3`** (Panel Stage 3 in flight). Create a fresh worktree with `superpowers:using-git-worktrees` before Task 1.

Before Task 1, in the **new** worktree only: (a) move the independent `probe_candidate`/`copy_data_dir` launch fix (`device/launch/src/lib.rs`, `device/launch/tests/installer_upgrade.rs`) to its own branch and leave it out of this workstream (scout QW1); (b) bring over the helper WIP files listed in Task 1–7 **as a reviewed starting point, not trusted output** — it was authored at base `4ae7c390`, not current main, and is 12 days old; (c) freeze and record the tracked binary-diff SHA and sorted new-file inventory before editing; (d) leave `docs/superpowers/plans/2026-12-01-panel-stage-3.md` and the other untracked design docs alone. Planner performed no builds; every RED/GREEN command below is for the implementer.

No push, no merge to main, no release publish without controller go. Published-installer and on-device steps (Task 8) are operator-gated; local evidence never claims H1 fixed.

## Global Constraints

- One visible Electron tray; **no** duplicate normal/hidden Rust tray. Dedicated helper builds no tray/window/event loop and takes **no arguments**: any extra/UI/role-changing arg exits **64**; non-Windows stub exits **1**; invalid owner/session/image/creation exits **77 before token read, listener bind or registration**; lease conflict **73**; other startup failure **70**; orderly EOF/parent exit **0**. Production CLI (`--start-shell`, `--panel`) is unchanged.
- Parent identity is discovered once from the helper's **actual OS parent** via ToolHelp, opened with query-limited+synchronize rights, checked against canonical `<helper parent dir>\desktop\SummriseDesktop.exe`, a live **nonzero** session equal to the helper's, and FILETIME creation no later than the helper; the handle is retained and never reopened by PID. Parent crash/forced exit/EOF ends **only** the helper within **5 seconds** — no job/tree kill, no browser or independent Chrome cleanup.
- Role lease is the existing **object-existence** guard `Local\SummriseShell` (an old tray creates an unowned mutex; acquiring it would be wrong). Helper retries every **100 ms for 8 seconds**, cancelled by owner death; full tray tries once. `--panel` bypasses ownership. Stale registration proves nothing.
- Registration keeps the existing token path, device address, loopback routes and **30-second** interval; token changes replace and retire the old listener; a temporarily unreadable token preserves the old listener. No fallback from a supplied fixture config to `helper::read_token()` or device-global state. No HTTP/tool/wire/auth/persistent-key change.
- Native parent watchers are armed **before** lease waiting and registration I/O; helper writes **`ready\n`** (max **64** bytes stdout, **8192** bytes stderr, **10-second** startup bound) only after admission. Windows-only `ready` admits normal Electron windows/tray; `unavailable` (ENOENT/refusal/timeout/70/77) and `73` conflict admit no normal UI and produce a named repair diagnostic; the explicit window-only `--panel` fallback runs **only** on an explicit initial/queued fallback intent. Non-Windows keeps legacy UI and explicit fallback behavior.
- `before-quit(event)` calls `preventDefault` unless already quit-ready; one shutdown promise; finalizer calls `app.quit()` exactly **once**; late ready/reveal after closing/Quit creates no UI. Close/hide retains capability. No fixed startup delay and no wait on runtime registration.
- Fixture isolation: only `#[cfg(test)]` `RoleContext::fixture(root, run_id, device_addr)` / `run_fixture` may redirect token, fake registrar, lease/wake namespace, profile and browser sentinel. Production CLI/env cannot override them. Fixtures never read, back up, rotate, restore or delete production helper credentials/registration, never acquire the production lease, never overwrite installed files, never start a real old shell in a negative fixture. Unavailable real-session/PID-reuse/full-tray/logon/lock/reboot cases are recorded **unexecuted**, not green.
- Both producers (canary publisher and installer CI) build/sign/package **five** runtime PEs: launch, device, console, shell, helper. Checked `src/main.js`/`src/helper-host.js` must byte-match `tsc` output and the packaged ASAR entries; TS output alone is not proof. Missing helper aborts packaging.
- NSIS cleanup runs unconditionally after existing UI stop, including service-absent and uninstall cases, and proves Electron + helper images/handles gone within **5 seconds** before any overwrite/delete; `$R6` becomes sticky on failure; no `/T`, job, browser or bridge kill. Candidate-proven-before-live-stop ordering is preserved.
- Release, if authorized: **2.0.18** at `/home/zss/canary-stage-2.0.18`, exactly five versioned mirror additions, pointer2.0.1/console2.0.12 preserved, runtime previous **17** on both devices (84's failed attempt was 2.0.**16**, not 17; 2.0.17 succeeded — P1). Helper is inside the installer, not a sixth mirror file. Root/desktop rollback is separate from the runtime pointer. Capture PNGs are protected/redacted; share dimensions/non-uniformity/hash only, never tokens or base64.

## Review Focus

- Old 2.0.17 host, or a payload missing the helper: Windows fails closed with a repair diagnostic; no invented old-shell flag and no automatic full-tray fallback → Task 4 `windows_missing_helper_never_competes_with_a_legacy_owner` and Task 2 `strict_helper_parent_and_missing_payload`.
- Parent discovery race, recycled PID, wrong image/session/session 0, owner death during lease/I/O: retained handle fails closed, exits 77 before token read, and nothing but the helper dies → Task 2 `strict_helper_parent_and_missing_payload`, `parent_exit_and_eof_end_only_fixture_helper`.
- Manual Rust, duplicate Electron, rapid relaunch, early navigation or Quit during pending readiness: one owner, bounded 8 s handoff, FIFO/cancelled intents, exactly one resumed Quit, no UI resurrection → Task 2 `isolated_lease_handoff_and_no_ui`, Task 4 `quit_cancels_pending_ready_and_resumes_once`.
- Late device/token replacement and stale registration: synthetic-token/fake-registrar proof of listener replacement and old-port shutdown; stored `helper.registered` alone is never liveness → Task 1 `late_runtime_and_rotated_token_replace_listener`, `stop_and_missing_token_preserve_contract`.
- Existing helper during the **next** upgrade or uninstall, including service-absent: verified stop before image replace/delete; both producers must build/sign/package the fifth executable → Task 5 `helper_must_release_before_replace_or_delete`, Task 6 `both_producers_require_sign_and_package_helper`.

---

### Task 1: Registration extraction and token-rotation proof

**Files:**
- Modify: `device/shell/src/helper_runtime.rs` (WIP: `RegistrationConfig`, `Registration::start/stop`, inline tests)
- Modify: `device/shell/src/app.rs:273-274` (call site: `Registration::start(RegistrationConfig::production())`)
- Modify: `device/shell/src/helper.rs` (WIP removes `pub fn read_token`; keep auth/server/capture/browser untouched)
- Modify: `device/shell/src/main.rs:40-50` (module declarations; `helper_runtime` portable with `cfg_attr(not(windows), allow(dead_code))`)
- Test: inline `#[cfg(test)] mod tests` in `helper_runtime.rs`

**Interfaces:**
- Produces: `RegistrationConfig { token_file: PathBuf, device_addr: String, interval: Duration }`, `RegistrationConfig::production()`, `Registration::start(config) -> io::Result<Registration>`, `Registration::stop(self)`; `Drop` joins the worker. Production interval **30 s**, first attempt immediate.
- Consumes: `crate::helper::Server::start` and `Server::port`, `helper::token_path()`, `helper::device()` — unchanged. No new dependency edge.

- [ ] **Step 1: Prove RED against the base tree.** In the fresh worktree, keep only the test module from the WIP; restore `app.rs`, `helper.rs`, `main.rs` and the production part of `helper_runtime.rs` to their HEAD versions. Run Step 2's command.
  Expected: FAIL — `RegistrationConfig`/`Registration` undefined. Then restore the reviewed WIP implementation.

- [ ] **Step 2: Name the tests (already written in the WIP).** `late_runtime_and_rotated_token_replace_listener`: synthetic temporary token + fake loopback registrar record `{port,pid}`; late start recovers; token A→B creates a new listener and the old port stops within **6 s**, A gets 401 on the new port, B is authorized through a harmless fixture route; injected short interval in the test, 30 s in production. `stop_and_missing_token_preserve_contract`: listener closes on stop; temporarily missing fixture token preserves the old listener; no production reader fallback.

- [ ] **Step 3: Run GREEN.** `PATH=/home/zss/.cargo/bin:$PATH cargo test --manifest-path device/Cargo.toml -p summrise-shell helper_runtime`
  Expected: PASS (2 tests); no production token path touched, no fixture reads real credentials.

- [ ] **Step 4: Commit** (this workstream's per-task commit; helper-plan's "one final commit" is superseded by the current loop's task-gate rule).
  `git add device/shell/src/helper_runtime.rs device/shell/src/app.rs device/shell/src/helper.rs device/shell/src/main.rs && git commit -m "refactor(shell): share token registration and prove rotation"`

### Task 2: Dedicated helper entry, strict parent pin and isolated fixture seam

**Files:**
- Create/Modify: `device/shell/src/helper_main.rs` (WIP), `device/shell/src/helper_role.rs` (WIP)
- Modify: `device/shell/Cargo.toml` (`default-run`, two `[[bin]]`, `[[example]] helper-lifecycle` with `test=false`/`bench=false`; ToolHelp/RemoteDesktop features already present — no new workspace dependency)
- Create: `device/shell/tests/fixtures/helper_lifecycle.rs`, `device/shell/tests/fixtures/run-helper-fixture.ps1`
- Create: `scripts/stage-helper-fixtures.mjs`
- Test: `device/shell/tests/fixtures/helper_lifecycle.rs` driver + `helper-lifecycle.exe --system-checks`

**Interfaces:**
- Produces: `PinnedParent::discover(expected_image: &Path, expected_session: u32, child_created_at: u64) -> io::Result<PinnedParent>` with `watch(self: Arc<Self>)`; `session_id() -> io::Result<u32>`; `production_lease_name() -> Vec<u16>`; `RoleLease::acquire(name: &[u16], timeout: Duration) -> io::Result<Option<RoleLease>>`; `run() -> i32`; `run_in_context(context: RoleContext) -> i32`; `run_fixture(context: RoleContext) -> i32`; `#[cfg(test)] RoleContext::fixture(root: &Path, run_id: &str, device_addr: &str)`.
- Consumes: Task 1 `RegistrationConfig`/`Registration`; existing `helper::Server`, `port`, `logging::note`.

- [ ] **Step 1: Prove RED against the base tree.** Remove the two new bins/example and role sources; the strict-CLI and parent checks do not exist. Restore the WIP after recording the failure.

- [ ] **Step 2: Pin the cases in the driver.** `strict_helper_parent_and_missing_payload`: extra arg → 64 before any token read; wrong/dead parent image, session 0, wrong session, bad creation order → 77; old 2.0.17 missing helper gives ENOENT without executing a safe old-shell marker. `parent_exit_and_eof_end_only_fixture_helper`: valid private owner→helper, then EOF/forced owner/in-flight request → helper and listener gone within 5 s while browser/legacy sentinels survive; retained handle keeps its original identity. `isolated_lease_handoff_and_no_ui`: unique private namespace, old-style unowned lease, competing starts/rapid relaunch, bounded 8 s conflict; helper creates no tray/first-run markers.

- [ ] **Step 3: Cross-build and stage (Windows execution is conditional).**
  `PATH=/home/zss/.cargo/bin:$PATH CARGO_TARGET_DIR=/home/zss/build/helper-fixture-r27 cargo xwin rustc --manifest-path device/Cargo.toml -p summrise-shell --example helper-lifecycle --target x86_64-pc-windows-msvc -- --cfg test`
  then `node scripts/stage-helper-fixtures.mjs --out .superpowers/sdd/evidence/round27/helper-fixture-build`
  Expected: both exit 0; archive contains the compiled driver, NSIS harness, runner and a public size/hash inventory; `npx`-free, no Windows Rust installation assumed. Compilation is **not** native RED/GREEN evidence.

- [ ] **Step 4: Conditional device checks (operator-gated).** With a controller-confirmed single eligible interactive session, `helper-lifecycle.exe --system-checks` then the WTS interactive suite via `run-helper-fixture.ps1 -BundleUrl -BundleSha256 -FixtureRoot -InstalledLauncher -ExpectedSessionId`. If privileges/session are unavailable, record each affected case **unexecuted**; never claim green from Linux tests or xwin compilation.

- [ ] **Step 5: Commit.** `git add device/shell/Cargo.toml device/shell/src/helper_main.rs device/shell/src/helper_role.rs device/shell/tests/fixtures scripts/stage-helper-fixtures.mjs && git commit -m "feat(shell): dedicated headless helper with strict parent admission"`

### Task 3: Electron child adapter — bounded readiness, failure and stop

**Files:**
- Create: `device/desktop-electron/src/helper-host.ts`, `device/desktop-electron/src/helper-host.js` (checked-in CommonJS)
- Create: `device/desktop-electron/test/helper-host.test.mjs`, `device/desktop-electron/test/fixtures/helper-process.mjs`
- Modify: `device/desktop-electron/package.json` scripts unchanged (tests already glob `test/*.mjs`)

**Interfaces:**
- Produces: `HelperSpawn = (command, argv, options: { detached: false; windowsHide: true; stdio: ["pipe","pipe","pipe"] }) => ChildProcessWithoutNullStreams`; `startHelperHost(options: { execPath: string; platform?: NodeJS.Platform; log?: (line: string) => void; spawn?: HelperSpawn }) -> HelperHost`; `HelperHost { ready: Promise<"ready"|"unavailable"|"owner-conflict">; stop(): Promise<void> }`. Command is `<desktop exe dir>\..\summrise-helper.exe`, argv exactly `[]`.

- [ ] **Step 1: Prove RED against the base tree.** With `helper-host.ts/js` absent, `require("../src/helper-host.js")` throws in Step 3.

- [ ] **Step 2: Pin the test (`ready_eof_missing_and_failures_are_bounded`).** Fixture modes ready/partial/oversized/invalid/exit-70/exit-73/exit-77/stderr/timeout/crash/ignore-eof/missing; assert exact spawn command/argv/options, `ready` mapping (73 → `owner-conflict`), 64-byte stdout and 8192-byte stderr caps, ~10 s timeout, idempotent stop under 5.1 s, 4 s retained-child termination, no respawn, no tree kill.

- [ ] **Step 3: Run RED then GREEN.**
  RED: `node --test device/desktop-electron/test/helper-host.test.mjs` (before implementation).
  GREEN: `npm --prefix device/desktop-electron run typecheck && (cd device/desktop-electron && npx tsc) && cmp device/desktop-electron/dist/helper-host.js device/desktop-electron/src/helper-host.js && node --test device/desktop-electron/test/helper-host.test.mjs`
  Expected: PASS; checked JS is byte-identical to `tsc` output.

- [ ] **Step 4: Commit.** `git add device/desktop-electron/src/helper-host.ts device/desktop-electron/src/helper-host.js device/desktop-electron/test/helper-host.test.mjs device/desktop-electron/test/fixtures/helper-process.mjs && git commit -m "feat(desktop): bounded native helper child adapter"`

### Task 4: Electron main lifecycle — admission gating and exactly-once Quit

**Files:**
- Modify: `device/desktop-electron/src/main.ts`, `device/desktop-electron/src/main.js` (generated, checked in)
- Create: `device/desktop-electron/test/main-lifecycle.test.mjs`, `device/desktop-electron/test/fixtures/main-process.mjs`
- Consumes from Task 3: `startHelperHost`, `HelperHost.ready`, `HelperHost.stop()`.

**Interfaces:**
- Produces: `DesktopPhase = "waiting"|"running"|"closing"|"quit-ready"`, `StartupIntent = "main"|"browser"|"harness"|"fallback"`, FIFO `startupIntents`, `dispatchIntent`, `requestIntent`, one `shutdown` promise, `stopUi` callbacks. Only the lock winner allocates `helperHost`; ports resolve first.

- [ ] **Step 1: Prove RED against the base tree.** Restore `main.ts/mjs` to HEAD; the six lifecycle tests below fail because no admission await/phase/queue exists.

- [ ] **Step 2: Pin the six tests in `main-lifecycle.test.mjs`** (already written in the WIP; load the **packaged** `main.js` in a separate Node process and replace Electron APIs at the module boundary):
  `early_navigation_waits_for_admission`; `quit_cancels_pending_ready_and_resumes_once`; `early_host_requests_then_conflict_cancel_all_ui`; `windows_missing_helper_never_competes_with_a_legacy_owner`; `losing_lock_allocates_no_helper_and_initial_start_stays_hidden`; `running_quit_rejects_late_view_and_browser_requests`. Assert external process/UI sequences and child disappearance, not private functions or source strings.

- [ ] **Step 3: GREEN gate.**
  `npm --prefix device/desktop-electron run typecheck && (cd device/desktop-electron && npx tsc) && cmp device/desktop-electron/dist/main.js device/desktop-electron/src/main.js && node --test device/desktop-electron/test/main-lifecycle.test.mjs device/desktop-electron/test/helper-host.test.mjs`
  Expected: PASS; first `before-quit` prevented, final `app.quit()` once, no UI after Quit/conflict, explicit fallback only on an explicit intent.

- [ ] **Step 4: Commit.** `git add device/desktop-electron/src/main.ts device/desktop-electron/src/main.js device/desktop-electron/test/main-lifecycle.test.mjs device/desktop-electron/test/fixtures/main-process.mjs && git commit -m "feat(desktop): gate UI on helper admission and make Quit once-only"`

### Task 5: Installer — bounded verified helper stop before replace/delete

**Files:**
- Create: `device/installer/runtime-stop.nsh` (WIP: `RuntimeExec`, `RuntimeExecToStack`, `HelperExec`, `HelperQuery`, `CheckHelperImage`, `DesktopHelperCleanup PREFIX LOG`, `Function ${PREFIX}StopDesktopHelper`)
- Modify: `device/installer/summrise.nsi` (`!include "runtime-stop.nsh"`, `Call StopRuntime`, helper `File`/post-copy existence check, `Delete` after proof)
- Create: `device/shell/tests/fixtures/runtime-stop-fixture.nsi`
- Test: NSIS fixture compiled by `scripts/stage-helper-fixtures.mjs`, executed by `run-helper-fixture.ps1` on device (conditional)

**Interfaces:**
- Consumes: existing service/device/shell/Electron stop waits; bundled NSIS System plugin.
- Produces: shared macro emitting `StopDesktopHelper` / `un.StopDesktopHelper` with `$R5="1"` success / `"0"` failure; install's `$R6` sticky on failure; uninstall aborts deletion on failure.

- [ ] **Step 1: Prove RED against the base tree.** Restore `summrise.nsi` to HEAD and remove `runtime-stop.nsh`; the helper cleanup call and image-handle proof are absent.

- [ ] **Step 2: Pin `helper_must_release_before_replace_or_delete`.** Private helper/UI with service present **and absent**: replacement/deletion succeeds only after PID/image handles are gone; nonexiting helper, held image, or query-command failure returns failure within 5 s with no replace/delete; browser/legacy sentinel survives; uninstall uses the same macro.

- [ ] **Step 3: GREEN gate (portable).**
  `node scripts/stage-helper-fixtures.mjs --out .superpowers/sdd/evidence/round27/helper-fixture-build && /home/zss/tools/nsis/usr/bin/makensis /DVERSION=2.0.18 /DPORT=18090 /DCHANNEL=canary device/shell/tests/fixtures/runtime-stop-fixture.nsi`
  Expected: both exit 0; the fixture binary and NSIS harness are in the staged inventory. Native execution of the fixture remains Task 2/Task 8 evidence.

- [ ] **Step 4: Commit.** `git add device/installer/runtime-stop.nsh device/installer/summrise.nsi device/shell/tests/fixtures/runtime-stop-fixture.nsi && git commit -m "fix(installer): prove helper released before image replacement"`

### Task 6: Both producers ship and verify five executables

**Files:**
- Modify: `scripts/publish-canary.bash` (five-exe required/sign loops), `.github/workflows/installer.yml` (five-exe required/sign lists, `npx tsc` + `cmp dist/*.js src/*.js`, ASAR byte check, missing-helper NSIS failure probe, installed-vs-built helper SHA/size, 64/77 refusal probes, uninstall-absence check)
- Test: `scripts/test-helper-producers.mjs` (real build/sign/package *sections* under subprocess shims)

**Interfaces:**
- Consumes: Task 4 checked JS/ASAR bytes, Task 5 NSIS cleanup, Task 2 helper PE.
- Produces: `both_producers_require_sign_and_package_helper`: missing helper aborts; signed/unsigned helper bytes packaged; private built/installed hashes agree; no source-string ordering or spawn-count assertions.

- [ ] **Step 1: Prove RED against the base tree.** Restore both producer files to HEAD; the shim test fails because the fifth executable is absent from required lists and no helper byte proof exists.

- [ ] **Step 2: GREEN gate.**
  `node scripts/test-helper-producers.mjs && bash -n scripts/publish-canary.bash && node scripts/check-architecture.mjs`
  Expected: PASS; architecture checker reports **16 edges / 27 / 0** and no new dependency edge; shim evidence is explicitly distinct from a real CI/canary run.

- [ ] **Step 3: Commit.** `git add scripts/publish-canary.bash .github/workflows/installer.yml scripts/test-helper-producers.mjs && git commit -m "ci(installer): require and verify the fifth helper executable in both producers"`

### Task 7: Whole-branch gate, parity and review note

**Files:**
- Create: `docs/superpowers/reviews/2026-12-01-next-workstream-helper.md`
- No production changes expected; fixes go back to their owning task.

- [ ] **Step 1: Portable gate.** `PATH=/home/zss/.cargo/bin:$PATH scripts/check.sh` — every CI-derived cargo and shell step exits 0 (format, clippy, workspace tests, architecture, smokes), including `cargo test -p summrise-launch --test installer_upgrade` and `cargo test -p summrise-device helper`.
- [ ] **Step 2: Rust/JS parity.** `rustfmt --edition 2021 --check --config skip_children=true <changed shell paths>`; `git diff --check`; `npm --prefix device/desktop-electron test && npm --prefix device/desktop-electron run typecheck`; `cmp` each generated JS; verify ASAR entries byte-match `src`.
- [ ] **Step 3: Cross-build.** `PATH=/home/zss/.cargo/bin:$PATH cargo xwin check --manifest-path device/Cargo.toml --workspace --all-targets --target x86_64-pc-windows-msvc` and the Task 2 staging command; record helper PE imports/static CRT/signature status and exact bytes — never infer UI-freeness from the filename.
- [ ] **Step 4: Write the review note.** Record evidence paths and exact commands, the strict exit codes, the 30 s rotation proof, the `ready` admission diagnostics, the next-upgrade/uninstall fixture outcome, the five-PE producer hashes, and one line per Review Focus item. Classify every Windows-only case as **local compile / isolated fixture / installed proof / unexecuted**; no false green.
- [ ] **Step 5: Commit.** `git add docs/superpowers/reviews/2026-12-01-next-workstream-helper.md && git commit -m "docs(helper): record restoration verification and evidence limits"`

### Task 8: Operator-gated 2.0.18 stage and installed-device acceptance handoff

**Files:** ignored evidence only under `.superpowers/sdd/evidence/round27/`; no feature source after Task 7.

**Interfaces:** consumes Task 7 frozen helper/shell/desktop bytes and both producers' installer; produces installed proof on 9VH and 84T3LIN. No merge, no runtime pointer change, no OS reboot/lock/disconnect.

- [ ] **Step 1: One matched installer.** With controller GO: `npm run dist -- --win --dir -c.win.signAndEditExecutable=false` + PE face/probe at 2.0.18; prebuild all five ordinary package outputs; `scripts/publish-canary.bash --version 2.0.18 --channel canary --port 18090 --mirror http://100.85.163.159:18100 --launcher-key ... --release-key ... --out /home/zss/canary-stage-2.0.18`; verify exactly five versioned mirror additions and pointer2.0.1/console2.0.12 unchanged, then `scripts/verify-release.sh 2.0.18 --mirror http://127.0.0.1:18118 --channel canary`.
- [ ] **Step 2: One install per device, 9VH then 84.** Setup/log/service healthy, current18/previous17, same root/data/port, one Electron tray and one actual helper PID/image in the intended session, no normal Rust tray; within **45 s** of runtime/desktop availability a successful current-runtime capture decodes to nonzero dimensions and non-uniform pixels. Preserve 84's E-root, C-data, 18090, Chrome 6572 and the SSH/nginx bridge.
- [ ] **Step 3: Lifetime and recovery.** Close/hide retains capability; controller-confirmed runtime-only restart recovers within 45 s; UI Quit and forced Electron exit end helper/listener within **5 s**; rapid relaunch/duplicate restore one owner; manual Rust wakes/exits without a tray. Record protected PNG metadata only.
- [ ] **Step 4: Evidence verdict.** H1 is **closed** only with actual PID/image/session + capture + parent-exit proof on a real desktop. If any operator precondition is unavailable, mark those cases unexecuted and report the workstream as "reviewed code + local/cross-build evidence, acceptance pending" — never "fixed".

---

## Task Ordering and Dependencies

| Task | Depends on | Parallel-safe lane | Reason |
| --- | --- | --- | --- |
| 1 | WIP triage | A (shell Rust) | Registration module is consumed by the native role; no Electron/NSIS files. |
| 2 | 1 | A | `helper_role` consumes `RegistrationConfig`; owns `Cargo.toml`, native sources, fixture runner. |
| 3 | — | B (Electron adapter) | Disjoint from shell/NSIS files; only Node + checked JS. |
| 4 | 3 | B | Main imports the adapter; same Electron file set, sequential to Task 3. |
| 5 | 1 (helper PE exists conceptually) | C (installer) | NSIS only; disjoint from A and B, but Task 6's packaging assertion needs it merged. |
| 6 | 4, 5, 2 (artifacts) | C | Producers verify Task 4 JS, Task 5 NSIS and Task 2 helper bytes. |
| 7 | 1–6 | merge gate | Whole-branch gate and review note over the integrated tree. |
| 8 | 7 + controller GO | operator | Release/install evidence; no source edits. |

**Dispatch now:** Task 1 and Task 3 and Task 5 may start simultaneously in three separate worktrees (A/B/C). Tasks 2, 4, 6 follow in their lanes; merge lanes before Task 7. Each task has its own RED→GREEN evidence and commit, so a reviewer can reject one without disturbing its neighbours. All three lanes share `device/Cargo.lock` only if a dependency changes — none does, so no lockfile resolution is expected.

## Known Risks

1. **Windows/native proof is unavailable in this Linux loop.** Only portable Rust, Node, NSIS compile, xwin cross-build and subprocess-shim evidence are local; 45 s capture, 5 s parent-exit, session identity, PID reuse and real Chrome survival need an installed desktop. Do not report H1 closed without Task 8 device evidence; keep every case labelled by evidence class.
2. **The WIP is stale and mixed.** It was authored at `4ae7c390`, now sits on main `8a6092cf`, and is entangled with the independent QW1 launch fix; 11 modified tracked files (+404/−324) plus ~17 untracked paths. Re-review against current HEAD, split QW1 first, freeze the baseline SHA, and never treat the WIP's own comments as proof that tests ran.
3. **Installer/producer cross-cut + first-install blind spot.** The first 17→18 upgrade cannot prove the next-upgrade/uninstall cleanup (old 17 has no helper); missing-helper must abort packaging in **both** producers, and a correct canary publisher alone does not preserve the installer CI contract (R2/R3). Treat actual CI/canary bytes as a separate evidence class from pipeline-shim tests.
4. **Residual product-direction risk.** PRODUCT.md says "no Electron" while the shipped payload is Electron; direction D is adopted for this restoration, but if that ruling is revisited the cheaper fix is to stop selecting the Electron desktop rather than ship a fifth EXE. Keep the native fallback owning the lease so either direction remains coherent.
5. **Credential safety.** Fixtures run in the live user's session; a fixture that reads the fixed production token or acquires `Local\SummriseShell` can register against the live runtime or wake the installed owner. Task 2's test-only `RoleContext` seam, private namespaces, strict private root validation in `run-helper-fixture.ps1`, and the prohibition on live token handling are mandatory gates, not niceties.
