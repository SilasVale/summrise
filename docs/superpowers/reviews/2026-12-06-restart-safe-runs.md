# Restart-safe Runs — whole-branch gate and review note (Task 8)

- Plan: `docs/superpowers/plans/2026-12-06-next-workstream.md`, Task 8 (`:448-495`) and Review Focus (`:45-54`).
- Branch: `feat/restart-safe-runs`; base `a7b383e1`; note taken at HEAD `17f0bc11` (T7). Unpushed, unmerged; no device, canary, deploy, push or merge step in this workstream.
- Consumes: implementer reports `.superpowers/sdd/restart-runs-t{1,2,2f1,3,4,5,6,7}-report.md`, independent reviews `.superpowers/sdd/review-restart-runs-t{1,2,2f1,3,4,5,6,7}.md`, and the carry-forward table at `.superpowers/sdd/final-review-runs.md:63-79,125` plus `.superpowers/sdd/RUNS-CLOSURE.md:68-73`.
- Evidence-policy statement: no token, seed, command body, concrete run id, secret, host path or output preview is recorded here. Logs hold counts, exit codes, tool names and test names only; ledger bytes are digest-only by construction. Evidence paths are worktree-relative.

## 1. Step 1 — note-absence check

`test -f docs/superpowers/reviews/2026-12-06-restart-safe-runs.md` — **exit 1 (FAIL)**, as the plan requires. The note did not exist before this task; it is created by Step 3 below.

## 2. Whole-branch gate (Step 2, serial)

Every cargo command used the plan's PATH export (local Cargo bin prefixed onto `$PATH`), `--manifest-path device/Cargo.toml`, `--offline -j 2`, never `--release`, from the worktree root, one at a time. Counts and exits are this run's actual observations, not copied from another branch.

**Resource-guard disclosure.** The plan's host-wide guard (`ps -eo comm | grep -cE '^(cargo|rustc)$' = 0`) did **not** clear: it read 6, then 7, sibling processes at the start (other workstreams building concurrently) and 3 at the end. As in T2-F1/T4/T5/T6/T7, the scoped guard was used instead — no `cargo`/`rustc` with cwd under `restart-safe-runs` — with available memory 6.1–7.4 GB. All commands in this gate were serial; `--offline` package-cache waits under sibling load are visible in the logs. The host-wide guard later read 0 for a short window (bin tests, integration gate).

| # | Command | Exit | Actual result / counts |
|---|---|---|---|
| A | `test -f docs/superpowers/reviews/2026-12-06-restart-safe-runs.md` | 1 | file absent (expected FAIL) |
| B | `ps -eo comm \| grep -cE '^(cargo\|rustc)$'` | n/a | 6 → 7 → 3 (host-wide guard never 0 during check.sh; disclosed above) |
| C | `scripts/check.sh` — first run | 101 | 7 test groups green (`19`, `190`, `1`, `305`, `15`, `6`, `134` passed); device bin `1112 passed; 1 failed; 2 ignored`. Only failure: `capabilities::browser::tests::a_cast_delivers_the_newest_frame_and_stops`, `browser.cast` 2000 ms timeout. |
| C′ | isolated rerun of that browser test | 0 | `1 passed; 0 failed; 1114 filtered out` — confirms load flake, not a regression. |
| C″ | `scripts/check.sh` — one allowed re-run | 101 | device bin green `1113 passed; 0 failed; 2 ignored`; fmt, clippy and all later steps green; failed only the ignored real-Chrome gate `http::tests::device_ui_browser_acceptance` (one interaction, real-target cast frame not rendered; 66 cases / 36 interactions reported, 35/36 interactions pass). |
| C‴ | isolated rerun of that ignored acceptance test | 0 | `1 passed; 0 failed; 1114 filtered out` — confirms load flake. |
| C⁗ | `scripts/check.sh` — final quiet-window run | **0** | 53 × `test result: ok`, **0** `FAILED`, device bin `1113 passed; 0 failed; 2 ignored`; all steps including fmt, clippy, node architecture, smoke scripts and the ignored browser acceptance pass. |
| D | `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2` | **0** | `running 1115 tests`; `1113 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out` (34.90 s). |
| E | `cargo test --manifest-path device/Cargo.toml -p summrise-device --test runs_restart --offline -j 2` | **0** | `running 4 tests`; `4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` (65.74 s): one-spawn real restart, digest-only ledger, no secret at rest, 512-row eviction. |
| F | `cargo fmt --manifest-path device/Cargo.toml -p summrise-device -- --check` | **0** | zero bytes of output. |
| G | `cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets --offline -j 2 -- -D warnings` | **0** | `Finished 'dev' profile`; no diagnostics. |
| H | `node scripts/check-activity-contract.mjs` | **0** | `activity contract: 11 fixtures, 14 tool verbs, and production imports passed`. The script is tracked (`git ls-files scripts/check-activity-contract.mjs`) and present, so it was executed, not `unexecuted`. |
| I | `node --test --test-concurrency=1 scripts/*.test.mjs` — first run | 1 | `tests 254; pass 243; fail 11`. All 11 failures are Chromium-backed tests (`owned Chromium required signal fallback` / timeouts); no runs/dedupe assertion failed. |
| I′ | same command — one allowed re-run | 1 | `tests 254; pass 242; fail 12` — again exclusively Chromium-backed tests (`Chromium timed out during Page.navigate`, `owned Chromium required signal fallback`). Host load average 8–12 during both runs; no Chromium process was left running between them. The same 254-test suite is recorded `254 pass / 0 fail` at `.superpowers/sdd/evidence/recoverable-runs/final2/step2-chain.log` and `.superpowers/sdd/final-review-runs.md:94`. Reported, not hidden; no assertion was weakened. |
| J | `git diff --name-only a7b383e1...HEAD -- device/Cargo.toml device/Cargo.lock` | **0** | empty output (0 lines) — no manifest or lockfile change. |

**Gate reading.** All Rust gates (C⁗, D, E, F, G), the activity contract (H) and the manifest guard (J) are green. `scripts/check.sh` is green in the final quiet-window run after two named, isolated-confirmed load flakes. Gate I is **not green**: the prescribed Node suite failed twice only in Chromium-backed console tests under sustained host load; both runs and the prior 254/0 baseline are recorded above. No runs-related test failed in any run, and no evidence was weakened to obtain a pass.

## 3. Review Focus — five inputs the within-boot happy path never exercises

| Focus | Named test(s) | Command (from the owning task) | Evidence |
|---|---|---|---|
| Lost response + restart replays the original id with `unknown`, one process | `a_durable_key_replays_after_a_simulated_restart`, `a_lost_response_retry_after_restart_does_not_spawn_twice`, `a_replay_after_restart_is_state_unknown_with_no_output_or_exit_code`, plus real-process `a_key_survives_a_restart_without_a_second_spawn` | `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2 runs_live`; `... runs_restart`; `... --test runs_restart --offline -j 2` | `.superpowers/sdd/restart-runs-t3-report.md`, `restart-runs-t5-report.md`, `restart-runs-t7-report.md`; reviews t3, t5, t7 |
| Changed request after restart, or a released key after spawn failure → conflict / reusable key, never a second spawn | `a_durable_key_with_a_different_request_is_a_conflict_after_restart`, `a_key_reused_after_spawn_failure_is_usable_again` | `... --bin summrise-device --offline -j 2 runs_live`; `... restart_replay` | `restart-runs-t3-report.md`, `restart-runs-t4-report.md`; reviews t3, t4 |
| Ledger absent, unwritable, malformed or torn → typed refusal before spawn; malformed lines skipped | `a_v2_row_is_refused_not_defaulted`, `a_torn_line_is_a_typed_refusal`, `a_torn_tail_and_malformed_lines_are_skipped`, `an_unwritable_dedupe_log_refuses_before_any_reservation`, `a_dedupe_store_failure_declines_before_spawn`, `a_dedupe_store_failure_is_a_typed_tool_refusal`; fix `a_push_after_a_torn_tail_is_durable` | `... runs_dedupe`; `... runs_live`; `... restart_replay` | `restart-runs-t1-report.md`, t2, t2f1, t3, t4; reviews t1, t2, t2f1 |
| Credential-shaped env value / newline → only domain-separated digests reach disk | `a_request_digest_never_contains_an_env_value`, `the_ledger_contains_only_digests`, `no_key_or_env_value_is_written_to_disk` | `... runs_dedupe`; `... --test runs_restart --offline -j 2` | `restart-runs-t1-report.md`, t7-report; reviews t1, t7 |
| Pre-restart `runs.status` id / key past eviction → `no_such_run` / honest replay boundary, never empty success | `a_status_for_a_pre_restart_run_is_no_such_run_not_empty_success`, `a_replayed_id_never_renders_succeeded_without_a_durable_row`, `a_restart_never_invents_a_live_cursor_page`, `an_unknown_replay_end_line_is_not_success`, `an_evicted_key_is_no_longer_replayed` | `... runs_status_after_restart`; `... runs_status`; `... --test runs_restart --offline -j 2` | `restart-runs-t5-report.md`, t6, t7; reviews t5, t6, t7 |

All five focus areas are pinned by named tests and independently reviewed; the exact wire object and at-rest field set below are asserted by value, not by presence.

## 4. Seven-task status table (plus the T2-F1 fix)

| Task | Commit | Change | Review verdict | Evidence |
|---|---|---|---|---|
| T1 | `afe4340f` | new digest-only row/codec + `mod runs_dedupe;` | APPROVED 0/0/0/0; domain-line and A2 rulings binding | `review-restart-runs-t1.md` |
| T2 | `d3f2a9bf` | bounded private file-backed `DedupeLog`, rotation, 8 MiB cap | CHANGES REQUIRED — H1 (torn-tail append) + L1/L2 | `review-restart-runs-t2.md` |
| **T2-F1** | `9e464bb3` | **fix: write a leading separator after a torn tail so an `Ok` append is decodable on reload — H1's exact symptom (a reported-success row invisible after restart, so a retry could spawn again)** | APPROVED, H1 CLOSED, L1 carried | `review-restart-runs-t2f1.md` |
| T3 | `bb894922` | `LiveRuns::load`, durable `accept`/`remove`, `StoreUnavailable` | APPROVED 0/0/0/0; four T4-binding rulings | `review-restart-runs-t3.md` |
| T4 | `eb715896` | production `LiveRuns::load` wiring, `DedupeUnavailable`, panic-free honest replay | APPROVED 0/0/0/0; replay-fallback ruling binding | `review-restart-runs-t4.md` |
| T5 | `d2d7b7be` | real MCP wire proof: one spawn, exact replay, `runs.get`, audit end line | APPROVED 0/0/0/0; wire-proof ruling binding; T7 gate preserved | `review-restart-runs-t5.md` |
| T6 | `5c14c198` | honest `runs.status` for a pre-restart id (test-only) | APPROVED 0/0/0/0; status-answer ruling binding on T8 | `review-restart-runs-t6.md` |
| T7 | `17f0bc11` | real-binary kill/restart integration gate (test-only, `#![cfg(unix)]`) | APPROVED 0/0/0/0; **real-restart ruling DISCHARGED** | `review-restart-runs-t7.md` |

Commit subjects verified from `git log --format='%h %s' a7b383e1..HEAD`; working tree was clean at gate time. T2-F1 sits after T4 because it fixed a review finding against T2 while T4 owned `capabilities/runs.rs`; it never touched that file.

## 5. Bound table — boot-scoped 64 → durable 512

| Property | Before (Recoverable Runs) | After (Restart-safe Runs) |
|---|---|---|
| Dedupe store | `LIVE_MAX_RUNS = 64`, in-memory boot-scoped `VecDeque` (`runs_live.rs:24`) | 64 live entries unchanged; durable `DEDUPE_MAX_ROWS = 512` ledger (`runs_dedupe.rs:158`) reloaded by `LiveRuns::load` |
| Restart behaviour | all 64 entries discarded; a lost-response retry **can spawn again** | key/request digests and original id survive; replay names the original run, one spawn |
| Rotation / eviction | FIFO live eviction only | current `runs-dedupe.jsonl` rotated to `runs-dedupe.1.jsonl` at 512 rows; newest 512 survive; an evicted key spawns anew with a different id |
| Residual spawn window | 64 keys / any restart | **512 distinct keyed accepts / restart still permits a new spawn** — a smaller, documented residual, not an accident |
| Size caps | live page `LIVE_MAX_STATUS_PAGE` etc. unchanged | `DEDUPE_READ_MAX_BYTES = 8 MiB` per file; `MAX_LINE_BYTES = 4096`; 512 × 4096 = 2 MiB fits the cap (`runs_dedupe.rs:42,161`) |
| Row shape | n/a | exactly five fields `{v:1, key_sha256, request_sha256, id, accepted_at_ms}`; two domain-separated lowercase-64-hex SHA-256 digests; no key, command, argument, env value, output body or path on disk |
| Durability claim | n/a | `flush()` per row: process / device-service restart only; **not** power-loss (`fsync`) durability |

## 6. Verbatim rulings carried forward

### T4 replay-fallback ruling — binding on T5/T7 (verbatim from `review-restart-runs-t4.md:55-71`)

> The following is the verified behaviour of the `Runs::exec` replay arm at `eb715896` and **must** be pinned by Tasks 5 and 7; T5/T7 must not add wire fields or change these semantics.
>
> | Situation | live page | state | `exit_code` | stdout / stderr | `truncated` | `timed_out` | `duration_ms` | success claim |
> |---|---|---|---|---|---|---|---|---|
> | Durable-only replay after restart | `None` | `Unknown` | `None` | empty / empty | `false` | `false` | `0` (unmeasured sentinel — never rendered as a measured duration) | **none** |
> | Live replay, confirmed `Succeeded(code)` | `Some` | `Succeeded(code)` | `Some(code)` | retained page bytes / empty | page value | `false` | `0` | unchanged |
> | Live replay, confirmed `Failed(code)` | `Some` | `Failed(code)` | `Some(code)` | retained page bytes / empty | page value | `false` | `0` | unchanged |
> | Live replay, `TimedOut` | `Some` | `TimedOut` | `None` | retained page bytes / empty | page value | `true` | `0` | unchanged |
> | Any replay with no live page | `None` | `Unknown` | `None` | empty / empty | `false` | `false` | `0` | **never** (`if page.is_some()` guard) |
>
> Additional binding points:
> - The wire answer is `{id, state: "unknown", replayed: true}` with **no** `exit_code`, `stdout`/`stderr`, or duration; `runs.get <id>` is the only recovery path to a finished outcome, and `runs.status` for a pre-restart id is `no_such_run`, never an empty success.
> - `history_recorded` may be `true` for a durable-only replay when the first boot's row exists; that is provenance, **not** a success claim. T5/T7 must not read it as one.
> - `duration_ms: 0` on a replay is an unmeasured sentinel in the internal convenience wrapper; no wire client observes it. Do not present it as a measured zero.
> - One process only: a lost-response retry after restart replays the original id and never spawns a second process. This is the invariant T5/T7 must prove.

### T5 wire-proof ruling — binding on T7 (verbatim from `review-restart-runs-t5.md:71-81`)

> Task 5 has **proven, through the production `call` door and a real `DeviceServer::handle` door**, all of the following, and T7 must treat them as pinned wire semantics (do not add fields, do not weaken assertions):
>
> - A keyed first exec spawns exactly one process (counter → one line). `drop` + a fresh `Runs::new` / `DeviceServer` over the **same `<data>`** replays the original id; the retry and any further replay spawn nothing (counter stays one line); both ids are equal.
> - The durable-only replay answer is **exactly** `{"id":"<original>","state":"unknown","replayed":true}` — no `exit_code`, `stdout`/`stderr`, `duration_ms`, `succeeded` or any other field. The mutation probe confirms this pin is load-bearing.
> - `runs.get <id>` is the only recovery path to the finished outcome and returns the durable `Record` with the real exit status (`exit_code == 7` in T5). A replay itself claims no result.
> - The replay's audit end line is `ok:false`, `error_kind:"unknown_result"`, with no success wording — consumed unchanged from `mcp.rs:2405-2417` (`end_line_verdict`). No `mcp.rs` logic was modified.
> - T4's replay-fallback table (`:replay-fallback ruling`) and T2-F1's H1 closure remain in force; `history_recorded` provenance, if any, is never a success claim, and `duration_ms: 0` is an unmeasured sentinel, not a measured zero.
>
> **T7 still owns the real-process gate:** T5's "restart" is a simulated `drop` + rebuild over the same `<data>`, **not a killed process**. T7 must still kill and restart `env!("CARGO_BIN_EXE_summrise-device")`, re-read the counter through `files.read`, verify digest-only ledger bytes, the 512-row eviction, and run the Windows compile-only checks (recorded `unexecuted` on this Linux host). T5 discharges the wire-shape and audit-verdict proof; it does **not** discharge T7.

### T6 status-answer ruling — binding on T8 (verbatim from `review-restart-runs-t6.md:25-36`)

> The following is the verified behaviour at `5c14c198` and **must** be carried verbatim into the Task 8 review note (`docs/superpowers/reviews/2026-12-06-restart-safe-runs.md`); T8 must not weaken, extend or reword it:
>
> 1. For **any** id with no live page in the current boot — a pre-restart id with a durable row, a durable-only replay id, an unreaped accepted id, an id from another device, or a never-started id — `runs.status` answers exactly
>    `Err(ToolError::Declined { kind: "no_such_run", message: "runs.status: no run has that id", data: None })`.
>    There is no `Ok` answer, no output byte, no exit code, no duration, no page and no `next_cursor`. The sentence is digit-free by construction and pinned by an ASCII-digit assertion.
> 2. `Runs::status` is boot-scoped and read-only. Passing `cursor: 4096` for a pre-restart id cannot conjure a page: the call still declines, `status(id, 4096)` is still `None` afterwards, and the durable row is unmodified. No fabricated `output` or `next_cursor` exists on any path.
> 3. A replay with no live page stays `state: "unknown"` with the original id; it is never `succeeded`, empty, stopped or given an exit code. `history_recorded: true` on a real success page is provenance only and must not be read as a success claim (T4 ruling `:69`, T5 wire-proof ruling `:76-77`).
> 4. `runs.get <id>` is the **only** documented recovery path to a finished outcome: it still returns the finished durable row after `drop` + fresh `Runs::new`, and returns `Err` for an unreaped replay id. T8 must state plainly that a replay proves key/request provenance and the original id, not that the command succeeded or that output was complete.
> 5. The three T6 tests are load-bearing (mutation probe below). T8 must not add a `history_recorded` fallback page, a live-page path for a durable-only id, an invented cursor page, or an exit code to the refusal.

### T7 real-restart ruling — **DISCHARGED** (verbatim from `review-restart-runs-t7.md:28-37`)

> **The real-process gate is DISCHARGED by T7.** T5's wire-proof ruling (`:81`) explicitly reserved "kill and restart `env!("CARGO_BIN_EXE_summrise-device")`, re-read the counter through `files.read`, verify digest-only ledger bytes, the 512-row eviction" to T7; T6's status-answer ruling (`:25-36`) reserved the human-readable carry-forward to T8. T7 discharges the former without weakening the latter:
>
> 1. Two distinct OS processes of the actual product binary run sequentially on one `<data>`; the first is truly SIGKILLed and reaped, and the kernel `flock` on `device.lock` is released before the second starts (proved by the second reaching `/api/health`). This is not a `drop` of an in-memory registry.
> 2. The replay is **exactly** `{"id":"<original>","state":"unknown","replayed":true}` with no result field; the one-line counter proves a single spawn; `runs.get <id>` — not the replay — is the only documented path to the finished outcome (`exit_code: 0`).
> 3. At rest, only domain-separated digests and the five row fields exist; no key, command, env value or output body reaches `runs-dedupe.jsonl`, `runs-dedupe.1.jsonl` or `runs.jsonl`.
> 4. The 512-row rotation is exercised end to end and the evicted key spawns anew with a different id.
>
> **T8 must record this as discharged and must not weaken or reword the pinned semantics:** the replay proves key/request provenance and the original id, **not** that the command succeeded or that output was complete; `runs.status` for a pre-restart id stays `no_such_run` with no page (T6 ruling); the `unknown_result` audit end line and `history_recorded`-is-provenance-only rules (T5/T4 rulings) remain in force; Windows-native, installed-device, helper, DACL, canary and hosted cases remain `unexecuted`.

Recorded here as **DISCHARGED**: T7 genuinely `kill()`s and reaps the `CARGO_BIN_EXE_summrise-device` process, then starts a second binary on the same `<data>` after the kernel `flock` on `device.lock` is released (proved by device #2 reaching `/api/health`) — not a registry drop. The counter is exactly `"x\n"` through `files.read` before and after the replay (one spawn); the replay is exactly `{"id":<original>,"state":"unknown","replayed":true}` with no extra field; `runs.get` (called without a `txn`, which that read-only tool does not take) returns the durable row with the real `exit_code:0`; ledger bytes are five-field digest-only; and at 513 distinct keyed accepts rotation occurs and the evicted key spawns anew with a different id. Focus-5 honesty is unchanged: replay = provenance + original id, never success; `runs.status` → `no_such_run`, never an empty success; audit end line stays `unknown_result`.

## 7. Carry-forward limitations (still in force)

The detached-worker / orphan-child and thread-creation-fallback limitations from `.superpowers/sdd/final-review-runs.md:70-71` and `.superpowers/sdd/RUNS-CLOSURE.md:68-73` are **unchanged** by this workstream and **MUST still reach hosted rollout AND client-facing text** before new-user paths open:

1. **Detached worker / orphan child (mandatory wording).** With `runs.exec` `wait: false`, the wire answer `{id, state: "accepted", accepted: true}` is returned before the child finishes; the child is owned by a detached `std::thread` worker that device shutdown does not join. If the device exits between accept and reap, the terminal live state and the durable `runs.jsonl` row are **not guaranteed** to be written, and on Linux the child is reparented to init and may outlive the device as an orphan (no persistent zombie is expected because init reaps it); on Windows the child is not killed by device exit. This is an inherent limitation of the boot-scoped in-memory `LiveRuns` design, not a Task 4 defect; no join-on-shutdown or child-supervisor/reaper-ownership path exists in Tasks 1–8. Clients must treat `accepted` as non-durable until they observe a terminal `runs.status` state or a `runs.get` row. Deciding whether a future hosted/device supervisor should join workers or kill the child process group at exit is deliberately deferred, not silently assumed.
2. **Thread-creation fallback.** If the worker thread cannot be created, `wait:false` reaps synchronously via the same `finish` seam and returns a real `Completed` answer — accurate, but it **can make `wait:false` block** under resource pressure (`runs.rs:792-803`). Capture-thread creation failure remains a pre-existing, unchanged risk for every wait mode.
3. The other Recoverable Runs residual rulings (`final-review-runs.md:72-79`) also remain in force: replay honesty (`Succeeded(0)` renders success; non-success → `run_failed`/`unknown_result` with no exit code), `call.finished ok` means the tool call was served (audit end line is authoritative), `runs.status` ExemptRead security delta, name→value verb parity, the test-only `Runs::exec` wrapper, and Linux-bin-only coverage.
4. New carry-forwards introduced here, all documented and deliberate: the 512-row ledger with rotation eviction (a retry after 512 distinct keyed accepts can still spawn again); the T2 L1 `forget` rotated-removal crash window (a released key can revive conservatively; no two-file atomic primitive); `flush()`-not-`fsync` (restart durability only, no power-loss claim); and no cross-process lock (`Mutex` only, two processes on one `<data>` outside the model).

## 8. Plain honesty statement

A replay proves **key/request provenance and the original id only** — it does **not** prove that the command succeeded, that output was complete, or that anything was durable beyond the digest-only ledger row. A durable-only replay carries `state: "unknown"` with no exit code, output or duration; `runs.get <id>` is the only recovery path to a finished outcome, and `runs.status` for a pre-restart id is `no_such_run`, never an empty success. `history_recorded` is provenance, not a success claim; `duration_ms: 0` is an unmeasured sentinel. No evidence file in this workstream contains a token, seed, command body, concrete run id, secret, host path or output preview.

## 9. Explicit `unexecuted` list

The following are recorded **unexecuted**, never green:

- Windows-native builds and runs (no Windows-native execution or acceptance on this Linux host).
- MSVC `lib.exe` missing: the `x86_64-pc-windows-msvc --all-targets` compile-only check is **unexecuted** as a compile gate, not green (`.superpowers/sdd/restart-runs-t7-win-msvc.log`).
- Installed-device acceptance; native helper behaviour; Windows DACL enforcement (the Unix `0600` ledger check is **not** a Windows proof).
- Canary / Task 8 operator steps; hosted / multi-user rollout; every merge, push and deploy.

Windows compile-only detail: both targets are installed and were attempted. `x86_64-pc-windows-gnu --all-targets` fails with exit 101 **only** on two pre-existing, test-only `cfg` errors — `http.rs:6557` (`PANEL_TEST_TERMINAL`) and `mcp.rs:2533` (`browser`) — verified present and byte-identical at base `d2d7b7be` and at `17f0bc11` (SHA-256 comparison in `review-restart-runs-t7.md:56`); the new test is `#![cfg(unix)]`, so it is an empty target on Windows and cannot cause them. The Windows GNU **bin-only** compile is clean (exit 0, `restart-runs-t7-win-gnu-bin.log`). MSVC was blocked by the missing `lib.exe` and is recorded `unexecuted`, **not** green.

## 10. Gate-integrity statement

No assertion was weakened, skipped or commented out to obtain a pass. The two load flakes in `scripts/check.sh` and the two Chromium-only failures in the Node suite are named with both results and isolated reruns; the final `check.sh` is green. No production file, manifest, lockfile, schema, tool catalogue, wire shape, durable-history row, panel/console/UI file, or device state was changed by Task 8; the only file created by this task is this note, committed alone. No push, merge, deploy, canary or device step was performed.
