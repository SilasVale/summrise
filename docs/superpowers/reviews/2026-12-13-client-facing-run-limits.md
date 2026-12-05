# Client-Facing Run Limits — committed gate note (T7 of the 2026-12-13 workstream)

Branch `feat/crl-r13`, worktree `.superpowers/worktrees/crl-r13`, base `e848beeb`. Recorded per plan
`2026-12-13-next-workstream.md:337-379` (T7 Step 3). This note is the committed disclosure evidence;
it discharges the pre-hosted-rollout text obligation in `.superpowers/sdd/RUNS-CLOSURE.md:68-86` and
`final-review-console-runs.md:172-173`. It is **not** integration authorization.

## Resolved variant and filesystem evidence

Resolved **dedupe=durable512 / exit=supervisor / worker=typedRefusal**, selected by the files present at
the base (plan rebase rule `:21`), not by the plan's superseded fallback literals. Sentinels present:
`device/device/src/runs_dedupe.rs`, `device/device/src/runs_pending.rs`, `device/device/src/runs_exit.rs`.
Pin: `the_selected_variant_matches_the_files_on_disk` passed (T7 gate (a)); no hardcoded value in the
resolver. No fixture sentence was changed to obtain green.

## Review Focus verdict (plan `:38-44`)

| # | Failure mode / pinning test | Command | Observed |
|---|---|---|---|
| 1 | A `tools/list`-only client never sees the limit. T2 `a_runs_description_carries_the_resolved_limit_sentences`; T6 wire `the_runs_exec_description_on_the_wire_carries_the_limit_sentences` | `cargo test ... -p summrise-core --offline -j 2`; `cargo test ... -p summrise-device --bin summrise-device --offline -j 2 capabilities::runs` | core `1 passed` (lane B `:21-23`); core suite `182 passed/0 failed` (T7 fresh); wire `ok`, runs filter `66 passed/0 failed` (T7 fresh) — PASS |
| 2 | "Check status" shows state but no caveat. T4 `an_accepted_status_in_the_run_form_shows_the_full_limitation` (`RunForm.integration.test.tsx:305`), `a_terminal_status_in_the_run_form_shows_no_detail` (`:328`); RunsPage `the_history_status_card_shows_the_same_full_limitation` (`RunsPage.test.tsx:971`) | `npx vitest run` (cwd `device/console/web`) | 109 files / 2047 tests passed, exit 0 (T7 fresh); focused 2/2 + 17/17, 2/2 + 34/34 (lane C `:24-27`) — PASS |
| 3 | Docs/UI copy drifts after rebase. T1 `a_mutated_rust_sentence_is_refused`, `a_mutated_typescript_sentence_is_refused` | `node --test --test-concurrency=1 scripts/check-run-limits.test.mjs` | both mutation probes passed; `parity not established ... runs.rs` / `... runHonesty.ts` thrown (lane A `:24-34`); T7 6/6 — PASS |
| 4 | A superseded fact shipped as true. T1 `the_selected_variant_matches_the_files_on_disk` + this clause table | gate (a) + clause table below | variant matches files; the three stale RUNS-CLOSURE facts are marked `superseded-by-base-code` with `file:line`, never copied — PASS |
| 5 | Disclosure becomes a second channel / blind retry. T1 `no_sentence_echoes_a_secret_path_or_command`; T5 browser-gate `statusReads === 1` | gate (a); browser gate script | privacy probe passed; bundled-Chromium gate `the one press made 1 bounded runs.status read`, neutral chip unchanged (lane C `:34-35`) — PASS |

## Task / commit table

| Task | Owner lane | Files | State |
|---|---|---|---|
| T1 | A | `device/run-limits/v1.json`, `scripts/check-run-limits.mjs`, `scripts/check-run-limits.test.mjs` | uncommitted; Lead commits |
| T2/T6 | B | `device/core/src/capabilities/runs.rs`, `device/device/src/mcp.rs` | uncommitted; Lead commits; Rust review APPROVE (`crl-review-rust.md:2`) |
| T4/T5 | C | `device/console/web/src/{runHonesty.ts,runHonesty.test.ts,RunForm.tsx,RunForm.integration.test.tsx,RunsPage.tsx,RunsPage.test.tsx}`, `device/console/web/scripts/browser-gate.mjs` | uncommitted; Lead commits |
| T7 | D (this note) | this file | uncommitted; Lead commits |

## Gate table (T7 fresh, verbatim counts)

| Gate | Command | Observed | Exit |
|---|---|---|---|
| (a) | `node --test --test-concurrency=1 scripts/check-run-limits.test.mjs` | tests 6 / pass 6 / fail 0 | 0 |
| (b) | `node scripts/check-run-limits.mjs` | `7 sentences, variants dedupe=durable512 exit=supervisor worker=typedRefusal`; `byte-for-byte identical` | 0 |
| (c) | `npx vitest run && npm run typecheck` | 109 files / 2047 tests passed; `tsc --noEmit` clean | 0 |
| (d) | `PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH=/usr/bin/google-chrome npm --prefix device/console/web run gate:browser` | **REPRODUCED FAILURE**: `browserType.launchPersistentContext: Timeout 180000ms exceeded`, `/usr/bin/google-chrome ... --remote-debugging-pipe`, no assertion reached — host env fault (lane C `:30-31`); same script + bundled Chromium PASS 290 steps / both disclosure assertions / 1 status read (lane C `:32-35`) | 1 (host) / 0 (bundled, lane C) — **not renamed green** |
| (e) | `node scripts/check-console-logic.mjs && node scripts/check-architecture.mjs` | `console-logic: ok`; `architecture: ok — 18 workspace packages, 29 edges, 0 upward` | 0 |
| (f) | `git diff --name-only e848beeb..HEAD -- device/Cargo.toml device/Cargo.lock` | empty (0 lines) | 0 |
| cargo core | `cargo test ... -p summrise-core --offline -j 2` | `182 passed; 0 failed`; doc-tests 0/0 | 0 |
| cargo device (focused) | `cargo test ... -p summrise-device --bin summrise-device --offline -j 2 capabilities::runs` | `66 passed; 0 failed`; wire test `ok` | 0 |
| fmt / clippy | `cargo fmt ... -- --check`; `cargo clippy ... --all-targets --offline -j 2 -- -D warnings` | no diff; `Finished dev profile`, zero warnings | 0 / 0 |

Guard `ps -eo comm | grep -cE '^(cargo|rustc)$'` = 0 before each cargo block. Classified pre-existing,
not caused by this change: full device-binary suite count 8 `capabilities::browser::tests::*` failures
(host-Chrome launch timeout, **0 runs-related**); whole-Node `scripts/*.test.mjs` teardown races in
untouched `scripts/device-ui-browser.test.mjs` (plan `:33`). Neither was renamed green.

## Verbatim clause table — RUNS-CLOSURE.md:69-73 to client-facing sentence

All seven literals are fixed in `device/run-limits/v1.json` and rendered by the one source: Rust guide
`GUIDE` and `runs.exec` description (`device/core/src/capabilities/runs.rs:15-21,26,46`) and TS
`RUN_LIMIT_DETAILS` / `runLimitDetail` (`device/console/web/src/runHonesty.ts:56-70,81-88`). Console
surfaces render only through `runLimitDetail`: `RunForm.tsx:296` `data-run-limit="form"` and
`RunsPage.tsx:504` `data-run-limit="history"`; no surface invents a second caveat.

| # | RUNS-CLOSURE fact | Client-facing sentence (v1.json) | Surface / verdict |
|---|---|---|---|
| 1 | Accepted runs are boot-scoped, not exit-durable; no terminal state or history row yet (`:71`) | `stable.accepted`: "The device accepted this run in memory for this boot only; the answer is not exit-durable, and the result is not recorded until you observe a terminal status or a history row." | Rust guide+desc; TS; RunForm `form`; RunsPage `history` — carried verbatim |
| 2 | Result unconfirmed: never success/failure/zero exit; do not retry, check the run id (`:71`, `:74`) | `stable.unknown`: "The result is not confirmed: it is never a success, a failure, or a zero exit, and no exit code has been verified. Do not run it again to find out; check the run id instead." | Rust guide+desc; TS; RunForm `form`; RunsPage `history` — carried verbatim |
| 3 | Replay names the original run, carries no exit code, is not a new result (`:74`) | `stable.replayed`: "A replay names the original run but carries no exit code; it is not a new result and adds no exit fact." | Rust guide+desc; TS (rendered for `unknown` via `runLimitDetail:87`); carried verbatim |
| 4 | Finished record lives in `runs.get`; nothing durable until the row is seen (`:71`) | `stable.finalRecord`: "A finished record lives in runs.get on this run id; until you see that row, nothing here is a durable result." | Rust guide+desc; TS (rendered for `no_such_run`); carried verbatim |
| 5 | Boot-scoped 64-entry dedupe; restart/eviction discards, retry can spawn again (`:68-69`) | `variants.dedupe.durable512`: "Dedupe is a bounded 512-row digest ledger on the device: after the oldest rows are evicted, a retry can still start a second process with side effects." | **superseded-by-base-code**: `device/device/src/runs_dedupe.rs:158` `DEDUPE_MAX_ROWS = 512`, file-backed ledger at `:152-155,313-320`; client sentence = durable512 variant above |
| 6 | Detached worker not joined, orphan child, terminal row not guaranteed, no supervisor path (`:71`) | `variants.exit.supervisor`: "A graceful device stop drains the worker within a bounded deadline and closes an unfinished run as interrupted with no exit code; a forced exit or a deadline overrun can still leave only an interrupted record, never an observed success, and writes already made are not undone." | **superseded-by-base-code**: `device/device/src/capabilities/runs.rs:1084-1089,1118-1119` bounded `drain_workers` joins live workers / kills group / closes `interrupted`; `device/device/src/runs_exit.rs:37-38`; client sentence = supervisor variant above |
| 7 | Thread-creation fallback reaps synchronously, can block `wait:false`, returns a real `Completed` (`:73`) | `variants.worker.typedRefusal`: "If the worker thread cannot be created, the device stops the child and refuses the call; no accepted answer is returned without an owning worker." | **superseded-by-base-code**: `device/device/src/capabilities/runs.rs:962-964` (never `Completed`, never an id), `:1014,1035` `Err(RunsError::WorkerUnavailable)`; `device/device/src/runs_pending.rs:202`; client sentence = typedRefusal variant above |

The three superseded clauses are NOT shipped as if still true; their client-facing replacements are the
variant sentences selected from base code. `source` (`v1.json:23`) is provenance only and is never rendered.

## Static-copy / privacy statement

Every limitation sentence is a fixed literal in `v1.json`; no interpolation of command, argument, run id,
host path, token, key, secret, output or pid. No sentence promises "sandbox", "succeeded", "exit 0",
"completed", "undone" or "automatically stopped". `no_sentence_echoes_a_secret_path_or_command` passed;
gate (d) bundled Chromium confirmed the disclosure carried no token, command, path or observed exit.

## Carry-forwards (plan `:368`; RUNS-CLOSURE.md:84-86)

- This disclosure is **not** a supervisor: it does not join workers or kill a child process group; the
  deferred join/kill decision stays deferred.
- It is **not** a receipt and **not** proof the command succeeded: `accepted` is never a durable result;
  `call.finished ok` means the call was served, not that the child succeeded.
- No `runs.cancel` is added; no tool, schema field, census, durable-row shape or refusal vocabulary changed.
- The nine carry-forward limitations and the explicit pre-hosted-rollout obligation remain in force;
  hosted must persist dedupe or carry this warning before new-user paths open.

## Explicit `unexecuted` list

Installed-device acceptance, Windows-native acceptance, native helper on a device, canary / Task 8,
hosted service, and every merge / push / deploy / upgrade / release are **unexecuted** and authorization
is withheld. The real-Chrome gate is a headless binary on the build host, not device acceptance.

**No device was contacted and no hosted rollout was authorized.** Approval of this branch is never
integration authorization.
