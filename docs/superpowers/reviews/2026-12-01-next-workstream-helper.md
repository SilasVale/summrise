# Review — Helper H1 whole-branch gate, parity and cross-build (Task 7)

- Gate runner: `gate-helper` (independent, read-only source). No push, no merge, no production source edit.
- Target: worktree `/home/zss/summrise-product/.superpowers/worktrees/helper-integration`, branch `feat/helper-integration`. First gate at HEAD `674bcc0345ac26e4f11f71f6bd491d1c483b5600` (lanes T1 / T2+fix / T3 / T4 / T5 / T6 integrated; T6 review APPROVED); **re-gated at HEAD `2e8623659a46085287f7fed140b16f6c39e47538`** (`test(launch): assert the helper stop in the installer macro`), which repaired the one stale test found by the first gate. Review note committed at `a25d5604` and updated here after the rerun.
- Verified before work: branch `feat/helper-integration`, `git status --short` = `?? device/desktop-electron/node_modules` (untracked symlink to main worktree's node_modules, never staged). All gates below run from this worktree root unless noted.
- Inputs: plan Task 7 (`docs/superpowers/plans/2026-12-01-next-workstream.md:189-199`), Review Focus (`:47-53`), Global Constraints (`:34-45`), and reports/reviews `helper-t{1..6}-report.md` + `review-helper-t*.md` in `.superpowers/sdd/`.

## Overall verdict

**GATE PASS (portable gate `scripts/check.sh` exit 0 at HEAD `2e862365`), and H1 is NOT closed on installed devices (Task 8 operator-gated).**

First gate at `674bcc03` was **exit 101** on one deterministic test; it was repaired by commit `2e862365`, and the full re-gate is green. History retained for the record: `cargo test … -p summrise-launch …` → `the_installer_grants_users_execute_on_every_desktop_replacement` panicked at `launch/tests/installer_upgrade.rs:783` (`the old tray must be closed before its image is replaced`), reproducible on a quiet host (so not host contention). Root cause: at base `8a6092cf` `summrise.nsi` held `taskkill /F /IM SummriseDesktop.exe` (line 300) and the test asserted `NSI.contains(...)`; T5 (`5f94ceb1`) moved the line into `device/installer/runtime-stop.nsh` (line 127, included at `summrise.nsi:222`), while the QW1 test update (excluded from this workstream per plan line 30) was not carried into the integrated tree. Fix `2e862365` changes the assertion to `include_str!("../../installer/runtime-stop.nsh").contains("taskkill /F /IM SummriseDesktop.exe")` — a **test-only** 2+/1− change, no production edit. Product behaviour was intact throughout.

Re-gate (`scripts/check.sh` at `2e862365`): all 13 CI-derived steps exit 0, `installer_upgrade` **12/12**, full workspace **2134 passed / 0 failed**. All parity checks and the xwin cross-build remain green (unchanged source). No production source was changed by this gate work.

Evidence roots: first gate `/home/zss/summrise-product/.superpowers/sdd/evidence/round27/gate-helper/`; **re-gate `/home/zss/summrise-product/.superpowers/sdd/evidence/round27/gate-helper-rerun/`**. All commands run with `PATH=/home/zss/.cargo/bin:$PATH`; heavy cargo steps serialized on `ps -eo comm | grep -cE '^(cargo|rustc)$'` (0 = go, else sleep 15 s, up to 10×). Never `--release`.

## 1. Step 1 — portable gate (exact commands, exit codes)

| Command | Exit | Evidence / key output |
|---|---|---|
| `scripts/check.sh` **at `2e862365` (re-gate)** | **0** | `gate-helper-rerun/check-sh.log` — START 19:12:44Z / END 19:15:46Z, `check: every command passed`. All 13 steps exit 0. |
| `scripts/check.sh` at `674bcc03` (first gate, superseded) | 101 | `gate-helper/check-sh.log` — aborts on `installer_upgrade` (11 passed, 1 failed); repaired by `2e862365`. |
| `cargo test … -p summrise-launch --test installer_upgrade` at `2e862365` | **0** | included in re-gate workspace run: **12 passed / 0 failed** (up from 11/1). |
| re-run `cargo test … -p summrise-launch --test installer_upgrade the_installer_grants_users_execute_on_every_desktop_replacement` (quiet host, first gate) | 101 (superseded) | deterministic: `thread … panicked at launch/tests/installer_upgrade.rs:783: the old tray must be closed before its image is replaced`; 0 passed, 1 failed. Confirmed not flaky. |
| `cargo test … -p summrise-launch --test installer_upgrade` (full named, first gate) | 101 (superseded) | `launch-installer-upgrade-named.log`; same single failure. |
| `cargo fmt --manifest-path device/Cargo.toml --all -- --check` | **0** | `cargo-fmt.log` — clean. |
| `cargo clippy --manifest-path device/Cargo.toml -p summrise-core … -p summrise-shell --all-targets -- -D warnings` | **0** | `cargo-clippy.log` — Finished dev profile. |
| `cargo test … -p summrise-device --test ignored_tests_have_a_runner` | **0** | `cargo-ignored-tests.log`. |
| `cargo test … -p summrise-device --bin summrise-device device_ui_browser_acceptance -- --ignored --nocapture` | **0** | `cargo-device-ui-browser.log`. |
| `node scripts/check-architecture.mjs` | **0** | `arch.log` — `architecture: ok — 16 workspace packages, 27 workspace dependency edges, 0 upward` (no new edge). |
| `./scripts/device-unix-smoke.sh` | **0** | `smoke-unix.log`. |
| `./scripts/smoke-local.sh` | **0** | `smoke-local.log`. |
| `./scripts/smoke-enroll.sh` | **0** | `smoke-enroll.log`. |
| `./scripts/verify-linux-unit.sh` | **0** | `verify-linux-unit.log`. |
| `./scripts/verify-macos-plist.sh` | **0** | `verify-macos-plist.log`. |
| `./scripts/test-browser-pack-install.sh` | **0** | `browser-pack-install.log`. |
| `./scripts/test-console-deploy-preflight.sh` | **0** | `console-deploy-preflight.log`. |
| `cargo test … -p summrise-device helper` (named in Task 7) | **0** | `device-helper-named.log`. |
| `cargo test … -p summrise-shell helper_runtime` (T1 rotation tests) | **0** | `shell-helper-runtime.log` — 2 passed / 0 failed (`late_runtime_and_rotated_token_replace_listener`, `stop_and_missing_token_preserve_contract`). |
| `cargo test … -p summrise-shell helper_role` | **0** | `shell-helper-role.log` — 0 tests under filter, 44 filtered (fixture cases live in the staged example). |

`check.sh` derived **13 steps** from `.github/workflows/ci.yml`'s `device:` job (5 `cargo test|fmt|clippy`, 8 script steps). At `2e862365` all 13 pass (`scripts/check.sh` exit 0). The big workspace test now completes across **50 test binaries: 2134 passed, 0 failed, 5 ignored** (the first gate's 1765/1 was an early abort at 17 binaries). At the first gate only, `installer_upgrade` was 11/1 and T1/T2 shell tests were run explicitly because the abort skipped later crates; the re-gate reaches them naturally.

**180-vs-181 summrise-launch count finding (resolved).** The implementer reported the full `summrise-launch` suite as **180 passed / 0 failed**, while the spec expected 181. Verified independently from the test binaries, not from the claim: `cargo test -p summrise-launch --offline -j 2 -- --list` (`gate-helper-rerun/launch-test-list.log`, exit 0) enumerates exactly **180 tests, none ignored** — the lib `summrise_launch` binary contributes 168, `tests/installer_upgrade.rs` 12, and the `src/main.rs` bin and `tests/windows_lifecycle.rs` contribute 0 on Linux. Source has 190 `#[test]` attributes, but `tests/windows_lifecycle.rs:56` is `#![cfg(windows)]`, so its 10 Windows-only `#[test]` functions are not compiled on Linux (190 − 10 = 180). **Resolution: 180 is the correct Linux count; the "181" was an off-by-one expectation in the spec, not a skipped or filtered test.** No test was dropped to make the gate green.

## 2. Step 2 — Rust/JS parity (exact commands, exit codes)

| Command | Exit | Evidence / key output |
|---|---|---|
| `rustfmt --edition 2021 --check --config skip_children=true <8 changed device/shell .rs paths>` | **0** | `rustfmt-check.log` — clean (silent). |
| `git diff --check 8a6092cf..674bcc03` | **0** | `git-diff-check.log` — clean. |
| `npm --prefix device/desktop-electron test` | **0** | `npm-test.log` — **tests 102, pass 102, fail 0**, duration 15083 ms. |
| `npm --prefix device/desktop-electron run typecheck` | **0** | `npm-typecheck.log` — `tsc --noEmit` clean. |
| `./node_modules/.bin/tsc` (emit to `dist/`) | **0** | `tsc-emit.log`. |
| `cmp dist/main.js src/main.js` | **0** | `cmp-results.txt` — both SHA-256 `057a7e5b9172d2f9aa81f3c2fe7e36fa77fba7f5289afee42ceb7faf15adeb0b`, size 61502 B. |
| `cmp dist/helper-host.js src/helper-host.js` | **0** | `cmp-results.txt` — both SHA-256 `0af1c923037309f3545e8099a4a3e555264fc12b537ea30bb2451e65a180dd72`, size 5832 B. |
| `npm run dist -- --win --dir -c.win.signAndEditExecutable=false` | **0** | `electron-dist-dir.log` — authentic `dist/win-unpacked/resources/app.asar`, 2,665,809 B (`asar list` carries `/src/main.js`, `/src/helper-host.js`, `/src/fallback-shell.js`, `/src/device-page.js`). |
| `@electron/asar.extractFile(app.asar,'src/'+f)` vs `src/f` (f = main.js, helper-host.js) | **0** | `asar-byte-match.log` — `bytes_match=true` for both; packed SHA == src SHA (`057a7e5b…`, `0af1c923…`), sizes 61502 / 5832 B. |

The ASAR entry byte-match was **executed locally** (an authentic `--win --dir` build succeeded here), strengthening T6's shim-level claim; the checked-in JS is byte-identical to TS emit and to the packaged ASAR entries. This does not by itself prove the installed-device ASAR hash, which remains a Task 8/operator check.

**Re-confirmed at `2e862365`** (`gate-helper-rerun/`): `git diff --check 8a6092cf..2e862365` exit 0; `rustfmt --edition 2021 --check --config skip_children=true <8 shell .rs paths>` exit 0; `npm --prefix device/desktop-electron test` exit 0 (102/102); `npm ... run typecheck` exit 0. `cmp dist/src` and ASAR byte-match are unchanged (no JS/TS/shell source changed between `674bcc03` and `2e862365` — the only source delta is the test-only `installer_upgrade.rs` assertion). Re-check exits in `parity-recheck.exit`.

## 3. Step 3 — cross-build, fixture staging and helper PE facts

| Command | Exit | Evidence / key output |
|---|---|---|
| `cargo xwin check --manifest-path device/Cargo.toml --workspace --all-targets --target x86_64-pc-windows-msvc` | **0** | `xwin-check.log` — START 19:01:26Z / END 19:02:48Z, Finished dev profile in 1m20s; only pre-existing warnings (unused `WTSActive` in launch; dead-code `panel_url` in shell). `xwin-exit.txt`. |
| `node scripts/stage-helper-fixtures.mjs --out .superpowers/sdd/evidence/round27/helper-fixture-gate` | **0** | `stage-fixtures.log` / `stage-exit.txt` — zip `helper-fixtures-r27.zip` 783,716 B SHA-256 `ab782d0acbf751995ff8e4ebadc05822a70c3844046827d5e89f747b90a75765`; `nsis.committed:true`; `helper-lifecycle.exe` 1,813,504 B SHA `848c28ef13533e964b175e60561046eeecc771f764de880879e890f279302e40`; `runtime-stop-fixture.exe` 142,205 B SHA `7add885eef1f732ee9c906dd1df809865b90d873120a106dbe25b62ba1997d4a`; `run-helper-fixture.ps1` 6,800 B SHA `6db4583b…8d67`; `nsis-harness.json` 118 B. |
| `cargo xwin build --manifest-path device/Cargo.toml -p summrise-shell --bin summrise-helper --target x86_64-pc-windows-msvc` | **0** | `xwin-build-helper.log` — production helper PE built for byte inspection. |

**Helper PE facts — read from the PE bytes, never from the filename.** Two distinct binaries were inspected with `x86_64-w64-mingw32-objdump -p`:

- Production `summrise-helper.exe` (debug, xwin): **1,195,520 B**, SHA-256 `665523afe717338a1f0c9c9f6cd5e97e0d8edae8efb264ac57ff6deeab332146`. Imports: `kernel32.dll`, `user32.dll`, `gdi32.dll`, `ntdll.dll`, `ws2_32.dll`, `api-ms-win-core-synch-l1-2-0.dll`. `user32.dll` members are session/desktop-inspection only (`EnumWindows`, `OpenInputDesktop`, `GetThreadDesktop`, `SetThreadDesktop`, `GetProcessWindowStation`, `GetUserObjectInformationW`, `GetWindowThreadProcessId`, `GetSystemMetrics`, `GetDC`, `ReleaseDC`, `CloseDesktop`) — **no** `CreateWindow*`, `MessageBox`, `RegisterClass*`, `GetMessage`, `DispatchMessage`, `Shell_NotifyIcon`, `LoadIcon` or `ShowWindow` import. **CRT: dynamic** (`VCRUNTIME140.dll` + `api-ms-win-crt-{heap,locale,math,runtime,stdio}-l1-1-0.dll`); this PE is not a static-CRT build. **Signature: unsigned** — `Entry 4 … Security Directory` is zero (`0000000000000000 00000000`).
- Staged fixture `helper-lifecycle.exe` (`--cfg test` example): **1,813,504 B**, SHA `848c28ef…2e40` (above). Same session-only `user32` set plus `wtsapi32.dll`. **CRT: static** (no `msvcrt`/`ucrtbase`/`api-ms-win-crt` DLL import). **Signature: unsigned** (zero Security Directory).

UI-freeness and CRT/signature conclusions are derived from the import/security tables above; neither PE is Authenticode-signed in these local debug/xwin builds (the CI sign step is separate and unexecuted locally).

**Re-confirmed at `2e862365`**: `cargo xwin check --manifest-path device/Cargo.toml --workspace --all-targets --target x86_64-pc-windows-msvc` exit 0 (`gate-helper-rerun/xwin-check.log`, only the pre-existing `WTSActive`/`panel_url` warnings); the build stage and PE byte facts are unchanged (no shell source delta).

## 4. Strict exit codes (Global Constraints line 36)

Source-verified in `helper_main.rs` / `helper_role.rs` (T2 exit-code map, `helper-t2-report.md:53-64`), and exercised as a Node fixture contract in T3/T4 (native exit not executed):

| Code | Trigger | Local evidence class |
|---|---|---|
| 64 | any extra / UI / role-changing arg (`args_os().len() != 1`, `helper_main.rs:17`) | local compile + Node fixture (`helper-process.mjs` invalid arg) |
| 1 | non-Windows stub (`helper_main.rs:23`) | local compile |
| 77 | invalid owner/session/image/creation, before token read, listener bind or registration (`pin`→`discover`) | local compile + Node fixture (exit-70/77 → `unavailable`) |
| 73 | lease conflict after bounded retries (`RoleLease::acquire` → `Ok(None)`) | local compile + Node fixture (exit 73 → `owner-conflict`) |
| 70 | other startup failure (watcher/stdin spawn, lease, registration, stdout) | local compile + Node fixture (`unavailable`) |
| 0 | orderly EOF / parent exit (watcher threads `std::process::exit(0)`) | local compile + Node fixture (`ready_eof_missing_and_failures_are_bounded`) |

`ready\n` is exactly 6 bytes on stdout, no stderr writes, emitted only after admission; caps are 64-byte stdout / 8192-byte stderr / 10 s startup bound (T3). The Windows 64/77 native refusal probes added in CI (`installer.yml:346-352`) are **unexecuted locally**.

## 5. 30-second rotation proof (Global Constraints line 39)

`RegistrationConfig::production()` uses `helper::token_path()`, `helper::device()` and `Duration::from_secs(30)`; the worker attempts immediately then parks one interval (T1 `helper_runtime.rs`). Proof executed on this tree: `cargo test -p summrise-shell helper_runtime` → **2 passed** — `late_runtime_and_rotated_token_replace_listener` (token A→B replaces the listener and retires the old port within 6 s under an injected short interval) and `stop_and_missing_token_preserve_contract` (temporarily unreadable token retains the old listener; no fallback to `helper::read_token()` or device-global state). Synthetic token file + fake loopback registrar only; **the real 30 s wall-clock cadence and real device registration were not executed** (source inspection + injected short interval is the extent of local proof).

## 6. `ready` admission diagnostics (Global Constraints line 40)

`if (platform === "win32" && admission !== "ready")` → named repair diagnostic + `app.quit()` before any window/tray (`main.ts:668-678`); `unavailable` (ENOENT/refusal/timeout/70/77) and `73` admit no normal UI; the window-only `--panel` fallback runs only on explicit initial/queued fallback intent (`:670,996`); `before-quit` prevents default unless quit-ready, one shutdown promise, finalizer calls `app.quit()` once (`:1000-1013`); no UI after close/Quit or late ready/reveal. Diagnostics were exercised by T3/T4 Node fixtures (`ready`, partial, oversized, invalid, exit-70/73/77, stderr, timeout, crash, EOF, `windows_missing_helper_never_competes_with_a_legacy_owner`, `quit_cancels_pending_ready_and_resumes_once`, etc.; 102/102 npm tests pass here). **Windows-native admission with a real helper PE was not executed.**

## 7. Next-upgrade / uninstall fixture outcome (T5 / T6 evidence)

- T5 compiled the shared harness `runtime-stop-fixture.nsi` with real makensis (`NSISDIR=/home/zss/tools/nsis/usr/share/nsis`, `-DVERSION=2.0.18 -DPORT=18090 -DCHANNEL=canary`) → exit 0, 381 install + 181 uninstall instructions; `runtime-stop-fixture.exe` 142,205 B SHA `7add885e…d4a`. A critical `GetTickCount` `.rN`/`$N` timing bug was fixed so the 5 s bound is live at runtime (compile-verified, not executed). `$R6` is sticky on failure; abort happens before any root payload `File` replace/delete.
- T6 real makensis: positive stage with all five PEs → exit 0, `SummriseSetup-2.0.18-canary.exe` 177,747 B SHA `278ce54ef0f95c34f8559c251b51b9e41c13ae7eb20aa08b0f181289b5e30233`; negative stage removing only `summrise-helper.exe` → exit 1 at `summrise.nsi:663` (`no files found`). The shim test (`8/8`) byte-proves the helper payload in both producers.
- **Outcome:** service-present/service-absent cleanup, held-image (sharing violation), query-command failure → `$R5=0`, browser/legacy sentinel survival, uninstall abort-before-delete, and the 5 s elapsed bound at runtime are **compile/shim evidence only (UNEXECUTED natively)**. The first 17→18 upgrade cannot prove next-upgrade cleanup (old 17 has no helper) — a known blind spot.

## 8. Five-PE producer hashes (five runtime PEs, T6)

Five PEs in both producers: `summrise-launch`, `summrise-device`, `summrise-console`, `summrise-shell`, `summrise-helper` (the last is a second `[[bin]]` in `summrise-shell`). `publish-canary.bash:184-192` and `installer.yml:132-160` require-built + sign all five; missing helper aborts. SHA-256 of the shim's stub payload bytes (`PE:<name>` unsigned, `PE:<name>:signed` signed) used by `scripts/test-helper-producers.mjs` for the byte proof:

| PE | unsigned stub SHA-256 | signed stub SHA-256 |
|---|---|---|
| summrise-launch.exe | `7dc3fb25685cdf8d7c6180aa03c807576fa07a487cd7f40b06b82d4f57b21b3c` | `a2fe2d0381296972b342683c22b6274b44b27941695146463f23b075a977b843` |
| summrise-device.exe | `7bd9ff5aa2a4d6290772b2d7ea0d8644fb29c0383b63b9b613148fdaca801428` | `8baa7aaa4c0f4a8a6dd33a84b843c0e591ece8b9e1d692446d5332e28927378b` |
| summrise-console.exe | `ec7daf17b3702e7e13fc30eb9e5fa8c48e8b154e2a0b2252955f65c6bf48a3c0` | `136ccc2f7acc82074fed6ea83f3117924d4bf5c8a26020a65d556ff286ec2b4b` |
| summrise-shell.exe | `df80ca38e9930883b2db18c4b940c47690d0c580c3d426cb861a737e383c6092` | `9a40414c6ee62a506048bc1e21d504734c6d515f29b4a5013e54adf6a2cdf3b1` |
| summrise-helper.exe | `c77556dca37a2f88a89d8da89a57f8a30ce63939a0c3d56e179f0a1cc21e4edc` | `f3b37e2c1e52c9b9e200859f7ccd51bf6777173300a291e82a0fd56d64cee575` |

These are hashes of the shim's synthetic payload bytes, **not** real signed release PEs; no real CI/canary publish or Authenticode signing ran locally.

## 9. Review Focus — one line per item (plan lines 49-53)

1. **Old 2.0.17 host / missing helper fails closed with repair diagnostic**, no invented old-shell flag, no automatic full-tray: T4 `windows_missing_helper_never_competes_with_a_legacy_owner` and T2 `strict_helper_parent_and_missing_payload` prove it at Node-fixture level (exit 77/70/ENOENT → `unavailable`, no normal UI, named diagnostic); **native Windows proof unexecuted**.
2. **Parent race / recycled PID / wrong image/session/session 0 / owner death during lease or I/O**: T2 `strict_helper_parent_and_missing_payload` + `parent_exit_and_eof_end_only_fixture_helper` pin the parent once with a retained query-limited handle and fail closed at 77 before token read; real cross-session/PID-reuse cases **unexecuted** (fixture staged, not run natively).
3. **Manual Rust, duplicate Electron, rapid relaunch, early navigation or Quit during readiness**: T2 `isolated_lease_handoff_and_no_ui` + T4 `quit_cancels_pending_ready_and_resumes_once` give one owner, bounded 8 s handoff, FIFO/cancelled intents and exactly one resumed Quit; Node-fixture proof only, **native unexecuted**.
4. **Late token replacement and stale registration**: T1 `late_runtime_and_rotated_token_replace_listener` + `stop_and_missing_token_preserve_contract` show listener replacement and old-port shutdown with a synthetic token/fake registrar; `helper.registered` alone is never liveness; **real 30 s cadence unexecuted**.
5. **Existing helper during next upgrade or uninstall including service-absent**: T5 `helper_must_release_before_replace_or_delete` and T6 `both_producers_require_sign_and_package_helper` prove stop-before-replace/delete in the NSIS harness and five-PE sign/package in both producers at compile/shim level; **native install/uninstall proof unexecuted**.

## 10. Windows-only case classification (every case; no false green)

Classes: **local compile** = xwin compile / source-assertion proof; **isolated fixture** = Linux Node/fixture-PE proof with a stand-in; **installed proof** = real Windows device evidence; **unexecuted** = no evidence recorded. "Local compile / isolated fixture" rows are *not* installed proof.

| Windows-only case | Local compile | Isolated fixture | Installed proof | Unexecuted | Basis |
|---|---|---|---|---|---|
| Dedicated helper no tray/window/event-loop; no args, extra/UI arg → 64 | ✓ (PE import tables §3) | ✓ (T3 adapter) | — | ✓ native | no window/tray/message-loop import; T3 Node fixture |
| Strict parent via ToolHelp, query-limited retained handle, canonical path/session/creation, 77 before token | ✓ (xwin check + build) | ✓ (T2 fixture staged) | — | ✓ native session/PID-reuse | T2 report §3, `helper-t2-fix*` |
| Parent crash/forced exit/EOF ends only helper ≤5 s, browser/legacy survive | — | ✓ (T2 fixture: owner.kill, pending POST cancel) | — | ✓ native 5 s | `helper-t2-report.md:109-111` |
| Role lease `Local\SummriseShell` object-existence, 100 ms×8 s retry, `--panel` bypass | ✓ | ✓ (T4 `main-process.mjs`) | — | ✓ native handoff | T4 `:37-49` |
| 30 s registration interval, token rotation replaces listener, unreadable token preserves | ✓ (source) | ✓ (T1 2 tests, synthetic token) | — | ✓ real 30 s/device | T1 `:89-93`; §5 |
| `ready` admits UI; `unavailable`/73 fail closed with repair diagnostic; `--panel` fallback | ✓ | ✓ (T3/T4 fixtures) | — | ✓ native | §6; T4 `:49-51` |
| `before-quit` preventDefault, one shutdown promise, exactly one `app.quit()`, no UI resurrection | ✓ | ✓ (T4 102 npm tests) | — | ✓ native Electron | T4 `:44-49` |
| Close/hide retains capability; forced Electron exit ends helper ≤5 s | ✓ | ✓ (T4 fixture) | — | ✓ native 5 s | T4 `:45` |
| Fixture isolation (no production token/credential/lease/overwrite; no negative real old shell) | ✓ (code + review) | ✓ (fixtures) | — | ✓ real production paths | Global Constraint line 42; T2/T4/T5 |
| Both producers build/sign/package five PEs; missing helper aborts | ✓ (real makensis ±, architecture 16/27/0) | ✓ (shim 8/8) | — | ✓ real CI/canary | T6 report §3/§4; §8 |
| NSIS cleanup after UI stop incl. service-absent/uninstall, verify image/handle gone ≤5 s, `$R6` sticky, abort before replace/delete | ✓ (real makensis compile, fixture exe) | ✓ (runtime-stop fixture) | — | ✓ native install/uninstall/5 s | T5 report §4/§8; §7 |
| Installed-vs-built helper SHA/size; native 64/77 refusal probes; uninstall absence | ✓ (CI assertions present) | — | — | ✓ all three | `installer.yml:336-352,504`; T6 R8-R10 |
| Authenticode signing of the five PEs | — | — | — | ✓ (no PFX; PEs unsigned §3) | Security Directory zero |
| One Electron tray + one helper PID/image in intended session; no normal Rust tray | — | ✓ (fixture-level owner model) | — | ✓ installed PID/image/session | Task 8 operator-gated |
| Current-runtime capture decodes ≤45 s, nonzero dimensions, non-uniform pixels | — | — | — | ✓ | plan Task 8 line 208 |
| Runtime-only restart recovery ≤45 s; UI Quit/Electron exit ends helper/listener ≤5 s | — | ✓ (adapter/fixture timing only) | — | ✓ native | plan Task 8 line 209 |
| Real cross-session, PID reuse, session 0, full-tray, logon/lock/reboot, Chrome survival | — | — | — | ✓ | T2 `:82-98`; Global Constraint line 42 |

## 11. Evidence boundaries — no false green, H1 not closed

- **Local evidence never claims H1 fixed.** There is no real CI run, no real canary publish, no real Authenticode signing, no Windows install/uninstall, no native helper 64/77/73/70/0 exit, no installed-vs-built hash check, no installed-device ASAR hash, no native 45 s capture or 5 s parent-exit proof. The locally built PEs are unsigned debug/xwin artifacts, not release binaries.
- **The portable gate is green at `2e862365`**: `scripts/check.sh` exit 0, all 13 steps, workspace 2134 passed / 0 failed (§1). The first gate's exit 101 was repaired by a test-only commit (`2e862365`); no production change was made by this gate work. Rust/JS parity (§2) and the xwin cross-build (§3) were re-confirmed unaffected; `git diff --check` clean at `2e862365`.
- **H1 is NOT closed on installed devices.** Per plan Task 8 line 210, closure requires actual PID/image/session + capture + parent-exit proof on a real desktop; absent that, the truthful status is **"reviewed code + local/cross-build evidence, acceptance pending"**, never "fixed". Task 8 is operator-gated (controller GO), with no merge, no runtime pointer change and no OS reboot/lock/disconnect in this workstream.
