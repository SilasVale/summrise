# Review — Honest Journal Rows, whole-branch gate

**Scope.** Branch `feat/honest-journal-rows`, base `a7b383e1` (Recoverable Runs closeout), whole-branch HEAD `001f57d4` (T6-F1). This note is the only file added by T7; no production symbol, manifest or lockfile is edited. All gates were run from the worktree root, serially, with `export PATH=/home/zss/.cargo/bin:$PATH`, `--offline -j 2`, dev/`test` profile (never `--release`), Node with `--test-concurrency=1`.

**Preconditions.** Step 1 `test -f docs/superpowers/reviews/2026-12-07-honest-journal-rows.md` exited **1** (FAIL) — the note was absent before it was written, as required. The worktree was clean at HEAD `001f57d4`. The worktree had no `device/console/web/node_modules`; a **gitignored** symlink to the main worktree's existing install was created before the Node/browser gates (`.git/info/exclude` confirms the path is ignored). No source or lockfile changed. `scripts/check-activity-contract.mjs` is tracked (`git ls-files --error-unmatch` exit 0), so it was executed, not recorded `unexecuted`.

## Gate table (actual exits and counts)

| # | Command (from worktree root) | Exit | Actual result / counts |
|---|---|---|---|
| 1 | `test -f docs/superpowers/reviews/2026-12-07-honest-journal-rows.md` | **1** | FAIL as expected — note absent (Step 1 proof). |
| 2 | `ps -eo comm \| grep -cE '^(cargo\|rustc)$'` | — | Load observation only, not a correctness gate; values recorded below. |
| 3 | `cargo test --manifest-path device/Cargo.toml -p summrise-device --bin summrise-device --offline -j 2` | **0** | `test result: ok. 1107 passed; 0 failed; 2 ignored; 0 measured; 0 filtered out; finished in 125.53s` (guard 3 → 7). |
| 4 | `cargo test --manifest-path device/Cargo.toml -p summrise-core --offline -j 2` | **0** | Two test binaries: `134 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out` and doctests `0 passed; 0 failed; 0 ignored` (guard 6 → 4). |
| 5 | `cargo fmt --manifest-path device/Cargo.toml -p summrise-device -- --check` | **0** | Zero output lines — clean (guard 4 → 3). |
| 6 | `cargo clippy --manifest-path device/Cargo.toml -p summrise-device --all-targets --offline -j 2 -- -D warnings` | **0** | `Finished dev profile [unoptimized] target(s) in 2m 15s`; zero warnings, zero errors (guard 4 → 5). |
| 7 | `node scripts/check-activity-contract.mjs` | **0** | `activity contract: 11 fixtures, 14 tool verbs, and production imports passed`. |
| 8 | `node --test --test-concurrency=1 scripts/*.test.mjs` | **1** (both attempts) | See "Flakes and retries" below. No journal-related test failed. |
| 9 | `node scripts/check-architecture.mjs` | **0** | `architecture: ok — 16 workspace packages, 27 workspace dependency edges, 0 upward`. |
| 10 | `npm --prefix device/console/web run typecheck` | **0** | `tsc --noEmit`, no diagnostics. |
| 11 | `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=/usr/bin/google-chrome npm --prefix device/console/web run gate:browser` | **0** | `browser-gate: PASS — 281 steps, 21 bytes written, marker echoed, too-old cursor refused 1x, paged 1 limited read(s) from 1024, stream resumed at 1050` (guard 4 → 3). Real headless Chrome on this build host; **not** device acceptance. |
| 12 | `git diff --name-only a7b383e1...HEAD -- device/Cargo.toml device/Cargo.lock` | **0** | Empty output, 0 lines — as expected. |

The five named Review Focus tests and the whole-worktree census guards were confirmed present as `... ok` by name in gate 3's full device-bin output: `an_unknown_replay_journal_row_is_not_a_success`, `journal_day_counts_an_unknown_replay_as_a_failure`, `a_failed_replay_journal_row_says_run_failed_without_an_exit`, `a_files_read_journal_row_has_no_outcome_no_run_id`, `a_denied_journal_row_carries_the_same_error_kind_without_a_leak`, `the_audit_and_the_journal_agree_on_one_verdict`, `every_panel_denial_publisher_emits_one_verdict_name`.

## Flakes and retries (honest accounting)

Gate 8 (`node --test --test-concurrency=1 scripts/*.test.mjs`) did **not** reach exit 0 on either full-block attempt:

- **Attempt 1:** exit **1**, `tests 254, pass 220, fail 34`, duration ~414 239 ms. All 34 failures were in `scripts/device-ui-browser.test.mjs`; every error was a browser-harness shutdown timeout (`owned Chromium required signal fallback` / `the exact owned browser did not exit after the external close`) raised from the harness `stop()` cleanup path, not from an assertion about journal or device behavior. Guard after the block: 12 concurrent `cargo`/`rustc` processes from other workstreams.
- **Attempt 2 (single prescribed retry):** exit **1**, `tests 254, pass 229, fail 25`, duration ~275 914 ms. Twenty-four failures were again `scripts/device-ui-browser.test.mjs` and one was `scripts/device-ui-a11y.test.mjs`; the same cleanup-timeout class. Guard 10 → 7.
- **Isolation check:** one representative failing test re-run alone (`node --test --test-concurrency=1 --test-name-pattern=… scripts/device-ui-browser.test.mjs`) exited **0**, `tests 1, pass 1, fail 0`. This confirms a pre-existing, load-sensitive browser cleanup flake, not a real behavioral failure.
- No assertion was weakened, no test was disabled, and no journal-related test appears among the failures. The gate is reported as it ran (two non-zero full-block exits plus the isolated green), **not** as a green gate. The browser gate (gate 11) is a separate, clean, exit-0 result and is not presented as device acceptance.

The zero-cargo-process load observation was unreachable throughout (values 2–12 across the sequence, other workstreams building continuously). All cargo invocations were serialized, `--offline -j 2`, dev profile, one at a time from this task; no `--release`, no parallel cargo from this task.

## Review Focus verdicts

| Focus | Verdict | Pinning tests (all `... ok` in the 1107/0/2 full device bin) |
|---|---|---|
| Executor-unconfirmed (`unknown`) replay presented as a finished call must never be counted as success | **PASS** — replay row is `ok:false` with `error_kind:"unknown_result"`, no success wording, no fabricated exit; the day counter books one failure, never a success | `an_unknown_replay_journal_row_is_not_a_success` (row `ok:false`, no `success`/`succeeded`/`completed`/`done`/`exit `; envelope `error_kind:"unknown_result"`), `journal_day_counts_an_unknown_replay_as_a_failure` |
| Replay of a failed/timed-out run must say `run_failed` with no exit code or success wording | **PASS** — `ok:false`, `error_kind:"run_failed"`, no `outcome`, no numeric exit on the row | `a_failed_replay_journal_row_says_run_failed_without_an_exit` |
| Ordinary tool answer carrying a credential-shaped body must yield no verdict fields, no payload relay, no leak | **PASS** — no `outcome`, no `run_id`, no `payload` key, sentinel absent from the projected row | `a_files_read_journal_row_has_no_outcome_no_run_id` (plus `a_projected_journal_row_has_no_secret_and_no_payload`, `a_journal_row_never_carries_a_command_an_arg_or_output`) |
| Refusal / unwritable / closed-session path must be one honest denial name with no invented success or leaked message | **PASS** — `call.denied`, `ok:false`, `error_kind == reason`, no secret/path/argument/output in any verdict field | `a_denied_journal_row_carries_the_same_error_kind_without_a_leak` (plus the panel-denial behavioral and census tests below) |
| Cross-surface drift (audit honest, journal not) must be impossible through a second verdict path | **PASS** — one pure contract feeds both surfaces; whole-branch lint and the activity contract are clean | `the_audit_and_the_journal_agree_on_one_verdict`; whole-branch gate 6 (`clippy --all-targets -- -D warnings`, exit 0) and gate 7 (`check-activity-contract.mjs`, exit 0) |

## Binding rulings carried into this review

**One verdict source.** `end_line_facts` is the sole producer of `ok` / `error_kind` / `outcome` / `run_id` for both the audit `end` line and `call.finished`. Clippy on all targets with `-D warnings` and the whole-branch gate confirm no second extraction path exists. A future change that derives `ok` or `error_kind` anywhere else regresses T1/T2 and breaks audit/journal parity.

**Panel-denial ruling — all seven production publishers.** A non-vacuous whole-worktree census (`git grep -n 'call\.denied'`) at the whole-branch HEAD `001f57d4` returned **64** matches across **19** tracked files; with this note present at `15c91f8e` it returns **67** matches across **20** tracked files (the +3/+1 are this note's own mentions). That census found exactly **seven** production `call.denied` publishers and no eighth: **four** in `device/device/src/mcp.rs` (audit-unwritable direct publish, `ToolError::Declined`, generic error arm, shared pre-dispatch `audit_denial`) and **three** in `device/device/src/http.rs` (panel-begin refusal, panel-begin audit-unwritable, panel-end `Some(kind)`). Every one of the seven carries `error_kind` byte-identical to `reason`, `ok:false`, **inside the same JSON payload literal**, with one closed-name extraction feeding both fields where a computed name is used — no second derivation. `error_kind` is a closed `&'static str` name only: never a message, argument, path, secret, command, output body, tool name or fabricated exit code. The tool name appears **only** in `tool`, never in either verdict field (`reason`/`error_kind`); the earlier literal "no tool name anywhere on the row" is formally retired because T4's allow-list must project `tool` to identify the denied call. Behavioral coverage is a real `journal.read` assertion on a projected panel denial (publisher → bus → `machine_row` → `journal.read`) plus the non-vacuous static census `every_panel_denial_publisher_emits_one_verdict_name`, which enumerates each production publish literal with disjoint windows and failed under an independent RED. Test-only `call.denied` fixtures are deliberately left without `error_kind` and were not changed: T5's count rule reads published `ok` only. No production publisher beyond the seven exists.

**Projection policy and the `txn.*` exception.** `machine_row` projects the allow-listed keys with a plain allow-list on **every** `call.` row; it adds no reader-side tool filter. `summarize_outcome` has a `txn.*` arm that returns a bounded transaction state word for accepted `txn.*` calls, so such rows legitimately carry `outcome` for audit parity. Plan §38's parenthetical ("`None` for every tool except `runs.exec`", "no field on any other tool's row") is **factually wrong** about that arm; a stricter `runs.exec`-only reader filter added here would desync `journal.read` from the audit `end` line. No stricter filter was introduced. The standing projection has no `payload` key and no generic relay (only `payload_bytes`).

**`journal.day` failure counting.** The `failed` number counts **call failures only**: for each `call.finished` / `call.denied` row, `row_failed` reads the single published `ok` (`!= Some(true)`); missing, null, non-boolean and `false` all fail. `call.started` rows never enter the count (door resolution only); `txn.` prefixes change nothing; denials count as one call and one failure. `journal.day` **never consults `error_kind`**, `outcome`, `run_id`, exit status or a tool answer. The mixed-window drift pin asserts `{"calls":4,"failed":1}` — a confirmed succeeded replay (`ok:true`) does not cancel an unconfirmed replay's failure. The production edit in T5 was a naming refactor of a byte-equivalent expression plus pins, not a behavior repair.

**Succeeded replay outcome.** A wire replay answers with a state word and no observed `exit_code`; the one verdict source therefore yields `outcome:"succeeded"` on that row, **not** `"exit 0"`. `"exit 0"` is printed only for a real blocking run whose answer actually carried an observed `exit_code:0`, pinned by a separate test. Inventing an exit for a replay would require a second verdict path or a wire-shape change, both forbidden. One committed test name still says "exit" while asserting the state word; the behavior is additionally pinned by explicitly named projection tests, and the name debt is recorded rather than rewritten.

## Unexecuted (never green)

- Windows-native builds and runs.
- Installed-device acceptance (no browser gate result is presented as device acceptance).
- Native helper.
- Canary / Task 8.
- Hosted / multi-user service.
- Every merge, push, deploy (operator-gated; none performed).

## Honesty statement

An honest journal row proves **what the device asserted about a run** — the verdict the device published on its own bus — not that the command was correct, not that the output was complete, and not that the result is durable. The counts above are call-failure counts, not execution judgments.

## Carry-forwards (unchanged by this workstream)

The 512-row / 64-entry boot-scoped dedupe eviction and the detached-worker / orphan-child residuals from the Recoverable Runs closeout remain **unchanged** and are **not discharged** here: dedupe is boot-scoped, so a lost-response retry after restart (or a key replayed after eviction) can spawn a second run; accepted runs with `wait:false` are not exit-durable, the terminal live state and durable ledger row are not guaranteed if the device exits between accept and reap, the child may be reparented or survive device exit, and no join-on-shutdown or supervisor/reaper ownership path exists. These must still reach **hosted rollout and client-facing text** before new-user paths open — hosted must persist dedupe or carry the warning, and clients must treat `accepted` as non-durable until a terminal `runs.status` state or a `runs.get` row is observed. No hosted deployment or client-facing-text change is authorized or performed by T7.

## Conclusion

The branch's production verdict path is single-source and honest across audit and journal, all seven denial publishers carry one static verdict name, `journal.day` counts call failures from `ok` only, and the projected `journal.read` row relays no payload. Gates 3–7 and 9–12 exited 0; gate 8 exited 1 on two attempts solely from a pre-existing, load-sensitive browser cleanup timeout, with one isolated green and no weakened assertion. No merge, push, deploy or device acceptance was performed.
